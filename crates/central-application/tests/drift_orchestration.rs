//! Task 3: Application `WorldObserver` port, drift orchestration & runtime settlement.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, CommitBatch, DispatchError, ExecutionRef,
    ExternalAnswer, OpenSession, OutboxIntent, OutboxStatus, Receipt, ReconcileEvidence, SendTurn,
    SessionRef, TurnRef,
};
use central_application::handover::{VerificationV1, WorkerResultV1};
use central_application::ports::checks::{CheckEvidence, CheckRequest, CheckRunner};
use central_application::ports::workspace::{
    AutoIntegrationReport, AutoIntegrationRequest, CandidateRef, InputSnapshot,
    IntegrationCandidate, IntegrationRequest, PromoteRequest, PromotionReceipt, SnapshotRequest,
    VerificationSummary, WorkspaceManager, WorkspaceRef, WorkspaceRequest,
};
use central_application::ports::{
    AgentGateway, ApplyProbe, Clock, IdSource, ObservedWorld, Store, WorldObserver,
};
use central_application::quality_loop::VerifierContext;
use central_application::redaction::{is_sensitive_path, redact_text};
use central_application::validity::{
    build_drift_handover, commit_worker_result_fenced, pre_promotion_validity_gate,
    reverify_stale_candidate, MAX_DRIFT_HANDOVER_BYTES,
};
use central_application::verification::criteria_hash;
use central_application::Runtime;
use central_domain::{
    Actor, ActorId, ActorKind, AnswerScope, AttemptId, AttemptStatus, ChangeSource, Command,
    CommandEnvelope, CommandId, ContentHash, DriftPolicy, Event, ExternalChange, InboxKey,
    InboxKind, InboxRequest, IntentId, Observation, PlanDocumentV1, PlanTaskV1, ResolvedProfile,
    Revision, RunId, RunState, StaleReason, TaskId, TaskKind, TaskStatus, Timestamp,
    VerificationOutcome, VerifySpec, WorldRevision, WorldSnapshot,
};

// ---------- deterministic fakes ----------

struct FakeClock(AtomicI64);

impl FakeClock {
    fn new(start: i64) -> Self {
        Self(AtomicI64::new(start))
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.0.fetch_add(10, Ordering::SeqCst))
    }
}

struct FakeIds {
    next: AtomicU64,
}

impl FakeIds {
    fn new() -> Self {
        Self {
            next: AtomicU64::new(100),
        }
    }
}

impl IdSource for FakeIds {
    fn next_run_id(&self) -> RunId {
        RunId::from_u128(1_000 + self.next.fetch_add(1, Ordering::SeqCst) as u128)
    }
    fn next_intent_id(&self) -> IntentId {
        IntentId::from_u128(2_000 + self.next.fetch_add(1, Ordering::SeqCst) as u128)
    }
    fn next_command_id(&self) -> CommandId {
        CommandId::from_u128(3_000 + self.next.fetch_add(1, Ordering::SeqCst) as u128)
    }
    fn next_attempt_id(&self) -> AttemptId {
        AttemptId::from_u128(4_000 + self.next.fetch_add(1, Ordering::SeqCst) as u128)
    }
}

#[derive(Default)]
struct StoreInner {
    states: HashMap<RunId, RunState>,
    receipts: HashMap<(ActorId, CommandId), Receipt>,
    intents: HashMap<RunId, Vec<OutboxIntent>>,
    events: HashMap<RunId, Vec<Event>>,
    replace_calls: usize,
}

#[derive(Default)]
struct MemoryStore {
    inner: Mutex<StoreInner>,
}

impl MemoryStore {
    fn events_of(&self, run_id: RunId) -> Vec<Event> {
        self.inner
            .lock()
            .expect("lock")
            .events
            .get(&run_id)
            .cloned()
            .unwrap_or_default()
    }

