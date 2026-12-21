//! Application orchestration helpers for execution validity and external drift.

use std::path::{Path, PathBuf};

use central_domain::{
    Actor, ApplyProbeSummary, AttemptId, ChangeSource, Command, CommandEnvelope, CommandId,
    ContentHash, Event, ExternalChange, IntegrationCheck, ReuseDecision, Revision, RunState,
    StaleReason, TaskId, TaskKind, WorldRevision, WorldSnapshot,
};

use crate::contracts::{command_payload_hash, AppError, Receipt};
use crate::handover::WorkerResultV1;
use crate::ports::checks::{CheckRequest, CheckRunner};
use crate::ports::drift::{ApplyProbe, ObservedWorld, WorldObserver};
use crate::ports::workspace::{CandidateRef, WorkspaceManager, WorkspaceRef};
use crate::redaction::{is_sensitive_path, redact_text};
use crate::verification::{self, SealedCandidate};
use crate::Runtime;

/// Hard size cap for generated drift handover prompts (32 KiB).
pub const MAX_DRIFT_HANDOVER_BYTES: usize = 32 * 1024;
const DEFAULT_REVERIFY_CHECK_TIMEOUT_MS: u64 = 60_000;
const MAX_DRIFT_CAS_RETRIES: usize = 4;

/// Latest durable `(input_hash, candidate_hash, criteria_hash)` seal for `task`,
/// folding both `Event::WorkerResultRecorded` and `Event::DriftReverified`.
pub(crate) fn latest_task_seal_from_events(
    events: impl IntoIterator<Item = Event>,
    task: TaskId,
) -> Option<(ContentHash, ContentHash, ContentHash)> {
    let mut sealed = None;
    for event in events {
        match event {
            Event::WorkerResultRecorded {
                task: event_task,
                input_hash,
                candidate_hash,
                criteria_hash,
                ..
            } if event_task == task => {
                sealed = Some((input_hash, candidate_hash, criteria_hash));
            }
            Event::DriftReverified {
                task_id: event_task,
                input_hash,
                candidate_hash,
                criteria_hash,
                ..
            } if event_task == task => {
                sealed = Some((input_hash, candidate_hash, criteria_hash));
            }
            _ => {}
        }
    }
    sealed
}

fn head_covered_in_changes(state: &RunState, base_head: &str) -> bool {
    let prefix = format!("{base_head}:");
    state
        .recent_external_changes
        .iter()
        .any(|ch| ch.from_fingerprint.starts_with(&prefix))
}

/// Returns `true` when `attempt_id` has a reverified external-drift candidate
/// bound to an explicit `candidate_commit` whose validity is currently `Valid`.
pub fn has_reverified_external_drift_candidate(state: &RunState, attempt_id: AttemptId) -> bool {
    let Some(cand) = state.stale_candidates.get(&attempt_id) else {
        return false;
    };
    matches!(cand.reason, StaleReason::ExternalDrift { .. })
        && cand.reuse == ReuseDecision::VerifyAgain
        && cand.candidate_commit.is_some()
        && state
            .attempt_validity
            .get(&attempt_id)
            .is_some_and(|v| v.validity.is_valid())
}

/// Resolve the exact [`CandidateRef`] to integrate for `attempt_id`.
///
/// When `attempt_id` has a reverified `StaleCandidate(ExternalDrift)` with
/// `ReuseDecision::VerifyAgain`, `candidate_commit == Some(sha)`, and `Valid`
/// execution validity, materialize and verify that exact commit instead of
/// blindly calling `seal_live(attempt_id)` on the old un-rebased worktree.
/// Fails with `AppError::Conflict` if that commit cannot be materialized or
/// verified.
pub async fn resolve_integration_candidate(
    state: &RunState,
    workspace: &dyn WorkspaceManager,
    attempt_id: AttemptId,
) -> Result<CandidateRef, AppError> {
    if has_reverified_external_drift_candidate(state, attempt_id) {
        let commit = state.stale_candidates[&attempt_id]
            .candidate_commit
            .as_deref()
            .unwrap_or("");
        if commit.trim().is_empty() {
            return Err(AppError::Conflict(format!(
                "reverified candidate for attempt {attempt_id} has an empty candidate_commit; refusing to fall back to old worktree"
            )));
        }
        let candidate = workspace
            .seal_existing_commit(attempt_id, &state.repository, commit)
            .await
            .map_err(|err| {
                AppError::Conflict(format!(
                    "cannot materialize reverified candidate commit {commit} for attempt {attempt_id}: {err}"
                ))
            })?;
        workspace.verify_seal(&candidate).await.map_err(|err| {
            AppError::Conflict(format!(
                "cannot verify reverified candidate commit {commit} for attempt {attempt_id}: {err}"
            ))
        })?;
        return Ok(candidate);
    }
    workspace.seal_live(attempt_id).await
}

