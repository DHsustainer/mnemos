//! Consolidator: pipeline Hot → Warm → Cold.
//!
//! Four stages per consolidation cycle:
//!   1. Group expired Hot episodes by session (each session = one coherent context window).
//!   2. Synthesize Warm facts per session via the configured Synthesizer.
//!      Facts carry provenance: source_agent = "consolidator", source_session = session_id.
//!   3. Promote high-confidence Warm facts to Cold core memories (deduped by content_hash).
//!   4. Cool the usage heat of every memory (gardening — runs even with nothing to consolidate).
//!
//! El enfriamiento va el **último** a propósito. Si abriera el ciclo, la promoción de la
//! etapa 3 juzgaría el uso ya partido por la mitad y el umbral de calor significaría en
//! realidad el doble de accesos de los que declara. Cerrando el ciclo, cada pasada
//! decide con el uso acumulado desde la anterior y luego lo enfría.

use crate::error::Result;
use crate::store::{Mnemos, FACTS_COLLECTION};
use crate::tier::{lfru_score, HeatDecayReport};
use crate::types::{Episode, Fact};
use async_trait::async_trait;
use std::collections::HashMap;

/// Confidence threshold above which a Warm fact is promoted to Cold storage.
const PROMOTE_CONFIDENCE: f32 = 0.85;
/// A Warm fact must have been sourced from at least this many episodes before promotion.
const PROMOTE_MIN_EPISODES: usize = 2;
/// Accesos que hacen promocionable un fact aunque venga de un solo episodio.
///
/// El criterio original —≥2 episodios— pregunta cuántas veces se **dijo** algo. Este
/// pregunta cuántas veces ha hecho falta: un fact que el recall devuelve una y otra vez
/// ya demostró su utilidad con uso medido, que es mejor evidencia que haberse repetido
/// en la conversación. La confianza sigue siendo obligatoria en ambos caminos, así que
/// el uso nunca promociona algo dudoso.
const PROMOTE_MIN_HEAT: u32 = 3;
/// Cuántos facts calientes se consideran por ciclo. Cota dura: mantiene el `IN (...)`
/// fuera del límite de parámetros de SQLite por grande que sea el almacén.
const HOT_CANDIDATES: usize = 256;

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
            // Se enfría igual: el olvido es una feature y no depende de que haya
            // episodios que consolidar. Si solo se enfriara cuando hay trabajo, un
            // sistema en reposo congelaría el ranking de uso.
            return Ok(ConsolidationReport {
                heat: self.store.heat().decay().await?,
                tombstones_pruned: crate::tombstone::prune(self.store.pool()).await?,
                ..Default::default()
            });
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
        //
        // An episode is only consumable once it has been distilled into something. The
        // ids of sessions that produced a fact go to `distilled`; everything else is
        // kept for a later cycle, so a missing or incapable synthesizer can no longer
        // eat the input silently.
        let mut facts_created = 0usize;
        let mut distilled: Vec<String> = Vec::new();
        let mut kept: Vec<String> = Vec::new();
        for (session_id, episodes) in &by_session {
            let mut facts = self.synthesizer.extract_facts(episodes).await?;

            // Qué episodios acabaron dentro de un hecho. Se recoge **por episodio**, no
            // por sesión, y eso arregla dos cosas que estaban mal a la vez:
            //
            // 1. La procedencia se sobrescribía. El sintetizador heurístico cita el
            //    episodio exacto que produjo cada hecho, y aquí se reemplazaba por «todos
            //    los de la sesión». Cada hecho acababa citando la conversación entera, lo
            //    que vacía de sentido la promesa de citas: «creo esto por [estos 40
            //    mensajes]» no es una cita, es un encogimiento de hombros.
            // 2. **Se borraban episodios que nadie había destilado.** El purgado usaba esa
            //    misma lista aplanada, así que en cuanto UN episodio de la sesión producía
            //    un hecho, se borraban todos los demás del lote. Con una sola sesión
            //    —`default`, que es la configuración por defecto y la de producción— eso
            //    significa que un «I prefer X» se llevaba por delante todo lo demás que se
            //    hubiera dicho. En un motor de memoria, perder lo que no supo resumir es
            //    el peor fallo posible.
            let mut cited: std::collections::HashSet<String> = std::collections::HashSet::new();
            for f in &mut facts {
                f.source_agent = "consolidator".into();
                if f.source_session.is_none() {
                    f.source_session = Some(session_id.clone());
                }
                if f.source_episodes.is_empty() {
                    // Un sintetizador que no cita —el de LLM ve la conversación entera y
                    // no dice de qué mensaje salió cada hecho— consume el lote completo.
                    // Ahí sí es correcto: los leyó todos para producir lo que produjo.
                    f.source_episodes = episodes.iter().map(|e| e.id.clone()).collect();
                }
                cited.extend(f.source_episodes.iter().cloned());
            }
            for f in facts {
                self.store.upsert_fact(f).await?;
                facts_created += 1;
            }
            for ep in episodes.iter() {
                if cited.contains(&ep.id) {
                    distilled.push(ep.id.clone());
                } else {
                    kept.push(ep.id.clone());
                }
            }
        }

        // Stage 3: promote high-confidence Warm facts to Cold.
        let cores_promoted = self.promote_to_cold().await?;

        // Stage 3b: el modelo de usuario aprende de los hechos, **si está encendido**.
        // Antes solo lo hacía quien ejecutara `mnemos model learn` a mano, así que un
        // aprendizaje "encendido" no aprendía nada solo. La extracción es idempotente
        // —repasar los mismos hechos no infla nada—, así que pasar sobre todos cada ciclo
        // es seguro. Y un fallo aquí no puede tumbar la consolidación: el modelo de
        // usuario es un extra sobre la memoria, no una condición para tenerla.
        if facts_created > 0 {
            match self.store.user_model().learning_enabled().await {
                Ok(true) => {
                    let learned = async {
                        let facts = self.store.warm().all().await?;
                        self.store.user_model().extract_from_facts(&facts).await
                    }
                    .await;
                    if let Err(e) = learned {
                        tracing::warn!("modelo de usuario: no se pudo aprender en este ciclo: {e}");
                    }
                }
                Ok(false) => {}
                Err(e) => tracing::warn!("modelo de usuario: estado desconocido: {e}"),
            }
        }

        let episodes_purged = self.store.hot().purge_ids(&distilled).await?;
        self.store.hot().mark_attempted(&kept).await?;
        let episodes_kept = kept.len();
        if episodes_kept > 0 {
            let backlog = self.store.hot().undistilled_count().await?;
            tracing::warn!(
                kept = episodes_kept,
                backlog,
                "episodios expirados que el sintetizador no pudo destilar: se conservan \
                 para un ciclo posterior. Si el número no baja, no hay sintetizador capaz \
                 configurado (`consolidation_model`) y la memoria no está aprendiendo nada."
            );
        }
        // Stage 4: cerrar el ciclo enfriando (ver la nota de cabecera sobre el orden) y
        // olvidando las lápidas caducadas, que es la otra mitad de la jardinería.
        let heat = self.store.heat().decay().await?;
        let tombstones_pruned = crate::tombstone::prune(self.store.pool()).await?;
        Ok(ConsolidationReport {
            episodes_processed: expired.len(),
            facts_created,
            episodes_purged,
            episodes_kept,
            cores_promoted,
            heat,
            tombstones_pruned,
        })
    }

    /// Promote high-confidence Warm facts to Cold core memories.
    ///
    /// A fact qualifies when its confidence is ≥ PROMOTE_CONFIDENCE **and** it clears one
    /// of the two evidence bars:
    ///   - sourced from ≥ PROMOTE_MIN_EPISODES episodes (se dijo más de una vez), o
    ///   - calor de uso ≥ PROMOTE_MIN_HEAT accesos (hizo falta más de una vez).
    ///
    /// `put_core_with_source` deduplicates by content_hash, so repeated calls are safe.
    async fn promote_to_cold(&self) -> Result<usize> {
        // El calor entra por el top acotado, no consultando fact a fact: la promoción es
        // un barrido sobre todo el almacén y no puede pagar una consulta por fila.
        let hot: std::collections::HashSet<String> = self
            .store
            .heat()
            .hottest(FACTS_COLLECTION, HOT_CANDIDATES)
            .await?
            .into_iter()
            .filter(|(_, score)| *score >= lfru_score(PROMOTE_MIN_HEAT, 0, 0))
            .map(|(id, _)| id)
            .collect();

        let all_facts = self.store.warm().all().await?;
        let mut promoted = 0usize;
        for f in all_facts {
            if f.confidence < PROMOTE_CONFIDENCE {
                continue;
            }
            let well_sourced = f.source_episodes.len() >= PROMOTE_MIN_EPISODES;
            if !well_sourced && !hot.contains(&f.id) {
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
    /// Episodios expirados que no se destilaron y por tanto NO se borraron.
    #[serde(default)]
    pub episodes_kept: usize,
    /// Warm facts promoted to Cold core memories in this cycle.
    pub cores_promoted: usize,
    /// Enfriamiento del calor de uso aplicado en este ciclo.
    #[serde(default)]
    pub heat: HeatDecayReport,
    /// Lápidas caducadas y olvidadas en este ciclo.
    #[serde(default)]
    pub tombstones_pruned: u64,
}

pub struct HeuristicSynthesizer;

#[async_trait]
impl Synthesizer for HeuristicSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> Result<Vec<Fact>> {
        let mut facts = Vec::new();
        let session = episodes
            .first()
            .map(|e| e.session_id.as_str())
            .unwrap_or("");
        for ep in episodes {
            let lower = ep.content.to_lowercase();
            if let Some(rest) = lower.strip_prefix("my name is ") {
                let name = rest
                    .split(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or("");
                if !name.is_empty() {
                    let mut f =
                        Fact::new("user", "name", name).with_source(session, "consolidator", 0.8);
                    f.source_episodes.push(ep.id.clone());
                    facts.push(f);
                }
            }
            if let Some(rest) = lower.strip_prefix("i prefer ") {
                let mut f = Fact::new("user", "prefers", rest.trim()).with_source(
                    session,
                    "consolidator",
                    0.8,
                );
                f.source_episodes.push(ep.id.clone());
                facts.push(f);
            }
        }
        Ok(facts)
    }
}
