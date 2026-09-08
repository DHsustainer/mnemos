-- Modelo de usuario evolutivo: la dimensión user-model de la capa Cold.
--
-- Un rasgo NO es una memoria. Las memorias son lo que pasó; un rasgo es lo que se ha
-- observado que se repite, con las memorias que lo sustentan citadas al lado. Vive en su
-- propia tabla por dos razones que son reglas del producto, no gusto:
--
--   * Se puede borrar entero sin tocar un solo recuerdo (`DELETE FROM user_traits`). El
--     modelo es del usuario, y "apagarlo y que desaparezca" tiene que ser una operación
--     trivial, no una cirugía.
--   * No puede colarse en un recall por accidente. Los rasgos ordenan lo que se recupera;
--     nunca son ellos lo recuperado. Estando en otra tabla, un `SELECT` de memorias no
--     puede devolver uno ni queriendo.

CREATE TABLE IF NOT EXISTS user_traits (
    id             TEXT PRIMARY KEY,
    -- preference | entity | pattern. Observable, nunca inferencia psicológica.
    kind           TEXT NOT NULL,
    -- Clave estable del rasgo ("lenguaje_preferido"). Es un slug, no contenido personal.
    trait_key      TEXT NOT NULL,
    -- El valor observado. Va cifrado cuando hay clave, como cualquier otro contenido.
    trait_value    TEXT NOT NULL,
    confidence     REAL NOT NULL DEFAULT 0.5,
    -- Cuántas veces se ha observado y cuántas se ha visto lo contrario. La segunda es lo
    -- que impide fosilizar una impresión equivocada.
    observations   INTEGER NOT NULL DEFAULT 1,
    contradictions INTEGER NOT NULL DEFAULT 0,
    -- IDs de los hechos/episodios que sustentan el rasgo, en JSON. Sin esto un rasgo es
    -- una opinión del sistema sobre alguien, que es exactamente lo que no queremos.
    evidence       TEXT NOT NULL DEFAULT '[]',
    source_agent   TEXT NOT NULL DEFAULT 'consolidator',
    trust_level    REAL NOT NULL DEFAULT 0.5,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
);

-- Un solo rasgo por (tipo, clave): la segunda observación actualiza, no acumula. Es lo
-- que convierte "se contradijo" en un UPDATE con conflicto en vez de en dos filas que se
-- contradicen calladamente.
CREATE UNIQUE INDEX IF NOT EXISTS idx_user_traits_key ON user_traits(kind, trait_key);
CREATE INDEX IF NOT EXISTS idx_user_traits_conf ON user_traits(confidence DESC);

-- El interruptor. Fila única; si no existe, el aprendizaje está APAGADO.
CREATE TABLE IF NOT EXISTS user_model_settings (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    learning_enabled INTEGER NOT NULL DEFAULT 0,
    updated_at       TEXT NOT NULL
);
