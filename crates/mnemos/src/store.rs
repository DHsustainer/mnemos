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
const MIGRATION_SQL_9: &str = include_str!("../migrations/009_entity_aliases.sql");
const MIGRATION_SQL_11: &str = include_str!("../migrations/011_fact_history.sql");
const MIGRATION_SQL_12: &str = include_str!("../migrations/012_document_distillation.sql");
const MIGRATION_SQL_14: &str = include_str!("../migrations/014_supersession_suggestions.sql");
const MIGRATION_SQL_16: &str = include_str!("../migrations/016_facts_fts.sql");

/// Nombre de la colección de vectores (y de calor) de los Warm facts.
pub const FACTS_COLLECTION: &str = "facts";
/// Nombre de la colección de vectores (y de calor) de las Cold core memories.
pub const CORE_COLLECTION: &str = "core";

/// Versión del esquema que deja [`migrate`]. Se sube con cada migración nueva.
pub const SCHEMA_VERSION: i64 = 16;

/// Lleva una base de cualquier versión anterior al esquema actual. Cada paso es
/// idempotente: repetirlo sobre una base ya migrada no cambia nada.
async fn migrate(pool: &SqlitePool) -> Result<()> {
    // Migrations 1+2: CREATE TABLE IF NOT EXISTS — idempotent.
    sqlx::raw_sql(MIGRATION_SQL).execute(pool).await?;
    sqlx::raw_sql(MIGRATION_SQL_2).execute(pool).await?;
    // Migration 3: column additions + unique indexes (handled idempotently in Rust).
    apply_provenance_migration(pool).await?;
    // Migration 4: per-memory usage heat (CREATE TABLE IF NOT EXISTS — idempotent).
    sqlx::raw_sql(MIGRATION_SQL_4).execute(pool).await?;
    // Migration 5: key-check sentinel.
    sqlx::raw_sql(MIGRATION_SQL_5).execute(pool).await?;
    // Migration 6: tombstones (deletions that survive a sync).
    sqlx::raw_sql(MIGRATION_SQL_6).execute(pool).await?;
    // Migration 7: distillation bookkeeping — column in Rust, then its index.
    apply_distillation_migration(pool).await?;
    sqlx::raw_sql(MIGRATION_SQL_7).execute(pool).await?;
    // Migración 8: el modelo de usuario. Crea las tablas vacías y con el aprendizaje
    // apagado, así que abrir una base existente con esta versión no aprende nada de
    // nadie: hay que pedirlo.
    sqlx::raw_sql(MIGRATION_SQL_8).execute(pool).await?;
    // Migración 9: alias de entidades para el grafo (tabla nueva, vacía).
    sqlx::raw_sql(MIGRATION_SQL_9).execute(pool).await?;
    // Migración 10: episodios archivados en vez de borrados al destilarse.
    apply_archive_migration(pool).await?;
    // Migración 11: historia de los hechos (tabla nueva, vacía).
    sqlx::raw_sql(MIGRATION_SQL_11).execute(pool).await?;
    // Migración 12: documentos ya destilados en hechos (tabla nueva, vacía).
    sqlx::raw_sql(MIGRATION_SQL_12).execute(pool).await?;
    // Migración 13: citas y confianza de la fuente también en la historia.
    apply_history_provenance_migration(pool).await?;
    apply_base_confidence_migration(pool).await?;
    // Migración 14: contradicciones propuestas a la persona (tabla nueva, vacía).
    sqlx::raw_sql(MIGRATION_SQL_14).execute(pool).await?;
    // Migración 16: índice de texto completo de los hechos.
    apply_facts_fts_migration(pool).await?;
    Ok(())
}

