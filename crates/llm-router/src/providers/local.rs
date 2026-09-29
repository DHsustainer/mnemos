//! El proveedor local: que Mnemos no dependa de la nube para pensar.
//!
//! Mnemos ya es local-first en los datos —SQLite en tu disco, embeddings ONNX en tu CPU,
//! cifrado con tu clave— pero el consolidador seguía necesitando un LLM externo para
//! destilar episodios en facts. Un motor de memoria que manda tus conversaciones a una
//! API para poder recordarlas tiene un agujero en el centro de su propia promesa.
//!
//! Esto lo cierra: un motor de inferencia que corre en tu máquina, hablando el mismo
//! protocolo OpenAI que ya habla el resto del router.
//!
//! # Por qué no se compila la inferencia dentro del binario
//!
//! Sería tentador incrustar llama.cpp o candle y no depender de nada. No se hace, por las
//! mismas razones por las que el embedder vive en un proceso aparte (ver
//! `mnemos::embed_ipc`):
//!
//! - **Un binario, cualquier máquina.** Enlazar un runtime de inferencia mete CUDA/Metal,
//!   toolchains de C++ y pesos de gigabytes en un proyecto cuya promesa es «un binario y
//!   un SQLite, corre hasta en una Raspberry Pi».
//! - **La memoria no es el sitio donde elegir modelo.** Motores nuevos salen cada mes;
//!   atarse a uno dentro del binario significa reescribir Mnemos cada vez que el mundo
//!   cambia de favorito.
//! - **El proceso separado ya es la arquitectura.** El daemon supervisa el embedder; el
//!   motor de generación es el mismo patrón con otro modelo.
//!
//! Así que Mnemos **habla** con el motor local en vez de **ser** el motor local. Cualquier
//! servidor OpenAI-compatible vale: `llama-server` de llama.cpp, Ollama, LM Studio, vLLM,
//! o `coli serve` de colibrì. Ninguno necesita clave ni red.
//!
//! # Descubrimiento
//!
//! Sin `base_url` configurado, el proveedor prueba los puertos habituales la primera vez
//! que hace falta y se queda con el que responda. Es deliberadamente perezoso: construir
//! el router no debe hacer E/S, y una instalación sin motor tiene que arrancar igual —el
//! consolidador cae al sintetizador heurístico, que no inventa nada.

use crate::config::ProviderConfig;
use crate::error::{Error, Result};
use crate::message::{ChatRequest, ChatResponse};
use crate::provider::{ChatStream, LlmProvider};
use async_trait::async_trait;
use std::time::Duration;
use tokio::sync::OnceCell;

use super::openai::OpenAiProvider;

/// Puertos que se prueban, en orden, cuando no hay `base_url`. El orden es intencional:
/// primero los servidores dedicados a servir un modelo (quien los tiene levantados los
/// tiene levantados a propósito), después los entornos de escritorio.
pub const DISCOVERY: &[(&str, &str)] = &[
    ("llama.cpp", "http://127.0.0.1:8080/v1"),
    ("colibri", "http://127.0.0.1:8000/v1"),
    ("vllm", "http://127.0.0.1:8001/v1"),
    ("ollama", "http://127.0.0.1:11434/v1"),
    ("lm-studio", "http://127.0.0.1:1234/v1"),
];

/// Cuánto se espera a cada candidato del **descubrimiento**. Corto a propósito: son
/// sockets locales y hay cinco puertos que recorrer en serie, así que un timeout
/// generoso se multiplica por cinco en la máquina de alguien que no tiene ninguno.
const PROBE_TIMEOUT: Duration = Duration::from_millis(400);

/// Cuánto se espera al endpoint **configurado explícitamente**. Aquí el razonamiento de
/// arriba no vale: no se recorre nada, y equivocarse no cuesta 400 ms de más — cuesta
/// arrancar un segundo motor encima del que ya estaba, que es justo lo que este módulo
/// promete no hacer nunca. Un runner de CI cargado tardaba más de 400 ms en la primera
/// petición y disparaba exactamente ese fallo.
const ATTACH_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Los motores locales no autentican, pero el cliente OpenAI manda `Authorization`
/// igualmente. Se manda un valor evidente para que, si alguna vez aparece en un log,
/// se lea como lo que es y nadie lo confunda con una credencial filtrada.
const NO_AUTH_SENTINEL: &str = "local-no-auth";

pub struct LocalProvider {
    /// Fijado por configuración; si es `None` se descubre al primer uso.
    configured: Option<String>,
    inner: OnceCell<OpenAiProvider>,
    resolved: OnceCell<String>,
    client: reqwest::Client,
}

