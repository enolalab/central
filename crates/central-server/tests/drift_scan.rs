//! Task 5: daemon scan-loop integration and dirty-tree debounce (TDD).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use central_application::contracts::{
    AppError, CancelObservation, Capabilities, DispatchError, ExecutionRef, ExternalAnswer,
    OpenSession, ReconcileEvidence, SendTurn, SessionRef, TurnRef,
};
use central_application::ports::{
    AgentGateway, ApplyProbe, Clock, IdSource, ObservedWorld, Store, WorldObserver,
};
use central_domain::{
    Actor, ActorId, Attempt, AttemptId, AttemptStatus, ChangeSource, Command, CommandEnvelope,
    CommandId, IntentId, Observation, PlanDocumentV1, PlanHash, PlanTaskV1, ResolvedProfile,
    RunControl, RunId, RunState, Task, TaskId, TaskKind, TaskStatus, Timestamp, VerifySpec,
    WorldRevision, WorldSnapshot,
};
use central_infrastructure::storage::DuckDbStore;
use central_server::scan::{
    drift_pass, next_dirty_delay, tick_all_with_drift, ScanConfig, DIRTY_DEBOUNCE,
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "central-drift-scan-{}-{}-{n}",
        std::process::id(),
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct FakeClock(AtomicI64);

impl FakeClock {
    fn new(ms: i64) -> Self {
        Self(AtomicI64::new(ms))
    }

    fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp(self.0.load(Ordering::SeqCst))
    }
}

struct FakeIds(AtomicU64);

impl FakeIds {
    fn new() -> Self {
        Self(AtomicU64::new(1))
    }
}

impl IdSource for FakeIds {
    fn next_run_id(&self) -> RunId {
        RunId::from_u128(1000 + self.0.fetch_add(1, Ordering::SeqCst) as u128)
    }

    fn next_intent_id(&self) -> IntentId {
        IntentId::from_u128(2000 + self.0.fetch_add(1, Ordering::SeqCst) as u128)
    }

    fn next_command_id(&self) -> CommandId {
        CommandId::from_u128(3000 + self.0.fetch_add(1, Ordering::SeqCst) as u128)
    }

    fn next_attempt_id(&self) -> AttemptId {
        AttemptId::from_u128(4000 + self.0.fetch_add(1, Ordering::SeqCst) as u128)
    }
}

struct NoopGateway;

#[async_trait]
impl AgentGateway for NoopGateway {
    async fn capabilities(&self, _profile: &ResolvedProfile) -> Result<Capabilities, AppError> {
        Err(AppError::Capability("noop".into()))
    }
    async fn open(&self, _request: OpenSession) -> Result<SessionRef, AppError> {
        Err(AppError::Capability("noop".into()))
    }
    async fn send(&self, _request: SendTurn) -> Result<TurnRef, DispatchError> {
        Err(DispatchError::Rejected("noop".into()))
    }
    async fn observe(&self, _session: &SessionRef) -> Result<Vec<Observation>, AppError> {
        Ok(Vec::new())
    }
    async fn answer(&self, _answer: ExternalAnswer) -> Result<(), DispatchError> {
        Err(DispatchError::Rejected("noop".into()))
    }
    async fn cancel(&self, _target: &ExecutionRef) -> Result<CancelObservation, AppError> {
        Err(AppError::Capability("noop".into()))
    }
    async fn reconcile(&self, _target: &ExecutionRef) -> Result<ReconcileEvidence, AppError> {
        Err(AppError::Capability("noop".into()))
    }
}

struct FakeWorldObserver {
    observe_calls: AtomicUsize,
    responses: Mutex<HashMap<PathBuf, Result<ObservedWorld, AppError>>>,
}

impl FakeWorldObserver {
    fn new() -> Self {
        Self {
            observe_calls: AtomicUsize::new(0),
            responses: Mutex::new(HashMap::new()),
        }
    }

