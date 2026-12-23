//! Daemon/API restart-barrier tests. Every run goes through the real
//! HTTP API of a spawned `central-server` binary (built with the
//! `test-support` feature so the fake agent is available); no test
//! edits the database to fake runtime behavior.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use central_domain::{plan_hash, PlanDocumentV1};

#[allow(non_upper_case_globals)]
const AlreadyRunning: i32 = 3;

static COUNTER: AtomicU64 = AtomicU64::new(0);

// ---------- process / http helpers ----------

fn state_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "central-local-runtime-{}-{name}-{n}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create state dir");
    dir
}

struct Server {
    child: Child,
    dir: PathBuf,
    addr: String,
}

impl Server {
    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.join("daemon.token"))
            .expect("read token")
            .trim()
            .to_string()
    }

    fn owner_actor(&self) -> String {
        let info: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(self.dir.join("server.json")).expect("server.json"),
        )
        .expect("parse server.json");
        info["actor_id"].as_str().expect("actor_id").to_string()
    }

    fn fake_sends(&self) -> u64 {
        let (status, body) = http(
            "GET",
            &self.addr,
            "/v1/test/fake-sends",
            Some(&self.token()),
            None,
        );
        assert_eq!(status, 200, "fake-sends: {body}");
        let value: serde_json::Value = serde_json::from_str(&body).expect("fake json");
        value["sends"].as_u64().expect("sends")
    }

    fn crash(&mut self) {
        // Hard kill: simulates a crash, no graceful shutdown path runs.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_server_with_listen(dir: &std::path::Path, listen: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_central-server"));
    cmd.args([
        "--state-dir",
        dir.to_str().expect("utf8 dir"),
        "--listen",
        listen,
        "--fake-agent",
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    // The daemon scan loop is disabled here so these command-path tests
    // stay deterministic: no background tick may queue or dispatch between
    // the explicit calls below. Scan timing is covered by
    // `workflow_recovery` plus the script gate, not by exact event counts.
    cmd.env("CENTRAL_SCAN_MS", "0");
    cmd
}

fn spawn_server(dir: &std::path::Path) -> Command {
    spawn_server_with_listen(dir, "127.0.0.1:0")
}

fn start_server(dir: &std::path::Path) -> Server {
    let mut child = spawn_server(dir).spawn().expect("spawn server");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("server exited early with {status} in {}", dir.display());
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("server.json")) {
            if let Ok(info) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(addr) = info["addr"].as_str() {
                    let (status, _) = http("GET", addr, "/healthz", None, None);
                    if status == 200 {
                        return Server {
                            child,
                            dir: dir.to_path_buf(),
                            addr: addr.to_string(),
                        };
                    }
                }
            }
        }
        assert!(Instant::now() < deadline, "server did not become healthy");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn http(
    method: &str,
    addr: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let Ok(mut stream) = TcpStream::connect(addr) else {
        return (0, String::new());
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut request = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("authorization: Bearer {token}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!(
            "content-type: application/json\r\ncontent-length: {}\r\n",
            body.len()
        ));
    }
    request.push_str("\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return (0, String::new());
    }
    if let Some(body) = body {
        if stream.write_all(body.as_bytes()).is_err() {
            return (0, String::new());
        }
    }
    let mut raw = Vec::new();
    if stream.read_to_end(&mut raw).is_err() {
        return (0, String::new());
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let status: u16 = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((head, body)) => (head.to_string(), body.to_string()),
        None => (text.clone(), String::new()),
    };
    let decoded = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(&body)
    } else {
        body
    };
    (status, decoded)
}

fn decode_chunked(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size_line, after)) = rest.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        out.push_str(&after[..size.min(after.len())]);
        rest = &after[size.min(after.len())..];
        rest = rest.strip_prefix("\r\n").unwrap_or(rest);
    }
    out
}

// ---------- API helpers ----------

