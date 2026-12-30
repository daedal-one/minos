/**
 * MinOS AgentShell — Organic Focus Hub & Generative Split Detail Desktop UI
 *
 * Restores 100% of the reference prototype's refractive WebGL2 SDF metaball + aurora
 * shader, typography, spatial morphing, floating whiteboard cards, Bezier light threads,
 * and Orizzonte glyph-to-light thought dissolution — wired live to `minosd` (`minosd/v1`),
 * Guarded UI Adaptation, SEP-1865 MCP Apps (`*.views.localhost`), and the hidden
 * `Ctrl+\`` / `Ctrl+Shift+\`` Hood Latch.
 */

import { startNativeStage } from './stage/native-stage.js';
import { MinosdRpcClient } from './core/rpc-client.js';
import { IdleFpsGovernor, SHADER_PRESET_INDEX } from './stage/webgl-stage.js';
import {
  hexToRgbVec3,
  parseNaturalUiIntent,
  ProfileEngine,
  STUDIO_PRESETS,
} from './adaptation/profile-engine.js';
import {
  computeActivityRelevance,
  COSMIC_ACCENT_SWATCHES,
  createDesktopStore,
  NATIVE_APP_CATALOG,
} from './desktop/desktop-store.js';
import { initDesktopSurfaces } from './desktop/desktop-surfaces.js';

/* =====================================================================
   1. CRISP STROKE ICONS
   ===================================================================== */
const ICONS = {
  briefcase: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="7" width="18" height="13" rx="2.5"/><path d="M8 7V5.5A2.5 2.5 0 0 1 10.5 3h3A2.5 2.5 0 0 1 16 5.5V7"/><line x1="3" y1="12.5" x2="21" y2="12.5"/></svg>`,
  search: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.8"/><line x1="16.2" y1="16.2" x2="20.5" y2="20.5"/></svg>`,
  bulb: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18h6M10 21h4M12 3a6 6 0 0 0-3.6 10.8c.9.7 1.4 1.6 1.6 2.7h4c.2-1.1.7-2 1.6-2.7A6 6 0 0 0 12 3Z"/></svg>`,
  mail: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="m3.8 6.5 8.2 6.2 8.2-6.2"/></svg>`,
  layers: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 8 12 13 3 8 12 3"/><polyline points="3 13 12 18 21 13"/><polyline points="3 17.5 12 22.5 21 17.5"/></svg>`,
  plus: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>`,
  sparkles: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c.5 4.5 2.5 6.5 7 7-4.5.5-6.5 2.5-7 7-.5-4.5-2.5-6.5-7-7 4.5-.5 6.5-2.5 7-7Z"/><circle cx="19" cy="18" r="1.4"/></svg>`,
};

const BUBBLE_PALETTE = [
  { color: [0.16, 0.96, 0.72], colorHex: '#2ef2b8', glowHex: '#22d3ee', icon: 'mail', preview: 'window' },
  { color: [0.31, 0.61, 1.0],  colorHex: '#4f9cff', glowHex: '#8b5cf6', icon: 'search', preview: 'search' },
  { color: [0.98, 0.72, 0.24], colorHex: '#fbbf24', glowHex: '#f472b6', icon: 'bulb', preview: 'graph' },
  { color: [0.64, 0.9, 0.26],  colorHex: '#a3e635', glowHex: '#6366f1', icon: 'layers', preview: 'list' },
  { color: [0.46, 0.44, 0.95], colorHex: '#7c78f6', glowHex: '#3b2e7e', icon: 'plus', preview: 'none' },
];

/* =====================================================================
   2. DEFAULT WORKSPACES (synced live with minosd)
   ===================================================================== */
const createRooms = () => ({
  general: {
    id: 'general',
    name: 'Home',
    meta: 'Spazio principale',
    liveTitle: 'In ascolto…',
    liveSub: 'Pronto per lavorare',
    callout: 'Torni esattamente\ndove avevi lasciato.',
    inspiration: {
      title: 'Spazio pronto',
      body: 'Scrivi nella barra in basso o apri un’applicazione nativa.',
      btn: 'Apri Terminale',
      launched: false,
      targetId: null,
    },
    bubbles: [
      {
        id: 'main-workspace',
        aliases: ['home', 'main'],
        slot: 0,
        title: 'Spazio attivo',
        status: 'active',
        statusLabel: 'Attivo',
        icon: 'briefcase',
        color: [0.388, 0.816, 0.875],
        colorHex: '#63d0df',
        glowHex: '#63d0df',
        focus: 60,
        progress: 0.25,
        preview: 'window',
        popped: false,
        summary: 'Attività principale collegata al tuo harness AI e alle app Wayland.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'research',
        aliases: ['ricerca'],
        slot: 1,
        title: 'Ricerca',
        status: 'background',
        statusLabel: 'In background',
        icon: 'search',
        color: [0.31, 0.61, 1.0],
        colorHex: '#4f9cff',
        glowHex: '#8b5cf6',
        focus: 25,
        progress: 0.1,
        preview: 'search',
        popped: false,
        summary: 'Spazio dedicato a ricerche, note e documentazione.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'notes',
        aliases: ['idee', 'note'],
        slot: 2,
        title: 'Note',
        status: 'parked',
        statusLabel: 'Pronto',
        icon: 'bulb',
        color: [0.98, 0.72, 0.24],
        colorHex: '#fbbf24',
        glowHex: '#f472b6',
        focus: 15,
        progress: 0.05,
        preview: 'graph',
        popped: false,
        summary: 'Appunti rapidi e bozze.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'slot-3',
        slot: 3,
        title: 'Nuova attività',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.64, 0.9, 0.26],
        colorHex: '#a3e635',
        glowHex: '#6366f1',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero per una nuova attività.',
      },
      {
        id: 'altro',
        slot: 4,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero per una nuova attività.',
      },
    ],
  },

  work: {
    id: 'work',
    name: 'Lavoro',
    meta: 'Progetti & Codice',
    liveTitle: 'In ascolto…',
    liveSub: 'Ambiente di lavoro pronto',
    callout: 'Torni esattamente\ndove avevi lasciato.',
    inspiration: {
      title: 'Ambiente di lavoro',
      body: 'Avvia un progetto o apri il terminale nativo.',
      btn: 'Apri Terminale',
      launched: false,
      targetId: null,
    },
    bubbles: [
      {
        id: 'work-core',
        aliases: ['lavoro', 'work'],
        slot: 0,
        title: 'Progetto',
        status: 'active',
        statusLabel: 'Attivo',
        icon: 'briefcase',
        color: [0.16, 0.95, 0.74],
        colorHex: '#2ef2b8',
        glowHex: '#22d3ee',
        focus: 60,
        progress: 0.2,
        preview: 'window',
        popped: false,
        summary: 'Sessione attiva collegata ai tuoi strumenti locali.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'work-docs',
        slot: 1,
        title: 'Documenti',
        status: 'background',
        statusLabel: 'Pronto',
        icon: 'layers',
        color: [0.32, 0.58, 1.0],
        colorHex: '#4f9cff',
        glowHex: '#8b5cf6',
        focus: 40,
        progress: 0.1,
        preview: 'list',
        popped: false,
        summary: 'Documenti e specifiche.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'work-slot-2',
        slot: 2,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Aggiungi una nuova attività.',
      },
      {
        id: 'work-slot-3',
        slot: 3,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Aggiungi una nuova attività.',
      },
      {
        id: 'work-slot-4',
        slot: 4,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Aggiungi una nuova attività.',
      },
    ],
  },

  personal: {
    id: 'personal',
    name: 'Personale',
    meta: 'Spazio personale',
    liveTitle: 'In ascolto…',
    liveSub: 'Zero notifiche urgenti',
    callout: 'Tutto calmo:\ndedicati a ciò che conta.',
    inspiration: {
      title: 'Spazio personale',
      body: 'Apri il browser o avvia una nuova nota.',
      btn: 'Apri Firefox',
      launched: false,
      targetId: null,
    },
    bubbles: [
      {
        id: 'personal-home',
        aliases: ['casa', 'personal'],
        slot: 0,
        title: 'Personale',
        status: 'active',
        statusLabel: 'Attivo',
        icon: 'briefcase',
        color: [0.16, 0.94, 0.72],
        colorHex: '#2ef2b8',
        glowHex: '#22d3ee',
        focus: 100,
        progress: 0.15,
        preview: 'window',
        popped: false,
        summary: 'Il tuo spazio personale.',
        defaultView: 'todo',
        todos: [],
      },
      {
        id: 'personal-slot-1',
        slot: 1,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero.',
      },
      {
        id: 'personal-slot-2',
        slot: 2,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero.',
      },
      {
        id: 'personal-slot-3',
        slot: 3,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero.',
      },
      {
        id: 'personal-slot-4',
        slot: 4,
        title: 'Altro',
        status: 'empty',
        statusLabel: 'Disponibile',
        icon: 'plus',
        color: [0.46, 0.44, 0.95],
        colorHex: '#7c78f6',
        glowHex: '#3b2e7e',
        focus: 0,
        progress: 0,
        preview: 'none',
        popped: false,
        isEmpty: true,
        summary: 'Spazio libero.',
      },
    ],
  },
});

/* =====================================================================
   3. WEBGL2 REFRACTIVE SDF METABALL + AURORA + PLASMA BRIDGE SHADER
   ===================================================================== */
const VERT_SRC = `#version 300 es
  in vec2 a_pos;
  void main() { gl_Position = vec4(a_pos, 0.0, 1.0); }
`;

const FRAG_SRC = `#version 300 es
  precision highp float;

  uniform vec2  u_res;
  uniform float u_dpr;
  uniform float u_time;
  uniform vec2  u_mouse;
  uniform float u_audio;
  uniform float u_detail;
  uniform vec3  u_detailCol;
  uniform vec2  u_heroPos;
  uniform float u_heroR;
  uniform float u_panelX;
  uniform vec3  u_hub;
  uniform vec4  u_bubbles[5];
  uniform vec3  u_colors[5];
  uniform float u_focus[5];
  uniform float u_hover[5];
  uniform float u_bands[5];
  uniform vec4  u_ring;
  uniform vec4  u_omniRect;
  uniform float u_omniEnergy;
  uniform int   u_preset;
  uniform float u_isLight;
  uniform vec3  u_bgCustom;
  uniform float u_clusterMix;

  out vec4 fragColor;

  float smin(float a, float b, float k) {
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
  }

  float hash(vec2 p) {
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453123);
  }
  float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(
      mix(hash(i + vec2(0.0, 0.0)), hash(i + vec2(1.0, 0.0)), u.x),
      mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x),
      u.y
    );
  }

  float mapCluster(vec2 p, out vec3 blendCol, out float rimEnergy, out vec4 septumInfo) {
    float minDim = min(u_res.x, u_res.y);
    // Crisp bubble-to-bubble valleys so each of the 5 bubbles keeps an unmistakable round dome
    float smoothK = minDim * mix(mix(0.052, 0.028, u_clusterMix), 0.034, u_detail);
    if (u_preset == 1 || u_preset == 3) smoothK *= 0.6;

    float d = 1e6;
    float best1 = 1e6;
    float best2 = 1e6;
    vec3 bestCol1 = vec3(0.5);
    vec3 bestCol2 = vec3(0.5);
    vec3 colAcc = vec3(0.42, 0.72, 1.0) * 0.03;
    float wAcc = 0.03;
    float eAcc = 0.03;

    for (int i = 0; i < 5; i++) {
      float br = u_bubbles[i].z;
      if (br < 2.0 * u_dpr) continue;
      vec2 dv = p - u_bubbles[i].xy;
      float centerDist = length(dv);
      float ang = atan(dv.y, dv.x);
      float wobScale = smoothstep(32.0 * u_dpr, 88.0 * u_dpr, br);
      // Smooth surface-tension harmonics (2theta + 3theta buoyant squish, never jagged noise)
      float wob = (sin(ang * 2.0 + u_time * (0.82 + float(i) * 0.17) + float(i) * 1.4) * mix(1.8, 4.2, u_clusterMix)
                  + cos(ang * 3.0 - u_time * (0.64 + float(i) * 0.14) + float(i) * 2.1) * mix(0.8, 2.2, u_clusterMix)
                  + sin(ang * 3.0 + u_time * 1.3) * (u_bands[i] * 6.5 + u_hover[i] * 2.8)) * u_dpr * wobScale;
      float di = centerDist - (br + wob);

      if (di < best1) {
        best2 = best1;
        bestCol2 = bestCol1;
        best1 = di;
        bestCol1 = u_colors[i];
      } else if (di < best2) {
        best2 = di;
        bestCol2 = u_colors[i];
      }

      float w = exp(-max(di, -br * 0.45) / (minDim * 0.068));
      colAcc += u_colors[i] * w;
      wAcc += w;
      eAcc += (u_bubbles[i].w + u_focus[i] * 0.45 + u_hover[i] * 0.55 + u_bands[i] * 0.85) * w;

      d = (d > 1e5) ? di : smin(d, di, smoothK * (0.88 + 0.18 * u_audio));
    }

    blendCol = colAcc / max(wAcc, 0.0001);
    rimEnergy = eAcc / max(wAcc, 0.0001);
    // Delicate Plateau soap-film septum ONLY along the shared membrane between two touching bubbles
    float contactDepth = smoothstep(8.0 * u_dpr, -18.0 * u_dpr, max(best1, best2));
    // Soften right at the 3-way center vertex so lines meet delicately without a bright hot-spot
    float filmLine = exp(-abs(best1 - best2) / (1.55 * u_dpr)) * contactDepth;
    septumInfo = vec4(mix(bestCol1, bestCol2, 0.5), filmLine * 0.65);
    return d;
  }

  vec3 drawAurora(vec2 uv, vec2 frag) {
    float aspect = u_res.x / u_res.y;
    vec2 p = (uv - 0.5) * vec2(aspect, 1.0);
    float t = u_time * 0.26;
    float boost = 1.0 + u_audio * 0.85;

    vec3 baseDark = mix(vec3(0.022, 0.024, 0.048), vec3(0.048, 0.052, 0.105),
                        smoothstep(1.15, 0.0, length(p - vec2(0.0, 0.04))));
    vec3 col = (u_isLight > 0.5)
      ? mix(u_bgCustom * 0.96, u_bgCustom, smoothstep(1.15, 0.0, length(p)))
      : ((u_preset == 0) ? baseDark : mix(u_bgCustom * 0.85, u_bgCustom * 1.25, smoothstep(1.15, 0.0, length(p))));

    if (u_preset == 2) {
      vec2 gp = abs(fract(frag / (36.0 * u_dpr) - 0.5) - 0.5) / fwidth(frag / (36.0 * u_dpr));
      float grid = 1.0 - min(min(gp.x, gp.y), 1.0);
      col += vec3(0.12, 0.55, 0.78) * grid * 0.07;
    }

    if (u_preset != 1 && u_preset != 3 && u_isLight < 0.5) {
      vec3 a1Col = mix(vec3(0.05, 0.55, 0.62), u_detailCol * 0.72, u_detail * 0.65);
      vec3 a2Col = mix(vec3(0.46, 0.18, 0.78), mix(u_detailCol, vec3(0.42, 0.2, 0.86), 0.55), u_detail * 0.45);

      float w1 = sin(p.x * 2.4 + t * 1.15 + (u_mouse.x - 0.5) * 0.6) * 0.11
               + sin(p.x * 4.8 - t * 0.8) * 0.04;
      float band1 = exp(-abs(p.y + 0.08 - w1) * 6.8) * (0.45 + 0.55 * vnoise(p * 3.0 + t));
      col += a1Col * band1 * 0.27 * boost;

      float w2 = cos(p.x * 2.1 - t * 0.92 - (u_mouse.y - 0.5) * 0.5) * 0.12
               + sin(p.x * 3.7 + t * 1.2) * 0.035;
      float band2 = exp(-abs(p.y + 0.06 - w2) * 6.2);
      col += a2Col * band2 * 0.28 * boost;

      float w3 = sin(p.x * 1.9 + t * 0.65 + 1.8) * 0.09;
      float band3 = exp(-abs(p.y + 0.14 - w3) * 9.0) * smoothstep(-0.2, 0.9, p.x);
      col += vec3(0.66, 0.28, 0.56) * band3 * 0.16 * boost;
    }

    float hubDist = length(frag - mix(u_hub.xy, u_heroPos, u_detail)) / min(u_res.x, u_res.y);
    float haloGain = (u_isLight > 0.5) ? 0.08 : 0.24;
    col += mix(vec3(0.08, 0.34, 0.48), u_detailCol * 0.48, u_detail) * exp(-hubDist * 2.2) * haloGain * boost;

    vec2 bLeft = u_bubbles[1].xy;
    if (u_isLight < 0.5 && u_detail < 0.85 && u_bubbles[1].z > 6.0 * u_dpr && frag.x < bLeft.x + 12.0 * u_dpr) {
      float tx = clamp(frag.x / max(bLeft.x, 1.0), 0.0, 1.0);
      float logH = min(u_res.y / u_dpr, 600.0) * u_dpr;
      float curveY = mix(u_hub.y - logH * 0.04, bLeft.y, pow(max(tx, 0.0001), 1.35))
                   + sin(tx * 5.2 - u_time * 1.1) * 14.0 * u_dpr * (1.0 - tx);
      float fDist = abs(frag.y - curveY) / u_dpr;
      float line = exp(-fDist * 0.56) * 0.9 + exp(-fDist * 0.095) * 0.24;
      col += vec3(0.16, 0.78, 1.0) * line * (1.0 - u_detail) * (0.5 + 0.42 * u_audio) * smoothstep(0.0, 0.06, tx);
    }

    if (u_detail > 0.02) {
      float xStart = u_heroPos.x + u_heroR * 0.82;
      float xEnd = u_panelX + 18.0 * u_dpr;
      if (frag.x >= xStart - 16.0 * u_dpr && frag.x <= xEnd + 24.0 * u_dpr) {
        float tSpan = clamp((frag.x - xStart) / max(xEnd - xStart, 1.0), 0.0, 1.0);
        float wave = sin(tSpan * 6.28 - u_time * 3.0) * 11.0 * u_dpr * sin(tSpan * 3.14159);
        float wave2 = cos(tSpan * 9.0 + u_time * 2.2) * 7.0 * u_dpr * sin(tSpan * 3.14159);
        float d1 = abs(frag.y - (u_heroPos.y + wave)) / u_dpr;
        float d2 = abs(frag.y - (u_heroPos.y + wave2)) / u_dpr;
        float bridge = exp(-d1 * 0.34) * 1.0 + exp(-d1 * 0.065) * 0.34 + exp(-d2 * 0.42) * 0.5;
        float fade = smoothstep(0.0, 0.14, tSpan) * smoothstep(1.0, 0.82, tSpan);
        vec3 bridgeCol = (u_isLight > 0.5) ? u_detailCol * 0.55 : mix(u_detailCol, vec3(0.92, 0.99, 1.0), 0.22);
        col += bridgeCol * bridge * fade * u_detail * ((u_isLight > 0.5 ? 0.35 : 0.95) + u_audio * 0.9);
      }
    }

    return col;
  }

  void main() {
    vec2 frag = gl_FragCoord.xy;
    vec2 uv = frag / u_res;
    float minDim = min(u_res.x, u_res.y);

    vec3 bg = drawAurora(uv, frag);

    vec3 blendCol;
    float rimEnergy;
    vec4 septumInfo;
    float d = mapCluster(frag, blendCol, rimEnergy, septumInfo);
    float dPx = d / u_dpr;

    vec2 eps = vec2(2.5 * u_dpr, 0.0);
    vec3 tmpC; float tmpE; vec4 tmpS;
    float gx = mapCluster(frag + eps.xy, tmpC, tmpE, tmpS) - mapCluster(frag - eps.xy, tmpC, tmpE, tmpS);
    float gy = mapCluster(frag + eps.yx, tmpC, tmpE, tmpS) - mapCluster(frag - eps.yx, tmpC, tmpE, tmpS);
    vec2 N = normalize(vec2(gx, gy) + 1e-5);

    vec2 lightDir = normalize(vec2(u_mouse.x - 0.5, 0.5 - u_mouse.y) * 0.9 + vec2(-0.38, 0.78));
    float spec = pow(max(dot(N, lightDir), 0.0), 4.0);
    float spec2 = pow(max(dot(N, -lightDir), 0.0), 6.0);

    vec3 col = bg;

    if (dPx > -4.0 && u_isLight < 0.5) {
      float haloWide = exp(-max(d, 0.0) / (minDim * 0.072)) * 0.30;
      float haloTight = exp(-max(d, 0.0) / (minDim * 0.019)) * 0.52;
      col += blendCol * (haloWide + haloTight) * (0.58 + rimEnergy * 0.58 + u_audio * 0.45);
    }

    float insideMask = smoothstep(1.5, -1.5, dPx);
    if (insideMask > 0.001) {
      float depth = clamp(-d / (minDim * 0.13), 0.0, 1.0);
      // Airy, translucent soap-bubble refraction instead of heavy dark solid spheres
      vec3 behind = drawAurora(uv - N * 0.022 * (1.0 - depth * 0.7), frag - N * 12.0);
      vec3 interiorTint = (u_isLight > 0.5) ? vec3(0.99, 0.99, 1.0) : vec3(0.032, 0.042, 0.078);
      vec3 glassBase = mix(behind * (u_isLight > 0.5 ? 0.97 : 0.88), interiorTint, 0.42 + depth * 0.20);

      float innerGlow = exp(d / (minDim * 0.038)) * (0.52 + rimEnergy * 0.46);
      vec3 iriShift = 0.5 + 0.5 * cos(vec3(0.0, 2.094, 4.188) + atan(N.y, N.x) * 1.6 + u_time * 0.36);
      vec3 tintedRim = mix(blendCol, iriShift * 0.95 + 0.25, 0.30);

      glassBase += tintedRim * innerGlow * (u_isLight > 0.5 ? 0.24 : 0.58);
      // Soap-bubble crescent specular reflection near rim
      float rimBand = exp(d / (minDim * 0.026));
      glassBase += mix(blendCol, vec3(1.0), 0.72) * spec * rimBand * 0.62;
      glassBase += mix(iriShift, blendCol, 0.5) * spec2 * rimBand * 0.28;

      // Shared soap-film septum wall ONLY where two bubbles actually press against each other
      if (septumInfo.w > 0.005) {
        vec3 septumCol = mix(septumInfo.rgb, vec3(0.94, 0.99, 1.0), 0.42);
        glassBase += septumCol * septumInfo.w * (u_isLight > 0.5 ? 0.35 : 0.62);
      }

      col = mix(col, glassBase, insideMask);
    }

    if (u_clusterMix < 0.99) {
      float sphereVis = 1.0 - u_clusterMix;
      for (int i = 0; i < 5; i++) {
        float br = u_bubbles[i].z;
        if (br < 4.0 * u_dpr) continue;
        float bDist = abs(length(frag - u_bubbles[i].xy) - br) / u_dpr;
        float crease = exp(-bDist * 0.44) * 0.20 * (0.55 + u_focus[i] * 0.5 + u_hover[i] * 0.6 + u_bands[i] * 0.7);
        col += u_colors[i] * crease * sphereVis * (u_isLight > 0.5 ? 0.45 : 1.0);
      }
    }

    float outerRim = exp(-abs(dPx) * 0.38) * (0.78 + u_audio * 0.3);
    float coreWhiteRim = exp(-abs(dPx + 1.2) * 1.18) * (0.3 + spec * 0.42 + u_audio * 0.26);
    if (u_isLight > 0.5) {
      col = mix(col, blendCol * 0.65, exp(-abs(dPx) * 0.55) * 0.55);
    } else {
      col += mix(blendCol, vec3(0.95, 0.99, 1.0), 0.24) * outerRim * (0.68 + rimEnergy * 0.34);
      col += vec3(0.92, 0.98, 1.0) * coreWhiteRim;
    }

    if (u_hub.z > 6.0 * u_dpr && u_isLight < 0.5) {
      float hubEdge = abs(length(frag - u_hub.xy) - u_hub.z * 0.96) / u_dpr;
      col += mix(vec3(0.38, 0.88, 1.0), vec3(0.78, 0.62, 1.0), 0.35 + 0.35 * sin(u_time * 0.8))
             * exp(-hubEdge * 0.34) * (0.46 + u_audio * 0.85) * (1.0 - u_detail);
    }

    if (u_audio > 0.04) {
      vec2 origin = mix(u_hub.xy, u_heroPos, u_detail);
      float wR = mod(u_time * 140.0 * u_dpr, minDim * 0.68);
      float wDist = abs(length(frag - origin) - wR) / u_dpr;
      col += vec3(0.18, 0.95, 0.82) * exp(-wDist * 0.14) * u_audio * 0.38 * (1.0 - wR / (minDim * 0.68));
    }

    if (u_ring.w > 0.01) {
      float sDist = abs(length(frag - u_ring.xy) - u_ring.z) / u_dpr;
      col += vec3(0.42, 0.96, 0.86) * exp(-sDist * 0.18) * u_ring.w * 0.88;
    }

    if (u_isLight < 0.5) {
      col = col / (1.0 + col * 0.18);
      float vig = smoothstep(1.2, 0.38, length((uv - 0.5) * vec2(1.06, 1.0)));
      col *= mix(0.74, 1.0, vig);
    }

    fragColor = vec4(col, 1.0);
  }
`;

