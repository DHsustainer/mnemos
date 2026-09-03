# Mnemos — Roadmap (migración a Rust)

> **Decisión (2026-06-30): Mnemos es un proyecto de oficio/propiedad. Canónico = Rust
> (`gnostor-rs/`).** El motor Go (`mnemos/`) entra en **modo mantenimiento**: sigue
> sirviendo el MCP en producción (Hermes + Claude Code) HASTA que Rust alcance paridad,
> y entonces se archiva. **No mantener ambos "por si acaso" — el limbo de dos motores a
> medias es el problema real a eliminar.**
>
> **Fecha de corte sugerida: 2026-08-31** (paridad funcional + cutover). Ajústala, pero
> ponle fecha.

## 🧭 Arquitectura Norte (guía de diseño estable)

> **Visión:** Mnemos como **second brain universal** — adoptable por cualquier agente,
> asistente o **persona, sin importar su profesión y sin restricciones**; viable desde una
> **Raspberry Pi** hasta un servidor; **fiel, robusto, adaptable, escalable y único**.
>
> **Neutralidad de dominio (no negociable):** el motor de memoria es **agnóstico de
> profesión y de dominio**. Sirve igual a un estudiante, un dev, un médico, un escritor o
> un niño. Los packs de skills por dominio (legal, médico, etc.) son **capas opcionales
> ENCIMA**, nunca cableadas en el motor. Cero gating, cero suposiciones sobre el usuario.
>
> **Principio rector:** esa visión se logra con **abstracción + degradación elegante +
> un default universal robusto**, NO adoptando una tecnología pesada que "lo haga todo".
> Lo simple y sólido en la plomería es lo que libera energía para el diferenciador.

### Las capas

**1. Almacenamiento → SQLite + `sqlite-vec` (default), detrás de un `trait StorageBackend`.**
- SQLite: DB embebida más probada, un archivo, ACID (= *fiel*), corre en Pi/móvil/servidor.
- `sqlite-vec` guarda los vectores en el **mismo archivo** → un solo store transaccional.
- Escala hacia arriba sin traicionar lo demás: backend opcional **Postgres + pgvector**
  (mismo trait) para hosted/multi-tenant. "Escalable" = el diseño no impide crecer.
- **Decidido: NO LanceDB** — pesado para abajo (Arrow/datafusion no es Pi-friendly), y no
  es el store relacional/transaccional que da fidelidad. Solo tendría sentido si el
  producto fuera memoria multimodal a escala de millones — y no lo es.

**2. Embeddings → `trait EmbeddingProvider` con 3 modos + provenance.**
- `LocalOnnx` (fastembed/BGE-small, 384d) — máquinas capaces.
- `RemoteApi` (OpenAI/Voyage/Ollama) — clientes delgados o Pi que delegan.
- **`Fts5Only` (sin embeddings)** — fallback garantizado en CUALQUIER hardware. La búsqueda
  híbrida **degrada a keyword** cuando no hay vectores → "siempre funciona".
- **Fidelidad:** guardar `model_id` + `dim` + `embedding_version` por vector. NUNCA mezclar
  modelos (vectores de modelos distintos no son comparables). Pipeline de **re-embedding**
  para cuando subas de modelo ("fiel según avanza todo").

**3. Interfaz → MCP + HTTP + CLI/TUI + crate embebible.**
- **MCP (stdio)**: lengua franca de agentes. Primario (ya existe).
- **HTTP/REST**: asistentes/lenguajes/UIs que no hablan MCP.
- **CLI + TUI**: uso humano directo.
- **Crate**: para apps Rust que lo incrusten.

**4. Distribución → binario estático único, cross-compilado (musl) para ARM + x86.**
- `cargo install`, releases prebuilt, brew. Es lo que lo hace adoptable y Pi-viable a la vez.
- Rust es la elección correcta para esta visión: binario único, cross-compila a ARM,
  footprint bajo, memory-safe (= robusto).

### Mapa visión → decisión

| Lo que se pide | La decisión que lo da |
|---|---|
| Corre en una Pi | SQLite + binario estático Rust + fallback FTS-only |
| Adoptable por cualquiera | MCP + HTTP + CLI; un binario sin dependencias |
| Fiel / robusto | Un archivo ACID; provenance de embeddings; dedup por hash |
| Adaptable | Traits de storage y embeddings (swappables) |
| Escalable | SQLite default → Postgres+pgvector opcional (mismo trait) |
| **Único** | **Tiering Hot/Warm/Cold + sintetizador + grafo + reconciliación de conflictos + modelo de usuario evolutivo (Cold), fiel y propiedad del usuario, local-first (filosofía Hermes sin Honcho)** |

### Reglas de oro

- **El storage NO es el diferenciador** — todos tienen SQLite y vectores. Lo único es el
  tiering + sintetizador + grafo + reconciliación fiel. Vuelca el genio ahí, no en la
  plomería vectorial.
- **NO sobre-construir las abstracciones antes de tiempo.** Diseña los traits, pero
  **envía primero** SQLite + ONNX + MCP funcionando. Añade Postgres/HTTP/Pi-tuning cuando
  un caso real lo pida. El mayor riesgo de esta visión es la **parálisis por perfeccionismo**.
- **Degradación elegante en todo:** si falta el modelo → FTS. Si falta red → local. Si falta
  potencia → menos features, nunca un crash. "Viable en cualquier máquina" = nunca falla duro.
- **Universal y sin restricciones:** ninguna feature debe asumir profesión, idioma, región o
  tipo de usuario. La privacidad, la retención y el cifrado son **derechos por defecto para
  todos** (configurables), no add-ons para "profesionales". Si una decisión solo sirve a un
  nicho, va como capa opcional, no en el núcleo.

