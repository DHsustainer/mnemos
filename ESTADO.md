# Mnemos — Estado real del proyecto

> **Fuente de verdad.** Este archivo dice qué hay, qué está roto y qué falta para
> dar el proyecto por terminado. Es el único sitio donde se responde "¿por dónde
> vamos?". Todo lo demás es contexto:
>
> - [`PROYECTO.md`](PROYECTO.md) → **qué hay exactamente**: inventario completo, deuda
>   técnica, piezas huérfanas y lo que está roto, con la auditoría que lo respalda.
> - [`README.md`](README.md) → cómo se usa (documentación de cara al usuario).
> - [`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md) → por qué se diseñó así (guía de diseño e historia).
> - [`CHANGELOG.md`](CHANGELOG.md) → qué cambió en cada versión.
>
> **Regla de mantenimiento:** nada se marca `[x]` aquí sin un comando reproducible
> que lo demuestre. Cada afirmación de esta página lleva su evidencia o el sello
> `sin verificar`. Si al abrirlo la fecha de la última verificación es vieja, lo
> primero es re-correr el bloque [Verificación](#verificación) y actualizar.

**Última verificación completa:** 2026-09-08 · `v0.2.0` · rama `main`
> ⚠️ CI parado por falta de minutos desde el 2026-09-08 01:57 (§1.2): lo posterior a
> `87fe179` está verificado en local, no en las tres plataformas.

---

## Veredicto en una línea

El motor está hecho y probado (206 tests Rust + 26 de UI en verde), CI llegó a verde en
las tres plataformas por primera vez, y **`v0.2.0` existe de verdad**: 5 binarios de CLI
con sus checksums, verificados descargándolos y usándolos, no solo compilándolos.

Lo que se creía hecho y no lo estaba era **el camino del usuario nuevo**, roto en seis
sitios (B7–B12) y ninguno visible desde los tests que había. Ya está arreglado y vigilado
por tests.

Ahora el cuello de botella no es el motor, es **cómo llega a la gente**. Con el repo
privado por decisión, la cadena de distribución está rota entera —el dominio de
instalación devuelve 502 (§1.1)— y CI está parado por falta de minutos (§1.2). Hasta que
eso se resuelva, Mnemos funciona muy bien para quien tenga el token. Después, **el pilar
del modelo de usuario** de la capa Cold, que sigue sin tocar.

---

## 1. Lo que está roto ahora mismo

### 1.1 La distribución entera, porque el repo es privado *(decidido: sigue privado)*

**Decisión del 2026-09-08: el repositorio se mantiene privado.** Eso no es un problema en
sí, pero toda la cadena de instalación estaba escrita dando por hecho lo contrario, y hoy
**está rota en los tres eslabones**. Comprobado, no supuesto:

```
curl -I https://mnemos.danielherrera.pro/install                → HTTP 502
curl -I https://raw.githubusercontent.com/.../scripts/install.sh → HTTP 404
curl -I https://api.github.com/repos/DHsustainer/mnemos/releases/latest → HTTP 404
```

1. **El worker no sirve ni el script.** `cloudflare/worker.js` hace proxy de
   `raw.githubusercontent.com/DHsustainer/mnemos/main/scripts/install.sh`, que en un repo
   privado es 404. El worker devuelve 502 y su mensaje de error remite al mismo enlace
   que acaba de fallar.
2. **El instalador no puede preguntar por la última versión:** la API de releases es 404
   sin token.
3. **Y no podría descargar el binario:** las URLs de assets también exigen token.

Nada de esto se arregla haciendo más tests: hay que servir script y binarios desde un
sitio que no pida credenciales. El worker ya es dueño del dominio, así que es el sitio
natural. **Pendiente de decidir el cómo** (ver H1).

Lo que **sí** está verificado es todo lo demás del camino: los binarios publicados
funcionan, descargados y usados de verdad (ver H1). Lo que falta es que se puedan
descargar sin ser el dueño del repo.

### 1.2 CI está parado: sin minutos de Actions

Desde las **01:57 del 2026-09-08**, todos los jobs fallan en 3 segundos sin ejecutar un
solo paso y sin logs (`BlobNotFound`), incluidos los que tardan 5 segundos y no se han
tocado. El corte es inmediatamente posterior al workflow de release, que gastó cuatro
jobs de macOS —que en repo privado facturan ×10, y Windows ×2—.

```
01:03  jobs con pasos = 9/9   ← ejecutaba
00:40  jobs con pasos = 6/7   ← último CI verde (87fe179)
01:57  jobs con pasos = 0/7   ← aquí se corta
12:55  jobs con pasos = 0/7
```

Todo apunta a los minutos incluidos agotados o al límite de gasto. **No está confirmado
con datos**: el token no tiene permiso de facturación (`user/settings/billing/actions` →
403). Mirarlo en Settings → Billing.

Consecuencia práctica: **nada se puede verificar en CI hasta que haya minutos**. Los
commits posteriores a `87fe179` no han pasado por CI; ninguno toca código Rust (solo
`.github/workflows/`, `ESTADO.md` y `SIGNING.md`), y los dos workflows se validan en
local con `actionlint` —limpio, y pasa shellcheck a los `run:`—. Opciones: esperar al
reinicio mensual, subir el límite de gasto, o un runner self-hosted (gratis en repos
privados).

Los bloqueantes cerrados quedan aquí con su cierre para que no se repitan. B1–B6 son del
día; B7–B12, de la sesión de la noche: salieron de recorrer el camino del usuario nuevo a
mano y de escribir los tests que faltaban, y ninguno se veía desde los tests que había.

| # | Qué era | Cómo se cerró |
|---|---|---|
| B1 | `cargo fmt --check` fallaba en `cli/src/main.rs:687` y **CI estaba en rojo**: un `println!` demasiado largo hacía que rustfmt abandonara el brazo `Cmd::Mcp` entero. | Línea partida a mano; `cargo fmt --all` reformateó de paso `http_server.rs`, `mcp_clients.rs` y `http_api.rs`, que arrastraban el mismo problema. `--check` verde. |
| B2 | Cero tags y cero releases: `scripts/install.sh` abortaba en "Could not fetch latest release tag" y los 5 binarios del README no existían. | **Cerrado.** El tag se movió al commit verde y la release `v0.2.0` **existe**, con los 5 binarios de CLI, sus 5 `.sha256` y los 5 instaladores de escritorio (.deb, .rpm, .AppImage, .msi, -setup.exe). Verificado descargando el de Linux: checksum OK, `init`+`doctor` OK, embeddings ONNX **384d en 8 ms**, recuerdo y búsqueda cruzando idioma OK, `mcp install` y MCP por stdio (22 herramientas) OK. |
| B3 | Faltaba `LICENSE` pese a declarar Apache-2.0 en `Cargo.toml` y enlazarlo desde el README. | `LICENSE` Apache-2.0 canónico (md5 `3b83ef96…`) con el copyright relleno. |
| B4 | CI nunca corría `npm test`: los 26 tests de vitest existían y nadie los miraba. | Paso `Test` añadido al job `ui`, ahora `tauri UI test + build`. |
| B5 | CI nunca corría los tests de `app-tauri` (crate excluido del workspace; bundle solo en `workflow_dispatch`). | Paso `Test (app-tauri)` en el job `workspace`, en Linux, que es donde ya están las deps de GTK/WebKit. |
| B6 | La calidad semántica no se medía: los 3 tests tras `#![cfg(feature = "fastembed")]` compilaban a **cero tests** y CI solo hacía `check`. | Job nuevo `embeddings` con `--features fastembed` + `MNEMOS_EVAL_REAL=1` y el modelo cacheado. **7 tests que antes eran invisibles** ahora corren: alineación cross-lingüe ES↔EN, vectores por IPC bit a bit, y los 5 evals reales. |
| B7 | **`curl \| bash` no podía instalar nada.** Por un pipe, la entrada estándar de bash es el propio script: los 19 `read` del asistente se comían la línea siguiente del instalador. El config que salía era literalmente `identity: "IDENTITY="${IDENTITY:-mnemos}""`, sin clave de cifrado. | Se pregunta por `/dev/tty`; sin terminal, cada respuesta cae a su valor por defecto. Test de regresión `scripts/install-test.sh` + job `installer` en CI. |
| B8 | El instalador **moría en silencio absoluto** (exit 1, ni una línea) sin release publicada: `grep '"tag_name"'` devolvía 1 y `set -euo pipefail` mataba el script justo antes del `fatal` escrito para ese caso. | `\|\| true` en la sustitución. Cubierto por el mismo test. |
| B9 | **`mnemos init` borraba la configuración** que el instalador acababa de escribir: partía de `AppConfig::default()` y sobrescribía el fichero. Se perdían la clave de cifrado (que el usuario ya había guardado), el embedder y el LLM; y como también se descartaba `data_dir`, la base se creaba en `~/.mnemos/mnemos` dijera lo que dijera el config. | `init` parte de la config cargada y no toca un fichero existente; `--force` para regenerarla a sabiendas. 4 tests sobre el binario real. |
| B10 | `MNEMOS_KEY=` **vacía impedía arrancar** ("must be 64 hex chars, got 0") en vez de significar "sin clave". Un perfil de shell o una unit de systemd bastaban. | Vacío = no puesto, y los espacios alrededor de una clave válida se recortan. 5 tests. |
| B11 | **El config que `mnemos init` generaba en Windows no lo podía releer ni el propio binario.** El `data_dir` iba entre comillas dobles de YAML y `C:\Users\…` lleva un `\U` (escape unicode de 8 dígitos) y un `\.` inexistente: el comando siguiente moría en "load config". El test que existía usaba una ruta POSIX. | Comillas simples, donde YAML no interpreta escapes. 2 tests con la ruta escrita a mano, así que corren en las tres plataformas. |
| B12 | La release publicó **228 assets**: `bundle/**/*` subía el AppDir entero del AppImage (`libwebkit2gtk-4.1.so.0` de 95 MB, `im-cedilla.so`, `debian-binary`…). Además de dejar la página inservible, la avalancha de subidas tumbó el job de Linux **después** de construir bien el bundle. | Se nombra lo que se publica. Los 213 assets basura, borrados de `v0.2.0`. |

### 1.3 La memoria no se alimentaba *(resuelto el 2026-09-18)*

Una instalación real pasó nueve días con cuatro servidores MCP conectados y **cero
episodios**: no había ni un camino de entrada activo. Las herramientas MCP solo se usan si
el modelo decide usarlas, el segundo cerebro vigilaba una lista vacía, y la destilación
caía en un sintetizador heurístico que entiende dos frases en inglés. Ahora:

- **Hooks de Claude Code** (`mnemos record --hook`, `mnemos context`): cada prompt y cada
  respuesta se graban solos, en una sesión por conversación; al empezar sesión se inyecta
  la memoria relevante del proyecto (65 ms). Nunca bloquean al agente.
- **Consolidación con LLM local** (`local_llm` + `qwen3:8b` en Ollama): 4 de 4 episodios
  destilados donde el heurístico sacaba 1. Hot → Warm en 1 día (`hot_ttl_days: 1`).
- **Segundo cerebro** sobre la documentación de los proyectos (`.md`), con carpetas de
  dependencias, build y copias de terceros ignoradas: 993 documentos, 30 364 directorios
  vigilados en vez de ~257 000.
- **Modelo de usuario** aprendiendo en cada consolidación.
- Los 7 clientes MCP instalados en la máquina, conectados.

## 2. Lo que hay (verificado)

### Código

| Pieza | Líneas | Tests | Estado |
|---|---:|---:|---|
| `crates/mnemos` — motor 3 capas, vectores, cifrado, consolidación, modelo de usuario | 9 830 | 155 | ✅ |
| `crates/mnemos-core` — MCP (stdio + HTTP), HTTP REST, config, sync, health | 5 301 | 45 | ✅ |
| `crates/llm-router` — 6 proveedores + motor local | 1 980 | 13 | ✅ |
| `crates/agent-core` — contexto, tooling, sintetizador | 1 407 | 8 | ✅ |
| `crates/mcp-client` — cliente MCP saliente | 1 018 | 1 | ⚠️ apenas probado |
| `crates/skills` — loader + registry (formato Agent Skills) | 508 | 6 | ✅ |
| `crates/second-brain` — indexer + watcher | 244 | 7 | ✅ |
| `cli` — binario `mnemos` + dashboard TUI | 1 861 | 8 | ⚠️ el TUI y `serve` siguen sin probar |
| `app-tauri` (Rust) | 1 350 | 9 | ✅ (fuera de CI, ver B5) |
| `app-tauri/ui` (React 19 + TS) | 7 525 | 26 | ✅ (fuera de CI, ver B4) |

**Totales verificados hoy:** 262 tests Rust del workspace (170 en `mnemos` con
`fastembed`,
que activa 7 evals del embedder real) + 9 de `app-tauri` + 26 de vitest + 3 del
instalador, **todos en verde**. `cargo fmt --check` y
`cargo clippy --workspace --all-targets -D warnings`, limpios.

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

**Nada.** El árbol de trabajo está limpio (`git status` sin cambios).

`scripts/ingest/` se sacó del repo el 2026-09-07: los 3 scripts cargaban memorias
desde fuentes de una máquina concreta (rutas absolutas `/home/dhsustainer/…`, la
`opencode.db` del usuario, su `orca-data.json`, sus memorias de Claude Code). No
eran una herramienta del producto, así que viven en
`~/.local/share/mnemos/ingest/` con su README. El "arranque en frío" que pide el
roadmap sigue por escribir, y cuando se escriba será sin rutas hardcodeadas, con
`--dry-run` y detectando las fuentes en vez de suponerlas.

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
- [x] Arreglar el instalador: `curl | bash` no podía funcionar (B7, B8) y
      `mnemos init` deshacía lo que el instalador configuraba (B9, B10).
- [x] Probar el instalador como se usa —por un pipe, sin terminal— con `curl` y
      `mnemos` de mentira: `scripts/install-test.sh`, en CI (job `installer`).
- [x] **La release existe y publica los 5 binarios** (+ 5 `.sha256` + 5 instaladores de
      escritorio). Los bundles de macOS siguen fallando por el certificado de Apple (H5);
      no afectan al CLI, que es lo único que descarga `install.sh`.
- [x] Verificar el camino del usuario nuevo **contra el binario publicado**, no contra un
      build local: checksum, `init` → `doctor`, embeddings ONNX reales (384d/8 ms),
      `memory remember` + búsqueda cruzando idioma, `mnemos mcp install claude-code`, y
      MCP por stdio con sus 22 herramientas. Todo verde.
- [ ] **Que la descarga sea posible con el repo privado** (§1.1). Decidido que el repo
      sigue privado, así que hay que servir script y binarios sin credenciales. Falta
      elegir el cómo; el worker de Cloudflare ya es dueño del dominio.
      **Sin esto, H1 no está hecho.**
- [ ] Arreglar `cloudflare/worker.js`, que hoy devuelve **502**: hace proxy de
      `raw.githubusercontent.com`, que es 404 en un repo privado. Hasta que esto no
      funcione, `curl … /install | bash` ni siquiera baja el script.
- [ ] Recuperar CI (§1.2). Sin minutos no se verifica nada.
- [x] Decidir qué pasa con `scripts/ingest/`: fuera del repo (§3).

### H2 — Que el sistema sea honesto sobre sí mismo

- [x] **Tests de no-pérdida de datos** *(la casilla estaba sin marcar, pero los tests
      llevaban tiempo escritos)*: `crates/mnemos/tests/invariants.rs`, 11 tests —
      el olvido no vuelve por ningún camino de lectura ni tras reabrir, `export→import`
      conserva ids y fechas, importar dos veces no duplica, las lápidas sobreviven a un
      ciclo de sync completo y no borran de más, lo confiable aguanta 25 ciclos de
      consolidación + decay, y la consolidación no purga episodios vivos. El episodio
      expirado que **no** se destila tampoco se pierde: se queda en backlog
      (`integration.rs`). Verificado: `cargo test -p mnemos --test invariants` → 11/11.
- [x] **Corpus de recall por encima del pool.** 45 distractores suben el corpus de 20 a
      65 facts, contra un pool de 20. Medido ahí: **keyword 47%, híbrido 39%** — el
      híbrido queda *por debajo*, porque `HashEmbedder` mete ruido. El "89% vs 75%" del
      corpus pequeño era cobertura del pool, no criterio.
- [x] **Evals de recall sobre Cold / core.** 35 memorias de identidad (también por encima
      del pool) y 6 casos de paráfrasis y cruce de idioma. Con hash: 42%.
      **Con el embedder ONNX real: keyword 42% → híbrido 100%.** Es el foso del proyecto
      medido por primera vez, y en la capa que el roadmap marca como PILAR.
      Verificado: `MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed` → 132/132.
- [x] Tests para `second-brain` (0 → 7) y para el `cli` (2 → 6).
- [x] Tests para el dashboard TUI (9) y para `serve` (4). El mapa de teclas sale de
      `run_loop` a `App::on_key`, y la precedencia de puerto/clave/límite a
      `ServeSettings::resolve`; las dos vivían dentro de bucles de E/S y por eso no las
      probaba nadie. Destaparon dos fallos: en un panel vacío la flecha arriba
      seleccionaba una fila inexistente, y una `MNEMOS_HTTP_KEY` vacía habría dado un
      servidor **abierto** anunciándose como autenticado. CLI: 2 → 21 tests.
- [ ] **Benchmark Raspberry Pi vs servidor**: latencia y memoria con números.
- [x] **Presupuesto de latencia <100 ms**, medido y fijado como gate
      (`crates/mnemos/tests/latency.rs`). Con 500 facts y 35 core, en release:
      `recall_facts` **p95 5,47 ms**, `recall_core` p95 331 µs, keyword 4,67 ms,
      semántica 868 µs. Con el modelo ONNX real —la cifra de producción, que incluye
      embeber la consulta— **p50 5,16 ms / p95 9,04 ms**: once veces por debajo.
      El gate absoluto va sobre el motor con `HashEmbedder`; con el modelo real solo se
      informa, porque ahí se mediría la CPU del runner. Un segundo test vigila la
      **pendiente**: ×8 de corpus da ×7,6 (release) y ×7,5 (debug), o sea KNN lineal.
      Dato curioso: a esta escala FTS5 (3,3 ms) es más lento que el KNN coseno (0,7 ms).

### H3 — El foso: la capa Cold como modelo de usuario *(en marcha)*

> El roadmap lo marca como **PILAR** y exigía cimientos primero: evals (✅) y
> procedencia+citas (✅). Con Cold medido el 2026-09-08 (42% → 100% con el embedder
> real), los cimientos estaban puestos y esto arrancó.

> **Empezado el 2026-09-08.** `crates/mnemos/src/user_model.rs` + migración 008.
> El almacén, las cuatro reglas, la extracción automática, el CLI y el **ranking
> personalizado** están hechos y probados (35 tests). Falta la síntesis personalizada,
> el recall proactivo y el razonamiento temporal.

- [x] Las tres clases de rasgo existen y son **observables**: `Preference`, `Entity`,
      `Pattern`. No hay una cuarta para "cómo es" porque eso no se observa, se supone.
- [x] **Aprenderlos solo.** `extract_from_facts()` deriva preferencias y entidades de los
      hechos Warm ya destilados (no de episodios en crudo: un hecho ya trae sus citas).
      Vocabulario de predicados corto y explícito; los genéricos generan una clave por
      objeto para que dos preferencias distintas no se contradigan entre sí. Entidades:
      3 hechos distintos como mínimo. **Patrones no se extraen**, a propósito: deducir
      «cómo trabaja» sería suponer, no observar.
- [x] **`mnemos model`**: ver, corregir, borrar, apagar y aprender desde el CLI. La regla 2
      solo es cierta si el usuario puede tocarlo sin escribir SQL.
- [x] Regla 1 · **Fiel con evidencia**: `observe()` rechaza un rasgo sin citas, la
      evidencia se acumula sin repetir **incluida la contraria**, y `explain()` lo dice
      en una frase.
- [x] Regla 2 · **Transparente y editable**: ver, corregir, borrar uno, borrar todo y
      apagar. **Apagado de fábrica.** Apagar no borra: son dos decisiones distintas.
- [x] Regla 3 · **Corregible**: contradecir baja la confianza más rápido de lo que
      confirmar la sube; una observación suelta no derriba lo visto ocho veces, la
      insistencia sí; y bajo un umbral el rasgo se abandona.
- [x] Regla 4 · **Neutral**: los rasgos viven en otra tabla y ninguna ruta de recall los
      lee. El test los busca por `recall_facts`, `recall_core`, los dos híbridos, la
      búsqueda keyword y el export.
- [x] El pago · **ranking según contexto**. `RecallOptions.personalize` (apagado por
      defecto, opt-in por llamada, también en MCP) deja que los rasgos reordenen lo
      recuperado. El empujón es relativo al mejor resultado —los scores de RRF dependen
      del pool— y con peso 0,5 desempata entre parecidos sin derribar a un ganador claro.
      Coste: 5,87 → 6,65 ms de p95, medido en el gate de latencia.
- [ ] El pago · **síntesis personalizada** (daily notes / insights) y **recall proactivo**
      opt-in. Sin empezar.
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
cargo test --workspace --release                        # ✅ 262 passed, 0 failed
bash scripts/install-test.sh                            # ✅ 3/3 (instalador por pipe)
MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed   # ✅ 170 passed
(cd app-tauri && cargo test)                            # ✅ 9 passed
(cd app-tauri/ui && npm test)                           # ✅ 26 passed
gh release view v0.2.0 --json assets                     # ✅ 15 assets (5 CLI + 5 sha256 + 5 instaladores)
ls LICENSE                                              # ✅ Apache-2.0
```
