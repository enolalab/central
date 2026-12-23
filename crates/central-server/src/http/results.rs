//! Result, handover and verdict import: `POST
//! /v1/runs/{id}/attempts/{attempt}/results`, `POST /v1/runs/{id}/handover`
//! and `POST /v1/runs/{id}/verdicts`.
//!
//! Validated import with binding and candidate checks that records for
//! real — never a print-only validation. A worker report is sealed
//! (membership, containment, exact input/candidate/criteria hashes)
//! and committed through the durable `RecordWorkerResult` command,
//! which parks the task in `AwaitingVerification` and never marks it
//! passed. A handover is parsed, evidence-checked and recorded as a
//! durable observation for the new session to inspect — prose without
//! evidence stays unverified. A verdict is bound to the sealed candidate
//! re-derived from the persisted result events and committed through
//! `SubmitVerification`, which routes quality (pass, repair, leader).
//! Owner imports verdicts, or a control client; the attempt-bound bridge
//! files only its own attempt's results. Every other caller is 403.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use central_application::contracts::{AppError, Receipt};
use central_application::handover::{
    self, HandoverArtifact, HandoverClaim, HandoverV1, VerificationV1, WorkerResultV1,
};
use central_application::ports::{Clock, IdSource};
use central_application::quality_loop::VerifierContext;
use central_application::verification::SealedCandidate;
use central_domain::{
    Actor, AttemptId, Command, CommandEnvelope, ContentHash, Observation, RunId, TaskId, TaskStatus,
};

use super::auth::{app_error_response, authenticate, AuthScope};
use super::AppState;
use crate::api::errors::{error_response, ApiError};

pub(crate) fn runtime_for(state: &AppState, run_id: RunId) -> central_application::Runtime {
    central_application::Runtime::new(
        Arc::clone(&state.store),
        Arc::clone(&state.clock) as Arc<dyn Clock>,
        Arc::clone(&state.ids) as Arc<dyn IdSource>,
        Arc::clone(&state.agent),
        run_id,
    )
    .with_secrets(Arc::clone(&state.secrets))
    .with_system_actor(state.actor.id)
}

/// Import rights: the owner, a control client, or the bridge bound to
/// exactly this attempt. Anything else (readers, other attempts'
/// bridges) is 403.
fn authorize_import(auth: &super::auth::Auth, attempt: AttemptId) -> Result<(), ApiError> {
    match &auth.scope {
        AuthScope::Owner | AuthScope::Control => Ok(()),
        AuthScope::Bridge { attempt: bound, .. } if *bound == attempt => Ok(()),
        _ => Err(error_response(
            StatusCode::FORBIDDEN,
            "forbidden",
            "results import needs the owner, a control client, or the attempt's own bridge",
        )),
    }
}

/// Resolve the daemon's `WorldObserver` for `run_id`.
///
/// Fails closed with `AppError::Capability` (`503 capability_unavailable`) when
/// a previously observed repository (`run_state.world_state.is_some()`) is no
/// longer present on disk. For unobserved non-local/synthetic paths (e.g.,
/// `world_state == None` and path absent), returns `Ok(None)` so non-git or
/// remote-path runs stay usable.
pub(crate) async fn observer_for_run(
    state: &AppState,
    run_id: RunId,
) -> Result<Option<&dyn central_application::ports::WorldObserver>, AppError> {
    let Some(observer) = state.world_observer.as_deref() else {
        return Ok(None);
    };
    let Some(run_state) = state.store.load(run_id).await? else {
        return Ok(None);
    };
    if run_state.repository.trim().is_empty() {
        return Ok(None);
    }
    if !std::path::Path::new(&run_state.repository).exists() {
        if run_state.world_state.is_some() {
            return Err(AppError::Capability(
                "repository path is unavailable for drift observation".to_string(),
            ));
        }
        return Ok(None);
    }
    Ok(Some(observer))
}

