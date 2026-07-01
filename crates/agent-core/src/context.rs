//! Builds the LLM system prompt + message list from Mnemos + active skills.
//!
//! Layers of context (in priority order, top-down in the system prompt):
//!   1. Identity (Cold) — who is the agent
//!   2. User profile (Cold) — facts about the human
//!   3. Active skills — bodies of `SKILL.md` files the user selected for this session
//!   4. Relevant Warm facts — keyword-matched retrieval over `facts`
//!   5. Relevant Cold core memories — keyword-matched retrieval over `core_memories`

use crate::error::Result;
use llm_router::{ContentBlock, Message, Role};
use mnemos::{Mnemos, Role as MemRole};
use skills::Skill;

/// Build the LLM message list for the LLM call.
pub async fn build_messages(
    store: &Mnemos,
    session_id: &str,
    max_hot: i64,
) -> Result<Vec<Message>> {
    let episodes = store.hot().recent(session_id, max_hot).await?;
    let mut out = Vec::new();
    for ep in episodes {
        let role = match ep.role {
            MemRole::User => Role::User,
            MemRole::Assistant => Role::Assistant,
            MemRole::System => Role::System,
            MemRole::Tool => Role::Tool,
        };
        out.push(Message {
            role,
            content: vec![ContentBlock::Text { text: ep.content }],
        });
    }
    Ok(out)
}

/// Build the system prompt. `latest_user_input` is used for retrieval; pass empty
/// to skip the RAG step.
pub async fn build_system_prompt(
    store: &Mnemos,
    identity_name: &str,
    session_id: &str,
    active_skills: &[Skill],
    latest_user_input: &str,
) -> Result<String> {
    let mut parts: Vec<String> = Vec::new();

    if let Some(identity) = store.cold().get_identity(identity_name).await? {
        if let Some(soul) = identity.soul {
            parts.push(format!("# Identity ({})\n{}", identity.name, soul));
        }
    } else {
        parts.push(
            "# Identity (mnemos)\nYou are Mnemos — an autonomous AI partner with persistent memory across sessions. Be honest, concise, and useful."
                .to_string(),
        );
    }

    if let Ok(Some(profile)) = store.cold().get_user_profile("default").await {
        if let Ok(rendered) = serde_json::to_string_pretty(&profile.profile) {
            parts.push(format!("# User profile\n```json\n{}\n```", rendered));
        }
    }

    if !active_skills.is_empty() {
        let mut block = String::from("# Active skills\n\n");
        for s in active_skills {
            block.push_str(&format!(
                "## {} (v{})\n{}\n\n",
                s.manifest.id,
                s.manifest.version,
                s.body.trim()
            ));
        }
        parts.push(block.trim().to_string());
    }

    let keywords = extract_keywords(latest_user_input);
    let mut fact_lines: Vec<String> = Vec::new();
    let mut core_lines: Vec<String> = Vec::new();
    let mut seen_facts: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_core: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Semantic retrieval (if embeddings + lance available)
    if store.semantic_search_available() && !latest_user_input.trim().is_empty() {
        if let Ok(hits) = store.semantic_search_facts(latest_user_input, 6).await {
            for h in hits {
                if seen_facts.insert(h.id.clone()) {
                    fact_lines.push(format!("- {} (score={:.2})", h.text, h.score));
                }
            }
        }
        if let Ok(hits) = store.semantic_search_core(latest_user_input, 4).await {
            for h in hits {
                if seen_core.insert(h.id.clone()) {
                    core_lines.push(format!("- {} (score={:.2})", h.text, h.score));
                }
            }
        }
    }

    // Keyword retrieval — complements semantic, always cheap, also the fallback.
    if !keywords.is_empty() {
        let facts = store.warm().search(&keywords, 8).await?;
        for f in facts {
            if seen_facts.insert(f.id.clone()) {
                fact_lines.push(format!(
                    "- {} {} {} (confidence={:.2})",
                    f.subject, f.predicate, f.object, f.confidence
                ));
            }
        }
        let cores = store.cold().search_core(&keywords, 6).await?;
        for c in cores {
            if seen_core.insert(c.id.clone()) {
                core_lines.push(format!(
                    "- [{}] {} (importance={:.2})",
                    c.category, c.content, c.importance
                ));
            }
        }
    }

    if !fact_lines.is_empty() {
        let mut block = String::from("# Relevant memory (facts)\n");
        for l in fact_lines.iter().take(10) {
            block.push_str(l);
            block.push('\n');
        }
        parts.push(block.trim_end().to_string());
    }
    if !core_lines.is_empty() {
        let mut block = String::from("# Relevant memory (core)\n");
        for l in core_lines.iter().take(8) {
            block.push_str(l);
            block.push('\n');
        }
        parts.push(block.trim_end().to_string());
    }

    // Cap session label/id surface in prompt for traceability without leaking PII.
    parts.push(format!("# Session\n{}", session_id));

    if parts.is_empty() {
        parts.push("You are Mnemos, an autonomous AI partner with persistent memory.".into());
    }
    Ok(parts.join("\n\n"))
}

/// Lightweight tokenizer for RAG queries — splits on non-alphanumeric, lowercases,
/// drops stopwords and short tokens.
pub fn extract_keywords(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "have", "has", "had", "are", "was",
        "were", "is", "be", "been", "being", "you", "your", "yours", "i", "me", "my", "mine", "we",
        "us", "our", "ours", "they", "them", "their", "to", "of", "in", "on", "at", "by", "as",
        "an", "a", "or", "but", "if", "then", "than", "so", "do", "does", "did", "can", "could",
        "would", "should", "will", "shall", "may", "might", "must", "what", "when", "where", "who",
        "why", "how", "not", "no", "yes", "it", "its", "el", "la", "los", "las", "un", "una",
        "unos", "unas", "de", "del", "en", "y", "o", "que", "para", "por", "como", "es", "son",
        "ser", "estar", "esta", "este", "esto", "ese", "esa", "eso",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        let lower = raw.to_lowercase();
        if lower.len() < 3 {
            continue;
        }
        if STOP.contains(&lower.as_str()) {
            continue;
        }
        if seen.insert(lower.clone()) {
            out.push(lower);
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_meaningful_keywords() {
        let kws = extract_keywords("How do I optimize the Rust build for my Mnemos project?");
        assert!(kws.contains(&"optimize".to_string()));
        assert!(kws.contains(&"rust".to_string()));
        assert!(kws.contains(&"mnemos".to_string()));
        assert!(kws.contains(&"project".to_string()));
        assert!(!kws.contains(&"the".to_string()));
        assert!(!kws.contains(&"do".to_string()));
    }
}
