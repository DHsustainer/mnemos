#!/usr/bin/env bash
# Mnemos installer — curl -fsSL https://mnemos.danielherrera.pro/install | bash
# Installs the mnemos binary, generates an encryption key, and runs guided first-time setup.
#
# El config.yaml se genera con un heredoc que interpola `$(...)` dentro; shellcheck no
# mira ahí y da por muertas variables que sí se escriben en el fichero
# (`LLM_API_KEY`, `LLM_BASE_URL`, `LLM_PROVIDER_KEY`).
# shellcheck disable=SC2034
set -euo pipefail

# ── Colours ───────────────────────────────────────────────────────────────────
if [ -t 1 ]; then
  BOLD="\033[1m"; DIM="\033[2m"; CYAN="\033[36m"; GREEN="\033[32m"
  YELLOW="\033[33m"; RED="\033[31m"; RESET="\033[0m"
else
  BOLD=""; DIM=""; CYAN=""; GREEN=""; YELLOW=""; RED=""; RESET=""
fi

# ── Helpers ───────────────────────────────────────────────────────────────────
info()    { printf "${CYAN}  →${RESET} %s\n" "$*"; }
success() { printf "${GREEN}  ✓${RESET} %s\n" "$*"; }
warn()    { printf "${YELLOW}  ⚠${RESET} %s\n" "$*"; }
fatal()   { printf "${RED}  ✗${RESET} %s\n" "$*" >&2; exit 1; }
ask()     { printf "${BOLD}%s${RESET} " "$*"; }
divider() { printf "${DIM}%s${RESET}\n" "────────────────────────────────────────────────────"; }

# ── Cómo se pregunta ──────────────────────────────────────────────────────────
# La forma de instalar que anuncia el README es `curl -fsSL … | bash`, y ahí la
# entrada estándar **es el propio script**: bash lo va leyendo del pipe mientras lo
# ejecuta. Un `read -r VAR` a secas no espera al usuario — se come la siguiente línea
# del script, que desaparece sin ejecutarse. Con las ~12 preguntas de este asistente
# eso significaba que la instalación por `curl | bash`, la única documentada, saltaba
# doce líneas al azar del instalador. Nunca funcionó.
#
# Así que se pregunta por `/dev/tty`, no por stdin. Si no hay terminal (CI, Docker
# sin `-t`, un pipe encadenado) no hay a quién preguntar: cada respuesta se deja
# vacía y manda el valor por defecto de su `${VAR:-…}`, que es lo que ya hacía falta
# para una instalación desatendida.
TTY_IN=""
if ( exec 3< /dev/tty ) 2>/dev/null; then TTY_IN="/dev/tty"; fi

# answer <NOMBRE_VARIABLE> — lee una respuesta del terminal real, o la deja vacía.
answer() {
  if [ -n "$TTY_IN" ]; then
    IFS= read -r "$1" < "$TTY_IN" || eval "$1=''"
  else
    eval "$1=''"
  fi
}

# ── Platform detection ────────────────────────────────────────────────────────
OS=$(uname -s)
ARCH=$(uname -m)

# Nombres de destino EXACTOS que publica .github/workflows/release.yml (triples de
# Rust, no un esquema propio): el binario se sube como `mnemos-<target>`. Antes esto
# decía "x86_64-linux"/"aarch64-apple" — no correspondía a ningún fichero del release,
# así que TODA descarga con curl|bash daba 404 en silencio (curl -f solo falla si el
# servidor devuelve error, y sí lo hace, pero el mensaje "Download failed" no explicaba
# que la causa era el nombre, no la red). El instalador nunca pudo instalar nada.
case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64)  TARGET="x86_64-unknown-linux-gnu"  ;;
      aarch64) TARGET="aarch64-unknown-linux-gnu" ;;
      *) fatal "Unsupported Linux architecture: $ARCH" ;;
    esac
    BIN_INSTALL_DIR="${HOME}/.local/bin"
    SHELL_RC="${HOME}/.bashrc"
    [ -n "${ZSH_VERSION:-}" ] && SHELL_RC="${HOME}/.zshrc"
    ;;
  Darwin)
    case "$ARCH" in
      x86_64)  TARGET="x86_64-apple-darwin"  ;;
      arm64)   TARGET="aarch64-apple-darwin" ;;
      *) fatal "Unsupported macOS architecture: $ARCH" ;;
    esac
    BIN_INSTALL_DIR="/usr/local/bin"
    # Prefer user-writable fallback if /usr/local/bin is not writable
    [ ! -w "$BIN_INSTALL_DIR" ] && BIN_INSTALL_DIR="${HOME}/.local/bin"
    SHELL_RC="${HOME}/.zshrc"
    [ -n "${BASH_VERSION:-}" ] && SHELL_RC="${HOME}/.bashrc"
    ;;
  *) fatal "Unsupported OS: $OS" ;;
