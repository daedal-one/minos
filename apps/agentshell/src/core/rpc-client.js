/**
 * MinOS AgentShell — `minosd` (`minosd/v1`) WebSocket + HTTP JSON-RPC 2.0 Client
 * & Full Offline Simulator Fallback (`file://` / disconnected kiosk mode).
 */

import {
  applyUiProfilePatch,
  cloneUiProfile,
  createDefaultUiProfile,
  ERR_ROLLBACK_EMPTY,
  GuardrailViolationError,
  parseNaturalUiIntent,
  validateUiProfile,
} from '../adaptation/profile-engine.js';
import { establishUiSession, loadUiToken, uiAuthHeaders } from './ui-session.js';

export const PROTOCOL_VERSION = 'minosd/v1';
export const POP_UNDO_WINDOW_MS = 8000;

export const ERR_NOT_FOUND = -32001;
export const ERR_POP_EXPIRED = -32002;
export const ERR_APPROVAL_TOKEN_INVALID = -32005;

// ============================================================================
// FocusGovernor (matching `crates/minos-harness/src/governor.rs`)
// ============================================================================

export function tierForFocus(focusPct) {
  const pct = Math.max(0, Math.min(100, Math.round(Number(focusPct) || 0)));
  if (pct === 0) return 'suspended';
  if (pct <= 14) return 'local';
  if (pct <= 39) return 'fast';
  return 'frontier';
}

export function rebalanceRoomFocus(bubbles, roomId, targetBubbleId, nextFocusPct) {
  const clamped = Math.max(0, Math.min(100, Math.round(Number(nextFocusPct) || 0)));
  const activeInRoom = bubbles.filter((b) => b.room_id === roomId && !b.archived);
  const target = activeInRoom.find((b) => b.bubble_id === targetBubbleId);
  if (!target) return;

  target.focus_pct = clamped;
  target.model_tier = tierForFocus(clamped);

  const others = activeInRoom.filter((b) => b.bubble_id !== targetBubbleId);
  const othersSum = others.reduce((acc, b) => acc + (b.focus_pct || 0), 0);
  const maxRemaining = 100 - clamped;

  if (othersSum > maxRemaining && others.length > 0) {
    if (maxRemaining <= 0) {
      for (const o of others) {
        o.focus_pct = 0;
        o.model_tier = 'suspended';
      }
    } else {
      let distributed = 0;
      others.forEach((o, i) => {
        if (i === others.length - 1) {
          o.focus_pct = Math.max(0, maxRemaining - distributed);
        } else {
          const scaled = Math.floor(((o.focus_pct || 0) * maxRemaining) / othersSum);
          o.focus_pct = scaled;
          distributed += scaled;
        }
        o.model_tier = tierForFocus(o.focus_pct);
      });
    }
  }
}

// ============================================================================
// Seeded Offline `DaemonStateSnapshot` (`workspace`, `lavoro`, `personale`)
// ============================================================================

