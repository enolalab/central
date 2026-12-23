use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    ExternalRequest, ExternalRequestKey, OpenSession, ProcessIdentity, ProcessSpec,
    ReconcileEvidence, SendTurn, SessionRef, TurnRef, DELIVERY_PULL_FEATURE,
    MCP_STREAMABLE_HTTP_FEATURE,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{
    preview_hash_for, AnswerPayload, AttemptId, AttemptStatus, InboxKind, Observation,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::codex::wire::{sanitize_text, IncomingFrame, RpcError, RpcId};
use crate::process::reply_preview::ReplyPreview;
use crate::process::PipedSpawner;

use super::{profile, wire};

const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING: usize = 32;
const MAX_REPLY: usize = 256 * 1024;

pub struct AcpGateway {
    provider: String,
    process: ProcessSpec,
    models: Vec<String>,
    epoch: String,
    supervisor: Arc<dyn ProcessSupervisor>,
    spawner: Arc<dyn PipedSpawner>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    mcp_http_supported: AtomicBool,
}

struct Session {
    binding: SessionRef,
    upstream_id: String,
    attempt: AttemptId,
    identity: ProcessIdentity,
    connection: AsyncMutex<Option<wire::Connection>>,
    control: Mutex<Option<mpsc::Sender<Control>>>,
    progress: Mutex<Progress>,
}

struct Progress {
    status: AttemptStatus,
    observations: Vec<Observation>,
    pending: HashMap<String, PendingRequest>,
    preview: Option<ReplyPreview>,
}

struct PendingRequest {
    id: RpcId,
    request: ExternalRequest,
    response: ResponseKind,
    drained: bool,
}

enum ResponseKind {
    Permission {
        allow_once: String,
        reject_once: Option<String>,
    },
    Form {
        field: String,
    },
}

enum Control {
    Answer(
        ExternalRequestKey,
        RpcId,
        Value,
        oneshot::Sender<Result<(), RpcError>>,
    ),
    Cancel(oneshot::Sender<()>),
}

impl AcpGateway {
    pub fn new(
        provider: String,
        process: ProcessSpec,
        models: Vec<String>,
        supervisor: Arc<dyn ProcessSupervisor>,
        spawner: Arc<dyn PipedSpawner>,
    ) -> Self {
        Self {
            provider,
            process,
            models,
            epoch: format!("acp-v1-{}", uuid::Uuid::new_v4()),
            supervisor,
            spawner,
            sessions: Mutex::new(HashMap::new()),
            mcp_http_supported: AtomicBool::new(true),
        }
    }

    fn find(&self, binding: &SessionRef) -> Result<Arc<Session>, AppError> {
        self.sessions
            .lock()
            .expect("ACP sessions")
            .get(&binding.thread_id)
            .filter(|session| &session.binding == binding)
            .cloned()
            .ok_or_else(|| AppError::Transport("reconcile-required: no owned ACP session".into()))
    }

    async fn setup(
        &self,
        connection: &mut wire::Connection,
        request: &OpenSession,
    ) -> Result<String, RpcError> {
        let initialized = wire::initialize(connection, SETUP_TIMEOUT).await?;
        if request.mcp_endpoint.is_some()
            && initialized["agentCapabilities"]["mcpCapabilities"]["http"] != true
        {
            self.mcp_http_supported.store(false, Ordering::Relaxed);
            return Err(RpcError::Rejected(
                "ACP agent does not advertise mcpCapabilities.http".into(),
            ));
        }
        let mut params = wire::session_params(&request.workspace, request.mcp_endpoint.as_ref());
        let method = if let Some(resume) = &request.resume_from {
            if resume.provider != self.provider
                || !resume.instance_epoch.starts_with("acp-v1-")
                || initialized["agentCapabilities"]["loadSession"] != true
            {
                return Err(RpcError::Rejected("ACP session cannot be resumed".into()));
            }
            params["sessionId"] = json!(wire_id(&resume.thread_id));
            "session/load"
        } else {
            "session/new"
        };
        let result = wire::setup_request(connection, method, params, SETUP_TIMEOUT).await?;
        let session_id = match &request.resume_from {
            Some(session) => wire_id(&session.thread_id),
            None => result["sessionId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| RpcError::Protocol("missing ACP session id".into()))?
                .to_owned(),
        };
        profile::configure(
            connection,
            &session_id,
            &request.profile,
            false,
            &result,
            SETUP_TIMEOUT,
        )
        .await?;
        Ok(session_id)
    }
}

#[async_trait]
impl AgentGateway for AcpGateway {
    async fn capabilities(
        &self,
        _profile: &central_domain::ResolvedProfile,
    ) -> Result<Capabilities, AppError> {
        let mut features = vec!["protocol:acp-v1".into(), DELIVERY_PULL_FEATURE.into()];
        if self.mcp_http_supported.load(Ordering::Relaxed) {
            features.push(MCP_STREAMABLE_HTTP_FEATURE.into());
        }
        features.extend(self.models.iter().map(|model| format!("model:{model}")));
        Ok(Capabilities {
            provider: self.provider.clone(),
            supports_resume: true,
            features,
        })
    }

    async fn open(&self, request: OpenSession) -> Result<SessionRef, AppError> {
        if request.profile.provider != self.provider
            || !Path::new(&request.workspace).is_absolute()
            || !Path::new(&request.workspace).is_dir()
        {
            return Err(AppError::Capability(
                "ACP requires a matching provider and local workspace".into(),
            ));
        }
        let mut process = self.process.clone();
        if self.provider == "muse" {
            // Muse's ACP session does not expose a thought-level selector.
            process.args.extend([
                "-c".into(),
                format!("reasoning_effort={}", json!(request.profile.effort)),
            ]);
        }
        let (identity, pipes) = self.spawner.spawn_piped(&process).await?;
        let mut connection = wire::connect(pipes);
        let session_id = match self.setup(&mut connection, &request).await {
            Ok(id) => id,
            Err(error) => {
                drop(connection);
                self.supervisor.terminate(&identity).await?;
                return Err(AppError::Capability(error.to_string()));
            }
        };
        let binding = SessionRef {
            provider: self.provider.clone(),
            instance_epoch: self.epoch.clone(),
            thread_id: central_id(&session_id),
        };
        let session = Arc::new(Session {
            binding: binding.clone(),
            upstream_id: session_id,
            attempt: request.attempt_id,
            identity,
            connection: AsyncMutex::new(Some(connection)),
            control: Mutex::new(None),
            progress: Mutex::new(Progress {
                status: AttemptStatus::Queued,
                observations: Vec::new(),
                pending: HashMap::new(),
                preview: None,
            }),
        });
        let inserted = {
            let mut sessions = self.sessions.lock().expect("ACP sessions");
            if sessions.contains_key(&binding.thread_id) {
                false
            } else {
                sessions.insert(binding.thread_id.clone(), session.clone());
                true
            }
        };
        if !inserted {
            self.supervisor.terminate(&session.identity).await?;
            return Err(AppError::Conflict("ACP session is already owned".into()));
        }
        Ok(binding)
    }

    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        let session = self
            .find(&request.session)
            .map_err(|error| DispatchError::Rejected(error.to_string()))?;
        if session.attempt != request.attempt_id || request.output_schema.is_some() {
            return Err(DispatchError::Rejected(
                "invalid ACP attempt or output schema".into(),
            ));
        }
        let mut transport = session.connection.lock().await;
        let mut connection = transport
            .take()
            .ok_or_else(|| DispatchError::Rejected("ACP prompt was already sent".into()))?;
        let request_id = tokio::time::timeout(
            WRITE_TIMEOUT,
            connection.send_request(
                "session/prompt",
                wire::prompt_params(&session.upstream_id, &request.input),
            ),
        )
        .await;
        let id = match request_id {
            Ok(Ok(id)) => RpcId::Num(id),
            _ => {
                session.progress.lock().expect("ACP progress").status =
                    AttemptStatus::UnknownOutcome;
                return Err(DispatchError::OutcomeUnknown(
                    "ACP prompt write could not be confirmed".into(),
                ));
            }
        };
        let (tx, rx) = mpsc::channel(MAX_PENDING);
        *session.control.lock().expect("ACP control") = Some(tx);
        session.progress.lock().expect("ACP progress").status = AttemptStatus::Running;
        let turn_id = request.command_id.to_string();
        tokio::spawn(run_prompt(
            session.clone(),
            connection,
            rx,
            id,
            turn_id.clone(),
        ));
        Ok(TurnRef {
            session: request.session,
            turn_id,
        })
    }

    fn enable_reply_preview(&self, binding: &SessionRef) {
        if let Ok(session) = self.find(binding) {
            session.progress.lock().expect("ACP progress").preview = Some(ReplyPreview::default());
        }
    }

    fn reply_preview(&self, binding: &SessionRef) -> Option<String> {
        self.find(binding)
            .ok()?
            .progress
            .lock()
            .expect("ACP progress")
            .preview
            .as_ref()?
            .display()
    }

    fn reply_preview_snapshot(
        &self,
        binding: &SessionRef,
    ) -> Option<central_application::contracts::LeaderPreviewSnapshot> {
        self.find(binding)
            .ok()?
            .progress
            .lock()
            .expect("ACP progress")
            .preview
            .as_ref()?
            .snapshot()
    }

    async fn observe(&self, binding: &SessionRef) -> Result<Vec<Observation>, AppError> {
        let session = self.find(binding)?;
        let mut progress = session.progress.lock().expect("ACP progress");
        if progress.status == AttemptStatus::UnknownOutcome {
            return Err(AppError::Transport(
                "reconcile-required: ACP prompt receipt was lost".into(),
            ));
        }
        Ok(std::mem::take(&mut progress.observations))
    }

    async fn drain_requests(&self, binding: &SessionRef) -> Result<Vec<ExternalRequest>, AppError> {
        let session = self.find(binding)?;
        let mut progress = session.progress.lock().expect("ACP progress");
        Ok(progress
            .pending
            .values_mut()
            .filter(|item| !item.drained)
            .map(|item| {
                item.drained = true;
                item.request.clone()
            })
            .collect())
    }

    async fn answer(&self, answer: ExternalAnswer) -> Result<(), DispatchError> {
        let session = self
            .find(&answer.key.session)
            .map_err(|error| DispatchError::Rejected(error.to_string()))?;
        let (id, result) = {
            let mut progress = session.progress.lock().expect("ACP progress");
            let item = progress
                .pending
                .get(&answer.key.request_id)
                .filter(|item| item.drained && item.request.key == answer.key)
                .ok_or_else(|| {
                    DispatchError::Rejected("ACP request is not awaiting an answer".into())
                })?;
            let result = match (&item.response, &answer.payload) {
                (ResponseKind::Form { field }, AnswerPayload::Plain(text)) => {
                    json!({"action":"accept","content":{(field):text}})
                }
                (ResponseKind::Form { .. }, AnswerPayload::Decline) => json!({"action":"decline"}),
                (ResponseKind::Form { .. }, AnswerPayload::Cancel) => json!({"action":"cancel"}),
                (ResponseKind::Permission { allow_once, .. }, AnswerPayload::Plain(text))
                    if text == "approved" =>
                {
                    json!({"outcome":{"outcome":"selected","optionId":allow_once}})
                }
                (ResponseKind::Permission { reject_once, .. }, AnswerPayload::Plain(text))
                    if text.starts_with("declined:") =>
                {
                    reject_once.as_ref().map_or_else(
                        || json!({"outcome":{"outcome":"cancelled"}}),
                        |option| json!({"outcome":{"outcome":"selected","optionId":option}}),
                    )
                }
                _ => return Err(DispatchError::Rejected("invalid ACP answer".into())),
            };
            let id = item.id.clone();
            progress.pending.remove(&answer.key.request_id);
            (id, result)
        };
        let tx = session
            .control
            .lock()
            .expect("ACP control")
            .clone()
            .ok_or_else(|| DispatchError::Rejected("ACP prompt is no longer live".into()))?;
        let (done, receipt) = oneshot::channel();
        tx.try_send(Control::Answer(answer.key, id, result, done))
            .map_err(|_| DispatchError::Rejected("ACP prompt cannot accept an answer".into()))?;
        match tokio::time::timeout(WRITE_TIMEOUT, receipt).await {
            Ok(Ok(Ok(()))) => Ok(()),
            _ => Err(DispatchError::OutcomeUnknown(
                "ACP answer could not be confirmed".into(),
            )),
        }
    }

    async fn cancel(&self, target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        let session = self.find(&target.session)?;
        if session.attempt != target.attempt_id {
            return Err(AppError::Conflict("wrong ACP attempt".into()));
        }
        let _idle = session.connection.lock().await;
        let tx = session.control.lock().expect("ACP control").clone();
        if let Some(tx) = tx {
            let (done, receipt) = oneshot::channel();
            if tx.try_send(Control::Cancel(done)).is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(750), receipt).await;
            }
        }
        self.supervisor.terminate(&session.identity).await?;
        self.sessions
            .lock()
            .expect("ACP sessions")
            .remove(&target.session.thread_id);
        Ok(CancelObservation {
            cancelled: true,
            detail: "owned ACP process terminated".into(),
        })
    }

    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        let status = match self.find(&target.session) {
            Ok(session) if session.attempt == target.attempt_id => {
                session.progress.lock().expect("ACP progress").status
            }
            _ => AttemptStatus::UnknownOutcome,
        };
        Ok(ReconcileEvidence {
            attempt_id: target.attempt_id,
            status,
            detail: "ACP prompt receipt state".into(),
        })
    }
}