    fn replace_calls(&self) -> usize {
        self.inner.lock().expect("lock").replace_calls
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn load(&self, id: RunId) -> Result<Option<RunState>, AppError> {
        Ok(self.inner.lock().expect("lock").states.get(&id).cloned())
    }

    async fn receipt(&self, actor: ActorId, id: CommandId) -> Result<Option<Receipt>, AppError> {
        Ok(self
            .inner
            .lock()
            .expect("lock")
            .receipts
            .get(&(actor, id))
            .cloned())
    }

    async fn commit(&self, batch: CommitBatch) -> Result<Receipt, AppError> {
        let mut inner = self.inner.lock().expect("lock");
        if let Some(existing) = inner.receipts.get(&(batch.actor, batch.command_id)) {
            if existing.payload_hash != batch.payload_hash {
                return Err(AppError::Conflict("different payload".to_string()));
            }
            return Ok(existing.clone());
        }
        let current = inner
            .states
            .get(&batch.next_state.id)
            .map(|s| s.revision)
            .unwrap_or(Revision(0));
        if current != batch.expected_revision {
            return Err(AppError::Conflict(format!(
                "expected revision {} does not match current revision {}",
                batch.expected_revision.0, current.0
            )));
        }
        let run = batch.next_state.id;
        inner.states.insert(run, batch.next_state);
        inner.intents.entry(run).or_default().extend(batch.intents);
        inner.events.entry(run).or_default().extend(batch.events);
        inner
            .receipts
            .insert((batch.actor, batch.command_id), batch.receipt.clone());
        Ok(batch.receipt)
    }

    async fn pending(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
        Ok(self
            .inner
            .lock()
            .expect("lock")
            .intents
            .get(&id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| i.status == OutboxStatus::Pending)
            .collect())
    }

    async fn list_run_ids(&self) -> Result<Vec<RunId>, AppError> {
        let mut ids: Vec<RunId> = self
            .inner
            .lock()
            .expect("lock")
            .states
            .keys()
            .copied()
            .collect();
        ids.sort();
        Ok(ids)
    }

    async fn outbox(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
        Ok(self
            .inner
            .lock()
            .expect("lock")
            .intents
            .get(&id)
            .cloned()
            .unwrap_or_default())
    }

    async fn transition_outbox(
        &self,
        id: IntentId,
        expected: OutboxStatus,
        next: OutboxStatus,
    ) -> Result<bool, AppError> {
        let mut inner = self.inner.lock().expect("lock");
        for list in inner.intents.values_mut() {
            for intent in list.iter_mut() {
                if intent.id == id {
                    if intent.status != expected {
                        return Ok(false);
                    }
                    intent.status = next;
                    return Ok(true);
                }
            }
        }
        Err(AppError::NotFound(format!("intent {id} not found")))
    }

    async fn replace_state(
        &self,
        state: &RunState,
        expected_revision: Revision,
    ) -> Result<(), AppError> {
        let mut inner = self.inner.lock().expect("lock");
        let current = inner
            .states
            .get(&state.id)
            .map(|s| s.revision)
            .unwrap_or(Revision(0));
        if current != expected_revision || state.revision != expected_revision {
            return Err(AppError::Conflict(format!(
                "expected revision {} does not match current revision {}",
                expected_revision.0, current.0
            )));
        }
        inner.replace_calls += 1;
        inner.states.insert(state.id, state.clone());
        Ok(())
    }

    async fn events(&self, id: RunId) -> Result<Vec<Event>, AppError> {
        Ok(self
            .inner
            .lock()
            .expect("lock")
            .events
            .get(&id)
            .cloned()
            .unwrap_or_default())
    }

    async fn get_profile(
        &self,
        _profile_id: &str,
    ) -> Result<Option<central_application::ports::store::UserProfileRecord>, AppError> {
        Ok(None)
    }
}

struct FakeAgent {
    answer_error: AtomicBool,
    cancel_ok: AtomicBool,
}

impl FakeAgent {
    fn new() -> Self {
        Self {
            answer_error: AtomicBool::new(false),
            cancel_ok: AtomicBool::new(true),
        }
    }
}

#[async_trait]
impl AgentGateway for FakeAgent {
    async fn capabilities(&self, _profile: &ResolvedProfile) -> Result<Capabilities, AppError> {
        Ok(Capabilities {
            provider: "fake".to_string(),
            supports_resume: true,
            features: vec!["model:fake".to_string()],
        })
    }
    async fn open(&self, _request: OpenSession) -> Result<SessionRef, AppError> {
        Ok(SessionRef {
            provider: "fake".to_string(),
            instance_epoch: "ep-1".to_string(),
            thread_id: "th-1".to_string(),
        })
    }
    async fn send(&self, request: SendTurn) -> Result<TurnRef, DispatchError> {
        Ok(TurnRef {
            session: request.session,
            turn_id: "t-1".to_string(),
        })
    }
    async fn observe(&self, _session: &SessionRef) -> Result<Vec<Observation>, AppError> {
        Ok(Vec::new())
    }
    async fn drain_requests(
        &self,
        _session: &SessionRef,
    ) -> Result<Vec<central_application::contracts::ExternalRequest>, AppError> {
        Ok(Vec::new())
    }
    async fn answer(&self, _answer: ExternalAnswer) -> Result<(), DispatchError> {
        if self.answer_error.load(Ordering::SeqCst) {
            return Err(DispatchError::Rejected("rejected".to_string()));
        }
        Ok(())
    }
    async fn cancel(&self, _target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        Ok(CancelObservation {
            cancelled: self.cancel_ok.load(Ordering::SeqCst),
            detail: "fake cancel".to_string(),
        })
    }
    async fn reconcile(&self, target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        Ok(ReconcileEvidence {
            attempt_id: target.attempt_id,
            status: AttemptStatus::UnknownOutcome,
            detail: "unknown".to_string(),
        })
    }
}

struct FakeWorldObserver {
    observed: Mutex<ObservedWorld>,
    diff: Mutex<BTreeSet<String>>,
    worktree_paths: Mutex<Vec<String>>,
    probe: Mutex<ApplyProbe>,
    probe_calls: AtomicUsize,
    materialized_commit: Mutex<String>,
    temp_created: Mutex<Vec<PathBuf>>,
    temp_removed: Mutex<Vec<PathBuf>>,
}

impl FakeWorldObserver {
    fn new(snapshot: WorldSnapshot) -> Self {
        let dirty_digests = snapshot.dirty_digests.clone();
        Self {
            observed: Mutex::new(ObservedWorld {
                snapshot,
                dirty_digests,
            }),
            diff: Mutex::new(BTreeSet::new()),
            worktree_paths: Mutex::new(Vec::new()),
            probe: Mutex::new(ApplyProbe::Clean {
                merged_tree: "merged-tree-0001".to_string(),
            }),
            probe_calls: AtomicUsize::new(0),
            materialized_commit: Mutex::new("materialized-commit-0001".to_string()),
            temp_created: Mutex::new(Vec::new()),
            temp_removed: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl WorldObserver for FakeWorldObserver {
    async fn observe_snapshot(
        &self,
        _repo_root: &Path,
        _now: Timestamp,
    ) -> Result<ObservedWorld, AppError> {
        Ok(self.observed.lock().expect("lock").clone())
    }

    async fn diff_paths(
        &self,
        _repo_root: &Path,
        _from_head: &str,
        _to_head: &str,
        _from_dirty: &BTreeMap<String, String>,
        _to_dirty: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, AppError> {
        Ok(self.diff.lock().expect("lock").clone())
    }

    async fn observed_worktree_paths(
        &self,
        _worktree: &Path,
        _base_commit: &str,
    ) -> Result<Vec<String>, AppError> {
        Ok(self.worktree_paths.lock().expect("lock").clone())
    }

    async fn probe_clean_apply(
        &self,
        _repo_root: &Path,
        _base_commit: &str,
        _target_head: &str,
        _candidate_commit: &str,
    ) -> Result<ApplyProbe, AppError> {
        self.probe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.probe.lock().expect("lock").clone())
    }

    async fn materialize_clean_candidate(
        &self,
        _repo_root: &Path,
        _merged_tree: &str,
        _target_head: &str,
    ) -> Result<String, AppError> {
        Ok(self.materialized_commit.lock().expect("lock").clone())
    }

    async fn create_temp_detached_worktree(
        &self,
        _repo_root: &Path,
        commit: &str,
    ) -> Result<PathBuf, AppError> {
        let path = PathBuf::from(format!("/tmp/fake-reverify-{commit}"));
        self.temp_created.lock().expect("lock").push(path.clone());
        Ok(path)
    }

    async fn remove_temp_worktree(
        &self,
        _repo_root: &Path,
        worktree: &Path,
    ) -> Result<(), AppError> {
        self.temp_removed
            .lock()
            .expect("lock")
            .push(worktree.to_path_buf());
        Ok(())
    }
}

struct FakeWorkspace {
    live_refs: Mutex<HashMap<AttemptId, WorkspaceRef>>,
    sealed_refs: Mutex<HashMap<AttemptId, CandidateRef>>,
    existing_commits: Mutex<HashMap<String, CandidateRef>>,
    integrated_candidates: Mutex<Vec<CandidateRef>>,
    fail_existing_commit: AtomicBool,
    latest_synced: Mutex<String>,
    auto_calls: AtomicUsize,
}

impl FakeWorkspace {
    fn new() -> Self {
        Self {
            live_refs: Mutex::new(HashMap::new()),
            sealed_refs: Mutex::new(HashMap::new()),
            existing_commits: Mutex::new(HashMap::new()),
            integrated_candidates: Mutex::new(Vec::new()),
            fail_existing_commit: AtomicBool::new(false),
            latest_synced: Mutex::new("base0".to_string()),
            auto_calls: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl WorkspaceManager for FakeWorkspace {
    async fn snapshot(&self, request: SnapshotRequest) -> Result<InputSnapshot, AppError> {
        Ok(InputSnapshot {
            repo_root: request.repo_root,
            commit: request.commit,
            tree: "t0".to_string(),
            selected: Vec::new(),
            snapshot_hash: ContentHash::from_hex("snap0"),
        })
    }
    async fn create(&self, request: WorkspaceRequest) -> Result<WorkspaceRef, AppError> {
        let ws = WorkspaceRef {
            attempt_id: request.attempt_id,
            worktree: format!("/tmp/ws-{}", request.attempt_id),
            base_commit: request.input.commit,
        };
        Ok(ws)
    }
    async fn seal(&self, _workspace: &WorkspaceRef) -> Result<CandidateRef, AppError> {
        Err(AppError::Capability("unused".to_string()))
    }
    async fn verify_seal(&self, _candidate: &CandidateRef) -> Result<(), AppError> {
        Ok(())
    }
    async fn prepare_integration(
        &self,
        _request: IntegrationRequest,
    ) -> Result<IntegrationCandidate, AppError> {
        Err(AppError::Capability("unused".to_string()))
    }
    async fn promote(&self, _request: PromoteRequest) -> Result<PromotionReceipt, AppError> {
        Err(AppError::Capability("unused".to_string()))
    }
    async fn recover_promotion(
        &self,
        _run: RunId,
        _ref_name: &str,
    ) -> Result<PromotionReceipt, AppError> {
        Err(AppError::Capability("unused".to_string()))
    }
    async fn latest_synced_commit(
        &self,
        _run: RunId,
        _repo: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(Some(self.latest_synced.lock().expect("lock").clone()))
    }
    async fn remove_workspace(&self, _workspace: &WorkspaceRef) -> Result<(), AppError> {
        Ok(())
    }
    async fn seal_live(&self, attempt: AttemptId) -> Result<CandidateRef, AppError> {
        self.sealed_refs
            .lock()
            .expect("lock")
            .get(&attempt)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no live worktree for {attempt}")))
    }
    async fn seal_existing_commit(
        &self,
        attempt: AttemptId,
        _repo_root: &str,
        commit: &str,
    ) -> Result<CandidateRef, AppError> {
        if self.fail_existing_commit.load(Ordering::SeqCst) {
            return Err(AppError::NotFound(format!("missing commit {commit}")));
        }
        let found = self
            .existing_commits
            .lock()
            .expect("lock")
            .get(commit)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("unknown commit {commit}")))?;
        if found.attempt_id != attempt {
            return Err(AppError::Conflict("attempt mismatch".to_string()));
        }
        Ok(found)
    }
    async fn live_workspace_ref(
        &self,
        attempt: AttemptId,
    ) -> Result<Option<WorkspaceRef>, AppError> {
        Ok(self.live_refs.lock().expect("lock").get(&attempt).cloned())
    }
    async fn auto_integrate(
        &self,
        request: AutoIntegrationRequest,
    ) -> Result<AutoIntegrationReport, AppError> {
        self.auto_calls.fetch_add(1, Ordering::SeqCst);
        self.integrated_candidates
            .lock()
            .expect("lock")
            .extend(request.candidates);
        Ok(AutoIntegrationReport {
            candidate: "merged".to_string(),
            worktree: "/tmp/int".to_string(),
            evidence: Vec::new(),
            summary: VerificationSummary {
                passed: true,
                baseline_ok: true,
                affected_ok: true,
                acceptance_ok: true,
                evidence: Vec::new(),
            },
            receipt: PromotionReceipt {
                ref_name: request.ref_name,
                previous_head: "base0".to_string(),
                new_head: "new0".to_string(),
                candidate: "merged".to_string(),
                intent_id: "i1".to_string(),
            },
        })
    }
}

struct FakeCheckRunner {
    exit_code: AtomicI64,
    calls: Mutex<Vec<CheckRequest>>,
}

impl FakeCheckRunner {
    fn new(exit_code: i32) -> Self {
        Self {
            exit_code: AtomicI64::new(exit_code as i64),
            calls: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl CheckRunner for FakeCheckRunner {
    async fn run(&self, request: CheckRequest) -> Result<CheckEvidence, AppError> {
        self.calls.lock().expect("lock").push(request.clone());
        Ok(CheckEvidence {
            program: request.program,
            args: request.args,
            exit_code: self.exit_code.load(Ordering::SeqCst) as i32,
            timed_out: false,
            stdout_hash: ContentHash::from_hex("out"),
            stderr_hash: ContentHash::from_hex("err"),
            stdout_tail: "ok".to_string(),
            stderr_tail: String::new(),
        })
    }
}

fn user() -> Actor {
    Actor::user(ActorId::from_u128(1))
}

fn sys() -> Actor {
    Actor::system(ActorId::from_u128(99))
}

fn verifier() -> Actor {
    Actor {
        id: ActorId::from_u128(2),
        kind: ActorKind::Verifier,
    }
}

fn base_snapshot(rev: u64, head: &str, fp: &str) -> WorldSnapshot {
    WorldSnapshot {
        revision: WorldRevision(rev),
        source_kind: "git".to_string(),
        head_ref: head.to_string(),
        dirty_fingerprint: fp.to_string(),
        dirty_digests: BTreeMap::new(),
        observed_at: Timestamp(1000),
    }
}

fn worker_task(id: TaskId, integration: Option<central_domain::IntegrationSpec>) -> PlanTaskV1 {
    PlanTaskV1 {
        id,
        kind: TaskKind::Implementation,
        objective: "implement feature".to_string(),
        inputs: Vec::new(),
        scope: vec!["src/a.rs".to_string()],
        out_of_scope: Vec::new(),
        depends_on: Vec::new(),
        data_depends_on: Vec::new(),
        outputs: vec!["out".to_string()],
        verify: Some(VerifySpec {
            method: "test".to_string(),
            criteria: vec!["passes".to_string()],
        }),
        evidence: Vec::new(),
        profile_id: None,
        permissions: Vec::new(),
        max_repair_rounds: 2,
        requires_approval: Vec::new(),
        handover: String::new(),
        integration,
    }
}

fn scoped_task(id: TaskId, scope: &[&str]) -> PlanTaskV1 {
    let mut task = worker_task(id, None);
    task.scope = scope.iter().map(|s| s.to_string()).collect();
    task
}

fn integration_task(id: TaskId, dep: TaskId) -> PlanTaskV1 {
    PlanTaskV1 {
        id,
        kind: TaskKind::Integration,
        objective: "integrate".to_string(),
        inputs: Vec::new(),
        scope: Vec::new(),
        out_of_scope: Vec::new(),
        depends_on: vec![dep],
        data_depends_on: Vec::new(),
        outputs: Vec::new(),
        verify: None,
        evidence: Vec::new(),
        profile_id: None,
        permissions: Vec::new(),
        max_repair_rounds: 0,
        requires_approval: Vec::new(),
        handover: String::new(),
        integration: Some(central_domain::IntegrationSpec {
            good_ref: "refs/heads/good".to_string(),
            base_ref: Some("aaa".to_string()),
            baseline: vec![central_domain::IntegrationCheck {
                program: "cargo".to_string(),
                args: vec!["test".to_string()],
            }],
            affected: Vec::new(),
            acceptance: Vec::new(),
        }),
    }
}

async fn seed_run(
    store: Arc<MemoryStore>,
    agent: Arc<FakeAgent>,
    ids: Arc<FakeIds>,
    tasks: Vec<PlanTaskV1>,
) -> (Runtime, RunId) {
    let clock = Arc::new(FakeClock::new(1000));
    let run_id = ids.next_run_id();
    let runtime =
        Runtime::new(store, clock, ids.clone(), agent, run_id).with_system_actor(sys().id);
    let plan = PlanDocumentV1 {
        version: 1,
        goal: "drift test".to_string(),
        tasks,
    };
    let hash = central_domain::plan_hash(&plan);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::CreateRun {
                    goal: "drift test".to_string(),
                    repository: "/fake/repo".to_string(),
                },
            },
        )
        .await
        .expect("create");
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::ProposePlan { plan },
            },
        )
        .await
        .expect("propose");
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::ApprovePlan { plan_hash: hash },
            },
        )
        .await
        .expect("approve");
    (runtime, run_id)
}

async fn start_attempt(
    runtime: &Runtime,
    ids: &FakeIds,
    task: TaskId,
    attempt: AttemptId,
    base_world: Option<WorldSnapshot>,
    declared_scope: Vec<String>,
) {
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt,
                    task,
                    input: "do work".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .expect("queue");
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::StartDispatch {
                    attempt,
                    base_world,
                    declared_scope,
                },
            },
        )
        .await
        .expect("start dispatch");
}

