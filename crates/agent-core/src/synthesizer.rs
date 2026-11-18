//! LLM-based fact extractor for Mnemos consolidation.
//!
//! Takes expired Hot episodes and uses an LLM to extract semantic facts.
//! Long conversations are chunked so no single call exceeds the context budget.
//! Falls back gracefully to an empty result on parse/LLM failures.

use async_trait::async_trait;
use llm_router::{ChatRequest, ContentBlock, Message, Router};
use mnemos::consolidator::{Extraction, Synthesizer};
use mnemos::{Episode, Fact};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

/// Caracteres de conversación por llamada al LLM, por defecto.
/// ~6 k caracteres ≈ 1,5–2 k tokens: con las instrucciones y los 2 048 de salida cabe en
/// los 4 096 de contexto que Ollama da por defecto. Configurable con
/// `consolidation_chunk_chars`, pero subirlo no ahorra: con `qwen3:8b`, 12 000 gastó un
/// 23 % más de energía que 6 000 sobre los mismos episodios.
pub const DEFAULT_CHUNK_CHARS: usize = 6_000;
/// Por debajo de esto un fragmento no compensa la llamada.
const MIN_CHUNK_CHARS: usize = 1_000;

/// Mensajes del usuario que solo confirman o empujan («sí», «continúa», «de acuerdo»). No
/// contienen ningún hecho: lo decidido queda dicho en la respuesta que les sigue, que sí
/// se envía. Lista cerrada y conservadora a propósito: un «no» o un «sube los cambios a
/// prod» se quedan, porque sin contexto no se sabe si llevan algo.
const ACKNOWLEDGEMENTS: &[&str] = &[
    "si",
    "sí",
    "ok",
    "okay",
    "vale",
    "dale",
    "listo",
    "perfecto",
    "gracias",
    "de acuerdo",
    "adelante",
    "continua",
    "continúa",
    "continuemos",
    "sigue",
    "hazlo",
    "ejecutalo",
    "ejecútalo",
    "compilalo",
    "compílalo",
    "esta bien",
    "está bien",
    "yes",
    "go ahead",
    "continue",
    "thanks",
    "sounds good",
];

/// Si el episodio es una confirmación sin contenido (ver [`ACKNOWLEDGEMENTS`]).
fn is_acknowledgement(ep: &Episode) -> bool {
    if ep.role.as_str() != "user" {
        return false;
    }
    let normalized = ep
        .content
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || "¡¿ ".contains(c))
        .to_lowercase();
    ACKNOWLEDGEMENTS.contains(&normalized.as_str())
}

/// Parte la conversación en fragmentos de hasta `max_chars`, sin cortar un episodio.
fn chunk_episodes<'a>(episodes: &[&'a Episode], max_chars: usize) -> Vec<Vec<&'a Episode>> {
    let mut chunks: Vec<Vec<&Episode>> = vec![vec![]];
    let mut current_chars = 0usize;
    for ep in episodes {
        let ep_chars = ep.content.len() + ep.role.as_str().len() + 4;
        if current_chars + ep_chars > max_chars && !chunks.last().unwrap().is_empty() {
            chunks.push(vec![]);
            current_chars = 0;
        }
        chunks.last_mut().unwrap().push(ep);
        current_chars += ep_chars;
    }
    chunks.retain(|c| !c.is_empty());
    chunks
}

pub struct LlmSynthesizer {
    router: Arc<Router>,
    model: Option<String>,
    chunk_chars: usize,
}

impl LlmSynthesizer {
    pub fn new(router: Arc<Router>, model: Option<String>) -> Self {
        Self {
            router,
            model,
            chunk_chars: DEFAULT_CHUNK_CHARS,
        }
    }

    /// Tamaño de fragmento. Debe caber en el contexto del modelo junto a las
    /// instrucciones y la salida: si no, el motor recorta el prompt sin avisar.
    pub fn with_chunk_chars(mut self, chars: usize) -> Self {
        self.chunk_chars = chars.max(MIN_CHUNK_CHARS);
        self
    }

    /// Cuántos hechos se piden por fragmento: 12 con el tamaño por defecto, y en
    /// proporción con fragmentos más grandes para no perder densidad al juntar.
    fn max_facts(&self) -> usize {
        (self.chunk_chars / 500).clamp(12, 24)
    }

