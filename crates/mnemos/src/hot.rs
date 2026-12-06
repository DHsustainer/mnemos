use crate::cipher::Cipher;
use crate::error::Result;
use crate::types::{Episode, Role};
use chrono::{DateTime, Duration, Utc};
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct HotStore {
    pool: SqlitePool,
    ttl_days: i64,
    cipher: Option<Cipher>,
}

impl HotStore {
    pub fn new(pool: SqlitePool, ttl_days: i64, cipher: Option<Cipher>) -> Self {
        Self {
            pool,
            ttl_days,
            cipher,
        }
    }

    fn enc(&self, s: &str) -> String {
        match &self.cipher {
            Some(c) => c.encrypt(s),
            None => s.to_string(),
        }
    }

    fn dec(&self, s: String) -> String {
        match &self.cipher {
            Some(c) => c.decrypt_maybe(&s),
            None => s,
        }
    }

    fn decrypt_episode(&self, row: EpisodeRow) -> Episode {
        let content = self.dec(row.content.clone());
        Episode {
            content,
            ..row.into()
        }
    }

    pub async fn append(&self, mut ep: Episode) -> Result<Episode> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        ep.content = crate::redact::redact_owned(&ep.content);
        ep.expires_at = Some(ep.created_at + Duration::days(self.ttl_days));
        let metadata = ep
            .metadata
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_default());
        let stored_content = self.enc(&ep.content);
        sqlx::query(
            "INSERT INTO episodes (id, session_id, role, content, metadata, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&ep.id)
        .bind(&ep.session_id)
        .bind(ep.role.as_str())
        .bind(&stored_content)
        .bind(metadata)
        .bind(ep.created_at)
        .bind(ep.expires_at)
        .execute(&self.pool)
        .await?;
        Ok(ep)
    }

    pub async fn recent(&self, session_id: &str, limit: i64) -> Result<Vec<Episode>> {
        self.recent_offset(session_id, limit, 0).await
    }

    pub async fn recent_offset(
        &self,
        session_id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Episode>> {
        let rows = sqlx::query_as::<_, EpisodeRow>(
            "SELECT id, session_id, role, content, metadata, created_at, expires_at
             FROM episodes
             WHERE session_id = ?1
             ORDER BY created_at DESC
             LIMIT ?2 OFFSET ?3",
        )
        .bind(session_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .rev()
            .map(|r| self.decrypt_episode(r))
            .collect())
    }

    pub async fn count(&self, session_id: &str) -> Result<i64> {
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM episodes WHERE session_id = ?1")
            .bind(session_id)
            .fetch_one(&self.pool)
            .await?;
        Ok(row.0)
    }

    pub async fn expired(&self) -> Result<Vec<Episode>> {
        self.expired_batch(10_000).await
    }

    /// Expired episodes awaiting distillation, fewest attempts first.
    ///
    /// The ordering matters once undistilled episodes survive a cycle: ordering by
    /// `created_at` alone would hand the synthesizer the same permanently-unextractable
    /// backlog every time and never reach today's episodes.
    pub async fn expired_batch(&self, limit: i64) -> Result<Vec<Episode>> {
        self.expired_batch_capped(limit, 0).await
    }

    /// Como [`expired_batch`](Self::expired_batch), dejando fuera los episodios con los
    /// que el modelo ya falló `max_attempts` veces (0 = sin tope). No había tope: un
    /// episodio que el modelo no sabía leer se le volvía a dar cada hora para siempre.
    /// Apartado no es borrado: el episodio sigue en la base, solo deja de gastar GPU.
    pub async fn expired_batch_capped(
        &self,
        limit: i64,
        max_attempts: i64,
    ) -> Result<Vec<Episode>> {
        let now = Utc::now();
        let rows = sqlx::query_as::<_, EpisodeRow>(
            "SELECT id, session_id, role, content, metadata, created_at, expires_at
             FROM episodes WHERE expires_at IS NOT NULL AND expires_at < ?1
               AND (?3 <= 0 OR consolidation_attempts < ?3)
             ORDER BY consolidation_attempts ASC, created_at ASC LIMIT ?2",
        )
        .bind(now)
        .bind(limit)
        .bind(max_attempts)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_episode(r)).collect())
    }

    /// Archiva estos episodios: ya destilados, dejan de caducar y se quedan para siempre.
    ///
    /// Antes se borraban aquí. Pero un hecho es un resumen, y resumir pierde: el matiz, el
    /// porqué de una decisión, lo que el sintetizador no supo ver. Mnemos guarda la
    /// conversación original y el resumen al lado, como un diario y su índice. Sin
    /// `expires_at`, el episodio queda fuera de la consolidación y de `purge_expired`;
    /// solo un borrado explícito del usuario (`sessions().delete`) lo elimina.
    pub async fn archive_ids(&self, ids: &[String]) -> Result<u64> {
        let now = Utc::now();
        let mut archived = 0u64;
        // Por trozos, para no pasar el límite de parámetros de SQLite, que
        // `consolidation_batch` puede superar.
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "UPDATE episodes SET expires_at = NULL, distilled_at = ?
                 WHERE id IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql).bind(now);
            for id in chunk {
                q = q.bind(id);
            }
            archived += q.execute(&self.pool).await?.rows_affected();
        }
        Ok(archived)
    }

    /// Episodios ya destilados y archivados.
    pub async fn archived_count(&self) -> Result<i64> {
        let (n,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM episodes WHERE distilled_at IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        Ok(n)
    }

    /// Record that these episodes were run through the synthesizer and yielded nothing.
    pub async fn mark_attempted(&self, ids: &[String]) -> Result<()> {
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "UPDATE episodes SET consolidation_attempts = consolidation_attempts + 1
                 WHERE id IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql);
            for id in chunk {
                q = q.bind(id);
            }
            q.execute(&self.pool).await?;
        }
        Ok(())
    }

    /// Expired episodes still waiting to be distilled — the backlog the consolidator
    /// refuses to throw away.
    pub async fn undistilled_count(&self) -> Result<i64> {
        let now = Utc::now();
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM episodes WHERE expires_at IS NOT NULL AND expires_at < ?1",
        )
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Episodios apartados por haber agotado los intentos de destilado.
    pub async fn parked_count(&self, max_attempts: i64) -> Result<i64> {
        if max_attempts <= 0 {
            return Ok(0);
        }
        let (n,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM episodes
             WHERE expires_at IS NOT NULL AND consolidation_attempts >= ?1",
        )
        .bind(max_attempts)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Devuelve a la cola los episodios apartados: el siguiente ciclo los reintenta.
    pub async fn retry_parked(&self) -> Result<u64> {
        let r = sqlx::query(
            "UPDATE episodes SET consolidation_attempts = 0
             WHERE expires_at IS NOT NULL AND consolidation_attempts > 0",
        )
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected())
    }

    /// Ya no borra nada; se conserva para no romper a quien lo llama.
    ///
    /// Borraba todo episodio caducado, y «caducado» es justo lo que **espera** destilado:
    /// lo ya destilado se archiva sin caducidad. Con el modelo caído unos días, un
    /// `memory_prune` de cualquier agente se llevaba todas las conversaciones pendientes,
    /// sin copia ni confirmación. Una conversación solo se borra con un borrado explícito
    /// de su sesión (`sessions().delete`).
    pub async fn purge_expired(&self) -> Result<u64> {
        Ok(0)
    }
}

#[derive(sqlx::FromRow)]
struct EpisodeRow {
    id: String,
    session_id: String,
    role: String,
    content: String,
    metadata: Option<String>,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
}

impl From<EpisodeRow> for Episode {
    fn from(r: EpisodeRow) -> Self {
        Self {
            id: r.id,
            session_id: r.session_id,
            role: Role::parse_role(&r.role).unwrap_or(Role::User),
            content: r.content, // caller decrypts via decrypt_episode
            metadata: r.metadata.and_then(|m| serde_json::from_str(&m).ok()),
            created_at: r.created_at,
            expires_at: r.expires_at,
        }
    }
}
