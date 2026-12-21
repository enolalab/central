//! Integration tests for `GitWorldObserver` and `Git::run_raw` using real
//! temporary git repositories.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use central_application::contracts::AppError;
use central_application::ports::workspace::{SnapshotRequest, WorkspaceManager, WorkspaceRequest};
use central_application::ports::{ApplyProbe, WorldObserver};
use central_domain::{AttemptId, Timestamp};
use central_infrastructure::workspace::git::Git;
use central_infrastructure::workspace::git_observer::validate_git_oid;
use central_infrastructure::workspace::{GitWorkspaceManager, GitWorldObserver};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Minimal RAII temp dir without adding a `tempfile` dev-dependency.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "central-observer-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clear stale temp dir");
        }
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Central Test")
        .env("GIT_AUTHOR_EMAIL", "central-test@local")
        .env("GIT_COMMITTER_NAME", "Central Test")
        .env("GIT_COMMITTER_EMAIL", "central-test@local")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("create repo dir");
    git(dir, &["init", "-b", "main"]);
}

fn write_file(dir: &Path, rel: &str, contents: &[u8]) {
    let full = dir.join(rel);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(&full, contents).expect("write file");
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn make_observer(root: &Path) -> (Git, GitWorldObserver) {
    let git_client = Git::new(root.join("owned-empty-hooks")).expect("create Git");
    let observer = GitWorldObserver::new(git_client.clone());
    (git_client, observer)
}

fn ts() -> Timestamp {
    Timestamp::from_millis(1_700_000_000_000)
}

#[tokio::test]
async fn observe_snapshot_handles_unborn_head_and_non_git_safely() {
    let tmp = TempDir::new("unborn-nongit");
    let (_git, observer) = make_observer(tmp.path());

    let unborn = tmp.path().join("unborn");
    init_repo(&unborn);
    let snap_clean = observer
        .observe_snapshot(&unborn, ts())
        .await
        .expect("observe unborn clean repo");
    assert_eq!(snap_clean.snapshot.head_ref, "");
    assert_eq!(snap_clean.snapshot.source_kind, "git");
    assert!(snap_clean.dirty_digests.is_empty());
    assert_eq!(snap_clean.snapshot.dirty_digests, snap_clean.dirty_digests);

    write_file(&unborn, "draft.txt", b"hello unborn");
    let snap_dirty = observer
        .observe_snapshot(&unborn, ts())
        .await
        .expect("observe unborn dirty repo");
    assert_eq!(snap_dirty.snapshot.head_ref, "");
    assert!(snap_dirty.dirty_digests.contains_key("draft.txt"));
    assert_ne!(
        snap_dirty.snapshot.dirty_fingerprint,
        snap_clean.snapshot.dirty_fingerprint
    );

    let non_git = tmp.path().join("plain-dir");
    std::fs::create_dir_all(&non_git).expect("create plain dir");
    write_file(&non_git, "notes.txt", b"not a repo");
    let snap_plain = observer
        .observe_snapshot(&non_git, ts())
        .await
        .expect("observe non-git dir");
    assert_eq!(snap_plain.snapshot.head_ref, "");
    assert_eq!(snap_plain.snapshot.source_kind, "non_git");
    assert!(snap_plain.dirty_digests.is_empty());
}

#[tokio::test]
async fn dirty_digests_detects_repeated_edit_on_same_dirty_file_and_rename() {
    let tmp = TempDir::new("dirty-rename");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "a.txt", b"base\n");
    write_file(&repo, "other.txt", b"stay\n");
    let base = commit_all(&repo, "base");

    write_file(&repo, "a.txt", b"edit one\n");
    let s1 = observer.observe_snapshot(&repo, ts()).await.expect("s1");

    write_file(&repo, "a.txt", b"edit two\n");
    let s2 = observer.observe_snapshot(&repo, ts()).await.expect("s2");

    assert_ne!(
        s1.dirty_digests.get("a.txt"),
        s2.dirty_digests.get("a.txt"),
        "repeated edit on same dirty file must change digest"
    );
    assert_ne!(
        s1.snapshot.dirty_fingerprint, s2.snapshot.dirty_fingerprint,
        "repeated edit must change dirty_fingerprint"
    );
    let repeated_diff = observer
        .diff_paths(
            &repo,
            &s1.snapshot.head_ref,
            &s2.snapshot.head_ref,
            &s1.dirty_digests,
            &s2.dirty_digests,
        )
        .await
        .expect("diff repeated edit");
    assert_eq!(repeated_diff, BTreeSet::from(["a.txt".to_string()]));

    git(&repo, &["mv", "a.txt", "b.txt"]);
    let s3 = observer.observe_snapshot(&repo, ts()).await.expect("s3");
    assert!(s3.dirty_digests.contains_key("b.txt"));
    assert!(s3.dirty_digests.contains_key("a.txt"));
    let rename_diff = observer
        .diff_paths(
            &repo,
            &s2.snapshot.head_ref,
            &s3.snapshot.head_ref,
            &s2.dirty_digests,
            &s3.dirty_digests,
        )
        .await
        .expect("diff rename");
    assert!(rename_diff.contains("a.txt"), "got {rename_diff:?}");
    assert!(rename_diff.contains("b.txt"), "got {rename_diff:?}");

    let touched_with_base = observer
        .observed_worktree_paths(&repo, &base)
        .await
        .expect("observed_worktree_paths with base");
    assert!(touched_with_base.contains(&"a.txt".to_string()));
    assert!(touched_with_base.contains(&"b.txt".to_string()));

    let touched_empty_base = observer
        .observed_worktree_paths(&repo, "")
        .await
        .expect("observed_worktree_paths with empty base");
    assert!(touched_empty_base.contains(&"b.txt".to_string()));
}

