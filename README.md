# Gnostor (Rust)

Autonomous AI partner with persistent 3-layer memory. Cargo workspace,
multi-provider LLM router with streaming, MCP client and server, Git-based
skills marketplace, file-watcher second brain, and a Tauri 2 desktop app.

## Estructura

```
gnostor-rs/
├── crates/
│   ├── mnemos/         # Memoria 3 capas: Hot + Warm + Cold + sessions; LanceDB + fastembed feature-gated
│   ├── llm-router/     # Anthropic, OpenAI, Google, Ollama, OpenAI-compat + SSE streaming
│   ├── mcp-client/     # JSON-RPC client con 3 transports: stdio / SSE / HTTP, multi-server
│   ├── skills/         # Loader SKILL.md + cliente del registry Git + SHA256
│   ├── agent-core/     # Loop con tool-use + token streaming en iteración final + tool policy
│   ├── second-brain/   # File watcher + indexer incremental con hash
│   ├── voice/          # STT (Whisper-rs feature) + TTS (Piper CLI bridge)
│   └── gnostor-core/   # App facade + consolidador + Mnemos MCP server (tools+resources+prompts)
├── cli/                # `gnostor` CLI (chat, memory, skills, sessions, mnemos serve, doctor, backup, daemon)
├── app-tauri/          # Desktop app: Tauri 2 + React + Tailwind + updater plugin
│   ├── icons/          # Bundle icons (32, 128, 128@2x, .ico, .icns)
│   ├── SIGNING.md      # Code-signing + auto-update guide
│   └── ui/             # Frontend (markdown + syntax highlighting + paginación)
├── scripts/install-system-deps.sh   # one-shot apt/brew install para Tauri
├── .github/workflows/  # CI matrix (linux/mac/win) + release pipeline
└── skills-registry/    # Sample registry con 3 skills + index.json
```

## Build

### CLI + core

```bash
cargo build --release --workspace
./target/release/gnostor --help
```

### Desktop app

Hay un script que instala todas las dependencias del sistema en un solo paso:

```bash
./scripts/install-system-deps.sh             # base (Tauri)
WITH_LANCE=1 ./scripts/install-system-deps.sh   # + protoc para LanceDB
```

Luego:

```bash
cd app-tauri/ui && npm install && cd ..
cargo tauri dev      # desarrollo
cargo tauri build    # bundle (.deb/.AppImage/.dmg/.msi según OS)
```

### Búsqueda semántica (LanceDB + embeddings)

Dos backends de embeddings disponibles, ambos `feature-gated`:

```bash
# Local ONNX (fastembed-rs, descarga modelo BGE-Small en primera ejecución):
cargo build --release --features mnemos/fastembed,mnemos/lance

# OpenAI-compatible (Voyage, Cohere, etc.):
cargo build --release --features mnemos/http-embeddings,mnemos/lance
```

Y en `~/.gnostor/config.yaml`:

```yaml
embedder:
  kind: fastembed
# o:
embedder:
  kind: http
  url: https://api.openai.com/v1/embeddings
  model: text-embedding-3-small
  api_key_env: OPENAI_API_KEY
  dim: 1536
```

Cuando hay embedder + lance activos, `Mnemos.upsert_fact` y `Mnemos.put_core`
escriben automáticamente embeddings, y `build_system_prompt` mezcla resultados
keyword + semánticos antes de cada turno.

### Code signing + auto-update

Ver [`app-tauri/SIGNING.md`](app-tauri/SIGNING.md) para configurar firma de
bundles y el endpoint del updater.

## Quick start

```bash
# 1) Configura
gnostor init           # crea ~/.gnostor/config.yaml y siembra SOUL.md/USER.md si existen
$EDITOR ~/.gnostor/config.yaml   # añade default model + provider API keys

# 2) Verifica
gnostor doctor         # config, providers, DB, second-brain roots

# 3) Habla
gnostor chat                                     # REPL con streaming
gnostor ask "¿Qué sabes de mí?"                  # one-shot
gnostor ask --no-stream "Hola"                   # respuesta completa en una sola línea

# 4) Memoria
gnostor memory recent --session default --limit 50
gnostor memory facts
gnostor memory core
gnostor memory search "Rust"
gnostor memory remember -c preferences -i 0.9 "uses Linux"

# 5) Skills
gnostor skills sync                              # baja el registry
gnostor skills search legal
gnostor skills install legal/contract-review
gnostor skills use --session work coding/rust-reviewer
gnostor skills active --session work
gnostor skills drop --session work coding/rust-reviewer

# 6) Sessions
gnostor sessions list
gnostor sessions set work --label "main project"
gnostor sessions delete journal-2025

# 7) Background daemon: consolidación periódica + second-brain watcher
gnostor daemon

# 8) Mnemos como servidor MCP (otros agentes leen/escriben tu memoria)
gnostor mnemos serve   # JSON-RPC sobre stdio

# 9) Mantenimiento
gnostor consolidate    # one-shot Hot → Warm
gnostor backup         # copia mnemos.db a ~/.gnostor/backups/
```

### `~/.gnostor/config.yaml`

```yaml
identity: gnostor

llm:
  default: anthropic/claude-opus-4-7
  fallback: openai/gpt-4o
  providers:
    anthropic:
      api_key_env: ANTHROPIC_API_KEY
    openai:
      api_key_env: OPENAI_API_KEY
    google:
      api_key_env: GOOGLE_API_KEY
    ollama:
      base_url: http://localhost:11434

mcp_servers:
  filesystem:
    command: npx
    args: ["-y", "@modelcontextprotocol/server-filesystem", "/home/you/Sites"]
    enabled: true

second_brain_roots:
  - /home/you/Documents
  - /home/you/Sites

skills_registry: https://github.com/gnostor/skills-registry

mnemos:
  data_dir: /home/you/.gnostor/mnemos
  hot_ttl_days: 7
  embedding_dim: 384
  consolidation_interval_secs: 3600
  consolidation_batch: 200
  max_tool_output_chars: 12000
```

