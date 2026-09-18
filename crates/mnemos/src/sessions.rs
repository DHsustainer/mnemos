//! Sessions and per-session skill activations.

use crate::error::Result;
use crate::types::{Session, SkillActivation};
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct SessionStore {
    pool: SqlitePool,
}

impl SessionStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Create or update a session label. Idempotent.
    /// Crea la sesión o la toca. **Una etiqueta ausente no borra la que había**: antes el
    /// `ON CONFLICT` asignaba `excluded.label` a secas, así que cualquier llamada sin
    /// etiqueta —`mnemos chat` las hace todas así, y los hooks de fin de turno no siempre
    /// traen directorio— dejaba la sesión sin nombre. `None` significa "no sé", no "bórrala".
    pub async fn upsert(&self, id: &str, label: Option<&str>) -> Result<Session> {
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO sessions (id, label, started_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET label = COALESCE(excluded.label, sessions.label)",
        )
        .bind(id)
        .bind(label)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Session {
            id: id.into(),
            label: label.map(String::from),
            started_at: now,
            ended_at: None,
            metadata: None,
        })
    }

    pub async fn list(&self) -> Result<Vec<Session>> {
        let rows = sqlx::query_as::<_, SessionRow>(
            "SELECT id, label, started_at, ended_at, metadata FROM sessions
             ORDER BY started_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub async fn get(&self, id: &str) -> Result<Option<Session>> {
        let row: Option<SessionRow> = sqlx::query_as(
            "SELECT id, label, started_at, ended_at, metadata FROM sessions WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(Into::into))
    }

    pub async fn end(&self, id: &str) -> Result<()> {
        let now = Utc::now();
        sqlx::query("UPDATE sessions SET ended_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM episodes WHERE session_id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM session_skills WHERE session_id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn activate_skill(&self, session_id: &str, skill_id: &str) -> Result<()> {
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO session_skills (session_id, skill_id, activated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, skill_id) DO NOTHING",
        )
        .bind(session_id)
        .bind(skill_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn deactivate_skill(&self, session_id: &str, skill_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM session_skills WHERE session_id = ?1 AND skill_id = ?2")
            .bind(session_id)
            .bind(skill_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn active_skills(&self, session_id: &str) -> Result<Vec<SkillActivation>> {
        let rows = sqlx::query_as::<_, SkillRow>(
            "SELECT session_id, skill_id, activated_at FROM session_skills
             WHERE session_id = ?1 ORDER BY activated_at",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| SkillActivation {
                session_id: r.session_id,
                skill_id: r.skill_id,
                activated_at: r.activated_at,
            })
            .collect())
    }
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    label: Option<String>,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    metadata: Option<String>,
}

impl From<SessionRow> for Session {
    fn from(r: SessionRow) -> Self {
        Self {
            id: r.id,
            label: r.label,
            started_at: r.started_at,
            ended_at: r.ended_at,
            metadata: r.metadata.and_then(|m| serde_json::from_str(&m).ok()),
        }
    }
}

#[derive(sqlx::FromRow)]
struct SkillRow {
    session_id: String,
    skill_id: String,
    activated_at: DateTime<Utc>,
}
