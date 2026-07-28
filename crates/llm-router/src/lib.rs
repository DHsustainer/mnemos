//! LLM Router — multi-provider abstraction for chat / tool-use.
//!
//! Providers: Anthropic, OpenAI, Google Gemini, Ollama, OpenAI-compatible, y **local**
//! (un motor de inferencia en la propia máquina, sin red ni clave — ver
//! [`providers::local`] y [`local_engine`]).
//! Routing is config-driven (default + fallback + alias resolution).

pub mod config;
pub mod error;
pub mod local_engine;
pub mod message;
pub mod provider;
pub mod providers;
pub mod router;

pub use config::{ProviderConfig, RouterConfig};
pub use error::{Error, Result};
pub use local_engine::{EngineOrigin, LocalEngine, LocalEngineConfig};
pub use message::{
    ChatRequest, ChatResponse, ContentBlock, Message, Role, Tool, ToolCall, ToolChoice,
};
pub use provider::{ChatStream, LlmProvider, StreamEvent};
pub use providers::local::LocalProvider;
pub use router::Router;
