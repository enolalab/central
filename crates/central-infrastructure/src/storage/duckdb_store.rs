//! DuckDB-backed `Store`. A single dedicated blocking writer thread owns
//! the connection and receives work over a bounded Tokio channel; callers
//! await only the channel reply, so no transaction is held across an
//! await point. A second process opening the same file is rejected by
//! DuckDB's own file lock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use async_trait::async_trait;
use central_application::contracts::{AppError, CommitBatch, OutboxIntent, OutboxStatus, Receipt};
use central_application::ports::Store;
use central_domain::{ActorId, CommandId, Event, IntentId, RunId, RunState};
use duckdb::{Config, Connection};
use tokio::sync::{mpsc, oneshot};

#[cfg(feature = "test-support")]
use super::writer::FailPoint;
use super::writer::{self, SharedFailPoint};

pub const SCHEMA_VERSION: i64 = 2;
const MIGRATION_SQL: &str = include_str!("migrations/001_runtime.sql");
// P4 public API tables (migration 002). 001 is never reinterpreted:
// this batch only adds tables, and version gating below applies it to
// upgraded P1-P3 databases exactly once.
const MIGRATION_002_SQL: &str = include_str!("migrations/002_public_api.sql");
const CHANNEL_CAPACITY: usize = 64;
const DEFAULT_DUCKDB_THREADS: i64 = 1;
const MAX_DUCKDB_THREADS: i64 = 8;
const DEFAULT_DUCKDB_MEMORY_LIMIT: &str = "256MB";
const DEFAULT_DUCKDB_CHECKPOINT_THRESHOLD: &str = "16MB";

fn duckdb_config() -> Result<Config, AppError> {
    let threads = std::env::var("CENTRAL_DUCKDB_THREADS")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, MAX_DUCKDB_THREADS))
        .unwrap_or(DEFAULT_DUCKDB_THREADS);
    let memory_limit = std::env::var("CENTRAL_DUCKDB_MEMORY_LIMIT")
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_DUCKDB_MEMORY_LIMIT.to_string());
    Config::default()
        .threads(threads)
        .and_then(|cfg| cfg.max_memory(&memory_limit))
        .and_then(|cfg| cfg.with("checkpoint_threshold", DEFAULT_DUCKDB_CHECKPOINT_THRESHOLD))
        .map_err(writer::storage_error)
}

type Reply<T> = oneshot::Sender<Result<T, AppError>>;

enum WriterMessage {
    Load {
        id: RunId,
        reply: Reply<Option<RunState>>,
    },
    Receipt {
        actor: ActorId,
        id: CommandId,
        reply: Reply<Option<Receipt>>,
    },
    Commit {
        batch: Box<CommitBatch>,
        reply: Reply<Receipt>,
    },
    Pending {
        id: RunId,
        reply: Reply<Vec<OutboxIntent>>,
    },
    Events {
        id: RunId,
        reply: Reply<Vec<Event>>,
    },
    MarkOutbox {
        id: IntentId,
        status: OutboxStatus,
        reply: Reply<()>,
    },
    ListRuns {
        reply: Reply<Vec<RunId>>,
    },
    Outbox {
        id: RunId,
        reply: Reply<Vec<OutboxIntent>>,
    },
    TransitionOutbox {
        id: IntentId,
        expected: OutboxStatus,
        next: OutboxStatus,
        reply: Reply<bool>,
    },
    ReplaceState {
        state: Box<RunState>,
        expected_revision: central_domain::Revision,
        reply: Reply<()>,
    },
    SnapshotWithCursor {
        id: RunId,
        reply: Reply<Option<central_application::ports::store::SnapshotWithCursor>>,
    },
    EventsAfter {
        id: RunId,
        after: u64,
        limit: u32,
        reply: Reply<Vec<central_application::ports::store::SequencedEvent>>,
    },
    CreateClient {
        record: Box<central_application::ports::store::ClientRecord>,
        reply: Reply<()>,
    },
    ListClients {
        reply: Reply<Vec<central_application::ports::store::ClientRecord>>,
    },
    GetClient {
        client_id: String,
        reply: Reply<Option<central_application::ports::store::ClientRecord>>,
    },
    RevokeClient {
        client_id: String,
        reply: Reply<bool>,
    },
    AppendChat {
        id: RunId,
        author: String,
        body: String,
        at: central_domain::Timestamp,
        reply: Reply<central_application::ports::store::ChatMessage>,
    },
    ChatAfter {
        id: RunId,
        after: u64,
        limit: u32,
        reply: Reply<Vec<central_application::ports::store::ChatMessage>>,
    },
    PutProfile {
        record: Box<central_application::ports::store::UserProfileRecord>,
        reply: Reply<()>,
    },
    GetProfile {
        profile_id: String,
        reply: Reply<Option<central_application::ports::store::UserProfileRecord>>,
    },
    ListProfiles {
        reply: Reply<Vec<central_application::ports::store::UserProfileRecord>>,
    },
    #[cfg(feature = "test-support")]
    RuntimeLimits {
        reply: Reply<(i64, String)>,
    },
}

