# Mnemos

**A universal, persistent second-brain memory engine for AI agents.**
Motor de memoria persistente y multilingüe — adoptable por cualquier agente, asistente o
persona, de una Raspberry Pi a un servidor. Fiel, robusto, local-first.

> Rust · SQLite · MCP · embeddings locales multilingües · un solo binario

---

## Qué es

Los agentes de IA olvidan todo cuando termina la sesión. **Mnemos les da un cerebro**: una
memoria persistente de **3 capas inspiradas en la cognición** (Hot / Warm / Cold) con un
*sintetizador* que consolida lo importante con el tiempo, expuesta a cualquier agente vía
**MCP** (Model Context Protocol).

No es otro agente ni otro RAG sobre documentos. Es **memoria experiencial**: lo que el
agente vivió y aprendió, que evoluciona, se consolida y se olvida con intención.

### Principios

- **Universal y sin restricciones** — sirve igual a un estudiante, un dev, un médico, un
  escritor o un niño. El motor es **agnóstico de dominio**; cualquier especialización va como
  capa opcional, nunca cableada en el núcleo.
- **Corre en cualquier máquina** — un solo binario estático, SQLite, embeddings locales.
  De una Raspberry Pi a un servidor. Degrada con elegancia: sin modelo → keyword; sin red → local.
- **Fiel** — un archivo SQLite ACID, procedencia por memoria, nada se pierde en silencio.
- **Multilingüe** — el mismo significado en distintos idiomas se recupera junto (ES↔EN verificado).
- **Adaptable** — storage y embeddings detrás de traits intercambiables.

La guía de diseño completa (Arquitectura Norte, principios de un second brain, fases) está en
**[`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md)**.

## Capas de memoria

| Capa  | Storage                 | TTL    | Contenido                          |
|-------|-------------------------|--------|------------------------------------|
| Hot   | SQLite (`episodes`)     | ~7 días | Episodios crudos de conversación   |
| Warm  | SQLite (`facts`) + vec  | ∞      | Hechos semánticos consolidados     |
| Cold  | SQLite + vec            | ∞      | Identidad, perfil, memoria central |

El **consolidador** promueve Hot→Warm→Cold vía un `Synthesizer` intercambiable. La búsqueda
combina **keyword (FTS)** + **semántica (embeddings)**, degradando a keyword cuando no hay vectores.

## Instalación rápida

```bash
curl -fsSL https://raw.githubusercontent.com/DHsustainer/mnemos/main/scripts/install.sh | bash
```

El instalador detecta la plataforma, descarga el binario adecuado y guía la configuración inicial
(identidad, cifrado, proveedor LLM, clave HTTP, integración Claude Code, servicio de sistema).

## Estado

| Pieza | Estado |
|-------|--------|
| Motor 3 capas (Hot/Warm/Cold) + sessions, SQLite | ✅ funciona |
| Consolidador Hot→Warm (synthesizer intercambiable) | ✅ funciona |
| Servidor MCP (stdio JSON-RPC, 27 tools) | ✅ funciona |
| Búsqueda keyword (FTS) | ✅ funciona |
| **Embeddings multilingües** (`paraphrase-multilingual-MiniLM-L12-v2`, 384-dim) | ✅ verificado (ES↔EN) |
| **Búsqueda semántica** (KNN coseno en SQLite, sin extensiones) | ✅ funciona |
| Búsqueda híbrida RRF (keyword + semántica fusionados) | ✅ funciona |
| Cifrado en reposo (XChaCha20-Poly1305, campo a campo) | ✅ funciona |
| Consolidador LLM (Hot→Warm, por sesión, chunking, dedup) | ✅ funciona |
| Promoción automática Warm→Cold (confianza ≥ 0.85) | ✅ funciona |
| Decay de confianza (half-life configurable, poda automática) | ✅ funciona |
| Grafo de conocimiento y notas (brain layer, 8 tools) | ✅ funciona |
| API HTTP REST (axum 0.7, auth, rate-limit, CORS, trazas) | ✅ funciona |
| Git-sync (export/import vía git, idempotente) | ✅ funciona |
| Webhooks outbound (consolidation_done / core_promoted, HMAC) | ✅ funciona |
| Dashboard TUI (ratatui, auto-refresh, 3 capas en vivo) | ✅ funciona |
| `mnemos reindex` (re-embedd al cambiar modelo) | ✅ funciona |
| Binarios ARM Linux (aarch64, Raspberry Pi) | ✅ en releases |
| Graceful shutdown (SIGTERM + Ctrl-C en serve y daemon) | ✅ funciona |
| `mnemos brain` CLI (notes + tasks + connect + graph) | ✅ funciona |
| HTTP `/v1/tasks` + graph routes (connect/backlinks/graph) | ✅ funciona |
| `mnemos compact` (VACUUM SQLite) | ✅ funciona |
| `mnemos restore` (restaura desde backup) | ✅ funciona |
| Servicio de sistema (systemd user service / launchd plist) | ✅ en scripts/ |
| Instalador guiado (`curl \| bash`) | ✅ en scripts/ |

> La búsqueda semántica se activa cuando hay un embedder configurado (p. ej. `fastembed`):
> los embeddings se guardan como BLOB en el mismo SQLite y la búsqueda hace KNN coseno por
> fuerza bruta — sin LanceDB, sin extensión, sin FFI; portable hasta una Raspberry Pi. Si no
> hay embedder, degrada a keyword (FTS). Ver [`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md) Fase 2.

