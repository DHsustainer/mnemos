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
use mnemos::{Fact, HashEmbedder, Mnemos, MnemosConfig};
use std::sync::Arc;
use tempfile::TempDir;

/// Un caso: la consulta y los textos que *deben* aparecer en el top-k.
struct Case {
    query: &'static str,
    expected: &'static [&'static str],
}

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

/// Normaliza para comparar: minúsculas y espacios colapsados.
fn norm(s: &str) -> String {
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
fn recall_at_k(results: &[String], expected: &[&str], k: usize) -> f32 {
    if expected.is_empty() {
        return 1.0;
    }
    let top: Vec<String> = results.iter().take(k).map(|s| norm(s)).collect();
    let found = expected.iter().filter(|e| top.contains(&norm(e))).count();
    found as f32 / expected.len() as f32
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
