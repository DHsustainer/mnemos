use crate::error::Result;
use crate::types::{CoreMemory, Identity, UserProfile};
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use uuid::Uuid;

#[derive(Clone)]
pub struct ColdStore {
    pool: SqlitePool,
}

impl ColdStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn put_core(&self, category: &str, content: &str, importance: f32) -> Result<CoreMemory> {
        let now = Utc::now();
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO core_memories (id, category, content, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&id)
        .bind(category)
        .bind(content)
        .bind(importance)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(CoreMemory {
            id,
            category: category.into(),
            content: content.into(),
            importance,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn delete_core(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM core_memories WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_core(&self, category: Option<&str>) -> Result<Vec<CoreMemory>> {
        self.list_core_page(category, 1000, 0).await
    }

    pub async fn list_core_page(
        &self,
        category: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<CoreMemory>> {
        let rows = if let Some(c) = category {
            sqlx::query_as::<_, CoreRow>(
                "SELECT id, category, content, importance, created_at, updated_at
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
                "SELECT id, category, content, importance, created_at, updated_at
                 FROM core_memories
                 ORDER BY importance DESC, updated_at DESC
                 LIMIT ?1 OFFSET ?2",
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows.into_iter().map(Into::into).collect())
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

    /// Keyword search across `content + category`, ranked by hit count.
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
            "SELECT id, category, content, importance, created_at, updated_at
             FROM core_memories ORDER BY importance DESC, updated_at DESC LIMIT 2000",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut scored: Vec<(usize, CoreRow)> = rows
            .into_iter()
            .map(|r| {
                let hay = format!("{} {}", r.category, r.content).to_lowercase();
                let hits = lowered.iter().filter(|k| hay.contains(*k)).count();
                (hits, r)
            })
            .filter(|(h, _)| *h > 0)
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.importance.partial_cmp(&a.1.importance).unwrap_or(std::cmp::Ordering::Equal))
        });
        Ok(scored
            .into_iter()
            .take(limit.max(1) as usize)
            .map(|(_, r)| r.into())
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

    pub async fn set_user_profile(&self, user_id: &str, profile: serde_json::Value) -> Result<UserProfile> {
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
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<CoreRow> for CoreMemory {
    fn from(r: CoreRow) -> Self {
        Self {
            id: r.id,
            category: r.category,
            content: r.content,
            importance: r.importance,
            created_at: r.created_at,
            updated_at: r.updated_at,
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
