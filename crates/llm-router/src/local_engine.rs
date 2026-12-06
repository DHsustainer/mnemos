//! Supervisión del motor local: que el usuario no tenga que acordarse de levantarlo.
//!
//! El proveedor `local` sabe *hablar* con un motor; esto se encarga de que **haya** uno.
//! Es el mismo patrón con el que el daemon ya publica el embedder: un proceso pesado, con
//! un modelo cargado, vigilado por Mnemos y compartido por todo lo demás.
//!
//! # La regla que gobierna todo este módulo: no matar lo que no arrancaste
//!
//! Si ya hay algo escuchando, Mnemos **se engancha** y no toca el proceso. Ese servidor
//! puede ser el llama-server que el usuario usa para otras cosas, con otro modelo cargado
//! y media hora de warm-up encima. Cerrar Mnemos no puede llevárselo por delante. Solo se
//! mata al hijo propio, y solo si lo arrancamos nosotros.

use crate::error::{Error, Result};
use crate::providers::local::LocalProvider;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEngineConfig {
    /// Si está apagado no se arranca ni se busca nada. Por defecto **apagado**: lanzar
    /// procesos ajenos no es algo que un motor de memoria deba hacer sin permiso explícito.
    #[serde(default)]
    pub enabled: bool,
    /// Binario del motor (`llama-server`, `ollama`, `coli`…). Sin él, Mnemos solo se
    /// engancha a lo que ya esté corriendo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Endpoint fijo. Sin esto se descubre entre los puertos habituales.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Cuánto se espera a que el motor recién arrancado empiece a responder. Cargar un
    /// modelo grande desde disco tarda, así que el defecto es generoso.
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout_secs: u64,
}

fn default_startup_timeout() -> u64 {
    120
}

impl Default for LocalEngineConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            command: None,
            args: Vec::new(),
            base_url: None,
            startup_timeout_secs: default_startup_timeout(),
        }
    }
}

/// De dónde salió el motor al que estamos hablando.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineOrigin {
    /// Ya estaba corriendo. Mnemos no lo para nunca.
    Attached,
    /// Lo arrancó Mnemos y lo parará al salir.
    Spawned,
}

#[derive(Debug)]
pub struct LocalEngine {
    base_url: String,
    origin: EngineOrigin,
    /// `Some` únicamente si lo arrancamos nosotros. Es lo que autoriza a matarlo.
    child: Option<tokio::process::Child>,
}

impl LocalEngine {
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    pub fn origin(&self) -> EngineOrigin {
        self.origin
    }

    /// Garantiza que hay un motor local disponible.
    ///
    /// - Apagado en configuración → `Ok(None)`.
    /// - Ya hay uno escuchando → se engancha (nunca lo mata al salir).
    /// - No hay ninguno y hay `command` → lo arranca y espera a que responda.
    /// - No hay ninguno y no hay `command` → `Ok(None)` con un aviso: el consolidador
    ///   cae al sintetizador heurístico y Mnemos sigue funcionando sin LLM.
    pub async fn ensure(cfg: &LocalEngineConfig) -> Result<Option<Self>> {
        if !cfg.enabled {
            return Ok(None);
        }
        let client = reqwest::Client::new();

        // ¿Hay alguien ya?
        // Con `base_url` explícito se sondea con el presupuesto largo: aquí un falso
        // negativo no cuesta unos milisegundos, cuesta arrancar un segundo motor encima
        // del que ya estaba — exactamente lo que la regla de oro de este módulo prohíbe.
        let existing = match &cfg.base_url {
            Some(url) => LocalProvider::probe_with_timeout(
                &client,
                url,
                LocalProvider::attach_probe_timeout(),
            )
            .await
            .then(|| url.clone()),
            None => LocalProvider::discover(&client).await.map(|(_, url)| url),
        };
        if let Some(base_url) = existing {
            tracing::info!("llm local: enganchado a un motor ya en marcha en {base_url}");
            return Ok(Some(Self {
                base_url,
                origin: EngineOrigin::Attached,
                child: None,
            }));
        }

        let Some(command) = &cfg.command else {
            tracing::warn!(
                "llm local: activado pero no hay motor escuchando ni `command` que lanzar; \
                 se reintentará antes de cada ciclo de consolidación"
            );
            return Ok(None);
        };

        // El endpoint al que sondear tras arrancar: el configurado, o el primer candidato
        // del descubrimiento. Adivinarlo es inevitable —el motor aún no existe— y por eso
        // conviene fijar `base_url` cuando se usa un puerto no estándar.
        let base_url = cfg
            .base_url
            .clone()
            .unwrap_or_else(|| crate::providers::local::DISCOVERY[0].1.to_string());

        tracing::info!("llm local: arrancando `{command}` (esperando {base_url})");
        let child = tokio::process::Command::new(command)
            .args(&cfg.args)
            // Silenciado a propósito: un motor de inferencia escupe barras de progreso y
            // estadísticas por token que ahogarían el log del daemon. Para depurarlo, se
            // lanza a mano y Mnemos se engancha.
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::Provider(format!("no se pudo arrancar `{command}`: {e}")))?;