#[tokio::test]
async fn diff_paths_handles_commit_rebase_and_reset() {
    let tmp = TempDir::new("diff-history");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "a.txt", b"v0\n");
    write_file(&repo, "b.txt", b"v0\n");
    let commit_a = commit_all(&repo, "A");

    write_file(&repo, "a.txt", b"v1\n");
    let commit_b = commit_all(&repo, "B");
    let empty_dirty = BTreeMap::new();

    let diff_ab = observer
        .diff_paths(&repo, &commit_a, &commit_b, &empty_dirty, &empty_dirty)
        .await
        .expect("diff A..B");
    assert_eq!(diff_ab, BTreeSet::from(["a.txt".to_string()]));

    // Simulate a rebased branch from A where b.txt also changes.
    git(&repo, &["checkout", "-b", "topic", &commit_a]);
    write_file(&repo, "b.txt", b"topic-v1\n");
    let commit_topic = commit_all(&repo, "topic");
    git(&repo, &["rebase", &commit_b]);
    let commit_rebased = git(&repo, &["rev-parse", "HEAD"]);
    assert_ne!(commit_rebased, commit_topic);

    let diff_rebase = observer
        .diff_paths(
            &repo,
            &commit_b,
            &commit_rebased,
            &empty_dirty,
            &empty_dirty,
        )
        .await
        .expect("diff B..rebased");
    assert_eq!(diff_rebase, BTreeSet::from(["b.txt".to_string()]));

    let diff_a_rebased = observer
        .diff_paths(
            &repo,
            &commit_a,
            &commit_rebased,
            &empty_dirty,
            &empty_dirty,
        )
        .await
        .expect("diff A..rebased");
    assert_eq!(
        diff_a_rebased,
        BTreeSet::from(["a.txt".to_string(), "b.txt".to_string()])
    );

    // Reset back to A.
    git(&repo, &["checkout", "main"]);
    git(&repo, &["reset", "--hard", &commit_a]);
    let head_after_reset = git(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head_after_reset, commit_a);
    let diff_reset = observer
        .diff_paths(
            &repo,
            &commit_b,
            &head_after_reset,
            &empty_dirty,
            &empty_dirty,
        )
        .await
        .expect("diff B..reset(A)");
    assert_eq!(diff_reset, BTreeSet::from(["a.txt".to_string()]));

    // Unborn -> committed transition skips git diff cleanly without failing.
    let diff_from_empty = observer
        .diff_paths(&repo, "", &commit_a, &empty_dirty, &empty_dirty)
        .await
        .expect("diff empty..A");
    assert!(diff_from_empty.is_empty());
}

