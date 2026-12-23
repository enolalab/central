use std::fmt;

use central_domain::{
    ActorId, AnswerPayload, AnswerScope, AttemptId, AttemptStatus, CommandEnvelope, CommandId,
    ContentHash, DomainError, Effect, Event, InboxKind, IntentId, ResolvedProfile, Revision, RunId,
    RunState, Timestamp,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Application-level error. Domain failures are mapped onto these variants;
/// storage and transport details never leak domain/SQL types upward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppError {
    Validation(String),
    Conflict(String),
    Forbidden(String),
    Storage(String),
    Capability(String),
    Transport(String),
    NotFound(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) => write!(f, "validation error: {msg}"),
            Self::Conflict(msg) => write!(f, "conflict: {msg}"),
            Self::Forbidden(msg) => write!(f, "forbidden: {msg}"),
            Self::Storage(msg) => write!(f, "storage error: {msg}"),
            Self::Capability(msg) => write!(f, "capability error: {msg}"),
            Self::Transport(msg) => write!(f, "transport error: {msg}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
        }
    }
}

impl std::error::Error for AppError {}

impl AppError {
    /// Stable public error code for the v1 API (`ApiErrorV1.code`).
    /// Clients must match on this, never on the human message.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Validation(_) => "validation_failed",
            Self::Conflict(message) => {
                let lower = message.to_lowercase();
                if lower.contains("expected revision") || lower.contains("stale revision") {
                    "stale_revision"
                } else if lower.contains("stale") || lower.contains("does not match") {
                    "stale_target"
                } else if message.contains("command id already used") {
                    "command_conflict"
                } else {
                    "conflict"
                }
            }
            Self::Forbidden(_) => "forbidden",
            Self::Storage(_) => "internal_error",
            Self::Capability(_) => "capability_unavailable",
            Self::Transport(_) => "transport_error",
            Self::NotFound(_) => "not_found",
        }
    }
}

impl From<DomainError> for AppError {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::Forbidden => Self::Forbidden(error.to_string()),
            DomainError::StaleRevision
            | DomainError::PlanHashMismatch
            | DomainError::StaleRequest
            | DomainError::StaleTarget(_)
            | DomainError::RequestConflict(_)
            | DomainError::InvalidTransition(_)
            | DomainError::QueueConflict(_) => Self::Conflict(error.to_string()),
            DomainError::UnknownPlan(_)
            | DomainError::UnknownRequest(_)
            | DomainError::UnknownTask(_)
            | DomainError::UnknownAttempt(_) => Self::NotFound(error.to_string()),
            other => Self::Validation(other.to_string()),
        }
    }
}

/// Durable proof that a command was committed. Contains no credentials.
/// `payload_hash` lets a replay distinguish the same payload (return this
/// receipt) from a different payload reusing the command id (conflict).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub command_id: CommandId,
    pub run_id: RunId,
    pub revision: Revision,
    pub result: String,
    pub payload_hash: ContentHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutboxStatus {
    Pending,
    Dispatching,
    Completed,
    UnknownOutcome,
    Failed,
}

impl OutboxStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Dispatching => "Dispatching",
            Self::Completed => "Completed",
            Self::UnknownOutcome => "UnknownOutcome",
            Self::Failed => "Failed",
        }
    }

    pub fn from_status_str(value: &str) -> Result<Self, AppError> {
        match value {
            "Pending" => Ok(Self::Pending),
            "Dispatching" => Ok(Self::Dispatching),
            "Completed" => Ok(Self::Completed),
            "UnknownOutcome" => Ok(Self::UnknownOutcome),
            "Failed" => Ok(Self::Failed),
            other => Err(AppError::Storage(format!("unknown outbox status: {other}"))),
        }
    }
}

/// A persisted intention to perform an external effect. An intent is not
/// proof that the external effect happened; only dispatch evidence can move
/// it to `Completed`, and an ambiguous send becomes `UnknownOutcome`, never
/// `Completed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxIntent {
    pub id: IntentId,
    pub run_id: RunId,
    pub effect: Effect,
    pub status: OutboxStatus,
}

