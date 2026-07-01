use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MnemosConfig {
    pub data_dir: PathBuf,
    pub hot_ttl_days: i64,
    pub embedding_dim: usize,
    pub consolidation_interval_secs: u64,
    /// Maximum number of recent Hot episodes to consider when consolidating in one cycle.
    #[serde(default = "default_consolidation_batch")]
    pub consolidation_batch: i64,
    /// Hard cap on the number of characters per tool invocation written into Hot
    /// or used as agent context — prevents context-window blowup from giant outputs.
    #[serde(default = "default_tool_truncate")]
    pub max_tool_output_chars: usize,
    /// Optional 32-byte field-encryption key encoded as 64 lowercase hex chars.
    /// Can also be set via the `MNEMOS_KEY` environment variable (env takes precedence).
    /// When set, sensitive content fields are encrypted with XChaCha20-Poly1305 at rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_key: Option<String>,
    /// Exponential decay half-life for warm fact confidence, in days.
    /// Confidence halves every N days since the fact was last reinforced (`updated_at`).
    /// Set to 0.0 to disable automatic decay. Default: 30.0.
    #[serde(default = "default_decay_half_life")]
    pub decay_half_life_days: f32,
    /// Facts whose decayed confidence falls below this threshold are deleted.
    /// Only effective when `decay_half_life_days > 0`. Default: 0.05.
    #[serde(default = "default_decay_min_confidence")]
    pub decay_min_confidence: f32,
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
    0.05
}

impl Default for MnemosConfig {
    fn default() -> Self {
        let data_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".mnemos")
            .join("mnemos");
        Self {
            data_dir,
            hot_ttl_days: 7,
            embedding_dim: 384,
            consolidation_interval_secs: 3600,
            consolidation_batch: default_consolidation_batch(),
            max_tool_output_chars: default_tool_truncate(),
            encryption_key: None,
            decay_half_life_days: default_decay_half_life(),
            decay_min_confidence: default_decay_min_confidence(),
        }
    }
}

impl MnemosConfig {
    pub fn sqlite_path(&self) -> PathBuf {
        self.data_dir.join("mnemos.db")
    }
    pub fn lance_path(&self) -> PathBuf {
        self.data_dir.join("lance")
    }
}