#[tokio::test]
async fn probe_clean_apply_returns_clean_and_conflict_without_mutating_main_worktree() {
    let tmp = TempDir::new("merge-tree-probe");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "alpha.txt", b"alpha-base\n");
    write_file(&repo, "beta.txt", b"beta-base\n");
    let base = commit_all(&repo, "base");

    git(&repo, &["checkout", "-b", "cand-clean", &base]);
    write_file(&repo, "alpha.txt", b"alpha-candidate\n");
    let cand_clean = commit_all(&repo, "cand-clean");

    git(&repo, &["checkout", "-b", "cand-conflict", &base]);
    write_file(&repo, "beta.txt", b"beta-candidate\n");
    let cand_conflict = commit_all(&repo, "cand-conflict");

    git(&repo, &["checkout", "main"]);
    write_file(&repo, "beta.txt", b"beta-target\n");
    let target = commit_all(&repo, "target");

    // Leave the user's main worktree dirty before probing and materializing.
    let user_dirty_bytes = b"beta-user-uncommitted\n";
    write_file(&repo, "beta.txt", user_dirty_bytes);
    let head_before = git(&repo, &["rev-parse", "HEAD"]);
    let status_before = git(&repo, &["status", "--porcelain"]);

    let clean_probe = observer
        .probe_clean_apply(&repo, &base, &target, &cand_clean)
        .await
        .expect("clean apply probe");
    let merged_tree = match clean_probe {
        ApplyProbe::Clean { merged_tree } => merged_tree,
        other => panic!("expected ApplyProbe::Clean, got {other:?}"),
    };
    assert!(validate_git_oid(&merged_tree).is_ok());

    let materialized = observer
        .materialize_clean_candidate(&repo, &merged_tree, &target)
        .await
        .expect("materialize clean candidate");
    assert!(validate_git_oid(&materialized).is_ok());
    assert_eq!(
        git(&repo, &["rev-parse", &format!("{materialized}^")]),
        target
    );
    assert_eq!(
        git(&repo, &["rev-parse", &format!("{materialized}^{{tree}}")]),
        merged_tree
    );

    let temp_wt = observer
        .create_temp_detached_worktree(&repo, &materialized)
        .await
        .expect("create temp detached worktree");
    assert_eq!(
        std::fs::read(temp_wt.join("alpha.txt")).expect("read alpha"),
        b"alpha-candidate\n"
    );
    assert_eq!(
        std::fs::read(temp_wt.join("beta.txt")).expect("read beta"),
        b"beta-target\n"
    );
    observer
        .remove_temp_worktree(&repo, &temp_wt)
        .await
        .expect("remove temp worktree");
    assert!(!temp_wt.exists(), "temp worktree must be removed");

    let conflict_probe = observer
        .probe_clean_apply(&repo, &base, &target, &cand_conflict)
        .await
        .expect("conflict apply probe");
    match conflict_probe {
        ApplyProbe::Conflict { paths } => {
            assert!(
                paths.contains(&"beta.txt".to_string()),
                "expected beta.txt in conflict paths, got {paths:?}"
            );
        }
        other => panic!("expected ApplyProbe::Conflict, got {other:?}"),
    }

    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
    assert_eq!(
        std::fs::read(repo.join("beta.txt")).expect("read user beta"),
        user_dirty_bytes
    );
}

