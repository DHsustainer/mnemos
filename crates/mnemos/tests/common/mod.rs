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

/// Las palabras clave de una consulta, tal como las separa el buscador por keyword.
/// Vive aquí porque la mide tanto el harness de recall como el de latencia.
pub fn keywords_of(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|w| w.len() > 2)
        .map(|w| w.to_lowercase())
        .collect()
}

/// Corpus de recall: 20 facts ES/EN con `(subject, predicate)` **único**, de forma que
/// cada fact sembrado sigue existiendo tras el upsert y puede ser recuperado.
pub fn recall_corpus() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("user", "prefiere_lenguaje", "Rust sobre Python"),
        (
            "project",
            "usa_base_de_datos",
            "SQLite como base de datos embebida",
        ),
        ("mnemos", "es", "a memory engine for AI agents"),
        ("tokio", "es_runtime", "el runtime asíncrono de Rust"),
        ("user", "usa_so", "Linux como sistema operativo"),
        ("user", "prefiere_editor", "Neovim sobre VS Code"),
        (
            "mnemos",
            "uses_embeddings",
            "fastembed for local embeddings",
        ),
        ("hybrid", "implements", "Reciprocal Rank Fusion"),
        ("user", "drinks", "café por la mañana"),
        ("user", "plays", "guitarra clásica"),
        ("hermes", "uses", "Model Context Protocol"),
        ("mnemos", "stores", "vectors as SQLite BLOBs"),
        ("user", "installed", "Arch Linux on laptop"),
        ("user", "is_from", "Colombia"),
        ("user", "speaks", "English and Spanish"),
        ("mnemos", "has_cold_layer", "a Cold layer for identity"),
        (
            "mnemos",
            "has_warm_layer",
            "a Warm layer for semantic facts",
        ),
        ("mnemos", "has_hot_layer", "a Hot layer for episodes"),
        (
            "vector",
            "similarity",
            "cosine is used for nearest-neighbor",
        ),
        ("sqlite", "uses_journal", "WAL journal mode for concurrency"),
    ]
}
/// **Distractores**: 45 facts que no son la respuesta a ningún caso, pero hablan de lo
/// mismo. Están para una sola cosa: que el corpus supere el **pool** de candidatos.
///
/// `hybrid_search_facts` pide `pool = (k*4).max(20)`, y el corpus de recall tiene
/// exactamente 20 facts, así que la lista semántica lo cubre entero y RRF acaba puntuando
/// **todo** — la ventaja del híbrido en ese tamaño es cobertura, no criterio (lo fija
/// `semantic_pool_covers_whole_corpus`). Sumando estos, el corpus pasa a 65 > 20 y la
/// etapa semántica tiene que elegir de verdad a quién deja fuera.
///
/// Son adyacentes a propósito —Rust, SQLite, capas, idiomas, vectores—, porque un
/// distractor sobre jardinería no compite con nada y no probaría nada. Todas las claves
/// `(subject, predicate)` son únicas y ninguna repite un texto del ground truth: el
/// corpus grande contiene al pequeño sin suplantarle una sola fila.
pub fn distractors() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        // Rust y su ecosistema — compiten con "Rust programming language preference".
        ("rust", "tiene_gestor", "cargo como gestor de paquetes"),
        (
            "rust",
            "garantiza",
            "memory safety without a garbage collector",
        ),
        (
            "rust",
            "usa_modelo",
            "ownership and borrowing for memory management",
        ),
        (
            "serde",
            "es_libreria",
            "la librería de serialización de Rust",
        ),
        ("clap", "parsea", "argumentos de línea de comandos en Rust"),
        (
            "python",
            "es_lenguaje",
            "un lenguaje interpretado de tipado dinámico",
        ),
        ("go", "compila", "binarios estáticos sin runtime externo"),
        ("cargo", "ejecuta", "cargo test para la suite de pruebas"),
        ("rustfmt", "formatea", "el código Rust de forma canónica"),
        ("clippy", "avisa", "de patrones sospechosos en Rust"),
        // Bases de datos — compiten con el caso de SQLite.
        (
            "postgres",
            "es_base_de_datos",
            "un servidor relacional cliente-servidor",
        ),
        ("duckdb", "es_base_de_datos", "una base analítica embebida"),
        ("redis", "guarda", "estructuras de datos en memoria"),
        ("sqlite", "no_necesita", "ningún proceso servidor separado"),
        (
            "sqlite",
            "soporta_extension",
            "FTS5 para búsqueda de texto completo",
        ),
        (
            "mnemos",
            "usa_migraciones",
            "SQL migrations aplicadas al abrir",
        ),
        ("wal", "permite", "un escritor y muchos lectores a la vez"),
        // Memoria y capas — compiten con "layers of the memory engine".
        ("mnemos", "consolida", "episodios Hot en hechos Warm"),
        (
            "mnemos",
            "aplica_decay",
            "confidence decay sobre los hechos en desuso",
        ),
        (
            "mnemos",
            "promueve",
            "hechos muy usados a la capa de identidad",
        ),
        (
            "mnemos",
            "guarda_lapidas",
            "tombstones para que un borrado no vuelva",
        ),
        ("consolidator", "usa", "un sintetizador heurístico sin LLM"),
        ("session", "agrupa", "episodios de una misma conversación"),
        ("episode", "expira", "según hot_ttl_days"),
        ("core", "almacena", "identity memories that rarely change"),
        // Vectores y búsqueda — compiten con el caso de similitud.
        ("mnemos", "calcula", "dot product over normalized vectors"),
        (
            "embeddings",
            "tienen_dimension",
            "384 dimensiones en MiniLM-L12",
        ),
        ("knn", "recorre", "todos los vectores sin índice aproximado"),
        ("rrf", "combina", "dos rankings sin normalizar sus scores"),
        ("fts5", "no_hace", "stemming en español por defecto"),
        (
            "bm25",
            "pondera",
            "la frecuencia de término contra la del documento",
        ),
        (
            "hnsw",
            "es_indice",
            "un índice aproximado que Mnemos no usa",
        ),
        // Idiomas y personas — compiten con el caso cross-lingüe.
        ("user", "estudia_idioma", "portugués desde hace un año"),
        ("user", "vivio_en", "Bogotá durante la universidad"),
        ("colega", "habla", "French and German"),
        (
            "equipo",
            "documenta_en",
            "español para el estado del proyecto",
        ),
        (
            "readme",
            "esta_escrito_en",
            "español con ejemplos en inglés",
        ),
        // Protocolos y herramientas — compiten con el caso de MCP.
        (
            "mcp",
            "define",
            "un protocolo JSON-RPC para herramientas de agentes",
        ),
        (
            "mnemos",
            "expone_stdio",
            "un servidor MCP por entrada estándar",
        ),
        (
            "http",
            "transporta",
            "Streamable HTTP para clientes remotos",
        ),
        (
            "claude_code",
            "es_cliente",
            "un cliente MCP de línea de comandos",
        ),
        ("webhook", "notifica", "tras cada ciclo de consolidación"),
        // Ruido cotidiano — plausible en una memoria real, lejos de todo caso.
        ("user", "corre", "cinco kilómetros los martes"),
        ("user", "cocina", "arepas los domingos"),
        ("gato", "se_llama", "Tokio, como el runtime"),
    ]
}

/// El corpus de recall **por encima del pool**: los 20 originales más 45 distractores.
/// El ground truth es exactamente el mismo; lo único que cambia es el tamaño del pajar.
pub fn recall_corpus_large() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut all = recall_corpus();
    all.extend(distractors());
    all
}
