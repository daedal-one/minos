/**
 * MinOS AgentShell — Half-Resolution (`0.5x` DPR) WebGL2 Spatial Stage,
 * Idle FPS Power Governor (60fps -> 8fps / sleep), & Canvas2D FX Overlay.
 */

import { hexToRgbVec3 } from '../adaptation/profile-engine.js';

export const SHADER_PRESET_INDEX = Object.freeze({
  'metaball-aurora': 0,
  'calm-paper': 1,
  'cyber-grid': 2,
  'minimal-matte': 3,
});

const BUBBLE_ACCENT_CYCLE = [
  '#38BDF8', // Sky
  '#A78BFA', // Violet
  '#34D399', // Emerald
  '#F59E0B', // Amber
  '#FB7185', // Rose
  '#60A5FA', // Blue
];

// ============================================================================
// Idle FPS Power Governor (60fps active -> ~8fps idle after 1.5s, or 0fps sleep)
// ============================================================================

export class IdleFpsGovernor {
  constructor({
    activeFps = 60,
    idleFps = 8,
    idleTimeoutMs = 1500,
    reducedMotion = false,
    nowMs = 0,
  } = {}) {
    this.activeFps = activeFps;
    this.idleFps = idleFps;
    this.idleTimeoutMs = idleTimeoutMs;
    this.reducedMotion = Boolean(reducedMotion);

    this.lastActivityMs = nowMs;
    this.lastRenderMs = -Infinity;
    this.needsStaticDraw = true;
    this.lastWakeReason = 'init';

    this.flags = {
      springActive: false,
      voiceActive: false,
      holdPopActive: false,
      particlesActive: false,
    };
  }

  setReducedMotion(enabled, nowMs = 0) {
    const next = Boolean(enabled);
    if (this.reducedMotion !== next) {
      this.reducedMotion = next;
      this.needsStaticDraw = true;
      if (!next) {
        this.wake('motion_resumed', nowMs);
      }
    }
  }

  wake(reason = 'interaction', nowMs = 0) {
    this.lastWakeReason = reason;
    this.lastActivityMs = nowMs;
    this.needsStaticDraw = true;
  }

  setContinuousActivity(partialFlags = {}, nowMs = 0) {
    let anyBecameActive = false;
    for (const key of ['springActive', 'voiceActive', 'holdPopActive', 'particlesActive']) {
      if (partialFlags[key] !== undefined) {
        const nextVal = Boolean(partialFlags[key]);
        if (nextVal) anyBecameActive = true;
        this.flags[key] = nextVal;
      } else if (this.flags[key]) {
        anyBecameActive = true;
      }
    }
    if (anyBecameActive) {
      this.lastActivityMs = nowMs;
    }
  }

  hasContinuousActivity() {
    return (
      this.flags.springActive ||
      this.flags.voiceActive ||
      this.flags.holdPopActive ||
      this.flags.particlesActive
    );
  }

  getState(nowMs = 0) {
    const activeByFlag = this.hasContinuousActivity();
    const elapsedIdle = Math.max(0, nowMs - this.lastActivityMs);

    if (this.reducedMotion && !this.flags.holdPopActive && !this.flags.voiceActive) {
      // Under reduced_motion, skip ambient drift: sleep at 0fps once static state is drawn
      if (this.needsStaticDraw || activeByFlag) {
        return {
          mode: activeByFlag ? 'active-reduced' : 'static-draw',
          targetFps: activeByFlag ? 30 : 0,
          frameIntervalMs: activeByFlag ? 1000 / 30 : Infinity,
          elapsedIdleMs: elapsedIdle,
        };
      }
      return {
        mode: 'sleep',
        targetFps: 0,
        frameIntervalMs: Infinity,
        elapsedIdleMs: elapsedIdle,
      };
    }

    if (activeByFlag || elapsedIdle < this.idleTimeoutMs) {
      return {
        mode: 'active',
        targetFps: this.activeFps,
        frameIntervalMs: 1000 / this.activeFps,
        elapsedIdleMs: elapsedIdle,
      };
    }

    return {
      mode: 'idle',
      targetFps: this.idleFps,
      frameIntervalMs: 1000 / this.idleFps,
      elapsedIdleMs: elapsedIdle,
    };
  }

  shouldRenderFrame(nowMs = 0) {
    const state = this.getState(nowMs);
    if (state.mode === 'sleep') {
      return false;
    }
    if (this.needsStaticDraw) {
      this.needsStaticDraw = false;
      this.lastRenderMs = nowMs;
      return true;
    }
    // Allow slight 1.5ms jitter tolerance for display vsync alignment at 60Hz
    const threshold = state.mode === 'active' ? state.frameIntervalMs * 0.86 : state.frameIntervalMs;
    if (nowMs - this.lastRenderMs >= threshold) {
      this.lastRenderMs = nowMs;
      return true;
    }
    return false;
  }
}

// ============================================================================
// WebGL2 Shaders (`#version 300 es`) — 4 Live-Switchable Spatial Presets
// ============================================================================

const VERTEX_SHADER_SRC = `#version 300 es
precision highp float;
const vec2 POS[3] = vec2[3](
  vec2(-1.0, -1.0),
  vec2( 3.0, -1.0),
  vec2(-1.0,  3.0)
);
out vec2 v_uv;
void main() {
  vec2 p = POS[gl_VertexID];
  v_uv = p * 0.5 + 0.5;
  gl_Position = vec4(p, 0.0, 1.0);
}
`;

