//! Mnemos HTTP server: REST API for any HTTP client **and** MCP over HTTP for any
//! MCP client that can't spawn a local process (ChatGPT connectors, claude.ai,
//! Gemini, n8n, a Cursor on another machine…).
//!
//! Start with `mnemos serve [--port 3001] [--host 127.0.0.1]`.
//! Authentication via `X-Api-Key: <key>` or `Authorization: Bearer <key>` (both accepted
//! everywhere — remote MCP clients only know how to send Bearer). Without a key the
//! server only answers on loopback, and only to requests that do not come from a web
//! page or through a foreign hostname (see [`guard_mw`]).
//! Optional rate limiting via `--rate-limit` (requests per minute).
//!
//! Middleware stack (outer → inner):
//!   TraceLayer  — per-request span (method, path, status, latency)
//!   CorsLayer   — any origin with a key; only loopback origins without one
//!   guard       — Host/Origin check, then API key, then rate limit, on /v1/* and /mcp
//!   check_auth  — API-key guard repeated in each handler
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
use tower_http::{
    cors::{AllowOrigin, Any, CorsLayer},
    trace::TraceLayer,
};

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

// ── guard middleware ──────────────────────────────────────────────────────────

/// Mensajes de un lote MCP como mucho. Sin tope, un solo POST podía pedir miles de
/// operaciones seguidas.
const MAX_MCP_BATCH: usize = 100;

/// `true` si `host` (con o sin puerto) es esta máquina.
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':')
            .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
            .map_or(host, |(h, _)| h)
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `true` si `origin` (`http://localhost:5173`) es una página servida desde esta máquina.
fn is_loopback_origin(origin: &str) -> bool {
    origin
        .split_once("://")
        .is_some_and(|(_, rest)| is_loopback_host(rest.split('/').next().unwrap_or("")))
}

/// Compara dos claves sin que el tiempo que tarda delate cuántos caracteres coinciden.
fn same_key(presented: &str, expected: &str) -> bool {
    let (a, b) = (presented.as_bytes(), expected.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

/// Sin clave, ¿puede pasar esta petición? Solo si no llega de una página web ajena ni
/// a través de un nombre que no es esta máquina.
///
/// Un servidor sin clave en `127.0.0.1` no está «solo al alcance del usuario»: cualquier
/// página abierta en su navegador puede pedirle cosas. Antes, con CORS abierto del todo,
/// un `fetch('http://127.0.0.1:3001/v1/export')` desde cualquier web devolvía la memoria
/// entera, y un POST escribía hechos en ella.
///
/// - `Origin` ajeno: lo manda el navegador en toda petición entre sitios. Se rechaza.
/// - `Host` ajeno: es lo que delata un DNS rebinding (la página es de `evil.com`, que
///   de pronto resuelve a 127.0.0.1; el navegador cree que es el mismo sitio y no manda
///   `Origin`, pero `Host` sigue diciendo `evil.com`).
///
/// Sin cabecera `Host` no hay navegador que valga (HTTP/1.1 la exige), así que pasa.
fn open_request_is_local(headers: &HeaderMap) -> bool {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if header("host").is_some_and(|h| !is_loopback_host(h)) {
        return false;
    }
    if header("origin").is_some_and(|o| !is_loopback_origin(o)) {
        return false;
    }
    !header("sec-fetch-site").is_some_and(|s| s.eq_ignore_ascii_case("cross-site"))
}

/// Guarda de `/v1/*` y `/mcp`: procedencia, clave y límite, en ese orden.
///
/// El límite va **después** de la clave. Antes iba delante y contaba por el valor crudo
/// de `X-Api-Key`: cada clave inventada abría un cubo nuevo —memoria sin tope, y un
/// atacante esquivaba el límite cambiando de clave—, y quien mandaba la suya por
/// `Authorization: Bearer` compartía cubo con todos los no autenticados. Ahora hay dos
/// cubos: el de quien se ha identificado y el de los intentos fallidos.
async fn guard_mw(State(s): State<S>, req: Request, next: Next) -> Response {
    let limited = || {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [("Retry-After", "60")],
            Json(json!({ "error": "rate limit exceeded — try again in 60s" })),
        )
            .into_response()
    };
    let allowed = |bucket: &str| s.0.rate_limiter.as_ref().is_none_or(|rl| rl.check(bucket));
    match &s.0.api_key {
        None => {
            if !open_request_is_local(req.headers()) {
                return api_err(
                    StatusCode::FORBIDDEN,
                    "this server has no API key, so it only answers local, same-site requests. \
                     Set http_api_key (or MNEMOS_HTTP_KEY) to use it from a browser or another host",
                )
                .into_response();
            }
            if !allowed("$open") {
                return limited();
            }
        }
        Some(key) => {
            if !presented_key(req.headers()).is_some_and(|k| same_key(k, key)) {
                // Los intentos fallidos tienen su propio cubo: probar claves también
                // se agota, sin gastar el cupo de quien sí la tiene.
                if !allowed("$bad") {
                    return limited();
                }
                return api_err(
                    StatusCode::UNAUTHORIZED,
                    "invalid or missing API key (X-Api-Key or Authorization: Bearer)",
                )
                .into_response();
            }
            if !allowed("$key") {
                return limited();
            }
        }
    }
    next.run(req).await
}

/// CORS según haya clave. Con clave, cualquier origen: la clave es la que protege, y un
/// cliente web legítimo la manda. Sin clave, solo páginas servidas desde esta máquina.
fn cors(has_key: bool) -> CorsLayer {
    let layer = CorsLayer::new().allow_methods(Any).allow_headers(Any);
    if has_key {
        layer.allow_origin(Any)
    } else {
        layer.allow_origin(AllowOrigin::predicate(|origin, _| {
            origin.to_str().is_ok_and(is_loopback_origin)
        }))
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
        if !presented_key(headers).is_some_and(|k| same_key(k, key)) {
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

/// Escuchar fuera de esta máquina sin clave es dejar la memoria abierta a la red.
pub fn require_key_off_loopback(host: &str, api_key: Option<&str>) -> crate::Result<()> {
    if is_loopback_host(host) || api_key.is_some_and(|k| !k.trim().is_empty()) {
        return Ok(());
    }
    Err(crate::error::Error::Other(format!(
        "no se sirve en {host} sin clave: cualquiera en la red leería y escribiría la \
         memoria. Pon `http_api_key` en el config (o MNEMOS_HTTP_KEY), o usa 127.0.0.1"
    )))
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
    require_key_off_loopback(host, api_key.as_deref())?;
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
            guard_mw,
        ));

    Router::new()
        .route("/health", get(health))
        .merge(v1)
        .layer(cors(state.0.api_key.is_some()))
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
            if msgs.len() > MAX_MCP_BATCH {
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("batch too large: at most {MAX_MCP_BATCH} messages"),
                )
                .into_response();
            }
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
        "episodes_archived": report.episodes_archived,
        "facts_superseded": report.facts_superseded,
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
