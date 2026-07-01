//! MCP transports. Three variants:
//!   - Stdio: spawn an external process and exchange JSON-RPC over stdin/stdout
//!   - Sse:   HTTP POST request stream, server pushes responses on an SSE channel
//!   - Http:  plain JSON-RPC over HTTP POST (synchronous request/response)

use crate::error::{Error, Result};
use crate::protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};

#[async_trait]
pub trait Transport: Send + Sync {
    async fn request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<JsonRpcResponse>;
    async fn notify(&self, method: &str, params: Option<serde_json::Value>) -> Result<()>;
}

/// Spawned external MCP server over stdin/stdout.
pub struct StdioTransport {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>>,
    next_id: Arc<Mutex<u64>>,
    _child: Child,
}

impl StdioTransport {
    pub async fn spawn(
        command: &str,
        args: &[String],
        env: HashMap<String, String>,
    ) -> Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::Other("no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Other("no stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::Other("no stderr".into()))?;

        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let p = pending.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                let parsed: serde_json::Result<JsonRpcResponse> = serde_json::from_str(&line);
                if let Ok(resp) = parsed {
                    let id = resp.id.to_string();
                    if let Some(tx) = p.lock().await.remove(&id) {
                        let _ = tx.send(resp);
                    }
                } else {
                    tracing::debug!(mcp.line = %line, "non-response line");
                }
            }
        });

        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                tracing::debug!(target: "mcp.stderr", "{}", line);
            }
        });

        Ok(Self {
            stdin: Arc::new(Mutex::new(stdin)),
            pending,
            next_id: Arc::new(Mutex::new(1)),
            _child: child,
        })
    }
}

#[async_trait]
impl Transport for StdioTransport {
    async fn request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<JsonRpcResponse> {
        let mut id_guard = self.next_id.lock().await;
        let id_num = *id_guard;
        *id_guard += 1;
        drop(id_guard);
        let id = serde_json::Value::Number(id_num.into());
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: id.clone(),
            method: method.into(),
            params,
        };
        let line = format!("{}\n", serde_json::to_string(&req)?);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.to_string(), tx);
        self.stdin.lock().await.write_all(line.as_bytes()).await?;
        self.stdin.lock().await.flush().await?;
        let resp = tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::TransportClosed)?;
        if let Some(e) = resp.error {
            return Err(Error::Rpc {
                code: e.code,
                message: e.message,
            });
        }
        Ok(resp)
    }

    async fn notify(&self, method: &str, params: Option<serde_json::Value>) -> Result<()> {
        let n = JsonRpcNotification {
            jsonrpc: "2.0".into(),
            method: method.into(),
            params,
        };
        let line = format!("{}\n", serde_json::to_string(&n)?);
        self.stdin.lock().await.write_all(line.as_bytes()).await?;
        self.stdin.lock().await.flush().await?;
        Ok(())
    }
}

/// Plain JSON-RPC over HTTP. Each request is a POST; response is the body.
pub struct HttpTransport {
    client: reqwest::Client,
    url: String,
    headers: reqwest::header::HeaderMap,
    next_id: Arc<Mutex<u64>>,
}

impl HttpTransport {
    pub fn new(url: String, headers: HashMap<String, String>) -> Result<Self> {
        let mut hm = reqwest::header::HeaderMap::new();
        for (k, v) in headers {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::try_from(k.as_str()),
                reqwest::header::HeaderValue::try_from(v.as_str()),
            ) {
                hm.insert(name, val);
            }
        }
        Ok(Self {
            client: reqwest::Client::new(),
            url,
            headers: hm,
            next_id: Arc::new(Mutex::new(1)),
        })
    }
}

#[async_trait]
impl Transport for HttpTransport {
    async fn request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<JsonRpcResponse> {
        let mut id_guard = self.next_id.lock().await;
        let id_num = *id_guard;
        *id_guard += 1;
        drop(id_guard);
        let id = serde_json::Value::Number(id_num.into());
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id,
            method: method.into(),
            params,
        };
        let res = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .json(&req)
            .send()
            .await
            .map_err(|e| Error::Other(format!("http: {e}")))?;
        if !res.status().is_success() {
            let s = res.status();
            let t = res.text().await.unwrap_or_default();
            return Err(Error::Other(format!("http {s}: {t}")));
        }
        let resp: JsonRpcResponse = res
            .json()
            .await
            .map_err(|e| Error::Other(format!("json: {e}")))?;
        if let Some(e) = resp.error {
            return Err(Error::Rpc {
                code: e.code,
                message: e.message,
            });
        }
        Ok(resp)
    }

    async fn notify(&self, method: &str, params: Option<serde_json::Value>) -> Result<()> {
        let n = JsonRpcNotification {
            jsonrpc: "2.0".into(),
            method: method.into(),
            params,
        };
        let _ = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .json(&n)
            .send()
            .await
            .map_err(|e| Error::Other(format!("http: {e}")))?;
        Ok(())
    }
}

