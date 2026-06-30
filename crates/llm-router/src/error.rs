use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),

    #[error("provider error: {0}")]
    Provider(String),

    #[error("unknown provider: {0}")]
    UnknownProvider(String),

    #[error("missing api key for provider: {0}")]
    MissingApiKey(String),

    #[error("invalid model id: {0} (expected provider/model)")]
    InvalidModelId(String),

    #[error("{0}")]
    Other(String),
}
