//! Manages multiple MCP servers across stdio/SSE/HTTP. Each server is
//! initialised once; tools/resources/prompts are aggregated and addressed by
//! fully-qualified name `server::tool_name`.

use crate::client::McpClient;
use crate::error::{Error, Result};
use crate::protocol::{Prompt, Resource, Tool, ToolCallResult};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServerConfig {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
        #[serde(default)]
        enabled: bool,
        /// Tag the transport so `untagged` enums deserialize unambiguously.
        #[serde(default)]
        transport: Option<TransportTag>,
    },
    Remote {
        url: String,
        /// Required to distinguish from Stdio in `untagged` deserialisation.
        transport: TransportTag,
        #[serde(default)]
        events_url: Option<String>,
        #[serde(default)]
        headers: HashMap<String, String>,
        #[serde(default)]
        enabled: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TransportTag {
    Stdio,
    Sse,
    Http,
}

impl McpServerConfig {
    pub fn enabled(&self) -> bool {
        match self {
            McpServerConfig::Stdio { enabled, .. } => *enabled,
            McpServerConfig::Remote { enabled, .. } => *enabled,
        }
    }
}

pub struct McpManager {
    clients: Arc<RwLock<HashMap<String, Arc<McpClient>>>>,
}

impl Default for McpManager {
    fn default() -> Self {
        Self::new()
    }
}

impl McpManager {
    pub fn new() -> Self {
        Self {
            clients: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn add(&self, name: &str, cfg: McpServerConfig) -> Result<()> {
        if !cfg.enabled() {
            return Ok(());
        }
        let mut client = match cfg {
            McpServerConfig::Stdio {
                command, args, env, ..
            } => McpClient::spawn_stdio(&command, &args, env).await?,
            McpServerConfig::Remote {
                url,
                transport,
                events_url,
                headers,
                ..
            } => match transport {
                TransportTag::Http => McpClient::new_http(url, headers)?,
                TransportTag::Sse => McpClient::new_sse(url, events_url, headers).await?,
                TransportTag::Stdio => {
                    return Err(Error::Other(
                        "Stdio transport requires `command`+`args`, not `url`".into(),
                    ));
                }
            },
        };
        client.initialize().await?;
        self.clients
            .write()
            .await
            .insert(name.into(), Arc::new(client));
        Ok(())
    }

    pub async fn list_all_tools(&self) -> Result<Vec<(String, Tool)>> {
        let mut out = Vec::new();
        let clients = self.clients.read().await;
        for (name, client) in clients.iter() {
            let tools = client.list_tools().await?;
            for t in tools {
                out.push((name.clone(), t));
            }
        }
        Ok(out)
    }

    pub async fn list_all_resources(&self) -> Result<Vec<(String, Resource)>> {
        let mut out = Vec::new();
        let clients = self.clients.read().await;
        for (name, client) in clients.iter() {
            if let Ok(rs) = client.list_resources().await {
                for r in rs {
                    out.push((name.clone(), r));
                }
            }
        }
        Ok(out)
    }

    pub async fn list_all_prompts(&self) -> Result<Vec<(String, Prompt)>> {
        let mut out = Vec::new();
        let clients = self.clients.read().await;
        for (name, client) in clients.iter() {
            if let Ok(ps) = client.list_prompts().await {
                for p in ps {
                    out.push((name.clone(), p));
                }
            }
        }
        Ok(out)
    }

    pub async fn call(
        &self,
        server: &str,
        tool: &str,
        args: serde_json::Value,
    ) -> Result<ToolCallResult> {
        let clients = self.clients.read().await;
        let c = clients
            .get(server)
            .ok_or_else(|| Error::ServerNotFound(server.into()))?;
        c.call_tool(tool, args).await
    }

    pub async fn read_resource(
        &self,
        server: &str,
        uri: &str,
    ) -> Result<crate::protocol::ReadResourceResult> {
        let clients = self.clients.read().await;
        let c = clients
            .get(server)
            .ok_or_else(|| Error::ServerNotFound(server.into()))?;
        c.read_resource(uri).await
    }

    pub async fn get_prompt(
        &self,
        server: &str,
        name: &str,
        args: serde_json::Value,
    ) -> Result<crate::protocol::GetPromptResult> {
        let clients = self.clients.read().await;
        let c = clients
            .get(server)
            .ok_or_else(|| Error::ServerNotFound(server.into()))?;
        c.get_prompt(name, args).await
    }
}
