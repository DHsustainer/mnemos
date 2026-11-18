use mnemos::cipher::Cipher;
use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::embeddings::Embedder;
use mnemos::{Episode, Fact, HashEmbedder, Mnemos, MnemosConfig, Role};
use tempfile::TempDir;

async fn fresh() -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let store = Mnemos::open(cfg).await.expect("open mnemos");
    (dir, store)
}

#[tokio::test]
async fn hot_append_and_recent() {
    let (_d, store) = fresh().await;
    for i in 0..5 {
        store
            .hot()
            .append(Episode::new("s1", Role::User, format!("hello {i}")))
            .await
            .unwrap();
    }
    let recent = store.hot().recent("s1", 10).await.unwrap();
    assert_eq!(recent.len(), 5);
    assert_eq!(recent.last().unwrap().content, "hello 4");
}

#[tokio::test]
async fn warm_upsert_and_query() {
    let (_d, store) = fresh().await;
    let f = Fact::new("user", "name", "Daniel");
    let id = f.id.clone();
    store.warm().upsert(f).await.unwrap();
    let facts = store.warm().by_subject("user").await.unwrap();
    assert!(facts.iter().any(|f| f.id == id));
}

#[tokio::test]
async fn warm_keyword_search() {
    let (_d, store) = fresh().await;
    store
        .warm()
        .upsert(Fact::new("user", "name", "Daniel"))
        .await
        .unwrap();
    store
        .warm()
        .upsert(Fact::new("user", "prefers", "Rust over Python"))
        .await
        .unwrap();
    store
        .warm()
        .upsert(Fact::new("project", "is", "Mnemos"))
        .await
        .unwrap();

    let hits = store
        .warm()
        .search(&["rust".into(), "user".into()], 5)
        .await
        .unwrap();
    assert!(hits.iter().any(|f| f.object.contains("Rust")));
    assert!(hits.iter().any(|f| f.subject == "user"));
}

#[tokio::test]
async fn cold_identity_and_core() {
    let (_d, store) = fresh().await;
    store
        .cold()
        .set_identity("mnemos", Some("be useful"))
        .await
        .unwrap();
    let got = store.cold().get_identity("mnemos").await.unwrap().unwrap();
    assert_eq!(got.soul.as_deref(), Some("be useful"));
    let cm = store
        .cold()
        .put_core("preferences", "uses Rust", 0.9)
        .await
        .unwrap();
    assert_eq!(cm.category, "preferences");
    let all = store.cold().list_core(None).await.unwrap();
    assert!(all.iter().any(|c| c.content == "uses Rust"));
}

#[tokio::test]
async fn cold_search_core() {
    let (_d, store) = fresh().await;
    store
        .cold()
        .put_core("preferences", "the user prefers Rust", 0.9)
        .await
        .unwrap();
    store
        .cold()
        .put_core("identity", "name is Daniel", 0.95)
        .await
        .unwrap();
    let hits = store
        .cold()
        .search_core(&["daniel".into()], 5)
        .await
        .unwrap();
    assert!(hits.iter().any(|c| c.content.contains("Daniel")));
}

#[tokio::test]
async fn sessions_and_skills() {
    let (_d, store) = fresh().await;
    store.sessions().upsert("s1", Some("work")).await.unwrap();
    store.sessions().upsert("s2", None).await.unwrap();
    let list = store.sessions().list().await.unwrap();
    assert_eq!(list.len(), 2);

    store
        .sessions()
        .activate_skill("s1", "coding/rust-reviewer")
        .await
        .unwrap();
    store
        .sessions()
        .activate_skill("s1", "coding/rust-reviewer")
        .await
        .unwrap(); // idempotent
    let active = store.sessions().active_skills("s1").await.unwrap();
    assert_eq!(active.len(), 1);

    store
        .sessions()
        .deactivate_skill("s1", "coding/rust-reviewer")
        .await
        .unwrap();
    let active = store.sessions().active_skills("s1").await.unwrap();
    assert!(active.is_empty());
}

#[tokio::test]
async fn consolidator_extracts_heuristic_fact() {
    let (_d, store) = fresh().await;
    let mut ep = Episode::new("s1", Role::User, "my name is Daniel");
    ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    store.hot().append(ep).await.unwrap();

    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
    let report = c.run_once().await.unwrap();
    assert_eq!(report.facts_created, 1);
    assert!(report.episodes_archived >= 1);
}

// ─────────────────────────────────────────────────────────────────────────────
// Calor de uso — promoción por evidencia medida
// ─────────────────────────────────────────────────────────────────────────────

/// Dispara un ciclo de consolidación con un episodio expirado que el sintetizador
/// heurístico ignora: así el ciclo corre entero sin crear facts que ensucien el conteo.
async fn expired_noop_episode(store: &Mnemos, session: &str) {
    let mut ep = Episode::new(session, Role::User, "buenos días");
    ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    store.hot().append(ep).await.unwrap();
}

/// La regla que añade el calor: un fact de un solo origen no se promociona por muy
/// seguro que sea, pero sí en cuanto el recall lo devuelve una y otra vez. Es la
/// diferencia entre "se dijo dos veces" y "hizo falta tres veces".
#[tokio::test]
async fn heat_promotes_a_fact_that_a_single_source_would_not() {
    let (_d, store) = fresh().await;
    let fact = store.learn_fact("user", "prefiere", "Rust").await.unwrap();
    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);

    // Control: confianza 1.0 pero un solo origen y cero uso → no promociona.
    expired_noop_episode(&store, "s1").await;
    let report = c.run_once().await.unwrap();
    assert_eq!(
        report.cores_promoted, 0,
        "sin episodios múltiples ni uso medido no hay evidencia que promocionar"
    );

    // El recall lo devuelve tres veces: uso medido por encima del umbral.
    for _ in 0..3 {
        store
            .heat()
            .touch(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
            .await
            .unwrap();
    }

    expired_noop_episode(&store, "s2").await;
    let report = c.run_once().await.unwrap();
    assert_eq!(report.cores_promoted, 1, "el uso medido debe promocionarlo");

    let cores = store.cold().list_core(Some("consolidated")).await.unwrap();
    assert!(cores.iter().any(|c| c.content.contains("Rust")));
}

