-- Migración 11: historia de los hechos.
--
-- Un hecho tenía un solo valor por (sujeto, predicado) y el nuevo pisaba al viejo: «usa
-- Rust» borraba «usa TypeScript» y, con él, que hubo un cambio. Y un hecho que otro
-- contradecía («k3s no corre servicios de Acme», hasta la unificación del 16 de
-- octubre) seguía sirviéndose como verdad.
--
-- Aquí va cada versión que dejó de ser verdad, con el intervalo en que lo fue. No se
-- sirve en las búsquedas normales —eso sería repartir datos caducados—, pero existe: la
-- memoria sabe qué cambió, cuándo y qué lo sustituyó. `object` se guarda igual que en
-- `facts`: cifrado si la base lo está.
CREATE TABLE IF NOT EXISTS fact_history (
    id             TEXT PRIMARY KEY,
    -- El hecho del que esto fue una versión.
    fact_id        TEXT NOT NULL,
    subject        TEXT NOT NULL,
    predicate      TEXT NOT NULL,
    object         TEXT NOT NULL,
    confidence     REAL NOT NULL,
    source_session TEXT,
    source_agent   TEXT NOT NULL DEFAULT 'unknown',
    valid_from     TEXT NOT NULL,
    valid_to       TEXT NOT NULL,
    -- 'replaced': el mismo (sujeto, predicado) pasó a otro valor.
    -- 'superseded': otro hecho lo dejó obsoleto.
    reason         TEXT NOT NULL,
    -- El hecho que lo sustituyó (para 'superseded'; en 'replaced' es el propio fact_id).
    superseded_by  TEXT
);
CREATE INDEX IF NOT EXISTS idx_fact_history_fact ON fact_history(fact_id);
CREATE INDEX IF NOT EXISTS idx_fact_history_subject ON fact_history(subject);
