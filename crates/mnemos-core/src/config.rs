use mcp_client::McpServerConfig;
use mnemos::MnemosConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// One outbound webhook endpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhookConfig {
    /// HTTP(S) URL to POST to.
    pub url: String,
    /// Optional HMAC-SHA256 signing secret. When set, each request carries
    /// `X-Mnemos-Signature: sha256=<hex>` over the raw JSON body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Events that trigger this webhook. Defaults to all events when empty.
    /// Known events: `consolidation_done`, `core_promoted`.
    #[serde(default)]
    pub events: Vec<String>,
    /// Extra HTTP headers to include (e.g. `Title: "memory update"` for ntfy.sh).
    #[serde(default)]
    pub headers: HashMap<String, String>,
}

impl WebhookConfig {
    /// Returns true if this webhook should fire for the given event name.
    /// An empty `events` list means "all events".
    pub fn wants(&self, event: &str) -> bool {
        self.events.is_empty() || self.events.iter().any(|e| e == event)
    }
}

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
    /// Optional API key for the HTTP REST server. When set, all /v1/* routes
    /// require `X-Api-Key: <key>`. The /health route is always public.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_api_key: Option<String>,
    /// Directory used as the git-sync repo (default: ~/.mnemos/sync).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_dir: Option<PathBuf>,
    /// Max requests per minute per API key on /v1/* routes. `None` = no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_rate_limit_rpm: Option<u32>,
    /// Outbound webhooks fired after each consolidation cycle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<WebhookConfig>,
    /// Model id (`provider/model`) for the background consolidator's LLM synthesizer.
    /// Point it at a local model (e.g. `ollama/llama3.1`) to keep consolidation off
    /// any paid API. `None` → local engine if there is one, else the router `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consolidation_model: Option<String>,
    /// Motor de inferencia en esta misma máquina. Con esto activado Mnemos no necesita
    /// ninguna API externa para destilar memorias: ver `llm_router::local_engine`.
    #[serde(default)]
    pub local_llm: llm_router::LocalEngineConfig,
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
            http_api_key: None,
            sync_dir: None,
            http_rate_limit_rpm: None,
            webhooks: Vec::new(),
            consolidation_model: None,
            local_llm: llm_router::LocalEngineConfig::default(),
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
        let path = path.map(PathBuf::from).unwrap_or_else(Self::default_path);
        if path.exists() {
            let text = std::fs::read_to_string(&path)?;
            Ok(serde_yaml::from_str(&text)?)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self, path: Option<&std::path::Path>) -> super::Result<PathBuf> {
        let path = path.map(PathBuf::from).unwrap_or_else(Self::default_path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_yaml::to_string(self)?;
        std::fs::write(&path, text)?;
        Ok(path)
    }
}
