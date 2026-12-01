# Changelog

All notable changes to Mnemos are documented here.
Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

---

## [Unreleased]

### Added — la memoria de ficheros de Claude Code, al día y por trozos
- **`mnemos memory claude-sync`** pone las memorias core al día con
  `~/.claude/projects/*/memory/*.md`: cada nota se parte en trozos de hasta 450
  caracteres (lo que lee el modelo de embeddings) con `[claude-memory/<tipo>] <nombre>: `
  delante, y se guarda con `source_agent = claude-memory` y la ruta del fichero. Añade
  los trozos nuevos, retira los que ya no salen y los de ficheros borrados, y sustituye
  la importación entera de agosto de la misma nota. Sin `--apply` solo enseña lo que
  haría. Una carpeta vacía o que falta no retira nada.
- `claude_memory: {enabled: true}` hace que el daemon lo sincronice al arrancar y cada
  hora (apagado por defecto).
- Sobre una copia de la memoria real: 298 notas (solo 132 se habían importado) → 2 496
  trozos en 22 s; el examen de 122 preguntas pasa de 72 a **104** aciertos (MRR 0,31 →
  0,39). Ojo al leerlo: 58 preguntas se escribieron a partir de esas mismas notas (22 →
  53); en las otras 64, de 50 a 51.

### Added — reranker experimental para `mnemos_search` (apagado por defecto)
- Tras la búsqueda híbrida, un *cross-encoder* lee la pregunta junto a cada uno de los
  50 primeros candidatos y los reordena por si **responden**, no por si se parecen. Si
  falla o no responde, queda el orden híbrido.
- Se activa en el config: `reranker: {url: http://127.0.0.1:<puerto>/v1/rerank}` para un
  servidor local con la API `/v1/rerank` (llama.cpp, TEI, Infinity…), o
  `reranker: {model: bge-m3}` para el modelo en CPU dentro del proceso
  (`mnemos::rerank`). `pool` cambia los candidatos. Para medir sin tocar el config,
  `MNEMOS_RERANK_URL`, `MNEMOS_RERANK` y `MNEMOS_RERANK_POOL` mandan sobre él.
- Probado con `llama-server --reranking` (llama.cpp b12388, CUDA 13.5) y
  `bge-reranker-v2-m3-Q8_0.gguf`: 71 aciertos, 0,6 s por búsqueda, 1,2 GB de GPU con
  `-c 1024 -b 512 -ub 512`. Con esos tamaños `qwen3:8b` sigue entero en una GPU de 8 GB;
  con la FP16 y `-c 8192` se le iba un 20 % a la CPU.
- Medido con el examen de 122 preguntas sobre una copia de la memoria real (e5-small,
  sin reranker: 62 aciertos, MRR 0,31, 0,14 s por búsqueda):
  - `bge-reranker-v2-m3`: **71 aciertos**, MRR 0,35. En CPU (int8) 3,6 s por búsqueda;
    en la GPU (fp16, RTX 5050) 0,45 s, con la misma nota.
  - `mmarco-mMiniLMv2-L12`: 64 aciertos, 0,6 s en CPU. Fusionar su orden con el híbrido
    no lo arregla (64–66).
  - Menos candidatos empeora: con bge, 20 → 55 y 30 → 63.
  - Los trozos de documentos siguen sin compensar con reranker: 71 → 66.
- **Pool de 80 candidatos y con los documentos limitados a un quinto** antes de
  reordenar. Antes se cortaba a 50 contando documentos que el tope iba a quitar igual,
  y dejaban fuera hechos y notas que respondían. Sobre otra copia (base del día, 65 con
  reranker): 80 → 70; con las notas de la memoria de Claude partidas en trozos, 72; con
  120 candidatos, 73 pero 1,16 s por búsqueda.

### Added — modelo de embeddings elegible: `multilingual-e5-small`
- **`embedder: {kind: fastembed, model: e5-small}`** cambia el modelo local. Sin `model`
  sigue `minilm`, el de siempre: nada cambia hasta que se pida. Al cambiarlo, el daemon
  re-embebe la memoria al arrancar (en una copia real, 14 150 hechos y 5 502 memorias
  centrales en 1 min de reloj) y los clientes no usan un daemon que sirva otro modelo.
