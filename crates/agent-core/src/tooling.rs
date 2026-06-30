use crate::error::Result;
use llm_router::Tool;
use mcp_client::McpManager;

pub async fn collect_tools(manager: &McpManager) -> Result<Vec<(String, Tool)>> {
    let all = manager.list_all_tools().await?;
    let mut out = Vec::new();
    for (server, t) in all {
        let llm_tool = Tool {
            name: format!("{server}__{}", t.name),
            description: t.description.unwrap_or_default(),
            input_schema: t.input_schema,
        };
        out.push((server, llm_tool));
    }
    Ok(out)
}

pub fn split_tool_name(qualified: &str) -> Option<(&str, &str)> {
    qualified.split_once("__")
}
