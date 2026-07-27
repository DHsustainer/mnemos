//! Mnemos — 3-layer persistent memory engine.
//!
//! - Hot:  short-lived conversation episodes (SQLite, TTL 7 days)
//! - Warm: consolidated semantic facts (SQLite + brute-force vector search)
//! - Cold: identity, profile, core memories (SQLite + brute-force vector search)
//!
//! Plus session bookkeeping and per-session skill activation.

pub mod brain;
pub mod cipher;
pub mod cold;
pub mod config;
pub mod consolidator;
pub mod embed_ipc;
pub mod embeddings;
pub mod error;
pub mod hot;
pub mod sessions;
pub mod store;
pub mod types;
pub mod warm;

#[cfg(feature = "lance")]
pub mod lance;
pub mod vec;

pub use brain::{BrainStore, Edge, GraphResult, Note, Task};
pub use cipher::Cipher;
pub use config::MnemosConfig;
pub use embeddings::{Embedder, HashEmbedder};
pub use error::{Error, Result};
pub use sessions::SessionStore;
pub use store::{ImportReport, Mnemos, MnemosExport, MnemosStats, ReindexReport, SemHit};
pub use types::{CoreMemory, Episode, Fact, Identity, Role, Session, SkillActivation, UserProfile};
pub use warm::DecayReport;