/// El enfriamiento cierra el ciclo, no lo abre. Si se enfriara primero, este mismo fact
/// —tocado justo por encima del umbral— llegaría a la promoción con el calor ya partido
/// por la mitad y no entraría: el umbral declarado valdría en realidad el doble.
#[tokio::test]
async fn cooling_runs_after_promotion_not_before() {
    let (_d, store) = fresh().await;
    let fact = store.learn_fact("user", "usa", "Neovim").await.unwrap();
    for _ in 0..3 {
        store
            .heat()
            .touch(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
            .await
            .unwrap();
    }

    expired_noop_episode(&store, "s1").await;
    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
    let report = c.run_once().await.unwrap();

    assert_eq!(report.cores_promoted, 1);
    let heat = store
        .heat()
        .get_many(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
        .await
        .unwrap();
    assert_eq!(heat[&fact.id].heat, 1, "3 accesos enfriados a la mitad → 1");
}

/// Un ciclo sin nada que consolidar sigue enfriando: el olvido no depende de que haya
/// conversación nueva.
#[tokio::test]
async fn idle_cycle_still_cools() {
    let (_d, store) = fresh().await;
    let fact = store.learn_fact("user", "bebe", "café").await.unwrap();
    for _ in 0..4 {
        store
            .heat()
            .touch(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
            .await
            .unwrap();
    }

    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
    let report = c.run_once().await.unwrap();
    assert_eq!(report.episodes_processed, 0, "no había nada que consolidar");
    assert_eq!(report.heat.cooled, 1);

    let heat = store
        .heat()
        .get_many(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
        .await
        .unwrap();
    assert_eq!(heat[&fact.id].heat, 2);
}

/// Borrar un fact borra su calor. Sin esto, un id reutilizado heredaría el uso del
/// difunto y podría promocionar solo.
#[tokio::test]
async fn forget_fact_clears_its_heat() {
    let (_d, store) = fresh().await;
    let fact = store.learn_fact("user", "toca", "guitarra").await.unwrap();
    store
        .heat()
        .touch(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
        .await
        .unwrap();

    store.forget_fact(&fact.id).await.unwrap();
    let heat = store
        .heat()
        .get_many(mnemos::FACTS_COLLECTION, std::slice::from_ref(&fact.id))
        .await
        .unwrap();
    assert!(heat.is_empty());
}

#[tokio::test]
async fn semantic_search_roundtrip_with_embedder() {
    // Plumbing end-to-end del almacén vectorial (vec.rs): upsert_fact/put_core embeben y
    // guardan; semantic_search recupera por coseno. HashEmbedder es determinista (sin red):
    // el mismo texto produce el mismo vector, así que la coincidencia exacta debe rankear #1.
    use std::sync::Arc;
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let store = Mnemos::open_with_embedder(cfg, Some(embedder))
        .await
        .expect("open with embedder");

    assert!(store.semantic_search_available());

    store
        .upsert_fact(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    store
        .upsert_fact(Fact::new("project", "es", "Mnemos"))
        .await
        .unwrap();
    store
        .put_core("preferences", "usa Linux", 0.9)
        .await
        .unwrap();

    // Buscar el texto exacto de un fact embebido: debe volver como mejor hit.
    let hits = store
        .semantic_search_facts("user prefiere Rust", 5)
        .await
        .unwrap();
    assert!(!hits.is_empty(), "la búsqueda semántica no devolvió nada");
    assert!(
        hits[0].text.contains("Rust"),
        "el mejor hit debería ser el fact de Rust, fue: {:?}",
        hits[0].text
    );
    assert!(
        hits[0].score > 0.99,
        "coseno de coincidencia exacta debería ~1.0, fue {}",
        hits[0].score
    );

    let core_hits = store
        .semantic_search_core("[preferences] usa Linux", 5)
        .await
        .unwrap();
    assert!(core_hits.iter().any(|h| h.text.contains("Linux")));
}

#[tokio::test]
async fn hybrid_search_fuses_and_ranks() {
    // RRF combina semántica (coseno) + keyword (FTS). El fact que coincide exacto debe
    // rankear #1 (lo refuerzan ambas señales). HashEmbedder es determinista.
    use std::sync::Arc;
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

    store
        .upsert_fact(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    store
        .upsert_fact(Fact::new("project", "usa", "SQLite"))
        .await
        .unwrap();
    store
        .upsert_fact(Fact::new("clima", "es", "soleado"))
        .await
        .unwrap();

    let hits = store
        .hybrid_search_facts("user prefiere Rust", 5)
        .await
        .unwrap();
    assert!(!hits.is_empty(), "híbrido no devolvió nada");
    assert!(
        hits[0].text.contains("Rust"),
        "el #1 debería ser el fact de Rust (reforzado por semántica + keyword), fue: {:?}",
        hits[0].text
    );
}

#[tokio::test]
async fn hash_embedder_is_deterministic_and_normalized() {
    let e = HashEmbedder::new(64);
    let a = e.embed("hello world").await.unwrap();
    let b = e.embed("hello world").await.unwrap();
    let c = e.embed("different text").await.unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
    let norm: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3);
}

#[tokio::test]
async fn brain_notes_crud() {
    let (_d, store) = fresh().await;

    let note = store
        .brain()
        .create_note(
            "Rust async",
            "tokio runtime y futures",
            vec!["rust".into(), "async".into()],
        )
        .await
        .unwrap();
    assert_eq!(note.title, "Rust async");
    assert!(note.tags.contains(&"rust".to_string()));

    let updated = store
        .brain()
        .update_note(&note.id, Some("Rust async runtime"), None, None)
        .await
        .unwrap();
    assert!(updated.is_some());
    assert_eq!(updated.unwrap().title, "Rust async runtime");

    let found = store.brain().search_notes("tokio", 5).await.unwrap();
    assert!(!found.is_empty());
    assert!(found[0].content.contains("tokio"));
}

#[tokio::test]
async fn brain_graph_connections() {
    let (_d, store) = fresh().await;

    let a = store
        .brain()
        .create_note("Mnemos", "motor de memoria", vec![])
        .await
        .unwrap();
    let b = store
        .brain()
        .create_note("SQLite", "base de datos embebida", vec![])
        .await
        .unwrap();
    let c = store
        .brain()
        .create_note("fastembed", "embeddings locales", vec![])
        .await
        .unwrap();

    store.brain().connect(&a.id, &b.id, "uses").await.unwrap();
    store.brain().connect(&a.id, &c.id, "uses").await.unwrap();

    let graph = store.brain().graph(&a.id).await.unwrap();
    assert_eq!(graph.edges.len(), 2);
    assert_eq!(graph.nodes.len(), 2);

    let blinks = store.brain().backlinks(&b.id).await.unwrap();
    assert!(blinks.iter().any(|n| n.id == a.id));
}

#[tokio::test]
async fn brain_tasks_lifecycle() {
    let (_d, store) = fresh().await;

    let task = store
        .brain()
        .create_task("Implement RRF", 2, None, None)
        .await
        .unwrap();
    assert_eq!(task.status, "pending");

    let updated = store
        .brain()
        .update_task(&task.id, None, Some("in_progress"), None)
        .await
        .unwrap();
    assert_eq!(updated.unwrap().status, "in_progress");

    let pending = store.brain().list_tasks(Some("in_progress")).await.unwrap();
    assert!(pending.iter().any(|t| t.id == task.id));
}

#[tokio::test]
async fn stats_and_export_import() {
    let (_d, store) = fresh().await;

    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    store
        .cold()
        .put_core("preferences", "usa Linux", 0.9)
        .await
        .unwrap();
    store
        .brain()
        .create_note("Nota 1", "contenido", vec![])
        .await
        .unwrap();

    let stats = store.stats().await.unwrap();
    assert_eq!(stats.facts, 1);
    assert_eq!(stats.core_memories, 1);
    assert_eq!(stats.brain_notes, 1);

    let dump = store.export().await.unwrap();
    assert_eq!(dump.facts.len(), 1);
    assert_eq!(dump.core_memories.len(), 1);
    assert_eq!(dump.notes.len(), 1);
    // v2: el export lleva lápidas. Un binario viejo ignora el campo; uno nuevo leyendo un
    // export v1 ve la lista vacía y se comporta como antes.
    assert_eq!(dump.version, 2);
    assert!(dump.tombstones.is_empty(), "aquí no se ha borrado nada");

    // Import into fresh store
    let (_d2, store2) = fresh().await;
    let report = store2.import(dump).await.unwrap();
    assert_eq!(report.facts_added, 1);
    assert_eq!(report.core_added, 1);
    assert_eq!(report.notes_added, 1);

    let stats2 = store2.stats().await.unwrap();
    assert_eq!(stats2.facts, 1);
}

// ─────────────────────────────────────────────────────────────────────────────
// Cipher unit tests
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn cipher_roundtrip() {
    let key = Cipher::generate_key();
    assert_eq!(key.len(), 64, "key should be 64 hex chars");
    let cipher = Cipher::from_hex(&key).expect("parse key");

    let plain = "El usuario prefiere Rust sobre Python";
    let enc = cipher.encrypt(plain);
    assert!(
        enc.starts_with("enc:"),
        "encrypted value must carry 'enc:' prefix"
    );
    assert_ne!(enc, plain, "ciphertext should differ from plaintext");

    let dec = cipher.decrypt(&enc).expect("decrypt");
    assert_eq!(dec, plain);
}

#[test]
fn cipher_decrypt_maybe_passthrough() {
    let key = Cipher::generate_key();
    let cipher = Cipher::from_hex(&key).unwrap();

    // Unencrypted values pass through untouched
    assert_eq!(cipher.decrypt_maybe("hello world"), "hello world");
    // Encrypted values are decrypted
    let enc = cipher.encrypt("hello world");
    assert_eq!(cipher.decrypt_maybe(&enc), "hello world");
}

#[test]
fn cipher_wrong_key_fails() {
    let key_a = Cipher::generate_key();
    let key_b = Cipher::generate_key();
    let cipher_a = Cipher::from_hex(&key_a).unwrap();
    let cipher_b = Cipher::from_hex(&key_b).unwrap();

    let enc = cipher_a.encrypt("secret data");
    assert!(
        cipher_b.decrypt(&enc).is_err(),
        "decryption with wrong key should fail"
    );
}

/// El nivel que importa: no que `decrypt` falle —eso ya se probaba— sino que **el store
/// se niegue a abrirse**. Antes de esto, abrir con la clave equivocada funcionaba y el
/// agente leía `enc:…` creyendo que era su memoria.
#[tokio::test]
async fn opening_with_the_wrong_key_is_refused() {
    let dir = TempDir::new().unwrap();
    let cfg = |key: String| MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: Some(key),
        ..Default::default()
    };

    let key_a = Cipher::generate_key();
    let store = Mnemos::open(cfg(key_a.clone())).await.unwrap();
    store
        .put_core("secreto", "el gato se llama Pixel", 0.9)
        .await
        .unwrap();
    drop(store);

    let err = match Mnemos::open(cfg(Cipher::generate_key())).await {
        Err(e) => e,
        Ok(_) => panic!("una clave ajena no puede abrir esta base"),
    };
    assert!(
        matches!(err, mnemos::Error::WrongKey),
        "debe ser WrongKey, fue: {err}"
    );

    // Y la clave buena sigue abriendo, con el contenido intacto.
    let store = Mnemos::open(cfg(key_a)).await.unwrap();
    let cores = store.cold().list_core(Some("secreto")).await.unwrap();
    assert_eq!(cores[0].content, "el gato se llama Pixel");
}

/// Abrir sin clave una base cifrada tampoco puede permitirse: es lo que produce la base
/// medio cifrada que después no se puede leer entera.
#[tokio::test]
async fn opening_an_encrypted_db_without_a_key_is_refused() {
    let dir = TempDir::new().unwrap();
    let key = Cipher::generate_key();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: Some(key),
        ..Default::default()
    })
    .await
    .unwrap();
    store
        .put_core("secreto", "algo privado", 0.9)
        .await
        .unwrap();
    drop(store);

    let err = match Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: None,
        ..Default::default()
    })
    .await
    {
        Err(e) => e,
        Ok(_) => panic!("sin clave no se abre una base cifrada"),
    };
    assert!(
        matches!(err, mnemos::Error::MissingKey),
        "debe ser MissingKey, fue: {err}"
    );
}

async fn fresh_encrypted() -> (TempDir, Mnemos) {
    let key = Cipher::generate_key();
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: Some(key),
        ..Default::default()
    };
    let store = Mnemos::open(cfg).await.expect("open encrypted mnemos");
    (dir, store)
}

#[tokio::test]
async fn encrypted_store_fact_roundtrip() {
    let (_d, store) = fresh_encrypted().await;
    assert!(store.is_encrypted());

    let f = Fact::new("user", "likes", "Rust — el lenguaje de sistemas");
    store.warm().upsert(f.clone()).await.unwrap();

    // Reading back via the API returns plaintext
    let facts = store.warm().by_subject("user").await.unwrap();
    let stored = facts.iter().find(|x| x.predicate == "likes").unwrap();
    assert_eq!(stored.object, "Rust — el lenguaje de sistemas");

    // Raw SQLite value should be encrypted (starts with "enc:")
    let raw: (String,) =
        sqlx::query_as("SELECT object FROM facts WHERE subject='user' AND predicate='likes'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(
        raw.0.starts_with("enc:"),
        "raw DB value should be encrypted, got: {}",
        &raw.0[..raw.0.len().min(30)]
    );
}

#[tokio::test]
async fn encrypted_store_core_memory_roundtrip() {
    let (_d, store) = fresh_encrypted().await;

    store
        .put_core("identity", "Me llamo Daniel, vivo en Colombia", 0.9)
        .await
        .unwrap();

    // Reading back returns plaintext
    let cores = store.cold().list_core(Some("identity")).await.unwrap();
    assert_eq!(cores.len(), 1);
    assert_eq!(cores[0].content, "Me llamo Daniel, vivo en Colombia");

    // Raw DB value should be encrypted
    let raw: (String,) =
        sqlx::query_as("SELECT content FROM core_memories WHERE category='identity'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(
        raw.0.starts_with("enc:"),
        "raw DB content should be encrypted"
    );
}

#[tokio::test]
async fn encrypted_store_brain_note_roundtrip() {
    let (_d, store) = fresh_encrypted().await;

    let note = store
        .brain()
        .create_note(
            "Arquitectura Mnemos",
            "Motor de memoria de 3 capas: Hot, Warm, Cold",
            vec!["mnemos".into()],
        )
        .await
        .unwrap();

    // get_note returns plaintext
    let fetched = store.brain().get_note(&note.id).await.unwrap().unwrap();
    assert_eq!(
        fetched.content,
        "Motor de memoria de 3 capas: Hot, Warm, Cold"
    );

    // Raw DB value should be encrypted
    let raw: (String,) = sqlx::query_as("SELECT content FROM brain_notes WHERE id=?1")
        .bind(&note.id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert!(
        raw.0.starts_with("enc:"),
        "raw DB content should be encrypted"
    );
}

#[tokio::test]
async fn encrypted_store_keyword_search_works() {
    let (_d, store) = fresh_encrypted().await;

    store
        .warm()
        .upsert(Fact::new("user", "usa", "SQLite como base de datos"))
        .await
        .unwrap();
    store
        .warm()
        .upsert(Fact::new("user", "prefiere", "Rust sobre Python"))
        .await
        .unwrap();

    // Keyword search works through in-memory decryption
    let results = store
        .hybrid_search_facts("SQLite base datos", 5)
        .await
        .unwrap();
    assert!(
        results.iter().any(|h| h.text.contains("SQLite")),
        "SQLite fact should be found via keyword search: {:?}",
        results
    );
}

#[tokio::test]
async fn learn_and_forget_fact() {
    let (_d, store) = fresh().await;

    let f = store.learn_fact("user", "usa", "Neovim").await.unwrap();
    let id = f.id.clone();

    let facts = store.warm().by_subject("user").await.unwrap();
    assert!(facts.iter().any(|x| x.id == id));

    store.forget_fact(&id).await.unwrap();

    let facts = store.warm().by_subject("user").await.unwrap();
    assert!(!facts.iter().any(|x| x.id == id));
}

#[tokio::test]
async fn decay_reduces_stale_facts() {
    let (_d, store) = fresh().await;

    // Insert a fact and then backdate its updated_at by 60 days (2 × 30-day half-life)
    // so decay should reduce confidence from ~0.9 to ~0.225.
    let mut fact = Fact::new("alice", "knows", "rust");
    fact.confidence = 0.9;
    store.warm().upsert(fact.clone()).await.unwrap();

    sqlx::query("UPDATE facts SET updated_at = datetime('now', '-60 days') WHERE id = ?1")
        .bind(&fact.id)
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    // Dry-run: counts without changes
    let dry = store.decay_facts(true).await.unwrap();
    assert_eq!(dry.facts_decayed, 1);
    assert_eq!(dry.facts_pruned, 0);

    // Verify confidence unchanged after dry run
    let before = store.warm().by_subject("alice").await.unwrap();
    assert!((before[0].confidence - 0.9).abs() < 0.01);

    // Real run
    let report = store.decay_facts(false).await.unwrap();
    assert_eq!(report.facts_decayed, 1);
    assert_eq!(report.facts_pruned, 0);

    let after = store.warm().by_subject("alice").await.unwrap();
    // 0.9 * 0.5^(60/30) = 0.9 * 0.25 = 0.225
    assert!(
        (after[0].confidence - 0.225).abs() < 0.01,
        "confidence={}",
        after[0].confidence
    );
}

/// Lo que cae por debajo del umbral sale de los vigentes, pero **no se borra**: pasa a
/// la historia con motivo `decayed`.
#[tokio::test]
async fn decay_retires_very_stale_facts_to_history() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        decay_min_confidence: 0.05,
        ..Default::default()
    })
    .await
    .unwrap();

    let mut fact = Fact::new("bob", "likes", "coffee");
    fact.confidence = 0.3;
    store.warm().upsert(fact.clone()).await.unwrap();
    backdate(&store, &fact.id, 365).await;

    let report = store.decay_facts(false).await.unwrap();
    assert_eq!(report.facts_pruned, 1);
    assert!(store.warm().all().await.unwrap().is_empty());

    let history = store.warm().history(Some("bob"), 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].reason, "decayed");
    assert_eq!(history[0].object, "coffee");
}

