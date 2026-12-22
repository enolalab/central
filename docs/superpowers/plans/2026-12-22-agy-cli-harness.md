# Antigravity CLI (`agy`) Hybrid Harness Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Integrate Google Antigravity CLI (`agy`) as Central's fourth first-class harness (provider `"agy"`, config `agy.json`) supporting Worker execution over ACP v1, verified read-only Leader workspace inspection over headless `stream-json --settings`, model/effort catalog discovery, Web UI v2 integration, and 3-layer verification.

**Architecture:** Hybrid `AgyGateway` wraps two transports behind `AgentGateway`: `AcpGateway` (`agy acp --disable-telemetry`, plus optional `--sandbox`) for write/Worker sessions (`workspace_read_only == false`, epoch `acp-v1-*`) and `AgyReadOnlyRunner` (`agy --input-format stream-json --output-format stream-json --disable-slash-commands --settings <strict_json>`) for read-only Leader sessions (`workspace_read_only == true`, epoch `agy-ro-v1-*`). `acp/profile.rs` keeps `("agy", true)` fail-closed so ACP never runs unguarded read-only sessions; `central-server` loads `agy.json` + optional `agy-model-efforts.json`, exposes `agy` in `/app/provider-settings` and `/app/models`, `scripts/refresh-model-catalog.py` discovers base model IDs & `thought_level` options via `agy acp` (0 LLM tokens), and Web UI v2 adds `agy` plus catalog `<datalist>` suggestions.

**Tech Stack:** Rust (Tokio, Axum, Serde, UUID, existing `central-infrastructure`/`central-server` crates), Python 3 (stdlib only for `scripts/refresh-model-catalog.py`), React 19 + TypeScript + Vite 6 + Vitest (`web/`).

## Global Constraints

- Provider identifier is strictly `"agy"`, state-dir config file is `agy.json`, effort map file is `agy-model-efforts.json`.
- `SUPPORTED_CLI_VERSION = "1.6.2"`; `CLI_VERSION_ALLOWLIST = &["1.6.2", "1.5.30"]`.
- Fail-closed: never fabricate output, never silently substitute models or reasoning efforts, never advertise read-only on `AcpGateway` itself (`acp/profile.rs::supports_read_only("agy") == false`).
- Never write or modify `~/.gemini/antigravity-cli/settings.json`; pass per-session `--settings` JSON only.
- Zero new Cargo dependencies and zero new `/v1` routes.
- Preserve exact Web UI v2 strict CSP header on `/app`, `/app/assets/app.js`, and `/app/assets/app.css`:
  `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'`
  (zero runtime `<style>` injection, zero inline `<script>`/`<style>`, zero `Văn phòng`/`office.svg`).
- Preserve all pre-existing uncommitted WIP files in `/home/k0walski/Code/central` (never revert or stage unrelated `/mcp/central` WIP; note that `crates/central-infrastructure/src/lib.rs`, `crates/central-infrastructure/src/acp/`, `crates/central-server/src/bootstrap.rs`, and `scripts/refresh-model-catalog.py` already contain pre-existing WIP in the working tree).

---

### Task 1: `agy` Version Allowlist & ACP Profile Wiring

**Files:**
- Create: `crates/central-infrastructure/src/agy/mod.rs`
- Create: `crates/central-infrastructure/src/agy/version.rs`
- Modify: `crates/central-infrastructure/src/lib.rs`
- Modify: `crates/central-infrastructure/src/acp/profile.rs`
- Modify: `crates/central-infrastructure/src/acp/gateway.rs` (unit tests only)

**Interfaces:**
- Consumes: `central_domain::ResolvedProfile`, `crate::codex::wire::RpcError`, `crate::acp::wire::Connection`.
- Produces:
  - `central_infrastructure::agy::version::{SUPPORTED_CLI_VERSION, CLI_VERSION_ALLOWLIST, CliVersion, VersionError, parse_cli_version, check_supported_version}` (re-exported from `central_infrastructure::agy`).
  - `acp::profile::configure`: handles `("agy", false) => Some("default")`; keeps `("agy", true)` failing closed with `RpcError::Rejected("ACP provider has no verified read-only mode".into())`.

- [ ] **Step 1: Write failing unit tests for `agy::version` and `acp::profile`**

Create `crates/central-infrastructure/src/agy/mod.rs`:
```rust
//! Hybrid Antigravity CLI (`agy`) harness.
//!
//! Write/Worker sessions ride on `AcpGateway` (`agy acp`), while verified
//! read-only Leader sessions run in `AgyReadOnlyRunner` via headless
//! `stream-json --settings`.

pub mod version;

pub use version::{
    check_supported_version, parse_cli_version, CliVersion, VersionError, CLI_VERSION_ALLOWLIST,
    SUPPORTED_CLI_VERSION,
};
```

Create `crates/central-infrastructure/src/agy/version.rs`:
```rust
//! Versioned Antigravity CLI (`agy`) allowlist.

/// CLI build probed live for both ACP v1 and headless read-only `stream-json`.
pub const SUPPORTED_CLI_VERSION: &str = "1.6.2";

/// CLI builds Central accepts. Extend only after live ACP + read-only verification.
pub const CLI_VERSION_ALLOWLIST: &[&str] = &[SUPPORTED_CLI_VERSION, "1.5.30"];

/// A parsed `major.minor.patch[-pre][+build]` version string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliVersion {
    raw: String,
    core: (u64, u64, u64),
    suffix: Option<String>,
}

impl CliVersion {
    /// Original version string, e.g. `1.6.2`.
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

/// Error for unparseable or non-allowlisted `agy` CLI versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionError(pub String);

impl std::fmt::Display for VersionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for VersionError {}

/// Parse an `agy` CLI version string. Rejects empty and malformed values.
pub fn parse_cli_version(raw: &str) -> Result<CliVersion, VersionError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(VersionError("agy CLI version is empty".to_string()));
    }
    let (core_part, suffix) = match raw.split_once('-') {
        Some((core, suffix)) => (core, Some(suffix.to_string())),
        None => (raw.split_once('+').map(|(c, _)| c).unwrap_or(raw), None),
    };
    let plus_suffix = if suffix.is_none() {
        raw.split_once('+').map(|(_, b)| b.to_string())
    } else {
        None
    };
    let mut parts = core_part.split('.');
    let major = parse_part(parts.next(), raw)?;
    let minor = parse_part(parts.next(), raw)?;
    let patch = parse_part(parts.next(), raw)?;
    if parts.next().is_some() {
        return Err(VersionError(format!("unsupported agy CLI version: {raw}")));
    }
    Ok(CliVersion {
        raw: raw.to_string(),
        core: (major, minor, patch),
        suffix: suffix.or(plus_suffix),
    })
}

fn parse_part(part: Option<&str>, raw: &str) -> Result<u64, VersionError> {
    part.unwrap_or_default()
        .parse::<u64>()
        .map_err(|_| VersionError(format!("unsupported agy CLI version: {raw}")))
}

/// Reject any `agy` CLI version outside [`CLI_VERSION_ALLOWLIST`].
pub fn check_supported_version(version: &CliVersion) -> Result<(), VersionError> {
    if CLI_VERSION_ALLOWLIST.contains(&version.as_str()) {
        return Ok(());
    }
    Err(VersionError(format!(
        "unsupported agy CLI version '{}' (parsed {}.{}.{}-{}); Central pins [{}]. \
         Install or pin a supported agy build, then restart.",
        version.as_str(),
        version.core.0,
        version.core.1,
        version.core.2,
        version.suffix.as_deref().unwrap_or(""),
        CLI_VERSION_ALLOWLIST.join(", "),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_allowlisted_versions_and_rejects_others() {
        for ok in ["1.6.2", "1.5.30", " 1.6.2 "] {
            let parsed = parse_cli_version(ok).expect("parse allowlisted");
            assert!(check_supported_version(&parsed).is_ok(), "{ok}");
        }
        for bad in ["", "1.4.0", "2.0.0", "1.6", "1.6.2.1", "abc"] {
            let res = parse_cli_version(bad).and_then(|v| check_supported_version(&v));
            assert!(res.is_err(), "expected error for {bad}");
        }
    }
}
```