- **Prefijos `query: `/`passage: `** para la familia e5, que se entrenó con ellos. Van por
  el id del modelo (`embeddings::as_query`/`as_passage`) y se ponen al embeber, no en el
  texto guardado, así que valen igual con el embedder local, el del daemon o uno HTTP.
- Medido con un examen de 122 preguntas sobre una copia de la memoria real: **de 50 a 61
  aciertos** (MRR 0,25 → 0,30), mismo tamaño de modelo, misma dimensión (384), mismo
  corte de 128 tokens. Fuera de Mnemos se compararon también e5-base, bge-m3 y
  Qwen3-Embedding-0.6B: ninguno superó a e5-small y todos son más grandes.

### Changed — menos documentos por búsqueda
- **Los documentos ocupan como mucho un quinto de los resultados** (era un tercio). Con
  e5-small salían primeros en 44 de 122 preguntas y desplazaban hechos que respondían:
  con el tope nuevo, 59 → 61 aciertos y 707 → 621 tokens por búsqueda. Con MiniLM es
  neutro (50 → 49 aciertos, 436 → 385 tokens).

### Added — filtro de validez de hechos
- **Lo mal formado ya no entra en la memoria.** El destilador devuelve tripletas que pasan
  el esquema y no dicen nada; ahora se comprueban por código antes de guardarlas
  (`mnemos::validity`): se descartan las que tienen el objeto igual al predicado, un
  nombre de campo como predicado (`subject`), alguna parte vacía o al asistente como
  sujeto (el diario de la sesión no es memoria), y se **reparan** las que dejaron la frase
  entera en el predicado con el sujeto repetido como objeto. El informe del ciclo cuenta
  los descartados (`facts_rejected`).
- **`mnemos memory clean [--apply] [--all]`** pasa el mismo filtro a lo ya guardado. Sin
  `--apply` solo enseña lo que haría. Lo retirado queda en la historia con el defecto
  como motivo; lo reparado conserva su id, y nunca se repara hacia una clave que ya es de
  otro hecho.
- Medido sobre una copia de una instalación real (12 058 hechos): 504 retirados, 218
  reparados, 69 sin tocar. El examen **no cambia** (9/16, MRR 0.34); los tokens por
  búsqueda bajan de ~375 a ~355. Quita ruido, no recupera respuestas.

### Added — copia de seguridad automática
- **El daemon hace una copia al día**, al arrancar y en cada vuelta del ciclo si falta la
  de hoy: `mnemos-auto-AAAA-MM-DD.db` en `backups/`, coherente (`VACUUM INTO`) y
  verificada. Conserva 7 diarias y, de ahí hacia atrás, una por semana durante 4 semanas
  (`backup.keep_daily`, `backup.keep_weekly`; `backup.auto: false` la apaga). Las copias
  viejas solo se borran cuando la de hoy existe, y las hechas a mano no se tocan nunca.
- **`mnemos doctor` avisa** si las copias están apagadas, si no hay ninguna o si la última
  tiene más de dos días.
- Simulacro sobre una copia de una instalación real: el daemon crea la copia al arrancar;
  tras borrar todos los hechos y la memoria central, `mnemos restore` devuelve los 11 554
  hechos y las 5 382 memorias, con `integrity_check` correcto y la búsqueda funcionando.

### Added — examen de memoria programado
- **El daemon pasa el examen una vez al día** si existe `exam.yaml`, y deja el resultado
  en `exam-history.jsonl`. Buscar para el examen no cambia la memoria.
- **`mnemos doctor` avisa si la memoria responde peor**: compara la última pasada con la
  mejor de las 30 anteriores que tengan las mismas preguntas, y dice cuáles se han
  perdido. Cambiar las preguntas no cuenta como bajada. En una instalación real detectó
  una caída de 10/16 a 9/16 en cuatro días sin que nadie tocara nada: los hechos nuevos
  habían desplazado al bueno.