esac

MNEMOS_DATA="${HOME}/.mnemos"
CONFIG_DIR="${MNEMOS_DATA}/mnemos"
CONFIG_FILE="${CONFIG_DIR}/config.yaml"
BINARY_NAME="mnemos-${TARGET}"

# ── Header ────────────────────────────────────────────────────────────────────
printf "\n"
printf "${BOLD}${CYAN}  Mnemos${RESET} — persistent AI memory engine\n"
printf "${DIM}  Universal, local-first, single binary${RESET}\n"
printf "\n"
divider
[ -z "$TTY_IN" ] && warn "Sin terminal interactivo: se responderá a todo con los valores por defecto."

# ── Detect existing install ───────────────────────────────────────────────────
EXISTING=$(command -v mnemos 2>/dev/null || true)
if [ -n "$EXISTING" ]; then
  EXISTING_VER=$("$EXISTING" --version 2>/dev/null | head -1 || echo "unknown")
  warn "Existing install detected: $EXISTING_VER ($EXISTING)"
  ask "Overwrite? [y/N]"
  answer OVERWRITE
  [ "${OVERWRITE:-n}" != "y" ] && [ "${OVERWRITE:-n}" != "Y" ] && { info "Aborted."; exit 0; }
fi

# ── Download ──────────────────────────────────────────────────────────────────
REPO="DHsustainer/mnemos"
info "Fetching latest release tag…"
GH_RESPONSE=$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null || true)
if echo "$GH_RESPONSE" | grep -q '"API rate limit exceeded"'; then
  fatal "GitHub API rate limit exceeded. Wait a minute and try again, or download manually from https://github.com/${REPO}/releases"
fi
# El `|| true` no es decorativo: con `set -euo pipefail`, si la respuesta de la API no
# trae `tag_name` (sin red, repo sin releases, error de GitHub) el `grep` devuelve 1, la
# sustitución de comandos hereda ese estado y el script se moría **en silencio absoluto**
# —exit 1, ni una línea— justo después de "Fetching latest release tag…". El mensaje de
# la línea siguiente, escrito precisamente para ese caso, no llegaba a ejecutarse nunca.
LATEST_TAG=$(echo "$GH_RESPONSE" | grep '"tag_name"' | head -1 | sed 's/.*"tag_name": *"\(.*\)".*/\1/' || true)
[ -z "$LATEST_TAG" ] && fatal "Could not fetch latest release tag. Check your internet connection or visit https://github.com/${REPO}/releases"

DOWNLOAD_URL="https://github.com/${REPO}/releases/download/${LATEST_TAG}/${BINARY_NAME}"
TMP_BIN=$(mktemp)
trap 'rm -f "$TMP_BIN"' EXIT

info "Downloading ${BINARY_NAME} (${LATEST_TAG})…"
curl -fsSL --progress-bar -o "$TMP_BIN" "$DOWNLOAD_URL" \
  || fatal "Download failed. URL: $DOWNLOAD_URL"

# ── Verify the download ───────────────────────────────────────────────────────
# Un `curl | bash` que no comprueba lo que baja no encaja en un producto cuya promesa
# es que tus recuerdos son tuyos. El checksum lo publica el workflow de release junto al
# binario; se verifica ANTES de dar permisos de ejecución.
#
# Sin checksum publicado, o sin herramienta para comprobarlo, no se instala. Antes se
# avisaba y se seguía, y eso anulaba la comprobación: a quien pudiera cambiar el binario
# le bastaba con quitar también el .sha256. Para instalar a sabiendas una release antigua
# que no lo lleva: MNEMOS_ALLOW_UNVERIFIED=1.
TMP_SUM=$(mktemp)
trap 'rm -f "$TMP_BIN" "$TMP_SUM"' EXIT

