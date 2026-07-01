use crate::error::Result;
use crate::protocol::{
    CallToolParams, ClientInfo, GetPromptParams, GetPromptResult, InitializeParams,
    ListPromptsResult, ListResourcesResult, ListToolsResult, Prompt, ReadResourceParams,
    ReadResourceResult, Resource, Tool, ToolCallResult, MCP_PROTOCOL_VERSION,
};
use crate::transport::Transport;
use serde_json::json;
use std::sync::Arc;

pub struct McpClient {
    transport: Arc<dyn Transport>,
    initialized: bool,
}

impl McpClient {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self {
            transport,
            initialized: false,
        }
    }

    pub async fn spawn_stdio(
        command: &str,
        args: &[String],
        env: std::collections::HashMap<String, String>,
    ) -> Result<Self> {
        let t = crate::transport::StdioTransport::spawn(command, args, env).await?;
        Ok(Self::new(Arc::new(t)))
    }

    pub fn new_http(
        url: String,
        headers: std::collections::HashMap<String, String>,
    ) -> Result<Self> {
        let t = crate::transport::HttpTransport::new(url, headers)?;
        Ok(Self::new(Arc::new(t)))
    }

    pub async fn new_sse(
        url: String,
        events_url: Option<String>,
        headers: std::collections::HashMap<String, String>,
    ) -> Result<Self> {
        let t = crate::transport::SseTransport::connect(url, events_url, headers).await?;
        Ok(Self::new(Arc::new(t)))
    }

    pub async fn initialize(&mut self) -> Result<()> {
        let params = InitializeParams {
            protocol_version: MCP_PROTOCOL_VERSION.into(),
            capabilities: json!({}),
            client_info: ClientInfo {
                name: "mnemos".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
        };
        let _ = self
            .transport
            .request("initialize", Some(serde_json::to_value(params)?))
            .await?;
        self.transport
            .notify("notifications/initialized", None)
            .await?;
        self.initialized = true;
        Ok(())
    }

    pub async fn list_tools(&self) -> Result<Vec<Tool>> {
        let resp = self.transport.request("tools/list", None).await?;
        let result: ListToolsResult = serde_json::from_value(resp.result.unwrap_or_default())?;
        Ok(result.tools)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<ToolCallResult> {
        let params = CallToolParams {
            name: name.into(),
            arguments,
        };
        let resp = self
            .transport
            .request("tools/call", Some(serde_json::to_value(params)?))
            .await?;
        Ok(serde_json::from_value(resp.result.unwrap_or_default())?)
    }

    pub async fn list_resources(&self) -> Result<Vec<Resource>> {
        let resp = self.transport.request("resources/list", None).await?;
        let result: ListResourcesResult = serde_json::from_value(resp.result.unwrap_or_default())?;
        Ok(result.resources)
    }

    pub async fn read_resource(&self, uri: &str) -> Result<ReadResourceResult> {
        let params = ReadResourceParams { uri: uri.into() };
        let resp = self
            .transport
            .request("resources/read", Some(serde_json::to_value(params)?))
            .await?;
        Ok(serde_json::from_value(resp.result.unwrap_or_default())?)
    }

    pub async fn list_prompts(&self) -> Result<Vec<Prompt>> {
        let resp = self.transport.request("prompts/list", None).await?;
        let result: ListPromptsResult = serde_json::from_value(resp.result.unwrap_or_default())?;
        Ok(result.prompts)
    }

    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<GetPromptResult> {
        let params = GetPromptParams {
            name: name.into(),
            arguments,
        };
        let resp = self
            .transport
            .request("prompts/get", Some(serde_json::to_value(params)?))
            .await?;
        Ok(serde_json::from_value(resp.result.unwrap_or_default())?)
    }
}
