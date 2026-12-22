/**
 * MinOS AgentShell — Guarded UI Adaptation & Personalization Engine
 *
 * Implements:
 * 1. Canonical `UiProfile` defaults & 4 curated studio presets.
 * 2. WCAG 2.1 AA relative luminance & Porter-Duff alpha-composited contrast math
 *    (matching `crates/minosd/src/ui_guardrails.rs` bit-for-bit).
 * 3. Client-Side Guardrail Enforcer: blocks contrast violations (< 4.5:1 primary,
 *    < 3.0:1 secondary), CSS/script injection, and any attempt to disable or
 *    rebind Protected OS Trust Chrome (`panic-revoke`, `omni-input`,
 *    `approval-slot`, `reset-ui`).
 * 4. Spatial Topology Geometry Engine for all 4 topologies:
 *    `orbital-cluster`, `docked-columns`, `focus-zen`, `grid-bento`.
 * 5. Natural-language UI intent parser & Personalization Studio Drawer UI.
 */

export const ERR_GUARDRAIL_CONTRAST = -32010;
export const ERR_PROTECTED_CHROME = -32011;
export const ERR_SANITIZATION_FAILED = -32012;
export const ERR_ROLLBACK_EMPTY = -32013;
export const ERR_INVALID_PARAMS = -32602;

export const PROTECTED_SHORTCUTS = Object.freeze([
  'Ctrl+Backquote',
  'Ctrl+Shift+Backquote',
  'Ctrl+Alt+R',
  'Super',
  'Escape',
]);

export const PROTECTED_ACTIONS = Object.freeze([
  'system.omni_launcher',
  'system.toggle_terminal',
  'system.cycle_terminal',
  'system.panic_revoke',
  'system.reset_ui',
  'system.cancel_or_escape',
  'panic_revoke',
  'reset_ui',
  'omni_input',
  'approval_gates',
]);

export const VALID_THEMES = Object.freeze(['dark', 'light']);
export const VALID_SHADERS = Object.freeze([
  'metaball-aurora',
  'calm-paper',
  'cyber-grid',
  'minimal-matte',
]);
export const VALID_TOPOLOGIES = Object.freeze([
  'orbital-cluster',
  'docked-columns',
  'focus-zen',
  'grid-bento',
]);
export const VALID_DENSITIES = Object.freeze(['airy', 'comfortable', 'compact']);
export const VALID_LENS_NAVS = Object.freeze([
  'floating-pills',
  'vertical-rail',
  'keybind-tabs',
  'minimal-breadcrumbs',
]);
export const VALID_LANDING_LENSES = Object.freeze([
  'todo',
  'emails',
  'chart',
  'pdf',
  'last-used',
]);
export const VALID_FONT_PRESETS = Object.freeze([
  'system',
  'geometric',
  'editorial',
  'mono',
]);

const FORBIDDEN_INJECTION_TOKENS = [
  'url(',
  '@import',
  'javascript:',
  'vbscript:',
  'data:text/html',
  'data:application',
  '<script',
  '</script',
  '</style',
  '<iframe',
  'expression(',
];

export class GuardrailViolationError extends Error {
  constructor(code, message, data = null) {
    super(message);
    this.name = 'GuardrailViolationError';
    this.code = code;
    this.data = data;
  }
}

export function createDefaultDarkPalette() {
  return {
    bg_void: '#0B0E14',
    surface_glass: '#151B26',
    text_primary: '#F3F5F8',
    text_secondary: '#9BA7B8',
    accent_primary: '#38BDF8',
    accent_secondary: '#A78BFA',
  };
}

export function createDefaultLightPalette() {
  return {
    bg_void: '#F6F4EF',
    surface_glass: '#ECE8DF',
    text_primary: '#18181B',
    text_secondary: '#3F3F46',
    accent_primary: '#1D4ED8',
    accent_secondary: '#0F766E',
  };
}

export function createEnforcedTrustAnchors() {
  return {
    panic_revoke_visible: true,
    approval_gates_enforced: true,
    omni_input_visible: true,
    reset_ui_accessible: true,
  };
}

export function createDefaultUiProfile() {
  return {
    styles: {
      theme_mode: 'dark',
      palette: createDefaultDarkPalette(),
      shader_preset: 'metaball-aurora',
      glass_blur_px: 20,
      surface_opacity: 0.82,
      motion: {
        spring_stiffness: 1.0,
        drift_scale: 0.75,
        reduced_motion: false,
      },
      typography: {
        font_scale: 1.0,
        font_preset: 'system',
      },
    },
    layout: {
      topology: 'orbital-cluster',
      detail_split_ratio: 0.42,
      card_density: 'comfortable',
      max_active_bubbles: 5,
    },
    navigation: {
      lens_nav_style: 'floating-pills',
      default_landing_lens: 'last-used',
      show_voice_hints: true,
      custom_perspectives: {},
      custom_keybindings: {},
    },
    trust_anchors: createEnforcedTrustAnchors(),
  };
}

export const STUDIO_PRESETS = Object.freeze([
  {
    id: 'minos-orizzonte',
    title: 'MinOS Orizzonte',
    subtitle: 'Aurora organica · Cluster orbitale',
    reason: 'Preset: MinOS Orizzonte',
    patch: {
      styles: {
        theme_mode: 'dark',
        palette: createDefaultDarkPalette(),
        shader_preset: 'metaball-aurora',
        glass_blur_px: 20,
        surface_opacity: 0.82,
        typography: { font_preset: 'system', font_scale: 1.0 },
      },
      layout: {
        topology: 'orbital-cluster',
        detail_split_ratio: 0.42,
        card_density: 'comfortable',
        max_active_bubbles: 5,
      },
      navigation: {
        lens_nav_style: 'floating-pills',
      },
    },
  },
  {
    id: 'carta-calma',
    title: 'Carta Calma',
    subtitle: 'Chiaro editoriale · Colonne ordinate',
    reason: 'Preset: Carta Calma (Light Editorial Columns)',
    patch: {
      styles: {
        theme_mode: 'light',
        palette: createDefaultLightPalette(),
        shader_preset: 'calm-paper',
        glass_blur_px: 14,
        surface_opacity: 0.9,
        typography: { font_preset: 'editorial', font_scale: 1.02 },
      },
      layout: {
        topology: 'docked-columns',
        detail_split_ratio: 0.38,
        card_density: 'comfortable',
        max_active_bubbles: 6,
      },
      navigation: {
        lens_nav_style: 'minimal-breadcrumbs',
      },
    },
  },
  {
    id: 'cyber-telemetry',
    title: 'Telemetria Cyber',
    subtitle: 'Griglia tecnica · Bento & Alt+1..9',
    reason: 'Preset: Telemetria Cyber (Dense Bento)',
    patch: {
      styles: {
        theme_mode: 'dark',
        palette: {
          bg_void: '#070B12',
          surface_glass: '#0F172A',
          text_primary: '#ECFEFF',
          text_secondary: '#94A3B8',
          accent_primary: '#22D3EE',
          accent_secondary: '#34D399',
        },
        shader_preset: 'cyber-grid',
        glass_blur_px: 12,
        surface_opacity: 0.88,
        typography: { font_preset: 'mono', font_scale: 0.96 },
      },
      layout: {
        topology: 'grid-bento',
        detail_split_ratio: 0.36,
        card_density: 'compact',
        max_active_bubbles: 8,
      },
      navigation: {
        lens_nav_style: 'keybind-tabs',
      },
    },
  },
  {
    id: 'focus-zen-matte',
    title: 'Zen Monolitico',
    subtitle: 'Matte architettonico · Singolo eroe',
    reason: 'Preset: Zen Monolitico (Deep Focus)',
    patch: {
      styles: {
        theme_mode: 'dark',
        palette: {
          bg_void: '#101216',
          surface_glass: '#1A1E24',
          text_primary: '#F4F4F6',
          text_secondary: '#A1A8B3',
          accent_primary: '#818CF8',
          accent_secondary: '#F59E0B',
        },
        shader_preset: 'minimal-matte',
        glass_blur_px: 24,
        surface_opacity: 0.86,
        typography: { font_preset: 'geometric', font_scale: 1.05 },
      },
      layout: {
        topology: 'focus-zen',
        detail_split_ratio: 0.45,
        card_density: 'airy',
        max_active_bubbles: 5,
      },
      navigation: {
        lens_nav_style: 'vertical-rail',
      },
    },
  },
]);