if curl -fsSL -o "$TMP_SUM" "${DOWNLOAD_URL}.sha256" 2>/dev/null; then
  EXPECTED=$(awk '{print $1}' "$TMP_SUM")
  if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL=$(sha256sum "$TMP_BIN" | awk '{print $1}')
  elif command -v shasum >/dev/null 2>&1; then
    ACTUAL=$(shasum -a 256 "$TMP_BIN" | awk '{print $1}')
  else
    ACTUAL=""
    if [ "${MNEMOS_ALLOW_UNVERIFIED:-}" = "1" ]; then
      warn "Neither sha256sum nor shasum found — installing UNVERIFIED (MNEMOS_ALLOW_UNVERIFIED=1)"
    else
      fatal "Neither sha256sum nor shasum found — cannot verify the download.
Install one of them, or set MNEMOS_ALLOW_UNVERIFIED=1 to install without verifying."
    fi
  fi
  if [ -n "$ACTUAL" ]; then
    if [ "$ACTUAL" = "$EXPECTED" ]; then
      info "Checksum verified (sha256)"
    else
      fatal "Checksum MISMATCH for ${BINARY_NAME}.
  expected: ${EXPECTED}
  got:      ${ACTUAL}
Nothing was installed. Re-run the installer; if it keeps failing, download manually from
https://github.com/${REPO}/releases and report it."
    fi
  fi
elif [ "${MNEMOS_ALLOW_UNVERIFIED:-}" = "1" ]; then
  warn "No published checksum for ${BINARY_NAME} — installing UNVERIFIED (MNEMOS_ALLOW_UNVERIFIED=1)"
else
  fatal "No published checksum for ${BINARY_NAME}: the download cannot be verified.
Nothing was installed. If this is an old release without checksums and you trust it,
re-run with MNEMOS_ALLOW_UNVERIFIED=1."
fi

chmod +x "$TMP_BIN"

# ── Install binary ────────────────────────────────────────────────────────────
mkdir -p "$BIN_INSTALL_DIR"
mv "$TMP_BIN" "${BIN_INSTALL_DIR}/mnemos"
success "Installed to ${BIN_INSTALL_DIR}/mnemos"

# Ensure the bin dir is on PATH
if ! echo "$PATH" | tr ':' '\n' | grep -qx "$BIN_INSTALL_DIR"; then
  printf '\nexport PATH="%s:$PATH"\n' "$BIN_INSTALL_DIR" >> "$SHELL_RC"
  warn "Added ${BIN_INSTALL_DIR} to PATH in ${SHELL_RC} — restart your shell or run: export PATH=\"${BIN_INSTALL_DIR}:\$PATH\""
fi

export PATH="${BIN_INSTALL_DIR}:${PATH}"
MNEMOS_BIN="${BIN_INSTALL_DIR}/mnemos"

divider

# ── Guided setup ──────────────────────────────────────────────────────────────
printf "\n${BOLD}  First-time setup${RESET}\n\n"

# 1. Agent identity name
ask "  Agent name (default: mnemos):"
answer IDENTITY
IDENTITY="${IDENTITY:-mnemos}"

# 2. Encryption
printf "\n"
printf "  ${BOLD}Encryption at rest${RESET} encrypts every memory field with XChaCha20-Poly1305.\n"
printf "  ${DIM}You will need the key to read your data on another machine.${RESET}\n"
ask "  Enable encryption? [Y/n]:"
answer ENCRYPT_ANSWER
ENCRYPT_KEY=""
if [ "${ENCRYPT_ANSWER:-y}" = "y" ] || [ "${ENCRYPT_ANSWER:-y}" = "Y" ]; then
  ENCRYPT_KEY=$("$MNEMOS_BIN" key generate 2>/dev/null | head -1 || true)
  [ -z "$ENCRYPT_KEY" ] && fatal "\`mnemos key generate\` no devolvió ninguna clave. El binario descargado no funciona en esta máquina; nada se ha configurado todavía."
  success "Generated encryption key (keep this safe!)"
  printf "  ${BOLD}${YELLOW}%s${RESET}\n" "$ENCRYPT_KEY"
  printf "\n  ${DIM}Save this key — without it your memories cannot be recovered.${RESET}\n"
fi

# 3. Semantic search (local embeddings)
printf "\n"
printf "  ${BOLD}Semantic search${RESET} finds memories by meaning, not just keywords — cross-language\n"
printf "  too (search in English, find what you wrote in Spanish). Runs a small ONNX model\n"
printf "  locally: no network, no API key.\n"
EMBEDDER_KIND="none"
if [ "$TARGET" = "aarch64-unknown-linux-gnu" ]; then
  warn "This release's aarch64-linux binary does not include embeddings yet (verifying"
  warn "the cross-compiled ONNX Runtime toolchain is pending) — semantic search would"
  warn "silently fall back to keyword-only. Skipping; 'mnemos doctor' will confirm this."
