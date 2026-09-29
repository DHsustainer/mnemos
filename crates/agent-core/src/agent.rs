//! Agent — orchestrates LLM, MCP tools, memory, skills.
//!
//! Public surface:
//!   - `chat(session_id, msg)` — blocking turn, returns full text + invocations.
//!   - `chat_stream(session_id, msg)` — async token stream.

use crate::context::{build_messages, build_system_prompt};
use crate::error::{Error, Result};
use crate::tooling::{collect_tools, split_tool_name};
use futures::stream::{BoxStream, StreamExt};
use llm_router::{ChatRequest, ContentBlock, Message, Role, Router, StreamEvent};
use mcp_client::McpManager;
use mnemos::{Episode, Mnemos, Role as MemRole};
use serde::{Deserialize, Serialize};
use skills::{RegistryClient, Skill};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Decision callback for tool invocations. Return `Allow` to proceed, `Deny`
/// to abort with a synthetic error, or `Ask(prompt_id)` to surface a UI prompt.
#[derive(Debug, Clone)]
pub enum ToolDecision {
    Allow,
    Deny(String),
}

#[async_trait::async_trait]
pub trait ToolPolicy: Send + Sync {
    async fn decide(&self, server: &str, tool: &str, input: &serde_json::Value) -> ToolDecision;
}

pub struct AllowAllPolicy;

#[async_trait::async_trait]
impl ToolPolicy for AllowAllPolicy {
    async fn decide(&self, _: &str, _: &str, _: &serde_json::Value) -> ToolDecision {
        ToolDecision::Allow
    }
}

/// Explicit allow-list policy. Tools NOT in the list yield `Deny`.
pub struct AllowListPolicy {
    pub allowed: std::collections::HashSet<String>,
}

#[async_trait::async_trait]
impl ToolPolicy for AllowListPolicy {
    async fn decide(&self, server: &str, tool: &str, _: &serde_json::Value) -> ToolDecision {
        let qualified = format!("{server}::{tool}");
        if self.allowed.contains(&qualified) || self.allowed.contains(server) {
            ToolDecision::Allow
        } else {
            ToolDecision::Deny(format!("tool {qualified} not allowed by policy"))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub identity: String,
    pub max_hot_episodes: i64,
    pub max_tool_iterations: usize,
    pub temperature: Option<f32>,
    /// Where installed skills live; if `None`, falls back to `~/.mnemos/skills/installed`.
    #[serde(default)]
    pub skills_install_dir: Option<PathBuf>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            identity: "mnemos".into(),
            max_hot_episodes: 40,
            max_tool_iterations: 6,
            temperature: Some(0.7),
            skills_install_dir: None,
        }
    }
}

pub struct Agent {
    pub config: AgentConfig,
    pub store: Mnemos,
    pub router: Router,
    pub mcp: McpManager,
    pub policy: Arc<dyn ToolPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTurn {
    pub text: String,
    pub tool_invocations: Vec<ToolInvocation>,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInvocation {
    pub server: String,
    pub tool: String,
    pub input: serde_json::Value,
    pub output: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, Serialize)]
pub enum AgentStreamEvent {
    Text(String),
    ToolCallStart {
        server: String,
        tool: String,
        input: serde_json::Value,
    },
    ToolCallEnd {
        server: String,
        tool: String,
        is_error: bool,
        output_preview: String,
    },
    Done {
        invocations: Vec<ToolInvocation>,
    },
    Error(String),
}

impl Agent {
    pub fn new(config: AgentConfig, store: Mnemos, router: Router, mcp: McpManager) -> Self {
        Self {
            config,
            store,
            router,
            mcp,
            policy: Arc::new(AllowAllPolicy),
        }
    }

    pub fn with_policy(mut self, policy: Arc<dyn ToolPolicy>) -> Self {
        self.policy = policy;
        self
    }

