//! `pim.*` & `comms.*` provider — personal assistant tasks (calendar, timers, calls, messages).
//!
//! - Calendar events persist locally under `~/.local/share/minos/pim/calendar.json` and mirror to
//!   `/uxp/home/pim/calendar.json` when a shared fabric tree is mounted.
//! - Timers spawn live countdown workers that emit desktop notifications (`notify-send`) and push
//!   cross-device UXP notifications via `uxp-agent.sock`.
//! - Outbound telephony/messages require explicit user confirmation (`ConsentTier::RequireConfirm`)
//!   and route via `uxp-agent.sock` to an enrolled phone peer (`uxp-android`), persisting an
//!   outbox audit record when no phone peer is online.

use crate::policy::{ConsentTier, ToolDomain, unix_now};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub struct PimCommsProvider {
    uxp_root: PathBuf,
}

impl PimCommsProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
        }
    }

    fn local_pim_dir(&self) -> PathBuf {
        if let Ok(explicit) = std::env::var("MINOS_PIM_DIR") {
            return PathBuf::from(explicit);
        }
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("minos/pim");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home).join(".local/share/minos/pim")
    }

    fn load_calendar_events(&self) -> Vec<Value> {
        let fabric_cal = self.uxp_root.join("home/pim/calendar.json");
        let local_cal = self.local_pim_dir().join("calendar.json");
        for path in [&fabric_cal, &local_cal] {
            if let Ok(raw) = fs::read_to_string(path)
                && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw)
            {
                return items;
            }
        }
        Vec::new()
    }

    fn save_calendar_events(&self, events: &[Value]) -> Result<(), ProviderError> {
        let local_dir = self.local_pim_dir();
        fs::create_dir_all(&local_dir)?;
        let payload = serde_json::to_string_pretty(events)
            .map_err(|e| ProviderError::InvalidArgs(e.to_string()))?;
        fs::write(local_dir.join("calendar.json"), &payload)?;

        let fabric_pim = self.uxp_root.join("home/pim");
        if self.uxp_root.join("home").exists() && fs::create_dir_all(&fabric_pim).is_ok() {
            let _ = fs::write(fabric_pim.join("calendar.json"), &payload);
        }
        Ok(())
    }
}

fn agent_socket_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("UXP_AGENT_SOCKET") {
        return PathBuf::from(explicit);
    }
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(rt).join("uxp-agent.sock");
    }
    PathBuf::from("/tmp/uxp-agent.sock")
}

#[cfg(unix)]
fn push_uxp_notification(title: &str, body: &str) {
    use std::os::unix::net::UnixStream;
    let Ok(mut stream) = UnixStream::connect(agent_socket_path()) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let req = json!({
        "cmd": "push_notification",
        "title": title,
        "body": body,
    });
    if let Ok(mut line) = serde_json::to_string(&req) {
        line.push('\n');
        let _ = stream.write_all(line.as_bytes());
    }
}

#[cfg(not(unix))]
fn push_uxp_notification(_title: &str, _body: &str) {}

#[cfg(unix)]
fn try_route_to_phone_peer(uxp_root: &Path, preferred_peer: &str, rel_path: &str, data: &[u8]) -> Option<String> {
    use std::os::unix::net::UnixStream;
    let mut candidates = Vec::new();
    if preferred_peer != "local" && !preferred_peer.is_empty() {
        candidates.push(preferred_peer.to_string());
    }
    if let Ok(rd) = fs::read_dir(uxp_root.join("dev")) {
        for entry in rd.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && name != "local"
                && !candidates.iter().any(|c| c == name)
            {
                candidates.push(name.to_string());
            }
        }
    }

    for target in candidates {
        if let Ok(mut stream) = UnixStream::connect(agent_socket_path()) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
            let req = json!({
                "cmd": "write",
                "peer": target,
                "path": rel_path,
                "data_b64": B64.encode(data),
            });
            if let Ok(mut line) = serde_json::to_string(&req) {
                line.push('\n');
                if stream.write_all(line.as_bytes()).is_ok() {
                    let mut reply = String::new();
                    if BufReader::new(stream).read_line(&mut reply).is_ok()
                        && let Ok(v) = serde_json::from_str::<Value>(reply.trim())
                        && v.get("ok").and_then(Value::as_bool) == Some(true)
                    {
                        return Some(target);
                    }
                }
            }
        }
    }
    None
}

