//! LLM Router — multi-provider abstraction for chat / tool-use.
//!
//! Providers: Anthropic, OpenAI, Google Gemini, Ollama, OpenAI-compatible.
//! Routing is config-driven (default + fallback + alias resolution).

pub mod config;
pub mod error;
pub mod message;
pub mod provider;
pub mod providers;
pub mod router;

pub use config::{ProviderConfig, RouterConfig};
pub use error::{Error, Result};
pub use message::{
    ChatRequest, ChatResponse, ContentBlock, Message, Role, Tool, ToolCall, ToolChoice,
};
pub use provider::{ChatStream, LlmProvider, StreamEvent};
pub use router::Router;
