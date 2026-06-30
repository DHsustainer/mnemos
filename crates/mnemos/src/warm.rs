use crate::cipher::Cipher;
use crate::error::Result;
use crate::types::Fact;
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct WarmStore {
    pool: SqlitePool,
    cipher: Option<Cipher>,
}

impl WarmStore {
    pub fn new(pool: SqlitePool, cipher: Option<Cipher>) -> Self {
        Self { pool, cipher }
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

    fn decrypt_fact(&self, row: FactRow) -> Fact {
        let mut f: Fact = row.into();
        f.object = self.dec(f.object);
        f
    }

    /// Upsert a fact. Dedup key is (subject, predicate): if a fact with the same semantic slot
    /// already exists, its object/confidence/provenance/updated_at are overwritten, not duplicated.
    pub async fn upsert(&self, f: Fact) -> Result<Fact> {
        let sources = serde_json::to_string(&f.source_episodes)?;
        let stored_object = self.enc(&f.object);
        sqlx::query(
            "INSERT INTO facts
               (id, subject, predicate, object, confidence, source_episodes,
                source_session, source_agent, trust_level, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(subject, predicate) DO UPDATE SET
               object          = excluded.object,
               confidence      = excluded.confidence,
               source_episodes = excluded.source_episodes,
               source_session  = excluded.source_session,
               source_agent    = excluded.source_agent,
               trust_level     = excluded.trust_level,
               updated_at      = excluded.updated_at",
        )
        .bind(&f.id)
        .bind(&f.subject)
        .bind(&f.predicate)
        .bind(&stored_object)
        .bind(f.confidence)
        .bind(&sources)
        .bind(&f.source_session)
        .bind(&f.source_agent)
        .bind(f.trust_level)
        .bind(f.created_at)
        .bind(f.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(f) // return with original plaintext object
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM facts WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn by_subject(&self, subject: &str) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, created_at, updated_at
             FROM facts WHERE subject = ?1 ORDER BY updated_at DESC",
        )
        .bind(subject)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    pub async fn all(&self) -> Result<Vec<Fact>> {
        self.page(1000, 0).await
    }

    pub async fn page(&self, limit: i64, offset: i64) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, created_at, updated_at
             FROM facts ORDER BY updated_at DESC LIMIT ?1 OFFSET ?2",
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    pub async fn count(&self) -> Result<i64> {
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM facts")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.0)
    }

    /// Keyword search across subject + predicate + object.
    /// When encryption is active, subject and predicate are always searchable;
    /// object content is decrypted in-memory before matching.
    pub async fn search(&self, keywords: &[String], limit: i64) -> Result<Vec<Fact>> {
        if keywords.is_empty() {
            return Ok(Vec::new());
        }
        let lowered: Vec<String> = keywords
            .iter()
            .map(|k| k.to_lowercase())
            .filter(|k| k.len() >= 2)
            .collect();
        if lowered.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, created_at, updated_at
             FROM facts ORDER BY updated_at DESC LIMIT 5000",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut scored: Vec<(usize, FactRow)> = rows
            .into_iter()
            .map(|r| {
                let obj_dec = self.dec(r.object.clone());
                let hay = format!("{} {} {}", r.subject, r.predicate, obj_dec).to_lowercase();
                let hits = lowered.iter().filter(|k| hay.contains(*k)).count();
                (hits, r)
            })
            .filter(|(h, _)| *h > 0)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(scored
            .into_iter()
            .take(limit.max(1) as usize)
            .map(|(_, r)| self.decrypt_fact(r))
            .collect())
    }
}

#[derive(sqlx::FromRow)]
struct FactRow {
    id: String,
    subject: String,
    predicate: String,
    object: String,
    confidence: f32,
    source_episodes: String,
    source_session: Option<String>,
    source_agent: String,
    trust_level: f32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<FactRow> for Fact {
    fn from(r: FactRow) -> Self {
        Self {
            id: r.id,
            subject: r.subject,
            predicate: r.predicate,
            object: r.object, // caller decrypts via decrypt_fact
            confidence: r.confidence,
            source_episodes: serde_json::from_str(&r.source_episodes).unwrap_or_default(),
            created_at: r.created_at,
            updated_at: r.updated_at,
            source_session: r.source_session,
            source_agent: r.source_agent,
            trust_level: r.trust_level,
        }
    }
}
