//! Enchufar Mnemos a cualquier cliente de IA con un solo comando.
//!
//! Cada cliente MCP guarda la lista de servidores en un fichero distinto, con una
//! forma distinta (`mcpServers`, `servers`, `context_servers`, `mcp`, una sección
//! TOML…). Este módulo conoce esas formas y sabe **fusionar** la entrada de Mnemos
//! en el fichero del cliente sin pisar lo que ya hubiera — que es lo que un usuario
//! hace a mano hoy, copiando un JSON de un README y rezando por la coma que falta.
//!
//! Dos destinos posibles para cada cliente:
//! - **Local**: el cliente lanza `mnemos mcp serve` por stdio. Lo normal en escritorio.
//! - **Remoto**: el cliente habla con `http://host:port/mcp` (ver `http_server`). Es
//!   la única opción para clientes que no pueden lanzar procesos (ChatGPT, claude.ai,
//!   Gemini web, n8n) o que corren en otra máquina.
//!
//! Todo lo que toca disco recibe la ruta explícita, así que los tests corren contra
//! un directorio temporal y nunca contra los ficheros reales del usuario.

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

// ── catálogo ────────────────────────────────────────────────────────────────

/// Forma del fichero de configuración del cliente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    /// `{"mcpServers": {"mnemos": {...}}}` — Claude Desktop, Claude Code, Cursor,
    /// Windsurf, Gemini CLI y la mayoría de clientes nuevos.
    McpServers,
    /// `{"servers": {"mnemos": {"type": "stdio", ...}}}` — VS Code (`mcp.json`).
    VsCode,
    /// `{"context_servers": {"mnemos": {"source": "custom", ...}}}` — Zed.
    Zed,
    /// `{"mcp": {"mnemos": {"type": "local", "command": [...]}}}` — OpenCode.
    OpenCode,
    /// `[mcp_servers.mnemos]` en `config.toml` — Codex CLI.
    CodexToml,
}

impl Format {
    /// Clave del objeto contenedor en los formatos JSON.
    fn container_key(self) -> &'static str {
        match self {
            Format::McpServers => "mcpServers",
            Format::VsCode => "servers",
            Format::Zed => "context_servers",
            Format::OpenCode => "mcp",
            Format::CodexToml => "mcp_servers",
        }
    }
}

/// Nombre con el que Mnemos aparece en cada cliente.
pub const ENTRY_NAME: &str = "mnemos";

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ClientSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    pub format: Format,
    /// Si el cliente acepta un servidor por URL además de por proceso local.
    pub supports_remote: bool,
    /// Clave con la que este cliente espera la URL remota. Casi todos `url`;
    /// Gemini CLI, `httpUrl`.
    pub remote_url_key: &'static str,
}

pub const CLIENTS: &[ClientSpec] = &[
    ClientSpec {
        id: "claude-code",
        name: "Claude Code",
        blurb: "CLI de Anthropic. Ámbito usuario (~/.claude.json).",
        format: Format::McpServers,
        supports_remote: true,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "claude-desktop",
        name: "Claude Desktop",
        blurb: "App de escritorio de Anthropic.",
        format: Format::McpServers,
        supports_remote: false,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "cursor",
        name: "Cursor",
        blurb: "Editor con IA. Ámbito global (~/.cursor/mcp.json).",
        format: Format::McpServers,
        supports_remote: true,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "windsurf",
        name: "Windsurf",
        blurb: "Editor de Codeium.",
        format: Format::McpServers,
        supports_remote: true,
        remote_url_key: "serverUrl",
    },
    ClientSpec {
        id: "gemini",
        name: "Gemini CLI",
        blurb: "CLI de Google (~/.gemini/settings.json).",
        format: Format::McpServers,
        supports_remote: true,
        remote_url_key: "httpUrl",
    },
    ClientSpec {
        id: "codex",
        name: "Codex CLI",
        blurb: "CLI de OpenAI (~/.codex/config.toml).",
        format: Format::CodexToml,
        supports_remote: true,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "opencode",
        name: "OpenCode",
        blurb: "Agente de terminal open source.",
        format: Format::OpenCode,
        supports_remote: true,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "vscode",
        name: "VS Code",
        blurb: "Copilot Chat en modo agente (mcp.json de usuario).",
        format: Format::VsCode,
        supports_remote: true,
        remote_url_key: "url",
    },
    ClientSpec {
        id: "zed",
        name: "Zed",
        blurb: "Editor. Solo por proceso local.",
        format: Format::Zed,
        supports_remote: false,
        remote_url_key: "url",
    },
];