// ---------- Test 1: dispatch_once settles CancelAttempt via SettleAttemptCancellation ----------

#[tokio::test]
async fn dispatch_once_settles_cancel_via_command_not_replace_state() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(11);
    let attempt = AttemptId::from_u128(21);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![worker_task(task_id, None)],
    )
    .await;
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::SetDriftPolicy {
                    policy: DriftPolicy {
                        auto_cancel_on_stale: true,
                        max_auto_restarts_per_task: 2,
                        ..DriftPolicy::default()
                    },
                },
            },
        )
        .await
        .expect("policy");
    let w0 = base_snapshot(0, "h0", "f0");
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: w0.clone(),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .expect("initial world");
    let st = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;

    // Overlap drift triggers auto_cancel_on_stale -> Effect::CancelAttempt
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(1, "h1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(1),
                        source: ChangeSource::WorkingTreeDirty,
                        from_fingerprint: "h0:f0".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1100),
                    },
                },
            },
        )
        .await
        .expect("drift");

    runtime.dispatch_once(run_id).await.expect("dispatch_once");
    assert_eq!(
        store.replace_calls(),
        0,
        "cancel settlement must not use replace_state"
    );
    assert!(
        store
            .events_of(run_id)
            .iter()
            .any(|e| matches!(e, Event::TaskReopenedForDrift { cancelled_attempt, .. } if *cancelled_attempt == attempt)),
        "expected TaskReopenedForDrift event"
    );

    // Also test manual RestartStaleAttempt settlement emitting StaleAttemptRestarted.
    let attempt2 = AttemptId::from_u128(22);
    let attempt3 = AttemptId::from_u128(23);
    let st2 = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt2,
        st2.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::SetDriftPolicy {
                    policy: DriftPolicy {
                        auto_cancel_on_stale: false,
                        ..DriftPolicy::default()
                    },
                },
            },
        )
        .await
        .expect("disable auto cancel");
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(2, "h2", "f2"),
                    change: ExternalChange {
                        world_revision: WorldRevision(2),
                        source: ChangeSource::WorkingTreeDirty,
                        from_fingerprint: "h1:f1".to_string(),
                        to_fingerprint: "h2:f2".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1200),
                    },
                },
            },
        )
        .await
        .expect("drift2");
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RestartStaleAttempt {
                    attempt: attempt2,
                    new_attempt: attempt3,
                    handover_input: "clean handover".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .expect("restart");
    runtime
        .dispatch_once(run_id)
        .await
        .expect("dispatch_once 2");
    assert_eq!(store.replace_calls(), 0);
    assert!(
        store
            .events_of(run_id)
            .iter()
            .any(|e| matches!(e, Event::StaleAttemptRestarted { old_attempt, new_attempt, .. } if *old_attempt == attempt2 && *new_attempt == attempt3)),
        "expected StaleAttemptRestarted event"
    );
}

// ---------- Test 2: pre_promotion_validity_gate rejects stale candidate before auto_integrate ----------

#[tokio::test]
async fn pre_promotion_validity_gate_rejects_stale_before_auto_integrate() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(12);
    let int_task = TaskId::from_u128(13);
    let attempt = AttemptId::from_u128(24);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            worker_task(task_id, None),
            integration_task(int_task, task_id),
        ],
    )
    .await;
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(1, "h1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(1),
                        source: ChangeSource::RepositoryHead,
                        from_fingerprint: "h0:f0".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1100),
                    },
                },
            },
        )
        .await
        .unwrap();

    let state = store.load(run_id).await.unwrap().unwrap();
    let ws = FakeWorkspace::new();
    let err = pre_promotion_validity_gate(&state, &[attempt]).expect_err("must reject stale");
    assert!(matches!(err, AppError::Conflict(_)));
    assert_eq!(err.code(), "stale_target");
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 0);
}

// ---------- Test 3 & Test 8: commit_worker_result_fenced self-clears disjoint and fences + probes overlap ----------

#[tokio::test]
async fn commit_worker_result_fenced_self_clears_disjoint_and_fences_with_probe_on_overlap() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(14);
    let task_stale = TaskId::from_u128(140);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![worker_task(task_id, None), worker_task(task_stale, None)],
    )
    .await;

    // Seed initial world revision 1
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();

    let st = store.load(run_id).await.unwrap().unwrap();
    let task_criteria = criteria_hash(&st.tasks[&task_id]);

    // Subcase A: UnknownFootprint self-clears when observed_worktree_paths is disjoint
    let attempt_ok = AttemptId::from_u128(31);
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt_ok,
        st.world_state.clone(),
        Vec::new(), // empty declared scope -> UnknownFootprint on unrelated drift
    )
    .await;
    let w_drift = base_snapshot(2, "h1", "f1");
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: w_drift.clone(),
                    change: ExternalChange {
                        world_revision: WorldRevision(2),
                        source: ChangeSource::WorkingTreeDirty,
                        from_fingerprint: "h0:f0".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/other.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1100),
                    },
                },
            },
        )
        .await
        .unwrap();

    let obs = FakeWorldObserver::new(w_drift);
    *obs.worktree_paths.lock().unwrap() = vec!["src/mine.rs".to_string()];
    let ws = FakeWorkspace::new();
    ws.live_refs.lock().unwrap().insert(
        attempt_ok,
        WorkspaceRef {
            attempt_id: attempt_ok,
            worktree: "/tmp/wt-ok".to_string(),
            base_commit: "h0".to_string(),
        },
    );
    ws.sealed_refs.lock().unwrap().insert(
        attempt_ok,
        CandidateRef {
            attempt_id: attempt_ok,
            commit: "real-commit-ok".to_string(),
            tree: "tree-ok".to_string(),
            parent: "h0".to_string(),
        },
    );
    let report_ok = WorkerResultV1 {
        version: 1,
        attempt_id: attempt_ok,
        input_hash: ContentHash::from_hex("in-ok"),
        candidate_path: "out/a.txt".to_string(),
        candidate_hash: ContentHash::from_hex("cand-ok"),
        evidence_paths: Vec::new(),
        summary: "done".to_string(),
    };
    commit_worker_result_fenced(
        &runtime,
        Some(&obs),
        Some(&ws),
        user(),
        attempt_ok,
        report_ok,
    )
    .await
    .expect("fenced commit ok");

    let after_ok = store.load(run_id).await.unwrap().unwrap();
    assert!(after_ok.attempt_validity[&attempt_ok].validity.is_valid());
    assert!(!after_ok.stale_candidates.contains_key(&attempt_ok));
    assert_eq!(obs.probe_calls.load(Ordering::SeqCst), 0);
    let _ = task_criteria;

    // Subcase B: Overlapping drift detected at fence time -> StaleCandidate(ExternalDrift) + RecordApplyProbe
    let attempt_stale = AttemptId::from_u128(32);
    start_attempt(
        &runtime,
        &ids,
        task_stale,
        attempt_stale,
        after_ok.world_state.clone(),
        vec!["src/shared.rs".to_string()],
    )
    .await;
    *obs.observed.lock().unwrap() = ObservedWorld {
        snapshot: base_snapshot(3, "h2", "f2"),
        dirty_digests: BTreeMap::new(),
    };
    *obs.diff.lock().unwrap() = ["src/shared.rs".to_string()].into_iter().collect();
    *obs.worktree_paths.lock().unwrap() = vec!["src/shared.rs".to_string()];
    ws.live_refs.lock().unwrap().insert(
        attempt_stale,
        WorkspaceRef {
            attempt_id: attempt_stale,
            worktree: "/tmp/wt-stale".to_string(),
            base_commit: "h1".to_string(),
        },
    );
    ws.sealed_refs.lock().unwrap().insert(
        attempt_stale,
        CandidateRef {
            attempt_id: attempt_stale,
            commit: "real-commit-stale".to_string(),
            tree: "tree-stale".to_string(),
            parent: "h1".to_string(),
        },
    );
    let report_stale = WorkerResultV1 {
        version: 1,
        attempt_id: attempt_stale,
        input_hash: ContentHash::from_hex("in-stale"),
        candidate_path: "out/b.txt".to_string(),
        candidate_hash: ContentHash::from_hex("cand-stale"),
        evidence_paths: Vec::new(),
        summary: "done stale".to_string(),
    };
    commit_worker_result_fenced(
        &runtime,
        Some(&obs),
        Some(&ws),
        user(),
        attempt_stale,
        report_stale,
    )
    .await
    .expect("fenced commit stale");

    let after_stale = store.load(run_id).await.unwrap().unwrap();
    let stale_cand = after_stale
        .stale_candidates
        .get(&attempt_stale)
        .expect("must quarantine stale candidate");
    assert!(matches!(
        stale_cand.reason,
        StaleReason::ExternalDrift { .. }
    ));
    assert_eq!(
        stale_cand.candidate_commit.as_deref(),
        Some("real-commit-stale")
    );
    assert_eq!(obs.probe_calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        stale_cand.last_probe,
        Some(central_domain::ApplyProbeSummary::Clean { .. })
    ));
    assert!(store
        .events_of(run_id)
        .iter()
        .any(|e| matches!(e, Event::ApplyProbeRecorded { attempt_id, .. } if *attempt_id == attempt_stale)));
}

