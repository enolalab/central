//! Domain tests for execution-validity commands, events, world fencing,
//! drift-driven restart caps, and `SettleAttemptCancellation`.

use std::collections::BTreeSet;

use central_domain::{
    criteria_hash_for, decide, plan_hash, Actor, ActorId, ActorKind, ApplyProbeSummary, AttemptId,
    AttemptStatus, ChangeSource, Command, ContentHash, DomainError, DriftPolicy, Effect, Event,
    ExecutionValidity, ExternalChange, IntegrationCheck, IntegrationSpec, PlanDocumentV1,
    PlanTaskV1, ReuseBindings, ReuseDecision, RunId, RunState, StaleReason, TaskId, TaskKind,
    TaskStatus, Timestamp, VerificationOutcome, VerificationReport, VerifySpec, WorldRevision,
    WorldSnapshot, MAX_AUTO_RESTARTS_LIMIT, MAX_RECENT_EXTERNAL_CHANGES,
};

fn actor_sys() -> Actor {
    Actor::system(ActorId::from_u128(99))
}

fn actor_user() -> Actor {
    Actor::user(ActorId::from_u128(1))
}

fn actor_worker() -> Actor {
    Actor {
        id: ActorId::from_u128(2),
        kind: ActorKind::Worker,
    }
}

fn actor_verifier() -> Actor {
    Actor {
        id: ActorId::from_u128(3),
        kind: ActorKind::Verifier,
    }
}

fn snap(rev: u64, head: &str) -> WorldSnapshot {
    WorldSnapshot {
        revision: WorldRevision(rev),
        source_kind: "git".to_string(),
        head_ref: head.to_string(),
        dirty_fingerprint: format!("fp{rev}"),
        dirty_digests: Default::default(),
        observed_at: Timestamp((rev * 100) as i64),
    }
}

fn ext_change(rev: u64, source: ChangeSource, paths: &[&str]) -> ExternalChange {
    ExternalChange {
        world_revision: WorldRevision(rev),
        source,
        from_fingerprint: "prev".to_string(),
        to_fingerprint: format!("fp{rev}"),
        touched_paths: paths.iter().map(|p| p.to_string()).collect::<BTreeSet<_>>(),
        at: Timestamp((rev * 100) as i64),
    }
}

fn verify_spec() -> VerifySpec {
    VerifySpec {
        method: "manual".to_string(),
        criteria: vec!["ok".to_string()],
    }
}

fn worker_plan_task(id: TaskId, scope: &[&str]) -> PlanTaskV1 {
    PlanTaskV1 {
        id,
        kind: TaskKind::Implementation,
        objective: "Do work".to_string(),
        inputs: vec![],
        scope: scope.iter().map(|s| s.to_string()).collect(),
        out_of_scope: vec![],
        depends_on: vec![],
        data_depends_on: vec![],
        outputs: vec!["out".to_string()],
        verify: Some(verify_spec()),
        evidence: vec![],
        profile_id: None,
        permissions: vec![],
        max_repair_rounds: 1,
        requires_approval: vec![],
        handover: String::new(),
        integration: None,
    }
}

fn integration_plan_task(id: TaskId, dep: TaskId) -> PlanTaskV1 {
    PlanTaskV1 {
        id,
        kind: TaskKind::Integration,
        objective: "Promote".to_string(),
        inputs: vec![],
        scope: vec![],
        out_of_scope: vec![],
        depends_on: vec![dep],
        data_depends_on: vec![dep],
        outputs: vec!["refs/heads/main".to_string()],
        verify: None,
        evidence: vec![],
        profile_id: None,
        permissions: vec![],
        max_repair_rounds: 0,
        requires_approval: vec![],
        handover: String::new(),
        integration: Some(IntegrationSpec {
            good_ref: "refs/heads/main".to_string(),
            base_ref: None,
            baseline: vec![IntegrationCheck {
                program: "true".to_string(),
                args: vec![],
            }],
            affected: vec![],
            acceptance: vec![],
        }),
    }
}

fn seed_running_worker(scope: &[&str]) -> (RunState, TaskId, AttemptId) {
    let mut state = RunState::new(RunId::from_u128(10));
    let task_id = TaskId::from_u128(1);
    let attempt_id = AttemptId::from_u128(1);
    let plan = PlanDocumentV1 {
        version: 1,
        goal: "Test".to_string(),
        tasks: vec![worker_plan_task(task_id, scope)],
    };
    let hash = plan_hash(&plan);
    state = decide(
        &state,
        &actor_user(),
        &Command::CreateRun {
            goal: "Test".into(),
            repository: "/repo".into(),
        },
        Timestamp(1),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_user(),
        &Command::ProposePlan { plan },
        Timestamp(2),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_user(),
        &Command::ApprovePlan { plan_hash: hash },
        Timestamp(3),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: attempt_id,
            task: task_id,
            input: "go".into(),
            resources: vec!["db:test".into()],
            max_parallel: 2,
        },
        Timestamp(5),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: attempt_id,
            base_world: Some(snap(0, "base")),
            declared_scope: scope.iter().map(|s| s.to_string()).collect(),
        },
        Timestamp(6),
    )
    .unwrap()
    .next;
    (state, task_id, attempt_id)
}

fn seed_worker_and_integration(scope: &[&str]) -> (RunState, TaskId, AttemptId, TaskId) {
    let mut state = RunState::new(RunId::from_u128(20));
    let worker_task = TaskId::from_u128(1);
    let integ_task = TaskId::from_u128(2);
    let worker_attempt = AttemptId::from_u128(1);
    let plan = PlanDocumentV1 {
        version: 1,
        goal: "Test with integration".to_string(),
        tasks: vec![
            worker_plan_task(worker_task, scope),
            integration_plan_task(integ_task, worker_task),
        ],
    };
    let hash = plan_hash(&plan);
    state = decide(
        &state,
        &actor_user(),
        &Command::CreateRun {
            goal: "Test".into(),
            repository: "/repo".into(),
        },
        Timestamp(1),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_user(),
        &Command::ProposePlan { plan },
        Timestamp(2),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_user(),
        &Command::ApprovePlan { plan_hash: hash },
        Timestamp(3),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: worker_attempt,
            task: worker_task,
            input: "go".into(),
            resources: vec![],
            max_parallel: 3,
        },
        Timestamp(5),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: worker_attempt,
            base_world: Some(snap(0, "base")),
            declared_scope: scope.iter().map(|s| s.to_string()).collect(),
        },
        Timestamp(6),
    )
    .unwrap()
    .next;
    (state, worker_task, worker_attempt, integ_task)
}

