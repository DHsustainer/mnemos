//! Google Gemini provider.

use crate::config::ProviderConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse, ContentBlock, Role, Usage};
use crate::provider::LlmProvider;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

const DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";

pub struct GoogleProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl GoogleProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        let api_key = cfg
            .resolved_api_key()
            .ok_or_else(|| Error::MissingApiKey("google".into()))?;
        Ok(Self {
            api_key,
            base_url: cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string()),
            client: reqwest::Client::new(),
        })
    }
}

#[async_trait]
impl LlmProvider for GoogleProvider {
    fn name(&self) -> &'static str {
        "google"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        let mut contents = Vec::new();
        let mut system_instruction: Option<GContent> = None;
        if let Some(sys) = &req.system {
            system_instruction = Some(GContent {
                role: None,
                parts: vec![GPart::Text { text: sys.clone() }],
            });
        }
        for m in &req.messages {
            let role = match m.role {
                Role::Assistant => Some("model".to_string()),
                Role::User | Role::Tool => Some("user".to_string()),
                Role::System => continue,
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
            contents.push(GContent {
                role,
                parts: vec![GPart::Text { text }],
            });
        }
        let body = GRequest {
            contents,
            system_instruction,
            generation_config: GGenConfig {
                temperature: req.temperature,
                max_output_tokens: req.max_tokens,
            },
        };
        let url = format!(
            "{}/models/{}:generateContent?key={}",
            self.base_url, req.model, self.api_key
        );
        let res = self.client.post(&url).json(&body).send().await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(Error::Provider(format!("google {}: {}", status, txt)));
        }
        let parsed: GResponse = res.json().await?;
        let candidate = parsed
            .candidates
            .into_iter()
            .next()
            .ok_or_else(|| Error::Provider("no candidates".into()))?;
        let text = candidate
            .content
            .parts
            .into_iter()
            .filter_map(|p| match p {
                GPart::Text { text } => Some(text),
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(ChatResponse {
            model: req.model,
            content: vec![ContentBlock::Text { text }],
            stop_reason: candidate.finish_reason,
            usage: Usage {
                input_tokens: parsed.usage_metadata.prompt_token_count.unwrap_or(0),
                output_tokens: parsed.usage_metadata.candidates_token_count.unwrap_or(0),
            },
        })
    }
}

#[derive(Serialize)]
struct GRequest {
    contents: Vec<GContent>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "systemInstruction")]
    system_instruction: Option<GContent>,
    #[serde(rename = "generationConfig")]
    generation_config: GGenConfig,
}

#[derive(Serialize)]
struct GGenConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "maxOutputTokens")]
    max_output_tokens: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct GContent {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    parts: Vec<GPart>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum GPart {
    Text { text: String },
}

#[derive(Deserialize)]
struct GResponse {
    candidates: Vec<GCandidate>,
    #[serde(rename = "usageMetadata", default)]
    usage_metadata: GUsage,
}

#[derive(Deserialize)]
struct GCandidate {
    content: GContent,
    #[serde(rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct GUsage {
    #[serde(rename = "promptTokenCount")]
    prompt_token_count: Option<u32>,
    #[serde(rename = "candidatesTokenCount")]
    candidates_token_count: Option<u32>,
}