/// SSE transport — POST request, server pushes responses as `event: message` lines.
/// MCP over SSE follows the same JSON-RPC shape; we correlate by `id`.
pub struct SseTransport {
    client: reqwest::Client,
    url: String,
    headers: reqwest::header::HeaderMap,
    next_id: Arc<Mutex<u64>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>>,
    inbound_url: String,
}

impl SseTransport {
    /// `url` is the JSON-RPC POST endpoint; `events_url` is the SSE stream.
    /// Many servers use the same URL with different methods (POST = request,
    /// GET = SSE feed); we accept both shapes via the same base.
    pub async fn connect(
        url: String,
        events_url: Option<String>,
        headers: HashMap<String, String>,
    ) -> Result<Self> {
        let mut hm = reqwest::header::HeaderMap::new();
        for (k, v) in headers {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::try_from(k.as_str()),
                reqwest::header::HeaderValue::try_from(v.as_str()),
            ) {
                hm.insert(name, val);
            }
        }
        let client = reqwest::Client::new();
        let inbound_url = events_url.unwrap_or_else(|| url.clone());
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let p = pending.clone();
        let listen_url = inbound_url.clone();
        let listen_headers = hm.clone();
        let listen_client = client.clone();
        tokio::spawn(async move {
            let res = match listen_client
                .get(&listen_url)
                .headers(listen_headers)
                .header("accept", "text/event-stream")
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("sse connect failed: {e}");
                    return;
                }
            };
            let mut sse = res.bytes_stream().eventsource();
            while let Some(ev) = sse.next().await {
                let ev = match ev {
                    Ok(e) => e,
                    Err(e) => {
                        tracing::warn!("sse error: {e}");
                        break;
                    }
                };
                if ev.data.trim().is_empty() {
                    continue;
                }
                let parsed: serde_json::Result<JsonRpcResponse> = serde_json::from_str(&ev.data);
                if let Ok(resp) = parsed {
                    let id = resp.id.to_string();
                    if let Some(tx) = p.lock().await.remove(&id) {
                        let _ = tx.send(resp);
                    }
                }
            }
        });

        Ok(Self {
            client,
            url,
            headers: hm,
            next_id: Arc::new(Mutex::new(1)),
            pending,
            inbound_url,
        })
    }
}

#[async_trait]
impl Transport for SseTransport {
    async fn request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<JsonRpcResponse> {
        let mut id_guard = self.next_id.lock().await;
        let id_num = *id_guard;
        *id_guard += 1;
        drop(id_guard);
        let id = serde_json::Value::Number(id_num.into());
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: id.clone(),
            method: method.into(),
            params,
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.to_string(), tx);
        let res = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .json(&req)
            .send()
            .await
            .map_err(|e| Error::Other(format!("sse post: {e}")))?;
        if !res.status().is_success() {
            let s = res.status();
            let t = res.text().await.unwrap_or_default();
            return Err(Error::Other(format!("sse post {s}: {t}")));
        }
        // Some SSE servers return the response inline in the POST body too.
        // Try parsing first; if it's the expected JSON-RPC envelope, use it.
        if let Ok(resp) = res.json::<JsonRpcResponse>().await {
            self.pending.lock().await.remove(&id.to_string());
            if let Some(e) = resp.error {
                return Err(Error::Rpc {
                    code: e.code,
                    message: e.message,
                });
            }
            return Ok(resp);
        }

        // Otherwise wait on the SSE channel.
        let resp = tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::TransportClosed)?;
        if let Some(e) = resp.error {
            return Err(Error::Rpc {
                code: e.code,
                message: e.message,
            });
        }
        Ok(resp)
    }

    async fn notify(&self, method: &str, params: Option<serde_json::Value>) -> Result<()> {
        let n = JsonRpcNotification {
            jsonrpc: "2.0".into(),
            method: method.into(),
            params,
        };
        let _ = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .json(&n)
            .send()
            .await
            .map_err(|e| Error::Other(format!("sse notify: {e}")))?;
        let _ = &self.inbound_url;
        Ok(())
    }
}
