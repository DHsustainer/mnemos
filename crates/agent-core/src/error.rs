use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("mnemos: {0}")]
    Mnemos(#[from] mnemos::Error),

    #[error("llm: {0}")]
    Llm(#[from] llm_router::Error),

    #[error("mcp: {0}")]
    Mcp(#[from] mcp_client::Error),

    #[error("skills: {0}")]
    Skills(#[from] skills::Error),

    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("serde: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("{0}")]
    Other(String),
}