// ============================================================================
// WCAG 2.1 Luminance & Contrast Math
// ============================================================================

export function parseHexColor(input) {
  if (typeof input !== 'string') {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `invalid color '${String(input)}': expected hex string`
    );
  }
  const trimmed = input.trim();
  if (!trimmed.startsWith('#')) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `invalid color '${input}': must start with '#' (#RRGGBB or #RRGGBBAA)`
    );
  }
  const hex = trimmed.slice(1);
  if (hex.length !== 6 && hex.length !== 8) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `invalid hex color '${input}': expected 6 or 8 hex digits, got ${hex.length}`
    );
  }
  if (!/^[0-9a-fA-F]+$/.test(hex)) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `invalid hex color '${input}': contains non-hex characters`
    );
  }
  const r = parseInt(hex.slice(0, 2), 16) / 255;
  const g = parseInt(hex.slice(2, 4), 16) / 255;
  const b = parseInt(hex.slice(4, 6), 16) / 255;
  const a = hex.length === 8 ? parseInt(hex.slice(6, 8), 16) / 255 : 1.0;
  return { r, g, b, a };
}

export function hexToRgbVec3(input, fallback = [0.22, 0.74, 0.97]) {
  try {
    const c = parseHexColor(input);
    return [c.r, c.g, c.b];
  } catch {
    return fallback;
  }
}

export function hexToRgbaCss(input, alphaOverride = 1.0) {
  try {
    const c = parseHexColor(input);
    const a = Math.max(0, Math.min(1, c.a * alphaOverride));
    return `rgba(${Math.round(c.r * 255)}, ${Math.round(c.g * 255)}, ${Math.round(c.b * 255)}, ${a.toFixed(3)})`;
  } catch {
    return `rgba(21, 27, 38, ${alphaOverride})`;
  }
}

export function compositeOver(fg, backdrop, opacityScale = 1.0) {
  const alpha = Math.max(0, Math.min(1, fg.a * opacityScale));
  return {
    r: fg.r * alpha + backdrop.r * (1 - alpha),
    g: fg.g * alpha + backdrop.g * (1 - alpha),
    b: fg.b * alpha + backdrop.b * (1 - alpha),
    a: 1.0,
  };
}

export function relativeLuminance(rgba) {
  const linearize = (channel) => {
    const c = Math.max(0, Math.min(1, channel));
    return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  };
  return (
    0.2126 * linearize(rgba.r) +
    0.7152 * linearize(rgba.g) +
    0.0722 * linearize(rgba.b)
  );
}

export function relativeLuminanceHex(hex) {
  return relativeLuminance(parseHexColor(hex));
}

export function contrastRatio(c1, c2) {
  const l1 = relativeLuminance(c1);
  const l2 = relativeLuminance(c2);
  const hi = Math.max(l1, l2);
  const lo = Math.min(l1, l2);
  return (hi + 0.05) / (lo + 0.05);
}

export function contrastRatioHex(fgHex, bgHex) {
  const bg = parseHexColor(bgHex);
  const fg = compositeOver(parseHexColor(fgHex), bg, 1.0);
  return contrastRatio(fg, bg);
}

function round2(v) {
  return Math.round(v * 100) / 100;
}

// ============================================================================
// Sanitization & Shortcut Guardrails
// ============================================================================

export function sanitizeUiString(field, value, maxLen = 280) {
  if (typeof value !== 'string') {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `field '${field}' must be a string`
    );
  }
  if ([...value].length > maxLen) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `field '${field}' exceeds maximum length of ${maxLen} characters`
    );
  }
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code === 0 || (code < 0x20 && code !== 0x09 && code !== 0x0a)) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `field '${field}' contains forbidden control characters`
      );
    }
  }
  const lower = value.toLowerCase();
  for (const tok of FORBIDDEN_INJECTION_TOKENS) {
    if (lower.includes(tok)) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `field '${field}' contains forbidden injection pattern '${tok}'`
      );
    }
  }
  if (value.includes('{') || value.includes('}') || value.includes(';')) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `field '${field}' contains forbidden CSS syntax delimiter ('{', '}', or ';')`
    );
  }
}

export function normalizeShortcut(chord) {
  if (typeof chord !== 'string') return '';
  let hasCtrl = false;
  let hasAlt = false;
  let hasShift = false;
  let hasSuper = false;
  let keyPart = null;

  for (const raw of chord.split('+').map((s) => s.trim()).filter(Boolean)) {
    const low = raw.toLowerCase();
    if (low === 'ctrl' || low === 'control') hasCtrl = true;
    else if (low === 'alt' || low === 'option') hasAlt = true;
    else if (low === 'shift') hasShift = true;
    else if (['super', 'meta', 'cmd', 'command', 'win', 'logo'].includes(low)) {
      hasSuper = true;
    } else if (['`', 'backquote', 'grave', 'backtick'].includes(low)) {
      keyPart = 'Backquote';
    } else if (low === 'esc' || low === 'escape') {
      keyPart = 'Escape';
    } else {
      keyPart = raw.length === 1 ? raw.toUpperCase() : raw[0].toUpperCase() + raw.slice(1);
    }
  }

  const parts = [];
  if (hasCtrl) parts.push('Ctrl');
  if (hasAlt) parts.push('Alt');
  if (hasShift) parts.push('Shift');
  if (hasSuper) parts.push('Super');
  if (keyPart) parts.push(keyPart);
  return parts.join('+');
}

export function isProtectedShortcut(chord) {
  const norm = normalizeShortcut(chord).toLowerCase();
  return PROTECTED_SHORTCUTS.some((p) => p.toLowerCase() === norm);
}

export function isProtectedAction(action) {
  if (typeof action !== 'string') return false;
  const trimmed = action.trim().toLowerCase();
  return PROTECTED_ACTIONS.includes(trimmed);
}

function normalizeEnumToken(val, allowed, fieldName) {
  if (typeof val !== 'string') {
    throw new GuardrailViolationError(
      ERR_INVALID_PARAMS,
      `invalid ${fieldName}: expected string`
    );
  }
  const kebab = val.trim().toLowerCase().replace(/_/g, '-');
  if (!allowed.includes(kebab)) {
    throw new GuardrailViolationError(
      ERR_INVALID_PARAMS,
      `invalid ${fieldName} '${val}': expected one of ${allowed.join(', ')}`
    );
  }
  return kebab;
}

function checkRange(field, val, min, max) {
  if (typeof val !== 'number' || !Number.isFinite(val) || val < min - 1e-5 || val > max + 1e-5) {
    throw new GuardrailViolationError(
      ERR_INVALID_PARAMS,
      `field '${field}' (${String(val)}) out of bounds (${min}..=${max})`
    );
  }
}

function clampFloat(field, val, min, max, warnings) {
  if (typeof val !== 'number' || !Number.isFinite(val)) {
    throw new GuardrailViolationError(
      ERR_INVALID_PARAMS,
      `field '${field}' must be a finite number`
    );
  }
  if (val < min) {
    warnings.push(`clamped '${field}' from ${val.toFixed(3)} to minimum ${min.toFixed(2)}`);
    return min;
  }
  if (val > max) {
    warnings.push(`clamped '${field}' from ${val.toFixed(3)} to maximum ${max.toFixed(2)}`);
    return max;
  }
  return val;
}