export function createSeedSnapshot(nowMs = Date.now()) {
  const uiProfile = createDefaultUiProfile();
  return {
    protocol_version: PROTOCOL_VERSION,
    revision: 1,
    timestamp_ms: nowMs,
    active_room_id: 'workspace',
    focused_bubble_id: 'email-davide',
    rooms: [
      {
        room_id: 'workspace',
        title: 'Workspace',
        icon: 'sparkles',
        working_dir: '/uxp/me/home/minos/workspace',
        default_rid_scope: ['ux://me/home/minos/workspace'],
        active_lens_id: 'lns_davide_emails',
        perspective_name: 'organic-focus',
        created_at_ms: nowMs,
      },
      {
        room_id: 'lavoro',
        title: 'Lavoro',
        icon: 'briefcase',
        working_dir: '/uxp/me/home/minos/lavoro',
        default_rid_scope: ['ux://me/home/lavoro'],
        active_lens_id: 'lns_minos_todo',
        perspective_name: null,
        created_at_ms: nowMs,
      },
      {
        room_id: 'personale',
        title: 'Personale',
        icon: 'sun',
        working_dir: '/uxp/me/home/minos/personale',
        default_rid_scope: ['ux://me/home/personale'],
        active_lens_id: 'lns_reading_pdf',
        perspective_name: null,
        created_at_ms: nowMs,
      },
    ],
    bubbles: [
      {
        bubble_id: 'email-davide',
        room_id: 'workspace',
        title: 'Email Davide',
        subtitle: 'Sintesi thread Q1, allegato PDF & bozza risposta',
        status: 'idle',
        focus_pct: 45,
        model_tier: 'frontier',
        harness: 'claude-code',
        archived: false,
        residency: { tier: 'active', slot_index: 0, pinned: true },
        lease_ids: ['lease_workspace_davide_01'],
        pty_ids: [],
        lens_ids: [
          'lns_davide_emails',
          'lns_davide_todo',
          'lns_davide_chart',
          'lns_davide_pdf',
        ],
        active_lens_id: 'lns_davide_emails',
        messages: [
          {
            message_id: 'msg_seed_email_davide',
            role: 'assistant',
            content:
              "Ho preparato il contesto completo per l'email di Davide: thread Q1, 2 azioni prioritarie, grafico SLA QueryEngine e PDF annotato a pagina 3.",
            timestamp_ms: nowMs - 120000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/workspace/email-davide/workspace',
        created_at_ms: nowMs - 600000,
        last_active_at_ms: nowMs,
      },
      {
        bubble_id: 'query-engine',
        room_id: 'workspace',
        title: 'QueryEngine',
        subtitle: 'Benchmark latenza ibrida BM25+Dense (p95 11.9 ms)',
        status: 'idle',
        focus_pct: 30,
        model_tier: 'fast',
        harness: 'codex',
        archived: false,
        residency: { tier: 'active', slot_index: 1, pinned: false },
        lease_ids: ['lease_workspace_sb_02'],
        pty_ids: [],
        lens_ids: ['lns_query-engine_chart'],
        active_lens_id: 'lns_query-engine_chart',
        messages: [
          {
            message_id: 'msg_seed_query-engine',
            role: 'assistant',
            content:
              'Benchmark completati: la pipeline ibrida BM25+Dense riduce la latenza p99 da 29.4 ms a 18.2 ms su shard-4.',
            timestamp_ms: nowMs - 180000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/workspace/query-engine/workspace',
        created_at_ms: nowMs - 540000,
        last_active_at_ms: nowMs - 60000,
      },
      {
        bubble_id: 'report-vocali',
        room_id: 'workspace',
        title: 'Report vocali',
        subtitle: 'Trascrizione & digest note vocali giornaliere',
        status: 'idle',
        focus_pct: 15,
        model_tier: 'fast',
        harness: 'gemini',
        archived: false,
        residency: { tier: 'active', slot_index: 2, pinned: false },
        lease_ids: ['lease_workspace_voc_03'],
        pty_ids: [],
        lens_ids: [],
        active_lens_id: null,
        messages: [
          {
            message_id: 'msg_seed_report_vocali',
            role: 'assistant',
            content: '3 report vocali sintetizzati e collegati ai task della stanza Workspace.',
            timestamp_ms: nowMs - 240000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/workspace/report-vocali/workspace',
        created_at_ms: nowMs - 480000,
        last_active_at_ms: nowMs - 120000,
      },
      {
        bubble_id: 'indexer',
        room_id: 'workspace',
        title: 'Indexer',
        subtitle: 'Monitoraggio background pipeline & indicizzazione',
        status: 'idle',
        focus_pct: 10,
        model_tier: 'local',
        harness: 'dsh',
        archived: false,
        residency: { tier: 'active', slot_index: 3, pinned: false },
        lease_ids: ['lease_workspace_wol_04'],
        pty_ids: [],
        lens_ids: [],
        active_lens_id: null,
        messages: [
          {
            message_id: 'msg_seed_indexer',
            role: 'assistant',
            content: "Indicizzazione incrementale Indexer attiva in modalità Local (batching 5m).",
            timestamp_ms: nowMs - 300000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/workspace/indexer/workspace',
        created_at_ms: nowMs - 420000,
        last_active_at_ms: nowMs - 180000,
      },
      {
        bubble_id: 'archivio-q4-workspace',
        room_id: 'workspace',
        title: 'Retrospettiva Q4',
        subtitle: 'Note strategiche archiviate in Sediment',
        status: 'completed',
        focus_pct: 0,
        model_tier: 'suspended',
        harness: 'mock',
        archived: true,
        residency: {
          tier: 'sediment',
          archived_at_ms: nowMs - 3600000,
          reason: 'user_archived',
        },
        lease_ids: [],
        pty_ids: [],
        lens_ids: [],
        active_lens_id: null,
        messages: [
          {
            message_id: 'msg_seed_q4',
            role: 'assistant',
            content: 'Sintesi Q4 archiviata nel Sediment della stanza Workspace.',
            timestamp_ms: nowMs - 3600000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/workspace/archivio-q4-workspace/workspace',
        created_at_ms: nowMs - 7200000,
        last_active_at_ms: nowMs - 3600000,
      },
      {
        bubble_id: 'minos-fabric',
        room_id: 'lavoro',
        title: 'MinOS UXP Fabric',
        subtitle: 'minosd dual-transport & GuardrailValidator',
        status: 'idle',
        focus_pct: 65,
        model_tier: 'frontier',
        harness: 'claude-code',
        archived: false,
        residency: { tier: 'active', slot_index: 0, pinned: true },
        lease_ids: ['lease_lav_minos_01'],
        pty_ids: [],
        lens_ids: ['lns_minos_todo'],
        active_lens_id: 'lns_minos_todo',
        messages: [
          {
            message_id: 'msg_seed_minos_fabric',
            role: 'assistant',
            content: 'Sessione architetturale MinOS pronta (`minosd.sock` + `127.0.0.1:4319`).',
            timestamp_ms: nowMs - 90000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/lavoro/minos-fabric/workspace',
        created_at_ms: nowMs - 500000,
        last_active_at_ms: nowMs - 90000,
      },
      {
        bubble_id: 'cosmic-hud',
        room_id: 'lavoro',
        title: 'COSMIC HUD & Applet',
        subtitle: 'WorkingOrb, lease minting & middle-click Panic Revoke',
        status: 'idle',
        focus_pct: 35,
        model_tier: 'fast',
        harness: 'opencode',
        archived: false,
        residency: { tier: 'active', slot_index: 1, pinned: false },
        lease_ids: ['lease_lav_hud_02'],
        pty_ids: [],
        lens_ids: [],
        active_lens_id: null,
        messages: [
          {
            message_id: 'msg_seed_cosmic_hud',
            role: 'assistant',
            content: 'Sincronizzazione `minos-launcher` e `cosmic-applet-uxp` verificata.',
            timestamp_ms: nowMs - 150000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/lavoro/cosmic-hud/workspace',
        created_at_ms: nowMs - 400000,
        last_active_at_ms: nowMs - 150000,
      },
      {
        bubble_id: 'letture-calme',
        room_id: 'personale',
        title: 'Letture & Paper',
        subtitle: 'Annotazioni Calm Computing & design spaziale',
        status: 'idle',
        focus_pct: 50,
        model_tier: 'frontier',
        harness: 'gemini',
        archived: false,
        residency: { tier: 'active', slot_index: 0, pinned: true },
        lease_ids: ['lease_pers_read_01'],
        pty_ids: [],
        lens_ids: ['lns_reading_pdf'],
        active_lens_id: 'lns_reading_pdf',
        messages: [
          {
            message_id: 'msg_seed_letture',
            role: 'assistant',
            content: 'Documento `Calm Computing Notes.pdf` aperto alla prima pagina.',
            timestamp_ms: nowMs - 200000,
          },
        ],
        workspace_dir: '/uxp/me/home/minos/personale/letture-calme/workspace',
        created_at_ms: nowMs - 300000,
        last_active_at_ms: nowMs - 200000,
      },
    ],
    tasks: [
      {
        task_id: 'tsk_davide_1',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Rispondere a Davide con tabella SLA QueryEngine aggiornata',
        notes: 'Includere confronto p95/p99 W1-W4',
        status: 'in_progress',
        priority: 'high',
        updated_at_ms: nowMs,
      },
      {
        task_id: 'tsk_davide_2',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Verificare note PDF pagina 3 prima della call',
        notes: null,
        status: 'todo',
        priority: 'normal',
        updated_at_ms: nowMs,
      },
      {
        task_id: 'tsk_sb_1',
        room_id: 'workspace',
        bubble_id: 'query-engine',
        title: 'Validare indice HNSW shard-4 sotto carico concorrente',
        notes: null,
        status: 'in_progress',
        priority: 'high',
        updated_at_ms: nowMs,
      },
      {
        task_id: 'tsk_vocali_1',
        room_id: 'workspace',
        bubble_id: 'report-vocali',
        title: 'Trascrivere e sintetizzare 3 memo vocali mattutini',
        notes: null,
        status: 'done',
        priority: 'normal',
        updated_at_ms: nowMs,
      },
      {
        task_id: 'tsk_minos_1',
        room_id: 'lavoro',
        bubble_id: 'minos-fabric',
        title: 'Verificare dual-transport minosd.sock + 127.0.0.1:4319',
        notes: null,
        status: 'in_progress',
        priority: 'critical',
        updated_at_ms: nowMs,
      },
    ],
    lenses: [
      {
        lens_id: 'lns_davide_emails',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Thread Email Davide (Q1 Roadmap)',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'emails',
          props: {
            unread_count: 2,
            messages: [
              {
                id: 'em-1',
                from: 'Davide Conti <alex@example.com>',
                subject: 'Allineamento milestone QueryEngine & SLA Q1',
                snippet: 'Ho allegato il PDF con i benchmark p99 e la checklist di rilascio.',
                priority: 'high',
              },
              {
                id: 'em-2',
                from: 'Elena Rostova <sam@example.com>',
                subject: 'Re: Allineamento milestone QueryEngine & SLA Q1',
                snippet: "Confermo che l'isolamento SEP-1865 views.localhost è attivo.",
                priority: 'normal',
              },
            ],
          },
        },
      },
      {
        lens_id: 'lns_davide_todo',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Azioni Email Davide',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'todo',
          props: { filter_bubble: 'email-davide' },
        },
      },
      {
        lens_id: 'lns_davide_chart',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Impatto SLA & Budget Q1',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'chart',
          props: {
            unit: 'ms',
            labels: ['W1', 'W2', 'W3', 'W4'],
            series: [
              { name: 'Target SLA', values: [25.0, 25.0, 20.0, 20.0] },
              { name: 'Measured p95', values: [22.4, 19.8, 17.1, 14.6] },
            ],
          },
        },
      },
      {
        lens_id: 'lns_davide_pdf',
        room_id: 'workspace',
        bubble_id: 'email-davide',
        title: 'Allegato: System-Q1-Architecture.pdf',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'pdf',
          props: {
            rid: 'ux://me/home/workspace/docs/System-Q1-Architecture.pdf',
            pages: 12,
            active_page: 3,
            highlights: [
              'Sezione 3: Latenza QueryEngine < 15ms p95',
              'Sezione 5: Rollout graduale su Indexer e Report vocali',
            ],
          },
        },
      },
      {
        lens_id: 'lns_query-engine_chart',
        room_id: 'workspace',
        bubble_id: 'query-engine',
        title: 'QueryEngine Latency Benchmarks',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'chart',
          props: {
            unit: 'ms',
            labels: ['p50', 'p90', 'p95', 'p99'],
            series: [
              { name: 'Hybrid BM25+Dense', values: [3.2, 8.4, 11.9, 18.2] },
              { name: 'Baseline Dense', values: [6.1, 14.5, 19.7, 29.4] },
            ],
          },
        },
      },
      {
        lens_id: 'lns_minos_todo',
        room_id: 'lavoro',
        bubble_id: 'minos-fabric',
        title: 'MinOS Core Checklist',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'todo',
          props: { filter_bubble: 'minos-fabric' },
        },
      },
      {
        lens_id: 'lns_reading_pdf',
        room_id: 'personale',
        bubble_id: 'letture-calme',
        title: 'Calm Computing Notes.pdf',
        opened_at_ms: nowMs,
        spec: {
          kind: 'catalog',
          catalog_kind: 'pdf',
          props: {
            rid: 'ux://me/home/personale/calm-computing.pdf',
            pages: 24,
            active_page: 1,
            highlights: ['Calm Technology: informazione in periferia e al centro solo quando serve.'],
          },
        },
      },
    ],
    approvals: [],
    ptys: [],
    active_leases: [
      {
        lease_id: 'lease_workspace_davide_01',
        holder: 'agent:email-davide (claude-code)',
        domains: ['pim', 'craft'],
        rid_prefixes: ['ux://me/home/minos/workspace'],
        expires_at_ms: nowMs + 86400000,
      },
      {
        lease_id: 'lease_workspace_sb_02',
        holder: 'agent:query-engine (codex)',
        domains: ['fabric', 'craft'],
        rid_prefixes: ['ux://me/home/minos/workspace'],
        expires_at_ms: nowMs + 86400000,
      },
      {
        lease_id: 'lease_workspace_voc_03',
        holder: 'agent:report-vocali (gemini)',
        domains: ['pim'],
        rid_prefixes: ['ux://me/home/minos/workspace'],
        expires_at_ms: nowMs + 86400000,
      },
      {
        lease_id: 'lease_workspace_wol_04',
        holder: 'agent:indexer (dsh)',
        domains: ['fabric'],
        rid_prefixes: ['ux://me/home/minos/workspace'],
        expires_at_ms: nowMs + 86400000,
      },
    ],
    focus_governor: {
      focus_pct: 60,
      active_tier: 'frontier',
      default_harness: 'claude-code',
    },
    pop_snapshots: [],
    pop_undo_buffer: [],
    ui_profile: uiProfile,
    ui_revision: 1,
    ui_history: {
      ui_revision: 1,
      can_rollback: false,
      entries: [],
    },
  };
}

export function normalizeSnapshot(raw, fallbackUiHistory = null) {
  if (!raw || typeof raw !== 'object') return createSeedSnapshot();
  const snap = { ...raw };
  const pops = snap.pop_snapshots || snap.pop_undo_buffer || [];
  snap.pop_snapshots = pops;
  snap.pop_undo_buffer = pops;

  const uiRev = snap.ui_revision ?? snap.ui_history?.ui_revision ?? 1;
  snap.ui_revision = uiRev;
  const entries = snap.ui_history?.entries || fallbackUiHistory?.entries || [];
  snap.ui_history = {
    ui_revision: uiRev,
    can_rollback: Boolean(snap.ui_history?.can_rollback ?? (uiRev > 1 && entries.length > 0)),
    entries,
  };

  if (!Array.isArray(snap.rooms)) snap.rooms = [];
  if (!Array.isArray(snap.bubbles)) snap.bubbles = [];
  if (!Array.isArray(snap.tasks)) snap.tasks = [];
  if (!Array.isArray(snap.lenses)) snap.lenses = [];
  if (!Array.isArray(snap.approvals)) snap.approvals = [];
  if (!Array.isArray(snap.active_leases)) snap.active_leases = [];
  if (!snap.ui_profile) snap.ui_profile = createDefaultUiProfile();

  return snap;
}

function encodeBase64Utf8(str) {
  if (typeof Buffer !== 'undefined') {
    return Buffer.from(str, 'utf8').toString('base64');
  }
  const bytes = new TextEncoder().encode(str);
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

function decodeBase64Utf8(b64) {
  if (!b64) return '';
  if (typeof Buffer !== 'undefined') {
    return Buffer.from(b64, 'base64').toString('utf8');
  }
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder().decode(bytes);
}

function randomHexId(prefix, bytesLen = 6) {
  let out = '';
  for (let i = 0; i < bytesLen * 2; i++) {
    out += Math.floor(Math.random() * 16).toString(16);
  }
  return `${prefix}_${out}`;
}

// ============================================================================
// In-Memory Offline `minosd` Simulator (`file://` & Disconnected Fallback)
// ============================================================================

export class OfflineMinosdSimulator {
  constructor({ nowFn = () => Date.now(), onEvent = null } = {}) {
    this.nowFn = nowFn;
    this.onEvent = onEvent;
    this.state = createSeedSnapshot(this.nowFn());
    this._popVault = new Map(); // bubble_id -> { bubble, lenses, summary }
    this._uiSnapshots = []; // Array<{ ui_revision, actor, reason, timestamp_ms, previous_profile }>
    this._ptyBuffers = new Map(); // pty_id -> { text, seq_bytes, cols, rows, workspace_dir, bubble_id }
    this._traces = new Map(); // bubble_id -> Array<TraceEvent>

    for (const b of this.state.bubbles) {
      this._traces.set(b.bubble_id, [
        {
          seq: 1,
          timestamp_ms: this.nowFn() - 45000,
          bubble_id: b.bubble_id,
          kind: 'session.ready',
          harness: b.harness,
          model_tier: b.model_tier,
          summary: `Sessione ${b.title} inizializzata (${b.harness} · ${b.model_tier})`,
        },
      ]);
    }
  }

  _bumpRevision() {
    this.state.revision += 1;
    this.state.timestamp_ms = this.nowFn();
    return this.state.revision;
  }

  _emit(type, topic, data = {}, extraRoot = {}) {
    if (typeof this.onEvent !== 'function') return;
    const rev = this.state.revision;
    const ts = this.nowFn();
    this.onEvent({
      jsonrpc: '2.0',
      method: 'minosd.event',
      type,
      event: type,
      topic,
      revision: rev,
      timestamp_ms: ts,
      data,
      ...extraRoot,
    });
  }

  _pruneExpiredPops() {
    const now = this.nowFn();
    for (const [bid, entry] of this._popVault.entries()) {
      if (entry.summary.expires_at_ms <= now) {
        this._popVault.delete(bid);
      }
    }
    const activeSummaries = [...this._popVault.values()].map((v) => ({ ...v.summary }));
    this.state.pop_snapshots = activeSummaries;
    this.state.pop_undo_buffer = activeSummaries;
  }

  _enforceBubbleCapacity(roomId) {
    const maxActive = this.state.ui_profile.layout.max_active_bubbles || 5;
    const activeInRoom = this.state.bubbles.filter(
      (b) => b.room_id === roomId && !b.archived
    );
    const evicted = [];

    if (activeInRoom.length > maxActive) {
      const candidates = [...activeInRoom].sort((a, b) => {
        if (a.bubble_id === this.state.focused_bubble_id) return 1;
        if (b.bubble_id === this.state.focused_bubble_id) return -1;
        return (a.focus_pct || 0) - (b.focus_pct || 0);
      });

      while (
        this.state.bubbles.filter((b) => b.room_id === roomId && !b.archived).length > maxActive &&
        candidates.length > 0
      ) {
        const victim = candidates.shift();
        if (!victim) break;
        victim.archived = true;
        victim.focus_pct = 0;
        victim.model_tier = 'suspended';
        victim.residency = {
          tier: 'sediment',
          archived_at_ms: this.nowFn(),
          reason: 'capacity_overflow',
        };
        evicted.push(victim.bubble_id);
      }
    }

    // Re-index active slots
    this.state.bubbles
      .filter((b) => b.room_id === roomId && !b.archived)
      .forEach((b, idx) => {
        b.residency = {
          tier: 'active',
          slot_index: idx,
          pinned: Boolean(b.residency?.pinned && idx === 0),
        };
      });

    return evicted;
  }

  _pushTrace(bubbleId, kind, summary, extra = {}) {
    const list = this._traces.get(bubbleId) || [];
    const ev = {
      seq: list.length + 1,
      timestamp_ms: this.nowFn(),
      bubble_id: bubbleId,
      kind,
      summary,
      ...extra,
    };
    list.push(ev);
    this._traces.set(bubbleId, list);
    this._emit('trace.event', 'trace', ev);
    return ev;
  }

  getSnapshot() {
    this._pruneExpiredPops();
    return JSON.parse(JSON.stringify(this.state));
  }

  async dispatch(method, params = {}) {
    this._pruneExpiredPops();
    const now = this.nowFn();

    switch (method) {
      case 'minosd.ping':
      case 'minosd.health':
      case 'minosd.status':
        return {
          ok: true,
          protocol: PROTOCOL_VERSION,
          revision: this.state.revision,
          ui_revision: this.state.ui_revision,
          active_room_id: this.state.active_room_id,
          focused_bubble_id: this.state.focused_bubble_id,
        };

      case 'minosd.subscribe':
        return {
          subscription_id: `sub_offline_${this.state.revision}`,
          current_revision: this.state.revision,
        };

      case 'minosd.state.get':
        return this.getSnapshot();

      case 'minosd.room.list':
        return { rooms: JSON.parse(JSON.stringify(this.state.rooms)) };

      case 'minosd.room.switch': {
        const roomId = String(params.room_id || '').trim();
        if (!roomId) throw this._rpcErr(-32602, "missing required field 'room_id'");
        let room = this.state.rooms.find((r) => r.room_id === roomId);
        if (!room && params.create_if_missing) {
          room = {
            room_id: roomId.toLowerCase().replace(/[^a-z0-9_-]/g, '-'),
            title: params.title || roomId,
            icon: 'sparkles',
            working_dir: params.working_dir || `/uxp/me/home/minos/${roomId}`,
            default_rid_scope: [`ux://me/home/minos/${roomId}`],
            active_lens_id: null,
            perspective_name: null,
            created_at_ms: now,
          };
          this.state.rooms.push(room);
        }
        if (!room) throw this._rpcErr(ERR_NOT_FOUND, `room '${roomId}' not found`);
        this.state.active_room_id = room.room_id;
        const firstBubble = this.state.bubbles.find(
          (b) => b.room_id === room.room_id && !b.archived
        );
        this.state.focused_bubble_id = firstBubble ? firstBubble.bubble_id : null;
        this._bumpRevision();
        this._emit('state.updated', 'state', { active_room_id: room.room_id });
        return {
          revision: this.state.revision,
          active_room_id: this.state.active_room_id,
          focused_bubble_id: this.state.focused_bubble_id,
          room: { ...room },
        };
      }

      case 'minosd.bubble.create': {
        const title = String(params.title || '').trim();
        if (!title) throw this._rpcErr(-32602, "missing required field 'title'");
        const roomId = params.room_id || this.state.active_room_id;
        const focusPct =
          params.focus_pct !== undefined
            ? Math.max(0, Math.min(100, Number(params.focus_pct)))
            : 25;
        const harness = params.harness || 'claude-code';
        const bubbleId = randomHexId('bub', 4);
        const promptText = params.prompt || params.initial_prompt || '';

        const bubble = {
          bubble_id: bubbleId,
          room_id: roomId,
          title,
          subtitle: params.subtitle || (promptText ? promptText.slice(0, 64) : 'Nuova sessione attiva'),
          status: 'idle',
          focus_pct: focusPct,
          model_tier: tierForFocus(focusPct),
          harness,
          archived: false,
          residency: { tier: 'active', slot_index: 0, pinned: false },
          lease_ids: [`lease_${bubbleId}`],
          pty_ids: [],
          lens_ids: [],
          active_lens_id: null,
          messages: [
            {
              message_id: randomHexId('msg', 4),
              role: 'assistant',
              content: promptText
                ? `Sessione "${title}" avviata. Elaboro: "${promptText}"`
                : `Bolla "${title}" pronta nello spazio ${roomId.toUpperCase()}.`,
              timestamp_ms: now,
            },
          ],
          workspace_dir: `/uxp/me/home/minos/${roomId}/${bubbleId}/workspace`,
          created_at_ms: now,
          last_active_at_ms: now,
        };

        this.state.bubbles.unshift(bubble);
        this.state.active_leases.push({
          lease_id: `lease_${bubbleId}`,
          holder: `agent:${bubbleId} (${harness})`,
          domains: ['pim', 'craft'],
          rid_prefixes: [`ux://me/home/minos/${roomId}`],
          expires_at_ms: now + 86400000,
        });
        rebalanceRoomFocus(this.state.bubbles, roomId, bubbleId, focusPct);
        if (params.focus !== false) {
          this.state.focused_bubble_id = bubbleId;
        }
        const evicted = this._enforceBubbleCapacity(roomId);
        this._pushTrace(bubbleId, 'bubble.created', `Creata bolla "${title}" (${focusPct}%)`);
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bubbleId, evicted });
        this._emit('state.updated', 'state', { bubble_id: bubbleId });

        return {
          revision: this.state.revision,
          bubble_id: bubbleId,
          evicted_to_sediment: evicted[0] || null,
          evicted_bubble_ids: evicted,
          bubble: JSON.parse(JSON.stringify(bubble)),
        };
      }

      case 'minosd.bubble.focus': {
        const bid = params.bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
        if (bubble.archived) {
          bubble.archived = false;
          if (bubble.focus_pct === 0) {
            bubble.focus_pct = 20;
            bubble.model_tier = tierForFocus(20);
          }
        }
        if (params.focus_pct !== undefined) {
          rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, params.focus_pct);
        }
        this.state.active_room_id = bubble.room_id;
        this.state.focused_bubble_id = bid;
        bubble.last_active_at_ms = now;
        const evicted = this._enforceBubbleCapacity(bubble.room_id);
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid });
        this._emit('state.updated', 'state', { focused_bubble_id: bid });
        return {
          revision: this.state.revision,
          focused_bubble_id: bid,
          evicted_bubble_ids: evicted,
          bubble: JSON.parse(JSON.stringify(bubble)),
        };
      }

      case 'minosd.bubble.archive': {
        const bid = params.bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
        bubble.archived = true;
        bubble.focus_pct = 0;
        bubble.model_tier = 'suspended';
        bubble.residency = {
          tier: 'sediment',
          archived_at_ms: now,
          reason: 'user_archived',
        };
        if (this.state.focused_bubble_id === bid) {
          const next = this.state.bubbles.find(
            (b) => b.room_id === bubble.room_id && !b.archived
          );
          this.state.focused_bubble_id = next ? next.bubble_id : null;
        }
        this._enforceBubbleCapacity(bubble.room_id);
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid, archived: true });
        this._emit('state.updated', 'state', { bubble_id: bid });
        return {
          revision: this.state.revision,
          bubble_id: bid,
          archived: true,
          residency: bubble.residency,
        };
      }

      case 'minosd.bubble.unarchive': {
        const bid = params.bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
        bubble.archived = false;
        const restoredPct = bubble.focus_pct > 0 ? bubble.focus_pct : 20;
        rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, restoredPct);
        this.state.focused_bubble_id = bid;
        const evicted = this._enforceBubbleCapacity(bubble.room_id);
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid, archived: false });
        this._emit('state.updated', 'state', { bubble_id: bid });
        return {
          revision: this.state.revision,
          bubble_id: bid,
          archived: false,
          residency: bubble.residency,
          evicted_to_sediment: evicted,
        };
      }

      case 'minosd.bubble.pop': {
        const bid = params.bubble_id;
        const idx = this.state.bubbles.findIndex((b) => b.bubble_id === bid);
        if (idx === -1) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
        const [removed] = this.state.bubbles.splice(idx, 1);
        const removedLenses = this.state.lenses.filter((l) => l.bubble_id === bid);
        this.state.lenses = this.state.lenses.filter((l) => l.bubble_id !== bid);

        const summary = {
          bubble_id: removed.bubble_id,
          room_id: removed.room_id,
          title: removed.title,
          previous_slot_index: removed.residency?.slot_index ?? 0,
          previous_focus_pct: removed.focus_pct,
          popped_at_ms: now,
          expires_at_ms: now + POP_UNDO_WINDOW_MS,
        };
        this._popVault.set(bid, {
          bubble: removed,
          lenses: removedLenses,
          summary,
        });
        this._pruneExpiredPops();

        if (this.state.focused_bubble_id === bid) {
          const next = this.state.bubbles.find(
            (b) => b.room_id === removed.room_id && !b.archived
          );
          this.state.focused_bubble_id = next ? next.bubble_id : null;
        }
        this._enforceBubbleCapacity(removed.room_id);
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid, popped: true });
        this._emit('state.updated', 'state', { popped_bubble_id: bid });
        return {
          revision: this.state.revision,
          ...summary,
          undo_window_ms: POP_UNDO_WINDOW_MS,
        };
      }

      case 'minosd.bubble.restore': {
        const bid = params.bubble_id;
        const entry = this._popVault.get(bid);
        if (!entry || entry.summary.expires_at_ms <= now) {
          this._popVault.delete(bid);
          throw this._rpcErr(
            ERR_POP_EXPIRED,
            `8s Hold-to-Pop undo window for '${bid}' has expired`
          );
        }
        this._popVault.delete(bid);
        const restored = entry.bubble;
        restored.archived = false;
        this.state.bubbles.splice(
          Math.min(entry.summary.previous_slot_index ?? 0, this.state.bubbles.length),
          0,
          restored
        );
        this.state.lenses.push(...entry.lenses);
        rebalanceRoomFocus(
          this.state.bubbles,
          restored.room_id,
          restored.bubble_id,
          entry.summary.previous_focus_pct || 20
        );
        this.state.focused_bubble_id = restored.bubble_id;
        this._enforceBubbleCapacity(restored.room_id);
        this._pruneExpiredPops();
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid, restored: true });
        this._emit('state.updated', 'state', { restored_bubble_id: bid });
        return {
          revision: this.state.revision,
          bubble_id: restored.bubble_id,
          bubble: JSON.parse(JSON.stringify(restored)),
        };
      }

      case 'minosd.bubble.send': {
        const bid = params.bubble_id || this.state.focused_bubble_id;
        const prompt = String(params.prompt ?? params.text ?? '').trim();
        if (!bid || !prompt) throw this._rpcErr(-32602, "missing 'bubble_id' or 'prompt'");
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);

        bubble.messages.push({
          message_id: randomHexId('msg', 4),
          role: 'user',
          content: prompt,
          timestamp_ms: now,
        });
        bubble.last_active_at_ms = now;
        this._pushTrace(bid, 'turn.user', `Input utente: "${prompt.slice(0, 96)}"`);

        // 1. Check natural-language UI adaptation intent
        const uiIntent = parseNaturalUiIntent(prompt);
        if (uiIntent && uiIntent.kind === 'adapt') {
          await this.dispatch('minosd.ui.adapt', {
            patch: uiIntent.patch,
            reason: `Agent(${bid}): ${uiIntent.reason}`,
          });
          const reply = `Ho adattato il profilo spaziale UI (v${this.state.ui_revision}) rispettando i guardrail WCAG 2.1 AA e i Trust Anchors OS.`;
          bubble.messages.push({
            message_id: randomHexId('msg', 4),
            role: 'assistant',
            content: reply,
            timestamp_ms: this.nowFn(),
          });
          this._bumpRevision();
          this._emit('bubble.updated', 'bubble', { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            status: bubble.status,
            assistant_text: reply,
          };
        }

        // 2. Check outbound/sensitive action -> simulate OS-Trusted Approval Gate!
        if (/\b(invia email|send email|spedisci|elimina|delete|deploy|publish)\b/i.test(prompt)) {
          const approvalId = randomHexId('apr', 4);
          const token = randomHexId('tok', 16).slice(4);
          bubble.status = 'awaiting_approval';
          const gate = {
            approval_id: approvalId,
            bubble_id: bid,
            room_id: bubble.room_id,
            title: `Conferma azione esterna in "${bubble.title}"`,
            summary: `L'agente (${bubble.harness}) richiede il permesso per eseguire un'operazione con effetti esterni.`,
            severity: 'high',
            status: 'pending',
            tool_name: /email|spedisci/i.test(prompt) ? 'pim.mail.send' : 'fabric.exec.deploy',
            arguments_preview: {
              intent: prompt,
              rid_scope: `ux://me/home/minos/${bubble.room_id}`,
            },
            confirm_token: token,
            created_at_ms: now,
            expires_at_ms: now + 300000,
          };
          this.state.approvals.unshift(gate);
          const reply = `In attesa di approvazione esplicita sul Gate OS-Trusted (${gate.tool_name}).`;
          bubble.messages.push({
            message_id: randomHexId('msg', 4),
            role: 'assistant',
            content: reply,
            timestamp_ms: now,
          });
          this._pushTrace(bid, 'approval.requested', `Richiesto consenso per ${gate.tool_name}`);
          this._bumpRevision();
          this._emit('approval.requested', 'approval', gate);
          this._emit('state.updated', 'state', { approval_id: approvalId });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            status: 'awaiting_approval',
            assistant_text: reply,
          };
        }

        // 3. Check quick task creation (`todo: ...` or `aggiungi task: ...`)
        const taskMatch = prompt.match(/^(?:todo|task|aggiungi task)\s*:\s*(.+)$/i);
        if (taskMatch) {
          const taskTitle = taskMatch[1].trim();
          await this.dispatch('minosd.task.upsert', {
            bubble_id: bid,
            room_id: bubble.room_id,
            title: taskTitle,
            priority: 'normal',
          });
          const reply = `Aggiunto task "${taskTitle}" alla checklist della bolla.`;
          bubble.messages.push({
            message_id: randomHexId('msg', 4),
            role: 'assistant',
            content: reply,
            timestamp_ms: this.nowFn(),
          });
          this._bumpRevision();
          this._emit('bubble.updated', 'bubble', { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            status: bubble.status,
            assistant_text: reply,
          };
        }

        // 4. Standard contextual response
        const assistantText = `[${bubble.harness} · ${bubble.model_tier.toUpperCase()} ${bubble.focus_pct}%] Ricevuto: "${prompt}". Contesto workspace ${bubble.workspace_dir} aggiornato.`;
        bubble.messages.push({
          message_id: randomHexId('msg', 4),
          role: 'assistant',
          content: assistantText,
          timestamp_ms: this.nowFn(),
        });
        bubble.status = 'idle';
        this._pushTrace(
          bid,
          'turn.completed',
          `Risposta completata (${bubble.harness} · ${bubble.model_tier})`
        );
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid });
        this._emit('state.updated', 'state', { bubble_id: bid });
        return {
          revision: this.state.revision,
          bubble_id: bid,
          status: bubble.status,
          assistant_text: assistantText,
        };
      }

      case 'minosd.task.toggle': {
        const task = this.state.tasks.find((t) => t.task_id === params.task_id);
        if (!task) throw this._rpcErr(ERR_NOT_FOUND, `task '${params.task_id}' not found`);
        task.status =
          params.status || (task.status === 'done' ? 'todo' : 'done');
        task.updated_at_ms = now;
        this._bumpRevision();
        this._emit('state.updated', 'state', { task_id: task.task_id });
        return { revision: this.state.revision, task: { ...task } };
      }

      case 'minosd.task.upsert': {
        const title = String(params.title || '').trim();
        if (!title) throw this._rpcErr(-32602, "missing 'title'");
        let task = params.task_id
          ? this.state.tasks.find((t) => t.task_id === params.task_id)
          : null;
        if (task) {
          task.title = title;
          if (params.status) task.status = params.status;
          if (params.priority) task.priority = params.priority;
          if (params.notes !== undefined) task.notes = params.notes;
          task.updated_at_ms = now;
        } else {
          const bubble = this.state.bubbles.find((b) => b.bubble_id === params.bubble_id);
          task = {
            task_id: randomHexId('tsk', 4),
            room_id: params.room_id || bubble?.room_id || this.state.active_room_id,
            bubble_id: params.bubble_id || this.state.focused_bubble_id,
            title,
            notes: params.notes || null,
            status: params.status || 'todo',
            priority: params.priority || 'normal',
            updated_at_ms: now,
          };
          this.state.tasks.unshift(task);
        }
        this._bumpRevision();
        this._emit('state.updated', 'state', { task_id: task.task_id });
        return { revision: this.state.revision, task_id: task.task_id, task: { ...task } };
      }

      case 'minosd.lens.open': {
        const bubbleId = params.bubble_id || this.state.focused_bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bubbleId);
        const roomId = params.room_id || bubble?.room_id || this.state.active_room_id;
        const rawSpec = params.spec || params.target || params;
        const kind = rawSpec.kind || 'catalog';

        if (kind === 'catalog') {
          const ck = String(rawSpec.catalog_kind || rawSpec.lens || 'todo').toLowerCase();
          // Reuse existing matching catalog lens on this bubble if already open
          const existing = this.state.lenses.find(
            (l) =>
              l.bubble_id === bubbleId &&
              l.spec?.kind === 'catalog' &&
              l.spec?.catalog_kind === ck
          );
          if (existing) {
            if (bubble) bubble.active_lens_id = existing.lens_id;
            this._bumpRevision();
            this._emit('state.updated', 'state', { lens_id: existing.lens_id });
            return {
              revision: this.state.revision,
              lens_id: existing.lens_id,
              lens: { ...existing },
            };
          }
          const lensId = randomHexId('lns', 4);
          const labels = {
            todo: 'Checklist Azioni',
            emails: 'Thread Email',
            chart: 'Telemetria & Metriche',
            pdf: 'Lettore Documento PDF',
            diff: 'Code Diff Review',
            terminal: '>_ Terminale PTY',
            trace: '◈ Traccia Harness',
          };
          const lens = {
            lens_id: lensId,
            room_id: roomId,
            bubble_id: bubbleId,
            title: params.title || `${labels[ck] || ck} · ${bubble?.title || roomId}`,
            opened_at_ms: now,
            spec: {
              kind: 'catalog',
              catalog_kind: ck,
              props: rawSpec.props || {},
            },
          };
          this.state.lenses.push(lens);
          if (bubble) {
            if (!bubble.lens_ids.includes(lensId)) bubble.lens_ids.push(lensId);
            bubble.active_lens_id = lensId;
          }
          this._bumpRevision();
          this._emit('state.updated', 'state', { lens_id: lensId });
          return { revision: this.state.revision, lens_id: lensId, lens };
        }

        const viewUuid = rawSpec.view_uuid || randomHexId('view', 8);
        const lensId = randomHexId('lns', 4);
        const lens = {
          lens_id: lensId,
          room_id: roomId,
          bubble_id: bubbleId,
          title: params.title || 'MCP App Surface',
          opened_at_ms: now,
          spec: {
            kind: 'mcp_app',
            view_uuid: viewUuid,
            resource_uri: rawSpec.resource_uri || `ui://minos-genui/${viewUuid}`,
            mcp_server: rawSpec.mcp_server || 'minos-genui',
            bound_tool_name: rawSpec.bound_tool_name || null,
            tool_input: rawSpec.tool_input || null,
            tool_result: rawSpec.tool_result || null,
            csp: rawSpec.csp || {},
            prefers_border: rawSpec.prefers_border !== false,
          },
        };
        this.state.lenses.push(lens);
        if (bubble) {
          if (!bubble.lens_ids.includes(lensId)) bubble.lens_ids.push(lensId);
          bubble.active_lens_id = lensId;
        }
        this._bumpRevision();
        this._emit('state.updated', 'state', { lens_id: lensId });
        return { revision: this.state.revision, lens_id: lensId, view_uuid: viewUuid, lens };
      }

      case 'minosd.lens.close': {
        const lensId = params.lens_id;
        const lens = this.state.lenses.find((l) => l.lens_id === lensId);
        this.state.lenses = this.state.lenses.filter((l) => l.lens_id !== lensId);
        if (lens?.bubble_id) {
          const b = this.state.bubbles.find((x) => x.bubble_id === lens.bubble_id);
          if (b) {
            b.lens_ids = b.lens_ids.filter((id) => id !== lensId);
            if (b.active_lens_id === lensId) {
              b.active_lens_id = b.lens_ids[0] || null;
            }
          }
        }
        this._bumpRevision();
        this._emit('state.updated', 'state', { closed_lens_id: lensId });
        return { revision: this.state.revision, closed: Boolean(lens) };
      }

      case 'minosd.lens.update_context': {
        const b = this.state.bubbles.find((x) => x.bubble_id === params.bubble_id);
        if (!b) throw this._rpcErr(ERR_NOT_FOUND, 'bubble not found');
        b.ui_model_context = params.context ?? null;
        this._bumpRevision();
        return { ok: true, revision: this.state.revision };
      }

      case 'minosd.approval.resolve': {
        const gate = this.state.approvals.find(
          (a) => a.approval_id === (params.approval_id || params.gate_id)
        );
        if (!gate) throw this._rpcErr(ERR_NOT_FOUND, 'approval gate not found');
        if (gate.confirm_token && params.confirm_token !== gate.confirm_token) {
          throw this._rpcErr(
            ERR_APPROVAL_TOKEN_INVALID,
            'invalid out-of-band confirm_token for OS-Trusted Approval Gate'
          );
        }
        const decision = params.decision || 'allow_once';
        gate.status = decision === 'deny' ? 'denied' : 'approved';
        delete gate.confirm_token;

        const bubble = this.state.bubbles.find((b) => b.bubble_id === gate.bubble_id);
        if (bubble) {
          bubble.status = 'idle';
          bubble.messages.push({
            message_id: randomHexId('msg', 4),
            role: 'assistant',
            content:
              gate.status === 'approved'
                ? `✓ Permesso accordato (${decision}) per ${gate.tool_name}. Operazione eseguita.`
                : `✕ Operazione ${gate.tool_name} negata dall'utente.`,
            timestamp_ms: now,
          });
          this._pushTrace(
            bubble.bubble_id,
            'approval.resolved',
            `Gate ${gate.tool_name} -> ${gate.status} (${decision})`
          );
        }
        this._bumpRevision();
        this._emit('approval.resolved', 'approval', {
          approval_id: gate.approval_id,
          status: gate.status,
          decision,
        });
        this._emit('state.updated', 'state', { approval_id: gate.approval_id });
        return {
          revision: this.state.revision,
          approval_id: gate.approval_id,
          status: gate.status,
          gate: { ...gate },
        };
      }

      case 'minosd.harness.switch': {
        const bid = params.bubble_id || this.state.focused_bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
        if (params.harness) {
          bubble.harness = params.harness;
        }
        if (params.focus_pct !== undefined) {
          rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, params.focus_pct);
        }
        this._pushTrace(
          bid,
          'harness.switched',
          `Harness: ${bubble.harness} · Focus: ${bubble.focus_pct}% (${bubble.model_tier})`
        );
        this._bumpRevision();
        this._emit('bubble.updated', 'bubble', { bubble_id: bid });
        this._emit('state.updated', 'state', { bubble_id: bid });
        return {
          revision: this.state.revision,
          bubble_id: bid,
          harness: bubble.harness,
          focus_pct: bubble.focus_pct,
          model_tier: bubble.model_tier,
        };
      }

      case 'minosd.pty.open': {
        const bid = params.bubble_id || this.state.focused_bubble_id;
        const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
        const existingId = bubble?.pty_ids?.[0];
        if (existingId && this._ptyBuffers.has(existingId)) {
          const buf = this._ptyBuffers.get(existingId);
          return {
            pty_id: existingId,
            workspace_dir: buf.workspace_dir,
            cols: buf.cols,
            rows: buf.rows,
          };
        }
        const ptyId = randomHexId('pty', 4);
        const cols = Number(params.cols) || 100;
        const rows = Number(params.rows) || 28;
        const workspaceDir = bubble?.workspace_dir || '/uxp/me/home/minos';
        const banner = `MinOS Persistent PTY (${ptyId}) [offline-sim]\r\ncwd: ${workspaceDir}\r\nminos$ `;
        this._ptyBuffers.set(ptyId, {
          text: banner,
          lineBuf: '',
          seq_bytes: banner.length,
          cols,
          rows,
          workspace_dir: workspaceDir,
          bubble_id: bid,
        });
        if (bubble && !bubble.pty_ids.includes(ptyId)) {
          bubble.pty_ids.push(ptyId);
        }
        this._bumpRevision();
        return { pty_id: ptyId, workspace_dir: workspaceDir, cols, rows };
      }

      case 'minosd.pty.history': {
        const buf = this._ptyBuffers.get(params.pty_id);
        if (!buf) throw this._rpcErr(ERR_NOT_FOUND, `pty '${params.pty_id}' not found`);
        return {
          pty_id: params.pty_id,
          data_b64: encodeBase64Utf8(buf.text),
          seq_bytes: buf.seq_bytes,
        };
      }

      case 'minosd.pty.resize': {
        const buf = this._ptyBuffers.get(params.pty_id);
        if (buf) {
          buf.cols = Number(params.cols) || buf.cols;
          buf.rows = Number(params.rows) || buf.rows;
        }
        return { ok: true };
      }

      case 'minosd.pty.input': {
        const buf = this._ptyBuffers.get(params.pty_id);
        if (!buf) throw this._rpcErr(ERR_NOT_FOUND, `pty '${params.pty_id}' not found`);
        const textIn = params.data_b64
          ? decodeBase64Utf8(params.data_b64)
          : String(params.data_utf8 || params.data || '');
        let outChunk = '';
        for (const ch of textIn) {
          if (ch === '\r' || ch === '\n') {
            const cmd = buf.lineBuf.trim();
            buf.lineBuf = '';
            let cmdOut = '';
            if (cmd === 'help') {
              cmdOut = 'Built-in offline commands: ls, pwd, status, uname, clear\r\n';
            } else if (cmd === 'pwd') {
              cmdOut = `${buf.workspace_dir}\r\n`;
            } else if (cmd === 'ls') {
              cmdOut = 'flake.nix  mcp_config.json  trace.jsonl  workspace/\r\n';
            } else if (cmd === 'uname' || cmd === 'uname -a') {
              cmdOut = 'Linux minos-uxp 6.12.0-nixos #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\r\n';
            } else if (cmd === 'status') {
              cmdOut = `minosd/v1 rev=${this.state.revision} room=${this.state.active_room_id} leases=${this.state.active_leases.length}\r\n`;
            } else if (cmd === 'clear') {
              buf.text = '';
              cmdOut = '\x1b[2J\x1b[H';
            } else if (cmd) {
              cmdOut = `[offline-pty] executed: ${cmd}\r\n`;
            }
            outChunk += `\r\n${cmdOut}minos$ `;
          } else if (ch === '\x7f' || ch === '\b') {
            if (buf.lineBuf.length > 0) {
              buf.lineBuf = buf.lineBuf.slice(0, -1);
              outChunk += '\b \b';
            }
          } else {
            buf.lineBuf += ch;
            outChunk += ch;
          }
        }
        buf.text += outChunk;
        buf.seq_bytes += outChunk.length;
        const dataB64 = encodeBase64Utf8(outChunk);
        this._emit(
          'pty.output',
          'pty',
          {
            pty_id: params.pty_id,
            bubble_id: buf.bubble_id,
            seq_bytes: buf.seq_bytes,
            data_b64: dataB64,
            text: outChunk,
          },
          {
            pty_id: params.pty_id,
            seq_bytes: buf.seq_bytes,
            data_b64: dataB64,
            text: outChunk,
          }
        );
        return { written_bytes: textIn.length };
      }

      case 'minosd.trace.list': {
        const bid = params.bubble_id || this.state.focused_bubble_id;
        const events = this._traces.get(bid) || [];
        const limit = params.limit ? Number(params.limit) : events.length;
        return {
          bubble_id: bid,
          events: events.slice(-limit),
        };
      }

      case 'minosd.ui.get': {
        const contrast = validateUiProfile(this.state.ui_profile);
        return {
          ui_revision: this.state.ui_revision,
          profile: cloneUiProfile(this.state.ui_profile),
          computed_contrast: contrast,
          history: this.state.ui_history.entries,
        };
      }

      case 'minosd.ui.adapt': {
        const reason = params.reason || 'UI profile customization';
        const patch = params.patch || params;
        const prev = cloneUiProfile(this.state.ui_profile);
        let report;
        try {
          report = applyUiProfilePatch(prev, patch, reason);
        } catch (err) {
          if (err instanceof GuardrailViolationError) {
            throw this._rpcErr(err.code, err.message, err.data);
          }
          throw err;
        }

        this.state.ui_revision += 1;
        this.state.ui_profile = report.profile;
        const record = {
          ui_revision: this.state.ui_revision,
          actor: 'user',
          reason,
          timestamp_ms: now,
          previous_profile: prev,
        };
        this._uiSnapshots.push(record);
        if (this._uiSnapshots.length > 64) this._uiSnapshots.shift();
        this._syncUiHistoryMeta();

        // Enforce capacity across all rooms if max_active_bubbles decreased
        const evicted = [];
        for (const r of this.state.rooms) {
          evicted.push(...this._enforceBubbleCapacity(r.room_id));
        }

        this._bumpRevision();
        this._emit('ui.adapted', 'ui', {
          ui_revision: this.state.ui_revision,
          reason,
          profile: report.profile,
          computed_contrast: report.computed_contrast,
        });
        this._emit('state.updated', 'state', { ui_revision: this.state.ui_revision });

        return {
          revision: this.state.revision,
          ui_revision: this.state.ui_revision,
          computed_contrast: report.computed_contrast,
          warnings: report.warnings,
          evicted_to_sediment: evicted,
          profile: cloneUiProfile(report.profile),
        };
      }

      case 'minosd.ui.rollback': {
        if (this._uiSnapshots.length === 0) {
          throw this._rpcErr(ERR_ROLLBACK_EMPTY, 'rollback history is empty');
        }
        let targetSnap = null;
        if (params.target_ui_revision !== undefined) {
          const idx = this._uiSnapshots.findIndex(
            (s) => s.ui_revision === Number(params.target_ui_revision)
          );
          if (idx === -1) {
            throw this._rpcErr(ERR_ROLLBACK_EMPTY, 'target_ui_revision not found in history');
          }
          targetSnap = this._uiSnapshots[idx];
          this._uiSnapshots.splice(idx);
        } else {
          targetSnap = this._uiSnapshots.pop();
        }

        this.state.ui_profile = cloneUiProfile(targetSnap.previous_profile);
        this.state.ui_revision += 1;
        this._syncUiHistoryMeta();
        this._bumpRevision();
        this._emit('ui.adapted', 'ui', {
          ui_revision: this.state.ui_revision,
          reason: 'Rollback UI',
          profile: this.state.ui_profile,
        });
        this._emit('state.updated', 'state', { ui_revision: this.state.ui_revision });
        return {
          revision: this.state.revision,
          ui_revision: this.state.ui_revision,
          profile: cloneUiProfile(this.state.ui_profile),
        };
      }

      case 'minosd.ui.reset': {
        const defaults = createDefaultUiProfile();
        this._uiSnapshots = [];
        this.state.ui_profile = defaults;
        this.state.ui_revision = 1;
        this._syncUiHistoryMeta();
        this._bumpRevision();
        this._emit('ui.adapted', 'ui', {
          ui_revision: 1,
          reason: params.reason || 'Safe-Mode Factory Reset',
          profile: defaults,
        });
        this._emit('state.updated', 'state', { ui_revision: 1 });
        return {
          revision: this.state.revision,
          ui_revision: 1,
          profile: cloneUiProfile(defaults),
        };
      }

      case 'minosd.lease.panic_revoke': {
        const count = this.state.active_leases.length;
        this.state.active_leases = [];
        for (const b of this.state.bubbles) {
          b.lease_ids = [];
          if (b.status === 'running' || b.status === 'awaiting_approval') {
            b.status = 'idle';
          }
        }
        for (const a of this.state.approvals) {
          if (a.status === 'pending') {
            a.status = 'denied';
            delete a.confirm_token;
          }
        }
        this._bumpRevision();
        this._emit('state.updated', 'state', { panic_revoked_leases: count });
        return { ok: true, revoked_leases: count, revision: this.state.revision };
      }

      case 'minosd.uxp.status': {
        if (!this._uxpSim) {
          this._uxpSim = {
            connected: true,
            device_id: 'd-localminos000000',
            device_name: 'MinOS',
            fabric_id: 'f-personaluxp000',
            share_dir: '/home/minos/UXP-Shared',
            can_invite: true,
            auto_clip: true,
            auto_notif: true,
            pairing_active: false,
            pairing_candidates: [],
            active_join: null,
            pending_enrols: [],
            pending_consents: [],
            consents: [],
            peers: [],
            ai_master_enabled: true,
            hardware_trust: null,
          };
        }
        return {
          ...this._uxpSim,
          active_leases: structuredClone(this.state.active_leases || []),
        };
      }

      case 'minosd.uxp.action': {
        if (!this._uxpSim) {
          await this.dispatch('minosd.uxp.status', {});
        }
        const act = params?.action;
        if (act === 'pairing_start') {
          this._uxpSim.pairing_active = true;
          return { ok: true };
        }
        if (act === 'pairing_stop') {
          this._uxpSim.pairing_active = false;
          this._uxpSim.pairing_candidates = [];
          return { ok: true };
        }
        if (act === 'set_auto_sync') {
          this._uxpSim.auto_clip = Boolean(params?.clipboard);
          this._uxpSim.auto_notif = Boolean(params?.notifications);
          return { ok: true };
        }
        if (act === 'set_ai_master') {
          this._uxpSim.ai_master_enabled = Boolean(params?.enabled);
          return { ok: true, ai_master_enabled: this._uxpSim.ai_master_enabled };
        }
        if (act === 'invite') {
          return { ok: true, uri: 'uxp-enrol:simulated-invite' };
        }
        if (act === 'revoke_lease') {
          this.state.active_leases = (this.state.active_leases || []).filter(
            (l) => l.lease_id !== params?.lease_id
          );
          return { ok: true, revoked: true };
        }
        if (act === 'panic_revoke') {
          return this.dispatch('minosd.lease.panic_revoke', {});
        }
        return { ok: true };
      }

      default:
        throw this._rpcErr(-32601, `unknown minosd RPC method '${method}'`);
    }
  }

  _syncUiHistoryMeta() {
    const entries = this._uiSnapshots.map((s) => ({
      ui_revision: s.ui_revision,
      actor: s.actor,
      reason: s.reason,
      timestamp_ms: s.timestamp_ms,
    }));
    this.state.ui_history = {
      ui_revision: this.state.ui_revision,
      can_rollback: this._uiSnapshots.length > 0,
      entries,
    };
  }

  _rpcErr(code, message, data = null) {
    const err = new Error(message);
    err.code = code;
    err.data = data;
    return err;
  }
}

