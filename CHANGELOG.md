# Changelog

All notable changes to Mnemos are documented here.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

---

## [Unreleased]

### Fixed — consumo de recursos
Medido en una instalación real (12 CPUs, 5 sesiones MCP abiertas).
- **Vectores huérfanos.** `WarmStore::upsert` devolvía un id nuevo aunque el conflicto
  conservara el de la fila existente, y cada reescritura de un fact insertaba otro
  vector. Eran 17 051 de 19 164 (89 %); la base pasó de 405 MB a 52 MB. Ahora devuelve
  el id guardado (`RETURNING`) y al abrir el almacén se podan los huérfanos que queden.
- **La búsqueda semántica cargaba la colección entera** (texto y payload incluidos) para
  quedarse con k resultados. Ahora puntúa leyendo solo `id, embedding, norm` y trae el
  texto de los k ganadores. El payload ya no duplica el `object` del fact.
- **El segundo cerebro reindexaba todo en cada arranque**: los hashes vivían solo en RAM.
  Ahora compara con lo guardado. Arranque del daemon: de 20 min de CPU a 9 s.
- **Embeddings a 128 tokens** (`max_seq_length` con el que se entrenó el modelo; fastembed
  usaba 512) y **4 hilos de ONNX Runtime** en vez de uno por CPU (`MNEMOS_EMBED_THREADS`
  lo cambia). Reembeber 3 435 textos: de 1 870 s de CPU a 173 s, y de 210 s a 45 s de reloj.
  Recall@5 de los evals reales sin cambios.
- `reindex` se cortaba en los primeros 1 000 facts y 1 000 cores.
- **Sintetizador local:** Qwen3 en Ollama gastaba `max_tokens` razonando y el JSON llegaba
  cortado; los episodios se reintentaban cada hora. Se manda `reasoning_effort: "none"`
  (solo a modelos `local/`) y `max_tokens` sube a 2048.
- La unit de systemd corre con `Nice=10` y E/S de baja prioridad.
- **El daemon suelta el modelo de embeddings cuando no se usa** (`IdleEmbedder`): tras
  2 min sin peticiones (`MNEMOS_EMBED_IDLE_SECS`, `0` = nunca) lo libera y lo recarga en
  la siguiente (~1.5 s). En reposo el daemon pasa de 1.15 GB a 72 MB.
- **El LLM local se descarga de la GPU al terminar cada ciclo de consolidación.** Ollama
  lo dejaba residente 5 min (5.6 GB de VRAM con `qwen3:8b`) y su API `/v1` ignora
  `keep_alive`; `LlmProvider::release` usa la nativa. Tras el ciclo: 42 MiB de VRAM.
- **Embedder por defecto en int8** (`Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8`,
  mismo repo y tokenizer): 655 MB en vez de 1 059 y 2.5 ms por embedding en vez de 4.3,
  con el mismo recall en los evals reales. Daemon con el modelo cargado: de 1.15 GB a
  786 MB. El daemon re-embebe solo los vectores de otro modelo al arrancar.
- Los embeddings se calculan de uno en uno: con int8, el vector de un texto dependía de
  qué otros textos iban en el mismo lote.
- **Fuera fastembed; `ort` y `tokenizers` directos.** La sesión se carga desde fichero
  (≈128 MB frente a ≈345 MB desde búfer), sin arena, con los hilos fijados por la API y no
  por afinidad de CPU. Vectores idénticos bit a bit a los anteriores: no hay que reindexar.
- **Tokenizer Unigram compacto** (`mnemos::unigram`): el vocabulario de 250 002 piezas
  en un FST en vez del trie de `tokenizers`, que ocupaba 281 MB. Tokeniza exactamente
  igual (`tests/unigram_parity.rs`, comprobado sobre 3 512 textos reales).
- Resultado: modelo cargado en 151 MB (de 1 059 al empezar) y en 0.4 s; daemon con el
  modelo, 218 MB; en reposo, ~72 MB. El daemon lo suelta tras 2 min sin uso.
- **El sintetizador pide salida con JSON Schema** (`response_format`) al motor local.
  Contra 18 fragmentos de episodios reales, `qwen3:8b` devolvía JSON inválido en 6 (esos
  episodios se reintentaban cada hora); con esquema, 18/18 y casi el doble de facts. Se
  comparó con `qwen3:4b`, `qwen3:1.7b` y `llama3.2:3b`: con esquema todos dan JSON válido,
  pero sus facts son peores (1.7b y llama inservibles; 4b más efímeros y más lento, 132 s
  frente a 100 s), así que `qwen3:8b` sigue siendo el modelo recomendado.

