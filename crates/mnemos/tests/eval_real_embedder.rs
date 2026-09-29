//! Cross-lingual recall evaluation using the real LocalEmbedder (ONNX model).
//!
//! Guards:
//!   - Feature `fastembed` must be enabled at compile time.
//!   - Env var `MNEMOS_EVAL_REAL=1` must be set at runtime.
#![cfg(feature = "fastembed")]
//!
//! Run:
//!   MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed \
//!     --test eval_real_embedder -- --nocapture
//!
//! First run downloads the model (~90 MB) to the HF cache; subsequent runs are instant.

use mnemos::embeddings::Embedder;
use mnemos::{Fact, Mnemos, MnemosConfig};
use std::sync::Arc;
use tempfile::TempDir;

mod common;

fn should_run() -> bool {
    std::env::var("MNEMOS_EVAL_REAL").as_deref() == Ok("1")
}

fn recall_at_k(results: &[String], expected: &[&str], k: usize) -> f32 {
    let top: Vec<String> = results.iter().take(k).map(|s| s.to_lowercase()).collect();
    let found = expected
        .iter()
        .filter(|e| {
            let e_low = e.to_lowercase();
            top.iter()
                .any(|r| r.contains(&e_low) || e_low.contains(r.as_str()))
        })
        .count();
    if expected.is_empty() {
        1.0
    } else {
        found as f32 / expected.len() as f32
    }
}

// ── shared corpus ─────────────────────────────────────────────────────────────

/// English-only facts used for ES→EN and monolingual EN tests.
fn corpus_en() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("user", "prefers", "Rust over other programming languages"),
        ("project", "stores", "data persistently in SQLite database"),
        (
            "mnemos",
            "has",
            "three memory layers for short and long term storage",
        ),
        ("user", "runs", "Linux on their laptop"),
        ("mnemos", "uses", "vector embeddings for semantic search"),
        ("user", "works", "with command line development tools"),
        ("user", "drinks", "coffee every morning as a daily habit"),
        (
            "tokio",
            "provides",
            "the async runtime for Rust applications",
        ),
        ("sqlite", "supports", "WAL mode for concurrent read access"),
        ("mnemos", "indexes", "notes and facts in a knowledge graph"),
    ]
}

/// Spanish-only facts used for EN→ES and monolingual ES tests.
fn corpus_es() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "usuario",
            "prefiere",
            "Rust por encima de otros lenguajes de programación",
        ),
        (
            "proyecto",
            "almacena",
            "datos de forma persistente en una base de datos SQLite",
        ),
        (
            "mnemos",
            "tiene",
            "tres capas de memoria para almacenamiento a corto y largo plazo",
        ),
        (
            "usuario",
            "utiliza",
            "Linux en su portátil como sistema operativo",
        ),
        (
            "mnemos",
            "emplea",
            "embeddings vectoriales para búsqueda semántica",
        ),
        (
            "usuario",
            "trabaja",
            "con herramientas de línea de comandos",
        ),
        ("usuario", "bebe", "café cada mañana como hábito diario"),
        (
            "tokio",
            "proporciona",
            "el runtime asíncrono para aplicaciones Rust",
        ),
        (
            "sqlite",
            "soporta",
            "modo WAL para acceso concurrente de lectura",
        ),
        (
            "mnemos",
            "indexa",
            "notas y hechos en un grafo de conocimiento",
        ),
    ]
}

