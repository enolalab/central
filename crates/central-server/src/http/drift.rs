//! Execution Validity & External Drift HTTP endpoints (v1):
//! - `POST /v1/runs/{id}/drift/check`
//! - `PUT  /v1/runs/{id}/drift-policy`
//! - `POST /v1/runs/{id}/attempts/{attempt}/restart`
//! - `POST /v1/runs/{id}/stale/{attempt}/reverify`
//! - `POST /v1/runs/{id}/stale/{attempt}/repair`
//! - `POST /v1/runs/{id}/stale/{attempt}/discard`
//!
//! Every endpoint requires Bearer auth with `Owner` or `Control` scope;
//! `Read` and `Bridge` tokens receive `403 forbidden`.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use central_application::ports::{Clock, IdSource};
use central_application::scheduler::DEFAULT_MAX_PARALLEL;
use central_application::validity::{
    build_drift_handover, record_external_change_if_drifted, refresh_attempt_footprint,
    reverify_stale_candidate,
};
use central_application::Runtime;
use central_domain::{
    ApplyProbeSummary, AttemptId, AttemptStatus, ChangeSource, Command, CommandEnvelope,
    DriftPolicy, IntegrationCheck, ReuseBindings, ReuseDecision, RunControl, RunId, RunState,
    StaleReason, TaskKind, TaskStatus,
};
use central_infrastructure::checks::{ApprovedCommand, SupervisedCheckRunner};
use central_infrastructure::workspace::Git;
use serde::Deserialize;

use super::auth::{app_error_response, authenticate};
use super::AppState;
use crate::api::errors::{error_response, ApiError};
use crate::api::read_models::project_world_state;

fn runtime_for(state: &AppState, run_id: RunId) -> Runtime {
    Runtime::new(
        Arc::clone(&state.store),
        Arc::clone(&state.clock) as Arc<dyn Clock>,
        Arc::clone(&state.ids) as Arc<dyn IdSource>,
        Arc::clone(&state.agent),
        run_id,
    )
    .with_secrets(Arc::clone(&state.secrets))
    .with_system_actor(state.actor.id)
}

fn parse_run_id(raw: &str) -> Result<RunId, ApiError> {
    raw.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw}"),
        )
    })
}

fn parse_attempt_id(raw: &str) -> Result<AttemptId, ApiError> {
    raw.parse::<AttemptId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid attempt id: {raw}"),
        )
    })
}

async fn load_run(state: &AppState, run_id: RunId) -> Result<RunState, ApiError> {
    state
        .store
        .load(run_id)
        .await
        .map_err(app_error_response)?
        .ok_or_else(|| {
            error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("run {run_id} not found"),
            )
        })
}

fn encode_json<T: serde::Serialize>(value: &T, label: &str) -> Result<serde_json::Value, ApiError> {
    serde_json::to_value(value).map_err(|error| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("cannot encode {label}: {error}"),
        )
    })
}

