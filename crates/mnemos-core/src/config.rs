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
    Fastembed {
        /// Qué modelo local (`minilm`, `e5-small`); sin él, el de siempre (`minilm`).
        /// Cambiarlo re-embebe toda la memoria al arrancar el daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// OpenAI-compatible embedding API (needs `http-embeddings` feature).
    Http {
        url: String,
        model: String,
        api_key_env: Option<String>,
        dim: usize,
    },
}

/// Copia de seguridad automática de la base. La hace el daemon una vez al día.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupConfig {
    /// `false` la apaga. Las copias a mano (`mnemos backup`) siguen funcionando.
    #[serde(default = "default_true")]
    pub auto: bool,
    /// Dónde se guardan. Por defecto, `backups/` junto al directorio de datos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Cuántas copias diarias se conservan.
    #[serde(default = "default_keep_daily")]
    pub keep_daily: usize,
    /// De ahí hacia atrás, una por semana durante cuántas semanas.
    #[serde(default = "default_keep_weekly")]
    pub keep_weekly: usize,
}

fn default_keep_daily() -> usize {
    7
}

fn default_keep_weekly() -> usize {
    4
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            auto: true,
            dir: None,
            keep_daily: default_keep_daily(),
            keep_weekly: default_keep_weekly(),
        }
    }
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

/// Reranker de `mnemos_search`: un cross-encoder que lee la pregunta junto a cada
/// candidato de la búsqueda híbrida y los reordena. Con `url`, un servidor local con la
/// API `/v1/rerank` (llama.cpp, TEI, Infinity…), p. ej. en la GPU; sin `url`, el modelo
/// `model` en CPU dentro del proceso (`mmarco`, `bge-m3`). Si falla, la búsqueda sigue
/// con el orden híbrido.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RerankerConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Con `url`, el `model` que se le manda al servidor; sin ella, el modelo local.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Candidatos que se reordenan (50 por defecto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<usize>,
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
    /// Extensiones que indexa el segundo cerebro. Vacío = las de por defecto (texto y
    /// código). Sobre una carpeta de proyectos conviene `["md"]`: la documentación es
    /// conocimiento; el código ya vive en el repositorio y en la memoria solo estorba.
    #[serde(default)]
    pub second_brain_extensions: Vec<String>,
    /// Carpetas **añadidas** a las que el segundo cerebro ya ignora de serie
    /// (`node_modules`, `.git`, `target`…), por nombre y a cualquier profundidad. Para lo
    /// que es tuyo en el disco pero no es tu conocimiento: copias de proyectos de
    /// terceros, documentación vendorizada, exportaciones.
    #[serde(default)]
    pub second_brain_ignore: Vec<String>,
    #[serde(default)]
    pub skills_registry: Option<String>,
    #[serde(default)]
    pub embedder: EmbedderConfig,
    /// Reordenado de `mnemos_search` con un cross-encoder. Sin esto, apagado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reranker: Option<RerankerConfig>,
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
    /// Port for the HTTP server (`mnemos serve` and the desktop app's "acceso
    /// remoto" switch). `None` = 3001.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_port: Option<u16>,
    /// Arrancar el servidor HTTP (REST + MCP) junto con la app de escritorio, sin
    /// tener que encenderlo a mano cada vez. Solo lo lee el desktop; el CLI tiene
    /// `mnemos serve`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub http_autostart: bool,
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
    /// Consolidar también con el portátil en batería. Por defecto no: un ciclo pone el
    /// LLM en la GPU a ~70 W durante minutos, y aplazarlo no pierde nada (los episodios
    /// esperan sin caducar). Al volver el cargador se pone al día. Ver `crate::power`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consolidate_on_battery: bool,
    /// Caracteres de conversación por llamada al LLM de consolidación. Tiene que caber en
    /// el contexto del modelo junto a las instrucciones y ~2 048 tokens de salida: 6 000
    /// cabe en los 4 096 que Ollama da por defecto. Más grande **no** ahorra: medido con
    /// `qwen3:8b` sobre los mismos 60 episodios, 12 000 gastó un 23 % más de energía que
    /// 6 000 (2,73 frente a 2,22 Wh): el prompt largo cuesta más de lo que ahorran las
    /// llamadas de menos.
    #[serde(default = "default_chunk_chars")]
    pub consolidation_chunk_chars: usize,
    #[serde(default)]
    pub backup: BackupConfig,
    /// La memoria de ficheros de Claude Code dentro de Mnemos (ver `mnemos::claude_memory`).
    #[serde(default, skip_serializing_if = "ClaudeMemoryConfig::is_default")]
    pub claude_memory: ClaudeMemoryConfig,
}

