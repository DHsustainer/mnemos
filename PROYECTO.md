# Mnemos — inventario y auditoría del proyecto

> **Qué es este archivo.** El inventario completo y honesto: todo lo que hay, lo que
> funciona, lo que está roto, lo que sobra y lo que falta. Se escribió recorriendo el
> repositorio y ejecutando lo que describe, no leyendo la documentación anterior.
>
> **Cómo se reparte con los otros documentos** — importante, porque tener dos "fuentes de
> verdad" es la forma más rápida de no tener ninguna:
>
> | Archivo | Responde a |
> |---|---|
> | **`PROYECTO.md`** (este) | *¿Qué hay exactamente, y en qué estado?* Inventario, deuda, roturas. |
> | [`ESTADO.md`](ESTADO.md) | *¿Por dónde vamos?* Bloqueantes vivos y los cinco hitos hasta terminar. |
> | [`MNEMOS_ROADMAP.md`](MNEMOS_ROADMAP.md) | *¿Por qué se diseñó así?* Guía de diseño e historia. |
> | [`README.md`](README.md) | *¿Cómo se usa?* Documentación de cara al usuario. |
> | [`CHANGELOG.md`](CHANGELOG.md) | *¿Qué cambió en cada versión?* |
>
> **Auditado el 2026-09-09** sobre `main` en `673dea1`, versión `0.2.0`.
> Cada cifra de aquí salió de un comando; los que no se pudieron comprobar llevan el
> sello `sin verificar`.

---

## 1. Resumen en treinta segundos

Mnemos es un motor de memoria persistente para agentes de IA: un binario, un SQLite, sin
nube. El **motor está hecho y muy probado**. Lo que no está resuelto es **cómo llega a la
gente**: la cadena de distribución está rota entera y CI lleva parado desde el 8 de
septiembre.

| | |
|---|---|
| **Código** | ~19 800 líneas de Rust + 7 525 de TypeScript |
| **Tests** | **262** Rust (170 en `mnemos` con el embedder real) + 26 de UI + 3 del instalador |
| **Calidad estática** | `clippy -D warnings` limpio · `fmt` limpio · `actionlint` limpio |
| **Deuda declarada** | **1** marcador `TODO/FIXME` en todo el repo (y es una palabra en prosa) |
| **Panics en producción** | **11** `unwrap/expect/panic` fuera de tests, en 7 ficheros |
| **Migraciones** | 8, aplicadas en orden al abrir |
| **Superficie MCP** | 22 herramientas por defecto (verificado en vivo) |
| **Release** | `v0.2.0` con 15 assets — **existe y funciona** |
| **Roto ahora** | Distribución (3 eslabones), CI (sin minutos), bundles de macOS |

---

## 2. Lo que hay: inventario por pieza

### 2.1 Crates de Rust

| Crate | src | tests | Nº tests | Estado |
|---|---:|---:|---:|---|
| `crates/mnemos` — motor: 3 capas, vectores, cifrado, consolidación, modelo de usuario | 6 687 | 5 491 | **161** | ✅ El núcleo, y el mejor cubierto |
| `crates/mnemos-core` — MCP (stdio + HTTP), API REST, config, sync, salud | 4 581 | 825 | **45** | ✅ |
| `crates/llm-router` — 6 proveedores + motor local | 2 007 | 17 | **13** | ⚠️ Tests casi todos inline; poca cobertura de los proveedores remotos |
| `crates/agent-core` — contexto, tooling, sintetizador | 1 201 | 206 | **8** | ⚠️ El sintetizador heurístico solo entiende dos frases (ver §4.3) |
| `crates/mcp-client` — cliente MCP saliente | 950 | 68 | **1** | ⚠️ **Casi sin probar.** 950 líneas con un test |
| `crates/skills` — loader + registry (formato Agent Skills) | 366 | 142 | **6** | ✅ |
| `crates/second-brain` — indexer + watcher | 255 | 216 | **7** | ✅ Desde 2026-09-08 |
| `cli` — binario `mnemos`, dashboard TUI, `model` | 2 386 | 136 | **21** | ✅ |
| `app-tauri` (Rust) | 1 350 | inline | **9** | ⚠️ Workspace aparte (ver §4.1) |
| `app-tauri/ui` (React 19 + TS) | 7 525 | 5 ficheros | **26** | ✅ |

### 2.2 Capacidades cerradas

**Motor.** Tres capas Hot/Warm/Cold + sesiones · consolidador heurístico y por LLM ·
FTS5 · embeddings multilingües MiniLM-L12 (384d) · KNN coseno sin extensiones · híbrido
RRF · cifrado XChaCha20-Poly1305 campo a campo con `keyguard` · decay de confianza y ciclo
`needs_review` · procedencia y citas por memoria · grafo de conocimiento · lápidas en el
sync · **modelo de usuario evolutivo** (rasgos con evidencia, corregible, apagable).

