//! Mnemos HTTP server: REST API for any HTTP client **and** MCP over HTTP for any
//! MCP client that can't spawn a local process (ChatGPT connectors, claude.ai,
//! Gemini, n8n, a Cursor on another machine…).
//!
//! Start with `mnemos serve [--port 3001] [--host 127.0.0.1]`.
//! Optional authentication via `X-Api-Key: <key>` or `Authorization: Bearer <key>`
//! (both accepted everywhere — remote MCP clients only know how to send Bearer).
//! Optional rate limiting via `--rate-limit` (requests per minute per API key).
//!
//! Middleware stack (outer → inner):
//!   TraceLayer  — per-request span (method, path, status, latency)
//!   CorsLayer   — permissive CORS so browser clients work out of the box
//!   rate_limit  — sliding-window per-key limiter on /v1/* and /mcp (bypasses /health)
//!   check_auth  — API-key guard on /v1/* and /mcp handlers
//!
//! Routes:
//!   POST /mcp              — MCP Streamable HTTP transport (stateless JSON-RPC)
//!   GET  /mcp              — 405: no server-initiated stream in this transport
//!   DELETE /mcp            — 204: sessions are stateless, nothing to close
//!   GET  /health
//!   GET  /v1/stats
//!   GET  /v1/facts[?subject=&limit=]        POST /v1/facts
//!   DELETE /v1/facts/:id
//!   GET  /v1/core[?category=&limit=]        POST /v1/core
//!   DELETE /v1/core/:id
//!   GET  /v1/episodes[?session=&limit=]     POST /v1/episodes
//!   GET  /v1/search?q=&k=
//!   GET  /v1/notes[?q=&limit=]             POST /v1/notes
//!   GET  /v1/notes/:id    PUT /v1/notes/:id   DELETE /v1/notes/:id
//!   GET  /v1/tasks[?status=]               POST /v1/tasks
//!   GET  /v1/tasks/:id    PUT /v1/tasks/:id  DELETE /v1/tasks/:id
//!   POST /v1/notes/:id/connect
//!   GET  /v1/notes/:id/backlinks
//!   GET  /v1/notes/:id/graph
//!   DELETE /v1/edges/:id
//!   POST /v1/consolidate
//!   GET  /v1/export        POST /v1/import

use axum::{
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Json, Response},
    routing::{delete, get, post},
    Router,
};
use mnemos::{
    CoreMemory, Edge, Episode, Fact, GraphResult, ImportReport, MnemosExport, MnemosStats, Note,
    Role, SemHit, Task,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

// ── shared state ──────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct S(Arc<Inner>);

pub struct Inner {
    store: mnemos::Mnemos,
    api_key: Option<String>,
    rate_limiter: Option<Arc<RateLimiter>>,
    /// Foto de la configuración con la que arrancó el proceso, para que `/health` pueda
    /// informar de las degradaciones activas sin arrastrar la `App` entera hasta aquí.
    health: crate::health::HealthInputs,
}

// ── rate limiter ─────────────────────────────────────────────────────────────

/// Sliding-window rate limiter. Keyed by API key (or a single global key when
/// auth is disabled). Thread-safe via `Mutex<HashMap>`.
struct RateLimiter {
    windows: Mutex<HashMap<String, VecDeque<Instant>>>,
    per_minute: usize,
}

impl RateLimiter {
    fn new(per_minute: u32) -> Self {
        Self {
            windows: Mutex::new(HashMap::new()),
            per_minute: per_minute as usize,
        }
    }

    /// Returns `true` if the request is allowed; `false` if the key is over-limit.
    fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let window = Duration::from_secs(60);
        let mut map = self.windows.lock().unwrap();
        let q = map.entry(key.to_string()).or_default();
        q.retain(|&t| now.saturating_duration_since(t) < window);
        if q.len() >= self.per_minute {
            return false;
        }
        q.push_back(now);
        true
    }
}

// ── rate limit middleware ─────────────────────────────────────────────────────