// ============================================================================
// Dual-Mode Live `minosd` WebSocket / HTTP Client + Seamless Offline Fallback
// ============================================================================

/** Security controls: only the daemon's own answer counts, so they are simulated in demos alone. */
const LIVE_ONLY_METHODS = new Set([
  'minosd.uxp.status',
  'minosd.uxp.action',
  'minosd.lease.panic_revoke',
]);

export class MinosdRpcClient {
  constructor({
    wsUrl = null,
    httpBaseUrl = null,
    forceOffline = false,
    autoReconnect = true,
    WebSocketImpl = typeof WebSocket !== 'undefined' ? WebSocket : null,
    fetchImpl = typeof fetch !== 'undefined' ? fetch.bind(globalThis) : null,
    locationObj = typeof window !== 'undefined' ? window.location : null,
  } = {}) {
    this.forceOffline = forceOffline;
    this.autoReconnect = autoReconnect;
    this.WebSocketImpl = WebSocketImpl;
    this.fetchImpl = fetchImpl;
    this.locationObj = locationObj;

    const resolved = this._resolveEndpoints(wsUrl, httpBaseUrl);
    this.wsUrl = resolved.wsUrl;
    this.httpBaseUrl = resolved.httpBaseUrl;
    this.isFileProtocol = resolved.isFileProtocol;

    this.mode = 'offline'; // 'ws' | 'http' | 'offline'
    this.ws = null;
    this._nextRpcId = 1;
    this._pending = new Map();
    this._stateListeners = new Set();
    this._eventListeners = new Set();
    this._reconnectTimer = null;
    this._reconnectAttempt = 0;
    this._destroyed = false;
    this._cachedUiHistory = null;

    this.simulator = new OfflineMinosdSimulator({
      onEvent: (ev) => {
        if (this.mode === 'offline') {
          this._handleIncomingEvent(ev);
        }
      },
    });
    this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
  }