/// Por defecto el tiempo no retira nada, por viejo que sea el hecho.
#[tokio::test]
async fn decay_retires_nothing_by_default() {
    let (_d, store) = fresh().await;
    let mut fact = Fact::new("bob", "likes", "coffee");
    fact.confidence = 0.3;
    store.warm().upsert(fact.clone()).await.unwrap();
    backdate(&store, &fact.id, 3650).await;

    let report = store.decay_facts(false).await.unwrap();
    assert_eq!(report.facts_pruned, 0);
    assert_eq!(store.warm().all().await.unwrap().len(), 1);
}

async fn backdate(store: &Mnemos, id: &str, days: i64) {
    sqlx::query("UPDATE facts SET updated_at = ?1 WHERE id = ?2")
        .bind(chrono::Utc::now() - chrono::Duration::days(days))
        .bind(id)
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();
}

/// El fallo que dejó el 66 % de una memoria real por debajo de 0.01: cada pasada
/// multiplicaba la confianza ya rebajada por el factor de todo el pasado. Pasar el
/// decaimiento diez veces tiene que dar lo mismo que pasarlo una.
#[tokio::test]
async fn decay_does_not_compound_across_passes() {
    let (_d, store) = fresh().await;
    let mut fact = Fact::new("alice", "knows", "rust");
    fact.confidence = 0.9;
    store.warm().upsert(fact.clone()).await.unwrap();
    backdate(&store, &fact.id, 30).await;

    for _ in 0..10 {
        store.decay_facts(false).await.unwrap();
    }
    let after = store.warm().by_subject("alice").await.unwrap();
    // 0.9 × 0.5^(30/30) = 0.45, pase lo que pase el número de pasadas.
    assert!(
        (after[0].confidence - 0.45).abs() < 0.01,
        "confidence={}",
        after[0].confidence
    );
}

/// Una fila anterior a `base_confidence` conserva la confianza que tenía: el cambio de
/// fórmula no le vuelve a cobrar el pasado.
#[tokio::test]
async fn decay_keeps_the_confidence_of_rows_without_a_base() {
    let (_d, store) = fresh().await;
    let mut fact = Fact::new("alice", "knows", "rust");
    fact.confidence = 0.4;
    store.warm().upsert(fact.clone()).await.unwrap();
    backdate(&store, &fact.id, 60).await;
    sqlx::query("UPDATE facts SET base_confidence = NULL WHERE id = ?1")
        .bind(&fact.id)
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    for _ in 0..3 {
        store.decay_facts(false).await.unwrap();
    }
    let after = store.warm().by_subject("alice").await.unwrap();
    assert!(
        (after[0].confidence - 0.4).abs() < 0.01,
        "confidence={}",
        after[0].confidence
    );
}

/// Reforzar un hecho le devuelve la confianza entera: la base se renueva con el upsert.
#[tokio::test]
async fn reinforcing_a_fact_resets_its_decay() {
    let (_d, store) = fresh().await;
    let mut fact = Fact::new("alice", "knows", "rust");
    fact.confidence = 0.9;
    store.warm().upsert(fact.clone()).await.unwrap();
    backdate(&store, &fact.id, 90).await;
    store.decay_facts(false).await.unwrap();

    let mut again = Fact::new("alice", "knows", "rust");
    again.confidence = 0.9;
    store.warm().upsert(again).await.unwrap();
    store.decay_facts(false).await.unwrap();

    let after = store.warm().by_subject("alice").await.unwrap();
    assert!((after[0].confidence - 0.9).abs() < 0.01);
}

/// Un documento del segundo cerebro no decae: el fichero sigue diciendo lo mismo.
#[tokio::test]
async fn documents_do_not_decay() {
    let (_d, store) = fresh().await;
    let doc = Fact::new("file:///tmp/notas.md", "content", "texto del fichero");
    store.warm().upsert(doc.clone()).await.unwrap();
    backdate(&store, &doc.id, 400).await;

    let report = store.decay_facts(false).await.unwrap();
    assert_eq!(report.facts_decayed, 0);
    let after = store
        .warm()
        .by_subject("file:///tmp/notas.md")
        .await
        .unwrap();
    assert!((after[0].confidence - doc.confidence).abs() < 0.001);
}

// ─────────────────────────────────────────────────────────────────────────────
// Invariantes de procedencia — la procedencia nunca se pierde
// ─────────────────────────────────────────────────────────────────────────────

/// La procedencia que el sintetizador asigna a los facts consolidados tiene que
/// sobrevivir al roundtrip: `source_agent="consolidator"`, `source_session` de los
/// episodios origen, `trust_level=0.8`.
#[tokio::test]
async fn provenance_survives_consolidation() {
    let (_d, store) = fresh().await;
    let mut ep = Episode::new("session-provenance-test", Role::User, "my name is Daniel");
    ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    store.hot().append(ep).await.unwrap();

    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
    let report = c.run_once().await.unwrap();
    assert!(
        report.facts_created >= 1,
        "debe haber creado al menos un fact"
    );

    let facts = store.warm().all().await.unwrap();
    let consolidated = facts
        .iter()
        .find(|f| f.subject == "user" || f.subject == "my")
        .unwrap();
    assert_eq!(
        consolidated.source_agent, "consolidator",
        "el sintetizador debe marcar source_agent='consolidator'"
    );
    assert_eq!(
        consolidated.source_session.as_deref(),
        Some("session-provenance-test"),
        "la sesión de los episodios origen debe propagarse"
    );
    assert!(
        (consolidated.trust_level - 0.8).abs() < 1e-4,
        "trust_level debe ser 0.8 (agente), fue {}",
        consolidated.trust_level
    );
    assert!(
        !consolidated.source_episodes.is_empty(),
        "debe tener al menos un episodio origen"
    );
}

/// El decay reduce la confianza pero no toca la procedencia: `source_agent`,
/// `source_session` y `trust_level` deben quedar intactos.
#[tokio::test]
async fn provenance_survives_decay() {
    let (_d, store) = fresh().await;

    let mut f = Fact::new("user", "prefiere", "Rust");
    f.source_session = Some("session-decay-test".into());
    f.source_agent = "mcp:test".into();
    f.trust_level = 0.95;
    f.confidence = 0.9;
    store.warm().upsert(f).await.unwrap();

    // Backdate so decay kicks in
    sqlx::query("UPDATE facts SET updated_at = datetime('now', '-60 days') WHERE subject='user' AND predicate='prefiere'")
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    store.decay_facts(false).await.unwrap();

    let facts = store.warm().by_subject("user").await.unwrap();
    let stored = facts.iter().find(|f| f.predicate == "prefiere").unwrap();
    assert_eq!(
        stored.source_agent, "mcp:test",
        "source_agent debe sobrevivir al decay"
    );
    assert_eq!(
        stored.source_session.as_deref(),
        Some("session-decay-test"),
        "source_session debe sobrevivir al decay"
    );
    assert!(
        (stored.trust_level - 0.95).abs() < 1e-4,
        "trust_level debe sobrevivir al decay"
    );
    // Confidence should have decayed
    assert!(
        stored.confidence < 0.9,
        "la confianza debe haber decaído, fue {}",
        stored.confidence
    );
}

/// La procedencia completa sobrevive a un ciclo export → import, incluyendo
/// `source_agent`, `source_session`, `trust_level` y `source_episodes`.
#[tokio::test]
async fn provenance_survives_export_import() {
    let (_d_a, a) = fresh().await;
    let (_d_b, b) = fresh().await;

    let mut f = Fact::new("user", "vive_en", "Bogotá");
    f.source_session = Some("session-export".into());
    f.source_agent = "mcp:geo".into();
    f.trust_level = 0.85;
    f.source_episodes = vec!["ep-1".into(), "ep-2".into()];
    a.upsert_fact(f).await.unwrap();

    let c = mnemos::CoreMemory {
        id: "core-provenance-1".into(),
        category: "identidad".into(),
        content: "el usuario vive en Bogotá".into(),
        importance: 0.9,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        source_session: Some("session-export".into()),
        source_agent: "mcp:geo".into(),
        trust_level: 0.85,
    };
    a.cold().import_core(&c).await.unwrap();

    let export = a.export().await.unwrap();
    b.import(export).await.unwrap();

    // Verify fact provenance
    let b_facts = b.warm().by_subject("user").await.unwrap();
    let bf = b_facts.iter().find(|f| f.predicate == "vive_en").unwrap();
    assert_eq!(
        bf.source_agent, "mcp:geo",
        "source_agent del fact debe sobrevivir al import"
    );
    assert_eq!(
        bf.source_session.as_deref(),
        Some("session-export"),
        "source_session del fact debe sobrevivir al import"
    );
    assert!(
        (bf.trust_level - 0.85).abs() < 1e-4,
        "trust_level del fact debe sobrevivir al import"
    );
    assert_eq!(
        bf.source_episodes,
        vec!["ep-1", "ep-2"],
        "source_episodes debe sobrevivir al import"
    );

    // Verify core memory provenance
    let b_cores = b.cold().list_core(Some("identidad")).await.unwrap();
    let bc = &b_cores[0];
    assert_eq!(
        bc.source_agent, "mcp:geo",
        "source_agent del core debe sobrevivir al import"
    );
    assert_eq!(
        bc.source_session.as_deref(),
        Some("session-export"),
        "source_session del core debe sobrevivir al import"
    );
    assert!(
        (bc.trust_level - 0.85).abs() < 1e-4,
        "trust_level del core debe sobrevivir al import"
    );
}

