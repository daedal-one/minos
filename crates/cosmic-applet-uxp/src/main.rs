//! `cosmic-applet-uxp` — COSMIC panel applet for UXP fabric status and AI trust.
//!
//! Surfaces:
//!   1. Panel pill: fabric connection dot + peer count + active AI lease badge
//!      (middle-click = panic revoke all active agent leases).
//!   2. Popup: Active AI Leases, Fabric Devices (Profile-F / Profile-L),
//!      Quick Guest Share (Profile-U QR/OOB), and OS/Store sync status.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FabricHealth {
    Connected { peers: usize },
    Degraded { peers: usize },
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppletState {
    pub health: FabricHealth,
    pub active_leases: usize,
    pub ai_master_enabled: bool,
    pub pending_os_generation: Option<u64>,
}

fn main() {
    tracing_subscriber::fmt::init();
    tracing::info!("cosmic-applet-uxp initialized (skeleton)");
}
