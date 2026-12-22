//! Lightweight Unix-socket JSON-RPC 2.0 client bridging COSMIC's `minos-launcher` to `minosd`.
//!
//! Connects strictly to `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` (or `$HOME/.local/state/minos-mcp/minosd.sock`
//! fallback via [`uxp_mcp_bridge::control::ensure_secure_runtime_dir`], refusing `/tmp` and any
//! directory or socket with group/other permission bits or symlinks).
//!
//! Exposes high-level launcher operations over `minosd/v1`:
//! - [`MinosdClient::list_bubbles`] (`minosd.state.get`)
//! - [`MinosdClient::dispatch_to_bubble`] (`minosd.bubble.create` / `minosd.bubble.send`)
//! - [`MinosdClient::switch_harness`] (`minosd.harness.switch`)
//! - [`MinosdClient::sync_cosmic_theme`] / [`MinosdClient::sync_cosmic_theme_from_config_dir`] (`minosd.ui.adapt`)
//! - [`MinosdClient::resolve_approval`], [`MinosdClient::pop_bubble`], [`MinosdClient::restore_bubble`]

use crate::intent::ParsedIntent;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use thiserror::Error;
use uxp_mcp_bridge::control::{
    SOCKET_IO_TIMEOUT, ensure_secure_runtime_dir_from, non_empty_env, verify_secure_dir,
};
use uxp_mcp_bridge::mcp::MAX_LINE_BYTES;

/// Maximum JSON-RPC frame size accepted over `minosd.sock` (4 MiB, matching `minosd/v1`).
pub const MAX_FRAME_BYTES: usize = MAX_LINE_BYTES;

#[derive(Debug, Error)]
pub enum MinosdError {
    #[error("I/O error communicating with minosd: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("JSON-RPC frame exceeds {max_bytes} byte limit")]
    FrameTooLarge { max_bytes: usize },

    #[error("invalid theme or UI adaptation value: {0}")]
    InvalidThemeValue(String),

    #[error("minosd RPC error ({code}): {message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },

    #[error("malformed JSON-RPC 2.0 response: {0}")]
    Protocol(String),
}

/// Canonical execution harnesses supported by `minos-harness` and `minosd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessKind {
    ClaudeCode,
    Codex,
    Gemini,
    Dsh,
    Opencode,
    Mock,
}

impl HarnessKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Dsh => "dsh",
            Self::Opencode => "opencode",
            Self::Mock => "mock",
        }
    }
}