async fn run_prompt(
    session: Arc<Session>,
    mut connection: wire::Connection,
    mut control: mpsc::Receiver<Control>,
    id: RpcId,
    turn_id: String,
) {
    let mut text = String::new();
    let mut message_id = None;
    let mut awaiting_permission_updates = HashMap::new();
    let outcome = loop {
        tokio::select! {
            frame = wire::next_frame(&mut connection) => match frame {
                Ok(IncomingFrame::Response { id: received, result }) if received == id => {
                    break match result {
                        Ok(value) => match value["stopReason"].as_str() {
                            Some("end_turn") => AttemptStatus::Completed,
                            Some("cancelled") => AttemptStatus::Cancelled,
                            Some("max_tokens" | "max_turn_requests" | "refusal") => AttemptStatus::Failed,
                            _ => AttemptStatus::UnknownOutcome,
                        },
                        Err(_) => AttemptStatus::Failed,
                    };
                }
                Ok(IncomingFrame::Notification { method, params }) if method == "session/update" => {
                    if let Some(delta) = wire::thought_chunk(&params, &session.upstream_id) {
                        if let Some(preview) = &mut session.progress.lock().expect("ACP progress").preview {
                            preview.append_thinking(delta);
                        }
                    }
                    if let Some(activity) = wire::tool_activity(&params, &session.upstream_id) {
                        if let Some(preview) = &mut session.progress.lock().expect("ACP progress").preview {
                            preview.upsert_activity(activity);
                        }
                    }
                    if let Some(delta) = wire::assistant_chunk(&params, &session.upstream_id) {
                        // Some agents identify separate assistant messages within a turn.
                        // Keep the latest message so interim commentary cannot break a plan.
                        if let Some(incoming) = params["update"]["messageId"].as_str() {
                            if message_id.as_deref() != Some(incoming) {
                                text.clear();
                                message_id = Some(incoming.to_owned());
                            }
                        } else if message_id.is_some() {
                            continue;
                        }
                        let remaining = MAX_REPLY.saturating_sub(text.len());
                        let end = delta.floor_char_boundary(remaining.min(delta.len()));
                        text.push_str(&delta[..end]);
                        if let Some(preview) = &mut session.progress.lock().expect("ACP progress").preview {
                            preview.append(message_id.as_deref().unwrap_or(&turn_id), delta, true);
                        }
                    }
                    let update = &params["update"];
                    if params["sessionId"] == session.upstream_id
                        && update["sessionUpdate"] == "tool_call_update"
                        && matches!(update["status"].as_str(), Some("in_progress" | "completed" | "failed"))
                    {
                        if let Some(key) = update["toolCallId"].as_str()
                            .and_then(|id| awaiting_permission_updates.remove(&central_id(id)))
                        {
                            let evidence = permission_observation(&session, &key);
                            session.progress.lock().expect("ACP progress").observations.push(evidence);
                        }
                    }
                }
                Ok(IncomingFrame::ServerRequest { id, method, params }) => {
                    let reply = if method == "session/request_permission" {
                        if register_permission(&session, &turn_id, id.clone(), &params) {
                            continue;
                        }
                        connection.respond(&id, json!({"outcome":{"outcome":"cancelled"}})).await
                    } else if method == "elicitation/create" {
                        if register_form(&session, &turn_id, id.clone(), &params) {
                            continue;
                        }
                        wire::request_error(&mut connection, &id, -32602, "Expected a session form with one unrestricted text field").await
                    } else {
                        wire::reject_request(&mut connection, &id).await
                    };
                    if reply.is_err() { break AttemptStatus::UnknownOutcome; }
                }
                Ok(_) => {}
                Err(_) => break AttemptStatus::UnknownOutcome,
            },
            command = control.recv() => match command {
                Some(Control::Answer(key, id, result, done)) => {
                    let result = connection.respond(&id, result).await;
                    let ok = result.is_ok();
                    let _ = done.send(result);
                    if !ok { break AttemptStatus::UnknownOutcome; }
                    if awaiting_permission_updates.len() >= MAX_PENDING {
                        break AttemptStatus::UnknownOutcome;
                    }
                    awaiting_permission_updates.insert(key.item_id.clone(), key);
                }
                Some(Control::Cancel(done)) => {
                    let _ = connection.notify("session/cancel", json!({"sessionId": session.upstream_id})).await;
                    let _ = done.send(());
                }
                None => break AttemptStatus::UnknownOutcome,
            },
        }
    };
    *session.control.lock().expect("ACP control") = None;
    let mut progress = session.progress.lock().expect("ACP progress");
    progress.status = outcome;
    progress.pending.clear();
    if outcome == AttemptStatus::Completed && !text.trim().is_empty() {
        progress.observations.push(observation(
            &session,
            format!("assistant.reply:{turn_id}"),
            sanitize_text(&text).into_owned(),
        ));
    }
    if outcome != AttemptStatus::UnknownOutcome {
        progress.observations.extend(
            awaiting_permission_updates
                .values()
                .map(|key| permission_observation(&session, key)),
        );
        let key = if outcome == AttemptStatus::Completed {
            "turn/completed"
        } else {
            "turn/failed"
        };
        progress.observations.push(observation(
            &session,
            format!("{key}:{turn_id}"),
            format!("ACP prompt {outcome:?}"),
        ));
    }
}

