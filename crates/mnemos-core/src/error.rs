use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("mnemos: {0}")]
    Mnemos(#[from] mnemos::Error),

    #[error("llm: {0}")]
    Llm(#[from] llm_router::Error),

    #[error("mcp: {0}")]
    Mcp(#[from] mcp_client::Error),

    #[error("agent: {0}")]
    Agent(#[from] agent_core::Error),

    #[error("skills: {0}")]
    Skills(#[from] skills::Error),

    #[error("{0}")]
    Other(String),
}