/// Applied via `route_layer` so it runs only on matched /v1/* routes.
/// Rate limit key = the provided X-Api-Key value (or "$unauth" when absent).
/// /health is registered outside the route_layer and is never rate-limited.
async fn rate_limit_mw(State(s): State<S>, req: Request, next: Next) -> Response {
    let Some(rl) = s.0.rate_limiter.as_ref() else {
        return next.run(req).await;
    };
    let key = req
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("$unauth")
        .to_string();
    if rl.check(&key) {
        next.run(req).await
    } else {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [("Retry-After", "60")],
            Json(json!({ "error": "rate limit exceeded — try again in 60s" })),
        )
            .into_response()
    }
}

// ── error helpers ─────────────────────────────────────────────────────────────

type ApiResult<T> = Result<Json<T>, ApiErr>;
type ApiErr = (StatusCode, Json<Value>);

fn api_err(code: StatusCode, msg: impl std::fmt::Display) -> ApiErr {
    (code, Json(json!({ "error": msg.to_string() })))
}
fn internal(e: impl std::fmt::Display) -> ApiErr {
    api_err(StatusCode::INTERNAL_SERVER_ERROR, e)
}
fn not_found_err() -> ApiErr {
    api_err(StatusCode::NOT_FOUND, "not found")
}

/// The credential a request carries, whichever header it used. `X-Api-Key` is the
/// REST convention this API started with; `Authorization: Bearer` is the only thing
/// most remote MCP clients (ChatGPT, claude.ai, Gemini) let you configure — so both
/// unlock the same key, on every route.
fn presented_key(headers: &HeaderMap) -> Option<&str> {
    if let Some(k) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        return Some(k);
    }
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
}

fn check_auth(state: &S, headers: &HeaderMap) -> Result<(), ApiErr> {
    if let Some(key) = &state.0.api_key {
        if presented_key(headers) != Some(key.as_str()) {
            return Err(api_err(
                StatusCode::UNAUTHORIZED,
                "invalid or missing API key (X-Api-Key or Authorization: Bearer)",
            ));
        }
    }
    Ok(())
}

// ── serve ─────────────────────────────────────────────────────────────────────

/// Build the state a server runs with. `health` is the snapshot `/health` reports.
pub fn build_state_with_health(
    store: mnemos::Mnemos,
    health: crate::health::HealthInputs,
    api_key: Option<String>,
    rate_limit_rpm: Option<u32>,
) -> S {
    let rate_limiter = rate_limit_rpm.map(|n| Arc::new(RateLimiter::new(n)));
    S(Arc::new(Inner {
        store,
        api_key,
        rate_limiter,
        health,
    }))
}

/// Bind the listening socket. Separated from [`run`] so a caller (the desktop app)
/// can learn *before* spawning anything whether the port was free, and report that
/// to the user instead of discovering it from a task that died in the background.
pub async fn bind(host: &str, port: u16) -> crate::Result<tokio::net::TcpListener> {
    let addr = format!("{host}:{port}");
    tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| crate::error::Error::Other(format!("no se pudo escuchar en {addr}: {e}")))
}

/// Serve `router` on an already-bound listener until `shutdown` resolves.
pub async fn run(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> crate::Result<()> {
    if let Ok(addr) = listener.local_addr() {
        tracing::info!("Mnemos HTTP API + MCP on http://{addr}");
    }
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| crate::error::Error::Other(e.to_string()))?;
    Ok(())
}

/// Start the HTTP server. Blocks until SIGTERM / Ctrl-C.
///
/// - `api_key`: when `Some`, `/v1/*` and `/mcp` require the key
/// - `rate_limit_rpm`: max requests per minute per key; `None` = unlimited
pub async fn serve(
    store: mnemos::Mnemos,
    health: crate::health::HealthInputs,
    host: &str,
    port: u16,
    api_key: Option<String>,
    rate_limit_rpm: Option<u32>,
) -> crate::Result<()> {
    let state = build_state_with_health(store, health, api_key, rate_limit_rpm);
    let listener = bind(host, port).await?;
    if let Some(rpm) = rate_limit_rpm {
        tracing::info!("rate limit: {rpm} req/min per key");
    }
    run(listener, build_router(state), shutdown_signal()).await
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl-C handler");
    };
    #[cfg(unix)]
    {
        let terminate = async {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("failed to install SIGTERM handler")
                .recv()
                .await;
        };
        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate => {}
        }
    }
    #[cfg(not(unix))]
    ctrl_c.await;
}