  _resolveEndpoints(explicitWs, explicitHttp) {
    const loc = this.locationObj;
    const isFile = !loc || loc.protocol === 'file:';
    if (explicitWs || explicitHttp) {
      return {
        wsUrl: explicitWs || 'ws://127.0.0.1:4319/ws',
        httpBaseUrl: explicitHttp || 'http://127.0.0.1:4319',
        isFileProtocol: false,
      };
    }
    if (isFile || !loc.host) {
      return {
        wsUrl: 'ws://127.0.0.1:4319/ws',
        httpBaseUrl: 'http://127.0.0.1:4319',
        isFileProtocol: true,
      };
    }
    const wsProto = loc.protocol === 'https:' ? 'wss:' : 'ws:';
    return {
      wsUrl: `${wsProto}//${loc.host}/ws`,
      httpBaseUrl: `${loc.protocol}//${loc.host}`,
      isFileProtocol: false,
    };
  }

  getSnapshot() {
    return this.snapshot;
  }

  getMode() {
    return this.mode;
  }

  isOnline() {
    return this.mode === 'ws' || this.mode === 'http';
  }

  subscribe(listener) {
    this._stateListeners.add(listener);
    return () => this._stateListeners.delete(listener);
  }

  onEvent(listener) {
    this._eventListeners.add(listener);
    return () => this._eventListeners.delete(listener);
  }