    /// Una llamada al LLM que debe devolver JSON. `None` si falla o no se entiende: el
    /// llamador decide qué significa no saber.
    async fn ask_json(&self, prompt: String, schema: serde_json::Value) -> Option<String> {
        let local = self
            .model
            .as_deref()
            .is_some_and(|m| m.starts_with("local/"));
        let req = ChatRequest {
            model: self.model.clone().unwrap_or_default(),
            messages: vec![Message::user(prompt)],
            system: Some(
                "You are a careful information analyst. Output ONLY valid JSON. No prose, no markdown.".into(),
            ),
            tools: Vec::new(),
            tool_choice: None,
            temperature: Some(0.0),
            max_tokens: Some(2048),
            stream: false,
            reasoning_effort: local.then(|| "none".to_string()),
            response_format: local.then_some(schema),
        };
        match self.router.chat(req).await {
            Ok(resp) => Some(
                resp.content
                    .into_iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => Some(text),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Err(e) => {
                tracing::warn!("supersession LLM call failed: {e}");
                None
            }
        }
    }

    /// Call the LLM with a conversation chunk and return parsed ExtractedFacts.
    async fn call_llm(
        &self,
        episodes: &[&Episode],
    ) -> std::result::Result<Vec<ExtractedFact>, ExtractFailure> {
        if episodes.is_empty() {
            return Ok(Vec::new());
        }
        // Numerados para que cada hecho pueda citar los mensajes exactos de los que sale.
        let convo: String = episodes
            .iter()
            .enumerate()
            .map(|(i, e)| format!("({}) [{}] {}", i + 1, e.role.as_str(), e.content))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Extract durable facts about the user — preferences, identity, skills, \
projects, stable context — from this conversation. Language: respond in the language \
of the facts (preserve original language). Output ONLY valid JSON matching \
{{\"facts\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"confidence\":0.0-1.0,\"sources\":[1]}}]}}. \
Messages are numbered (1), (2)…: in \"sources\" list the numbers of the messages each fact \
comes from. Skip ephemeral, task-specific, or one-off statements. Return at most {} facts, each object \
under 200 characters. If nothing durable, return {{\"facts\":[]}}.\n\n\
Conversation:\n{}",
            self.max_facts(),
            convo
        );
        let mut facts = self
            .try_extract(prompt, facts_schema(self.max_facts(), true))
            .await?;
        for f in &mut facts {
            f.episode_ids = resolve_sources(episodes, &f.sources);
        }
        Ok(facts)
    }

    /// Pide hechos con `prompt` y la salida forzada al esquema. `None` si la llamada o el
    /// JSON fallan: para un documento eso significa «reintentar», no «no tenía nada».
    /// Pide hechos con `prompt` y la salida forzada a `schema`. `None` si la llamada o el
    /// JSON fallan: para un documento eso significa «reintentar», no «no tenía nada».
    async fn extract_from_prompt_schema(
        &self,
        prompt: String,
        schema: serde_json::Value,
    ) -> Option<Vec<ExtractedFact>> {
        self.try_extract(prompt, schema).await.ok()
    }

    /// Como [`extract_from_prompt_schema`](Self::extract_from_prompt_schema), pero dice
    /// **por qué** no hay hechos: no es lo mismo que el motor no conteste (se reintenta
    /// sin gastar un intento) que conteste algo que no se entiende.
    async fn try_extract(
        &self,
        prompt: String,
        schema: serde_json::Value,
    ) -> std::result::Result<Vec<ExtractedFact>, ExtractFailure> {
        // Solo contra el motor local: OpenAI rechaza `reasoning_effort` con modelos que no
        // razonan, y su modo estricto de esquemas pide cosas que otros proveedores no.
        let local = self
            .model
            .as_deref()
            .is_some_and(|m| m.starts_with("local/"));
        let req = ChatRequest {
            model: self.model.clone().unwrap_or_default(),
            messages: vec![Message::user(prompt)],
            system: Some(
                "You are a careful information extractor. Output ONLY valid JSON. No prose, no markdown.".into(),
            ),
            tools: Vec::new(),
            tool_choice: None,
            temperature: Some(0.1),
            max_tokens: Some(2048),
            stream: false,
            // Qwen3 en Ollama razona por defecto y se comía los tokens de salida: el JSON
            // llegaba cortado o vacío (`EOF while parsing`), los episodios se quedaban sin
            // destilar y se reintentaban cada hora — inferencia de 8B tirada. `/no_think`
            // en el prompt no lo apaga en Ollama 0.34; `reasoning_effort: "none"` sí.
            // Solo contra el motor local: OpenAI rechaza el campo con modelos que no razonan.
            reasoning_effort: local.then(|| "none".to_string()),
            // Salida restringida por esquema. Sin ella, contra episodios reales, `qwen3:8b`
            // devolvía JSON inválido en 6 de 18 fragmentos (y `qwen3:4b` en los 18: razona
            // en el propio texto); esos episodios se quedaban sin destilar y se
            // reintentaban cada hora. Con esquema, 18 de 18 en todos los modelos probados.
            response_format: local.then_some(schema),
        };
        let resp = match self.router.chat(req).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("synthesizer LLM call failed: {e}");
                return Err(ExtractFailure::Unavailable);
            }
        };
        let text: String = resp
            .content
            .into_iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        match serde_json::from_str::<ExtractedFacts>(strip_code_fences(&text)) {
            Ok(p) => Ok(p.facts),
            Err(e) => {
                tracing::warn!("synthesizer JSON parse failed: {e} (text: {:.200})", text);
                Err(ExtractFailure::Unreadable)
            }
        }
    }
}

