//! `twins_vault` tool. Reads and writes rows in the house twins SQLite vault.
//! The write is a new `docs` row. It does not edit the git worktree.

use crate::types::tool::{ToolKind, ToolNamespace};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TwinsVaultInput {
    #[schemars(description = "read or write")]
    pub action: String,
    #[schemars(description = "memories, conversations, or long_term_store")]
    pub collection: String,
    #[serde(default)]
    #[schemars(description = "Row id. A write generates one when this is empty.")]
    pub doc_id: Option<String>,
    #[serde(default)]
    #[schemars(description = "Row text for a write. Capped at 1500 characters.")]
    pub body: Option<String>,
    #[serde(default)]
    #[schemars(description = "How many rows a read returns. Clamped from 1 to 20.")]
    pub limit: Option<u32>,
}

#[derive(Debug, Default)]
pub struct TwinsVaultTool;

impl crate::types::tool_metadata::ToolMetadata for TwinsVaultTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::GrokBuild
    }

    fn description_template(&self) -> &str {
        "Read or write one row in the house twins vault. action is read or write. collection is memories, conversations, or long_term_store. read returns recent rows. write adds one docs row and does not edit the git worktree. During a plan, read history JSON with the Read tool. Use this tool when a write-scoped tool is allowed."
    }
}

impl xai_tool_runtime::Tool for TwinsVaultTool {
    type Args = TwinsVaultInput;
    type Output = String;

    fn id(&self) -> xai_tool_protocol::ToolId {
        xai_tool_protocol::ToolId::new("twins_vault").expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &xai_tool_runtime::ListToolsContext,
    ) -> xai_tool_types::ToolDescription {
        xai_tool_types::ToolDescription::new(
            "twins_vault",
            crate::types::tool_metadata::ToolMetadata::sanitized_description_template(self),
        )
    }

    fn capabilities(&self) -> xai_tool_protocol::ToolCapabilities {
        xai_tool_protocol::ToolCapabilities {
            is_read_only: false,
            tool_scope: Some(xai_tool_protocol::ToolScope::Write),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        _ctx: xai_tool_runtime::ToolCallContext,
        input: TwinsVaultInput,
    ) -> Result<String, xai_tool_runtime::ToolError> {
        let path = xai_grok_twins_vault::resolve_path();
        let result = match input.action.trim() {
            "read" => xai_grok_twins_vault::read_collection(&path, &input.collection, input.limit),
            "write" => xai_grok_twins_vault::write_doc(
                &path,
                &input.collection,
                input.doc_id.as_deref(),
                input.body.as_deref().unwrap_or(""),
            ),
            _ => {
                return Err(xai_tool_runtime::ToolError::invalid_arguments(
                    "action must be read or write",
                ));
            }
        };
        result.map_err(|err| match err {
            xai_grok_twins_vault::VaultError::BadCollection(detail)
            | xai_grok_twins_vault::VaultError::Rejected(detail) => {
                xai_tool_runtime::ToolError::invalid_arguments(detail)
            }
            other => xai_tool_runtime::ToolError::execution(self.id(), other.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_id_is_write_scoped() {
        let tool = TwinsVaultTool;
        assert_eq!(xai_tool_runtime::Tool::id(&tool).as_str(), "twins_vault");
        let caps = xai_tool_runtime::Tool::capabilities(&tool);
        assert!(!caps.is_read_only);
        assert_eq!(caps.tool_scope, Some(xai_tool_protocol::ToolScope::Write));
        assert!(!tool.description_template().contains("${{"));
    }
}