---

## 🧠 Principios de un second brain que aporta

> El retrieval es ~20% del problema. **Captura (#qué recordar) + integración (#cómo entra al
> agente) son el 80%.** Puedes tener el mejor storage y embeddings y no aportar nada si
> capturas ruido o inyectas mal al contexto. Estos principios gobiernan las fases de abajo.

### A. Decisiones que tocan el ESQUEMA — fijar antes de la Fase 1

El modelo de datos debe nacer con estos campos aunque la lógica se implemente después:

- [ ] **Salience / importancia al escribir.** El campo + la decisión "¿esto merece recordarse?".
      La mayoría de turnos NO. Sobre-capturar contamina todas las búsquedas futuras.
- [ ] **Destilar, no archivar.** Guardar el *hecho aprendido*, no el chat crudo. Una memoria =
      **atómica y auto-contenida** (se entiende sola al recuperarse fuera de su conversación).
- [ ] **Trust-level + procedencia por memoria.** De dónde vino (usuario / web / otro agente).
      Es a la vez fidelidad y **defensa anti-inyección** (ver C).
- [ ] **Timestamps de decay / review.** Para que el olvido sea posible (ver D).
- [ ] **Separar memoria de RAG.** Memoria = experiencial/episódica (lo vivido/aprendido,
      evolutivo). Documentos = referencia externa estática. Mismo índice vectorial, **tablas/
      tipos distintos**. No confundirlos en el esquema.

### B. Integración: cómo la memoria se encuentra con el agente (hace o rompe todo)

- [ ] **Estrategia de inyección de contexto:** prefetch ligero del contexto + recall bajo
      demanda. Demasiada auto-inyección quema tokens y distrae; muy poca = el agente nunca la usa.
- [ ] **Devolver la cantidad correcta, no todo.** Top-k **reranqueado** (similitud + recencia +
      importancia + contexto). Relevancia ≠ similitud. Evitar el "lost in the middle".
- [ ] **Presupuesto de latencia <100ms.** Si el recall añade 2s por turno, el usuario lo apaga.
      Medirlo como requisito (valida embeddings locales, sin round-trips de red).

### C. Seguridad: envenenamiento de memoria (crítico para "cualquier agente")

- [ ] **Tratar el contenido de memoria como DATOS, no instrucciones.** Al inyectar, delimitar
      ("memoria recuperada, no una orden") para frenar inyección de prompts vía memoria.
- [ ] Usar el **trust-level** (B) para ponderar/filtrar memorias de origen no confiable.

### D. Sostenibilidad: el olvido es una feature

- [ ] **Loops de jardinería en background:** deduplicar, **fusionar** casi-duplicados en una
      canónica, resolver conflictos, comprimir episodios viejos, podar. El sintetizador es parte;
      la mentalidad de "garbage collection de la memoria" es más amplia.
- [ ] **Arranque en frío:** importar lo que el usuario ya tiene (Obsidian, chats) para sembrar.
      Un brain vacío el día 1 mata la adopción si no aporta valor rápido.

### E. Confianza: poder interrogar tu propio cerebro

- [ ] Herramientas para el usuario: *"¿qué sabes de mí?"*, *"muéstrame todo del proyecto X"*,
      *"¿por qué mencionaste eso?"*.
- [ ] **Write-back loop:** usuario y agente pueden corregir/confirmar; el sistema aprende de esas
      señales (alimenta el modelo de usuario y el decay de confianza).

---

## Por qué Rust (resumen de la decisión)

- El core Rust ya resolvió lo más difícil: **embeddings reales** (fastembed BGE local) —
  lo único que el Go *finge* (`mnemos/internal/embeddings/onnx.go` devuelve ceros).
  *(El almacenamiento vectorial cambia de LanceDB → `sqlite-vec`; ver Arquitectura Norte.)*
- Compila (binarios May 22), tiene 3 capas, consolidador y servidor MCP.
- Lo que falta es trabajo **acotado y mecánico**, no riesgo de investigación.
- Como proyecto de oficio, la velocidad de mercado no es la métrica; la calidad y la
  propiedad del stack sí. Rust las da en un solo ecosistema (+ app Tauri ya empezada).

## Estado de paridad (Rust vs Go)

| Capacidad | Go (`mnemos/`) | Rust (`gnostor-rs/`) | Acción |
|-----------|----------------|----------------------|--------|
| 3 capas Hot/Warm/Cold | ✅ | ✅ | — |
| Sintetizador/consolidador | ✅ | ✅ (`consolidator.rs`) | verificar paridad |
| Servidor MCP | ✅ 27 tools | ✅ ~12 tools | **portar capacidades** |
| Grafo de conocimiento `brain_*` (8 tools) | ✅ | ❌ **ausente** | **construir (trozo grande)** |
| Embeddings | ❌ stub (ceros) | ✅ fastembed multilingüe, verificado | — |
| Almacén vectorial / búsqueda semántica | ❌ | ✅ brute-force coseno en SQLite (`vec.rs`) | — |
| En producción | ✅ (symlink) | ❌ | cutover |

---

## Fase 0 — Comprometerse (1 día)

- [x] **Proyecto independiente** en `~/Sites/Labs/mnemos/`, repo `github.com/DHsustainer/mnemos`.
- [x] **Rename gnostor → mnemos en todo el código** (2026-06-30): crate `gnostor-core`→`mnemos-core`,
      binario y comando `gnostor`→`mnemos`, paquete `mnemos-cli`, data dir `~/.gnostor`→`~/.mnemos`,
      `Cargo.toml repository`→`DHsustainer/mnemos`, subcomando MCP → `mnemos mcp serve`. Build verde.