fn record_worker_result(
    state: &RunState,
    task_id: TaskId,
    attempt_id: AttemptId,
    candidate_commit: Option<&str>,
    at: Timestamp,
) -> central_domain::Decision {
    decide(
        state,
        &actor_worker(),
        &Command::RecordWorkerResult {
            attempt: attempt_id,
            input_hash: ContentHash::from_hex("in"),
            candidate_hash: ContentHash::from_hex("cand"),
            criteria_hash: criteria_hash_for(&state.tasks[&task_id].verify),
            candidate_commit: candidate_commit.map(|s| s.to_string()),
        },
        at,
    )
    .unwrap()
}

#[test]
fn record_external_change_marks_overlapping_worker_stale_and_skips_leader_and_integration() {
    let (mut state, worker_task, worker_attempt, integ_task) =
        seed_worker_and_integration(&["src/auth.rs"]);

    // Queue and dispatch a leader review attempt on the worker task.
    let leader_attempt = AttemptId::from_u128(50);
    state = decide(
        &state,
        &actor_user(),
        &Command::QueueLeaderReview {
            attempt: leader_attempt,
            task: worker_task,
            input: "review auth".into(),
        },
        Timestamp(7),
    )
    .unwrap()
    .next;
    state = decide(
        &state,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: leader_attempt,
            base_world: Some(snap(0, "base")),
            declared_scope: vec!["src/auth.rs".into()],
        },
        Timestamp(8),
    )
    .unwrap()
    .next;
    assert!(!state.attempt_validity.contains_key(&leader_attempt));

    // Non-system actor is rejected.
    let err = decide(
        &state,
        &actor_user(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(9),
    )
    .unwrap_err();
    assert_eq!(err, DomainError::Forbidden);

    // Record overlapping external change.
    let d1 = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap();
    assert_eq!(d1.next.world_revision, WorldRevision(1));
    assert!(matches!(
        d1.next.attempt_validity[&worker_attempt].validity,
        ExecutionValidity::Stale { .. }
    ));
    assert!(!d1.next.attempt_validity.contains_key(&leader_attempt));
    assert!(d1.events.iter().any(|e| matches!(
        e,
        Event::WorldStateObserved {
            world_revision: WorldRevision(1),
            touched_paths_count: 1,
            ..
        }
    )));
    assert!(d1.events.iter().any(|e| matches!(
        e,
        Event::AttemptValidityChanged {
            attempt_id,
            to: ExecutionValidity::Stale { .. },
            ..
        } if *attempt_id == worker_attempt
    )));

    // Finish and pass worker via drift reverification, then dispatch integration task.
    let d_res = record_worker_result(
        &d1.next,
        worker_task,
        worker_attempt,
        Some("abc123"),
        Timestamp(11),
    );
    let d_rev = decide(
        &d_res.next,
        &actor_sys(),
        &Command::RecordDriftReverification {
            attempt: worker_attempt,
            world_revision: WorldRevision(1),
            candidate_hash: ContentHash::from_hex("cand"),
            candidate_commit: Some("abc123".into()),
            check_evidence: vec![],
        },
        Timestamp(12),
    )
    .unwrap();
    let d_pass = decide(
        &d_rev.next,
        &actor_verifier(),
        &Command::SubmitVerification {
            task: worker_task,
            attempt: worker_attempt,
            report: VerificationReport {
                subject_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria_hash_for(&d_rev.next.tasks[&worker_task].verify),
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["ev-1".into()],
                failed_criteria: vec![],
                verifier_thread: "verifier-1".into(),
                environment: "world:1".into(),
                check_refs: vec!["check-1".into()],
                verifier_wrote_tracked_source: false,
                same_session_override: false,
                findings: "ok".into(),
            },
        },
        Timestamp(13),
    )
    .unwrap();
    let integ_attempt = AttemptId::from_u128(60);
    let s_iq = decide(
        &d_pass.next,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: integ_attempt,
            task: integ_task,
            input: "promote".into(),
            resources: vec![],
            max_parallel: 3,
        },
        Timestamp(14),
    )
    .unwrap()
    .next;
    let s_id = decide(
        &s_iq,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: integ_attempt,
            base_world: Some(snap(1, "h1")),
            declared_scope: vec!["src/auth.rs".into()],
        },
        Timestamp(15),
    )
    .unwrap()
    .next;
    assert!(!s_id.attempt_validity.contains_key(&integ_attempt));

    // Overflow recent_external_changes past MAX_RECENT_EXTERNAL_CHANGES and verify
    // UpdateAttemptFootprint fails closed on an UnknownFootprint attempt whose base_world fell off.
    let (mut s_unscoped, _, unscoped_attempt) = seed_running_worker(&[]);
    for i in 1..=(MAX_RECENT_EXTERNAL_CHANGES as u64 + 1) {
        s_unscoped = decide(
            &s_unscoped,
            &actor_sys(),
            &Command::RecordExternalChange {
                snapshot: snap(i, &format!("h{i}")),
                change: ext_change(i, ChangeSource::WorkingTreeDirty, &["README.md"]),
            },
            Timestamp((100 + i) as i64),
        )
        .unwrap()
        .next;
    }
    assert_eq!(
        s_unscoped.recent_external_changes.len(),
        MAX_RECENT_EXTERNAL_CHANGES
    );
    assert_eq!(s_unscoped.oldest_retained_world_revision, WorldRevision(2));
    let d_fp = decide(
        &s_unscoped,
        &actor_sys(),
        &Command::UpdateAttemptFootprint {
            attempt: unscoped_attempt,
            observed_paths: vec!["src/disjoint.rs".into()],
        },
        Timestamp(500),
    )
    .unwrap();
    assert!(matches!(
        d_fp.next.attempt_validity[&unscoped_attempt].validity,
        ExecutionValidity::Uncertain { .. }
    ));

    // When history is NOT truncated, disjoint observed_paths self-clears UnknownFootprint -> Valid.
    let (mut s_intact, _, intact_attempt) = seed_running_worker(&[]);
    s_intact = decide(
        &s_intact,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::WorkingTreeDirty, &["README.md"]),
        },
        Timestamp(20),
    )
    .unwrap()
    .next;
    assert!(matches!(
        s_intact.attempt_validity[&intact_attempt].validity,
        ExecutionValidity::Uncertain { .. }
    ));
    let d_clear = decide(
        &s_intact,
        &actor_sys(),
        &Command::UpdateAttemptFootprint {
            attempt: intact_attempt,
            observed_paths: vec!["./src/disjoint.rs".into()],
        },
        Timestamp(21),
    )
    .unwrap();
    assert_eq!(
        d_clear.next.attempt_validity[&intact_attempt].validity,
        ExecutionValidity::Valid
    );
    assert!(d_clear.events.iter().any(|e| matches!(
        e,
        Event::AttemptValidityChanged {
            attempt_id,
            to: ExecutionValidity::Valid,
            ..
        } if *attempt_id == intact_attempt
    )));
}