/// La procedencia se preserva correctamente en una base cifrada: el contenido
/// se cifra en DB pero la procedencia viaja en claro (son metadatos, no contenido
/// del usuario) y el roundtrip completo funciona.
#[tokio::test]
async fn provenance_survives_encrypted_roundtrip() {
    let (_d, store) = fresh_encrypted().await;
    assert!(store.is_encrypted());

    let mut f = Fact::new("user", "trabaja_en", "Startup de IA");
    f.source_session = Some("session-crypto".into());
    f.source_agent = "user".into();
    f.trust_level = 1.0;
    store.warm().upsert(f.clone()).await.unwrap();

    // Read back via API — plaintext
    let facts = store.warm().by_subject("user").await.unwrap();
    let stored = facts.iter().find(|x| x.predicate == "trabaja_en").unwrap();
    assert_eq!(stored.object, "Startup de IA");
    assert_eq!(stored.source_agent, "user");
    assert_eq!(stored.source_session.as_deref(), Some("session-crypto"));
    assert!((stored.trust_level - 1.0).abs() < 1e-4);

    // Raw DB: content (object) must be encrypted
    let raw_obj: (String,) =
        sqlx::query_as("SELECT object FROM facts WHERE subject='user' AND predicate='trabaja_en'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(
        raw_obj.0.starts_with("enc:"),
        "el contenido debe estar cifrado en DB, got: {}",
        &raw_obj.0[..raw_obj.0.len().min(30)]
    );

    // Provenance fields are metadata, stored in plaintext
    let raw_agent: (String,) = sqlx::query_as(
        "SELECT source_agent FROM facts WHERE subject='user' AND predicate='trabaja_en'",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        raw_agent.0, "user",
        "source_agent es metadata, viaja en claro"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Ciclo de revisión de confianza — needs_review
// ─────────────────────────────────────────────────────────────────────────────

/// Un fact con confianza baja se marca como `needs_review` tras el decay.
#[tokio::test]
async fn decay_marks_low_confidence_facts_for_review() {
    let (_d, store) = fresh().await;

    let mut f = Fact::new("user", "gusto", "café");
    f.confidence = 0.5;
    store.warm().upsert(f).await.unwrap();

    // Backdate 60 days so decay kicks in hard
    sqlx::query("UPDATE facts SET updated_at = datetime('now', '-60 days') WHERE subject='user' AND predicate='gusto'")
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    // Decay with review threshold at 0.3 (default)
    let report = store
        .warm()
        .decay_with_review(30.0, 0.05, 0.3, false)
        .await
        .unwrap();
    assert_eq!(
        report.facts_marked_review, 1,
        "debe marcar 1 fact para revisión"
    );

    let needy = store.warm().needing_review().await.unwrap();
    assert_eq!(needy.len(), 1);
    assert_eq!(needy[0].subject, "user");
    assert!(needy[0].needs_review);
}

/// Confirmar un fact limpia `needs_review` y resetea la confianza.
#[tokio::test]
async fn confirming_a_fact_clears_review_flag() {
    let (_d, store) = fresh().await;

    let mut f = Fact::new("user", "gusto", "café");
    f.confidence = 0.5;
    f.needs_review = true;
    store.warm().upsert(f).await.unwrap();

    store
        .confirm_fact(
            &store
                .warm()
                .by_subject("user")
                .await
                .unwrap()
                .first()
                .unwrap()
                .id,
        )
        .await
        .unwrap();

    let needy = store.warm().needing_review().await.unwrap();
    assert!(
        needy.is_empty(),
        "no debe haber facts pendientes tras confirmar"
    );

    let facts = store.warm().by_subject("user").await.unwrap();
    let confirmed = facts.iter().find(|f| f.predicate == "gusto").unwrap();
    assert!(!confirmed.needs_review);
    assert!(
        (confirmed.confidence - 1.0).abs() < 1e-4,
        "la confianza debe resetearse a 1.0"
    );
}

/// Rechazar un fact lo borra.
#[tokio::test]
async fn rejecting_a_fact_deletes_it() {
    let (_d, store) = fresh().await;

    let mut f = Fact::new("user", "gusto", "café");
    f.needs_review = true;
    store.warm().upsert(f).await.unwrap();

    let id = store
        .warm()
        .by_subject("user")
        .await
        .unwrap()
        .first()
        .unwrap()
        .id
        .clone();

    store.reject_fact(&id).await.unwrap();
    assert!(
        store.warm().by_subject("user").await.unwrap().is_empty(),
        "el fact rechazado debe desaparecer"
    );
}

/// `needs_review` sobrevive a export/import.
#[tokio::test]
async fn review_flag_survives_export_import() {
    let (_d_a, a) = fresh().await;
    let (_d_b, b) = fresh().await;

    let mut f = Fact::new("user", "gusto", "café");
    f.needs_review = true;
    a.warm().upsert(f).await.unwrap();

    b.import(a.export().await.unwrap()).await.unwrap();

    let needy = b.warm().needing_review().await.unwrap();
    assert_eq!(needy.len(), 1, "needs_review debe sobrevivir al import");
    assert_eq!(needy[0].subject, "user");
}

// ─────────────────────────────────────────────────────────────────────────────
// No-pérdida de datos en la consolidación
// ─────────────────────────────────────────────────────────────────────────────

/// Sintetizador que nunca extrae nada — el caso real de una instalación sin LLM
/// configurado, donde el heurístico solo reconoce "my name is …" / "i prefer …".
struct NullSynthesizer;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for NullSynthesizer {
    async fn extract_facts(&self, _episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(Vec::new())
    }
}

/// Sintetizador capaz: convierte cualquier episodio en un fact.
struct AlwaysSynthesizer;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for AlwaysSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(episodes
            .iter()
            .map(|e| Fact::new("user", "dijo", e.content.clone()))
            .collect())
    }
}

async fn append_expired(store: &Mnemos, session: &str, content: &str) {
    let mut ep = Episode::new(session, Role::User, content);
    ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    store.hot().append(ep).await.unwrap();
}

/// El agujero que se comía la memoria: el ciclo purgaba TODO lo expirado, produjera o
/// no facts. Con el sintetizador heurístico y un usuario que no escribe en inglés eso
/// significaba `episodes_processed=1 facts_created=0 episodes_purged=1` — la entrada
/// consumida y nada aprendido. Un episodio que no se destila debe sobrevivir.
#[tokio::test]
async fn an_episode_that_yields_no_fact_is_not_destroyed() {
    let (_d, store) = fresh().await;
    append_expired(
        &store,
        "s1",
        "una conversación en español sobre el proyecto",
    )
    .await;

    let report = Consolidator::new(store.clone(), NullSynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_created, 0);
    assert_eq!(
        report.episodes_archived, 0,
        "sin destilar nada no se puede dar nada por destilado"
    );
    assert_eq!(report.episodes_kept, 1);
    assert_eq!(
        store.hot().undistilled_count().await.unwrap(),
        1,
        "el episodio debe seguir en Hot esperando un sintetizador capaz"
    );
}

/// Y el material conservado debe ser aprovechable después: es toda la razón de
/// guardarlo. Cuando por fin hay un sintetizador capaz, el backlog se destila y
/// entonces sí se consume.
#[tokio::test]
async fn kept_episodes_are_distilled_once_a_capable_synthesizer_arrives() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "el proyecto usa Rust").await;

    Consolidator::new(store.clone(), NullSynthesizer)
        .run_once()
        .await
        .unwrap();

    let report = Consolidator::new(store.clone(), AlwaysSynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_created, 1, "el backlog debe destilarse");
    assert_eq!(
        report.episodes_archived, 1,
        "ya destilado, ahora sí se archiva"
    );
    assert_eq!(store.hot().undistilled_count().await.unwrap(), 0);

    let facts = store.warm().all().await.unwrap();
    assert!(facts.iter().any(|f| f.object.contains("Rust")));
}

/// El segundo filo del mismo bug: `purge_expired` borraba todo lo expirado, incluidos
/// los episodios que quedaron fuera del lote y que ningún sintetizador llegó a ver.
/// Con `consolidation_batch` pequeño, el excedente desaparecía sin ser leído jamás.
#[tokio::test]
async fn episodes_beyond_the_batch_are_never_deleted_unseen() {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        consolidation_batch: 2,
        ..Default::default()
    };
    let store = Mnemos::open(cfg).await.unwrap();
    for i in 0..5 {
        append_expired(&store, &format!("s{i}"), &format!("episodio {i}")).await;
    }

    let report = Consolidator::new(store.clone(), AlwaysSynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.episodes_processed, 2, "solo el lote configurado");
    assert_eq!(
        report.episodes_archived, 2,
        "y solo se archiva lo procesado"
    );
    assert_eq!(
        store.hot().undistilled_count().await.unwrap(),
        3,
        "los 3 restantes no los vio nadie: deben seguir ahí"
    );
}

/// Tocar una sesión sin etiqueta no puede borrar la que ya tenía. Los hooks de fin de
/// turno no siempre traen el directorio de trabajo, y `mnemos chat` llama siempre con
/// `None`: con el `ON CONFLICT` anterior, cada una de esas llamadas dejaba la sesión sin
/// nombre.
#[tokio::test]
async fn upserting_a_session_without_label_keeps_the_existing_one() {
    let dir = tempfile::TempDir::new().unwrap();
    let store = mnemos::Mnemos::open(mnemos::MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap();

    store
        .sessions()
        .upsert("s1", Some("/proyecto/mnemos"))
        .await
        .unwrap();
    store.sessions().upsert("s1", None).await.unwrap();
    let s = store.sessions().list().await.unwrap();
    let s1 = s.iter().find(|s| s.id == "s1").unwrap();
    assert_eq!(s1.label.as_deref(), Some("/proyecto/mnemos"));

    // Una etiqueta nueva sí la sustituye.
    store.sessions().upsert("s1", Some("/otro")).await.unwrap();
    let s = store.sessions().list().await.unwrap();
    assert_eq!(
        s.iter().find(|s| s.id == "s1").unwrap().label.as_deref(),
        Some("/otro")
    );
}

/// Reescribir un fact existente reutiliza su id y su vector. Antes `upsert` devolvía el
/// id recién generado aunque la fila conservara el viejo, y cada reescritura dejaba un
/// vector huérfano; al abrir el almacén se podan los que ya existan.
#[tokio::test]
async fn reescribir_un_fact_no_deja_vectores_huerfanos() {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let open = || {
        Mnemos::open_with_embedder(
            cfg.clone(),
            Some(std::sync::Arc::new(HashEmbedder::new(64))),
        )
    };
    let count = |m: &Mnemos| {
        let pool = m.warm().pool_for_tests().clone();
        async move {
            let (n,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM vec_items WHERE collection = 'facts'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            n
        }
    };

    let m = open().await.unwrap();
    let a = m.learn_fact("daniel", "prefiere", "SQLite").await.unwrap();
    let b = m
        .learn_fact("daniel", "prefiere", "Postgres")
        .await
        .unwrap();
    assert_eq!(a.id, b.id, "mismo (subject, predicate) → mismo id");
    assert_eq!(count(&m).await, 1);

    // Un huérfano heredado de versiones anteriores.
    sqlx::query(
        "INSERT INTO vec_items (collection, id, text, embedding, model_id, norm)
         VALUES ('facts', 'fantasma', 'x', x'00000000', 'hash-64', 0)",
    )
    .execute(m.warm().pool_for_tests())
    .await
    .unwrap();
    assert_eq!(count(&m).await, 2);
    drop(m);

    let m = open().await.unwrap();
    assert_eq!(count(&m).await, 1, "el huérfano se poda al abrir");
    let hits = m.semantic_search_facts("Postgres", 5).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].text.contains("Postgres"));
}

/// `reindex` cubre todos los facts, no los primeros 1000 que devuelve `warm.all()`.
#[tokio::test]
async fn reindex_no_se_corta_en_mil() {
    let dir = TempDir::new().unwrap();
    let m = Mnemos::open_with_embedder(
        MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            embedding_dim: 64,
            ..Default::default()
        },
        Some(std::sync::Arc::new(HashEmbedder::new(64))),
    )
    .await
    .unwrap();
    for i in 0..1203 {
        m.learn_fact(&format!("s{i}"), "p", "o").await.unwrap();
    }
    let r = m.reindex().await.unwrap();
    assert_eq!(r.facts_reindexed, 1203);
}