// ---------- Test 4: reverify_stale_candidate both branches + cleanup on failure + missing entry ----------

#[tokio::test]
async fn reverify_stale_candidate_handles_checks_and_no_checks_branches() {
    // Branch 1: has_runnable_checks == true (via downstream IntegrationTask)
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(15);
    let int_id = TaskId::from_u128(16);
    let attempt = AttemptId::from_u128(41);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            worker_task(task_id, None),
            integration_task(int_id, task_id),
        ],
    )
    .await;
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    let obs = FakeWorldObserver::new(base_snapshot(1, "h1", "f1"));
    *obs.diff.lock().unwrap() = ["src/a.rs".to_string()].into_iter().collect();
    *obs.worktree_paths.lock().unwrap() = vec!["src/a.rs".to_string()];
    let ws = FakeWorkspace::new();
    ws.live_refs.lock().unwrap().insert(
        attempt,
        WorkspaceRef {
            attempt_id: attempt,
            worktree: "/tmp/wt-41".to_string(),
            base_commit: "h0".to_string(),
        },
    );
    ws.sealed_refs.lock().unwrap().insert(
        attempt,
        CandidateRef {
            attempt_id: attempt,
            commit: "cand-41".to_string(),
            tree: "tree-41".to_string(),
            parent: "h0".to_string(),
        },
    );
    commit_worker_result_fenced(
        &runtime,
        Some(&obs),
        Some(&ws),
        user(),
        attempt,
        WorkerResultV1 {
            version: 1,
            attempt_id: attempt,
            input_hash: ContentHash::from_hex("in-41"),
            candidate_path: "out/41.txt".to_string(),
            candidate_hash: ContentHash::from_hex("c-41"),
            evidence_paths: Vec::new(),
            summary: "work".to_string(),
        },
    )
    .await
    .unwrap();

    // Failing check cleans up temp worktree and returns reverified=false
    let failing_runner = FakeCheckRunner::new(1);
    let (_probe, ok, _receipt) =
        reverify_stale_candidate(&runtime, &obs, Some(&failing_runner), attempt)
            .await
            .expect("reverify fail check");
    assert!(!ok);
    assert_eq!(obs.temp_created.lock().unwrap().len(), 1);
    assert_eq!(obs.temp_removed.lock().unwrap().len(), 1);
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 0);

    // Passing check commits RecordDriftReverification and keeps AwaitingVerification
    let passing_runner = FakeCheckRunner::new(0);
    let (probe, ok, _receipt) =
        reverify_stale_candidate(&runtime, &obs, Some(&passing_runner), attempt)
            .await
            .expect("reverify pass");
    assert!(ok);
    assert!(matches!(
        probe,
        central_domain::ApplyProbeSummary::Clean { .. }
    ));
    assert_eq!(obs.temp_created.lock().unwrap().len(), 2);
    assert_eq!(obs.temp_removed.lock().unwrap().len(), 2);
    assert_eq!(passing_runner.calls.lock().unwrap().len(), 1);
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 0);
    let after1 = store.load(run_id).await.unwrap().unwrap();
    assert_eq!(
        after1.tasks[&task_id].status,
        TaskStatus::AwaitingVerification
    );
    assert!(after1.attempt_validity[&attempt].validity.is_valid());

    // Branch 2: has_runnable_checks == false -> re-seals on new base without check runner
    let store2 = Arc::new(MemoryStore::default());
    let agent2 = Arc::new(FakeAgent::new());
    let ids2 = Arc::new(FakeIds::new());
    let task2 = TaskId::from_u128(17);
    let attempt2 = AttemptId::from_u128(42);
    let (runtime2, run_id2) = seed_run(
        Arc::clone(&store2),
        Arc::clone(&agent2),
        Arc::clone(&ids2),
        vec![worker_task(task2, None)],
    )
    .await;
    runtime2
        .execute(
            sys(),
            CommandEnvelope {
                id: ids2.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st2 = store2.load(run_id2).await.unwrap().unwrap();
    start_attempt(
        &runtime2,
        &ids2,
        task2,
        attempt2,
        st2.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    let obs2 = FakeWorldObserver::new(base_snapshot(1, "h1", "f1"));
    *obs2.diff.lock().unwrap() = ["src/a.rs".to_string()].into_iter().collect();
    let ws2 = FakeWorkspace::new();
    ws2.live_refs.lock().unwrap().insert(
        attempt2,
        WorkspaceRef {
            attempt_id: attempt2,
            worktree: "/tmp/wt-42".to_string(),
            base_commit: "h0".to_string(),
        },
    );
    ws2.sealed_refs.lock().unwrap().insert(
        attempt2,
        CandidateRef {
            attempt_id: attempt2,
            commit: "cand-42".to_string(),
            tree: "tree-42".to_string(),
            parent: "h0".to_string(),
        },
    );
    commit_worker_result_fenced(
        &runtime2,
        Some(&obs2),
        Some(&ws2),
        user(),
        attempt2,
        WorkerResultV1 {
            version: 1,
            attempt_id: attempt2,
            input_hash: ContentHash::from_hex("in-42"),
            candidate_path: "out/42.txt".to_string(),
            candidate_hash: ContentHash::from_hex("c-42"),
            evidence_paths: Vec::new(),
            summary: "work2".to_string(),
        },
    )
    .await
    .unwrap();
    let (_probe2, ok2, _receipt2) = reverify_stale_candidate(&runtime2, &obs2, None, attempt2)
        .await
        .expect("reverify no checks");
    assert!(ok2);
    assert!(obs2.temp_created.lock().unwrap().is_empty());
    let after2 = store2.load(run_id2).await.unwrap().unwrap();
    assert_eq!(
        after2.tasks[&task2].status,
        TaskStatus::AwaitingVerification
    );
    assert!(after2.attempt_validity[&attempt2].validity.is_valid());

    // Post-completion drift without stale_candidates returns explicit Conflict guiding RestartStaleAttempt
    let store3 = Arc::new(MemoryStore::default());
    let agent3 = Arc::new(FakeAgent::new());
    let ids3 = Arc::new(FakeIds::new());
    let task3 = TaskId::from_u128(18);
    let attempt3 = AttemptId::from_u128(43);
    let (runtime3, run_id3) = seed_run(
        Arc::clone(&store3),
        Arc::clone(&agent3),
        Arc::clone(&ids3),
        vec![worker_task(task3, None)],
    )
    .await;
    start_attempt(
        &runtime3,
        &ids3,
        task3,
        attempt3,
        None,
        vec!["src/a.rs".to_string()],
    )
    .await;
    let st3 = store3.load(run_id3).await.unwrap().unwrap();
    let crit3 = criteria_hash(&st3.tasks[&task3]);
    runtime3
        .execute(
            user(),
            CommandEnvelope {
                id: ids3.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt3,
                    input_hash: ContentHash::from_hex("in-43"),
                    candidate_hash: ContentHash::from_hex("c-43"),
                    criteria_hash: crit3,
                    candidate_commit: None,
                },
            },
        )
        .await
        .unwrap();
    let err = reverify_stale_candidate(&runtime3, &obs2, None, attempt3)
        .await
        .expect_err("missing stale_candidates must error cleanly");
    assert!(matches!(err, AppError::Conflict(_)));
    assert!(err.to_string().contains("RestartStaleAttempt"));
}

// ---------- Test 5: submit_verdict and queue_leader_review accept DriftReverified seal ----------

#[tokio::test]
async fn submit_verdict_and_queue_leader_review_use_latest_drift_reverified_seal() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(19);
    let attempt = AttemptId::from_u128(51);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![worker_task(task_id, None)],
    )
    .await;
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st = store.load(run_id).await.unwrap().unwrap();
    let crit = criteria_hash(&st.tasks[&task_id]);
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    let obs = FakeWorldObserver::new(base_snapshot(1, "h1", "f1"));
    *obs.diff.lock().unwrap() = ["src/a.rs".to_string()].into_iter().collect();
    *obs.materialized_commit.lock().unwrap() = "re-sealed-cand-hash".to_string();
    let ws = FakeWorkspace::new();
    ws.live_refs.lock().unwrap().insert(
        attempt,
        WorkspaceRef {
            attempt_id: attempt,
            worktree: "/tmp/wt-51".to_string(),
            base_commit: "h0".to_string(),
        },
    );
    ws.sealed_refs.lock().unwrap().insert(
        attempt,
        CandidateRef {
            attempt_id: attempt,
            commit: "cand-51-old".to_string(),
            tree: "tree-51".to_string(),
            parent: "h0".to_string(),
        },
    );
    commit_worker_result_fenced(
        &runtime,
        Some(&obs),
        Some(&ws),
        user(),
        attempt,
        WorkerResultV1 {
            version: 1,
            attempt_id: attempt,
            input_hash: ContentHash::from_hex("in-51"),
            candidate_path: "out/51.txt".to_string(),
            candidate_hash: ContentHash::from_hex("orig-cand-hash"),
            evidence_paths: Vec::new(),
            summary: "done".to_string(),
        },
    )
    .await
    .unwrap();
    let (_, ok, _) = reverify_stale_candidate(&runtime, &obs, None, attempt)
        .await
        .unwrap();
    assert!(ok);

    // queue_leader_review picks up DriftReverified seal
    let (_receipt, review_attempt) = runtime
        .queue_leader_review(user(), task_id, "check reverified candidate")
        .await
        .expect("queue_leader_review");
    let st_after_q = store.load(run_id).await.unwrap().unwrap();
    let review_input = &st_after_q.attempt_inputs[&review_attempt];
    assert!(review_input.contains("re-sealed-cand-hash"));
    assert!(review_input.contains("in-51"));
    assert!(review_input.contains(crit.as_str()));
    assert!(!review_input.contains("orig-cand-hash"));

    // submit_verdict rejects old candidate hash, accepts DriftReverified candidate hash
    let ctx = VerifierContext {
        verifier_thread: "verifier-thread-1".to_string(),
        environment: "test".to_string(),
        check_refs: Vec::new(),
        failed_criteria: Vec::new(),
        verifier_wrote_tracked_source: false,
        tainted_evidence: Vec::new(),
        same_session_override: false,
    };
    let old_verdict = VerificationV1 {
        version: 1,
        subject_hash: ContentHash::from_hex("orig-cand-hash"),
        criteria_hash: crit.clone(),
        outcome: VerificationOutcome::Pass,
        evidence_ids: vec!["in-51".to_string()],
        findings: "looks good".to_string(),
    };
    let err = runtime
        .submit_verdict(verifier(), task_id, attempt, old_verdict, ctx.clone())
        .await
        .expect_err("old candidate hash must be rejected");
    assert!(matches!(err, AppError::Conflict(_)));

    let new_verdict = VerificationV1 {
        version: 1,
        subject_hash: ContentHash::from_hex("re-sealed-cand-hash"),
        criteria_hash: crit,
        outcome: VerificationOutcome::Pass,
        evidence_ids: vec!["in-51".to_string()],
        findings: "verified after re-seal".to_string(),
    };
    let (_r, status) = runtime
        .submit_verdict(verifier(), task_id, attempt, new_verdict, ctx)
        .await
        .expect("new candidate hash must pass");
    assert_eq!(status, TaskStatus::Succeeded);
}

