//! Panel pill + 4-section popup state model for `cosmic-applet-uxp`.
//!
//! Stays in live sync with `uxp-mcp-bridge` over its Unix control socket and reads
//! fabric peer/OS state from `/uxp`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestInvitation {
    pub token_id: String,
    pub kind: GuestShareKind,
    pub oob_uri: String,
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEnrolNotice {
    pub id: String,
    pub device_name: String,
    pub device_id: String,
    pub sas: String,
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
    pub current_os_generation: Option<u64>,
    pub pending_os_generation: Option<u64>,
    guest_seq: u64,
}

impl AppletModel {
    pub fn new() -> Self {
        Self {
            ai_master_enabled: true,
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
        let label = if !self.pending_enrols.is_empty() {
            format!("{base} · 🔐{}", self.pending_enrols.len())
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

    /// Sync active leases & master toggle from `uxp-mcp-bridge`, plus peers & OS gen from `/uxp`.
    pub fn refresh<C: ControlTransport>(
        &mut self,
        control: &C,
        uxp_root: &Path,
    ) -> std::io::Result<()> {
        let status = control.status()?;
        self.ai_master_enabled = status.ai_master_enabled;
        self.active_leases = status.active_leases;
        self.refresh_peers(uxp_root);
        self.refresh_os_generations(uxp_root);
        self.refresh_pending_enrols_default();
        Ok(())
    }

    /// Poll `uxp-agent`'s local Unix socket for any pending SAS enrolment approvals.
    #[cfg(unix)]
    pub fn refresh_pending_enrols_default(&mut self) {
        let sock = std::env::var("UXP_AGENT_SOCKET")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("uxp-agent.sock")))
            .unwrap_or_else(|_| PathBuf::from("/tmp/uxp-agent.sock"));
        self.refresh_pending_enrols(&sock);
    }

    #[cfg(not(unix))]
    pub fn refresh_pending_enrols_default(&mut self) {}

    #[cfg(unix)]
    pub fn refresh_pending_enrols(&mut self, socket_path: &Path) {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        let Ok(mut stream) = UnixStream::connect(socket_path) else {
            return;
        };
        if stream.write_all(b"{\"cmd\":\"pending_enrols\"}\n").is_err() {
            return;
        }
        let mut line = String::new();
        if BufReader::new(stream).read_line(&mut line).is_ok() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                if let Some(arr) = v.get("result").and_then(|r| r.get("pending")) {
                    if let Ok(list) = serde_json::from_value::<Vec<PendingEnrolNotice>>(arr.clone()) {
                        self.pending_enrols = list;
                    }
                }
            }
        }
    }

    /// Approve or reject a pending enrolment via `uxp-agent`'s Unix socket after verifying SAS.
    #[cfg(unix)]
    pub fn decide_enrol(&mut self, socket_path: &Path, id: &str, approve: bool) -> std::io::Result<()> {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(socket_path)?;
        let cmd = if approve { "approve_enrol" } else { "reject_enrol" };
        let mut line = serde_json::to_string(&serde_json::json!({ "cmd": cmd, "id": id }))
            .map_err(std::io::Error::other)?;
        line.push('\n');
        stream.write_all(line.as_bytes())?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply)?;
        self.pending_enrols.retain(|p| p.id != id);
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
    pub fn create_guest_share(&mut self, kind: GuestShareKind, ttl_secs: u64) -> GuestInvitation {
        self.guest_seq += 1;
        let token_id = format!("guest-{}", self.guest_seq);
        let oob_uri = match &kind {
            GuestShareKind::DropBox => format!("uxp://guest/{token_id}/share.drop"),
            GuestShareKind::ReadOnlyFolder { rid } => {
                format!("uxp://guest/{token_id}/share.fs?rid={rid}")
            }
        };
        let inv = GuestInvitation {
            token_id,
            kind,
            oob_uri,
            expires_at_unix: unix_now() + ttl_secs,
        };
        self.guest_invitations.push(inv.clone());
        inv
    }

    pub fn revoke_guest_share(&mut self, token_id: &str) -> bool {
        let before = self.guest_invitations.len();
        self.guest_invitations.retain(|g| g.token_id != token_id);
        self.guest_invitations.len() < before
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
                        .map(|s| s.trim().to_string());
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
        let cur: PathBuf = uxp_root.join("dev/local/sys/os_generation");
        self.current_os_generation = fs::read_to_string(cur)
            .ok()
            .and_then(|s| s.trim().parse().ok());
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

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(inv.oob_uri.starts_with("uxp://guest/"));
        assert!(applet.revoke_guest_share(&inv.token_id));

        // Middle-click panic revoke clears leases in both applet and bridge policy
        assert_eq!(applet.panic_revoke_all(&client).unwrap(), 1);
        assert!(policy.active_leases().is_empty());
        assert_eq!(applet.pill().label, "● 3");

        let _ = fs::remove_dir_all(&tmp);
    }
}