/// Compute/reasoning tier reported by `FocusGovernor` (`minosd/v1` and `minos-harness`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Eco,
    #[default]
    Balanced,
    DeepFocus,
    MaxReasoning,
    Frontier,
    Fast,
    Local,
    Suspended,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BubbleStatus {
    #[default]
    Idle,
    Running,
    AwaitingApproval,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tier", rename_all = "snake_case")]
pub enum BubbleResidency {
    Active {
        #[serde(default)]
        slot_index: u8,
        #[serde(default)]
        pinned: bool,
    },
    Sediment {
        #[serde(default)]
        archived_at_ms: u64,
        #[serde(default)]
        reason: Option<String>,
    },
}

impl Default for BubbleResidency {
    fn default() -> Self {
        Self::Active {
            slot_index: 0,
            pinned: false,
        }
    }
}

impl BubbleResidency {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSummary {
    pub room_id: String,
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub default_rid_scope: Vec<String>,
    #[serde(default)]
    pub active_lens_id: Option<String>,
    #[serde(default)]
    pub perspective_name: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BubbleSummary {
    pub bubble_id: String,
    pub room_id: String,
    pub title: String,
    #[serde(default)]
    pub status: BubbleStatus,
    #[serde(default)]
    pub residency: BubbleResidency,
    pub harness: HarnessKind,
    #[serde(default)]
    pub model_tier: ModelTier,
    #[serde(default)]
    pub lease_ids: Vec<String>,
    #[serde(default)]
    pub pty_ids: Vec<String>,
    #[serde(default)]
    pub lens_ids: Vec<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub last_active_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusGovernorState {
    pub focus_pct: u8,
    #[serde(default)]
    pub active_tier: ModelTier,
    pub default_harness: HarnessKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopSnapshotSummary {
    pub bubble_id: String,
    pub room_id: String,
    pub title: String,
    #[serde(default)]
    pub previous_slot_index: Option<u8>,
    pub popped_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalGateSummary {
    pub approval_id: String,
    pub bubble_id: String,
    pub room_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub target_peer: String,
    #[serde(default)]
    pub requested_rids: Vec<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub confirm_token: Option<String>,
}

/// Snapshot of rooms, active/sediment bubbles, approvals, and focus state returned by [`MinosdClient::list_bubbles`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceBubblesSnapshot {
    #[serde(default)]
    pub protocol_version: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub active_room_id: String,
    #[serde(default)]
    pub focused_bubble_id: Option<String>,
    #[serde(default)]
    pub rooms: Vec<RoomSummary>,
    #[serde(default)]
    pub bubbles: Vec<BubbleSummary>,
    #[serde(default)]
    pub pop_undo_buffer: Vec<PopSnapshotSummary>,
    #[serde(default)]
    pub approvals: Vec<ApprovalGateSummary>,
    #[serde(default)]
    pub focus_governor: Option<FocusGovernorState>,
}

impl WorkspaceBubblesSnapshot {
    /// Active (non-Sediment) bubbles across the snapshot.
    pub fn active_bubbles(&self) -> Vec<&BubbleSummary> {
        self.bubbles
            .iter()
            .filter(|b| b.residency.is_active())
            .collect()
    }

    /// Archived Sediment bubbles across the snapshot.
    pub fn sediment_bubbles(&self) -> Vec<&BubbleSummary> {
        self.bubbles
            .iter()
            .filter(|b| !b.residency.is_active())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DispatchSource {
    #[default]
    Launcher,
    Voice,
}

impl DispatchSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launcher => "launcher",
            Self::Voice => "voice",
        }
    }
}

/// Options controlling how a [`ParsedIntent`] is dispatched into a `minosd` Bubble.
#[derive(Debug, Clone, Default)]
pub struct BubbleDispatchOptions {
    /// Target an existing bubble via `minosd.bubble.send` instead of creating a new one.
    pub existing_bubble_id: Option<String>,
    /// Target room for a newly created bubble (defaults to `minosd`'s `active_room_id`).
    pub room_id: Option<String>,
    /// Optional explicit title override for newly created bubbles.
    pub title: Option<String>,
    /// Execution harness override (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, `mock`).
    pub harness: Option<HarnessKind>,
    /// Pre-minted `uxp-mcp-bridge` capability lease IDs bound to this bubble turn.
    pub lease_ids: Vec<String>,
    /// Whether the intent originated from keyboard omnibar (`launcher`) or push-to-talk (`voice`).
    pub source: DispatchSource,
    /// Whether to focus the bubble immediately (`false` keeps it as a calm background bubble).
    pub focus: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BubbleDispatchResult {
    #[serde(default)]
    pub revision: u64,
    pub bubble_id: String,
    #[serde(default)]
    pub status: BubbleStatus,
    #[serde(default)]
    pub slot_index: Option<u8>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub evicted_to_sediment: Option<String>,
    #[serde(default)]
    pub harness: Option<HarnessKind>,
    #[serde(default)]
    pub model_tier: Option<ModelTier>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessSwitchResult {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub bubble_id: Option<String>,
    pub harness: HarnessKind,
    #[serde(default)]
    pub focus_governor: Option<FocusGovernorState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowForLease,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalResolveResult {
    #[serde(default)]
    pub revision: u64,
    pub approval_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub bubble_status: Option<BubbleStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopBubbleResult {
    #[serde(default)]
    pub revision: u64,
    pub bubble_id: String,
    pub popped_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(default)]
    pub undo_window_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreBubbleResult {
    #[serde(default)]
    pub revision: u64,
    pub bubble_id: String,
    #[serde(default)]
    pub restored_slot_index: Option<u8>,
    #[serde(default)]
    pub restored_lens_ids: Vec<String>,
    #[serde(default)]
    pub restored_pty_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// Guarded UI Adaptation & COSMIC Theme -> UiProfile Patch Mapping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UiPalettePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg_void: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface_glass: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_primary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_secondary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_primary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_secondary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiMotionPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spring_stiffness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift_scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduced_motion: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiTypographyPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiStylesPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<ThemeMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub palette: Option<UiPalettePatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shader_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glass_blur_px: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface_opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<UiMotionPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typography: Option<UiTypographyPatch>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiProfilePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub styles: Option<UiStylesPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputedContrastSummary {
    pub text_primary_vs_void: f64,
    pub text_primary_vs_blended_surface: f64,
    pub text_secondary_vs_void: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiAdaptResult {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub ui_revision: u64,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub computed_contrast: Option<ComputedContrastSummary>,
    #[serde(default)]
    pub evicted_to_sediment: Vec<String>,
    #[serde(default)]
    pub profile: Option<Value>,
}

/// COSMIC desktop appearance & accessibility preferences to synchronize into `minosd.ui.adapt`.
#[derive(Debug, Clone, PartialEq)]
pub struct CosmicThemePreference {
    pub is_dark: bool,
    pub accent_hex: Option<String>,
    pub accent_secondary_hex: Option<String>,
    pub bg_void_hex: Option<String>,
    pub surface_glass_hex: Option<String>,
    pub text_primary_hex: Option<String>,
    pub text_secondary_hex: Option<String>,
    pub reduced_motion: Option<bool>,
    pub font_scale: Option<f32>,
}

impl Default for CosmicThemePreference {
    fn default() -> Self {
        Self {
            is_dark: true,
            accent_hex: None,
            accent_secondary_hex: None,
            bg_void_hex: None,
            surface_glass_hex: None,
            text_primary_hex: None,
            text_secondary_hex: None,
            reduced_motion: None,
            font_scale: None,
        }
    }
}

impl CosmicThemePreference {
    pub fn dark(accent_hex: Option<String>) -> Self {
        Self {
            is_dark: true,
            accent_hex,
            ..Self::default()
        }
    }

    pub fn light(accent_hex: Option<String>) -> Self {
        Self {
            is_dark: false,
            accent_hex,
            ..Self::default()
        }
    }

    /// Read COSMIC theme mode and builder palette tokens from `$XDG_CONFIG_HOME` (expects `cosmic/` child).
    pub fn from_cosmic_config_dir(xdg_config_home: &Path) -> Self {
        let cosmic_root = xdg_config_home.join("cosmic");
        let is_dark = fs::read_to_string(cosmic_root.join("com.system76.CosmicTheme.Mode/v1/is_dark"))
            .ok()
            .map(|s| s.trim() != "false")
            .unwrap_or(true);

        let variant = if is_dark { "Dark" } else { "Light" };
        let builder_dir = cosmic_root.join(format!(
            "com.system76.CosmicTheme.{variant}.Builder/v1"
        ));
        let theme_dir = cosmic_root.join(format!("com.system76.CosmicTheme.{variant}/v1"));

        let read_color = |key: &str, opaque_only: bool| -> Option<String> {
            let raw = fs::read_to_string(builder_dir.join(key))
                .or_else(|_| fs::read_to_string(theme_dir.join(key)))
                .ok()?;
            parse_cosmic_ron_color(&raw, opaque_only)
        };

        Self {
            is_dark,
            accent_hex: read_color("accent", false),
            accent_secondary_hex: None,
            bg_void_hex: read_color("bg_color", true),
            surface_glass_hex: read_color("primary_container_bg", false),
            text_primary_hex: read_color("text_tint", false),
            text_secondary_hex: None,
            reduced_motion: None,
            font_scale: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

impl Rgba {
    fn to_hex_rgb(self) -> String {
        let to_u8 = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", to_u8(self.r), to_u8(self.g), to_u8(self.b))
    }

    fn composite_over(self, bg: Rgba, opacity_scale: f64) -> Rgba {
        let alpha = (self.a * opacity_scale).clamp(0.0, 1.0);
        Rgba {
            r: self.r * alpha + bg.r * (1.0 - alpha),
            g: self.g * alpha + bg.g * (1.0 - alpha),
            b: self.b * alpha + bg.b * (1.0 - alpha),
            a: 1.0,
        }
    }

    fn relative_luminance(self) -> f64 {
        let lin = |c: f64| {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }
}

fn contrast_ratio(fg: Rgba, bg: Rgba) -> f64 {
    let fg_eff = if fg.a < 1.0 {
        fg.composite_over(bg, 1.0)
    } else {
        fg
    };
    let l1 = fg_eff.relative_luminance();
    let l2 = bg.relative_luminance();
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

/// Validate and normalize `#RRGGBB` / `#RRGGBBAA` hex colors, rejecting CSS injection tokens.
pub fn sanitize_hex_color(raw: &str, require_opaque: bool) -> Result<String, MinosdError> {
    let trimmed = raw.trim();
    let Some(hex) = trimmed.strip_prefix('#') else {
        return Err(MinosdError::InvalidThemeValue(format!(
            "expected '#RRGGBB' or '#RRGGBBAA' hex color, got '{trimmed}'"
        )));
    };
    if hex.len() != 6 && hex.len() != 8 {
        return Err(MinosdError::InvalidThemeValue(format!(
            "invalid hex color length in '{trimmed}'"
        )));
    }
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(MinosdError::InvalidThemeValue(format!(
            "non-hexadecimal character in '{trimmed}'"
        )));
    }
    let upper = hex.to_ascii_uppercase();
    if require_opaque {
        if upper.len() == 8 && &upper[6..8] != "FF" {
            return Err(MinosdError::InvalidThemeValue(format!(
                "opaque background color cannot have translucent alpha in '#{upper}'"
            )));
        }
        Ok(format!("#{}", &upper[..6]))
    } else {
        Ok(format!("#{upper}"))
    }
}

fn parse_hex_rgba(hex: &str) -> Result<Rgba, MinosdError> {
    let clean = sanitize_hex_color(hex, false)?;
    let digits = &clean[1..];
    let r = u8::from_str_radix(&digits[0..2], 16).unwrap() as f64 / 255.0;
    let g = u8::from_str_radix(&digits[2..4], 16).unwrap() as f64 / 255.0;
    let b = u8::from_str_radix(&digits[4..6], 16).unwrap() as f64 / 255.0;
    let a = if digits.len() == 8 {
        u8::from_str_radix(&digits[6..8], 16).unwrap() as f64 / 255.0
    } else {
        1.0
    };
    Ok(Rgba { r, g, b, a })
}

/// Parse a COSMIC `cosmic-config` RON color value (e.g. `(red: 0.388, green: 0.702, blue: 0.929)`,
/// `(0.388, 0.702, 0.929, 1.0)`, or `"#63B3ED"`) into a normalized hex string.
pub fn parse_cosmic_ron_color(raw: &str, opaque_only: bool) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.starts_with('#') {
        if opaque_only {
            let rgba = parse_hex_rgba(trimmed).ok()?;
            return Some(rgba.to_hex_rgb());
        }
        return sanitize_hex_color(trimmed, false).ok();
    }

    // Extract finite floating-point components in order (red, green, blue[, alpha]).
    let mut nums = Vec::with_capacity(4);
    let mut cur = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+' | 'e' | 'E') {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>()
                && v.is_finite()
            {
                nums.push(v);
            }
            cur.clear();
        }
    }
    if !cur.is_empty()
        && let Ok(v) = cur.parse::<f64>()
        && v.is_finite()
    {
        nums.push(v);
    }

    if nums.len() < 3 {
        return None;
    }
    // Support both normalized 0.0..=1.0 sRGB floats and 0..=255 byte tuples.
    let scale = if nums[0] > 1.0 || nums[1] > 1.0 || nums[2] > 1.0 {
        1.0 / 255.0
    } else {
        1.0
    };
    let rgba = Rgba {
        r: (nums[0] * scale).clamp(0.0, 1.0),
        g: (nums[1] * scale).clamp(0.0, 1.0),
        b: (nums[2] * scale).clamp(0.0, 1.0),
        a: nums.get(3).copied().map(|a| (a * scale).clamp(0.0, 1.0)).unwrap_or(1.0),
    };
    if opaque_only || (rgba.a - 1.0).abs() < 0.002 {
        Some(rgba.to_hex_rgb())
    } else {
        let a_u8 = (rgba.a * 255.0).round() as u8;
        Some(format!("{}{:02X}", rgba.to_hex_rgb(), a_u8))
    }
}

/// Reject CSS/HTML injection substrings on free-form `minosd.ui.adapt` strings (`reason`, etc.).
pub fn sanitize_ui_reason(reason: &str) -> Result<String, MinosdError> {
    let cleaned: String = reason
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Err(MinosdError::InvalidThemeValue(
            "UI adaptation reason must not be empty".into(),
        ));
    }
    if cleaned.chars().count() > 280 {
        return Err(MinosdError::InvalidThemeValue(
            "UI adaptation reason exceeds 280 characters".into(),
        ));
    }
    let lower = cleaned.to_ascii_lowercase();
    for forbidden in [
        "url(",
        "@import",
        "javascript:",
        "vbscript:",
        "data:",
        "<script",
        "</style",
        "expression(",
        "{",
        "}",
        ";",
    ] {
        if lower.contains(forbidden) {
            return Err(MinosdError::InvalidThemeValue(format!(
                "forbidden token '{forbidden}' in UI adaptation string"
            )));
        }
    }
    Ok(cleaned)
}

/// Map COSMIC theme/accent preferences into a guardrail-compliant [`UiProfilePatch`].
///
/// Enforces `#RRGGBB`/`#RRGGBBAA` hex sanitization, `font_scale` clamping (`0.85..=1.50`), and
/// WCAG 2.1 AA contrast (`>= 4.5:1` for `text_primary`, `>= 3.0:1` for `text_secondary` against
/// both `bg_void` and alpha-composited `surface_glass`), automatically falling back to the
/// nearest high-contrast ink tint if a custom COSMIC background violates legibility.
pub fn cosmic_theme_to_ui_patch(pref: &CosmicThemePreference) -> Result<UiProfilePatch, MinosdError> {
    let (theme_mode, def_bg, def_surface, def_text_pri, def_text_sec, def_acc_pri, def_acc_sec) =
        if pref.is_dark {
            (
                ThemeMode::Dark,
                "#0F131A",
                "#18202C",
                "#F2F5F9",
                "#A5B2C6",
                "#63B3ED",
                "#4FD1C5",
            )
        } else {
            (
                ThemeMode::Light,
                "#F4F6FA",
                "#FFFFFF",
                "#111827",
                "#475569",
                "#0284C7",
                "#0D9488",
            )
        };

    let bg_void = match pref.bg_void_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, true)?,
        None => def_bg.to_string(),
    };
    let surface_glass = match pref.surface_glass_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, false)?,
        None => def_surface.to_string(),
    };
    let mut text_primary = match pref.text_primary_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, false)?,
        None => def_text_pri.to_string(),
    };
    let mut text_secondary = match pref.text_secondary_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, false)?,
        None => def_text_sec.to_string(),
    };
    let accent_primary = match pref.accent_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, false)?,
        None => def_acc_pri.to_string(),
    };
    let accent_secondary = match pref.accent_secondary_hex.as_deref() {
        Some(raw) => sanitize_hex_color(raw, false)?,
        None => def_acc_sec.to_string(),
    };

    // Verify WCAG 2.1 AA contrast across both worst-case surface_opacity bounds (0.35..=0.98)
    // so the resulting patch passes `minosd`'s `GuardrailValidator` regardless of current opacity.
    let bg_rgba = parse_hex_rgba(&bg_void)?;
    let surf_rgba = parse_hex_rgba(&surface_glass)?;
    let blended_low = surf_rgba.composite_over(bg_rgba, 0.35);
    let blended_high = surf_rgba.composite_over(bg_rgba, 0.98);

    let pri_ok = |hex: &str| -> bool {
        let Ok(fg) = parse_hex_rgba(hex) else {
            return false;
        };
        contrast_ratio(fg, bg_rgba) >= 4.5
            && contrast_ratio(fg, blended_low) >= 4.5
            && contrast_ratio(fg, blended_high) >= 4.5
    };
    let sec_ok = |hex: &str| -> bool {
        let Ok(fg) = parse_hex_rgba(hex) else {
            return false;
        };
        contrast_ratio(fg, bg_rgba) >= 3.0
            && contrast_ratio(fg, blended_low) >= 3.0
            && contrast_ratio(fg, blended_high) >= 3.0
    };

    if !pri_ok(&text_primary) {
        for candidate in ["#F8FAFC", "#111827", "#FFFFFF", "#000000"] {
            if pri_ok(candidate) {
                text_primary = candidate.to_string();
                break;
            }
        }
    }
    if !sec_ok(&text_secondary) {
        for candidate in ["#CBD5E1", "#334155", "#E2E8F0", "#1E293B", "#FFFFFF", "#000000"] {
            if sec_ok(candidate) {
                text_secondary = candidate.to_string();
                break;
            }
        }
    }

    let motion = pref.reduced_motion.map(|reduced| UiMotionPatch {
        spring_stiffness: None,
        drift_scale: None,
        reduced_motion: Some(reduced),
    });

    let typography = match pref.font_scale {
        Some(scale) => {
            if !scale.is_finite() {
                return Err(MinosdError::InvalidThemeValue(
                    "font_scale must be a finite number".into(),
                ));
            }
            Some(UiTypographyPatch {
                font_scale: Some(scale.clamp(0.85, 1.50)),
                font_preset: None,
            })
        }
        None => None,
    };

    Ok(UiProfilePatch {
        styles: Some(UiStylesPatch {
            theme_mode: Some(theme_mode),
            palette: Some(UiPalettePatch {
                bg_void: Some(bg_void),
                surface_glass: Some(surface_glass),
                text_primary: Some(text_primary),
                text_secondary: Some(text_secondary),
                accent_primary: Some(accent_primary),
                accent_secondary: Some(accent_secondary),
            }),
            shader_preset: None,
            glass_blur_px: None,
            surface_opacity: None,
            motion,
            typography,
        }),
        layout: None,
        navigation: None,
    })
}

