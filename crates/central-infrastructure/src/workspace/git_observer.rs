//! Read-only (plus isolated object/temp-worktree materialization) Git adapter
//! for [`WorldObserver`]. Never touches the user's main working tree, never
//! moves `good_ref`, and runs every git invocation argv-only with an owned
//! empty hooks directory via [`Git`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use central_application::contracts::AppError;
use central_application::ports::{ApplyProbe, ObservedWorld, WorldObserver};
use central_domain::{normalize_path, Timestamp, WorldRevision, WorldSnapshot};
use sha2::{Digest, Sha256};

use super::git::Git;
use super::paths;

/// Cap for hashing individual dirty/untracked files (4 MiB). Larger files and
/// non-regular filesystem entries fall back to metadata-only digests.
const MAX_HASH_BYTES: u64 = 4 * 1024 * 1024;
const TEMP_WORKTREE_PREFIX: &str = "central-drift-wt-";
const TEMP_WORKTREE_LEAF: &str = "wt";

/// Strictly validate a full Git object ID (40-char SHA-1 or 64-char SHA-256 hex).
/// Rejects empty strings, leading `-` flags, short SHAs, whitespace, and non-hex.
pub fn validate_git_oid(raw: &str) -> Result<(), AppError> {
    if raw.is_empty()
        || raw.starts_with('-')
        || (raw.len() != 40 && raw.len() != 64)
        || !raw.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(AppError::Validation(
            "invalid git object id: expected 40 or 64 ASCII hex characters".to_string(),
        ));
    }
    Ok(())
}

/// Git-backed [`WorldObserver`] built on an owned-empty-hooks [`Git`] handle.
#[derive(Clone, Debug)]
pub struct GitWorldObserver {
    git: Git,
}

impl GitWorldObserver {
    pub fn new(git: Git) -> Self {
        Self { git }
    }
}

struct PorcelainEntry {
    status: String,
    path: String,
    orig_path: Option<String>,
}

fn parse_porcelain_z(bytes: &[u8]) -> Vec<PorcelainEntry> {
    let mut entries = Vec::new();
    let mut parts = bytes.split(|&b| b == 0);
    while let Some(part) = parts.next() {
        // Porcelain v1 entries are `XY <path>`; do NOT trim so leading spaces
        // (e.g. `" M file"`) remain intact.
        if part.len() < 4 || part[2] != b' ' {
            continue;
        }
        let status_bytes = &part[..2];
        let status = String::from_utf8_lossy(status_bytes).into_owned();
        let path = String::from_utf8_lossy(&part[3..]).into_owned();
        let is_rename_or_copy =
            matches!(status_bytes[0], b'R' | b'C') || matches!(status_bytes[1], b'R' | b'C');
        let orig_path = if is_rename_or_copy {
            parts
                .next()
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).into_owned())
        } else {
            None
        };
        entries.push(PorcelainEntry {
            status,
            path,
            orig_path,
        });
    }
    entries
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn metadata_mtime_ns(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn digest_worktree_entry(canonical_repo: &Path, status: &str, rel_path: &str) -> String {
    // Validate containment BEFORE touching `symlink_metadata` so escaping
    // symlinks or traversal paths are never probed on the host filesystem.
    let Ok(full_path) = paths::contained_path(canonical_repo, rel_path) else {
        return format!("{status}:special:escape");
    };
    let meta = match std::fs::symlink_metadata(&full_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return format!("{status}:deleted");
        }
        Err(_) => {
            return format!("{status}:unreadable");
        }
    };
    let len = meta.len();
    let mtime_ns = metadata_mtime_ns(&meta);
    if !meta.file_type().is_file() || len > MAX_HASH_BYTES {
        return format!("{status}:special:{len}:{mtime_ns}");
    }
    let file = match std::fs::File::open(&full_path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return format!("{status}:deleted");
        }
        Err(_) => {
            return format!("{status}:unreadable");
        }
    };
    let mut bytes = Vec::with_capacity(len.min(MAX_HASH_BYTES) as usize);
    if file
        .take(MAX_HASH_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return format!("{status}:unreadable");
    }
    if (bytes.len() as u64) > MAX_HASH_BYTES {
        return format!("{status}:special:{len}:{mtime_ns}");
    }
    format!("{status}:{}", hex_lower(&Sha256::digest(&bytes)))
}

fn fingerprint_dirty_digests(digests: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (path, digest) in digests {
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update((digest.len() as u64).to_le_bytes());
        hasher.update(digest.as_bytes());
    }
    hex_lower(&hasher.finalize())
}