#[cfg(unix)]
#[tokio::test]
async fn observer_never_triggers_git_hooks() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new("no-hooks");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "file.txt", b"base\n");
    let base = commit_all(&repo, "base");

    git(&repo, &["checkout", "-b", "cand", &base]);
    write_file(&repo, "cand.txt", b"cand\n");
    let cand = commit_all(&repo, "cand");

    git(&repo, &["checkout", "main"]);
    write_file(&repo, "target.txt", b"target\n");
    let target = commit_all(&repo, "target");

    let marker = tmp.path().join("hook-fired");
    let evil_hooks = tmp.path().join("evil-hooks");
    std::fs::create_dir_all(&evil_hooks).expect("create evil hooks dir");
    let hook_script = format!("#!/bin/sh\necho fired >> {}\n", marker.display());
    for name in [
        "pre-commit",
        "post-commit",
        "post-checkout",
        "pre-merge-commit",
        "post-merge",
        "reference-transaction",
        "fsmonitor-watchman",
    ] {
        for dir in [repo.join(".git/hooks"), evil_hooks.clone()] {
            let hook_path = dir.join(name);
            std::fs::write(&hook_path, &hook_script).expect("write hook");
            let mut perms = std::fs::metadata(&hook_path)
                .expect("hook metadata")
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&hook_path, perms).expect("chmod hook");
        }
    }
    git(
        &repo,
        &["config", "core.hooksPath", &evil_hooks.to_string_lossy()],
    );

    let _ = observer
        .observe_snapshot(&repo, ts())
        .await
        .expect("observe");
    let _ = observer
        .diff_paths(&repo, &base, &target, &BTreeMap::new(), &BTreeMap::new())
        .await
        .expect("diff");
    let _ = observer
        .observed_worktree_paths(&repo, &base)
        .await
        .expect("worktree paths");
    let probe = observer
        .probe_clean_apply(&repo, &base, &target, &cand)
        .await
        .expect("probe");
    let merged_tree = match probe {
        ApplyProbe::Clean { merged_tree } => merged_tree,
        other => panic!("expected clean apply, got {other:?}"),
    };
    let commit = observer
        .materialize_clean_candidate(&repo, &merged_tree, &target)
        .await
        .expect("materialize");
    let wt = observer
        .create_temp_detached_worktree(&repo, &commit)
        .await
        .expect("create temp wt");
    observer
        .remove_temp_worktree(&repo, &wt)
        .await
        .expect("remove temp wt");

    assert!(!marker.exists(), "git hook must never execute");
}