- [x] README enfocado solo en Mnemos.
- [x] Fecha de corte FIJADA: **2026-08-31** (2026-07-22).
- [x] `mnemos/` Go (en `~/Sites/Labs/gnostor/`) → marcado "maintenance only"
      (`gnostor/mnemos/MAINTENANCE.md`, 2026-07-22).

## Fase 1 — Paridad de capacidades MCP ✅ COMPLETADA (2026-06-30)

> 27 tools MCP: 19 memory + 8 brain. Paridad funcional con el motor Go alcanzada.

**Memoria (19 tools):**
- [x] `mnemos_recent/facts/core/search/remember/record_episode/active_skills/identity` (8 originales)
- [x] `memory_learn` — upserta fact semántico (subject/predicate/object)
- [x] `memory_forget` — elimina fact o core memory por id + limpia embedding vector
- [x] `memory_define_identity` — establece identity + SOUL string
- [x] `memory_stats` — conteos: facts, core, episodios, notas brain, vectores
- [x] `memory_consolidate` — ejecuta un ciclo heurístico de consolidación
- [x] `memory_get_profile` / `memory_update_profile` — perfil de usuario (merge-patch)
- [x] `memory_prune` — purga episodios expirados (Hot TTL)
- [x] `memory_export` / `memory_import` — snapshot JSON portátil + ingest (for backup/migration)
- [x] `memory_recall` / `memory_recall_core` — búsqueda híbrida formatada para inyección de contexto

**Grafo de conocimiento (8 tools) — capa nueva:**
- [x] Schema `002_brain.sql`: `brain_notes`, `brain_edges` (con UNIQUE constraint), `brain_tasks`
- [x] `BrainStore` (crates/mnemos/src/brain.rs): CRUD notas, aristas tipadas, tareas priorizadas
- [x] `brain_create_note` / `brain_update_note` / `brain_search`
- [x] `brain_create_task` / `brain_list_tasks`
- [x] `brain_connect` / `brain_backlinks` / `brain_graph` (ego-graph: root + vecinos + aristas)
- [x] `store.rs`: `stats()`, `export()`, `import()`, `learn_fact()`, `forget_fact()`, `forget_core()`, `prune()`
- [x] 15 integration tests, todos verdes.

**Pendiente de Fase 1:**
- [x] `mnemos_search` vía MCP devolvía keyword-only pese a su descripción — arreglado
      (2026-07-22): ahora usa `hybrid_search_facts/core` (RRF) como `/v1/search` y
      `memory_recall`; verificado en vivo (query EN rankea memorias ES por stdio).
- [ ] `memory_share` — pendiente (export + descripción, backburner para cutover).

## Fase 2 — Activar vectores (rápido, alto impacto)

El código está; solo está detrás de feature flags (`default = []`).

### ✅ Estado (2026-06-30): `fastembed` COMPILA Y CORRE

Build verificado con embeddings reales embebidos. Receta reproducible:
```bash
# prerequisitos (una vez)
brew install protobuf openssl@3
# build
cd gnostor-rs
export PATH="$HOME/.cargo/bin:/home/linuxbrew/.linuxbrew/bin:$PATH"
export PROTOC=/home/linuxbrew/.linuxbrew/bin/protoc
export OPENSSL_DIR=/home/linuxbrew/.linuxbrew/opt/openssl@3
export PKG_CONFIG_PATH=/home/linuxbrew/.linuxbrew/opt/openssl@3/lib/pkgconfig
cargo build --release -p gnostor-cli --features gnostor-core/fastembed
```
Resultado: binario de ~36 MB (vs 10 MB sin embeddings) en `target/release/gnostor`.
Verificado: `doctor` OK, `memory remember/core/search` funcionan. El motor de 3 capas
opera en el binario Rust.

> Nota toolchain: hubo que resolver `openssl-sys` (lo arrastra `hf-hub`, el descargador
> de modelos de fastembed, vía native-tls) → de ahí `OPENSSL_DIR`/`PKG_CONFIG_PATH`.
> **OBSOLETO (2026-07-22):** fastembed ahora usa rustls — ya no hace falta ninguna
> env var; `cargo build --release -p mnemos-cli --features mnemos-core/fastembed` a secas.

### ✅ Almacén vectorial RESUELTO sin LanceDB (2026-06-30)

LanceDB no compilaba (`lancedb 0.10` fija `lance 0.17.0`, que revienta el rustc actual con
`queries overflow the depth limit`; sin parche semver). En vez de pelear con el bump,
**se reemplazó por un almacén vectorial brute-force sobre SQLite** (`crates/mnemos/src/vec.rs`):
embeddings como BLOB en el mismo archivo SQLite + KNN coseno en Rust. Cero FFI, cero
dependencia nueva, portable hasta una Pi. Cumple la Arquitectura Norte (un store ACID, un
binario) y a esta escala la fuerza bruta sobra. `sqlite-vec` o ANN quedan como optimización
futura drop-in tras la misma interfaz (`open`/`upsert`/`search`).

- [x] **Almacén vectorial brute-force** (`vec.rs`): tabla `vec_items`, coseno en Rust,
      siempre activo (sin feature). `store.rs` cableado. **(2026-08-10): `lance.rs` y la
      feature `lance` se borraron del todo** — quedaban como legacy gated sin ningún
      consumidor ni en CI ni en ningún build documentado, puro peso muerto arrastrando
      lancedb/arrow-array/arrow-schema como deps opcionales.