pub(crate) async fn commit_worker_result(
    state: &AppState,
    actor: Actor,
    run_id: RunId,
    attempt_id: AttemptId,
    report: WorkerResultV1,
) -> Result<(Receipt, SealedCandidate), AppError> {
    let runtime = runtime_for(state, run_id);
    let observer = observer_for_run(state, run_id).await?;
    let (receipt, seal) = central_application::validity::commit_worker_result_fenced(
        &runtime,
        observer,
        Some(state.workspace.as_ref()),
        actor,
        attempt_id,
        report,
    )
    .await?;
    state.scan_notify.notify_one();
    Ok((receipt, seal))
}

pub(crate) async fn commit_handover_document(
    state: &AppState,
    actor: Actor,
    run_id: RunId,
    handover_file: HandoverV1,
) -> Result<(Receipt, ContentHash, usize, usize), AppError> {
    let run_state = state
        .store
        .load(run_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {run_id} not found")))?;
    if !run_state.attempts.contains_key(&handover_file.predecessor) {
        return Err(AppError::NotFound(format!(
            "foreign handover: predecessor {} does not belong to run {run_id}",
            handover_file.predecessor
        )));
    }
    let (observations, hashes) = handover::evidence_for(&run_state, handover_file.predecessor);
    let mut verified = 0usize;
    let mut unverified = handover_file.unverified_notes.len();
    for fact in &handover_file.verified_facts {
        let backed = observations
            .iter()
            .any(|observation| observation.dedup_key == *fact || observation.detail.contains(fact))
            || hashes.iter().any(|hash| hash.as_str() == fact);
        if backed {
            verified += 1;
        } else {
            unverified += 1;
        }
    }
    let hash = handover::handover_hash(&handover_file);
    let observation = Observation {
        attempt_id: handover_file.predecessor,
        provider_epoch: "handover".to_string(),
        dedup_key: hash.to_string(),
        outcome: None,
        detail: format!(
            "handover: {verified} verified fact(s), {unverified} unverified note(s); next: {}",
            handover_file.next_step,
        ),
    };
    let envelope = CommandEnvelope {
        id: state.ids.next_command_id(),
        expected_revision: None,
        command: Command::RecordObservation { observation },
    };
    let receipt = runtime_for(state, run_id).execute(actor, envelope).await?;
    state.scan_notify.notify_one();
    Ok((receipt, hash, verified, unverified))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn commit_handover_claims(
    state: &AppState,
    actor: Actor,
    run_id: RunId,
    predecessor: AttemptId,
    input: String,
    claims: Vec<HandoverClaim>,
    artifacts: Vec<HandoverArtifact>,
    next_step: String,
) -> Result<(Receipt, ContentHash, HandoverV1), AppError> {
    if next_step.trim().is_empty() {
        return Err(AppError::Validation(
            "handover next_step must not be empty".to_string(),
        ));
    }
    let run_state = state
        .store
        .load(run_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("run {run_id} not found")))?;
    if !run_state.attempts.contains_key(&predecessor) {
        return Err(AppError::NotFound(format!(
            "foreign handover: predecessor {predecessor} does not belong to run {run_id}",
        )));
    }
    let (observations, artifact_hashes) = handover::evidence_for(&run_state, predecessor);
    let evidence = handover::HandoverEvidence {
        observations: &observations,
        artifact_hashes: &artifact_hashes,
    };
    let doc = handover::build_handover(predecessor, input, claims, artifacts, &evidence, next_step);
    let hash = handover::handover_hash(&doc);
    let observation = Observation {
        attempt_id: doc.predecessor,
        provider_epoch: "handover".to_string(),
        dedup_key: hash.to_string(),
        outcome: None,
        detail: format!(
            "handover: {} verified fact(s), {} unverified note(s); next: {}",
            doc.verified_facts.len(),
            doc.unverified_notes.len(),
            doc.next_step,
        ),
    };
    let envelope = CommandEnvelope {
        id: state.ids.next_command_id(),
        expected_revision: None,
        command: Command::RecordObservation { observation },
    };
    let receipt = runtime_for(state, run_id).execute(actor, envelope).await?;
    state.scan_notify.notify_one();
    Ok((receipt, hash, doc))
}

pub(crate) async fn commit_verdict(
    state: &AppState,
    actor: Actor,
    run_id: RunId,
    task: TaskId,
    attempt: AttemptId,
    verdict: VerificationV1,
    ctx: VerifierContext,
) -> Result<(Receipt, TaskStatus), AppError> {
    let result = runtime_for(state, run_id)
        .submit_verdict(actor, task, attempt, verdict, ctx)
        .await?;
    state.scan_notify.notify_one();
    Ok(result)
}

pub async fn post_results(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((raw_id, raw_attempt)): Path<(String, String)>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw_id}"),
        )
    })?;
    let attempt_id = raw_attempt.parse::<AttemptId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid attempt id: {raw_attempt}"),
        )
    })?;
    authorize_import(&auth, attempt_id)?;
    // Strict parse first: schema version, unknown fields, empty
    // summary and escaping paths are all refused before any state.
    let report = handover::parse_worker_result(&body).map_err(app_error_response)?;
    if report.attempt_id != attempt_id {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!(
                "report names attempt {} but the path binds {attempt_id}",
                report.attempt_id
            ),
        ));
    }
    let (receipt, seal) = commit_worker_result(&state, auth.actor, run_id, attempt_id, report)
        .await
        .map_err(|error| match error {
            AppError::Validation(message) if message.starts_with("foreign candidate") => {
                error_response(StatusCode::NOT_FOUND, "not_found", message)
            }
            other => app_error_response(other),
        })?;
    let receipt = serde_json::to_value(&receipt).map_err(|error| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("cannot encode receipt: {error}"),
        )
    })?;
    Ok(Json(serde_json::json!({
        "receipt": receipt,
        "sealed": {
            "task_id": seal.task_id.to_string(),
            "input_hash": seal.input_hash.to_string(),
            "candidate_hash": seal.candidate_hash.to_string(),
            "criteria_hash": seal.criteria_hash.to_string(),
            "status": "awaiting_verification",
        },
    })))
}

