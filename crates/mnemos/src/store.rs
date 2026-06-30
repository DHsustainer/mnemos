//! Top-level Mnemos facade — opens SQLite (+ a brute-force vector store) and exposes the
//! three layers.

use crate::cold::ColdStore;
use crate::config::MnemosConfig;
use crate::embeddings::Embedder;
use crate::error::Result;
use crate::hot::HotStore;
use crate::sessions::SessionStore;
use crate::types::{CoreMemory, Fact};
use crate::vec::{SearchHit, VecStore};
use crate::warm::WarmStore;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;
use std::sync::Arc;

const MIGRATION_SQL: &str = include_str!("../migrations/001_initial.sql");
const FACTS_COLLECTION: &str = "facts";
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
    vectors: VecStore,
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

        // Brute-force vector store sharing the same SQLite pool. Always available;
        // semantic search activates whenever an embedder is configured.
        let vectors = VecStore::open(pool.clone(), config.embedding_dim).await?;

        Ok(Self {
            config,
            pool,
            hot,
            warm,
            cold,
            sessions,
            embedder,
            vectors,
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
    pub fn vectors(&self) -> &VecStore {
        &self.vectors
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

    async fn maybe_embed_fact(&self, f: &Fact) {
        let Some(embedder) = self.embedder.as_ref() else {
            return;
        };
        let text = format!("{} {} {}", f.subject, f.predicate, f.object);
        match embedder.embed(&text).await {
            Ok(v) => {
                let payload = serde_json::json!({
                    "subject": f.subject,
                    "predicate": f.predicate,
                    "object": f.object,
                    "confidence": f.confidence,
                });
                if let Err(e) = self
                    .vectors
                    .upsert(
                        FACTS_COLLECTION,
                        &embedder.model_id(),
                        vec![(f.id.clone(), text, Some(payload.to_string()), v)],
                    )
                    .await
                {
                    tracing::warn!("vector upsert fact failed: {e}");
                }
            }
            Err(e) => tracing::warn!("embedding fact failed: {e}"),
        }
    }

    async fn maybe_embed_core(&self, c: &CoreMemory) {
        let Some(embedder) = self.embedder.as_ref() else {
            return;
        };
        let text = format!("[{}] {}", c.category, c.content);
        match embedder.embed(&text).await {
            Ok(v) => {
                let payload = serde_json::json!({
                    "category": c.category,
                    "importance": c.importance,
                });
                if let Err(e) = self
                    .vectors
                    .upsert(
                        CORE_COLLECTION,
                        &embedder.model_id(),
                        vec![(c.id.clone(), text, Some(payload.to_string()), v)],
                    )
                    .await
                {
                    tracing::warn!("vector upsert core failed: {e}");
                }
            }
            Err(e) => tracing::warn!("embedding core failed: {e}"),
        }
    }

    /// Semantic search over Warm facts, ranked by cosine similarity.
    /// Empty when no embedder is configured (caller falls back to keyword search).
    pub async fn semantic_search_facts(&self, query: &str, k: usize) -> Result<Vec<SemHit>> {
        self.semantic_search(FACTS_COLLECTION, query, k).await
    }

    pub async fn semantic_search_core(&self, query: &str, k: usize) -> Result<Vec<SemHit>> {
        self.semantic_search(CORE_COLLECTION, query, k).await
    }

    async fn semantic_search(&self, collection: &str, query: &str, k: usize) -> Result<Vec<SemHit>> {
        let Some(embedder) = self.embedder.as_ref() else {
            return Ok(Vec::new());
        };
        let v = embedder.embed(query).await?;
        let hits: Vec<SearchHit> = self.vectors.search(collection, &embedder.model_id(), v, k).await?;
        Ok(hits
            .into_iter()
            .map(|h| SemHit {
                id: h.id,
                text: h.text,
                payload: h.payload,
                score: h.score,
            })
            .collect())
    }

    pub fn semantic_search_available(&self) -> bool {
        self.embedder.is_some()
    }

    /// Búsqueda híbrida sobre Warm facts: fusiona ranking semántico (coseno) + keyword (FTS)
    /// con Reciprocal Rank Fusion. Si no hay embedder, equivale a keyword-solo.
    pub async fn hybrid_search_facts(&self, query: &str, k: usize) -> Result<Vec<SemHit>> {
        let pool = (k * 4).max(20);
        let semantic = self.semantic_search_facts(query, pool).await?;
        let keyword = self.warm.search(&keywords(query), pool as i64).await?;
        let kw_hits: Vec<(String, String)> = keyword
            .into_iter()
            .map(|f| (f.id, format!("{} {} {}", f.subject, f.predicate, f.object)))
            .collect();
        Ok(rrf_fuse(semantic, kw_hits, k))
    }

    /// Búsqueda híbrida sobre Cold core memories (semántica + keyword vía RRF).
    pub async fn hybrid_search_core(&self, query: &str, k: usize) -> Result<Vec<SemHit>> {
        let pool = (k * 4).max(20);
        let semantic = self.semantic_search_core(query, pool).await?;
        let keyword = self.cold.search_core(&keywords(query), pool as i64).await?;
        let kw_hits: Vec<(String, String)> = keyword
            .into_iter()
            .map(|c| (c.id, format!("[{}] {}", c.category, c.content)))
            .collect();
        Ok(rrf_fuse(semantic, kw_hits, k))
    }
}

/// Tokenización mínima para keyword search (sin dependencias externas): minúsculas,
/// palabras de >2 chars. El motor no depende de `agent-core`.
fn keywords(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(|w| w.to_lowercase())
        .collect()
}

/// Reciprocal Rank Fusion: combina la lista semántica (ya rankeada por coseno) y la lista
/// keyword (ya rankeada por FTS) sumando 1/(K + rank) por aparición. K=60 (valor estándar).
/// El `score` resultante es el RRF, no el coseno.
fn rrf_fuse(semantic: Vec<SemHit>, keyword: Vec<(String, String)>, k: usize) -> Vec<SemHit> {
    use std::collections::HashMap;
    const RRF_K: f32 = 60.0;
    let mut acc: HashMap<String, (f32, String, Option<String>)> = HashMap::new();
    for (rank, h) in semantic.into_iter().enumerate() {
        let e = acc.entry(h.id).or_insert((0.0, h.text, h.payload));
        e.0 += 1.0 / (RRF_K + rank as f32 + 1.0);
    }
    for (rank, (id, text)) in keyword.into_iter().enumerate() {
        let e = acc.entry(id).or_insert((0.0, text, None));
        e.0 += 1.0 / (RRF_K + rank as f32 + 1.0);
    }
    let mut out: Vec<SemHit> = acc
        .into_iter()
        .map(|(id, (score, text, payload))| SemHit { id, text, payload, score })
        .collect();
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(k);
    out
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
