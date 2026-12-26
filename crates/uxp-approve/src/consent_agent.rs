//! Shared data model, `uxp-agent` IPC helpers, and lightweight user-session watcher for the
//! GNOME-style graphical confirmation dialog (`uxp-consent-dialog`) across COSMIC and AgentShell.

use crate::protocol::{Lines, SOCKET_DIR, View, clean};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const MAX_CTL_LINE: u64 = 2 * 1024 * 1024;
const INTERACTIVE_AGENT_TIMEOUT: Duration = Duration::from_secs(195);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPendingConsent {
    pub id: String,
    pub peer_device_id: String,
    #[serde(default)]
    pub peer_alias: String,
    pub service: String,
    #[serde(default)]
    pub duration_secs: u64,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPendingEnrol {
    pub id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub sas: String,
    #[serde(default)]
    pub default_consent: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPendingQuickStart {
    pub session_id: String,
    #[serde(default)]
    pub joiner_device_id: String,
    #[serde(default)]
    pub joiner_device_name: String,
    #[serde(default)]
    pub sas: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentActiveJoin {
    pub sas: String,
    #[serde(default)]
    pub peer_hint: String,
    #[serde(default)]
    pub needs_confirmation: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPromptSnapshot {
    pub pending_consents: Vec<AgentPendingConsent>,
    pub pending_enrols: Vec<AgentPendingEnrol>,
    pub pending_quick_starts: Vec<AgentPendingQuickStart>,
    pub active_join: Option<AgentActiveJoin>,
}

impl AgentPromptSnapshot {
    pub fn parse_status(val: &Value, now_unix: u64) -> Self {
        let Some(res) = val.get("result") else {
            return Self::default();
        };
        fn list<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> Vec<T> {
            v.get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| T::deserialize(item).ok())
                .collect()
        }
        let mut pending_consents: Vec<AgentPendingConsent> = list(res, "pending_consents");
        pending_consents.retain(|c| c.expires_at > now_unix);
        pending_consents.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));

        let active_join = res
            .get("active_join")
            .and_then(|v| AgentActiveJoin::deserialize(v).ok())
            .filter(|j| j.needs_confirmation);

        Self {
            pending_consents,
            pending_enrols: list(res, "pending_enrols"),
            pending_quick_starts: list(res, "pending_quick_starts"),
            active_join,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pending_consents.is_empty()
            && self.pending_enrols.is_empty()
            && self.pending_quick_starts.is_empty()
            && self.active_join.is_none()
    }

    pub fn prompt_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for c in &self.pending_consents {
            keys.push(format!("c:{}:{}", c.id, c.created_at));
        }
        for e in &self.pending_enrols {
            keys.push(format!("e:{}", e.id));
        }
        for q in &self.pending_quick_starts {
            keys.push(format!("q:{}", q.session_id));
        }
        if let Some(ref j) = self.active_join {
            keys.push(format!("j:{}", j.sas));
        }
        keys
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Resolve the active user's `uxp-agent` control socket (`$UXP_AGENT_SOCKET`, session helper
/// `%t/uxp-agent.sock`, or system daemon `/run/uxp-agent/<uid>/ctl.sock`).
pub fn resolve_agent_socket() -> PathBuf {
    if let Ok(sock) = std::env::var("UXP_AGENT_SOCKET")
        && !sock.trim().is_empty()
    {
        return PathBuf::from(sock);
    }
    let uid = unsafe { libc::geteuid() };
    let sys_sock = PathBuf::from(format!("/run/uxp-agent/{uid}/ctl.sock"));
    if sys_sock.exists() {
        return sys_sock;
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.trim().is_empty()
    {
        let user_sock = PathBuf::from(dir).join("uxp-agent.sock");
        if user_sock.exists() {
            return user_sock;
        }
    }
    sys_sock
}

/// Human-friendly title, symbolic icon, and plain-language explanation for every UXP service.
pub fn describe_service_ui(service: &str) -> (&'static str, &'static str, &'static str) {
    match service.trim().trim_matches('/') {
        "ipc/way" => (
            "View your screen",
            "video-display-symbolic",
            "Streams a live view of your display while active.",
        ),
        "ipc/input" => (
            "Control keyboard & pointer",
            "input-keyboard-symbolic",
            "Allows typing and moving the pointer on this device.",
        ),
        "ipc/camera" => (
            "Use your camera",
            "camera-web-symbolic",
            "Streams video from this device's camera.",
        ),
        "ipc/audio/source" => (
            "Use your microphone",
            "audio-input-microphone-symbolic",
            "Streams audio from this device's microphone or system output.",
        ),
        "ipc/exec" => (
            "Run commands",
            "utilities-terminal-symbolic",
            "Runs sandboxed commands in your shared workspace.",
        ),
        "ipc/proc" => (
            "Manage running commands",
            "utilities-terminal-symbolic",
            "Inspects and stops remote commands started on this device.",
        ),
        "ipc/clip" => (
            "Share clipboard",
            "edit-paste-symbolic",
            "Reads and updates clipboard items across devices.",
        ),
        "ipc/notif" => (
            "Receive notifications",
            "preferences-system-notifications-symbolic",
            "Forwards desktop notifications to that device.",
        ),
        "ipc/plumb" => (
            "Open links & handoff",
            "insert-link-symbolic",
            "Opens handed-off web links and activities here.",
        ),
        "ipc/voice" => (
            "Use voice transcription",
            "audio-input-microphone-symbolic",
            "Transcribes speech locally on this device.",
        ),
        "ipc/location" => (
            "Read device location",
            "mark-location-symbolic",
            "Shares this device's current location.",
        ),
        "ipc/bt" => (
            "Use Bluetooth pairing bridge",
            "bluetooth-active-symbolic",
            "Assists nearby Bluetooth device discovery and pairing.",
        ),
        "ipc/sms" => (
            "Read & send messages",
            "mail-unread-symbolic",
            "Reads and sends SMS/text messages through this device.",
        ),
        "ipc/calls" => (
            "View phone call state",
            "call-start-symbolic",
            "Shows incoming and active phone call status.",
        ),
        _ => (
            "Access device service",
            "security-high-symbolic",
            "Grants temporary access to the requested UXP capability.",
        ),
    }
}

pub fn format_peer_display(alias: &str, device_id: &str) -> (String, String) {
    let clean_alias = clean(alias, 36);
    let short_id = clean(device_id, 10);
    if clean_alias.is_empty() {
        (short_id.clone(), short_id)
    } else {
        (clean_alias, short_id)
    }
}

pub fn format_duration_human(secs: u64) -> String {
    let days = secs / 86_400;
    if days > 1 {
        format!("{days} days")
    } else if days == 1 {
        "1 day".into()
    } else {
        let mins = (secs / 60).max(1);
        if mins >= 60 {
            format!("{} hours", mins / 60)
        } else {
            format!("{mins} minutes")
        }
    }
}

pub async fn query_agent_ctl(
    socket: &Path,
    payload: &Value,
    timeout: Duration,
) -> io::Result<Value> {
    let fut = async {
        let stream = UnixStream::connect(socket).await?;
        let (read_half, mut write_half) = stream.into_split();
        let mut req = serde_json::to_vec(payload).map_err(io::Error::other)?;
        req.push(b'\n');
        write_half.write_all(&req).await?;
        write_half.flush().await?;

        let mut line = String::new();
        let n = BufReader::new(read_half)
            .take(MAX_CTL_LINE)
            .read_line(&mut line)
            .await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "uxp-agent closed control connection",
            ));
        }
        serde_json::from_str::<Value>(line.trim()).map_err(io::Error::other)
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "uxp-agent request timed out"))?
}