### Fixed — bloque de inicio de sesión
- **Las ocho primeras líneas ya no son entidades.** El bloque que recibe el agente al
  empezar gastaba sus ocho líneas de «lo que se sabe del usuario» en `api = API`,
  `app = app`… (las entidades con más confianza, por orden alfabético), iguales en todas
  las sesiones de todos los proyectos. Ahora solo entran preferencias y patrones vistos
  más de una vez o fijados por el usuario.
- Un hecho promocionado a core ya no sale dos veces en el bloque.
- Tampoco en la búsqueda de los agentes (`mnemos_search`): si el mismo texto sale como
  hecho y como core, se queda el mejor puntuado.

### Medido y descartado — vaciar la memoria central
- De 5 381 memorias centrales, 5 106 son copias literales de hechos (`consolidated`).
  Sobre una copia: borrarlas todas **empeora** el examen (9/16 → 8/16) y triplica los
  tokens por búsqueda (~366 → ~1 074), porque su hueco lo ocupan memorias manuales
  largas. Borrar solo las 1 632 cuyo hecho ya no existe no cambia los aciertos y baja el
  MRR (0.34 → 0.30). No se ha tocado.
- Limitar cuántas memorias centrales entran en los 10 resultados tampoco es una mejora
  fiable: con 4 el examen sube a 10/16, con 0, 2 o 3 baja a 8/16. Las respuestas están
  entre los puestos 6 y 10 y cualquier corte las mueve; con 16 preguntas eso es ajustar
  al examen, no mejorar la búsqueda. No se ha dejado ningún tope.
- **Lo que falla es el orden, no el destilado.** Con un examen ampliado a 64 preguntas
  (40 aciertos), de las 17 que no acierta, 16 tienen la respuesta guardada como hecho o
  memoria central; pidiendo 100 resultados aparecen 13. Ampliar los candidatos que se
  fusionan (48 → 100, 200, 400, 1 000) no cambia nada: 38–40 aciertos en todos los
  casos. Queda por probar un reordenado (reranker) sobre los candidatos.

### Security — auditoría de seguridad
- **La API HTTP sin clave ya no responde a páginas web.** Con CORS abierto del todo y sin
  autenticación por defecto, cualquier página abierta en el navegador podía leer
  `/v1/export` (la memoria entera, descifrada) o escribir hechos. Sin clave, ahora solo
  se atiende lo que no trae un `Origin` ajeno ni un `Host` que no sea esta máquina (DNS
  rebinding), y CORS solo admite orígenes locales. Con clave, cualquier origen que la
  presente.
- **`mnemos serve --host 0.0.0.0` exige clave.**
- La clave se compara en tiempo constante. El límite de peticiones va **después** de la
  autenticación, con un cubo aparte para los intentos fallidos: antes cada clave inventada
  abría un cubo nuevo (memoria sin tope, límite esquivable). Lotes MCP de 100 como mucho.
- **Ficheros privados.** La base, su WAL, el config, las copias, los logs y la cola quedan
  en `600`/`700` (estaban en `644`/`775`). El config se escribe de forma atómica.
- **`skills uninstall ../..` borraba el directorio de datos.** Los ids de skill se validan.
- **`sync push` subía la memoria en claro** aunque la base estuviera cifrada. El export
  viaja sellado con la clave de la base; un fichero manipulado no se importa. `git clone`
  sin transporte `ext::`.
- **El redactor dejaba pasar contraseñas con forma de marcador**: `$uper$ecret9`,
  `[Hunter2xyz]`, `<Tr0ub4dor&3`, `MyExample#2024`.
- **Olvidar un hecho borra también su historia**, y vuelca el WAL. **Un fichero borrado
  sale de la memoria** (lo ya destilado de él se conserva).
- **El segundo cerebro no sigue enlaces que salen de las carpetas indexadas**, y nunca
  entra en `.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`, `.password-store` ni `secrets`.
- **La memoria que se inyecta al empezar sesión va delimitada** (`<memoria>…</memoria>`)
  como dato, no como instrucción.
- **El instalador no instala un binario que no pudo verificar** (antes avisaba y seguía).
  `MNEMOS_ALLOW_UNVERIFIED=1` para una release antigua sin checksum.

