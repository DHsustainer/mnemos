//! Mnemos MCP server (stdio JSON-RPC) — exposes 3-layer memory + brain graph
//! to any MCP client (Claude Code, Cursor, etc.).
//!
//! Organized into logical sub-modules:
//! - `memory`: 19 memory tools (mnemos_* and memory_*)
//! - `brain`: 8 brain graph tools

use crate::error::Result;
use mnemos::Mnemos;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const SERVER_NAME: &str = "mnemos";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

// ── protocol ──────────────────────────────────────────────────────────────────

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

// ── resources ─────────────────────────────────────────────────────────────────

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
            let id = store.cold().get_identity("mnemos").await?;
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

// ── prompts ───────────────────────────────────────────────────────────────────

fn prompt_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "recall",
            "description": "Recall everything Mnemos knows about a topic before responding.",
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
            let session = args
                .get("session")
                .and_then(|v| v.as_str())
                .unwrap_or("default");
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

// ── tool dispatch ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default)]
    arguments: Value,
}

/// Build the advertised tool list for `tools/list`.
///
/// Every tool schema here is injected into the MCP client's context on *every*
/// request, so the count is a fixed per-turn token tax. To cut it, the exposed
/// set is controlled by `MNEMOS_MCP_PROFILE`:
///   - `core`     → smallest useful set (read + capture only)
///   - `standard` → default: everyday memory + brain, minus rare admin tools
///   - `full`     → everything (historical behaviour)
///
/// `MNEMOS_MCP_TOOLS` (comma-separated names) overrides the profile entirely.
/// Gated tools remain reachable over CLI/HTTP — only their *advertisement* is hidden.
fn tool_definitions() -> Vec<Value> {
    let all = [memory::definitions(), brain::definitions()].concat();

    // Explicit allowlist wins over the named profile.
    if let Ok(list) = std::env::var("MNEMOS_MCP_TOOLS") {
        let allow: std::collections::HashSet<String> = list
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !allow.is_empty() {
            return all
                .into_iter()
                .filter(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .is_some_and(|n| allow.contains(n))
                })
                .collect();
        }
    }

    match std::env::var("MNEMOS_MCP_PROFILE").ok().as_deref() {
        Some("full") => all,
        Some("core") => filter_by_name(all, CORE_TOOLS),
        _ => filter_by_name(all, STANDARD_TOOLS),
    }
}

fn filter_by_name(tools: Vec<Value>, allowed: &[&str]) -> Vec<Value> {
    tools
        .into_iter()
        .filter(|t| {
            t.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| allowed.contains(&n))
        })
        .collect()
}

/// Smallest useful set: read + capture, nothing else.
const CORE_TOOLS: &[&str] = &[
    "mnemos_search",
    "memory_recall",
    "memory_recall_core",
    "mnemos_remember",
    "memory_learn",
    "mnemos_record_episode",
    "mnemos_recent",
    "mnemos_core",
    "mnemos_facts",
    "brain_search",
];

/// Default profile: core + everyday brain/graph and light memory tools. Excludes
/// rare admin/maintenance tools (consolidate, prune, export, import,
/// define_identity, get/update_profile) — still reachable via CLI/HTTP or
/// `MNEMOS_MCP_PROFILE=full`.
const STANDARD_TOOLS: &[&str] = &[
    "mnemos_search",
    "memory_recall",
    "memory_recall_core",
    "mnemos_remember",
    "memory_learn",
    "mnemos_record_episode",
    "mnemos_recent",
    "mnemos_core",
    "mnemos_facts",
    "brain_search",
    "mnemos_history",
    "mnemos_identity",
    "mnemos_active_skills",
    "memory_forget",
    "memory_stats",
    "memory_health",
    "brain_create_note",
    "brain_update_note",
    "brain_create_task",
    "brain_list_tasks",
    "brain_connect",
    "brain_backlinks",
    "brain_graph",
];

/// El texto de un resultado sin la etiqueta de categoría que llevan las memorias
/// centrales (`[consolidated] …`), en minúsculas: para reconocer el mismo recuerdo
/// guardado como hecho y como core.
pub fn bare_text(text: &str) -> String {
    let t = text.trim();
    let t = match (t.starts_with('['), t.find("] ")) {
        (true, Some(i)) => &t[i + 2..],
        _ => t,
    };
    t.to_lowercase()
}