pub async fn fetch_agent_prompts(socket: &Path) -> Option<AgentPromptSnapshot> {
    let val = query_agent_ctl(socket, &json!({ "cmd": "status" }), Duration::from_secs(2))
        .await
        .ok()?;
    if val.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(AgentPromptSnapshot::parse_status(&val, unix_now()))
}

pub async fn decide_agent_consent(
    socket: &Path,
    shown: &AgentPendingConsent,
    approve: bool,
) -> Result<(), String> {
    let check = query_agent_ctl(
        socket,
        &json!({ "cmd": "consent_list" }),
        Duration::from_secs(3),
    )
    .await
    .map_err(|e| e.to_string())?;
    let still_waiting = check
        .get("result")
        .and_then(|r| r.get("pending"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| AgentPendingConsent::deserialize(p).ok())
        .any(|p| {
            p.id == shown.id
                && p.peer_device_id == shown.peer_device_id
                && p.service == shown.service
                && p.created_at == shown.created_at
        });
    if !still_waiting {
        return Err("That request is no longer waiting.".into());
    }
    let cmd = if approve {
        "consent_approve"
    } else {
        "consent_deny"
    };
    let timeout = if approve {
        INTERACTIVE_AGENT_TIMEOUT
    } else {
        Duration::from_secs(5)
    };
    let reply = query_agent_ctl(socket, &json!({ "cmd": cmd, "id": shown.id }), timeout)
        .await
        .map_err(|e| e.to_string())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent rejected decision")
            .to_string())
    }
}