### Security
- El redactor no reconocía claves con prefijo propio pegadas sueltas (`xxx_` + 32+
  caracteres), flags de CLI (`--api-key X`, `--api-secret X`, `--token X`) ni frases como
  «la clave de producción es X». Los tres llegaban a la memoria —los modelos locales
  llegaron a extraerlos como facts—. Reglas nuevas, con sus casos negativos.
- Más formas que se colaban: claves JSON con comilla de cierre (`"clave": "…"`), nombres
  compuestos (`ZonaPago_Password`, `KNOWLEDGE_DB_PASSWORD`), Markdown
  (`**Contraseña:** \`…\``), y el valor tras `--api-key`/`--api-secret`/`--token`
  aunque no «parezca» una credencial (una API key de 15 letras sin dígitos pasaba).
- **`secure_delete`**: SQLite dejaba en el fichero los bytes de lo redactado u olvidado
  (páginas libres y huecos de páginas vivas). Ahora se sobrescriben con ceros; el test
  `lo_redactado_no_queda_en_el_fichero` falla sin ello.
- `second_brain_ignore` acepta rutas (con `/`, admite `~/`) además de nombres, para dejar
  fuera un documento de credenciales concreto sin excluir todos los que se llamen igual.

---

## [0.2.0] — 2026-09-07

> Primera release **publicada**. La sección `[0.1.0]` de más abajo describe un
> estado real del código, pero nunca se tagueó ni llegó a GitHub Releases: hasta
> hoy el `curl | bash` del README no podía instalar nada porque no existía ningún
> binario que descargar.

### Added
- `scripts/install-test.sh` + job `installer` en CI: el instalador se prueba como
  se usa, por un pipe y sin terminal, sin tocar la red.
- Tests para `crates/second-brain`, que no tenía ninguno pese a leer ficheros del
  disco del usuario y escribirlos en la memoria (7), y para `mnemos init` sobre el
  binario real (4) y la resolución de la clave de cifrado (5).
- **MCP over HTTP.** `mnemos serve` now speaks the MCP Streamable HTTP transport on
  `POST /mcp` (stateless: one JSON-RPC message or batch per request, notifications
  get `202`, `GET` is `405`, `DELETE` is `204`). Same `dispatch` as stdio, so there
  is one tool surface. This is what lets clients that cannot spawn a local process
  — ChatGPT connectors, claude.ai, Gemini, n8n, an editor on another machine — use
  Mnemos as memory. `Authorization: Bearer <key>` is now accepted everywhere
  alongside `X-Api-Key`, because remote connectors only know how to send Bearer.
- `mnemos mcp clients | install | uninstall | snippet` — wire Mnemos into an AI
  client's own config with one command (Claude Code, Claude Desktop, Cursor,
  Windsurf, Gemini CLI, Codex CLI, OpenCode, VS Code, Zed, or `generic`). Merges
  into the existing file instead of rewriting it, refuses to touch a file it cannot
  parse, and can point a client at a remote `--url … --key …` instead of a local
  process. Module `mnemos_core::mcp_clients`, unit-tested against temp dirs.
- Desktop: **Conectar** pane — every known client with its detected/connected
  state and a Conectar/Actualizar/Quitar button, a "Proceso local / Por HTTP"
  switch, the generic snippet, and an **Acceso remoto** section that starts the
  HTTP server (REST + MCP) inside the app: port, API key (with generator),
  autostart, and copyable `/mcp` and `/v1` URLs. New config keys `http_port` and
  `http_autostart`; the server re-attaches to the new store after a config save.
- Desktop: `npm run dev:mock` renders the whole UI in a normal browser against a
  fake backend (`ui/src/mock`), so a screen can be looked at without building
  the 60 MB binary. Used to review every pane visually.
- Desktop: Ctrl/⌘+1…7 switch panes; the sidebar shows the number on hover.
- **LICENSE.** El repo declaraba `Apache-2.0` en `Cargo.toml` y el README
  enlazaba al archivo, pero el archivo no existía.
