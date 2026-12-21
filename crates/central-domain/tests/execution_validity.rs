use std::collections::BTreeSet;

use central_domain::{
    classify_drift, normalize_path, reevaluate_with_footprint, AttemptValidityRecord, ChangeSource,
    DriftPolicy, DriftReason, ExecutionValidity, ExternalChange, ResourceFootprint, RunId,
    RunState, Timestamp, WorldRevision, WorldSnapshot,
};

fn snap(rev: u64, head: &str) -> WorldSnapshot {
    WorldSnapshot {
        revision: WorldRevision(rev),
        source_kind: "git".to_string(),
        head_ref: head.to_string(),
        dirty_fingerprint: "fp0".to_string(),
        dirty_digests: Default::default(),
        observed_at: Timestamp((rev * 10) as i64),
    }
}

fn change(rev: u64, source: ChangeSource, paths: &[&str]) -> ExternalChange {
    ExternalChange {
        world_revision: WorldRevision(rev),
        source,
        from_fingerprint: "a".to_string(),
        to_fingerprint: "b".to_string(),
        touched_paths: paths.iter().map(|p| normalize_path(p)).collect(),
        at: Timestamp((rev * 10) as i64),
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
    assert_eq!(
        normalize_path(r".\crates\auth\src\lib.rs"),
        "crates/auth/src/lib.rs"
    );
    assert_eq!(normalize_path("./crates/auth/"), "crates/auth");
}

#[test]
fn direct_prefix_overlap_marks_stale_with_sibling_reason() {
    let rec = record(1, &["crates/auth/"], &[]);
    let ch = change(
        2,
        ChangeSource::SiblingPromotion,
        &[r"crates\auth\login.rs"],
    );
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
    assert_eq!(
        classify_drift(&rec, &ch, &DriftPolicy::default()),
        ExecutionValidity::Valid
    );
}

#[test]
fn global_config_change_marks_uncertain_and_never_downgrades() {
    let mut rec = record(1, &["crates/auth/"], &[]);
    let policy = DriftPolicy::default();
    rec.validity = classify_drift(
        &rec,
        &change(2, ChangeSource::RepositoryHead, &["Cargo.toml"]),
        &policy,
    );
    assert!(matches!(
        rec.validity,
        ExecutionValidity::Uncertain {
            reason: DriftReason::GlobalConfigChanged,
            ..
        }
    ));
    let after = reevaluate_with_footprint(
        &rec,
        &[change(2, ChangeSource::RepositoryHead, &["Cargo.toml"])],
        WorldRevision(0),
        &policy,
    );
    assert!(matches!(
        after,
        ExecutionValidity::Uncertain {
            reason: DriftReason::GlobalConfigChanged,
            ..
        }
    ));
}

#[test]
fn unknown_footprint_self_clears_when_observed_paths_are_disjoint_and_history_intact() {
    let mut rec = record(1, &[], &[]);
    let policy = DriftPolicy::default();
    let ch = change(2, ChangeSource::WorkingTreeDirty, &["README.md"]);
    rec.validity = classify_drift(&rec, &ch, &policy);
    assert!(matches!(
        rec.validity,
        ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            ..
        }
    ));

    rec.footprint.observed_paths = BTreeSet::from(["src/feature.rs".to_string()]);
    assert_eq!(
        reevaluate_with_footprint(&rec, std::slice::from_ref(&ch), WorldRevision(1), &policy),
        ExecutionValidity::Valid
    );
    // Truncated ring buffer fails closed: stays Uncertain.
    assert!(matches!(
        reevaluate_with_footprint(&rec, &[ch], WorldRevision(2), &policy),
        ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            ..
        }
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

#[test]
fn unknown_footprint_requires_real_observed_paths_to_self_clear() {
    let policy = DriftPolicy::default();
    let ch = change(2, ChangeSource::WorkingTreeDirty, &["README.md"]);

    // Empty or prefix-only observed_paths ("./", "") must NOT clear UnknownFootprint.
    let mut rec = record(1, &[], &[]);
    rec.validity = classify_drift(&rec, &ch, &policy);
    rec.footprint.observed_paths = BTreeSet::from(["./".to_string(), "".to_string()]);
    assert!(!rec.footprint.has_observed_paths());
    assert!(rec.footprint.is_empty());
    assert!(matches!(
        reevaluate_with_footprint(&rec, std::slice::from_ref(&ch), WorldRevision(1), &policy),
        ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            ..
        }
    ));

    // declared_scope alone with empty observed_paths must NOT clear UnknownFootprint.
    let mut scoped = record(1, &["crates/auth/"], &[]);
    scoped.validity = ExecutionValidity::Uncertain {
        reason: DriftReason::UnknownFootprint,
        source: ChangeSource::WorkingTreeDirty,
        drifted_paths: vec!["README.md".to_string()],
        detected_at_world: WorldRevision(2),
    };
    assert!(!scoped.footprint.has_observed_paths());
    assert!(matches!(
        reevaluate_with_footprint(&scoped, &[ch], WorldRevision(1), &policy),
        ExecutionValidity::Uncertain {
            reason: DriftReason::UnknownFootprint,
            ..
        }
    ));
}
