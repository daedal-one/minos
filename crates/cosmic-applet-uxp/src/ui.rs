//! `libcosmic` panel applet message & 4-section popup view model for `cosmic-applet-uxp`.

use crate::model::{AppletModel, GuestShareKind, PillSummary};
use std::path::Path;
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

#[derive(Debug, Clone)]
pub struct PopupSections {
    pub pill: PillSummary,
    pub active_lease_rows: Vec<String>,
    pub peer_rows: Vec<String>,
    pub guest_rows: Vec<String>,
    pub os_status_line: String,
    pub hardware_trust_line: Option<String>,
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

/// Project `AppletModel` into the 4 scannable popup sections for `libcosmic` rendering.
pub fn render_sections(model: &AppletModel) -> PopupSections {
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
            format!("Gen {cur} · Staged Gen {staged} (Reboot to apply)")
        }
        (Some(cur), _, Some(next)) if next != cur => {
            format!("Gen {cur} (Update available: Gen {next})")
        }
        (Some(cur), _, _) => format!("Gen {cur} (Up to date)"),
        (None, Some(staged), _) => format!("Staged Gen {staged} (Reboot to apply)"),
        _ => match &model.os_update_note {
            Some(note) => note.clone(),
            None => "OS generation: local".into(),
        },
    };

    PopupSections {
        pill: model.pill(),
        active_lease_rows,
        peer_rows,
        guest_rows,
        os_status_line,
        hardware_trust_line: model.hardware_trust_line.clone(),
    }
}
