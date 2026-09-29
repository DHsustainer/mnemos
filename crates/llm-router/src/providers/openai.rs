use crate::config::ProviderConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse, ContentBlock, Role, Usage};
use crate::provider::{ChatStream, LlmProvider, StreamEvent};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const DEFAULT_BASE: &str = "https://api.openai.com/v1";

pub struct OpenAiProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl OpenAiProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        let api_key = cfg
            .resolved_api_key()
            .ok_or_else(|| Error::MissingApiKey("openai".into()))?;
        Ok(Self {
            api_key,
            base_url: cfg.base_url.unwrap_or_else(|| DEFAULT_BASE.to_string()),
            client: reqwest::Client::new(),
        })
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    fn name(&self) -> &'static str {
        "openai"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        let body = build_request(&req);
        let url = format!("{}/chat/completions", self.base_url);
        let res = self
            .client
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(Error::Provider(format!("openai {}: {}", status, txt)));
        }
        let parsed: OaResponse = res.json().await?;
        let choice = parsed
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| Error::Provider("no choices returned".into()))?;
        let mut content = Vec::new();
        if let Some(text) = choice.message.content {
            if !text.is_empty() {
                content.push(ContentBlock::Text { text });
            }
        }
        if let Some(tool_calls) = choice.message.tool_calls {
            for tc in tool_calls {
                let input: Value =
                    serde_json::from_str(&tc.function.arguments).unwrap_or(Value::Null);
                content.push(ContentBlock::ToolUse {
                    id: tc.id,
                    name: tc.function.name,
                    input,
                });
            }
        }
        Ok(ChatResponse {
            model: parsed.model,
            content,
            stop_reason: Some(choice.finish_reason),
            usage: Usage {
                input_tokens: parsed.usage.prompt_tokens,
                output_tokens: parsed.usage.completion_tokens,
            },
        })
    }

    async fn chat_stream<'a>(&'a self, req: ChatRequest) -> Result<ChatStream<'a>> {
        let mut body = build_request(&req);
        body.stream = true;
        let url = format!("{}/chat/completions", self.base_url);
        let res = self
            .client
            .post(&url)
            .bearer_auth(&self.api_key)
            .header("accept", "text/event-stream")
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            let status = res.status();
            let txt = res.text().await.unwrap_or_default();
            return Err(Error::Provider(format!("openai {}: {}", status, txt)));
        }
        let sse = res.bytes_stream().eventsource();
        let mapped = sse.filter_map(|ev| async move {
            match ev {
                Err(e) => Some(Err(Error::Provider(format!("sse error: {e}")))),
                Ok(ev) => {
                    if ev.data == "[DONE]" {
                        return Some(Ok(StreamEvent::Done { stop_reason: None }));
                    }
                    let v: Value = match serde_json::from_str(&ev.data) {
                        Ok(v) => v,
                        Err(_) => return None,
                    };
                    let delta = v
                        .get("choices")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("delta"))?;
                    if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
                        if !text.is_empty() {
                            return Some(Ok(StreamEvent::Text(text.to_string())));
                        }
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                        for tc in tcs {
                            if let (Some(id), Some(name)) = (
                                tc.get("id").and_then(|i| i.as_str()),
                                tc.get("function")
                                    .and_then(|f| f.get("name"))
                                    .and_then(|n| n.as_str()),
                            ) {
                                return Some(Ok(StreamEvent::ToolUseStart {
                                    id: id.into(),
                                    name: name.into(),
                                }));
                            }
                            if let Some(args) = tc
                                .get("function")
                                .and_then(|f| f.get("arguments"))
                                .and_then(|a| a.as_str())
                            {
                                let id = tc
                                    .get("id")
                                    .and_then(|i| i.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                return Some(Ok(StreamEvent::ToolUseDelta {
                                    id,
                                    partial_input: args.into(),
                                }));
                            }
                        }
                    }
                    None
                }
            }
        });
        Ok(Box::pin(mapped))
    }
}

pub(crate) fn build_request(req: &ChatRequest) -> OaRequest {
    let mut messages = Vec::new();
    if let Some(sys) = &req.system {
        messages.push(OaMessage {
            role: "system".into(),
            content: Some(sys.clone()),
            tool_calls: None,
            tool_call_id: None,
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
        let mut tool_calls = None;
        let mut tool_call_id = None;
        for b in &m.content {
            match b {
                ContentBlock::ToolUse { id, name, input } => {
                    tool_calls.get_or_insert_with(Vec::new).push(OaToolCall {
                        id: id.clone(),
                        kind: "function".into(),
                        function: OaFunction {
                            name: name.clone(),
                            arguments: serde_json::to_string(input).unwrap_or_default(),
                        },
                    });
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    tool_call_id = Some(tool_use_id.clone());
                }
                _ => {}
            }
        }
        messages.push(OaMessage {
            role: role.into(),
            content: if text.is_empty() { None } else { Some(text) },
            tool_calls,
            tool_call_id,
        });
    }
    OaRequest {
        model: req.model.clone(),
        messages,
        temperature: req.temperature,
        max_tokens: req.max_tokens,
        tools: if req.tools.is_empty() {
            None
        } else {
            Some(
                req.tools
                    .iter()
                    .map(|t| OaTool {
                        kind: "function".into(),
                        function: OaFunctionDef {
                            name: t.name.clone(),
                            description: t.description.clone(),
                            parameters: t.input_schema.clone(),
                        },
                    })
                    .collect(),
            )
        },
        stream: false,
        reasoning_effort: req.reasoning_effort.clone(),
        response_format: req.response_format.clone(),
    }
}

#[derive(Serialize)]
pub(crate) struct OaRequest {
    pub model: String,
    pub messages: Vec<OaMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<OaTool>>,
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OaMessage {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OaToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OaTool {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: OaFunctionDef,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OaFunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OaToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: OaFunction,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OaFunction {
    pub name: String,
    pub arguments: String,
}

#[derive(Deserialize)]
struct OaResponse {
    model: String,
    choices: Vec<OaChoice>,
    usage: OaUsage,
}

#[derive(Deserialize)]
struct OaChoice {
    message: OaMessage,
    finish_reason: String,
}

#[derive(Deserialize)]
struct OaUsage {
    prompt_tokens: u32,
    completion_tokens: u32,
}