fn is_unborn_head_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("ambiguous argument")
        || lower.contains("unknown revision")
        || lower.contains("needed a single revision")
}

fn is_merge_tree_unsupported(exit_code: i32, stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    exit_code == 129
        || lower.contains("unknown option")
        || lower.contains("unrecognized option")
        || lower.contains("usage: git merge-tree")
        || lower.contains("is not a git command")
}

fn parse_merge_tree_conflicts(stdout: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(stdout);
    let mut paths = BTreeSet::new();
    let mut in_stage_section = true;

    for (idx, line) in text.lines().enumerate() {
        if idx == 0 && !line.starts_with("CONFLICT (") && validate_git_oid(line.trim()).is_ok() {
            continue;
        }
        if in_stage_section {
            if line.is_empty() {
                in_stage_section = false;
                continue;
            }
            if let Some((meta, path)) = line.split_once('\t') {
                let mut fields = meta.split_whitespace();
                let mode = fields.next();
                let oid = fields.next();
                let stage = fields.next();
                if mode.is_some()
                    && oid.is_some_and(|o| validate_git_oid(o).is_ok())
                    && matches!(stage, Some("1" | "2" | "3"))
                    && fields.next().is_none()
                {
                    let norm = normalize_path(path);
                    if !norm.is_empty() {
                        paths.insert(norm);
                    }
                    continue;
                }
            }
            in_stage_section = false;
        }
        if line.starts_with("CONFLICT (") {
            if let Some(pos) = line.find("Merge conflict in ") {
                let raw = &line[pos + "Merge conflict in ".len()..];
                let norm = normalize_path(raw);
                if !norm.is_empty() {
                    paths.insert(norm);
                }
            } else if let Some((_, rest)) = line.split_once("): ") {
                for marker in [" deleted in ", " renamed to ", " renamed from "] {
                    if let Some((raw, _)) = rest.split_once(marker) {
                        let norm = normalize_path(raw);
                        if !norm.is_empty() {
                            paths.insert(norm);
                        }
                        break;
                    }
                }
            }
        }
    }

    paths.into_iter().collect()
}

fn collect_nul_paths(bytes: &[u8], out: &mut BTreeSet<String>) {
    for raw in bytes.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        let norm = normalize_path(&String::from_utf8_lossy(raw));
        if !norm.is_empty() {
            out.insert(norm);
        }
    }
}

#[async_trait]
impl WorldObserver for GitWorldObserver {
    async fn observe_snapshot(
        &self,
        repo_root: &Path,
        now: Timestamp,
    ) -> Result<ObservedWorld, AppError> {
        let canonical_repo = paths::canonical_root(repo_root)?;

        let inside = self
            .git
            .run_raw(&canonical_repo, &["rev-parse", "--is-inside-work-tree"])
            .await?;
        if inside.exit_code != 0 {
            if inside
                .stderr
                .to_ascii_lowercase()
                .contains("not a git repository")
            {
                let empty = BTreeMap::new();
                return Ok(ObservedWorld {
                    snapshot: WorldSnapshot {
                        revision: WorldRevision(0),
                        source_kind: "non_git".to_string(),
                        head_ref: String::new(),
                        dirty_fingerprint: fingerprint_dirty_digests(&empty),
                        dirty_digests: empty.clone(),
                        observed_at: now,
                    },
                    dirty_digests: empty,
                });
            }
            return Err(AppError::Storage(format!(
                "git rev-parse --is-inside-work-tree failed: {}",
                inside.stderr
            )));
        }

        let head_out = self
            .git
            .run_raw(&canonical_repo, &["rev-parse", "HEAD"])
            .await?;
        let head_ref = if head_out.exit_code == 0 {
            String::from_utf8_lossy(&head_out.stdout).trim().to_string()
        } else if is_unborn_head_stderr(&head_out.stderr) {
            String::new()
        } else {
            return Err(AppError::Storage(format!(
                "git rev-parse HEAD failed: {}",
                head_out.stderr
            )));
        };

        let status_out = self
            .git
            .run_raw(
                &canonical_repo,
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
            )
            .await?;
        if status_out.exit_code != 0 {
            return Err(AppError::Storage(format!(
                "git status failed: {}",
                status_out.stderr
            )));
        }

        let entries = parse_porcelain_z(&status_out.stdout);
        let repo_for_digest = canonical_repo.clone();
        let dirty_digests = tokio::task::spawn_blocking(move || {
            let mut digests = BTreeMap::new();
            for entry in entries {
                let rel_path = normalize_path(&entry.path);
                if !rel_path.is_empty() {
                    let digest = digest_worktree_entry(&repo_for_digest, &entry.status, &rel_path);
                    digests.insert(rel_path, digest);
                }
                if let Some(orig) = entry.orig_path {
                    let orig_norm = normalize_path(&orig);
                    if !orig_norm.is_empty() {
                        digests
                            .entry(orig_norm)
                            .or_insert_with(|| format!("{}:renamed_from", entry.status));
                    }
                }
            }
            digests
        })
        .await
        .map_err(|error| AppError::Storage(format!("dirty digest worker failed: {error}")))?;

        let dirty_fingerprint = fingerprint_dirty_digests(&dirty_digests);
        Ok(ObservedWorld {
            snapshot: WorldSnapshot {
                revision: WorldRevision(0),
                source_kind: "git".to_string(),
                head_ref,
                dirty_fingerprint,
                dirty_digests: dirty_digests.clone(),
                observed_at: now,
            },
            dirty_digests,
        })
    }

