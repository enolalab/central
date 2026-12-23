use central_application::handover::{
    HandoverArtifact, HandoverClaim, HANDOVER_SCHEMA, HANDOVER_VERSION,
};
use central_application::ports::McpLeaseRole;
use central_domain::{Actor, AttemptId};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::results::commit_handover_claims;
use crate::http::AppState;
use crate::mcp::leases::LeaseSnapshot;
use crate::mcp::protocol::CallToolResult;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HandoverClaimInput {
    text: String,
    #[serde(default)]
    evidence_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordHandoverArgs {
    #[serde(default = "default_version")]
    version: u32,
    predecessor: AttemptId,
    #[serde(default)]
    input: String,
    #[serde(default)]
    claims: Vec<HandoverClaimInput>,
    #[serde(default)]
    artifacts: Vec<HandoverArtifact>,
    next_step: String,
}

fn default_version() -> u32 {
    HANDOVER_VERSION
}

pub async fn handle(state: &AppState, lease: &LeaseSnapshot, arguments: Value) -> CallToolResult {
    let (run_id, bound_attempt) = match lease.role {
        McpLeaseRole::Worker { run_id, attempt_id } => (run_id, Some(attempt_id)),
        McpLeaseRole::LeaderPlan { run_id, .. } => (run_id, None),
        _ => {
            return CallToolResult::error_text(
                "central_record_handover is only permitted for worker or leader planning leases",
            );
        }
    };

    let args: RecordHandoverArgs = match serde_json::from_value(arguments) {
        Ok(args) => args,
        Err(error) => {
            return CallToolResult::error_text(format!("malformed handover arguments: {error}"));
        }
    };

    if args.version != HANDOVER_VERSION {
        return CallToolResult::error_text(format!(
            "unknown {HANDOVER_SCHEMA} version {}; Central supports version {HANDOVER_VERSION}",
            args.version
        ));
    }

    if let Some(attempt_id) = bound_attempt {
        if args.predecessor != attempt_id {
            return CallToolResult::error_text(format!(
                "lease binds attempt {attempt_id}, refusing handover for predecessor {}",
                args.predecessor
            ));
        }
    }

    let claims: Vec<HandoverClaim> = args
        .claims
        .into_iter()
        .map(|c| HandoverClaim {
            text: c.text,
            evidence_id: c.evidence_id,
        })
        .collect();

    // RecordObservation requires ActorKind::User | ActorKind::System.
    let actor = Actor::system(state.actor.id);
    match commit_handover_claims(
        state,
        actor,
        run_id,
        args.predecessor,
        args.input,
        claims,
        args.artifacts,
        args.next_step,
    )
    .await
    {
        Ok((_receipt, hash, doc)) => CallToolResult::ok_json(&json!({
            "handover_hash": hash.to_string(),
            "verified_facts": doc.verified_facts,
            "unverified_notes": doc.unverified_notes,
            "next_step": doc.next_step,
        })),
        Err(error) => CallToolResult::error_text(error.to_string()),
    }
}