// ---------------------------------------------------------------------------
// Secure Socket Path Resolution & Permissions Verification
// ---------------------------------------------------------------------------

/// Resolve the `minosd` Unix socket path from explicit environment inputs:
/// `MINOSD_SOCKET` -> `$XDG_RUNTIME_DIR/minos-mcp/minosd.sock` -> `$HOME/.local/state/minos-mcp/minosd.sock`,
/// refusing any `/tmp` fallback.
pub fn default_minosd_socket_path_from(
    minosd_socket: Option<&str>,
    xdg_runtime_dir: Option<&str>,
    home: Option<&str>,
) -> std::io::Result<PathBuf> {
    if let Some(explicit) = minosd_socket.filter(|s| !s.is_empty()) {
        let path = PathBuf::from(explicit);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && parent.exists()
        {
            verify_secure_dir(parent)?;
        }
        return Ok(path);
    }
    Ok(ensure_secure_runtime_dir_from(xdg_runtime_dir, home)?.join("minosd.sock"))
}

/// Resolve the `minosd` Unix socket path from the current process environment.
pub fn default_minosd_socket_path() -> std::io::Result<PathBuf> {
    default_minosd_socket_path_from(
        non_empty_env("MINOSD_SOCKET").as_deref(),
        non_empty_env("XDG_RUNTIME_DIR").as_deref(),
        non_empty_env("HOME").as_deref(),
    )
}

