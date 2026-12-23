//! Versioned Antigravity CLI (`agy`) allowlist.

/// CLI build probed live for both ACP v1 and headless read-only `stream-json`.
pub const SUPPORTED_CLI_VERSION: &str = "1.6.2";

/// CLI builds Central accepts. Extend only after live ACP + read-only verification.
pub const CLI_VERSION_ALLOWLIST: &[&str] = &[SUPPORTED_CLI_VERSION, "1.5.30"];

/// A parsed `major.minor.patch[-pre][+build]` version string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliVersion {
    raw: String,
    core: (u64, u64, u64),
    suffix: Option<String>,
}

impl CliVersion {
    /// Original version string, e.g. `1.6.2`.
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

/// Error for unparseable or non-allowlisted `agy` CLI versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionError(pub String);

impl std::fmt::Display for VersionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for VersionError {}

/// Parse an `agy` CLI version string. Rejects empty and malformed values.
pub fn parse_cli_version(raw: &str) -> Result<CliVersion, VersionError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(VersionError("agy CLI version is empty".to_string()));
    }
    let (core_part, suffix) = match raw.split_once('-') {
        Some((core, suffix)) => (core, Some(suffix.to_string())),
        None => (raw.split_once('+').map(|(c, _)| c).unwrap_or(raw), None),
    };
    let plus_suffix = if suffix.is_none() {
        raw.split_once('+').map(|(_, b)| b.to_string())
    } else {
        None
    };
    let mut parts = core_part.split('.');
    let major = parse_part(parts.next(), raw)?;
    let minor = parse_part(parts.next(), raw)?;
    let patch = parse_part(parts.next(), raw)?;
    if parts.next().is_some() {
        return Err(VersionError(format!("unsupported agy CLI version: {raw}")));
    }
    Ok(CliVersion {
        raw: raw.to_string(),
        core: (major, minor, patch),
        suffix: suffix.or(plus_suffix),
    })
}

fn parse_part(part: Option<&str>, raw: &str) -> Result<u64, VersionError> {
    part.unwrap_or_default()
        .parse::<u64>()
        .map_err(|_| VersionError(format!("unsupported agy CLI version: {raw}")))
}

/// Reject any `agy` CLI version outside [`CLI_VERSION_ALLOWLIST`].
pub fn check_supported_version(version: &CliVersion) -> Result<(), VersionError> {
    if CLI_VERSION_ALLOWLIST.contains(&version.as_str()) {
        return Ok(());
    }
    Err(VersionError(format!(
        "unsupported agy CLI version '{}' (parsed {}.{}.{}-{}); Central pins [{}]. \
         Install or pin a supported agy build, then restart.",
        version.as_str(),
        version.core.0,
        version.core.1,
        version.core.2,
        version.suffix.as_deref().unwrap_or(""),
        CLI_VERSION_ALLOWLIST.join(", "),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_allowlisted_versions_and_rejects_others() {
        for ok in ["1.6.2", "1.5.30", " 1.6.2 "] {
            let parsed = parse_cli_version(ok).expect("parse allowlisted");
            assert!(check_supported_version(&parsed).is_ok(), "{ok}");
        }
        for bad in ["", "1.4.0", "2.0.0", "1.6", "1.6.2.1", "abc"] {
            let res = parse_cli_version(bad).and_then(|v| check_supported_version(&v));
            assert!(res.is_err(), "expected error for {bad}");
        }
    }
}