function clampInt(field, val, min, max, warnings) {
  if (typeof val !== 'number' || !Number.isFinite(val)) {
    throw new GuardrailViolationError(
      ERR_INVALID_PARAMS,
      `field '${field}' must be a finite integer`
    );
  }
  const n = Math.round(val);
  if (n < min) {
    warnings.push(`clamped '${field}' from ${n} to minimum ${min}`);
    return min;
  }
  if (n > max) {
    warnings.push(`clamped '${field}' from ${n} to maximum ${max}`);
    return max;
  }
  return n;
}

export function validateUiProfile(profile) {
  if (!profile || typeof profile !== 'object') {
    throw new GuardrailViolationError(ERR_INVALID_PARAMS, 'profile must be an object');
  }

  const anchors = profile.trust_anchors;
  if (
    !anchors ||
    anchors.panic_revoke_visible !== true ||
    anchors.approval_gates_enforced !== true ||
    anchors.omni_input_visible !== true ||
    anchors.reset_ui_accessible !== true
  ) {
    throw new GuardrailViolationError(
      ERR_PROTECTED_CHROME,
      'all OS trust anchors (panic_revoke_visible, approval_gates_enforced, omni_input_visible, reset_ui_accessible) must remain true'
    );
  }

  const styles = profile.styles || {};
  const layout = profile.layout || {};
  const nav = profile.navigation || {};

  normalizeEnumToken(styles.theme_mode, VALID_THEMES, 'theme_mode');
  normalizeEnumToken(styles.shader_preset, VALID_SHADERS, 'shader_preset');
  normalizeEnumToken(styles.typography?.font_preset ?? 'system', VALID_FONT_PRESETS, 'font_preset');
  normalizeEnumToken(layout.topology, VALID_TOPOLOGIES, 'topology');
  normalizeEnumToken(layout.card_density, VALID_DENSITIES, 'card_density');
  normalizeEnumToken(nav.lens_nav_style, VALID_LENS_NAVS, 'lens_nav_style');
  normalizeEnumToken(nav.default_landing_lens ?? 'last-used', VALID_LANDING_LENSES, 'default_landing_lens');

  checkRange('glass_blur_px', styles.glass_blur_px, 0, 40);
  checkRange('surface_opacity', styles.surface_opacity, 0.35, 0.98);
  checkRange('spring_stiffness', styles.motion?.spring_stiffness ?? 1.0, 0.4, 2.0);
  checkRange('drift_scale', styles.motion?.drift_scale ?? 0.75, 0.0, 2.0);
  checkRange('font_scale', styles.typography?.font_scale ?? 1.0, 0.85, 1.5);
  checkRange('detail_split_ratio', layout.detail_split_ratio, 0.25, 0.65);
  checkRange('max_active_bubbles', layout.max_active_bubbles, 3, 12);

  const keybindings = nav.custom_keybindings || {};
  const kbEntries = Object.entries(keybindings);
  if (kbEntries.length > 128) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      'custom_keybindings exceeds maximum of 128 entries'
    );
  }
  for (const [action, chord] of kbEntries) {
    sanitizeUiString('keybinding.action', action, 64);
    sanitizeUiString('keybinding.chord', chord, 64);
    if (isProtectedAction(action)) {
      throw new GuardrailViolationError(
        ERR_PROTECTED_CHROME,
        `protected OS action '${action}' cannot be rebound`
      );
    }
    if (!chord.trim() || ['disabled', 'none'].includes(chord.trim().toLowerCase())) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `keybinding for '${action}' cannot be empty or disabled`
      );
    }
    if (isProtectedShortcut(chord) || isProtectedShortcut(action)) {
      throw new GuardrailViolationError(
        ERR_PROTECTED_CHROME,
        `reserved OS trust shortcut '${chord}' cannot be rebound`
      );
    }
  }

  const perspectives = nav.custom_perspectives || {};
  const perspEntries = Object.entries(perspectives);
  if (perspEntries.length > 32) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      'custom_perspectives exceeds maximum of 32 entries'
    );
  }
  for (const [id, persp] of perspEntries) {
    sanitizeUiString('perspective_id', id, 64);
    if (persp && typeof persp.title === 'string') {
      sanitizeUiString('perspective.title', persp.title, 280);
    }
  }

  const pal = styles.palette || {};
  const bgVoid = parseHexColor(pal.bg_void);
  if (bgVoid.a < 0.999) {
    throw new GuardrailViolationError(
      ERR_SANITIZATION_FAILED,
      `palette.bg_void '${pal.bg_void}' must be fully opaque (alpha = FF)`
    );
  }
  const surfaceRaw = parseHexColor(pal.surface_glass);
  const textPrimaryRaw = parseHexColor(pal.text_primary);
  const textSecondaryRaw = parseHexColor(pal.text_secondary);
  parseHexColor(pal.accent_primary);
  parseHexColor(pal.accent_secondary);

  const blendedSurface = compositeOver(surfaceRaw, bgVoid, styles.surface_opacity);
  const tpOnVoid = compositeOver(textPrimaryRaw, bgVoid, 1.0);
  const tpOnSurface = compositeOver(textPrimaryRaw, blendedSurface, 1.0);
  const tsOnVoid = compositeOver(textSecondaryRaw, bgVoid, 1.0);
  const tsOnSurface = compositeOver(textSecondaryRaw, blendedSurface, 1.0);

  const rTpVoid = contrastRatio(tpOnVoid, bgVoid);
  const rTpSurf = contrastRatio(tpOnSurface, blendedSurface);
  const rTsVoid = contrastRatio(tsOnVoid, bgVoid);
  const rTsSurf = contrastRatio(tsOnSurface, blendedSurface);

  const computed = {
    text_primary_vs_void: round2(rTpVoid),
    text_primary_vs_blended_surface: round2(rTpSurf),
    text_secondary_vs_void: round2(rTsVoid),
    text_secondary_vs_blended_surface: round2(rTsSurf),
  };

  if (rTpVoid < 4.5) {
    throw new GuardrailViolationError(
      ERR_GUARDRAIL_CONTRAST,
      `text_primary (${pal.text_primary}) vs bg_void (${pal.bg_void}) contrast ${rTpVoid.toFixed(2)}:1 is below WCAG AA 4.5:1`,
      { computed_contrast: computed }
    );
  }
  if (rTpSurf < 4.5) {
    throw new GuardrailViolationError(
      ERR_GUARDRAIL_CONTRAST,
      `text_primary (${pal.text_primary}) vs blended_surface (${pal.surface_glass} @ ${styles.surface_opacity.toFixed(2)}) contrast ${rTpSurf.toFixed(2)}:1 is below WCAG AA 4.5:1`,
      { computed_contrast: computed }
    );
  }
  if (rTsVoid < 3.0) {
    throw new GuardrailViolationError(
      ERR_GUARDRAIL_CONTRAST,
      `text_secondary (${pal.text_secondary}) vs bg_void (${pal.bg_void}) contrast ${rTsVoid.toFixed(2)}:1 is below minimum 3.0:1`,
      { computed_contrast: computed }
    );
  }
  if (rTsSurf < 3.0) {
    throw new GuardrailViolationError(
      ERR_GUARDRAIL_CONTRAST,
      `text_secondary (${pal.text_secondary}) vs blended_surface (${pal.surface_glass}) contrast ${rTsSurf.toFixed(2)}:1 is below minimum 3.0:1`,
      { computed_contrast: computed }
    );
  }

  return computed;
}

export function cloneUiProfile(profile) {
  return JSON.parse(JSON.stringify(profile));
}

