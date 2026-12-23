//! Release-security tests: bundled web workspace, no fake runtime without
//! the test flag, owner-only shutdown, and token/Origin rules at the
//! release boundary. Wire-level against the real daemon binary.

#[path = "common/mod.rs"]
mod common;

use common::*;

const EXPECTED_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";

fn header_value<'a>(raw_head: &'a str, name: &str) -> Option<&'a str> {
    raw_head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then_some(value.trim())
    })
}

#[test]
fn provider_settings_are_owner_only_and_preserve_existing_configuration() {
    let dir = state_dir("sec-provider-settings");
    let path = dir.join("muse.json");
    let original = serde_json::json!({
        "binary": env!("CARGO_BIN_EXE_central-server"),
        "cli_version": "1.4.25",
        "surveyed_models": ["original"],
        "serve_args": ["serve"],
    });
    std::fs::write(&path, original.to_string()).expect("write fixture config");
    std::fs::write(
        dir.join("model-catalog.json"),
        r#"{"muse":["original","catalog-only"],"codex":["listed-but-not-configured"]}"#,
    )
    .expect("write catalog fixture");
    let server = start_server_in(&dir, false);
    let owner = server.token();
    let controller = client_token(&issue_client(&server, "controller", "control"));
    let endpoint = "/app/provider-settings";
    let (status, _) = http("GET", &server.addr, "/app/models", None, None, &[]);
    assert_eq!(status, 401);
    let live_models = || {
        let (status, body) = http(
            "GET",
            &server.addr,
            "/app/models",
            Some(&controller),
            None,
            &[],
        );
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    let active = live_models();
    assert_eq!(
        active["items"],
        serde_json::json!([
            { "provider": "muse", "models": ["catalog-only", "original"], "discovered": ["catalog-only", "original"] },
            { "provider": "codex", "models": [], "discovered": ["listed-but-not-configured"] },
        ])
    );
    let (status, body) = http("GET", &server.addr, endpoint, Some(&owner), None, &[]);
    assert_eq!(status, 200, "{body}");
    let list: serde_json::Value = serde_json::from_str(&body).expect("settings JSON");
    let muse = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["provider"] == "muse")
        .unwrap();
    let mut update = serde_json::json!({
        "provider": "muse",
        "cli_version": "1.4.25",
        "models": ["model-a", "model-b", "model-a"],
        "enable_catalog_models": false,
        "revision": muse["revision"],
    });
    let post = |token: &str, payload: &serde_json::Value| {
        http(
            "POST",
            &server.addr,
            endpoint,
            Some(token),
            Some(&payload.to_string()),
            &[],
        )
    };
    assert_eq!(post(&controller, &update).0, 403);
    update["cli_version"] = serde_json::json!("999.0.0");
    assert_eq!(post(&owner, &update).0, 400);
    update["cli_version"] = serde_json::json!("1.4.25");
    let (status, response) = post(&owner, &update);
    assert_eq!(status, 200, "{response}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["restart_required"],
        true
    );
    let current: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(current["binary"], original["binary"]);
    assert_eq!(current["serve_args"], original["serve_args"]);
    assert_eq!(current["enable_catalog_models"], false);
    assert_eq!(
        current["surveyed_models"],
        serde_json::json!(["model-a", "model-b"])
    );
    assert_eq!(post(&owner, &update).0, 409);
    assert_eq!(live_models(), active, "staged settings require a restart");
    drop(server);
    let restarted = start_server_in(&dir, false);
    let (status, body) = http(
        "GET",
        &restarted.addr,
        "/app/models",
        Some(&restarted.token()),
        None,
        &[],
    );
    assert_eq!(status, 200, "{body}");
    let catalog: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        catalog["items"][0]["models"],
        serde_json::json!(["model-a", "model-b"])
    );
    assert_eq!(
        catalog["items"][0]["discovered"],
        serde_json::json!(["catalog-only", "original"])
    );
}

