//! Integration tests for the HTTP REST API.
//! Uses tower's ServiceExt to drive the axum Router in-process — no port binding.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use mnemos::MnemosConfig;
use mnemos_core::http_server::{build_router, build_state};
use serde_json::Value;
use std::path::PathBuf;
use tempfile::TempDir;
use tower::ServiceExt; // for .oneshot()

// ── helpers ──────────────────────────────────────────────────────────────────

async fn fresh_store(dir: &TempDir) -> mnemos::Mnemos {
    let cfg = MnemosConfig {
        data_dir: PathBuf::from(dir.path()),
        ..Default::default()
    };
    mnemos::Mnemos::open(cfg).await.expect("open store")
}

async fn body_json(body: Body) -> Value {
    let bytes = body.collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn get_auth(uri: &str, key: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("x-api-key", key)
        .body(Body::empty())
        .unwrap()
}

fn post_json(uri: &str, body: impl serde::Serialize) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

// ── /health ───────────────────────────────────────────────────────────────────

#[tokio::test]
async fn health_returns_ok_without_auth() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, Some("secret".into()), None));

    let resp = app.oneshot(get("/health")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let json = body_json(resp.into_body()).await;
    assert_eq!(json["status"], "ok");
}

// ── auth guard ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn v1_requires_api_key_when_set() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, Some("mykey".into()), None));

    let resp = app.oneshot(get("/v1/stats")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn v1_accepts_correct_api_key() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, Some("mykey".into()), None));

    let resp = app.oneshot(get_auth("/v1/stats", "mykey")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn v1_rejects_wrong_api_key() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, Some("mykey".into()), None));

    let resp = app
        .oneshot(get_auth("/v1/stats", "wrongkey"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn v1_open_when_no_key_configured() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    let resp = app.oneshot(get("/v1/stats")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

// ── /v1/stats ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn stats_returns_counts() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    let resp = app.oneshot(get("/v1/stats")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let json = body_json(resp.into_body()).await;
    assert!(json["facts"].is_number());
    assert!(json["core_memories"].is_number());
    assert!(json["episodes"].is_number());
}

// ── /v1/facts ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn facts_crud_roundtrip() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    // Empty list initially
    let resp = app.clone().oneshot(get("/v1/facts")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp.into_body()).await;
    assert_eq!(json.as_array().unwrap().len(), 0);

    // POST a fact
    let resp = app
        .clone()
        .oneshot(post_json(
            "/v1/facts",
            serde_json::json!({
                "subject": "Alice",
                "predicate": "likes",
                "object": "Rust",
                "confidence": 0.9
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let created = body_json(resp.into_body()).await;
    let id = created["id"].as_str().unwrap().to_string();

    // GET list should include it
    let resp = app.clone().oneshot(get("/v1/facts")).await.unwrap();
    let json = body_json(resp.into_body()).await;
    let arr = json.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["subject"], "Alice");

    // DELETE — 204 No Content
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/v1/facts/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(resp.status().is_success());

    // Gone
    let resp = app.oneshot(get("/v1/facts")).await.unwrap();
    let json = body_json(resp.into_body()).await;
    assert_eq!(json.as_array().unwrap().len(), 0);
}

// ── rate limiter ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn rate_limiter_returns_429_after_limit() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    // Limit to 3 req/min
    let app = build_router(build_state(store, None, Some(3)));

    let mut last_status = StatusCode::OK;
    for _ in 0..5 {
        let resp = app.clone().oneshot(get("/v1/stats")).await.unwrap();
        last_status = resp.status();
    }
    assert_eq!(last_status, StatusCode::TOO_MANY_REQUESTS);
}

// ── /v1/search ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn search_returns_empty_for_empty_store() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    let resp = app.oneshot(get("/v1/search?q=anything&k=5")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp.into_body()).await;
    assert!(json["facts"].as_array().unwrap().is_empty());
}

/// `/v1/search` tiene que registrar calor de uso, no solo devolver resultados.
///
/// Antes de esto, `/v1/search` llamaba a `hybrid_search_facts` —la función pura,
/// sin efectos— así que ningún cliente HTTP alimentaba el calor LFRU que decide qué
/// se promociona a Cold: solo la GUI de Tauri lo hacía. `Mnemos` es barato de clonar
/// (comparte el pool), así que se guarda un handle antes de construir el router para
/// poder inspeccionar el calor después de la petición.
#[tokio::test]
async fn search_registers_usage_heat() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let heat_handle = store.clone();
    let fact = store.learn_fact("user", "prefiere", "Rust").await.unwrap();
    let app = build_router(build_state(store, None, None));

    let resp = app.oneshot(get("/v1/search?q=Rust&k=5")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let heat = heat_handle
        .heat()
        .get_many(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
        .await
        .unwrap();
    assert!(
        heat.get(&fact.id).is_some_and(|h| h.heat > 0),
        "buscar por HTTP debe sumar calor al fact devuelto"
    );
}

// ── /v1/tasks ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn tasks_crud_and_get_by_id() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    // Create
    let resp = app
        .clone()
        .oneshot(post_json(
            "/v1/tasks",
            serde_json::json!({ "title": "Write tests" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let task = body_json(resp.into_body()).await;
    let id = task["id"].as_str().unwrap().to_string();

    // GET by id
    let resp = app
        .clone()
        .oneshot(get(&format!("/v1/tasks/{id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let fetched = body_json(resp.into_body()).await;
    assert_eq!(fetched["title"], "Write tests");

    // List with status filter
    let resp = app
        .clone()
        .oneshot(get("/v1/tasks?status=pending"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let tasks = body_json(resp.into_body()).await;
    assert!(!tasks.as_array().unwrap().is_empty());

    // Delete
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(axum::http::Method::DELETE)
                .uri(format!("/v1/tasks/{id}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(resp.status().is_success());
}

// ── /v1/notes graph ───────────────────────────────────────────────────────────

#[tokio::test]
async fn notes_connect_backlinks_graph() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    // Create two notes
    let resp = app
        .clone()
        .oneshot(post_json(
            "/v1/notes",
            serde_json::json!({ "title": "A", "content": "Note A" }),
        ))
        .await
        .unwrap();
    let note_a = body_json(resp.into_body()).await;
    let id_a = note_a["id"].as_str().unwrap().to_string();

    let resp = app
        .clone()
        .oneshot(post_json(
            "/v1/notes",
            serde_json::json!({ "title": "B", "content": "Note B" }),
        ))
        .await
        .unwrap();
    let note_b = body_json(resp.into_body()).await;
    let id_b = note_b["id"].as_str().unwrap().to_string();

    // Connect A → B
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/v1/notes/{id_a}/connect"),
            serde_json::json!({ "to_id": id_b, "relation": "links_to" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let edge = body_json(resp.into_body()).await;
    let edge_id = edge["id"].as_str().unwrap().to_string();
    assert_eq!(edge["relation"], "links_to");

    // Backlinks of B should include A
    let resp = app
        .clone()
        .oneshot(get(&format!("/v1/notes/{id_b}/backlinks")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let backlinks = body_json(resp.into_body()).await;
    let arr = backlinks.as_array().unwrap();
    assert!(arr.iter().any(|n| n["id"] == id_a.as_str()));

    // Graph of A
    let resp = app
        .clone()
        .oneshot(get(&format!("/v1/notes/{id_a}/graph")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let graph = body_json(resp.into_body()).await;
    assert_eq!(graph["root"]["id"], id_a.as_str());
    assert!(!graph["edges"].as_array().unwrap().is_empty());

    // Delete edge
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(axum::http::Method::DELETE)
                .uri(format!("/v1/edges/{edge_id}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(resp.status().is_success());
}

// ── /v1/consolidate ──────────────────────────────────────────────────────────

#[tokio::test]
async fn consolidate_endpoint_runs() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let app = build_router(build_state(store, None, None));

    let resp = app
        .oneshot(
            Request::builder()
                .method(axum::http::Method::POST)
                .uri("/v1/consolidate")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let report = body_json(resp.into_body()).await;
    assert!(report["episodes_processed"].is_number());
}

// ── /v1/search includes notes ─────────────────────────────────────────────────

#[tokio::test]
async fn search_includes_notes() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    store
        .brain()
        .create_note("Rust memory model", "Ownership and borrowing rules", vec![])
        .await
        .unwrap();
    let app = build_router(build_state(store, None, None));

    let resp = app.oneshot(get("/v1/search?q=rust&k=5")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp.into_body()).await;
    assert!(json["facts"].is_array());
    assert!(json["core"].is_array());
    assert!(json["notes"].is_array());
    assert!(!json["notes"].as_array().unwrap().is_empty());
}

// ── /v1/export + /v1/import ───────────────────────────────────────────────────

#[tokio::test]
async fn export_import_roundtrip() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    store.learn_fact("Bob", "works_at", "Acme").await.unwrap();
    let app = build_router(build_state(store, None, None));

    // Export
    let resp = app.clone().oneshot(get("/v1/export")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let export_payload = body_json(resp.into_body()).await;
    assert_eq!(export_payload["facts"].as_array().unwrap().len(), 1);

    // Import into fresh store via HTTP
    let dir2 = TempDir::new().unwrap();
    let store2 = fresh_store(&dir2).await;
    let app2 = build_router(build_state(store2, None, None));

    let resp = app2
        .oneshot(post_json("/v1/import", export_payload))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let report = body_json(resp.into_body()).await;
    assert_eq!(report["facts_added"], 1);
}

// ── /mcp — MCP over HTTP ─────────────────────────────────────────────────────

fn mcp(body: serde_json::Value) -> Request<Body> {
    post_json("/mcp", body)
}

fn mcp_bearer(body: serde_json::Value, key: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

#[tokio::test]
async fn mcp_initialize_over_http_answers_like_stdio() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));
    let res = app
        .oneshot(mcp(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}
        })))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res.into_body()).await;
    assert_eq!(v["jsonrpc"], "2.0");
    assert_eq!(v["id"], 1);
    assert_eq!(v["result"]["serverInfo"]["name"], "mnemos");
    assert!(v["result"]["capabilities"]["tools"].is_object());
}

#[tokio::test]
async fn mcp_tools_call_writes_and_reads_the_same_store_as_rest() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));

    let res = app
        .clone()
        .oneshot(mcp(serde_json::json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "mnemos_remember", "arguments": {
                "category": "identity", "content": "el usuario programa en Rust", "importance": 0.9
            }}
        })))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res.into_body()).await;
    assert_eq!(v["result"]["isError"], false, "{v}");

    // Lo que entró por MCP sale por REST: es el mismo store.
    let res = app.oneshot(get("/v1/core")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res.into_body()).await;
    let list = v.as_array().expect("array");
    assert!(list
        .iter()
        .any(|c| c["content"].as_str().unwrap_or("").contains("Rust")));
}

#[tokio::test]
async fn mcp_notifications_get_202_and_no_body() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));
    let res = app
        .oneshot(mcp(
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.is_empty());
}

#[tokio::test]
async fn mcp_batch_answers_only_the_requests() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));
    let res = app
        .oneshot(mcp(serde_json::json!([
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": "a", "method": "ping"},
            {"jsonrpc": "2.0", "id": "b", "method": "tools/list"}
        ])))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res.into_body()).await;
    let arr = v.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], "a");
    assert!(arr[1]["result"]["tools"].as_array().unwrap().len() > 10);
}