/// Fail closed with `AppError::Conflict` (`code() == "stale_target"`) if any
/// candidate attempt has non-valid execution validity (re-evaluating against
/// live `recent_external_changes` so post-`Succeeded` pre-integration drift is
/// caught even when the cached validity record is still `Valid`).
pub fn pre_promotion_validity_gate(
    state: &RunState,
    candidate_attempts: &[AttemptId],
) -> Result<(), AppError> {
    for attempt in candidate_attempts {
        if let Some(val_rec) = state.attempt_validity.get(attempt) {
            let evaluated = central_domain::reevaluate_with_footprint(
                val_rec,
                &state.recent_external_changes,
                state.oldest_retained_world_revision,
                &state.drift_policy,
            );
            if !evaluated.is_valid() {
                return Err(AppError::Conflict(format!(
                    "stale target: candidate attempt {attempt} is {evaluated:?} due to external drift; integration refused"
                )));
            }
            if val_rec.base_world.revision == WorldRevision(0) {
                if let Some(world) = state.world_state.as_ref() {
                    if !val_rec.base_world.head_ref.is_empty()
                        && !world.head_ref.is_empty()
                        && val_rec.base_world.head_ref != world.head_ref
                        && !head_covered_in_changes(state, &val_rec.base_world.head_ref)
                    {
                        return Err(AppError::Conflict(format!(
                            "stale target: candidate attempt {attempt} has lagging base {} vs current head {} with unrecorded drift; integration refused",
                            val_rec.base_world.head_ref, world.head_ref
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Observe the repository world (or reuse `cached_observed`) and commit
/// `Command::RecordExternalChange` as `Actor::system` when this is the first
/// snapshot or `(head_ref, dirty_fingerprint)` changed.
pub async fn record_external_change_if_drifted(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    repo_root: &Path,
    source: ChangeSource,
    source_kind: &str,
    cached_observed: Option<&ObservedWorld>,
) -> Result<Option<WorldRevision>, AppError> {
    let observed = match cached_observed {
        Some(cached) => cached.clone(),
        None => {
            observer
                .observe_snapshot(repo_root, runtime.clock().now())
                .await?
        }
    };
    for attempt_idx in 0..MAX_DRIFT_CAS_RETRIES {
        let Some(state) = runtime.store().load(runtime.run_id()).await? else {
            return Err(AppError::NotFound(format!(
                "run {} not found",
                runtime.run_id()
            )));
        };
        let (from_fp, effective_source, touched_paths) = match state.world_state.as_ref() {
            None => {
                let mut touched = std::collections::BTreeSet::new();
                let mut eff_source = source.clone();
                let empty_dirty = std::collections::BTreeMap::new();
                let base_heads: std::collections::BTreeSet<&str> = state
                    .attempt_validity
                    .values()
                    .map(|rec| rec.base_world.head_ref.as_str())
                    .filter(|head| !head.is_empty())
                    .collect();
                for base_head in base_heads {
                    let paths = observer
                        .diff_paths(
                            repo_root,
                            base_head,
                            &observed.snapshot.head_ref,
                            &empty_dirty,
                            &observed.dirty_digests,
                        )
                        .await?;
                    touched.extend(paths);
                    if eff_source == ChangeSource::WorkingTreeDirty
                        && base_head != observed.snapshot.head_ref
                    {
                        eff_source = ChangeSource::RepositoryHead;
                    }
                }
                (String::new(), eff_source, touched)
            }
            Some(prev) => {
                if prev.head_ref == observed.snapshot.head_ref
                    && prev.dirty_fingerprint == observed.snapshot.dirty_fingerprint
                {
                    let lagging_head = state
                        .attempt_validity
                        .values()
                        .find(|rec| {
                            rec.base_world.revision == WorldRevision(0)
                                && !rec.base_world.head_ref.is_empty()
                                && rec.base_world.head_ref != observed.snapshot.head_ref
                                && !head_covered_in_changes(&state, &rec.base_world.head_ref)
                        })
                        .map(|rec| rec.base_world.head_ref.clone());
                    let Some(base_head) = lagging_head else {
                        return Ok(None);
                    };
                    let empty_dirty = std::collections::BTreeMap::new();
                    let touched = observer
                        .diff_paths(
                            repo_root,
                            &base_head,
                            &observed.snapshot.head_ref,
                            &empty_dirty,
                            &observed.dirty_digests,
                        )
                        .await?;
                    (
                        format!("{base_head}:"),
                        ChangeSource::RepositoryHead,
                        touched,
                    )
                } else {
                    let mut touched = observer
                        .diff_paths(
                            repo_root,
                            &prev.head_ref,
                            &observed.snapshot.head_ref,
                            &prev.dirty_digests,
                            &observed.dirty_digests,
                        )
                        .await?;
                    let mut eff_source = if source == ChangeSource::WorkingTreeDirty
                        && prev.head_ref != observed.snapshot.head_ref
                    {
                        ChangeSource::RepositoryHead
                    } else {
                        source.clone()
                    };
                    let empty_dirty = std::collections::BTreeMap::new();
                    let lagging_heads: std::collections::BTreeSet<&str> = state
                        .attempt_validity
                        .values()
                        .filter(|rec| {
                            rec.base_world.revision == WorldRevision(0)
                                && !rec.base_world.head_ref.is_empty()
                                && rec.base_world.head_ref != observed.snapshot.head_ref
                                && !head_covered_in_changes(&state, &rec.base_world.head_ref)
                        })
                        .map(|rec| rec.base_world.head_ref.as_str())
                        .collect();
                    for base_head in lagging_heads {
                        let extra = observer
                            .diff_paths(
                                repo_root,
                                base_head,
                                &observed.snapshot.head_ref,
                                &empty_dirty,
                                &observed.dirty_digests,
                            )
                            .await?;
                        touched.extend(extra);
                        if eff_source == ChangeSource::WorkingTreeDirty {
                            eff_source = ChangeSource::RepositoryHead;
                        }
                    }
                    (
                        format!("{}:{}", prev.head_ref, prev.dirty_fingerprint),
                        eff_source,
                        touched,
                    )
                }
            }
        };
        let now = runtime.clock().now();
        let snapshot = WorldSnapshot {
            revision: state.world_revision,
            source_kind: source_kind.to_string(),
            head_ref: observed.snapshot.head_ref.clone(),
            dirty_fingerprint: observed.snapshot.dirty_fingerprint.clone(),
            dirty_digests: observed.dirty_digests.clone(),
            observed_at: now,
        };
        let to_fp = format!("{}:{}", snapshot.head_ref, snapshot.dirty_fingerprint);
        let change = ExternalChange {
            world_revision: state.world_revision,
            source: effective_source,
            from_fingerprint: from_fp,
            to_fingerprint: to_fp,
            touched_paths,
            at: now,
        };
        match runtime
            .execute(
                Actor::system(runtime.system_actor_id()),
                CommandEnvelope {
                    id: runtime.ids().next_command_id(),
                    expected_revision: None,
                    command: Command::RecordExternalChange { snapshot, change },
                },
            )
            .await
        {
            Ok(_) => {
                let updated = runtime
                    .store()
                    .load(runtime.run_id())
                    .await?
                    .ok_or_else(|| {
                        AppError::NotFound(format!(
                            "run {} vanished after drift commit",
                            runtime.run_id()
                        ))
                    })?;
                return Ok(Some(updated.world_revision));
            }
            Err(err)
                if err.code() == "stale_revision" && attempt_idx + 1 < MAX_DRIFT_CAS_RETRIES =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("bounded retry loop always returns on final attempt")
}

/// Observe the repository after a successful `auto_integrate` promotion and
/// commit `Command::RecordExternalChange` with `ChangeSource::SiblingPromotion`
/// and the promoted commit's changed paths, retrying `stale_revision` up to
/// [`MAX_DRIFT_CAS_RETRIES`]. Never swallows errors.
pub async fn record_sibling_promotion_with_retry(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    repo_root: &Path,
    previous_head: &str,
    new_head: &str,
    fallback_base: &str,
) -> Result<WorldRevision, AppError> {
    let observed = observer
        .observe_snapshot(repo_root, runtime.clock().now())
        .await?;
    let diff_from = if previous_head.trim().is_empty() {
        fallback_base
    } else {
        previous_head
    };
    let touched_paths = observer
        .diff_paths(
            repo_root,
            diff_from,
            new_head,
            &std::collections::BTreeMap::new(),
            &std::collections::BTreeMap::new(),
        )
        .await?;
    for attempt_idx in 0..MAX_DRIFT_CAS_RETRIES {
        let Some(state) = runtime.store().load(runtime.run_id()).await? else {
            return Err(AppError::NotFound(format!(
                "run {} not found",
                runtime.run_id()
            )));
        };
        let now = runtime.clock().now();
        let snapshot = WorldSnapshot {
            revision: state.world_revision,
            source_kind: "sibling_promotion".to_string(),
            head_ref: observed.snapshot.head_ref.clone(),
            dirty_fingerprint: observed.snapshot.dirty_fingerprint.clone(),
            dirty_digests: observed.dirty_digests.clone(),
            observed_at: now,
        };
        let change = ExternalChange {
            world_revision: state.world_revision,
            source: ChangeSource::SiblingPromotion,
            from_fingerprint: previous_head.to_string(),
            to_fingerprint: new_head.to_string(),
            touched_paths: touched_paths.clone(),
            at: now,
        };
        match runtime
            .execute(
                Actor::system(runtime.system_actor_id()),
                CommandEnvelope {
                    id: runtime.ids().next_command_id(),
                    expected_revision: None,
                    command: Command::RecordExternalChange { snapshot, change },
                },
            )
            .await
        {
            Ok(_) => {
                let updated = runtime
                    .store()
                    .load(runtime.run_id())
                    .await?
                    .ok_or_else(|| {
                        AppError::NotFound(format!(
                            "run {} vanished after sibling promotion commit",
                            runtime.run_id()
                        ))
                    })?;
                return Ok(updated.world_revision);
            }
            Err(err)
                if err.code() == "stale_revision" && attempt_idx + 1 < MAX_DRIFT_CAS_RETRIES =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("bounded retry loop always returns on final attempt")
}

/// Inspect an attempt's live detached worktree (if tracked) and commit any
/// newly observed paths via `Command::UpdateAttemptFootprint` as `Actor::system`.
pub async fn refresh_attempt_footprint(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    workspace: &dyn WorkspaceManager,
    attempt: AttemptId,
) -> Result<Option<WorkspaceRef>, AppError> {
    let Some(ws_ref) = workspace.live_workspace_ref(attempt).await? else {
        return Ok(None);
    };
    let paths = observer
        .observed_worktree_paths(Path::new(&ws_ref.worktree), &ws_ref.base_commit)
        .await?;
    if !paths.is_empty() {
        for attempt_idx in 0..MAX_DRIFT_CAS_RETRIES {
            match runtime
                .execute(
                    Actor::system(runtime.system_actor_id()),
                    CommandEnvelope {
                        id: runtime.ids().next_command_id(),
                        expected_revision: None,
                        command: Command::UpdateAttemptFootprint {
                            attempt,
                            observed_paths: paths.clone(),
                        },
                    },
                )
                .await
            {
                Ok(_) => break,
                Err(err)
                    if err.code() == "stale_revision"
                        && attempt_idx + 1 < MAX_DRIFT_CAS_RETRIES =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }
    Ok(Some(ws_ref))
}

async fn record_apply_probe_with_retry(
    runtime: &Runtime,
    attempt: AttemptId,
    probe: ApplyProbeSummary,
    world_revision: WorldRevision,
) -> Result<Receipt, AppError> {
    for attempt_idx in 0..MAX_DRIFT_CAS_RETRIES {
        match runtime
            .execute(
                Actor::system(runtime.system_actor_id()),
                CommandEnvelope {
                    id: runtime.ids().next_command_id(),
                    expected_revision: None,
                    command: Command::RecordApplyProbe {
                        attempt,
                        probe: probe.clone(),
                        world_revision,
                    },
                },
            )
            .await
        {
            Ok(receipt) => return Ok(receipt),
            Err(err)
                if err.code() == "stale_revision" && attempt_idx + 1 < MAX_DRIFT_CAS_RETRIES =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("bounded retry loop always returns on final attempt")
}

/// Fence and commit an already-sealed worker result (shared by
/// [`commit_worker_result_fenced`] and `POST /v1/commands` when intercepting
/// `Command::RecordWorkerResult`):
/// 1. Checks idempotent receipt replay against the canonical payload hash
///    (excluding the non-deterministic daemon-generated `candidate_commit`).
/// 2. Validates run existence and (when no receipt exists yet) `expected_revision`.
/// 3. Observes latest repository world (`RecordExternalChange`) and refreshes
///    the attempt's worktree footprint (`UpdateAttemptFootprint`) as `Actor::system`
///    when the attempt exists in the run.
/// 4. Seals the live worktree (`seal_live`) — always overwriting any caller
///    `candidate_commit` (`None` for scratch-backed attempts).
/// 5. Commits `Command::RecordWorkerResult` with `command_id` (and
///    `expected_revision: None` so pre-check commits never self-conflict).
/// 6. If fencing created a `StaleCandidate(ExternalDrift)`, immediately runs
///    `probe_clean_apply` (or `Unavailable { reason: "no_git_worktree" }`) and
///    commits `Command::RecordApplyProbe` as `Actor::system` with CAS retries.
#[allow(clippy::too_many_arguments)]
pub async fn commit_worker_result_hashes_fenced(
    runtime: &Runtime,
    observer: Option<&dyn WorldObserver>,
    workspace: Option<&dyn WorkspaceManager>,
    actor: Actor,
    command_id: CommandId,
    expected_revision: Option<Revision>,
    attempt_id: AttemptId,
    input_hash: ContentHash,
    candidate_hash: ContentHash,
    criteria_hash: ContentHash,
) -> Result<Receipt, AppError> {
    let canonical_envelope = CommandEnvelope {
        id: command_id,
        expected_revision: None,
        command: Command::RecordWorkerResult {
            attempt: attempt_id,
            input_hash: input_hash.clone(),
            candidate_hash: candidate_hash.clone(),
            criteria_hash: criteria_hash.clone(),
            candidate_commit: None,
        },
    };
    let canonical_payload_hash = command_payload_hash(&canonical_envelope)?;

    let existing_receipt = runtime.store().receipt(actor.id, command_id).await?;
    if existing_receipt.is_some() {
        return runtime
            .execute_with_payload_hash(actor, canonical_envelope, canonical_payload_hash)
            .await;
    }

    let run_state = runtime
        .store()
        .load(runtime.run_id())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {} not found", runtime.run_id())))?;
    if let Some(expected) = expected_revision {
        if expected != run_state.revision {
            return Err(AppError::Conflict(format!(
                "expected revision {} but run is at revision {}",
                expected.0, run_state.revision.0
            )));
        }
    }

    if run_state.attempts.contains_key(&attempt_id) {
        if let Some(obs) = observer {
            if !run_state.repository.trim().is_empty() {
                record_external_change_if_drifted(
                    runtime,
                    obs,
                    Path::new(&run_state.repository),
                    ChangeSource::WorkingTreeDirty,
                    "worker_result_fence",
                    None,
                )
                .await?;
            }
            if let Some(ws) = workspace {
                refresh_attempt_footprint(runtime, obs, ws, attempt_id).await?;
            }
        }
    }

    let sealed_candidate_ref = match workspace {
        Some(ws) if run_state.attempts.contains_key(&attempt_id) => {
            match ws.seal_live(attempt_id).await {
                Ok(cand) => Some(cand),
                Err(AppError::NotFound(_)) => None,
                Err(other) => return Err(other),
            }
        }
        _ => None,
    };
    let candidate_commit = sealed_candidate_ref.as_ref().map(|c| c.commit.clone());

    let receipt = runtime
        .execute_with_payload_hash(
            actor,
            CommandEnvelope {
                id: command_id,
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt_id,
                    input_hash,
                    candidate_hash,
                    criteria_hash,
                    candidate_commit,
                },
            },
            canonical_payload_hash,
        )
        .await?;

    if let Some(after) = runtime.store().load(runtime.run_id()).await? {
        if let Some(cand) = after.stale_candidates.get(&attempt_id) {
            if matches!(cand.reason, StaleReason::ExternalDrift { .. })
                && cand.reuse != ReuseDecision::Discard
            {
                let probe_summary = match (observer, &sealed_candidate_ref, &after.world_state) {
                    (Some(obs), Some(cand_ref), Some(world))
                        if !after.repository.trim().is_empty()
                            && !cand_ref.parent.is_empty()
                            && !world.head_ref.is_empty()
                            && !cand_ref.commit.is_empty() =>
                    {
                        match obs
                            .probe_clean_apply(
                                Path::new(&after.repository),
                                &cand_ref.parent,
                                &world.head_ref,
                                &cand_ref.commit,
                            )
                            .await
                        {
                            Ok(probe) => probe.to_summary(),
                            Err(_) => ApplyProbeSummary::Unavailable {
                                reason: "probe_failed".to_string(),
                            },
                        }
                    }
                    _ => ApplyProbeSummary::Unavailable {
                        reason: "no_git_worktree".to_string(),
                    },
                };
                record_apply_probe_with_retry(
                    runtime,
                    attempt_id,
                    probe_summary,
                    after.world_revision,
                )
                .await?;
            }
        }
    }

    Ok(receipt)
}

/// Fence and commit a worker result:
/// 1. Validates report membership/containment before side effects.
/// 2. Delegates to [`commit_worker_result_hashes_fenced`] for world observation,
///    footprint refresh, daemon `seal_live`, `RecordWorkerResult`, and apply probing.
pub async fn commit_worker_result_fenced(
    runtime: &Runtime,
    observer: Option<&dyn WorldObserver>,
    workspace: Option<&dyn WorkspaceManager>,
    actor: Actor,
    attempt_id: AttemptId,
    report: WorkerResultV1,
) -> Result<(Receipt, SealedCandidate), AppError> {
    if report.attempt_id != attempt_id {
        return Err(AppError::Validation(format!(
            "report names attempt {} but the binding requires {attempt_id}",
            report.attempt_id
        )));
    }
    let run_state = runtime
        .store()
        .load(runtime.run_id())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {} not found", runtime.run_id())))?;
    let seal = verification::seal_candidate(&run_state, &report)?;
    let receipt = commit_worker_result_hashes_fenced(
        runtime,
        observer,
        workspace,
        actor,
        runtime.ids().next_command_id(),
        None,
        attempt_id,
        seal.input_hash.clone(),
        seal.candidate_hash.clone(),
        seal.criteria_hash.clone(),
    )
    .await?;
    Ok((receipt, seal))
}

/// Collect approved `IntegrationSpec` checks for `task_id` (on itself or on a
/// dependent `Integration` task in the active plan).
pub fn approved_checks_for_task(state: &RunState, task_id: TaskId) -> Vec<IntegrationCheck> {
    let Some(active) = state.active_plan.as_ref() else {
        return Vec::new();
    };
    let Some(plan_rev) = state.plans.get(active) else {
        return Vec::new();
    };
    let collect = |spec: &central_domain::IntegrationSpec| -> Vec<IntegrationCheck> {
        spec.baseline
            .iter()
            .chain(spec.affected.iter())
            .chain(spec.acceptance.iter())
            .cloned()
            .collect()
    };
    if let Some(plan_task) = plan_rev.document.tasks.iter().find(|t| t.id == task_id) {
        if let Some(spec) = plan_task.integration.as_ref() {
            if spec.check_count() > 0 {
                return collect(spec);
            }
        }
    }
    let mut checks = Vec::new();
    for plan_task in &plan_rev.document.tasks {
        if plan_task.kind == TaskKind::Integration
            && (plan_task.depends_on.contains(&task_id)
                || plan_task.data_depends_on.contains(&task_id))
        {
            if let Some(spec) = plan_task.integration.as_ref() {
                if spec.check_count() > 0 {
                    checks.extend(collect(spec));
                }
            }
        }
    }
    checks
}

/// Whether `task_id` has approved `IntegrationSpec` checks (on itself or on a
/// dependent `Integration` task in the active plan).
pub fn task_has_runnable_checks(state: &RunState, task_id: TaskId) -> bool {
    !approved_checks_for_task(state, task_id).is_empty()
}

struct TempWorktreeGuard {
    worktree: PathBuf,
    armed: bool,
}

impl TempWorktreeGuard {
    fn new(worktree: PathBuf) -> Self {
        Self {
            worktree,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempWorktreeGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // Best-effort cleanup if the reverify future is dropped/cancelled
        // before the awaited `observer.remove_temp_worktree` completes.
        let wt = &self.worktree;
        let Some(base) = wt.parent() else {
            return;
        };
        let wt_name = wt.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let base_name = base.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(uuid_suffix) = base_name.strip_prefix("central-drift-wt-") else {
            return;
        };
        let is_uuid = uuid_suffix.len() == 36
            && uuid_suffix.bytes().enumerate().all(|(idx, b)| {
                if matches!(idx, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        if wt_name != "wt" || !is_uuid {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(base) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return;
        }
        if let (Ok(canon_temp), Ok(canon_base)) =
            (std::env::temp_dir().canonicalize(), base.canonicalize())
        {
            if canon_base.parent() == Some(canon_temp.as_path()) {
                let _ = std::fs::remove_dir_all(&canon_base);
            }
        }
    }
}

type CheckRunnerFactory<'a> =
    Box<dyn FnOnce(&Path) -> Result<Box<dyn CheckRunner>, AppError> + Send + 'a>;

enum ReverifyRunner<'a> {
    Borrowed(&'a dyn CheckRunner),
    Factory(CheckRunnerFactory<'a>),
}

/// Re-probe and (on clean apply) re-verify a drifted stale candidate against the
/// latest world revision without calling `auto_integrate` or moving `good_ref`.
///
/// Post-completion drift that occurred after a `Valid` worker result (so no
/// `stale_candidates` entry exists) returns `AppError::Conflict` directing the
/// caller to recover via `RestartStaleAttempt`.
pub async fn reverify_stale_candidate(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    check_runner: Option<&dyn CheckRunner>,
    attempt_id: AttemptId,
) -> Result<(ApplyProbeSummary, bool, Receipt), AppError> {
    reverify_stale_candidate_inner(
        runtime,
        observer,
        check_runner.map(ReverifyRunner::Borrowed),
        attempt_id,
    )
    .await
}

/// Same as [`reverify_stale_candidate`], except the check runner is constructed
/// lazily from the freshly created isolated temporary detached worktree path so
/// `SupervisedCheckRunner`'s `work_root` stays scoped strictly to that single
/// worktree.
pub async fn reverify_stale_candidate_with_runner_factory<F, R>(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    make_runner: Option<F>,
    attempt_id: AttemptId,
) -> Result<(ApplyProbeSummary, bool, Receipt), AppError>
where
    F: FnOnce(&Path) -> Result<R, AppError> + Send,
    R: CheckRunner + 'static,
{
    let source = make_runner.map(|factory| {
        ReverifyRunner::Factory(Box::new(move |wt| {
            factory(wt).map(|runner| Box::new(runner) as Box<dyn CheckRunner>)
        }))
    });
    reverify_stale_candidate_inner(runtime, observer, source, attempt_id).await
}

async fn reverify_stale_candidate_inner(
    runtime: &Runtime,
    observer: &dyn WorldObserver,
    runner_source: Option<ReverifyRunner<'_>>,
    attempt_id: AttemptId,
) -> Result<(ApplyProbeSummary, bool, Receipt), AppError> {
    let initial = runtime
        .store()
        .load(runtime.run_id())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {} not found", runtime.run_id())))?;
    if !initial.repository.trim().is_empty() {
        record_external_change_if_drifted(
            runtime,
            observer,
            Path::new(&initial.repository),
            ChangeSource::WorkingTreeDirty,
            "drift_reverify",
            None,
        )
        .await?;
    }
    let state = runtime
        .store()
        .load(runtime.run_id())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {} vanished", runtime.run_id())))?;
    let cand = state.stale_candidates.get(&attempt_id).ok_or_else(|| {
        AppError::Conflict(format!(
            "attempt {attempt_id} has no stale candidate entry; post-completion drift without a quarantined candidate recovers via RestartStaleAttempt"
        ))
    })?;
    if !matches!(cand.reason, StaleReason::ExternalDrift { .. }) {
        return Err(AppError::Conflict(format!(
            "stale candidate for attempt {attempt_id} is not caused by external drift"
        )));
    }
    if cand.reuse == ReuseDecision::Discard {
        return Err(AppError::Conflict(format!(
            "stale candidate for attempt {attempt_id} has been discarded"
        )));
    }

    let base_commit = state
        .attempt_validity
        .get(&attempt_id)
        .map(|v| v.base_world.head_ref.as_str())
        .unwrap_or("");
    let target_head = state
        .world_state
        .as_ref()
        .map(|w| w.head_ref.as_str())
        .unwrap_or("");
    let probe = match cand.candidate_commit.as_deref() {
        Some(cand_commit)
            if !state.repository.trim().is_empty()
                && !base_commit.is_empty()
                && !target_head.is_empty()
                && !cand_commit.is_empty() =>
        {
            match observer
                .probe_clean_apply(
                    Path::new(&state.repository),
                    base_commit,
                    target_head,
                    cand_commit,
                )
                .await
            {
                Ok(p) => p,
                Err(_) => ApplyProbe::Unavailable {
                    reason: "probe_failed".to_string(),
                },
            }
        }
        _ => ApplyProbe::Unavailable {
            reason: "no_git_worktree".to_string(),
        },
    };
    let probe_summary = probe.to_summary();
    let probe_receipt = record_apply_probe_with_retry(
        runtime,
        attempt_id,
        probe_summary.clone(),
        state.world_revision,
    )
    .await?;

    let ApplyProbe::Clean { merged_tree } = probe else {
        return Ok((probe_summary, false, probe_receipt));
    };

    let checks = approved_checks_for_task(&state, cand.task_id);
    let check_ctx = if checks.is_empty() {
        None
    } else {
        let Some(source) = runner_source else {
            return Err(AppError::Capability(
                "check runner required to reverify task with approved integration checks"
                    .to_string(),
            ));
        };
        let active_plan = state.active_plan.clone().ok_or_else(|| {
            AppError::Conflict("run has no active plan for drift reverification".to_string())
        })?;
        Some((source, active_plan))
    };
    let materialized_commit = observer
        .materialize_clean_candidate(Path::new(&state.repository), &merged_tree, target_head)
        .await?;

    let check_evidence = match check_ctx {
        None => vec![format!("re-sealed:{merged_tree}")],
        Some((source, active_plan)) => {
            let repo_path = Path::new(&state.repository);
            let temp_wt = observer
                .create_temp_detached_worktree(repo_path, &materialized_commit)
                .await?;
            let mut wt_guard = TempWorktreeGuard::new(temp_wt.clone());
            let built_runner = match source {
                ReverifyRunner::Borrowed(r) => Err(r),
                ReverifyRunner::Factory(factory) => match factory(&temp_wt) {
                    Ok(owned) => Ok(owned),
                    Err(err) => {
                        let _ = observer.remove_temp_worktree(repo_path, &temp_wt).await;
                        wt_guard.disarm();
                        return Err(err);
                    }
                },
            };
            let runner: &dyn CheckRunner = match &built_runner {
                Ok(owned) => owned.as_ref(),
                Err(borrowed) => *borrowed,
            };
            let cwd = temp_wt.to_string_lossy().into_owned();
            let mut evidence = Vec::with_capacity(checks.len());
            let mut all_passed = true;
            for check in checks {
                let result = runner
                    .run(CheckRequest {
                        approved_plan_hash: active_plan.clone(),
                        program: check.program,
                        args: check.args,
                        cwd: cwd.clone(),
                        timeout_ms: DEFAULT_REVERIFY_CHECK_TIMEOUT_MS,
                        allowed_write_roots: vec![cwd.clone()],
                    })
                    .await;
                match result {
                    Ok(got) if got.exit_code == 0 && !got.timed_out => {
                        evidence.push(format!(
                            "{} {} exit={} timeout={} out={} err={}",
                            got.program,
                            got.args.join(" "),
                            got.exit_code,
                            got.timed_out,
                            got.stdout_hash,
                            got.stderr_hash
                        ));
                    }
                    _ => {
                        all_passed = false;
                        break;
                    }
                }
            }
            let _ = observer.remove_temp_worktree(repo_path, &temp_wt).await;
            wt_guard.disarm();
            if !all_passed {
                return Ok((probe_summary, false, probe_receipt));
            }
            evidence
        }
    };

    let reverified_receipt = runtime
        .execute(
            Actor::system(runtime.system_actor_id()),
            CommandEnvelope {
                id: runtime.ids().next_command_id(),
                expected_revision: None,
                command: Command::RecordDriftReverification {
                    attempt: attempt_id,
                    world_revision: state.world_revision,
                    candidate_hash: ContentHash::from_hex(materialized_commit.clone()),
                    candidate_commit: Some(materialized_commit),
                    check_evidence,
                },
            },
        )
        .await?;
    Ok((probe_summary, true, reverified_receipt))
}

/// Build a redacted, size-capped (`<= 32 KiB`) handover prompt describing drift
/// context for restarting `attempt_id`. Diff bodies for sensitive paths are
/// replaced with `[diff withheld: sensitive file]`.
pub fn build_drift_handover(
    state: &RunState,
    attempt_id: AttemptId,
    diff_text: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Drift handover for run {} attempt {attempt_id}.\n",
        state.id
    ));
    if let Some(attempt) = state.attempts.get(&attempt_id) {
        out.push_str(&format!("Task: {}\n", attempt.task_id));
        if let Some(task) = state.tasks.get(&attempt.task_id) {
            out.push_str(&format!("Objective: {}\n", task.objective));
        }
    }
    out.push_str(&format!(
        "Current world revision: {}\n",
        state.world_revision.0
    ));
    if let Some(world) = &state.world_state {
        out.push_str(&format!("Current HEAD: {}\n", world.head_ref));
    }
    if let Some(val) = state.attempt_validity.get(&attempt_id) {
        out.push_str(&format!(
            "Base world revision: {} (HEAD {})\nValidity: {:?}\n",
            val.base_world.revision.0, val.base_world.head_ref, val.validity
        ));
    }
    match state.stale_candidates.get(&attempt_id) {
        Some(cand) => {
            out.push_str(&format!("Stale candidate reason: {:?}\n", cand.reason));
            if let Some(probe) = &cand.last_probe {
                out.push_str(&format!("Last apply probe: {:?}\n", probe));
            }
        }
        None => {
            out.push_str(
                "No quarantined stale candidate record; restart cleanly on current world.\n",
            );
        }
    }
    if let Some(diff) = diff_text {
        out.push_str("\n--- Drift Diff ---\n");
        out.push_str(&filter_sensitive_diff(diff));
    }
    let scrubbed = redact_text(&out);
    truncate_utf8(&scrubbed, MAX_DRIFT_HANDOVER_BYTES)
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(&['\r', '\n'][..]).trim();
    let unquoted = if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        trimmed.to_string()
    };
    unquoted
        .strip_prefix("a/")
        .or_else(|| unquoted.strip_prefix("b/"))
        .unwrap_or(&unquoted)
        .to_string()
}

fn split_git_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = input.trim_end_matches(&['\r', '\n'][..]).chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let mut token = String::new();
        if ch == '"' {
            token.push(chars.next().expect("peeked quote"));
            while let Some(c) = chars.next() {
                token.push(c);
                if c == '\\' {
                    if let Some(escaped) = chars.next() {
                        token.push(escaped);
                    }
                } else if c == '"' {
                    break;
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                token.push(chars.next().expect("peeked char"));
            }
        }
        tokens.push(token);
    }
    tokens
}

fn header_path_from_line(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("--- ")
        .or_else(|| line.strip_prefix("+++ "))
        .or_else(|| line.strip_prefix("rename from "))
        .or_else(|| line.strip_prefix("rename to "))?;
    let trimmed = rest.trim_end_matches(&['\r', '\n'][..]).trim();
    if trimmed == "/dev/null" || trimmed.is_empty() {
        return None;
    }
    Some(unquote_git_path(trimmed))
}

fn filter_sensitive_diff(diff: &str) -> String {
    let mut out = String::with_capacity(diff.len());
    let mut current_header = String::new();
    let mut current_body = String::new();
    let mut current_paths: Vec<String> = Vec::new();
    let mut in_section = false;

    let flush = |out: &mut String, header: &str, body: &str, paths: &[String]| {
        if !header.is_empty() {
            out.push_str(header);
        }
        if paths.iter().any(|p| is_sensitive_path(p)) {
            out.push_str("[diff withheld: sensitive file]\n");
        } else {
            out.push_str(body);
        }
    };

    for line in diff.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if in_section || !current_header.is_empty() || !current_body.is_empty() {
                flush(&mut out, &current_header, &current_body, &current_paths);
                current_header.clear();
                current_body.clear();
                current_paths.clear();
            }
            in_section = true;
            current_header.push_str(line);
            for token in split_git_tokens(rest) {
                current_paths.push(unquote_git_path(&token));
            }
            continue;
        }
        if let Some(path) = header_path_from_line(line) {
            current_paths.push(path);
            if !in_section {
                current_header.push_str(line);
                continue;
            }
        } else if !in_section
            && (line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("rename from ")
                || line.starts_with("rename to "))
        {
            current_header.push_str(line);
            continue;
        }
        current_body.push_str(line);
    }
    if in_section || !current_header.is_empty() || !current_body.is_empty() {
        flush(&mut out, &current_header, &current_body, &current_paths);
    }
    out
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let suffix = "\n[truncated]\n";
    let budget = max_bytes.saturating_sub(suffix.len());
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = text[..end].to_string();
    if max_bytes >= suffix.len() {
        truncated.push_str(suffix);
    }
    truncated
}
