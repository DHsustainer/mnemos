//! Top-level Mnemos facade — opens SQLite + LanceDB and exposes the three layers.

use crate::cold::ColdStore;
use crate::config::MnemosConfig;
use crate::embeddings::Embedder;
use crate::error::Result;
use crate::hot::HotStore;
#[cfg(feature = "lance")]
use crate::lance::{LanceStore, SearchHit};
use crate::sessions::SessionStore;
use crate::types::{CoreMemory, Fact};
use crate::warm::WarmStore;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;
use std::sync::Arc;

const MIGRATION_SQL: &str = include_str!("../migrations/001_initial.sql");
#[cfg(feature = "lance")]
const FACTS_COLLECTION: &str = "facts";
#[cfg(feature = "lance")]
const CORE_COLLECTION: &str = "core";

#[derive(Clone)]
pub struct Mnemos {
    config: MnemosConfig,
    pool: SqlitePool,
    hot: HotStore,
    warm: WarmStore,
    cold: ColdStore,
    sessions: SessionStore,
    embedder: Option<Arc<dyn Embedder>>,
    #[cfg(feature = "lance")]
    lance: Option<LanceStore>,
}

impl Mnemos {
    pub async fn open(config: MnemosConfig) -> Result<Self> {
        Self::open_with_embedder(config, None).await
    }

    pub async fn open_with_embedder(
        config: MnemosConfig,
        embedder: Option<Arc<dyn Embedder>>,
    ) -> Result<Self> {
        tokio::fs::create_dir_all(&config.data_dir).await?;
        let sqlite_url = format!("sqlite://{}?mode=rwc", config.sqlite_path().to_string_lossy());
        let opts = SqliteConnectOptions::from_str(&sqlite_url)?
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;

        // The migration SQL bundles multiple CREATE TABLE IF NOT EXISTS statements,
        // so it is safe to re-run on every boot.
        sqlx::raw_sql(MIGRATION_SQL).execute(&pool).await?;

        let hot = HotStore::new(pool.clone(), config.hot_ttl_days);
        let warm = WarmStore::new(pool.clone());
        let cold = ColdStore::new(pool.clone());
        let sessions = SessionStore::new(pool.clone());

        #[cfg(feature = "lance")]
        let lance = match LanceStore::open(&config.lance_path(), config.embedding_dim).await {
            Ok(l) => Some(l),
            Err(e) => {
                tracing::warn!("lance unavailable, semantic search disabled: {}", e);
                None
            }
        };

        Ok(Self {
            config,
            pool,
            hot,
            warm,
            cold,
            sessions,
            embedder,
            #[cfg(feature = "lance")]
            lance,
        })
    }

    pub fn embedder(&self) -> Option<&Arc<dyn Embedder>> {
        self.embedder.as_ref()
    }

    pub fn config(&self) -> &MnemosConfig {
        &self.config
    }
    pub fn hot(&self) -> &HotStore {
        &self.hot
    }
    pub fn warm(&self) -> &WarmStore {
        &self.warm
    }
    pub fn cold(&self) -> &ColdStore {
        &self.cold
    }
    pub fn sessions(&self) -> &SessionStore {
        &self.sessions
    }
    #[cfg(feature = "lance")]
    pub fn lance(&self) -> Option<&LanceStore> {
        self.lance.as_ref()
    }
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Vacuum + checkpoint — safe on-demand maintenance.
    pub async fn vacuum(&self) -> Result<()> {
        sqlx::query("VACUUM").execute(&self.pool).await?;
        Ok(())
    }

    /// Upsert a Fact in Warm + (if embedder + lance available) write an embedding
    /// to the `facts` collection.
    pub async fn upsert_fact(&self, f: Fact) -> Result<Fact> {
        let stored = self.warm.upsert(f).await?;
        self.maybe_embed_fact(&stored).await;
        Ok(stored)
    }

