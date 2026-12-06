//! Cliente del protocolo System One (`POST /v1/systemone`).
//!
//! El mismo cliente habla con Laya (`laya-serve`, local y abierto) y con Jev (TypeSafe,
//! servicio en la nube): Laya implementa el contrato de Jev a propósito. Lo que cambia
//! entre los dos es a dónde van los datos, y eso lo decide quien configura la URL.

use crate::answer::Answers;
use crate::error::{Error, Result};
use crate::question::Questions;
use crate::Judge;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// La URL por defecto de `laya-serve` con `LAYA_PORT=8000`.
pub const DEFAULT_LAYA_URL: &str = "http://127.0.0.1:8000";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

pub struct SystemOneJudge {
    base_url: String,
    model: Option<String>,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl SystemOneJudge {
    /// `model` es obligatorio para Jev (`jev-latest`…) y opcional para Laya, que elige
    /// checkpoint según el idioma si no se le dice (`multilingual`, `typed-decisions`…).
    pub fn new(base_url: impl Into<String>, model: Option<String>) -> Result<Self> {
        Self::with_timeout(base_url, model, DEFAULT_TIMEOUT)
    }

    pub fn with_timeout(
        base_url: impl Into<String>,
        model: Option<String>,
        timeout: Duration,
    ) -> Result<Self> {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        Ok(Self {
            base_url,
            model: model.filter(|m| !m.trim().is_empty()),
            api_key: None,
            client: reqwest::Client::builder().timeout(timeout).build()?,
        })
    }

    /// Clave para `Authorization: Bearer`. Se niega a mandarla en claro fuera de esta
    /// máquina: por `http://` a otro host, la clave viaja legible para cualquiera en medio.
    pub fn with_api_key(mut self, key: impl Into<String>) -> Result<Self> {
        let key = key.into();
        if key.trim().is_empty() {
            return Ok(self);
        }
        if self.base_url.starts_with("http://") && !is_loopback_url(&self.base_url) {
            return Err(Error::Config(format!(
                "no se manda una clave por http a {}: usa https",
                self.base_url
            )));
        }
        self.api_key = Some(key.trim().to_string());
        Ok(self)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// `true` si el juez corre en esta máquina: los datos no salen de ella.
    pub fn is_local(&self) -> bool {
        is_loopback_url(&self.base_url)
    }

    fn body(&self, state: &Value, questions: &Questions) -> Value {
        let mut body = json!({ "state": state, "questions": questions });
        if let Some(m) = &self.model {
            body["model"] = json!(m);
        }
        body
    }
}

fn is_loopback_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    let host = if let Some(v6) = rest.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        rest.split(['/', ':']).next().unwrap_or("")
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[async_trait]
impl Judge for SystemOneJudge {
    fn name(&self) -> &str {
        &self.base_url
    }

    async fn ask(&self, state: &Value, questions: &Questions) -> Result<Answers> {
        questions.validate()?;
        let started = Instant::now();
        let mut req = self
            .client
            .post(format!("{}/v1/systemone", self.base_url))
            .json(&self.body(state, questions));
        if let Some(k) = &self.api_key {
            req = req.bearer_auth(k);
        }
        let res = req.send().await?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            return Err(Error::Status {
                status: status.as_u16(),
                body: body.chars().take(500).collect(),
            });
        }
        let body: Value = res.json().await?;
        let mut answers = Answers::from_wire(&body, questions)?;
        answers.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        tracing::debug!(
            judge = %self.base_url,
            questions = questions.len(),
            ms = answers.elapsed_ms,
            "judge answered"
        );
        Ok(answers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::question::Question;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// `laya-serve` de mentira: guarda la última petición y responde lo que se le diga.
    /// Escrito a mano, como el de `llm-router`, porque lo que se prueba es el trato HTTP.
    async fn fake_judge(status: u16, body: &'static str) -> (String, Arc<Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen2.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    *seen.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
                    let res = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(res.as_bytes()).await;
                    let _ = socket.flush().await;
                });
            }
        });
        (format!("http://{addr}"), seen)
    }

    fn durable() -> Questions {
        Questions::new().ask(
            "durable",
            Question::noul_with("¿Es duradero `message`?", "una regla", "una tarea"),
        )
    }

    #[tokio::test]
    async fn pregunta_y_lee_la_respuesta() {
        let (url, seen) = fake_judge(
            200,
            r#"{"answers":{"durable":{"type":"noul","noul":0.91}},"usage":{"input_tokens":40}}"#,
        )
        .await;
        let j = SystemOneJudge::new(url, Some("multilingual".into())).unwrap();
        let a = j
            .ask(&json!({"message": "siempre SQLite"}), &durable())
            .await
            .unwrap();
        assert_eq!(a.get("durable").unwrap().p_true(), Some(0.91));
        assert_eq!(a.input_tokens, 40);

        let req = seen.lock().unwrap().clone();
        assert!(req.starts_with("POST /v1/systemone "));
        assert!(req.contains(r#""model":"multilingual""#));
        assert!(req.contains(r#""state":{"message":"siempre SQLite"}"#));
        // Sin clave configurada no se manda cabecera de autorización.
        assert!(!req.to_ascii_lowercase().contains("authorization"));
    }

    #[tokio::test]
    async fn manda_la_clave_solo_si_hay() {
        let (url, seen) =
            fake_judge(200, r#"{"answers":{"durable":{"type":"noul","noul":0.1}}}"#).await;
        let j = SystemOneJudge::new(url, None)
            .unwrap()
            .with_api_key("k-123")
            .unwrap();
        j.ask(&json!("x"), &durable()).await.unwrap();
        let req = seen.lock().unwrap().clone();
        assert!(req.contains("authorization: Bearer k-123"));
        assert!(
            !req.contains("\"model\""),
            "sin modelo, Laya elige checkpoint"
        );
    }

    #[tokio::test]
    async fn un_error_del_servidor_llega_como_error() {
        let (url, _) = fake_judge(503, r#"{"detail":"server busy, try again later"}"#).await;
        let j = SystemOneJudge::new(url, None).unwrap();
        match j.ask(&json!("x"), &durable()).await {
            Err(Error::Status { status, body }) => {
                assert_eq!(status, 503);
                assert!(body.contains("busy"));
            }
            other => panic!("se esperaba Status, llegó {other:?}"),
        }
    }

    #[tokio::test]
    async fn no_gasta_la_peticion_si_la_pregunta_es_invalida() {
        let (url, seen) = fake_judge(200, "{}").await;
        let j = SystemOneJudge::new(url, None).unwrap();
        assert!(j.ask(&json!("x"), &Questions::new()).await.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn no_manda_claves_en_claro_fuera_de_la_maquina() {
        let remoto = SystemOneJudge::new("http://judge.example.com", None).unwrap();
        assert!(remoto.with_api_key("k").is_err());
        for local in [
            "http://127.0.0.1:8000",
            "http://localhost:8000/",
            "http://[::1]:8000",
        ] {
            let j = SystemOneJudge::new(local, None).unwrap();
            assert!(j.is_local(), "{local}");
            assert!(j.with_api_key("k").is_ok(), "{local}");
        }
        let jev =
            SystemOneJudge::new("https://api.typesafe.ai", Some("jev-latest".into())).unwrap();
        assert!(!jev.is_local());
        assert!(jev.with_api_key("k").is_ok());
        // Un host que empieza por «localhost» no es localhost.
        assert!(!SystemOneJudge::new("http://localhost.evil.com", None)
            .unwrap()
            .is_local());
    }
}