impl LocalProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        Ok(Self {
            configured: cfg.base_url,
            inner: OnceCell::new(),
            resolved: OnceCell::new(),
            client: reqwest::Client::new(),
        })
    }

    /// Prueba un endpoint concreto: `GET /models`. Cualquier respuesta HTTP cuenta como
    /// «hay alguien ahí» —un 401 o un 404 sigue siendo un servidor vivo, y fallar por eso
    /// dejaría fuera montajes perfectamente utilizables detrás de un proxy.
    pub async fn probe(client: &reqwest::Client, base_url: &str) -> bool {
        Self::probe_with_timeout(client, base_url, PROBE_TIMEOUT).await
    }

    /// Como [`probe`](Self::probe) pero con un presupuesto de espera explícito, para
    /// quien sabe a qué endpoint va y no puede permitirse un falso negativo.
    pub async fn probe_with_timeout(
        client: &reqwest::Client,
        base_url: &str,
        timeout: Duration,
    ) -> bool {
        client
            .get(format!("{base_url}/models"))
            .timeout(timeout)
            .send()
            .await
            .is_ok()
    }

    /// Presupuesto de espera para un endpoint fijado por configuración.
    pub const fn attach_probe_timeout() -> Duration {
        ATTACH_PROBE_TIMEOUT
    }

    /// Primer endpoint local que responde, o `None` si no hay ninguno.
    pub async fn discover(client: &reqwest::Client) -> Option<(&'static str, String)> {
        for (name, url) in DISCOVERY {
            if Self::probe(client, url).await {
                return Some((name, (*url).to_string()));
            }
        }
        None
    }

    /// Sonda de conveniencia para diagnósticos (`mnemos doctor`, GUI): comprueba el
    /// endpoint configurado o descubre uno, con su propio cliente HTTP. **Solo mira**: no
    /// arranca nada, porque diagnosticar no debe cambiar el estado de la máquina.
    pub async fn detect(configured: Option<&str>) -> Option<(&'static str, String)> {
        let client = reqwest::Client::new();
        match configured {
            Some(url) => Self::probe(&client, url)
                .await
                .then(|| ("configurado", url.to_string())),
            None => Self::discover(&client).await,
        }
    }

    /// Endpoint en uso, resolviéndolo si hace falta.
    pub async fn base_url(&self) -> Result<&str> {
        self.resolved
            .get_or_try_init(|| async {
                if let Some(url) = &self.configured {
                    return Ok(url.clone());
                }
                match Self::discover(&self.client).await {
                    Some((name, url)) => {
                        tracing::info!("llm local: motor detectado ({name}) en {url}");
                        Ok(url)
                    }
                    None => Err(Error::Provider(format!(
                        "no hay ningún motor LLM local escuchando. Levanta uno \
                         (llama-server, ollama serve, coli serve…) o fija `base_url` \
                         en el proveedor `local`. Puertos probados: {}",
                        DISCOVERY
                            .iter()
                            .map(|(n, u)| format!("{n} {u}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))),
                }
            })
            .await
            .map(|s| s.as_str())
    }

    /// ¿Hay motor? Pensado para `mnemos doctor` y para que el consolidador decida entre
    /// destilar con LLM o caer al sintetizador heurístico.
    pub async fn available(&self) -> bool {
        match self.base_url().await {
            Ok(url) => Self::probe(&self.client, url).await,
            Err(_) => false,
        }
    }

    async fn provider(&self) -> Result<&OpenAiProvider> {
        let url = self.base_url().await?.to_string();
        self.inner
            .get_or_try_init(|| async {
                OpenAiProvider::new(ProviderConfig {
                    api_key: Some(NO_AUTH_SENTINEL.to_string()),
                    api_key_env: None,
                    base_url: Some(url),
                    extra: Default::default(),
                })
            })
            .await
    }
}

#[async_trait]
impl LlmProvider for LocalProvider {
    fn name(&self) -> &'static str {
        "local"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse> {
        self.provider().await?.chat(req).await
    }

    async fn chat_stream<'a>(&'a self, req: ChatRequest) -> Result<ChatStream<'a>> {
        self.provider().await?.chat_stream(req).await
    }

    /// Qué modelo tiene cargado el motor. No se delega en `OpenAiProvider` —que hereda el
    /// default vacío del trait— porque aquí sí importa: con un motor local el usuario no
    /// elige de un catálogo, tiene lo que tiene cargado, y esto es lo que se lo dice.
    async fn list_models(&self) -> Result<Vec<String>> {
        let url = self.base_url().await?;
        let res = self
            .client
            .get(format!("{url}/models"))
            .send()
            .await
            .map_err(|e| Error::Provider(format!("local /models: {e}")))?;
        let body: serde_json::Value = res.json().await.unwrap_or(serde_json::Value::Null);
        Ok(body["data"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|m| m["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Descarga el modelo del motor. Ollama lo deja residente 5 minutos tras cada
    /// petición —con un 8B, 5.6 GB de VRAM ocupados sin hacer nada— y su API compatible
    /// con OpenAI ignora `keep_alive`; la nativa (`/api/generate` con `keep_alive: 0` y
    /// sin prompt) lo descarga en el acto. Otros motores no tienen esa ruta: un 404 o un
    /// error de red aquí no significan nada y se ignoran.
    async fn release(&self, model: &str) -> Result<()> {
        let url = self.base_url().await?;
        let root = url.trim_end_matches('/').trim_end_matches("/v1");
        let _ = self
            .client
            .post(format!("{root}/api/generate"))
            .json(&serde_json::json!({ "model": model, "keep_alive": 0 }))
            .timeout(Duration::from_secs(10))
            .send()
            .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ContentBlock, Message};
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Servidor OpenAI-compatible de mentira: lo mínimo para que el proveedor lo tome por
    /// un motor local. Se escribe a mano en vez de tirar de un framework porque lo que se
    /// prueba es justo el trato HTTP —descubrimiento, rutas, forma de la respuesta.
    async fn fake_engine() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let body = if req.starts_with("GET") {
                        r#"{"object":"list","data":[{"id":"local-model"}]}"#.to_string()
                    } else {
                        r#"{"id":"c1","model":"local-model","choices":[{"index":0,
                            "message":{"role":"assistant","content":"hola desde local"},
                            "finish_reason":"stop"}],
                            "usage":{"prompt_tokens":3,"completion_tokens":4}}"#
                            .replace('\n', "")
                    };
                    let res = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(res.as_bytes()).await;
                    let _ = socket.flush().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    fn cfg(base_url: Option<String>) -> ProviderConfig {
        ProviderConfig {
            api_key: None,
            api_key_env: None,
            base_url,
            extra: HashMap::new(),
        }
    }

    fn user(text: &str) -> ChatRequest {
        ChatRequest::new(
            "local-model",
            vec![Message {
                role: crate::message::Role::User,
                content: vec![ContentBlock::Text { text: text.into() }],
            }],
        )
    }

    /// Un motor local no pide credenciales: el proveedor tiene que funcionar sin `api_key`
    /// ni variable de entorno. Es la diferencia práctica entre "local" y "openai-compat".
    #[tokio::test]
    async fn works_without_any_api_key() {
        let url = fake_engine().await;
        let p = LocalProvider::new(cfg(Some(url))).unwrap();
        let res = p.chat(user("hola")).await.unwrap();
        match &res.content[0] {
            ContentBlock::Text { text } => assert_eq!(text, "hola desde local"),
            other => panic!("se esperaba texto, llegó {other:?}"),
        }
    }

    /// `release` usa la API nativa de Ollama en la raíz del servidor, no bajo `/v1`, y
    /// pide `keep_alive: 0` para el modelo que se le pasa.
    #[tokio::test]
    async fn release_descarga_el_modelo_por_la_api_nativa() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .await;
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let p = LocalProvider::new(cfg(Some(format!("http://{addr}/v1")))).unwrap();
        p.release("qwen3:8b").await.unwrap();
        let req = seen.await.unwrap();
        assert!(req.starts_with("POST /api/generate "), "ruta: {req}");
        assert!(req.contains(r#""keep_alive":0"#), "cuerpo: {req}");
        assert!(req.contains(r#""model":"qwen3:8b""#), "cuerpo: {req}");
    }

    /// Un motor sin esa ruta (llama.cpp, vLLM…) o caído no convierte `release` en error.
    #[tokio::test]
    async fn release_sin_motor_no_falla() {
        let p = LocalProvider::new(cfg(Some("http://127.0.0.1:1/v1".into()))).unwrap();
        assert!(p.release("x").await.is_ok());
    }

    /// Sin motor y sin `base_url`, el fallo tiene que explicar qué hacer. Un error de
    /// conexión a secas manda al usuario a leer código.
    #[tokio::test]
    async fn missing_engine_explains_itself() {
        let p = LocalProvider::new(cfg(Some("http://127.0.0.1:1/v1".into()))).unwrap();
        assert!(!p.available().await);

        // Con descubrimiento y ningún candidato vivo (puerto imposible aparte), el error
        // nombra los puertos probados.
        let p = LocalProvider::new(cfg(None)).unwrap();
        if let Err(e) = p.base_url().await {
            let msg = e.to_string();
            assert!(msg.contains("motor LLM local"), "mensaje opaco: {msg}");
            assert!(msg.contains("11434"), "no dice qué puertos probó: {msg}");
        }
        // Si la máquina de CI resulta tener un Ollama levantado, `base_url` acierta y no
        // hay nada que comprobar — el test no puede exigir que no exista.
    }

    /// El endpoint se resuelve una vez y se reutiliza: descubrir en cada llamada metería
    /// cinco sondas de red en el camino caliente del consolidador.
    #[tokio::test]
    async fn endpoint_is_resolved_once() {
        let url = fake_engine().await;
        let p = LocalProvider::new(cfg(Some(url.clone()))).unwrap();
        assert_eq!(p.base_url().await.unwrap(), url);
        assert_eq!(p.base_url().await.unwrap(), url);
    }

    #[tokio::test]
    async fn reports_availability() {
        let url = fake_engine().await;
        let p = LocalProvider::new(cfg(Some(url))).unwrap();
        assert!(p.available().await);
    }

    #[tokio::test]
    async fn lists_models_from_the_engine() {
        let url = fake_engine().await;
        let p = LocalProvider::new(cfg(Some(url))).unwrap();
        assert_eq!(p.list_models().await.unwrap(), vec!["local-model"]);
    }
}