    fn set_snapshot(&self, repo: &Path, head: &str, dirty_fp: &str, files: &[(&str, &str)]) {
        let mut digests = BTreeMap::new();
        for (path, digest) in files {
            digests.insert((*path).to_string(), (*digest).to_string());
        }
        let observed = ObservedWorld {
            snapshot: WorldSnapshot {
                revision: WorldRevision(0),
                source_kind: "fake".to_string(),
                head_ref: head.to_string(),
                dirty_fingerprint: dirty_fp.to_string(),
                dirty_digests: digests.clone(),
                observed_at: Timestamp(0),
            },
            dirty_digests: digests,
        };
        self.responses
            .lock()
            .expect("lock responses")
            .insert(repo.to_path_buf(), Ok(observed));
    }

    fn set_error(&self, repo: &Path, err: AppError) {
        self.responses
            .lock()
            .expect("lock responses")
            .insert(repo.to_path_buf(), Err(err));
    }

    fn observe_calls(&self) -> usize {
        self.observe_calls.load(Ordering::SeqCst)
    }

    fn reset_calls(&self) {
        self.observe_calls.store(0, Ordering::SeqCst);
    }
}

#[async_trait]
impl WorldObserver for FakeWorldObserver {
    async fn observe_snapshot(
        &self,
        repo_root: &Path,
        _now: Timestamp,
    ) -> Result<ObservedWorld, AppError> {
        self.observe_calls.fetch_add(1, Ordering::SeqCst);
        self.responses
            .lock()
            .expect("lock responses")
            .get(repo_root)
            .cloned()
            .unwrap_or_else(|| {
                Err(AppError::NotFound(format!(
                    "no stub for {}",
                    repo_root.display()
                )))
            })
    }

