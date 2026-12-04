//! `pim.*` & `comms.*` provider — personal assistant tasks (calendar, timers, calls, messages).
//!
//! Reads execute immediately; outbound communication (calls, messages) is marked
//! `ConsentTier::RequireConfirm` so `minos-launcher` prompts the user before execution.

use crate::policy::{ConsentTier, ToolDomain};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

pub struct PimCommsProvider {
    uxp_root: PathBuf,
}

impl PimCommsProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }
}

impl ToolProvider for PimCommsProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "pim.calendar.list".into(),
                description: "List upcoming calendar events from the user's UXP PIM namespace.".into(),
                domain: ToolDomain::Pim,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "range": { "type": "string", "description": "e.g. 'today', 'tomorrow', 'week'" }
                    }
                }),
            },
            ToolSpec {
                name: "pim.timer.set".into(),
                description: "Start a named countdown timer on local or a UXP peer.".into(),
                domain: ToolDomain::Pim,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "seconds": { "type": "integer", "minimum": 1 },
                        "label": { "type": "string" }
                    },
                    "required": ["seconds"]
                }),
            },
            ToolSpec {
                name: "comms.telephony.dial".into(),
                description: "Place a phone call via a UXP-enabled phone peer (e.g. uxp-android). Requires user confirmation.".into(),
                domain: ToolDomain::Comms,
                consent_tier: ConsentTier::RequireConfirm,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Contact name or E.164 phone number" }
                    },
                    "required": ["target"]
                }),
            },
            ToolSpec {
                name: "comms.messages.send".into(),
                description: "Send a text message via a UXP-enabled phone/messaging peer. Requires user confirmation.".into(),
                domain: ToolDomain::Comms,
                consent_tier: ConsentTier::RequireConfirm,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "recipient": { "type": "string" },
                        "body": { "type": "string" }
                    },
                    "required": ["recipient", "body"]
                }),
            },
        ]
    }

    fn call(&self, tool_name: &str, peer: &str, args: &Value) -> Result<Value, ProviderError> {
        match tool_name {
            "pim.calendar.list" => {
                let range = args.get("range").and_then(Value::as_str).unwrap_or("today");
                let cal_path = self.uxp_root.join("home/pim/calendar.json");
                let events: Value = fs::read_to_string(&cal_path)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_else(|| json!([]));
                Ok(json!({ "range": range, "events": events }))
            }
            "pim.timer.set" => {
                let seconds = args
                    .get("seconds")
                    .and_then(Value::as_u64)
                    .filter(|&s| s > 0)
                    .ok_or_else(|| ProviderError::InvalidArgs("seconds must be >= 1".into()))?;
                let label = args.get("label").and_then(Value::as_str).unwrap_or("Timer");
                let ctl = self.uxp_root.join("dev").join(peer).join("ipc/timers/ctl");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                let payload = json!({ "seconds": seconds, "label": label });
                fs::write(&ctl, payload.to_string())?;
                Ok(json!({ "peer": peer, "timer": payload, "status": "started" }))
            }
            "comms.telephony.dial" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'target'".into()))?;
                let ctl = self
                    .uxp_root
                    .join("dev")
                    .join(peer)
                    .join("ipc/telephony/dial");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ctl, format!("{target}\n"))?;
                Ok(json!({ "peer": peer, "dialed": target, "status": "initiated" }))
            }
            "comms.messages.send" => {
                let recipient = args
                    .get("recipient")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'recipient'".into()))?;
                let body = args
                    .get("body")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'body'".into()))?;
                let ctl = self
                    .uxp_root
                    .join("dev")
                    .join(peer)
                    .join("ipc/messages/outbox");
                if let Some(parent) = ctl.parent() {
                    fs::create_dir_all(parent)?;
                }
                let payload = json!({ "recipient": recipient, "body": body });
                fs::write(&ctl, payload.to_string())?;
                Ok(json!({ "peer": peer, "sent": payload, "status": "queued" }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}
