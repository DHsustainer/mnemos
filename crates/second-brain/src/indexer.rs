use crate::error::Result;
use mnemos::{Fact, Mnemos};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexerConfig {
    pub roots: Vec<PathBuf>,
    pub allowed_extensions: Vec<String>,
    pub max_file_bytes: u64,
    pub max_content_chars: usize,
}

impl Default for IndexerConfig {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            allowed_extensions: vec![
                "md".into(),
                "txt".into(),
                "org".into(),
                "rst".into(),
                "py".into(),
                "rs".into(),
                "ts".into(),
                "tsx".into(),
                "js".into(),
                "go".into(),
            ],
            max_file_bytes: 2 * 1024 * 1024,
            max_content_chars: 32_000,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IndexerEvent {
    Added(PathBuf),
    Updated(PathBuf),
    Removed(PathBuf),
}

pub struct Indexer {
    config: IndexerConfig,
    store: Mnemos,
    hashes: Arc<RwLock<HashMap<PathBuf, String>>>,
}

impl Indexer {
    pub fn new(config: IndexerConfig, store: Mnemos) -> Self {
        Self {
            config,
            store,
            hashes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn allows(&self, p: &Path) -> bool {
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| self.config.allowed_extensions.iter().any(|a| a == e))
            .unwrap_or(false)
    }

    pub async fn initial_scan(&self) -> Result<usize> {
        let mut count = 0;
        for root in &self.config.roots {
            if !root.exists() {
                continue;
            }
            for entry in WalkDir::new(root).follow_links(false).into_iter().flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                if !self.allows(entry.path()) {
                    continue;
                }
                if let Ok(m) = entry.metadata() {
                    if m.len() > self.config.max_file_bytes {
                        continue;
                    }
                }
                if self.index_file(entry.path()).await? {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    pub async fn index_file(&self, path: &Path) -> Result<bool> {
        let bytes = tokio::fs::read(path).await?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let hash = format!("{:x}", hasher.finalize());
        {
            let map = self.hashes.read().await;
            if map.get(path).map(|h| h == &hash).unwrap_or(false) {
                return Ok(false);
            }
        }
        let content = String::from_utf8_lossy(&bytes);
        let truncated = if content.chars().count() > self.config.max_content_chars {
            content
                .chars()
                .take(self.config.max_content_chars)
                .collect()
        } else {
            content.to_string()
        };
        let subject = format!("file://{}", path.display());
        let mut fact = Fact::new(subject, "content", truncated);
        fact.confidence = 1.0;
        self.store.upsert_fact(fact).await?;
        self.hashes.write().await.insert(path.to_path_buf(), hash);
        Ok(true)
    }

    pub async fn remove_file(&self, path: &Path) -> Result<()> {
        self.hashes.write().await.remove(path);
        // (we keep the Warm fact as a tombstone — could be deleted via SQL too)
        Ok(())
    }
}
