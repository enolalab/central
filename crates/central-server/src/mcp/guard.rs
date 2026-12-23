use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;

use super::leases::{LeaseBook, LeaseSnapshot};

pub const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;

fn error_json(status: StatusCode, code: &str, message: &str) -> Response {
    let payload = serde_json::json!({
        "error": {
            "code": code,
            "message": message,
        }
    });
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .expect("guard response builds")
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn valid_loopback_host(host: &str, expected_host: Option<&str>) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(expected) = expected_host else {
        return false;
    };
    trimmed.eq_ignore_ascii_case(expected)
}

pub fn enforce_mcp_request(
    headers: &HeaderMap,
    expected_host: Option<&str>,
    leases: &LeaseBook,
) -> Result<LeaseSnapshot, Response> {
    // Never permit browser-originated requests on the internal MCP bridge,
    // even from allowlisted web UI origins (CSRF / DNS-rebinding defense).
    if headers.contains_key(header::ORIGIN) {
        return Err(error_json(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Origin header is not allowed on /mcp/central",
        ));
    }

    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return Err(error_json(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Host header is required on /mcp/central",
        ));
    };

    if !valid_loopback_host(host, expected_host) {
        return Err(error_json(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Host header does not match bound loopback address",
        ));
    }

    let Some(token) = extract_bearer(headers) else {
        return Err(error_json(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "missing bearer token for MCP lease",
        ));
    };

    leases.authenticate_token(token).ok_or_else(|| {
        error_json(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "invalid or revoked MCP lease token",
        )
    })
}