**Superficie.** 22 herramientas MCP por defecto sobre stdio y `POST /mcp` (Streamable
HTTP, Bearer) · API REST completa · webhooks HMAC · `mnemos mcp install` para 9 clientes ·
dashboard TUI · app de escritorio · embedder compartido por IPC (~30 MB/proceso en vez de
~1,1 GB).

**Operación.** `init`, `doctor`, `reindex`, `compact`, `restore`, `serve`, `daemon`,
`model`, apagado ordenado, servicio systemd/launchd, worker de Cloudflare.

### 2.3 Fuera de los crates

| Pieza | Estado |
|---|---|
| `scripts/install.sh` (+ `install-test.sh`) | ✅ Probado en CI ejecutándolo por un pipe, como se usa |
| `scripts/update-desktop.sh` | ✅ Actualiza la app de escritorio sin root, usando `gh` |
| `scripts/mnemos.service`, `*.plist` | ✅ En uso en esta máquina |
| `cloudflare/worker.js` | ❌ **Devuelve 502** (§3.1) |
| `skills-registry/` | ⚠️ 3 skills de ejemplo; el catálogo está vacío en la práctica |
| `.github/workflows/` | ✅ Correctos y validados con `actionlint` — pero no se ejecutan (§3.2) |

---

## 3. Lo que está roto ahora mismo

### 3.1 La distribución entera — **bloqueante de producto**

Comprobado en vivo el 2026-09-09:

```
https://mnemos.danielherrera.pro/install                        → HTTP 502
https://raw.githubusercontent.com/DHsustainer/mnemos/…/install.sh → HTTP 404
https://api.github.com/repos/DHsustainer/mnemos/releases/latest  → HTTP 404
```

El repositorio es **privado por decisión** (2026-09-08), y toda la cadena estaba escrita
dando por hecho lo contrario:

1. El worker hace proxy de `raw.githubusercontent.com`, que en un repo privado es 404. Su
   mensaje de error remite al mismo enlace que acaba de fallar.
2. El instalador no puede consultar la última versión: la API es 404 sin token.
3. Y no podría descargar el binario: las URLs de assets también exigen token.

**Nada de esto se arregla con más tests.** Hay que servir script y binarios desde un sitio
que no pida credenciales, o hacer público el repositorio. Es una decisión, no una tarea.

> Matiz importante: **la release funciona**. `v0.2.0` publica los 5 binarios de CLI con
> sus checksums y 5 instaladores de escritorio, y se verificó descargando el de Linux y
> usándolo (checksum, `init`, `doctor`, embeddings reales a 384d/8 ms, recall cruzando
> idioma, MCP con sus 22 herramientas). Lo que falla es **poder descargarla**.

### 3.2 CI parado — sin minutos de Actions

Desde el **2026-09-08 a las 01:57**, todos los jobs fallan en 3 segundos sin ejecutar un
paso y sin logs (`BlobNotFound`), incluidos los que no se han tocado. El corte es
inmediatamente posterior al workflow de release, que gastó cuatro jobs de macOS — que en
repo privado facturan ×10, y Windows ×2.

**Sin confirmar con datos**: el token no tiene permiso de facturación
(`user/settings/billing/actions` → 403). Mirar en *Settings → Billing*.

Consecuencia: **todo lo posterior a `87fe179` está verificado solo en Linux local**, no en
las tres plataformas. Salidas: esperar al reinicio mensual, subir el límite de gasto, o un
runner self-hosted (gratis en repos privados).

### 3.3 Los bundles de macOS no se publican

El binario compila entero y el `.app` empieza a empaquetarse, pero muere en
`security import: failed to import keychain certificate`. La causa **no es la falta de
certificado**: es que un secret inexistente llega igualmente como variable de entorno
**vacía** y tauri solo mira si está definida.

Ya está arreglado en el workflow (se hace `unset` de las variables de firma vacías), pero
**sin verificar** porque CI no corre. La release actual sigue sin `.dmg` ni `.app`.

### 3.4 La actualización automática de escritorio no existe

El updater de Tauri apunta a `releases/latest/download/latest.json`, que en un repo privado
es 404. Además, la clave `TAURI_SIGNING_PRIVATE_KEY` está malformada, así que no se generan
artefactos de updater ni el propio `latest.json`.

Mitigado con `scripts/update-desktop.sh`, que hace el mismo trabajo con `gh`. Un binario no
puede llevar dentro una credencial: la actualización automática de verdad exige releases
públicas o servidas desde otro sitio.

---

