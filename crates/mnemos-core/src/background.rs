//! Background consolidation: periodically scans expired Hot episodes, extracts facts
//! via the LLM synthesizer, and archives the distilled ones.

use crate::config::{AppConfig, WebhookConfig};
use agent_core::LlmSynthesizer;
use llm_router::{LocalEngine, Router};
use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::Mnemos;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

const DECAY_INTERVAL: Duration = Duration::from_secs(86_400); // 24 h
/// En batería, cada cuánto se mira si ha vuelto el cargador. Mirar es leer unos ficheros
/// de `/sys`: no cuesta nada, y así ponerse al día no espera a la hora siguiente.
const POWER_POLL: Duration = Duration::from_secs(300);
/// Pausa entre ciclos mientras se recupera un atasco con el cargador puesto.
const CATCH_UP_PAUSE: Duration = Duration::from_secs(30);

pub enum SynthesizerKind {
    Heuristic,
    Llm {
        router: Arc<Router>,
        model: Option<String>,
        /// Caracteres por llamada (`consolidation_chunk_chars`).
        chunk_chars: usize,
    },
}

/// Hace la copia de seguridad de hoy si falta y aplica la retención. Barato cuando ya
/// existe (mirar un fichero), así que se llama en cada vuelta del bucle. Un fallo se
/// avisa y no para nada: la siguiente vuelta lo reintenta.
async fn auto_backup(
    store: &Mnemos,
    backups: &Option<(std::path::PathBuf, crate::config::BackupConfig)>,
) {
    let Some((dir, cfg)) = backups else {
        return;
    };
    let db = store.config().sqlite_path();
    let today = chrono::Local::now().date_naive();
    match mnemos::backup::rotate(&db, dir, today, cfg.keep_daily, cfg.keep_weekly).await {
        Ok(r) => {
            if let Some(path) = r.created {
                tracing::info!(
                    copia = %path.display(),
                    borradas = r.removed.len(),
                    "copia de seguridad automática hecha y verificada"
                );
            }
        }
        Err(e) => tracing::warn!("copia de seguridad automática fallida: {e}"),
    }
}

