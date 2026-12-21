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
    pub fn has_observed_paths(&self) -> bool {
        self.observed_paths
            .iter()
            .any(|p| !normalize_path(p).is_empty())
    }

    pub fn is_empty(&self) -> bool {
        self.declared_scope
            .iter()
            .all(|s| normalize_path(s).is_empty())
            && !self.has_observed_paths()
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
            record
                .footprint
                .observed_paths
                .iter()
                .any(|s| path_overlaps(p, s))
                || record
                    .footprint
                    .declared_scope
                    .iter()
                    .any(|s| path_overlaps(p, s))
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
        .filter(|p| {
            policy
                .global_config_patterns
                .iter()
                .any(|pat| matches_config_pattern(p, pat))
        })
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
        } if record.footprint.has_observed_paths()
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