fn is_valid_git_oid(raw: &str) -> bool {
    (raw.len() == 40 || raw.len() == 64)
        && !raw.starts_with('-')
        && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

fn drifted_paths_for_attempt(state: &RunState, attempt_id: AttemptId) -> Vec<String> {
    let mut paths = BTreeSet::new();
    if let Some(rec) = state.attempt_validity.get(&attempt_id) {
        match &rec.validity {
            central_domain::ExecutionValidity::Uncertain { drifted_paths, .. }
            | central_domain::ExecutionValidity::Stale { drifted_paths, .. } => {
                paths.extend(drifted_paths.iter().cloned());
            }
            central_domain::ExecutionValidity::Valid => {}
        }
    }
    if let Some(cand) = state.stale_candidates.get(&attempt_id) {
        if let StaleReason::ExternalDrift { drifted_paths, .. } = &cand.reason {
            paths.extend(drifted_paths.iter().cloned());
        }
        if let Some(ApplyProbeSummary::Conflict { paths: conflicts }) = &cand.last_probe {
            paths.extend(conflicts.iter().cloned());
        }
    }
    paths.into_iter().collect()
}

async fn read_only_drift_diff(
    state: &AppState,
    run_state: &RunState,
    attempt_id: AttemptId,
) -> Option<String> {
    if run_state.repository.trim().is_empty() {
        return None;
    }
    let val = run_state.attempt_validity.get(&attempt_id)?;
    let world = run_state.world_state.as_ref()?;
    let from_head = val.base_world.head_ref.as_str();
    let to_head = world.head_ref.as_str();
    if from_head == to_head || !is_valid_git_oid(from_head) || !is_valid_git_oid(to_head) {
        return None;
    }
    let git = Git::new(state.state_dir.join("hooks")).ok()?;
    let mut args = vec!["diff", "--no-ext-diff", from_head, to_head, "--"];
    let paths = drifted_paths_for_attempt(run_state, attempt_id);
    for path in &paths {
        args.push(path.as_str());
    }
    let output = git
        .run_raw(Path::new(&run_state.repository), &args)
        .await
        .ok()?;
    if output.exit_code != 0 || output.stdout.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn approved_checks_for_task(
    state: &RunState,
    task_id: central_domain::TaskId,
) -> Vec<IntegrationCheck> {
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

fn sanitize_probe(probe: ApplyProbeSummary) -> ApplyProbeSummary {
    match probe {
        ApplyProbeSummary::Unavailable { reason } => {
            let stable = match reason.as_str() {
                "no_git_worktree" | "git_merge_tree_unsupported" | "probe_failed" => reason,
                _ => "probe_failed".to_string(),
            };
            ApplyProbeSummary::Unavailable { reason: stable }
        }
        other => other,
    }
}

fn is_live_worker_attempt(state: &RunState, attempt_id: AttemptId, status: AttemptStatus) -> bool {
    !state.leader_attempts.contains(&attempt_id)
        && matches!(
            status,
            AttemptStatus::Queued
                | AttemptStatus::Dispatching
                | AttemptStatus::Running
                | AttemptStatus::WaitingForApproval
                | AttemptStatus::WaitingForInput
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriftPolicyBody {
    pub auto_cancel_on_stale: bool,
    #[serde(default)]
    pub max_auto_restarts_per_task: Option<u8>,
    #[serde(default)]
    pub global_config_patterns: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartMode {
    #[default]
    Handover,
    Fresh,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartBody {
    #[serde(default)]
    pub mode: RestartMode,
}

/// `POST /v1/runs/{id}/drift/check`
pub async fn post_drift_check(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(raw_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let run_state = load_run(&state, run_id).await?;
    let observer = state.world_observer.as_deref().ok_or_else(|| {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "capability_unavailable",
            "world observer is not configured on this daemon",
        )
    })?;
    let before_world_rev = run_state.world_revision;
    let before_validity = run_state
        .attempt_validity
        .iter()
        .map(|(aid, rec)| (*aid, rec.validity.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let runtime = runtime_for(&state, run_id);

    if !run_state.repository.trim().is_empty() && Path::new(&run_state.repository).exists() {
        record_external_change_if_drifted(
            &runtime,
            observer,
            Path::new(&run_state.repository),
            ChangeSource::WorkingTreeDirty,
            "manual_drift_check",
            None,
        )
        .await
        .map_err(app_error_response)?;
    }

    for (aid, attempt) in &run_state.attempts {
        if is_live_worker_attempt(&run_state, *aid, attempt.status) {
            let _ =
                refresh_attempt_footprint(&runtime, observer, state.workspace.as_ref(), *aid).await;
        }
    }

    let after = load_run(&state, run_id).await?;
    let changes_recorded = after.world_revision.0.saturating_sub(before_world_rev.0);
    let mut impacted: BTreeSet<String> = BTreeSet::new();
    for (aid, rec) in &after.attempt_validity {
        let changed = before_validity.get(aid) != Some(&rec.validity);
        if changed || !rec.validity.is_valid() {
            impacted.insert(aid.to_string());
        }
    }
    if changes_recorded > 0 {
        state.scan_notify.notify_one();
    }
    Ok(Json(serde_json::json!({
        "world_state": project_world_state(after.world_state.as_ref()),
        "changes_recorded": changes_recorded,
        "impacted_attempts": impacted.into_iter().collect::<Vec<_>>(),
    })))
}

/// `PUT /v1/runs/{id}/drift-policy`
pub async fn put_drift_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(raw_id): AxumPath<String>,
    Json(body): Json<DriftPolicyBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let run_state = load_run(&state, run_id).await?;
    let policy = DriftPolicy {
        auto_cancel_on_stale: body.auto_cancel_on_stale,
        max_auto_restarts_per_task: body
            .max_auto_restarts_per_task
            .unwrap_or(run_state.drift_policy.max_auto_restarts_per_task),
        global_config_patterns: body
            .global_config_patterns
            .unwrap_or_else(|| run_state.drift_policy.global_config_patterns.clone()),
    };
    let receipt = runtime_for(&state, run_id)
        .execute(
            auth.actor,
            CommandEnvelope {
                id: state.ids.next_command_id(),
                expected_revision: None,
                command: Command::SetDriftPolicy {
                    policy: policy.clone(),
                },
            },
        )
        .await
        .map_err(app_error_response)?;
    state.scan_notify.notify_one();
    Ok(Json(serde_json::json!({
        "receipt": encode_json(&receipt, "receipt")?,
        "policy": encode_json(&policy, "drift policy")?,
    })))
}

/// `POST /v1/runs/{id}/attempts/{attempt}/restart`
pub async fn post_attempt_restart(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((raw_id, raw_attempt)): AxumPath<(String, String)>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let attempt = parse_attempt_id(&raw_attempt)?;
    let parsed: RestartBody = if body.trim().is_empty() {
        RestartBody::default()
    } else {
        serde_json::from_str(&body).map_err(|error| {
            error_response(
                StatusCode::BAD_REQUEST,
                "validation_failed",
                format!("invalid restart body: {error}"),
            )
        })?
    };
    let run_state = load_run(&state, run_id).await?;
    if !run_state.attempts.contains_key(&attempt) {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("attempt {attempt} does not belong to run {run_id}"),
        ));
    }
    let handover_input = match parsed.mode {
        RestartMode::Handover => {
            let diff = read_only_drift_diff(&state, &run_state, attempt).await;
            build_drift_handover(&run_state, attempt, diff.as_deref())
        }
        RestartMode::Fresh => "Fresh restart on current world requested by operator.".to_string(),
    };
    let resources = run_state
        .resource_claims
        .iter()
        .filter_map(|(key, owner)| {
            if *owner == attempt {
                Some(key.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let new_attempt = state.ids.next_attempt_id();
    let receipt = runtime_for(&state, run_id)
        .execute(
            auth.actor,
            CommandEnvelope {
                id: state.ids.next_command_id(),
                expected_revision: None,
                command: Command::RestartStaleAttempt {
                    attempt,
                    new_attempt,
                    handover_input,
                    resources,
                    max_parallel: DEFAULT_MAX_PARALLEL,
                },
            },
        )
        .await
        .map_err(app_error_response)?;
    let after = load_run(&state, run_id).await?;
    let awaiting_cancel = after.pending_stale_restarts.contains_key(&attempt);
    state.scan_notify.notify_one();
    Ok(Json(serde_json::json!({
        "receipt": encode_json(&receipt, "receipt")?,
        "new_attempt": new_attempt.to_string(),
        "awaiting_cancel": awaiting_cancel,
    })))
}

/// `POST /v1/runs/{id}/stale/{attempt}/reverify`
pub async fn post_stale_reverify(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((raw_id, raw_attempt)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let attempt = parse_attempt_id(&raw_attempt)?;
    let run_state = load_run(&state, run_id).await?;
    let observer = state.world_observer.as_deref().ok_or_else(|| {
        error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "capability_unavailable",
            "world observer is not configured on this daemon",
        )
    })?;
    if !run_state.attempts.contains_key(&attempt) {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("attempt {attempt} does not belong to run {run_id}"),
        ));
    }

    let approved_checks = run_state
        .stale_candidates
        .get(&attempt)
        .map(|cand| approved_checks_for_task(&run_state, cand.task_id))
        .unwrap_or_default();
    let has_runnable_checks = !approved_checks.is_empty();
    let check_runner = if has_runnable_checks {
        let active_plan = run_state.active_plan.clone().ok_or_else(|| {
            error_response(
                StatusCode::CONFLICT,
                "conflict",
                "run has no active plan for drift reverification",
            )
        })?;
        let approved = approved_checks
            .into_iter()
            .map(|c| ApprovedCommand {
                program: c.program,
                args: c.args,
            })
            .collect();
        let runner = SupervisedCheckRunner::new(active_plan, approved, std::env::temp_dir())
            .map_err(app_error_response)?;
        Some(runner)
    } else {
        None
    };

    let runner_ref = check_runner
        .as_ref()
        .map(|r| r as &dyn central_application::ports::checks::CheckRunner);
    let (probe, reverified, receipt) =
        reverify_stale_candidate(&runtime_for(&state, run_id), observer, runner_ref, attempt)
            .await
            .map_err(app_error_response)?;
    let probe = sanitize_probe(probe);
    state.scan_notify.notify_one();
    Ok(Json(serde_json::json!({
        "probe": encode_json(&probe, "apply probe")?,
        "reverified": reverified,
        "has_runnable_checks": has_runnable_checks,
        "receipt": encode_json(&receipt, "receipt")?,
    })))
}

/// `POST /v1/runs/{id}/stale/{attempt}/repair`
pub async fn post_stale_repair(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((raw_id, raw_attempt)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let attempt = parse_attempt_id(&raw_attempt)?;
    let run_state = load_run(&state, run_id).await?;
    if !run_state.attempts.contains_key(&attempt) {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("attempt {attempt} does not belong to run {run_id}"),
        ));
    }
    let cand = run_state.stale_candidates.get(&attempt).ok_or_else(|| {
        error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("no stale candidate for attempt {attempt}"),
        )
    })?;
    let task_id = cand.task_id;
    let task_state = run_state.tasks.get(&task_id).ok_or_else(|| {
        error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("task {task_id} not found"),
        )
    })?;
    if run_state.control != RunControl::Running {
        return Err(error_response(
            StatusCode::CONFLICT,
            "conflict",
            format!(
                "the queue gate is closed while the run is {:?}",
                run_state.control
            ),
        ));
    }
    if !run_state.holds.is_empty() {
        return Err(error_response(
            StatusCode::CONFLICT,
            "conflict",
            "the queue gate is closed while the run is held",
        ));
    }
    if run_state.revision_holds.contains(&task_id) {
        return Err(error_response(
            StatusCode::CONFLICT,
            "conflict",
            format!("task {task_id} is held by a pending revision proposal"),
        ));
    }
    if task_state.status != TaskStatus::AwaitingVerification {
        return Err(error_response(
            StatusCode::CONFLICT,
            "conflict",
            format!(
                "task {task_id} is not awaiting verification (it is {:?})",
                task_state.status
            ),
        ));
    }

    let runtime = runtime_for(&state, run_id);
    if !(cand.reuse == ReuseDecision::Repair
        && run_state.repair_base.get(&task_id) == Some(&attempt))
    {
        let current = ReuseBindings {
            input_hash: cand.input_hash.clone(),
            candidate_hash: cand.candidate_hash.clone(),
            criteria_hash: cand.criteria_hash.clone(),
            environment: format!("world:{}", run_state.world_revision.0),
        };
        runtime
            .execute(
                auth.actor.clone(),
                CommandEnvelope {
                    id: state.ids.next_command_id(),
                    expected_revision: None,
                    command: Command::AssessReuse {
                        attempt,
                        decision: ReuseDecision::Repair,
                        current,
                    },
                },
            )
            .await
            .map_err(app_error_response)?;
    }

    let after_assess = load_run(&state, run_id).await?;
    let diff = read_only_drift_diff(&state, &after_assess, attempt).await;
    let handover_input = build_drift_handover(&after_assess, attempt, diff.as_deref());
    let new_attempt = state.ids.next_attempt_id();
    let repair_receipt = runtime
        .execute(
            auth.actor,
            CommandEnvelope {
                id: state.ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueRepairAttempt {
                    attempt: new_attempt,
                    task: task_id,
                    predecessor: attempt,
                    input: handover_input,
                    resources: Vec::new(),
                    max_parallel: DEFAULT_MAX_PARALLEL,
                },
            },
        )
        .await
        .map_err(app_error_response)?;
    state.scan_notify.notify_one();
    Ok(Json(serde_json::json!({
        "receipt": encode_json(&repair_receipt, "receipt")?,
        "new_attempt": new_attempt.to_string(),
    })))
}

/// `POST /v1/runs/{id}/stale/{attempt}/discard`
pub async fn post_stale_discard(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((raw_id, raw_attempt)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = parse_run_id(&raw_id)?;
    let attempt = parse_attempt_id(&raw_attempt)?;
    let run_state = load_run(&state, run_id).await?;
    if !run_state.attempts.contains_key(&attempt) {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("attempt {attempt} does not belong to run {run_id}"),
        ));
    }
    let cand = run_state.stale_candidates.get(&attempt).ok_or_else(|| {
        error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("no stale candidate for attempt {attempt}"),
        )
    })?;
    let current = ReuseBindings {
        input_hash: cand.input_hash.clone(),
        candidate_hash: cand.candidate_hash.clone(),
        criteria_hash: cand.criteria_hash.clone(),
        environment: format!("world:{}", run_state.world_revision.0),
    };
    let receipt = runtime_for(&state, run_id)
        .execute(
            auth.actor,
            CommandEnvelope {
                id: state.ids.next_command_id(),
                expected_revision: None,
                command: Command::AssessReuse {
                    attempt,
                    decision: ReuseDecision::Discard,
                    current,
                },
            },
        )
        .await
        .map_err(app_error_response)?;
    state.scan_notify.notify_one();
    Ok(Json(serde_json::json!({
        "receipt": encode_json(&receipt, "receipt")?,
    })))
}