/// Sincronizar `~/.claude/projects/*/memory/*.md` con las memorias core, por trozos. El
/// daemon lo hace al arrancar y cada hora. Apagado por defecto: `mnemos memory
/// claude-sync` enseña antes qué haría.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeMemoryConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Otra carpeta de proyectos; sin ella, `~/.claude/projects`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
}

impl ClaudeMemoryConfig {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// La carpeta que se lee, si hay alguna.
    pub fn resolved_dir(&self) -> Option<PathBuf> {
        self.dir.clone().or_else(mnemos::claude_memory::default_dir)
    }
}

fn default_chunk_chars() -> usize {
    agent_core::DEFAULT_CHUNK_CHARS
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            identity: "mnemos".into(),
            mnemos: MnemosConfig::default(),
            llm: llm_router::RouterConfig::default(),
            mcp_servers: HashMap::new(),
            second_brain_roots: Vec::new(),
            second_brain_extensions: Vec::new(),
            second_brain_ignore: Vec::new(),
            skills_registry: Some("https://github.com/mnemos/skills-registry".into()),
            embedder: EmbedderConfig::default(),
            reranker: None,
            tool_policy: ToolPolicyConfig::default(),
            http_api_key: None,
            sync_dir: None,
            http_rate_limit_rpm: None,
            http_port: None,
            http_autostart: false,
            webhooks: Vec::new(),
            consolidation_model: None,
            local_llm: llm_router::LocalEngineConfig::default(),
            consolidate_on_battery: false,
            consolidation_chunk_chars: default_chunk_chars(),
            backup: BackupConfig::default(),
            claude_memory: ClaudeMemoryConfig::default(),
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

    /// Carga la configuración.
    ///
    /// Sin ruta explícita, que no exista el fichero por defecto es normal: se usan los
    /// valores por defecto y Mnemos funciona recién instalado. **Con** ruta explícita es
    /// lo contrario: pedir un fichero concreto que no está es un error, no una invitación
    /// a usar otra cosa.
    ///
    /// La distinción no es teórica. Un `--config` mal escrito hacía que Mnemos abriera la
    /// base de datos **real** con los ajustes por defecto —sin cifrado, sin embedder— sin
    /// una sola advertencia, y `doctor` remataba informando de la ruta que no había leído.
    /// Dónde van las copias de seguridad: lo configurado o, si no, `backups/` junto al
    /// directorio de datos (`~/.mnemos/backups` en una instalación normal).
    pub fn backup_dir(&self) -> PathBuf {
        self.backup.dir.clone().unwrap_or_else(|| {
            self.mnemos
                .data_dir
                .parent()
                .unwrap_or(&self.mnemos.data_dir)
                .join("backups")
        })
    }

    pub fn load_or_default(path: Option<&std::path::Path>) -> super::Result<Self> {
        match path {
            Some(explicit) => {
                if !explicit.exists() {
                    return Err(super::Error::Other(format!(
                        "no existe el fichero de configuración: {} \
                         (`mnemos init` crea uno; omite --config para usar {})",
                        explicit.display(),
                        Self::default_path().display()
                    )));
                }
                mnemos::fsperm::private_file(explicit);
                let text = std::fs::read_to_string(explicit)?;
                Ok(serde_yaml::from_str(&text)?)
            }
            None => {
                let path = Self::default_path();
                if path.exists() {
                    // El directorio de Mnemos y su config (que puede llevar claves) son
                    // del usuario y de nadie más. Solo en la ruta por defecto: con
                    // `--config`, la carpeta es de quien la eligió.
                    if let Some(home) = path.parent() {
                        mnemos::fsperm::private_dir(home);
                        mnemos::fsperm::private_dir(&home.join("backups"));
                        mnemos::fsperm::private_dir(&home.join("logs"));
                    }
                    mnemos::fsperm::private_file(&path);
                    let text = std::fs::read_to_string(&path)?;
                    Ok(serde_yaml::from_str(&text)?)
                } else {
                    Ok(Self::default())
                }
            }
        }
    }

    /// Ruta que `load_or_default` usaría, y si existe. Para que los diagnósticos informen
    /// del fichero que se leyó de verdad en vez del que se leería por defecto.
    pub fn resolved_path(path: Option<&std::path::Path>) -> (PathBuf, bool) {
        let p = path.map(PathBuf::from).unwrap_or_else(Self::default_path);
        let exists = p.exists();
        (p, exists)
    }

    pub fn save(&self, path: Option<&std::path::Path>) -> super::Result<PathBuf> {
        let path = path.map(PathBuf::from).unwrap_or_else(Self::default_path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_yaml::to_string(self)?;
        // El config puede llevar la clave de cifrado y la de la API: privado y atómico.
        mnemos::fsperm::write_private(&path, text.as_bytes())?;
        Ok(path)
    }
}

/// El mismo YAML anotado que escribe `mnemos init`, como función reutilizable.
///
/// Vivía como función privada dentro del binario del CLI, y la GUI de Tauri
/// necesitaba exactamente el mismo texto para su pantalla de recuperación de
/// arranque (un config roto o ausente no puede dejar la app sin salida). Vivir
/// aquí, en vez de duplicarlo, es lo que evita que las dos copias diverjan —
/// que es justo el patrón que llevó al README y al instalador a describir un
/// esquema que no existía.
/// Un escalar YAML entre comillas simples: lo único que hay que escapar dentro es el
/// propio apóstrofo, duplicándolo. Sirve para meter en el config rutas con barras
/// invertidas sin que YAML las lea como secuencias de escape.
fn yaml_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn annotated_template(identity: &str, data_dir: &str) -> String {
    // Un path de Windows dentro de comillas **dobles** de YAML es una cadena de escapes
    // rota: `C:\Users\ana\.mnemos` lleva un `\U` —que en YAML pide ocho dígitos hex— y
    // un `\.` que no existe. El config que `mnemos init` generaba en Windows no lo podía
    // volver a leer ni el propio binario: el siguiente comando moría en "load config".
    // Entre comillas simples YAML no interpreta ningún escape; solo hay que duplicar los
    // apóstrofos que pudiera traer el path.
    let identity = yaml_single_quoted(identity);
    let data_dir = yaml_single_quoted(data_dir);
    format!(
        r#"# Mnemos configuration — generated by `mnemos init`
# All fields are optional; uncomment to override the default.

identity: {identity}

mnemos:
  data_dir: {data_dir}
  # hot_ttl_days: 7                 # Hot episodes expire after N days
  # consolidation_interval_secs: 3600  # How often background consolidation runs
  # consolidation_batch: 200        # Max episodes to process per cycle
  # decay_half_life_days: 30.0      # Confidence halves every N days of inactivity (0 = disabled)
  # decay_min_confidence: 0.0       # Facts below this move to the history (0 = never)
  # consolidation_max_attempts: 5   # Tries before an unreadable episode is set aside
  # encryption_key: ""              # 64 hex chars — generate with `mnemos key generate`
  #                                 # Or set via MNEMOS_KEY env variable

# Embedder for semantic search. Requires build with --features fastembed.
# embedder:
#   kind: fastembed                 # Local ONNX (multilingual, 384-dim)
#   model: e5-small                 # minilm (default) | e5-small — changing it re-embeds everything
# embedder:
#   kind: http                      # OpenAI-compatible API
#   url: "https://api.openai.com/v1/embeddings"
#   model: "text-embedding-3-small"
#   api_key_env: OPENAI_API_KEY
#   dim: 1536

# Keep Claude Code's file memory (~/.claude/projects/*/memory) in sync as core memories,
# split into chunks the search reads whole. Preview first: `mnemos memory claude-sync`.
# claude_memory:
#   enabled: true

# Reranker for mnemos_search (off by default). Measured on the 122-question exam:
# bge-reranker-v2-m3 over 50 candidates, 62 -> 71 correct; ~0.45 s on a GPU, ~3.6 s on CPU.
# reranker:
#   url: "http://127.0.0.1:8013/v1/rerank"   # local server with the /v1/rerank API
#   # model: bge-m3                  # without url: in-process on CPU (mmarco | bge-m3)
#   # pool: 50

# LLM router — needed for chat, consolidation, and `mnemos ask`
# llm:
#   default: claude-sonnet-4-6
#   providers:
#     anthropic:
#       base_url: "https://api.anthropic.com/v1"
#       api_key_env: ANTHROPIC_API_KEY
#     openai:
#       base_url: "https://api.openai.com/v1"
#       api_key_env: OPENAI_API_KEY
#     ollama:
#       base_url: "http://localhost:11434"    # Local, no API key, zero cost

# ── Todo en local: cero API externas ─────────────────────────────────────────
# Con esto activado Mnemos no necesita ninguna nube para destilar memorias.
# Se engancha a cualquier motor OpenAI-compatible que ya esté corriendo
# (llama-server, ollama, LM Studio, vLLM, `coli serve`) probando los puertos
# habituales; el proveedor `local` se registra solo con la URL que encuentre.
#
# Sin motor no pasa nada: la consolidación cae al sintetizador heurístico, que
# no llama a nadie. Mnemos nunca deja de recordar por no tener LLM.
# local_llm:
#   enabled: true
#   # command: "llama-server"       # Opcional: que Mnemos lo ARRANQUE si no hay ninguno.
#   # args: ["-m", "/modelos/qwen3-8b.gguf", "--port", "8080"]
#   # base_url: "http://127.0.0.1:8080/v1"   # Fija el endpoint y evita el descubrimiento
#   # startup_timeout_secs: 120     # Cuánto esperar a que cargue el modelo
#
# Regla de oro: si el motor ya estaba corriendo, Mnemos se engancha y NO lo mata
# al salir. Solo para el que arrancó él.

# Run background consolidation on a LOCAL model so it never touches your paid
# subscription. Form: provider/model. Con `local_llm.enabled` no hace falta:
# Mnemos usa el modelo que el motor tenga cargado. Ponlo solo para elegir uno
# concreto (`local/qwen3:8b`, `ollama/llama3.1`).
# consolidation_model: "local/qwen3:8b"
#
# En batería no se consolida (la GPU es casi todo el gasto); se pone al día al
# volver el cargador. `true` para consolidar igual.
# consolidate_on_battery: false
# Caracteres por llamada al LLM: 6000 cabe en el contexto por defecto de Ollama
# (4096 tokens). Subirlo no ahorra energía: con 12000 se midió un 23 % más.
# consolidation_chunk_chars: 6000

# Copia de seguridad automática: el daemon hace una al día en `backups/` (junto al
# directorio de datos) y conserva 7 diarias y 4 semanales. Cada copia ocupa lo que la
# base. `mnemos doctor` avisa si la última tiene más de dos días.
# backup:
#   auto: true
#   keep_daily: 7
#   keep_weekly: 4
#   # dir: "/otro/disco/mnemos-backups"

# HTTP server: REST API (/v1/*) + MCP over HTTP (/mcp) for remote AI clients
# (ChatGPT, claude.ai, Gemini, n8n…). Local clients use `mnemos mcp install`.
# http_port: 3001
# http_api_key: ""                  # Require X-Api-Key / Bearer (or set MNEMOS_HTTP_KEY env)
# http_rate_limit_rpm: 60           # Max requests per minute per key (0 = unlimited)
# http_autostart: false             # Desktop app: start the server on launch

# Outbound webhooks after each consolidation cycle
# webhooks:
#   - url: "https://hooks.slack.com/services/..."
#     events: ["consolidation_done"]   # or ["core_promoted"] — omit for all events
#   - url: "https://ntfy.sh/my-topic"
#     secret: "mysecret"               # Enables X-Mnemos-Signature: sha256=<hmac>
#     headers:
#       Title: "Memory update"

# Git-based DB sync
# sync_dir: ~/.mnemos/sync          # Override the sync repo directory

# Second-brain file watcher
# second_brain_roots: []            # Paths to watch and index
# second_brain_extensions: ["md"]   # Only these (default: text + code). node_modules,
#                                   # .git, target, dist… are always skipped.
# second_brain_ignore: []           # Extra folder names to skip (e.g. vendored copies)

# MCP servers exposed to the agent
# mcp_servers: {{}}
"#
    )
}

#[cfg(test)]
mod config_tests {
    use super::*;

    /// Una ruta explícita que no existe es un error. Antes se caía en silencio a los
    /// valores por defecto y, con ellos, a la base de datos real sin cifrar.
    #[test]
    fn explicit_missing_config_is_an_error() {
        let err = AppConfig::load_or_default(Some(std::path::Path::new("/no/existe.yaml")))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("/no/existe.yaml"),
            "debe nombrar la ruta: {err}"
        );
        assert!(err.contains("mnemos init"), "debe decir qué hacer: {err}");
    }

    /// Sin ruta explícita, que falte el fichero por defecto sigue siendo normal: es como
    /// arranca una instalación recién hecha.
    #[test]
    fn missing_default_config_still_falls_back() {
        let tmp = std::env::temp_dir().join("mnemos-test-no-home-xyz");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(AppConfig::load_or_default(None).is_ok());
    }

    /// `resolved_path` informa de la ruta en uso, que es lo que debe imprimir `doctor`.
    #[test]
    fn resolved_path_reports_what_is_actually_used() {
        let (p, exists) = AppConfig::resolved_path(Some(std::path::Path::new("/no/existe.yaml")));
        assert_eq!(p, std::path::PathBuf::from("/no/existe.yaml"));
        assert!(!exists);

        let (p, _) = AppConfig::resolved_path(None);
        assert_eq!(p, AppConfig::default_path());
    }
}