/// Promocionar es una vez. Antes, cada ciclo volvía a escribir —y a vectorizar— todas las
/// memorias core ya promocionadas, y el informe las contaba como nuevas: con una memoria
/// que no olvida, un coste por hora que solo crecía.
#[tokio::test]
async fn an_already_promoted_fact_is_not_promoted_again() {
    let (_d, store) = fresh().await;
    let mut f = Fact::new("usuario", "prefiere", "SQLite para prototipos");
    f.confidence = 0.95;
    f.source_episodes = vec!["e1".into(), "e2".into()];
    store.upsert_fact(f).await.unwrap();

    append_expired(&store, "s1", "primer ciclo").await;
    let first = Consolidator::new(store.clone(), NullSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert_eq!(first.cores_promoted, 1);

    append_expired(&store, "s1", "segundo ciclo").await;
    let second = Consolidator::new(store.clone(), NullSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert_eq!(second.cores_promoted, 0, "ya estaba en core");
    assert_eq!(store.cold().list_core(None).await.unwrap().len(), 1);
}

/// Un documento se encuentra por su trozo, no por su principio. Antes, el único vector
/// del documento representaba sus primeros ~450 caracteres (el modelo lee 128 tokens) y
/// lo de más abajo no existía para la búsqueda semántica.
#[tokio::test]
async fn a_document_is_found_by_a_paragraph_deep_inside_it() {
    use std::sync::Arc;
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let cfg = MnemosConfig {
        document_chunks: true,
        ..cfg
    };
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let store = Mnemos::open_with_embedder(cfg, Some(embedder))
        .await
        .unwrap();

    // Cada línea de relleno llena un trozo; la respuesta queda sola en el último.
    let filler: Vec<String> = (0..10)
        .map(|i| format!("{i} {}", "relleno ".repeat(54)))
        .collect();
    let answer = "Se despliega con Dokploy, primero en stage.";
    let body = format!("{}\n{answer}", filler.join("\n"));
    let doc = store
        .upsert_fact(Fact::new(
            "file:///proyecto/docs/deploy.md",
            "content",
            body,
        ))
        .await
        .unwrap();

    // HashEmbedder solo empareja textos idénticos: la consulta es el párrafo.
    let hits = store.hybrid_search_facts(answer, 5).await.unwrap();
    let top = hits.first().expect("debe encontrar el documento");
    assert_eq!(top.id, doc.id, "el resultado es el hecho del documento");
    assert!(top
        .text
        .starts_with("file:///proyecto/docs/deploy.md content"));
    assert!(
        top.text.contains(answer),
        "y trae el párrafo que responde: {}",
        top.text
    );
    assert!(top.text.len() < 600, "no el fichero entero");

    // El fichero encoge: sobran trozos y se borran.
    let before = count_chunks(&store, &doc.id).await;
    assert!(before >= 11, "{before} trozos");
    store
        .upsert_fact(Fact::new(
            "file:///proyecto/docs/deploy.md",
            "content",
            answer,
        ))
        .await
        .unwrap();
    assert_eq!(count_chunks(&store, &doc.id).await, 1);

    // Olvidar el documento olvida sus párrafos.
    store.forget_fact(&doc.id).await.unwrap();
    assert_eq!(count_chunks(&store, &doc.id).await, 0);
}

async fn count_chunks(store: &Mnemos, fact_id: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM vec_items WHERE collection = 'doc_chunks' AND id LIKE ?1",
    )
    .bind(format!("{fact_id}#%"))
    .fetch_one(store.pool())
    .await
    .unwrap();
    n
}

/// El relleno recoge los documentos indexados antes de que existieran los trozos y
/// termina cuando no queda nada.
#[tokio::test]
async fn the_backfill_chunks_old_documents_and_then_stops() {
    use std::sync::Arc;
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let cfg = MnemosConfig {
        document_chunks: true,
        ..cfg
    };
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let store = Mnemos::open_with_embedder(cfg, Some(embedder))
        .await
        .unwrap();
    let doc = store
        .upsert_fact(Fact::new("file:///a.md", "content", "Un documento corto."))
        .await
        .unwrap();
    // Simula un documento de antes: sin trozos.
    sqlx::query("DELETE FROM vec_items WHERE collection = 'doc_chunks'")
        .execute(store.pool())
        .await
        .unwrap();
    assert_eq!(count_chunks(&store, &doc.id).await, 0);

    assert_eq!(store.backfill_document_chunks(10).await.unwrap(), 1);
    assert_eq!(count_chunks(&store, &doc.id).await, 1);
    assert_eq!(
        store.backfill_document_chunks(10).await.unwrap(),
        0,
        "ya no queda nada"
    );
}

/// Cambiar el valor de un hecho no borra el anterior: pasa a la historia con el intervalo
/// en que fue verdad, y la búsqueda normal solo ve el vigente.
#[tokio::test]
async fn changing_a_fact_keeps_the_previous_value_in_history() {
    let (_d, store) = fresh().await;
    store
        .upsert_fact(Fact::new("usuario", "usa", "TypeScript"))
        .await
        .unwrap();
    // Reafirmar lo mismo no es un cambio.
    store
        .upsert_fact(Fact::new("usuario", "usa", "TypeScript"))
        .await
        .unwrap();
    assert!(store.fact_history(None, 10).await.unwrap().is_empty());

    store
        .upsert_fact(Fact::new("usuario", "usa", "Rust"))
        .await
        .unwrap();
    let history = store.fact_history(Some("usuario"), 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].object, "TypeScript");
    assert_eq!(history[0].reason, "replaced");
    assert!(history[0].valid_from <= history[0].valid_to);
    let current = store.warm().by_subject("usuario").await.unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].object, "Rust");
}

/// Los documentos cambian con cada guardado: no llenan la historia.
#[tokio::test]
async fn documents_do_not_fill_the_history() {
    let (_d, store) = fresh().await;
    for v in ["v1", "v2", "v3"] {
        store
            .upsert_fact(Fact::new("file:///notas.md", "content", v))
            .await
            .unwrap();
    }
    assert!(store.fact_history(None, 10).await.unwrap().is_empty());
}

/// Con cifrado, la historia también está cifrada en disco y se lee en claro.
#[tokio::test]
async fn history_is_encrypted_at_rest() {
    let (_d, store) = fresh_encrypted().await;
    store
        .upsert_fact(Fact::new("usuario", "vive en", "Bogotá"))
        .await
        .unwrap();
    store
        .upsert_fact(Fact::new("usuario", "vive en", "Medellín"))
        .await
        .unwrap();
    let (raw,): (String,) = sqlx::query_as("SELECT object FROM fact_history")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert!(!raw.contains("Bogotá"), "en disco no puede ir en claro");
    assert_eq!(
        store.fact_history(None, 1).await.unwrap()[0].object,
        "Bogotá"
    );
}

/// Un juez que dice qué quedó obsoleto: el viejo sale de lo vigente y de core, y queda
/// en la historia con quién lo sustituyó.
struct JudgeSynthesizer;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for JudgeSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(episodes
            .iter()
            .map(|_| {
                let mut f = Fact::new("k3s", "corre", "Aurora de producción de Acme");
                f.confidence = 0.95;
                f
            })
            .collect())
    }

    async fn superseded(
        &self,
        cases: &[mnemos::consolidator::SupersessionCase],
    ) -> mnemos::Result<Vec<(usize, String)>> {
        Ok(cases
            .iter()
            .enumerate()
            .flat_map(|(i, (_, olds))| {
                olds.iter()
                    .filter(|o| o.predicate == "no corren en")
                    .map(move |o| (i, o.id.clone()))
            })
            .collect())
    }
}

async fn fresh_superseding() -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        supersession: mnemos::config::SupersessionMode::Auto,
        ..Default::default()
    })
    .await
    .unwrap();
    (dir, store)
}

/// Por defecto nada se cierra solo: aunque el juez diga que algo quedó obsoleto, sigue
/// vigente (como mucho, propuesto para revisar).
#[tokio::test]
async fn automatic_supersession_is_off_by_default() {
    let (_d, store) = fresh().await;
    let stale = store
        .upsert_fact(Fact::new("k3s", "no corren en", "servicios de Acme"))
        .await
        .unwrap();
    append_expired(&store, "s1", "Aurora corre en k3s").await;
    Consolidator::new(store.clone(), JudgeSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert!(store.warm().get(&stale.id).await.unwrap().is_some());
}

#[tokio::test]
async fn a_contradicted_fact_stops_being_served_but_is_remembered() {
    let (_d, store) = fresh_superseding().await;
    let mut stale = Fact::new("k3s", "no corren en", "servicios de Acme");
    stale.confidence = 0.95;
    stale.source_episodes = vec!["e1".into(), "e2".into()];
    stale.created_at = chrono::Utc::now() - chrono::Duration::days(7);
    stale.updated_at = stale.created_at;
    let stale = store.upsert_fact(stale).await.unwrap();
    // Ya promocionado a core, como en la memoria real.
    append_expired(&store, "s0", "ciclo previo").await;
    Consolidator::new(store.clone(), NullSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert!(store
        .cold()
        .has_content("k3s no corren en servicios de Acme")
        .await
        .unwrap());
    let unrelated = store
        .upsert_fact(Fact::new("k3s", "versión", "1.30"))
        .await
        .unwrap();

    append_expired(&store, "s1", "desde la unificación Aurora corre en k3s").await;
    let report = Consolidator::new(store.clone(), JudgeSynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_superseded, 1);
    assert!(
        store.warm().get(&stale.id).await.unwrap().is_none(),
        "ya no es vigente"
    );
    assert!(
        !store
            .cold()
            .has_content("k3s no corren en servicios de Acme")
            .await
            .unwrap(),
        "ni se sigue sirviendo desde core"
    );
    assert!(
        store.warm().get(&unrelated.id).await.unwrap().is_some(),
        "lo que el juez no señaló sigue igual"
    );
    let history = store.fact_history(Some("k3s"), 10).await.unwrap();
    let closed = history.iter().find(|h| h.fact_id == stale.id).unwrap();
    assert_eq!(closed.reason, "superseded");
    assert!(closed.superseded_by.is_some());
}

/// Por defecto no se trocea: los trozos se activan a propósito (`document_chunks`).
#[tokio::test]
async fn documents_are_not_chunked_unless_enabled() {
    use std::sync::Arc;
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
    let doc = store
        .upsert_fact(Fact::new("file:///a.md", "content", "Un documento."))
        .await
        .unwrap();
    assert_eq!(count_chunks(&store, &doc.id).await, 0);
}

/// Un lector de documentos de mentira: un hecho por documento, que dice de qué fichero
/// salió.
struct DocReader;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for DocReader {
    async fn extract_facts(&self, _episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(Vec::new())
    }
    fn reads_documents(&self) -> bool {
        true
    }
    async fn extract_document_facts(&self, path: &str, text: &str) -> mnemos::Result<Vec<Fact>> {
        Ok(vec![Fact::new(
            format!("doc {path}"),
            "dice",
            text.chars().take(40).collect::<String>(),
        )])
    }
}

/// Lo escrito pasa a ser memoria: cada documento se destila una vez, sus hechos citan
/// el fichero, y solo se repite si el fichero cambia.
#[tokio::test]
async fn documents_are_distilled_once_and_again_only_when_they_change() {
    let (_d, store) = fresh().await;
    store
        .upsert_fact(Fact::new(
            "file:///p/README.md",
            "content",
            "El proyecto se despliega con Dokploy.",
        ))
        .await
        .unwrap();
    let c = Consolidator::new(store.clone(), DocReader);

    let first = c.distill_documents(10).await.unwrap();
    assert_eq!((first.documents, first.facts), (1, 1));
    let facts = store.warm().by_subject("doc /p/README.md").await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(
        facts[0].source_session.as_deref(),
        Some("file:///p/README.md")
    );
    assert_eq!(facts[0].source_agent, "second-brain");

    assert_eq!(
        c.distill_documents(10).await.unwrap().documents,
        0,
        "sin cambios, no se repite"
    );

    store
        .upsert_fact(Fact::new(
            "file:///p/README.md",
            "content",
            "El proyecto ahora corre en k3s.",
        ))
        .await
        .unwrap();
    assert_eq!(
        c.distill_documents(10).await.unwrap().documents,
        1,
        "cambió: se destila otra vez"
    );
    let facts = store.warm().by_subject("doc /p/README.md").await.unwrap();
    assert!(facts[0].object.contains("k3s"));
    // Y lo que decía antes queda en la historia, no se pierde.
    assert!(store
        .fact_history(Some("doc /p/README.md"), 5)
        .await
        .unwrap()
        .iter()
        .any(|h| h.object.contains("Dokploy")));
}

/// Las copias en worktrees y los contenidos repetidos no gastan GPU dos veces.
#[tokio::test]
async fn worktree_copies_and_duplicates_are_distilled_once() {
    let (_d, store) = fresh().await;
    let same = "Mismo texto en dos sitios.";
    for path in [
        "file:///p/README.md",
        "file:///p/otro/README.md",
        "file:///p/.wt-feature/README.md",
    ] {
        store
            .upsert_fact(Fact::new(path, "content", same))
            .await
            .unwrap();
    }
    let c = Consolidator::new(store.clone(), DocReader);
    assert_eq!(c.distill_documents(10).await.unwrap().documents, 1);
    assert_eq!(c.distill_documents(10).await.unwrap().documents, 0);
}

/// Un sintetizador que no sabe leer documentos no los da por destilados: si no, se
/// quedarían fuera para siempre cuando llegue uno que sí.
#[tokio::test]
async fn a_synthesizer_that_cannot_read_documents_leaves_them_pending() {
    let (_d, store) = fresh().await;
    store
        .upsert_fact(Fact::new("file:///p/README.md", "content", "Algo."))
        .await
        .unwrap();
    let heuristic = Consolidator::new(store.clone(), HeuristicSynthesizer);
    assert_eq!(heuristic.distill_documents(10).await.unwrap().documents, 0);
    assert_eq!(
        store
            .documents_pending_distillation(10)
            .await
            .unwrap()
            .len(),
        1
    );
}

/// Primero lo que dice cómo se trabaja en un proyecto.
#[test]
fn instructions_and_readmes_come_first() {
    use mnemos::store::document_priority as p;
    assert!(p("/p/CLAUDE.md") < p("/p/README.md"));
    assert!(p("/p/README.md") < p("/p/docs/ARCHITECTURE.md"));
    assert!(p("/p/docs/ARCHITECTURE.md") < p("/p/docs/notas.md"));
    assert!(p("/p/docs/notas.md") < p("/p/notas.md"));
    assert!(p("/p/notas.md") < p("/p/CHANGELOG.md"));
}

/// Una nota suelta no gasta GPU: la búsqueda ya la encuentra por fragmentos.
#[tokio::test]
async fn only_valuable_documents_are_distilled() {
    let (_d, store) = fresh().await;
    for (path, body) in [
        ("file:///p/notas/idea.md", "una idea suelta"),
        ("file:///p/CLAUDE.md", "reglas del proyecto"),
    ] {
        store
            .upsert_fact(Fact::new(path, "content", body))
            .await
            .unwrap();
    }
    let pending = store.documents_pending_distillation(10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].subject, "file:///p/CLAUDE.md");
}

/// Un worktree se reconoce por su `.git`, se llame como se llame la carpeta.
#[tokio::test]
async fn worktrees_are_recognised_by_their_git_file() {
    let (_d, store) = fresh().await;
    let tmp = TempDir::new().unwrap();
    let main = tmp.path().join("repo");
    let wt = tmp.path().join("repo-wt-login");
    std::fs::create_dir_all(main.join(".git/worktrees/login")).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(
        wt.join(".git"),
        format!("gitdir: {}\n", main.join(".git/worktrees/login").display()),
    )
    .unwrap();
    for (dir, body) in [(&main, "original"), (&wt, "copia en la rama")] {
        store
            .upsert_fact(Fact::new(
                format!("file://{}/README.md", dir.display()),
                "content",
                body,
            ))
            .await
            .unwrap();
    }
    let pending = store.documents_pending_distillation(10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].object.contains("original"));
}

