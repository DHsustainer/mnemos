# Memoria Soberana

### Una arquitectura de memoria persistente, local y auditable para agentes de inteligencia artificial, implementada en Mnemos

**Autor:** Daniel Herrera
**Estado:** borrador v0.1, iniciado el 21 de octubre de 2026
**Implementación de referencia:** Mnemos (`~/Sites/Labs/mnemos`)

> **Cómo leer este borrador.** Las secciones con contenido están escritas a partir del
> sistema construido y de mediciones reales. Las marcadas con **[PENDIENTE]** son
> esqueleto por completar. Todas las cifras de los capítulos 6 y 7 salen de la
> bitácora experimental (Anexo A) y se pueden reproducir. Las referencias del
> capítulo 2 hay que verificarlas una por una antes de entregar. La estructura sigue
> un esquema de tesis estándar; ajústala a las normas de tu universidad (portada,
> numeración, estilo de citas: APA, IEEE…).
>
> **Confidencialidad.** Los ejemplos con datos de clientes están anonimizados («un
> asistente de triaje de un cliente del sector salud»). Mantenlo así: este documento
> va a ser público.

---

## Resumen

Los asistentes de inteligencia artificial olvidan. Cada sesión empieza de cero, y cada
herramienta (Claude, ChatGPT, un agente de código, un asistente de escritorio) guarda,
como mucho, su propia memoria, encerrada en su producto y en sus servidores. Quien
trabaja con varias IAs repite el contexto una y otra vez, paga en tokens lo que la
máquina debería saber, y recibe decisiones tomadas sobre datos viejos.

Esta tesis propone la **memoria soberana**: una memoria persistente que **pertenece a la
persona y no a la aplicación**. Vive en su máquina, la alimentan todas sus IAs, cita el
origen de cada cosa que cree saber, se puede ver y corregir, no olvida por limitación de
almacenamiento sino que adapta la prominencia de lo que guarda, y sabe qué dejó de ser
verdad. Se presenta su arquitectura, inspirada en la teoría de los sistemas de
aprendizaje complementarios (hipocampo y neocorteza), y su implementación, Mnemos: unas
41 000 líneas en Rust y TypeScript que funcionan hoy como servicio local sobre el
protocolo MCP.

Se propone además un método de evaluación, el **examen de memoria**, que mide aciertos,
datos caducados y coste en tokens contra la misma búsqueda que usan los agentes. Sobre
la memoria real del autor, el examen guió cambios que redujeron el coste de cada
consulta un 98 % (de ~34 000 a ~700 tokens) sin perder aciertos. También dejó
resultados negativos que se documentan: varias optimizaciones razonables empeoraban
el sistema y solo la medición lo reveló.

**Palabras clave:** memoria de agentes, IA personal, soberanía de datos, computación
local, MCP, consolidación de memoria, validez temporal, evaluación.

## Abstract

**[PENDIENTE]** Traducción del resumen al inglés. Conviene hacerla al final, cuando el
resumen esté cerrado.

---

## 1. Introducción

### 1.1 Contexto

Trabajar con IA hoy significa trabajar con varias a la vez: un agente de código en la
terminal, un asistente de escritorio, otro en el móvil, un orquestador de agentes. Cada
uno es capaz, y cada uno empieza cada conversación sin saber nada de quién le habla.

Los proveedores han empezado a añadir memoria a sus productos (memoria de ChatGPT,
memoria de proyectos en Claude, la auto-memoria de Claude Code). Pero comparten tres
rasgos:

1. **Es de la aplicación, no de la persona.** Lo que Claude sabe de ti no lo sabe
   ChatGPT, y al revés. Cambiar de herramienta es empezar de cero.
2. **Vive en servidores ajenos.** La persona no controla dónde está, quién la lee ni
   si se borra de verdad.
3. **Es opaca.** No se puede preguntar «¿por qué crees esto de mí?», ni ver de qué
   conversación salió, ni corregirlo con precisión.

### 1.2 El problema, con un caso real

Durante el desarrollo de esta tesis, un agente de código trabajando en la
infraestructura de un cliente del sector salud escribió:

> «Corrección de lo que te dije antes. Te dije que en producción la base de catálogo
> estaba vacía y que los agentes no tenían asignadas sus bases de conocimiento. Era
> falso: miré la base equivocada. El asistente de producción corre en el clúster k3s
> desde la unificación del 16 de octubre, y allí el catálogo se generó con
> 43 documentos.»

El agente gastó tokens investigando la base equivocada, afirmó algo falso y tuvo que
corregirse. El dato correcto, dónde corre ese servicio desde una fecha concreta, ya
se había dicho en conversaciones anteriores. Peor: al revisar la memoria de Mnemos se
encontró el hecho *«k3s no corre servicios del cliente»*, del 14 de octubre, que dejó
de ser verdad dos días después. **La memoria no solo no ayudaba: habría reforzado el
error.**

Este caso resume los tres fallos que la tesis aborda:

| Fallo | Consecuencia |
|---|---|
| El agente no sabía lo que ya se sabía. | Tokens y tiempo gastados en redescubrirlo. |
| La memoria servía un dato caducado como verdad. | Decisiones tomadas sobre información vieja. |
| La corrección no quedó registrada como lección. | El mismo error se puede repetir. |

### 1.3 Pregunta de investigación

> ¿Es posible construir una memoria persistente para agentes de IA que sea propiedad
> de la persona (local, portable entre agentes, auditable y corregible), que no pierda
> información, que distinga lo vigente de lo caducado, y que funcione en hardware
> personal sin degradar su rendimiento?

Preguntas derivadas:

- **P1.** ¿Qué arquitectura permite compartir una sola memoria entre agentes
  heterogéneos sin depender de ninguno?
- **P2.** ¿Cómo se consolida la conversación en conocimiento sin perder el original ni
  la procedencia?
