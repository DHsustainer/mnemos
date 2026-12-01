//! Trozos de documento para la búsqueda semántica.
//!
//! Un documento del segundo cerebro es un hecho `file://<ruta> content <fichero entero>`,
//! y tenía **un** vector. Pero el modelo de embeddings solo lee 128 tokens
//! (`LocalEmbedder::MAX_TOKENS`): ese vector representaba los primeros ~450 caracteres y
//! el resto del fichero —8 800 de media en la memoria real— no existía para la búsqueda
//! semántica. «¿Con qué plataforma despliega?» no encontraba el párrafo que dice
//! «Dokploy» porque ese párrafo nunca se había vectorizado.
//!
//! Cada documento se parte en trozos del tamaño que el modelo sí lee, y cada trozo tiene
//! su vector en [`DOC_CHUNKS_COLLECTION`] con id `<id del hecho>#<n>`. La búsqueda los
//! devuelve como el hecho del documento con el trozo como texto: un agente recibe el
//! párrafo que responde, no el fichero.

/// Colección de vectores de los trozos.
pub const DOC_CHUNKS_COLLECTION: &str = "doc_chunks";

/// Caracteres por trozo: ~128 tokens en español, lo que el modelo lee de verdad.
pub const CHUNK_CHARS: usize = 450;

/// Trozos por documento como mucho. Los documentos del segundo cerebro se cortan a
/// ~32 000 caracteres al indexarse, así que esto solo protege de un caso anómalo.
pub const MAX_CHUNKS: usize = 80;

/// Id del vector del trozo `n` del hecho `fact_id`.
pub fn chunk_id(fact_id: &str, n: usize) -> String {
    format!("{fact_id}#{n}")
}

/// Id del hecho al que pertenece un trozo.
pub fn parent_id(chunk_id: &str) -> &str {
    chunk_id.rsplit_once('#').map_or(chunk_id, |(p, _)| p)
}

/// Parte `body` en trozos de hasta [`CHUNK_CHARS`] respetando líneas y palabras.
///
/// Las líneas se juntan mientras quepan, para que un párrafo corto no quede solo y un
/// encabezado viaje con lo que encabeza. Una línea más larga que un trozo se corta por
/// palabras. Los trozos sin letras ni números (separadores, líneas de `---`) se descartan.
pub fn split(body: &str) -> Vec<String> {
    split_to(body, CHUNK_CHARS)
}

/// Como [`split`], con trozos de hasta `max` caracteres: para quien antepone a cada trozo
/// una cabecera y necesita que el conjunto siga cabiendo en lo que lee el modelo.
pub fn split_to(body: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let push = |out: &mut Vec<String>, s: &mut String| {
        let t = s.trim();
        if t.chars().any(char::is_alphanumeric) {
            out.push(t.to_string());
        }
        s.clear();
    };
    for line in body.lines() {
        let line = line.trim_end();
        if line.chars().count() > max {
            push(&mut out, &mut current);
            let mut piece = String::new();
            for word in line.split_whitespace() {
                if piece.chars().count() + word.chars().count() + 1 > max {
                    push(&mut out, &mut piece);
                }
                if !piece.is_empty() {
                    piece.push(' ');
                }
                piece.push_str(word);
            }
            push(&mut out, &mut piece);
            continue;
        }
        if current.chars().count() + line.chars().count() + 1 > max {
            push(&mut out, &mut current);
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    push(&mut out, &mut current);
    out.truncate(MAX_CHUNKS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lines_travel_together() {
        let chunks = split("# Despliegue\n\nSe despliega con Dokploy.\nPrimero stage.");
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].starts_with("# Despliegue") && chunks[0].contains("Dokploy"));
    }

    #[test]
    fn every_chunk_fits_what_the_model_reads() {
        let body = (0..200)
            .map(|i| format!("Línea {i} con algo de texto sobre la infraestructura"))
            .collect::<Vec<_>>()
            .join("\n");
        let chunks = split(&body);
        assert!(chunks.len() > 10);
        assert!(chunks.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        // Nada se pierde: cada línea está en algún trozo.
        assert!(chunks.iter().any(|c| c.contains("Línea 199")));
    }

    #[test]
    fn a_huge_line_is_split_by_words() {
        let line = "palabra ".repeat(300);
        let chunks = split(&line);
        assert!(chunks.len() >= 5);
        assert!(chunks.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        assert!(chunks
            .iter()
            .all(|c| !c.contains("palabr ") && !c.ends_with("palabr")));
    }

    #[test]
    fn separators_alone_are_not_chunks() {
        let chunks = split("---\n\n***\n\n===");
        assert!(chunks.is_empty());
    }

    #[test]
    fn ids_round_trip_even_when_the_fact_id_has_a_hash() {
        assert_eq!(parent_id(&chunk_id("abc", 3)), "abc");
        assert_eq!(parent_id(&chunk_id("a#b", 0)), "a#b");
    }

    #[test]
    fn the_number_of_chunks_is_bounded() {
        let body = "línea de relleno\n".repeat(20_000);
        assert_eq!(split(&body).len(), MAX_CHUNKS);
    }
}
