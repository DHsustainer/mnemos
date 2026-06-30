use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::{Episode, Fact, HashEmbedder, Mnemos, MnemosConfig, Role};
use mnemos::embeddings::Embedder;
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
    store.cold().set_identity("mnemos", Some("be useful")).await.unwrap();
    let got = store.cold().get_identity("mnemos").await.unwrap().unwrap();
    assert_eq!(got.soul.as_deref(), Some("be useful"));
    let cm = store.cold().put_core("preferences", "uses Rust", 0.9).await.unwrap();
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

    store.upsert_fact(Fact::new("user", "prefiere", "Rust")).await.unwrap();
    store.upsert_fact(Fact::new("project", "es", "Mnemos")).await.unwrap();
    store.put_core("preferences", "usa Linux", 0.9).await.unwrap();

    // Buscar el texto exacto de un fact embebido: debe volver como mejor hit.
    let hits = store.semantic_search_facts("user prefiere Rust", 5).await.unwrap();
    assert!(!hits.is_empty(), "la búsqueda semántica no devolvió nada");
    assert!(
        hits[0].text.contains("Rust"),
        "el mejor hit debería ser el fact de Rust, fue: {:?}",
        hits[0].text
    );
    assert!(hits[0].score > 0.99, "coseno de coincidencia exacta debería ~1.0, fue {}", hits[0].score);

    let core_hits = store.semantic_search_core("[preferences] usa Linux", 5).await.unwrap();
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
    let store = Mnemos::open_with_embedder(cfg, Some(embedder)).await.unwrap();

    store.upsert_fact(Fact::new("user", "prefiere", "Rust")).await.unwrap();
    store.upsert_fact(Fact::new("project", "usa", "SQLite")).await.unwrap();
    store.upsert_fact(Fact::new("clima", "es", "soleado")).await.unwrap();

    let hits = store.hybrid_search_facts("user prefiere Rust", 5).await.unwrap();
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