fn permission_observation(session: &Session, key: &ExternalRequestKey) -> Observation {
    let correlation = json!([key.turn_id, key.item_id, key.request_id]);
    observation(
        session,
        format!("acp/permission:{correlation}"),
        "ACP agent advanced after the reply".into(),
    )
}

fn observation(session: &Session, dedup_key: String, detail: String) -> Observation {
    Observation {
        attempt_id: session.attempt,
        provider_epoch: session.binding.instance_epoch.clone(),
        dedup_key,
        outcome: None,
        detail,
    }
}

// Inbox routes split the canonical identity on colons. Escape the wire
// components reversibly while leaving native IDs untouched.
fn central_id(wire: &str) -> String {
    wire.replace('%', "%25").replace(':', "%3A")
}

fn wire_id(central: &str) -> String {
    central.replace("%3A", ":").replace("%25", "%")
}

fn register_permission(session: &Session, turn: &str, id: RpcId, params: &Value) -> bool {
    if params["sessionId"] != session.upstream_id {
        return false;
    }
    let Some(item) = params["toolCall"]["toolCallId"].as_str() else {
        return false;
    };
    let options = params["options"].as_array();
    let once = |kind: &str| {
        options
            .into_iter()
            .flatten()
            .find(|value| value["kind"] == kind)
            .and_then(|value| value["optionId"].as_str())
            .map(str::to_owned)
    };
    let Some(allow_once) = once("allow_once") else {
        return false;
    };
    let preview = params["toolCall"]["title"]
        .as_str()
        .unwrap_or("ACP tool permission");
    register_request(
        session,
        turn,
        id,
        &central_id(item),
        preview,
        ResponseKind::Permission {
            allow_once,
            reject_once: once("reject_once"),
        },
    )
}

