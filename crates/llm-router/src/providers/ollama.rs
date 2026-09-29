use crate::config::ProviderConfig;
use crate::error::Result;
use crate::message::{ChatRequest, ChatResponse, ContentBlock, Role, Usage};
use crate::provider::LlmProvider;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

const DEFAULT_BASE: &str = "http://localhost:11434";

pub struct OllamaProvider {
    base_url: String,
    client: reqwest::Client,
}

impl OllamaProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        Ok(Self {
            base_url: cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string()),
            client: reqwest::Client::new(),
        })
    }
}

#[async_trait]
impl LlmProvider for OllamaProvider {
    fn name(&self) -> &'static str {
        "ollama"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        let mut messages = Vec::new();
        if let Some(sys) = &req.system {
            messages.push(OllamaMsg {
                role: "system".into(),
                content: sys.clone(),
            });
        }
        for m in &req.messages {
            let role = match m.role {
                Role::System => "system",
                Role::User => "user",
                Role::Assistant => "assistant",
                Role::Tool => "tool",
            };
            let text = m
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            messages.push(OllamaMsg {
                role: role.into(),
                content: text,
            });
        }
        let body = OllamaReq {
            model: req.model.clone(),
            messages,
            stream: false,
            options: OllamaOpts {
                temperature: req.temperature,
            },
        };
        let url = format!("{}/api/chat", self.base_url);
        let res = self.client.post(&url).json(&body).send().await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(crate::error::Error::Provider(format!(
                "ollama {}: {}",
                status, txt
            )));
        }
        let parsed: OllamaResp = res.json().await?;
        Ok(ChatResponse {
            model: parsed.model,
            content: vec![ContentBlock::Text {
                text: parsed.message.content,
            }],
            stop_reason: parsed.done_reason,
            usage: Usage {
                input_tokens: parsed.prompt_eval_count.unwrap_or(0),
                output_tokens: parsed.eval_count.unwrap_or(0),
            },
        })
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let url = format!("{}/api/tags", self.base_url);
        let res = self.client.get(&url).send().await?;
        let parsed: OllamaTags = res.json().await?;
        Ok(parsed.models.into_iter().map(|m| m.name).collect())
    }

    /// `keep_alive: 0` sin prompt descarga el modelo en el acto (ver `LocalProvider`).
    async fn release(&self, model: &str) -> Result<()> {
        let _ = self
            .client
            .post(format!("{}/api/generate", self.base_url))
            .json(&serde_json::json!({ "model": model, "keep_alive": 0 }))
            .send()
            .await;
        Ok(())
    }
}

#[derive(Serialize)]
struct OllamaReq {
    model: String,
    messages: Vec<OllamaMsg>,
    stream: bool,
    options: OllamaOpts,
}

#[derive(Serialize)]
struct OllamaOpts {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

#[derive(Serialize, Deserialize)]
struct OllamaMsg {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct OllamaResp {
    model: String,
    message: OllamaMsg,
    done_reason: Option<String>,
    prompt_eval_count: Option<u32>,
    eval_count: Option<u32>,
}

#[derive(Deserialize)]
struct OllamaTags {
    models: Vec<OllamaTagEntry>,
}

#[derive(Deserialize)]
struct OllamaTagEntry {
    name: String,
}
