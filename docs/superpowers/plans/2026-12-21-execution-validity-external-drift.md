# Execution Validity & External Drift Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build domain-owned Execution Validity tracking, read-only local Git drift detection, hard fencing across result/verification/integration paths, 2-branch smart reuse (`VerifyAgain` / `Repair` / `Discard`), safe cancellation settlement (`SettleAttemptCancellation`), and 1-click CLI + `/app` UX matching `docs/superpowers/specs/2026-12-21-execution-validity-external-drift-design.md` (`61b707b`).

**Architecture:** Pure domain state, monotone/self-clearing `classify_drift`, and fencing live in `central-domain` using `#[serde(default)]` sidecar maps on `RunState` (leaving `Attempt` frozen). `central-application` defines the read-only `WorldObserver` port, shared pre-commit fencing helper for `RecordWorkerResult`, pre-promotion validity gate for integration, 2-branch `reverify`, and `SettleAttemptCancellation` execution inside `Runtime::dispatch_once`. `central-infrastructure` provides the argv-only `GitWorldObserver` built on `workspace::git::Git`, `central-server` wires the scan loop (with instant wake-up and 2s dirty debounce), 6 v1 endpoints, SSE events, read models, and `/app` UI, and `central-cli` exposes 6 matching commands.

**Tech Stack:** Rust workspace (`central-domain`, `central-application`, `central-infrastructure`, `central-server`, `central-cli`), Axum 0.8, Tokio, DuckDB, `sha2`, `git` (argv-only, owned empty hooks dir, `git merge-tree --write-tree` with Git < 2.38 fallback), vanilla HTML/CSS/JS (`/app`).

## Global Constraints

- `central-domain` is strictly pure (no IO, deterministic for given inputs).
- Keep struct `Attempt` and `PlanDocumentV1` frozen; every new field on `RunState`, `WorldSnapshot`, `StaleCandidate`, `DriftPolicy`, `Command::StartDispatch`, `Command::RecordWorkerResult`, and `Command::RecordIntegration` carries `#[serde(default)]` for 100% replay compatibility.
- Default `DriftPolicy::auto_cancel_on_stale` is `false`; default `max_auto_restarts_per_task` is `2` (validated `<= 10`).
- `MAX_RECENT_EXTERNAL_CHANGES = 64`; when `oldest_retained_world_revision > base_world.revision`, `UpdateAttemptFootprint` fails closed (never auto-clears `Uncertain(UnknownFootprint)` to `Valid`).
- `AttemptValidityRecord` applies **only** to worker implementation/repair attempts — exclude `state.leader_attempts` and `TaskKind::Integration`.
- `Stale` and `Uncertain(GlobalConfigChanged)` never auto-downgrade; only `Uncertain(UnknownFootprint)` auto-clears to `Valid` when `observed_paths` is non-empty, ring-buffer is intact, and zero recent changes overlap or touch `global_config_patterns`.
- `AssessReuse(ReuseDecision::ReuseUnchangedEvidence)` is strictly forbidden for `StaleReason::ExternalDrift`.
- `Effect::CancelAttempt` always settles via `Command::SettleAttemptCancellation` through `execute()` (never `store.replace_state`) with a never-rollback invariant for `AttemptStatus::Cancelled`.
- System-only commands (`RecordExternalChange`, `UpdateAttemptFootprint`, `RecordDriftReverification`, `SettleAttemptCancellation`, `RecordApplyProbe`, `RecordIntegration`) return HTTP `403` on `POST /v1/commands` for all actors, including owner.
- Handover safety: `MAX_HANDOVER_GENERATED_BYTES = 32 * 1024`, `MAX_HANDOVER_DOMAIN_BYTES = 100 * 1024`; `build_drift_handover` withholds diff bodies for sensitive files (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `*.p12`, `*.pfx`, `credentials*` → `[diff withheld: sensitive file]`) and scrubs all output through shared `central_application::redaction::redact_text`.
- All Git inspection is strictly read-only, argv-only, `core.hooksPath=<owned-empty>`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`, validates every commit/tree OID as strictly 40 or 64 ASCII hex chars (rejects leading `-`), uses `--` after revisions in `git diff`, checks `symlink_metadata` (`is_file()`) + `contained_path` + `File::open(...).take(MAX_HASH_BYTES + 1)` before hashing dirty files (falling back to metadata digest for symlinks/FIFOs/devices), and never mutates the user's main working tree.
- Do not touch Crash Recovery / `UnknownOutcome` auto-probing (separate spec) or non-Git adapters (`ChangeSource::External(String)` is domain-only placeholder).
- Final gates required: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

---

## File Structure

| Action | File | Single Responsibility |
|---|---|---|
| Create | `crates/central-domain/src/validity.rs` | `WorldRevision`, `WorldSnapshot`, `ChangeSource`, `ExternalChange`, `ResourceFootprint`, `DriftReason`, `ExecutionValidity`, `AttemptValidityRecord`, `PendingStaleRestart`, `DriftPolicy`, `normalize_path`, `classify_drift`, `reevaluate_with_footprint` |
| Create | `crates/central-domain/tests/execution_validity.rs` | Unit tests for classification, normalization, self-clear vs fail-closed truncation, and replay-compat |
| Modify | `crates/central-domain/src/error.rs` | Add `DomainError::StaleTarget(String)` |
| Modify | `crates/central-domain/src/run.rs` | Add 9 `#[serde(default)]` sidecar fields to `RunState` |
| Modify | `crates/central-domain/src/revision.rs` | Add `StaleReason`, `ApplyProbeSummary`, and 4 `#[serde(default)]` fields on `StaleCandidate` |
| Modify | `crates/central-domain/src/lib.rs` | Re-export `validity` and new `revision` types |
| Modify | `crates/central-domain/src/command.rs` | Extend `StartDispatch`, `RecordWorkerResult`, `RecordIntegration`; add 6 new commands |
| Modify | `crates/central-domain/src/event.rs` | Add 7 new drift/cancellation events |
| Modify | `crates/central-domain/src/decision.rs` | Implement command handlers, fencing rules, `SettleAttemptCancellation`, `RestartStaleAttempt`, `RecordDriftReverification`, and block `ReuseUnchangedEvidence` on `ExternalDrift` |
| Create | `crates/central-domain/tests/drift_fencing.rs` | Unit tests for every command handler, fencing gate, cancellation settlement, and cap/unblock flow |
| Modify | `crates/central-application/src/contracts.rs` | Map `DomainError::StaleTarget` → `AppError::Conflict` (`stale_target`) |
| Create | `crates/central-application/src/redaction.rs` | Shared `redact_text` scrubber and `is_sensitive_path` diff filter |
| Create | `crates/central-application/src/ports/drift.rs` | `ObservedWorld`, `ApplyProbe`, `WorldObserver` port trait |
| Modify | `crates/central-application/src/ports/workspace.rs` | Add `live_workspace_ref` default method |
| Modify | `crates/central-application/src/ports/mod.rs` | Export drift port types |
| Create | `crates/central-application/src/validity.rs` | `commit_worker_result_fenced`, `pre_promotion_validity_gate`, `record_external_change_if_drifted`, `reverify_stale_candidate`, `build_drift_handover`, `recommend_drift_reuse` |
| Modify | `crates/central-application/src/lib.rs` | Export `validity` and `redaction` modules |
| Modify | `crates/central-application/src/runtime.rs` | Add `system_actor_id`, flush `RespondToRequest` errors before settling `Effect::CancelAttempt` via `Command::SettleAttemptCancellation`, fold `DriftReverified` in `queue_leader_review` |
| Modify | `crates/central-application/src/quality_loop.rs` | `submit_verdict` folds `Event::WorkerResultRecorded` + `Event::DriftReverified` to preserve latest `(input_hash, candidate_hash, criteria_hash)` seal |
| Modify | `crates/central-application/src/dispatcher.rs` | Change `WorktreeSite::Worktree(WorkspaceRef)`, add `with_world_observer`/`with_drift_urgent`/`with_scan_notify`, anchor `StartDispatch.base_world` to `worktree.base_commit`, pass `declared_scope`, run fresh drift check + `pre_promotion_validity_gate` BEFORE `auto_integrate()`, emit `SiblingPromotion` after commit |
| Create | `crates/central-application/tests/drift_orchestration.rs` | Orchestration tests with fake `WorldObserver` |
| Modify | `crates/central-infrastructure/src/workspace/git.rs` | Add `GitOutput` and `Git::run_raw` preserving raw stdout bytes and non-zero exit stdout |
| Create | `crates/central-infrastructure/src/workspace/git_observer.rs` | Read-only argv-only `GitWorldObserver` (OID validation, `--`, `symlink_metadata`/`contained_path`/`take`, `run_raw`, stable `Unavailable` codes) + `materialize_clean_candidate` helper |
| Modify | `crates/central-infrastructure/src/workspace/mod.rs` | Export `GitWorldObserver` and implement `WorkspaceManager::live_workspace_ref` |
| Create | `crates/central-infrastructure/tests/git_world_observer.rs` | Real temporary Git repo tests (commit, rebase/reset, dirty repeat edit, rename, merge-tree Clean/Conflict, unborn HEAD, non-git, zero hooks, OID flag injection, symlink escape, FIFO non-blocking, first-file unstaged `run_raw`) |
| Modify | `crates/central-server/src/http/mod.rs` | Add `world_observer` & `drift_urgent` to `AppState`, mount 6 new routes |
| Modify | `crates/central-server/src/http/sync.rs` | Set `drift_urgent` and notify `scan_notify` on `POST /v1/runs/{id}/sync` |
| Modify | `crates/central-server/src/http/origin.rs` | Allow `PUT` in `ACCESS_CONTROL_ALLOW_METHODS` |
| Modify | `crates/central-server/src/bootstrap.rs` | Construct `GitWorldObserver` and wire into `AppState` |
| Modify | `crates/central-server/src/scan.rs` | Urgent drift check before `should_tick`, per-tick repo dedup, 2s dirty debounce, `.git/index.lock` tolerance, worktree footprint updates via `live_workspace_ref`, pass `world_observer` + `drift_urgent` to `Scheduler` |
| Create | `crates/central-server/tests/drift_scan.rs` | Scan-loop debounce, urgent wake, dedup, and transient lock tests |
| Create | `crates/central-server/src/http/drift.rs` | 6 new HTTP handlers (`drift/check`, `drift-policy`, `attempts/{attempt}/restart`, `stale/{attempt}/reverify|repair|discard`) |
| Modify | `crates/central-server/src/http/commands.rs` | Reject 4 system-only commands with `403`; route `RecordWorkerResult` through `commit_worker_result_fenced` |
| Modify | `crates/central-server/src/http/results.rs` | Route `commit_worker_result` through `commit_worker_result_fenced` (also covers MCP `report_result`) |
| Modify | `crates/central-server/src/http/integration.rs` | Run `pre_promotion_validity_gate` BEFORE `state.workspace.auto_integrate()` and emit `SiblingPromotion` on success |
| Modify | `crates/central-server/src/api/read_models.rs` | Extend `RunSnapshotV1` (`world_state`, `drift_policy`, `tasks.*`, `attempts.*`, `stale_candidates.*`) |
| Modify | `contracts/openapi-v1.yaml` & `contracts/openapi-v1.json` | Mirror additive schema & 6 new endpoints |
| Create | `crates/central-server/tests/drift_api.rs` | API, auth (`403`), `409 stale_target`, SSE events, and MCP bypass tests |
| Modify | `crates/central-cli/src/main.rs` & `crates/central-cli/src/commands.rs` | Add 6 CLI commands (`drift check`, `drift policy`, `attempt restart`, `stale reverify|repair|discard`) |
| Modify | `crates/central-cli/tests/api_parity.rs` | CLI parity tests for all 6 new commands |
| Modify | `crates/central-server/web/index.html`, `workspace.css`, `workspace.js` | Dual badges, auto-restart banner, 5-tier `#need` priority, session mute `(attempt_id, detected_at_world)`, 3-branch Drift Modal, drift policy toggle anchors |
| Create | `crates/central-server/tests/web_drift_ui.rs` | Pure JS/DOM state test via `node` validating all `/app` drift branches, priority, mute, and copy |