fn plan_json() -> (String, String) {
    let plan = r#"{
      "version": 1,
      "goal": "Build the durable runtime",
      "tasks": [
        {"id":"00000000-0000-0000-0000-000000000001","kind":"implementation","objective":"Task A","inputs":[],"scope":[],"outOfScope":[],"dependsOn":[],"dataDependsOn":[],"outputs":[],"verify":{"method":"check","criteria":["a done"]},"evidence":[],"profileId":null,"permissions":[],"maxRepairRounds":2,"requiresApproval":[],"handover":""},
        {"id":"00000000-0000-0000-0000-000000000002","kind":"implementation","objective":"Task B","inputs":[],"scope":[],"outOfScope":[],"dependsOn":[],"dataDependsOn":[],"outputs":[],"verify":{"method":"check","criteria":["b done"]},"evidence":[],"profileId":null,"permissions":[],"maxRepairRounds":2,"requiresApproval":[],"handover":""},
        {"id":"00000000-0000-0000-0000-000000000003","kind":"verification","objective":"Task C","inputs":[],"scope":[],"outOfScope":[],"dependsOn":["00000000-0000-0000-0000-000000000001"],"dataDependsOn":["00000000-0000-0000-0000-000000000001"],"outputs":[],"verify":{"method":"check","criteria":["c done"]},"evidence":[],"profileId":null,"permissions":[],"maxRepairRounds":2,"requiresApproval":[],"handover":""}
      ]
    }"#;
    let document: PlanDocumentV1 = serde_json::from_str(plan).expect("plan fixture parses");
    (plan.to_string(), plan_hash(&document).to_string())
}

fn envelope(id: u128, command: serde_json::Value) -> String {
    serde_json::json!({
        "id": format!("00000000-0000-0000-0000-{id:012x}"),
        "expected_revision": null,
        "command": command,
    })
    .to_string()
}

