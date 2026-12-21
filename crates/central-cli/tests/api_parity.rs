//! CLI/API parity: the `central` CLI and a raw HTTP client observe
//! the same revisions, receipts and errors against one daemon. The CLI
//! is a pure API consumer — no DB access, no queue files — so every
//! operator action below must agree across both surfaces, including
//! the parked-branch rule (no dispatch before explicit resume) and
//! stale-target conflicts.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn state_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "central-cli-parity-{}-{name}-{n}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("state dir");
    dir
}

fn target_bin(name: &str) -> PathBuf {
    // Integration tests only get CARGO_BIN_EXE_<name> for their own
    // package's bins; the sibling binary lives next to the deps dir.
    let exe = std::env::current_exe().expect("test exe");
    let debug = exe
        .parent()
        .expect("deps")
        .parent()
        .expect("debug")
        .to_path_buf();
    debug.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn server_bin() -> PathBuf {
    target_bin("central-server")
}

fn cli_bin() -> PathBuf {
    target_bin("central")
}

fn healthy(addr: &str) -> bool {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .expect("http");
    client
        .get(format!("http://{addr}/healthz"))
        .send()
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

fn start_daemon(dir: &std::path::Path) -> (std::process::Child, String) {
    // A killed daemon leaves its server.json behind (no graceful
    // unlink): remove it so readiness always means THIS process.
    let _ = std::fs::remove_file(dir.join("server.json"));
    let mut child = Command::new(server_bin())
        .args([
            "--state-dir",
            dir.to_str().expect("utf8"),
            "--listen",
            "127.0.0.1:0",
            "--fake-agent",
        ])
        .env("CENTRAL_SCAN_MS", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("daemon exited early: {status}");
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("server.json")) {
            if let Ok(info) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(addr) = info["addr"].as_str() {
                    if healthy(addr) {
                        return (child, addr.to_string());
                    }
                }
            }
        }
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn cli(dir: &std::path::Path, args: &[&str]) -> (i32, serde_json::Value, String) {
    let output = Command::new(cli_bin())
        .arg("--state-dir")
        .arg(dir)
        .args(args)
        .output()
        .expect("run cli");
    let code = output.status.code().unwrap_or(99);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let json = serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null);
    (code, json, stderr)
}

fn token(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("daemon.token"))
        .expect("token")
        .trim()
        .to_string()
}

fn http_get(addr: &str, token: &str, path: &str) -> (u16, serde_json::Value) {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http");
    let response = client
        .get(format!("http://{addr}{path}"))
        .bearer_auth(token)
        .send()
        .expect("get");
    let status = response.status().as_u16();
    let text = response.text().unwrap_or_default();
    (
        status,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null),
    )
}

#[test]
fn cli_and_http_observe_same_run() {
    let dir = state_dir("same-run");
    let (mut daemon, _addr) = start_daemon(&dir);
    let token = token(&dir);

    let (code, receipt, _) = cli(
        &dir,
        &["init", "--goal", "parity run", "--repository", "D:/repo"],
    );
    assert_eq!(code, 0, "init: {receipt}");
    let run = receipt["run_id"].as_str().expect("run id").to_string();

    let (status, snapshot) = http_get(&_addr, &token, &format!("/v1/runs/{run}"));
    assert_eq!(status, 200);
    let (code, status_view, _) = cli(&dir, &["status", "--run", &run]);
    assert_eq!(code, 0);
    assert_eq!(
        status_view["state"]["revision"], snapshot["state"]["revision"],
        "same revision across surfaces"
    );
    assert_eq!(
        status_view["revision"], snapshot["revision"],
        "cursor agrees"
    );

    // Both surfaces see the same receipt fields for a control command.
    let (code, cli_receipt, _) = cli(&dir, &["pause", "--run", &run]);
    assert_eq!(code, 0, "pause: {cli_receipt}");
    assert_eq!(cli_receipt["result"], "applied");
    let after = http_get(&_addr, &token, &format!("/v1/runs/{run}")).1;
    assert_eq!(after["state"]["control"], "Paused");
    assert_eq!(
        after["state"]["revision"].as_u64().expect("rev"),
        cli_receipt["revision"].as_u64().expect("cli rev"),
        "receipt revision matches the snapshot"
    );

    // Errors agree too: pausing a paused run fails on both surfaces
    // with the same stable code.
    let (code, _, stderr) = cli(&dir, &["pause", "--run", &run]);
    assert_ne!(code, 0, "second pause must fail");
    assert!(
        stderr.contains("validation") || stderr.contains("transition"),
        "stderr: {stderr}"
    );

    let _ = daemon.kill();
    let _ = daemon.wait();
}

