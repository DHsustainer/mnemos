//! Harness de evaluación de recall para Mnemos.
//!
//! Mide **recall@k** de keyword-solo frente a híbrido (semántica + keyword por RRF)
//! sobre el mismo corpus, y fija los resultados como suelo: si una regresión baja el
//! recall, el test falla. Sin esto el harness solo imprime números bonitos y una
//! regresión de 100% a 40% pasa verde.
//!
//! Los tests automáticos usan `HashEmbedder` (determinista, sin red). El beneficio
//! *real* de los embeddings multilingües se mide aparte, con el modelo ONNX:
//!
//! ```bash
//! cargo test -p mnemos --test recall_eval -- --nocapture          # mecánica + suelo
//! MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed \
//!     --test eval_real_embedder -- --nocapture                    # calidad semántica
//! ```
//!
//! # Por qué el corpus de recall no comparte fixture con el de dedup
//!
//! El corpus vivía con colisiones deliberadas de `(subject, predicate)` para ejercitar
//! el dedup, pero los casos de evaluación se escribieron como si los 20 facts existieran.
//! `(mnemos, has)` aparecía tres veces, así que dos de los tres "layer facts" esperados
//! por el caso «layers of the memory engine» **no existían en el store**: el ground truth
//! apuntaba a filas que el propio upsert había suplantado, y el harness medía contra un
//! objetivo inalcanzable. Aquí el corpus de recall tiene claves únicas —todo lo sembrado
//! es recuperable— y el dedup se prueba con su propio fixture de colisiones.
//! `ground_truth_is_reachable` impide que la confusión vuelva.

use mnemos::embeddings::Embedder;
use mnemos::{Fact, HashEmbedder, Mnemos, MnemosConfig, RecallOptions};
use std::sync::Arc;
use tempfile::TempDir;

mod common;
use common::{core_cases, core_corpus, norm, recall_at_k, Case};

