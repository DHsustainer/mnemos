use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("rpc error {code}: {message}")]
    Rpc { code: i32, message: String },

    #[error("server not found: {0}")]
    ServerNotFound(String),

    #[error("transport closed")]
    TransportClosed,

    #[error("timeout")]
    Timeout,

    #[error("{0}")]
    Other(String),
}
