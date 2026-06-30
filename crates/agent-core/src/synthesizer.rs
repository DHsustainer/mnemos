//! LLM-based fact extractor for Mnemos consolidation.
//!
//! Takes expired Hot episodes and uses an LLM to extract semantic facts.
//! Falls back gracefully to an empty result on parse failures rather than
//! blocking consolidation.

use async_trait::async_trait;
use llm_router::{ChatRequest, ContentBlock, Message, Router};
use mnemos::consolidator::Synthesizer;
use mnemos::{Episode, Fact};
use serde::Deserialize;
use std::sync::Arc;

pub struct LlmSynthesizer {
    router: Arc<Router>,
    model: Option<String>,
}

impl LlmSynthesizer {
    pub fn new(router: Arc<Router>, model: Option<String>) -> Self {
        Self { router, model }
    }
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
        let convo = episodes
            .iter()
            .map(|e| format!("[{}] {}", e.role.as_str(), e.content))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Extract durable facts about the user, their preferences, identity, \
projects, or stable context from this conversation. Output ONLY a JSON object \
matching {{\"facts\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"confidence\":0.0-1.0}}]}}. \
Skip ephemeral or one-off statements. If nothing notable, return {{\"facts\":[]}}.\n\n\
Conversation:\n{}",
            convo
        );
        let messages = vec![Message::user(prompt)];
        let req = ChatRequest {
            model: self.model.clone().unwrap_or_default(),
            messages,
            system: Some(
                "You are a careful information extractor. Only output valid JSON. No prose.".into(),
            ),
            tools: Vec::new(),
            tool_choice: None,
            temperature: Some(0.2),
            max_tokens: Some(1024),
            stream: false,
        };
        let resp = match self.router.chat(req).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("synthesizer LLM call failed: {}", e);
                return Ok(Vec::new());
            }
        };
        let text = resp
            .content
            .into_iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let cleaned = strip_code_fences(&text);
        let parsed: ExtractedFacts = match serde_json::from_str(cleaned) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("synthesizer JSON parse failed: {} (text: {:.200})", e, text);
                return Ok(Vec::new());
            }
        };
        let source_ids: Vec<String> = episodes.iter().map(|e| e.id.clone()).collect();
        Ok(parsed
            .facts
            .into_iter()
            .map(|f| {
                let mut fact = Fact::new(f.subject, f.predicate, f.object);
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
