use mcp_client::McpServerConfig;
use mnemos::MnemosConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum EmbedderConfig {
    /// Deterministic hash-based; toy only.
    #[default]
    None,
    /// Local ONNX via fastembed-rs (needs `fastembed` feature compiled in).
    Fastembed,
    /// OpenAI-compatible embedding API (needs `http-embeddings` feature).
    Http {
        url: String,
        model: String,
        api_key_env: Option<String>,
        dim: usize,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolPolicyConfig {
    /// `true` → allow every tool (default). `false` → use `allow_list`.
    #[serde(default = "default_true")]
    pub allow_all: bool,
    /// Tool names allowed when `allow_all` is false. Match by `server`
    /// or fully-qualified `server::tool`.
    #[serde(default)]
    pub allow_list: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Configuración de la aplicación/agente (distinta de `mnemos::MnemosConfig`, que es la
/// del motor de memoria y va anidada en el campo `mnemos`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub mnemos: MnemosConfig,
    #[serde(default)]
    pub llm: llm_router::RouterConfig,
    #[serde(default)]
    pub mcp_servers: HashMap<String, McpServerConfig>,
    #[serde(default)]
    pub second_brain_roots: Vec<PathBuf>,
    #[serde(default)]
    pub skills_registry: Option<String>,
    #[serde(default)]
    pub embedder: EmbedderConfig,
    #[serde(default)]
    pub tool_policy: ToolPolicyConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            identity: "mnemos".into(),
            mnemos: MnemosConfig::default(),
            llm: llm_router::RouterConfig::default(),
            mcp_servers: HashMap::new(),
            second_brain_roots: Vec::new(),
            skills_registry: Some("https://github.com/mnemos/skills-registry".into()),
            embedder: EmbedderConfig::default(),
            tool_policy: ToolPolicyConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn default_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".mnemos")
            .join("config.yaml")
    }

    pub fn load_or_default(path: Option<&std::path::Path>) -> super::Result<Self> {
        let path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_path);
        if path.exists() {
            let text = std::fs::read_to_string(&path)?;
            Ok(serde_yaml::from_str(&text)?)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self, path: Option<&std::path::Path>) -> super::Result<PathBuf> {
        let path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_yaml::to_string(self)?;
        std::fs::write(&path, text)?;
        Ok(path)
    }
}