pub fn spec(id: &str) -> Option<&'static ClientSpec> {
    CLIENTS.iter().find(|c| c.id == id)
}

// ── rutas ───────────────────────────────────────────────────────────────────

fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// `~/.config` en Unix (macOS incluido: OpenCode y Zed siguen XDG también allí);
/// `%APPDATA%` en Windows.
fn xdg_config() -> Option<PathBuf> {
    if cfg!(windows) {
        dirs::config_dir()
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".config")))
    }
}

/// Dónde guarda su configuración cada cliente en esta máquina.
pub fn config_path(id: &str) -> Option<PathBuf> {
    match id {
        "claude-code" => home().map(|h| h.join(".claude.json")),
        // `dirs::config_dir()` ya es ~/.config, ~/Library/Application Support o
        // %APPDATA% según la plataforma — justo donde Claude Desktop y VS Code miran.
        "claude-desktop" => {
            dirs::config_dir().map(|d| d.join("Claude").join("claude_desktop_config.json"))
        }
        "vscode" => dirs::config_dir().map(|d| d.join("Code").join("User").join("mcp.json")),
        "cursor" => home().map(|h| h.join(".cursor").join("mcp.json")),
        "windsurf" => home().map(|h| h.join(".codeium").join("windsurf").join("mcp_config.json")),
        "gemini" => home().map(|h| h.join(".gemini").join("settings.json")),
        "codex" => home().map(|h| h.join(".codex").join("config.toml")),
        "opencode" => xdg_config().map(|d| d.join("opencode").join("opencode.json")),
        "zed" => {
            if cfg!(windows) {
                dirs::config_dir().map(|d| d.join("Zed").join("settings.json"))
            } else {
                xdg_config().map(|d| d.join("zed").join("settings.json"))
            }
        }
        _ => None,
    }
}

/// Un directorio cuya existencia delata que el cliente está instalado, aunque aún
/// no tenga fichero de MCP (Cursor crea `~/.cursor` al primer arranque, etc.).
fn presence_marker(id: &str) -> Option<PathBuf> {
    match id {
        "claude-code" => home().map(|h| h.join(".claude")),
        _ => config_path(id).and_then(|p| p.parent().map(Path::to_path_buf)),
    }
}

/// Encuentra el binario `mnemos` que los clientes deben lanzar.
///
/// El orden importa: `MNEMOS_BIN` manda; después el propio ejecutable si *es* el
/// CLI (desde `mnemos mcp install` es el caso obvio); después el PATH; y por último
/// las rutas donde deja el binario `install.sh`. Desde la app de escritorio el
/// ejecutable es `mnemos-desktop`, que no sirve para esto — de ahí que no baste con
/// `current_exe()`.
pub fn find_mnemos_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MNEMOS_BIN").map(PathBuf::from) {
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem == "mnemos" {
            return Some(exe);
        }
    }
    let name = if cfg!(windows) {
        "mnemos.exe"
    } else {
        "mnemos"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let mut fallbacks = vec![
        PathBuf::from("/usr/local/bin").join(name),
        PathBuf::from("/opt/homebrew/bin").join(name),
    ];
    if let Some(h) = home() {
        fallbacks.insert(0, h.join(".local").join("bin").join(name));
    }
    fallbacks.into_iter().find(|p| p.is_file())
}