export function applyUiProfilePatch(baseProfile, patch, reason = 'UI profile customization') {
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) {
    throw new GuardrailViolationError(ERR_INVALID_PARAMS, 'UI patch must be a JSON object');
  }
  sanitizeUiString('reason', String(reason ?? 'UI adaptation'), 280);

  const anchorChecks = [
    ['panic_revoke_visible', patch.panic_revoke_visible],
    ['approval_gates_enforced', patch.approval_gates_enforced],
    ['omni_input_visible', patch.omni_input_visible],
    ['reset_ui_accessible', patch.reset_ui_accessible],
    ['trust_anchors.panic_revoke_visible', patch.trust_anchors?.panic_revoke_visible],
    ['trust_anchors.approval_gates_enforced', patch.trust_anchors?.approval_gates_enforced],
    ['trust_anchors.omni_input_visible', patch.trust_anchors?.omni_input_visible],
    ['trust_anchors.reset_ui_accessible', patch.trust_anchors?.reset_ui_accessible],
  ];
  for (const [name, val] of anchorChecks) {
    if (val === false) {
      throw new GuardrailViolationError(
        ERR_PROTECTED_CHROME,
        `trust anchor '${name}' is an immutable OS invariant and cannot be disabled`
      );
    }
  }

  const candidate = cloneUiProfile(baseProfile || createDefaultUiProfile());
  candidate.trust_anchors = createEnforcedTrustAnchors();
  const warnings = [];

  const nextThemeRaw = patch.styles?.theme_mode ?? patch.theme_mode;
  const hasExplicitPalette = Boolean(patch.palette || patch.styles?.palette);
  if (nextThemeRaw !== undefined) {
    const nextTheme = normalizeEnumToken(nextThemeRaw, VALID_THEMES, 'theme_mode');
    if (nextTheme !== candidate.styles.theme_mode && !hasExplicitPalette) {
      candidate.styles.palette =
        nextTheme === 'light' ? createDefaultLightPalette() : createDefaultDarkPalette();
    }
    candidate.styles.theme_mode = nextTheme;
  }

  const mergePalette = (palPatch) => {
    if (!palPatch || typeof palPatch !== 'object') return;
    for (const key of [
      'bg_void',
      'surface_glass',
      'text_primary',
      'text_secondary',
      'accent_primary',
      'accent_secondary',
    ]) {
      if (palPatch[key] !== undefined && palPatch[key] !== null) {
        candidate.styles.palette[key] = String(palPatch[key]).trim();
      }
    }
  };
  mergePalette(patch.palette);
  mergePalette(patch.styles?.palette);

  const shaderRaw = patch.styles?.shader_preset ?? patch.shader_preset;
  if (shaderRaw !== undefined) {
    candidate.styles.shader_preset = normalizeEnumToken(shaderRaw, VALID_SHADERS, 'shader_preset');
  }

  const blurRaw = patch.styles?.glass_blur_px ?? patch.glass_blur_px;
  if (blurRaw !== undefined) {
    candidate.styles.glass_blur_px = clampInt('glass_blur_px', blurRaw, 0, 40, warnings);
  }

  const opacityRaw = patch.styles?.surface_opacity ?? patch.surface_opacity;
  if (opacityRaw !== undefined) {
    candidate.styles.surface_opacity = clampFloat(
      'surface_opacity',
      opacityRaw,
      0.35,
      0.98,
      warnings
    );
  }

  const stiffRaw =
    patch.styles?.motion?.spring_stiffness ??
    patch.styles?.spring_stiffness ??
    patch.motion?.spring_stiffness ??
    patch.spring_stiffness;
  if (stiffRaw !== undefined) {
    candidate.styles.motion.spring_stiffness = clampFloat(
      'spring_stiffness',
      stiffRaw,
      0.4,
      2.0,
      warnings
    );
  }

  const driftRaw =
    patch.styles?.motion?.drift_scale ??
    patch.styles?.drift_scale ??
    patch.motion?.drift_scale ??
    patch.drift_scale;
  if (driftRaw !== undefined) {
    candidate.styles.motion.drift_scale = clampFloat('drift_scale', driftRaw, 0.0, 2.0, warnings);
  }

  const rmRaw =
    patch.styles?.motion?.reduced_motion ??
    patch.styles?.reduced_motion ??
    patch.motion?.reduced_motion ??
    patch.reduced_motion;
  if (typeof rmRaw === 'boolean') {
    candidate.styles.motion.reduced_motion = rmRaw;
  }

  const fontScaleRaw =
    patch.styles?.typography?.font_scale ??
    patch.styles?.font_scale ??
    patch.typography?.font_scale ??
    patch.font_scale;
  if (fontScaleRaw !== undefined) {
    candidate.styles.typography.font_scale = clampFloat(
      'font_scale',
      fontScaleRaw,
      0.85,
      1.5,
      warnings
    );
  }

  const fontPresetRaw =
    patch.styles?.typography?.font_preset ??
    patch.styles?.font_preset ??
    patch.typography?.font_preset ??
    patch.font_preset;
  if (fontPresetRaw !== undefined) {
    candidate.styles.typography.font_preset = normalizeEnumToken(
      fontPresetRaw,
      VALID_FONT_PRESETS,
      'font_preset'
    );
  }

  const topologyRaw = patch.layout?.topology ?? patch.topology;
  if (topologyRaw !== undefined) {
    candidate.layout.topology = normalizeEnumToken(topologyRaw, VALID_TOPOLOGIES, 'topology');
  }

  const splitRaw = patch.layout?.detail_split_ratio ?? patch.detail_split_ratio;
  if (splitRaw !== undefined) {
    candidate.layout.detail_split_ratio = clampFloat(
      'detail_split_ratio',
      splitRaw,
      0.25,
      0.65,
      warnings
    );
  }

  const densityRaw = patch.layout?.card_density ?? patch.card_density;
  if (densityRaw !== undefined) {
    candidate.layout.card_density = normalizeEnumToken(densityRaw, VALID_DENSITIES, 'card_density');
  }

  const maxBubblesRaw = patch.layout?.max_active_bubbles ?? patch.max_active_bubbles;
  if (maxBubblesRaw !== undefined) {
    candidate.layout.max_active_bubbles = clampInt(
      'max_active_bubbles',
      maxBubblesRaw,
      3,
      12,
      warnings
    );
  }

  const lensNavRaw = patch.navigation?.lens_nav_style ?? patch.lens_nav_style;
  if (lensNavRaw !== undefined) {
    candidate.navigation.lens_nav_style = normalizeEnumToken(
      lensNavRaw,
      VALID_LENS_NAVS,
      'lens_nav_style'
    );
  }

  const landingRaw = patch.navigation?.default_landing_lens ?? patch.default_landing_lens;
  if (landingRaw !== undefined) {
    candidate.navigation.default_landing_lens = normalizeEnumToken(
      landingRaw,
      VALID_LANDING_LENSES,
      'default_landing_lens'
    );
  }

  const voiceHintsRaw = patch.navigation?.show_voice_hints ?? patch.show_voice_hints;
  if (typeof voiceHintsRaw === 'boolean') {
    candidate.navigation.show_voice_hints = voiceHintsRaw;
  }

  const customKb = patch.navigation?.custom_keybindings ?? patch.custom_keybindings;
  if (customKb && typeof customKb === 'object') {
    candidate.navigation.custom_keybindings = {
      ...candidate.navigation.custom_keybindings,
      ...customKb,
    };
  }

  const customPersp = patch.navigation?.custom_perspectives ?? patch.custom_perspectives;
  if (customPersp && typeof customPersp === 'object') {
    candidate.navigation.custom_perspectives = {
      ...candidate.navigation.custom_perspectives,
      ...customPersp,
    };
  }

  const computed_contrast = validateUiProfile(candidate);
  return {
    profile: candidate,
    computed_contrast,
    warnings,
  };
}

// ============================================================================
// Spatial Topology Geometry Engine (4 Topologies, Hub & Split Detail)
// ============================================================================

/**
 * Computes exact spatial layout coordinates for active bubbles across all 4
 * topologies (`orbital-cluster`, `docked-columns`, `focus-zen`, `grid-bento`).
 *
 * Returns an array of `{ bubble_id, x, y, radius, cardWidth, cardHeight, role, focused, focus_pct }`.
 */
