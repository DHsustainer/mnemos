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
    ///
    /// Sobrescribir ya no es olvidar: si el objeto cambia, la versión anterior pasa a
    /// `fact_history` con el intervalo en que fue verdad (ver la migración 11). Salvo los
    /// documentos del segundo cerebro: cambian con cada guardado del fichero y su historia
    /// ya la lleva quien la lleve (git), no la memoria.
    pub async fn upsert(&self, mut f: Fact) -> Result<Fact> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        f.subject = crate::redact::redact_owned(&f.subject);
        f.predicate = crate::redact::redact_owned(&f.predicate);
        f.object = crate::redact::redact_owned(&f.object);
        if !f.subject.starts_with(crate::graph::DOCUMENT_PREFIX) {
            self.archive_if_changed(&f.subject, &f.predicate, &f.object)
                .await?;
        }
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
                created_at, updated_at, base_confidence)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?5)
             ON CONFLICT(subject, predicate) DO UPDATE SET
               object          = excluded.object,
               confidence      = excluded.confidence,
               base_confidence = excluded.confidence,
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

    /// Si `(subject, predicate)` ya existe con otro objeto, guarda esa versión en la
    /// historia como `replaced`. Devuelve si archivó algo.
    async fn archive_if_changed(
        &self,
        subject: &str,
        predicate: &str,
        object: &str,
    ) -> Result<bool> {
        let current: Option<(String, String)> =
            sqlx::query_as("SELECT id, object FROM facts WHERE subject = ?1 AND predicate = ?2")
                .bind(subject)
                .bind(predicate)
                .fetch_optional(&self.pool)
                .await?;
        let Some((id, stored)) = current else {
            return Ok(false);
        };
        if self.dec(stored) == object {
            return Ok(false);
        }
        self.copy_to_history(&id, "replaced", Some(&id)).await?;
        Ok(true)
    }

    /// Copia la fila vigente de `id` a la historia, cerrada ahora. El objeto se copia tal
    /// como está guardado, así que sigue cifrado si la base lo está.
    async fn copy_to_history(&self, id: &str, reason: &str, by: Option<&str>) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        Self::copy_to_history_on(&mut conn, id, reason, by).await
    }

    /// Como [`copy_to_history`](Self::copy_to_history) pero sobre una conexión dada, para
    /// que copiar a la historia y quitar de los vigentes puedan ir en una transacción.
    async fn copy_to_history_on(
        conn: &mut sqlx::SqliteConnection,
        id: &str,
        reason: &str,
        by: Option<&str>,
    ) -> Result<()> {
        // Empezó a valer al crearse, o cuando se cerró su versión anterior.
        let (since,): (Option<DateTime<Utc>>,) =
            sqlx::query_as("SELECT MAX(valid_to) FROM fact_history WHERE fact_id = ?1")
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
        sqlx::query(
            "INSERT INTO fact_history
               (id, fact_id, subject, predicate, object, confidence, source_session,
                source_agent, valid_from, valid_to, reason, superseded_by,
                source_episodes, trust_level)
             SELECT ?1, id, subject, predicate, object, confidence, source_session,
                    source_agent, COALESCE(?2, created_at), ?3, ?4, ?5,
                    source_episodes, trust_level
             FROM facts WHERE id = ?6",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(since)
        .bind(Utc::now())
        .bind(reason)
        .bind(by)
        .bind(id)
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    /// `old_id` dejó de ser verdad porque `by_id` lo contradice: pasa a la historia como
    /// `superseded` y sale de los hechos vigentes. Devuelve el hecho cerrado, o `None` si
    /// ya no existía.
    pub async fn supersede(&self, old_id: &str, by_id: &str) -> Result<Option<Fact>> {
        let Some(old) = self.get(old_id).await? else {
            return Ok(None);
        };
        // Copiar y quitar van juntos: un corte entre los dos dejaba el hecho a la vez en
        // la historia y vigente.
        let mut tx = self.pool.begin().await?;
        Self::copy_to_history_on(&mut tx, old_id, "superseded", Some(by_id)).await?;
        sqlx::query("DELETE FROM facts WHERE id = ?1")
            .bind(old_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(old))
    }

    /// Saca `id` de los hechos vigentes y lo deja en la historia con motivo `reason`.
    /// Devuelve el hecho retirado, o `None` si ya no existía.
    pub async fn retire(&self, id: &str, reason: &str) -> Result<Option<Fact>> {
        let Some(old) = self.get(id).await? else {
            return Ok(None);
        };
        let mut tx = self.pool.begin().await?;
        Self::copy_to_history_on(&mut tx, id, reason, None).await?;
        sqlx::query("DELETE FROM facts WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(old))
    }

    /// Reescribe el predicado y el objeto de `id` sin cambiarle el id: la versión anterior
    /// queda en la historia con motivo `reason`. `None` si ya no existía. Quien llama
    /// comprueba antes que `(sujeto, predicado nuevo)` está libre.
    pub async fn rewrite(
        &self,
        id: &str,
        predicate: &str,
        object: &str,
        reason: &str,
    ) -> Result<Option<Fact>> {
        let Some(mut fact) = self.get(id).await? else {
            return Ok(None);
        };
        let mut tx = self.pool.begin().await?;
        Self::copy_to_history_on(&mut tx, id, reason, Some(id)).await?;
        // `updated_at` no se toca: el hecho no es más reciente por estar mejor escrito, y
        // el decaimiento lo trataría como recién confirmado.
        sqlx::query("UPDATE facts SET predicate = ?2, object = ?3 WHERE id = ?1")
            .bind(id)
            .bind(predicate)
            .bind(self.enc(object))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        fact.predicate = predicate.to_string();
        fact.object = object.to_string();
        Ok(Some(fact))
    }

    /// Si hay un hecho vigente con exactamente ese sujeto y predicado.
    pub async fn key_taken(&self, subject: &str, predicate: &str) -> Result<bool> {
        let n: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM facts WHERE subject = ?1 AND predicate = ?2")
                .bind(subject)
                .bind(predicate)
                .fetch_one(&self.pool)
                .await?;
        Ok(n > 0)
    }

    /// Hechos vigentes que salieron de destilar el documento `source` (`file://<ruta>`).
    /// No incluye el propio documento.
    pub async fn distilled_from(&self, source: &str) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts
             WHERE source_session = ?1 AND source_agent = 'second-brain'
               AND subject NOT LIKE 'file://%'",
        )
        .bind(source)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    /// Documentos indexados cuya ruta contiene `needle`, los más recientes primero.
    pub async fn documents_matching(&self, needle: &str, limit: i64) -> Result<Vec<Fact>> {
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts
             WHERE subject LIKE 'file://%' AND instr(subject, ?1) > 0
             ORDER BY updated_at DESC LIMIT ?2",
        )
        .bind(needle)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    /// Versiones pasadas, de la más reciente a la más antigua. Con `subject`, solo las de
    /// sujetos que lo contengan (sin distinguir mayúsculas).
    pub async fn history(&self, subject: Option<&str>, limit: i64) -> Result<Vec<HistoricFact>> {
        let rows = sqlx::query_as::<_, HistoricFact>(
            "SELECT id, fact_id, subject, predicate, object, confidence, source_session,
                    source_agent, valid_from, valid_to, reason, superseded_by
             FROM fact_history
             WHERE ?1 IS NULL OR lower(subject) LIKE '%' || lower(?1) || '%'
             ORDER BY valid_to DESC LIMIT ?2",
        )
        .bind(subject)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|mut h| {
                h.object = self.dec(h.object);
                h
            })
            .collect())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM facts WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get(&self, id: &str) -> Result<Option<Fact>> {
        let row = sqlx::query_as::<_, FactRow>(
            "SELECT id, subject, predicate, object, confidence, source_episodes,
                    source_session, source_agent, trust_level, needs_review,
                    created_at, updated_at
             FROM facts WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| self.decrypt_fact(r)))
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

    /// Todos los hechos, más recientes primero. **Todos**: antes era `page(1000, 0)` y el
    /// nombre mentía; el export, el sync y el grafo perdían en silencio lo que pasara de
    /// mil. Quien quiera una página, que pida `page`.
    pub async fn all(&self) -> Result<Vec<Fact>> {
        self.page(-1, 0).await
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

    /// Búsqueda por palabras sobre sujeto + predicado + objeto.
    ///
    /// Sin cifrado usa el índice de texto completo (`facts_fts`, ranking BM25), que ve
    /// todos los hechos. Con cifrado el objeto no está en el índice —guardaría el texto
    /// en claro—, así que se descifra en memoria y se cuenta coincidencias sobre los
    /// 5 000 hechos más recientes, como antes.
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
        if self.cipher.is_none() {
            match self.search_indexed(&lowered, limit).await {
                Ok(found) => return Ok(found),
                // Un índice roto no puede dejar a nadie sin búsqueda: se avisa y se
                // recorre la tabla.
                Err(e) => {
                    tracing::warn!("búsqueda: el índice de texto falló ({e}); recorro la tabla")
                }
            }
        }
        self.search_scanning(&lowered, limit).await
    }

    /// Consulta el índice de texto completo. Las palabras se unen con OR y BM25 ordena:
    /// una palabra rara pesa más que una común, y un hecho corto que la contiene más que
    /// un documento largo que la menciona de pasada. El sujeto pesa más que el resto
    /// porque es de lo que trata el hecho.
    async fn search_indexed(&self, lowered: &[String], limit: i64) -> Result<Vec<Fact>> {
        let Some(expr) = match_expression(lowered) else {
            return Ok(Vec::new());
        };
        // Hechos y documentos en una sola lista. Se probó a ordenarlos por separado
        // —BM25 penaliza al documento largo frente al hecho de una línea— y fue peor:
        // en el examen los documentos pasaron de 2 respuestas a 0.
        let rows = sqlx::query_as::<_, FactRow>(
            "SELECT f.id, f.subject, f.predicate, f.object, f.confidence, f.source_episodes,
                    f.source_session, f.source_agent, f.trust_level, f.needs_review,
                    f.created_at, f.updated_at
             FROM facts_fts JOIN facts f ON f.id = facts_fts.id
             WHERE facts_fts MATCH ?1
             ORDER BY bm25(facts_fts, 0.0, ?2, ?3, ?4)
             LIMIT ?5",
        )
        .bind(expr)
        .bind(FTS_WEIGHT_SUBJECT)
        .bind(FTS_WEIGHT_PREDICATE)
        .bind(FTS_WEIGHT_OBJECT)
        .bind(limit.max(1))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_fact(r)).collect())
    }

    /// Recorre los hechos más recientes contando coincidencias. Es el camino con cifrado.
    async fn search_scanning(&self, lowered: &[String], limit: i64) -> Result<Vec<Fact>> {
        // Solo los 5 000 más recientes: con más hechos que eso, los antiguos no se
        // encuentran por palabras (sí por significado). Quitar el tope se probó y
        // **empeoró** el examen de memoria (de 7/16 a 5/16): contar coincidencias no
        // distingue una palabra rara de una común, así que más candidatos son más ruido.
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

/// Pesos BM25 por columna del índice de texto.
const FTS_WEIGHT_SUBJECT: f64 = 3.0;
const FTS_WEIGHT_PREDICATE: f64 = 1.0;
const FTS_WEIGHT_OBJECT: f64 = 1.0;

/// Expresión `MATCH` para unas palabras: cada una entre comillas —así ningún carácter
/// se interpreta como sintaxis de FTS5— y unidas con OR. Las de cuatro letras o más
/// buscan por prefijo, para que «servicio» encuentre «servicios».
fn match_expression(lowered: &[String]) -> Option<String> {
    let terms: Vec<String> = lowered
        .iter()
        .map(|k| k.replace('"', ""))
        .filter(|k| !k.is_empty())
        .map(|k| {
            if k.chars().count() >= 4 {
                format!("\"{k}\"*")
            } else {
                format!("\"{k}\"")
            }
        })
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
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
    base_confidence: Option<f32>,
    updated_at: DateTime<Utc>,
    needs_review: bool,
}

/// Confianza que le corresponde a un hecho reforzado por última vez hace `days` días con
/// confianza `base`. Función pura del origen: aplicarla dos veces da lo mismo que una.
fn decayed(base: f32, days: f32, half_life_days: f32) -> f32 {
    base * 0.5_f32.powf(days.max(0.0) / half_life_days)
}

impl WarmStore {
    /// Apply exponential confidence decay to all warm facts.
    ///
    /// La confianza vigente es `base_confidence × 0.5^(días desde updated_at / vida media)`.
    /// Se calcula siempre desde la base —la confianza con la que el hecho se reforzó por
    /// última vez—, nunca desde la confianza ya rebajada.
    ///
    /// Antes se multiplicaba la confianza **ya decaída** por el factor de todos los días
    /// desde `updated_at`, y `updated_at` no se movía: cada pasada volvía a cobrar el
    /// pasado entero. El exponente crecía como n(n+1)/2 y un hecho de confianza 1.0 caía
    /// por debajo de 0.05 en ~16 días, no en los ~130 que promete una vida media de 30.
    /// En una instalación real, el 66 % de los hechos acabó por debajo de 0.01.
    ///
    /// Lo que cae por debajo de `min_confidence` **no se borra**: pasa a `fact_history`
    /// con motivo `decayed`, de donde se puede leer y restaurar. Los documentos del segundo
    /// cerebro no decaen: un fichero que sigue en disco dice hoy lo mismo que ayer.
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
            "SELECT id, confidence, base_confidence, updated_at, needs_review
             FROM facts WHERE subject NOT LIKE 'file://%'",
        )
        .fetch_all(&self.pool)
        .await?;

        let now = chrono::Utc::now();
        let mut report = DecayReport::default();

        for row in rows {
            let days = (now - row.updated_at).num_seconds() as f32 / 86_400.0;
            // Una fila anterior a `base_confidence` no dice con qué confianza nació. Se
            // toma la base que, con esta fórmula, da la confianza que tiene hoy: así el
            // cambio de fórmula no le cobra el pasado otra vez ni le inventa una subida.
            let base = match row.base_confidence {
                Some(b) => b,
                None => {
                    // Puede pasar de 1.0: es un ancla para la curva, no una confianza que
                    // se enseñe. Recortarla a 1.0 le bajaría la confianza a la fila hoy.
                    let b = row.confidence / decayed(1.0, days, half_life_days);
                    let b = if b.is_finite() { b } else { row.confidence };
                    if !dry_run {
                        sqlx::query("UPDATE facts SET base_confidence = ?1 WHERE id = ?2")
                            .bind(b)
                            .bind(&row.id)
                            .execute(&self.pool)
                            .await?;
                    }
                    b
                }
            };
            // Skip facts reinforced in the last day — too fresh to decay meaningfully
            if days < 1.0 {
                continue;
            }
            let new_conf = decayed(base, days, half_life_days);

            if new_conf < min_confidence {
                if !dry_run {
                    let mut tx = self.pool.begin().await?;
                    Self::copy_to_history_on(&mut tx, &row.id, "decayed", None).await?;
                    sqlx::query("DELETE FROM facts WHERE id = ?1")
                        .bind(&row.id)
                        .execute(&mut *tx)
                        .await?;
                    tx.commit().await?;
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

/// Confianza con la que nace un hecho destilado: el modelo da entre 0.9 y 1.0 a casi
/// todo lo que extrae (media 1.0 y mínimo 0.9 en 132 hechos de un día real).
pub const REPAIR_BASE: f32 = 0.9;

/// Por debajo de esta base, un hecho no pudo nacer así: lo dejó ahí el decaimiento
/// compuesto. El modelo casi nunca da menos de 0.5 a algo que decide guardar.
const REPAIR_FLOOR: f32 = 0.5;

/// Valores de una fila antes de reparar su confianza, para poder deshacerlo.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PreviousConfidence {
    pub id: String,
    pub confidence: f32,
    pub base_confidence: Option<f32>,
    pub needs_review: bool,
}

/// Resultado de [`WarmStore::repair_confidence`].
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ConfidenceRepair {
    /// Documentos devueltos a confianza 1.0.
    pub documents: usize,
    /// Hechos cuya confianza se recalculó desde [`REPAIR_BASE`].
    pub facts: usize,
    /// Marcas «revisar» retiradas porque solo las había puesto el decaimiento roto.
    pub review_cleared: usize,
    /// Lo que había antes en cada fila tocada.
    #[serde(skip)]
    pub previous: Vec<PreviousConfidence>,
}

#[derive(sqlx::FromRow)]
struct RepairRow {
    id: String,
    document: bool,
    confidence: f32,
    base_confidence: Option<f32>,
    updated_at: DateTime<Utc>,
    needs_review: bool,
    contested: bool,
}

impl WarmStore {
    /// Repara la confianza que destruyó el decaimiento compuesto (ver [`Self::decay`]).
    ///
    /// La confianza original no está guardada en ningún sitio, así que esto es una
    /// **estimación**, no una restauración:
    ///
    /// - Un documento del segundo cerebro siempre se escribe con 1.0 y no decae: vuelve
    ///   a 1.0.
    /// - Un hecho cuya confianza está por debajo de lo que daría hoy una base de 0.5 no
    ///   pudo nacer así. Se le pone la base con la que nacen los hechos (0.9) y la
    ///   confianza que le corresponde por su antigüedad.
    /// - Lo demás no se toca, y por eso repetirlo no cambia nada.
    ///
    /// La marca «revisar» se retira de lo reparado que vuelve a quedar por encima de
    /// `review_threshold`, salvo si hay una contradicción propuesta pendiente: esa marca
    /// la puso el juez, no el decaimiento.
    pub async fn repair_confidence(
        &self,
        half_life_days: f32,
        review_threshold: f32,
        dry_run: bool,
    ) -> Result<ConfidenceRepair> {
        let rows = sqlx::query_as::<_, RepairRow>(
            "SELECT id, subject LIKE 'file://%' AS document, confidence, base_confidence,
                    updated_at, needs_review,
                    EXISTS (SELECT 1 FROM supersession_suggestions s WHERE s.old_id = facts.id)
                      AS contested
             FROM facts",
        )
        .fetch_all(&self.pool)
        .await?;
        let now = Utc::now();
        let mut report = ConfidenceRepair::default();
        let mut tx = self.pool.begin().await?;
        for row in rows {
            let factor = if half_life_days > 0.0 {
                let days = (now - row.updated_at).num_seconds() as f32 / 86_400.0;
                decayed(1.0, days, half_life_days)
            } else {
                1.0
            };
            let (base, confidence) = if row.document {
                if row.confidence >= 0.999 {
                    continue;
                }
                (1.0, 1.0)
            } else {
                if row.confidence >= REPAIR_FLOOR * factor {
                    continue;
                }
                (REPAIR_BASE, REPAIR_BASE * factor)
            };
            let clear_review = row.needs_review && !row.contested && confidence >= review_threshold;
            if row.document {
                report.documents += 1;
            } else {
                report.facts += 1;
            }
            report.review_cleared += usize::from(clear_review);
            report.previous.push(PreviousConfidence {
                id: row.id.clone(),
                confidence: row.confidence,
                base_confidence: row.base_confidence,
                needs_review: row.needs_review,
            });
            if !dry_run {
                sqlx::query(
                    "UPDATE facts SET confidence = ?1, base_confidence = ?2, needs_review = ?3
                     WHERE id = ?4",
                )
                .bind(confidence)
                .bind(base)
                .bind(row.needs_review && !clear_review)
                .bind(&row.id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(report)
    }

    /// Deshace una reparación: devuelve a cada fila lo que tenía.
    pub async fn restore_confidence(&self, previous: &[PreviousConfidence]) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let mut restored = 0;
        for p in previous {
            restored += sqlx::query(
                "UPDATE facts SET confidence = ?1, base_confidence = ?2, needs_review = ?3
                 WHERE id = ?4",
            )
            .bind(p.confidence)
            .bind(p.base_confidence)
            .bind(p.needs_review)
            .bind(&p.id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        tx.commit().await?;
        Ok(restored)
    }
}

/// Una versión de un hecho que dejó de ser verdad (ver la migración 11).
#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize, serde::Deserialize)]
pub struct HistoricFact {
    pub id: String,
    pub fact_id: String,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    pub confidence: f32,
    pub source_session: Option<String>,
    pub source_agent: String,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    /// `replaced` (mismo sujeto y predicado, otro valor) o `superseded` (otro hecho lo
    /// dejó obsoleto).
    pub reason: String,
    pub superseded_by: Option<String>,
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