/// Hechos por documento como mucho. Con el cupo de una conversación (12) el modelo lo
/// llenaba siempre, y el relleno desplazaba a hechos buenos en la búsqueda.
const DOCUMENT_MAX_FACTS: usize = 8;

/// Instrucciones para destilar un documento. Distintas de las de una conversación: un
/// README o un CLAUDE.md no hablan «del usuario», hablan de un proyecto, y cada hecho
/// tiene que entenderse sin el documento delante.
/// Reglas por trozo de un fichero de instrucciones, y tamaño del trozo.
const INSTRUCTION_MAX_FACTS: usize = 12;
// Trozos pequeños, casi una sección cada uno: en 3 000 caracteres el modelo gastaba
// el cupo en las primeras reglas, y con 1 200 se saltaba secciones cortas enteras.
const INSTRUCTION_PIECE_CHARS: usize = 700;
/// Tope de un objeto que reúne varias reglas con el mismo sujeto y predicado.
const MERGED_OBJECT_CHARS: usize = 600;

/// Une los hechos que comparten sujeto y predicado. Un hecho es único por ese par, así
/// que guardados tal cual cada regla pisaría a la anterior: «tarea | aplicar» llegó a
/// salir cinco veces del mismo fichero. Se conserva el orden de aparición.
fn merge_same_key(facts: Vec<Fact>) -> Vec<Fact> {
    let mut out: Vec<Fact> = Vec::new();
    for f in facts {
        let same = out.iter_mut().find(|o| {
            o.subject.eq_ignore_ascii_case(&f.subject)
                && o.predicate.eq_ignore_ascii_case(&f.predicate)
        });
        match same {
            Some(o) => {
                let fits =
                    o.object.chars().count() + f.object.chars().count() + 2 <= MERGED_OBJECT_CHARS;
                if fits && !o.object.contains(&f.object) {
                    o.object = format!("{}; {}", o.object, f.object);
                }
            }
            None => out.push(f),
        }
    }
    out
}

/// Parte un Markdown por sus títulos y agrupa secciones hasta `limit` caracteres. Una
/// sección más larga que eso se corta por líneas. Los títulos dentro de un bloque de
/// código no cuentan.
fn split_sections(text: &str, limit: usize) -> Vec<String> {
    let mut sections: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
        }
        let heading = !in_code && line.starts_with('#');
        let too_long = current.chars().count() + line.chars().count() > limit;
        if (heading || too_long) && !current.trim().is_empty() {
            sections.push(std::mem::take(&mut current));
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        sections.push(current);
    }
    let mut pieces: Vec<String> = Vec::new();
    for section in sections {
        match pieces.last_mut() {
            Some(last) if last.chars().count() + section.chars().count() <= limit => {
                last.push_str(&section)
            }
            _ => pieces.push(section),
        }
    }
    pieces
}