/// Migración 16: crea `facts_fts` con sus disparadores y lo llena con los hechos que ya
/// existían. El relleno solo ocurre con el índice vacío, así que repetirlo no duplica.
async fn apply_facts_fts_migration(pool: &SqlitePool) -> Result<()> {
    sqlx::raw_sql(MIGRATION_SQL_16).execute(pool).await?;
    sqlx::query(
        "INSERT INTO facts_fts (id, subject, predicate, object)
         SELECT id, subject, predicate,
                CASE WHEN object LIKE 'enc:%' THEN '' ELSE object END
         FROM facts
         WHERE NOT EXISTS (SELECT 1 FROM facts_fts LIMIT 1)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Add the distillation-bookkeeping column to `episodes` if absent.
///
/// Separate from the index in `007_consolidation_attempts.sql` because
/// `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` needs SQLite 3.37+, and the index must
/// not be created before the column it references exists.
async fn apply_distillation_migration(pool: &SqlitePool) -> Result<()> {
    let cols = existing_columns(pool, "episodes").await?;
    if !cols.contains("consolidation_attempts") {
        add_column(
            pool,
            "ALTER TABLE episodes ADD COLUMN consolidation_attempts INTEGER NOT NULL DEFAULT 0",
        )
        .await?;
    }
    Ok(())
}

/// Migración 10: `episodes.distilled_at`. Destilar ya no borra: el consolidador archiva
/// el episodio —le quita la caducidad y apunta cuándo se destiló— para que la
/// conversación original exista siempre. Columna en Rust por lo mismo que la 7.
async fn apply_archive_migration(pool: &SqlitePool) -> Result<()> {
    let cols = existing_columns(pool, "episodes").await?;
    if !cols.contains("distilled_at") {
        add_column(pool, "ALTER TABLE episodes ADD COLUMN distilled_at TEXT").await?;
    }
    Ok(())
}

/// Migración 13: la historia guarda también las citas (`source_episodes`) y la confianza
/// en la fuente. Sin ellas, un hecho restaurado desde la historia volvía sin decir de qué
/// mensajes salió. Columnas en Rust por lo mismo que la 7.
async fn apply_history_provenance_migration(pool: &SqlitePool) -> Result<()> {
    let cols = existing_columns(pool, "fact_history").await?;
    if !cols.contains("source_episodes") {
        add_column(
            pool,
            "ALTER TABLE fact_history ADD COLUMN source_episodes TEXT NOT NULL DEFAULT '[]'",
        )
        .await?;
    }
    if !cols.contains("trust_level") {
        add_column(
            pool,
            "ALTER TABLE fact_history ADD COLUMN trust_level REAL NOT NULL DEFAULT 0.8",
        )
        .await?;
    }
    Ok(())
}

/// Migración 15: `facts.base_confidence`, la confianza con la que el hecho se reforzó por
/// última vez. El decaimiento se calcula desde ella y no desde la confianza ya rebajada
/// (ver `WarmStore::decay`). Nula en las filas anteriores: el decaimiento la deduce.
async fn apply_base_confidence_migration(pool: &SqlitePool) -> Result<()> {
    let cols = existing_columns(pool, "facts").await?;
    if !cols.contains("base_confidence") {
        add_column(pool, "ALTER TABLE facts ADD COLUMN base_confidence REAL").await?;
        // Una sola vez, con esta misma versión: los intentos contaban «el modelo no sacó
        // ningún hecho», que ya no es un fallo (ver `Consolidator::distill_session`). Sin
        // ponerlos a cero, las sesiones que solo no tenían nada que recordar quedarían
        // apartadas por el tope nuevo sin haber fallado nunca.
        sqlx::query("UPDATE episodes SET consolidation_attempts = 0")
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Ejecuta un `ALTER TABLE … ADD COLUMN` tolerando que otro proceso lo haya hecho entre
/// la comprobación y el ALTER. El daemon, un hook y la app abren la base a la vez tras
/// una actualización: los dos veían que la columna faltaba y el segundo fallaba al abrir.
async fn add_column(pool: &SqlitePool, sql: &str) -> Result<()> {
    match sqlx::query(sql).execute(pool).await {
        Ok(_) => Ok(()),
        Err(e) if e.to_string().contains("duplicate column name") => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Add provenance columns if absent, dedup existing rows, then create UNIQUE indexes.
/// Compatible with any SQLite version (no IF NOT EXISTS on ALTER TABLE).
async fn apply_provenance_migration(pool: &SqlitePool) -> Result<()> {
    // Read existing columns for each table.
    let facts_cols = existing_columns(pool, "facts").await?;
    let core_cols = existing_columns(pool, "core_memories").await?;

    // ── facts: add missing provenance columns ────────────────────────────────
    if !facts_cols.contains("source_session") {
        add_column(pool, "ALTER TABLE facts ADD COLUMN source_session TEXT").await?;
    }
    if !facts_cols.contains("source_agent") {
        add_column(
            pool,
            "ALTER TABLE facts ADD COLUMN source_agent TEXT NOT NULL DEFAULT 'unknown'",
        )
        .await?;
    }
    if !facts_cols.contains("trust_level") {
        add_column(
            pool,
            "ALTER TABLE facts ADD COLUMN trust_level REAL NOT NULL DEFAULT 1.0",
        )
        .await?;
    }

    // ── core_memories: add missing provenance + hash columns ─────────────────
    if !core_cols.contains("source_session") {
        add_column(
            pool,
            "ALTER TABLE core_memories ADD COLUMN source_session TEXT",
        )
        .await?;
    }
    if !core_cols.contains("source_agent") {
        add_column(
            pool,
            "ALTER TABLE core_memories ADD COLUMN source_agent TEXT NOT NULL DEFAULT 'unknown'",
        )
        .await?;
    }
    if !core_cols.contains("trust_level") {
        add_column(
            pool,
            "ALTER TABLE core_memories ADD COLUMN trust_level REAL NOT NULL DEFAULT 1.0",
        )
        .await?;
    }
    if !core_cols.contains("content_hash") {
        add_column(
            pool,
            "ALTER TABLE core_memories ADD COLUMN content_hash TEXT",
        )
        .await?;
    }

    // ── facts: add needs_review column ───────────────────────────────────────
    if !facts_cols.contains("needs_review") {
        add_column(
            pool,
            "ALTER TABLE facts ADD COLUMN needs_review INTEGER NOT NULL DEFAULT 0",
        )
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
    aliases: crate::graph::AliasStore,
    cipher: Option<Cipher>,
    /// Vectores de las últimas consultas (ver [`Mnemos::embed_query`]).
    query_vectors: Arc<std::sync::Mutex<std::collections::VecDeque<QueryVector>>>,
}

/// `(modelo, consulta, vector)`.
type QueryVector = (String, String, Vec<f32>);

/// Consultas cuyo vector se recuerda. Una búsqueda usa una; el resto cubre al agente
/// que repite o reformula poco.
const QUERY_VECTORS: usize = 32;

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
        crate::fsperm::private_dir(&config.data_dir);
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

        // El esquema lleva su versión en `PRAGMA user_version`. Sin ella, cada apertura
        // —y un hook abre la base en cada mensaje— repetía las quince migraciones, y
        // nada impedía que un binario viejo abriera una base de uno más nuevo y
        // escribiera en ella sin conocer sus columnas.
        let (version,): (i64,) = sqlx::query_as("PRAGMA user_version")
            .fetch_one(&pool)
            .await?;
        if version > SCHEMA_VERSION {
            return Err(crate::error::Error::Other(format!(
                "esta base es de una versión más nueva de Mnemos (esquema {version}; este \
                 binario llega al {SCHEMA_VERSION}). Actualiza Mnemos para abrirla."
            )));
        }
        if version < SCHEMA_VERSION {
            migrate(&pool).await?;
            sqlx::query(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
                .execute(&pool)
                .await?;
        }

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
            .filter(|k| !k.is_empty())
            .or_else(|| {
                config
                    .encryption_keyring
                    .then(crate::keystore::load)
                    .flatten()
            });
        let cipher = cipher_key.map(|k| Cipher::from_hex(&k)).transpose()?;

        // La clave se verifica aquí: después de migrar (el centinela necesita su tabla) y
        // antes de construir ninguna capa, para que un error salga sin haber escrito una
        // sola fila de contenido.
        // La base y sus ficheros de WAL, solo para su dueño. Aquí y no al crear: una
        // base creada por una versión anterior también se cierra.
        let db = config.sqlite_path();
        for suffix in ["", "-wal", "-shm"] {
            let mut file = db.as_os_str().to_owned();
            file.push(suffix);
            crate::fsperm::private_file(std::path::Path::new(&file));
        }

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
        let aliases = crate::graph::AliasStore::new(pool.clone());

        // Brute-force vector store sharing the same SQLite pool. Always available;
        // semantic search activates whenever an embedder is configured.
        let vectors = VecStore::open(pool.clone(), config.embedding_dim)
            .await?
            .with_cipher(cipher.clone());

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
            aliases,
            cipher,
            query_vectors: Arc::default(),
        })
    }

    /// Vector de `query`, calculado una vez.
    ///
    /// Una búsqueda de un agente consulta hechos y core por separado, y cada una
    /// embebía la misma frase otra vez: dos pasadas del modelo (tres con los trozos de
    /// documento) para una sola pregunta. Embeber es lo más caro de buscar.
    async fn embed_query(&self, embedder: &Arc<dyn Embedder>, query: &str) -> Result<Vec<f32>> {
        let model = embedder.model_id();
        if let Ok(cache) = self.query_vectors.lock() {
            if let Some((_, _, v)) = cache.iter().find(|(m, q, _)| *m == model && q == query) {
                return Ok(v.clone());
            }
        }
        let v = embedder
            .embed(&crate::embeddings::as_query(&model, query))
            .await?;
        if let Ok(mut cache) = self.query_vectors.lock() {
            if cache.len() >= QUERY_VECTORS {
                cache.pop_front();
            }
            cache.push_back((model, query.to_string(), v.clone()));
        }
        Ok(v)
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

    /// Alias de entidades: qué nombres se dibujan como la misma cosa en el grafo.
    pub fn aliases(&self) -> &crate::graph::AliasStore {
        &self.aliases
    }

    /// El grafo de conocimiento construido sobre los hechos actuales. Ver `crate::graph`.
    pub async fn knowledge_graph(
        &self,
        q: &crate::graph::GraphQuery,
    ) -> Result<crate::graph::KnowledgeGraph> {
        let (facts, projects, aliases, _) = self.graph_inputs().await?;
        Ok(crate::graph::build(&facts, &projects, &aliases, q))
    }

    /// Todo lo que se sabe de una entidad o proyecto, con la procedencia de cada hecho.
    pub async fn entity_detail(&self, id: &str) -> Result<Option<crate::graph::EntityDetail>> {
        let (facts, projects, aliases, stored) = self.graph_inputs().await?;
        Ok(crate::graph::entity_detail(
            id, &facts, &projects, &aliases, &stored,
        ))
    }

    async fn graph_inputs(
        &self,
    ) -> Result<(
        Vec<Fact>,
        crate::graph::Projects,
        crate::graph::Aliases,
        Vec<crate::graph::EntityAlias>,
    )> {
        let facts = self.warm.all().await?;
        let sessions = self.sessions.list().await?;
        // Resolver proyectos mira el disco (busca `.git` hacia arriba): fuera del runtime.
        let documents: Vec<String> = facts
            .iter()
            .filter_map(|f| crate::graph::document_path(f).map(String::from))
            .collect();
        let projects = tokio::task::spawn_blocking(move || {
            crate::graph::resolve_projects(&sessions, &documents)
        })
        .await
        .map_err(|e| crate::error::Error::Other(format!("proyectos: {e}")))?;
        let stored = self.aliases.list().await?;
        Ok((facts, projects, crate::graph::Aliases::new(&stored), stored))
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

    /// Sella `plaintext` con la clave de la base, si la base está cifrada. Para lo que
    /// sale de la base con el contenido descifrado —un export que va a otro sitio— y
    /// tiene que seguir tan protegido como dentro.
    pub fn seal(&self, plaintext: &str) -> Option<String> {
        self.cipher.as_ref().map(|c| c.encrypt(plaintext))
    }

    /// Abre algo sellado con [`seal`](Self::seal). Lo que no está sellado se devuelve
    /// tal cual; lo sellado sin clave, o con otra, es un error: el cifrado es
    /// autenticado, así que también falla si alguien lo ha modificado por el camino.
    pub fn unseal(&self, text: &str) -> Result<String> {
        if !Cipher::is_encrypted(text.trim()) {
            return Ok(text.to_string());
        }
        match &self.cipher {
            Some(c) => c.decrypt(text.trim()),
            None => Err(crate::error::Error::Other(
                "el contenido está cifrado y esta base no tiene clave".into(),
            )),
        }
    }

    /// Repara la confianza que dejó el decaimiento compuesto, con los umbrales de la
    /// configuración (ver `WarmStore::repair_confidence`).
    pub async fn repair_confidence(
        &self,
        dry_run: bool,
    ) -> crate::error::Result<crate::warm::ConfidenceRepair> {
        self.warm
            .repair_confidence(
                self.config.decay_half_life_days,
                self.config.decay_review_threshold,
                dry_run,
            )
            .await
    }

    /// Mark a fact as reviewed (clears `needs_review` and resets confidence).
    /// Called when the agent confirms the fact is still valid.
    pub async fn confirm_fact(&self, id: &str) -> Result<()> {
        self.warm.confirm_fact(id).await?;
        // «Sigue siendo verdad»: la contradicción propuesta queda rechazada.
        sqlx::query("DELETE FROM supersession_suggestions WHERE old_id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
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

    /// Vectoriza los trozos de un documento (ver [`crate::chunks`]). Solo calcula los
    /// trozos cuyo texto cambió y borra los que sobran si el fichero encogió. Devuelve
    /// cuántos vectores calculó.
    pub async fn embed_document_chunks(&self, f: &Fact) -> Result<usize> {
        use crate::chunks::{chunk_id, split, DOC_CHUNKS_COLLECTION};
        let Some(embedder) = self.embedder.as_ref() else {
            return Ok(0);
        };
        let model = embedder.model_id();
        let path = f
            .subject
            .strip_prefix(crate::graph::DOCUMENT_PREFIX)
            .unwrap_or(&f.subject);
        let chunks = split(&f.object);
        let mut pending: Vec<(String, String)> = Vec::new();
        for (n, text) in chunks.iter().enumerate() {
            let id = chunk_id(&f.id, n);
            let text = crate::redact::redact_owned(text);
            if self
                .vectors
                .text_of(DOC_CHUNKS_COLLECTION, &id, &model)
                .await?
                .as_deref()
                != Some(text.as_str())
            {
                pending.push((id, text));
            }
        }
        // Por lotes: el embedder local reparte un lote entre todas las CPUs.
        for batch in pending.chunks(16) {
            let texts: Vec<String> = batch
                .iter()
                .map(|(_, t)| crate::embeddings::as_passage(&model, t))
                .collect();
            let vectors = embedder.embed_batch(&texts).await?;
            let payload = serde_json::json!({
                "fact_id": f.id,
                "path": path,
                "source_agent": f.source_agent,
                "source_session": f.source_session,
                "trust_level": f.trust_level,
            })
            .to_string();
            let items = batch
                .iter()
                .zip(vectors)
                .map(|((id, text), v)| (id.clone(), text.clone(), Some(payload.clone()), v))
                .collect();
            self.vectors
                .upsert(DOC_CHUNKS_COLLECTION, &model, items)
                .await?;
        }
        // Trozos de una versión anterior más larga del fichero.
        let prefix = chunk_id(&f.id, 0);
        let prefix = &prefix[..prefix.len() - 1];
        for id in self
            .vectors
            .ids_with_prefix(DOC_CHUNKS_COLLECTION, prefix)
            .await?
        {
            let n = id[prefix.len()..].parse::<usize>().unwrap_or(usize::MAX);
            if n >= chunks.len() {
                self.vectors.delete(DOC_CHUNKS_COLLECTION, &id).await?;
            }
        }
        Ok(pending.len())
    }

    /// Vectoriza por trozos hasta `max_docs` documentos que aún no los tienen con el
    /// modelo actual: los que se indexaron antes de que existieran los trozos, o con otro
    /// modelo. Devuelve cuántos documentos procesó; 0 = no queda nada pendiente.
    pub async fn backfill_document_chunks(&self, max_docs: usize) -> Result<usize> {
        use crate::chunks::{chunk_id, DOC_CHUNKS_COLLECTION};
        let Some(embedder) = self.embedder.as_ref() else {
            return Ok(0);
        };
        let model = embedder.model_id();
        let mut done = 0usize;
        for f in self.all_facts().await? {
            if done >= max_docs {
                break;
            }
            if !f.subject.starts_with(crate::graph::DOCUMENT_PREFIX) {
                continue;
            }
            if self
                .vectors
                .exists(DOC_CHUNKS_COLLECTION, &chunk_id(&f.id, 0), &model)
                .await?
            {
                continue;
            }
            // Un documento sin texto aprovechable no da trozos: no cuenta como hecho,
            // para que un backfill sin trabajo real termine en vez de girar sobre él.
            if self.embed_document_chunks(&f).await? > 0 {
                done += 1;
            }
        }
        Ok(done)
    }

    async fn maybe_embed_fact(&self, f: &Fact) {
        let Some(embedder) = self.embedder.as_ref() else {
            return;
        };
        if self.config.document_chunks && f.subject.starts_with(crate::graph::DOCUMENT_PREFIX) {
            if let Err(e) = self.embed_document_chunks(f).await {
                tracing::warn!("trozos de {}: {e}", f.subject);
            }
        }
        let text = format!("{} {} {}", f.subject, f.predicate, f.object);
        match embedder
            .embed(&crate::embeddings::as_passage(&embedder.model_id(), &text))
            .await
        {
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
        // Las core se deduplican por contenido, así que un id que ya tiene vector de este
        // modelo tiene el vector de este mismo texto. Recalcularlo era el grueso del coste
        // de la promoción: cada ciclo volvía a pasar por aquí con cientos de memorias ya
        // promocionadas, y con una memoria que no olvida ese número solo crece.
        match self
            .vectors
            .exists(CORE_COLLECTION, &c.id, &embedder.model_id())
            .await
        {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => tracing::debug!("no se pudo comprobar el vector de {}: {e}", c.id),
        }
        let text = format!("[{}] {}", c.category, c.content);
        match embedder
            .embed(&crate::embeddings::as_passage(&embedder.model_id(), &text))
            .await
        {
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
        let v = self.embed_query(embedder, query).await?;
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
        let _ = self.drop_suggestions(id).await;
        let _ = self.vectors.delete(FACTS_COLLECTION, id).await;
        // Y los trozos, si era un documento: olvidar el fichero no puede dejar sus
        // párrafos encontrables.
        let prefix = crate::chunks::chunk_id(id, 0);
        let prefix = &prefix[..prefix.len() - 1];
        if let Ok(ids) = self
            .vectors
            .ids_with_prefix(crate::chunks::DOC_CHUNKS_COLLECTION, prefix)
            .await
        {
            for c in ids {
                let _ = self
                    .vectors
                    .delete(crate::chunks::DOC_CHUNKS_COLLECTION, &c)
                    .await;
            }
        }
        let _ = self.heat.forget(FACTS_COLLECTION, id).await;
        // Olvidar es olvidar también lo que el hecho fue antes: sus versiones anteriores
        // seguían en la historia y se servían con `mnemos_history`.
        sqlx::query("DELETE FROM fact_history WHERE fact_id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Fact, id).await?;
        // `secure_delete` borra las páginas de la base, pero lo borrado sigue en el WAL
        // hasta el siguiente volcado. Se vuelca ya; si hay lectores, lo hará el siguiente.
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&self.pool)
            .await;
        Ok(())
    }

    /// `old_id` dejó de ser verdad: `by_id` lo contradice. Pasa a la historia (ver la
    /// migración 11) y deja de servirse: sale de los hechos vigentes, de los vectores y,
    /// si se había promocionado, de la memoria core — si no, el dato caducado seguiría
    /// apareciendo por la otra puerta. Devuelve el hecho cerrado.
    pub async fn supersede_fact(&self, old_id: &str, by_id: &str) -> Result<Option<Fact>> {
        let Some(old) = self.warm.supersede(old_id, by_id).await? else {
            return Ok(None);
        };
        self.drop_suggestions(old_id).await?;
        let _ = self.vectors.delete(FACTS_COLLECTION, old_id).await;
        let _ = self.heat.forget(FACTS_COLLECTION, old_id).await;
        let content = format!("{} {} {}", old.subject, old.predicate, old.object);
        if let Some(core_id) = self.cold.id_for_content(&content).await? {
            self.cold.delete_core(&core_id).await?;
            let _ = self.vectors.delete(CORE_COLLECTION, &core_id).await;
            let _ = self.heat.forget(CORE_COLLECTION, &core_id).await;
        }
        // Para que `sync` no lo resucite desde otra máquina, como cualquier borrado.
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Fact, old_id).await?;
        Ok(Some(old))
    }

    /// Repasa los hechos vigentes con el filtro de validez (ver [`crate::validity`]) y
    /// devuelve qué haría con cada uno defectuoso. Con `apply` lo hace: los rechazados
    /// pasan a la historia con el defecto como motivo y los reparables se reescriben en
    /// el sitio. Sin `apply` no escribe nada.
    ///
    /// Una reparación cuyo `(sujeto, predicado)` nuevo ya está ocupado se deja como está:
    /// reescribirla pisaría otro hecho.
    pub async fn clean_facts(&self, apply: bool) -> Result<Vec<CleanAction>> {
        use crate::validity::{check, Verdict};
        let mut actions = Vec::new();
        // Predicados que este mismo repaso ya ha asignado, para no reparar dos hechos
        // hacia la misma clave.
        let mut claimed: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        for fact in self.warm.all().await? {
            match check(&fact.subject, &fact.predicate, &fact.object) {
                Verdict::Keep => {}
                Verdict::Reject(defect) => {
                    if apply {
                        self.retire_fact(&fact.id, defect.as_str()).await?;
                    }
                    actions.push(CleanAction {
                        fact,
                        defect,
                        outcome: CleanOutcome::Retired,
                    });
                }
                Verdict::Repair {
                    defect,
                    predicate,
                    object,
                } => {
                    let key = (fact.subject.clone(), predicate.clone());
                    if claimed.contains(&key)
                        || self.warm.key_taken(&fact.subject, &predicate).await?
                    {
                        actions.push(CleanAction {
                            fact,
                            defect,
                            outcome: CleanOutcome::LeftAlone,
                        });
                        continue;
                    }
                    claimed.insert(key);
                    if apply {
                        let old = format!("{} {} {}", fact.subject, fact.predicate, fact.object);
                        if let Some(new) = self
                            .warm
                            .rewrite(&fact.id, &predicate, &object, defect.as_str())
                            .await?
                        {
                            self.maybe_embed_fact(&new).await;
                        }
                        // La copia en core guardaba el texto mal formado.
                        if let Some(core_id) = self.cold.id_for_content(&old).await? {
                            self.cold.delete_core(&core_id).await?;
                            let _ = self.vectors.delete(CORE_COLLECTION, &core_id).await;
                            let _ = self.heat.forget(CORE_COLLECTION, &core_id).await;
                        }
                    }
                    actions.push(CleanAction {
                        fact,
                        defect,
                        outcome: CleanOutcome::Repaired { predicate, object },
                    });
                }
            }
        }
        Ok(actions)
    }

    /// Retira un hecho que ya no sale de su documento: pasa a la historia con motivo
    /// `reason` y deja de servirse, igual que uno contradicho (ver `supersede_fact`).
    pub async fn retire_fact(&self, id: &str, reason: &str) -> Result<Option<Fact>> {
        let Some(old) = self.warm.retire(id, reason).await? else {
            return Ok(None);
        };
        self.drop_suggestions(id).await?;
        let _ = self.vectors.delete(FACTS_COLLECTION, id).await;
        let _ = self.heat.forget(FACTS_COLLECTION, id).await;
        let content = format!("{} {} {}", old.subject, old.predicate, old.object);
        if let Some(core_id) = self.cold.id_for_content(&content).await? {
            self.cold.delete_core(&core_id).await?;
            let _ = self.vectors.delete(CORE_COLLECTION, &core_id).await;
            let _ = self.heat.forget(CORE_COLLECTION, &core_id).await;
        }
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Fact, id).await?;
        Ok(Some(old))
    }

    /// Documentos del segundo cerebro que aún no se han destilado en hechos con su
    /// contenido actual, los más valiosos primero (ver [`document_priority`]). Se saltan
    /// las copias en worktrees (`/.wt-`) y los contenidos ya destilados bajo otra ruta:
    /// el mismo texto se destila una sola vez.
    pub async fn documents_pending_distillation(&self, limit: usize) -> Result<Vec<Fact>> {
        let pending = self.documents_pending_unchecked().await?;
        // Mirar el disco (¿está en un worktree?) fuera del runtime.
        let pending = tokio::task::spawn_blocking(move || {
            pending
                .into_iter()
                .filter(|(_, f)| {
                    let path = f
                        .subject
                        .strip_prefix(crate::graph::DOCUMENT_PREFIX)
                        .unwrap_or(&f.subject);
                    !crate::graph::is_worktree(std::path::Path::new(path))
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| crate::error::Error::Other(format!("worktrees: {e}")))?;
        Ok(pending.into_iter().take(limit).map(|(_, f)| f).collect())
    }

    /// Candidatos ordenados, sin mirar el disco (ver `documents_pending_distillation`).
    async fn documents_pending_unchecked(&self) -> Result<Vec<(u8, Fact)>> {
        let done: std::collections::HashMap<String, String> =
            sqlx::query_as::<_, (String, String)>(
                "SELECT fact_id, content_hash FROM document_distillations",
            )
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .collect();
        let done_hashes: std::collections::HashSet<&str> =
            done.values().map(String::as_str).collect();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut pending: Vec<(u8, Fact)> = Vec::new();
        for f in self.all_facts().await? {
            let Some(path) = f.subject.strip_prefix(crate::graph::DOCUMENT_PREFIX) else {
                continue;
            };
            if path.contains("/.wt-") {
                continue;
            }
            let hash = crate::cold::content_hash(&f.object);
            if done.get(&f.id).is_some_and(|h| *h == hash) {
                continue;
            }
            // Mismo contenido ya destilado en otra ruta, o repetido en este lote.
            if done_hashes.contains(hash.as_str()) || !seen.insert(hash) {
                continue;
            }
            let priority = document_priority(path);
            if priority > DISTILL_MAX_PRIORITY {
                continue;
            }
            pending.push((priority, f));
        }
        pending.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.updated_at.cmp(&a.1.updated_at)));
        Ok(pending)
    }

    /// Apunta que `doc` quedó destilado con su contenido actual.
    pub async fn mark_document_distilled(&self, doc: &Fact, facts_created: usize) -> Result<()> {
        sqlx::query(
            "INSERT INTO document_distillations (fact_id, content_hash, distilled_at, facts_created)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(fact_id) DO UPDATE SET
               content_hash = excluded.content_hash,
               distilled_at = excluded.distilled_at,
               facts_created = excluded.facts_created",
        )
        .bind(&doc.id)
        .bind(crate::cold::content_hash(&doc.object))
        .bind(chrono::Utc::now())
        .bind(facts_created as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Devuelve a lo vigente los hechos que la obsolescencia automática cerró desde
    /// `since` (todos si es `None`). Deshace un juez que se equivocó: el hecho vuelve con
    /// su id, su vector y sin lápida, y su entrada en la historia desaparece porque nunca
    /// dejó de ser verdad. Si entretanto ya hay otro hecho vigente con el mismo sujeto y
    /// predicado, no se toca nada y se cuenta como omitido.
    pub async fn restore_superseded(
        &self,
        since: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(usize, usize)> {
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT id, fact_id, subject, predicate FROM fact_history
             WHERE reason = 'superseded' AND (?1 IS NULL OR valid_to >= ?1)",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        let (mut restored, mut skipped) = (0usize, 0usize);
        for (history_id, fact_id, subject, predicate) in rows {
            let taken: Option<(String,)> =
                sqlx::query_as("SELECT id FROM facts WHERE subject = ?1 AND predicate = ?2")
                    .bind(&subject)
                    .bind(&predicate)
                    .fetch_optional(&self.pool)
                    .await?;
            if taken.is_some() {
                skipped += 1;
                continue;
            }
            // El objeto se copia tal cual está guardado: cifrado si la base lo está.
            sqlx::query(
                "INSERT INTO facts
                   (id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at)
                 SELECT fact_id, subject, predicate, object, confidence, source_episodes,
                        source_session, source_agent, trust_level, 0, valid_from, valid_to
                 FROM fact_history WHERE id = ?1",
            )
            .bind(&history_id)
            .execute(&self.pool)
            .await?;
            sqlx::query("DELETE FROM fact_history WHERE id = ?1")
                .bind(&history_id)
                .execute(&self.pool)
                .await?;
            crate::tombstone::lift(&self.pool, crate::tombstone::Kind::Fact, &fact_id).await?;
            if let Some(f) = self.warm.get(&fact_id).await? {
                self.maybe_embed_fact(&f).await;
            }
            restored += 1;
        }
        Ok((restored, skipped))
    }

    /// El juez cree que `new_id` contradice a `old_id`: el viejo va a la cola de revisión
    /// con esa propuesta. Devuelve si la propuesta es nueva.
    pub async fn suggest_supersession(&self, old_id: &str, new_id: &str) -> Result<bool> {
        let r = sqlx::query(
            "INSERT OR IGNORE INTO supersession_suggestions (old_id, new_id, created_at)
             VALUES (?1, ?2, ?3)",
        )
        .bind(old_id)
        .bind(new_id)
        .bind(chrono::Utc::now())
        .execute(&self.pool)
        .await?;
        sqlx::query("UPDATE facts SET needs_review = 1 WHERE id = ?1")
            .bind(old_id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Las contradicciones pendientes de decidir: (id del hecho viejo, hecho que lo
    /// contradice). Las que apuntan a hechos que ya no existen no salen.
    pub async fn supersession_suggestions(&self) -> Result<Vec<(String, Fact)>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT old_id, new_id FROM supersession_suggestions ORDER BY created_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for (old_id, new_id) in rows {
            if self.warm.get(&old_id).await?.is_none() {
                continue;
            }
            if let Some(new) = self.warm.get(&new_id).await? {
                out.push((old_id, new));
            }
        }
        Ok(out)
    }

    /// Olvida las propuestas en las que aparece `id`, como viejo o como nuevo.
    async fn drop_suggestions(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM supersession_suggestions WHERE old_id = ?1 OR new_id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Lo que la memoria creyó y dejó de creer (ver [`crate::warm::HistoricFact`]).
    pub async fn fact_history(
        &self,
        subject: Option<&str>,
        limit: i64,
    ) -> Result<Vec<crate::warm::HistoricFact>> {
        self.warm.history(subject, limit).await
    }

    /// Hechos vigentes parecidos a `f` que podrían quedar obsoletos por él: los del mismo
    /// sujeto y los más cercanos por significado. Nunca él mismo ni documentos.
    pub async fn supersession_candidates(&self, f: &Fact, k: usize) -> Result<Vec<Fact>> {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        seen.insert(f.id.clone());
        let mut out: Vec<Fact> = Vec::new();
        for c in self.warm.by_subject(&f.subject).await? {
            if c.predicate != f.predicate && seen.insert(c.id.clone()) {
                out.push(c);
            }
        }
        let text = format!("{} {} {}", f.subject, f.predicate, f.object);
        for h in self.semantic_search_facts(&text, k * 2).await? {
            if out.len() >= k {
                break;
            }
            if h.text.starts_with(crate::graph::DOCUMENT_PREFIX) || !seen.insert(h.id.clone()) {
                continue;
            }
            if let Some(c) = self.warm.get(&h.id).await? {
                out.push(c);
            }
        }
        out.truncate(k);
        Ok(out)
    }

    /// Delete a Cold core memory by id (also removes its embedding vector).
    pub async fn forget_core(&self, id: &str) -> Result<()> {
        self.cold.delete_core(id).await?;
        let _ = self.vectors.delete(CORE_COLLECTION, id).await;
        let _ = self.heat.forget(CORE_COLLECTION, id).await;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Core, id).await?;
        Ok(())
    }

    /// Ya no borra episodios (ver `HotStore::purge_expired`). Devuelve siempre 0.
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
            match embedder
                .embed(&crate::embeddings::as_passage(&embedder.model_id(), &text))
                .await
            {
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
            match embedder
                .embed(&crate::embeddings::as_passage(&embedder.model_id(), &text))
                .await
            {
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
        let mut semantic = self.semantic_search_facts(query, pool).await?;
        // Los documentos compiten por su mejor trozo, no por el vector de su principio
        // (ver `crate::chunks`). El trozo pasa a ser el texto del resultado: es el
        // párrafo que responde. Los cosenos de las dos colecciones son comparables
        // —mismo modelo—, así que se mezclan en una sola lista semántica.
        let chunk_hits = if self.config.document_chunks {
            self.semantic_search(crate::chunks::DOC_CHUNKS_COLLECTION, query, pool)
                .await?
        } else {
            Vec::new()
        };
        if !chunk_hits.is_empty() {
            let mut best: std::collections::HashMap<String, SemHit> =
                std::collections::HashMap::new();
            for mut h in chunk_hits {
                let parent = crate::chunks::parent_id(&h.id).to_string();
                let path = h
                    .payload
                    .as_deref()
                    .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok())
                    .and_then(|v| v.get("path")?.as_str().map(String::from))
                    .unwrap_or_default();
                h.text = format!(
                    "{}{path} content … {} …",
                    crate::graph::DOCUMENT_PREFIX,
                    h.text
                );
                h.id = parent.clone();
                match best.get(&parent) {
                    Some(b) if b.score >= h.score => {}
                    _ => {
                        best.insert(parent, h);
                    }
                }
            }
            semantic.retain(|h| !best.contains_key(&h.id));
            semantic.extend(best.into_values());
            semantic.sort_by(|a, b| b.score.total_cmp(&a.score));
            semantic.truncate(pool);
        }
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

        let mut hits = crate::recall::max_rank_fill(&ranked, opts, &hot);
        let stats = crate::recall::stats(&ranked, &hits, &hot);
        // Lo que vuelve es para un contexto: un fragmento de cada documento, no el fichero
        // entero (ver `recall::excerpt`).
        for h in &mut hits {
            h.text = crate::recall::excerpt(&h.text, query, crate::recall::EXCERPT_CHARS);
        }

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
            ("vec_items", "text", true),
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

    /// Cifra todo lo que siga en claro en las columnas que se cifran. Al activar una clave
    /// solo se cifraba lo que se escribiera después: una base existente seguía en claro
    /// hasta que cada fila se reescribiera, que en la historia o el archivo de episodios es
    /// nunca. En una transacción: o se cifra todo, o nada. Devuelve cuántos valores cifró.
    pub async fn encrypt_existing(&self) -> Result<Vec<(String, usize)>> {
        let Some(cipher) = self.cipher.clone() else {
            return Err(crate::error::Error::Other(
                "no hay clave de cifrado: configúrala antes de cifrar".into(),
            ));
        };
        let columns: &[(&str, &str)] = &[
            ("episodes", "content"),
            ("facts", "object"),
            ("fact_history", "object"),
            ("core_memories", "content"),
            ("brain_notes", "content"),
            ("user_traits", "trait_value"),
            ("vec_items", "text"),
            ("vec_items", "payload"),
        ];
        let mut report = Vec::new();
        let mut tx = self.pool.begin().await?;
        for (table, col) in columns {
            let key = if *table == "vec_items" {
                "collection || char(31) || id"
            } else {
                "id"
            };
            let rows: Vec<(String, String)> = sqlx::query_as(&format!(
                "SELECT {key}, {col} FROM {table} WHERE {col} IS NOT NULL AND {col} NOT LIKE 'enc:%'"
            ))
            .fetch_all(&mut *tx)
            .await?;
            for (id, plain) in &rows {
                sqlx::query(&format!("UPDATE {table} SET {col} = ?1 WHERE {key} = ?2"))
                    .bind(cipher.encrypt(plain))
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            if !rows.is_empty() {
                report.push((format!("{table}.{col}"), rows.len()));
            }
        }
        tx.commit().await?;
        // Los disparadores ya vaciaron del índice el objeto de cada hecho cifrado, pero
        // FTS5 deja lo borrado en sus segmentos hasta que los fusiona. Reconstruirlo los
        // descarta, y con `secure_delete` las páginas liberadas se sobrescriben.
        sqlx::query("INSERT INTO facts_fts (facts_fts) VALUES ('rebuild')")
            .execute(&self.pool)
            .await?;
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&self.pool)
            .await;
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

/// Qué hace (o haría) la limpieza con un hecho defectuoso.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanAction {
    /// El hecho tal como estaba.
    pub fact: Fact,
    pub defect: crate::validity::Defect,
    pub outcome: CleanOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanOutcome {
    /// Pasa a la historia.
    Retired,
    /// Se reescribe con este predicado y objeto.
    Repaired { predicate: String, object: String },
    /// Reparable, pero la clave nueva ya la tiene otro hecho: no se toca.
    LeftAlone,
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

/// Hasta qué prioridad se destila: instrucciones, README, arquitectura y planes. Cada
/// documento cuesta ~0,25 Wh de GPU; destilar los ~1 400 del segundo cerebro serían
/// cientos de Wh para notas sueltas que la búsqueda ya encuentra por fragmentos.
pub const DISTILL_MAX_PRIORITY: u8 = 2;

/// ¿Es un fichero de instrucciones para agentes (`CLAUDE.md`, `AGENTS.md`)? No describen
/// un proyecto: son reglas, una detrás de otra, y se destilan de otra manera (regla a
/// regla y enteros, no solo el principio).
pub fn is_instruction_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_uppercase();
    name == "CLAUDE.MD" || name == "AGENTS.MD"
}

/// Cuánto vale destilar un documento: menor es antes. Las instrucciones y la
/// arquitectura de un proyecto dicen más de él que una nota suelta.
pub fn document_priority(path: &str) -> u8 {
    let name = path.rsplit('/').next().unwrap_or(path).to_uppercase();
    if is_instruction_file(path) {
        0
    } else if name.starts_with("README") {
        1
    } else if [
        "ARCHITECT",
        "DECISION",
        "ADR",
        "SPEC",
        "PLAN",
        "ROADMAP",
        "ESTADO",
    ]
    .iter()
    .any(|k| name.contains(k))
    {
        2
    } else if path.contains("/docs/") {
        3
    } else if name.starts_with("CHANGELOG") {
        5
    } else {
        4
    }
}