---

### Task 1: Domain Validity Model, Pure `classify_drift` & `StaleTarget` Error

**Files:**
- Create: `crates/central-domain/src/validity.rs`
- Create: `crates/central-domain/tests/execution_validity.rs`
- Modify: `crates/central-domain/src/error.rs`
- Modify: `crates/central-domain/src/run.rs`
- Modify: `crates/central-domain/src/revision.rs`
- Modify: `crates/central-domain/src/decision.rs` (update `StaleCandidate` constructor at `decision.rs:2186` with default fields)
- Modify: `crates/central-domain/src/lib.rs`
- Modify: `crates/central-application/src/contracts.rs`

**Interfaces:**
- Consumes: `ActorId`, `AttemptId`, `TaskId`, `Timestamp`, `ContentHash`, `PlanHash`, `ReuseDecision`, `ReuseBindings`, `DomainError`.
- Produces: `MAX_RECENT_EXTERNAL_CHANGES: usize = 64`, `WorldRevision(pub u64)`, `WorldSnapshot`, `ChangeSource`, `ExternalChange`, `ResourceFootprint`, `DriftReason`, `ExecutionValidity`, `AttemptValidityRecord`, `PendingStaleRestart`, `DriftPolicy`, `StaleReason`, `ApplyProbeSummary`, `normalize_path(&str) -> String`, `classify_drift(&AttemptValidityRecord, &ExternalChange, &DriftPolicy) -> ExecutionValidity`, `reevaluate_with_footprint(&AttemptValidityRecord, &[ExternalChange], WorldRevision, &DriftPolicy) -> ExecutionValidity`, `DomainError::StaleTarget(String)`.

- [ ] **Step 1: Write failing tests in `crates/central-domain/tests/execution_validity.rs`**

```rust
use std::collections::BTreeSet;

use central_domain::{
    AttemptValidityRecord, ChangeSource, DriftPolicy, DriftReason, ExecutionValidity,
    ExternalChange, ResourceFootprint, RunId, RunState, Timestamp, WorldRevision, WorldSnapshot,
    classify_drift, normalize_path, reevaluate_with_footprint,
};

fn snap(rev: u64, head: &str) -> WorldSnapshot {
    WorldSnapshot {
        revision: WorldRevision(rev),
        source_kind: "git".to_string(),
        head_ref: head.to_string(),
        dirty_fingerprint: "fp0".to_string(),
        dirty_digests: Default::default(),
        observed_at: Timestamp(rev * 10),
    }
}

fn change(rev: u64, source: ChangeSource, paths: &[&str]) -> ExternalChange {
    ExternalChange {
        world_revision: WorldRevision(rev),
        source,
        from_fingerprint: "a".to_string(),
        to_fingerprint: "b".to_string(),
        touched_paths: paths.iter().map(|p| normalize_path(p)).collect(),
        at: Timestamp(rev * 10),
    }
}

fn record(rev: u64, scope: &[&str], observed: &[&str]) -> AttemptValidityRecord {
    AttemptValidityRecord {
        base_world: snap(rev, "abc"),
        footprint: ResourceFootprint {
            declared_scope: scope.iter().map(|s| s.to_string()).collect(),
            observed_paths: observed.iter().map(|s| normalize_path(s)).collect(),
        },
        validity: ExecutionValidity::Valid,
        auto_cancel_requested: false,
    }
}

#[test]
fn normalize_windows_and_relative_prefixes() {
    assert_eq!(normalize_path(r".\crates\auth\src\lib.rs"), "crates/auth/src/lib.rs");
    assert_eq!(normalize_path("./crates/auth/"), "crates/auth");
}

#[test]
fn direct_prefix_overlap_marks_stale_with_sibling_reason() {
    let rec = record(1, &["crates/auth/"], &[]);
    let ch = change(2, ChangeSource::SiblingPromotion, &[r"crates\auth\login.rs"]);
    assert_eq!(
        classify_drift(&rec, &ch, &DriftPolicy::default()),
        ExecutionValidity::Stale {
            reason: DriftReason::SiblingPromotionOverlap,
            source: ChangeSource::SiblingPromotion,
            drifted_paths: vec!["crates/auth/login.rs".to_string()],
            detected_at_world: WorldRevision(2),
        }
    );
}

#[test]
fn unrelated_path_keeps_valid() {
    let rec = record(1, &["crates/auth/"], &[]);
    let ch = change(2, ChangeSource::WorkingTreeDirty, &["docs/notes.md"]);
    assert_eq!(classify_drift(&rec, &ch, &DriftPolicy::default()), ExecutionValidity::Valid);
}

#[test]
fn global_config_change_marks_uncertain_and_never_downgrades() {
    let mut rec = record(1, &["crates/auth/"], &[]);
    let policy = DriftPolicy::default();
    rec.validity = classify_drift(&rec, &change(2, ChangeSource::RepositoryHead, &["Cargo.toml"]), &policy);
    assert!(matches!(rec.validity, ExecutionValidity::Uncertain { reason: DriftReason::GlobalConfigChanged, .. }));
    let after = reevaluate_with_footprint(
        &rec,
        &[change(2, ChangeSource::RepositoryHead, &["Cargo.toml"])],
        WorldRevision(0),
        &policy,
    );
    assert!(matches!(after, ExecutionValidity::Uncertain { reason: DriftReason::GlobalConfigChanged, .. }));
}

#[test]
fn unknown_footprint_self_clears_when_observed_paths_are_disjoint_and_history_intact() {
    let mut rec = record(1, &[], &[]);
    let policy = DriftPolicy::default();
    let ch = change(2, ChangeSource::WorkingTreeDirty, &["README.md"]);
    rec.validity = classify_drift(&rec, &ch, &policy);
    assert!(matches!(rec.validity, ExecutionValidity::Uncertain { reason: DriftReason::UnknownFootprint, .. }));

    rec.footprint.observed_paths = BTreeSet::from(["src/feature.rs".to_string()]);
    assert_eq!(
        reevaluate_with_footprint(&rec, &[ch.clone()], WorldRevision(1), &policy),
        ExecutionValidity::Valid
    );
    // Truncated ring buffer fails closed: stays Uncertain.
    assert!(matches!(
        reevaluate_with_footprint(&rec, &[ch], WorldRevision(2), &policy),
        ExecutionValidity::Uncertain { reason: DriftReason::UnknownFootprint, .. }
    ));
}

#[test]
fn old_run_state_json_deserializes_with_defaults() {
    let fresh = RunState::new(RunId::from_u128(1));
    let mut value = serde_json::to_value(&fresh).unwrap();
    let obj = value.as_object_mut().unwrap();
    for key in [
        "world_state",
        "world_revision",
        "drift_policy",
        "attempt_validity",
        "recent_external_changes",
        "oldest_retained_world_revision",
        "pending_stale_restarts",
        "auto_restarts_used",
        "drift_blocked_tasks",
    ] {
        obj.remove(key);
    }
    let decoded: RunState = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.world_revision, WorldRevision(0));
    assert!(!decoded.drift_policy.auto_cancel_on_stale);
    assert_eq!(decoded.drift_policy.max_auto_restarts_per_task, 2);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-domain --test execution_validity`
Expected: FAIL with missing module/types (`unresolved import central_domain::classify_drift`).

- [ ] **Step 3: Implement `crates/central-domain/src/validity.rs` and update `error.rs`, `run.rs`, `revision.rs`, `lib.rs`, `contracts.rs`**

Create `crates/central-domain/src/validity.rs`:

```rust
//! Pure execution-validity model and external-drift classification.
//! No IO; deterministic for given inputs.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ActorId, AttemptId, Timestamp};

/// Maximum retained `ExternalChange` records on `RunState`.
pub const MAX_RECENT_EXTERNAL_CHANGES: usize = 64;
/// Default safety cap for `auto_cancel_on_stale` restarts per task.
pub const DEFAULT_MAX_AUTO_RESTARTS_PER_TASK: u8 = 2;
/// Hard validation upper bound for `max_auto_restarts_per_task`.
pub const MAX_AUTO_RESTARTS_LIMIT: u8 = 10;

fn default_max_auto_restarts() -> u8 {
    DEFAULT_MAX_AUTO_RESTARTS_PER_TASK
}

/// Monotone external-world revision and fencing token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WorldRevision(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub revision: WorldRevision,
    pub source_kind: String,
    pub head_ref: String,
    pub dirty_fingerprint: String,
    #[serde(default)]
    pub dirty_digests: BTreeMap<String, String>,
    pub observed_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeSource {
    RepositoryHead,
    WorkingTreeDirty,
    SiblingPromotion,
    ManualSync,
    External(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalChange {
    pub world_revision: WorldRevision,
    pub source: ChangeSource,
    pub from_fingerprint: String,
    pub to_fingerprint: String,
    pub touched_paths: BTreeSet<String>,
    pub at: Timestamp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceFootprint {
    #[serde(default)]
    pub declared_scope: Vec<String>,
    #[serde(default)]
    pub observed_paths: BTreeSet<String>,
}

impl ResourceFootprint {
    pub fn is_empty(&self) -> bool {
        self.declared_scope.iter().all(|s| normalize_path(s).is_empty())
            && self.observed_paths.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftReason {
    DirectPathOverlap,
    SiblingPromotionOverlap,
    GlobalConfigChanged,
    UnknownFootprint,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionValidity {
    #[default]
    Valid,
    Uncertain {
        reason: DriftReason,
        source: ChangeSource,
        drifted_paths: Vec<String>,
        detected_at_world: WorldRevision,
    },
    Stale {
        reason: DriftReason,
        source: ChangeSource,
        drifted_paths: Vec<String>,
        detected_at_world: WorldRevision,
    },
}

impl ExecutionValidity {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid)
    }
    pub fn is_stale(&self) -> bool {
        matches!(self, Self::Stale { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptValidityRecord {
    pub base_world: WorldSnapshot,
    #[serde(default)]
    pub footprint: ResourceFootprint,
    #[serde(default)]
    pub validity: ExecutionValidity,
    #[serde(default)]
    pub auto_cancel_requested: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingStaleRestart {
    pub new_attempt: AttemptId,
    pub handover_input: String,
    pub resources: Vec<String>,
    pub max_parallel: usize,
    pub requested_by: ActorId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftPolicy {
    #[serde(default)]
    pub auto_cancel_on_stale: bool,
    #[serde(default = "default_max_auto_restarts")]
    pub max_auto_restarts_per_task: u8,
    #[serde(default = "default_global_config_patterns")]
    pub global_config_patterns: Vec<String>,
}

pub fn default_global_config_patterns() -> Vec<String> {
    [
        "Cargo.toml",
        "Cargo.lock",
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "pyproject.toml",
        "poetry.lock",
        "go.mod",
        "go.sum",
        ".env*",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

impl Default for DriftPolicy {
    fn default() -> Self {
        Self {
            auto_cancel_on_stale: false,
            max_auto_restarts_per_task: DEFAULT_MAX_AUTO_RESTARTS_PER_TASK,
            global_config_patterns: default_global_config_patterns(),
        }
    }
}

/// Normalize repository-relative paths to POSIX separators without `./` or trailing `/`.
pub fn normalize_path(raw: &str) -> String {
    let mut normalized = raw.trim().replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_string();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

fn path_overlaps(candidate: &str, scope_entry: &str) -> bool {
    let c = normalize_path(candidate);
    let s = normalize_path(scope_entry);
    if c.is_empty() || s.is_empty() {
        return false;
    }
    c == s || c.starts_with(&format!("{s}/")) || s.starts_with(&format!("{c}/"))
}

fn matches_config_pattern(path: &str, pattern: &str) -> bool {
    let norm = normalize_path(path);
    let base = norm.rsplit('/').next().unwrap_or(norm.as_str());
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if let Some(prefix) = pat.strip_suffix('*') {
        base.starts_with(prefix) || norm.starts_with(prefix)
    } else {
        base == pat || norm == pat
    }
}

fn merge_paths(existing: &[String], added: &[String]) -> Vec<String> {
    let mut set: BTreeSet<String> = existing.iter().map(|s| normalize_path(s)).collect();
    set.extend(added.iter().map(|s| normalize_path(s)));
    set.into_iter().collect()
}

/// Classify one `ExternalChange` against an attempt record, preserving strict
/// monotonicity for `Stale` and `Uncertain(GlobalConfigChanged)`.
pub fn classify_drift(
    record: &AttemptValidityRecord,
    change: &ExternalChange,
    policy: &DriftPolicy,
) -> ExecutionValidity {
    if change.touched_paths.is_empty() {
        return record.validity.clone();
    }
    let normalized_touched: Vec<String> = change
        .touched_paths
        .iter()
        .map(|p| normalize_path(p))
        .filter(|p| !p.is_empty())
        .collect();
    if normalized_touched.is_empty() {
        return record.validity.clone();
    }

    let direct_hits: Vec<String> = normalized_touched
        .iter()
        .filter(|p| {
            record.footprint.observed_paths.iter().any(|s| path_overlaps(p, s))
                || record.footprint.declared_scope.iter().any(|s| path_overlaps(p, s))
        })
        .cloned()
        .collect();

    if !direct_hits.is_empty() {
        let reason = if change.source == ChangeSource::SiblingPromotion {
            DriftReason::SiblingPromotionOverlap
        } else {
            DriftReason::DirectPathOverlap
        };
        return match &record.validity {
            ExecutionValidity::Stale {
                drifted_paths,
                reason: existing_reason,
                source: existing_source,
                detected_at_world,
            } => ExecutionValidity::Stale {
                reason: *existing_reason,
                source: existing_source.clone(),
                drifted_paths: merge_paths(drifted_paths, &direct_hits),
                detected_at_world: (*detected_at_world).max(change.world_revision),
            },
            _ => ExecutionValidity::Stale {
                reason,
                source: change.source.clone(),
                drifted_paths: merge_paths(&[], &direct_hits),
                detected_at_world: change.world_revision,
            },
        };
    }

    // Already Stale stays Stale.
    if matches!(record.validity, ExecutionValidity::Stale { .. }) {
        return record.validity.clone();
    }

    let config_hits: Vec<String> = normalized_touched
        .iter()
        .filter(|p| policy.global_config_patterns.iter().any(|pat| matches_config_pattern(p, pat)))
        .cloned()
        .collect();

    if !config_hits.is_empty() {
        return match &record.validity {
            ExecutionValidity::Uncertain {
                reason: DriftReason::GlobalConfigChanged,
                drifted_paths,
                source,
                detected_at_world,
            } => ExecutionValidity::Uncertain {
                reason: DriftReason::GlobalConfigChanged,
                source: source.clone(),
                drifted_paths: merge_paths(drifted_paths, &config_hits),
                detected_at_world: (*detected_at_world).max(change.world_revision),
            },
            _ => ExecutionValidity::Uncertain {
                reason: DriftReason::GlobalConfigChanged,
                source: change.source.clone(),
                drifted_paths: merge_paths(&[], &config_hits),
                detected_at_world: change.world_revision,
            },
        };
    }

    if matches!(
        record.validity,
        ExecutionValidity::Uncertain {
            reason: DriftReason::GlobalConfigChanged,
            ..
        }
    ) {
        return record.validity.clone();
    }

    if record.footprint.is_empty() {
        return ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            source: change.source.clone(),
            drifted_paths: merge_paths(&[], &normalized_touched),
            detected_at_world: change.world_revision,
        };
    }

    record.validity.clone()
}

/// Re-evaluate an attempt record after `observed_paths` expands.
/// Self-clears `Uncertain(UnknownFootprint)` back to `Valid` if and only if
/// `oldest_retained_world_revision <= record.base_world.revision` and no change
/// after `base_world.revision` overlaps or touches global config patterns.
pub fn reevaluate_with_footprint(
    record: &AttemptValidityRecord,
    recent_changes: &[ExternalChange],
    oldest_retained_world_revision: WorldRevision,
    policy: &DriftPolicy,
) -> ExecutionValidity {
    let relevant: Vec<&ExternalChange> = recent_changes
        .iter()
        .filter(|c| c.world_revision > record.base_world.revision)
        .collect();

    let mut current = match &record.validity {
        ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            ..
        } if !record.footprint.is_empty()
            && oldest_retained_world_revision <= record.base_world.revision =>
        {
            ExecutionValidity::Valid
        }
        other => other.clone(),
    };

    for ch in relevant {
        let probe_rec = AttemptValidityRecord {
            base_world: record.base_world.clone(),
            footprint: record.footprint.clone(),
            validity: current,
            auto_cancel_requested: record.auto_cancel_requested,
        };
        current = classify_drift(&probe_rec, ch, policy);
    }
    current
}
```

In `crates/central-domain/src/error.rs`: add `StaleTarget(String),` to `DomainError` and `Self::StaleTarget(msg) => write!(f, "stale target: {msg}"),` in `Display`.

In `crates/central-application/src/contracts.rs`: add `| DomainError::StaleTarget(_)` to the `Self::Conflict(error.to_string())` arm of `From<DomainError> for AppError` (its message contains `"stale"`, so `AppError::code()` automatically returns `"stale_target"`).

In `crates/central-domain/src/revision.rs`: add `StaleReason`, `ApplyProbeSummary`, and the 4 `#[serde(default)]` fields on `StaleCandidate`:

