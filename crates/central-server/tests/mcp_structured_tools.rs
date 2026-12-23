#[path = "common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use central_application::ports::workspace::{SnapshotRequest, WorkspaceManager, WorkspaceRequest};
use central_application::ports::{
    Clock, IdSource, McpBridgeHost, McpLeaseHandle, McpLeaseRole, Store,
};
use central_domain::{
    Actor, ActorId, AttemptId, AttemptSession, Command as DomainCommand, CommandEnvelope,
    ContentHash, RunId, TaskId, TaskStatus,
};
use central_infrastructure::artifacts::FilesystemArtifactStore;
use central_infrastructure::storage::DuckDbStore;
use central_infrastructure::workspace::{DaemonSyncIntake, GitWorkspaceManager};
use central_server::http::{router, AppState};
use central_server::mcp::CentralMcpHost;
use serde_json::{json, Value};

struct Harness {
    addr: String,
    store: Arc<dyn Store>,
    workspace: Arc<GitWorkspaceManager>,
    mcp_host: Arc<CentralMcpHost>,
    ids: Arc<dyn IdSource>,
    clock: Arc<dyn Clock>,
    actor: Actor,
    _server_task: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self._server_task.abort();
    }
}

fn build_harness(dir: &Path) -> Harness {
    let db_path = dir.join("central.duckdb");
    let store: Arc<dyn Store> = Arc::new(DuckDbStore::open(&db_path).expect("open store"));
    let artifact_root = dir.join("artifacts");
    let artifacts =
        Arc::new(FilesystemArtifactStore::open(&artifact_root).expect("artifact store"));
    let workspace = Arc::new(GitWorkspaceManager::open(dir).expect("workspace manager"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind std listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let listener = tokio::net::TcpListener::from_std(listener).expect("tokio listener");

    let mcp_host = Arc::new(CentralMcpHost::new(addr));
    let clock: Arc<dyn Clock> = Arc::new(central_server::bootstrap::SystemClock);
    let ids: Arc<dyn IdSource> = Arc::new(central_server::bootstrap::UuidIds);
    let actor = Actor::user(ActorId::from_u128(1));
    let state = AppState {
        state_dir: dir.to_path_buf(),
        store: Arc::clone(&store),
        actor: actor.clone(),
        token: "owner-token-for-test".to_string(),
        clock: Arc::clone(&clock),
        ids: Arc::clone(&ids),
        agent: Arc::new(central_server::bootstrap::UnavailableGateway),
        providers: vec![],
        sync_intake: Arc::new(DaemonSyncIntake::new(dir.to_path_buf())),
        artifact_root,
        artifacts,
        instance_epoch: "test-epoch".to_string(),
        origins: vec![format!("http://{addr}")],
        secrets: Arc::new(central_application::inbox::SecretVault::new()),
        fake_agent_enabled: false,
        fake_counts: None,
        shutdown: Arc::new(Mutex::new(None)),
        scan_notify: Arc::new(tokio::sync::Notify::new()),
        workspace: Arc::clone(&workspace),
        mcp_host: Arc::clone(&mcp_host),
        world_observer: None,
        drift_urgent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    Harness {
        addr: addr.to_string(),
        store,
        workspace,
        mcp_host,
        ids,
        clock,
        actor,
        _server_task: handle,
    }
}

fn runtime_for(h: &Harness, run_id: RunId) -> central_application::Runtime {
    central_application::Runtime::new(
        Arc::clone(&h.store),
        Arc::clone(&h.clock),
        Arc::clone(&h.ids),
        Arc::new(central_server::bootstrap::UnavailableGateway),
        run_id,
    )
}

fn init_mcp_and_attach(h: &Harness, role: McpLeaseRole) -> (McpLeaseHandle, String) {
    let lease = h.mcp_host.mint_lease(role).expect("mint lease");
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test-harness", "version": "1.0" }
        }
    })
    .to_string();
    let (status, head, body) = common::http_full(
        "POST",
        &h.addr,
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
        .expect("Mcp-Session-Id header");
    h.mcp_host.attach_turn(&lease.lease_id, "turn-1");
    (lease, session_id)
}

fn mcp_call(addr: &str, token: &str, session_id: &str, name: &str, arguments: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments
        }
    })
    .to_string();
    let (status, resp) = common::http(
        "POST",
        addr,
        "/mcp/central",
        Some(token),
        Some(&body),
        &[("Mcp-Session-Id", session_id)],
    );
    assert_eq!(status, 200, "tools/call {name}: {resp}");
    serde_json::from_str(&resp).expect("valid json-rpc response")
}

