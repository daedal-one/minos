//! `sys.*` provider — local & remote device controls over UXP `/uxp/dev/<peer>/{sys,ipc}/*`.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

pub struct SysProvider {
    uxp_root: PathBuf,
}

impl SysProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    fn peer_path(&self, peer: &str, rel: &str) -> PathBuf {
        self.uxp_root.join("dev").join(peer).join(rel)
    }
}

impl ToolProvider for SysProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "sys.display.set_brightness".into(),
                description: "Set display brightness percentage (0..100) on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "percent": { "type": "integer", "minimum": 0, "maximum": 100 }
                    },
                    "required": ["percent"]
                }),
            },
            ToolSpec {
                name: "sys.audio.set_volume".into(),
                description: "Set audio output volume percentage (0..150) or mute state on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "percent": { "type": "integer", "minimum": 0, "maximum": 150 },
                        "muted": { "type": "boolean" }
                    }
                }),
            },
            ToolSpec {
                name: "sys.media.ctl".into(),
                description: "Control media playback (play, pause, toggle, next, prev) via /uxp/dev/<peer>/ipc/media/ctl.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "enum": ["play", "pause", "toggle", "next", "prev"] }
                    },
                    "required": ["command"]
                }),
            },
            ToolSpec {
                name: "sys.dnd.set".into(),
                description: "Enable or disable Do Not Disturb on local or a UXP peer.".into(),
                domain: ToolDomain::Sys,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "enabled": { "type": "boolean" }
                    },
                    "required": ["enabled"]
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        match tool_name {
            "sys.media.ctl" => {
                let cmd = args
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'command'".into()))?;
                if !matches!(cmd, "play" | "pause" | "toggle" | "next" | "prev") {
                    return Err(ProviderError::InvalidArgs(format!(
                        "unsupported media command '{cmd}'"
                    )));
                }
                let ctl = self.peer_path(peer, "ipc/media/ctl");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, format!("{cmd}\n"))?;
                Ok(json!({ "peer": peer, "command": cmd, "status": "ok" }))
            }
            "sys.display.set_brightness" => {
                let percent = args
                    .get("percent")
                    .and_then(Value::as_u64)
                    .filter(|&p| p <= 100)
                    .ok_or_else(|| ProviderError::InvalidArgs("percent must be 0..=100".into()))?;
                let ctl = self.peer_path(peer, "sys/display/brightness");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, format!("{percent}\n"))?;
                Ok(json!({ "peer": peer, "brightness_percent": percent, "status": "ok" }))
            }
            "sys.audio.set_volume" => {
                let percent = args.get("percent").and_then(Value::as_u64);
                let muted = args.get("muted").and_then(Value::as_bool);
                if percent.is_none() && muted.is_none() {
                    return Err(ProviderError::InvalidArgs(
                        "provide 'percent' and/or 'muted'".into(),
                    ));
                }
                let ctl = self.peer_path(peer, "sys/audio/ctl");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                let payload = json!({ "percent": percent, "muted": muted });
                fs::write(&ctl, payload.to_string())?;
                Ok(json!({ "peer": peer, "audio": payload, "status": "ok" }))
            }
            "sys.dnd.set" => {
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing boolean 'enabled'".into()))?;
                let ctl = self.peer_path(peer, "sys/dnd");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, if enabled { "1\n" } else { "0\n" })?;
                Ok(json!({ "peer": peer, "dnd": enabled, "status": "ok" }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}