#[tokio::test]
async fn validate_git_oid_rejects_flag_injection_and_non_hex() {
    let valid_sha1 = "0123456789abcdef0123456789abcdef01234567";
    let valid_sha1_upper = "0123456789ABCDEF0123456789ABCDEF01234567";
    let valid_sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    assert!(validate_git_oid(valid_sha1).is_ok());
    assert!(validate_git_oid(valid_sha1_upper).is_ok());
    assert!(validate_git_oid(valid_sha256).is_ok());

    for bad in [
        "",
        "-h",
        "--output=/tmp/central-oid-injection",
        "--upload-pack=sh",
        "0123456789abcdef0123456789abcdef0123456",
        "0123456789abcdef0123456789abcdef012345678",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
        "0123456789abcdef0123456789abcdef0123456g",
        "0123456789abcdef0123456789abcdef0123456\n",
        " 0123456789abcdef0123456789abcdef0123456",
        "-123456789abcdef0123456789abcdef01234567",
    ] {
        assert!(
            validate_git_oid(bad).is_err(),
            "expected validate_git_oid to reject {bad:?}"
        );
    }

    let tmp = TempDir::new("oid-injection");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "a.txt", b"ok\n");
    let valid = commit_all(&repo, "init");
    let evil_target = tmp.path().join("pwned");
    let evil_flag = format!("--output={}", evil_target.display());

    assert!(matches!(
        observer
            .diff_paths(
                &repo,
                &evil_flag,
                &valid,
                &BTreeMap::new(),
                &BTreeMap::new()
            )
            .await,
        Err(AppError::Validation(_))
    ));
    assert!(matches!(
        observer.observed_worktree_paths(&repo, &evil_flag).await,
        Err(AppError::Validation(_))
    ));
    assert!(matches!(
        observer
            .probe_clean_apply(&repo, &evil_flag, &valid, &valid)
            .await,
        Err(AppError::Validation(_))
    ));
    assert!(matches!(
        observer
            .materialize_clean_candidate(&repo, &evil_flag, &valid)
            .await,
        Err(AppError::Validation(_))
    ));
    assert!(matches!(
        observer
            .create_temp_detached_worktree(&repo, &evil_flag)
            .await,
        Err(AppError::Validation(_))
    ));
    assert!(
        !evil_target.exists(),
        "flag injection must not write output"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn observe_snapshot_refuses_symlink_escape_and_does_not_block_on_fifo() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new("symlink-fifo");
    let (_git, observer) = make_observer(tmp.path());
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, b"TOP_SECRET_VALUE").expect("write secret");

    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "tracked.txt", b"tracked content\n");
    write_file(&repo, "fifo_target", b"was regular file\n");
    commit_all(&repo, "init");

    symlink(&secret, repo.join("escape_link")).expect("create escaping symlink");
    symlink(repo.join("tracked.txt"), repo.join("internal_link")).expect("create internal symlink");

    // Git ignores untracked FIFOs, but reports a tracked file replaced with a
    // FIFO as modified (` M fifo_target`), which would block forever on open().
    let fifo_target = repo.join("fifo_target");
    std::fs::remove_file(&fifo_target).expect("remove tracked file before mkfifo");
    let mkfifo_tracked = std::process::Command::new("mkfifo")
        .arg(&fifo_target)
        .status()
        .expect("run mkfifo for tracked file");
    assert!(mkfifo_tracked.success(), "mkfifo on tracked file failed");

    let fifo_path = repo.join("pipe.fifo");
    let mkfifo_status = std::process::Command::new("mkfifo")
        .arg(&fifo_path)
        .status()
        .expect("run mkfifo");
    assert!(mkfifo_status.success(), "mkfifo failed");

    let large_len = (4 * 1024 * 1024) + 1;
    write_file(&repo, "large.bin", &vec![b'x'; large_len]);

    let observed = tokio::time::timeout(
        Duration::from_secs(5),
        observer.observe_snapshot(&repo, ts()),
    )
    .await
    .expect("observe_snapshot must not block on FIFO")
    .expect("observe_snapshot succeeded");

    let escape_digest = observed
        .dirty_digests
        .get("escape_link")
        .expect("escape_link digest present");
    assert!(
        escape_digest.contains(":special:escape"),
        "unexpected escape digest: {escape_digest}"
    );

    let internal_digest = observed
        .dirty_digests
        .get("internal_link")
        .expect("internal_link digest present");
    assert!(
        internal_digest.contains(":special:"),
        "internal symlink must use special digest: {internal_digest}"
    );

    let fifo_digest = observed
        .dirty_digests
        .get("fifo_target")
        .expect("fifo_target digest present");
    assert!(
        fifo_digest.contains(":special:"),
        "FIFO must use special digest: {fifo_digest}"
    );

    let large_digest = observed
        .dirty_digests
        .get("large.bin")
        .expect("large.bin digest present");
    assert!(
        large_digest.contains(&format!(":special:{large_len}:")),
        "oversized file must use special digest with len: {large_digest}"
    );
}

#[tokio::test]
async fn run_raw_preserves_leading_space_in_porcelain_and_stdout_on_merge_tree_conflict() {
    let tmp = TempDir::new("run-raw");
    let (git_client, _observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "tracked.txt", b"base\n");
    let base = commit_all(&repo, "base");

    git(&repo, &["checkout", "-b", "cand", &base]);
    write_file(&repo, "tracked.txt", b"candidate\n");
    let cand = commit_all(&repo, "cand");

    git(&repo, &["checkout", "main"]);
    write_file(&repo, "tracked.txt", b"target\n");
    let target = commit_all(&repo, "target");

    // Unstaged modification produces " M tracked.txt\0" with a leading space.
    write_file(&repo, "tracked.txt", b"dirty-unstaged\n");
    let status_out = git_client
        .run_raw(
            &repo,
            &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
        )
        .await
        .expect("run_raw status");
    assert_eq!(status_out.exit_code, 0);
    assert!(
        status_out.stdout.starts_with(b" M tracked.txt\0"),
        "expected leading space preserved, got {:?}",
        String::from_utf8_lossy(&status_out.stdout)
    );

    let merge_base_arg = format!("--merge-base={base}");
    let merge_out = git_client
        .run_raw(
            &repo,
            &[
                "merge-tree",
                "--write-tree",
                &merge_base_arg,
                &target,
                &cand,
            ],
        )
        .await
        .expect("run_raw merge-tree");
    assert_eq!(merge_out.exit_code, 1);
    let stdout_text = String::from_utf8_lossy(&merge_out.stdout);
    assert!(
        stdout_text.contains("CONFLICT ("),
        "expected conflict details on stdout, got: {stdout_text}"
    );
}