#[test]
fn cli_parks_without_dispatch_before_resume() {
    let dir = state_dir("parked");
    let (mut daemon, _addr) = start_daemon(&dir);
    let token = token(&dir);

    let (code, receipt, _) = cli(
        &dir,
        &["init", "--goal", "parked run", "--repository", "D:/repo"],
    );
    assert_eq!(code, 0);
    let run = receipt["run_id"].as_str().expect("run").to_string();

    // Crash the daemon, restart it, and prove both surfaces see the
    // restart park — and that neither can dispatch before resume.
    let _ = daemon.kill();
    let _ = daemon.wait();
    let (mut daemon, _addr) = start_daemon(&dir);

    let (code, status_view, _) = cli(&dir, &["status", "--run", &run]);
    assert_eq!(code, 0);
    assert_eq!(status_view["state"]["control"], "AwaitingResume");
    let (code, dispatch, _) = cli(&dir, &["start", "--run", &run]);
    assert_eq!(code, 0, "start endpoint answers: {dispatch}");
    assert_eq!(
        dispatch["dispatched"], 0,
        "parked branch dispatches nothing"
    );
    assert_eq!(dispatch["unknown"], 0);
    let (status, snapshot) = http_get(&_addr, &token, &format!("/v1/runs/{run}"));
    assert_eq!(status, 200);
    assert_eq!(
        snapshot["state"]["control"], "AwaitingResume",
        "still parked"
    );

    let (code, _, _) = cli(&dir, &["resume", "--run", &run]);
    assert_eq!(code, 0, "explicit resume reopens the gate");

    let _ = daemon.kill();
    let _ = daemon.wait();
}

#[test]
fn cli_covers_the_operator_surface() {
    let dir = state_dir("surface");
    let (mut daemon, _addr) = start_daemon(&dir);

    let (code, receipt, _) = cli(
        &dir,
        &["init", "--goal", "surface run", "--repository", "D:/repo"],
    );
    assert_eq!(code, 0);
    let run = receipt["run_id"].as_str().expect("run").to_string();

    // Chat posts discussion without approving anything.
    let (code, message, _) = cli(&dir, &["chat", "--run", &run, "--message", "hello leader"]);
    assert_eq!(code, 0, "chat: {message}");
    assert_eq!(message["seq"], 1);
    let (code, history, _) = cli(&dir, &["chat", "--run", &run]);
    assert_eq!(code, 0);
    assert_eq!(history["items"].as_array().expect("items").len(), 1);

    // Profiles, clients, events, usage, recovery, maintenance, meta.
    let (code, profile, _) = cli(
        &dir,
        &[
            "profiles",
            "create",
            "--name",
            "low",
            "--provider",
            "codex",
            "--model",
            "gpt-6-luna",
        ],
    );
    assert_eq!(code, 0, "profile: {profile}");
    let (code, _, _) = cli(&dir, &["profiles", "list"]);
    assert_eq!(code, 0);
    let (code, issued, _) = cli(
        &dir,
        &["clients", "create", "--name", "reader", "--scope", "read"],
    );
    assert_eq!(code, 0, "issue: {issued}");
    assert!(issued["secret"].as_str().is_some(), "one-time secret shown");
    let client_id = issued["client_id"].as_str().expect("id").to_string();
    let (code, _, _) = cli(&dir, &["clients", "list"]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["clients", "revoke", "--id", &client_id]);
    assert_eq!(code, 0);

    let (code, _, _) = cli(&dir, &["events", "--run", &run]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["logs", "--run", &run]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["artifacts", "--run", &run]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["budget", "--run", &run]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["recovery", "--run", &run]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["meta"]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["maintenance", "export"]);
    assert_eq!(code, 0);
    let (code, _, _) = cli(&dir, &["maintenance", "gc", "--dry-run"]);
    assert_eq!(code, 0);

    // Unknown run fails nonzero with the daemon's code.
    let (code, _, stderr) = cli(
        &dir,
        &["status", "--run", "00000000-0000-0000-0000-000000000000"],
    );
    assert_ne!(code, 0, "unknown run must fail");
    assert!(stderr.contains("not_found"), "stable code: {stderr}");

    let _ = daemon.kill();
    let _ = daemon.wait();
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    body: serde_json::Value,
}