/// Verify that `socket_path` resides inside a `0700` directory owned by `geteuid()` and is itself
/// a real `0600` Unix domain socket (not a symlink or regular file) owned by `geteuid()`.
pub fn verify_secure_socket_path(socket_path: &Path) -> std::io::Result<()> {
    let parent = socket_path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("minosd socket path '{}' has no parent directory", socket_path.display()),
        )
    })?;
    verify_secure_dir(parent)?;

    let meta = fs::symlink_metadata(socket_path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing symlinked minosd socket '{}'", socket_path.display()),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        if !meta.file_type().is_socket() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("path '{}' is not a Unix domain socket", socket_path.display()),
            ));
        }
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "minosd socket '{}' owned by uid {}, expected {uid}",
                    socket_path.display(),
                    meta.uid()
                ),
            ));
        }
        if (meta.mode() & 0o077) != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "minosd socket '{}' has insecure mode {:03o} (expected 0600)",
                    socket_path.display(),
                    meta.mode() & 0o777
                ),
            ));
        }
    }
    Ok(())
}

/// Read an adjacent `minosd.ui-token` file only if it is a regular non-symlink `0600` file owned by `geteuid()`.
fn try_read_secure_ui_token(token_path: &Path) -> std::io::Result<Option<String>> {
    let meta = match fs::symlink_metadata(token_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing non-regular minosd.ui-token '{}'", token_path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || (meta.mode() & 0o077) != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("minosd.ui-token '{}' has insecure ownership or permissions", token_path.display()),
            ));
        }
    }
    let tok = fs::read_to_string(token_path)?.trim().to_string();
    Ok((!tok.is_empty()).then_some(tok))
}

// ---------------------------------------------------------------------------
// Intent Formatting Helpers
// ---------------------------------------------------------------------------

/// Derive a concise Bubble title from a [`ParsedIntent`].
pub fn derive_bubble_title(intent: &ParsedIntent) -> String {
    let base = if !intent.clean_text.trim().is_empty() {
        intent.clean_text.trim()
    } else {
        intent.raw_query.trim()
    };
    let collapsed: String = base.split_whitespace().collect::<Vec<_>>().join(" ");
    let base_title = if collapsed.is_empty() {
        "MinOS Assistant".to_string()
    } else if collapsed.chars().count() <= 56 {
        collapsed
    } else {
        let truncated: String = collapsed.chars().take(55).collect();
        format!("{}…", truncated.trim_end())
    };

    if intent.target_peer != "local" && !intent.target_peer.is_empty() {
        format!("{base_title} (@{})", intent.target_peer)
    } else {
        base_title
    }
}

/// Format a [`ParsedIntent`] into the user turn prompt dispatched to `minosd`.
pub fn format_intent_prompt(intent: &ParsedIntent) -> String {
    let text = if !intent.clean_text.trim().is_empty() {
        intent.clean_text.trim()
    } else {
        intent.raw_query.trim()
    };

    let mut qualifiers = Vec::new();
    if !intent.target_peer.is_empty() && intent.target_peer != "local" {
        qualifiers.push(format!("peer=@{}", intent.target_peer));
    }
    if let Some(ref app) = intent.pinned_app {
        qualifiers.push(format!("app=!{app}"));
    }
    if !intent.rids.is_empty() {
        qualifiers.push(format!("rids={}", intent.rids.join(",")));
    }

    if qualifiers.is_empty() {
        text.to_string()
    } else {
        format!("[{}] {text}", qualifiers.join(" "))
    }
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 Client (`MinosdClient`)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct RpcRequest<'a> {
    jsonrpc: &'static str,
    id: u64,
    method: &'a str,
    params: Value,
}