Add `pub mod agy;` to `crates/central-infrastructure/src/lib.rs` (keeping all existing lines intact, alphabetically right after `pub mod acp;`).

Append these tests inside `mod tests` in `crates/central-infrastructure/src/acp/gateway.rs` (right after `capabilities_advertise_read_only_only_for_verified_providers` or at the end of `mod tests`):
```rust
    #[tokio::test]
    async fn agy_acp_selects_default_mode_and_allows_models_without_thought_level() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (client, peer) = duplex(16_384);
            let (stdout, stdin) = split(client);
            let child = Arc::new(TestProcess::new(Some(crate::process::PipedStdio {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
            })));
            let gateway = AcpGateway::new(
                "agy".into(),
                ProcessSpec {
                    program: "agy".into(),
                    args: vec!["acp".into(), "--disable-telemetry".into()],
                    working_dir: None,
                    env: vec![],
                },
                vec!["gemini-pro-orchestrator-neon".into()],
                child.clone(),
                child,
            );
            let peer = tokio::spawn(async move {
                let (read, mut write) = split(peer);
                let mut messages = BufReader::new(read).lines();
                async fn frame(
                    lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
                ) -> Value {
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
                }
                async fn send(write: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, message: Value) {
                    write.write_all(format!("{message}\n").as_bytes()).await.unwrap();
                }
                let init = frame(&mut messages).await;
                send(&mut write, json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})).await;
                let open = frame(&mut messages).await;
                let initial = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"accept-edits","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]},
                    {"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"high"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":open["id"],"result":{"sessionId":"agy-1","configOptions":initial}})).await;

                let set_mode = frame(&mut messages).await;
                assert_eq!(set_mode["params"]["configId"], "mode");
                assert_eq!(set_mode["params"]["value"], "default");
                let after_mode = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]},
                    {"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"high"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":set_mode["id"],"result":{"configOptions":after_mode}})).await;

                let set_model = frame(&mut messages).await;
                assert_eq!(set_model["params"]["configId"], "model");
                assert_eq!(set_model["params"]["value"], "gemini-pro-orchestrator-neon");
                let after_model = json!([
                    {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"},{"value":"accept-edits"},{"value":"plan"}]},
                    {"id":"model","category":"model","type":"select","currentValue":"gemini-pro-orchestrator-neon","options":[{"value":"gemini-4-neon"},{"value":"gemini-pro-orchestrator-neon"}]}
                ]);
                send(&mut write, json!({"jsonrpc":"2.0","id":set_model["id"],"result":{"configOptions":after_model}})).await;
            });
            let mut profile = sample_profile("agy");
            profile.model = "gemini-pro-orchestrator-neon".into();
            gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile: profile.clone(),
                    workspace: std::env::current_dir().unwrap().to_string_lossy().into_owned(),
                    workspace_read_only: false,
                    resume_from: None,
                    mcp_endpoint: None,
                })
                .await
                .unwrap();
            peer.await.unwrap();

            let err = gateway
                .open(OpenSession {
                    attempt_id: AttemptId::new(),
                    profile,
                    workspace: std::env::current_dir().unwrap().to_string_lossy().into_owned(),
                    workspace_read_only: true,
                    resume_from: None,
                    mcp_endpoint: None,
                })
                .await
                .unwrap_err();
            assert!(err.to_string().contains("read-only"), "{err}");
        })
        .await
        .unwrap();
    }
```

- [ ] **Step 2: Run the failing ACP test**

Run: `cargo test -p central-infrastructure acp::gateway::tests::agy`
Expected: FAIL because `("agy", false)` does not select `mode="default"` in `acp/profile.rs` yet.

- [ ] **Step 3: Update `crates/central-infrastructure/src/acp/profile.rs`**

