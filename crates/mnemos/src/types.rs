use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::Tool => "tool",
        }
    }
    pub fn parse_role(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "system" => Some(Self::System),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Episode {
    pub id: String,
    pub session_id: String,
    pub role: Role,
    pub content: String,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Episode {
    pub fn new(session_id: impl Into<String>, role: Role, content: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.into(),
            role,
            content: content.into(),
            metadata: None,
            created_at: Utc::now(),
            expires_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    pub confidence: f32,
    pub source_episodes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Session that produced this fact (None = unknown / pre-provenance).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session: Option<String>,
    /// Agent that wrote this: 'user', 'consolidator', 'mcp:{tool}'.
    #[serde(default = "default_agent")]
    pub source_agent: String,
    /// Trust in the source: 1.0 = user-stated, 0.8 = agent-confirmed, 0.5 = inferred.
    #[serde(default = "default_trust")]
    pub trust_level: f32,
    /// Confidence decayed below the review threshold; the agent should re-validate.
    #[serde(default)]
    pub needs_review: bool,
}

impl Fact {
    pub fn new(
        subject: impl Into<String>,
        predicate: impl Into<String>,
        object: impl Into<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            subject: subject.into(),
            predicate: predicate.into(),
            object: object.into(),
            confidence: 1.0,
            source_episodes: Vec::new(),
            created_at: now,
            updated_at: now,
            source_session: None,
            source_agent: default_agent(),
            trust_level: default_trust(),
            needs_review: false,
        }
    }

    pub fn with_source(
        mut self,
        session: impl Into<String>,
        agent: impl Into<String>,
        trust: f32,
    ) -> Self {
        self.source_session = Some(session.into());
        self.source_agent = agent.into();
        self.trust_level = trust.clamp(0.0, 1.0);
        self
    }
}

fn default_agent() -> String {
    "unknown".into()
}
fn default_trust() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreMemory {
    pub id: String,
    pub category: String,
    pub content: String,
    pub importance: f32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session: Option<String>,
    #[serde(default = "default_agent")]
    pub source_agent: String,
    #[serde(default = "default_trust")]
    pub trust_level: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub soul: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: String,
    pub user_id: String,
    pub profile: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub label: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillActivation {
    pub session_id: String,
    pub skill_id: String,
    pub activated_at: DateTime<Utc>,
}