- **P3.** ¿Cómo sabe la memoria qué dejó de ser verdad, sin borrar lo que fue verdad?
- **P4.** ¿Cómo se mide si una memoria funciona, más allá de impresiones?
- **P5.** ¿Qué coste en energía, almacenamiento y latencia tiene, y cómo se lleva a
  hardware modesto?

### 1.4 Objetivos

**Objetivo general.** Diseñar, implementar y evaluar una arquitectura de memoria
soberana para agentes de IA.

**Objetivos específicos.**

1. Definir el concepto de memoria soberana y sus propiedades verificables (capítulo 3).
2. Diseñar una arquitectura por niveles inspirada en la consolidación de la memoria
   humana (capítulo 4).
3. Implementarla como servicio local agnóstico del agente: Mnemos (capítulo 5).
4. Proponer un método de evaluación reproducible: el examen de memoria (capítulo 6).
5. Medir el sistema sobre uso real y documentar también los resultados negativos
   (capítulo 7).
6. Proponer cómo especializar modelos pequeños locales para las tareas de la memoria
   sin depender de modelos comerciales (capítulo 8).

### 1.5 Contribuciones

Hasta donde alcanza la revisión del capítulo 2 (**[PENDIENTE]**: completarla antes de
afirmar novedad), ningún sistema reúne a la vez:

- **C1. Memoria de la persona, agnóstica del agente.** Una sola memoria que alimentan
  y consultan agentes distintos (Claude Code, Claude Desktop, Hermes, OpenCode) a
  través del Model Context Protocol y de hooks de captura automática.
- **C2. Archivo íntegro con consolidación por niveles.** Las conversaciones se destilan
  en hechos y memoria núcleo, **sin borrar nunca el original**: destilar es archivar.
- **C3. Procedencia y corregibilidad.** Cada hecho cita los episodios exactos de los
  que salió, y una aplicación permite a la persona ver, confirmar, fusionar y olvidar.
- **C4. Validez temporal.** Lo que cambia de valor pasa a una historia con su intervalo
  de validez, y lo que otro hecho contradice deja de servirse sin borrarse.
- **C5. Consolidación consciente de la energía.** La destilación se aplaza con el
  equipo en batería, sin pérdida, porque los episodios esperan archivados.
- **C6. El examen de memoria.** Un método de evaluación que mide aciertos, datos
  caducados servidos y coste en tokens, ejecutado contra la búsqueda real de los
  agentes.
- **C7. Una sola memoria para lo dicho y lo escrito.** Las conversaciones (lo que la
  persona *dijo*) y sus documentos (lo que *escribió*) entran en la misma memoria, con
  la misma procedencia y el mismo grafo de entidades y proyectos. Los documentos
  **apoyan** a la memoria destilada sin desplazarla (sección 4.7).

### 1.6 Estructura del documento

**[PENDIENTE]** Un párrafo por capítulo, al cerrar el documento.

---

## 2. Marco teórico y estado del arte

> **[PENDIENTE: verificar todas las referencias.]** Están puestas de memoria, con su
> identificador arXiv o su fuente cuando se conoce. Antes de entregar, comprueba cada
> una: autores, año, título y que diga lo que aquí se le atribuye.

### 2.1 Memoria humana: el modelo que inspira la arquitectura

- **Modelo multialmacén** (Atkinson y Shiffrin, 1968): memoria sensorial, a corto y a
  largo plazo. Es el origen de la división en niveles.
- **Memoria episódica y semántica** (Tulving, 1972): recordar *qué pasó* (episodios
  con lugar y tiempo) frente a *qué se sabe* (hechos sin contexto). En Mnemos, los
  episodios y los hechos.
- **Sistemas de aprendizaje complementarios** (McClelland, McNaughton y O'Reilly,
  1995): el hipocampo aprende rápido episodios concretos y, durante el reposo, los
  reproduce para que la neocorteza extraiga regularidades despacio sin borrar lo
  anterior. Es la analogía central de esta tesis: el nivel *hot* es el hipocampo, la
  consolidación es el sueño y los niveles *warm* y *cold* son la neocorteza.
- **Curva del olvido** (Ebbinghaus, 1885) y **repetición espaciada**: lo que se
  recupera a intervalos se retiene. En Mnemos, el «calor» de uso decide qué se
  promociona.

**La diferencia que explota la tesis.** El cerebro olvida porque su almacenamiento y
su recuperación son limitados. Una máquina no tiene esa restricción de almacenamiento:
puede **guardarlo todo** y adaptar solo la **prominencia**. La memoria soberana separa
*guardar* (nunca se pierde nada) de *recuperar* (lo relevante sale primero).

### 2.2 Memoria en modelos de lenguaje

- **RAG, generación aumentada por recuperación** (Lewis et al., 2020; arXiv:2005.11401).
- **Contexto largo y su coste**: el modelo usa peor la información en medio de
  contextos largos (*Lost in the Middle*, Liu et al., 2023; arXiv:2307.03172). Meter
  más contexto no sustituye recuperar bien.
- **Embeddings de oraciones**: Sentence-BERT (Reimers y Gurevych, 2019;
  arXiv:1908.10084) y su extensión multilingüe por destilación (Reimers y Gurevych,
  2020; arXiv:2004.09813). Es la base del modelo que usa Mnemos,
  `paraphrase-multilingual-MiniLM-L12-v2`.
- **Fusión de rankings**: *Reciprocal Rank Fusion* (Cormack, Clarke y Büttcher, 2009),
  usada para combinar búsqueda semántica y por palabras.

### 2.3 Sistemas de memoria para agentes