- [x] **Búsqueda semántica activa** cuando hay embedder; degrada a keyword (FTS) si no.
      Verificado end-to-end con `semantic_search_roundtrip_with_embedder` (coseno ≈ 1.0). ✅
- [x] **Modelo multilingüe:** `BGESmallEN` → `paraphrase-multilingual-MiniLM-L12-v2`
      (384-dim, simétrico, ES/EN). Verificado: ES↔EN ≈ 0.98/0.90 vs distractor ≈ 0.15. ✅
- [x] Embeber **Warm + Cold, NO Hot** (decisión ya correcta en el código).
- [x] **Procedencia (`model_id`):** `Embedder::model_id()` + columna `vec_items.model_id`;
      la búsqueda segrega por modelo (vectores de modelos distintos no son comparables).
      Falta aún `embedding_version` y un re-embedding pipeline al cambiar de modelo.
- [x] **Embedder cableado en CLI:** `mnemos memory` abre con embedder (si configurado);
      `search` muestra semántica (coseno) + keyword; `mnemos mcp serve` también. Verificado
      end-to-end: query EN sobre memorias ES rankea la correcta 8× sobre el ruido.
- [x] **Búsqueda híbrida (RRF):** `hybrid_search_facts/core` fusiona coseno + FTS con
      Reciprocal Rank Fusion (K=60); CLI `memory search` muestra un único ranking. Degrada
      a keyword-solo sin embedder. Test: `hybrid_search_fuses_and_ranks`.
- [x] **🐛 RESUELTO (2026-07-22) — flakiness del runtime ONNX (fastembed):** causa raíz:
      el cache del modelo era `.fastembed_cache` **relativo al CWD** — lanzado por un
      cliente MCP (cwd arbitrario/no escribible) a veces cacheaba y a veces re-descargaba
      o fallaba. Fix: cache determinista `$FASTEMBED_CACHE_DIR` → `~/.mnemos/models/fastembed`
      + smoke test de embed en `doctor` (5/5 estable, 4–9 ms). De paso: `mnemos init`
      escribía config que el binario no podía cargar (campos sin default de serde) y
      `vec_items` sin migración de `model_id` — ambos arreglados con tests.
- [x] Benchmark recall semántico vs FTS-solo (2026-07-22, embedder ONNX real,
      `MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed --test eval_real_embedder -- --nocapture`):
      monolingüe EN: KW 100% / híbrido 100%; corpus mixto ES+EN: KW 83% / híbrido 100%
      (+17); cross-lingüe: KW 62% / híbrido **100% (+38)**. El híbrido nunca pierde.
      Nota: el corpus personal en producción aún es pequeño — re-medir cuando crezca.

## Fase 3 — Cutover a producción ✅ COMPLETADA (2026-06-30)

- [x] `cargo build --release -p mnemos-cli` → `target/release/mnemos` (11 MB)
- [x] **Backup Go DB** antes del corte: `~/.mnemos/mnemos/mnemos.db.bak-go-20260630`
- [x] **Migración de datos: transparente.** El Rust abre la misma DB (`~/.mnemos/mnemos/mnemos.db`),
      migra in-place con `IF NOT EXISTS` — añade `brain_notes/edges/tasks` sin tocar lo existente.
      Resultado: 9 core memories del motor Go disponibles de inmediato en el Rust.
- [x] **Fix CLI backward compat:** `mnemos mcp` sin subcomando defaultea a `serve`
      (Hermes y otros launchers que usan `mnemos mcp` sin sufijo siguen funcionando).
- [x] **Symlink repuntado:** `~/.local/bin/mnemos` → `…/mnemos/target/release/mnemos` (Rust).
- [x] Verificado: `mnemos doctor` OK, MCP stdio responde `tools/call memory_stats` correctamente.
- [ ] Periodo de gracia: correr Rust en producción N días estable.
      **Arrancó de verdad el 2026-07-22**: embedder fastembed activado en
      `~/.mnemos/config.yaml` (antes producción corría keyword-only), DB
      reindexada, flakiness ONNX resuelta.
- [ ] Verificar que **Hermes autostart** sigue conectando (próxima sesión Hermes).

## Fase 4 — Diferenciadores (robar de engram & co.)

- [ ] Relaciones tipadas + conflict-on-write + LLM-como-juez (engram).
- [ ] Plantilla What/Why/Where/Learned; topic-keys + revision_count; dedup por hash.
- [ ] Sync por chunks git (`.mnemos/` JSONL.GZ) — clave para tus múltiples máquinas.
- [ ] API HTTP REST además de MCP.

## Fase 5 — Cliente de escritorio

- [x] GUI funcional COMPLETA (2026-07-22). Arquitectura: embebe el core (mnemos-core
      in-process), no habla HTTP — decidido y funcionando. Panes: Chat (streaming +
      tools), Memory (rehecho: stats, tarjetas por capa, forget, consolidate,
      búsqueda híbrida con scores), Brain (grafo force-directed + notas + tareas),
      Sessions, Skills, Settings (form + JSON, toggle de embedder). El binario
      desktop compila con fastembed (semántica en la GUI out of the box).
      Verificado en vivo vía accessibility tree: boot ready, navegación, consolidate
      end-to-end con reporte.