  _notifyState() {
    for (const fn of this._stateListeners) {
      try {
        fn(this.snapshot, this.mode);
      } catch {
        // Ignore subscriber error to keep loop healthy
      }
    }
  }

  _handleIncomingEvent(ev) {
    for (const fn of this._eventListeners) {
      try {
        fn(ev);
      } catch {
        // Ignore subscriber error
      }
    }

    const kind = ev.type || ev.event;
    if (this.mode === 'offline') {
      this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
      this._notifyState();
      return;
    }

    // Online event: refresh canonical snapshot on state/bubble/ui/approval changes
    if (
      kind === 'state.updated' ||
      kind === 'bubble.updated' ||
      kind === 'ui.adapted' ||
      kind === 'approval.requested' ||
      kind === 'approval.resolved'
    ) {
      this.refreshState().catch(() => {});
    }
  }

  async connect() {
    if (this.forceOffline || !this.WebSocketImpl) {
      this.mode = 'offline';
      this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
      this._notifyState();
      return this.snapshot;
    }

    // When opened via `file://`, immediately present seeded state with zero delay,
    // and probe localhost:4319 quietly in the background in case local `minosd` is running!
    if (this.isFileProtocol) {
      this.mode = 'offline';
      this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
      this._notifyState();
      this._openWebSocket({ quietFallback: true }).catch(() => {});
      return this.snapshot;
    }

    await establishUiSession({
      locationObj: this.locationObj,
      fetchImpl: this.fetchImpl,
      httpBaseUrl: this.httpBaseUrl,
    });

    try {
      await this._openWebSocket({ quietFallback: false });
    } catch {
      // Try HTTP `/api/state` fallback before switching to offline simulator
      const httpOk = await this._tryHttpInitialFetch();
      if (!httpOk) {
        this.mode = 'offline';
        this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
        this._notifyState();
        this._scheduleReconnect();
      }
    }
    return this.snapshot;
  }

