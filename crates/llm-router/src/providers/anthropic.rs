use crate::config::ProviderConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse, ContentBlock, Role, Usage};
use crate::provider::{ChatStream, LlmProvider, StreamEvent};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const DEFAULT_BASE: &str = "https://api.anthropic.com/v1";
const API_VERSION: &str = "2023-06-01";

pub struct AnthropicProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        let api_key = cfg
            .resolved_api_key()
            .ok_or_else(|| Error::MissingApiKey("anthropic".into()))?;
        Ok(Self {
            api_key,
            base_url: cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string()),
            client: reqwest::Client::new(),
        })
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        let body = build_body(&req, false);
        let url = format!("{}/messages", self.base_url);
        let res = self
            .client
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(Error::Provider(format!("anthropic {}: {}", status, txt)));
        }
        let parsed: AnthropicResponse = res.json().await?;
        Ok(ChatResponse {
            model: parsed.model,
            content: parsed
                .content
                .into_iter()
                .map(|b| match b {
                    AnthropicBlock::Text { text } => ContentBlock::Text { text },
                    AnthropicBlock::ToolUse { id, name, input } => {
                        ContentBlock::ToolUse { id, name, input }
                    }
                })
                .collect(),
            stop_reason: parsed.stop_reason,
            usage: Usage {
                input_tokens: parsed.usage.input_tokens,
                output_tokens: parsed.usage.output_tokens,
            },
        })
    }

    async fn chat_stream<'a>(&'a self, req: ChatRequest) -> Result<ChatStream<'a>> {
        let body = build_body(&req, true);
        let url = format!("{}/messages", self.base_url);
        let res = self
            .client
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(Error::Provider(format!("anthropic {}: {}", status, txt)));
        }
        let byte_stream = res.bytes_stream();
        let sse = byte_stream.eventsource();
        let mapped = sse.filter_map(|ev| async move {
            match ev {
                Err(e) => Some(Err(Error::Provider(format!("sse error: {e}")))),
                Ok(ev) => parse_anthropic_event(&ev.event, &ev.data).map(Ok),
            }
        });
        Ok(Box::pin(mapped))
    }
}

fn parse_anthropic_event(event: &str, data: &str) -> Option<StreamEvent> {
    if data.is_empty() {
        return None;
    }
    match event {
        "content_block_start" => {
            let v: Value = serde_json::from_str(data).ok()?;
            let block = v.get("content_block")?;
            let ty = block.get("type")?.as_str()?;
            if ty == "tool_use" {
                let id = block.get("id")?.as_str()?.to_string();
                let name = block.get("name")?.as_str()?.to_string();
                Some(StreamEvent::ToolUseStart { id, name })
            } else {
                None
            }
        }
        "content_block_delta" => {
            let v: Value = serde_json::from_str(data).ok()?;
            let delta = v.get("delta")?;
            let ty = delta.get("type")?.as_str()?;
            match ty {
                "text_delta" => {
                    let text = delta.get("text")?.as_str()?.to_string();
                    Some(StreamEvent::Text(text))
                }
                "input_json_delta" => {
                    let partial = delta.get("partial_json")?.as_str()?.to_string();
                    let id = v
                        .get("index")
                        .map(|i| i.to_string())
                        .unwrap_or_default();
                    Some(StreamEvent::ToolUseDelta {
                        id,
                        partial_input: partial,
                    })
                }
                _ => None,
            }
        }
        "message_stop" => Some(StreamEvent::Done { stop_reason: None }),
        "error" => {
            let v: Value = serde_json::from_str(data).ok()?;
            Some(StreamEvent::Error(
                v.get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("anthropic stream error")
                    .into(),
            ))
        }
        _ => None,
    }
}

fn build_body(req: &ChatRequest, stream: bool) -> AnthropicRequest {
    let (system, messages) = build_messages(req);
    AnthropicRequest {
        model: req.model.clone(),
        messages,
        system,
        max_tokens: req.max_tokens.unwrap_or(4096),
        temperature: req.temperature,
        stream,
        tools: if req.tools.is_empty() {
            None
        } else {
            Some(
                req.tools
                    .iter()
                    .map(|t| AnthropicTool {
                        name: t.name.clone(),
                        description: t.description.clone(),
                        input_schema: t.input_schema.clone(),
                    })
                    .collect(),
            )
        },
    }
}

fn build_messages(req: &ChatRequest) -> (Option<String>, Vec<AnthropicMessage>) {
    let mut sys = req.system.clone();
    let mut out = Vec::new();
    for m in &req.messages {
        match m.role {
            Role::System => {
                let text = collect_text(&m.content);
                sys = Some(match sys.take() {
                    Some(prev) => format!("{prev}\n\n{text}"),
                    None => text,
                });
            }
            Role::Tool => {
                out.push(AnthropicMessage {
                    role: "user".into(),
                    content: m.content.iter().map(content_block_to_anthropic).collect(),
                });
            }
            Role::User => out.push(AnthropicMessage {
                role: "user".into(),
                content: m.content.iter().map(content_block_to_anthropic).collect(),
            }),
            Role::Assistant => out.push(AnthropicMessage {
                role: "assistant".into(),
                content: m.content.iter().map(content_block_to_anthropic).collect(),
            }),
        }
    }
    (sys, out)
}

fn content_block_to_anthropic(b: &ContentBlock) -> AnthropicBlock {
    match b {
        ContentBlock::Text { text } => AnthropicBlock::Text { text: text.clone() },
        ContentBlock::ToolUse { id, name, input } => AnthropicBlock::ToolUse {
            id: id.clone(),
            name: name.clone(),
            input: input.clone(),
        },
        ContentBlock::ToolResult { tool_use_id, content, is_error: _ } => {
            AnthropicBlock::Text {
                text: format!("[tool_result {}] {}", tool_use_id, content),
            }
        }
    }
}

fn collect_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Serialize)]
struct AnthropicRequest {
    model: String,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<AnthropicTool>>,
    #[serde(default)]
    stream: bool,
}

#[derive(Serialize)]
struct AnthropicTool {
    name: String,
    description: String,
    input_schema: Value,
}

#[derive(Serialize, Deserialize)]
struct AnthropicMessage {
    role: String,
    content: Vec<AnthropicBlock>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicBlock {
    Text { text: String },
    ToolUse { id: String, name: String, input: Value },
}

#[derive(Deserialize)]
struct AnthropicResponse {
    model: String,
    content: Vec<AnthropicBlock>,
    stop_reason: Option<String>,
    usage: AnthropicUsage,
}

#[derive(Deserialize)]
struct AnthropicUsage {
    input_tokens: u32,
    output_tokens: u32,
}