#[test]
fn auto_cancel_goes_reconciling_then_cancelled_then_ready_and_caps_at_blocked() {
    let (mut state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);

    // Validate SetDriftPolicy rejects bad inputs and non-user actors.
    assert_eq!(
        decide(
            &state,
            &actor_sys(),
            &Command::SetDriftPolicy {
                policy: DriftPolicy::default()
            },
            Timestamp(7)
        )
        .unwrap_err(),
        DomainError::Forbidden
    );
    assert!(matches!(
        decide(
            &state,
            &actor_user(),
            &Command::SetDriftPolicy {
                policy: DriftPolicy {
                    global_config_patterns: vec!["   ".into()],
                    ..Default::default()
                }
            },
            Timestamp(7)
        )
        .unwrap_err(),
        DomainError::InvalidCommand(_)
    ));
    assert!(matches!(
        decide(
            &state,
            &actor_user(),
            &Command::SetDriftPolicy {
                policy: DriftPolicy {
                    max_auto_restarts_per_task: MAX_AUTO_RESTARTS_LIMIT + 1,
                    ..Default::default()
                }
            },
            Timestamp(7)
        )
        .unwrap_err(),
        DomainError::InvalidCommand(_)
    ));

    let d_pol = decide(
        &state,
        &actor_user(),
        &Command::SetDriftPolicy {
            policy: DriftPolicy {
                auto_cancel_on_stale: true,
                max_auto_restarts_per_task: 1,
                ..Default::default()
            },
        },
        Timestamp(7),
    )
    .unwrap();
    assert!(d_pol.events.iter().any(|e| matches!(
        e,
        Event::DriftPolicySet {
            auto_cancel_on_stale: true,
            max_auto_restarts_per_task: 1,
            ..
        }
    )));
    state = d_pol.next;

    // Pause the run: TaskReopenedForDrift must still reopen to Ready!
    state = decide(&state, &actor_user(), &Command::Pause, Timestamp(8))
        .unwrap()
        .next;

    // 1st stale -> Reconciling (keeps resource claims) -> Cancelled -> Ready (used = 1/1).
    let d1 = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap();
    assert_eq!(
        d1.next.attempts[&attempt_id].status,
        AttemptStatus::Reconciling
    );
    assert!(d1.next.attempt_validity[&attempt_id].auto_cancel_requested);
    assert!(d1.next.resource_claims.contains_key("db:test"));
    assert_eq!(d1.effects, vec![Effect::CancelAttempt { attempt_id }]);

    let d2 = decide(
        &d1.next,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: true,
        },
        Timestamp(11),
    )
    .unwrap();
    assert_eq!(
        d2.next.attempts[&attempt_id].status,
        AttemptStatus::Cancelled
    );
    assert!(!d2.next.resource_claims.contains_key("db:test"));
    assert_eq!(d2.next.tasks[&task_id].status, TaskStatus::Ready);
    assert_eq!(d2.next.auto_restarts_used.get(&task_id).copied(), Some(1));
    assert!(d2.events.iter().any(|e| matches!(
        e,
        Event::TaskReopenedForDrift {
            cancelled_attempt,
            ..
        } if *cancelled_attempt == attempt_id
    )));

    // Resume and run 2nd attempt -> hits cap (1/1) -> Blocked + drift_blocked_tasks.
    let s2 = decide(&d2.next, &actor_user(), &Command::Resume, Timestamp(12))
        .unwrap()
        .next;
    let a2 = AttemptId::from_u128(2);
    let s3 = decide(
        &s2,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: a2,
            task: task_id,
            input: "go2".into(),
            resources: vec!["db:test".into()],
            max_parallel: 2,
        },
        Timestamp(13),
    )
    .unwrap()
    .next;
    let s4 = decide(
        &s3,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: a2,
            base_world: Some(snap(1, "h1")),
            declared_scope: vec!["src/auth.rs".into()],
        },
        Timestamp(14),
    )
    .unwrap()
    .next;
    let d5 = decide(
        &s4,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(2, "h2"),
            change: ext_change(2, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(15),
    )
    .unwrap();
    let d6 = decide(
        &d5.next,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: a2,
            cancelled: true,
        },
        Timestamp(16),
    )
    .unwrap();
    assert_eq!(d6.next.tasks[&task_id].status, TaskStatus::Blocked);
    assert!(d6.next.drift_blocked_tasks.contains(&task_id));
    assert!(d6.events.iter().any(|e| matches!(
        e,
        Event::TaskDriftAutoRestartCapped {
            cancelled_attempt,
            ..
        } if *cancelled_attempt == a2
    )));

    // Failed cancel (cancelled: false) moves Reconciling -> UnknownOutcome and keeps claims.
    let (mut state_u, _, attempt_u) = seed_running_worker(&["src/auth.rs"]);
    state_u = decide(
        &state_u,
        &actor_user(),
        &Command::SetDriftPolicy {
            policy: DriftPolicy {
                auto_cancel_on_stale: true,
                max_auto_restarts_per_task: 2,
                ..Default::default()
            },
        },
        Timestamp(7),
    )
    .unwrap()
    .next;
    let du1 = decide(
        &state_u,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap();
    let du2 = decide(
        &du1.next,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_u,
            cancelled: false,
        },
        Timestamp(11),
    )
    .unwrap();
    assert_eq!(
        du2.next.attempts[&attempt_u].status,
        AttemptStatus::UnknownOutcome
    );
    assert!(du2.next.resource_claims.contains_key("db:test"));
}