/// One atomic unit of persistence: snapshot, events, outbox intents and the
/// command receipt are written in a single transaction, or none of them are.
#[derive(Clone, Debug, PartialEq)]
pub struct CommitBatch {
    pub actor: ActorId,
    pub command_id: CommandId,
    pub payload_hash: ContentHash,
    pub expected_revision: Revision,
    pub next_state: RunState,
    pub events: Vec<Event>,
    pub intents: Vec<OutboxIntent>,
    pub receipt: Receipt,
}

/// Why a dispatch did not produce a usable external reference. A transport
/// loss after the send is `OutcomeUnknown` by default: Central has no
/// exactly-once guarantee from the outbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchError {
    DefinitelyNotSent(String),
    OutcomeUnknown(String),
    Rejected(String),
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DefinitelyNotSent(msg) => write!(f, "definitely not sent: {msg}"),
            Self::OutcomeUnknown(msg) => write!(f, "dispatch outcome unknown: {msg}"),
            Self::Rejected(msg) => write!(f, "dispatch rejected: {msg}"),
        }
    }
}

impl std::error::Error for DispatchError {}

/// Capability feature advertised by gateways that enforce a verified
/// read-only workspace posture for discussion sessions.
pub const WORKSPACE_READ_ONLY_FEATURE: &str = "workspace:read-only";
/// Capability feature advertised by gateways that can mount an internal
/// loopback Streamable HTTP MCP bridge server per session.
pub const MCP_STREAMABLE_HTTP_FEATURE: &str = "mcp:streamable-http";
/// Capability feature advertised by gateways that cannot mount the internal
/// loopback MCP bridge server on read-only workspace sessions.
pub const MCP_READ_ONLY_UNSUPPORTED_FEATURE: &str = "mcp:read-only-unsupported";
/// Capability feature advertised by gateways that wait/pull turn output
/// synchronously on tool or turn calls (e.g. ACP).
pub const DELIVERY_PULL_FEATURE: &str = "delivery:pull";
/// Capability feature advertised by gateways that stream events/pushes
/// asynchronously (e.g. Codex app-server).
pub const DELIVERY_PUSH_FEATURE: &str = "delivery:push";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub provider: String,
    pub supports_resume: bool,
    pub features: Vec<String>,
}

impl Capabilities {
    pub fn supports_workspace_read_only(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == WORKSPACE_READ_ONLY_FEATURE)
    }

    pub fn supports_mcp_streamable_http(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == MCP_STREAMABLE_HTTP_FEATURE)
    }

    pub fn supports_mcp_for(&self, workspace_read_only: bool) -> bool {
        self.supports_mcp_streamable_http()
            && !(workspace_read_only
                && self
                    .features
                    .iter()
                    .any(|f| f == MCP_READ_ONLY_UNSUPPORTED_FEATURE))
    }

    pub fn supports_delivery_push(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == DELIVERY_PUSH_FEATURE)
    }

    pub fn supports_delivery_pull(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == DELIVERY_PULL_FEATURE)
    }
}

/// Ephemeral loopback MCP server endpoint injected into a gateway session.
/// `bearer_token` is redacted in `Debug` output and never persisted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEndpoint {
    pub url: String,
    pub bearer_token: String,
    pub server_name: String,
}

