//! Brain graph store — notes, connections, tasks.
//! Lives in the same SQLite pool as the 3-layer memory.

use crate::cipher::Cipher;
use crate::error::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub relation: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub priority: i64,
    pub note_id: Option<String>,
    pub due_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphResult {
    pub root: Option<Note>,
    pub nodes: Vec<Note>,
    pub edges: Vec<Edge>,
}

#[derive(Clone)]
pub struct BrainStore {
    pool: SqlitePool,
    cipher: Option<Cipher>,
}

impl BrainStore {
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

    fn decrypt_note(&self, row: NoteRow) -> Note {
        let tags = serde_json::from_str(&row.tags).unwrap_or_default();
        Note {
            id: row.id,
            title: row.title,
            content: self.dec(row.content),
            tags,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }

    pub async fn create_note(&self, title: &str, content: &str, tags: Vec<String>) -> Result<Note> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        let title = &crate::redact::redact_owned(title);
        let content = &crate::redact::redact_owned(content);
        let id = Uuid::new_v4().to_string();
        let tags_json = serde_json::to_string(&tags)?;
        let now = Utc::now();
        let stored_content = self.enc(content);
        sqlx::query(
            "INSERT INTO brain_notes (id, title, content, tags, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        )
        .bind(&id)
        .bind(title)
        .bind(&stored_content)
        .bind(&tags_json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Note {
            id,
            title: title.into(),
            content: content.into(),
            tags,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn update_note(
        &self,
        id: &str,
        title: Option<&str>,
        content: Option<&str>,
        tags: Option<Vec<String>>,
    ) -> Result<Option<Note>> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        let title = title.map(crate::redact::redact_owned);
        let title = title.as_deref();
        let content = content.map(crate::redact::redact_owned);
        let content = content.as_deref();
        let existing = self.get_note(id).await?; // decrypted
        let Some(mut note) = existing else {
            return Ok(None);
        };
        if let Some(t) = title {
            note.title = t.into();
        }
        if let Some(c) = content {
            note.content = c.into();
        } // plaintext from caller
        if let Some(tg) = tags {
            note.tags = tg;
        }
        note.updated_at = Utc::now();
        let tags_json = serde_json::to_string(&note.tags)?;
        let stored_content = self.enc(&note.content);
        sqlx::query(
            "UPDATE brain_notes SET title=?1, content=?2, tags=?3, updated_at=?4 WHERE id=?5",
        )
        .bind(&note.title)
        .bind(&stored_content)
        .bind(&tags_json)
        .bind(note.updated_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(Some(note)) // return with plaintext content
    }

    pub async fn get_note(&self, id: &str) -> Result<Option<Note>> {
        let row = sqlx::query_as::<_, NoteRow>(
            "SELECT id, title, content, tags, created_at, updated_at FROM brain_notes WHERE id=?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| self.decrypt_note(r)))
    }

    pub async fn search_notes(&self, query: &str, limit: i64) -> Result<Vec<Note>> {
        let q = query.to_lowercase();
        let rows = sqlx::query_as::<_, NoteRow>(
            "SELECT id, title, content, tags, created_at, updated_at FROM brain_notes ORDER BY updated_at DESC LIMIT 2000",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut scored: Vec<(usize, Note)> = rows
            .into_iter()
            .map(|r| self.decrypt_note(r))
            .map(|note| {
                let hay = format!("{} {} {:?}", note.title, note.content, note.tags).to_lowercase();
                let hits = q.split_whitespace().filter(|w| hay.contains(w)).count();
                (hits, note)
            })
            .filter(|(h, _)| *h > 0)
            .collect();
        scored.sort_by_key(|b| std::cmp::Reverse(b.0));
        Ok(scored
            .into_iter()
            .take(limit.max(1) as usize)
            .map(|(_, n)| n)
            .collect())
    }

    pub async fn connect(&self, from_id: &str, to_id: &str, relation: &str) -> Result<Edge> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO brain_edges (id, from_id, to_id, relation, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(from_id, to_id, relation) DO UPDATE SET id=id",
        )
        .bind(&id)
        .bind(from_id)
        .bind(to_id)
        .bind(relation)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Edge {
            id,
            from_id: from_id.into(),
            to_id: to_id.into(),
            relation: relation.into(),
            created_at: now,
        })
    }

    pub async fn backlinks(&self, to_id: &str) -> Result<Vec<Note>> {
        let rows = sqlx::query_as::<_, NoteRow>(
            "SELECT n.id, n.title, n.content, n.tags, n.created_at, n.updated_at
             FROM brain_notes n
             JOIN brain_edges e ON e.from_id = n.id
             WHERE e.to_id = ?1",
        )
        .bind(to_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_note(r)).collect())
    }

    pub async fn graph(&self, root_id: &str) -> Result<GraphResult> {
        let root = self.get_note(root_id).await?;
        let edges = sqlx::query_as::<_, EdgeRow>(
            "SELECT id, from_id, to_id, relation, created_at FROM brain_edges WHERE from_id=?1 OR to_id=?1",
        )
        .bind(root_id)
        .fetch_all(&self.pool)
        .await?;
        let edges: Vec<Edge> = edges.into_iter().map(EdgeRow::into).collect();

        let mut node_ids: Vec<String> = edges
            .iter()
            .flat_map(|e| [e.from_id.clone(), e.to_id.clone()])
            .filter(|id| id != root_id)
            .collect();
        node_ids.sort();
        node_ids.dedup();

        let mut nodes = Vec::new();
        for nid in &node_ids {
            if let Some(n) = self.get_note(nid).await? {
                nodes.push(n);
            }
        }
        Ok(GraphResult { root, nodes, edges })
    }

    pub async fn create_task(
        &self,
        title: &str,
        priority: i64,
        note_id: Option<&str>,
        due_at: Option<DateTime<Utc>>,
    ) -> Result<Task> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO brain_tasks (id, title, status, priority, note_id, due_at, created_at, updated_at)
             VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?6, ?6)",
        )
        .bind(&id)
        .bind(title)
        .bind(priority)
        .bind(note_id)
        .bind(due_at)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Task {
            id,
            title: title.into(),
            status: "pending".into(),
            priority,
            note_id: note_id.map(Into::into),
            due_at,
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn update_task(
        &self,
        id: &str,
        title: Option<&str>,
        status: Option<&str>,
        priority: Option<i64>,
    ) -> Result<Option<Task>> {
        let row = sqlx::query_as::<_, TaskRow>(
            "SELECT id, title, status, priority, note_id, due_at, created_at, updated_at FROM brain_tasks WHERE id=?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(mut t): Option<Task> = row.map(TaskRow::into) else {
            return Ok(None);
        };
        if let Some(v) = title {
            t.title = v.into();
        }
        if let Some(v) = status {
            t.status = v.into();
        }
        if let Some(v) = priority {
            t.priority = v;
        }
        t.updated_at = Utc::now();
        sqlx::query(
            "UPDATE brain_tasks SET title=?1, status=?2, priority=?3, updated_at=?4 WHERE id=?5",
        )
        .bind(&t.title)
        .bind(&t.status)
        .bind(t.priority)
        .bind(t.updated_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(Some(t))
    }

    /// Insert a note using its existing id (for import/sync). Skips silently if the id exists.
    pub async fn import_note(&self, mut note: Note) -> Result<()> {
        // Nada de secretos en la memoria: se redactan antes de tocar el disco (ver
        // `crate::redact`). Aquí y no en quien llama, para que ningún camino lo esquive.
        note.title = crate::redact::redact_owned(&note.title);
        note.content = crate::redact::redact_owned(&note.content);
        let tags_json = serde_json::to_string(&note.tags)?;
        let stored_content = self.enc(&note.content);
        sqlx::query(
            "INSERT OR IGNORE INTO brain_notes (id, title, content, tags, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&note.id)
        .bind(&note.title)
        .bind(&stored_content)
        .bind(&tags_json)
        .bind(note.created_at)
        .bind(note.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Insert an edge using its existing id. Skips silently if the edge exists.
    pub async fn import_edge(&self, edge: Edge) -> Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO brain_edges (id, from_id, to_id, relation, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&edge.id)
        .bind(&edge.from_id)
        .bind(&edge.to_id)
        .bind(&edge.relation)
        .bind(edge.created_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Borra una nota. Deja lápida: sin ella, la nota volvería en la siguiente
    /// sincronización desde cualquier otra máquina (ver `crate::tombstone`).
    pub async fn delete_note(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM brain_notes WHERE id=?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Note, id).await?;
        Ok(())
    }

    pub async fn list_tasks(&self, status: Option<&str>) -> Result<Vec<Task>> {
        let rows = if let Some(s) = status {
            sqlx::query_as::<_, TaskRow>(
                "SELECT id, title, status, priority, note_id, due_at, created_at, updated_at
                 FROM brain_tasks WHERE status=?1 ORDER BY priority DESC, due_at ASC",
            )
            .bind(s)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as::<_, TaskRow>(
                "SELECT id, title, status, priority, note_id, due_at, created_at, updated_at
                 FROM brain_tasks ORDER BY priority DESC, due_at ASC",
            )
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows.into_iter().map(TaskRow::into).collect())
    }

    pub async fn count_notes(&self) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM brain_notes")
            .fetch_one(&self.pool)
            .await?;
        Ok(n)
    }

    pub async fn all_notes(&self) -> Result<Vec<Note>> {
        let rows = sqlx::query_as::<_, NoteRow>(
            "SELECT id, title, content, tags, created_at, updated_at FROM brain_notes ORDER BY updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| self.decrypt_note(r)).collect())
    }

    pub async fn delete_task(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM brain_tasks WHERE id=?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Borra una arista, con lápida por el mismo motivo que las notas.
    pub async fn delete_edge(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM brain_edges WHERE id=?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        crate::tombstone::record(&self.pool, crate::tombstone::Kind::Edge, id).await?;
        Ok(())
    }

    pub async fn all_edges(&self) -> Result<Vec<Edge>> {
        let rows = sqlx::query_as::<_, EdgeRow>(
            "SELECT id, from_id, to_id, relation, created_at FROM brain_edges",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(EdgeRow::into).collect())
    }
}

#[derive(sqlx::FromRow)]
struct NoteRow {
    id: String,
    title: String,
    content: String,
    tags: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct EdgeRow {
    id: String,
    from_id: String,
    to_id: String,
    relation: String,
    created_at: DateTime<Utc>,
}

impl From<EdgeRow> for Edge {
    fn from(r: EdgeRow) -> Self {
        Self {
            id: r.id,
            from_id: r.from_id,
            to_id: r.to_id,
            relation: r.relation,
            created_at: r.created_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct TaskRow {
    id: String,
    title: String,
    status: String,
    priority: i64,
    note_id: Option<String>,
    due_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<TaskRow> for Task {
    fn from(r: TaskRow) -> Self {
        Self {
            id: r.id,
            title: r.title,
            status: r.status,
            priority: r.priority,
            note_id: r.note_id,
            due_at: r.due_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}