fn post_command(
    server: &Server,
    run: Option<&str>,
    id: u128,
    command: serde_json::Value,
) -> (u16, serde_json::Value) {
    let path = match run {
        Some(run) => format!("/v1/commands?run={run}"),
        None => "/v1/commands".to_string(),
    };
    let (status, body) = http(
        "POST",
        &server.addr,
        &path,
        Some(&server.token()),
        Some(&envelope(id, command)),
    );
    let value: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

fn create_run(server: &Server, id: u128) -> String {
    let (status, receipt) = post_command(
        server,
        None,
        id,
        serde_json::json!({"CreateRun": {"goal": "Build the durable runtime", "repository": "D:/Code/enolalab/central"}}),
    );
    assert_eq!(status, 200, "create run: {receipt}");
    receipt["run_id"].as_str().expect("run id").to_string()
}

fn get_run(server: &Server, run: &str) -> serde_json::Value {
    let (status, body) = http(
        "GET",
        &server.addr,
        &format!("/v1/runs/{run}"),
        Some(&server.token()),
        None,
    );
    assert_eq!(status, 200, "get run: {body}");
    serde_json::from_str(&body).expect("run json")
}

fn approve_plan(server: &Server, run: &str) {
    let (plan, hash) = plan_json();
    let plan_value: serde_json::Value = serde_json::from_str(&plan).expect("plan value");
    let (status, receipt) = post_command(
        server,
        Some(run),
        910,
        serde_json::json!({"ProposePlan": {"plan": plan_value}}),
    );
    assert_eq!(status, 200, "propose: {receipt}");
    let (status, receipt) = post_command(
        server,
        Some(run),
        911,
        serde_json::json!({"ApprovePlan": {"plan_hash": hash}}),
    );
    assert_eq!(status, 200, "approve: {receipt}");
}

// ---------- tests ----------

#[test]
fn daemon_is_single_owner() {
    let dir = state_dir("single-owner");
    let first = start_server(&dir);
    let output = spawn_server(&dir).output().expect("second spawn");
    let second_start_code = output.status.code().expect("second exit code");
    assert_eq!(second_start_code, AlreadyRunning);
    // The first daemon is untouched and still healthy.
    let (status, _) = http("GET", &first.addr, "/healthz", None, None);
    assert_eq!(status, 200);
}

#[test]
fn recover_requires_explicit_resume() {
    let dir = state_dir("recover");
    let mut server = start_server(&dir);
    let run = create_run(&server, 900);
    let other = create_run(&server, 920);
    approve_plan(&server, &run);
    let before = get_run(&server, &run);
    let events_before = before["events"].as_array().expect("events").len();
    assert_eq!(before["state"]["control"], "Running");

    server.crash();
    let restored = start_server(&dir);

    let after = get_run(&restored, &run);
    assert_eq!(after["state"]["control"], "AwaitingResume");
    assert_eq!(restored.fake_sends(), 0);
    // No duplicate events, and the independent run is intact.
    assert_eq!(
        after["events"].as_array().expect("events").len(),
        events_before
    );
    let other_after = get_run(&restored, &other);
    assert_eq!(other_after["state"]["goal"], "Build the durable runtime");
    assert_eq!(other_after["state"]["control"], "AwaitingResume");

    // Explicit resume reopens the gate; the fake workflow continues.
    let (status, receipt) = post_command(&restored, Some(&run), 912, serde_json::json!("Resume"));
    assert_eq!(status, 200, "resume: {receipt}");
    assert_eq!(get_run(&restored, &run)["state"]["control"], "Running");
    let (status, receipt) = post_command(&restored, Some(&run), 913, serde_json::json!("Pause"));
    assert_eq!(status, 200, "pause after resume: {receipt}");
    assert_eq!(get_run(&restored, &run)["state"]["control"], "Paused");
    assert_eq!(
        get_run(&restored, &run)["events"]
            .as_array()
            .expect("events")
            .len(),
        events_before + 2
    );
}

#[test]
fn auth_cannot_be_claimed_in_body() {
    let dir = state_dir("auth");
    let server = start_server(&dir);
    let claimed = "00000000-0000-0000-0000-000000000099";
    let mut body: serde_json::Value = serde_json::from_str(&envelope(
        900,
        serde_json::json!({"CreateRun": {"goal": "g", "repository": "r"}}),
    ))
    .expect("envelope");
    body["actor"] = serde_json::json!({"id": claimed, "kind": "User"});

    let bad_auth = http(
        "POST",
        &server.addr,
        "/v1/commands",
        Some("wrong-token"),
        Some(&body.to_string()),
    );
    assert_eq!(bad_auth.0, 401);

    // Even with a valid token, a body-claimed actor is ignored: the
    // token-derived owner actor is recorded instead.
    let (status, receipt) = http(
        "POST",
        &server.addr,
        "/v1/commands",
        Some(&server.token()),
        Some(&body.to_string()),
    );
    assert_eq!(status, 200, "claimed-actor create: {receipt}");
    let receipt: serde_json::Value = serde_json::from_str(&receipt).expect("receipt");
    let run = receipt["run_id"].as_str().expect("run");
    let view = get_run(&server, run);
    // P4 projects events as views (`kind`/`payload`); the recorded
    // actor is still the token-derived owner, never the body claim.
    let created = &view["events"][0];
    assert_eq!(created["kind"], "RunCreated");
    assert_eq!(
        created["payload"]["by"].as_str().expect("by"),
        server.owner_actor()
    );
    assert_ne!(created["payload"]["by"].as_str().expect("by"), claimed);
}

#[test]
fn storage_failure_is_not_success() {
    let dir = state_dir("storage-failure");
    // The database path is occupied by a directory: DuckDB cannot open
    // it, so the daemon must fail closed instead of serving success.
    std::fs::create_dir_all(dir.join("central.duckdb")).expect("occupy db path");
    let output = spawn_server(&dir).output().expect("spawn failing server");
    assert!(
        !output.status.success(),
        "storage failure must not exit 0: {output:?}"
    );
    let db_failure_status = {
        // Nothing may be serving health on this state dir.
        let info = std::fs::read_to_string(dir.join("server.json")).unwrap_or_default();
        let addr = serde_json::from_str::<serde_json::Value>(&info)
            .ok()
            .and_then(|v| v["addr"].as_str().map(str::to_string))
            .unwrap_or_else(|| "127.0.0.1:1".to_string());
        http("GET", &addr, "/healthz", None, None).0
    };
    assert_ne!(db_failure_status, 200);
}

#[test]
fn non_loopback_listen_is_rejected() {
    for listen in ["0.0.0.0:0", "[::]:0"] {
        let dir = state_dir("non-loopback");
        let mut child = spawn_server_with_listen(&dir, listen)
            .spawn()
            .expect("spawn non-loopback server");
        let deadline = Instant::now() + Duration::from_secs(10);
        let code = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break status.code();
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("server with --listen {listen} kept running instead of rejecting it");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_ne!(code, Some(0), "--listen {listen} must be rejected");
        assert_ne!(
            code,
            Some(AlreadyRunning),
            "--listen {listen} rejection reason"
        );
    }
    // Loopback is accepted (every other test binds 127.0.0.1:0).
    let dir = state_dir("loopback-ok");
    let server = start_server(&dir);
    let (status, _) = http("GET", &server.addr, "/healthz", None, None);
    assert_eq!(status, 200);
}

#[cfg(windows)]
fn acl_dump(path: &std::path::Path) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let output = Command::new(format!("{root}\\System32\\icacls.exe"))
        .arg(path)
        .output()
        .expect("run icacls");
    assert!(
        output.status.success(),
        "icacls failed on {}",
        path.display()
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn credentials_are_owner_only() {
    let dir = state_dir("owner-only");
    let server = start_server(&dir);
    for path in [
        dir.clone(),
        dir.join("daemon.token"),
        dir.join("server.json"),
    ] {
        #[cfg(windows)]
        {
            let acl = acl_dump(&path);
            for other in [
                "Everyone",
                "BUILTIN\\Users",
                "Authenticated Users",
                "BUILTIN\\Administrators",
                "NT AUTHORITY\\SYSTEM",
                "BUILTIN\\Power Users",
            ] {
                assert!(
                    !acl.contains(other),
                    "{} must not grant {other}; icacls:\n{acl}",
                    path.display()
                );
            }
            assert!(
                acl.contains("(F)")
                    || acl.contains("(M)")
                    || acl.to_ascii_uppercase().contains("FULL"),
                "{} must grant the owner access; icacls:\n{acl}",
                path.display()
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            let expected = if path.is_dir() { 0o700 } else { 0o600 };
            assert_eq!(mode, expected, "{} mode", path.display());
        }
        let _ = &server;
    }
}

#[test]
fn resume_response_reports_dispatch_outcome() {
    let dir = state_dir("dispatch-visible");
    let mut server = start_server(&dir);
    let run = create_run(&server, 900);
    approve_plan(&server, &run);
    server.crash();
    let restored = start_server(&dir);
    let (status, receipt) = post_command(&restored, Some(&run), 912, serde_json::json!("Resume"));
    assert_eq!(status, 200, "resume: {receipt}");
    // The committed receipt stays, and the post-commit dispatch step is
    // reported explicitly instead of being silently swallowed.
    assert!(receipt["command_id"].is_string(), "receipt kept: {receipt}");
    assert_eq!(
        receipt["dispatch"]["status"], "ok",
        "dispatch field: {receipt}"
    );
    assert!(
        receipt["dispatch"]["dispatched"].is_u64(),
        "dispatch summary: {receipt}"
    );
}

// ---------- in-process HTTP dispatch-failure seam ----------

/// Delegates every `Store` call to the real DuckDB store, except
/// `pending` fails while armed. `Runtime::execute` never calls
/// `pending`, so arming it after setup makes the post-commit
/// `dispatch_once` fail for real while the command commit succeeds.
struct DispatchFailStore {
    inner: std::sync::Arc<central_infrastructure::storage::DuckDbStore>,
    fail_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait::async_trait]
impl central_application::ports::Store for DispatchFailStore {
    async fn load(
        &self,
        id: central_domain::RunId,
    ) -> Result<Option<central_domain::RunState>, central_application::contracts::AppError> {
        central_application::ports::Store::load(&*self.inner, id).await
    }
    async fn receipt(
        &self,
        actor: central_domain::ActorId,
        id: central_domain::CommandId,
    ) -> Result<
        Option<central_application::contracts::Receipt>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::receipt(&*self.inner, actor, id).await
    }
    async fn commit(
        &self,
        batch: central_application::contracts::CommitBatch,
    ) -> Result<central_application::contracts::Receipt, central_application::contracts::AppError>
    {
        central_application::ports::Store::commit(&*self.inner, batch).await
    }
    async fn pending(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Vec<central_application::contracts::OutboxIntent>,
        central_application::contracts::AppError,
    > {
        if self.fail_pending.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(central_application::contracts::AppError::Storage(
                "injected dispatch store failure".to_string(),
            ));
        }
        central_application::ports::Store::pending(&*self.inner, id).await
    }
    async fn list_run_ids(
        &self,
    ) -> Result<Vec<central_domain::RunId>, central_application::contracts::AppError> {
        central_application::ports::Store::list_run_ids(&*self.inner).await
    }
    async fn outbox(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Vec<central_application::contracts::OutboxIntent>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::outbox(&*self.inner, id).await
    }
    async fn transition_outbox(
        &self,
        id: central_domain::IntentId,
        expected: central_application::contracts::OutboxStatus,
        next: central_application::contracts::OutboxStatus,
    ) -> Result<bool, central_application::contracts::AppError> {
        central_application::ports::Store::transition_outbox(&*self.inner, id, expected, next).await
    }
    async fn replace_state(
        &self,
        state: &central_domain::RunState,
        expected_revision: central_domain::Revision,
    ) -> Result<(), central_application::contracts::AppError> {
        central_application::ports::Store::replace_state(&*self.inner, state, expected_revision)
            .await
    }
    async fn events(
        &self,
        id: central_domain::RunId,
    ) -> Result<Vec<central_domain::Event>, central_application::contracts::AppError> {
        self.inner.events(id).await
    }
    async fn snapshot_with_cursor(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Option<central_application::ports::SnapshotWithCursor>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::snapshot_with_cursor(&*self.inner, id).await
    }
    async fn events_after(
        &self,
        id: central_domain::RunId,
        after: u64,
        limit: u32,
    ) -> Result<
        Vec<central_application::ports::SequencedEvent>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::events_after(&*self.inner, id, after, limit).await
    }
}

fn post_command_addr(
    addr: &str,
    token: &str,
    run: Option<&str>,
    id: u128,
    command: serde_json::Value,
) -> (u16, serde_json::Value) {
    let path = match run {
        Some(run) => format!("/v1/commands?run={run}"),
        None => "/v1/commands".to_string(),
    };
    let (status, body) = http(
        "POST",
        addr,
        &path,
        Some(token),
        Some(&envelope(id, command)),
    );
    let value: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_dispatch_failure_is_caller_visible_over_http() {
    use std::sync::atomic::AtomicBool;

    let dir = state_dir("dispatch-error-http");
    let inner = std::sync::Arc::new(
        central_infrastructure::storage::DuckDbStore::open(&dir.join("central.duckdb"))
            .expect("open store"),
    );
    let fail_pending = std::sync::Arc::new(AtomicBool::new(false));
    let store: std::sync::Arc<dyn central_application::ports::Store> =
        std::sync::Arc::new(DispatchFailStore {
            inner,
            fail_pending: fail_pending.clone(),
        });
    struct NoSync;
    #[async_trait::async_trait]
    impl central_application::ports::SyncIntake for NoSync {
        async fn queue_user_commit(
            &self,
            _run: central_domain::RunId,
            _repository: &str,
            _commit: &str,
        ) -> Result<
            central_application::ports::UserSyncIntent,
            central_application::contracts::AppError,
        > {
            Err(central_application::contracts::AppError::Capability(
                "sync intake is not configured in this test".to_string(),
            ))
        }
    }
    let token = "dispatch-error-token".to_string();
    let artifact_root = dir.join("artifacts");
    let state = central_server::http::AppState {
        state_dir: dir.clone(),
        store,
        actor: central_domain::Actor::user(central_domain::ActorId::from_u128(0xaa)),
        token: token.clone(),
        clock: std::sync::Arc::new(central_server::bootstrap::SystemClock),
        ids: std::sync::Arc::new(central_server::bootstrap::UuidIds),
        agent: std::sync::Arc::new(central_server::bootstrap::UnavailableGateway),
        providers: Vec::new(),
        sync_intake: std::sync::Arc::new(NoSync),
        artifact_root: artifact_root.clone(),
        artifacts: std::sync::Arc::new(
            central_infrastructure::artifacts::FilesystemArtifactStore::open(&artifact_root)
                .expect("artifact store"),
        ),
        instance_epoch: "test-epoch".to_string(),
        origins: Vec::new(),
        secrets: std::sync::Arc::new(central_application::inbox::SecretVault::new()),
        fake_agent_enabled: false,
        fake_counts: None,
        shutdown: std::sync::Arc::new(std::sync::Mutex::new(None)),
        scan_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
        workspace: std::sync::Arc::new(
            central_infrastructure::workspace::GitWorkspaceManager::open(&dir)
                .expect("test workspace manager"),
        ),
        mcp_host: std::sync::Arc::new(central_server::mcp::CentralMcpHost::new_unbound()),
        world_observer: None,
        drift_urgent: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let addr = listener.local_addr().expect("local addr").to_string();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, central_server::http::router(state)).await;
    });

    let (status, receipt) = post_command_addr(
        &addr,
        &token,
        None,
        900,
        serde_json::json!({"CreateRun": {"goal": "g", "repository": "r"}}),
    );
    assert_eq!(status, 200, "create: {receipt}");
    let run = receipt["run_id"].as_str().expect("run id").to_string();

    let (status, receipt) =
        post_command_addr(&addr, &token, Some(&run), 901, serde_json::json!("Pause"));
    assert_eq!(status, 200, "pause: {receipt}");
    let paused_revision = receipt["revision"].as_u64().expect("paused revision");

    // Arm the real store failure only now: the Resume commit below
    // does not touch `pending`, the post-commit dispatch does.
    fail_pending.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, receipt) =
        post_command_addr(&addr, &token, Some(&run), 902, serde_json::json!("Resume"));

    // Receipt remains committed and truthful (still 2xx, fields intact).
    assert_eq!(status, 200, "resume with failing dispatch: {receipt}");
    assert_eq!(receipt["run_id"].as_str().expect("receipt run"), run);
    assert_eq!(receipt["result"], "applied", "receipt: {receipt}");
    assert!(
        receipt["revision"].as_u64().expect("receipt revision") > paused_revision,
        "resume must have committed a new revision: {receipt}"
    );
    // The dispatch failure is caller-visible, not swallowed.
    assert_eq!(
        receipt["dispatch"]["status"], "error",
        "dispatch failure must be visible over HTTP: {receipt}"
    );
    assert!(
        receipt["dispatch"]["error"]
            .as_str()
            .expect("dispatch error text")
            .contains("injected dispatch store failure"),
        "dispatch error text: {receipt}"
    );

    // The committed Resume is durable truth despite the dispatch error.
    fail_pending.store(false, std::sync::atomic::Ordering::SeqCst);
    let (status, body) = http("GET", &addr, &format!("/v1/runs/{run}"), Some(&token), None);
    assert_eq!(status, 200, "get run: {body}");
    let view: serde_json::Value = serde_json::from_str(&body).expect("run json");
    assert_eq!(view["state"]["control"], "Running", "run view: {view}");

    server.abort();
}