| Sistema | Idea central | Diferencia con la memoria soberana |
|---|---|---|
| **MemGPT / Letta** (Packer et al., 2023; arXiv:2310.08560) | Memoria por niveles como un sistema operativo; el agente la edita. | Memoria del agente y de la aplicación, no de la persona entre agentes. |
| **Generative Agents** (Park et al., 2023; arXiv:2304.03442) | Flujo de memoria, recuperación por relevancia, recencia e importancia, y **reflexión**. | Simulación; no es memoria personal ni persistente entre herramientas. |
| **Mem0** (Chhikara et al., 2025; arXiv:2504.19413) | Extracción de hechos de las conversaciones; versión local por MCP (OpenMemory). | La más cercana. Consolidación con LLMs en la nube por defecto; sin archivo íntegro ni procedencia por episodio. |
| **Zep / Graphiti** (Rasmussen et al., 2025; arXiv:2501.13956) | Grafo de conocimiento **temporal**: hechos con intervalo de validez. | Inspira la validez temporal de esta tesis. Orientado a servicio gestionado. |
| Memorias nativas (ChatGPT, Claude, Claude Code) | Memoria dentro del producto. | Encerradas en cada producto: el problema que la tesis resuelve. |

**[PENDIENTE]** Añadir: Supermemory, Cognee, servidores MCP de memoria locales,
Pieces, Screenpipe. Y una tabla final que compare todos según las seis propiedades del
capítulo 3.

### 2.4 Evaluación de memorias

- **LongMemEval** (Wu et al., 2024; arXiv:2410.10813): benchmark de memoria a largo
  plazo para asistentes conversacionales, con preguntas sobre información que cambia
  en el tiempo.
- **[PENDIENTE]** LoCoMo y otros benchmarks. Discutir por qué hace falta además una
  evaluación **personal** (sección 6.1).

### 2.5 Especialización de modelos pequeños

- **Destilación de conocimiento** (Hinton, Vinyals y Dean, 2015; arXiv:1503.02531).
- **LoRA** (Hu et al., 2021; arXiv:2106.09685) y **QLoRA** (Dettmers et al., 2023;
  arXiv:2305.14314): ajuste fino eficiente en GPUs de consumo.
- **Inferencia de lenguaje natural** (*NLI*): clasificar si una frase implica, es
  neutral o **contradice** a otra. La detección de hechos obsoletos es, formalmente, un
  problema de NLI (capítulo 8).

### 2.6 Memoria extendida y segundo cerebro

La idea de que la memoria de una persona puede vivir fuera de su cabeza tiene una
tradición larga, y la tesis se apoya en ella en vez de reclamarla:

- **Memex** (Bush, 1945, *As We May Think*): un dispositivo personal que guarda
  documentos y los enlaza por «rastros asociativos». Es el antecedente directo.
- **Zettelkasten** (Luhmann): notas atómicas enlazadas entre sí; el valor está en las
  conexiones.
- **La mente extendida** (Clark y Chalmers, 1998, *The Extended Mind*): si un recurso
  externo está disponible de forma fiable, se consulta con naturalidad y se confía en
  él, forma parte de la memoria de la persona. Es el marco filosófico de la memoria
  soberana: la memoria de tus IAs como parte de tu mente extendida, **y por eso
  debe ser tuya**.
- **Building a Second Brain** (Forte, 2022) popularizó el término y el método (CODE:
  capturar, organizar, destilar, expresar). Herramientas: Obsidian, Notion, Roam,
  Logseq.

**Lo que no es nuevo**: guardar y enlazar notas y documentos personales.
**Lo que la tesis añade** (sección 4.7): que ese segundo cerebro no sea una base de
notas que la persona consulta, sino **una fuente de la memoria de sus agentes**,
unificada con lo destilado de sus conversaciones, local y sin secretos.

### 2.7 Marco legal: por qué «soberana»

- **Ley 1581 de 2012 de Colombia (habeas data)**: derecho a conocer, actualizar,
  rectificar y suprimir los datos personales.
- **RGPD, artículo 17** (Unión Europea): derecho de supresión.
- **[PENDIENTE]** Relacionar cada derecho con una propiedad verificable del sistema:
  *conocer* → la app y la procedencia; *rectificar* → corregir y fusionar;
  *suprimir* → olvido con lápidas que sobrevive a la sincronización.

---

## 3. La memoria soberana: definición

### 3.1 Definición

> **Memoria soberana**: memoria persistente de una persona para sus agentes de IA, que
> le pertenece a ella y no a ninguna aplicación; que reside bajo su control; que la
> alimentan y consultan todos sus agentes; en la que cada creencia es trazable a su
> origen y corregible por la persona; que no pierde información, sino que adapta su
> prominencia; y que distingue lo vigente de lo que dejó de ser verdad.

### 3.2 Propiedades verificables

Cada propiedad se formula para poder **comprobarse**, no solo declararse:

| # | Propiedad | Se cumple si… | En Mnemos |
|---|---|---|---|
| S1 | **Residencia local** | Ningún dato ni inferencia sale del equipo sin que la persona lo pida. | SQLite local, embeddings ONNX locales, LLM local (Ollama). |
| S2 | **Agnóstica del agente** | Dos agentes de proveedores distintos leen y escriben la misma memoria. | MCP + hooks. Hoy escribe Claude Code; leen además Claude Desktop, Hermes y OpenCode. |
| S3 | **Auditable** | Para cada hecho se puede mostrar de qué episodios salió. | Procedencia por episodio, sesión y agente. |
| S4 | **Corregible** | La persona puede confirmar, rectificar, fusionar u olvidar, y el olvido es definitivo incluso entre máquinas. | App de escritorio, alias reversibles, lápidas. |
| S5 | **Sin pérdida** | Ninguna información se elimina salvo por petición explícita. | Episodios archivados; decaimiento sin poda; historia de hechos. |
| S6 | **Temporal** | La memoria responde con lo vigente y sabe qué hubo antes y desde cuándo. | `fact_history` (`replaced`, `superseded`). |
| S7 | **Sin secretos** | Ninguna credencial se almacena nunca. | Redacción antes de tocar el disco. |
| S8 | **Frugal** | Funciona en hardware personal sin degradar su uso ni su batería. | Consolidación aplazada en batería; ver capítulo 7. |

**[PENDIENTE]** Para cada propiedad, la prueba automática que la verifica (muchas ya
existen en `crates/mnemos/tests/invariants.rs`).