#[test]
fn release_serves_workspace_but_keeps_api_authenticated() {
    let dir = state_dir("sec-release");
    let server = start_server_in(&dir, false);
    let token = server.token();
    for path in ["/ui", "/ui/index.html", "/static/app.js"] {
        let (status, body) = http("GET", &server.addr, path, Some(&token), None, &[]);
        assert_eq!(status, 404, "unregistered path {path}: {body}");
    }
    let (status, head, body) = http_full("GET", &server.addr, "/app", None, None, &[]);
    assert_eq!(status, 200, "workspace entry point: {body}");
    assert!(body.contains("/app/assets/app.js"));
    assert!(body.contains("/app/assets/app.css"));
    assert_eq!(
        header_value(&head, "content-security-policy"),
        Some(EXPECTED_CSP),
        "index CSP header mismatch: {head}"
    );
    assert_eq!(
        header_value(&head, "cache-control"),
        Some("no-store"),
        "index cache-control mismatch: {head}"
    );
    assert_eq!(
        header_value(&head, "referrer-policy"),
        Some("no-referrer"),
        "index referrer-policy mismatch: {head}"
    );
    for legacy in [
        "/app/office.svg",
        "/app/workspace.js",
        "/app/workspace.css",
        "/app/design.css",
        "/app/vendor/marked.js",
        "/app/vendor/purify.js",
    ] {
        let (status, body) = http("GET", &server.addr, legacy, None, None, &[]);
        assert_eq!(status, 404, "legacy asset {legacy} should be removed: {body}");
    }
    let origin = format!("http://{}", server.addr);
    let headers = [("Origin", origin.as_str())];
    let (status, _) = http("GET", &server.addr, "/v1/runs", None, None, &headers);
    assert_eq!(
        status, 401,
        "the workspace origin does not grant API access"
    );
    let (status, _) = http(
        "GET",
        &server.addr,
        "/v1/runs",
        Some(&token),
        None,
        &headers,
    );
    assert_eq!(status, 200, "the workspace can use its bearer credential");
    // Preserve the legacy API root response for existing clients.
    let (status, body) = http("GET", &server.addr, "/", Some(&token), None, &[]);
    assert_eq!(status, 503, "root {body}");
    let value: serde_json::Value = serde_json::from_str(&body).expect("503 json");
    assert_eq!(
        value["error"]["code"], "capability_unavailable",
        "code: {value}"
    );
    // Without --fake-agent the fake counters are a plain 404: a
    // release build can never serve fake agent output.
    let (status, body) = http(
        "GET",
        &server.addr,
        "/v1/test/fake-sends",
        Some(&token),
        None,
        &[],
    );
    assert_eq!(status, 404, "no fake runtime: {body}");
    // With the flag the counters exist (test builds only).
    let dir2 = state_dir("sec-fake");
    let fake = start_server_in(&dir2, true);
    let (status, _) = http(
        "GET",
        &fake.addr,
        "/v1/test/fake-sends",
        Some(&fake.token()),
        None,
        &[],
    );
    assert_eq!(status, 200, "flagged build serves counters");
}

#[test]
fn shutdown_is_owner_only() {
    let dir = state_dir("sec-shutdown");
    let server = start_server(&dir);
    let issued = issue_client(&server, "operator", "control");
    let control = client_token(&issued);
    let (status, _) = http(
        "POST",
        &server.addr,
        "/v1/shutdown",
        Some(&control),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 403, "control cannot shut down");
    let (status, _) = http("POST", &server.addr, "/v1/shutdown", None, Some("{}"), &[]);
    assert_eq!(status, 401, "anonymous cannot shut down");
}

#[test]
fn bundled_web_assets_are_served_with_csp_and_referenced_by_index() {
    let dir = state_dir("sec-bundled-web");
    let server = start_server_in(&dir, false);
    let (status, _, index) = http_full("GET", &server.addr, "/app", None, None, &[]);
    assert_eq!(status, 200, "workspace entry point: {index}");
    assert!(
        index.contains("/app/assets/app.js"),
        "index references bundled app.js"
    );
    assert!(
        index.contains("/app/assets/app.css"),
        "index references bundled app.css"
    );
    for (path, content_type, marker) in [
        ("/app/assets/app.js", "text/javascript", Some("DOMPurify")),
        ("/app/assets/app.css", "text/css", None),
    ] {
        let (status, head, body) = http_full("GET", &server.addr, path, None, None, &[]);
        assert_eq!(status, 200, "bundled asset {path}: {body}");
        assert!(
            header_value(&head, "content-type")
                .is_some_and(|v| v.to_ascii_lowercase().starts_with(content_type)),
            "bundled asset {path} content-type: {head}"
        );
        let csp = header_value(&head, "content-security-policy");
        assert_eq!(
            csp,
            Some(EXPECTED_CSP),
            "bundled asset {path} CSP header: {head}"
        );
        assert!(
            !csp.unwrap().contains("'unsafe-inline'"),
            "bundled asset {path} CSP forbids unsafe-inline: {head}"
        );
        assert_eq!(
            header_value(&head, "x-content-type-options"),
            Some("nosniff"),
            "bundled asset {path} nosniff: {head}"
        );
        assert!(body.len() > 1000, "bundled asset {path} body too small");
        if let Some(marker) = marker {
            assert!(
                body.contains(marker),
                "bundled asset {path} should contain {marker}"
            );
        }
    }
}

#[test]
fn healthz_stays_minimal() {
    let dir = state_dir("sec-health");
    let server = start_server(&dir);
    let (status, body) = http("GET", &server.addr, "/healthz", None, None, &[]);
    assert_eq!(status, 200, "health: {body}");
    let lowered = body.to_lowercase();
    assert!(!lowered.contains("token"), "health leaks token: {body}");
    assert!(!lowered.contains("secret"), "health leaks secret: {body}");
}

