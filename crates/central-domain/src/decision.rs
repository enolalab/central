use std::collections::BTreeSet;

use crate::revision::content_hash_of;
use crate::{
    admission, apply_usage, assess_impact, blocking_dependencies, check_report, classify_drift,
    covering_attempt, criteria_changed, decide_quality, describe_criteria_impact, inbox,
    is_confirmed_terminal, live_attempt_count, normalize_path, reevaluate_with_footprint,
    release_settled_claims, render_input, retry_used, sync_budget_holds, validate_plan, Actor,
    ActorKind, Admission, AnswerPayload, ApplyProbeSummary, Attempt, AttemptId, AttemptStatus,
    AttemptValidityRecord, ChangeSource, Command, CommandEnvelope, ContentHash, DomainError,
    DriftPolicy, DriftReason, Effect, Event, ExecutionValidity, ExternalChange, HoldReason,
    InboxEntry, InboxKey, InboxKind, InboxOutcome, InboxStatus, PendingStaleRestart,
    PlanDocumentV1, PlanHash, PlanRevision, PlanStatus, QualityDecision, ResourceFootprint,
    ReuseBindings, ReuseDecision, RunControl, RunState, StaleCandidate, StaleReason, Task, TaskId,
    TaskKind, TaskStatus, Timestamp, UsageAuditEntry, VerificationOutcome, VerifySpec, WorkRequest,
    WorkRole, WorldRevision, WorldSnapshot, MAX_AUTO_RESTARTS_LIMIT, MAX_RECENT_EXTERNAL_CHANGES,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub next: RunState,
    pub events: Vec<Event>,
    pub effects: Vec<Effect>,
}

fn require_created(state: &RunState) -> Result<(), DomainError> {
    if state.created {
        Ok(())
    } else {
        Err(DomainError::RunNotCreated)
    }
}

fn require_user(actor: &Actor) -> Result<(), DomainError> {
    if actor.kind == ActorKind::User {
        Ok(())
    } else {
        Err(DomainError::Forbidden)
    }
}

fn require_system(actor: &Actor) -> Result<(), DomainError> {
    if actor.kind == ActorKind::System {
        Ok(())
    } else {
        Err(DomainError::Forbidden)
    }
}

fn require_user_or_system(actor: &Actor) -> Result<(), DomainError> {
    if matches!(actor.kind, ActorKind::User | ActorKind::System) {
        Ok(())
    } else {
        Err(DomainError::Forbidden)
    }
}

fn finish(mut next: RunState, events: Vec<Event>, effects: Vec<Effect>) -> Decision {
    next.revision = next.revision.next();
    Decision {
        next,
        events,
        effects,
    }
}