#[tokio::test]
async fn live_workspace_ref_tracks_owned_worktree() {
    let tmp = TempDir::new("live-ws-ref");
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "calc.py", b"x = 1\n");
    let head = commit_all(&repo, "init");

    let manager = GitWorkspaceManager::open(&tmp.path().join("state")).expect("open manager");
    let attempt = AttemptId::from_u128(42_001);
    assert!(manager
        .live_workspace_ref(attempt)
        .await
        .expect("query empty")
        .is_none());

    let snapshot = manager
        .snapshot(SnapshotRequest {
            repo_root: repo.to_string_lossy().into_owned(),
            commit: head.clone(),
            selected_dirty_paths: Vec::new(),
        })
        .await
        .expect("snapshot");
    let ws = manager
        .create(WorkspaceRequest {
            attempt_id: attempt,
            input: snapshot,
        })
        .await
        .expect("create worktree");

    let live = manager
        .live_workspace_ref(attempt)
        .await
        .expect("query live")
        .expect("expected Some(WorkspaceRef)");
    assert_eq!(live, ws);

    manager.remove_workspace(&ws).await.expect("remove");
    assert!(manager
        .live_workspace_ref(attempt)
        .await
        .expect("query removed")
        .is_none());
}

#[tokio::test]
async fn remove_temp_worktree_rejects_traversal_non_temp_and_symlinked_base() {
    let tmp = TempDir::new("rm-temp-containment");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "file.txt", b"hello\n");
    let head = commit_all(&repo, "init");

    // (a) Non-temp path (nested under test dir, not a direct child of temp_dir,
    // plus an invalid non-UUID suffix).
    let non_temp_base = tmp
        .path()
        .join("central-drift-wt-00000000-0000-4000-8000-000000000001");
    let non_temp_wt = non_temp_base.join("wt");
    write_file(&non_temp_wt, "sentinel.txt", b"keep-a");
    assert!(matches!(
        observer.remove_temp_worktree(&repo, &non_temp_wt).await,
        Err(AppError::Forbidden(_))
    ));
    assert!(non_temp_wt.join("sentinel.txt").exists());

    let bad_uuid_wt = tmp.path().join("central-drift-wt-not-a-uuid").join("wt");
    assert!(matches!(
        observer.remove_temp_worktree(&repo, &bad_uuid_wt).await,
        Err(AppError::Forbidden(_))
    ));

    // (b) `<temp_dir>/../outside/central-drift-wt-<uuid>/wt` containing `..`.
    let traversal_wt = std::env::temp_dir()
        .join("..")
        .join("outside")
        .join("central-drift-wt-00000000-0000-4000-8000-000000000002")
        .join("wt");
    assert!(matches!(
        observer.remove_temp_worktree(&repo, &traversal_wt).await,
        Err(AppError::Forbidden(_))
    ));

    // (c) Symlinked `<temp_dir>/central-drift-wt-<uuid>` pointing outside temp_dir.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        struct SymlinkGuard(PathBuf);
        impl Drop for SymlinkGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let external_target = tmp.path().join("external-target");
        write_file(&external_target, "wt/sentinel.txt", b"keep-c");
        let link_name = format!(
            "central-drift-wt-00000000-0000-4000-8000-{:012x}",
            std::process::id()
        );
        let link_base = std::env::temp_dir().join(link_name);
        let _ = std::fs::remove_file(&link_base);
        symlink(&external_target, &link_base).expect("create symlinked base");
        let _guard = SymlinkGuard(link_base.clone());

        let symlink_wt = link_base.join("wt");
        assert!(matches!(
            observer.remove_temp_worktree(&repo, &symlink_wt).await,
            Err(AppError::Forbidden(_))
        ));
        assert_eq!(
            std::fs::read(external_target.join("wt/sentinel.txt")).expect("sentinel intact"),
            b"keep-c"
        );
    }

    // Real temp worktree cleanup removes both `wt` and its `central-drift-wt-<uuid>` parent,
    // and repeating the removal on the now-missing valid temp path succeeds cleanly.
    let real_wt = observer
        .create_temp_detached_worktree(&repo, &head)
        .await
        .expect("create real temp wt");
    let real_base = real_wt.parent().expect("temp wt parent").to_path_buf();
    assert!(real_wt.exists());
    assert!(real_base.exists());

    observer
        .remove_temp_worktree(&repo, &real_wt)
        .await
        .expect("remove real temp wt");
    assert!(!real_wt.exists(), "worktree dir must be removed");
    assert!(
        !real_base.exists(),
        "parent central-drift-wt dir must be removed"
    );

    observer
        .remove_temp_worktree(&repo, &real_wt)
        .await
        .expect("second remove on missing valid temp path is Ok(())");
}