### 3.3 Lo que la memoria soberana no es

- No es un modelo de IA. Es la capa que hace que cualquier modelo sepa quién eres.
- No es una copia de seguridad de chats. Destila, relaciona y prioriza.
- No es vigilancia. Lo que no se pide no se captura (no se graba la pantalla ni el
  historial del navegador), y lo capturado se puede ver y borrar.

---

## 4. Arquitectura

### 4.1 Visión general

```
 Agentes (Claude Code, Desktop, Hermes, OpenCode…)
      │ hooks (captura)                 ▲ MCP (consulta)
      ▼                                 │
 ┌──────────┐  consolidación  ┌──────────┐  promoción  ┌──────────┐
 │   HOT    │ ──────────────▶ │   WARM   │ ──────────▶ │   COLD   │
 │ episodios│  (el «sueño»)   │  hechos  │             │  núcleo  │
 │ archivo  │                 │ + historia│             │ estable  │
 └──────────┘                 └──────────┘             └──────────┘
      ▲                             │
 segundo cerebro (ficheros)   búsqueda híbrida (vectores + palabras, RRF)
```

### 4.2 Los niveles y su analogía

| Nivel | Contenido | Análogo humano | Regla |
|---|---|---|---|
| HOT | Cada turno de conversación tal cual, con su sesión. | Memoria episódica (hipocampo). | Nunca se borra: tras destilarse, se archiva. |
| WARM | Hechos `sujeto — predicado — objeto` con confianza y procedencia. | Memoria semántica. | Un valor vigente por (sujeto, predicado); los anteriores, en la historia. |
| COLD | Memoria núcleo: identidad, preferencias, reglas. | Conocimiento consolidado. | Se llega por evidencia: repetición o uso medido. |

### 4.3 Consolidación

1. Agrupar los episodios caducados por sesión.
2. Destilar hechos con un LLM local, con salida forzada a un esquema JSON.
3. **Obsolescencia**: comparar cada hecho nuevo con los vigentes parecidos y cerrar
   los que contradice.
4. **Promoción** a núcleo: confianza ≥ 0,85 y (≥ 2 episodios **o** ≥ 3 usos).
5. Archivar los episodios destilados.
6. Jardinería: enfriar el calor de uso.

### 4.4 Recuperación

- Búsqueda híbrida: similitud de vectores y coincidencia de palabras, fusionadas con
  RRF.
- Fragmentos: un documento largo se devuelve como la ventana que responde, no entero.
- Equilibrio: los documentos no pasan de un tercio de los resultados.
- Calor: lo recuperado suma uso, la señal que decide la promoción.

### 4.5 Validez temporal

- **Reemplazo** (`replaced`): mismo sujeto y predicado con otro valor. Es
  determinista.
- **Obsolescencia** (`superseded`): un hecho distinto lo contradice. Requiere juicio
  y es el punto débil actual (sección 7.5).

### 4.6 Captura y consulta

- **Hooks** de Claude Code: cada mensaje y cada respuesta se graban; al empezar una
  sesión se inyecta un bloque de memoria relevante para el proyecto.
- **MCP**: más de 30 herramientas (búsqueda, recuerdo, historia, notas, tareas).
- **Segundo cerebro**: indexa y vigila documentos locales.

### 4.7 Segundo cerebro: la memoria de lo escrito

La conversación no es la única fuente de lo que una persona sabe. Sus documentos
(README, notas de arquitectura, decisiones, planes) contienen conocimiento que nunca se
dijo en un chat. El segundo cerebro de Mnemos tiene dos partes:

1. **Indexación pasiva de ficheros.** El daemon recorre las carpetas que la persona
   elige y vigila sus cambios. Cada fichero entra como un hecho
   `file://<ruta> — content — <texto>`, con hash para no reprocesar lo que no cambió.
   Excluye dependencias y compilados (`node_modules`, `target`) y **rutas con
   credenciales**, que se declaran a mano: un documento con claves no entra ni
   redactado a medias.
2. **Notas, tareas y conexiones explícitas** (`brain_create_note`, `brain_connect`,
   `brain_backlinks`): un grafo de notas al estilo Zettelkasten que los agentes pueden
   crear y recorrer.

Lo que lo distingue de un gestor de notas:

- **Misma memoria, mismo grafo.** Cada documento se asigna a su proyecto (la raíz git
  de su carpeta) y se enlaza con las entidades que menciona, las mismas que salen de
  las conversaciones. En la app, un proyecto muestra a la vez lo que se habló y lo que
  se escribió.
- **Apoyo, no sustituto.** Medido con el examen: un documento menciona de todo y, sin
  control, **desplazaba a hechos destilados** que respondían mejor, y costaba ~34 000
  tokens por consulta porque se devolvía entero. Hoy se devuelve solo el fragmento que
  responde y no pasa de un tercio de los resultados (sección 7.1).
- **Lo escrito también se destila.** En la línea base, 9 de 16 respuestas existían
  solo dentro de documentos, sin un hecho destilado: la memoria podía *buscarlas*,
  pero no las *sabía*. Por eso, tras las conversaciones, cada ciclo destila unos
  pocos documentos con instrucciones propias (qué es el proyecto, decisiones y su
  porqué, arquitectura, dónde corre cada cosa, reglas). Los hechos citan el fichero y
  pasan por la misma obsolescencia que los de conversación.
- **Presupuesto y prioridad.** La GPU es el recurso caro (sección 7.2), así que se
  destila primero lo que más dice de un proyecto (`CLAUDE.md`, `AGENTS.md`, `README`,
  arquitectura, planes), solo con cargador, una sola vez por contenido y otra vez solo
  si el fichero cambia. Las copias en worktrees, el 39 % de los documentos indexados,
  no se destilan.

### 4.8 Decisiones de diseño y su porqué

