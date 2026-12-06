use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    /// El juez respondió, pero con un código de error. El cuerpo va tal cual: Laya y Jev
    /// explican ahí qué pregunta está mal formada (422) o que están saturados (503).
    #[error("judge {status}: {body}")]
    Status { status: u16, body: String },

    /// La respuesta no trae una pregunta que se hizo, o la trae con otro tipo. Un juez que
    /// se salta una pregunta no puede tomarse como un «no».
    #[error("respuesta incompleta: {0}")]
    Malformed(String),

    #[error("pregunta inválida: {0}")]
    InvalidQuestion(String),

    #[error("configuración del juez: {0}")]
    Config(String),
}
