//! Presupuesto de latencia del recall, medido y fijado como gate.
//!
//! La promesa del producto es "un binario, un SQLite, corriendo hasta en una Raspberry
//! Pi". Esa promesa no la sostiene una arquitectura, la sostiene un número que alguien
//! comprueba. Sin gate, el día que una consulta pase a hacer N+1 o a recorrer la tabla
//! entera, el recall se va a segundos y nadie se entera hasta que el agente va lento.
//!
//! # Qué se mide y qué no
//!
//! Aquí se mide el **motor**: SQLite, el KNN coseno y la fusión RRF, con `HashEmbedder`,
//! que es determinista y prácticamente gratis. El coste de calcular el embedding de la
//! consulta con el modelo ONNX real —unos 8 ms en esta máquina— se mide aparte, en
//! `eval_real_embedder.rs`, porque depende del modelo y de la CPU, no de Mnemos.
//!
//! Esta separación es deliberada: si el gate incluyera el modelo, una máquina lenta
//! haría fallar un test que no habla de una regresión de Mnemos. Lo que este gate
//! protege es lo que Mnemos sí controla.
//!
//! # Por qué el presupuesto es 100 ms y el margen enorme
//!
//! 100 ms es el presupuesto de producto: por debajo de eso, un recall dentro de un turno
//! de agente no se nota. Lo medido en esta máquina está dos órdenes de magnitud por
//! debajo, así que el gate no está para afinar milisegundos —eso sería garantizar flakes
//! en un runner cargado— sino para cazar el cambio que convierte microsegundos en
//! décimas de segundo. Ese es el fallo real y este test lo ve venir.

use mnemos::embeddings::Embedder;
use mnemos::{Fact, HashEmbedder, Mnemos, MnemosConfig, RecallOptions};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

mod common;

/// El presupuesto de producto. Un recall por encima de esto se nota dentro de un turno.
const BUDGET: Duration = Duration::from_millis(100);

/// Consultas de medición: mezcla de idiomas y longitudes, ninguna trivial.
const QUERIES: &[&str] = &[
    "layers of the memory engine",
    "base de datos embebida SQLite",
    "what language should I answer in",
    "vector similarity nearest neighbor cosine",
    "Colombia español inglés idiomas",
    "nadie más puede leer lo que guarda",
    "Rust programming language preference",
    "MCP model context protocol hermes",
];

/// Corpus de trabajo: los 65 facts del eval por encima del pool, más ruido hasta 500,
/// que es un orden de magnitud más de lo que tiene una memoria joven y sigue siendo
/// pequeño para SQLite. El KNN de Mnemos no usa índice aproximado: recorre todos los
/// vectores, así que el tamaño del corpus es exactamente la variable que importa.
async fn build_loaded_store(facts: usize) -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let store = Mnemos::open_with_embedder(cfg, Some(embedder))
        .await
        .unwrap();

    for (subj, pred, obj) in common::recall_corpus_large() {
        store.upsert_fact(Fact::new(subj, pred, obj)).await.unwrap();
    }
    let seeded = common::recall_corpus_large().len();
    for i in seeded..facts {
        store
            .upsert_fact(Fact::new(
                format!("ruido_{i}"),
                "es",
                format!("memoria de relleno número {i} sobre un tema cualquiera"),
            ))
            .await
            .unwrap();
    }
    for (category, content) in common::core_corpus() {
        store.put_core(category, content, 0.9).await.unwrap();
    }
    (dir, store)
}

/// Percentil sobre muestras ya ordenadas.
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx]
}

struct Report {
    p50: Duration,
    p95: Duration,
    max: Duration,
}

impl Report {
    fn of(mut samples: Vec<Duration>) -> Self {
        samples.sort();
        Self {
            p50: percentile(&samples, 0.50),
            p95: percentile(&samples, 0.95),
            max: *samples.last().unwrap(),
        }
    }
    fn print(&self, label: &str) {
        println!(
            "    {label:<28} p50 {:>7.2?}   p95 {:>7.2?}   max {:>7.2?}",
            self.p50, self.p95, self.max
        );
    }
}

/// Mide `iters` pasadas sobre todas las consultas, descartando una vuelta de calentamiento
/// (la primera toca páginas de SQLite que aún no están en caché y no representa el estado
/// estacionario, que es lo que vive un agente).
async fn measure<F, Fut>(iters: usize, mut op: F) -> Report
where
    F: FnMut(&'static str) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    for q in QUERIES {
        op(q).await;
    }
    let mut samples = Vec::with_capacity(iters * QUERIES.len());
    for _ in 0..iters {
        for q in QUERIES {
            let t = Instant::now();
            op(q).await;
            samples.push(t.elapsed());
        }
    }
    Report::of(samples)
}

