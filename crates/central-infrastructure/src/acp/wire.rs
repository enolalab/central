use std::time::Duration;

use central_application::contracts::McpEndpoint;
use serde_json::{json, Value};
use tokio::io::{join, AsyncRead, AsyncWrite, Join};

use crate::codex::wire::{IncomingFrame, RpcError, RpcId};
use crate::codex::RpcClient;
use crate::process::PipedStdio;

pub const PROTOCOL_VERSION: u64 = 1;
type Reader = Box<dyn AsyncRead + Send + Unpin>;
type Writer = Box<dyn AsyncWrite + Send + Unpin>;
pub type Connection = RpcClient<Join<Reader, Writer>>;

pub fn connect(pipes: PipedStdio) -> Connection {
    RpcClient::new(join(pipes.stdout, pipes.stdin))
}

pub async fn initialize(connection: &mut Connection, timeout: Duration) -> Result<Value, RpcError> {
    let result = setup_request(
        connection,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "clientCapabilities": { "elicitation": { "form": {} } },
            "clientInfo": { "name": "central", "title": "Central", "version": env!("CARGO_PKG_VERSION") }
        }),
        timeout,
    )
    .await?;
    if result["protocolVersion"].as_u64() != Some(PROTOCOL_VERSION) {
        return Err(RpcError::Protocol("agent did not negotiate ACP v1".into()));
    }
    Ok(result)
}

/// Setup calls have an overall deadline. During setup Central has no
/// turn to which it could bind an agent-initiated request.
pub async fn setup_request(
    connection: &mut Connection,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, RpcError> {
    tokio::time::timeout(timeout, async {
        let id = RpcId::Num(connection.send_request(method, params).await?);
        loop {
            match next_frame(connection).await? {
                IncomingFrame::Response {
                    id: received,
                    result,
                } if received == id => {
                    return result.map_err(|error| {
                        RpcError::Rejected(format!("ACP {method} failed (code {})", error.code))
                    });
                }
                IncomingFrame::ServerRequest { id, .. } => {
                    reject_request(connection, &id).await?;
                }
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| RpcError::Timeout(format!("ACP {method} setup timed out")))?
}

pub async fn next_frame(connection: &mut Connection) -> Result<IncomingFrame, RpcError> {
    connection
        .read_frame()
        .await?
        .ok_or_else(|| RpcError::Closed("ACP agent closed stdio".into()))
}

pub async fn reject_request(connection: &mut Connection, id: &RpcId) -> Result<(), RpcError> {
    request_error(connection, id, -32601, "Client capability is unavailable").await
}

pub async fn request_error(
    connection: &mut Connection,
    id: &RpcId,
    code: i32,
    message: &str,
) -> Result<(), RpcError> {
    let id = match id {
        RpcId::Num(value) => json!(value),
        RpcId::Str(value) => json!(value),
    };
    connection
        .send_raw(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message }
            })
            .to_string(),
        )
        .await
}

pub fn session_params(workspace: &str, mcp_endpoint: Option<&McpEndpoint>) -> Value {
    let mcp_servers = match mcp_endpoint {
        Some(endpoint) => json!([{
            "type": "http",
            "name": endpoint.server_name,
            "url": endpoint.url,
            "headers": [{
                "name": "Authorization",
                "value": format!("Bearer {}", endpoint.bearer_token),
            }],
        }]),
        None => json!([]),
    };
    json!({ "cwd": workspace, "mcpServers": mcp_servers })
}

pub fn prompt_params(session: &str, input: &str) -> Value {
    json!({ "sessionId": session, "prompt": [{ "type": "text", "text": input }] })
}

pub fn assistant_chunk<'a>(params: &'a Value, session: &str) -> Option<&'a str> {
    let update = &params["update"];
    (params["sessionId"] == session
        && update["sessionUpdate"] == "agent_message_chunk"
        && update["content"]["type"] == "text")
        .then(|| update["content"]["text"].as_str())
        .flatten()
}

pub fn thought_chunk<'a>(params: &'a Value, session: &str) -> Option<&'a str> {
    let update = &params["update"];
    if params["sessionId"] != session || update["sessionUpdate"] != "agent_thought_chunk" {
        return None;
    }
    let content_type = update["content"]["type"].as_str();
    if content_type.is_none() || content_type == Some("text") {
        if let Some(text) = update["content"]["text"].as_str() {
            return Some(text);
        }
    }
    update["text"].as_str()
}

