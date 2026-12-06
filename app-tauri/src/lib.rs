//! Mnemos desktop app — Tauri 2 backend.
//!
//! Exposes the agent + memory + skills via IPC and emits streaming chat events.

use agent_core::AgentStreamEvent;
use futures::StreamExt;
use mnemos_core::{App, AppConfig};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};
use tokio::sync::Mutex;

struct AppState {
    app: Mutex<Option<Arc<App>>>,
    /// Servidor HTTP (REST + MCP) en proceso, si está encendido. Vive aquí y no en
    /// `App` porque sobrevive a un `save_config` (que reconstruye la `App`) — se
    /// reengancha al store nuevo en vez de morir con el viejo.
    http: Mutex<Option<HttpHandle>>,
}

/// Un servidor HTTP en marcha: lo que hace falta para describirlo y para pararlo.
struct HttpHandle {
    host: String,
    port: u16,
    api_key: Option<String>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl HttpHandle {
    fn url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

#[derive(Serialize)]
struct HttpStatus {
    running: bool,
    host: String,
    port: u16,
    /// `http://host:port` — la base; `/mcp` y `/v1/*` cuelgan de aquí.
    url: Option<String>,
    api_key: Option<String>,
    autostart: bool,
}

fn require(app: &Option<Arc<App>>) -> Result<Arc<App>, String> {
    app.as_ref()
        .cloned()
        .ok_or_else(|| "app not booted; call boot first".to_string())
}

#[tauri::command]
async fn boot(state: State<'_, AppState>) -> Result<String, String> {
    let mut guard = state.app.lock().await;
    if guard.is_some() {
        return Ok("already booted".into());
    }
    let cfg = AppConfig::load_or_default(None).map_err(|e| e.to_string())?;
    let app = App::boot(cfg).await.map_err(|e| e.to_string())?;
    let app = Arc::new(app);
    // Trabajo de fondo solo si no hay un daemon que ya lo haga (ver
    // `App::spawn_background_work`).
    app.spawn_background_work().await;
    let autostart = app.config.http_autostart;
    let port = app.config.http_port.unwrap_or(3001);
    let key = app.config.http_api_key.clone();
    *guard = Some(app.clone());
    drop(guard);
    if autostart {
        // Que el servidor no arranque (puerto ocupado, típicamente) no es motivo para
        // dejar la app sin arrancar: se avisa en Conectar, que lo muestra como apagado.
        if let Err(e) = start_http(&state, &app, "127.0.0.1", port, key).await {
            tracing::warn!("http autostart failed: {e}");
        }
    }
    Ok("booted".into())
}

/// Ruta del config, para mostrarla en la pantalla de recuperación de arranque.
/// No requiere `state.app`: tiene que funcionar aunque `boot` haya fallado.
#[tauri::command]
fn config_path() -> String {
    AppConfig::default_path().to_string_lossy().to_string()
}

/// Qué NO está haciendo Mnemos ahora mismo, y por qué (ver `mnemos_core::health`).
///
/// Existía desde la tanda de robustez (`App::degradations`) y no tenía ningún
/// consumidor en la GUI — solo `mnemos doctor` y `/health` lo mostraban. Una app
/// de escritorio que promete memoria persistente y no dice "ahora mismo estoy
/// buscando solo por palabras" deja al usuario deduciendo por qué la búsqueda no
/// encuentra nada.
#[tauri::command]
async fn degradations(
    state: State<'_, AppState>,
) -> Result<Vec<mnemos_core::health::Degradation>, String> {
    let app = require(&*state.app.lock().await)?;
    Ok(app.degradations().await)
}

/// Lee el YAML del config tal cual está en disco, sin pasar por `App::boot`.
///
/// Es lo que permite arreglar un config roto desde la propia app: `get_config`
/// (más abajo) exige un `App` ya arrancado, así que si el arranque falla —clave de
/// cifrado equivocada, YAML mal formado, lo que sea— no había ninguna ruta para ver
/// ni editar el config sin salir a una terminal. Esto no depende de que el arranque
/// haya funcionado.
///
/// Si el fichero no existe todavía (instalación nueva, cero config), no es un error:
/// se devuelve el mismo YAML anotado que genera `mnemos init`, sin escribir nada
/// hasta que el usuario pulse guardar.
#[tauri::command]
fn read_raw_config() -> Result<String, String> {
    read_raw_config_at(&AppConfig::default_path())
}

/// Lógica pura de `read_raw_config`, separada para poder probarla contra un
/// fichero temporal en vez de `AppConfig::default_path()` (el config real).
fn read_raw_config_at(path: &std::path::Path) -> Result<String, String> {
    if path.exists() {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    } else {
        let default = AppConfig::default();
        Ok(mnemos_core::config::annotated_template(
            &default.identity,
            &default.mnemos.data_dir.display().to_string(),
        ))
    }
}

/// Escribe YAML de config crudo, validándolo antes de tocar el fichero real.
///
/// Se valida escribiendo a un fichero temporal y cargándolo con la misma ruta que usa
/// `boot` (`AppConfig::load_or_default`) — así la validación es exactamente la que
/// sufrirá el próximo arranque, no una aproximación. Si no valida, el fichero real no
/// se toca: un YAML roto a medio editar no puede dejar el config peor de lo que
/// estaba. Guarda el texto tal cual (no lo reserializa desde el struct), así que los
/// comentarios del usuario sobreviven.
#[tauri::command]
fn write_raw_config(yaml: String) -> Result<(), String> {
    write_raw_config_at(&AppConfig::default_path(), yaml)
}

/// Lógica pura de `write_raw_config`, separada por la misma razón que
/// [`read_raw_config_at`]: probarla sin arriesgar el config real.
fn write_raw_config_at(path: &std::path::Path, yaml: String) -> Result<(), String> {
    // Nanosegundos + thread id además del pid: dos tests en paralelo validando
    // configs distintos no deben poder pisarse el mismo fichero temporal.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let tmp = std::env::temp_dir().join(format!(
        "mnemos-config-validate-{}-{:?}-{nanos}.yaml",
        std::process::id(),
        std::thread::current().id(),
    ));
    std::fs::write(&tmp, &yaml).map_err(|e| e.to_string())?;
    let validated = AppConfig::load_or_default(Some(&tmp));
    let _ = std::fs::remove_file(&tmp);
    validated.map_err(|e| e.to_string())?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, yaml).map_err(|e| e.to_string())
}

