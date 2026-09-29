//! LLM-based fact extractor for Mnemos consolidation.
//!
//! Takes expired Hot episodes and uses an LLM to extract semantic facts.
//! Long conversations are chunked so no single call exceeds the context budget.
//! Falls back gracefully to an empty result on parse/LLM failures.

use async_trait::async_trait;
use llm_router::{ChatRequest, ContentBlock, Message, Router};
use mnemos::consolidator::Synthesizer;
use mnemos::{Episode, Fact};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

/// Max characters of conversation text sent per LLM call.
/// ~6 k chars ≈ ~1.5 k tokens — leaves room for prompt scaffolding and output.
const MAX_CHARS_PER_CHUNK: usize = 6_000;

pub struct LlmSynthesizer {
    router: Arc<Router>,
    model: Option<String>,
}

impl LlmSynthesizer {
    pub fn new(router: Arc<Router>, model: Option<String>) -> Self {
        Self { router, model }
    }

    /// Call the LLM with a conversation chunk and return parsed ExtractedFacts.
    async fn call_llm(&self, episodes: &[&Episode]) -> Vec<ExtractedFact> {
        if episodes.is_empty() {
            return Vec::new();
        }
        let convo: String = episodes
            .iter()
            .map(|e| format!("[{}] {}", e.role.as_str(), e.content))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Extract durable facts about the user — preferences, identity, skills, \
projects, stable context — from this conversation. Language: respond in the language \
of the facts (preserve original language). Output ONLY valid JSON matching \
{{\"facts\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"confidence\":0.0-1.0}}]}}. \
Skip ephemeral, task-specific, or one-off statements. Return at most 12 facts, each object \
under 200 characters. If nothing durable, return {{\"facts\":[]}}.\n\n\
Conversation:\n{}",
            convo
        );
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
            response_format: local.then(facts_schema),
        };
        let resp = match self.router.chat(req).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("synthesizer LLM call failed: {e}");
                return Vec::new();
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
            Ok(p) => p.facts,
            Err(e) => {
                tracing::warn!("synthesizer JSON parse failed: {e} (text: {:.200})", text);
                Vec::new()
            }
        }
    }
}

/// Esquema de la respuesta: el mismo contrato que pide el prompt, en forma que el motor
/// pueda imponer al generar.
fn facts_schema() -> serde_json::Value {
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
                        "maxItems": 12,
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["subject", "predicate", "object", "confidence"],
                            "properties": {
                                "subject": {"type": "string"},
                                "predicate": {"type": "string"},
                                "object": {"type": "string"},
                                "confidence": {"type": "number"}
                            }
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
}

fn default_confidence() -> f32 {
    0.8
}

#[derive(Debug, Deserialize)]
struct ExtractedFacts {
    facts: Vec<ExtractedFact>,
}

#[async_trait]
impl Synthesizer for LlmSynthesizer {
    async fn extract_facts(&self, episodes: &[Episode]) -> mnemos::Result<Vec<Fact>> {
        if episodes.is_empty() {
            return Ok(Vec::new());
        }

        // Split into character-budget chunks so no single LLM call overflows the context.
        let mut chunks: Vec<Vec<&Episode>> = vec![vec![]];
        let mut current_chars = 0usize;
        for ep in episodes {
            let ep_chars = ep.content.len() + ep.role.as_str().len() + 4;
            if current_chars + ep_chars > MAX_CHARS_PER_CHUNK && !chunks.last().unwrap().is_empty()
            {
                chunks.push(vec![]);
                current_chars = 0;
            }
            chunks.last_mut().unwrap().push(ep);
            current_chars += ep_chars;
        }

        // Collect raw facts across all chunks.
        let mut raw: Vec<ExtractedFact> = Vec::new();
        for chunk in &chunks {
            raw.extend(self.call_llm(chunk).await);
        }

        // Dedup by (subject, predicate) keeping highest confidence — mirrors DB dedup.
        let mut seen: HashMap<(String, String), usize> = HashMap::new();
        let mut deduped: Vec<ExtractedFact> = Vec::new();
        for f in raw {
            let key = (f.subject.to_lowercase(), f.predicate.to_lowercase());
            if let Some(&idx) = seen.get(&key) {
                if f.confidence > deduped[idx].confidence {
                    deduped[idx] = f;
                }
            } else {
                seen.insert(key, deduped.len());
                deduped.push(f);
            }
        }

        let source_ids: Vec<String> = episodes.iter().map(|e| e.id.clone()).collect();
        // All episodes in a chunk share the same session; use the first one.
        let session = episodes
            .first()
            .map(|e| e.session_id.as_str())
            .unwrap_or("");
        Ok(deduped
            .into_iter()
            .map(|f| {
                let mut fact = Fact::new(f.subject, f.predicate, f.object).with_source(
                    session,
                    "consolidator",
                    0.8,
                );
                fact.confidence = f.confidence.clamp(0.0, 1.0);
                fact.source_episodes = source_ids.clone();
                fact
            })
            .collect())
    }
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