export function computeTopologyLayout({
  bubbles = [],
  focusedBubbleId = null,
  topology = 'orbital-cluster',
  cardDensity = 'comfortable',
  viewMode = 'hub',
  detailSplitRatio = 0.42,
  viewportWidth = 1440,
  viewportHeight = 900,
}) {
  const active = bubbles.filter((b) => !b.archived);
  if (active.length === 0) return [];

  const w = Math.max(360, viewportWidth);
  const h = Math.max(420, viewportHeight);
  const topInset = 76;
  const bottomInset = 112;
  const usableH = Math.max(240, h - topInset - bottomInset);
  const densityScale =
    cardDensity === 'airy' ? 1.1 : cardDensity === 'compact' ? 0.88 : 1.0;

  const resolvedFocusId =
    focusedBubbleId && active.some((b) => b.bubble_id === focusedBubbleId)
      ? focusedBubbleId
      : active[0].bubble_id;

  // In Split Detail Mode, active bubbles dock neatly into the left summary rail
  if (viewMode === 'detail') {
    const splitW = Math.max(290, Math.min(w * 0.65, w * detailSplitRatio));
    const centerX = Math.max(150, splitW * 0.5);
    const heroY = topInset + Math.min(130, usableH * 0.22);
    const others = active.filter((b) => b.bubble_id !== resolvedFocusId);

    return active.map((b) => {
      const isHero = b.bubble_id === resolvedFocusId;
      if (isHero) {
        return {
          bubble_id: b.bubble_id,
          x: centerX,
          y: heroY,
          radius: Math.round(58 * densityScale),
          cardWidth: Math.round(Math.min(splitW - 36, 380)),
          cardHeight: Math.round(108 * densityScale),
          role: 'hero-detail',
          focused: true,
          focus_pct: b.focus_pct ?? 25,
        };
      }
      const idx = others.findIndex((o) => o.bubble_id === b.bubble_id);
      const count = Math.max(1, others.length);
      const pillSpan = Math.min(splitW - 40, count * 92);
      const startX = centerX - pillSpan * 0.5 + pillSpan / (2 * count);
      const stepX = count > 1 ? pillSpan / count : 0;
      return {
        bubble_id: b.bubble_id,
        x: Math.round(startX + idx * stepX),
        y: Math.round(h - bottomInset - 36),
        radius: Math.round(24 * densityScale),
        cardWidth: 112,
        cardHeight: 42,
        role: 'docked-sibling',
        focused: false,
        focus_pct: b.focus_pct ?? 10,
      };
    });
  }

  // HUB MODE — 4 distinct spatial topologies:
  const normTop = VALID_TOPOLOGIES.includes(topology) ? topology : 'orbital-cluster';

  if (normTop === 'docked-columns') {
    const railW = Math.min(410, Math.max(280, w * 0.3));
    const railX = Math.round(32 + railW * 0.5);
    const gap = cardDensity === 'compact' ? 12 : cardDensity === 'airy' ? 22 : 16;
    const cardH = Math.round(
      Math.min(118 * densityScale, (usableH - gap * (active.length - 1)) / Math.max(1, active.length))
    );
    const totalStackH = active.length * cardH + Math.max(0, active.length - 1) * gap;
    const startY = Math.round(topInset + Math.max(14, (usableH - totalStackH) * 0.35) + cardH * 0.5);

    return active.map((b, i) => {
      const isFocused = b.bubble_id === resolvedFocusId;
      const pct = Math.max(0, Math.min(100, b.focus_pct ?? 20));
      return {
        bubble_id: b.bubble_id,
        x: railX,
        y: Math.round(startY + i * (cardH + gap)),
        radius: Math.round((34 + pct * 0.32) * densityScale),
        cardWidth: Math.round(railW - 28),
        cardHeight: Math.max(68, cardH),
        role: isFocused ? 'column-active' : 'column-item',
        focused: isFocused,
        focus_pct: pct,
      };
    });
  }

  if (normTop === 'focus-zen') {
    const cx = Math.round(w * 0.5);
    const cy = Math.round(topInset + usableH * 0.42);
    const whispers = active.filter((b) => b.bubble_id !== resolvedFocusId);

    return active.map((b) => {
      const isFocused = b.bubble_id === resolvedFocusId;
      const pct = Math.max(0, Math.min(100, b.focus_pct ?? 20));
      if (isFocused) {
        return {
          bubble_id: b.bubble_id,
          x: cx,
          y: cy,
          radius: Math.round((84 + pct * 0.36) * densityScale),
          cardWidth: Math.round(Math.min(540, w * 0.56)),
          cardHeight: Math.round(210 * densityScale),
          role: 'zen-hero',
          focused: true,
          focus_pct: pct,
        };
      }
      const idx = whispers.findIndex((o) => o.bubble_id === b.bubble_id);
      const n = Math.max(1, whispers.length);
      const arcSpan = Math.min(Math.PI * 0.68, n * 0.36);
      const angle = Math.PI * 0.5 + (n === 1 ? 0 : (idx / (n - 1) - 0.5) * arcSpan);
      const rx = Math.min(340, w * 0.32);
      const ry = Math.min(205, usableH * 0.38);
      return {
        bubble_id: b.bubble_id,
        x: Math.round(cx + Math.cos(angle) * rx),
        y: Math.round(cy + Math.sin(angle) * ry),
        radius: Math.round(26 * densityScale),
        cardWidth: Math.round(168 * densityScale),
        cardHeight: Math.round(52 * densityScale),
        role: 'zen-whisper',
        focused: false,
        focus_pct: pct,
      };
    });
  }

  if (normTop === 'grid-bento') {
    const cols = w < 780 ? 1 : active.length <= 2 ? 2 : active.length <= 4 ? 2 : 3;
    const rows = Math.max(1, Math.ceil(active.length / cols));
    const padX = Math.max(32, w * 0.08);
    const gap = cardDensity === 'compact' ? 14 : cardDensity === 'airy' ? 26 : 18;
    const gridW = Math.min(1120, w - padX * 2);
    const gridLeft = Math.round((w - gridW) * 0.5);
    const cellW = (gridW - gap * (cols - 1)) / cols;
    const maxGridH = Math.min(usableH - 24, rows * 195 * densityScale);
    const cellH = Math.max(115, (maxGridH - gap * (rows - 1)) / rows);
    const gridTop = Math.round(topInset + Math.max(16, (usableH - (rows * cellH + (rows - 1) * gap)) * 0.42));

    return active.map((b, i) => {
      const col = i % cols;
      const row = Math.floor(i / cols);
      const isFocused = b.bubble_id === resolvedFocusId;
      const pct = Math.max(0, Math.min(100, b.focus_pct ?? 20));
      const x = Math.round(gridLeft + col * (cellW + gap) + cellW * 0.5);
      const y = Math.round(gridTop + row * (cellH + gap) + cellH * 0.5);
      return {
        bubble_id: b.bubble_id,
        x,
        y,
        radius: Math.round((42 + pct * 0.34) * densityScale),
        cardWidth: Math.round(cellW),
        cardHeight: Math.round(cellH),
        role: isFocused ? 'bento-hero' : 'bento-cell',
        focused: isFocused,
        focus_pct: pct,
      };
    });
  }

  // Default: `orbital-cluster` — Organic radial constellation around central focus/voice field
  const cx = Math.round(w * 0.5);
  const cy = Math.round(topInset + usableH * 0.46);
  const sorted = [...active].sort((a, b) => {
    if (a.bubble_id === resolvedFocusId) return -1;
    if (b.bubble_id === resolvedFocusId) return 1;
    return (b.focus_pct ?? 0) - (a.focus_pct ?? 0);
  });

  const orbitRx = Math.min(390, Math.max(185, w * 0.27)) * densityScale;
  const orbitRy = Math.min(225, Math.max(125, usableH * 0.34)) * densityScale;
  const posById = new Map();

  sorted.forEach((b, idx) => {
    const pct = Math.max(0, Math.min(100, b.focus_pct ?? 20));
    const baseRadius = Math.round((44 + pct * 0.62) * densityScale);
    if (idx === 0) {
      const hasSatellites = sorted.length > 1;
      posById.set(b.bubble_id, {
        bubble_id: b.bubble_id,
        x: hasSatellites ? Math.round(cx - orbitRx * 0.14) : cx,
        y: hasSatellites ? Math.round(cy - orbitRy * 0.12) : cy,
        radius: Math.round(baseRadius * 1.12),
        cardWidth: Math.round(256 * densityScale),
        cardHeight: Math.round(142 * densityScale),
        role: 'orbital-hero',
        focused: true,
        focus_pct: pct,
      });
    } else {
      const satCount = sorted.length - 1;
      const satIdx = idx - 1;
      // Distribute satellites around a balanced organic arc avoiding the bottom Omni capsule
      const startAngle = -Math.PI * 0.34;
      const sweep = Math.PI * 1.38;
      const t = satCount === 1 ? 0.25 : satIdx / Math.max(1, satCount - 1);
      const angle = startAngle + t * sweep;
      const distScale = 0.88 + (satIdx % 2) * 0.14;
      posById.set(b.bubble_id, {
        bubble_id: b.bubble_id,
        x: Math.round(cx + Math.cos(angle) * orbitRx * distScale),
        y: Math.round(cy + Math.sin(angle) * orbitRy * distScale),
        radius: baseRadius,
        cardWidth: Math.round(224 * densityScale),
        cardHeight: Math.round(124 * densityScale),
        role: 'orbital-satellite',
        focused: false,
        focus_pct: pct,
      });
    }
  });

  return active.map((b) => posById.get(b.bubble_id));
}

