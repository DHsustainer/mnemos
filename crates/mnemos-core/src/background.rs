//! Background consolidation: periodically scans expired Hot episodes,
//! extracts facts via the LLM synthesizer, and purges processed ones.

use crate::config::WebhookConfig;
use agent_core::LlmSynthesizer;
use llm_router::Router;
use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::Mnemos;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

const DECAY_INTERVAL: Duration = Duration::from_secs(86_400); // 24 h

pub enum SynthesizerKind {
    Heuristic,
    Llm {
        router: Arc<Router>,
        model: Option<String>,
    },
}

pub fn spawn(
    store: Mnemos,
    kind: SynthesizerKind,
    interval_secs: u64,
    webhooks: Vec<WebhookConfig>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let interval = Duration::from_secs(interval_secs.max(60));
        // Trigger the first decay pass on next cycle, not immediately at startup.
        let mut last_decay = Instant::now() - DECAY_INTERVAL;

        loop {
            tokio::time::sleep(interval).await;

            // Consolidation
            match run_once(&store, &kind).await {
                Ok(report) => {
                    if !webhooks.is_empty() {
                        crate::webhook::fire_all(&webhooks, &report).await;
                    }
                }
                Err(e) => tracing::warn!("consolidation iteration failed: {}", e),
            }

            // Decay — once per 24 h, only when decay is enabled in config
            if last_decay.elapsed() >= DECAY_INTERVAL && store.config().decay_half_life_days > 0.0 {
                match store.decay_facts(false).await {
                    Ok(r) if r.facts_decayed > 0 || r.facts_pruned > 0 => {
                        tracing::info!(
                            decayed = r.facts_decayed,
                            pruned = r.facts_pruned,
                            "fact decay pass"
                        );
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("fact decay failed: {e}"),
                }
                last_decay = Instant::now();
            }
        }
    })
}

pub async fn run_once(
    store: &Mnemos,
    kind: &SynthesizerKind,
) -> anyhow::Result<mnemos::consolidator::ConsolidationReport> {
    let report = match kind {
        SynthesizerKind::Heuristic => {
            let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
            c.run_once().await?
        }
        SynthesizerKind::Llm { router, model } => {
            let s = LlmSynthesizer::new(router.clone(), model.clone());
            let c = Consolidator::new(store.clone(), s);
            let report = c.run_once().await;
            // El ciclo es horario y dura segundos: el modelo no tiene por qué quedarse en
            // la GPU los minutos que el motor lo mantendría por defecto. Se libera si el
            // ciclo pudo llegar a cargarlo: si procesó algo o si falló a medias.
            if let Some(m) = model.as_deref() {
                if report.as_ref().map_or(true, |r| r.episodes_processed > 0) {
                    if let Err(e) = router.release(m).await {
                        tracing::debug!("no se pudo liberar {m}: {e}");
                    }
                }
            }
            report?
        }
    };
    if report.episodes_processed > 0 || report.facts_created > 0 || report.cores_promoted > 0 {
        tracing::info!(
            episodes_processed = report.episodes_processed,
            facts_created = report.facts_created,
            cores_promoted = report.cores_promoted,
            episodes_purged = report.episodes_purged,
            episodes_kept = report.episodes_kept,
            "consolidation cycle"
        );
    }
    Ok(report)
}