#[derive(Debug, Deserialize)]
struct RpcErrorPayload {
    code: i64,
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RpcResponseEnvelope {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcErrorPayload>,
}

/// A process started by an agent must not pick up the UI secret by itself (a guard against
/// accidents, not against a hostile same-UID agent).
fn may_discover_ui_token() -> bool {
    !["MINOS_AGENT_TOKEN", "MINOS_HARNESS", "MINOS_AGENT_PTY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}

/// Lightweight newline-delimited JSON-RPC 2.0 client for `minosd.sock`.
#[derive(Debug)]
pub struct MinosdClient {
    socket_path: PathBuf,
    timeout: Duration,
    ui_token: Option<String>,
    auto_discover_ui_token: bool,
    next_id: AtomicU64,
}

impl Clone for MinosdClient {
    fn clone(&self) -> Self {
        Self {
            socket_path: self.socket_path.clone(),
            timeout: self.timeout,
            ui_token: self.ui_token.clone(),
            auto_discover_ui_token: self.auto_discover_ui_token,
            next_id: AtomicU64::new(self.next_id.load(Ordering::Relaxed)),
        }
    }
}

impl MinosdClient {
    /// Construct a client targeting an explicit `minosd.sock` path.
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: SOCKET_IO_TIMEOUT,
            ui_token: None,
            auto_discover_ui_token: may_discover_ui_token(),
            next_id: AtomicU64::new(1),
        }
    }

    /// Resolve `minosd.sock` via `MINOSD_SOCKET` or [`uxp_mcp_bridge::control::ensure_secure_runtime_dir`],
    /// automatically loading an adjacent `0600` `minosd.ui-token` if present (as does [`Self::new`]).
    pub fn from_env() -> std::io::Result<Self> {
        let socket_path = default_minosd_socket_path()?;
        Ok(Self {
            socket_path,
            timeout: SOCKET_IO_TIMEOUT,
            ui_token: None,
            auto_discover_ui_token: may_discover_ui_token(),
            next_id: AtomicU64::new(1),
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_ui_token(mut self, token: impl Into<String>) -> Self {
        self.ui_token = Some(token.into());
        self.auto_discover_ui_token = false;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Whether `minosd.sock` exists and passes `0700`/`0600` ownership & permission checks.
    pub fn is_available(&self) -> bool {
        verify_secure_socket_path(&self.socket_path).is_ok()
    }

    fn effective_ui_token(&self) -> std::io::Result<Option<String>> {
        if let Some(ref tok) = self.ui_token {
            return Ok(Some(tok.clone()));
        }
        if self.auto_discover_ui_token
            && let Some(parent) = self.socket_path.parent()
        {
            return try_read_secure_ui_token(&parent.join("minosd.ui-token"));
        }
        Ok(None)
    }

    /// Execute a typed JSON-RPC 2.0 request over `minosd.sock`.
    pub fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, MinosdError> {
        let value = self.call_raw(method, params)?;
        serde_json::from_value(value).map_err(MinosdError::Json)
    }

    /// Execute a raw JSON-RPC 2.0 request over `minosd.sock` and return its `result` value.
    #[cfg(unix)]
    pub fn call_raw(&self, method: &str, params: Value) -> Result<Value, MinosdError> {
        verify_secure_socket_path(&self.socket_path)?;
        let maybe_token = self.effective_ui_token()?;

        let mut writer = UnixStream::connect(&self.socket_path)?;
        writer.set_read_timeout(Some(self.timeout))?;
        writer.set_write_timeout(Some(self.timeout))?;
        let mut reader = BufReader::new(writer.try_clone()?);

        if let Some(token) = maybe_token {
            let auth_id = self.next_id.fetch_add(1, Ordering::Relaxed);
            match Self::exchange_frame(
                &mut writer,
                &mut reader,
                auth_id,
                "minosd.auth",
                json!({ "token": token }),
            ) {
                Ok(_) => {}
                // Tolerate daemons that rely solely on UDS SO_PEERCRED and omit `minosd.auth`.
                Err(MinosdError::Rpc { code: -32601, .. }) => {}
                Err(e) => return Err(e),
            }
        }

        let req_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        Self::exchange_frame(&mut writer, &mut reader, req_id, method, params)
    }

    #[cfg(not(unix))]
    pub fn call_raw(&self, _method: &str, _params: Value) -> Result<Value, MinosdError> {
        Err(MinosdError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Unix domain sockets are unsupported on this platform",
        )))
    }

    fn exchange_frame<R: BufRead, W: Write>(
        writer: &mut W,
        reader: &mut R,
        req_id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, MinosdError> {
        let req = RpcRequest {
            jsonrpc: "2.0",
            id: req_id,
            method,
            params,
        };
        let encoded = serde_json::to_string(&req)?;
        if encoded.len() + 1 > MAX_FRAME_BYTES {
            return Err(MinosdError::FrameTooLarge {
                max_bytes: MAX_FRAME_BYTES,
            });
        }
        writeln!(writer, "{encoded}")?;
        writer.flush()?;

        let mut line = String::new();
        loop {
            line.clear();
            let n = reader
                .by_ref()
                .take((MAX_FRAME_BYTES + 1) as u64)
                .read_line(&mut line)?;
            if n == 0 {
                return Err(MinosdError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    format!("minosd closed socket before replying to '{method}'"),
                )));
            }
            if line.len() > MAX_FRAME_BYTES {
                return Err(MinosdError::FrameTooLarge {
                    max_bytes: MAX_FRAME_BYTES,
                });
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let env: RpcResponseEnvelope = serde_json::from_str(trimmed)?;
            if env.jsonrpc != "2.0" {
                return Err(MinosdError::Protocol(format!(
                    "expected jsonrpc '2.0', got '{}'",
                    env.jsonrpc
                )));
            }

            // Skip server-pushed notifications (`id` omitted) if any arrive on the stream.
            let Some(resp_id) = env.id else {
                continue;
            };
            if resp_id.as_u64() != Some(req_id) {
                return Err(MinosdError::Protocol(format!(
                    "mismatched JSON-RPC response id: expected {req_id}, got {resp_id}"
                )));
            }

            if let Some(err) = env.error {
                return Err(MinosdError::Rpc {
                    code: err.code,
                    message: err.message,
                    data: err.data,
                });
            }
            return Ok(env.result.unwrap_or(Value::Null));
        }
    }

    /// Query active rooms, active/sediment bubbles, pending approvals, and `FocusGovernor` state (`minosd.state.get`).
    pub fn list_bubbles(
        &self,
        room_id: Option<&str>,
    ) -> Result<WorkspaceBubblesSnapshot, MinosdError> {
        self.call(
            "minosd.state.get",
            json!({
                "room_id": room_id,
                "include_messages": false,
            }),
        )
    }

    /// Dispatch a launcher [`ParsedIntent`] into either a new persistent background bubble
    /// (`minosd.bubble.create`) or an existing bubble (`minosd.bubble.send`).
    pub fn dispatch_to_bubble(
        &self,
        intent: &ParsedIntent,
        options: BubbleDispatchOptions,
    ) -> Result<BubbleDispatchResult, MinosdError> {
        let prompt = format_intent_prompt(intent);

        if let Some(bubble_id) = options.existing_bubble_id {
            return self.call(
                "minosd.bubble.send",
                json!({
                    "bubble_id": bubble_id,
                    "text": prompt,
                    "source": options.source.as_str(),
                    "lease_ids": options.lease_ids,
                }),
            );
        }

        let title = options
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| derive_bubble_title(intent));

        let mut params = serde_json::Map::new();
        if let Some(room_id) = options.room_id {
            params.insert("room_id".into(), Value::String(room_id));
        }
        params.insert("title".into(), Value::String(title));
        if let Some(harness) = options.harness {
            params.insert("harness".into(), serde_json::to_value(harness)?);
        }
        params.insert("lease_ids".into(), serde_json::to_value(options.lease_ids)?);
        params.insert("focus".into(), Value::Bool(options.focus));
        params.insert("initial_prompt".into(), Value::String(prompt));

        self.call("minosd.bubble.create", Value::Object(params))
    }

    /// Switch the active execution harness (`claude-code`, `codex`, `gemini`, `dsh`, `opencode`, `mock`)
    /// for a specific `bubble_id` (or update the global default when `bubble_id` is `None`),
    /// optionally updating `FocusGovernor` `focus_pct` (`0..=100`).
    pub fn switch_harness(
        &self,
        bubble_id: Option<&str>,
        harness: HarnessKind,
        focus_pct: Option<u8>,
    ) -> Result<HarnessSwitchResult, MinosdError> {
        let mut params = serde_json::Map::new();
        params.insert(
            "bubble_id".into(),
            bubble_id.map(|id| Value::String(id.to_string())).unwrap_or(Value::Null),
        );
        params.insert("harness".into(), serde_json::to_value(harness)?);
        if let Some(pct) = focus_pct {
            params.insert("focus_pct".into(), Value::from(pct.min(100)));
        }
        self.call("minosd.harness.switch", Value::Object(params))
    }

    /// Apply a guarded `UiProfile` patch via `minosd.ui.adapt`.
    pub fn adapt_ui(
        &self,
        reason: &str,
        patch: &UiProfilePatch,
    ) -> Result<UiAdaptResult, MinosdError> {
        let clean_reason = sanitize_ui_reason(reason)?;
        self.call(
            "minosd.ui.adapt",
            json!({
                "reason": clean_reason,
                "patch": patch,
            }),
        )
    }

    /// Synchronize COSMIC desktop theme mode, accent color, and legibility-checked palette into `minosd.ui.adapt`.
    pub fn sync_cosmic_theme(
        &self,
        pref: &CosmicThemePreference,
    ) -> Result<UiAdaptResult, MinosdError> {
        let patch = cosmic_theme_to_ui_patch(pref)?;
        let mode_label = if pref.is_dark { "dark" } else { "light" };
        self.adapt_ui(
            &format!("Sync COSMIC desktop {mode_label} theme and accent preferences"),
            &patch,
        )
    }

    /// Read COSMIC `cosmic-config` files under `xdg_config_home` and synchronize them into `minosd.ui.adapt`.
    pub fn sync_cosmic_theme_from_config_dir(
        &self,
        xdg_config_home: &Path,
    ) -> Result<UiAdaptResult, MinosdError> {
        let pref = CosmicThemePreference::from_cosmic_config_dir(xdg_config_home);
        self.sync_cosmic_theme(&pref)
    }

    /// Resolve an OS-Trusted Approval Gate using its out-of-band cryptographic `confirm_token`.
    pub fn resolve_approval(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
        confirm_token: &str,
    ) -> Result<ApprovalResolveResult, MinosdError> {
        self.call(
            "minosd.approval.resolve",
            json!({
                "approval_id": approval_id,
                "decision": decision,
                "confirm_token": confirm_token,
            }),
        )
    }

    /// Trigger 8-second Hold-to-Pop snapshot detachment (`minosd.bubble.pop`).
    pub fn pop_bubble(&self, bubble_id: &str) -> Result<PopBubbleResult, MinosdError> {
        self.call("minosd.bubble.pop", json!({ "bubble_id": bubble_id }))
    }

    /// Undo a Hold-to-Pop within the 8-second TTL window (`minosd.bubble.restore`).
    pub fn restore_bubble(&self, bubble_id: &str) -> Result<RestoreBubbleResult, MinosdError> {
        self.call("minosd.bubble.restore", json!({ "bubble_id": bubble_id }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::IntentDomain;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::{Arc, Mutex};
    use uxp_mcp_bridge::control::bind_secure_unix_listener;

    fn sample_intent(clean_text: &str, peer: &str, app: Option<&str>, rids: &[&str]) -> ParsedIntent {
        ParsedIntent {
            raw_query: clean_text.into(),
            clean_text: clean_text.into(),
            target_peer: peer.into(),
            pinned_app: app.map(ToString::to_string),
            rids: rids.iter().map(|s| (*s).to_string()).collect(),
            domain: IntentDomain::Fabric,
            suggested_tool: Some("fabric.proc.list".into()),
            requires_confirm: false,
            enter_hint: "↵ Check fabric".into(),
        }
    }

    struct MockMinosdServer {
        root_dir: PathBuf,
        socket_path: PathBuf,
        recorded: Arc<Mutex<Vec<Value>>>,
    }

    impl MockMinosdServer {
        fn spawn<F>(tag: &str, handler: F) -> Self
        where
            F: Fn(&str, &Value) -> Result<Value, (i64, &'static str)> + Send + Sync + 'static,
        {
            let root_dir = std::env::temp_dir().join(format!(
                "md-{}-{}",
                tag,
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root_dir);
            let runtime_dir = ensure_secure_runtime_dir_from(Some(root_dir.to_str().unwrap()), None)
                .expect("create 0700 runtime dir");
            let socket_path = runtime_dir.join("minosd.sock");
            let listener = bind_secure_unix_listener(&socket_path).expect("bind 0600 socket");

            let recorded = Arc::new(Mutex::new(Vec::new()));
            let rec_clone = Arc::clone(&recorded);
            let handler = Arc::new(handler);

            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    let rec = Arc::clone(&rec_clone);
                    let h = Arc::clone(&handler);
                    std::thread::spawn(move || {
                        let Ok(mut writer) = stream.try_clone() else {
                            return;
                        };
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        while let Ok(n) = reader.read_line(&mut line) {
                            if n == 0 {
                                break;
                            }
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                line.clear();
                                continue;
                            }
                            let req: Value = serde_json::from_str(trimmed).expect("valid JSON-RPC");
                            rec.lock().unwrap().push(req.clone());
                            let id = req.get("id").cloned().unwrap_or(Value::Null);
                            let method = req["method"].as_str().unwrap_or_default();
                            let params = &req["params"];
                            let resp = match h(method, params) {
                                Ok(result) => json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": result,
                                }),
                                Err((code, message)) => json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": {
                                        "code": code,
                                        "message": message,
                                    }
                                }),
                            };
                            if writeln!(writer, "{resp}").is_err() || writer.flush().is_err() {
                                break;
                            }
                            line.clear();
                        }
                    });
                }
            });

