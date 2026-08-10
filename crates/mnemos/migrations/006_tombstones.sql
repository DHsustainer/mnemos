-- Lápidas — ver crates/mnemos/src/tombstone.rs.
--
-- Un borrado es información, igual que un alta. Sin registrarlo, sincronizar solo puede
-- añadir: el export dice qué existe, nunca qué dejó de existir, y lo borrado en una
-- máquina vuelve en cuanto la otra sincroniza.

CREATE TABLE IF NOT EXISTS tombstones (
    kind       TEXT NOT NULL,   -- fact | core | note | edge
    id         TEXT NOT NULL,   -- id de lo que se borró
    deleted_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (kind, id)
);

CREATE INDEX IF NOT EXISTS idx_tombstones_time ON tombstones(deleted_at);
