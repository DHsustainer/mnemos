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
    pub async fn boot(config: AppConfig) -> Result<Self> {
        let embedder = build_embedder(&config.embedder).await;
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
/// Async because fastembed init is blocking (ONNX Runtime + possible model download);
/// it runs via `spawn_blocking` to avoid starving the tokio executor.
pub async fn build_embedder(cfg: &EmbedderConfig) -> Option<Arc<dyn Embedder>> {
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
