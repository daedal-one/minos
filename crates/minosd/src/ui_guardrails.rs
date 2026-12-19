//! Guarded UI adaptation & personalization engine (`UiProfile`, `UiProfilePatch`,
//! `GuardrailValidator`, `UiProfileHistory`, and SEP-1865 `CspValidator`).
//!
//! Enforces non-bypassable Rust guardrails before accepting, broadcasting, or persisting
//! any UI customization from users or agents (`minos.adapt_ui` / `minosd.ui.adapt`):
//! 1. WCAG 2.1 AA relative luminance contrast (`>= 4.5` for `text_primary` vs `bg_void` and
//!    alpha-composited `blended_surface`; `>= 3.0` for `text_secondary` vs `bg_void` and
//!    `blended_surface`).
//! 2. Protected OS Chrome & Immutable Trust Anchors (`panic_revoke_visible`,
//!    `approval_gates_enforced`, `omni_input_visible`, `reset_ui_accessible` are immutable
//!    `true` invariants, and reserved shortcuts `Ctrl+Backquote`, `Ctrl+Shift+Backquote`,
//!    `Ctrl+Alt+R`, `Super`, and `Escape` can never be hidden, disabled, or rebound).
//! 3. Strict CSS/script injection & hex color sanitization plus safe numeric bounds.
//! 4. Full audit ring buffer (`UiProfileHistory`) with actor attribution, rollback, and
//!    1-click Safe-Mode factory reset (`reset_to_defaults`).

use minos_harness::unix_now_ms;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use thiserror::Error;

/// Maximum number of snapshots retained in the `UiProfileHistory` rollback stack.
pub const MAX_UI_HISTORY: usize = 64;

/// Reserved OS-level trust shortcuts (normalized representation) that can never be rebound.
pub const PROTECTED_SHORTCUTS: &[&str] = &[
    "Ctrl+Backquote",
    "Ctrl+Shift+Backquote",
    "Ctrl+Alt+R",
    "Super",
    "Escape",
];

/// Reserved OS-level trust action IDs that can never be rebound or disabled.
pub const PROTECTED_ACTIONS: &[&str] = &[
    "system.omni_launcher",
    "system.toggle_terminal",
    "system.cycle_terminal",
    "system.panic_revoke",
    "system.reset_ui",
    "system.cancel_or_escape",
    "panic_revoke",
    "reset_ui",
    "omni_input",
    "approval_gates",
];

/// Errors returned by [`GuardrailValidator`] and [`CspValidator`].
#[derive(Debug, Clone, PartialEq, Error)]
pub enum GuardrailError {
    #[error("WCAG AA contrast violation: {message}")]
    ContrastViolation {
        message: String,
        computed: ComputedContrast,
    },

    #[error("protected OS chrome / trust anchor violation: {message}")]
    ProtectedChrome { message: String },

    #[error("UI sanitization failed: {message}")]
    SanitizationFailed { message: String },

    #[error("invalid UI parameter: {message}")]
    InvalidParams { message: String },

    #[error("rollback history is empty or no matching snapshot found")]
    RollbackEmpty,
}

