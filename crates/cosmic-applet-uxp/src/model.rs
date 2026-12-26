//! Panel pill + 4-section popup state model for `cosmic-applet-uxp`.
//!
//! Stays in live sync with `uxp-mcp-bridge` over its Unix control socket and reads
//! fabric peer/OS state from `/uxp`.

use minos_launcher::uxp_identity::{
    BleNudgeItem, JoinCode, PairingCandidate, PairingStatus, PendingQuickStartItem,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uxp_mcp_bridge::consent::{display_text, explain_error, service_label};
use uxp_mcp_bridge::control::{ControlRequest, ControlResponse, ControlTransport};
use uxp_mcp_bridge::policy::{CapabilityLease, unix_now};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FabricHealth {
    Connected { peers: usize },
    Degraded { peers: usize },
    Offline,
}

/// Top-bar pill summary (always minimal, at-a-glance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PillSummary {
    pub health: FabricHealth,
    pub active_lease_count: usize,
    pub ai_master_enabled: bool,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FabricPeerInfo {
    pub name: String,
    pub battery: Option<String>,
    pub activity: Option<String>,
    pub is_default_compute: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuestShareKind {
    DropBox,
    ReadOnlyFolder { rid: String },
}

#[derive(Debug, Default)]
struct ChildReaper(Arc<Mutex<Option<std::process::Child>>>);

impl Drop for ChildReaper {
    fn drop(&mut self) {
        terminate_guest_child(&self.0);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestInvitation {
    pub token_id: String,
    pub kind: GuestShareKind,
    pub oob_uri: String,
    pub expires_at_unix: u64,
    #[serde(skip, default)]
    pub child: Arc<Mutex<Option<std::process::Child>>>,
    #[serde(skip, default)]
    child_reaper: Arc<ChildReaper>,
    #[serde(default)]
    pub share_dir: Option<String>,
}

impl PartialEq for GuestInvitation {
    fn eq(&self, other: &Self) -> bool {
        self.token_id == other.token_id
            && self.kind == other.kind
            && self.oob_uri == other.oob_uri
            && self.expires_at_unix == other.expires_at_unix
            && self.share_dir == other.share_dir
    }
}

impl Eq for GuestInvitation {}

impl GuestInvitation {
    pub fn with_child(
        token_id: String,
        kind: GuestShareKind,
        oob_uri: String,
        expires_at_unix: u64,
        child: Arc<Mutex<Option<std::process::Child>>>,
        share_dir: Option<String>,
    ) -> Self {
        let child_reaper = Arc::new(ChildReaper(Arc::clone(&child)));
        Self {
            token_id,
            kind,
            oob_uri,
            expires_at_unix,
            child,
            child_reaper,
            share_dir,
        }
    }

    pub fn is_live(&self) -> bool {
        self.child.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub(crate) fn terminate_child(&self) {
        terminate_guest_child(&self.child_reaper.0);
    }
}

#[derive(Debug, Clone)]
pub struct RefreshSnapshot {
    pub control_status: Option<(bool, Vec<CapabilityLease>)>,
    pub peers: Vec<FabricPeerInfo>,
    pub current_os_generation: Option<u64>,
    pub pending_os_generation: Option<u64>,
    pub staged_os_generation: Option<u64>,
    pub hardware_trust_line: Option<String>,
    pub agent: Option<AgentView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEnrolNotice {
    pub id: String,
    pub device_name: String,
    pub device_id: String,
    pub sas: String,
    /// What approving shares unless the user unchecks it; absent from older agents.
    #[serde(default)]
    pub default_consent: Option<Vec<String>>,
}

/// A paired device waiting to be allowed a sensitive service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingConsent {
    pub id: String,
    pub peer_device_id: String,
    #[serde(default)]
    pub peer_alias: String,
    pub service: String,
    #[serde(default)]
    pub duration_secs: u64,
    /// Text chosen by the requesting device: never show it without [`reason_line`].
    ///
    /// [`reason_line`]: PendingConsent::reason_line
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    pub expires_at: u64,
}

impl PendingConsent {
    pub fn device(&self) -> String {
        device_label(&self.peer_alias, &self.peer_device_id)
    }

    pub fn title(&self) -> String {
        let days = self.duration_secs / 86_400;
        let how_long = match days {
            0 => String::new(),
            1 => " for 1 day".into(),
            n => format!(" for {n} days"),
        };
        format!(
            "{} asks to: {}{how_long}",
            self.device(),
            service_label(&self.service)
        )
    }

    pub fn reason_line(&self) -> Option<String> {
        let reason = display_text(self.reason.as_deref()?, 200);
        (!reason.is_empty()).then(|| format!("Message from that device: “{reason}”"))
    }

    /// Request ids restart with the agent, so they alone do not identify a request.
    fn same_request(&self, other: &Self) -> bool {
        self.id == other.id
            && self.peer_device_id == other.peer_device_id
            && self.service == other.service
            && self.created_at == other.created_at
    }
}

/// Something a paired device is currently allowed to use here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantedConsent {
    pub id: String,
    pub peer_device_id: String,
    #[serde(default)]
    pub peer_alias: Option<String>,
    pub service: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPeer {
    pub device_id: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub rtt_ms: Option<u64>,
}

/// The parts of `uxp-agent`'s `status` that the applet shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentView {
    pub can_invite: bool,
    pub pending_enrols: Vec<PendingEnrolNotice>,
    pub pending_quick_starts: Vec<PendingQuickStartItem>,
    pub pending_consents: Vec<PendingConsent>,
    pub consents: Vec<GrantedConsent>,
    pub peers: Vec<AgentPeer>,
    pub pairing: Option<PairingStatus>,
    pub active_join: Option<JoinCode>,
    pub ble_nudge: Option<BleNudgeItem>,
}

impl AgentView {
    pub fn parse(result: &serde_json::Value) -> Self {
        // Entry by entry: one malformed item must not hide the others.
        fn list<T: serde::de::DeserializeOwned>(v: &serde_json::Value, key: &str) -> Vec<T> {
            v.get(key)
                .and_then(|a| a.as_array())
                .into_iter()
                .flatten()
                .filter_map(|item| T::deserialize(item).ok())
                .collect()
        }
        Self {
            can_invite: result
                .get("can_invite")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            pending_enrols: list(result, "pending_enrols"),
            pending_quick_starts: list(result, "pending_quick_starts"),
            pending_consents: list(result, "pending_consents"),
            consents: list(result, "consents"),
            peers: list(result, "peers"),
            pairing: result
                .get("pairing")
                .and_then(|p| PairingStatus::deserialize(p).ok()),
            active_join: result
                .get("active_join")
                .and_then(|a| JoinCode::deserialize(a).ok()),
            ble_nudge: result
                .get("ble_nudge")
                .and_then(|n| BleNudgeItem::deserialize(n).ok()),
        }
    }
}

/// Aliases are chosen by the other device, so the id is shown beside them.
pub fn device_label(alias: &str, device_id: &str) -> String {
    let id = display_text(device_id, 8);
    match display_text(alias, 40) {
        name if name.is_empty() => id,
        name => format!("{name} ({})", id.trim_end_matches('…')),
    }
}

/// A press this soon after the cards moved was probably aimed at what was there before.
const SETTLE: Duration = Duration::from_millis(800);

/// Services the applet can ask another device for, by the names `consent_request` accepts.
pub const REQUESTABLE: &[(&str, &str)] = &[
    ("clipboard", "Clipboard"),
    ("notifications", "Notifications"),
    ("handoff", "Handoff"),
    ("screen", "Screen"),
    ("input", "Keyboard & pointer"),
    ("camera", "Camera"),
    ("microphone", "Microphone"),
    ("voice", "Voice"),
    ("exec", "Commands"),
    ("sms", "Messages"),
    ("calls", "Calls"),
    ("location", "Location"),
    ("bluetooth", "Bluetooth"),
];

/// The agent waits about 120 s for the owner, once per service (`exec` is two).
#[cfg(unix)]
const CONSENT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(260);

/// Ask `peer`'s owner for `service`. Blocks while they decide; never call it on the UI thread.
#[cfg(unix)]
pub fn request_consent(
    socket_path: &Path,
    peer_id: &str,
    peer_name: &str,
    service: &str,
) -> String {
    let request = serde_json::json!({
        "cmd": "consent_request",
        "peer": peer_id,
        "service": service,
        "reason": "Requested from the MinOS panel",
    });
    let reply = std::os::unix::net::UnixStream::connect(socket_path)
        .and_then(|s| query_agent_stream(s, &request, CONSENT_REQUEST_TIMEOUT));
    request_outcome(reply, peer_name)
}

#[cfg(not(unix))]
pub fn request_consent(_: &Path, _: &str, _: &str, _: &str) -> String {
    "Access requests need Unix sockets".into()
}

fn request_outcome(reply: std::io::Result<serde_json::Value>, peer_name: &str) -> String {
    let name = display_text(peer_name, 40);
    match reply {
        Ok(v) if v.get("ok").and_then(|ok| ok.as_bool()) == Some(true) => {
            format!("{name} allowed access")
        }
        Ok(v) => {
            let error = v.get("error").and_then(|e| e.as_str()).unwrap_or("refused");
            if error.contains("consent-denied") {
                format!("{name} declined or did not answer")
            } else {
                explain_error(error, &name)
                    .unwrap_or_else(|| format!("{name}: {}", display_text(error, 160)))
            }
        }
        Err(e) => format!("Request to {name} failed: {e}"),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppletModel {
    pub ai_master_enabled: bool,
    pub active_leases: Vec<CapabilityLease>,
    pub peers: Vec<FabricPeerInfo>,
    pub default_compute_peer: String,
    pub guest_invitations: Vec<GuestInvitation>,
    #[serde(default)]
    pub pending_enrols: Vec<PendingEnrolNotice>,
    #[serde(default)]
    pub pending_quick_starts: Vec<PendingQuickStartItem>,
    #[serde(default)]
    pub pending_consents: Vec<PendingConsent>,
    #[serde(default)]
    pub consents: Vec<GrantedConsent>,
    #[serde(default)]
    pub agent_peers: Vec<AgentPeer>,
    #[serde(default)]
    pub can_invite: bool,
    #[serde(default)]
    pub pairing_active: bool,
    #[serde(default)]
    pub pairing_expires_at: Option<u64>,
    #[serde(default)]
    pub pairing_candidates: Vec<PairingCandidate>,
    #[serde(skip)]
    pub active_join: Option<JoinCode>,
    #[serde(skip)]
    pub ble_nudge: Option<BleNudgeItem>,
    /// `(enrol id, service)` the user unchecked before approving that pairing.
    #[serde(skip)]
    enrol_unchecked: HashSet<(String, String)>,
    /// Requests already notified, by id and creation time.
    #[serde(skip)]
    announced: HashMap<(String, u64), u64>,
    /// When the request cards last appeared, left or moved.
    #[serde(skip)]
    requests_changed: Option<Instant>,
    pub current_os_generation: Option<u64>,
    pub pending_os_generation: Option<u64>,
    #[serde(default)]
    pub staged_os_generation: Option<u64>,
    #[serde(default)]
    pub os_update_note: Option<String>,
    #[serde(default)]
    pub hardware_trust_line: Option<String>,
    guest_seq: u64,
}

impl AppletModel {
    pub fn new() -> Self {
        Self {
            ai_master_enabled: true,
            can_invite: true,
            default_compute_peer: "local".into(),
            ..Default::default()
        }
    }

    /// Compute the compact top-bar pill representation.
    pub fn pill(&self) -> PillSummary {
        let health = if self.peers.is_empty() {
            FabricHealth::Offline
        } else {
            FabricHealth::Connected {
                peers: self.peers.len(),
            }
        };
        let active_lease_count = self.active_leases.len();
        let peer_part = match health {
            FabricHealth::Connected { peers } => format!("● {peers}"),
            FabricHealth::Degraded { peers } => format!("◐ {peers}"),
            FabricHealth::Offline => "○".into(),
        };
        let base = if !self.ai_master_enabled {
            format!("{peer_part} · AI off")
        } else if active_lease_count > 0 {
            format!("{peer_part} · ⚡{active_lease_count}")
        } else {
            peer_part
        };
        let label = if self.attention_count() > 0 {
            format!("{base} · 🔐{}", self.attention_count())
        } else {
            base
        };

        PillSummary {
            health,
            active_lease_count,
            ai_master_enabled: self.ai_master_enabled,
            label,
        }
    }

    /// Pairings and access requests waiting for the user.
    pub fn attention_count(&self) -> usize {
        self.pending_enrols.len()
            + self.pending_quick_starts.len()
            + self.pending_consents.len()
            + usize::from(
                self.active_join
                    .as_ref()
                    .is_some_and(|j| j.needs_confirmation),
            )
    }

    pub fn apply_agent_view(&mut self, view: AgentView, now: u64) {
        let shown = self.request_keys();
        self.can_invite = view.can_invite;
        self.pending_enrols = view.pending_enrols;
        self.pending_quick_starts = view.pending_quick_starts;
        self.pending_consents = view.pending_consents;
        self.consents = view.consents;
        self.agent_peers = view.peers;
        if let Some(p) = view.pairing {
            self.pairing_active = p.active;
            self.pairing_expires_at = p.expires_at;
            self.pairing_candidates = if p.active { p.candidates } else { Vec::new() };
        } else {
            self.pairing_active = false;
            self.pairing_expires_at = None;
            self.pairing_candidates.clear();
        }
        self.active_join = view.active_join;
        self.ble_nudge = view.ble_nudge;
        self.enrol_unchecked
            .retain(|(id, _)| self.pending_enrols.iter().any(|e| &e.id == id));
        self.prune_expired_consents(now);
        self.note_request_change(&shown);
    }

    fn request_keys(&self) -> Vec<(String, u64)> {
        self.pending_consents
            .iter()
            .map(|c| (c.id.clone(), c.created_at))
            .collect()
    }

    fn note_request_change(&mut self, before: &[(String, u64)]) {
        if self.request_keys() != before {
            self.requests_changed = Some(Instant::now());
        }
    }

    /// Whether an Allow pressed at `at` can be trusted to mean the card under it.
    pub fn requests_settled(&self, at: Instant) -> bool {
        self.requests_changed
            .is_none_or(|changed| at.saturating_duration_since(changed) >= SETTLE)
    }

    /// Drop lapsed requests and grants, also while the agent cannot be reached.
    pub fn prune_expired_consents(&mut self, now: u64) {
        let shown = self.request_keys();
        self.pending_consents.retain(|c| c.expires_at > now);
        // Oldest first, so a new arrival never moves the buttons above it.
        self.pending_consents
            .sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        self.consents.retain(|c| c.expires_at > now);
        self.announced.retain(|_, expires_at| *expires_at > now);
        self.note_request_change(&shown);
    }

    /// Requests that have not been notified yet; each is returned once.
    pub fn take_unannounced(&mut self) -> Vec<PendingConsent> {
        self.pending_consents
            .iter()
            .filter(|c| {
                self.announced
                    .insert((c.id.clone(), c.created_at), c.expires_at)
                    .is_none()
            })
            .cloned()
            .collect()
    }

    pub fn enrol_shares(&self, enrol_id: &str, service: &str) -> bool {
        !self
            .enrol_unchecked
            .contains(&(enrol_id.to_string(), service.to_string()))
    }

    pub fn set_enrol_share(&mut self, enrol_id: &str, service: &str, share: bool) {
        let key = (enrol_id.to_string(), service.to_string());
        if share {
            self.enrol_unchecked.remove(&key);
        } else {
            self.enrol_unchecked.insert(key);
        }
    }

    /// Exactly what was shown and left checked; `None` if the agent did not say.
    fn enrol_consent(&self, id: &str) -> Option<Vec<String>> {
        let enrol = self.pending_enrols.iter().find(|e| e.id == id)?;
        let offered = enrol.default_consent.as_ref()?;
        Some(
            offered
                .iter()
                .filter(|s| self.enrol_shares(id, s))
                .cloned()
                .collect(),
        )
    }

    /// Sync active leases & master toggle from `uxp-mcp-bridge`, plus peers & OS gen from `/uxp`.
    pub fn refresh<C: ControlTransport>(
        &mut self,
        control: &C,
        uxp_root: &Path,
    ) -> std::io::Result<()> {
        let control_err = match control.status() {
            Ok(status) => {
                self.ai_master_enabled = status.ai_master_enabled;
                self.active_leases = status.active_leases;
                None
            }
            Err(e) => Some(e),
        };
        self.refresh_peers(uxp_root);
        self.refresh_os_generations(uxp_root);
        self.refresh_hardware_trust();
        self.refresh_agent_default();
        match control_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Collect a fresh state snapshot off the UI thread so periodic polling never blocks.
    pub fn collect_refresh_snapshot<C: ControlTransport>(
        control: &C,
        uxp_root: &Path,
        default_compute_peer: String,
    ) -> RefreshSnapshot {
        let control_status = control
            .status()
            .ok()
            .map(|s| (s.ai_master_enabled, s.active_leases));

        let mut tmp = Self {
            default_compute_peer,
            ..Self::new()
        };
        tmp.refresh_peers(uxp_root);
        tmp.refresh_os_generations(uxp_root);
        tmp.refresh_hardware_trust();
        let agent = fetch_agent_view_default();

        RefreshSnapshot {
            control_status,
            peers: tmp.peers,
            current_os_generation: tmp.current_os_generation,
            pending_os_generation: tmp.pending_os_generation,
            staged_os_generation: tmp.staged_os_generation,
            hardware_trust_line: tmp.hardware_trust_line,
            agent,
        }
    }

    /// Apply a background-collected snapshot onto the live model without clobbering guest shares.
    pub fn apply_refresh_snapshot(&mut self, snap: RefreshSnapshot) {
        if let Some((ai_master_enabled, active_leases)) = snap.control_status {
            self.ai_master_enabled = ai_master_enabled;
            self.active_leases = active_leases;
        }
        self.peers = snap.peers;
        for p in &mut self.peers {
            p.is_default_compute = p.name == self.default_compute_peer;
        }
        self.current_os_generation = snap.current_os_generation;
        self.pending_os_generation = snap.pending_os_generation;
        self.staged_os_generation = snap.staged_os_generation;
        if snap.hardware_trust_line.is_some() {
            self.hardware_trust_line = snap.hardware_trust_line;
        }
        match snap.agent {
            Some(view) => self.apply_agent_view(view, unix_now()),
            None => self.prune_expired_consents(unix_now()),
        }
        self.prune_expired_guest_shares();
    }

    pub fn prune_expired_guest_shares(&mut self) {
        let now = unix_now();
        self.guest_invitations.retain(|g| {
            if g.expires_at_unix <= now {
                g.terminate_child();
                false
            } else {
                true
            }
        });
    }

    fn refresh_hardware_trust(&mut self) {
        for cand in [
            Path::new("/run/minos/hardware-trust.json"),
            Path::new("/mnt/state/persist/current/var/lib/uxp/hardware-trust.json"),
        ] {
            if let Ok(raw) = fs::read_to_string(cand)
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
            {
                let sb = match v
                    .get("secure_boot_posture")
                    .and_then(|s| s.as_str())
                    .unwrap_or("uninitialized")
                {
                    "enrolled_custom" => "SB Enrolled",
                    "staged_for_setup_mode" => "SB Staged",
                    "generated_local_only" => "SB Local",
                    _ => "SB Off",
                };
                let tpm = if v
                    .get("tpm2_sealed")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false)
                {
                    "TPM2"
                } else {
                    "Passphrase"
                };
                let vault = if v
                    .get("recovery_key_escrowed")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false)
                {
                    "Vault Escrowed"
                } else if v
                    .get("has_recovery_key")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false)
                {
                    "Vault Local"
                } else {
                    "No Recovery Key"
                };
                self.hardware_trust_line = Some(format!("{sb} · {tpm} · {vault}"));
                return;
            }
        }
    }

    /// Poll `uxp-agent`'s local Unix socket for pairings, access requests and grants.
    #[cfg(unix)]
    pub fn refresh_agent_default(&mut self) {
        self.refresh_agent(&default_agent_sock());
    }

    #[cfg(not(unix))]
    pub fn refresh_agent_default(&mut self) {}

    #[cfg(unix)]
    pub fn refresh_agent(&mut self, socket_path: &Path) {
        if let Some(view) = fetch_agent_view(socket_path) {
            self.apply_agent_view(view, unix_now());
        }
    }

    #[cfg(unix)]
    pub fn enrol_consent_for(&self, id: &str) -> Option<Vec<String>> {
        self.enrol_consent(id)
    }

    /// Approve or reject a pending enrolment via `uxp-agent`'s Unix socket after verifying SAS.
    #[cfg(unix)]
    pub fn decide_enrol(&mut self, socket_path: &Path, id: &str, approve: bool) -> std::io::Result<()> {
        let consent = if approve { self.enrol_consent(id) } else { None };
        let stream = std::os::unix::net::UnixStream::connect(socket_path)?;
        decide_enrol_stream_with_consent(stream, id, approve, consent)?;
        self.pending_enrols.retain(|p| p.id != id);
        Ok(())
    }

    #[cfg(unix)]
    #[allow(dead_code)]
    fn decide_enrol_on_stream(
        &mut self,
        stream: std::os::unix::net::UnixStream,
        id: &str,
        approve: bool,
    ) -> std::io::Result<()> {
        let consent = if approve { self.enrol_consent(id) } else { None };
        decide_enrol_stream_with_consent(stream, id, approve, consent)?;
        self.pending_enrols.retain(|p| p.id != id);
        Ok(())
    }

    /// Answer an access request. Only the applet's buttons call this.
    #[cfg(unix)]
    pub fn decide_consent(
        &mut self,
        socket_path: &Path,
        shown: &PendingConsent,
        approve: bool,
    ) -> std::io::Result<()> {
        let before = self.request_keys();
        self.pending_consents.retain(|c| !c.same_request(shown));
        self.note_request_change(&before);
        decide_consent_blocking(socket_path, shown, approve)
    }

    #[cfg(unix)]
    pub fn revoke_consent(&mut self, socket_path: &Path, id: &str) -> std::io::Result<()> {
        let v = query_agent_socket(
            socket_path,
            &serde_json::json!({ "cmd": "consent_revoke", "id": id }),
        )?;
        require_ok(&v, "uxp-agent could not revoke access")?;
        self.consents.retain(|c| c.id != id);
        Ok(())
    }

    /// Middle-click on top-bar pill: panic revoke all active agent leases immediately.
    pub fn panic_revoke_all<C: ControlTransport>(&mut self, control: &C) -> std::io::Result<usize> {
        match control.send(&ControlRequest::PanicRevokeAll)? {
            ControlResponse::RevokedCount { count } => {
                self.active_leases.clear();
                Ok(count)
            }
            other => Err(std::io::Error::other(format!(
                "unexpected response: {other:?}"
            ))),
        }
    }

    pub fn revoke_lease<C: ControlTransport>(
        &mut self,
        control: &C,
        lease_id: &str,
    ) -> std::io::Result<bool> {
        match control.send(&ControlRequest::RevokeLease {
            lease_id: lease_id.into(),
        })? {
            ControlResponse::RevokedCount { count } => {
                self.active_leases.retain(|l| l.lease_id != lease_id);
                Ok(count > 0)
            }
            other => Err(std::io::Error::other(format!(
                "unexpected response: {other:?}"
            ))),
        }
    }

    pub fn set_master_enabled<C: ControlTransport>(
        &mut self,
        control: &C,
        enabled: bool,
    ) -> std::io::Result<()> {
        control.send(&ControlRequest::SetMasterEnabled { enabled })?;
        self.ai_master_enabled = enabled;
        Ok(())
    }

    pub fn set_default_compute_peer(&mut self, peer: impl Into<String>) {
        self.default_compute_peer = peer.into();
        for p in &mut self.peers {
            p.is_default_compute = p.name == self.default_compute_peer;
        }
    }

    /// Section 3: Create a time-boxed Profile-U guest drop-box or read-only folder invitation.
    /// Spawns a live `uxp-guest-gateway` QUIC server when present in `PATH` (falling back to a
    /// synthetic URI in headless unit tests).
    pub fn create_guest_share(&mut self, kind: GuestShareKind, ttl_secs: u64) -> GuestInvitation {
        self.guest_seq += 1;
        let token_id = format!("guest-{}", self.guest_seq);
        let share_dir = resolve_guest_share_dir(&kind);

        let (oob_uri, child) = match try_spawn_live_guest_gateway(&kind, &share_dir, ttl_secs) {
            Some((live_uri, child)) => {
                copy_to_wayland_clipboard(&live_uri);
                (live_uri, child)
            }
            None => {
                let fallback = match &kind {
                    GuestShareKind::DropBox => format!("uxp://guest/{token_id}/share.drop"),
                    GuestShareKind::ReadOnlyFolder { rid } => {
                        format!("uxp://guest/{token_id}/share.fs?rid={rid}")
                    }
                };
                (fallback, Arc::new(Mutex::new(None)))
            }
        };

        let inv = GuestInvitation::with_child(
            token_id,
            kind,
            oob_uri,
            unix_now() + ttl_secs,
            child,
            Some(share_dir.to_string_lossy().into_owned()),
        );
        self.guest_invitations.push(inv.clone());
        inv
    }

    pub fn revoke_guest_share(&mut self, token_id: &str) -> bool {
        let mut removed = false;
        self.guest_invitations.retain(|g| {
            if g.token_id == token_id {
                g.terminate_child();
                removed = true;
                false
            } else {
                true
            }
        });
        removed
    }

    /// Trigger background OTA update check & atomic staging (`minos-updater`).
    pub fn trigger_os_update_pull(&mut self) -> Result<String, String> {
        use std::process::Command;
        if let Ok(st) = Command::new("systemctl")
            .args(["start", "minos-updater.service"])
            .status()
            && st.success()
        {
            let msg = "OTA update check & staging finished.".to_string();
            self.os_update_note = Some(msg.clone());
            return Ok(msg);
        }
        match Command::new("minos-updater").arg("pull").output() {
            Ok(out) if out.status.success() => {
                let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let summary = if txt.is_empty() {
                    "System is up to date.".into()
                } else {
                    txt
                };
                self.os_update_note = Some(summary.clone());
                Ok(summary)
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                self.os_update_note = Some(format!("Update check error: {err}"));
                Err(err)
            }
            Err(e) => {
                let msg = format!("minos-updater unavailable: {e}");
                self.os_update_note = Some(msg.clone());
                Err(msg)
            }
        }
    }

    fn refresh_peers(&mut self, uxp_root: &Path) {
        let dev_dir = uxp_root.join("dev");
        let mut peers = Vec::new();
        if let Ok(entries) = fs::read_dir(&dev_dir) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    && let Some(name) = entry.file_name().to_str()
                {
                    let sys = entry.path().join("sys");
                    let battery = fs::read_to_string(sys.join("battery"))
                        .ok()
                        .map(|s| format_battery_summary(&s))
                        .filter(|s| !s.is_empty());
                    let activity = fs::read_to_string(sys.join("activity"))
                        .ok()
                        .map(|s| s.trim().to_string());
                    peers.push(FabricPeerInfo {
                        is_default_compute: name == self.default_compute_peer,
                        name: name.to_string(),
                        battery,
                        activity,
                    });
                }
            }
        }
        peers.sort_by(|a, b| a.name.cmp(&b.name));
        self.peers = peers;
    }

    fn refresh_os_generations(&mut self, uxp_root: &Path) {
        // Prune expired guest shares automatically on refresh
        self.prune_expired_guest_shares();

        // 1. Live bare-metal / OTA status snapshot (`/run/minos/update-status.json` or `/mnt/state/...`)
        for status_cand in [
            Path::new("/run/minos/update-status.json"),
            Path::new("/mnt/state/cache/uxp/db/update-status.json"),
        ] {
            if let Ok(raw) = fs::read_to_string(status_cand)
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
            {
                let cur = v.get("current_generation").and_then(|x| x.as_u64());
                let staged = v.get("staged_generation").and_then(|x| x.as_u64());
                let avail = v.get("available_generation").and_then(|x| x.as_u64());
                if cur.is_some() || staged.is_some() || avail.is_some() {
                    self.current_os_generation = cur.or_else(read_cmdline_minos_gen);
                    self.staged_os_generation = staged;
                    self.pending_os_generation = staged.or(avail);
                    return;
                }
            }
        }

        // 2. Fallback to `/proc/cmdline` (`minos.gen=<N>`) when booted on bare-metal before first update check
        if let Some(booted_gen) = read_cmdline_minos_gen() {
            self.current_os_generation = Some(booted_gen);
        } else {
            let cur: PathBuf = uxp_root.join("dev/local/sys/os_generation");
            self.current_os_generation = fs::read_to_string(cur)
                .ok()
                .and_then(|s| s.trim().parse().ok());
        }

        let latest: PathBuf = uxp_root.join("dev/builder/fs/os/current");
        let builder_gen = fs::read_to_string(latest)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        self.pending_os_generation = match (self.current_os_generation, builder_gen) {
            (Some(c), Some(b)) if b > c => Some(b),
            _ => None,
        };
    }
}

fn read_cmdline_minos_gen() -> Option<u64> {
    let raw = fs::read_to_string("/proc/cmdline").ok()?;
    for tok in raw.split_whitespace() {
        if let Some(val) = tok.strip_prefix("minos.gen=") {
            return val.parse::<u64>().ok();
        }
    }
    None
}

fn resolve_guest_share_dir(kind: &GuestShareKind) -> PathBuf {
    match kind {
        GuestShareKind::DropBox => {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            let dir = PathBuf::from(home).join("Public/MinOS-DropBox");
            let _ = fs::create_dir_all(&dir);
            dir
        }
        GuestShareKind::ReadOnlyFolder { rid } => {
            let candidate = PathBuf::from(rid);
            if candidate.exists() {
                candidate
            } else {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                let dir = PathBuf::from(home).join("Public");
                let _ = fs::create_dir_all(&dir);
                dir
            }
        }
    }
}

fn pick_guest_udp_port() -> u16 {
    for port in 7446u16..=7465 {
        if std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok() {
            return port;
        }
    }
    0
}

pub fn default_agent_sock() -> PathBuf {
    if let Ok(sock) = std::env::var("UXP_AGENT_SOCKET")
        && !sock.is_empty()
    {
        return PathBuf::from(sock);
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("uxp-agent.sock");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config/uxp/uxp-agent.sock")
}

#[cfg(unix)]
const AGENT_SOCKET_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);
/// Interactive approvals on `uxp-keyd` wait up to 180s for the user to enter their PIN on `uxp-approve`.
#[cfg(unix)]
const INTERACTIVE_DECISION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(190);
#[cfg(unix)]
const MAX_AGENT_LINE_BYTES: u64 = 4 * 1024 * 1024;

#[cfg(unix)]
pub fn decide_enrol_blocking(
    socket_path: &Path,
    id: &str,
    approve: bool,
    consent: Option<Vec<String>>,
) -> std::io::Result<()> {
    let stream = std::os::unix::net::UnixStream::connect(socket_path)?;
    decide_enrol_stream_with_consent(stream, id, approve, consent)
}

#[cfg(unix)]
fn decide_enrol_stream_with_consent(
    stream: std::os::unix::net::UnixStream,
    id: &str,
    approve: bool,
    consent: Option<Vec<String>>,
) -> std::io::Result<()> {
    let cmd = if approve { "approve_enrol" } else { "reject_enrol" };
    let mut request = serde_json::json!({ "cmd": cmd, "id": id });
    if approve && let Some(c) = consent {
        request["consent"] = c.into();
    }
    let timeout = if approve {
        INTERACTIVE_DECISION_TIMEOUT
    } else {
        Duration::from_secs(5)
    };
    let v = query_agent_stream(stream, &request, timeout)?;
    require_ok(&v, "uxp-agent rejected enrolment decision")
}

#[cfg(unix)]
pub fn decide_consent_blocking(
    socket_path: &Path,
    shown: &PendingConsent,
    approve: bool,
) -> std::io::Result<()> {
    let current = query_agent_socket(socket_path, &serde_json::json!({ "cmd": "consent_list" }))?;
    let still_there = current
        .get("result")
        .map(|r| {
            r.get("pending")
                .and_then(|p| p.as_array())
                .into_iter()
                .flatten()
                .filter_map(|p| PendingConsent::deserialize(p).ok())
                .any(|p| p.same_request(shown))
        })
        .unwrap_or(false);
    if !still_there {
        return Err(std::io::Error::other("that request is no longer waiting"));
    }
    let cmd = if approve {
        "consent_approve"
    } else {
        "consent_deny"
    };
    let stream = std::os::unix::net::UnixStream::connect(socket_path)?;
    let timeout = if approve {
        INTERACTIVE_DECISION_TIMEOUT
    } else {
        Duration::from_secs(5)
    };
    let v = query_agent_stream(
        stream,
        &serde_json::json!({ "cmd": cmd, "id": shown.id }),
        timeout,
    )?;
    require_ok(&v, "uxp-agent rejected the decision")
}

#[cfg(unix)]
fn query_agent_stream(
    mut stream: std::os::unix::net::UnixStream,
    request: &serde_json::Value,
    read_timeout: std::time::Duration,
) -> std::io::Result<serde_json::Value> {
    use std::io::{BufRead, BufReader, Read, Write};

    stream.set_read_timeout(Some(read_timeout))?;
    stream.set_write_timeout(Some(AGENT_SOCKET_TIMEOUT))?;

    let mut line = serde_json::to_string(request).map_err(std::io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reply = String::new();
    let mut reader = BufReader::new(stream).take(MAX_AGENT_LINE_BYTES + 1);
    let n = reader.read_line(&mut reply)?;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "uxp-agent socket closed without response",
        ));
    }
    if reply.len() as u64 > MAX_AGENT_LINE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "uxp-agent response exceeded 4 MiB limit",
        ));
    }
    serde_json::from_str(reply.trim()).map_err(std::io::Error::other)
}

