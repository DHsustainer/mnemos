pub mod anthropic;
pub mod google;
pub mod local;
pub mod ollama;
pub mod openai;
pub mod openai_compat;

/// Cuánto se espera a que el servidor acepte la conexión.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Cuánto se espera **sin recibir un solo byte**. Generoso a propósito: una respuesta
/// sin streaming no manda nada hasta que el modelo termina, y en una CPU lenta eso son
/// minutos. Es un tope de silencio, no de duración: un stream largo que sigue llegando
/// no se corta.
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Cliente HTTP de los proveedores, con topes de espera.
///
/// `reqwest::Client::new()` no tiene ninguno. Un motor que aceptaba la conexión y no
/// contestaba (modelo cargando, GPU colgada, proceso detenido) dejaba el `await` del
/// consolidador esperando para siempre: sin más ciclos, sin liberar el modelo y sin una
/// línea en el log.
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
        .unwrap_or_default()
}