/// Build the full axum Router. Exposed for integration tests.
pub fn build_router(state: S) -> axum::Router {
    // /v1/* routes — rate-limited + auth-checked
    let v1 = Router::new()
        .route("/v1/stats", get(stats))
        .route("/v1/facts", get(list_facts).post(upsert_fact))
        .route("/v1/facts/:id", delete(delete_fact))
        .route("/v1/core", get(list_core).post(upsert_core))
        .route("/v1/core/:id", delete(delete_core))
        .route("/v1/episodes", get(list_episodes).post(append_episode))
        .route("/v1/search", get(search))
        .route("/v1/notes", get(list_notes).post(create_note))
        .route(
            "/v1/notes/:id",
            get(get_note_handler).put(update_note).delete(delete_note),
        )
        .route("/v1/tasks", get(list_tasks).post(create_task))
        .route(
            "/v1/tasks/:id",
            get(get_task_handler)
                .put(update_task_handler)
                .delete(delete_task_handler),
        )
        .route("/v1/notes/:id/connect", post(connect_notes))
        .route("/v1/notes/:id/backlinks", get(get_backlinks))
        .route("/v1/notes/:id/graph", get(get_graph))
        .route("/v1/edges/:id", delete(delete_edge_handler))
        .route("/v1/consolidate", post(consolidate_handler))
        .route("/v1/export", get(export))
        .route("/v1/import", post(import))
        .route("/mcp", post(mcp_post).get(mcp_get).delete(mcp_delete))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit_mw,
        ));

    Router::new()
        .route("/health", get(health))
        .merge(v1)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Build a testable `S` state directly. Used by integration tests.
pub fn build_state(
    store: mnemos::Mnemos,
    api_key: Option<String>,
    rate_limit_rpm: Option<u32>,
) -> S {
    build_state_with_health(
        store,
        crate::health::HealthInputs::default(),
        api_key,
        rate_limit_rpm,
    )
}

// ── /mcp — Streamable HTTP transport ─────────────────────────────────────────

/// MCP over HTTP, stateless flavour of the Streamable HTTP transport
/// (spec 2025-03-26+): each `POST /mcp` carries one JSON-RPC message (or a batch)
/// and gets its response back as plain JSON. No SSE, no session ids — Mnemos has
/// nothing to push to the client, so the simplest legal shape is also the one
/// every client agrees on. The same `dispatch` that serves stdio serves here, so
/// there is exactly one tool surface to keep correct.
async fn mcp_post(State(s): State<S>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    if let Err(e) = check_auth(&s, &headers) {
        return e.into_response();
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                })),
            )
                .into_response();
        }
    };

    // A notification (no `id`) gets no body back — 202 is what the spec asks for.
    let is_request = |v: &Value| v.get("id").is_some_and(|id| !id.is_null());

    match parsed {
        Value::Array(msgs) => {
            let mut out = Vec::with_capacity(msgs.len());
            for m in msgs {
                if is_request(&m) {
                    out.push(crate::mcp_server::dispatch(&s.0.store, m).await);
                }
            }
            if out.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                Json(Value::Array(out)).into_response()
            }
        }
        m if is_request(&m) => {
            Json(crate::mcp_server::dispatch(&s.0.store, m).await).into_response()
        }
        _ => StatusCode::ACCEPTED.into_response(),
    }
}

/// The transport lets a client open a GET stream for server-initiated messages.
/// Mnemos never initiates any, and the spec says to answer 405 in that case.
async fn mcp_get(State(s): State<S>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&s, &headers) {
        return e.into_response();
    }
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [("Allow", "POST, DELETE")],
        Json(json!({
            "error": "this server has no server-initiated messages; POST JSON-RPC to /mcp"
        })),
    )
        .into_response()
}