/// La búsqueda que recibe un agente con `mnemos_search`: híbrida sobre hechos y memorias
/// core, con fragmentos en vez de documentos enteros y `limit` resultados **en total**.
///
/// Antes volvían `limit` hechos **y** `limit` memorias core, el doble de lo pedido. Las
/// dos colecciones puntúan con la misma RRF, así que se corta por la puntuación
/// combinada. Pública para que `mnemos exam` mida exactamente esto y no una aproximación.
/// `touch: false` para medir sin sumar calor.
pub async fn agent_search(
    store: &Mnemos,
    query: &str,
    limit: usize,
    touch: bool,
) -> anyhow::Result<(Vec<mnemos::SemHit>, Vec<mnemos::SemHit>)> {
    let reranker = rerank::get().await;
    let pool = match &reranker {
        Some(_) => rerank::pool().max(limit),
        None => limit,
    };
    let opts = mnemos::RecallOptions {
        k: pool,
        touch,
        ..Default::default()
    };
    let facts = store.recall_facts(query, &opts).await?.hits;
    let core = store.recall_core(query, &opts).await?.hits;
    let mut merged: Vec<(bool, mnemos::SemHit)> = facts
        .into_iter()
        .map(|h| (true, h))
        .chain(core.into_iter().map(|h| (false, h)))
        .collect();
    merged.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
    // Un hecho promocionado a core está guardado dos veces con el mismo texto, y los dos
    // pueden salir los dos para la misma pregunta, ocupando dos de los `limit` puestos.
    // Se queda el mejor puntuado.
    let mut seen = std::collections::HashSet::new();
    merged.retain(|(_, h)| seen.insert(bare_text(&h.text)));
    if let Some(r) = reranker {
        // Al reranker solo le llegan documentos en la misma proporción que saldrán (un
        // quinto). Si no, los documentos que el tope va a quitar igual ocupaban puestos
        // del pool y dejaban fuera hechos y notas que respondían.
        let pool_documents = (pool / 5).max(1);
        let mut documents = 0usize;
        merged.retain(|(_, h)| {
            if !h.text.starts_with(mnemos::graph::DOCUMENT_PREFIX) {
                return true;
            }
            documents += 1;
            documents <= pool_documents
        });
        merged.truncate(pool);
        merged = rerank::apply(&r, query, merged).await;
    }
    // Los documentos, como mucho uno de cada cinco. Un trozo de documento es corto y
    // concreto, y puntúa alto: sin tope desplazaba hechos destilados que respondían mejor
    // (medido con `mnemos exam`). Lo que la memoria sabe va primero; el documento, de
    // apoyo. Era un tercio; con `multilingual-e5-small` los documentos salían primeros en
    // 44 de 122 preguntas (14 con MiniLM), y bajar a un quinto subió los aciertos de 59 a
    // 61 y bajó los tokens de 707 a 621. Con MiniLM el cambio es neutro (50 → 49, 436 →
    // 385 tokens).
    let max_documents = (limit / 5).max(1);
    let mut documents = 0usize;
    merged.retain(|(_, h)| {
        if !h.text.starts_with(mnemos::graph::DOCUMENT_PREFIX) {
            return true;
        }
        documents += 1;
        documents <= max_documents
    });
    merged.truncate(limit);
    let (facts, core): (Vec<_>, Vec<_>) = merged.into_iter().partition(|(f, _)| *f);
    Ok((
        facts.into_iter().map(|(_, h)| h).collect(),
        core.into_iter().map(|(_, h)| h).collect(),
    ))
}

/// Fija el reranker de `mnemos_search` desde el config (ver [`crate::config::RerankerConfig`]).
pub fn configure_reranker(cfg: Option<crate::config::RerankerConfig>) {
    rerank::configure(cfg);
}

/// Reordenado opcional de `agent_search` con un cross-encoder (ver `mnemos::rerank`).
///
/// Se configura con `reranker:` en el config; para medir sin tocarlo, las variables de
/// entorno mandan:
/// - `MNEMOS_RERANK_URL` (+ `MNEMOS_RERANK_MODEL`): un servidor local con la API
///   `/v1/rerank` (llama.cpp, TEI, Infinity…), p. ej. con la GPU. Tiene prioridad.
/// - `MNEMOS_RERANK=<nombre>`: el modelo en CPU dentro del proceso (`mmarco`, `bge-m3`).
/// - `MNEMOS_RERANK_POOL`: cuántos candidatos se leen (50 por defecto).
mod rerank {
    use serde::Deserialize;

