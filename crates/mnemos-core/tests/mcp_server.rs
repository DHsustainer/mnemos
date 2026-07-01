//! End-to-end-ish test for the Mnemos MCP server. Drives the dispatch fn
//! directly so we don't need to spawn the binary.

use mnemos::{Mnemos, MnemosConfig};
use mnemos_core::mcp_server::dispatch;
use serde_json::json;
use tempfile::TempDir;

async fn fresh_store() -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        ..Default::default()
    };
    let store = Mnemos::open(cfg).await.unwrap();
    (dir, store)
}

#[tokio::test]
async fn initialize_and_list_tools() {
    let (_d, store) = fresh_store().await;
    let init = dispatch(
        &store,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    )
    .await;
    let info = init
        .get("result")
        .and_then(|r| r.get("serverInfo"))
        .unwrap();
    assert_eq!(info["name"], "mnemos");

    let list = dispatch(
        &store,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"mnemos_recent"));
    assert!(names.contains(&"mnemos_search"));
    assert!(names.contains(&"mnemos_remember"));
    assert!(names.contains(&"mnemos_record_episode"));
}

#[tokio::test]
async fn remember_then_recall() {
    let (_d, store) = fresh_store().await;
    let _ = dispatch(
        &store,
        json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"mnemos_remember","arguments":{
                "category":"identity","content":"user is Daniel","importance":0.9
            }}
        }),
    )
    .await;

    let resp = dispatch(
        &store,
        json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"mnemos_search","arguments":{"query":"Daniel"}}
        }),
    )
    .await;
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Daniel"));
}

#[tokio::test]
async fn record_episode_roundtrip() {
    let (_d, store) = fresh_store().await;
    let _ = dispatch(
        &store,
        json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"mnemos_record_episode","arguments":{
                "session":"unit","role":"user","content":"hello world"
            }}
        }),
    )
    .await;
    let resp = dispatch(
        &store,
        json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"mnemos_recent","arguments":{"session":"unit","limit":10}}
        }),
    )
    .await;
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("hello world"));
}

#[tokio::test]
async fn unknown_method_errors() {
    let (_d, store) = fresh_store().await;
    let resp = dispatch(
        &store,
        json!({"jsonrpc":"2.0","id":1,"method":"does/not/exist"}),
    )
    .await;
    assert!(resp.get("error").is_some());
}
