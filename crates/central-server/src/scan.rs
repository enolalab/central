//! Daemon scan loop: periodic + on-event scheduler ticks (P3 Task 6,
//! ledger carry-over: T1 delivered pure `should_tick`/`tick`, this wires it
//! into the daemon so the scheduler actually runs in production).
//!
//! The loop rescans every `Running` run on a cadence ([`ScanConfig`] from
//! `CENTRAL_SCAN_MS`, default 5s) and wakes early when an API write lands
//! (via [`scan_notify`]). Each tick is [`Scheduler::tick`]: queue ready
//! work, then dispatch. Parked runs (`AwaitingResume`/`Paused`/stopped)
//! are skipped here — they resume only through an explicit `Resume`
//! command — and dispatch itself rechecks every gate, so a tick can never
//! send for a parked run even if the skip missed.
//!
//! [`scan_notify`]: crate::http::AppState::scan_notify

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use central_application::contracts::AppError;
use central_application::inbox::SecretVault;
use central_application::ports::workspace::WorkspaceManager;
use central_application::ports::{
    AgentGateway, Clock, IdSource, McpBridgeHost, ObservedWorld, Store, SyncIntake, WorldObserver,
};
use central_application::redaction::redact_text;
use central_application::scheduler::{Scheduler, SchedulerConfig};
use central_application::validity::{record_external_change_if_drifted, refresh_attempt_footprint};
use central_application::Runtime;
use central_domain::{
    Actor, Attempt, AttemptId, AttemptStatus, ChangeSource, ContentHash, ResolvedProfile,
    RunControl, RunId, RunState, Task, TaskStatus, Timestamp,
};
use tokio::sync::Notify;

/// Poll cadence for the daemon scan loop, in milliseconds.
pub const DEFAULT_SCAN_MS: u64 = 5_000;

/// Stability window required before committing a `WorkingTreeDirty` drift change.
pub const DIRTY_DEBOUNCE: Duration = Duration::from_secs(2);

/// Profile the scan loop dispatches with under `--fake-agent` only: the
/// deterministic low model the fake harness serves. Production resolves
/// profiles in the dispatcher straight from the store (leader profile,
/// task pin, run worker default, in that order), so a configured-but-
/// missing profile defers while queueing still proceeds — never an
/// invented servable profile.
pub fn dev_profile() -> ResolvedProfile {
    ResolvedProfile {
        id: central_domain::ProfileId::from_u128(1),
        provider: "fake".to_string(),
        model: "fake-model".to_string(),
        effort: "low".to_string(),
        skills: Vec::new(),
        subagents: Vec::new(),
        permissions: Vec::new(),
        fallbacks: Vec::new(),
        hash: ContentHash::from_hex("dev-profile"),
    }
}

#[derive(Clone, Debug)]
pub struct ScanConfig {
    /// Rescan interval. Zero disables the loop (deterministic tests).
    pub interval_ms: u64,
    pub scheduler: SchedulerConfig,
    pub fake_agent: bool,
}

