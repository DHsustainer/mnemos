-- Calor de uso por memoria (LFRU) — ver crates/mnemos/src/tier.rs.
--
-- Tabla aparte y no columnas en `facts`/`core_memories` a propósito: el calor es
-- telemetría de acceso, no contenido. Vive fuera del export portátil, se puede borrar
-- entero sin perder una sola memoria, y sirve igual a cualquier colección (facts,
-- core, notas del brain) sin repetir el esquema en cada tabla.

CREATE TABLE IF NOT EXISTS memory_heat (
    collection TEXT    NOT NULL,
    id         TEXT    NOT NULL,
    heat       INTEGER NOT NULL DEFAULT 0,
    last       INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (collection, id)
);

CREATE INDEX IF NOT EXISTS idx_heat_collection ON memory_heat(collection, heat DESC);

-- Reloj lógico global: un tick por recall, no por segundo. La recencia se mide en
-- accesos, igual que en el motor del que viene el algoritmo — así una memoria no se
-- "enfría" por el mero paso del tiempo mientras nadie usa el sistema.
CREATE TABLE IF NOT EXISTS heat_clock (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    tick INTEGER NOT NULL DEFAULT 0
);

INSERT OR IGNORE INTO heat_clock (id, tick) VALUES (1, 0);