    /// Add a Cold core memory + embedding (if available).
    pub async fn put_core(&self, category: &str, content: &str, importance: f32) -> Result<CoreMemory> {
        let stored = self.cold.put_core(category, content, importance).await?;
        self.maybe_embed_core(&stored).await;
        Ok(stored)
    }

    async fn maybe_embed_fact(&self, _f: &Fact) {
        #[cfg(feature = "lance")]
        {
            if let (Some(embedder), Some(lance)) = (self.embedder.as_ref(), self.lance.as_ref()) {
                let text = format!("{} {} {}", _f.subject, _f.predicate, _f.object);
                match embedder.embed(&text).await {
                    Ok(v) => {
                        let payload = serde_json::json!({
                            "subject": _f.subject,
                            "predicate": _f.predicate,
                            "object": _f.object,
                            "confidence": _f.confidence,
                        });
                        if let Err(e) = lance
                            .upsert(
                                FACTS_COLLECTION,
                                vec![(_f.id.clone(), text, Some(payload.to_string()), v)],
                            )
                            .await
                        {
                            tracing::warn!("lance upsert fact failed: {e}");
                        }
                    }
                    Err(e) => tracing::warn!("embedding fact failed: {e}"),
                }
            }
        }
    }

    async fn maybe_embed_core(&self, _c: &CoreMemory) {
        #[cfg(feature = "lance")]
        {
            if let (Some(embedder), Some(lance)) = (self.embedder.as_ref(), self.lance.as_ref()) {
                let text = format!("[{}] {}", _c.category, _c.content);
                match embedder.embed(&text).await {
                    Ok(v) => {
                        let payload = serde_json::json!({
                            "category": _c.category,
                            "importance": _c.importance,
                        });
                        if let Err(e) = lance
                            .upsert(
                                CORE_COLLECTION,
                                vec![(_c.id.clone(), text, Some(payload.to_string()), v)],
                            )
                            .await
                        {
                            tracing::warn!("lance upsert core failed: {e}");
                        }
                    }
                    Err(e) => tracing::warn!("embedding core failed: {e}"),
                }
            }
        }
    }

    /// Semantic search over Warm facts. Returns ids+texts ranked by vector
    /// distance. Empty when no embedder / no lance / feature off.
    pub async fn semantic_search_facts(&self, _query: &str, _k: usize) -> Result<Vec<SemHit>> {
        #[cfg(feature = "lance")]
        {
            if let (Some(embedder), Some(lance)) = (self.embedder.as_ref(), self.lance.as_ref()) {
                let v = embedder.embed(_query).await?;
                let hits: Vec<SearchHit> = lance.search(FACTS_COLLECTION, v, _k).await?;
                return Ok(hits
                    .into_iter()
                    .map(|h| SemHit {
                        id: h.id,
                        text: h.text,
                        payload: h.payload,
                        score: h.score,
                    })
                    .collect());
            }
        }
        Ok(Vec::new())
    }

    pub async fn semantic_search_core(&self, _query: &str, _k: usize) -> Result<Vec<SemHit>> {
        #[cfg(feature = "lance")]
        {
            if let (Some(embedder), Some(lance)) = (self.embedder.as_ref(), self.lance.as_ref()) {
                let v = embedder.embed(_query).await?;
                let hits: Vec<SearchHit> = lance.search(CORE_COLLECTION, v, _k).await?;
                return Ok(hits
                    .into_iter()
                    .map(|h| SemHit {
                        id: h.id,
                        text: h.text,
                        payload: h.payload,
                        score: h.score,
                    })
                    .collect());
            }
        }
        Ok(Vec::new())
    }

    pub fn semantic_search_available(&self) -> bool {
        #[cfg(feature = "lance")]
        {
            return self.embedder.is_some() && self.lance.is_some();
        }
        #[allow(unreachable_code)]
        false
    }
}

/// Lightweight projection of a vector-search hit. Always available so callers
/// can compile without the `lance` feature.
#[derive(Debug, Clone)]
pub struct SemHit {
    pub id: String,
    pub text: String,
    pub payload: Option<String>,
    pub score: f32,
}