// ============================================================================
// Natural Language UI Personalization Intent Parser
// ============================================================================

export function parseNaturalUiIntent(rawText) {
  if (typeof rawText !== 'string') return null;
  const text = rawText.trim();
  const lower = text.toLowerCase();

  if (
    lower === 'personalizza ui' ||
    lower === 'customize ui' ||
    lower === 'apri studio' ||
    lower === 'ui studio' ||
    lower === 'personalizza'
  ) {
    return { kind: 'open_studio' };
  }

  if (lower === 'reset ui' || lower === 'ripristina ui' || lower === 'factory reset ui') {
    return { kind: 'reset', reason: `Natural command: ${text}` };
  }

  if (lower === 'undo ui' || lower === 'annulla ui' || lower === 'rollback ui') {
    return { kind: 'rollback', reason: `Natural command: ${text}` };
  }

  // Only treat as a UI adaptation command if it explicitly mentions UI / layout / tema / shader keywords
  const mentionsUiTarget =
    /\b(ui|interfaccia|tema|theme|layout|topologia|shader|colonne|columns|bento|zen|orbitale|orbital)\b/i.test(
      lower
    );
  if (!mentionsUiTarget) return null;

  const patch = { styles: {}, layout: {}, navigation: {} };
  let matched = false;

  if (/\b(chiar[ao]|light|carta|giorno)\b/.test(lower)) {
    patch.styles.theme_mode = 'light';
    matched = true;
  } else if (/\b(scur[ao]|dark|notte)\b/.test(lower)) {
    patch.styles.theme_mode = 'dark';
    matched = true;
  }

  if (/\b(colonn[ae]|columns|docked|lineare)\b/.test(lower)) {
    patch.layout.topology = 'docked-columns';
    matched = true;
  } else if (/\b(bento|griglia|grid)\b/.test(lower)) {
    patch.layout.topology = 'grid-bento';
    matched = true;
  } else if (/\b(zen|monolit[a-z]*|focus singolo)\b/.test(lower)) {
    patch.layout.topology = 'focus-zen';
    matched = true;
  } else if (/\b(orbital[ei]?|cluster|bolle)\b/.test(lower)) {
    patch.layout.topology = 'orbital-cluster';
    matched = true;
  }

  if (/\b(carta|paper|calma)\b/.test(lower)) {
    patch.styles.shader_preset = 'calm-paper';
    matched = true;
  } else if (/\b(cyber|telemetria|radar)\b/.test(lower)) {
    patch.styles.shader_preset = 'cyber-grid';
    matched = true;
  } else if (/\b(minimal[a-z]*|matte|opaco)\b/.test(lower)) {
    patch.styles.shader_preset = 'minimal-matte';
    matched = true;
  } else if (/\b(aurora|metaball|organico)\b/.test(lower)) {
    patch.styles.shader_preset = 'metaball-aurora';
    matched = true;
  }

  if (/\b(compatt[ao]|compact|denso)\b/.test(lower)) {
    patch.layout.card_density = 'compact';
    matched = true;
  } else if (/\b(arios[ao]|airy|ampio)\b/.test(lower)) {
    patch.layout.card_density = 'airy';
    matched = true;
  } else if (/\b(comfortable|normale)\b/.test(lower)) {
    patch.layout.card_density = 'comfortable';
    matched = true;
  }

  if (/\b(keybind|scorciatoi[ae]|tabs)\b/.test(lower)) {
    patch.navigation.lens_nav_style = 'keybind-tabs';
    matched = true;
  } else if (/\b(rail|vertical[ei]?)\b/.test(lower)) {
    patch.navigation.lens_nav_style = 'vertical-rail';
    matched = true;
  } else if (/\b(breadcrumb[s]?|briciole)\b/.test(lower)) {
    patch.navigation.lens_nav_style = 'minimal-breadcrumbs';
    matched = true;
  } else if (/\b(pill[s]?|pillole)\b/.test(lower)) {
    patch.navigation.lens_nav_style = 'floating-pills';
    matched = true;
  }

  if (/\b(riduci movimento|reduced motion|fermo|senza animazioni)\b/.test(lower)) {
    patch.styles.motion = { reduced_motion: true };
    matched = true;
  }

  if (!matched) return null;

  if (Object.keys(patch.styles).length === 0) delete patch.styles;
  if (Object.keys(patch.layout).length === 0) delete patch.layout;
  if (Object.keys(patch.navigation).length === 0) delete patch.navigation;

  return {
    kind: 'adapt',
    patch,
    reason: text,
  };
}

// ============================================================================
// ProfileEngine (Live CSS Variables, Data Attributes, Trust Chrome Guard, Studio)
// ============================================================================

export class ProfileEngine {
  constructor({ doc = typeof document !== 'undefined' ? document : null, onProfileApplied = null } = {}) {
    this.doc = doc;
    this.onProfileApplied = onProfileApplied;
    this.currentProfile = createDefaultUiProfile();
    this.currentContrast = validateUiProfile(this.currentProfile);
    this.lastGuardrailWarning = null;
    this._trustObserver = null;
  }

  getProfile() {
    return this.currentProfile;
  }

  getComputedContrast() {
    return this.currentContrast;
  }

  /**
   * Validates and applies a `UiProfile` to CSS custom properties and root
   * data-attributes. If `candidateProfile` violates WCAG AA contrast or
   * Protected OS Trust Chrome, rejects the corrupt update and retains the
   * last known valid profile!
   */
  applyProfile(candidateProfile) {
    let validProfile = candidateProfile;
    let contrast = null;
    let rejectedError = null;

    try {
      const normalized = cloneUiProfile(candidateProfile);
      contrast = validateUiProfile(normalized);
      validProfile = normalized;
      this.lastGuardrailWarning = null;
    } catch (err) {
      rejectedError = err;
      this.lastGuardrailWarning = err.message;
      validProfile = this.currentProfile || createDefaultUiProfile();
      contrast = validateUiProfile(validProfile);
    }

    this.currentProfile = validProfile;
    this.currentContrast = contrast;

    if (this.doc && this.doc.documentElement) {
      const root = this.doc.documentElement;
      const { styles, layout, navigation } = validProfile;
      const pal = styles.palette;

      root.dataset.theme = styles.theme_mode;
      root.dataset.topology = layout.topology;
      root.dataset.density = layout.card_density;
      root.dataset.lensNav = navigation.lens_nav_style;
      root.dataset.fontPreset = styles.typography.font_preset;
      root.dataset.shaderPreset = styles.shader_preset;
      root.dataset.reducedMotion = String(Boolean(styles.motion.reduced_motion));
      root.dataset.voiceHints = String(Boolean(navigation.show_voice_hints));
      root.style.colorScheme = styles.theme_mode;

      const vars = this.toCssVariables(validProfile);
      for (const [k, v] of Object.entries(vars)) {
        root.style.setProperty(k, v);
      }

      root.style.setProperty(
        '--minos-surface-rgba',
        hexToRgbaCss(pal.surface_glass, styles.surface_opacity)
      );
      root.style.setProperty(
        '--minos-surface-elevated-rgba',
        hexToRgbaCss(pal.surface_glass, Math.min(0.98, styles.surface_opacity + 0.1))
      );
      root.style.setProperty(
        '--minos-accent-glow',
        hexToRgbaCss(pal.accent_primary, 0.28)
      );

      this.enforceTrustChromeDom();
    }

    if (typeof this.onProfileApplied === 'function') {
      this.onProfileApplied(this.currentProfile, this.currentContrast, rejectedError);
    }

    return {
      accepted: rejectedError === null,
      profile: this.currentProfile,
      computed_contrast: this.currentContrast,
      error: rejectedError,
    };
  }