/// «project usa Vitest» no dice de qué proyecto: se pone el nombre del repo.
struct VagueReader;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for VagueReader {
    async fn extract_facts(&self, _episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(Vec::new())
    }
    fn reads_documents(&self) -> bool {
        true
    }
    async fn extract_document_facts(&self, _path: &str, _text: &str) -> mnemos::Result<Vec<Fact>> {
        Ok(vec![
            Fact::new("project", "usa", "Vitest"),
            Fact::new("API de pagos", "usa", "Postgres"),
        ])
    }
}

#[tokio::test]
async fn a_vague_subject_becomes_the_project_name() {
    let (_d, store) = fresh().await;
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("tienda-web");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    store
        .upsert_fact(Fact::new(
            format!("file://{}/CLAUDE.md", repo.display()),
            "content",
            "Usamos Vitest.",
        ))
        .await
        .unwrap();
    Consolidator::new(store.clone(), VagueReader)
        .distill_documents(5)
        .await
        .unwrap();
    assert_eq!(
        store.warm().by_subject("tienda-web").await.unwrap().len(),
        1
    );
    assert_eq!(
        store.warm().by_subject("API de pagos").await.unwrap().len(),
        1
    );
    assert!(store.warm().by_subject("project").await.unwrap().is_empty());
}

/// Un LLM cita solo los mensajes de los que sale cada hecho, pero leyó todos: la sesión
/// entera se archiva y no queda nada reintentándose cada hora.
struct PreciseReader;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for PreciseReader {
    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        let mut f = Fact::new("usuario", "usa", "Postgres");
        f.source_episodes = vec![episodes[0].id.clone()];
        Ok(vec![f])
    }
    fn reads_whole_batch(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn a_precise_citation_still_archives_what_was_read() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "uso Postgres").await;
    append_expired(&store, "s1", "gracias, eso era todo").await;
    let report = Consolidator::new(store.clone(), PreciseReader)
        .run_once()
        .await
        .unwrap();
    assert_eq!(report.episodes_archived, 2);
    let f = &store.warm().by_subject("usuario").await.unwrap()[0];
    assert_eq!(
        f.source_episodes.len(),
        1,
        "pero cita solo el mensaje del que sale"
    );
}

/// Un juez que se equivocó se deshace: el hecho vuelve tal cual, con sus citas, y sale de
/// la historia porque nunca dejó de ser verdad.
#[tokio::test]
async fn a_wrong_supersession_can_be_undone() {
    let (_d, store) = fresh_encrypted().await;
    let mut good = Fact::new("api-core", "no guarda", "contraseñas en claro");
    good.source_episodes = vec!["e1".into()];
    let good = store.upsert_fact(good).await.unwrap();
    let other = store
        .upsert_fact(Fact::new("api-core", "está en", "procedimientos"))
        .await
        .unwrap();
    store.supersede_fact(&good.id, &other.id).await.unwrap();
    assert!(store.warm().get(&good.id).await.unwrap().is_none());

    let (restored, skipped) = store.restore_superseded(None).await.unwrap();
    assert_eq!((restored, skipped), (1, 0));
    let back = store
        .warm()
        .get(&good.id)
        .await
        .unwrap()
        .expect("vuelve con su id");
    assert_eq!(
        back.object, "contraseñas en claro",
        "y se lee en claro: seguía cifrado"
    );
    assert_eq!(back.source_episodes, vec!["e1".to_string()], "con su cita");
    assert!(store.fact_history(None, 10).await.unwrap().is_empty());
}

/// Por defecto el juez propone y la persona decide: el viejo va a la cola de revisión con
/// lo que lo contradice, y no se cierra hasta que alguien lo diga.
#[tokio::test]
async fn by_default_a_contradiction_is_proposed_not_applied() {
    let (_d, store) = fresh().await;
    let mut stale = Fact::new("k3s", "no corren en", "servicios de Acme");
    stale.created_at = chrono::Utc::now() - chrono::Duration::days(7);
    stale.updated_at = stale.created_at;
    let stale = store.upsert_fact(stale).await.unwrap();
    append_expired(&store, "s1", "Aurora corre en k3s").await;
    let report = Consolidator::new(store.clone(), JudgeSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert_eq!(report.facts_superseded, 1, "una propuesta");
    let kept = store
        .warm()
        .get(&stale.id)
        .await
        .unwrap()
        .expect("sigue vigente");
    assert!(kept.needs_review, "pero pendiente de revisar");
    let proposals = store.supersession_suggestions().await.unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].0, stale.id);
    assert_eq!(proposals[0].1.subject, "k3s");

    // «Sigue siendo verdad»: la propuesta desaparece.
    store.confirm_fact(&stale.id).await.unwrap();
    assert!(store.supersession_suggestions().await.unwrap().is_empty());
}

/// «Ya no es verdad»: se cierra como cualquier obsolescencia y la propuesta se va.
#[tokio::test]
async fn accepting_a_proposal_closes_the_fact_into_history() {
    let (_d, store) = fresh().await;
    let old = store
        .upsert_fact(Fact::new("api", "corre en", "Heroku"))
        .await
        .unwrap();
    let new = store
        .upsert_fact(Fact::new("api", "se migró a", "k3s"))
        .await
        .unwrap();
    store.suggest_supersession(&old.id, &new.id).await.unwrap();
    store.supersede_fact(&old.id, &new.id).await.unwrap();
    assert!(store.warm().get(&old.id).await.unwrap().is_none());
    assert!(store.supersession_suggestions().await.unwrap().is_empty());
    assert_eq!(
        store.fact_history(Some("api"), 5).await.unwrap()[0].reason,
        "superseded"
    );
}

/// Con cifrado, la tabla de vectores tampoco guarda el texto en claro: antes, el objeto
/// estaba cifrado en `facts` y entero a la vista en `vec_items`.
#[tokio::test]
async fn vectors_do_not_keep_text_in_clear() {
    use std::sync::Arc;
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: Some(mnemos::Cipher::generate_key()),
        ..Default::default()
    };
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let store = Mnemos::open_with_embedder(cfg, Some(embedder))
        .await
        .unwrap();
    store
        .upsert_fact(Fact::new("usuario", "vive en", "Medellín"))
        .await
        .unwrap();
    let (text, payload): (String, Option<String>) =
        sqlx::query_as("SELECT text, payload FROM vec_items WHERE collection = 'facts'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(
        !text.contains("Medellín") && text.starts_with("enc:"),
        "{text}"
    );
    assert!(payload.is_some_and(|p| p.starts_with("enc:")));
    // Y la búsqueda devuelve el texto legible.
    let hits = store
        .semantic_search_facts("usuario vive en Medellín", 3)
        .await
        .unwrap();
    assert!(hits[0].text.contains("Medellín"));
}

/// Activar la clave sobre una base existente: `encrypt_existing` cifra lo que estaba en
/// claro, todo se sigue leyendo, y no queda nada a la vista.
#[tokio::test]
async fn an_existing_database_can_be_encrypted_in_place() {
    let dir = TempDir::new().unwrap();
    let plain = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    {
        let store = Mnemos::open(plain.clone()).await.unwrap();
        store
            .upsert_fact(Fact::new("usuario", "usa", "TypeScript"))
            .await
            .unwrap();
        store
            .upsert_fact(Fact::new("usuario", "usa", "Rust"))
            .await
            .unwrap();
        store
            .hot()
            .append(Episode::new(
                "s1",
                Role::User,
                "mi clínica está en Medellín",
            ))
            .await
            .unwrap();
    }
    let key = mnemos::Cipher::generate_key();
    let store = Mnemos::open(MnemosConfig {
        encryption_key: Some(key),
        ..plain
    })
    .await
    .unwrap();
    let report = store.encrypt_existing().await.unwrap();
    let total: usize = report.iter().map(|(_, n)| n).sum();
    assert!(total >= 3, "{report:?}");

    for (table, col) in [
        ("facts", "object"),
        ("episodes", "content"),
        ("fact_history", "object"),
    ] {
        let rows: Vec<(String,)> = sqlx::query_as(&format!("SELECT {col} FROM {table}"))
            .fetch_all(store.pool())
            .await
            .unwrap();
        assert!(
            rows.iter().all(|(v,)| v.starts_with("enc:")),
            "{table}.{col} en claro"
        );
    }
    assert_eq!(
        store.warm().by_subject("usuario").await.unwrap()[0].object,
        "Rust"
    );
    assert_eq!(
        store.fact_history(None, 5).await.unwrap()[0].object,
        "TypeScript"
    );
    assert!(store.hot().recent("s1", 5).await.unwrap()[0]
        .content
        .contains("Medellín"));
    assert!(
        store.encrypt_existing().await.unwrap().is_empty(),
        "la segunda vez no hay nada"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// El modelo falla a trozos: lo que no leyó no se da por leído
// ─────────────────────────────────────────────────────────────────────────────

/// Lee la conversación entera como un LLM, pero «falla» en los episodios cuyo texto
/// contiene `rompe`, y deja de contestar si alguno contiene `caído`.
struct FlakyReader;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for FlakyReader {
    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(self.extract(episodes).await?.facts)
    }

    async fn extract(
        &self,
        episodes: &[Episode],
    ) -> mnemos::Result<mnemos::consolidator::Extraction> {
        let mut out = mnemos::consolidator::Extraction::default();
        for e in episodes {
            if e.content.contains("caído") {
                out.unavailable = true;
                out.failed.push(e.id.clone());
            } else if e.content.contains("rompe") {
                out.failed.push(e.id.clone());
            } else if e.content.contains("prefiero") {
                let mut f = Fact::new("user", format!("dijo-{}", e.id), e.content.clone());
                f.source_episodes = vec![e.id.clone()];
                out.facts.push(f);
            }
        }
        Ok(out)
    }

    fn reads_whole_batch(&self) -> bool {
        true
    }
}

/// El fallo real: un fragmento daba hechos, otro fallaba, y la sesión entera se
/// archivaba como destilada. Lo que el modelo no leyó tiene que seguir pendiente.
#[tokio::test]
async fn a_failed_fragment_is_not_archived_with_the_rest_of_its_session() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "prefiero Rust").await;
    append_expired(&store, "s1", "esto rompe al modelo").await;

    let report = Consolidator::new(store.clone(), FlakyReader)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_created, 1);
    assert_eq!(report.episodes_archived, 1);
    assert_eq!(report.episodes_kept, 1);
    assert_eq!(store.hot().undistilled_count().await.unwrap(), 1);
}