const SLOT_LAYOUT = [
  { angle: -Math.PI * 0.50, dist: 0.81, size: 1.03 },
  { angle: -Math.PI * 0.89, dist: 0.85, size: 0.97 },
  { angle: -Math.PI * 0.11, dist: 0.84, size: 0.96 },
  { angle:  Math.PI * 0.70, dist: 0.82, size: 0.95 },
  { angle:  Math.PI * 0.30, dist: 0.81, size: 0.93 },
];

const nowStr = () => {
  const d = new Date();
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
};
const lerp = (a, b, t) => a + (b - a) * t;
const escapeHtml = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

function hexA(hex, a) {
  const h = String(hex || '#22d3ee').replace('#', '');
  const full = h.length === 3 ? h.split('').map((c) => c + c).join('') : h.slice(0, 6);
  const n = parseInt(full, 16) || 0x22d3ee;
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${Math.max(0, Math.min(1, a)).toFixed(3)})`;
}

function usageRing(p, size = 22, stroke = 2.6, color = 'var(--gen-accent, #2ef2b8)') {
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const v = Math.max(0, Math.min(1, p || 0));
  const h = size / 2;
  return `<svg class="uring" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">
    <circle class="u-track" cx="${h}" cy="${h}" r="${r}" fill="none" stroke-width="${stroke}"/>
    <circle class="u-arc" cx="${h}" cy="${h}" r="${r}" fill="none" stroke="${color}" stroke-width="${stroke}"
      stroke-linecap="round" stroke-dasharray="${c.toFixed(2)}" stroke-dashoffset="${(c * (1 - v)).toFixed(2)}"
      transform="rotate(-90 ${h} ${h})" ${v <= 0 ? 'opacity="0"' : ''}/>
  </svg>`;
}

export async function bootAgentShell() {
  const glCanvas = document.getElementById('gl-canvas');
  const fxCanvas = document.getElementById('fx-canvas');
  if (!glCanvas || !fxCanvas) return;
  const fxCtx = fxCanvas.getContext('2d');

  const bubblesLayer = document.getElementById('bubbles-layer');
  const bubbleCallout = document.getElementById('bubble-callout');
  const heroDetailActions = document.getElementById('hero-detail-actions');
  const genPanel = document.getElementById('gen-panel');
  const genBody = document.getElementById('gen-body');
  const genTabs = document.getElementById('gen-tabs');
  const roomPopover = document.getElementById('room-popover');
  const networkPopover = document.getElementById('network-popover');
  const devicesPopover = document.getElementById('devices-popover');
  const audioPopover = document.getElementById('audio-popover');
  const omniFormEl = document.getElementById('omni-form');
  const omniInputEl = document.getElementById('omni-input');
  const horizonCoreEl = document.getElementById('omni-mic-btn');
  const desktopStore = createDesktopStore();
  const isOrderedMode = () => desktopStore.appearanceMode === 'ordered';
  let desktopSurfaces = null;

  /* =====================================================================
     STATE & LIVE MINOSD BRIDGE
     ===================================================================== */
  const state = {
    rooms: createRooms(),
    currentRoomId: 'general',
    loggingOut: false,
    detailBubbleId: null,
    detailViewId: 'todo',
    detailMix: 0,
    detailTargetMix: 0,
    clusterMix: 1,
    connectivity: {
      available: false,
      wifi: false,
      connected: false,
      connection: null,
      bluetooth: false,
      bluetoothAvailable: false,
      connectedBtDevices: [],
      wifiNetworks: [],
      airplane: false,
    },
    sound: { available: false, volume: 70, muted: false, sinks: [] },
    selectedMailId: null,
    pdfOpts: { compress: false, highlight: true, dropPage: false, sign: false },
    hoveredBubbleId: null,
    draggingId: null,
    dragStart: { x: 0, y: 0 },
    dragOffset: { x: 0, y: 0 },
    dragMoved: false,
    dragOffsetsBySlot: Array.from({ length: 5 }, () => ({ x: 0, y: 0, vx: 0, vy: 0 })),
    mouse: { x: 0.5, y: 0.5, tx: 0.5, ty: 0.5 },
    audio: {
      listening: false, simulated: false, level: 0, smoothLevel: 0,
      bands: [0, 0, 0, 0, 0], ctx: null, analyser: null, stream: null, freqData: null, phase: 0,
    },
    popShockwaves: [],
    particles: [],
    bridgePulse: 0,
    omniEnergy: 0,
    omniFocused: false,
    omniHovered: false,
    omniPulse: 0,
    lastPopped: null,
    snapshot: null,
    transportMode: 'offline',
    sedimentBubbles: [],
    activeInteractiveCleanup: null,
    mountedInteractiveKey: null,
    log: [
      { time: nowStr(), role: 'system', text: 'MinOS AgentShell avviato.' },
    ],
    reducedMotion: window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    shaderPresetIdx: 0,
    isLightTheme: 0,
    bgCustomVec: [0.02, 0.024, 0.047],
    topology: 'orbital-cluster',
    splitRatio: 0.42,
    driftScale: 1.0,
    lensNavStyle: 'floating-pills',
    startTime: performance.now(),
    lastFrameTime: performance.now(),
    toastTimeout: null,
    whisperTimeout: null,
    simPhraseTimeout: null,
    layout: {
      w: window.innerWidth, h: window.innerHeight,
      hub: { x: 0, y: 0, r: 58 },
      bubbles: [],
      heroAnchor: { x: 0, y: 0, r: 0 },
      panelLeftX: 0,
    },
  };

  const popHold = { active: false, id: null, start: 0, charge: 0, lastCharging: false };
  const horizonState = { ripples: [], thoughts: [] };
  const HZ_PALETTE = ['#7dfce0', '#2ef2b8', '#22d3ee', '#93c5fd', '#a78bfa', '#ffffff'];
  const bubbleEls = new Map();

  const fpsGovernor = new IdleFpsGovernor({
    activeFps: 60,
    idleFps: 15,
    idleTimeoutMs: 2200,
    reducedMotion: state.reducedMotion,
    nowMs: performance.now(),
  });

  const currentRoom = () => state.rooms[state.currentRoomId] || state.rooms.general || Object.values(state.rooms)[0];
  const getBubble = (id) =>
    currentRoom().bubbles.find((b) => b.id === id || (b.aliases && b.aliases.includes(id)));

  const rpc = new MinosdRpcClient();
  const rpcCallable = Object.assign((method, params) => rpc.call(method, params), {
    call: (method, params) => rpc.call(method, params),
    onEvent: (fn) => rpc.onEvent(fn),
    subscribe: (fn) => rpc.subscribe(fn),
    getSnapshot: () => rpc.getSnapshot(),
  });

  const profileEngine = new ProfileEngine({
    doc: document,
    onProfileApplied: (profile, _contrast, rejectedErr) => {
      if (rejectedErr) {
        showToast(`Guardrail UI: ${rejectedErr.message}`);
      }
      const styles = profile.styles || {};
      const layout = profile.layout || {};
      const nav = profile.navigation || {};

      state.shaderPresetIdx = SHADER_PRESET_INDEX[styles.shader_preset] ?? 0;
      state.isLightTheme = styles.theme_mode === 'light' ? 1 : 0;
      // Preserve exact #05060c void on default dark metaball-aurora unless customized
      const bgHex =
        styles.theme_mode === 'dark' &&
        styles.shader_preset === 'metaball-aurora' &&
        (styles.palette?.bg_void || '').toUpperCase() === '#0B0E14'
          ? '#05060C'
          : styles.palette?.bg_void || '#05060C';
      document.documentElement.style.setProperty('--bg-void', bgHex);
      state.bgCustomVec = hexToRgbVec3(bgHex);

      state.topology = layout.topology || 'orbital-cluster';
      state.splitRatio = layout.detail_split_ratio || 0.42;
      state.driftScale = styles.motion?.reduced_motion ? 0 : (styles.motion?.drift_scale ?? 1.0);
      state.reducedMotion = Boolean(styles.motion?.reduced_motion);
      state.lensNavStyle = nav.lens_nav_style || 'floating-pills';
      fpsGovernor.setReducedMotion(state.reducedMotion, performance.now());
      fpsGovernor.wake('profile', performance.now());

      const voiceHintsEl = document.getElementById('voice-hints');
      if (voiceHintsEl) voiceHintsEl.hidden = nav.show_voice_hints === false;

      const heroB = getBubble(state.detailBubbleId);
      pluginCtx.genUi?.notifyHostContextChanged?.(profile, heroB?.colorHex || '#2ef2b8');
      if (state.detailBubbleId) renderGenerativePanel();
    },
  });
  profileEngine.startTrustChromeWatchdog();

  const pluginCtx = {
    rpc: rpcCallable,
    client: rpc,
    callRpc: (method, params) => rpc.call(method, params),
    onEvent: (fn) => rpc.onEvent(fn),
    onDaemonEvent: (fn) => rpc.onEvent(fn),
    getSnapshot: () => state.snapshot,
    getUiProfile: () => profileEngine.getProfile(),
    getActiveRoom: () => currentRoom(),
    getActiveBubble: () => getBubble(state.detailBubbleId) || currentRoom().bubbles[0],
    getFocusedBubbleId: () => state.detailBubbleId || state.snapshot?.focused_bubble_id || null,
    isSplitDetailOpen: () => state.detailTargetMix > 0.5,
    enterSplitDetail: (bubbleId, lensId = null) => enterDetailMode(bubbleId, lensId),
    exitSplitDetail: () => exitDetailMode(),
    openCatalogLens: (bubbleId, catalogKind) => {
      enterDetailMode(bubbleId, catalogKind);
      return rpc.call('minosd.lens.open', {
        bubble_id: bubbleId,
        spec: { kind: 'catalog', catalog_kind: catalogKind, props: {} },
      }).catch(() => null);
    },
    focusBubble: (bubbleId, focusPct) =>
      rpc.call('minosd.bubble.focus', { bubble_id: bubbleId, focus_pct: focusPct }).catch(() => null),
    onFocusBubble: (bubbleId) => {
      const b = getBubble(bubbleId);
      if (b) {
        ensureTabs(b);
        if (!b.openTabs.includes('terminal')) b.openTabs.push('terminal');
        if (!b.openTabs.includes('trace')) b.openTabs.push('trace');
        const nextView = state.detailBubbleId === b.id && state.detailViewId === 'terminal' ? 'trace' : 'terminal';
        enterDetailMode(b.id, nextView);
      }
    },
    onSelectLens: (lensId) => {
      const lens = (state.snapshot?.lenses || []).find((l) => l.lens_id === lensId);
      const ck = lens?.spec?.catalog_kind;
      if (ck && state.detailBubbleId) {
        const b = getBubble(state.detailBubbleId);
        if (b) {
          openTab(b, ck);
          renderGenerativePanel();
        }
      }
    },
    showToast: (t) => showToast(t),
    rootElement: document.getElementById('app-shell'),
    overlayRoot: document.getElementById('supervisor-overlay-slot'),
    hoodLatch: null,
    genUi: null,
  };

  const [genUiMod, hoodLatchMod] = await Promise.all([
    import('./genui/index.js').catch(() => null),
    import('./hood-latch/index.js').catch(() => null),
  ]);
  if (hoodLatchMod?.initHoodLatch) {
    try {
      pluginCtx.hoodLatch = (await hoodLatchMod.initHoodLatch(pluginCtx)) || hoodLatchMod;
    } catch (err) {
      console.warn('[MinOS] hoodLatch init:', err);
    }
  }
  if (genUiMod?.initGenUi) {
    try {
      pluginCtx.genUi = (await genUiMod.initGenUi(pluginCtx)) || genUiMod;
    } catch (err) {
      console.warn('[MinOS] genUi init:', err);
    }
  }

  function computeOnAccentLocal(hex) {
    const [r, g, b] = hexToRgbVec3(hex || '#63D0DF');
    const lin = (c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
    const lum = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    return lum > 0.30 ? '#111317' : '#FFFFFF';
  }

  function applyCosmicThemeToDom(ct) {
    if (!ct) return;
    Object.assign(desktopStore.cosmicTheme, ct);
    const root = document.documentElement;
    const isDark = ct.is_dark !== false;
    const isFrosted = ct.is_frosted !== false;
    const accent = ct.accent_hex || (isDark ? '#63D0DF' : '#006B77');
    const onAccent = ct.on_accent_hex || computeOnAccentLocal(accent);
    const roundness = ct.roundness || 'round';

    root.setAttribute('data-theme', isDark ? 'dark' : 'light');
    root.setAttribute('data-frosted', isFrosted ? 'true' : 'false');
    root.setAttribute('data-roundness', roundness);

    root.style.setProperty('--cosmic-accent', accent);
    root.style.setProperty('--cosmic-on-accent', onAccent);
    if (ct.bg_color_hex) root.style.setProperty('--cosmic-bg', ct.bg_color_hex);
    if (ct.primary_container_hex) root.style.setProperty('--cosmic-primary-container', ct.primary_container_hex);
    if (ct.secondary_container_hex) root.style.setProperty('--cosmic-secondary-container', ct.secondary_container_hex);
    if (ct.bg_component_hex) root.style.setProperty('--cosmic-component', ct.bg_component_hex);
    root.style.setProperty('--cosmic-blur', `${isFrosted ? ct.glass_blur_px ?? 20 : 0}px`);
    root.style.setProperty('--cosmic-surface-alpha', String(isFrosted ? ct.surface_alpha ?? 0.80 : 1.0));
    if (ct.interface_font) {
      root.style.setProperty(
        '--font-sans',
        `"${ct.interface_font}", "Fira Sans", system-ui, -apple-system, sans-serif`
      );
    }
    if (ct.monospace_font) {
      root.style.setProperty(
        '--font-mono',
        `"${ct.monospace_font}", "Fira Mono", ui-monospace, monospace`
      );
    }

    state.isLightTheme = isDark ? 0 : 1;
    state.bgCustomVec = hexToRgbVec3(ct.bg_color_hex || (isDark ? '#1B1B1F' : '#F4F4F7'));

    // Tint the primary active activity and WebGL cluster accent to match the user's selected COSMIC accent
    const accVec = hexToRgbVec3(accent);
    Object.values(state.rooms).forEach((rm) => {
      const lead = rm.bubbles?.[0];
      if (lead && !lead.isEmpty) {
        lead.color = accVec;
        lead.colorHex = accent;
        lead.glowHex = accent;
      }
    });
    fpsGovernor.wake('cosmic-theme', performance.now());
  }

  async function updateCosmicTheme(patch, reason = 'Aggiornamento stile COSMIC') {
    // Optimistic local update so UI responds in <1ms and works identically offline
    const next = { ...desktopStore.cosmicTheme, ...patch };
    if (patch.is_dark !== undefined && patch.is_dark !== desktopStore.cosmicTheme.is_dark) {
      if (patch.is_dark) {
        Object.assign(next, {
          bg_color_hex: '#1B1B1F',
          primary_container_hex: '#242429',
          secondary_container_hex: '#2E2E34',
          bg_component_hex: '#33333B',
          text_tint_hex: '#F2F2F5',
          neutral_tint_hex: '#A8A8B3',
        });
      } else {
        Object.assign(next, {
          bg_color_hex: '#F4F4F7',
          primary_container_hex: '#FFFFFF',
          secondary_container_hex: '#EAEAEF',
          bg_component_hex: '#E1E1E8',
          text_tint_hex: '#1B1B1F',
          neutral_tint_hex: '#52525C',
        });
      }
      if (!patch.accent_hex) {
        const sw = COSMIC_ACCENT_SWATCHES.find(
          (s) =>
            s.darkHex.toUpperCase() === (desktopStore.cosmicTheme.accent_hex || '').toUpperCase() ||
            s.lightHex.toUpperCase() === (desktopStore.cosmicTheme.accent_hex || '').toUpperCase()
        );
        next.accent_hex = sw ? (patch.is_dark ? sw.darkHex : sw.lightHex) : patch.is_dark ? '#63D0DF' : '#006B77';
      }
    }
    if (next.accent_hex) {
      next.on_accent_hex = computeOnAccentLocal(next.accent_hex);
    }
    applyCosmicThemeToDom(next);
    rebuildBubbleNodes();
    if (state.detailBubbleId) renderGenerativePanel();

    try {
      const res = await rpc.call('minosd.cosmic.update', { patch, reason });
      if (res?.cosmic_theme) {
        applyCosmicThemeToDom(res.cosmic_theme);
      }
      showToast(reason);
    } catch {
      showToast(reason);
    }
  }

  /* Merge live minosd snapshot into our rich Organic Focus room model without losing rich cards */
  function syncFromDaemonSnapshot(snap) {
    if (!snap) return;
    state.snapshot = snap;
    if (snap.ui_profile) {
      profileEngine.applyProfile(snap.ui_profile);
    }
    if (snap.cosmic_theme) {
      applyCosmicThemeToDom(snap.cosmic_theme);
    }

    if (snap.active_room_id && state.rooms[snap.active_room_id] && state.currentRoomId !== snap.active_room_id) {
      state.currentRoomId = snap.active_room_id;
    }

    // minosd may still be in a room this shell does not show; what is started without an activity
    // would end up there.
    if (snap.active_room_id && !state.rooms[snap.active_room_id] && !state.roomAnnounced) {
      state.roomAnnounced = true;
      rpc.call('minosd.room.switch', { room_id: state.currentRoomId }).catch(() => {});
    }

    const room = currentRoom();
    const daemonRoomBubbles = (snap.bubbles || []).filter((db) => db.room_id === room.id);
    state.sedimentBubbles = daemonRoomBubbles.filter((db) => db.archived || db.residency?.tier === 'sediment');

    const activeDaemon = daemonRoomBubbles.filter((db) => !db.archived && db.residency?.tier !== 'sediment');
    let changedDom = false;

    activeDaemon.slice(0, 5).forEach((db, idx) => {
      let local = room.bubbles.find(
        (lb) => lb.id === db.bubble_id || (lb.aliases && lb.aliases.includes(db.bubble_id))
      );
      if (!local) {
        // Fill empty 'Altro' slot if a brand-new bubble was created in minosd!
        const emptySlot = room.bubbles.find((lb) => lb.isEmpty);
        const pal = BUBBLE_PALETTE[idx % 4];
        if (emptySlot) {
          Object.assign(emptySlot, {
            id: db.bubble_id,
            isEmpty: false,
            popped: false,
            title: db.title,
            icon: 'sparkles',
            color: pal.color,
            colorHex: pal.colorHex,
            glowHex: pal.glowHex,
            preview: 'list',
            summary: db.subtitle || 'Incarico attivo gestito da MinOS.',
            todos: [],
          });
          local = emptySlot;
          changedDom = true;
        }
      }
      if (local) {
        local.daemonId = db.bubble_id;
        local.harness = db.harness;
        if (typeof db.focus_pct === 'number') local.focus = db.focus_pct;
        if (db.status === 'running') {
          local.status = 'active';
          local.statusLabel = 'In corso';
        } else if (db.status === 'awaiting_approval') {
          local.status = 'active';
          local.statusLabel = 'Conferma richiesta';
        }

        // Sync tasks from minosd for newly added tasks
        const dbTasks = (snap.tasks || []).filter((t) => t.bubble_id === db.bubble_id);
        if (dbTasks.length > 0 && (!local.todos || local.todos.length === 0)) {
          local.todos = dbTasks.map((t) => ({
            id: t.task_id,
            daemonTaskId: t.task_id,
            title: t.title,
            meta: t.notes || 'Seguito da MinOS',
            done: t.status === 'done',
            progress: t.status === 'done' ? 1 : t.status === 'in_progress' ? 0.6 : 0.2,
          }));
        }

        // Attach any MCP App (`mcp_app`), Hood Latch (`terminal` / `trace`), or Native Wayland App (`native_apps`) from minosd
        const dbLenses = (snap.lenses || []).filter((l) => l.bubble_id === db.bubble_id);
        ensureTabs(local);
        local.mcpLenses = {};
        for (const dl of dbLenses) {
          if (dl.spec?.kind === 'mcp_app') {
            const tabId = `mcp-${dl.lens_id}`;
            local.mcpLenses[tabId] = dl;
            if (!local.openTabs.includes(tabId)) {
              local.openTabs.push(tabId);
            }
          } else if (dl.spec?.catalog_kind === 'terminal' || dl.spec?.catalog_kind === 'trace') {
            const tabId = dl.spec.catalog_kind;
            if (!local.openTabs.includes(tabId)) {
              local.openTabs.push(tabId);
            }
          }
        }

        const dbApps = (snap.native_apps || []).filter((na) => na.bubble_id === db.bubble_id);
        // An app launched a moment ago may be missing from a snapshot taken just before.
        local.nativeApps = Object.fromEntries(
          Object.entries(local.nativeApps).filter(([, na]) => Date.now() - (na.started_at_ms || 0) < 2000)
        );
        for (const na of dbApps) {
          const tabId = `native-${na.session_id}`;
          local.nativeApps[tabId] = na;
          if (!local.openTabs.includes(tabId)) {
            local.openTabs.push(tabId);
          }
        }
        local.openTabs = local.openTabs.filter((id) => !id.startsWith('native-') || local.nativeApps[id]);
      }
    });

    if (changedDom) rebuildBubbleNodes();
    renderHud();
    renderDevicesPopover();
    renderGlobalApprovals();
    if (state.detailBubbleId) renderGenerativePanel();
  }

  /* =====================================================================
     4. GEOMETRY & WEBGL2 ENGINE
     ===================================================================== */
  function computeTopologySlotPos(slotIdx, cx, cy, unit, w, h, distHub) {
    const cfg = SLOT_LAYOUT[slotIdx];
    if (state.topology === 'docked-columns' && w >= 820) {
      const railX = Math.max(132, w * 0.14);
      const topY = 148;
      const stepY = Math.min(138, (h - 270) / 4.2);
      return { x: railX, y: topY + slotIdx * stepY, scale: 0.72 };
    }
    if (state.topology === 'focus-zen') {
      if (slotIdx === 0) return { x: cx, y: cy - 10, scale: 1.24 };
      const ang = -Math.PI * 0.8 + (slotIdx - 1) * (Math.PI * 0.53);
      return { x: cx + Math.cos(ang) * distHub * 1.32, y: cy + Math.sin(ang) * distHub * 1.2, scale: 0.76 };
    }
    if (state.topology === 'grid-bento' && w >= 820) {
      const col = slotIdx % 3;
      const row = Math.floor(slotIdx / 3);
      const gx = cx + (col - 1) * (unit * 1.48) + (row === 1 ? unit * 0.74 : 0);
      const gy = cy + (row - 0.45) * (unit * 1.34);
      return { x: gx, y: gy, scale: 0.94 };
    }
    return {
      x: cx + Math.cos(cfg.angle) * distHub,
      y: cy + Math.sin(cfg.angle) * distHub,
      scale: 1.0,
    };
  }

  function computeLayout(nowSec) {
    const w = window.innerWidth;
    const h = window.innerHeight;
    state.layout.w = w;
    state.layout.h = h;

    state.detailMix += (state.detailTargetMix - state.detailMix) * 0.11;
    if (Math.abs(state.detailMix - state.detailTargetMix) < 0.001) {
      state.detailMix = state.detailTargetMix;
    }
    const m = state.detailMix;

    const minDim = Math.min(w * 0.68, h * 0.78);
    const unit = Math.max(112, Math.min(186, minDim * 0.318));
    const cx = w * 0.5 + (state.mouse.x - 0.5) * 12;
    const cy = h * 0.455 + (state.mouse.y - 0.5) * 8;

    const voiceBoost = state.audio.smoothLevel;
    state.layout.hub = { x: cx, y: cy, r: 0.01 };
    const targetCluster = state.topology === 'orbital-cluster' ? 1 - m : 0;
    state.clusterMix += (targetCluster - state.clusterMix) * 0.14;
    if (Math.abs(state.clusterMix - targetCluster) < 0.001) state.clusterMix = targetCluster;

    const compactMobile = w < 820;
    const splitPct = Math.max(0.28, Math.min(0.6, state.splitRatio || 0.42));
    const heroX = compactMobile ? w * 0.5 : Math.max(204, w * (splitPct * 0.55));
    const heroY = compactMobile ? 110 : h * 0.415;
    const heroR = compactMobile ? 36 : Math.min(138, Math.max(96, Math.min(w * 0.11, h * 0.165))) + voiceBoost * 12;
    state.layout.heroAnchor = { x: heroX, y: heroY, r: heroR };
    state.layout.panelLeftX = w < 1040 ? w * 0.36 : w * splitPct;

    const room = currentRoom();
    const out = [];
    let anySpringMoving = Math.abs(state.detailMix - state.detailTargetMix) > 0.002;

    for (let i = 0; i < 5; i++) {
      const b = room.bubbles.find((it) => it.slot === i);
      if (!b) continue;
      const cfg = SLOT_LAYOUT[i];

      const driftAmp = state.reducedMotion ? 0 : (b.status === 'active' ? 6.0 : 4.2) * state.driftScale;
      const ox = Math.sin(nowSec * (0.58 + i * 0.13) + i * 1.7) * driftAmp * (1 - m * 0.45);
      const oy = Math.cos(nowSec * (0.51 + i * 0.17) + i * 2.3) * driftAmp * (1 - m * 0.45);

      const spring = state.dragOffsetsBySlot[i];
      if (state.draggingId !== b.id) {
        spring.vx = (spring.vx - spring.x * 0.12) * 0.78;
        spring.vy = (spring.vy - spring.y * 0.12) * 0.78;
        spring.x += spring.vx;
        spring.y += spring.vy;
        if (Math.abs(spring.x) < 0.05) spring.x = 0;
        else anySpringMoving = true;
        if (Math.abs(spring.y) < 0.05) spring.y = 0;
        else anySpringMoving = true;
      } else {
        anySpringMoving = true;
      }

      const autoRelevance = computeActivityRelevance(b, state.detailBubbleId === b.id);
      const focusScale = b.isEmpty ? 0.9 : 0.88 + (autoRelevance / 100) * 0.22;
      const hoverBoost = state.hoveredBubbleId === b.id ? 1.055 : 1.0;
      const audioBand = state.audio.bands[i] || 0;

      if (b.popScale === undefined) b.popScale = b.popped ? 0 : 1;
      b.popScale += ((b.popped ? 0 : 1) - b.popScale) * 0.14;

      const focusPush = Math.max(0, focusScale - 0.96) * 0.55;
      const distHub = unit * (cfg.dist + focusPush) * (0.86 + 0.14 * b.popScale) + audioBand * 8;
      const slotPos = computeTopologySlotPos(i, cx, cy, unit, w, h, distHub);
      const rFactor = lerp(0.63, 0.67, state.clusterMix);
      const rHub = unit * rFactor * cfg.size * slotPos.scale * focusScale * hoverBoost + audioBand * 11;
      const hubX = slotPos.x + ox + spring.x;
      const hubY = slotPos.y + oy + spring.y;
      // Pull SDF curvature centers slightly inward in fluid cluster so bubbles press naturally at the center
      // while keeping DOM labels centered cleanly inside each visible outer bubble dome!
      const sdfPull = 0.21 * state.clusterMix * (1 - m);
      const sdfHubX = lerp(hubX, cx + spring.x * 0.4, sdfPull);
      const sdfHubY = lerp(hubY, cy + spring.y * 0.4, sdfPull);

      const isHero = state.detailBubbleId === b.id;
      let detX = hubX;
      let detY = hubY;
      let detR = rHub;
      if (m > 0.001) {
        if (isHero) {
          const ch = popHold.charge;
          const jitter = ch > 0.01 ? (Math.random() - 0.5) * ch * 6 : 0;
          detX = heroX + ox * 0.35 + jitter;
          detY = heroY + oy * 0.45 + jitter * 0.6;
          detR = heroR * (state.hoveredBubbleId === b.id ? 1.03 : 1.0) * (1 + ch * 0.06);
        } else if (compactMobile) {
          detX = -120;
          detY = -120;
          detR = 0.01;
        } else {
          detX = heroX;
          detY = heroY;
          detR = 0.01;
          b._satAng = null;
        }
      }

      const tgtX = lerp(hubX, detX, m);
      const tgtY = lerp(hubY, detY, m);
      const tgtGx = lerp(sdfHubX, detX, m);
      const tgtGy = lerp(sdfHubY, detY, m);
      const tgtRaw = lerp(rHub, detR, m);
      if (b._sx === undefined) {
        b._sx = tgtX;
        b._sy = tgtY;
        b._gx = tgtGx;
        b._gy = tgtGy;
        b._sr = tgtRaw;
      }
      const sm = state.draggingId === b.id ? 0.55 : 0.17;
      b._sx += (tgtX - b._sx) * sm;
      b._sy += (tgtY - b._sy) * sm;
      b._gx += (tgtGx - b._gx) * sm;
      b._gy += (tgtGy - b._gy) * sm;
      b._sr += (tgtRaw - b._sr) * sm;
      if (Math.hypot(tgtX - b._sx, tgtY - b._sy) > 0.6) anySpringMoving = true;

      const finalR = Math.max(0.01, b._sr * b.popScale);

      out.push({
        id: b.id,
        slot: i,
        x: b._sx,
        y: b._sy,
        gx: b._gx,
        gy: b._gy,
        r: finalR,
        rawR: b._sr,
        satAng: isHero ? null : (b._satAng ?? null),
        popScale: b.popScale,
        color: b.color,
        active: isHero ? 1.15 : b.status === 'active' ? 1 : b.status === 'background' ? 0.72 : b.isEmpty ? 0.18 : 0.45,
        hovered: state.hoveredBubbleId === b.id ? 1 : 0,
        focus: autoRelevance / 100,
        isHero,
        receded: m > 0.35 && !isHero,
      });
    }

    state.layout.bubbles = out;
    state.bridgePulse *= 0.94;
    fpsGovernor.setContinuousActivity(
      {
        springActive: anySpringMoving,
        voiceActive: state.audio.listening || state.audio.smoothLevel > 0.02,
        holdPopActive: popHold.active || popHold.charge > 0.01,
        particlesActive:
          state.particles.length > 0 ||
          state.popShockwaves.length > 0 ||
          horizonState.thoughts.length > 0,
      },
      performance.now()
    );
  }

  let gl = glCanvas.getContext('webgl2', { alpha: false, antialias: true, powerPreference: 'high-performance' });
  let glProgram = null;
  const glUniforms = {};
  let useFallback2D = false;

  function compileShader(type, src) {
    const sh = gl.createShader(type);
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
      console.warn('Shader error:', gl.getShaderInfoLog(sh));
      return null;
    }
    return sh;
  }

  function initWebGL() {
    if (!gl) {
      useFallback2D = true;
      document.body.classList.add('no-webgl');
      return;
    }
    const vs = compileShader(gl.VERTEX_SHADER, VERT_SRC);
    const fs = compileShader(gl.FRAGMENT_SHADER, FRAG_SRC);
    if (!vs || !fs) {
      useFallback2D = true;
      document.body.classList.add('no-webgl');
      return;
    }

    glProgram = gl.createProgram();
    gl.attachShader(glProgram, vs);
    gl.attachShader(glProgram, fs);
    gl.linkProgram(glProgram);
    if (!gl.getProgramParameter(glProgram, gl.LINK_STATUS)) {
      useFallback2D = true;
      document.body.classList.add('no-webgl');
      return;
    }
    gl.useProgram(glProgram);

    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const aPos = gl.getAttribLocation(glProgram, 'a_pos');
    gl.enableVertexAttribArray(aPos);
    gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);

    [
      'u_res', 'u_dpr', 'u_time', 'u_mouse', 'u_audio', 'u_detail', 'u_detailCol',
      'u_heroPos', 'u_heroR', 'u_panelX', 'u_hub', 'u_ring', 'u_omniRect', 'u_omniEnergy',
      'u_preset', 'u_isLight', 'u_bgCustom', 'u_clusterMix',
    ].forEach((n) => {
      glUniforms[n] = gl.getUniformLocation(glProgram, n);
    });
    glUniforms.bubbles = Array.from({ length: 5 }, (_, i) => gl.getUniformLocation(glProgram, `u_bubbles[${i}]`));
    glUniforms.colors = Array.from({ length: 5 }, (_, i) => gl.getUniformLocation(glProgram, `u_colors[${i}]`));
    glUniforms.focus = Array.from({ length: 5 }, (_, i) => gl.getUniformLocation(glProgram, `u_focus[${i}]`));
    glUniforms.hover = Array.from({ length: 5 }, (_, i) => gl.getUniformLocation(glProgram, `u_hover[${i}]`));
    glUniforms.bands = Array.from({ length: 5 }, (_, i) => gl.getUniformLocation(glProgram, `u_bands[${i}]`));
  }

  function resizeCanvases() {
    const dpr = Math.min(window.devicePixelRatio || 1, 1.75);
    const w = window.innerWidth;
    const h = window.innerHeight;
    glCanvas.width = Math.round(w * dpr);
    glCanvas.height = Math.round(h * dpr);
    fxCanvas.width = Math.round(w * dpr);
    fxCanvas.height = Math.round(h * dpr);
    fxCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
    if (gl && !useFallback2D) gl.viewport(0, 0, glCanvas.width, glCanvas.height);
    fpsGovernor.wake('resize', performance.now());
  }
  initWebGL();
  resizeCanvases();
  window.addEventListener('resize', resizeCanvases);

  /* =====================================================================
     5. PARTICLES, ENERGY BEADS, BEZIER BOARD THREADS & THOUGHT MOTES
     ===================================================================== */
  function spawnPopBurst(x, y, hexColor) {
    state.popShockwaves.push({ x, y, r: 22, alpha: 1.0, color: hexColor });
    for (let i = 0; i < 40; i++) {
      const ang = (Math.PI * 2 * i) / 40 + (Math.random() - 0.5) * 0.25;
      const speed = 1.6 + Math.random() * 5.6;
      state.particles.push({
        x, y,
        vx: Math.cos(ang) * speed,
        vy: Math.sin(ang) * speed,
        size: 1.5 + Math.random() * 3.2,
        alpha: 0.95,
        decay: 0.016 + Math.random() * 0.018,
        color: i % 3 === 0 ? '#ffffff' : hexColor,
      });
    }
    fpsGovernor.wake('pop', performance.now());
  }

  function renderFx(nowSec) {
    const { w, h, hub, bubbles, heroAnchor, panelLeftX } = state.layout;
    fxCtx.clearRect(0, 0, w, h);

    if (state.detailMix < 0.75 && !state.isLightTheme && state.topology === 'orbital-cluster') {
      const bLeft = bubbles.find((b) => b.slot === 1);
      if (bLeft && bLeft.r > 8) {
        const tx = (nowSec * 0.24) % 1;
        const bx = tx * bLeft.x;
        const startY = hub.y + Math.min(h, 600) * 0.04;
        const curveY =
          startY + (bLeft.y - startY) * Math.pow(Math.max(tx, 0.0001), 1.35) -
          Math.sin(tx * 5.2 - nowSec * 1.1) * 14 * (1 - tx);
        const g = fxCtx.createRadialGradient(bx, curveY, 1, bx, curveY, 20 + state.audio.smoothLevel * 10);
        g.addColorStop(0, `rgba(220,252,255,${0.95 * (1 - state.detailMix)})`);
        g.addColorStop(0.32, `rgba(56,212,255,${0.55 * (1 - state.detailMix)})`);
        g.addColorStop(1, 'rgba(56,212,255,0)');
        fxCtx.fillStyle = g;
        fxCtx.beginPath();
        fxCtx.arc(bx, curveY, 20 + state.audio.smoothLevel * 10, 0, Math.PI * 2);
        fxCtx.fill();
      }
    }

    if (state.detailMix > 0.25 && w >= 820) {
      const bHero = getBubble(state.detailBubbleId);
      const colHex = bHero ? bHero.colorHex : '#2ef2b8';
      const xStart = heroAnchor.x + heroAnchor.r * 0.85;
      const xEnd = panelLeftX + 12;
      for (let k = 0; k < 2; k++) {
        const t = (nowSec * (0.48 + state.bridgePulse * 0.35) + k * 0.5) % 1;
        const bx = lerp(xStart, xEnd, t);
        const by = heroAnchor.y - Math.sin(t * 6.28 - nowSec * 3.0) * 11 * Math.sin(t * Math.PI);
        const alpha = Math.sin(t * Math.PI) * state.detailMix;
        fxCtx.save();
        fxCtx.globalAlpha = alpha;
        fxCtx.fillStyle = '#ffffff';
        fxCtx.shadowColor = colHex;
        fxCtx.shadowBlur = 16;
        fxCtx.beginPath();
        fxCtx.arc(bx, by, 3.2 + state.bridgePulse * 2.5, 0, Math.PI * 2);
        fxCtx.fill();
        fxCtx.restore();
      }
    }

    for (let i = state.popShockwaves.length - 1; i >= 0; i--) {
      const s = state.popShockwaves[i];
      s.r += 10.5;
      s.alpha *= 0.92;
      fxCtx.save();
      fxCtx.strokeStyle = s.color;
      fxCtx.globalAlpha = s.alpha * 0.65;
      fxCtx.lineWidth = 2.4;
      fxCtx.beginPath();
      fxCtx.arc(s.x, s.y, s.r, 0, Math.PI * 2);
      fxCtx.stroke();
      fxCtx.restore();
      if (s.alpha < 0.03) state.popShockwaves.splice(i, 1);
    }

    for (let i = state.particles.length - 1; i >= 0; i--) {
      const pt = state.particles[i];
      pt.x += pt.vx;
      pt.y += pt.vy;
      pt.vx *= 0.96;
      pt.vy *= 0.96;
      pt.alpha -= pt.decay;
      if (pt.alpha <= 0) {
        state.particles.splice(i, 1);
        continue;
      }
      fxCtx.save();
      fxCtx.globalAlpha = pt.alpha;
      fxCtx.fillStyle = pt.color;
      fxCtx.shadowColor = pt.color;
      fxCtx.shadowBlur = 12;
      fxCtx.beginPath();
      fxCtx.arc(pt.x, pt.y, pt.size, 0, Math.PI * 2);
      fxCtx.fill();
      fxCtx.restore();
    }
  }

  function renderFallback2D() {
    const { w, h, hub, bubbles } = state.layout;
    fxCtx.fillStyle = state.isLightTheme ? '#f5f3ee' : '#05060c';
    fxCtx.fillRect(0, 0, w, h);
    bubbles.forEach((b) => {
      if (b.r < 2) return;
      const [cr, cg, cb] = b.color.map((v) => Math.round(v * 255));
      const g = fxCtx.createRadialGradient(b.x, b.y, b.r * 0.15, b.x, b.y, b.r * 1.25);
      g.addColorStop(0, 'rgba(12,16,30,0.85)');
      g.addColorStop(0.75, `rgba(${cr},${cg},${cb},0.35)`);
      g.addColorStop(1, `rgba(${cr},${cg},${cb},0)`);
      fxCtx.fillStyle = g;
      fxCtx.beginPath();
      fxCtx.arc(b.x, b.y, b.r * 1.25, 0, Math.PI * 2);
      fxCtx.fill();
    });
    if (hub.r > 4) {
      const hg = fxCtx.createRadialGradient(hub.x, hub.y, 4, hub.x, hub.y, hub.r * 1.3);
      hg.addColorStop(0, 'rgba(20,30,52,0.9)');
      hg.addColorStop(0.7, 'rgba(56,189,248,0.4)');
      hg.addColorStop(1, 'rgba(56,189,248,0)');
      fxCtx.fillStyle = hg;
      fxCtx.beginPath();
      fxCtx.arc(hub.x, hub.y, hub.r * 1.3, 0, Math.PI * 2);
      fxCtx.fill();
    }
  }

  function renderBoardThreads(nowMs) {
    if (state.detailMix < 0.5 || state.layout.w < 820) return;
    const b = getBubble(state.detailBubbleId);
    if (!b) return;
    const cards = genBody.querySelectorAll('.board-card');
    if (!cards.length) return;
    const bodyRect = genBody.getBoundingClientRect();
    const k = Math.min(1, (state.detailMix - 0.5) / 0.5);
    const sx = state.layout.panelLeftX + 10;
    const sy = state.layout.heroAnchor.y;
    const t = nowMs / 1000;
    const ctx = fxCtx;
    ctx.save();
    if (!state.isLightTheme) ctx.globalCompositeOperation = 'lighter';
    cards.forEach((card, i) => {
      const r = card.getBoundingClientRect();
      if (r.bottom < bodyRect.top + 10 || r.top > bodyRect.bottom - 20) return;
      const tx = r.left + 2;
      const ty = r.top + Math.min(r.height / 2, 34);
      const hot = card.matches(':hover') || card.classList.contains('dragging') || card.classList.contains('is-live');
      const c1x = sx + (tx - sx) * 0.5;
      const grad = ctx.createLinearGradient(sx, sy, tx, ty);
      grad.addColorStop(0, hexA(b.colorHex, 0.02));
      grad.addColorStop(1, hexA(b.colorHex, (hot ? 0.55 : 0.2) * k));
      ctx.strokeStyle = grad;
      ctx.lineWidth = hot ? 1.4 : 1;
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.bezierCurveTo(c1x, sy, c1x, ty, tx, ty);
      ctx.stroke();

      const p = (t * (0.32 + (hot ? 0.25 : 0)) + i * 0.27) % 1;
      const u = 1 - p;
      const bx = u * u * u * sx + 3 * u * u * p * c1x + 3 * u * p * p * c1x + p * p * p * tx;
      const by = u * u * u * sy + 3 * u * u * p * sy + 3 * u * p * p * ty + p * p * p * ty;
      ctx.globalAlpha = Math.sin(p * Math.PI) * k * (hot ? 1 : 0.7);
      ctx.fillStyle = state.isLightTheme ? b.colorHex : '#ffffff';
      ctx.shadowColor = b.colorHex;
      ctx.shadowBlur = 10;
      ctx.beginPath();
      ctx.arc(bx, by, hot ? 2.4 : 1.7, 0, Math.PI * 2);
      ctx.fill();
      ctx.shadowBlur = 0;

      ctx.globalAlpha = k * (hot ? 0.95 : 0.55);
      ctx.fillStyle = b.colorHex;
      ctx.beginPath();
      ctx.arc(tx, ty, hot ? 3 : 2.2, 0, Math.PI * 2);
      ctx.fill();
      ctx.globalAlpha = 1;
    });
    ctx.restore();
  }

  function renderFocusRing() {
    if (popHold.charge <= 0.01 || state.detailMix < 0.3 || state.layout.w < 820) return;
    const hb = state.layout.bubbles.find((x) => x.isHero);
    if (!hb || hb.r < 10) return;
    const pc = popHold.charge;
    const start = -Math.PI / 2;
    const ctx = fxCtx;
    ctx.save();
    ctx.globalCompositeOperation = 'lighter';
    ctx.lineCap = 'round';
    ctx.strokeStyle = '#fb7185';
    ctx.shadowColor = '#f43f5e';
    ctx.shadowBlur = 18;
    ctx.globalAlpha = 0.35 + pc * 0.6;
    ctx.lineWidth = 2.5 + pc * 2;
    ctx.beginPath();
    ctx.arc(hb.x, hb.y, hb.r + 6 - pc * 3, start, start + pc * Math.PI * 2);
    ctx.stroke();
    ctx.restore();
  }

  function thoughtTarget() {
    return state.detailTargetMix > 0.5 ? state.layout.heroAnchor : state.layout.hub;
  }

  function releaseThought(text) {
    const rect = omniInputEl.getBoundingClientRect();
    const cs = getComputedStyle(omniInputEl);
    const font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    const off = document.createElement('canvas');
    const octx = off.getContext('2d');
    if (!octx) return;
    octx.font = font;
    const textW = Math.ceil(octx.measureText(text).width);
    const pad = 6;
    off.width = Math.max(1, Math.min(textW + pad * 2, 1600));
    off.height = Math.max(1, Math.ceil(rect.height || 36) + pad * 2);
    octx.font = font;
    octx.textBaseline = 'middle';
    octx.fillStyle = '#fff';
    octx.fillText(text, pad, off.height / 2);
    const data = octx.getImageData(0, 0, off.width, off.height).data;
    let pts = [];
    for (let yy = 0; yy < off.height; yy += 2) {
      for (let xx = 0; xx < off.width; xx += 2) {
        if (data[(yy * off.width + xx) * 4 + 3] > 110) pts.push([xx, yy]);
      }
    }
    const cap = 420;
    if (pts.length > cap) {
      for (let i = pts.length - 1; i > 0; i--) {
        const j = (Math.random() * (i + 1)) | 0;
        [pts[i], pts[j]] = [pts[j], pts[i]];
      }
      pts = pts.slice(0, cap);
    }
    const left = rect.left + parseFloat(cs.paddingLeft || '0') - pad;
    const top = rect.top + rect.height / 2 - off.height / 2;
    const now = performance.now();
    const tg = thoughtTarget();
    pts.forEach(([px, py]) => {
      const sx = left + px;
      const sy = top + py;
      const nx = px / off.width;
      horizonState.thoughts.push({
        sx, sy,
        c1x: lerp(sx, tg.x, 0.3) + (Math.random() - 0.5) * 260,
        c1y: Math.min(sy, tg.y) - 40 - Math.random() * 170,
        ox: (Math.random() - 0.5) * 34,
        oy: (Math.random() - 0.5) * 34,
        t0: now + 140 + nx * 260 + Math.random() * 80,
        dur: 640 + Math.random() * 380,
        size: 0.7 + Math.random() * 1.2,
        color: HZ_PALETTE[(Math.random() * HZ_PALETTE.length) | 0],
      });
    });
    fpsGovernor.wake('thought', now);
    setTimeout(() => {
      const t2 = thoughtTarget();
      state.popShockwaves.push({ x: t2.x, y: t2.y, r: 10, alpha: 0.7, color: '#7dfce0' });
      fpsGovernor.wake('shockwave', performance.now());
    }, 1020);
  }

  function renderThoughts(nowMs) {
    const arr = horizonState.thoughts;
    if (!arr.length) return;
    const tg = thoughtTarget();
    const ctx = fxCtx;
    ctx.save();
    if (!state.isLightTheme) ctx.globalCompositeOperation = 'lighter';
    for (let i = arr.length - 1; i >= 0; i--) {
      const p = arr[i];
      const k = (nowMs - p.t0) / p.dur;
      if (k >= 1) {
        arr.splice(i, 1);
        continue;
      }
      let x;
      let yy;
      let alpha;
      let size = p.size;
      if (k < 0) {
        x = p.sx + Math.sin(nowMs * 0.02 + p.sy) * 0.35;
        yy = p.sy;
        alpha = 0.95;
      } else {
        const e = k < 0.5 ? 4 * k * k * k : 1 - Math.pow(-2 * k + 2, 3) / 2;
        const u = 1 - e;
        const tx = tg.x + p.ox;
        const ty = tg.y + p.oy;
        x = u * u * p.sx + 2 * u * e * p.c1x + e * e * tx;
        yy = u * u * p.sy + 2 * u * e * p.c1y + e * e * ty;
        alpha = k > 0.8 ? (1 - k) / 0.2 : 1;
        size = p.size * (1 + Math.sin(k * Math.PI) * 0.9);
      }
      ctx.globalAlpha = alpha;
      ctx.fillStyle = p.color;
      ctx.beginPath();
      ctx.arc(x, yy, size, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.restore();
  }

  /* =====================================================================
     6. DOM BUBBLES, HUD & CLEAN SYSTEM POPOVERS
     ===================================================================== */
  function previewMarkup(kind, colorHex) {
    if (kind === 'window') {
      return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-bars"><span class="pv-dot"></span><span class="pv-dot"></span><span class="pv-dot"></span></div>
        <div class="pv-line w90" style="background:linear-gradient(90deg, ${colorHex}88, rgba(255,255,255,0.16))"></div>
        <div class="pv-line w68"></div><div class="pv-line w52"></div></div>`;
    }
    if (kind === 'search') {
      return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-row"><span class="pv-thumb"></span><div style="flex:1;display:flex;flex-direction:column;gap:4px;"><div class="pv-line w90"></div><div class="pv-line w68"></div></div></div>
        <div class="pv-line w90" style="opacity:0.55"></div></div>`;
    }
    if (kind === 'graph') {
      return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-graph"><svg class="pv-spark" viewBox="0 0 60 22" fill="none"><path d="M2 16L13 11L21 15L32 7L42 13L58 6" stroke="${colorHex}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" opacity="0.9"/></svg>
        <span class="pv-play"><svg width="8" height="8" viewBox="0 0 24 24" fill="currentColor"><polygon points="7 4 20 12 7 20 7 4"/></svg></span></div></div>`;
    }
    if (kind === 'list') {
      return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-row"><span class="pv-dot" style="width:5px;height:5px;background:${colorHex}"></span><div class="pv-line w90"></div></div>
        <div class="pv-row"><span class="pv-dot" style="width:5px;height:5px;background:${colorHex}aa"></span><div class="pv-line w68"></div></div></div>`;
    }
    return '';
  }

  function rebuildBubbleNodes() {
    bubblesLayer.innerHTML = '';
    bubbleEls.clear();
    currentRoom().bubbles.forEach((b) => {
      const el = document.createElement('div');
      el.className = 'bubble-node' + (b.popped ? ' popped' : '');
      el.setAttribute('role', 'button');
      el.setAttribute('tabindex', '0');
      el.dataset.id = b.id;
      el.style.setProperty('--node-accent', b.colorHex);
      const todos = b.todos || [];
      const doneCount = todos.filter((x) => x.done).length;
      el.innerHTML = `
        ${b.isEmpty ? '' : `<button type="button" class="bubble-pop-btn" title="Chiudi attività" aria-label="Chiudi ${escapeHtml(b.title)}">
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>
        </button>`}
        <div class="bubble-inner">
          ${ICONS[b.icon] || ICONS.sparkles}
          <div class="bubble-title">${escapeHtml(b.title)}</div>
          <div class="bubble-status">
            ${b.isEmpty ? '' : `<span class="bubble-status-dot" style="background:${b.colorHex}"></span>`}
            <span>${escapeHtml(b.statusLabel)}</span>
          </div>
          ${b.isEmpty || !todos.length ? '' : `<span class="bubble-focus-chip">${usageRing(b.progress, 13, 2, b.colorHex)}${doneCount}/${todos.length}</span>`}
          ${b.isEmpty ? '' : `<p class="bubble-summary">${escapeHtml(b.summary || '')}</p>`}
          ${previewMarkup(b.preview, b.colorHex)}
        </div>`;

      const popBtn = el.querySelector('.bubble-pop-btn');
      if (popBtn) {
        popBtn.addEventListener('pointerdown', (e) => e.stopPropagation());
        popBtn.addEventListener('click', (e) => {
          e.stopPropagation();
          popBubble(b.id);
        });
      }

      el.addEventListener('pointerdown', (e) => {
        if (e.button !== 0) return;
        fpsGovernor.wake('pointerdown', performance.now());
        if (isOrderedMode()) return;
        if (state.detailTargetMix > 0.5) {
          if (state.detailBubbleId === b.id) {
            popHold.active = true;
            popHold.id = b.id;
            popHold.start = performance.now();
            popHold.charge = 0;
            el.setPointerCapture(e.pointerId);
          }
          return;
        }
        state.draggingId = b.id;
        state.dragStart = { x: e.clientX, y: e.clientY };
        state.dragMoved = false;
        const spring = state.dragOffsetsBySlot[b.slot];
        state.dragOffset = { x: spring.x, y: spring.y };
        el.setPointerCapture(e.pointerId);
      });
      el.addEventListener('pointermove', (e) => {
        if (state.draggingId !== b.id) return;
        const dx = e.clientX - state.dragStart.x;
        const dy = e.clientY - state.dragStart.y;
        if (Math.hypot(dx, dy) > 6) state.dragMoved = true;
        const spring = state.dragOffsetsBySlot[b.slot];
        const maxPull = 62;
        const dist = Math.hypot(dx, dy);
        const damp = dist > maxPull ? maxPull + (dist - maxPull) * 0.22 : dist;
        const f = dist > 0.001 ? damp / dist : 0;
        spring.x = state.dragOffset.x + dx * f * 0.72;
        spring.y = state.dragOffset.y + dy * f * 0.72;
        spring.vx = 0;
        spring.vy = 0;
      });
      el.addEventListener('pointerup', () => {
        if (popHold.active && popHold.id === b.id) {
          const wasCharging = popHold.charge > 0.06;
          popHold.active = false;
          if (!wasCharging) exitDetailMode();
          return;
        }
        if (state.draggingId === b.id) {
          const moved = state.dragMoved;
          state.draggingId = null;
          if (moved) return;
        }
        if (b.isEmpty) {
          omniInputEl.focus();
          showWhisper('Scrivi o dì cosa vuoi avviare…');
        } else if (state.detailBubbleId !== b.id) {
          enterDetailMode(b.id);
        } else if (isOrderedMode() && state.detailTargetMix > 0.5) {
          exitDetailMode();
        }
      });
      el.addEventListener('mouseenter', () => {
        state.hoveredBubbleId = b.id;
        fpsGovernor.wake('hover', performance.now());
      });
      el.addEventListener('mouseleave', () => {
        if (state.hoveredBubbleId === b.id) state.hoveredBubbleId = null;
      });
      el.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') {
          if (b.isEmpty) omniInputEl.focus();
          else enterDetailMode(b.id);
        }
      });

      bubblesLayer.appendChild(el);
      bubbleEls.set(b.id, el);
    });
  }

  /** The menu on the MinOS logo. */
  function renderRoomPopover(room) {
    // The HUD renders again on every change of state. Replacing a button between press and release
    // loses the click, so build the menu only when what it shows has changed.
    const key = JSON.stringify([
      room.id,
      isOrderedMode(),
      Object.values(state.rooms).map((r) => [r.id, r.name, r.meta]),
    ]);
    if (roomPopover.dataset.key === key) return;
    roomPopover.dataset.key = key;
    roomPopover.innerHTML = '';
    Object.values(state.rooms).forEach((r) => {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'room-option' + (r.id === room.id ? ' active' : '');
      btn.innerHTML = `<span>${escapeHtml(r.name)}</span><span class="room-option-meta">${escapeHtml(r.meta)}</span>`;
      btn.onclick = () => {
        switchRoom(r.id);
        roomPopover.classList.remove('open');
      };
      roomPopover.appendChild(btn);
    });
    const div = document.createElement('div');
    div.className = 'popover-divider';
    roomPopover.appendChild(div);

    const modeBtn = document.createElement('button');
    modeBtn.type = 'button';
    modeBtn.className = 'room-option';
    modeBtn.innerHTML = isOrderedMode()
      ? `<span>Passa a vista organica</span><span class="room-option-meta">Fluida</span>`
      : `<span>Vista squadrata e ordinata</span><span class="room-option-meta">Riquadri</span>`;
    modeBtn.onclick = (e) => {
      e.stopPropagation();
      roomPopover.classList.remove('open');
      desktopSurfaces?.setAppearanceMode(isOrderedMode() ? 'organic' : 'ordered');
    };
    roomPopover.appendChild(modeBtn);

    const browserBtn = document.createElement('button');
    browserBtn.type = 'button';
    browserBtn.className = 'room-option';
    browserBtn.innerHTML = `<span>Firefox</span><span class="room-option-meta">Browser</span>`;
    browserBtn.onclick = (e) => {
      e.stopPropagation();
      roomPopover.classList.remove('open');
      launchNativeAppInActiveActivity('firefox', null, 'split_detail');
    };
    roomPopover.appendChild(browserBtn);

    const filesBtn = document.createElement('button');
    filesBtn.type = 'button';
    filesBtn.className = 'room-option';
    filesBtn.innerHTML = `<span>File (COSMIC Files)</span><span class="room-option-meta">Wayland</span>`;
    filesBtn.onclick = (e) => {
      e.stopPropagation();
      roomPopover.classList.remove('open');
      launchNativeAppInActiveActivity('cosmic-files', null, 'split_detail');
    };
    roomPopover.appendChild(filesBtn);

    const termBtn = document.createElement('button');
    termBtn.type = 'button';
    termBtn.className = 'room-option';
    termBtn.innerHTML = `<span>Terminale</span><span class="room-option-meta">Wayland</span>`;
    termBtn.onclick = (e) => {
      e.stopPropagation();
      roomPopover.classList.remove('open');
      launchNativeAppInActiveActivity('cosmic-term', null, 'split_detail');
    };
    roomPopover.appendChild(termBtn);

    const settingsBtn = document.createElement('button');
    settingsBtn.type = 'button';
    settingsBtn.className = 'room-option';
    settingsBtn.innerHTML = `<span>Impostazioni…</span><span class="room-option-meta">⌘,</span>`;
    settingsBtn.onclick = (e) => {
      e.stopPropagation();
      roomPopover.classList.remove('open');
      desktopSurfaces?.openSettings('appearance');
    };
    roomPopover.appendChild(settingsBtn);

    const powerDiv = document.createElement('div');
    powerDiv.className = 'popover-divider';
    roomPopover.appendChild(powerDiv);

    for (const [act, label, meta] of [
      ['logout', 'Esci dalla sessione', 'Logout'],
      ['suspend', 'Sospendi', 'Sleep'],
      ['reboot', 'Riavvia', 'Reboot'],
      ['poweroff', 'Spegni', 'Power'],
    ]) {
      const pbtn = document.createElement('button');
      pbtn.type = 'button';
      pbtn.className = 'room-option';
      pbtn.innerHTML = `<span>${label}</span><span class="room-option-meta">${meta}</span>`;
      pbtn.onclick = (e) => {
        e.stopPropagation();
        roomPopover.classList.remove('open');
        if (act === 'logout') state.loggingOut = true;
        rpc
          .call('minosd.system.power', { action: act })
          .then(() => showToast(`${label} avviato`))
          .catch((err) => {
            state.loggingOut = false;
            showToast(`Errore: ${err?.message || err}`);
          });
      };
      roomPopover.appendChild(pbtn);
    }
  }

  function renderHud() {
    const room = currentRoom();
    document.getElementById('live-title').textContent = room.liveTitle;
    document.getElementById('live-sub').textContent = room.liveSub;
    document.getElementById('callout-text').innerHTML = room.callout.replace('\n', '<br />');
    document.getElementById('crumb-room').textContent = room.name;

    const inspCard = document.getElementById('inspiration-card');
    inspCard.classList.toggle('launched', room.inspiration.launched);
    document.getElementById('insp-title').textContent = room.inspiration.title;
    document.getElementById('insp-body').textContent = room.inspiration.body;
    document.getElementById('insp-btn-text').textContent = room.inspiration.launched
      ? 'In corso in background ✓'
      : room.inspiration.btn;

    renderRoomPopover(room);

    // Sediment whisper (only visible if archived/overflow bubbles exist)
    const sedBtn = document.getElementById('sediment-btn');
    const sedPop = document.getElementById('sediment-popover');
    if (state.sedimentBubbles.length > 0) {
      sedBtn.hidden = false;
      document.getElementById('sediment-label').textContent = `In archivio · ${state.sedimentBubbles.length}`;
      sedPop.innerHTML = state.sedimentBubbles
        .map(
          (sb) =>
            `<button type="button" class="room-option" data-unarchive="${escapeHtml(sb.bubble_id)}">
              <span>${escapeHtml(sb.title)}</span><span class="room-option-meta">Richiama</span>
            </button>`
        )
        .join('');
    } else {
      sedBtn.hidden = true;
      sedPop.classList.remove('open');
    }

    // Flow log popover
    document.getElementById('log-feed').innerHTML = state.log
      .slice(-20)
      .map((e) => `<div class="log-entry ${e.role}"><span class="log-time">${e.time}</span>${escapeHtml(e.text)}</div>`)
      .join('');
  }

  async function refreshSystemStatus() {
    try {
      const sys = await rpc.call('minosd.system.status', {});
      desktopStore.systemStatus = sys;
      if (sys?.network) {
        state.connectivity.available = Boolean(sys.network.available);
        state.connectivity.wifi = Boolean(sys.network.wifi_enabled);
        state.connectivity.connected = Boolean(sys.network.connected);
        state.connectivity.connection = sys.network.connection || null;
        state.connectivity.airplane = Boolean(sys.network.airplane);
        state.connectivity.wifiNetworks = Array.isArray(sys.network.wifi_networks) ? sys.network.wifi_networks : [];
      }
      if (sys?.bluetooth) {
        state.connectivity.bluetoothAvailable = Boolean(sys.bluetooth.available);
        state.connectivity.bluetooth = Boolean(sys.bluetooth.powered);
        state.connectivity.connectedBtDevices = Array.isArray(sys.bluetooth.connected_devices)
          ? sys.bluetooth.connected_devices
          : [];
      }
      if (sys?.audio) {
        state.sound.available = Boolean(sys.audio.available);
        if (typeof sys.audio.volume_pct === 'number') state.sound.volume = sys.audio.volume_pct;
        state.sound.muted = Boolean(sys.audio.muted);
        state.sound.sinks = Array.isArray(sys.audio.sinks) ? sys.audio.sinks : [];
      }
      if (networkPopover?.classList.contains('open')) renderNetworkPopover();
      if (audioPopover?.classList.contains('open')) renderAudioPopover();
    } catch {
      // Daemon offline or system probe unavailable
    }
  }

  async function refreshDesktopCatalogs() {
    try {
      const appRes = await rpc.call('minosd.app.list', {});
      if (Array.isArray(appRes?.apps)) {
        desktopStore.installedApps = appRes.apps;
      }
    } catch {}
    try {
      const usbRes = await rpc.call('minosd.usb.list', {});
      if (Array.isArray(usbRes?.volumes)) {
        desktopStore.volumes = usbRes.volumes.map((v) => ({
          id: v.volume_id,
          label: v.label,
          mountPoint: v.mount_point,
          device: v.device,
          fsType: v.fs_type,
          totalBytes: v.total_bytes,
          freeBytes: v.free_bytes,
          mounted: true,
          fileNames: Array.isArray(v.file_names) ? v.file_names : [],
        }));
        desktopSurfaces?.renderUsbPill();
      }
    } catch {}
    try {
      const hRes = await rpc.call('minosd.harness.list', {});
      if (Array.isArray(hRes?.harnesses)) {
        desktopStore.harnesses = hRes.harnesses;
        if (hRes.default_harness) desktopStore.defaultHarness = hRes.default_harness;
      }
    } catch {}
  }

  function renderNetworkPopover() {
    if (!networkPopover) return;
    const c = state.connectivity;
    const wifiBtn = document.getElementById('wifi-top-btn');
    if (wifiBtn) wifiBtn.classList.toggle('is-muted', c.available && (!c.connected && !c.wifi || c.airplane));

    const btNames = (c.connectedBtDevices || []).map((d) => d.name).filter(Boolean);
    const wifiSub = !c.available
      ? 'NetworkManager non rilevato'
      : c.airplane
        ? 'Disattivato (Modalità aereo)'
        : c.connected && c.connection
          ? `${c.connection} · Connesso`
          : c.wifi
            ? 'Attivo · Non connesso'
            : 'Disattivato';
    const btSub = !c.bluetoothAvailable
      ? 'Controller non rilevato'
      : c.bluetooth && !c.airplane
        ? btNames.length
          ? btNames.join(', ')
          : 'Attivo · Nessun dispositivo'
        : 'Disattivato';

    networkPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>Connessioni</span>
        <span>${!c.available ? '—' : c.airplane ? 'Modalità aereo' : c.connected ? 'Online' : 'Offline'}</span>
      </div>
      <div class="sys-row-list">
        <button type="button" class="sys-toggle-row ${c.wifi && !c.airplane ? 'is-on' : ''}" data-net="wifi">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><circle cx="12" cy="20" r="1" fill="currentColor"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Wi-Fi</div>
              <div class="sys-row-sub">${escapeHtml(wifiSub)}</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.wifi && !c.airplane ? 'Attivo' : 'Spento'}</span>
        </button>

        <button type="button" class="sys-toggle-row ${c.bluetooth && !c.airplane ? 'is-on' : ''}" data-net="bluetooth">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polyline points="6.5 6.5 17.5 17.5 12 23 12 1 17.5 6.5 6.5 17.5"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Bluetooth</div>
              <div class="sys-row-sub">${escapeHtml(btSub)}</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.bluetooth && !c.airplane ? (btNames.length ? `${btNames.length} attivi` : 'Attivo') : 'Spento'}</span>
        </button>

        <button type="button" class="sys-toggle-row ${c.airplane ? 'is-on' : ''}" data-net="airplane">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M17.8 19.2 16 11l3.5-3.5C21 6 21.5 4 21 3c-1-.5-3 0-4.5 1.5L13 8 4.8 6.2c-.5-.1-.9.1-1.1.5l-.3.5c-.2.5-.1 1 .3 1.3L9 12l-2 3H4l-1 1 3 2 2 3 1-1v-3l3-2 3.5 5.3c.3.4.8.5 1.3.3l.5-.2c.4-.3.6-.7.5-1.2z"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Modalità aereo</div>
              <div class="sys-row-sub">Sospende tutte le radio</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.airplane ? 'Attiva' : 'Spenta'}</span>
        </button>
      </div>
      ${
        c.wifi && !c.airplane && c.wifiNetworks?.length
          ? `<div class="popover-divider"></div>
             <div class="sys-pop-label"><span>Reti Wi-Fi</span></div>
             <div class="sys-row-list">
               ${c.wifiNetworks
                 .slice(0, 5)
                 .map(
                   (n) => `
                 <button type="button" class="sys-toggle-row ${n.active ? 'is-on' : ''}" data-wifi-ssid="${escapeHtml(n.ssid)}">
                   <div>
                     <div class="sys-row-title">${escapeHtml(n.ssid)}</div>
                     <div class="sys-row-sub">${escapeHtml(n.security || 'Aperta')} · ${n.signal}%</div>
                   </div>
                   <span class="sys-pill-state">${n.active ? 'Connesso' : 'Connetti'}</span>
                 </button>`
                 )
                 .join('')}
             </div>`
          : ''
      }
    `;

    networkPopover.querySelectorAll('[data-net]').forEach((el) => {
      el.onclick = async () => {
        const k = el.dataset.net;
        const action = k === 'wifi' ? 'wifi_toggle' : k === 'bluetooth' ? 'bluetooth_toggle' : 'airplane_toggle';
        try {
          const res = await rpc.call('minosd.system.network', { action });
          if (res?.network) {
            c.wifi = Boolean(res.network.wifi_enabled);
            c.connected = Boolean(res.network.connected);
            c.connection = res.network.connection || null;
            c.airplane = Boolean(res.network.airplane);
            c.wifiNetworks = Array.isArray(res.network.wifi_networks) ? res.network.wifi_networks : [];
          }
          if (res?.bluetooth) {
            c.bluetooth = Boolean(res.bluetooth.powered);
            c.connectedBtDevices = Array.isArray(res.bluetooth.connected_devices) ? res.bluetooth.connected_devices : [];
          }
          renderNetworkPopover();
        } catch (err) {
          showToast(`Errore rete: ${err?.message || err}`);
        }
      };
    });

    networkPopover.querySelectorAll('[data-wifi-ssid]').forEach((el) => {
      el.onclick = async () => {
        const ssid = el.dataset.wifiSsid;
        try {
          await rpc.call('minosd.system.network', { action: 'wifi_connect', ssid });
          showToast(`Connesso a ${ssid}`);
          refreshSystemStatus();
        } catch (err) {
          showToast(`Connessione a ${ssid} fallita: ${err?.message || err}`);
        }
      };
    });
  }

  let uxpState = {
    loaded: false,
    refreshing: false,
    daemonOffline: false,
    busyNote: '',
    announcedIds: new Set(),
    data: {
      connected: false,
      device_name: 'MinOS',
      device_id: '',
      fabric_id: '',
      auto_clip: false,
      auto_notif: false,
      ai_master_enabled: true,
      pairing_active: false,
      pairing_candidates: [],
      active_join: null,
      pending_enrols: [],
      pending_consents: [],
      consents: [],
      peers: [],
      active_leases: [],
      hardware_trust: null,
      needs_update: false,
      pair_again: [],
    },
  };

  function updateDevicesPip() {
    const pip = document.getElementById('devices-pip');
    if (!pip) return;
    const d = uxpState.data;
    const attention =
      (d.pending_consents?.length || 0) +
      (d.pending_enrols?.length || 0) +
      (d.active_join?.needs_confirmation ? 1 : 0) +
      (d.needs_update ? 1 : 0) +
      (d.pair_again?.length ? 1 : 0);
    const activeBubbles = (state.snapshot?.bubbles || []).filter(
      (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
    );
    const leasesCount = Math.max(d.active_leases?.length || 0, activeBubbles.length);
    pip.hidden = attention === 0 && leasesCount === 0 && !d.pairing_active;
    pip.classList.toggle('attention', attention > 0 || d.pairing_active);
  }

  async function refreshUxpStatus() {
    if (uxpState.refreshing) return;
    uxpState.refreshing = true;
    try {
      const snap = await rpc.call('minosd.uxp.status', {});
      if (snap && typeof snap === 'object') {
        uxpState.data = { ...uxpState.data, ...snap };
        uxpState.loaded = true;
        for (const req of uxpState.data.pending_consents || []) {
          const key = `consent:${req.id}:${req.created_at || 0}`;
          if (!uxpState.announcedIds.has(key)) {
            uxpState.announcedIds.add(key);
            showToast(`${req.peer_label} richiede: ${req.service_label}`);
          }
        }
        for (const enr of uxpState.data.pending_enrols || []) {
          const key = `enrol:${enr.id}`;
          if (!uxpState.announcedIds.has(key)) {
            uxpState.announcedIds.add(key);
            showToast(`Richiesta pairing UXP da ${enr.device_name} (codice ${enr.sas})`);
          }
        }
      }
      uxpState.daemonOffline = false;
    } catch {
      // Nothing is known now: an old "connected" or "Secure Boot" must not stay on screen.
      uxpState.daemonOffline = true;
      uxpState.data = {
        ...uxpState.data,
        connected: false,
        pairing_active: false,
        pairing_candidates: [],
        active_join: null,
        pending_enrols: [],
        pending_consents: [],
        hardware_trust: null,
        needs_update: false,
        pair_again: [],
      };
    } finally {
      uxpState.refreshing = false;
      updateDevicesPip();
      if (devicesPopover?.classList.contains('open')) {
        renderDevicesPopover();
      }
    }
  }

  async function runUxpAction(params, noteWhileRunning = '', doneToast = '') {
    if (noteWhileRunning) {
      uxpState.busyNote = noteWhileRunning;
      renderDevicesPopover();
    }
    try {
      const res = await rpc.call('minosd.uxp.action', params);
      uxpState.busyNote = '';
      if (doneToast) showToast(doneToast);
      await refreshUxpStatus();
      return res;
    } catch (err) {
      uxpState.busyNote = '';
      showToast(`UXP: ${err?.message || err}`);
      await refreshUxpStatus();
      return null;
    }
  }

  setInterval(() => {
    const fast =
      devicesPopover?.classList.contains('open') ||
      uxpState.data.pairing_active ||
      (uxpState.data.pending_consents?.length || 0) > 0 ||
      (uxpState.data.pending_enrols?.length || 0) > 0;
    if (fast || Date.now() % 2 === 0) {
      refreshUxpStatus();
    }
  }, 1800);
  setTimeout(() => refreshUxpStatus(), 450);

  function renderDevicesPopover() {
    if (!devicesPopover) return;
    const d = uxpState.data;
    const activeBubbles = (state.snapshot?.bubbles || []).filter(
      (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
    );
    updateDevicesPip();

    const onlinePeers = (d.peers || []).filter((p) => p.online).length;
    const statusRight = uxpState.daemonOffline
      ? 'minosd offline'
      : d.connected
      ? onlinePeers > 0
        ? `${onlinePeers} online`
        : 'UXP attivo'
      : 'Agente offline';

    const pairAgain = (d.pair_again || []).join(', ');
    const noticeHtml = [
      d.needs_update ? 'Aggiorna MinOS: i tuoi dispositivi richiedono una versione più recente di UXP.' : '',
      pairAgain
        ? `Associa di nuovo i tuoi dispositivi: ${pairAgain}. Questa versione di UXP usa un nuovo formato.`
        : '',
    ]
      .filter(Boolean)
      .map(
        (text) =>
          `<div style="font-size:12px;padding:9px 10px;border-radius:12px;background:rgba(251,191,36,0.12);border:1px solid rgba(251,191,36,0.38);">${escapeHtml(text)}</div>`
      )
      .join('');

    const pendingConsentsHtml = (d.pending_consents || [])
      .map(
        (c) => `
        <div style="padding:9px 10px;border-radius:12px;background:rgba(251,191,36,0.12);border:1px solid rgba(251,191,36,0.38);display:flex;flex-direction:column;gap:6px;">
          <div style="font-size:12px;font-weight:580;color:var(--text-primary);">
            ${escapeHtml(c.peer_label)} chiede: ${escapeHtml(c.service_label)}
          </div>
          ${
            c.reason
              ? `<div style="font-size:11px;color:var(--text-secondary);">“${escapeHtml(c.reason)}”</div>`
              : ''
          }
          <div style="display:flex;gap:6px;">
            <button type="button" class="sys-chip active" data-uxp-consent-allow="${escapeHtml(c.id)}" style="flex:1;text-align:center;font-weight:600;">Consenti</button>
            <button type="button" class="sys-chip" data-uxp-consent-deny="${escapeHtml(c.id)}" style="flex:1;text-align:center;">Rifiuta</button>
          </div>
        </div>`
      )
      .join('');

    const pendingEnrolsHtml = (d.pending_enrols || [])
      .map(
        (e) => `
        <div style="padding:9px 10px;border-radius:12px;background:rgba(46,242,184,0.12);border:1px solid rgba(46,242,184,0.36);display:flex;flex-direction:column;gap:6px;">
          <div style="font-size:12px;font-weight:580;">Associa ${escapeHtml(e.device_name)} · Codice ${escapeHtml(e.sas)}</div>
          <div style="display:flex;gap:6px;">
            <button type="button" class="sys-chip active" data-uxp-enrol-allow="${escapeHtml(e.id)}" style="flex:1;text-align:center;font-weight:600;">Approva</button>
            <button type="button" class="sys-chip" data-uxp-enrol-deny="${escapeHtml(e.id)}" style="flex:1;text-align:center;">Rifiuta</button>
          </div>
        </div>`
      )
      .join('');

    const activeJoinHtml = d.active_join
      ? `<div style="padding:9px 10px;border-radius:12px;background:rgba(99,208,223,0.14);border:1px solid rgba(99,208,223,0.38);display:flex;flex-direction:column;gap:6px;">
          <div style="font-size:12px;font-weight:600;">Verifica codice · ${escapeHtml(d.active_join.sas)}</div>
          ${
            d.active_join.needs_confirmation
              ? `<div style="display:flex;gap:6px;">
                  <button type="button" class="sys-chip active" data-uxp-sas-confirm="${escapeHtml(d.active_join.sas)}" style="flex:1;text-align:center;font-weight:600;">Stesso codice</button>
                  <button type="button" class="sys-chip" data-uxp-sas-cancel="1" style="flex:1;text-align:center;">Diverso</button>
                </div>`
              : `<div style="font-size:11px;color:var(--text-secondary);">In attesa di conferma sull’altro dispositivo…</div>`
          }
        </div>`
      : '';

    const candidatesHtml = d.pairing_active
      ? (d.pairing_candidates || []).length
        ? (d.pairing_candidates || [])
            .map(
              (cand) => `
              <div class="sys-device-row" style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:7px 9px;border-radius:11px;background:rgba(255,255,255,0.04);">
                <div>
                  <div class="sys-row-title" style="font-size:12px;">${escapeHtml(cand.device_name)}</div>
                  <div class="sys-row-sub" style="font-size:10.5px;color:var(--text-muted);">${escapeHtml(cand.medium === 'ble' ? 'Bluetooth' : 'Wi-Fi')}</div>
                </div>
                <button type="button" class="sys-chip active" data-uxp-pair-cand="${escapeHtml(cand.device_id)}" style="padding:4px 10px;">Associa</button>
              </div>`
            )
            .join('')
        : `<div style="font-size:11px;color:var(--text-secondary);padding:2px 2px;">Ricerca dispositivi vicini in modalità Pairing…</div>`
      : '';

    const peersHtml = (d.peers || []).length
      ? (d.peers || [])
          .map(
            (p) => `
          <div class="sys-device-row" style="display:flex;flex-direction:column;gap:6px;padding:8px 10px;border-radius:12px;background:rgba(255,255,255,0.04);border:1px solid var(--border-subtle);">
            <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
              <div>
                <div class="sys-row-title" style="font-size:12.5px;font-weight:560;">${escapeHtml(p.alias)}</div>
                <div class="sys-row-sub" style="font-size:10.5px;color:${p.online ? '#7dfce0' : 'var(--text-muted)'};">
                  ${p.online ? `Online${p.rtt_ms != null ? ` · ${p.rtt_ms} ms` : ''}` : 'Offline'}
                </div>
              </div>
              <div style="display:flex;gap:4px;">
                <button type="button" class="sys-chip" data-uxp-req-screen="${escapeHtml(p.device_id)}" title="Richiedi accesso schermo" style="padding:4px 7px;font-size:10.5px;">Schermo</button>
                <button type="button" class="sys-chip" data-uxp-handoff="${escapeHtml(p.alias)}" title="Invia link o attività" style="padding:4px 7px;font-size:10.5px;">Handoff</button>
              </div>
            </div>
          </div>`
          )
          .join('')
      : `<div style="font-size:11.5px;color:var(--text-secondary);">Nessun altro dispositivo associato. Premi <b>Associa</b> per collegare Mac, telefono o tablet.</div>`;

    const grantsHtml = (d.consents || []).length
      ? `
        <div class="sys-pop-label" style="margin-top:2px;">
          <span>Permessi remoti concessi</span>
          <span>${d.consents.length}</span>
        </div>
        <div class="sys-row-list">
          ${d.consents
            .slice(0, 5)
            .map(
              (g) => `
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:11.5px;padding:6px 9px;border-radius:9px;background:rgba(255,255,255,0.04);">
              <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(g.peer_label)} · ${escapeHtml(g.service_label)}</span>
              <button type="button" class="sys-chip" data-uxp-revoke-consent="${escapeHtml(g.id)}" style="flex-shrink:0;padding:2px 8px;font-size:10.5px;">Revoca</button>
            </div>`
            )
            .join('')}
        </div>`
      : '';

    const formatLeaseLabel = (l) => {
      const raw = String(l.principal || 'agent').trim();
      const tools = Array.isArray(l.allowed_tools) && l.allowed_tools.length
        ? (l.allowed_tools.length === 1 && l.allowed_tools[0] === '*' ? 'tutti i tool' : l.allowed_tools.slice(0, 2).join(', '))
        : 'MCP';
      if (raw.startsWith('minos-bubble:')) {
        const parts = raw.slice('minos-bubble:'.length).split(':');
        const ws = parts[0] || 'bubble';
        const harness = parts[1] ? ` · ${parts[1]}` : '';
        return `${ws}${harness} · ${tools}`;
      }
      return `${raw} · ${tools}`;
    };
    const leases = d.active_leases || [];
    const leasesHtml = leases.length
      ? leases
          .slice(0, 4)
          .map(
            (l) => `
          <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:11.5px;padding:6px 9px;border-radius:9px;background:rgba(255,255,255,0.04);">
            <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(formatLeaseLabel(l))}</span>
            <button type="button" class="sys-chip" data-uxp-revoke-lease="${escapeHtml(l.lease_id)}" style="flex-shrink:0;padding:2px 8px;font-size:10.5px;">Revoca</button>
          </div>`
          )
          .join('')
      : activeBubbles.length
        ? activeBubbles
            .slice(0, 3)
            .map(
              (b) =>
                `<div style="display:flex;justify-content:space-between;align-items:center;font-size:11.5px;padding:6px 9px;border-radius:9px;background:rgba(255,255,255,0.04);">
                  <span>${escapeHtml(b.title)}</span>
                  <span style="color:var(--text-muted);font-size:10.5px;">Attivo</span>
                </div>`
            )
            .join('')
        : '<div style="font-size:11.5px;color:var(--text-secondary);">Nessun lease AI attivo.</div>';

    devicesPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>UXP · ${escapeHtml(d.device_name || 'MinOS')}</span>
        <span style="color:${d.connected ? '#7dfce0' : 'var(--text-muted)'};">${escapeHtml(statusRight)}</span>
      </div>

      ${
        uxpState.busyNote
          ? `<div style="font-size:11.5px;padding:7px 9px;border-radius:10px;background:rgba(99,208,223,0.14);color:var(--text-primary);">${escapeHtml(uxpState.busyNote)}</div>`
          : ''
      }
      ${noticeHtml}
      ${pendingConsentsHtml}
      ${activeJoinHtml}
      ${pendingEnrolsHtml}

      <div style="display:flex;gap:6px;">
        <button type="button" class="sys-chip ${d.pairing_active ? 'active' : ''}" id="uxp-pair-toggle-btn" style="flex:1;text-align:center;font-weight:560;">
          ${d.pairing_active ? 'Chiudi Pairing' : '+ Associa dispositivo'}
        </button>
        <button type="button" class="sys-chip" id="uxp-invite-btn" title="Copia link uxp-enrol negli appunti" style="padding:7px 10px;">
          Link invito
        </button>
      </div>
      ${candidatesHtml}

      <div class="sys-pop-label" style="margin-top:2px;">
        <span>Dispositivi UXP</span>
        <span>${(d.peers || []).length}</span>
      </div>
      <div class="sys-row-list">
        ${peersHtml}
      </div>

      <div class="sys-chip-grid" style="margin-top:2px;">
        <button type="button" class="sys-chip ${d.auto_clip ? 'active' : ''}" id="uxp-clip-toggle">
          Appunti: ${d.auto_clip ? 'On' : 'Off'}
        </button>
        <button type="button" class="sys-chip ${d.auto_notif ? 'active' : ''}" id="uxp-notif-toggle">
          Notifiche: ${d.auto_notif ? 'On' : 'Off'}
        </button>
        <button type="button" class="sys-chip" id="uxp-open-shared">
          Cartella UXP
        </button>
        <button type="button" class="sys-chip" id="uxp-open-home">
          Home Sync
        </button>
      </div>

      ${grantsHtml}

      <div class="sys-pop-label" style="margin-top:2px;">
        <span>Accessi AI &amp; Trust</span>
        <button type="button" class="sys-chip ${d.ai_master_enabled && !uxpState.daemonOffline ? 'active' : ''}" id="uxp-ai-master-btn" style="padding:2px 8px;font-size:10px;"${uxpState.daemonOffline ? ' disabled' : ''}>
          AI ${uxpState.daemonOffline ? 'non verificabile' : d.ai_master_enabled ? 'Abilitata' : 'Sospesa'}
        </button>
      </div>
      ${leasesHtml}
      ${
        d.hardware_trust
          ? `<div style="font-size:10.5px;color:var(--text-muted);text-align:center;">${escapeHtml(d.hardware_trust)}</div>`
          : ''
      }
      <button type="button" class="btn btn-pop" id="panic-revoke-btn" style="justify-content:center;width:100%;">
        Panic Revoke (revoca tutti i lease AI)
      </button>
    `;

    devicesPopover.querySelector('#uxp-pair-toggle-btn')?.addEventListener('click', () => {
      if (d.pairing_active) {
        runUxpAction({ action: 'pairing_stop' }, '', 'Modalità Pairing chiusa');
      } else {
        runUxpAction(
          { action: 'pairing_start', device_name: d.device_name || 'MinOS' },
          'Apertura Pairing Mode…',
          'Modalità Pairing aperta per 2 minuti'
        );
      }
    });

    devicesPopover.querySelector('#uxp-invite-btn')?.addEventListener('click', () => {
      runUxpAction({ action: 'invite' }, 'Generazione invito…').then((res) => {
        if (!res) return;
        if (res.copied) {
          showToast('Link uxp-enrol copiato negli appunti');
        } else {
          uxpState.busyNote = `Copia non riuscita. Link: ${res.uri}`;
          renderDevicesPopover();
        }
      });
    });

    devicesPopover.querySelector('#uxp-clip-toggle')?.addEventListener('click', () => {
      runUxpAction(
        { action: 'set_auto_sync', clipboard: !d.auto_clip, notifications: Boolean(d.auto_notif) },
        '',
        !d.auto_clip ? 'Sync appunti attivato' : 'Sync appunti disattivato'
      );
    });

    devicesPopover.querySelector('#uxp-notif-toggle')?.addEventListener('click', () => {
      runUxpAction(
        { action: 'set_auto_sync', clipboard: Boolean(d.auto_clip), notifications: !d.auto_notif },
        '',
        !d.auto_notif ? 'Notifiche condivise attivate' : 'Notifiche condivise disattivate'
      );
    });

    devicesPopover.querySelector('#uxp-open-shared')?.addEventListener('click', () => {
      devicesPopover.classList.remove('open');
      runUxpAction({ action: 'open_folder', folder: 'shared' }, '', 'Aperta ~/UXP-Shared');
    });

    devicesPopover.querySelector('#uxp-open-home')?.addEventListener('click', () => {
      devicesPopover.classList.remove('open');
      runUxpAction({ action: 'open_folder', folder: 'home' }, '', 'Aperta /uxp/home');
    });

    devicesPopover.querySelector('#uxp-ai-master-btn')?.addEventListener('click', () => {
      runUxpAction(
        { action: 'set_ai_master', enabled: !d.ai_master_enabled },
        '',
        !d.ai_master_enabled ? 'Accesso AI riattivato' : 'Accesso AI sospeso'
      );
    });

    devicesPopover.querySelectorAll('[data-uxp-pair-cand]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'pair_peer', device_id: el.dataset.uxpPairCand },
          'Connessione al dispositivo — verifica il codice a 6 cifre…'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-sas-confirm]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'quick_start_confirm', sas: el.dataset.uxpSasConfirm },
          'Codice confermato — in attesa dell’altro dispositivo…'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-sas-cancel]').forEach((el) => {
      el.onclick = () => runUxpAction({ action: 'quick_start_cancel' }, '', 'Pairing annullato');
    });

    devicesPopover.querySelectorAll('[data-uxp-enrol-allow]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'approve_enrol', id: el.dataset.uxpEnrolAllow },
          'Approvazione in corso — conferma nella finestra di dialogo se richiesto…',
          'Dispositivo associato'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-enrol-deny]').forEach((el) => {
      el.onclick = () =>
        runUxpAction({ action: 'reject_enrol', id: el.dataset.uxpEnrolDeny }, '', 'Richiesta rifiutata');
    });

    devicesPopover.querySelectorAll('[data-uxp-consent-allow]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'consent_approve', id: el.dataset.uxpConsentAllow },
          'Conferma permesso — conferma nella finestra di dialogo se richiesto…',
          'Accesso consentito'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-consent-deny]').forEach((el) => {
      el.onclick = () =>
        runUxpAction({ action: 'consent_deny', id: el.dataset.uxpConsentDeny }, '', 'Accesso rifiutato');
    });

    devicesPopover.querySelectorAll('[data-uxp-revoke-consent]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'consent_revoke', id: el.dataset.uxpRevokeConsent },
          '',
          'Permesso remoto revocato'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-req-screen]').forEach((el) => {
      el.onclick = () =>
        runUxpAction(
          { action: 'request_consent', peer: el.dataset.uxpReqScreen, service: 'screen' },
          'In attesa di approvazione sull’altro dispositivo…',
          'Accesso schermo approvato'
        );
    });

    devicesPopover.querySelectorAll('[data-uxp-handoff]').forEach((el) => {
      el.onclick = () => {
        const peer = el.dataset.uxpHandoff;
        const b = getBubble(state.detailBubbleId) || currentRoom().bubbles?.[0];
        // A workspace path means nothing on the other device; the activity's title does.
        if (!b?.title) {
          showToast('Nessuna attività da inviare');
          return;
        }
        runUxpAction(
          { action: 'plumb_send', peer, kind: 'text', target: b.title },
          '',
          `Handoff inviato a ${peer}`
        );
      };
    });

    devicesPopover.querySelectorAll('[data-uxp-revoke-lease]').forEach((el) => {
      el.onclick = () =>
        runUxpAction({ action: 'revoke_lease', lease_id: el.dataset.uxpRevokeLease }, '', 'Lease revocato');
    });

    const btn = devicesPopover.querySelector('#panic-revoke-btn');
    if (btn) {
      btn.onclick = () => {
        runUxpAction({ action: 'panic_revoke' }, '', 'Tutti i lease AI sono stati revocati');
      };
    }
  }

  function renderAudioPopover() {
    if (!audioPopover) return;
    const s = state.sound;
    const audioBtn = document.getElementById('audio-top-btn');
    if (audioBtn) audioBtn.classList.toggle('is-muted', s.muted || s.volume === 0);

    audioPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>Audio (PipeWire)</span>
        <button type="button" class="btn" id="audio-mute-btn" style="padding:2px 8px;font-size:11px;">${s.muted ? 'Muto' : `${s.volume}%`}</button>
      </div>
      <input type="range" min="0" max="100" value="${s.muted ? 0 : s.volume}" class="sys-slider" id="audio-vol-slider" aria-label="Volume" />
      <div class="sys-row-list" style="margin-top:4px;">
        ${
          s.sinks?.length
            ? s.sinks
                .map(
                  (sink) => `
                <button type="button" class="sys-toggle-row ${sink.is_default ? 'is-on' : ''}" data-sink-id="${sink.id}">
                  <div class="sys-row-main">
                    <span class="sys-row-icon">
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg>
                    </span>
                    <div>
                      <div class="sys-row-title">${escapeHtml(sink.name)}</div>
                      <div class="sys-row-sub">Uscita PipeWire #${sink.id}</div>
                    </div>
                  </div>
                  <span class="sys-pill-state">${sink.is_default ? 'In uso' : ''}</span>
                </button>`
                )
                .join('')
            : `<div style="font-size:12px;color:var(--text-secondary);padding:4px 2px;">${
                s.available ? 'Uscita audio predefinita attiva' : 'PipeWire non rilevato in questo ambiente'
              }</div>`
        }
      </div>
    `;

    const muteBtn = audioPopover.querySelector('#audio-mute-btn');
    if (muteBtn) {
      muteBtn.onclick = async () => {
        try {
          const res = await rpc.call('minosd.system.audio', { action: 'toggle_mute' });
          if (res?.audio) {
            s.volume = res.audio.volume_pct ?? s.volume;
            s.muted = Boolean(res.audio.muted);
          } else {
            s.muted = !s.muted;
          }
          renderAudioPopover();
        } catch (err) {
          showToast(`Errore audio: ${err?.message || err}`);
        }
      };
    }

    const slider = audioPopover.querySelector('#audio-vol-slider');
    if (slider) {
      slider.oninput = () => {
        s.volume = Number(slider.value);
        s.muted = s.volume === 0;
        if (muteBtn) muteBtn.textContent = s.muted ? 'Muto' : `${s.volume}%`;
        if (audioBtn) audioBtn.classList.toggle('is-muted', s.muted);
      };
      slider.onchange = () => {
        rpc.call('minosd.system.audio', { action: 'set_volume', volume_pct: Number(slider.value) }).catch(() => {});
      };
    }

    audioPopover.querySelectorAll('[data-sink-id]').forEach((el) => {
      el.onclick = async () => {
        const sinkId = Number(el.dataset.sinkId);
        try {
          const res = await rpc.call('minosd.system.audio', { action: 'set_sink', sink_id: sinkId });
          if (res?.audio?.sinks) s.sinks = res.audio.sinks;
          renderAudioPopover();
        } catch (err) {
          showToast(`Errore uscita audio: ${err?.message || err}`);
        }
      };
    });
  }

  async function applyUiAdaptation(patch, reason) {
    try {
      await rpc.call('minosd.ui.adapt', { patch, reason });
      showToast('Aspetto aggiornato', () => rpc.call('minosd.ui.rollback', {}));
    } catch (err) {
      showToast(`Bloccato dai Guardrail: ${err.message}`);
    }
  }

  async function resetOriginalOrganicUi() {
    await rpc.call('minosd.ui.reset', { reason: 'Ripristino predefiniti COSMIC' }).catch(() => {});
    applyCosmicThemeToDom({
      is_dark: true,
      is_frosted: true,
      accent_hex: '#63D0DF',
      on_accent_hex: '#111317',
      bg_color_hex: '#1B1B1F',
      primary_container_hex: '#242429',
      secondary_container_hex: '#2E2E34',
      bg_component_hex: '#33333B',
      roundness: 'round',
      glass_blur_px: 20,
      surface_alpha: 0.80,
    });
    state.shaderPresetIdx = 0;
    state.topology = 'orbital-cluster';
    rebuildBubbleNodes();
    showToast('Stile COSMIC predefinito ripristinato');
  }

  function renderGlobalApprovals() {
    const slot = document.getElementById('global-approval-slot');
    if (!slot) return;
    const pending = (state.snapshot?.approvals || []).filter((a) => a.status === 'pending');
    if (pending.length === 0 || state.detailTargetMix > 0.5) {
      slot.innerHTML = '';
      return;
    }
    if (pluginCtx.genUi?.renderApprovalBanner) {
      pluginCtx.genUi.renderApprovalBanner({
        container: slot,
        approvals: pending,
        rpc: rpcCallable,
      });
    }
  }

  /* =====================================================================
     7. RIGHT-SIDE FLOATING WHITEBOARD (Lenses, Cards, MCP Apps & Hood Latch)
     ===================================================================== */
  const TAB_META = {
    todo: { label: 'Task', eyebrow: 'Task · cose che sto seguendo per te' },
    emails: { label: 'Email', eyebrow: 'Vista aperta · messaggi unificati' },
    chart: { label: 'Grafico', eyebrow: 'Vista aperta · grafico generato' },
    pdf: { label: 'PDF', eyebrow: 'Vista aperta · modifica al volo' },
    terminal: { label: '>_ Shell', eyebrow: 'Hood Latch · terminale PTY nell’attività' },
    trace: { label: '◈ Trace', eyebrow: 'Hood Latch · traccia sessione & cambio harness' },
  };
  const GHOST_LABEL = {
    emails: '✉  Ultime email',
    chart: '↗  Fammi un grafico',
    pdf: '▤  Apri il PDF allegato',
  };

  function ensureTabs(b) {
    if (!b.openTabs) b.openTabs = ['todo'];
    if (!b.customTabs) b.customTabs = {};
    if (!b.mcpLenses) b.mcpLenses = {};
    if (!b.nativeApps) b.nativeApps = {};
    if (!b.boardOrder) b.boardOrder = {};
  }
  function tabAvailable(b, id) {
    if (id === 'todo' || id === 'terminal' || id === 'trace') return true;
    if (id.startsWith('native-')) return Boolean(b.nativeApps?.[id]);
    if (id.startsWith('custom-')) return Boolean(b.customTabs?.[id]);
    if (id.startsWith('mcp-')) return Boolean(b.mcpLenses?.[id]);
    return Boolean(b[id]);
  }
  function openTab(b, id) {
    ensureTabs(b);
    if (!tabAvailable(b, id)) id = 'todo';
    if (!b.openTabs.includes(id)) {
      b.openTabs.push(id);
      state.freshTab = id;
    }
    state.detailViewId = id;
    state.boardEnter = true;
    state.bridgePulse = 1;
  }
  function closeTab(b, id) {
    if (id === 'todo') return;
    teardownInteractiveLens();
    b.openTabs = b.openTabs.filter((t) => t !== id);
    if (b.customTabs?.[id]) delete b.customTabs[id];
    if (b.nativeApps?.[id]) {
      const sessId = b.nativeApps[id].session_id;
      delete b.nativeApps[id];
      desktopSurfaces?.setFullStage(false);
      rpc.call('minosd.app.close', { session_id: sessId }).catch(() => {});
    }
    if (b.mcpLenses?.[id]) {
      const lensId = b.mcpLenses[id].lens_id;
      delete b.mcpLenses[id];
      rpc.call('minosd.lens.close', { lens_id: lensId }).catch(() => {});
    }
    if (state.detailViewId === id) {
      state.detailViewId = b.openTabs[b.openTabs.length - 1] || 'todo';
      state.boardEnter = true;
    }
    renderGenerativePanel();
  }
  function tabLabel(b, id) {
    if (id.startsWith('native-')) return b.nativeApps?.[id]?.app_name || 'App';
    if (id.startsWith('custom-')) return b.customTabs[id]?.short || 'Vista';
    if (id.startsWith('mcp-')) return b.mcpLenses[id]?.title || 'App';
    return TAB_META[id]?.label || id;
  }

  function chartSvg(chart) {
    const { labels, seriesA, seriesB } = chart;
    const maxVal = Math.max(...seriesA.data, ...seriesB.data) * 1.15;
    const W = 560;
    const H = 190;
    const padL = 34;
    const padB = 22;
    const padT = 10;
    const padR = 12;
    const xAt = (i) => padL + (i / (labels.length - 1)) * (W - padL - padR);
    const yAt = (v) => padT + (1 - v / maxVal) * (H - padT - padB);
    const pathFor = (arr) => arr.map((v, i) => `${i === 0 ? 'M' : 'L'}${xAt(i).toFixed(1)},${yAt(v).toFixed(1)}`).join(' ');
    const areaFor = (arr) => `${pathFor(arr)} L${xAt(arr.length - 1).toFixed(1)},${H - padB} L${xAt(0).toFixed(1)},${H - padB} Z`;
    return `<svg class="chart-svg" viewBox="0 0 ${W} ${H}" style="height:200px">
      <defs>
        <linearGradient id="gradA" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="${seriesA.color}" stop-opacity="0.34"/>
          <stop offset="100%" stop-color="${seriesA.color}" stop-opacity="0"/>
        </linearGradient>
      </defs>
      ${[0, 0.5, 1]
        .map((f) => {
          const y = padT + f * (H - padT - padB);
          return `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
                  <text x="0" y="${y + 4}" fill="rgba(180,196,228,0.55)" font-size="10">${Math.round(maxVal * (1 - f))}</text>`;
        })
        .join('')}
      <path d="${areaFor(seriesA.data)}" fill="url(#gradA)"/>
      <path d="${pathFor(seriesB.data)}" fill="none" stroke="${seriesB.color}" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" stroke-dasharray="5 5" opacity="0.88"/>
      <path d="${pathFor(seriesA.data)}" fill="none" stroke="${seriesA.color}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" style="filter:drop-shadow(0 0 8px ${seriesA.color})"/>
      ${seriesA.data.map((v, i) => `<circle cx="${xAt(i)}" cy="${yAt(v)}" r="4.2" fill="#091020" stroke="${seriesA.color}" stroke-width="2.2"/>`).join('')}
      ${labels.map((lb, i) => `<text x="${xAt(i)}" y="${H - 4}" text-anchor="middle" fill="rgba(200,214,240,0.65)" font-size="10.5">${escapeHtml(lb)}</text>`).join('')}
    </svg>`;
  }

  function buildBoard(b, view) {
    const cards = [];
    const head = {
      eyebrow: TAB_META[view]?.eyebrow || 'Vista generata al volo',
      title: b.title,
      subtitle: b.summary,
    };

    // Pending OS-Trusted Approval Gate cards for this bubble float right at top
    const daemonBubbleId = b.daemonId || b.id;
    const pendingApprovals = (state.snapshot?.approvals || []).filter(
      (a) => a.status === 'pending' && (a.bubble_id === daemonBubbleId || a.bubble_id === b.id)
    );
    pendingApprovals.forEach((ap) => {
      cards.push({
        id: `ap-${ap.approval_id}`,
        span: 2,
        cls: 'card-approval card-interactive',
        html: `<div class="card-label" style="color:#fbbf24;">Conferma richiesta · ${escapeHtml(ap.tool_name || 'azione')}</div>
          <div style="font-size:14px;font-weight:560;margin-top:4px;">${escapeHtml(ap.title)}</div>
          <div style="font-size:12.5px;color:var(--text-secondary);margin-top:4px;">${escapeHtml(ap.summary)}</div>
          <div class="draft-actions" style="margin-top:10px;">
            <button type="button" class="btn btn-primary" data-approve="${escapeHtml(ap.approval_id)}" data-token="${escapeHtml(ap.confirm_token || '')}" data-decision="allow_once">Consenti ora</button>
            <button type="button" class="btn" data-approve="${escapeHtml(ap.approval_id)}" data-token="${escapeHtml(ap.confirm_token || '')}" data-decision="allow_for_lease">Consenti per la sessione</button>
            <button type="button" class="btn btn-pop" data-approve="${escapeHtml(ap.approval_id)}" data-token="${escapeHtml(ap.confirm_token || '')}" data-decision="deny">Rifiuta</button>
          </div>`,
      });
    });

    if (view === 'emails' && b.emails) {
      const selected = b.emails.find((e) => e.id === state.selectedMailId) || b.emails[0];
      head.title = `Ultime email · ${b.title}`;
      head.subtitle = `${b.emails.length} conversazioni trovate tra Mail e Teams — nessuna app da aprire.`;
      b.emails.forEach((m) =>
        cards.push({
          id: m.id,
          span: 1,
          cls: `card-mail ${selected.id === m.id ? 'selected' : ''}`,
          data: `data-mail="${escapeHtml(m.id)}"`,
          html: `<div class="mail-top">
              <div class="mail-sender-row">${m.unread ? '<span class="unread-dot"></span>' : ''}<span>${escapeHtml(m.sender)}</span></div>
              <span class="source-tag">${escapeHtml(m.source)}</span>
            </div>
            <div class="mail-subject">${escapeHtml(m.subject)}</div>
            <div class="mail-snippet">${escapeHtml(m.snippet)}</div>`,
        })
      );
      cards.push({
        id: 'draft',
        span: 2,
        cls: 'card-draft',
        html: `<div class="card-label">Bozza pronta per ${escapeHtml(selected.sender)}</div>
          <div style="font-size:13.5px;line-height:1.5;">${escapeHtml(selected.draft)}</div>
          <div class="draft-actions">
            <button type="button" class="btn btn-primary" data-action="send-draft">Invia ora</button>
            ${b.pdf ? '<button type="button" class="btn" data-open="pdf">Apri PDF allegato</button>' : ''}
            ${b.chart ? '<button type="button" class="btn" data-open="chart">Mostra grafico</button>' : ''}
          </div>`,
      });
    } else if (view === 'chart' && b.chart) {
      const { seriesA, seriesB, unit } = b.chart;
      const diff = Math.abs(seriesA.data[seriesA.data.length - 1] - seriesB.data[seriesB.data.length - 1]);
      head.title = b.chart.title;
      head.subtitle = b.chart.subtitle;
      cards.push({
        id: 'chart',
        span: 2,
        cls: 'card-chart',
        html: `<div class="chart-head">
            <div style="display:flex;gap:16px;font-size:12px;">
              <span style="display:inline-flex;align-items:center;gap:6px;"><span style="width:9px;height:9px;border-radius:50%;background:${seriesA.color};"></span>${escapeHtml(seriesA.name)}</span>
              <span style="display:inline-flex;align-items:center;gap:6px;"><span style="width:9px;height:9px;border-radius:50%;background:${seriesB.color};"></span>${escapeHtml(seriesB.name)}</span>
            </div>
            <span class="source-tag">Live · ${escapeHtml(unit)}</span>
          </div>
          ${chartSvg(b.chart)}`,
      });
      cards.push({
        id: 'insight',
        span: 1,
        cls: '',
        html: `<div class="card-label">Cosa noto</div>
          <div style="font-size:13.5px;line-height:1.45;margin-top:6px;">All’ultimo punto c’è una differenza di <strong style="color:${seriesA.color};">${diff} ${escapeHtml(unit)}</strong> tra ${escapeHtml(seriesA.name.toLowerCase())} e ${escapeHtml(seriesB.name.toLowerCase())}.</div>`,
      });
      cards.push({
        id: 'attach',
        span: 1,
        cls: 'card-ghost',
        html: `<div class="ghost-label">Usalo subito</div>
          <div class="ghost-chips">
            <button type="button" class="ghost-chip" data-action="attach-chart">Allega alla bozza</button>
            ${b.emails ? '<button type="button" class="ghost-chip" data-open="emails">Torna alle email</button>' : ''}
          </div>`,
      });
    } else if (view === 'pdf' && b.pdf) {
      head.title = b.pdf.filename;
      head.subtitle = state.pdfOpts.compress ? `Pronto per l’invio · ${b.pdf.compressedSize}` : `Originale · ${b.pdf.size}`;
      cards.push({
        id: 'paper',
        span: 1,
        cls: 'card-paper',
        data: `draggable="true" data-drag-file="${escapeHtml(b.pdf.filename)}"`,
        html: `<div class="pdf-page">
            <div class="pdf-page-head"><span>${escapeHtml(b.pdf.filename)}</span><span>${state.pdfOpts.dropPage ? 'Pag. 1/3' : 'Pag. 1/4'}</span></div>
            <div style="font-size:15px;font-weight:700;letter-spacing:-0.02em;margin:2px 0 4px;">Riepilogo voci</div>
            ${b.pdf.rows.map((r) => `<div class="pdf-row ${state.pdfOpts.highlight && r.highlight ? 'highlighted' : ''}"><span>${escapeHtml(r.label)}</span><strong>${escapeHtml(r.val)}</strong></div>`).join('')}
            <div class="pdf-row total"><span>Totale</span><span>${escapeHtml(b.pdf.total)}</span></div>
            ${state.pdfOpts.sign ? '<div class="pdf-signature">Carlo A. Venditti — Approvato</div>' : ''}
          </div>`,
      });
      cards.push({
        id: 'controls',
        span: 1,
        cls: 'card-controls',
        html: `<div class="card-label" style="margin-bottom:2px;">Modifiche al volo</div>
          <button type="button" class="pdf-toggle ${state.pdfOpts.highlight ? 'on' : ''}" data-pdf="highlight"><span>Evidenzia riga critica</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.compress ? 'on' : ''}" data-pdf="compress"><span>Comprimi per email (−77%)</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.dropPage ? 'on' : ''}" data-pdf="dropPage"><span>Rimuovi pagina vuota</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.sign ? 'on' : ''}" data-pdf="sign"><span>Apponi firma rapida</span><span class="toggle-dot"></span></button>
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:6px;">
            <button type="button" class="btn btn-primary" data-action="open-pdfcraft" style="flex:1;justify-content:center;">Apri in PdfCraft</button>
            <button type="button" class="btn" data-action="copy-pdf-usb" style="justify-content:center;">→ USB</button>
          </div>`,
      });
    } else if (view.startsWith('custom-') && b.customTabs[view]) {
      const c = b.customTabs[view];
      head.eyebrow = 'Vista generata al volo';
      head.title = c.title;
      head.subtitle = `Creata dentro ${b.title}, senza aprire nessuna app.`;
      cards.push({ id: 'answer', span: 2, cls: '', html: c.html });
    } else {
      const todos = b.todos || [];
      const doneCount = todos.filter((t) => t.done).length;
      const firstOpen = todos.find((t) => !t.done);
      head.title = b.title;
      head.subtitle = todos.length
        ? `${b.summary} · ${doneCount}/${todos.length} completati`
        : b.summary;
      todos.forEach((t) => {
        const st = t.done ? 'done' : t === firstOpen ? 'live' : 'queued';
        const label = { done: 'Fatto', live: 'In corso', queued: 'In coda' }[st];
        const tp = t.done ? 1 : t.progress ?? 0.35;
        cards.push({
          id: t.id,
          span: 1,
          cls: `card-task is-${st}`,
          html: `<div class="task-state"><span class="state-dot"></span>${label}</div>
            <div class="task-title">${escapeHtml(t.title)}</div>
            <div class="task-meta">${escapeHtml(t.meta)}</div>
            <button type="button" class="task-ring" data-toggle="${escapeHtml(t.id)}" aria-label="Segna come fatto" title="${t.done ? 'Riapri' : 'Segna come fatto'}">
              ${t.done ? '' : `<span>${Math.round(tp * 100)}%</span>`}
              <span class="ring-wrap">${usageRing(tp, 26, 2.8)}${t.done ? '<span class="ring-tick">✓</span>' : ''}</span>
            </button>`,
        });
      });
      if (!todos.length) {
        cards.push({
          id: 'empty',
          span: 2,
          cls: 'card-ghost',
          html: '<div class="ghost-label">Niente da seguire qui</div><div style="font-size:13px;color:var(--text-secondary);">Dimmi cosa vuoi che tenga d’occhio.</div>',
        });
      }
      ensureTabs(b);
      const ghosts = ['emails', 'chart', 'pdf'].filter((id) => b[id] && !b.openTabs.includes(id));
      if (ghosts.length) {
        cards.push({
          id: 'ghost',
          span: 2,
          cls: 'card-ghost',
          html: `<div class="ghost-label">Posso aprirti anche…</div>
            <div class="ghost-chips">${ghosts.map((id) => `<button type="button" class="ghost-chip" data-open="${id}">${GHOST_LABEL[id]}</button>`).join('')}</div>`,
        });
      }
    }
    return { head, cards };
  }

  function layoutBoard(b, view) {
    const canvas = document.getElementById('board-canvas');
    if (!canvas) return;
    const bw = canvas.clientWidth;
    const gap = 18;
    const cols = bw >= 560 ? 2 : 1;
    const colW = cols === 2 ? (bw - gap) / 2 : bw;
    const colH = cols === 2 ? [0, 0] : [0];
    ensureTabs(b);
    const order = b.boardOrder[view] || [];
    const els = [...canvas.querySelectorAll('.board-card')];
    const rank = (el) => {
      const k = order.indexOf(el.dataset.card);
      return k < 0 ? 1000 + els.indexOf(el) : k;
    };
    els.sort((a, c) => rank(a) - rank(c));
    let maxBottom = 0;
    els.forEach((el) => {
      const span = cols === 1 ? 1 : Number(el.dataset.span || 1);
      const w = span === 2 ? bw : colW;
      el.style.width = `${Math.round(w)}px`;
      const h = el.offsetHeight;
      let x;
      let y;
      if (span === 2) {
        y = Math.max(...colH);
        x = 0;
        colH.fill(y + h + gap);
      } else {
        const c = cols === 2 && colH[1] < colH[0] ? 1 : 0;
        x = c * (colW + gap);
        y = colH[c];
        colH[c] += h + gap;
      }
      el.style.left = `${Math.round(x)}px`;
      el.style.top = `${Math.round(y)}px`;
      maxBottom = Math.max(maxBottom, y + h);
    });
    canvas.style.height = `${Math.round(maxBottom + 30)}px`;
  }

  function teardownInteractiveLens() {
    if (typeof state.activeInteractiveCleanup === 'function') {
      try {
        state.activeInteractiveCleanup();
      } catch {
        // ignore cleanup error
      }
    }
    state.activeInteractiveCleanup = null;
    state.mountedInteractiveKey = null;
  }

  function renderGenerativePanel() {
    const b = getBubble(state.detailBubbleId);
    if (!b) return;
    ensureTabs(b);
    if (!tabAvailable(b, state.detailViewId) || !b.openTabs.includes(state.detailViewId)) {
      state.detailViewId = 'todo';
    }
    const view = state.detailViewId;
    genPanel.classList.toggle('hosts-native', view.startsWith('native-'));

    genPanel.style.setProperty('--gen-accent', b.colorHex);
    genPanel.style.setProperty('--gen-border', `${b.colorHex}5a`);
    genPanel.style.setProperty('--gen-glow', `${b.colorHex}2e`);
    document.getElementById('crumb-bubble').textContent = b.title;

    const showKeys = state.lensNavStyle === 'keybind-tabs';
    genTabs.innerHTML =
      state.lensNavStyle === 'minimal-breadcrumbs'
        ? ''
        : b.openTabs
            .map(
              (id, idx) => `
          <button type="button" class="lens ${id === view ? 'active' : ''}" data-tab="${escapeHtml(id)}">
            ${showKeys ? `<span class="lens-keybadge">⌥${idx + 1}</span>` : ''}${escapeHtml(tabLabel(b, id))}${id !== 'todo' ? `<span class="lens-x" data-close="${escapeHtml(id)}" title="Chiudi vista">×</span>` : ''}
          </button>`
            )
            .join('');
    state.freshTab = null;

    // Real Native Wayland `xdg_toplevel` Application Stage Anchor (`minosd.app.*` / `cosmic-comp`)
    if (view.startsWith('native-') && b.nativeApps?.[view] && desktopSurfaces) {
      teardownInteractiveLens();
      const appSession = b.nativeApps[view];
      document.getElementById('gen-title').textContent = appSession.app_name;
      document.getElementById('gen-subtitle').textContent = appSession.target
        ? `${appSession.target} · collegata a ${b.title}`
        : `Finestra Wayland su cosmic-comp in ${b.title}`;
      desktopSurfaces.renderNativeAppStageAnchor(appSession, b, genBody);
      return;
    }

    // Persistent Interactive Views: SEP-1865 MCP App (`mcp-*`) or Hood Latch (`terminal` / `trace`)
    const isInteractive = view === 'terminal' || view === 'trace' || view.startsWith('mcp-');
    const interactiveKey = `${b.id}::${view}`;
    if (isInteractive) {
      if (state.mountedInteractiveKey === interactiveKey) return;
      teardownInteractiveLens();

      const mcpLens = view.startsWith('mcp-') ? b.mcpLenses[view] : null;
      document.getElementById('gen-title').textContent =
        mcpLens ? mcpLens.title : `${TAB_META[view]?.label} · ${b.title}`;
      document.getElementById('gen-subtitle').textContent =
        mcpLens
          ? `Superficie isolata SEP-1865 (${mcpLens.spec?.mcp_server || 'minos-genui'}).`
          : view === 'terminal'
            ? 'Sessione PTY persistente nella directory di lavoro dell’attività.'
            : 'Eventi live trace.jsonl e selettore rapido harness.';

      genBody.innerHTML = `<div class="board-canvas" id="board-canvas">
        <div class="board-card card-interactive enter" data-card="${escapeHtml(view)}" data-span="2" style="position:relative;width:100%;min-height:360px;"></div>
      </div>`;
      const mountCard = genBody.querySelector('.board-card');
      const daemonBubbleObj = {
        bubble_id: b.daemonId || b.id,
        room_id: currentRoom().id,
        title: b.title,
        focus_pct: b.focus,
        harness: b.harness || 'claude-code',
      };

      if (mcpLens && pluginCtx.genUi?.renderLensSurface) {
        state.activeInteractiveCleanup = pluginCtx.genUi.renderLensSurface({
          container: mountCard,
          bubble: daemonBubbleObj,
          lens: mcpLens,
          snapshot: state.snapshot,
          rpc: rpcCallable,
          uiProfile: profileEngine.getProfile(),
          bubbleAccentHex: b.colorHex,
        });
      } else if (view === 'terminal' && pluginCtx.hoodLatch?.renderTerminalLens) {
        state.activeInteractiveCleanup = pluginCtx.hoodLatch.renderTerminalLens({
          container: mountCard,
          bubble: daemonBubbleObj,
          snapshot: state.snapshot,
          rpc: rpcCallable,
        });
      } else if (view === 'trace' && pluginCtx.hoodLatch?.renderTraceLens) {
        state.activeInteractiveCleanup = pluginCtx.hoodLatch.renderTraceLens({
          container: mountCard,
          bubble: daemonBubbleObj,
          snapshot: state.snapshot,
          rpc: rpcCallable,
        });
      }
      state.mountedInteractiveKey = interactiveKey;
      return;
    }

    teardownInteractiveLens();

    const { head, cards } = buildBoard(b, view);
    document.getElementById('gen-title').textContent = head.title;
    document.getElementById('gen-subtitle').textContent = head.subtitle;

    const enter = state.boardEnter;
    state.boardEnter = false;
    genBody.innerHTML = `<div class="board-canvas" id="board-canvas">${cards
      .map(
        (c, i) => `
      <div class="board-card no-move ${c.cls || ''} ${enter ? 'enter' : ''}" data-card="${escapeHtml(c.id)}" data-span="${c.span || 1}" ${c.data || ''}
           style="--rot:0deg;--d:${i * 85}ms;--fd:${(6.4 + (i % 3) * 1.4).toFixed(1)}s">${c.html}</div>`
      )
      .join('')}
    </div>`;
    if (enter) genBody.scrollTop = 0;
    layoutBoard(b, view);
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        genBody.querySelectorAll('.board-card.no-move').forEach((el) => el.classList.remove('no-move'));
      })
    );
  }

  function syncDomPositions() {
    const { bubbles, heroAnchor, w } = state.layout;

    if (isOrderedMode()) {
      bubbles.forEach((b) => {
        const el = bubbleEls.get(b.id);
        if (!el) return;
        const inDetail = state.detailTargetMix > 0.5;
        el.classList.toggle('receded', inDetail && state.detailBubbleId !== b.id);
        el.classList.toggle('hero-detail', inDetail && state.detailBubbleId === b.id);
      });
      return;
    }

    bubbles.forEach((b) => {
      const el = bubbleEls.get(b.id);
      if (!el) return;
      el.classList.toggle('receded', Boolean(b.receded));
      el.classList.toggle('hero-detail', state.detailMix > 0.35 && Boolean(b.isHero));

      const size = Math.max(36, Math.round(b.rawR * 1.88));
      el.style.width = `${size}px`;
      el.style.height = `${size}px`;
      el.style.transform = `translate3d(${(b.x - size / 2).toFixed(1)}px, ${(b.y - size / 2).toFixed(1)}px, 0) scale(${Math.max(0.01, b.popScale).toFixed(3)})`;
      el.style.opacity = b.popScale < 0.05 || b.receded ? '0' : '1';
      el.style.pointerEvents = b.receded ? 'none' : '';

      if (b.slot === 0 && state.detailMix < 0.3) {
        const calloutMul = lerp(0.96, 1.0, state.clusterMix);
        bubbleCallout.style.left = `${Math.round(b.x + b.r * calloutMul)}px`;
        bubbleCallout.style.top = `${Math.round(b.y - b.r * 0.96)}px`;
        bubbleCallout.style.opacity = b.popScale > 0.7 ? '' : '0';
      }
    });

    if (w >= 820) {
      heroDetailActions.style.left = `${Math.round(heroAnchor.x)}px`;
      heroDetailActions.style.top = `${Math.round(heroAnchor.y + heroAnchor.r + 40)}px`;
    }
  }

  /* =====================================================================
     8. ACTIONS: Split Detail, Native Wayland Apps, Close + 8s Undo, Rooms
     ===================================================================== */
  function getTargetActivityForApp() {
    return (
      getBubble(state.detailBubbleId) ||
      currentRoom().bubbles.find((b) => !b.isEmpty && !b.popped && b.status === 'active') ||
      currentRoom().bubbles.find((b) => !b.isEmpty && !b.popped)
    );
  }

  async function launchNativeAppInActiveActivity(appId, target = null, stageSlot = 'split_detail') {
    const activity = getTargetActivityForApp();
    if (!activity) return;
    ensureTabs(activity);
    const catalogEntry = NATIVE_APP_CATALOG.find((a) => a.id === appId) || {
      id: appId,
      name: appId,
      supportsMcp: false,
    };

    let appSession = null;
    try {
      const res = await rpc.call('minosd.app.launch', {
        bubble_id: activity.daemonId || activity.id,
        app_id: appId,
        target,
        stage_slot: stageSlot,
        spawn_process: true,
      });
      appSession = res?.app || res?.app_session || res;
    } catch (err) {
      showToast(`Impossibile avviare ${catalogEntry.name}: ${err?.message || err}`);
      return;
    }

    if (!appSession?.session_id) return;
    if (String(appSession.spawn_mode || '').startsWith('spawn_failed:')) {
      showToast(`Avvio di ${appSession.app_name} fallito: ${appSession.spawn_mode.slice('spawn_failed:'.length).trim()}`);
    } else if (appSession.spawn_mode === 'wayland_spawned') {
      showWhisper(`Avviata app Wayland: ${appSession.app_name}`);
    } else {
      showWhisper(`Aperta finestra nativa: ${appSession.app_name}`);
    }
    const tabId = `native-${appSession.session_id}`;
    activity.nativeApps[tabId] = appSession;
    desktopSurfaces?.setFullStage(appSession.stage_slot === 'full_stage');
    enterDetailMode(activity.id, tabId);
  }

  async function createActivity(room, title) {
    let id;
    try {
      const res = await rpc.call('minosd.bubble.create', { room_id: room.id, title: title.slice(0, 24) });
      id = res?.bubble_id;
    } catch (err) {
      showToast(`Impossibile creare l’attività: ${err?.message || err}`);
      return;
    }
    // The snapshot that announces it may have come first and taken a slot already.
    const slot =
      room.bubbles.find((b) => b.id === id) ||
      room.bubbles.find((b) => b.isEmpty) ||
      room.bubbles.find((b) => b.popped);
    if (!id || !slot) {
      showToast('Attività creata, ma in questa stanza non c’è più posto.');
      return;
    }
    Object.assign(slot, {
      id, daemonId: id, aliases: [], openTabs: null, customTabs: null, mcpLenses: null, nativeApps: null,
      isEmpty: false, popped: false, title: title.slice(0, 22), status: 'background', statusLabel: 'In background',
      icon: 'sparkles', focus: 20, progress: 0.15, preview: 'list', color: [0.68, 0.48, 1.0],
      colorHex: '#ae7aff', glowHex: '#22d3ee', summary: 'Avviata dal tuo flusso di lavoro.',
      defaultView: 'todo',
      todos: [{ id: `n_${Date.now()}`, title: `Avviare lavoro su “${title}”`, meta: 'Appena creata', done: false, progress: 0.15 }],
    });
    rebuildBubbleNodes();
    renderHud();
    enterDetailMode(slot.id, 'todo');
    showWhisper(`Creata attività “${slot.title}”.`);
  }

  function visibleNativeApps() {
    const pipIds = currentRoom()
      .bubbles.flatMap((b) => Object.values(b.nativeApps || {}))
      .filter((app) => app.stage_slot === 'corner_pip')
      .map((app) => app.session_id);
    const active =
      state.detailTargetMix > 0.5 ? getBubble(state.detailBubbleId)?.nativeApps?.[state.detailViewId] : null;
    return { dockedId: active?.session_id || null, pipIds };
  }

  function setNativeAppSlot(activity, sessionId, stageSlot) {
    if (!activity) return;
    const tabId = `native-${sessionId}`;
    if (activity.nativeApps?.[tabId]) {
      activity.nativeApps[tabId].stage_slot = stageSlot;
    }
    rpc.call('minosd.app.set_slot', { session_id: sessionId, stage_slot: stageSlot }).catch(() => {});
    renderGenerativePanel();
  }

  function closeNativeAppInActivity(activity, sessionId) {
    if (!activity) return;
    closeTab(activity, `native-${sessionId}`);
  }

  function enterDetailMode(bubbleId, viewId = null) {
    const b = getBubble(bubbleId);
    if (!b || b.isEmpty || b.popped) return;
    state.detailBubbleId = b.id;
    openTab(b, viewId || 'todo');
    state.detailTargetMix = 1;
    if (isOrderedMode()) state.detailMix = 1;
    state.bridgePulse = 1.0;
    document.body.classList.add('mode-detail');
    document.getElementById('stream-popover').classList.remove('open');
    fpsGovernor.wake('enterDetail', performance.now());
    renderGlobalApprovals();
    renderGenerativePanel();
    syncDomPositions();
    rpc.call('minosd.bubble.focus', { bubble_id: b.daemonId || b.id }).catch(() => {});
  }

  function exitDetailMode() {
    teardownInteractiveLens();
    desktopSurfaces?.setFullStage(false);
    state.detailTargetMix = 0;
    if (isOrderedMode()) {
      state.detailMix = 0;
      state.detailBubbleId = null;
    }
    document.body.classList.remove('mode-detail');
    syncDomPositions();
    fpsGovernor.wake('exitDetail', performance.now());
    setTimeout(() => {
      if (state.detailTargetMix === 0) {
        state.detailBubbleId = null;
        renderGlobalApprovals();
      }
    }, 380);
  }

  function switchRoom(roomId) {
    if (!state.rooms[roomId]) return;
    exitDetailMode();
    state.currentRoomId = roomId;
    state.dragOffsetsBySlot.forEach((s) => {
      s.x = 0;
      s.y = 0;
      s.vx = 0;
      s.vy = 0;
    });
    rebuildBubbleNodes();
    renderHud();
    if (!isOrderedMode()) spawnPopBurst(state.layout.w * 0.5, state.layout.h * 0.45, '#22d3ee');
    showWhisper(`Spazio: ${currentRoom().name}`);
    rpc.call('minosd.room.switch', { room_id: roomId }).catch(() => {});
  }

  function popBubble(id) {
    const room = currentRoom();
    const b = getBubble(id);
    if (!b || b.popped || b.isEmpty) return;

    const geom = state.layout.bubbles.find((g) => g.id === b.id);
    if (geom && !isOrderedMode()) spawnPopBurst(geom.x, geom.y, b.colorHex);

    const snapshot = room.bubbles.map((it) => ({
      id: it.id,
      popped: Boolean(it.popped),
      focus: it.focus,
      prevFocus: it.prevFocus,
      status: it.status,
      statusLabel: it.statusLabel,
    }));
    state.lastPopped = { roomId: room.id, bubbleId: b.id, daemonId: b.daemonId || b.id, snapshot, liveSub: room.liveSub };

    b.popped = true;
    const next = room.bubbles.find((x) => !x.popped && !x.isEmpty);
    if (next) {
      room.bubbles.forEach((x) => {
        if (!x.isEmpty && !x.popped && x.id !== next.id && x.status === 'active') {
          x.status = 'background';
          x.statusLabel = 'In background';
        }
      });
      next.status = 'active';
      next.statusLabel = 'Attivo';
      room.liveSub = `Passato a ${next.title}`;
    } else {
      room.liveSub = 'Tutto chiuso — spazio libero';
    }
    if (state.detailBubbleId === b.id) exitDetailMode();
    rebuildBubbleNodes();
    renderHud();
    addLog('system', `Attività “${b.title}” archiviata.`);
    rpc.call('minosd.bubble.pop', { bubble_id: b.daemonId || b.id }).catch(() => {});
    showToast(`“${b.title}” chiusa`, () => restoreBubble(b.id, true));
  }

  function restoreBubble(id, useSnap = false) {
    const room = currentRoom();
    const b = getBubble(id);
    if (!b) return;
    const daemonId = state.lastPopped?.daemonId || b.daemonId || b.id;
    if (useSnap && state.lastPopped && state.lastPopped.roomId === room.id && state.lastPopped.bubbleId === b.id) {
      state.lastPopped.snapshot.forEach((s) => {
        const t = room.bubbles.find((x) => x.id === s.id);
        if (!t) return;
        Object.assign(t, {
          popped: s.popped,
          focus: s.focus,
          prevFocus: s.prevFocus,
          status: s.status,
          statusLabel: s.statusLabel,
        });
      });
      room.liveSub = state.lastPopped.liveSub;
      state.lastPopped = null;
    } else {
      b.popped = false;
    }
    rebuildBubbleNodes();
    renderHud();
    fpsGovernor.wake('restore', performance.now());
    rpc.call('minosd.bubble.restore', { bubble_id: daemonId }).catch(() => {});
    showToast(`“${b.title}” riaperta`);
  }

  function handleNaturalCommand(raw) {
    const text = raw.trim();
    if (!text) return;
    const lower = text.toLowerCase();
    addLog('user', `“${text}”`);
    const room = currentRoom();

    // Natural-language UI personalization ("vista squadrata", "tema chiaro carta", "ripristina ui")
    if (lower === 'ripristina ui' || lower === 'reset ui') {
      desktopSurfaces?.setAppearanceMode('organic', { announce: false });
      resetOriginalOrganicUi();
      return;
    }
    if (/(squadrat|ordinat|blocky|riquadri)/i.test(lower)) {
      desktopSurfaces?.setAppearanceMode('ordered');
      return;
    }
    if (/(vista organica|interfaccia fluida|organico)/i.test(lower)) {
      desktopSurfaces?.setAppearanceMode('organic');
      return;
    }
    if (/(senza sfocatura|togli blur|superfici opache)/i.test(lower)) {
      updateCosmicTheme({ is_frosted: false }, 'Superfici COSMIC opache');
      return;
    }
    if (/(vetro smerigliato|attiva sfocatura|attiva blur)/i.test(lower)) {
      updateCosmicTheme({ is_frosted: true }, 'Sfocatura COSMIC attiva');
      return;
    }
    if (lower.includes('accento ')) {
      const sw = COSMIC_ACCENT_SWATCHES.find((s) => lower.includes(s.label.toLowerCase()) || lower.includes(s.id));
      if (sw) {
        const hex = desktopStore.cosmicTheme?.is_dark !== false ? sw.darkHex : sw.lightHex;
        updateCosmicTheme({ accent_hex: hex }, `Accento COSMIC: ${sw.label}`);
        return;
      }
    }
    if (lower === 'impostazioni' || lower.includes('personalizza aspetto')) {
      desktopSurfaces?.openSettings('appearance');
      return;
    }
    const uiIntent = parseNaturalUiIntent(text);
    if (uiIntent) {
      applyUiAdaptation(uiIntent.patch, uiIntent.reason);
      showWhisper('Aspetto adattato secondo le tue preferenze.');
      return;
    }

    // Natural requests for real native Wayland apps (Firefox, COSMIC Files, Terminal, ArtCraft, mpv)
    if (/(youtube|guarda video)/i.test(lower)) {
      const q = text.replace(/su\s+youtube|youtube|guarda\s+video|apri/gi, '').trim();
      const ytUrl = q
        ? `https://www.youtube.com/results?search_query=${encodeURIComponent(q)}`
        : 'https://www.youtube.com';
      launchNativeAppInActiveActivity('firefox', ytUrl, 'split_detail');
      return;
    }
    if (/(apri browser|apri firefox|firefox|sito web|naviga)/i.test(lower)) {
      launchNativeAppInActiveActivity('firefox', null, 'split_detail');
      return;
    }
    if (/(apri terminale|terminale|cosmic-term)/i.test(lower)) {
      launchNativeAppInActiveActivity('cosmic-term', null, 'split_detail');
      return;
    }
    if (/(chiavetta|usb)/i.test(lower)) {
      const vol = desktopStore.volumes.find((v) => v.mounted);
      launchNativeAppInActiveActivity('cosmic-files', vol?.mountPoint || null, 'split_detail');
      return;
    }
    if (/(wordcraft|scrivi documento)/i.test(lower)) {
      launchNativeAppInActiveActivity('wordcraft', null, 'split_detail');
      return;
    }
    if (/(pdfcraft)/i.test(lower)) {
      launchNativeAppInActiveActivity('pdfcraft', null, 'split_detail');
      return;
    }
    if (/(photocraft)/i.test(lower)) {
      launchNativeAppInActiveActivity('photocraft', null, 'split_detail');
      return;
    }
    if (/(vectorcraft)/i.test(lower)) {
      launchNativeAppInActiveActivity('vectorcraft', null, 'split_detail');
      return;
    }
    if (/(cosmic-files|gestore file|apri file|i miei file)/i.test(lower)) {
      launchNativeAppInActiveActivity('cosmic-files', null, 'split_detail');
      return;
    }

    if (lower.includes('indietro') || lower.includes('home') || lower.includes('chiudi dettaglio') || lower.includes('torna')) {
      exitDetailMode();
      showWhisper('Tornato alla panoramica.');
      return;
    }

    if (lower === 'lavoro' && room.id !== 'work' && state.rooms.work) { switchRoom('work'); return; }
    if (lower === 'personale' && room.id !== 'personal' && state.rooms.personal) { switchRoom('personal'); return; }
    if (lower === 'home' && room.id !== 'general' && state.rooms.general) { switchRoom('general'); return; }

    if (lower.startsWith('nuova attività') || lower.startsWith('nuovo incarico') || text.startsWith('+')) {
      const clean = text.replace(/^\+/, '').replace(/^(nuova attività|nuovo incarico)[:\s]*/i, '').trim() || 'Nuova attività';
      createActivity(room, clean);
      return;
    }

    // Dispatch to active activity on minosd via real execution harness (`minosd.bubble.send`)
    const host = getBubble(state.detailBubbleId) || room.bubbles.find((b) => !b.popped && !b.isEmpty);
    if (host) {
      ensureTabs(host);
      const tabId = `custom-${Date.now()}`;
      host.customTabs[tabId] = {
        title: text.charAt(0).toUpperCase() + text.slice(1),
        short: text.length > 18 ? `${text.slice(0, 18)}…` : text,
        html: `<div class="card-label">In esecuzione · ${escapeHtml(host.harness || desktopStore.defaultHarness || 'harness')}</div>
          <div class="custom-reply-body" style="font-size:14px;line-height:1.55;margin-top:8px;">Elaboro <strong style="color:${host.colorHex};">“${escapeHtml(text)}”</strong> nel contesto di <strong>${escapeHtml(host.title)}</strong>…</div>`,
      };
      if (state.detailBubbleId !== host.id || state.detailTargetMix < 0.5) enterDetailMode(host.id, tabId);
      else {
        openTab(host, tabId);
        renderGenerativePanel();
      }
      showWhisper('Richiesta inviata all’harness…');

      rpc
        .call('minosd.bubble.send', { bubble_id: host.daemonId || host.id, prompt: text })
        .then((res) => {
          const replyText = res?.assistant_text || res?.assistant_message?.content || res?.reply || '';
          const harnessUsed = res?.harness_executed || res?.harness || host.harness || desktopStore.defaultHarness || 'MinOS';
          const fallbackNote = res?.used_fallback && harnessUsed === 'mock'
            ? `<div style="font-size:11.5px;color:var(--text-muted);margin-top:10px;">Nessun CLI harness esterno trovato su <code>$PATH</code> (installa <code>claude</code>, <code>codex</code>, <code>gemini</code>, <code>dsh</code> o <code>opencode</code>, oppure configura in Impostazioni → AI Harness).</div>`
            : '';
          const metaLine = [
            harnessUsed,
            res?.model_tier ? `tier: ${res.model_tier}` : null,
            typeof res?.duration_ms === 'number' ? `${res.duration_ms} ms` : null,
          ].filter(Boolean).join(' · ');
          if (host.customTabs[tabId]) {
            host.customTabs[tabId].html = `<div class="card-label">Risposta · ${escapeHtml(metaLine)}</div>
              <div style="font-size:14px;line-height:1.6;margin-top:8px;white-space:pre-wrap;">${escapeHtml(replyText || 'Turno completato senza output testuale.')}</div>
              ${fallbackNote}
              <div class="ghost-chips" style="margin-top:12px;"><button type="button" class="ghost-chip" data-goto="todo">Torna ai task</button></div>`;
            if (state.detailBubbleId === host.id && state.detailViewId === tabId) {
              renderGenerativePanel();
            }
          }
          showWhisper(`Risposta da ${harnessUsed}`);
        })
        .catch((err) => {
          if (host.customTabs[tabId]) {
            host.customTabs[tabId].html = `<div class="card-label" style="color:#fda4af;">Errore harness</div>
              <div style="font-size:13.5px;line-height:1.5;margin-top:8px;">${escapeHtml(err?.message || String(err))}</div>`;
            if (state.detailBubbleId === host.id && state.detailViewId === tabId) {
              renderGenerativePanel();
            }
          }
          showToast(`Errore harness: ${err?.message || err}`);
        });
    }
  }

  function updatePopHold(nowMs) {
    if (isOrderedMode()) return;
    if (popHold.active) {
      popHold.charge = Math.max(0, Math.min(1, (nowMs - popHold.start - 200) / 950));
      if (popHold.charge >= 1) {
        const id = popHold.id;
        popHold.active = false;
        popHold.charge = 0;
        popBubble(id);
      }
    } else {
      popHold.charge *= 0.8;
      if (popHold.charge < 0.005) popHold.charge = 0;
    }
    const charging = popHold.charge > 0.06;
    heroDetailActions.classList.toggle(
      'show',
      Boolean(charging || (state.detailBubbleId && state.hoveredBubbleId === state.detailBubbleId))
    );
    if (charging !== popHold.lastCharging) {
      popHold.lastCharging = charging;
      heroDetailActions.classList.toggle('charging', charging);
      heroDetailActions.innerHTML = charging
        ? 'continua a tenere per chiudere l’attività…'
        : 'tocca per tornare &nbsp;·&nbsp; tieni premuto per chiudere';
    }
  }

  /* =====================================================================
     9. VOICE ENGINE (WebAudio Mic + Smooth Simulated Fallback)
     ===================================================================== */
  function setMicUi(active) {
    state.audio.listening = active;
    horizonCoreEl.classList.toggle('listening', active);
    document.getElementById('mic-top-btn').classList.toggle('active', active);
    omniFormEl.classList.toggle('listening', active);
    omniInputEl.placeholder = active ? 'Ti ascolto… parla pure' : 'Scrivi o parla con MinOS…';
    fpsGovernor.wake('voice', performance.now());
  }

  async function startVoice(simPhrase = null) {
    setMicUi(true);
    if (simPhrase) {
      state.audio.simulated = true;
      omniInputEl.value = '';
      let idx = 0;
      clearTimeout(state.simPhraseTimeout);
      const step = () => {
        idx += 1;
        omniInputEl.value = simPhrase.slice(0, idx);
        updateHasTextClass();
        state.omniPulse = Math.min(1, state.omniPulse + 0.25);
        if (idx < simPhrase.length) state.simPhraseTimeout = setTimeout(step, 30 + Math.random() * 24);
        else {
          state.simPhraseTimeout = setTimeout(() => {
            stopVoice();
            submitThought(simPhrase);
          }, 340);
        }
      };
      step();
      return;
    }

    try {
      if (!navigator.mediaDevices?.getUserMedia) throw new Error('No mic');
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const ctx = new (window.AudioContext || window.webkitAudioContext)();
      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 128;
      analyser.smoothingTimeConstant = 0.72;
      src.connect(analyser);
      Object.assign(state.audio, {
        stream,
        ctx,
        analyser,
        freqData: new Uint8Array(analyser.frequencyBinCount),
        simulated: false,
      });
      showWhisper('Microfono attivo — le onde rispondono alla tua voce.');
    } catch {
      state.audio.simulated = true;
      showWhisper('Microfono in ascolto.');
    }
  }

  function stopVoice() {
    setMicUi(false);
    state.audio.simulated = false;
    clearTimeout(state.simPhraseTimeout);
    if (state.audio.stream) {
      state.audio.stream.getTracks().forEach((t) => t.stop());
      state.audio.stream = null;
    }
    if (state.audio.ctx) {
      state.audio.ctx.close().catch(() => {});
      state.audio.ctx = null;
    }
    state.audio.analyser = null;
  }

  function updateAudio(dt) {
    let target = 0;
    if (state.audio.listening) {
      if (state.audio.analyser && state.audio.freqData) {
        state.audio.analyser.getByteFrequencyData(state.audio.freqData);
        let sum = 0;
        for (let i = 0; i < state.audio.freqData.length; i++) sum += state.audio.freqData[i];
        target = Math.min(1, (sum / (state.audio.freqData.length * 145)) * 1.65);
        for (let b = 0; b < 5; b++) {
          const s = b * 4;
          const v = (state.audio.freqData[s] + state.audio.freqData[s + 1] + state.audio.freqData[s + 2]) / (3 * 220);
          state.audio.bands[b] += (Math.min(1, v) - state.audio.bands[b]) * 0.25;
        }
      } else if (state.audio.simulated) {
        state.audio.phase += dt * 7.2;
        const env = 0.5 + 0.36 * Math.sin(state.audio.phase * 0.57) + 0.2 * Math.sin(state.audio.phase * 1.9);
        target = Math.max(0.08, Math.min(0.95, env));
        for (let b = 0; b < 5; b++) {
          const bv = Math.max(0.06, 0.45 + 0.45 * Math.sin(state.audio.phase * (1.1 + b * 0.27) + b * 1.3));
          state.audio.bands[b] += (bv * target - state.audio.bands[b]) * 0.24;
        }
      }
    } else {
      for (let b = 0; b < 5; b++) state.audio.bands[b] *= 0.88;
    }
    state.audio.level = target;
    state.audio.smoothLevel += (target - state.audio.smoothLevel) * 0.22;
  }

  /* =====================================================================
     10. HELPERS & INTERACTION BINDINGS
     ===================================================================== */
  const addLog = (role, text) => {
    state.log.push({ time: nowStr(), role, text });
    renderHud();
  };

  function showToast(text, undoFn = null) {
    const toast = document.getElementById('toast');
    const undoBtn = document.getElementById('toast-undo');
    document.getElementById('toast-text').textContent = text;
    if (undoFn) {
      undoBtn.hidden = false;
      undoBtn.onclick = () => {
        undoFn();
        toast.classList.remove('show');
      };
    } else {
      undoBtn.hidden = true;
      undoBtn.onclick = null;
    }
    toast.classList.add('show');
    clearTimeout(state.toastTimeout);
    state.toastTimeout = setTimeout(() => toast.classList.remove('show'), 8000);
  }

  function showWhisper(text) {
    const el = document.getElementById('omni-whisper');
    el.textContent = text;
    el.hidden = false;
    clearTimeout(state.whisperTimeout);
    state.whisperTimeout = setTimeout(() => {
      el.hidden = true;
    }, 4400);
  }

  function updateHasTextClass() {
    omniFormEl.classList.toggle('has-text', omniInputEl.value.trim().length > 0);
  }

  function submitThought(text) {
    const val = text.trim();
    if (!val) return;
    omniInputEl.value = '';
    updateHasTextClass();
    if (isOrderedMode()) {
      handleNaturalCommand(val);
      return;
    }
    releaseThought(val);
    setTimeout(() => handleNaturalCommand(val), 640);
  }

  window.addEventListener(
    'pointermove',
    (e) => {
      state.mouse.tx = e.clientX / Math.max(1, window.innerWidth);
      state.mouse.ty = e.clientY / Math.max(1, window.innerHeight);
      fpsGovernor.wake('pointermove', performance.now());
    },
    { passive: true }
  );

  const closeAllPopovers = () => {
    roomPopover.classList.remove('open');
    networkPopover?.classList.remove('open');
    devicesPopover?.classList.remove('open');
    audioPopover?.classList.remove('open');
    desktopSurfaces?.closeAllDesktopOverlays();
    document.getElementById('stream-popover').classList.remove('open');
    document.getElementById('sediment-popover').classList.remove('open');
  };

  document.getElementById('brand-btn').onclick = (e) => {
    e.stopPropagation();
    const wasOpen = roomPopover.classList.contains('open');
    closeAllPopovers();
    if (!wasOpen) roomPopover.classList.add('open');
  };
  document.getElementById('wifi-top-btn').onclick = (e) => {
    e.stopPropagation();
    const wasOpen = networkPopover.classList.contains('open');
    closeAllPopovers();
    if (!wasOpen) {
      renderNetworkPopover();
      networkPopover.classList.add('open');
      refreshSystemStatus();
    }
  };
  document.getElementById('devices-top-btn').onclick = (e) => {
    e.stopPropagation();
    const wasOpen = devicesPopover.classList.contains('open');
    closeAllPopovers();
    if (!wasOpen) {
      renderDevicesPopover();
      devicesPopover.classList.add('open');
      refreshUxpStatus();
    }
  };
  document.getElementById('audio-top-btn').onclick = (e) => {
    e.stopPropagation();
    const wasOpen = audioPopover.classList.contains('open');
    closeAllPopovers();
    if (!wasOpen) {
      renderAudioPopover();
      audioPopover.classList.add('open');
      refreshSystemStatus();
    }
  };
  document.getElementById('sediment-btn').onclick = (e) => {
    e.stopPropagation();
    document.getElementById('sediment-popover').classList.toggle('open');
  };
  document.getElementById('sediment-popover').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-unarchive]');
    if (!btn) return;
    rpc.call('minosd.bubble.unarchive', { bubble_id: btn.dataset.unarchive }).catch(() => {});
    document.getElementById('sediment-popover').classList.remove('open');
  });

  document.addEventListener('click', (e) => {
    if (!roomPopover.contains(e.target) && !document.getElementById('brand-btn').contains(e.target)) {
      roomPopover.classList.remove('open');
    }
    if (networkPopover && !networkPopover.contains(e.target) && !document.getElementById('wifi-top-btn').contains(e.target)) {
      networkPopover.classList.remove('open');
    }
    if (devicesPopover && !devicesPopover.contains(e.target) && !document.getElementById('devices-top-btn').contains(e.target)) {
      devicesPopover.classList.remove('open');
    }
    if (audioPopover && !audioPopover.contains(e.target) && !document.getElementById('audio-top-btn').contains(e.target)) {
      audioPopover.classList.remove('open');
    }
    const streamPop = document.getElementById('stream-popover');
    if (!streamPop.contains(e.target) && !document.getElementById('live-pill').contains(e.target)) {
      streamPop.classList.remove('open');
    }
  });

  genTabs.addEventListener('click', (e) => {
    const b = getBubble(state.detailBubbleId);
    if (!b) return;
    const close = e.target.closest('[data-close]');
    if (close) {
      e.stopPropagation();
      closeTab(b, close.dataset.close);
      return;
    }
    const lens = e.target.closest('.lens');
    if (lens) {
      if (lens.dataset.tab === state.detailViewId) return;
      state.detailViewId = lens.dataset.tab;
      state.boardEnter = true;
      state.bridgePulse = 1;
      renderGenerativePanel();
    }
  });

  const boardDrag = { el: null, sx: 0, sy: 0, ox: 0, oy: 0, moved: false, justDragged: false };
  genBody.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    const card = e.target.closest('.board-card');
    if (!card || card.classList.contains('card-interactive') || e.target.closest('button, input, select, textarea, a, iframe')) {
      return;
    }
    Object.assign(boardDrag, {
      el: card,
      sx: e.clientX,
      sy: e.clientY,
      ox: parseFloat(card.style.left) || 0,
      oy: parseFloat(card.style.top) || 0,
      moved: false,
    });
    card.setPointerCapture(e.pointerId);
  });
  genBody.addEventListener('pointermove', (e) => {
    const d = boardDrag;
    if (!d.el) return;
    const dx = e.clientX - d.sx;
    const dy = e.clientY - d.sy;
    if (!d.moved && Math.hypot(dx, dy) < 5) return;
    if (!d.moved) {
      d.moved = true;
      d.el.classList.remove('enter');
      d.el.classList.add('dragging');
    }
    const canvas = d.el.parentElement;
    const maxX = canvas.clientWidth - d.el.offsetWidth;
    d.el.style.left = `${Math.max(-12, Math.min(maxX + 12, d.ox + dx))}px`;
    d.el.style.top = `${Math.max(0, d.oy + dy)}px`;
  });
  const endBoardDrag = () => {
    const d = boardDrag;
    if (!d.el) return;
    if (d.moved) {
      const b = getBubble(state.detailBubbleId);
      const canvas = d.el.parentElement;
      d.el.classList.remove('dragging');
      if (b) {
        const cards = [...canvas.querySelectorAll('.board-card')];
        const key = (el) => {
          const cy = (parseFloat(el.style.top) || 0) + el.offsetHeight / 2;
          const cx = (parseFloat(el.style.left) || 0) + el.offsetWidth / 2;
          return Math.round(cy / 60) * 100000 + cx;
        };
        cards.sort((a, c) => key(a) - key(c));
        if (!b.boardOrder) b.boardOrder = {};
        b.boardOrder[state.detailViewId] = cards.map((el) => el.dataset.card);
        layoutBoard(b, state.detailViewId);
      }
      d.justDragged = true;
      setTimeout(() => {
        d.justDragged = false;
      }, 0);
    }
    d.el = null;
  };
  genBody.addEventListener('pointerup', endBoardDrag);
  genBody.addEventListener('pointercancel', endBoardDrag);

  genBody.addEventListener('click', (e) => {
    if (boardDrag.justDragged) return;
    const b = getBubble(state.detailBubbleId);
    if (!b) return;

    const apBtn = e.target.closest('[data-approve]');
    if (apBtn) {
      rpc
        .call('minosd.approval.resolve', {
          approval_id: apBtn.dataset.approve,
          confirm_token: apBtn.dataset.token,
          decision: apBtn.dataset.decision,
        })
        .then(() => showToast('Decisione registrata'))
        .catch((err) => showToast(err.message));
      return;
    }

    const open = e.target.closest('[data-open]');
    if (open) {
      openTab(b, open.dataset.open);
      renderGenerativePanel();
      showWhisper(`Nuova vista: ${tabLabel(b, state.detailViewId)}.`);
      return;
    }
    const go = e.target.closest('[data-goto]');
    if (go) {
      state.detailViewId = go.dataset.goto;
      state.boardEnter = true;
      renderGenerativePanel();
      return;
    }
    const tog = e.target.closest('[data-toggle]');
    if (tog) {
      const todos = b.todos || [];
      const t = todos.find((x) => x.id === tog.dataset.toggle);
      if (t) {
        t.done = !t.done;
        b.progress = Math.max(0.08, todos.filter((x) => x.done).length / Math.max(1, todos.length));
        state.bridgePulse = 0.7;
        if (t.daemonTaskId) {
          rpc.call('minosd.task.toggle', { task_id: t.daemonTaskId }).catch(() => {});
        }
        renderGenerativePanel();
        rebuildBubbleNodes();
      }
      return;
    }
    const pdfKey = e.target.closest('[data-pdf]');
    if (pdfKey) {
      state.pdfOpts[pdfKey.dataset.pdf] = !state.pdfOpts[pdfKey.dataset.pdf];
      state.bridgePulse = 0.8;
      renderGenerativePanel();
      return;
    }
    const act = e.target.closest('[data-action]');
    if (act) {
      const a = act.dataset.action;
      if (a === 'send-draft' && b.emails) {
        const sel = b.emails.find((m) => m.id === state.selectedMailId) || b.emails[0];
        sel.unread = false;
        b.progress = Math.min(1, b.progress + 0.14);
        addLog('user', `Risposta inviata a ${sel.sender} (${b.title}).`);
        showToast(`Risposta inviata a ${sel.sender}`);
        renderGenerativePanel();
      } else if (a === 'attach-chart' && b.chart) {
        showToast('Grafico allegato alla risposta');
        addLog('system', `Grafico “${b.chart.title}” allegato a ${b.title}.`);
      } else if (a === 'pdf-save' && b.pdf) {
        showToast(`Salvato ${b.pdf.filename.replace('.pdf', '_modificato.pdf')}`);
        addLog('system', `PDF modificato e pronto in ${b.title}.`);
      } else if (a === 'open-pdfcraft') {
        launchNativeAppInActiveActivity('pdfcraft', b.pdf?.filename || null, 'split_detail');
      } else if (a === 'copy-pdf-usb') {
        desktopSurfaces?.handleUsbCopy(b.pdf?.filename || 'Documento.pdf');
      }
      return;
    }
    const mail = e.target.closest('[data-mail]');
    if (mail) {
      state.selectedMailId = mail.dataset.mail;
      renderGenerativePanel();
    }
  });

  let boardResizeT = null;
  window.addEventListener('resize', () => {
    clearTimeout(boardResizeT);
    boardResizeT = setTimeout(() => {
      if (state.detailTargetMix > 0.5) renderGenerativePanel();
    }, 140);
  });

  document.getElementById('crumb-back').onclick = exitDetailMode;
  document.getElementById('live-pill').onclick = (e) => {
    e.stopPropagation();
    document.getElementById('stream-popover').classList.toggle('open');
  };
  document.getElementById('restore-all-btn').onclick = () => {
    currentRoom().bubbles.forEach((b) => {
      if (b.popped) {
        b.popped = false;
      }
    });
    rebuildBubbleNodes();
    renderHud();
    showToast('Tutte le attività ripristinate');
  };

  const toggleMic = () => (state.audio.listening ? stopVoice() : startVoice());
  horizonCoreEl.onclick = () => {
    toggleMic();
    omniInputEl.focus();
  };
  document.getElementById('mic-top-btn').onclick = toggleMic;

  omniInputEl.addEventListener('input', () => {
    updateHasTextClass();
    state.omniPulse = Math.min(1, state.omniPulse + 0.3);
    fpsGovernor.wake('typing', performance.now());
  });
  omniInputEl.addEventListener('focus', () => { state.omniFocused = true; });
  omniInputEl.addEventListener('blur', () => { state.omniFocused = false; });
  omniFormEl.addEventListener('mouseenter', () => { state.omniHovered = true; });
  omniFormEl.addEventListener('mouseleave', () => { state.omniHovered = false; });
  omniFormEl.onsubmit = (e) => {
    e.preventDefault();
    if (state.audio.listening) stopVoice();
    submitThought(omniInputEl.value);
  };

  document.querySelectorAll('.hint-chip').forEach((chip) => {
    chip.onclick = () => {
      if (state.audio.listening) stopVoice();
      startVoice(chip.dataset.phrase);
    };
  });

  document.getElementById('insp-btn').onclick = () => {
    const room = currentRoom();
    room.inspiration.launched = true;
    const t = getBubble(room.inspiration.targetId);
    if (t) {
      t.popped = false;
      t.status = 'background';
      t.statusLabel = 'In background';
      rebuildBubbleNodes();
    }
    renderHud();
    showToast('Avviato in background');
  };

  // Desktop Shell Guard: never let browser shortcuts (Ctrl+W, Ctrl+N, Ctrl+T, Ctrl+R, F5)
  // close or reload the desktop shell! Lock browser-reserved keys when in fullscreen/kiosk.
  if (typeof navigator !== 'undefined' && navigator.keyboard?.lock) {
    navigator.keyboard.lock(['KeyW', 'KeyN', 'KeyT', 'KeyR']).catch(() => {});
  }
  window.addEventListener('beforeunload', (e) => {
    if (!state.loggingOut) {
      e.preventDefault();
      e.returnValue = '';
    }
  });

  let spaceHeld = false;
  window.addEventListener(
    'keydown',
    (e) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey) {
        const k = e.key.toLowerCase();
        if (k === 'w') {
          e.preventDefault();
          e.stopPropagation();
          // Inside detail mode, Ctrl+W closes the current lens/tab instead of the shell.
          const cur = getBubble(state.detailBubbleId);
          if (cur && state.detailTargetMix > 0.5 && state.detailViewId) {
            closeTab(cur, state.detailViewId);
          }
          return;
        }
        if (k === 'n' || k === 't' || k === 'r') {
          e.preventDefault();
          e.stopPropagation();
          return;
        }
      }
      if (e.key === 'F5') {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
    },
    true
  );

  window.addEventListener('keydown', (e) => {
    // Protected Safe-Mode Factory Reset: Ctrl+Alt+R
    if (e.ctrlKey && e.altKey && (e.code === 'KeyR' || e.key.toLowerCase() === 'r')) {
      e.preventDefault();
      resetOriginalOrganicUi();
      return;
    }

    // Alt+1..9 lens quick switch
    if (e.altKey && !e.ctrlKey && !e.metaKey && /^Digit[1-9]$/.test(e.code)) {
      const b = getBubble(state.detailBubbleId);
      if (b && b.openTabs) {
        const target = b.openTabs[Number(e.code.slice(5)) - 1];
        if (target) {
          e.preventDefault();
          state.detailViewId = target;
          state.boardEnter = true;
          renderGenerativePanel();
        }
      }
      return;
    }

    const inInput =
      ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName) ||
      Boolean(document.activeElement?.isContentEditable);
    if ((e.metaKey || e.ctrlKey) && e.code === 'Space') {
      e.preventDefault();
      omniInputEl.focus();
      desktopSurfaces?.openLauncherDefault();
      return;
    }
    if (e.key === 'Escape') {
      if (desktopStore.settingsOpen) {
        desktopSurfaces?.closeSettings();
        return;
      }
      if (state.detailTargetMix > 0) exitDetailMode();
      if (state.audio.listening) stopVoice();
      closeAllPopovers();
      return;
    }
    const emptyInput = document.activeElement === omniInputEl && !omniInputEl.value;
    if ((!inInput || emptyInput) && e.code === 'Space' && !e.repeat && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      spaceHeld = true;
      startVoice();
      return;
    }
    if (!inInput && !e.metaKey && !e.ctrlKey && !e.altKey && e.key.length === 1 && /\p{L}/u.test(e.key)) {
      omniInputEl.focus();
      return;
    }
    if (!inInput && /^[1-5]$/.test(e.key)) {
      const b = currentRoom().bubbles.find((x) => x.slot === Number(e.key) - 1);
      if (b && !b.isEmpty && !b.popped) enterDetailMode(b.id);
    }
  });
  window.addEventListener('keyup', (e) => {
    if (e.code === 'Space' && spaceHeld) {
      spaceHeld = false;
      if (state.audio.listening && !state.audio.simulated) stopVoice();
    }
  });

  document.getElementById('clock').textContent = nowStr();
  setInterval(() => {
    document.getElementById('clock').textContent = nowStr();
  }, 15000);

  /* =====================================================================
     11. MAIN RENDER LOOP
     ===================================================================== */
  function frame(now) {
    requestAnimationFrame(frame);

    // Zero-GPU Blocky & Ordered Mode: skip WebGL, particle FX, and spatial springs completely!
    if (isOrderedMode()) {
      const dt = Math.min(0.05, (now - state.lastFrameTime) / 1000);
      state.lastFrameTime = now;
      if (state.audio.listening) updateAudio(dt);
      return;
    }

    if (!fpsGovernor.shouldRenderFrame(now)) return;

    const dt = Math.min(0.05, (now - state.lastFrameTime) / 1000);
    state.lastFrameTime = now;
    const t = (now - state.startTime) / 1000;

    state.mouse.x += (state.mouse.tx - state.mouse.x) * 0.08;
    state.mouse.y += (state.mouse.ty - state.mouse.y) * 0.08;
    state.omniPulse *= 0.9;
    const targetE = Math.min(
      1.2,
      (state.omniHovered ? 0.3 : 0) + (state.omniFocused ? 0.22 : 0) + (state.audio.listening ? 0.8 : 0) + state.omniPulse
    );
    state.omniEnergy += (targetE - state.omniEnergy) * 0.12;

    updateAudio(dt);
    computeLayout(t);

    if (gl && !useFallback2D && glProgram) {
      const dprX = glCanvas.width / Math.max(1, state.layout.w);
      const dprY = glCanvas.height / Math.max(1, state.layout.h);
      const H = glCanvas.height;

      gl.useProgram(glProgram);
      gl.uniform2f(glUniforms.u_res, glCanvas.width, glCanvas.height);
      gl.uniform1f(glUniforms.u_dpr, dprX);
      gl.uniform1f(glUniforms.u_time, t);
      gl.uniform2f(glUniforms.u_mouse, state.mouse.x, state.mouse.y);
      gl.uniform1f(glUniforms.u_audio, state.audio.smoothLevel);
      gl.uniform1f(glUniforms.u_detail, state.detailMix);

      const heroBubble = getBubble(state.detailBubbleId);
      const dc = heroBubble ? heroBubble.color : [0.16, 0.96, 0.72];
      gl.uniform3f(glUniforms.u_detailCol, dc[0], dc[1], dc[2]);
      gl.uniform2f(glUniforms.u_heroPos, state.layout.heroAnchor.x * dprX, H - state.layout.heroAnchor.y * dprY);
      gl.uniform1f(glUniforms.u_heroR, state.layout.heroAnchor.r * dprX);
      gl.uniform1f(glUniforms.u_panelX, state.layout.panelLeftX * dprX);

      const hub = state.layout.hub;
      gl.uniform3f(glUniforms.u_hub, hub.x * dprX, H - hub.y * dprY, hub.r * dprX);

      const ring = state.popShockwaves[0];
      if (ring) gl.uniform4f(glUniforms.u_ring, ring.x * dprX, H - ring.y * dprY, ring.r * dprX, ring.alpha);
      else gl.uniform4f(glUniforms.u_ring, 0, 0, 0, 0);

      gl.uniform4f(glUniforms.u_omniRect, 0, 0, 0, 0);
      gl.uniform1f(glUniforms.u_omniEnergy, state.omniEnergy);
      gl.uniform1i(glUniforms.u_preset, state.shaderPresetIdx);
      gl.uniform1f(glUniforms.u_isLight, state.isLightTheme);
      gl.uniform3f(glUniforms.u_bgCustom, state.bgCustomVec[0], state.bgCustomVec[1], state.bgCustomVec[2]);
      gl.uniform1f(glUniforms.u_clusterMix, state.clusterMix);

      for (let i = 0; i < 5; i++) {
        const b = state.layout.bubbles[i];
        if (!b) continue;
        gl.uniform4f(glUniforms.bubbles[i], (b.gx ?? b.x) * dprX, H - (b.gy ?? b.y) * dprY, b.r * dprX, b.active);
        gl.uniform3f(glUniforms.colors[i], b.color[0], b.color[1], b.color[2]);
        gl.uniform1f(glUniforms.focus[i], b.focus);
        gl.uniform1f(glUniforms.hover[i], b.hovered);
        gl.uniform1f(glUniforms.bands[i], state.audio.bands[i] || 0);
      }

      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      renderFx(t);
    } else {
      renderFallback2D();
    }

    updatePopHold(now);
    renderBoardThreads(now);
    renderFocusRing();
    renderThoughts(now);
    syncDomPositions();
  }

  genBody.addEventListener('dragstart', (e) => {
    const dragCard = e.target.closest('[data-drag-file]');
    if (dragCard) {
      e.dataTransfer?.setData('text/minos-file-path', dragCard.dataset.dragFile);
      e.dataTransfer?.setData('text/plain', dragCard.dataset.dragFile);
    }
  });

  desktopSurfaces = initDesktopSurfaces({
    desktopStore,
    rpc,
    getProfile: () => profileEngine.getProfile(),
    studioPresets: STUDIO_PRESETS,
    applyUiAdaptation,
    updateCosmicTheme,
    resetOriginalOrganicUi,
    rollbackUi: () => rpc.call('minosd.ui.rollback', {}).then(() => showToast('Modifica UI annullata')),
    canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
    getSnapshot: () => state.snapshot,
    onAppearanceModeChanged: (nextMode) => {
      if (nextMode === 'ordered') {
        bubbleEls.forEach((el) => {
          el.style.width = '';
          el.style.height = '';
          el.style.transform = '';
          el.style.opacity = '';
          el.style.pointerEvents = '';
        });
        fxCtx.clearRect(0, 0, state.layout.w, state.layout.h);
        syncDomPositions();
      } else {
        fpsGovernor.wake('appearance-organic', performance.now());
        computeLayout((performance.now() - state.startTime) / 1000);
        syncDomPositions();
      }
      renderHud();
      if (state.detailBubbleId) renderGenerativePanel();
    },
    launchNativeAppInActiveActivity,
    setNativeAppSlot,
    closeNativeAppInActivity,
    rerenderStage: () => {
      if (state.detailTargetMix > 0.5) renderGenerativePanel();
    },
    showToast,
    closeHostPopovers: () => {
      roomPopover.classList.remove('open');
      networkPopover?.classList.remove('open');
      devicesPopover?.classList.remove('open');
      audioPopover?.classList.remove('open');
      document.getElementById('stream-popover').classList.remove('open');
      document.getElementById('sediment-popover').classList.remove('open');
    },
    omniInputEl,
    submitAiPrompt: (p) => submitThought(p),
  });

  rebuildBubbleNodes();
  renderHud();
  computeLayout(0);
  syncDomPositions();
  requestAnimationFrame(frame);

  rpc.subscribe((snapshot, mode) => {
    state.transportMode = mode;
    syncFromDaemonSnapshot(snapshot);
  });
  await rpc.connect();
  startNativeStage({ rpc, getView: visibleNativeApps });
  refreshDesktopCatalogs();
  refreshSystemStatus();
  setInterval(() => {
    refreshDesktopCatalogs();
    refreshSystemStatus();
  }, 15000);
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', () => bootAgentShell());
  } else {
    bootAgentShell();
  }
}
