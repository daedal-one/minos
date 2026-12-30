//! Privileged `TrustedUi`-only UXP & AI Trust bridge for AgentShell (`minosd.uxp.status` and
//! `minosd.uxp.action`).
//!
//! Exposes the same live `uxp-agent.sock` + `uxp-mcp-bridge` capabilities that
//! `cosmic-applet-uxp` provides on the COSMIC panel:
//! - fabric status, Pairing Mode, nearby Wi-Fi/BLE candidates, 6-digit SAS code confirmation
//! - incoming device enrolment approvals & incoming remote consent prompts (Allow / Deny)
//! - active remote permissions & AI capability leases with instant Revoke / Panic Revoke
//! - Continuity auto-sync toggles (clipboard, notifications), Handoff URL send, and quick
//!   Shared Folder / Synced Home file-browser launch.

use crate::protocol::{INVALID_PARAMS, RpcError};
use crate::store::MinosStateStore;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use uxp_mcp_bridge::consent::{display_text, service_label};
use uxp_mcp_bridge::policy::unix_now;

const STATUS_TIMEOUT: Duration = Duration::from_millis(650);
const ACTION_TIMEOUT: Duration = Duration::from_secs(20);
/// Interactive approvals on `uxp-keyd` wait up to 180s for the user to enter their PIN on `uxp-approve`.
const INTERACTIVE_APPROVAL_TIMEOUT: Duration = Duration::from_secs(190);
const REMOTE_REQUEST_TIMEOUT: Duration = Duration::from_secs(65);
/// The agent gives the other device's owner two minutes for each service asked for.
const CONSENT_REQUEST_TIMEOUT: Duration = Duration::from_secs(250);
const MAX_AGENT_LINE_BYTES: u64 = 4 * 1024 * 1024;

pub fn default_uxp_agent_socket() -> PathBuf {
    if let Ok(sock) = std::env::var("UXP_AGENT_SOCKET")
        && !sock.trim().is_empty()
    {
        return PathBuf::from(sock);
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir).join("uxp-agent.sock");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config/uxp/uxp-agent.sock")
}

fn query_uxp_agent(
    socket_path: &Path,
    request: &Value,
    read_timeout: Duration,
) -> Result<Value, String> {
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("uxp-agent unavailable ({}): {e}", socket_path.display()))?;
    let _ = stream.set_read_timeout(Some(read_timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("write uxp-agent: {e}"))?;
    stream.flush().map_err(|e| format!("flush uxp-agent: {e}"))?;

    let mut reply = String::new();
    let mut reader = BufReader::new(stream).take(MAX_AGENT_LINE_BYTES + 1);
    let n = reader
        .read_line(&mut reply)
        .map_err(|e| format!("read uxp-agent: {e}"))?;
    if n == 0 {
        return Err("uxp-agent closed connection without response".into());
    }
    if reply.len() as u64 > MAX_AGENT_LINE_BYTES {
        return Err("uxp-agent response exceeded 4 MiB limit".into());
    }
    let parsed: Value =
        serde_json::from_str(reply.trim()).map_err(|e| format!("decode uxp-agent JSON: {e}"))?;
    if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent rejected request")
            .to_string())
    }
}