#[cfg(unix)]
fn query_agent_socket(
    socket_path: &Path,
    request: &serde_json::Value,
) -> std::io::Result<serde_json::Value> {
    let stream = std::os::unix::net::UnixStream::connect(socket_path)?;
    query_agent_stream(stream, request, AGENT_SOCKET_TIMEOUT)
}

#[cfg(unix)]
fn require_ok(reply: &serde_json::Value, fallback: &str) -> std::io::Result<()> {
    if reply.get("ok").and_then(|ok| ok.as_bool()) == Some(true) {
        return Ok(());
    }
    let message = reply.get("error").and_then(|e| e.as_str()).unwrap_or(fallback);
    Err(std::io::Error::other(message.to_string()))
}

#[cfg(unix)]
fn fetch_agent_view(socket_path: &Path) -> Option<AgentView> {
    let v = query_agent_socket(socket_path, &serde_json::json!({ "cmd": "status" })).ok()?;
    v.get("result").map(AgentView::parse)
}

#[cfg(unix)]
fn fetch_agent_view_default() -> Option<AgentView> {
    fetch_agent_view(&default_agent_sock())
}

#[cfg(not(unix))]
fn fetch_agent_view_default() -> Option<AgentView> {
    None
}

/// Format a peer's `sys/battery` file contents (JSON or plain text) into a compact status label.
pub fn format_battery_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let pct = ["percent", "level", "capacity"]
            .into_iter()
            .find_map(|key| map.get(key).and_then(extract_battery_percent));
        if let Some(pct) = pct {
            let charging = map
                .get("charging")
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| {
                    ["state", "status"]
                        .into_iter()
                        .filter_map(|k| map.get(k).and_then(|v| v.as_str()))
                        .any(|s| s.trim().eq_ignore_ascii_case("charging"))
                });
            return if charging {
                format!("{pct}% ⚡")
            } else {
                format!("{pct}%")
            };
        }
    }
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_battery_percent(v: &serde_json::Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(f) = v.as_f64()
        && f.is_finite()
        && f >= 0.0
    {
        return Some(f.round() as u64);
    }
    if let Some(s) = v.as_str()
        && let Ok(f) = s.trim().trim_end_matches('%').trim().parse::<f64>()
        && f.is_finite()
        && f >= 0.0
    {
        return Some(f.round() as u64);
    }
    None
}