fn assert_budget(label: &str, r: &Report) {
    assert!(
        r.p95 <= BUDGET,
        "{label}: p95 = {:?}, por encima del presupuesto de {:?}. \
         No es cuestión de afinar: algo pasó a costar dos órdenes de magnitud más.",
        r.p95,
        BUDGET
    );
}

/// El gate. Las cuatro rutas de lectura que un agente usa de verdad, con 500 memorias.
#[tokio::test]
async fn recall_stays_within_the_latency_budget() {
    let (_d, store) = build_loaded_store(500).await;
    let opts = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };

    println!("\n  Latencia del recall (500 facts, 35 core, HashEmbedder):");

    let keyword = measure(20, |q| async {
        store
            .warm()
            .search(&common::keywords_of(q), 5)
            .await
            .unwrap();
    })
    .await;
    keyword.print("keyword (FTS5)");

    let semantic = measure(20, |q| async {
        store.semantic_search_facts(q, 5).await.unwrap();
    })
    .await;
    semantic.print("semántica (KNN coseno)");

    let hybrid = measure(20, |q| async {
        store.hybrid_search_facts(q, 5).await.unwrap();
    })
    .await;
    hybrid.print("híbrido (RRF)");

    let recall = measure(20, |q| async {
        store.recall_facts(q, &opts).await.unwrap();
    })
    .await;
    recall.print("recall_facts (API pública)");

    let core = measure(20, |q| async {
        store.recall_core(q, &opts).await.unwrap();
    })
    .await;
    core.print("recall_core (Cold)");

    // Personalizar añade una consulta al modelo de usuario por recall. Se mide porque
    // una función que "solo reordena" puede salir cara igual si la lectura de rasgos se
    // hace mal, y esa es la clase de coste que aparece en producción y no en un test.
    store.user_model().set_learning_enabled(true).await.unwrap();
    for i in 0..20 {
        store
            .user_model()
            .observe(
                mnemos::user_model::TraitKind::Entity,
                &format!("entidad_{i}"),
                &format!("memoria de relleno número {i}"),
                &[format!("e{i}")],
                "extractor",
                0.8,
            )
            .await
            .unwrap();
    }
    let personal = RecallOptions {
        k: 5,
        touch: false,
        personalize: true,
        ..Default::default()
    };
    let con_modelo = measure(20, |q| async {
        store.recall_facts(q, &personal).await.unwrap();
    })
    .await;
    con_modelo.print("recall personalizado (20 rasgos)");

    println!("    presupuesto: p95 ≤ {BUDGET:?}\n");

    assert_budget("keyword", &keyword);
    assert_budget("semántica", &semantic);
    assert_budget("híbrido", &hybrid);
    assert_budget("recall_facts", &recall);
    assert_budget("recall_core", &core);
    assert_budget("recall personalizado", &con_modelo);
}

/// El KNN recorre **todos** los vectores, así que el coste crece con el corpus. Este test
/// mide la pendiente: multiplicar el corpus por 8 no puede multiplicar la latencia por
/// mucho más que eso. Si un día crece por 50, es que alguien metió trabajo por fila.
#[tokio::test]
async fn latency_grows_with_the_corpus_but_not_worse_than_linearly() {
    let (_d1, small) = build_loaded_store(125).await;
    let (_d2, large) = build_loaded_store(1000).await;

    let a = measure(15, |q| async {
        small.hybrid_search_facts(q, 5).await.unwrap();
    })
    .await;
    let b = measure(15, |q| async {
        large.hybrid_search_facts(q, 5).await.unwrap();
    })
    .await;

    println!("\n  Escalado del híbrido (corpus ×8):");
    a.print("125 facts");
    b.print("1000 facts");

    let ratio = b.p50.as_secs_f64() / a.p50.as_secs_f64().max(1e-9);
    println!("    factor p50: ×{ratio:.1} para ×8 de corpus\n");

    // El **ratio** es lo que se vigila aquí, no el tiempo absoluto: medido ×7.6 en release
    // y ×7.5 en debug, o sea que la pendiente no depende ni del perfil ni de la máquina.
    // El absoluto a 1000 facts sí depende de ambos (8 ms en release, 24 ms en debug en
    // esta máquina), así que gatearlo aquí sería pedirle a un runner cargado que no se
    // retrase — un flake garantizado que no habla de ninguna regresión. Del presupuesto
    // absoluto se encarga el test de arriba, con un tamaño de corpus realista.
    //
    // Margen amplio: se busca una explosión, no un 20% de más.
    assert!(
        ratio < 40.0,
        "multiplicar el corpus por 8 multiplicó la latencia por {ratio:.1}: eso no es \
         un KNN lineal, es trabajo por fila que no debería estar ahí"
    );
}