    pub async fn active_skills(&self, session_id: &str) -> Vec<Skill> {
        let activations = match self.store.sessions().active_skills(session_id).await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!("active_skills lookup failed: {}", e);
                return Vec::new();
            }
        };
        if activations.is_empty() {
            return Vec::new();
        }
        let install_dir = self
            .config
            .skills_install_dir
            .clone()
            .unwrap_or_else(|| RegistryClient::default_paths().1);
        let (cache, _) = RegistryClient::default_paths();
        let client = RegistryClient::new("unused".to_string(), cache, install_dir);
        let installed = client.installed_skills().unwrap_or_default();
        activations
            .into_iter()
            .filter_map(|a| {
                installed
                    .iter()
                    .find(|s| s.manifest.id == a.skill_id)
                    .cloned()
            })
            .collect()
    }

    pub async fn chat(&self, session_id: &str, user_input: &str) -> Result<AgentTurn> {
        // Remember the session so listings include it.
        let _ = self.store.sessions().upsert(session_id, None).await;
        self.store
            .hot()
            .append(Episode::new(session_id, MemRole::User, user_input))
            .await?;

        let skills = self.active_skills(session_id).await;
        let system_prompt = build_system_prompt(
            &self.store,
            &self.config.identity,
            session_id,
            &skills,
            user_input,
        )
        .await?;
        let mut messages =
            build_messages(&self.store, session_id, self.config.max_hot_episodes).await?;

        let qualified_tools = collect_tools(&self.mcp).await.unwrap_or_default();
        let llm_tools: Vec<llm_router::Tool> =
            qualified_tools.iter().map(|(_, t)| t.clone()).collect();

        let mut invocations = Vec::new();
        let mut final_text = String::new();
        let max_tool_chars = self.store.config().max_tool_output_chars;

        for _ in 0..self.config.max_tool_iterations.max(1) {
            let req = ChatRequest {
                model: String::new(),
                messages: messages.clone(),
                system: Some(system_prompt.clone()),
                tools: llm_tools.clone(),
                tool_choice: None,
                temperature: self.config.temperature,
                max_tokens: Some(4096),
                stream: false,
                reasoning_effort: None,
                response_format: None,
            };
            let resp = self.router.chat(req).await?;

            let mut text_acc = String::new();
            let mut tool_uses = Vec::new();
            for b in &resp.content {
                match b {
                    ContentBlock::Text { text } => {
                        if !text_acc.is_empty() {
                            text_acc.push('\n');
                        }
                        text_acc.push_str(text);
                    }
                    ContentBlock::ToolUse { id, name, input } => {
                        tool_uses.push((id.clone(), name.clone(), input.clone()));
                    }
                    _ => {}
                }
            }

            messages.push(Message {
                role: Role::Assistant,
                content: resp.content.clone(),
            });

            if tool_uses.is_empty() {
                final_text = text_acc;
                break;
            }

            let mut tool_results = Vec::new();
            for (id, qualified, input) in tool_uses {
                let (server, tool) = split_tool_name(&qualified)
                    .ok_or_else(|| Error::Other(format!("bad tool name: {qualified}")))?;
                // Consult policy
                let decision = self.policy.decide(server, tool, &input).await;
                if let ToolDecision::Deny(reason) = decision {
                    invocations.push(ToolInvocation {
                        server: server.into(),
                        tool: tool.into(),
                        input,
                        output: reason.clone(),
                        is_error: true,
                    });
                    tool_results.push(ContentBlock::ToolResult {
                        tool_use_id: id,
                        content: reason,
                        is_error: true,
                    });
                    continue;
                }
                match self.mcp.call(server, tool, input.clone()).await {
                    Ok(r) => {
                        let text = r
                            .content
                            .into_iter()
                            .filter_map(|c| match c {
                                mcp_client::ToolContent::Text { text } => Some(text),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        let truncated = truncate(&text, max_tool_chars);
                        invocations.push(ToolInvocation {
                            server: server.into(),
                            tool: tool.into(),
                            input,
                            output: truncated.clone(),
                            is_error: r.is_error,
                        });
                        tool_results.push(ContentBlock::ToolResult {
                            tool_use_id: id,
                            content: truncated,
                            is_error: r.is_error,
                        });
                    }
                    Err(e) => {
                        let msg = format!("tool error: {e}");
                        invocations.push(ToolInvocation {
                            server: server.into(),
                            tool: tool.into(),
                            input,
                            output: msg.clone(),
                            is_error: true,
                        });
                        tool_results.push(ContentBlock::ToolResult {
                            tool_use_id: id,
                            content: msg,
                            is_error: true,
                        });
                    }
                }
            }

            messages.push(Message {
                role: Role::User,
                content: tool_results,
            });
        }

        if final_text.is_empty() {
            final_text = "[no response]".into();
        }
        self.store
            .hot()
            .append(Episode::new(session_id, MemRole::Assistant, &final_text))
            .await?;

        Ok(AgentTurn {
            text: final_text,
            tool_invocations: invocations,
            session_id: session_id.into(),
        })
    }

    /// Streaming chat — drives the LLM iteratively, surfacing tool calls as
    /// discrete events. The **final** iteration (no tool_use) streams tokens
    /// directly from the provider's SSE feed.
    pub async fn chat_stream<'a>(
        &'a self,
        session_id: &'a str,
        user_input: &'a str,
    ) -> Result<BoxStream<'a, AgentStreamEvent>> {
        let _ = self.store.sessions().upsert(session_id, None).await;
        self.store
            .hot()
            .append(Episode::new(session_id, MemRole::User, user_input))
            .await?;

        let skills = self.active_skills(session_id).await;
        let system_prompt = build_system_prompt(
            &self.store,
            &self.config.identity,
            session_id,
            &skills,
            user_input,
        )
        .await?;
        let messages =
            build_messages(&self.store, session_id, self.config.max_hot_episodes).await?;

        let qualified_tools = collect_tools(&self.mcp).await.unwrap_or_default();
        let llm_tools: Vec<llm_router::Tool> =
            qualified_tools.iter().map(|(_, t)| t.clone()).collect();

        let store = self.store.clone();
        let router = self.router.clone();
        let mcp = &self.mcp;
        let policy = self.policy.clone();
        let max_tool_chars = self.store.config().max_tool_output_chars;
        let temperature = self.config.temperature;
        let max_iters = self.config.max_tool_iterations.max(1);
        let session_owned = session_id.to_string();

        let s = async_stream::stream! {
            let mut messages = messages;
            let collected_text = Arc::new(Mutex::new(String::new()));
            let invocations = Arc::new(Mutex::new(Vec::<ToolInvocation>::new()));

            for iter in 0..max_iters {
                let is_last = iter == max_iters - 1;

                // Phase 1: probe whether this iteration produces tool calls. We do this
                // with a non-streaming chat() because mid-stream tool detection across
                // providers is fragile. If there are no tools (or we're at max_iters),
                // we then re-issue a streaming call to flow tokens to the UI.
                let probe = router
                    .chat(ChatRequest {
                        model: String::new(),
                        messages: messages.clone(),
                        system: Some(system_prompt.clone()),
                        tools: llm_tools.clone(),
                        tool_choice: None,
                        temperature,
                        max_tokens: Some(4096),
                        stream: false,
                        reasoning_effort: None,
                        response_format: None,
                    })
                    .await;
                let resp = match probe {
                    Ok(r) => r,
                    Err(e) => {
                        yield AgentStreamEvent::Error(e.to_string());
                        return;
                    }
                };

                let mut text_acc = String::new();
                let mut tool_uses = Vec::new();
                for b in &resp.content {
                    match b {
                        ContentBlock::Text { text } => {
                            if !text_acc.is_empty() { text_acc.push('\n'); }
                            text_acc.push_str(text);
                        }
                        ContentBlock::ToolUse { id, name, input } => {
                            tool_uses.push((id.clone(), name.clone(), input.clone()));
                        }
                        _ => {}
                    }
                }
                messages.push(Message {
                    role: Role::Assistant,
                    content: resp.content.clone(),
                });

                // No tools used → this is the final turn. Re-issue as a streaming
                // call (no tool definitions, so providers will respond as plain text)
                // and emit token-by-token.
                if tool_uses.is_empty() {
                    let stream_req = ChatRequest {
                        model: String::new(),
                        messages: {
                            // Drop the assistant turn we just appended — we'll restream it.
                            let mut m = messages.clone();
                            m.pop();
                            m
                        },
                        system: Some(system_prompt.clone()),
                        tools: Vec::new(),
                        tool_choice: None,
                        temperature,
                        max_tokens: Some(4096),
                        stream: true,
                        reasoning_effort: None,
                        response_format: None,
                    };
                    match router.chat_stream(stream_req).await {
                        Ok(mut sse) => {
                            let mut streamed = String::new();
                            while let Some(ev) = sse.next().await {
                                match ev {
                                    Ok(StreamEvent::Text(t)) => {
                                        streamed.push_str(&t);
                                        yield AgentStreamEvent::Text(t);
                                    }
                                    Ok(StreamEvent::Done { .. }) => break,
                                    Ok(StreamEvent::Error(e)) => {
                                        yield AgentStreamEvent::Error(e);
                                        return;
                                    }
                                    Err(e) => {
                                        yield AgentStreamEvent::Error(e.to_string());
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            let mut guard = collected_text.lock().await;
                            if streamed.is_empty() {
                                // Provider didn't stream; fall back to the probe text.
                                guard.push_str(&text_acc);
                                if !text_acc.is_empty() {
                                    yield AgentStreamEvent::Text(text_acc.clone());
                                }
                            } else {
                                guard.push_str(&streamed);
                            }
                            drop(guard);
                        }
                        Err(_) => {
                            // Streaming failed — yield the probe text in one shot.
                            if !text_acc.is_empty() {
                                let mut guard = collected_text.lock().await;
                                guard.push_str(&text_acc);
                                drop(guard);
                                yield AgentStreamEvent::Text(text_acc);
                            }
                        }
                    }
                    break;
                }

                let mut tool_results = Vec::new();
                for (id, qualified, input) in tool_uses {
                    let (server, tool) = match split_tool_name(&qualified) {
                        Some(t) => t,
                        None => {
                            yield AgentStreamEvent::Error(format!("bad tool name: {qualified}"));
                            return;
                        }
                    };
                    let decision = policy.decide(server, tool, &input).await;
                    if let ToolDecision::Deny(reason) = decision {
                        invocations.lock().await.push(ToolInvocation {
                            server: server.into(),
                            tool: tool.into(),
                            input,
                            output: reason.clone(),
                            is_error: true,
                        });
                        yield AgentStreamEvent::ToolCallEnd {
                            server: server.into(),
                            tool: tool.into(),
                            is_error: true,
                            output_preview: reason.clone(),
                        };
                        tool_results.push(ContentBlock::ToolResult {
                            tool_use_id: id,
                            content: reason,
                            is_error: true,
                        });
                        continue;
                    }
                    yield AgentStreamEvent::ToolCallStart {
                        server: server.into(),
                        tool: tool.into(),
                        input: input.clone(),
                    };
                    match mcp.call(server, tool, input.clone()).await {
                        Ok(r) => {
                            let text = r.content.into_iter().filter_map(|c| match c {
                                mcp_client::ToolContent::Text { text } => Some(text),
                                _ => None,
                            }).collect::<Vec<_>>().join("\n");
                            let truncated = truncate(&text, max_tool_chars);
                            invocations.lock().await.push(ToolInvocation {
                                server: server.into(),
                                tool: tool.into(),
                                input,
                                output: truncated.clone(),
                                is_error: r.is_error,
                            });
                            yield AgentStreamEvent::ToolCallEnd {
                                server: server.into(),
                                tool: tool.into(),
                                is_error: r.is_error,
                                output_preview: truncate(&truncated, 240),
                            };
                            tool_results.push(ContentBlock::ToolResult {
                                tool_use_id: id,
                                content: truncated,
                                is_error: r.is_error,
                            });
                        }
                        Err(e) => {
                            let msg = format!("tool error: {e}");
                            invocations.lock().await.push(ToolInvocation {
                                server: server.into(),
                                tool: tool.into(),
                                input,
                                output: msg.clone(),
                                is_error: true,
                            });
                            yield AgentStreamEvent::ToolCallEnd {
                                server: server.into(),
                                tool: tool.into(),
                                is_error: true,
                                output_preview: msg.clone(),
                            };
                            tool_results.push(ContentBlock::ToolResult {
                                tool_use_id: id,
                                content: msg,
                                is_error: true,
                            });
                        }
                    }
                }
                messages.push(Message {
                    role: Role::User,
                    content: tool_results,
                });
                if is_last {
                    // Force one final no-tools streaming pass so the user sees a closing answer.
                    let final_req = ChatRequest {
                        model: String::new(),
                        messages: messages.clone(),
                        system: Some(system_prompt.clone()),
                        tools: Vec::new(),
                        tool_choice: None,
                        temperature,
                        max_tokens: Some(4096),
                        stream: true,
                        reasoning_effort: None,
                        response_format: None,
                    };
                    if let Ok(mut sse) = router.chat_stream(final_req).await {
                        let mut streamed = String::new();
                        while let Some(ev) = sse.next().await {
                            match ev {
                                Ok(StreamEvent::Text(t)) => {
                                    streamed.push_str(&t);
                                    yield AgentStreamEvent::Text(t);
                                }
                                Ok(StreamEvent::Done { .. }) => break,
                                _ => {}
                            }
                        }
                        collected_text.lock().await.push_str(&streamed);
                    }
                    break;
                }
            }

            let final_text = {
                let g = collected_text.lock().await;
                if g.is_empty() { "[no response]".to_string() } else { g.clone() }
            };
            let _ = store.hot().append(Episode::new(&session_owned, MemRole::Assistant, &final_text)).await;
            let invs = invocations.lock().await.clone();
            yield AgentStreamEvent::Done { invocations: invs };
        };
        Ok(Box::pin(s))
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let cut: String = s.chars().take(max_chars).collect();
    let dropped = s.chars().count() - max_chars;
    format!("{cut}\n…[truncated {dropped} chars]")
}
