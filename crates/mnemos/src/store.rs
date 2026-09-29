//! Top-level Mnemos facade — opens SQLite (+ a brute-force vector store) and exposes the
//! three layers.

use crate::brain::BrainStore;
use crate::cipher::Cipher;
use crate::cold::ColdStore;
use crate::config::MnemosConfig;
use crate::embeddings::Embedder;
use crate::error::Result;
use crate::hot::HotStore;
use crate::recall::{Recall, RecallOptions};
use crate::sessions::SessionStore;
use crate::tier::HeatStore;
use crate::types::{CoreMemory, Fact};
use crate::user_model::UserModelStore;
use crate::vec::{SearchHit, VecStore};
use crate::warm::WarmStore;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;
use std::sync::Arc;

const MIGRATION_SQL: &str = include_str!("../migrations/001_initial.sql");
const MIGRATION_SQL_2: &str = include_str!("../migrations/002_brain.sql");
// Migration 3 logic is applied in Rust (apply_provenance_migration) rather than
// raw SQL, so the file is kept only as documentation of the intended schema changes.
#[allow(dead_code)]
const MIGRATION_SQL_3: &str = include_str!("../migrations/003_provenance.sql");
const MIGRATION_SQL_4: &str = include_str!("../migrations/004_heat.sql");
const MIGRATION_SQL_5: &str = include_str!("../migrations/005_keyguard.sql");
const MIGRATION_SQL_6: &str = include_str!("../migrations/006_tombstones.sql");
// Migration 7 adds a column, so the ALTER lives in Rust (apply_distillation_migration);
// the file only carries the index.
const MIGRATION_SQL_7: &str = include_str!("../migrations/007_consolidation_attempts.sql");
const MIGRATION_SQL_8: &str = include_str!("../migrations/008_user_model.sql");

/// Nombre de la colección de vectores (y de calor) de los Warm facts.
pub const FACTS_COLLECTION: &str = "facts";
/// Nombre de la colección de vectores (y de calor) de las Cold core memories.
pub const CORE_COLLECTION: &str = "core";

