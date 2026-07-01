//! Context-builder tests — verify identity, skills, and RAG retrieval
//! show up correctly in the system prompt.

use agent_core::context::{build_system_prompt, extract_keywords};
use mnemos::{Fact, Mnemos, MnemosConfig};
use skills::{Skill, SkillManifest, SkillRequires, Trust};
use std::path::PathBuf;
use tempfile::TempDir;

async fn store() -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    };
    let store = Mnemos::open(cfg).await.unwrap();
    (dir, store)
}

fn fake_skill() -> Skill {
    Skill {
        manifest: SkillManifest {
            id: "test/journal".into(),
            version: "0.1.0".into(),
            author: None,
            license: None,
            trust: Trust::Local,
            sha256: None,
            description: None,
            requires: SkillRequires::default(),
            tags: vec![],
        },
        body: "Always ask 3 questions before answering.".into(),
        source_dir: PathBuf::from("/tmp/test"),
    }
}

#[tokio::test]
async fn system_prompt_includes_identity_and_skill() {
    let (_d, store) = store().await;
    store
        .cold()
        .set_identity("mnemos", Some("Be honest, concise, useful."))
        .await
        .unwrap();
    let skill = fake_skill();
    let prompt = build_system_prompt(&store, "mnemos", "s1", std::slice::from_ref(&skill), "")
        .await
        .unwrap();
    assert!(prompt.contains("# Identity (mnemos)"));
    assert!(prompt.contains("Be honest"));
    assert!(prompt.contains("# Active skills"));
    assert!(prompt.contains("Always ask 3 questions"));
    assert!(prompt.contains("# Session"));
}

#[tokio::test]
async fn system_prompt_does_rag() {
    let (_d, store) = store().await;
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
        .cold()
        .put_core("preferences", "uses Linux as daily driver", 0.9)
        .await
        .unwrap();

    let prompt = build_system_prompt(
        &store,
        "mnemos",
        "s1",
        &[],
        "Daniel, what do you remember about my Rust workflow on Linux?",
    )
    .await
    .unwrap();
    assert!(prompt.contains("# Relevant memory (facts)"));
    assert!(prompt.contains("Rust over Python"));
    assert!(prompt.contains("# Relevant memory (core)"));
    assert!(prompt.contains("uses Linux"));
}

#[tokio::test]
async fn empty_state_falls_back_to_default_identity() {
    let (_d, store) = store().await;
    let prompt = build_system_prompt(&store, "mnemos", "s1", &[], "hi")
        .await
        .unwrap();
    assert!(prompt.contains("autonomous AI partner"));
}

#[test]
fn keywords_drop_stopwords() {
    let kws = extract_keywords("¿Cómo va el proyecto Mnemos en Rust?");
    assert!(kws.contains(&"proyecto".into()));
    assert!(kws.contains(&"mnemos".into()));
    assert!(kws.contains(&"rust".into()));
    assert!(!kws.contains(&"como".into()));
    assert!(!kws.contains(&"el".into()));
    assert!(!kws.contains(&"en".into()));
}
