//! Abrir con esta versión una base creada por la primera: el caso más delicado de un
//! producto de memoria es actualizar a alguien que ya tiene datos.

use mnemos::{Mnemos, MnemosConfig, Role};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};
use tempfile::TempDir;

/// El esquema tal como lo creaba la primera versión, con datos dentro.
async fn database_from_the_first_version(dir: &TempDir) {
    let mut conn = SqliteConnectOptions::new()
        .filename(dir.path().join("mnemos.db"))
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/001_initial.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    let old = chrono::Utc::now() - chrono::Duration::days(40);
    sqlx::query(
        "INSERT INTO facts (id, subject, predicate, object, confidence, source_episodes,
                            created_at, updated_at)
         VALUES ('f1', 'user', 'prefiere', 'Rust', 0.9, '[]', ?1, ?1),
                ('f2', 'user', 'vive en', 'Medellín', 1.0, NULL, ?1, ?1)",
    )
    .bind(old)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO episodes (id, session_id, role, content, created_at, expires_at)
         VALUES ('e1', 'default', 'user', 'una conversación antigua', ?1, ?1)",
    )
    .bind(old)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO core_memories (id, category, content, importance)
         VALUES ('c1', 'identity', 'Daniel es desarrollador', 0.9)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
}

async fn open(dir: &TempDir) -> mnemos::Result<Mnemos> {
    Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
}

async fn user_version(store: &Mnemos) -> i64 {
    let (v,): (i64,) = sqlx::query_as("PRAGMA user_version")
        .fetch_one(store.pool())
        .await
        .unwrap();
    v
}

#[tokio::test]
async fn a_database_from_the_first_version_opens_with_everything_it_had() {
    let dir = TempDir::new().unwrap();
    database_from_the_first_version(&dir).await;

    let store = open(&dir).await.expect("la base antigua tiene que abrir");

    let mut facts = store.warm().all().await.unwrap();
    facts.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(facts.len(), 2);
    assert_eq!(
        (facts[0].object.as_str(), facts[1].object.as_str()),
        ("Rust", "Medellín")
    );
    assert!((facts[0].confidence - 0.9).abs() < 0.001);

    let episodes = store.hot().recent("default", 10).await.unwrap();
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0].role, Role::User);
    assert_eq!(store.cold().list_core(None).await.unwrap().len(), 1);
    assert_eq!(user_version(&store).await, mnemos::SCHEMA_VERSION);

    // Y lo nuevo funciona sobre ella: decaer no destruye, y se puede escribir.
    for _ in 0..3 {
        store.decay_facts(false).await.unwrap();
    }
    let rust = store.warm().get("f1").await.unwrap().unwrap();
    assert!((rust.confidence - 0.9).abs() < 0.001, "{}", rust.confidence);
    store
        .upsert_fact(mnemos::Fact::new("user", "usa", "SQLite"))
        .await
        .unwrap();
}

/// Abrirla otra vez no repite migraciones ni cambia nada.
#[tokio::test]
async fn reopening_a_migrated_database_changes_nothing() {
    let dir = TempDir::new().unwrap();
    database_from_the_first_version(&dir).await;
    drop(open(&dir).await.unwrap());

    let store = open(&dir).await.unwrap();
    assert_eq!(store.warm().all().await.unwrap().len(), 2);
    assert_eq!(user_version(&store).await, mnemos::SCHEMA_VERSION);
}

/// Un binario no abre una base de una versión posterior: escribiría sin conocer su esquema.
#[tokio::test]
async fn a_database_from_a_newer_version_is_refused() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await.unwrap();
    sqlx::query(&format!(
        "PRAGMA user_version = {}",
        mnemos::SCHEMA_VERSION + 1
    ))
    .execute(store.pool())
    .await
    .unwrap();
    drop(store);

    let err = open(&dir).await.err().expect("debe negarse").to_string();
    assert!(err.contains("más nueva"), "{err}");
}