```rust
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StaleReason {
    #[default]
    PlanSuperseded,
    ExternalDrift {
        base_world: crate::WorldRevision,
        detected_at_world: crate::WorldRevision,
        drifted_paths: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyProbeSummary {
    Clean { merged_tree: String },
    Conflict { paths: Vec<String> },
    Unavailable { reason: String },
}
```
On `StaleCandidate`, append:
```rust
    #[serde(default)]
    pub reason: StaleReason,
    #[serde(default)]
    pub candidate_commit: Option<String>,
    #[serde(default)]
    pub last_probe: Option<ApplyProbeSummary>,
    #[serde(default)]
    pub last_probe_world: Option<crate::WorldRevision>,
```

In `crates/central-domain/src/run.rs`: add 9 `#[serde(default)]` fields on `RunState` and initialize them in `RunState::new`:
```rust
    #[serde(default)]
    pub world_state: Option<WorldSnapshot>,
    #[serde(default)]
    pub world_revision: WorldRevision,
    #[serde(default)]
    pub drift_policy: DriftPolicy,
    #[serde(default)]
    pub attempt_validity: BTreeMap<AttemptId, AttemptValidityRecord>,
    #[serde(default)]
    pub recent_external_changes: Vec<ExternalChange>,
    #[serde(default)]
    pub oldest_retained_world_revision: WorldRevision,
    #[serde(default)]
    pub pending_stale_restarts: BTreeMap<AttemptId, PendingStaleRestart>,
    #[serde(default)]
    pub auto_restarts_used: BTreeMap<TaskId, u8>,
    #[serde(default)]
    pub drift_blocked_tasks: BTreeSet<TaskId>,
```

In `crates/central-domain/src/lib.rs`: declare `pub mod validity;` and re-export all new types/functions.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-domain --test execution_validity`
Expected: PASS (all 6 tests green).

- [ ] **Step 5: Commit**

```bash
git add crates/central-domain/src/validity.rs crates/central-domain/src/error.rs crates/central-domain/src/run.rs crates/central-domain/src/revision.rs crates/central-domain/src/lib.rs crates/central-domain/tests/execution_validity.rs crates/central-application/src/contracts.rs
git commit -m "feat(domain): add execution validity model and pure drift classifier"
```

---

### Task 2: Domain Commands, Events, Fencing & `SettleAttemptCancellation`

**Files:**
- Modify: `crates/central-domain/src/command.rs`
- Modify: `crates/central-domain/src/event.rs`
- Modify: `crates/central-domain/src/decision.rs`
- Create: `crates/central-domain/tests/drift_fencing.rs`

**Interfaces:**
- Consumes: Task 1 types (`WorldRevision`, `WorldSnapshot`, `ExternalChange`, `DriftPolicy`, `AttemptValidityRecord`, `PendingStaleRestart`, `ExecutionValidity`, `StaleReason`, `DomainError::StaleTarget`).
- Produces:
  - Extended variants: `Command::StartDispatch { attempt, base_world, declared_scope }`, `Command::RecordWorkerResult { attempt, input_hash, candidate_hash, criteria_hash, candidate_commit }`, `Command::RecordIntegration { task, attempt, candidate_commit, previous_head, new_head, check_evidence, candidate_attempts }`.
  - New variants: `Command::RecordExternalChange { snapshot, change }`, `Command::UpdateAttemptFootprint { attempt, observed_paths }`, `Command::SetDriftPolicy { policy }`, `Command::RestartStaleAttempt { attempt, new_attempt, handover_input, resources, max_parallel }`, `Command::SettleAttemptCancellation { attempt, cancelled }`, `Command::RecordApplyProbe { attempt, probe, world_revision }`, `Command::RecordDriftReverification { attempt, world_revision, candidate_hash, candidate_commit, check_evidence }`.
  - New events: `WorldStateObserved`, `AttemptValidityChanged`, `DriftPolicySet`, `StaleAttemptRestarted`, `TaskReopenedForDrift`, `TaskDriftAutoRestartCapped`, `ApplyProbeRecorded`, `DriftReverified { run_id, task_id, attempt_id, world_revision, input_hash, candidate_hash, criteria_hash, check_evidence, at }` (with `#[serde(default)]` on `input_hash` and `criteria_hash` for replay safety).

- [ ] **Step 1: Write failing tests in `crates/central-domain/tests/drift_fencing.rs`**

Test coverage (complete functions covering every invariant from spec §5.2 & §7.1):
1. `record_external_change_marks_overlapping_worker_stale_and_skips_leader_and_integration`
2. `auto_cancel_goes_reconciling_then_cancelled_then_ready_and_caps_at_blocked`
3. `settle_cancellation_never_rolls_back_cancelled_when_gates_close`
4. `restart_stale_attempt_rejects_reconciling_failed_unknown_and_unblocks_capped_task`
5. `record_worker_result_fences_stale_into_stale_candidate_while_keeping_awaiting_verification`
6. `submit_verification_pass_rejects_drifted_attempt_with_stale_target`
7. `assess_reuse_refuses_reuse_unchanged_evidence_for_external_drift`
8. `record_drift_reverification_requires_current_world_revision_and_restores_valid`
9. `record_integration_rejects_stale_candidate_attempts`

```rust
use std::collections::BTreeSet;

use central_domain::{
    Actor, ActorId, AttemptId, ChangeSource, Command, ContentHash, DomainError, DriftPolicy,
    ExecutionValidity, ExternalChange, PlanDocumentV1, PlanTaskV1, ReuseBindings, ReuseDecision,
    RunId, RunState, TaskId, TaskKind, TaskStatus, Timestamp, VerificationOutcome, VerifySpec,
    WorldRevision, WorldSnapshot, decide, plan_hash,
};

fn actor_sys() -> Actor { Actor::system(ActorId::from_u128(99)) }
fn actor_user() -> Actor { Actor::user(ActorId::from_u128(1)) }
fn snap(rev: u64, head: &str) -> WorldSnapshot {
    WorldSnapshot {
        revision: WorldRevision(rev),
        source_kind: "git".to_string(),
        head_ref: head.to_string(),
        dirty_fingerprint: format!("fp{rev}"),
        dirty_digests: Default::default(),
        observed_at: Timestamp(rev * 100),
    }
}
fn ext_change(rev: u64, paths: &[&str]) -> ExternalChange {
    ExternalChange {
        world_revision: WorldRevision(rev),
        source: ChangeSource::RepositoryHead,
        from_fingerprint: "a".to_string(),
        to_fingerprint: format!("fp{rev}"),
        touched_paths: paths.iter().map(|p| p.to_string()).collect(),
        at: Timestamp(rev * 100),
    }
}
fn seed_running_worker(scope: &[&str]) -> (RunState, TaskId, AttemptId) {
    let mut state = RunState::new(RunId::from_u128(10));
    let task_id = TaskId::from_u128(1);
    let attempt_id = AttemptId::from_u128(1);
    let plan = PlanDocumentV1 {
        version: 1,
        goal: "Test".to_string(),
        tasks: vec![PlanTaskV1 {
            id: task_id,
            kind: TaskKind::Implementation,
            objective: "Do work".to_string(),
            inputs: vec![],
            scope: scope.iter().map(|s| s.to_string()).collect(),
            out_of_scope: vec![],
            depends_on: vec![],
            data_depends_on: vec![],
            outputs: vec!["out".to_string()],
            verify: Some(VerifySpec { method: "manual".into(), criteria: vec!["ok".into()] }),
            evidence: vec![],
            profile_id: None,
            permissions: vec![],
            max_repair_rounds: 1,
            requires_approval: vec![],
            handover: String::new(),
            integration: None,
        }],
    };
    let hash = plan_hash(&plan);
    state = decide(&state, &actor_user(), &Command::CreateRun { goal: "Test".into(), repository: "/repo".into() }, Timestamp(1)).unwrap().state;
    state = decide(&state, &actor_user(), &Command::ProposePlan { plan }, Timestamp(2)).unwrap().state;
    state = decide(&state, &actor_user(), &Command::ApprovePlan { plan_hash: hash }, Timestamp(3)).unwrap().state;
    state = decide(&state, &actor_user(), &Command::Resume, Timestamp(4)).unwrap().state;
    state = decide(&state, &actor_sys(), &Command::QueueAttempt {
        attempt: attempt_id,
        task: task_id,
        input: "go".into(),
        resources: vec!["db:test".into()],
        max_parallel: 2,
    }, Timestamp(5)).unwrap().state;
    state = decide(&state, &actor_sys(), &Command::StartDispatch {
        attempt: attempt_id,
        base_world: Some(snap(0, "base")),
        declared_scope: scope.iter().map(|s| s.to_string()).collect(),
    }, Timestamp(6)).unwrap().state;
    (state, task_id, attempt_id)
}

#[test]
fn stale_worker_result_fences_but_keeps_awaiting_verification_and_blocks_pass() {
    let (state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    let d1 = decide(&state, &actor_sys(), &Command::RecordExternalChange {
        snapshot: snap(1, "head2"),
        change: ext_change(1, &["src/auth.rs"]),
    }, Timestamp(10)).unwrap();
    assert!(matches!(d1.state.attempt_validity[&attempt_id].validity, ExecutionValidity::Stale { .. }));

    let worker_actor = Actor { id: ActorId::from_u128(2), kind: central_domain::ActorKind::Worker };
    let d2 = decide(&d1.state, &worker_actor, &Command::RecordWorkerResult {
        attempt: attempt_id,
        input_hash: ContentHash::from_hex("in"),
        candidate_hash: ContentHash::from_hex("cand"),
        criteria_hash: central_domain::criteria_hash_for(&d1.state.tasks[&task_id].verify),
        candidate_commit: Some("deadbeef".into()),
    }, Timestamp(11)).unwrap();
    assert_eq!(d2.state.tasks[&task_id].status, TaskStatus::AwaitingVerification);
    assert!(d2.state.stale_candidates.contains_key(&attempt_id));

    let err = decide(&d2.state, &actor_user(), &Command::AssessReuse {
        attempt: attempt_id,
        decision: ReuseDecision::ReuseUnchangedEvidence,
        current: ReuseBindings {
            input_hash: ContentHash::from_hex("in"),
            candidate_hash: ContentHash::from_hex("cand"),
            criteria_hash: central_domain::criteria_hash_for(&d2.state.tasks[&task_id].verify),
            environment: "env".into(),
        },
    }, Timestamp(12)).unwrap_err();
    assert!(matches!(err, DomainError::InvalidTransition(_)));
}

#[test]
fn auto_cancel_caps_at_blocked_and_restart_unblocks_and_resets_counter() {
    let (mut state, task_id, attempt_id) = seed_running_worker(&["src/auth.rs"]);
    state = decide(&state, &actor_user(), &Command::SetDriftPolicy {
        policy: DriftPolicy { auto_cancel_on_stale: true, max_auto_restarts_per_task: 1, ..Default::default() },
    }, Timestamp(7)).unwrap().state;

    // 1st stale -> Reconciling -> Cancelled -> Ready (used = 1/1)
    let d1 = decide(&state, &actor_sys(), &Command::RecordExternalChange {
        snapshot: snap(1, "h1"), change: ext_change(1, &["src/auth.rs"]),
    }, Timestamp(10)).unwrap();
    assert_eq!(d1.state.attempts[&attempt_id].status, central_domain::AttemptStatus::Reconciling);
    let d2 = decide(&d1.state, &actor_sys(), &Command::SettleAttemptCancellation {
        attempt: attempt_id, cancelled: true,
    }, Timestamp(11)).unwrap();
    assert_eq!(d2.state.tasks[&task_id].status, TaskStatus::Ready);
    assert_eq!(d2.state.auto_restarts_used.get(&task_id).copied(), Some(1));

    // 2nd stale hits cap (1/1) -> Blocked + drift_blocked_tasks
    let a2 = AttemptId::from_u128(2);
    let s3 = decide(&d2.state, &actor_sys(), &Command::QueueAttempt {
        attempt: a2, task: task_id, input: "go2".into(), resources: vec![], max_parallel: 2,
    }, Timestamp(12)).unwrap().state;
    let s4 = decide(&s3, &actor_sys(), &Command::StartDispatch {
        attempt: a2, base_world: Some(snap(1, "h1")), declared_scope: vec!["src/auth.rs".into()],
    }, Timestamp(13)).unwrap().state;
    let s5 = decide(&s4, &actor_sys(), &Command::RecordExternalChange {
        snapshot: snap(2, "h2"), change: ext_change(2, &["src/auth.rs"]),
    }, Timestamp(14)).unwrap().state;
    let s6 = decide(&s5, &actor_sys(), &Command::SettleAttemptCancellation {
        attempt: a2, cancelled: true,
    }, Timestamp(15)).unwrap().state;
    assert_eq!(s6.tasks[&task_id].status, TaskStatus::Blocked);
    assert!(s6.drift_blocked_tasks.contains(&task_id));

    // Manual restart unblocks, resets counter to 0, queues a3 and marks task Running.
    let a3 = AttemptId::from_u128(3);
    let s7 = decide(&s6, &actor_user(), &Command::RestartStaleAttempt {
        attempt: a2, new_attempt: a3, handover_input: "fresh".into(), resources: vec![], max_parallel: 2,
    }, Timestamp(16)).unwrap().state;
    assert_eq!(s7.tasks[&task_id].status, TaskStatus::Running);
    assert_eq!(s7.auto_restarts_used.get(&task_id).copied().unwrap_or(0), 0);
    assert!(!s7.drift_blocked_tasks.contains(&task_id));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-domain --test drift_fencing`