/// A store wrapper recording the largest `limit` ever passed to
/// `events_after`. History reads must stay windowed (Focus 5): no
/// handler may fetch the full durable history with a `u32::MAX`-scale
/// limit and slice in memory.
struct LimitProbeStore {
    inner: std::sync::Arc<central_infrastructure::storage::DuckDbStore>,
    max_limit: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

#[async_trait::async_trait]
impl central_application::ports::Store for LimitProbeStore {
    async fn load(
        &self,
        id: central_domain::RunId,
    ) -> Result<Option<central_domain::RunState>, central_application::contracts::AppError> {
        central_application::ports::Store::load(&*self.inner, id).await
    }
    async fn receipt(
        &self,
        actor: central_domain::ActorId,
        id: central_domain::CommandId,
    ) -> Result<
        Option<central_application::contracts::Receipt>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::receipt(&*self.inner, actor, id).await
    }
    async fn commit(
        &self,
        batch: central_application::contracts::CommitBatch,
    ) -> Result<central_application::contracts::Receipt, central_application::contracts::AppError>
    {
        central_application::ports::Store::commit(&*self.inner, batch).await
    }
    async fn pending(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Vec<central_application::contracts::OutboxIntent>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::pending(&*self.inner, id).await
    }
    async fn list_run_ids(
        &self,
    ) -> Result<Vec<central_domain::RunId>, central_application::contracts::AppError> {
        central_application::ports::Store::list_run_ids(&*self.inner).await
    }
    async fn outbox(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Vec<central_application::contracts::OutboxIntent>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::outbox(&*self.inner, id).await
    }
    async fn transition_outbox(
        &self,
        id: central_domain::IntentId,
        expected: central_application::contracts::OutboxStatus,
        next: central_application::contracts::OutboxStatus,
    ) -> Result<bool, central_application::contracts::AppError> {
        central_application::ports::Store::transition_outbox(&*self.inner, id, expected, next).await
    }
    async fn replace_state(
        &self,
        state: &central_domain::RunState,
        expected_revision: central_domain::Revision,
    ) -> Result<(), central_application::contracts::AppError> {
        central_application::ports::Store::replace_state(&*self.inner, state, expected_revision)
            .await
    }
    async fn events(
        &self,
        id: central_domain::RunId,
    ) -> Result<Vec<central_domain::Event>, central_application::contracts::AppError> {
        self.inner.events(id).await
    }
    async fn snapshot_with_cursor(
        &self,
        id: central_domain::RunId,
    ) -> Result<
        Option<central_application::ports::SnapshotWithCursor>,
        central_application::contracts::AppError,
    > {
        central_application::ports::Store::snapshot_with_cursor(&*self.inner, id).await
    }
    async fn events_after(
        &self,
        id: central_domain::RunId,
        after: u64,
        limit: u32,
    ) -> Result<
        Vec<central_application::ports::SequencedEvent>,
        central_application::contracts::AppError,
    > {
        self.max_limit
            .fetch_max(limit, std::sync::atomic::Ordering::SeqCst);
        central_application::ports::Store::events_after(&*self.inner, id, after, limit).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_reads_use_bounded_store_fetches() {
    let dir = state_dir("bounded-fetch-probe");
    let inner = std::sync::Arc::new(
        central_infrastructure::storage::DuckDbStore::open(&dir.join("central.duckdb"))
            .expect("open store"),
    );
    let max_limit = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let store: std::sync::Arc<dyn central_application::ports::Store> =
        std::sync::Arc::new(LimitProbeStore {
            inner,
            max_limit: max_limit.clone(),
        });
    struct NoSync;
    #[async_trait::async_trait]
    impl central_application::ports::SyncIntake for NoSync {
        async fn queue_user_commit(
            &self,
            _run: central_domain::RunId,
            _repository: &str,
            _commit: &str,
        ) -> Result<
            central_application::ports::UserSyncIntent,
            central_application::contracts::AppError,
        > {
            Err(central_application::contracts::AppError::Capability(
                "sync intake is not configured in this test".to_string(),
            ))
        }
    }
    let token = "bounded-probe-token".to_string();
    let artifact_root = dir.join("artifacts");
    let state = central_server::http::AppState {
        state_dir: dir.clone(),
        store,
        actor: central_domain::Actor::user(central_domain::ActorId::from_u128(0xbb)),
        token: token.clone(),
        clock: std::sync::Arc::new(central_server::bootstrap::SystemClock),
        ids: std::sync::Arc::new(central_server::bootstrap::UuidIds),
        agent: std::sync::Arc::new(central_server::bootstrap::UnavailableGateway),
        providers: Vec::new(),
        sync_intake: std::sync::Arc::new(NoSync),
        artifact_root: artifact_root.clone(),
        artifacts: std::sync::Arc::new(
            central_infrastructure::artifacts::FilesystemArtifactStore::open(&artifact_root)
                .expect("artifact store"),
        ),
        instance_epoch: "test-epoch".to_string(),
        origins: Vec::new(),
        secrets: std::sync::Arc::new(central_application::inbox::SecretVault::new()),
        fake_agent_enabled: false,
        fake_counts: None,
        shutdown: std::sync::Arc::new(std::sync::Mutex::new(None)),
        scan_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
        workspace: std::sync::Arc::new(
            central_infrastructure::workspace::GitWorkspaceManager::open(&dir)
                .expect("test workspace manager"),
        ),
        mcp_host: std::sync::Arc::new(central_server::mcp::CentralMcpHost::new_unbound()),
        world_observer: None,
        drift_urgent: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let addr = listener.local_addr().expect("local addr").to_string();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, central_server::http::router(state)).await;
    });

