//! Embedder compartido por IPC — un proceso carga el modelo, el resto lo pide prestado.
//!
//! El modelo ONNX por defecto (`paraphrase-multilingual-MiniLM-L12-v2`) ocupa ~1.1 GB
//! residentes, y ONNX Runtime copia los pesos a su propia arena en lugar de mapear el
//! fichero: cada proceso paga el gigabyte entero, sin compartir una sola página. Como
//! cada cliente MCP arranca su propio binario `mnemos`, el consumo crecía linealmente
//! con el número de sesiones abiertas (5 procesos ≈ 5.4 GB).
//!
//! Aquí el daemon —que ya corre siempre— publica su embedder en un socket Unix y los
//! demás procesos se conectan como clientes. El coste pasa a ser constante.
//!
//! Protocolo: JSON delimitado por saltos de línea (NDJSON), petición → respuesta.
//! El handshake `info` expone dimensión y `model_id`; el cliente rechaza la conexión
//! si el modelo no es el que esperaba, porque vectores de modelos distintos no son
//! comparables y mezclarlos corrompe la búsqueda semántica en silencio.

use crate::embeddings::Embedder;
use crate::error::{Error, Result};
#[cfg(unix)]
use async_trait::async_trait;
#[cfg(unix)]
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Versión del protocolo. Se sube al cambiar la forma de los mensajes, para que un
/// daemon viejo y un cliente nuevo (o al revés) fallen en el handshake en vez de
/// entenderse a medias.
pub const PROTOCOL_VERSION: u32 = 1;

/// Longitud máxima segura de la ruta de un socket Unix. `sun_path` son 108 bytes en
/// Linux y 104 en macOS; se usa el mínimo, menos el NUL final. Rebasarlo da un
/// `io error: path must be shorter than SUN_LEN` que no dice nada útil, así que se
/// valida antes con un mensaje que nombra el límite.
#[cfg(unix)]
const MAX_SOCKET_PATH_LEN: usize = 103;

/// Ruta del socket: `$MNEMOS_EMBED_SOCKET` → `~/.mnemos/run/embed.sock`.
pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("MNEMOS_EMBED_SOCKET") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    match dirs::home_dir() {
        Some(h) => h.join(".mnemos").join("run").join("embed.sock"),
        None => PathBuf::from("/tmp/mnemos-embed.sock"),
    }
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    /// Handshake: devuelve versión, dimensión y `model_id`.
    Info,
    /// Embebe un lote de textos.
    Embed { texts: Vec<String> },
}

/// Respuesta con campos opcionales en vez de un enum etiquetado: así un cliente viejo
/// ignora campos nuevos y un campo añadido no rompe el parseo.
#[cfg(unix)]
#[derive(Debug, Default, Serialize, Deserialize)]
struct Response {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dim: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vectors: Option<Vec<Vec<f32>>>,
}

#[cfg(unix)]
impl Response {
    fn info(dim: usize, model_id: String) -> Self {
        Self {
            ok: true,
            version: Some(PROTOCOL_VERSION),
            dim: Some(dim),
            model_id: Some(model_id),
            ..Default::default()
        }
    }

    fn vectors(v: Vec<Vec<f32>>) -> Self {
        Self {
            ok: true,
            vectors: Some(v),
            ..Default::default()
        }
    }

    fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------- servidor

/// Publica `embedder` en el socket y devuelve el handle del bucle de accept.
///
/// Falla si ya hay otro proceso sirviendo: es señal de que corre un segundo daemon,
/// y el llamante debería avisar en vez de duplicar el modelo en memoria.
#[cfg(unix)]
pub async fn serve(embedder: Arc<dyn Embedder>) -> Result<tokio::task::JoinHandle<()>> {
    serve_at(&socket_path(), embedder).await
}

/// Como [`serve`] pero en una ruta explícita, sin consultar el entorno.
#[cfg(unix)]
pub async fn serve_at(
    path: &Path,
    embedder: Arc<dyn Embedder>,
) -> Result<tokio::task::JoinHandle<()>> {
    use tokio::net::UnixListener;

    let path = path.to_path_buf();
    check_socket_path(&path)?;
    prepare_socket_dir(&path)?;

    // Un socket huérfano de un daemon que murió sin limpiar hace fallar `bind` con
    // AddrInUse igual que uno vivo. La única forma de distinguirlos es intentar
    // conectar: si la conexión es rechazada, no hay nadie escuchando y el inodo se
    // puede borrar.
    if path.exists() {
        if tokio::net::UnixStream::connect(&path).await.is_ok() {
            return Err(Error::Other(format!(
                "ya hay un embedder sirviendo en {}",
                path.display()
            )));
        }
        std::fs::remove_file(&path)?;
    }

    let listener = UnixListener::bind(&path)?;
    restrict_socket(&path);

    let handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let embedder = Arc::clone(&embedder);
                    tokio::spawn(async move {
                        if let Err(e) = handle_conn(stream, embedder).await {
                            tracing::debug!("embed ipc: conexión terminada: {e}");
                        }
                    });
                }
                Err(e) => {
                    tracing::warn!("embed ipc: accept falló, se detiene el servidor: {e}");
                    break;
                }
            }
        }
    });

    tracing::info!(socket = %path.display(), "embed ipc: sirviendo embedder compartido");
    Ok(handle)
}

#[cfg(not(unix))]
pub async fn serve(_embedder: Arc<dyn Embedder>) -> Result<tokio::task::JoinHandle<()>> {
    Err(Error::Other(
        "el embedder compartido por IPC solo está disponible en plataformas Unix".into(),
    ))
}

/// Borra el socket al apagar, para no dejar un inodo huérfano que el siguiente
/// arranque tenga que sondear.
pub fn cleanup_socket() {
    cleanup_socket_at(&socket_path());
}

