# Cómo funciona Mnemos

Mnemos es una **memoria persistente para agentes de IA** que vive en tu máquina. Graba lo
que hablas con tus agentes, lo destila en hechos con un modelo local y se los devuelve a
cualquier agente que lo pida. Nada sale del equipo: la base es un SQLite local, los
embeddings y el modelo de destilado corren en local.

Este documento explica qué piezas hay, por dónde entra y sale la información, cómo
funciona la consolidación y qué se puede automatizar más.

---

## 1. La idea en una frase

> Tus conversaciones entran crudas, se quedan un tiempo como **episodios**, se destilan en
> **hechos** (`sujeto — predicado — objeto`) y los más sólidos se promocionan a
> **memoria núcleo**. Cada agente, al empezar, recibe lo relevante.

```
 Claude Code ──hooks──▶ ┌────────────┐   cada hora    ┌────────────┐  promoción  ┌────────────┐
 (lo que dices y        │    HOT     │ ─────────────▶ │    WARM    │ ──────────▶ │    COLD    │
  lo que respondo)      │ episodios  │  consolidador  │   hechos   │             │   núcleo   │
                        │ (crudos)   │  + LLM local   │ s — p — o  │             │ (estable)  │
 ~/Sites ──second brain▶└────────────┘                └────────────┘             └────────────┘
 (ficheros .md, etc.)          │                             │                          │
                               └──────────── búsqueda híbrida (palabras + vectores) ────┘
                                                      │
                          MCP · CLI · HTTP · app de escritorio · hook de inicio de sesión
```

---

## 2. Las piezas

| Pieza | Dónde | Qué hace |
|---|---|---|
| **Motor de memoria** | `crates/mnemos` | SQLite + los tres niveles (hot/warm/cold), búsqueda, cifrado, redacción de secretos, decaimiento, lápidas, grafo. |
| **Núcleo de la app** | `crates/mnemos-core` | Arranque, config, consolidación en segundo plano, servidor MCP y HTTP, diagnóstico (`doctor`). |
| **Router de LLM** | `crates/llm-router` | Habla con proveedores (local, Ollama, OpenAI, Anthropic…). Detecta y se engancha al motor local. |
| **Sintetizador** | `crates/agent-core` | El que convierte conversación en hechos usando el LLM. |
| **Segundo cerebro** | `crates/second-brain` | Indexa y vigila ficheros de `~/Sites` y los guarda como documentos buscables. |
| **CLI** | `cli/` → `~/.local/bin/mnemos` | El binario de producción: daemon, hooks, MCP, herramientas. |
| **App de escritorio** | `app-tauri/` → `~/.local/bin/mnemos-desktop` | Ver qué sabe Mnemos de ti, de dónde lo sacó, y corregirlo. |
| **Juez** (sin cablear aún) | `crates/judge` | Cliente System One (Laya/Jev) para juicios tipados. Pensado para filtrar hechos. |

### Procesos que están corriendo

- **`mnemos daemon`** como servicio systemd de usuario (`systemctl --user status mnemos`).
  Hace tres cosas:
  1. Ciclo de **consolidación** (cada `consolidation_interval_secs`, 1 h).
  2. **Segundo cerebro**: escaneo inicial y vigilancia de cambios en `~/Sites`.
  3. **Embedder compartido** por un socket (`~/.mnemos/run/embed.sock`). Así, cada hook o
     servidor MCP no carga su propia copia del modelo (~1 GB).
- **Ollama** (`ollama.service`, usuario) con `qwen3:8b`: el LLM de la consolidación.
- **`mnemos mcp serve`**: lo lanza cada cliente MCP (Claude Desktop/Code, Hermes,
  OpenCode) cuando lo necesita.

---

## 3. Por dónde entra la información

### 3.1 Conversaciones (automático, vía hooks de Claude Code)

En `~/.claude/settings.json`:

| Hook | Comando | Efecto |
|---|---|---|
| `UserPromptSubmit` | `mnemos record --hook` | Graba tu mensaje como episodio. |
| `Stop` | `mnemos record --hook` | Graba mi respuesta como episodio. |
| `SessionStart` | `~/.claude/hooks/mnemos-context-cached.py` | Inyecta el bloque de memoria al empezar (con caché de 10 min). |