impl ScanConfig {
    /// From the environment: `CENTRAL_SCAN_MS` (default 5000, `0` disables).
    /// A malformed value fails closed to the default, never to spinning.
    pub fn from_env(fake_agent: bool) -> Self {
        let interval_ms = std::env::var("CENTRAL_SCAN_MS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCAN_MS);
        Self {
            interval_ms,
            scheduler: SchedulerConfig::default(),
            fake_agent,
        }
    }

    pub fn disabled(fake_agent: bool) -> Self {
        Self {
            interval_ms: 0,
            scheduler: SchedulerConfig::default(),
            fake_agent,
        }
    }

    pub fn enabled(&self) -> bool {
        self.interval_ms > 0
    }
}

/// Base profile resolver for the scheduler: the fake-agent dev profile
/// in test-support builds, nothing in production. Real resolution —
/// leader reviews through the run's leader profile, pinned tasks
/// through their stored profile, unpinned tasks through the run
/// worker default — happens in the dispatcher straight from the
/// store, so a configured-but-missing profile defers rather than
/// substituting another agent.
fn resolver(fake_agent: bool) -> Arc<central_application::scheduler::ProfileResolver> {
    Arc::new(
        move |_state: &RunState, _task: &Task, _attempt: AttemptId| {
            if fake_agent {
                Some(dev_profile())
            } else {
                None
            }
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn scheduler_for(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    config: &ScanConfig,
    secrets: &Arc<SecretVault>,
    workspace: Option<Arc<dyn WorkspaceManager>>,
    mcp_host: Option<Arc<dyn McpBridgeHost>>,
    world_observer: Option<Arc<dyn WorldObserver>>,
    drift_urgent: Option<Arc<AtomicBool>>,
    scan_notify: Option<Arc<Notify>>,
) -> Result<Scheduler, AppError> {
    let notify_cb = scan_notify.map(|notify| {
        Arc::new(move || notify.notify_one()) as Arc<dyn Fn() + Send + Sync>
    });
    Ok(Scheduler::new(
        Arc::clone(store),
        Arc::clone(clock),
        Arc::clone(ids),
        Arc::clone(agent),
        config.scheduler.clone(),
        resolver(config.fake_agent),
        actor.clone(),
    )?
    .with_secrets(Arc::clone(secrets))
    .with_workspace(workspace)
    .with_mcp_host(mcp_host)
    .with_world_observer(world_observer)
    .with_drift_urgent(drift_urgent)
    .with_scan_notify(notify_cb))
}

fn is_live_worker_attempt(state: &RunState, attempt: &Attempt) -> bool {
    !state.leader_attempts.contains(&attempt.id)
        && matches!(
            attempt.status,
            AttemptStatus::Queued
                | AttemptStatus::Dispatching
                | AttemptStatus::Running
                | AttemptStatus::WaitingForApproval
                | AttemptStatus::WaitingForInput
        )
}

fn is_drift_eligible(state: &RunState) -> bool {
    state.control == RunControl::Running
        && !state.repository.trim().is_empty()
        && (state
            .attempts
            .values()
            .any(|attempt| is_live_worker_attempt(state, attempt))
            || state
                .tasks
                .values()
                .any(|task| task.status == TaskStatus::AwaitingVerification))
}

fn log_drift_error(context: &str, repo: &Path, error: &AppError) {
    let message = redact_text(&error.to_string());
    let lower = message.to_ascii_lowercase();
    let kind = if lower.contains("index.lock") {
        "transient git index.lock"
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "transient timeout"
    } else {
        "error"
    };
    eprintln!(
        "central-server: drift {context} skipped ({kind}) for {}: {message}",
        repo.display()
    );
}

/// Observe external drift across every eligible `Running` run, caching
/// `observe_snapshot` per repository path within this tick and debouncing
/// pure `WorkingTreeDirty` edits until identical for [`DIRTY_DEBOUNCE`].
/// `RepositoryHead` changes and initial baselines commit immediately.
/// Transient `.git/index.lock`, timeout, and IO errors are logged and skipped
/// without failing the run. Returns the number of committed drift records.
#[allow(clippy::too_many_arguments)]
pub async fn drift_pass(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    observer: &Arc<dyn WorldObserver>,
    workspace: Option<&Arc<dyn WorkspaceManager>>,
    pending_dirty: &mut HashMap<PathBuf, (ObservedWorld, Instant)>,
    now_instant: Instant,
) -> usize {
    drift_pass_with_sync(
        store,
        clock,
        ids,
        agent,
        actor,
        observer,
        workspace,
        None,
        pending_dirty,
        now_instant,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn drift_pass_with_sync(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    observer: &Arc<dyn WorldObserver>,
    workspace: Option<&Arc<dyn WorkspaceManager>>,
    sync_intake: Option<&Arc<dyn SyncIntake>>,
    pending_dirty: &mut HashMap<PathBuf, (ObservedWorld, Instant)>,
    now_instant: Instant,
) -> usize {
    let run_ids = match store.list_run_ids().await {
        Ok(ids) => ids,
        Err(error) => {
            let safe = redact_text(&error.to_string());
            eprintln!("central-server: drift scan cannot list runs: {safe}");
            return 0;
        }
    };
    let now = clock.now();
    let mut eligible_repos: HashSet<PathBuf> = HashSet::new();
    let mut observed_cache: HashMap<PathBuf, Option<ObservedWorld>> = HashMap::new();
    let mut repos_dirty_ready: HashMap<PathBuf, bool> = HashMap::new();
    let mut repos_dirty_waiting: HashSet<PathBuf> = HashSet::new();
    let mut committed = 0usize;

    for run_id in run_ids {
        let state = match store.load(run_id).await {
            Ok(Some(state)) => state,
            Ok(None) => continue,
            Err(error) => {
                let safe = redact_text(&error.to_string());
                eprintln!("central-server: drift scan cannot load run {run_id}: {safe}");
                continue;
            }
        };
        if !is_drift_eligible(&state) {
            continue;
        }
        let repo_path = PathBuf::from(&state.repository);
        eligible_repos.insert(repo_path.clone());
        let runtime = Runtime::new(
            Arc::clone(store),
            Arc::clone(clock),
            Arc::clone(ids),
            Arc::clone(agent),
            run_id,
        )
        .with_system_actor(actor.id);

        if let Some(ws) = workspace {
            for attempt in state
                .attempts
                .values()
                .filter(|attempt| is_live_worker_attempt(&state, attempt))
            {
                if let Err(error) =
                    refresh_attempt_footprint(&runtime, observer.as_ref(), ws.as_ref(), attempt.id)
                        .await
                {
                    log_drift_error("footprint refresh", &repo_path, &error);
                }
            }
        }

        if !observed_cache.contains_key(&repo_path) {
            let result = match observer.observe_snapshot(&repo_path, now).await {
                Ok(observed) => Some(observed),
                Err(error) => {
                    bump_overdue_dirty_retry(pending_dirty, &repo_path, now_instant);
                    log_drift_error("observe", &repo_path, &error);
                    None
                }
            };
            observed_cache.insert(repo_path.clone(), result);
        }
        let Some(observed) = observed_cache.get(&repo_path).and_then(Option::as_ref) else {
            continue;
        };

        let source = match state.world_state.as_ref() {
            Some(prev)
                if prev.head_ref == observed.snapshot.head_ref
                    && prev.dirty_fingerprint == observed.snapshot.dirty_fingerprint =>
            {
                continue;
            }
            None => ChangeSource::WorkingTreeDirty,
            Some(prev) if prev.head_ref != observed.snapshot.head_ref => {
                ChangeSource::RepositoryHead
            }
            Some(_) => {
                let ready = *repos_dirty_ready
                    .entry(repo_path.clone())
                    .or_insert_with(|| match pending_dirty.get(&repo_path) {
                        Some((prev_obs, first_seen))
                            if prev_obs.snapshot.head_ref == observed.snapshot.head_ref
                                && prev_obs.snapshot.dirty_fingerprint
                                    == observed.snapshot.dirty_fingerprint =>
                        {
                            if now_instant.saturating_duration_since(*first_seen) >= DIRTY_DEBOUNCE {
                                true
                            } else {
                                repos_dirty_waiting.insert(repo_path.clone());
                                false
                            }
                        }
                        _ => {
                            pending_dirty
                                .insert(repo_path.clone(), (observed.clone(), now_instant));
                            repos_dirty_waiting.insert(repo_path.clone());
                            false
                        }
                    });
                if !ready {
                    continue;
                }
                ChangeSource::WorkingTreeDirty
            }
        };

        match record_external_change_if_drifted(
            &runtime,
            observer.as_ref(),
            &repo_path,
            source.clone(),
            "scan_loop",
            Some(observed),
        )
        .await
        {
            Ok(Some(_)) => {
                committed += 1;
                if source == ChangeSource::RepositoryHead
                    && state.drift_policy.auto_cancel_on_stale
                {
                    if let (Some(ws), Some(intake)) = (workspace, sync_intake) {
                        if let Ok(Some(after)) = store.load(run_id).await {
                            let auto_restart_pending = !after.pending_stale_restarts.is_empty()
                                || after
                                    .attempt_validity
                                    .values()
                                    .any(|rec| rec.auto_cancel_requested);
                            if auto_restart_pending {
                                if let Ok(Some(latest_synced)) =
                                    ws.latest_synced_commit(run_id, &state.repository).await
                                {
                                    if latest_synced != observed.snapshot.head_ref {
                                        if let Err(error) = intake
                                            .queue_user_commit(
                                                run_id,
                                                &state.repository,
                                                &observed.snapshot.head_ref,
                                            )
                                            .await
                                        {
                                            log_drift_error(
                                                "auto-restart HEAD sync",
                                                &repo_path,
                                                &error,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                if source == ChangeSource::WorkingTreeDirty {
                    bump_overdue_dirty_retry(pending_dirty, &repo_path, now_instant);
                    repos_dirty_waiting.insert(repo_path.clone());
                }
                log_drift_error("record change", &repo_path, &error);
            }
        }
    }

    for (repo, maybe_obs) in observed_cache {
        if maybe_obs.is_some() && !repos_dirty_waiting.contains(&repo) {
            pending_dirty.remove(&repo);
        }
    }
    pending_dirty.retain(|repo, _| eligible_repos.contains(repo));
    committed
}

fn bump_overdue_dirty_retry(
    pending_dirty: &mut HashMap<PathBuf, (ObservedWorld, Instant)>,
    repo_path: &Path,
    now_instant: Instant,
) {
    if let Some((_, first_seen)) = pending_dirty.get_mut(repo_path) {
        if now_instant.saturating_duration_since(*first_seen) >= DIRTY_DEBOUNCE {
            *first_seen = now_instant;
        }
    }
}

/// Compute the scan-loop sleep duration, clamping `base_delay` to the earliest
/// pending dirty-debounce deadline without spinning below `1ms`.
pub fn next_dirty_delay(
    pending_dirty: &HashMap<PathBuf, (ObservedWorld, Instant)>,
    base_delay: Duration,
    now: Instant,
) -> Duration {
    let Some(earliest_due) = pending_dirty
        .values()
        .map(|(_, first_seen)| *first_seen + DIRTY_DEBOUNCE)
        .min()
    else {
        return base_delay;
    };
    let remaining = earliest_due.saturating_duration_since(now);
    base_delay.min(remaining.max(Duration::from_millis(1)))
}

/// One scan pass over every known run. Returns `(ticked, sent, unknown)`.
/// A run that is not `Running` is skipped (it resumes only explicitly);
/// a stale cadence entry is skipped via `should_tick`. Failures are
/// per-run: one bad run never stops the scan of the rest.
#[allow(clippy::too_many_arguments)]
pub async fn tick_all(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    config: &ScanConfig,
    secrets: &Arc<SecretVault>,
    workspace: Option<Arc<dyn WorkspaceManager>>,
    last_tick: &mut HashMap<RunId, Timestamp>,
) -> (usize, usize, usize) {
    let mut pending_dirty = HashMap::new();
    let (ticked, sent, unknown, _) = tick_pass(
        store,
        clock,
        ids,
        agent,
        actor,
        config,
        secrets,
        workspace,
        None,
        None,
        None,
        None,
        None,
        &mut pending_dirty,
        last_tick,
    )
    .await;
    (ticked, sent, unknown)
}

#[allow(clippy::too_many_arguments)]
pub async fn tick_all_with_drift(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    config: &ScanConfig,
    secrets: &Arc<SecretVault>,
    workspace: Option<Arc<dyn WorkspaceManager>>,
    world_observer: Option<Arc<dyn WorldObserver>>,
    drift_urgent: Option<Arc<AtomicBool>>,
    scan_notify: Option<Arc<Notify>>,
    pending_dirty: &mut HashMap<PathBuf, (ObservedWorld, Instant)>,
    last_tick: &mut HashMap<RunId, Timestamp>,
) -> (usize, usize, usize) {
    let (ticked, sent, unknown, _) = tick_pass(
        store,
        clock,
        ids,
        agent,
        actor,
        config,
        secrets,
        workspace,
        None,
        world_observer,
        drift_urgent,
        scan_notify,
        None,
        pending_dirty,
        last_tick,
    )
    .await;
    (ticked, sent, unknown)
}

#[allow(clippy::too_many_arguments)]
async fn tick_pass(
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
    ids: &Arc<dyn IdSource>,
    agent: &Arc<dyn AgentGateway>,
    actor: &Actor,
    config: &ScanConfig,
    secrets: &Arc<SecretVault>,
    workspace: Option<Arc<dyn WorkspaceManager>>,
    mcp_host: Option<Arc<dyn McpBridgeHost>>,
    world_observer: Option<Arc<dyn WorldObserver>>,
    drift_urgent: Option<Arc<AtomicBool>>,
    scan_notify: Option<Arc<Notify>>,
    sync_intake: Option<&Arc<dyn SyncIntake>>,
    pending_dirty: &mut HashMap<PathBuf, (ObservedWorld, Instant)>,
    last_tick: &mut HashMap<RunId, Timestamp>,
) -> (usize, usize, usize, bool) {
    let scheduler = match scheduler_for(
        store,
        clock,
        ids,
        agent,
        actor,
        config,
        secrets,
        workspace.clone(),
        mcp_host,
        world_observer.clone(),
        drift_urgent.clone(),
        scan_notify,
    ) {
        Ok(scheduler) => scheduler,
        Err(error) => {
            eprintln!("central-server: scan scheduler unavailable: {error}");
            return (0, 0, 0, false);
        }
    };
    let now = clock.now();
    let now_instant = Instant::now();
    let run_ids = match store.list_run_ids().await {
        Ok(ids) => ids,
        Err(error) => {
            eprintln!("central-server: scan cannot list runs: {error}");
            return (0, 0, 0, false);
        }
    };
    let mut running_runs: Vec<(RunId, RunState)> = Vec::new();
    for run_id in run_ids {
        let state = match store.load(run_id).await {
            Ok(Some(state)) => state,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("central-server: scan cannot load run {run_id}: {error}");
                continue;
            }
        };
        if state.control == RunControl::Running {
            running_runs.push((run_id, state));
        }
    }

    let urgent = drift_urgent
        .as_ref()
        .is_some_and(|flag| flag.swap(false, Ordering::AcqRel));
    let dirty_due = pending_dirty
        .values()
        .any(|(_, first_seen)| now_instant.saturating_duration_since(*first_seen) >= DIRTY_DEBOUNCE);
    let any_due = running_runs.iter().any(|(run_id, _)| {
        let last = last_tick.get(run_id).copied().unwrap_or(Timestamp(0));
        scheduler.should_tick(last, now)
    });
    if let Some(observer) = &world_observer {
        if urgent || dirty_due || any_due {
            drift_pass_with_sync(
                store,
                clock,
                ids,
                agent,
                actor,
                observer,
                workspace.as_ref(),
                sync_intake,
                pending_dirty,
                now_instant,
            )
            .await;
        }
    }

    let mut ticked = 0;
    let mut sent = 0;
    let mut unknown = 0;
    let mut streaming = false;
    for (run_id, state) in running_runs {
        let last = last_tick.get(&run_id).copied().unwrap_or(Timestamp(0));
        let discussion = state
            .leader_discussion
            .last()
            .and_then(|turn| state.attempts.get(&turn.attempt));
        let fresh_discussion = discussion.is_some_and(|attempt| {
            attempt.status == AttemptStatus::Queued && attempt.created_at > last
        });
        let live_discussion =
            discussion.is_some_and(|attempt| attempt.status == AttemptStatus::Running);
        streaming |= live_discussion || fresh_discussion;
        if !fresh_discussion && !scheduler.should_tick(last, now) {
            if live_discussion {
                scheduler.observe_leader_preview(run_id).await;
            }
            continue;
        }
        match scheduler.tick(run_id).await {
            Ok(report) => {
                ticked += 1;
                sent += report.sent;
                unknown += report.unknown;
                last_tick.insert(run_id, now);
            }
            Err(error) => {
                eprintln!("central-server: scan tick for run {run_id} failed: {error}");
            }
        }
    }
    (ticked, sent, unknown, streaming)
}

/// Spawn the background scan loop. The loop wakes on the interval or on
/// [`Notify`] (API writes), scans, then sleeps again. Scan errors are
/// logged to stderr; the loop never takes the daemon down.
#[allow(clippy::too_many_arguments)]
pub fn spawn_scan_loop(
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    agent: Arc<dyn AgentGateway>,
    actor: Actor,
    config: ScanConfig,
    notify: Arc<Notify>,
    secrets: Arc<SecretVault>,
    workspace: Option<Arc<dyn WorkspaceManager>>,
    mcp_host: Option<Arc<dyn McpBridgeHost>>,
    world_observer: Option<Arc<dyn WorldObserver>>,
    drift_urgent: Option<Arc<AtomicBool>>,
    sync_intake: Option<Arc<dyn SyncIntake>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_tick: HashMap<RunId, Timestamp> = HashMap::new();
        let mut pending_dirty: HashMap<PathBuf, (ObservedWorld, Instant)> = HashMap::new();
        let interval = Duration::from_millis(config.interval_ms.max(1));
        let mut streaming = false;
        loop {
            let base_delay = if streaming {
                interval.min(Duration::from_millis(350))
            } else {
                interval
            };
            let delay = next_dirty_delay(&pending_dirty, base_delay, Instant::now());
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = notify.notified() => {}
            }
            let (_, _, _, active) = tick_pass(
                &store,
                &clock,
                &ids,
                &agent,
                &actor,
                &config,
                &secrets,
                workspace.clone(),
                mcp_host.clone(),
                world_observer.clone(),
                drift_urgent.clone(),
                Some(Arc::clone(&notify)),
                sync_intake.as_ref(),
                &mut pending_dirty,
                &mut last_tick,
            )
            .await;
            streaming = active;
        }
    })
}