pub async fn decide_agent_enrol(
    socket: &Path,
    id: &str,
    approve: bool,
    consent: Option<Vec<String>>,
) -> Result<(), String> {
    let cmd = if approve {
        "approve_enrol"
    } else {
        "reject_enrol"
    };
    let mut payload = json!({ "cmd": cmd, "id": id });
    if approve && let Some(c) = consent {
        payload["consent"] = Value::from(c);
    }
    let timeout = if approve {
        INTERACTIVE_AGENT_TIMEOUT
    } else {
        Duration::from_secs(5)
    };
    let reply = query_agent_ctl(socket, &payload, timeout)
        .await
        .map_err(|e| e.to_string())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent rejected pairing decision")
            .to_string())
    }
}

pub async fn decide_agent_quick_start(
    socket: &Path,
    session_id: &str,
    approve: bool,
) -> Result<(), String> {
    let reply = query_agent_ctl(
        socket,
        &json!({
            "cmd": "quick_start_host_decide",
            "session_id": session_id,
            "approved": approve,
        }),
        Duration::from_secs(20),
    )
    .await
    .map_err(|e| e.to_string())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent rejected Quick Start decision")
            .to_string())
    }
}

pub async fn confirm_agent_join_sas(socket: &Path, sas: &str, same: bool) -> Result<(), String> {
    let payload = if same {
        json!({ "cmd": "quick_start_confirm", "sas": sas })
    } else {
        json!({ "cmd": "quick_start_cancel" })
    };
    let reply = query_agent_ctl(socket, &payload, Duration::from_secs(15))
        .await
        .map_err(|e| e.to_string())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("uxp-agent rejected code confirmation")
            .to_string())
    }
}