Cada episodio lleva su `session_id`. Con él la app sabe de qué proyecto salió cada hecho:
usa la carpeta de trabajo y sube hasta la raíz del repo git.

`record --hook` **nunca falla hacia fuera**: si Mnemos está caído, tu sesión sigue.

> Hoy **solo Claude Code escribe**. Hermes y OpenCode leen por MCP, pero lo que hablas
> con ellos no se graba.

### 3.2 Ficheros (automático, segundo cerebro)

El daemon recorre `second_brain_roots` (`~/Sites`). Se salta lo que está en
`second_brain_ignore`, como `node_modules`, `target` y las rutas con secretos. Cada
fichero se guarda como un hecho con sujeto `file://<ruta>` y predicado `content`. Un
cambio en disco se re-indexa solo.

### 3.3 A propósito

- `mnemos_remember` (MCP): un hecho que debe durar ya, sin esperar a la consolidación.
- `memory_learn`, `brain_create_note`, `brain_connect`…: notas y conexiones explícitas.
- La app de escritorio: confirmar, olvidar o fusionar entidades.

### 3.4 Antes de guardar nada: redacción

Todo lo que entra pasa por `redact`: episodios, sujetos y objetos de los hechos. Claves,
tokens y contraseñas se sustituyen por `[REDACTADO: tipo]` **antes** de tocar el disco.
`mnemos redact` repasa lo que ya estaba guardado.

---

## 4. Los tres niveles

### HOT — episodios

- Texto crudo de cada turno, con su sesión.
- Caducan a los `hot_ttl_days` (en tu config: **1 día**; por defecto 7). Caducar no es
  borrarse: es **pasar a ser candidato a consolidar**.
- **Nunca se borran solos.** Cuando un hecho los cita, se **archivan**: dejan de caducar
  y se quedan para siempre como el diario original detrás del resumen. Si el
  sintetizador no pudo destilar nada, el episodio sigue pendiente para el ciclo
  siguiente. Solo un borrado explícito tuyo los elimina.

### WARM — hechos

- Tripletas `sujeto — predicado — objeto` con:
  - confianza (0–1);
  - procedencia: agente, sesión y episodios citados;
  - nivel de confianza en la fuente;
  - fechas;
  - marca `needs_review`.
- **Clave única: `(sujeto, predicado)`.** Un hecho nuevo con el mismo sujeto y predicado
  reemplaza al anterior, pero el anterior **no se pierde**: pasa a la historia
  (`fact_history`) con el intervalo en que fue verdad. `mnemos_history` la consulta.
- Llevan un vector (embedding) para la búsqueda semántica.

### COLD — memoria núcleo

- Lo estable: identidad, preferencias, reglas del proyecto y hechos promocionados.
- Deduplicado por hash de contenido. Es lo que `memory_recall_core` devuelve primero.

---

## 5. La consolidación, paso a paso

La hace `Consolidator::run_once` (`crates/mnemos/src/consolidator.rs`). El daemon la
dispara cada hora y también se lanza a mano con `mnemos consolidate`.

```
cada hora
   │
   ├─ 0. ¿Hay motor local? Si no lo había al arrancar, se vuelve a buscar ahora.
   │
   ├─ 1. Coger hasta 200 episodios caducados (los menos reintentados primero)
   │     y agruparlos por sesión: cada sesión es una conversación coherente.
   │
   ├─ 2. Por cada sesión → el SINTETIZADOR extrae hechos
   │        · trocea la conversación en fragmentos de ~6.000 caracteres
   │        · pide al LLM local hasta 12 hechos duraderos por fragmento,
   │          con la salida forzada a un JSON Schema (sin razonamiento)
   │        · deduplica por (sujeto, predicado) quedándose con la mayor confianza
   │        · sella la procedencia: consolidator + sesión + episodios citados
   │     → upsert en WARM (+ embedding)
   │
   ├─ 2b. OBSOLESCENCIA: cada hecho nuevo se compara con los vigentes parecidos; los
   │      que contradice pasan a la historia y dejan de servirse.
   │
   ├─ 3. PROMOCIÓN a COLD de los hechos que cumplen:
   │        confianza ≥ 0.85  Y  ( citados por ≥ 2 episodios  O  usados ≥ 3 veces )
   │
   ├─ 3b. MODELO DE USUARIO: si el aprendizaje está encendido, aprende
   │      preferencias de los hechos (idempotente).
   │
   ├─ 4. Archivar los episodios destilados (nunca se borran); marcar "intentado" los que no.
   │      Si quedan sin destilar, avisa en el log con el tamaño del atasco.
   │
   └─ 5. Jardinería: enfriar el "calor" de uso de todas las memorias
         y olvidar las lápidas caducadas.

cada 24 h
   └─ DECAIMIENTO: la confianza de cada hecho baja con vida media de 30 días.
        · por debajo de 0.3  → se marca para revisar
        · se calcula siempre desde la confianza con la que el hecho se reforzó por
          última vez, así que pasar el decaimiento diez veces da lo mismo que una.
        · nunca se poda (`decay_min_confidence: 0.0`, el valor por defecto). El tiempo
          baja la prominencia, no borra. Con un umbral mayor, lo que cae por debajo
          pasa a la historia, no se elimina.
        · los documentos del segundo cerebro no decaen.
```

