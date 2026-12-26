//! `libcosmic` panel applet message & structured popup view model for `cosmic-applet-uxp`.

use crate::model::{AppletModel, GrantedConsent, GuestShareKind, PillSummary};
use std::collections::HashSet;
use std::path::Path;
use uxp_mcp_bridge::consent::display_text;
use uxp_mcp_bridge::control::ControlTransport;

#[derive(Debug, Clone)]
pub enum AppletMessage {
    Refresh,
    TogglePopup,
    MiddleClickPanicRevoke,
    RevokeLease(String),
    ToggleMaster(bool),
    SelectComputePeer(String),
    CreateDropBox { ttl_secs: u64 },
    CreateReadOnlyShare { rid: String, ttl_secs: u64 },
    RevokeGuest(String),
    TriggerOsUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseDisplayRow {
    pub lease_id: String,
    pub title: String,
    pub subtitle: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDeviceView {
    /// Stable toggle key (`device_id` when available, otherwise `fs` mount alias).
    pub key: String,
    pub peer_device_id: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub online: bool,
    pub can_request_access: bool,
    pub grants: Vec<GrantedConsent>,
}

#[derive(Debug, Clone)]
pub struct PopupSections {
    pub pill: PillSummary,
    pub fabric_subtitle: String,
    pub devices: Vec<UnifiedDeviceView>,
    pub lease_rows: Vec<LeaseDisplayRow>,
    pub active_lease_rows: Vec<String>,
    pub peer_rows: Vec<String>,
    pub guest_rows: Vec<String>,
    pub os_status_line: String,
    pub hardware_trust_line: Option<String>,
}

/// Humanize internal lease principals (such as `minos-bubble:<workspace>:<harness>`) and tool
/// wildcards (`*`) into concise `(title, subtitle)` text that fits cleanly in a panel popup.
pub fn format_lease_display(principal: &str, allowed_tools: &[String]) -> (String, String) {
    let trimmed = principal.trim();
    let (raw_title, agent_tag) = if let Some(rest) = trimmed.strip_prefix("minos-bubble:") {
        match rest.split_once(':') {
            Some((workspace, harness)) if !workspace.is_empty() => {
                (workspace, Some(harness.trim()))
            }
            _ if !rest.is_empty() => (rest, Some("bubble")),
            _ => ("bubble", None),
        }
    } else if trimmed.is_empty() {
        ("agent", None)
    } else {
        (trimmed, None)
    };

    let tools_summary = if allowed_tools.is_empty()
        || (allowed_tools.len() == 1 && allowed_tools[0].trim() == "*")
    {
        "all tools".to_string()
    } else if allowed_tools.len() <= 2 {
        allowed_tools.join(", ")
    } else {
        format!("{}, +{}", allowed_tools[0], allowed_tools.len() - 1)
    };

    let title = display_text(raw_title, 34);
    let subtitle = match agent_tag.filter(|t| !t.is_empty()) {
        Some(tag) => display_text(&format!("{tag} · {tools_summary}"), 46),
        None => display_text(&tools_summary, 46),
    };
    (title, subtitle)
}

fn short_device_id(device_id: &str) -> String {
    display_text(device_id, 8).trim_end_matches('…').to_string()
}

/// Merge `uxp-agent` peers, `/uxp/dev/*` FUSE peer metadata, and active consent grants into
/// a single deduplicated list of device cards so a paired device never fragments into 3 separate rows.
pub fn build_unified_devices(model: &AppletModel) -> Vec<UnifiedDeviceView> {
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut matched_fs_names = HashSet::new();

    for ap in &model.agent_peers {
        seen_ids.insert(ap.device_id.clone());
        let clean_alias = display_text(&ap.alias, 32);
        let fs_peer = if !clean_alias.is_empty() {
            model.peers.iter().find(|p| p.name == ap.alias)
        } else {
            None
        };
        if let Some(fp) = fs_peer {
            matched_fs_names.insert(fp.name.clone());
        }

        let grants: Vec<GrantedConsent> = model
            .consents
            .iter()
            .filter(|c| c.peer_device_id == ap.device_id)
            .cloned()
            .collect();

        let title = if clean_alias.is_empty() {
            short_device_id(&ap.device_id)
        } else if fs_peer.is_some_and(|p| p.is_default_compute) {
            format!("{clean_alias} ★")
        } else {
            clean_alias
        };

        let mut meta = Vec::with_capacity(4);
        let online = ap.online || fs_peer.is_some();
        if ap.online {
            if let Some(ms) = ap.rtt_ms {
                meta.push(format!("Online · {ms} ms"));
            } else {
                meta.push("Online".to_string());
            }
        } else if fs_peer.is_some() {
            meta.push("Connected".to_string());
        } else {
            meta.push("Offline".to_string());
        }
        if !ap.alias.is_empty() {
            let sid = short_device_id(&ap.device_id);
            if !sid.is_empty() {
                meta.push(sid);
            }
        }
        if let Some(bat) = fs_peer.and_then(|p| p.battery.as_deref()) {
            let b = crate::model::format_battery_summary(bat);
            if !b.is_empty() {
                meta.push(b);
            }
        }

        out.push(UnifiedDeviceView {
            key: ap.device_id.clone(),
            peer_device_id: Some(ap.device_id.clone()),
            title,
            subtitle: meta.join(" · "),
            online,
            can_request_access: true,
            grants,
        });
    }

    // Include any `/uxp/dev/<peer>` entries not already matched to `agent_peers` (skipping `local`).
    for fp in &model.peers {
        if fp.name == "local" || matched_fs_names.contains(&fp.name) {
            continue;
        }
        let title = if fp.is_default_compute {
            format!("{} ★", display_text(&fp.name, 32))
        } else {
            display_text(&fp.name, 32)
        };
        let mut meta = vec!["Mounted".to_string()];
        if let Some(bat) = fp.battery.as_deref() {
            let b = crate::model::format_battery_summary(bat);
            if !b.is_empty() {
                meta.push(b);
            }
        }
        out.push(UnifiedDeviceView {
            key: format!("fs:{}", fp.name),
            peer_device_id: None,
            title,
            subtitle: meta.join(" · "),
            online: true,
            can_request_access: false,
            grants: Vec::new(),
        });
    }

    // Ensure any device holding active grants remains visible & revocable even if absent from `peers`.
    let mut orphan_ids: Vec<&str> = model
        .consents
        .iter()
        .map(|c| c.peer_device_id.as_str())
        .filter(|id| !seen_ids.contains(*id))
        .collect();
    orphan_ids.sort_unstable();
    orphan_ids.dedup();
    for id in orphan_ids {
        let grants: Vec<GrantedConsent> = model
            .consents
            .iter()
            .filter(|c| c.peer_device_id == id)
            .cloned()
            .collect();
        let alias = grants
            .first()
            .and_then(|g| g.peer_alias.as_deref())
            .unwrap_or("");
        let clean_alias = display_text(alias, 32);
        let sid = short_device_id(id);
        let (title, subtitle) = if clean_alias.is_empty() {
            (sid, "Permissions active".to_string())
        } else {
            (clean_alias, format!("Offline · {sid}"))
        };
        out.push(UnifiedDeviceView {
            key: id.to_string(),
            peer_device_id: Some(id.to_string()),
            title,
            subtitle,
            online: false,
            can_request_access: false,
            grants,
        });
    }

    out.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    out
}

pub fn fabric_status_subtitle(devices: &[UnifiedDeviceView]) -> String {
    let total = devices.len();
    let online = devices.iter().filter(|d| d.online).count();
    match (total, online) {
        (0, _) => "Ready to pair".into(),
        (1, 1) => "1 device online".into(),
        (t, o) if t == o => format!("{o} devices online"),
        (1, 0) => "1 paired device (offline)".into(),
        (t, 0) => format!("{t} paired devices (offline)"),
        (t, o) => format!("{o} of {t} devices online"),
    }
}

/// Dispatch an applet UI message against `AppletModel` and the live `uxp-mcp-bridge` control plane.
pub fn update<C: ControlTransport>(
    model: &mut AppletModel,
    msg: AppletMessage,
    control: &C,
    uxp_root: &Path,
) -> std::io::Result<()> {
    match msg {
        AppletMessage::Refresh => model.refresh(control, uxp_root)?,
        AppletMessage::TogglePopup => {}
        AppletMessage::MiddleClickPanicRevoke => {
            model.panic_revoke_all(control)?;
        }
        AppletMessage::RevokeLease(id) => {
            model.revoke_lease(control, &id)?;
        }
        AppletMessage::ToggleMaster(enabled) => {
            model.set_master_enabled(control, enabled)?;
        }
        AppletMessage::SelectComputePeer(peer) => {
            model.set_default_compute_peer(peer);
        }
        AppletMessage::CreateDropBox { ttl_secs } => {
            model.create_guest_share(GuestShareKind::DropBox, ttl_secs);
        }
        AppletMessage::CreateReadOnlyShare { rid, ttl_secs } => {
            model.create_guest_share(GuestShareKind::ReadOnlyFolder { rid }, ttl_secs);
        }
        AppletMessage::RevokeGuest(token_id) => {
            model.revoke_guest_share(&token_id);
        }
        AppletMessage::TriggerOsUpdate => {
            let _ = model.trigger_os_update_pull();
        }
    }
    Ok(())
}

/// Project `AppletModel` into scannable popup sections for `libcosmic` rendering.
pub fn render_sections(model: &AppletModel) -> PopupSections {
    let devices = build_unified_devices(model);
    let fabric_subtitle = fabric_status_subtitle(&devices);

    let lease_rows: Vec<LeaseDisplayRow> = model
        .active_leases
        .iter()
        .map(|l| {
            let (title, subtitle) = format_lease_display(&l.principal, &l.allowed_tools);
            LeaseDisplayRow {
                lease_id: l.lease_id.clone(),
                title,
                subtitle,
            }
        })
        .collect();

    let active_lease_rows = model
        .active_leases
        .iter()
        .map(|l| format!("{} · {} ({})", l.principal, l.allowed_tools.join(", "), l.lease_id))
        .collect();

    let peer_rows = model
        .peers
        .iter()
        .map(|p| {
            let star = if p.is_default_compute { " ★" } else { "" };
            let bat = p
                .battery
                .as_deref()
                .map(crate::model::format_battery_summary)
                .filter(|b| !b.is_empty())
                .map(|b| format!(" · {b}"))
                .unwrap_or_default();
            format!("{}{star}{bat}", p.name)
        })
        .collect();

    let guest_rows = model
        .guest_invitations
        .iter()
        .map(|g| format!("{} -> {}", g.token_id, g.oob_uri))
        .collect();

    let os_status_line = match (
        model.current_os_generation,
        model.staged_os_generation,
        model.pending_os_generation,
    ) {
        (Some(cur), Some(staged), _) if staged != cur => {
            format!("Gen {cur} · Staged Gen {staged} (Reboot)")
        }
        (Some(cur), _, Some(next)) if next != cur => {
            format!("Gen {cur} · Gen {next} available")
        }
        (Some(cur), _, _) => format!("Gen {cur} (Up to date)"),
        (None, Some(staged), _) => format!("Staged Gen {staged} (Reboot)"),
        _ => match &model.os_update_note {
            Some(note) => note.clone(),
            None => "Local generation".into(),
        },
    };

    PopupSections {
        pill: model.pill(),
        fabric_subtitle,
        devices,
        lease_rows,
        active_lease_rows,
        peer_rows,
        guest_rows,
        os_status_line,
        hardware_trust_line: model.hardware_trust_line.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentPeer, FabricPeerInfo, GrantedConsent};
    use uxp_mcp_bridge::policy::CapabilityLease;

    #[test]
    fn humanizes_minos_bubble_lease_principals() {
        let (title, sub) = format_lease_display(
            "minos-bubble:email-davide:claude-code",
            &["*".to_string()],
        );
        assert_eq!(title, "email-davide");
        assert_eq!(sub, "claude-code · all tools");

        let (title2, sub2) = format_lease_display(
            "minos-bubble:query-engine:codex",
            &["fs.read".into(), "fs.write".into(), "exec.run".into()],
        );
        assert_eq!(title2, "query-engine");
        assert_eq!(sub2, "codex · fs.read, +2");
    }

    #[test]
    fn merges_agent_peers_fuse_metadata_and_grants_into_single_device_card() {
        let mut model = AppletModel::new();
        model.agent_peers.push(AgentPeer {
            device_id: "d-da4kn2j634plul3cnzcwei4zny".into(),
            alias: "mac".into(),
            online: true,
            rtt_ms: Some(36),
        });
        model.peers.push(FabricPeerInfo {
            name: "mac".into(),
            battery: Some("92%".into()),
            activity: None,
            is_default_compute: false,
        });
        model.peers.push(FabricPeerInfo {
            name: "local".into(),
            battery: None,
            activity: None,
            is_default_compute: true,
        });
        model.consents.push(GrantedConsent {
            id: "c1".into(),
            peer_device_id: "d-da4kn2j634plul3cnzcwei4zny".into(),
            peer_alias: Some("mac".into()),
            service: "ipc/clip".into(),
            expires_at: 9999,
        });

        let sections = render_sections(&model);
        assert_eq!(sections.devices.len(), 1);
        assert_eq!(sections.devices[0].title, "mac");
        assert_eq!(
            sections.devices[0].subtitle,
            "Online · 36 ms · d-da4kn2 · 92%"
        );
        assert_eq!(sections.devices[0].grants.len(), 1);
        assert_eq!(sections.fabric_subtitle, "1 device online");

        model.active_leases.push(CapabilityLease {
            lease_id: "l1".into(),
            principal: "minos-bubble:indexer:dsh".into(),
            allowed_tools: vec!["*".into()],
            allowed_domains: Vec::new(),
            allowed_peers: Vec::new(),
            rid_prefixes: Vec::new(),
            remaining_calls: None,
            expires_at_unix: 9999,
        });
        let sections = render_sections(&model);
        assert_eq!(sections.lease_rows[0].title, "indexer");
        assert_eq!(sections.lease_rows[0].subtitle, "dsh · all tools");
    }
}