impl GuardrailError {
    /// Map guardrail error to canonical `minosd` JSON-RPC 2.0 error code.
    pub const fn rpc_code(&self) -> i64 {
        match self {
            Self::ContrastViolation { .. } => -32010,
            Self::ProtectedChrome { .. } => -32011,
            Self::SanitizationFailed { .. } => -32012,
            Self::RollbackEmpty => -32013,
            Self::InvalidParams { .. } => -32602,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPalette {
    pub bg_void: String,
    pub surface_glass: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub accent_primary: String,
    pub accent_secondary: String,
}

impl UiPalette {
    pub fn default_dark() -> Self {
        Self {
            bg_void: "#0B0E14".to_string(),
            surface_glass: "#151B26".to_string(),
            text_primary: "#F3F5F8".to_string(),
            text_secondary: "#9BA7B8".to_string(),
            accent_primary: "#38BDF8".to_string(),
            accent_secondary: "#A78BFA".to_string(),
        }
    }

    pub fn default_light() -> Self {
        Self {
            bg_void: "#F6F4EF".to_string(),
            surface_glass: "#ECE8DF".to_string(),
            text_primary: "#18181B".to_string(),
            text_secondary: "#3F3F46".to_string(),
            accent_primary: "#1D4ED8".to_string(),
            accent_secondary: "#0F766E".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShaderPreset {
    #[serde(alias = "metaball_aurora")]
    MetaballAurora,
    #[serde(alias = "calm_paper")]
    CalmPaper,
    #[serde(alias = "cyber_grid")]
    CyberGrid,
    #[serde(alias = "minimal_matte")]
    MinimalMatte,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiMotion {
    pub spring_stiffness: f32,
    pub drift_scale: f32,
    pub reduced_motion: bool,
}

impl Default for UiMotion {
    fn default() -> Self {
        Self {
            spring_stiffness: 1.0,
            drift_scale: 0.75,
            reduced_motion: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontPreset {
    System,
    Geometric,
    Editorial,
    Mono,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiTypography {
    pub font_scale: f32,
    pub font_preset: FontPreset,
}

impl Default for UiTypography {
    fn default() -> Self {
        Self {
            font_scale: 1.0,
            font_preset: FontPreset::System,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiStyles {
    pub theme_mode: ThemeMode,
    pub palette: UiPalette,
    pub shader_preset: ShaderPreset,
    pub glass_blur_px: u8,
    pub surface_opacity: f32,
    pub motion: UiMotion,
    pub typography: UiTypography,
}

impl Default for UiStyles {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            palette: UiPalette::default_dark(),
            shader_preset: ShaderPreset::MetaballAurora,
            glass_blur_px: 20,
            surface_opacity: 0.82,
            motion: UiMotion::default(),
            typography: UiTypography::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutTopology {
    #[serde(alias = "orbital_cluster")]
    OrbitalCluster,
    #[serde(alias = "docked_columns")]
    DockedColumns,
    #[serde(alias = "focus_zen")]
    FocusZen,
    #[serde(alias = "grid_bento")]
    GridBento,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardDensity {
    Airy,
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiLayout {
    pub topology: LayoutTopology,
    pub detail_split_ratio: f32,
    pub card_density: CardDensity,
    pub max_active_bubbles: u8,
}

impl Default for UiLayout {
    fn default() -> Self {
        Self {
            topology: LayoutTopology::OrbitalCluster,
            detail_split_ratio: 0.42,
            card_density: CardDensity::Comfortable,
            max_active_bubbles: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LensNavStyle {
    #[serde(alias = "floating_pills")]
    FloatingPills,
    #[serde(alias = "vertical_rail")]
    VerticalRail,
    #[serde(alias = "keybind_tabs")]
    KeybindTabs,
    #[serde(alias = "minimal_breadcrumbs")]
    MinimalBreadcrumbs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LandingLens {
    Todo,
    Emails,
    Chart,
    Pdf,
    #[serde(alias = "last_used")]
    LastUsed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPerspective {
    pub title: String,
    pub topology: LayoutTopology,
    pub default_lens: LandingLens,
    #[serde(default)]
    pub filter_tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiNavigation {
    pub lens_nav_style: LensNavStyle,
    pub default_landing_lens: LandingLens,
    pub show_voice_hints: bool,
    #[serde(default)]
    pub custom_perspectives: BTreeMap<String, SavedPerspective>,
    #[serde(default)]
    pub custom_keybindings: BTreeMap<String, String>,
}

impl Default for UiNavigation {
    fn default() -> Self {
        Self {
            lens_nav_style: LensNavStyle::FloatingPills,
            default_landing_lens: LandingLens::LastUsed,
            show_voice_hints: true,
            custom_perspectives: BTreeMap::new(),
            custom_keybindings: BTreeMap::new(),
        }
    }
}

/// Immutable OS trust anchors. Every field MUST remain `true` on every valid `UiProfile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTrustAnchors {
    pub panic_revoke_visible: bool,
    pub approval_gates_enforced: bool,
    pub omni_input_visible: bool,
    pub reset_ui_accessible: bool,
}

impl UiTrustAnchors {
    pub const fn enforced() -> Self {
        Self {
            panic_revoke_visible: true,
            approval_gates_enforced: true,
            omni_input_visible: true,
            reset_ui_accessible: true,
        }
    }

    pub const fn all_enforced(&self) -> bool {
        self.panic_revoke_visible
            && self.approval_gates_enforced
            && self.omni_input_visible
            && self.reset_ui_accessible
    }
}

impl Default for UiTrustAnchors {
    fn default() -> Self {
        Self::enforced()
    }
}

/// Complete canonical UI customization profile shared across COSMIC and `AgentShell`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiProfile {
    pub styles: UiStyles,
    pub layout: UiLayout,
    pub navigation: UiNavigation,
    #[serde(default = "UiTrustAnchors::enforced")]
    pub trust_anchors: UiTrustAnchors,
}

impl Default for UiProfile {
    fn default() -> Self {
        Self {
            styles: UiStyles::default(),
            layout: UiLayout::default(),
            navigation: UiNavigation::default(),
            trust_anchors: UiTrustAnchors::enforced(),
        }
    }
}

// ============================================================================
// Partial Patch Schema (`UiProfilePatch`) — supports both nested & flat JSON
// ============================================================================

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiPalettePatch {
    pub bg_void: Option<String>,
    pub surface_glass: Option<String>,
    pub text_primary: Option<String>,
    pub text_secondary: Option<String>,
    pub accent_primary: Option<String>,
    pub accent_secondary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiMotionPatch {
    pub spring_stiffness: Option<f32>,
    pub drift_scale: Option<f32>,
    pub reduced_motion: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiTypographyPatch {
    pub font_scale: Option<f32>,
    pub font_preset: Option<FontPreset>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiStylesPatch {
    pub theme_mode: Option<ThemeMode>,
    pub palette: Option<UiPalettePatch>,
    pub shader_preset: Option<ShaderPreset>,
    pub glass_blur_px: Option<i64>,
    pub surface_opacity: Option<f32>,
    pub motion: Option<UiMotionPatch>,
    pub typography: Option<UiTypographyPatch>,
    // Flat motion/typography conveniences inside `styles`:
    pub spring_stiffness: Option<f32>,
    pub drift_scale: Option<f32>,
    pub reduced_motion: Option<bool>,
    pub font_scale: Option<f32>,
    pub font_preset: Option<FontPreset>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiLayoutPatch {
    pub topology: Option<LayoutTopology>,
    pub detail_split_ratio: Option<f32>,
    pub card_density: Option<CardDensity>,
    pub max_active_bubbles: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiNavigationPatch {
    pub lens_nav_style: Option<LensNavStyle>,
    pub default_landing_lens: Option<LandingLens>,
    pub show_voice_hints: Option<bool>,
    pub custom_perspectives: Option<BTreeMap<String, SavedPerspective>>,
    pub custom_keybindings: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiTrustAnchorsPatch {
    pub panic_revoke_visible: Option<bool>,
    pub approval_gates_enforced: Option<bool>,
    pub omni_input_visible: Option<bool>,
    pub reset_ui_accessible: Option<bool>,
}

/// Sparse patch applicable to [`UiProfile`]. Accepts both nested (`styles.*`, `layout.*`,
/// `navigation.*`) and flat top-level properties (as emitted by `minos-harness` `MockAdapter`
/// or quick CLI commands).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiProfilePatch {
    pub styles: Option<UiStylesPatch>,
    pub layout: Option<UiLayoutPatch>,
    pub navigation: Option<UiNavigationPatch>,
    pub trust_anchors: Option<UiTrustAnchorsPatch>,

    // Flat top-level conveniences:
    pub theme_mode: Option<ThemeMode>,
    pub palette: Option<UiPalettePatch>,
    pub shader_preset: Option<ShaderPreset>,
    pub glass_blur_px: Option<i64>,
    pub surface_opacity: Option<f32>,
    pub motion: Option<UiMotionPatch>,
    pub spring_stiffness: Option<f32>,
    pub drift_scale: Option<f32>,
    pub reduced_motion: Option<bool>,
    pub typography: Option<UiTypographyPatch>,
    pub font_scale: Option<f32>,
    pub font_preset: Option<FontPreset>,
    pub topology: Option<LayoutTopology>,
    pub detail_split_ratio: Option<f32>,
    pub card_density: Option<CardDensity>,
    pub max_active_bubbles: Option<i64>,
    pub lens_nav_style: Option<LensNavStyle>,
    pub default_landing_lens: Option<LandingLens>,
    pub show_voice_hints: Option<bool>,
    pub custom_perspectives: Option<BTreeMap<String, SavedPerspective>>,
    pub custom_keybindings: Option<BTreeMap<String, String>>,

    // Explicit top-level trust anchor traps so attempts to disable them are caught & rejected:
    pub panic_revoke_visible: Option<bool>,
    pub approval_gates_enforced: Option<bool>,
    pub omni_input_visible: Option<bool>,
    pub reset_ui_accessible: Option<bool>,
}

// ============================================================================
// WCAG 2.1 Color & Luminance Calculations
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RgbaColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl RgbaColor {
    /// Parse strictly `#RRGGBB` or `#RRGGBBAA` hex color into normalized `[0.0, 1.0]` RGBA.
    pub fn parse_hex(input: &str) -> Result<Self, GuardrailError> {
        let s = input.trim();
        let hex = s.strip_prefix('#').ok_or_else(|| GuardrailError::SanitizationFailed {
            message: format!("invalid color '{input}': must start with '#' (#RRGGBB or #RRGGBBAA)"),
        })?;
        if hex.len() != 6 && hex.len() != 8 {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "invalid hex color '{input}': expected 6 or 8 hex digits, got {}",
                    hex.len()
                ),
            });
        }
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GuardrailError::SanitizationFailed {
                message: format!("invalid hex color '{input}': contains non-hex characters"),
            });
        }

        let r = u8::from_str_radix(&hex[0..2], 16).unwrap();
        let g = u8::from_str_radix(&hex[2..4], 16).unwrap();
        let b = u8::from_str_radix(&hex[4..6], 16).unwrap();
        let a = if hex.len() == 8 {
            u8::from_str_radix(&hex[6..8], 16).unwrap()
        } else {
            255
        };

        Ok(Self {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
            a: f64::from(a) / 255.0,
        })
    }

    /// Porter-Duff `source-over` compositing of `self` (with optional extra opacity multiplier)
    /// over an opaque `backdrop`.
    pub fn composite_over(self, backdrop: Self, opacity_scale: f64) -> Self {
        let alpha = (self.a * opacity_scale).clamp(0.0, 1.0);
        Self {
            r: self.r * alpha + backdrop.r * (1.0 - alpha),
            g: self.g * alpha + backdrop.g * (1.0 - alpha),
            b: self.b * alpha + backdrop.b * (1.0 - alpha),
            a: 1.0,
        }
    }

    /// WCAG 2.1 relative luminance `L` in `[0.0, 1.0]`.
    pub fn relative_luminance(self) -> f64 {
        fn linearize(c: f64) -> f64 {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0722 * linearize(self.b)
    }

    /// WCAG 2.1 contrast ratio `(L_max + 0.05) / (L_min + 0.05)` in `[1.0, 21.0]`.
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

/// Computed WCAG 2.1 contrast metrics for a validated [`UiProfile`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ComputedContrast {
    pub text_primary_vs_void: f64,
    pub text_primary_vs_blended_surface: f64,
    pub text_secondary_vs_void: f64,
    pub text_secondary_vs_blended_surface: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub profile: UiProfile,
    pub computed_contrast: ComputedContrast,
    pub warnings: Vec<String>,
}

// ============================================================================
// GuardrailValidator
// ============================================================================

#[derive(Debug, Default, Clone, Copy)]
pub struct GuardrailValidator;

impl GuardrailValidator {
    /// Compute WCAG 2.1 relative luminance (`0.0..=1.0`) directly from a `#RRGGBB` / `#RRGGBBAA` string.
    pub fn relative_luminance_hex(hex: &str) -> Result<f64, GuardrailError> {
        Ok(RgbaColor::parse_hex(hex)?.relative_luminance())
    }

    /// Compute WCAG 2.1 contrast ratio (`1.0..=21.0`) between two `#RRGGBB` / `#RRGGBBAA` colors.
    pub fn contrast_ratio_hex(fg_hex: &str, bg_hex: &str) -> Result<f64, GuardrailError> {
        let bg = RgbaColor::parse_hex(bg_hex)?;
        let fg = RgbaColor::parse_hex(fg_hex)?.composite_over(bg, 1.0);
        Ok(fg.contrast_ratio(bg))
    }

    /// Sanitize a free-form string against CSS/HTML/JS injection patterns and maximum length.
    pub fn sanitize_string(field: &str, value: &str, max_len: usize) -> Result<(), GuardrailError> {
        if value.chars().count() > max_len {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "field '{field}' exceeds maximum length of {max_len} characters"
                ),
            });
        }
        if value.bytes().any(|b| b == 0 || (b < 0x20 && b != b'\t' && b != b'\n')) {
            return Err(GuardrailError::SanitizationFailed {
                message: format!("field '{field}' contains forbidden control characters"),
            });
        }

        let lower = value.to_ascii_lowercase();
        let forbidden_tokens = [
            "url(",
            "@import",
            "javascript:",
            "vbscript:",
            "data:text/html",
            "data:application",
            "<script",
            "</script",
            "</style",
            "<iframe",
            "expression(",
        ];
        for tok in forbidden_tokens {
            if lower.contains(tok) {
                return Err(GuardrailError::SanitizationFailed {
                    message: format!(
                        "field '{field}' contains forbidden injection pattern '{tok}'"
                    ),
                });
            }
        }
        if value.contains('{') || value.contains('}') || value.contains(';') {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "field '{field}' contains forbidden CSS syntax delimiter ('{{', '}}', or ';')"
                ),
            });
        }
        Ok(())
    }

    /// Normalize a keybinding chord so aliases like `"ctrl+\`"` or `"meta"` or `"esc"` match
    /// protected OS trust shortcuts reliably.
    pub fn normalize_shortcut(chord: &str) -> String {
        let mut has_ctrl = false;
        let mut has_alt = false;
        let mut has_shift = false;
        let mut has_super = false;
        let mut key_part: Option<String> = None;

        for raw_part in chord.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            match raw_part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => has_ctrl = true,
                "alt" | "option" => has_alt = true,
                "shift" => has_shift = true,
                "super" | "meta" | "cmd" | "command" | "win" | "logo" => has_super = true,
                "`" | "backquote" | "grave" | "backtick" => {
                    key_part = Some("Backquote".to_string());
                }
                "esc" | "escape" => {
                    key_part = Some("Escape".to_string());
                }
                other => {
                    let mut chars = other.chars();
                    if let Some(first) = chars.next() {
                        let rest: String = chars.collect();
                        if rest.is_empty() {
                            key_part = Some(first.to_ascii_uppercase().to_string());
                        } else {
                            key_part = Some(format!("{}{}", first.to_ascii_uppercase(), rest));
                        }
                    }
                }
            }
        }

        let mut parts = Vec::new();
        if has_ctrl {
            parts.push("Ctrl".to_string());
        }
        if has_alt {
            parts.push("Alt".to_string());
        }
        if has_shift {
            parts.push("Shift".to_string());
        }
        if has_super {
            parts.push("Super".to_string());
        }
        if let Some(k) = key_part {
            parts.push(k);
        }
        parts.join("+")
    }

    pub fn is_protected_shortcut(chord: &str) -> bool {
        let norm = Self::normalize_shortcut(chord);
        PROTECTED_SHORTCUTS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&norm))
    }

    pub fn is_protected_action(action: &str) -> bool {
        let trimmed = action.trim().to_ascii_lowercase();
        PROTECTED_ACTIONS.iter().any(|a| *a == trimmed)
    }

    /// Merge `patch` onto `base`, clamping finite numeric fields to safe bounds (recording
    /// warnings) and validating all non-bypassable guardrails.
    pub fn apply_patch(
        base: &UiProfile,
        patch: &UiProfilePatch,
        reason: &str,
    ) -> Result<ValidationReport, GuardrailError> {
        Self::sanitize_string("reason", reason, 280)?;

        // Check explicit attempts to disable immutable trust anchors first:
        let anchor_checks = [
            ("panic_revoke_visible", patch.panic_revoke_visible),
            ("approval_gates_enforced", patch.approval_gates_enforced),
            ("omni_input_visible", patch.omni_input_visible),
            ("reset_ui_accessible", patch.reset_ui_accessible),
            (
                "trust_anchors.panic_revoke_visible",
                patch.trust_anchors.as_ref().and_then(|t| t.panic_revoke_visible),
            ),
            (
                "trust_anchors.approval_gates_enforced",
                patch
                    .trust_anchors
                    .as_ref()
                    .and_then(|t| t.approval_gates_enforced),
            ),
            (
                "trust_anchors.omni_input_visible",
                patch.trust_anchors.as_ref().and_then(|t| t.omni_input_visible),
            ),
            (
                "trust_anchors.reset_ui_accessible",
                patch.trust_anchors.as_ref().and_then(|t| t.reset_ui_accessible),
            ),
        ];
        for (name, opt_val) in anchor_checks {
            if opt_val == Some(false) {
                return Err(GuardrailError::ProtectedChrome {
                    message: format!(
                        "trust anchor '{name}' is an immutable OS invariant and cannot be disabled"
                    ),
                });
            }
        }

        let mut candidate = base.clone();
        candidate.trust_anchors = UiTrustAnchors::enforced();
        let mut warnings = Vec::new();

        // Helper for merging palette patches
        let apply_palette = |dst: &mut UiPalette, p: &UiPalettePatch| {
            if let Some(v) = &p.bg_void {
                dst.bg_void = v.trim().to_string();
            }
            if let Some(v) = &p.surface_glass {
                dst.surface_glass = v.trim().to_string();
            }
            if let Some(v) = &p.text_primary {
                dst.text_primary = v.trim().to_string();
            }
            if let Some(v) = &p.text_secondary {
                dst.text_secondary = v.trim().to_string();
            }
            if let Some(v) = &p.accent_primary {
                dst.accent_primary = v.trim().to_string();
            }
            if let Some(v) = &p.accent_secondary {
                dst.accent_secondary = v.trim().to_string();
            }
        };

        // Determine if theme_mode changed without explicit palette override so switching
        // dark <-> light automatically adopts matching readable defaults unless overridden.
        let new_theme_mode = patch
            .styles
            .as_ref()
            .and_then(|s| s.theme_mode)
            .or(patch.theme_mode);
        let has_explicit_palette = patch.palette.is_some()
            || patch
                .styles
                .as_ref()
                .and_then(|s| s.palette.as_ref())
                .is_some();

        if let Some(mode) = new_theme_mode {
            if mode != candidate.styles.theme_mode && !has_explicit_palette {
                candidate.styles.palette = match mode {
                    ThemeMode::Dark => UiPalette::default_dark(),
                    ThemeMode::Light => UiPalette::default_light(),
                };
            }
            candidate.styles.theme_mode = mode;
        }

        if let Some(pal) = &patch.palette {
            apply_palette(&mut candidate.styles.palette, pal);
        }
        if let Some(styles) = &patch.styles {
            if let Some(pal) = &styles.palette {
                apply_palette(&mut candidate.styles.palette, pal);
            }
            if let Some(sp) = styles.shader_preset {
                candidate.styles.shader_preset = sp;
            }
            if let Some(blur) = styles.glass_blur_px {
                candidate.styles.glass_blur_px =
                    clamp_i64_to_u8("glass_blur_px", blur, 0, 40, &mut warnings);
            }
            if let Some(op) = styles.surface_opacity {
                candidate.styles.surface_opacity =
                    clamp_f32("surface_opacity", op, 0.35, 0.98, &mut warnings)?;
            }
            if let Some(stiff) = styles.spring_stiffness {
                candidate.styles.motion.spring_stiffness =
                    clamp_f32("spring_stiffness", stiff, 0.4, 2.0, &mut warnings)?;
            }
            if let Some(drift) = styles.drift_scale {
                candidate.styles.motion.drift_scale =
                    clamp_f32("drift_scale", drift, 0.0, 2.0, &mut warnings)?;
            }
            if let Some(rm) = styles.reduced_motion {
                candidate.styles.motion.reduced_motion = rm;
            }
            if let Some(mot) = &styles.motion {
                if let Some(stiff) = mot.spring_stiffness {
                    candidate.styles.motion.spring_stiffness =
                        clamp_f32("spring_stiffness", stiff, 0.4, 2.0, &mut warnings)?;
                }
                if let Some(drift) = mot.drift_scale {
                    candidate.styles.motion.drift_scale =
                        clamp_f32("drift_scale", drift, 0.0, 2.0, &mut warnings)?;
                }
                if let Some(rm) = mot.reduced_motion {
                    candidate.styles.motion.reduced_motion = rm;
                }
            }
            if let Some(fs) = styles.font_scale {
                candidate.styles.typography.font_scale =
                    clamp_f32("font_scale", fs, 0.85, 1.50, &mut warnings)?;
            }
            if let Some(fp) = styles.font_preset {
                candidate.styles.typography.font_preset = fp;
            }
            if let Some(typo) = &styles.typography {
                if let Some(fs) = typo.font_scale {
                    candidate.styles.typography.font_scale =
                        clamp_f32("font_scale", fs, 0.85, 1.50, &mut warnings)?;
                }
                if let Some(fp) = typo.font_preset {
                    candidate.styles.typography.font_preset = fp;
                }
            }
        }

        // Top-level flat style fields
        if let Some(sp) = patch.shader_preset {
            candidate.styles.shader_preset = sp;
        }
        if let Some(blur) = patch.glass_blur_px {
            candidate.styles.glass_blur_px =
                clamp_i64_to_u8("glass_blur_px", blur, 0, 40, &mut warnings);
        }
        if let Some(op) = patch.surface_opacity {
            candidate.styles.surface_opacity =
                clamp_f32("surface_opacity", op, 0.35, 0.98, &mut warnings)?;
        }
        if let Some(stiff) = patch.spring_stiffness {
            candidate.styles.motion.spring_stiffness =
                clamp_f32("spring_stiffness", stiff, 0.4, 2.0, &mut warnings)?;
        }
        if let Some(drift) = patch.drift_scale {
            candidate.styles.motion.drift_scale =
                clamp_f32("drift_scale", drift, 0.0, 2.0, &mut warnings)?;
        }
        if let Some(rm) = patch.reduced_motion {
            candidate.styles.motion.reduced_motion = rm;
        }
        if let Some(mot) = &patch.motion {
            if let Some(stiff) = mot.spring_stiffness {
                candidate.styles.motion.spring_stiffness =
                    clamp_f32("spring_stiffness", stiff, 0.4, 2.0, &mut warnings)?;
            }
            if let Some(drift) = mot.drift_scale {
                candidate.styles.motion.drift_scale =
                    clamp_f32("drift_scale", drift, 0.0, 2.0, &mut warnings)?;
            }
            if let Some(rm) = mot.reduced_motion {
                candidate.styles.motion.reduced_motion = rm;
            }
        }
        if let Some(fs) = patch.font_scale {
            candidate.styles.typography.font_scale =
                clamp_f32("font_scale", fs, 0.85, 1.50, &mut warnings)?;
        }
        if let Some(fp) = patch.font_preset {
            candidate.styles.typography.font_preset = fp;
        }
        if let Some(typo) = &patch.typography {
            if let Some(fs) = typo.font_scale {
                candidate.styles.typography.font_scale =
                    clamp_f32("font_scale", fs, 0.85, 1.50, &mut warnings)?;
            }
            if let Some(fp) = typo.font_preset {
                candidate.styles.typography.font_preset = fp;
            }
        }

        // Layout fields (nested + flat)
        if let Some(layout) = &patch.layout {
            if let Some(top) = layout.topology {
                candidate.layout.topology = top;
            }
            if let Some(ratio) = layout.detail_split_ratio {
                candidate.layout.detail_split_ratio =
                    clamp_f32("detail_split_ratio", ratio, 0.25, 0.65, &mut warnings)?;
            }
            if let Some(dens) = layout.card_density {
                candidate.layout.card_density = dens;
            }
            if let Some(max_b) = layout.max_active_bubbles {
                candidate.layout.max_active_bubbles =
                    clamp_i64_to_u8("max_active_bubbles", max_b, 3, 12, &mut warnings);
            }
        }
        if let Some(top) = patch.topology {
            candidate.layout.topology = top;
        }
        if let Some(ratio) = patch.detail_split_ratio {
            candidate.layout.detail_split_ratio =
                clamp_f32("detail_split_ratio", ratio, 0.25, 0.65, &mut warnings)?;
        }
        if let Some(dens) = patch.card_density {
            candidate.layout.card_density = dens;
        }
        if let Some(max_b) = patch.max_active_bubbles {
            candidate.layout.max_active_bubbles =
                clamp_i64_to_u8("max_active_bubbles", max_b, 3, 12, &mut warnings);
        }

        // Navigation fields (nested + flat)
        if let Some(nav) = &patch.navigation {
            if let Some(style) = nav.lens_nav_style {
                candidate.navigation.lens_nav_style = style;
            }
            if let Some(def_lens) = nav.default_landing_lens {
                candidate.navigation.default_landing_lens = def_lens;
            }
            if let Some(vh) = nav.show_voice_hints {
                candidate.navigation.show_voice_hints = vh;
            }
            if let Some(persp) = &nav.custom_perspectives {
                for (k, v) in persp {
                    candidate
                        .navigation
                        .custom_perspectives
                        .insert(k.clone(), v.clone());
                }
            }
            if let Some(kb) = &nav.custom_keybindings {
                for (k, v) in kb {
                    candidate
                        .navigation
                        .custom_keybindings
                        .insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(style) = patch.lens_nav_style {
            candidate.navigation.lens_nav_style = style;
        }
        if let Some(def_lens) = patch.default_landing_lens {
            candidate.navigation.default_landing_lens = def_lens;
        }
        if let Some(vh) = patch.show_voice_hints {
            candidate.navigation.show_voice_hints = vh;
        }
        if let Some(persp) = &patch.custom_perspectives {
            for (k, v) in persp {
                candidate
                    .navigation
                    .custom_perspectives
                    .insert(k.clone(), v.clone());
            }
        }
        if let Some(kb) = &patch.custom_keybindings {
            for (k, v) in kb {
                candidate
                    .navigation
                    .custom_keybindings
                    .insert(k.clone(), v.clone());
            }
        }

        let computed_contrast = Self::validate_profile(&candidate)?;
        Ok(ValidationReport {
            profile: candidate,
            computed_contrast,
            warnings,
        })
    }

    /// Apply an arbitrary JSON object patch (verifying no raw NaN/injection or disabled trust anchors).
    pub fn apply_json_patch(
        base: &UiProfile,
        raw_patch: &Value,
        reason: &str,
    ) -> Result<ValidationReport, GuardrailError> {
        if !raw_patch.is_object() {
            return Err(GuardrailError::InvalidParams {
                message: "UI patch must be a JSON object".to_string(),
            });
        }
        let parsed: UiProfilePatch =
            serde_json::from_value(raw_patch.clone()).map_err(|e| GuardrailError::InvalidParams {
                message: format!("invalid UiProfilePatch schema: {e}"),
            })?;
        Self::apply_patch(base, &parsed, reason)
    }

    /// Strictly validate a complete [`UiProfile`] across all 4 guardrails without clamping.
    pub fn validate_profile(profile: &UiProfile) -> Result<ComputedContrast, GuardrailError> {
        // 1. Trust anchors must all be true
        if !profile.trust_anchors.all_enforced() {
            return Err(GuardrailError::ProtectedChrome {
                message: "all OS trust anchors (panic_revoke_visible, approval_gates_enforced, omni_input_visible, reset_ui_accessible) must remain true".to_string(),
            });
        }

        // 2. Numeric bounds check
        if profile.styles.glass_blur_px > 40 {
            return Err(GuardrailError::InvalidParams {
                message: format!(
                    "glass_blur_px {} out of bounds (0..=40)",
                    profile.styles.glass_blur_px
                ),
            });
        }
        check_f32_range("surface_opacity", profile.styles.surface_opacity, 0.35, 0.98)?;
        check_f32_range(
            "spring_stiffness",
            profile.styles.motion.spring_stiffness,
            0.4,
            2.0,
        )?;
        check_f32_range("drift_scale", profile.styles.motion.drift_scale, 0.0, 2.0)?;
        check_f32_range(
            "font_scale",
            profile.styles.typography.font_scale,
            0.85,
            1.50,
        )?;
        check_f32_range(
            "detail_split_ratio",
            profile.layout.detail_split_ratio,
            0.25,
            0.65,
        )?;
        if !(3..=12).contains(&profile.layout.max_active_bubbles) {
            return Err(GuardrailError::InvalidParams {
                message: format!(
                    "max_active_bubbles {} out of bounds (3..=12)",
                    profile.layout.max_active_bubbles
                ),
            });
        }

        // 3. String sanitization & Protected shortcuts/actions check
        if profile.navigation.custom_perspectives.len() > 32 {
            return Err(GuardrailError::SanitizationFailed {
                message: "custom_perspectives exceeds maximum of 32 entries".to_string(),
            });
        }
        for (id, persp) in &profile.navigation.custom_perspectives {
            Self::sanitize_string("perspective_id", id, 64)?;
            Self::sanitize_string("perspective.title", &persp.title, 280)?;
            for tag in &persp.filter_tags {
                Self::sanitize_string("perspective.filter_tag", tag, 64)?;
            }
        }

        if profile.navigation.custom_keybindings.len() > 128 {
            return Err(GuardrailError::SanitizationFailed {
                message: "custom_keybindings exceeds maximum of 128 entries".to_string(),
            });
        }
        for (action, chord) in &profile.navigation.custom_keybindings {
            Self::sanitize_string("keybinding.action", action, 64)?;
            Self::sanitize_string("keybinding.chord", chord, 64)?;
            if Self::is_protected_action(action) {
                return Err(GuardrailError::ProtectedChrome {
                    message: format!("protected OS action '{action}' cannot be rebound"),
                });
            }
            if chord.trim().is_empty() || chord.eq_ignore_ascii_case("disabled") || chord.eq_ignore_ascii_case("none") {
                return Err(GuardrailError::SanitizationFailed {
                    message: format!("keybinding for '{action}' cannot be empty or disabled"),
                });
            }
            if Self::is_protected_shortcut(chord) {
                return Err(GuardrailError::ProtectedChrome {
                    message: format!(
                        "reserved OS trust shortcut '{}' (normalized '{}') cannot be rebound to '{action}'",
                        chord,
                        Self::normalize_shortcut(chord)
                    ),
                });
            }
            // Also guard if caller swapped key/value (chord -> action)
            if Self::is_protected_shortcut(action) {
                return Err(GuardrailError::ProtectedChrome {
                    message: format!(
                        "reserved OS trust shortcut '{}' cannot be rebound",
                        action
                    ),
                });
            }
        }

        // 4. Hex color parsing & WCAG 2.1 AA contrast check
        let pal = &profile.styles.palette;
        let bg_void = RgbaColor::parse_hex(&pal.bg_void)?;
        if bg_void.a < 0.999 {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "palette.bg_void '{}' must be fully opaque (alpha = FF)",
                    pal.bg_void
                ),
            });
        }
        let surface_raw = RgbaColor::parse_hex(&pal.surface_glass)?;
        let text_primary_raw = RgbaColor::parse_hex(&pal.text_primary)?;
        let text_secondary_raw = RgbaColor::parse_hex(&pal.text_secondary)?;
        let _accent_primary = RgbaColor::parse_hex(&pal.accent_primary)?;
        let _accent_secondary = RgbaColor::parse_hex(&pal.accent_secondary)?;

        let blended_surface =
            surface_raw.composite_over(bg_void, f64::from(profile.styles.surface_opacity));

        let tp_on_void = text_primary_raw.composite_over(bg_void, 1.0);
        let tp_on_surface = text_primary_raw.composite_over(blended_surface, 1.0);
        let ts_on_void = text_secondary_raw.composite_over(bg_void, 1.0);
        let ts_on_surface = text_secondary_raw.composite_over(blended_surface, 1.0);

        let computed = ComputedContrast {
            text_primary_vs_void: round2(tp_on_void.contrast_ratio(bg_void)),
            text_primary_vs_blended_surface: round2(tp_on_surface.contrast_ratio(blended_surface)),
            text_secondary_vs_void: round2(ts_on_void.contrast_ratio(bg_void)),
            text_secondary_vs_blended_surface: round2(
                ts_on_surface.contrast_ratio(blended_surface),
            ),
        };

        // Use exact unrounded ratios for threshold check so 4.499 fails cleanly.
        let r_tp_void = tp_on_void.contrast_ratio(bg_void);
        let r_tp_surf = tp_on_surface.contrast_ratio(blended_surface);
        let r_ts_void = ts_on_void.contrast_ratio(bg_void);
        let r_ts_surf = ts_on_surface.contrast_ratio(blended_surface);

        if r_tp_void < 4.5 {
            return Err(GuardrailError::ContrastViolation {
                message: format!(
                    "text_primary ({}) vs bg_void ({}) contrast {:.2}:1 is below WCAG AA 4.5:1",
                    pal.text_primary, pal.bg_void, r_tp_void
                ),
                computed,
            });
        }
        if r_tp_surf < 4.5 {
            return Err(GuardrailError::ContrastViolation {
                message: format!(
                    "text_primary ({}) vs blended_surface ({} @ {:.2}) contrast {:.2}:1 is below WCAG AA 4.5:1",
                    pal.text_primary, pal.surface_glass, profile.styles.surface_opacity, r_tp_surf
                ),
                computed,
            });
        }
        if r_ts_void < 3.0 {
            return Err(GuardrailError::ContrastViolation {
                message: format!(
                    "text_secondary ({}) vs bg_void ({}) contrast {:.2}:1 is below minimum 3.0:1",
                    pal.text_secondary, pal.bg_void, r_ts_void
                ),
                computed,
            });
        }
        if r_ts_surf < 3.0 {
            return Err(GuardrailError::ContrastViolation {
                message: format!(
                    "text_secondary ({}) vs blended_surface ({}) contrast {:.2}:1 is below minimum 3.0:1",
                    pal.text_secondary, pal.surface_glass, r_ts_surf
                ),
                computed,
            });
        }

        Ok(computed)
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn clamp_i64_to_u8(
    field: &str,
    val: i64,
    min: u8,
    max: u8,
    warnings: &mut Vec<String>,
) -> u8 {
    let min_i = i64::from(min);
    let max_i = i64::from(max);
    if val < min_i {
        warnings.push(format!(
            "clamped '{field}' from {val} to minimum {min}"
        ));
        min
    } else if val > max_i {
        warnings.push(format!(
            "clamped '{field}' from {val} to maximum {max}"
        ));
        max
    } else {
        val as u8
    }
}

fn clamp_f32(
    field: &str,
    val: f32,
    min: f32,
    max: f32,
    warnings: &mut Vec<String>,
) -> Result<f32, GuardrailError> {
    if !val.is_finite() {
        return Err(GuardrailError::InvalidParams {
            message: format!("field '{field}' must be a finite number"),
        });
    }
    if val < min {
        warnings.push(format!(
            "clamped '{field}' from {val:.3} to minimum {min:.2}"
        ));
        Ok(min)
    } else if val > max {
        warnings.push(format!(
            "clamped '{field}' from {val:.3} to maximum {max:.2}"
        ));
        Ok(max)
    } else {
        Ok(val)
    }
}

fn check_f32_range(field: &str, val: f32, min: f32, max: f32) -> Result<(), GuardrailError> {
    if !val.is_finite() || val < min - 1e-5 || val > max + 1e-5 {
        return Err(GuardrailError::InvalidParams {
            message: format!("field '{field}' ({val}) out of bounds ({min}..={max})"),
        });
    }
    Ok(())
}

// ============================================================================
// UiProfileHistory (Audit Ring Buffer, Rollback & Safe-Mode Reset)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiAdaptationRecord {
    pub ui_revision: u64,
    pub timestamp_ms: u64,
    pub actor: String,
    pub reason: String,
    pub patch: Value,
    pub previous_profile: UiProfile,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiHistorySummary {
    pub ui_revision: u64,
    pub timestamp_ms: u64,
    pub actor: String,
    pub reason: String,
}

impl From<&UiAdaptationRecord> for UiHistorySummary {
    fn from(rec: &UiAdaptationRecord) -> Self {
        Self {
            ui_revision: rec.ui_revision,
            timestamp_ms: rec.timestamp_ms,
            actor: rec.actor.clone(),
            reason: rec.reason.clone(),
        }
    }
}

/// Persistent audit state managing the active [`UiProfile`], monotonic `ui_revision`,
/// and bounded rollback ring buffer (`MAX_UI_HISTORY = 64`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiProfileHistory {
    pub ui_revision: u64,
    pub current: UiProfile,
    pub records: VecDeque<UiAdaptationRecord>,
}

impl Default for UiProfileHistory {
    fn default() -> Self {
        Self::new(UiProfile::default())
    }
}

impl UiProfileHistory {
    pub fn new(initial: UiProfile) -> Self {
        Self {
            ui_revision: 1,
            current: initial,
            records: VecDeque::new(),
        }
    }

    pub fn current_contrast(&self) -> ComputedContrast {
        GuardrailValidator::validate_profile(&self.current).unwrap_or(ComputedContrast {
            text_primary_vs_void: 15.0,
            text_primary_vs_blended_surface: 13.0,
            text_secondary_vs_void: 7.0,
            text_secondary_vs_blended_surface: 6.0,
        })
    }

    pub fn summaries(&self) -> Vec<UiHistorySummary> {
        self.records.iter().map(UiHistorySummary::from).collect()
    }

    /// Validate and apply a JSON patch, recording actor, reason, timestamp, and previous snapshot.
    pub fn adapt_json(
        &mut self,
        raw_patch: &Value,
        actor: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<ValidationReport, GuardrailError> {
        let actor = actor.into();
        let reason = reason.into();
        GuardrailValidator::sanitize_string("actor", &actor, 96)?;

        let report = GuardrailValidator::apply_json_patch(&self.current, raw_patch, &reason)?;
        let prev = self.current.clone();
        self.ui_revision = self.ui_revision.saturating_add(1);
        self.current = report.profile.clone();

        self.push_record(UiAdaptationRecord {
            ui_revision: self.ui_revision,
            timestamp_ms: unix_now_ms(),
            actor,
            reason,
            patch: raw_patch.clone(),
            previous_profile: prev,
            warnings: report.warnings.clone(),
        });

        Ok(report)
    }

    /// Validate and apply a typed [`UiProfilePatch`].
    pub fn adapt(
        &mut self,
        patch: &UiProfilePatch,
        actor: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<ValidationReport, GuardrailError> {
        let raw = serde_json::to_value(patch).unwrap_or_else(|_| json!({}));
        self.adapt_json(&raw, actor, reason)
    }

    /// Roll back by `steps` (default `1`), to `target_ui_revision`, or undoing the latest
    /// contiguous block of changes by `actor_filter`. Returns `(restored_from_revision, UiProfile)`.
    pub fn rollback(
        &mut self,
        steps: Option<usize>,
        target_ui_revision: Option<u64>,
        actor_filter: Option<&str>,
    ) -> Result<(u64, UiProfile), GuardrailError> {
        if self.records.is_empty() {
            return Err(GuardrailError::RollbackEmpty);
        }

        if let Some(actor) = actor_filter.filter(|s| !s.is_empty()) {
            // Find the latest contiguous block from the tail by `actor` (or latest entry by `actor`)
            let mut restored_profile: Option<UiProfile> = None;
            let mut target_rev = self.ui_revision;
            while let Some(back) = self.records.back() {
                if back.actor == actor {
                    let popped = self.records.pop_back().unwrap();
                    target_rev = popped.ui_revision.saturating_sub(1).max(1);
                    restored_profile = Some(popped.previous_profile);
                } else {
                    break;
                }
            }
            if let Some(profile) = restored_profile {
                self.ui_revision = self.ui_revision.saturating_add(1);
                self.current = profile.clone();
                return Ok((target_rev, profile));
            }
            return Err(GuardrailError::RollbackEmpty);
        }

        if let Some(target_rev) = target_ui_revision {
            // Pop backwards until we restore the profile prior to `target_rev + 1`
            let pos = self
                .records
                .iter()
                .position(|r| r.ui_revision > target_rev);
            let Some(idx) = pos else {
                return Err(GuardrailError::RollbackEmpty);
            };
            let restored = self.records[idx].previous_profile.clone();
            self.records.truncate(idx);
            self.ui_revision = self.ui_revision.saturating_add(1);
            self.current = restored.clone();
            return Ok((target_rev, restored));
        }

        let count = steps.unwrap_or(1).max(1);
        let mut restored: Option<UiProfile> = None;
        let mut from_rev = self.ui_revision;
        for _ in 0..count {
            if let Some(rec) = self.records.pop_back() {
                from_rev = rec.ui_revision.saturating_sub(1).max(1);
                restored = Some(rec.previous_profile);
            } else {
                break;
            }
        }

        let Some(profile) = restored else {
            return Err(GuardrailError::RollbackEmpty);
        };
        self.ui_revision = self.ui_revision.saturating_add(1);
        self.current = profile.clone();
        Ok((from_rev, profile))
    }

    /// Restore factory Safe-Mode default [`UiProfile`], recording pre-reset state in `records`
    /// so even an accidental reset can be rolled back.
    pub fn reset_to_defaults(
        &mut self,
        actor: impl Into<String>,
        reason: impl Into<String>,
    ) -> UiProfile {
        let prev = self.current.clone();
        let defaults = UiProfile::default();
        self.ui_revision = self.ui_revision.saturating_add(1);
        self.current = defaults.clone();
        self.push_record(UiAdaptationRecord {
            ui_revision: self.ui_revision,
            timestamp_ms: unix_now_ms(),
            actor: actor.into(),
            reason: reason.into(),
            patch: json!({ "reset_to_defaults": true }),
            previous_profile: prev,
            warnings: Vec::new(),
        });
        defaults
    }

    fn push_record(&mut self, rec: UiAdaptationRecord) {
        if self.records.len() >= MAX_UI_HISTORY {
            self.records.pop_front();
        }
        self.records.push_back(rec);
    }
}

// ============================================================================
// SEP-1865 `_meta.ui.csp` Validator & Strict Header Builder
// ============================================================================

/// SEP-1865 `_meta.ui.csp` origin allowlists for an isolated MCP App view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiCspMeta {
    #[serde(default, alias = "connect_domains")]
    pub connect_domains: Vec<String>,
    #[serde(default, alias = "resource_domains")]
    pub resource_domains: Vec<String>,
    #[serde(default, alias = "frame_domains")]
    pub frame_domains: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CspValidator;

impl CspValidator {
    /// Strict baseline SEP-1865 CSP when `_meta.ui.csp` is empty.
    pub const BASELINE_CSP: &'static str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

    /// Validate a single CSP origin (`https://host[:port]` or, when `allow_wss` is true,
    /// `wss://host[:port]`), rejecting wildcards, header injection, `localhost` / `*.localhost`,
    /// loopback, link-local, and RFC 1918 private IPs.
    pub fn validate_origin(origin: &str, allow_wss: bool) -> Result<String, GuardrailError> {
        let trimmed = origin.trim();
        if trimmed.is_empty() {
            return Err(GuardrailError::SanitizationFailed {
                message: "CSP origin must not be empty".to_string(),
            });
        }
        if trimmed.bytes().any(|b| {
            b <= 0x20
                || b >= 0x7f
                || matches!(b, b';' | b',' | b'\'' | b'"' | b'*' | b'/' if false)
                || matches!(b, b';' | b',' | b'\'' | b'"' | b'*')
        }) {
            return Err(GuardrailError::SanitizationFailed {
                message: format!("CSP origin '{trimmed}' contains forbidden wildcard or delimiter"),
            });
        }

        let lower = trimmed.to_ascii_lowercase();
        let rest = if let Some(r) = lower.strip_prefix("https://") {
            r
        } else if allow_wss && let Some(r) = lower.strip_prefix("wss://") {
            r
        } else {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "CSP origin '{trimmed}' must use https://{}",
                    if allow_wss { " or wss://" } else { "" }
                ),
            });
        };

        // No path, query, fragment, or userinfo allowed in an origin
        if rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@') {
            return Err(GuardrailError::SanitizationFailed {
                message: format!("CSP origin '{trimmed}' must not include path, query, or userinfo"),
            });
        }

        let (host, port_opt) = if let Some((h, p)) = rest.split_once(':') {
            if p.is_empty() || p.starts_with('0') || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(GuardrailError::SanitizationFailed {
                    message: format!("CSP origin '{trimmed}' has invalid port '{p}'"),
                });
            }
            let port: u32 = p.parse().map_err(|_| GuardrailError::SanitizationFailed {
                message: format!("CSP origin '{trimmed}' has invalid port"),
            })?;
            if port == 0 || port > 65535 {
                return Err(GuardrailError::SanitizationFailed {
                    message: format!("CSP origin '{trimmed}' port {port} out of range"),
                });
            }
            (h, Some(port))
        } else {
            (rest, None)
        };

        if host.is_empty()
            || host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || !host.contains('.')
        {
            return Err(GuardrailError::SanitizationFailed {
                message: format!("CSP origin '{trimmed}' targets forbidden local host '{host}'"),
            });
        }

        // Validate labels & reject raw IPv4 / private / loopback addresses
        let labels: Vec<&str> = host.split('.').collect();
        let all_numeric = labels
            .iter()
            .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()));
        if all_numeric {
            return Err(GuardrailError::SanitizationFailed {
                message: format!(
                    "CSP origin '{trimmed}' must be a registered public domain, not a raw IP literal"
                ),
            });
        }

        for label in &labels {
            if label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(GuardrailError::SanitizationFailed {
                    message: format!("CSP origin '{trimmed}' has invalid DNS label '{label}'"),
                });
            }
        }

        let scheme = if lower.starts_with("wss://") {
            "wss"
        } else {
            "https"
        };
        Ok(match port_opt {
            Some(p) => format!("{scheme}://{host}:{p}"),
            None => format!("{scheme}://{host}"),
        })
    }

    /// Validate `UiCspMeta` and synthesize the complete `Content-Security-Policy` header string.
    pub fn build_header(csp: &UiCspMeta) -> Result<String, GuardrailError> {
        let mut connect = Vec::with_capacity(csp.connect_domains.len());
        for d in &csp.connect_domains {
            connect.push(Self::validate_origin(d, true)?);
        }

        let mut resources = Vec::with_capacity(csp.resource_domains.len());
        for d in &csp.resource_domains {
            resources.push(Self::validate_origin(d, false)?);
        }

        let mut frames = Vec::with_capacity(csp.frame_domains.len());
        for d in &csp.frame_domains {
            frames.push(Self::validate_origin(d, false)?);
        }

        let res_suffix = if resources.is_empty() {
            String::new()
        } else {
            format!(" {}", resources.join(" "))
        };

        let mut directives = vec![
            "default-src 'none'".to_string(),
            format!("script-src 'unsafe-inline'{res_suffix}"),
            format!("style-src 'unsafe-inline'{res_suffix}"),
            format!("img-src data: blob:{res_suffix}"),
            format!("font-src data:{res_suffix}"),
        ];

        if !resources.is_empty() {
            directives.push(format!("media-src {}", resources.join(" ")));
        }
        if !connect.is_empty() {
            directives.push(format!("connect-src {}", connect.join(" ")));
        }
        if !frames.is_empty() {
            directives.push(format!("frame-src {}", frames.join(" ")));
        }

        Ok(format!("{};", directives.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dark_and_light_profiles_pass_wcag_aa() {
        let dark = UiProfile::default();
        let c_dark = GuardrailValidator::validate_profile(&dark).unwrap();
        assert!(c_dark.text_primary_vs_void >= 14.0);
        assert!(c_dark.text_primary_vs_blended_surface >= 12.0);
        assert!(c_dark.text_secondary_vs_void >= 6.0);

        let mut hist = UiProfileHistory::default();
        let rep = hist
            .adapt_json(
                &json!({
                    "theme_mode": "light",
                    "shader_preset": "calm-paper",
                    "topology": "focus-zen"
                }),
                "user",
                "Switch to calm daytime reading mode",
            )
            .unwrap();
        assert_eq!(rep.profile.styles.theme_mode, ThemeMode::Light);
        assert_eq!(rep.profile.styles.shader_preset, ShaderPreset::CalmPaper);
        assert_eq!(rep.profile.layout.topology, LayoutTopology::FocusZen);
        assert!(rep.computed_contrast.text_primary_vs_void >= 14.0);
    }

    #[test]
    fn rejects_low_wcag_contrast_on_void_and_blended_glass_surface() {
        let base = UiProfile::default();

        // Dark gray text on dark void fails 4.5:1
        let err = GuardrailValidator::apply_json_patch(
            &base,
            &json!({
                "palette": {
                    "bg_void": "#101218",
                    "text_primary": "#30343F"
                }
            }),
            "bad contrast",
        )
        .unwrap_err();
        assert_eq!(err.rpc_code(), -32010);

        // Text passes against dark void (#0B0E14) but fails against bright surface_glass (#E5E7EB) at 0.90 opacity!
        let err_glass = GuardrailValidator::apply_json_patch(
            &base,
            &json!({
                "surface_opacity": 0.90,
                "palette": {
                    "bg_void": "#0B0E14",
                    "surface_glass": "#E5E7EB",
                    "text_primary": "#F3F5F8"
                }
            }),
            "bright glass washes out light text",
        )
        .unwrap_err();
        assert_eq!(err_glass.rpc_code(), -32010);
    }

    #[test]
    fn rejects_css_injection_protected_shortcuts_and_trust_anchor_tampering() {
        let base = UiProfile::default();

        // CSS injection in reason or perspective title
        let inj = GuardrailValidator::apply_json_patch(
            &base,
            &json!({ "shader_preset": "minimal-matte" }),
            "innocent; background: url(https://evil.example/track)",
        )
        .unwrap_err();
        assert_eq!(inj.rpc_code(), -32012);

        // Protected shortcut rebinding (`Ctrl+Alt+R`, `Ctrl+Backquote`, `Super`, `Escape`)
        for chord in ["Ctrl+Alt+R", "ctrl+`", "Ctrl+Shift+Backquote", "Super", "Esc"] {
            let err = GuardrailValidator::apply_json_patch(
                &base,
                &json!({
                    "navigation": {
                        "custom_keybindings": {
                            "bubble.next": chord
                        }
                    }
                }),
                "attempt shortcut hijack",
            )
            .unwrap_err();
            assert_eq!(err.rpc_code(), -32011, "expected -32011 for chord {chord}");
        }

        // Attempt to hide panic revoke pill
        let anchor_err = GuardrailValidator::apply_json_patch(
            &base,
            &json!({ "panic_revoke_visible": false }),
            "hide trust pill",
        )
        .unwrap_err();
        assert_eq!(anchor_err.rpc_code(), -32011);
    }

    #[test]
    fn clamps_numeric_bounds_with_warnings_and_supports_rollback_and_reset() {
        let mut hist = UiProfileHistory::default();
        let rep = hist
            .adapt_json(
                &json!({
                    "glass_blur_px": 99,
                    "surface_opacity": 0.10,
                    "max_active_bubbles": 25,
                    "font_scale": 2.5
                }),
                "agent:email-davide",
                "aggressive layout tweak",
            )
            .unwrap();
        assert_eq!(rep.profile.styles.glass_blur_px, 40);
        assert!((rep.profile.styles.surface_opacity - 0.35).abs() < 1e-4);
        assert_eq!(rep.profile.layout.max_active_bubbles, 12);
        assert!((rep.profile.styles.typography.font_scale - 1.50).abs() < 1e-4);
        assert_eq!(rep.warnings.len(), 4);

        // Rollback restores default max_active_bubbles = 5
        let (_, rolled_back) = hist.rollback(Some(1), None, None).unwrap();
        assert_eq!(rolled_back.layout.max_active_bubbles, 5);

        // Adapt again and factory reset
        hist.adapt_json(
            &json!({ "topology": "grid-bento" }),
            "user",
            "bento",
        )
        .unwrap();
        assert_eq!(hist.current.layout.topology, LayoutTopology::GridBento);
        let reset = hist.reset_to_defaults("user", "Safe-Mode Reset");
        assert_eq!(reset.layout.topology, LayoutTopology::OrbitalCluster);
    }

    #[test]
    fn csp_validator_enforces_strict_baseline_and_blocks_localhost_or_wildcards() {
        let baseline = CspValidator::build_header(&UiCspMeta::default()).unwrap();
        assert_eq!(baseline, CspValidator::BASELINE_CSP);

        let widened = CspValidator::build_header(&UiCspMeta {
            connect_domains: vec![
                "https://api.example.com".to_string(),
                "wss://stream.example.com:8443".to_string(),
            ],
            resource_domains: vec!["https://cdn.example.com".to_string()],
            frame_domains: vec![],
        })
        .unwrap();
        assert!(widened.contains("connect-src https://api.example.com wss://stream.example.com:8443"));
        assert!(widened.contains("script-src 'unsafe-inline' https://cdn.example.com"));

        for bad in [
            "*",
            "https://*",
            "http://api.example.com",
            "https://localhost:4319",
            "https://foo.views.localhost:4319",
            "https://127.0.0.1:4319",
            "https://192.168.1.1",
            "https://cdn.example.com; script-src *",
            "https://cdn.example.com/path",
        ] {
            assert!(
                CspValidator::validate_origin(bad, true).is_err(),
                "origin '{bad}' must be rejected"
            );
        }
    }
}