struct MockDaemon {
    stop: Arc<AtomicBool>,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    next_error: Arc<Mutex<Option<(u16, serde_json::Value)>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockDaemon {
    fn shutdown(mut self) -> Vec<RecordedRequest> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.recorded.lock().expect("lock").clone()
    }
}

fn start_mock_daemon(dir: &std::path::Path, run_id: &str) -> MockDaemon {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock daemon");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local addr").to_string();
    std::fs::write(
        dir.join("server.json"),
        serde_json::json!({
            "addr": addr,
            "pid": std::process::id(),
            "fake_agent": true,
        })
        .to_string(),
    )
    .expect("write server.json");
    std::fs::write(dir.join("daemon.token"), "mock-owner-token\n").expect("write token");

    let stop = Arc::new(AtomicBool::new(false));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let next_error: Arc<Mutex<Option<(u16, serde_json::Value)>>> = Arc::new(Mutex::new(None));

    let stop_bg = Arc::clone(&stop);
    let recorded_bg = Arc::clone(&recorded);
    let next_error_bg = Arc::clone(&next_error);
    let run_id_owned = run_id.to_string();

    let handle = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let parts: Vec<&str> = request_line.split_whitespace().collect();
                    let method = parts.first().copied().unwrap_or("").to_string();
                    let path = parts.get(1).copied().unwrap_or("").to_string();

                    let mut content_length = 0usize;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }

                    let mut body_bytes = vec![0u8; content_length];
                    if content_length > 0 {
                        reader.read_exact(&mut body_bytes).expect("read body");
                    }
                    let body_json: serde_json::Value = if body_bytes.is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::from_slice(&body_bytes).unwrap_or(serde_json::Value::Null)
                    };

                    let (status, resp_json) = if path == "/healthz" {
                        (200u16, serde_json::json!({ "ok": true }))
                    } else if path == "/v1/meta" {
                        (200u16, serde_json::json!({ "api": "v1" }))
                    } else if method == "GET" && path == format!("/v1/runs/{run_id_owned}") {
                        (
                            200u16,
                            serde_json::json!({
                                "state": {
                                    "drift_policy": {
                                        "auto_cancel_on_stale": true,
                                        "max_auto_restarts_per_task": 2,
                                        "global_config_patterns": []
                                    }
                                }
                            }),
                        )
                    } else {
                        recorded_bg.lock().expect("lock").push(RecordedRequest {
                            method: method.clone(),
                            path: path.clone(),
                            body: body_json,
                        });
                        if let Some((err_status, err_body)) =
                            next_error_bg.lock().expect("lock").take()
                        {
                            (err_status, err_body)
                        } else {
                            (
                                200u16,
                                serde_json::json!({
                                    "ok": true,
                                    "method": method,
                                    "path": path,
                                }),
                            )
                        }
                    };

                    let resp_str = resp_json.to_string();
                    let reason = match status {
                        200 => "OK",
                        409 => "Conflict",
                        _ => "Error",
                    };
                    let raw = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_str.len(),
                        resp_str
                    );
                    let _ = stream.write_all(raw.as_bytes());
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    MockDaemon {
        stop,
        recorded,
        next_error,
        handle: Some(handle),
    }
}