fn try_spawn_live_guest_gateway(
    kind: &GuestShareKind,
    share_dir: &Path,
    ttl_secs: u64,
) -> Option<(String, Arc<Mutex<Option<std::process::Child>>>)> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    if std::env::var("MINOS_DISABLE_LIVE_GUEST_GATEWAY").is_ok() {
        return None;
    }

    let subcmd = match kind {
        GuestShareKind::DropBox => "share-drop",
        GuestShareKind::ReadOnlyFolder { .. } => "share-folder",
    };
    let port = pick_guest_udp_port();
    let bind_arg = format!("0.0.0.0:{port}");

    let mut child = Command::new("uxp-guest-gateway")
        .arg(subcmd)
        .arg(share_dir)
        .arg("--bind")
        .arg(&bind_arg)
        .arg("--ttl")
        .arg(ttl_secs.to_string())
        .arg("--label")
        .arg("MinOS Guest Share")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take()?;
    let child_handle = Arc::new(Mutex::new(Some(child)));
    let (tx, rx) = std::sync::mpsc::channel::<String>();

    // Drain stdout in a detached thread so the gateway never blocks on pipe backpressure.
    // Intentionally do NOT call child.wait() here so the Child stays un-reaped until
    // revoke_guest_share() or Drop kills and reaps it (preventing PID recycling hazards).
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut sent = false;
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if !sent && trimmed.starts_with("uxp-invite:") {
                let _ = tx.send(trimmed.to_string());
                sent = true;
            }
        }
    });

    match rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(uri) => Some((uri, child_handle)),
        Err(_) => {
            terminate_guest_child(&child_handle);
            None
        }
    }
}