#[tokio::test]
async fn seal_existing_commit_registers_reverified_commit_and_disables_gpgsign() {
    let tmp = TempDir::new("seal-existing-gpgsign");
    let (_git, observer) = make_observer(tmp.path());
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    write_file(&repo, "file.txt", b"base\n");
    let base = commit_all(&repo, "base");

    let manager = GitWorkspaceManager::open(&tmp.path().join("state")).expect("open manager");
    let attempt = AttemptId::from_u128(42_002);
    let snapshot = manager
        .snapshot(SnapshotRequest {
            repo_root: repo.to_string_lossy().into_owned(),
            commit: base.clone(),
            selected_dirty_paths: Vec::new(),
        })
        .await
        .expect("snapshot");
    let ws = manager
        .create(WorkspaceRequest {
            attempt_id: attempt,
            input: snapshot,
        })
        .await
        .expect("create worktree");
    // Live worktree holds an old edit while the materialized commit represents a
    // clean merge onto the drifted target head.
    write_file(Path::new(&ws.worktree), "worker.txt", b"worker\n");
    let _old_sealed = manager.seal(&ws).await.expect("seal old worktree");

    write_file(&repo, "upstream.txt", b"upstream\n");
    let target = commit_all(&repo, "upstream");
    let merged_tree = git(&repo, &["rev-parse", &format!("{target}^{{tree}}")]);
    // Force gpg signing to a nonexistent binary so materialize_clean_candidate
    // fails unless it explicitly passes `-c commit.gpgsign=false`.
    git(&repo, &["config", "commit.gpgsign", "true"]);
    git(&repo, &["config", "gpg.program", "/nonexistent/gpg"]);

    let materialized = observer
        .materialize_clean_candidate(&repo, &merged_tree, &target)
        .await
        .expect("materialize_clean_candidate must pass commit.gpgsign=false");

    let candidate = manager
        .seal_existing_commit(attempt, &repo.to_string_lossy(), &materialized)
        .await
        .expect("seal_existing_commit");
    assert_eq!(candidate.commit, materialized);
    assert_eq!(candidate.tree, merged_tree);
    assert_eq!(candidate.parent, target);

    manager
        .verify_seal(&candidate)
        .await
        .expect("verify_seal must accept immutable materialized commit despite old live worktree");

    // Wrong attempt id conflicts instead of silently reusing metadata.
    let other_attempt = AttemptId::from_u128(42_003);
    assert!(matches!(
        manager
            .seal_existing_commit(other_attempt, &repo.to_string_lossy(), &materialized)
            .await,
        Err(AppError::Conflict(_))
    ));

    // Missing commit fails loudly.
    let missing = "0".repeat(40);
    assert!(manager
        .seal_existing_commit(attempt, &repo.to_string_lossy(), &missing)
        .await
        .is_err());
}