  async _tryHttpInitialFetch() {
    if (!this.fetchImpl) return false;
    try {
      const resp = await this.fetchImpl(`${this.httpBaseUrl}/api/state`, {
        method: 'GET',
        headers: { Accept: 'application/json', ...uiAuthHeaders() },
      });
      if (!resp.ok) return false;
      const raw = await resp.json();
      this.mode = 'http';
      this.snapshot = normalizeSnapshot(raw, this._cachedUiHistory);
      this._notifyState();
      return true;
    } catch {
      return false;
    }
  }

  _openWebSocket({ quietFallback = false } = {}) {
    return new Promise((resolve, reject) => {
      if (this._destroyed || !this.WebSocketImpl) {
        reject(new Error('WebSocket unavailable'));
        return;
      }

      let settled = false;
      let sock;
      try {
        sock = new this.WebSocketImpl(this.wsUrl);
      } catch (err) {
        reject(err);
        return;
      }

      this.ws = sock;
      const connectTimeout = setTimeout(() => {
        if (!settled) {
          settled = true;
          try {
            sock.close();
          } catch {}
          reject(new Error('WebSocket connection timeout'));
        }
      }, 2200);

      sock.onopen = async () => {
        clearTimeout(connectTimeout);
        this.mode = 'ws';
        this._reconnectAttempt = 0;
        try {
          const token = loadUiToken();
          if (token) {
            await this._sendWsRpc('minosd.auth', { token });
          }
          await this._sendWsRpc('minosd.subscribe', { topics: ['*'] });
          await this.refreshState();
          if (!settled) {
            settled = true;
            resolve(this.snapshot);
          }
        } catch (err) {
          if (!settled) {
            settled = true;
            reject(err);
          }
          if (err?.code === -32007) {
            this.mode = 'offline';
            sock.close();
          }
        }
      };

      sock.onmessage = (msgEv) => {
        let parsed;
        try {
          parsed = JSON.parse(typeof msgEv.data === 'string' ? msgEv.data : String(msgEv.data));
        } catch {
          return;
        }

        if (parsed.id !== undefined && parsed.id !== null && this._pending.has(parsed.id)) {
          const pending = this._pending.get(parsed.id);
          this._pending.delete(parsed.id);
          clearTimeout(pending.timer);
          if (parsed.error) {
            const err = new Error(parsed.error.message || 'RPC Error');
            err.code = parsed.error.code;
            err.data = parsed.error.data;
            pending.reject(err);
          } else {
            pending.resolve(parsed.result);
          }
          return;
        }

        if (parsed.method === 'minosd.event' || parsed.type || parsed.event) {
          this._handleIncomingEvent(parsed);
        }
      };

      sock.onerror = () => {
        clearTimeout(connectTimeout);
        if (!settled) {
          settled = true;
          reject(new Error('WebSocket transport error'));
        }
      };

      sock.onclose = () => {
        clearTimeout(connectTimeout);
        for (const [, p] of this._pending) {
          clearTimeout(p.timer);
          p.reject(new Error('WebSocket closed'));
        }
        this._pending.clear();

        if (this.ws === sock) {
          this.ws = null;
        }
        if (!this._destroyed) {
          if (this.mode === 'ws') {
            this.mode = 'offline';
            this._notifyState();
          }
          if (!quietFallback || !this.isFileProtocol) {
            this._scheduleReconnect();
          }
        }
        if (!settled) {
          settled = true;
          reject(new Error('WebSocket closed during handshake'));
        }
      };
    });
  }

