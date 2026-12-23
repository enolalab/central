#[path = "common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};

use central_application::ports::{McpBridgeHost, McpLeaseRole};
use central_domain::{Actor, ActorId, AttemptId, RunId, TaskId};
use central_infrastructure::storage::DuckDbStore;
use central_server::http::{router, AppState};
use central_server::mcp::CentralMcpHost;
use serde_json::{json, Value};

fn build_test_app(
    dir: &std::path::Path,
) -> (String, Arc<CentralMcpHost>, tokio::task::JoinHandle<()>) {
    let db_path = dir.join("central.duckdb");
    let store = Arc::new(DuckDbStore::open(&db_path).expect("open store"));
    let artifact_root = dir.join("artifacts");
    let artifacts = Arc::new(
        central_infrastructure::artifacts::FilesystemArtifactStore::open(&artifact_root)
            .expect("artifact store"),
    );
    let workspace = Arc::new(
        central_infrastructure::workspace::GitWorkspaceManager::open(dir)
            .expect("workspace manager"),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind std listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let listener = tokio::net::TcpListener::from_std(listener).expect("tokio listener");

    let mcp_host = Arc::new(CentralMcpHost::new(addr));
    let state = AppState {
        state_dir: dir.to_path_buf(),
        store,
        actor: Actor::user(ActorId::from_u128(1)),
        token: "owner-token-for-test".to_string(),
        clock: Arc::new(central_server::bootstrap::SystemClock),
        ids: Arc::new(central_server::bootstrap::UuidIds),
        agent: Arc::new(central_server::bootstrap::UnavailableGateway),
        providers: vec![],
        sync_intake: Arc::new(central_infrastructure::workspace::DaemonSyncIntake::new(
            dir.to_path_buf(),
        )),
        artifact_root,
        artifacts,
        instance_epoch: "test-epoch".to_string(),
        origins: vec![
            format!("http://{addr}"),
            "http://localhost:3000".to_string(),
        ],
        secrets: Arc::new(central_application::inbox::SecretVault::new()),
        fake_agent_enabled: false,
        fake_counts: None,
        shutdown: Arc::new(Mutex::new(None)),
        scan_notify: Arc::new(tokio::sync::Notify::new()),
        workspace,
        mcp_host: Arc::clone(&mcp_host),
        world_observer: None,
        drift_urgent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    (addr.to_string(), mcp_host, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_guard_enforces_origin_host_bearer_session_and_turn_attachment() {
    let dir = common::state_dir("mcp-guard");
    let (addr, mcp_host, server_task) = build_test_app(&dir);

    let lease = mcp_host
        .mint_lease(McpLeaseRole::Worker {
            run_id: RunId::from_u128(10),
            attempt_id: AttemptId::from_u128(20),
        })
        .expect("mint lease");

    // 1. Any Origin header is 403, even if allowlisted for /v1 API.
    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
        &[("Origin", "http://localhost:3000")],
    );
    assert_eq!(status, 403, "origin header must be rejected with 403");

    // 2. Host header != bound 127.0.0.1:<port> is 403.
    let raw_req = format!(
        "POST /mcp/central HTTP/1.1\r\nhost: evil.local:1234\r\nauthorization: Bearer {}\r\ncontent-type: application/json\r\ncontent-length: 46\r\nconnection: close\r\n\r\n{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}}",
        lease.endpoint.bearer_token
    );
    let mut stream = std::net::TcpStream::connect(&addr).expect("connect");
    use std::io::{Read, Write};
    stream.write_all(raw_req.as_bytes()).expect("write");
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    let evil_status: u16 = buf
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    assert_eq!(evil_status, 403, "non-loopback Host must be 403: {buf}");

    // 3. Missing or wrong Authorization is 401.
    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        None,
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
        &[],
    );
    assert_eq!(status, 401, "missing token must be 401");

    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some("wrong-token"),
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
        &[],
    );
    assert_eq!(status, 401, "wrong token must be 401");

    // 4. initialize mints Mcp-Session-Id.
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test-client", "version": "1.0" }
        }
    })
    .to_string();
    let (status, head, body) = common::http_full(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(&init_body),
        &[],
    );
    assert_eq!(status, 200, "initialize failed: {body}");
    let session_id = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("mcp-session-id")
                .then(|| v.trim().to_string())
        })
        .expect("Mcp-Session-Id header returned");
    let init_json: Value = serde_json::from_str(&body).expect("init json");
    assert_eq!(init_json["result"]["protocolVersion"], "2025-03-26");

    // 5. Unknown Mcp-Session-Id is 404.
    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#),
        &[("Mcp-Session-Id", "unknown-session-id")],
    );
    assert_eq!(status, 404, "unknown session id must return 404");

    // 6. Unattached lease -> tools/call returns isError: true ("Central bridge is not active for this turn").
    let call_body = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "central_report_result",
            "arguments": {}
        }
    })
    .to_string();
    let (status, body) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(&call_body),
        &[("Mcp-Session-Id", &session_id)],
    );
    assert_eq!(status, 200);
    let call_json: Value = serde_json::from_str(&body).expect("call json");
    assert_eq!(call_json["result"]["isError"], true);
    assert!(call_json["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Central bridge is not active for this turn"));

    // 7. Attach turn then detach turn -> inactive again after detach.
    mcp_host.attach_turn(&lease.lease_id, "turn-1");
    let (status, body) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#),
        &[("Mcp-Session-Id", &session_id)],
    );
    assert_eq!(status, 200);
    let list_json: Value = serde_json::from_str(&body).expect("list json");
    let tool_names: Vec<&str> = list_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec!["central_report_result", "central_record_handover"]
    );

    mcp_host.detach_turn(&lease.lease_id, "turn-1");
    let (status, body) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(&call_body),
        &[("Mcp-Session-Id", &session_id)],
    );
    assert_eq!(status, 200);
    let call_after_detach: Value = serde_json::from_str(&body).expect("call json");
    assert_eq!(call_after_detach["result"]["isError"], true);

    // 8. DELETE closes session -> 404 afterwards.
    let (status, _) = common::http(
        "DELETE",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        None,
        &[("Mcp-Session-Id", &session_id)],
    );
    assert_eq!(status, 204);
    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#),
        &[("Mcp-Session-Id", &session_id)],
    );
    assert_eq!(status, 404);

    // 9. Revoked lease -> 401.
    mcp_host.revoke_lease(&lease.lease_id);
    let (status, _) = common::http(
        "POST",
        &addr,
        "/mcp/central",
        Some(&lease.endpoint.bearer_token),
        Some(r#"{"jsonrpc":"2.0","id":6,"method":"tools/list"}"#),
        &[],
    );
    assert_eq!(status, 401, "revoked lease must be 401");

    server_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_tools_list_is_scoped_per_role() {
    let dir = common::state_dir("mcp-role-list");
    let (addr, mcp_host, server_task) = build_test_app(&dir);

    let cases: Vec<(McpLeaseRole, Vec<&str>)> = vec![
        (
            McpLeaseRole::LeaderDiscuss {
                run_id: RunId::from_u128(1),
                turn_seq: 1,
                allow_consult: false,
            },
            vec![],
        ),
        (
            McpLeaseRole::LeaderPlan {
                run_id: RunId::from_u128(1),
                turn_seq: 2,
                revise: false,
                allow_consult: false,
            },
            vec!["central_propose_plan", "central_record_handover"],
        ),
        (
            McpLeaseRole::Worker {
                run_id: RunId::from_u128(1),
                attempt_id: AttemptId::from_u128(2),
            },
            vec!["central_report_result", "central_record_handover"],
        ),
        (
            McpLeaseRole::Verifier {
                run_id: RunId::from_u128(1),
                task_id: TaskId::from_u128(3),
                attempt_id: AttemptId::from_u128(2),
                worker_thread: "worker-thread-1".to_string(),
            },
            vec!["central_submit_verdict"],
        ),
    ];

    for (role, expected) in cases {
        let lease = mcp_host.mint_lease(role).expect("mint");
        let (status, body) = common::http(
            "POST",
            &addr,
            "/mcp/central",
            Some(&lease.endpoint.bearer_token),
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
            &[],
        );
        assert_eq!(status, 200, "tools/list failed: {body}");
        let json: Value = serde_json::from_str(&body).expect("json");
        let names: Vec<&str> = json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, expected);
    }

    server_task.abort();
}
