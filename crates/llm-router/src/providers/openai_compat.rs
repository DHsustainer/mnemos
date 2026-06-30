//! Generic OpenAI-compatible provider. Works with: Groq, Together, DeepSeek,
//! Mistral La Plateforme, LM Studio, vLLM, any OpenAI-compatible endpoint.

use crate::config::ProviderConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse};
use crate::provider::LlmProvider;
use async_trait::async_trait;

use super::openai::OpenAiProvider;

pub struct OpenAiCompatProvider {
    inner: OpenAiProvider,
    #[allow(dead_code)]
    name: String,
}

impl OpenAiCompatProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        let name = cfg
            .extra
            .get("name")
            .cloned()
            .unwrap_or_else(|| "openai-compat".to_string());
        if cfg.base_url.is_none() {
            return Err(Error::Other(
                "openai-compat provider requires base_url".into(),
            ));
        }
        let inner = OpenAiProvider::new(cfg)?;
        Ok(Self { inner, name })
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn name(&self) -> &'static str {
        // we can't return dynamic &'static str; common label.
        "openai-compat"
    }
    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        self.inner.chat(req).await
    }
}