/// Build a store seeded with the given facts. Uses LocalEmbedder when `with_embedder` is true.
#[cfg(feature = "fastembed")]
async fn build_real_store(facts: &[(&str, &str, &str)], with_embedder: bool) -> (TempDir, Mnemos) {
    use mnemos::embeddings::fastembed_local::LocalEmbedder;
    let embedder: Option<Arc<dyn Embedder>> = if with_embedder {
        match tokio::task::spawn_blocking(LocalEmbedder::new_default).await {
            Ok(Ok(e)) => Some(Arc::new(e)),
            Ok(Err(e)) => panic!("LocalEmbedder init failed: {e}"),
            Err(e) => panic!("spawn_blocking failed: {e}"),
        }
    } else {
        None
    };

    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: LocalEmbedder::DEFAULT_DIM,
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

// ─────────────────────────────────────────────────────────────────────────────
// Suite 0: la capa Cold con el modelo real
// ─────────────────────────────────────────────────────────────────────────────

/// Recall sobre **Cold/core** con el embedder ONNX de verdad.
///
/// Cold es la capa que el roadmap marca como PILAR —lo que el agente carga para saber
/// con quién habla— y no la evaluaba nadie: los evals medían Warm y punto. Una regresión
/// en `hybrid_search_core` pasaba verde.
///
/// El corpus y los casos son **los mismos** que mide `recall_eval.rs` con `HashEmbedder`
/// (viven en `tests/common`), así que las dos cifras son comparables y la diferencia
/// entre ellas es exactamente lo que aportan los embeddings reales. Las consultas son
/// paráfrasis y cruces de idioma —«what language should I answer in» contra «prefiere que
/// le hablen en español»—, es decir, casos donde el keyword no puede ganar.
#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_core_recall_real_embedder() {
    if !should_run() {
        eprintln!("SKIP eval_core_recall_real_embedder — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }
    use mnemos::embeddings::fastembed_local::LocalEmbedder;

    async fn core_store(with_embedder: bool) -> (TempDir, Mnemos) {
        use mnemos::embeddings::fastembed_local::LocalEmbedder;
        let embedder: Option<Arc<dyn Embedder>> = if with_embedder {
            match tokio::task::spawn_blocking(LocalEmbedder::new_default).await {
                Ok(Ok(e)) => Some(Arc::new(e)),
                Ok(Err(e)) => panic!("LocalEmbedder init failed: {e}"),
                Err(e) => panic!("spawn_blocking failed: {e}"),
            }
        } else {
            None
        };
        let dir = TempDir::new().unwrap();
        let cfg = MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            embedding_dim: LocalEmbedder::DEFAULT_DIM,
            ..Default::default()
        };
        let store = Mnemos::open_with_embedder(cfg, embedder).await.unwrap();
        for (category, content) in common::core_corpus() {
            store.put_core(category, content, 0.9).await.unwrap();
        }
        (dir, store)
    }

    let cases = common::core_cases();
    let (_d1, kw) = core_store(false).await;
    let (_d2, hy) = core_store(true).await;

    let mut kw_total = 0.0f32;
    let mut hy_total = 0.0f32;
    for case in &cases {
        let k_hits = kw.hybrid_search_core(case.query, 5).await.unwrap();
        let h_hits = hy.hybrid_search_core(case.query, 5).await.unwrap();
        let k_texts: Vec<String> = k_hits.iter().map(|h| h.text.clone()).collect();
        let h_texts: Vec<String> = h_hits.iter().map(|h| h.text.clone()).collect();
        let k = common::recall_at_k(&k_texts, case.expected, 5);
        let h = common::recall_at_k(&h_texts, case.expected, 5);
        println!(
            "  «{}»  keyword {:.0}%  híbrido {:.0}%",
            case.query,
            k * 100.0,
            h * 100.0
        );
        kw_total += k;
        hy_total += h;
    }
    let kw5 = kw_total / cases.len() as f32;
    let hy5 = hy_total / cases.len() as f32;
    println!(
        "\n  Cold/core con {} (pool 20, {} memorias):",
        LocalEmbedder::DEFAULT_MODEL_ID,
        common::core_corpus().len()
    );
    println!("    keyword@5 = {:.0}%", kw5 * 100.0);
    println!("    híbrido@5 = {:.0}%", hy5 * 100.0);

    assert!(
        hy5 >= CORE_REAL_HYBRID_FLOOR,
        "recall de Cold con el embedder real bajó a {:.0}%, el suelo es {:.0}%",
        hy5 * 100.0,
        CORE_REAL_HYBRID_FLOOR * 100.0
    );
    assert!(
        hy5 > kw5,
        "en un corpus de paráfrasis y cruce de idiomas, el híbrido ({:.0}%) tiene que \
         superar al keyword ({:.0}%); si no, los embeddings no están aportando nada",
        hy5 * 100.0,
        kw5 * 100.0
    );
}

/// Suelo de recall de Cold con el modelo real.
///
/// **Medido: 100%** (keyword 42%). El suelo se deja en 83% —cinco de seis casos— a
/// propósito: con seis casos, que uno cambie tras una actualización del modelo es una
/// señal para investigar, no necesariamente una regresión de Mnemos. Lo que no puede
/// pasar desapercibido es que los embeddings dejen de aportar, y de eso se encarga la
/// segunda aserción: el híbrido tiene que superar al keyword, pase lo que pase.
#[cfg(feature = "fastembed")]
const CORE_REAL_HYBRID_FLOOR: f32 = 0.83;

/// Latencia de un recall **como corre en producción**: con el modelo ONNX de verdad.
///
/// `tests/latency.rs` mide el motor —SQLite, KNN, RRF— con `HashEmbedder`, porque es lo
/// que Mnemos controla y lo que puede regresionar. Pero el número que vive un agente
/// incluye calcular el embedding de la consulta con el modelo real, que en esta máquina
/// son unos 8 ms y no depende de Mnemos sino de la CPU. Aquí se mide el total, que es la
/// cifra honesta para la promesa "por debajo de 100 ms".
///
/// No lleva `assert` de presupuesto a propósito: en el runner de CI el modelo tarda lo
/// que tarda, y convertir eso en un gate sería medir la máquina, no el producto.
#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_recall_latency_with_the_real_model() {
    if !should_run() {
        eprintln!("SKIP eval_recall_latency_with_the_real_model — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }
    use mnemos::RecallOptions;
    use std::time::Instant;

    let (_d, store) = build_real_store(&common::recall_corpus_large(), true).await;
    let opts = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };
    let queries = [
        "layers of the memory engine",
        "what language should I answer in",
        "base de datos embebida SQLite",
        "vector similarity nearest neighbor cosine",
    ];

    for q in &queries {
        store.recall_facts(q, &opts).await.unwrap(); // calentamiento
    }
    let mut samples = Vec::new();
    for _ in 0..10 {
        for q in &queries {
            let t = Instant::now();
            store.recall_facts(q, &opts).await.unwrap();
            samples.push(t.elapsed());
        }
    }
    samples.sort();
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() as f64 * 0.95) as usize];
    println!(
        "\n  recall_facts con {} ({} facts):\n    p50 {:.2?}   p95 {:.2?}   presupuesto de producto 100 ms\n",
        mnemos::embeddings::fastembed_local::LocalEmbedder::DEFAULT_MODEL_ID,
        common::recall_corpus_large().len(),
        p50,
        p95
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Suite 1: monolingual EN baseline — same language as corpus
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_monolingual_en_baseline() {
    if !should_run() {
        eprintln!("SKIP eval_monolingual_en_baseline — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }

    let cases: &[(&str, &[&str])] = &[
        (
            "programming language preference Rust",
            &["user prefers Rust over other programming languages"],
        ),
        (
            "database storage SQLite persistence",
            &[
                "project stores data persistently in SQLite database",
                "sqlite supports WAL mode for concurrent read access",
            ],
        ),
        (
            "memory layers short long term storage",
            &["mnemos has three memory layers for short and long term storage"],
        ),
        (
            "semantic search vector embeddings",
            &["mnemos uses vector embeddings for semantic search"],
        ),
        (
            "morning coffee daily habit",
            &["user drinks coffee every morning as a daily habit"],
        ),
        (
            "async runtime Rust applications tokio",
            &["tokio provides the async runtime for Rust applications"],
        ),
    ];

    let k = 5;
    let (_dir, store_kw) = build_real_store(&corpus_en(), false).await;
    let (_dir2, store_sem) = build_real_store(&corpus_en(), true).await;

    println!("\n=== MONOLINGUAL EN  recall@{k} — keyword vs hybrid ===");
    println!("{:<50} {:>8} {:>8}", "Query", "KW", "Hybrid");
    println!("{}", "-".repeat(70));

    let mut total_kw = 0.0f32;
    let mut total_hy = 0.0f32;

    for (query, expected) in cases {
        let kw_hits = store_kw.hybrid_search_facts(query, k).await.unwrap();
        let kw_texts: Vec<String> = kw_hits.iter().map(|h| h.text.clone()).collect();
        let rkw = recall_at_k(&kw_texts, expected, k);

        let hy_hits = store_sem.hybrid_search_facts(query, k).await.unwrap();
        let hy_texts: Vec<String> = hy_hits.iter().map(|h| h.text.clone()).collect();
        let rhy = recall_at_k(&hy_texts, expected, k);

        total_kw += rkw;
        total_hy += rhy;

        let mark = if rhy >= 1.0 {
            "✅"
        } else if rhy > 0.0 {
            "⚠️ "
        } else {
            "❌"
        };
        let q = if query.len() > 48 {
            &query[..48]
        } else {
            query
        };
        println!(
            "{mark} {:<48} {:>6.0}%  {:>6.0}%",
            q,
            rkw * 100.0,
            rhy * 100.0
        );
    }

    let n = cases.len() as f32;
    let avg_kw = total_kw / n;
    let avg_hy = total_hy / n;
    println!(
        "\nAvg recall@{k}  KW={:.0}%  Hybrid={:.0}%  Δ={:+.0}%",
        avg_kw * 100.0,
        avg_hy * 100.0,
        (avg_hy - avg_kw) * 100.0
    );

    // Monolingual with real model should be strong.
    assert!(
        avg_hy >= 0.5,
        "monolingual EN hybrid recall@{k} too low: {avg_hy:.2} (expected ≥ 0.50)"
    );
    assert!(avg_hy >= avg_kw - 0.1,
        "hybrid should not regress more than 10pp below keyword on monolingual: {avg_hy:.2} vs {avg_kw:.2}");
}

// ─────────────────────────────────────────────────────────────────────────────
// Suite 2: cross-lingual ES queries → EN corpus
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_cross_lingual_es_query_en_corpus() {
    if !should_run() {
        eprintln!("SKIP eval_cross_lingual_es_query_en_corpus — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }

    // Queries in Spanish; the indexed corpus is entirely in English.
    let cases: &[(&str, &[&str])] = &[
        (
            "lenguaje de programación favorito Rust",
            &["user prefers Rust over other programming languages"],
        ),
        (
            "base de datos local almacenamiento persistente",
            &["project stores data persistently in SQLite database"],
        ),
        (
            "capas de memoria corto y largo plazo",
            &["mnemos has three memory layers for short and long term storage"],
        ),
        (
            "búsqueda semántica vectorial",
            &["mnemos uses vector embeddings for semantic search"],
        ),
        (
            "café por la mañana hábito diario",
            &["user drinks coffee every morning as a daily habit"],
        ),
        (
            "runtime asíncrono aplicaciones Rust",
            &["tokio provides the async runtime for Rust applications"],
        ),
        (
            "sistema operativo Linux portátil",
            &["user runs Linux on their laptop"],
        ),
        (
            "herramientas línea de comandos desarrollo",
            &["user works with command line development tools"],
        ),
    ];

    let k = 5;
    let (_dir, store_kw) = build_real_store(&corpus_en(), false).await;
    let (_dir2, store_sem) = build_real_store(&corpus_en(), true).await;

    println!("\n=== CROSS-LINGUAL  ES query → EN corpus  recall@{k} ===");
    println!("{:<50} {:>8} {:>8}", "Query (ES)", "KW", "Hybrid");
    println!("{}", "-".repeat(70));

    let mut total_kw = 0.0f32;
    let mut total_hy = 0.0f32;

    for (query, expected) in cases {
        let kw_hits = store_kw.hybrid_search_facts(query, k).await.unwrap();
        let kw_texts: Vec<String> = kw_hits.iter().map(|h| h.text.clone()).collect();
        let rkw = recall_at_k(&kw_texts, expected, k);

        let hy_hits = store_sem.hybrid_search_facts(query, k).await.unwrap();
        let hy_texts: Vec<String> = hy_hits.iter().map(|h| h.text.clone()).collect();
        let rhy = recall_at_k(&hy_texts, expected, k);

        total_kw += rkw;
        total_hy += rhy;

        let mark = if rhy >= 1.0 {
            "✅"
        } else if rhy > 0.0 {
            "⚠️ "
        } else {
            "❌"
        };
        let q = if query.len() > 48 {
            &query[..48]
        } else {
            query
        };
        println!(
            "{mark} {:<48} {:>6.0}%  {:>6.0}%",
            q,
            rkw * 100.0,
            rhy * 100.0
        );
    }

    let n = cases.len() as f32;
    let avg_kw = total_kw / n;
    let avg_hy = total_hy / n;
    println!(
        "\nAvg recall@{k}  KW={:.0}%  Hybrid={:.0}%  Δ={:+.0}%",
        avg_kw * 100.0,
        avg_hy * 100.0,
        (avg_hy - avg_kw) * 100.0
    );

    // Keyword is expected to be near 0 (different language = no token overlap).
    // The real model should bridge the gap.
    println!(
        "  keyword cross-lingual recall: {:.0}% (expected near 0)",
        avg_kw * 100.0
    );
    assert!(avg_hy > avg_kw,
        "hybrid should outperform keyword on cross-lingual ES→EN (hybrid={avg_hy:.2} kw={avg_kw:.2})");
    assert!(
        avg_hy >= 0.3,
        "cross-lingual ES→EN hybrid recall@{k} too low: {avg_hy:.2} (expected ≥ 0.30)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Suite 3: cross-lingual EN queries → ES corpus
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_cross_lingual_en_query_es_corpus() {
    if !should_run() {
        eprintln!("SKIP eval_cross_lingual_en_query_es_corpus — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }

    // Queries in English; the indexed corpus is entirely in Spanish.
    let cases: &[(&str, &[&str])] = &[
        (
            "programming language preference Rust",
            &["usuario prefiere Rust por encima de otros lenguajes"],
        ),
        (
            "persistent database storage SQLite",
            &["proyecto almacena datos de forma persistente en una base de datos SQLite"],
        ),
        (
            "memory layers short long term",
            &["mnemos tiene tres capas de memoria para almacenamiento a corto y largo plazo"],
        ),
        (
            "vector semantic search embeddings",
            &["mnemos emplea embeddings vectoriales para búsqueda semántica"],
        ),
        (
            "coffee morning daily routine",
            &["usuario bebe café cada mañana como hábito diario"],
        ),
        (
            "async runtime Rust",
            &["tokio proporciona el runtime asíncrono para aplicaciones Rust"],
        ),
        (
            "Linux operating system laptop",
            &["usuario utiliza Linux en su portátil como sistema operativo"],
        ),
        (
            "command line tools developer",
            &["usuario trabaja con herramientas de línea de comandos"],
        ),
    ];

    let k = 5;
    let (_dir, store_kw) = build_real_store(&corpus_es(), false).await;
    let (_dir2, store_sem) = build_real_store(&corpus_es(), true).await;

    println!("\n=== CROSS-LINGUAL  EN query → ES corpus  recall@{k} ===");
    println!("{:<50} {:>8} {:>8}", "Query (EN)", "KW", "Hybrid");
    println!("{}", "-".repeat(70));

    let mut total_kw = 0.0f32;
    let mut total_hy = 0.0f32;

    for (query, expected) in cases {
        let kw_hits = store_kw.hybrid_search_facts(query, k).await.unwrap();
        let kw_texts: Vec<String> = kw_hits.iter().map(|h| h.text.clone()).collect();
        let rkw = recall_at_k(&kw_texts, expected, k);

        let hy_hits = store_sem.hybrid_search_facts(query, k).await.unwrap();
        let hy_texts: Vec<String> = hy_hits.iter().map(|h| h.text.clone()).collect();
        let rhy = recall_at_k(&hy_texts, expected, k);

        total_kw += rkw;
        total_hy += rhy;

        let mark = if rhy >= 1.0 {
            "✅"
        } else if rhy > 0.0 {
            "⚠️ "
        } else {
            "❌"
        };
        let q = if query.len() > 48 {
            &query[..48]
        } else {
            query
        };
        println!(
            "{mark} {:<48} {:>6.0}%  {:>6.0}%",
            q,
            rkw * 100.0,
            rhy * 100.0
        );
    }

    let n = cases.len() as f32;
    let avg_kw = total_kw / n;
    let avg_hy = total_hy / n;
    println!(
        "\nAvg recall@{k}  KW={:.0}%  Hybrid={:.0}%  Δ={:+.0}%",
        avg_kw * 100.0,
        avg_hy * 100.0,
        (avg_hy - avg_kw) * 100.0
    );

    println!(
        "  keyword cross-lingual recall: {:.0}% (expected near 0)",
        avg_kw * 100.0
    );
    assert!(avg_hy > avg_kw,
        "hybrid should outperform keyword on cross-lingual EN→ES (hybrid={avg_hy:.2} kw={avg_kw:.2})");
    assert!(
        avg_hy >= 0.3,
        "cross-lingual EN→ES hybrid recall@{k} too low: {avg_hy:.2} (expected ≥ 0.30)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Suite 4: mixed corpus (EN+ES) — realistic production scenario
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_mixed_corpus_recall() {
    if !should_run() {
        eprintln!("SKIP eval_mixed_corpus_recall — set MNEMOS_EVAL_REAL=1 to run");
        return;
    }

    // Production scenario: the KB has both EN and ES facts (user writes in both).
    // Queries arrive in either language — the model should find the relevant one.
    let mut mixed: Vec<(&str, &str, &str)> = Vec::new();
    mixed.extend_from_slice(&corpus_en());
    // For the mixed corpus, ES facts use different subjects to avoid UNIQUE(subj,pred) collisions.
    mixed.push((
        "music_hobby",
        "es",
        "usuario toca guitarra clásica como hobby",
    ));
    mixed.push((
        "ubicacion",
        "es",
        "usuario vive en Colombia, América del Sur",
    ));
    mixed.push((
        "frameworks",
        "es",
        "el proyecto usa axum y tower-http para HTTP",
    ));
    mixed.push((
        "cifrado",
        "es",
        "mnemos cifra datos sensibles con XChaCha20-Poly1305",
    ));
    mixed.push((
        "sincronizacion",
        "es",
        "mnemos sincroniza mediante repositorios git",
    ));

    let cases: &[(&str, &[&str])] = &[
        // EN query hitting ES fact
        (
            "classical guitar music instrument hobby",
            &["usuario toca guitarra clásica como hobby"],
        ),
        // ES query hitting EN fact
        (
            "almacenamiento vectorial búsqueda semántica",
            &["mnemos uses vector embeddings for semantic search"],
        ),
        // ES query hitting ES fact
        (
            "cifrado en reposo datos sensibles",
            &["mnemos cifra datos sensibles con XChaCha20-Poly1305"],
        ),
        // EN query hitting EN fact
        (
            "WAL concurrency SQLite journal",
            &["sqlite supports WAL mode for concurrent read access"],
        ),
        // Cross-language: EN query hitting ES fact
        (
            "git synchronization across machines",
            &["mnemos sincroniza mediante repositorios git"],
        ),
        // ES query hitting EN fact
        (
            "runtime asíncrono tokio",
            &["tokio provides the async runtime for Rust applications"],
        ),
    ];

    let k = 5;
    let (_dir, store_kw) = build_real_store(&mixed, false).await;
    let (_dir2, store_sem) = build_real_store(&mixed, true).await;

    println!("\n=== MIXED EN+ES corpus  recall@{k} ===");
    println!("{:<50} {:>8} {:>8}", "Query", "KW", "Hybrid");
    println!("{}", "-".repeat(70));

    let mut total_kw = 0.0f32;
    let mut total_hy = 0.0f32;

    for (query, expected) in cases {
        let kw_hits = store_kw.hybrid_search_facts(query, k).await.unwrap();
        let kw_texts: Vec<String> = kw_hits.iter().map(|h| h.text.clone()).collect();
        let rkw = recall_at_k(&kw_texts, expected, k);

        let hy_hits = store_sem.hybrid_search_facts(query, k).await.unwrap();
        let hy_texts: Vec<String> = hy_hits.iter().map(|h| h.text.clone()).collect();
        let rhy = recall_at_k(&hy_texts, expected, k);

        total_kw += rkw;
        total_hy += rhy;

        let mark = if rhy >= 1.0 {
            "✅"
        } else if rhy > 0.0 {
            "⚠️ "
        } else {
            "❌"
        };
        let q = if query.len() > 48 {
            &query[..48]
        } else {
            query
        };
        println!(
            "{mark} {:<48} {:>6.0}%  {:>6.0}%",
            q,
            rkw * 100.0,
            rhy * 100.0
        );
    }

    let n = cases.len() as f32;
    let avg_kw = total_kw / n;
    let avg_hy = total_hy / n;
    println!(
        "\nAvg recall@{k}  KW={:.0}%  Hybrid={:.0}%  Δ={:+.0}%",
        avg_kw * 100.0,
        avg_hy * 100.0,
        (avg_hy - avg_kw) * 100.0
    );

    assert!(
        avg_hy >= 0.3,
        "mixed corpus hybrid recall@{k} too low: {avg_hy:.2} (expected ≥ 0.30)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Smoke test (no MNEMOS_EVAL_REAL required): verifies the LocalEmbedder
// struct and spawn_blocking wiring compile and are accessible from tests.
// Does NOT initialize the real model.
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_local_embedder_constants_accessible() {
    // Just verify the constants are what we expect — no network/model required.
    assert_eq!(
        mnemos::embeddings::fastembed_local::LocalEmbedder::DEFAULT_DIM,
        384
    );
    assert_eq!(
        mnemos::embeddings::fastembed_local::LocalEmbedder::DEFAULT_MODEL_ID,
        "Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8"
    );
}

/// Huella de memoria y calidad del modelo de embeddings, completo contra cuantizado.
///
/// Se ejecuta una vez por modelo, en procesos separados (`MNEMOS_EVAL_MODEL=full|q`),
/// porque medir los dos en el mismo proceso mezclaría su memoria. Imprime la RAM que
/// cuesta cargar el modelo y el recall sobre el mismo corpus de Cold que fija el suelo de
/// calidad: una optimización de memoria que empeore el recall no es una optimización.
#[cfg(feature = "fastembed")]
#[tokio::test]
async fn eval_model_footprint() {
    if !should_run() || std::env::var("MNEMOS_EVAL_MODEL").is_err() {
        eprintln!("SKIP eval_model_footprint — MNEMOS_EVAL_REAL=1 MNEMOS_EVAL_MODEL=full|q");
        return;
    }
    use mnemos::embeddings::fastembed_local::LocalEmbedder;
    fn rss_mb() -> f64 {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
            })
            .unwrap_or(0.0)
            / 1024.0
    }
    let which = std::env::var("MNEMOS_EVAL_MODEL").unwrap();
    let model = if which == "q" {
        fastembed::EmbeddingModel::ParaphraseMLMiniLML12V2Q
    } else {
        fastembed::EmbeddingModel::ParaphraseMLMiniLML12V2
    };
    let before = rss_mb();
    let t = std::time::Instant::now();
    let emb = if which == "int8" {
        // El int8 publicado por Xenova, con el tokenizer del modelo completo.
        let onnx = std::env::var("MNEMOS_EVAL_ONNX").expect("MNEMOS_EVAL_ONNX=ruta al .onnx");
        let tok = std::env::var("MNEMOS_EVAL_TOKENIZER").expect("MNEMOS_EVAL_TOKENIZER=dir");
        tokio::task::spawn_blocking(move || {
            LocalEmbedder::from_onnx_file(
                std::path::Path::new(&onnx),
                std::path::Path::new(&tok),
                "Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8",
                384,
            )
        })
        .await
        .unwrap()
        .unwrap()
    } else {
        tokio::task::spawn_blocking(move || LocalEmbedder::new_with(model, 384))
            .await
            .unwrap()
            .unwrap()
    };
    let load_ms = t.elapsed().as_millis();
    let loaded = rss_mb();

    let dir = TempDir::new().unwrap();
    let store = Mnemos::open_with_embedder(
        MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            embedding_dim: 384,
            ..Default::default()
        },
        Some(Arc::new(emb)),
    )
    .await
    .unwrap();
    let t = std::time::Instant::now();
    for (category, content) in common::core_corpus() {
        store.put_core(category, content, 0.9).await.unwrap();
    }
    let per_embed_ms = t.elapsed().as_millis() as f64 / common::core_corpus().len() as f64;
    let mut total = 0.0f32;
    for case in common::core_cases() {
        let hits = store.hybrid_search_core(case.query, 5).await.unwrap();
        let texts: Vec<String> = hits.iter().map(|h| h.text.clone()).collect();
        total += common::recall_at_k(&texts, case.expected, 5);
    }
    let recall = total / common::core_cases().len() as f32;
    let after = rss_mb();
    println!(
        "\n  modelo={which}  RAM: +{:.0} MB al cargar, +{:.0} MB tras embeber (total proceso {:.0} MB)  \
         carga {load_ms} ms  {per_embed_ms:.1} ms/embed  recall Cold@5 = {:.0}%\n",
        loaded - before,
        after - before,
        after,
        recall * 100.0
    );
}