// ---------- Test 6: build_drift_handover sensitive withholding, redaction & 32 KiB cap ----------

#[test]
fn build_drift_handover_withholds_sensitive_diffs_redacts_all_and_caps_size() {
    for sensitive in [
        ".env",
        ".env.local",
        "dir/.env.production",
        "certs/server.pem",
        "ssl/private.key",
        "ssh/id_rsa",
        "ssh/id_rsa.pub",
        "keys/client.p12",
        "keys/client.pfx",
        "config/credentials.json",
    ] {
        assert!(
            is_sensitive_path(sensitive),
            "expected sensitive: {sensitive}"
        );
    }
    assert!(!is_sensitive_path("src/main.rs"));

    // Verify multi-line Bearer bug fix + *_KEY/SECRET/TOKEN + PRIVATE KEY block
    let multi = "\
Authorization: Bearer first-secret-token
Authorization: Bearer second-secret-token
AWS_SECRET=my-aws-secret
OPENAI_API_KEY=sk-live-12345
GITHUB_TOKEN=ghp_abcde
-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEA12345
-----END RSA PRIVATE KEY-----
clean line";
    let scrubbed = redact_text(multi);
    assert!(!scrubbed.contains("first-secret-token"));
    assert!(!scrubbed.contains("second-secret-token"));
    assert!(!scrubbed.contains("my-aws-secret"));
    assert!(!scrubbed.contains("sk-live-12345"));
    assert!(!scrubbed.contains("ghp_abcde"));
    assert!(!scrubbed.contains("MIIEowIBAAKCAQEA12345"));
    assert!(scrubbed.contains("clean line"));

    let run_id = RunId::from_u128(1);
    let task_id = TaskId::from_u128(2);
    let attempt_id = AttemptId::from_u128(3);
    let state = RunState::new(run_id);
    let _ = (task_id, attempt_id);

    let big_body = "é".repeat(25_000);
    let diff = format!(
        "diff --git a/.env.local b/.env.local\n+SECRET_VAL=should-not-appear\n\
         diff --git a/certs/server.pem b/certs/server.pem\n+PEM_BODY_HIDDEN\n\
         diff --git a/src/app.rs b/src/app.rs\n+Authorization: Bearer tokA\n+Authorization: Bearer tokB\n+MY_API_KEY=key123\n+{big_body}\n"
    );
    let out = build_drift_handover(&state, attempt_id, Some(&diff));
    assert!(out.contains("[diff withheld: sensitive file]"));
    assert!(!out.contains("should-not-appear"));
    assert!(!out.contains("PEM_BODY_HIDDEN"));
    assert!(!out.contains("tokA"));
    assert!(!out.contains("tokB"));
    assert!(!out.contains("key123"));
    assert!(
        out.len() <= MAX_DRIFT_HANDOVER_BYTES,
        "handover exceeded cap: {}",
        out.len()
    );
}

// ---------- Test 7: RespondToRequest error + CancelAttempt in same dispatch_once batch ----------

#[tokio::test]
async fn respond_error_and_cancel_in_same_dispatch_once_succeed_without_stale_revision() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_id = TaskId::from_u128(20);
    let attempt = AttemptId::from_u128(61);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![worker_task(task_id, None)],
    )
    .await;
    start_attempt(
        &runtime,
        &ids,
        task_id,
        attempt,
        Some(base_snapshot(0, "h0", "f0")),
        vec!["src/a.rs".to_string()],
    )
    .await;
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::SetDriftPolicy {
                    policy: DriftPolicy {
                        auto_cancel_on_stale: true,
                        max_auto_restarts_per_task: 2,
                        ..DriftPolicy::default()
                    },
                },
            },
        )
        .await
        .unwrap();
    // Create an inbox request and answer it so RespondToRequest intent is pending.
    let key = InboxKey {
        provider: "fake".to_string(),
        epoch: "ep-1".to_string(),
        thread_id: "th-1".to_string(),
        turn_id: "t-1".to_string(),
        item_id: "i-1".to_string(),
        request_id: "r-1".to_string(),
    };
    let preview = "approve?".to_string();
    let preview_hash = central_domain::preview_hash_for(&preview);
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalRequest {
                    request: InboxRequest {
                        key: key.clone(),
                        kind: InboxKind::Approval,
                        preview,
                        preview_hash: preview_hash.clone(),
                        attempt_id: Some(attempt),
                        is_secret: false,
                    },
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::ApproveAction { key, preview_hash },
            },
        )
        .await
        .unwrap();
    let _ = AnswerScope::Once;

    // Trigger drift -> CancelAttempt intent queued alongside pending RespondToRequest.
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(1, "h1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(1),
                        source: ChangeSource::WorkingTreeDirty,
                        from_fingerprint: "h0:f0".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1100),
                    },
                },
            },
        )
        .await
        .unwrap();

    // Force RespondToRequest to fail AND CancelAttempt to succeed in same dispatch_once.
    agent.answer_error.store(true, Ordering::SeqCst);
    agent.cancel_ok.store(true, Ordering::SeqCst);

    runtime
        .dispatch_once(run_id)
        .await
        .expect("mixed batch must not fail with StaleRevision");
    assert_eq!(store.replace_calls(), 1);
    let final_state = store.load(run_id).await.unwrap().unwrap();
    assert_eq!(
        final_state.attempts[&attempt].status,
        AttemptStatus::Cancelled
    );
    assert!(store
        .events_of(run_id)
        .iter()
        .any(|e| matches!(e, Event::TaskReopenedForDrift { cancelled_attempt, .. } if *cancelled_attempt == attempt)));
}