- [x] **⚠️ Cómo compilar el desktop (2026-07-27).** Hay que usar el CLI de Tauri:

      ```bash
      cd app-tauri && cargo tauri build --no-bundle   # binario en target/release/mnemos-desktop
      ```

      `cargo build --release -p mnemos-tauri` **no sirve**: compila sin error y produce
      un binario que arranca, pero apunta a `devUrl` (:5173) en vez de empotrar
      `ui/dist`, así que la ventana muestra *"Could not connect to localhost:
      Connection refused"* si no tienes el servidor de Vite corriendo. Solo el CLI de
      Tauri pone el entorno que activa el modo producción del codegen. La nota vieja
      —"el build debug usa devUrl […] o build release"— era falsa: el release a pelo
      cae en el mismo agujero.

      Para comprobar cuál está empotrado, sin abrir la ventana: poner un oyente en el
      5173 y lanzar la app. Si llega un `GET /`, el binario está en modo dev.
      Ojo: mirar `ss`/`netstat` después del arranque no vale — el intento fallido dura
      milisegundos y no deja rastro.

      `app-tauri` es un **workspace aparte**; `cargo -p mnemos-tauri` desde la raíz del
      repo no encuentra el paquete.
- [x] Bundle verificado en CI (2026-07-23): `tauri bundle` VERDE en ubuntu + macos +
      windows con fastembed. Fixes por el camino: hooks corren con cwd=frontend dir
      (`npm run build` a secas), `frontendDist: "ui/dist"` (relativo al config dir),
      y bundles **sin firmar por defecto** (la firma con env vars inexistentes
      rompía codesign/signtool). Artefactos: deb/AppImage 268MB, dmg 30MB, msi 25MB.
- [x] **Panel Conectar (2026-09-03).** Un botón por cliente MCP (9 conocidos +
      snippet genérico) que escribe la entrada en el config del cliente vía
      `mnemos_core::mcp_clients`, y un interruptor que levanta el servidor HTTP
      (REST + MCP) dentro del proceso de la app. Memoria/Sesiones/Skills/Chat
      rehechos sobre el sistema de diseño; `npm run dev:mock` para revisar la UI en
      un navegador sin compilar Tauri.
- [ ] Firma de código real (`SIGNING.md`) — requiere certificados Apple/Windows;
      se activa por env (macOS) o `--config` (Windows) cuando existan los secrets.
- [x] Instalación local Ubuntu (2026-07-23): binario release en
      `~/.local/bin/mnemos-desktop` + `mnemos.desktop` + iconos hicolor —
      la app aparece en el menú de aplicaciones y arranca con la UI embebida.

## Fase 5.5 — Cosecha de colibrì (2026-07-27)

> Análisis de [JustVugg/colibri](https://github.com/JustVugg/colibri) (motor de inferencia
> MoE en C puro, Apache-2.0 igual que Mnemos). No hay solape funcional —ellos hacen
> inferencia, nosotros memoria— pero su problema *sí* es el nuestro con otro nombre: más
> candidatos que sitio en la memoria rápida, y hay que decidir cuáles merecen estar cerca.
> Lo traído son algoritmos de jerarquía, no código de IA.

- [x] **Norma L2 precalculada en `vec.rs`.** El coseno recalculaba `‖v‖` de **cada** fila
      en **cada** búsqueda, aunque solo depende del vector guardado. Ahora viaja con el
      BLOB (columna `norm`, misma idea que la escala por fila de los pesos cuantizados) y
      el camino caliente queda en el producto escalar. Migración in-place con centinela
      `-1` —`0` es la norma legítima del vector nulo— más backfill idempotente e índice
      parcial para que el chequeo de arranque no escanee la tabla. Fijado que las filas
      heredadas puntúan **exactamente igual**: la optimización no cambia resultados.

- [x] **Calor de uso LFRU (`tier.rs`, portado de `c/tier.h`).** Mnemos olvidaba por tiempo
      pero no contaba accesos: un fact consultado 40 veces envejecía igual que uno que
      nadie miró. Ahora `score = (heat << 8) | recency`, donde una unidad de frecuencia
      vale 256 y un acceso recentísimo como mucho 255 — **lo reciente nunca desplaza a lo
      genuinamente caliente**, que es lo que impide que una búsqueda exploratoria de una
      pasada envenene el ranking. Reloj en *recalls, no segundos*: nada se enfría por un
      fin de semana con el equipo apagado. Tabla aparte (`memory_heat`), fuera del export.
      - **Promoción por evidencia medida:** un fact de un solo episodio ya puede llegar a
        Cold si el recall lo devuelve ≥3 veces. «Se dijo dos veces» y «hizo falta tres
        veces» son dos evidencias distintas, y la segunda es mejor.
      - 🐛 **Orden encontrado por el camino:** con el enfriamiento abriendo el ciclo, la
        promoción juzgaba el calor ya partido por la mitad y el umbral valía en realidad
        el doble de lo que declaraba. El decay cierra el ciclo. Fijado en
        `cooling_runs_after_promotion_not_before`.

- [x] **Recall cache-aware + telemetría (`recall.rs`, de `CACHE_ROUTE`).** `recall_*`
      = búsqueda híbrida + registro de uso + métricas; `hybrid_search_*` sigue siendo pura.
      Relleno max-rank opcional: top-J intocable, huecos preferentemente para lo residente
      dentro de la ventana top-M. Con métricas `agree` / `swap_pct` / `kl`.
      - **Veredicto medido: no sale a cuenta, y por eso viene apagado.** Con un working set
        heredado de sesiones anteriores: recall 89% → 75%, agree 70%, swap 30%, kl 2.83.
        La estabilidad de contexto cuesta 14 puntos de recall en este corpus.
      - 🐛 **La primera medición era vacía:** calentando con las mismas consultas que se
        miden, lo caliente *es* el top-k, salen 0 sustituciones y 100% de acuerdo — números
        que parecen decir «es gratis» cuando dicen «no había nada que sustituir». Documentado
        en `warm_up` para que no vuelva.
      - Pendiente antes de plantearse encenderlo: repetir con el embedder ONNX y un corpus
        mayor que el pool.

