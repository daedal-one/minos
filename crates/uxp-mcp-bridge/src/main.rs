//! Agent-agnostic, capability-gated MCP gateway over UXP (`ipc/mcp`).
//!
//! Projects all UXP-enabled capabilities across the user's fabric into a uniform
//! MCP tool surface:
//!   - `sys.*`    — local & remote device controls (brightness, volume, media, DND)
//!   - `fabric.*` — cross-device monitoring (running jobs, battery, active apps)
//!   - `pim.*` / `comms.*` — calendar, timers, messages, calls (e.g. via `uxp-android`)
//!   - `craft.*`  — ArtCraft native apps (`PhotoCraft`, `VectorCraft`, `WordCraft`, `PdfCraft`)
//!
//! Every tool call is authorized against a UXP holder-bound capability lease.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolDomain {
    /// Local & remote device controls (brightness, volume, media, DND).
    Sys,
    /// Read-only cross-device state & job monitoring across UXP peers.
    Fabric,
    /// Calendar, reminders, timers, contacts.
    Pim,
    /// Telephony & messaging (e.g. routed to `uxp-android` peer).
    Comms,
    /// Native MCP-enabled apps (ArtCraft suite, etc.).
    Craft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsentTier {
    /// Safe read-only or reversible local control; executes without modal prompt.
    Immediate,
    /// Destructive, scope-expanding, or outbound action (e.g. placing a call, sending a message).
    RequireConfirm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityLease {
    pub lease_id: String,
    pub principal: String,
    pub allowed_domains: Vec<ToolDomain>,
    pub allowed_peers: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub rid_prefixes: Vec<String>,
    pub expires_at_unix: u64,
    pub remaining_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ScopeDecision {
    Allow,
    RequireConsent { missing_scope: String },
    Deny { reason: String },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    tracing::info!("uxp-mcp-bridge initialized (skeleton)");
}
