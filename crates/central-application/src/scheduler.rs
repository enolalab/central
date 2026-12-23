//! DAG scheduler: topo-ready selection with bounded concurrency (P3 Task 1).
//!
//! [`Scheduler::tick`] is the daemon's scan step: it loads one run,
//! selects [`eligible_tasks`](central_domain::scheduling::eligible_tasks)
//! in stable [`TaskId`](central_domain::TaskId) order, queues up to the
//! free concurrency slots through [`Runtime::execute`] (one CAS commit per
//! attempt, so two racing ticks cannot duplicate or overfill), then hands
//! every queued attempt to the [`Dispatcher`](crate::dispatcher::Dispatcher).
//!
//! Queueing decisions recheck control, holds, plan binding, typed
//! dependencies and the named resource config on fresh state for every
//! attempt; dispatch rechecks them again plus harness capabilities. The
//! daemon calls `tick` periodically ([`Scheduler::should_tick`] with the
//! configured cadence) and after new events; scheduling never follows UI
//! animation state.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use central_domain::{
    admission, eligible_tasks, eligible_tasks_ignoring_gate, live_attempt_count, render_input,
    Actor, Admission, AttemptId, AttemptStatus, Command, CommandEnvelope, InboxKey, InboxRequest,
    ResolvedProfile, RetryPolicy, RunId, RunState, Task, TaskId, WorkRequest, WorkRole,
};

use crate::contracts::{AppError, DispatchSummary, SessionRef};
use crate::dispatcher::Dispatcher;
use crate::fallback::FallbackOverrides;
use crate::inbox::SecretVault;
use crate::ports::{AgentGateway, Clock, IdSource, McpBridgeHost, Store, WorldObserver};
use crate::Runtime;

/// Resolves the frozen profile an attempt dispatches with. The scheduler
/// never invents profiles: tests hand one in, production wires the
/// profile layers (P2/T2) here. The run state selects the layer: leader
/// attempts always use the run's leader profile, pinned tasks use their
/// own profile, unpinned tasks fall back to the run default (see the
/// scan wiring for the production layering).
pub type ProfileResolver =
    dyn Fn(&RunState, &Task, AttemptId) -> Option<ResolvedProfile> + Send + Sync;

/// MVP default: two implementation attempts run side by side.
pub const DEFAULT_MAX_PARALLEL: usize = 2;

/// How often the daemon rescans a run for newly eligible work.
pub const DEFAULT_POLL_INTERVAL_MS: i64 = 5_000;

/// Static scheduling policy: the concurrency bound plus the named
/// exclusive resources (`port:5432`, `db:test`, ...) each task needs.
/// A task with no entry needs no exclusive resource. The safe-retry
/// policy is the plan's configurable default (3 retries at 2s/10s/30s).
#[derive(Clone, Debug)]
pub struct SchedulerConfig {
    pub max_parallel: usize,
    pub resources: BTreeMap<TaskId, Vec<String>>,
    pub poll_interval_ms: i64,
    pub retry_policy: RetryPolicy,
    /// Optional root for per-attempt scratch directories (see
    /// [`Dispatcher::with_attempt_scratch_root`]). `None` keeps dispatch
    /// on inert workspace labels.
    pub attempt_scratch_root: Option<std::path::PathBuf>,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_parallel: DEFAULT_MAX_PARALLEL,
            resources: BTreeMap::new(),
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            retry_policy: RetryPolicy::default(),
            attempt_scratch_root: None,
        }
    }
}

