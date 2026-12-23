use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use crate::http::AppState;
use crate::mcp::guard::{enforce_mcp_request, MAX_MCP_BODY_BYTES};
use crate::mcp::protocol::{
    jsonrpc_err, jsonrpc_ok, negotiate_protocol_version, CallToolResult, JsonRpcRequest,
    JSONRPC_INTERNAL_ERROR, JSONRPC_INVALID_PARAMS, JSONRPC_INVALID_REQUEST,
    JSONRPC_METHOD_NOT_FOUND, JSONRPC_PARSE_ERROR,
};
use crate::mcp::tools;

fn json_response(status: StatusCode, body: Value, session_id: Option<&str>) -> Response {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(sid) = session_id {
        if let Ok(hv) = HeaderValue::from_str(sid) {
            builder = builder.header("Mcp-Session-Id", hv);
        }
    }
    builder
        .body(axum::body::Body::from(body.to_string()))
        .expect("mcp response builds")
}

fn empty_response(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .body(axum::body::Body::empty())
        .expect("empty mcp response builds")
}

pub async fn get_mcp(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let expected = state.mcp_host.expected_host();
    if let Err(resp) = enforce_mcp_request(&headers, expected.as_deref(), state.mcp_host.leases()) {
        return resp;
    }
    json_response(
        StatusCode::METHOD_NOT_ALLOWED,
        json!({
            "error": {
                "code": "method_not_allowed",
                "message": "SSE GET stream is not enabled; use POST /mcp/central"
            }
        }),
        None,
    )
}

pub async fn delete_mcp(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let expected = state.mcp_host.expected_host();
    let lease = match enforce_mcp_request(&headers, expected.as_deref(), state.mcp_host.leases()) {
        Ok(lease) => lease,
        Err(resp) => return resp,
    };
    let Some(sid) = headers
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
    else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "code": "validation_failed",
                    "message": "Mcp-Session-Id header is required on DELETE"
                }
            }),
            None,
        );
    };
    if !state.mcp_host.leases().delete_session(sid, &lease.lease_id) {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({
                "error": {
                    "code": "not_found",
                    "message": "unknown MCP session id"
                }
            }),
            None,
        );
    }
    empty_response(StatusCode::NO_CONTENT)
}

pub async fn post_mcp(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if body.len() > MAX_MCP_BODY_BYTES {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "error": {
                    "code": "payload_too_large",
                    "message": "MCP request exceeds 1 MiB limit"
                }
            }),
            None,
        );
    }

    let expected = state.mcp_host.expected_host();
    let lease = match enforce_mcp_request(&headers, expected.as_deref(), state.mcp_host.leases()) {
        Ok(lease) => lease,
        Err(resp) => return resp,
    };

    let req: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(error) => {
            let err = jsonrpc_err(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("parse error: {error}"),
            );
            return json_response(
                StatusCode::BAD_REQUEST,
                serde_json::to_value(err).unwrap_or(Value::Null),
                None,
            );
        }
    };

    if req.jsonrpc != "2.0" {
        let err = jsonrpc_err(
            req.id.unwrap_or(Value::Null),
            JSONRPC_INVALID_REQUEST,
            "jsonrpc must be '2.0'",
        );
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::to_value(err).unwrap_or(Value::Null),
            None,
        );
    }

    // Validate Mcp-Session-Id whenever present (except on `initialize`, which mints one).
    if req.method != "initialize" {
        if let Some(sid_hdr) = headers.get("mcp-session-id") {
            let Ok(sid) = sid_hdr.to_str() else {
                return json_response(
                    StatusCode::NOT_FOUND,
                    json!({
                        "error": {
                            "code": "not_found",
                            "message": "unknown MCP session id"
                        }
                    }),
                    None,
                );
            };
            if !state
                .mcp_host
                .leases()
                .validate_session(sid, &lease.lease_id)
            {
                return json_response(
                    StatusCode::NOT_FOUND,
                    json!({
                        "error": {
                            "code": "not_found",
                            "message": "unknown MCP session id"
                        }
                    }),
                    None,
                );
            }
        }
    }

    // Notifications (no `id` or `notifications/*`) get 202 Accepted per MCP Streamable HTTP.
    if req.id.is_none() || req.method.starts_with("notifications/") {
        return empty_response(StatusCode::ACCEPTED);
    }
    let id = req.id.unwrap_or(Value::Null);

    match req.method.as_str() {
        "initialize" => {
            let version = negotiate_protocol_version(req.params.as_ref());
            let Some(session_id) = state.mcp_host.leases().create_session(&lease.lease_id) else {
                let err = jsonrpc_err(id, JSONRPC_INTERNAL_ERROR, "lease disappeared");
                return json_response(
                    StatusCode::UNAUTHORIZED,
                    serde_json::to_value(err).unwrap_or(Value::Null),
                    None,
                );
            };
            let result = json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "central-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            });
            let resp = jsonrpc_ok(id, result);
            json_response(
                StatusCode::OK,
                serde_json::to_value(resp).unwrap_or(Value::Null),
                Some(&session_id),
            )
        }
        "ping" => {
            let resp = jsonrpc_ok(id, json!({}));
            json_response(
                StatusCode::OK,
                serde_json::to_value(resp).unwrap_or(Value::Null),
                None,
            )
        }
        "tools/list" => {
            let tools = tools::list_tools_for_role(&lease.role);
            let resp = jsonrpc_ok(id, json!({ "tools": tools }));
            json_response(
                StatusCode::OK,
                serde_json::to_value(resp).unwrap_or(Value::Null),
                None,
            )
        }
        "tools/call" => {
            let params = req.params.unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                let err = jsonrpc_err(id, JSONRPC_INVALID_PARAMS, "missing tool 'name'");
                return json_response(
                    StatusCode::OK,
                    serde_json::to_value(err).unwrap_or(Value::Null),
                    None,
                );
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if lease.attached_turn.is_none() {
                let result =
                    CallToolResult::error_text("Central bridge is not active for this turn");
                let resp = jsonrpc_ok(id, serde_json::to_value(result).unwrap_or(Value::Null));
                return json_response(
                    StatusCode::OK,
                    serde_json::to_value(resp).unwrap_or(Value::Null),
                    None,
                );
            }
            let _ = state.mcp_host.leases().increment_tool_call(&lease.lease_id);
            let call_result = tools::dispatch_tool(&state, &lease, name, arguments).await;
            let resp = jsonrpc_ok(id, serde_json::to_value(call_result).unwrap_or(Value::Null));
            json_response(
                StatusCode::OK,
                serde_json::to_value(resp).unwrap_or(Value::Null),
                None,
            )
        }
        other => {
            let err = jsonrpc_err(
                id,
                JSONRPC_METHOD_NOT_FOUND,
                format!("method not found: {other}"),
            );
            json_response(
                StatusCode::OK,
                serde_json::to_value(err).unwrap_or(Value::Null),
                None,
            )
        }
    }
}
