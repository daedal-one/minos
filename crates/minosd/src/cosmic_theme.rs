//! Bidirectional `libcosmic` / `cosmic-theme` (`com.system76.CosmicTheme.*` & `com.system76.CosmicTk`)
//! synchronization for `minosd` and `AgentShell`.
//!
//! Reads and writes standard `cosmic-config` RON files so `AgentShell` and native Wayland COSMIC
//! applications (`cosmic-files`, `cosmic-term`, `cosmic-edit`, `cosmic-player`, `cosmic-comp`)
//! share the exact same Dark/Light mode, selected accent color, dual-Kawase frosted blur
//! (`is_frosted`), corner roundness (`Round` / `SlightlyRound` / `Square`), density, and
//! `CosmicTk` fonts (`Fira Sans` / `Fira Mono`) in real time.

use crate::ui_guardrails::{CardDensity, ThemeMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Official COSMIC Settings accent color swatches (`(id, label_it, dark_hex, light_hex)`).
pub const COSMIC_ACCENT_SWATCHES: &[(&str, &str, &str, &str)] = &[
    ("cyan", "Ciano COSMIC", "#63D0DF", "#006B77"),
    ("blue", "Blu", "#3B82F6", "#1D4ED8"),
    ("indigo", "Indaco", "#6366F1", "#4338CA"),
    ("purple", "Viola", "#A855F7", "#7E22CE"),
    ("pink", "Rosa", "#EC4899", "#BE185D"),
    ("red", "Rosso", "#EF4444", "#B91C1C"),
    ("orange", "Arancio", "#F97316", "#C2410C"),
    ("yellow", "Ambra", "#EAB308", "#A16207"),
    ("green", "Verde", "#22C55E", "#15803D"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CosmicRoundness {
    #[default]
    Round,
    SlightlyRound,
    Square,
}

impl CosmicRoundness {
    pub fn parse_flexible(raw: &str) -> Self {
        let s = raw.trim();
        let lower = s.to_ascii_lowercase();
        if lower == "square" || lower == "squadrato" {
            return Self::Square;
        }
        if lower == "slightly_round" || lower == "slightlyround" || lower == "slightly-round" {
            return Self::SlightlyRound;
        }
        if lower == "round" {
            return Self::Round;
        }
        // Fallback: inspect `radius_m` inside a `CornerRadii` RON struct if present
        if let Some(idx) = lower.find("radius_m") {
            let tail = &lower[idx..];
            let nums = extract_floats(tail);
            if let Some(&m) = nums.first() {
                if m <= 3.0 {
                    return Self::Square;
                } else if m <= 10.0 {
                    return Self::SlightlyRound;
                } else {
                    return Self::Round;
                }
            }
        }
        Self::Round
    }

    pub const fn ron_enum_name(self) -> &'static str {
        match self {
            Self::Round => "Round",
            Self::SlightlyRound => "SlightlyRound",
            Self::Square => "Square",
        }
    }

    /// Returns `[radius_0, radius_xs, radius_s, radius_m, radius_l, radius_xl]` in logical pixels,
    /// matching `cosmic_theme::CornerRadii` presets in `libcosmic`.
    pub const fn radii_px(self) -> [u16; 6] {
        match self {
            Self::Round => [0, 4, 8, 16, 32, 160],
            Self::SlightlyRound => [0, 2, 4, 8, 12, 16],
            Self::Square => [0, 2, 2, 2, 2, 2],
        }
    }

    pub fn to_corner_radii_ron(self) -> String {
        let [r0, rxs, rs, rm, rl, rxl] = self.radii_px();
        let quad = |v: u16| format!("({v:.1}, {v:.1}, {v:.1}, {v:.1})");
        format!(
            "(\n    radius_0: {},\n    radius_xs: {},\n    radius_s: {},\n    radius_m: {},\n    radius_l: {},\n    radius_xl: {},\n)\n",
            quad(r0),
            quad(rxs),
            quad(rs),
            quad(rm),
            quad(rl),
            quad(rxl),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CosmicDensity {
    Compact,
    #[default]
    Standard,
    Spacious,
}

impl CosmicDensity {
    pub fn parse_flexible(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "compact" => Self::Compact,
            "spacious" | "airy" => Self::Spacious,
            _ => Self::Standard,
        }
    }

    pub const fn ron_enum_name(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Spacious => "Spacious",
        }
    }

    pub const fn to_card_density(self) -> CardDensity {
        match self {
            Self::Compact => CardDensity::Compact,
            Self::Standard => CardDensity::Comfortable,
            Self::Spacious => CardDensity::Airy,
        }
    }
}

/// Complete resolved COSMIC desktop visual state shared between `cosmic-comp` / `libcosmic` apps and `AgentShell`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CosmicThemeState {
    pub is_dark: bool,
    pub is_frosted: bool,
    pub accent_hex: String,
    pub on_accent_hex: String,
    pub bg_color_hex: String,
    pub primary_container_hex: String,
    pub secondary_container_hex: String,
    pub bg_component_hex: String,
    pub text_tint_hex: String,
    pub neutral_tint_hex: String,
    pub window_hint_hex: String,
    pub roundness: CosmicRoundness,
    pub radii_px: [u16; 6],
    pub glass_blur_px: u8,
    pub surface_alpha: f32,
    pub density: CosmicDensity,
    pub interface_font: String,
    pub monospace_font: String,
}

impl Default for CosmicThemeState {
    fn default() -> Self {
        Self::default_dark()
    }
}

impl CosmicThemeState {
    pub fn default_dark() -> Self {
        let roundness = CosmicRoundness::Round;
        let accent = "#63D0DF".to_string();
        Self {
            is_dark: true,
            is_frosted: true,
            on_accent_hex: compute_on_accent_hex(&accent),
            window_hint_hex: accent.clone(),
            accent_hex: accent,
            bg_color_hex: "#1B1B1F".to_string(),
            primary_container_hex: "#242429".to_string(),
            secondary_container_hex: "#2E2E34".to_string(),
            bg_component_hex: "#33333B".to_string(),
            text_tint_hex: "#F2F2F5".to_string(),
            neutral_tint_hex: "#A8A8B3".to_string(),
            roundness,
            radii_px: roundness.radii_px(),
            glass_blur_px: 20,
            surface_alpha: 0.80,
            density: CosmicDensity::Standard,
            interface_font: "Fira Sans".to_string(),
            monospace_font: "Fira Mono".to_string(),
        }
    }

    pub fn default_light() -> Self {
        let roundness = CosmicRoundness::Round;
        let accent = "#006B77".to_string();
        Self {
            is_dark: false,
            is_frosted: true,
            on_accent_hex: compute_on_accent_hex(&accent),
            window_hint_hex: accent.clone(),
            accent_hex: accent,
            bg_color_hex: "#F4F4F7".to_string(),
            primary_container_hex: "#FFFFFF".to_string(),
            secondary_container_hex: "#EAEAEF".to_string(),
            bg_component_hex: "#E1E1E8".to_string(),
            text_tint_hex: "#1B1B1F".to_string(),
            neutral_tint_hex: "#52525C".to_string(),
            roundness,
            radii_px: roundness.radii_px(),
            glass_blur_px: 20,
            surface_alpha: 0.84,
            density: CosmicDensity::Standard,
            interface_font: "Fira Sans".to_string(),
            monospace_font: "Fira Mono".to_string(),
        }
    }

    pub fn apply_patch(&mut self, patch: &CosmicThemePatch) -> Result<(), String> {
        if let Some(is_dark) = patch.is_dark
            && is_dark != self.is_dark
        {
            let prev_roundness = self.roundness;
            let prev_frosted = self.is_frosted;
            let prev_density = self.density;
            let prev_ifont = self.interface_font.clone();
            let prev_mfont = self.monospace_font.clone();
            let mapped_accent = map_swatch_across_mode(&self.accent_hex, is_dark);

            *self = if is_dark {
                Self::default_dark()
            } else {
                Self::default_light()
            };
            self.roundness = prev_roundness;
            self.radii_px = prev_roundness.radii_px();
            self.is_frosted = prev_frosted;
            self.density = prev_density;
            self.interface_font = prev_ifont;
            self.monospace_font = prev_mfont;
            self.accent_hex = mapped_accent.clone();
            self.window_hint_hex = mapped_accent.clone();
            self.on_accent_hex = compute_on_accent_hex(&mapped_accent);
        }

        if let Some(frosted) = patch.is_frosted {
            self.is_frosted = frosted;
        }
        if let Some(raw_accent) = &patch.accent_hex {
            let clean = normalize_hex_rgb(raw_accent)?;
            self.accent_hex = clean.clone();
            self.window_hint_hex = clean.clone();
            self.on_accent_hex = compute_on_accent_hex(&clean);
        }
        if let Some(raw_bg) = &patch.bg_color_hex {
            self.bg_color_hex = normalize_hex_rgb(raw_bg)?;
        }
        if let Some(raw_pri) = &patch.primary_container_hex {
            self.primary_container_hex = normalize_hex_rgb(raw_pri)?;
        }
        if let Some(roundness) = patch.roundness {
            self.roundness = roundness;
            self.radii_px = roundness.radii_px();
        }
        if let Some(density) = patch.density {
            self.density = density;
        }
        if let Some(font) = &patch.interface_font {
            let clean = sanitize_font_family(font)?;
            self.interface_font = clean;
        }
        if let Some(mfont) = &patch.monospace_font {
            let clean = sanitize_font_family(mfont)?;
            self.monospace_font = clean;
        }

        self.glass_blur_px = if self.is_frosted { 20 } else { 0 };
        self.surface_alpha = if self.is_frosted {
            if self.is_dark { 0.80 } else { 0.84 }
        } else {
            1.0
        };
        Ok(())
    }

    /// Build a `minosd.ui.adapt`-compatible JSON patch from this COSMIC desktop state so
    /// `GuardrailValidator`, `UiProfile`, and SEP-1865 MCP Apps stay 100% aligned.
    pub fn to_ui_profile_patch_json(&self) -> Value {
        let mode_str = if self.is_dark { "dark" } else { "light" };
        let shader = if !self.is_dark {
            "calm-paper"
        } else if !self.is_frosted {
            "minimal-matte"
        } else {
            "metaball-aurora"
        };
        let density_str = match self.density.to_card_density() {
            CardDensity::Compact => "compact",
            CardDensity::Comfortable => "comfortable",
            CardDensity::Airy => "airy",
        };
        json!({
            "styles": {
                "theme_mode": mode_str,
                "shader_preset": shader,
                "glass_blur_px": self.glass_blur_px,
                "surface_opacity": self.surface_alpha,
                "palette": {
                    "bg_void": self.bg_color_hex,
                    "surface_glass": self.primary_container_hex,
                    "text_primary": self.text_tint_hex,
                    "text_secondary": self.neutral_tint_hex,
                    "accent_primary": self.accent_hex,
                    "accent_secondary": self.window_hint_hex,
                }
            },
            "layout": {
                "density": density_str,
            }
        })
    }

    pub const fn theme_mode(&self) -> ThemeMode {
        if self.is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CosmicThemePatch {
    #[serde(default)]
    pub is_dark: Option<bool>,
    #[serde(default)]
    pub is_frosted: Option<bool>,
    #[serde(default)]
    pub accent_hex: Option<String>,
    #[serde(default)]
    pub bg_color_hex: Option<String>,
    #[serde(default)]
    pub primary_container_hex: Option<String>,
    #[serde(default)]
    pub roundness: Option<CosmicRoundness>,
    #[serde(default)]
    pub density: Option<CosmicDensity>,
    #[serde(default)]
    pub interface_font: Option<String>,
    #[serde(default)]
    pub monospace_font: Option<String>,
}

pub fn cosmic_swatches_json() -> Value {
    Value::Array(
        COSMIC_ACCENT_SWATCHES
            .iter()
            .map(|(id, label, dark_hex, light_hex)| {
                json!({
                    "id": id,
                    "label": label,
                    "dark_hex": dark_hex,
                    "light_hex": light_hex,
                })
            })
            .collect(),
    )
}

fn map_swatch_across_mode(current_hex: &str, target_dark: bool) -> String {
    let up = current_hex.to_ascii_uppercase();
    for &(_, _, d, l) in COSMIC_ACCENT_SWATCHES {
        if up == d || up == l {
            return if target_dark {
                d.to_string()
            } else {
                l.to_string()
            };
        }
    }
    if target_dark {
        "#63D0DF".to_string()
    } else {
        "#006B77".to_string()
    }
}

pub fn normalize_hex_rgb(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    let Some(hex) = t.strip_prefix('#') else {
        return Err(format!("expected '#RRGGBB' color, got '{t}'"));
    };
    if hex.len() != 6 && hex.len() != 8 {
        return Err(format!("invalid hex color length in '{t}'"));
    }
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("non-hex character in '{t}'"));
    }
    Ok(format!("#{}", hex[..6].to_ascii_uppercase()))
}

fn hex_to_rgb_f32(hex: &str) -> Option<(f32, f32, f32)> {
    let clean = normalize_hex_rgb(hex).ok()?;
    let d = &clean[1..];
    let r = u8::from_str_radix(&d[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&d[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&d[4..6], 16).ok()? as f32 / 255.0;
    Some((r, g, b))
}

pub fn compute_on_accent_hex(accent_hex: &str) -> String {
    let Some((r, g, b)) = hex_to_rgb_f32(accent_hex) else {
        return "#0D1B1E".to_string();
    };
    let lin = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    if lum > 0.30 {
        "#111317".to_string()
    } else {
        "#FFFFFF".to_string()
    }
}

fn sanitize_font_family(raw: &str) -> Result<String, String> {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() || clean.len() > 64 {
        return Err("invalid font family name".to_string());
    }
    Ok(clean)
}

fn extract_floats(raw: &str) -> Vec<f64> {
    let mut nums = Vec::new();
    let mut cur = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+') {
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
    nums
}

/// Parse a `cosmic-config` RON `Srgb` / `Srgba` value (or `"#RRGGBB"`) into `#RRGGBB`.
pub fn parse_ron_rgb_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.starts_with('#') {
        return normalize_hex_rgb(trimmed).ok();
    }
    let nums = extract_floats(trimmed);
    if nums.len() < 3 {
        return None;
    }
    let scale = if nums[0] > 1.0 || nums[1] > 1.0 || nums[2] > 1.0 {
        1.0 / 255.0
    } else {
        1.0
    };
    let to_u8 = |v: f64| ((v * scale).clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(format!(
        "#{:02X}{:02X}{:02X}",
        to_u8(nums[0]),
        to_u8(nums[1]),
        to_u8(nums[2])
    ))
}

pub fn format_ron_srgb(hex: &str) -> Option<String> {
    let (r, g, b) = hex_to_rgb_f32(hex)?;
    Some(format!("(\n    red: {r:.6},\n    green: {g:.6},\n    blue: {b:.6},\n)\n"))
}

pub fn format_ron_srgba(hex: &str, alpha: f32) -> Option<String> {
    let (r, g, b) = hex_to_rgb_f32(hex)?;
    let a = alpha.clamp(0.0, 1.0);
    Some(format!(
        "(\n    red: {r:.6},\n    green: {g:.6},\n    blue: {b:.6},\n    alpha: {a:.6},\n)\n"
    ))
}

fn parse_ron_font_family(raw: &str) -> Option<String> {
    if let Some(idx) = raw.find("family:") {
        let rest = &raw[idx + "family:".len()..];
        let q1 = rest.find('"')?;
        let after_q1 = &rest[q1 + 1..];
        let q2 = after_q1.find('"')?;
        return sanitize_font_family(&after_q1[..q2]).ok();
    }
    sanitize_font_family(raw.trim().trim_matches('"')).ok()
}

/// Resolve the active `cosmic-config` directory (`$MINOSD_COSMIC_CONFIG_DIR`, or
/// `$XDG_CONFIG_HOME/cosmic` / `$HOME/.config/cosmic` on Linux or when already present,
/// falling back to `<data_dir>/cosmic` in isolated dev/test sandboxes).
pub fn resolve_cosmic_config_root(data_dir: &Path) -> PathBuf {
    if let Ok(explicit) = std::env::var("MINOSD_COSMIC_CONFIG_DIR")
        && !explicit.trim().is_empty()
    {
        return PathBuf::from(explicit);
    }
    let user_cosmic = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|x| PathBuf::from(x).join("cosmic"))
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|h| PathBuf::from(h).join(".config/cosmic"))
        });

    if let Some(candidate) = user_cosmic
        && (cfg!(target_os = "linux") || candidate.exists())
    {
        return candidate;
    }
    data_dir.join("cosmic")
}

