//! Escritura concurrente real contra el mismo fichero SQLite.
//!
//! El resto de tests de integración abren una `Mnemos` y la usan en serie — nunca
//! prueban lo que pasa cuando dos escrituras llegan al mismo tiempo. En la app de
//! escritorio eso sí pasa: el consolidador de fondo, un `reindex`/`decay` manual desde
//! Maintenance, y la propia GUI pueden escribir a la vez sobre el mismo `.db`. SQLite en
//! modo WAL permite un escritor a la vez y hace esperar (no fallar) a los demás durante
//! `busy_timeout` — la garantía que estos tests verifican de verdad, no solo documentan.
//!
//! Dos escenarios, porque no son lo mismo:
//! - Varias tareas de tokio compartiendo la misma `Mnemos` (mismo `SqlitePool`, hasta 5
//!   conexiones): es el caso normal dentro de un solo proceso.
//! - Dos `Mnemos` independientes — cada una con su propio pool y sus propias conexiones —
//!   abiertas sobre el mismo fichero: la aproximación más fiel a "dos procesos", que es
//!   el caso que de verdad puede tirar "database is locked" si `busy_timeout` no está.

use mnemos::{Episode, Fact, Mnemos, MnemosConfig, Role};
use tempfile::TempDir;

fn config_at(dir: &TempDir) -> MnemosConfig {
    MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    }
}

const TASKS: usize = 16;
const WRITES_PER_TASK: usize = 25;

/// Varias tareas escribiendo facts + episodios a la vez sobre la misma `Mnemos`
/// (mismo pool). Ninguna escritura debe perderse ni fallar por bloqueo.
#[tokio::test]
async fn concurrent_writers_on_the_same_pool_all_land() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(config_at(&dir)).await.expect("open mnemos");

    let handles: Vec<_> = (0..TASKS)
        .map(|t| {
            let store = store.clone();
            tokio::spawn(async move {
                for i in 0..WRITES_PER_TASK {
                    // `upsert_fact` hace UPSERT sobre (subject, predicate) — el predicate
                    // tiene que variar por escritura, o cada tarea colapsaría sus 25
                    // escrituras en 1 sola fila y el test contaría bloqueos con el número
                    // equivocado.
                    store
                        .upsert_fact(Fact::new(
                            format!("writer-{t}"),
                            format!("wrote-{i}"),
                            format!("item-{i}"),
                        ))
                        .await
                        .unwrap_or_else(|e| panic!("writer {t} write {i} failed: {e}"));
                    store
                        .hot()
                        .append(Episode::new(
                            format!("session-{t}"),
                            Role::User,
                            format!("mensaje {i} de {t}"),
                        ))
                        .await
                        .unwrap_or_else(|e| panic!("writer {t} episode {i} failed: {e}"));
                }
            })
        })
        .collect();

    for handle in handles {
        handle.await.expect("writer task panicked");
    }

    let stats = store.stats().await.unwrap();
    assert_eq!(stats.facts, (TASKS * WRITES_PER_TASK) as i64);
    assert_eq!(stats.episodes, (TASKS * WRITES_PER_TASK) as i64);
}

/// Dos `Mnemos` distintas — dos pools, dos conjuntos de conexiones SQLite — abiertas
/// sobre el mismo fichero y escribiendo a la vez. Simula dos procesos, no dos tareas
/// del mismo proceso: es el caso que de verdad depende de `busy_timeout` en vez del
/// serializado que ya da compartir un `SqlitePool` dentro de un proceso.
#[tokio::test]
async fn two_independent_pools_on_the_same_file_do_not_lock_each_other_out() {
    let dir = TempDir::new().unwrap();
    let cfg = config_at(&dir);
    let store_a = Mnemos::open(cfg.clone()).await.expect("open mnemos (a)");
    let store_b = Mnemos::open(cfg).await.expect("open mnemos (b)");

    let write_all = |store: Mnemos, label: &'static str| {
        tokio::spawn(async move {
            for i in 0..WRITES_PER_TASK {
                store
                    .upsert_fact(Fact::new(label, format!("wrote-{i}"), format!("item-{i}")))
                    .await
                    .unwrap_or_else(|e| panic!("{label} write {i} failed: {e}"));
            }
        })
    };

    let (ra, rb) = tokio::join!(
        write_all(store_a.clone(), "process-a"),
        write_all(store_b.clone(), "process-b"),
    );
    ra.expect("process-a task panicked");
    rb.expect("process-b task panicked");

    // Cualquiera de las dos ve el fichero completo: no hay caché de escritor por pool.
    let stats = store_a.stats().await.unwrap();
    assert_eq!(stats.facts, (2 * WRITES_PER_TASK) as i64);
}

/// Lecturas concurrentes con una escritura de fondo continua no deben ver errores ni
/// bloquearse — WAL permite lectores mientras hay un escritor activo.
#[tokio::test]
async fn readers_are_not_blocked_by_a_concurrent_writer() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(config_at(&dir)).await.expect("open mnemos");

    for i in 0..5 {
        store
            .upsert_fact(Fact::new("seed", "n", format!("{i}")))
            .await
            .unwrap();
    }

    let writer = {
        let store = store.clone();
        tokio::spawn(async move {
            for i in 0..WRITES_PER_TASK {
                store
                    .upsert_fact(Fact::new("bg-writer", "wrote", format!("item-{i}")))
                    .await
                    .unwrap_or_else(|e| panic!("background write {i} failed: {e}"));
            }
        })
    };

    let readers: Vec<_> = (0..TASKS)
        .map(|_| {
            let store = store.clone();
            tokio::spawn(async move {
                for _ in 0..WRITES_PER_TASK {
                    store
                        .warm()
                        .by_subject("seed")
                        .await
                        .unwrap_or_else(|e| panic!("read failed: {e}"));
                }
            })
        })
        .collect();

    writer.await.expect("writer task panicked");
    for handle in readers {
        handle.await.expect("reader task panicked");
    }
}
