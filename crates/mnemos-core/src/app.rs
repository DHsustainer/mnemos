use crate::background::{self, SynthesizerKind};
use crate::config::{AppConfig, EmbedderConfig, ToolPolicyConfig};
use crate::error::Result;
use agent_core::{Agent, AgentConfig, AgentTurn, AllowAllPolicy, AllowListPolicy, ToolPolicy};
use llm_router::{LlmProvider, LocalEngine, LocalProvider, ProviderConfig, Router};
use mcp_client::McpManager;
use mnemos::{Embedder, Mnemos};
use second_brain::{Indexer, IndexerConfig};
use std::path::Path;
use std::sync::Arc;
use tokio::task::JoinHandle;

pub struct App {
    pub config: AppConfig,
    pub store: Mnemos,
    pub router: Arc<Router>,
    pub agent: Arc<Agent>,
    pub indexer: Option<Arc<Indexer>>,
    /// Motor de inferencia local, si hay. Vive aquí para que su vida sea la de la app:
    /// el `Command` se lanza con `kill_on_drop`, así que soltar la App para el motor que
    /// arrancamos —y nunca el que ya estaba (ver `llm_router::local_engine`).
    pub local_engine: Option<Arc<LocalEngine>>,
    /// Modelo que usará el consolidador, ya resuelto: lo configurado, o el modelo que
    /// resultó estar cargado en el motor local.
    consolidation_model: Option<String>,
}

impl App {
    /// Boot a client process: borrows the daemon's embedder when one is listening.
    pub async fn boot(config: AppConfig) -> Result<Self> {
        let embedder = build_embedder(&config.embedder).await;
        Self::boot_with_embedder(config, embedder).await
    }

    /// Boot the long-lived daemon. Always loads the model in-process because this is
    /// the process that publishes it to everyone else — borrowing here would either
    /// deadlock against itself or chain onto a second daemon that should not exist.
    pub async fn boot_daemon(config: AppConfig) -> Result<Self> {
        let embedder = build_embedder_local(&config.embedder).await;
        let embedder = release_when_idle(&config.embedder, embedder);
        Self::boot_with_embedder(config, embedder).await
    }

    async fn boot_with_embedder(
        config: AppConfig,
        embedder: Option<Arc<dyn Embedder>>,
    ) -> Result<Self> {
        let store = Mnemos::open_with_embedder(config.mnemos.clone(), embedder).await?;
        crate::mcp_server::configure_reranker(config.reranker.clone());

        // Motor local: engancharse a uno vivo o arrancarlo. Un fallo aquí **no** tumba el
        // arranque — Mnemos es un motor de memoria y funciona sin LLM: la consolidación
        // cae al sintetizador heurístico. Bloquear el acceso a los recuerdos porque no
        // arrancó un modelo sería cambiar un servicio degradado por ninguno.
        let local_engine = match LocalEngine::ensure(&config.local_llm).await {
            Ok(e) => e.map(Arc::new),
            Err(e) => {
                tracing::error!("llm local no disponible: {e}");
                None
            }
        };

        let router = Arc::new(router_for(&config, local_engine.as_deref())?);

        let consolidation_model =
            resolve_consolidation_model(&config, local_engine.as_deref()).await;
        let mcp = McpManager::new();
        for (name, srv_cfg) in &config.mcp_servers {
            if let Err(e) = mcp.add(name, srv_cfg.clone()).await {
                tracing::warn!("mcp server {} failed: {}", name, e);
            }
        }
        let agent_cfg = AgentConfig {
            identity: config.identity.clone(),
            ..Default::default()
        };
        let policy = build_policy(&config.tool_policy);
        let agent = Arc::new(
            Agent::new(agent_cfg, store.clone(), (*router).clone(), mcp).with_policy(policy),
        );

        let indexer = if config.second_brain_roots.is_empty() {
            None
        } else {
            let mut icfg = IndexerConfig {
                roots: config.second_brain_roots.clone(),
                ..Default::default()
            };
            icfg.ignored_dirs
                .extend(config.second_brain_ignore.iter().cloned());
            if !config.second_brain_extensions.is_empty() {
                icfg.allowed_extensions = config
                    .second_brain_extensions
                    .iter()
                    .map(|e| e.trim_start_matches('.').to_lowercase())
                    .collect();
            }
            Some(Arc::new(Indexer::new(icfg, store.clone())))
        };

        Ok(Self {
            config,
            store,
            router,
            agent,
            indexer,
            local_engine,
            consolidation_model,
        })
    }