/// Lanza el bucle de consolidación. Con `retry_local`, el motor local no estaba al
/// arrancar y se vuelve a buscar antes de cada ciclo (ver `App::spawn_consolidator`).
pub fn spawn(
    store: Mnemos,
    kind: SynthesizerKind,
    config: &AppConfig,
    retry_local: bool,
) -> JoinHandle<()> {
    let interval = Duration::from_secs(config.mnemos.consolidation_interval_secs.max(60));
    let webhooks: Vec<WebhookConfig> = config.webhooks.clone();
    let on_battery_too = config.consolidate_on_battery;
    let mut retry_local = retry_local.then(|| config.clone());
    let backups = config
        .backup
        .auto
        .then(|| (config.backup_dir(), config.backup.clone()));
    tokio::spawn(async move {
        let mut kind = kind;
        // El motor que adoptó un reintento tardío. Solo se guarda: si lo arrancó Mnemos,
        // soltarlo lo mataría.
        let mut _late_engine: Option<Arc<LocalEngine>> = None;
        // Trigger the first decay pass on next cycle, not immediately at startup.
        let mut last_decay = Instant::now() - DECAY_INTERVAL;
        let mut wait = interval;
        let mut deferred = false;

        // Lo que los hooks no pudieron grabar mientras el daemon no estaba.
        let data_dir = store.config().data_dir.clone();
        crate::spool::drain(&store, &data_dir).await;

        // La copia del día, también al arrancar: un equipo que se enciende un rato cada
        // día no tiene por qué llegar al primer ciclo.
        auto_backup(&store, &backups).await;

        loop {
            tokio::time::sleep(wait).await;
            wait = interval;
            auto_backup(&store, &backups).await;

            // También en batería: grabar un mensaje pendiente no cuesta nada.
            crate::spool::drain(&store, &data_dir).await;

            // En batería no se consolida: es casi todo el gasto de Mnemos y aplazarlo no
            // pierde nada. Se vuelve a mirar pronto para ponerse al día al enchufar.
            if !on_battery_too && crate::power::on_battery() {
                if !deferred {
                    tracing::info!("en batería: consolidación aplazada hasta conectar el cargador");
                    deferred = true;
                }
                wait = POWER_POLL.min(interval);
                continue;
            }
            if deferred {
                tracing::info!("cargador conectado: consolidando lo pendiente");
                deferred = false;
            }

            // Arrancó sin motor local: antes de cada ciclo se vuelve a mirar si ya
            // está. En cuanto aparece, el resto de ciclos lo usan.
            if let Some(cfg) = &retry_local {
                if let Some((late, engine)) = crate::app::late_local_synthesizer(cfg).await {
                    kind = late;
                    _late_engine = Some(engine);
                    retry_local = None;
                }
            }

            // Consolidation
            match run_once(&store, &kind).await {
                Ok(report) => {
                    if !webhooks.is_empty() {
                        crate::webhook::fire_all(&webhooks, &report).await;
                    }
                    // Lote lleno y con progreso: queda atasco (tras un día en batería, por
                    // ejemplo). Se sigue enseguida en vez de esperar una hora por lote. Sin
                    // progreso no se insiste: serían episodios que el sintetizador no sabe
                    // destilar, y repetirlos solo quemaría GPU.
                    let batch = store.config().consolidation_batch.max(1) as usize;
                    if report.episodes_processed >= batch && report.episodes_archived > 0 {
                        wait = CATCH_UP_PAUSE;
                    }
                }
                Err(e) => tracing::warn!("consolidation iteration failed: {}", e),
            }

            // El examen de memoria, una vez al día si el usuario tiene uno. Es lo único
            // que avisa de que la memoria responde peor sin que nadie haya tocado nada.
            match crate::exam::run_if_due(&store).await {
                Ok(Some(r)) => {
                    tracing::info!(
                        aciertos = r.correct,
                        preguntas = r.total,
                        mrr = r.mrr,
                        "examen de memoria programado"
                    );
                    let (_, history) = crate::exam::paths(&data_dir);
                    if let Some(reg) = crate::exam::regression(&crate::exam::read_history(&history))
                    {
                        tracing::warn!(
                            ahora = reg.now,
                            mejor = reg.best,
                            perdidas = %reg.lost.join(", "),
                            "el examen de memoria ha bajado"
                        );
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("examen de memoria programado fallido: {e}"),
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

/// Destila a petición los documentos cuya ruta contiene `needle` (ver
/// `Consolidator::distill_matching`). Necesita un modelo: con el destilador heurístico
/// no hay nada que hacer.
pub async fn distill_matching(
    store: &Mnemos,
    kind: &SynthesizerKind,
    needle: &str,
    limit: usize,
    apply: bool,
) -> anyhow::Result<Vec<mnemos::consolidator::DistilledDocument>> {
    match kind {
        SynthesizerKind::Heuristic => {
            anyhow::bail!("no hay modelo configurado para destilar (consolidation_model)")
        }
        SynthesizerKind::Llm {
            router,
            model,
            chunk_chars,
        } => {
            let s =
                LlmSynthesizer::new(router.clone(), model.clone()).with_chunk_chars(*chunk_chars);
            let c = Consolidator::new(store.clone(), s);
            Ok(c.distill_matching(needle, limit, apply).await?)
        }
    }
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
        SynthesizerKind::Llm {
            router,
            model,
            chunk_chars,
        } => {
            let s =
                LlmSynthesizer::new(router.clone(), model.clone()).with_chunk_chars(*chunk_chars);
            let c = Consolidator::new(store.clone(), s);
            // Conversaciones primero; luego, con el modelo ya cargado, unos pocos
            // documentos del segundo cerebro.
            let report = match c.run_once().await {
                Ok(mut r) => {
                    match c
                        .distill_documents(store.config().document_distill_per_cycle)
                        .await
                    {
                        Ok(d) => {
                            r.documents_distilled = d.documents;
                            r.document_facts = d.facts;
                            r.facts_superseded += d.superseded;
                        }
                        Err(e) => tracing::warn!("destilación de documentos: {e}"),
                    }
                    Ok(r)
                }
                Err(e) => Err(e),
            };
            // El ciclo es horario y dura segundos: el modelo no tiene por qué quedarse en
            // la GPU los minutos que el motor lo mantendría por defecto. Se libera si el
            // ciclo pudo llegar a cargarlo: si procesó algo o si falló a medias.
            if let Some(m) = model.as_deref() {
                if report.as_ref().map_or(true, |r| {
                    r.episodes_processed > 0 || r.documents_distilled > 0
                }) {
                    if let Err(e) = router.release(m).await {
                        tracing::debug!("no se pudo liberar {m}: {e}");
                    }
                }
            }
            report?
        }
    };
    if report.episodes_processed > 0
        || report.facts_created > 0
        || report.cores_promoted > 0
        || report.documents_distilled > 0
    {
        tracing::info!(
            episodes_processed = report.episodes_processed,
            facts_created = report.facts_created,
            facts_rejected = report.facts_rejected,
            cores_promoted = report.cores_promoted,
            facts_superseded = report.facts_superseded,
            documents_distilled = report.documents_distilled,
            document_facts = report.document_facts,
            episodes_archived = report.episodes_archived,
            episodes_kept = report.episodes_kept,
            episodes_parked = report.episodes_parked,
            "consolidation cycle"
        );
    }
    Ok(report)
}