**[PENDIENTE]** Una entrada por decisión, con la alternativa descartada. Candidatas:
SQLite frente a una base vectorial dedicada; Rust; un daemon frente a una librería;
LLM local frente a API; archivar frente a podar; juez conservador frente a sensible.

---

## 5. Implementación: Mnemos

### 5.1 Datos generales

- Unas **41 700 líneas** de Rust y TypeScript; **126 commits** desde el 30 de junio
  de 2026.
- Rust (workspace de crates) para el motor; Tauri 2 + React para la aplicación.
- SQLite con 11 migraciones; cifrado opcional XChaCha20-Poly1305.
- Más de 370 pruebas automáticas.

### 5.2 Componentes

| Crate | Responsabilidad |
|---|---|
| `mnemos` | Motor: niveles, búsqueda, cifrado, redacción, decaimiento, lápidas, grafo, historia. |
| `mnemos-core` | Daemon, consolidación en segundo plano, servidor MCP y HTTP, examen, energía. |
| `llm-router` | Proveedores de LLM; detección y enganche al motor local. |
| `agent-core` | Sintetizador (destilación) y juez de obsolescencia. |
| `second-brain` | Indexación y vigilancia de ficheros. |
| `judge` | Cliente de juicios tipados (System One) para filtros de calidad. |
| `app-tauri` | La aplicación: «ves qué sabe Mnemos de ti, de dónde lo sacó, y lo corriges». |

### 5.3 La aplicación de escritorio

**[PENDIENTE]** Capturas del grafo, de la ficha de entidad con procedencia, de la cola
de revisión y de la vista de fuentes. Describir cómo cada vista materializa S3 y S4.

### 5.4 Operación

**[PENDIENTE]** Instalación, servicio systemd y diagnóstico (`mnemos doctor`).

---

## 6. Metodología de evaluación: el examen de memoria

### 6.1 Por qué un examen personal

Los benchmarks públicos miden memorias sobre conversaciones sintéticas. La memoria
soberana se valida sobre **la vida real de una persona**: sus proyectos, sus reglas y
sus cambios. Se propone un examen que la persona mantiene: preguntas cuya respuesta
conoce, lanzadas contra la misma búsqueda que reciben los agentes.

### 6.2 Diseño

- Preguntas en un fichero fuera del repositorio: son datos personales.
- Por pregunta: términos esperados (`expect`, `expect_any`) y, opcionalmente, el texto
  de lo que fue verdad y ya no lo es (`stale`).
- Se ejecuta la búsqueda de los agentes (`agent_search`) sin registrar uso, para que
  medir no altere lo medido.

### 6.3 Métricas

| Métrica | Qué mide |
|---|---|
| Aciertos | La respuesta está en un hecho o en la memoria núcleo. |
| Caducado delante | Un dato obsoleto aparece antes que el vigente: el peor caso. |
| Solo en documento | La respuesta solo está dentro de un fichero: no se *recuerda*, se *busca*. |
| MRR | Qué tan arriba sale la respuesta correcta. |
| Tokens por búsqueda | Lo que paga el agente cada vez que consulta. |
| Latencia | Lo que espera. |

### 6.4 Amenazas a la validez

- **Términos genéricos** dan aciertos falsos. En la primera versión del examen, «¿se
  pueden guardar claves?» contaba como acertada con «las claves de cifrado de un
  asistente…». Endurecer las preguntas bajó el resultado del 50 % al 31 %: el 50 % era
  falso.
- **Examen pequeño**: 16 preguntas no permiten conclusiones estadísticas.
  **[PENDIENTE]** Ampliarlo a ≥ 100 preguntas y a un conjunto etiquetado de pares de
  hechos contradictorios.
- El autor escribe las preguntas y también el sistema. **[PENDIENTE]** Mitigarlo con
  preguntas escritas antes de cada cambio y con LongMemEval como referencia externa.

---

## 7. Resultados

> Todas las cifras son mediciones sobre la memoria real del autor (≈ 4 500 hechos,
> 3 900 memorias núcleo, 2 200 documentos) en un portátil con una RTX 5050 de 8 GB y
> 30 GB de RAM. Detalle y fechas en el Anexo A.

### 7.1 Coste de la recuperación

| Versión | Aciertos | Tokens por búsqueda | Latencia |
|---|---|---|---|
| Inicial | 5/16 | ~34 100 (máx. ~60 900) | 246 ms |
| Fragmentos en lugar de documentos enteros | 5/16 | ~733 | 256 ms |
| + tope de documentos (≤ 1/3) | 5/16 | **~707** | 275 ms |

**Reducción del 98 % del coste por consulta sin perder aciertos.** Antes, un agente
que consultaba la memoria pagaba unos 34 000 tokens por consulta.

### 7.2 Coste energético de la consolidación

- La destilación con `qwen3:8b` en la GPU: **1,6 s por episodio a ~68 W**.
- Un día intenso (416 episodios) costaba ≈ 12–13 Wh: **≈ 20 % de una batería de 60 Wh**.
- Tras aplazar la consolidación en batería: ≈ 0 Wh de LLM desenchufado, sin pérdida.

### 7.3 Resultados negativos (lo que no funcionó)

Se documentan porque son parte de la contribución: muestran que la intuición no basta
y que el examen es necesario.