## Build

Prerequisitos (una vez):

```bash
brew install protobuf openssl@3        # o el equivalente apt/dnf
```

Compilar el motor con embeddings locales:

```bash
export PROTOC=$(brew --prefix)/bin/protoc
export OPENSSL_DIR=$(brew --prefix openssl@3)
export PKG_CONFIG_PATH=$OPENSSL_DIR/lib/pkgconfig

cargo build --release -p mnemos-cli --features mnemos-core/fastembed
# binario: target/release/mnemos
```

Modos de embeddings (feature-gated, degradación elegante):

- `fastembed` — ONNX local, multilingüe, sin red ni API key (descarga el modelo en 1er uso).
- `http-embeddings` — endpoint OpenAI-compatible (OpenAI, Voyage, etc.).
- *(sin feature)* — fallback determinista; la búsqueda funciona por keyword.

## Uso

```bash
BIN=target/release/mnemos

# Estado
$BIN doctor

# Memoria
$BIN memory remember -c preferences -i 0.9 "usa Linux y prefiere Rust"
$BIN memory core
$BIN memory search "rust"
$BIN memory recent --session default --limit 50
$BIN memory decay --dry-run        # previsualiza la depuración por tiempo

# Grafo de conocimiento (brain layer)
$BIN brain note add "Arquitectura" "El sistema usa 3 capas: Hot/Warm/Cold"
$BIN brain note list
$BIN brain note show <id>
$BIN brain note update <id> --title "Nueva Arquitectura"
$BIN brain task add "Implementar cifrado" --priority 2
$BIN brain task list --status pending
$BIN brain task done <id>
$BIN brain connect <from-id> <to-id> --relation "depende_de"
$BIN brain graph <id>

# Mantenimiento
$BIN consolidate     # one-shot Hot → Warm
$BIN reindex         # re-embedd al cambiar el modelo de embeddings
$BIN backup          # copia la DB
$BIN restore <path>  # restaura desde backup
$BIN compact         # VACUUM SQLite (libera espacio)

# Servidor HTTP REST (alternativa al MCP)
$BIN serve --port 3001

# Dashboard interactivo
$BIN dashboard

# Servidor MCP (otros agentes leen/escriben tu memoria)
$BIN mcp serve       # JSON-RPC sobre stdio
```

### Conectar a un agente (ej. Claude Code)

```bash
claude mcp add mnemos -s user -- /ruta/a/target/release/mnemos mcp serve
```

Cualquier cliente MCP (Claude Code, Hermes, etc.) puede entonces leer y escribir tu memoria
persistente y compartida.

## Stack

| Pieza | Tecnología |
|-------|-----------|
| Lenguaje | Rust 1.80+ |
| Async | tokio |
| SQL | sqlx (SQLite) |
| Embeddings | fastembed (ONNX local) · HTTP (OpenAI-compat) |
| Vector store | SQLite (BLOB) + KNN coseno brute-force en Rust |
| Protocolo | MCP (stdio JSON-RPC) |

## Licencia

Apache-2.0 · Daniel Andrés Herrera Rodríguez (DHSustainer)