/// Corpus de recall: 20 facts ES/EN con `(subject, predicate)` **único**, de forma que
/// cada fact sembrado sigue existiendo tras el upsert y puede ser recuperado.
fn recall_corpus() -> Vec<(&'static str, &'static str, &'static str)> {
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

/// Casos de evaluación. El texto esperado es el que devuelve la búsqueda:
/// `"{subject} {predicate} {object}"`.
fn eval_cases() -> Vec<Case> {
    vec![
        Case {
            query: "Rust programming language preference",
            expected: &["user prefiere_lenguaje Rust sobre Python"],
        },
        Case {
            query: "base de datos embebida SQLite",
            expected: &[
                "project usa_base_de_datos SQLite como base de datos embebida",
                "sqlite uses_journal WAL journal mode for concurrency",
                "mnemos stores vectors as SQLite BLOBs",
            ],
        },
        Case {
            // Discriminador léxico: el corpus dice "layer" y la consulta "layers", así que
            // FTS (sin stemming) falla y solo la semántica puede cerrarlo.
            query: "layers of the memory engine",
            expected: &[
                "mnemos has_cold_layer a Cold layer for identity",
                "mnemos has_warm_layer a Warm layer for semantic facts",
                "mnemos has_hot_layer a Hot layer for episodes",
            ],
        },
        Case {
            query: "vector similarity nearest neighbor cosine",
            expected: &["vector similarity cosine is used for nearest-neighbor"],
        },
        Case {
            // Discriminador cross-lingüe: "Colombia" casa por keyword, pero
            // "español/inglés/idiomas" no casa con "English and Spanish".
            query: "Colombia español inglés idiomas",
            expected: &["user is_from Colombia", "user speaks English and Spanish"],
        },
        Case {
            query: "MCP model context protocol hermes",
            expected: &["hermes uses Model Context Protocol"],
        },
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
fn distractors() -> Vec<(&'static str, &'static str, &'static str)> {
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
fn recall_corpus_large() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut all = recall_corpus();
    all.extend(distractors());
    all
}

async fn build_store(
    facts: &[(&str, &str, &str)],
    embedder: Option<Arc<dyn Embedder>>,
) -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let store = Mnemos::open_with_embedder(cfg, embedder).await.unwrap();
    for (subj, pred, obj) in facts {
        store
            .upsert_fact(Fact::new(*subj, *pred, *obj))
            .await
            .unwrap();
    }
    (dir, store)
}

async fn build_recall_store(embedder: Option<Arc<dyn Embedder>>) -> (TempDir, Mnemos) {
    build_store(&recall_corpus(), embedder).await
}

/// Recall medio sobre todos los casos a un `k` dado.
async fn mean_recall(store: &Mnemos, cases: &[Case], k: usize) -> f32 {
    let mut total = 0.0f32;
    for case in cases {
        let hits = store.hybrid_search_facts(case.query, k).await.unwrap();
        let texts: Vec<String> = hits.iter().map(|h| h.text.clone()).collect();
        total += recall_at_k(&texts, case.expected, k);
    }
    total / cases.len() as f32
}

/// Falla si el recall cae por debajo del suelo fijado, e informa cuando sube para que
/// el suelo se vuelva a fijar en vez de quedarse obsoleto.
fn assert_floor(label: &str, got: f32, floor: f32) {
    assert!(
        got >= floor - 1e-3,
        "{label}: recall bajó a {:.0}%, el suelo fijado es {:.0}% — es una regresión",
        got * 100.0,
        floor * 100.0
    );
    if got > floor + 0.02 {
        println!(
            "  ↑ {label} mejoró: {:.0}% (suelo {:.0}%) — sube el suelo",
            got * 100.0,
            floor * 100.0
        );
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Guardia: el ground truth tiene que ser alcanzable
// ─────────────────────────────────────────────────────────────────────────────

/// Todo texto esperado debe existir en el store. Sin esta guardia el harness puede
/// medir contra filas que el upsert suplantó y reportar un recall bajo que no dice
/// nada sobre la búsqueda — que es justo lo que pasaba.
#[tokio::test]
async fn ground_truth_is_reachable() {
    let (_dir, store) = build_recall_store(None).await;
    let stored: Vec<String> = store
        .warm()
        .all()
        .await
        .unwrap()
        .iter()
        .map(|f| norm(&format!("{} {} {}", f.subject, f.predicate, f.object)))
        .collect();

    for case in eval_cases() {
        for exp in case.expected {
            assert!(
                stored.contains(&norm(exp)),
                "el caso «{}» espera «{exp}», que no existe en el store: \
                 el ground truth apunta a un fact inexistente o suplantado",
                case.query
            );
        }
    }

    // El corpus de recall no debe perder filas por colisión de (subject, predicate).
    let n = store.stats().await.unwrap().facts;
    assert_eq!(
        n as usize,
        recall_corpus().len(),
        "el corpus de recall debe tener claves únicas; se sembraron {} y quedaron {n}",
        recall_corpus().len()
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Recall@k: keyword-solo vs híbrido, mismo corpus
// ─────────────────────────────────────────────────────────────────────────────

/// Suelos medidos (2026-07-27, HashEmbedder determinista).
///
/// El híbrido sale por encima del keyword, pero **no** por entender nada: ver
/// `semantic_pool_covers_whole_corpus`. Con un embedder de hash la ventaja es un
/// artefacto del tamaño del pool, no calidad semántica. La calidad de verdad se mide
/// en `eval_real_embedder` con el modelo ONNX.
/// Medidos: keyword 0.75 exacto, híbrido 8/9 ≈ 0.889. El suelo va justo por debajo,
/// no en el valor redondeado, para no fallar por el propio redondeo.
const KEYWORD_FLOOR_AT_5: f32 = 0.75;
const HYBRID_FLOOR_AT_5: f32 = 0.88;

#[tokio::test]
async fn hybrid_vs_keyword_recall() {
    let cases = eval_cases();
    let (_d1, kw_store) = build_recall_store(None).await;
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d2, hy_store) = build_recall_store(Some(embedder)).await;

    println!("\n=== recall@k — keyword vs híbrido (HashEmbedder) ===");
    println!("{:<6} {:>10} {:>10}", "k", "keyword", "híbrido");
    println!("{}", "-".repeat(28));
    for k in [1usize, 3, 5] {
        let kw = mean_recall(&kw_store, &cases, k).await;
        let hy = mean_recall(&hy_store, &cases, k).await;
        println!("{k:<6} {:>9.0}% {:>9.0}%", kw * 100.0, hy * 100.0);
    }

    println!("\nPor caso (k=5):");
    for case in &cases {
        let kw_hits = kw_store.hybrid_search_facts(case.query, 5).await.unwrap();
        let hy_hits = hy_store.hybrid_search_facts(case.query, 5).await.unwrap();
        let kw = recall_at_k(
            &kw_hits.iter().map(|h| h.text.clone()).collect::<Vec<_>>(),
            case.expected,
            5,
        );
        let hy = recall_at_k(
            &hy_hits.iter().map(|h| h.text.clone()).collect::<Vec<_>>(),
            case.expected,
            5,
        );
        let mark = if hy >= 1.0 {
            "✅"
        } else if hy > 0.0 {
            "⚠️ "
        } else {
            "❌"
        };
        println!(
            "{mark} kw {:>3.0}%  hy {:>3.0}%  «{}»",
            kw * 100.0,
            hy * 100.0,
            case.query
        );
    }

    let kw5 = mean_recall(&kw_store, &cases, 5).await;
    let hy5 = mean_recall(&hy_store, &cases, 5).await;
    assert_floor("keyword@5", kw5, KEYWORD_FLOOR_AT_5);
    assert_floor("híbrido@5", hy5, HYBRID_FLOOR_AT_5);
}

/// Por qué el híbrido con HashEmbedder "gana" sin entender nada.
///
/// `hybrid_search_facts` pide `pool = (k*4).max(20)` candidatos semánticos, y el corpus
/// de recall tiene exactamente 20 facts: la lista semántica cubre el corpus **entero**.
/// RRF suma entonces algo de score a todos los facts, así que los que el keyword no
/// encontró en absoluto siguen entrando al ranking, y que el correcto caiga en el top-5
/// depende del orden que dé el hash — suerte, no semántica.
///
/// Se fija como test para que nadie lea "híbrido 89% vs keyword 75%" y concluya que los
/// embeddings funcionan: aquí lo único demostrado es la mecánica de RRF. En un corpus
/// mayor que el pool esta ventaja gratis desaparece.
#[tokio::test]
async fn semantic_pool_covers_whole_corpus() {
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d, store) = build_recall_store(Some(embedder)).await;

    // Mismo cálculo que `hybrid_search_facts`: `(k*4).max(20)`, con el k=5 que usa el
    // resto del harness. A ese k el término constante manda, y da 20.
    let pool = 20;
    let semantic = store
        .semantic_search_facts("layers of the memory engine", pool)
        .await
        .unwrap();

    assert_eq!(
        semantic.len(),
        recall_corpus().len(),
        "el pool semántico ({pool}) cubre el corpus entero, así que RRF puntúa todos \
         los facts: la ventaja del híbrido en este corpus no es semántica"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Recall por encima del pool: el híbrido tiene que discriminar, no cubrir
// ─────────────────────────────────────────────────────────────────────────────

async fn build_recall_store_large(embedder: Option<Arc<dyn Embedder>>) -> (TempDir, Mnemos) {
    build_store(&recall_corpus_large(), embedder).await
}

/// La condición que hace significativos los números de abajo. Si alguien recorta los
/// distractores y el corpus vuelve a caber en el pool, esto falla antes de que nadie
/// interprete mal un recall inflado.
#[tokio::test]
async fn the_corpus_now_exceeds_the_pool() {
    let pool = 20; // `(k*4).max(20)` con el k=5 del harness
    assert!(
        recall_corpus_large().len() > pool,
        "el corpus grande ({}) tiene que superar el pool ({pool}) para que la etapa \
         semántica elija a quién deja fuera",
        recall_corpus_large().len()
    );
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d, store) = build_recall_store_large(Some(embedder)).await;
    let semantic = store
        .semantic_search_facts("layers of the memory engine", pool)
        .await
        .unwrap();
    assert_eq!(
        semantic.len(),
        pool,
        "el pool se llena y deja fuera al resto del corpus: eso es lo que se quería"
    );
}

/// El ground truth sigue siendo alcanzable con el corpus grande: los distractores añaden
/// pajar, no suplantan agujas. Sin esto, un `(subject, predicate)` repetido por descuido
/// borraría una fila esperada y el recall bajaría por una razón que no es la búsqueda.
#[tokio::test]
async fn large_corpus_ground_truth_is_reachable() {
    let (_dir, store) = build_recall_store_large(None).await;
    let stored: Vec<String> = store
        .warm()
        .all()
        .await
        .unwrap()
        .into_iter()
        .map(|f| norm(&format!("{} {} {}", f.subject, f.predicate, f.object)))
        .collect();
    for case in eval_cases() {
        for exp in case.expected {
            assert!(
                stored.contains(&norm(exp)),
                "el ground truth «{exp}» no existe en el corpus grande"
            );
        }
    }
    assert_eq!(
        stored.len(),
        recall_corpus_large().len(),
        "ningún distractor puede suplantar a otro fact: todas las claves son únicas"
    );
}

/// Recall con el pajar de verdad.
///
/// Estos son los números que valen. Los del corpus pequeño miden la mecánica de RRF; los
/// de aquí miden lo que pasa cuando el pool no da para todos y hay que elegir.
///
/// **Medido: keyword 47%, híbrido 39%.** Es decir, con `HashEmbedder` el híbrido es
/// *peor* que el keyword solo — y así debe ser: un embedder que no entiende nada mete
/// ruido en el ranking, y ese ruido desplaza aciertos del top-5. Comparado con el 75% /
/// 89% del corpus pequeño, la lectura es incómoda y correcta: **aquella ventaja del
/// híbrido era cobertura del pool, no criterio**.
///
/// La ganancia semántica de verdad se mide con el modelo ONNX en
/// `eval_real_embedder.rs`, sobre este mismo tipo de casos: ahí Cold pasa de 42% a 100%.
const LARGE_KEYWORD_FLOOR_AT_5: f32 = 0.45; // medido: 47%
const LARGE_HYBRID_FLOOR_AT_5: f32 = 0.37; // medido: 39% — por DEBAJO del keyword

#[tokio::test]
async fn recall_above_the_pool() {
    let cases = eval_cases();
    let (_d1, kw_store) = build_recall_store_large(None).await;
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d2, hy_store) = build_recall_store_large(Some(embedder)).await;

    let kw5 = mean_recall(&kw_store, &cases, 5).await;
    let hy5 = mean_recall(&hy_store, &cases, 5).await;
    println!(
        "  corpus grande ({} facts, pool 20):",
        recall_corpus_large().len()
    );
    println!("    keyword@5 = {:.0}%", kw5 * 100.0);
    println!(
        "    híbrido@5 = {:.0}%  (HashEmbedder: sin semántica real)",
        hy5 * 100.0
    );
    assert_floor("keyword@5 (grande)", kw5, LARGE_KEYWORD_FLOOR_AT_5);
    assert_floor("híbrido@5 (grande)", hy5, LARGE_HYBRID_FLOOR_AT_5);
}

// ─────────────────────────────────────────────────────────────────────────────
// Recall sobre Cold / core: la capa que nadie estaba evaluando
// ─────────────────────────────────────────────────────────────────────────────

async fn build_core_store(embedder: Option<Arc<dyn Embedder>>) -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let store = Mnemos::open_with_embedder(cfg, embedder).await.unwrap();
    for (category, content) in core_corpus() {
        store.put_core(category, content, 0.9).await.unwrap();
    }
    (dir, store)
}

async fn mean_core_recall(store: &Mnemos, cases: &[Case], k: usize) -> f32 {
    let mut total = 0.0f32;
    for case in cases {
        let hits = store.hybrid_search_core(case.query, k).await.unwrap();
        let texts: Vec<String> = hits.iter().map(|h| h.text.clone()).collect();
        total += recall_at_k(&texts, case.expected, k);
    }
    total / cases.len() as f32
}

/// La misma guardia que en Warm: si un caso espera un texto que no está sembrado, el
/// número que salga no dice nada.
#[tokio::test]
async fn core_ground_truth_is_reachable() {
    let (_d, store) = build_core_store(None).await;
    let stored: Vec<String> = store
        .cold()
        .list_core(None)
        .await
        .unwrap()
        .into_iter()
        .map(|c| norm(&format!("[{}] {}", c.category, c.content)))
        .collect();
    for case in core_cases() {
        for exp in case.expected {
            assert!(
                stored.contains(&norm(exp)),
                "el ground truth de core «{exp}» no existe en el store"
            );
        }
    }
    assert!(
        stored.len() > 20,
        "el corpus de core ({}) tiene que superar el pool (20)",
        stored.len()
    );
}

const CORE_KEYWORD_FLOOR_AT_5: f32 = 0.40; // medido: 42%
const CORE_HYBRID_FLOOR_AT_5: f32 = 0.40; // medido: 42% — el hash no aporta nada aquí

#[tokio::test]
async fn core_recall_keyword_vs_hybrid() {
    let cases = core_cases();
    let (_d1, kw_store) = build_core_store(None).await;
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d2, hy_store) = build_core_store(Some(embedder)).await;

    let kw5 = mean_core_recall(&kw_store, &cases, 5).await;
    let hy5 = mean_core_recall(&hy_store, &cases, 5).await;
    println!("  core ({} memorias, pool 20):", core_corpus().len());
    println!("    keyword@5 = {:.0}%", kw5 * 100.0);
    println!(
        "    híbrido@5 = {:.0}%  (HashEmbedder: sin semántica real)",
        hy5 * 100.0
    );
    assert_floor("core keyword@5", kw5, CORE_KEYWORD_FLOOR_AT_5);
    assert_floor("core híbrido@5", hy5, CORE_HYBRID_FLOOR_AT_5);
}

/// `recall_core` es lo que llama el MCP `memory_recall_core`, y pasa por `RecallOptions`
/// en vez de por `hybrid_search_core` a pelo. Se mide aparte porque es la ruta real.
#[tokio::test]
async fn core_recall_through_the_public_api() {
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d, store) = build_core_store(Some(embedder)).await;
    let opts = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };
    let mut total = 0.0f32;
    for case in core_cases() {
        let hits = store.recall_core(case.query, &opts).await.unwrap().hits;
        let texts: Vec<String> = hits.iter().map(|h| h.text.clone()).collect();
        total += recall_at_k(&texts, case.expected, 5);
    }
    let recall = total / core_cases().len() as f32;
    println!("    recall_core@5 = {:.0}%", recall * 100.0);
    assert_floor("recall_core@5", recall, CORE_HYBRID_FLOOR_AT_5);
}