### Changed
- **El esquema lleva versión** (`PRAGMA user_version`, hoy 16): las migraciones corren una
  vez, no en cada apertura, y un binario no abre una base de una versión posterior. Hay
  prueba de actualización desde el esquema de la primera versión.
- La pregunta de una búsqueda se embebe una sola vez entre capas. Sin efecto medible en
  la latencia (222–262 ms antes y después).
- **La búsqueda por palabras usa un índice de texto completo** (FTS5, ranking BM25) y ve
  todos los hechos, no solo los 5 000 más recientes. Medido con el examen sobre la base
  real: mismos 7/16 aciertos, pero mejor colocados (MRR 0,14 → 0,30), ~384 tokens por
  búsqueda (antes ~581) y p50 125 ms (antes 267). A cambio, las respuestas que solo
  aparecían dentro de un documento entero bajan de 4 a 2. Con cifrado activo el objeto
  de los hechos no entra en el índice y la búsqueda descifra en memoria, como antes.
- Probado y **descartado**: leer todos los hechos contando coincidencias (5/16), y
  ordenar documentos y hechos en listas separadas (0 respuestas en documentos).

### Added
- **Los ficheros de instrucciones (`CLAUDE.md`, `AGENTS.md`) se destilan regla a regla y
  enteros.** Antes se leían solo sus primeros 6 000 caracteres y salían como mucho 8
  hechos, casi todos títulos de sección; las reglas de trabajo del final no llegaban a la
  memoria. Ahora van por secciones, con un prompt propio, y las reglas que comparten
  sujeto y predicado se unen en vez de pisarse. Examen sobre la base real: **de 7/16 a
  10/16** (MRR 0,30 → 0,38).
- Al volver a destilar un documento, los hechos de la vez anterior que ya no salen pasan
  a la historia (`redistilled`) en lugar de quedarse vigentes para siempre.
- `mnemos memory distill --match <ruta> [--limit N] [--apply]`: destila a petición. Sin
  `--apply` solo enseña qué hechos saldrían y cuáles se retirarían.
- `mnemos memory repair-confidence [--dry-run | --undo <fichero>]`: estima la confianza
  que destruyó el decaimiento compuesto (documentos a 1.0; hechos desde una base de 0.9
  según su antigüedad) y retira las marcas «revisar» que solo él había puesto.

### Fixed — la memoria podía perder o degradar lo que guardaba (auditoría de fiabilidad)
- **El decaimiento se componía.** Cada pasada multiplicaba la confianza ya rebajada por
  el factor de todos los días desde `updated_at`, sin mover la fecha: el exponente crecía
  como n(n+1)/2. En la memoria real, **7 588 de 11 434 hechos (66 %) estaban por debajo
  de 0.01**. Ahora la confianza se calcula siempre desde una base fija
  (`facts.base_confidence`, migración 15): diez pasadas dan lo mismo que una. Los
  documentos del segundo cerebro no decaen. Las filas antiguas conservan la confianza
  que tenían; la ya perdida no se recupera sola.
- **El decaimiento ya no borra.** Lo que cae por debajo de `decay_min_confidence` pasa a
  la historia con motivo `decayed`, y el valor por defecto es `0.0` (antes `0.05`: con el
  fallo anterior, un hecho nuevo se borraba a los ~16 días).
- **Un fragmento que el modelo no leyó ya no se archiva como destilado.** Un fallo del
  LLM en un fragmento se convertía en «cero hechos», y si otro fragmento de la sesión
  daba alguno, la sesión entera se daba por leída.
- **«Nada duradero» es una respuesta válida.** Una sesión leída sin hechos se archiva;
  antes se reintentaba cada hora para siempre (17 episodios con hasta 315 intentos).
- **Tope de intentos** (`consolidation_max_attempts`, 5): lo que el modelo no sabe leer
  se aparta sin borrarse; `mnemos memory retry` lo devuelve a la cola. Un motor que no
  contesta no gasta intentos.
- **Cada sesión se cierra por separado**: el fallo de una, o de la promoción a core, ya
  no deja sin archivar a las demás ni hace repetir sus llamadas al LLM.
