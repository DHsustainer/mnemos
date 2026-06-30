//! Consolidator: pipeline Hot → Warm → Cold.
//!
//! Strategy: periodically scan Hot episodes that match heuristics
//! (statements containing "I am", "my name", "I prefer", etc.) and synthesize
//! Warm facts. Important Warm facts (high confidence + repeated) become Cold.
//!
//! The real synthesis step uses an LLM (via llm-router); this crate exposes
//! the storage API and the trait `Synthesizer` to keep mnemos LLM-agnostic.

use crate::error::Result;
use crate::store::Mnemos;
use crate::types::{Episode, Fact};
use async_trait::async_trait;

#[async_trait]
pub trait Synthesizer: Send + Sync {
    async fn extract_facts(&self, episodes: &[Episode]) -> Result<Vec<Fact>>;
}

pub struct Consolidator<S: Synthesizer> {
    store: Mnemos,
    synthesizer: S,
}

impl<S: Synthesizer> Consolidator<S> {
    pub fn new(store: Mnemos, synthesizer: S) -> Self {
        Self { store, synthesizer }
    }

    pub async fn run_once(&self) -> Result<ConsolidationReport> {
        let batch = self.store.config().consolidation_batch;
        let expired = self.store.hot().expired_batch(batch).await?;
        if expired.is_empty() {
            return Ok(ConsolidationReport::default());
        }
        let facts = self.synthesizer.extract_facts(&expired).await?;
        for f in &facts {
            self.store.upsert_fact(f.clone()).await?;
        }
        let purged = self.store.hot().purge_expired().await?;
        Ok(ConsolidationReport {
            episodes_processed: expired.len(),
            facts_created: facts.len(),
            episodes_purged: purged,
        })
    }
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConsolidationReport {
    pub episodes_processed: usize,
    pub facts_created: usize,
    pub episodes_purged: u64,
}

pub struct HeuristicSynthesizer;

#[async_trait]
impl Synthesizer for HeuristicSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> Result<Vec<Fact>> {
        let mut facts = Vec::new();
        for ep in episodes {
            let lower = ep.content.to_lowercase();
            if let Some(rest) = lower.strip_prefix("my name is ") {
                let name = rest.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                if !name.is_empty() {
                    let mut f = Fact::new("user", "name", name);
                    f.source_episodes.push(ep.id.clone());
                    facts.push(f);
                }
            }
            if let Some(rest) = lower.strip_prefix("i prefer ") {
                let mut f = Fact::new("user", "prefers", rest.trim());
                f.source_episodes.push(ep.id.clone());
                facts.push(f);
            }
        }
        Ok(facts)
    }
}
