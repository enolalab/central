//! Task 6 API tests for Execution Validity & External Drift:
//! auth guards on system-only commands and the six drift endpoints,
//! end-to-end round trips (check, policy, restart, reverify, repair, discard),
//! pre-promotion integration gating (404 foreign, 409 stale_target),
//! forged candidate_commit overwrite + fencing via POST /v1/commands,
//! read-model projections without internal map leaks, and CORS PUT preflight.

#[path = "common/mod.rs"]
mod common;

use common::*;
use serde_json::{json, Value};

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Central Test")
        .env("GIT_AUTHOR_EMAIL", "central-test@local")
        .env("GIT_COMMITTER_NAME", "Central Test")
        .env("GIT_COMMITTER_EMAIL", "central-test@local")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn fixture_repo(name: &str) -> (std::path::PathBuf, String) {
    let root = state_dir(name);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init"]);
    let content = (1..=12)
        .map(|i| format!("LINE_{i} = {i}"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(repo.join("calc.py"), content).expect("fixture calc.py");
    std::fs::write(repo.join("notes.txt"), "hello\n").expect("fixture notes.txt");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "base"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["update-ref", "refs/heads/central-good", &head]);
    (repo, head)
}

fn scoped_plan_json(scope_a: &[&str], scope_b: &[&str]) -> Value {
    json!({
        "version": 1,
        "goal": "Validate external drift API",
        "tasks": [
            {
                "id": "00000000-0000-0000-0000-000000000001",
                "kind": "implementation",
                "objective": "Task A",
                "inputs": [],
                "scope": scope_a,
                "outOfScope": [],
                "dependsOn": [],
                "dataDependsOn": [],
                "outputs": [],
                "verify": {"method": "check", "criteria": ["a done"]},
                "evidence": [],
                "profileId": null,
                "permissions": [],
                "maxRepairRounds": 2,
                "requiresApproval": [],
                "handover": ""
            },
            {
                "id": "00000000-0000-0000-0000-000000000002",
                "kind": "implementation",
                "objective": "Task B",
                "inputs": [],
                "scope": scope_b,
                "outOfScope": [],
                "dependsOn": [],
                "dataDependsOn": [],
                "outputs": [],
                "verify": {"method": "check", "criteria": ["b done"]},
                "evidence": [],
                "profileId": null,
                "permissions": [],
                "maxRepairRounds": 2,
                "requiresApproval": [],
                "handover": ""
            }
        ]
    })
}

fn approve_plan(server: &Server, run: &str, base_id: u128, plan: Value) -> String {
    let (status, receipt) = post_command(
        server,
        Some(run),
        base_id,
        json!({"ProposePlan": {"plan": plan}}),
    );
    assert_eq!(status, 200, "propose: {receipt}");
    let snapshot = get_snapshot(server, run);
    let hash = snapshot["state"]["pending_plan"]
        .as_str()
        .expect("pending plan hash")
        .to_string();
    let revision = snapshot["state"]["revision"].as_u64().expect("revision");
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/commands?run={run}"),
        Some(&server.token()),
        Some(&envelope_rev(
            base_id + 1,
            revision,
            json!({"ApprovePlan": {"plan_hash": hash}}),
        )),
        &[],
    );
    assert_eq!(status, 200, "approve: {body}");
    hash
}

fn setup_repo_run(
    server: &Server,
    repo: &std::path::Path,
    head: &str,
    base_id: u128,
    plan: Value,
) -> String {
    let token = server.token();
    let (status, receipt) = post_command(
        server,
        None,
        base_id,
        json!({"CreateRun": {"goal": "drift test", "repository": repo.to_string_lossy()}}),
    );
    assert_eq!(status, 200, "create run: {receipt}");
    let run = receipt["run_id"].as_str().expect("run id").to_string();
    let _hash = approve_plan(server, &run, base_id + 1, plan);
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/sync"),
        Some(&token),
        Some(&json!({"commit": head, "repository": repo.to_string_lossy()}).to_string()),
        &[],
    );
    assert_eq!(status, 200, "sync: {body}");
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/dispatch"),
        Some(&token),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 200, "dispatch: {body}");
    run
}

fn poll_task_attempt(server: &Server, run: &str, task_id: &str) -> (String, Value) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let snapshot = get_snapshot(server, run);
        if let Some(attempt) = snapshot["state"]["attempts"]
            .as_array()
            .expect("attempts")
            .iter()
            .find(|a| {
                a["task_id"] == task_id
                    && (a["status"] == "Running" || a["status"] == "UnknownOutcome")
            })
        {
            return (
                attempt["attempt_id"]
                    .as_str()
                    .expect("attempt id")
                    .to_string(),
                snapshot,
            );
        }
        assert!(
            std::time::Instant::now() < deadline,
            "scan never dispatched task {task_id}: {snapshot}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn find_worktree(state_dir: &std::path::Path, attempt_id: &str) -> std::path::PathBuf {
    let matches = std::fs::read_dir(state_dir.join("worktrees"))
        .expect("worktrees dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(attempt_id))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one worktree for attempt {attempt_id}, found {matches:?}"
    );
    matches.into_iter().next().expect("one worktree")
}