// ── mantenimiento ────────────────────────────────────────────────────────────
//
// `decay`/`reindex`/`backup`/`restore`/`compact`/`sync *`/generar clave: existían
// en el CLI y no tenían equivalente en la GUI — quien solo usara la app de
// escritorio no podía podar, respaldar, sincronizar ni generar una clave de
// cifrado sin bajar a una terminal.

#[tauri::command]
async fn run_decay(state: State<'_, AppState>, dry_run: bool) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let report = app
        .store
        .decay_facts(dry_run)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

/// Reincrusta facts + core con el embedder actual. Hace falta después de cambiar
/// de modelo — sin esto, los vectores del modelo anterior se ignoran en la
/// búsqueda semántica en silencio (ver `crate::health` / `search.stale_vectors`).
#[tauri::command]
async fn run_reindex(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    match app.store.reindex().await {
        Some(report) => serde_json::to_value(report).map_err(|e| e.to_string()),
        None => Err("no hay ningún embedder activo — no hay nada que reincrustar".into()),
    }
}

/// Copia el `.db` a un backup. Mismo comportamiento que `mnemos backup`: una copia
/// de fichero simple, no un volcado transaccional — si hay escrituras en curso en
/// el instante de la copia, el snapshot puede quedar inconsistente. Aceptable para
/// un respaldo manual ocasional; no es lo que usa `sync` (que sí exporta de forma
/// consistente vía `store.export()`).
#[tauri::command]
async fn run_backup(state: State<'_, AppState>, to: Option<String>) -> Result<String, String> {
    let app = require(&*state.app.lock().await)?;
    let src = app.config.mnemos.sqlite_path();
    if !src.exists() {
        return Err(format!("no existe la base de datos: {}", src.display()));
    }
    let dst = match to {
        Some(p) => PathBuf::from(p),
        None => {
            let dir = dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".mnemos")
                .join("backups");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let stamp = chrono::Utc::now().format("%Y-%m-%d_%H%M%S");
            dir.join(format!("mnemos-{stamp}.db"))
        }
    };
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
    Ok(dst.display().to_string())
}

/// Restaura desde un backup. A diferencia del CLI —un proceso nuevo por invocación,
/// sin nada más que cierre— aquí hay un `App` viva con su propio pool SQLite
/// abierto sobre el mismo fichero: copiar encima mientras el pool sigue conectado
/// puede corromper el WAL en curso. Por eso el orden importa: se SUELTA el `App`
/// (cierra el pool), se limpian los sidecars `-wal`/`-shm` del backup viejo, se
/// copia el fichero, y solo entonces se vuelve a arrancar.
#[tauri::command]
async fn run_restore(state: State<'_, AppState>, from: String) -> Result<String, String> {
    let from_path = PathBuf::from(&from);
    if !from_path.exists() {
        return Err(format!("no existe el fichero de backup: {from}"));
    }

    let mut guard = state.app.lock().await;
    let cfg = guard
        .as_ref()
        .map(|a| a.config.clone())
        .ok_or_else(|| "app not booted".to_string())?;
    let db_path = cfg.mnemos.sqlite_path();

    // Soltar la App viva ANTES de tocar el fichero: es lo que evita el riesgo de
    // corrupción descrito arriba.
    *guard = None;
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db_path.display()));
    }
    if let Err(e) = std::fs::copy(&from_path, &db_path) {
        // Reintentar el arranque igual, con lo que hubiera antes — un restore
        // fallido no debe dejar la app sin store en absoluto.
        if let Ok(app) = App::boot(cfg).await {
            app.spawn_background_work().await;
            *guard = Some(Arc::new(app));
        }
        return Err(format!("no se pudo copiar el backup: {e}"));
    }

    let new_app = App::boot(cfg).await.map_err(|e| e.to_string())?;
    new_app.spawn_background_work().await;
    *guard = Some(Arc::new(new_app));
    Ok(format!("restaurado desde {from}"))
}

#[tauri::command]
async fn run_compact(state: State<'_, AppState>) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store.compact().await.map_err(|e| e.to_string())
}