/// Sin embedder la búsqueda híbrida **es** la keyword: misma consulta, mismo resultado.
/// Es la degradación que promete `hybrid_search_facts`, y conviene tenerla fijada
/// porque es el modo en que corre cualquier instalación sin `fastembed`.
#[tokio::test]
async fn degrades_to_keyword_without_embedder() {
    let (_d, store) = build_recall_store(None).await;
    for case in eval_cases() {
        let hybrid = store.hybrid_search_facts(case.query, 5).await.unwrap();
        let keyword = store
            .warm()
            .search(&keywords_of(case.query), 20)
            .await
            .unwrap();
        let hy: Vec<String> = hybrid.iter().map(|h| norm(&h.text)).collect();
        let kw: Vec<String> = keyword
            .iter()
            .take(5)
            .map(|f| norm(&format!("{} {} {}", f.subject, f.predicate, f.object)))
            .collect();
        assert_eq!(
            hy, kw,
            "sin embedder el híbrido debe devolver exactamente el ranking keyword para «{}»",
            case.query
        );
    }
}

/// Réplica de la tokenización interna de `hybrid_search_facts` (minúsculas, >2 chars).
fn keywords_of(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(|w| w.to_lowercase())
        .collect()
}

// ─────────────────────────────────────────────────────────────────────────────
// cache_route — cuánta calidad cuesta preferir lo que ya está en contexto
// ─────────────────────────────────────────────────────────────────────────────