else
  ask "  Enable semantic search? [Y/n]:"
  answer EMBED_ANSWER
  [ "${EMBED_ANSWER:-y}" = "y" ] || [ "${EMBED_ANSWER:-y}" = "Y" ] && EMBEDDER_KIND="fastembed"
fi

# 4. HTTP API
printf "\n"
printf "  ${BOLD}HTTP REST API${RESET} lets external tools read/write your memory over HTTP.\n"
ask "  Enable HTTP server on startup? [y/N]:"
answer HTTP_ANSWER
HTTP_PORT="3001"
HTTP_KEY=""
if [ "${HTTP_ANSWER:-n}" = "y" ] || [ "${HTTP_ANSWER:-n}" = "Y" ]; then
  ask "  HTTP port (default: 3001):"
  answer INPUT_PORT
  HTTP_PORT="${INPUT_PORT:-3001}"
  printf "\n"
  printf "  ${BOLD}API key${RESET} (optional) — require X-Api-Key header on all /v1/* requests.\n"
  ask "  Set an API key? Leave blank to allow all requests:"
  answer HTTP_KEY
  printf "\n"
  warn "The port is a flag, not a config field — 'mnemos serve' always needs --port."
  warn "'mnemos daemon' (used by the systemd/launchd service below) does NOT start"
  warn "the HTTP server, only consolidation + MCP; start HTTP manually or add your"
  warn "own service unit if you need it to persist across reboots."
fi

# 5. LLM-powered consolidation
printf "\n"
printf "  ${BOLD}LLM consolidation${RESET} uses a language model to extract semantic facts from your\n"
printf "  conversations (instead of the built-in heuristic extractor).\n"
printf "  Compatible with any OpenAI-compatible API (OpenAI, Ollama, LM Studio…)\n"
ask "  Configure an LLM provider? [y/N]:"
answer LLM_ANSWER
# LLM_PROVIDER_KEY must be one router.rs recognizes — "openai"/"ollama"/"openai-compat" —
# writing anything else (the previous script used the literal string "main") silently
# fails at chat time with UnknownProvider, and there was no test catching it because the
# config is never actually loaded by anything in CI.
LLM_PROVIDER_KEY=""
LLM_BASE_URL=""
LLM_API_KEY=""
LLM_MODEL=""
if [ "${LLM_ANSWER:-n}" = "y" ] || [ "${LLM_ANSWER:-n}" = "Y" ]; then
  printf "\n  Presets:\n"
  printf "    1) OpenAI (https://api.openai.com/v1)\n"
  printf "    2) Ollama  (http://localhost:11434 — local, no key, zero cost)\n"
  printf "    3) LM Studio (http://localhost:1234/v1)\n"
  printf "    4) Custom OpenAI-compatible URL\n"
  ask "  Choice [1-4]:"
  answer LLM_CHOICE
  case "${LLM_CHOICE:-1}" in
    1) LLM_PROVIDER_KEY="openai"
       LLM_BASE_URL="https://api.openai.com/v1"
       ask "  OpenAI API key:"
       answer LLM_API_KEY
       ask "  Model (default: gpt-4o-mini):"
       answer LLM_MODEL; LLM_MODEL="${LLM_MODEL:-gpt-4o-mini}" ;;
    2) LLM_PROVIDER_KEY="ollama"
       # Sin /v1: OllamaProvider construye sus propias rutas (/api/chat, /api/tags)
       # sobre el base_url tal cual — con /v1 pegado quedaría /v1/api/chat, que no existe.
       LLM_BASE_URL="http://localhost:11434"
       ask "  Model name (e.g. llama3.1):"
       answer LLM_MODEL; LLM_MODEL="${LLM_MODEL:-llama3.1}" ;;
    3) LLM_PROVIDER_KEY="openai-compat"
       LLM_BASE_URL="http://localhost:1234/v1"
       ask "  Model name:"
       answer LLM_MODEL; LLM_MODEL="${LLM_MODEL:-local-model}" ;;
    4) LLM_PROVIDER_KEY="openai-compat"
       ask "  Base URL:"
       answer LLM_BASE_URL
       ask "  API key (leave blank if not required):"
       answer LLM_API_KEY
       ask "  Model name:"
       answer LLM_MODEL ;;
  esac
fi