/// Add the distillation-bookkeeping column to `episodes` if absent.
///
/// Separate from the index in `007_consolidation_attempts.sql` because
/// `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` needs SQLite 3.37+, and the index must
/// not be created before the column it references exists.
async fn apply_distillation_migration(pool: &SqlitePool) -> Result<()> {
    let cols = existing_columns(pool, "episodes").await?;
    if !cols.contains("consolidation_attempts") {
        sqlx::query(
            "ALTER TABLE episodes ADD COLUMN consolidation_attempts INTEGER NOT NULL DEFAULT 0",
        )
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Add provenance columns if absent, dedup existing rows, then create UNIQUE indexes.
/// Compatible with any SQLite version (no IF NOT EXISTS on ALTER TABLE).
async fn apply_provenance_migration(pool: &SqlitePool) -> Result<()> {
    // Read existing columns for each table.
    let facts_cols = existing_columns(pool, "facts").await?;
    let core_cols = existing_columns(pool, "core_memories").await?;

    // ── facts: add missing provenance columns ────────────────────────────────
    if !facts_cols.contains("source_session") {
        sqlx::query("ALTER TABLE facts ADD COLUMN source_session TEXT")
            .execute(pool)
            .await?;
    }
    if !facts_cols.contains("source_agent") {
        sqlx::query("ALTER TABLE facts ADD COLUMN source_agent TEXT NOT NULL DEFAULT 'unknown'")
            .execute(pool)
            .await?;
    }
    if !facts_cols.contains("trust_level") {
        sqlx::query("ALTER TABLE facts ADD COLUMN trust_level REAL NOT NULL DEFAULT 1.0")
            .execute(pool)
            .await?;
    }

    // ── core_memories: add missing provenance + hash columns ─────────────────
    if !core_cols.contains("source_session") {
        sqlx::query("ALTER TABLE core_memories ADD COLUMN source_session TEXT")
            .execute(pool)
            .await?;
    }
    if !core_cols.contains("source_agent") {
        sqlx::query(
            "ALTER TABLE core_memories ADD COLUMN source_agent TEXT NOT NULL DEFAULT 'unknown'",
        )
        .execute(pool)
        .await?;
    }
    if !core_cols.contains("trust_level") {
        sqlx::query("ALTER TABLE core_memories ADD COLUMN trust_level REAL NOT NULL DEFAULT 1.0")
            .execute(pool)
            .await?;
    }
    if !core_cols.contains("content_hash") {
        sqlx::query("ALTER TABLE core_memories ADD COLUMN content_hash TEXT")
            .execute(pool)
            .await?;
    }

    // ── facts: add needs_review column ───────────────────────────────────────
    if !facts_cols.contains("needs_review") {
        sqlx::query("ALTER TABLE facts ADD COLUMN needs_review INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await?;
    }

    // ── dedup facts before creating UNIQUE(subject, predicate) ───────────────
    // Keep the most recently updated row per (subject, predicate); delete the rest.
    sqlx::query(
        "DELETE FROM facts WHERE rowid NOT IN (
             SELECT MAX(rowid) FROM facts GROUP BY subject, predicate
         )",
    )
    .execute(pool)
    .await?;

    // ── create UNIQUE indexes (idempotent via IF NOT EXISTS) ─────────────────
    // Execute each statement individually: raw_sql with multiple statements can be
    // unreliable under concurrent test execution with the sqlx SQLite driver.
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_facts_subj_pred ON facts(subject, predicate)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_core_content_hash \
         ON core_memories(content_hash) WHERE content_hash IS NOT NULL",
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn existing_columns(
    pool: &SqlitePool,
    table: &str,
) -> Result<std::collections::HashSet<String>> {
    #[derive(sqlx::FromRow)]
    struct ColInfo {
        name: String,
    }
    let rows = sqlx::query_as::<_, ColInfo>(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|r| r.name).collect())
}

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
    brain: BrainStore,
    heat: HeatStore,
    user_model: UserModelStore,
    cipher: Option<Cipher>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MnemosStats {
    pub facts: i64,
    pub core_memories: i64,
    pub episodes: i64,
    pub brain_notes: i64,
    pub vector_items: i64,
}

/// Resultado de [`Mnemos::redact_stored`].
#[derive(Debug, Default, Clone, Serialize)]
pub struct RedactReport {
    /// Filas con algún secreto, por `tabla.columna`.
    pub by_table: Vec<(String, usize)>,
    pub total: usize,
    /// `false` = recuento en seco; no se escribió nada.
    pub applied: bool,
}

/// Result of a `Mnemos::reindex()` call.
#[derive(Debug, Default, Clone, Serialize)]
pub struct ReindexReport {
    /// Embedder model used for this reindex.
    pub model_id: String,
    pub facts_reindexed: usize,
    pub core_reindexed: usize,
    pub errors: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MnemosExport {
    pub version: u32,
    /// Borrados. `default` a propósito: los exports escritos antes de que esto existiera
    /// —los que ya viven en cualquier repo de sync— se siguen leyendo sin tocarlos.
    #[serde(default)]
    pub tombstones: Vec<crate::tombstone::Tombstone>,
    pub facts: Vec<Fact>,
    pub core_memories: Vec<CoreMemory>,
    pub notes: Vec<crate::brain::Note>,
    pub edges: Vec<crate::brain::Edge>,
    pub tasks: Vec<crate::brain::Task>,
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
        let sqlite_url = format!(
            "sqlite://{}?mode=rwc",
            config.sqlite_path().to_string_lossy()
        );
        // WAL permite un escritor a la vez (los lectores nunca se bloquean con él). Sin
        // `busy_timeout` explícito, un segundo escritor que llega mientras el primero
        // tiene el lock falla al instante con "database is locked" en vez de esperar; con
        // él, sqlite reintenta durante esta ventana antes de rendirse. sqlx ya trae 5s por
        // defecto — se deja explícito (y un poco más largo) porque la app de escritorio
        // puede tener el consolidador de fondo, un `reindex`/`decay` manual y la GUI
        // escribiendo a la vez sobre el mismo fichero, y ese es justo el escenario que
        // depende de este valor (ver `tests/concurrency.rs`).
        let opts = SqliteConnectOptions::from_str(&sqlite_url)?
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .busy_timeout(std::time::Duration::from_secs(10))
            // Lo que se borra o se reescribe se sobrescribe con ceros. Sin esto, SQLite
            // deja los bytes antiguos en páginas libres y en los huecos de las páginas
            // vivas: `mnemos redact` y `forget` cambiaban la fila, pero la contraseña
            // seguía legible en el fichero (y en cada backup que se copiara de él).
            .pragma("secure_delete", "ON");
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;

        // Migrations 1+2: CREATE TABLE IF NOT EXISTS — idempotent.
        sqlx::raw_sql(MIGRATION_SQL).execute(&pool).await?;
        sqlx::raw_sql(MIGRATION_SQL_2).execute(&pool).await?;
        // Migration 3: column additions + unique indexes (handled idempotently in Rust).
        apply_provenance_migration(&pool).await?;
        // Migration 4: per-memory usage heat (CREATE TABLE IF NOT EXISTS — idempotent).
        sqlx::raw_sql(MIGRATION_SQL_4).execute(&pool).await?;
        // Migration 5: key-check sentinel.
        sqlx::raw_sql(MIGRATION_SQL_5).execute(&pool).await?;
        // Migration 6: tombstones (deletions that survive a sync).
        sqlx::raw_sql(MIGRATION_SQL_6).execute(&pool).await?;
        // Migration 7: distillation bookkeeping — column in Rust, then its index.
        apply_distillation_migration(&pool).await?;
        sqlx::raw_sql(MIGRATION_SQL_7).execute(&pool).await?;
        // Migración 8: el modelo de usuario. Crea las tablas vacías y con el aprendizaje
        // apagado, así que abrir una base existente con esta versión no aprende nada de
        // nadie: hay que pedirlo.
        sqlx::raw_sql(MIGRATION_SQL_8).execute(&pool).await?;

        // Build cipher: MNEMOS_KEY env var takes precedence over config field.
        //
        // Una cadena vacía no es una clave: es la ausencia de una. `MNEMOS_KEY=` en un
        // perfil de shell o en una unit de systemd —o un `encryption_key: ""` que quedó
        // en el config— hacía que Mnemos ni siquiera arrancara, con un
        // "encryption key must be 64 hex chars, got 0" que no dice de dónde sale el 0.
        // Vacío se trata como no puesto, y si el env está vacío manda el config.
        let from_env = std::env::var("MNEMOS_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let cipher_key = from_env
            .or_else(|| config.encryption_key.clone())
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let cipher = cipher_key.map(|k| Cipher::from_hex(&k)).transpose()?;

        // La clave se verifica aquí: después de migrar (el centinela necesita su tabla) y
        // antes de construir ninguna capa, para que un error salga sin haber escrito una
        // sola fila de contenido.
        crate::keyguard::verify(&pool, cipher.as_ref()).await?;

        if cipher.is_some() {
            tracing::info!("mnemos: field encryption enabled (XChaCha20-Poly1305)");
        }

        let hot = HotStore::new(pool.clone(), config.hot_ttl_days, cipher.clone());
        let warm = WarmStore::new(pool.clone(), cipher.clone());
        let cold = ColdStore::new(pool.clone(), cipher.clone());
        let sessions = SessionStore::new(pool.clone());
        let brain = BrainStore::new(pool.clone(), cipher.clone());
        let user_model = UserModelStore::new(pool.clone(), cipher.clone());
        let heat = HeatStore::new(pool.clone());

        // Brute-force vector store sharing the same SQLite pool. Always available;
        // semantic search activates whenever an embedder is configured.
        let vectors = VecStore::open(pool.clone(), config.embedding_dim).await?;

        // Vectores cuyo fact o core ya no existe. Los dejaba un bug de `WarmStore::upsert`
        // (devolvía un id nuevo en cada conflicto) y los deja cualquier borrado que no pase
        // por `forget_*`. Nadie los encuentra por id, pero cada búsqueda los puntúa.
        for (collection, table) in [
            (FACTS_COLLECTION, "facts"),
            (CORE_COLLECTION, "core_memories"),
        ] {
            match vectors.prune_orphans(collection, table).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(collection, borrados = n, "vec_items: vectores huérfanos"),
                Err(e) => {
                    tracing::warn!("vec_items: no se pudieron podar huérfanos de {collection}: {e}")
                }
            }
        }

        Ok(Self {
            config,
            pool,
            hot,
            warm,
            cold,
            sessions,
            embedder,
            vectors,
            brain,
            user_model,
            heat,
            cipher,
        })
    }

    /// Returns true if field encryption is active.
    pub fn is_encrypted(&self) -> bool {
        self.cipher.is_some()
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
    pub fn brain(&self) -> &BrainStore {
        &self.brain
    }
    /// Calor de uso por memoria (LFRU). Ver `crate::tier`.
    /// El modelo de usuario. Se expone como los demás almacenes, pero **ninguna** ruta de
    /// recuperación lo consulta: los rasgos ordenan lo que se recupera, nunca son ellos lo
    /// recuperado (regla 4). Lo garantiza `user_model_never_leaks_into_recall`.
    pub fn user_model(&self) -> &UserModelStore {
        &self.user_model
    }

    pub fn heat(&self) -> &HeatStore {
        &self.heat
    }

    /// Apply exponential confidence decay to all warm facts using the config thresholds.
    /// Pass `dry_run = true` to preview without writing.
    pub async fn decay_facts(
        &self,
        dry_run: bool,
    ) -> crate::error::Result<crate::warm::DecayReport> {
        self.warm
            .decay_with_review(
                self.config.decay_half_life_days,
                self.config.decay_min_confidence,
                self.config.decay_review_threshold,
                dry_run,
            )
            .await
    }

    /// Mark a fact as reviewed (clears `needs_review` and resets confidence).
    /// Called when the agent confirms the fact is still valid.
    pub async fn confirm_fact(&self, id: &str) -> Result<()> {
        self.warm.confirm_fact(id).await
    }

    /// Mark a fact as rejected (deletes it). Called when the agent says the
    /// fact is no longer true.
    pub async fn reject_fact(&self, id: &str) -> Result<()> {
        self.forget_fact(id).await
    }

    /// Return all facts currently flagged for review.
    pub async fn facts_needing_review(&self) -> Result<Vec<Fact>> {
        self.warm.needing_review().await
    }
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Vacuum + checkpoint — safe on-demand maintenance.
    pub async fn vacuum(&self) -> Result<()> {
        sqlx::query("VACUUM").execute(&self.pool).await?;
        Ok(())
    }

    /// Alias for vacuum — VACUUM the SQLite file and reclaim disk space.
    pub async fn compact(&self) -> Result<()> {
        self.vacuum().await
    }

    /// Upsert a Fact in Warm + (if there is an embedder) write an embedding to
    /// the `facts` collection.
    pub async fn upsert_fact(&self, f: Fact) -> Result<Fact> {
        let stored = self.warm.upsert(f).await?;
        self.maybe_embed_fact(&stored).await;
        Ok(stored)
    }

    /// Si `(subject, predicate)` ya guarda exactamente `object` —tal como quedaría tras
    /// redactarlo— y, con embedder, su vector de este modelo. Sirve para no reescribir ni
    /// re-embeber lo que no ha cambiado: el segundo cerebro solo recordaba los hashes en
    /// RAM, y en cada arranque volvía a embeber todos los ficheros.
    pub async fn fact_is_current(&self, subject: &str, predicate: &str, object: &str) -> bool {
        let subject = crate::redact::redact_owned(subject);
        let Ok(existing) = self.warm.by_subject(&subject).await else {
            return false;
        };
        let Some(f) = existing.into_iter().find(|f| f.predicate == predicate) else {
            return false;
        };
        if f.object != crate::redact::redact_owned(object) {
            return false;
        }
        match self.embedder.as_ref() {
            None => true,
            Some(e) => self
                .vectors
                .exists(FACTS_COLLECTION, &f.id, &e.model_id())
                .await
                .unwrap_or(false),
        }
    }

    /// Add a Cold core memory + embedding (if available).
    pub async fn put_core(
        &self,
        category: &str,
        content: &str,
        importance: f32,
    ) -> Result<CoreMemory> {
        let stored = self.cold.put_core(category, content, importance).await?;
        self.maybe_embed_core(&stored).await;
        Ok(stored)
    }

    pub async fn put_core_with_source(
        &self,
        category: &str,
        content: &str,
        importance: f32,
        session: Option<&str>,
        agent: &str,
        trust: f32,
    ) -> Result<CoreMemory> {
        let stored = self
            .cold
            .put_core_with_source(category, content, importance, session, agent, trust)
            .await?;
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
                    "confidence": f.confidence,
                    "source_agent": f.source_agent,
                    "source_session": f.source_session,
                    "trust_level": f.trust_level,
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
                    "source_agent": c.source_agent,
                    "source_session": c.source_session,
                    "trust_level": c.trust_level,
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

    async fn semantic_search(
        &self,
        collection: &str,
        query: &str,
        k: usize,
    ) -> Result<Vec<SemHit>> {
        let Some(embedder) = self.embedder.as_ref() else {
            return Ok(Vec::new());
        };
        let v = embedder.embed(query).await?;
        let hits: Vec<SearchHit> = self
            .vectors
            .search(collection, &embedder.model_id(), v, k)
            .await?;
        Ok(hits
            .into_iter()
            .map(|h| {
                let prov = h
                    .payload
                    .as_deref()
                    .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok());
                SemHit {
                    id: h.id,
                    text: h.text,
                    payload: h.payload,
                    score: h.score,
                    source_agent: prov
                        .as_ref()
                        .and_then(|v| v.get("source_agent")?.as_str().map(String::from))
                        .unwrap_or_default(),
                    source_session: prov
                        .as_ref()
                        .and_then(|v| v.get("source_session")?.as_str().map(String::from)),
                    trust_level: prov
                        .as_ref()
                        .and_then(|v| v.get("trust_level")?.as_f64().map(|f| f as f32))
                        .unwrap_or(0.0),
                }
            })
            .collect())
    }

    pub fn semantic_search_available(&self) -> bool {
        self.embedder.is_some()
    }

    /// Insert or update a Warm fact by (subject, predicate). If one exists with the same
    /// (subject, predicate), it is overwritten. Returns the stored Fact.
    pub async fn learn_fact(&self, subject: &str, predicate: &str, object: &str) -> Result<Fact> {
        let f = Fact::new(subject, predicate, object);
        self.upsert_fact(f).await
    }

    /// Like `learn_fact` but with explicit provenance tracking.
    pub async fn learn_fact_with_source(
        &self,
        subject: &str,
        predicate: &str,
        object: &str,
        session: &str,
        agent: &str,
        trust: f32,
    ) -> Result<Fact> {
        let f = Fact::new(subject, predicate, object).with_source(session, agent, trust);
        self.upsert_fact(f).await
    }

    /// Delete a Warm fact by id (also removes its embedding vector).
    pub async fn forget_fact(&self, id: &str) -> Result<()> {
        self.warm.delete(id).await?;
        let _ = self.vectors.delete(FACTS_COLLECTION, id).await;
        let _ = self.heat.forget(FACTS_COLLECTION, id).await;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Fact, id).await?;
        Ok(())
    }

    /// Delete a Cold core memory by id (also removes its embedding vector).
    pub async fn forget_core(&self, id: &str) -> Result<()> {
        self.cold.delete_core(id).await?;
        let _ = self.vectors.delete(CORE_COLLECTION, id).await;
        let _ = self.heat.forget(CORE_COLLECTION, id).await;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Core, id).await?;
        Ok(())
    }

    /// Purge expired Hot episodes. Returns the count of removed rows.
    pub async fn prune(&self) -> Result<u64> {
        self.hot.purge_expired().await
    }

    async fn all_facts(&self) -> Result<Vec<Fact>> {
        const PAGE: i64 = 500;
        let mut out = Vec::new();
        loop {
            let page = self.warm.page(PAGE, out.len() as i64).await?;
            let last = (page.len() as i64) < PAGE;
            out.extend(page);
            if last {
                return Ok(out);
            }
        }
    }

    async fn all_cores(&self) -> Result<Vec<CoreMemory>> {
        const PAGE: i64 = 500;
        let mut out = Vec::new();
        loop {
            let page = self
                .cold
                .list_core_page(None, PAGE, out.len() as i64)
                .await?;
            let last = (page.len() as i64) < PAGE;
            out.extend(page);
            if last {
                return Ok(out);
            }
        }
    }

    /// Re-embed all Warm facts and Cold core memories with the current embedder.
    ///
    /// Needed after switching embedder models — old vectors in `vec_items` are keyed by
    /// `(collection, id)` and replaced in place. Without reindexing, semantic search silently
    /// ignores items that were embedded with a different `model_id`.
    ///
    /// Returns `None` immediately when no embedder is configured.
    pub async fn reindex(&self) -> Option<ReindexReport> {
        let embedder = self.embedder.as_ref()?;
        let model = embedder.model_id();
        let mut report = ReindexReport {
            model_id: model.clone(),
            ..Default::default()
        };

        // Re-embed warm facts. Paginado: `warm.all()` corta en 1000 y el resto se quedaba
        // con los vectores del modelo anterior sin que el informe lo dijera.
        let facts = match self.all_facts().await {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("reindex: cannot load facts: {e}");
                return Some(report);
            }
        };
        for fact in &facts {
            let text = format!("{} {} {}", fact.subject, fact.predicate, fact.object);
            let payload = serde_json::json!({
                "subject": fact.subject,
                "predicate": fact.predicate,
                "confidence": fact.confidence,
                "source_agent": fact.source_agent,
                "source_session": fact.source_session,
                "trust_level": fact.trust_level,
            });
            match embedder.embed(&text).await {
                Ok(v) => {
                    if let Err(e) = self
                        .vectors
                        .upsert(
                            FACTS_COLLECTION,
                            &model,
                            vec![(fact.id.clone(), text, Some(payload.to_string()), v)],
                        )
                        .await
                    {
                        tracing::warn!("reindex: vector upsert fact {}: {e}", fact.id);
                        report.errors += 1;
                    } else {
                        report.facts_reindexed += 1;
                    }
                }
                Err(e) => {
                    tracing::warn!("reindex: embed fact {}: {e}", fact.id);
                    report.errors += 1;
                }
            }
        }

        // Re-embed cold core memories
        let cores = match self.all_cores().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("reindex: cannot load core: {e}");
                return Some(report);
            }
        };
        for core in &cores {
            let text = format!("[{}] {}", core.category, core.content);
            let payload = serde_json::json!({
                "category": core.category,
                "importance": core.importance,
                "source_agent": core.source_agent,
                "source_session": core.source_session,
                "trust_level": core.trust_level,
            });
            match embedder.embed(&text).await {
                Ok(v) => {
                    if let Err(e) = self
                        .vectors
                        .upsert(
                            CORE_COLLECTION,
                            &model,
                            vec![(core.id.clone(), text, Some(payload.to_string()), v)],
                        )
                        .await
                    {
                        tracing::warn!("reindex: vector upsert core {}: {e}", core.id);
                        report.errors += 1;
                    } else {
                        report.core_reindexed += 1;
                    }
                }
                Err(e) => {
                    tracing::warn!("reindex: embed core {}: {e}", core.id);
                    report.errors += 1;
                }
            }
        }

        Some(report)
    }

    /// Returns the model_id currently in use by the embedder, if any.
    pub fn embedder_model_id(&self) -> Option<String> {
        self.embedder.as_ref().map(|e| e.model_id())
    }

    /// Returns the set of distinct model_ids stored in vec_items, if any differ from the
    /// current embedder's model_id. Used by `mnemos doctor` to detect stale vectors.
    pub async fn stale_vector_models(&self) -> Result<Vec<String>> {
        let current = match self.embedder_model_id() {
            Some(m) => m,
            None => return Ok(Vec::new()),
        };
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT DISTINCT model_id FROM vec_items WHERE model_id != ?1")
                .bind(&current)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(m,)| m).collect())
    }

    /// Aggregate counts across all layers.
    pub async fn stats(&self) -> Result<MnemosStats> {
        let facts = self.warm.count().await?;
        let core_memories = self.cold.count_core(None).await?;
        let brain_notes = self.brain.count_notes().await?;
        let (episodes,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM episodes")
            .fetch_one(&self.pool)
            .await?;
        let (vector_items,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM vec_items")
            .fetch_one(&self.pool)
            .await?;
        Ok(MnemosStats {
            facts,
            core_memories,
            episodes,
            brain_notes,
            vector_items,
        })
    }

    /// Dump all structured data as a portable JSON snapshot.
    pub async fn export(&self) -> Result<MnemosExport> {
        Ok(MnemosExport {
            // 2: el export lleva lápidas. Un binario viejo ignora el campo y se comporta
            // como siempre; uno nuevo leyendo un export viejo ve la lista vacía.
            version: 2,
            tombstones: crate::tombstone::all(&self.pool).await?,
            facts: self.warm.all().await?,
            core_memories: self.cold.list_core(None).await?,
            notes: self.brain.all_notes().await?,
            edges: self.brain.all_edges().await?,
            tasks: self.brain.list_tasks(None).await?,
        })
    }

    /// Ingest a snapshot produced by `export`. Existing records with the same id are skipped.
    pub async fn import(&self, dump: MnemosExport) -> Result<ImportReport> {
        let mut facts_added = 0u64;
        for f in dump.facts {
            if self.warm.upsert(f).await.is_ok() {
                facts_added += 1;
            }
        }
        let mut core_added = 0u64;
        for c in dump.core_memories {
            // `import_core` y no `put_core`: importar es reconstruir lo que ya existía, no
            // recordar algo nuevo. Ver la nota en `cold::import_core`.
            if self.cold.import_core(&c).await.is_ok() {
                self.maybe_embed_core(&c).await;
                core_added += 1;
            }
        }
        let mut notes_added = 0u64;
        for n in dump.notes {
            if self.brain.import_note(n).await.is_ok() {
                notes_added += 1;
            }
        }
        let mut edges_added = 0u64;
        for e in dump.edges {
            if self.brain.import_edge(e).await.is_ok() {
                edges_added += 1;
            }
        }
        // Las lápidas se aplican DESPUÉS de los upserts, y el orden es lo que hace que
        // funcionen: si se aplicaran antes, la copia que viene en el mismo export
        // resucitaría lo que la lápida acaba de matar. Un borrado gana siempre a un alta
        // de la misma sincronización.
        let mut deletions_applied = 0u64;
        for t in &dump.tombstones {
            let existed = match t.kind {
                crate::tombstone::Kind::Fact => {
                    let hit = self.warm.delete(&t.id).await.is_ok();
                    let _ = self.vectors.delete(FACTS_COLLECTION, &t.id).await;
                    let _ = self.heat.forget(FACTS_COLLECTION, &t.id).await;
                    hit
                }
                crate::tombstone::Kind::Core => {
                    let hit = self.cold.delete_core(&t.id).await.is_ok();
                    let _ = self.vectors.delete(CORE_COLLECTION, &t.id).await;
                    let _ = self.heat.forget(CORE_COLLECTION, &t.id).await;
                    hit
                }
                crate::tombstone::Kind::Note => self.brain.delete_note(&t.id).await.is_ok(),
                crate::tombstone::Kind::Edge => self.brain.delete_edge(&t.id).await.is_ok(),
            };
            if existed {
                deletions_applied += 1;
            }
            // La lápida se guarda también aquí, aunque esta máquina no tuviera el
            // recuerdo: así se propaga a la siguiente en la cadena en vez de morir en el
            // primer equipo que ya lo había borrado.
            crate::tombstone::record(&self.pool, t.kind, &t.id).await?;
        }

        Ok(ImportReport {
            facts_added,
            core_added,
            notes_added,
            edges_added,
            deletions_applied,
        })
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

    /// Recall sobre Warm facts: búsqueda híbrida + registro de uso + telemetría.
    ///
    /// A diferencia de `hybrid_search_facts`, que es pura, esto es lo que hace un agente
    /// al recuperar para inyectar en contexto: lo devuelto suma calor y el resultado
    /// viene con [`RecallStats`]. Ver [`crate::recall`].
    pub async fn recall_facts(&self, query: &str, opts: &RecallOptions) -> Result<Recall> {
        self.recall(FACTS_COLLECTION, query, opts).await
    }

    /// Recall sobre Cold core memories. Mismo contrato que [`Self::recall_facts`].
    pub async fn recall_core(&self, query: &str, opts: &RecallOptions) -> Result<Recall> {
        self.recall(CORE_COLLECTION, query, opts).await
    }

    async fn recall(&self, collection: &str, query: &str, opts: &RecallOptions) -> Result<Recall> {
        // Se pide la ventana entera, no solo k: el relleno max-rank necesita ver hasta el
        // puesto M para saber qué puede sustituir a qué.
        let depth = opts.m.max(opts.k);
        let ranked = if collection == CORE_COLLECTION {
            self.hybrid_search_core(query, depth).await?
        } else {
            self.hybrid_search_facts(query, depth).await?
        };

        let ids: Vec<String> = ranked.iter().map(|h| h.id.clone()).collect();
        let hot: std::collections::HashSet<String> = self
            .heat
            .get_many(collection, &ids)
            .await?
            .into_iter()
            .filter(|(_, h)| h.heat > 0)
            .map(|(id, _)| id)
            .collect();

        // El modelo de usuario entra aquí y solo aquí: reordenando un ranking ya
        // calculado, antes del relleno max-rank. Nunca aporta candidatos — los rasgos
        // ordenan lo que se recupera, jamás son ellos lo recuperado (regla 4).
        let ranked = if opts.personalize {
            let traits = self.user_model.list(None).await?;
            crate::user_model::personalize(&ranked, &traits)
        } else {
            ranked
        };

        let hits = crate::recall::max_rank_fill(&ranked, opts, &hot);
        let stats = crate::recall::stats(&ranked, &hits, &hot);

        if opts.touch && !hits.is_empty() {
            let touched: Vec<String> = hits.iter().map(|h| h.id.clone()).collect();
            // Un fallo al anotar el uso no puede tumbar un recall: la telemetría es
            // mejorable, la respuesta al agente no.
            if let Err(e) = self.heat.touch(collection, &touched).await {
                tracing::warn!("recall: no se pudo registrar el calor: {e}");
            }
        }
        Ok(Recall { hits, stats })
    }

    /// Redacta los secretos que **ya** estén guardados (ver [`crate::redact`]).
    ///
    /// Las fronteras de escritura impiden que entren secretos nuevos, pero no limpian lo
    /// que llegó antes de que existieran: volcados de ficheros de configuración, documentos
    /// indexados con contraseñas de ejemplo que no lo eran, conversaciones. Esto recorre
    /// todas las tablas con contenido y reescribe lo que tenga secretos.
    ///
    /// Con `apply = false` solo cuenta. La tabla de vectores se limpia también —guarda su
    /// texto en claro incluso con cifrado—, pero sus embeddings se calcularon sobre el
    /// texto original: después conviene `reindex` para recalcularlos sobre lo redactado.
    pub async fn redact_stored(&self, apply: bool) -> Result<RedactReport> {
        use crate::redact::redact;
        let dec = |s: String| match &self.cipher {
            Some(c) => c.decrypt_maybe(&s),
            None => s,
        };
        let enc = |s: &str| match &self.cipher {
            Some(c) => c.encrypt(s),
            None => s.to_string(),
        };
        let mut report = RedactReport::default();

        // (tabla, columna, ¿cifrada?)
        let columns: &[(&str, &str, bool)] = &[
            ("episodes", "content", true),
            ("facts", "subject", false),
            ("facts", "predicate", false),
            ("facts", "object", true),
            ("core_memories", "content", true),
            ("brain_notes", "title", false),
            ("brain_notes", "content", true),
            ("user_traits", "trait_value", true),
            ("vec_items", "text", false),
        ];
        let mut tx = self.pool.begin().await?;
        for (table, col, encrypted) in columns {
            let key = if *table == "vec_items" {
                "collection || char(31) || id"
            } else {
                "id"
            };
            let rows: Vec<(String, String)> =
                sqlx::query_as(&format!("SELECT {key}, {col} FROM {table}"))
                    .fetch_all(&mut *tx)
                    .await?;
            let mut changed = 0usize;
            for (id, stored) in rows {
                let plain = if *encrypted { dec(stored) } else { stored };
                let clean = redact(&plain);
                if let std::borrow::Cow::Owned(clean) = clean {
                    changed += 1;
                    if apply {
                        let value = if *encrypted {
                            enc(&clean)
                        } else {
                            clean.clone()
                        };
                        sqlx::query(&format!("UPDATE {table} SET {col} = ?1 WHERE {key} = ?2"))
                            .bind(&value)
                            .bind(&id)
                            .execute(&mut *tx)
                            .await?;
                        // La deduplicación de core se hace por hash del contenido: tiene que
                        // describir lo que ahora está guardado.
                        if *table == "core_memories" {
                            sqlx::query("UPDATE core_memories SET content_hash = ?1 WHERE id = ?2")
                                .bind(crate::cold::content_hash(&clean))
                                .bind(&id)
                                .execute(&mut *tx)
                                .await?;
                        }
                    }
                }
            }
            if changed > 0 {
                report.by_table.push((format!("{table}.{col}"), changed));
                report.total += changed;
            }
        }
        if apply {
            tx.commit().await?;
        } else {
            tx.rollback().await?;
        }
        report.applied = apply;
        Ok(report)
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

    // Preserve provenance from the first semantic hit for each id.
    let mut prov: HashMap<String, (String, Option<String>, f32)> = HashMap::new();
    for h in &semantic {
        prov.entry(h.id.clone()).or_insert_with(|| {
            (
                h.source_agent.clone(),
                h.source_session.clone(),
                h.trust_level,
            )
        });
    }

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
        .map(|(id, (score, text, payload))| {
            let p = prov.remove(&id).unwrap_or_default();
            SemHit {
                id,
                text,
                payload,
                score,
                source_agent: p.0,
                source_session: p.1,
                trust_level: p.2,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(k);
    out
}

/// Report returned by `import()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub facts_added: u64,
    pub core_added: u64,
    pub notes_added: u64,
    pub edges_added: u64,
    /// Borrados que llegaban en el export y que aquí había algo que borrar.
    #[serde(default)]
    pub deletions_applied: u64,
}

/// Lightweight projection of a vector-search hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemHit {
    pub id: String,
    pub text: String,
    pub payload: Option<String>,
    pub score: f32,
    /// Agent that produced this memory ('user', 'consolidator', 'mcp:{tool}').
    /// Populated from the store layer; empty for legacy records.
    #[serde(default)]
    pub source_agent: String,
    /// Session that produced this memory.
    #[serde(default)]
    pub source_session: Option<String>,
    /// Trust in the source: 1.0 = user-stated, 0.8 = agent-confirmed, 0.5 = inferred.
    #[serde(default)]
    pub trust_level: f32,
}
