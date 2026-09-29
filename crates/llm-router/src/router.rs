use crate::config::RouterConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse};
use crate::provider::{ChatStream, LlmProvider};
use crate::providers;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct Router {
    config: RouterConfig,
    providers: HashMap<String, Arc<dyn LlmProvider>>,
}

impl Router {
    pub fn from_config(config: RouterConfig) -> Result<Self> {
        let mut providers: HashMap<String, Arc<dyn LlmProvider>> = HashMap::new();
        for (name, cfg) in &config.providers {
            let provider: Arc<dyn LlmProvider> = match name.as_str() {
                "anthropic" => Arc::new(providers::anthropic::AnthropicProvider::new(cfg.clone())?),
                "openai" => Arc::new(providers::openai::OpenAiProvider::new(cfg.clone())?),
                "google" | "gemini" => {
                    Arc::new(providers::google::GoogleProvider::new(cfg.clone())?)
                }
                "ollama" => Arc::new(providers::ollama::OllamaProvider::new(cfg.clone())?),
                "local" => Arc::new(providers::local::LocalProvider::new(cfg.clone())?),
                "openai-compat" | "openai_compatible" => Arc::new(
                    providers::openai_compat::OpenAiCompatProvider::new(cfg.clone())?,
                ),
                other => return Err(Error::UnknownProvider(other.into())),
            };
            providers.insert(name.clone(), provider);
        }
        Ok(Self { config, providers })
    }

    pub fn config(&self) -> &RouterConfig {
        &self.config
    }

    pub async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        let model_id = if req.model.is_empty() {
            self.config
                .default
                .clone()
                .ok_or_else(|| Error::Other("no default model and request.model empty".into()))?
        } else {
            req.model.clone()
        };
        let (provider_name, model) = parse_model_id(&model_id)?;
        let provider = self
            .providers
            .get(provider_name)
            .ok_or_else(|| Error::UnknownProvider(provider_name.into()))?;
        let mut req = req;
        req.model = model.to_string();
        match provider.chat(req.clone()).await {
            Ok(r) => Ok(r),
            Err(e) => {
                if let Some(fallback) = &self.config.fallback {
                    tracing::warn!(
                        "primary provider failed ({}); falling back to {}",
                        e,
                        fallback
                    );
                    let (fp, fm) = parse_model_id(fallback)?;
                    let p = self
                        .providers
                        .get(fp)
                        .ok_or_else(|| Error::UnknownProvider(fp.into()))?;
                    req.model = fm.to_string();
                    p.chat(req).await
                } else {
                    Err(e)
                }
            }
        }
    }

    pub async fn chat_stream(&self, req: ChatRequest) -> Result<ChatStream<'_>> {
        let model_id = if req.model.is_empty() {
            self.config
                .default
                .clone()
                .ok_or_else(|| Error::Other("no default model and request.model empty".into()))?
        } else {
            req.model.clone()
        };
        let (provider_name, model) = parse_model_id(&model_id)?;
        let provider = self
            .providers
            .get(provider_name)
            .ok_or_else(|| Error::UnknownProvider(provider_name.into()))?;
        let mut req = req;
        req.model = model.to_string();
        provider.chat_stream(req).await
    }

    /// Libera el modelo `provider/model` en su motor (ver [`LlmProvider::release`]).
    pub async fn release(&self, model_id: &str) -> Result<()> {
        let (provider_name, model) = parse_model_id(model_id)?;
        match self.providers.get(provider_name) {
            Some(p) => p.release(model).await,
            None => Err(Error::UnknownProvider(provider_name.into())),
        }
    }

    pub fn provider_names(&self) -> Vec<String> {
        self.providers.keys().cloned().collect()
    }
}

fn parse_model_id(id: &str) -> Result<(&str, &str)> {
    id.split_once('/')
        .ok_or_else(|| Error::InvalidModelId(id.into()))
}