#[test]
fn settle_cancellation_never_rolls_back_cancelled_when_gates_close() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;

    // Request manual restart on live attempt -> Reconciling + PendingStaleRestart + CancelAttempt.
    let new_attempt = AttemptId::from_u128(2);
    let d_req = decide(
        &stale,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: attempt_id,
            new_attempt,
            handover_input: "handover".into(),
            resources: vec!["db:test".into()],
            max_parallel: 2,
        },
        Timestamp(11),
    )
    .unwrap();
    assert_eq!(
        d_req.next.attempts[&attempt_id].status,
        AttemptStatus::Reconciling
    );
    assert!(d_req.next.pending_stale_restarts.contains_key(&attempt_id));
    assert_eq!(d_req.effects, vec![Effect::CancelAttempt { attempt_id }]);

    // Pause run before cancellation settles: gate is now closed!
    let paused = decide(&d_req.next, &actor_user(), &Command::Pause, Timestamp(12))
        .unwrap()
        .next;
    let settled = decide(
        &paused,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: true,
        },
        Timestamp(13),
    )
    .unwrap();
    assert_eq!(
        settled.next.attempts[&attempt_id].status,
        AttemptStatus::Cancelled
    );
    assert!(!settled.next.resource_claims.contains_key("db:test"));
    assert!(!settled
        .next
        .pending_stale_restarts
        .contains_key(&attempt_id));
    assert!(!settled.next.attempts.contains_key(&new_attempt));
    assert_eq!(settled.next.tasks[&task_id].status, TaskStatus::Ready);

    // Cancel race: if attempt already reached Completed before SettleAttemptCancellation arrives,
    // never regress Completed -> Cancelled!
    let completed =
        record_worker_result(&stale, task_id, attempt_id, Some("abc"), Timestamp(14)).next;
    assert_eq!(
        completed.attempts[&attempt_id].status,
        AttemptStatus::Completed
    );
    let race = decide(
        &completed,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: true,
        },
        Timestamp(15),
    )
    .unwrap();
    assert_eq!(
        race.next.attempts[&attempt_id].status,
        AttemptStatus::Completed
    );
    assert_eq!(
        race.next.tasks[&task_id].status,
        TaskStatus::AwaitingVerification
    );
}

#[test]
fn restart_stale_attempt_rejects_reconciling_failed_unknown_and_unblocks_capped_task() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);

    // Reject Valid attempt.
    assert!(matches!(
        decide(
            &state,
            &actor_user(),
            &Command::RestartStaleAttempt {
                attempt: attempt_id,
                new_attempt: AttemptId::from_u128(9),
                handover_input: "fresh".into(),
                resources: vec![],
                max_parallel: 2,
            },
            Timestamp(7)
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));

    // Reject oversized handover (> 100 * 1024 bytes).
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    assert!(matches!(
        decide(
            &stale,
            &actor_user(),
            &Command::RestartStaleAttempt {
                attempt: attempt_id,
                new_attempt: AttemptId::from_u128(9),
                handover_input: "x".repeat(100 * 1024 + 1),
                resources: vec![],
                max_parallel: 2,
            },
            Timestamp(11)
        )
        .unwrap_err(),
        DomainError::InvalidCommand(_)
    ));

    // Reject UnknownOutcome.
    let unknown = decide(
        &stale,
        &actor_sys(),
        &Command::AttemptUnknown {
            attempt: attempt_id,
        },
        Timestamp(11),
    )
    .unwrap()
    .next;
    assert!(matches!(
        decide(
            &unknown,
            &actor_user(),
            &Command::RestartStaleAttempt {
                attempt: attempt_id,
                new_attempt: AttemptId::from_u128(9),
                handover_input: "fresh".into(),
                resources: vec![],
                max_parallel: 2,
            },
            Timestamp(12)
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));

    // Reject Failed.
    let failed = decide(
        &stale,
        &actor_sys(),
        &Command::AttemptFailed {
            attempt: attempt_id,
        },
        Timestamp(11),
    )
    .unwrap()
    .next;
    assert!(matches!(
        decide(
            &failed,
            &actor_user(),
            &Command::RestartStaleAttempt {
                attempt: attempt_id,
                new_attempt: AttemptId::from_u128(9),
                handover_input: "fresh".into(),
                resources: vec![],
                max_parallel: 2,
            },
            Timestamp(12)
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));

    // Reject Reconciling.
    let rec = decide(
        &stale,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: attempt_id,
            new_attempt: AttemptId::from_u128(9),
            handover_input: "fresh".into(),
            resources: vec![],
            max_parallel: 2,
        },
        Timestamp(11),
    )
    .unwrap()
    .next;
    assert!(decide(
        &rec,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: attempt_id,
            new_attempt: AttemptId::from_u128(10),
            handover_input: "fresh".into(),
            resources: vec![],
            max_parallel: 2,
        },
        Timestamp(12)
    )
    .is_err());

    // Cap a task with auto_cancel_on_stale = true, max_auto_restarts_per_task = 0 -> Blocked immediately.
    let (mut capped_state, c_task, c_attempt) = seed_running_worker(&["src/auth.rs"]);
    capped_state = decide(
        &capped_state,
        &actor_user(),
        &Command::SetDriftPolicy {
            policy: DriftPolicy {
                auto_cancel_on_stale: true,
                max_auto_restarts_per_task: 0,
                ..Default::default()
            },
        },
        Timestamp(7),
    )
    .unwrap()
    .next;
    capped_state = decide(
        &capped_state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "h1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    capped_state = decide(
        &capped_state,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: c_attempt,
            cancelled: true,
        },
        Timestamp(11),
    )
    .unwrap()
    .next;
    assert_eq!(capped_state.tasks[&c_task].status, TaskStatus::Blocked);
    assert!(capped_state.drift_blocked_tasks.contains(&c_task));

    // Manual restart unblocks, resets auto_restarts_used to 0, clears drift_blocked_tasks, queues a2.
    let a2 = AttemptId::from_u128(2);
    let d_unblock = decide(
        &capped_state,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: c_attempt,
            new_attempt: a2,
            handover_input: "fresh".into(),
            resources: vec!["db:test".into()],
            max_parallel: 2,
        },
        Timestamp(12),
    )
    .unwrap();
    assert_eq!(d_unblock.next.tasks[&c_task].status, TaskStatus::Running);
    assert_eq!(
        d_unblock.next.auto_restarts_used.get(&c_task).copied(),
        Some(0)
    );
    assert!(!d_unblock.next.drift_blocked_tasks.contains(&c_task));
    assert_eq!(d_unblock.next.attempts[&a2].status, AttemptStatus::Queued);
    assert_eq!(d_unblock.next.attempt_predecessor[&a2], c_attempt);
    assert!(d_unblock.events.iter().any(|e| matches!(
        e,
        Event::StaleAttemptRestarted {
            old_attempt,
            new_attempt,
            ..
        } if *old_attempt == c_attempt && *new_attempt == a2
    )));

    // Restarting a fenced Completed attempt discards its stale_candidates entry and queues new attempt.
    let fenced = record_worker_result(&stale, task_id, attempt_id, Some("abc"), Timestamp(11)).next;
    assert!(fenced.stale_candidates.contains_key(&attempt_id));
    let a_new = AttemptId::from_u128(4);
    let d_comp = decide(
        &fenced,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: attempt_id,
            new_attempt: a_new,
            handover_input: "fresh".into(),
            resources: vec![],
            max_parallel: 2,
        },
        Timestamp(12),
    )
    .unwrap();
    assert_eq!(
        d_comp.next.stale_candidates[&attempt_id].reuse,
        ReuseDecision::Discard
    );
    assert_eq!(d_comp.next.tasks[&task_id].status, TaskStatus::Running);
    assert_eq!(d_comp.next.attempts[&a_new].status, AttemptStatus::Queued);
}