// ── destino ─────────────────────────────────────────────────────────────────

/// A qué Mnemos debe conectarse el cliente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Lanzar `<binary> mcp serve` por stdio.
    Local { binary: PathBuf },
    /// Hablar con un `mnemos serve` por HTTP.
    Remote {
        url: String,
        api_key: Option<String>,
    },
}

fn bearer_headers(key: &Option<String>) -> Value {
    match key {
        Some(k) => json!({ "Authorization": format!("Bearer {k}") }),
        None => json!({}),
    }
}

/// La entrada JSON de Mnemos tal como la espera cada formato.
pub fn entry(spec: &ClientSpec, target: &Target) -> crate::Result<Value> {
    let bin = |b: &Path| b.to_string_lossy().to_string();
    let v = match (spec.format, target) {
        (Format::McpServers, Target::Local { binary }) => json!({
            "command": bin(binary),
            "args": ["mcp", "serve"],
        }),
        (Format::McpServers, Target::Remote { url, api_key }) => {
            let mut m = Map::new();
            // Claude Code exige `type: http` para URLs; Cursor y Windsurf lo ignoran.
            if spec.id == "claude-code" {
                m.insert("type".into(), json!("http"));
            }
            m.insert(spec.remote_url_key.into(), json!(url));
            if api_key.is_some() {
                m.insert("headers".into(), bearer_headers(api_key));
            }
            Value::Object(m)
        }
        (Format::VsCode, Target::Local { binary }) => json!({
            "type": "stdio",
            "command": bin(binary),
            "args": ["mcp", "serve"],
        }),
        (Format::VsCode, Target::Remote { url, api_key }) => {
            let mut m = Map::new();
            m.insert("type".into(), json!("http"));
            m.insert("url".into(), json!(url));
            if api_key.is_some() {
                m.insert("headers".into(), bearer_headers(api_key));
            }
            Value::Object(m)
        }
        (Format::Zed, Target::Local { binary }) => json!({
            "source": "custom",
            "command": bin(binary),
            "args": ["mcp", "serve"],
        }),
        (Format::OpenCode, Target::Local { binary }) => json!({
            "type": "local",
            "command": [bin(binary), "mcp", "serve"],
            "enabled": true,
        }),
        (Format::OpenCode, Target::Remote { url, api_key }) => {
            let mut m = Map::new();
            m.insert("type".into(), json!("remote"));
            m.insert("url".into(), json!(url));
            m.insert("enabled".into(), json!(true));
            if api_key.is_some() {
                m.insert("headers".into(), bearer_headers(api_key));
            }
            Value::Object(m)
        }
        // Codex no es JSON; su entrada la produce `codex_block`. Se devuelve la
        // forma JSON equivalente para que `snippet` y `status` tengan algo uniforme.
        (Format::CodexToml, Target::Local { binary }) => json!({
            "command": bin(binary),
            "args": ["mcp", "serve"],
        }),
        (Format::CodexToml, Target::Remote { url, api_key }) => {
            let mut m = Map::new();
            m.insert("url".into(), json!(url));
            if api_key.is_some() {
                m.insert("http_headers".into(), bearer_headers(api_key));
            }
            Value::Object(m)
        }
        (Format::Zed, Target::Remote { .. }) => {
            return Err(crate::Error::Other(format!(
                "{} solo admite servidores por proceso local, no por URL",
                spec.name
            )))
        }
    };
    Ok(v)
}

