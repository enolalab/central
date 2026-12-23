//! Leader conversation: `GET /v1/runs/{id}/chat` and
//! `POST /v1/runs/{id}/chat`.
//!
//! Discussion only: posting stores one message through the budget and
//! pause gates and never approves a plan, answers inbox, dispatches
//! work or spends budget. Reading is open to every authenticated
//! caller; posting needs workflow rights.

use std::collections::HashMap;
use std::path::Path as FsPath;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use central_domain::RunId;
use serde::Deserialize;

use super::auth::{app_error_response, authenticate};
use super::AppState;
use crate::api::dto::{encode_cursor, parse_after, parse_limit};
use crate::api::errors::{error_response, ApiError};
use crate::api::read_models::project_chat_message;

#[derive(Deserialize)]
pub struct PostChatBody {
    pub body: String,
    #[serde(default)]
    pub intent: Option<String>,
    #[serde(default)]
    pub assume: bool,
}

pub async fn list_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate(&state, &headers).await?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw_id}"),
        )
    })?;
    let run_text = run_id.to_string();
    let after = parse_after(
        query.get("after").map(|text| text.as_str()),
        "chat",
        &run_text,
    )?;
    let limit = parse_limit(query.get("limit").map(|text| text.as_str()))?;
    let messages = state
        .store
        .chat_after(run_id, after, limit)
        .await
        .map_err(app_error_response)?;
    let items: Vec<serde_json::Value> = messages.iter().map(project_chat_message).collect();
    let next_cursor = items
        .last()
        .map(|last| encode_cursor("chat", &run_text, last["seq"].as_u64().unwrap_or(after)));
    Ok(Json(
        serde_json::json!({ "items": items, "next_cursor": next_cursor }),
    ))
}

pub async fn post_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    Json(body): Json<PostChatBody>,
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
    let author = auth.client_id.as_deref().unwrap_or("owner");
    let message = central_application::conversation::post_message(
        &*state.store,
        &*state.clock,
        run_id,
        author,
        &body.body,
    )
    .await
    .map_err(app_error_response)?;
    Ok(Json(project_chat_message(&message)))
}

/// Submit a user message and queue a durable leader turn for the web
/// conversation. The CLI's notes-only chat endpoint keeps its contract.
pub async fn post_leader_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    Json(body): Json<PostChatBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    auth.require_control()?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            "invalid run id",
        )
    })?;
    let snapshot = state
        .store
        .load(run_id)
        .await
        .map_err(app_error_response)?
        .ok_or_else(|| error_response(StatusCode::NOT_FOUND, "not_found", "run not found"))?;
    let profile = snapshot.leader_profile.ok_or_else(|| {
        error_response(
            StatusCode::CONFLICT,
            "conflict",
            "choose a leader model first",
        )
    })?;
    let record = state
        .store
        .get_profile(&profile.to_string())
        .await
        .map_err(app_error_response)?
        .ok_or_else(|| {
            error_response(
                StatusCode::CONFLICT,
                "conflict",
                "leader profile is missing",
            )
        })?;
    if super::profiles::capability_for(&state, &record).await["status"] != "supported" {
        return Err(error_response(
            StatusCode::CONFLICT,
            "conflict",
            "leader model is not available",
        ));
    }
    let intent = match body.intent.as_deref() {
        None | Some("discuss") => central_domain::DiscussionIntent::Discuss,
        Some("plan") => central_domain::DiscussionIntent::Plan,
        Some("revise") => central_domain::DiscussionIntent::Revise,
        Some(other) => {
            return Err(error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_failed",
                format!("invalid intent: {other}"),
            ))
        }
    };
    let message = body.body.trim().to_owned();
    // Local project metadata is collected for the owner. Control clients
    // still get the run's stored path in the prompt.
    let (local_checkout, entries) = if auth.is_owner() {
        let repository = snapshot.repository.clone();
        tokio::task::spawn_blocking(move || workspace_entries(FsPath::new(&repository)))
            .await
            .unwrap_or_default()
    } else {
        (false, Vec::new())
    };
    let (has_workspace, inspect_reason) =
        resolve_leader_workspace_access(&state, local_checkout, &record).await;
    let input = central_application::discussion::prompt(
        &snapshot,
        &message,
        &entries,
        has_workspace,
        inspect_reason,
        intent,
        body.assume,
    )
    .map_err(app_error_response)?;
    let attempt = state.ids.next_attempt_id();
    let runtime = central_application::Runtime::new(
        state.store.clone(),
        state.clock.clone(),
        state.ids.clone(),
        state.agent.clone(),
        run_id,
    );
    let receipt = runtime
        .execute(
            auth.actor,
            central_domain::CommandEnvelope {
                id: state.ids.next_command_id(),
                expected_revision: Some(snapshot.revision),
                command: central_domain::Command::QueueLeaderDiscussion {
                    attempt,
                    workspace_read_only: false,
                    intent,
                    message,
                    input,
                },
            },
        )
        .await
        .map_err(app_error_response)?;
    state.scan_notify.notify_one();
    Ok(Json(
        serde_json::json!({"receipt": receipt, "attempt_id": attempt}),
    ))
}

