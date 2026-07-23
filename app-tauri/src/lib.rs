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
}

fn require<'a>(app: &'a Option<Arc<App>>) -> Result<Arc<App>, String> {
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
    // Best-effort background daemons
    app.spawn_consolidator();
    if let Err(e) = app.spawn_second_brain().await {
        tracing::warn!("second-brain spawn failed: {e}");
    }
    *guard = Some(app);
    Ok("booted".into())
}

#[tauri::command]
async fn chat(
    state: State<'_, AppState>,
    session: String,
    message: String,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    let t = app
        .chat(&session, &message)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(t).map_err(|e| e.to_string())
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ChatEvent {
    Text { text: String },
    ToolStart { server: String, tool: String, input: serde_json::Value },
    ToolEnd { server: String, tool: String, is_error: bool, output_preview: String },
    Done,
    Error { message: String },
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
            AgentStreamEvent::ToolCallStart { server, tool, input } => {
                ChatEvent::ToolStart { server, tool, input }
            }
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
    let list = app.store.sessions().list().await.map_err(|e| e.to_string())?;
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
async fn skills_active(state: State<'_, AppState>, session: String) -> Result<serde_json::Value, String> {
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
    let app = require(&*state.app.lock().await)?;
    serde_json::to_value(&app.config).map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_config(
    state: State<'_, AppState>,
    config: serde_json::Value,
) -> Result<(), String> {
    let cfg: AppConfig = serde_json::from_value(config).map_err(|e| e.to_string())?;
    cfg.save(None).map_err(|e| e.to_string())?;
    let new_app = App::boot(cfg).await.map_err(|e| e.to_string())?;
    new_app.spawn_consolidator();
    if let Err(e) = new_app.spawn_second_brain().await {
        tracing::warn!("second-brain spawn failed after reconfig: {e}");
    }
    let mut guard = state.app.lock().await;
    *guard = Some(Arc::new(new_app));
    Ok(())
}

#[tauri::command]
async fn search_memory(
    state: State<'_, AppState>,
    query: String,
    limit: i64,
) -> Result<serde_json::Value, String> {
    let app = require(&*state.app.lock().await)?;
    // Ranking híbrido RRF (semántica + keyword), igual que MCP y /v1/search.
    // Sin embedder degrada a keyword-solo.
    let k = limit.max(1) as usize;
    let facts = app
        .store
        .hybrid_search_facts(&query, k)
        .await
        .map_err(|e| e.to_string())?;
    let cores = app
        .store
        .hybrid_search_core(&query, k)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "facts": facts, "core": cores }))
}

#[tauri::command]
async fn forget_fact(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let app = require(&*state.app.lock().await)?;
    app.store.forget_fact(&id).await.map_err(|e| e.to_string())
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
    let notes = app.store.brain().all_notes().await.map_err(|e| e.to_string())?;
    let edges = app.store.brain().all_edges().await.map_err(|e| e.to_string())?;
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
    app.store.brain().delete_note(&id).await.map_err(|e| e.to_string())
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
    app.store.brain().delete_edge(&id).await.map_err(|e| e.to_string())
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
    app.store.brain().delete_task(&id).await.map_err(|e| e.to_string())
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
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            boot,
            chat,
            chat_stream,
            recent_memory,
            list_facts,
            list_core,
            remember,
            search_memory,
            forget_fact,
            forget_core,
            memory_stats,
            consolidate_now,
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
            brain_graph_data,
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