    #[derive(Clone)]
    pub enum Reranker {
        #[cfg(feature = "fastembed")]
        Local(mnemos::rerank::LocalReranker),
        Http(Http),
    }

    #[derive(Clone)]
    pub struct Http {
        client: reqwest::Client,
        url: String,
        model: String,
    }

    #[derive(Deserialize)]
    struct HttpResp {
        results: Vec<HttpResult>,
    }
    #[derive(Deserialize)]
    struct HttpResult {
        index: usize,
        #[serde(alias = "score")]
        relevance_score: f32,
    }

    impl Http {
        async fn score(&self, query: &str, passages: &[String]) -> anyhow::Result<Vec<f32>> {
            let body = serde_json::json!({
                "model": self.model,
                "query": query,
                "documents": passages,
                "top_n": passages.len(),
            });
            let res = self
                .client
                .post(&self.url)
                .json(&body)
                .send()
                .await?
                .error_for_status()?;
            let parsed: HttpResp = res.json().await?;
            let mut out = vec![f32::NEG_INFINITY; passages.len()];
            for r in parsed.results {
                if let Some(slot) = out.get_mut(r.index) {
                    *slot = r.relevance_score;
                }
            }
            Ok(out)
        }
    }

    impl Reranker {
        async fn score(&self, query: &str, passages: &[String]) -> anyhow::Result<Vec<f32>> {
            match self {
                #[cfg(feature = "fastembed")]
                Reranker::Local(r) => Ok(r.score(query, passages).await?),
                Reranker::Http(h) => h.score(query, passages).await,
            }
        }
    }

    /// Candidatos que lee el reranker por defecto. Medido con bge-reranker-v2-m3 sobre el
    /// examen de 122 preguntas (con los documentos del pool ya limitados a un quinto): 50 →
    /// 67 aciertos (0,57 s), 80 → 72 (0,83 s), 120 → 73 (1,16 s). Con menos de 50 empeora
    /// incluso respecto a no reordenar (20 → 55, sin reranker 62).
    pub const DEFAULT_POOL: usize = 80;

    static CONFIG: std::sync::OnceLock<Option<crate::config::RerankerConfig>> =
        std::sync::OnceLock::new();

    /// Fija el reranker del config. Lo llama el arranque de la App; la primera vez manda.
    pub fn configure(cfg: Option<crate::config::RerankerConfig>) {
        let _ = CONFIG.set(cfg);
    }