    async fn diff_paths(
        &self,
        _repo_root: &Path,
        from_head: &str,
        to_head: &str,
        from_dirty: &BTreeMap<String, String>,
        to_dirty: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, AppError> {
        let mut touched = BTreeSet::new();
        if from_head != to_head {
            touched.insert("src/head.rs".to_string());
        }
        for (path, digest) in to_dirty {
            if from_dirty.get(path) != Some(digest) {
                touched.insert(path.clone());
            }
        }
        for path in from_dirty.keys() {
            if !to_dirty.contains_key(path) {
                touched.insert(path.clone());
            }
        }
        Ok(touched)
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
        Ok(ApplyProbe::Unavailable {
            reason: "unused".to_string(),
        })
    }

    async fn materialize_clean_candidate(
        &self,
        _repo_root: &Path,
        _merged_tree: &str,
        _target_head: &str,
    ) -> Result<String, AppError> {
        Err(AppError::Capability("unused".to_string()))
    }
}

struct Harness {
    store: Arc<dyn Store>,
    clock: Arc<FakeClock>,
    ids: Arc<FakeIds>,
    agent: Arc<dyn AgentGateway>,
    actor: Actor,
    _dir: PathBuf,
}

impl Harness {
    fn new(label: &str) -> Self {
        let dir = temp_dir(label);
        let store = Arc::new(DuckDbStore::open(&dir.join("central.duckdb")).expect("open store"));
        Self {
            store,
            clock: Arc::new(FakeClock::new(10_000)),
            ids: Arc::new(FakeIds::new()),
            agent: Arc::new(NoopGateway),
            actor: Actor::user(ActorId::from_u128(1)),
            _dir: dir,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn seed_run(
        &self,
        run_id: RunId,
        repo: &Path,
        control: RunControl,
        task_status: TaskStatus,
        attempt_status: Option<AttemptStatus>,
        head_ref: &str,
        dirty_fp: &str,
    ) {
        let plan_hash = PlanHash::from_hex("1".repeat(64));
        let task_id = TaskId::from_u128(10 + run_id.0.as_u128());
        let mut state = RunState::new(run_id);
        state.goal = "drift scan test".to_string();
        state.repository = repo.to_string_lossy().into_owned();
        state.control = control;
        state.active_plan = Some(plan_hash.clone());
        state.tasks.insert(
            task_id,
            Task {
                id: task_id,
                plan_hash: plan_hash.clone(),
                kind: TaskKind::Implementation,
                objective: "do work".to_string(),
                status: task_status,
                depends_on: Vec::new(),
                data_depends_on: Vec::new(),
                verify: VerifySpec {
                    method: "check".to_string(),
                    criteria: vec!["ok".to_string()],
                },
                profile_id: None,
                max_repair_rounds: 1,
                repair_rounds_used: 0,
            },
        );
        if let Some(status) = attempt_status {
            let attempt_id = AttemptId::from_u128(100 + run_id.0.as_u128());
            state.attempts.insert(
                attempt_id,
                Attempt {
                    id: attempt_id,
                    task_id,
                    plan_hash: plan_hash.clone(),
                    status,
                    profile_id: None,
                    created_at: Timestamp(1),
                },
            );
        }
        state.plans.insert(
            plan_hash.clone(),
            central_domain::PlanRevision {
                hash: plan_hash.clone(),
                document: PlanDocumentV1 {
                    version: 1,
                    goal: "drift scan test".to_string(),
                    tasks: vec![PlanTaskV1 {
                        id: task_id,
                        kind: TaskKind::Implementation,
                        objective: "do work".to_string(),
                        inputs: Vec::new(),
                        scope: vec!["src/".to_string()],
                        out_of_scope: Vec::new(),
                        depends_on: Vec::new(),
                        data_depends_on: Vec::new(),
                        outputs: Vec::new(),
                        verify: Some(VerifySpec {
                            method: "check".to_string(),
                            criteria: vec!["ok".to_string()],
                        }),
                        integration: None,
                        evidence: Vec::new(),
                        profile_id: None,
                        permissions: Vec::new(),
                        max_repair_rounds: 1,
                        requires_approval: Vec::new(),
                        handover: String::new(),
                    }],
                },
                status: central_domain::PlanStatus::Approved,
                proposed_by: self.actor.id,
                proposed_at: Timestamp(1),
                approved_by: Some(self.actor.id),
                approved_at: Some(Timestamp(1)),
            },
        );
        let runtime = central_application::Runtime::new(
            Arc::clone(&self.store),
            Arc::clone(&self.clock) as Arc<dyn Clock>,
            Arc::clone(&self.ids) as Arc<dyn IdSource>,
            Arc::clone(&self.agent),
            run_id,
        )
        .with_system_actor(self.actor.id);
        runtime
            .execute(
                self.actor.clone(),
                CommandEnvelope {
                    id: self.ids.next_command_id(),
                    expected_revision: None,
                    command: Command::CreateRun {
                        goal: state.goal.clone(),
                        repository: state.repository.clone(),
                    },
                },
            )
            .await
            .expect("create run");
        let created = self.load(run_id).await;
        let revision = created.revision;
        state.created = created.created;
        state.revision = revision;
        self.store
            .replace_state(&state, revision)
            .await
            .expect("seed snapshot");
        let snapshot = WorldSnapshot {
            revision: WorldRevision(0),
            source_kind: "seed".to_string(),
            head_ref: head_ref.to_string(),
            dirty_fingerprint: dirty_fp.to_string(),
            dirty_digests: BTreeMap::new(),
            observed_at: Timestamp(1),
        };
        let change = central_domain::ExternalChange {
            world_revision: WorldRevision(0),
            source: ChangeSource::ManualSync,
            from_fingerprint: String::new(),
            to_fingerprint: format!("{head_ref}:{dirty_fp}"),
            touched_paths: BTreeSet::new(),
            at: Timestamp(1),
        };
        runtime
            .execute(
                Actor::system(self.actor.id),
                CommandEnvelope {
                    id: self.ids.next_command_id(),
                    expected_revision: None,
                    command: Command::RecordExternalChange { snapshot, change },
                },
            )
            .await
            .expect("seed world snapshot");
    }

    async fn load(&self, run_id: RunId) -> RunState {
        self.store
            .load(run_id)
            .await
            .expect("load ok")
            .expect("run exists")
    }
}

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HEAD_C: &str = "cccccccccccccccccccccccccccccccccccccccc";

#[tokio::test]
async fn dirty_edit_debounces_2s_before_committing_record_external_change() {
    let h = Harness::new("debounce");
    let repo = PathBuf::from("/tmp/fake-repo-debounce");
    let run_id = RunId::from_u128(1);
    h.seed_run(
        run_id,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;
    let initial = h.load(run_id).await;
    let initial_changes = initial.recent_external_changes.len();

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_A, "dirty-1", &[("src/lib.rs", "d1")]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let mut pending = HashMap::new();
    let t0 = Instant::now();

    assert_eq!(DIRTY_DEBOUNCE, Duration::from_secs(2));

    // First sighting starts debounce timer; must not commit.
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0,
    )
    .await;
    assert_eq!(committed, 0);
    assert_eq!(
        h.load(run_id).await.recent_external_changes.len(),
        initial_changes
    );

    // 1s later with identical dirty fingerprint: still debouncing.
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_secs(1),
    )
    .await;
    assert_eq!(committed, 0);

    // Mid-debounce edit changes fingerprint -> resets 2s stability window.
    observer.set_snapshot(&repo, HEAD_A, "dirty-2", &[("src/lib.rs", "d2")]);
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_millis(1500),
    )
    .await;
    assert_eq!(committed, 0);