Expected: FAIL with unknown enum variants (`RecordExternalChange`, `SettleAttemptCancellation`, etc.).

- [ ] **Step 3: Add commands, events, and `decide()` handlers**

Update `command.rs` (adding `#[serde(default)]` fields on `StartDispatch`, `RecordWorkerResult`, `RecordIntegration`, and the 6 new command variants), `event.rs` (adding `WorldStateObserved`, `AttemptValidityChanged`, `DriftPolicySet`, `StaleAttemptRestarted`, `TaskReopenedForDrift`, `TaskDriftAutoRestartCapped`, `DriftReverified`), and `decision.rs` implementing every rule listed in Interfaces:
- `StartDispatch`: skip `state.leader_attempts` and `TaskKind::Integration`; create `AttemptValidityRecord` from `base_world.or_else(|| state.world_state.clone())` and replay any `recent_external_changes` with `change.world_revision > base.revision`.
- `RecordExternalChange`: system-only (`ActorKind::System`); increment `world_revision`, append to `recent_external_changes` capped at `MAX_RECENT_EXTERNAL_CHANGES` updating `oldest_retained_world_revision`; evaluate live worker attempts & `AwaitingVerification` attempts; if `auto_cancel_on_stale && !auto_cancel_requested && is_live_status`, transition attempt to `Reconciling`, keep `resource_claims`, set `auto_cancel_requested = true`, emit `Effect::CancelAttempt`.
- `UpdateAttemptFootprint`: system-only; append normalized paths; call `reevaluate_with_footprint`; emit `AttemptValidityChanged` if changed.
- `SetDriftPolicy`: user-only; reject empty pattern or `max_auto_restarts_per_task > MAX_AUTO_RESTARTS_LIMIT`; emit `DriftPolicySet`.
- `SettleAttemptCancellation`: system-only; **never return `Err` on `cancelled: true` once attempt exists**; guard attempt status change with `!central_domain::is_confirmed_terminal(attempt.status)` (so a cancel race never regresses `Completed`/`Failed` to `Cancelled`); release `resource_claims`; handle `pending_stale_restarts` (queue `new_attempt` + `TaskStatus::Running` if gates open, else fallback `TaskStatus::Ready`); else if `auto_cancel_requested` check `auto_restarts_used < max_auto_restarts_per_task` (`Ready` + `TaskReopenedForDrift`, even when `Paused`/held!) vs cap reached (`Blocked` + `drift_blocked_tasks` + `TaskDriftAutoRestartCapped`). On `cancelled: false`, if `!is_confirmed_terminal(attempt.status)` mark `UnknownOutcome`, drop `pending_stale_restarts`, keep claims.
- `RestartStaleAttempt`: user-only; reject `handover_input.len() > 100 * 1024` with `DomainError::InvalidCommand`; enforce all rejection gates (`UnknownOutcome`, `Reconciling`, `Failed`, `pending_stale_restarts`, `leader_attempts`, `TaskKind::Integration`, terminal task, non-`Running` control, `holds`/`revision_holds`/`budget_gate`, `Valid`; allow `Cancelled` iff `drift_blocked_tasks.contains(&task) && auto_cancel_requested`). Live attempt → `Reconciling` + `PendingStaleRestart` + `Effect::CancelAttempt`. `Completed`/`Queued`/`Cancelled(drift_blocked)` → discard `stale_candidates[attempt]` if present, reset `auto_restarts_used = 0` & remove from `drift_blocked_tasks`, queue `new_attempt` with `resources`, set `task.status = TaskStatus::Running`.
- `RecordApplyProbe`: system-only; require `stale_candidates.contains_key(&attempt)` and `StaleReason::ExternalDrift`; update `last_probe = Some(probe)` and `last_probe_world = Some(world_revision)`; emit `Event::ApplyProbeRecorded`.
- `RecordDriftReverification`: system-only; require `world_revision == state.world_revision` and `StaleReason::ExternalDrift` (else `DomainError::StaleTarget`); restore `attempt_validity` to `Valid` re-anchored to `state.world_state`; mark `stale_candidates[attempt].reuse = VerifyAgain`; keep `TaskStatus::AwaitingVerification`; emit `DriftReverified` copying `input_hash` and `criteria_hash` from `stale_candidates[&attempt]`.
- `RecordWorkerResult`: when `attempt_validity[attempt]` is `Uncertain`/`Stale`, still set `task.status = AwaitingVerification` & emit `WorkerResultRecorded`, AND create `StaleCandidate(ExternalDrift)` + emit `StaleCandidateRecorded`.
- `SubmitVerification`: if `report.outcome == Pass` and validity is `Uncertain`/`Stale`, return `DomainError::StaleTarget`.
- `AssessReuse`: if `decision == ReuseUnchangedEvidence` and `reason` is `ExternalDrift`, return `DomainError::InvalidTransition`.
- `RecordIntegration`: check every `id` in `candidate_attempts` **AND** every completed attempt belonging to `task.depends_on` / `task.data_depends_on` in `state.attempt_validity` is not `Uncertain`/`Stale` (else `DomainError::StaleTarget`), so an empty `candidate_attempts` list cannot bypass fencing.
- Update `Event::run_id()`/`Event::at()` in `event.rs` and update existing workspace call sites (`central-domain/tests/{plan_lifecycle,integration_decision}.rs`, `central-application/src/dispatcher.rs`, `central-application/tests/{budget,revision_impact,scheduler}.rs`, `central-server/src/http/results.rs`, `central-server/tests/mcp_structured_tools.rs`) with default empty fields so `cargo test --workspace` stays green right after Task 2.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-domain`
Expected: PASS (fix any exhaustive match sites across workspace crates right after in Task 3–6 or update call sites cleanly with default empty fields).

- [ ] **Step 5: Commit**

```bash
git add crates/central-domain/src/command.rs crates/central-domain/src/event.rs crates/central-domain/src/decision.rs crates/central-domain/tests/drift_fencing.rs
git commit -m "feat(domain): add drift commands, events, fencing and cancellation settlement"
```

---

### Task 3: Application `WorldObserver` Port, Drift Orchestration & Runtime Settlement

**Files:**
- Create: `crates/central-application/src/redaction.rs`
- Create: `crates/central-application/src/ports/drift.rs`
- Create: `crates/central-application/src/validity.rs`
- Create: `crates/central-application/tests/drift_orchestration.rs`
- Modify: `crates/central-application/src/ports/workspace.rs`
- Modify: `crates/central-application/src/ports/mod.rs`
- Modify: `crates/central-application/src/lib.rs`
- Modify: `crates/central-application/src/runtime.rs`
- Modify: `crates/central-application/src/quality_loop.rs`
- Modify: `crates/central-application/src/dispatcher.rs`

**Interfaces:**
- Consumes: Task 1–2 domain types/commands, `WorkspaceManager::seal_live(AttemptId) -> Result<CandidateRef, AppError>`, `Store`, `Runtime`.
- Produces:
  - `ObservedWorld { snapshot: WorldSnapshot, dirty_digests: BTreeMap<String, String> }`
  - `ApplyProbe { Clean { merged_tree }, Conflict { paths }, Unavailable { reason } }`
  - `WorldObserver` trait (`observe_snapshot`, `diff_paths`, `observed_worktree_paths`, `probe_clean_apply`, `materialize_clean_candidate`)
  - `commit_worker_result_fenced(...) -> Result<(Receipt, SealedCandidate), AppError>`
  - `pre_promotion_validity_gate(&RunState, &[AttemptId]) -> Result<(), AppError>`
  - `record_external_change_if_drifted(...) -> Result<Option<WorldRevision>, AppError>`
  - `reverify_stale_candidate(...) -> Result<(ApplyProbeSummary, bool, Receipt), AppError>`
  - `build_drift_handover(&RunState, AttemptId, Option<&str>) -> String`

- [ ] **Step 1: Write failing tests in `crates/central-application/tests/drift_orchestration.rs`**

Use an in-memory fake `WorldObserver` to test:
1. `Runtime::dispatch_once` settles `Effect::CancelAttempt` via `Command::SettleAttemptCancellation` (emits `Event::TaskReopenedForDrift` or `Event::StaleAttemptRestarted` — proves `replace_state` is no longer used for cancel outcomes).
2. `pre_promotion_validity_gate` returns `AppError::Conflict` (`code() == "stale_target"`) BEFORE `auto_integrate()` is called.
3. `commit_worker_result_fenced` observes latest snapshot + worktree footprint before committing `RecordWorkerResult` (so `UnknownFootprint` self-clears when disjoint, and overlapping drift fences into `StaleCandidate(ExternalDrift)`).
4. `reverify_stale_candidate` handles both branches (`has_runnable_checks == true` runs check runner and commits `RecordDriftReverification`; `has_runnable_checks == false` re-seals on new base and keeps `AwaitingVerification`).
5. `submit_verdict` and `queue_leader_review` accept the latest seal from `Event::WorkerResultRecorded` or `Event::DriftReverified` (preserving full `(input_hash, candidate_hash, criteria_hash)`).
6. `build_drift_handover` withholds diff bodies for sensitive files (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `*.p12`, `*.pfx`, `credentials*`), runs `redaction::redact_text` across the entire output, and caps output at `32 * 1024` bytes.
7. `RespondToRequest` error + `CancelAttempt` in the same `dispatch_once` batch succeed without `StaleRevision` (flush `replace_state` before executing `SettleAttemptCancellation`).
8. `commit_worker_result_fenced` runs `RecordApplyProbe` when fencing creates a `StaleCandidate(ExternalDrift)`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-application --test drift_orchestration`
Expected: FAIL (`unresolved import central_application::ports::WorldObserver`).