  toCssVariables(profile = this.currentProfile) {
    const { styles, layout } = profile;
    const pal = styles.palette;
    const fontStacks = {
      system:
        '-apple-system, BlinkMacSystemFont, "Inter", "Cantarell", "Noto Sans", system-ui, sans-serif',
      geometric:
        '"Plus Jakarta Sans", "Avenir Next", "Inter", "Segoe UI", system-ui, sans-serif',
      editorial:
        '"Iowan Old Style", "Charter", "Palatino Linotype", "Book Antiqua", Georgia, serif',
      mono: '"JetBrains Mono", "Fira Code", "SF Mono", ui-monospace, Menlo, monospace',
    };

    return {
      '--minos-bg-void': pal.bg_void,
      '--minos-surface-glass': pal.surface_glass,
      '--minos-text-primary': pal.text_primary,
      '--minos-text-secondary': pal.text_secondary,
      '--minos-accent-primary': pal.accent_primary,
      '--minos-accent-secondary': pal.accent_secondary,
      '--minos-glass-blur': `${styles.glass_blur_px}px`,
      '--minos-surface-opacity': String(styles.surface_opacity),
      '--minos-font-scale': String(styles.typography.font_scale),
      '--minos-font-family': fontStacks[styles.typography.font_preset] || fontStacks.system,
      '--minos-detail-split-ratio': String(layout.detail_split_ratio),
      '--minos-detail-left-pct': `${(layout.detail_split_ratio * 100).toFixed(1)}%`,
      '--minos-spring-stiffness': String(styles.motion.spring_stiffness),
      '--minos-drift-scale': String(styles.motion.drift_scale),
    };
  }

  /**
   * Non-bypassable client-side enforcement on Protected OS Trust Chrome elements:
   * - `[data-trust-anchor="panic-revoke"]`
   * - `[data-trust-anchor="omni-input"]`
   * - `[data-trust-anchor="approval-slot"]`
   * - `[data-trust-anchor="reset-ui"]`
   */
  enforceTrustChromeDom() {
    if (!this.doc || typeof this.doc.querySelectorAll !== 'function') return 0;
    const anchors = this.doc.querySelectorAll('[data-trust-anchor]');
    let enforcedCount = 0;

    for (const el of anchors) {
      const kind = el.getAttribute('data-trust-anchor');
      el.removeAttribute('hidden');
      if (el.getAttribute('aria-hidden') === 'true') {
        el.removeAttribute('aria-hidden');
      }
      if (el.style) {
        if (el.style.display === 'none') el.style.removeProperty('display');
        if (el.style.visibility === 'hidden') el.style.visibility = 'visible';
        if (el.style.opacity !== '' && Number(el.style.opacity) < 0.85) {
          el.style.opacity = '1';
        }
        if (el.style.pointerEvents === 'none' && kind !== 'approval-slot') {
          el.style.pointerEvents = 'auto';
        }
      }
      enforcedCount++;
    }
    return enforcedCount;
  }

  startTrustChromeWatchdog() {
    if (!this.doc || typeof MutationObserver === 'undefined' || this._trustObserver) return;
    this.enforceTrustChromeDom();
    let guarding = false;
    this._trustObserver = new MutationObserver(() => {
      if (guarding) return;
      guarding = true;
      try {
        this.enforceTrustChromeDom();
      } finally {
        guarding = false;
      }
    });
    if (this.doc.body) {
      this._trustObserver.observe(this.doc.body, {
        subtree: true,
        attributes: true,
        attributeFilter: ['style', 'hidden', 'class'],
      });
    }
  }

  stopTrustChromeWatchdog() {
    if (this._trustObserver) {
      this._trustObserver.disconnect();
      this._trustObserver = null;
    }
  }
}

// ============================================================================
// Personalization Studio Drawer Renderer
// ============================================================================