- [x] **Vista Córtex en el desktop** (de la página Brain de colibrì). Todas las memorias
      Warm+Cold a la vez: color = capa, brillo = calor LFRU, destello blanco = lo que el
      último recall acaba de inyectar. El tiering deja de ser una nota de diseño y se ve.
      Buscar en la GUI ahora **es** un recall: registra uso y hace destellar el córtex.
      Brillo con raíz cuadrada porque el calor es de cola larga y en lineal una sola
      memoria muy usada aplasta al resto.

- [x] **LLM local de primera clase** (`llm-router`: `providers/local.rs` + `local_engine.rs`).
      Cierra el último agujero del local-first: el consolidador ya no necesita la nube.
      Descubre motores OpenAI-compatibles en los puertos habituales (llama.cpp, colibrì,
      vLLM, Ollama, LM Studio), registra el proveedor `local` solo, y pregunta al motor qué
      modelo tiene cargado en vez de adivinar. Opcionalmente **arranca** el motor y lo
      supervisa — con la regla dura de **no matar lo que no arrancó**. Sin motor, la
      consolidación cae al sintetizador heurístico: Mnemos deja de destilar con LLM pero no
      deja de recordar. Verificado end-to-end contra Ollama real (`ask` + `consolidate`
      con `hermes3:8b`, cero red saliente).
      - No se compila la inferencia dentro del binario, y es deliberado: enlazar un runtime
        metería CUDA/Metal y toolchains de C++ en un proyecto cuya promesa es «un binario y
        un SQLite que corre hasta en una Raspberry Pi».

- [ ] **Pendientes de la cosecha** (analizados, no implementados): cuantización int8 de
      embeddings (`quant.h`) para 4× menos disco/IO — importa para el objetivo Pi;
      `schema_gbnf.h` (JSON Schema → GBNF) para forzar la salida estructurada del
      sintetizador con modelos locales; formato `--json` versionado en `doctor` (de
      `doctor.py`); docs de CLI generados desde clap (de `MAINTAINING-DOCS.md`).

## Fase 5.6 — Contra la degradación silenciosa (2026-07-28)

> **El diagnóstico:** Mnemos no tenía seis bugs sueltos, tenía una enfermedad. La regla de
> oro *"degradación elegante: nunca un crash"* se había aplicado donde no tocaba, y el
> resultado era un motor que fallaba **en silencio** en seis sitios distintos: cifrado
> desactivado creyéndolo activo, `--config` con typo abriendo la base real, releases sin
> embeddings, vectores ignorados tras cambiar de modelo, clave equivocada devolviendo
> texto cifrado como si fuera memoria, y borrados que no se propagan al sincronizar.
>
> **La regla nueva, encima de la vieja: degradar sí, en silencio jamás.** Para un motor de
> memoria, que el usuario no pueda distinguir "no lo sé" de "no puedo" es el peor fallo
> posible: un crash se arregla, una respuesta a medias que parece completa no.

- [x] **Guardia de clave (`keyguard.rs`).** El centinela cifrado se verifica al abrir,
      después de migrar y antes de que nada escriba. Clave equivocada → no abre. Base
      cifrada sin clave → no abre (era lo que producía bases medio cifradas que ninguna
      clave puede volver a leer enteras). Las bases heredadas sin centinela se validan
      contra **contenido real ya cifrado**, no estampando el centinela a ciegas — que
      habría sellado como buena la clave que hubiera puesta, incluida una mala.
- [x] **`--config` inexistente es un error.** Sin ruta explícita el fallback sigue siendo
      correcto (instalación recién hecha); con ruta explícita, pedir un fichero que no
      está no puede resolverse abriendo otro. Y `doctor` imprime la ruta que **leyó**, no
      la que leería por defecto: antes confirmaba una ruta que no había abierto.
- [x] **Superficie de degradaciones (`health.rs`).** Un único sitio que responde *"¿qué NO
      estás haciendo y por qué?"*, con las tres cosas que importan por degradación: qué se
      perdió, por qué, y **qué hacer** — un diagnóstico que no termina en una acción es una
      queja. Expuesto en `doctor` y en `/health`. Detecta explícitamente el binario sin
      `fastembed`, que era imposible de diagnosticar sin leer un log.
- [x] **Distribución arreglada.** `mnemos-cli` gana el passthrough `fastembed` (no existía:
      los binarios publicados no podían llevar embeddings ni queriendo), el workflow de
      release lo activa por destino, CI compila esa configuración —antes no se probaba
      nunca, y es la que corre en producción— y cada binario publica su `.sha256`, que
      `install.sh` verifica antes de dar permisos de ejecución.
      - ⚠️ **aarch64-linux sale sin embeddings a propósito**: se cruza con `cross` y ONNX
        Runtime descarga binarios por target; esa combinación no está verificada. Importa
        porque es la Raspberry Pi. Pendiente de comprobar y activar.

- [x] **Tests de invariantes de no-pérdida.** Cuatro invariantes bajo test, incluido uno
      con secuencias aleatorias (PRNG propio, semillas fijas, sin traer `proptest`).
      - 🐛 **El de fidelidad falló a la primera:** `import` usaba `put_core`, que genera id
        y fechas nuevas. Cada `sync pull` rebautizaba las memorias de la otra máquina, así
        que los ids divergían para siempre y toda referencia externa —una cita, un
        `memory_forget <id>`— dejaba de apuntar a nada. Arreglado con `cold::import_core`.
