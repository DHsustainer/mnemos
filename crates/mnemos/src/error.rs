use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] sqlx::Error),

    #[cfg(feature = "lance")]
    #[error("lancedb error: {0}")]
    Lance(#[from] lancedb::Error),

    #[cfg(feature = "lance")]
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow_schema::ArrowError),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("not found: {0}")]
    NotFound(String),

    #[error(
        "la clave de cifrado no corresponde a esta base de datos. \
         Comprueba MNEMOS_KEY (o `encryption_key` en el config): con la clave equivocada \
         los recuerdos se leerían como texto cifrado sin que nada lo advierta, así que \
         Mnemos prefiere no abrir"
    )]
    WrongKey,

    #[error(
        "esta base de datos está cifrada y no se ha dado ninguna clave. \
         Exporta MNEMOS_KEY (o pon `encryption_key` en el config): abrirla sin clave \
         escribiría contenido en claro mezclado con el cifrado, y entonces ninguna clave \
         podría volver a leerla entera"
    )]
    MissingKey,

    #[error("{0}")]
    Other(String),
}
