use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, McpEndpoint, OpenSession, ProcessIdentity, ProcessSpec, ProcessState, SendTurn,
    DELIVERY_PULL_FEATURE, MCP_READ_ONLY_UNSUPPORTED_FEATURE, MCP_STREAMABLE_HTTP_FEATURE,
    WORKSPACE_READ_ONLY_FEATURE,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{
    preview_hash_for, AttemptId, CommandId, ProfileId, ResolvedProfile, Timestamp,
};
use central_infrastructure::agy::{
    check_supported_version, parse_cli_version, AgyConfig, AgyGateway,
};
use central_infrastructure::process::{PipedSpawner, PipedStdio};
use serde_json::{json, Value};
use tokio::io::{duplex, split, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

struct MockProcess {
    stdios: Mutex<Vec<PipedStdio>>,
    spawned: Mutex<Vec<ProcessSpec>>,
    terminated: Mutex<Vec<ProcessIdentity>>,
}

impl MockProcess {
    fn new(stdios: Vec<PipedStdio>) -> Self {
        Self {
            stdios: Mutex::new(stdios),
            spawned: Mutex::new(Vec::new()),
            terminated: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl ProcessSupervisor for MockProcess {
    async fn spawn(&self, _: &ProcessSpec) -> Result<ProcessIdentity, AppError> {
        unreachable!("agy uses piped stdio")
    }

    async fn inspect(&self, _: &ProcessIdentity) -> Result<ProcessState, AppError> {
        Ok(ProcessState::Running)
    }

    async fn terminate(&self, identity: &ProcessIdentity) -> Result<(), AppError> {
        self.terminated.lock().unwrap().push(identity.clone());
        Ok(())
    }
}

#[async_trait]
impl PipedSpawner for MockProcess {
    async fn spawn_piped(
        &self,
        spec: &ProcessSpec,
    ) -> Result<(ProcessIdentity, PipedStdio), AppError> {
        let mut spawned = self.spawned.lock().unwrap();
        spawned.push(spec.clone());
        let id = ProcessIdentity {
            pid: 42,
            created_at: Timestamp::from_millis(10),
            ownership_id: format!("agy-mock-{}", spawned.len()),
        };
        Ok((id, self.stdios.lock().unwrap().remove(0)))
    }
}

fn pipe_pair() -> (PipedStdio, DuplexStream) {
    let (client, peer) = duplex(16_384);
    let (stdout, stdin) = split(client);
    (
        PipedStdio {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
        },
        peer,
    )
}

fn agy_profile(model: &str, effort: &str) -> ResolvedProfile {
    ResolvedProfile {
        id: ProfileId::new(),
        provider: "agy".into(),
        model: model.into(),
        effort: effort.into(),
        skills: vec![],
        subagents: vec![],
        permissions: vec![],
        fallbacks: vec![],
        hash: preview_hash_for("agy-test"),
    }
}

fn sample_gateway(spawner: Arc<MockProcess>, sandbox: bool) -> AgyGateway {
    AgyGateway::new(
        AgyConfig {
            binary: "/usr/local/bin/agy".into(),
            cli_version: "1.6.2".into(),
            surveyed_models: vec![
                "gemini-4-neon".into(),
                "gemini-pro-orchestrator-neon".into(),
            ],
            model_efforts: HashMap::new(),
            sandbox,
        },
        spawner.clone(),
        spawner,
    )
}

async fn read_json(
    lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
) -> Value {
    let line = lines.next_line().await.unwrap().unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn write_json(write: &mut tokio::io::WriteHalf<DuplexStream>, value: Value) {
    write
        .write_all(format!("{value}\n").as_bytes())
        .await
        .unwrap();
}

#[test]
fn version_allowlist_accepts_supported_and_rejects_others() {
    for ok in ["1.6.2", "1.5.30", " 1.6.2 "] {
        let parsed = parse_cli_version(ok).expect("parse allowlisted");
        assert!(check_supported_version(&parsed).is_ok(), "{ok}");
    }
    for bad in ["", "1.4.0", "2.0.0", "1.6", "1.6.2.1", "abc"] {
        let res = parse_cli_version(bad).and_then(|v| check_supported_version(&v));
        assert!(res.is_err(), "expected error for {bad}");
    }
}

#[tokio::test]
async fn capabilities_advertise_acp_and_mcp_without_read_only_restrictions() {
    let mock = Arc::new(MockProcess::new(vec![]));
    let gateway = sample_gateway(mock, false);
    let caps = gateway
        .capabilities(&agy_profile("gemini-4-neon", "low"))
        .await
        .unwrap();
    assert_eq!(caps.provider, "agy");
    assert!(caps.features.iter().any(|f| f == "protocol:acp-v1"));
    assert!(caps.features.iter().any(|f| f == DELIVERY_PULL_FEATURE));
    assert!(caps
        .features
        .iter()
        .any(|f| f == MCP_STREAMABLE_HTTP_FEATURE));
    assert!(caps.features.iter().any(|f| f == "model:gemini-4-neon"));
    assert!(!caps
        .features
        .iter()
        .any(|f| f == WORKSPACE_READ_ONLY_FEATURE));
    assert!(!caps
        .features
        .iter()
        .any(|f| f == MCP_READ_ONLY_UNSUPPORTED_FEATURE));
}

#[tokio::test]
async fn open_routes_all_sessions_to_acp_without_settings_and_respects_sandbox_flag() {
    for (workspace_read_only, sandbox) in [(true, false), (false, true)] {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (stdio, peer) = pipe_pair();
            let mock = Arc::new(MockProcess::new(vec![stdio]));
            let gateway = sample_gateway(mock.clone(), sandbox);
            let workspace = std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mcp = McpEndpoint {
                url: "http://127.0.0.1:9999/mcp/central".into(),
                bearer_token: "test-token".into(),
                server_name: "central".into(),
            };

            let peer_task = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut lines = BufReader::new(read).lines();

                let init = read_json(&mut lines).await;
                assert_eq!(init["method"], "initialize");
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "id": init["id"],
                        "result": {
                            "protocolVersion": 1,
                            "agentCapabilities": { "mcpCapabilities": { "http": true } }
                        }
                    }),
                )
                .await;

                let new_session = read_json(&mut lines).await;
                assert_eq!(new_session["method"], "session/new");
                assert_eq!(
                    new_session["params"]["mcpServers"][0]["url"],
                    "http://127.0.0.1:9999/mcp/central"
                );
                let options = json!([
                    {
                        "id": "mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": "plan",
                        "options": [{"value": "default"}, {"value": "plan"}]
                    },
                    {
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "gemini-4-neon",
                        "options": [{"value": "gemini-4-neon"}]
                    },
                    {
                        "id": "thought_level",
                        "category": "thought_level",
                        "type": "select",
                        "currentValue": "medium",
                        "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}]
                    }
                ]);
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "id": new_session["id"],
                        "result": { "sessionId": "agy-acp-1", "configOptions": options }
                    }),
                )
                .await;

                let set_mode = read_json(&mut lines).await;
                assert_eq!(set_mode["params"]["configId"], "mode");
                assert_eq!(set_mode["params"]["value"], "default");
                let after_mode = json!([
                    {
                        "id": "mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": "default",
                        "options": [{"value": "default"}, {"value": "plan"}]
                    },
                    {
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "gemini-4-neon",
                        "options": [{"value": "gemini-4-neon"}]
                    },
                    {
                        "id": "thought_level",
                        "category": "thought_level",
                        "type": "select",
                        "currentValue": "medium",
                        "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}]
                    }
                ]);
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "id": set_mode["id"],
                        "result": { "configOptions": after_mode }
                    }),
                )
                .await;

                let set_effort = read_json(&mut lines).await;
                assert_eq!(set_effort["params"]["configId"], "thought_level");
                assert_eq!(set_effort["params"]["value"], "high");
                let after_effort = json!([
                    {
                        "id": "mode",
                        "category": "mode",
                        "type": "select",
                        "currentValue": "default",
                        "options": [{"value": "default"}, {"value": "plan"}]
                    },
                    {
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "gemini-4-neon",
                        "options": [{"value": "gemini-4-neon"}]
                    },
                    {
                        "id": "thought_level",
                        "category": "thought_level",
                        "type": "select",
                        "currentValue": "high",
                        "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}]
                    }
                ]);
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "id": set_effort["id"],
                        "result": { "configOptions": after_effort }
                    }),
                )
                .await;

                let prompt = read_json(&mut lines).await;
                assert_eq!(prompt["method"], "session/prompt");
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": "agy-acp-1",
                            "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "hello from agy" }
                            }
                        }
                    }),
                )
                .await;
                write_json(
                    &mut write,
                    json!({
                        "jsonrpc": "2.0",
                        "id": prompt["id"],
                        "result": { "stopReason": "end_turn" }
                    }),
                )
                .await;
            });

            let attempt = AttemptId::new();
            let binding = gateway
                .open(OpenSession {
                    attempt_id: attempt,
                    profile: agy_profile("gemini-4-neon", "high"),
                    workspace,
                    workspace_read_only,
                    resume_from: None,
                    mcp_endpoint: Some(mcp),
                })
                .await
                .unwrap();
            assert!(binding.instance_epoch.starts_with("acp-v1-"));
            gateway.enable_reply_preview(&binding);
            gateway
                .send(SendTurn {
                    session: binding.clone(),
                    attempt_id: attempt,
                    input: "research VN economy".into(),
                    output_schema: None,
                    command_id: CommandId::new(),
                })
                .await
                .unwrap();

            let obs = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let current = gateway.observe(&binding).await.unwrap();
                    if current
                        .iter()
                        .any(|o| o.assistant_reply() == Some("hello from agy"))
                    {
                        break current;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(obs
                .iter()
                .any(|o| o.assistant_reply() == Some("hello from agy")));
            assert!(obs.iter().any(|o| o.dedup_key.contains("turn/completed")));
            assert_eq!(
                gateway.reply_preview(&binding).as_deref(),
                Some("hello from agy")
            );
            peer_task.await.unwrap();

            let args = mock.spawned.lock().unwrap()[0].args.clone();
            assert_eq!(args[..2], ["acp", "--disable-telemetry"]);
            assert!(!args.iter().any(|a| a == "--settings"));
            assert_eq!(args.iter().any(|a| a == "--sandbox"), sandbox);
        })
        .await
        .unwrap();
    }
}
