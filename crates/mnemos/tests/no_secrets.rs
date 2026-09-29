//! Regla del producto: Mnemos no guarda claves, contraseñas ni tokens. Cuando hacen
//! falta, se piden.
//!
//! Este test no pregunta a la API si redacta: escribe secretos por **todos** los caminos
//! de entrada y luego lee el fichero SQLite **en crudo**, tabla por tabla. Lo que importa
//! no es lo que devuelve una función, es lo que queda en el disco — y la tabla de vectores
//! guarda su texto en claro incluso con el cifrado activado.

use mnemos::user_model::TraitKind;
use mnemos::{Episode, Fact, HashEmbedder, Mnemos, MnemosConfig, Role};
use std::sync::Arc;
use tempfile::TempDir;

const SECRETOS: &[&str] = &[
    "sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z",
    "Password12@*",
    "hunter2024x",
    "S3cr3t!pass",
    "ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AB",
];

/// Todo el texto de todas las tablas con contenido, leído del fichero sin pasar por Mnemos.
async fn disco(store: &Mnemos) -> String {
    let mut all = String::new();
    for (tabla, cols) in [
        ("episodes", "content"),
        ("facts", "subject || ' ' || predicate || ' ' || object"),
        ("core_memories", "content"),
        ("brain_notes", "title || ' ' || content"),
        ("vec_items", "text"),
        ("user_traits", "trait_value"),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!("SELECT {cols} FROM {tabla}"))
            .fetch_all(store.pool())
            .await
            .unwrap();
        for r in rows {
            all.push_str(&r);
            all.push('\n');
        }
    }
    all
}

#[tokio::test]
async fn ningun_camino_de_escritura_deja_un_secreto_en_disco() {
    let dir = TempDir::new().unwrap();
    // Con embedder, para que también se escriba la tabla de vectores.
    let store = Mnemos::open_with_embedder(
        MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            embedding_dim: 64,
            ..Default::default()
        },
        Some(Arc::new(HashEmbedder::new(64))),
    )
    .await
    .unwrap();

    // Hot: lo que graban los hooks en cada conversación.
    store
        .hot()
        .append(Episode::new(
            "s",
            Role::User,
            "mi clave de openai es sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z",
        ))
        .await
        .unwrap();
    // Warm: hechos (consolidador, MCP, segundo cerebro).
    store
        .upsert_fact(Fact::new("servidor", "config", "password: Password12@*"))
        .await
        .unwrap();
    // Cold: memorias core (y su vector).
    store
        .put_core("infra", "la contraseña de la base es hunter2024x", 0.9)
        .await
        .unwrap();
    // Grafo: notas.
    store
        .brain()
        .create_note(
            "conexión",
            "postgres://admin:S3cr3t!pass@db.interno:5432/app",
            vec![],
        )
        .await
        .unwrap();
    // Modelo de usuario.
    store.user_model().set_learning_enabled(true).await.unwrap();
    store
        .user_model()
        .observe(
            TraitKind::Preference,
            "token_github",
            "token: ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AB",
            &["e1".into()],
            "extractor",
            0.9,
        )
        .await
        .unwrap();

    let crudo = disco(&store).await;
    for s in SECRETOS {
        assert!(
            !crudo.contains(s),
            "el secreto {s:?} llegó al disco. Contenido:\n{crudo}"
        );
    }
    // Y se sabe que había algo, que es lo que permite pedirlo cuando haga falta.
    assert!(crudo.contains("[REDACTADO"), "{crudo}");
    // El contexto útil se conserva: el host de la URL no es un secreto.
    assert!(crudo.contains("db.interno"), "{crudo}");
}

/// Lo que entró **antes** de que existiera el filtro también se limpia. Se escribe por SQL
/// directo, saltándose la frontera, que es exactamente la situación de una base que ya
/// tenía secretos.
#[tokio::test]
async fn redact_stored_limpia_lo_que_entro_antes_del_filtro() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap();
    let f = store
        .upsert_fact(Fact::new("doc", "dice", "texto limpio"))
        .await
        .unwrap();
    sqlx::query("UPDATE facts SET object = 'DB_PASSWORD=Password12@*' WHERE id = ?1")
        .bind(&f.id)
        .execute(store.pool())
        .await
        .unwrap();

    // En seco: cuenta, no toca.
    let seco = store.redact_stored(false).await.unwrap();
    assert_eq!(seco.total, 1);
    assert!(!seco.applied);
    assert!(
        disco(&store).await.contains("Password12@*"),
        "en seco no se escribe"
    );

    // Aplicado: limpio, e idempotente.
    let r = store.redact_stored(true).await.unwrap();
    assert_eq!(r.total, 1);
    assert!(!disco(&store).await.contains("Password12@*"));
    assert_eq!(
        store.redact_stored(true).await.unwrap().total,
        0,
        "segunda pasada: nada"
    );
}

/// Redactar tiene que borrar el secreto del **fichero**, no solo de la fila: SQLite deja
/// los bytes de lo reescrito en el disco salvo con `secure_delete`.
#[tokio::test]
async fn lo_redactado_no_queda_en_el_fichero() {
    let dir = tempfile::TempDir::new().unwrap();
    let m = mnemos::Mnemos::open(mnemos::MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap();
    // Entra sin redactar a propósito, como lo habría hecho una versión anterior, entre
    // muchas filas: el resto queda en el hueco libre de una página que sigue viva.
    let secreto = "Zq8vLm2Pk7Xw4Rt9Hy";
    for i in 0..200 {
        let object = if i == 100 {
            format!("password: {secreto}")
        } else {
            format!("nota {i}: {}", "texto de relleno ".repeat(12))
        };
        sqlx::query(
            "INSERT INTO facts (id, subject, predicate, object, confidence, source_episodes,
                                created_at, updated_at)
             VALUES (?1, ?2, 'p', ?3, 1.0, '[]', datetime('now'), datetime('now'))",
        )
        .bind(format!("f{i}"))
        .bind(format!("s{i}"))
        .bind(object)
        .execute(m.warm().pool_for_tests())
        .await
        .unwrap();
    }
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(m.warm().pool_for_tests())
        .await
        .unwrap();

    m.redact_stored(true).await.unwrap();
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(m.warm().pool_for_tests())
        .await
        .unwrap();

    let mut bytes = std::fs::read(dir.path().join("mnemos.db")).unwrap();
    if let Ok(wal) = std::fs::read(dir.path().join("mnemos.db-wal")) {
        bytes.extend(wal);
    }
    let found = bytes
        .windows(secreto.len())
        .any(|w| w == secreto.as_bytes());
    assert!(!found, "el secreto sigue en los bytes del fichero");
}