    fn config() -> Option<&'static crate::config::RerankerConfig> {
        CONFIG.get().and_then(Option::as_ref)
    }

    fn env(key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.trim().is_empty())
    }

    /// Candidatos que se reordenan: `MNEMOS_RERANK_POOL`, el config o [`DEFAULT_POOL`].
    pub fn pool() -> usize {
        env("MNEMOS_RERANK_POOL")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .or_else(|| config().and_then(|c| c.pool))
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_POOL)
    }

    /// El reranker, preparado una vez por proceso; `None` si no se pidió o no carga.
    pub async fn get() -> Option<Reranker> {
        static CELL: tokio::sync::OnceCell<Option<Reranker>> = tokio::sync::OnceCell::const_new();
        CELL.get_or_init(load).await.clone()
    }

    /// Las variables de entorno mandan sobre el config (para medir sin tocarlo).
    async fn load() -> Option<Reranker> {
        let env_url = env("MNEMOS_RERANK_URL");
        let env_local = env("MNEMOS_RERANK");
        let (url, model) = match (env_url, env_local) {
            (Some(u), _) => (Some(u), env("MNEMOS_RERANK_MODEL")),
            (None, Some(m)) => (None, Some(m)),
            (None, None) => {
                let c = config()?;
                (
                    c.url.clone().filter(|u| !u.trim().is_empty()),
                    c.model.clone(),
                )
            }
        };
        if let Some(url) = url {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .ok()?;
            tracing::info!(%url, "reranker por http");
            return Some(Reranker::Http(Http {
                client,
                url,
                model: model.unwrap_or_default(),
            }));
        }
        local(model?).await
    }

    #[cfg(feature = "fastembed")]
    async fn local(name: String) -> Option<Reranker> {
        let spec = match mnemos::rerank::RerankerSpec::by_name(Some(&name)) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("{e}");
                return None;
            }
        };
        match tokio::task::spawn_blocking(move || mnemos::rerank::LocalReranker::new(spec)).await {
            Ok(Ok(r)) => Some(Reranker::Local(r)),
            Ok(Err(e)) => {
                tracing::warn!("reranker no disponible: {e}");
                None
            }
            Err(e) => {
                tracing::warn!("reranker no disponible: {e}");
                None
            }
        }
    }
    #[cfg(not(feature = "fastembed"))]
    async fn local(name: String) -> Option<Reranker> {
        tracing::warn!("reranker «{name}» en CPU: este binario no lleva ONNX");
        None
    }

    /// Reordena `hits` por la nota del cross-encoder. Si falla, los deja como venían:
    /// un reranker caído no debe dejar a nadie sin búsqueda.
    pub async fn apply(
        r: &Reranker,
        query: &str,
        hits: Vec<(bool, mnemos::SemHit)>,
    ) -> Vec<(bool, mnemos::SemHit)> {
        let texts: Vec<String> = hits.iter().map(|(_, h)| plain(&h.text)).collect();
        match r.score(query, &texts).await {
            Ok(scores) if scores.len() == hits.len() => {
                let mut scored: Vec<(f32, (bool, mnemos::SemHit))> =
                    scores.into_iter().zip(hits).collect();
                scored.sort_by(|a, b| b.0.total_cmp(&a.0));
                scored.into_iter().map(|(_, h)| h).collect()
            }
            Ok(_) => {
                tracing::warn!("reranker: notas incompletas; se queda el orden híbrido");
                hits
            }
            Err(e) => {
                tracing::warn!("reranker: {e}; se queda el orden híbrido");
                hits
            }
        }
    }

    /// El texto sin la etiqueta `[tipo] ` del principio.
    fn plain(text: &str) -> String {
        let t = text.trim();
        match (t.starts_with('['), t.find("] ")) {
            (true, Some(i)) => t[i + 2..].to_string(),
            _ => t.to_string(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use axum::{routing::post, Json, Router};
        use serde_json::{json, Value};

        fn hit(text: &str) -> (bool, mnemos::SemHit) {
            (
                true,
                mnemos::SemHit {
                    id: text.into(),
                    text: text.into(),
                    payload: None,
                    score: 0.0,
                    source_agent: String::new(),
                    source_session: None,
                    trust_level: 1.0,
                },
            )
        }

        /// Un servidor `/v1/rerank` falso que puntúa por la longitud del documento y
        /// devuelve los resultados desordenados, como hacen los de verdad (por nota).
        async fn fake_server(fail: bool) -> String {
            let app = Router::new().route(
                "/v1/rerank",
                post(move |Json(b): Json<Value>| async move {
                    if fail {
                        return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
                    }
                    assert_eq!(b["query"], "q");
                    let docs = b["documents"].as_array().unwrap();
                    let mut res: Vec<Value> = docs
                        .iter()
                        .enumerate()
                        .map(|(i, d)| {
                            json!({"index": i, "relevance_score": d.as_str().unwrap().len()})
                        })
                        .collect();
                    res.reverse();
                    Ok(Json(json!({ "results": res })))
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            format!("http://{addr}/v1/rerank")
        }

        fn http(url: String) -> Reranker {
            Reranker::Http(Http {
                client: reqwest::Client::new(),
                url,
                model: String::new(),
            })
        }

        #[tokio::test]
        async fn ordena_por_la_nota_del_servidor() {
            let r = http(fake_server(false).await);
            let hits = vec![hit("[fact] a"), hit("ccc"), hit("bb")];
            let out = apply(&r, "q", hits).await;
            let ids: Vec<&str> = out.iter().map(|(_, h)| h.id.as_str()).collect();
            // «[fact] a» se puntúa sin la etiqueta: «a», la más corta.
            assert_eq!(ids, ["ccc", "bb", "[fact] a"]);
        }

        #[tokio::test]
        async fn si_el_servidor_falla_queda_el_orden_hibrido() {
            let r = http(fake_server(true).await);
            let out = apply(&r, "q", vec![hit("a"), hit("bbb")]).await;
            let ids: Vec<&str> = out.iter().map(|(_, h)| h.id.as_str()).collect();
            assert_eq!(ids, ["a", "bbb"]);
        }

        #[tokio::test]
        async fn si_no_hay_servidor_queda_el_orden_hibrido() {
            let r = http("http://127.0.0.1:9/v1/rerank".into());
            let out = apply(&r, "q", vec![hit("a"), hit("bbb")]).await;
            assert_eq!(out.len(), 2);
            assert_eq!(out[0].1.id, "a");
        }
    }
}

async fn call_tool(store: &Mnemos, name: &str, args: Value) -> anyhow::Result<String> {
    if name.starts_with("brain_") {
        brain::call(store, name, args).await
    } else {
        memory::call(store, name, args).await
    }
}

// ── memory tools (21) ─────────────────────────────────────────────────────────

mod memory {
    use mnemos::{Episode, Mnemos, Role};
    use serde::Serialize;
    use serde_json::{json, Value};

    /// `memory_recall` is a *preview* for context injection, not a full dump:
    /// each hit is truncated and the whole reply is capped, so recall stays cheap
    /// in tokens. Full content is available via mnemos_search / mnemos_core.
    const RECALL_MAX_CHARS_PER_HIT: usize = 240;
    const RECALL_MAX_TOTAL_CHARS: usize = 1600;

    fn truncate_chars(s: &str, max: usize) -> String {
        if s.chars().count() <= max {
            s.to_string()
        } else {
            let head: String = s.chars().take(max).collect();
            format!("{head}…")
        }
    }

    /// Render hits as `- <line>` bullets under a per-hit and total char budget.
    fn budgeted_lines(texts: impl Iterator<Item = String>) -> String {
        let mut out = String::new();
        for t in texts {
            if out.len() >= RECALL_MAX_TOTAL_CHARS {
                out.push_str("- …");
                break;
            }
            out.push_str("- ");
            out.push_str(&truncate_chars(t.trim(), RECALL_MAX_CHARS_PER_HIT));
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out
    }

    pub fn definitions() -> Vec<Value> {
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
                "description": "Warm semantic facts (capped). Pass `query` to filter, `limit` to cap.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "default": 50 }
                    }
                }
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
                "description": "Hybrid search (semantic + keyword, RRF-fused) across Warm facts and Cold core memories. Returns ranked hits {id, text, score}.",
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
                "name": "mnemos_history",
                "description": "Lo que la memoria creyó y dejó de creer: versiones pasadas de hechos, con el intervalo en que fueron verdad (valid_from/valid_to), por qué se cerraron (replaced = cambió de valor, superseded = otro hecho lo dejó obsoleto) y qué las sustituyó. mnemos_search solo devuelve lo vigente; usa esto para saber qué había antes y desde cuándo cambió.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "subject": { "type": "string", "description": "Filtra por sujeto (contiene, sin mayúsculas)" },
                        "limit": { "type": "integer", "default": 20 }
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
                        "name": { "type": "string", "default": "mnemos" }
                    }
                }
            }),
            json!({
                "name": "memory_learn",
                "description": "Insert or update a semantic Warm fact as subject / predicate / object triple.",
                "inputSchema": {
                    "type": "object",
                    "required": ["subject", "predicate", "object"],
                    "properties": {
                        "subject":   { "type": "string" },
                        "predicate": { "type": "string" },
                        "object":    { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "memory_forget",
                "description": "Delete a memory by id. type must be 'fact' or 'core'.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id", "type"],
                    "properties": {
                        "id":   { "type": "string" },
                        "type": { "type": "string", "enum": ["fact", "core"] }
                    }
                }
            }),
            json!({
                "name": "memory_define_identity",
                "description": "Set the agent's identity name and SOUL string.",
                "inputSchema": {
                    "type": "object",
                    "required": ["name"],
                    "properties": {
                        "name": { "type": "string" },
                        "soul": { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "memory_stats",
                "description": "Return aggregate counts: facts, core memories, episodes, brain notes, vector items.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "memory_health",
                "description": "Report active degradations Mnemos can diagnose from the store alone \
                    (encryption off, stale vectors from a prior embedder). Partial: embedder-missing \
                    and consolidation-model status aren't visible here — that needs `mnemos doctor`.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "memory_consolidate",
                "description": "Run one heuristic consolidation cycle: extract facts from expired episodes.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "memory_get_profile",
                "description": "Get the persisted user profile JSON.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "user_id": { "type": "string", "default": "default" }
                    }
                }
            }),
            json!({
                "name": "memory_update_profile",
                "description": "Merge patch into the user profile JSON.",
                "inputSchema": {
                    "type": "object",
                    "required": ["patch"],
                    "properties": {
                        "user_id": { "type": "string", "default": "default" },
                        "patch":   { "type": "object" }
                    }
                }
            }),
            json!({
                "name": "memory_prune",
                "description": "Deprecated no-op kept for compatibility: conversations are never purged, they are archived once distilled. Always returns 0.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "memory_export",
                "description": "Export all facts, core memories, and brain data as JSON.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "memory_import",
                "description": "Import a JSON snapshot produced by memory_export.",
                "inputSchema": {
                    "type": "object",
                    "required": ["data"],
                    "properties": {
                        "data": { "type": "object", "description": "The snapshot JSON returned by memory_export" }
                    }
                }
            }),
            json!({
                "name": "memory_recall",
                "description": "Hybrid search over Warm facts — formatted for context injection.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "default": 10 },
                        "personalize": { "type": "boolean", "default": false,
                            "description": "Reordena con el modelo de usuario. Solo ordena: nunca añade ni quita resultados." }
                    }
                }
            }),
            json!({
                "name": "memory_recall_core",
                "description": "Hybrid search over Cold core memories — formatted for context injection.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "default": 10 },
                        "personalize": { "type": "boolean", "default": false,
                            "description": "Reordena con el modelo de usuario. Solo ordena: nunca añade ni quita resultados." }
                    }
                }
            }),
        ]
    }

    /// `personalize` es **opt-in por llamada**, no un ajuste global: un agente puede
    /// querer el ranking crudo para una búsqueda y el personalizado para otra, y esta
    /// capa no debería decidir por él. Ausente = apagado, como todo lo demás del modelo.
    fn personalize_arg(args: &Value) -> bool {
        args.get("personalize")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    pub async fn call(store: &Mnemos, name: &str, args: Value) -> anyhow::Result<String> {
        match name {
            "mnemos_recent" => {
                let session = args
                    .get("session")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(20);
                let recent = store.hot().recent(session, limit).await?;
                Ok(serde_json::to_string(&recent)?)
            }
            "mnemos_facts" => {
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(50)
                    .clamp(1, 500);
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let facts = if query.trim().is_empty() {
                    store.warm().page(limit, 0).await?
                } else {
                    let kws: Vec<String> = query
                        .split(|c: char| !c.is_alphanumeric())
                        .filter(|t| t.len() >= 2)
                        .map(|t| t.to_lowercase())
                        .collect();
                    store.warm().search(&kws, limit).await?
                };
                Ok(serde_json::to_string(&facts)?)
            }
            "mnemos_core" => {
                let cat = args.get("category").and_then(|v| v.as_str());
                let core = store.cold().list_core(cat).await?;
                Ok(serde_json::to_string(&core)?)
            }
            "mnemos_search" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10) as usize;
                // Ranking híbrido RRF (semántica + keyword), igual que memory_recall —
                // sin embedder degrada a keyword-solo. Cada hit lleva id (para citar /
                // forget), texto y score de fusión. `recall_*` y no `hybrid_search_*`:
                // esto es lo que un agente usa de verdad para recuperar memoria, así que
                // tiene que registrar calor (ver crates/mnemos/src/recall.rs) — antes
                // ningún cliente MCP lo hacía, solo la GUI de Tauri.
                let (facts, core) =
                    crate::mcp_server::agent_search(store, query, limit, true).await?;
                #[derive(Serialize)]
                struct Out {
                    facts: Vec<mnemos::SemHit>,
                    core: Vec<mnemos::SemHit>,
                }
                Ok(serde_json::to_string(&Out { facts, core })?)
            }
            "mnemos_history" => {
                let subject = args.get("subject").and_then(|v| v.as_str());
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(20)
                    .clamp(1, 200);
                Ok(serde_json::to_string(
                    &store.fact_history(subject, limit).await?,
                )?)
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
                let session = args.get("source_session").and_then(|v| v.as_str());
                let agent = args
                    .get("source_agent")
                    .and_then(|v| v.as_str())
                    .unwrap_or("mcp:remember");
                let trust = args
                    .get("trust_level")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32)
                    .unwrap_or(1.0);
                let cm = store
                    .put_core_with_source(cat, content, importance, session, agent, trust)
                    .await?;
                Ok(serde_json::to_string(&cm)?)
            }
            "mnemos_record_episode" => {
                let session = args
                    .get("session")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let role = args
                    .get("role")
                    .and_then(|v| v.as_str())
                    .and_then(Role::parse_role)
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
                let session = args
                    .get("session")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let skills = store.sessions().active_skills(session).await?;
                Ok(serde_json::to_string(&skills)?)
            }
            "mnemos_identity" => {
                let name = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("mnemos");
                let id = store.cold().get_identity(name).await?;
                Ok(serde_json::to_string(&id)?)
            }
            "memory_learn" => {
                let subject = args
                    .get("subject")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing subject"))?;
                let predicate = args
                    .get("predicate")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing predicate"))?;
                let object = args
                    .get("object")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing object"))?;
                let session = args.get("source_session").and_then(|v| v.as_str());
                let agent = args
                    .get("source_agent")
                    .and_then(|v| v.as_str())
                    .unwrap_or("mcp:memory_learn");
                let trust_level = args
                    .get("trust_level")
                    .and_then(|v| v.as_f64())
                    .map(|v| v as f32)
                    .unwrap_or(1.0);
                use mnemos::types::Fact;
                let mut f = Fact::new(subject, predicate, object);
                f.source_session = session.map(String::from);
                f.source_agent = agent.into();
                f.trust_level = trust_level;
                let stored = store.upsert_fact(f).await?;
                Ok(serde_json::to_string(&stored)?)
            }
            "memory_forget" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing id"))?;
                let kind = args.get("type").and_then(|v| v.as_str()).unwrap_or("fact");
                match kind {
                    "core" => store.forget_core(id).await?,
                    _ => store.forget_fact(id).await?,
                }
                Ok(format!(r#"{{"deleted":"{}","type":"{}"}}"#, id, kind))
            }
            "memory_define_identity" => {
                let name = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing name"))?;
                let soul = args.get("soul").and_then(|v| v.as_str());
                let id = store.cold().set_identity(name, soul).await?;
                Ok(serde_json::to_string(&id)?)
            }
            "memory_stats" => {
                let stats = store.stats().await?;
                Ok(serde_json::to_string(&stats)?)
            }
            "memory_health" => {
                // Subconjunto de crate::health que no necesita la App completa —
                // el servidor MCP solo recibe el store. Ver
                // crate::health::collect_from_store para qué queda fuera y por qué.
                let degradations = crate::health::collect_from_store(store).await;
                let summary = crate::health::summary(&degradations);
                Ok(serde_json::to_string(&serde_json::json!({
                    "summary": summary,
                    "degradations": degradations,
                    "note": "chequeo parcial: cifrado y vectores rancios. El estado del \
                        embedder y de la consolidación LLM no son visibles desde MCP — usa \
                        `mnemos doctor` o el panel de la app para el diagnóstico completo.",
                }))?)
            }
            "memory_consolidate" => {
                use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
                let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
                let report = c.run_once().await?;
                Ok(serde_json::to_string(&report)?)
            }
            "memory_get_profile" => {
                let user_id = args
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let p = store.cold().get_user_profile(user_id).await?;
                Ok(serde_json::to_string(&p)?)
            }
            "memory_update_profile" => {
                let user_id = args
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let patch = args.get("patch").cloned().unwrap_or(serde_json::json!({}));
                let current = store.cold().get_user_profile(user_id).await?;
                let mut merged = current.map(|p| p.profile).unwrap_or(serde_json::json!({}));
                if let (serde_json::Value::Object(base), serde_json::Value::Object(pmap)) =
                    (&mut merged, &patch)
                {
                    for (k, v) in pmap {
                        base.insert(k.clone(), v.clone());
                    }
                }
                let updated = store.cold().set_user_profile(user_id, merged).await?;
                Ok(serde_json::to_string(&updated)?)
            }
            "memory_prune" => {
                let n = store.prune().await?;
                Ok(format!(r#"{{"pruned":{}}}"#, n))
            }
            "memory_export" => {
                let dump = store.export().await?;
                Ok(serde_json::to_string(&dump)?)
            }
            "memory_import" => {
                let data = args
                    .get("data")
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("missing data"))?;
                let dump: mnemos::MnemosExport = serde_json::from_value(data)?;
                let report = store.import(dump).await?;
                Ok(serde_json::to_string(&report)?)
            }
            "memory_recall" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10) as usize;
                let opts = mnemos::RecallOptions {
                    k: limit,
                    touch: true,
                    personalize: personalize_arg(&args),
                    ..Default::default()
                };
                let hits = store.recall_facts(query, &opts).await?.hits;
                Ok(budgeted_lines(hits.into_iter().map(|h| h.text)))
            }
            "memory_recall_core" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10) as usize;
                let opts = mnemos::RecallOptions {
                    k: limit,
                    touch: true,
                    personalize: personalize_arg(&args),
                    ..Default::default()
                };
                let hits = store.recall_core(query, &opts).await?.hits;
                Ok(budgeted_lines(hits.into_iter().map(|h| h.text)))
            }
            other => anyhow::bail!("unknown memory tool: {other}"),
        }
    }
}

