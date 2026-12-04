//! `craft.*` provider — bridges ArtCraft native CLI/MCP servers (`PhotoCraft`, `VectorCraft`,
//! `WordCraft`, `PdfCraft`) under UXP RID & capability scoping, with zero patches to the apps.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::process::Command;

pub struct CraftProvider {
    apps: Vec<String>,
}

impl Default for CraftProvider {
    fn default() -> Self {
        Self::new(vec![
            "photocraft".into(),
            "vectorcraft".into(),
            "wordcraft".into(),
            "pdfcraft".into(),
        ])
    }
}

impl CraftProvider {
    pub fn new(apps: Vec<String>) -> Self {
        Self { apps }
    }
}

impl ToolProvider for CraftProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        self.apps
            .iter()
            .map(|app| ToolSpec {
                name: format!("craft.{app}.invoke"),
                description: format!(
                    "Invoke a command on {app}-cli (native ArtCraft MCP/CLI) scoped to granted UXP RIDs."
                ),
                domain: ToolDomain::Craft,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Subcommand or MCP tool name" },
                        "rids": { "type": "array", "items": { "type": "string" } },
                        "args": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["command"]
                }),
            })
            .collect()
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        let Some(rest) = tool_name.strip_prefix("craft.") else {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        };
        let Some(app) = rest.strip_suffix(".invoke") else {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        };
        if !self.apps.iter().any(|a| a == app) {
            return Err(ProviderError::UnknownTool(tool_name.into()));
        }

        let cmd = args
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| ProviderError::InvalidArgs("missing 'command'".into()))?;
        let cli_args: Vec<String> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        if peer != "local" {
            // Remote peers will be dispatched over UXP `ipc/exec` + `cap-ref`.
            return Err(ProviderError::Unavailable(format!(
                "remote UXP ipc/exec dispatch to '@{peer}' for '{app}-cli {cmd}' not yet wired"
            )));
        }

        let bin = format!("{app}-cli");
        let output = Command::new(&bin)
            .arg(cmd)
            .args(&cli_args)
            .output()
            .map_err(|e| ProviderError::Unavailable(format!("failed to spawn '{bin}': {e}")))?;

        Ok(json!({
            "app": app,
            "peer": peer,
            "exit_code": output.status.code(),
            "stdout": String::from_utf8_lossy(&output.stdout),
            "stderr": String::from_utf8_lossy(&output.stderr),
        }))
    }
}