/// Como [`cleanup_socket`] pero en una ruta explícita.
pub fn cleanup_socket_at(path: &Path) {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
fn check_socket_path(path: &Path) -> Result<()> {
    let len = path.as_os_str().as_encoded_bytes().len();
    if len > MAX_SOCKET_PATH_LEN {
        return Err(Error::Other(format!(
            "la ruta del socket tiene {len} bytes y el máximo son {MAX_SOCKET_PATH_LEN}; \
             usa una más corta en MNEMOS_EMBED_SOCKET: {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn prepare_socket_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        // El socket da acceso al embedder a cualquiera que pueda abrirlo; en una
        // máquina multiusuario eso es lectura de CPU ajena. 0700 lo deja en el dueño.
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_socket(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(unix)]
async fn handle_conn(
    stream: tokio::net::UnixStream,
    embedder: Arc<dyn Embedder>,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (read_half, mut write_half) = stream.into_split();
    let mut lines = BufReader::new(read_half).lines();

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Info) => Response::info(embedder.dim(), embedder.model_id()),
            Ok(Request::Embed { texts }) => match embedder.embed_batch(&texts).await {
                Ok(v) => Response::vectors(v),
                Err(e) => Response::err(e.to_string()),
            },
            Err(e) => Response::err(format!("petición inválida: {e}")),
        };
        let mut buf = serde_json::to_vec(&resp).unwrap_or_else(|e| {
            serde_json::to_vec(&Response::err(format!("respuesta no serializable: {e}")))
                .expect("la respuesta de error siempre serializa")
        });
        buf.push(b'\n');
        write_half.write_all(&buf).await?;
        write_half.flush().await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ cliente

/// Embedder que delega en el daemon por socket Unix. No carga el modelo.
#[cfg(unix)]
pub struct DaemonEmbedder {
    path: PathBuf,
    dim: usize,
    model_id: String,
    conn: tokio::sync::Mutex<Option<Conn>>,
}

#[cfg(unix)]
struct Conn {
    reader: tokio::io::BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

#[cfg(unix)]
impl Conn {
    async fn open(path: &Path) -> Result<Self> {
        let stream = tokio::net::UnixStream::connect(path).await?;
        let (r, w) = stream.into_split();
        Ok(Self {
            reader: tokio::io::BufReader::new(r),
            writer: w,
        })
    }

    async fn request(&mut self, req: &Request) -> Result<Response> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        let mut buf = serde_json::to_vec(req)?;
        buf.push(b'\n');
        self.writer.write_all(&buf).await?;
        self.writer.flush().await?;

        let mut line = String::new();
        let n = self.reader.read_line(&mut line).await?;
        if n == 0 {
            return Err(Error::Other(
                "el daemon de embeddings cerró la conexión".into(),
            ));
        }
        let resp: Response = serde_json::from_str(line.trim())?;
        if !resp.ok {
            return Err(Error::Other(format!(
                "daemon de embeddings: {}",
                resp.error.unwrap_or_else(|| "error desconocido".into())
            )));
        }
        Ok(resp)
    }
}

#[cfg(unix)]
impl DaemonEmbedder {
    /// Conecta y hace el handshake.
    ///
    /// `expect_model_id` es la comprobación que evita el fallo silencioso: si el daemon
    /// sirve un modelo distinto al que este proceso habría cargado, los vectores no son
    /// comparables con los ya almacenados, así que es preferible rechazar la conexión y
    /// caer al modelo local que devolver resultados sutilmente equivocados.
    pub async fn connect(expect_model_id: Option<&str>) -> Result<Self> {
        Self::connect_at(&socket_path(), expect_model_id).await
    }

    /// Como [`DaemonEmbedder::connect`] pero en una ruta explícita.
    pub async fn connect_at(path: &Path, expect_model_id: Option<&str>) -> Result<Self> {
        let path = path.to_path_buf();
        check_socket_path(&path)?;
        let mut conn = Conn::open(&path).await?;
        let info = conn.request(&Request::Info).await?;

        let version = info.version.unwrap_or(0);
        if version != PROTOCOL_VERSION {
            return Err(Error::Other(format!(
                "versión de protocolo incompatible: el daemon habla v{version}, este binario v{PROTOCOL_VERSION}"
            )));
        }
        let dim = info
            .dim
            .ok_or_else(|| Error::Other("el handshake no trae dimensión".into()))?;
        let model_id = info
            .model_id
            .ok_or_else(|| Error::Other("el handshake no trae model_id".into()))?;
        if let Some(want) = expect_model_id {
            if want != model_id {
                return Err(Error::Other(format!(
                    "el daemon sirve `{model_id}` pero se esperaba `{want}`; los vectores no serían comparables"
                )));
            }
        }

        Ok(Self {
            path,
            dim,
            model_id,
            conn: tokio::sync::Mutex::new(Some(conn)),
        })
    }

    /// Envía una petición reconectando una vez si la conexión estaba muerta —el daemon
    /// puede haberse reiniciado entre llamadas, y un socket caído no debería tumbar la
    /// búsqueda del cliente.
    async fn call(&self, req: &Request) -> Result<Response> {
        let mut guard = self.conn.lock().await;
        let mut last_err: Option<Error> = None;

        for _ in 0..2 {
            if guard.is_none() {
                match Conn::open(&self.path).await {
                    Ok(c) => *guard = Some(c),
                    Err(e) => {
                        last_err = Some(e);
                        continue;
                    }
                }
            }
            let conn = guard.as_mut().expect("la conexión acaba de abrirse");
            match conn.request(req).await {
                Ok(r) => return Ok(r),
                Err(e) => {
                    *guard = None;
                    last_err = Some(e);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| Error::Other("el daemon de embeddings no responde".into())))
    }
}

#[cfg(unix)]
#[async_trait]
impl Embedder for DaemonEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }

    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let out = self.embed_batch(&[text.to_string()]).await?;
        out.into_iter()
            .next()
            .ok_or_else(|| Error::Other("el daemon no devolvió ningún vector".into()))
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let resp = self
            .call(&Request::Embed {
                texts: texts.to_vec(),
            })
            .await?;
        let vectors = resp
            .vectors
            .ok_or_else(|| Error::Other("la respuesta del daemon no trae vectores".into()))?;
        if vectors.len() != texts.len() {
            return Err(Error::Other(format!(
                "el daemon devolvió {} vectores para {} textos",
                vectors.len(),
                texts.len()
            )));
        }
        Ok(vectors)
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::embeddings::HashEmbedder;

    /// Cada test usa su propio socket en un tempdir. Se pasa la ruta explícita en vez
    /// de tocar `MNEMOS_EMBED_SOCKET`: los tests corren en hilos del mismo proceso y
    /// una env var compartida los haría competir entre sí (y con el daemon real).
    fn socket_in(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("embed.sock")
    }

    #[tokio::test]
    async fn client_matches_server_vectors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = socket_in(&dir);
        let local = Arc::new(HashEmbedder::new(64));
        let _srv = serve_at(&sock, local.clone()).await.expect("serve");

        let client = DaemonEmbedder::connect_at(&sock, Some(&local.model_id()))
            .await
            .expect("connect");
        assert_eq!(client.dim(), local.dim());
        assert_eq!(client.model_id(), local.model_id());

        let via_ipc = client.embed("hola mundo").await.expect("embed");
        let direct = local.embed("hola mundo").await.expect("embed");
        assert_eq!(via_ipc, direct);

        let batch = client
            .embed_batch(&["uno".into(), "dos".into(), "tres".into()])
            .await
            .expect("batch");
        assert_eq!(batch.len(), 3);
        assert_ne!(batch[0], batch[1]);
    }

    #[tokio::test]
    async fn model_mismatch_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = socket_in(&dir);
        let _srv = serve_at(&sock, Arc::new(HashEmbedder::new(32)))
            .await
            .expect("serve");

        let err = match DaemonEmbedder::connect_at(&sock, Some("otro-modelo")).await {
            Err(e) => e,
            Ok(_) => panic!("debe rechazar un modelo distinto"),
        };
        assert!(err.to_string().contains("no serían comparables"));
    }

    #[tokio::test]
    async fn overlong_socket_path_is_named() {
        let long = PathBuf::from(format!("/tmp/{}/embed.sock", "x".repeat(120)));
        let err = match serve_at(&long, Arc::new(HashEmbedder::new(8))).await {
            Err(e) => e,
            Ok(_) => panic!("una ruta que excede sun_path debe fallar"),
        };
        assert!(err.to_string().contains("el máximo son"));
    }

    #[tokio::test]
    async fn connect_fails_without_daemon() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(DaemonEmbedder::connect_at(&socket_in(&dir), None)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn second_server_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = socket_in(&dir);
        let _srv = serve_at(&sock, Arc::new(HashEmbedder::new(16)))
            .await
            .expect("serve");
        // Un segundo daemon no debe robar el socket ni duplicar el modelo en memoria.
        assert!(serve_at(&sock, Arc::new(HashEmbedder::new(16)))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn stale_socket_is_reclaimed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = socket_in(&dir);
        // Simula el inodo que deja un daemon que murió sin limpiar.
        std::fs::write(&sock, b"").expect("stale file");
        let _srv = serve_at(&sock, Arc::new(HashEmbedder::new(16)))
            .await
            .expect("serve");
        assert!(DaemonEmbedder::connect_at(&sock, None).await.is_ok());
    }

    #[tokio::test]
    async fn reconnects_after_daemon_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = socket_in(&dir);
        let srv = serve_at(&sock, Arc::new(HashEmbedder::new(16)))
            .await
            .expect("serve");
        let client = DaemonEmbedder::connect_at(&sock, None)
            .await
            .expect("connect");
        let before = client.embed("hola").await.expect("embed");

        // Reinicio del daemon: la conexión cacheada del cliente queda muerta.
        srv.abort();
        cleanup_socket_at(&sock);
        let _srv2 = serve_at(&sock, Arc::new(HashEmbedder::new(16)))
            .await
            .expect("re-serve");

        let after = client.embed("hola").await.expect("embed tras reinicio");
        assert_eq!(before, after);
    }
}
