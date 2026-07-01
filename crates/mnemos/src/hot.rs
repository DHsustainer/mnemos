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

    pub async fn expired_batch(&self, limit: i64) -> Result<Vec<Episode>> {
        let now = Utc::now();
        let rows = sqlx::query_as::<_, EpisodeRow>(
            "SELECT id, session_id, role, content, metadata, created_at, expires_at
             FROM episodes WHERE expires_at IS NOT NULL AND expires_at < ?1
             ORDER BY created_at ASC LIMIT ?2",
        )
        .bind(now)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_episode(r)).collect())
    }

    pub async fn purge_expired(&self) -> Result<u64> {
        let now = Utc::now();
        let r =
            sqlx::query("DELETE FROM episodes WHERE expires_at IS NOT NULL AND expires_at < ?1")
                .bind(now)
                .execute(&self.pool)
                .await?;
        Ok(r.rows_affected())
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