- CI corre los tests que ya existían y nadie ejecutaba: los 26 de vitest de la UI
  (el job solo hacía `tsc` + `build`) y los 9 de `app-tauri` (excluido del
  workspace, así que `cargo test --workspace` no lo tocaba y el bundle solo se
  construía en `workflow_dispatch`).
- CI corre los **evals con el embedder real** en un job propio
  (`--features fastembed` + `MNEMOS_EVAL_REAL=1`, con el modelo cacheado).
  `embeddings_eval`, `eval_real_embedder` y `embed_ipc_real` están tras
  `#![cfg(feature = "fastembed")]`, así que en el pipeline compilaban a **cero
  tests**: la alineación cross-lingüe ES↔EN y la igualdad bit a bit de los
  vectores por IPC —las dos cosas que sostienen la promesa "multilingüe
  verificado"— no las comprobaba ningún pipeline. Son 7 tests que ahora sí corren.

### Changed
- Desktop: Memoria, Sesiones, Skills and Chat rebuilt on the shared design system
  (PaneHeader, SegmentedControl, Badge, Button, Loader/Empty/Error states) and in
  the same language as the rest of the app. No more native `prompt()` for
  renaming (a Dialog), no `confirm()` for deleting (two-step button), memory
  meters and badges in the layer colours, an auto-growing chat box, tool calls as
  chips with their status, per-turn errors shown in place. Sessions validate ids
  before creating.
- `mnemos serve --port` is optional and falls back to `http_port` from config.
- Recall evals are now a regression gate, not a printout. `recall_eval` measures
  recall@1/@3/@5 for keyword-only vs hybrid over the same corpus and pins floors, so a
  drop fails the build — the previous `assert!(avg > 0.3)` let a 100%→40% regression pass
  green. Verified by injecting a real regression (dropping the semantic list from the RRF
  fusion takes hybrid@5 from 89% to 75% and fails). Also pins the FTS degradation: with no
  embedder, hybrid search returns exactly the keyword ranking. Note recorded in
  `semantic_pool_covers_whole_corpus`: with a hash embedder the hybrid's edge on this
  corpus is an artefact of the candidate pool covering all 20 facts, not semantics —
  real semantic quality is measured in `eval_real_embedder` (cross-lingual 62% → 100%).
- Shared embedder over IPC — `mnemos daemon` now publishes its ONNX embedder on a
  Unix socket (`~/.mnemos/run/embed.sock`, override with `MNEMOS_EMBED_SOCKET`) and
  every other process borrows it instead of loading its own copy. The model costs
  ~1.1 GB of *private* resident memory per process, so with one MCP server per
  client the old behaviour made RAM scale with the number of open sessions
  (5 processes ≈ 5.4 GB). A client now starts in ~30 MB and ~0.03 s instead of
  ~1.1 GB and ~1.8 s. Falls back to loading locally when no daemon is listening,
  and refuses to connect if the daemon serves a different model, since vectors
  from different models are not comparable.
- MCP tool-exposure profiles to cut per-turn token cost: `MNEMOS_MCP_PROFILE` =
  `core` (10 tools) / `standard` (21, default) / `full` (all 28); or an explicit
  `MNEMOS_MCP_TOOLS` allowlist. Gated tools stay reachable over CLI/HTTP.
- `consolidation_model` config — route the background consolidator's LLM
  synthesizer to a local model (e.g. `ollama/llama3.1`) so consolidation never
  touches a paid API.