/// Clients that track sessions send DELETE when they are done. There is no
/// session state to drop, so acknowledging is the whole job.
async fn mcp_delete(State(s): State<S>, headers: HeaderMap) -> Response {
    if let Err(e) = check_auth(&s, &headers) {
        return e.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

// ── /health ──────────────────────────────────────────────────────────────────

/// Salud del servicio, incluyendo **qué no está haciendo**.
///
/// `status` sigue siendo `ok` mientras el servicio responda: las degradaciones no son
/// caídas, y un monitor no debería avisar a nadie de madrugada porque falte un embedder.
/// Pero salen en el cuerpo, y con eso un panel puede distinguir "vivo" de "vivo y entero"
/// — que es justo lo que antes no se podía saber desde fuera.
async fn health(State(s): State<S>) -> Json<Value> {
    let degradations = crate::health::collect(&s.0.store, &s.0.health).await;
    Json(json!({
        "status": "ok",
        "encrypted": s.0.store.is_encrypted(),
        "version": env!("CARGO_PKG_VERSION"),
        "summary": crate::health::summary(&degradations),
        "degradations": degradations,
    }))
}

// ── /v1/stats ────────────────────────────────────────────────────────────────

async fn stats(State(s): State<S>, headers: HeaderMap) -> ApiResult<MnemosStats> {
    check_auth(&s, &headers)?;
    s.0.store.stats().await.map(Json).map_err(internal)
}

// ── /v1/facts ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct FactsQuery {
    subject: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

async fn list_facts(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<FactsQuery>,
) -> ApiResult<Vec<Fact>> {
    check_auth(&s, &headers)?;
    let facts = if let Some(subj) = &q.subject {
        s.0.store.warm().by_subject(subj).await.map_err(internal)?
    } else {
        s.0.store
            .warm()
            .page(q.limit.clamp(1, 1000), 0)
            .await
            .map_err(internal)?
    };
    Ok(Json(facts))
}

#[derive(Deserialize)]
struct FactBody {
    subject: String,
    predicate: String,
    object: String,
    #[serde(default = "one_f32")]
    confidence: f32,
    source_session: Option<String>,
    #[serde(default = "http_agent")]
    source_agent: String,
    #[serde(default = "one_f32")]
    trust_level: f32,
}

async fn upsert_fact(
    State(s): State<S>,
    headers: HeaderMap,
    Json(b): Json<FactBody>,
) -> ApiResult<Fact> {
    check_auth(&s, &headers)?;
    let mut f = Fact::new(&b.subject, &b.predicate, &b.object);
    f.confidence = b.confidence.clamp(0.0, 1.0);
    f.source_session = b.source_session;
    f.source_agent = b.source_agent;
    f.trust_level = b.trust_level.clamp(0.0, 1.0);
    s.0.store.upsert_fact(f).await.map(Json).map_err(internal)
}

async fn delete_fact(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    check_auth(&s, &headers)?;
    s.0.store.forget_fact(&id).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── /v1/core ─────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct CoreQuery {
    category: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

async fn list_core(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<CoreQuery>,
) -> ApiResult<Vec<CoreMemory>> {
    check_auth(&s, &headers)?;
    s.0.store
        .cold()
        .list_core_page(q.category.as_deref(), q.limit.clamp(1, 1000), 0)
        .await
        .map(Json)
        .map_err(internal)
}

#[derive(Deserialize)]
struct CoreBody {
    category: String,
    content: String,
    #[serde(default = "default_importance")]
    importance: f32,
    source_session: Option<String>,
    #[serde(default = "http_agent")]
    source_agent: String,
    #[serde(default = "one_f32")]
    trust_level: f32,
}

async fn upsert_core(
    State(s): State<S>,
    headers: HeaderMap,
    Json(b): Json<CoreBody>,
) -> ApiResult<CoreMemory> {
    check_auth(&s, &headers)?;
    s.0.store
        .put_core_with_source(
            &b.category,
            &b.content,
            b.importance.clamp(0.0, 1.0),
            b.source_session.as_deref(),
            &b.source_agent,
            b.trust_level.clamp(0.0, 1.0),
        )
        .await
        .map(Json)
        .map_err(internal)
}

async fn delete_core(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    check_auth(&s, &headers)?;
    s.0.store.forget_core(&id).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── /v1/episodes ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct EpisodesQuery {
    #[serde(default = "default_session")]
    session: String,
    #[serde(default = "default_limit")]
    limit: i64,
}

async fn list_episodes(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<EpisodesQuery>,
) -> ApiResult<Vec<Episode>> {
    check_auth(&s, &headers)?;
    s.0.store
        .hot()
        .recent(&q.session, q.limit.clamp(1, 500))
        .await
        .map(Json)
        .map_err(internal)
}

#[derive(Deserialize)]
struct EpisodeBody {
    #[serde(default = "default_session")]
    session_id: String,
    #[serde(default = "default_role_str")]
    role: String,
    content: String,
}

async fn append_episode(
    State(s): State<S>,
    headers: HeaderMap,
    Json(b): Json<EpisodeBody>,
) -> ApiResult<Episode> {
    check_auth(&s, &headers)?;
    let role = Role::parse_role(&b.role).unwrap_or(Role::User);
    let ep = Episode::new(&b.session_id, role, b.content);
    s.0.store.hot().append(ep).await.map(Json).map_err(internal)
}

// ── /v1/search ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default = "default_k")]
    k: usize,
}

#[derive(Serialize)]
struct SearchResults {
    facts: Vec<SemHit>,
    core: Vec<SemHit>,
    notes: Vec<Note>,
}

async fn search(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> ApiResult<SearchResults> {
    check_auth(&s, &headers)?;
    let k = q.k.clamp(1, 50);
    // `recall_*`, no `hybrid_search_*`: la diferencia es que esto registra calor de
    // uso (ver crates/mnemos/src/recall.rs). Antes de este cambio, /v1/search y las
    // tools MCP —el camino real por el que un agente recupera memoria— llamaban a la
    // función pura, así que el calor LFRU que decide qué se promociona a Cold nunca
    // se alimentaba de uso de verdad, solo de lo que pasara por la GUI de Tauri.
    // `cache_route` se queda apagado (comportamiento por defecto): esto no cambia el
    // ranking, solo empieza a contar quién lo usa.
    let opts = mnemos::RecallOptions {
        k,
        touch: true,
        ..Default::default()
    };
    let facts =
        s.0.store
            .recall_facts(&q.q, &opts)
            .await
            .map_err(internal)?
            .hits;
    let core =
        s.0.store
            .recall_core(&q.q, &opts)
            .await
            .map_err(internal)?
            .hits;
    let notes =
        s.0.store
            .brain()
            .search_notes(&q.q, k as i64)
            .await
            .map_err(internal)?;
    Ok(Json(SearchResults { facts, core, notes }))
}

// ── /v1/notes ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct NotesQuery {
    q: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

async fn list_notes(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<NotesQuery>,
) -> ApiResult<Vec<Note>> {
    check_auth(&s, &headers)?;
    let notes = if let Some(query) = &q.q {
        s.0.store
            .brain()
            .search_notes(query, q.limit.clamp(1, 500))
            .await
            .map_err(internal)?
    } else {
        s.0.store.brain().all_notes().await.map_err(internal)?
    };
    Ok(Json(notes))
}

#[derive(Deserialize)]
struct NoteBody {
    title: String,
    content: String,
    #[serde(default)]
    tags: Vec<String>,
}

async fn create_note(
    State(s): State<S>,
    headers: HeaderMap,
    Json(b): Json<NoteBody>,
) -> ApiResult<Note> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .create_note(&b.title, &b.content, b.tags)
        .await
        .map(Json)
        .map_err(internal)
}

async fn get_note_handler(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Note> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .get_note(&id)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or_else(not_found_err)
}

#[derive(Deserialize)]
struct NoteUpdate {
    title: Option<String>,
    content: Option<String>,
    tags: Option<Vec<String>>,
}

async fn update_note(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<NoteUpdate>,
) -> ApiResult<Note> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .update_note(&id, b.title.as_deref(), b.content.as_deref(), b.tags)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or_else(not_found_err)
}

async fn delete_note(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    check_auth(&s, &headers)?;
    s.0.store.brain().delete_note(&id).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── /v1/tasks ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct TasksQuery {
    status: Option<String>,
}

async fn list_tasks(
    State(s): State<S>,
    headers: HeaderMap,
    Query(q): Query<TasksQuery>,
) -> ApiResult<Vec<Task>> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .list_tasks(q.status.as_deref())
        .await
        .map(Json)
        .map_err(internal)
}

#[derive(Deserialize)]
struct NewTask {
    title: String,
    #[serde(default = "default_priority")]
    priority: i64,
    note_id: Option<String>,
    due_at: Option<String>,
}

fn default_priority() -> i64 {
    1
}

async fn create_task(
    State(s): State<S>,
    headers: HeaderMap,
    Json(b): Json<NewTask>,
) -> ApiResult<Task> {
    check_auth(&s, &headers)?;
    let due_at = b
        .due_at
        .as_deref()
        .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok());
    s.0.store
        .brain()
        .create_task(&b.title, b.priority, b.note_id.as_deref(), due_at)
        .await
        .map(Json)
        .map_err(internal)
}

#[derive(Deserialize)]
struct TaskUpdate {
    status: Option<String>,
    title: Option<String>,
}

async fn update_task_handler(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<TaskUpdate>,
) -> ApiResult<Task> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .update_task(&id, b.title.as_deref(), b.status.as_deref(), None)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or_else(not_found_err)
}

async fn get_task_handler(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Task> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .list_tasks(None)
        .await
        .map_err(internal)?
        .into_iter()
        .find(|t| t.id == id)
        .map(Json)
        .ok_or_else(not_found_err)
}

async fn delete_task_handler(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    check_auth(&s, &headers)?;
    s.0.store.brain().delete_task(&id).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── /v1/notes/:id/connect|backlinks|graph ────────────────────────────────────

#[derive(Deserialize)]
struct ConnectBody {
    to_id: String,
    #[serde(default = "default_relation")]
    relation: String,
}

fn default_relation() -> String {
    "related".into()
}

async fn connect_notes(
    State(s): State<S>,
    headers: HeaderMap,
    Path(from_id): Path<String>,
    Json(b): Json<ConnectBody>,
) -> ApiResult<Edge> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .connect(&from_id, &b.to_id, &b.relation)
        .await
        .map(Json)
        .map_err(internal)
}

async fn get_backlinks(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Vec<Note>> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .backlinks(&id)
        .await
        .map(Json)
        .map_err(internal)
}

async fn get_graph(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<GraphResult> {
    check_auth(&s, &headers)?;
    s.0.store
        .brain()
        .graph(&id)
        .await
        .map(Json)
        .map_err(internal)
}

// ── /v1/edges/:id ────────────────────────────────────────────────────────────

async fn delete_edge_handler(
    State(s): State<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    check_auth(&s, &headers)?;
    s.0.store.brain().delete_edge(&id).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── /v1/consolidate ───────────────────────────────────────────────────────────

async fn consolidate_handler(State(s): State<S>, headers: HeaderMap) -> ApiResult<Value> {
    check_auth(&s, &headers)?;
    use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
    let c = Consolidator::new(s.0.store.clone(), HeuristicSynthesizer);
    let report = c.run_once().await.map_err(internal)?;
    Ok(Json(json!({
        "episodes_processed": report.episodes_processed,
        "facts_created": report.facts_created,
        "episodes_purged": report.episodes_purged,
        "cores_promoted": report.cores_promoted,
    })))
}

// ── /v1/export  /v1/import ───────────────────────────────────────────────────

async fn export(State(s): State<S>, headers: HeaderMap) -> ApiResult<MnemosExport> {
    check_auth(&s, &headers)?;
    s.0.store.export().await.map(Json).map_err(internal)
}

async fn import(
    State(s): State<S>,
    headers: HeaderMap,
    Json(body): Json<MnemosExport>,
) -> ApiResult<ImportReport> {
    check_auth(&s, &headers)?;
    s.0.store.import(body).await.map(Json).map_err(internal)
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn default_limit() -> i64 {
    100
}
fn default_k() -> usize {
    10
}
fn default_session() -> String {
    "default".into()
}
fn default_role_str() -> String {
    "user".into()
}
fn default_importance() -> f32 {
    0.7
}
fn one_f32() -> f32 {
    1.0
}
fn http_agent() -> String {
    "http".into()
}