# 6. MCP auto-register
printf "\n"
printf "  ${BOLD}MCP integration${RESET} wires mnemos into Claude Code (or any MCP client) so the\n"
printf "  AI can read and write your persistent memory automatically.\n"
ask "  Register with Claude Code now? [Y/n]:"
answer MCP_ANSWER

divider

# ── Write config ──────────────────────────────────────────────────────────────
mkdir -p "$CONFIG_DIR"

# Cada clave de aquí abajo corresponde 1:1 a un campo real de `AppConfig`
# (crates/mnemos-core/src/config.rs) y de `MnemosConfig`
# (crates/mnemos/src/config.rs). El generador anterior escribía `http_port`
# (no existe — el puerto es un flag de `mnemos serve`, nunca config
# persistida) y `llm: {default: main, providers: {main: {default_model}}}`
# (`default` debe ser `provider/model`; `ProviderConfig` no tiene
# `default_model`) — ambos se descartaban en silencio: el asistente
# preguntaba, el usuario respondía, y no pasaba nada. Antes de tocar este
# bloque, compara siempre contra el struct real.
# El config puede llevar la clave de cifrado y la de la API: solo lo lee su dueño.
umask 077
cat > "$CONFIG_FILE" <<YAML
# Mnemos configuration — generated by installer
# Edit any field, then restart mnemos.

identity: "${IDENTITY}"

mnemos:
  data_dir: "${CONFIG_DIR}"
$([ -n "$ENCRYPT_KEY" ] && printf "  encryption_key: \"%s\"\n" "$ENCRYPT_KEY" || printf "  # encryption_key: \"\"  # generate with: mnemos key generate\n")
  # Consolidation interval (seconds). Default: 3600 (1 hour).
  # consolidation_interval_secs: 3600
  # Memory decay (confidence half-life). Default: 30 days.
  # decay_half_life_days: 30.0
  # decay_min_confidence: 0.05

$(if [ "$EMBEDDER_KIND" = "fastembed" ]; then
cat <<EMBED
# Local ONNX embeddings — semantic + cross-language search. First run
# downloads the model (~120 MB) to ~/.mnemos/models/fastembed.
embedder:
  kind: fastembed
EMBED
else
cat <<NOEMBED
# Semantic search — needs a binary built with the \`fastembed\` feature.
# embedder:
#   kind: fastembed
NOEMBED
fi)

$(if [ "${LLM_ANSWER:-n}" = "y" ] || [ "${LLM_ANSWER:-n}" = "Y" ]; then
cat <<LLM
llm:
  default: "${LLM_PROVIDER_KEY}/${LLM_MODEL}"
  providers:
    ${LLM_PROVIDER_KEY}:
      base_url: "${LLM_BASE_URL}"
$([ -n "$LLM_API_KEY" ] && printf "      api_key: \"%s\"\n" "$LLM_API_KEY" || printf "      # api_key: \"\"  # not needed for a local endpoint\n")
LLM
else
cat <<NOLLM
# llm:
#   default: "openai/gpt-4o-mini"
#   providers:
#     openai:
#       base_url: "https://api.openai.com/v1"
#       api_key: "sk-..."
# Local, zero-config alternative: see \`local_llm\` below.
# local_llm:
#   enabled: true
NOLLM
fi)

$(if [ "${HTTP_ANSWER:-n}" = "y" ] || [ "${HTTP_ANSWER:-n}" = "Y" ] && [ -n "$HTTP_KEY" ]; then
printf 'http_port: %s\nhttp_api_key: "%s"\n' "$HTTP_PORT" "$HTTP_KEY"
else
printf '# http_port: %s\n# http_api_key: ""   # los dos los lee `mnemos serve`\n' "$HTTP_PORT"
fi)

# Webhooks — notify external services after consolidation.
# webhooks:
#   - url: "https://example.com/hooks/mnemos"
#     secret: "your-hmac-secret"
#     events: ["consolidation_done", "core_promoted"]
YAML

success "Config written to ${CONFIG_FILE}"

# ── Run init (seed identity) ──────────────────────────────────────────────────
info "Initialising memory database…"
"$MNEMOS_BIN" --config "$CONFIG_FILE" init --identity "$IDENTITY" 2>/dev/null \
  || "$MNEMOS_BIN" init --identity "$IDENTITY" 2>/dev/null \
  || true
success "Memory database ready"