    let (status, receipt) = post_command_addr(
        &addr,
        &token,
        None,
        900,
        serde_json::json!({"CreateRun": {"goal": "g", "repository": "r"}}),
    );
    assert_eq!(status, 200, "create: {receipt}");
    let run = receipt["run_id"].as_str().expect("run id").to_string();
    for id in 901..906 {
        let tokens = 1000 + (id - 901) as u64;
        let (status, receipt) = post_command_addr(
            &addr,
            &token,
            Some(&run),
            id,
            serde_json::json!({"SetLimits": {"limits": {"max_tokens": tokens, "max_cost_minor": null, "max_attempts": null, "max_duration_ms": null}}}),
        );
        assert_eq!(status, 200, "cmd {id}: {receipt}");
    }
    let (status, body) = http("GET", &addr, &format!("/v1/runs/{run}"), Some(&token), None);
    assert_eq!(status, 200, "get run: {body}");
    let (status, body) = http(
        "GET",
        &addr,
        &format!("/v1/runs/{run}/logs"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "get logs: {body}");
    let (status, body) = http(
        "GET",
        &addr,
        &format!("/v1/runs/{run}/logs?limit=500"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "get logs max: {body}");

    // No handler may fetch the full durable history: every events_after
    // call stays within one page (the 500-row max page).
    let observed = max_limit.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        observed > 0 && observed <= 500,
        "history reads stay windowed, got limit {observed}"
    );

    server.abort();
}

#[test]
fn ui_entry_is_503_others_404() {
    // P1 acceptance: the UI entry point `/` is an explicit 503 (the UI
    // is not built; the daemon stays up), while every other non-API
    // path is a stable 404 carrying the error code contract.
    let dir = state_dir("ui");
    let server = start_server(&dir);
    let (status, body) = http("GET", &server.addr, "/", None, None);
    assert_eq!(status, 503);
    let value: serde_json::Value = serde_json::from_str(&body).expect("503 json");
    assert_eq!(
        value["error"]["code"], "capability_unavailable",
        "code: {value}"
    );
    let (status, body) = http("GET", &server.addr, "/ui", None, None);
    assert_eq!(status, 404);
    let value: serde_json::Value = serde_json::from_str(&body).expect("404 json");
    assert_eq!(value["error"]["code"], "not_found", "code: {value}");
    let (status, _) = http("GET", &server.addr, "/healthz", None, None);
    assert_eq!(status, 200);
}
