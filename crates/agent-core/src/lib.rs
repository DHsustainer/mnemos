//! Agent core — orchestrates memory, LLM, MCP tools, and skills.
//!
//! Loop:
//!   1. Load session context: recent Hot episodes + relevant Warm facts + Cold identity
//!   2. Build system prompt with identity + active skills
//!   3. Send chat request to LLM (with available MCP tools)
//!   4. If response has tool_use blocks → invoke them via mcp-client, append results, loop
//!   5. Persist user input + final assistant response to Hot
//!   6. Async: trigger consolidator periodically

pub mod agent;
pub mod context;
pub mod error;
pub mod synthesizer;
pub mod tooling;

pub use agent::{
    Agent, AgentConfig, AgentStreamEvent, AgentTurn, AllowAllPolicy, AllowListPolicy, ToolDecision,
    ToolInvocation, ToolPolicy,
};
pub use context::extract_keywords;
pub use error::{Error, Result};
pub use synthesizer::{LlmSynthesizer, DEFAULT_CHUNK_CHARS};