/// Sección TOML de Codex para la entrada dada (`entry()` en forma JSON).
fn codex_block(e: &Value) -> String {
    let mut out = format!("[{}.{}]\n", Format::CodexToml.container_key(), ENTRY_NAME);
    if let Some(cmd) = e.get("command").and_then(Value::as_str) {
        out.push_str(&format!("command = {}\n", toml_str(cmd)));
    }
    if let Some(args) = e.get("args").and_then(Value::as_array) {
        let items: Vec<String> = args
            .iter()
            .filter_map(Value::as_str)
            .map(toml_str)
            .collect();
        out.push_str(&format!("args = [{}]\n", items.join(", ")));
    }
    if let Some(url) = e.get("url").and_then(Value::as_str) {
        out.push_str(&format!("url = {}\n", toml_str(url)));
    }
    if let Some(h) = e.get("http_headers").and_then(Value::as_object) {
        let pairs: Vec<String> = h
            .iter()
            .filter_map(|(k, v)| {
                v.as_str()
                    .map(|s| format!("{} = {}", toml_str(k), toml_str(s)))
            })
            .collect();
        out.push_str(&format!("http_headers = {{ {} }}\n", pairs.join(", ")));
    }
    out
}

fn toml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Texto listo para pegar: el fichero mínimo que un cliente entendería.
pub fn snippet(id: &str, target: &Target) -> crate::Result<String> {
    if id == "generic" {
        let generic = ClientSpec {
            id: "generic",
            name: "Cualquier cliente MCP",
            blurb: "",
            format: Format::McpServers,
            supports_remote: true,
            remote_url_key: "url",
        };
        let e = entry(&generic, target)?;
        return Ok(pretty(&json!({ "mcpServers": { ENTRY_NAME: e } })));
    }
    let spec = spec(id).ok_or_else(|| unknown_client(id))?;
    let e = entry(spec, target)?;
    Ok(match spec.format {
        Format::CodexToml => codex_block(&e),
        f => pretty(&json!({ f.container_key(): { ENTRY_NAME: e } })),
    })
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

fn unknown_client(id: &str) -> crate::Error {
    let known: Vec<&str> = CLIENTS.iter().map(|c| c.id).collect();
    crate::Error::Other(format!(
        "cliente desconocido: {id}. Conocidos: {} (o `generic` para el snippet)",
        known.join(", ")
    ))
}

// ── instalar / quitar ───────────────────────────────────────────────────────

/// Lee un fichero JSON de configuración como objeto. Vacío o inexistente → `{}`.
/// Un fichero que existe pero no parsea es un error: reescribirlo destruiría
/// justo lo que el usuario tenía (comentarios JSONC de Zed incluidos).
fn read_json_object(path: &Path) -> crate::Result<Map<String, Value>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(crate::Error::Other(format!("{}: {e}", path.display()))),
    };
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(crate::Error::Other(format!(
            "{}: el JSON de nivel superior no es un objeto",
            path.display()
        ))),
        Err(e) => Err(crate::Error::Other(format!(
            "{}: no se pudo leer como JSON ({e}). Si tiene comentarios, añade la entrada a mano con `mnemos mcp snippet`.",
            path.display()
        ))),
    }
}

fn write_text(path: &Path, text: &str) -> crate::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| crate::Error::Other(format!("{}: {e}", parent.display())))?;
    }
    std::fs::write(path, text).map_err(|e| crate::Error::Other(format!("{}: {e}", path.display())))
}

/// Fusiona la entrada de Mnemos en el fichero indicado. Lo demás queda intacto.
pub fn install_at(path: &Path, format: Format, entry: Value) -> crate::Result<()> {
    if format == Format::CodexToml {
        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(crate::Error::Other(format!("{}: {e}", path.display()))),
        };
        let mut text = strip_codex_block(&raw);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&codex_block(&entry));
        return write_text(path, &text);
    }
    let mut root = read_json_object(path)?;
    let container = root
        .entry(format.container_key())
        .or_insert_with(|| Value::Object(Map::new()));
    if !container.is_object() {
        *container = Value::Object(Map::new());
    }
    container
        .as_object_mut()
        .expect("just ensured object")
        .insert(ENTRY_NAME.into(), entry);
    write_text(path, &pretty(&Value::Object(root)))
}