pub struct DuckDbStore {
    sender: Option<mpsc::Sender<WriterMessage>>,
    // Read only by the test-support failure injector; the writer thread
    // holds its own clone either way.
    #[allow(dead_code)]
    fail_point: SharedFailPoint,
    writer_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for DuckDbStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DuckDbStore")
            .field("writer_running", &self.writer_thread.is_some())
            .finish_non_exhaustive()
    }
}

impl DuckDbStore {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        let (sender, receiver) = mpsc::channel(CHANNEL_CAPACITY);
        let (init_sender, init_receiver) = std::sync::mpsc::sync_channel::<Result<(), AppError>>(1);
        let fail_point: SharedFailPoint = Arc::new(Mutex::new(None));
        let thread_fail_point = fail_point.clone();
        let owned_path: PathBuf = path.to_path_buf();
        let writer_thread = std::thread::spawn(move || {
            writer_loop(owned_path, receiver, init_sender, thread_fail_point);
        });

        match init_receiver.recv() {
            Ok(Ok(())) => Ok(Self {
                sender: Some(sender),
                fail_point,
                writer_thread: Some(writer_thread),
            }),
            Ok(Err(error)) => {
                let _ = writer_thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = writer_thread.join();
                Err(AppError::Storage(
                    "storage writer exited during open".to_string(),
                ))
            }
        }
    }

    /// Test support: make the next commit fail at the given statement and
    /// roll back. One-shot; consumed when it fires. Gated behind the
    /// `test-support` feature so production code (the daemon) cannot
    /// reach failure injection at all.
    #[cfg(feature = "test-support")]
    pub fn inject_commit_failure(&self, point: FailPoint) {
        if let Ok(mut guard) = self.fail_point.lock() {
            *guard = Some(point);
        }
    }

    /// Test support: read the active DuckDB thread and memory limits from the
    /// live writer connection.
    #[cfg(feature = "test-support")]
    pub async fn runtime_limits(&self) -> Result<(i64, String), AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::RuntimeLimits { reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    /// All events persisted for a run, in sequence order.
    pub async fn events(&self, id: RunId) -> Result<Vec<Event>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Events { id, reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    /// Raw status write kept for store-level tests and repairs.
    /// Dispatch and recovery code must NOT use this primitive: they go
    /// through the guarded `Store::transition_outbox`, which only
    /// allows evidence-based transitions.
    pub async fn mark_outbox_status(
        &self,
        id: IntentId,
        status: OutboxStatus,
    ) -> Result<(), AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::MarkOutbox { id, status, reply })
            .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn send(&self, message: WriterMessage) -> Result<(), AppError> {
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| AppError::Storage("storage writer is closed".to_string()))?;
        sender
            .send(message)
            .await
            .map_err(|_| AppError::Storage("storage writer unavailable".to_string()))
    }
}