- [ ] **Step 3: Implement `ports/drift.rs`, `validity.rs`, and update `runtime.rs`, `quality_loop.rs`, `dispatcher.rs`**

Key code points:
- `crates/central-application/src/redaction.rs`: move `redact_text` from `central-server/src/api/read_models.rs`, extend it to scrub `*_KEY=`, `*_SECRET=`, `*_TOKEN=`, and `PRIVATE KEY` blocks, and add `is_sensitive_path(path: &str) -> bool` matching `.env*`, `*.pem`, `*.key`, `id_rsa*`, `*.p12`, `*.pfx`, `credentials*`.
- `crates/central-application/src/ports/workspace.rs`: add `async fn live_workspace_ref(&self, _attempt: AttemptId) -> Result<Option<WorkspaceRef>, AppError> { Ok(None) }` to `WorkspaceManager`.
- `crates/central-application/src/validity.rs`:
  - `commit_worker_result_fenced`: runs `observe_snapshot` + `RecordExternalChange` + `live_workspace_ref` + `observed_worktree_paths` + `UpdateAttemptFootprint` (all using `Actor::system`), calls `seal_live(attempt)` (always **overwriting** caller `candidate_commit`; `None` for scratch), commits `RecordWorkerResult`, and when fenced immediately runs `probe_clean_apply` (or `Unavailable { reason: "no_git_worktree" }`) and commits `Command::RecordApplyProbe`.
  - `reverify_stale_candidate`: runs fresh `probe_clean_apply` + commits `RecordApplyProbe`; when `has_runnable_checks == true`, materializes `merged_tree` onto a temporary detached worktree (never calling `auto_integrate` or moving `good_ref`), executes approved `IntegrationSpec` checks via `CheckRunner`, cleans up the temporary worktree, and commits `RecordDriftReverification` on pass.
  - `build_drift_handover`: omits diff content for `is_sensitive_path` files (`[diff withheld: sensitive file]`), scrubs the full string via `redaction::redact_text`, and truncates to `<= 32 * 1024` bytes.
- `crates/central-application/src/runtime.rs`:
  - Add `system_actor_id: ActorId` (default `ActorId::from_u128(0)`, builder `with_system_actor`) on `struct Runtime`.
  - In `dispatch_once`: collect `pending_cancel_settlements: Vec<(AttemptId, bool)>`; flush `self.store.replace_state(&next_state, state.revision)` for any `RespondToRequest` errors **first**, then iterate `pending_cancel_settlements` and call `self.execute(Actor::system(self.system_actor_id), CommandEnvelope { id: self.ids.next_command_id(), expected_revision: None, command: Command::SettleAttemptCancellation { attempt, cancelled } }).await?`.
  - In `queue_leader_review` (`runtime.rs:212–230`): fold `Event::WorkerResultRecorded` + `Event::DriftReverified` for `(input_hash, candidate_hash, criteria_hash)`.
- `crates/central-application/src/quality_loop.rs` (`lines 455–489`): fold `Event::WorkerResultRecorded` and `Event::DriftReverified` so the latest `(input_hash, candidate_hash, criteria_hash)` supersedes the original seal for `verdict.subject_hash` checks.
- `crates/central-application/src/dispatcher.rs` & `scheduler.rs`:
  - Change `WorktreeSite::Worktree(String)` to `WorktreeSite::Worktree(WorkspaceRef)` to retain `base_commit`.
  - Add `with_world_observer`, `with_drift_urgent`, and `with_scan_notify` builders on `Scheduler` and `Dispatcher`.
  - `dispatch_one`: populate `StartDispatch { attempt, base_world, declared_scope }` with `base_world.head_ref` anchored to `workspace.base_commit` and `declared_scope` from `task.scope` + `task.inputs`.
  - `dispatch_integration`: run fresh `record_external_change_if_drifted` + `UpdateAttemptFootprint` **before** `pre_promotion_validity_gate(&state, &candidate_attempts)?` and **before** `manager.auto_integrate(...)`, pass `candidate_attempts` to `Command::RecordIntegration`, and set `drift_urgent` + emit `ChangeSource::SiblingPromotion` right after commit.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-application`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/central-application/src/ports/drift.rs crates/central-application/src/ports/mod.rs crates/central-application/src/validity.rs crates/central-application/src/lib.rs crates/central-application/src/runtime.rs crates/central-application/src/quality_loop.rs crates/central-application/src/dispatcher.rs crates/central-application/tests/drift_orchestration.rs
git commit -m "feat(application): add WorldObserver port, fencing helpers and cancellation settlement"
```

---

### Task 4: `GitWorldObserver` Infrastructure Adapter

**Files:**
- Modify: `crates/central-infrastructure/src/workspace/git.rs`
- Create: `crates/central-infrastructure/src/workspace/git_observer.rs`
- Modify: `crates/central-infrastructure/src/workspace/mod.rs`
- Create: `crates/central-infrastructure/tests/git_world_observer.rs`

**Interfaces:**
- Consumes: `workspace::git::Git`, `central_application::ports::{ApplyProbe, ObservedWorld, WorldObserver}`.
- Produces: `pub struct GitWorldObserver { git: Git }` implementing `WorldObserver`.

- [ ] **Step 1: Write failing tests in `crates/central-infrastructure/tests/git_world_observer.rs`**