/// Recall medio con unas opciones dadas, sin registrar uso (medir no debe calentar).
async fn mean_recall_with(store: &Mnemos, cases: &[Case], opts: &RecallOptions) -> f32 {
    let mut total = 0.0f32;
    for case in cases {
        let r = store.recall_facts(case.query, opts).await.unwrap();
        let texts: Vec<String> = r.hits.iter().map(|h| h.text.clone()).collect();
        total += recall_at_k(&texts, case.expected, opts.k);
    }
    total / cases.len() as f32
}

/// Consultas de "sesiones anteriores": lo que el usuario preguntó antes, que no es lo
/// que se está midiendo ahora. Tocan facts del corpus distintos de los esperados por
/// `eval_cases`, que es justo lo que crea un working set contra el que `cache_route`
/// tiene que decidir de verdad.
fn prior_session_queries() -> &'static [&'static str] {
    &[
        "guitarra clásica café por la mañana",
        "tokio runtime asíncrono de Rust",
        "Arch Linux instalado en el portátil",
        "Neovim editor preferido",
    ]
}

/// Calienta el almacén como lo haría el uso real.
///
/// **Calentar con las mismas consultas que se miden hace la medición vacía**: lo caliente
/// pasa a ser exactamente el top-k de cada consulta, el relleno max-rank reproduce el
/// ranking real y salen 0 sustituciones y 100% de acuerdo — números que parecen decir
/// "cache_route es gratis" cuando en realidad dicen "no había nada que sustituir". Por eso
/// el calentamiento usa otras consultas: es el escenario honesto —un working set heredado
/// de sesiones pasadas— y el único en que la telemetría tiene algo que informar.
async fn warm_up(store: &Mnemos) {
    let opts = RecallOptions {
        k: 5,
        touch: true,
        ..Default::default()
    };
    for q in prior_session_queries() {
        store.recall_facts(q, &opts).await.unwrap();
    }
}

