//! Brain graph store — notes, connections, tasks.
//! Lives in the same SQLite pool as the 3-layer memory.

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
}

impl BrainStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn create_note(&self, title: &str, content: &str, tags: Vec<String>) -> Result<Note> {
        let id = Uuid::new_v4().to_string();
        let tags_json = serde_json::to_string(&tags)?;
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO brain_notes (id, title, content, tags, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        )
        .bind(&id)
        .bind(title)
        .bind(content)
        .bind(&tags_json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Note { id, title: title.into(), content: content.into(), tags, created_at: now, updated_at: now })
    }

    pub async fn update_note(
        &self,
        id: &str,
        title: Option<&str>,
        content: Option<&str>,
        tags: Option<Vec<String>>,
    ) -> Result<Option<Note>> {
        let existing = self.get_note(id).await?;
        let Some(mut note) = existing else { return Ok(None) };
        if let Some(t) = title { note.title = t.into(); }
        if let Some(c) = content { note.content = c.into(); }
        if let Some(tg) = tags { note.tags = tg; }
        note.updated_at = Utc::now();
        let tags_json = serde_json::to_string(&note.tags)?;
        sqlx::query(
            "UPDATE brain_notes SET title=?1, content=?2, tags=?3, updated_at=?4 WHERE id=?5",
        )
        .bind(&note.title)
        .bind(&note.content)
        .bind(&tags_json)
        .bind(note.updated_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(Some(note))
    }

    pub async fn get_note(&self, id: &str) -> Result<Option<Note>> {
        let row = sqlx::query_as::<_, NoteRow>(
            "SELECT id, title, content, tags, created_at, updated_at FROM brain_notes WHERE id=?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(NoteRow::into))
    }

    pub async fn search_notes(&self, query: &str, limit: i64) -> Result<Vec<Note>> {
        let q = query.to_lowercase();
        let rows = sqlx::query_as::<_, NoteRow>(
            "SELECT id, title, content, tags, created_at, updated_at FROM brain_notes ORDER BY updated_at DESC LIMIT 2000",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut scored: Vec<(usize, NoteRow)> = rows
            .into_iter()
            .map(|r| {
                let hay = format!("{} {} {}", r.title, r.content, r.tags).to_lowercase();
                let hits = q.split_whitespace().filter(|w| hay.contains(w)).count();
                (hits, r)
            })
            .filter(|(h, _)| *h > 0)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(scored.into_iter().take(limit.max(1) as usize).map(|(_, r)| r.into()).collect())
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
        Ok(Edge { id, from_id: from_id.into(), to_id: to_id.into(), relation: relation.into(), created_at: now })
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
        Ok(rows.into_iter().map(NoteRow::into).collect())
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
        let Some(mut t): Option<Task> = row.map(TaskRow::into) else { return Ok(None) };
        if let Some(v) = title { t.title = v.into(); }
        if let Some(v) = status { t.status = v.into(); }
        if let Some(v) = priority { t.priority = v; }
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
        Ok(rows.into_iter().map(NoteRow::into).collect())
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

impl From<NoteRow> for Note {
    fn from(r: NoteRow) -> Self {
        let tags = serde_json::from_str(&r.tags).unwrap_or_default();
        Self { id: r.id, title: r.title, content: r.content, tags, created_at: r.created_at, updated_at: r.updated_at }
    }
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
        Self { id: r.id, from_id: r.from_id, to_id: r.to_id, relation: r.relation, created_at: r.created_at }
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
