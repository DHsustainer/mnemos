//! MCP (Model Context Protocol) client.
//!
//! Supports three transports:
//!   - Stdio: spawn an external process
//!   - HTTP: plain JSON-RPC POST
//!   - SSE: POST + server-pushed event stream
//!
//! Aggregates multiple servers behind an `McpManager` that exposes their
//! tools, resources and prompts under the unified key `server::tool`.

pub mod client;
pub mod error;
pub mod manager;
pub mod protocol;
pub mod transport;

pub use client::McpClient;
pub use error::{Error, Result};
pub use manager::{McpManager, McpServerConfig, TransportTag};
pub use protocol::{
    GetPromptResult, Prompt, PromptArgument, PromptContent, PromptMessage, ReadResourceResult,
    Resource, ResourceContents, Tool, ToolCallResult, ToolContent,
};
pub use transport::{HttpTransport, SseTransport, StdioTransport, Transport};
