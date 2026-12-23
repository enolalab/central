//! Owner-only local directory browser for the Web UI's "Mở repo" folder picker.
//! Returns non-recursive directory entries with fast Git repo detection.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::authenticate;
use super::AppState;
use crate::api::errors::{error_response, ApiError};

const MAX_ENTRIES: usize = 300;

#[derive(Deserialize)]
pub struct BrowseQuery {
    pub path: Option<String>,
    pub show_hidden: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowseRoot {
    pub label: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowseEntry {
    pub name: String,
    pub path: String,
    pub is_git: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrowseResponse {
    pub current: String,
    pub parent: Option<String>,
    pub is_git: bool,
    pub roots: Vec<BrowseRoot>,
    pub entries: Vec<BrowseEntry>,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn is_git_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(".git")).is_ok_and(|meta| meta.is_file() || meta.is_dir())
}

fn collect_roots() -> Vec<BrowseRoot> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let candidates = [
        ("Home", home.clone()),
        ("Code", home.join("Code")),
        ("Projects", home.join("Projects")),
        ("Workspace", home.join("workspace")),
    ];
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for (label, path) in candidates {
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.is_dir() {
            continue;
        }
        let text = canonical.to_string_lossy().into_owned();
        if seen.insert(text.clone()) {
            roots.push(BrowseRoot {
                label: label.to_string(),
                path: text,
            });
        }
    }
    roots
}

fn browse_dir(raw_path: Option<&str>, show_hidden: bool) -> Result<BrowseResponse, String> {
    let target = match raw_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => home_dir()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(|| "cannot determine default directory".to_string())?,
    };
    let current =
        fs::canonicalize(&target).map_err(|_| "path must be an existing directory".to_string())?;
    if !current.is_dir() {
        return Err("path must be an existing directory".to_string());
    }
    let parent = current.parent().map(|p| p.to_string_lossy().into_owned());
    let is_git = is_git_dir(&current);
    let mut entries = Vec::new();
    let read_dir =
        fs::read_dir(&current).map_err(|_| "cannot read directory contents".to_string())?;
    for entry in read_dir.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.chars().any(char::is_control) {
            continue;
        }
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let is_git = is_git_dir(&path);
        entries.push(BrowseEntry {
            name,
            path: path.to_string_lossy().into_owned(),
            is_git,
        });
    }
    entries.sort_by(|a, b| {
        b.is_git
            .cmp(&a.is_git)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(MAX_ENTRIES);
    Ok(BrowseResponse {
        current: current.to_string_lossy().into_owned(),
        parent,
        is_git,
        roots: collect_roots(),
        entries,
    })
}

pub async fn browse(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<([(&'static str, &'static str); 1], Json<Value>), ApiError> {
    authenticate(&state, &headers).await?.require_owner()?;
    let path = query.path;
    let show_hidden = query.show_hidden.unwrap_or(false);
    let result = tokio::task::spawn_blocking(move || browse_dir(path.as_deref(), show_hidden))
        .await
        .map_err(|_| {
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "directory browse worker failed",
            )
        })?
        .map_err(|message| error_response(StatusCode::BAD_REQUEST, "validation_failed", message))?;
    let value = serde_json::to_value(result).map_err(|_| {
        error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "cannot serialize directory listing",
        )
    })?;
    Ok(([("cache-control", "no-store")], Json(value)))
}

#[cfg(test)]
mod tests {
    use super::browse_dir;
    use std::fs;

    #[test]
    fn browse_sorts_git_repos_first_and_filters_hidden_dirs() {
        let base = std::env::temp_dir().join(format!("central-web-fs-{}", uuid::Uuid::new_v4()));
        let alpha_plain = base.join("alpha-plain");
        let zeta_repo = base.join("zeta-repo");
        let hidden_dir = base.join(".secret");
        let plain_file = base.join("notes.txt");
        fs::create_dir_all(&alpha_plain).unwrap();
        fs::create_dir_all(zeta_repo.join(".git")).unwrap();
        fs::create_dir_all(&hidden_dir).unwrap();
        fs::write(&plain_file, "hello").unwrap();

        let resp = browse_dir(Some(base.to_str().unwrap()), false).expect("browse");
        let names: Vec<(&str, bool)> = resp
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_git))
            .collect();
        assert_eq!(names, vec![("zeta-repo", true), ("alpha-plain", false)]);

        let with_hidden = browse_dir(Some(base.to_str().unwrap()), true).expect("browse hidden");
        assert!(with_hidden.entries.iter().any(|e| e.name == ".secret"));

        let missing = browse_dir(Some(base.join("does-not-exist").to_str().unwrap()), false);
        assert!(missing.is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