    /// Qué NO está haciendo Mnemos ahora mismo. Ver `crate::health`.
    pub async fn degradations(&self) -> Vec<crate::health::Degradation> {
        let inputs = crate::health::HealthInputs::from_app(self);
        crate::health::collect(&self.store, &inputs).await
    }

    /// Modelo con el que consolida (`provider/model`), ya resuelto. `None` = sin LLM.
    pub fn consolidation_model(&self) -> Option<&str> {
        self.consolidation_model.as_deref()
    }

    pub async fn chat(&self, session_id: &str, message: &str) -> Result<AgentTurn> {
        Ok(self.agent.chat(session_id, message).await?)
    }

    /// Choose the consolidation synthesizer. Uses the LLM synthesizer when there is a
    /// resolved consolidation model —lo configurado, o el modelo que el motor local tenga
    /// cargado— or when the router has a default model; otherwise falls back to the
    /// heuristic synthesizer (no LLM calls, no network, no API key).
    fn synthesizer_kind(&self) -> SynthesizerKind {
        let model = self.consolidation_model.clone();
        if model.is_some() || self.router.config().default.is_some() {
            SynthesizerKind::Llm {
                router: self.router.clone(),
                model,
                chunk_chars: self.config.consolidation_chunk_chars,
            }
        } else {
            SynthesizerKind::Heuristic
        }
    }

    /// Publish this process's embedder on the IPC socket so short-lived processes
    /// (MCP servers, CLI commands) can borrow it instead of loading their own ~1.1 GB
    /// copy of the model. Returns `None` when there is nothing to share or when
    /// another server already holds the socket.
    pub async fn spawn_embed_server(&self) -> Option<JoinHandle<()>> {
        let embedder = self.store.embedder()?.clone();
        match mnemos::embed_ipc::serve(embedder).await {
            Ok(handle) => Some(handle),
            Err(e) => {
                tracing::warn!("shared embedder not published: {e}");
                None
            }
        }
    }