fn terminate_guest_child(child: &Arc<Mutex<Option<std::process::Child>>>) {
    if let Ok(mut guard) = child.lock()
        && let Some(mut proc_child) = guard.take()
    {
        let _ = proc_child.kill();
        let _ = proc_child.wait();
    }
}

fn copy_to_wayland_clipboard(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if let Ok(mut child) = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;
    use uxp_mcp_bridge::control::InProcessControl;
    use uxp_mcp_bridge::policy::{PolicyEngine, ToolDomain};

    #[test]
    fn live_sync_with_uxp_mcp_bridge_and_panic_revoke() {
        let tmp = std::env::temp_dir().join(format!("minos-applet-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/builder/fs/os")).unwrap();
        fs::write(tmp.join("dev/builder/fs/os/current"), "43\n").unwrap();
        fs::create_dir_all(tmp.join("dev/local/sys")).unwrap();
        fs::write(tmp.join("dev/local/sys/os_generation"), "42\n").unwrap();
        fs::create_dir_all(tmp.join("dev/watch/sys")).unwrap();
        fs::write(tmp.join("dev/watch/sys/battery"), "91%\n").unwrap();

        let policy = Arc::new(PolicyEngine::new());
        let client = InProcessControl::new(Arc::clone(&policy));

        // Launcher mints a lease over the control socket
        client
            .send(&ControlRequest::GrantLease {
                lease: CapabilityLease {
                    lease_id: "lease-42".into(),
                    principal: "minos-launcher".into(),
                    allowed_domains: vec![ToolDomain::Craft],
                    allowed_peers: vec!["local".into()],
                    allowed_tools: vec!["craft.vectorcraft.*".into()],
                    rid_prefixes: vec!["ux://me/home/brand".into()],
                    expires_at_unix: unix_now() + 600,
                    remaining_calls: Some(10),
                },
            })
            .unwrap();

        let mut applet = AppletModel::new();
        applet.refresh(&client, &tmp).unwrap();

        assert_eq!(applet.peers.len(), 3);
        assert_eq!(applet.active_leases.len(), 1);
        assert_eq!(applet.pending_os_generation, Some(43));
        assert_eq!(applet.pill().label, "● 3 · ⚡1");

        // Profile-U guest drop-box creation & revocation
        let inv = applet.create_guest_share(GuestShareKind::DropBox, 900);
        assert!(
            inv.oob_uri.starts_with("uxp://guest/") || inv.oob_uri.starts_with("uxp-invite:")
        );
        assert!(applet.revoke_guest_share(&inv.token_id));

        // Middle-click panic revoke clears leases in both applet and bridge policy
        assert_eq!(applet.panic_revoke_all(&client).unwrap(), 1);
        assert!(policy.active_leases().is_empty());
        assert_eq!(applet.pill().label, "● 3");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_battery_summary_parses_json_and_plain_text() {
        assert_eq!(
            format_battery_summary(r#"{"percent":85,"charging":true}"#),
            "85% ⚡"
        );
        assert_eq!(
            format_battery_summary(r#"{"percent":85,"charging":false}"#),
            "85%"
        );
        assert_eq!(
            format_battery_summary(r#"{"level":72,"state":"Charging"}"#),
            "72% ⚡"
        );
        assert_eq!(
            format_battery_summary(r#"{"capacity":64,"status":"discharging"}"#),
            "64%"
        );
        assert_eq!(format_battery_summary("91%\n"), "91%");
        assert_eq!(format_battery_summary("  77%   AC \n"), "77% AC");
        assert_eq!(format_battery_summary("   \n  "), "");
    }

    #[cfg(unix)]
    #[test]
    fn decide_enrol_keeps_entry_when_ok_is_false() {
        let mut applet = AppletModel::new();
        applet.pending_enrols.push(PendingEnrolNotice {
            id: "enrol-1".into(),
            device_name: "Pixel".into(),
            device_id: "dev-1".into(),
            sas: "123456".into(),
            default_consent: None,
        });

        let (client, mut server) = std::os::unix::net::UnixStream::pair().unwrap();
        let server_thread = std::thread::spawn(move || {
            let mut req = String::new();
            BufReader::new(server.try_clone().unwrap())
                .read_line(&mut req)
                .unwrap();
            writeln!(server, r#"{{"ok":false,"error":"expired"}}"#).unwrap();
            server.flush().unwrap();
        });

        let err = applet.decide_enrol_on_stream(client, "enrol-1", true).unwrap_err();
        assert!(err.to_string().contains("expired"));
        assert_eq!(applet.pending_enrols.len(), 1);
        server_thread.join().unwrap();

        let (client2, mut server2) = std::os::unix::net::UnixStream::pair().unwrap();
        let server_thread2 = std::thread::spawn(move || {
            let mut req = String::new();
            BufReader::new(server2.try_clone().unwrap())
                .read_line(&mut req)
                .unwrap();
            writeln!(server2, r#"{{"ok":true}}"#).unwrap();
            server2.flush().unwrap();
        });

        applet.decide_enrol_on_stream(client2, "enrol-1", true).unwrap();
        assert!(applet.pending_enrols.is_empty());
        server_thread2.join().unwrap();
    }

    struct FailingControl;

    impl ControlTransport for FailingControl {
        fn send(&self, _req: &ControlRequest) -> std::io::Result<ControlResponse> {
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "bridge offline",
            ))
        }
    }

    #[test]
    fn refresh_still_updates_peers_when_control_socket_is_absent() {
        let tmp = std::env::temp_dir().join(format!("minos-applet-nocrtl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dev/phone/sys")).unwrap();
        fs::write(
            tmp.join("dev/phone/sys/battery"),
            r#"{"percent":85,"charging":true}"#,
        )
        .unwrap();
        fs::create_dir_all(tmp.join("dev/local/sys")).unwrap();
        fs::write(tmp.join("dev/local/sys/os_generation"), "17\n").unwrap();

        let mut applet = AppletModel::new();
        let err = applet.refresh(&FailingControl, &tmp).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);
        assert_eq!(applet.peers.len(), 2);
        assert_eq!(applet.peers[1].name, "phone");
        assert_eq!(applet.peers[1].battery.as_deref(), Some("85% ⚡"));
        assert_eq!(applet.current_os_generation, Some(17));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn guest_invitation_child_cleanup_on_revoke_and_drop() {
        let child1 = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let child_arc1 = Arc::new(Mutex::new(Some(child1)));

        let mut applet = AppletModel::new();
        applet.guest_invitations.push(GuestInvitation::with_child(
            "g-revoke".into(),
            GuestShareKind::DropBox,
            "uxp-invite:1".into(),
            unix_now() + 600,
            Arc::clone(&child_arc1),
            None,
        ));
        assert!(applet.guest_invitations[0].is_live());
        assert!(applet.revoke_guest_share("g-revoke"));
        assert!(child_arc1.lock().unwrap().is_none());

        let child2 = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let child_arc2 = Arc::new(Mutex::new(Some(child2)));
        applet.guest_invitations.push(GuestInvitation::with_child(
            "g-drop".into(),
            GuestShareKind::DropBox,
            "uxp-invite:2".into(),
            unix_now() + 600,
            Arc::clone(&child_arc2),
            None,
        ));
        drop(applet);
        assert!(child_arc2.lock().unwrap().is_none());
    }

    fn status() -> serde_json::Value {
        serde_json::json!({
            "pending_enrols": [{
                "id": "dev-new", "device_name": "Pixel", "device_id": "dev-new", "sas": "123456",
                "created_at": 1, "default_consent": ["ipc/clip", "ipc/notif"]
            }],
            "pending_consents": [
                { "id": "req-10", "peer_device_id": "abcdef0123456789", "peer_alias": "phone",
                  "service": "ipc/way", "ops": 1, "duration_secs": 2592000,
                  "reason": "trust me\n\u{202e}Allow", "created_at": 200, "expires_at": 320 },
                { "id": "req-2", "peer_device_id": "abcdef0123456789", "peer_alias": "phone",
                  "service": "ipc/teleport", "reason": null,
                  "created_at": 100, "expires_at": 220 },
                { "id": 7 }
            ],
            "consents": [{ "id": "ab12", "peer_device_id": "abcdef0123456789", "peer_alias": null,
                           "service": "ipc/clip", "ops": 1, "issued_at": 1, "expires_at": 1000 }],
            "peers": [{ "device_id": "abcdef0123456789", "alias": "phone", "online": true }]
        })
    }

    #[test]
    fn status_is_parsed_and_expired_requests_disappear() {
        let mut applet = AppletModel::new();
        applet.apply_agent_view(AgentView::parse(&status()), 150);
        let ids: Vec<_> = applet.pending_consents.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["req-2", "req-10"]);
        assert_eq!(applet.consents.len(), 1);
        assert_eq!(applet.agent_peers[0].alias, "phone");
        assert_eq!(applet.pill().label, "○ · 🔐3");
        assert_eq!(applet.take_unannounced().len(), 2);
        assert!(applet.take_unannounced().is_empty());

        let later = Instant::now() + SETTLE;
        assert!(!applet.requests_settled(Instant::now()));
        assert!(applet.requests_settled(later));
        applet.prune_expired_consents(220);
        assert_eq!(applet.pending_consents.len(), 1);
        // The card below moved up, so a press aimed at the expired one must not count.
        assert!(!applet.requests_settled(Instant::now()));
        applet.prune_expired_consents(1000);
        assert!(applet.pending_consents.is_empty() && applet.consents.is_empty());
    }

    #[test]
    fn requests_are_worded_plainly_and_the_reason_is_attributed() {
        let view = AgentView::parse(&status());
        assert_eq!(
            view.pending_consents[0].title(),
            "phone (abcdef01) asks to: See the screen for 30 days"
        );
        assert_eq!(
            view.pending_consents[0].reason_line().unwrap(),
            "Message from that device: “trust me Allow”"
        );
        assert!(view.pending_consents[1].title().ends_with("ipc/teleport"));
        assert_eq!(view.pending_consents[1].reason_line(), None);
    }

    #[test]
    fn request_outcomes_are_readable() {
        let ok = |v| request_outcome(Ok(v), "mac");
        assert_eq!(ok(serde_json::json!({ "ok": true })), "mac allowed access");
        assert_eq!(
            ok(serde_json::json!({ "ok": false, "error": "consent-denied: the user declined" })),
            "mac declined or did not answer"
        );
        assert_eq!(
            ok(serde_json::json!({ "ok": false, "error": "busy: too many\npending" })),
            "mac: busy: too many pending"
        );
    }

    /// A one-reply-per-connection stand-in for the agent's control socket.
    #[cfg(unix)]
    fn fake_agent(
        name: &str,
        replies: Vec<serde_json::Value>,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<serde_json::Value>>) {
        let sock = std::env::temp_dir().join(format!("ma-{name}-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let thread = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|reply| {
                    let (mut conn, _) = listener.accept().unwrap();
                    let mut line = String::new();
                    BufReader::new(conn.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    writeln!(conn, "{reply}").unwrap();
                    serde_json::from_str(&line).unwrap()
                })
                .collect()
        });
        (sock, thread)
    }

    #[cfg(unix)]
    #[test]
    fn pairing_approval_sends_only_what_stayed_checked() {
        let mut applet = AppletModel::new();
        applet.apply_agent_view(AgentView::parse(&status()), 150);
        applet.set_enrol_share("dev-new", "ipc/notif", false);
        assert!(!applet.enrol_shares("dev-new", "ipc/notif"));
        let (sock, agent) = fake_agent("enrol", vec![serde_json::json!({ "ok": true })]);
        applet.decide_enrol(&sock, "dev-new", true).unwrap();
        assert_eq!(
            agent.join().unwrap()[0],
            serde_json::json!({ "cmd": "approve_enrol", "id": "dev-new", "consent": ["ipc/clip"] })
        );
        let _ = fs::remove_file(sock);
    }

    #[cfg(unix)]
    #[test]
    fn a_decision_applies_only_to_the_request_that_was_shown() {
        let mut applet = AppletModel::new();
        applet.apply_agent_view(AgentView::parse(&status()), 150);
        let shown = applet.pending_consents[0].clone();

        // The agent restarted and reused the id for another device.
        let other = serde_json::json!({ "ok": true, "result": { "pending": [{
            "id": "req-2", "peer_device_id": "someone-else", "service": "ipc/exec",
            "created_at": 100, "expires_at": 220 }] } });
        let (sock, agent) = fake_agent("stale", vec![other]);
        assert!(applet.decide_consent(&sock, &shown, true).is_err());
        assert_eq!(agent.join().unwrap().len(), 1);
        let _ = fs::remove_file(sock);

        let same = serde_json::json!({ "ok": true, "result": { "pending": [shown.clone()] } });
        let (sock, agent) = fake_agent("fresh", vec![same, serde_json::json!({ "ok": true })]);
        applet.decide_consent(&sock, &shown, false).unwrap();
        assert_eq!(
            agent.join().unwrap()[1],
            serde_json::json!({ "cmd": "consent_deny", "id": "req-2" })
        );
        let _ = fs::remove_file(sock);
    }
}
