//! La memoria de ficheros de Claude Code (`~/.claude/projects/*/memory/*.md`) dentro de
//! Mnemos, al día y por trozos.
//!
//! Cada nota es un Markdown con *frontmatter* (`name`, `description`, `metadata.type`).
//! Se importaron una vez enteras (agosto de 2026) y eso tenía dos problemas: el modelo de
//! embeddings solo lee 128 tokens (~450 caracteres) y las notas tienen de mediana 2 000,
//! así que lo que no estaba al principio no se encontraba; y una nota cambiada o nueva
//! no llegaba nunca. Aquí cada nota se parte en trozos que caben enteros en lo que lee el
//! modelo, cada uno con el tipo y el nombre de la nota delante, y se guardan como
//! memorias core con `source_agent = "claude-memory"` y la ruta del fichero en
//! `source_session`. Sincronizar compara lo guardado con los ficheros: añade los trozos
//! nuevos, retira los que ya no salen y los de ficheros borrados.
//!
//! Medido con el examen de 122 preguntas sobre una copia de la memoria real: partir las
//! 132 notas importadas subió los aciertos de 70 a 72 con el reranker y 80 candidatos.

use crate::chunks::{split_to, CHUNK_CHARS};
use crate::error::Result;
use crate::store::Mnemos;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// `source_agent` de los trozos que gestiona la sincronización.
pub const AGENT: &str = "claude-memory";

/// Prefijo de todo lo que viene de la memoria de Claude, sincronizado o importado.
const TAG: &str = "[claude-memory/";

/// Lo que confía Mnemos en estas notas: las escribió un agente y el usuario las ve.
const TRUST: f32 = 0.8;
const IMPORTANCE: f32 = 0.6;

/// Una nota de la memoria de Claude, ya partida.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub path: PathBuf,
    /// `project`, `feedback`, `user`, `reference`… (`note` si no lo dice).
    pub kind: String,
    pub name: String,
    /// Trozos con la cabecera `[claude-memory/<tipo>] <nombre>: ` delante.
    pub chunks: Vec<String>,
}

/// `~/.claude/projects`, si existe.
pub fn default_dir() -> Option<PathBuf> {
    let dir = dirs::home_dir()?.join(".claude").join("projects");
    dir.is_dir().then_some(dir)
}

/// Las notas de `dir/*/memory/*.md`, sin los índices `MEMORY.md`, ordenadas por ruta.
pub fn scan(dir: &Path) -> Vec<Note> {
    let mut paths = Vec::new();
    let Ok(projects) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for project in projects.flatten() {
        let Ok(files) = std::fs::read_dir(project.path().join("memory")) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            let is_md = p.extension().is_some_and(|e| e == "md");
            let is_index = p.file_name().is_some_and(|n| n == "MEMORY.md");
            if is_md && !is_index && p.is_file() {
                paths.push(p);
            }
        }
    }
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            parse(&p, &text)
        })
        .collect()
}

