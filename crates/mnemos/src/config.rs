use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MnemosConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_hot_ttl_days")]
    pub hot_ttl_days: i64,
    #[serde(default = "default_embedding_dim")]
    pub embedding_dim: usize,
    #[serde(default = "default_consolidation_interval_secs")]
    pub consolidation_interval_secs: u64,
    /// Maximum number of recent Hot episodes to consider when consolidating in one cycle.
    #[serde(default = "default_consolidation_batch")]
    pub consolidation_batch: i64,
    /// Veces que se le da al modelo un episodio que no supo leer antes de apartarlo.
    /// Apartado no se borra: deja de reintentarse solo (`mnemos memory retry` lo
    /// devuelve a la cola). No cuenta cuando el motor no contesta. 0 = sin tope.
    #[serde(default = "default_consolidation_max_attempts")]
    pub consolidation_max_attempts: i64,
    /// Hard cap on the number of characters per tool invocation written into Hot
    /// or used as agent context — prevents context-window blowup from giant outputs.
    #[serde(default = "default_tool_truncate")]
    pub max_tool_output_chars: usize,
    /// Optional 32-byte field-encryption key encoded as 64 lowercase hex chars.
    /// Can also be set via the `MNEMOS_KEY` environment variable (env takes precedence).
    /// When set, sensitive content fields are encrypted with XChaCha20-Poly1305 at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_key: Option<String>,
    /// Buscar la clave en el llavero del sistema si no está ni en `MNEMOS_KEY` ni en
    /// `encryption_key` (ver `crate::keystore`). Es la forma recomendada: la clave no
    /// queda en ningún fichero al lado de la base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encryption_keyring: bool,
    /// Exponential decay half-life for warm fact confidence, in days.
    /// Confidence halves every N days since the fact was last reinforced (`updated_at`).
    /// Set to 0.0 to disable automatic decay. Default: 30.0.
    #[serde(default = "default_decay_half_life")]
    pub decay_half_life_days: f32,
    /// Los hechos cuya confianza decaída cae por debajo de este umbral salen de los
    /// vigentes y pasan a la historia (`fact_history`, motivo `decayed`); no se borran.
    /// Por defecto 0.0: el tiempo baja la prominencia de un hecho, no lo retira.
    #[serde(default = "default_decay_min_confidence")]
    pub decay_min_confidence: f32,
    /// Facts whose decayed confidence falls below this threshold are flagged
    /// for review (`needs_review = true`) so the agent can re-validate them.
    /// Set to 0.0 to disable. Default: 0.3.
    #[serde(default = "default_decay_review_threshold")]
    pub decay_review_threshold: f32,
    /// Vectorizar los documentos del segundo cerebro **por trozos** (ver
    /// `crate::chunks`). Apagado por defecto: medido con `mnemos exam` sobre la memoria
    /// real, no mejoró ningún acierto y triplicó la base (97 → 298 MB), duplicó la
    /// latencia de búsqueda (227 → 493 ms) y costó 34 min de CPU rellenarlo. La búsqueda
    /// por palabras ya llega al fondo de los documentos; los trozos solo ayudan cuando la
    /// pregunta no comparte ninguna palabra con la respuesta.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub document_chunks: bool,
    /// Documentos del segundo cerebro que se destilan en hechos por ciclo de
    /// consolidación (0 = no destilar). Cada uno son hasta dos llamadas al LLM local:
    /// con 3 por ciclo horario, unos 70 al día con el cargador puesto, y los ya
    /// destilados no se repiten hasta que cambian.
    #[serde(default = "default_document_distill_per_cycle")]
    pub document_distill_per_cycle: usize,
    /// Qué hacer cuando el juez dice que un hecho nuevo contradice a uno vigente (ver
    /// [`SupersessionMode`]). El reemplazo por mismo (sujeto, predicado), que es
    /// determinista, ocurre siempre.
    #[serde(default)]
    pub supersession: SupersessionMode,
}

/// Obsolescencia entre hechos distintos.
///
/// Por defecto **`review`**: el juez propone y la persona decide. En producción, el
/// 21-oct-2026, el modo automático cerró 42 hechos en dos horas y casi todos eran buenos
/// (sujetos genéricos como «PR» o «panel» los hacían pasar por «la misma cosa»); se
/// restauraron desde la historia. Juzgando par a par el error bajó a 2 de 39, pero
/// cerrar solo con un 5 % de fallos sigue siendo peor que preguntar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SupersessionMode {
    /// No se juzga nada (ahorra las llamadas al LLM).
    Off,
    /// Lo contradicho va a la cola de revisión con lo que lo contradice.
    #[default]
    Review,
    /// Lo contradicho se cierra solo y pasa a la historia.
    Auto,
}

fn default_document_distill_per_cycle() -> usize {
    3
}

fn default_consolidation_max_attempts() -> i64 {
    5
}

fn default_consolidation_batch() -> i64 {
    200
}

fn default_tool_truncate() -> usize {
    12_000
}

fn default_decay_half_life() -> f32 {
    30.0
}

fn default_decay_min_confidence() -> f32 {
    0.0
}

fn default_decay_review_threshold() -> f32 {
    0.3
}

fn default_data_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".mnemos")
        .join("mnemos")
}

fn default_hot_ttl_days() -> i64 {
    7
}

fn default_embedding_dim() -> usize {
    384
}

fn default_consolidation_interval_secs() -> u64 {
    3600
}

impl Default for MnemosConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            hot_ttl_days: default_hot_ttl_days(),
            embedding_dim: default_embedding_dim(),
            consolidation_interval_secs: default_consolidation_interval_secs(),
            consolidation_batch: default_consolidation_batch(),
            consolidation_max_attempts: default_consolidation_max_attempts(),
            max_tool_output_chars: default_tool_truncate(),
            encryption_key: None,
            encryption_keyring: false,
            decay_half_life_days: default_decay_half_life(),
            decay_min_confidence: default_decay_min_confidence(),
            decay_review_threshold: default_decay_review_threshold(),
            document_chunks: false,
            document_distill_per_cycle: default_document_distill_per_cycle(),
            supersession: SupersessionMode::default(),
        }
    }
}

impl MnemosConfig {
    pub fn sqlite_path(&self) -> PathBuf {
        self.data_dir.join("mnemos.db")
    }
}