const FRAGMENT_SHADER_SRC = `#version 300 es
precision highp float;

in vec2 v_uv;
out vec4 fragColor;

uniform vec2 u_resolution;      // CSS viewport pixels (width, height)
uniform float u_time;           // Seconds
uniform int u_preset;           // 0: metaball-aurora, 1: calm-paper, 2: cyber-grid, 3: minimal-matte
uniform float u_isLight;        // 0.0 dark, 1.0 light
uniform vec3 u_bgVoid;
uniform vec3 u_surfaceGlass;
uniform vec3 u_accentPrimary;
uniform vec3 u_accentSecondary;

uniform int u_bubbleCount;
uniform int u_heroIndex;
uniform vec4 u_bubbles[12];       // xy = CSS px (top-left origin), z = radius px, w = focus (0..1)
uniform vec3 u_bubbleColors[12];

uniform vec2 u_pointer;           // CSS px
uniform float u_voiceLevel;       // 0..1
uniform float u_detailMorph;      // 0.0 Hub <-> 1.0 Split Detail
uniform float u_splitRatio;       // 0.25..0.65
uniform float u_driftScale;       // 0.0..2.0

float hash21(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}

float smin(float a, float b, float k) {
  float h = clamp(0.5 + 0.5 * (b - a) / max(k, 0.0001), 0.0, 1.0);
  return mix(b, a, h) - k * h * (1.0 - h);
}

float sdSegment(vec2 p, vec2 a, vec2 b) {
  vec2 pa = p - a;
  vec2 ba = b - a;
  float h = clamp(dot(pa, ba) / max(dot(ba, ba), 0.0001), 0.0, 1.0);
  return length(pa - ba * h);
}

float sdRoundBox(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

void main() {
  // Convert UV to CSS top-left pixel coordinates matching DOM layout
  vec2 fragPx = vec2(v_uv.x * u_resolution.x, (1.0 - v_uv.y) * u_resolution.y);
  vec2 centerPx = u_resolution * 0.5;
  float minDim = max(1.0, min(u_resolution.x, u_resolution.y));
  vec2 normUv = (fragPx - centerPx) / minDim;
  float t = u_time * max(0.05, u_driftScale);

  vec3 col = u_bgVoid;

  // Detail stage bounding box on the right when Split Detail morph is active
  float stageLeft = u_resolution.x * u_splitRatio + 18.0;
  vec2 stageCenter = vec2((stageLeft + u_resolution.x - 24.0) * 0.5, u_resolution.y * 0.5);
  vec2 stageHalf = vec2(max(40.0, (u_resolution.x - stageLeft - 24.0) * 0.5), u_resolution.y * 0.36);

  // --------------------------------------------------------------------------
  // PRESET 0: METABALL-AURORA (Organic Smooth-Min SDF + Aurora + Plasma Bridge)
  // --------------------------------------------------------------------------
  if (u_preset == 0) {
    // Volumetric Aurora Ribbons
    float wave1 = sin(normUv.x * 2.6 + t * 0.45 + sin(normUv.y * 2.1 - t * 0.3));
    float wave2 = cos(normUv.y * 3.1 - t * 0.38 + cos(normUv.x * 1.9 + t * 0.25));
    float auroraBand = smoothstep(-0.4, 0.95, wave1 * 0.55 + wave2 * 0.45);
    float radialFade = exp(-dot(normUv, normUv) * 1.25);
    vec3 auroraTint = mix(u_accentPrimary, u_accentSecondary, clamp(v_uv.x * 0.7 + wave1 * 0.25, 0.0, 1.0));
    float auroraStrength = mix(0.15, 0.08, u_isLight) + u_voiceLevel * 0.14;
    col += auroraTint * auroraBand * radialFade * auroraStrength;

    // Subtle pointer light well
    float ptrDist = length(fragPx - u_pointer);
    col += u_accentPrimary * exp(-ptrDist / 240.0) * mix(0.06, 0.03, u_isLight);

    // Liquid Smooth-Min Metaballs
    float dField = 1e5;
    vec3 weightedColor = u_accentPrimary;
    float totalWeight = 0.0001;

    for (int i = 0; i < 12; i++) {
      if (i >= u_bubbleCount) break;
      vec4 b = u_bubbles[i];
      vec2 wobble = vec2(
        sin(t * 1.15 + float(i) * 1.7) * 4.0,
        cos(t * 0.95 + float(i) * 2.3) * 4.0
      ) * u_driftScale;
      vec2 bPos = b.xy + wobble;
      float r = b.z * (1.0 + 0.025 * sin(t * 1.8 + float(i)) + u_voiceLevel * 0.08 * b.w);
      float d = length(fragPx - bPos) - r;
      dField = smin(dField, d, 46.0);

      float w = exp(-max(d, -25.0) / 56.0) * (0.45 + b.w);
      weightedColor += u_bubbleColors[i] * w;
      totalWeight += w;
    }

    // Split Detail Plasma Bridge between Hero Bubble and Detail Whiteboard Stage
    if (u_detailMorph > 0.02 && u_heroIndex >= 0 && u_heroIndex < u_bubbleCount) {
      vec4 hero = u_bubbles[u_heroIndex];
      vec2 bridgeEnd = vec2(stageLeft + 16.0, mix(hero.y, stageCenter.y, 0.45));
      float segD = sdSegment(fragPx, hero.xy, bridgeEnd) - (16.0 + 10.0 * u_detailMorph);
      float stageD = sdRoundBox(fragPx - stageCenter, stageHalf, 26.0);
      float plasmaD = smin(segD, stageD, 52.0);
      dField = smin(dField, mix(1e4, plasmaD, u_detailMorph), 48.0 * u_detailMorph);
    }

    vec3 fieldTint = weightedColor / totalWeight;
    // Ambient outer halo
    float halo = exp(-max(dField, 0.0) / 48.0);
    col = mix(col, fieldTint, halo * mix(0.24, 0.14, u_isLight));

    // Liquid interior & crisp Fresnel rim
    float inside = 1.0 - smoothstep(-2.0, 2.0, dField);
    float rim = exp(-abs(dField) / 3.2);
    vec3 interiorCol = mix(u_surfaceGlass, fieldTint, 0.28);
    col = mix(col, interiorCol, inside * mix(0.62, 0.45, u_isLight));
    col += mix(fieldTint, vec3(1.0), 0.35) * rim * mix(0.46, 0.26, u_isLight);

    // Orizzonte Voice Energy Halo at bottom-center
    vec2 voiceOrigin = vec2(u_resolution.x * 0.5, u_resolution.y - 46.0);
    float vDist = abs(length(fragPx - voiceOrigin) - (38.0 + u_voiceLevel * 44.0));
    col += mix(u_accentPrimary, u_accentSecondary, 0.5) * exp(-vDist / 12.0) * (0.08 + u_voiceLevel * 0.55);
  }

  // --------------------------------------------------------------------------
  // PRESET 1: CALM-PAPER (Warm Tactile Grain, Soft Matte Circles, Zero Neon)
  // --------------------------------------------------------------------------
  else if (u_preset == 1) {
    // Subtle editorial warm vignette
    float vig = smoothstep(1.15, 0.15, length(normUv));
    col = mix(u_bgVoid * 0.96, u_bgVoid, vig);

    for (int i = 0; i < 12; i++) {
      if (i >= u_bubbleCount) break;
      vec4 b = u_bubbles[i];
      float d = length(fragPx - b.xy) - b.z;

      // Soft paper emboss shadow
      float shadowD = length(fragPx - (b.xy + vec2(0.0, 6.0))) - b.z;
      float shadow = 1.0 - smoothstep(-4.0, 18.0, shadowD);
      col = mix(col, col * 0.91, shadow * 0.32);

      // Matte tactile circle fill
      float fillMask = 1.0 - smoothstep(-1.5, 1.5, d);
      vec3 paperDisc = mix(u_surfaceGlass, u_bubbleColors[i], mix(0.14, 0.10, u_isLight));
      col = mix(col, paperDisc, fillMask * 0.85);

      // Crisp graphite / ink hairline ring (zero neon bloom)
      float border = 1.0 - smoothstep(0.0, 1.8, abs(d));
      vec3 ink = mix(u_bubbleColors[i] * 0.75, vec3(0.22), 0.45);
      col = mix(col, ink, border * 0.45);
    }

    if (u_detailMorph > 0.02 && u_heroIndex >= 0 && u_heroIndex < u_bubbleCount) {
      vec4 hero = u_bubbles[u_heroIndex];
      vec2 bridgeEnd = vec2(stageLeft, hero.y);
      float lineD = sdSegment(fragPx, hero.xy + vec2(hero.z, 0.0), bridgeEnd);
      float stroke = 1.0 - smoothstep(0.5, 2.0, lineD);
      col = mix(col, mix(u_bgVoid, u_accentPrimary, 0.45), stroke * 0.4 * u_detailMorph);
    }

    // Fine procedural paper fiber grain
    float grain = (hash21(floor(fragPx * 0.75)) - 0.5) * 0.032;
    col += vec3(grain);
  }

  // --------------------------------------------------------------------------
  // PRESET 2: CYBER-GRID (Crisp Telemetry Grid, Sharp SDF Radar Rings)
  // --------------------------------------------------------------------------
  else if (u_preset == 2) {
    // Architectural telemetry coordinate grid
    float minorCell = 36.0;
    float majorCell = 144.0;
    vec2 gMinor = abs(fract(fragPx / minorCell - 0.5) - 0.5) / fwidth(fragPx / minorCell);
    vec2 gMajor = abs(fract(fragPx / majorCell - 0.5) - 0.5) / fwidth(fragPx / majorCell);
    float lineMinor = 1.0 - min(min(gMinor.x, gMinor.y), 1.0);
    float lineMajor = 1.0 - min(min(gMajor.x, gMajor.y), 1.0);

    vec3 gridCol = mix(u_accentPrimary, u_surfaceGlass, 0.5);
    col = mix(col, gridCol, lineMinor * 0.07);
    col = mix(col, u_accentPrimary, lineMajor * 0.15);

    // Subtle horizontal telemetry scansweep
    float scanY = fract(t * 0.08) * u_resolution.y;
    col += u_accentPrimary * exp(-abs(fragPx.y - scanY) / 28.0) * 0.05;

    for (int i = 0; i < 12; i++) {
      if (i >= u_bubbleCount) break;
      vec4 b = u_bubbles[i];
      vec2 rel = fragPx - b.xy;
      float dist = length(rel);
      float d = dist - b.z;

      float fill = 1.0 - smoothstep(-1.2, 1.2, d);
      col = mix(col, mix(u_bgVoid, u_bubbleColors[i], 0.16), fill * 0.88);

      // Sharp outer & inner concentric telemetry rings
      float ringOuter = 1.0 - smoothstep(0.0, 1.6, abs(d));
      float angle = atan(rel.y, rel.x);
      float ticks = step(0.35, sin(angle * 16.0 + t * (i == u_heroIndex ? 1.5 : -0.8)));
      float ringRadar = (1.0 - smoothstep(0.0, 1.4, abs(d - 9.0))) * ticks;

      col += u_bubbleColors[i] * ringOuter * 0.72;
      col += u_accentSecondary * ringRadar * (0.28 + 0.35 * b.w);
    }

    if (u_detailMorph > 0.02 && u_heroIndex >= 0 && u_heroIndex < u_bubbleCount) {
      vec4 hero = u_bubbles[u_heroIndex];
      vec2 target = vec2(stageLeft, hero.y);
      float busD = sdSegment(fragPx, hero.xy + vec2(hero.z, 0.0), target);
      float pulse = 0.6 + 0.4 * sin(fragPx.x * 0.09 - t * 6.0);
      col += u_accentPrimary * exp(-busD / 3.0) * pulse * 0.65 * u_detailMorph;
    }
  }

  // --------------------------------------------------------------------------
  // PRESET 3: MINIMAL-MATTE (Architectural Solid Field + Subtle Rim Light)
  // --------------------------------------------------------------------------
  else {
    // Clean zenithal architectural gradient
    col = mix(u_bgVoid, u_surfaceGlass, (1.0 - v_uv.y) * 0.22);

    for (int i = 0; i < 12; i++) {
      if (i >= u_bubbleCount) break;
      vec4 b = u_bubbles[i];
      vec2 rel = fragPx - b.xy;
      float d = length(rel) - b.z;

      // Studio ambient occlusion shadow
      float ao = exp(-max(d, 0.0) / 22.0);
      col *= 1.0 - ao * mix(0.22, 0.09, u_isLight);

      // Clean solid matte disc
      float disc = 1.0 - smoothstep(-1.5, 1.5, d);
      float topLight = clamp(-rel.y / max(b.z, 1.0), -1.0, 1.0) * 0.5 + 0.5;
      vec3 matteFill = mix(u_surfaceGlass, u_bubbleColors[i], 0.12 + 0.1 * topLight);
      col = mix(col, matteFill, disc * 0.92);

      // Directional razor-thin top-left rim light
      float dir = clamp(dot(normalize(rel + vec2(0.0001)), normalize(vec2(-0.6, -0.8))), 0.0, 1.0);
      float rim = (1.0 - smoothstep(0.0, 1.8, abs(d))) * (0.25 + 0.75 * dir);
      col += mix(u_bubbleColors[i], vec3(1.0), 0.4) * rim * mix(0.42, 0.25, u_isLight);
    }
  }

  fragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
`;