/// Quita la entrada de Mnemos. Sin fichero o sin entrada no es un error: el
/// estado final ("no está") es el pedido.
pub fn uninstall_at(path: &Path, format: Format) -> crate::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    if format == Format::CodexToml {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| crate::Error::Other(format!("{}: {e}", path.display())))?;
        let stripped = strip_codex_block(&raw);
        if stripped == raw {
            return Ok(false);
        }
        write_text(path, &stripped)?;
        return Ok(true);
    }
    let mut root = read_json_object(path)?;
    let removed = root
        .get_mut(format.container_key())
        .and_then(Value::as_object_mut)
        .map(|c| c.remove(ENTRY_NAME).is_some())
        .unwrap_or(false);
    if removed {
        write_text(path, &pretty(&Value::Object(root)))?;
    }
    Ok(removed)
}

/// Quita la sección `[mcp_servers.mnemos]` (hasta la siguiente cabecera) de un TOML.
fn strip_codex_block(raw: &str) -> String {
    let header = format!("[{}.{}]", Format::CodexToml.container_key(), ENTRY_NAME);
    let mut out = String::with_capacity(raw.len());
    let mut skipping = false;
    for line in raw.lines() {
        let t = line.trim();
        if t == header {
            skipping = true;
            continue;
        }
        if skipping && t.starts_with('[') {
            skipping = false;
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    // Sin sección que quitar, devolver el original byte a byte, para que
    // `uninstall_at` pueda saber que no cambió nada.
    if !raw.contains(&header) {
        return raw.to_string();
    }
    // Colapsar las líneas vacías que la sección deja detrás.
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// Instala Mnemos en el cliente `id` en su ruta real de esta máquina.
pub fn install(id: &str, target: &Target) -> crate::Result<PathBuf> {
    let spec = spec(id).ok_or_else(|| unknown_client(id))?;
    let path = config_path(id).ok_or_else(|| {
        crate::Error::Other(format!(
            "no sé dónde guarda su config {} en este sistema",
            spec.name
        ))
    })?;
    let e = entry(spec, target)?;
    install_at(&path, spec.format, e)?;
    Ok(path)
}

pub fn uninstall(id: &str) -> crate::Result<(PathBuf, bool)> {
    let spec = spec(id).ok_or_else(|| unknown_client(id))?;
    let path = config_path(id).ok_or_else(|| {
        crate::Error::Other(format!(
            "no sé dónde guarda su config {} en este sistema",
            spec.name
        ))
    })?;
    let removed = uninstall_at(&path, spec.format)?;
    Ok((path, removed))
}

// ── estado ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct ClientStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    pub format: Format,
    pub supports_remote: bool,
    pub config_path: Option<String>,
    /// El cliente parece estar instalado (existe su directorio de config).
    pub app_present: bool,
    /// Ya hay una entrada `mnemos` en su config.
    pub installed: bool,
    /// Lo que la entrada apunta hoy, si se pudo leer: `local` / `remote` / `unknown`.
    pub installed_as: Option<String>,
}

/// Qué apunta hoy la entrada `mnemos` en un fichero, si existe.
fn installed_entry_at(path: &Path, format: Format) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    if format == Format::CodexToml {
        let header = format!("[{}.{}]", Format::CodexToml.container_key(), ENTRY_NAME);
        if !raw.contains(&header) {
            return None;
        }
        let block: String = raw
            .lines()
            .skip_while(|l| l.trim() != header)
            .skip(1)
            .take_while(|l| !l.trim().starts_with('['))
            .collect::<Vec<_>>()
            .join("\n");
        let kind = if block.contains("url") {
            "remote"
        } else {
            "local"
        };
        return Some(json!({ "kind": kind }));
    }
    let v: Value = serde_json::from_str(&raw).ok()?;
    v.get(format.container_key())?.get(ENTRY_NAME).cloned()
}

fn classify(e: &Value) -> String {
    if e.get("kind").is_some() {
        return e["kind"].as_str().unwrap_or("unknown").to_string();
    }
    let has_url = ["url", "httpUrl", "serverUrl"]
        .iter()
        .any(|k| e.get(k).is_some());
    if has_url || e.get("type").and_then(Value::as_str) == Some("remote") {
        "remote".into()
    } else if e.get("command").is_some() {
        "local".into()
    } else {
        "unknown".into()
    }
}

pub fn status_at(
    spec: &ClientSpec,
    path: Option<PathBuf>,
    marker: Option<PathBuf>,
) -> ClientStatus {
    let entry = path
        .as_deref()
        .and_then(|p| installed_entry_at(p, spec.format));
    ClientStatus {
        id: spec.id,
        name: spec.name,
        blurb: spec.blurb,
        format: spec.format,
        supports_remote: spec.supports_remote,
        config_path: path.as_ref().map(|p| p.to_string_lossy().to_string()),
        app_present: marker.map(|m| m.exists()).unwrap_or(false)
            || path.as_ref().map(|p| p.exists()).unwrap_or(false),
        installed: entry.is_some(),
        installed_as: entry.as_ref().map(classify),
    }
}

/// Estado de todos los clientes conocidos en esta máquina.
pub fn status() -> Vec<ClientStatus> {
    CLIENTS
        .iter()
        .map(|c| status_at(c, config_path(c.id), presence_marker(c.id)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn local() -> Target {
        Target::Local {
            binary: PathBuf::from("/usr/local/bin/mnemos"),
        }
    }

    #[test]
    fn installs_into_a_missing_file_and_creates_parents() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("nested").join("mcp.json");
        let e = entry(spec("cursor").unwrap(), &local()).unwrap();
        install_at(&p, Format::McpServers, e).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(
            v["mcpServers"]["mnemos"]["command"],
            "/usr/local/bin/mnemos"
        );
        assert_eq!(v["mcpServers"]["mnemos"]["args"], json!(["mcp", "serve"]));
    }

    #[test]
    fn install_preserves_everything_else_in_the_file() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("claude.json");
        std::fs::write(
            &p,
            r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}},"projects":{"/a":{}}}"#,
        )
        .unwrap();
        let e = entry(spec("claude-code").unwrap(), &local()).unwrap();
        install_at(&p, Format::McpServers, e).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert!(v["projects"]["/a"].is_object());
        assert!(v["mcpServers"]["mnemos"].is_object());
        // Instalar dos veces no duplica ni rompe.
        let e = entry(spec("claude-code").unwrap(), &local()).unwrap();
        install_at(&p, Format::McpServers, e).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["mcpServers"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn invalid_json_is_an_error_and_the_file_is_untouched() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("settings.json");
        let original = "{ // comentario JSONC\n \"a\": 1 }";
        std::fs::write(&p, original).unwrap();
        let e = entry(spec("zed").unwrap(), &local()).unwrap();
        let err = install_at(&p, Format::Zed, e).unwrap_err().to_string();
        assert!(err.contains("snippet"), "debe decir qué hacer: {err}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), original);
    }

    #[test]
    fn uninstall_removes_only_mnemos() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("mcp.json");
        std::fs::write(
            &p,
            r#"{"mcpServers":{"other":{},"mnemos":{"command":"m"}}}"#,
        )
        .unwrap();
        assert!(uninstall_at(&p, Format::McpServers).unwrap());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v["mcpServers"]["mnemos"].is_null());
        assert!(v["mcpServers"]["other"].is_object());
        // Segunda vez: nada que quitar, sin error.
        assert!(!uninstall_at(&p, Format::McpServers).unwrap());
        assert!(!uninstall_at(&d.path().join("nope.json"), Format::McpServers).unwrap());
    }

    #[test]
    fn codex_toml_round_trip() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(
            &p,
            "model = \"o3\"\n\n[mcp_servers.other]\ncommand = \"x\"\n",
        )
        .unwrap();
        let e = entry(spec("codex").unwrap(), &local()).unwrap();
        install_at(&p, Format::CodexToml, e).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("model = \"o3\""));
        assert!(text.contains("[mcp_servers.other]"));
        assert!(text.contains("[mcp_servers.mnemos]\ncommand = \"/usr/local/bin/mnemos\"\nargs = [\"mcp\", \"serve\"]"));

        let st = status_at(spec("codex").unwrap(), Some(p.clone()), None);
        assert!(st.installed);
        assert_eq!(st.installed_as.as_deref(), Some("local"));

        // Reinstalar como remoto sustituye la sección en vez de duplicarla.
        let e = entry(
            spec("codex").unwrap(),
            &Target::Remote {
                url: "http://h:3001/mcp".into(),
                api_key: Some("k".into()),
            },
        )
        .unwrap();
        install_at(&p, Format::CodexToml, e).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.matches("[mcp_servers.mnemos]").count(), 1);
        assert!(text.contains("url = \"http://h:3001/mcp\""));
        assert!(text.contains("http_headers = { \"Authorization\" = \"Bearer k\" }"));
        assert!(text.contains("[mcp_servers.other]\ncommand = \"x\""));

        assert!(uninstall_at(&p, Format::CodexToml).unwrap());
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("mnemos"));
        assert!(text.contains("[mcp_servers.other]\ncommand = \"x\""));
    }

    #[test]
    fn each_format_produces_the_shape_its_client_expects() {
        let remote = Target::Remote {
            url: "http://127.0.0.1:3001/mcp".into(),
            api_key: Some("secret".into()),
        };
        let vs = entry(spec("vscode").unwrap(), &local()).unwrap();
        assert_eq!(vs["type"], "stdio");
        let vs = entry(spec("vscode").unwrap(), &remote).unwrap();
        assert_eq!(vs["type"], "http");
        assert_eq!(vs["headers"]["Authorization"], "Bearer secret");

        let oc = entry(spec("opencode").unwrap(), &local()).unwrap();
        assert_eq!(oc["type"], "local");
        assert_eq!(
            oc["command"],
            json!(["/usr/local/bin/mnemos", "mcp", "serve"])
        );
        let oc = entry(spec("opencode").unwrap(), &remote).unwrap();
        assert_eq!(oc["type"], "remote");

        let g = entry(spec("gemini").unwrap(), &remote).unwrap();
        assert_eq!(g["httpUrl"], "http://127.0.0.1:3001/mcp");
        let cc = entry(spec("claude-code").unwrap(), &remote).unwrap();
        assert_eq!(cc["type"], "http");
        assert_eq!(cc["url"], "http://127.0.0.1:3001/mcp");

        let z = entry(spec("zed").unwrap(), &local()).unwrap();
        assert_eq!(z["source"], "custom");
        assert!(entry(spec("zed").unwrap(), &remote).is_err());
    }

    #[test]
    fn snippet_is_a_complete_file_and_generic_works() {
        let s = snippet("cursor", &local()).unwrap();
        let v: Value = serde_json::from_str(&s).unwrap();
        assert!(v["mcpServers"]["mnemos"].is_object());
        let s = snippet("generic", &local()).unwrap();
        assert!(s.contains("mcpServers"));
        let s = snippet("codex", &local()).unwrap();
        assert!(s.starts_with("[mcp_servers.mnemos]"));
        assert!(snippet("nope", &local()).is_err());
    }

    #[test]
    fn status_reads_what_is_installed() {
        let d = TempDir::new().unwrap();
        let p = d.path().join("mcp.json");
        let st = status_at(
            spec("cursor").unwrap(),
            Some(p.clone()),
            Some(d.path().to_path_buf()),
        );
        assert!(st.app_present && !st.installed);
        std::fs::write(&p, r#"{"mcpServers":{"mnemos":{"url":"http://x/mcp"}}}"#).unwrap();
        let st = status_at(spec("cursor").unwrap(), Some(p), None);
        assert!(st.installed);
        assert_eq!(st.installed_as.as_deref(), Some("remote"));
    }
}