- `mnemos brain note add/list/show/update/delete` — full CLI for knowledge-graph notes
- `mnemos brain task add/list/done/update/delete` — full CLI for tasks
- `mnemos brain connect <from> <to>` — create directed edge between notes
- `mnemos brain backlinks <id>` — list notes that link to a given note
- `mnemos brain graph <id>` — ego-graph (root + neighbours + edges)
- `mnemos brain disconnect <id>` — delete a graph edge by id
- `mnemos compact` — VACUUM the SQLite database to reclaim disk space
- `mnemos restore <path>` — restore database from a backup with confirmation guard
- HTTP `GET /v1/tasks`, `POST /v1/tasks`, `GET/PUT/DELETE /v1/tasks/:id`
- HTTP `POST /v1/notes/:id/connect`, `GET /v1/notes/:id/backlinks`, `GET /v1/notes/:id/graph`
- HTTP `DELETE /v1/edges/:id`
- HTTP `POST /v1/consolidate` — on-demand consolidation trigger
- `/v1/search` now includes `notes` field alongside `facts` and `core`
- `mnemos serve` now spawns the background consolidator (previously daemon-only)
- Graceful shutdown: SIGTERM + Ctrl-C in both `mnemos serve` and `mnemos daemon`
- `mnemos doctor` shows systemd/launchd service status on Linux/macOS
- `scripts/install.sh` — `curl | bash` installer with guided first-time setup
- `scripts/mnemos.service` — systemd user service file
- `scripts/ai.digammastudio.mnemos.plist` — launchd agent for macOS
- Memory decay (`mnemos memory decay [--dry-run]`) with configurable half-life
- Webhook outbound notifications after consolidation (HMAC-SHA256 signed)
- TUI dashboard (`mnemos dashboard`) — ratatui, auto-refresh, 3-layer view
- `mnemos reindex` — re-embed facts + core with the current embedder model
- HTTP API hardening: rate limiting, CORS, per-request tracing (tower-http)
- ARM Linux binaries in CI (aarch64-linux via `cross`)
- `mnemos init` writes a fully annotated YAML config
- `local_llm` config + `llm-router::local_engine` — first-class local inference:
  discovers OpenAI-compatible engines on the usual ports (llama.cpp, colibrì, vLLM,
  Ollama, LM Studio), registers a `local` provider, and asks the engine which model
  it has loaded instead of guessing. Can optionally start and supervise the engine
  itself, with a hard rule of never killing what it did not start. With no engine
  running, consolidation falls back to the heuristic synthesizer — Mnemos stops
  distilling with an LLM but never stops remembering.
- Fact/core-memory provenance (`source_session`, `source_agent`, `trust_level`) now
  flows through search results, not just storage: `SemHit` carries it, reconstructed
  from the vector payload, so recall results can be attributed instead of trusted
  blindly.
- Confidence review cycle: `Fact.needs_review` + `decay_review_threshold` config.
  Confidence that decays below the threshold marks a fact for review instead of
  deleting it silently; `confirm_fact`/`reject_fact`/`facts_needing_review` close
  the loop, and the memory block injected into agent context shows a "pending
  review" section when any exist.
- `memory_health` MCP tool — the same degradation surface `mnemos doctor`/
  `GET /health` expose (missing embedder, unencrypted DB, stale vectors…), now
  reachable from any MCP client.
- Tombstones: deletions now survive `sync push`/`sync pull` — a `forget` on one
  machine used to silently resurrect on the next pull from another.
- `health.rs` — a single place that answers "what is Mnemos NOT doing right now,
  and why" (missing embedder, unencrypted DB, stale vectors…), surfaced by
  `mnemos doctor` and `GET /health`.
- Skills loader accepts the community Agent Skills frontmatter (`name` +
  `description`, no `id`/`version`) alongside our native schema — a `SKILL.md`
  dropped in from Claude Code or a registry like Gentleman-Skills now loads
  instead of failing with "missing field `id`".

### Added (desktop app)
- Shared UI design system: every colour is now an HSL token declared with
  `<alpha-value>` (surfaces, text, memory layers, roles), so Tailwind's opacity
  utilities work on the tokens instead of forcing arbitrary hex values — which is
  exactly how the panes had drifted out of alignment. On top of it, a set of
  primitives under `components/ui/` (button, card, dialog, select, switch, tabs,
  tooltip, scroll-area, segmented control, search field, empty/loading states,
  and shared layout pieces) replaces the per-pane markup. Layout rule: flat, not
  nested — no card inside a card, grouping by whitespace rather than dividers.
- Memory pane rebuilt: live stats bar (episodes/facts/core/notes/vectors),
  one-click consolidation with inline report, human-readable cards per layer
  (facts as subject–predicate–object with confidence/trust meters, core with
  category and importance, episodes with role and timestamps), two-step
  `forget` buttons, and hybrid search results ranked by RRF score.
- Settings: embedder toggle (off / fastembed local ONNX) in form mode.
- The desktop app now compiles with the `fastembed` feature — semantic search
  works in the GUI out of the box.