pub fn parse_uxp_agent_status(raw: &Value, now_secs: u64) -> Value {
    let device_id = raw
        .get("device_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let device_name = raw
        .get("device_name")
        .and_then(Value::as_str)
        .unwrap_or("MinOS")
        .to_string();
    let fabric_id = raw
        .get("fabric_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let share_dir = raw
        .get("share_dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let can_invite = raw
        .get("can_invite")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let auto_clip = raw
        .get("auto_sync")
        .and_then(|a| a.get("clipboard"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let auto_notif = raw
        .get("auto_sync")
        .and_then(|a| a.get("notifications"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let pairing_active = raw
        .get("pairing")
        .and_then(|p| p.get("active"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let pairing_candidates: Vec<Value> = raw
        .get("pairing")
        .and_then(|p| p.get("candidates"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let cid = c.get("device_id")?.as_str()?;
                    Some(json!({
                        "device_id": cid,
                        "device_name": display_text(c.get("device_name").and_then(Value::as_str).unwrap_or(cid), 48),
                        "medium": c.get("medium").and_then(Value::as_str).unwrap_or("lan"),
                        "can_invite": c.get("can_invite").and_then(Value::as_bool).unwrap_or(false),
                        "role": c.get("role").and_then(Value::as_str).unwrap_or("either"),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let active_join = raw.get("active_join").and_then(|j| {
        let sas = j.get("sas")?.as_str()?.trim();
        if sas.is_empty() {
            return None;
        }
        Some(json!({
            "sas": display_text(sas, 16),
            "needs_confirmation": j.get("needs_confirmation").and_then(Value::as_bool).unwrap_or(false),
        }))
    });

    let pending_enrols: Vec<Value> = raw
        .get("pending_enrols")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let id = e.get("id")?.as_str()?;
                    Some(json!({
                        "id": id,
                        "device_name": display_text(e.get("device_name").and_then(Value::as_str).unwrap_or("Device"), 48),
                        "device_id": e.get("device_id").and_then(Value::as_str).unwrap_or(""),
                        "sas": display_text(e.get("sas").and_then(Value::as_str).unwrap_or(""), 16),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let pending_consents: Vec<Value> = raw
        .get("pending_consents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let id = c.get("id")?.as_str()?;
                    let expires_at = c.get("expires_at").and_then(Value::as_u64).unwrap_or(u64::MAX);
                    if expires_at <= now_secs {
                        return None;
                    }
                    let peer_id = c.get("peer_device_id").and_then(Value::as_str).unwrap_or("");
                    let peer_alias = c
                        .get("peer_alias")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| display_text(s, 40))
                        .unwrap_or_else(|| peer_id.chars().take(10).collect());
                    let service = c.get("service").and_then(Value::as_str).unwrap_or("");
                    let reason = c
                        .get("reason")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| display_text(s, 120));
                    Some(json!({
                        "id": id,
                        "peer_device_id": peer_id,
                        "peer_label": peer_alias,
                        "service": service,
                        "service_label": service_label(service),
                        "reason": reason,
                        "created_at": c.get("created_at").and_then(Value::as_u64).unwrap_or(0),
                        "expires_at": expires_at,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let consents: Vec<Value> = raw
        .get("consents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let id = c.get("id")?.as_str()?;
                    let expires_at = c.get("expires_at").and_then(Value::as_u64).unwrap_or(u64::MAX);
                    if expires_at <= now_secs {
                        return None;
                    }
                    let peer_id = c.get("peer_device_id").and_then(Value::as_str).unwrap_or("");
                    let peer_alias = c
                        .get("peer_alias")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| display_text(s, 40))
                        .unwrap_or_else(|| peer_id.chars().take(10).collect());
                    let service = c.get("service").and_then(Value::as_str).unwrap_or("");
                    Some(json!({
                        "id": id,
                        "peer_device_id": peer_id,
                        "peer_label": peer_alias,
                        "service": service,
                        "service_label": service_label(service),
                        "expires_at": expires_at,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let peers: Vec<Value> = raw
        .get("peers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let pid = p.get("device_id")?.as_str()?;
                    let alias = p
                        .get("alias")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| display_text(s, 40))
                        .unwrap_or_else(|| pid.chars().take(12).collect());
                    let online = p.get("online").and_then(Value::as_bool).unwrap_or(false)
                        || p.get("connected").and_then(Value::as_bool).unwrap_or(false);
                    Some(json!({
                        "device_id": pid,
                        "alias": alias,
                        "online": online,
                        "rtt_ms": p.get("rtt_ms").and_then(Value::as_u64),
                        "endpoint": p.get("endpoints").and_then(|e| e.get(0)).and_then(Value::as_str),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    // Names of the devices of a fabric that this version could not take over.
    let pair_again: Vec<String> = raw
        .get("pair_again")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| display_text(name, 40))
        .collect();
    let needs_update = raw.get("needs_update").and_then(Value::as_bool) == Some(true);

    json!({
        "connected": true,
        "needs_update": needs_update,
        "pair_again": pair_again,
        "device_id": device_id,
        "device_name": device_name,
        "fabric_id": fabric_id,
        "share_dir": share_dir,
        "can_invite": can_invite,
        "auto_clip": auto_clip,
        "auto_notif": auto_notif,
        "pairing_active": pairing_active,
        "pairing_candidates": pairing_candidates,
        "active_join": active_join,
        "pending_enrols": pending_enrols,
        "pending_consents": pending_consents,
        "consents": consents,
        "peers": peers,
    })
}

pub fn uxp_status_snapshot(store: &MinosStateStore) -> Value {
    let sock = default_uxp_agent_socket();
    let now = unix_now();
    let mut snap = match query_uxp_agent(&sock, &json!({ "cmd": "status" }), STATUS_TIMEOUT) {
        Ok(raw) => parse_uxp_agent_status(&raw, now),
        Err(err) => json!({
            "connected": false,
            "error": err,
            "needs_update": false,
            "pair_again": [],
            "device_id": "",
            "device_name": "MinOS",
            "fabric_id": "",
            "share_dir": "",
            "can_invite": false,
            "auto_clip": false,
            "auto_notif": false,
            "pairing_active": false,
            "pairing_candidates": [],
            "active_join": Value::Null,
            "pending_enrols": [],
            "pending_consents": [],
            "consents": [],
            "peers": [],
        }),
    };

    let active_leases = store.current_active_leases();
    let ai_master_enabled = store.bridge_ai_master_enabled();
    if let Some(obj) = snap.as_object_mut() {
        obj.insert("ai_master_enabled".into(), json!(ai_master_enabled));
        obj.insert("active_leases".into(), json!(active_leases));
        obj.insert("hardware_trust".into(), json!(read_hardware_trust_summary()));
    }
    snap
}

pub fn uxp_execute_action(store: &MinosStateStore, params: &Value) -> Result<Value, RpcError> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing required field 'action'"))?;

    let sock = default_uxp_agent_socket();
    if action == "consent_approve" {
        let id = req_param_str(params, "id")?;
        let current = query_uxp_agent(&sock, &json!({ "cmd": "consent_list" }), STATUS_TIMEOUT)
            .map_err(agent_error)?;
        let still_waiting = current
            .get("pending")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|item| item.get("id").and_then(Value::as_str) == Some(id))
            });
        if !still_waiting {
            return Err(agent_error(
                "that access request expired or is no longer waiting".into(),
            ));
        }
    }
    if let Some((request, timeout)) = agent_request(action, params)? {
        let res = query_uxp_agent(&sock, &request, timeout).map_err(agent_error)?;
        if action == "invite" {
            let uri = res
                .get("uri")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| agent_error("uxp-agent returned no invite link".into()))?;
            let copied = copy_to_wayland_clipboard(uri);
            return Ok(json!({ "ok": true, "uri": uri, "copied": copied }));
        }
        return Ok(json!({ "ok": true, "result": res }));
    }

    match action {
        "open_folder" => {
            let target = match params.get("folder").and_then(Value::as_str).unwrap_or("shared") {
                "home" => PathBuf::from("/uxp/home"),
                "shared" => {
                    let home = std::env::var_os("HOME")
                        .ok_or_else(|| RpcError::new(-32000, "HOME is not set"))?;
                    let dir = PathBuf::from(home).join("UXP-Shared");
                    fs::create_dir_all(&dir).map_err(|e| {
                        RpcError::new(-32000, format!("create {}: {e}", dir.display()))
                    })?;
                    dir
                }
                _ => {
                    return Err(RpcError::new(
                        INVALID_PARAMS,
                        "folder must be 'shared' or 'home'",
                    ));
                }
            };
            open_folder(&target, "cosmic-files").map_err(|e| RpcError::new(-32000, e))?;
            Ok(json!({ "ok": true, "opened": target }))
        }
        "set_ai_master" => {
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "missing boolean 'enabled'"))?;
            let cur = store.set_bridge_ai_master_enabled(enabled)?;
            Ok(json!({ "ok": true, "ai_master_enabled": cur }))
        }
        "revoke_lease" => {
            let lease_id = req_param_str(params, "lease_id")?;
            let removed = store.revoke_single_lease(lease_id)?;
            Ok(json!({ "ok": true, "revoked": removed }))
        }
        "panic_revoke" => {
            let count = store.panic_revoke_all_leases()?;
            Ok(json!({ "ok": true, "revoked_leases": count }))
        }
        other => Err(RpcError::new(
            INVALID_PARAMS,
            format!("unsupported uxp action '{other}'"),
        )),
    }
}

fn req_param_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, RpcError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, format!("missing required field '{key}'")))
}

fn agent_error(message: String) -> RpcError {
    RpcError::new(-32010, message)
}

/// The `uxp-agent` command for an AgentShell action, and how long to wait for its answer.
/// `None` for the actions `minosd` carries out itself. The names and fields are `CtlRequest`'s
/// (UXP/uxp-fabric-node/crates/agent/src/ctl.rs); the agent ignores fields it does not know.
fn agent_request(action: &str, params: &Value) -> Result<Option<(Value, Duration)>, RpcError> {
    let request = match action {
        "pairing_start" => (
            json!({
                "cmd": "start_pairing",
                "role": "invite",
                "ttl_secs": 120,
                "device_name": params
                    .get("device_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty()),
            }),
            ACTION_TIMEOUT,
        ),
        "pairing_stop" => (json!({ "cmd": "stop_pairing" }), ACTION_TIMEOUT),
        "pair_peer" => (
            json!({ "cmd": "pair_peer", "device_id": req_param_str(params, "device_id")? }),
            INTERACTIVE_APPROVAL_TIMEOUT,
        ),
        "quick_start_confirm" => (
            json!({ "cmd": "quick_start_confirm", "sas": req_param_str(params, "sas")? }),
            REMOTE_REQUEST_TIMEOUT,
        ),
        "quick_start_cancel" => (json!({ "cmd": "quick_start_cancel" }), ACTION_TIMEOUT),
        "invite" => (json!({ "cmd": "invite", "ttl_secs": 600 }), ACTION_TIMEOUT),
        "join" => (
            json!({ "cmd": "join", "uri": req_param_str(params, "uri")? }),
            INTERACTIVE_APPROVAL_TIMEOUT,
        ),
        "approve_enrol" => (
            json!({
                "cmd": "approve_enrol",
                "id": req_param_str(params, "id")?,
                "consent": ["ipc/clip", "ipc/notif"],
            }),
            INTERACTIVE_APPROVAL_TIMEOUT,
        ),
        "reject_enrol" => (
            json!({ "cmd": "reject_enrol", "id": req_param_str(params, "id")? }),
            ACTION_TIMEOUT,
        ),
        "consent_approve" => (
            json!({ "cmd": "consent_approve", "id": req_param_str(params, "id")? }),
            INTERACTIVE_APPROVAL_TIMEOUT,
        ),
        "consent_deny" => (
            json!({ "cmd": "consent_deny", "id": req_param_str(params, "id")? }),
            ACTION_TIMEOUT,
        ),
        "consent_revoke" => (
            json!({ "cmd": "consent_revoke", "id": req_param_str(params, "id")? }),
            ACTION_TIMEOUT,
        ),
        "request_consent" => (
            json!({
                "cmd": "consent_request",
                "peer": req_param_str(params, "peer")?,
                "service": req_param_str(params, "service")?,
            }),
            CONSENT_REQUEST_TIMEOUT,
        ),
        "set_auto_sync" => {
            let flag = |key: &str| {
                params.get(key).and_then(Value::as_bool).ok_or_else(|| {
                    RpcError::new(INVALID_PARAMS, format!("missing boolean '{key}'"))
                })
            };
            (
                json!({
                    "cmd": "set_auto_sync",
                    "clipboard": flag("clipboard")?,
                    "notifications": flag("notifications")?,
                }),
                ACTION_TIMEOUT,
            )
        }
        "plumb_send" => {
            let field = match params.get("kind").and_then(Value::as_str).unwrap_or("url") {
                "url" => "url",
                "text" => "text",
                _ => {
                    return Err(RpcError::new(INVALID_PARAMS, "kind must be 'url' or 'text'"));
                }
            };
            let mut request = json!({ "cmd": "plumb_send", "peer": req_param_str(params, "peer")? });
            request[field] = json!(req_param_str(params, "target")?);
            (request, ACTION_TIMEOUT)
        }
        "revoke_peer" => (
            json!({ "cmd": "revoke_peer", "peer": req_param_str(params, "peer")? }),
            INTERACTIVE_APPROVAL_TIMEOUT,
        ),
        _ => return Ok(None),
    };
    Ok(Some(request))
}

/// The compositor's socket name. `minosd` usually starts before the compositor, so its own
/// environment often lacks it.
fn wayland_display() -> Option<String> {
    if let Ok(name) = std::env::var("WAYLAND_DISPLAY")
        && !name.is_empty()
    {
        return Some(name);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let mut names: Vec<String> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
        .filter(|n| UnixStream::connect(Path::new(&dir).join(n)).is_ok())
        .collect();
    names.sort();
    names.into_iter().next()
}

fn desktop_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    if let Some(display) = wayland_display() {
        cmd.env("WAYLAND_DISPLAY", display);
    }
    cmd.env_remove("MINOS_AGENT_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Show one of the user's own UXP folders. Not `launch_native_app`, which confines its target to
/// an activity's workspace because agents may choose it; here the caller names a fixed folder.
fn open_folder(dir: &Path, file_manager: &str) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} is not available", dir.display()));
    }
    let mut child = desktop_command(file_manager)
        .arg(dir)
        .spawn()
        .map_err(|e| format!("start {file_manager}: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Whether `wl-copy` took the text; it exits once it holds the selection.
fn copy_to_wayland_clipboard(text: &str) -> bool {
    let Ok(mut child) = desktop_command("wl-copy").stdin(Stdio::piped()).spawn() else {
        return false;
    };
    let written = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|status| status.success()) && written
}

fn read_hardware_trust_summary() -> Option<String> {
    for p in [
        "/run/minos/hardware-trust.json",
        "/mnt/state/persist/current/var/lib/uxp/hardware-trust.json",
    ] {
        if let Ok(raw) = fs::read_to_string(Path::new(p))
            && let Ok(v) = serde_json::from_str::<Value>(&raw)
        {
            let sb = match v
                .get("secure_boot_posture")
                .and_then(Value::as_str)
                .unwrap_or("uninitialized")
            {
                "enrolled_custom" => "Secure Boot",
                "staged_for_setup_mode" => "SB Staged",
                "generated_local_only" => "Keys Ready",
                _ => "SB Off",
            };
            let tpm = if v
                .get("tpm2_sealed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "TPM2 Sealed"
            } else {
                "TPM2 Off"
            };
            return Some(format!("{sb} · {tpm}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn parses_agent_status_and_filters_expired_consents() {
        let raw = json!({
            "device_id": "d-huhpm5z77g3igp4glgcykpxzp4",
            "device_name": "minos",
            "fabric_id": "f-abc123",
            "can_invite": true,
            "auto_sync": { "clipboard": true, "notifications": false },
            "pairing": {
                "active": true,
                "candidates": [{ "device_id": "d-phone", "device_name": "Phone", "medium": "ble" }]
            },
            "needs_update": true,
            "pair_again": ["Mac\u{202e}Book"],
            "pending_consents": [
                {
                    "id": "req-live",
                    "peer_device_id": "d-macbook",
                    "peer_alias": "MacBook Pro",
                    "service": "ipc/way",
                    "reason": "View screen",
                    "created_at": 100,
                    "expires_at": 500
                },
                {
                    "id": "req-expired",
                    "peer_device_id": "d-macbook",
                    "service": "ipc/exec",
                    "created_at": 10,
                    "expires_at": 150
                }
            ],
            "peers": [
                {
                    "device_id": "d-macbook",
                    "alias": "MacBook Pro",
                    "online": true,
                    "rtt_ms": 14
                }
            ]
        });

        let snap = parse_uxp_agent_status(&raw, 200);
        assert_eq!(snap["connected"], true);
        assert_eq!(snap["device_name"], "minos");
        assert_eq!(snap["auto_clip"], true);
        assert_eq!((&snap["needs_update"], &snap["pair_again"]), (&json!(true), &json!(["MacBook"])));
        assert_eq!(snap["pairing_active"], true);
        assert_eq!(snap["pairing_candidates"][0]["device_id"], "d-phone");
        let pending = snap["pending_consents"].as_array().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["id"], "req-live");
        assert_eq!(pending[0]["service_label"], "See the screen");
        let peers = snap["peers"].as_array().unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0]["rtt_ms"], 14);
    }

    /// Every variant of the agent's `CtlRequest`, by wire name, with its fields.
    fn agent_commands() -> Option<HashMap<String, HashSet<String>>> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../UXP/uxp-fabric-node/crates/agent/src/ctl.rs");
        let Ok(src) = fs::read_to_string(&path) else {
            eprintln!("skipped: no UXP checkout at {}", path.display());
            return None;
        };
        let start = src.find("pub enum CtlRequest {").expect("CtlRequest enum");
        let mut commands = HashMap::new();
        let mut current = String::new();
        for line in src[start..].lines().skip(1) {
            if line == "}" {
                break;
            }
            let indent = line.len() - line.trim_start().len();
            let word: String = line
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if word.is_empty() {
                continue;
            }
            if indent == 4 {
                current.clear();
                for (i, c) in word.chars().enumerate() {
                    if c.is_uppercase() && i > 0 {
                        current.push('_');
                    }
                    current.extend(c.to_lowercase());
                }
                commands.insert(current.clone(), HashSet::new());
            } else if indent == 8 && line.trim_start()[word.len()..].starts_with(':') {
                commands.get_mut(&current).unwrap().insert(word);
            }
        }
        assert!(commands.contains_key("status") && commands["plumb_send"].contains("url"));
        Some(commands)
    }

    const AGENT_ACTIONS: &[&str] = &[
        "pairing_start", "pairing_stop", "pair_peer", "quick_start_confirm", "quick_start_cancel",
        "invite", "join", "approve_enrol", "reject_enrol", "consent_approve", "consent_deny",
        "consent_revoke", "request_consent", "set_auto_sync", "plumb_send", "revoke_peer",
    ];

    #[test]
    fn every_action_is_a_command_the_agent_knows() {
        let Some(commands) = agent_commands() else { return };
        let params = json!({
            "id": "x", "peer": "p", "service": "screen", "device_id": "d", "device_name": "n",
            "sas": "123456", "uri": "uxp-enrol:x", "target": "https://example.com",
            "clipboard": true, "notifications": false,
        });
        for action in AGENT_ACTIONS {
            let (request, _) = agent_request(action, &params).unwrap().expect(action);
            let cmd = request["cmd"].as_str().unwrap();
            let fields = commands
                .get(cmd)
                .unwrap_or_else(|| panic!("{action}: uxp-agent has no command '{cmd}'"));
            for key in request.as_object().unwrap().keys().filter(|k| *k != "cmd") {
                assert!(fields.contains(key), "{action}: '{cmd}' has no field '{key}'");
            }
        }
    }

    #[test]
    fn other_uxp_clients_use_commands_the_agent_knows() {
        let Some(commands) = agent_commands() else { return };
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in [
            "nixos/patches/cosmic_settings_minos_page.rs",
            "crates/cosmic-applet-uxp/src/model.rs",
            "crates/minos-launcher/src/uxp_identity.rs",
        ] {
            let Ok(src) = fs::read_to_string(root.join(file)) else { continue };
            for rest in src.split("\"cmd\": \"").skip(1) {
                let cmd = rest.split('"').next().unwrap();
                assert!(commands.contains_key(cmd), "{file}: uxp-agent has no command '{cmd}'");
            }
        }
    }

    #[test]
    fn handoff_carries_the_link_or_text() {
        let send = |kind: &str| {
            let params = json!({ "peer": "mac", "kind": kind, "target": "https://a.example" });
            agent_request("plumb_send", &params).unwrap().unwrap().0
        };
        assert_eq!(send("url")["url"], "https://a.example");
        assert_eq!(send("text")["text"], "https://a.example");
        assert!(agent_request("plumb_send", &json!({ "peer": "mac" })).is_err());
    }

    #[test]
    fn opening_a_folder_reports_failure() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(open_folder(&tmp.path().join("missing"), "true").is_err());
        assert!(open_folder(tmp.path(), "no-such-file-manager").is_err());
        assert!(open_folder(tmp.path(), "true").is_ok());
    }
}
