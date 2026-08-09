-- Guardia de clave — ver crates/mnemos/src/keyguard.rs.
--
-- Una sola fila con un texto conocido cifrado con la clave del usuario. Sirve para
-- responder, ANTES de escribir nada, a la única pregunta que importa al abrir una base
-- cifrada: ¿es esta la clave con la que se escribió?

CREATE TABLE IF NOT EXISTS key_check (
    id       INTEGER PRIMARY KEY CHECK (id = 1),
    sentinel TEXT NOT NULL
);
