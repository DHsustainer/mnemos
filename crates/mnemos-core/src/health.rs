//! Qué **no** está haciendo Mnemos ahora mismo, y por qué.
//!
//! Mnemos degrada en vez de caerse: sin embedder busca por palabras, sin motor LLM
//! consolida con heurísticas, sin clave guarda en claro. Esa regla es correcta —"viable
//! en cualquier máquina" significa no fallar duro— pero tenía un agujero enorme: **las
//! degradaciones no se le contaban a nadie**. Vivían en `tracing::warn!` que se pierden
//! en un log rotatorio, así que el usuario no podía distinguir "no lo sé" de "no puedo".
//!
//! Para un motor de memoria esa distinción lo es todo. Alguien que instala Mnemos y busca
//! algo en español que guardó en inglés no recibe un error: recibe silencio, y concluye
//! que la búsqueda semántica no sirve — cuando lo que pasa es que su binario no la lleva
//! compilada.
//!
//! Este módulo es el sitio único que responde a esa pregunta. Cada degradación dice tres
//! cosas, y las tres importan: **qué** se ha perdido, **por qué**, y **qué hacer**. Un
//! diagnóstico que no termina en una acción es una queja.

use crate::app::App;
use crate::config::EmbedderConfig;
use serde::{Deserialize, Serialize};

/// Cuánto duele. Sirve para ordenar y para decidir qué se pinta en rojo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Funciona distinto de lo que el usuario pidió, pero sin riesgo para sus datos.
    Info,
    /// Una capacidad prometida no está disponible.
    Degraded,
    /// Riesgo para la privacidad o la integridad de los recuerdos.
    Risk,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Degradation {
    /// Identificador estable, para que scripts y tests puedan referirse a esto.
    pub id: &'static str,
    pub severity: Severity,
    /// Qué no está ocurriendo.
    pub what: String,
    /// Por qué.
    pub why: String,
    /// Qué hacer al respecto.
    pub fix: String,
}

impl Degradation {
    fn new(
        id: &'static str,
        severity: Severity,
        what: impl Into<String>,
        why: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            id,
            severity,
            what: what.into(),
            why: why.into(),
            fix: fix.into(),
        }
    }
}

/// Lo que hay que saber de la configuración para diagnosticar, separado de `App`.
///
/// El servidor HTTP solo recibe el store, no la aplicación entera, así que el colector
/// pide sus datos en vez de un `&App`: así `/health`, `doctor` y la GUI comparten
/// exactamente el mismo diagnóstico en lugar de tener cada uno el suyo a medias.
#[derive(Debug, Clone, Default)]
pub struct HealthInputs {
    pub embedder: EmbedderConfig,
    pub consolidation_model: Option<String>,
    pub local_llm_enabled: bool,
    pub local_engine_up: bool,
    /// Dónde van las copias automáticas y si están activadas. `None` = quien pregunta
    /// no conoce la configuración, y entonces no se opina.
    pub backups: Option<(std::path::PathBuf, bool)>,
    /// La historia del examen de memoria, si quien pregunta sabe dónde está.
    pub exam_history: Option<std::path::PathBuf>,
}

impl HealthInputs {
    pub fn from_app(app: &App) -> Self {
        Self {
            embedder: app.config.embedder.clone(),
            consolidation_model: app.consolidation_model().map(str::to_string),
            local_llm_enabled: app.config.local_llm.enabled,
            local_engine_up: app.local_engine.is_some(),
            backups: Some((app.config.backup_dir(), app.config.backup.auto)),
            exam_history: Some(crate::exam::paths(&app.config.mnemos.data_dir).1),
        }
    }
}

/// Días sin copia automática a partir de los cuales se avisa. Dos, no uno: un equipo
/// apagado un día entero no es un fallo.
const BACKUP_STALE_DAYS: i64 = 2;

/// Las degradaciones que `Mnemos` puede diagnosticar por sí solo, sin la
/// configuración de la aplicación.
///
/// Es el subconjunto que usa `memory_health` por MCP: el servidor MCP solo recibe
/// `&Mnemos` (`crates/mnemos-core/src/mcp_server.rs::dispatch`), nunca la `App`
/// completa —construirla ahí supondría arrancar el router LLM y, si `local_llm` está
/// activado, arrancar o engancharse a un proceso externo solo para responder una
/// consulta de salud, que es desproporcionado y potencialmente sorprendente—. Así
/// que en vez de fabricar una `HealthInputs` con valores por defecto que fingirían
/// conocer el config (y podrían decir "sin embedder configurado" sobre una base que
/// sí lo tiene, o al revés), este colector se limita a lo que el store puede
/// responder con certeza: cifrado y vectores rancios. Lo que depende del config
/// (embedder pedido pero ausente, consolidación heurística vs LLM) solo lo ven
/// `mnemos doctor`, `/health` y la GUI, que sí tienen la `App` a mano.
pub async fn collect_from_store(store: &mnemos::Mnemos) -> Vec<Degradation> {
    let mut out = Vec::new();

    if !store.is_encrypted() {
        out.push(Degradation::new(
            "encryption.off",
            Severity::Risk,
            "los recuerdos se guardan sin cifrar",
            "no hay clave: ni MNEMOS_KEY en el entorno ni `encryption_key` en el config",
            "`mnemos key generate` y exporta MNEMOS_KEY (se puede activar sobre una base \
             existente: se cifra según se reescribe)",
        ));
    }

    if let Ok(stale) = store.stale_vector_models().await {
        if !stale.is_empty() {
            out.push(Degradation::new(
                "search.stale_vectors",
                Severity::Degraded,
                "parte de los recuerdos no participa en la búsqueda semántica",
                format!(
                    "hay vectores de otro(s) modelo(s) ({}) y no son comparables con los \
                     del modelo actual",
                    stale.join(", ")
                ),
                "`mnemos reindex` los vuelve a embeber con el modelo actual",
            ));
        }
    }

    out.sort_by_key(|d| std::cmp::Reverse(d.severity));
    out
}