impl SchedulerConfig {
    /// Reject misconfiguration loudly at construction: an empty resource
    /// key or a duplicated key for one task would otherwise fail every
    /// queue attempt at dispatch time.
    pub fn validate(&self) -> Result<(), AppError> {
        self.retry_policy.validate().map_err(AppError::from)?;
        for (task, keys) in &self.resources {
            let mut seen = std::collections::BTreeSet::new();
            for key in keys {
                if key.trim().is_empty() {
                    return Err(AppError::Validation(format!(
                        "scheduler config: task {task} names an empty resource key"
                    )));
                }
                if !seen.insert(key.trim().to_string()) {
                    return Err(AppError::Validation(format!(
                        "scheduler config: task {task} names resource {key} twice"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// What one scheduler tick did: which tasks were queued plus the
/// dispatch outcome (`sent` / `unknown` / `deferred`, mirroring
/// [`DispatchSummary`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduleReport {
    pub queued: Vec<TaskId>,
    pub sent: usize,
    pub unknown: usize,
    pub deferred: usize,
}

/// Scans one run for ready work and dispatches it through the harness.
pub struct Scheduler {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    agent: Arc<dyn AgentGateway>,
    config: SchedulerConfig,
    resolver: Arc<ProfileResolver>,
    fallbacks: Arc<FallbackOverrides>,
    actor: Actor,
    secrets: Arc<SecretVault>,
    workspace: Option<Arc<dyn crate::ports::workspace::WorkspaceManager>>,
    mcp_host: Option<Arc<dyn McpBridgeHost>>,
    world_observer: Option<Arc<dyn WorldObserver>>,
    drift_urgent: Option<Arc<AtomicBool>>,
    scan_notify: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Scheduler {
    pub fn new(
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdSource>,
        agent: Arc<dyn AgentGateway>,
        config: SchedulerConfig,
        resolver: Arc<ProfileResolver>,
        actor: Actor,
    ) -> Result<Self, AppError> {
        config.validate()?;
        Ok(Self {
            store,
            clock,
            ids,
            agent,
            config,
            resolver,
            fallbacks: Arc::new(FallbackOverrides::default()),
            actor,
            secrets: Arc::new(SecretVault::new()),
            workspace: None,
            mcp_host: None,
            world_observer: None,
            drift_urgent: None,
            scan_notify: None,
        })
    }

    /// Share the memory-only secret vault answer dispatch resolves
    /// secret references through. A scheduler with a fresh (empty) vault
    /// sends nothing secret-bearing and waits for re-entry instead of
    /// replaying secrets — same rule as an explicit dispatch.
    pub fn with_secrets(mut self, secrets: Arc<SecretVault>) -> Self {
        self.secrets = secrets;
        self
    }

    /// Attach a Git workspace manager: dispatches for runs targeting a
    /// synced repository get detached worktrees, and integration tasks
    /// run the mechanical seal→prepare→checks→promote path instead of a
    /// harness send. `None` keeps scratch/label dispatch only.
    pub fn with_workspace(
        mut self,
        manager: Option<Arc<dyn crate::ports::workspace::WorkspaceManager>>,
    ) -> Self {
        self.workspace = manager;
        self
    }

    pub fn with_mcp_host(mut self, mcp_host: Option<Arc<dyn McpBridgeHost>>) -> Self {
        self.mcp_host = mcp_host;
        self
    }

    pub fn with_world_observer(mut self, observer: Option<Arc<dyn WorldObserver>>) -> Self {
        self.world_observer = observer;
        self
    }

    pub fn with_drift_urgent(mut self, flag: Option<Arc<AtomicBool>>) -> Self {
        self.drift_urgent = flag;
        self
    }

    pub fn with_scan_notify(mut self, notify: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        self.scan_notify = notify;
        self
    }

    /// Register the profile registry the fallback chain resolves
    /// against. Without a registry no fallback can be selected and
    /// quota/auth failures park instead of storming.
    pub fn with_fallback_registry(
        mut self,
        registry: std::collections::BTreeMap<central_domain::ProfileId, ResolvedProfile>,
    ) -> Self {
        self.fallbacks = Arc::new(FallbackOverrides::new(registry));
        self
    }

    /// The effective profile resolver: fallback profiles chosen by
    /// quota/auth handling win over the base resolver for their task,
    /// without rewriting the approved task definition.
    fn effective_resolver(&self) -> Arc<ProfileResolver> {
        let base = Arc::clone(&self.resolver);
        let fallbacks = Arc::clone(&self.fallbacks);
        Arc::new(move |state: &RunState, task: &Task, attempt: AttemptId| {
            // Leader reviews never inherit a worker fallback: they
            // always resolve through the run's leader profile.
            if !state.leader_attempts.contains(&attempt) {
                if let Some(profile) = fallbacks.get(task.id) {
                    return Some(profile);
                }
            }
            base(state, task, attempt)
        })
    }

    pub fn config(&self) -> &SchedulerConfig {
        &self.config
    }

    fn runtime_for(&self, run_id: RunId) -> Runtime {
        Runtime::new(
            Arc::clone(&self.store),
            Arc::clone(&self.clock),
            Arc::clone(&self.ids),
            Arc::clone(&self.agent),
            run_id,
        )
        .with_system_actor(self.actor.id)
    }

    fn dispatcher(&self) -> Dispatcher {
        Dispatcher::new(
            Arc::clone(&self.store),
            Arc::clone(&self.clock),
            Arc::clone(&self.ids),
            Arc::clone(&self.agent),
            self.effective_resolver(),
            self.config.resources.clone(),
            self.actor.clone(),
        )
        .with_fallbacks(Arc::clone(&self.fallbacks))
        .with_retry_policy(self.config.retry_policy.clone())
        .with_max_parallel(self.config.max_parallel)
        .with_attempt_scratch_root(self.config.attempt_scratch_root.clone())
        .with_workspace_manager(self.workspace.clone())
        .with_mcp_host(self.mcp_host.clone())
        .with_world_observer(self.world_observer.clone())
        .with_drift_urgent(self.drift_urgent.clone())
        .with_scan_notify(self.scan_notify.clone())
    }

    /// Whether the daemon's periodic scan is due.
    pub fn should_tick(
        &self,
        last_tick: central_domain::Timestamp,
        now: central_domain::Timestamp,
    ) -> bool {
        now.0.saturating_sub(last_tick.0) >= self.config.poll_interval_ms
    }

    /// The exact input one attempt starts with: the task objective plus
    /// the verified outputs of its data prerequisites, pinned by hash.
    /// Deterministic for a given snapshot. Delegates to the domain so the
    /// reuse quarantine re-renders the identical string at re-verdict.
    pub fn render_input(state: &RunState, task: &Task) -> String {
        render_input(state, task)
    }

    /// Scan one run and dispatch what is ready. Queueing and dispatch
    /// share nothing but fresh store loads: every attempt is considered
    /// against current state, one CAS commit at a time.
    pub async fn tick(&self, run_id: RunId) -> Result<ScheduleReport, AppError> {
        let mut report = ScheduleReport::default();
        // Flush pending outbox intents (operator answers, stop-requested
        // cancels) on the same pass: replies must reach the harness on the
        // scan cadence, not wait for a manual dispatch call. dispatch_once
        // keeps its own control gate, so a parked run never sends here.
        let outbox = self
            .runtime_for(run_id)
            .with_secrets(Arc::clone(&self.secrets))
            .dispatch_once(run_id)
            .await?;
        report.sent += outbox.dispatched;
        report.unknown += outbox.unknown;
        let runtime = self.runtime_for(run_id);
        let now = runtime.clock().now();
        let state = self
            .store
            .load(run_id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("run {run_id} not found")))?;
        // The shared-budget gate closes alongside the control/holds
        // gate: an unknown usage with cost limits, or an exhausted
        // limit, holds every new attempt (leaders and verifiers
        // included) while running attempts finish untouched.
        let budget_held = matches!(
            admission(
                &state,
                &WorkRequest {
                    role: WorkRole::Worker
                },
                now
            ),
            Admission::Held(_)
        );
        if state.control != central_domain::RunControl::Running
            || !state.holds.is_empty()
            || budget_held
        {
            // The gate is closed (pause/stop/hold/budget/awaiting resume):
            // running attempts continue untouched, nothing new queues.
            // Deferred counts the work the gate is holding back, not zero.
            report.deferred = eligible_tasks_ignoring_gate(&state, now).len();
            return Ok(report);
        }

        let eligible = eligible_tasks(&state, now);
        for task_id in eligible {
            // Fresh state per attempt: a racing tick's commits are
            // visible here, so slots and claims are never oversubscribed
            // beyond one in-flight commit window.
            let fresh = self
                .store
                .load(run_id)
                .await?
                .ok_or_else(|| AppError::NotFound(format!("run {run_id} not found")))?;
            if fresh.control != central_domain::RunControl::Running || !fresh.holds.is_empty() {
                report.deferred += 1;
                continue;
            }
            if matches!(
                admission(
                    &fresh,
                    &WorkRequest {
                        role: WorkRole::Worker
                    },
                    now
                ),
                Admission::Held(_)
            ) {
                report.deferred += 1;
                continue;
            }
            if live_attempt_count(&fresh) >= self.config.max_parallel {
                report.deferred += 1;
                continue;
            }
            let task = fresh
                .tasks
                .get(&task_id)
                .cloned()
                .ok_or_else(|| AppError::NotFound(format!("task {task_id} not found")))?;
            let input = Self::render_input(&fresh, &task);
            let resources = self
                .config
                .resources
                .get(&task_id)
                .cloned()
                .unwrap_or_default();
            let command = Command::QueueAttempt {
                attempt: self.ids.next_attempt_id(),
                task: task_id,
                input,
                resources,
                max_parallel: self.config.max_parallel,
            };
            let envelope = CommandEnvelope {
                id: self.ids.next_command_id(),
                expected_revision: None,
                command,
            };
            match runtime.execute(self.actor.clone(), envelope).await {
                Ok(_) => report.queued.push(task_id),
                // A racing tick won the queue, the plan moved, a
                // dependency closed, or a claim/bound blocked us: defer,
                // never fail the whole scan.
                Err(AppError::Conflict(_)) => report.deferred += 1,
                Err(other) => return Err(other),
            }
        }

        let summary: DispatchSummary = self.dispatcher().dispatch_queued(run_id).await?;
        report.sent = summary.dispatched;
        report.unknown = summary.unknown;
        report.deferred += summary.still_pending;

        // Bounded auto-observe: pull harness evidence for live attempts so
        // completions and questions surface without a manual reconcile.
        // Passive only: drained requests and observations are recorded
        // (both dedup at commit); nothing is answered, resent or marked
        // terminal, and a failed poll is tick-local — the attempt keeps
        // its status, so UnknownOutcome still needs an explicit
        // reconcile to prove.
        self.observe_live_attempts(run_id, false).await;

        Ok(report)
    }

    /// One best-effort evidence pass over live attempts. Each attempt
    /// with a bound harness session gets its open requests drained and
    /// its messages observed; every commit is idempotent, every failure
    /// is swallowed tick-locally. Attempts without a session (queued,
    /// not yet dispatched) and non-running attempts are skipped:
    /// there is nothing to poll and nothing to conclude.
    /// Poll only the active leader conversation between normal DAG ticks.
    pub async fn observe_leader_preview(&self, run_id: RunId) {
        self.observe_live_attempts(run_id, true).await;
    }

    async fn observe_live_attempts(&self, run_id: RunId, discussions_only: bool) {
        let Ok(Some(state)) = self.store.load(run_id).await else {
            return;
        };
        if state.control != central_domain::RunControl::Running {
            return;
        }
        let runtime = self.runtime_for(run_id);
        for attempt in state.attempts.values() {
            let discussion = state
                .leader_discussion
                .iter()
                .any(|turn| turn.attempt == attempt.id);
            if discussions_only && !discussion {
                continue;
            }
            let Some(binding) = state.attempt_sessions.get(&attempt.id) else {
                continue;
            };
            let awaiting_acp_reply = binding.instance_epoch.starts_with("acp-v1-")
                && matches!(
                    attempt.status,
                    AttemptStatus::WaitingForApproval | AttemptStatus::WaitingForInput
                );
            if attempt.status != AttemptStatus::Running && !awaiting_acp_reply {
                if let Some(host) = &self.mcp_host {
                    if matches!(
                        attempt.status,
                        AttemptStatus::Completed
                            | AttemptStatus::Failed
                            | AttemptStatus::Cancelled
                    ) {
                        host.revoke_attempt(attempt.id);
                    }
                }
                continue;
            }
            let session = SessionRef {
                provider: binding.provider.clone(),
                instance_epoch: binding.instance_epoch.clone(),
                thread_id: binding.thread_id.clone(),
            };
            // Drain first so questions surface before their observations.
            if let Ok(drained) = self.agent.drain_requests(&session).await {
                for request in &drained {
                    let key = InboxKey::from(&request.key);
                    let canonical = key.canonical();
                    let duplicate = state
                        .inbox
                        .get(&canonical)
                        .is_some_and(|entry| entry.preview_hash == request.preview_hash);
                    if duplicate {
                        continue;
                    }
                    let envelope = CommandEnvelope {
                        id: self.ids.next_command_id(),
                        expected_revision: None,
                        command: Command::RecordExternalRequest {
                            request: InboxRequest::from(request),
                        },
                    };
                    // Same-key/different-text races against a concurrent
                    // manual reconcile settle as conflicts: fail nothing,
                    // poll again next tick.
                    let _ = runtime.execute(self.actor.clone(), envelope).await;
                }
            }
            let turn_observations = state
                .observations
                .iter()
                .filter(|observation| observation.attempt_id == attempt.id);
            let mut terminal = turn_observations
                .clone()
                .any(|observation| terminal_observation(&observation.dedup_key));
            let mut failed = turn_observations
                .clone()
                .any(|observation| observation.dedup_key.starts_with("turn/failed:"));
            let mut assistant_reply = state
                .observations
                .iter()
                .rev()
                .filter(|observation| observation.attempt_id == attempt.id)
                .find_map(|observation| observation.assistant_reply().map(str::to_owned));
            if let Ok(observations) = self.agent.observe(&session).await {
                for observation in &observations {
                    if observation.attempt_id != attempt.id {
                        continue;
                    }
                    terminal |= terminal_observation(&observation.dedup_key);
                    failed |= observation.dedup_key.starts_with("turn/failed:");
                    if let Some(text) = observation.assistant_reply() {
                        assistant_reply = Some(text.to_owned());
                    }
                    let envelope = CommandEnvelope {
                        id: self.ids.next_command_id(),
                        expected_revision: None,
                        command: Command::RecordObservation {
                            observation: observation.clone(),
                        },
                    };
                    let _ = runtime.execute(self.actor.clone(), envelope).await;
                }
            }
            if (terminal || failed) && discussion {
                let committed_proposal = self
                    .mcp_host
                    .as_ref()
                    .and_then(|host| host.proposal_committed_for_attempt(attempt.id));
                if self.config.attempt_scratch_root.is_some()
                    || assistant_reply.is_some()
                    || committed_proposal.is_some()
                    || failed
                {
                    let result = match (failed, assistant_reply.as_deref()) {
                        (true, _) => Err(AppError::Capability(
                            "Leader không hoàn tất lượt ACP.".into(),
                        )),
                        (false, Some(text)) => crate::discussion::parse_model_reply(text).map(Some),
                        (false, None) => match &self.config.attempt_scratch_root {
                            Some(root) => crate::discussion::read_reply(root, run_id, attempt.id),
                            None => Ok(None),
                        },
                    };
                    let (reply, mut proposal, error) = match result {
                        Ok(Some(reply)) => (Some(reply.message), reply.proposal, None),
                        Ok(None) if committed_proposal.is_some() => (
                            Some("Đã đề xuất kế hoạch qua MCP. Vui lòng xem xét và phê duyệt theo hash kế hoạch.".into()),
                            None,
                            None,
                        ),
                        Ok(None) => (
                            None,
                            None,
                            Some("Leader đã kết thúc lượt nhưng chưa gửi phản hồi. Bạn có thể gửi lại.".into()),
                        ),
                        Err(error) => (assistant_reply.clone(), None, Some(error.to_string())),
                    };
                    if let (Some(committed_hash), Some(doc)) = (&committed_proposal, &proposal) {
                        if central_domain::plan_hash(doc) == *committed_hash {
                            proposal = None;
                        }
                    }
                    let preview_snapshot = self.agent.reply_preview_snapshot(&session);
                    let thinking = preview_snapshot
                        .as_ref()
                        .and_then(|snap| snap.thinking.clone())
                        .filter(|text| !text.trim().is_empty());
                    let activities = preview_snapshot
                        .map(|snap| snap.activities)
                        .unwrap_or_default();
                    let envelope = CommandEnvelope {
                        id: self.ids.next_command_id(),
                        expected_revision: None,
                        command: Command::CompleteLeaderDiscussion {
                            attempt: attempt.id,
                            reply: reply.clone(),
                            thinking: thinking.clone(),
                            activities: activities.clone(),
                            proposal,
                            committed_proposal: committed_proposal.clone(),
                            error,
                        },
                    };
                    if let Err(AppError::Validation(error)) =
                        runtime.execute(self.actor.clone(), envelope).await
                    {
                        let _ = runtime
                            .execute(
                                self.actor.clone(),
                                CommandEnvelope {
                                    id: self.ids.next_command_id(),
                                    expected_revision: None,
                                    command: Command::CompleteLeaderDiscussion {
                                        attempt: attempt.id,
                                        reply,
                                        thinking,
                                        activities,
                                        proposal: None,
                                        committed_proposal,
                                        error: Some(error),
                                    },
                                },
                            )
                            .await;
                    }
                }
            }
            if (terminal || failed) && !discussion && !state.leader_attempts.contains(&attempt.id) {
                if let Ok(Some(fresh)) = self.store.load(run_id).await {
                    let still_running = fresh
                        .attempts
                        .get(&attempt.id)
                        .is_some_and(|a| a.status == AttemptStatus::Running);
                    if still_running {
                        if failed {
                            let _ = runtime
                                .execute(
                                    self.actor.clone(),
                                    CommandEnvelope {
                                        id: self.ids.next_command_id(),
                                        expected_revision: None,
                                        command: Command::AttemptFailed {
                                            attempt: attempt.id,
                                        },
                                    },
                                )
                                .await;
                        } else if terminal {
                            let raw_input = fresh
                                .attempt_inputs
                                .get(&attempt.id)
                                .map(String::as_bytes)
                                .unwrap_or_default();
                            let input_hash = crate::artifacts::content_hash(raw_input);
                            let summary = match assistant_reply.as_deref().map(str::trim) {
                                Some(text) if !text.is_empty() => {
                                    let max_bytes = 16 * 1024;
                                    let end = text.floor_char_boundary(text.len().min(max_bytes));
                                    text[..end].to_owned()
                                }
                                _ => "Worker completed turn.".to_string(),
                            };
                            let candidate_hash = crate::artifacts::content_hash(summary.as_bytes());
                            let report = crate::handover::WorkerResultV1 {
                                version: crate::handover::WORKER_RESULT_VERSION,
                                attempt_id: attempt.id,
                                input_hash,
                                candidate_path: "assistant-reply.md".to_string(),
                                candidate_hash,
                                evidence_paths: Vec::new(),
                                summary,
                            };
                            let worker_actor = Actor {
                                id: self.actor.id,
                                kind: central_domain::ActorKind::Worker,
                            };
                            if let Err(error) = crate::validity::commit_worker_result_fenced(
                                &runtime,
                                self.world_observer.as_deref(),
                                self.workspace.as_deref(),
                                worker_actor,
                                attempt.id,
                                report,
                            )
                            .await
                            {
                                eprintln!(
                                    "central-server: auto-seal worker attempt {} failed: {error}",
                                    attempt.id
                                );
                            }
                        }
                    }
                }
            }
            if terminal || failed {
                if let Some(host) = &self.mcp_host {
                    host.revoke_attempt(attempt.id);
                }
            }
        }
    }
}

fn terminal_observation(key: &str) -> bool {
    key.starts_with("turn/completed:") || key.starts_with("session.turn_completed:")
}
