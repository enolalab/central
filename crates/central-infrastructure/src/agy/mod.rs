//! Antigravity CLI (`agy`) harness over `AcpGateway` (`agy acp`).
//! Tool, network, and permission policies are owned by the harness itself.

pub mod gateway;
pub mod version;

pub use gateway::{AgyConfig, AgyGateway};
pub use version::{
    check_supported_version, parse_cli_version, CliVersion, VersionError, CLI_VERSION_ALLOWLIST,
    SUPPORTED_CLI_VERSION,
};