    // 1.5s after dirty-2 (3.0s since t0): still has not stabilized for 2s.
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_secs(3),
    )
    .await;
    assert_eq!(committed, 0);
    assert_eq!(
        h.load(run_id)
            .await
            .world_state
            .expect("ws")
            .dirty_fingerprint,
        "clean"
    );

    // 2.1s after dirty-2: commits WorkingTreeDirty change.
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_millis(3600),
    )
    .await;
    assert_eq!(committed, 1);
    let after = h.load(run_id).await;
    assert_eq!(after.recent_external_changes.len(), initial_changes + 1);
    let last_change = after.recent_external_changes.last().expect("drift change");
    assert_eq!(last_change.source, ChangeSource::WorkingTreeDirty);
    assert_eq!(after.world_state.expect("ws").dirty_fingerprint, "dirty-2");
    assert!(pending.is_empty(), "pending entry cleared after commit");
}

#[tokio::test]
async fn urgent_sibling_promotion_runs_observer_before_should_tick_5s_gate() {
    let h = Harness::new("urgent");
    let repo = PathBuf::from("/tmp/fake-repo-urgent");
    let run_id = RunId::from_u128(2);
    h.seed_run(
        run_id,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_B, "clean", &[]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let secrets = Arc::new(central_application::inbox::SecretVault::new());
    let drift_urgent = Arc::new(AtomicBool::new(false));
    let mut pending = HashMap::new();
    let mut last_tick = HashMap::new();
    // Pretend scheduler just ticked now so the 5s should_tick gate is closed.
    last_tick.insert(run_id, h.clock.now());
    let config = ScanConfig {
        interval_ms: 5_000,
        scheduler: central_application::scheduler::SchedulerConfig::default(),
        fake_agent: false,
    };

    // With drift_urgent=false and 5s gate closed, observer is not invoked.
    let (ticked, _, _) = tick_all_with_drift(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &config,
        &secrets,
        None,
        Some(Arc::clone(&observer_dyn)),
        Some(Arc::clone(&drift_urgent)),
        None,
        &mut pending,
        &mut last_tick,
    )
    .await;
    assert_eq!(ticked, 0);
    assert_eq!(observer.observe_calls(), 0);

    // SiblingPromotion sets drift_urgent=true; observer runs immediately even
    // though should_tick(last, now) is still false.
    h.clock.advance(50);
    drift_urgent.store(true, Ordering::Release);
    let (ticked, _, _) = tick_all_with_drift(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &config,
        &secrets,
        None,
        Some(observer_dyn),
        Some(Arc::clone(&drift_urgent)),
        None,
        &mut pending,
        &mut last_tick,
    )
    .await;
    assert_eq!(ticked, 0, "scheduler tick itself remains gated by 5s");
    assert_eq!(observer.observe_calls(), 1, "observer bypassed 5s gate");
    assert!(!drift_urgent.load(Ordering::Acquire), "urgent flag cleared");
    let after = h.load(run_id).await;
    assert_eq!(after.world_state.expect("ws").head_ref, HEAD_B);
    assert_eq!(
        after.recent_external_changes.last().expect("change").source,
        ChangeSource::RepositoryHead
    );
}

#[tokio::test]
async fn multiple_runs_sharing_repo_call_observe_snapshot_once_per_tick() {
    let h = Harness::new("shared-repo");
    let repo = PathBuf::from("/tmp/fake-repo-shared");
    let run_live = RunId::from_u128(10);
    let run_awaiting = RunId::from_u128(11);
    let run_paused = RunId::from_u128(12);
    let run_idle = RunId::from_u128(13);
    h.seed_run(
        run_live,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;
    h.seed_run(
        run_awaiting,
        &repo,
        RunControl::Running,
        TaskStatus::AwaitingVerification,
        Some(AttemptStatus::Completed),
        HEAD_A,
        "clean",
    )
    .await;
    h.seed_run(
        run_paused,
        &repo,
        RunControl::Paused,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;
    h.seed_run(
        run_idle,
        &repo,
        RunControl::Running,
        TaskStatus::Pending,
        None,
        HEAD_A,
        "clean",
    )
    .await;

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_B, "clean", &[]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let mut pending = HashMap::new();
    let t0 = Instant::now();

    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0,
    )
    .await;
    assert_eq!(observer.observe_calls(), 1, "one observe per repo per tick");
    assert_eq!(committed, 2, "only live + awaiting runs updated");
    assert_eq!(
        h.load(run_live).await.world_state.expect("ws").head_ref,
        HEAD_B
    );
    assert_eq!(
        h.load(run_awaiting).await.world_state.expect("ws").head_ref,
        HEAD_B
    );
    assert_eq!(
        h.load(run_paused).await.world_state.expect("ws").head_ref,
        HEAD_A
    );
    assert_eq!(
        h.load(run_idle).await.world_state.expect("ws").head_ref,
        HEAD_A
    );

    // Dirty debounce also commits for BOTH eligible runs in the same tick.
    observer.reset_calls();
    observer.set_snapshot(&repo, HEAD_B, "dirty-shared", &[("src/shared.rs", "s1")]);
    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t0 + Duration::from_secs(1),
        )
        .await,
        0
    );
    assert_eq!(observer.observe_calls(), 1);
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_secs(3),
    )
    .await;
    assert_eq!(observer.observe_calls(), 2);
    assert_eq!(committed, 2);
    assert_eq!(
        h.load(run_live)
            .await
            .world_state
            .expect("ws")
            .dirty_fingerprint,
        "dirty-shared"
    );
    assert_eq!(
        h.load(run_awaiting)
            .await
            .world_state
            .expect("ws")
            .dirty_fingerprint,
        "dirty-shared"
    );
}