            Self {
                root_dir,
                socket_path,
                recorded,
            }
        }
    }

    impl Drop for MockMinosdServer {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root_dir);
        }
    }

    #[test]
    fn socket_path_resolution_and_security_reject_tmp_symlinks_and_loose_modes() {
        let base = std::env::temp_dir().join(format!("ms-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // 1. Refuses fallback to /tmp when neither XDG_RUNTIME_DIR nor HOME is set.
        assert!(default_minosd_socket_path_from(None, None, None).is_err());
        assert!(default_minosd_socket_path_from(Some(""), Some(""), Some("")).is_err());

        // 2. Resolves $XDG_RUNTIME_DIR/minos-mcp/minosd.sock inside a 0700 directory.
        let resolved =
            default_minosd_socket_path_from(None, Some(base.to_str().unwrap()), None).unwrap();
        assert_eq!(resolved, base.join("minos-mcp/minosd.sock"));
        let dir_mode = fs::symlink_metadata(base.join("minos-mcp"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);

        // 3. Falls back to $HOME/.local/state/minos-mcp/minosd.sock with 0700 directory.
        let home = base.join("h");
        fs::create_dir_all(&home).unwrap();
        let home_sock =
            default_minosd_socket_path_from(None, None, Some(home.to_str().unwrap())).unwrap();
        assert_eq!(home_sock, home.join(".local/state/minos-mcp/minosd.sock"));

        // 4. Rejects regular file pretending to be minosd.sock.
        let fake_file = base.join("minos-mcp/not-a-sock");
        fs::write(&fake_file, "nope").unwrap();
        fs::set_permissions(&fake_file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(verify_secure_socket_path(&fake_file).is_err());

        // 5. Bind a real socket, verify 0600 passes, then verify 0666, symlink, and 0755 parent all fail!
        let listener = bind_secure_unix_listener(&resolved).unwrap();
        assert!(verify_secure_socket_path(&resolved).is_ok());

        let sym_sock = base.join("minos-mcp/link.sock");
        symlink(&resolved, &sym_sock).unwrap();
        assert!(verify_secure_socket_path(&sym_sock).is_err());

        fs::set_permissions(&resolved, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(verify_secure_socket_path(&resolved).is_err());
        fs::set_permissions(&resolved, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(verify_secure_socket_path(&resolved).is_ok());

        // Loosening parent runtime dir to 0755 must cause client calls to abort before connecting.
        fs::set_permissions(base.join("minos-mcp"), fs::Permissions::from_mode(0o755)).unwrap();
        let client = MinosdClient::new(&resolved);
        assert!(!client.is_available());
        assert!(client.list_bubbles(None).is_err());

        drop(listener);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn jsonrpc_roundtrip_list_dispatch_switch_harness_and_theme_sync() {
        let srv = MockMinosdServer::spawn("rpc", |method, params| match method {
            "minosd.auth" => {
                if params["token"].as_str() == Some("ui-secret-123") {
                    Ok(json!({ "role": "trusted_ui" }))
                } else {
                    Err((-32004, "ERR_PRIVILEGED_UI_ONLY"))
                }
            }
            "minosd.state.get" => Ok(json!({
                "protocol_version": "minosd/v1",
                "revision": 42,
                "active_room_id": "room_system",
                "focused_bubble_id": "bub_active_1",
                "rooms": [
                    {
                        "room_id": "room_system",
                        "title": "MinOS Core",
                        "icon": "cpu",
                        "working_dir": "/home/carlo/Devel/system/minos",
                        "default_rid_scope": ["ux://me/home/Devel/system/minos"],
                        "created_at_ms": 1797700000000u64
                    }
                ],
                "bubbles": [
                    {
                        "bubble_id": "bub_active_1",
                        "room_id": "room_system",
                        "title": "Audit PolicyEngine",
                        "status": "running",
                        "residency": { "tier": "active", "slot_index": 0, "pinned": true },
                        "harness": "claude-code",
                        "model_tier": "deep_focus",
                        "lease_ids": ["lease_1"],
                        "pty_ids": ["pty_1"],
                        "lens_ids": [],
                        "created_at_ms": 1797700001000u64,
                        "last_active_at_ms": 1797700005000u64
                    },
                    {
                        "bubble_id": "bub_sed_2",
                        "room_id": "room_system",
                        "title": "Old notes",
                        "status": "completed",
                        "residency": { "tier": "sediment", "archived_at_ms": 1797700002000u64, "reason": "capacity_overflow" },
                        "harness": "gemini",
                        "model_tier": "fast"
                    }
                ],
                "focus_governor": {
                    "focus_pct": 80,
                    "active_tier": "deep_focus",
                    "default_harness": "claude-code"
                }
            })),
            "minosd.bubble.create" => Ok(json!({
                "revision": 43,
                "bubble_id": "bub_new_9",
                "slot_index": 1,
                "status": "running",
                "evicted_to_sediment": null
            })),
            "minosd.bubble.send" => Ok(json!({
                "revision": 44,
                "bubble_id": params["bubble_id"],
                "message_id": "msg_77",
                "status": "running",
                "harness": "codex",
                "model_tier": "max_reasoning"
            })),
            "minosd.harness.switch" => Ok(json!({
                "revision": 45,
                "bubble_id": params["bubble_id"],
                "harness": params["harness"],
                "focus_governor": {
                    "focus_pct": params["focus_pct"].as_u64().unwrap_or(50),
                    "active_tier": "max_reasoning",
                    "default_harness": "claude-code"
                }
            })),
            "minosd.ui.adapt" => Ok(json!({
                "revision": 46,
                "ui_revision": 4,
                "actor": "user",
                "computed_contrast": {
                    "text_primary_vs_void": 16.1,
                    "text_primary_vs_blended_surface": 17.5,
                    "text_secondary_vs_void": 7.0
                },
                "evicted_to_sediment": []
            })),
            "minosd.ui.guardrail_fail" => Err((-32010, "ERR_GUARDRAIL_CONTRAST")),
            _ => Err((-32601, "METHOD_NOT_FOUND")),
        });

        let client = MinosdClient::new(&srv.socket_path).with_ui_token("ui-secret-123");
        assert!(client.is_available());

        // 1. Query rooms & bubbles
        let snap = client.list_bubbles(Some("room_system")).unwrap();
        assert_eq!(snap.revision, 42);
        assert_eq!(snap.active_room_id, "room_system");
        assert_eq!(snap.rooms.len(), 1);
        assert_eq!(snap.active_bubbles().len(), 1);
        assert_eq!(snap.sediment_bubbles().len(), 1);
        assert_eq!(snap.active_bubbles()[0].harness, HarnessKind::ClaudeCode);
        assert_eq!(snap.sediment_bubbles()[0].model_tier, ModelTier::Fast);

        // 2. Dispatch launcher intent into a new persistent background bubble
        let intent = sample_intent(
            "check nix build progress",
            "builder",
            Some("photocraft"),
            &["ux://me/home/brand/hero.png"],
        );
        let created = client
            .dispatch_to_bubble(
                &intent,
                BubbleDispatchOptions {
                    room_id: Some("room_system".into()),
                    harness: Some(HarnessKind::Dsh),
                    lease_ids: vec!["lease_abc".into()],
                    source: DispatchSource::Launcher,
                    focus: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(created.bubble_id, "bub_new_9");
        assert_eq!(created.slot_index, Some(1));
        assert_eq!(created.status, BubbleStatus::Running);

        // 3. Dispatch follow-up voice intent into an existing bubble
        let sent = client
            .dispatch_to_bubble(
                &sample_intent("summarize the failing test", "local", None, &[]),
                BubbleDispatchOptions {
                    existing_bubble_id: Some("bub_new_9".into()),
                    lease_ids: vec!["lease_abc".into()],
                    source: DispatchSource::Voice,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(sent.bubble_id, "bub_new_9");
        assert_eq!(sent.message_id.as_deref(), Some("msg_77"));
        assert_eq!(sent.harness, Some(HarnessKind::Codex));

        // 4. Switch bubble harness & focus budget
        let switched = client
            .switch_harness(Some("bub_new_9"), HarnessKind::Codex, Some(95))
            .unwrap();
        assert_eq!(switched.bubble_id.as_deref(), Some("bub_new_9"));
        assert_eq!(switched.harness, HarnessKind::Codex);
        assert_eq!(switched.focus_governor.unwrap().focus_pct, 95);

        // 5. Sync COSMIC light theme + custom RON config directory into minosd.ui.adapt
        let cfg_dir = srv.root_dir.join("xdg-config");
        let mode_dir = cfg_dir.join("cosmic/com.system76.CosmicTheme.Mode/v1");
        let light_builder = cfg_dir.join("cosmic/com.system76.CosmicTheme.Light.Builder/v1");
        fs::create_dir_all(&mode_dir).unwrap();
        fs::create_dir_all(&light_builder).unwrap();
        fs::write(mode_dir.join("is_dark"), "false\n").unwrap();
        fs::write(
            light_builder.join("accent"),
            "(red: 0.008, green: 0.518, blue: 0.780, alpha: 1.0)\n",
        )
        .unwrap();

        let ui_res = client.sync_cosmic_theme_from_config_dir(&cfg_dir).unwrap();
        assert_eq!(ui_res.ui_revision, 4);

        // 6. Verify JSON-RPC error surfaces with canonical code
        let rpc_err = client
            .call_raw("minosd.ui.guardrail_fail", json!({}))
            .unwrap_err();
        assert!(matches!(rpc_err, MinosdError::Rpc { code: -32010, .. }));

        // Verify exact wire envelopes recorded by the mock UDS server
        let recorded = srv.recorded.lock().unwrap();
        let create_req = recorded
            .iter()
            .find(|r| r["method"] == "minosd.bubble.create")
            .expect("bubble.create recorded");
        assert_eq!(create_req["jsonrpc"], "2.0");
        assert_eq!(create_req["params"]["harness"], "dsh");
        assert_eq!(create_req["params"]["focus"], false);
        assert_eq!(create_req["params"]["lease_ids"], json!(["lease_abc"]));
        assert!(
            create_req["params"]["initial_prompt"]
                .as_str()
                .unwrap()
                .contains("peer=@builder")
        );

        let ui_req = recorded
            .iter()
            .find(|r| r["method"] == "minosd.ui.adapt")
            .expect("ui.adapt recorded");
        assert_eq!(ui_req["params"]["patch"]["styles"]["theme_mode"], "light");
        assert_eq!(
            ui_req["params"]["patch"]["styles"]["palette"]["accent_primary"],
            "#0284C7"
        );
    }

    #[test]
    fn cosmic_theme_patch_enforces_wcag_aa_contrast_bounds_and_sanitization() {
        // Custom light COSMIC background paired with accidentally light COSMIC text_tint (#F0F4F8)
        // must auto-fallback to high-contrast dark ink (>= 4.5:1) so GuardrailValidator never trips.
        let mut pref = CosmicThemePreference::light(Some("#38bdf8".into()));
        pref.bg_void_hex = Some("#F5F7FA".into());
        pref.surface_glass_hex = Some("#FFFFFF".into());
        pref.text_primary_hex = Some("#F0F4F8".into()); // bad ~1.03:1 contrast vs #F5F7FA!
        pref.text_secondary_hex = Some("#E2E8F0".into()); // bad < 3.0:1 contrast!
        pref.reduced_motion = Some(true);
        pref.font_scale = Some(2.4); // clamped to 1.50

        let patch = cosmic_theme_to_ui_patch(&pref).unwrap();
        let styles = patch.styles.unwrap();
        assert_eq!(styles.theme_mode, Some(ThemeMode::Light));
        assert_eq!(styles.motion.unwrap().reduced_motion, Some(true));
        assert_eq!(styles.typography.unwrap().font_scale, Some(1.50));

        let pal = styles.palette.unwrap();
        assert_eq!(pal.accent_primary.as_deref(), Some("#38BDF8"));
        let bg = parse_hex_rgba(pal.bg_void.as_deref().unwrap()).unwrap();
        let surf = parse_hex_rgba(pal.surface_glass.as_deref().unwrap()).unwrap();
        let pri = parse_hex_rgba(pal.text_primary.as_deref().unwrap()).unwrap();
        let sec = parse_hex_rgba(pal.text_secondary.as_deref().unwrap()).unwrap();
        assert!(contrast_ratio(pri, bg) >= 4.5);
        assert!(contrast_ratio(pri, surf.composite_over(bg, 0.88)) >= 4.5);
        assert!(contrast_ratio(sec, bg) >= 3.0);

        // Translucent bg_void, CSS injection in colors or reason, and NaN font_scale must be rejected.
        let mut bad_alpha = CosmicThemePreference::dark(None);
        bad_alpha.bg_void_hex = Some("#0F131A80".into());
        assert!(cosmic_theme_to_ui_patch(&bad_alpha).is_err());

        let bad_css = CosmicThemePreference::dark(Some("rgb(10,20,30); url(evil)".into()));
        assert!(cosmic_theme_to_ui_patch(&bad_css).is_err());

        let mut bad_nan = CosmicThemePreference::dark(None);
        bad_nan.font_scale = Some(f32::NAN);
        assert!(cosmic_theme_to_ui_patch(&bad_nan).is_err());

        assert!(sanitize_ui_reason("javascript:alert(1)").is_err());
        assert!(sanitize_ui_reason("body { display: none }").is_err());
    }
}
