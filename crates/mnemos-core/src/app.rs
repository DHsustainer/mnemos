use crate::background::{self, SynthesizerKind};
use crate::config::{AppConfig, EmbedderConfig, ToolPolicyConfig};
use crate::error::Result;
use agent_core::{Agent, AgentConfig, AgentTurn, AllowAllPolicy, AllowListPolicy, ToolPolicy};
use llm_router::Router;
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
        Self::boot_with_embedder(config, embedder).await
    }

    async fn boot_with_embedder(
        config: AppConfig,
        embedder: Option<Arc<dyn Embedder>>,
    ) -> Result<Self> {
        let store = Mnemos::open_with_embedder(config.mnemos.clone(), embedder).await?;
        let router = Arc::new(Router::from_config(config.llm.clone())?);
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
            let icfg = IndexerConfig {
                roots: config.second_brain_roots.clone(),
                ..Default::default()
            };
            Some(Arc::new(Indexer::new(icfg, store.clone())))
        };

        Ok(Self {
            config,
            store,
            router,
            agent,
            indexer,
        })
    }

    pub async fn chat(&self, session_id: &str, message: &str) -> Result<AgentTurn> {
        Ok(self.agent.chat(session_id, message).await?)
    }

    /// Choose the consolidation synthesizer. Uses the LLM synthesizer when a
    /// `consolidation_model` is configured (e.g. `ollama/llama3.1`, keeping
    /// consolidation off any paid API) or when the router has a default model;
    /// otherwise falls back to the heuristic synthesizer (no LLM calls).
    fn synthesizer_kind(&self) -> SynthesizerKind {
        let model = self.config.consolidation_model.clone();
        if model.is_some() || self.router.config().default.is_some() {
            SynthesizerKind::Llm {
                router: self.router.clone(),
                model,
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

    pub fn spawn_consolidator(&self) -> JoinHandle<()> {
        let kind = self.synthesizer_kind();
        background::spawn(
            self.store.clone(),
            kind,
            self.config.mnemos.consolidation_interval_secs,
            self.config.webhooks.clone(),
        )
    }

    pub async fn spawn_second_brain(&self) -> Result<Option<JoinHandle<()>>> {
        let Some(indexer) = &self.indexer else {
            return Ok(None);
        };
        let count = indexer.initial_scan().await.unwrap_or_else(|e| {
            tracing::warn!("second-brain initial scan failed: {}", e);
            0
        });
        if count > 0 {
            tracing::info!(indexed = count, "second-brain initial scan");
        }
        let roots = self.config.second_brain_roots.clone();
        let idx = indexer.clone();
        let handle = tokio::spawn(async move {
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
    if matches!(cfg, EmbedderConfig::Fastembed) {
        if let Some(shared) = connect_shared_embedder().await {
            return Some(shared);
        }
    }
    build_embedder_local(cfg).await
}

/// Try the daemon's shared embedder. `None` on any failure — the caller falls back.
async fn connect_shared_embedder() -> Option<Arc<dyn Embedder>> {
    // The expected model id guards vector compatibility: a daemon serving a different
    // model would silently produce vectors that are not comparable with what is already
    // stored. When this binary lacks the fastembed feature there is nothing to compare
    // against, and borrowing whatever the daemon serves is strictly better than no
    // semantic search at all.
    #[cfg(feature = "fastembed")]
    let expected = Some(mnemos::embeddings::fastembed_local::LocalEmbedder::DEFAULT_MODEL_ID);
    #[cfg(not(feature = "fastembed"))]
    let expected: Option<&str> = None;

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

/// Build the embedder in-process, always loading the model locally.
/// Async because fastembed init is blocking (ONNX Runtime + possible model download);
/// it runs via `spawn_blocking` to avoid starving the tokio executor.
pub async fn build_embedder_local(cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
    match cfg {
        EmbedderConfig::None => None,
        EmbedderConfig::Fastembed => {
            #[cfg(feature = "fastembed")]
            {
                let result = tokio::task::spawn_blocking(
                    mnemos::embeddings::fastembed_local::LocalEmbedder::new_default,
                )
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

fn build_policy(cfg: &ToolPolicyConfig) -> Arc<dyn ToolPolicy> {
    if cfg.allow_all {
        Arc::new(AllowAllPolicy)
    } else {
        Arc::new(AllowListPolicy {
            allowed: cfg.allow_list.iter().cloned().collect(),
        })
    }
}