#[test]
fn agy_provider_settings_and_model_efforts_are_served() {
    let dir = state_dir("sec-agy-provider");
    let config = serde_json::json!({
        "binary": env!("CARGO_BIN_EXE_central-server"),
        "cli_version": "1.6.2",
        "surveyed_models": ["gemini-4-neon"],
        "sandbox": false,
    });
    std::fs::write(dir.join("agy.json"), config.to_string()).expect("write agy.json");
    std::fs::write(
        dir.join("model-catalog.json"),
        r#"{"agy":["gemini-4-neon","gemini-pro-orchestrator-neon"]}"#,
    )
    .expect("write catalog");
    std::fs::write(
        dir.join("agy-model-efforts.json"),
        r#"{"gemini-4-neon":{"values":["low","high"],"default":"high"},"gemini-pro-orchestrator-neon":{"values":[],"default":null}}"#,
    )
    .expect("write agy efforts");

    let server = start_server_in(&dir, false);
    let owner = server.token();

    let (status, body) = http("GET", &server.addr, "/app/models", Some(&owner), None, &[]);
    assert_eq!(status, 200, "{body}");
    let models: serde_json::Value = serde_json::from_str(&body).unwrap();
    let agy_models = models["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["provider"] == "agy")
        .expect("agy models item");
    assert_eq!(
        agy_models["models"],
        serde_json::json!(["gemini-4-neon", "gemini-pro-orchestrator-neon"])
    );
    assert_eq!(
        agy_models["reasoning_efforts"]["gemini-4-neon"]["values"],
        serde_json::json!(["low", "high"])
    );
    assert_eq!(
        agy_models["reasoning_efforts"]["gemini-pro-orchestrator-neon"]["values"],
        serde_json::json!([])
    );

    let (status, body) = http(
        "GET",
        &server.addr,
        "/app/provider-settings",
        Some(&owner),
        None,
        &[],
    );
    assert_eq!(status, 200, "{body}");
    let list: serde_json::Value = serde_json::from_str(&body).unwrap();
    let agy = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["provider"] == "agy")
        .expect("agy provider setting");
    assert_eq!(agy["active"], true);
    assert_eq!(agy["cli_version"], "1.6.2");

    let bad = serde_json::json!({
        "provider": "agy",
        "cli_version": "999.0.0",
        "models": ["gemini-4-neon"],
        "revision": agy["revision"],
    });
    let (status, _) = http(
        "POST",
        &server.addr,
        "/app/provider-settings",
        Some(&owner),
        Some(&bad.to_string()),
        &[],
    );
    assert_eq!(status, 400);

    let good = serde_json::json!({
        "provider": "agy",
        "cli_version": "1.6.2",
        "models": ["gemini-4-neon", "gemini-4-hydrogen"],
        "enable_catalog_models": false,
        "revision": agy["revision"],
    });
    let (status, resp) = http(
        "POST",
        &server.addr,
        "/app/provider-settings",
        Some(&owner),
        Some(&good.to_string()),
        &[],
    );
    assert_eq!(status, 200, "{resp}");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("agy.json")).unwrap()).unwrap();
    assert_eq!(saved["sandbox"], false);
    assert_eq!(saved["enable_catalog_models"], false);
    assert_eq!(
        saved["surveyed_models"],
        serde_json::json!(["gemini-4-neon", "gemini-4-hydrogen"])
    );
}

#[test]
fn fs_browse_is_owner_only_and_detects_git_repos() {
    let dir = state_dir("sec-fs-browse");
    let browse_root = dir.join("browse-root");
    let repo_dir = browse_root.join("my-git-repo");
    let plain_dir = browse_root.join("plain-folder");
    std::fs::create_dir_all(repo_dir.join(".git")).expect("create git dir");
    std::fs::create_dir_all(&plain_dir).expect("create plain dir");

    let server = start_server_in(&dir, false);
    let owner = server.token();

    let encoded_root = browse_root.to_string_lossy().to_string();
    let path_q = format!("/app/fs/browse?path={encoded_root}");

    let (status, _) = http("GET", &server.addr, &path_q, None, None, &[]);
    assert_eq!(status, 401, "missing token must be rejected");
    let (status, _) = http("GET", &server.addr, &path_q, Some("wrong-token"), None, &[]);
    assert_eq!(status, 401, "invalid token must be rejected");

    let (status, body) = http("GET", &server.addr, &path_q, Some(&owner), None, &[]);
    assert_eq!(status, 200, "owner browse: {body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    let entries = parsed["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["name"], "my-git-repo");
    assert_eq!(entries[0]["is_git"], true);
    assert_eq!(entries[1]["name"], "plain-folder");
    assert_eq!(entries[1]["is_git"], false);
}