#[tokio::test]
async fn dispatcher_integration_gate_and_sibling_promotion_and_start_dispatch_anchor() {
    use central_application::dispatcher::Dispatcher;

    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(30);
    let task_int = TaskId::from_u128(31);
    let attempt_w = AttemptId::from_u128(71);
    let attempt_int = AttemptId::from_u128(72);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            worker_task(task_w, None),
            integration_task(task_int, task_w),
        ],
    )
    .await;
    // Set repository to an existing directory so dispatch_integration passes its dir check.
    let mut st = store.load(run_id).await.unwrap().unwrap();
    st.repository = "/tmp".to_string();
    store.replace_state(&st, st.revision).await.unwrap();

    // Seed initial world and dispatch worker attempt with real workspace manager.
    let obs = Arc::new(FakeWorldObserver::new(base_snapshot(0, "h0", "f0")));
    let ws = Arc::new(FakeWorkspace::new());
    let resolver: Arc<central_application::scheduler::ProfileResolver> = Arc::new(|_s, _t, _a| {
        Some(ResolvedProfile {
            id: central_domain::ProfileId::from_u128(1),
            provider: "fake".to_string(),
            model: "fake".to_string(),
            effort: "low".to_string(),
            skills: Vec::new(),
            subagents: Vec::new(),
            permissions: Vec::new(),
            fallbacks: Vec::new(),
            hash: ContentHash::from_hex("pf"),
        })
    });
    let dispatcher = Dispatcher::new(
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::new(FakeClock::new(2000)),
        Arc::clone(&ids) as Arc<dyn IdSource>,
        Arc::clone(&agent) as Arc<dyn AgentGateway>,
        resolver,
        BTreeMap::new(),
        user(),
    )
    .with_workspace_manager(Some(Arc::clone(&ws) as Arc<dyn WorkspaceManager>))
    .with_world_observer(Some(Arc::clone(&obs) as Arc<dyn WorldObserver>));

    // Queue worker attempt and dispatch it -> StartDispatch anchors base_world.head_ref to workspace.base_commit ("base0") and declared_scope to task.scope.
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_w,
                    task: task_w,
                    input: "work".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();
    dispatcher.dispatch_queued(run_id).await.unwrap();
    let after_dispatch = store.load(run_id).await.unwrap().unwrap();
    let val = after_dispatch
        .attempt_validity
        .get(&attempt_w)
        .expect("worker attempt must record AttemptValidityRecord on StartDispatch");
    assert_eq!(val.base_world.head_ref, "base0");
    assert_eq!(val.footprint.declared_scope, vec!["src/a.rs".to_string()]);

    // Complete worker attempt, verify it, queue integration attempt, then trigger drift before dispatch_queued.
    let crit = criteria_hash(&after_dispatch.tasks[&task_w]);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt_w,
                    input_hash: ContentHash::from_hex("in-w"),
                    candidate_hash: ContentHash::from_hex("cand-w"),
                    criteria_hash: crit.clone(),
                    candidate_commit: Some("cw".to_string()),
                },
            },
        )
        .await
        .unwrap();
    let ctx = VerifierContext {
        verifier_thread: "v-thread".to_string(),
        environment: "test".to_string(),
        check_refs: Vec::new(),
        failed_criteria: Vec::new(),
        verifier_wrote_tracked_source: false,
        tainted_evidence: Vec::new(),
        same_session_override: false,
    };
    runtime
        .submit_verdict(
            verifier(),
            task_w,
            attempt_w,
            VerificationV1 {
                version: 1,
                subject_hash: ContentHash::from_hex("cand-w"),
                criteria_hash: crit,
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["in-w".to_string()],
                findings: "ok".to_string(),
            },
            ctx,
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_int,
                    task: task_int,
                    input: "integrate".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();

    // First record initial world h0, then simulate fresh overlapping drift h1 observed pre-integration.
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    *obs.observed.lock().unwrap() = ObservedWorld {
        snapshot: base_snapshot(1, "h1", "f1"),
        dirty_digests: BTreeMap::new(),
    };
    *obs.diff.lock().unwrap() = ["src/a.rs".to_string()].into_iter().collect();
    *obs.worktree_paths.lock().unwrap() = vec!["src/a.rs".to_string()];
    ws.live_refs.lock().unwrap().insert(
        attempt_w,
        WorkspaceRef {
            attempt_id: attempt_w,
            worktree: "/tmp/wt-w".to_string(),
            base_commit: "base0".to_string(),
        },
    );

    let err = dispatcher
        .dispatch_queued(run_id)
        .await
        .expect_err("dispatch_integration must refuse stale predecessor before auto_integrate");
    assert_eq!(err.code(), "stale_target");
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn sensitive_diff_withholds_quoted_and_renamed_paths_and_preserves_benign_cert() {
    let benign_and_private = "\
-----BEGIN CERTIFICATE-----
MIICertBodyPreserved123
-----END CERTIFICATE-----
-----BEGIN RSA PRIVATE KEY-----
MIIPrivateKeyBodyHidden456
-----END RSA PRIVATE KEY-----
trailing public text";
    let scrubbed = redact_text(benign_and_private);
    assert!(scrubbed.contains("-----BEGIN CERTIFICATE-----"));
    assert!(scrubbed.contains("MIICertBodyPreserved123"));
    assert!(scrubbed.contains("-----END CERTIFICATE-----"));
    assert!(!scrubbed.contains("MIIPrivateKeyBodyHidden456"));
    assert!(scrubbed.contains("[redacted private key]"));
    assert!(scrubbed.contains("trailing public text"));

    let state = RunState::new(RunId::from_u128(7));
    let attempt_id = AttemptId::from_u128(8);
    let diff = "\
diff --git \"a/certs/server.pem\" \"b/certs/server.pem\"\n\
+QUOTED_PEM_SECRET\n\
diff --git a/config/plain.txt b/config/plain.txt\n\
rename from config/plain.txt\n\
rename to .env.local\n\
+RENAMED_ENV_SECRET\n\
diff --git a/src/ok.rs b/src/ok.rs\n\
+fn safe() {}\n";
    let out = build_drift_handover(&state, attempt_id, Some(diff));
    assert!(!out.contains("QUOTED_PEM_SECRET"));
    assert!(!out.contains("RENAMED_ENV_SECRET"));
    assert!(out.contains("fn safe() {}"));
    assert_eq!(out.matches("[diff withheld: sensitive file]").count(), 2);
}

#[tokio::test]
async fn pre_promotion_validity_gate_catches_post_succeeded_drift_when_cached_valid() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(40);
    let attempt_w = AttemptId::from_u128(81);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![worker_task(task_w, None)],
    )
    .await;
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "h0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_w,
        attempt_w,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    let crit = criteria_hash(&st.tasks[&task_w]);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt_w,
                    input_hash: ContentHash::from_hex("in-81"),
                    candidate_hash: ContentHash::from_hex("cand-81"),
                    criteria_hash: crit.clone(),
                    candidate_commit: Some("c81".to_string()),
                },
            },
        )
        .await
        .unwrap();
    runtime
        .submit_verdict(
            verifier(),
            task_w,
            attempt_w,
            VerificationV1 {
                version: 1,
                subject_hash: ContentHash::from_hex("cand-81"),
                criteria_hash: crit,
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["in-81".to_string()],
                findings: "ok".to_string(),
            },
            VerifierContext {
                verifier_thread: "v-81".to_string(),
                environment: "test".to_string(),
                check_refs: Vec::new(),
                failed_criteria: Vec::new(),
                verifier_wrote_tracked_source: false,
                tainted_evidence: Vec::new(),
                same_session_override: false,
            },
        )
        .await
        .unwrap();
    // External drift arrives after task reached Succeeded: RecordExternalChange
    // leaves cached attempt_validity[attempt_w].validity == Valid, yet appends
    // to recent_external_changes.
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(1, "h1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(1),
                        source: ChangeSource::RepositoryHead,
                        from_fingerprint: "h0:f0".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1100),
                    },
                },
            },
        )
        .await
        .unwrap();
    let after = store.load(run_id).await.unwrap().unwrap();
    assert_eq!(after.tasks[&task_w].status, TaskStatus::Succeeded);
    assert!(after.attempt_validity[&attempt_w].validity.is_valid());
    let err = pre_promotion_validity_gate(&after, &[attempt_w])
        .expect_err("must re-evaluate recent_external_changes and reject post-Succeeded drift");
    assert_eq!(err.code(), "stale_target");
}

#[tokio::test]
async fn dispatch_integration_emits_sibling_promotion_before_scan_notify() {
    use central_application::dispatcher::Dispatcher;

    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(50);
    let task_int = TaskId::from_u128(51);
    let attempt_w = AttemptId::from_u128(91);
    let attempt_int = AttemptId::from_u128(92);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            worker_task(task_w, None),
            integration_task(task_int, task_w),
        ],
    )
    .await;
    let mut st = store.load(run_id).await.unwrap().unwrap();
    st.repository = "/tmp".to_string();
    store.replace_state(&st, st.revision).await.unwrap();

    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "base0", "f0"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::ManualSync,
                        from_fingerprint: String::new(),
                        to_fingerprint: "base0:f0".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let st = store.load(run_id).await.unwrap().unwrap();
    start_attempt(
        &runtime,
        &ids,
        task_w,
        attempt_w,
        st.world_state.clone(),
        vec!["src/a.rs".to_string()],
    )
    .await;
    let crit = criteria_hash(&st.tasks[&task_w]);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt_w,
                    input_hash: ContentHash::from_hex("in-91"),
                    candidate_hash: ContentHash::from_hex("cand-91"),
                    criteria_hash: crit.clone(),
                    candidate_commit: Some("c91".to_string()),
                },
            },
        )
        .await
        .unwrap();
    runtime
        .submit_verdict(
            verifier(),
            task_w,
            attempt_w,
            VerificationV1 {
                version: 1,
                subject_hash: ContentHash::from_hex("cand-91"),
                criteria_hash: crit,
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["in-91".to_string()],
                findings: "ok".to_string(),
            },
            VerifierContext {
                verifier_thread: "v-91".to_string(),
                environment: "test".to_string(),
                check_refs: Vec::new(),
                failed_criteria: Vec::new(),
                verifier_wrote_tracked_source: false,
                tainted_evidence: Vec::new(),
                same_session_override: false,
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_int,
                    task: task_int,
                    input: "integrate".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();

    let obs = Arc::new(FakeWorldObserver::new(base_snapshot(1, "base0", "f0")));
    *obs.diff.lock().unwrap() = ["src/a.rs".to_string()].into_iter().collect();
    let ws = Arc::new(FakeWorkspace::new());
    ws.sealed_refs.lock().unwrap().insert(
        attempt_w,
        CandidateRef {
            attempt_id: attempt_w,
            commit: "c91".to_string(),
            tree: "t91".to_string(),
            parent: "base0".to_string(),
        },
    );
    let urgent = Arc::new(AtomicBool::new(false));
    let saw_sibling_on_notify = Arc::new(AtomicBool::new(false));
    let notify_store = Arc::clone(&store);
    let notify_urgent = Arc::clone(&urgent);
    let notify_saw = Arc::clone(&saw_sibling_on_notify);
    let scan_notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        assert!(
            notify_urgent.load(Ordering::Acquire),
            "drift_urgent must be set before scan_notify"
        );
        let st = notify_store
            .inner
            .lock()
            .expect("lock")
            .states
            .get(&run_id)
            .cloned()
            .expect("run state");
        let has_sibling = st
            .recent_external_changes
            .iter()
            .any(|c| c.source == ChangeSource::SiblingPromotion);
        notify_saw.store(has_sibling, Ordering::SeqCst);
    });
    let resolver: Arc<central_application::scheduler::ProfileResolver> =
        Arc::new(|_s, _t, _a| None);
    let dispatcher = Dispatcher::new(
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::new(FakeClock::new(3000)),
        Arc::clone(&ids) as Arc<dyn IdSource>,
        Arc::clone(&agent) as Arc<dyn AgentGateway>,
        resolver,
        BTreeMap::new(),
        user(),
    )
    .with_workspace_manager(Some(Arc::clone(&ws) as Arc<dyn WorkspaceManager>))
    .with_world_observer(Some(Arc::clone(&obs) as Arc<dyn WorldObserver>))
    .with_drift_urgent(Some(Arc::clone(&urgent)))
    .with_scan_notify(Some(scan_notify));

    dispatcher
        .dispatch_queued(run_id)
        .await
        .expect("integrate ok");
    assert!(saw_sibling_on_notify.load(Ordering::SeqCst));
    assert!(urgent.load(Ordering::Acquire));
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn redaction_scrubs_quoted_values_with_spaces_and_escapes() {
    let input = concat!(
        "API_SECRET=\"super secret value\"\n",
        "OTHER_TOKEN='multi \\'quoted\\' secret'\n",
        "token: \"foo bar \\\"baz\\\" qux\"\n",
        "unterminated_key=\"keep hidden to eol\n",
        "safe=visible",
    );
    let out = redact_text(input);
    assert_eq!(
        out,
        concat!(
            "API_SECRET=\"[redacted]\"\n",
            "OTHER_TOKEN='[redacted]'\n",
            "token: \"[redacted]\"\n",
            "unterminated_key=\"[redacted]\n",
            "safe=visible",
        )
    );
}

