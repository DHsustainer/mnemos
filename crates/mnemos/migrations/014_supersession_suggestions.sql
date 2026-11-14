-- Migración 14: contradicciones que el juez propone y la persona decide.
--
-- Cerrar hechos solos salió mal: el 21-oct-2026, en dos horas, el juez cerró 42 hechos
-- en producción y casi todos eran buenos. Juzgando par a par el error bajó a 2 de 39,
-- pero un 5 % de cierres equivocados sigue siendo demasiado para hacerlo sin nadie. Ahora
-- el juez **propone**: el hecho viejo va a la cola de revisión con lo que lo contradice,
-- y es la persona quien dice «ya no es verdad» o «sigue siéndolo».
CREATE TABLE IF NOT EXISTS supersession_suggestions (
    old_id     TEXT NOT NULL,
    new_id     TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (old_id, new_id)
);
CREATE INDEX IF NOT EXISTS idx_supersession_new ON supersession_suggestions(new_id);