/// Parte una nota. `None` si no tiene nada que guardar.
pub fn parse(path: &Path, text: &str) -> Option<Note> {
    let (front, body) = split_frontmatter(text);
    let field = |key: &str| {
        front.lines().find_map(|l| {
            let v = l.trim().strip_prefix(key)?.strip_prefix(':')?;
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    let name = field("name").unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let kind = field("type").unwrap_or_else(|| "note".into());
    let description = field("description").unwrap_or_default();
    let header = format!("{TAG}{kind}] {name}: ");
    let room = CHUNK_CHARS.saturating_sub(header.chars().count()).max(80);
    let full = if description.is_empty() {
        body.trim().to_string()
    } else {
        format!("{description}\n{}", body.trim())
    };
    let chunks: Vec<String> = split_to(&full, room)
        .into_iter()
        .map(|c| format!("{header}{c}"))
        .collect();
    (!chunks.is_empty()).then(|| Note {
        path: path.to_path_buf(),
        kind,
        name,
        chunks,
    })
}

fn split_frontmatter(text: &str) -> (&str, &str) {
    let Some(rest) = text.strip_prefix("---") else {
        return ("", text);
    };
    match rest.find("\n---") {
        Some(end) => {
            let after = &rest[end + 4..];
            (&rest[..end], after.strip_prefix('\n').unwrap_or(after))
        }
        None => ("", text),
    }
}

/// El nombre de la nota de una memoria con la etiqueta, en cualquiera de los dos
/// formatos: el de la importación de agosto (`[claude-memory/x] nombre (proyecto: …)` y
/// la nota entera) y el de los trozos (`[claude-memory/x] nombre: …`).
fn note_name(content: &str) -> Option<&str> {
    let rest = content.strip_prefix(TAG)?;
    let rest = &rest[rest.find("] ")? + 2..];
    let line = rest.lines().next()?;
    let end = [line.find(": "), line.find(" (proyecto:")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(line.len());
    Some(line[..end].trim())
}

/// Lo que hizo (o haría) una sincronización.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SyncReport {
    /// Notas leídas.
    pub notes: usize,
    pub added: usize,
    pub removed: usize,
    pub unchanged: usize,
    /// Memorias de la importación de agosto sustituidas por las de su fichero.
    pub legacy_removed: usize,
    /// Por fichero con cambios: (ruta, añadidos, retirados).
    pub changed: Vec<(String, usize, usize)>,
}

/// Pone la memoria core al día con las notas de `dir`. Sin `apply` no escribe nada.
///
/// Si `dir` no tiene ninguna nota no retira nada: una carpeta que falta (otra máquina,
/// un disco sin montar) no puede vaciar la memoria.
pub async fn sync(store: &Mnemos, dir: &Path, apply: bool) -> Result<SyncReport> {
    let dir = dir.to_path_buf();
    let notes = tokio::task::spawn_blocking(move || scan(&dir))
        .await
        .map_err(|e| crate::error::Error::Other(format!("claude-memory: {e}")))?;
    let mut report = SyncReport {
        notes: notes.len(),
        ..Default::default()
    };
    if notes.is_empty() {
        return Ok(report);
    }

    let all = store.cold().list_core(None).await?;
    let mut synced: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut legacy: Vec<(String, String)> = Vec::new();
    for c in all {
        if c.source_agent == AGENT {
            if let Some(path) = c.source_session.clone() {
                synced.entry(path).or_default().push((c.id, c.content));
            }
        } else if c.content.starts_with(TAG) {
            legacy.push((c.id, c.content));
        }
    }

    let names: HashSet<&str> = notes.iter().map(|n| n.name.as_str()).collect();
    let mut to_forget: Vec<String> = Vec::new();
    for (id, content) in &legacy {
        if note_name(content).is_some_and(|n| names.contains(n)) {
            to_forget.push(id.clone());
            report.legacy_removed += 1;
        }
    }

    let mut to_add: Vec<(&Note, String)> = Vec::new();
    let mut changes: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut seen_paths = HashSet::new();
    for note in &notes {
        let path = note.path.to_string_lossy().into_owned();
        seen_paths.insert(path.clone());
        let existing = synced.get(&path).map(Vec::as_slice).unwrap_or(&[]);
        let have: HashSet<&str> = existing.iter().map(|(_, c)| c.as_str()).collect();
        let want: Vec<String> = note
            .chunks
            .iter()
            .map(|c| crate::redact::redact_owned(c))
            .collect();
        let want_set: HashSet<&str> = want.iter().map(String::as_str).collect();
        for chunk in &want {
            if have.contains(chunk.as_str()) {
                report.unchanged += 1;
            } else {
                to_add.push((note, chunk.clone()));
                changes.entry(path.clone()).or_default().0 += 1;
            }
        }
        for (id, content) in existing {
            if !want_set.contains(content.as_str()) {
                to_forget.push(id.clone());
                changes.entry(path.clone()).or_default().1 += 1;
            }
        }
    }
    for (path, rows) in &synced {
        if !seen_paths.contains(path) {
            for (id, _) in rows {
                to_forget.push(id.clone());
            }
            changes.entry(path.clone()).or_default().1 += rows.len();
        }
    }

    report.added = to_add.len();
    report.removed = to_forget.len() - report.legacy_removed;
    report.changed = changes.into_iter().map(|(p, (a, r))| (p, a, r)).collect();
    if !apply {
        return Ok(report);
    }
    for id in &to_forget {
        store.forget_core(id).await?;
    }
    for (note, chunk) in to_add {
        let path = note.path.to_string_lossy();
        store
            .put_core_with_source(&note.kind, &chunk, IMPORTANCE, Some(&path), AGENT, TRUST)
            .await?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\nname: despliegue-tc\ndescription: \"Cómo se despliega TrustCare\"\nmetadata:\n  type: project\n---\n\nSe despliega con Dokploy.\n\n**Why:** porque sí.\n";

    #[test]
    fn parte_con_cabecera_y_descripcion() {
        let n = parse(Path::new("/x/memory/a.md"), NOTE).unwrap();
        assert_eq!(n.name, "despliegue-tc");
        assert_eq!(n.kind, "project");
        assert_eq!(n.chunks.len(), 1);
        assert!(n.chunks[0].starts_with("[claude-memory/project] despliegue-tc: Cómo se"));
        assert!(n.chunks[0].contains("Dokploy"));
    }

    #[test]
    fn cada_trozo_cabe_en_lo_que_lee_el_modelo() {
        let body = (0..100)
            .map(|i| format!("Línea {i} sobre la infraestructura de producción"))
            .collect::<Vec<_>>()
            .join("\n");
        let n = parse(
            Path::new("/x/memory/b.md"),
            &format!("---\nname: b\n---\n{body}"),
        )
        .unwrap();
        assert!(n.chunks.len() > 5);
        assert!(n.chunks.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        assert!(n.chunks.iter().any(|c| c.contains("Línea 99")));
    }

    #[test]
    fn sin_frontmatter_usa_el_nombre_del_fichero() {
        let n = parse(Path::new("/x/memory/nota_suelta.md"), "Texto.").unwrap();
        assert_eq!(n.name, "nota_suelta");
        assert_eq!(n.kind, "note");
    }

    #[test]
    fn reconoce_el_nombre_en_los_dos_formatos() {
        assert_eq!(
            note_name("[claude-memory/project] ciudadela (proyecto: global)\nTexto"),
            Some("ciudadela")
        );
        assert_eq!(
            note_name("[claude-memory/project] ciudadela: Se sirve desde Cloud Run"),
            Some("ciudadela")
        );
        assert_eq!(note_name("otra cosa"), None);
    }
}