#[cfg(not(unix))]
fn try_route_to_phone_peer(_uxp_root: &Path, _preferred_peer: &str, _rel_path: &str, _data: &[u8]) -> Option<String> {
    None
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
                        "range": { "type": "string", "description": "e.g. 'today', 'tomorrow', 'week', 'all'" }
                    }
                }),
            },
            ToolSpec {
                name: "pim.calendar.add".into(),
                description: "Create a calendar event or reminder in the user's UXP PIM store.".into(),
                domain: ToolDomain::Pim,
                consent_tier: ConsentTier::Immediate,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Event summary" },
                        "when": { "type": "string", "description": "Date/time description or ISO timestamp" },
                        "notes": { "type": "string" }
                    },
                    "required": ["title", "when"]
                }),
            },
            ToolSpec {
                name: "pim.timer.set".into(),
                description: "Start a live countdown timer that alerts on desktop and connected UXP peers.".into(),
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
                let events = self.load_calendar_events();
                Ok(json!({ "range": range, "count": events.len(), "events": events }))
            }
            "pim.calendar.add" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'title'".into()))?;
                let when = args
                    .get("when")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'when'".into()))?;
                let notes = args.get("notes").and_then(Value::as_str).unwrap_or("");

                let mut events = self.load_calendar_events();
                let new_ev = json!({
                    "id": format!("ev-{}", unix_now()),
                    "title": title,
                    "when": when,
                    "notes": notes,
                    "created_at": unix_now(),
                });
                events.push(new_ev.clone());
                self.save_calendar_events(&events)?;
                Ok(json!({ "status": "saved", "event": new_ev }))
            }
            "pim.timer.set" => {
                let seconds = args
                    .get("seconds")
                    .and_then(Value::as_u64)
                    .filter(|&s| s > 0)
                    .ok_or_else(|| ProviderError::InvalidArgs("seconds must be >= 1".into()))?;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Timer")
                    .to_string();

                let ctl = self.uxp_root.join("dev").join(peer).join("ipc/timers/ctl");
                let payload = json!({
                    "seconds": seconds,
                    "label": label,
                    "fires_at_unix": unix_now() + seconds,
                });
                if let Some(parent) = ctl.parent()
                    && fs::create_dir_all(parent).is_ok()
                {
                    let _ = fs::write(&ctl, payload.to_string());
                }

                // Spawn real countdown notification worker (caps wait in detached thread; notifies via desktop + UXP fabric)
                let timer_label = label.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(seconds));
                    let body = format!("{timer_label} ({seconds}s) finished.");
                    let _ = Command::new("notify-send")
                        .args(["MinOS Timer", &body])
                        .status();
                    push_uxp_notification("MinOS Timer", &body);
                });

                Ok(json!({ "peer": peer, "timer": payload, "status": "started" }))
            }
            "comms.telephony.dial" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'target'".into()))?;

                let routed_peer = try_route_to_phone_peer(
                    &self.uxp_root,
                    peer,
                    "ipc/telephony/dial",
                    format!("{target}\n").as_bytes(),
                );

                let ctl = self
                    .uxp_root
                    .join("dev")
                    .join(peer)
                    .join("ipc/telephony/dial");
                if let Some(parent) = ctl.parent()
                    && fs::create_dir_all(parent).is_ok()
                {
                    let _ = fs::write(&ctl, format!("{target}\n"));
                }

                let pim_dir = self.local_pim_dir();
                let _ = fs::create_dir_all(&pim_dir);
                let _ = fs::write(
                    pim_dir.join("last-call.json"),
                    json!({ "target": target, "routed_peer": routed_peer, "timestamp": unix_now() }).to_string(),
                );

                let status = if routed_peer.is_some() {
                    "initiated"
                } else {
                    "queued_pending_phone_peer"
                };
                Ok(json!({
                    "peer": routed_peer.unwrap_or_else(|| peer.to_string()),
                    "dialed": target,
                    "status": status
                }))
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

                let payload = json!({
                    "recipient": recipient,
                    "body": body,
                    "timestamp": unix_now(),
                });
                let bytes = serde_json::to_vec(&payload)
                    .map_err(|e| ProviderError::InvalidArgs(e.to_string()))?;

                let routed_peer =
                    try_route_to_phone_peer(&self.uxp_root, peer, "ipc/messages/outbox", &bytes);

                let ctl = self
                    .uxp_root
                    .join("dev")
                    .join(peer)
                    .join("ipc/messages/outbox");
                if let Some(parent) = ctl.parent()
                    && fs::create_dir_all(parent).is_ok()
                {
                    let _ = fs::write(&ctl, &bytes);
                }

                let pim_dir = self.local_pim_dir();
                let _ = fs::create_dir_all(&pim_dir);
                let _ = fs::write(pim_dir.join("last-message.json"), &bytes);

                let status = if routed_peer.is_some() {
                    "delivered_to_peer"
                } else {
                    "queued"
                };
                Ok(json!({
                    "peer": routed_peer.unwrap_or_else(|| peer.to_string()),
                    "sent": payload,
                    "status": status
                }))
            }
            other => Err(ProviderError::UnknownTool(other.into())),
        }
    }
}