- **Las llamadas al modelo tienen tope de espera** (10 s de conexión, 600 s de silencio).
  Un motor que aceptaba la conexión y no contestaba colgaba el consolidador para siempre.
- **`memory_prune` ya no borra nada.** Borraba los episodios caducados, que son justo
  los que esperan destilado.
- **`mnemos backup` copia una imagen coherente** (`VACUUM INTO`, WAL incluido), la
  verifica con `integrity_check`, no pisa otra copia y la deja en `600`. **`mnemos
  restore`** verifica la copia, se niega con el daemon en marcha, aparta la base
  anterior en vez de sobrescribirla y no deja su WAL al lado.
- **Un mensaje que el hook no puede grabar va a una cola** (`<data_dir>/spool/`,
  redactado y `600`) que el daemon o el siguiente hook graban después. Antes se perdía.
  El hook espera 15 s como mucho.
- **El daemon se apaga al momento.** Se quedaba colgado hasta que systemd lo mataba a
  los 90 s, en cada reinicio y cada apagado del equipo.
- Las migraciones que añaden columnas toleran que dos procesos abran la base a la vez.

### Fixed — el juez de contradicciones cerraba hechos buenos en producción
- Con el juez por lotes, la obsolescencia automática cerró **42 hechos en dos horas** en
  la memoria real, y casi todos eran buenos («api-core no guarda contraseñas», cerrado
  por «api-core está en procedimientos adicionales»). Los sujetos genéricos («PR»,
  «panel», «API») hacían pasar cualquier hecho por «la misma cosa». Los 42 se
  restauraron desde la historia (`mnemos memory restore-superseded`); unos 18 que eran
  memoria core quedaron solo como hechos.
- **Un par por llamada.** Sobre 34 pares etiquetados: 8/12 contradicciones detectadas y
  0 falsos positivos (por lotes: ~1 de 4). Sobre los 42 cierres reales: 2 de 39 (5 %).
  Dos NLI multilingües con licencia MIT (mDeBERTa-v3, MiniLMv2) fueron peores como juez
  y no compensaban como filtro previo (≤ 30 % de llamadas ahorradas).
- **El juez propone, la persona decide** (`supersession: review`, por defecto): lo
  contradicho va a la cola de revisión de la app con lo que lo contradice y un botón
  «Ya no es verdad» que lo pasa a la historia. `off` y `auto` siguen disponibles.
- La historia guarda ahora también las citas y la confianza en la fuente (migración 13):
  los 42 restaurados volvieron sin su cita exacta.

### Added — cada agente graba en la misma memoria
- `mnemos record --client <agente> --cwd <carpeta>`: sesiones `opencode:…`, `hermes:…`
  con su proyecto, como las de Claude Code.
- `integrations/opencode/mnemos-record.js` (plugin v2: hook `prompt` y evento
  `session.text.ended`; sin subagentes; la carpeta sale de `ctx.location.directory`) e
  `integrations/hermes/mnemos-hook.sh` (hooks `pre_llm_call`/`post_llm_call`). Probados
  contra una base aislada: Hermes de punta a punta con su payload de prueba; OpenCode
  graba los mensajes del usuario, la respuesta no se pudo probar (sesión del proveedor
  caducada).

### Added — citas exactas e historia visible
- Los mensajes van numerados al LLM y cada hecho cita los suyos (`sources`): en una
  sesión real de 30 episodios, de citar los 30 a citar 1, y las 6 citas revisadas eran
  correctas. Lo no citado se archiva igual: el LLM lo leyó.
- La ficha de una entidad en la app muestra «Lo que dejó de ser verdad», con el
  intervalo y el motivo.

### Added — cifrado completo, con la clave en el llavero del sistema
- La tabla de vectores guardaba el texto de cada hecho **en claro** aunque la base
  estuviera cifrada; ahora `text` y `payload` se cifran.
- `mnemos key encrypt-existing` cifra lo que ya estaba en claro (antes solo se cifraba
  lo que se reescribía). Sobre una copia real: 37 880 valores en 206 s, mismos aciertos
  en el examen, búsqueda de ~275 a ~460 ms. Hay que compactar después (`mnemos
  compact`): SQLite deja el texto viejo en páginas libres.