        let mut engine = Self {
            base_url,
            origin: EngineOrigin::Spawned,
            child: Some(child),
        };
        engine
            .wait_until_ready(&client, cfg.startup_timeout_secs)
            .await?;
        tracing::info!("llm local: motor listo en {}", engine.base_url);
        Ok(Some(engine))
    }

    /// Sondea hasta que el motor responda o se agote el plazo. Si el proceso muere por el
    /// camino se corta enseguida en vez de esperar el timeout entero: un binario que no
    /// existe o unos argumentos mal puestos deben fallar en un segundo, no en dos minutos.
    async fn wait_until_ready(
        &mut self,
        client: &reqwest::Client,
        timeout_secs: u64,
    ) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            if LocalProvider::probe(client, &self.base_url).await {
                return Ok(());
            }
            if let Some(child) = self.child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(Error::Provider(format!(
                        "el motor local murió al arrancar ({status}); \
                         compruébalo lanzándolo a mano para ver su salida"
                    )));
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::Provider(format!(
                    "el motor local no respondió en {timeout_secs}s en {}; \
                     sube `startup_timeout_secs` si el modelo tarda en cargar, \
                     o fija `base_url` si escucha en otro puerto",
                    self.base_url
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Para el motor **si lo arrancamos nosotros**. Enganchado a uno ajeno, no hace nada.
    pub async fn shutdown(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Servidor mínimo que responde cualquier cosa: basta para que la sonda lo vea vivo.
    ///
    /// Lee la petición **entera antes de contestar** aunque no le haga falta para nada. No
    /// es cortesía: en Windows, cerrar un socket que aún tiene bytes sin leer manda un RST
    /// y el cliente se come un error de conexión en vez de la respuesta que ya estaba
    /// escrita. Eso hacía que la sonda diera negativo y el test intentara arrancar el
    /// binario inexistente. En Linux y macOS el mismo código pasaba sin quejarse.
    async fn listening() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = socket.read(&mut buf).await;
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\
                              Connection: close\r\n\r\n{}",
                        )
                        .await;
                    let _ = socket.flush().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    #[tokio::test]
    async fn disabled_does_nothing() {
        let e = LocalEngine::ensure(&LocalEngineConfig::default())
            .await
            .unwrap();
        assert!(e.is_none());
    }

    /// La regla de oro: si el motor ya estaba, Mnemos se engancha y no se declara dueño.
    /// El `command` configurado ni se mira.
    #[tokio::test]
    async fn attaches_to_a_running_engine_without_spawning() {
        let url = listening().await;
        let cfg = LocalEngineConfig {
            enabled: true,
            base_url: Some(url.clone()),
            command: Some("/bin/definitivamente-no-existe".into()),
            ..Default::default()
        };
        let engine = LocalEngine::ensure(&cfg).await.unwrap().unwrap();
        assert_eq!(engine.origin(), EngineOrigin::Attached);
        assert_eq!(engine.base_url(), url);
        assert!(engine.child.is_none(), "no debe adoptar un proceso ajeno");
    }

    /// Activado, sin motor y sin `command`: no es un error. Mnemos arranca igual y la
    /// consolidación cae al sintetizador heurístico.
    #[tokio::test]
    async fn no_engine_and_no_command_is_not_fatal() {
        let cfg = LocalEngineConfig {
            enabled: true,
            base_url: Some("http://127.0.0.1:1/v1".into()),
            ..Default::default()
        };
        assert!(LocalEngine::ensure(&cfg).await.unwrap().is_none());
    }

    /// Un binario inexistente falla al instante y lo dice con su nombre.
    #[tokio::test]
    async fn missing_binary_fails_immediately() {
        let cfg = LocalEngineConfig {
            enabled: true,
            base_url: Some("http://127.0.0.1:1/v1".into()),
            command: Some("/bin/definitivamente-no-existe".into()),
            ..Default::default()
        };
        // `base_url` apunta a un puerto muerto, así que no se engancha a nada y el spawn
        // tiene que ejecutarse — y reventar.
        let err = LocalEngine::ensure(&cfg).await.unwrap_err().to_string();
        assert!(
            err.contains("definitivamente-no-existe"),
            "el error debe nombrar el binario: {err}"
        );
    }

    /// Un proceso que arranca pero nunca escucha: se corta por timeout con un mensaje que
    /// dice qué tocar, en vez de dejar el daemon colgado.
    #[tokio::test]
    async fn engine_that_never_listens_times_out() {
        let cfg = LocalEngineConfig {
            enabled: true,
            base_url: Some("http://127.0.0.1:1/v1".into()),
            command: Some("sleep".into()),
            args: vec!["30".into()],
            startup_timeout_secs: 1,
        };
        let err = LocalEngine::ensure(&cfg).await.unwrap_err().to_string();
        assert!(err.contains("no respondió"), "mensaje inesperado: {err}");
        assert!(
            err.contains("startup_timeout_secs"),
            "no dice qué tocar: {err}"
        );
    }

    /// Un proceso que muere al arrancar no debe consumir el timeout entero.
    #[tokio::test]
    async fn dead_process_is_detected_before_the_timeout() {
        let cfg = LocalEngineConfig {
            enabled: true,
            base_url: Some("http://127.0.0.1:1/v1".into()),
            command: Some("false".into()),
            startup_timeout_secs: 60,
            ..Default::default()
        };
        let started = Instant::now();
        let err = LocalEngine::ensure(&cfg).await.unwrap_err().to_string();
        assert!(
            err.contains("murió al arrancar"),
            "mensaje inesperado: {err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "tardó {:?}: debería cortar en cuanto el proceso muere",
            started.elapsed()
        );
    }
}
