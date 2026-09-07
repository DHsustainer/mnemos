# Mnemos — Estado real del proyecto

> **Fuente de verdad.** Este archivo dice qué hay, qué está roto y qué falta para
> dar el proyecto por terminado. Es el único sitio donde se responde "¿por dónde
> vamos?". Todo lo demás es contexto:
>
> - [`README.md`](README.md) → cómo se usa (documentación de cara al usuario).
> - [`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md) → por qué se diseñó así (guía de diseño e historia).
> - [`CHANGELOG.md`](CHANGELOG.md) → qué cambió en cada versión.
>
> **Regla de mantenimiento:** nada se marca `[x]` aquí sin un comando reproducible
> que lo demuestre. Cada afirmación de esta página lleva su evidencia o el sello
> `sin verificar`. Si al abrirlo la fecha de la última verificación es vieja, lo
> primero es re-correr el bloque [Verificación](#verificación) y actualizar.

**Última verificación completa:** 2026-09-07 · `v0.2.0` · rama `main`

---

## Veredicto en una línea

El motor está hecho y probado (195 tests Rust + 26 de UI en verde) y CI por fin
mira todo lo que hay que mirar. Con `v0.2.0` publicado, lo que falta ya no es
plomería: es **verificar el camino del usuario nuevo de punta a punta** y
**empezar el pilar del modelo de usuario** de la capa Cold, que sigue sin tocar.

---

## 1. Lo que está roto ahora mismo

**Nada bloqueante.** Los seis bloqueantes del 2026-09-07 están cerrados y
verificados; quedan aquí con su cierre para que no se repitan.

| # | Qué era | Cómo se cerró |
|---|---|---|
| B1 | `cargo fmt --check` fallaba en `cli/src/main.rs:687` y **CI estaba en rojo**: un `println!` demasiado largo hacía que rustfmt abandonara el brazo `Cmd::Mcp` entero. | Línea partida a mano; `cargo fmt --all` reformateó de paso `http_server.rs`, `mcp_clients.rs` y `http_api.rs`, que arrastraban el mismo problema. `--check` verde. |
| B2 | Cero tags y cero releases: `scripts/install.sh` abortaba en "Could not fetch latest release tag" y los 5 binarios del README no existían. | Versiones a **0.2.0** (workspace, `app-tauri`, `tauri.conf.json`, `package.json`), CHANGELOG cortado y tag `v0.2.0` publicado. ⚠️ **Pendiente de verificar:** que el workflow de release termine verde y que el `curl \| bash` funcione en una máquina limpia (ver H1). |
| B3 | Faltaba `LICENSE` pese a declarar Apache-2.0 en `Cargo.toml` y enlazarlo desde el README. | `LICENSE` Apache-2.0 canónico (md5 `3b83ef96…`) con el copyright relleno. |
| B4 | CI nunca corría `npm test`: los 26 tests de vitest existían y nadie los miraba. | Paso `Test` añadido al job `ui`, ahora `tauri UI test + build`. |
| B5 | CI nunca corría los tests de `app-tauri` (crate excluido del workspace; bundle solo en `workflow_dispatch`). | Paso `Test (app-tauri)` en el job `workspace`, en Linux, que es donde ya están las deps de GTK/WebKit. |
| B6 | La calidad semántica no se medía: los 3 tests tras `#![cfg(feature = "fastembed")]` compilaban a **cero tests** y CI solo hacía `check`. | Job nuevo `embeddings` con `--features fastembed` + `MNEMOS_EVAL_REAL=1` y el modelo cacheado. **7 tests que antes eran invisibles** ahora corren: alineación cross-lingüe ES↔EN, vectores por IPC bit a bit, y los 5 evals reales. |

## 2. Lo que hay (verificado)

### Código

| Pieza | Líneas | Tests | Estado |
|---|---:|---:|---|
| `crates/mnemos` — motor 3 capas, vectores, cifrado, consolidación | 9 242 | 113 | ✅ |
| `crates/mnemos-core` — MCP (stdio + HTTP), HTTP REST, config, sync, health | 5 301 | 45 | ✅ |
| `crates/llm-router` — 6 proveedores + motor local | 1 980 | 13 | ✅ |
| `crates/agent-core` — contexto, tooling, sintetizador | 1 407 | 8 | ✅ |
| `crates/mcp-client` — cliente MCP saliente | 1 018 | 1 | ⚠️ apenas probado |
| `crates/skills` — loader + registry (formato Agent Skills) | 508 | 6 | ✅ |
| `crates/second-brain` — indexer + watcher | 226 | 0 | ⚠️ **sin ningún test** |
| `cli` — binario `mnemos` + dashboard TUI | 1 839 | 2 | ⚠️ apenas probado |
| `app-tauri` (Rust) | 1 350 | 9 | ✅ (fuera de CI, ver B5) |
| `app-tauri/ui` (React 19 + TS) | 7 525 | 26 | ✅ (fuera de CI, ver B4) |

**Totales verificados hoy:** 188 tests Rust del workspace (195 con `fastembed`,
que activa 7 evals del embedder real) + 9 de `app-tauri` + 26 de vitest, **todos
en verde**. `cargo fmt --check` y `cargo clippy --workspace --all-targets -D warnings`, limpios.

### Capacidades cerradas

Motor: 3 capas Hot/Warm/Cold + sesiones · consolidador heurístico y por LLM ·
FTS5 keyword · embeddings multilingües MiniLM-L12 · KNN coseno sin extensiones ·
híbrido RRF · cifrado XChaCha20-Poly1305 campo a campo con `keyguard` ·
decay de confianza + ciclo `needs_review` · procedencia y citas por memoria ·
grafo de conocimiento (notas/aristas/tareas) · lápidas en el sync.

Superficie: **29 herramientas MCP** (22 por defecto) por stdio y por
`POST /mcp` (Streamable HTTP, Bearer) · API HTTP REST completa · webhooks
HMAC · `mnemos mcp install` para 9 clientes · dashboard TUI · app de escritorio
con panel Conectar y servidor HTTP en proceso · embedder compartido por IPC
(~30 MB/proceso en vez de ~1.1 GB).

Operación: `init`, `doctor`, `reindex`, `compact`, `restore`, `serve`,
`daemon`, graceful shutdown, servicio systemd/launchd, worker de Cloudflare
para el dominio de instalación.

---

## 3. En curso / sin commitear

- `scripts/ingest/` (sin trackear) — 3 scripts Python de arranque en frío:
  `load_claude_memories.py`, `load_opencode_hermes.py`, `load_orca.py`.
  **Decisión pendiente:** o se commitean con su README (son exactamente el
  "arranque en frío" que pide el roadmap) o se sacan del repo. Hoy están en
  tierra de nadie.

---

## 4. Lo que falta para terminar

Cinco hitos. **El orden importa**: H1 desbloquea que exista un usuario, H2 es
lo que hace al sistema honesto sobre sí mismo, H3 es el foso, H4 la adopción,
H5 el cierre.

### H1 — Que alguien pueda instalarlo *(casi cerrado)*

- [x] Arreglar `cargo fmt` en `cli/src/main.rs` (B1) y dejar CI verde.
- [x] Añadir `LICENSE` Apache-2.0 (B3).
- [x] Añadir `npm test` al job `ui` de CI (B4).
- [x] Meter `app-tauri` en los tests de CI (B5).
- [x] Correr `cargo test --features fastembed` en CI (B6) — job `embeddings`.
- [x] Fijar versión **0.2.0**, cerrar `[Unreleased]` del CHANGELOG y taguear `v0.2.0`.
- [ ] **Verificar que el workflow de release termina verde** y publica los 5 binarios.
      El tag está empujado; hasta que la release exista de verdad, B2 no está cerrado.
- [ ] Verificar el camino completo de un usuario nuevo: `curl | bash` en una
      máquina limpia → `mnemos doctor` verde → `mnemos mcp install claude-code`
      → el agente recuerda. **Sin esto, H1 no está hecho.**
- [ ] Decidir qué pasa con `scripts/ingest/` (§3).

### H2 — Que el sistema sea honesto sobre sí mismo

- [ ] **Tests de no-pérdida de datos**: probar que consolidación, decay y forget
      nunca pierden lo que debían conservar. *(Roadmap §Calidad)*
- [ ] Ampliar el corpus de recall **por encima del pool** de candidatos, para que
      el híbrido tenga que discriminar de verdad y no gane por cobertura.
- [ ] Evals de recall sobre **Cold / core**, no solo Warm.
- [ ] Tests para `second-brain` (hoy 0) y para el `cli` más allá de los 2 actuales.
- [ ] **Benchmark Raspberry Pi vs servidor**: latencia y memoria con números.
- [ ] **Presupuesto de latencia <100 ms** en el recall, medido y fijado como gate.

### H3 — El foso: la capa Cold como modelo de usuario

> El roadmap lo marca como **PILAR** y exige cimientos primero: evals (✅) y
> procedencia+citas (✅). Los cimientos ya están: **esto ya se puede empezar.**

- [ ] Aprender **preferencias**, **entidades recurrentes** y **patrones** —
      observable, nunca inferencia psicológica.
- [ ] Regla 1 · **Fiel con evidencia**: cada rasgo cita los episodios que lo
      sustentan, con confianza, inspeccionable.
- [ ] Regla 2 · **Transparente y editable**: ver, editar, borrar y **apagar** el
      aprendizaje. El modelo es del usuario.
- [ ] Regla 3 · **Corregible**: evidencia contraria actualiza el rasgo
      (conflict-on-write + decay), no se fosiliza.
- [ ] Regla 4 · **Neutral**: solo mejora el recall. Nunca targeting.
- [ ] El pago: ranking según contexto, síntesis personalizada, recall proactivo
      **opt-in**.
- [ ] **Razonamiento temporal/episódico** expuesto como herramientas:
      *"¿qué sabía en la fecha X?"*, *"¿cómo evolucionó mi entendimiento de Y?"*.

### H4 — Adopción por cualquiera

- [ ] **Sync por chunks.** `export()` sigue materializando la base entera en RAM
      y `push` la escribe como un único JSON que git versiona completo cada vez.
      Las lápidas arreglaron la corrección; el tamaño no.
- [ ] **Sensibilidad por memoria + redacción** (`<private>…</private>`) +
      políticas de retención y olvido verificable.
- [ ] **Namespaces / multi-tenancy + scoping** por usuario/proyecto/agente.
- [ ] **Interop import/export**: Obsidian, mem0, engram, Markdown.
- [ ] **Spec abierta del contrato de herramientas Mnemos** — para ser el
      estándar, no solo una implementación.
- [ ] **i18n**: que nada del núcleo asuma idioma ni región.
- [ ] **Jardinería en background**: deduplicar y fusionar casi-duplicados.

### H5 — Cierre

- [ ] **Firma de código real** (`app-tauri/SIGNING.md`) — requiere certificados
      Apple y Windows. Hoy los bundles salen sin firmar.
- [ ] **ARM64 Linux con embeddings**: hoy la Raspberry Pi sale **a propósito** sin
      `fastembed` porque `cross` + ONNX Runtime no está verificado. Verificarlo y
      activarlo, o documentarlo como definitivo.
- [ ] `memory_share` (export + descripción) — la única herramienta MCP de la
      paridad original que quedó pendiente.
- [ ] **Decommission del Go**: archivar `mnemos/` Go, borrar los binarios de 16 MB
      commiteados, y dejar toda la doc apuntando al estado Rust.
- [ ] **Periodo de gracia**: N días de Rust en producción sin incidentes.
- [ ] Añadir un `CLAUDE.md` (hoy no existe) con las convenciones del repo.

---

## Definición de "terminado"

Mnemos está terminado cuando las seis son ciertas a la vez:

1. Alguien que nunca lo ha visto lo instala con un comando y su agente recuerda,
   en Linux, macOS y Windows.
2. CI verde cubre motor, CLI, HTTP/MCP, escritorio (Rust y UI) y la
   configuración con `fastembed` que realmente se publica.
3. Los evals fijan suelos de recall en las tres capas y **fallan** ante una
   regresión — incluidos los tests de no-pérdida de datos.
4. La capa Cold modela al usuario con evidencia citable, editable y apagable.
5. Un binario, un SQLite, sin cloud, corriendo en una Raspberry Pi con números
   publicados.
6. El contrato de herramientas está especificado aparte de esta implementación.

---

## Verificación

Bloque reproducible. Re-correr y actualizar la fecha de cabecera al tocar este archivo.

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all -- --check                              # ✅
cargo clippy --workspace --all-targets -- -D warnings   # ✅ limpio
cargo check --workspace --all-targets                   # ✅
cargo test --workspace                                  # ✅ 188 passed, 0 failed
MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed   # ✅ 120 passed (7 solo aquí)
(cd app-tauri && cargo test)                            # ✅ 9 passed
(cd app-tauri/ui && npm test)                           # ✅ 26 passed
git tag                                                 # ✅ v0.2.0
ls LICENSE                                              # ✅ Apache-2.0
```
