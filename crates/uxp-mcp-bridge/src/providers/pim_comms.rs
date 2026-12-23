//! `pim.*` & `comms.*` provider — personal assistant tasks (calendar, timers, calls, messages).
//!
//! - Calendar events persist locally under `~/.local/share/minos/pim/calendar.json` and mirror to
//!   `/uxp/home/pim/calendar.json` when a shared fabric tree is mounted.
//! - Timers spawn live countdown workers that emit desktop notifications (`notify-send`) and push
//!   cross-device UXP notifications via `uxp-agent.sock`.
//! - Outbound telephony/messages require explicit user confirmation (`ConsentTier::RequireConfirm`)
//!   and route via `uxp-agent.sock` to an enrolled phone peer (`uxp-android`), persisting an
//!   outbox audit record when no phone peer is online.

use crate::mcp::{MAX_LINE_BYTES, read_bounded_line, validate_peer_name};
use crate::policy::{ConsentTier, ToolDomain, unix_now};
use crate::providers::{ProviderError, ToolProvider, ToolSpec};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const MAX_TIMER_SECONDS: u64 = 86_400;
const MAX_ACTIVE_TIMERS: usize = 32;

struct ActiveTimerGuard(Arc<AtomicUsize>);

impl Drop for ActiveTimerGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_timer_slot(counter: &Arc<AtomicUsize>) -> Result<ActiveTimerGuard, ProviderError> {
    counter
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            (cur < MAX_ACTIVE_TIMERS).then_some(cur + 1)
        })
        .map_err(|_| {
            ProviderError::Unavailable(format!(
                "too many concurrent active timers (max {MAX_ACTIVE_TIMERS})"
            ))
        })?;
    Ok(ActiveTimerGuard(Arc::clone(counter)))
}

pub struct PimCommsProvider {
    uxp_root: PathBuf,
    active_timers: Arc<AtomicUsize>,
}

