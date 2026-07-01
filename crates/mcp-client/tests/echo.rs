//! Round-trip test using a tiny inline MCP "server" written in shell.
//! Verifies the transport speaks JSON-RPC correctly and can call tools.
//! Unix-only: requires bash and executable file permissions.
#![cfg(unix)]

use mcp_client::McpClient;
use std::collections::HashMap;
use std::io::Write;
use tempfile::NamedTempFile;

/// Build a sh script that pretends to be an MCP server.
/// It answers initialize / tools/list / tools/call and emits one synthetic tool result.
fn make_fake_server() -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    let script = r#"#!/usr/bin/env bash
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  case "$method" in
    initialize)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"fake","version":"0.1"}}}\n' "$id"
      ;;
    tools/list)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"echo input","inputSchema":{"type":"object","properties":{"msg":{"type":"string"}}}}]}}\n' "$id"
      ;;
    tools/call)
      msg=$(printf '%s' "$line" | sed -n 's/.*"msg":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"echo: %s"}],"isError":false}}\n' "$id" "$msg"
      ;;
    *) ;;
  esac
done
"#;
    f.write_all(script.as_bytes()).unwrap();
    // Make executable.
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(f.path()).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(f.path(), perms).unwrap();
    f
}

#[tokio::test]
async fn round_trip() {
    let f = make_fake_server();
    let mut client =
        McpClient::spawn_stdio("bash", &[f.path().to_string_lossy().into()], HashMap::new())
            .await
            .expect("spawn");
    client.initialize().await.expect("initialize");
    let tools = client.list_tools().await.expect("list_tools");
    assert!(tools.iter().any(|t| t.name == "echo"));

    let res = client
        .call_tool("echo", serde_json::json!({ "msg": "hello" }))
        .await
        .expect("call_tool");
    let txt: String = res
        .content
        .into_iter()
        .filter_map(|c| match c {
            mcp_client::ToolContent::Text { text } => Some(text),
            _ => None,
        })
        .collect();
    assert!(txt.contains("echo: hello"));
    assert!(!res.is_error);
}
