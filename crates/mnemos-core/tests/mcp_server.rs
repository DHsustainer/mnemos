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

/// `mnemos_search`, `memory_recall` y `memory_recall_core` tienen que registrar
/// calor de uso — no solo `hybrid_search_*` a través de la GUI de Tauri. Es la
/// diferencia entre "el calor LFRU existe" y "el calor LFRU se alimenta de cómo un
/// agente de verdad usa la memoria", que es por MCP.
#[tokio::test]
async fn recall_tools_register_usage_heat() {
    let (_d, store) = fresh_store().await;
    let fact = store.learn_fact("user", "prefiere", "Rust").await.unwrap();

    for tool in ["mnemos_search", "memory_recall"] {
        store
            .heat()
            .forget(mnemos::FACTS_COLLECTION, &fact.id)
            .await
            .unwrap();
        dispatch(
            &store,
            json!({
                "jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":{"query":"Rust"}}
            }),
        )
        .await;
        let heat = store
            .heat()
            .get_many(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
            .await
            .unwrap();
        assert!(
            heat.get(&fact.id).is_some_and(|h| h.heat > 0),
            "{tool} debe sumar calor al fact devuelto"
        );
    }
}

/// `memory_health` es el subconjunto de degradaciones que MCP puede diagnosticar
/// sin la `App` completa: cifrado y vectores rancios. Una base fresca, sin clave,
/// tiene que reportar `encryption.off`.
#[tokio::test]
async fn memory_health_reports_missing_encryption() {
    let (_d, store) = fresh_store().await;
    let resp = dispatch(
        &store,
        json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"memory_health","arguments":{}}
        }),
    )
    .await;
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    let ids: Vec<&str> = parsed["degradations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"encryption.off"),
        "faltó encryption.off: {ids:?}"
    );
}

/// Y `memory_health` está en el perfil por defecto (`standard`) — no hace falta
/// `MNEMOS_MCP_PROFILE=full` para verlo.
#[tokio::test]
async fn memory_health_is_advertised_by_default() {
    let (_d, store) = fresh_store().await;
    let list = dispatch(
        &store,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"memory_health"),
        "no está en el perfil standard: {names:?}"
    );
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

/// `limit` es el total, y los documentos no pasan de un tercio: un documento que menciona
/// de todo no puede expulsar a los hechos que responden.
#[tokio::test]
async fn agent_search_caps_total_and_documents() {
    let (_d, store) = fresh_store().await;
    for i in 0..12 {
        store
            .upsert_fact(mnemos::Fact::new(
                format!("file:///docs/{i}.md"),
                "content",
                format!(
                    "Dokploy despliega el servicio {i}. {}",
                    "relleno ".repeat(200)
                ),
            ))
            .await
            .unwrap();
    }
    for i in 0..4 {
        store
            .upsert_fact(mnemos::Fact::new(
                format!("proyecto {i}"),
                "se despliega con",
                "Dokploy",
            ))
            .await
            .unwrap();
    }
    let (facts, core) =
        mnemos_core::mcp_server::agent_search(&store, "Dokploy despliega", 9, false)
            .await
            .unwrap();
    assert!(facts.len() + core.len() <= 9, "limit es el total");
    let docs = facts
        .iter()
        .filter(|h| h.text.starts_with("file://"))
        .count();
    assert!(docs <= 3, "como mucho un tercio de documentos: {docs}");
    assert_eq!(
        facts
            .iter()
            .filter(|h| !h.text.starts_with("file://"))
            .count(),
        4,
        "los cuatro hechos entran"
    );
    assert!(
        facts.iter().all(|h| h.text.len() < 1_000),
        "y los documentos llegan recortados"
    );
}