#[tokio::test]
async fn transient_git_index_lock_error_skips_tick_without_failing_run() {
    let h = Harness::new("index-lock");
    let locked_repo = PathBuf::from("/tmp/fake-repo-locked");
    let healthy_repo = PathBuf::from("/tmp/fake-repo-healthy");
    let run_locked = RunId::from_u128(20);
    let run_healthy = RunId::from_u128(21);
    h.seed_run(
        run_locked,
        &locked_repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;
    h.seed_run(
        run_healthy,
        &healthy_repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_error(
        &locked_repo,
        AppError::Storage(
            "git status failed: fatal: Unable to create '.git/index.lock': File exists.".into(),
        ),
    );
    observer.set_snapshot(&healthy_repo, HEAD_B, "clean", &[]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let mut pending = HashMap::new();
    let t0 = Instant::now();

    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0,
    )
    .await;
    assert_eq!(committed, 1, "healthy run still advances");
    let locked_state = h.load(run_locked).await;
    assert_eq!(locked_state.control, RunControl::Running);
    assert_eq!(
        locked_state
            .attempts
            .values()
            .next()
            .expect("attempt")
            .status,
        AttemptStatus::Running
    );
    assert_eq!(locked_state.world_state.expect("ws").head_ref, HEAD_A);
    assert_eq!(
        h.load(run_healthy).await.world_state.expect("ws").head_ref,
        HEAD_B
    );

    // Timeout error is likewise skipped without failing the run.
    observer.set_error(
        &locked_repo,
        AppError::Transport("git status timed out after 60s; child killed".into()),
    );
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_secs(1),
    )
    .await;
    assert_eq!(committed, 0);
    assert_eq!(h.load(run_locked).await.control, RunControl::Running);

    // Once lock clears, the next tick observes and updates the run.
    observer.set_snapshot(&locked_repo, HEAD_C, "clean", &[]);
    let committed = drift_pass(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        None,
        &mut pending,
        t0 + Duration::from_secs(2),
    )
    .await;
    assert_eq!(committed, 1);
    assert_eq!(
        h.load(run_locked).await.world_state.expect("ws").head_ref,
        HEAD_C
    );
}

#[tokio::test]
async fn pausing_run_mid_debounce_prunes_pending_dirty_entry() {
    let h = Harness::new("prune-paused");
    let repo = PathBuf::from("/tmp/fake-repo-prune-paused");
    let run_id = RunId::from_u128(30);
    h.seed_run(
        run_id,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_A, "dirty-1", &[("src/lib.rs", "d1")]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let mut pending = HashMap::new();
    let t0 = Instant::now();

    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t0,
        )
        .await,
        0
    );
    assert!(pending.contains_key(&repo));

    // Pause the run before DIRTY_DEBOUNCE elapses; next drift_pass must prune
    // the orphaned pending_dirty entry instead of leaving dirty_due stuck true.
    let mut state = h.load(run_id).await;
    let rev = state.revision;
    state.control = RunControl::Paused;
    h.store.replace_state(&state, rev).await.expect("pause run");

    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t0 + Duration::from_secs(3),
        )
        .await,
        0
    );
    assert!(
        pending.is_empty(),
        "orphaned pending_dirty entry must be pruned once repo has no eligible runs"
    );
    assert_eq!(
        next_dirty_delay(
            &pending,
            Duration::from_secs(5),
            t0 + Duration::from_secs(3)
        ),
        Duration::from_secs(5)
    );
}