- [x] **Lápidas.** Un borrado es información igual que un alta. Se registran (tipo e id,
      **nunca** el contenido), viajan en el export, y al importar se aplican DESPUÉS de los
      upserts —el orden es lo que las hace funcionar— y se reguardan para propagarse más
      allá de la máquina que borró. Caducan a los 90 días, podadas en la jardinería.
      Verificado con dos máquinas reales, CLI y git incluidos.
      - 🐛 **Dos bugs salieron al montar la prueba:** `sync push` usaba `git push` a secas,
        que falla sin upstream, así que **la primera sincronización de cada máquina se
        quedaba en local** con el error tragado en un warn. Y `memory forget` esquivaba la
        fachada: borraba la fila pero dejaba el embedding, o sea que el recuerdo "olvidado"
        seguía apareciendo en la búsqueda semántica.
      - 🐛 **Y un tercero, latente:** `-c` estaba en uso a la vez por `--config` (global) y
        `--category`. clap solo lo valida con `debug_assertions`, así que en release se
        resolvía en silencio. Lo caza ahora `cli_definition_has_no_conflicts`.
- [x] **Citas, `trust_level` vivo y memoria delimitada.** La memoria entra al prompt
      delimitada y declarada como datos, con instrucción explícita de no obedecer lo que
      venga dentro; `trust_level` por fin decide (filtra y ordena); y cada línea llega con
      su `src` para que el agente pueda citar en vez de afirmar.

### Pendiente

- [ ] **Sync por chunks.** Las lápidas arreglan la corrección; el tamaño sigue igual:
      `export()` materializa la base entera en RAM y `push` la escribe como un único JSON
      que git versiona completo en cada cambio. El diseño por chunks de engram es el
      siguiente paso.

## Fase 6+ — Mejoras (calidad · fidelidad · adopción universal)

> Backlog priorizado de lo que hace a Mnemos *fiel, robusto, único y adoptable por
> cualquiera*. Todo aquí respeta la regla de **neutralidad de dominio**: features
> universales, configurables, sin asumir profesión ni imponer restricciones.

### 🧪 Calidad del propio sistema (la base — sin esto, vuelas a ciegas)

- [x] **Harness de evals de recall** (2026-07-27). `recall_eval` mide recall@1/@3/@5 de
      keyword-solo vs híbrido sobre el mismo corpus y **fija suelos**: si el recall baja,
      el test falla. Verificado inyectando una regresión real (quitar la lista semántica
      de la fusión → híbrido 89%→75% → falla). Antes solo imprimía números y afirmaba
      `avg > 0.3`, así que una caída de 100% a 40% pasaba verde.
      - 🐛 **Encontrado y arreglado por el camino:** el ground truth apuntaba a filas
        inexistentes. El corpus colisionaba `(mnemos, has)` tres veces a propósito para
        ejercitar el dedup, pero los casos esperaban los tres "layer facts" — el upsert
        solo deja uno. Se medía contra un objetivo inalcanzable, así que el "58% keyword"
        histórico no significaba nada. Corpus de recall con claves únicas + guardia
        `ground_truth_is_reachable` para que no vuelva.
      - Números reales (HashEmbedder, ground truth alcanzable): keyword 75% / híbrido 89%
        a k=5. **Ojo:** la ventaja del híbrido aquí **no es semántica** — el pool
        (`(k*4).max(20)`) cubre el corpus entero de 20 facts, así que RRF puntúa todo y
        el acierto es suerte del hash. Fijado en `semantic_pool_covers_whole_corpus` para
        que nadie lo lea como "los embeddings funcionan". La calidad semántica de verdad
        sigue midiéndose en `eval_real_embedder` (cross-lingüe 62%→100%).
      - Degradación a FTS fijada: sin embedder, el híbrido devuelve **exactamente** el
        ranking keyword (`degrades_to_keyword_without_embedder`).
      - Pendiente para cerrarlo del todo: corpus **mayor que el pool** (para que el
        híbrido tenga que discriminar de verdad) y evals de recall sobre Cold/core.
- [ ] **Tests de no-pérdida de datos.** Probar que consolidación/decay/forget NUNCA pierden
      lo que debían conservar (para "fiel").
- [ ] **Benchmark Pi vs servidor.** Latencia + memoria en una Raspberry Pi real. Valida
      "corre en cualquier máquina" con números.

### 🎯 Fidelidad (faithfulness)

- [x] **Procedencia + citas.** Cada `Fact`/`CoreMemory` guarda `source_session`,
      `source_agent` y `trust_level` (`types.rs`); `learn_fact_with_source` los
      escribe, y `SemHit` los devuelve en recall/búsqueda para que el agente **cite**
      en vez de inventar. `context.rs` los expone en el bloque de memoria inyectado.
- [x] **Confianza + ciclo de revisión.** `Fact.needs_review` + `decay_review_threshold`
      (config): la confianza que decae por debajo del umbral marca la memoria para
      revisión en vez de borrarla en silencio. `confirm_fact`/`reject_fact`/
      `facts_needing_review` cierran el ciclo; `context.rs` muestra un bloque
      "hechos pendientes de revisión" cuando los hay.

### 🔒 Robustez + privacidad universal (derecho de todos, configurable)

- [x] **Cifrado en reposo** del SQLite (opt-in, una sola flag `encryption_key` /
      `MNEMOS_KEY`). XChaCha20-Poly1305 a nivel de campo (`cipher.rs`); `keyguard.rs`
      se niega a abrir con la clave equivocada en vez de mezclar texto plano y cifrado
      en silencio.
- [ ] **Sensibilidad por memoria + redacción** (`<private>…</private>`) + **políticas de
      retención / olvido verificable**. Universal — útil a cualquiera, no solo a "regulados".
