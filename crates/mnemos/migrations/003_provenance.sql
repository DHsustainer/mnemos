-- Provenance + dedup indexes.
-- Note: ALTER TABLE ADD COLUMN IF NOT EXISTS requires SQLite 3.37+.
-- Column addition is handled in Rust code (store.rs: apply_provenance_migration).

-- Facts: UNIQUE(subject, predicate) for dedup — one fact per semantic slot.
-- Existing rows may have duplicate (subject, predicate) pairs from the Go engine;
-- those are cleaned up by apply_provenance_migration before this index is created.
CREATE UNIQUE INDEX IF NOT EXISTS idx_facts_subj_pred ON facts(subject, predicate);

-- Core memories: partial unique index on content_hash (rows without hash are exempt).
CREATE UNIQUE INDEX IF NOT EXISTS idx_core_content_hash
    ON core_memories(content_hash) WHERE content_hash IS NOT NULL;
