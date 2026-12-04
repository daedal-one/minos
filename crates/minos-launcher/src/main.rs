//! `minos-launcher` — Unified single-entrypoint Launcher + Action HUD + Voice bar.
//!
//! Drop-in replacement for `cosmic-launcher` (bound to `Super`, zero patches to
//! `cosmic-comp` or `pop-launcher`). Delegates instant app/file/window/math lookup
//! to `pop-launcher`, and smoothly expands in-place for natural-language intents,
//! voice interaction, live MCP execution streaming, and inline UXP consent.

use serde::{Deserialize, Serialize};

/// Unified input channel: keyboard and voice drive the exact same state machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IntentInput {
    Text { raw: String, focused_app: Option<String>, focused_rid: Option<String> },
    VoiceTranscript { partial: bool, text: String, focused_app: Option<String> },
}

/// Explicit preview of what pressing `Enter` will execute (always visible in Level 0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EnterAction {
    PopLauncherItem { id: u32, label: String },
    RunIntent { summary: String, target_node: String, apps: Vec<String> },
}

/// Where STT/TTS voice inference runs (local-first, automatic UXP offload).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum VoiceRoute {
    Local,
    Offloaded { peer: String },
}

/// Progressive-disclosure UI state of the single bar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LauncherPhase {
    /// Level 0: Compact bar (pop-launcher instant results + mic button + explicit EnterAction hint).
    Compact { enter_action: Option<EnterAction> },
    /// Voice-first minimal waveform pill (does not obscure the active canvas).
    Listening { live_transcript: String, route: VoiceRoute },
    /// Level 1: Expanded Action Card showing plain-English plan + UXP scope badges.
    Planning { summary: String, target_node: String, apps: Vec<String>, rids: Vec<String> },
    /// In-place UXP capability consent when an agent requests scope expansion.
    Consent { prompt: String, requested_scope: String },
    /// Live MCP execution strip (expanded view).
    Running { task_id: String, active_tool: String, node: String },
    /// Compact, animated, draggable orb parked at the screen edge while working.
    WorkingOrb { task_id: String, needs_consent: bool, x: f32, y: f32 },
    /// Completed with quick follow-up input and Focus App / Undo buttons.
    FollowUp { task_id: String, summary: String },
}

fn main() {
    tracing_subscriber::fmt::init();
    tracing::info!("minos-launcher initialized (skeleton)");
}