pub fn tool_activity(params: &Value, session: &str) -> Option<central_domain::LeaderActivity> {
    let update = &params["update"];
    if params["sessionId"] != session {
        return None;
    }
    let kind_name = update["sessionUpdate"].as_str()?;
    if kind_name != "tool_call" && kind_name != "tool_call_update" {
        return None;
    }
    let id = update["toolCallId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("tool")
        .to_owned();
    let title = update["title"]
        .as_str()
        .or_else(|| update["name"].as_str())
        .or_else(|| update["kind"].as_str())
        .unwrap_or("")
        .to_owned();
    let kind = update["kind"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let status = update["status"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("in_progress")
        .to_owned();
    Some(central_domain::LeaderActivity {
        id,
        title,
        kind,
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn setup_rejects_agent_requests_without_advertised_client_capabilities() {
        let (inbound, mut peer_out) = duplex(4096);
        let (mut outbound, peer_in) = duplex(4096);
        let mut connection = connect(PipedStdio {
            stdin: Box::new(peer_in),
            stdout: Box::new(inbound),
        });
        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(&mut outbound).lines();
            let request: Value =
                serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], "initialize");
            assert_eq!(request["params"]["protocolVersion"], 1);
            assert_eq!(
                request["params"]["clientCapabilities"],
                json!({"elicitation":{"form":{}}})
            );
            peer_out.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"peer\",\"method\":\"fs/write_text_file\",\"params\":{}}\n").await.unwrap();
            let response: Value =
                serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(response["id"], "peer");
            assert_eq!(response["error"]["code"], -32601);
            peer_out
                .write_all(
                    format!(
                        "{}\n",
                        json!({
                            "jsonrpc":"2.0","id":request["id"],"result":{"protocolVersion":1}
                        })
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        initialize(&mut connection, Duration::from_secs(2))
            .await
            .unwrap();
        peer.await.unwrap();
    }

    #[test]
    fn thought_chunk_and_tool_activity_parse_acp_updates() {
        let thought = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": "Analyzing code..." }
            }
        });
        assert_eq!(thought_chunk(&thought, "s1"), Some("Analyzing code..."));
        assert_eq!(thought_chunk(&thought, "other"), None);

        let call = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-1",
                "title": "Read src/lib.rs",
                "kind": "read",
                "status": "in_progress"
            }
        });
        let act = tool_activity(&call, "s1").expect("tool_call activity");
        assert_eq!(act.id, "call-1");
        assert_eq!(act.title, "Read src/lib.rs");
        assert_eq!(act.kind.as_deref(), Some("read"));
        assert_eq!(act.status, "in_progress");

        let update = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "status": "completed"
            }
        });
        let upd = tool_activity(&update, "s1").expect("tool_call_update activity");
        assert_eq!(upd.id, "call-1");
        assert_eq!(upd.status, "completed");
    }

    #[test]
    fn session_params_carries_empty_or_http_mcp_servers() {
        let empty = session_params("/tmp/ws", None);
        assert_eq!(empty, json!({ "cwd": "/tmp/ws", "mcpServers": [] }));

        let endpoint = McpEndpoint {
            url: "http://127.0.0.1:4100/mcp/central".to_string(),
            bearer_token: "tok-123".to_string(),
            server_name: "central".to_string(),
        };
        let wired = session_params("/tmp/ws", Some(&endpoint));
        assert_eq!(wired["cwd"], "/tmp/ws");
        assert_eq!(wired["mcpServers"][0]["type"], "http");
        assert_eq!(wired["mcpServers"][0]["name"], "central");
        assert_eq!(
            wired["mcpServers"][0]["url"],
            "http://127.0.0.1:4100/mcp/central"
        );
        assert_eq!(
            wired["mcpServers"][0]["headers"][0]["name"],
            "Authorization"
        );
        assert_eq!(
            wired["mcpServers"][0]["headers"][0]["value"],
            "Bearer tok-123"
        );
    }

    #[test]
    fn stream_ignores_thoughts_and_foreign_sessions() {
        let mut message = json!({
            "sessionId": "ours",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "xin chào"}
            }
        });
        assert_eq!(assistant_chunk(&message, "ours"), Some("xin chào"));
        assert_eq!(assistant_chunk(&message, "theirs"), None);
        message["update"]["sessionUpdate"] = json!("agent_thought_chunk");
        assert_eq!(assistant_chunk(&message, "ours"), None);
    }
}