#[test]
fn cli_drift_attempt_and_stale_map_exact_http_requests() {
    let dir = state_dir("drift-mock");
    let run_id = "00000000-0000-0000-0000-000000000010";
    let attempt_id = "00000000-0000-0000-0000-000000000020";
    let mock = start_mock_daemon(&dir, run_id);

    // 1. central drift check --run <id>
    let (code, out, stderr) = cli(&dir, &["drift", "check", "--run", run_id]);
    assert_eq!(code, 0, "drift check failed: {stderr}");
    assert_eq!(out["ok"], true);

    // 2. central drift policy --run <id> --auto-cancel true (unset optional flags omitted)
    let (code, _, stderr) = cli(
        &dir,
        &["drift", "policy", "--run", run_id, "--auto-cancel", "true"],
    );
    assert_eq!(code, 0, "drift policy auto-cancel failed: {stderr}");

    // 3. central drift policy --run <id> --auto-cancel false --max-auto-restarts 3
    let (code, _, stderr) = cli(
        &dir,
        &[
            "drift",
            "policy",
            "--run",
            run_id,
            "--auto-cancel",
            "false",
            "--max-auto-restarts",
            "3",
        ],
    );
    assert_eq!(code, 0, "drift policy full failed: {stderr}");

    // 4. central drift policy --run <id> --max-auto-restarts 5 (--auto-cancel omitted: preserves current)
    let (code, _, stderr) = cli(
        &dir,
        &[
            "drift",
            "policy",
            "--run",
            run_id,
            "--max-auto-restarts",
            "5",
        ],
    );
    assert_eq!(code, 0, "drift policy partial failed: {stderr}");

    // 5. central attempt restart --run <id> --attempt <aid> (default: handover)
    let (code, _, stderr) = cli(
        &dir,
        &[
            "attempt",
            "restart",
            "--run",
            run_id,
            "--attempt",
            attempt_id,
        ],
    );
    assert_eq!(code, 0, "attempt restart default failed: {stderr}");

    // 6. central attempt restart --run <id> --attempt <aid> --fresh
    let (code, _, stderr) = cli(
        &dir,
        &[
            "attempt",
            "restart",
            "--run",
            run_id,
            "--attempt",
            attempt_id,
            "--fresh",
        ],
    );
    assert_eq!(code, 0, "attempt restart fresh failed: {stderr}");

    // 7. central stale reverify --run <id> --attempt <aid>
    let (code, _, stderr) = cli(
        &dir,
        &[
            "stale",
            "reverify",
            "--run",
            run_id,
            "--attempt",
            attempt_id,
        ],
    );
    assert_eq!(code, 0, "stale reverify failed: {stderr}");

    // 8. central stale repair --run <id> --attempt <aid>
    let (code, _, stderr) = cli(
        &dir,
        &["stale", "repair", "--run", run_id, "--attempt", attempt_id],
    );
    assert_eq!(code, 0, "stale repair failed: {stderr}");

    // 9. central stale discard --run <id> --attempt <aid>
    let (code, _, stderr) = cli(
        &dir,
        &[
            "stale",
            "discard",
            "--run",
            run_id,
            "--attempt",
            attempt_id,
        ],
    );
    assert_eq!(code, 0, "stale discard failed: {stderr}");

    // 10. Daemon error code surfaces with nonzero exit.
    *mock.next_error.lock().expect("lock") = Some((
        409,
        serde_json::json!({
            "error": {
                "code": "conflict",
                "message": "task is held"
            }
        }),
    ));
    let (code, _, stderr) = cli(
        &dir,
        &["stale", "repair", "--run", run_id, "--attempt", attempt_id],
    );
    assert_ne!(code, 0, "daemon error must exit nonzero");
    assert!(stderr.contains("conflict"), "stderr: {stderr}");

    // 11. central drift policy --run <id> with --global-config-pattern
    let (code, _, stderr) = cli(
        &dir,
        &[
            "drift",
            "policy",
            "--run",
            run_id,
            "--auto-cancel",
            "true",
            "--global-config-pattern",
            "Cargo.toml",
            "--global-config-pattern",
            "package.json",
        ],
    );
    assert_eq!(code, 0, "drift policy patterns failed: {stderr}");

    // 12. central drift policy --run <id> with no flags fails fast client-side.
    let (code, _, stderr) = cli(&dir, &["drift", "policy", "--run", run_id]);
    assert_ne!(code, 0, "drift policy without flags must fail");
    assert!(stderr.contains("policy needs"), "stderr: {stderr}");

    let reqs = mock.shutdown();
    assert_eq!(reqs.len(), 11);

    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, format!("/v1/runs/{run_id}/drift/check"));
    assert_eq!(reqs[0].body, serde_json::json!({}));

    assert_eq!(reqs[1].method, "PUT");
    assert_eq!(reqs[1].path, format!("/v1/runs/{run_id}/drift-policy"));
    assert_eq!(reqs[1].body, serde_json::json!({ "auto_cancel_on_stale": true }));
    assert!(reqs[1].body.get("max_auto_restarts_per_task").is_none());
    assert!(reqs[1].body.get("global_config_patterns").is_none());

    assert_eq!(reqs[2].method, "PUT");
    assert_eq!(reqs[2].path, format!("/v1/runs/{run_id}/drift-policy"));
    assert_eq!(
        reqs[2].body,
        serde_json::json!({
            "auto_cancel_on_stale": false,
            "max_auto_restarts_per_task": 3
        })
    );
    assert!(reqs[2].body.get("global_config_patterns").is_none());

    assert_eq!(reqs[3].method, "PUT");
    assert_eq!(reqs[3].path, format!("/v1/runs/{run_id}/drift-policy"));
    assert_eq!(
        reqs[3].body,
        serde_json::json!({
            "auto_cancel_on_stale": true,
            "max_auto_restarts_per_task": 5
        })
    );
    assert!(reqs[3].body.get("global_config_patterns").is_none());

    assert_eq!(reqs[4].method, "POST");
    assert_eq!(
        reqs[4].path,
        format!("/v1/runs/{run_id}/attempts/{attempt_id}/restart")
    );
    assert_eq!(reqs[4].body, serde_json::json!({ "mode": "handover" }));

    assert_eq!(reqs[5].method, "POST");
    assert_eq!(
        reqs[5].path,
        format!("/v1/runs/{run_id}/attempts/{attempt_id}/restart")
    );
    assert_eq!(reqs[5].body, serde_json::json!({ "mode": "fresh" }));

    assert_eq!(reqs[6].method, "POST");
    assert_eq!(
        reqs[6].path,
        format!("/v1/runs/{run_id}/stale/{attempt_id}/reverify")
    );
    assert_eq!(reqs[6].body, serde_json::json!({}));

    assert_eq!(reqs[7].method, "POST");
    assert_eq!(
        reqs[7].path,
        format!("/v1/runs/{run_id}/stale/{attempt_id}/repair")
    );
    assert_eq!(reqs[7].body, serde_json::json!({}));

    assert_eq!(reqs[8].method, "POST");
    assert_eq!(
        reqs[8].path,
        format!("/v1/runs/{run_id}/stale/{attempt_id}/discard")
    );
    assert_eq!(reqs[8].body, serde_json::json!({}));

    assert_eq!(reqs[10].method, "PUT");
    assert_eq!(reqs[10].path, format!("/v1/runs/{run_id}/drift-policy"));
    assert_eq!(
        reqs[10].body,
        serde_json::json!({
            "auto_cancel_on_stale": true,
            "global_config_patterns": ["Cargo.toml", "package.json"]
        })
    );
    assert!(reqs[10].body.get("max_auto_restarts_per_task").is_none());
}

