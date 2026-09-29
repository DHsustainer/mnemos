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
    assert!(report.episodes_purged >= 1);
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

#[tokio::test]
async fn decay_prunes_very_stale_facts() {
    let (_d, store) = fresh().await;

    // A low-confidence fact backdated 365 days → will decay below min_confidence (0.05)
    let mut fact = Fact::new("bob", "likes", "coffee");
    fact.confidence = 0.3;
    store.warm().upsert(fact.clone()).await.unwrap();

    sqlx::query("UPDATE facts SET updated_at = datetime('now', '-365 days') WHERE id = ?1")
        .bind(&fact.id)
        .execute(store.warm().pool_for_tests())
        .await
        .unwrap();

    let report = store.decay_facts(false).await.unwrap();
    assert_eq!(report.facts_pruned, 1);

    let remaining = store.warm().all().await.unwrap();
    assert!(remaining.is_empty());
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
        report.episodes_purged, 0,
        "sin destilar nada no se puede borrar nada"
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
        report.episodes_purged, 1,
        "ya destilado, ahora sí se consume"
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
    assert_eq!(report.episodes_purged, 2, "y solo se borra lo procesado");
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