- New IPC commands: `forget_fact`, `forget_core`, `memory_stats`,
  `consolidate_now`; `search_memory` now returns the hybrid RRF ranking
  (was keyword-only, same bug as MCP's `mnemos_search`).
- Maintenance panel: decay (with dry-run), reindex, backup/restore (with the
  WAL-safe drop-pool → clean sidecars → copy → reboot sequencing a live SQLite
  pool needs, and rollback to the previous state if the copy fails), compact,
  sync init/push/pull/status, and encryption-key generation — everything the
  CLI's maintenance subcommands could already do, now reachable from the GUI.
- Boot-recovery screen: a failed `boot()` (wrong encryption key, malformed YAML,
  missing config) used to leave the whole app dead behind a disabled sidebar with
  no way out except a terminal. It now diagnoses the specific failure, lets you
  view and edit the raw config in place, and retries. Three new IPC commands —
  `config_path`, `read_raw_config`, `write_raw_config` — are written to work even
  when `boot` never succeeded.
- Active degradations are now visible in the GUI too, not only via
  `mnemos doctor`/`/health` — an indicator next to the boot status expands into
  what is degraded and why.
- Local LLM engine gets its own form in Settings (enable, base URL, command,
  args, startup timeout) instead of being invisible from the GUI.
- Cortex heat-map view: every Warm/Cold memory as a cell — color is the layer,
  brightness is LFRU usage heat, a white flash marks what the last recall just
  touched. Searching in the GUI now *is* a recall: it registers usage and makes
  the Cortex flash.
- Brain graph: an "isolate" toggle filters the canvas down to a selected note +
  its direct neighbors, instead of only dimming the rest — useful once a graph
  has enough nodes that dimming alone is still visual noise. The note-detail
  panel keeps showing all of that note's connections regardless of the toggle.
- ChatPane restores conversation history on session switch instead of starting
  blank every time.
- Basic accessibility pass on Cortex and BrainPane: modal dialogs are
  `role="dialog"` and close on Escape, icon-only buttons carry `aria-label`,
  hover-only controls also appear on keyboard focus (`focus-visible`), and the
  graph/heat-map canvases carry a text summary for screen readers.
- Raw errors from `invoke()` calls are translated to readable messages instead
  of leaking Rust `Debug` output into the UI ("app not booted" →
  "Mnemos todavía está arrancando…", etc.).
- `SettingsPane`'s config is now a real TypeScript interface instead of `any`;
  `SessionsPane`/`SkillsPane` show a loading state instead of a blank flash
  before data arrives; the orphaned `chat` IPC command (superseded by
  `chat_stream`) was removed.
- vitest + Testing Library set up for the desktop UI (none existed before), plus
  Rust unit tests for `app-tauri/src/lib.rs`'s pure logic (`require`,
  `resolve_sync_dir`, and the config read/write core, refactored to take an
  injectable path so tests never touch the real `~/.mnemos/config.yaml`).

### Changed
- `fastembed` now uses rustls instead of native-tls: no more `openssl-sys`,
  so builds need no `OPENSSL_DIR`/`libssl-dev` on any platform (protoc was
  never actually required).
- `mnemos_facts` MCP tool is now capped (`limit`, default 50) and accepts an
  optional `query` filter — no longer dumps every Warm fact into context.
- `memory_recall` / `memory_recall_core` outputs are budgeted (per-hit + total
  char caps) — recall is a cheap preview; full content stays in search tools.
- `mnemos_search` (MCP), `memory_recall`/`memory_recall_core` (MCP), and
  `/v1/search` (HTTP) now go through `recall_facts`/`recall_core` instead of
  calling hybrid search directly — every recall from any client surface now
  registers LFRU usage heat, the same telemetry `mnemos memory recall` already
  produced.
- Vector search: the L2 norm now travels with the vector instead of being
  recomputed on every query.
- `busy_timeout` on the SQLite pool is now explicit (10s) instead of relying on
  sqlx's undocumented 5s default — the actual mechanism that makes a second
  concurrent writer wait instead of failing instantly with "database is
  locked" now has a real concurrency test proving it, including two
  independent `Mnemos` pools open on the same file at once (see
  `crates/mnemos/tests/concurrency.rs`).

### Removed
- `crates/voice` — an orphaned crate with no callers anywhere in the workspace,
  only ever wired in as a workspace member.
