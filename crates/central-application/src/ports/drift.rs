//! External-world observation port for execution validity and drift detection.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use central_domain::{ApplyProbeSummary, Timestamp, WorldSnapshot};

use crate::contracts::AppError;

/// Observed repository world snapshot paired with per-file dirty digests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedWorld {
    pub snapshot: WorldSnapshot,
    pub dirty_digests: BTreeMap<String, String>,
}

/// Result of probing whether a candidate commit applies cleanly on `target_head`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyProbe {
    Clean { merged_tree: String },
    Conflict { paths: Vec<String> },
    Unavailable { reason: String },
}

impl ApplyProbe {
    pub fn to_summary(&self) -> ApplyProbeSummary {
        match self {
            Self::Clean { merged_tree } => ApplyProbeSummary::Clean {
                merged_tree: merged_tree.clone(),
            },
            Self::Conflict { paths } => ApplyProbeSummary::Conflict {
                paths: paths.clone(),
            },
            Self::Unavailable { reason } => ApplyProbeSummary::Unavailable {
                reason: reason.clone(),
            },
        }
    }
}

/// Read-only (plus isolated object/temp-worktree materialization) observer over
/// a repository and its detached worker worktrees. Never touches the user's
/// working tree or moves `good_ref`.
#[async_trait]
pub trait WorldObserver: Send + Sync {
    /// Observe the repository's current HEAD ref, dirty fingerprint, and
    /// per-file dirty digests.
    async fn observe_snapshot(
        &self,
        repo_root: &Path,
        now: Timestamp,
    ) -> Result<ObservedWorld, AppError>;

    /// Compute the normalized set of repository-relative paths changed between
    /// `(from_head, from_dirty)` and `(to_head, to_dirty)`.
    async fn diff_paths(
        &self,
        repo_root: &Path,
        from_head: &str,
        to_head: &str,
        from_dirty: &BTreeMap<String, String>,
        to_dirty: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, AppError>;

    /// List normalized repository-relative paths touched inside an attempt's
    /// detached worktree relative to `base_commit` (committed + dirty/untracked).
    async fn observed_worktree_paths(
        &self,
        worktree: &Path,
        base_commit: &str,
    ) -> Result<Vec<String>, AppError>;

    /// Probe whether `candidate_commit` (based on `base_commit`) applies cleanly
    /// onto `target_head` without mutating the main worktree.
    async fn probe_clean_apply(
        &self,
        repo_root: &Path,
        base_commit: &str,
        target_head: &str,
        candidate_commit: &str,
    ) -> Result<ApplyProbe, AppError>;

    /// Create an isolated commit object for `merged_tree` parented on
    /// `target_head` without mutating the main worktree or moving any ref.
    async fn materialize_clean_candidate(
        &self,
        repo_root: &Path,
        merged_tree: &str,
        target_head: &str,
    ) -> Result<String, AppError>;

    /// Create an isolated temporary detached worktree checked out at `commit`
    /// for drift reverification checks. Must NOT collide with any live attempt
    /// worktree tracked by `WorkspaceManager`.
    async fn create_temp_detached_worktree(
        &self,
        _repo_root: &Path,
        _commit: &str,
    ) -> Result<PathBuf, AppError> {
        Err(AppError::Capability(
            "temporary detached worktree is not supported by this observer".to_string(),
        ))
    }

    /// Remove a temporary detached worktree previously created by
    /// [`create_temp_detached_worktree`](Self::create_temp_detached_worktree).
    async fn remove_temp_worktree(
        &self,
        _repo_root: &Path,
        _worktree: &Path,
    ) -> Result<(), AppError> {
        Ok(())
    }
}