impl fmt::Debug for McpEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpEndpoint")
            .field("url", &self.url)
            .field("bearer_token", &"[redacted]")
            .field("server_name", &self.server_name)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub provider: String,
    pub instance_epoch: String,
    pub thread_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRef {
    pub session: SessionRef,
    pub turn_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRequestKey {
    pub session: SessionRef,
    pub turn_id: String,
    pub item_id: String,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSession {
    pub attempt_id: AttemptId,
    pub profile: ResolvedProfile,
    pub workspace: String,
    #[serde(default)]
    pub workspace_read_only: bool,
    pub resume_from: Option<SessionRef>,
    #[serde(default, skip_serializing)]
    pub mcp_endpoint: Option<McpEndpoint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendTurn {
    pub session: SessionRef,
    pub attempt_id: AttemptId,
    pub input: String,
    pub output_schema: Option<String>,
    pub command_id: CommandId,
}

/// One answer to an external harness request. The scope is always
/// [`AnswerScope::Once`]: a reply is consumed by a single send and never
/// replayed. A `Secret` payload here is already resolved to plain text by the
/// caller — the durable intent is what carries the memory-only reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalAnswer {
    pub key: ExternalRequestKey,
    pub payload: AnswerPayload,
    pub scope: AnswerScope,
}

/// One normalized harness request waiting for a user reply. The preview is
/// redacted and truncated at the source; secret-bearing requests carry a
/// placeholder preview and `is_secret`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRequest {
    pub key: ExternalRequestKey,
    pub kind: InboxKind,
    pub preview: String,
    pub preview_hash: ContentHash,
    pub attempt_id: Option<AttemptId>,
    pub is_secret: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRef {
    pub attempt_id: AttemptId,
    pub session: SessionRef,
    pub turn: Option<TurnRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelObservation {
    pub cancelled: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileEvidence {
    pub attempt_id: AttemptId,
    pub status: AttemptStatus,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchSummary {
    pub dispatched: usize,
    pub unknown: usize,
    pub still_pending: usize,
}

/// Ephemeral live snapshot of one leader discussion turn (streaming text,
/// reasoning/thinking summary, and tool activities).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaderPreviewSnapshot {
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activities: Vec<central_domain::LeaderActivity>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoverySummary {
    pub runs_seen: usize,
    pub awaiting_resume: usize,
    pub unknown_outcome: usize,
    /// Per-run passive findings plus the required user actions. Empty for
    /// runs with nothing to report; `#[serde(default)]` keeps older
    /// snapshots decodable.
    #[serde(default)]
    pub details: Vec<RunRecovery>,
}

/// Passive recovery report for one run: what boot found and what the user
/// must do next. Findings never trigger inference, sends or promotions;
/// every entry names an explicit user action instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecovery {
    pub run_id: RunId,
    pub findings: Vec<String>,
    pub required_actions: Vec<String>,
}

/// Identity of a supervised OS process. PID alone is not enough on Windows:
/// the creation time and ownership/job id disambiguate a recycled PID. No OS
/// handle appears in application contracts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub created_at: Timestamp,
    pub ownership_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessSpec {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<String>,
    /// Extra environment for the child, applied on top of the daemon's own.
    /// Used for per-session harness secrets (e.g. the opencode server
    /// password); never logged, never persisted.
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessState {
    Running,
    Exited(i32),
    Unknown,
}

/// Canonical payload hash for command-id deduplication: SHA-256 of the
/// canonical JSON of the envelope's expected revision and command (the
/// command id itself is the dedup key, not part of the payload).
pub fn command_payload_hash(envelope: &CommandEnvelope) -> Result<ContentHash, AppError> {
    let payload = serde_json::json!({
        "expectedRevision": envelope.expected_revision,
        "command": envelope.command,
    });
    let canonical = serde_json::to_string(&payload)
        .map_err(|e| AppError::Validation(format!("cannot hash command payload: {e}")))?;
    let digest = Sha256::digest(canonical.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    Ok(ContentHash::from_hex(hex))
}

#[cfg(test)]
mod tests {
    use super::{
        Capabilities, McpEndpoint, OpenSession, DELIVERY_PULL_FEATURE, DELIVERY_PUSH_FEATURE,
        MCP_READ_ONLY_UNSUPPORTED_FEATURE, MCP_STREAMABLE_HTTP_FEATURE,
        WORKSPACE_READ_ONLY_FEATURE,
    };
    use central_domain::{AttemptId, ContentHash, ProfileId, ResolvedProfile};

    #[test]
    fn mcp_endpoint_debug_redacts_bearer_token() {
        let endpoint = McpEndpoint {
            url: "http://127.0.0.1:7878/mcp/central".to_string(),
            bearer_token: "super-secret-lease-token-123".to_string(),
            server_name: "central".to_string(),
        };
        let rendered = format!("{endpoint:?}");
        assert!(!rendered.contains("super-secret-lease-token-123"));
        assert!(rendered.contains("[redacted]"));
        assert!(rendered.contains("http://127.0.0.1:7878/mcp/central"));
    }

    #[test]
    fn open_session_deserializes_legacy_payload_without_mcp_endpoint_and_skips_serializing_token() {
        let legacy = serde_json::json!({
            "attempt_id": AttemptId::from_u128(10),
            "profile": ResolvedProfile {
                id: ProfileId::from_u128(1),
                provider: "codex".to_string(),
                model: "gpt-6-luna".to_string(),
                effort: "medium".to_string(),
                skills: vec![],
                subagents: vec![],
                permissions: vec![],
                fallbacks: vec![],
                hash: ContentHash::from_hex("a".repeat(64)),
            },
            "workspace": "/tmp/ws",
            "workspace_read_only": true,
            "resume_from": null
        });
        let mut parsed: OpenSession = serde_json::from_value(legacy).expect("legacy open session");
        assert!(parsed.mcp_endpoint.is_none());

        parsed.mcp_endpoint = Some(McpEndpoint {
            url: "http://127.0.0.1:7878/mcp/central".to_string(),
            bearer_token: "do-not-serialize-me".to_string(),
            server_name: "central".to_string(),
        });
        let encoded = serde_json::to_string(&parsed).expect("serialize open session");
        assert!(!encoded.contains("do-not-serialize-me"));
    }

    #[test]
    fn capabilities_report_mcp_and_delivery_features() {
        let caps = Capabilities {
            provider: "codex".to_string(),
            supports_resume: true,
            features: vec![
                WORKSPACE_READ_ONLY_FEATURE.to_string(),
                MCP_STREAMABLE_HTTP_FEATURE.to_string(),
                DELIVERY_PUSH_FEATURE.to_string(),
            ],
        };
        assert!(caps.supports_workspace_read_only());
        assert!(caps.supports_mcp_streamable_http());
        assert!(caps.supports_delivery_push());
        assert!(!caps.supports_delivery_pull());

        let pull_caps = Capabilities {
            provider: "acp".to_string(),
            supports_resume: false,
            features: vec![DELIVERY_PULL_FEATURE.to_string()],
        };
        assert!(pull_caps.supports_delivery_pull());
        assert!(!pull_caps.supports_mcp_streamable_http());
    }

    #[test]
    fn supports_mcp_for_respects_read_only_unsupported_flag() {
        let full = Capabilities {
            provider: "codex".to_string(),
            supports_resume: true,
            features: vec![MCP_STREAMABLE_HTTP_FEATURE.to_string()],
        };
        assert!(full.supports_mcp_for(false));
        assert!(full.supports_mcp_for(true));

        let hybrid = Capabilities {
            provider: "agy".to_string(),
            supports_resume: false,
            features: vec![
                MCP_STREAMABLE_HTTP_FEATURE.to_string(),
                MCP_READ_ONLY_UNSUPPORTED_FEATURE.to_string(),
            ],
        };
        assert!(hybrid.supports_mcp_for(false));
        assert!(!hybrid.supports_mcp_for(true));

        let no_mcp = Capabilities {
            provider: "acp".to_string(),
            supports_resume: false,
            features: vec![MCP_READ_ONLY_UNSUPPORTED_FEATURE.to_string()],
        };
        assert!(!no_mcp.supports_mcp_for(false));
        assert!(!no_mcp.supports_mcp_for(true));
    }
}