/// Medido el 2026-07-27 (HashEmbedder, J=2, M=12, calentado con `prior_session_queries`):
///
/// ```text
/// recall  off 89%  →  on 75%      agree 70%   swap 30%   kl 2.83
/// ```
///
/// **El veredicto es que `cache_route` no sale a cuenta en este corpus**, y por eso viene
/// apagado. Catorce puntos de recall es un precio altísimo por la estabilidad de contexto,
/// y la telemetría dice exactamente de dónde sale: el 30% de los puestos los ocupa algo
/// que no estaba en el top-k real, y la KL de 2.83 confirma que lo desplazado no era
/// relleno del final sino masa de score de arriba.
///
/// Dos avisos para no sobreinterpretar el número:
///
/// - el corpus (20 facts) es **más pequeño que el pool** de candidatos, así que el
///   ranking "verdadero" ya ordena el almacén entero y el working set heredado compite
///   con todo — el mismo sesgo que documenta `semantic_pool_covers_whole_corpus`;
/// - con `HashEmbedder` el orden semántico es ruido determinista, no significado, así que
///   esto mide la **mecánica** del relleno, no si preferir lo residente ayuda con
///   embeddings reales.
///
/// Los suelos quedan fijados en lo medido: sirven para detectar que la mecánica cambió,
/// no para bendecir la opción. Antes de encenderla en producción hay que repetir esto con
/// el embedder ONNX y un corpus mayor que el pool.
const CACHE_ROUTE_FLOOR_AT_5: f32 = 0.75;
/// Acuerdo mínimo con el top-k verdadero antes de considerar que el relleno se
/// descontroló: por debajo, está reescribiendo el ranking en vez de estabilizarlo.
const CACHE_ROUTE_AGREE_FLOOR: f32 = 0.70;
/// Techo del daño: lo que `cache_route` puede costar frente al ranking real. Si un cambio
/// lo empeora más allá de esto, el test lo caza aunque el suelo absoluto se respete.
const CACHE_ROUTE_MAX_COST: f32 = 0.15;