fn register_form(session: &Session, turn: &str, id: RpcId, params: &Value) -> bool {
    if params["sessionId"] != session.upstream_id || params["mode"] != "form" {
        return false;
    }
    let Some(message) = params["message"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
    else {
        return false;
    };
    let Some(field) = form_field(&params["requestedSchema"]) else {
        return false;
    };
    let item = format!(
        "form-{}",
        central_id(&serde_json::to_string(&id).expect("RPC id serializes"))
    );
    register_request(
        session,
        turn,
        id,
        &item,
        message,
        ResponseKind::Form {
            field: field.to_owned(),
        },
    )
}

// Inbox represents one free-text answer. Constrained or multi-field schemas
// require a different UI and cannot be safely rendered as this input.
fn form_field(schema: &Value) -> Option<&str> {
    let object = schema.as_object()?;
    if schema["type"] != "object"
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "type"
                    | "properties"
                    | "required"
                    | "additionalProperties"
                    | "title"
                    | "description"
            )
        })
    {
        return None;
    }
    let properties = schema["properties"].as_object()?;
    let (field, definition) = properties.iter().next()?;
    if properties.len() != 1
        || field.is_empty()
        || definition["type"] != "string"
        || definition
            .as_object()?
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "title" | "description"))
        || schema
            .get("required")
            .is_some_and(|required| required != &json!([field]) && required != &json!([]))
    {
        return None;
    }
    Some(field)
}