fn mcp_list_tools(addr: &str, token: &str, session_id: &str) -> Vec<String> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/list",
        "params": {}
    })
    .to_string();
    let (status, resp) = common::http(
        "POST",
        addr,
        "/mcp/central",
        Some(token),
        Some(&body),
        &[("Mcp-Session-Id", session_id)],
    );
    assert_eq!(status, 200, "tools/list: {resp}");
    let json: Value = serde_json::from_str(&resp).expect("tools/list json");
    json["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

fn init_git_repo(dir: &Path) -> (PathBuf, String) {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).expect("create repo dir");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "test@central.local"]);
    run_git(&["config", "user.name", "Central Test"]);
    std::fs::write(repo.join("README.md"), "# test\n").expect("write readme");
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "initial commit"]);
    let head = run_git(&["rev-parse", "HEAD"]);
    (repo, head)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leader_plan_tool_enforces_discuss_isolation_dag_validation_and_pending_only() {
    let dir = common::state_dir("mcp-leader-tools");
    let h = build_harness(&dir);
    let run_id = RunId::from_u128(1001);

    runtime_for(&h, run_id)
        .execute(
            h.actor.clone(),
            CommandEnvelope {
                id: h.ids.next_command_id(),
                expected_revision: None,
                command: DomainCommand::CreateRun {
                    goal: "Structured MCP plan".to_string(),
                    repository: dir.to_string_lossy().into_owned(),
                },
            },
        )
        .await
        .expect("create run");

    let valid_plan: Value = serde_json::from_str(&common::plan_json()).expect("fixture plan");

    // 1. LeaderDiscuss cannot list or call central_propose_plan.
    let (discuss_lease, discuss_sid) = init_mcp_and_attach(
        &h,
        McpLeaseRole::LeaderDiscuss {
            run_id,
            turn_seq: 1,
            allow_consult: false,
        },
    );
    let discuss_tools = mcp_list_tools(&h.addr, &discuss_lease.endpoint.bearer_token, &discuss_sid);
    assert!(
        !discuss_tools.contains(&"central_propose_plan".to_string()),
        "LeaderDiscuss must not expose central_propose_plan: {discuss_tools:?}"
    );
    let resp = mcp_call(
        &h.addr,
        &discuss_lease.endpoint.bearer_token,
        &discuss_sid,
        "central_propose_plan",
        json!({
            "version": 1,
            "message": "Trying to sneak a plan during Discuss",
            "proposal": valid_plan
        }),
    );
    assert_eq!(resp["result"]["isError"], true);
    let state = h.store.load(run_id).await.expect("load").expect("run");
    assert!(
        state.pending_plan.is_none(),
        "LeaderDiscuss call must not create pending_plan"
    );

    // 2. LeaderPlan with cyclic DAG -> isError: true with actionable reason.
    let (plan_lease, plan_sid) = init_mcp_and_attach(
        &h,
        McpLeaseRole::LeaderPlan {
            run_id,
            turn_seq: 2,
            revise: false,
            allow_consult: false,
        },
    );
    let plan_tools = mcp_list_tools(&h.addr, &plan_lease.endpoint.bearer_token, &plan_sid);
    assert!(plan_tools.contains(&"central_propose_plan".to_string()));
    assert!(plan_tools.contains(&"central_record_handover".to_string()));

    let cyclic_plan = json!({
        "version": 1,
        "goal": "Cyclic DAG",
        "tasks": [
            {
                "id": "00000000-0000-0000-0000-000000000001",
                "kind": "implementation",
                "objective": "A",
                "inputs": [],
                "scope": [],
                "outOfScope": [],
                "dependsOn": ["00000000-0000-0000-0000-000000000002"],
                "dataDependsOn": [],
                "outputs": [],
                "verify": { "method": "check", "criteria": ["ok"] },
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
                "objective": "B",
                "inputs": [],
                "scope": [],
                "outOfScope": [],
                "dependsOn": ["00000000-0000-0000-0000-000000000001"],
                "dataDependsOn": [],
                "outputs": [],
                "verify": { "method": "check", "criteria": ["ok"] },
                "evidence": [],
                "profileId": null,
                "permissions": [],
                "maxRepairRounds": 2,
                "requiresApproval": [],
                "handover": ""
            }
        ]
    });
    let cyclic_resp = mcp_call(
        &h.addr,
        &plan_lease.endpoint.bearer_token,
        &plan_sid,
        "central_propose_plan",
        json!({
            "version": 1,
            "message": "Invalid cyclic plan",
            "proposal": cyclic_plan
        }),
    );
    assert_eq!(cyclic_resp["result"]["isError"], true);
    let err_text = cyclic_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        err_text.to_ascii_lowercase().contains("cycle"),
        "expected cycle diagnostic, got: {err_text}"
    );

    // 3. LeaderPlan with empty criteria -> isError: true.
    let no_criteria_plan = json!({
        "version": 1,
        "goal": "Missing criteria",
        "tasks": [
            {
                "id": "00000000-0000-0000-0000-000000000001",
                "kind": "implementation",
                "objective": "A",
                "inputs": [],
                "scope": [],
                "outOfScope": [],
                "dependsOn": [],
                "dataDependsOn": [],
                "outputs": [],
                "verify": { "method": "check", "criteria": [] },
                "evidence": [],
                "profileId": null,
                "permissions": [],
                "maxRepairRounds": 2,
                "requiresApproval": [],
                "handover": ""
            }
        ]
    });
    let criteria_resp = mcp_call(
        &h.addr,
        &plan_lease.endpoint.bearer_token,
        &plan_sid,
        "central_propose_plan",
        json!({
            "version": 1,
            "message": "Missing verify criteria",
            "proposal": no_criteria_plan
        }),
    );
    assert_eq!(criteria_resp["result"]["isError"], true);

    // 4. Valid plan -> commits pending_plan, active_plan remains None, lease records proposal_committed.
    let ok_resp = mcp_call(
        &h.addr,
        &plan_lease.endpoint.bearer_token,
        &plan_sid,
        "central_propose_plan",
        json!({
            "version": 1,
            "message": "Valid plan proposal",
            "proposal": valid_plan
        }),
    );
    assert!(
        !ok_resp["result"]["isError"].as_bool().unwrap_or(false),
        "resp: {ok_resp}"
    );
    let tool_payload: Value =
        serde_json::from_str(ok_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("tool json");
    assert_eq!(tool_payload["status"], "pending");
    assert_eq!(tool_payload["task_count"], 2);

    let after = h.store.load(run_id).await.expect("load").expect("run");
    let pending_hash = after.pending_plan.expect("pending_plan set");
    assert!(
        after.active_plan.is_none(),
        "central_propose_plan must never auto-approve"
    );
    assert_eq!(tool_payload["plan_hash"], pending_hash.to_string());
    assert_eq!(
        h.mcp_host.proposal_committed(&plan_lease.lease_id),
        Some(pending_hash)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_handover_and_verifier_tools_enforce_isolation_seal_and_worktree_cleanliness() {
    let dir = common::state_dir("mcp-worker-verifier");
    let (repo, head) = init_git_repo(&dir);
    let h = build_harness(&dir);
    let run_id = RunId::from_u128(2002);
    let sys = Actor::system(h.actor.id);

    runtime_for(&h, run_id)
        .execute(
            h.actor.clone(),
            CommandEnvelope {
                id: h.ids.next_command_id(),
                expected_revision: None,
                command: DomainCommand::CreateRun {
                    goal: "Worker and Verifier MCP".to_string(),
                    repository: repo.to_string_lossy().into_owned(),
                },
            },
        )
        .await
        .expect("create run");

    let plan: central_domain::PlanDocumentV1 =
        serde_json::from_str(&common::plan_json()).expect("plan");
    runtime_for(&h, run_id)
        .execute(
            h.actor.clone(),
            CommandEnvelope {
                id: h.ids.next_command_id(),
                expected_revision: None,
                command: DomainCommand::ProposePlan { plan },
            },
        )
        .await
        .expect("propose");

    let run_state = h.store.load(run_id).await.expect("load").expect("run");
    let plan_hash = run_state.pending_plan.expect("pending hash");
    runtime_for(&h, run_id)
        .execute(
            h.actor.clone(),
            CommandEnvelope {
                id: h.ids.next_command_id(),
                expected_revision: Some(run_state.revision),
                command: DomainCommand::ApprovePlan { plan_hash },
            },
        )
        .await
        .expect("approve");

    let task_id: TaskId = "00000000-0000-0000-0000-000000000001".parse().unwrap();
    let attempt_a = AttemptId::from_u128(0xA1);
    let attempt_b = AttemptId::from_u128(0xB2);

    // Queue, StartDispatch, AttemptRunning for attempt A.
    for cmd in [
        DomainCommand::QueueAttempt {
            attempt: attempt_a,
            task: task_id,
            input: "implement task A".to_string(),
            resources: vec![],
            max_parallel: 1,
        },
        DomainCommand::StartDispatch {
            attempt: attempt_a,
            base_world: None,
            declared_scope: Vec::new(),
        },
        DomainCommand::AttemptRunning {
            attempt: attempt_a,
            session: AttemptSession {
                provider: "codex".to_string(),
                instance_epoch: "test-epoch".to_string(),
                thread_id: "worker-thread-a".to_string(),
            },
        },
        DomainCommand::RecordObservation {
            observation: central_domain::Observation {
                attempt_id: attempt_a,
                provider_epoch: "test".to_string(),
                dedup_key: "obs-backed-1".to_string(),
                outcome: None,
                detail: "unit test passed".to_string(),
            },
        },
    ] {
        runtime_for(&h, run_id)
            .execute(
                sys.clone(),
                CommandEnvelope {
                    id: h.ids.next_command_id(),
                    expected_revision: None,
                    command: cmd,
                },
            )
            .await
            .expect("setup attempt A");
    }

    // Create a real detached worktree for attempt_a so we can test git dirty check on Verifier!
    let input_snap = h
        .workspace
        .snapshot(SnapshotRequest {
            repo_root: repo.to_string_lossy().into_owned(),
            commit: head.clone(),
            selected_dirty_paths: vec![],
        })
        .await
        .expect("snapshot");
    let wt = h
        .workspace
        .create(WorkspaceRequest {
            attempt_id: attempt_a,
            input: input_snap,
        })
        .await
        .expect("create worktree");
    let wt_path = PathBuf::from(&wt.worktree);

    let (worker_lease, worker_sid) = init_mcp_and_attach(
        &h,
        McpLeaseRole::Worker {
            run_id,
            attempt_id: attempt_a,
        },
    );

    // 1. Worker attempt A submitting foreign attempt B -> rejected.
    let foreign_resp = mcp_call(
        &h.addr,
        &worker_lease.endpoint.bearer_token,
        &worker_sid,
        "central_report_result",
        json!({
            "version": 1,
            "attemptId": attempt_b.to_string(),
            "inputHash": "input-a",
            "candidatePath": "out/result.txt",
            "candidateHash": "cand-a",
            "evidencePaths": [],
            "summary": "wrong attempt"
        }),
    );
    assert_eq!(foreign_resp["result"]["isError"], true);

    // 2. Worker escaping candidatePath -> rejected.
    let escape_resp = mcp_call(
        &h.addr,
        &worker_lease.endpoint.bearer_token,
        &worker_sid,
        "central_report_result",
        json!({
            "version": 1,
            "attemptId": attempt_a.to_string(),
            "inputHash": "input-a",
            "candidatePath": "../escape.txt",
            "candidateHash": "cand-a",
            "evidencePaths": [],
            "summary": "path escape"
        }),
    );
    assert_eq!(escape_resp["result"]["isError"], true);

    // 3. Worker valid report -> AwaitingVerification.
    let report_resp = mcp_call(
        &h.addr,
        &worker_lease.endpoint.bearer_token,
        &worker_sid,
        "central_report_result",
        json!({
            "version": 1,
            "attemptId": attempt_a.to_string(),
            "inputHash": "input-a",
            "candidatePath": "candidates/a.json",
            "candidateHash": "cand-a",
            "evidencePaths": ["logs/test.log"],
            "summary": "task A implemented cleanly"
        }),
    );
    assert!(
        !report_resp["result"]["isError"].as_bool().unwrap_or(false),
        "report: {report_resp}"
    );
    let seal_json: Value = serde_json::from_str(
        report_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("seal json");
    assert_eq!(seal_json["status"], "awaiting_verification");
    let criteria_hash = seal_json["criteria_hash"].as_str().unwrap().to_string();

    // 4. Worker handover separates backed claims vs unbacked claims.
    let handover_resp = mcp_call(
        &h.addr,
        &worker_lease.endpoint.bearer_token,
        &worker_sid,
        "central_record_handover",
        json!({
            "predecessor": attempt_a.to_string(),
            "input": "implement task A",
            "claims": [
                { "text": "tests pass", "evidenceId": "obs-backed-1" },
                { "text": "invented unbacked claim", "evidenceId": null },
                { "text": "fake evidence id", "evidenceId": "nonexistent-obs" }
            ],
            "artifacts": [],
            "nextStep": "run independent verifier"
        }),
    );
    assert!(
        !handover_resp["result"]["isError"]
            .as_bool()
            .unwrap_or(false),
        "handover: {handover_resp}"
    );
    let ho_json: Value = serde_json::from_str(
        handover_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("handover json");
    assert_eq!(ho_json["verified_facts"], json!(["tests pass"]));
    assert_eq!(
        ho_json["unverified_notes"],
        json!(["invented unbacked claim", "fake evidence id"])
    );

    // 5. Verifier checks.
    let (verifier_lease, verifier_sid) = init_mcp_and_attach(
        &h,
        McpLeaseRole::Verifier {
            run_id,
            task_id,
            attempt_id: attempt_a,
            worker_thread: "worker-thread-a".to_string(),
        },
    );

    // 5a. Mismatched criteriaHash -> isError: true.
    let bad_criteria_resp = mcp_call(
        &h.addr,
        &verifier_lease.endpoint.bearer_token,
        &verifier_sid,
        "central_submit_verdict",
        json!({
            "task": task_id.to_string(),
            "attempt": attempt_a.to_string(),
            "verdict": {
                "version": 1,
                "subjectHash": "cand-a",
                "criteriaHash": ContentHash::from_hex("wrong-criteria").to_string(),
                "outcome": "pass",
                "evidenceIds": ["input-a"],
                "findings": "looks good"
            },
            "context": {
                "environment": "local-test",
                "checkRefs": ["check-1"],
                "failedCriteria": []
            }
        }),
    );
    assert_eq!(bad_criteria_resp["result"]["isError"], true);

    // 5b. Dirty worktree on disk (even when model sets verifierWroteTrackedSource = false) -> isError: true.
    std::fs::write(
        wt_path.join("README.md"),
        "# verifier touched tracked file!\n",
    )
    .expect("modify tracked file");
    let dirty_resp = mcp_call(
        &h.addr,
        &verifier_lease.endpoint.bearer_token,
        &verifier_sid,
        "central_submit_verdict",
        json!({
            "task": task_id.to_string(),
            "attempt": attempt_a.to_string(),
            "verdict": {
                "version": 1,
                "subjectHash": "cand-a",
                "criteriaHash": criteria_hash,
                "outcome": "pass",
                "evidenceIds": ["input-a"],
                "findings": "clean pass claim while worktree dirty"
            },
            "context": {
                "environment": "local-test",
                "checkRefs": ["check-1"],
                "failedCriteria": [],
                "verifierWroteTrackedSource": false
            }
        }),
    );
    assert_eq!(
        dirty_resp["result"]["isError"], true,
        "dirty worktree must reject verdict"
    );

    // Clean worktree back to HEAD.
    std::fs::write(wt_path.join("README.md"), "# test\n").expect("restore tracked file");

    // 5c. Explicit verifierWroteTrackedSource = true -> isError: true.
    let wrote_resp = mcp_call(
        &h.addr,
        &verifier_lease.endpoint.bearer_token,
        &verifier_sid,
        "central_submit_verdict",
        json!({
            "task": task_id.to_string(),
            "attempt": attempt_a.to_string(),
            "verdict": {
                "version": 1,
                "subjectHash": "cand-a",
                "criteriaHash": criteria_hash,
                "outcome": "pass",
                "evidenceIds": ["input-a"],
                "findings": "verifier admitted editing source"
            },
            "context": {
                "environment": "local-test",
                "checkRefs": ["check-1"],
                "failedCriteria": [],
                "verifierWroteTrackedSource": true
            }
        }),
    );
    assert_eq!(wrote_resp["result"]["isError"], true);

    // 5d. Valid pass verdict (even if model attempts to spoof verifierThread=worker-thread-a & sameSessionOverride=true)
    //     succeeds because server overrides verifier_thread with mcp-verifier:<lease_id> and same_session_override=false.
    let pass_resp = mcp_call(
        &h.addr,
        &verifier_lease.endpoint.bearer_token,
        &verifier_sid,
        "central_submit_verdict",
        json!({
            "task": task_id.to_string(),
            "attempt": attempt_a.to_string(),
            "verdict": {
                "version": 1,
                "subjectHash": "cand-a",
                "criteriaHash": criteria_hash,
                "outcome": "pass",
                "evidenceIds": ["input-a"],
                "findings": "verified independently"
            },
            "context": {
                "verifierThread": "worker-thread-a",
                "environment": "local-test",
                "checkRefs": ["check-1"],
                "failedCriteria": [],
                "sameSessionOverride": true
            }
        }),
    );
    assert!(
        !pass_resp["result"]["isError"].as_bool().unwrap_or(false),
        "pass verdict: {pass_resp}"
    );
    let v_json: Value =
        serde_json::from_str(pass_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("verdict json");
    assert_eq!(v_json["status"], "Succeeded");

    let final_state = h.store.load(run_id).await.expect("load").expect("run");
    assert_eq!(final_state.tasks[&task_id].status, TaskStatus::Succeeded);
}
