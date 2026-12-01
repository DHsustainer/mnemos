//! Mnemos — 3-layer persistent memory engine.
//!
//! - Hot:  short-lived conversation episodes (SQLite, TTL 7 days)
//! - Warm: consolidated semantic facts (SQLite + brute-force vector search)
//! - Cold: identity, profile, core memories (SQLite + brute-force vector search)
//!
//! Plus session bookkeeping and per-session skill activation.

pub mod backup;
pub mod brain;
pub mod chunks;
pub mod cipher;
pub mod claude_memory;
pub mod cold;
pub mod config;
pub mod consolidator;
pub mod embed_ipc;
pub mod embeddings;
pub mod error;
pub mod fsperm;
pub mod graph;
pub mod hot;
pub mod keyguard;
pub mod keystore;
pub mod recall;
pub mod redact;
#[cfg(feature = "fastembed")]
pub mod rerank;
pub mod sessions;
pub mod store;
pub mod tier;
pub mod tombstone;
pub mod types;
#[cfg(feature = "fastembed")]
pub mod unigram;
pub mod user_model;
pub mod validity;
pub mod warm;

pub mod vec;

pub use brain::{BrainStore, Edge, GraphResult, Note, Task};
pub use cipher::Cipher;
pub use config::MnemosConfig;
pub use embeddings::{Embedder, HashEmbedder};
pub use error::{Error, Result};
pub use recall::{Recall, RecallOptions, RecallStats};
pub use sessions::SessionStore;
pub use store::{
    CleanAction, CleanOutcome, ImportReport, Mnemos, MnemosExport, MnemosStats, RedactReport,
    ReindexReport, SemHit, CORE_COLLECTION, FACTS_COLLECTION, SCHEMA_VERSION,
};
pub use tier::{Heat, HeatDecayReport, HeatStore};
pub use tombstone::Tombstone;
pub use types::{CoreMemory, Episode, Fact, Identity, Role, Session, SkillActivation, UserProfile};
pub use warm::DecayReport;