#[test]
fn record_worker_result_fences_stale_into_stale_candidate_while_keeping_awaiting_verification() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;

    let d_res = record_worker_result(&stale, task_id, attempt_id, Some("deadbeef"), Timestamp(11));
    assert_eq!(
        d_res.next.tasks[&task_id].status,
        TaskStatus::AwaitingVerification
    );
    assert_eq!(
        d_res.next.attempts[&attempt_id].status,
        AttemptStatus::Completed
    );
    let cand = &d_res.next.stale_candidates[&attempt_id];
    assert!(matches!(
        cand.reason,
        StaleReason::ExternalDrift {
            base_world: WorldRevision(0),
            detected_at_world: WorldRevision(1),
            ..
        }
    ));
    assert_eq!(cand.candidate_commit.as_deref(), Some("deadbeef"));
    assert_eq!(cand.reuse, ReuseDecision::NeedsAssessment);
    assert!(d_res
        .events
        .iter()
        .any(|e| matches!(e, Event::WorkerResultRecorded { .. })));
    assert!(d_res
        .events
        .iter()
        .any(|e| matches!(e, Event::StaleCandidateRecorded { .. })));
}

#[test]
fn submit_verification_pass_rejects_drifted_attempt_with_stale_target() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    let fenced =
        record_worker_result(&stale, task_id, attempt_id, Some("deadbeef"), Timestamp(11)).next;
    let criteria = criteria_hash_for(&fenced.tasks[&task_id].verify);

    let err = decide(
        &fenced,
        &actor_verifier(),
        &Command::SubmitVerification {
            task: task_id,
            attempt: attempt_id,
            report: VerificationReport {
                subject_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria.clone(),
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["ev-1".into()],
                failed_criteria: vec![],
                verifier_thread: "verifier-1".into(),
                environment: "world:1".into(),
                check_refs: vec!["check-1".into()],
                verifier_wrote_tracked_source: false,
                same_session_override: false,
                findings: "ok".into(),
            },
        },
        Timestamp(12),
    )
    .unwrap_err();
    assert!(matches!(err, DomainError::StaleTarget(_)));

    // Fail verdict is still allowed so verifiers can reject bad drifted output.
    let fail = decide(
        &fenced,
        &actor_verifier(),
        &Command::SubmitVerification {
            task: task_id,
            attempt: attempt_id,
            report: VerificationReport {
                subject_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria,
                outcome: VerificationOutcome::Fail,
                evidence_ids: vec!["ev-1".into()],
                failed_criteria: vec!["ok".into()],
                verifier_thread: "verifier-1".into(),
                environment: "world:1".into(),
                check_refs: vec!["check-1".into()],
                verifier_wrote_tracked_source: false,
                same_session_override: false,
                findings: "stale output failed".into(),
            },
        },
        Timestamp(13),
    )
    .unwrap();
    assert_eq!(
        fail.next.tasks[&task_id].status,
        TaskStatus::AwaitingVerification
    );
}

#[test]
fn assess_reuse_refuses_reuse_unchanged_evidence_for_external_drift() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    let fenced =
        record_worker_result(&stale, task_id, attempt_id, Some("deadbeef"), Timestamp(11)).next;
    let err = decide(
        &fenced,
        &actor_user(),
        &Command::AssessReuse {
            attempt: attempt_id,
            decision: ReuseDecision::ReuseUnchangedEvidence,
            current: ReuseBindings {
                input_hash: ContentHash::from_hex("in"),
                candidate_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria_hash_for(&fenced.tasks[&task_id].verify),
                environment: "world:0".into(),
            },
        },
        Timestamp(12),
    )
    .unwrap_err();
    assert!(matches!(err, DomainError::InvalidTransition(_)));
}

