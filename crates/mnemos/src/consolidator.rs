//! Consolidator: pipeline Hot → Warm → Cold.
//!
//! Four stages per consolidation cycle:
//!   1. Group expired Hot episodes by session (each session = one coherent context window).
//!      Los episodios destilados se **archivan**, nunca se borran: la conversación
//!      original sobrevive al resumen.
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

/// Un hecho recién destilado y los hechos vigentes que podría dejar obsoletos.
pub type SupersessionCase = (Fact, Vec<Fact>);

/// Cuántos casos se juzgan por llamada.
const SUPERSESSION_BATCH: usize = 8;
/// Candidatos por hecho nuevo.
const SUPERSESSION_CANDIDATES: usize = 5;

#[async_trait]
pub trait Synthesizer: Send + Sync {
    async fn extract_facts(&self, episodes: &[Episode]) -> Result<Vec<Fact>>;

    /// Como [`extract_facts`](Self::extract_facts), diciendo además qué episodios **no**
    /// llegó a leer. Por defecto ninguno: quien no falla a trozos no tiene nada que decir.
    async fn extract(&self, episodes: &[Episode]) -> Result<Extraction> {
        Ok(Extraction {
            facts: self.extract_facts(episodes).await?,
            ..Default::default()
        })
    }

    /// De cada caso, qué candidatos deja de ser verdad el hecho nuevo. Devuelve pares
    /// `(índice del caso, id del candidato obsoleto)`. Por defecto ninguno: decidir que
    /// algo ya no es cierto exige entender los dos hechos, y un sintetizador que no
    /// puede (el heurístico) no debe cerrar nada.
    async fn superseded(&self, _cases: &[SupersessionCase]) -> Result<Vec<(usize, String)>> {
        Ok(Vec::new())
    }

    /// Si sabe destilar documentos. El heurístico no: solo entiende frases sueltas de
    /// conversación, y dar un documento por destilado sin haberlo leído lo dejaría
    /// fuera para siempre.
    fn reads_documents(&self) -> bool {
        false
    }

    /// Si lee la conversación entera aunque cada hecho cite solo algunos mensajes. Un LLM
    /// sí: lo que no citó lo leyó y no tenía nada duradero, así que se archiva con el
    /// resto en cuanto la sesión dio algún hecho. Sin esto, citar con precisión dejaría
    /// los mensajes no citados reintentándose cada hora para siempre.
    fn reads_whole_batch(&self) -> bool {
        false
    }

    /// Hechos duraderos de un documento del segundo cerebro.
    async fn extract_document_facts(&self, _path: &str, _text: &str) -> Result<Vec<Fact>> {
        Ok(Vec::new())
    }
}

/// Lo que salió de destilar un lote de episodios.
#[derive(Debug, Default, Clone)]
pub struct Extraction {
    pub facts: Vec<Fact>,
    /// Episodios que el sintetizador no llegó a leer (el modelo falló en su fragmento).
    /// No se archivan: se reintentan en un ciclo posterior.
    pub failed: Vec<String>,
    /// El fallo fue que el motor no contestó. Esos episodios se reintentan sin gastar
    /// un intento, y no merece la pena seguir llamando en este ciclo.
    pub unavailable: bool,
}

/// Caracteres de un documento que se destilan: el principio, donde un README o un
/// CLAUDE.md dicen qué es el proyecto y cómo se trabaja en él. Una sola llamada al LLM
/// por documento: con 12 000 (dos llamadas) costaba ~0,48 Wh cada uno.
pub const DOCUMENT_DISTILL_CHARS: usize = 6_000;

/// Un fichero de instrucciones se lee entero (hasta aquí): sus reglas no están al
/// principio. El `CLAUDE.md` global real medía 7 500 caracteres y con el tope general se
/// quedaba fuera justo la sección de cómo trabajar.
pub const INSTRUCTION_DISTILL_CHARS: usize = 24_000;

/// Lo que salió de destilar un documento a petición (ver `Consolidator::distill_matching`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct DistilledDocument {
    pub path: String,
    /// Hechos extraídos (guardados solo si se pidió aplicar).
    pub facts: Vec<Fact>,
    /// Hechos de una destilación anterior que ya no salen y pasan a la historia.
    pub retired: Vec<Fact>,
}

/// Sujetos que el modelo pone en vez del nombre del proyecto aunque se le pida. Sin el
/// documento delante, «project usa Vitest» no dice de qué proyecto.
const PLACEHOLDER_SUBJECTS: &[&str] = &[
    "project",
    "the project",
    "this project",
    "proyecto",
    "el proyecto",
    "este proyecto",
    "repo",
    "repository",
    "the repository",
    "repositorio",
    "el repositorio",
    "app",
    "the app",
    "la app",
    "la aplicación",
    "application",
    "agents.md",
    "claude.md",
    "readme",
    "readme.md",
];