// ── brain graph tools (8) ─────────────────────────────────────────────────────

mod brain {
    use mnemos::Mnemos;
    use serde_json::{json, Value};

    pub fn definitions() -> Vec<Value> {
        vec![
            json!({
                "name": "brain_create_note",
                "description": "Create a note in the knowledge graph.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "content"],
                    "properties": {
                        "title":   { "type": "string" },
                        "content": { "type": "string" },
                        "tags":    { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            json!({
                "name": "brain_update_note",
                "description": "Update title, content or tags of a note by id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id":      { "type": "string" },
                        "title":   { "type": "string" },
                        "content": { "type": "string" },
                        "tags":    { "type": "array", "items": { "type": "string" } }
                    }
                }
            }),
            json!({
                "name": "brain_search",
                "description": "Full-text search over brain notes.",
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
                "name": "brain_create_task",
                "description": "Create a task, optionally linked to a note.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title"],
                    "properties": {
                        "title":    { "type": "string" },
                        "priority": { "type": "integer", "default": 1 },
                        "note_id":  { "type": "string" },
                        "due_at":   { "type": "string", "description": "ISO-8601 datetime" }
                    }
                }
            }),
            json!({
                "name": "brain_list_tasks",
                "description": "List tasks, optionally filtered by status (pending/in_progress/done/cancelled).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "status": { "type": "string", "enum": ["pending","in_progress","done","cancelled"] }
                    }
                }
            }),
            json!({
                "name": "brain_connect",
                "description": "Create a directed edge between two notes in the knowledge graph.",
                "inputSchema": {
                    "type": "object",
                    "required": ["from_id", "to_id"],
                    "properties": {
                        "from_id":  { "type": "string" },
                        "to_id":    { "type": "string" },
                        "relation": { "type": "string", "default": "related" }
                    }
                }
            }),
            json!({
                "name": "brain_backlinks",
                "description": "Return all notes that link TO the given note id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "brain_graph",
                "description": "Return the ego-graph (root note + connected notes + edges) for a given note id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string" }
                    }
                }
            }),
        ]
    }

    pub async fn call(store: &Mnemos, name: &str, args: Value) -> anyhow::Result<String> {
        match name {
            "brain_create_note" => {
                let title = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing title"))?;
                let content = args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing content"))?;
                let tags: Vec<String> = args
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let note = store.brain().create_note(title, content, tags).await?;
                Ok(serde_json::to_string(&note)?)
            }
            "brain_update_note" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing id"))?;
                let title = args.get("title").and_then(|v| v.as_str());
                let content = args.get("content").and_then(|v| v.as_str());
                let tags: Option<Vec<String>> =
                    args.get("tags").and_then(|v| v.as_array()).map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    });
                let note = store.brain().update_note(id, title, content, tags).await?;
                Ok(serde_json::to_string(&note)?)
            }
            "brain_search" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
                let notes = store.brain().search_notes(query, limit).await?;
                Ok(serde_json::to_string(&notes)?)
            }
            "brain_create_task" => {
                let title = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing title"))?;
                let priority = args.get("priority").and_then(|v| v.as_i64()).unwrap_or(1);
                let note_id = args.get("note_id").and_then(|v| v.as_str());
                let due_at = args
                    .get("due_at")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok());
                let task = store
                    .brain()
                    .create_task(title, priority, note_id, due_at)
                    .await?;
                Ok(serde_json::to_string(&task)?)
            }
            "brain_list_tasks" => {
                let status = args.get("status").and_then(|v| v.as_str());
                let tasks = store.brain().list_tasks(status).await?;
                Ok(serde_json::to_string(&tasks)?)
            }
            "brain_connect" => {
                let from_id = args
                    .get("from_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing from_id"))?;
                let to_id = args
                    .get("to_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing to_id"))?;
                let relation = args
                    .get("relation")
                    .and_then(|v| v.as_str())
                    .unwrap_or("related");
                let edge = store.brain().connect(from_id, to_id, relation).await?;
                Ok(serde_json::to_string(&edge)?)
            }
            "brain_backlinks" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing id"))?;
                let notes = store.brain().backlinks(id).await?;
                Ok(serde_json::to_string(&notes)?)
            }
            "brain_graph" => {
                let id = args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing id"))?;
                let graph = store.brain().graph(id).await?;
                Ok(serde_json::to_string(&graph)?)
            }
            other => anyhow::bail!("unknown brain tool: {other}"),
        }
    }
}