  _scheduleReconnect() {
    if (!this.autoReconnect || this._destroyed || this._reconnectTimer) return;
    const delays = [750, 1500, 3000, 5000];
    const delay = delays[Math.min(this._reconnectAttempt, delays.length - 1)];
    this._reconnectAttempt += 1;
    this._reconnectTimer = setTimeout(() => {
      this._reconnectTimer = null;
      if (this._destroyed) return;
      this._openWebSocket({ quietFallback: true }).catch(() => {
        this._scheduleReconnect();
      });
    }, delay);
  }

  _normalizeOutgoingParams(method, params = {}) {
    const p = { ...params };
    if (method === 'minosd.bubble.send' && p.prompt && !p.text) {
      p.text = p.prompt;
    }
    if (method === 'minosd.bubble.create' && p.prompt && !p.initial_prompt) {
      p.initial_prompt = p.prompt;
    }
    if (method === 'minosd.lens.open' && p.spec && !p.target) {
      p.target = p.spec;
    }
    return p;
  }

  _sendWsRpc(method, params = {}) {
    return new Promise((resolve, reject) => {
      if (!this.ws || this.ws.readyState !== 1) {
        reject(new Error('WebSocket not open'));
        return;
      }
      const id = this._nextRpcId++;
      const payload = JSON.stringify({
        jsonrpc: '2.0',
        id,
        method,
        params: this._normalizeOutgoingParams(method, params),
      });
      const timeoutMs =
        method === 'minosd.uxp.action' &&
        ['consent_approve', 'approve_enrol', 'request_consent', 'pair_peer', 'join', 'quick_start_confirm'].includes(
          params?.action
        )
          ? 255000
          : 15000;
      const timer = setTimeout(() => {
        if (this._pending.has(id)) {
          this._pending.delete(id);
          reject(new Error(`RPC timeout for ${method}`));
        }
      }, timeoutMs);
      this._pending.set(id, { resolve, reject, timer });
      this.ws.send(payload);
    });
  }