fn instruction_prompt(path: &str, text: &str, max_facts: usize) -> String {
    format!(
        "This is part of a file of standing instructions the user wrote for AI assistants. \
Extract every rule, preference and convention as its own fact, so that an assistant \
that never saw the file would still follow it. Extract a fact about the user only when \
the text states it; never write that something is not specified or unknown. \
subject: the specific thing the rule is about (for example \"commits\", \"deploys\", \
\"sudo\", \"idioma de las respuestas\", a tool or a project name). Never a section \
title, never \"rule\", \"user\" or \"assistant\" unless the fact is about that person. \
predicate: a short verb phrase. object: the complete rule in one sentence, with its \
condition, order or exception. Two facts must not share the same subject and predicate. \
Keep the file's language. Skip examples, code, shell aliases and pointers to other files. \
Output ONLY valid JSON matching \
{{\"facts\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"confidence\":0.0-1.0}}]}}. \
Return at most {max_facts} facts, each object under 200 characters. If there are no \
rules, return {{\"facts\":[]}}.\n\nFile: {path}\n\n{text}"
    )
}

fn document_prompt(path: &str, text: &str, max_facts: usize) -> String {
    let project = std::path::Path::new(path)
        .parent()
        .and_then(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!(
        "Extract durable facts from this document written by the user. Focus on what an \
assistant should know to work on this project without asking: what the project is, \
decisions and their reasons, architecture, where each service runs, tools and \
platforms used, rules and conventions, and the current state. Every fact must stand \
alone: put the project or component name in the subject (this document is in the \
folder \"{project}\"), never \"project\", \"it\" or \"this\". Return only the most \
important facts; fewer good facts are better than many. \
Keep the document's language. Skip examples, code, commands and transient details. \
Output ONLY valid JSON matching \
{{\"facts\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"confidence\":0.0-1.0}}]}}. \
Return at most {max_facts} facts, each object under 200 characters. If nothing durable, \
return {{\"facts\":[]}}.\n\nDocument: {path}\n\n{text}"
    )
}

/// Esquema de la respuesta: el mismo contrato que pide el prompt, en forma que el motor
/// pueda imponer al generar.
fn facts_schema(max_facts: usize, with_sources: bool) -> serde_json::Value {
    let mut required = vec!["subject", "predicate", "object", "confidence"];
    let mut properties = serde_json::json!({
        "subject": {"type": "string"},
        "predicate": {"type": "string"},
        "object": {"type": "string"},
        "confidence": {"type": "number"}
    });
    if with_sources {
        required.push("sources");
        properties["sources"] = serde_json::json!({"type": "array", "items": {"type": "integer"}});
    }
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "facts",
            "strict": true,
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["facts"],
                "properties": {
                    "facts": {
                        "type": "array",
                        "maxItems": max_facts,
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": required,
                            "properties": properties
                        }
                    }
                }
            }
        }
    })
}

#[derive(Debug, Deserialize)]
struct ExtractedFact {
    subject: String,
    predicate: String,
    object: String,
    #[serde(default = "default_confidence")]
    confidence: f32,
    /// Números de los mensajes de los que sale el hecho, tal como se numeraron en el
    /// prompt (desde 1). Solo en conversaciones.
    #[serde(default)]
    sources: Vec<usize>,
    /// Los episodios que esos números señalan, ya resueltos.
    #[serde(skip)]
    episode_ids: Vec<String>,
}

/// Traduce los números de mensaje que dio el modelo a ids de episodio. Si no dio
/// ninguno válido, el hecho cita el fragmento entero: es lo que leyó, y una cita de más
/// es mejor que una inventada.
fn resolve_sources(chunk: &[&Episode], sources: &[usize]) -> Vec<String> {
    let mut ids: Vec<String> = sources
        .iter()
        .filter_map(|n| n.checked_sub(1).and_then(|i| chunk.get(i)))
        .map(|e| e.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        chunk.iter().map(|e| e.id.clone()).collect()
    } else {
        ids
    }
}

fn default_confidence() -> f32 {
    0.8
}

#[derive(Debug, Deserialize)]
struct ExtractedFacts {
    facts: Vec<ExtractedFact>,
}

