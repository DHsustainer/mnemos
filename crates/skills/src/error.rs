use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("git error: {0}")]
    Git(#[from] git2::Error),

    #[error("invalid skill manifest: {0}")]
    InvalidManifest(String),

    #[error("skill not found: {0}")]
    NotFound(String),

    #[error("checksum mismatch for {0}")]
    ChecksumMismatch(String),

    #[error("{0}")]
    Other(String),
}
