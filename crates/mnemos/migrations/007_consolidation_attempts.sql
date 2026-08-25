-- Distillation bookkeeping for Hot episodes.
--
-- Until now the consolidator purged every expired episode unconditionally — even the
-- ones the synthesizer turned into nothing. An episode that yielded no fact was
-- destroyed anyway, so a cycle with no LLM configured silently ate the input:
-- `episodes_processed=1 facts_created=0 episodes_purged=1`.
--
-- The column lets the consolidator retry an episode on later cycles (once a real
-- synthesizer exists) instead of deleting undistilled material, while still bounding
-- the work per cycle: the batch is ordered by fewest attempts first, so a permanently
-- unextractable episode never starves the fresh ones.
--
-- Note: ALTER TABLE ADD COLUMN IF NOT EXISTS requires SQLite 3.37+, so the column
-- addition is handled in Rust (store.rs: apply_distillation_migration), as with 003.

CREATE INDEX IF NOT EXISTS idx_episodes_attempts
    ON episodes(consolidation_attempts, created_at);
