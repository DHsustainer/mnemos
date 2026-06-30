use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("notify: {0}")]
    Notify(#[from] notify::Error),

    #[error("mnemos: {0}")]
    Mnemos(#[from] mnemos::Error),

    #[error("{0}")]
    Other(String),
}