#[test]
fn record_drift_reverification_requires_current_world_revision_and_restores_valid() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    let fenced =
        record_worker_result(&stale, task_id, attempt_id, Some("deadbeef"), Timestamp(11)).next;

    // RecordApplyProbe attaches probe summary and emits ApplyProbeRecorded.
    let d_probe = decide(
        &fenced,
        &actor_sys(),
        &Command::RecordApplyProbe {
            attempt: attempt_id,
            probe: ApplyProbeSummary::Clean {
                merged_tree: "tree123".into(),
            },
            world_revision: WorldRevision(1),
        },
        Timestamp(12),
    )
    .unwrap();
    assert_eq!(
        d_probe.next.stale_candidates[&attempt_id].last_probe,
        Some(ApplyProbeSummary::Clean {
            merged_tree: "tree123".into()
        })
    );
    assert_eq!(
        d_probe.next.stale_candidates[&attempt_id].last_probe_world,
        Some(WorldRevision(1))
    );
    assert!(d_probe
        .events
        .iter()
        .any(|e| matches!(e, Event::ApplyProbeRecorded { .. })));

    // Stale world_revision is rejected with StaleTarget.
    let err = decide(
        &d_probe.next,
        &actor_sys(),
        &Command::RecordDriftReverification {
            attempt: attempt_id,
            world_revision: WorldRevision(0),
            candidate_hash: ContentHash::from_hex("cand2"),
            candidate_commit: Some("newcommit".into()),
            check_evidence: vec!["test:ok".into()],
        },
        Timestamp(13),
    )
    .unwrap_err();
    assert!(matches!(err, DomainError::StaleTarget(_)));

    // Current world_revision restores Valid anchored to current world_state and emits DriftReverified.
    let d_rev = decide(
        &d_probe.next,
        &actor_sys(),
        &Command::RecordDriftReverification {
            attempt: attempt_id,
            world_revision: WorldRevision(1),
            candidate_hash: ContentHash::from_hex("cand2"),
            candidate_commit: Some("newcommit".into()),
            check_evidence: vec!["test:ok".into()],
        },
        Timestamp(14),
    )
    .unwrap();
    assert_eq!(
        d_rev.next.attempt_validity[&attempt_id].validity,
        ExecutionValidity::Valid
    );
    assert_eq!(
        d_rev.next.attempt_validity[&attempt_id].base_world.revision,
        WorldRevision(1)
    );
    assert_eq!(
        d_rev.next.stale_candidates[&attempt_id].reuse,
        ReuseDecision::VerifyAgain
    );
    assert_eq!(
        d_rev.next.stale_candidates[&attempt_id]
            .candidate_commit
            .as_deref(),
        Some("newcommit")
    );
    assert_eq!(
        d_rev.next.tasks[&task_id].status,
        TaskStatus::AwaitingVerification
    );
    let expected_criteria = criteria_hash_for(&d_rev.next.tasks[&task_id].verify);
    assert!(d_rev.events.iter().any(|e| matches!(
        e,
        Event::DriftReverified {
            world_revision: WorldRevision(1),
            input_hash,
            candidate_hash,
            criteria_hash,
            check_evidence,
            ..
        } if input_hash == &ContentHash::from_hex("in")
            && candidate_hash == &ContentHash::from_hex("cand2")
            && criteria_hash == &expected_criteria
            && check_evidence == &vec!["test:ok".to_string()]
    )));

    // Replay-compat: old DriftReverified JSON without input_hash/criteria_hash decodes with empty ContentHash.
    let decoded: Event = serde_json::from_value(serde_json::json!({
        "DriftReverified": {
            "run_id": RunId::from_u128(10),
            "task_id": task_id,
            "attempt_id": attempt_id,
            "world_revision": 1,
            "candidate_hash": "cand2",
            "check_evidence": ["test:ok"],
            "at": 14
        }
    }))
    .unwrap();
    assert!(matches!(
        decoded,
        Event::DriftReverified {
            input_hash,
            criteria_hash,
            ..
        } if input_hash == ContentHash::from_hex("") && criteria_hash == ContentHash::from_hex("")
    ));
}

#[test]
fn record_integration_rejects_stale_candidate_attempts() {
    let (state, worker_task, worker_attempt, integ_task) =
        seed_worker_and_integration(&["src/auth.rs"]);

    // Worker completes while valid, passes verification, then integration queues and dispatches.
    let s1 = record_worker_result(
        &state,
        worker_task,
        worker_attempt,
        Some("abc"),
        Timestamp(10),
    )
    .next;
    let s2 = decide(
        &s1,
        &actor_verifier(),
        &Command::SubmitVerification {
            task: worker_task,
            attempt: worker_attempt,
            report: VerificationReport {
                subject_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria_hash_for(&s1.tasks[&worker_task].verify),
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["ev-1".into()],
                failed_criteria: vec![],
                verifier_thread: "verifier-1".into(),
                environment: "world:0".into(),
                check_refs: vec!["check-1".into()],
                verifier_wrote_tracked_source: false,
                same_session_override: false,
                findings: "ok".into(),
            },
        },
        Timestamp(11),
    )
    .unwrap()
    .next;
    let integ_attempt = AttemptId::from_u128(60);
    let s3 = decide(
        &s2,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: integ_attempt,
            task: integ_task,
            input: "promote".into(),
            resources: vec![],
            max_parallel: 3,
        },
        Timestamp(12),
    )
    .unwrap()
    .next;
    let s4 = decide(
        &s3,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: integ_attempt,
            base_world: None,
            declared_scope: vec![],
        },
        Timestamp(13),
    )
    .unwrap()
    .next;

    // Directly mark worker attempt stale in validity map to simulate drift before promotion.
    let mut s_drifted = s4;
    s_drifted
        .attempt_validity
        .get_mut(&worker_attempt)
        .unwrap()
        .validity = ExecutionValidity::Stale {
        reason: central_domain::DriftReason::DirectPathOverlap,
        source: ChangeSource::RepositoryHead,
        drifted_paths: vec!["src/auth.rs".into()],
        detected_at_world: WorldRevision(1),
    };

    // Explicit candidate_attempts is rejected with StaleTarget.
    let err_explicit = decide(
        &s_drifted,
        &actor_sys(),
        &Command::RecordIntegration {
            task: integ_task,
            attempt: integ_attempt,
            candidate_commit: "abc".into(),
            previous_head: "base".into(),
            new_head: "new".into(),
            check_evidence: vec!["true:0".into()],
            candidate_attempts: vec![worker_attempt],
        },
        Timestamp(14),
    )
    .unwrap_err();
    assert!(matches!(err_explicit, DomainError::StaleTarget(_)));

    // Empty candidate_attempts MUST NOT bypass fencing: dependency completed attempts are checked too!
    let err_empty = decide(
        &s_drifted,
        &actor_sys(),
        &Command::RecordIntegration {
            task: integ_task,
            attempt: integ_attempt,
            candidate_commit: "abc".into(),
            previous_head: "base".into(),
            new_head: "new".into(),
            check_evidence: vec!["true:0".into()],
            candidate_attempts: vec![],
        },
        Timestamp(15),
    )
    .unwrap_err();
    assert!(matches!(err_empty, DomainError::StaleTarget(_)));
}