## 4. Deuda técnica

### 4.1 `app-tauri` es un workspace aparte

Tiene su propio `Cargo.lock` (188 KB) y está `exclude`-ido del workspace principal. Dos
consecuencias reales, ambas ya mordieron:

- `cargo build --workspace` **no lo toca**, así que sus tests no los corría nadie hasta
  que se añadieron explícitamente a CI.
- Las dependencias compartidas pueden derivar entre los dos lockfiles sin que nada avise.

No hay una alternativa cómoda —arrastra webkit y GTK—, pero conviene que esté escrito.

### 4.2 Dos representaciones del usuario conviviendo

`cold.set_user_profile()` guarda un **blob JSON libre** por usuario, y lo consumen
`agent-core/context.rs`, `app.rs` y tres herramientas MCP (`memory_get_profile`,
`memory_update_profile`). Desde el 2026-09-08 existe además `user_model`, con rasgos
estructurados, evidencia, confianza y las cuatro reglas.

Se solapan conceptualmente y ninguno sabe del otro. Hay que decidir si el blob se migra al
modelo estructurado, si se queda como espacio libre para el agente, o si se retira.

### 4.3 El sintetizador heurístico entiende dos frases

`HeuristicSynthesizer` solo reconoce `"my name is …"` y `"i prefer …"`, en inglés y con la
frase empezando exactamente así. Es la ruta **por defecto** —la que corre sin LLM
configurado—, así que en una instalación sin modelo local la consolidación produce casi
nada. Los episodios no destilados se conservan en backlog, así que no se pierde nada; pero
la promesa "funciona sin nube" rinde mucho menos de lo que parece.

Además es monolingüe, lo que choca con el i18n que pide H4 y con un producto cuya calidad
semántica se mide precisamente cruzando idiomas.

### 4.4 `mcp-client`: 950 líneas y un test

El cliente MCP saliente —el que permite a Mnemos hablar con **otros** servidores— es la
pieza menos probada del repositorio. Nada indica que esté rota; simplemente no hay forma de
saberlo.

### 4.5 Once `unwrap/expect/panic` en rutas de producción

Pocos y localizados, pero conviene revisarlos porque un panic en un servidor MCP se lleva
la sesión del agente por delante:

| Fichero | Nº |
|---|---:|
| `crates/mnemos-core/src/http_server.rs` | 3 |
| `crates/agent-core/src/synthesizer.rs` | 2 |
| `crates/mnemos/src/embed_ipc.rs` | 2 |
| `app-tauri/src/lib.rs`, `cli/src/main.rs`, `mcp_clients.rs`, `cipher.rs` | 1 c/u |

### 4.6 Deriva de documentación

El número de herramientas MCP no cuadra entre fuentes: el README dice **29**, el conteo de
definiciones en el código da **31**, y la superficie real por defecto son **22**
(verificadas en vivo). Los tres números pueden ser ciertos a la vez —hay herramientas no
expuestas por defecto— pero nada lo explica, así que en la práctica son tres cifras
contradictorias.

### 4.7 Cuatro ramas muertas

`feat/completar-plan`, `feat/cosecha-colibri`, `feat/robustez` y
`origin/feat/cosecha-colibri`. Las cuatro tienen **cero commits fuera de `main`**: ya está
todo fusionado. Son ruido y se pueden borrar sin perder nada.

### 4.8 Atribución inconsistente en el historial

Unos 20 commits del 2026-09-08 llevan trailers `Co-Authored-By` y `Claude-Session`, que
contradicen la convención del proyecto (los commits de `mnemos` no llevan atribución).
Limpiarlos implica reescribir esos commits y forzar `main`.

---

## 5. Lo huérfano o infrautilizado

| Qué | Diagnóstico |
|---|---|
| `skills-registry/` | 3 skills de ejemplo (`hello-world`, `daily-journal`, `rust-reviewer`). La maquinaria de skills está hecha y probada, pero el catálogo está vacío: hoy es una función sin contenido. |
| `memory_share` | La única herramienta MCP de la paridad original que nunca se implementó. Sigue citada como pendiente en H5. |
| Motor Go | **Ya no existe en el repositorio**: ni ficheros `.go`, ni `go.mod`, ni los binarios de 16 MB que el roadmap daba por commiteados. La tarea "decommission del Go" de H5 está de facto hecha y la documentación no se enteró. |
| Patrones (`TraitKind::Pattern`) | El tipo existe y se guarda, pero **nada lo produce**: el extractor no deriva patrones a propósito, porque deducir «cómo trabaja» de los hechos disponibles sería suponer, no observar. Hueco declarado, no olvidado. |
| `CLAUDE.md` | No existe. Las convenciones del repo viven en la cabeza de quien las escribió y en los mensajes de commit. |

