pub mod propose_plan;
pub mod record_handover;
pub mod report_result;
pub mod submit_verdict;

use central_application::ports::McpLeaseRole;
use serde_json::{json, Value};

use crate::http::AppState;
use crate::mcp::leases::LeaseSnapshot;
use crate::mcp::protocol::{CallToolResult, McpToolDescriptor};

fn propose_plan_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["version", "message", "proposal"],
        "properties": {
            "version": { "const": 1 },
            "message": { "type": "string", "minLength": 1 },
            "proposal": {
                "type": "object",
                "additionalProperties": false,
                "required": ["version", "goal", "tasks"],
                "properties": {
                    "version": { "const": 1 },
                    "goal": { "type": "string", "minLength": 1 },
                    "tasks": {
                        "type": "array",
                        "minItems": 1,
                        "items": { "type": "object" }
                    }
                }
            }
        }
    })
}

fn report_result_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["version", "attemptId", "inputHash", "candidatePath", "candidateHash", "evidencePaths", "summary"],
        "properties": {
            "version": { "const": 1 },
            "attemptId": { "type": "string", "minLength": 1 },
            "inputHash": { "type": "string", "minLength": 1 },
            "candidatePath": { "type": "string", "minLength": 1 },
            "candidateHash": { "type": "string", "minLength": 1 },
            "evidencePaths": { "type": "array", "items": { "type": "string", "minLength": 1 } },
            "summary": { "type": "string", "minLength": 1 }
        }
    })
}

fn submit_verdict_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["task", "attempt", "verdict", "context"],
        "properties": {
            "task": { "type": "string", "minLength": 1 },
            "attempt": { "type": "string", "minLength": 1 },
            "verdict": {
                "type": "object",
                "additionalProperties": false,
                "required": ["version", "subjectHash", "criteriaHash", "outcome", "evidenceIds", "findings"],
                "properties": {
                    "version": { "const": 1 },
                    "subjectHash": { "type": "string", "minLength": 1 },
                    "criteriaHash": { "type": "string", "minLength": 1 },
                    "outcome": { "type": "string", "enum": ["pass", "fail", "blocked"] },
                    "evidenceIds": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                    "findings": { "type": "string", "minLength": 1 }
                }
            },
            "context": {
                "type": "object",
                "additionalProperties": false,
                "required": ["environment", "checkRefs", "failedCriteria"],
                "properties": {
                    "verifierThread": { "type": "string" },
                    "environment": { "type": "string" },
                    "checkRefs": { "type": "array", "items": { "type": "string" } },
                    "failedCriteria": { "type": "array", "items": { "type": "string" } },
                    "verifierWroteTrackedSource": { "type": "boolean" },
                    "taintedEvidence": { "type": "array", "items": { "type": "string" } },
                    "sameSessionOverride": { "type": "boolean" }
                }
            }
        }
    })
}

fn record_handover_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["predecessor", "input", "claims", "artifacts", "nextStep"],
        "properties": {
            "version": { "const": 1 },
            "predecessor": { "type": "string", "minLength": 1 },
            "input": { "type": "string" },
            "claims": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "minLength": 1 },
                        "evidenceId": { "type": ["string", "null"] }
                    }
                }
            },
            "artifacts": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["path", "hash"],
                    "properties": {
                        "path": { "type": "string", "minLength": 1 },
                        "hash": { "type": "string", "minLength": 1 }
                    }
                }
            },
            "nextStep": { "type": "string", "minLength": 1 }
        }
    })
}

fn descriptor_for(name: &str) -> Option<McpToolDescriptor> {
    match name {
        "central_propose_plan" => Some(McpToolDescriptor {
            name: "central_propose_plan".to_string(),
            description: "Submit a pending plan proposal for user hash review and approval. Never activates the plan directly.".to_string(),
            input_schema: propose_plan_schema(),
        }),
        "central_report_result" => Some(McpToolDescriptor {
            name: "central_report_result".to_string(),
            description: "Seal and record the worker candidate result for this attempt, moving the task to awaiting verification.".to_string(),
            input_schema: report_result_schema(),
        }),
        "central_submit_verdict" => Some(McpToolDescriptor {
            name: "central_submit_verdict".to_string(),
            description: "Submit an independent verification verdict bound to the sealed candidate and criteria hashes.".to_string(),
            input_schema: submit_verdict_schema(),
        }),
        "central_record_handover" => Some(McpToolDescriptor {
            name: "central_record_handover".to_string(),
            description: "Record an evidence-checked handover observation for the current session attempt.".to_string(),
            input_schema: record_handover_schema(),
        }),
        _ => None,
    }
}

pub fn allowed_tool_names(role: &McpLeaseRole) -> Vec<&'static str> {
    match role {
        McpLeaseRole::LeaderDiscuss { .. } => Vec::new(),
        McpLeaseRole::LeaderPlan { .. } => vec!["central_propose_plan", "central_record_handover"],
        McpLeaseRole::Worker { .. } => vec!["central_report_result", "central_record_handover"],
        McpLeaseRole::Verifier { .. } => vec!["central_submit_verdict"],
    }
}

pub fn list_tools_for_role(role: &McpLeaseRole) -> Vec<McpToolDescriptor> {
    allowed_tool_names(role)
        .into_iter()
        .filter_map(descriptor_for)
        .collect()
}

pub async fn dispatch_tool(
    state: &AppState,
    lease: &LeaseSnapshot,
    name: &str,
    arguments: Value,
) -> CallToolResult {
    if !allowed_tool_names(&lease.role).contains(&name) {
        return CallToolResult::error_text(format!(
            "tool '{name}' is not permitted for the current lease role"
        ));
    }
    match name {
        "central_propose_plan" => propose_plan::handle(state, lease, arguments).await,
        "central_report_result" => report_result::handle(state, lease, arguments).await,
        "central_submit_verdict" => submit_verdict::handle(state, lease, arguments).await,
        "central_record_handover" => record_handover::handle(state, lease, arguments).await,
        _ => CallToolResult::error_text(format!("unknown tool '{name}'")),
    }
}
