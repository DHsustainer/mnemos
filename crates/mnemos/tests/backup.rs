//! La copia de seguridad es coherente y la restauración no deja restos de la base vieja.

use mnemos::{backup, Fact, Mnemos, MnemosConfig};
use tempfile::TempDir;

async fn open(dir: &TempDir) -> Mnemos {
    Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap()
}

/// Con la base abierta y en WAL, lo último escrito aún no está en `mnemos.db`. La copia
/// tiene que llevárselo igual.
#[tokio::test]
async fn a_backup_taken_while_the_store_is_open_includes_the_latest_write() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;
    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();

    let out = TempDir::new().unwrap();
    let dst = out.path().join("copia.db");
    backup::backup(&dir.path().join("mnemos.db"), &dst)
        .await
        .unwrap();
    drop(store);

    let restored = TempDir::new().unwrap();
    std::fs::copy(&dst, restored.path().join("mnemos.db")).unwrap();
    let facts = open(&restored).await.warm().all().await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].object, "Rust");
}

#[tokio::test]
async fn a_backup_never_overwrites_an_existing_file() {
    let dir = TempDir::new().unwrap();
    let _store = open(&dir).await;
    let out = TempDir::new().unwrap();
    let dst = out.path().join("copia.db");
    std::fs::write(&dst, b"otra copia").unwrap();

    assert!(backup::backup(&dir.path().join("mnemos.db"), &dst)
        .await
        .is_err());
    assert_eq!(std::fs::read(&dst).unwrap(), b"otra copia");
}

#[tokio::test]
async fn a_file_that_is_not_a_mnemos_database_is_rejected() {
    let dir = TempDir::new().unwrap();
    let junk = dir.path().join("no-es-una-base.db");
    std::fs::write(&junk, b"esto no es SQLite, es un texto cualquiera").unwrap();
    assert!(backup::verify(&junk).await.is_err());
}

/// Restaurar aparta la base que había —con su WAL— y no deja que un WAL viejo se
/// reaplique sobre la base restaurada.
#[tokio::test]
async fn restore_sets_the_old_database_aside_with_its_wal() {
    // La copia: una base con un hecho.
    let source = TempDir::new().unwrap();
    let store = open(&source).await;
    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    let out = TempDir::new().unwrap();
    let copy = out.path().join("copia.db");
    backup::backup(&source.path().join("mnemos.db"), &copy)
        .await
        .unwrap();
    drop(store);

    // La base actual: otra, con otro hecho, y un WAL que no es de la copia.
    let live = TempDir::new().unwrap();
    let current = open(&live).await;
    current
        .warm()
        .upsert(Fact::new("user", "prefiere", "Go"))
        .await
        .unwrap();
    drop(current);
    let db = live.path().join("mnemos.db");
    std::fs::write(live.path().join("mnemos.db-wal"), b"wal de la base vieja").unwrap();

    let aside = backup::restore(&copy, &db, "prueba")
        .await
        .unwrap()
        .expect("había una base que apartar");

    assert!(aside.exists(), "la base anterior no se borra");
    assert!(
        !live.path().join("mnemos.db-wal").exists(),
        "el WAL viejo no puede quedar junto a la base restaurada"
    );
    let facts = open(&live).await.warm().all().await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].object, "Rust");
}

/// Una copia dañada no llega a tocar la base actual.
#[tokio::test]
async fn restoring_a_broken_copy_leaves_the_current_database_alone() {
    let live = TempDir::new().unwrap();
    let store = open(&live).await;
    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Go"))
        .await
        .unwrap();
    drop(store);
    let junk = live.path().join("rota.db");
    std::fs::write(&junk, b"basura").unwrap();

    assert!(
        backup::restore(&junk, &live.path().join("mnemos.db"), "prueba")
            .await
            .is_err()
    );
    let facts = open(&live).await.warm().all().await.unwrap();
    assert_eq!(facts[0].object, "Go");
}

/// La copia automática: una por día (repetir no hace otra), y la retención borra solo
/// copias automáticas antiguas, nunca las hechas a mano.
#[tokio::test]
async fn the_daily_backup_is_made_once_and_old_ones_are_rotated_out() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;
    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    let db = dir.path().join("mnemos.db");
    let out = TempDir::new().unwrap();
    let manual = out.path().join("mnemos-2020-01-01-antes-de-algo.db");
    std::fs::write(&manual, b"copia a mano").unwrap();

    let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    let first = backup::rotate(&db, out.path(), day("2026-11-01"), 2, 1)
        .await
        .unwrap();
    assert!(first.created.is_some());
    let again = backup::rotate(&db, out.path(), day("2026-11-01"), 2, 1)
        .await
        .unwrap();
    assert!(again.created.is_none(), "la de hoy ya estaba");

    // Tres semanas después, con 2 diarias y 1 semanal: de cinco copias quedan las dos
    // últimas y la más reciente de una semana anterior.
    for d in ["2026-11-02", "2026-11-20", "2026-11-21"] {
        backup::rotate(&db, out.path(), day(d), 2, 1).await.unwrap();
    }
    let last = backup::rotate(&db, out.path(), day("2026-11-22"), 2, 1)
        .await
        .unwrap();
    assert_eq!(
        last.removed.len(),
        1,
        "la del día 1 ya salió en la pasada anterior"
    );
    let kept: Vec<String> = backup::auto_backups(out.path())
        .into_iter()
        .map(|(d, _)| d.to_string())
        .collect();
    assert_eq!(kept, ["2026-11-22", "2026-11-21", "2026-11-02"]);
    assert!(manual.exists(), "las copias a mano no son de la retención");
}

/// El simulacro entero: copiar, perder datos, restaurar desde la copia automática y
/// volver a tener lo que había.
#[tokio::test]
async fn a_rotated_backup_restores_the_memory_it_was_taken_from() {
    let dir = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let db = dir.path().join("mnemos.db");
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
    {
        let store = open(&dir).await;
        store
            .warm()
            .upsert(Fact::new("user", "prefiere", "Rust"))
            .await
            .unwrap();
        backup::rotate(&db, out.path(), today, 7, 4).await.unwrap();
        // El desastre: después de la copia se pierde el hecho.
        let lost = store.warm().by_subject("user").await.unwrap();
        store.warm().delete(&lost[0].id).await.unwrap();
        assert!(store.warm().all().await.unwrap().is_empty());
        store.pool().close().await;
    }

    let (_, copy) = backup::auto_backups(out.path()).remove(0);
    backup::restore(&copy, &db, "simulacro").await.unwrap();

    let facts = open(&dir).await.warm().all().await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].object, "Rust");
}
