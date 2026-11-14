-- Migración 16: índice de texto completo sobre los hechos (FTS5, ranking BM25).
--
-- La búsqueda por palabras leía los 5 000 hechos más recientes y contaba coincidencias:
-- con más hechos que eso, los antiguos no existían para ella, y leerlos todos empeoraba
-- el resultado porque contar coincidencias no distingue una palabra rara de una común.
--
-- El índice guarda texto en claro, así que el objeto de un hecho cifrado (`enc:…`) entra
-- vacío: con cifrado activo aquí solo hay sujeto y predicado, que ya estaban en claro en
-- `facts`. La columna `id` no es el rowid de `facts` a propósito: `VACUUM` renumera los
-- rowid de una tabla sin clave entera, y las copias de seguridad se hacen con VACUUM INTO.
CREATE VIRTUAL TABLE IF NOT EXISTS facts_fts USING fts5(
    id UNINDEXED,
    subject,
    predicate,
    object,
    tokenize = "unicode61 remove_diacritics 2"
);

CREATE TRIGGER IF NOT EXISTS facts_fts_insert AFTER INSERT ON facts BEGIN
    DELETE FROM facts_fts WHERE id = new.id;
    INSERT INTO facts_fts (id, subject, predicate, object)
    VALUES (new.id, new.subject, new.predicate,
            CASE WHEN new.object LIKE 'enc:%' THEN '' ELSE new.object END);
END;

CREATE TRIGGER IF NOT EXISTS facts_fts_delete AFTER DELETE ON facts BEGIN
    DELETE FROM facts_fts WHERE id = old.id;
END;

CREATE TRIGGER IF NOT EXISTS facts_fts_update
AFTER UPDATE OF id, subject, predicate, object ON facts BEGIN
    DELETE FROM facts_fts WHERE id = old.id;
    INSERT INTO facts_fts (id, subject, predicate, object)
    VALUES (new.id, new.subject, new.predicate,
            CASE WHEN new.object LIKE 'enc:%' THEN '' ELSE new.object END);
END;