- `mnemos key generate --keyring` / `show` y `encryption_keyring: true`: la clave en
  GNOME Keyring (o el Llavero de macOS) en vez de un fichero junto a la base.
- Limitación: los **sujetos** (nombres de entidades, rutas de documentos) siguen en
  claro; los necesitan la búsqueda, el grafo y la deduplicación.

### Changed — el segundo cerebro, más ligero y de todo el equipo
- No indexa worktrees (se reconocen por su `.git`, se llamen como se llamen) y retira
  del índice las copias que ya tenía, también de worktrees borrados: de 2 348 a 1 288
  documentos, y de 43 122 a 31 387 directorios vigilados.
- Acepta ficheros sueltos como raíz (`~/.claude/CLAUDE.md`, `~/AGENTS.md`): se vigila su
  carpeta sin indexar el resto. Examen: **6/16** (antes 5).
- El grafo de la app ya no lanza «Container has no width» en cada fotograma mientras otra
  vista está abierta.
- Release ARM64 en un runner ARM nativo y con embeddings (sin verificar todavía: el repo
  es privado y no consta que el plan tenga runners ARM).

### Added — el segundo cerebro pasa a ser memoria
- **Destilación de documentos.** Un documento entraba como fichero entero: se podía
  buscar, pero la memoria no sabía lo que decía (en la línea base del examen, 9 de 16
  respuestas existían solo dentro de documentos). Ahora, tras las conversaciones, cada
  ciclo destila unos pocos documentos (`document_distill_per_cycle`, por defecto 3) con
  instrucciones propias: qué es el proyecto, decisiones y su porqué, arquitectura,
  dónde corre cada servicio, reglas. Los hechos citan el fichero (`source_session =
  file://…`, `source_agent = second-brain`), pasan por la misma obsolescencia que los de
  conversación y cuelgan en el grafo del proyecto del documento.
- Primero `CLAUDE.md`/`AGENTS.md`, luego `README`, arquitectura y planes, `docs/`, y los
  más recientes. **Se saltan las copias en worktrees** (`/.wt-`: el 39 % de los 2 348
  documentos indexados) y un mismo contenido se destila una sola vez. Un documento no se
  repite hasta que cambia (migración 12: `document_distillations` con su hash). Solo
  con cargador, como el resto de la consolidación. El sintetizador heurístico no da
  documentos por leídos.

### Added — validez temporal: la memoria sabe qué dejó de ser verdad
- **Historia de los hechos** (`fact_history`, migración 11). Cambiar el valor de un
  hecho ya no lo pisa: «usa Rust» manda «usa TypeScript» a la historia con el intervalo
  en que fue verdad (`replaced`). Los documentos del segundo cerebro no generan
  historia. Cifrada en disco si la base lo está. Nueva herramienta MCP
  `mnemos_history`: qué había antes y desde cuándo cambió.
- **Obsolescencia entre hechos distintos** (`superseded`). Al consolidar, cada hecho
  nuevo se compara con los vigentes del mismo sujeto y los más parecidos; si el juez
  dice que hablan de lo mismo y no pueden ser verdad a la vez, el viejo sale de lo
  vigente, de los vectores y de core, y queda en la historia con quién lo sustituyó.
- Medido con `qwen3:8b` sobre episodios reales. La primera versión («lista los
  obsoletos») cerró **19 hechos de 19 mal** en un episodio; se reescribió como veredicto
  obligatorio por par (`same_thing` y `both_true`). La versión final: **0 falsos
  positivos en 8 intentos, pero solo detecta 1 de cada 4 contradicciones reales** (el
  caso de k3s, según el orden en que se le presenten los candidatos). Se deja así a
  propósito: un dato caducado que sobrevive un ciclo es lo que pasaba siempre; cerrar
  uno bueno sería peor.