In `configure(...)`, add the `("agy", false)` arm right after `("opencode", false) => None,`:
```rust
        ("opencode", true) => Some("plan"),
        ("opencode", false) => None,
        ("agy", false) => Some("default"),
        (_, true) => {
            return Err(RpcError::Rejected(
                "ACP provider has no verified read-only mode".into(),
            ));
        }
```
Do NOT add `"agy"` to `supports_read_only(...)` in `acp/profile.rs` — `AcpGateway` itself must remain fail-closed for read-only `agy` sessions.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test -p central-infrastructure agy::version && cargo test -p central-infrastructure acp::gateway::tests::agy`
Expected: PASS (both tests green).

- [ ] **Step 5: Stage check & commit (note pre-existing WIP in `lib.rs` and `acp/`)**

Do NOT blindly `git add crates/central-infrastructure/src/lib.rs` if it contains pre-existing unstaged changes from other WIP (`pub mod acp;`). Check `git diff -- crates/central-infrastructure/src/lib.rs` first; only commit `agy/mod.rs`, `agy/version.rs`, and note WIP isolation (or stage cleanly on `HEAD` if requested during execution). When working on a clean tree:
```bash
git add crates/central-infrastructure/src/agy/mod.rs crates/central-infrastructure/src/agy/version.rs
git commit -m "feat(agy): add version allowlist and ACP default mode profile wiring"
```

---

### Task 2: `AgyReadOnlyRunner` & Hybrid `AgyGateway`

**Files:**
- Create: `crates/central-infrastructure/src/agy/readonly.rs`
- Create: `crates/central-infrastructure/src/agy/gateway.rs`
- Modify: `crates/central-infrastructure/src/agy/mod.rs`
- Create: `crates/central-infrastructure/tests/agy_gateway.rs`

**Interfaces:**
- Consumes: `AgentGateway`, `ProcessSupervisor`, `PipedSpawner`, `AcpGateway`, `ReplyPreview`, `sanitize_text`, `OpenSession`, `SendTurn`, `SessionRef`, `TurnRef`, `ExecutionRef`, `ExternalAnswer`, `CancelObservation`, `ReconcileEvidence`, `Capabilities`, `WORKSPACE_READ_ONLY_FEATURE`.
- Produces:
  - `central_infrastructure::agy::gateway::{AgyConfig, AgyGateway}`
  - `central_infrastructure::agy::readonly::{AgyReadOnlyRunner, READ_ONLY_EPOCH_PREFIX, build_readonly_settings, resolve_effort}`
  - Both re-exported from `central_infrastructure::agy`.

- [ ] **Step 1: Write failing integration test `crates/central-infrastructure/tests/agy_gateway.rs`**

```rust
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use central_application::contracts::{
    AnswerPayload, AnswerScope, AppError, ExternalAnswer, ExternalRequestKey, OpenSession,
    ProcessIdentity, ProcessSpec, ProcessState, SendTurn, WORKSPACE_READ_ONLY_FEATURE,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{
    preview_hash_for, AttemptId, AttemptStatus, CommandId, ProfileId, ResolvedProfile, Timestamp,
};
use central_infrastructure::agy::{
    build_readonly_settings, resolve_effort, AgyConfig, AgyGateway, READ_ONLY_EPOCH_PREFIX,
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
    async fn spawn_piped(&self, spec: &ProcessSpec) -> Result<(ProcessIdentity, PipedStdio), AppError> {
        self.spawned.lock().unwrap().push(spec.clone());
        let id = ProcessIdentity {
            pid: 42,
            created_at: Timestamp::from_millis(10),
            ownership_id: format!("agy-mock-{}", self.spawned.lock().unwrap().len()),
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
    let mut model_efforts = HashMap::new();
    model_efforts.insert(
        "gemini-4-neon".into(),
        vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
    );
    model_efforts.insert("gemini-pro-orchestrator-neon".into(), vec![]);
    AgyGateway::new(
        AgyConfig {
            binary: "/usr/local/bin/agy".into(),
            cli_version: "1.6.2".into(),
            surveyed_models: vec!["gemini-4-neon".into(), "gemini-pro-orchestrator-neon".into()],
            model_efforts,
            sandbox,
        },
        spawner.clone(),
        spawner,
    )
}

#[test]
fn readonly_settings_and_effort_resolution_enforce_strict_policy() {
    let settings = build_readonly_settings("/tmp/repo-one/");
    assert_eq!(settings["agentMode"], "");
    assert_eq!(settings["toolPermission"], "request-review");
    assert_eq!(settings["allowNonWorkspaceAccess"], false);
    assert_eq!(settings["enableTerminalSandbox"], true);
    assert_eq!(
        settings["permissions"]["allow"],
        json!(["read_file(/tmp/repo-one/**)", "read_file(/tmp/repo-one)"])
    );
    assert_eq!(
        settings["permissions"]["deny"],
        json!([
            "write_file(*)",
            "command(*)",
            "read_url(*)",
            "execute_url(*)",
            "mcp(*)"
        ])
    );

    let mut efforts = HashMap::new();
    efforts.insert("gemini-4-neon".into(), vec!["low".into(), "high".into()]);
    efforts.insert("gemini-pro-orchestrator-neon".into(), vec![]);

    assert_eq!(resolve_effort("gemini-4-neon", "low", &efforts).unwrap(), Some("low"));
    assert!(resolve_effort("gemini-4-neon", "max", &efforts).is_err());
    assert_eq!(
        resolve_effort("gemini-pro-orchestrator-neon", "low", &efforts).unwrap(),
        None
    );
    assert_eq!(
        resolve_effort("gemini-pro-orchestrator", "high", &HashMap::new()).unwrap(),
        None
    );
}

#[tokio::test]
async fn readonly_leader_streams_preview_resets_step_and_completes() {
    let (stdio, peer) = pipe_pair();
    let mock = Arc::new(MockProcess::new(vec![stdio]));
    let gateway = sample_gateway(mock.clone(), false);

    let caps = gateway.capabilities(&agy_profile("gemini-4-neon", "low")).await.unwrap();
    assert!(caps.features.iter().any(|f| f == WORKSPACE_READ_ONLY_FEATURE));
    assert!(caps.features.iter().any(|f| f == "model:gemini-4-neon"));

    let workspace = std::env::current_dir().unwrap().to_string_lossy().into_owned();
    let attempt = AttemptId::new();
    let binding = gateway
        .open(OpenSession {
            attempt_id: attempt,
            profile: agy_profile("gemini-4-neon", "low"),
            workspace: workspace.clone(),
            workspace_read_only: true,
            resume_from: None,
            mcp_endpoint: None,
        })
        .await
        .unwrap();
    assert!(binding.instance_epoch.starts_with(READ_ONLY_EPOCH_PREFIX));

    let spawned = mock.spawned.lock().unwrap()[0].clone();
    assert_eq!(spawned.program, "/usr/local/bin/agy");
    assert_eq!(spawned.working_dir.as_deref(), Some(workspace.as_str()));
    assert!(spawned.args.windows(2).any(|w| w == ["--input-format", "stream-json"]));
    assert!(spawned.args.windows(2).any(|w| w == ["--output-format", "stream-json"]));
    assert!(spawned.args.iter().any(|a| a == "--disable-slash-commands"));
    assert!(spawned.args.windows(2).any(|w| w == ["--model", "gemini-4-neon"]));
    assert!(spawned.args.windows(2).any(|w| w == ["--effort", "low"]));
    assert!(spawned.args.windows(2).any(|w| w[0] == "--settings"));

    gateway.enable_reply_preview(&binding);
    let peer_task = tokio::spawn(async move {
        let (read, mut write) = split(peer);
        let mut lines = BufReader::new(read).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        let sent: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(sent["event"], "user");
        assert_eq!(sent["message"]["content"], "Read note.txt");

        let events = [
            json!({"event":"init","conversation_id":"conv-123"}),
            json!({"event":"step_update","step_update":{"step_index":1,"step_type":"agent_response","state":"ACTIVE","text_delta":"Interim"}}),
            json!({"event":"step_update","step_update":{"step_index":3,"step_type":"agent_response","state":"ACTIVE","text_delta":"Xin "}}),
            json!({"event":"step_update","step_update":{"step_index":3,"step_type":"agent_response","state":"DONE","text_delta":"chào"}}),
            json!({"event":"result","result":{"conversation_id":"conv-123","status":"SUCCESS","response":"Xin chào"}}),
        ];
        for ev in events {
            write.write_all(format!("{ev}\n").as_bytes()).await.unwrap();
        }
    });

    gateway
        .send(SendTurn {
            session: binding.clone(),
            attempt_id: attempt,
            input: "Read note.txt".into(),
            output_schema: None,
            command_id: CommandId::new(),
        })
        .await
        .unwrap();
    peer_task.await.unwrap();

    let observations = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let obs = gateway.observe(&binding).await.unwrap();
            if !obs.is_empty() {
                break obs;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(observations.iter().any(|o| o.assistant_reply() == Some("Xin chào")));
    assert!(observations.iter().any(|o| o.dedup_key.starts_with("turn/completed:")));
    assert!(gateway.drain_requests(&binding).await.unwrap().is_empty());
    let answer_err = gateway
        .answer(ExternalAnswer {
            key: ExternalRequestKey {
                session: binding.clone(),
                turn_id: "t".into(),
                item_id: "i".into(),
                request_id: "r".into(),
            },
            payload: AnswerPayload::Plain("ok".into()),
            scope: AnswerScope::Once,
        })
        .await;
    assert!(answer_err.is_err());
    assert!(!mock.terminated.lock().unwrap().is_empty());
}

#[tokio::test]
async fn readonly_denied_actions_with_empty_response_marks_failed_and_orchestrator_skips_effort() {
    let (stdio, peer) = pipe_pair();
    let mock = Arc::new(MockProcess::new(vec![stdio]));
    let gateway = sample_gateway(mock.clone(), false);
    let workspace = std::env::current_dir().unwrap().to_string_lossy().into_owned();
    let attempt = AttemptId::new();
    let binding = gateway
        .open(OpenSession {
            attempt_id: attempt,
            profile: agy_profile("gemini-pro-orchestrator-neon", "low"),
            workspace,
            workspace_read_only: true,
            resume_from: None,
            mcp_endpoint: None,
        })
        .await
        .unwrap();

    let args = &mock.spawned.lock().unwrap()[0].args;
    assert!(!args.iter().any(|a| a == "--effort"));

    tokio::spawn(async move {
        let (read, mut write) = split(peer);
        let mut lines = BufReader::new(read).lines();
        let _ = lines.next_line().await.unwrap();
        let ev = json!({"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"read_file"}]}});
        write.write_all(format!("{ev}\n").as_bytes()).await.unwrap();
    });

    gateway
        .send(SendTurn {
            session: binding.clone(),
            attempt_id: attempt,
            input: "read".into(),
            output_schema: None,
            command_id: CommandId::new(),
        })
        .await
        .unwrap();
    let observations = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let obs = gateway.observe(&binding).await.unwrap();
            if !obs.is_empty() {
                break obs;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(observations.iter().any(|o| o.dedup_key.starts_with("turn/failed:")));
    assert!(observations.iter().any(|o| o.detail.contains("read_file")));
}

#[tokio::test]
async fn readonly_rejects_cross_transport_resume_and_routes_write_sessions_to_acp_with_sandbox() {
    let (stdio, peer) = pipe_pair();
    let mock = Arc::new(MockProcess::new(vec![stdio]));
    let gateway = sample_gateway(mock.clone(), true);
    let workspace = std::env::current_dir().unwrap().to_string_lossy().into_owned();

    let cross = gateway
        .open(OpenSession {
            attempt_id: AttemptId::new(),
            profile: agy_profile("gemini-4-neon", "low"),
            workspace: workspace.clone(),
            workspace_read_only: true,
            resume_from: Some(central_application::contracts::SessionRef {
                provider: "agy".into(),
                instance_epoch: "acp-v1-old".into(),
                thread_id: "t-1".into(),
            }),
            mcp_endpoint: None,
        })
        .await;
    assert!(cross.is_err());

    let peer_task = tokio::spawn(async move {
        let (read, mut write) = split(peer);
        let mut lines = BufReader::new(read).lines();
        let init: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let open: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":open["id"],"result":{"sessionId":"s-1","configOptions":[
                        {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"}]},
                        {"id":"model","category":"model","type":"select","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon"}]},
                        {"id":"thought_level","category":"thought_level","type":"select","currentValue":"low","options":[{"value":"low"}]}
                    ]}})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let binding = gateway
        .open(OpenSession {
            attempt_id: AttemptId::new(),
            profile: agy_profile("gemini-4-neon", "low"),
            workspace,
            workspace_read_only: false,
            resume_from: None,
            mcp_endpoint: None,
        })
        .await
        .unwrap();
    peer_task.await.unwrap();
    assert!(binding.instance_epoch.starts_with("acp-v1-"));
    let args = &mock.spawned.lock().unwrap()[0].args;
    assert_eq!(args, &vec!["acp", "--disable-telemetry", "--sandbox"]);
    let reconciled = gateway
        .reconcile(&central_application::contracts::ExecutionRef {
            attempt_id: AttemptId::new(),
            session: binding,
            turn: None,
        })
        .await
        .unwrap();
    assert_eq!(reconciled.status, AttemptStatus::UnknownOutcome);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-infrastructure --test agy_gateway`
Expected: FAIL with missing `readonly` / `gateway` modules.

- [ ] **Step 3: Implement `readonly.rs`, `gateway.rs`, and update `agy/mod.rs`**

Create `crates/central-infrastructure/src/agy/readonly.rs`:
```rust
//! Headless read-only Antigravity CLI runner (`agy --input-format stream-json`).
//!
//! Live probing confirmed `agy acp` ignores `--settings` and allows workspace
//! writes even in `plan` mode, whereas headless `stream-json --settings`
//! hard-blocks `write_file`, `edit_file`, `run_command`, web, MCP, and
//! non-workspace file reads at the engine level without touching global user
//! settings.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    OpenSession, ProcessIdentity, ProcessSpec, ReconcileEvidence, SendTurn, SessionRef, TurnRef,
    DELIVERY_PULL_FEATURE, WORKSPACE_READ_ONLY_FEATURE,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{AttemptId, AttemptStatus, Observation};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex as AsyncMutex;

use crate::codex::wire::sanitize_text;
use crate::process::reply_preview::ReplyPreview;
use crate::process::PipedSpawner;

pub const READ_ONLY_EPOCH_PREFIX: &str = "agy-ro-v1-";
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY_BYTES: usize = 256 * 1024;

type StdinHalf = Box<dyn AsyncWrite + Send + Unpin>;
type StdoutHalf = Box<dyn AsyncRead + Send + Unpin>;

pub fn build_readonly_settings(workspace: &str) -> Value {
    let trimmed = workspace.trim_end_matches('/');
    let root = if trimmed.is_empty() { "/" } else { trimmed };
    let glob = if root == "/" {
        "/**".to_string()
    } else {
        format!("{root}/**")
    };
    json!({
        "agentMode": "",
        "toolPermission": "request-review",
        "allowNonWorkspaceAccess": false,
        "enableTerminalSandbox": true,
        "permissions": {
            "allow": [
                format!("read_file({glob})"),
                format!("read_file({root})")
            ],
            "deny": [
                "write_file(*)",
                "command(*)",
                "read_url(*)",
                "execute_url(*)",
                "mcp(*)"
            ]
        }
    })
}

pub fn resolve_effort<'a>(
    model: &str,
    effort: &'a str,
    model_efforts: &HashMap<String, Vec<String>>,
) -> Result<Option<&'a str>, AppError> {
    let trimmed = effort.trim();
    if trimmed.is_empty() || model.starts_with("gemini-pro-orchestrator") {
        return Ok(None);
    }
    if let Some(allowed) = model_efforts.get(model) {
        if allowed.is_empty() {
            return Ok(None);
        }
        if !allowed.iter().any(|item| item == trimmed) {
            return Err(AppError::Capability(format!(
                "agy model '{model}' does not support reasoning effort '{trimmed}' (supported: [{}])",
                allowed.join(", ")
            )));
        }
    }
    Ok(Some(trimmed))
}

pub struct AgyReadOnlyRunner {
    binary: String,
    models: Vec<String>,
    model_efforts: HashMap<String, Vec<String>>,
    epoch: String,
    supervisor: Arc<dyn ProcessSupervisor>,
    spawner: Arc<dyn PipedSpawner>,
    sessions: Mutex<HashMap<String, Arc<RoSession>>>,
}

struct RoSession {
    binding: SessionRef,
    attempt: AttemptId,
    identity: ProcessIdentity,
    io: AsyncMutex<Option<(StdinHalf, StdoutHalf)>>,
    progress: Mutex<RoProgress>,
}

struct RoProgress {
    status: AttemptStatus,
    upstream_conversation_id: Option<String>,
    observations: Vec<Observation>,
    preview: Option<ReplyPreview>,
}

impl AgyReadOnlyRunner {
    pub fn new(
        binary: String,
        models: Vec<String>,
        model_efforts: HashMap<String, Vec<String>>,
        supervisor: Arc<dyn ProcessSupervisor>,
        spawner: Arc<dyn PipedSpawner>,
    ) -> Self {
        Self {
            binary,
            models,
            model_efforts,
            epoch: format!("{READ_ONLY_EPOCH_PREFIX}{}", uuid::Uuid::new_v4()),
            supervisor,
            spawner,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn find(&self, binding: &SessionRef) -> Result<Arc<RoSession>, AppError> {
        self.sessions
            .lock()
            .expect("agy read-only sessions")
            .get(&binding.thread_id)
            .filter(|session| &session.binding == binding)
            .cloned()
            .ok_or_else(|| {
                AppError::Transport("reconcile-required: no owned agy read-only session".into())
            })
    }
}

#[async_trait]
impl AgentGateway for AgyReadOnlyRunner {
    async fn capabilities(
        &self,
        _profile: &central_domain::ResolvedProfile,
    ) -> Result<Capabilities, AppError> {
        let mut features = vec![
            "protocol:agy-readonly-stream-json".into(),
            DELIVERY_PULL_FEATURE.into(),
            WORKSPACE_READ_ONLY_FEATURE.into(),
        ];
        features.extend(self.models.iter().map(|model| format!("model:{model}")));
        Ok(Capabilities {
            provider: "agy".into(),
            supports_resume: true,
            features,
        })
    }

    async fn open(&self, request: OpenSession) -> Result<SessionRef, AppError> {
        if request.profile.provider != "agy"
            || !Path::new(&request.workspace).is_absolute()
            || !Path::new(&request.workspace).is_dir()
        {
            return Err(AppError::Capability(
                "agy read-only requires provider 'agy' and an absolute local workspace".into(),
            ));
        }
        let resume_id = match &request.resume_from {
            Some(resume) => {
                if resume.provider != "agy"
                    || !resume.instance_epoch.starts_with(READ_ONLY_EPOCH_PREFIX)
                {
                    return Err(AppError::Capability(
                        "agy read-only session cannot resume from a different transport".into(),
                    ));
                }
                Some(resume.thread_id.clone())
            }
            None => None,
        };
        let mut args = vec![
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--disable-slash-commands".into(),
            "--model".into(),
            request.profile.model.clone(),
        ];
        if let Some(effort) = resolve_effort(
            &request.profile.model,
            &request.profile.effort,
            &self.model_efforts,
        )? {
            args.push("--effort".into());
            args.push(effort.to_owned());
        }
        if let Some(conversation_id) = &resume_id {
            args.push("--conversation".into());
            args.push(conversation_id.clone());
        }
        let settings = build_readonly_settings(&request.workspace);
        args.push("--settings".into());
        args.push(settings.to_string());

        let spec = ProcessSpec {
            program: self.binary.clone(),
            args,
            working_dir: Some(request.workspace.clone()),
            env: Vec::new(),
        };
        let (identity, pipes) = self.spawner.spawn_piped(&spec).await?;
        let thread_id = resume_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let binding = SessionRef {
            provider: "agy".into(),
            instance_epoch: self.epoch.clone(),
            thread_id: thread_id.clone(),
        };
        let session = Arc::new(RoSession {
            binding: binding.clone(),
            attempt: request.attempt_id,
            identity,
            io: AsyncMutex::new(Some((pipes.stdin, pipes.stdout))),
            progress: Mutex::new(RoProgress {
                status: AttemptStatus::Queued,
                upstream_conversation_id: None,
                observations: Vec::new(),
                preview: None,
            }),
        });
        let inserted = {
            let mut sessions = self.sessions.lock().expect("agy read-only sessions");
            if sessions.contains_key(&binding.thread_id) {
                false
            } else {
                sessions.insert(binding.thread_id.clone(), session.clone());
                true
            }
        };
        if !inserted {
            self.supervisor.terminate(&session.identity).await?;
            return Err(AppError::Conflict(
                "agy read-only session is already owned".into(),
            ));
        }
        Ok(binding)
    }

    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        let session = self
            .find(&request.session)
            .map_err(|error| DispatchError::Rejected(error.to_string()))?;
        if session.attempt != request.attempt_id || request.output_schema.is_some() {
            return Err(DispatchError::Rejected(
                "invalid agy read-only attempt or output schema".into(),
            ));
        }
        let (mut stdin, stdout) = session
            .io
            .lock()
            .await
            .take()
            .ok_or_else(|| DispatchError::Rejected("agy read-only prompt was already sent".into()))?;
        let payload = format!(
            "{}\n",
            json!({
                "event": "user",
                "message": { "content": request.input }
            })
        );
        let write_result = tokio::time::timeout(WRITE_TIMEOUT, async {
            stdin.write_all(payload.as_bytes()).await?;
            stdin.flush().await?;
            stdin.shutdown().await
        })
        .await;
        drop(stdin);
        if !matches!(write_result, Ok(Ok(()))) {
            session.progress.lock().expect("agy ro progress").status =
                AttemptStatus::UnknownOutcome;
            let _ = self.supervisor.terminate(&session.identity).await;
            return Err(DispatchError::OutcomeUnknown(
                "agy read-only prompt write could not be confirmed".into(),
            ));
        }
        session.progress.lock().expect("agy ro progress").status = AttemptStatus::Running;
        let turn_id = request.command_id.to_string();
        tokio::spawn(read_stream(
            session,
            self.supervisor.clone(),
            stdout,
            turn_id.clone(),
        ));
        Ok(TurnRef {
            session: request.session,
            turn_id,
        })
    }

    fn enable_reply_preview(&self, binding: &SessionRef) {
        if let Ok(session) = self.find(binding) {
            session.progress.lock().expect("agy ro progress").preview =
                Some(ReplyPreview::default());
        }
    }

    fn reply_preview(&self, binding: &SessionRef) -> Option<String> {
        self.find(binding)
            .ok()?
            .progress
            .lock()
            .expect("agy ro progress")
            .preview
            .as_ref()?
            .display()
    }

    async fn observe(&self, binding: &SessionRef) -> Result<Vec<Observation>, AppError> {
        let session = self.find(binding)?;
        let mut progress = session.progress.lock().expect("agy ro progress");
        if progress.status == AttemptStatus::UnknownOutcome {
            return Err(AppError::Transport(
                "reconcile-required: agy read-only stream ended without terminal result".into(),
            ));
        }
        Ok(std::mem::take(&mut progress.observations))
    }

    async fn answer(&self, _answer: ExternalAnswer) -> Result<(), DispatchError> {
        Err(DispatchError::Rejected(
            "read-only agy session has no interactive requests".into(),
        ))
    }

    async fn cancel(&self, target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        let session = self.find(&target.session)?;
        if session.attempt != target.attempt_id {
            return Err(AppError::Conflict("wrong agy read-only attempt".into()));
        }
        self.supervisor.terminate(&session.identity).await?;
        self.sessions
            .lock()
            .expect("agy read-only sessions")
            .remove(&target.session.thread_id);
        Ok(CancelObservation {
            cancelled: true,
            detail: "owned agy read-only process terminated".into(),
        })
    }

    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        let status = match self.find(&target.session) {
            Ok(session) if session.attempt == target.attempt_id => {
                session.progress.lock().expect("agy ro progress").status
            }
            _ => AttemptStatus::UnknownOutcome,
        };
        Ok(ReconcileEvidence {
            attempt_id: target.attempt_id,
            status,
            detail: "agy read-only stream-json state".into(),
        })
    }
}

async fn read_stream(
    session: Arc<RoSession>,
    supervisor: Arc<dyn ProcessSupervisor>,
    stdout: StdoutHalf,
    turn_id: String,
) {
    let mut lines = BufReader::new(stdout).lines();
    let mut accumulated = String::new();
    let mut active_step: Option<u64> = None;
    let mut terminal: Option<(AttemptStatus, String, Option<String>)> = None;

    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match value["event"].as_str() {
            Some("init") => {
                if let Some(id) = value["conversation_id"].as_str() {
                    session
                        .progress
                        .lock()
                        .expect("agy ro progress")
                        .upstream_conversation_id = Some(id.to_owned());
                }
            }
            Some("step_update") => {
                let update = &value["step_update"];
                if update["step_type"] != "agent_response" {
                    continue;
                }
                let Some(delta) = update["text_delta"].as_str() else {
                    continue;
                };
                if let Some(step_index) = update["step_index"].as_u64() {
                    if active_step != Some(step_index) {
                        accumulated.clear();
                        active_step = Some(step_index);
                    }
                }
                let remaining = MAX_REPLY_BYTES.saturating_sub(accumulated.len());
                let end = delta.floor_char_boundary(remaining.min(delta.len()));
                accumulated.push_str(&delta[..end]);
                if let Some(preview) = &mut session.progress.lock().expect("agy ro progress").preview
                {
                    let item_key = active_step
                        .map(|idx| format!("{turn_id}:step:{idx}"))
                        .unwrap_or_else(|| turn_id.clone());
                    preview.append(&item_key, delta, true);
                }
            }
            Some("result") => {
                terminal = Some(interpret_result(&value["result"], &accumulated));
                break;
            }
            _ => {}
        }
    }

    let _ = supervisor.terminate(&session.identity).await;

    let mut progress = session.progress.lock().expect("agy ro progress");
    match terminal {
        Some((status, final_text, failure_detail)) => {
            progress.status = status;
            if status == AttemptStatus::Completed && !final_text.trim().is_empty() {
                progress.observations.push(observation(
                    &session,
                    format!("assistant.reply:{turn_id}"),
                    sanitize_text(&final_text).into_owned(),
                ));
            }
            let key = if status == AttemptStatus::Completed {
                "turn/completed"
            } else {
                "turn/failed"
            };
            let detail = failure_detail
                .map(|msg| sanitize_text(&msg).into_owned())
                .unwrap_or_else(|| format!("agy read-only turn {status:?}"));
            progress
                .observations
                .push(observation(&session, format!("{key}:{turn_id}"), detail));
        }
        None => {
            progress.status = AttemptStatus::UnknownOutcome;
        }
    }
}

fn interpret_result(result: &Value, accumulated: &str) -> (AttemptStatus, String, Option<String>) {
    let response = result["response"].as_str().unwrap_or(accumulated);
    let trimmed = response.trim();
    let error = result["error"].as_str().map(str::to_owned);
    let denied = result["denied_actions"]
        .as_array()
        .filter(|items| !items.is_empty());

    match result["status"].as_str() {
        Some("SUCCESS") => {
            if trimmed.is_empty() {
                if let Some(items) = denied {
                    let names: Vec<&str> = items
                        .iter()
                        .filter_map(|item| item["action"].as_str())
                        .collect();
                    let detail = format!("agy denied actions: {}", names.join(", "));
                    return (AttemptStatus::Failed, String::new(), Some(detail));
                }
            }
            (AttemptStatus::Completed, response.to_owned(), None)
        }
        Some("CANCELED" | "INTERRUPTED") => (
            AttemptStatus::Cancelled,
            String::new(),
            error.or_else(|| Some("agy read-only turn cancelled".into())),
        ),
        Some("ERROR" | "INVALID" | "WAITING") => (
            AttemptStatus::Failed,
            String::new(),
            error.or_else(|| {
                Some(format!(
                    "agy read-only turn ended with status {}",
                    result["status"].as_str().unwrap_or("unknown")
                ))
            }),
        ),
        _ => (
            AttemptStatus::UnknownOutcome,
            String::new(),
            Some("agy read-only turn returned an unrecognized status".into()),
        ),
    }
}

fn observation(session: &RoSession, dedup_key: String, detail: String) -> Observation {
    Observation {
        attempt_id: session.attempt,
        provider_epoch: session.binding.instance_epoch.clone(),
        dedup_key,
        outcome: None,
        detail,
    }
}
```

Create `crates/central-infrastructure/src/agy/gateway.rs`:
```rust
//! Hybrid `AgyGateway`: routes write/Worker sessions through `AcpGateway` and
//! read-only Leader sessions through `AgyReadOnlyRunner`.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    ExternalRequest, OpenSession, ProcessSpec, ReconcileEvidence, SendTurn, SessionRef, TurnRef,
    WORKSPACE_READ_ONLY_FEATURE,
};
use central_application::ports::{AgentGateway, ProcessSupervisor};
use central_domain::{Observation, ResolvedProfile};

use crate::acp::gateway::AcpGateway;
use crate::process::PipedSpawner;

use super::readonly::{AgyReadOnlyRunner, READ_ONLY_EPOCH_PREFIX};
use super::version::SUPPORTED_CLI_VERSION;

#[derive(Clone, Debug)]
pub struct AgyConfig {
    pub binary: String,
    pub cli_version: String,
    pub surveyed_models: Vec<String>,
    pub model_efforts: HashMap<String, Vec<String>>,
    pub sandbox: bool,
}

impl Default for AgyConfig {
    fn default() -> Self {
        Self {
            binary: "agy".into(),
            cli_version: SUPPORTED_CLI_VERSION.into(),
            surveyed_models: Vec::new(),
            model_efforts: HashMap::new(),
            sandbox: false,
        }
    }
}

pub struct AgyGateway {
    acp: AcpGateway,
    readonly: AgyReadOnlyRunner,
}

impl AgyGateway {
    pub fn new(
        config: AgyConfig,
        supervisor: Arc<dyn ProcessSupervisor>,
        spawner: Arc<dyn PipedSpawner>,
    ) -> Self {
        let mut args = vec!["acp".into(), "--disable-telemetry".into()];
        if config.sandbox {
            args.push("--sandbox".into());
        }
        let acp = AcpGateway::new(
            "agy".into(),
            ProcessSpec {
                program: config.binary.clone(),
                args,
                working_dir: None,
                env: Vec::new(),
            },
            config.surveyed_models.clone(),
            supervisor.clone(),
            spawner.clone(),
        );
        let readonly = AgyReadOnlyRunner::new(
            config.binary,
            config.surveyed_models,
            config.model_efforts,
            supervisor,
            spawner,
        );
        Self { acp, readonly }
    }

    fn is_readonly(&self, session: &SessionRef) -> bool {
        session.instance_epoch.starts_with(READ_ONLY_EPOCH_PREFIX)
    }
}

#[async_trait]
impl AgentGateway for AgyGateway {
    async fn capabilities(&self, profile: &ResolvedProfile) -> Result<Capabilities, AppError> {
        let mut caps = self.acp.capabilities(profile).await?;
        if !caps.features.iter().any(|f| f == WORKSPACE_READ_ONLY_FEATURE) {
            caps.features.push(WORKSPACE_READ_ONLY_FEATURE.into());
        }
        Ok(caps)
    }

    async fn open(&self, request: OpenSession) -> Result<SessionRef, AppError> {
        if request.workspace_read_only {
            self.readonly.open(request).await
        } else {
            self.acp.open(request).await
        }
    }

    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        if self.is_readonly(&request.session) {
            self.readonly.send(request).await
        } else {
            self.acp.send(request).await
        }
    }

    fn enable_reply_preview(&self, session: &SessionRef) {
        if self.is_readonly(session) {
            self.readonly.enable_reply_preview(session);
        } else {
            self.acp.enable_reply_preview(session);
        }
    }

    fn reply_preview(&self, session: &SessionRef) -> Option<String> {
        if self.is_readonly(session) {
            self.readonly.reply_preview(session)
        } else {
            self.acp.reply_preview(session)
        }
    }

    async fn observe(&self, session: &SessionRef) -> Result<Vec<Observation>, AppError> {
        if self.is_readonly(session) {
            self.readonly.observe(session).await
        } else {
            self.acp.observe(session).await
        }
    }

    async fn drain_requests(&self, session: &SessionRef) -> Result<Vec<ExternalRequest>, AppError> {
        if self.is_readonly(session) {
            self.readonly.drain_requests(session).await
        } else {
            self.acp.drain_requests(session).await
        }
    }

    async fn answer(&self, answer: ExternalAnswer) -> Result<(), DispatchError> {
        if self.is_readonly(&answer.key.session) {
            self.readonly.answer(answer).await
        } else {
            self.acp.answer(answer).await
        }
    }

    async fn cancel(&self, target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        if self.is_readonly(&target.session) {
            self.readonly.cancel(target).await
        } else {
            self.acp.cancel(target).await
        }
    }

    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        if self.is_readonly(&target.session) {
            self.readonly.reconcile(target).await
        } else {
            self.acp.reconcile(target).await
        }
    }
}
```

Update `crates/central-infrastructure/src/agy/mod.rs`:
```rust
//! Hybrid Antigravity CLI (`agy`) harness.
//!
//! Write/Worker sessions ride on `AcpGateway` (`agy acp`), while verified
//! read-only Leader sessions run in `AgyReadOnlyRunner` via headless
//! `stream-json --settings`.