| Hipótesis razonable | Resultado medido | Qué se hizo con él |
|---|---|---|
| Fragmentos de 12 000 caracteres en vez de 6 000 ahorran energía (menos llamadas). | **+23 % de energía** (2,73 frente a 2,22 Wh con los mismos 60 episodios). | Se mantienen 6 000. El ahorro vino de no consolidar en batería. |
| Vectorizar los documentos por trozos mejora la recuperación. | **Ningún acierto más**; base ×3 (97 → 298 MB), latencia ×2. | Desactivado. Lo que sí mejoró fue **destilar** los documentos en hechos (examen 5 → 6/16). |
| Un LLM de 8B puede listar qué hechos quedaron obsoletos. | **Cerró 19 hechos, casi todos mal**, en un solo episodio. | Veredicto obligatorio por par. |
| El juez por par, sin falsos positivos en 8 pruebas, puede actuar solo. | **En producción cerró 42 hechos buenos en dos horas.** | Restaurados desde la historia. Un par por llamada (8/12, 0 falsos en pares etiquetados; 2/39 en los casos reales) y **modo propuesta**: la persona decide. |
| Un NLI multilingüe pequeño (mDeBERTa, MiniLM) puede sustituir al LLM como juez. | Peores: o muy pocos aciertos (2/12) o muchos falsos (8/22). Como filtro previo ahorran ≤ 30 %. | No se integran por ahora. El problema era cómo se preguntaba al LLM, no su tamaño. |
| Embeber la pregunta una sola vez por búsqueda (se embebía dos) baja la latencia. | **Sin cambio medible**: p50 entre 222 y 262 ms antes y después. El tiempo se va en leer filas, no en el modelo. | Se conserva (es correcto), pero no se cuenta como mejora. |
| Buscar por palabras en **todos** los hechos, no solo en los 5 000 más recientes, recupera más. | **Peor: de 7/16 a 5/16.** El ordenador solo cuenta palabras coincidentes; más candidatos fueron más ruido. | Revertido. La limitación queda documentada; hace falta un índice con ranking real (BM25). |
| Un índice de texto con ranking (FTS5/BM25) sube los aciertos del examen. | **Mismos 7/16.** Sí mejora el orden (MRR 0,14 → 0,30), los tokens (~581 → ~384) y la latencia (267 → 125 ms), y pierde 2 de las 4 respuestas que solo estaban dentro de un documento. De las 9 preguntas sin acierto, 2 no tienen ningún hecho que las responda y en las otras los hechos que encajan son coincidencias casuales, no la respuesta. | Se conserva por cobertura y coste. Los fallos que quedaban eran de **contenido**, no de búsqueda: la respuesta no se había destilado en un hecho. Confirmado después: destilar los ficheros de instrucciones regla a regla y enteros (antes, solo sus primeros 6 000 caracteres y 8 hechos) subió el examen **de 7/16 a 10/16** sin tocar la búsqueda. |
| Ordenar documentos y hechos por separado compensa que BM25 penalice los textos largos. | **Peor**: las respuestas en documentos pasaron de 2 a 0. | Revertido: una sola lista. |
| Abrir la base en cada hook es caro y hay que aligerarlo. | **26 ms de media** con la base real. | No se toca. |

**La lección metodológica** (sección 6.4): un resultado negativo no se arregla con otra
intuición, sino midiendo la siguiente. Y una acción que cambia la memoria de la persona
sin preguntarle se evalúa con **su tráfico real**, no con casos construidos por quien
escribió el sistema: los 42 cierres equivocados pasaron todas las pruebas sintéticas.

### 7.4 Fallos de integridad encontrados por la medición

- Exportar y sincronizar cortaban en 1 000 registros: se perdían ~3 000 hechos.
- Al arrancar el equipo, la consolidación quedaba sin LLM hasta el siguiente
  reinicio: 714 episodios atascados.
- La promoción recalculaba cada hora cientos de vectores ya existentes, un coste que
  crecía sin límite.
- Destilar **borraba** la conversación original.
- La tabla de vectores guardaba el texto de cada hecho **en claro** aunque la base
  estuviera cifrada.
- Activar el cifrado no cifraba lo existente: solo lo que se reescribía después.
- La historia no guardaba las citas: un hecho restaurado volvía sin decir de dónde
  salió.
- **El decaimiento se componía**: cada pasada volvía a cobrar todo el pasado. El 66 %
  de los hechos (7 588 de 11 434) tenía confianza inferior a 0,01, y 9 867 estaban
  marcados «revisar». Con el umbral de poda por defecto, un hecho nuevo se habría
  borrado a los ~16 días. Se encontró en una auditoría de código, no con el examen:
  la confianza no interviene en el orden de la búsqueda, así que el examen no lo veía.
- Un fragmento que el modelo no llegó a leer se archivaba como destilado si otro
  fragmento de la misma sesión daba algún hecho.
- Una sesión sin nada que recordar se reintentaba cada hora para siempre (17 episodios,
  hasta 315 intentos).
- La copia de seguridad ignoraba lo escrito y aún no volcado (WAL); restaurar dejaba el
  WAL de la base anterior junto a la restaurada.
- Un mensaje que el hook no podía grabar (base ocupada) se perdía sin rastro.
- La API local sin clave respondía a cualquier página web abierta en el navegador.

### 7.5 Validez temporal

- Reemplazo: determinista y verificado con pruebas.
- Obsolescencia con `qwen3:8b` y veredicto por par, **varios pares por llamada**: 1 de
  cada 4 contradicciones; el modelo cambiaba de veredicto según el orden.
- **Un par por llamada**, sobre 34 pares etiquetados (12 contradicciones): **8/12
  detectadas, 0 falsos positivos**, ~0,5 s por par. Sobre los 42 cierres reales
  equivocados: solo 2 de 39 se repiten (5 %).
- Comparado con dos NLI multilingües (licencia MIT, ONNX, CPU): MiniLMv2-L6 (428 MB,
  3 ms/par) 5/12 con 1 falso a umbral 0,9; mDeBERTa-v3 (339 MB cuantizado) 2/12 con 0
  falsos. El LLM preguntado bien gana a los dos.
- Conclusión: con un 5 % de falsos en tráfico real, cerrar solo sigue siendo peor que
  preguntar. El sistema propone y la persona decide; el capítulo 8 busca un juez que
  permita automatizarlo.

### 7.6 Línea base del examen

**[PENDIENTE]** Tabla por pregunta y su evolución en el tiempo (del historial
`exam-history.jsonl`), una vez ampliado el examen.

---

## 8. Hacia modelos pequeños propios

### 8.1 Tesis del capítulo

La memoria no necesita un modelo grande. Necesita **varios modelos pequeños, cada uno
especializado en una tarea cerrada**, que corran en cualquier equipo:

| Tarea | Tipo de problema | Candidato |
|---|---|---|
| ¿Merece recordarse este episodio? | Clasificación binaria. | Encoder pequeño, ~100–300 M parámetros. |
| ¿Este hecho nuevo contradice a este viejo? | **NLI** (implicación / neutral / contradicción). | Cross-encoder NLI multilingüe. |
| Extraer hechos de una conversación | Generación estructurada. | LLM de 0,6–1,7 B ajustado con LoRA. |

### 8.2 Datos de entrenamiento sin incumplir términos de uso

- **Correcciones de la persona en la app** (confirmar, olvidar, fusionar): etiquetas
  propias y de la mejor calidad.
- **Maestros con pesos abiertos y licencia permisiva** (p. ej. Qwen3, Apache 2.0) para
  etiquetar a escala.
- **No** usar salidas de modelos comerciales como etiquetas: varios términos de uso lo
  prohíben para entrenar modelos que compitan.

### 8.3 Arquitectura en cascada

```
episodio → filtro diminuto (CPU, ms) → ¿duradero? → no: se archiva sin LLM
                                     → sí: extractor pequeño (en reposo, enchufado)
hecho nuevo × candidatos → juez NLI (CPU, ms) → contradicción → historia
```

### 8.4 Plan experimental

| Fase | Qué | Métrica | Criterio de éxito |
|---|---|---|---|
| 0 | **Conjunto de evaluación**: examen ampliado a ≥ 100 preguntas y ≥ 50 pares de hechos etiquetados (contradice / no contradice), sacados de la memoria real. | — | Existe y está congelado antes de entrenar nada. |
| 1 | **Juez NLI sin entrenar**: un cross-encoder NLI multilingüe ya publicado, en ONNX y en CPU. | Precisión y exhaustividad sobre los pares; ms por par. | Supera al juez de `qwen3:8b` (1 de 4 detectadas) sin falsos positivos. |
| 2 | **Datos propios**: correcciones de la app + etiquetas de un maestro abierto. | Tamaño y acuerdo entre etiquetadores. | ≥ 1 000 ejemplos por tarea. |
| 3 | **Ajuste fino** del juez y del filtro con esos datos. | Lo mismo que en la fase 1. | Mejora a la fase 1. |
| 4 | **Extractor pequeño** (0,6–1,7 B, QLoRA) destilado del maestro. | Examen de memoria + Wh por episodio. | Iguala a `qwen3:8b` en aciertos con ≤ 1/3 de la energía. |
| 5 | **Perfil mínimo**: todo lo anterior en una Raspberry Pi 5. | Latencia, RAM, energía. | La memoria funciona sin GPU. |

---

## 9. Discusión

### 9.1 Qué propiedades se cumplen hoy

Estado al 21 de octubre de 2026, tras una ronda dedicada a cerrar las carencias:

| # | Propiedad | Estado | Qué se hizo / qué falta |
|---|---|---|---|
| S1 | Residencia local | ✅ | — |
| S2 | Agnóstica del agente | ✅ casi | Hermes y OpenCode graban con su propio cliente y carpeta (`mnemos record --client --cwd`). Claude Desktop no tiene hooks: solo puede guardar a propósito por MCP. La respuesta de OpenCode queda por verificar. |
| S3 | Auditable | ✅ | Cada hecho cita los mensajes exactos de los que sale (de 30 citas por hecho a 1, verificadas a mano). La app muestra la historia de cada entidad. |
| S4 | Corregible | ✅ | Las contradicciones llegan a la cola de revisión con lo que las contradice; la persona decide. |
| S5 | Sin pérdida | ✅ | La historia guarda ahora también las citas. Falta: copias de seguridad automáticas; `sync` no lleva episodios ni historia. |
| S6 | Temporal | ⚠️ Mejor, no resuelta | Juez par a par: 8/12 contradicciones, 0 falsos positivos en pares etiquetados, pero 5 % de falsos sobre casos reales. Por eso propone en vez de cerrar. |
| S7 | Sin secretos | ✅ | — |
| S8 | Frugal | ✅ casi | Índice −45 % sin copias de worktrees; directorios vigilados −27 %. Release ARM con embeddings configurada, sin verificar. |
| — | Cifrado | ⚠️ Listo, no activado | Cifrado completo (también la tabla de vectores, antes en claro), cifrado de lo existente y clave en el llavero del sistema. Los sujetos siguen en claro. Activarlo en la instalación del autor es decisión suya. |

### 9.2 Otros puntos a desarrollar

**[PENDIENTE]**
- El equilibrio entre no olvidar y no servir lo caducado.
- Riesgos: una memoria que lo recuerda todo es un objetivo valioso para un atacante.
  Cifrado, residencia local y redacción como respuesta.
- Ética: consentimiento de terceros que aparecen en las conversaciones.

## 10. Conclusiones y trabajo futuro

**[PENDIENTE]** Conclusiones al cerrar los experimentos. Trabajo futuro ya
identificado:

1. Juez de obsolescencia fiable (NLI o modelo propio).
2. Memoria episódica: resúmenes por sesión, día y proyecto, con «zoom» hasta el
   original.
3. Captura desde todos los agentes (hoy solo Claude Code).
3b. Dejar de indexar las copias en worktrees del segundo cerebro (hoy solo se excluyen
    de la destilación).
4. Reflexión: extraer lecciones de la historia («cada vez que X, pasó Y»).
5. Memoria procedimental: cómo se hacen las cosas.
6. Perfil para hardware mínimo (Raspberry Pi).
7. Examen ampliado y comparación con LongMemEval.

---

## Referencias

> **[PENDIENTE: verificar cada referencia y darle el formato que exija la universidad.]**