### Added — documentos por trozos (apagado por defecto)
- `mnemos::chunks`: cada documento se puede vectorizar por trozos de ~450 caracteres
  (lo que el modelo lee: 128 tokens). Hasta ahora el único vector de un documento solo
  representaba su principio. Relleno en segundo plano, solo con cargador.
- **Apagado** (`document_chunks: false`): sobre la memoria real no mejoró ningún acierto
  del examen y triplicó la base (97 → 298 MB, 49 777 trozos), duplicó la latencia
  (227 → 493 ms) y costó 34 min de CPU.

### Changed — los documentos no desplazan a los hechos
- `mnemos_search` deja como mucho un tercio de documentos entre los resultados. Un
  documento menciona de todo y expulsaba a hechos que respondían mejor. Examen: 5/16
  aciertos, ~707 tokens por búsqueda.

### Fixed — una búsqueda costaba ~34 000 tokens
- El recall devolvía los documentos del segundo cerebro **enteros** (el objeto del hecho
  es el fichero completo). Ahora cada resultado largo se recorta a la ventana de ~700
  caracteres con más palabras de la consulta, conservando la ruta (`file://… content`)
  para abrir el resto. `mnemos_search` devuelve además `limit` resultados **en total**:
  antes eran `limit` hechos y otros `limit` de core. La búsqueda vive en
  `mcp_server::agent_search`, que es lo que usa también `mnemos exam`.
- Medido con el examen sobre la memoria real: **de ~34 100 a ~730 tokens por búsqueda
  (−98 %)**, mismos aciertos (5/16) y mismo MRR. Lo que se pierde: de las 9 respuestas
  que solo estaban dentro de documentos, 5 ya no aparecen en el fragmento ni en los 10
  primeros. La pregunta y la respuesta no comparten palabras («¿con qué plataforma
  despliega?» → «Dokploy»); lo arregla indexar los documentos por trozos, no recortar
  mejor.

### Added — examen de memoria (`mnemos exam`)
- Preguntas con respuesta conocida (`~/.mnemos/exam.yaml`, fuera del repo: son datos del
  usuario) lanzadas contra la misma búsqueda que `mnemos_search`, sin sumar calor. Mide,
  por pregunta: si la respuesta está en un hecho o memoria core y en qué puesto; si sale
  **antes** un dato caducado (`stale`); si solo aparece dentro de un documento entero del
  segundo cerebro (eso no es recordar); y los tokens y la latencia de la búsqueda.
  Resumen con aciertos, MRR y coste; cada ejecución se apunta en
  `~/.mnemos/exam-history.jsonl` para comparar versiones. `--init` crea una plantilla
  con datos inventados; `--json` da el informe completo.
- Línea base sobre la memoria real (16 preguntas verificadas): **5/16 aciertos**, 9 solo
  dentro de documentos, 2 fallos, MRR 0,12, y **~34 000 tokens por búsqueda** de media
  (máximo ~61 000): la búsqueda devuelve documentos enteros.

### Changed — Mnemos gasta mucha menos batería
- **En batería no se consolida.** Un ciclo pone el LLM local en la GPU a ~70 W
  (medido: 1,6 s de GPU por episodio; un día de 416 episodios ≈ 20 % de una batería de
  60 Wh). Ahora el daemon lo aplaza mientras la batería se descarga, mira cada 5 min si
  volvió el cargador, y al volver se pone al día sin esperar una hora por lote. Nada se
  pierde: los episodios esperan sin caducar. `consolidate_on_battery: true` para
  consolidar igual. Las baterías de periféricos (`scope = Device`) no cuentan.
- **La promoción ya no repite trabajo.** Cada ciclo volvía a escribir y a **vectorizar**
  todas las memorias core ya promocionadas (444 en una prueba sobre la base real) y las
  contaba como nuevas. Ahora se salta lo ya promocionado y no se recalcula un vector que
  ya existe para ese modelo.
- **Las confirmaciones sueltas no llegan al LLM** («sí», «continúa», «de acuerdo»…). Lista
  cerrada y conservadora: lo que pueda llevar un hecho, por corto que sea, se envía.
- `consolidation_chunk_chars` (por defecto 6 000) hace configurable el tamaño de
  fragmento. Subirlo **no** ahorra: sobre los mismos 60 episodios, 12 000 gastó un 23 %
  más (2,73 frente a 2,22 Wh).