/// Pure decision function: zero IO, deterministic for a given timestamp.
pub fn decide(
    state: &RunState,
    actor: &Actor,
    command: &Command,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    match command {
        Command::CreateRun { goal, repository } => {
            require_user(actor)?;
            if state.created {
                return Err(DomainError::RunAlreadyCreated);
            }
            if goal.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "goal must not be empty".to_string(),
                ));
            }
            if repository.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "repository must not be empty".to_string(),
                ));
            }
            let mut next = state.clone();
            next.created = true;
            next.goal = goal.clone();
            next.repository = repository.clone();
            next.control = RunControl::Running;
            Ok(finish(
                next.clone(),
                vec![Event::RunCreated {
                    run_id: next.id,
                    goal: goal.clone(),
                    repository: repository.clone(),
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::ProposePlan { plan } => {
            require_created(state)?;
            if state.pending_revision.is_some() {
                return Err(DomainError::InvalidTransition(
                    "a plan revision proposal is already pending; approve or supersede it before proposing an initial plan"
                        .to_string(),
                ));
            }
            if !matches!(actor.kind, ActorKind::Leader | ActorKind::User) {
                return Err(DomainError::Forbidden);
            }
            if state.control == RunControl::Stopped {
                return Err(DomainError::InvalidTransition(
                    "cannot propose a plan for a stopped run".to_string(),
                ));
            }
            let hash = validate_plan(plan)?;
            if state.active_plan.as_ref() == Some(&hash)
                || matches!(
                    state.plans.get(&hash).map(|p| p.status),
                    Some(PlanStatus::Approved)
                )
            {
                return Err(DomainError::InvalidTransition(
                    "plan is already approved".to_string(),
                ));
            }
            let mut next = state.clone();
            if let Some(previous_hash) = next.pending_plan.take() {
                if previous_hash != hash {
                    if let Some(previous) = next.plans.get_mut(&previous_hash) {
                        previous.status = PlanStatus::Superseded;
                    }
                }
            }
            next.plans.insert(
                hash.clone(),
                PlanRevision {
                    hash: hash.clone(),
                    document: plan.clone(),
                    status: PlanStatus::Proposed,
                    proposed_by: actor.id,
                    proposed_at: now,
                    approved_by: None,
                    approved_at: None,
                },
            );
            next.pending_plan = Some(hash.clone());
            Ok(finish(
                next.clone(),
                vec![Event::PlanProposed {
                    run_id: next.id,
                    plan_hash: hash,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::ApprovePlan { plan_hash } => {
            require_user(actor)?;
            require_created(state)?;
            if state
                .leader_discussion
                .last()
                .and_then(|turn| state.attempts.get(&turn.attempt))
                .is_some_and(|attempt| !is_confirmed_terminal(attempt.status))
            {
                return Err(DomainError::QueueConflict(
                    "wait for the leader's current discussion turn before approving the plan"
                        .into(),
                ));
            }
            let Some(plan) = state.plans.get(plan_hash) else {
                return Err(DomainError::UnknownPlan(plan_hash.clone()));
            };
            match plan.status {
                PlanStatus::Superseded => return Err(DomainError::StaleRevision),
                PlanStatus::Approved => {
                    return Err(DomainError::InvalidTransition(
                        "plan is already approved".to_string(),
                    ));
                }
                PlanStatus::Proposed => {}
            }
            // The target hash is checked separately from envelope revision:
            // approving anything but the current pending proposal conflicts.
            if state.pending_plan.as_ref() != Some(plan_hash) {
                return Err(DomainError::PlanHashMismatch);
            }

            let mut next = state.clone();
            if let Some(old_hash) = next.active_plan.take() {
                if old_hash != *plan_hash {
                    if let Some(old) = next.plans.get_mut(&old_hash) {
                        old.status = PlanStatus::Superseded;
                    }
                }
            }
            let document = {
                let approved = next.plans.get_mut(plan_hash).expect("plan checked above");
                approved.status = PlanStatus::Approved;
                approved.approved_by = Some(actor.id);
                approved.approved_at = Some(now);
                approved.document.clone()
            };
            next.pending_plan = None;
            next.active_plan = Some(plan_hash.clone());
            for plan_task in &document.tasks {
                let verify = task_verify(plan_task);
                // Pending tasks have no attempt/output to assess, so their
                // definition is refreshed from the newly approved plan
                // (status and repair_rounds_used are preserved). Non-Pending
                // tasks are never mutated: a Running or Succeeded task must
                // not silently adopt new criteria.
                match next.tasks.entry(plan_task.id) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(Task {
                            id: plan_task.id,
                            plan_hash: plan_hash.clone(),
                            kind: plan_task.kind.clone(),
                            objective: plan_task.objective.clone(),
                            status: TaskStatus::Pending,
                            depends_on: plan_task.depends_on.clone(),
                            data_depends_on: plan_task.data_depends_on.clone(),
                            verify,
                            profile_id: plan_task.profile_id,
                            max_repair_rounds: plan_task.max_repair_rounds,
                            repair_rounds_used: 0,
                        });
                    }
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        let task = entry.get_mut();
                        if task.status == TaskStatus::Pending {
                            task.plan_hash = plan_hash.clone();
                            task.kind = plan_task.kind.clone();
                            task.objective = plan_task.objective.clone();
                            task.depends_on = plan_task.depends_on.clone();
                            task.data_depends_on = plan_task.data_depends_on.clone();
                            task.verify = verify;
                            task.profile_id = plan_task.profile_id;
                            task.max_repair_rounds = plan_task.max_repair_rounds;
                        }
                    }
                }
            }
            Ok(finish(
                next.clone(),
                vec![Event::PlanApproved {
                    run_id: next.id,
                    plan_hash: plan_hash.clone(),
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::Pause => {
            require_user_or_system(actor)?;
            require_created(state)?;
            if state.control != RunControl::Running {
                return Err(DomainError::InvalidTransition(
                    "only a running run can be paused".to_string(),
                ));
            }
            // Pause closes the dispatch gate only; running attempts finish.
            let mut next = state.clone();
            next.control = RunControl::Paused;
            Ok(finish(
                next.clone(),
                vec![Event::RunPaused {
                    run_id: next.id,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::Stop => {
            require_user_or_system(actor)?;
            require_created(state)?;
            if state.control == RunControl::Stopped {
                return Err(DomainError::InvalidTransition(
                    "run is already stopped".to_string(),
                ));
            }
            let mut next = state.clone();
            next.control = RunControl::Stopped;
            let mut effects = Vec::new();
            for attempt in next.attempts.values_mut() {
                // UnknownOutcome joins the cancel set: the harness session
                // may still be live (an ambiguous send or a lost poll never
                // proves the child dead), and a stopped run must not leak
                // serve processes. The kill is identity-checked, so a dead
                // session refuses instead of touching a recycled pid.
                if matches!(
                    attempt.status,
                    AttemptStatus::Running
                        | AttemptStatus::Dispatching
                        | AttemptStatus::WaitingForApproval
                        | AttemptStatus::WaitingForInput
                        | AttemptStatus::UnknownOutcome
                ) {
                    attempt.status = AttemptStatus::Reconciling;
                    effects.push(Effect::CancelAttempt {
                        attempt_id: attempt.id,
                    });
                }
            }
            // A stopped run answers nothing: live entries go stale so no
            // reply can be accepted after the stop.
            for entry in next.inbox.values_mut() {
                if matches!(entry.status, InboxStatus::Pending | InboxStatus::Answered) {
                    entry.status = InboxStatus::Stale;
                }
            }
            Ok(finish(
                next.clone(),
                vec![Event::RunStopped {
                    run_id: next.id,
                    by: actor.id,
                    at: now,
                }],
                effects,
            ))
        }

        Command::Resume => {
            require_user_or_system(actor)?;
            require_created(state)?;
            if !matches!(
                state.control,
                RunControl::Paused | RunControl::AwaitingResume
            ) {
                return Err(DomainError::InvalidTransition(
                    "only a paused or awaiting-resume run can be resumed".to_string(),
                ));
            }
            // Holds are deliberately untouched: resume never clears
            // BudgetExceeded / UsageUnknown / other holds.
            let mut next = state.clone();
            next.control = RunControl::Running;
            Ok(finish(
                next.clone(),
                vec![Event::RunResumed {
                    run_id: next.id,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::RecordExternalRequest { request } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            if state.control == RunControl::Stopped {
                return Err(DomainError::InvalidTransition(
                    "cannot record external requests for a stopped run".to_string(),
                ));
            }
            let canonical = request.key.canonical();
            if let Some(existing) = state.inbox.get(&canonical) {
                // Same key, same text: a harness replay, not a new entry.
                if existing.preview_hash == request.preview_hash {
                    let next = state.clone();
                    return Ok(finish(next, Vec::new(), Vec::new()));
                }
                // Same key, different text inside one epoch: protocol
                // violation, never an overwrite.
                return Err(DomainError::RequestConflict(canonical));
            }
            let mut next = state.clone();
            next.inbox.insert(
                canonical.clone(),
                InboxEntry {
                    key: canonical.clone(),
                    attempt_id: request.attempt_id,
                    kind: request.kind,
                    status: InboxStatus::Pending,
                    preview_hash: request.preview_hash.clone(),
                    preview: inbox::truncate_preview(&request.preview),
                    requested_by: actor.id,
                    requested_at: now,
                    provider: request.key.provider.clone(),
                    epoch: request.key.epoch.clone(),
                    thread_id: request.key.thread_id.clone(),
                    turn_id: request.key.turn_id.clone(),
                    item_id: request.key.item_id.clone(),
                    request_id: request.key.request_id.clone(),
                    is_secret: request.is_secret,
                },
            );
            // The attempt parks in a waiting state; recording alone never
            // answers and never dispatches.
            if let Some(attempt_id) = request.attempt_id {
                if let Some(attempt) = next.attempts.get_mut(&attempt_id) {
                    if attempt.status == AttemptStatus::Running {
                        attempt.status = match request.kind {
                            InboxKind::Approval => AttemptStatus::WaitingForApproval,
                            InboxKind::Question => AttemptStatus::WaitingForInput,
                        };
                    }
                }
            }
            Ok(finish(
                next.clone(),
                vec![Event::InboxRequestRecorded {
                    run_id: next.id,
                    key: canonical,
                    kind: request.kind,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::RecordObservation { observation } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let mut next = state.clone();
            let mut events = Vec::new();
            if !next
                .observations
                .iter()
                .any(|known| known.dedup_key == observation.dedup_key)
            {
                if next.observations.len() >= MAX_OBSERVATIONS {
                    next.observations.remove(0);
                }
                next.observations.push(observation.clone());
                events.push(Event::ObservationRecorded {
                    run_id: next.id,
                    attempt_id: observation.attempt_id,
                    dedup_key: observation.dedup_key.clone(),
                    at: now,
                });
            }
            // Passive reconcile: observations confirm answered entries with
            // matching harness evidence (same attempt, epoch and item).
            // Nothing auto-answers; resolution only follows an explicit user
            // reply plus an observation correlated to that entry.
            let mut resolved_any = false;
            for entry in next.inbox.values_mut() {
                if entry.status == InboxStatus::Answered
                    && inbox::observation_matches_entry(observation, entry)
                {
                    entry.status = InboxStatus::Resolved;
                    events.push(Event::InboxResolved {
                        run_id: next.id,
                        key: entry.key.clone(),
                        by: actor.id,
                        at: now,
                    });
                    resolved_any = true;
                }
            }
            if resolved_any {
                if let Some(attempt) = next.attempts.get_mut(&observation.attempt_id) {
                    if matches!(
                        attempt.status,
                        AttemptStatus::WaitingForApproval | AttemptStatus::WaitingForInput
                    ) {
                        attempt.status = AttemptStatus::Running;
                    }
                }
            }
            Ok(finish(next.clone(), events, Vec::new()))
        }

        Command::AnswerQuestion {
            key,
            preview_hash,
            payload,
        } => {
            require_user(actor)?;
            answer_inbox(
                state,
                actor,
                key,
                preview_hash,
                InboxKind::Question,
                if matches!(payload, AnswerPayload::Decline | AnswerPayload::Cancel) {
                    InboxOutcome::Declined
                } else {
                    InboxOutcome::Answered
                },
                payload.clone(),
                now,
            )
        }

        Command::ApproveAction { key, preview_hash } => {
            require_user(actor)?;
            answer_inbox(
                state,
                actor,
                key,
                preview_hash,
                InboxKind::Approval,
                InboxOutcome::Approved,
                AnswerPayload::Plain("approved".to_string()),
                now,
            )
        }

        Command::DeclineAction {
            key,
            preview_hash,
            reason,
        } => {
            require_user(actor)?;
            if reason.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "a decline needs a reason for the harness".to_string(),
                ));
            }
            answer_inbox(
                state,
                actor,
                key,
                preview_hash,
                InboxKind::Approval,
                InboxOutcome::Declined,
                AnswerPayload::Plain(format!("declined: {}", reason.trim())),
                now,
            )
        }

        Command::QueueAttempt {
            attempt,
            task,
            input,
            resources,
            max_parallel,
        } => queue_attempt(
            state,
            actor,
            *attempt,
            *task,
            input,
            resources,
            *max_parallel,
            now,
        ),

        Command::StartDispatch {
            attempt,
            base_world,
            declared_scope,
        } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let attempt_state = state
                .attempts
                .get(attempt)
                .map(|record| record.status)
                .ok_or(DomainError::QueueConflict(format!(
                    "attempt {attempt} is unknown to this run"
                )))?;
            if attempt_state != AttemptStatus::Queued {
                return Err(DomainError::QueueConflict(format!(
                    "attempt {attempt} is not queued (it is {attempt_state:?})"
                )));
            }
            let mut next = state.clone();
            if let Some(record) = next.attempts.get_mut(attempt) {
                record.status = AttemptStatus::Dispatching;
            }
            let mut events = vec![Event::AttemptDispatching {
                run_id: next.id,
                attempt_id: *attempt,
                by: actor.id,
                at: now,
            }];
            if is_worker_attempt(&next, *attempt) {
                if let Some(base) = base_world.clone().or_else(|| next.world_state.clone()) {
                    let footprint = ResourceFootprint {
                        declared_scope: declared_scope
                            .iter()
                            .map(|s| normalize_path(s))
                            .filter(|s| !s.is_empty())
                            .collect(),
                        observed_paths: BTreeSet::new(),
                    };
                    let mut validity = if next.world_revision > base.revision
                        && next.oldest_retained_world_revision > base.revision
                    {
                        ExecutionValidity::Uncertain {
                            reason: DriftReason::UnknownFootprint,
                            source: ChangeSource::External("history_truncated".to_string()),
                            drifted_paths: Vec::new(),
                            detected_at_world: next.world_revision,
                        }
                    } else {
                        ExecutionValidity::Valid
                    };
                    for ch in &next.recent_external_changes {
                        if ch.world_revision > base.revision {
                            let probe = AttemptValidityRecord {
                                base_world: base.clone(),
                                footprint: footprint.clone(),
                                validity,
                                auto_cancel_requested: false,
                            };
                            validity = classify_drift(&probe, ch, &next.drift_policy);
                        }
                    }
                    if !validity.is_valid() {
                        let (reason, drifted_paths) =
                            validity_event_details(&validity, DriftReason::UnknownFootprint);
                        events.push(Event::AttemptValidityChanged {
                            run_id: next.id,
                            attempt_id: *attempt,
                            from: ExecutionValidity::Valid,
                            to: validity.clone(),
                            reason,
                            drifted_paths,
                            world_revision: next.world_revision,
                            at: now,
                        });
                    }
                    next.attempt_validity.insert(
                        *attempt,
                        AttemptValidityRecord {
                            base_world: base,
                            footprint,
                            validity,
                            auto_cancel_requested: false,
                        },
                    );
                }
            }
            Ok(finish(next, events, Vec::new()))
        }

        Command::AttemptRunning { attempt, session } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let attempt_state = state
                .attempts
                .get(attempt)
                .map(|record| record.status)
                .ok_or(DomainError::QueueConflict(format!(
                    "attempt {attempt} is unknown to this run"
                )))?;
            if attempt_state != AttemptStatus::Dispatching {
                return Err(DomainError::QueueConflict(format!(
                    "attempt {attempt} never started dispatching (it is {attempt_state:?})"
                )));
            }
            let mut next = state.clone();
            if let Some(record) = next.attempts.get_mut(attempt) {
                record.status = AttemptStatus::Running;
            }
            next.attempt_sessions.insert(*attempt, session.clone());
            Ok(finish(
                next.clone(),
                vec![Event::AttemptRunning {
                    run_id: next.id,
                    attempt_id: *attempt,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::AttemptUnknown { attempt } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let attempt_state = state
                .attempts
                .get(attempt)
                .map(|record| record.status)
                .ok_or(DomainError::QueueConflict(format!(
                    "attempt {attempt} is unknown to this run"
                )))?;
            if !matches!(
                attempt_state,
                AttemptStatus::Dispatching | AttemptStatus::Running
            ) {
                return Err(DomainError::QueueConflict(format!(
                    "attempt {attempt} has no ambiguous dispatch (it is {attempt_state:?})"
                )));
            }
            // Claims stay held: nothing is released for unknown outcomes.
            let mut next = state.clone();
            if let Some(record) = next.attempts.get_mut(attempt) {
                record.status = AttemptStatus::UnknownOutcome;
            }
            Ok(finish(
                next.clone(),
                vec![Event::AttemptUnknown {
                    run_id: next.id,
                    attempt_id: *attempt,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::RequeueAttempt { attempt } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let attempt_state = state
                .attempts
                .get(attempt)
                .map(|record| record.status)
                .ok_or(DomainError::QueueConflict(format!(
                    "attempt {attempt} is unknown to this run"
                )))?;
            if attempt_state != AttemptStatus::Dispatching {
                return Err(DomainError::QueueConflict(format!(
                    "attempt {attempt} is not waiting on a dispatch (it is {attempt_state:?})"
                )));
            }
            let mut next = state.clone();
            if let Some(record) = next.attempts.get_mut(attempt) {
                record.status = AttemptStatus::Queued;
            }
            Ok(finish(
                next.clone(),
                vec![Event::AttemptRequeued {
                    run_id: next.id,
                    attempt_id: *attempt,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::AttemptFailed { attempt } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            let attempt_state = state
                .attempts
                .get(attempt)
                .map(|record| record.status)
                .ok_or(DomainError::QueueConflict(format!(
                    "attempt {attempt} is unknown to this run"
                )))?;
            if attempt_state != AttemptStatus::Dispatching {
                return Err(DomainError::QueueConflict(format!(
                    "attempt {attempt} is not waiting on a dispatch (it is {attempt_state:?})"
                )));
            }
            let mut next = state.clone();
            let task_id = next.attempts.get(attempt).expect("checked above").task_id;
            if let Some(record) = next.attempts.get_mut(attempt) {
                record.status = AttemptStatus::Failed;
            }
            if !next.leader_attempts.contains(attempt) {
                if let Some(task) = next.tasks.get_mut(&task_id) {
                    task.status = TaskStatus::Failed;
                }
            }
            // A refused send is confirmed finished: release its claims.
            release_settled_claims(&mut next);
            Ok(finish(
                next.clone(),
                vec![Event::AttemptFailed {
                    run_id: next.id,
                    attempt_id: *attempt,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::ReopenTask { task } => reopen_task(state, actor, *task, now),

        Command::DeferRetry {
            attempt,
            not_before,
            max_retries,
        } => defer_retry(state, actor, *attempt, *not_before, *max_retries, now),

        Command::SetLimits { limits } => {
            require_user(actor)?;
            require_created(state)?;
            limits.validate()?;
            let mut next = state.clone();
            let mut limits = limits.clone();
            limits.updated_by = Some(actor.id);
            next.usage.limits = limits;
            if next.usage.window_started_at.is_none() {
                next.usage.window_started_at = Some(now);
            }
            sync_budget_holds(&mut next, now);
            Ok(finish(
                next.clone(),
                vec![Event::LimitsSet {
                    run_id: next.id,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::ReconcileUsage { observation } => {
            require_user(actor)?;
            require_created(state)?;
            let mut next = state.clone();
            let changed = apply_usage(&mut next.usage, observation, now)?;
            sync_budget_holds(&mut next, now);
            let events = if changed {
                vec![Event::UsageReconciled {
                    run_id: next.id,
                    dedup_key: observation.dedup_key(),
                    by: actor.id,
                    at: now,
                }]
            } else {
                Vec::new()
            };
            Ok(finish(next.clone(), events, Vec::new()))
        }

        Command::ResolveUsageGap { missing_key, note } => {
            require_user(actor)?;
            require_created(state)?;
            if note.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "a gap resolution needs a note for the audit trail".to_string(),
                ));
            }
            let mut next = state.clone();
            let pending = next
                .usage
                .missing_final
                .remove(missing_key.as_str())
                .ok_or_else(|| {
                    DomainError::InvalidCommand(format!(
                        "no missing usage entry for key {missing_key}"
                    ))
                })?;
            // The missing figure stays missing: the audit records what was
            // decided, never a fabricated observed total.
            next.usage.audit.push(UsageAuditEntry {
                missing_key: pending.key.clone(),
                note: note.clone(),
                by: actor.id,
                at: now,
                resolved_observed: false,
            });
            next.usage.unknown = !next.usage.missing_final.is_empty();
            sync_budget_holds(&mut next, now);
            Ok(finish(
                next.clone(),
                vec![Event::UsageGapResolved {
                    run_id: next.id,
                    missing_key: pending.key,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::NoteFallback {
            task,
            old_attempt,
            new_attempt,
            profile_id,
            reason,
        } => {
            require_user_or_system(actor)?;
            require_created(state)?;
            if reason.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "a fallback needs a reason for the notification".to_string(),
                ));
            }
            let old_task = state.attempts.get(old_attempt).map(|record| record.task_id);
            let new_task = state.attempts.get(new_attempt).map(|record| record.task_id);
            match (old_task, new_task) {
                (Some(old), Some(new))
                    if old == *task && new == *task && old_attempt != new_attempt => {}
                _ => {
                    return Err(DomainError::InvalidCommand(format!(
                        "fallback attempts {old_attempt} -> {new_attempt} do not both belong to task {task}"
                    )));
                }
            }
            let next = state.clone();
            Ok(finish(
                next.clone(),
                vec![Event::FallbackTaken {
                    run_id: next.id,
                    task: *task,
                    old_attempt: *old_attempt,
                    new_attempt: *new_attempt,
                    profile: *profile_id,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::SubmitVerification {
            task,
            attempt,
            report,
        } => submit_verification(state, actor, *task, *attempt, report, now),

        Command::DisputeVerification { task, reason } => {
            if !matches!(
                actor.kind,
                ActorKind::User | ActorKind::Worker | ActorKind::Leader
            ) {
                return Err(DomainError::Forbidden);
            }
            require_created(state)?;
            if reason.trim().is_empty() {
                return Err(DomainError::InvalidCommand(
                    "a dispute needs a reason for the next reviewer".to_string(),
                ));
            }
            let task_state = state
                .tasks
                .get(task)
                .ok_or(DomainError::UnknownTask(*task))?;
            if task_state.status != TaskStatus::AwaitingVerification {
                return Err(DomainError::InvalidTransition(format!(
                    "task {task} is not awaiting verification (it is {:?}); \
                     only live verification can be disputed",
                    task_state.status,
                )));
            }
            let mut next = state.clone();
            let disputes_used = next
                .verification_disputes
                .get(task)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            next.verification_disputes.insert(*task, disputes_used);
            Ok(finish(
                next.clone(),
                vec![Event::VerificationDisputed {
                    run_id: next.id,
                    task: *task,
                    reason: reason.clone(),
                    disputes_used,
                    decision: QualityDecision::Disputed,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }

        Command::QueueRepairAttempt {
            attempt,
            task,
            predecessor,
            input,
            resources,
            max_parallel,
        } => queue_repair_attempt(
            state,
            actor,
            *attempt,
            *task,
            *predecessor,
            input,
            resources,
            *max_parallel,
            now,
        ),

        Command::ProposeRevision {
            plan,
            reason,
            criteria_explanation,
            semantic_affected,
        } => propose_revision(
            state,
            actor,
            plan,
            reason,
            criteria_explanation,
            semantic_affected,
            now,
        ),

        Command::ApproveRevision { plan_hash } => approve_revision(state, actor, plan_hash, now),

        Command::AssessReuse {
            attempt,
            decision,
            current,
        } => assess_reuse_decision(state, actor, *attempt, *decision, current, now),

        Command::RecordWorkerResult {
            attempt,
            input_hash,
            candidate_hash,
            criteria_hash,
            candidate_commit,
        } => record_worker_result(
            state,
            actor,
            *attempt,
            input_hash,
            candidate_hash,
            criteria_hash,
            candidate_commit.as_deref(),
            now,
        ),
        Command::RecordIntegration {
            task,
            attempt,
            candidate_commit,
            previous_head,
            new_head,
            check_evidence,
            candidate_attempts,
        } => record_integration(
            state,
            actor,
            *task,
            *attempt,
            candidate_commit,
            previous_head,
            new_head,
            check_evidence,
            candidate_attempts,
            now,
        ),
        Command::SetRunProfile { role, profile } => {
            set_run_profile(state, actor, *role, *profile, now)
        }
        Command::QueueLeaderReview {
            attempt,
            task,
            input,
        } => queue_leader_review(state, actor, *attempt, *task, input, now),
        Command::CompleteLeaderReview { attempt } => {
            complete_leader_review(state, actor, *attempt, now)
        }
        Command::QueueLeaderDiscussion {
            attempt,
            workspace_read_only,
            intent,
            message,
            input,
        } => queue_leader_discussion(
            state,
            actor,
            *attempt,
            message,
            input,
            *workspace_read_only,
            *intent,
            now,
        ),
        Command::CompleteLeaderDiscussion {
            attempt,
            reply,
            thinking,
            activities,
            proposal,
            committed_proposal,
            error,
        } => complete_leader_discussion(
            state,
            actor,
            *attempt,
            reply,
            thinking,
            activities,
            proposal.as_ref(),
            committed_proposal.as_ref(),
            error,
            now,
        ),
        Command::RecordExternalChange { snapshot, change } => {
            record_external_change(state, actor, snapshot, change, now)
        }
        Command::UpdateAttemptFootprint {
            attempt,
            observed_paths,
        } => update_attempt_footprint(state, actor, *attempt, observed_paths, now),
        Command::SetDriftPolicy { policy } => set_drift_policy(state, actor, policy, now),
        Command::RestartStaleAttempt {
            attempt,
            new_attempt,
            handover_input,
            resources,
            max_parallel,
        } => restart_stale_attempt(
            state,
            actor,
            *attempt,
            *new_attempt,
            handover_input,
            resources,
            *max_parallel,
            now,
        ),
        Command::SettleAttemptCancellation { attempt, cancelled } => {
            settle_attempt_cancellation(state, actor, *attempt, *cancelled, now)
        }
        Command::RecordApplyProbe {
            attempt,
            probe,
            world_revision,
        } => record_apply_probe(state, actor, *attempt, probe, *world_revision, now),
        Command::RecordDriftReverification {
            attempt,
            world_revision,
            candidate_hash,
            candidate_commit,
            check_evidence,
        } => record_drift_reverification(
            state,
            actor,
            *attempt,
            *world_revision,
            candidate_hash,
            candidate_commit.as_deref(),
            check_evidence,
            now,
        ),
    }
}

const MAX_HANDOVER_DOMAIN_BYTES: usize = 100 * 1024;

fn is_worker_attempt(state: &RunState, attempt_id: AttemptId) -> bool {
    if state.leader_attempts.contains(&attempt_id) {
        return false;
    }
    state
        .attempts
        .get(&attempt_id)
        .and_then(|a| state.tasks.get(&a.task_id))
        .is_some_and(|t| t.kind != TaskKind::Integration)
}

fn validity_event_details(
    validity: &ExecutionValidity,
    fallback_reason: DriftReason,
) -> (DriftReason, Vec<String>) {
    match validity {
        ExecutionValidity::Stale {
            reason,
            drifted_paths,
            ..
        }
        | ExecutionValidity::Uncertain {
            reason,
            drifted_paths,
            ..
        } => (*reason, drifted_paths.clone()),
        ExecutionValidity::Valid => (fallback_reason, Vec::new()),
    }
}

fn record_external_change(
    state: &RunState,
    actor: &Actor,
    snapshot: &WorldSnapshot,
    change: &ExternalChange,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_system(actor)?;
    require_created(state)?;
    let mut next = state.clone();
    let new_rev = WorldRevision(next.world_revision.0 + 1);
    next.world_revision = new_rev;

    let mut snap = snapshot.clone();
    snap.revision = new_rev;
    next.world_state = Some(snap.clone());

    let mut ch = change.clone();
    ch.world_revision = new_rev;
    ch.touched_paths = ch
        .touched_paths
        .iter()
        .map(|p| normalize_path(p))
        .filter(|p| !p.is_empty())
        .collect();
    let touched_paths_count = ch.touched_paths.len();

    next.recent_external_changes.push(ch.clone());
    if next.recent_external_changes.len() > MAX_RECENT_EXTERNAL_CHANGES {
        let overflow = next.recent_external_changes.len() - MAX_RECENT_EXTERNAL_CHANGES;
        next.recent_external_changes.drain(0..overflow);
        if let Some(first) = next.recent_external_changes.first() {
            next.oldest_retained_world_revision = first.world_revision;
        }
    }

    let mut events = vec![Event::WorldStateObserved {
        run_id: next.id,
        world_revision: new_rev,
        source_kind: snap.source_kind,
        head_ref: snap.head_ref,
        dirty_fingerprint: snap.dirty_fingerprint,
        touched_paths_count,
        at: now,
    }];
    let mut effects = Vec::new();

    let attempt_ids: Vec<AttemptId> = next.attempt_validity.keys().copied().collect();
    for aid in attempt_ids {
        if !is_worker_attempt(&next, aid) {
            continue;
        }
        let Some((attempt_status, task_id)) = next.attempts.get(&aid).map(|a| (a.status, a.task_id))
        else {
            continue;
        };
        let Some(task_status) = next.tasks.get(&task_id).map(|t| t.status) else {
            continue;
        };
        let active_eval = matches!(
            attempt_status,
            AttemptStatus::Queued
                | AttemptStatus::Dispatching
                | AttemptStatus::Running
                | AttemptStatus::WaitingForApproval
                | AttemptStatus::WaitingForInput
        ) || (task_status == TaskStatus::AwaitingVerification
            && !matches!(attempt_status, AttemptStatus::Failed | AttemptStatus::Cancelled));
        if !active_eval {
            continue;
        }

        let policy = next.drift_policy.clone();
        let pending_restart = next.pending_stale_restarts.contains_key(&aid);
        let mut should_cancel = false;
        if let Some(rec) = next.attempt_validity.get_mut(&aid) {
            let prev = rec.validity.clone();
            let updated = classify_drift(rec, &ch, &policy);
            if updated != prev {
                let (reason, drifted_paths) =
                    validity_event_details(&updated, DriftReason::UnknownFootprint);
                rec.validity = updated.clone();
                events.push(Event::AttemptValidityChanged {
                    run_id: next.id,
                    attempt_id: aid,
                    from: prev.clone(),
                    to: updated.clone(),
                    reason,
                    drifted_paths,
                    world_revision: new_rev,
                    at: now,
                });
            }
            if policy.auto_cancel_on_stale
                && !prev.is_stale()
                && rec.validity.is_stale()
                && !rec.auto_cancel_requested
                && !pending_restart
                && matches!(
                    attempt_status,
                    AttemptStatus::Dispatching
                        | AttemptStatus::Running
                        | AttemptStatus::WaitingForApproval
                        | AttemptStatus::WaitingForInput
                )
            {
                rec.auto_cancel_requested = true;
                should_cancel = true;
            }
        }
        if should_cancel {
            if let Some(attempt) = next.attempts.get_mut(&aid) {
                attempt.status = AttemptStatus::Reconciling;
            }
            effects.push(Effect::CancelAttempt { attempt_id: aid });
        }
    }

    Ok(finish(next, events, effects))
}

fn update_attempt_footprint(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    observed_paths: &[String],
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_system(actor)?;
    require_created(state)?;
    if !state.attempts.contains_key(&attempt) {
        return Err(DomainError::UnknownAttempt(attempt));
    }
    let mut next = state.clone();
    let mut events = Vec::new();
    let world_rev = next.world_revision;
    let oldest = next.oldest_retained_world_revision;
    let policy = next.drift_policy.clone();
    let recent = next.recent_external_changes.clone();
    if let Some(rec) = next.attempt_validity.get_mut(&attempt) {
        let mut added = false;
        for raw in observed_paths {
            let norm = normalize_path(raw);
            if !norm.is_empty() && rec.footprint.observed_paths.insert(norm) {
                added = true;
            }
        }
        if added && world_rev > rec.base_world.revision {
            let prev = rec.validity.clone();
            let updated = reevaluate_with_footprint(rec, &recent, oldest, &policy);
            if updated != prev {
                let (fallback_reason, _) =
                    validity_event_details(&prev, DriftReason::UnknownFootprint);
                let (reason, drifted_paths) = validity_event_details(&updated, fallback_reason);
                rec.validity = updated.clone();
                events.push(Event::AttemptValidityChanged {
                    run_id: next.id,
                    attempt_id: attempt,
                    from: prev,
                    to: updated,
                    reason,
                    drifted_paths,
                    world_revision: world_rev,
                    at: now,
                });
            }
        }
    }
    Ok(finish(next, events, Vec::new()))
}

fn set_drift_policy(
    state: &RunState,
    actor: &Actor,
    policy: &DriftPolicy,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    if policy.max_auto_restarts_per_task > MAX_AUTO_RESTARTS_LIMIT {
        return Err(DomainError::InvalidCommand(format!(
            "max_auto_restarts_per_task ({}) exceeds limit ({MAX_AUTO_RESTARTS_LIMIT})",
            policy.max_auto_restarts_per_task
        )));
    }
    if policy
        .global_config_patterns
        .iter()
        .any(|p| p.trim().is_empty())
    {
        return Err(DomainError::InvalidCommand(
            "global_config_patterns must not contain empty patterns".to_string(),
        ));
    }
    let mut next = state.clone();
    next.drift_policy = policy.clone();
    Ok(finish(
        next.clone(),
        vec![Event::DriftPolicySet {
            run_id: next.id,
            auto_cancel_on_stale: policy.auto_cancel_on_stale,
            max_auto_restarts_per_task: policy.max_auto_restarts_per_task,
            pattern_count: policy.global_config_patterns.len(),
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

fn validate_restart_resources(
    state: &RunState,
    task: TaskId,
    resources: &[String],
    ignored_owner: Option<AttemptId>,
) -> Result<Vec<String>, DomainError> {
    let mut seen = BTreeSet::new();
    let mut trimmed_list = Vec::with_capacity(resources.len());
    for raw in resources {
        let key = raw.trim();
        if key.is_empty() {
            return Err(DomainError::InvalidCommand(
                "a resource claim needs a non-empty key".to_string(),
            ));
        }
        if !seen.insert(key) {
            return Err(DomainError::InvalidCommand(format!(
                "resource {key} is listed twice for task {task}"
            )));
        }
        if let Some(owner) = state.resource_claims.get(key) {
            if Some(*owner) != ignored_owner {
                return Err(DomainError::QueueConflict(format!(
                    "resource {key} is held by attempt {owner}"
                )));
            }
        }
        trimmed_list.push(key.to_string());
    }
    Ok(trimmed_list)
}

#[allow(clippy::too_many_arguments)]
fn restart_stale_attempt(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    new_attempt: AttemptId,
    handover_input: &str,
    resources: &[String],
    max_parallel: usize,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    if handover_input.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "handover_input must not be empty".to_string(),
        ));
    }
    if handover_input.len() > MAX_HANDOVER_DOMAIN_BYTES {
        return Err(DomainError::InvalidCommand(format!(
            "handover_input exceeds {MAX_HANDOVER_DOMAIN_BYTES} bytes"
        )));
    }
    let attempt_rec = state
        .attempts
        .get(&attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    let task_id = attempt_rec.task_id;
    if state.leader_attempts.contains(&attempt) {
        return Err(DomainError::InvalidCommand(format!(
            "attempt {attempt} is a leader review and cannot be restarted as stale"
        )));
    }
    let task = state
        .tasks
        .get(&task_id)
        .ok_or(DomainError::UnknownTask(task_id))?;
    if task.kind == TaskKind::Integration {
        return Err(DomainError::InvalidCommand(format!(
            "task {task_id} is an integration task and cannot be restarted as stale"
        )));
    }
    if matches!(task.status, TaskStatus::Succeeded | TaskStatus::Cancelled) {
        return Err(DomainError::InvalidTransition(format!(
            "task {task_id} is terminal ({:?})",
            task.status
        )));
    }
    if state.pending_stale_restarts.contains_key(&attempt) {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} already has a pending stale restart"
        )));
    }
    if state.control != RunControl::Running {
        return Err(DomainError::QueueConflict(format!(
            "the queue gate is closed while the run is {:?}",
            state.control
        )));
    }
    if !state.holds.is_empty() {
        return Err(DomainError::QueueConflict(
            "the queue gate is closed while the run is held".to_string(),
        ));
    }
    if state.revision_holds.contains(&task_id) {
        return Err(DomainError::QueueConflict(format!(
            "task {task_id} is held by a pending revision proposal"
        )));
    }
    let Some(active) = state.active_plan.as_ref() else {
        return Err(DomainError::QueueConflict(
            "the run has no active plan".to_string(),
        ));
    };
    if task.plan_hash != *active {
        return Err(DomainError::QueueConflict(format!(
            "task {task_id} is bound to a superseded plan"
        )));
    }
    budget_gate(state, WorkRole::Worker, now)?;
    if state.attempts.contains_key(&new_attempt) {
        return Err(DomainError::QueueConflict(format!(
            "attempt {new_attempt} already exists"
        )));
    }
    let blocked = blocking_dependencies(task, state);
    if !blocked.is_empty() {
        return Err(DomainError::QueueConflict(format!(
            "task {task_id} still waits on {} dependencies",
            blocked.len()
        )));
    }
    let validity_rec = state.attempt_validity.get(&attempt).ok_or_else(|| {
        DomainError::InvalidTransition(format!("attempt {attempt} has no execution validity record"))
    })?;
    if validity_rec.validity.is_valid() {
        return Err(DomainError::InvalidTransition(format!(
            "attempt {attempt} is valid and cannot be restarted as stale"
        )));
    }

    match attempt_rec.status {
        AttemptStatus::UnknownOutcome | AttemptStatus::Reconciling | AttemptStatus::Failed => {
            Err(DomainError::InvalidTransition(format!(
                "attempt {attempt} is {:?} and cannot be restarted as stale",
                attempt_rec.status
            )))
        }
        AttemptStatus::Cancelled
            if !(task.status == TaskStatus::Blocked
                && state.drift_blocked_tasks.contains(&task_id)
                && validity_rec.auto_cancel_requested) =>
        {
            Err(DomainError::InvalidTransition(format!(
                "cancelled attempt {attempt} is not awaiting drift unblock"
            )))
        }
        AttemptStatus::Dispatching
        | AttemptStatus::Running
        | AttemptStatus::WaitingForApproval
        | AttemptStatus::WaitingForInput => {
            let trimmed_resources =
                validate_restart_resources(state, task_id, resources, Some(attempt))?;
            let mut next = state.clone();
            if let Some(rec) = next.attempts.get_mut(&attempt) {
                rec.status = AttemptStatus::Reconciling;
            }
            next.pending_stale_restarts.insert(
                attempt,
                PendingStaleRestart {
                    new_attempt,
                    handover_input: handover_input.to_string(),
                    resources: trimmed_resources,
                    max_parallel,
                    requested_by: actor.id,
                },
            );
            Ok(finish(
                next,
                Vec::new(),
                vec![Effect::CancelAttempt {
                    attempt_id: attempt,
                }],
            ))
        }
        AttemptStatus::Completed | AttemptStatus::Queued | AttemptStatus::Cancelled => {
            let mut next = state.clone();
            if attempt_rec.status == AttemptStatus::Queued {
                if let Some(rec) = next.attempts.get_mut(&attempt) {
                    rec.status = AttemptStatus::Cancelled;
                }
            }
            release_settled_claims(&mut next);
            if let Some(covering) = covering_attempt(&next, task_id) {
                return Err(DomainError::QueueConflict(format!(
                    "task {task_id} is already covered by attempt {covering}"
                )));
            }
            let trimmed_resources = validate_restart_resources(&next, task_id, resources, None)?;
            if live_attempt_count(&next) >= max_parallel {
                return Err(DomainError::QueueConflict(format!(
                    "the concurrency bound ({max_parallel}) is reached"
                )));
            }
            if let Some(candidate) = next.stale_candidates.get_mut(&attempt) {
                candidate.reuse = ReuseDecision::Discard;
            }
            next.auto_restarts_used.insert(task_id, 0);
            next.drift_blocked_tasks.remove(&task_id);
            let plan_hash = task.plan_hash.clone();
            let profile_id = task.profile_id;
            if let Some(task_record) = next.tasks.get_mut(&task_id) {
                task_record.status = TaskStatus::Running;
            }
            next.attempts.insert(
                new_attempt,
                Attempt {
                    id: new_attempt,
                    task_id,
                    plan_hash,
                    status: AttemptStatus::Queued,
                    profile_id,
                    created_at: now,
                },
            );
            next.attempt_inputs
                .insert(new_attempt, handover_input.to_string());
            next.attempt_predecessor.insert(new_attempt, attempt);
            for key in trimmed_resources {
                next.resource_claims.insert(key, new_attempt);
            }
            let world_revision = next.world_revision;
            Ok(finish(
                next.clone(),
                vec![Event::StaleAttemptRestarted {
                    run_id: next.id,
                    task: task_id,
                    old_attempt: attempt,
                    new_attempt,
                    world_revision,
                    by: actor.id,
                    at: now,
                }],
                Vec::new(),
            ))
        }
    }
}

fn try_queue_pending_stale_restart(
    next: &mut RunState,
    old_attempt: AttemptId,
    task_id: TaskId,
    pending: PendingStaleRestart,
    now: Timestamp,
) -> Option<Event> {
    if next.control != RunControl::Running
        || !next.holds.is_empty()
        || next.revision_holds.contains(&task_id)
        || budget_gate(next, WorkRole::Worker, now).is_err()
        || next.attempts.contains_key(&pending.new_attempt)
        || pending.handover_input.trim().is_empty()
    {
        return None;
    }
    let task = next.tasks.get(&task_id)?;
    let active = next.active_plan.as_ref()?;
    if task.plan_hash != *active
        || matches!(task.status, TaskStatus::Succeeded | TaskStatus::Cancelled)
        || !blocking_dependencies(task, next).is_empty()
        || covering_attempt(next, task_id).is_some()
        || live_attempt_count(next) >= pending.max_parallel
    {
        return None;
    }
    let trimmed_resources =
        validate_restart_resources(next, task_id, &pending.resources, None).ok()?;
    let plan_hash = task.plan_hash.clone();
    let profile_id = task.profile_id;
    if let Some(candidate) = next.stale_candidates.get_mut(&old_attempt) {
        candidate.reuse = ReuseDecision::Discard;
    }
    next.auto_restarts_used.insert(task_id, 0);
    next.drift_blocked_tasks.remove(&task_id);
    if let Some(task_record) = next.tasks.get_mut(&task_id) {
        task_record.status = TaskStatus::Running;
    }
    next.attempts.insert(
        pending.new_attempt,
        Attempt {
            id: pending.new_attempt,
            task_id,
            plan_hash,
            status: AttemptStatus::Queued,
            profile_id,
            created_at: now,
        },
    );
    next.attempt_inputs
        .insert(pending.new_attempt, pending.handover_input);
    next.attempt_predecessor
        .insert(pending.new_attempt, old_attempt);
    for key in trimmed_resources {
        next.resource_claims.insert(key, pending.new_attempt);
    }
    Some(Event::StaleAttemptRestarted {
        run_id: next.id,
        task: task_id,
        old_attempt,
        new_attempt: pending.new_attempt,
        world_revision: next.world_revision,
        by: pending.requested_by,
        at: now,
    })
}

fn settle_attempt_cancellation(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    cancelled: bool,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_system(actor)?;
    require_created(state)?;
    let (prev_status, task_id) = state
        .attempts
        .get(&attempt)
        .map(|rec| (rec.status, rec.task_id))
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    let mut next = state.clone();
    let mut events = Vec::new();

    if cancelled {
        if !is_confirmed_terminal(prev_status) {
            if let Some(rec) = next.attempts.get_mut(&attempt) {
                rec.status = AttemptStatus::Cancelled;
            }
            release_settled_claims(&mut next);
            if let Some(pending) = next.pending_stale_restarts.remove(&attempt) {
                if let Some(restarted) =
                    try_queue_pending_stale_restart(&mut next, attempt, task_id, pending, now)
                {
                    events.push(restarted);
                } else {
                    if let Some(candidate) = next.stale_candidates.get_mut(&attempt) {
                        candidate.reuse = ReuseDecision::Discard;
                    }
                    next.auto_restarts_used.insert(task_id, 0);
                    next.drift_blocked_tasks.remove(&task_id);
                    if covering_attempt(&next, task_id).is_none() {
                        if let Some(task) = next.tasks.get_mut(&task_id) {
                            if !matches!(task.status, TaskStatus::Succeeded | TaskStatus::Cancelled) {
                                task.status = TaskStatus::Ready;
                            }
                        }
                    }
                    let drifted_paths = next
                        .attempt_validity
                        .get(&attempt)
                        .map(|rec| {
                            validity_event_details(&rec.validity, DriftReason::DirectPathOverlap).1
                        })
                        .unwrap_or_default();
                    events.push(Event::TaskReopenedForDrift {
                        run_id: next.id,
                        task_id,
                        cancelled_attempt: attempt,
                        world_revision: next.world_revision,
                        drifted_paths,
                        at: now,
                    });
                }
            } else if let Some(val_rec) = next.attempt_validity.get(&attempt).cloned() {
                if val_rec.auto_cancel_requested {
                    let used = next.auto_restarts_used.get(&task_id).copied().unwrap_or(0);
                    let max = next.drift_policy.max_auto_restarts_per_task;
                    if used < max {
                        next.auto_restarts_used
                            .insert(task_id, used.saturating_add(1));
                        if let Some(task) = next.tasks.get_mut(&task_id) {
                            if !matches!(task.status, TaskStatus::Succeeded | TaskStatus::Cancelled) {
                                task.status = TaskStatus::Ready;
                            }
                        }
                        let drifted_paths =
                            validity_event_details(&val_rec.validity, DriftReason::DirectPathOverlap)
                                .1;
                        events.push(Event::TaskReopenedForDrift {
                            run_id: next.id,
                            task_id,
                            cancelled_attempt: attempt,
                            world_revision: next.world_revision,
                            drifted_paths,
                            at: now,
                        });
                    } else {
                        if let Some(task) = next.tasks.get_mut(&task_id) {
                            if !matches!(task.status, TaskStatus::Succeeded | TaskStatus::Cancelled) {
                                task.status = TaskStatus::Blocked;
                            }
                        }
                        next.drift_blocked_tasks.insert(task_id);
                        events.push(Event::TaskDriftAutoRestartCapped {
                            run_id: next.id,
                            task_id,
                            cancelled_attempt: attempt,
                            world_revision: next.world_revision,
                            at: now,
                        });
                    }
                }
            }
        } else {
            // Cancel raced with an already-confirmed terminal attempt (e.g.
            // Completed/Failed): never regress status, drop pending restart.
            next.pending_stale_restarts.remove(&attempt);
            release_settled_claims(&mut next);
        }
    } else if !is_confirmed_terminal(prev_status) {
        if let Some(rec) = next.attempts.get_mut(&attempt) {
            rec.status = AttemptStatus::UnknownOutcome;
        }
        next.pending_stale_restarts.remove(&attempt);
        if prev_status != AttemptStatus::UnknownOutcome {
            events.push(Event::AttemptUnknown {
                run_id: next.id,
                attempt_id: attempt,
                by: actor.id,
                at: now,
            });
        }
    } else {
        next.pending_stale_restarts.remove(&attempt);
    }

    Ok(finish(next, events, Vec::new()))
}

fn record_apply_probe(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    probe: &ApplyProbeSummary,
    world_revision: WorldRevision,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_system(actor)?;
    require_created(state)?;
    let cand = state.stale_candidates.get(&attempt).ok_or_else(|| {
        DomainError::InvalidTransition(format!("no stale candidate for attempt {attempt}"))
    })?;
    if !matches!(cand.reason, StaleReason::ExternalDrift { .. }) {
        return Err(DomainError::InvalidTransition(format!(
            "stale candidate for attempt {attempt} is not caused by external drift"
        )));
    }
    if cand.reuse == ReuseDecision::Discard {
        return Err(DomainError::InvalidTransition(format!(
            "stale candidate for attempt {attempt} has been discarded"
        )));
    }
    let mut next = state.clone();
    if let Some(record) = next.stale_candidates.get_mut(&attempt) {
        record.last_probe = Some(probe.clone());
        record.last_probe_world = Some(world_revision);
    }
    Ok(finish(
        next.clone(),
        vec![Event::ApplyProbeRecorded {
            run_id: next.id,
            attempt_id: attempt,
            world_revision,
            probe: probe.clone(),
            at: now,
        }],
        Vec::new(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn record_drift_reverification(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    world_revision: WorldRevision,
    candidate_hash: &ContentHash,
    candidate_commit: Option<&str>,
    check_evidence: &[String],
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_system(actor)?;
    require_created(state)?;
    if world_revision != state.world_revision {
        return Err(DomainError::StaleTarget(format!(
            "drift reverification targets world revision {} but current is {}",
            world_revision.0, state.world_revision.0
        )));
    }
    let cand = state.stale_candidates.get(&attempt).ok_or_else(|| {
        DomainError::StaleTarget(format!("no stale candidate for attempt {attempt}"))
    })?;
    if !matches!(cand.reason, StaleReason::ExternalDrift { .. }) {
        return Err(DomainError::StaleTarget(format!(
            "stale candidate for attempt {attempt} is not caused by external drift"
        )));
    }
    if cand.reuse == ReuseDecision::Discard {
        return Err(DomainError::InvalidTransition(format!(
            "stale candidate for attempt {attempt} has been discarded"
        )));
    }
    let task_id = cand.task_id;
    let attempt_rec = state
        .attempts
        .get(&attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    if attempt_rec.status != AttemptStatus::Completed {
        return Err(DomainError::InvalidTransition(format!(
            "attempt {attempt} is {:?}; only a completed attempt can be drift-reverified",
            attempt_rec.status
        )));
    }
    let task_rec = state
        .tasks
        .get(&task_id)
        .ok_or(DomainError::UnknownTask(task_id))?;
    if task_rec.status != TaskStatus::AwaitingVerification {
        return Err(DomainError::InvalidTransition(format!(
            "task {task_id} is {:?}; drift reverification requires AwaitingVerification",
            task_rec.status
        )));
    }
    let input_hash = cand.input_hash.clone();
    let criteria_hash = cand.criteria_hash.clone();

    let mut next = state.clone();
    if let Some(val_rec) = next.attempt_validity.get_mut(&attempt) {
        val_rec.validity = ExecutionValidity::Valid;
        if let Some(world) = next.world_state.clone() {
            val_rec.base_world = world;
        }
    }
    if let Some(record) = next.stale_candidates.get_mut(&attempt) {
        record.reuse = ReuseDecision::VerifyAgain;
        if let Some(commit) = candidate_commit {
            record.candidate_commit = Some(commit.to_string());
        }
        record.verified_against = Some(ReuseBindings {
            input_hash: input_hash.clone(),
            candidate_hash: candidate_hash.clone(),
            criteria_hash: criteria_hash.clone(),
            environment: format!("world:{}", world_revision.0),
        });
    }
    Ok(finish(
        next.clone(),
        vec![Event::DriftReverified {
            run_id: next.id,
            task_id,
            attempt_id: attempt,
            world_revision,
            input_hash,
            candidate_hash: candidate_hash.clone(),
            criteria_hash,
            check_evidence: check_evidence.to_vec(),
            at: now,
        }],
        Vec::new(),
    ))
}

// Discussion attempts intentionally have no task in the task registry.
#[allow(clippy::too_many_arguments)]
fn queue_leader_discussion(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    message: &str,
    input: &str,
    workspace_read_only: bool,
    intent: crate::DiscussionIntent,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    if state.control != RunControl::Running
        || !state.holds.is_empty()
        || matches!(
            admission(
                state,
                &WorkRequest {
                    role: WorkRole::Leader
                },
                now
            ),
            Admission::Held(_)
        )
    {
        return Err(DomainError::QueueConflict(
            "leader discussion is held or paused".into(),
        ));
    }
    if state.leader_profile.is_none() {
        return Err(DomainError::InvalidCommand(
            "choose a leader profile first".into(),
        ));
    }
    if intent != crate::DiscussionIntent::Discuss && state.active_plan.is_some() {
        return Err(DomainError::InvalidCommand(
            "planning cannot replace an active plan".into(),
        ));
    }
    if intent == crate::DiscussionIntent::Revise && state.pending_plan.is_none() {
        return Err(DomainError::InvalidTransition(
            "there is no pending plan to revise".into(),
        ));
    }
    if state.leader_discussion.iter().any(|turn| {
        state
            .attempts
            .get(&turn.attempt)
            .is_some_and(|attempt| !is_confirmed_terminal(attempt.status))
    }) {
        return Err(DomainError::QueueConflict(
            "the previous leader turn has not finished".into(),
        ));
    }
    if message.trim().is_empty() || message.len() > 16_384 || input.len() > 100_000 {
        return Err(DomainError::InvalidCommand(
            "leader message is empty or too long".into(),
        ));
    }
    let task = TaskId::from_uuid(attempt.uuid());
    if state.attempts.contains_key(&attempt) || state.tasks.contains_key(&task) {
        return Err(DomainError::QueueConflict(
            "leader attempt already exists".into(),
        ));
    }
    let mut next = state.clone();
    next.attempts.insert(
        attempt,
        Attempt {
            id: attempt,
            task_id: task,
            plan_hash: PlanHash::from_hex(""),
            status: AttemptStatus::Queued,
            profile_id: state.leader_profile,
            created_at: now,
        },
    );
    next.attempt_inputs.insert(attempt, input.to_owned());
    next.leader_attempts.insert(attempt);
    next.leader_discussion.push(crate::LeaderDiscussion {
        attempt,
        workspace_read_only,
        intent,
        user: message.to_owned(),
        reply: None,
        thinking: None,
        activities: Vec::new(),
        proposal: None,
        error: None,
    });
    Ok(finish(
        next,
        vec![Event::AttemptQueued {
            run_id: state.id,
            attempt_id: attempt,
            task,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn complete_leader_discussion(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    reply: &Option<String>,
    thinking: &Option<String>,
    activities: &[crate::LeaderActivity],
    proposal: Option<&PlanDocumentV1>,
    committed_proposal: Option<&PlanHash>,
    error: &Option<String>,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user_or_system(actor)?;
    let position = state
        .leader_discussion
        .iter()
        .position(|turn| turn.attempt == attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    if state.control == RunControl::Stopped
        || !state
            .attempts
            .get(&attempt)
            .is_some_and(|item| item.status == AttemptStatus::Running)
    {
        return Err(DomainError::InvalidTransition(
            "leader discussion is no longer running".into(),
        ));
    }
    let mut decision = complete_leader_review(state, &Actor::user(actor.id), attempt, now)?;
    // A discuss turn never creates a pending plan, even when the model
    // ignored its instructions and returned a structured proposal.
    let proposal = if state.leader_discussion[position].intent == crate::DiscussionIntent::Discuss {
        None
    } else {
        proposal
    };
    if let Some(plan) = proposal {
        if state.active_plan.is_some()
            || plan
                .tasks
                .iter()
                .any(|task| task.kind == TaskKind::Integration)
        {
            return Err(DomainError::InvalidCommand(
                "discussion cannot replace an active plan or queue Git integration".into(),
            ));
        }
        let proposed = decide(
            state,
            &Actor {
                id: actor.id,
                kind: ActorKind::Leader,
            },
            &Command::ProposePlan { plan: plan.clone() },
            now,
        )?;
        // Merge the proposal and the terminal observation in one revision.
        decision.next.plans = proposed.next.plans;
        decision.next.pending_plan = proposed.next.pending_plan;
        decision.events.extend(proposed.events);
        decision.next.leader_discussion[position].proposal = decision.next.pending_plan.clone();
    } else if state.leader_discussion[position].intent != crate::DiscussionIntent::Discuss {
        if let Some(hash) = committed_proposal {
            if state.pending_plan.as_ref() == Some(hash) {
                decision.next.leader_discussion[position].proposal = Some(hash.clone());
            }
        }
    }
    let item = &mut decision.next.leader_discussion[position];
    item.reply.clone_from(reply);
    item.thinking = thinking.as_ref().and_then(|text| {
        if text.trim().is_empty() {
            return None;
        }
        let max_bytes = 32 * 1024;
        let end = text.floor_char_boundary(text.len().min(max_bytes));
        Some(text[..end].to_owned())
    });
    item.activities = activities.iter().take(64).cloned().collect();
    item.error.clone_from(error);
    Ok(decision)
}

/// Durably record one worker result (P4 durable worker-done command).
///
/// Worker role or user only: the leader can never file a result for its
/// own plan, and the verifier/system never complete work. The attempt
/// must be live (queued through running, including unknown outcome after
/// reconcile proves no duplicate send); a terminal attempt is a replay
/// or a foreign result and is refused. The criteria must match the
/// task's current criteria — a result sealed under moved criteria is
/// stale and must be re-sealed, never recorded. Recording parks the task
/// in `AwaitingVerification` and completes the attempt; it never marks
/// `Succeeded`, and a task that already succeeded on identical bytes
/// keeps its acceptance (same-bytes re-record is a no-op park).
#[allow(clippy::too_many_arguments)]
fn record_worker_result(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    input_hash: &ContentHash,
    candidate_hash: &ContentHash,
    criteria_hash: &ContentHash,
    candidate_commit: Option<&str>,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_created(state)?;
    if !matches!(actor.kind, ActorKind::Worker | ActorKind::User) {
        return Err(DomainError::Forbidden);
    }
    let attempt_state = state
        .attempts
        .get(&attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    let task_id = attempt_state.task_id;
    let task_state = state
        .tasks
        .get(&task_id)
        .ok_or(DomainError::UnknownTask(task_id))?;
    if !matches!(
        attempt_state.status,
        AttemptStatus::Queued
            | AttemptStatus::Dispatching
            | AttemptStatus::Running
            | AttemptStatus::WaitingForApproval
            | AttemptStatus::WaitingForInput
            | AttemptStatus::Reconciling
            | AttemptStatus::UnknownOutcome
    ) {
        return Err(DomainError::InvalidTransition(format!(
            "attempt {attempt} is {:?}; only a live attempt can record a worker result",
            attempt_state.status,
        )));
    }
    if criteria_hash != &crate::criteria_hash_for(&task_state.verify) {
        return Err(DomainError::InvalidTransition(format!(
            "stale worker result for task {task_id}: criteria changed since the seal; \
             criteria change only through an approved plan revision, re-seal and resubmit",
        )));
    }
    // The input binding itself is sealed by the application layer
    // (`seal_candidate` checks membership before issuing this command);
    // the hashes travel here so the event carries the exact seal.
    let mut next = state.clone();
    let drifted_validity = next
        .attempt_validity
        .get(&attempt)
        .filter(|rec| !rec.validity.is_valid())
        .cloned();
    if let Some(record) = next.attempts.get_mut(&attempt) {
        record.status = AttemptStatus::Completed;
    }
    if let Some(task_record) = next.tasks.get_mut(&task_id) {
        let same_acceptance = drifted_validity.is_none()
            && task_record.status == TaskStatus::Succeeded
            && next
                .verified_outputs
                .get(&task_id)
                .is_some_and(|accepted| accepted == candidate_hash);
        if same_acceptance {
            // Same bytes re-recorded: the acceptance still stands.
        } else {
            if task_record.status == TaskStatus::Succeeded {
                next.verified_outputs.remove(&task_id);
            }
            task_record.status = TaskStatus::AwaitingVerification;
        }
    }
    release_settled_claims(&mut next);
    let mut events = vec![Event::WorkerResultRecorded {
        run_id: next.id,
        attempt_id: attempt,
        task: task_id,
        input_hash: input_hash.clone(),
        candidate_hash: candidate_hash.clone(),
        criteria_hash: criteria_hash.clone(),
        by: actor.id,
        at: now,
    }];
    if let Some(val_rec) = drifted_validity {
        let base_world = val_rec.base_world.revision;
        let (detected_at_world, drifted_paths) = match &val_rec.validity {
            ExecutionValidity::Stale {
                detected_at_world,
                drifted_paths,
                ..
            }
            | ExecutionValidity::Uncertain {
                detected_at_world,
                drifted_paths,
                ..
            } => (*detected_at_world, drifted_paths.clone()),
            ExecutionValidity::Valid => (base_world, Vec::new()),
        };
        let bound_plan = next.attempts[&attempt].plan_hash.clone();
        let mut inserted_stale = false;
        next.stale_candidates
            .entry(attempt)
            .or_insert_with(|| {
                inserted_stale = true;
                StaleCandidate {
                    attempt_id: attempt,
                    task_id,
                    bound_plan: bound_plan.clone(),
                    input_hash: input_hash.clone(),
                    candidate_hash: candidate_hash.clone(),
                    criteria_hash: criteria_hash.clone(),
                    environment: format!("world:{}", base_world.0),
                    reuse: ReuseDecision::NeedsAssessment,
                    verified_against: None,
                    reason: StaleReason::ExternalDrift {
                        base_world,
                        detected_at_world,
                        drifted_paths,
                    },
                    candidate_commit: candidate_commit.map(str::to_string),
                    last_probe: None,
                    last_probe_world: None,
                }
            });
        if inserted_stale {
            events.push(Event::StaleCandidateRecorded {
                run_id: next.id,
                attempt_id: attempt,
                task: task_id,
                bound_plan,
                candidate: candidate_hash.clone(),
                by: actor.id,
                at: now,
            });
        }
    }
    Ok(finish(next, events, Vec::new()))
}

/// Materialize a task's verify spec. Declared specs win; integration
/// tasks without one get a synthesized contract derived from their
/// approved checks, since their gate is the mechanical check run rather
/// than an agent verdict. Validation guarantees the spec exists and is
/// non-empty, so the synthesis below cannot invent criteria.
fn task_verify(plan_task: &crate::PlanTaskV1) -> VerifySpec {
    if let Some(verify) = plan_task.verify.clone() {
        return verify;
    }
    let (good_ref, check_count) = plan_task
        .integration
        .as_ref()
        .map(|spec| (spec.good_ref.clone(), spec.check_count()))
        .unwrap_or_default();
    VerifySpec {
        method: "integration".to_string(),
        criteria: vec![format!(
            "promote {good_ref} after {check_count} approved check(s)"
        )],
    }
}

/// Durably record one mechanical Git integration (P3 Task 5).
///
/// User or system only: the daemon driver and the owner endpoint are the
/// only writers; workers and verifiers never move the good ref. The
/// attempt must be Dispatching (claimed for this integration, never sent
/// to a harness) and bound to the active plan; the task must be an
/// integration task. Anything else is a contract violation, not a
/// retryable failure. Recording marks the attempt `Completed` and the
/// task `Succeeded`, files the merge commit as this task's verified
/// output (so dependents build on exactly what promoted), and emits the
/// full CAS receipt as evidence.
/// Set (or clear) the run-wide profile for one agent role. User only.
/// The choice never touches live work: attempts keep the profile they
/// dispatched with; only later dispatches resolve through the new
/// default. Clearing restores defer-when-unpinned behavior.
fn set_run_profile(
    state: &RunState,
    actor: &Actor,
    role: crate::ProfileRole,
    profile: Option<crate::ProfileId>,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    let mut next = state.clone();
    match role {
        crate::ProfileRole::Worker => next.worker_profile = profile,
        crate::ProfileRole::Leader => next.leader_profile = profile,
    }
    Ok(finish(
        next.clone(),
        vec![Event::RunProfileSet {
            run_id: next.id,
            role,
            profile,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Queue one leader review turn against a task. Unlike a worker queue,
/// the task keeps its status: a review advises on parked work without
/// moving it. The review never seals a worker candidate (worker-result
/// import refuses leader attempts); its output returns through handover
/// import. User only.
fn queue_leader_review(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    task: crate::TaskId,
    input: &str,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    if state.control != RunControl::Running {
        return Err(DomainError::QueueConflict(format!(
            "the queue gate is closed while the run is {:?}",
            state.control
        )));
    }
    if !state.holds.is_empty() {
        return Err(DomainError::QueueConflict(
            "the queue gate is closed while the run is held".to_string(),
        ));
    }
    if input.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "a queued leader review needs a non-empty input".to_string(),
        ));
    }
    let task_state = state
        .tasks
        .get(&task)
        .ok_or(DomainError::UnknownTask(task))?;
    let Some(active) = state.active_plan.as_ref() else {
        return Err(DomainError::QueueConflict(
            "the run has no active plan".to_string(),
        ));
    };
    if task_state.plan_hash != *active {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is bound to a superseded plan"
        )));
    }
    if state.revision_holds.contains(&task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is held by a pending revision proposal; it queues again after the user decides"
        )));
    }
    if state.attempts.contains_key(&attempt) {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} is already queued"
        )));
    }
    let mut next = state.clone();
    release_settled_claims(&mut next);
    next.attempts.insert(
        attempt,
        Attempt {
            id: attempt,
            task_id: task,
            plan_hash: task_state.plan_hash.clone(),
            status: AttemptStatus::Queued,
            profile_id: None,
            created_at: now,
        },
    );
    // Queueing never rewrites an existing entry: new input waits for a
    // new attempt.
    next.attempt_inputs.insert(attempt, input.to_string());
    next.leader_attempts.insert(attempt);
    Ok(finish(
        next.clone(),
        vec![Event::AttemptQueued {
            run_id: next.id,
            attempt_id: attempt,
            task,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Close a leader review turn after its output returned through
/// handover import. Only the operator closes reviews, and only live
/// leader attempts close: the attempt must have been queued by
/// [`Command::QueueLeaderReview`] and must not be terminal. Closing
/// releases the task cover so the waiting worker can dispatch; the
/// task itself keeps its status — a review advises, it never moves
/// the task. A cancel intent rides along so a lingering harness
/// session is reaped instead of leaking.
fn complete_leader_review(
    state: &RunState,
    actor: &Actor,
    attempt: AttemptId,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    let attempt_state = state
        .attempts
        .get(&attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    if !state.leader_attempts.contains(&attempt) {
        return Err(DomainError::InvalidCommand(format!(
            "attempt {attempt} is not a leader review; only queued leader reviews complete this way"
        )));
    }
    if !matches!(
        attempt_state.status,
        AttemptStatus::Queued
            | AttemptStatus::Dispatching
            | AttemptStatus::Running
            | AttemptStatus::WaitingForApproval
            | AttemptStatus::WaitingForInput
            | AttemptStatus::Reconciling
            | AttemptStatus::UnknownOutcome
    ) {
        return Err(DomainError::InvalidTransition(format!(
            "attempt {attempt} is already {:?}; only a live review completes",
            attempt_state.status
        )));
    }
    let task = attempt_state.task_id;
    let mut next = state.clone();
    if let Some(record) = next.attempts.get_mut(&attempt) {
        record.status = AttemptStatus::Completed;
    }
    release_settled_claims(&mut next);
    Ok(finish(
        next.clone(),
        vec![Event::LeaderReviewCompleted {
            run_id: next.id,
            attempt_id: attempt,
            task,
            by: actor.id,
            at: now,
        }],
        vec![Effect::CancelAttempt {
            attempt_id: attempt,
        }],
    ))
}

#[allow(clippy::too_many_arguments)]
fn record_integration(
    state: &RunState,
    actor: &Actor,
    task: TaskId,
    attempt: AttemptId,
    candidate_commit: &str,
    previous_head: &str,
    new_head: &str,
    check_evidence: &[String],
    candidate_attempts: &[AttemptId],
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_created(state)?;
    if !matches!(actor.kind, ActorKind::User | ActorKind::System) {
        return Err(DomainError::Forbidden);
    }
    if candidate_commit.trim().is_empty() || new_head.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "integration receipt needs a candidate commit and a new head".to_string(),
        ));
    }
    let record = state
        .attempts
        .get(&attempt)
        .ok_or(DomainError::UnknownAttempt(attempt))?;
    if record.task_id != task {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} does not belong to task {task}"
        )));
    }
    if record.status != AttemptStatus::Dispatching {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} is {:?}, not claimed for integration",
            record.status
        )));
    }
    if let Some(active) = state.active_plan.as_ref() {
        if &record.plan_hash != active {
            return Err(DomainError::QueueConflict(format!(
                "attempt {attempt} is bound to a stale plan; re-queue under the active plan"
            )));
        }
    }
    let task_state = state
        .tasks
        .get(&task)
        .ok_or(DomainError::UnknownTask(task))?;
    if task_state.kind != TaskKind::Integration {
        return Err(DomainError::InvalidCommand(format!(
            "task {task} is {:?}, not an integration task; mechanical promotion is refused",
            task_state.kind
        )));
    }
    for cand_attempt in candidate_attempts {
        if let Some(val_rec) = state.attempt_validity.get(cand_attempt) {
            if !val_rec.validity.is_valid() {
                return Err(DomainError::StaleTarget(format!(
                    "candidate attempt {cand_attempt} is {:?} due to external drift; integration refused",
                    val_rec.validity
                )));
            }
        }
    }
    let dep_tasks: BTreeSet<TaskId> = task_state
        .depends_on
        .iter()
        .chain(&task_state.data_depends_on)
        .copied()
        .collect();
    let completed_predecessors: BTreeSet<AttemptId> = state
        .attempts
        .values()
        .filter(|a| dep_tasks.contains(&a.task_id) && a.status == AttemptStatus::Completed)
        .filter_map(|a| {
            let pred = state.attempt_predecessor.get(&a.id)?;
            state
                .attempts
                .get(pred)
                .is_some_and(|p| p.task_id == a.task_id && p.status == AttemptStatus::Completed)
                .then_some(*pred)
        })
        .collect();
    for dep_attempt in state.attempts.values() {
        if dep_tasks.contains(&dep_attempt.task_id)
            && dep_attempt.status == AttemptStatus::Completed
        {
            let discarded = state
                .stale_candidates
                .get(&dep_attempt.id)
                .is_some_and(|c| c.reuse == ReuseDecision::Discard);
            if discarded || completed_predecessors.contains(&dep_attempt.id) {
                continue;
            }
            if let Some(val_rec) = state.attempt_validity.get(&dep_attempt.id) {
                if !val_rec.validity.is_valid() {
                    return Err(DomainError::StaleTarget(format!(
                        "dependency task {} completed attempt {} is {:?} due to external drift; integration refused",
                        dep_attempt.task_id, dep_attempt.id, val_rec.validity
                    )));
                }
            }
        }
    }
    let mut next = state.clone();
    if let Some(record) = next.attempts.get_mut(&attempt) {
        record.status = AttemptStatus::Completed;
    }
    if let Some(task_record) = next.tasks.get_mut(&task) {
        task_record.status = TaskStatus::Succeeded;
    }
    next.verified_outputs
        .insert(task, ContentHash::from_hex(new_head));
    release_settled_claims(&mut next);
    Ok(finish(
        next.clone(),
        vec![Event::IntegrationPromoted {
            run_id: next.id,
            task_id: task,
            attempt_id: attempt,
            candidate_commit: candidate_commit.to_string(),
            previous_head: previous_head.to_string(),
            new_head: new_head.to_string(),
            check_evidence: check_evidence.to_vec(),
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Propose an immutable revision of the active plan (P3 Task 4).
///
/// The leader or the user proposes the full replacement document with
/// the reason it exists. A revision that moves verification criteria
/// must carry an explanation — without one the proposal is refused and
/// the run is untouched. The impact (changed nodes plus data
/// descendants, expanded only by the leader's semantic nodes) becomes
/// the pending hold set: impacted queued descendants wait for the
/// user's decision, running attempts continue untouched on their old
/// binding. A newer proposal supersedes the pending one, like plans.
#[allow(clippy::too_many_arguments)]
fn propose_revision(
    state: &RunState,
    actor: &Actor,
    plan: &PlanDocumentV1,
    reason: &str,
    criteria_explanation: &Option<String>,
    semantic_affected: &[TaskId],
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_created(state)?;
    if !matches!(actor.kind, ActorKind::Leader | ActorKind::User) {
        return Err(DomainError::Forbidden);
    }
    if state.control == RunControl::Stopped {
        return Err(DomainError::InvalidTransition(
            "cannot propose a revision for a stopped run".to_string(),
        ));
    }
    let Some(base_plan) = state.active_plan.clone() else {
        return Err(DomainError::InvalidTransition(
            "the run has no active plan; propose an initial plan first".to_string(),
        ));
    };
    if state.pending_plan.is_some() {
        return Err(DomainError::InvalidTransition(
            "an initial plan proposal is already pending; resolve it before proposing a revision"
                .to_string(),
        ));
    }
    if reason.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "a revision proposal needs a reason for the user review".to_string(),
        ));
    }
    let hash = validate_plan(plan)?;
    if hash == base_plan {
        return Err(DomainError::InvalidTransition(
            "the revision is identical to the active plan".to_string(),
        ));
    }
    if matches!(
        state.plans.get(&hash).map(|entry| entry.status),
        Some(PlanStatus::Approved)
    ) {
        return Err(DomainError::InvalidTransition(
            "the revised plan is already approved".to_string(),
        ));
    }
    let base_document = state
        .plans
        .get(&base_plan)
        .map(|entry| entry.document.clone())
        .ok_or_else(|| DomainError::UnknownPlan(base_plan.clone()))?;
    if criteria_changed(&base_document, plan)? {
        let explained = criteria_explanation
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        if !explained {
            let changed = describe_criteria_impact(&base_document, plan)?.changed_tasks;
            return Err(DomainError::InvalidCommand(format!(
                "a revision changing verification criteria needs an explanation \
                 covering the requirement and verdict impact plus the reverify tasks \
                 (criteria changed for tasks: {changed:?})"
            )));
        }
    }
    let mut impact = assess_impact(&base_document, plan)?;
    let new_ids: BTreeSet<TaskId> = plan.tasks.iter().map(|task| task.id).collect();
    let mut semantic = BTreeSet::new();
    for node in semantic_affected {
        if !new_ids.contains(node) {
            return Err(DomainError::InvalidCommand(format!(
                "semantic node {node} is not part of the revised plan"
            )));
        }
        semantic.insert(*node);
    }
    impact = impact.expanded_with(semantic.clone());

    let mut next = state.clone();
    if let Some(previous) = next.pending_revision.take() {
        if previous.plan_hash != hash {
            if let Some(entry) = next.plans.get_mut(&previous.plan_hash) {
                entry.status = PlanStatus::Superseded;
            }
        }
    }
    next.plans.insert(
        hash.clone(),
        PlanRevision {
            hash: hash.clone(),
            document: plan.clone(),
            status: PlanStatus::Proposed,
            proposed_by: actor.id,
            proposed_at: now,
            approved_by: None,
            approved_at: None,
        },
    );
    let impacted: Vec<TaskId> = impact.impacted().into_iter().collect();
    next.pending_revision = Some(crate::PendingRevision {
        base_plan: base_plan.clone(),
        plan_hash: hash.clone(),
        document: plan.clone(),
        reason: reason.to_string(),
        criteria_explanation: criteria_explanation.clone(),
        impact,
        semantic_affected: semantic,
        proposed_by: actor.id,
        proposed_at: now,
    });
    next.revision_holds = impacted.iter().copied().collect();
    Ok(finish(
        next.clone(),
        vec![Event::PlanRevisionProposed {
            run_id: next.id,
            base_plan,
            plan_hash: hash,
            impacted,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Activate the pending revision proposal (P3 Task 4).
///
/// User only. The target hash must be the pending revision — anything
/// else conflicts, so a stale tab can never activate unreviewed
/// content — and the revision must still be based on the active plan.
/// Every task present in the new document is rebound to it (status and
/// repair budget preserved); tasks whose data inputs the impact names
/// lose an acceptance they held, because verification must come first,
/// never a silent carry-over. Order-only changes invalidate nothing.
/// Running attempts keep their old binding: only tasks move.
fn approve_revision(
    state: &RunState,
    actor: &Actor,
    plan_hash: &PlanHash,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user(actor)?;
    require_created(state)?;
    let Some(pending) = state.pending_revision.clone() else {
        return Err(DomainError::InvalidTransition(
            "no revision proposal is pending".to_string(),
        ));
    };
    if pending.plan_hash != *plan_hash {
        return Err(DomainError::PlanHashMismatch);
    }
    if state.active_plan.as_ref() != Some(&pending.base_plan) {
        return Err(DomainError::InvalidTransition(format!(
            "the revision was proposed against {} but the active plan is now {}; \
             re-propose against the current revision",
            pending.base_plan,
            state
                .active_plan
                .as_ref()
                .map(PlanHash::as_str)
                .unwrap_or("<none>"),
        )));
    }

    let mut next = state.clone();
    if let Some(old_hash) = next.active_plan.take() {
        if old_hash != *plan_hash {
            if let Some(old) = next.plans.get_mut(&old_hash) {
                old.status = PlanStatus::Superseded;
            }
        }
    }
    let document = {
        let approved = next
            .plans
            .get_mut(plan_hash)
            .expect("pending revision is stored");
        approved.status = PlanStatus::Approved;
        approved.approved_by = Some(actor.id);
        approved.approved_at = Some(now);
        approved.document.clone()
    };
    next.active_plan = Some(plan_hash.clone());
    // Rebase before clearing: the invalidation reads the pending impact.
    let invalidated = rebase_tasks_for_revision(&mut next, &document, plan_hash);
    next.pending_revision = None;
    next.revision_holds.clear();
    Ok(finish(
        next.clone(),
        vec![Event::PlanRevisionApproved {
            run_id: next.id,
            base_plan: pending.base_plan,
            plan_hash: plan_hash.clone(),
            invalidated,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Rebind every task present in the newly approved document to the new
/// revision, preserving status and repair budget. Fresh tasks enter
/// `Pending`; tasks the impact names lose a held acceptance (verified
/// output cleared, parked for verification first). Returns the
/// invalidated tasks in stable order.
fn rebase_tasks_for_revision(
    next: &mut RunState,
    document: &PlanDocumentV1,
    plan_hash: &PlanHash,
) -> Vec<TaskId> {
    let impacted: BTreeSet<TaskId> = next
        .pending_revision
        .as_ref()
        .map(|pending| pending.impact.impacted())
        .unwrap_or_default();
    let mut invalidated = Vec::new();
    for plan_task in &document.tasks {
        let verify = task_verify(plan_task);
        match next.tasks.entry(plan_task.id) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Task {
                    id: plan_task.id,
                    plan_hash: plan_hash.clone(),
                    kind: plan_task.kind.clone(),
                    objective: plan_task.objective.clone(),
                    status: TaskStatus::Pending,
                    depends_on: plan_task.depends_on.clone(),
                    data_depends_on: plan_task.data_depends_on.clone(),
                    verify,
                    profile_id: plan_task.profile_id,
                    max_repair_rounds: plan_task.max_repair_rounds,
                    repair_rounds_used: 0,
                });
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let task = entry.get_mut();
                task.plan_hash = plan_hash.clone();
                task.kind = plan_task.kind.clone();
                task.objective = plan_task.objective.clone();
                task.depends_on = plan_task.depends_on.clone();
                task.data_depends_on = plan_task.data_depends_on.clone();
                task.verify = verify;
                task.profile_id = plan_task.profile_id;
                task.max_repair_rounds = plan_task.max_repair_rounds;
                if impacted.contains(&plan_task.id) && task.status == TaskStatus::Succeeded {
                    task.status = TaskStatus::AwaitingVerification;
                    next.verified_outputs.remove(&plan_task.id);
                    invalidated.push(plan_task.id);
                }
            }
        }
    }
    invalidated
}

/// Conclude the reuse assessment of one quarantined stale result
/// (P3 Task 4).
///
/// User or leader. `NeedsAssessment` is the initial state, never a
/// conclusion. `ReuseUnchangedEvidence` is refused unless every
/// binding still matches the quarantined record — and it restores a
/// parked acceptance so the evidence is reused without
/// re-verification. `Repair` anchors a repair base on the assessed
/// predecessor so follow-up chains from it. `VerifyAgain` parks the
/// result for a verifier verdict under the current bindings.
/// `Discard` of a parked task without newer evidence reopens it for
/// fresh implementation. Nothing here ever rewrites the quarantined
/// provenance, and a task that already succeeded under the active
/// revision is never overwritten.
#[allow(clippy::too_many_arguments)]
fn assess_reuse_decision(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    decision: ReuseDecision,
    current: &ReuseBindings,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    if !matches!(actor.kind, ActorKind::User | ActorKind::Leader) {
        return Err(DomainError::Forbidden);
    }
    require_created(state)?;
    if decision == ReuseDecision::NeedsAssessment {
        return Err(DomainError::InvalidCommand(
            "a reuse assessment must conclude with VerifyAgain, Repair, Discard or ReuseUnchangedEvidence; NeedsAssessment is the initial state only"
                .to_string(),
        ));
    }
    let candidate = state
        .stale_candidates
        .get(&attempt)
        .cloned()
        .ok_or_else(|| {
            DomainError::InvalidCommand(format!(
                "no quarantined result for attempt {attempt}; only stale results from a superseded revision can be assessed"
            ))
        })?;
    let task_state = state
        .tasks
        .get(&candidate.task_id)
        .cloned()
        .ok_or(DomainError::UnknownTask(candidate.task_id))?;
    let retained = Some(&task_state.plan_hash) == state.active_plan.as_ref();

    let mut next = state.clone();
    match decision {
        ReuseDecision::NeedsAssessment => {
            return Err(DomainError::InvalidCommand(
                "NeedsAssessment is the initial state, not a conclusion".to_string(),
            ));
        }
        ReuseDecision::ReuseUnchangedEvidence => {
            if matches!(candidate.reason, StaleReason::ExternalDrift { .. }) {
                return Err(DomainError::InvalidTransition(format!(
                    "attempt {attempt} is quarantined for external drift; ReuseUnchangedEvidence is forbidden — use VerifyAgain, Repair, or Discard"
                )));
            }
            if !candidate.matches(current) {
                return Err(DomainError::InvalidCommand(format!(
                    "stale result for task {} has moving bindings; reuse needs VerifyAgain, not a silent accept",
                    candidate.task_id,
                )));
            }
            if !retained {
                return Err(DomainError::InvalidCommand(format!(
                    "task {} was removed by the revision; its result cannot be reused",
                    candidate.task_id,
                )));
            }
            // A task that already succeeded under the active revision
            // keeps its newer acceptance; otherwise the parked task
            // succeeds on the reused evidence.
            if matches!(
                task_state.status,
                TaskStatus::Pending | TaskStatus::AwaitingVerification
            ) {
                if let Some(task) = next.tasks.get_mut(&candidate.task_id) {
                    task.status = TaskStatus::Succeeded;
                }
                next.verified_outputs
                    .insert(candidate.task_id, candidate.candidate_hash.clone());
            }
        }
        ReuseDecision::VerifyAgain => {
            // The task waits for a verifier verdict under the current
            // bindings; the quarantine judge accepts exactly that.
        }
        ReuseDecision::Repair => {
            // Anchor one repair attempt on the assessed predecessor, so
            // follow-up chains from the quarantined result instead of
            // silently re-implementing. Only a parked task can anchor.
            if task_state.status == TaskStatus::AwaitingVerification {
                next.repair_base.insert(candidate.task_id, attempt);
            }
        }
        ReuseDecision::Discard => {
            // A parked task with no newer acceptance reopens for fresh
            // implementation; anything newer is left alone.
            if task_state.status == TaskStatus::AwaitingVerification
                && !next.verified_outputs.contains_key(&candidate.task_id)
            {
                if let Some(task) = next.tasks.get_mut(&candidate.task_id) {
                    task.status = TaskStatus::Ready;
                }
            }
        }
    }
    if let Some(record) = next.stale_candidates.get_mut(&attempt) {
        record.reuse = decision;
        record.verified_against = Some(current.clone());
    }
    Ok(finish(
        next.clone(),
        vec![Event::ReuseAssessed {
            run_id: next.id,
            attempt_id: attempt,
            decision,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Judge one independent verifier verdict (P3 Task 2).
///
/// Only a verifier — or the user carrying a same-session override — may
/// submit. The leader, workers and the system are refused: the leader can
/// never force a pass, and a verdict never rewrites history.
fn submit_verification(
    state: &RunState,
    actor: &Actor,
    task: crate::TaskId,
    attempt: crate::AttemptId,
    report: &crate::VerificationReport,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    if !matches!(actor.kind, ActorKind::Verifier | ActorKind::User) {
        return Err(DomainError::Forbidden);
    }
    require_created(state)?;
    let task_state = state
        .tasks
        .get(&task)
        .cloned()
        .ok_or(DomainError::UnknownTask(task))?;
    let attempt_task = state
        .attempts
        .get(&attempt)
        .map(|record| record.task_id)
        .ok_or(DomainError::QueueConflict(format!(
            "attempt {attempt} is unknown to this run"
        )))?;
    if attempt_task != task {
        return Err(DomainError::InvalidCommand(format!(
            "attempt {attempt} does not belong to task {task}"
        )));
    }
    let attempt_record = state
        .attempts
        .get(&attempt)
        .expect("attempt membership checked above")
        .clone();
    // An attempt bound to a superseded revision never judges against the
    // active plan: its result is quarantined with the original
    // provenance, and reuse waits for an explicit assessment.
    if state
        .active_plan
        .as_ref()
        .is_some_and(|active| attempt_record.plan_hash != *active)
    {
        return record_stale_result(
            state,
            actor,
            task,
            attempt,
            &attempt_record,
            &task_state,
            report,
            now,
        );
    }
    // A Blocked task resumes here: after recovery the next verdict is a
    // fresh verification that preserves the repair rounds the block never
    // consumed. Any other non-open status is a stale verdict.
    if !matches!(
        task_state.status,
        TaskStatus::AwaitingVerification | TaskStatus::Blocked
    ) {
        return Err(DomainError::InvalidTransition(format!(
            "task {task} is not open for verification (it is {:?}); \
             stale verdict, reverify against the current seal",
            task_state.status,
        )));
    }
    if report.outcome == VerificationOutcome::Pass {
        if let Some(val_rec) = state.attempt_validity.get(&attempt) {
            if !val_rec.validity.is_valid() {
                return Err(DomainError::StaleTarget(format!(
                    "attempt {attempt} is {:?} due to external drift; reverify against the current world before passing",
                    val_rec.validity
                )));
            }
        }
    }
    check_report(&task_state, report)?;
    check_verifier_independence(state, actor, attempt, report)?;
    Ok(apply_verdict_routing(
        state.clone(),
        actor,
        task,
        attempt,
        &task_state,
        report,
        now,
    ))
}

/// Verifier independence: the default verifier runs in its own session.
/// A verdict from the worker's own session is refused unless the user
/// overrode it for this task — and only a user-carried submission may
/// carry that override.
fn check_verifier_independence(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    report: &crate::VerificationReport,
) -> Result<(), DomainError> {
    if let Some(session) = state.attempt_sessions.get(&attempt) {
        if session.thread_id == report.verifier_thread && !report.same_session_override {
            return Err(DomainError::Forbidden);
        }
    }
    if report.same_session_override && actor.kind != ActorKind::User {
        return Err(DomainError::Forbidden);
    }
    Ok(())
}

/// Apply one judged verdict to its task: the shared tail of the live
/// verification path and the quarantine re-verification path. The
/// verdict is the evidence the candidate-producing attempt's output
/// exists, so the attempt completes and its resource claims release,
/// freeing the repair or downstream work.
fn apply_verdict_routing(
    next: RunState,
    actor: &Actor,
    task: crate::TaskId,
    attempt: crate::AttemptId,
    task_state: &Task,
    report: &crate::VerificationReport,
    now: Timestamp,
) -> Decision {
    let routing = decide_quality(task_state, report.outcome);
    let mut next = next;
    // The candidate-producing attempt is done producing: the verdict is
    // the evidence its output exists. Marking it completed also releases
    // its resource claims below, freeing the repair or downstream work.
    if let Some(record) = next.attempts.get_mut(&attempt) {
        record.status = AttemptStatus::Completed;
    }
    match &routing {
        QualityDecision::Accepted => {
            if let Some(task_record) = next.tasks.get_mut(&task) {
                task_record.status = TaskStatus::Succeeded;
            }
            next.verified_outputs
                .insert(task, report.subject_hash.clone());
            next.repair_base.remove(&task);
        }
        QualityDecision::Repair { round } => {
            if let Some(task_record) = next.tasks.get_mut(&task) {
                // A resumption from Blocked reopens the task; a repair
                // verdict never leaves it parked as Blocked.
                task_record.status = TaskStatus::AwaitingVerification;
                task_record.repair_rounds_used = *round;
            }
            // Anchor one repair attempt to this predecessor; the repair
            // queue consumes the base, so a repair always chains from its
            // verdict.
            next.repair_base.insert(task, attempt);
        }
        QualityDecision::Blocked => {
            if let Some(task_record) = next.tasks.get_mut(&task) {
                task_record.status = TaskStatus::Blocked;
            }
            next.repair_base.remove(&task);
        }
        QualityDecision::AskLeader => {
            // Repair budget exhausted: park for leader analysis through the
            // normal scheduled gates. No silent retry, no pass, no bypass.
            // Set explicitly so a resumption from Blocked parks open rather
            // than staying Blocked.
            if let Some(task_record) = next.tasks.get_mut(&task) {
                task_record.status = TaskStatus::AwaitingVerification;
            }
            next.repair_base.remove(&task);
        }
        QualityDecision::Disputed => {}
    }
    release_settled_claims(&mut next);
    finish(
        next.clone(),
        vec![Event::VerificationSubmitted {
            run_id: next.id,
            task,
            attempt_id: attempt,
            outcome: report.outcome,
            decision: routing,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    )
}

/// Quarantine the result of an attempt bound to a superseded revision
/// (P3 Task 4).
///
/// The result is stored with its original plan binding — never
/// relabeled — and waits for an explicit [`Command::AssessReuse`].
/// The old attempt completes, and a running task parks for
/// verification; a task that already succeeded under the active
/// revision is never overwritten. When the quarantined result was
/// assessed as [`ReuseDecision::VerifyAgain`] and this verdict cites
/// exactly the assessed current bindings, the verdict concludes
/// normally under the current criteria: verification first, not a
/// silent carry-over and not a whole re-implementation.
#[allow(clippy::too_many_arguments)]
fn record_stale_result(
    state: &RunState,
    actor: &Actor,
    task: crate::TaskId,
    attempt: crate::AttemptId,
    attempt_record: &Attempt,
    task_state: &Task,
    report: &crate::VerificationReport,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    let mut next = state.clone();
    if !next.stale_candidates.contains_key(&attempt) {
        let input_hash = next
            .attempt_inputs
            .get(&attempt)
            .map(|input| content_hash_of(input.as_bytes()))
            .unwrap_or_else(|| ContentHash::from_hex(""));
        next.stale_candidates.insert(
            attempt,
            StaleCandidate {
                attempt_id: attempt,
                task_id: task,
                bound_plan: attempt_record.plan_hash.clone(),
                input_hash,
                candidate_hash: report.subject_hash.clone(),
                criteria_hash: report.criteria_hash.clone(),
                environment: report.environment.clone(),
                reuse: ReuseDecision::NeedsAssessment,
                verified_against: None,
                reason: crate::StaleReason::PlanSuperseded,
                candidate_commit: None,
                last_probe: None,
                last_probe_world: None,
            },
        );
    }
    let assessed = next
        .stale_candidates
        .get(&attempt)
        .expect("quarantined above")
        .clone();

    // Verification-first follow-up: the assessment authorized exactly
    // one re-verification of these bytes under the current bindings.
    if task_state.status == TaskStatus::AwaitingVerification
        && assessed.reuse == ReuseDecision::VerifyAgain
        && Some(&task_state.plan_hash) == next.active_plan.as_ref()
    {
        if let Some(current) = assessed.verified_against.clone() {
            // All four bindings must still hold: the input is re-rendered
            // from the current snapshot, so a shift between assessment
            // and re-verdict stays quarantined instead of concluding.
            let fresh_input = content_hash_of(render_input(state, task_state).as_bytes());
            if report.subject_hash == assessed.candidate_hash
                && report.criteria_hash == current.criteria_hash
                && report.environment == current.environment
                && fresh_input == current.input_hash
            {
                check_report(task_state, report)?;
                check_verifier_independence(state, actor, attempt, report)?;
                return Ok(apply_verdict_routing(
                    next, actor, task, attempt, task_state, report, now,
                ));
            }
        }
    }

    if !is_confirmed_terminal(attempt_record.status) {
        if let Some(record) = next.attempts.get_mut(&attempt) {
            record.status = AttemptStatus::Completed;
        }
    }
    if task_state.status == TaskStatus::Running {
        if let Some(task_record) = next.tasks.get_mut(&task) {
            task_record.status = TaskStatus::AwaitingVerification;
        }
    }
    release_settled_claims(&mut next);
    Ok(finish(
        next.clone(),
        vec![Event::StaleCandidateRecorded {
            run_id: next.id,
            attempt_id: attempt,
            task,
            bound_plan: attempt_record.plan_hash.clone(),
            candidate: report.subject_hash.clone(),
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Queue one quality-repair attempt linked to its predecessor (P3 Task 2).
///
/// The same scheduling gate as [`queue_attempt`]: a running run, no holds,
/// a non-empty input, the active plan, satisfied dependencies, no covering
/// attempt, exclusive resources and a free concurrency slot. Additionally
/// the task must await verification and the predecessor must match the
/// repair base the failed verdict recorded; the base is consumed and the
/// link is stored, so a repair always chains from its verdict.
#[allow(clippy::too_many_arguments)]
fn queue_repair_attempt(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    task: crate::TaskId,
    predecessor: crate::AttemptId,
    input: &str,
    resources: &[String],
    max_parallel: usize,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user_or_system(actor)?;
    require_created(state)?;
    if state.control != RunControl::Running {
        return Err(DomainError::QueueConflict(format!(
            "the queue gate is closed while the run is {:?}",
            state.control
        )));
    }
    if !state.holds.is_empty() {
        return Err(DomainError::QueueConflict(
            "the queue gate is closed while the run is held".to_string(),
        ));
    }
    if input.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "a queued attempt needs a non-empty input".to_string(),
        ));
    }
    let task_state = state
        .tasks
        .get(&task)
        .ok_or(DomainError::UnknownTask(task))?;
    let Some(active) = state.active_plan.as_ref() else {
        return Err(DomainError::QueueConflict(
            "the run has no active plan".to_string(),
        ));
    };
    if task_state.plan_hash != *active {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is bound to a superseded plan"
        )));
    }
    if state.revision_holds.contains(&task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is held by a pending revision proposal; it repairs after the user decides"
        )));
    }
    if task_state.status != TaskStatus::AwaitingVerification {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is not awaiting verification (it is {:?})",
            task_state.status
        )));
    }
    match state.repair_base.get(&task) {
        Some(base) if *base == predecessor => {}
        _ => {
            return Err(DomainError::QueueConflict(format!(
                "task {task} has no repair base for predecessor {predecessor}"
            )));
        }
    }
    budget_gate(state, WorkRole::Repair, now)?;
    let predecessor_task = state
        .attempts
        .get(&predecessor)
        .map(|record| record.task_id)
        .ok_or(DomainError::InvalidCommand(format!(
            "predecessor attempt {predecessor} is unknown to this run"
        )))?;
    if predecessor_task != task {
        return Err(DomainError::InvalidCommand(format!(
            "predecessor attempt {predecessor} does not belong to task {task}"
        )));
    }
    if state.attempts.contains_key(&attempt) {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} is already queued"
        )));
    }
    let blocked = blocking_dependencies(task_state, state);
    if !blocked.is_empty() {
        return Err(DomainError::QueueConflict(format!(
            "task {task} still waits on {} dependencies",
            blocked.len()
        )));
    }
    if let Some(covering) = covering_attempt(state, task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is already covered by attempt {covering}"
        )));
    }
    let plan_hash = task_state.plan_hash.clone();
    let profile_id = task_state.profile_id;

    let mut next = state.clone();
    release_settled_claims(&mut next);
    let mut seen = BTreeSet::new();
    for key in resources {
        let key = key.trim();
        if key.is_empty() {
            return Err(DomainError::InvalidCommand(
                "a resource claim needs a non-empty key".to_string(),
            ));
        }
        if !seen.insert(key) {
            return Err(DomainError::InvalidCommand(format!(
                "resource {key} is listed twice for task {task}"
            )));
        }
        if let Some(owner) = next.resource_claims.get(key) {
            return Err(DomainError::QueueConflict(format!(
                "resource {key} is held by attempt {owner}"
            )));
        }
    }
    if live_attempt_count(&next) >= max_parallel {
        return Err(DomainError::QueueConflict(format!(
            "the concurrency bound ({max_parallel}) is reached"
        )));
    }

    let task_record = next.tasks.get_mut(&task).expect("task checked above");
    task_record.status = TaskStatus::Running;
    next.attempts.insert(
        attempt,
        Attempt {
            id: attempt,
            task_id: task,
            plan_hash,
            status: AttemptStatus::Queued,
            profile_id,
            created_at: now,
        },
    );
    next.attempt_inputs.insert(attempt, input.to_string());
    for key in resources {
        next.resource_claims.insert(key.trim().to_string(), attempt);
    }
    // Consume the base and store the chain link: this repair repairs its
    // predecessor, and no second repair can reuse the same base.
    next.repair_base.remove(&task);
    next.attempt_predecessor.insert(attempt, predecessor);
    Ok(finish(
        next.clone(),
        vec![Event::RepairAttemptQueued {
            run_id: next.id,
            attempt_id: attempt,
            task,
            predecessor,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Reopen a task parked as failed so a refused (or retry-exhausted)
/// send stays recoverable. Only a failed task with no live or unknown
/// attempt covering it may reopen; anything else is a conflict a later
/// tick cannot fix by reopening.
fn reopen_task(
    state: &RunState,
    actor: &Actor,
    task: crate::TaskId,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user_or_system(actor)?;
    require_created(state)?;
    let task_state = state
        .tasks
        .get(&task)
        .ok_or(DomainError::UnknownTask(task))?;
    if task_state.status != TaskStatus::Failed {
        return Err(DomainError::InvalidTransition(format!(
            "task {task} is not failed (it is {:?}); only failed tasks reopen",
            task_state.status,
        )));
    }
    if let Some(covering) = covering_attempt(state, task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is already covered by attempt {covering}"
        )));
    }
    let mut next = state.clone();
    if let Some(record) = next.tasks.get_mut(&task) {
        record.status = TaskStatus::Ready;
    }
    Ok(finish(
        next.clone(),
        vec![Event::TaskReopened {
            run_id: next.id,
            task,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Defer one safe retry of a definitely-unsent attempt. The retry budget
/// is bounded by the command's carried `max_retries` (the configured
/// policy bound, default 3): an exhausted attempt parks as failed
/// (recoverable via `ReopenTask`, same as a refused send) instead of
/// retrying forever.
fn defer_retry(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    not_before: Timestamp,
    max_retries: u32,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user_or_system(actor)?;
    require_created(state)?;
    if not_before < now {
        return Err(DomainError::InvalidCommand(
            "a deferred retry must wait until now or later".to_string(),
        ));
    }
    let attempt_state = state
        .attempts
        .get(&attempt)
        .map(|record| record.status)
        .ok_or(DomainError::QueueConflict(format!(
            "attempt {attempt} is unknown to this run"
        )))?;
    if attempt_state != AttemptStatus::Dispatching {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} is not waiting on a dispatch (it is {attempt_state:?})"
        )));
    }
    let used = retry_used(state, attempt);
    if used >= max_retries {
        // Retry budget exhausted: park recoverably, like a refused send.
        let mut next = state.clone();
        let task_id = next.attempts.get(&attempt).expect("checked above").task_id;
        if let Some(record) = next.attempts.get_mut(&attempt) {
            record.status = AttemptStatus::Failed;
        }
        if let Some(task) = next.tasks.get_mut(&task_id) {
            task.status = TaskStatus::Failed;
        }
        release_settled_claims(&mut next);
        return Ok(finish(
            next.clone(),
            vec![Event::AttemptFailed {
                run_id: next.id,
                attempt_id: attempt,
                by: actor.id,
                at: now,
            }],
            Vec::new(),
        ));
    }
    let mut next = state.clone();
    if let Some(record) = next.attempts.get_mut(&attempt) {
        record.status = AttemptStatus::Queued;
    }
    next.retry_used.insert(attempt, used + 1);
    next.retry_not_before.insert(attempt, not_before);
    Ok(finish(
        next.clone(),
        vec![Event::AttemptRetryDeferred {
            run_id: next.id,
            attempt_id: attempt,
            not_before,
            retries_used: used + 1,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// The shared-budget gate every queue path enforces under the commit
/// CAS: unknown usage (with cost limits) or an exceeded limit defers
/// the attempt, including leader and verifier attempts.
fn budget_gate(state: &RunState, role: WorkRole, now: Timestamp) -> Result<(), DomainError> {
    match admission(state, &WorkRequest { role }, now) {
        Admission::Allowed => Ok(()),
        Admission::Held(HoldReason::BudgetExceeded) => Err(DomainError::QueueConflict(
            "the shared budget is exhausted; running attempts finish, nothing new queues"
                .to_string(),
        )),
        Admission::Held(HoldReason::UsageUnknown) => Err(DomainError::QueueConflict(
            "usage is unknown and the run carries cost limits; reconcile or resolve the gap first"
                .to_string(),
        )),
        Admission::Held(other) => Err(DomainError::QueueConflict(format!(
            "the run is held ({other:?}); reconcile the hold first"
        ))),
    }
}

/// Queue one attempt: the full scheduler gate as a pure decision. Every
/// refusal that a later tick could retry maps to [`DomainError::QueueConflict`];
/// only loud misconfiguration (empty input, empty or duplicated resource
/// keys, unknown task) surfaces as a different error.
#[allow(clippy::too_many_arguments)]
fn queue_attempt(
    state: &RunState,
    actor: &Actor,
    attempt: crate::AttemptId,
    task: crate::TaskId,
    input: &str,
    resources: &[String],
    max_parallel: usize,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_user_or_system(actor)?;
    require_created(state)?;
    if state.control != RunControl::Running {
        return Err(DomainError::QueueConflict(format!(
            "the queue gate is closed while the run is {:?}",
            state.control
        )));
    }
    if !state.holds.is_empty() {
        return Err(DomainError::QueueConflict(
            "the queue gate is closed while the run is held".to_string(),
        ));
    }
    if input.trim().is_empty() {
        return Err(DomainError::InvalidCommand(
            "a queued attempt needs a non-empty input".to_string(),
        ));
    }
    let task_state = state
        .tasks
        .get(&task)
        .ok_or(DomainError::UnknownTask(task))?;
    let Some(active) = state.active_plan.as_ref() else {
        return Err(DomainError::QueueConflict(
            "the run has no active plan".to_string(),
        ));
    };
    if task_state.plan_hash != *active {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is bound to a superseded plan"
        )));
    }
    if state.revision_holds.contains(&task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is held by a pending revision proposal; it queues again after the user decides"
        )));
    }
    if !matches!(task_state.status, TaskStatus::Pending | TaskStatus::Ready) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is not ready to queue (it is {:?})",
            task_state.status
        )));
    }
    budget_gate(state, WorkRole::Worker, now)?;
    if state.attempts.contains_key(&attempt) {
        return Err(DomainError::QueueConflict(format!(
            "attempt {attempt} is already queued"
        )));
    }
    let blocked = blocking_dependencies(task_state, state);
    if !blocked.is_empty() {
        return Err(DomainError::QueueConflict(format!(
            "task {task} still waits on {} dependencies",
            blocked.len()
        )));
    }
    if let Some(covering) = covering_attempt(state, task) {
        return Err(DomainError::QueueConflict(format!(
            "task {task} is already covered by attempt {covering}"
        )));
    }
    let plan_hash = task_state.plan_hash.clone();
    let profile_id = task_state.profile_id;

    // Sweep claims of confirmed-terminal attempts first so a stale entry
    // can never block a fresh queue; unknown owners keep their claims.
    let mut next = state.clone();
    release_settled_claims(&mut next);
    let mut seen = BTreeSet::new();
    for key in resources {
        let key = key.trim();
        if key.is_empty() {
            return Err(DomainError::InvalidCommand(
                "a resource claim needs a non-empty key".to_string(),
            ));
        }
        if !seen.insert(key) {
            return Err(DomainError::InvalidCommand(format!(
                "resource {key} is listed twice for task {task}"
            )));
        }
        if let Some(owner) = next.resource_claims.get(key) {
            return Err(DomainError::QueueConflict(format!(
                "resource {key} is held by attempt {owner}"
            )));
        }
    }
    if live_attempt_count(&next) >= max_parallel {
        return Err(DomainError::QueueConflict(format!(
            "the concurrency bound ({max_parallel}) is reached"
        )));
    }

    let task_record = next.tasks.get_mut(&task).expect("task checked above");
    task_record.status = TaskStatus::Running;
    next.attempts.insert(
        attempt,
        Attempt {
            id: attempt,
            task_id: task,
            plan_hash,
            status: AttemptStatus::Queued,
            profile_id,
            created_at: now,
        },
    );
    // A second queue for the same task can only happen after the first
    // attempt resolves (the gate above rejects live coverage), and this
    // map is insert-only: existing inputs are never rewritten.
    next.attempt_inputs.insert(attempt, input.to_string());
    for key in resources {
        next.resource_claims.insert(key.trim().to_string(), attempt);
    }
    Ok(finish(
        next.clone(),
        vec![Event::AttemptQueued {
            run_id: next.id,
            attempt_id: attempt,
            task,
            by: actor.id,
            at: now,
        }],
        Vec::new(),
    ))
}

/// Bound on stored harness observations; oldest drops first.
const MAX_OBSERVATIONS: usize = 4096;

/// Shared reply path: only a live Pending entry answers, scoped to its key
/// (epoch included) and to the exact preview the user saw. The reply becomes
/// a durable outbox intent; dispatch sends it only while the run is Running.
#[allow(clippy::too_many_arguments)]
fn answer_inbox(
    state: &RunState,
    actor: &Actor,
    key: &InboxKey,
    preview_hash: &crate::ContentHash,
    expected_kind: InboxKind,
    outcome: InboxOutcome,
    payload: AnswerPayload,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    require_created(state)?;
    let canonical = key.canonical();
    let entry = match state.inbox.get(&canonical) {
        Some(entry) => entry,
        None => {
            // Same harness request under another epoch (for example a
            // restart that reused the request id): the reply is stale, not
            // unknown. Anything else names nothing at all — a plan hash is
            // never an inbox key.
            let rotated = state.inbox.values().any(|entry| {
                entry.provider == key.provider
                    && entry.thread_id == key.thread_id
                    && entry.turn_id == key.turn_id
                    && entry.item_id == key.item_id
                    && entry.request_id == key.request_id
            });
            if rotated {
                return Err(DomainError::StaleRequest);
            }
            return Err(DomainError::UnknownRequest(canonical.clone()));
        }
    };
    if entry.kind != expected_kind {
        return Err(DomainError::InvalidTransition(match expected_kind {
            InboxKind::Question => "entry is an action approval; answer questions with AnswerQuestion, approve or decline approvals"
                .to_string(),
            InboxKind::Approval => "entry is a question; answer it with AnswerQuestion, approvals use ApproveAction or DeclineAction"
                .to_string(),
        }));
    }
    if entry.status != InboxStatus::Pending
        || entry.epoch != key.epoch
        || entry.preview_hash != *preview_hash
    {
        // Covers answered, resolved and stale entries, epoch rotations and
        // preview mismatches: an old accept never applies, even to the same
        // text under a new key.
        return Err(DomainError::StaleRequest);
    }
    let is_acp_form = entry.kind == InboxKind::Question
        && entry.epoch.starts_with("acp-v1-")
        && entry.item_id.starts_with("form-");
    if matches!(payload, AnswerPayload::Decline | AnswerPayload::Cancel) && !is_acp_form {
        return Err(DomainError::InvalidCommand(
            "dismissal is available for ACP questions only".into(),
        ));
    }
    if is_acp_form && matches!(payload, AnswerPayload::Secret(_)) {
        return Err(DomainError::InvalidCommand(
            "ACP text forms accept non-sensitive responses only".into(),
        ));
    }
    match &payload {
        AnswerPayload::Plain(text) if text.trim().is_empty() => {
            return Err(DomainError::InvalidCommand(
                "an answer must not be empty".to_string(),
            ));
        }
        AnswerPayload::Secret(reference) if reference.as_str().trim().is_empty() => {
            return Err(DomainError::InvalidCommand(
                "a secret answer needs a volatile reference".to_string(),
            ));
        }
        _ => {}
    }
    let mut next = state.clone();
    let stored = next.inbox.get_mut(&canonical).expect("entry checked above");
    stored.status = InboxStatus::Answered;
    Ok(finish(
        next.clone(),
        vec![Event::InboxAnswered {
            run_id: next.id,
            key: canonical.clone(),
            outcome,
            by: actor.id,
            at: now,
        }],
        vec![Effect::RespondToRequest {
            key: key.clone(),
            payload,
            scope: crate::AnswerScope::Once,
            attempt_id: entry.attempt_id,
        }],
    ))
}

/// Envelope path: expected-revision is checked separately here, before the
/// command's own target (for example the plan hash) is checked in `decide`.
pub fn decide_envelope(
    state: &RunState,
    actor: &Actor,
    envelope: &CommandEnvelope,
    now: Timestamp,
) -> Result<Decision, DomainError> {
    if let Some(expected) = envelope.expected_revision {
        if expected != state.revision {
            return Err(DomainError::StaleRevision);
        }
    }
    decide(state, actor, &envelope.command, now)
}