    /// Si hay vectores calculados con otro modelo (tras cambiar el embedder por defecto,
    /// o el del config), los re-embebe en segundo plano. Sin esto, la búsqueda semántica
    /// los ignora —solo compara vectores del mismo modelo— y se queda vacía hasta que
    /// alguien corre `mnemos reindex` a mano, sin que nada avise.
    pub fn spawn_stale_reindex(&self) -> Option<JoinHandle<()>> {
        self.store.embedder()?;
        let store = self.store.clone();
        Some(tokio::spawn(async move {
            match store.stale_vector_models().await {
                Ok(stale) if !stale.is_empty() => {
                    tracing::info!(?stale, "vectores de otro modelo: re-embebiendo");
                    if let Some(r) = store.reindex().await {
                        tracing::info!(
                            model = %r.model_id,
                            facts = r.facts_reindexed,
                            core = r.core_reindexed,
                            errors = r.errors,
                            "reindexado automático terminado"
                        );
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("no se pudo comprobar el modelo de los vectores: {e}"),
            }
        }))
    }

    /// Sincroniza la memoria de ficheros de Claude Code (ver `mnemos::claude_memory`) al
    /// arrancar y cada hora, si el config lo pide.
    pub fn spawn_claude_memory_sync(&self) -> Option<JoinHandle<()>> {
        if !self.config.claude_memory.enabled {
            return None;
        }
        let dir = self.config.claude_memory.resolved_dir()?;
        let store = self.store.clone();
        Some(tokio::spawn(async move {
            loop {
                match mnemos::claude_memory::sync(&store, &dir, true).await {
                    Ok(r) if r.added + r.removed + r.legacy_removed > 0 => tracing::info!(
                        notas = r.notes,
                        añadidos = r.added,
                        retirados = r.removed,
                        importacion_antigua = r.legacy_removed,
                        "memoria de claude sincronizada"
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("memoria de claude: {e}"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        }))
    }

    /// Vectoriza por trozos los documentos que aún no los tienen (ver
    /// `mnemos::chunks`), en lotes pequeños y **solo con el cargador puesto**: son miles
    /// de vectores la primera vez. Los documentos nuevos o cambiados ya se trocean al
    /// indexarse; esto recoge lo anterior y lo que quedó con otro modelo.
    pub fn spawn_chunk_backfill(&self) -> Option<JoinHandle<()>> {
        if !self.config.mnemos.document_chunks {
            return None;
        }
        self.store.embedder()?;
        let store = self.store.clone();
        let on_battery_too = self.config.consolidate_on_battery;
        Some(tokio::spawn(async move {
            use std::time::Duration;
            let mut total = 0usize;
            loop {
                if !on_battery_too && crate::power::on_battery() {
                    tokio::time::sleep(Duration::from_secs(300)).await;
                    continue;
                }
                match store.backfill_document_chunks(10).await {
                    Ok(0) => {
                        if total > 0 {
                            tracing::info!(documentos = total, "trozos de documentos al día");
                            total = 0;
                        }
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                    }
                    Ok(n) => {
                        total += n;
                        // Respiro entre lotes: es trabajo de fondo y no debe notarse.
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    Err(e) => {
                        tracing::warn!("trozos de documentos: {e}");
                        tokio::time::sleep(Duration::from_secs(600)).await;
                    }
                }
            }
        }))
    }

    pub fn spawn_consolidator(&self) -> JoinHandle<()> {
        let kind = self.synthesizer_kind();
        // Motor local activado pero no encontrado al arrancar: puede llegar tarde. Al
        // encender el equipo, el daemon y Ollama arrancan a la vez y el daemon sondeaba
        // antes de que Ollama escuchara. Sin `consolidation_model` se quedaba con el
        // heurístico; con `local/<modelo>` fijado, peor: el router no tenía proveedor
        // `local` y cada ciclo fallaba con `unknown provider: local`, acumulando episodios
        // sin destilar hasta el siguiente reinicio.
        let retry_local = self.local_engine.is_none() && self.config.local_llm.enabled;
        background::spawn(self.store.clone(), kind, &self.config, retry_local)
    }

    /// ¿Hay un daemon de Mnemos vivo en esta máquina? Se sabe porque sirve el embedder
    /// compartido por un socket local: si ese socket contesta, hay daemon.
    pub async fn daemon_is_running() -> bool {
        #[cfg(unix)]
        {
            tokio::net::UnixStream::connect(mnemos::embed_ipc::socket_path())
                .await
                .is_ok()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Arranca la consolidación y el segundo cerebro **solo si no hay un daemon que ya lo
    /// haga**. Devuelve si los arrancó.
    ///
    /// Para cualquier proceso que no sea el propio daemon —la app de escritorio, sobre
    /// todo—. Antes la app los lanzaba siempre, así que con el daemon corriendo (el caso
    /// normal: es un servicio de sistema) había **dos** consolidadores procesando los
    /// mismos episodios a la vez y **dos** segundos cerebros recorriendo las mismas
    /// carpetas: el doble de memoria y de CPU, y un riesgo real de hechos duplicados. Con
    /// un binario de escritorio viejo, peor: su indexador no conocía la lista de
    /// ignorados, así que abrir la app indexaba `node_modules` y `target/` enteros.
    pub async fn spawn_background_work(&self) -> bool {
        if Self::daemon_is_running().await {
            tracing::info!(
                "daemon de Mnemos en marcha: la consolidación y el segundo cerebro son suyos"
            );
            return false;
        }
        self.spawn_consolidator();
        if let Err(e) = self.spawn_second_brain().await {
            tracing::warn!("second-brain spawn failed: {e}");
        }
        true
    }

    pub async fn spawn_second_brain(&self) -> Result<Option<JoinHandle<()>>> {
        let Some(indexer) = &self.indexer else {
            return Ok(None);
        };
        let roots = self.config.second_brain_roots.clone();
        let idx = indexer.clone();
        // El escaneo inicial va **dentro** de la tarea, no antes de devolver. Antes se
        // esperaba aquí, y el daemon no terminaba de arrancar hasta haber recorrido y
        // vectorizado todas las raíces: sobre una carpeta de proyectos, más de un minuto
        // durante el cual el servidor de embeddings compartido —que se lanza después—
        // no existía, y cada hook o cliente MCP que llegara cargaba su propia copia del
        // modelo (~1 GB cada una). Indexar es trabajo de fondo; arrancar no puede
        // esperarlo.
        let handle = tokio::spawn(async move {
            let started = std::time::Instant::now();
            match idx.initial_scan().await {
                Ok(n) => tracing::info!(
                    indexados = n,
                    segundos = started.elapsed().as_secs(),
                    "second-brain: escaneo inicial"
                ),
                Err(e) => tracing::warn!("second-brain initial scan failed: {}", e),
            }
            match second_brain::watch(idx, roots).await {
                Ok(mut rx) => {
                    while let Some(ev) = rx.recv().await {
                        tracing::debug!(target: "second_brain", event = ?ev, "indexed");
                    }
                }
                Err(e) => tracing::warn!("second-brain watcher failed: {}", e),
            }
        });
        Ok(Some(handle))
    }

    pub async fn consolidate_once(&self) -> Result<mnemos::consolidator::ConsolidationReport> {
        let kind = self.synthesizer_kind();
        let report = background::run_once(&self.store, &kind)
            .await
            .map_err(|e| crate::error::Error::Other(e.to_string()))?;
        Ok(report)
    }

    /// Destila a petición los documentos cuya ruta contiene `needle`. Sin `apply` no
    /// escribe nada.
    pub async fn distill_matching(
        &self,
        needle: &str,
        limit: usize,
        apply: bool,
    ) -> Result<Vec<mnemos::consolidator::DistilledDocument>> {
        let kind = self.synthesizer_kind();
        background::distill_matching(&self.store, &kind, needle, limit, apply)
            .await
            .map_err(|e| crate::error::Error::Other(e.to_string()))
    }

    pub async fn bootstrap_identity(
        &self,
        soul_path: Option<&Path>,
        user_path: Option<&Path>,
    ) -> Result<()> {
        if let Some(p) = soul_path {
            if p.exists() {
                let body = std::fs::read_to_string(p)?;
                self.store
                    .cold()
                    .set_identity(&self.config.identity, Some(body.trim()))
                    .await?;
            }
        }
        if let Some(p) = user_path {
            if p.exists() {
                let body = std::fs::read_to_string(p)?;
                let v = serde_json::json!({ "profile_markdown": body });
                self.store.cold().set_user_profile("default", v).await?;
            }
        }
        Ok(())
    }
}

/// Build the configured embedder, returning `None` for keyword-only search.
///
/// For `Fastembed` this prefers the embedder published by a running `mnemos daemon`
/// over loading a second copy of the ONNX model: the model costs ~1.1 GB of *private*
/// resident memory per process (ONNX Runtime copies the weights into its own arena
/// instead of mapping the file), and every MCP client spawns its own `mnemos`, so
/// loading locally everywhere makes RAM scale with the number of open sessions.
///
/// Falls back to a local model when no daemon is listening, so nothing breaks when
/// the daemon is down — it just costs the gigabyte again.
pub async fn build_embedder(cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
    if matches!(cfg, EmbedderConfig::Fastembed { .. }) {
        if let Some(shared) = connect_shared_embedder(cfg).await {
            return Some(shared);
        }
    }
    build_embedder_local(cfg).await
}

/// El modelo local que pide el config. `None` si no es local o si el nombre no existe:
/// eso se avisa y la búsqueda queda solo por palabras, que `mnemos doctor` señala.
#[cfg(feature = "fastembed")]
fn local_model(cfg: &EmbedderConfig) -> Option<mnemos::embeddings::fastembed_local::ModelSpec> {
    let EmbedderConfig::Fastembed { model } = cfg else {
        return None;
    };
    match mnemos::embeddings::fastembed_local::ModelSpec::by_name(model.as_deref()) {
        Ok(spec) => Some(spec),
        Err(e) => {
            tracing::warn!("{e}; embeddings disabled");
            None
        }
    }
}

/// Segundos sin peticiones tras los que el daemon suelta el modelo de embeddings
/// (`MNEMOS_EMBED_IDLE_SECS`; `0` = no soltarlo nunca). Ver `embeddings::idle`.
#[cfg(feature = "fastembed")]
const DEFAULT_EMBED_IDLE_SECS: u64 = 120;

/// En el daemon, el modelo local se envuelve para liberarlo cuando lleva un rato sin
/// uso: es ~1 GB que el resto del tiempo no hace nada. Se carga igualmente al arrancar
/// (`initial`) para que un modelo roto se note en el arranque y no en la primera
/// búsqueda. Otros embedders (HTTP) no ocupan memoria y se dejan como están.
#[cfg(feature = "fastembed")]
fn release_when_idle(
    cfg: &EmbedderConfig,
    loaded: Option<Arc<dyn Embedder>>,
) -> Option<Arc<dyn Embedder>> {
    use mnemos::embeddings::fastembed_local::LocalEmbedder;
    use mnemos::embeddings::idle::IdleEmbedder;
    let Some(spec) = local_model(cfg) else {
        return loaded;
    };
    let loaded = loaded?;
    let idle = std::env::var("MNEMOS_EMBED_IDLE_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_EMBED_IDLE_SECS);
    let loader: mnemos::embeddings::idle::Loader =
        Arc::new(move || LocalEmbedder::new(spec).map(|e| Arc::new(e) as Arc<dyn Embedder>));
    Some(IdleEmbedder::new(
        loaded.dim(),
        loaded.model_id(),
        std::time::Duration::from_secs(idle),
        loader,
        Some(loaded),
    ))
}

#[cfg(not(feature = "fastembed"))]
fn release_when_idle(
    _cfg: &EmbedderConfig,
    loaded: Option<Arc<dyn Embedder>>,
) -> Option<Arc<dyn Embedder>> {
    loaded
}

/// Try the daemon's shared embedder. `None` on any failure — the caller falls back.
#[cfg(unix)]
async fn connect_shared_embedder(cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
    // The expected model id guards vector compatibility: a daemon serving a different
    // model would silently produce vectors that are not comparable with what is already
    // stored. When this binary lacks the fastembed feature there is nothing to compare
    // against, and borrowing whatever the daemon serves is strictly better than no
    // semantic search at all. The expected id is the configured model's, so a daemon
    // still serving the previous model is refused until it restarts with the new one.
    #[cfg(feature = "fastembed")]
    let expected = Some(local_model(cfg)?.model_id);
    #[cfg(not(feature = "fastembed"))]
    let expected: Option<&str> = {
        let _ = cfg;
        None
    };

    match mnemos::embed_ipc::DaemonEmbedder::connect(expected).await {
        Ok(e) => {
            tracing::info!(model = %e.model_id(), "using the daemon's shared embedder");
            Some(Arc::new(e))
        }
        Err(e) => {
            tracing::debug!("shared embedder unavailable ({e}); loading a local model");
            None
        }
    }
}

/// El embedder compartido viaja por un socket AF_UNIX, así que fuera de Unix no hay
/// nada que pedir prestado: cada proceso carga su propia copia del modelo. Es la misma
/// degradación que ya hace `embed_ipc::serve`, y sin este contrapunto `mnemos-core` ni
/// siquiera compilaba en Windows — `DaemonEmbedder` está tras `#[cfg(unix)]`.
#[cfg(not(unix))]
async fn connect_shared_embedder(_cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
    None
}

/// Build the embedder in-process, always loading the model locally.
/// Async because fastembed init is blocking (ONNX Runtime + possible model download);
/// it runs via `spawn_blocking` to avoid starving the tokio executor.
pub async fn build_embedder_local(cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
    match cfg {
        EmbedderConfig::None => None,
        EmbedderConfig::Fastembed { .. } => {
            #[cfg(feature = "fastembed")]
            {
                let spec = local_model(cfg)?;
                let result = tokio::task::spawn_blocking(move || {
                    mnemos::embeddings::fastembed_local::LocalEmbedder::new(spec)
                })
                .await;
                match result {
                    Ok(Ok(e)) => Some(Arc::new(e)),
                    Ok(Err(e)) => {
                        tracing::warn!("fastembed init failed: {e}; embeddings disabled");
                        None
                    }
                    Err(e) => {
                        tracing::warn!("fastembed spawn_blocking failed: {e}; embeddings disabled");
                        None
                    }
                }
            }
            #[cfg(not(feature = "fastembed"))]
            {
                tracing::warn!(
                    "embedder.kind=fastembed but binary was built without the `fastembed` feature"
                );
                None
            }
        }
        EmbedderConfig::Http {
            url,
            model,
            api_key_env,
            dim,
        } => {
            #[cfg(feature = "http-embeddings")]
            {
                let key = api_key_env.as_ref().and_then(|k| std::env::var(k).ok());
                Some(Arc::new(mnemos::embeddings::http::HttpEmbedder::new(
                    url.clone(),
                    model.clone(),
                    key,
                    *dim,
                )))
            }
            #[cfg(not(feature = "http-embeddings"))]
            {
                let _ = (url, model, api_key_env, dim);
                tracing::warn!(
                    "embedder.kind=http but binary was built without the `http-embeddings` feature"
                );
                None
            }
        }
    }
}

/// El router de la app. Con motor local, el proveedor `local` se registra solo apuntando
/// al endpoint que resultó: activar `local_llm` basta, sin duplicar la URL en
/// `llm.providers`. Si el usuario ya declaró un `local` a mano, manda el suyo.
fn router_for(config: &AppConfig, engine: Option<&LocalEngine>) -> Result<Router> {
    let mut llm_cfg = config.llm.clone();
    if let Some(engine) = engine {
        llm_cfg
            .providers
            .entry("local".to_string())
            .or_insert_with(|| ProviderConfig {
                api_key: None,
                api_key_env: None,
                base_url: Some(engine.base_url().to_string()),
                extra: Default::default(),
            });
    }
    Ok(Router::from_config(llm_cfg)?)
}

/// Vuelve a buscar el motor local cuando el arranque no lo encontró. Devuelve el
/// sintetizador LLM y el motor, que quien llama debe mantener vivo: si lo arrancó Mnemos,
/// soltarlo lo mata.
pub(crate) async fn late_local_synthesizer(
    config: &AppConfig,
) -> Option<(SynthesizerKind, Arc<LocalEngine>)> {
    if !config.local_llm.enabled {
        return None;
    }
    let engine = match LocalEngine::ensure(&config.local_llm).await {
        Ok(Some(e)) => Arc::new(e),
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!("llm local sigue sin estar disponible: {e}");
            return None;
        }
    };
    let model = resolve_consolidation_model(config, Some(&engine)).await?;
    let router = match router_for(config, Some(&engine)) {
        Ok(r) => Arc::new(r),
        Err(e) => {
            tracing::warn!("no se pudo montar el router con el motor local: {e}");
            return None;
        }
    };
    tracing::info!("llm local: el motor apareció; la consolidación pasa a usar `{model}`");
    Some((
        SynthesizerKind::Llm {
            router,
            model: Some(model),
            chunk_chars: config.consolidation_chunk_chars,
        },
        engine,
    ))
}

/// Con qué modelo consolidar.
///
/// Lo configurado manda siempre. Si no hay nada configurado pero sí motor local, se le
/// pregunta **qué tiene cargado** en vez de adivinar un nombre: con un motor local no se
/// elige de un catálogo, se usa lo que hay, y un id inventado lo rechazan servidores como
/// Ollama. Si no contesta o no declara modelos, se devuelve `None` y la consolidación
/// sigue con el sintetizador heurístico.
async fn resolve_consolidation_model(
    config: &AppConfig,
    engine: Option<&LocalEngine>,
) -> Option<String> {
    if let Some(m) = &config.consolidation_model {
        return Some(m.clone());
    }
    let engine = engine?;
    let provider = LocalProvider::new(ProviderConfig {
        api_key: None,
        api_key_env: None,
        base_url: Some(engine.base_url().to_string()),
        extra: Default::default(),
    })
    .ok()?;
    match provider.list_models().await {
        Ok(models) => match models.into_iter().next() {
            Some(id) => {
                tracing::info!("consolidación con el modelo local `{id}`");
                Some(format!("local/{id}"))
            }
            None => {
                tracing::warn!(
                    "el motor local no declara ningún modelo en /models; \
                     fija `consolidation_model: local/<modelo>` para usarlo"
                );
                None
            }
        },
        Err(e) => {
            tracing::warn!("no se pudo leer /models del motor local: {e}");
            None
        }
    }
}

fn build_policy(cfg: &ToolPolicyConfig) -> Arc<dyn ToolPolicy> {
    if cfg.allow_all {
        Arc::new(AllowAllPolicy)
    } else {
        Arc::new(AllowListPolicy {
            allowed: cfg.allow_list.iter().cloned().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm_router::LocalEngineConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Motor local de mentira: a todo contesta con una lista de un modelo.
    async fn engine_with_model(id: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = format!(r#"{{"data":[{{"id":"{id}"}}]}}"#);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = socket.read(&mut buf).await;
                    let res = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(res.as_bytes()).await;
                    let _ = socket.flush().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    fn config_with_local(base_url: &str) -> AppConfig {
        AppConfig {
            local_llm: LocalEngineConfig {
                enabled: true,
                base_url: Some(base_url.to_string()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// El caso del arranque del equipo: el motor no estaba cuando arrancó el daemon y
    /// aparece después. El reintento lo adopta y consolida con lo que tiene cargado.
    #[tokio::test]
    async fn a_late_engine_is_adopted() {
        let url = engine_with_model("qwen3:8b").await;
        let (kind, engine) = late_local_synthesizer(&config_with_local(&url))
            .await
            .expect("el motor está escuchando: debe adoptarse");
        assert_eq!(engine.base_url(), url);
        match kind {
            SynthesizerKind::Llm { router, model, .. } => {
                assert_eq!(model.as_deref(), Some("local/qwen3:8b"));
                assert!(router.config().providers.contains_key("local"));
            }
            SynthesizerKind::Heuristic => panic!("debía pasar al sintetizador LLM"),
        }
    }

    /// El caso de producción: `consolidation_model: local/<modelo>` fijado. Se respeta el
    /// modelo configurado y, sobre todo, el router gana el proveedor `local` que le
    /// faltaba —sin él, cada ciclo fallaba con `unknown provider: local`—.
    #[tokio::test]
    async fn a_late_engine_keeps_the_configured_model() {
        let url = engine_with_model("otro-modelo").await;
        let mut cfg = config_with_local(&url);
        cfg.consolidation_model = Some("local/qwen3:8b".into());
        let (kind, _engine) = late_local_synthesizer(&cfg).await.unwrap();
        match kind {
            SynthesizerKind::Llm { router, model, .. } => {
                assert_eq!(model.as_deref(), Some("local/qwen3:8b"));
                assert!(router.config().providers.contains_key("local"));
            }
            SynthesizerKind::Heuristic => panic!("debía pasar al sintetizador LLM"),
        }
    }

    /// Sigue sin motor: no es un error, se reintenta en el ciclo siguiente.
    #[tokio::test]
    async fn still_no_engine_keeps_waiting() {
        assert!(
            late_local_synthesizer(&config_with_local("http://127.0.0.1:1/v1"))
                .await
                .is_none()
        );
    }

    /// Con el motor local apagado no se busca nada, aunque haya uno escuchando.
    #[tokio::test]
    async fn disabled_engine_is_never_probed() {
        let url = engine_with_model("qwen3:8b").await;
        let mut cfg = config_with_local(&url);
        cfg.local_llm.enabled = false;
        assert!(late_local_synthesizer(&cfg).await.is_none());
    }
}