/// Expected workspace attachment for the next leader turn: attached directly
/// when the workspace is a local directory and the bound leader's provider
/// is available. Tool and network permissions are managed by the harness.
pub fn leader_workspace_access(
    local_workspace: bool,
    provider_supported: bool,
) -> (bool, Option<&'static str>) {
    if local_workspace && provider_supported {
        (true, None)
    } else if !local_workspace {
        (false, Some("workspace không phải thư mục local"))
    } else {
        (false, Some("leader model hiện tại chưa khả dụng"))
    }
}

async fn resolve_leader_workspace_access(
    state: &AppState,
    local_workspace: bool,
    record: &central_application::ports::store::UserProfileRecord,
) -> (bool, Option<&'static str>) {
    if !local_workspace {
        return leader_workspace_access(false, false);
    }
    let profile = super::profiles::resolved_profile_from_record(record);
    let supported = state
        .agent
        .capabilities(&profile)
        .await
        .is_ok_and(|caps| caps.provider == record.provider);
    leader_workspace_access(true, supported)
}

/// Expected code-reading permission for the next leader turn, served to
/// the web chat header (`GET /app/runs/{id}/leader-workspace-access`).
/// Always 200 for an existing run; without a bound leader the session
/// simply cannot read yet.
pub async fn get_leader_workspace_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let run_id = raw_id.parse::<RunId>().map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            format!("invalid run id: {raw_id}"),
        )
    })?;
    let snapshot = state
        .store
        .load(run_id)
        .await
        .map_err(app_error_response)?
        .ok_or_else(|| error_response(StatusCode::NOT_FOUND, "not_found", "run not found"))?;
    let (readable, reason) = match snapshot.leader_profile.as_ref() {
        None => (false, Some("chưa chọn leader")),
        Some(profile) => {
            let record = state
                .store
                .get_profile(&profile.to_string())
                .await
                .map_err(app_error_response)?
                .ok_or_else(|| {
                    error_response(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "leader profile is missing",
                    )
                })?;
            let local_checkout = if auth.is_owner() {
                let repository = snapshot.repository.clone();
                tokio::task::spawn_blocking(move || workspace_entries(FsPath::new(&repository)).0)
                    .await
                    .unwrap_or_default()
            } else {
                false
            };
            resolve_leader_workspace_access(&state, local_checkout, &record).await
        }
    };
    Ok(Json(serde_json::json!({
        "readable": readable,
        "reason": reason,
    })))
}

fn workspace_entries(root: &FsPath) -> (bool, Vec<String>) {
    // Leader runs directly on any existing absolute local workspace directory;
    // tool/network permissions are owned by the harness.
    if !root.is_absolute() || !root.is_dir() {
        return (false, Vec::new());
    }
    let Ok(directory) = std::fs::read_dir(root) else {
        return (false, Vec::new());
    };
    let mut entries = Vec::new();
    for entry in directory.take(128).flatten() {
        let Ok(mut name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || name.chars().any(char::is_control) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            name.push('/');
        } else if !kind.is_file() {
            continue;
        }
        entries.push(name);
        if entries.len() == 64 {
            break;
        }
    }
    entries.sort_unstable();
    (true, entries)
}

#[cfg(test)]
mod tests {
    use super::leader_workspace_access;

    #[test]
    fn local_workspace_with_supported_provider_is_accessible() {
        let (readable, reason) = leader_workspace_access(true, true);
        assert!(readable);
        assert_eq!(reason, None);
    }

    #[test]
    fn unavailable_provider_is_not_accessible_with_reason() {
        let (readable, reason) = leader_workspace_access(true, false);
        assert!(!readable);
        assert_eq!(reason, Some("leader model hiện tại chưa khả dụng"));
    }

    #[test]
    fn non_local_workspace_is_not_accessible_with_reason() {
        let (readable, reason) = leader_workspace_access(false, true);
        assert!(!readable);
        assert_eq!(reason, Some("workspace không phải thư mục local"));
    }
}
