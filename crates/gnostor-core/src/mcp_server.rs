//! Mnemos MCP server (stdio JSON-RPC) — exposes the 3-layer memory to any MCP
//! client (Claude Code, Cursor, etc.).
//!
//! Implemented tools:
//!   - mnemos_recent           : Hot episodes for a session
//!   - mnemos_facts            : list all Warm facts (paged)
//!   - mnemos_core             : list all Cold core memories
//!   - mnemos_search           : keyword search across Warm + Cold
//!   - mnemos_remember         : add a Cold core memory
//!   - mnemos_record_episode   : append a Hot episode
//!   - mnemos_active_skills    : active skills for a session
//!   - mnemos_identity         : read identity

use crate::error::Result;
use mnemos::{Episode, Mnemos, Role};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const SERVER_NAME: &str = "mnemos";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run the MCP server on stdio until stdin closes.
pub async fn serve_stdio(store: Mnemos) -> Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = reader.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                write_line(&mut stdout, &err).await?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        // Notifications (no id) — no response expected.
        if id.is_none() {
            if method.starts_with("notifications/") {
                continue;
            }
            continue;
        }

        let resp = match handle(&store, method, params).await {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(e) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": e.to_string() }
            }),
        };
        write_line(&mut stdout, &resp).await?;
    }
    Ok(())
}

async fn write_line(out: &mut tokio::io::Stdout, v: &Value) -> Result<()> {
    let s = serde_json::to_string(v)?;
    out.write_all(s.as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await?;
    let _ = std::io::stdout().flush();
    Ok(())
}

/// Dispatch a single JSON-RPC request value to the server. Public for testing
/// and for in-process embedders.
pub async fn dispatch(store: &Mnemos, req: Value) -> Value {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    match handle(store, method, params).await {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32000, "message": e.to_string() }
        }),
    }
}

async fn handle(store: &Mnemos, method: &str, params: Value) -> anyhow::Result<Value> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false },
                "prompts": { "listChanged": false }
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "version": SERVER_VERSION,
            },
        })),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let p: ToolCall = serde_json::from_value(params)?;
            let result = call_tool(store, &p.name, p.arguments).await?;
            Ok(json!({
                "content": [ { "type": "text", "text": result } ],
                "isError": false
            }))
        }
        "resources/list" => Ok(json!({ "resources": resource_definitions(store).await })),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            let text = read_resource(store, uri).await?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "prompts/list" => Ok(json!({ "prompts": prompt_definitions() })),
        "prompts/get" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let msg = get_prompt(store, name, args).await?;
            Ok(msg)
        }
        "ping" => Ok(json!({})),
        other => anyhow::bail!("method not found: {other}"),
    }
}

async fn resource_definitions(store: &Mnemos) -> Vec<Value> {
    let mut out = vec![
        json!({
            "uri": "mnemos://identity",
            "name": "Agent identity",
            "description": "Identity / SOUL string",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "mnemos://user/profile",
            "name": "User profile",
            "description": "Persisted profile of the human",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "mnemos://core",
            "name": "Core memories",
            "description": "Cold/long-term core memories",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "mnemos://facts",
            "name": "Semantic facts",
            "description": "Warm consolidated facts",
            "mimeType": "application/json"
        }),
    ];
    if let Ok(sessions) = store.sessions().list().await {
        for s in sessions.iter().take(20) {
            out.push(json!({
                "uri": format!("mnemos://sessions/{}", s.id),
                "name": format!("Session: {}", s.label.clone().unwrap_or_else(|| s.id.clone())),
                "mimeType": "application/json"
            }));
        }
    }
    out
}

async fn read_resource(store: &Mnemos, uri: &str) -> anyhow::Result<String> {
    let rest = uri.strip_prefix("mnemos://").unwrap_or(uri);
    match rest {
        "identity" => {
            let id = store.cold().get_identity("gnostor").await?;
            Ok(serde_json::to_string(&id)?)
        }
        "user/profile" => {
            let p = store.cold().get_user_profile("default").await?;
            Ok(serde_json::to_string(&p)?)
        }
        "core" => {
            let core = store.cold().list_core(None).await?;
            Ok(serde_json::to_string(&core)?)
        }
        "facts" => {
            let facts = store.warm().all().await?;
            Ok(serde_json::to_string(&facts)?)
        }
        s if s.starts_with("sessions/") => {
            let id = &s["sessions/".len()..];
            let eps = store.hot().recent(id, 200).await?;
            Ok(serde_json::to_string(&eps)?)
        }
        other => anyhow::bail!("unknown resource uri: {other}"),
    }
}

fn prompt_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "recall",
            "description": "Recall everything Gnostor knows about a topic before responding.",
            "arguments": [{
                "name": "topic", "description": "What to recall about", "required": true
            }]
        }),
        json!({
            "name": "daily_summary",
            "description": "Summarise this session's activity into a daily journal entry.",
            "arguments": [{
                "name": "session", "description": "Session id", "required": false
            }]
        }),
    ]
}

