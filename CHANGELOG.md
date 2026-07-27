# Changelog

All notable changes to Mnemos are documented here.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

---

## [Unreleased]

### Added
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

### Changed
- `fastembed` now uses rustls instead of native-tls: no more `openssl-sys`,
  so builds need no `OPENSSL_DIR`/`libssl-dev` on any platform (protoc was
  never actually required).
- `mnemos_facts` MCP tool is now capped (`limit`, default 50) and accepts an
  optional `query` filter — no longer dumps every Warm fact into context.
- `memory_recall` / `memory_recall_core` outputs are budgeted (per-hit + total
  char caps) — recall is a cheap preview; full content stays in search tools.

### Fixed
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
