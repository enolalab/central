pub mod attempts;
pub mod auth;
pub mod commands;
pub mod inbox;
pub mod integration;
pub mod meta;
pub mod origin;
pub mod runs;

pub mod artifacts;
pub mod chat;
pub mod clients;
pub mod drift;
pub mod events;
pub mod leader;
pub mod logs;
pub mod maintenance;
pub mod plans;
pub mod profiles;
pub mod recovery;
pub mod results;
pub mod sync;
pub mod tasks;
pub mod usage;
mod web;
mod web_fs;
mod web_providers;

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::middleware;
use axum::routing::{get, post, put};
use axum::Router;
use central_application::ports::{AgentGateway, Clock, IdSource, Store, SyncIntake};
use central_domain::Actor;
use tokio::sync::oneshot;

use crate::api::errors::{error_response, ApiError};

/// Maximum accepted command body: 1 MiB.
pub const MAX_COMMAND_BODY_BYTES: usize = 1024 * 1024;

/// Test-support fake-agent counters: `(sends, cancels)`.
pub type FakeCounts = Arc<dyn Fn() -> (usize, usize) + Send + Sync>;

#[derive(Clone)]
pub struct AppState {
    pub state_dir: PathBuf,
    pub store: Arc<dyn Store>,
    pub actor: Actor,
    pub token: String,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdSource>,
    pub agent: Arc<dyn AgentGateway>,
    /// Harness providers configured at boot, sorted (empty means none —
    /// the daemon defers dispatch with a capability error). Published on
    /// `GET /v1/meta`; never a capability the harness was not verified to
    /// support.
    pub providers: Vec<String>,
    /// Daemon-side sync intake (the CLI never writes queue files).
    pub sync_intake: Arc<dyn SyncIntake>,
    /// Content-addressed artifact blobs under the state directory.
    pub artifact_root: PathBuf,
    /// Byte store backing artifact content reads (hash-verified).
    pub artifacts: Arc<dyn central_application::ports::ArtifactStore>,
    /// This boot's instance id. Snapshots and cursors bind to it: a
    /// restart rotates it, and old-epoch cursors get `resync_required`
    /// instead of a silent resume.
    pub instance_epoch: String,
    /// Owner-configured browser origins (`origins.json`); empty denies
    /// every browser origin without affecting bearer clients.
    pub origins: Vec<String>,
    /// Memory-only secret vault shared by the answer endpoint and dispatch.
    /// Never persisted, never logged: a restart drops every reference.
    pub secrets: Arc<central_application::inbox::SecretVault>,
    pub fake_agent_enabled: bool,
    pub fake_counts: Option<FakeCounts>,
    pub shutdown: Arc<std::sync::Mutex<Option<oneshot::Sender<()>>>>,
    /// Wakes the daemon scan loop after an API write (periodic ticks still
    /// apply; see `crate::scan`). Never blocks request handling.
    pub scan_notify: Arc<tokio::sync::Notify>,
    /// Git workspace manager owned by the daemon: per-attempt worktrees,
    /// seals and integration live here. Shared with the scan loop so
    /// dispatches for synced repos get real worktrees.
    pub workspace: Arc<central_infrastructure::workspace::GitWorkspaceManager>,
    /// Loopback Streamable HTTP MCP host with scoped per-turn leases.
    pub mcp_host: Arc<crate::mcp::CentralMcpHost>,
    /// Read-only Git observer for external drift detection (None in isolated unit tests).
    pub world_observer: Option<Arc<dyn central_application::ports::WorldObserver>>,
    /// Urgent drift wake flag set on `SiblingPromotion` and `POST /v1/runs/{id}/sync`
    /// so `scan::drift_pass` bypasses the 5s `should_tick` gate.
    pub drift_urgent: Arc<std::sync::atomic::AtomicBool>,
}