- `lance.rs` and the `lance` feature (in `mnemos` and its pass-through in
  `mnemos-core`), plus the `lancedb`/`arrow-array`/`arrow-schema` workspace
  dependencies. The vector store moved to a brute-force SQLite implementation
  back on 2026-06-30 because `lancedb` didn't compile against the current
  rustc; `lance.rs` had stayed around as dead, feature-gated legacy code with
  no consumer in CI or in any documented build since.

### Fixed
- **`curl | bash` no podía instalar Mnemos.** Es la única instalación que documenta
  el README y nunca la había probado nadie: ejecutado por un pipe, la entrada
  estándar de bash *es el propio script*, así que cada `read` del asistente se comía
  la línea siguiente del instalador en vez de esperar al usuario. Con 19 preguntas,
  el config que salía era literalmente `identity: "IDENTITY="${IDENTITY:-mnemos}""`
  y sin la clave de cifrado que el instalador acababa de enseñar en pantalla. Ahora
  se pregunta por `/dev/tty`, y sin terminal (CI, Docker sin `-t`) cada respuesta
  cae a su valor por defecto, que es lo que hacía falta para una instalación
  desatendida. `scripts/install-test.sh` lo ejecuta como lo ejecuta un usuario —por
  un pipe, sin terminal, con `curl` y `mnemos` de mentira— y corre en CI.
- El instalador **moría en silencio absoluto** cuando no había release: `grep
  '"tag_name"'` devolvía 1, `set -euo pipefail` mataba el script, y el `fatal
  "Could not fetch latest release tag…"` de la línea siguiente —escrito exactamente
  para ese caso— no llegaba a ejecutarse. Exit 1 sin una sola línea de explicación.
- **`mnemos init` borraba la configuración recién escrita.** Partía de
  `AppConfig::default()`, ignorando la config cargada, y sobrescribía el fichero:
  el instalador escribía la clave de cifrado, el embedder y el proveedor de LLM, y
  el paso siguiente los borraba. El usuario guardaba una clave que no estaba en
  ninguna parte creyendo tener sus recuerdos cifrados. Como también se descartaba
  `data_dir`, la base se creaba en `~/.mnemos/mnemos` dijera lo que dijera el
  config. `init` ya no toca un fichero existente (`--force` para regenerarlo), y
  `--config` a una ruta nueva ya no aborta antes de poder crearla.
- `MNEMOS_KEY=` vacía impedía arrancar ("encryption key must be 64 hex chars, got
  0") en vez de significar "sin clave". Bastaba un perfil de shell o una unit de
  systemd. Vacío se trata como no puesto; los espacios alrededor de una clave válida
  se recortan.
- `second-brain` respetaba `max_file_bytes` solo en el escaneo inicial, no en
  `index_file` — que es por donde entra todo lo que llega por el watcher. Un fichero
  enorme guardado en una carpeta vigilada se leía entero a memoria. Y `allows()`
  distinguía mayúsculas, así que `NOTAS.MD` no se indexaba y `notas.md` sí.
- Release: una clave de updater ausente o malformada tumbaba el job entero y no se
  publicaba ningún bundle de escritorio. Sin clave utilizable se compila sin
  artefactos de updater y se avisa, en vez de no publicar nada.
- El servidor de mentira de los tests de `llm-router` contestaba sin leer la
  petición; en Windows eso manda un RST y el cliente ve un error de conexión en vez
  de la respuesta, con lo que `attaches_to_a_running_engine_without_spawning`
  fallaba solo allí.
- Desktop app built with plain `cargo build --release -p mnemos-tauri` shipped a binary
  pointing at `devUrl` (:5173) instead of the embedded `ui/dist`, so the window showed
  "Could not connect to localhost: Connection refused" unless a Vite dev server happened
  to be running. It compiles and launches either way, which is what makes it easy to miss.
  The desktop binary must be built with the Tauri CLI (`cd app-tauri && cargo tauri build
  --no-bundle`), which sets the environment that switches the codegen to production. Note
  `app-tauri` is a separate workspace, so `-p mnemos-tauri` from the repo root finds
  nothing. Documented in the roadmap, including how to tell which mode a binary is in.
- Recall eval harness measured against unreachable ground truth. The corpus collided
  `(mnemos, has)` three times on purpose to exercise dedup, but the eval cases expected
  all three "layer facts" to be retrievable — the upsert keeps only the last one, so two
  of the three targets did not exist in the store. The harness was scoring against rows
  it had itself deleted, which makes the historical "58% keyword recall" meaningless.
  The recall corpus now uses unique keys, dedup gets its own collision fixture, and
  `ground_truth_is_reachable` fails if any expected text is missing from the store.
  Real numbers on reachable ground truth: keyword 75%, hybrid 89% at k=5.
- `mnemos_search` (MCP) now actually returns the hybrid RRF ranking
  (semantic + keyword) its description promised — it was keyword-only.
  Output is ranked hits `{id, text, payload, score}` for facts and core,
  matching `/v1/search` and `memory_recall`.
- ONNX/fastembed flakiness root-caused and fixed: the model cache was
  `.fastembed_cache` **relative to the CWD**, so a binary launched by an MCP
  client (arbitrary cwd) would intermittently re-download or fail to load the
  model. Cache is now deterministic: `$FASTEMBED_CACHE_DIR` or
  `~/.mnemos/models/fastembed`.
- `mnemos doctor` now runs an embed smoke test (dimension + latency) so a
  broken ONNX runtime is caught before an MCP client suffers it.
- `mnemos init` wrote a config the binary could not load back
  (`MnemosConfig` required `hot_ttl_days`/`embedding_dim`/
  `consolidation_interval_secs` with no serde defaults). All fields now
  default; regression test parses the generated template.
- `vec_items` migration: DBs created before the `model_id` provenance column
  get it added in-place (previously `mnemos reindex` failed on every row).
- `mnemos brain task done <id>` now errors if the task id does not exist (was silent)
- `mcp_server.rs` split into `mod memory` + `mod brain` inline sub-modules
- `install.sh` now distinguishes GitHub API rate-limit from network failure
- `scripts/install.sh` never actually installed anything runnable: its
  target-triple mapping did not match any real release asset, and the config
  it wrote did not match `AppConfig`'s real schema (wrong paths, a fictional
  `http_port` field, an Ollama `base_url` with a spurious `/v1`). The README's
  manual-config example had the same drift. Both rewritten against the real
  schema and verified end-to-end — OpenAI, Ollama, and minimal-defaults — by
  checking `mnemos doctor` output.
