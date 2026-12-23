use central_application::handover::{VerificationV1, VERIFICATION_SCHEMA, VERIFICATION_VERSION};
use central_application::ports::McpLeaseRole;
use central_application::quality_loop::VerifierContext;
use central_domain::{Actor, ActorKind, AttemptId, TaskId};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::results::commit_verdict;
use crate::http::AppState;
use crate::mcp::leases::LeaseSnapshot;
use crate::mcp::protocol::CallToolResult;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubmitVerdictArgs {
    task: TaskId,
    attempt: AttemptId,
    verdict: VerificationV1,
    context: VerifierContextInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerifierContextInput {
    #[serde(default)]
    verifier_thread: Option<String>,
    environment: String,
    check_refs: Vec<String>,
    failed_criteria: Vec<String>,
    #[serde(default)]
    verifier_wrote_tracked_source: bool,
    #[serde(default)]
    tainted_evidence: Vec<String>,
    #[serde(default)]
    same_session_override: bool,
}

pub async fn handle(state: &AppState, lease: &LeaseSnapshot, arguments: Value) -> CallToolResult {
    let McpLeaseRole::Verifier {
        run_id,
        task_id,
        attempt_id,
        ref worker_thread,
    } = lease.role
    else {
        return CallToolResult::error_text(
            "central_submit_verdict is only permitted for verifier leases",
        );
    };

    let submitted: SubmitVerdictArgs = match serde_json::from_value(arguments) {
        Ok(args) => args,
        Err(error) => {
            return CallToolResult::error_text(format!("invalid verdict submission: {error}"));
        }
    };

    if submitted.task != task_id {
        return CallToolResult::error_text(format!(
            "lease binds task {task_id}, refusing verdict for task {}",
            submitted.task
        ));
    }
    if submitted.attempt != attempt_id {
        return CallToolResult::error_text(format!(
            "lease binds attempt {attempt_id}, refusing verdict for attempt {}",
            submitted.attempt
        ));
    }
    if submitted.verdict.version != VERIFICATION_VERSION {
        return CallToolResult::error_text(format!(
            "unknown {VERIFICATION_SCHEMA} version {}; Central supports version {VERIFICATION_VERSION}",
            submitted.verdict.version
        ));
    }
    if submitted.verdict.findings.trim().is_empty() {
        return CallToolResult::error_text("verdict findings must not be empty");
    }

    // Never trust model-supplied verifierThread or sameSessionOverride:
    // bind verifier_thread to this lease's real verifier identity and force
    // same_session_override = false. Also refuse if git worktree status shows
    // the verifier wrote tracked source.
    let _ = submitted.context.verifier_thread;
    let _ = submitted.context.same_session_override;
    let derived_thread = format!("mcp-verifier:{}", lease.lease_id);
    if !worker_thread.is_empty() && worker_thread == &derived_thread {
        return CallToolResult::error_text("verifier session cannot share the worker's thread");
    }

    let git_dirty = match state
        .workspace
        .has_dirty_worktree_for_attempt(attempt_id)
        .await
    {
        Ok(dirty) => dirty,
        Err(error) => {
            return CallToolResult::error_text(format!(
                "cannot inspect verifier worktree status: {error}"
            ));
        }
    };

    let ctx = VerifierContext {
        verifier_thread: derived_thread,
        environment: submitted.context.environment,
        check_refs: submitted.context.check_refs,
        failed_criteria: submitted.context.failed_criteria,
        verifier_wrote_tracked_source: submitted.context.verifier_wrote_tracked_source || git_dirty,
        tainted_evidence: submitted.context.tainted_evidence,
        same_session_override: false,
    };

    let actor = Actor {
        id: state.actor.id,
        kind: ActorKind::Verifier,
    };

    match commit_verdict(
        state,
        actor,
        run_id,
        task_id,
        attempt_id,
        submitted.verdict,
        ctx,
    )
    .await
    {
        Ok((_receipt, status)) => CallToolResult::ok_json(&json!({
            "run_id": run_id.to_string(),
            "task": task_id.to_string(),
            "attempt": attempt_id.to_string(),
            "status": status,
        })),
        Err(error) => CallToolResult::error_text(error.to_string()),
    }
}