pub fn router(state: AppState) -> Router {
    let mcp_routes = Router::new()
        .route(
            "/mcp/central",
            post(crate::mcp::handler::post_mcp)
                .delete(crate::mcp::handler::delete_mcp)
                .get(crate::mcp::handler::get_mcp)
                .layer(DefaultBodyLimit::max(
                    crate::mcp::guard::MAX_MCP_BODY_BYTES + 4096,
                )),
        )
        .with_state(state.clone());

    let api_routes = Router::new()
        .route("/healthz", get(healthz))
        .route("/", get(ui_not_built))
        .route("/app", get(web::index))
        .route("/app/assets/app.js", get(web::app_js))
        .route("/app/assets/app.css", get(web::app_css))
        .route("/app/models", get(web_providers::models))
        .route("/app/fs/browse", get(web_fs::browse))
        .route("/app/runs/{id}/leader-chat", post(chat::post_leader_chat))
        .route(
            "/app/runs/{id}/leader-workspace-access",
            get(chat::get_leader_workspace_access),
        )
        .route(
            "/app/runs/{id}/leader-preview/{attempt}",
            get(events::stream_leader_preview),
        )
        .route(
            "/app/provider-settings",
            get(web_providers::list).post(web_providers::save),
        )
        .route("/v1/meta", get(meta::get_meta))
        .route("/v1/openapi.json", get(meta::get_openapi))
        .route(
            "/v1/commands",
            post(commands::post_command).layer(DefaultBodyLimit::max(MAX_COMMAND_BODY_BYTES)),
        )
        .route("/v1/runs", get(runs::list_runs))
        .route("/v1/runs/{id}", get(runs::get_run))
        .route("/v1/runs/{id}/dispatch", post(commands::dispatch))
        .route("/v1/runs/{id}/tasks", get(tasks::list_tasks))
        .route("/v1/runs/{id}/tasks/{task}", get(tasks::get_task))
        .route("/v1/runs/{id}/attempts/{attempt}", get(tasks::get_attempt))
        .route("/v1/runs/{id}/plans", get(plans::list_plans))
        .route("/v1/runs/{id}/plans/{hash}", get(plans::get_plan))
        .route("/v1/runs/{id}/plans/diff", get(plans::diff_plans))
        .route("/v1/runs/{id}/events", get(events::list_events))
        .route("/v1/runs/{id}/events/stream", get(events::stream_events))
        .route(
            "/v1/runs/{id}/chat",
            get(chat::list_chat).post(chat::post_chat),
        )
        .route("/v1/runs/{id}/inbox", get(inbox::get_inbox))
        .route("/v1/runs/{id}/inbox/approve", post(inbox::post_approve))
        .route("/v1/runs/{id}/inbox/decline", post(inbox::post_decline))
        .route("/v1/runs/{id}/inbox/answer", post(inbox::post_answer))
        .route("/v1/runs/{id}/inbox/reconcile", post(inbox::post_reconcile))
        .route(
            "/v1/runs/{id}/attempts/{attempt_id}/reconcile",
            post(attempts::post_reconcile_attempt),
        )
        .route(
            "/v1/runs/{id}/attempts/{attempt}/results",
            post(results::post_results),
        )
        .route("/v1/runs/{id}/handover", post(results::post_handover))
        .route("/v1/runs/{id}/verdicts", post(results::post_verdicts))
        .route("/v1/runs/{id}/profile", post(profiles::post_run_profile))
        .route(
            "/v1/runs/{id}/leader/review",
            post(leader::post_leader_review),
        )
        .route(
            "/v1/runs/{id}/leader/finish",
            post(leader::post_leader_finish),
        )
        .route("/v1/runs/{id}/usage", get(usage::get_usage))
        .route("/v1/runs/{id}/usage/resolve", post(usage::post_resolve))
        .route(
            "/v1/runs/{id}/usage/reconcile",
            post(usage::post_reconcile_usage),
        )
        .route("/v1/runs/{id}/recovery", get(usage::get_recovery))
        .route("/v1/recovery", get(recovery::get_recovery_overview))
        .route("/v1/runs/{id}/artifacts", get(artifacts::list_artifacts))
        .route(
            "/v1/runs/{id}/artifacts/{artifact}",
            get(artifacts::get_artifact),
        )
        .route(
            "/v1/runs/{id}/artifacts/{artifact}/content",
            get(artifacts::get_artifact_content),
        )
        .route("/v1/runs/{id}/logs", get(logs::get_logs))
        .route("/v1/runs/{id}/sync", post(sync::post_sync))
        .route("/v1/runs/{id}/drift/check", post(drift::post_drift_check))
        .route("/v1/runs/{id}/drift-policy", put(drift::put_drift_policy))
        .route(
            "/v1/runs/{id}/attempts/{attempt}/restart",
            post(drift::post_attempt_restart),
        )
        .route(
            "/v1/runs/{id}/stale/{attempt}/reverify",
            post(drift::post_stale_reverify),
        )
        .route(
            "/v1/runs/{id}/stale/{attempt}/repair",
            post(drift::post_stale_repair),
        )
        .route(
            "/v1/runs/{id}/stale/{attempt}/discard",
            post(drift::post_stale_discard),
        )
        .route(
            "/v1/runs/{id}/integration/run",
            post(integration::post_integration_run),
        )
        .route(
            "/v1/profiles",
            get(profiles::list_profiles).post(profiles::create_profile),
        )
        .route("/v1/profiles/{id}", get(profiles::get_profile))
        .route(
            "/v1/clients",
            get(clients::list_clients).post(clients::create_client),
        )
        .route("/v1/clients/{id}/revoke", post(clients::revoke_client))
        .route("/v1/maintenance/export", post(maintenance::post_export))
        .route("/v1/maintenance/gc", post(maintenance::post_gc))
        .route("/v1/shutdown", post(commands::shutdown))
        .route("/v1/test/fake-sends", get(fake_sends))
        .fallback(outside_api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            origin::enforce_state,
        ))
        .with_state(state);

    Router::new().merge(mcp_routes).merge(api_routes)
}

async fn healthz(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "status": "ok",
        "fake_agent": state.fake_agent_enabled,
    }))
}

/// Test-support only: observable fake-agent counters. Without a fake
/// agent (every release build) this is a plain 404.
async fn fake_sends(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    auth::authenticate(&state, &headers).await?;
    match &state.fake_counts {
        Some(count) => {
            let (sends, cancels) = count();
            Ok(axum::Json(serde_json::json!({
                "sends": sends,
                "cancels": cancels,
            })))
        }
        None => Err(error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "fake agent is not enabled in this build",
        )),
    }
}

/// Unregistered paths return a stable JSON 404.
async fn outside_api() -> ApiError {
    error_response(
        StatusCode::NOT_FOUND,
        "not_found",
        "no such path; open /app for the workspace or /v1/openapi.json for the API",
    )
}

/// Preserve the legacy API root response. The browser workspace lives at /app.
async fn ui_not_built() -> ApiError {
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "capability_unavailable",
        "open /app for the local workspace or /v1/openapi.json for the API",
    )
}