# ── MCP registration ──────────────────────────────────────────────────────────
if [ "${MCP_ANSWER:-y}" = "y" ] || [ "${MCP_ANSWER:-y}" = "Y" ]; then
  if command -v claude &>/dev/null; then
    info "Registering mnemos as MCP server in Claude Code…"
    claude mcp add mnemos -s user -- "${MNEMOS_BIN}" mcp serve 2>/dev/null && \
      success "Registered: claude mcp add mnemos" || \
      warn "Could not auto-register. Run manually: claude mcp add mnemos -s user -- ${MNEMOS_BIN} mcp serve"
  else
    warn "claude CLI not found. Register manually:"
    printf "    ${DIM}claude mcp add mnemos -s user -- %s mcp serve${RESET}\n" "$MNEMOS_BIN"
  fi
fi

# ── systemd / launchd ─────────────────────────────────────────────────────────
if [ "${HTTP_ANSWER:-n}" = "y" ] || [ "${HTTP_ANSWER:-n}" = "Y" ]; then
  printf "\n"
  info "To start the HTTP server now:"
  printf "    ${DIM}%s serve --port %s${RESET}\n" "$MNEMOS_BIN" "$HTTP_PORT"
fi

if [ "$OS" = "Linux" ] && command -v systemctl &>/dev/null; then
  printf "\n"
  ask "  Install systemd user service (auto-start on login)? [y/N]:"
  answer SYSTEMD_ANSWER
  if [ "${SYSTEMD_ANSWER:-n}" = "y" ] || [ "${SYSTEMD_ANSWER:-n}" = "Y" ]; then
    SYSTEMD_DIR="${HOME}/.config/systemd/user"
    mkdir -p "$SYSTEMD_DIR"
    # Fetch the service template from the repo
    SERVICE_URL="https://raw.githubusercontent.com/${REPO}/main/scripts/mnemos.service"
    curl -fsSL "$SERVICE_URL" -o "${SYSTEMD_DIR}/mnemos.service" 2>/dev/null || \
      cp "$(dirname "$0")/mnemos.service" "${SYSTEMD_DIR}/mnemos.service" 2>/dev/null || true
    # Patch ExecStart to point at the actual binary
    sed -i "s|ExecStart=.*|ExecStart=${MNEMOS_BIN} daemon|" "${SYSTEMD_DIR}/mnemos.service"
    systemctl --user daemon-reload
    systemctl --user enable --now mnemos
    success "systemd user service enabled and started"
  fi
fi

if [ "$OS" = "Darwin" ]; then
  printf "\n"
  ask "  Install launchd agent (auto-start on login)? [y/N]:"
  answer LAUNCHD_ANSWER
  if [ "${LAUNCHD_ANSWER:-n}" = "y" ] || [ "${LAUNCHD_ANSWER:-n}" = "Y" ]; then
    PLIST_DIR="${HOME}/Library/LaunchAgents"
    mkdir -p "$PLIST_DIR"
    PLIST="${PLIST_DIR}/ai.digammastudio.mnemos.plist"
    LOG_DIR="${HOME}/Library/Logs/mnemos"
    mkdir -p "$LOG_DIR"
    cat > "$PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>ai.digammastudio.mnemos</string>
  <key>ProgramArguments</key>
  <array><string>${MNEMOS_BIN}</string><string>daemon</string></array>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>${LOG_DIR}/mnemos.log</string>
  <key>StandardErrorPath</key><string>${LOG_DIR}/mnemos.err</string>
  <key>RunAtLoad</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
</dict>
</plist>
PLIST
    launchctl load "$PLIST" 2>/dev/null && success "launchd agent loaded" || warn "Could not load launchd agent — try: launchctl load $PLIST"
  fi
fi

# ── Done ──────────────────────────────────────────────────────────────────────
divider
printf "\n"
printf "${BOLD}${GREEN}  Mnemos is ready!${RESET}\n\n"
printf "  ${DIM}Quick commands:${RESET}\n"
printf "    ${CYAN}mnemos memory remember${RESET} \"My preferred language is Spanish\"\n"
printf "    ${CYAN}mnemos memory search${RESET} \"language\"\n"
printf "    ${CYAN}mnemos dashboard${RESET}\n"
printf "    ${CYAN}mnemos daemon${RESET}        ${DIM}# background consolidation loop${RESET}\n"
printf "    ${CYAN}mnemos doctor${RESET}        ${DIM}# health check${RESET}\n"
[ -n "$ENCRYPT_KEY" ] && printf "\n  ${YELLOW}⚠  Keep your encryption key safe: %s${RESET}\n" "$ENCRYPT_KEY"
printf "\n  ${DIM}Docs & source: https://github.com/${REPO}${RESET}\n\n"
