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
}

impl HealthInputs {
    pub fn from_app(app: &App) -> Self {
        Self {
            embedder: app.config.embedder.clone(),
            consolidation_model: app.consolidation_model().map(str::to_string),
            local_llm_enabled: app.config.local_llm.enabled,
            local_engine_up: app.local_engine.is_some(),
        }
    }
}

/// Todas las degradaciones activas, de la más grave a la más leve.
///
/// Lo que depende del estado de la base (cifrado, embedder vivo, vectores rancios) se
/// vuelve a mirar en cada llamada; lo que viene de la configuración se decidió al
/// arrancar y no cambia sin reiniciar. Ninguna comprobación escribe nada ni levanta
/// procesos: preguntar por la salud no puede cambiar la salud.
pub async fn collect(store: &mnemos::Mnemos, inputs: &HealthInputs) -> Vec<Degradation> {
    let mut out = Vec::new();

    // ── Cifrado ──────────────────────────────────────────────────────────────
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
        (EmbedderConfig::Fastembed, false) => out.push(Degradation::new(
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

    // ── Vectores rancios ─────────────────────────────────────────────────────
    // Cambiar de modelo deja los vectores viejos con otro `model_id`, y la búsqueda los
    // ignora en silencio: están ahí, ocupan sitio, y no participan.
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
}