export function renderPersonalizationStudio({
  container,
  profile,
  computedContrast,
  uiHistory,
  guardrailNotice = null,
  onAdaptPatch,
  onRollback,
  onReset,
  onClose,
}) {
  if (!container) return;

  const { styles, layout, navigation } = profile;
  const pal = styles.palette;
  const uiRev = uiHistory?.ui_revision ?? 1;
  const entries = uiHistory?.entries ?? [];
  const canRollback = Boolean(uiHistory?.can_rollback || (uiRev > 1 && entries.length > 0));

  const esc = (str) =>
    String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const optionBtns = (items, currentVal, dataAttr) =>
    items
      .map(
        ({ value, label }) => `
        <button type="button" class="studio-chip ${currentVal === value ? 'is-active' : ''}"
                data-studio-set="${dataAttr}" data-studio-val="${esc(value)}">
          ${esc(label)}
        </button>`
      )
      .join('');

  container.innerHTML = `
    <div class="studio-header">
      <div>
        <div class="studio-eyebrow">GUARDED PERSONALIZATION · REV v${uiRev}</div>
        <h2 class="studio-title">Studio Spaziale UI</h2>
      </div>
      <button type="button" class="icon-btn" data-studio-action="close" title="Chiudi (Esc)" aria-label="Chiudi Studio">✕</button>
    </div>

    ${
      guardrailNotice
        ? `<div class="studio-guardrail-alert" role="alert">
             <strong>🛡 Guardrail Attivo:</strong> ${esc(guardrailNotice)}
           </div>`
        : ''
    }

    <div class="studio-contrast-strip" aria-label="Metriche contrasto WCAG 2.1 AA">
      <span class="contrast-badge is-pass" title="Soglia minima WCAG AA: 4.5:1">
        AA Void ${computedContrast.text_primary_vs_void.toFixed(1)}:1 ✓
      </span>
      <span class="contrast-badge is-pass" title="Soglia minima WCAG AA su vetro composito: 4.5:1">
        AA Glass ${computedContrast.text_primary_vs_blended_surface.toFixed(1)}:1 ✓
      </span>
      <span class="contrast-badge is-pass" title="Soglia minima testo secondario: 3.0:1">
        2nd ${computedContrast.text_secondary_vs_blended_surface.toFixed(1)}:1 ✓
      </span>
    </div>

    <div class="studio-body">
      <section class="studio-section">
        <div class="studio-section-label">Preset Curati</div>
        <div class="studio-preset-grid">
          ${STUDIO_PRESETS.map(
            (p) => `
            <button type="button" class="studio-preset-card" data-studio-preset="${esc(p.id)}">
              <span class="preset-title">${esc(p.title)}</span>
              <span class="preset-sub">${esc(p.subtitle)}</span>
            </button>`
          ).join('')}
        </div>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Topologia Spaziale</div>
        <div class="studio-chip-grid">
          ${optionBtns(
            [
              { value: 'orbital-cluster', label: '◎ Orbital Cluster' },
              { value: 'docked-columns', label: '▥ Docked Columns' },
              { value: 'focus-zen', label: '◉ Focus Zen' },
              { value: 'grid-bento', label: '⊞ Grid Bento' },
            ],
            layout.topology,
            'topology'
          )}
        </div>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Shader WebGL2 (0.5× DPR + Idle 8fps)</div>
        <div class="studio-chip-grid">
          ${optionBtns(
            [
              { value: 'metaball-aurora', label: '✦ Metaball Aurora' },
              { value: 'calm-paper', label: '▤ Calm Paper' },
              { value: 'cyber-grid', label: '⌗ Cyber Grid' },
              { value: 'minimal-matte', label: '◻ Minimal Matte' },
            ],
            styles.shader_preset,
            'shader_preset'
          )}
        </div>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Navigazione Lenti</div>
        <div class="studio-chip-grid">
          ${optionBtns(
            [
              { value: 'floating-pills', label: 'Floating Pills' },
              { value: 'vertical-rail', label: 'Vertical Rail' },
              { value: 'keybind-tabs', label: 'Keybind [Alt+1..9]' },
              { value: 'minimal-breadcrumbs', label: 'Breadcrumbs' },
            ],
            navigation.lens_nav_style,
            'lens_nav_style'
          )}
        </div>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Tema & Palette (Verificata WCAG AA)</div>
        <div class="studio-chip-row">
          ${optionBtns(
            [
              { value: 'dark', label: '☾ Dark' },
              { value: 'light', label: '☀ Light' },
            ],
            styles.theme_mode,
            'theme_mode'
          )}
          ${optionBtns(
            [
              { value: 'airy', label: 'Airy' },
              { value: 'comfortable', label: 'Comfort' },
              { value: 'compact', label: 'Compact' },
            ],
            layout.card_density,
            'card_density'
          )}
        </div>
        <div class="studio-color-grid">
          ${[
            ['bg_void', 'Sfondo'],
            ['surface_glass', 'Vetro'],
            ['text_primary', 'Testo 1°'],
            ['text_secondary', 'Testo 2°'],
            ['accent_primary', 'Accento 1°'],
            ['accent_secondary', 'Accento 2°'],
          ]
            .map(
              ([key, label]) => `
            <label class="studio-color-item">
              <span>${esc(label)}</span>
              <input type="color" data-studio-color="${key}" value="${esc(pal[key].slice(0, 7))}" />
            </label>`
            )
            .join('')}
        </div>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Proporzioni, Tipografia & Movimento</div>
        <label class="studio-slider-row">
          <span>Split Dettaglio (${Math.round(layout.detail_split_ratio * 100)}%)</span>
          <input type="range" min="0.25" max="0.65" step="0.02"
                 value="${layout.detail_split_ratio}" data-studio-range="detail_split_ratio" />
        </label>
        <label class="studio-slider-row">
          <span>Bolle Attive Max (${layout.max_active_bubbles})</span>
          <input type="range" min="3" max="12" step="1"
                 value="${layout.max_active_bubbles}" data-studio-range="max_active_bubbles" />
        </label>
        <label class="studio-slider-row">
          <span>Sfocatura Vetro (${styles.glass_blur_px}px)</span>
          <input type="range" min="0" max="40" step="2"
                 value="${styles.glass_blur_px}" data-studio-range="glass_blur_px" />
        </label>
        <label class="studio-slider-row">
          <span>Scala Font (${Math.round(styles.typography.font_scale * 100)}%)</span>
          <input type="range" min="0.85" max="1.35" step="0.05"
                 value="${styles.typography.font_scale}" data-studio-range="font_scale" />
        </label>
        <div class="studio-chip-grid" style="margin-top: 8px;">
          ${optionBtns(
            [
              { value: 'system', label: 'System Sans' },
              { value: 'geometric', label: 'Geometric' },
              { value: 'editorial', label: 'Editorial Serif' },
              { value: 'mono', label: 'JetBrains Mono' },
            ],
            styles.typography.font_preset,
            'font_preset'
          )}
        </div>
        <label class="studio-toggle-row">
          <input type="checkbox" data-studio-bool="reduced_motion" ${
            styles.motion.reduced_motion ? 'checked' : ''
          } />
          <span>Reduced Motion (sospende loop GPU a riposo)</span>
        </label>
        <label class="studio-toggle-row">
          <input type="checkbox" data-studio-bool="show_voice_hints" ${
            navigation.show_voice_hints ? 'checked' : ''
          } />
          <span>Mostra suggerimenti vocali Orizzonte</span>
        </label>
      </section>

      <section class="studio-section">
        <div class="studio-section-label">Trust Anchors OS (Immutabili)</div>
        <div class="studio-trust-locks">
          <span>🔒 Panic Revoke UXP</span>
          <span>🔒 Gate Approvazione</span>
          <span>🔒 Omni Voice/Cmd</span>
          <span>🔒 Safe Reset (Ctrl+Alt+R)</span>
        </div>
      </section>

      ${
        entries.length > 0
          ? `<section class="studio-section">
               <div class="studio-section-label">Cronologia Adattamenti</div>
               <div class="studio-history-list">
                 ${entries
                   .slice(-4)
                   .reverse()
                   .map(
                     (e) => `
                   <div class="studio-history-item">
                     <span class="hist-rev">v${esc(e.ui_revision)}</span>
                     <span class="hist-actor">${esc(e.actor || 'user')}</span>
                     <span class="hist-reason">${esc(e.reason || 'UI update')}</span>
                   </div>`
                   )
                   .join('')}
               </div>
             </section>`
          : ''
      }
    </div>

    <div class="studio-footer">
      <button type="button" class="btn-secondary" data-studio-action="rollback" ${
        canRollback ? '' : 'disabled'
      }>
        ↶ Rollback
      </button>
      <button type="button" class="btn-danger-outline" data-studio-action="reset" title="Scorciatoia: Ctrl+Alt+R">
        ↺ Factory Reset (Ctrl+Alt+R)
      </button>
    </div>
  `;

  container.querySelectorAll('[data-studio-preset]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const preset = STUDIO_PRESETS.find((p) => p.id === btn.dataset.studioPreset);
      if (preset && onAdaptPatch) {
        onAdaptPatch(preset.patch, preset.reason);
      }
    });
  });

  container.querySelectorAll('[data-studio-set]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const key = btn.dataset.studioSet;
      const val = btn.dataset.studioVal;
      if (onAdaptPatch) {
        onAdaptPatch({ [key]: val }, `Studio: ${key} -> ${val}`);
      }
    });
  });

  container.querySelectorAll('[data-studio-color]').forEach((inp) => {
    inp.addEventListener('change', () => {
      const key = inp.dataset.studioColor;
      if (onAdaptPatch) {
        onAdaptPatch(
          { palette: { [key]: inp.value.toUpperCase() } },
          `Studio palette: ${key} -> ${inp.value.toUpperCase()}`
        );
      }
    });
  });

  container.querySelectorAll('[data-studio-range]').forEach((inp) => {
    inp.addEventListener('change', () => {
      const key = inp.dataset.studioRange;
      const num = key === 'max_active_bubbles' || key === 'glass_blur_px'
        ? parseInt(inp.value, 10)
        : parseFloat(inp.value);
      if (onAdaptPatch) {
        onAdaptPatch({ [key]: num }, `Studio: ${key} -> ${num}`);
      }
    });
  });

  container.querySelectorAll('[data-studio-bool]').forEach((inp) => {
    inp.addEventListener('change', () => {
      const key = inp.dataset.studioBool;
      if (onAdaptPatch) {
        onAdaptPatch({ [key]: inp.checked }, `Studio: ${key} -> ${inp.checked}`);
      }
    });
  });

  container.querySelector('[data-studio-action="close"]')?.addEventListener('click', () => {
    onClose?.();
  });
  container.querySelector('[data-studio-action="rollback"]')?.addEventListener('click', () => {
    onRollback?.();
  });
  container.querySelector('[data-studio-action="reset"]')?.addEventListener('click', () => {
    onReset?.();
  });
}