/// Esquema de la respuesta del juez: un veredicto obligatorio sobre el par. Pedir «lista
/// los obsoletos» dejaba al modelo decidir qué mirar, y `qwen3:8b` listaba casi todo:
/// sobre un episodio real cerró 19 hechos, casi ninguno contradicho («Aurora está
/// desplegado en producción» porque «Aurora no contesta sobre rinoplastia»).
fn superseded_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "pairs",
            "strict": true,
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["pairs"],
                "properties": {
                    "pairs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["case", "old", "same_thing", "both_true"],
                            "properties": {
                                "case": {"type": "integer"},
                                "old": {"type": "integer"},
                                "same_thing": {"type": "boolean"},
                                "both_true": {"type": "boolean"}
                            }
                        }
                    }
                }
            }
        }
    })
}

#[derive(Debug, Deserialize)]
struct PairVerdict {
    case: usize,
    old: usize,
    /// ¿Hablan los dos de la misma propiedad de la misma cosa?
    same_thing: bool,
    /// ¿Pueden ser verdad a la vez?
    both_true: bool,
}

#[derive(Debug, Deserialize)]
struct SupersededAnswer {
    pairs: Vec<PairVerdict>,
}

/// El prompt del juez: un par por línea, y para cada uno dos preguntas cerradas.
fn superseded_prompt(cases: &[mnemos::consolidator::SupersessionCase]) -> String {
    let triple = |f: &Fact| format!("{} | {} | {}", f.subject, f.predicate, f.object);
    let mut listing = String::new();
    for (i, (new, olds)) in cases.iter().enumerate() {
        for (j, old) in olds.iter().enumerate() {
            listing.push_str(&format!(
                "PAIR case={i} old={j}\n  NEW: {}\n  OLD: {}\n",
                triple(new),
                triple(old)
            ));
        }
    }
    format!(
        "For EVERY pair below answer two questions about the NEW fact and the OLD fact:\n\
1. same_thing: do both state the same property of the same thing (where it runs, \
which tool it uses, its status, its location…)? Facts about different aspects, or \
about different things that merely share a name, are NOT the same thing.\n\
2. both_true: can both be true at the same time? Answer false ONLY if accepting the \
NEW fact means the OLD one is no longer true.\n\
Return one entry per pair. Output ONLY JSON: \
{{\"pairs\":[{{\"case\":0,\"old\":0,\"same_thing\":true,\"both_true\":true}}]}}\n\n{listing}"
    )
}

/// Traduce los números que devuelve el modelo a ids. Lo que apunta fuera de lo que se le
/// enseñó se descarta: un número inventado no puede cerrar ningún hecho.
fn resolve_pairs(
    cases: &[mnemos::consolidator::SupersessionCase],
    answer: SupersededAnswer,
) -> Vec<(usize, String)> {
    // Obsoleto solo si es lo mismo **y** no pueden ser verdad a la vez. Ante cualquier
    // duda (otra cosa, o compatibles), se deja como está.
    answer
        .pairs
        .into_iter()
        .filter(|p| p.same_thing && !p.both_true)
        .filter_map(|p| {
            let (_, olds) = cases.get(p.case)?;
            Some((p.case, olds.get(p.old)?.id.clone()))
        })
        .collect()
}

#[async_trait]
impl Synthesizer for LlmSynthesizer {
    fn reads_documents(&self) -> bool {
        true
    }

    fn reads_whole_batch(&self) -> bool {
        true
    }

    async fn extract_document_facts(&self, path: &str, text: &str) -> mnemos::Result<Vec<Fact>> {
        let mut out = Vec::new();
        // Un fichero de instrucciones va por secciones y con su propio prompt: son
        // reglas sueltas, y pedidas de golpe el modelo devolvía ocho títulos de sección.
        let rules = mnemos::store::is_instruction_file(path);
        let pieces: Vec<String> = if rules {
            split_sections(text, INSTRUCTION_PIECE_CHARS)
        } else {
            // Mismo troceo que una conversación: cada llamada cabe en el contexto.
            let chars: Vec<char> = text.chars().collect();
            chars
                .chunks(self.chunk_chars)
                .map(|c| c.iter().collect())
                .collect()
        };
        let total = pieces.len();
        let mut skipped = 0usize;
        for piece in pieces {
            let (prompt, max) = if rules {
                (
                    instruction_prompt(path, &piece, INSTRUCTION_MAX_FACTS),
                    INSTRUCTION_MAX_FACTS,
                )
            } else {
                (
                    document_prompt(path, &piece, DOCUMENT_MAX_FACTS),
                    DOCUMENT_MAX_FACTS,
                )
            };
            let schema = facts_schema(max, false);
            let mut facts = self
                .extract_from_prompt_schema(prompt.clone(), schema.clone())
                .await;
            if facts.is_none() && rules {
                // Un fichero de reglas son una docena de llamadas: que una falle no
                // puede tirar las demás. Se reintenta una vez y, si no, se sigue.
                facts = self.extract_from_prompt_schema(prompt, schema).await;
                if facts.is_none() {
                    tracing::warn!("destilación: un trozo de {path} no se pudo leer; se omite");
                    skipped += 1;
                    continue;
                }
            }
            let Some(facts) = facts else {
                return Err(mnemos::Error::Other(format!(
                    "el LLM no devolvió hechos válidos para {path}"
                )));
            };
            out.extend(facts.into_iter().map(|f| {
                let mut fact = Fact::new(f.subject, f.predicate, f.object);
                fact.confidence = f.confidence.clamp(0.0, 1.0);
                fact
            }));
        }
        if skipped == total && total > 0 {
            return Err(mnemos::Error::Other(format!(
                "el LLM no devolvió hechos válidos para {path}"
            )));
        }
        Ok(if rules { merge_same_key(out) } else { out })
    }

