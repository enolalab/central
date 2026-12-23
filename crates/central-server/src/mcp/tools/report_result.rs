use central_application::handover;
use central_application::ports::McpLeaseRole;
use central_domain::{Actor, ActorKind};
use serde_json::{json, Value};

use crate::http::results::commit_worker_result;
use crate::http::AppState;
use crate::mcp::leases::LeaseSnapshot;
use crate::mcp::protocol::CallToolResult;

pub async fn handle(state: &AppState, lease: &LeaseSnapshot, arguments: Value) -> CallToolResult {
    let McpLeaseRole::Worker { run_id, attempt_id } = lease.role else {
        return CallToolResult::error_text(
            "central_report_result is only permitted for worker attempt leases",
        );
    };

    let raw = match serde_json::to_string(&arguments) {
        Ok(raw) => raw,
        Err(error) => {
            return CallToolResult::error_text(format!("cannot encode arguments: {error}"));
        }
    };
    let report = match handover::parse_worker_result(&raw) {
        Ok(report) => report,
        Err(error) => return CallToolResult::error_text(error.to_string()),
    };

    if report.attempt_id != attempt_id {
        return CallToolResult::error_text(format!(
            "lease binds attempt {attempt_id}, refusing result for foreign attempt {}",
            report.attempt_id
        ));
    }

    let actor = Actor {
        id: state.actor.id,
        kind: ActorKind::Worker,
    };

    match commit_worker_result(state, actor, run_id, attempt_id, report).await {
        Ok((_receipt, seal)) => CallToolResult::ok_json(&json!({
            "status": "awaiting_verification",
            "task_id": seal.task_id.to_string(),
            "input_hash": seal.input_hash.to_string(),
            "candidate_hash": seal.candidate_hash.to_string(),
            "criteria_hash": seal.criteria_hash.to_string(),
        })),
        Err(error) => CallToolResult::error_text(error.to_string()),
    }
}