### El sintetizador

| Sintetizador | Cuándo | Qué extrae |
|---|---|---|
| **LLM** (`LlmSynthesizer`) | Hay `consolidation_model` (el tuyo: `local/qwen3:8b`) o un modelo por defecto. | Hechos duraderos: preferencias, identidad, habilidades, proyectos, contexto estable. |
| **Heurístico** | No hay ningún modelo. | Casi nada: solo frases tipo «my name is…» o «i prefer…». Es un salvavidas, no un destilador. |

Tras cada ciclo el modelo se descarga de la GPU: el ciclo dura segundos y no tiene sentido
ocupar 5,6 GB de VRAM durante la hora siguiente.

### Calor de uso y promoción

Cada vez que una búsqueda (recall) devuelve una memoria, esa memoria suma **calor**. El
calor se enfría al final de cada ciclo. Así, un hecho que dijiste una sola vez pero que
los agentes necesitan una y otra vez acaba en la memoria núcleo igual que uno que
repetiste. La confianza alta es obligatoria en ambos caminos: el uso nunca promociona
algo dudoso.

### Cuánto tarda en aparecer algo

Con tu config: el episodio caduca a las 24 h y luego espera al siguiente ciclo horario.
**Un hecho aparece entre ~24 y ~25 h después de decirlo.** Lo que necesites ya, guárdalo
con `mnemos_remember`.

---

## 6. Por dónde sale la información

- **Al empezar sesión** (hook `SessionStart`): un bloque con las entidades y los hechos
  relevantes para el proyecto actual.
- **Herramientas MCP** que puede llamar cualquier agente:
  - Búsqueda y lectura: `mnemos_search`, `memory_recall`, `memory_recall_core`,
    `mnemos_facts`, `mnemos_recent`, `mnemos_identity`.
  - Escritura y olvido: `mnemos_remember`, `memory_learn`, `memory_forget`.
  - Segundo cerebro: `brain_search`, `brain_graph`, `brain_backlinks`, notas y tareas.
  - Estado: `memory_health`, `memory_stats`.
- **Búsqueda híbrida**: combina coincidencia de palabras con similitud de vectores
  (`paraphrase-multilingual-MiniLM-L12-v2`, multilingüe, 384 dimensiones). Sin embedder
  queda solo por palabras, y `mnemos doctor` lo avisa.
- **CLI**: `mnemos memory`, `graph`, `model`, `dashboard` (TUI), `serve` (API HTTP), y
  `sync`/`backup`/`restore`.
- **App de escritorio**: el grafo de entidades y proyectos, la procedencia de cada hecho,
  la cola de revisión y las fuentes.

---

## 7. Garantías y seguridad

- **Local**: SQLite en `~/.mnemos/mnemos/`, embeddings ONNX y LLM locales.
- **Sin secretos**: se redactan al entrar. Mnemos nunca guarda credenciales.
- **Cifrado en reposo** (XChaCha20-Poly1305) con `MNEMOS_KEY` o `encryption_key`.
  ⚠️ **En tu máquina está desactivado.** Se activa con `mnemos key generate` y
  exportando la clave en el servicio. Esa clave la custodias tú.