/// «Aquí no hay nada duradero» es una respuesta válida de un modelo que leyó la
/// conversación: se archiva. Antes se reintentaba cada hora para siempre.
#[tokio::test]
async fn a_session_with_nothing_durable_is_archived_once_read() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "ok, gracias").await;

    let report = Consolidator::new(store.clone(), FlakyReader)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_created, 0);
    assert_eq!(report.episodes_archived, 1);
    assert_eq!(store.hot().undistilled_count().await.unwrap(), 0);
    assert_eq!(store.hot().archived_count().await.unwrap(), 1);
}

/// Lo que el modelo no sabe leer deja de reintentarse al agotar los intentos, sin
/// borrarse, y `retry_parked` lo devuelve a la cola.
#[tokio::test]
async fn an_unreadable_episode_is_parked_after_the_attempt_cap_not_deleted() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        consolidation_max_attempts: 2,
        ..Default::default()
    })
    .await
    .unwrap();
    append_expired(&store, "s1", "esto rompe al modelo").await;
    let c = Consolidator::new(store.clone(), FlakyReader);

    assert_eq!(c.run_once().await.unwrap().episodes_processed, 1);
    let second = c.run_once().await.unwrap();
    assert_eq!(second.episodes_processed, 1);
    assert_eq!(second.episodes_parked, 1);

    let third = c.run_once().await.unwrap();
    assert_eq!(
        third.episodes_processed, 0,
        "apartado: ya no se le da al modelo"
    );
    assert_eq!(
        store.hot().undistilled_count().await.unwrap(),
        1,
        "apartado no es borrado"
    );

    assert_eq!(store.hot().retry_parked().await.unwrap(), 1);
    assert_eq!(c.run_once().await.unwrap().episodes_processed, 1);
}

/// Un motor que no contesta no gasta intentos: tras una semana apagado, nada queda
/// apartado por culpa del motor.
#[tokio::test]
async fn an_unavailable_engine_does_not_spend_attempts() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        consolidation_max_attempts: 2,
        ..Default::default()
    })
    .await
    .unwrap();
    append_expired(&store, "s1", "el motor está caído").await;
    let c = Consolidator::new(store.clone(), FlakyReader);

    for _ in 0..5 {
        let r = c.run_once().await.unwrap();
        assert_eq!(r.episodes_processed, 1);
        assert_eq!(r.episodes_parked, 0);
    }
}

/// Una sesión que falla no impide archivar las demás del mismo ciclo.
#[tokio::test]
async fn one_failing_session_does_not_block_the_others() {
    struct FailsOnB;
    #[async_trait::async_trait]
    impl mnemos::consolidator::Synthesizer for FailsOnB {
        async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
            if episodes[0].session_id == "b" {
                return Err(mnemos::Error::Other("fallo de la sesión b".into()));
            }
            Ok(episodes
                .iter()
                .map(|e| Fact::new("user", "dijo", e.content.clone()))
                .collect())
        }
    }
    let (_d, store) = fresh().await;
    append_expired(&store, "a", "prefiero Rust").await;
    append_expired(&store, "b", "prefiero Go").await;

    let report = Consolidator::new(store.clone(), FailsOnB)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.episodes_archived, 1);
    assert_eq!(report.episodes_kept, 1);
}

/// `prune` no borra conversaciones pendientes de destilar.
#[tokio::test]
async fn prune_never_deletes_episodes_awaiting_distillation() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "una conversación pendiente").await;
    assert_eq!(store.prune().await.unwrap(), 0);
    assert_eq!(store.hot().undistilled_count().await.unwrap(), 1);
}

// ─────────────────────────────────────────────────────────────────────────────
// Reparar la confianza que dejó el decaimiento compuesto
// ─────────────────────────────────────────────────────────────────────────────

async fn set_confidence(store: &Mnemos, id: &str, confidence: f32, review: bool) {
    sqlx::query(
        "UPDATE facts SET confidence = ?1, base_confidence = NULL, needs_review = ?2 WHERE id = ?3",
    )
    .bind(confidence)
    .bind(review)
    .bind(id)
    .execute(store.warm().pool_for_tests())
    .await
    .unwrap();
}

#[tokio::test]
async fn repair_estimates_destroyed_confidence_and_can_be_undone() {
    let (_d, store) = fresh().await;
    // Dañado: 30 días y confianza casi nula. Debería rondar 0.9 × 0.5 = 0.45.
    let damaged = Fact::new("alice", "knows", "rust");
    store.warm().upsert(damaged.clone()).await.unwrap();
    backdate(&store, &damaged.id, 30).await;
    set_confidence(&store, &damaged.id, 0.004, true).await;
    // Sano: 30 días y la confianza que le toca a un hecho de base 0.8. No se toca.
    let healthy = Fact::new("bob", "knows", "go");
    store.warm().upsert(healthy.clone()).await.unwrap();
    backdate(&store, &healthy.id, 30).await;
    set_confidence(&store, &healthy.id, 0.4, false).await;
    // Documento dañado: vuelve a 1.0.
    let doc = Fact::new("file:///tmp/a.md", "content", "texto");
    store.warm().upsert(doc.clone()).await.unwrap();
    set_confidence(&store, &doc.id, 0.02, true).await;

    let dry = store.repair_confidence(true).await.unwrap();
    assert_eq!((dry.documents, dry.facts), (1, 1));
    let untouched = store.warm().get(&damaged.id).await.unwrap().unwrap();
    assert!(untouched.confidence < 0.01, "dry-run no escribe");

    let report = store.repair_confidence(false).await.unwrap();
    assert_eq!(
        (report.documents, report.facts, report.review_cleared),
        (1, 1, 2)
    );
    let get = |id: String| {
        let store = store.clone();
        async move { store.warm().get(&id).await.unwrap().unwrap() }
    };
    let a = get(damaged.id.clone()).await;
    assert!(
        (a.confidence - 0.45).abs() < 0.01,
        "confidence={}",
        a.confidence
    );
    assert!(!a.needs_review);
    assert!((get(healthy.id.clone()).await.confidence - 0.4).abs() < 0.001);
    assert!((get(doc.id.clone()).await.confidence - 1.0).abs() < 0.001);

    // Repetirlo no cambia nada, y el decaimiento respeta lo reparado.
    let again = store.repair_confidence(false).await.unwrap();
    assert_eq!((again.documents, again.facts), (0, 0));
    store.decay_facts(false).await.unwrap();
    assert!((get(damaged.id.clone()).await.confidence - 0.45).abs() < 0.01);

    // Y se puede deshacer.
    assert_eq!(
        store
            .warm()
            .restore_confidence(&report.previous)
            .await
            .unwrap(),
        2
    );
    let back = get(damaged.id.clone()).await;
    assert!(back.confidence < 0.01 && back.needs_review);
}

/// La marca que puso el juez de contradicciones no la quita la reparación.
#[tokio::test]
async fn repair_keeps_the_review_flag_of_a_contested_fact() {
    let (_d, store) = fresh().await;
    let old = store
        .upsert_fact(Fact::new("aurora", "corre en", "docker"))
        .await
        .unwrap();
    let new = store
        .upsert_fact(Fact::new("aurora-prod", "corre en", "k3s"))
        .await
        .unwrap();
    store.suggest_supersession(&old.id, &new.id).await.unwrap();
    backdate(&store, &old.id, 30).await;
    sqlx::query("UPDATE facts SET confidence = 0.003 WHERE id = ?1")
        .bind(&old.id)
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    let report = store.repair_confidence(false).await.unwrap();
    assert_eq!(report.facts, 1);
    assert_eq!(report.review_cleared, 0);
    assert!(
        store
            .warm()
            .get(&old.id)
            .await
            .unwrap()
            .unwrap()
            .needs_review
    );
}

/// Olvidar un hecho olvida también sus versiones anteriores.
#[tokio::test]
async fn forgetting_a_fact_also_forgets_its_history() {
    let (_d, store) = fresh().await;
    store
        .upsert_fact(Fact::new("aurora", "corre en", "docker"))
        .await
        .unwrap();
    let now = store
        .upsert_fact(Fact::new("aurora", "corre en", "k3s"))
        .await
        .unwrap();
    assert_eq!(
        store
            .warm()
            .history(Some("aurora"), 10)
            .await
            .unwrap()
            .len(),
        1
    );

    store.forget_fact(&now.id).await.unwrap();

    assert!(store
        .warm()
        .history(Some("aurora"), 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store.warm().by_subject("aurora").await.unwrap().is_empty());
}

/// Lo que sale de una base cifrada sale sellado, y un texto manipulado no abre.
#[tokio::test]
async fn an_export_from_an_encrypted_store_is_sealed_and_tamper_evident() {
    let (_d, store) = fresh_encrypted().await;
    let sealed = store
        .seal("la memoria entera")
        .expect("base cifrada: sella");
    assert!(!sealed.contains("memoria"));
    assert_eq!(store.unseal(&sealed).unwrap(), "la memoria entera");

    let mut tampered = sealed.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    assert!(store.unseal(&tampered).is_err());

    // Otra base, sin clave, no puede abrirlo; y sin cifrado no hay nada que sellar.
    let (_d2, plain) = fresh().await;
    assert!(plain.unseal(&sealed).is_err());
    assert!(plain.seal("x").is_none());
    assert_eq!(plain.unseal("texto en claro").unwrap(), "texto en claro");
}

/// Buscar en hechos y en core con la misma pregunta embebe la pregunta una sola vez.
#[tokio::test]
async fn one_question_is_embedded_once_across_layers() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Counting(mnemos::HashEmbedder, AtomicUsize);
    #[async_trait::async_trait]
    impl mnemos::Embedder for Counting {
        fn dim(&self) -> usize {
            self.0.dim()
        }
        fn model_id(&self) -> String {
            self.0.model_id()
        }
        async fn embed(&self, text: &str) -> mnemos::Result<Vec<f32>> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.embed(text).await
        }
    }
    let dir = TempDir::new().unwrap();
    let embedder =
        std::sync::Arc::new(Counting(mnemos::HashEmbedder::new(64), AtomicUsize::new(0)));
    let store = Mnemos::open_with_embedder(
        MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            embedding_dim: 64,
            ..Default::default()
        },
        Some(embedder.clone()),
    )
    .await
    .unwrap();
    store
        .upsert_fact(Fact::new("user", "prefiere", "Rust"))
        .await
        .unwrap();
    let before = embedder.1.load(Ordering::SeqCst);

    store
        .semantic_search_facts("qué lenguaje prefiere", 5)
        .await
        .unwrap();
    store
        .semantic_search_core("qué lenguaje prefiere", 5)
        .await
        .unwrap();
    store
        .semantic_search_facts("qué lenguaje prefiere", 5)
        .await
        .unwrap();
    assert_eq!(embedder.1.load(Ordering::SeqCst) - before, 1);

    store
        .semantic_search_facts("otra pregunta", 5)
        .await
        .unwrap();
    assert_eq!(embedder.1.load(Ordering::SeqCst) - before, 2);
}

// ─────────────────────────────────────────────────────────────────────────────
// Índice de texto completo de los hechos
// ─────────────────────────────────────────────────────────────────────────────