Using `tempfile::TempDir` + real `git` commands:
1. `observe_snapshot_handles_unborn_head_and_non_git_safely`
2. `dirty_digests_detects_repeated_edit_on_same_dirty_file_and_rename`
3. `diff_paths_handles_commit_rebase_and_reset`
4. `probe_clean_apply_returns_clean_and_conflict_without_mutating_main_worktree`
5. `observer_never_triggers_git_hooks`
6. `validate_git_oid_rejects_flag_injection_and_non_hex`
7. `observe_snapshot_refuses_symlink_escape_and_does_not_block_on_fifo`
8. `run_raw_preserves_leading_space_in_porcelain_and_stdout_on_merge_tree_conflict`

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-infrastructure --test git_world_observer`
Expected: FAIL (`unresolved import central_infrastructure::workspace::GitWorldObserver`).

- [ ] **Step 3: Implement `GitWorldObserver`**

Key implementation details:
- `crates/central-infrastructure/src/workspace/git.rs`: add `pub struct GitOutput { pub exit_code: i32, pub stdout: Vec<u8>, pub stderr: String }` and `pub async fn run_raw(&self, repo: &Path, args: &[&str]) -> Result<GitOutput, AppError>` preserving raw stdout bytes (no `.trim()`) and stdout on non-zero exit codes, with the exact same `core.hooksPath`, env, and 60s timeout as `Git::run`.
- `crates/central-infrastructure/src/workspace/mod.rs`: implement `WorkspaceManager::live_workspace_ref` on `GitWorkspaceManager`.
- `crates/central-infrastructure/src/workspace/git_observer.rs`:
  - Add `fn validate_git_oid(raw: &str) -> Result<(), AppError>` requiring strictly 40 or 64 ASCII hex characters (rejecting empty strings and any leading `-`); call it on every `from_head`, `to_head`, `base_commit`, `target_head`, `candidate_commit`, and `merged_tree` before invoking `git`.
  - `observe_snapshot`: use `Git::run_raw` for `git rev-parse HEAD` (treat unborn HEAD as `""`) and `git status --porcelain=v1 -z --untracked-files=normal` (split raw bytes on `\0`, do NOT trim, advance an extra entry for `R`/`C` rename/copy status codes). For each dirty/untracked path, call `std::fs::symlink_metadata(&full_path)` first: only hash bytes when `meta.file_type().is_file()` AND `paths::contained_path(&canonical_repo, &rel_path)` succeeds, reading via `File::open(&full_path)?.take(MAX_HASH_BYTES + 1)`. For symlinks, FIFOs, sockets, devices, or files `> 4 MiB`, fall back to digest `"{status}:special:{len}:{mtime_ns}"`. Sort into `BTreeMap<String, String>` and SHA-256 the canonical map into `dirty_fingerprint`.
  - `diff_paths`: validate OIDs; if `from_head != to_head && !from_head.is_empty() && !to_head.is_empty()`, run `git diff --name-only -z <from_head> <to_head> --` (note the `--` separator); union every key present on exactly one side or with a changed digest between `from_dirty` and `to_dirty`; normalize every path via `central_domain::normalize_path`.
  - `observed_worktree_paths`: validate `base_commit` if non-empty; run `git diff --name-only -z <base_commit> --` union `git status --porcelain=v1 -z --untracked-files=normal` via `run_raw`.
  - `probe_clean_apply`: validate OIDs; invoke `Git::run_raw` for `git merge-tree --write-tree --merge-base=<base_commit> <target_head> <candidate_commit>`: exit `0` → first stdout line as `ApplyProbe::Clean { merged_tree }`; exit `1` → parse conflict paths from `CONFLICT (...)` lines on stdout → `ApplyProbe::Conflict { paths }`; unrecognized option / Git < 2.38 → `ApplyProbe::Unavailable { reason: "git_merge_tree_unsupported".into() }`; other failures → `ApplyProbe::Unavailable { reason: "probe_failed".into() }` (never leak raw stderr or local paths).
  - `materialize_clean_candidate`: validate OIDs; create temporary detached commit from `merged_tree` with parent `target_head` (`git commit-tree <merged_tree> -p <target_head> -m "drift-reverify"`) in object store without touching the main working tree.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-infrastructure --test git_world_observer`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/central-infrastructure/src/workspace/git_observer.rs crates/central-infrastructure/src/workspace/mod.rs crates/central-infrastructure/tests/git_world_observer.rs
git commit -m "feat(infra): add read-only GitWorldObserver with per-file dirty digests and merge-tree probe"
```

---

### Task 5: Daemon Scan-Loop Integration & Dirty Debounce

**Files:**
- Modify: `crates/central-server/src/http/mod.rs`
- Modify: `crates/central-server/src/http/sync.rs`
- Modify: `crates/central-server/src/bootstrap.rs`
- Modify: `crates/central-server/src/scan.rs`
- Create: `crates/central-server/tests/drift_scan.rs`

**Interfaces:**
- Consumes: `WorldObserver`, `record_external_change_if_drifted`, `scan_notify`.
- Produces: `AppState.world_observer: Option<Arc<dyn WorldObserver>>`, `AppState.drift_urgent: Arc<std::sync::atomic::AtomicBool>`, `scan::drift_pass(...)`.

- [ ] **Step 1: Write failing tests in `crates/central-server/tests/drift_scan.rs`**

1. `dirty_edit_debounces_2s_before_committing_record_external_change`
2. `urgent_sibling_promotion_runs_observer_before_should_tick_5s_gate`
3. `multiple_runs_sharing_repo_call_observe_snapshot_once_per_tick`
4. `transient_git_index_lock_error_skips_tick_without_failing_run`

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-server --test drift_scan`
Expected: FAIL (`no function drift_pass`).

- [ ] **Step 3: Wire `GitWorldObserver` into `bootstrap.rs`, `AppState`, and `scan.rs`**

- In `scan.rs`, maintain `pending_dirty: HashMap<PathBuf, (ObservedWorld, Instant)>` and `DIRTY_DEBOUNCE: Duration = Duration::from_secs(2)`.
- Run `drift_pass` **before** the `should_tick` 5s gate whenever `drift_urgent.swap(false, Ordering::AcqRel)` is `true` (set on `SiblingPromotion` and in `http/sync.rs` on `POST /v1/runs/{id}/sync`).
- Pass `world_observer` and `drift_urgent` into `Scheduler` / `Dispatcher` inside `scan.rs`, and call `workspace.live_workspace_ref(attempt)` to refresh `observed_worktree_paths` for live worker attempts.
- Skip runs that are not `Running` or have neither live worker attempts nor `AwaitingVerification` tasks.
- Cache `observe_snapshot` per `repository` path within each tick.
- Fast-path skip when `(head_ref, dirty_fingerprint)` matches `state.world_state`.
- On `.git/index.lock` or timeout errors, log at debug level and continue to the next run.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-server --test drift_scan`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/central-server/src/http/mod.rs crates/central-server/src/bootstrap.rs crates/central-server/src/scan.rs crates/central-server/tests/drift_scan.rs
git commit -m "feat(server): wire WorldObserver into scan loop with urgent bypass and dirty debounce"
```

---

### Task 6: Public API v1 (6 Endpoints), Read Models, Auth Guards & OpenAPI

**Files:**
- Create: `crates/central-server/src/http/drift.rs`
- Create: `crates/central-server/tests/drift_api.rs`
- Modify: `crates/central-server/src/http/mod.rs`
- Modify: `crates/central-server/src/http/commands.rs`
- Modify: `crates/central-server/src/http/results.rs`
- Modify: `crates/central-server/src/http/integration.rs`
- Modify: `crates/central-server/src/http/origin.rs`
- Modify: `crates/central-server/src/api/read_models.rs`
- Modify: `contracts/openapi-v1.yaml`
- Modify: `contracts/openapi-v1.json`

**Interfaces:**
- Consumes: Task 3 application helpers (`commit_worker_result_fenced`, `pre_promotion_validity_gate`, `reverify_stale_candidate`, `build_drift_handover`), Task 5 `AppState.world_observer` & `drift_urgent`.
- Produces:
  - `POST /v1/runs/{id}/drift/check`
  - `PUT /v1/runs/{id}/drift-policy`
  - `POST /v1/runs/{id}/attempts/{attempt}/restart` (body `{ mode?: "handover" | "fresh" }`)
  - `POST /v1/runs/{id}/stale/{attempt}/reverify`
  - `POST /v1/runs/{id}/stale/{attempt}/repair`
  - `POST /v1/runs/{id}/stale/{attempt}/discard`
  - Additive `RunSnapshotV1` fields: `world_state`, `drift_policy`, `tasks.{auto_restarts_used, drift_blocked}`, `attempts.{validity, drift_reason, drift_source, drifted_paths, base_world_revision, auto_cancel_requested, recommended_action}`, `stale_candidates.{reason, drift_source, drifted_paths, base_world_revision, detected_at_world_revision, probe_status, conflicting_paths, has_runnable_checks, recommended_action}`.

- [ ] **Step 1: Write failing tests in `crates/central-server/tests/drift_api.rs`**

