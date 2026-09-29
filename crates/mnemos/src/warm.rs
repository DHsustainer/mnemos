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

    #[doc(hidden)]
    pub fn pool_for_tests(&self) -> &SqlitePool {
        &self.pool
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
    pub async fn upsert(&self, mut f: Fact) -> Result<Fact> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        f.subject = crate::redact::redact_owned(&f.subject);
        f.predicate = crate::redact::redact_owned(&f.predicate);
        f.object = crate::redact::redact_owned(&f.object);
        let sources = serde_json::to_string(&f.source_episodes)?;
        let stored_object = self.enc(&f.object);
        // `RETURNING` devuelve la fila que queda de verdad: en un conflicto se conserva el
        // id (y el created_at) de la existente. Antes se devolvía el id recién generado, y
        // `maybe_embed_fact` insertaba con él un vector nuevo en vez de reemplazar el
        // anterior: cada reindexado de un fichero dejaba un huérfano de hasta 64 KB. En
        // una instalación real eran 17 051 de 19 164 vectores (el 89 % de la tabla).
        let (stored_id, stored_created): (String, DateTime<Utc>) = sqlx::query_as(
            "INSERT INTO facts
               (id, subject, predicate, object, confidence, source_episodes,
                source_session, source_agent, trust_level, needs_review,
                created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(subject, predicate) DO UPDATE SET
               object          = excluded.object,
               confidence      = excluded.confidence,
               source_episodes = excluded.source_episodes,
               source_session  = excluded.source_session,
               source_agent    = excluded.source_agent,
               trust_level     = excluded.trust_level,
               needs_review    = excluded.needs_review,
               updated_at      = excluded.updated_at
             RETURNING id, created_at",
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
        .bind(f.needs_review)
        .bind(f.created_at)
        .bind(f.updated_at)
        .fetch_one(&self.pool)
        .await?;
        f.id = stored_id;
        f.created_at = stored_created;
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
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts WHERE subject = ?1 ORDER BY updated_at DESC",
        )
        .bind(subject)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    /// Facts por id, para recuperar la procedencia de lo que devolvió la búsqueda
    /// semántica: `SemHit` solo trae id, texto y score, y sin el resto no se puede ni
    /// citar la fuente ni ponderar por confianza.
    pub async fn by_ids(&self, ids: &[String]) -> Result<Vec<Fact>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (0..ids.len())
            .map(|i| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts WHERE id IN ({placeholders})"
        );
        let mut q = sqlx::query_as::<_, FactRow>(&sql);
        for id in ids {
            q = q.bind(id);
        }
        Ok(q.fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| self.decrypt_fact(r))
            .collect())
    }

    pub async fn all(&self) -> Result<Vec<Fact>> {
        self.page(1000, 0).await
    }

    pub async fn page(&self, limit: i64, offset: i64) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts ORDER BY updated_at DESC LIMIT ?1 OFFSET ?2",
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    /// Mark a fact as reviewed: clear `needs_review` and reset confidence to 1.0
    /// so the decay cycle starts fresh.
    pub async fn confirm_fact(&self, id: &str) -> Result<()> {
        sqlx::query(
            "UPDATE facts SET needs_review = 0, confidence = 1.0, updated_at = ?1 WHERE id = ?2",
        )
        .bind(chrono::Utc::now())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Return all facts currently flagged for review.
    pub async fn needing_review(&self) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts WHERE needs_review = 1 ORDER BY updated_at ASC",
        )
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
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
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
        scored.sort_by_key(|b| std::cmp::Reverse(b.0));
        Ok(scored
            .into_iter()
            .take(limit.max(1) as usize)
            .map(|(_, r)| self.decrypt_fact(r))
            .collect())
    }
}

// ── decay ─────────────────────────────────────────────────────────────────────

/// Summary of one decay pass over the warm facts layer.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct DecayReport {
    /// Facts whose confidence was reduced but remain above the minimum threshold.
    pub facts_decayed: usize,
    /// Facts deleted because their decayed confidence dropped below the minimum.
    pub facts_pruned: usize,
    /// Facts marked for review because confidence dropped below the review threshold.
    pub facts_marked_review: usize,
}

#[derive(sqlx::FromRow)]
struct DecayRow {
    id: String,
    confidence: f32,
    updated_at: DateTime<Utc>,
    needs_review: bool,
}

impl WarmStore {
    /// Apply exponential confidence decay to all warm facts.
    ///
    /// Each fact's confidence is reduced by `0.5^(days_stale / half_life_days)`, where
    /// `days_stale` is the time since `updated_at` (the last reinforcement). Facts that
    /// decay below `min_confidence` are permanently deleted.
    ///
    /// When `dry_run = true` the same accounting is performed but no writes occur.
    /// Returns immediately (no-op) if `half_life_days <= 0`.
    pub async fn decay(
        &self,
        half_life_days: f32,
        min_confidence: f32,
        dry_run: bool,
    ) -> Result<DecayReport> {
        self.decay_with_review(half_life_days, min_confidence, 0.0, dry_run)
            .await
    }

    /// Like `decay` but also marks facts as `needs_review` when their confidence
    /// drops below `review_threshold`. Pass `review_threshold = 0.0` to disable.
    pub async fn decay_with_review(
        &self,
        half_life_days: f32,
        min_confidence: f32,
        review_threshold: f32,
        dry_run: bool,
    ) -> Result<DecayReport> {
        if half_life_days <= 0.0 {
            return Ok(DecayReport::default());
        }

        let rows = sqlx::query_as::<_, DecayRow>(
            "SELECT id, confidence, updated_at, needs_review FROM facts",
        )
        .fetch_all(&self.pool)
        .await?;

        let now = chrono::Utc::now();
        let mut report = DecayReport::default();

        for row in rows {
            let days = (now - row.updated_at).num_seconds() as f32 / 86_400.0;
            // Skip facts reinforced in the last day — too fresh to decay meaningfully
            if days < 1.0 {
                continue;
            }
            let new_conf = row.confidence * 0.5_f32.powf(days / half_life_days);

            if new_conf < min_confidence {
                if !dry_run {
                    sqlx::query("DELETE FROM facts WHERE id = ?1")
                        .bind(&row.id)
                        .execute(&self.pool)
                        .await?;
                }
                report.facts_pruned += 1;
            } else {
                let meaningful_drop = new_conf < row.confidence - 0.001;
                if meaningful_drop && !dry_run {
                    sqlx::query("UPDATE facts SET confidence = ?1 WHERE id = ?2")
                        .bind(new_conf)
                        .bind(&row.id)
                        .execute(&self.pool)
                        .await?;
                }
                if meaningful_drop {
                    report.facts_decayed += 1;
                }

                // Mark for review if confidence crossed below the threshold
                // and the fact isn't already flagged.
                if review_threshold > 0.0
                    && new_conf < review_threshold
                    && !row.needs_review
                    && !dry_run
                {
                    sqlx::query("UPDATE facts SET needs_review = 1 WHERE id = ?1")
                        .bind(&row.id)
                        .execute(&self.pool)
                        .await?;
                    report.facts_marked_review += 1;
                }
            }
        }

        Ok(report)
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
    needs_review: bool,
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
            needs_review: r.needs_review,
        }
    }
}