/// Con `cache_route` apagado el recall **es** la búsqueda híbrida: mismo ranking, acuerdo
/// total, divergencia cero. Es la garantía de que la telemetría no miente sobre el caso
/// base y de que la opción es opt-in de verdad.
#[tokio::test]
async fn cache_route_off_is_the_plain_ranking() {
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d, store) = build_recall_store(Some(embedder)).await;
    let cases = eval_cases();
    warm_up(&store).await;

    let opts = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };
    for case in &cases {
        let plain = store.hybrid_search_facts(case.query, 5).await.unwrap();
        let r = store.recall_facts(case.query, &opts).await.unwrap();

        let a: Vec<&str> = plain.iter().map(|h| h.id.as_str()).collect();
        let b: Vec<&str> = r.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            a, b,
            "sin cache_route el recall debe ser el ranking híbrido"
        );
        assert_eq!(r.stats.agree, 1.0);
        assert_eq!(r.stats.swaps, 0);
        assert_eq!(r.stats.kl, 0.0);
    }
}

/// La medición que decide si `cache_route` sale a cuenta: recall, acuerdo, sustituciones
/// y divergencia, lado a lado con el ranking real sobre el mismo corpus.
#[tokio::test]
async fn cache_route_quality_cost() {
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let (_d, store) = build_recall_store(Some(embedder)).await;
    let cases = eval_cases();
    warm_up(&store).await;

    let off = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };
    let on = RecallOptions {
        cache_route: true,
        ..off.clone()
    };

    let recall_off = mean_recall_with(&store, &cases, &off).await;
    let recall_on = mean_recall_with(&store, &cases, &on).await;

    let mut agree = 0.0f32;
    let mut swap = 0.0f32;
    let mut kl = 0.0f32;
    let mut hot = 0usize;
    for case in &cases {
        let r = store.recall_facts(case.query, &on).await.unwrap();
        agree += r.stats.agree;
        swap += r.stats.swap_pct();
        kl += r.stats.kl;
        hot += r.stats.hot_hits;
    }
    let n = cases.len() as f32;
    let (agree, swap, kl) = (agree / n, swap / n, kl / n);

    println!("\n=== cache_route @k=5 (J=2, M=12, HashEmbedder) ===");
    println!(
        "recall  off {:>5.0}%   on {:>5.0}%",
        recall_off * 100.0,
        recall_on * 100.0
    );
    println!("agree   {:>5.0}%", agree * 100.0);
    println!("swap    {:>5.0}%", swap * 100.0);
    println!("kl      {kl:>5.3}");
    println!("hot_hits {hot} de {} puestos", cases.len() * 5);

    assert_floor("cache_route@5", recall_on, CACHE_ROUTE_FLOOR_AT_5);
    assert!(
        recall_off - recall_on <= CACHE_ROUTE_MAX_COST + 1e-3,
        "cache_route cuesta {:.0} puntos de recall (off {:.0}% → on {:.0}%), \
         el techo es {:.0}",
        (recall_off - recall_on) * 100.0,
        recall_off * 100.0,
        recall_on * 100.0,
        CACHE_ROUTE_MAX_COST * 100.0
    );
    assert!(
        agree >= CACHE_ROUTE_AGREE_FLOOR - 1e-3,
        "el acuerdo con el top-k verdadero cayó a {:.0}% (suelo {:.0}%): \
         cache_route está reescribiendo el ranking, no estabilizándolo",
        agree * 100.0,
        CACHE_ROUTE_AGREE_FLOOR * 100.0
    );
    assert!(
        kl >= 0.0 && kl.is_finite(),
        "la KL debe ser finita y no negativa, fue {kl}"
    );
}