/// Compute a fast modification-time fingerprint across tracked `cosmic-config` files so
/// external changes from `cosmic-settings` are picked up live without external crate deps.
pub fn cosmic_config_mtime_fingerprint(cosmic_root: &Path) -> u128 {
    let tracked = [
        "com.system76.CosmicTheme.Mode/v1/is_dark",
        "com.system76.CosmicTheme.Dark.Builder/v1/accent",
        "com.system76.CosmicTheme.Dark.Builder/v1/is_frosted",
        "com.system76.CosmicTheme.Dark.Builder/v1/roundness",
        "com.system76.CosmicTheme.Dark.Builder/v1/bg_color",
        "com.system76.CosmicTheme.Dark.Builder/v1/primary_container_bg",
        "com.system76.CosmicTheme.Dark/v1/accent",
        "com.system76.CosmicTheme.Dark/v1/is_frosted",
        "com.system76.CosmicTheme.Dark/v1/corner_radii",
        "com.system76.CosmicTheme.Light.Builder/v1/accent",
        "com.system76.CosmicTheme.Light.Builder/v1/is_frosted",
        "com.system76.CosmicTheme.Light.Builder/v1/roundness",
        "com.system76.CosmicTheme.Light/v1/accent",
        "com.system76.CosmicTheme.Light/v1/is_frosted",
        "com.system76.CosmicTheme.Light/v1/corner_radii",
        "com.system76.CosmicTk/v1/density",
        "com.system76.CosmicTk/v1/interface_font",
        "com.system76.CosmicTk/v1/monospace_font",
    ];

    let mut hash: u128 = 0;
    for (idx, rel) in tracked.iter().enumerate() {
        if let Ok(meta) = fs::metadata(cosmic_root.join(rel))
            && let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
        {
            hash = hash.wrapping_add(dur.as_nanos().wrapping_mul((idx as u128) + 31));
        }
    }
    hash
}