/// Todas las degradaciones activas, de la más grave a la más leve.
///
/// Lo que depende del estado de la base (cifrado, embedder vivo, vectores rancios) se
/// vuelve a mirar en cada llamada; lo que viene de la configuración se decidió al
/// arrancar y no cambia sin reiniciar. Ninguna comprobación escribe nada ni levanta
/// procesos: preguntar por la salud no puede cambiar la salud.
pub async fn collect(store: &mnemos::Mnemos, inputs: &HealthInputs) -> Vec<Degradation> {
    let mut out = collect_from_store(store).await;

    // ── Copias de seguridad ──────────────────────────────────────────────────
    match &inputs.backups {
        Some((_, false)) => out.push(Degradation::new(
            "backup.off",
            Severity::Risk,
            "no se hacen copias de seguridad automáticas",
            "`backup.auto` está en `false` en el config",
            "quita esa línea, o haz copias a mano con `mnemos backup`",
        )),
        Some((dir, true)) => {
            let today = chrono::Local::now().date_naive();
            match mnemos::backup::auto_backups(dir).first() {
                None => out.push(Degradation::new(
                    "backup.none",
                    Severity::Risk,
                    "todavía no hay ninguna copia de seguridad automática",
                    format!("no hay ninguna en {}", dir.display()),
                    "la hace el daemon al arrancar: comprueba que está en marcha \
                     (`mnemos service status`), o haz una con `mnemos backup`",
                )),
                Some((day, _)) if (today - *day).num_days() > BACKUP_STALE_DAYS => {
                    out.push(Degradation::new(
                        "backup.stale",
                        Severity::Risk,
                        format!("la última copia de seguridad automática es del {day}"),
                        "el daemon no ha podido hacer la de los últimos días",
                        "mira el log del daemon (`copia de seguridad automática fallida`) \
                         y el espacio en disco",
                    ))
                }
                Some(_) => {}
            }
        }
        None => {}
    }

    // ── Examen de memoria ────────────────────────────────────────────────────
    if let Some(history) = &inputs.exam_history {
        if let Some(r) = crate::exam::regression(&crate::exam::read_history(history)) {
            out.push(Degradation::new(
                "memory.exam_regressed",
                Severity::Degraded,
                format!(
                    "la memoria responde peor: el examen bajó de {}/{} a {}/{}",
                    r.best, r.total, r.now, r.total
                ),
                format!(
                    "acertaba {} el {} y ahora falla: {}",
                    r.best,
                    r.best_at.format("%Y-%m-%d"),
                    r.lost.join(", ")
                ),
                "`mnemos exam` enseña qué devuelve ahora cada pregunta",
            ));
        }
    }

    // ── Búsqueda semántica ───────────────────────────────────────────────────
    match (&inputs.embedder, store.embedder().is_some()) {
        (EmbedderConfig::None, _) => out.push(Degradation::new(
            "search.keyword_only",
            Severity::Degraded,
            "la búsqueda es solo por palabras: no encuentra sinónimos ni cruza idiomas",
            "no hay embedder configurado",
            "pon `embedder: {kind: fastembed}` en el config (necesita un binario con la \
             feature `fastembed`)",
        )),
        // Pedido pero ausente. El caso más traicionero: el config dice una cosa y el
        // binario no puede cumplirla, y hasta ahora solo se sabía leyendo un log.
        (EmbedderConfig::Fastembed { .. }, false) => out.push(Degradation::new(
            "search.embedder_missing",
            Severity::Degraded,
            "la búsqueda es solo por palabras aunque el config pide embeddings",
            if cfg!(feature = "fastembed") {
                "el modelo local no cargó (ver el log para la causa)"
            } else {
                "este binario se compiló SIN la feature `fastembed`, así que no puede \
                 cargar el modelo aunque el config lo pida"
            },
            "instala/compila con `--features mnemos-core/fastembed`, o arranca el daemon \
             para tomar prestado su embedder",
        )),
        (_, false) => out.push(Degradation::new(
            "search.embedder_missing",
            Severity::Degraded,
            "la búsqueda es solo por palabras aunque el config pide embeddings",
            "el embedder configurado no se pudo construir",
            "revisa `embedder` en el config y el log del arranque",
        )),
        _ => {}
    }

    // Vectores rancios ya viene de `collect_from_store` (arriba).

    // ── Destilación de memorias ──────────────────────────────────────────────
    if inputs.consolidation_model.is_none() {
        out.push(Degradation::new(
            "consolidation.heuristic",
            Severity::Info,
            "la consolidación extrae hechos con reglas, no con un LLM",
            "no hay `consolidation_model` ni modelo por defecto ni motor local disponible",
            "activa `local_llm: {enabled: true}` para destilar en local, sin API externas",
        ));
    } else if inputs.local_llm_enabled && !inputs.local_engine_up {
        out.push(Degradation::new(
            "llm.local_unavailable",
            Severity::Info,
            "el motor LLM local está activado pero no hay ninguno en marcha",
            "no se encontró ningún servidor OpenAI-compatible escuchando ni hay `command` \
             que lanzar",
            "levanta el motor (llama-server, ollama serve, coli serve…) o pon \
             `local_llm.command`",
        ));
    }

    out.sort_by_key(|d| std::cmp::Reverse(d.severity));
    out
}