/// Nombre del proyecto de un documento: la carpeta raíz de su repo git.
fn project_name_of(path: &str) -> Option<String> {
    let dir = std::path::Path::new(path).parent()?;
    crate::graph::project_root(dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Lo que dejó la destilación de documentos de un ciclo.
#[derive(Debug, Default, Clone, Copy)]
pub struct DocumentReport {
    pub documents: usize,
    pub facts: usize,
    pub superseded: usize,
}

/// Lo que quedó de destilar una sesión.
struct SessionOutcome {
    created: Vec<Fact>,
    rejected: usize,
    distilled: Vec<String>,
    kept: Vec<String>,
    engine_down: bool,
}

/// Pasa un hecho recién destilado por el filtro de validez: lo devuelve tal cual,
/// reparado, o `None` si no se debe guardar.
fn admit(mut f: Fact) -> Option<Fact> {
    use crate::validity::{check, Verdict};
    match check(&f.subject, &f.predicate, &f.object) {
        Verdict::Keep => Some(f),
        Verdict::Repair {
            predicate, object, ..
        } => {
            f.predicate = predicate;
            f.object = object;
            Some(f)
        }
        Verdict::Reject(defect) => {
            tracing::debug!(
                hecho = %format!("{} | {} | {}", f.subject, f.predicate, f.object),
                motivo = defect.as_str(),
                "hecho descartado por el filtro de validez"
            );
            None
        }
    }
}

pub struct Consolidator<S: Synthesizer> {
    store: Mnemos,
    synthesizer: S,
}

impl<S: Synthesizer> Consolidator<S> {
    pub fn new(store: Mnemos, synthesizer: S) -> Self {
        Self { store, synthesizer }
    }

    /// Destila una sesión: extrae sus hechos, los guarda y decide qué episodios quedan
    /// destilados y cuáles se reintentan.
    async fn distill_session(
        &self,
        session_id: &str,
        episodes: &[Episode],
    ) -> Result<SessionOutcome> {
        let extraction = self.synthesizer.extract(episodes).await?;
        let failed: std::collections::HashSet<&str> =
            extraction.failed.iter().map(String::as_str).collect();
        let whole = self.synthesizer.reads_whole_batch();

        // Qué episodios acabaron dentro de un hecho. Se recoge **por episodio**, no por
        // sesión: el sintetizador heurístico cita el episodio exacto que produjo cada
        // hecho, y solo esos se dan por destilados. Darlos todos por leídos en cuanto
        // uno producía algo se llevaba por delante lo que no se había sabido resumir.
        let mut cited: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut created = Vec::new();
        let mut rejected = 0usize;
        for mut f in extraction.facts {
            f.source_agent = "consolidator".into();
            if f.source_session.is_none() {
                f.source_session = Some(session_id.to_string());
            }
            if f.source_episodes.is_empty() {
                // Un sintetizador que no cita consume todo lo que leyó.
                f.source_episodes = episodes
                    .iter()
                    .filter(|e| !failed.contains(e.id.as_str()))
                    .map(|e| e.id.clone())
                    .collect();
            }
            // Lo citado cuenta como leído aunque el hecho no pase el filtro: si no, el
            // episodio se reintentaría cada hora para volver a dar la misma tripleta.
            cited.extend(f.source_episodes.iter().cloned());
            match admit(f) {
                Some(f) => created.push(self.store.upsert_fact(f).await?),
                None => rejected += 1,
            }
        }

        let mut distilled = Vec::new();
        let mut kept = Vec::new();
        for ep in episodes {
            let read = if failed.contains(ep.id.as_str()) {
                // El modelo falló en su fragmento: no lo leyó.
                false
            } else if whole {
                // Un LLM lee la conversación entera aunque cite solo algunos mensajes, y
                // «aquí no hay nada duradero» es una respuesta válida. Antes hacía falta
                // algún hecho para archivar, y las sesiones sin nada que recordar se
                // reintentaban cada hora para siempre: 315 veces, en una instalación real.
                true
            } else {
                cited.contains(&ep.id)
            };
            if read {
                distilled.push(ep.id.clone());
            } else {
                kept.push(ep.id.clone());
            }
        }
        Ok(SessionOutcome {
            created,
            rejected,
            distilled,
            kept,
            engine_down: extraction.unavailable,
        })
    }

    pub async fn run_once(&self) -> Result<ConsolidationReport> {
        let batch = self.store.config().consolidation_batch;
        let max_attempts = self.store.config().consolidation_max_attempts;
        let expired = self
            .store
            .hot()
            .expired_batch_capped(batch, max_attempts)
            .await?;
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
        let mut facts_rejected = 0usize;
        let mut created: Vec<Fact> = Vec::new();
        let mut episodes_archived = 0u64;
        let mut episodes_kept = 0usize;
        let mut engine_down = false;
        for (session_id, episodes) in &by_session {
            // Cada sesión se cierra entera antes de pasar a la siguiente: hechos, archivo
            // e intentos. Antes todo se archivaba al final del ciclo, así que un fallo en
            // la sesión B (o en una etapa posterior) dejaba sin archivar la A, que ya
            // había creado sus hechos, y cada hora se volvía a pagar el LLM por las dos.
            if engine_down {
                episodes_kept += episodes.len();
                continue;
            }
            let outcome = match self.distill_session(session_id, episodes).await {
                Ok(o) => o,
                Err(e) => {
                    tracing::warn!(session = %session_id, "sesión sin destilar en este ciclo: {e}");
                    let ids: Vec<String> = episodes.iter().map(|e| e.id.clone()).collect();
                    self.store.hot().mark_attempted(&ids).await?;
                    episodes_kept += ids.len();
                    continue;
                }
            };
            facts_created += outcome.created.len();
            facts_rejected += outcome.rejected;
            created.extend(outcome.created);
            episodes_archived += self.store.hot().archive_ids(&outcome.distilled).await?;
            // Un motor que no contesta no es culpa del episodio: no gasta un intento.
            if !outcome.engine_down {
                self.store.hot().mark_attempted(&outcome.kept).await?;
            }
            episodes_kept += outcome.kept.len();
            engine_down = outcome.engine_down;
        }

        // Stage 2b: lo nuevo puede dejar obsoleto lo viejo. «Aurora de producción corre
        // en k3s» contradice «k3s no corre servicios de Acme» aunque no compartan
        // sujeto ni predicado; sin esto, los dos se servían como verdad. Va antes de la
        // promoción para que lo cerrado no llegue a core.
        //
        // Ni esta etapa ni la promoción pueden tumbar el ciclo: los episodios ya están
        // archivados con sus hechos, y lo que falle aquí se vuelve a intentar en el
        // siguiente con los hechos que haya.
        let facts_superseded = match self.resolve_supersessions(&created).await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("contradicciones sin resolver en este ciclo: {e}");
                0
            }
        };

        // Stage 3: promote high-confidence Warm facts to Cold.
        let cores_promoted = match self.promote_to_cold().await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("promoción a core fallida en este ciclo: {e}");
                0
            }
        };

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

        if episodes_kept > 0 {
            let backlog = self.store.hot().undistilled_count().await?;
            tracing::warn!(
                kept = episodes_kept,
                backlog,
                engine_down,
                "episodios expirados sin destilar: se conservan para un ciclo posterior. \
                 Si el número no baja, no hay sintetizador capaz configurado \
                 (`consolidation_model`) y la memoria no está aprendiendo nada."
            );
        }
        let episodes_parked = self.store.hot().parked_count(max_attempts).await?;
        // Stage 4: cerrar el ciclo enfriando (ver la nota de cabecera sobre el orden) y
        // olvidando las lápidas caducadas, que es la otra mitad de la jardinería.
        let heat = self.store.heat().decay().await?;
        let tombstones_pruned = crate::tombstone::prune(self.store.pool()).await?;
        Ok(ConsolidationReport {
            episodes_processed: expired.len(),
            facts_created,
            facts_rejected,
            episodes_archived,
            episodes_kept,
            episodes_parked,
            cores_promoted,
            facts_superseded,
            documents_distilled: 0,
            document_facts: 0,
            heat,
            tombstones_pruned,
        })
    }

    /// Destila en hechos hasta `max_docs` documentos del segundo cerebro (ver
    /// [`Mnemos::documents_pending_distillation`]): lo escrito pasa a ser memoria y no
    /// solo algo que se busca. Cada hecho cita el documento (`source_session` =
    /// `file://<ruta>`), y lo nuevo puede dejar obsoleto lo viejo como cualquier otro
    /// hecho.
    pub async fn distill_documents(&self, max_docs: usize) -> Result<DocumentReport> {
        let mut report = DocumentReport::default();
        if max_docs == 0 || !self.synthesizer.reads_documents() {
            return Ok(report);
        }
        for doc in self.store.documents_pending_distillation(max_docs).await? {
            let extracted = match self.extract_document(&doc).await {
                Ok(f) => f,
                Err(e) => {
                    // Sin marcar: se reintenta en otro ciclo.
                    tracing::warn!("no se pudo destilar {}: {e}", doc.subject);
                    continue;
                }
            };
            let (created, _) = self.store_document_facts(&doc, extracted).await?;
            report.superseded += self.resolve_supersessions(&created).await?;
            report.facts += created.len();
            report.documents += 1;
        }
        Ok(report)
    }

    /// Destila a petición los documentos cuya ruta contiene `needle`, estén o no ya
    /// destilados. Sin `apply` no escribe nada: devuelve lo que saldría y lo que se
    /// retiraría, para leerlo antes.
    pub async fn distill_matching(
        &self,
        needle: &str,
        limit: usize,
        apply: bool,
    ) -> Result<Vec<DistilledDocument>> {
        let mut out = Vec::new();
        if !self.synthesizer.reads_documents() {
            return Ok(out);
        }
        for doc in self
            .store
            .warm()
            .documents_matching(needle, limit as i64)
            .await?
        {
            let extracted = self.extract_document(&doc).await?;
            let path = doc.subject.clone();
            if apply {
                let (facts, retired) = self.store_document_facts(&doc, extracted).await?;
                out.push(DistilledDocument {
                    path,
                    facts,
                    retired,
                });
            } else {
                let retired = self.stale_document_facts(&doc, &extracted).await?;
                out.push(DistilledDocument {
                    path,
                    facts: extracted,
                    retired,
                });
            }
        }
        Ok(out)
    }

    /// Pide al modelo los hechos de un documento, ya con sujeto y procedencia puestos.
    async fn extract_document(&self, doc: &Fact) -> Result<Vec<Fact>> {
        let path = doc
            .subject
            .strip_prefix(crate::graph::DOCUMENT_PREFIX)
            .unwrap_or(&doc.subject);
        let budget = if crate::store::is_instruction_file(path) {
            INSTRUCTION_DISTILL_CHARS
        } else {
            DOCUMENT_DISTILL_CHARS
        };
        let text: String = doc.object.chars().take(budget).collect();
        let facts = self.synthesizer.extract_document_facts(path, &text).await?;
        let project = {
            let p = path.to_string();
            tokio::task::spawn_blocking(move || project_name_of(&p))
                .await
                .ok()
                .flatten()
        };
        Ok(facts
            .into_iter()
            .map(|mut f| {
                if let Some(name) = &project {
                    if PLACEHOLDER_SUBJECTS.contains(&f.subject.trim().to_lowercase().as_str()) {
                        f.subject = name.clone();
                    }
                }
                f.source_agent = "second-brain".into();
                f.source_session = Some(doc.subject.clone());
                f
            })
            // Aquí y no al guardar: lo que se compara con la destilación anterior tiene
            // que ser ya lo que se va a escribir.
            .filter_map(admit)
            .collect())
    }

    /// Hechos vigentes de una destilación anterior de `doc` que la nueva ya no produce.
    /// Si la nueva no trae nada, no se retira nada: un modelo que falla no borra memoria.
    async fn stale_document_facts(&self, doc: &Fact, fresh: &[Fact]) -> Result<Vec<Fact>> {
        if fresh.is_empty() {
            return Ok(Vec::new());
        }
        let key = |f: &Fact| (f.subject.to_lowercase(), f.predicate.to_lowercase());
        let kept: std::collections::HashSet<_> = fresh.iter().map(key).collect();
        Ok(self
            .store
            .warm()
            .distilled_from(&doc.subject)
            .await?
            .into_iter()
            .filter(|f| !kept.contains(&key(f)))
            .collect())
    }

    /// Guarda los hechos de un documento, retira los de su destilación anterior que ya
    /// no salen —antes se quedaban para siempre aunque el documento cambiara— y lo marca
    /// como destilado. Devuelve (guardados, retirados).
    async fn store_document_facts(
        &self,
        doc: &Fact,
        extracted: Vec<Fact>,
    ) -> Result<(Vec<Fact>, Vec<Fact>)> {
        let stale = self.stale_document_facts(doc, &extracted).await?;
        let mut created = Vec::with_capacity(extracted.len());
        for f in extracted {
            created.push(self.store.upsert_fact(f).await?);
        }
        let mut retired = Vec::with_capacity(stale.len());
        for f in stale {
            if let Some(old) = self.store.retire_fact(&f.id, "redistilled").await? {
                retired.push(old);
            }
        }
        self.store
            .mark_document_distilled(doc, created.len())
            .await?;
        Ok((created, retired))
    }

    /// Cierra —o propone cerrar, según `supersession`— los hechos vigentes que los recién
    /// creados dejan obsoletos. Devuelve cuántos cerró o propuso. Un fallo del juez no tumba el ciclo: en el peor caso, un dato caducado
    /// sigue vivo una hora más, que es lo que pasaba siempre.
    async fn resolve_supersessions(&self, created: &[Fact]) -> Result<usize> {
        let mode = self.store.config().supersession;
        if mode == crate::config::SupersessionMode::Off {
            return Ok(0);
        }
        let fresh: std::collections::HashSet<&str> =
            created.iter().map(|f| f.id.as_str()).collect();
        let mut cases: Vec<SupersessionCase> = Vec::new();
        for f in created {
            if f.subject.starts_with(crate::graph::DOCUMENT_PREFIX) {
                continue;
            }
            // Solo lo anterior puede quedar obsoleto: dos hechos del mismo ciclo los dijo
            // la misma conversación, y si se contradicen no hay forma de saber cuál manda.
            let candidates: Vec<Fact> = self
                .store
                .supersession_candidates(f, SUPERSESSION_CANDIDATES)
                .await?
                .into_iter()
                .filter(|c| !fresh.contains(c.id.as_str()) && c.updated_at <= f.updated_at)
                .collect();
            tracing::debug!(
                nuevo = %format!("{} {} {}", f.subject, f.predicate, f.object),
                candidatos = ?candidates
                    .iter()
                    .map(|c| format!("{} {} {}", c.subject, c.predicate, c.object))
                    .collect::<Vec<_>>(),
                "¿lo deja obsoleto?"
            );
            if !candidates.is_empty() {
                cases.push((f.clone(), candidates));
            }
        }
        let mut closed = 0usize;
        for batch in cases.chunks(SUPERSESSION_BATCH) {
            let verdicts = match self.synthesizer.superseded(batch).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("no se pudo juzgar qué quedó obsoleto: {e}");
                    continue;
                }
            };
            for (i, old_id) in verdicts {
                // Solo se cierra lo que se le enseñó al juez para ese caso: un id inventado
                // o de otro caso no puede borrar nada.
                let Some((new, candidates)) = batch.get(i) else {
                    continue;
                };
                if !candidates.iter().any(|c| c.id == old_id) {
                    continue;
                }
                if mode == crate::config::SupersessionMode::Review {
                    if self.store.suggest_supersession(&old_id, &new.id).await? {
                        closed += 1;
                    }
                } else if let Some(old) = self.store.supersede_fact(&old_id, &new.id).await? {
                    tracing::info!(
                        viejo = %format!("{} {} {}", old.subject, old.predicate, old.object),
                        nuevo = %format!("{} {} {}", new.subject, new.predicate, new.object),
                        "hecho obsoleto: pasa a la historia"
                    );
                    closed += 1;
                }
            }
        }
        Ok(closed)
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
            // Ya promocionado en un ciclo anterior: nada que hacer. Antes se volvía a
            // escribir y a vectorizar cada hora, y el informe lo contaba como nuevo.
            if self.store.cold().has_content(&content).await? {
                continue;
            }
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
    /// Hechos que devolvió el destilador y no pasaron el filtro de validez (ver
    /// [`crate::validity`]). No se guardan.
    #[serde(default)]
    pub facts_rejected: usize,
    /// Episodios destilados en este ciclo. Se archivan, no se borran (ver
    /// `HotStore::archive_ids`). El alias lee informes guardados con el nombre viejo.
    #[serde(alias = "episodes_purged")]
    pub episodes_archived: u64,
    /// Episodios expirados que no se destilaron y por tanto NO se borraron.
    #[serde(default)]
    pub episodes_kept: usize,
    /// Episodios apartados: el modelo falló con ellos `consolidation_max_attempts`
    /// veces y ya no se reintentan solos. Siguen guardados.
    #[serde(default)]
    pub episodes_parked: i64,
    /// Warm facts promoted to Cold core memories in this cycle.
    pub cores_promoted: usize,
    /// Hechos vigentes que un hecho nuevo dejó obsoletos: cerrados (modo `auto`) o
    /// propuestos a la persona (modo `review`).
    #[serde(default)]
    pub facts_superseded: usize,
    /// Documentos del segundo cerebro destilados en hechos en este ciclo.
    #[serde(default)]
    pub documents_distilled: usize,
    /// Hechos que salieron de esos documentos (aparte de `facts_created`).
    #[serde(default)]
    pub document_facts: usize,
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