/// Genera una clave de cifrado. No la aplica: el usuario la pega en el editor de
/// config (o en `write_raw_config`) y reinicia — generar y activar en el mismo
/// paso arriesgaría cifrar con una clave que el usuario no llegó a guardar.
#[tauri::command]
fn generate_encryption_key() -> String {
    mnemos::Cipher::generate_key()
}

/// Puro a propósito (no toma `&App`): así se prueba sin arrancar nada. La
/// precedencia es explícita en la petición > la del config > la de siempre.
fn resolve_sync_dir(configured: Option<&std::path::Path>, requested: Option<String>) -> PathBuf {
    requested
        .map(PathBuf::from)
        .or_else(|| configured.map(PathBuf::from))
        .unwrap_or_else(mnemos_core::sync::default_sync_dir)
}

#[tauri::command]
async fn sync_init(
    state: State<'_, AppState>,
    remote: Option<String>,
    dir: Option<String>,
) -> Result<String, String> {
    let app = require(&*state.app.lock().await)?;
    let sync_dir = resolve_sync_dir(app.config.sync_dir.as_deref(), dir);
    mnemos_core::sync::init(&sync_dir, remote.as_deref()).map_err(|e| e.to_string())?;
    Ok(sync_dir.display().to_string())
}

#[tauri::command]
async fn sync_push(
    state: State<'_, AppState>,
    message: Option<String>,
    dir: Option<String>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let sync_dir = resolve_sync_dir(app.config.sync_dir.as_deref(), dir);
    let report = mnemos_core::sync::push(&app.store, &sync_dir, message.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
async fn sync_pull(
    state: State<'_, AppState>,
    dir: Option<String>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let sync_dir = resolve_sync_dir(app.config.sync_dir.as_deref(), dir);
    let report = mnemos_core::sync::pull(&app.store, &sync_dir)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
async fn sync_status(state: State<'_, AppState>, dir: Option<String>) -> Result<String, String> {
    let app = require(&*state.app.lock().await)?;
    let sync_dir = resolve_sync_dir(app.config.sync_dir.as_deref(), dir);
    mnemos_core::sync::status(&sync_dir).map_err(|e| e.to_string())
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ChatEvent {
    Text {
        text: String,
    },
    ToolStart {
        server: String,
        tool: String,
        input: serde_json::Value,
    },
    ToolEnd {
        server: String,
        tool: String,
        is_error: bool,
        output_preview: String,
    },
    Done,
    Error {
        message: String,
    },
}

#[tauri::command]
async fn chat_stream(
    window: tauri::Window,
    state: State<'_, AppState>,
    session: String,
    message: String,
    request_id: String,
) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    let mut s = app
        .agent
        .chat_stream(&session, &message)
        .await
        .map_err(|e| e.to_string())?;
    let topic = format!("mnemos://chat/{}", request_id);
    while let Some(ev) = s.next().await {
        let payload = match ev {
            AgentStreamEvent::Text(text) => ChatEvent::Text { text },
            AgentStreamEvent::ToolCallStart {
                server,
                tool,
                input,
            } => ChatEvent::ToolStart {
                server,
                tool,
                input,
            },
            AgentStreamEvent::ToolCallEnd {
                server,
                tool,
                is_error,
                output_preview,
            } => ChatEvent::ToolEnd {
                server,
                tool,
                is_error,
                output_preview,
            },
            AgentStreamEvent::Done { .. } => ChatEvent::Done,
            AgentStreamEvent::Error(message) => ChatEvent::Error { message },
        };
        let _ = window.emit(&topic, &payload);
    }
    Ok(())
}

#[tauri::command]
async fn recent_memory(
    state: State<'_, AppState>,
    session: String,
    limit: i64,
    offset: Option<i64>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let off = offset.unwrap_or(0).max(0);
    let eps = app
        .store
        .hot()
        .recent_offset(&session, limit, off)
        .await
        .map_err(|e| e.to_string())?;
    let total = app.store.hot().count(&session).await.unwrap_or(0);
    Ok(serde_json::json!({ "items": eps, "total": total, "offset": off, "limit": limit }))
}

#[tauri::command]
async fn list_facts(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let lim = limit.unwrap_or(100).max(1);
    let off = offset.unwrap_or(0).max(0);
    let facts = app
        .store
        .warm()
        .page(lim, off)
        .await
        .map_err(|e| e.to_string())?;
    let total = app.store.warm().count().await.unwrap_or(0);
    Ok(serde_json::json!({ "items": facts, "total": total, "offset": off, "limit": lim }))
}

#[tauri::command]
async fn list_core(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let lim = limit.unwrap_or(100).max(1);
    let off = offset.unwrap_or(0).max(0);
    let core = app
        .store
        .cold()
        .list_core_page(None, lim, off)
        .await
        .map_err(|e| e.to_string())?;
    let total = app.store.cold().count_core(None).await.unwrap_or(0);
    Ok(serde_json::json!({ "items": core, "total": total, "offset": off, "limit": lim }))
}

#[tauri::command]
async fn remember(
    state: State<'_, AppState>,
    category: String,
    content: String,
    importance: f32,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let cm = app
        .store
        .put_core(&category, &content, importance.clamp(0.0, 1.0))
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(cm).map_err(|e| e.to_string())
}

#[tauri::command]
async fn sessions_list(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let list = app
        .store
        .sessions()
        .list()
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(list).map_err(|e| e.to_string())
}

#[tauri::command]
async fn session_upsert(
    state: State<'_, AppState>,
    id: String,
    label: Option<String>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let s = app
        .store
        .sessions()
        .upsert(&id, label.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(s).map_err(|e| e.to_string())
}

#[tauri::command]
async fn session_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .sessions()
        .delete(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn skills_installed(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let _app = require(&*state.app.lock().await)?;
    let (cache, install) = skills::RegistryClient::default_paths();
    let client = skills::RegistryClient::new("unused".to_string(), cache, install);
    let installed = client.installed_skills().map_err(|e| e.to_string())?;
    serde_json::to_value(
        installed
            .into_iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.manifest.id,
                    "version": s.manifest.version,
                    "description": s.manifest.description,
                    "tags": s.manifest.tags,
                    "trust": s.manifest.trust,
                })
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_search(
    state: State<'_, AppState>,
    query: String,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let url = app
        .config
        .skills_registry
        .clone()
        .unwrap_or_else(|| "https://github.com/mnemos/skills-registry".into());
    let (cache, install) = skills::RegistryClient::default_paths();
    let client = skills::RegistryClient::new(url, cache, install);
    let hits = client.search(&query).unwrap_or_default();
    serde_json::to_value(hits).map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_sync(state: State<'_, AppState>) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    let url = app
        .config
        .skills_registry
        .clone()
        .unwrap_or_else(|| "https://github.com/mnemos/skills-registry".into());
    let (cache, install) = skills::RegistryClient::default_paths();
    let client = skills::RegistryClient::new(url, cache, install);
    client.fetch_or_clone().map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_install(state: State<'_, AppState>, id: String) -> Result<PathBuf, String> {
    let app = require(&*state.app.lock().await)?;
    let url = app
        .config
        .skills_registry
        .clone()
        .unwrap_or_else(|| "https://github.com/mnemos/skills-registry".into());
    let (cache, install) = skills::RegistryClient::default_paths();
    let client = skills::RegistryClient::new(url, cache, install);
    client.install(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_uninstall(_state: State<'_, AppState>, id: String) -> Result<(), String> {
    let (cache, install) = skills::RegistryClient::default_paths();
    let client = skills::RegistryClient::new("unused".to_string(), cache, install);
    client.uninstall(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_active(
    state: State<'_, AppState>,
    session: String,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let list = app
        .store
        .sessions()
        .active_skills(&session)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(list).map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_activate(
    state: State<'_, AppState>,
    session: String,
    id: String,
) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    let _ = app.store.sessions().upsert(&session, None).await;
    app.store
        .sessions()
        .activate_skill(&session, &id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn skills_deactivate(
    state: State<'_, AppState>,
    session: String,
    id: String,
) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .sessions()
        .deactivate_skill(&session, &id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_config(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    // Se lee del disco, no de `app.config`: `http_save_settings` escribe el fichero
    // sin reconstruir la App, y devolver la copia en memoria haría que el siguiente
    // "Guardar" de Ajustes (que manda el config entero) pisara lo recién guardado.
    let _ = require(&*state.app.lock().await)?;
    let cfg = AppConfig::load_or_default(None).map_err(|e| e.to_string())?;
    serde_json::to_value(&cfg).map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_config(state: State<'_, AppState>, config: serde_json::Value) -> Result<(), String> {
    let cfg: AppConfig = serde_json::from_value(config).map_err(|e| e.to_string())?;
    cfg.save(None).map_err(|e| e.to_string())?;
    let new_app = App::boot(cfg).await.map_err(|e| e.to_string())?;
    new_app.spawn_background_work().await;
    let new_app = Arc::new(new_app);
    {
        let mut guard = state.app.lock().await;
        *guard = Some(new_app.clone());
    }
    // El servidor HTTP servía el store de la App anterior. Se relanza sobre el nuevo
    // con los mismos parámetros: para el cliente remoto es un parpadeo, no una caída.
    let running = {
        let mut h = state.http.lock().await;
        h.take().map(|mut old| {
            if let Some(stop) = old.stop.take() {
                let _ = stop.send(());
            }
            (old.host, old.port, old.api_key)
        })
    };
    if let Some((host, port, key)) = running {
        if let Err(e) = start_http(&state, &new_app, &host, port, key).await {
            tracing::warn!("http restart after reconfig failed: {e}");
        }
    }
    Ok(())
}

// ── HTTP (REST + MCP) en proceso ─────────────────────────────────────────────

/// Arranca el servidor HTTP sobre el store de `app` y lo registra en el estado.
/// Falla en el `bind` (puerto ocupado) antes de tocar nada.
async fn start_http(
    state: &State<'_, AppState>,
    app: &Arc<App>,
    host: &str,
    port: u16,
    api_key: Option<String>,
) -> Result<(), String> {
    let mut slot = state.http.lock().await;
    if slot.is_some() {
        return Err("el servidor HTTP ya está en marcha".into());
    }
    let api_key = api_key.filter(|k| !k.trim().is_empty());
    let health = mnemos_core::health::HealthInputs::from_app(app);
    let s = mnemos_core::http_server::build_state_with_health(
        app.store.clone(),
        health,
        api_key.clone(),
        app.config.http_rate_limit_rpm,
    );
    let listener = mnemos_core::http_server::bind(host, port)
        .await
        .map_err(|e| e.to_string())?;
    let router = mnemos_core::http_server::build_router(s);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        if let Err(e) = mnemos_core::http_server::run(listener, router, async {
            let _ = rx.await;
        })
        .await
        {
            tracing::error!("http server stopped with error: {e}");
        }
    });
    *slot = Some(HttpHandle {
        host: host.to_string(),
        port,
        api_key,
        stop: Some(tx),
        task,
    });
    Ok(())
}

async fn http_status_of(state: &State<'_, AppState>) -> HttpStatus {
    let cfg = state
        .app
        .lock()
        .await
        .as_ref()
        .map(|a| a.config.clone())
        .unwrap_or_default();
    let h = state.http.lock().await;
    match h.as_ref() {
        Some(h) if !h.task.is_finished() => HttpStatus {
            running: true,
            host: h.host.clone(),
            port: h.port,
            url: Some(h.url()),
            api_key: h.api_key.clone(),
            autostart: cfg.http_autostart,
        },
        _ => HttpStatus {
            running: false,
            host: "127.0.0.1".into(),
            port: cfg.http_port.unwrap_or(3001),
            url: None,
            api_key: cfg.http_api_key.clone(),
            autostart: cfg.http_autostart,
        },
    }
}

#[tauri::command]
async fn http_status(state: State<'_, AppState>) -> Result<HttpStatus, String> {
    Ok(http_status_of(&state).await)
}

/// Enciende el servidor. `port`/`api_key` vacíos = lo que diga el config.
#[tauri::command]
async fn http_start(
    state: State<'_, AppState>,
    port: Option<u16>,
    api_key: Option<String>,
) -> Result<HttpStatus, String> {
    let app = require(&*state.app.lock().await)?;
    let port = port.unwrap_or_else(|| app.config.http_port.unwrap_or(3001));
    let key = api_key.or_else(|| app.config.http_api_key.clone());
    start_http(&state, &app, "127.0.0.1", port, key).await?;
    Ok(http_status_of(&state).await)
}

#[tauri::command]
async fn http_stop(state: State<'_, AppState>) -> Result<HttpStatus, String> {
    {
        let mut h = state.http.lock().await;
        if let Some(mut old) = h.take() {
            if let Some(stop) = old.stop.take() {
                let _ = stop.send(());
            }
            // Esperar a que suelte el puerto, para que un "parar y arrancar" seguido
            // no choque con el socket todavía abierto.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), old.task).await;
        }
    }
    Ok(http_status_of(&state).await)
}

/// Guarda puerto, clave y autoarranque en el config **sin** reconstruir la App:
/// nada de esto cambia cómo recuerda Mnemos, solo cómo se expone.
#[tauri::command]
async fn http_save_settings(
    port: u16,
    api_key: Option<String>,
    autostart: bool,
) -> Result<(), String> {
    let mut cfg = AppConfig::load_or_default(None).map_err(|e| e.to_string())?;
    cfg.http_port = Some(port);
    cfg.http_api_key = api_key.filter(|k| !k.trim().is_empty());
    cfg.http_autostart = autostart;
    cfg.save(None).map_err(|e| e.to_string())?;
    Ok(())
}

// ── Clientes MCP ─────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct McpClientsReport {
    /// Binario `mnemos` que se escribiría en los configs. `None` = no se encontró.
    binary: Option<String>,
    clients: Vec<mnemos_core::mcp_clients::ClientStatus>,
}

#[tauri::command]
fn mcp_clients_status() -> McpClientsReport {
    McpClientsReport {
        binary: mnemos_core::mcp_clients::find_mnemos_binary()
            .map(|p| p.to_string_lossy().to_string()),
        clients: mnemos_core::mcp_clients::status(),
    }
}

fn mcp_target(
    binary: Option<String>,
    url: Option<String>,
    api_key: Option<String>,
) -> Result<mnemos_core::mcp_clients::Target, String> {
    use mnemos_core::mcp_clients::{find_mnemos_binary, Target};
    if let Some(url) = url.filter(|u| !u.trim().is_empty()) {
        return Ok(Target::Remote {
            url,
            api_key: api_key.filter(|k| !k.trim().is_empty()),
        });
    }
    let binary = match binary.filter(|b| !b.trim().is_empty()) {
        Some(b) => PathBuf::from(b),
        None => find_mnemos_binary().ok_or_else(|| {
            "no encuentro el binario `mnemos` en esta máquina — instala el CLI (curl … | bash) o indica su ruta".to_string()
        })?,
    };
    Ok(Target::Local { binary })
}

#[tauri::command]
fn mcp_client_install(
    client: String,
    binary: Option<String>,
    url: Option<String>,
    api_key: Option<String>,
) -> Result<String, String> {
    let target = mcp_target(binary, url, api_key)?;
    mnemos_core::mcp_clients::install(&client, &target)
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn mcp_client_uninstall(client: String) -> Result<bool, String> {
    mnemos_core::mcp_clients::uninstall(&client)
        .map(|(_, removed)| removed)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn mcp_client_snippet(
    client: String,
    binary: Option<String>,
    url: Option<String>,
    api_key: Option<String>,
) -> Result<String, String> {
    let target = mcp_target(binary, url, api_key)?;
    mnemos_core::mcp_clients::snippet(&client, &target).map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_memory(
    state: State<'_, AppState>,
    query: String,
    limit: i64,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    // Recall, no búsqueda a secas: el ranking es el mismo híbrido RRF (semántica +
    // keyword, degradado a keyword-solo sin embedder), pero además **registra el uso**.
    // Buscar en la GUI es usar la memoria, y es la señal con la que el motor aprende qué
    // recuerdos importan. `cache_route` queda apagado: ver crates/mnemos/src/recall.rs.
    let k = limit.max(1) as usize;
    let opts = mnemos::RecallOptions {
        k,
        touch: true,
        ..Default::default()
    };
    let facts = app
        .store
        .recall_facts(&query, &opts)
        .await
        .map_err(|e| e.to_string())?;
    let cores = app
        .store
        .recall_core(&query, &opts)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "facts": facts.hits,
        "core": cores.hits,
        "stats": { "facts": facts.stats, "core": cores.stats },
    }))
}

/// Todas las memorias con calor y capa, para la vista de córtex.
///
/// Warm y Cold solamente: son las capas que tienen identidad estable y calor medido.
/// Los episodios Hot caducan y sus ids rotan, así que pintarlos sería decoración, no
/// información.
#[tauri::command]
async fn memory_cortex(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let heat_facts = app
        .store
        .heat()
        .all(mnemos::FACTS_COLLECTION)
        .await
        .map_err(|e| e.to_string())?;
    let heat_core = app
        .store
        .heat()
        .all(mnemos::CORE_COLLECTION)
        .await
        .map_err(|e| e.to_string())?;

    let facts = app.store.warm().all().await.map_err(|e| e.to_string())?;
    let cores = app
        .store
        .cold()
        .list_core(None)
        .await
        .map_err(|e| e.to_string())?;

    let mut cells: Vec<serde_json::Value> = Vec::with_capacity(facts.len() + cores.len());
    for f in &facts {
        cells.push(serde_json::json!({
            "id": f.id,
            "layer": "warm",
            "label": format!("{} {} {}", f.subject, f.predicate, f.object),
            "heat": heat_facts.get(&f.id).map(|h| h.heat).unwrap_or(0),
        }));
    }
    for c in &cores {
        cells.push(serde_json::json!({
            "id": c.id,
            "layer": "cold",
            "label": format!("[{}] {}", c.category, c.content),
            "heat": heat_core.get(&c.id).map(|h| h.heat).unwrap_or(0),
        }));
    }
    let max_heat = cells
        .iter()
        .filter_map(|c| c["heat"].as_u64())
        .max()
        .unwrap_or(0);
    Ok(serde_json::json!({ "cells": cells, "max_heat": max_heat }))
}

#[tauri::command]
async fn forget_fact(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store.forget_fact(&id).await.map_err(|e| e.to_string())
}

// ─── Grafo de conocimiento ─────────────────────────────────────────────────────────────

/// El grafo de entidades, proyectos y (opcional) documentos. Ver `mnemos::graph`.
#[tauri::command]
async fn graph_query(
    state: State<'_, AppState>,
    query: Option<mnemos::graph::GraphQuery>,
) -> Result<mnemos::graph::KnowledgeGraph, String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .knowledge_graph(&query.unwrap_or_default())
        .await
        .map_err(|e| e.to_string())
}

/// La ficha de una entidad o proyecto: sus hechos con la procedencia de cada uno.
#[tauri::command]
async fn entity_detail(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<mnemos::graph::EntityDetail>, String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .entity_detail(&id)
        .await
        .map_err(|e| e.to_string())
}

/// Lo que la memoria creyó de una entidad y dejó de creer: las versiones pasadas de sus
/// hechos, con el intervalo en que fueron verdad. `names` son los nombres con que
/// aparece la entidad; la historia se busca por sujeto y se queda solo con los que, una
/// vez normalizados, son exactamente uno de ellos («user» no arrastra «users table»).
#[tauri::command]
async fn entity_history(
    state: State<'_, AppState>,
    names: Vec<String>,
) -> Result<Vec<mnemos::warm::HistoricFact>, String> {
    let app = require(&*state.app.lock().await)?;
    let wanted: std::collections::HashSet<String> =
        names.iter().map(|n| mnemos::graph::normalize(n)).collect();
    let mut out: Vec<mnemos::warm::HistoricFact> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for name in &names {
        let rows = app
            .store
            .fact_history(Some(name), 200)
            .await
            .map_err(|e| e.to_string())?;
        for h in rows {
            if wanted.contains(&mnemos::graph::normalize(&h.subject)) && seen.insert(h.id.clone()) {
                out.push(h);
            }
        }
    }
    out.sort_by(|a, b| b.valid_to.cmp(&a.valid_to));
    Ok(out)
}

/// Fusiona `alias` dentro de `into`. Devuelve el id canónico resultante.
#[tauri::command]
async fn entity_merge(
    state: State<'_, AppState>,
    alias: String,
    into: String,
) -> Result<String, String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .aliases()
        .set(&alias, &into)
        .await
        .map_err(|e| e.to_string())
}

/// Deshace una fusión. `true` si existía.
#[tauri::command]
async fn entity_unmerge(state: State<'_, AppState>, alias: String) -> Result<bool, String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .aliases()
        .remove(&alias)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn entity_aliases(
    state: State<'_, AppState>,
) -> Result<Vec<mnemos::graph::EntityAlias>, String> {
    let app = require(&*state.app.lock().await)?;
    app.store.aliases().list().await.map_err(|e| e.to_string())
}

/// Lo que aporta un cliente (Claude Code, Hermes…) a la memoria.
#[derive(Serialize)]
struct SourceContribution {
    /// Prefijo del id de sesión (`claude-code:<uuid>` → `claude-code`).
    client: String,
    sessions: usize,
    facts: usize,
    last_seen: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Serialize)]
struct MemorySources {
    clients: Vec<SourceContribution>,
    /// Documentos del segundo cerebro.
    documents: usize,
    /// Hechos sin sesión que no son documentos (anteriores a la procedencia, o del CLI).
    unattributed_facts: usize,
}

/// Qué alimenta la memoria: cuánto viene de cada cliente y cuánto del segundo cerebro.
/// Un cliente conectado por MCP que nunca aparece aquí está leyendo pero no grabando.
#[tauri::command]
async fn memory_sources(state: State<'_, AppState>) -> Result<MemorySources, String> {
    let app = require(&*state.app.lock().await)?;
    let sessions = app
        .store
        .sessions()
        .list()
        .await
        .map_err(|e| e.to_string())?;
    let facts = app.store.warm().all().await.map_err(|e| e.to_string())?;
    let client_of = |session: &str| -> String {
        session
            .split_once(':')
            .map(|(c, _)| c.to_string())
            .unwrap_or_else(|| session.to_string())
    };
    let mut by: std::collections::BTreeMap<String, SourceContribution> = Default::default();
    for s in &sessions {
        let c = by
            .entry(client_of(&s.id))
            .or_insert_with(|| SourceContribution {
                client: client_of(&s.id),
                sessions: 0,
                facts: 0,
                last_seen: None,
            });
        c.sessions += 1;
        c.last_seen = c.last_seen.max(Some(s.started_at));
    }
    let mut documents = 0;
    let mut unattributed = 0;
    for f in &facts {
        if mnemos::graph::document_path(f).is_some() {
            documents += 1;
        } else if let Some(session) = f.source_session.as_deref() {
            // Cuenta aunque la sesión ya se haya borrado: el hecho sigue diciendo de dónde vino.
            by.entry(client_of(session))
                .or_insert_with(|| SourceContribution {
                    client: client_of(session),
                    sessions: 0,
                    facts: 0,
                    last_seen: None,
                })
                .facts += 1;
        } else {
            unattributed += 1;
        }
    }
    let mut clients: Vec<SourceContribution> = by.into_values().collect();
    clients.sort_by(|a, b| b.facts.cmp(&a.facts).then(b.sessions.cmp(&a.sessions)));
    Ok(MemorySources {
        clients,
        documents,
        unattributed_facts: unattributed,
    })
}

/// Hechos que el decay marcó para revisar.
#[tauri::command]
async fn facts_review(state: State<'_, AppState>) -> Result<Vec<mnemos::Fact>, String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .facts_needing_review()
        .await
        .map_err(|e| e.to_string())
}

/// Una contradicción que el juez propone: `old_id` sigue vigente hasta que la persona
/// decida, y `by` es el hecho que lo contradice.
#[derive(serde::Serialize)]
struct SupersessionSuggestion {
    old_id: String,
    by: mnemos::Fact,
}

#[tauri::command]
async fn supersession_suggestions(
    state: State<'_, AppState>,
) -> Result<Vec<SupersessionSuggestion>, String> {
    let app = require(&*state.app.lock().await)?;
    Ok(app
        .store
        .supersession_suggestions()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(old_id, by)| SupersessionSuggestion { old_id, by })
        .collect())
}

/// «Ya no es verdad»: el hecho sale de lo vigente y pasa a la historia, con lo que lo
/// sustituyó. No se borra: se sabe que fue verdad y hasta cuándo.
#[tauri::command]
async fn fact_supersede(
    state: State<'_, AppState>,
    old_id: String,
    new_id: String,
) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .supersede_fact(&old_id, &new_id)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// «Sigue siendo cierto»: confianza a 1 y fuera de la cola de revisión.
#[tauri::command]
async fn fact_confirm(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store.confirm_fact(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn forget_core(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store.forget_core(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn memory_stats(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let stats = app.store.stats().await.map_err(|e| e.to_string())?;
    serde_json::to_value(stats).map_err(|e| e.to_string())
}

#[tauri::command]
async fn consolidate_now(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let report = app.consolidate_once().await.map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_graph_data(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let notes = app
        .store
        .brain()
        .all_notes()
        .await
        .map_err(|e| e.to_string())?;
    let edges = app
        .store
        .brain()
        .all_edges()
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "notes": notes, "edges": edges }))
}

#[tauri::command]
async fn brain_create_note(
    state: State<'_, AppState>,
    title: String,
    content: String,
    tags: Vec<String>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let note = app
        .store
        .brain()
        .create_note(&title, &content, tags)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(note).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_update_note(
    state: State<'_, AppState>,
    id: String,
    title: Option<String>,
    content: Option<String>,
    tags: Option<Vec<String>>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let note = app
        .store
        .brain()
        .update_note(&id, title.as_deref(), content.as_deref(), tags)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(note).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_delete_note(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .brain()
        .delete_note(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_connect_notes(
    state: State<'_, AppState>,
    from_id: String,
    to_id: String,
    relation: String,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let edge = app
        .store
        .brain()
        .connect(&from_id, &to_id, &relation)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(edge).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_delete_edge(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .brain()
        .delete_edge(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_list_tasks(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let tasks = app
        .store
        .brain()
        .list_tasks(status.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(tasks).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_create_task(
    state: State<'_, AppState>,
    title: String,
    priority: Option<i64>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let task = app
        .store
        .brain()
        .create_task(&title, priority.unwrap_or(0), None, None)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(task).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_update_task(
    state: State<'_, AppState>,
    id: String,
    title: Option<String>,
    status: Option<String>,
    priority: Option<i64>,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let task = app
        .store
        .brain()
        .update_task(&id, title.as_deref(), status.as_deref(), priority)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(task).map_err(|e| e.to_string())
}

#[tauri::command]
async fn brain_delete_task(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store
        .brain()
        .delete_task(&id)
        .await
        .map_err(|e| e.to_string())
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            app.manage(AppState {
                app: Mutex::new(None),
                http: Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            boot,
            config_path,
            degradations,
            read_raw_config,
            write_raw_config,
            run_decay,
            run_reindex,
            run_backup,
            run_restore,
            run_compact,
            generate_encryption_key,
            sync_init,
            sync_push,
            sync_pull,
            sync_status,
            chat_stream,
            recent_memory,
            list_facts,
            list_core,
            remember,
            search_memory,
            memory_cortex,
            forget_fact,
            forget_core,
            memory_stats,
            consolidate_now,
            entity_history,
            supersession_suggestions,
            fact_supersede,
            sessions_list,
            session_upsert,
            session_delete,
            skills_installed,
            skills_search,
            skills_sync,
            skills_install,
            skills_uninstall,
            skills_active,
            skills_activate,
            skills_deactivate,
            get_config,
            save_config,
            http_status,
            http_start,
            http_stop,
            http_save_settings,
            mcp_clients_status,
            mcp_client_install,
            mcp_client_uninstall,
            mcp_client_snippet,
            brain_graph_data,
            graph_query,
            entity_detail,
            entity_merge,
            entity_unmerge,
            entity_aliases,
            facts_review,
            memory_sources,
            fact_confirm,
            brain_create_note,
            brain_update_note,
            brain_delete_note,
            brain_connect_notes,
            brain_delete_edge,
            brain_list_tasks,
            brain_create_task,
            brain_update_task,
            brain_delete_task,
        ])
        .run(tauri::generate_context!())
        .expect("error running mnemos desktop");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_rejects_when_nothing_booted() {
        match require(&None) {
            Err(e) => assert!(e.contains("not booted")),
            Ok(_) => panic!("expected an error"),
        }
    }

    /// `read_raw_config_at` NUNCA debe tocar `AppConfig::default_path()` — solo
    /// el `path` que se le pasa. Por eso todos estos tests usan un `TempDir`.
    #[test]
    fn read_raw_config_at_returns_annotated_template_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        assert!(!path.exists());

        let text = read_raw_config_at(&path).unwrap();
        assert!(text.contains("identity"));
        // No debe haber escrito nada: es solo una plantilla para editar.
        assert!(!path.exists());
    }

    #[test]
    fn read_raw_config_at_reads_existing_file_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(
            &path,
            "identity: probando
# un comentario del usuario
",
        )
        .unwrap();

        let text = read_raw_config_at(&path).unwrap();
        assert_eq!(
            text,
            "identity: probando
# un comentario del usuario
"
        );
    }

    #[test]
    fn write_raw_config_at_rejects_invalid_yaml_without_touching_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(
            &path,
            "identity: original
",
        )
        .unwrap();

        let err = write_raw_config_at(&path, "esto: [no, cierra".to_string());
        assert!(err.is_err());
        // El fichero real no se toca si la validación falla.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "identity: original
"
        );
    }

    #[test]
    fn write_raw_config_at_writes_valid_yaml_verbatim_including_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let yaml = "identity: probando
# comentario que debe sobrevivir
"
        .to_string();

        write_raw_config_at(&path, yaml.clone()).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
    }

    #[test]
    fn write_raw_config_at_creates_missing_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("dir").join("config.yaml");

        write_raw_config_at(
            &path,
            "identity: anidado
"
            .to_string(),
        )
        .unwrap();

        assert!(path.exists());
    }

    #[test]
    fn resolve_sync_dir_prefers_the_explicit_request_over_config() {
        let got = resolve_sync_dir(
            Some(std::path::Path::new("/config/dir")),
            Some("/requested/dir".to_string()),
        );
        assert_eq!(got, PathBuf::from("/requested/dir"));
    }

    #[test]
    fn resolve_sync_dir_falls_back_to_the_configured_value() {
        let got = resolve_sync_dir(Some(std::path::Path::new("/config/dir")), None);
        assert_eq!(got, PathBuf::from("/config/dir"));
    }

    #[test]
    fn resolve_sync_dir_falls_back_to_the_default_when_nothing_is_set() {
        let got = resolve_sync_dir(None, None);
        assert_eq!(got, mnemos_core::sync::default_sync_dir());
    }
}