---

## 6. Lo que falta para terminar

Resumen; el detalle vivo y con casillas está en [`ESTADO.md`](ESTADO.md).

### H1 · Que alguien pueda instalarlo — *bloqueado por decisión*
Todo el camino está hecho y verificado **contra el binario publicado**, salvo el último
paso: que se pueda descargar (§3.1). No depende de código.

### H2 · Que el sistema sea honesto sobre sí mismo — *casi cerrado*
Hecho: tests de no-pérdida (11 invariantes), corpus de recall por encima del pool, evals
sobre Cold, tests de TUI y `serve`, y presupuesto de latencia como gate.
**Queda una casilla:** el benchmark en Raspberry Pi, que hay que ejecutar *en* la Pi — con
la trampa de que su binario sale sin `fastembed` a propósito, así que mediría keyword-only
y no sería comparable.

### H3 · El foso: la capa Cold como modelo de usuario — *en marcha*
Hecho: almacén de rasgos, las cuatro reglas con test cada una, extracción automática desde
hechos, CLI `mnemos model` y **ranking personalizado** (coste medido: +0,8 ms de p95).
Falta: síntesis personalizada, recall proactivo *opt-in* y razonamiento temporal
(*«¿qué sabía en la fecha X?»*).

### H4 · Adopción por cualquiera — *sin empezar*
Sync por chunks (`export()` materializa la base entera en RAM y `push` la escribe como un
único JSON que git versiona completo cada vez) · sensibilidad y redacción por memoria ·
namespaces y multi-tenancy · interop con Obsidian/mem0/Markdown · spec abierta del contrato
de herramientas · i18n · jardinería en background.

### H5 · Cierre
Firma de código real · ARM64 con embeddings · `memory_share` · periodo de gracia ·
`CLAUDE.md`. (El decommission del Go ya está hecho — ver §5.)

---

## 7. Aspectos de mejora

Ordenados por relación entre valor y esfuerzo, no por gusto.

1. **Desbloquear la distribución** (§3.1). Sin esto, todo lo demás es trabajo para una
   sola persona. Servir desde R2 + el worker que ya existe es la opción más limpia con el
   repo privado; hacerlo público resolvería además CI (§3.2), que en repos públicos es
   gratis.
2. **Enseñarle idiomas al sintetizador heurístico** (§4.3). Es la ruta por defecto y hoy
   entiende dos frases en inglés. Cualquier mejora aquí se nota en todas las instalaciones
   sin LLM, que son las que el producto dice apoyar.
3. **Decidir qué pasa con el perfil JSON** (§4.2). Dos modelos del usuario conviviendo es
   deuda que crece sola: cuanto más se use el nuevo, más caro será unificarlos.
4. **Probar `mcp-client`** (§4.4). 950 líneas a ciegas en la pieza que habla con sistemas
   de terceros.
5. **Revisar los once panics** (§4.5). Barato, y en un servidor MCP un panic se lleva la
   sesión del agente.
6. **Llenar `skills-registry`** (§5) o retirar la función. Hoy es una promesa vacía.
7. **Cuadrar el conteo de herramientas MCP** (§4.6) y escribir `CLAUDE.md`. Media hora, y
   quita dos fuentes de confusión permanentes.
8. **Borrar las cuatro ramas muertas** (§4.7). Un minuto.

---

## 8. Verificación

Bloque reproducible. Lo que dice este documento sale de aquí.

```bash
export PATH="$HOME/.cargo/bin:$PATH"

# Calidad estática
cargo fmt --all -- --check                                   # ✅
cargo clippy --workspace --all-targets -- -D warnings        # ✅ limpio
actionlint .github/workflows/*.yml                           # ✅ limpio

# Tests
cargo test --workspace --release                             # ✅ 262 passed
MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed --release   # ✅ 170 passed
(cd app-tauri && cargo test)                                 # ✅ 9 passed
(cd app-tauri/ui && npm test)                                # ✅ 26 passed
bash scripts/install-test.sh                                 # ✅ 3/3

# Estado real de la distribución (los tres deberían ser 200 y no lo son)
curl -s -o /dev/null -w "%{http_code}\n" https://mnemos.danielherrera.pro/install
curl -s -o /dev/null -w "%{http_code}\n" https://api.github.com/repos/DHsustainer/mnemos/releases/latest

# Inventario
gh release view v0.2.0 --json assets -q '.assets | length'   # 15
git log --oneline | wc -l                                    # 111 commits
```

**Regla de mantenimiento:** ninguna afirmación entra en este archivo sin un comando que la
demuestre. Si al abrirlo la fecha de auditoría es vieja, lo primero es volver a correr este
bloque.