1. `system_only_drift_commands_return_403_even_for_owner` (`RecordExternalChange`, `UpdateAttemptFootprint`, `RecordDriftReverification`, `SettleAttemptCancellation`, `RecordApplyProbe`, `RecordIntegration`)
2. `read_and_bridge_tokens_return_403_on_all_six_drift_endpoints`
3. `drift_check_policy_restart_reverify_repair_discard_round_trip`
4. `integration_run_returns_404_for_foreign_attempt_and_409_stale_target_on_fresh_drift`
5. `commands_endpoint_record_worker_result_overwrites_forged_candidate_commit_and_fences`
6. `read_model_projects_world_state_tasks_attempts_and_stale_candidates`
7. `cors_preflight_allows_put_for_drift_policy`

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-server --test drift_api`
Expected: FAIL (`404` / missing routes & fields).

- [ ] **Step 3: Implement `http/drift.rs`, auth guards, shared fencing paths, pre-promotion gate, read models, and OpenAPI updates**

- `http/commands.rs`: add `Command::RecordExternalChange`, `Command::UpdateAttemptFootprint`, `Command::RecordDriftReverification`, `Command::SettleAttemptCancellation`, `Command::RecordApplyProbe`, and `Command::RecordIntegration` to the `forbidden_system()` match arm (`403`). Intercept `Command::RecordWorkerResult` so it runs the same `commit_worker_result_fenced` helper as `http/results.rs` (and MCP `report_result`), **overwriting** caller `candidate_commit` with daemon `seal_live(attempt)` (`None` for scratch) and invoking system pre-check commands with `Actor::system(state.actor.id)`.
- `http/integration.rs`: verify `run_state.attempts.contains_key(&attempt)` (`404` if not part of `run_id`), run fresh `record_external_change_if_drifted` + `UpdateAttemptFootprint` **before** `pre_promotion_validity_gate(&run_state, &[attempt])` and **before** `state.workspace.auto_integrate(...)` (returning `409 stale_target` on failure); after promotion succeeds, set `state.drift_urgent` and notify `state.scan_notify`.
- `http/origin.rs`: update `ACCESS_CONTROL_ALLOW_METHODS` to `"GET, POST, PUT, OPTIONS"`.
- `api/read_models.rs`: delegate `redact_text` to `central_application::redaction::redact_text`; add all additive fields specified in spec §5.5 (never exposing raw `dirty_digests` or internal `pending_stale_restarts`/`recent_external_changes` maps; keep `ApplyProbeSummary::Unavailable.reason` to stable codes only).
- `contracts/openapi-v1.yaml` and `openapi-v1.json`: mirror the 6 endpoints and additive schema fields.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-server --test drift_api --test api_auth --test api_contract`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/central-server/src/http/drift.rs crates/central-server/src/http/mod.rs crates/central-server/src/http/commands.rs crates/central-server/src/http/results.rs crates/central-server/src/http/integration.rs crates/central-server/src/api/read_models.rs crates/central-server/tests/drift_api.rs contracts/openapi-v1.yaml contracts/openapi-v1.json
git commit -m "feat(server): add drift v1 endpoints, read models, auth guards and OpenAPI contract"
```

---

### Task 7: CLI Parity (`central-cli`)

**Files:**
- Modify: `crates/central-cli/src/main.rs`
- Modify: `crates/central-cli/src/commands.rs`
- Modify: `crates/central-cli/tests/api_parity.rs`

**Interfaces:**
- Consumes: Task 6 HTTP endpoints.
- Produces:
  - `central drift check --run <id>`
  - `central drift policy --run <id> [--auto-cancel true|false] [--max-auto-restarts <n>]`
  - `central attempt restart --run <id> --attempt <aid> [--fresh]`
  - `central stale reverify --run <id> --attempt <aid>`
  - `central stale repair --run <id> --attempt <aid>`
  - `central stale discard --run <id> --attempt <aid>`

- [ ] **Step 1: Add failing parity tests in `crates/central-cli/tests/api_parity.rs`**

Assert exact HTTP method/path/body mapping for all 6 subcommands against a mock daemon server (verifying `--fresh` sends `{"mode":"fresh"}` and default sends `{"mode":"handover"}`, and optional flags on `drift policy` are omitted when unset).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-cli --test api_parity`
Expected: FAIL (unknown subcommands `drift`, `attempt`, `stale`).

- [ ] **Step 3: Implement `DriftCommands`, `AttemptCommands`, `StaleCommands` in `main.rs` and `commands.rs`**

Follow the existing `DaemonClient` JSON pattern (stable JSON stdout, nonzero exit on daemon error code).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p central-cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/central-cli/src/main.rs crates/central-cli/src/commands.rs crates/central-cli/tests/api_parity.rs
git commit -m "feat(cli): add drift, attempt restart and stale candidate subcommands"
```

---

### Task 8: Web Workspace `/app` UX & Full Repo Gates

**Files:**
- Modify: `crates/central-server/web/index.html`
- Modify: `crates/central-server/web/workspace.css`
- Modify: `crates/central-server/web/workspace.js`
- Create: `crates/central-server/tests/web_drift_ui.rs`

**Interfaces:**
- Consumes: Task 6 `RunSnapshotV1` fields & 6 HTTP endpoints.
- Produces:
  - Worker panel header button **`Drift`** next to `#worker-count` opening Drift settings/toggle modal.
  - Dual badges on worker cards (`Valid`: clean/no noise; `Uncertain`: yellow **`Cần kiểm lại`**; `Stale`: red **`Lỗi thời`** + short path); auto-restart banner `"(X/Y)"` when `tasks.auto_restarts_used > 0`.
  - Exact 5-tier `#need` (`actionFor`) priority: (1) pending `inbox`, (2) `pending_plan`, (3) `Paused`/`AwaitingResume` or `tasks.drift_blocked == true`, (4) live `Stale` attempt not muted in browser session memory for `(attempt_id, detected_at_world)`, (5) `StaleCandidate(ExternalDrift)` with `reuse == "NeedsAssessment"`.
  - 3-branch Drift Modal:
    - Live `Stale` attempt: **`Dừng & chạy lại trên nền mới`** (`POST .../restart`) | **`Để chạy tiếp (sẽ chặn merge)`** (session mute for `(attempt_id, detected_at_world)`, keeps red badge).
    - `StaleCandidate`: `clean` + `has_runnable_checks == true` → **`Áp lên nền mới & chạy checks (không gọi lại LLM)`**; `clean` + `has_runnable_checks == false` → **`Áp lên nền mới & chuyển chờ duyệt (không gọi lại LLM)`**; secondary **`Chạy lại từ đầu`** (`mode: "fresh"`); `conflict`/`unavailable` → **`Sửa xung đột với handover mới`** (`.../repair`) | **`Bỏ kết quả này & chạy lại từ đầu`** (`.../discard`).
    - `drift_blocked == true` task: **`Chạy lại trên nền mới (đặt lại bộ đếm)`** (`POST .../attempts/{attempt}/restart`) | **`Tắt tự dừng cho run này`** (`PUT .../drift-policy` with `auto_cancel_on_stale: false`).
  - Opt-in toggle *"Tự dừng & chạy lại khi phát hiện xung đột trực tiếp"* + numeric input `max_auto_restarts_per_task` in **both** the Worker header Drift settings and the bottom of the Drift Modal.

- [ ] **Step 1: Write failing UI logic test `crates/central-server/tests/web_drift_ui.rs`**

Run a compact `node --input-type=module` assertion against exported pure helpers from `workspace.js` (or extract drift helper functions cleanly guarded by `if (typeof module !== 'undefined')` / browser safe) testing: 5-tier `actionFor` priority (with `pending_plan` ordered ahead of `Paused`/`AwaitingResume`), mute key `(attempt_id, detected_at_world)`, unmuted on new `detected_at_world`, exact copy for both `VerifyAgain` branches, all 3 modal branches, and safe text-only rendering for malicious path `<img src=x onerror=alert(1)>`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p central-server --test web_drift_ui`
Expected: FAIL (missing helpers / modal labels).

- [ ] **Step 3: Update `index.html`, `workspace.css`, and `workspace.js`**

- `index.html`: add `<button type="button" class="btn" id="drift-settings">Drift</button>` beside `#worker-count` in the Worker panel header.
- `workspace.css`: add compact badge styles (`.badge-uncertain` amber, `.badge-stale` red, `.drift-banner`).
- `workspace.js`: keep `mutedDriftKeys = new Set()` strictly in session memory; extend `api(path, body, method = body ? 'POST' : 'GET')` to support `PUT` for `PUT /v1/runs/{id}/drift-policy`; reorder `pending_plan` ahead of `Paused`/`AwaitingResume` inside `actionFor`; implement `driftActionFor`, `renderWorkerValidityBadge`, `showDriftModal`, `showDriftPolicySection` using **exclusively `node()`/`textContent`** (strictly forbid `innerHTML` for `drifted_paths`, `conflicting_paths`, `drift_source`, `drift_reason`), and wire all 6 endpoints through `perform()`.

- [ ] **Step 4: Run UI test + full repository gates**

Run:
```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
Expected: All three commands exit `0` with zero warnings and zero failing tests.

- [ ] **Step 5: Commit**

```bash
git add crates/central-server/web/index.html crates/central-server/web/workspace.css crates/central-server/web/workspace.js crates/central-server/tests/web_drift_ui.rs
git commit -m "feat(web): add execution validity badges, drift modal and policy controls"
```

---

## Inline Self-Review

1. **Spec coverage (§1–§7 of `61b707b`):**
   - Domain model, `dirty_digests`, `oldest_retained_world_revision`, `drift_blocked_tasks`, `classify_drift`, `UnknownFootprint` self-clear → Task 1.
   - All commands (`StartDispatch`, `RecordExternalChange`, `UpdateAttemptFootprint`, `SetDriftPolicy`, `SettleAttemptCancellation`, `RestartStaleAttempt`, `RecordDriftReverification`, `RecordWorkerResult`, `RecordIntegration`), events, fencing, `ReuseUnchangedEvidence` block → Task 2.
   - `WorldObserver` port, `Runtime::dispatch_once` settlement via `execute()`, `submit_verdict` reading `DriftReverified`, pre-promotion gate, 2-branch `VerifyAgain` → Task 3.
   - `GitWorldObserver` (argv-only, empty hooks dir, unborn HEAD, `dirty_digests`, `git merge-tree --write-tree` + Git < 2.38 fallback) → Task 4.
   - `scan.rs` urgent wake before 5s gate, per-tick dedup, 2s dirty debounce, `.git/index.lock` tolerance → Task 5.
   - 6 HTTP endpoints, `403` system-command guards, `commands.rs` / `results.rs` / MCP shared fencing, `integration.rs` pre-promotion gate, `RunSnapshotV1` additive projections, OpenAPI → Task 6.
   - 6 CLI subcommands + parity tests → Task 7.
   - `/app` dual badges, 5-tier `#need`, session mute, 3-branch modal, dual toggle anchors, full repo gates → Task 8.
2. **Placeholder scan:** Zero `TBD`, `TODO`, `FIXME`, or vague "add validation" steps.
3. **Type consistency:** `WorldRevision`, `WorldSnapshot`, `ChangeSource`, `ExternalChange`, `ExecutionValidity`, `DriftReason`, `StaleReason`, `ApplyProbeSummary`, `SettleAttemptCancellation`, `RestartStaleAttempt`, `RecordDriftReverification`, `drift_blocked_tasks`, `auto_restarts_used`, and all 6 endpoint paths match identically across Tasks 1–8.