#[test]
fn record_apply_probe_and_reverification_reject_discarded_and_require_completed_awaiting() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    let fenced =
        record_worker_result(&stale, task_id, attempt_id, Some("deadbeef"), Timestamp(11)).next;

    // Non-Completed attempt is rejected by RecordDriftReverification.
    let mut not_completed = fenced.clone();
    not_completed.attempts.get_mut(&attempt_id).unwrap().status = AttemptStatus::Running;
    assert!(matches!(
        decide(
            &not_completed,
            &actor_sys(),
            &Command::RecordDriftReverification {
                attempt: attempt_id,
                world_revision: WorldRevision(1),
                candidate_hash: ContentHash::from_hex("cand2"),
                candidate_commit: None,
                check_evidence: vec![],
            },
            Timestamp(12),
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));

    // Task not in AwaitingVerification is rejected by RecordDriftReverification.
    let mut wrong_task_status = fenced.clone();
    wrong_task_status.tasks.get_mut(&task_id).unwrap().status = TaskStatus::Succeeded;
    assert!(matches!(
        decide(
            &wrong_task_status,
            &actor_sys(),
            &Command::RecordDriftReverification {
                attempt: attempt_id,
                world_revision: WorldRevision(1),
                candidate_hash: ContentHash::from_hex("cand2"),
                candidate_commit: None,
                check_evidence: vec![],
            },
            Timestamp(12),
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));

    // Discard the candidate; both RecordApplyProbe and RecordDriftReverification must reject.
    let discarded = decide(
        &fenced,
        &actor_user(),
        &Command::AssessReuse {
            attempt: attempt_id,
            decision: ReuseDecision::Discard,
            current: ReuseBindings {
                input_hash: ContentHash::from_hex("in"),
                candidate_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria_hash_for(&fenced.tasks[&task_id].verify),
                environment: "world:1".into(),
            },
        },
        Timestamp(12),
    )
    .unwrap()
    .next;
    assert!(matches!(
        decide(
            &discarded,
            &actor_sys(),
            &Command::RecordApplyProbe {
                attempt: attempt_id,
                probe: ApplyProbeSummary::Clean {
                    merged_tree: "tree123".into(),
                },
                world_revision: WorldRevision(1),
            },
            Timestamp(13),
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));
    assert!(matches!(
        decide(
            &discarded,
            &actor_sys(),
            &Command::RecordDriftReverification {
                attempt: attempt_id,
                world_revision: WorldRevision(1),
                candidate_hash: ContentHash::from_hex("cand2"),
                candidate_commit: None,
                check_evidence: vec![],
            },
            Timestamp(14),
        )
        .unwrap_err(),
        DomainError::InvalidTransition(_)
    ));
}

#[test]
fn record_integration_ignores_superseded_or_discarded_dep_attempt_but_fences_current() {
    let (state, worker_task, a1, integ_task) = seed_worker_and_integration(&["src/auth.rs"]);
    let stale = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head2"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(10),
    )
    .unwrap()
    .next;
    let fenced_a1 = record_worker_result(&stale, worker_task, a1, Some("old"), Timestamp(11)).next;

    // Restart stale A1 into A2 -> marks A1 Discard and links attempt_predecessor[A2] = A1.
    let a2 = AttemptId::from_u128(2);
    let s_restarted = decide(
        &fenced_a1,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: a1,
            new_attempt: a2,
            handover_input: "fresh".into(),
            resources: vec![],
            max_parallel: 3,
        },
        Timestamp(12),
    )
    .unwrap()
    .next;
    let s_a2_disp = decide(
        &s_restarted,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: a2,
            base_world: Some(snap(1, "head2")),
            declared_scope: vec!["src/auth.rs".into()],
        },
        Timestamp(13),
    )
    .unwrap()
    .next;
    let s_a2_done =
        record_worker_result(&s_a2_disp, worker_task, a2, Some("new"), Timestamp(14)).next;
    let s_a2_pass = decide(
        &s_a2_done,
        &actor_verifier(),
        &Command::SubmitVerification {
            task: worker_task,
            attempt: a2,
            report: VerificationReport {
                subject_hash: ContentHash::from_hex("cand"),
                criteria_hash: criteria_hash_for(&s_a2_done.tasks[&worker_task].verify),
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["ev-2".into()],
                failed_criteria: vec![],
                verifier_thread: "verifier-2".into(),
                environment: "world:1".into(),
                check_refs: vec!["check-2".into()],
                verifier_wrote_tracked_source: false,
                same_session_override: false,
                findings: "fresh ok".into(),
            },
        },
        Timestamp(15),
    )
    .unwrap()
    .next;

    let integ_attempt = AttemptId::from_u128(60);
    let s_iq = decide(
        &s_a2_pass,
        &actor_sys(),
        &Command::QueueAttempt {
            attempt: integ_attempt,
            task: integ_task,
            input: "promote".into(),
            resources: vec![],
            max_parallel: 3,
        },
        Timestamp(16),
    )
    .unwrap()
    .next;
    let s_id = decide(
        &s_iq,
        &actor_sys(),
        &Command::StartDispatch {
            attempt: integ_attempt,
            base_world: None,
            declared_scope: vec![],
        },
        Timestamp(17),
    )
    .unwrap()
    .next;

    // 1. Discarded & superseded stale A1 does not block integration when A2 is Valid.
    assert!(decide(
        &s_id,
        &actor_sys(),
        &Command::RecordIntegration {
            task: integ_task,
            attempt: integ_attempt,
            candidate_commit: "new".into(),
            previous_head: "head2".into(),
            new_head: "head3".into(),
            check_evidence: vec!["true:0".into()],
            candidate_attempts: vec![],
        },
        Timestamp(18),
    )
    .is_ok());

    // 2. Even without Discard, predecessor of a Completed attempt on the same task is ignored.
    let mut pred_only = s_id.clone();
    pred_only.stale_candidates.get_mut(&a1).unwrap().reuse = ReuseDecision::NeedsAssessment;
    assert_eq!(pred_only.attempt_predecessor.get(&a2), Some(&a1));
    assert!(decide(
        &pred_only,
        &actor_sys(),
        &Command::RecordIntegration {
            task: integ_task,
            attempt: integ_attempt,
            candidate_commit: "new".into(),
            previous_head: "head2".into(),
            new_head: "head3".into(),
            check_evidence: vec!["true:0".into()],
            candidate_attempts: vec![],
        },
        Timestamp(18),
    )
    .is_ok());

    // 3. Explicit candidate_attempts still rejects stale A1 unconditionally.
    assert!(matches!(
        decide(
            &s_id,
            &actor_sys(),
            &Command::RecordIntegration {
                task: integ_task,
                attempt: integ_attempt,
                candidate_commit: "old".into(),
                previous_head: "head2".into(),
                new_head: "head3".into(),
                check_evidence: vec!["true:0".into()],
                candidate_attempts: vec![a1],
            },
            Timestamp(18),
        )
        .unwrap_err(),
        DomainError::StaleTarget(_)
    ));

    // 4. If current A2 becomes Stale, empty candidate_attempts rejects with StaleTarget.
    let mut a2_stale = s_id;
    a2_stale.attempt_validity.get_mut(&a2).unwrap().validity = ExecutionValidity::Stale {
        reason: central_domain::DriftReason::DirectPathOverlap,
        source: ChangeSource::RepositoryHead,
        drifted_paths: vec!["src/auth.rs".into()],
        detected_at_world: WorldRevision(2),
    };
    assert!(matches!(
        decide(
            &a2_stale,
            &actor_sys(),
            &Command::RecordIntegration {
                task: integ_task,
                attempt: integ_attempt,
                candidate_commit: "new".into(),
                previous_head: "head2".into(),
                new_head: "head3".into(),
                check_evidence: vec!["true:0".into()],
                candidate_attempts: vec![],
            },
            Timestamp(19),
        )
        .unwrap_err(),
        DomainError::StaleTarget(_)
    ));
}