impl Drop for DuckDbStore {
    fn drop(&mut self) {
        // Closing the channel ends the writer loop; joining guarantees the
        // DuckDB file lock is released before a reopen in the same process.
        self.sender.take();
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

fn writer_loop(
    path: PathBuf,
    mut receiver: mpsc::Receiver<WriterMessage>,
    init: std::sync::mpsc::SyncSender<Result<(), AppError>>,
    fail_point: SharedFailPoint,
) {
    let config = match duckdb_config() {
        Ok(config) => config,
        Err(error) => {
            let _ = init.send(Err(error));
            return;
        }
    };
    let mut conn = match Connection::open_with_flags(&path, config) {
        Ok(conn) => conn,
        Err(error) => {
            let _ = init.send(Err(writer::storage_error(error)));
            return;
        }
    };
    if let Err(error) = initialize_schema(&conn) {
        let _ = init.send(Err(error));
        return;
    }
    if init.send(Ok(())).is_err() {
        return;
    }

    while let Some(message) = receiver.blocking_recv() {
        match message {
            WriterMessage::Load { id, reply } => {
                let _ = reply.send(writer::load(&conn, id));
            }
            WriterMessage::Receipt { actor, id, reply } => {
                let _ = reply.send(writer::receipt(&conn, actor, id));
            }
            WriterMessage::Commit { batch, reply } => {
                let _ = reply.send(writer::commit(&mut conn, &batch, &fail_point));
            }
            WriterMessage::Pending { id, reply } => {
                let _ = reply.send(writer::pending(&conn, id));
            }
            WriterMessage::Events { id, reply } => {
                let _ = reply.send(writer::events(&conn, id));
            }
            WriterMessage::MarkOutbox { id, status, reply } => {
                let _ = reply.send(writer::mark_outbox_status(&conn, id, status));
            }
            WriterMessage::ListRuns { reply } => {
                let _ = reply.send(writer::list_run_ids(&conn));
            }
            WriterMessage::Outbox { id, reply } => {
                let _ = reply.send(writer::outbox(&conn, id));
            }
            WriterMessage::TransitionOutbox {
                id,
                expected,
                next,
                reply,
            } => {
                let _ = reply.send(writer::transition_outbox(&conn, id, expected, next));
            }
            WriterMessage::ReplaceState {
                state,
                expected_revision,
                reply,
            } => {
                let _ = reply.send(writer::replace_state(&conn, &state, expected_revision));
            }
            WriterMessage::SnapshotWithCursor { id, reply } => {
                let _ = reply.send(writer::snapshot_with_cursor(&conn, id));
            }
            WriterMessage::EventsAfter {
                id,
                after,
                limit,
                reply,
            } => {
                let _ = reply.send(writer::events_after(&conn, id, after, limit));
            }
            WriterMessage::CreateClient { record, reply } => {
                let _ = reply.send(writer::create_client(&conn, &record));
            }
            WriterMessage::ListClients { reply } => {
                let _ = reply.send(writer::list_clients(&conn));
            }
            WriterMessage::GetClient { client_id, reply } => {
                let _ = reply.send(writer::get_client(&conn, &client_id));
            }
            WriterMessage::RevokeClient { client_id, reply } => {
                let _ = reply.send(writer::revoke_client(&conn, &client_id));
            }
            WriterMessage::AppendChat {
                id,
                author,
                body,
                at,
                reply,
            } => {
                let _ = reply.send(writer::append_chat(&conn, id, &author, &body, at));
            }
            WriterMessage::ChatAfter {
                id,
                after,
                limit,
                reply,
            } => {
                let _ = reply.send(writer::chat_after(&conn, id, after, limit));
            }
            WriterMessage::PutProfile { record, reply } => {
                let _ = reply.send(writer::put_profile(&conn, &record));
            }
            WriterMessage::GetProfile { profile_id, reply } => {
                let _ = reply.send(writer::get_profile(&conn, &profile_id));
            }
            WriterMessage::ListProfiles { reply } => {
                let _ = reply.send(writer::list_profiles(&conn));
            }
            #[cfg(feature = "test-support")]
            WriterMessage::RuntimeLimits { reply } => {
                let result = conn
                    .query_row(
                        "SELECT CAST(current_setting('threads') AS BIGINT), \
                         CAST(current_setting('memory_limit') AS VARCHAR)",
                        [],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                    )
                    .map_err(writer::storage_error);
                let _ = reply.send(result);
            }
        }
    }
    // Flush WAL into the main database file on graceful shutdown so the WAL
    // never grows unbounded across restarts.
    let _ = conn.execute_batch("CHECKPOINT;");
}

fn initialize_schema(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (version BIGINT PRIMARY KEY)")
        .map_err(writer::storage_error)?;
    let mut stmt = conn
        .prepare("SELECT COALESCE(MAX(version), 0) FROM schema_migrations")
        .map_err(writer::storage_error)?;
    let version: i64 = stmt
        .query_row([], |row| row.get(0))
        .map_err(writer::storage_error)?;
    // Fail closed on a schema this build does not understand: never reset,
    // migrate down or drop an existing database.
    if version > SCHEMA_VERSION {
        return Err(AppError::Storage(format!(
            "unsupported schema version {version} (supported {SCHEMA_VERSION})"
        )));
    }
    conn.execute_batch(MIGRATION_SQL)
        .map_err(writer::storage_error)?;
    if version < 2 {
        conn.execute_batch(MIGRATION_002_SQL)
            .map_err(writer::storage_error)?;
        if version == 0 {
            conn.execute(
                "INSERT INTO schema_migrations (version) VALUES (?)",
                duckdb::params![SCHEMA_VERSION],
            )
            .map_err(writer::storage_error)?;
        } else {
            conn.execute(
                "UPDATE schema_migrations SET version = ?",
                duckdb::params![SCHEMA_VERSION],
            )
            .map_err(writer::storage_error)?;
        }
    }
    Ok(())
}

#[async_trait]
impl Store for DuckDbStore {
    async fn load(&self, id: RunId) -> Result<Option<RunState>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Load { id, reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn receipt(&self, actor: ActorId, id: CommandId) -> Result<Option<Receipt>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Receipt { actor, id, reply })
            .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn commit(&self, batch: CommitBatch) -> Result<Receipt, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Commit {
            batch: Box::new(batch),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn pending(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Pending { id, reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn list_run_ids(&self) -> Result<Vec<RunId>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::ListRuns { reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn outbox(&self, id: RunId) -> Result<Vec<OutboxIntent>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::Outbox { id, reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn transition_outbox(
        &self,
        id: IntentId,
        expected: OutboxStatus,
        next: OutboxStatus,
    ) -> Result<bool, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::TransitionOutbox {
            id,
            expected,
            next,
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn events(&self, id: RunId) -> Result<Vec<Event>, AppError> {
        // Delegate to the inherent method (inherent resolution wins).
        DuckDbStore::events(self, id).await
    }

    async fn replace_state(
        &self,
        state: &RunState,
        expected_revision: central_domain::Revision,
    ) -> Result<(), AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::ReplaceState {
            state: Box::new(state.clone()),
            expected_revision,
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn snapshot_with_cursor(
        &self,
        id: RunId,
    ) -> Result<Option<central_application::ports::store::SnapshotWithCursor>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::SnapshotWithCursor { id, reply })
            .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn events_after(
        &self,
        id: RunId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<central_application::ports::store::SequencedEvent>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::EventsAfter {
            id,
            after,
            limit,
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn create_client(
        &self,
        record: &central_application::ports::store::ClientRecord,
    ) -> Result<(), AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::CreateClient {
            record: Box::new(record.clone()),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn list_clients(
        &self,
    ) -> Result<Vec<central_application::ports::store::ClientRecord>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::ListClients { reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn get_client(
        &self,
        client_id: &str,
    ) -> Result<Option<central_application::ports::store::ClientRecord>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::GetClient {
            client_id: client_id.to_string(),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn revoke_client(&self, client_id: &str) -> Result<bool, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::RevokeClient {
            client_id: client_id.to_string(),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn append_chat(
        &self,
        run_id: RunId,
        author: &str,
        body: &str,
        at: central_domain::Timestamp,
    ) -> Result<central_application::ports::store::ChatMessage, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::AppendChat {
            id: run_id,
            author: author.to_string(),
            body: body.to_string(),
            at,
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn chat_after(
        &self,
        run_id: RunId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<central_application::ports::store::ChatMessage>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::ChatAfter {
            id: run_id,
            after,
            limit,
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn put_profile(
        &self,
        record: &central_application::ports::store::UserProfileRecord,
    ) -> Result<(), AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::PutProfile {
            record: Box::new(record.clone()),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn get_profile(
        &self,
        profile_id: &str,
    ) -> Result<Option<central_application::ports::store::UserProfileRecord>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::GetProfile {
            profile_id: profile_id.to_string(),
            reply,
        })
        .await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }

    async fn list_profiles(
        &self,
    ) -> Result<Vec<central_application::ports::store::UserProfileRecord>, AppError> {
        let (reply, wait) = oneshot::channel();
        self.send(WriterMessage::ListProfiles { reply }).await?;
        wait.await
            .map_err(|_| AppError::Storage("storage writer dropped its reply".to_string()))?
    }
}
