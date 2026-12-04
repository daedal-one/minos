//! `fabric.*` provider — read-only cross-device state and job monitoring across `/uxp/dev/*`.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

pub struct FabricProvider {
    uxp_root: PathBuf,
}

impl FabricProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    fn read_optional(&self, path: PathBuf) -> Option<String> {
        fs::read_to_string(path).ok().map(|s| s.trim().to_string())
    }
}

impl ToolProvider for FabricProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "fabric.peers.list".into(),
                description: "List all UXP-enabled devices currently visible under /uxp/dev.".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({ "type": "object", "properties": {} }),
            },
            ToolSpec {
                name: "fabric.device.status".into(),
                description: "Read device health, battery, and active foreground activity from /uxp/dev/<peer>/sys.".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "peer": { "type": "string", "description": "Target UXP peer name (defaults to request peer)" }
                    }
                }),
            },
            ToolSpec {
                name: "fabric.proc.list".into(),
                description: "Inspect active jobs, builds, or background tasks running on a UXP peer (/uxp/dev/<peer>/ipc/proc).".into(),
                domain: ToolDomain::Fabric,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "peer": { "type": "string" }
                    }
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        match tool_name {
            "fabric.peers.list" => {
                let dev_dir = self.uxp_root.join("dev");
                let mut peers = Vec::new();
                if dev_dir.exists() {
                    for entry in fs::read_dir(&dev_dir)? {
                        let entry = entry?;
                        if entry.file_type()?.is_dir() {
                            if let Some(name) = entry.file_name().to_str() {
                                peers.push(name.to_string());
                            }
                        }
                    }
                }
                peers.sort();
                Ok(json!({ "peers": peers }))
            }
            "fabric.device.status" => {
                let target = args.get("peer").and_then(Value::as_str).unwrap_or(peer);
                let sys_dir = self.uxp_root.join("dev").join(target).join("sys");
                if !sys_dir.exists() {
                    return Err(ProviderError::Unavailable(format!(
                        "peer '{}' has no mounted sys/ directory",
                        target
                    )));
                }
                let battery = self.read_optional(sys_dir.join("battery"));
                let info = self.read_optional(sys_dir.join("info"));
                let activity = self.read_optional(sys_dir.join("activity"));
                Ok(json!({
                    "peer": target,
                    "battery": battery,
                    "info": info,
                    "activity": activity
                }))
            }
            "fabric.proc.list" => {
                let target = args.get("peer").and_then(Value::as_str).unwrap_or(peer);
                let proc_dir = self.uxp_root.join("dev").join(target).join("ipc/proc");
                let mut jobs = Vec::new();
                if proc_dir.exists() {
                    for entry in fs::read_dir(&proc_dir)? {
                        let entry = entry?;
                        let name = entry.file_name().to_string_lossy().to_string();
                        let state = fs::read_to_string(entry.path())
                            .ok()
                            .map(|s| s.trim().to_string());
                        jobs.push(json!({ "id": name, "state": state }));
                    }
                }
                Ok(json!({ "peer": target, "jobs": jobs }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}