fn words(q: &str) -> Vec<String> {
    q.split_whitespace().map(String::from).collect()
}

/// Con más de 5 000 hechos, el más antiguo se sigue encontrando por palabras. Antes la
/// búsqueda solo leía los 5 000 más recientes.
#[tokio::test]
async fn keyword_search_reaches_facts_older_than_the_newest_five_thousand() {
    let (_d, store) = fresh().await;
    let mut old = Fact::new("facturación", "usa", "pasarela Wompi");
    old.updated_at = chrono::Utc::now() - chrono::Duration::days(400);
    store.warm().upsert(old).await.unwrap();
    let mut tx = store.pool().begin().await.unwrap();
    for i in 0..5_100 {
        sqlx::query(
            "INSERT INTO facts (id, subject, predicate, object, updated_at)
             VALUES (?1, ?2, 'es', 'relleno', ?3)",
        )
        .bind(format!("relleno-{i}"))
        .bind(format!("cosa{i}"))
        .bind(chrono::Utc::now())
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let found = store.warm().search(&words("wompi"), 5).await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].subject, "facturación");
}

/// El orden es BM25: la palabra rara manda sobre la común, el plural encuentra el
/// singular y los acentos no estorban.
#[tokio::test]
async fn keyword_search_ranks_rare_words_first_and_matches_plurals_and_accents() {
    let (_d, store) = fresh().await;
    for i in 0..30 {
        store
            .upsert_fact(Fact::new(format!("servicio{i}"), "corre en", "producción"))
            .await
            .unwrap();
    }
    store
        .upsert_fact(Fact::new(
            "el servidor",
            "corre en",
            "Hetzner de producción",
        ))
        .await
        .unwrap();
    let found = store
        .warm()
        .search(&words("producción hetzner"), 3)
        .await
        .unwrap();
    assert_eq!(found[0].subject, "el servidor", "{found:?}");

    let found = store.warm().search(&words("servidores"), 3).await.unwrap();
    assert!(found.is_empty(), "un plural no es prefijo de su singular");
    let found = store.warm().search(&words("servid"), 3).await.unwrap();
    assert_eq!(found[0].subject, "el servidor");
    let found = store.warm().search(&words("produccion"), 40).await.unwrap();
    assert_eq!(found.len(), 31, "sin acento encuentra lo acentuado");
}

/// El índice sigue a la tabla: lo que cambia se reindexa y lo olvidado desaparece.
#[tokio::test]
async fn the_text_index_follows_updates_and_deletions() {
    let (_d, store) = fresh().await;
    let f = store
        .upsert_fact(Fact::new("api", "usa", "Postgres"))
        .await
        .unwrap();
    assert_eq!(
        store
            .warm()
            .search(&words("postgres"), 5)
            .await
            .unwrap()
            .len(),
        1
    );

    let f2 = store
        .upsert_fact(Fact::new("api", "usa", "SQLite"))
        .await
        .unwrap();
    assert!(store
        .warm()
        .search(&words("postgres"), 5)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .warm()
            .search(&words("sqlite"), 5)
            .await
            .unwrap()
            .len(),
        1
    );

    store.forget_fact(&f2.id).await.unwrap();
    let _ = f;
    assert!(store
        .warm()
        .search(&words("sqlite"), 5)
        .await
        .unwrap()
        .is_empty());
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM facts_fts")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// Con cifrado, el índice no guarda el objeto: ni al escribir, ni después de cifrar una
/// base que estaba en claro. La búsqueda sigue encontrando, descifrando en memoria.
#[tokio::test]
async fn the_text_index_never_holds_an_encrypted_object_in_clear() {
    let dir = TempDir::new().unwrap();
    let plain = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    {
        let store = Mnemos::open(plain.clone()).await.unwrap();
        store
            .upsert_fact(Fact::new("clínica", "está en", "Zanahoria9Medellín"))
            .await
            .unwrap();
        assert_eq!(
            store
                .warm()
                .search(&words("zanahoria9medellín"), 5)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    let store = Mnemos::open(MnemosConfig {
        encryption_key: Some(mnemos::Cipher::generate_key()),
        ..plain
    })
    .await
    .unwrap();
    store.encrypt_existing().await.unwrap();
    store
        .upsert_fact(Fact::new("clínica", "atiende", "Pepinillo7Consultas"))
        .await
        .unwrap();

    let indexed: Vec<(String,)> = sqlx::query_as("SELECT object FROM facts_fts")
        .fetch_all(store.pool())
        .await
        .unwrap();
    assert_eq!(indexed.len(), 2);
    assert!(indexed.iter().all(|(o,)| o.is_empty()), "{indexed:?}");
    for word in ["zanahoria9medellín", "pepinillo7consultas"] {
        let (n,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM facts_fts WHERE facts_fts MATCH ?1")
                .bind(format!("\"{word}\""))
                .fetch_one(store.pool())
                .await
                .unwrap();
        assert_eq!(n, 0, "{word} sigue en el índice");
        assert_eq!(store.warm().search(&words(word), 5).await.unwrap().len(), 1);
    }

    // Tampoco en los bytes del fichero: los segmentos viejos del índice se descartaron.
    store.pool().close().await;
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            assert!(!text.contains("zanahoria9"), "en claro en {path:?}");
        }
    }
}

/// Un lector que saca una regla por línea: sujeto = primera palabra.
struct RuleReader;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for RuleReader {
    async fn extract_facts(&self, _episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(Vec::new())
    }
    fn reads_documents(&self) -> bool {
        true
    }
    async fn extract_document_facts(&self, _path: &str, text: &str) -> mnemos::Result<Vec<Fact>> {
        Ok(text
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(subject, rule)| Fact::new(subject, "regla", rule))
            .collect())
    }
}

/// Destilar a petición: sin aplicar no escribe nada; al aplicar, las reglas que el
/// fichero ya no trae pasan a la historia en vez de quedarse vigentes para siempre. Y un
/// fichero de instrucciones se lee entero, no solo sus primeros 6 000 caracteres.
#[tokio::test]
async fn redistilling_a_document_retires_what_it_no_longer_says() {
    let (_d, store) = fresh().await;
    let doc = "file:///home/u/CLAUDE.md";
    store
        .upsert_fact(Fact::new(doc, "content", "commits en inglés\nsudo no hay"))
        .await
        .unwrap();
    let c = Consolidator::new(store.clone(), RuleReader);

    let preview = c.distill_matching("CLAUDE.md", 5, false).await.unwrap();
    assert_eq!(preview[0].facts.len(), 2);
    assert!(store.warm().distilled_from(doc).await.unwrap().is_empty());

    c.distill_matching("CLAUDE.md", 5, true).await.unwrap();
    assert_eq!(store.warm().distilled_from(doc).await.unwrap().len(), 2);

    let padding = "x".repeat(7_000);
    store
        .upsert_fact(Fact::new(
            doc,
            "content",
            format!("commits en inglés siempre\n{padding}\ndeploys stage primero"),
        ))
        .await
        .unwrap();
    let again = c.distill_matching("CLAUDE.md", 5, true).await.unwrap();
    assert_eq!(again[0].retired.len(), 1);
    assert_eq!(again[0].retired[0].subject, "sudo");

    let mut now: Vec<String> = store
        .warm()
        .distilled_from(doc)
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.subject)
        .collect();
    now.sort();
    assert_eq!(
        now,
        ["commits", "deploys"],
        "la regla del final también se leyó"
    );
    let history = store.fact_history(Some("sudo"), 5).await.unwrap();
    assert_eq!(history[0].reason, "redistilled");
    assert!(store
        .warm()
        .search(&words("sudo"), 5)
        .await
        .unwrap()
        .is_empty());
}

/// Destilador que devuelve lo que `qwen3:8b` devolvía de verdad: tripletas que pasan el
/// esquema y no dicen nada, mezcladas con una buena.
struct SloppySynthesizer;

#[async_trait::async_trait]
impl mnemos::consolidator::Synthesizer for SloppySynthesizer {
    async fn extract_facts(&self, _episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(vec![
            Fact::new("Daniel", "prefiere", "SQLite"),
            Fact::new("Samuel", "tiene correo del simulador", "Samuel"),
            Fact::new("pwa", "producción", "producción"),
            Fact::new("user", "subject", "Sí, sigue con la Fase B"),
            Fact::new("assistant", "subió ramas", "GitHub"),
        ])
    }
}

/// Lo mal formado no entra: de cinco tripletas se guardan la buena y la reparable, y el
/// informe cuenta las tres descartadas. El episodio se da por leído igualmente, o se
/// reintentaría cada hora para volver a dar las mismas.
#[tokio::test]
async fn defective_facts_from_the_distiller_are_not_stored() {
    let (_d, store) = fresh().await;
    append_expired(&store, "s1", "una conversación cualquiera").await;

    let report = Consolidator::new(store.clone(), SloppySynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(report.facts_created, 2);
    assert_eq!(report.facts_rejected, 3);
    assert_eq!(report.episodes_kept, 0, "el episodio se leyó");

    let samuel = store.warm().by_subject("Samuel").await.unwrap();
    assert_eq!(samuel.len(), 1);
    assert_eq!(samuel[0].predicate, "tiene");
    assert_eq!(samuel[0].object, "correo del simulador");
    assert!(store
        .warm()
        .by_subject("assistant")
        .await
        .unwrap()
        .is_empty());
    assert!(store.warm().by_subject("pwa").await.unwrap().is_empty());
}

/// La limpieza de lo ya guardado: sin `apply` no escribe; con `apply` retira a la
/// historia con el defecto como motivo, repara en el sitio conservando el id, y no
/// repara si la clave nueva ya es de otro hecho.
#[tokio::test]
async fn cleaning_retires_repairs_and_never_overwrites_another_fact() {
    use mnemos::CleanOutcome;
    let (_d, store) = fresh().await;
    let good = store
        .upsert_fact(Fact::new("Daniel", "prefiere", "SQLite"))
        .await
        .unwrap();
    let narrated = store
        .upsert_fact(Fact::new("assistant", "fusionado", "PR #51"))
        .await
        .unwrap();
    let stuck = store
        .upsert_fact(Fact::new("Aurora", "corre en el clúster nuevo", "Aurora"))
        .await
        .unwrap();
    // `(Lucía, usa)` ya existe: reparar el segundo lo pisaría.
    store
        .upsert_fact(Fact::new("Lucía", "usa", "Linux"))
        .await
        .unwrap();
    let blocked = store
        .upsert_fact(Fact::new("Lucía", "usa un portátil prestado", "Lucía"))
        .await
        .unwrap();

    let preview = store.clean_facts(false).await.unwrap();
    assert_eq!(preview.len(), 3);
    assert_eq!(store.warm().all().await.unwrap().len(), 5, "nada escrito");

    let done = store.clean_facts(true).await.unwrap();
    let outcome = |id: &str| done.iter().find(|a| a.fact.id == id).map(|a| &a.outcome);
    assert_eq!(outcome(&narrated.id), Some(&CleanOutcome::Retired));
    assert_eq!(outcome(&blocked.id), Some(&CleanOutcome::LeftAlone));
    assert!(outcome(&good.id).is_none());

    assert!(store.warm().get(&narrated.id).await.unwrap().is_none());
    let history = store.warm().history(Some("assistant"), 10).await.unwrap();
    assert_eq!(history[0].reason, "narrates_assistant");

    let fixed = store.warm().get(&stuck.id).await.unwrap().unwrap();
    assert_eq!(
        (fixed.predicate.as_str(), fixed.object.as_str()),
        ("corre", "en el clúster nuevo")
    );
    let untouched = store.warm().get(&blocked.id).await.unwrap().unwrap();
    assert_eq!(untouched.object, "Lucía");
    assert_eq!(store.warm().by_subject("Lucía").await.unwrap().len(), 2);

    // Pasarla otra vez no encuentra nada nuevo que hacer salvo el que se dejó.
    let again = store.clean_facts(true).await.unwrap();
    assert_eq!(again.len(), 1);
}