pub mod gateway;
pub mod readonly;
pub mod version;

pub use gateway::{AgyConfig, AgyGateway};
pub use readonly::{
    build_readonly_settings, resolve_effort, AgyReadOnlyRunner, READ_ONLY_EPOCH_PREFIX,
};
pub use version::{
    check_supported_version, parse_cli_version, CliVersion, VersionError, CLI_VERSION_ALLOWLIST,
    SUPPORTED_CLI_VERSION,
};
```

- [ ] **Step 2: Run integration tests**

Run: `cargo test -p central-infrastructure --test agy_gateway`
Expected: PASS (all 4 tests in `agy_gateway.rs` green).

- [ ] **Step 3: Commit Task 2 files**

```bash
git add crates/central-infrastructure/src/agy/ crates/central-infrastructure/tests/agy_gateway.rs
git commit -m "feat(agy): add strict read-only stream-json runner and hybrid AgyGateway"
```

---

### Task 3: `central-server` Bootstrap & Web Provider Settings Wiring

**Files:**
- Modify: `crates/central-server/src/bootstrap.rs`
- Modify: `crates/central-server/src/http/web_providers.rs`
- Modify: `crates/central-server/tests/release_security.rs`

**Interfaces:**
- Consumes: `central_infrastructure::agy::{AgyConfig, AgyGateway, CLI_VERSION_ALLOWLIST, SUPPORTED_CLI_VERSION, check_supported_version, parse_cli_version}`, `bootstrap::{find_on_path, enabled_models, read_model_catalog, enables_catalog_models}`.
- Produces:
  - `bootstrap::load_agy_gateway(state_dir: &Path) -> Option<Arc<dyn AgentGateway>>`
  - `bootstrap::read_agy_model_efforts(state_dir: &Path) -> HashMap<String, Vec<String>>`
  - `Provider::Agy` in `web_providers.rs` (`GET/POST /app/provider-settings`, `GET /app/models` including `reasoning_efforts` from `agy-model-efforts.json`).

- [ ] **Step 1: Add failing test in `crates/central-server/tests/release_security.rs`**

Append a new test at the bottom of `crates/central-server/tests/release_security.rs`:
```rust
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
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-server --test release_security agy_provider_settings_and_model_efforts_are_served`
Expected: FAIL (`agy` not yet in `configured_backends` or `web_providers::Provider`).

- [ ] **Step 3: Wire `agy` in `crates/central-server/src/bootstrap.rs` and `crates/central-server/src/http/web_providers.rs`**

In `crates/central-server/src/bootstrap.rs`:
1. Import `central_infrastructure::agy::{AgyConfig, AgyGateway};` near line 20.
2. In `configured_backends(state_dir)`, add after `load_opencode_gateway`:
```rust
    match load_agy_gateway(state_dir) {
        Some(gateway) => {
            backends.push(("agy".to_string(), gateway));
            notes.push("agy gateway configured".to_string());
        }
        None => notes.push(agy_config_note(state_dir)),
    }
