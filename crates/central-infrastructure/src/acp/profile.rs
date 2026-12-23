use std::time::Duration;

use central_domain::ResolvedProfile;
use serde_json::{json, Value};

use crate::codex::wire::RpcError;

use super::wire::{setup_request, Connection};

/// Negotiate settings before delivering the prompt. Central only selects
/// advertised values, and requires the returned configuration to confirm
/// each change. Changing the model can change the available effort values.
/// Tool and network permissions remain under the harness's control.
pub async fn configure(
    connection: &mut Connection,
    session: &str,
    profile: &ResolvedProfile,
    _read_only: bool,
    result: &Value,
    timeout: Duration,
) -> Result<(), RpcError> {
    let mut config = result["configOptions"].clone();
    let mode = match profile.provider.as_str() {
        "codex" => Some("workspace-write"),
        "muse" => Some("promptUnmatched"),
        "opencode" => None,
        "agy" => Some("default"),
        _ => None,
    };

    if let Some(mode) = mode {
        select(connection, session, &mut config, "mode", mode, timeout).await?;
    }
    select(
        connection,
        session,
        &mut config,
        "model",
        &profile.model,
        timeout,
    )
    .await?;
    if option(&config, "thought_level").is_some() {
        select(
            connection,
            session,
            &mut config,
            "thought_level",
            &profile.effort,
            timeout,
        )
        .await?;
    }
    Ok(())
}

fn option<'a>(config: &'a Value, category: &str) -> Option<&'a Value> {
    config
        .as_array()?
        .iter()
        .find(|option| option["category"] == category && option["type"] == "select")
}

fn has_value(options: &Value, value: &str) -> bool {
    options.as_array().is_some_and(|options| {
        options
            .iter()
            .any(|option| option["value"] == value || has_value(&option["options"], value))
    })
}

async fn select(
    connection: &mut Connection,
    session: &str,
    config: &mut Value,
    category: &str,
    value: &str,
    timeout: Duration,
) -> Result<(), RpcError> {
    let current = option(config, category)
        .ok_or_else(|| RpcError::Rejected(format!("ACP agent did not advertise {category}")))?;
    if current["currentValue"] == value {
        return Ok(());
    }
    let id = current["id"]
        .as_str()
        .filter(|_| has_value(&current["options"], value))
        .ok_or_else(|| {
            RpcError::Rejected(format!("ACP agent does not support selected {category}"))
        })?;
    let result = setup_request(
        connection,
        "session/set_config_option",
        json!({"sessionId": session, "configId": id, "value": value}),
        timeout,
    )
    .await?;
    *config = result["configOptions"].clone();
    if option(config, category).is_none_or(|option| option["currentValue"] != value) {
        return Err(RpcError::Rejected(format!(
            "ACP agent did not apply {category}"
        )));
    }
    Ok(())
}
