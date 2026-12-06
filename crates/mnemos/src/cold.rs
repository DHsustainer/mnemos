use crate::cipher::Cipher;
use crate::error::Result;
use crate::types::{CoreMemory, Identity, UserProfile};
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use uuid::Uuid;

/// Deterministic UUID from content string for dedup (UUID v5, OID namespace).
/// Always computed from plaintext — independent of encryption state.
pub(crate) fn content_hash(content: &str) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, content.as_bytes()).to_string()
}

#[derive(Clone)]
pub struct ColdStore {
    pool: SqlitePool,
    cipher: Option<Cipher>,
}

impl ColdStore {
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

    fn decrypt_core(&self, row: CoreRow) -> CoreMemory {
        let content = self.dec(row.content.clone());
        CoreMemory {
            content,
            ..row.into()
        }
    }

    /// Upsert a core memory. Dedup key is content_hash (deterministic from plaintext):
    /// writing the same text twice updates importance and provenance, not inserts a duplicate.
    pub async fn put_core(
        &self,
        category: &str,
        content: &str,
        importance: f32,
    ) -> Result<CoreMemory> {
        self.put_core_with_source(category, content, importance, None, "unknown", 1.0)
            .await
    }

    /// Reinserta una core memory **tal cual**, conservando id, fechas y procedencia.
    ///
    /// `put_core*` es para recordar algo nuevo, y por eso genera id y fechas. Importar es
    /// otra cosa: es reconstruir lo que ya existía. Cuando el import usaba `put_core`, cada
    /// `sync pull` le daba ids nuevos a las memorias de la otra máquina, así que los ids
    /// divergían para siempre entre equipos y cualquier referencia externa —una cita, un
    /// `memory_forget <id>`— dejaba de apuntar a nada.
    ///
    /// El dedup por contenido se mantiene: si ese contenido ya está, gana la fila local y
    /// solo se sube la importancia. Sin eso, importar el mismo export dos veces duplicaría.
    pub async fn import_core(&self, c: &CoreMemory) -> Result<()> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        let redacted = CoreMemory {
            content: crate::redact::redact_owned(&c.content),
            ..c.clone()
        };
        let c = &redacted;
        let hash = content_hash(&c.content);
        if let Some(existing_id) = self.find_by_content_hash(&hash).await? {
            sqlx::query(
                "UPDATE core_memories SET importance = MAX(importance, ?1), updated_at = ?2
                 WHERE id = ?3",
            )
            .bind(c.importance.clamp(0.0, 1.0))
            .bind(c.updated_at)
            .bind(&existing_id)
            .execute(&self.pool)
            .await?;
            return Ok(());
        }
        sqlx::query(
            "INSERT OR IGNORE INTO core_memories
               (id, category, content, importance, content_hash,
                source_session, source_agent, trust_level, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(&c.id)
        .bind(&c.category)
        .bind(self.enc(&c.content))
        .bind(c.importance.clamp(0.0, 1.0))
        .bind(&hash)
        .bind(&c.source_session)
        .bind(&c.source_agent)
        .bind(c.trust_level.clamp(0.0, 1.0))
        .bind(c.created_at)
        .bind(c.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn put_core_with_source(
        &self,
        category: &str,
        content: &str,
        importance: f32,
        source_session: Option<&str>,
        source_agent: &str,
        trust_level: f32,
    ) -> Result<CoreMemory> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        // El hash se calcula ya sobre lo redactado, para que la deduplicación y lo que se
        // guarda hablen del mismo texto.
        let content = &crate::redact::redact_owned(content);
        let now = Utc::now();
        // Hash is computed from PLAINTEXT so dedup is key-independent.
        let hash = content_hash(content);
        let importance = importance.clamp(0.0, 1.0);
        let trust_level = trust_level.clamp(0.0, 1.0);

        // Dedup by content_hash: if an identical-content row already exists, update metadata.
        // Content field is not re-encrypted on UPDATE (key stability assumption).
        if let Some(existing_id) = self.find_by_content_hash(&hash).await? {
            sqlx::query(
                "UPDATE core_memories
                 SET importance     = MAX(importance, ?1),
                     source_session = ?2,
                     source_agent   = ?3,
                     trust_level    = ?4,
                     updated_at     = ?5
                 WHERE id = ?6",
            )
            .bind(importance)
            .bind(source_session)
            .bind(source_agent)
            .bind(trust_level)
            .bind(now)
            .bind(&existing_id)
            .execute(&self.pool)
            .await?;
            return Ok(CoreMemory {
                id: existing_id,
                category: category.into(),
                content: content.into(),
                importance,
                created_at: now,
                updated_at: now,
                source_session: source_session.map(String::from),
                source_agent: source_agent.into(),
                trust_level,
            });
        }

        let id = Uuid::new_v4().to_string();
        let stored_content = self.enc(content);
        sqlx::query(
            "INSERT INTO core_memories
               (id, category, content, importance, content_hash,
                source_session, source_agent, trust_level, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        )
        .bind(&id)
        .bind(category)
        .bind(&stored_content)
        .bind(importance)
        .bind(&hash)
        .bind(source_session)
        .bind(source_agent)
        .bind(trust_level)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(CoreMemory {
            id,
            category: category.into(),
            content: content.into(), // return plaintext
            importance,
            created_at: now,
            updated_at: now,
            source_session: source_session.map(String::from),
            source_agent: source_agent.into(),
            trust_level,
        })
    }

    /// Id de la memoria core con este contenido, si la hay (misma clave que `put_core*`).
    pub async fn id_for_content(&self, content: &str) -> Result<Option<String>> {
        let content = crate::redact::redact_owned(content);
        self.find_by_content_hash(&content_hash(&content)).await
    }

    /// Si ya hay una memoria core con este contenido (tras redactarlo, igual que al
    /// guardar). Es la misma clave con la que `put_core*` deduplica.
    pub async fn has_content(&self, content: &str) -> Result<bool> {
        let content = crate::redact::redact_owned(content);
        Ok(self
            .find_by_content_hash(&content_hash(&content))
            .await?
            .is_some())
    }

    async fn find_by_content_hash(&self, hash: &str) -> Result<Option<String>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT id FROM core_memories WHERE content_hash = ?1")
                .bind(hash)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    pub async fn delete_core(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM core_memories WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Core memories por id — mismo motivo que `WarmStore::by_ids`: recuperar la
    /// procedencia de lo que devolvió la búsqueda semántica para poder citarla.
    pub async fn core_by_ids(&self, ids: &[String]) -> Result<Vec<CoreMemory>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (0..ids.len())
            .map(|i| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id, category, content, importance, source_session, source_agent,
                    trust_level, created_at, updated_at
             FROM core_memories WHERE id IN ({placeholders})"
        );
        let mut q = sqlx::query_as::<_, CoreRow>(&sql);
        for id in ids {
            q = q.bind(id);
        }
        Ok(q.fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| self.decrypt_core(r))
            .collect())
    }

    /// Todas las memorias core (de una categoría, o todas). Como `WarmStore::all`, cortaba
    /// en 1000 sin decirlo y el export perdía el resto. `LIMIT -1` es «sin límite» en SQLite.
    pub async fn list_core(&self, category: Option<&str>) -> Result<Vec<CoreMemory>> {
        self.list_core_page(category, -1, 0).await
    }

    pub async fn list_core_page(
        &self,
        category: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<CoreMemory>> {
        let rows = if let Some(c) = category {
            sqlx::query_as::<_, CoreRow>(
                "SELECT id, category, content, importance,
                        source_session, source_agent, trust_level, created_at, updated_at
                 FROM core_memories WHERE category = ?1
                 ORDER BY importance DESC, updated_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .bind(c)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as::<_, CoreRow>(
                "SELECT id, category, content, importance,
                        source_session, source_agent, trust_level, created_at, updated_at
                 FROM core_memories
                 ORDER BY importance DESC, updated_at DESC
                 LIMIT ?1 OFFSET ?2",
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows.into_iter().map(|r| self.decrypt_core(r)).collect())
    }

    pub async fn count_core(&self, category: Option<&str>) -> Result<i64> {
        let row: (i64,) = if let Some(c) = category {
            sqlx::query_as("SELECT COUNT(*) FROM core_memories WHERE category = ?1")
                .bind(c)
                .fetch_one(&self.pool)
                .await?
        } else {
            sqlx::query_as("SELECT COUNT(*) FROM core_memories")
                .fetch_one(&self.pool)
                .await?
        };
        Ok(row.0)
    }

    /// Keyword search across `content + category`.
    /// When encryption is active, content is decrypted in-memory before matching.
    pub async fn search_core(&self, keywords: &[String], limit: i64) -> Result<Vec<CoreMemory>> {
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
        let rows = sqlx::query_as::<_, CoreRow>(
            "SELECT id, category, content, importance,
                    source_session, source_agent, trust_level, created_at, updated_at
             FROM core_memories ORDER BY importance DESC, updated_at DESC LIMIT 2000",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut scored: Vec<(usize, CoreRow)> = rows
            .into_iter()
            .map(|r| {
                let content_dec = self.dec(r.content.clone());
                let hay = format!("{} {}", r.category, content_dec).to_lowercase();
                let hits = lowered.iter().filter(|k| hay.contains(*k)).count();
                (hits, r)
            })
            .filter(|(h, _)| *h > 0)
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0).then(
                b.1.importance
                    .partial_cmp(&a.1.importance)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        });
        Ok(scored
            .into_iter()
            .take(limit.max(1) as usize)
            .map(|(_, r)| self.decrypt_core(r))
            .collect())
    }

    pub async fn set_identity(&self, name: &str, soul: Option<&str>) -> Result<Identity> {
        let now = Utc::now();
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO identities (id, name, soul, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(name) DO UPDATE SET soul = excluded.soul, updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(name)
        .bind(soul)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Identity {
            id,
            name: name.into(),
            soul: soul.map(String::from),
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn get_identity(&self, name: &str) -> Result<Option<Identity>> {
        let row: Option<IdentityRow> = sqlx::query_as(
            "SELECT id, name, soul, created_at, updated_at FROM identities WHERE name = ?1",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    pub async fn set_user_profile(
        &self,
        user_id: &str,
        profile: serde_json::Value,
    ) -> Result<UserProfile> {
        let now = Utc::now();
        let id = Uuid::new_v4().to_string();
        let profile_str = serde_json::to_string(&profile)?;
        sqlx::query(
            "INSERT INTO user_profiles (id, user_id, profile, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id) DO UPDATE SET profile = excluded.profile, updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(user_id)
        .bind(&profile_str)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(UserProfile {
            id,
            user_id: user_id.into(),
            profile,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn get_user_profile(&self, user_id: &str) -> Result<Option<UserProfile>> {
        let row: Option<UserProfileRow> = sqlx::query_as(
            "SELECT id, user_id, profile, created_at, updated_at FROM user_profiles WHERE user_id = ?1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| UserProfile {
            id: r.id,
            user_id: r.user_id,
            profile: serde_json::from_str(&r.profile).unwrap_or(serde_json::Value::Null),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }))
    }
}

#[derive(sqlx::FromRow)]
struct CoreRow {
    id: String,
    category: String,
    content: String,
    importance: f32,
    source_session: Option<String>,
    source_agent: String,
    trust_level: f32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<CoreRow> for CoreMemory {
    fn from(r: CoreRow) -> Self {
        Self {
            id: r.id,
            category: r.category,
            content: r.content, // caller decrypts via decrypt_core
            importance: r.importance,
            created_at: r.created_at,
            updated_at: r.updated_at,
            source_session: r.source_session,
            source_agent: r.source_agent,
            trust_level: r.trust_level,
        }
    }
}

#[derive(sqlx::FromRow)]
struct IdentityRow {
    id: String,
    name: String,
    soul: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<IdentityRow> for Identity {
    fn from(r: IdentityRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            soul: r.soul,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct UserProfileRow {
    id: String,
    user_id: String,
    profile: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}