    async fn superseded(
        &self,
        cases: &[mnemos::consolidator::SupersessionCase],
    ) -> mnemos::Result<Vec<(usize, String)>> {
        // **Un par por llamada.** Con varios candidatos a la vez, `qwen3:8b` cambiaba de
        // veredicto según el orden en que se le presentaban y detectaba ~1 de cada 4
        // contradicciones. Par a par, sobre 34 pares etiquetados (12 contradicciones):
        // 8 de 12 detectadas y 0 falsos positivos, a ~0,5 s por par. Mejor que los NLI
        // multilingües publicados probados como alternativa (mDeBERTa, MiniLM).
        let mut out = Vec::new();
        for (i, (new, olds)) in cases.iter().enumerate() {
            for old in olds {
                let single = [(new.clone(), vec![old.clone()])];
                let Some(text) = self
                    .ask_json(superseded_prompt(&single), superseded_schema())
                    .await
                else {
                    continue;
                };
                tracing::debug!(respuesta = %text, "juez de obsolescencia");
                match serde_json::from_str::<SupersededAnswer>(strip_code_fences(&text)) {
                    Ok(a) => {
                        out.extend(resolve_pairs(&single, a).into_iter().map(|(_, id)| (i, id)))
                    }
                    Err(e) => {
                        tracing::warn!("supersession JSON parse failed: {e} (text: {:.200})", text)
                    }
                }
            }
        }
        Ok(out)
    }

    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        Ok(self.extract(episodes).await?.facts)
    }

    async fn extract(&self, episodes: &[Episode]) -> mnemos::Result<Extraction> {
        if episodes.is_empty() {
            return Ok(Extraction::default());
        }

        // Las confirmaciones sueltas no llegan al LLM; si no queda nada, no hay llamada.
        let meaningful: Vec<&Episode> =
            episodes.iter().filter(|e| !is_acknowledgement(e)).collect();
        let chunks = chunk_episodes(&meaningful, self.chunk_chars);

        // Collect raw facts across all chunks. Un fragmento que falla **no** se da por
        // leído: antes su fallo se convertía en «cero hechos», y si otro fragmento de la
        // sesión sí daba alguno, la sesión entera se archivaba como destilada. Lo que el
        // modelo no llegó a leer se perdía para siempre sin más rastro que un aviso.
        let mut raw: Vec<ExtractedFact> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut unavailable = false;
        for (i, chunk) in chunks.iter().enumerate() {
            match self.call_llm(chunk).await {
                Ok(facts) => raw.extend(facts),
                Err(ExtractFailure::Unreadable) => {
                    failed.extend(chunk.iter().map(|e| e.id.clone()));
                }
                Err(ExtractFailure::Unavailable) => {
                    // Sin motor no tiene sentido seguir llamando: este fragmento y los
                    // que quedan se dejan para cuando vuelva.
                    unavailable = true;
                    failed.extend(chunks[i..].iter().flatten().map(|e| e.id.clone()));
                    break;
                }
            }
        }

        // Dedup by (subject, predicate) keeping highest confidence — mirrors DB dedup.
        let mut seen: HashMap<(String, String), usize> = HashMap::new();
        let mut deduped: Vec<ExtractedFact> = Vec::new();
        for f in raw {
            let key = (f.subject.to_lowercase(), f.predicate.to_lowercase());
            if let Some(&idx) = seen.get(&key) {
                // El mismo hecho dicho en dos sitios cita los dos.
                let mut ids = std::mem::take(&mut deduped[idx].episode_ids);
                ids.extend(f.episode_ids.iter().cloned());
                if f.confidence > deduped[idx].confidence {
                    deduped[idx] = f;
                }
                ids.sort();
                ids.dedup();
                deduped[idx].episode_ids = ids;
            } else {
                seen.insert(key, deduped.len());
                deduped.push(f);
            }
        }

        // All episodes in a chunk share the same session; use the first one.
        let session = episodes
            .first()
            .map(|e| e.session_id.as_str())
            .unwrap_or("");
        let facts = deduped
            .into_iter()
            // Un hecho sin sujeto, predicado u objeto no dice nada y ocuparía el hueco
            // `(sujeto, predicado)` de uno bueno.
            .filter(|f| {
                !f.subject.trim().is_empty()
                    && !f.predicate.trim().is_empty()
                    && !f.object.trim().is_empty()
            })
            .map(|f| {
                let mut fact = Fact::new(f.subject, f.predicate, f.object).with_source(
                    session,
                    "consolidator",
                    0.8,
                );
                fact.confidence = f.confidence.clamp(0.0, 1.0);
                fact.source_episodes = f.episode_ids;
                fact
            })
            .collect();
        Ok(Extraction {
            facts,
            failed,
            unavailable,
        })
    }
}

