//! Second brain — watches configured folders, indexes their contents into
//! Mnemos as facts (or into LanceDB for semantic search when enabled).
//!
//! Strategy:
//!   1. Initial scan: walk allowed extensions (.md, .txt, .org, .pdf, .py, ...).
//!   2. Watch for changes (create/modify/delete) via notify.
//!   3. For each file: compute content hash, skip if unchanged; otherwise upsert
//!      a fact ("file://<path>" → "content" → <truncated body>) and emit a
//!      change event for downstream subscribers (embedder, RAG, etc.).

pub mod error;
pub mod indexer;
pub mod watcher;

pub use error::{Error, Result};
pub use indexer::{Indexer, IndexerConfig, IndexerEvent};
pub use watcher::{dirs_to_watch, watch};