/// Read `CosmicThemeState` from `cosmic_root` (falling back cleanly to COSMIC defaults for any
/// absent keys).
pub fn read_cosmic_theme_from_dir(cosmic_root: &Path) -> CosmicThemeState {
    let is_dark = fs::read_to_string(cosmic_root.join("com.system76.CosmicTheme.Mode/v1/is_dark"))
        .ok()
        .map(|s| s.trim() != "false")
        .unwrap_or(true);

    let mut state = if is_dark {
        CosmicThemeState::default_dark()
    } else {
        CosmicThemeState::default_light()
    };

    let variant = if is_dark { "Dark" } else { "Light" };
    let builder_dir = cosmic_root.join(format!("com.system76.CosmicTheme.{variant}.Builder/v1"));
    let theme_dir = cosmic_root.join(format!("com.system76.CosmicTheme.{variant}/v1"));
    let tk_dir = cosmic_root.join("com.system76.CosmicTk/v1");

    let read_key = |key: &str| -> Option<String> {
        fs::read_to_string(builder_dir.join(key))
            .or_else(|_| fs::read_to_string(theme_dir.join(key)))
            .ok()
    };

    if let Some(raw) = read_key("is_frosted") {
        state.is_frosted = raw.trim() != "false";
    }
    if let Some(raw) = read_key("accent")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.accent_hex = hex.clone();
        state.window_hint_hex = hex.clone();
        state.on_accent_hex = compute_on_accent_hex(&hex);
    }
    if let Some(raw) = read_key("window_hint")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.window_hint_hex = hex;
    }
    if let Some(raw) = read_key("bg_color")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.bg_color_hex = hex;
    }
    if let Some(raw) = read_key("primary_container_bg")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.primary_container_hex = hex;
    }
    if let Some(raw) = read_key("secondary_container_bg")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.secondary_container_hex = hex;
    }
    if let Some(raw) = read_key("text_tint")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.text_tint_hex = hex;
    }
    if let Some(raw) = read_key("neutral_tint")
        && let Some(hex) = parse_ron_rgb_hex(&raw)
    {
        state.neutral_tint_hex = hex;
    }
    if let Some(raw) = read_key("roundness").or_else(|| read_key("corner_radii")) {
        state.roundness = CosmicRoundness::parse_flexible(&raw);
        state.radii_px = state.roundness.radii_px();
    }

    if let Ok(raw_density) = fs::read_to_string(tk_dir.join("density")) {
        state.density = CosmicDensity::parse_flexible(&raw_density);
    }
    if let Ok(raw_ifont) = fs::read_to_string(tk_dir.join("interface_font"))
        && let Some(fam) = parse_ron_font_family(&raw_ifont)
    {
        state.interface_font = fam;
    }
    if let Ok(raw_mfont) = fs::read_to_string(tk_dir.join("monospace_font"))
        && let Some(fam) = parse_ron_font_family(&raw_mfont)
    {
        state.monospace_font = fam;
    }

    state.glass_blur_px = if state.is_frosted { 20 } else { 0 };
    state.surface_alpha = if state.is_frosted {
        if state.is_dark { 0.80 } else { 0.84 }
    } else {
        1.0
    };
    state
}