  async _sendHttpRpc(method, params = {}) {
    if (!this.fetchImpl) throw new Error('fetch unavailable');
    const id = this._nextRpcId++;
    const resp = await this.fetchImpl(`${this.httpBaseUrl}/api/rpc`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json',
        ...uiAuthHeaders(),
      },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id,
        method,
        params: this._normalizeOutgoingParams(method, params),
      }),
    });
    if (!resp.ok) {
      throw new Error(`HTTP RPC failed (${resp.status})`);
    }
    const json = await resp.json();
    if (json.error) {
      const err = new Error(json.error.message || 'RPC Error');
      err.code = json.error.code;
      err.data = json.error.data;
      throw err;
    }
    return json.result;
  }

  async refreshState() {
    if (this.mode === 'offline') {
      this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
      this._notifyState();
      return this.snapshot;
    }

    const [rawState, uiState] = await Promise.all([
      this.mode === 'ws'
        ? this._sendWsRpc('minosd.state.get', {})
        : this._sendHttpRpc('minosd.state.get', {}),
      (this.mode === 'ws'
        ? this._sendWsRpc('minosd.ui.get', { include_history: true })
        : this._sendHttpRpc('minosd.ui.get', { include_history: true })
      ).catch(() => null),
    ]);

    if (uiState && Array.isArray(uiState.history)) {
      this._cachedUiHistory = {
        ui_revision: uiState.ui_revision ?? rawState.ui_revision ?? 1,
        can_rollback: uiState.history.length > 0,
        entries: uiState.history,
      };
    }

    this.snapshot = normalizeSnapshot(rawState, this._cachedUiHistory);
    this._notifyState();
    return this.snapshot;
  }

  async call(method, params = {}) {
    // Special composite handling when calling `minosd.bubble.focus` with `focus_pct` against live Rust daemon
    if (this.mode === 'ws' && this.ws && this.ws.readyState === 1) {
      const res = await this._sendWsRpc(method, params);
      if (method === 'minosd.bubble.focus' && params.focus_pct !== undefined) {
        await this._sendWsRpc('minosd.harness.switch', {
          bubble_id: params.bubble_id,
          focus_pct: params.focus_pct,
        });
      }
      if (
        method !== 'minosd.state.get' &&
        method !== 'minosd.pty.input' &&
        method !== 'minosd.uxp.status'
      ) {
        await this.refreshState().catch(() => {});
      }
      return res;
    }

    if (this.mode === 'http' && this.fetchImpl) {
      try {
        const res = await this._sendHttpRpc(method, params);
        if (method === 'minosd.bubble.focus' && params.focus_pct !== undefined) {
          await this._sendHttpRpc('minosd.harness.switch', {
            bubble_id: params.bubble_id,
            focus_pct: params.focus_pct,
          });
        }
        if (method !== 'minosd.state.get' && method !== 'minosd.uxp.status') {
          await this.refreshState().catch(() => {});
        }
        return res;
      } catch (err) {
        // An answer from the daemon, though an error: it is there, and it said no.
        if (err?.code !== undefined) throw err;
        this.mode = 'offline';
        this._scheduleReconnect();
      }
    }

    if (LIVE_ONLY_METHODS.has(method) && !this.forceOffline && !this.isFileProtocol) {
      throw new Error('minosd non raggiungibile');
    }

    // Offline simulator fallback
    const result = await this.simulator.dispatch(method, params);
    this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
    this._notifyState();
    return result;
  }

  destroy() {
    this._destroyed = true;
    if (this._reconnectTimer) {
      clearTimeout(this._reconnectTimer);
      this._reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {}
      this.ws = null;
    }
    this._stateListeners.clear();
    this._eventListeners.clear();
  }
}
