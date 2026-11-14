//! mnemos-core — top-level facade. Loads config, opens Mnemos, builds the
//! LLM router, spawns configured MCP servers, wires Agent + second-brain.

pub mod app;
pub mod background;
pub mod config;
pub mod error;
pub mod exam;
pub mod health;
pub mod http_server;
pub mod mcp_clients;
pub mod mcp_server;
pub mod power;
pub mod spool;
pub mod sync;
pub mod webhook;

pub use app::{build_embedder, build_embedder_local, App};
pub use background::{run_once as consolidate_once, SynthesizerKind};
pub use config::AppConfig;
pub use error::{Error, Result};
pub use health::{Degradation, Severity};