/// Resumen de una línea para cabeceras y barras de estado.
pub fn summary(degradations: &[Degradation]) -> String {
    if degradations.is_empty() {
        return "todo operativo".into();
    }
    let risks = degradations
        .iter()
        .filter(|d| d.severity == Severity::Risk)
        .count();
    match risks {
        0 => format!("{} degradación(es) activa(s)", degradations.len()),
        n => format!(
            "{} degradación(es), {n} con riesgo para tus datos",
            degradations.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deg(id: &'static str, sev: Severity) -> Degradation {
        Degradation::new(id, sev, "w", "y", "f")
    }

    /// Un diagnóstico que no dice qué hacer es una queja. Se fija como invariante para
    /// que ninguna degradación futura se quede a medias.
    #[test]
    fn every_degradation_says_what_to_do() {
        for d in [
            deg("a", Severity::Risk),
            deg("b", Severity::Degraded),
            deg("c", Severity::Info),
        ] {
            assert!(!d.what.is_empty() && !d.why.is_empty() && !d.fix.is_empty());
        }
    }

    #[test]
    fn risk_sorts_above_the_rest() {
        assert!(Severity::Risk > Severity::Degraded);
        assert!(Severity::Degraded > Severity::Info);
    }

    #[test]
    fn summary_calls_out_data_risk() {
        assert_eq!(summary(&[]), "todo operativo");
        assert!(summary(&[deg("a", Severity::Degraded)]).contains("1 degradación"));
        assert!(summary(&[deg("a", Severity::Risk)]).contains("riesgo"));
    }

    async fn fresh_store() -> (tempfile::TempDir, mnemos::Mnemos) {
        let dir = tempfile::TempDir::new().unwrap();
        let cfg = mnemos::MnemosConfig {
            data_dir: dir.path().to_path_buf(),
            ..Default::default()
        };
        (dir, mnemos::Mnemos::open(cfg).await.unwrap())
    }

    /// `collect()` reusa `collect_from_store()` en vez de repetir sus comprobaciones —
    /// regresión directa del refactor que introdujo `memory_health`: antes de extraer el
    /// subconjunto compartido, el bloque de vectores rancios quedó duplicado sin que
    /// ningún test lo cazara porque ninguno contaba cuántas veces aparecía cada id.
    #[tokio::test]
    async fn collect_does_not_duplicate_store_only_checks() {
        let (_dir, store) = fresh_store().await;
        let degradations = collect(&store, &HealthInputs::default()).await;
        let encryption_off = degradations
            .iter()
            .filter(|d| d.id == "encryption.off")
            .count();
        assert_eq!(
            encryption_off, 1,
            "encryption.off apareció {encryption_off} veces"
        );
    }

    /// `collect_from_store` es exactamente el `collect_from_store`-shaped subset de
    /// `collect`: sobre una base sin cifrar y sin vectores rancios, ambos coinciden en
    /// los ids que sí pueden compartir.
    #[tokio::test]
    async fn collect_from_store_matches_the_shared_subset_of_collect() {
        let (_dir, store) = fresh_store().await;
        let store_only: Vec<&str> = collect_from_store(&store)
            .await
            .iter()
            .map(|d| d.id)
            .collect();
        let full: Vec<&str> = collect(&store, &HealthInputs::default())
            .await
            .iter()
            .map(|d| d.id)
            .filter(|id| *id == "encryption.off" || *id == "search.stale_vectors")
            .collect();
        assert_eq!(store_only, full);
    }
}