// ============================================================================
// WebGLStage Controller (Half-Res WebGL2 + Full-DPR Canvas2D FX Overlay)
// ============================================================================

export class WebGLStage {
  constructor({ glCanvas, fxCanvas, onFpsModeChange = null }) {
    this.glCanvas = glCanvas;
    this.fxCanvas = fxCanvas;
    this.onFpsModeChange = onFpsModeChange;

    this.width = typeof window !== 'undefined' ? window.innerWidth : 1440;
    this.height = typeof window !== 'undefined' ? window.innerHeight : 900;
    this.dpr = typeof window !== 'undefined' ? Math.min(2, window.devicePixelRatio || 1) : 1;

    this.governor = new IdleFpsGovernor({
      nowMs: typeof performance !== 'undefined' ? performance.now() : 0,
    });
    this._lastGovernorMode = 'active';

    // Spring-interpolated spatial nodes (`bubble_id -> { x, y, r, tx, ty, tr, focus, colorHex, colorVec }`)
    this.nodes = new Map();
    this.orderedBubbleIds = [];
    this.focusedBubbleId = null;

    this.detailMorph = 0;
    this.targetDetailMorph = 0;
    this.splitRatio = 0.42;
    this.targetSplitRatio = 0.42;

    this.pointer = { x: this.width * 0.5, y: this.height * 0.5 };
    this.voiceLevel = 0;
    this.targetVoiceLevel = 0;
    this.voiceActive = false;

    // Hold-to-Pop crimson tension ring state
    this.holdToPop = { bubbleId: null, progress: 0 };

    // Canvas2D Particle systems: thought motes + pop burst sparks
    this.motes = [];
    this.popSparks = [];

    // Detail whiteboard anchor points for Bezier threads
    this.lensAnchorYs = [];

    // Palette & Shader uniforms
    this.shaderPreset = 'metaball-aurora';
    this.themeMode = 'dark';
    this.springStiffness = 1.0;
    this.driftScale = 0.75;
    this.paletteVecs = {
      bgVoid: [0.043, 0.055, 0.078],
      surfaceGlass: [0.082, 0.106, 0.149],
      accentPrimary: [0.22, 0.741, 0.973],
      accentSecondary: [0.655, 0.545, 0.98],
    };
    this.paletteHex = {
      bg_void: '#0B0E14',
      surface_glass: '#151B26',
      accent_primary: '#38BDF8',
      accent_secondary: '#A78BFA',
    };

    this.gl = null;
    this.program = null;
    this.vao = null;
    this.uniforms = {};
    this.fxCtx = this.fxCanvas ? this.fxCanvas.getContext('2d') : null;

    this._rafId = null;
    this._startTimeMs = typeof performance !== 'undefined' ? performance.now() : 0;
    this._lastTickMs = this._startTimeMs;
    this._destroyed = false;

    this._initWebGL2();
    this.resize();
  }

