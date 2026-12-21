use serde::{Deserialize, Serialize};

use crate::{
    quality::QualityDecision, revision::ReuseDecision, ActorId, ApplyProbeSummary, AttemptId,
    ContentHash, DriftReason, ExecutionValidity, InboxKind, InboxOutcome, PlanHash, ProfileId,
    ProfileRole, RunId, TaskId, Timestamp, VerificationOutcome, WorldRevision,
};

/// Default for [`Event::VerificationDisputed::decision`] when decoding
/// event rows written before P4: the routing answer of a dispute was
/// always [`QualityDecision::Disputed`], so old rows decode to exactly
/// what the code that wrote them meant. (P4 replay-compat ledger item.)
fn default_disputed_decision() -> QualityDecision {
    QualityDecision::Disputed
}

fn default_content_hash() -> ContentHash {
    ContentHash::from_hex("")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    RunCreated {
        run_id: RunId,
        goal: String,
        repository: String,
        by: ActorId,
        at: Timestamp,
    },
    PlanProposed {
        run_id: RunId,
        plan_hash: PlanHash,
        by: ActorId,
        at: Timestamp,
    },
    PlanApproved {
        run_id: RunId,
        plan_hash: PlanHash,
        by: ActorId,
        at: Timestamp,
    },
    RunPaused {
        run_id: RunId,
        by: ActorId,
        at: Timestamp,
    },
    RunStopped {
        run_id: RunId,
        by: ActorId,
        at: Timestamp,
    },
    RunResumed {
        run_id: RunId,
        by: ActorId,
        at: Timestamp,
    },
    /// One harness request persisted before any UI notice. The event names
    /// the canonical key only; the full entry (with its redacted preview)
    /// lives in the snapshot.
    InboxRequestRecorded {
        run_id: RunId,
        key: String,
        kind: InboxKind,
        by: ActorId,
        at: Timestamp,
    },
    /// A pending entry was answered; the response travels as an outbox
    /// intent. The event carries no answer payload: secrets stay memory-only.
    InboxAnswered {
        run_id: RunId,
        key: String,
        outcome: InboxOutcome,
        by: ActorId,
        at: Timestamp,
    },
    /// An answered entry was confirmed by a harness observation.
    InboxResolved {
        run_id: RunId,
        key: String,
        by: ActorId,
        at: Timestamp,
    },
    /// One harness observation persisted; passive reconcile input.
    ObservationRecorded {
        run_id: RunId,
        attempt_id: AttemptId,
        dedup_key: String,
        at: Timestamp,
    },
    /// One attempt queued for a task; carries no input (inputs live in
    /// the snapshot, never in the journal).
    AttemptQueued {
        run_id: RunId,
        attempt_id: AttemptId,
        task: TaskId,
        by: ActorId,
        at: Timestamp,
    },
    /// A queued attempt started dispatching, before any agent call.
    AttemptDispatching {
        run_id: RunId,
        attempt_id: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// A dispatching attempt is confirmed running in a harness session.
    AttemptRunning {
        run_id: RunId,
        attempt_id: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// A dispatch outcome is ambiguous; the attempt holds its claims.
    AttemptUnknown {
        run_id: RunId,
        attempt_id: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// A definitely-unsent attempt returned to queued.
    AttemptRequeued {
        run_id: RunId,
        attempt_id: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// A refused attempt reached its terminal state; claims released.
    AttemptFailed {
        run_id: RunId,
        attempt_id: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// A leader review turn closed after its output returned. The task
    /// keeps its status: this releases the task cover so the waiting
    /// worker can dispatch, nothing more.
    LeaderReviewCompleted {
        run_id: RunId,
        attempt_id: AttemptId,
        task: TaskId,
        by: ActorId,
        at: Timestamp,
    },
    /// A mechanical Git integration moved the good ref by
    /// compare-and-swap after every approved check passed. The event
    /// carries the full receipt: candidate, previous and new head, and
    /// the check-evidence hashes the promotion rests on.
    IntegrationPromoted {
        run_id: RunId,
        task_id: TaskId,
        attempt_id: AttemptId,
        candidate_commit: String,
        previous_head: String,
        new_head: String,
        check_evidence: Vec<String>,
        by: ActorId,
        at: Timestamp,
    },
    /// A run-wide profile binding changed: which provider/model the
    /// named role resolves through from now on (`None` clears back to
    /// defer-when-unpinned). Attempts keep the profile they dispatched
    /// with; only later dispatches see the new default.
    RunProfileSet {
        run_id: RunId,
        role: ProfileRole,
        profile: Option<ProfileId>,
        by: ActorId,
        at: Timestamp,
    },
    /// A failed task reopened for recovery after a refused or
    /// retry-exhausted send.
    TaskReopened {
        run_id: RunId,
        task: TaskId,
        by: ActorId,
        at: Timestamp,
    },
    /// One safe retry deferred to a virtual-clock deadline.
    AttemptRetryDeferred {
        run_id: RunId,
        attempt_id: AttemptId,
        not_before: Timestamp,
        retries_used: u32,
        by: ActorId,
        at: Timestamp,
    },
    /// The run's shared limits were set (actor recorded for audit).
    LimitsSet {
        run_id: RunId,
        by: ActorId,
        at: Timestamp,
    },
    /// One usage report folded into the shared ledger.
    UsageReconciled {
        run_id: RunId,
        dedup_key: String,
        by: ActorId,
        at: Timestamp,
    },
    /// One missing-final entry resolved by explicit user decision.
    UsageGapResolved {
        run_id: RunId,
        missing_key: String,
        by: ActorId,
        at: Timestamp,
    },
    /// A quota/auth fallback: the old attempt confirmed stopped, the new
    /// attempt continuing on the fallback profile. This event is the
    /// durable user notification.
    FallbackTaken {
        run_id: RunId,
        task: TaskId,
        old_attempt: AttemptId,
        new_attempt: AttemptId,
        profile: ProfileId,
        by: ActorId,
        at: Timestamp,
    },
    /// One verifier verdict was judged: what was judged (exact subject),
    /// how it routed, and where the task stands. Append-only: later
    /// verdicts add events, never rewrite this one.
    VerificationSubmitted {
        run_id: RunId,
        task: TaskId,
        attempt_id: AttemptId,
        outcome: VerificationOutcome,
        decision: QualityDecision,
        by: ActorId,
        at: Timestamp,
    },
    /// One verdict was disputed with a reason. The task stays parked for
    /// verification; the count audits the approved-allowance policy. The
    /// routing answer is always [`QualityDecision::Disputed`]: the dispute
    /// opens one independent re-review inside the approved allowance, else
    /// the user decides (planned at the application layer).
    VerificationDisputed {
        run_id: RunId,
        task: TaskId,
        reason: String,
        disputes_used: u8,
        #[serde(default = "default_disputed_decision")]
        decision: QualityDecision,
        by: ActorId,
        at: Timestamp,
    },
    /// One repair attempt queued, linked to the predecessor attempt whose
    /// candidate failed verification.
    RepairAttemptQueued {
        run_id: RunId,
        attempt_id: AttemptId,
        task: TaskId,
        predecessor: AttemptId,
        by: ActorId,
        at: Timestamp,
    },
    /// An immutable revision proposal committed: the base it revises,
    /// the proposed hash and every task it holds, in stable order.
    PlanRevisionProposed {
        run_id: RunId,
        base_plan: PlanHash,
        plan_hash: PlanHash,
        impacted: Vec<TaskId>,
        by: ActorId,
        at: Timestamp,
    },
    /// A revision proposal activated by the user: the base it replaced
    /// and every acceptance its data changes invalidated, in stable order.
    PlanRevisionApproved {
        run_id: RunId,
        base_plan: PlanHash,
        plan_hash: PlanHash,
        invalidated: Vec<TaskId>,
        by: ActorId,
        at: Timestamp,
    },
    /// A result from a superseded revision quarantined with its
    /// original provenance. The active revision is untouched; reuse
    /// waits for an explicit assessment.
    StaleCandidateRecorded {
        run_id: RunId,
        attempt_id: AttemptId,
        task: TaskId,
        bound_plan: PlanHash,
        candidate: ContentHash,
        by: ActorId,
        at: Timestamp,
    },
    /// One quarantined result assessed: what it may become under the
    /// active revision. History is append-only; the assessment never
    /// rewrites the quarantined provenance.
    ///
    /// Replay note (P4 ledger): this variant and
    /// [`Event::StaleCandidateRecorded`] were introduced in unreleased P3
    /// with their full field set — no released event log predates them, so
    /// there are no old rows missing fields. If a field is ever added to
    /// either variant after the P4 release, it must carry
    /// `#[serde(default)]` (or a documented migration) before shipping.
    ReuseAssessed {
        run_id: RunId,
        attempt_id: AttemptId,
        decision: ReuseDecision,
        by: ActorId,
        at: Timestamp,
    },
    /// One worker result durably recorded: the attempt completed with the
    /// sealed candidate, and its task parks in `AwaitingVerification`.
    /// Recording never marks a task `Succeeded` — only an independent
    /// verifier verdict via `SubmitVerification` can do that.
    WorkerResultRecorded {
        run_id: RunId,
        attempt_id: AttemptId,
        task: TaskId,
        input_hash: ContentHash,
        candidate_hash: ContentHash,
        criteria_hash: ContentHash,
        by: ActorId,
        at: Timestamp,
    },
    /// External repository world state advanced to `world_revision`.
    WorldStateObserved {
        run_id: RunId,
        world_revision: WorldRevision,
        source_kind: String,
        head_ref: String,
        dirty_fingerprint: String,
        touched_paths_count: usize,
        at: Timestamp,
    },
    /// A worker attempt's execution validity transitioned.
    AttemptValidityChanged {
        run_id: RunId,
        attempt_id: AttemptId,
        from: ExecutionValidity,
        to: ExecutionValidity,
        reason: DriftReason,
        drifted_paths: Vec<String>,
        world_revision: WorldRevision,
        at: Timestamp,
    },
    /// The run's drift policy was updated by the user.
    DriftPolicySet {
        run_id: RunId,
        auto_cancel_on_stale: bool,
        max_auto_restarts_per_task: u8,
        pattern_count: usize,
        by: ActorId,
        at: Timestamp,
    },
    /// A stale or uncertain attempt was restarted with a fresh queued attempt.
    StaleAttemptRestarted {
        run_id: RunId,
        task: TaskId,
        old_attempt: AttemptId,
        new_attempt: AttemptId,
        world_revision: WorldRevision,
        by: ActorId,
        at: Timestamp,
    },
    /// A task whose stale attempt was cancelled reopened as `Ready` for a
    /// clean retry on the current world.
    TaskReopenedForDrift {
        run_id: RunId,
        task_id: TaskId,
        cancelled_attempt: AttemptId,
        world_revision: WorldRevision,
        drifted_paths: Vec<String>,
        at: Timestamp,
    },
    /// Auto-restart cap reached after a drift-driven cancellation; task is
    /// parked `Blocked` and added to `drift_blocked_tasks`.
    TaskDriftAutoRestartCapped {
        run_id: RunId,
        task_id: TaskId,
        cancelled_attempt: AttemptId,
        world_revision: WorldRevision,
        at: Timestamp,
    },
    /// A clean-apply probe outcome was recorded for a drifted stale candidate.
    ApplyProbeRecorded {
        run_id: RunId,
        attempt_id: AttemptId,
        world_revision: WorldRevision,
        probe: ApplyProbeSummary,
        at: Timestamp,
    },
    /// A drifted stale candidate was re-verified against `world_revision`.
    DriftReverified {
        run_id: RunId,
        task_id: TaskId,
        attempt_id: AttemptId,
        world_revision: WorldRevision,
        #[serde(default = "default_content_hash")]
        input_hash: ContentHash,
        candidate_hash: ContentHash,
        #[serde(default = "default_content_hash")]
        criteria_hash: ContentHash,
        check_evidence: Vec<String>,
        at: Timestamp,
    },
}

impl Event {
    /// The run this event belongs to.
    pub fn run_id(&self) -> RunId {
        match self {
            Self::RunCreated { run_id, .. }
            | Self::PlanProposed { run_id, .. }
            | Self::PlanApproved { run_id, .. }
            | Self::RunPaused { run_id, .. }
            | Self::RunStopped { run_id, .. }
            | Self::RunResumed { run_id, .. }
            | Self::InboxRequestRecorded { run_id, .. }
            | Self::InboxAnswered { run_id, .. }
            | Self::InboxResolved { run_id, .. }
            | Self::ObservationRecorded { run_id, .. }
            | Self::AttemptQueued { run_id, .. }
            | Self::AttemptDispatching { run_id, .. }
            | Self::AttemptRunning { run_id, .. }
            | Self::AttemptUnknown { run_id, .. }
            | Self::AttemptRequeued { run_id, .. }
            | Self::AttemptFailed { run_id, .. }
            | Self::LeaderReviewCompleted { run_id, .. }
            | Self::TaskReopened { run_id, .. }
            | Self::AttemptRetryDeferred { run_id, .. }
            | Self::LimitsSet { run_id, .. }
            | Self::UsageReconciled { run_id, .. }
            | Self::UsageGapResolved { run_id, .. }
            | Self::FallbackTaken { run_id, .. }
            | Self::VerificationSubmitted { run_id, .. }
            | Self::VerificationDisputed { run_id, .. }
            | Self::RepairAttemptQueued { run_id, .. }
            | Self::PlanRevisionProposed { run_id, .. }
            | Self::PlanRevisionApproved { run_id, .. }
            | Self::StaleCandidateRecorded { run_id, .. }
            | Self::ReuseAssessed { run_id, .. }
            | Self::WorkerResultRecorded { run_id, .. }
            | Self::IntegrationPromoted { run_id, .. }
            | Self::RunProfileSet { run_id, .. }
            | Self::WorldStateObserved { run_id, .. }
            | Self::AttemptValidityChanged { run_id, .. }
            | Self::DriftPolicySet { run_id, .. }
            | Self::StaleAttemptRestarted { run_id, .. }
            | Self::TaskReopenedForDrift { run_id, .. }
            | Self::TaskDriftAutoRestartCapped { run_id, .. }
            | Self::ApplyProbeRecorded { run_id, .. }
            | Self::DriftReverified { run_id, .. } => *run_id,
        }
    }

    /// When the decision committed this event (UTC ms).
    pub fn at(&self) -> Timestamp {
        match self {
            Self::RunCreated { at, .. }
            | Self::PlanProposed { at, .. }
            | Self::PlanApproved { at, .. }
            | Self::RunPaused { at, .. }
            | Self::RunStopped { at, .. }
            | Self::RunResumed { at, .. }
            | Self::InboxRequestRecorded { at, .. }
            | Self::InboxAnswered { at, .. }
            | Self::InboxResolved { at, .. }
            | Self::ObservationRecorded { at, .. }
            | Self::AttemptQueued { at, .. }
            | Self::AttemptDispatching { at, .. }
            | Self::AttemptRunning { at, .. }
            | Self::AttemptUnknown { at, .. }
            | Self::AttemptRequeued { at, .. }
            | Self::AttemptFailed { at, .. }
            | Self::LeaderReviewCompleted { at, .. }
            | Self::TaskReopened { at, .. }
            | Self::AttemptRetryDeferred { at, .. }
            | Self::LimitsSet { at, .. }
            | Self::UsageReconciled { at, .. }
            | Self::UsageGapResolved { at, .. }
            | Self::FallbackTaken { at, .. }
            | Self::VerificationSubmitted { at, .. }
            | Self::VerificationDisputed { at, .. }
            | Self::RepairAttemptQueued { at, .. }
            | Self::PlanRevisionProposed { at, .. }
            | Self::PlanRevisionApproved { at, .. }
            | Self::StaleCandidateRecorded { at, .. }
            | Self::ReuseAssessed { at, .. }
            | Self::WorkerResultRecorded { at, .. }
            | Self::IntegrationPromoted { at, .. }
            | Self::RunProfileSet { at, .. }
            | Self::WorldStateObserved { at, .. }
            | Self::AttemptValidityChanged { at, .. }
            | Self::DriftPolicySet { at, .. }
            | Self::StaleAttemptRestarted { at, .. }
            | Self::TaskReopenedForDrift { at, .. }
            | Self::TaskDriftAutoRestartCapped { at, .. }
            | Self::ApplyProbeRecorded { at, .. }
            | Self::DriftReverified { at, .. } => *at,
        }
    }
}

/// Intended side effects for the application layer to persist as outbox
/// intents. Domain decision itself performs zero IO.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    CancelAttempt {
        attempt_id: AttemptId,
    },
    /// Send one external answer to the harness. A `Secret` payload carries a
    /// random memory-only reference, never the credential, so the durable
    /// intent is safe to persist; the application resolves the reference at
    /// dispatch and sends nothing when the vault no longer holds it.
    RespondToRequest {
        key: crate::InboxKey,
        payload: crate::AnswerPayload,
        scope: crate::AnswerScope,
        attempt_id: Option<AttemptId>,
    },
}