/// Write `CosmicThemeState` into `cosmic_root` as standard `cosmic-config` RON files so running
/// `libcosmic` apps (`cosmic-files`, `cosmic-term`, `cosmic-edit`, `cosmic-comp`) hot-reload live.
pub fn write_cosmic_theme_to_dir(cosmic_root: &Path, state: &CosmicThemeState) -> io::Result<()> {
    let mode_dir = cosmic_root.join("com.system76.CosmicTheme.Mode/v1");
    let variant = if state.is_dark { "Dark" } else { "Light" };
    let builder_dir = cosmic_root.join(format!("com.system76.CosmicTheme.{variant}.Builder/v1"));
    let theme_dir = cosmic_root.join(format!("com.system76.CosmicTheme.{variant}/v1"));
    let tk_dir = cosmic_root.join("com.system76.CosmicTk/v1");

    for d in [&mode_dir, &builder_dir, &theme_dir, &tk_dir] {
        fs::create_dir_all(d)?;
    }

    fs::write(
        mode_dir.join("is_dark"),
        if state.is_dark { "true\n" } else { "false\n" },
    )?;

    let frosted_str = if state.is_frosted { "true\n" } else { "false\n" };
    fs::write(builder_dir.join("is_frosted"), frosted_str)?;
    fs::write(theme_dir.join("is_frosted"), frosted_str)?;

    if let Some(acc_ron) = format_ron_srgb(&state.accent_hex) {
        fs::write(builder_dir.join("accent"), format!("Some({acc_ron})"))?;
        fs::write(theme_dir.join("accent"), &acc_ron)?;
        fs::write(theme_dir.join("window_hint"), format!("Some({acc_ron})"))?;
    }
    if let Some(bg_ron) = format_ron_srgba(&state.bg_color_hex, state.surface_alpha) {
        fs::write(builder_dir.join("bg_color"), format!("Some({bg_ron})"))?;
    }
    if let Some(pri_ron) = format_ron_srgba(&state.primary_container_hex, state.surface_alpha) {
        fs::write(
            builder_dir.join("primary_container_bg"),
            format!("Some({pri_ron})"),
        )?;
    }
    if let Some(sec_ron) = format_ron_srgba(&state.secondary_container_hex, state.surface_alpha) {
        fs::write(
            builder_dir.join("secondary_container_bg"),
            format!("Some({sec_ron})"),
        )?;
    }
    if let Some(txt_ron) = format_ron_srgb(&state.text_tint_hex) {
        fs::write(builder_dir.join("text_tint"), format!("Some({txt_ron})"))?;
    }

    fs::write(
        builder_dir.join("roundness"),
        format!("{}\n", state.roundness.ron_enum_name()),
    )?;
    fs::write(
        theme_dir.join("corner_radii"),
        state.roundness.to_corner_radii_ron(),
    )?;

    fs::write(
        tk_dir.join("density"),
        format!("{}\n", state.density.ron_enum_name()),
    )?;
    fs::write(
        tk_dir.join("interface_font"),
        format!(
            "(\n    family: \"{}\",\n    weight: Normal,\n    stretch: Normal,\n    style: Normal,\n)\n",
            state.interface_font
        ),
    )?;
    fs::write(
        tk_dir.join("monospace_font"),
        format!(
            "(\n    family: \"{}\",\n    weight: Normal,\n    stretch: Normal,\n    style: Normal,\n)\n",
            state.monospace_font
        ),
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_cosmic_theme_ron_files_accent_frosted_roundness_and_fonts() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("cosmic");

        let mut theme = CosmicThemeState::default_dark();
        theme
            .apply_patch(&CosmicThemePatch {
                is_dark: Some(true),
                is_frosted: Some(false),
                accent_hex: Some("#f97316".to_string()),
                roundness: Some(CosmicRoundness::SlightlyRound),
                density: Some(CosmicDensity::Compact),
                interface_font: Some("Fira Sans".to_string()),
                monospace_font: Some("Fira Mono".to_string()),
                ..Default::default()
            })
            .expect("apply_patch");

        assert_eq!(theme.accent_hex, "#F97316");
        assert_eq!(theme.glass_blur_px, 0);
        assert_eq!(theme.surface_alpha, 1.0);
        assert_eq!(theme.radii_px, [0, 2, 4, 8, 12, 16]);

        write_cosmic_theme_to_dir(&root, &theme).expect("write_cosmic_theme_to_dir");
        let reloaded = read_cosmic_theme_from_dir(&root);

        assert_eq!(reloaded.is_dark, true);
        assert_eq!(reloaded.is_frosted, false);
        assert_eq!(reloaded.accent_hex, "#F97316");
        assert_eq!(reloaded.roundness, CosmicRoundness::SlightlyRound);
        assert_eq!(reloaded.density, CosmicDensity::Compact);
        assert_eq!(reloaded.interface_font, "Fira Sans");
        assert_eq!(reloaded.monospace_font, "Fira Mono");
        assert!(cosmic_config_mtime_fingerprint(&root) > 0);
    }
}