  _initWebGL2() {
    if (!this.glCanvas || typeof this.glCanvas.getContext !== 'function') return;
    const gl = this.glCanvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: 'low-power',
      preserveDrawingBuffer: false,
    });
    if (!gl) return;

    const compile = (type, src) => {
      const sh = gl.createShader(type);
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
        const info = gl.getShaderInfoLog(sh);
        gl.deleteShader(sh);
        console.warn('[AgentShell WebGL2] Shader compile error:', info);
        return null;
      }
      return sh;
    };

    const vs = compile(gl.VERTEX_SHADER, VERTEX_SHADER_SRC);
    const fs = compile(gl.FRAGMENT_SHADER, FRAGMENT_SHADER_SRC);
    if (!vs || !fs) return;

    const prog = gl.createProgram();
    gl.attachShader(prog, vs);
    gl.attachShader(prog, fs);
    gl.linkProgram(prog);
    gl.deleteShader(vs);
    gl.deleteShader(fs);

    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
      console.warn('[AgentShell WebGL2] Program link error:', gl.getProgramInfoLog(prog));
      gl.deleteProgram(prog);
      return;
    }

    this.gl = gl;
    this.program = prog;
    this.vao = gl.createVertexArray();

    const uNames = [
      'u_resolution',
      'u_time',
      'u_preset',
      'u_isLight',
      'u_bgVoid',
      'u_surfaceGlass',
      'u_accentPrimary',
      'u_accentSecondary',
      'u_bubbleCount',
      'u_heroIndex',
      'u_bubbles[0]',
      'u_bubbleColors[0]',
      'u_pointer',
      'u_voiceLevel',
      'u_detailMorph',
      'u_splitRatio',
      'u_driftScale',
    ];
    for (const name of uNames) {
      this.uniforms[name] = gl.getUniformLocation(prog, name);
    }
  }

  resize() {
    if (typeof window !== 'undefined') {
      this.width = Math.max(320, window.innerWidth);
      this.height = Math.max(320, window.innerHeight);
      this.dpr = Math.min(2, window.devicePixelRatio || 1);
    }

    // Half-resolution (0.5x DPR) WebGL2 framebuffer to cut fragment fill cost by 75%!
    if (this.glCanvas) {
      const halfScale = this.dpr * 0.5;
      this.glCanvas.width = Math.max(1, Math.floor(this.width * halfScale));
      this.glCanvas.height = Math.max(1, Math.floor(this.height * halfScale));
    }

    // Crisp vector DPR for lightweight Canvas2D threads, motes & crimson pop ring
    if (this.fxCanvas) {
      this.fxCanvas.width = Math.max(1, Math.floor(this.width * this.dpr));
      this.fxCanvas.height = Math.max(1, Math.floor(this.height * this.dpr));
    }

    this.wake('resize');
  }

  wake(reason = 'interaction') {
    const now = typeof performance !== 'undefined' ? performance.now() : 0;
    this.governor.wake(reason, now);
  }

  applyUiProfile(profile) {
    if (!profile?.styles) return;
    const { styles, layout } = profile;
    const pal = styles.palette;

    this.shaderPreset = styles.shader_preset || 'metaball-aurora';
    this.themeMode = styles.theme_mode || 'dark';
    this.springStiffness = styles.motion?.spring_stiffness ?? 1.0;
    this.driftScale = styles.motion?.drift_scale ?? 0.75;
    this.targetSplitRatio = layout?.detail_split_ratio ?? 0.42;

    this.paletteHex = { ...pal };
    this.paletteVecs = {
      bgVoid: hexToRgbVec3(pal.bg_void, [0.043, 0.055, 0.078]),
      surfaceGlass: hexToRgbVec3(pal.surface_glass, [0.082, 0.106, 0.149]),
      accentPrimary: hexToRgbVec3(pal.accent_primary, [0.22, 0.741, 0.973]),
      accentSecondary: hexToRgbVec3(pal.accent_secondary, [0.655, 0.545, 0.98]),
    };

    const now = typeof performance !== 'undefined' ? performance.now() : 0;
    this.governor.setReducedMotion(Boolean(styles.motion?.reduced_motion), now);
    this.governor.wake('shader_switch', now);
  }

  syncLayoutTargets({ layoutItems = [], focusedBubbleId = null, viewMode = 'hub', lensCount = 0 }) {
    this.focusedBubbleId = focusedBubbleId;
    this.targetDetailMorph = viewMode === 'detail' ? 1.0 : 0.0;

    const seen = new Set();
    this.orderedBubbleIds = [];

    layoutItems.slice(0, 12).forEach((item, idx) => {
      seen.add(item.bubble_id);
      this.orderedBubbleIds.push(item.bubble_id);
      const colorHex =
        idx === 0
          ? this.paletteHex.accent_primary
          : idx === 1
            ? this.paletteHex.accent_secondary
            : BUBBLE_ACCENT_CYCLE[idx % BUBBLE_ACCENT_CYCLE.length];
      const colorVec = hexToRgbVec3(colorHex);
      const focusNorm = Math.max(0.05, Math.min(1.0, (item.focus_pct ?? 20) / 100));

      const existing = this.nodes.get(item.bubble_id);
      if (existing) {
        existing.tx = item.x;
        existing.ty = item.y;
        existing.tr = item.radius;
        existing.focus = focusNorm;
        existing.colorHex = colorHex;
        existing.colorVec = colorVec;
      } else {
        this.nodes.set(item.bubble_id, {
          x: item.x,
          y: item.y,
          r: item.radius * 0.7,
          tx: item.x,
          ty: item.y,
          tr: item.radius,
          focus: focusNorm,
          colorHex,
          colorVec,
        });
      }
    });

    for (const key of this.nodes.keys()) {
      if (!seen.has(key)) this.nodes.delete(key);
    }

    // Compute clean Y anchor points on the right lens whiteboard for Bezier threads
    const count = Math.max(1, Math.min(5, lensCount || 1));
    this.lensAnchorYs = [];
    for (let i = 0; i < count; i++) {
      const frac = count === 1 ? 0.46 : 0.28 + (i / (count - 1)) * 0.4;
      this.lensAnchorYs.push(this.height * frac);
    }

    this.wake('layout');
  }

  setPointer(x, y) {
    this.pointer.x = x;
    this.pointer.y = y;
    this.wake('pointer');
  }

  setVoiceState({ active = false, level = 0 }) {
    this.voiceActive = Boolean(active);
    this.targetVoiceLevel = active ? Math.max(0.12, Math.min(1.0, level)) : 0;
    const now = typeof performance !== 'undefined' ? performance.now() : 0;
    this.governor.setContinuousActivity({ voiceActive: this.voiceActive }, now);
    if (active) this.governor.wake('voice', now);
  }

  setHoldToPopState({ bubbleId = null, progress = 0 }) {
    this.holdToPop.bubbleId = bubbleId;
    this.holdToPop.progress = Math.max(0, Math.min(1, progress));
    const active = Boolean(bubbleId && progress > 0.01);
    const now = typeof performance !== 'undefined' ? performance.now() : 0;
    this.governor.setContinuousActivity({ holdPopActive: active }, now);
    if (active) this.governor.wake('hold_pop', now);
  }

  triggerPopBurst(bubbleId) {
    const node = this.nodes.get(bubbleId);
    const cx = node ? node.x : this.width * 0.5;
    const cy = node ? node.y : this.height * 0.5;
    const baseR = node ? node.r : 56;

    for (let i = 0; i < 22; i++) {
      const angle = (i / 22) * Math.PI * 2 + (Math.random() - 0.5) * 0.2;
      const speed = 110 + Math.random() * 160;
      this.popSparks.push({
        x: cx + Math.cos(angle) * baseR * 0.82,
        y: cy + Math.sin(angle) * baseR * 0.82,
        vx: Math.cos(angle) * speed,
        vy: Math.sin(angle) * speed,
        life: 1.0,
        size: 2.2 + Math.random() * 2.6,
      });
    }
    this.setHoldToPopState({ bubbleId: null, progress: 0 });
    this.wake('pop_burst');
  }

  /**
   * Dissolves typed thoughts from the Omni input bar into luminous motes of
   * light flowing smoothly into the focused bubble!
   */
  spawnThoughtMotes({ sourceX = null, sourceY = null, count = 3 } = {}) {
    if (this.governor.reducedMotion) return;
    const sx = sourceX ?? this.width * 0.5 + (Math.random() - 0.5) * 140;
    const sy = sourceY ?? this.height - 54;
    const targetNode =
      (this.focusedBubbleId && this.nodes.get(this.focusedBubbleId)) ||
      (this.orderedBubbleIds[0] && this.nodes.get(this.orderedBubbleIds[0]));
    if (!targetNode) return;

    const capped = Math.min(count, 10);
    for (let i = 0; i < capped; i++) {
      if (this.motes.length > 90) this.motes.shift();
      this.motes.push({
        sx: sx + (Math.random() - 0.5) * 38,
        sy: sy + (Math.random() - 0.5) * 10,
        cxOffset: (Math.random() - 0.5) * 160,
        targetId: this.focusedBubbleId || this.orderedBubbleIds[0],
        t: 0,
        speed: 1.25 + Math.random() * 0.85,
        size: 1.8 + Math.random() * 2.2,
        color: Math.random() > 0.4 ? this.paletteHex.accent_primary : this.paletteHex.accent_secondary,
      });
    }
    const now = typeof performance !== 'undefined' ? performance.now() : 0;
    this.governor.setContinuousActivity({ particlesActive: true }, now);
    this.governor.wake('particles', now);
  }

  start() {
    if (this._rafId !== null || typeof requestAnimationFrame === 'undefined') return;
    this._lastTickMs = performance.now();
    const loop = (nowMs) => {
      if (this._destroyed) return;
      this._tick(nowMs);
      this._rafId = requestAnimationFrame(loop);
    };
    this._rafId = requestAnimationFrame(loop);
  }

  stop() {
    if (this._rafId !== null && typeof cancelAnimationFrame !== 'undefined') {
      cancelAnimationFrame(this._rafId);
      this._rafId = null;
    }
  }

  destroy() {
    this._destroyed = true;
    this.stop();
    if (this.gl && this.program) {
      this.gl.deleteProgram(this.program);
      if (this.vao) this.gl.deleteVertexArray(this.vao);
    }
  }

  _tick(nowMs) {
    const dt = Math.min(0.064, Math.max(0.001, (nowMs - this._lastTickMs) / 1000));
    this._lastTickMs = nowMs;

    const springMoving = this._stepPhysics(dt);
    const particlesMoving = this.motes.length > 0 || this.popSparks.length > 0;
    this.governor.setContinuousActivity(
      {
        springActive: springMoving,
        particlesActive: particlesMoving,
        voiceActive: this.voiceActive || this.voiceLevel > 0.02,
        holdPopActive: Boolean(this.holdToPop.bubbleId && this.holdToPop.progress > 0.01),
      },
      nowMs
    );

    const govState = this.governor.getState(nowMs);
    if (govState.mode !== this._lastGovernorMode) {
      this._lastGovernorMode = govState.mode;
      this.onFpsModeChange?.(govState);
    }

    if (!this.governor.shouldRenderFrame(nowMs)) {
      return;
    }

    const elapsedSec = (nowMs - this._startTimeMs) / 1000;
    this._renderWebGL(elapsedSec);
    this._renderCanvas2DFx(elapsedSec);
  }

  _stepPhysics(dt) {
    const rate = this.governor.reducedMotion
      ? 1.0
      : 1 - Math.exp(-9.5 * this.springStiffness * dt);
    let moving = false;

    for (const node of this.nodes.values()) {
      const dx = node.tx - node.x;
      const dy = node.ty - node.y;
      const dr = node.tr - node.r;
      if (Math.abs(dx) > 0.35 || Math.abs(dy) > 0.35 || Math.abs(dr) > 0.25) {
        moving = true;
      }
      node.x += dx * rate;
      node.y += dy * rate;
      node.r += dr * rate;
    }

    const dMorph = this.targetDetailMorph - this.detailMorph;
    if (Math.abs(dMorph) > 0.004) moving = true;
    this.detailMorph += dMorph * rate;

    const dSplit = this.targetSplitRatio - this.splitRatio;
    if (Math.abs(dSplit) > 0.002) moving = true;
    this.splitRatio += dSplit * rate;

    const vTarget = this.voiceActive
      ? this.targetVoiceLevel * (0.78 + 0.22 * Math.sin(this._lastTickMs * 0.018))
      : 0;
    this.voiceLevel += (vTarget - this.voiceLevel) * Math.min(1, dt * 14);

    // Advance thought motes along curved Bezier paths into focused bubble
    for (let i = this.motes.length - 1; i >= 0; i--) {
      const m = this.motes[i];
      m.t += dt * m.speed;
      if (m.t >= 1) {
        const target = this.nodes.get(m.targetId);
        if (target) target.r += 0.9; // Subtle absorption breath
        this.motes.splice(i, 1);
      }
    }

    // Advance Hold-to-Pop radial burst sparks
    for (let i = this.popSparks.length - 1; i >= 0; i--) {
      const s = this.popSparks[i];
      s.x += s.vx * dt;
      s.y += s.vy * dt;
      s.vx *= 0.92;
      s.vy *= 0.92;
      s.life -= dt * 2.1;
      if (s.life <= 0) {
        this.popSparks.splice(i, 1);
      }
    }

    return moving;
  }

  _renderWebGL(timeSec) {
    const gl = this.gl;
    if (!gl || !this.program) {
      this._renderFallbackBackdrop();
      return;
    }

    gl.viewport(0, 0, this.glCanvas.width, this.glCanvas.height);
    gl.useProgram(this.program);
    gl.bindVertexArray(this.vao);

    const presetIdx = SHADER_PRESET_INDEX[this.shaderPreset] ?? 0;
    gl.uniform2f(this.uniforms.u_resolution, this.width, this.height);
    gl.uniform1f(this.uniforms.u_time, this.governor.reducedMotion ? 0.0 : timeSec);
    gl.uniform1i(this.uniforms.u_preset, presetIdx);
    gl.uniform1f(this.uniforms.u_isLight, this.themeMode === 'light' ? 1.0 : 0.0);

    gl.uniform3fv(this.uniforms.u_bgVoid, this.paletteVecs.bgVoid);
    gl.uniform3fv(this.uniforms.u_surfaceGlass, this.paletteVecs.surfaceGlass);
    gl.uniform3fv(this.uniforms.u_accentPrimary, this.paletteVecs.accentPrimary);
    gl.uniform3fv(this.uniforms.u_accentSecondary, this.paletteVecs.accentSecondary);

    const count = Math.min(12, this.orderedBubbleIds.length);
    const bubbleArr = new Float32Array(12 * 4);
    const colorArr = new Float32Array(12 * 3);
    let heroIdx = -1;

    for (let i = 0; i < count; i++) {
      const bid = this.orderedBubbleIds[i];
      const node = this.nodes.get(bid);
      if (!node) continue;
      if (bid === this.focusedBubbleId) heroIdx = i;

      bubbleArr[i * 4 + 0] = node.x;
      bubbleArr[i * 4 + 1] = node.y;
      bubbleArr[i * 4 + 2] = node.r;
      bubbleArr[i * 4 + 3] = node.focus;

      colorArr[i * 3 + 0] = node.colorVec[0];
      colorArr[i * 3 + 1] = node.colorVec[1];
      colorArr[i * 3 + 2] = node.colorVec[2];
    }

    gl.uniform1i(this.uniforms.u_bubbleCount, count);
    gl.uniform1i(this.uniforms.u_heroIndex, heroIdx);
    gl.uniform4fv(this.uniforms['u_bubbles[0]'], bubbleArr);
    gl.uniform3fv(this.uniforms['u_bubbleColors[0]'], colorArr);

    gl.uniform2f(this.uniforms.u_pointer, this.pointer.x, this.pointer.y);
    gl.uniform1f(this.uniforms.u_voiceLevel, this.voiceLevel);
    gl.uniform1f(this.uniforms.u_detailMorph, this.detailMorph);
    gl.uniform1f(this.uniforms.u_splitRatio, this.splitRatio);
    gl.uniform1f(this.uniforms.u_driftScale, this.driftScale);

    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  _renderFallbackBackdrop() {
    if (!this.glCanvas) return;
    const ctx = this.glCanvas.getContext('2d');
    if (!ctx) return;
    ctx.fillStyle = this.paletteHex.bg_void || '#0B0E14';
    ctx.fillRect(0, 0, this.glCanvas.width, this.glCanvas.height);
  }

  _renderCanvas2DFx(timeSec) {
    const ctx = this.fxCtx;
    if (!ctx || !this.fxCanvas) return;

    ctx.save();
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.clearRect(0, 0, this.width, this.height);

    const heroNode =
      (this.focusedBubbleId && this.nodes.get(this.focusedBubbleId)) ||
      (this.orderedBubbleIds[0] && this.nodes.get(this.orderedBubbleIds[0]));

    // 1. Glowing Bezier Threads (Hero Bubble <-> Whiteboard Cards in Detail, or Hub constellation)
    if (heroNode && this.detailMorph > 0.05) {
      const stageX = this.width * this.splitRatio + 20;
      const alpha = 0.34 * this.detailMorph;
      const startX = heroNode.x + heroNode.r * 0.65;
      const startY = heroNode.y;

      this.lensAnchorYs.forEach((targetY, idx) => {
        const cpx1 = startX + (stageX - startX) * 0.45;
        const cpy1 = startY;
        const cpx2 = startX + (stageX - startX) * 0.55;
        const cpy2 = targetY;

        const grad = ctx.createLinearGradient(startX, startY, stageX, targetY);
        grad.addColorStop(0, this.paletteHex.accent_primary);
        grad.addColorStop(1, this.paletteHex.accent_secondary);

        ctx.beginPath();
        ctx.moveTo(startX, startY);
        ctx.bezierCurveTo(cpx1, cpy1, cpx2, cpy2, stageX, targetY);
        ctx.strokeStyle = grad;
        ctx.globalAlpha = alpha;
        ctx.lineWidth = idx === 0 ? 2.0 : 1.2;
        ctx.stroke();

        // Flowing light pulse along the Bezier thread
        if (!this.governor.reducedMotion) {
          const u = (timeSec * 0.45 + idx * 0.27) % 1;
          const inv = 1 - u;
          const px =
            inv * inv * inv * startX +
            3 * inv * inv * u * cpx1 +
            3 * inv * u * u * cpx2 +
            u * u * u * stageX;
          const py =
            inv * inv * inv * startY +
            3 * inv * inv * u * cpy1 +
            3 * inv * u * u * cpy2 +
            u * u * u * targetY;

          ctx.beginPath();
          ctx.arc(px, py, 2.6, 0, Math.PI * 2);
          ctx.fillStyle = this.paletteHex.accent_primary;
          ctx.globalAlpha = 0.75 * this.detailMorph;
          ctx.fill();
        }
      });
      ctx.globalAlpha = 1;
    } else if (heroNode && this.orderedBubbleIds.length > 1 && this.shaderPreset !== 'calm-paper') {
      // Subtle gossamer constellation threads in Hub mode
      for (const bid of this.orderedBubbleIds) {
        if (bid === this.focusedBubbleId) continue;
        const sat = this.nodes.get(bid);
        if (!sat) continue;
        const midX = (heroNode.x + sat.x) * 0.5;
        const midY = (heroNode.y + sat.y) * 0.5 - 18;
        ctx.beginPath();
        ctx.moveTo(heroNode.x, heroNode.y);
        ctx.quadraticCurveTo(midX, midY, sat.x, sat.y);
        ctx.strokeStyle = this.paletteHex.accent_primary;
        ctx.globalAlpha = 0.1;
        ctx.lineWidth = 1;
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
    }

    // 2. Typed Thoughts Dissolving into Motes of Light
    for (const m of this.motes) {
      const target = this.nodes.get(m.targetId) || heroNode;
      if (!target) continue;
      const u = m.t;
      const inv = 1 - u;
      const cpx = (m.sx + target.x) * 0.5 + m.cxOffset;
      const cpy = (m.sy + target.y) * 0.5 - 40;
      const x = inv * inv * m.sx + 2 * inv * u * cpx + u * u * target.x;
      const y = inv * inv * m.sy + 2 * inv * u * cpy + u * u * target.y;

      ctx.beginPath();
      ctx.arc(x, y, m.size * (1 - u * 0.35), 0, Math.PI * 2);
      ctx.fillStyle = m.color;
      ctx.globalAlpha = Math.sin(u * Math.PI) * 0.92;
      ctx.shadowColor = m.color;
      ctx.shadowBlur = 10;
      ctx.fill();
      ctx.shadowBlur = 0;
    }
    ctx.globalAlpha = 1;

    // 3. Orizzonte Voice Waveform Reactivity (above bottom Omni capsule)
    if (this.voiceLevel > 0.025) {
      const cx = this.width * 0.5;
      const baseY = this.height - 86;
      const halfSpan = Math.min(210, this.width * 0.24);

      for (let layer = 0; layer < 3; layer++) {
        ctx.beginPath();
        const amp = (10 + this.voiceLevel * 28) * (1 - layer * 0.26);
        const freq = 0.032 + layer * 0.011;
        const phase = timeSec * (5.2 + layer * 1.7);

        for (let dx = -halfSpan; dx <= halfSpan; dx += 4) {
          const env = Math.cos((dx / halfSpan) * Math.PI * 0.5);
          const wy = baseY + Math.sin(dx * freq + phase) * amp * env * env;
          if (dx === -halfSpan) ctx.moveTo(cx + dx, wy);
          else ctx.lineTo(cx + dx, wy);
        }

        ctx.strokeStyle =
          layer === 0 ? this.paletteHex.accent_primary : this.paletteHex.accent_secondary;
        ctx.lineWidth = layer === 0 ? 2.4 : 1.4;
        ctx.globalAlpha = Math.min(0.9, this.voiceLevel * (0.95 - layer * 0.25));
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
    }

    // 4. Hold-to-Pop Crimson Tension Ring
    if (this.holdToPop.bubbleId && this.holdToPop.progress > 0.01) {
      const node = this.nodes.get(this.holdToPop.bubbleId);
      if (node) {
        const p = this.holdToPop.progress;
        const jitterX = (Math.random() - 0.5) * p * 4.5;
        const jitterY = (Math.random() - 0.5) * p * 4.5;
        const rx = node.x + jitterX;
        const ry = node.y + jitterY;
        const ringR = node.r + 14 + p * 8;

        // Track ring
        ctx.beginPath();
        ctx.arc(rx, ry, ringR, 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(244, 63, 94, 0.24)';
        ctx.lineWidth = 3;
        ctx.stroke();

        // Crimson progress tension arc
        ctx.beginPath();
        ctx.arc(rx, ry, ringR, -Math.PI * 0.5, -Math.PI * 0.5 + Math.PI * 2 * p);
        ctx.strokeStyle = '#F43F5E';
        ctx.shadowColor = '#FB7185';
        ctx.shadowBlur = 14 * p;
        ctx.lineWidth = 4.5;
        ctx.lineCap = 'round';
        ctx.stroke();
        ctx.shadowBlur = 0;

        // Radial tension ticks
        const tickCount = 16;
        for (let i = 0; i < tickCount; i++) {
          if (i / tickCount > p) break;
          const ang = -Math.PI * 0.5 + (i / tickCount) * Math.PI * 2;
          ctx.beginPath();
          ctx.moveTo(rx + Math.cos(ang) * (ringR + 5), ry + Math.sin(ang) * (ringR + 5));
          ctx.lineTo(rx + Math.cos(ang) * (ringR + 10 + p * 4), ry + Math.sin(ang) * (ringR + 10 + p * 4));
          ctx.strokeStyle = '#FDA4AF';
          ctx.lineWidth = 1.6;
          ctx.stroke();
        }
      }
    }

    // 5. Pop Burst Sparks
    for (const s of this.popSparks) {
      ctx.beginPath();
      ctx.arc(s.x, s.y, s.size * s.life, 0, Math.PI * 2);
      ctx.fillStyle = '#FB7185';
      ctx.globalAlpha = Math.max(0, s.life);
      ctx.fill();
    }
    ctx.globalAlpha = 1;

    ctx.restore();
  }
}