/// El recall registra el uso y el uso cambia el ranking en la siguiente vuelta: eso es la
/// caché que aprende, y conviene tenerlo fijado porque es la diferencia entre `recall_*`
/// (con efectos) y `hybrid_search_*` (pura).
#[tokio::test]
async fn recall_records_usage() {
    let (_d, store) = build_recall_store(None).await;
    let opts = RecallOptions {
        k: 3,
        touch: true,
        ..Default::default()
    };
    let r = store.recall_facts("Colombia", &opts).await.unwrap();
    assert!(!r.hits.is_empty());

    let ids: Vec<String> = r.hits.iter().map(|h| h.id.clone()).collect();
    let heat = store
        .heat()
        .get_many(mnemos::FACTS_COLLECTION, &ids)
        .await
        .unwrap();
    assert_eq!(
        heat.len(),
        ids.len(),
        "todo lo devuelto debe quedar anotado"
    );

    // Y con `touch: false` no se anota nada nuevo.
    let quiet = RecallOptions {
        touch: false,
        ..opts.clone()
    };
    let before = store.heat().clock().await.unwrap();
    store.recall_facts("Colombia", &quiet).await.unwrap();
    assert_eq!(store.heat().clock().await.unwrap(), before);
}

// ─────────────────────────────────────────────────────────────────────────────
// Dedup — fixture propio, con las colisiones que el corpus de recall ya no tiene
// ─────────────────────────────────────────────────────────────────────────────