#[tokio::test]
async fn transient_error_after_debounce_deadline_backs_off_instead_of_spinning() {
    let h = Harness::new("backoff-overdue");
    let repo = PathBuf::from("/tmp/fake-repo-backoff");
    let run_id = RunId::from_u128(31);
    h.seed_run(
        run_id,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_A, "dirty-1", &[("src/lib.rs", "d1")]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let mut pending = HashMap::new();
    let t0 = Instant::now();

    // First sighting arms the 2s debounce window.
    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t0,
        )
        .await,
        0
    );
    assert_eq!(
        next_dirty_delay(&pending, Duration::from_secs(5), t0),
        DIRTY_DEBOUNCE
    );

    // Transient index.lock arrives after DIRTY_DEBOUNCE has elapsed: the retry
    // timestamp must bump forward so the scan loop backs off instead of 1ms spin.
    let t_fail = t0 + Duration::from_millis(2500);
    observer.set_error(
        &repo,
        AppError::Storage(
            "git status failed: fatal: Unable to create '.git/index.lock': File exists.".into(),
        ),
    );
    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t_fail,
        )
        .await,
        0
    );
    let (_, bumped_at) = pending.get(&repo).expect("pending entry retained");
    assert_eq!(*bumped_at, t_fail);
    let delay = next_dirty_delay(&pending, Duration::from_secs(5), t_fail);
    assert_eq!(delay, DIRTY_DEBOUNCE, "must back off instead of 1ms spin");
    assert!(delay > Duration::from_millis(1));
    assert_eq!(h.load(run_id).await.control, RunControl::Running);

    // Once the lock clears and the backed-off window elapses, drift commits.
    observer.set_snapshot(&repo, HEAD_A, "dirty-1", &[("src/lib.rs", "d1")]);
    assert_eq!(
        drift_pass(
            &h.store,
            &clock,
            &ids,
            &h.agent,
            &h.actor,
            &observer_dyn,
            None,
            &mut pending,
            t_fail + DIRTY_DEBOUNCE,
        )
        .await,
        1
    );
    assert!(pending.is_empty());
    assert_eq!(
        h.load(run_id)
            .await
            .world_state
            .expect("ws")
            .dirty_fingerprint,
        "dirty-1"
    );
}