async fn get_prompt(store: &Mnemos, name: &str, args: Value) -> anyhow::Result<Value> {
    match name {
        "recall" => {
            let topic = args.get("topic").and_then(|v| v.as_str()).unwrap_or("");
            let kws: Vec<String> = topic
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| t.len() >= 2)
                .map(|t| t.to_lowercase())
                .collect();
            let facts = store.warm().search(&kws, 10).await?;
            let cores = store.cold().search_core(&kws, 10).await?;
            let mut body = format!("Recall everything you know about: {topic}\n\nWarm facts:\n");
            for f in &facts {
                body.push_str(&format!("- {} {} {}\n", f.subject, f.predicate, f.object));
            }
            body.push_str("\nCore memories:\n");
            for c in &cores {
                body.push_str(&format!("- [{}] {}\n", c.category, c.content));
            }
            Ok(json!({
                "description": "Recall + ground",
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": body }
                }]
            }))
        }
        "daily_summary" => {
            let session = args.get("session").and_then(|v| v.as_str()).unwrap_or("default");
            let eps = store.hot().recent(session, 200).await?;
            let conv = eps
                .iter()
                .map(|e| format!("[{}] {}", e.role.as_str(), e.content))
                .collect::<Vec<_>>()
                .join("\n");
            let body = format!(
                "Summarise this conversation into a concise journal entry suitable for a daily review.\n\n{}",
                conv
            );
            Ok(json!({
                "description": "Daily summary",
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": body }
                }]
            }))
        }
        other => anyhow::bail!("unknown prompt: {other}"),
    }
}

#[derive(Debug, Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default)]
    arguments: Value,
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "mnemos_recent",
            "description": "Recent Hot episodes for a session",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "default": "default" },
                    "limit": { "type": "integer", "default": 20 }
                }
            }
        }),
        json!({
            "name": "mnemos_facts",
            "description": "All Warm semantic facts",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "mnemos_core",
            "description": "Cold core memories",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "mnemos_search",
            "description": "Keyword search across Warm facts and Cold core memories",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "default": 10 }
                }
            }
        }),
        json!({
            "name": "mnemos_remember",
            "description": "Persist a Cold core memory",
            "inputSchema": {
                "type": "object",
                "required": ["content"],
                "properties": {
                    "category": { "type": "string", "default": "general" },
                    "content": { "type": "string" },
                    "importance": { "type": "number", "default": 0.7 }
                }
            }
        }),
        json!({
            "name": "mnemos_record_episode",
            "description": "Append a Hot conversation episode",
            "inputSchema": {
                "type": "object",
                "required": ["content"],
                "properties": {
                    "session": { "type": "string", "default": "default" },
                    "role": { "type": "string", "enum": ["user","assistant","system","tool"], "default": "user" },
                    "content": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "mnemos_active_skills",
            "description": "List skills currently activated for a session",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "default": "default" }
                }
            }
        }),
        json!({
            "name": "mnemos_identity",
            "description": "Read the agent's identity (SOUL).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "default": "gnostor" }
                }
            }
        }),
    ]
}

async fn call_tool(store: &Mnemos, name: &str, args: Value) -> anyhow::Result<String> {
    match name {
        "mnemos_recent" => {
            let session = args.get("session").and_then(|v| v.as_str()).unwrap_or("default");
            let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(20);
            let recent = store.hot().recent(session, limit).await?;
            Ok(serde_json::to_string(&recent)?)
        }
        "mnemos_facts" => {
            let facts = store.warm().all().await?;
            Ok(serde_json::to_string(&facts)?)
        }
        "mnemos_core" => {
            let cat = args.get("category").and_then(|v| v.as_str());
            let core = store.cold().list_core(cat).await?;
            Ok(serde_json::to_string(&core)?)
        }
        "mnemos_search" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
            let kws: Vec<String> = query
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| t.len() >= 2)
                .map(|t| t.to_lowercase())
                .collect();
            let facts = store.warm().search(&kws, limit).await?;
            let cores = store.cold().search_core(&kws, limit).await?;
            #[derive(Serialize)]
            struct Out<'a> {
                facts: &'a [mnemos::Fact],
                core: &'a [mnemos::CoreMemory],
            }
            Ok(serde_json::to_string(&Out {
                facts: &facts,
                core: &cores,
            })?)
        }
        "mnemos_remember" => {
            let cat = args
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("general");
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing content"))?;
            let importance = args
                .get("importance")
                .and_then(|v| v.as_f64())
                .map(|v| v as f32)
                .unwrap_or(0.7)
                .clamp(0.0, 1.0);
            let cm = store.put_core(cat, content, importance).await?;
            Ok(serde_json::to_string(&cm)?)
        }
        "mnemos_record_episode" => {
            let session = args.get("session").and_then(|v| v.as_str()).unwrap_or("default");
            let role = args
                .get("role")
                .and_then(|v| v.as_str())
                .and_then(Role::from_str)
                .unwrap_or(Role::User);
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing content"))?;
            let ep = store
                .hot()
                .append(Episode::new(session, role, content))
                .await?;
            Ok(serde_json::to_string(&ep)?)
        }
        "mnemos_active_skills" => {
            let session = args.get("session").and_then(|v| v.as_str()).unwrap_or("default");
            let skills = store.sessions().active_skills(session).await?;
            Ok(serde_json::to_string(&skills)?)
        }
        "mnemos_identity" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("gnostor");
            let id = store.cold().get_identity(name).await?;
            Ok(serde_json::to_string(&id)?)
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}
