use central_application::leader::{LeaderReplyV1, LEADER_REPLY_SCHEMA, LEADER_REPLY_VERSION};
use central_application::ports::McpLeaseRole;
use central_domain::{validate_plan, Actor, ActorKind, Command, CommandEnvelope, TaskKind};
use serde_json::{json, Value};

use crate::http::results::runtime_for;
use crate::http::AppState;
use crate::mcp::leases::LeaseSnapshot;
use crate::mcp::protocol::CallToolResult;

pub async fn handle(state: &AppState, lease: &LeaseSnapshot, arguments: Value) -> CallToolResult {
    let McpLeaseRole::LeaderPlan { run_id, revise, .. } = lease.role else {
        return CallToolResult::error_text(
            "central_propose_plan is only permitted during planning or revision turns",
        );
    };

    let reply: LeaderReplyV1 = match serde_json::from_value(arguments) {
        Ok(reply) => reply,
        Err(error) => {
            return CallToolResult::error_text(format!("malformed leader reply: {error}"));
        }
    };
    if reply.version != LEADER_REPLY_VERSION {
        return CallToolResult::error_text(format!(
            "unknown {LEADER_REPLY_SCHEMA} version {}; Central supports version {LEADER_REPLY_VERSION}",
            reply.version
        ));
    }
    if reply.message.trim().is_empty() {
        return CallToolResult::error_text("leader reply message must not be empty");
    }
    let Some(plan) = reply.proposal else {
        return CallToolResult::error_text(
            "central_propose_plan requires a non-null 'proposal' PlanDocumentV1",
        );
    };

    if plan
        .tasks
        .iter()
        .any(|task| task.kind == TaskKind::Integration)
    {
        return CallToolResult::error_text(
            "plan proposals cannot queue 'integration' tasks directly",
        );
    }

    let plan_hash = match validate_plan(&plan) {
        Ok(hash) => hash,
        Err(error) => {
            return CallToolResult::error_text(format!("invalid plan proposal: {error}"));
        }
    };

    let run_state = match state.store.load(run_id).await {
        Ok(Some(run_state)) => run_state,
        Ok(None) => return CallToolResult::error_text(format!("run {run_id} not found")),
        Err(error) => {
            return CallToolResult::error_text(format!("cannot load run {run_id}: {error}"))
        }
    };

    if run_state.active_plan.is_some() {
        return CallToolResult::error_text(
            "run already has an active plan; cannot propose an initial plan over an active plan",
        );
    }
    if revise && run_state.pending_plan.is_none() {
        return CallToolResult::error_text("there is no pending plan to revise");
    }

    let task_count = plan.tasks.len();
    let actor = Actor {
        id: state.actor.id,
        kind: ActorKind::Leader,
    };
    let envelope = CommandEnvelope {
        id: state.ids.next_command_id(),
        expected_revision: None,
        command: Command::ProposePlan { plan },
    };

    if let Err(error) = runtime_for(state, run_id).execute(actor, envelope).await {
        return CallToolResult::error_text(format!("cannot commit plan proposal: {error}"));
    }

    state
        .mcp_host
        .leases()
        .set_proposal_committed(&lease.lease_id, plan_hash.clone());
    state.scan_notify.notify_one();

    CallToolResult::ok_json(&json!({
        "status": "pending",
        "plan_hash": plan_hash.to_string(),
        "task_count": task_count,
        "note": "Plan is pending user approval by hash; summarize it clearly and end your turn."
    }))
}
