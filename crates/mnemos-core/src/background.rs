//! Background consolidation: periodically scans expired Hot episodes,
//! extracts facts via the LLM synthesizer, and purges processed ones.

use agent_core::LlmSynthesizer;
use llm_router::Router;
use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::Mnemos;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

pub enum SynthesizerKind {
    Heuristic,
    Llm {
        router: Arc<Router>,
        model: Option<String>,
    },
}

pub fn spawn(store: Mnemos, kind: SynthesizerKind, interval_secs: u64) -> JoinHandle<()> {
    tokio::spawn(async move {
        let interval = Duration::from_secs(interval_secs.max(60));
        loop {
            tokio::time::sleep(interval).await;
            if let Err(e) = run_once(&store, &kind).await {
                tracing::warn!("consolidation iteration failed: {}", e);
            }
        }
    })
}

pub async fn run_once(store: &Mnemos, kind: &SynthesizerKind) -> anyhow::Result<()> {
    let report = match kind {
        SynthesizerKind::Heuristic => {
            let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
            c.run_once().await?
        }
        SynthesizerKind::Llm { router, model } => {
            let s = LlmSynthesizer::new(router.clone(), model.clone());
            let c = Consolidator::new(store.clone(), s);
            c.run_once().await?
        }
    };
    if report.episodes_processed > 0 || report.facts_created > 0 {
        tracing::info!(
            episodes_processed = report.episodes_processed,
            facts_created = report.facts_created,
            episodes_purged = report.episodes_purged,
            "consolidation cycle"
        );
    }
    Ok(())
}