#[test]
fn record_worker_result_dedups_stale_candidate_recorded_event() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let drifted = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(7),
    )
    .unwrap()
    .next;
    let criteria = criteria_hash_for(&drifted.tasks[&task_id].verify);
    let mut preseeded = drifted.clone();
    preseeded.stale_candidates.insert(
        attempt_id,
        central_domain::StaleCandidate {
            attempt_id,
            task_id,
            bound_plan: preseeded.attempts[&attempt_id].plan_hash.clone(),
            input_hash: ContentHash::from_hex("in"),
            candidate_hash: ContentHash::from_hex("cand"),
            criteria_hash: criteria.clone(),
            environment: "world:0".to_string(),
            reuse: ReuseDecision::NeedsAssessment,
            verified_against: None,
            reason: StaleReason::ExternalDrift {
                base_world: WorldRevision(0),
                detected_at_world: WorldRevision(1),
                drifted_paths: vec!["src/auth.rs".into()],
            },
            candidate_commit: Some("c0".into()),
            last_probe: None,
            last_probe_world: None,
        },
    );
    let replay = decide(
        &preseeded,
        &actor_worker(),
        &Command::RecordWorkerResult {
            attempt: attempt_id,
            input_hash: ContentHash::from_hex("in"),
            candidate_hash: ContentHash::from_hex("cand"),
            criteria_hash: criteria,
            candidate_commit: Some("c1".into()),
        },
        Timestamp(9),
    )
    .unwrap();
    assert_eq!(
        replay
            .events
            .iter()
            .filter(|e| matches!(e, Event::StaleCandidateRecorded { .. }))
            .count(),
        0,
        "recording worker result for an attempt already in stale_candidates must not emit duplicate StaleCandidateRecorded"
    );
}

#[test]
fn settle_attempt_cancellation_guards_covering_attempt_and_dedups_attempt_unknown() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let drifted = decide(
        &state,
        &actor_sys(),
        &Command::RecordExternalChange {
            snapshot: snap(1, "head1"),
            change: ext_change(1, ChangeSource::RepositoryHead, &["src/auth.rs"]),
        },
        Timestamp(7),
    )
    .unwrap()
    .next;
    let restart_attempt = AttemptId::from_u128(99);
    let mut with_pending = decide(
        &drifted,
        &actor_user(),
        &Command::RestartStaleAttempt {
            attempt: attempt_id,
            new_attempt: restart_attempt,
            handover_input: "redo".into(),
            resources: vec!["db:test".into()],
            max_parallel: 2,
        },
        Timestamp(8),
    )
    .unwrap()
    .next;
    // Simulate a covering attempt already live on the task so pending restart
    // cannot queue AND must NOT force task.status back to Ready.
    let mut covering = with_pending.attempts[&attempt_id].clone();
    covering.id = AttemptId::from_u128(77);
    covering.status = AttemptStatus::Running;
    with_pending.attempts.insert(covering.id, covering);
    with_pending.tasks.get_mut(&task_id).unwrap().status = TaskStatus::Running;

    let settled = decide(
        &with_pending,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: true,
        },
        Timestamp(9),
    )
    .unwrap();
    assert_eq!(
        settled.next.tasks[&task_id].status,
        TaskStatus::Running,
        "pending-restart Ready fallback must not overwrite task status while a covering attempt exists"
    );

    // cancelled == false transitions to UnknownOutcome once; a second settle must not emit duplicate AttemptUnknown.
    let unknown1 = decide(
        &state,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: false,
        },
        Timestamp(10),
    )
    .unwrap();
    assert_eq!(
        unknown1
            .events
            .iter()
            .filter(|e| matches!(e, Event::AttemptUnknown { .. }))
            .count(),
        1
    );
    let unknown2 = decide(
        &unknown1.next,
        &actor_sys(),
        &Command::SettleAttemptCancellation {
            attempt: attempt_id,
            cancelled: false,
        },
        Timestamp(11),
    )
    .unwrap();
    assert_eq!(
        unknown2
            .events
            .iter()
            .filter(|e| matches!(e, Event::AttemptUnknown { .. }))
            .count(),
        0,
        "duplicate SettleAttemptCancellation(false) on UnknownOutcome must not emit duplicate AttemptUnknown"
    );
}