/// Por qué una llamada de extracción no dio hechos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractFailure {
    /// El motor no contestó (caído, cargando, sin red).
    Unavailable,
    /// Contestó algo que no es el JSON pedido.
    Unreadable,
}

fn strip_code_fences(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        rest.trim_end_matches("```").trim()
    } else if let Some(rest) = trimmed.strip_prefix("```") {
        rest.trim_end_matches("```").trim()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mnemos::Role;

    fn user(text: &str) -> Episode {
        Episode::new("s1", Role::User, text)
    }

    #[test]
    fn bare_confirmations_are_skipped() {
        for t in [
            "Si",
            "sí.",
            "  Continua ",
            "De acuerdo",
            "¡Perfecto!",
            "ok",
            "Compílalo",
        ] {
            assert!(
                is_acknowledgement(&user(t)),
                "«{t}» es solo una confirmación"
            );
        }
    }

    /// Lo que podría llevar un hecho no se toca, aunque sea corto.
    #[test]
    fn short_messages_with_content_are_kept() {
        for t in [
            "no",
            "Sube los cambios a prod",
            "uso Postgres",
            "Si, con SQLite",
        ] {
            assert!(!is_acknowledgement(&user(t)), "«{t}» puede llevar un hecho");
        }
        let reply = Episode::new("s1", Role::Assistant, "ok");
        assert!(!is_acknowledgement(&reply), "solo se filtra al usuario");
    }

    #[test]
    fn bigger_chunks_mean_fewer_calls() {
        let eps: Vec<Episode> = (0..20).map(|_| user(&"x".repeat(1_000))).collect();
        let refs: Vec<&Episode> = eps.iter().collect();
        assert_eq!(chunk_episodes(&refs, 6_000).len(), 4);
        assert_eq!(chunk_episodes(&refs, 12_000).len(), 2);
        // Nunca se parte un episodio ni sale un fragmento vacío.
        let huge = [user(&"y".repeat(20_000))];
        let refs: Vec<&Episode> = huge.iter().collect();
        assert_eq!(chunk_episodes(&refs, 6_000).len(), 1);
        assert!(chunk_episodes(&[], 6_000).is_empty());
    }

    #[test]
    fn the_judge_can_only_close_what_it_was_shown() {
        let new = Fact::new("Aurora prod", "corre en", "k3s");
        let old = Fact::new("k3s", "no corren en", "servicios de Acme");
        let old_id = old.id.clone();
        let cases = vec![(new, vec![old])];
        let answer: SupersededAnswer = serde_json::from_str(
            r#"{"pairs":[
                {"case":0,"old":0,"same_thing":true,"both_true":false},
                {"case":0,"old":7,"same_thing":true,"both_true":false},
                {"case":3,"old":0,"same_thing":true,"both_true":false}]}"#,
        )
        .unwrap();
        assert_eq!(resolve_pairs(&cases, answer), vec![(0, old_id)]);
    }

    /// Relacionados o compatibles no se cierran: hace falta lo mismo **y** incompatible.
    #[test]
    fn only_the_same_thing_that_cannot_both_be_true_is_closed() {
        let new = Fact::new("Aurora", "no contesta sobre", "rinoplastia");
        let olds = vec![
            Fact::new("Aurora", "status", "desplegado en producción"),
            Fact::new("Aurora", "contesta sobre", "rinoplastia"),
        ];
        let contradicted = olds[1].id.clone();
        let cases = vec![(new, olds)];
        let answer: SupersededAnswer = serde_json::from_str(
            r#"{"pairs":[
                {"case":0,"old":0,"same_thing":false,"both_true":false},
                {"case":0,"old":1,"same_thing":true,"both_true":false}]}"#,
        )
        .unwrap();
        assert_eq!(resolve_pairs(&cases, answer), vec![(0, contradicted)]);
    }

    #[test]
    fn the_prompt_numbers_cases_and_candidates() {
        let new = Fact::new("Aurora prod", "corre en", "k3s");
        let old = Fact::new("k3s", "no corren en", "servicios de Acme");
        let prompt = superseded_prompt(&[(new, vec![old])]);
        assert!(prompt.contains("PAIR case=0 old=0\n  NEW: Aurora prod | corre en | k3s"));
        assert!(prompt.contains("  OLD: k3s | no corren en | servicios de Acme"));
    }

    #[test]
    fn each_fact_cites_the_messages_it_came_from() {
        let eps: Vec<Episode> = ["hola", "uso Postgres", "y Redis para colas"]
            .iter()
            .map(|t| Episode::new("s1", Role::User, *t))
            .collect();
        let chunk: Vec<&Episode> = eps.iter().collect();
        let mut expected = vec![eps[1].id.clone(), eps[2].id.clone()];
        expected.sort();
        assert_eq!(resolve_sources(&chunk, &[3, 2, 2]), expected);
    }

    /// Sin números válidos no se inventa una cita: se cita lo que leyó.
    #[test]
    fn without_valid_sources_the_whole_chunk_is_cited() {
        let eps: Vec<Episode> = ["a", "b"]
            .iter()
            .map(|t| Episode::new("s1", Role::User, *t))
            .collect();
        let chunk: Vec<&Episode> = eps.iter().collect();
        assert_eq!(resolve_sources(&chunk, &[0, 9]).len(), 2);
        assert_eq!(resolve_sources(&chunk, &[]).len(), 2);
    }

    #[test]
    fn conversation_schema_asks_for_sources_and_document_schema_does_not() {
        let req = |s: serde_json::Value| {
            s["json_schema"]["schema"]["properties"]["facts"]["items"]["required"].clone()
        };
        let conv = req(facts_schema(12, true));
        let doc = req(facts_schema(8, false));
        assert!(conv.as_array().unwrap().iter().any(|v| v == "sources"));
        assert!(!doc.as_array().unwrap().iter().any(|v| v == "sources"));
    }

    #[test]
    fn instruction_files_are_split_at_headings_and_keep_every_line() {
        let text = "# Uno\nregla a\n\n## Dos\nregla b\n```\n# no es título\n```\n# Tres\n"
            .to_string()
            + &"x".repeat(50);
        let pieces = split_sections(&text, 60);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(pieces[0].contains("# no es título"), "el código no parte");
        assert!(pieces[1].starts_with("# Tres"));
        assert_eq!(pieces.concat().replace('\n', ""), text.replace('\n', ""));
        // Lo que cabe junto va junto: menos llamadas al modelo.
        assert_eq!(split_sections(&text, 10_000).len(), 1);
    }

    #[test]
    fn rules_sharing_subject_and_predicate_are_merged_not_overwritten() {
        let merged = merge_same_key(vec![
            Fact::new("tarea", "aplicar", "grep → Sonnet"),
            Fact::new("commits", "van en", "inglés"),
            Fact::new("Tarea", "aplicar", "diseño → Opus"),
            Fact::new("tarea", "aplicar", "grep → Sonnet"),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].object, "grep → Sonnet; diseño → Opus");
        assert_eq!(merged[1].subject, "commits");
    }
}
