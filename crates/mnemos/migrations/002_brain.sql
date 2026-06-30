-- Mnemos brain graph: notes, edges, tasks.
-- All CREATE … IF NOT EXISTS — safe to replay.

CREATE TABLE IF NOT EXISTS brain_notes (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_brain_notes_title ON brain_notes(title);
CREATE INDEX IF NOT EXISTS idx_brain_notes_updated ON brain_notes(updated_at);

CREATE TABLE IF NOT EXISTS brain_edges (
    id TEXT PRIMARY KEY,
    from_id TEXT NOT NULL REFERENCES brain_notes(id) ON DELETE CASCADE,
    to_id   TEXT NOT NULL REFERENCES brain_notes(id) ON DELETE CASCADE,
    relation TEXT NOT NULL DEFAULT 'related',
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(from_id, to_id, relation)
);

CREATE INDEX IF NOT EXISTS idx_brain_edges_from ON brain_edges(from_id);
CREATE INDEX IF NOT EXISTS idx_brain_edges_to   ON brain_edges(to_id);

CREATE TABLE IF NOT EXISTS brain_tasks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','in_progress','done','cancelled')),
    priority INTEGER NOT NULL DEFAULT 1,
    note_id TEXT REFERENCES brain_notes(id) ON DELETE SET NULL,
    due_at TIMESTAMP,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_brain_tasks_status ON brain_tasks(status);
CREATE INDEX IF NOT EXISTS idx_brain_tasks_note   ON brain_tasks(note_id);