    async fn diff_paths(
        &self,
        repo_root: &Path,
        from_head: &str,
        to_head: &str,
        from_dirty: &BTreeMap<String, String>,
        to_dirty: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, AppError> {
        if !from_head.is_empty() {
            validate_git_oid(from_head)?;
        }
        if !to_head.is_empty() {
            validate_git_oid(to_head)?;
        }

        let mut paths = BTreeSet::new();
        if from_head != to_head && !from_head.is_empty() && !to_head.is_empty() {
            let canonical_repo = paths::canonical_root(repo_root)?;
            let output = self
                .git
                .run_raw(
                    &canonical_repo,
                    &["diff", "--name-only", "-z", from_head, to_head, "--"],
                )
                .await?;
            if output.exit_code != 0 {
                return Err(AppError::Storage(format!(
                    "git diff --name-only failed: {}",
                    output.stderr
                )));
            }
            collect_nul_paths(&output.stdout, &mut paths);
        }

        for (path, digest) in from_dirty {
            if to_dirty.get(path) != Some(digest) {
                let norm = normalize_path(path);
                if !norm.is_empty() {
                    paths.insert(norm);
                }
            }
        }
        for path in to_dirty.keys() {
            if !from_dirty.contains_key(path) {
                let norm = normalize_path(path);
                if !norm.is_empty() {
                    paths.insert(norm);
                }
            }
        }

        Ok(paths)
    }

    async fn observed_worktree_paths(
        &self,
        worktree: &Path,
        base_commit: &str,
    ) -> Result<Vec<String>, AppError> {
        if !base_commit.is_empty() {
            validate_git_oid(base_commit)?;
        }
        let canonical_wt = paths::canonical_root(worktree)?;
        let mut paths = BTreeSet::new();

        if !base_commit.is_empty() {
            let diff_out = self
                .git
                .run_raw(
                    &canonical_wt,
                    &["diff", "--name-only", "-z", base_commit, "--"],
                )
                .await?;
            if diff_out.exit_code != 0 {
                return Err(AppError::Storage(format!(
                    "git diff --name-only failed: {}",
                    diff_out.stderr
                )));
            }
            collect_nul_paths(&diff_out.stdout, &mut paths);
        }

        let status_out = self
            .git
            .run_raw(
                &canonical_wt,
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
            )
            .await?;
        if status_out.exit_code != 0 {
            return Err(AppError::Storage(format!(
                "git status failed: {}",
                status_out.stderr
            )));
        }
        for entry in parse_porcelain_z(&status_out.stdout) {
            let norm = normalize_path(&entry.path);
            if !norm.is_empty() {
                paths.insert(norm);
            }
            if let Some(orig) = entry.orig_path {
                let orig_norm = normalize_path(&orig);
                if !orig_norm.is_empty() {
                    paths.insert(orig_norm);
                }
            }
        }

        Ok(paths.into_iter().collect())
    }

    async fn probe_clean_apply(
        &self,
        repo_root: &Path,
        base_commit: &str,
        target_head: &str,
        candidate_commit: &str,
    ) -> Result<ApplyProbe, AppError> {
        validate_git_oid(base_commit)?;
        validate_git_oid(target_head)?;
        validate_git_oid(candidate_commit)?;
        let canonical_repo = paths::canonical_root(repo_root)?;

        let merge_base_arg = format!("--merge-base={base_commit}");
        let output = match self
            .git
            .run_raw(
                &canonical_repo,
                &[
                    "merge-tree",
                    "--write-tree",
                    &merge_base_arg,
                    target_head,
                    candidate_commit,
                ],
            )
            .await
        {
            Ok(out) => out,
            Err(_) => {
                return Ok(ApplyProbe::Unavailable {
                    reason: "probe_failed".to_string(),
                });
            }
        };

        if output.exit_code == 0 {
            let merged_tree = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if validate_git_oid(&merged_tree).is_ok() {
                return Ok(ApplyProbe::Clean { merged_tree });
            }
            return Ok(ApplyProbe::Unavailable {
                reason: "probe_failed".to_string(),
            });
        }

        if is_merge_tree_unsupported(output.exit_code, &output.stderr) {
            return Ok(ApplyProbe::Unavailable {
                reason: "git_merge_tree_unsupported".to_string(),
            });
        }

        if output.exit_code == 1 {
            let paths = parse_merge_tree_conflicts(&output.stdout);
            if !paths.is_empty() {
                return Ok(ApplyProbe::Conflict { paths });
            }
        }

        Ok(ApplyProbe::Unavailable {
            reason: "probe_failed".to_string(),
        })
    }

    async fn materialize_clean_candidate(
        &self,
        repo_root: &Path,
        merged_tree: &str,
        target_head: &str,
    ) -> Result<String, AppError> {
        validate_git_oid(merged_tree)?;
        validate_git_oid(target_head)?;
        let canonical_repo = paths::canonical_root(repo_root)?;

        let commit = self
            .git
            .run(
                &canonical_repo,
                &[
                    "-c",
                    "user.name=central",
                    "-c",
                    "user.email=central@local",
                    "-c",
                    "commit.gpgsign=false",
                    "commit-tree",
                    merged_tree,
                    "-p",
                    target_head,
                    "-m",
                    "drift-reverify",
                ],
            )
            .await?;
        validate_git_oid(&commit)?;
        Ok(commit)
    }

    async fn create_temp_detached_worktree(
        &self,
        repo_root: &Path,
        commit: &str,
    ) -> Result<PathBuf, AppError> {
        validate_git_oid(commit)?;
        let canonical_repo = paths::canonical_root(repo_root)?;
        let base =
            std::env::temp_dir().join(format!("{TEMP_WORKTREE_PREFIX}{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&base).map_err(|error| {
            AppError::Storage(format!(
                "cannot create temporary drift worktree dir: {error}"
            ))
        })?;
        let wt = base.join(TEMP_WORKTREE_LEAF);
        if let Err(err) = self
            .git
            .add_worktree_detached(&canonical_repo, &wt, commit)
            .await
        {
            let _ = std::fs::remove_dir_all(&base);
            return Err(err);
        }
        Ok(wt)
    }

    async fn remove_temp_worktree(
        &self,
        repo_root: &Path,
        worktree: &Path,
    ) -> Result<(), AppError> {
        let reject = || {
            AppError::Forbidden("refusing to remove non-temporary drift worktree path".to_string())
        };
        if worktree
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(reject());
        }
        let Some(base) = worktree.parent() else {
            return Err(reject());
        };
        if base
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(reject());
        }
        let wt_name = worktree.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let base_name = base.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(uuid_suffix) = base_name.strip_prefix(TEMP_WORKTREE_PREFIX) else {
            return Err(reject());
        };
        if wt_name != TEMP_WORKTREE_LEAF || uuid::Uuid::parse_str(uuid_suffix).is_err() {
            return Err(reject());
        }
        let base_meta = match std::fs::symlink_metadata(base) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(AppError::Storage(format!(
                    "cannot inspect temporary drift worktree dir: {err}"
                )));
            }
        };
        if base_meta.file_type().is_symlink() || !base_meta.file_type().is_dir() {
            return Err(reject());
        }
        let canonical_temp = std::env::temp_dir()
            .canonicalize()
            .map_err(|error| AppError::Storage(format!("cannot canonicalize temp dir: {error}")))?;
        let canonical_base = base.canonicalize().map_err(|error| {
            AppError::Storage(format!(
                "cannot canonicalize temporary drift worktree dir: {error}"
            ))
        })?;
        if canonical_base.parent() != Some(canonical_temp.as_path()) {
            return Err(reject());
        }
        if let Ok(canonical_repo) = paths::canonical_root(repo_root) {
            let _ = self.git.remove_worktree(&canonical_repo, worktree).await;
        }
        match std::fs::remove_dir_all(&canonical_base) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(AppError::Storage(format!(
                "cannot remove temporary drift worktree dir: {err}"
            ))),
        }
    }
}