- [x] **Concurrencia multi-agente segura:** WAL + `busy_timeout` explícito (10s,
      `store.rs`) en vez de una cola de escritura propia — SQLite en WAL ya serializa
      los escritores; `busy_timeout` hace que el segundo espere en vez de fallar al
      instante con "database is locked". Verificado con escritores concurrentes reales
      contra el mismo fichero, incluyendo dos `Mnemos`/pools independientes abiertas a
      la vez (la aproximación más fiel a "dos procesos") — ver
      `crates/mnemos/tests/concurrency.rs`.

### ✨ Único (el foso real)

- [ ] **Razonamiento temporal/episódico:** herramientas tipo *"¿qué sabía en la fecha X?"*,
      *"¿cómo evolucionó mi entendimiento de Y?"*. El tiering+timestamps ya lo permiten; exponerlo.

#### ⭐ PILAR: la capa Cold como **modelo de usuario evolutivo, fiel y propiedad del usuario**

> Filosofía tomada de Hermes (aprender del usuario) **sin su dependencia** (Honcho es
> externo; Mnemos lo hace **local-first** en la capa Cold, mismo SQLite, offline, corre en Pi).
> No es feature nueva: es activar con intención la dimensión user-model de Cold + sintetizador.
>
> **Cimientos primero (no construir antes):** depende de **evals de recall (#1)** y
> **procedencia+citas (#2)**. Modelar al usuario sobre una base sin medir ni atribuir es
> edificar sobre arena. Orden: evals → procedencia → modelo de usuario.

Qué aprende (concreto, observable — NO inferencia psicológica especulativa):
- [ ] **Preferencias** (estilo, cómo le gusta que se hagan las cosas, herramientas).
- [ ] **Entidades recurrentes** (sus proyectos, personas, dominios).
- [ ] **Patrones** (qué pregunta/repite, cómo trabaja).

Las 4 reglas que separan "second brain útil" de "vigilancia":
- [ ] **1. Fiel con evidencia + cita.** Cada rasgo cita los episodios que lo sustentan +
      confianza. Inspeccionable ("creo que prefieres X por [estas 3 interacciones]"). Nunca inventar.
- [ ] **2. Transparente y editable.** El usuario ve, edita y borra su modelo, y puede APAGAR el
      aprendizaje. El modelo es **suyo**, no del vendor. (Antídoto contra lo invasivo = tu "sin restricciones".)
- [ ] **3. Corregible / auto-revisable.** Nueva evidencia que contradice un rasgo → se actualiza
      (usa conflict-on-write + decay de confianza). No fosilizar impresiones equivocadas.
- [ ] **4. Neutral, al servicio del recall.** Mejora qué memorias se recuperan/destacan; NUNCA
      targeting ni manipulación. Agnóstico de dominio.

El pago:
- [ ] Mejor **ranking de recuperación** según contexto y preferencias.
- [ ] **Síntesis personalizada** (daily notes / insights adaptados a lo que le importa).
- [ ] **Recall proactivo** (los "nudges" de Hermes) — **opt-in**; interrumpir mal es peor que no interrumpir.

### 🌐 Adaptable / adoptable por cualquiera

- [ ] **Namespaces / multi-tenancy + scoping** (por usuario/proyecto/agente; auto-scope opcional).
- [ ] **Interop import/export:** Obsidian, mem0, engram, Markdown. Baja la barrera a casi cero.
- [x] **MCP por HTTP + `mnemos mcp install` (2026-09-03).** `POST /mcp` (Streamable
      HTTP, Bearer) para ChatGPT/claude.ai/Gemini/n8n y clientes en otra máquina;
      `mnemos mcp install <cliente>` para los locales. La barrera de "cualquier IA"
      baja a un comando o un click.
- [ ] **Spec abierta del contrato de herramientas Mnemos** — para ser *el estándar* de memoria
      de agentes, no solo una implementación. Único + adoptable a la vez.
- [ ] **i18n / neutralidad cultural:** nada en el núcleo asume idioma o región.

### Top 3 honesto

1. ~~**Harness de evals de recall**~~ — ✅ hecho (2026-07-27): mide recall@k y falla ante
   regresiones. Queda ampliar el corpus por encima del pool y cubrir Cold/core.
2. **Procedencia + citas** — convierte "memoria" en "memoria fiel"; barato. **← ahora #1.**
3. **Cifrado + privacidad** — derecho universal por defecto; te abre a CUALQUIER usuario.

## Decommission (tras paridad verificada)

- [ ] Archivar `mnemos/` Go (tag + mover a `legacy/` o rama).
- [ ] Borrar binarios de 16MB comiteados en git del motor Go.
- [ ] Actualizar toda la doc (README, CLAUDE.md, GNOSTOR_STATUS.md) al estado Rust.

---

## Milestones sugeridos

- **Jul (semanas 1-2):** Fase 0 + Fase 2 (vectores ON, benchmark). *Victoria temprana visible.*
- **Jul-Ago:** Fase 1 (paridad MCP, incluido el grafo). *El trozo grande.*
- **Ago (fin):** Fase 3 cutover + decommission Go. **← fecha de corte.**
- **Después:** Fases 4-5-6 incrementales. De la Fase 6, arranca por el **harness de evals**
  (apuntala todo lo demás) en paralelo, desde ya.

## Regla de salida honesta

Si a la fecha de corte no alcanzaste paridad y el mantenimiento supera lo que disfrutas,
reevalúa sin culpa: adoptar engram + contribuir tu tiering upstream sigue siendo una
salida digna. El foso de Mnemos es tiering+sintetizador **+** ser de los primeros con
vectores locales reales bien hechos.