/// Facts con `(subject, predicate)` repetido a propósito: el upsert debe quedarse con
/// el último valor y no duplicar filas.
fn dedup_fixture() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("user", "prefiere", "Rust sobre Python"),
        ("user", "prefiere", "Neovim sobre VS Code"), // suplanta al anterior
        ("mnemos", "has", "a Cold layer for identity"),
        ("mnemos", "has", "a Warm layer for semantic facts"),
        ("mnemos", "has", "a Hot layer for episodes"), // suplanta a los dos anteriores
        ("user", "is_from", "Colombia"),
    ]
}

#[tokio::test]
async fn eval_dedup_no_duplicates() {
    let (_dir, store) = build_store(&dedup_fixture(), None).await;

    let by_subj = store.warm().by_subject("user").await.unwrap();
    let prefers: Vec<_> = by_subj
        .iter()
        .filter(|f| f.predicate == "prefiere")
        .collect();
    assert_eq!(
        prefers.len(),
        1,
        "debe haber exactamente 1 fact para (user, prefiere)"
    );
    assert!(
        prefers[0].object.contains("Neovim"),
        "el último upsert debería ganar, fue: {}",
        prefers[0].object
    );

    // 6 entradas → 3 únicas: (user,prefiere) 2→1, (mnemos,has) 3→1, (user,is_from) 1.
    let total = store.stats().await.unwrap().facts;
    assert_eq!(
        total, 3,
        "3 facts únicos esperados de 6 entradas, got {total}"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Procedencia — source_agent y trust_level se persisten y se devuelven
// ─────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn eval_provenance_roundtrip() {
    let (_dir, store) = build_recall_store(None).await;

    let mut f = Fact::new("project", "language", "Rust");
    f.source_session = Some("session-abc".into());
    f.source_agent = "mcp:test".into();
    f.trust_level = 0.95;
    store.upsert_fact(f).await.unwrap();

    let facts = store.warm().by_subject("project").await.unwrap();
    let stored = facts.iter().find(|f| f.predicate == "language").unwrap();
    assert_eq!(stored.source_session.as_deref(), Some("session-abc"));
    assert_eq!(stored.source_agent, "mcp:test");
    assert!((stored.trust_level - 0.95).abs() < 1e-4);
}

// ─────────────────────────────────────────────────────────────────────────────
// Core memory: dedup por content_hash
// ─────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn eval_core_dedup() {
    let (_dir, store) = build_recall_store(None).await;

    for imp in [0.6, 0.9, 0.7] {
        store
            .put_core("prefs", "el usuario prefiere Rust", imp)
            .await
            .unwrap();
    }

    let cores = store.cold().list_core(Some("prefs")).await.unwrap();
    assert_eq!(
        cores.len(),
        1,
        "debe haber solo 1 core memory por contenido idéntico"
    );
    assert!(
        (cores[0].importance - 0.9).abs() < 1e-4,
        "importance debería ser 0.9 (el max), fue {}",
        cores[0].importance
    );
}
