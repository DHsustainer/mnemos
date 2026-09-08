//! Corpus y utilidades compartidos por los harnesses de evaluación.
//!
//! Viven aquí porque los mismos casos se miden dos veces: con `HashEmbedder`
//! (determinista, sin red, en `recall_eval.rs`) y con el modelo ONNX real
//! (`eval_real_embedder.rs`). Duplicarlos garantizaría que un día dejen de ser los
//! mismos y que las dos cifras dejen de ser comparables — que es justo lo que hace
//! inútil un eval.
#![allow(dead_code)]

/// Un caso: la consulta y los textos que *deben* aparecer en el top-k.
pub struct Case {
    pub query: &'static str,
    pub expected: &'static [&'static str],
}

/// Normaliza para comparar: minúsculas y espacios colapsados.
pub fn norm(s: &str) -> String {
    s.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// recall@k = fracción de los textos esperados presentes en el top-k.
///
/// La comparación es igualdad exacta sobre el texto normalizado. La versión anterior
/// aceptaba contención en **ambos** sentidos (`hit.contains(exp) || exp.contains(hit)`),
/// que cuenta como acierto un hit corto contenido en el esperado y regala recall.
pub fn recall_at_k(results: &[String], expected: &[&str], k: usize) -> f32 {
    if expected.is_empty() {
        return 1.0;
    }
    let top: Vec<String> = results.iter().take(k).map(|s| norm(s)).collect();
    let found = expected.iter().filter(|e| top.contains(&norm(e))).count();
    found as f32 / expected.len() as f32
}

/// Corpus de la capa Cold: 35 memorias de identidad, por encima del pool (20).
///
/// Cold no es "Warm pero más importante": es lo que el agente carga para saber con quién
/// habla. Se evaluaba a cero pese a ser la capa que el roadmap marca como PILAR, así que
/// una regresión en `recall_core` no la veía nadie.
pub fn core_corpus() -> Vec<(&'static str, &'static str)> {
    vec![
        ("identidad", "el usuario se llama Daniel y responde a DH"),
        (
            "identidad",
            "trabaja como desarrollador de software independiente",
        ),
        ("idioma", "prefiere que le hablen en español"),
        ("idioma", "lee documentación técnica en inglés sin problema"),
        (
            "preferencia",
            "prefiere Rust sobre Python para todo lo que dure",
        ),
        ("preferencia", "usa Neovim como editor principal"),
        ("preferencia", "quiere respuestas directas, sin preámbulos"),
        (
            "preferencia",
            "odia que le pidan confirmación para cosas triviales",
        ),
        ("entorno", "trabaja en Linux, distribución basada en Ubuntu"),
        ("entorno", "tiene una Raspberry Pi como servidor doméstico"),
        ("entorno", "usa zsh como shell"),
        ("proyecto", "Mnemos es su motor de memoria persistente"),
        (
            "proyecto",
            "quiere que Mnemos funcione sin nube y sin API externas",
        ),
        (
            "proyecto",
            "el objetivo es un binario, un SQLite, cualquier máquina",
        ),
        ("valores", "la privacidad de los recuerdos es innegociable"),
        (
            "valores",
            "prefiere fallar ruidosamente antes que perder datos",
        ),
        ("habito", "consolida la memoria una vez por hora"),
        (
            "habito",
            "revisa el estado del proyecto antes de empezar a trabajar",
        ),
        ("relacion", "colabora con agentes de IA a diario"),
        ("historia", "vino de una implementación anterior en Go"),
        // Distractores de identidad: plausibles, adyacentes, y nunca la respuesta.
        ("gusto", "le gusta el café solo por la mañana"),
        ("gusto", "toca la guitarra clásica desde niño"),
        ("gusto", "corre cinco kilómetros los martes"),
        ("gusto", "cocina arepas los domingos"),
        ("entorno", "tiene dos monitores en el escritorio"),
        ("entorno", "usa teclado mecánico con distribución española"),
        ("preferencia", "prefiere tabuladores de cuatro espacios"),
        ("preferencia", "escribe los commits en español"),
        ("proyecto", "tuvo un proyecto anterior llamado Hermes"),
        ("proyecto", "mantiene una biblioteca de skills propias"),
        ("historia", "empezó a programar con PHP"),
        ("historia", "trabajó años en desarrollo web"),
        ("relacion", "tiene un gato llamado Tokio"),
        (
            "habito",
            "hace backup de la base antes de tocar migraciones",
        ),
        ("habito", "apunta las decisiones en un fichero de estado"),
    ]
}

/// Casos sobre Cold. El texto esperado lleva el prefijo `[categoría]` porque es como
/// `hybrid_search_core` formatea sus hits.
///
/// **Las consultas evitan a propósito las palabras del texto esperado.** La primera
/// versión de estos casos preguntaba "privacidad de los recuerdos" para encontrar «la
/// privacidad de los recuerdos es innegociable»: keyword acertaba el 100% y el eval no
/// medía nada — un eval que siempre da 100% no es un suelo, es un adorno. Un agente real
/// no pregunta con las palabras exactas de la memoria que busca; pregunta *"¿en qué
/// idioma le contesto?"*. Estos casos son paráfrasis y cruces de idioma, que es donde la
/// semántica tiene que ganarse el sueldo.
pub fn core_cases() -> Vec<Case> {
    vec![
        Case {
            // Cross-lingüe: ni "language" ni "answer" aparecen en el texto.
            query: "what language should I answer in",
            expected: &["[idioma] prefiere que le hablen en español"],
        },
        Case {
            // Paráfrasis: "no le preguntes cosas obvias" ≠ "confirmación / triviales".
            query: "no le preguntes cosas obvias antes de actuar",
            expected: &[
                "[preferencia] odia que le pidan confirmación para cosas triviales",
                "[preferencia] quiere respuestas directas, sin preámbulos",
            ],
        },
        Case {
            // Paráfrasis: "nadie más puede leer" ≠ "privacidad innegociable".
            query: "nadie más puede leer lo que guarda",
            expected: &["[valores] la privacidad de los recuerdos es innegociable"],
        },
        Case {
            // Paráfrasis: "ordenador pequeño en casa" ≠ "Raspberry Pi".
            query: "dónde tiene el ordenador pequeño de casa",
            expected: &["[entorno] tiene una Raspberry Pi como servidor doméstico"],
        },
        Case {
            // Cross-lingüe sobre identidad.
            query: "who am I talking to",
            expected: &["[identidad] el usuario se llama Daniel y responde a DH"],
        },
        Case {
            // Paráfrasis: "sin internet ni servicios de pago" ≠ "sin nube ni API externas".
            query: "quiere que funcione sin internet ni servicios de pago",
            expected: &["[proyecto] quiere que Mnemos funcione sin nube y sin API externas"],
        },
    ]
}