- **Olvidar es de verdad**: borrar deja una *lápida* para que `sync` no resucite lo
  borrado desde otra máquina.
- **Diagnóstico honesto**: `mnemos doctor` lista cada degradación (sin cifrado, sin
  embeddings, sin LLM…) con el motivo y el arreglo.

---

## 8. Limitaciones conocidas

1. **Un objeto vigente por `(sujeto, predicado)`.** «Usuario usa Rust» deja «usa
   TypeScript» en la historia, no como vigente. Los predicados que admiten varios
   valores a la vez («usa», «trabaja en») siguen sin representarse bien.
1b. **Detectar contradicciones entre hechos distintos es débil.** Con `qwen3:8b` el
   juez no da falsos positivos, pero solo detecta ~1 de cada 4 contradicciones reales.
2. **Entidades basura.** El LLM a veces devuelve sujetos como «El», «#13» o «table». No
   hay ningún filtro entre lo que dice el modelo y lo que se guarda.
3. **Solo Claude Code alimenta la memoria** (ver §3.1).
4. **Retraso de ~1 día** hasta que un hecho aparece (ver §5).

---

## 9. ¿Se puede automatizar más?

La consolidación **ya es automática**: el daemon es un servicio systemd que arranca con
la sesión y consolida cada hora sin intervención. Desde hoy, además, se recupera solo si
Ollama arranca después que él (antes se quedaba sin LLM hasta el siguiente reinicio).

Lo que **todavía es manual o no existe**, de más a menos valor:

| # | Automatización | Qué resuelve | Esfuerzo |
|---|---|---|---|
| 1 | **Filtro de calidad antes de guardar** con `crates/judge` y Laya en local. Para cada hecho candidato pregunta «¿es un dato duradero sobre el usuario o su trabajo?» y «¿el sujeto es una entidad real?». Lo dudoso va a la cola de revisión en vez de directo a WARM. | Limitación 2: entidades basura. | Medio. El crate ya existe; falta el paso en el consolidador. |
| 2 | **Consolidar al cerrar la sesión.** El hook `Stop` encola la sesión y el daemon la destila en el siguiente ciclo, sin esperar a que caduque. | Limitación 4: de ~25 h a ~1 h. | Bajo. |
| 3 | **Hechos de valor múltiple.** La clave pasa a `(sujeto, predicado, objeto)` para predicados como «usa» o «trabaja en», con uno nuevo que solo reemplaza cuando contradice. | Limitación 1. | Medio. Necesita migración. |
| 4 | **Grabar también Hermes y OpenCode**, con sus propios hooks o un plugin que llame a `mnemos record`. | Limitación 3. | Bajo–medio, según cada cliente. |
| 5 | **Sugerencias de fusión de entidades** («api-core» ≈ «API Core»). La app ya fusiona a mano; esto propondría candidatos solos. | Grafo más limpio. | Bajo. |
| 6 | **Backups programados**: un timer systemd con `mnemos backup` diario y rotación. | Hoy no hay copia automática de la base. | Muy bajo. |
| 7 | **Alertas de degradación**: si `doctor` detecta algo con riesgo, notificación de escritorio. | Lo de hoy (embeddings caídos) se habría visto el mismo día. | Bajo. |

Recomendación: **1 y 2 primero**. Entre los dos atacan la calidad y el retraso, que son
lo que más se nota al usar la memoria.

---

## 10. Chuleta de operación

```bash
systemctl --user status mnemos          # ¿está vivo el daemon?
mnemos doctor                           # salud y degradaciones
mnemos consolidate                      # forzar un ciclo ahora
journalctl --user -u mnemos -f          # ver los ciclos en directo
mnemos graph show --focus <entidad>     # qué sabe de algo
mnemos graph merge <alias> <entidad>    # fusionar duplicados
mnemos backup                           # copia de la base
mnemos exam                             # examen de memoria (~/.mnemos/exam.yaml)

# Recompilar producción (fastembed va por defecto desde 2026-10-21):
cargo build --release -p mnemos-cli && systemctl --user restart mnemos
```

No hagas `cargo clean` ni borres `target/`: `~/.local/bin/mnemos` es un enlace a
`target/release/mnemos` y producción se queda sin binario.