#[test]
fn cli_drift_policy_and_errors_match_real_daemon() {
    let dir = state_dir("drift-real");
    let (mut daemon, addr) = start_daemon(&dir);
    let token = token(&dir);

    let (code, receipt, stderr) = cli(
        &dir,
        &["init", "--goal", "drift cli parity", "--repository", "D:/repo"],
    );
    assert_eq!(code, 0, "init: {stderr}");
    let run = receipt["run_id"].as_str().expect("run id").to_string();

    let (code, pol1, stderr) = cli(
        &dir,
        &[
            "drift",
            "policy",
            "--run",
            &run,
            "--auto-cancel",
            "true",
            "--max-auto-restarts",
            "4",
        ],
    );
    assert_eq!(code, 0, "drift policy 1: {stderr}");
    assert_eq!(pol1["policy"]["auto_cancel_on_stale"], true);
    assert_eq!(pol1["policy"]["max_auto_restarts_per_task"], 4);

    // Omitting --auto-cancel keeps auto_cancel_on_stale=true while updating max_auto_restarts.
    let (code, pol2, stderr) = cli(
        &dir,
        &["drift", "policy", "--run", &run, "--max-auto-restarts", "2"],
    );
    assert_eq!(code, 0, "drift policy 2: {stderr}");
    assert_eq!(pol2["policy"]["auto_cancel_on_stale"], true);
    assert_eq!(pol2["policy"]["max_auto_restarts_per_task"], 2);

    let (status, snapshot) = http_get(&addr, &token, &format!("/v1/runs/{run}"));
    assert_eq!(status, 200);
    assert_eq!(snapshot["state"]["drift_policy"]["auto_cancel_on_stale"], true);
    assert_eq!(
        snapshot["state"]["drift_policy"]["max_auto_restarts_per_task"],
        2
    );

    // Stale discard on unknown attempt returns not_found and exits nonzero.
    let (code, _, stderr) = cli(
        &dir,
        &[
            "stale",
            "discard",
            "--run",
            &run,
            "--attempt",
            "00000000-0000-0000-0000-000000000099",
        ],
    );
    assert_ne!(code, 0, "unknown attempt must fail");
    assert!(stderr.contains("not_found"), "stderr: {stderr}");

    let _ = daemon.kill();
    let _ = daemon.wait();
}