#[tokio::test]
async fn drift_pass_with_sync_advances_sync_queue_on_auto_restart_head_change() {
    use central_application::ports::workspace::{
        AutoIntegrationReport, AutoIntegrationRequest, CandidateRef, IntegrationCandidate,
        IntegrationRequest, PromoteRequest, PromotionReceipt, SnapshotRequest, WorkspaceManager,
        WorkspaceRef, WorkspaceRequest,
    };
    use central_application::ports::{SyncIntake, UserSyncIntent};
    use central_domain::DriftPolicy;
    use central_server::scan::drift_pass_with_sync;

    struct FakeWs {
        latest: Mutex<Option<String>>,
    }
    #[async_trait]
    impl WorkspaceManager for FakeWs {
        async fn snapshot(
            &self,
            _req: SnapshotRequest,
        ) -> Result<central_application::ports::workspace::InputSnapshot, AppError> {
            unimplemented!()
        }
        async fn create(&self, _req: WorkspaceRequest) -> Result<WorkspaceRef, AppError> {
            unimplemented!()
        }
        async fn seal(&self, _ws: &WorkspaceRef) -> Result<CandidateRef, AppError> {
            unimplemented!()
        }
        async fn verify_seal(&self, _c: &CandidateRef) -> Result<(), AppError> {
            Ok(())
        }
        async fn prepare_integration(
            &self,
            _req: IntegrationRequest,
        ) -> Result<IntegrationCandidate, AppError> {
            unimplemented!()
        }
        async fn promote(&self, _req: PromoteRequest) -> Result<PromotionReceipt, AppError> {
            unimplemented!()
        }
        async fn recover_promotion(
            &self,
            _run: RunId,
            _ref_name: &str,
        ) -> Result<PromotionReceipt, AppError> {
            unimplemented!()
        }
        async fn auto_integrate(
            &self,
            _req: AutoIntegrationRequest,
        ) -> Result<AutoIntegrationReport, AppError> {
            unimplemented!()
        }
        async fn remove_workspace(&self, _ws: &WorkspaceRef) -> Result<(), AppError> {
            Ok(())
        }
        async fn seal_live(&self, _attempt: AttemptId) -> Result<CandidateRef, AppError> {
            unimplemented!()
        }
        async fn latest_synced_commit(
            &self,
            _run: RunId,
            _repo: &str,
        ) -> Result<Option<String>, AppError> {
            Ok(self.latest.lock().unwrap().clone())
        }
        async fn live_workspace_ref(
            &self,
            _attempt: AttemptId,
        ) -> Result<Option<WorkspaceRef>, AppError> {
            Ok(None)
        }
    }

    struct RecordingSyncIntake {
        queued: Mutex<Vec<(RunId, String, String)>>,
    }
    #[async_trait]
    impl SyncIntake for RecordingSyncIntake {
        async fn queue_user_commit(
            &self,
            run: RunId,
            repository: &str,
            commit: &str,
        ) -> Result<UserSyncIntent, AppError> {
            self.queued
                .lock()
                .unwrap()
                .push((run, repository.to_string(), commit.to_string()));
            Ok(UserSyncIntent {
                run,
                commit: commit.to_string(),
                repository: repository.to_string(),
                dirty_fingerprint: "clean".to_string(),
            })
        }
    }

    let h = Harness::new("auto-restart-head-sync");
    let repo = temp_dir("auto-restart-head-sync-repo");
    let run_id = RunId::from_u128(32);
    h.seed_run(
        run_id,
        &repo,
        RunControl::Running,
        TaskStatus::Running,
        Some(AttemptStatus::Running),
        HEAD_A,
        "clean",
    )
    .await;

    // Enable auto_cancel_on_stale = true.
    let runtime = central_application::Runtime::new(
        Arc::clone(&h.store),
        Arc::clone(&h.clock) as Arc<dyn Clock>,
        Arc::clone(&h.ids) as Arc<dyn IdSource>,
        Arc::clone(&h.agent),
        run_id,
    )
    .with_system_actor(h.actor.id);
    runtime
        .execute(
            h.actor.clone(),
            CommandEnvelope {
                id: h.ids.next_command_id(),
                expected_revision: None,
                command: Command::SetDriftPolicy {
                    policy: DriftPolicy {
                        auto_cancel_on_stale: true,
                        max_auto_restarts_per_task: 2,
                        global_config_patterns: Vec::new(),
                    },
                },
            },
        )
        .await
        .expect("set drift policy");

    // Seed base AttemptValidityRecord matching what StartDispatch writes in production.
    let attempt_id = AttemptId::from_u128(100 + run_id.0.as_u128());
    let mut loaded = h.load(run_id).await;
    let base_world = loaded.world_state.clone().expect("base world_state");
    loaded.attempt_validity.insert(
        attempt_id,
        central_domain::AttemptValidityRecord {
            base_world,
            footprint: central_domain::ResourceFootprint {
                declared_scope: vec!["src/head.rs".to_string()],
                observed_paths: BTreeSet::from(["src/head.rs".to_string()]),
            },
            validity: central_domain::ExecutionValidity::Valid,
            auto_cancel_requested: false,
        },
    );
    let rev = loaded.revision;
    h.store
        .replace_state(&loaded, rev)
        .await
        .expect("seed attempt validity");

    let observer = Arc::new(FakeWorldObserver::new());
    observer.set_snapshot(&repo, HEAD_B, "clean", &[]);
    let observer_dyn: Arc<dyn WorldObserver> = Arc::clone(&observer) as Arc<dyn WorldObserver>;
    let clock: Arc<dyn Clock> = Arc::clone(&h.clock) as Arc<dyn Clock>;
    let ids: Arc<dyn IdSource> = Arc::clone(&h.ids) as Arc<dyn IdSource>;
    let ws: Arc<dyn WorkspaceManager> = Arc::new(FakeWs {
        latest: Mutex::new(Some(HEAD_A.to_string())),
    });
    let intake_impl = Arc::new(RecordingSyncIntake {
        queued: Mutex::new(Vec::new()),
    });
    let intake: Arc<dyn SyncIntake> = Arc::clone(&intake_impl) as Arc<dyn SyncIntake>;
    let mut pending = HashMap::new();

    let committed = drift_pass_with_sync(
        &h.store,
        &clock,
        &ids,
        &h.agent,
        &h.actor,
        &observer_dyn,
        Some(&ws),
        Some(&intake),
        &mut pending,
        Instant::now(),
    )
    .await;
    assert_eq!(committed, 1);
    let queued = intake_impl.queued.lock().unwrap().clone();
    assert_eq!(
        queued,
        vec![(run_id, repo.to_string_lossy().into_owned(), HEAD_B.to_string())],
        "auto-restart must queue observed HEAD_B for sync"
    );
}
