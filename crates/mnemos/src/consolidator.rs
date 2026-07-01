//! Consolidator: pipeline Hot → Warm → Cold.
//!
//! Three-stage pipeline per consolidation cycle:
//!   1. Group expired Hot episodes by session (each session = one coherent context window).
//!   2. Synthesize Warm facts per session via the configured Synthesizer.
//!      Facts carry provenance: source_agent = "consolidator", source_session = session_id.
//!   3. Promote high-confidence Warm facts to Cold core memories (deduped by content_hash).

use crate::error::Result;
use crate::store::Mnemos;
use crate::types::{Episode, Fact};
use async_trait::async_trait;
use std::collections::HashMap;

/// Confidence threshold above which a Warm fact is promoted to Cold storage.
const PROMOTE_CONFIDENCE: f32 = 0.85;
/// A Warm fact must have been sourced from at least this many episodes before promotion.
const PROMOTE_MIN_EPISODES: usize = 2;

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

        // Stage 1: group by session so each LLM call sees one coherent conversation.
        let mut by_session: HashMap<String, Vec<Episode>> = HashMap::new();
        for ep in &expired {
            by_session
                .entry(ep.session_id.clone())
                .or_default()
                .push(ep.clone());
        }

        // Stage 2: synthesize facts per session, stamping provenance.
        let mut facts_created = 0usize;
        for (session_id, episodes) in &by_session {
            let mut facts = self.synthesizer.extract_facts(episodes).await?;
            for f in &mut facts {
                f.source_agent = "consolidator".into();
                if f.source_session.is_none() {
                    f.source_session = Some(session_id.clone());
                }
                f.source_episodes = episodes.iter().map(|e| e.id.clone()).collect();
            }
            for f in facts {
                self.store.upsert_fact(f).await?;
                facts_created += 1;
            }
        }

        // Stage 3: promote high-confidence Warm facts to Cold.
        let cores_promoted = self.promote_to_cold().await?;

        let episodes_purged = self.store.hot().purge_expired().await?;
        Ok(ConsolidationReport {
            episodes_processed: expired.len(),
            facts_created,
            episodes_purged,
            cores_promoted,
        })
    }

    /// Promote high-confidence Warm facts to Cold core memories.
    ///
    /// A fact qualifies when:
    ///   - confidence ≥ PROMOTE_CONFIDENCE (default 0.85)
    ///   - sourced from ≥ PROMOTE_MIN_EPISODES episodes (not a one-off)
    ///
    /// `put_core_with_source` deduplicates by content_hash, so repeated calls are safe.
    async fn promote_to_cold(&self) -> Result<usize> {
        let all_facts = self.store.warm().all().await?;
        let mut promoted = 0usize;
        for f in all_facts {
            if f.confidence < PROMOTE_CONFIDENCE || f.source_episodes.len() < PROMOTE_MIN_EPISODES {
                continue;
            }
            let content = format!("{} {} {}", f.subject, f.predicate, f.object);
            self.store
                .put_core_with_source(
                    "consolidated",
                    &content,
                    f.confidence.min(1.0),
                    f.source_session.as_deref(),
                    "consolidator",
                    f.trust_level,
                )
                .await?;
            promoted += 1;
        }
        Ok(promoted)
    }
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConsolidationReport {
    pub episodes_processed: usize,
    pub facts_created: usize,
    pub episodes_purged: u64,
    /// Warm facts promoted to Cold core memories in this cycle.
    pub cores_promoted: usize,
}

pub struct HeuristicSynthesizer;

#[async_trait]
impl Synthesizer for HeuristicSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> Result<Vec<Fact>> {
        let mut facts = Vec::new();
        for ep in episodes {
            let lower = ep.content.to_lowercase();
            if let Some(rest) = lower.strip_prefix("my name is ") {
                let name = rest
                    .split(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or("");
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