- MCP tool count in docs and code comments was stale (README claimed 27,
  a code comment claimed 19, the real count was 20 before `memory_health`,
  22/29 after) — recounted from the actual `definitions()` bodies instead of
  trusted at face value, and fixed everywhere it was quoted.
- `app-tauri/tauri.conf.json`: `beforeDevCommand` was empty (the dev build
  never actually started the UI dev server), the updater public key was a
  placeholder, the CSP was `null` (no restriction at all), and the updater
  endpoint/homepage pointed at a repo that is not this one. All fixed;
  `bundle.createUpdaterArtifacts` was also missing, so no updater manifest
  was ever produced.
- `cargo fmt --check` fallaba en `main`, así que **CI estaba en rojo** y ningún
  otro job se leía. La causa: un `println!` de `mnemos mcp clients` que se pasaba
  de ancho hacía que rustfmt abandonara el brazo `Cmd::Mcp` entero (y con él,
  bloques de `http_server.rs`, `mcp_clients.rs` y `http_api.rs`).

---

## [0.1.0] — 2026-06

### Added
- 3-layer memory engine: Hot (episodes) / Warm (facts) / Cold (core + identity)
- 27 MCP tools exposed over stdio JSON-RPC
- Heuristic + LLM consolidation (Hot → Warm → Cold)
- Hybrid search: FTS keyword + brute-force KNN cosine (RRF fusion)
- Multilingual embeddings (`paraphrase-multilingual-MiniLM-L12-v2`, ES↔EN verified)
- Field-level encryption at rest (XChaCha20-Poly1305)
- Brain layer: knowledge-graph notes, edges, tasks (SQLite)
- HTTP REST API (axum 0.7): `/v1/facts`, `/v1/core`, `/v1/episodes`, `/v1/search`, `/v1/notes`, `/v1/export`, `/v1/import`
- Git-sync (`mnemos sync init/push/pull/status`)
- Second-brain file watcher (Markdown indexer)
- Session management + per-session skill activation
- CLI: `mnemos chat`, `mnemos ask`, `mnemos memory`, `mnemos sessions`, `mnemos skills`, `mnemos doctor`, `mnemos backup`, `mnemos key generate`
- `mnemos mcp serve` — MCP server on stdio (backward compat: `mnemos mcp` with no subcommand)