fn resolve_dialog_binary() -> PathBuf {
    if let Ok(bin) = std::env::var("UXP_CONSENT_DIALOG_BIN")
        && !bin.trim().is_empty()
    {
        return PathBuf::from(bin);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("uxp-consent-dialog");
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from("uxp-consent-dialog")
}

/// Headless lightweight watcher running inside the user's graphical session (both COSMIC and
/// AgentShell). Uses ~0% CPU / zero GPU windows while idle and launches `uxp-consent-dialog`
/// immediately whenever a `uxp-keyd` (`session.sock`) or `uxp-agent` (`ctl.sock`) request arrives.
pub async fn run_consent_agent() -> io::Result<()> {
    let dialog_bin = resolve_dialog_binary();
    let session_sock = PathBuf::from(format!("{SOCKET_DIR}/session.sock"));
    let mut deferred_keys: HashSet<String> = HashSet::new();

    loop {
        let agent_sock = resolve_agent_socket();
        let mut active_keys: Vec<String> = Vec::new();

        if let Some(snap) = fetch_agent_prompts(&agent_sock).await {
            active_keys.extend(snap.prompt_keys());
        }

        if let Ok(stream) = UnixStream::connect(&session_sock).await {
            let mut lines = Lines::new(BufReader::new(stream));
            if let Ok(Some(Ok(Some(view)))) =
                tokio::time::timeout(Duration::from_millis(400), lines.next::<View>())
                    .await
                    .map(Some)
            {
                for item in &view.items {
                    active_keys.push(format!("k:{}", item.id));
                }
            }
        }

        let current_set: HashSet<String> = active_keys.iter().cloned().collect();
        deferred_keys.retain(|k| current_set.contains(k));

        let should_launch = active_keys.iter().any(|k| !deferred_keys.contains(k));
        if should_launch {
            tracing::info!(bin = %dialog_bin.display(), "launching graphical consent dialog");
            match tokio::process::Command::new(&dialog_bin).status().await {
                Ok(_) => {
                    // Any prompt still present right after the user closed the window with
                    // Escape / "Not now" is deferred until a new prompt arrives.
                    let mut post_keys = HashSet::new();
                    if let Some(snap) = fetch_agent_prompts(&agent_sock).await {
                        post_keys.extend(snap.prompt_keys());
                    }
                    if let Ok(stream) = UnixStream::connect(&session_sock).await {
                        let mut lines = Lines::new(BufReader::new(stream));
                        if let Ok(Ok(Some(view))) =
                            tokio::time::timeout(Duration::from_millis(300), lines.next::<View>())
                                .await
                        {
                            for item in &view.items {
                                post_keys.insert(format!("k:{}", item.id));
                            }
                        }
                    }
                    deferred_keys = post_keys;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "failed to launch uxp-consent-dialog");
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(750)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agent_prompts_and_filters_expired_consents() {
        let sample = json!({
            "ok": true,
            "result": {
                "pending_consents": [
                    {
                        "id": "req-1",
                        "peer_device_id": "d-da4kn2j634plul3cnzcwei4zny",
                        "peer_alias": "mac",
                        "service": "ipc/way",
                        "duration_secs": 2592000,
                        "reason": "Requested from UXP Menu Bar",
                        "created_at": 100,
                        "expires_at": 500
                    },
                    {
                        "id": "req-old",
                        "peer_device_id": "d-da4kn2j634plul3cnzcwei4zny",
                        "peer_alias": "mac",
                        "service": "ipc/clip",
                        "duration_secs": 60,
                        "created_at": 10,
                        "expires_at": 90
                    }
                ],
                "pending_enrols": [
                    {
                        "id": "enrol-1",
                        "device_name": "Carlo's MacBook Pro",
                        "device_id": "d-da4kn2j634plul3cnzcwei4zny",
                        "sas": "482915",
                        "default_consent": ["ipc/clip", "ipc/notif"]
                    }
                ],
                "active_join": {
                    "sas": "913042",
                    "peer_hint": "mac",
                    "needs_confirmation": true
                }
            }
        });

        let snap = AgentPromptSnapshot::parse_status(&sample, 200);
        assert_eq!(snap.pending_consents.len(), 1);
        assert_eq!(snap.pending_consents[0].id, "req-1");
        assert_eq!(snap.pending_enrols.len(), 1);
        assert!(snap.active_join.is_some());
        assert_eq!(snap.prompt_keys().len(), 3);
    }

    #[test]
    fn describes_services_and_durations_cleanly() {
        let (title, icon, _) = describe_service_ui("ipc/way");
        assert_eq!(title, "View your screen");
        assert_eq!(icon, "video-display-symbolic");
        assert_eq!(format_duration_human(30 * 86_400), "30 days");
        assert_eq!(format_duration_human(900), "15 minutes");
    }
}