## Capas de memoria (Mnemos-rs)

| Capa  | Storage                           | TTL    | Contenido                          |
|-------|-----------------------------------|--------|------------------------------------|
| Hot   | SQLite (`episodes`)               | 7 días | Episodios crudos de conversación   |
| Warm  | SQLite (`facts`) + LanceDB opc.   | ∞      | Hechos semánticos consolidados     |
| Cold  | SQLite + LanceDB opc.             | ∞      | Identidad, perfil, memoria central |

El consolidador (`mnemos::consolidator::Consolidator`) hace Hot → Warm vía un
`Synthesizer` intercambiable (heurístico por defecto, LLM-based recomendado).
La búsqueda RAG sobre Warm y Cold corre por keywords (LIKE) y se activa
automáticamente antes de cada turno del agente.

## Pipeline del agente

```
build_system_prompt:
  identity (Cold)
  + user_profile (Cold)
  + active skills bodies (per-session)
  + RAG: top facts (Warm) + top core memories (Cold) keyword-matched
  + session label

build_messages:
  últimos N episodios Hot

LLM call (streaming SSE) → si hay tool_use → invoca MCP → ToolResult → repite
Tool outputs se truncan a `max_tool_output_chars` antes de volver al LLM.
Episodios se persisten a Hot. Consolidación corre en background.
```

## Stack

| Pieza              | Tecnología                              |
|--------------------|-----------------------------------------|
| Lenguaje core      | Rust 1.80+                              |
| Async runtime      | tokio                                   |
| SQL                | sqlx (SQLite)                           |
| Vector store       | LanceDB (feature flag `lance`)          |
| Streaming SSE      | eventsource-stream                      |
| HTTP               | reqwest + rustls                        |
| GUI                | Tauri 2 + React + Tailwind              |
| Git                | git2 (libgit2 vendored)                 |
| File watching      | notify                                  |
| Logging            | tracing + tracing-appender (daily roll) |

## Estado

| Componente        | Estado |
|-------------------|--------|
| mnemos            | ✅ 3 capas + sessions + keyword + semantic search (LanceDB feature) + consolidador + Embedder trait (Hash / fastembed / HTTP) + paginación |
| llm-router        | ✅ 5 providers + SSE streaming + fallback chain |
| mcp-client        | ✅ 3 transports (stdio / SSE / HTTP) + tools/resources/prompts + multi-server |
| mnemos-mcp-server | ✅ 8 tools + 5 resources (`mnemos://identity`, `mnemos://core`, `mnemos://facts`, `mnemos://user/profile`, sesiones) + 2 prompts (recall, daily_summary) |
| skills            | ✅ Loader + Git registry + SHA256 + install / uninstall / activate per session |
| agent-core        | ✅ Tool-use loop con **token-level streaming en iteración final** + RAG (keyword + semántico) + skill activation + tool truncation + ToolPolicy (AllowAll / AllowList) |
| second-brain      | ✅ Watcher + indexer hash-based, auto-spawn en boot, escribe embeddings si está habilitado |
| voice             | ✅ Scaffold: Whisper-rs feature `whisper` (STT) + Piper CLI bridge (TTS) |
| gnostor-core      | ✅ App boot + consolidador background + Mnemos MCP server + identity bootstrap + Embedder loader + ToolPolicy loader |
| CLI               | ✅ chat (stream) / ask / memory / skills / sessions / mnemos serve / init / consolidate / daemon / doctor / backup |
| Tauri backend     | ✅ IPC commands paged + updater plugin + streaming events |
| Tauri frontend    | ✅ Chat con **markdown + syntax highlighting** + token streaming + paginación + Settings/Sessions/Skills |
| Icons + bundle    | ✅ 32/128/128@2x/.ico/.icns + signing config + updater config |
| CI/CD             | ✅ `.github/workflows/ci.yml` (build/test/clippy/fmt en linux/mac/win) + `release.yml` con signing secrets |
| Tests             | ✅ 24 tests (mnemos × 8, agent-core × 5, llm-router × 2, skills × 4, mcp-client × 1 round-trip stdio, gnostor-core × 4 MCP server E2E) |
| Logging           | ✅ tracing + stderr + archivo rotado diario en ~/.gnostor/logs |
| Backup            | ✅ `gnostor backup` copia mnemos.db |
| Install script    | ✅ `scripts/install-system-deps.sh` (apt/brew/Windows) |
| Signing guide     | ✅ `app-tauri/SIGNING.md` (Tauri updater + macOS notarization + Windows Authenticode) |

## Skills incluidas en el sample registry

```
skills-registry/
├── index.json
└── skills/
    ├── example/hello-world      — greeter demo
    ├── coding/rust-reviewer     — Rust code review
    └── life/daily-journal       — daily reflective journaling
```

Para correrlo local sin GitHub: `skills_registry: file:///ruta/al/repo` en
`config.yaml` y `gnostor skills sync` (necesita libgit2 para clonar — git2 ya
viene vendored).

## Próximos pasos (opcionales)

- Captura de pantalla / OCR opcional
- Token streaming dentro del tool-use loop además de en la iteración final
- Embedding-on-demand UI (botón "re-embed all") para reindexar Warm/Cold
- Tauri `WebSocket` MCP transport (hoy solo stdio + SSE + HTTP)
- ARM Linux build target en CI