fn register_request(
    session: &Session,
    turn: &str,
    id: RpcId,
    item: &str,
    preview: &str,
    response: ResponseKind,
) -> bool {
    let request_id = central_id(&serde_json::to_string(&id).expect("RPC id serializes"));
    let kind = match response {
        ResponseKind::Permission { .. } => InboxKind::Approval,
        ResponseKind::Form { .. } => InboxKind::Question,
    };
    let preview = central_domain::truncate_preview(&sanitize_text(preview));
    let mut progress = session.progress.lock().expect("ACP progress");
    if progress.pending.len() >= MAX_PENDING {
        return false;
    }
    let request = ExternalRequest {
        key: ExternalRequestKey {
            session: session.binding.clone(),
            turn_id: turn.to_owned(),
            item_id: item.to_owned(),
            request_id: request_id.clone(),
        },
        kind,
        preview_hash: preview_hash_for(&preview),
        preview,
        attempt_id: Some(session.attempt),
        is_secret: false,
    };
    progress
        .pending
        .entry(request_id)
        .or_insert(PendingRequest {
            id,
            request,
            response,
            drained: false,
        });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use central_application::contracts::ProcessState;
    use central_domain::{AnswerScope, CommandId, ProfileId, ResolvedProfile, Timestamp};
    use tokio::io::{duplex, split, AsyncBufReadExt, AsyncWriteExt, BufReader};

    struct TestProcess {
        stdio: Mutex<Option<crate::process::PipedStdio>>,
        spawned: Mutex<Vec<ProcessSpec>>,
    }

    impl TestProcess {
        fn new(stdio: Option<crate::process::PipedStdio>) -> Self {
            Self {
                stdio: Mutex::new(stdio),
                spawned: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl ProcessSupervisor for TestProcess {
        async fn spawn(&self, _: &ProcessSpec) -> Result<ProcessIdentity, AppError> {
            unreachable!("ACP needs stdio")
        }

        async fn inspect(&self, _: &ProcessIdentity) -> Result<ProcessState, AppError> {
            Ok(ProcessState::Running)
        }

        async fn terminate(&self, _: &ProcessIdentity) -> Result<(), AppError> {
            Ok(())
        }
    }

    #[async_trait]
    impl PipedSpawner for TestProcess {
        async fn spawn_piped(
            &self,
            spec: &ProcessSpec,
        ) -> Result<(ProcessIdentity, crate::process::PipedStdio), AppError> {
            self.spawned.lock().unwrap().push(spec.clone());
            Ok((
                ProcessIdentity {
                    pid: 10,
                    created_at: Timestamp::from_millis(1),
                    ownership_id: "acp-fixture".into(),
                },
                self.stdio.lock().unwrap().take().unwrap(),
            ))
        }
    }

    #[tokio::test]
    async fn prompt_streams_while_waiting_for_a_one_time_permission_reply() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "opencode".into(),
                ProcessSpec { program: "fixture".into(), args: vec![], working_dir: None, env: vec![] },
                vec!["model".into()], child.clone(), child,
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                async fn frame(
                    lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
                ) -> Value {
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
                }
                async fn send(write: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, message: Value) {
                    write.write_all(format!("{message}\n").as_bytes()).await.unwrap();
                }
                let init = frame(&mut messages).await;
                assert_eq!(init["method"], "initialize");
                send(&mut write, json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})).await;
                let open = frame(&mut messages).await;
                assert_eq!(open["method"], "session/new");
                send(&mut write, json!({"jsonrpc":"2.0","id":open["id"],"result":{
                    "sessionId":"acp:session", "configOptions":[
                        {"id":"model","category":"model","type":"select","currentValue":"model"}
                    ]
                }})).await;
                let prompt = frame(&mut messages).await;
                assert_eq!(prompt["method"], "session/prompt");
                send(&mut write, json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"acp:session","update":{
                        "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Xin chào"}
                    }
                }})).await;
                send(&mut write, json!({"jsonrpc":"2.0","id":"approval:1","method":"session/request_permission","params":{
                    "sessionId":"acp:session","toolCall":{"toolCallId":"shell:one","title":"Confirm command"},
                    "options":[
                        {"kind":"allow_always","optionId":"always"},
                        {"kind":"allow_once","optionId":"once"},
                        {"kind":"reject_once","optionId":"deny"}
                    ]
                }})).await;
                let answer = frame(&mut messages).await;
                assert_eq!(answer["id"], "approval:1");
                assert_eq!(answer["result"]["outcome"]["optionId"], "once");
                send(&mut write, json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}})).await;
            });
            let attempt = AttemptId::new();
            let profile = ResolvedProfile {
                id: ProfileId::new(), provider: "opencode".into(), model: "model".into(),
                effort: "low".into(), skills: vec![], subagents: vec![], permissions: vec![],
                fallbacks: vec![], hash: preview_hash_for("fixture"),
            };
            let binding = gateway.open(OpenSession {
                attempt_id: attempt, profile,
                workspace: std::env::current_dir().unwrap().to_string_lossy().into_owned(),
                workspace_read_only: false, resume_from: None,
                mcp_endpoint: None,
            }).await.unwrap();
            gateway.enable_reply_preview(&binding);
            gateway.send(SendTurn {
                session: binding.clone(), attempt_id: attempt, input: "Hello".into(),
                output_schema: None, command_id: CommandId::new(),
            }).await.unwrap();
            let pending = loop {
                if let Some(item) = gateway.drain_requests(&binding).await.unwrap().pop() {
                    break item;
                }
                tokio::task::yield_now().await;
            };
            assert_eq!(gateway.reply_preview(&binding).as_deref(), Some("Xin chào"));
            assert!(gateway.observe(&binding).await.unwrap().is_empty());
            assert_eq!(pending.key.session.thread_id, "acp%3Asession");
            assert_eq!(pending.key.item_id, "shell%3Aone");
            assert_eq!(pending.key.request_id, "\"approval%3A1\"");
            gateway.answer(ExternalAnswer {
                key: pending.key,
                payload: AnswerPayload::Plain("approved".into()),
                scope: AnswerScope::Once,
            }).await.unwrap();
            peer.await.unwrap();
            let observations = loop {
                let observations = gateway.observe(&binding).await.unwrap();
                if !observations.is_empty() {
                    break observations;
                }
                tokio::task::yield_now().await;
            };
            assert!(observations.iter().any(|item| item.assistant_reply() == Some("Xin chào")));
            assert!(observations.iter().any(|item| item.dedup_key.starts_with("turn/completed:")));
            assert!(observations.iter().any(|item| item.dedup_key.starts_with("acp/permission:")));
        }).await.unwrap();
    }

    fn sample_profile(provider: &str) -> ResolvedProfile {
        ResolvedProfile {
            id: ProfileId::new(),
            provider: provider.into(),
            model: "model".into(),
            effort: "low".into(),
            skills: vec![],
            subagents: vec![],
            permissions: vec![],
            fallbacks: vec![],
            hash: preview_hash_for("fixture"),
        }
    }

    #[tokio::test]
    async fn capabilities_do_not_advertise_central_enforced_read_only() {
        for provider in ["codex", "muse", "opencode", "agy"] {
            let child = Arc::new(TestProcess::new(None));
            let gateway = AcpGateway::new(
                provider.into(),
                ProcessSpec {
                    program: "fixture".into(),
                    args: vec![],
                    working_dir: None,
                    env: vec![],
                },
                vec!["model".into()],
                child.clone(),
                child,
            );
            let caps = gateway.capabilities(&sample_profile(provider)).await.unwrap();
            assert!(
                !caps.supports_workspace_read_only(),
                "provider {provider} should delegate tool/permission policy to the harness"
            );
        }
    }

    #[tokio::test]
    async fn muse_delegates_tool_and_shell_permissions_to_harness() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "muse".into(),
                ProcessSpec {
                    program: "muse".into(),
                    args: vec!["acp".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["model".into()],
                child.clone(),
                child.clone(),
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                let init: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let open: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                let initial_options = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"allowAll","options":[
                        {"value":"allowAll"},{"value":"promptUnmatched"},{"value":"denyUnmatched"}
                    ]},
                    {"id":"model","category":"model","type":"select","currentValue":"model"}
                ]);
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":open["id"],"result":{"sessionId":"muse-leader","configOptions":initial_options}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let set_mode: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(set_mode["method"], "session/set_config_option");
                assert_eq!(set_mode["params"]["configId"], "mode");
                assert_eq!(set_mode["params"]["value"], "promptUnmatched");
                let updated_options = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"promptUnmatched"},
                    {"id":"model","category":"model","type":"select","currentValue":"model"}
                ]);
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":set_mode["id"],"result":{"configOptions":updated_options}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: sample_profile("muse"),
                    workspace: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    workspace_read_only: true,
                    resume_from: None,
                    mcp_endpoint: None,
                })
                .await
                .unwrap();
            peer.await.unwrap();
            let spawned = child.spawned.lock().unwrap();
            assert_eq!(spawned.len(), 1);
            assert!(!spawned[0].args.contains(&"--disable-write".to_string()));
            assert!(!spawned[0].args.contains(&"--disable-shell".to_string()));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn opencode_does_not_override_harness_permission_config() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "opencode".into(),
                ProcessSpec {
                    program: "opencode".into(),
                    args: vec!["acp".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["model".into()],
                child.clone(),
                child.clone(),
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                let init: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let open: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                let initial_options = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"build","options":[
                        {"value":"build"},{"value":"plan"}
                    ]},
                    {"id":"model","category":"model","type":"select","currentValue":"model"}
                ]);
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":open["id"],"result":{"sessionId":"oc-leader","configOptions":initial_options}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: sample_profile("opencode"),
                    workspace: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    workspace_read_only: true,
                    resume_from: None,
                    mcp_endpoint: None,
                })
                .await
                .unwrap();
            peer.await.unwrap();
            let spawned = child.spawned.lock().unwrap();
            assert_eq!(spawned.len(), 1);
            assert!(!spawned[0]
                .env
                .iter()
                .any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"));
            assert!(!spawned[0]
                .env
                .iter()
                .any(|(k, _)| k == "OPENCODE_DISABLE_PROJECT_CONFIG"));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn mcp_endpoint_requires_http_capability_and_passes_mcp_servers() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "opencode".into(),
                ProcessSpec {
                    program: "opencode".into(),
                    args: vec!["acp".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["model".into()],
                child.clone(),
                child.clone(),
            );
            let initial_caps = gateway.capabilities(&sample_profile("opencode")).await.unwrap();
            assert!(initial_caps.features.iter().any(|f| f == DELIVERY_PULL_FEATURE));
            assert!(initial_caps.features.iter().any(|f| f == MCP_STREAMABLE_HTTP_FEATURE));

            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                let init: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({
                                "jsonrpc":"2.0",
                                "id":init["id"],
                                "result":{
                                    "protocolVersion":1,
                                    "agentCapabilities":{"mcpCapabilities":{"http":true}}
                                }
                            })
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let open: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(open["params"]["mcpServers"][0]["name"], "central");
                assert_eq!(
                    open["params"]["mcpServers"][0]["headers"][0]["value"],
                    "Bearer tok-acp"
                );
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":open["id"],"result":{
                                "sessionId":"oc-mcp",
                                "configOptions":[{"id":"model","category":"model","type":"select","currentValue":"model"}]
                            }})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: sample_profile("opencode"),
                    workspace: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    workspace_read_only: false,
                    resume_from: None,
                    mcp_endpoint: Some(central_application::contracts::McpEndpoint {
                        url: "http://127.0.0.1:4555/mcp/central".to_string(),
                        bearer_token: "tok-acp".to_string(),
                        server_name: "central".to_string(),
                    }),
                })
                .await
                .unwrap();
            peer.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn mcp_endpoint_fails_closed_when_acp_agent_lacks_http_capability() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "opencode".into(),
                ProcessSpec {
                    program: "opencode".into(),
                    args: vec!["acp".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["model".into()],
                child.clone(),
                child.clone(),
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                let init: Value =
                    serde_json::from_str(&messages.next_line().await.unwrap().unwrap()).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });
            let err = gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: sample_profile("opencode"),
                    workspace: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    workspace_read_only: false,
                    resume_from: None,
                    mcp_endpoint: Some(central_application::contracts::McpEndpoint {
                        url: "http://127.0.0.1:4555/mcp/central".to_string(),
                        bearer_token: "tok-acp".to_string(),
                        server_name: "central".to_string(),
                    }),
                })
                .await
                .unwrap_err();
            assert!(matches!(err, AppError::Capability(_)));
            peer.await.unwrap();
            let caps_after = gateway.capabilities(&sample_profile("opencode")).await.unwrap();
            assert!(!caps_after.features.iter().any(|f| f == MCP_STREAMABLE_HTTP_FEATURE));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn agy_acp_selects_default_mode_and_allows_models_without_thought_level() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "agy".into(),
                ProcessSpec {
                    program: "agy".into(),
                    args: vec!["acp".into(), "--disable-telemetry".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["gemini-pro-orchestrator-neon".into()],
                child.clone(),
                child,
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                async fn frame(
                    lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
                ) -> Value {
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
                }
                async fn send(write: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, message: Value) {
                    write.write_all(format!("{message}\n").as_bytes()).await.unwrap();
                }
                let init = frame(&mut messages).await;
                send(&mut write, json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})).await;
                let open = frame(&mut messages).await;
                let initial = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"accept-edits","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]},
                    {"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"high"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":open["id"],"result":{"sessionId":"agy-1","configOptions":initial}})).await;

                let set_mode = frame(&mut messages).await;
                assert_eq!(set_mode["params"]["configId"], "mode");
                assert_eq!(set_mode["params"]["value"], "default");
                let after_mode = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]},
                    {"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"high"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":set_mode["id"],"result":{"configOptions":after_mode}})).await;

                let set_model = frame(&mut messages).await;
                assert_eq!(set_model["params"]["configId"], "model");
                assert_eq!(set_model["params"]["value"], "gemini-pro-orchestrator-neon");
                let after_model = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-pro-orchestrator-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":set_model["id"],"result":{"configOptions":after_model}})).await;
            });
            let mut profile = sample_profile("agy");
            profile.model = "gemini-pro-orchestrator-neon".into();
            gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: profile.clone(),
                    workspace: std::env::current_dir().unwrap().to_string_lossy().into_owned(),
                    workspace_read_only: false,
                    resume_from: None,
                    mcp_endpoint: None,
                })
                .await
                .unwrap();
            peer.await.unwrap();
        })
        .await
        .unwrap();
    }
}