#[tokio::test]
async fn dispatch_integration_uses_reverified_candidate_commit_and_fails_closed_when_missing() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(110);
    let task_int = TaskId::from_u128(111);
    let attempt_w = AttemptId::from_u128(112);
    let attempt_int = AttemptId::from_u128(113);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            scoped_task(task_w, &["src/a.rs"]),
            integration_task(task_int, task_w),
        ],
    )
    .await;
    let mut state = store.load(run_id).await.unwrap().unwrap();
    state.repository = std::env::temp_dir().to_string_lossy().into_owned();
    store.replace_state(&state, state.revision).await.unwrap();

    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_w,
                    task: task_w,
                    input: "work".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::StartDispatch {
                    attempt: attempt_w,
                    base_world: Some(base_snapshot(0, "base0", "")),
                    declared_scope: vec!["src/a.rs".to_string()],
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "head1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::RepositoryHead,
                        from_fingerprint: "base0:".to_string(),
                        to_fingerprint: "head1:f1".to_string(),
                        touched_paths: ["src/a.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let crit = criteria_hash(&store.load(run_id).await.unwrap().unwrap().tasks[&task_w]);
    let old_commit = "1".repeat(40);
    let reverified_commit = "2".repeat(40);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt: attempt_w,
                    input_hash: ContentHash::from_hex("in-r"),
                    candidate_hash: ContentHash::from_hex("cand-r"),
                    criteria_hash: crit.clone(),
                    candidate_commit: Some(old_commit.clone()),
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordDriftReverification {
                    attempt: attempt_w,
                    world_revision: WorldRevision(1),
                    candidate_hash: ContentHash::from_hex(reverified_commit.clone()),
                    candidate_commit: Some(reverified_commit.clone()),
                    check_evidence: vec!["ok".to_string()],
                },
            },
        )
        .await
        .unwrap();
    runtime
        .submit_verdict(
            verifier(),
            task_w,
            attempt_w,
            VerificationV1 {
                version: 1,
                subject_hash: ContentHash::from_hex(reverified_commit.clone()),
                criteria_hash: crit,
                outcome: VerificationOutcome::Pass,
                evidence_ids: vec!["in-r".to_string()],
                findings: "ok".to_string(),
            },
            VerifierContext {
                verifier_thread: "v-r".to_string(),
                environment: "test".to_string(),
                check_refs: Vec::new(),
                failed_criteria: Vec::new(),
                verifier_wrote_tracked_source: false,
                tainted_evidence: Vec::new(),
                same_session_override: false,
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_int,
                    task: task_int,
                    input: "integrate".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();

    let obs = Arc::new(FakeWorldObserver::new(base_snapshot(1, "head1", "f1")));
    let ws = Arc::new(FakeWorkspace::new());
    ws.sealed_refs.lock().unwrap().insert(
        attempt_w,
        CandidateRef {
            attempt_id: attempt_w,
            commit: old_commit.clone(),
            tree: "t-old".to_string(),
            parent: "base0".to_string(),
        },
    );
    ws.existing_commits.lock().unwrap().insert(
        reverified_commit.clone(),
        CandidateRef {
            attempt_id: attempt_w,
            commit: reverified_commit.clone(),
            tree: "t-new".to_string(),
            parent: "head1".to_string(),
        },
    );
    let resolver: Arc<central_application::scheduler::ProfileResolver> =
        Arc::new(|_s, _t, _a| None);
    let dispatcher = central_application::dispatcher::Dispatcher::new(
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::new(FakeClock::new(4000)),
        Arc::clone(&ids) as Arc<dyn IdSource>,
        Arc::clone(&agent) as Arc<dyn AgentGateway>,
        resolver,
        BTreeMap::new(),
        user(),
    )
    .with_workspace_manager(Some(Arc::clone(&ws) as Arc<dyn WorkspaceManager>))
    .with_world_observer(Some(Arc::clone(&obs) as Arc<dyn WorldObserver>));

    // When candidate_commit cannot be materialized, fail with Conflict instead of promoting old commit.
    ws.fail_existing_commit.store(true, Ordering::SeqCst);
    let err = dispatcher
        .dispatch_queued(run_id)
        .await
        .expect_err("must fail with Conflict when reverified candidate_commit cannot materialize");
    assert!(matches!(err, AppError::Conflict(_)), "got {err:?}");
    assert_eq!(ws.auto_calls.load(Ordering::SeqCst), 0);

    // When materialized cleanly, integrate the exact reverified candidate_commit.
    ws.fail_existing_commit.store(false, Ordering::SeqCst);
    dispatcher
        .dispatch_queued(run_id)
        .await
        .expect("integrate reverified ok");
    let integrated = ws.integrated_candidates.lock().unwrap().clone();
    assert_eq!(integrated.len(), 1);
    assert_eq!(integrated[0].commit, reverified_commit);
    assert_ne!(integrated[0].commit, old_commit);
}

#[tokio::test]
async fn sibling_promotion_retries_stale_revision_and_uses_fallback_base() {
    struct FlakyStore {
        inner: MemoryStore,
        remaining_conflicts: AtomicUsize,
    }
    #[async_trait]
    impl Store for FlakyStore {
        async fn load(&self, id: RunId) -> Result<Option<RunState>, AppError> {
            self.inner.load(id).await
        }
        async fn receipt(
            &self,
            actor: ActorId,
            id: CommandId,
        ) -> Result<Option<Receipt>, AppError> {
            self.inner.receipt(actor, id).await
        }
        async fn commit(&self, batch: CommitBatch) -> Result<Receipt, AppError> {
            if self.remaining_conflicts.load(Ordering::SeqCst) > 0 {
                self.remaining_conflicts.fetch_sub(1, Ordering::SeqCst);
                return Err(AppError::Conflict(
                    "expected revision 0 does not match current revision 1".to_string(),
                ));
            }
            self.inner.commit(batch).await
        }
        async fn pending(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
            self.inner.pending(id).await
        }
        async fn list_run_ids(&self) -> Result<Vec<RunId>, AppError> {
            self.inner.list_run_ids().await
        }
        async fn outbox(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
            self.inner.outbox(id).await
        }
        async fn transition_outbox(
            &self,
            id: IntentId,
            expected: OutboxStatus,
            next: OutboxStatus,
        ) -> Result<bool, AppError> {
            self.inner.transition_outbox(id, expected, next).await
        }
        async fn replace_state(
            &self,
            state: &RunState,
            expected_revision: Revision,
        ) -> Result<(), AppError> {
            self.inner.replace_state(state, expected_revision).await
        }
        async fn events(&self, id: RunId) -> Result<Vec<Event>, AppError> {
            self.inner.events(id).await
        }
    }

    let base_store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let (_seed_rt, run_id) = seed_run(
        Arc::clone(&base_store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![scoped_task(TaskId::from_u128(120), &["src/p.rs"])],
    )
    .await;
    let seeded_state = base_store.load(run_id).await.unwrap().unwrap();
    let flaky = Arc::new(FlakyStore {
        inner: MemoryStore::default(),
        remaining_conflicts: AtomicUsize::new(2),
    });
    flaky
        .inner
        .inner
        .lock()
        .unwrap()
        .states
        .insert(run_id, seeded_state);
    let rt = Runtime::new(
        Arc::clone(&flaky) as Arc<dyn Store>,
        Arc::new(FakeClock::new(5000)),
        Arc::clone(&ids) as Arc<dyn IdSource>,
        Arc::clone(&agent) as Arc<dyn AgentGateway>,
        run_id,
    )
    .with_system_actor(sys().id);

    let obs = FakeWorldObserver::new(base_snapshot(0, "head_new", "f0"));
    *obs.diff.lock().unwrap() = ["src/p.rs".to_string()].into_iter().collect();
    let rev = central_application::validity::record_sibling_promotion_with_retry(
        &rt,
        &obs,
        Path::new("."),
        "",
        "head_new",
        "fallback_base",
    )
    .await
    .expect("must retry stale_revision and succeed");
    assert_eq!(rev, WorldRevision(1));
    assert_eq!(flaky.remaining_conflicts.load(Ordering::SeqCst), 0);
    let after = flaky.load(run_id).await.unwrap().unwrap();
    assert_eq!(after.recent_external_changes.len(), 1);
    assert_eq!(
        after.recent_external_changes[0].source,
        ChangeSource::SiblingPromotion
    );
    assert!(after.recent_external_changes[0]
        .touched_paths
        .contains("src/p.rs"));
}

#[tokio::test]
async fn lagging_base_world_anchors_at_zero_and_detects_drift() {
    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(130);
    let attempt_w = AttemptId::from_u128(131);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![scoped_task(task_w, &["src/lag.rs"])],
    )
    .await;
    // Initial world already sits at head_new with no prior from_fingerprint.
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "head_new", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::WorkingTreeDirty,
                        from_fingerprint: String::new(),
                        to_fingerprint: "head_new:f1".to_string(),
                        touched_paths: BTreeSet::new(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let mut state = store.load(run_id).await.unwrap().unwrap();
    state.repository = std::env::temp_dir().to_string_lossy().into_owned();
    store.replace_state(&state, state.revision).await.unwrap();

    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt: attempt_w,
                    task: task_w,
                    input: "lag".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();

    let ws = Arc::new(FakeWorkspace::new());
    *ws.latest_synced.lock().unwrap() = "head_old".to_string();
    let obs = Arc::new(FakeWorldObserver::new(base_snapshot(1, "head_new", "f1")));
    *obs.diff.lock().unwrap() = ["src/lag.rs".to_string()].into_iter().collect();
    let resolver: Arc<central_application::scheduler::ProfileResolver> = Arc::new(|_s, _t, _a| {
        Some(ResolvedProfile {
            id: central_domain::ProfileId::from_u128(1),
            provider: "fake".to_string(),
            model: "fake".to_string(),
            effort: "low".to_string(),
            skills: Vec::new(),
            subagents: Vec::new(),
            permissions: Vec::new(),
            fallbacks: Vec::new(),
            hash: ContentHash::from_hex("pf"),
        })
    });
    let dispatcher = central_application::dispatcher::Dispatcher::new(
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::new(FakeClock::new(2000)),
        Arc::clone(&ids) as Arc<dyn IdSource>,
        Arc::clone(&agent) as Arc<dyn AgentGateway>,
        resolver,
        BTreeMap::new(),
        user(),
    )
    .with_workspace_manager(Some(Arc::clone(&ws) as Arc<dyn WorkspaceManager>))
    .with_world_observer(Some(Arc::clone(&obs) as Arc<dyn WorldObserver>));

    dispatcher.dispatch_queued(run_id).await.unwrap();
    let after_dispatch = store.load(run_id).await.unwrap().unwrap();
    let val = &after_dispatch.attempt_validity[&attempt_w];
    assert_eq!(val.base_world.revision, WorldRevision(0));
    assert_eq!(val.base_world.head_ref, "head_old");

    // Pre-promotion gate refuses even before observer diff runs.
    let gate_err = pre_promotion_validity_gate(&after_dispatch, &[attempt_w])
        .expect_err("lagging base with unrecorded head diff must fail closed");
    assert_eq!(gate_err.code(), "stale_target");

    // Observer records lagging head_old -> head_new diff once (no duplicate on second call).
    let rev = central_application::validity::record_external_change_if_drifted(
        &runtime,
        obs.as_ref(),
        Path::new("."),
        ChangeSource::WorkingTreeDirty,
        "drift_check",
        None,
    )
    .await
    .unwrap();
    assert_eq!(rev, Some(WorldRevision(2)));
    let second = central_application::validity::record_external_change_if_drifted(
        &runtime,
        obs.as_ref(),
        Path::new("."),
        ChangeSource::WorkingTreeDirty,
        "drift_check",
        None,
    )
    .await
    .unwrap();
    assert_eq!(second, None);
    let after_obs = store.load(run_id).await.unwrap().unwrap();
    let gate_err2 = pre_promotion_validity_gate(&after_obs, &[attempt_w])
        .expect_err("overlapping lagging diff must refuse promotion");
    assert_eq!(gate_err2.code(), "stale_target");
}

#[tokio::test]
async fn reverify_runner_factory_scopes_work_root_and_drop_guard_cleans_temp_wt() {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct PendingCheckRunner;
    #[async_trait]
    impl CheckRunner for PendingCheckRunner {
        async fn run(&self, _request: CheckRequest) -> Result<CheckEvidence, AppError> {
            std::future::pending().await
        }
    }

    struct TempWtObserver {
        wt: PathBuf,
    }
    #[async_trait]
    impl WorldObserver for TempWtObserver {
        async fn observe_snapshot(
            &self,
            _repo_root: &Path,
            now: Timestamp,
        ) -> Result<ObservedWorld, AppError> {
            Ok(ObservedWorld {
                snapshot: WorldSnapshot {
                    revision: WorldRevision(1),
                    source_kind: "git".to_string(),
                    head_ref: "h1".to_string(),
                    dirty_fingerprint: "f1".to_string(),
                    dirty_digests: BTreeMap::new(),
                    observed_at: now,
                },
                dirty_digests: BTreeMap::new(),
            })
        }
        async fn diff_paths(
            &self,
            _repo_root: &Path,
            _from_head: &str,
            _to_head: &str,
            _from_dirty: &BTreeMap<String, String>,
            _to_dirty: &BTreeMap<String, String>,
        ) -> Result<BTreeSet<String>, AppError> {
            Ok(BTreeSet::new())
        }
        async fn observed_worktree_paths(
            &self,
            _worktree: &Path,
            _base_commit: &str,
        ) -> Result<Vec<String>, AppError> {
            Ok(Vec::new())
        }
        async fn probe_clean_apply(
            &self,
            _repo_root: &Path,
            _base_commit: &str,
            _target_head: &str,
            _candidate_commit: &str,
        ) -> Result<ApplyProbe, AppError> {
            Ok(ApplyProbe::Clean {
                merged_tree: "tree1".to_string(),
            })
        }
        async fn materialize_clean_candidate(
            &self,
            _repo_root: &Path,
            _merged_tree: &str,
            _target_head: &str,
        ) -> Result<String, AppError> {
            Ok("mat1".to_string())
        }
        async fn create_temp_detached_worktree(
            &self,
            _repo_root: &Path,
            _commit: &str,
        ) -> Result<PathBuf, AppError> {
            std::fs::create_dir_all(&self.wt).expect("create temp wt");
            Ok(self.wt.clone())
        }
        async fn remove_temp_worktree(
            &self,
            _repo_root: &Path,
            _worktree: &Path,
        ) -> Result<(), AppError> {
            Ok(())
        }
    }

    let store = Arc::new(MemoryStore::default());
    let agent = Arc::new(FakeAgent::new());
    let ids = Arc::new(FakeIds::new());
    let task_w = TaskId::from_u128(140);
    let task_int = TaskId::from_u128(141);
    let attempt = AttemptId::from_u128(142);
    let (runtime, run_id) = seed_run(
        Arc::clone(&store),
        Arc::clone(&agent),
        Arc::clone(&ids),
        vec![
            scoped_task(task_w, &["src/d.rs"]),
            integration_task(task_int, task_w),
        ],
    )
    .await;
    let mut state = store.load(run_id).await.unwrap().unwrap();
    state.repository = std::env::temp_dir().to_string_lossy().into_owned();
    store.replace_state(&state, state.revision).await.unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::QueueAttempt {
                    attempt,
                    task: task_w,
                    input: "work".to_string(),
                    resources: Vec::new(),
                    max_parallel: 2,
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::StartDispatch {
                    attempt,
                    base_world: Some(base_snapshot(0, "h0", "")),
                    declared_scope: vec!["src/d.rs".to_string()],
                },
            },
        )
        .await
        .unwrap();
    runtime
        .execute(
            sys(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordExternalChange {
                    snapshot: base_snapshot(0, "h1", "f1"),
                    change: ExternalChange {
                        world_revision: WorldRevision(0),
                        source: ChangeSource::RepositoryHead,
                        from_fingerprint: "h0:".to_string(),
                        to_fingerprint: "h1:f1".to_string(),
                        touched_paths: ["src/d.rs".to_string()].into_iter().collect(),
                        at: Timestamp(1000),
                    },
                },
            },
        )
        .await
        .unwrap();
    let crit = criteria_hash(&store.load(run_id).await.unwrap().unwrap().tasks[&task_w]);
    runtime
        .execute(
            user(),
            CommandEnvelope {
                id: ids.next_command_id(),
                expected_revision: None,
                command: Command::RecordWorkerResult {
                    attempt,
                    input_hash: ContentHash::from_hex("in-d"),
                    candidate_hash: ContentHash::from_hex("cand-d"),
                    criteria_hash: crit,
                    candidate_commit: Some("cand1".to_string()),
                },
            },
        )
        .await
        .unwrap();

    let base_dir = std::env::temp_dir().join(format!(
        "central-drift-wt-00000000-0000-4000-8000-{:012x}",
        std::process::id()
    ));
    let wt_dir = base_dir.join("wt");
    let _ = std::fs::remove_dir_all(&base_dir);
    let obs = TempWtObserver { wt: wt_dir.clone() };
    let seen_root = Arc::new(Mutex::new(None::<PathBuf>));
    let seen_clone = Arc::clone(&seen_root);
    let factory = move |wt: &Path| -> Result<PendingCheckRunner, AppError> {
        *seen_clone.lock().unwrap() = Some(wt.to_path_buf());
        Ok(PendingCheckRunner)
    };
    {
        let mut fut = Box::pin(
            central_application::validity::reverify_stale_candidate_with_runner_factory(
                &runtime,
                &obs,
                Some(factory),
                attempt,
            ),
        );
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(matches!(Pin::as_mut(&mut fut).poll(&mut cx), Poll::Pending));
        assert_eq!(seen_root.lock().unwrap().as_ref(), Some(&wt_dir));
        assert!(base_dir.exists(), "temp wt exists while future is live");
    }
    assert!(
        !base_dir.exists(),
        "TempWorktreeGuard must clean up central-drift-wt-<uuid> on early future drop"
    );
}
