# Mnemos

**Motor de memoria persistente y universal para agentes de IA.**

> Un solo binario · Rust · SQLite · MCP · embeddings locales multilingües · local-first

[![CI](https://github.com/DHsustainer/mnemos/actions/workflows/ci.yml/badge.svg)](https://github.com/DHsustainer/mnemos/actions/workflows/ci.yml)
[![Release](https://github.com/DHsustainer/mnemos/actions/workflows/release.yml/badge.svg)](https://github.com/DHsustainer/mnemos/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

---

Los agentes de IA olvidan todo cuando termina la sesión. **Mnemos les da un cerebro**: memoria persistente de 3 capas inspiradas en la cognición humana (Hot / Warm / Cold), expuesta a cualquier agente vía **MCP** (Model Context Protocol) o **HTTP REST**.

No es otro RAG ni otro vector store. Es **memoria experiencial**: lo que el agente vivió y aprendió, que evoluciona, se consolida y se olvida con intención.

---

## Índice

- [Instalación rápida](#instalación-rápida)
- [Instalación manual](#instalación-manual)
- [Configuración inicial](#configuración-inicial)
- [Integración con agentes](#integración-con-agentes)
- [Uso CLI](#uso-cli)
- [API HTTP REST](#api-http-rest)
- [Build desde fuente](#build-desde-fuente)
- [Arquitectura](#arquitectura)
- [Estado del proyecto](#estado-del-proyecto)
- [Licencia](#licencia)

---

## Instalación rápida

```bash
curl -fsSL https://mnemos.danielherrera.pro/install | bash
```

El instalador:
- Detecta tu plataforma (Linux x86_64/ARM64, macOS Intel/Apple Silicon)
- Descarga el binario precompilado desde GitHub Releases
- Guía la configuración inicial (identidad, cifrado, proveedor LLM, clave HTTP)
- Registra Mnemos como servidor MCP en Claude Code (opcional)
- Instala el servicio de sistema (systemd en Linux, launchd en macOS)

> **Plataformas soportadas:** Linux x86\_64, Linux aarch64 (Raspberry Pi), macOS arm64 (Apple Silicon), macOS x86\_64, Windows x86\_64

---

## Instalación manual

Si prefieres no usar el script, descarga el binario directamente:

```bash
# Linux x86_64
curl -L https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-x86_64-unknown-linux-gnu \
  -o ~/.local/bin/mnemos && chmod +x ~/.local/bin/mnemos

# Linux ARM64 (Raspberry Pi)
curl -L https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-aarch64-unknown-linux-gnu \
  -o ~/.local/bin/mnemos && chmod +x ~/.local/bin/mnemos

# macOS Apple Silicon
curl -L https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-aarch64-apple-darwin \
  -o ~/.local/bin/mnemos && chmod +x ~/.local/bin/mnemos

# macOS Intel
curl -L https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-x86_64-apple-darwin \
  -o ~/.local/bin/mnemos && chmod +x ~/.local/bin/mnemos
```

En Windows (PowerShell) — el `curl | bash` de arriba es solo para Linux y macOS:

```powershell
$url = "https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-x86_64-pc-windows-msvc.exe"
Invoke-WebRequest $url -OutFile "$env:LOCALAPPDATA\Programs\mnemos.exe"
```

Cada binario se publica con su `.sha256` al lado. Comprobarlo antes de ejecutarlo es
la diferencia entre confiar en GitHub y confiar en tu red — el instalador lo hace solo:

```bash
curl -LO https://github.com/DHsustainer/mnemos/releases/latest/download/mnemos-x86_64-unknown-linux-gnu.sha256
sha256sum -c mnemos-x86_64-unknown-linux-gnu.sha256
```

Verifica la instalación:

```bash
mnemos doctor
```

---

## Configuración inicial

### Configuración guiada (recomendado)

El instalador `curl | bash` incluye una configuración guiada interactiva. Si instalaste manualmente, ejecuta:

```bash
mnemos init
```

Esto genera un archivo de configuración anotado en `~/.mnemos/config.yaml`. **No pisa
uno que ya exista**: si lo hay, lo dice y no lo toca. Para regenerar la plantilla a
sabiendas —perdiendo lo que hubiera dentro, clave de cifrado incluida— `mnemos init
--force`.

### Configuración manual

Edita `~/.mnemos/config.yaml`. Cada clave de aquí abajo es un campo real de
`AppConfig`/`MnemosConfig` (`crates/mnemos-core/src/config.rs`,
`crates/mnemos/src/config.rs`) — este bloque llevaba tiempo desincronizado
del esquema real (rutas, formas de `identity`/`llm`/`http` inventadas) y
copiarlo tal cual **desactivaba el cifrado en silencio**. Si dudas, la
fuente de verdad es el propio `mnemos init`, que genera el mismo esquema
con comentarios inline.

```yaml
identity: "Mi Asistente"          # string simple, no un objeto

mnemos:
  # data_dir: ~/.mnemos/mnemos    # SQLite + caché de embeddings (default ya es este)
  #                                # ojo: YAML no expande "~" — si lo escribes tú,
  #                                # pon la ruta absoluta ($HOME/...), no el símbolo
  # encryption_key: ""            # 64 hex chars — genera con: mnemos key generate
  #                                # (o exporta MNEMOS_KEY, tiene prioridad sobre esto)
  # consolidation_interval_secs: 3600   # cada cuánto consolida Hot → Warm (default: 1h)
  # decay_half_life_days: 30.0          # vida media de la confianza de un fact
  # decay_min_confidence: 0.0           # por debajo de esto pasa a la historia (0 = nunca)
  # consolidation_max_attempts: 5       # intentos antes de apartar un episodio ilegible
  # decay_review_threshold: 0.3         # por debajo de esto, se marca needs_review

# Búsqueda semántica multilingüe (ONNX local, sin red). Necesita un binario
# compilado con la feature `fastembed` — los releases oficiales la llevan
# salvo aarch64-linux por ahora; `mnemos doctor` te lo confirma.
embedder:
  kind: fastembed

# Proveedor LLM en la nube (opcional) — para consolidación y `mnemos ask`.
# `default` es "proveedor/modelo"; el nombre del proveedor tiene que ser uno
# de los que reconoce el router: openai | anthropic | google (o gemini) |
# ollama | openai-compat | local.
# llm:
#   default: "openai/gpt-4o-mini"
#   providers:
#     openai:
#       base_url: "https://api.openai.com/v1"
#       api_key_env: OPENAI_API_KEY    # o `api_key: "sk-..."` literal

# Todo en local, cero APIs externas — ver la sección de abajo.
# local_llm:
#   enabled: true

# Servidor HTTP REST (`mnemos serve --port 3001`). El puerto es un flag de
# `serve`, no config; aquí solo vive la clave de acceso.
# http_port: 3001                  # también lo usa el interruptor de la app de escritorio
# http_api_key: ""                 # vacío = sin autenticación (o exporta MNEMOS_HTTP_KEY)
# http_rate_limit_rpm: 60          # requests por minuto por clave (omite = sin límite)
# http_autostart: false            # app de escritorio: encender el servidor al abrir
```

### Variables de entorno

Solo estas se leen; cualquier otra en un `.env` o similar no hace nada.

| Variable | Descripción |
|---|---|
| `MNEMOS_KEY` | Clave de cifrado (64 hex chars) — tiene prioridad sobre `encryption_key` del config |
| `MNEMOS_HTTP_KEY` | Clave del servidor HTTP — alternativa a `http_api_key` en el config |
| `MNEMOS_EMBED_SOCKET` | Ruta del socket del embedder compartido (default: `~/.mnemos/run/embed.sock`) |
| `FASTEMBED_CACHE_DIR` | Dónde cachear el modelo ONNX descargado (default: `~/.mnemos/models/fastembed`) |
| `MNEMOS_MCP_PROFILE` | Perfil de herramientas MCP expuestas (`full` las expone todas; ver `docs/`) |
| `MNEMOS_MCP_TOOLS` | Lista explícita de tools MCP (separadas por coma), sustituye al perfil |

`api_key_env` en un proveedor LLM (p. ej. `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`) no es un
nombre fijo que Mnemos busque solo: es el nombre que **tú** eliges en el config, y Mnemos
lee esa variable porque se lo dijiste.

Genera una clave de cifrado segura:

```bash
mnemos key generate
# Guarda la clave en tu gestor de contraseñas y expórtala:
export MNEMOS_KEY="<clave generada>"
```

### Todo en local — sin ninguna API externa

Mnemos ya guardaba tus datos en local (SQLite en tu disco, embeddings ONNX en tu CPU,
cifrado con tu clave). Lo único que seguía saliendo a la nube era el LLM que **destila**
episodios en hechos durante la consolidación. Con `local_llm` deja de hacerlo:

```yaml
local_llm:
  enabled: true
```

Con eso Mnemos busca un motor OpenAI-compatible ya corriendo en tu máquina y se engancha
al que responda:

| Motor | Puerto que se prueba |
|---|---|
| llama.cpp (`llama-server`) | 8080 |
| colibrì (`coli serve`) | 8000 |
| vLLM | 8001 |
| Ollama | 11434 |
| LM Studio | 1234 |

No hace falta declarar nada más: el proveedor `local` se registra solo con la URL
encontrada, y el consolidador pregunta al motor **qué modelo tiene cargado** en vez de
adivinar un nombre. Verifícalo con `mnemos doctor`:

```
llm local:     http://127.0.0.1:11434/v1 (ollama) ✓
```

Si prefieres que sea Mnemos quien levante el motor, dale el binario:

```yaml
local_llm:
  enabled: true
  command: "llama-server"
  args: ["-m", "/modelos/qwen3-8b.gguf", "--port", "8080"]
  base_url: "http://127.0.0.1:8080/v1"
```

**Mnemos nunca mata un motor que no arrancó él.** Si ya estaba corriendo se engancha y lo
deja en paz al salir; solo se lleva consigo el proceso que lanzó.

Y si no hay motor, no pasa nada: la consolidación cae al sintetizador heurístico, que no
llama a nadie. Mnemos deja de destilar con un LLM, pero **no deja de recordar** — leer,
buscar y escribir memorias nunca ha necesitado un modelo.

---

## Integración con agentes

### Claude Code (MCP)

```bash
# Registra Mnemos como servidor MCP para el usuario actual
claude mcp add mnemos -s user -- mnemos mcp serve
```

Tras reiniciar Claude Code, el asistente tendrá acceso a 22 herramientas MCP —el
perfil `standard` por defecto; `MNEMOS_MCP_PROFILE=full` expone las 29, incluidas
las de administración poco frecuentes (`memory_consolidate`, `memory_prune`,
`memory_export`/`import`, perfil de usuario). Ver `MNEMOS_MCP_PROFILE` y
`MNEMOS_MCP_TOOLS` en la tabla de variables de entorno de arriba.

| Herramienta | Descripción |
|---|---|
| `mnemos_remember` | Guarda un episodio o hecho |
| `memory_recall` | Recupera hechos por búsqueda híbrida, registrando uso |
| `memory_recall_core` | Igual que `memory_recall` sobre la memoria central |
| `mnemos_recent` | Episodios recientes de una sesión |
| `mnemos_search` | Búsqueda híbrida sobre hechos + memoria central a la vez |
| `mnemos_core` | Consulta la memoria central (Cold layer) |
| `mnemos_facts` | Lista hechos consolidados |
| `mnemos_identity` | Obtiene la identidad del agente |
| `memory_learn` | Aprende un hecho directamente |
| `memory_forget` | Elimina un hecho (y su lápida, para que no vuelva al sincronizar) |
| `memory_stats` | Conteos: facts, core, episodios, notas, vectores |
| `memory_health` | Degradaciones activas que el store puede diagnosticar por sí solo (cifrado, vectores rancios) |
| `brain_create_note` / `brain_update_note` | Crea o edita una nota en el grafo de conocimiento |
| `brain_create_task` / `brain_list_tasks` | Crea o lista tareas (con filtro por estado) |
| `brain_search` | Busca en notas del grafo |
| `brain_connect` / `brain_backlinks` / `brain_graph` | Conecta dos notas, lista quién enlaza a una, o trae su ego-grafo |
| ... | (22 en el perfil `standard`, 29 en `full`) |

### Cualquier otro cliente de IA — `mnemos mcp install`

Mnemos habla MCP estándar, así que cualquier cliente puede usarlo. Lo que cambia
entre clientes es *dónde* y *con qué forma* guardan la lista de servidores, y eso
lo resuelve el CLI: escribe la entrada de Mnemos en el config del cliente
fusionándola con lo que ya hubiera (nunca reescribe el fichero desde cero).

```bash
mnemos mcp clients                 # qué clientes detecta esta máquina y cuáles ya están conectados
mnemos mcp install cursor          # escribe la entrada en ~/.cursor/mcp.json
mnemos mcp install codex           # sección [mcp_servers.mnemos] en ~/.codex/config.toml
mnemos mcp uninstall cursor        # la quita
mnemos mcp snippet zed             # solo enseña el fragmento, sin tocar nada
```

| Cliente | id | Fichero que edita |
|---|---|---|
| Claude Code | `claude-code` | `~/.claude.json` (ámbito usuario) |
| Claude Desktop | `claude-desktop` | `claude_desktop_config.json` |
| Cursor | `cursor` | `~/.cursor/mcp.json` |
| Windsurf | `windsurf` | `~/.codeium/windsurf/mcp_config.json` |
| Gemini CLI | `gemini` | `~/.gemini/settings.json` |
| Codex CLI | `codex` | `~/.codex/config.toml` |
| OpenCode | `opencode` | `~/.config/opencode/opencode.json` |
| VS Code (Copilot agente) | `vscode` | `mcp.json` de usuario |
| Zed | `zed` | `~/.config/zed/settings.json` |
| Cualquier otro | `generic` | te imprime el JSON `mcpServers` para pegarlo |

La app de escritorio tiene lo mismo en el panel **Conectar**, con un botón por
cliente y el estado de cada uno.

### Clientes remotos: ChatGPT, claude.ai, Gemini, n8n… (MCP por HTTP)

Los clientes que no pueden lanzar un proceso en tu máquina se conectan por HTTP.
`mnemos serve` expone, además del REST, el transporte **Streamable HTTP** de MCP
en `/mcp` (sin sesiones ni SSE: cada `POST` lleva un mensaje JSON-RPC y vuelve
la respuesta en JSON).

```bash
mnemos serve --port 3001            # REST en /v1, MCP en /mcp
# con clave (recomendado si sales de localhost):
MNEMOS_HTTP_KEY=tu-clave mnemos serve
```

La clave se acepta como `Authorization: Bearer <clave>` o `X-Api-Key: <clave>`,
porque los conectores remotos solo saben mandar Bearer. Para que un servicio de
fuera llegue a tu máquina, pon un túnel delante (`cloudflared tunnel`,
`tailscale serve`) — Mnemos solo escucha en `127.0.0.1`.

```bash
# Un cliente local también puede ir por HTTP en vez de lanzar el proceso:
mnemos mcp install cursor --url http://127.0.0.1:3001/mcp --key tu-clave
```

En la app de escritorio, el mismo servidor se enciende con un interruptor en
**Conectar** (puerto, clave y arranque automático se guardan en el config:
`http_port`, `http_api_key`, `http_autostart`).

### API HTTP REST

Si prefieres HTTP en lugar de MCP, arranca el servidor:

```bash
mnemos serve --port 3001
# Con autenticación:
mnemos serve --port 3001 --api-key tu-clave-secreta
```

Y conecta cualquier cliente HTTP. Ver [sección API](#api-http-rest) para la referencia completa.

### Como daemon (servicio de sistema)

```bash
# Linux (systemd user service)
systemctl --user enable --now mnemos

# macOS (launchd)
launchctl load ~/Library/LaunchAgents/ai.digammastudio.mnemos.plist
```

El daemon ejecuta `mnemos daemon` en segundo plano con consolidación automática. Los archivos de servicio están en `scripts/`.

---

## Uso CLI

### `mnemos doctor`

Diagnóstico completo del sistema: base de datos, embeddings, cifrado, LLM, servicio de sistema.

```bash
mnemos doctor
```

### `mnemos memory` — Memoria episódica y semántica

```bash
# Guardar información
mnemos memory remember "uso Linux Mint y prefiero Rust para sistemas críticos"
mnemos memory remember -c preferences -i 0.95 "prefiero respuestas cortas y directas"
#   -c / --category    categoría del hecho (preferences, facts, identity, ...)
#   -i / --importance  importancia 0.0-1.0 (afecta la consolidación)

# Recuperar memoria
mnemos memory recall "lenguajes de programación"          # búsqueda semántica
mnemos memory recent --session default --limit 20         # episodios recientes
mnemos memory search "rust"                               # búsqueda híbrida
mnemos memory core                                        # memoria central (Cold layer)
mnemos memory facts                                       # hechos consolidados (Warm layer)

# Mantenimiento
mnemos memory decay --dry-run                             # previsualiza depuración por tiempo
mnemos memory decay                                       # aplica decay de confianza
mnemos memory forget <id>                                 # elimina un hecho por id
```

### `mnemos brain` — Grafo de conocimiento

#### Notas

```bash
mnemos brain note add "Título de la nota" "Contenido de la nota" --tags rust,sistemas
mnemos brain note list
mnemos brain note list --tag rust
mnemos brain note show <id>
mnemos brain note update <id> --title "Nuevo título" --content "Nuevo contenido"
mnemos brain note delete <id>
```

#### Tareas

```bash
mnemos brain task add "Implementar cifrado AES" --priority 1
mnemos brain task list
mnemos brain task list --status pending
mnemos brain task done <id>                               # marca como completada
mnemos brain task update <id> --status in-progress --priority 2
mnemos brain task delete <id>
```

#### Grafo de relaciones

```bash
# Conectar dos notas
mnemos brain connect <from-id> <to-id> --relation "depende_de"
mnemos brain connect <from-id> <to-id> --relation "implementa"

# Explorar el grafo
mnemos brain backlinks <id>                               # notas que apuntan a <id>
mnemos brain graph <id>                                   # ego-grafo: raíz + vecinos + aristas
mnemos brain disconnect <edge-id>                         # elimina una arista por id
```

### `mnemos serve` — Servidor HTTP REST

```bash
mnemos serve                                              # 127.0.0.1:3001
mnemos serve --host 0.0.0.0 --port 8080
mnemos serve --api-key mi-clave-secreta
mnemos serve --rate-limit 120                             # 120 requests/minuto
```

El servidor HTTP incluye consolidación automática en segundo plano, CORS, rate limiting y trazas estructuradas.

### `mnemos daemon` — Servidor MCP + consolidación en segundo plano

```bash
mnemos daemon
```

Expone el servidor MCP por stdio y ejecuta el consolidador en background. Diseñado para ser gestionado por systemd/launchd.

### `mnemos mcp serve` — Servidor MCP puro

```bash
mnemos mcp serve                                          # JSON-RPC sobre stdio
```

Para integración directa con clientes MCP (Claude Code, etc.).

### `mnemos consolidate` — Consolidación manual

```bash
mnemos consolidate                                        # Hot → Warm → Cold en una pasada
```

Útil para consolidar inmediatamente sin esperar el ciclo automático.

### `mnemos reindex` — Re-embedd al cambiar modelo

```bash
mnemos reindex
```

Recalcula los embeddings de todos los hechos y memorias core con el modelo actual. Necesario tras cambiar la configuración de embeddings.

### `mnemos backup` y `mnemos restore`

```bash
mnemos backup                                             # copia la DB a ~/.local/share/mnemos/backups/
mnemos backup --output /ruta/backup.db                   # destino personalizado

mnemos restore /ruta/backup.db                            # restaura con confirmación
```

### `mnemos compact`

```bash
mnemos compact                                            # VACUUM SQLite (libera espacio en disco)
```

### `mnemos dashboard`

```bash
mnemos dashboard                                          # TUI interactivo, auto-refresh cada 5s
```

Vista en tiempo real de las 3 capas de memoria (episodios recientes, hechos, memoria core).

### `mnemos sync` — Sincronización git

```bash
mnemos sync init                                          # inicializa repo git en data_dir
mnemos sync push                                          # exporta y hace push
mnemos sync pull                                          # hace pull e importa
mnemos sync status                                        # estado del repo
```

### `mnemos sessions` y `mnemos skills`

```bash
mnemos sessions list                                      # sesiones activas
mnemos sessions new mi-proyecto                           # crea sesión con nombre
mnemos sessions end                                       # termina la sesión actual

mnemos skills list                                        # skills disponibles
mnemos skills activate razonamiento-critico               # activa un skill en la sesión
```

---

## API HTTP REST

Base URL: `http://localhost:3001`

Autenticación (si `api_key` está configurado): header `x-api-key: <clave>`.

### Health

```http
GET /health
```

```json
{ "status": "ok", "version": "0.1.0" }
```

No requiere autenticación.

### Stats

```http
GET /v1/stats
```

```json
{
  "facts": 42,
  "core_memories": 7,
  "episodes": 156,
  "notes": 23,
  "tasks": 8
}
```

### Hechos (Warm layer)

```http
GET    /v1/facts                  # lista todos los hechos
POST   /v1/facts                  # crea un hecho
DELETE /v1/facts/:id              # elimina un hecho
```

**Crear hecho:**

```bash
curl -X POST http://localhost:3001/v1/facts \
  -H "Content-Type: application/json" \
  -d '{ "subject": "Alice", "predicate": "works_with", "object": "Rust", "confidence": 0.9 }'
```

### Búsqueda

```http
GET /v1/search?q=rust&k=5
```

```json
{
  "facts": [...],
  "core": [...],
  "notes": [...]
}
```

Parámetros:
- `q` — texto de búsqueda (obligatorio)
- `k` — número de resultados por capa (default: 5)

### Episodios (Hot layer)

```http
GET  /v1/episodes                 # lista episodios recientes
POST /v1/episodes                 # registra un episodio
```

```bash
curl -X POST http://localhost:3001/v1/episodes \
  -H "Content-Type: application/json" \
  -d '{ "content": "El usuario prefiere Rust", "session_id": "default", "importance": 0.8 }'
```

### Memoria core (Cold layer)

```http
GET /v1/core
```

### Notas del grafo

```http
GET    /v1/notes                  # lista notas
POST   /v1/notes                  # crea nota
GET    /v1/notes/:id              # obtiene nota por id
PUT    /v1/notes/:id              # actualiza nota
DELETE /v1/notes/:id              # elimina nota

POST   /v1/notes/:id/connect      # conecta nota a otra
GET    /v1/notes/:id/backlinks    # backlinks de una nota
GET    /v1/notes/:id/graph        # ego-grafo de una nota
```

**Conectar notas:**

```bash
curl -X POST http://localhost:3001/v1/notes/nota-a-id/connect \
  -H "Content-Type: application/json" \
  -d '{ "to_id": "nota-b-id", "relation": "implementa" }'
```

**Respuesta del grafo:**

```json
{
  "root": { "id": "...", "title": "Nota A", "content": "...", "tags": [] },
  "nodes": [{ "id": "...", "title": "Nota B", ... }],
  "edges": [{ "id": "...", "from_id": "...", "to_id": "...", "relation": "implementa" }]
}
```

### Aristas del grafo

```http
DELETE /v1/edges/:id              # elimina una arista por id
```

### Tareas

```http
GET    /v1/tasks                  # lista tareas (query: ?status=pending)
POST   /v1/tasks                  # crea tarea
GET    /v1/tasks/:id              # obtiene tarea por id
PUT    /v1/tasks/:id              # actualiza tarea
DELETE /v1/tasks/:id              # elimina tarea
```

**Crear tarea:**

```bash
curl -X POST http://localhost:3001/v1/tasks \
  -H "Content-Type: application/json" \
  -d '{ "title": "Revisar PR de cifrado", "priority": 1 }'
```

**Actualizar estado:**

```bash
curl -X PUT http://localhost:3001/v1/tasks/<id> \
  -H "Content-Type: application/json" \
  -d '{ "status": "done" }'
```

### Consolidación bajo demanda

```http
POST /v1/consolidate
```

```json
{
  "episodes_processed": 12,
  "facts_created": 4,
  "episodes_purged": 8,
  "cores_promoted": 1
}
```

### Export / Import

```http
GET  /v1/export                   # exporta toda la memoria como JSON
POST /v1/import                   # importa desde JSON exportado
```

```bash
# Backup completo
curl http://localhost:3001/v1/export > backup.json

# Restaurar en otra instancia
curl -X POST http://localhost:3001/v1/import \
  -H "Content-Type: application/json" \
  -d @backup.json
```

---

## Build desde fuente

### Prerequisitos

```bash
# macOS
brew install protobuf openssl@3

# Ubuntu / Debian
sudo apt-get install -y protobuf-compiler libssl-dev pkg-config

# Fedora / RHEL
sudo dnf install -y protobuf-devel openssl-devel pkg-config
```

### Compilar

```bash
git clone https://github.com/DHsustainer/mnemos.git
cd mnemos

# Sin embeddings locales (solo keyword search)
cargo build --release -p mnemos-cli

# Con embeddings locales ONNX (multilingüe, recomendado)
cargo build --release -p mnemos-cli --features mnemos-core/fastembed

# El binario queda en:
./target/release/mnemos
```

### Modos de embeddings

| Feature | Backend | Red requerida | API key |
|---|---|---|---|
| *(ninguna)* | Determinista (keyword-only) | No | No |
| `fastembed` | ONNX local (`paraphrase-multilingual-MiniLM-L12-v2`) | Solo primer uso | No |
| `http-embeddings` | Endpoint OpenAI-compatible | Sí | Sí |

#### Embedder compartido

El modelo ONNX ocupa ~1.1 GB residentes **por proceso**: ONNX Runtime copia los pesos
a su propia arena en lugar de mapear el fichero, así que no se comparte ni una página.
Como cada cliente MCP arranca su propio `mnemos`, cargarlo en todos hacía que la RAM
creciera con el número de sesiones abiertas.

`mnemos daemon` publica su embedder en un socket Unix y el resto de procesos lo piden
prestado:

```
~/.mnemos/run/embed.sock        # override: MNEMOS_EMBED_SOCKET
```

| | Sin daemon | Con daemon |
|---|---|---|
| RSS de un cliente | ~1.1 GB | ~30 MB |
| Arranque | ~1.8 s | ~0.03 s |

Si no hay daemon escuchando, cada proceso carga su propio modelo como antes — no se
rompe nada, solo vuelve a costar el gigabyte. El cliente rechaza la conexión si el
daemon sirve un modelo distinto del esperado: vectores de modelos distintos no son
comparables y mezclarlos degradaría la búsqueda en silencio.

### Tests

```bash
cargo test                        # todos los tests (49: 31 mnemos-cli + 18 mnemos-core)
cargo test -p mnemos-core         # solo tests de HTTP y API
cargo test -p mnemos              # solo tests del motor de memoria
```

### Cross-compilación (ARM Linux)

```bash
cargo install cross
cross build -p mnemos-cli --release --target aarch64-unknown-linux-gnu
```

---

## Arquitectura

### Las 3 capas de memoria

```
┌─────────────────────────────────────────────────────────┐
│  HOT  — Episodios crudos (SQLite, TTL ~7 días)          │
│         Cada conversación/interacción registrada aquí   │
└──────────────────────┬──────────────────────────────────┘
                       │ Consolidador (heurístico o LLM)
                       ▼
┌─────────────────────────────────────────────────────────┐
│  WARM — Hechos semánticos (SQLite + embeddings)          │
│         "Alice prefiere Rust", confianza 0.9            │
└──────────────────────┬──────────────────────────────────┘
                       │ Promoción (confianza ≥ 0.85)
                       ▼
┌─────────────────────────────────────────────────────────┐
│  COLD — Identidad y memoria central (SQLite + vec)      │
│         Perfil estable del usuario, skills, contexto    │
└─────────────────────────────────────────────────────────┘
```

### Búsqueda híbrida (RRF)

La búsqueda combina dos señales con Reciprocal Rank Fusion:
- **FTS keyword** — SQLite FTS5, sin dependencias
- **KNN coseno** — embeddings ONNX en SQLite como BLOB, búsqueda brute-force en Rust

Si no hay embedder configurado, degrada a keyword puro. Sin LanceDB, sin extensiones, sin FFI.

### Grafo de conocimiento (Brain layer)

Notas, aristas tipadas y tareas en SQLite. Búsqueda semántica de notas. Ego-grafo (raíz + vecinos + aristas). Backlinks. Completamente local.

### Stack

| Componente | Tecnología |
|---|---|
| Lenguaje | Rust 1.80+ |
| Async | tokio |
| SQL | sqlx (SQLite) |
| HTTP server | axum 0.7 |
| Middleware | tower-http (CORS, rate-limit, trazas) |
| Embeddings | fastembed (ONNX) · HTTP (OpenAI-compat) |
| Cifrado | XChaCha20-Poly1305 (RustCrypto) |
| Protocolo | MCP stdio JSON-RPC |
| TUI | ratatui |
| CLI | clap 4 |

---

## Estado del proyecto

| Pieza | Estado |
|---|---|
| Motor 3 capas (Hot/Warm/Cold) + sessions | ✅ |
| 29 herramientas MCP (stdio JSON-RPC), 22 por defecto | ✅ |
| Consolidador heurístico Hot→Warm→Cold | ✅ |
| Consolidador LLM (por sesión, chunking, dedup) | ✅ |
| Búsqueda keyword FTS5 | ✅ |
| Embeddings multilingües (`paraphrase-multilingual-MiniLM-L12-v2`) | ✅ |
| Búsqueda semántica KNN coseno (sin extensiones) | ✅ |
| Búsqueda híbrida RRF (keyword + semántica) | ✅ |
| Cifrado en reposo (XChaCha20-Poly1305, campo a campo) | ✅ |
| Promoción automática Warm→Cold (confianza ≥ 0.85) | ✅ |
| Decay de confianza (half-life configurable) | ✅ |
| Grafo de conocimiento (brain layer, notas/aristas/tareas) | ✅ |
| API HTTP REST (axum 0.7, auth, rate-limit, CORS, trazas) | ✅ |
| Endpoints: tasks CRUD + graph (connect/backlinks/graph) | ✅ |
| `/v1/search` incluye notas del grafo | ✅ |
| `/v1/consolidate` on-demand | ✅ |
| Git-sync (export/import vía git) | ✅ |
| Webhooks outbound (HMAC-SHA256, consolidation\_done / core\_promoted) | ✅ |
| Dashboard TUI (ratatui, auto-refresh, 3 capas) | ✅ |
| `mnemos reindex` (re-embedd al cambiar modelo) | ✅ |
| `mnemos compact` (VACUUM SQLite) | ✅ |
| `mnemos restore` (restaura desde backup con confirmación) | ✅ |
| `mnemos brain` CLI completo (notes, tasks, connect, graph, disconnect) | ✅ |
| Graceful shutdown (SIGTERM + Ctrl-C en serve y daemon) | ✅ |
| `mnemos doctor` con estado del servicio (systemd/launchd) | ✅ |
| `mnemos serve` con consolidador en background | ✅ |
| MCP por HTTP (`POST /mcp`, Streamable HTTP, Bearer) para clientes remotos | ✅ |
| `mnemos mcp install <cliente>` — 9 clientes + snippet genérico | ✅ |
| App de escritorio: panel Conectar (clientes + servidor HTTP en proceso) | ✅ |
| `mnemos init` (genera config anotado) | ✅ |
| Binarios ARM Linux (aarch64, Raspberry Pi) via `cross` | ✅ |
| Servicio de sistema (systemd user service / launchd plist) | ✅ |
| Instalador guiado (`curl \| bash`) | ✅ |

> **Búsqueda semántica:** se activa con `--features mnemos-core/fastembed`. Sin esa feature, degrada a keyword FTS5.
> Los embeddings se almacenan como BLOB en SQLite — sin extensiones, sin dependencias externas, portables hasta Raspberry Pi.

---

## Principios de diseño

- **Universal** — sin dominio hardcodeado. Funciona igual para un dev, un médico, un escritor o un niño.
- **Local-first** — un binario estático, un archivo SQLite. Sin cloud requerido.
- **Degrada con elegancia** — sin modelo LLM → consolidación heurística; sin embedder → keyword FTS; sin red → todo local.
- **Fiel** — SQLite ACID. Nada se pierde en silencio. Procedencia por memoria.
- **Multilingüe** — el mismo concepto en ES/EN se recupera junto (verificado con MiniLM-L12).
- **Adaptable** — storage y embeddings detrás de traits. Intercambia sin tocar el núcleo.

La guía de diseño completa (Arquitectura Norte, principios, fases del roadmap) está en [`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md).

---

## Licencia

Apache-2.0 · [Daniel Andrés Herrera Rodríguez](https://github.com/DHsustainer)
