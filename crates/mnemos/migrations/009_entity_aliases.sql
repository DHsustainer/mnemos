-- Alias de entidades: «estos nombres son la misma cosa».
--
-- Los hechos nombran las cosas como salieron en la conversación: `user`, `usuario` y
-- `Daniel Herrera` son la misma persona, y `api-core` y `API Core` el mismo servicio. Sin
-- fusionarlos, el grafo dibuja tres nodos sueltos donde hay uno muy conectado.
--
-- La fusión vive aquí y no reescribiendo los hechos por dos razones:
--
--   * Es reversible. Fusionar mal dos entidades y no poder separarlas destruiría
--     información; borrar una fila de esta tabla las separa sin perder nada.
--   * No choca con el índice único `(subject, predicate)`: reescribir el sujeto de un
--     hecho podría colisionar con otro que ya existe con el nombre canónico.
--
-- Las claves están normalizadas (minúsculas, espacios colapsados, sin comillas) igual que
-- las compara `graph::normalize`. Van en claro como los sujetos de los hechos, que también
-- lo están: son nombres de cosas, no contenido.

CREATE TABLE IF NOT EXISTS entity_aliases (
    alias      TEXT PRIMARY KEY,
    canonical  TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_entity_aliases_canonical ON entity_aliases(canonical);