### Changed — destilar ya no borra: las conversaciones se archivan para siempre
- El consolidador **borraba** cada episodio en cuanto lo destilaba en hechos. Pero un
  hecho es un resumen, y resumir pierde el matiz y el porqué. Ahora el episodio se
  **archiva**: deja de caducar (`expires_at = NULL`) y apunta cuándo se destiló
  (`distilled_at`, migración 10). No vuelve a consolidarse ni lo toca `purge_expired`;
  solo un borrado explícito del usuario lo elimina. Probado sobre una copia de la base
  real: 1 032 episodios antes del ciclo y 1 032 después, con 200 archivados.
- `ConsolidationReport::episodes_purged` pasa a ser `episodes_archived` (con alias de
  lectura). La API HTTP y los webhooks emiten `episodes_archived`.

### Fixed — la consolidación se quedaba sin LLM si Ollama arrancaba después
- Al encender el equipo, el daemon y Ollama arrancan a la vez y el daemon solo buscaba
  el motor local **una vez**. Con `consolidation_model: local/<modelo>` fijado, cada
  ciclo fallaba con `unknown provider: local` hasta el siguiente reinicio: en producción,
  714 episodios atascados sin destilar. Ahora, si el motor no estaba al arrancar, se
  vuelve a buscar antes de cada ciclo y se adopta en cuanto aparece. Verificado con un
  daemon real que arranca sin motor y lo adopta en el primer ciclo.

### Changed — `fastembed` va por defecto en el CLI
- Un `cargo build -p mnemos-cli` a secas dejaba producción sin embeddings sin ningún
  error (pasó el 2026-10-20). Ahora es la feature por defecto; sin ONNX se pide con
  `--no-default-features`, que es lo que hace la release de ARM64.

### Docs
- `docs/como-funciona.md`: qué hace Mnemos, sus niveles, la consolidación paso a paso,
  limitaciones conocidas y qué más se puede automatizar.

### Fixed — el export perdía datos
- **`WarmStore::all()` y `ColdStore::list_core()` cortaban en 1 000 sin decirlo.** El
  export —y con él cada `sync push` y cada copia por JSON— llevaba solo los 1 000 hechos
  y las 1 000 memorias core más recientes. En una base real con 4 028 hechos y ~3 800
  memorias core se habrían quedado fuera ~3 000 y ~2 800. Ahora devuelven todo; quien
  quiera una página usa `page` / `list_core_page`. Test de no-pérdida nuevo
  (`export_carries_everything_past_one_thousand`): con el tope, 1 000 de 1 050.
- `mnemos doctor` decía «1000 facts, 1000 core memories» por la misma razón; ahora cuenta.

### Added — el grafo de conocimiento
- **`mnemos::graph`**: entidades, proyectos y documentos construidos al vuelo sobre los
  hechos, con la procedencia de cada relación. Los proyectos salen del directorio de cada
  sesión (repo git, worktrees incluidos); los documentos del segundo cerebro se unen a las
  entidades más específicas que nombran. Con 4 028 hechos reales: 0,15 s; 0,35 s con
  documentos.
- **Fusión de entidades** (`entity_aliases`, migración 009): `user`/`usuario` fusionados de
  serie, el resto a mano. Reversible y sin reescribir hechos.
- **`mnemos graph`** (`show`, `entity`, `merge`, `unmerge`, `aliases`; `--json`).
- **App de escritorio rehecha alrededor del grafo**: Grafo (sigma.js/WebGL, filtros por
  proyecto, línea de tiempo «qué sabía en esta fecha», capa de documentos), ficha de
  entidad con procedencia y acciones (olvidar, confirmar, fusionar), Revisar y Fuentes
  (qué cliente aporta cuánto). Fuera: chat, sesiones, skills, cortex y el Brain manual.
- **`crates/judge`**: cliente del protocolo System One (`/v1/systemone`) para jueces de
  decisiones tipadas —Laya local o Jev—. Aún no lo usa nada; ver la exploración de Laya.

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