pub async fn post_handover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw_id}"),
        )
    })?;
    // Strict parse: version, contained artifact paths, non-empty step.
    let handover_file = handover::parse_handover(&body).map_err(app_error_response)?;
    authorize_import(&auth, handover_file.predecessor)?;
    let (receipt, hash, verified, unverified) =
        commit_handover_document(&state, auth.actor, run_id, handover_file)
            .await
            .map_err(app_error_response)?;
    let receipt = serde_json::to_value(&receipt).map_err(|error| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("cannot encode receipt: {error}"),
        )
    })?;
    Ok(Json(serde_json::json!({
        "receipt": receipt,
        "handover_hash": hash.to_string(),
        "verified_facts": verified,
        "unverified_notes": unverified,
    })))
}

/// Submit one independent verifier verdict: bound to the sealed
/// candidate re-derived from the persisted worker-result events, then
/// committed through `SubmitVerification`, which routes quality (pass,
/// repair rounds, leader escalation). Stale subjects, wrong inputs and
/// malformed fail verdicts are refused before anything commits. Owner
/// or control only: judging is an operator act, never a bridge write.
pub async fn post_verdicts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw_id}"),
        )
    })?;
    let submitted = central_application::quality_loop::parse_verdict_submit(&body)
        .map_err(app_error_response)?;
    let (receipt, status) = commit_verdict(
        &state,
        auth.actor,
        run_id,
        submitted.task,
        submitted.attempt,
        submitted.verdict,
        submitted.context,
    )
    .await
    .map_err(app_error_response)?;
    let receipt = serde_json::to_value(&receipt).map_err(|error| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("cannot encode receipt: {error}"),
        )
    })?;
    let status = serde_json::to_value(status).map_err(|error| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("cannot encode task status: {error}"),
        )
    })?;
    Ok(Json(serde_json::json!({
        "run_id": run_id.to_string(),
        "receipt": receipt,
        "verdict": {"task": submitted.task.to_string(), "status": status},
    })))
}
