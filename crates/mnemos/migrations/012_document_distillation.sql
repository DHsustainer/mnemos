-- Migración 12: qué documentos del segundo cerebro ya se destilaron en hechos.
--
-- Un documento entraba en la memoria como fichero entero: se podía *buscar*, pero la
-- memoria no *sabía* lo que decía. En la línea base del examen, 9 de 16 respuestas solo
-- existían dentro de documentos. Ahora cada documento se destila en hechos, como una
-- conversación, y aquí se apunta con qué contenido: si el fichero cambia, el hash ya no
-- coincide y se vuelve a destilar; si no, nunca se repite el trabajo.
CREATE TABLE IF NOT EXISTS document_distillations (
    fact_id       TEXT PRIMARY KEY,
    content_hash  TEXT NOT NULL,
    distilled_at  TEXT NOT NULL,
    facts_created INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_document_distillations_hash
    ON document_distillations(content_hash);