```
3. Add helpers:
```rust
fn agy_config_note(state_dir: &Path) -> String {
    let path = state_dir.join("agy.json");
    if std::fs::read_to_string(&path).is_err() {
        return "no agy.json: agy provider not configured".to_string();
    }
    "agy.json invalid (bad JSON, binary not on PATH, version not allowlisted, or non-boolean sandbox): ignoring agy config".to_string()
}

pub(crate) fn read_agy_model_efforts(state_dir: &Path) -> HashMap<String, Vec<String>> {
    let Ok(text) = std::fs::read_to_string(state_dir.join("agy-model-efforts.json")) else {
        return HashMap::new();
    };
    let Ok(map) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text) else {
        return HashMap::new();
    };
    map.into_iter()
        .filter_map(|(model, entry)| {
            let values = entry["values"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            Some((model, values))
        })
        .collect()
}

fn load_agy_gateway(state_dir: &Path) -> Option<Arc<dyn AgentGateway>> {
    let text = std::fs::read_to_string(state_dir.join("agy.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if !value.is_object() {
        return None;
    }
    let binary = value["binary"].as_str().unwrap_or("agy");
    let binary_path = find_on_path(binary)?;
    let cli_version = value["cli_version"]
        .as_str()
        .unwrap_or(central_infrastructure::agy::SUPPORTED_CLI_VERSION);
    let version_ok = central_infrastructure::agy::parse_cli_version(cli_version)
        .map(|parsed| central_infrastructure::agy::check_supported_version(&parsed).is_ok())
        .unwrap_or(false);
    if !version_ok {
        return None;
    }
    let sandbox = match value.get("sandbox") {
        None => false,
        Some(flag) => flag.as_bool()?,
    };
    let config = AgyConfig {
        binary: binary_path.to_str()?.to_owned(),
        cli_version: cli_version.to_string(),
        surveyed_models: enabled_models(state_dir, "agy", &value),
        model_efforts: read_agy_model_efforts(state_dir),
        sandbox,
    };
    let supervisor = Arc::new(central_infrastructure::process::OwnedProcessSupervisor::new());
    Some(Arc::new(AgyGateway::new(
        config,
        supervisor.clone(),
        supervisor,
    )))
}
```

In `crates/central-server/src/http/web_providers.rs`:
1. Import `agy` in `use central_infrastructure::{agy, codex, muse, opencode};`.
2. Extend `Provider`:
```rust
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Provider {
    Codex,
    Muse,
    Opencode,
    Agy,
}

impl Provider {
    const ALL: [Self; 4] = [Self::Codex, Self::Muse, Self::Opencode, Self::Agy];

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Muse => "muse",
            Self::Opencode => "opencode",
            Self::Agy => "agy",
        }
    }

    fn versions(self) -> &'static [&'static str] {
        match self {
            Self::Codex => codex::version::CLI_VERSION_ALLOWLIST,
            Self::Muse => muse::version::CLI_VERSION_ALLOWLIST,
            Self::Opencode => opencode::version::CLI_VERSION_ALLOWLIST,
            Self::Agy => agy::version::CLI_VERSION_ALLOWLIST,
        }
    }

    fn default_version(self) -> &'static str {
        match self {
            Self::Codex => codex::SUPPORTED_CLI_VERSION,
            Self::Muse => muse::SUPPORTED_CLI_VERSION,
            Self::Opencode => opencode::SUPPORTED_CLI_VERSION,
            Self::Agy => agy::SUPPORTED_CLI_VERSION,
        }
    }
}
```
3. In `models(...)`, read `agy-model-efforts.json` right after `codex_efforts` and attach `reasoning_efforts` for `"agy"`:
```rust
    let agy_efforts = fs::read_to_string(state.state_dir.join("agy-model-efforts.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok())
        .unwrap_or_default();
```
and inside the `for provider in &state.providers` loop:
```rust
        if provider == "codex" && !codex_efforts.is_empty() {
            item["reasoning_efforts"] = serde_json::json!(codex_efforts);
        }
        if provider == "agy" && !agy_efforts.is_empty() {
            item["reasoning_efforts"] = serde_json::json!(agy_efforts);
        }
```

- [ ] **Step 4: Run `central-server` tests**

Run: `cargo test -p central-server --test release_security`
Expected: PASS (all 6 tests green, including `agy_provider_settings_and_model_efforts_are_served`).

- [ ] **Step 5: Stage check (do NOT stage pre-existing WIP in `bootstrap.rs`)**

Verify `git diff -- crates/central-server/src/bootstrap.rs` preserves all pre-existing WIP cleanly, and stage `web_providers.rs` + `release_security.rs` (note: do not mix pre-existing WIP lines into commits).

---

### Task 4: Model Catalog Discovery (`scripts/refresh-model-catalog.py`) & Web UI v2

**Files:**
- Modify: `scripts/refresh-model-catalog.py`
- Modify: `web/src/api/types.ts`
- Modify: `web/src/api/client.ts`
- Modify: `web/src/features/settings/Modals.tsx`
- Modify: `web/src/api/__tests__/client.test.ts`
- Modify: `web/src/features/__tests__/inspector.test.tsx`
- Rebuild: `crates/central-server/web/dist/index.html`, `crates/central-server/web/dist/assets/app.js`, `crates/central-server/web/dist/assets/app.css`

**Interfaces:**
- Consumes: `useCentral().models` (`ModelCatalogItem[]`), `ProviderSettingItem.provider` (`'codex' | 'muse' | 'opencode' | 'agy'`).
- Produces:
  - `agy_acp_models(binary)` in `scripts/refresh-model-catalog.py` writing `model-catalog.json["agy"]` and `agy-model-efforts.json`.
  - Web UI `AgentSettingsModal` with `<option value="agy">agy</option>` and `<datalist id="central-model-suggestions">` backed by `models` catalog.

- [ ] **Step 1: Add `agy_acp_models(binary)` to `scripts/refresh-model-catalog.py`**

Add this helper right after `provider_models` (and call it when `provider == 'agy'`, plus add `'agy'` to `main()`'s provider tuple and write `agy-model-efforts.json`):
```python
def agy_acp_models(binary):
    with tempfile.TemporaryDirectory(prefix='central-agy-catalog-') as scratch:
        child = subprocess.Popen(
            [binary, 'acp', '--disable-telemetry'],
            cwd=scratch,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            encoding='utf-8',
            start_new_session=os.name != 'nt',
        )
        responses = queue.Queue()
        deadline = time.monotonic() + 25

        def read_stdout():
            for line in child.stdout:
                try:
                    responses.put(json.loads(line))
                except ValueError:
                    continue
            responses.put(None)

        def request(ident, method, params):
            child.stdin.write(json.dumps({
                'jsonrpc': '2.0',
                'id': ident,
                'method': method,
                'params': params,
            }) + '\n')
            child.stdin.flush()
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError('agy catalog timed out')
                response = responses.get(timeout=remaining)
                if response is None:
                    raise RuntimeError('agy closed its ACP catalog connection')
                if isinstance(response, dict) and response.get('id') == ident:
                    if 'result' not in response:
                        raise RuntimeError('agy refused ' + method)
                    return response['result']

        threading.Thread(target=read_stdout, daemon=True).start()
        try:
            request(1, 'initialize', {
                'protocolVersion': 1,
                'clientCapabilities': {},
                'clientInfo': {'name': 'central', 'title': 'Central', 'version': '1'},
            })
            opened = request(2, 'session/new', {'cwd': scratch, 'mcpServers': []})
            session_id = opened['sessionId']
            config_options = opened.get('configOptions') or []
            model_opt = next(
                (opt for opt in config_options if opt.get('category') == 'model' and opt.get('type') == 'select'),
                None,
            )
            if not model_opt:
                raise RuntimeError('agy did not advertise model configOptions')
            models = [opt['value'] for opt in model_opt.get('options', []) if opt.get('value')]
            efforts = {}
            for idx, model_id in enumerate(models, start=3):
                updated = request(idx, 'session/set_config_option', {
                    'sessionId': session_id,
                    'configId': model_opt['id'],
                    'value': model_id,
                })
                opts = updated.get('configOptions') or []
                thought_opt = next(
                    (opt for opt in opts if opt.get('category') == 'thought_level' and opt.get('type') == 'select'),
                    None,
                )
                if thought_opt:
                    efforts[model_id] = {
                        'values': [opt['value'] for opt in thought_opt.get('options', []) if opt.get('value')],
                        'default': thought_opt.get('currentValue'),
                    }
                else:
                    efforts[model_id] = {'values': [], 'default': None}
            return set(models), efforts
        finally:
            if child.stdin and not child.stdin.closed:
                child.stdin.close()
            try:
                child.wait(timeout=1)
            except subprocess.TimeoutExpired:
                if os.name == 'nt':
                    child.kill()
                else:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                child.wait(timeout=4)
```
Update `provider_models` and `main()`:
```python
def provider_models(provider, binary):
    if provider == 'opencode':
        result = subprocess.run(
            [binary, 'models', '--standalone'], capture_output=True, text=True,
            timeout=25, check=True,
        )
        return {
            line.strip() for line in result.stdout.splitlines()
            if re.fullmatch(r'[^\s/]+/[^\s]+', line.strip())
        }, {}
    if provider == 'agy':
        return agy_acp_models(binary)
    return app_server_models(binary, provider)
```
In `main()`:
```python
    for provider in ('codex', 'muse', 'opencode', 'agy'):
        try:
            config = load_json(args.state_dir / (provider + '.json'))
            binary = config.get('binary', provider)
            models, efforts = provider_models(provider, binary)
            if provider == 'codex':
                write_json(args.state_dir / 'codex-model-efforts.json', efforts)
            elif provider == 'agy':
                write_json(args.state_dir / 'agy-model-efforts.json', efforts)
            catalogs[provider] = sorted(models)
```

- [ ] **Step 2: Update `web/src/api/types.ts`, `web/src/api/client.ts`, and `web/src/features/settings/Modals.tsx`**

In `web/src/api/types.ts`:
```ts
  provider: 'codex' | 'muse' | 'opencode' | 'agy';
```
In `web/src/api/client.ts`:
```ts
      provider: 'codex' | 'muse' | 'opencode' | 'agy';
```
In `web/src/features/settings/Modals.tsx`:
- Destructure `models` from `useCentral()` in `AgentSettingsModal`.
- Compute deduped suggestions for the selected `provider`:
```ts
  const suggestedModels = Array.from(
    new Set(
      models
        .filter((item) => item.provider === provider)
        .flatMap((item) => [...item.models, ...(item.discovered ?? [])]),
    ),
  ).sort();
```
- Add `<option value="agy">agy</option>` inside the provider `<select>`.
- Add `list="central-model-suggestions"` to the model `<input>` and render:
```tsx
          <datalist id="central-model-suggestions">
            {suggestedModels.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
```

- [ ] **Step 3: Add unit tests in `web/src/api/__tests__/client.test.ts` and `web/src/features/__tests__/inspector.test.tsx`**

In `web/src/api/__tests__/client.test.ts`, assert `saveProviderSetting` accepts `provider: 'agy'` and POSTs `/app/provider-settings`.
In `web/src/features/__tests__/inspector.test.tsx`, add a test verifying `AgentSettingsModal` lists `<option value="agy">agy</option>`, populates `<datalist id="central-model-suggestions">` from `/app/models` for `agy` (both `models` and `discovered`), and submits `provider: 'agy'` when creating a profile.

- [ ] **Step 4: Run frontend checks, rebuild bundle, and run server security/bundle tests**

Run:
```bash
pnpm --dir web typecheck && pnpm --dir web test && pnpm --dir web build && cargo test -p central-server --test release_security --test web_drift_ui
```
Expected: ALL pass (0 TS errors, all Vitest suites green, `release_security` 6/6 green, `web_drift_ui` 1/1 green with zero runtime style-injector markers).

- [ ] **Step 5: Commit Web UI & dist bundle**

```bash
git add web/src/api/types.ts web/src/api/client.ts web/src/features/settings/Modals.tsx web/src/api/__tests__/client.test.ts web/src/features/__tests__/inspector.test.tsx crates/central-server/web/dist/
git commit -m "feat(web): support agy provider and model suggestions in AgentSettingsModal"
```

---

### Task 5: Full Workspace Verification & Live Smoke Test with Local `agy 1.6.2`

**Files:** None created in repo (uses isolated `/tmp/central-agy-smoke/` and cleans it up afterward).

- [ ] **Step 1: Run full workspace tests**

Run: `cargo test --workspace --quiet`
Expected: exit 0, 0 failed (1 pre-existing ignored allowed).

- [ ] **Step 2: Smoke test `scripts/refresh-model-catalog.py` against local `agy 1.6.2`**

Run:
```bash
rm -rf /tmp/central-agy-smoke && mkdir -p /tmp/central-agy-smoke/state && \
python3 scripts/refresh-model-catalog.py --state-dir /tmp/central-agy-smoke/state && \
cat /tmp/central-agy-smoke/state/model-catalog.json && \
cat /tmp/central-agy-smoke/state/agy-model-efforts.json
```
Expected: `agy` reports base model IDs (including `gemini-4-neon`, `gemini-4-hydrogen`, `gemini-pro-orchestrator-neon`) and `agy-model-efforts.json` records `values: []` for `gemini-pro-orchestrator-neon` and non-empty effort lists for `gemini-4-neon` / `gemini-4-hydrogen`.

- [ ] **Step 3: Live smoke test with real `central-server` daemon + `agy.json` on a temp Git repo**

1. Build `cargo build -p central-server --bin central-server && cargo build -p central-cli --bin central`.
2. Create `/tmp/central-agy-smoke/repo` (`git init`, `echo "agy-live-ok-77" > secret.txt`, commit).
3. Write `/tmp/central-agy-smoke/state/agy.json` (`cli_version: "1.6.2"`, `surveyed_models: ["gemini-4-hydrogen", "gemini-4-neon"]`, `sandbox: false`).
4. Start `CENTRAL_SCAN_MS=500 ./target/debug/central-server --state-dir /tmp/central-agy-smoke/state --listen 127.0.0.1:18771` (`IsDaemon: true`).
5. Create a run + `agy` profile (`gemini-4-hydrogen`, `effort: "low"`), bind as Leader, and verify:
   - `GET /app/runs/{id}/leader-workspace-access` returns `readable: true`.
   - 1 live read-only Leader chat turn quotes `agy-live-ok-77` from `secret.txt`, streams preview, and `git -C /tmp/central-agy-smoke/repo status --short` stays completely empty.
   - 1 live Worker ACP turn (`workspace_read_only = false`) opens cleanly via `agy acp` and negotiates `mode=default`, `model`, and `thought_level`.
6. Stage `daemon.token` and verify via `browser` subagent (`Model: "flash"`) at `http://127.0.0.1:18771/app` that `agy` appears under **Harnesses trên daemon** and in the provider `<select>` of **Agent Settings**, with `0` console errors, `0` CSP violations, `0` `<style>` tags, and `0` HTTP 4xx/5xx.
7. Stop the temp daemon via `manage_task`, delete `/tmp/central-agy-smoke` and the staged token file.