- Atkinson, R. C., y Shiffrin, R. M. (1968). Human memory: A proposed system and its control processes.
- Chhikara, P., et al. (2025). Mem0: Building production-ready AI agents with scalable long-term memory. arXiv:2504.19413.
- Cormack, G. V., Clarke, C. L. A., y Büttcher, S. (2009). Reciprocal rank fusion outperforms Condorcet and individual rank learning methods. SIGIR.
- Dettmers, T., et al. (2023). QLoRA: Efficient finetuning of quantized LLMs. arXiv:2305.14314.
- Ebbinghaus, H. (1885). Über das Gedächtnis.
- Hinton, G., Vinyals, O., y Dean, J. (2015). Distilling the knowledge in a neural network. arXiv:1503.02531.
- Hu, E. J., et al. (2021). LoRA: Low-rank adaptation of large language models. arXiv:2106.09685.
- Lewis, P., et al. (2020). Retrieval-augmented generation for knowledge-intensive NLP tasks. arXiv:2005.11401.
- Liu, N. F., et al. (2023). Lost in the middle: How language models use long contexts. arXiv:2307.03172.
- McClelland, J. L., McNaughton, B. L., y O'Reilly, R. C. (1995). Why there are complementary learning systems in the hippocampus and neocortex. Psychological Review.
- Packer, C., et al. (2023). MemGPT: Towards LLMs as operating systems. arXiv:2310.08560.
- Park, J. S., et al. (2023). Generative agents: Interactive simulacra of human behavior. arXiv:2304.03442.
- Rasmussen, P., et al. (2025). Zep: A temporal knowledge graph architecture for agent memory. arXiv:2501.13956.
- Reimers, N., y Gurevych, I. (2019). Sentence-BERT. arXiv:1908.10084.
- Reimers, N., y Gurevych, I. (2020). Making monolingual sentence embeddings multilingual using knowledge distillation. arXiv:2004.09813.
- Tulving, E. (1972). Episodic and semantic memory.
- Wu, D., et al. (2024). LongMemEval: Benchmarking chat assistants on long-term interactive memory. arXiv:2410.10813.
- Congreso de Colombia (2012). Ley Estatutaria 1581 de 2012 (protección de datos personales).
- Parlamento Europeo (2016). Reglamento (UE) 2016/679 (RGPD), art. 17.
- Anthropic (2024). Model Context Protocol (especificación).
- Bush, V. (1945). As we may think. The Atlantic Monthly.
- Clark, A., y Chalmers, D. (1998). The extended mind. Analysis, 58(1).
- Forte, T. (2022). Building a Second Brain. Atria Books.

---

## Anexo A. Bitácora experimental

Cada entrada: fecha, cambio, medición y conclusión. Fuente: el `CHANGELOG.md` del
repositorio y el historial del examen.

| Fecha | Cambio | Medición | Conclusión |
|---|---|---|---|
| 2026-10-20 | Export sin el tope silencioso de 1 000. | Test con 1 050 registros: antes 1 000. | Pérdida de datos en sincronización corregida. |
| 2026-10-21 | Reintento del motor local antes de cada ciclo. | 714 episodios atascados por `unknown provider: local`. | La carrera de arranque con Ollama dejaba la consolidación sin LLM. |
| 2026-10-21 | Destilar archiva en vez de borrar. | 1 032 episodios antes y después de un ciclo con 200 destilados. | Propiedad S5. |
| 2026-10-21 | Consolidación aplazada en batería. | 1,6 s de GPU por episodio a 68 W de media. | Un día intenso ≈ 20 % de batería; ahora ≈ 0 desenchufado. |
| 2026-10-21 | Fragmentos de 12 000 frente a 6 000. | 2,73 frente a 2,22 Wh (60 episodios). | Resultado negativo: +23 %. |
| 2026-10-21 | Examen de memoria. | Línea base: 5/16, ~34 100 tokens por búsqueda. | Primer número objetivo. |
| 2026-10-21 | Fragmentos en el recall. | ~34 100 → ~733 tokens, 5/16. | −98 % de coste. |
| 2026-10-21 | Trozos de documento. | 49 777 trozos, base ×3, latencia ×2, 0 aciertos más. | Resultado negativo: desactivado. |
| 2026-10-21 | Tope de documentos ≤ 1/3. | 5/16, ~707 tokens. | Protege a los hechos. |
| 2026-10-21 | Juez de obsolescencia «lista». | 19 hechos cerrados mal en un episodio. | Resultado negativo. |
| 2026-10-21 | Juez por par (varios por llamada). | 0 falsos positivos en 8 intentos; 1 de 4 detectadas. | Prudente pero débil. |
| 2026-10-21 | Obsolescencia automática en producción. | **42 hechos buenos cerrados en dos horas.** | Resultado negativo grave. Restaurados desde la historia. |
| 2026-10-21 | Un par por llamada. | 8/12 detectadas, 0/22 falsos (etiquetados); 2/39 sobre los casos reales. | Mucho mejor, insuficiente para actuar solo: modo propuesta. |
| 2026-10-21 | NLI multilingües como juez o filtro. | 2–5/12 detectadas; como filtro ≤ 30 % de ahorro. | No compensan por ahora. |
| 2026-10-21 | Citas exactas. | De 30 episodios citados por hecho a 1; 6/6 correctas al revisar. | Propiedad S3. |
| 2026-10-21 | Destilar documentos (30, con correcciones). | 0,48 → 0,24 Wh por documento; sujetos genéricos 0. | Viable con presupuesto. |
| 2026-10-21 | Sin worktrees + instrucciones globales en el segundo cerebro. | Índice 2 348 → 1 288 documentos; examen 5 → **6/16**. | Primera mejora de aciertos. |
| 2026-10-21 | Cifrado de lo existente (copia real). | 37 880 valores en 206 s; mismos aciertos; búsqueda 275 → 460 ms; sujetos en claro. | Listo; activarlo es decisión del autor. |

## Anexo B. Reproducibilidad

**[PENDIENTE]** Versión del código (commit), configuración, hardware, y cómo correr el
examen (`mnemos exam`) y las pruebas (`cargo test --workspace`).