fn approved_checks() -> Value {
    #[cfg(windows)]
    {
        json!({
            "baseline": [{"program": "cmd", "args": ["/C", "exit 0"]}],
            "affected": [],
            "acceptance": [{"program": "cmd", "args": ["/C", "exit 0"]}],
        })
    }
    #[cfg(not(windows))]
    {
        json!({
            "baseline": [{"program": "sh", "args": ["-c", "exit 0"]}],
            "affected": [],
            "acceptance": [{"program": "sh", "args": ["-c", "exit 0"]}],
        })
    }
}

fn task_criteria_hash(server: &Server, run: &str, task_id: &str) -> String {
    let (status, body) = http(
        "GET",
        &server.addr,
        &format!("/v1/runs/{run}/tasks/{task_id}"),
        Some(&server.token()),
        None,
        &[],
    );
    assert_eq!(status, 200, "get task: {body}");
    let task: Value = serde_json::from_str(&body).expect("task json");
    task["criteria_hash"]
        .as_str()
        .expect("criteria_hash")
        .to_string()
}

fn poll_until<F>(label: &str, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pred() {
        assert!(std::time::Instant::now() < deadline, "timed out: {label}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn post_until_settled(server: &Server, token: &str, path: &str, body: &str) -> (u16, String) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (status, text) = http("POST", &server.addr, path, Some(token), Some(body), &[]);
        if status != 409 {
            return (status, text);
        }
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let code = value["error"]["code"].as_str().unwrap_or("");
        if code != "stale_revision" {
            return (status, text);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "run never settled for {path}: {text}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn system_only_drift_commands_return_403_even_for_owner() {
    let dir = state_dir("drift-sys-403");
    let server = start_server(&dir);
    let run = create_run(&server, 100);
    let attempt = "00000000-0000-0000-0000-000000000009";
    let task = "00000000-0000-0000-0000-000000000001";
    let hash = "aa".repeat(32);

    let commands = [
        (
            101,
            json!({
                "RecordExternalChange": {
                    "snapshot": {
                        "revision": 1,
                        "source_kind": "git",
                        "head_ref": "a".repeat(40),
                        "dirty_fingerprint": "fp",
                        "dirty_digests": {},
                        "observed_at": 1
                    },
                    "change": {
                        "world_revision": 1,
                        "source": "working_tree_dirty",
                        "from_fingerprint": "",
                        "to_fingerprint": "fp",
                        "touched_paths": ["calc.py"],
                        "at": 1
                    }
                }
            }),
        ),
        (
            102,
            json!({
                "UpdateAttemptFootprint": {
                    "attempt": attempt,
                    "observed_paths": ["calc.py"]
                }
            }),
        ),
        (
            103,
            json!({
                "RecordDriftReverification": {
                    "attempt": attempt,
                    "world_revision": 1,
                    "candidate_hash": hash,
                    "candidate_commit": null,
                    "check_evidence": ["ok"]
                }
            }),
        ),
        (
            104,
            json!({
                "SettleAttemptCancellation": {
                    "attempt": attempt,
                    "cancelled": true
                }
            }),
        ),
        (
            105,
            json!({
                "RecordApplyProbe": {
                    "attempt": attempt,
                    "probe": {"Unavailable": {"reason": "no_git_worktree"}},
                    "world_revision": 1
                }
            }),
        ),
        (
            106,
            json!({
                "RecordIntegration": {
                    "task": task,
                    "attempt": attempt,
                    "candidate_commit": "b".repeat(40),
                    "previous_head": "a".repeat(40),
                    "new_head": "c".repeat(40),
                    "check_evidence": ["ok"],
                    "candidate_attempts": []
                }
            }),
        ),
    ];

    for (cmd_id, command) in commands {
        let (status, value) = post_command(&server, Some(&run), cmd_id, command.clone());
        assert_eq!(
            status, 403,
            "system-only command must return 403 even for owner: {command} -> {status} {value}"
        );
        assert_eq!(value["error"]["code"], "forbidden", "body: {value}");
    }
}

#[test]
fn read_and_bridge_tokens_return_403_on_all_six_drift_endpoints() {
    let dir = state_dir("drift-auth-403");
    let server = start_server(&dir);
    let run = create_run(&server, 200);
    let attempt = "00000000-0000-0000-0000-000000000099";

    let reader = client_token(&issue_client(&server, "reader", "read"));
    let (status, body) = http(
        "POST",
        &server.addr,
        "/v1/clients",
        Some(&server.token()),
        Some(
            &json!({
                "name": "worker-bridge",
                "scope": "bridge",
                "role": "worker",
                "attempt": attempt,
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "issue bridge: {body}");
    let bridge = client_token(&serde_json::from_str::<Value>(&body).expect("bridge json"));

    let endpoints = [
        ("POST", format!("/v1/runs/{run}/drift/check"), "{}"),
        (
            "PUT",
            format!("/v1/runs/{run}/drift-policy"),
            r#"{"auto_cancel_on_stale":true}"#,
        ),
        (
            "POST",
            format!("/v1/runs/{run}/attempts/{attempt}/restart"),
            r#"{"mode":"handover"}"#,
        ),
        (
            "POST",
            format!("/v1/runs/{run}/stale/{attempt}/reverify"),
            "{}",
        ),
        (
            "POST",
            format!("/v1/runs/{run}/stale/{attempt}/repair"),
            "{}",
        ),
        (
            "POST",
            format!("/v1/runs/{run}/stale/{attempt}/discard"),
            "{}",
        ),
    ];

    for (role, tok) in [("read", &reader), ("bridge", &bridge)] {
        for (method, path, payload) in &endpoints {
            let (status, body) = http(method, &server.addr, path, Some(tok), Some(payload), &[]);
            assert_eq!(
                status, 403,
                "{role} token must get 403 on {method} {path}: got {status} {body}"
            );
            let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            assert_eq!(value["error"]["code"], "forbidden", "body: {value}");
        }
    }
}

#[test]
fn drift_check_policy_restart_reverify_repair_discard_round_trip() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let task_b = "00000000-0000-0000-0000-000000000002";

    // --- Part 1: policy, drift/check, restart, clean reverify, and SSE events ---
    let (repo, head) = fixture_repo("drift-roundtrip-clean");
    let dir = state_dir("drift-roundtrip-clean-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        300,
        scoped_plan_json(&["calc.py"], &["calc.py"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let (attempt_b, _) = poll_task_attempt(&server, &run, task_b);
    let wt_a = find_worktree(&dir, &attempt_a);
    let wt_b = find_worktree(&dir, &attempt_b);

    // PUT /drift-policy with full then partial update preserving omitted fields.
    let (status, body) = http(
        "PUT",
        &server.addr,
        &format!("/v1/runs/{run}/drift-policy"),
        Some(&token),
        Some(
            &json!({
                "auto_cancel_on_stale": false,
                "max_auto_restarts_per_task": 4,
                "global_config_patterns": ["Cargo.toml"]
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "put policy: {body}");
    let pol_res: Value = serde_json::from_str(&body).expect("policy json");
    assert_eq!(pol_res["policy"]["max_auto_restarts_per_task"], 4);
    assert_eq!(
        pol_res["policy"]["global_config_patterns"],
        json!(["Cargo.toml"])
    );

    let (status, body) = http(
        "PUT",
        &server.addr,
        &format!("/v1/runs/{run}/drift-policy"),
        Some(&token),
        Some(&json!({"auto_cancel_on_stale": true}).to_string()),
        &[],
    );
    assert_eq!(status, 200, "partial put policy: {body}");
    let pol_res: Value = serde_json::from_str(&body).expect("partial policy json");
    assert_eq!(pol_res["policy"]["auto_cancel_on_stale"], true);
    assert_eq!(pol_res["policy"]["max_auto_restarts_per_task"], 4);
    assert_eq!(
        pol_res["policy"]["global_config_patterns"],
        json!(["Cargo.toml"])
    );

    // Turn auto_cancel back off so drift/check marks stale without racing cancel.
    let (status, body) = http(
        "PUT",
        &server.addr,
        &format!("/v1/runs/{run}/drift-policy"),
        Some(&token),
        Some(&json!({"auto_cancel_on_stale": false}).to_string()),
        &[],
    );
    assert_eq!(status, 200, "disable auto_cancel: {body}");

    // Non-conflicting edit in worker A (line 12) vs main repo commit (line 1).
    let wt_a_content = (1..=12)
        .map(|i| {
            if i == 12 {
                "LINE_12 = 999".to_string()
            } else {
                format!("LINE_{i} = {i}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(wt_a.join("calc.py"), wt_a_content).expect("wt_a edit");
    std::fs::write(wt_b.join("calc.py"), "CONFLICT = 2\n").expect("wt_b edit");

    let main_content = (1..=12)
        .map(|i| {
            if i == 1 {
                "LINE_1 = 100".to_string()
            } else {
                format!("LINE_{i} = {i}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(repo.join("calc.py"), main_content).expect("main edit");
    git(&repo, &["add", "calc.py"]);
    git(&repo, &["commit", "-m", "main edits line 1"]);
    let new_head = git(&repo, &["rev-parse", "HEAD"]);

    // Force immediate drift check.
    let (status, body) = post_until_settled(
        &server,
        &token,
        &format!("/v1/runs/{run}/drift/check"),
        "{}",
    );
    assert_eq!(status, 200, "drift check: {body}");
    let check: Value = serde_json::from_str(&body).expect("check json");
    assert_eq!(check["world_state"]["head_ref"], new_head);
    assert!(
        check["changes_recorded"].as_u64().unwrap_or(0) >= 1,
        "changes_recorded: {check}"
    );
    let impacted = check["impacted_attempts"].as_array().expect("impacted");
    assert!(
        impacted.iter().any(|id| id == &attempt_a),
        "attempt_a impacted: {check}"
    );

    // Submit worker A result (clean merge against line 1) -> fenced + Clean probe.
    let crit_a = task_criteria_hash(&server, &run, task_a);
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/attempts/{attempt_a}/results"),
        Some(&token),
        Some(
            &json!({
                "version": 1,
                "attemptId": attempt_a,
                "inputHash": "11".repeat(32),
                "candidatePath": "calc.py",
                "candidateHash": "22".repeat(32),
                "evidencePaths": [],
                "summary": "edited line 12"
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "result A: {body}");
    let _ = crit_a;

    // Reverify A -> Clean probe, no runnable checks -> reverified = true, validity = valid.
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/stale/{attempt_a}/reverify"),
        Some(&token),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 200, "reverify A: {body}");
    let rev: Value = serde_json::from_str(&body).expect("reverify json");
    assert_eq!(rev["has_runnable_checks"], false, "reverify: {rev}");
    assert_eq!(rev["reverified"], true, "reverify: {rev}");
    assert!(rev["probe"]["Clean"].is_object(), "clean probe: {rev}");
    let snap_after_rev = get_snapshot(&server, &run);
    let att_a_after = snap_after_rev["state"]["attempts"]
        .as_array()
        .expect("attempts")
        .iter()
        .find(|a| a["attempt_id"] == attempt_a)
        .expect("att a");
    assert_eq!(
        att_a_after["validity"], "valid",
        "reverified valid: {att_a_after}"
    );

    // Submit worker B result (conflicts on line 1) -> fenced + Conflict probe -> repair!
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/attempts/{attempt_b}/results"),
        Some(&token),
        Some(
            &json!({
                "version": 1,
                "attemptId": attempt_b,
                "inputHash": "33".repeat(32),
                "candidatePath": "calc.py",
                "candidateHash": "44".repeat(32),
                "evidencePaths": [],
                "summary": "conflicting edit"
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "result B: {body}");
    let snap_b = get_snapshot(&server, &run);
    let cand_b = snap_b["state"]["stale_candidates"]
        .as_array()
        .expect("stale_candidates")
        .iter()
        .find(|c| c["attempt_id"] == attempt_b)
        .expect("cand b");
    assert_eq!(cand_b["probe_status"], "conflict", "cand_b: {cand_b}");
    assert_eq!(cand_b["recommended_action"], "repair", "cand_b: {cand_b}");
    assert!(
        cand_b["conflicting_paths"]
            .as_array()
            .expect("conflicts")
            .iter()
            .any(|p| p == "calc.py"),
        "conflicting_paths: {cand_b}"
    );

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/stale/{attempt_b}/repair"),
        Some(&token),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 200, "repair B: {body}");
    let repair_res: Value = serde_json::from_str(&body).expect("repair json");
    let repair_attempt = repair_res["new_attempt"].as_str().expect("new_attempt");
    assert_ne!(repair_attempt, attempt_b);

    // Check SSE stream includes the new drift event kinds.
    let (sse_status, sse_body) = sse_first_bytes(
        &server.addr,
        &format!("/v1/runs/{run}/events/stream?after=0"),
        &token,
        &[],
    );
    assert_eq!(sse_status, 200, "sse status: {sse_body}");
    for kind in [
        "DriftPolicySet",
        "WorldStateObserved",
        "AttemptValidityChanged",
        "DriftReverified",
    ] {
        assert!(sse_body.contains(kind), "SSE missing {kind}: {sse_body}");
    }

    // --- Part 2: restart a live stale attempt and discard a fenced candidate ---
    let (repo2, head2) = fixture_repo("drift-roundtrip-restart");
    let dir2 = state_dir("drift-roundtrip-restart-srv");
    let server2 = start_server_with_scan(&dir2, "200");
    let token2 = server2.token();
    let run2 = setup_repo_run(
        &server2,
        &repo2,
        &head2,
        400,
        scoped_plan_json(&["calc.py"], &["calc.py"]),
    );
    let (live_a, _) = poll_task_attempt(&server2, &run2, task_a);
    let (fenced_b, _) = poll_task_attempt(&server2, &run2, task_b);
    let wt_fenced_b = find_worktree(&dir2, &fenced_b);
    std::fs::write(wt_fenced_b.join("calc.py"), "B = 2\n").expect("wt b edit");

    std::fs::write(repo2.join("calc.py"), "MAIN = 2\n").expect("main2 edit");
    git(&repo2, &["add", "calc.py"]);
    git(&repo2, &["commit", "-m", "main2 drift"]);
    let (status, body) = post_until_settled(
        &server2,
        &token2,
        &format!("/v1/runs/{run2}/drift/check"),
        "{}",
    );
    assert_eq!(status, 200, "drift check 2: {body}");

    // Restart live stale attempt A -> awaiting_cancel = true, then scan settles and queues new_attempt.
    let (status, body) = http(
        "POST",
        &server2.addr,
        &format!("/v1/runs/{run2}/attempts/{live_a}/restart"),
        Some(&token2),
        Some(&json!({"mode": "handover"}).to_string()),
        &[],
    );
    assert_eq!(status, 200, "restart live_a: {body}");
    let restart_res: Value = serde_json::from_str(&body).expect("restart json");
    let new_a = restart_res["new_attempt"]
        .as_str()
        .expect("new_attempt")
        .to_string();
    assert_eq!(
        restart_res["awaiting_cancel"], true,
        "restart: {restart_res}"
    );
    poll_until("restarted attempt queued", || {
        let snap = get_snapshot(&server2, &run2);
        snap["state"]["attempts"]
            .as_array()
            .expect("attempts")
            .iter()
            .any(|a| a["attempt_id"] == new_a)
    });

    // Fence B via /results, then discard it -> task B reopens to Ready.
    let (status, body) = http(
        "POST",
        &server2.addr,
        &format!("/v1/runs/{run2}/attempts/{fenced_b}/results"),
        Some(&token2),
        Some(
            &json!({
                "version": 1,
                "attemptId": fenced_b,
                "inputHash": "55".repeat(32),
                "candidatePath": "calc.py",
                "candidateHash": "66".repeat(32),
                "evidencePaths": [],
                "summary": "to discard"
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "result fenced_b: {body}");
    let (status, body) = http(
        "POST",
        &server2.addr,
        &format!("/v1/runs/{run2}/stale/{fenced_b}/discard"),
        Some(&token2),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 200, "discard fenced_b: {body}");
    let snap2 = get_snapshot(&server2, &run2);
    let cand_discarded = snap2["state"]["stale_candidates"]
        .as_array()
        .expect("stale_candidates")
        .iter()
        .find(|c| c["attempt_id"] == fenced_b)
        .expect("cand discarded");
    assert_eq!(cand_discarded["reuse"], "Discard");
    assert_eq!(cand_discarded["recommended_action"], "discard");
}

#[test]
fn integration_run_returns_404_for_foreign_attempt_and_409_stale_target_on_fresh_drift() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo1, head1) = fixture_repo("drift-int-1");
    let (repo2, head2) = fixture_repo("drift-int-2");
    let dir = state_dir("drift-int-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();

    let run1 = setup_repo_run(
        &server,
        &repo1,
        &head1,
        500,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let run2 = setup_repo_run(
        &server,
        &repo2,
        &head2,
        510,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt1, _) = poll_task_attempt(&server, &run1, task_a);
    let wt1 = find_worktree(&dir, &attempt1);
    std::fs::write(wt1.join("calc.py"), "WORKER = 1\n").expect("worker edit");

    // Foreign attempt belonging to run1 cannot integrate under run2 -> 404.
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run2}/integration/run"),
        Some(&token),
        Some(
            &json!({
                "attempt": attempt1,
                "base": head2,
                "refName": "refs/heads/central-good",
                "expectedParent": head2,
                "approvedPlan": "dd".repeat(32),
                "checks": approved_checks(),
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 404, "foreign attempt must return 404: {body}");

    // Mutate main repo calc.py WITHOUT calling /drift/check first (fresh drift).
    std::fs::write(repo1.join("calc.py"), "FRESH_DRIFT = 1\n").expect("fresh drift");
    git(&repo1, &["add", "calc.py"]);
    git(&repo1, &["commit", "-m", "fresh drift before integration"]);

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run1}/integration/run"),
        Some(&token),
        Some(
            &json!({
                "attempt": attempt1,
                "base": head1,
                "refName": "refs/heads/central-good",
                "expectedParent": head1,
                "approvedPlan": "dd".repeat(32),
                "checks": approved_checks(),
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(
        status, 409,
        "fresh drift must block integration with 409: {status} {body}"
    );
    let err: Value = serde_json::from_str(&body).expect("err json");
    assert_eq!(err["error"]["code"], "stale_target", "body: {err}");
    assert_eq!(
        git(
            &repo1,
            &["rev-parse", "--verify", "refs/heads/central-good"]
        ),
        head1,
        "good ref must remain untouched"
    );
}

#[test]
fn commands_endpoint_record_worker_result_overwrites_forged_candidate_commit_and_fences() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head) = fixture_repo("drift-forged-cmd");
    let dir = state_dir("drift-forged-cmd-srv");
    let server = start_server_with_scan(&dir, "200");
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        600,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let wt_a = find_worktree(&dir, &attempt_a);
    std::fs::write(wt_a.join("calc.py"), "WORKER_LINE = 1\n").expect("wt edit");

    // Introduce fresh drift on main repo without calling /drift/check first.
    std::fs::write(repo.join("calc.py"), "MAIN_DRIFT = 2\n").expect("main drift");
    git(&repo, &["add", "calc.py"]);
    git(&repo, &["commit", "-m", "main drift before forged command"]);

    let criteria_hash = task_criteria_hash(&server, &run, task_a);
    let forged_commit = "000000000000000000000000000000000000dead";
    let (status, receipt) = post_command(
        &server,
        Some(&run),
        610,
        json!({
            "RecordWorkerResult": {
                "attempt": attempt_a,
                "input_hash": "11".repeat(32),
                "candidate_hash": "22".repeat(32),
                "criteria_hash": criteria_hash,
                "candidate_commit": forged_commit,
            }
        }),
    );
    assert_eq!(
        status, 200,
        "RecordWorkerResult via /v1/commands: {receipt}"
    );

    let snap = get_snapshot(&server, &run);
    let cand = snap["state"]["stale_candidates"]
        .as_array()
        .expect("stale_candidates")
        .iter()
        .find(|c| c["attempt_id"] == attempt_a)
        .expect("fenced stale candidate");
    assert_eq!(cand["reason"], "external_drift", "cand: {cand}");
    // Forged commit would have failed probe_clean_apply and yielded "unavailable".
    // Getting "clean" or "conflict" proves daemon overwrote candidate_commit via seal_live.
    assert_eq!(cand["probe_status"], "conflict", "cand: {cand}");

    // Pass verdict must be refused with 409 stale_target while drifted.
    let (status, err) = post_command(
        &server,
        Some(&run),
        611,
        json!({
            "SubmitVerification": {
                "task": task_a,
                "attempt": attempt_a,
                "report": {
                    "subjectHash": "22".repeat(32),
                    "criteriaHash": criteria_hash,
                    "outcome": "Pass",
                    "evidenceIds": ["e1"],
                    "failedCriteria": [],
                    "environment": "test",
                    "checkRefs": [],
                    "verifierThread": "verifier-1",
                    "verifierWroteTrackedSource": false,
                    "sameSessionOverride": true,
                    "findings": "looks good"
                }
            }
        }),
    );
    assert_eq!(status, 409, "Pass must be blocked: {status} {err}");
    assert_eq!(err["error"]["code"], "stale_target", "err: {err}");
}

#[test]
fn read_model_projects_world_state_tasks_attempts_and_stale_candidates() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head) = fixture_repo("drift-read-model");
    let dir = state_dir("drift-read-model-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        700,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let wt_a = find_worktree(&dir, &attempt_a);
    std::fs::write(wt_a.join("calc.py"), "CONFLICT_RM = 1\n").expect("wt edit");

    std::fs::write(repo.join("calc.py"), "MAIN_RM = 2\n").expect("main drift");
    git(&repo, &["add", "calc.py"]);
    git(&repo, &["commit", "-m", "drift for read model"]);

    let (status, body) = post_until_settled(
        &server,
        &token,
        &format!("/v1/runs/{run}/drift/check"),
        "{}",
    );
    assert_eq!(status, 200, "drift check: {body}");
    let (status, body) = post_until_settled(
        &server,
        &token,
        &format!("/v1/runs/{run}/attempts/{attempt_a}/results"),
        &json!({
            "version": 1,
            "attemptId": attempt_a,
            "inputHash": "77".repeat(32),
            "candidatePath": "calc.py",
            "candidateHash": "88".repeat(32),
            "evidencePaths": [],
            "summary": "rm test"
        })
        .to_string(),
    );
    assert_eq!(status, 200, "result: {body}");

    let snap = get_snapshot(&server, &run);
    let state = &snap["state"];

    // Internal maps must never leak.
    let encoded = serde_json::to_string(state).expect("encode state");
    for forbidden in [
        "dirty_digests",
        "pending_stale_restarts",
        "recent_external_changes",
    ] {
        assert!(
            !encoded.contains(forbidden),
            "read model leaked internal field {forbidden}: {encoded}"
        );
    }

    // Run-level world_state and drift_policy.
    let ws = &state["world_state"];
    assert!(ws["revision"].is_u64(), "world_state.revision: {ws}");
    assert!(
        ws["source_kind"].is_string(),
        "world_state.source_kind: {ws}"
    );
    assert!(ws["head_ref"].is_string(), "world_state.head_ref: {ws}");
    assert!(
        ws["dirty_fingerprint"].is_string(),
        "world_state.dirty_fingerprint: {ws}"
    );
    assert!(ws["observed_at"].is_u64(), "world_state.observed_at: {ws}");
    let dp = &state["drift_policy"];
    assert_eq!(dp["auto_cancel_on_stale"], false, "drift_policy: {dp}");
    assert!(
        dp["max_auto_restarts_per_task"].is_u64(),
        "drift_policy: {dp}"
    );
    assert!(
        dp["global_config_patterns"].is_array(),
        "drift_policy: {dp}"
    );

    // Task-level fields.
    let task = state["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .find(|t| t["task_id"] == task_a)
        .expect("task A");
    assert_eq!(task["auto_restarts_used"], 0, "task: {task}");
    assert_eq!(task["drift_blocked"], false, "task: {task}");

    // Attempt-level fields.
    let att = state["attempts"]
        .as_array()
        .expect("attempts")
        .iter()
        .find(|a| a["attempt_id"] == attempt_a)
        .expect("attempt A");
    assert_eq!(att["validity"], "stale", "attempt: {att}");
    assert_eq!(att["drift_reason"], "direct_path_overlap", "attempt: {att}");
    assert_eq!(att["drift_source"], "repository_head", "attempt: {att}");
    assert!(
        att["drifted_paths"]
            .as_array()
            .expect("drifted_paths")
            .iter()
            .any(|p| p == "calc.py"),
        "attempt: {att}"
    );
    assert!(att["base_world_revision"].is_u64(), "attempt: {att}");
    assert!(
        att["detected_at_world_revision"].is_u64(),
        "attempt detected_at_world_revision: {att}"
    );
    assert_eq!(att["auto_cancel_requested"], false, "attempt: {att}");
    assert_eq!(att["recommended_action"], "repair", "attempt: {att}");

    // Stale-candidate-level fields.
    let cand = state["stale_candidates"]
        .as_array()
        .expect("stale_candidates")
        .iter()
        .find(|c| c["attempt_id"] == attempt_a)
        .expect("cand A");
    assert_eq!(cand["reason"], "external_drift", "cand: {cand}");
    assert_eq!(cand["drift_source"], "repository_head", "cand: {cand}");
    assert!(
        cand["drifted_paths"]
            .as_array()
            .expect("drifted_paths")
            .iter()
            .any(|p| p == "calc.py"),
        "cand: {cand}"
    );
    assert!(cand["base_world_revision"].is_u64(), "cand: {cand}");
    assert!(cand["detected_at_world_revision"].is_u64(), "cand: {cand}");
    assert_eq!(
        att["detected_at_world_revision"], cand["detected_at_world_revision"],
        "attempt and candidate detected_at_world_revision must match: att={att} cand={cand}"
    );
    assert_eq!(cand["probe_status"], "conflict", "cand: {cand}");
    assert!(
        cand["conflicting_paths"]
            .as_array()
            .expect("conflicting_paths")
            .iter()
            .any(|p| p == "calc.py"),
        "cand: {cand}"
    );
    assert_eq!(cand["has_runnable_checks"], false, "cand: {cand}");
    assert_eq!(cand["recommended_action"], "repair", "cand: {cand}");
}

#[test]
fn cors_preflight_allows_put_for_drift_policy() {
    let dir = state_dir("drift-cors-put");
    let origin = "http://localhost:3000";
    std::fs::write(
        dir.join("origins.json"),
        json!({"origins": [origin]}).to_string(),
    )
    .expect("write origins.json");
    let server = start_server(&dir);

    let (status, head, _body) = http_full(
        "OPTIONS",
        &server.addr,
        "/v1/runs/00000000-0000-0000-0000-000000000001/drift-policy",
        None,
        None,
        &[("Origin", origin), ("Access-Control-Request-Method", "PUT")],
    );
    assert_eq!(status, 204, "preflight status: {head}");
    let allow_methods = head
        .lines()
        .find(|l| {
            l.to_ascii_lowercase()
                .starts_with("access-control-allow-methods:")
        })
        .expect("allow-methods header");
    assert!(
        allow_methods.to_ascii_uppercase().contains("PUT"),
        "allow-methods must include PUT: {allow_methods}"
    );
}

#[test]
fn commands_endpoint_record_worker_result_replay_returns_receipt_and_conflict_on_changed_hash() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head) = fixture_repo("drift-cmd-replay");
    let dir = state_dir("drift-cmd-replay-srv");
    let server = start_server_with_scan(&dir, "200");
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        800,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let wt_a = find_worktree(&dir, &attempt_a);
    std::fs::write(wt_a.join("calc.py"), "REPLAY_WORK = 1\n").expect("wt edit");

    let criteria_hash = task_criteria_hash(&server, &run, task_a);
    let first_cmd = json!({
        "RecordWorkerResult": {
            "attempt": attempt_a,
            "input_hash": "11".repeat(32),
            "candidate_hash": "22".repeat(32),
            "criteria_hash": criteria_hash,
            "candidate_commit": "000000000000000000000000000000000000cafe",
        }
    });
    let (status, first_receipt) = post_command(&server, Some(&run), 810, first_cmd);
    assert_eq!(status, 200, "first RecordWorkerResult: {first_receipt}");

    // Same command_id on Git-backed worktree replays original receipt even with a different forged commit.
    let replay_cmd = json!({
        "RecordWorkerResult": {
            "attempt": attempt_a,
            "input_hash": "11".repeat(32),
            "candidate_hash": "22".repeat(32),
            "criteria_hash": criteria_hash,
            "candidate_commit": "000000000000000000000000000000000000beef",
        }
    });
    let (status, replay_receipt) = post_command(&server, Some(&run), 810, replay_cmd);
    assert_eq!(status, 200, "replay must return 200: {replay_receipt}");
    assert_eq!(
        replay_receipt, first_receipt,
        "replay must return exact original receipt"
    );

    // Same command_id with changed candidate_hash must still fail with 409 command_conflict.
    let conflict_cmd = json!({
        "RecordWorkerResult": {
            "attempt": attempt_a,
            "input_hash": "11".repeat(32),
            "candidate_hash": "99".repeat(32),
            "criteria_hash": criteria_hash,
            "candidate_commit": null,
        }
    });
    let (status, conflict_err) = post_command(&server, Some(&run), 810, conflict_cmd);
    assert_eq!(status, 409, "changed hash must conflict: {conflict_err}");
    assert_eq!(
        conflict_err["error"]["code"], "command_conflict",
        "err: {conflict_err}"
    );
}

#[test]
fn missing_previously_observed_repo_fails_closed_with_503() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head) = fixture_repo("drift-missing-repo");
    let dir = state_dir("drift-missing-repo-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();

    // Unobserved synthetic path returns 200 with observer_available: false.
    let (status, receipt) = post_command(
        &server,
        None,
        900,
        json!({"CreateRun": {"goal": "synthetic", "repository": "/tmp/central-nonexistent-repo-xyz"}}),
    );
    assert_eq!(status, 200, "create synthetic run: {receipt}");
    let synth_run = receipt["run_id"].as_str().expect("run id").to_string();
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{synth_run}/drift/check"),
        Some(&token),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 200, "synthetic drift check: {body}");
    let synth_check: Value = serde_json::from_str(&body).expect("synth check json");
    assert_eq!(
        synth_check["observer_available"], false,
        "synth check: {synth_check}"
    );

    // Real repo: observe once so world_state is populated, then move it away.
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        910,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let (status, body) = post_until_settled(
        &server,
        &token,
        &format!("/v1/runs/{run}/drift/check"),
        "{}",
    );
    assert_eq!(status, 200, "initial drift check: {body}");
    let init_check: Value = serde_json::from_str(&body).expect("init check json");
    assert_eq!(
        init_check["observer_available"], true,
        "init check: {init_check}"
    );

    let moved_repo = repo.with_file_name("repo-moved");
    std::fs::rename(&repo, &moved_repo).expect("move repo away");

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/drift/check"),
        Some(&token),
        Some("{}"),
        &[],
    );
    assert_eq!(status, 503, "drift/check must fail closed: {status} {body}");
    let err: Value = serde_json::from_str(&body).expect("err json");
    assert_eq!(err["error"]["code"], "capability_unavailable", "err: {err}");

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/integration/run"),
        Some(&token),
        Some(
            &json!({
                "attempt": attempt_a,
                "base": head,
                "refName": "refs/heads/central-good",
                "expectedParent": head,
                "approvedPlan": "dd".repeat(32),
                "checks": approved_checks(),
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(
        status, 503,
        "integration/run must fail closed: {status} {body}"
    );
    let err: Value = serde_json::from_str(&body).expect("err json");
    assert_eq!(err["error"]["code"], "capability_unavailable", "err: {err}");

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/attempts/{attempt_a}/results"),
        Some(&token),
        Some(
            &json!({
                "version": 1,
                "attemptId": attempt_a,
                "inputHash": "11".repeat(32),
                "candidatePath": "calc.py",
                "candidateHash": "22".repeat(32),
                "evidencePaths": [],
                "summary": "missing repo check"
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 503, "results must fail closed: {status} {body}");
    let err: Value = serde_json::from_str(&body).expect("err json");
    assert_eq!(err["error"]["code"], "capability_unavailable", "err: {err}");

    let _ = std::fs::rename(&moved_repo, &repo);
}

#[test]
fn integration_run_records_sibling_promotion_external_change() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head) = fixture_repo("drift-http-sibling-promo");
    let dir = state_dir("drift-http-sibling-promo-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();
    let run = setup_repo_run(
        &server,
        &repo,
        &head,
        940,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_a, _) = poll_task_attempt(&server, &run, task_a);
    let wt_a = find_worktree(&dir, &attempt_a);
    std::fs::write(wt_a.join("calc.py"), "PROMOTED = 42\n").expect("worker edit");

    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/integration/run"),
        Some(&token),
        Some(
            &json!({
                "attempt": attempt_a,
                "base": head,
                "refName": "refs/heads/central-good",
                "expectedParent": head,
                "approvedPlan": "dd".repeat(32),
                "checks": approved_checks(),
            })
            .to_string(),
        ),
        &[],
    );
    assert_eq!(status, 200, "integration/run failed: {status} {body}");

    let snap = get_snapshot(&server, &run);
    let events = snap["events"].as_array().expect("events array");
    let sibling_events: Vec<&Value> = events
        .iter()
        .filter(|e| {
            e["kind"] == "WorldStateObserved" && e["payload"]["source_kind"] == "sibling_promotion"
        })
        .collect();
    assert!(
        !sibling_events.is_empty(),
        "expected sibling_promotion WorldStateObserved event after HTTP integration/run, got: {events:?}"
    );
    assert_eq!(
        snap["state"]["world_state"]["source_kind"],
        "sibling_promotion"
    );
    assert!(
        sibling_events[0]["payload"]["touched_paths_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "expected promoted commit diff path count >= 1, got: {:?}",
        sibling_events[0]
    );
}

#[test]
fn restart_syncs_observed_head_so_new_attempt_starts_valid() {
    let task_a = "00000000-0000-0000-0000-000000000001";
    let (repo, head_c1) = fixture_repo("drift-http-restart-head-sync");
    let dir = state_dir("drift-http-restart-head-sync-srv");
    let server = start_server_with_scan(&dir, "200");
    let token = server.token();
    let run = setup_repo_run(
        &server,
        &repo,
        &head_c1,
        950,
        scoped_plan_json(&["calc.py"], &["notes.txt"]),
    );
    let (attempt_1, _) = poll_task_attempt(&server, &run, task_a);
    let snap_before = get_snapshot(&server, &run);
    let att_1_before = snap_before["state"]["attempts"]
        .as_array()
        .expect("attempts")
        .iter()
        .find(|a| a["attempt_id"] == attempt_1)
        .expect("attempt 1");
    assert_eq!(att_1_before["validity"], "valid");

    // Move HEAD externally on calc.py without calling /sync manually.
    std::fs::write(repo.join("calc.py"), "EXTERNAL_HEAD = 2\n").expect("write c2");
    git(&repo, &["add", "calc.py"]);
    git(&repo, &["commit", "-m", "external c2"]);
    let head_c2 = git(&repo, &["rev-parse", "HEAD"]);
    assert_ne!(head_c1, head_c2);

    let (status, body) = post_until_settled(
        &server,
        &token,
        &format!("/v1/runs/{run}/drift/check"),
        "{}",
    );
    assert_eq!(status, 200, "drift check: {body}");
    let check: Value = serde_json::from_str(&body).expect("check json");
    let expected_world_rev = check["world_state"]["revision"]
        .as_u64()
        .expect("world rev");
    assert_eq!(check["world_state"]["head_ref"], head_c2);

    // Restart attempt 1 without calling POST /sync first.
    let (status, body) = http(
        "POST",
        &server.addr,
        &format!("/v1/runs/{run}/attempts/{attempt_1}/restart"),
        Some(&token),
        Some(r#"{"mode":"handover"}"#),
        &[],
    );
    assert_eq!(status, 200, "restart: {status} {body}");
    let restart_res: Value = serde_json::from_str(&body).expect("restart json");
    let new_attempt = restart_res["new_attempt"]
        .as_str()
        .expect("new_attempt")
        .to_string();
    assert_eq!(
        restart_res["synced_commit"].as_str(),
        Some(head_c2.as_str()),
        "restart must sync observed HEAD C2: {restart_res}"
    );

    // Wait for settlement and dispatch of the restarted attempt onto C2.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let snap = get_snapshot(&server, &run);
        if let Some(att2) = snap["state"]["attempts"]
            .as_array()
            .and_then(|arr| arr.iter().find(|a| a["attempt_id"] == new_attempt))
        {
            if att2["status"] == "Running" {
                assert_eq!(
                    att2["base_world_revision"].as_u64(),
                    Some(expected_world_rev),
                    "new attempt must anchor at world rev {expected_world_rev}, got: {att2}"
                );
                assert_eq!(
                    att2["validity"], "valid",
                    "new attempt must start valid on synced C2, got: {att2}"
                );
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "restarted attempt {new_attempt} did not reach Running in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}