#[tokio::test]
async fn mcp_parse_error_is_a_jsonrpc_error_with_400() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let v = body_json(res.into_body()).await;
    assert_eq!(v["error"]["code"], -32700);
}

#[tokio::test]
async fn mcp_requires_the_key_and_accepts_bearer() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(
        fresh_store(&dir).await,
        Some("s3cret".into()),
        None,
    ));
    let ping = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});

    let res = app.clone().oneshot(mcp(ping.clone())).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .clone()
        .oneshot(mcp_bearer(ping.clone(), "wrong"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app
        .clone()
        .oneshot(mcp_bearer(ping, "s3cret"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Bearer también abre el REST, no solo /mcp.
    let req = Request::builder()
        .method(Method::GET)
        .uri("/v1/stats")
        .header(header::AUTHORIZATION, "Bearer s3cret")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // …y la cabecera de siempre sigue funcionando.
    let res = app.oneshot(get_auth("/v1/stats", "s3cret")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn mcp_get_is_405_and_delete_is_204() {
    let dir = TempDir::new().unwrap();
    let app = build_router(build_state(fresh_store(&dir).await, None, None));
    let res = app.clone().oneshot(get("/mcp")).await.unwrap();
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    let req = Request::builder()
        .method(Method::DELETE)
        .uri("/mcp")
        .body(Body::empty())
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}

// ─────────────────────────────────────────────────────────────────────────────
// Sin clave, el servidor solo responde a esta máquina y nunca a una web ajena
// ─────────────────────────────────────────────────────────────────────────────

fn with_headers(uri: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut b = Request::builder().method(Method::GET).uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::empty()).unwrap()
}

async fn status_of(key: Option<&str>, req: Request<Body>) -> StatusCode {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let state = mnemos_core::http_server::build_state(store, key.map(String::from), None);
    mnemos_core::http_server::build_router(state)
        .oneshot(req)
        .await
        .unwrap()
        .status()
}

/// El ataque que estaba abierto: una página cualquiera pidiendo la memoria entera.
#[tokio::test]
async fn a_web_page_cannot_read_an_unkeyed_server() {
    let req = with_headers(
        "/v1/export",
        &[
            ("host", "127.0.0.1:3001"),
            ("origin", "https://evil.example"),
        ],
    );
    assert_eq!(status_of(None, req).await, StatusCode::FORBIDDEN);

    let req = with_headers(
        "/v1/export",
        &[("host", "127.0.0.1:3001"), ("sec-fetch-site", "cross-site")],
    );
    assert_eq!(status_of(None, req).await, StatusCode::FORBIDDEN);
}

/// DNS rebinding: sin `Origin`, pero el `Host` no es esta máquina.
#[tokio::test]
async fn a_foreign_host_header_is_refused_on_an_unkeyed_server() {
    let req = with_headers("/v1/export", &[("host", "evil.example:3001")]);
    assert_eq!(status_of(None, req).await, StatusCode::FORBIDDEN);
    let req = with_headers("/v1/stats", &[("host", "127.0.0.1.evil.example")]);
    assert_eq!(status_of(None, req).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn local_clients_still_use_an_unkeyed_server() {
    for headers in [
        &[("host", "127.0.0.1:3001")][..],
        &[("host", "localhost:3001")][..],
        &[("host", "[::1]:3001")][..],
        &[
            ("host", "localhost:3001"),
            ("origin", "http://localhost:5173"),
        ][..],
        &[][..],
    ] {
        let req = with_headers("/v1/stats", headers);
        assert_eq!(status_of(None, req).await, StatusCode::OK, "{headers:?}");
    }
}

/// Con clave, quien la tiene entra desde donde sea; quien no, no entra.
#[tokio::test]
async fn a_keyed_server_answers_any_origin_that_has_the_key() {
    let remote = [
        ("host", "mnemos.example"),
        ("origin", "https://chat.example"),
    ];
    let mut with_key = remote.to_vec();
    with_key.push(("authorization", "Bearer secreta"));
    assert_eq!(
        status_of(Some("secreta"), with_headers("/v1/stats", &with_key)).await,
        StatusCode::OK
    );
    assert_eq!(
        status_of(Some("secreta"), with_headers("/v1/stats", &remote)).await,
        StatusCode::UNAUTHORIZED
    );
    let mut wrong = remote.to_vec();
    wrong.push(("x-api-key", "secret"));
    assert_eq!(
        status_of(Some("secreta"), with_headers("/v1/stats", &wrong)).await,
        StatusCode::UNAUTHORIZED
    );
}

/// Probar claves se agota, y no le gasta el cupo a quien sí tiene la buena.
#[tokio::test]
async fn failed_keys_are_rate_limited_apart_from_the_real_one() {
    let dir = TempDir::new().unwrap();
    let store = fresh_store(&dir).await;
    let state = mnemos_core::http_server::build_state(store, Some("secreta".into()), Some(2));
    let router = mnemos_core::http_server::build_router(state);
    let call = |key: String| {
        let router = router.clone();
        async move {
            router
                .oneshot(get_auth("/v1/stats", &key))
                .await
                .unwrap()
                .status()
        }
    };
    // Cada intento con una clave distinta: antes cada una abría su propio cupo.
    assert_eq!(call("a".into()).await, StatusCode::UNAUTHORIZED);
    assert_eq!(call("b".into()).await, StatusCode::UNAUTHORIZED);
    assert_eq!(call("c".into()).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(call("secreta".into()).await, StatusCode::OK);
}

#[test]
fn serving_off_loopback_requires_a_key() {
    use mnemos_core::http_server::require_key_off_loopback as check;
    assert!(check("127.0.0.1", None).is_ok());
    assert!(check("localhost", None).is_ok());
    assert!(check("0.0.0.0", None).is_err());
    assert!(check("0.0.0.0", Some("  ")).is_err());
    assert!(check("0.0.0.0", Some("secreta")).is_ok());
    assert!(check("192.168.1.10", None).is_err());
}