impl PimCommsProvider {
    pub fn new(uxp_root: impl Into<PathBuf>) -> Self {
        Self {
            uxp_root: uxp_root.into(),
            active_timers: Arc::new(AtomicUsize::new(0)),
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

fn try_route_to_phone_peer(
    authorized_peer: &str,
    rel_path: &str,
    data: &[u8],
) -> Result<Option<String>, ProviderError> {
    match write_to_peer(authorized_peer, rel_path, data) {
        Some(Ok(())) => Ok(Some(authorized_peer.to_string())),
        Some(Err(error)) => match crate::consent::explain_error(&error, authorized_peer) {
            Some(message) => Err(ProviderError::Unavailable(message)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

/// `None` when the agent gave no answer, `Some(Err)` when it refused.
#[cfg(unix)]
fn write_to_peer(authorized_peer: &str, rel_path: &str, data: &[u8]) -> Option<Result<(), String>> {
    use std::os::unix::net::UnixStream;
    if authorized_peer == "local" || validate_peer_name(authorized_peer).is_err() {
        return None;
    }

    let mut stream = UnixStream::connect(agent_socket_path()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = json!({
        "cmd": "write",
        "peer": authorized_peer,
        "path": rel_path,
        "data_b64": B64.encode(data),
    });
    let mut line = serde_json::to_string(&req).ok()?;
    line.push('\n');
    stream.write_all(line.as_bytes()).ok()?;

    let mut reply = String::new();
    let mut reader = BufReader::new(stream);
    read_bounded_line(&mut reader, &mut reply, MAX_LINE_BYTES).ok()?;
    let v: Value = serde_json::from_str(reply.trim()).ok()?;
    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Some(Ok(()));
    }
    Some(Err(v.get("error").and_then(Value::as_str).unwrap_or_default().to_string()))
}

#[cfg(not(unix))]
fn write_to_peer(_authorized_peer: &str, _rel_path: &str, _data: &[u8]) -> Option<Result<(), String>> {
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
                        "seconds": { "type": "integer", "minimum": 1, "maximum": MAX_TIMER_SECONDS },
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
        let peer = validate_peer_name(peer).map_err(ProviderError::InvalidArgs)?;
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
                    .filter(|&s| (1..=MAX_TIMER_SECONDS).contains(&s))
                    .ok_or_else(|| {
                        ProviderError::InvalidArgs(format!(
                            "seconds must be between 1 and {MAX_TIMER_SECONDS}"
                        ))
                    })?;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Timer")
                    .to_string();

                let guard = try_acquire_timer_slot(&self.active_timers)?;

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

                // Spawn real countdown notification worker (bounded by MAX_TIMER_SECONDS & MAX_ACTIVE_TIMERS)
                let timer_label = label.clone();
                std::thread::Builder::new()
                    .name("pim-timer".into())
                    .spawn(move || {
                        let _guard = guard;
                        std::thread::sleep(Duration::from_secs(seconds));
                        // Tests must not alert the developer's own desktop and devices.
                        if cfg!(test) {
                            return;
                        }
                        let body = format!("{timer_label} ({seconds}s) finished.");
                        let _ = Command::new("notify-send")
                            .args(["--", "MinOS Timer", &body])
                            .status();
                        push_uxp_notification("MinOS Timer", &body);
                    })?;

                Ok(json!({ "peer": peer, "timer": payload, "status": "started" }))
            }
            "comms.telephony.dial" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::InvalidArgs("missing 'target'".into()))?;

                let routed_peer = try_route_to_phone_peer(
                    peer,
                    "ipc/telephony/dial",
                    format!("{target}\n").as_bytes(),
                )?;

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
                    try_route_to_phone_peer(peer, "ipc/messages/outbox", &bytes)?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_peer_names() {
        let tmp = std::env::temp_dir().join(format!("minos-pim-peer-{}", std::process::id()));
        let provider = PimCommsProvider::new(&tmp);
        for bad in ["../../tmp", "a/b", "", ".."] {
            assert!(
                matches!(
                    provider.call("pim.calendar.list", bad, &json!({})),
                    Err(ProviderError::InvalidArgs(_))
                ),
                "expected '{bad}' to be rejected"
            );
            assert!(
                matches!(
                    provider.call("comms.telephony.dial", bad, &json!({ "target": "Mom" })),
                    Err(ProviderError::InvalidArgs(_))
                ),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn timer_rejects_excessive_seconds_and_bounds_concurrency() {
        let tmp = std::env::temp_dir().join(format!("minos-pim-timer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let provider = PimCommsProvider::new(&tmp);

        assert!(matches!(
            provider.call("pim.timer.set", "local", &json!({ "seconds": 0 })),
            Err(ProviderError::InvalidArgs(_))
        ));
        assert!(matches!(
            provider.call("pim.timer.set", "local", &json!({ "seconds": MAX_TIMER_SECONDS + 1 })),
            Err(ProviderError::InvalidArgs(_))
        ));

        for i in 0..MAX_ACTIVE_TIMERS {
            let res = provider.call(
                "pim.timer.set",
                "local",
                &json!({ "seconds": 1, "label": format!("t-{i}") }),
            );
            assert!(res.is_ok(), "timer {i} should succeed: {res:?}");
        }
        assert_eq!(provider.active_timers.load(Ordering::Acquire), MAX_ACTIVE_TIMERS);

        // 33rd concurrent timer must fail
        let overflow = provider.call("pim.timer.set", "local", &json!({ "seconds": 1 }));
        assert!(
            matches!(overflow, Err(ProviderError::Unavailable(_))),
            "expected > {MAX_ACTIVE_TIMERS} concurrent timers to fail, got {overflow:?}"
        );

        // Wait for the 1-second timer threads to exit and verify RAII guard decremented count
        let wait_until_idle = || {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while provider.active_timers.load(Ordering::Acquire) != 0 {
                assert!(std::time::Instant::now() < deadline, "timer slots were not released");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_until_idle();

        let after = provider.call("pim.timer.set", "local", &json!({ "seconds": 1 }));
        assert!(after.is_ok());
        wait_until_idle();

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn comms_never_routes_to_arbitrary_unauthorized_peers() {
        let tmp = std::env::temp_dir().join(format!("minos-comms-scope-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/builder/ipc/telephony")).unwrap();
        fs::create_dir_all(tmp.join("dev/phone/ipc/telephony")).unwrap();

        let provider = PimCommsProvider::new(&tmp);
        let dial_res = provider
            .call("comms.telephony.dial", "local", &json!({ "target": "Mom" }))
            .unwrap();
        assert_eq!(dial_res["peer"], json!("local"));
        assert_eq!(dial_res["status"], json!("queued_pending_phone_peer"));
        assert!(!tmp.join("dev/builder/ipc/telephony/dial").exists());
        assert!(!tmp.join("dev/phone/ipc/telephony/dial").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
