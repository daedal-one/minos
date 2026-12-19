/**
 * MinOS AgentShell — Spatial Host Shell (`src/app.js`)
 *
 * Orchestrates:
 * - `MinosdRpcClient` (`ws://.../ws` + HTTP JSON-RPC + seamless offline mock)
 * - `WebGLStage` (`0.5x` DPR WebGL2 4-shader pipeline + 60->8fps Idle Governor + Canvas2D FX)
 * - `ProfileEngine` (4 spatial topologies, 4 nav styles, WCAG AA & Trust Chrome guardrails, Studio)
 * - Zero-conflict dynamic plug-in mounts for `./genui/index.js` & `./hood-latch/index.js`
 */

import { MinosdRpcClient, tierForFocus } from './core/rpc-client.js';
import { WebGLStage } from './stage/webgl-stage.js';
import {
  computeTopologyLayout,
  parseNaturalUiIntent,
  ProfileEngine,
  renderPersonalizationStudio,
} from './adaptation/profile-engine.js';

const ROOM_ICONS = {
  sparkles: '✦',
  briefcase: '💼',
  sun: '☀',
};

const LENS_ICONS = {
  todo: '☑',
  emails: '✉',
  chart: '📊',
  pdf: '📄',
  diff: '±',
  terminal: '>_',
  trace: '◈',
  mcp_app: '⬡',
};

function escHtml(val) {
  return String(val ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function focusRingSvgMarkup(bubbleId, focusPct) {
  const pct = Math.max(0, Math.min(100, Math.round(Number(focusPct) || 0)));
  const r = 17.5;
  const circ = 2 * Math.PI * r;
  const offset = circ * (1 - pct / 100);
  return `
    <div class="focus-ring-widget" data-focus-ring="${escHtml(bubbleId)}" title="Trascina verticalmente per regolare Focus % (${pct}%)">
      <svg class="focus-ring-svg" viewBox="0 0 44 44" aria-hidden="true">
        <circle class="focus-ring-track" cx="22" cy="22" r="${r}"></circle>
        <circle class="focus-ring-value" cx="22" cy="22" r="${r}"
                stroke-dasharray="${circ.toFixed(2)}"
                stroke-dashoffset="${offset.toFixed(2)}"></circle>
      </svg>
      <span class="focus-ring-label">${pct}%</span>
    </div>
  `;
}

export async function bootAgentShell() {
  const dom = {
    shell: document.getElementById('app-shell'),
    glCanvas: document.getElementById('webgl-stage-canvas'),
    fxCanvas: document.getElementById('fx-overlay-canvas'),
    roomBtn: document.getElementById('room-switcher-btn'),
    roomIcon: document.getElementById('active-room-icon'),
    roomTitle: document.getElementById('active-room-title'),
    roomPopover: document.getElementById('room-popover'),
    focusBudgetPill: document.getElementById('focus-budget-pill'),
    transportDot: document.getElementById('transport-dot'),
    transportLabel: document.getElementById('transport-label'),
    leaseBtn: document.getElementById('lease-badge-btn'),
    leaseCountLabel: document.getElementById('lease-count-label'),
    leasePopover: document.getElementById('lease-popover'),
    uiResetPill: document.getElementById('ui-reset-pill'),
    uiRevBadge: document.getElementById('ui-rev-badge'),
    uiUndoBtn: document.getElementById('ui-undo-btn'),
    uiResetBtn: document.getElementById('ui-reset-btn'),
    customizeBtn: document.getElementById('customize-ui-btn'),
    hoodLatchBtn: document.getElementById('hood-latch-btn'),
    topbarMicBtn: document.getElementById('topbar-mic-btn'),
    clock: document.getElementById('topbar-clock'),
    globalApprovalSlot: document.getElementById('global-approval-slot'),
    hubStage: document.getElementById('hub-stage'),
    bubbleNodesLayer: document.getElementById('bubble-nodes-layer'),
    columnsOverview: document.getElementById('columns-overview-panel'),
    detailStage: document.getElementById('detail-stage'),
    detailHeroCard: document.getElementById('detail-hero-card'),
    detailMessages: document.getElementById('detail-messages'),
    detailSiblings: document.getElementById('detail-siblings'),
    detailApprovalContainer: document.getElementById('detail-approval-container'),
    lensNavBar: document.getElementById('lens-nav-bar'),
    lensSurfaceContainer: document.getElementById('lens-surface-container'),
    sedimentBtn: document.getElementById('sediment-tray-btn'),
    sedimentCount: document.getElementById('sediment-count-badge'),
    sedimentPopover: document.getElementById('sediment-popover'),
    omniForm: document.getElementById('omni-form'),
    omniModeBtn: document.getElementById('omni-mode-btn'),
    omniContextLabel: document.getElementById('omni-context-label'),
    omniInput: document.getElementById('omni-input'),
    omniVoiceBtn: document.getElementById('omni-voice-btn'),
    toastStack: document.getElementById('toast-stack'),
    studioDrawer: document.getElementById('personalization-studio-drawer'),
    supervisorSlot: document.getElementById('supervisor-overlay-slot'),
  };

  const state = {
    snapshot: null,
    mode: 'offline',
    fpsMode: 'active',
    viewMode: 'hub', // 'hub' | 'detail'
    createBubbleMode: false,
    openPopover: null, // 'room' | 'lease' | 'sediment' | null
    studioOpen: false,
    studioGuardrailNotice: null,
    systemToasts: [], // Array<{ id, text, expiresAt }>
    activeLensCleanup: null,
    mountedPersistentLensKey: null,
    voice: {
      active: false,
      audioCtx: null,
      analyser: null,
      stream: null,
      rafId: null,
      recognition: null,
      transcript: '',
    },
  };

  const rpc = new MinosdRpcClient();

  const stage = new WebGLStage({
    glCanvas: dom.glCanvas,
    fxCanvas: dom.fxCanvas,
    onFpsModeChange: (govState) => {
      state.fpsMode = govState.mode;
      renderTransportBadge();
    },
  });

  const profileEngine = new ProfileEngine({
    doc: document,
    onProfileApplied: (profile, _contrast, rejectedErr) => {
      stage.applyUiProfile(profile);
      if (rejectedErr) {
        state.studioGuardrailNotice = rejectedErr.message;
        pushSystemToast(`🛡 Guardrail UI: ${rejectedErr.message}`);
      }
      const accent = profile.styles?.palette?.accent_primary || '#38BDF8';
      pluginCtx.genUi?.notifyHostContextChanged?.(profile, accent);
    },
  });
  profileEngine.startTrustChromeWatchdog();

  const rpcCallable = Object.assign((method, params) => rpc.call(method, params), {
    call: (method, params) => rpc.call(method, params),
    onEvent: (fn) => rpc.onEvent(fn),
    subscribe: (fn) => rpc.subscribe(fn),
    getSnapshot: () => rpc.getSnapshot(),
  });

  // Shared context passed to `./hood-latch/index.js` and `./genui/index.js`
  const pluginCtx = {
    rpc: rpcCallable,
    client: rpc,
    callRpc: (method, params) => rpc.call(method, params),
    onEvent: (fn) => rpc.onEvent(fn),
    onDaemonEvent: (fn) => rpc.onEvent(fn),
    getSnapshot: () => state.snapshot,
    getUiProfile: () => profileEngine.getProfile(),
    getActiveRoom: () => getActiveRoom(),
    getActiveBubble: () => getFocusedBubble(),
    getFocusedBubbleId: () => state.snapshot?.focused_bubble_id || null,
    isSplitDetailOpen: () => state.viewMode === 'detail',
    enterSplitDetail: (bubbleId, lensId = null) => openSplitDetail(bubbleId, lensId),
    exitSplitDetail: () => closeSplitDetail(),
    openCatalogLens: (bubbleId, catalogKind, title, props = {}) =>
      openCatalogLens(bubbleId, catalogKind, title, props),
    focusBubble: (bubbleId, focusPct) => focusBubble(bubbleId, focusPct),
    showToast: (text) => pushSystemToast(text),
    rootElement: dom.shell,
    overlayRoot: dom.supervisorSlot,
    hoodLatch: null,
    genUi: null,
  };

  // Dynamically load optional sibling branch plug-ins with zero file conflicts!
  const [genUiMod, hoodLatchMod] = await Promise.all([
    import('./genui/index.js').catch(() => null),
    import('./hood-latch/index.js').catch(() => null),
  ]);

  if (hoodLatchMod?.initHoodLatch) {
    try {
      pluginCtx.hoodLatch = (await hoodLatchMod.initHoodLatch(pluginCtx)) || hoodLatchMod;
    } catch (err) {
      console.warn('[AgentShell] initHoodLatch warning:', err);
    }
  }

  if (genUiMod) {
    pluginCtx.genUi = genUiMod;
    if (typeof genUiMod.initGenUi === 'function') {
      try {
        await genUiMod.initGenUi(pluginCtx);
      } catch (err) {
        console.warn('[AgentShell] initGenUi warning:', err);
      }
    }
  }

  // ==========================================================================
  // State Selectors & Actions
  // ==========================================================================

  function getActiveRoom() {
    const snap = state.snapshot;
    if (!snap) return null;
    return snap.rooms.find((r) => r.room_id === snap.active_room_id) || snap.rooms[0] || null;
  }

  function getRoomBubbles(includeArchived = false) {
    const snap = state.snapshot;
    if (!snap) return [];
    return snap.bubbles.filter(
      (b) => b.room_id === snap.active_room_id && (includeArchived || !b.archived)
    );
  }

  function getSedimentBubbles() {
    const snap = state.snapshot;
    if (!snap) return [];
    return snap.bubbles.filter((b) => b.room_id === snap.active_room_id && b.archived);
  }

  function getFocusedBubble() {
    const active = getRoomBubbles(false);
    if (active.length === 0) return null;
    return (
      active.find((b) => b.bubble_id === state.snapshot?.focused_bubble_id) || active[0]
    );
  }

  function getBubbleLenses(bubble) {
    if (!bubble || !state.snapshot) return [];
    return state.snapshot.lenses.filter(
      (l) => l.bubble_id === bubble.bubble_id || bubble.lens_ids?.includes(l.lens_id)
    );
  }

  function pushSystemToast(text, durationMs = 4200) {
    const id = `sys_${Date.now()}_${Math.random().toString(16).slice(2, 6)}`;
    state.systemToasts.push({ id, text, expiresAt: Date.now() + durationMs });
    renderToastStack();
  }

  async function focusBubble(bubbleId, focusPct = undefined) {
    const params = { bubble_id: bubbleId };
    if (focusPct !== undefined) params.focus_pct = focusPct;
    await rpc.call('minosd.bubble.focus', params);
  }

  async function openSplitDetail(bubbleId, preferredLensId = null) {
    if (bubbleId && state.snapshot?.focused_bubble_id !== bubbleId) {
      await focusBubble(bubbleId);
    }
    const bubble = getFocusedBubble();
    if (bubble) {
      const lenses = getBubbleLenses(bubble);
      if (preferredLensId && lenses.some((l) => l.lens_id === preferredLensId)) {
        bubble.active_lens_id = preferredLensId;
      } else if (lenses.length === 0) {
        const defaultKind =
          profileEngine.getProfile().navigation?.default_landing_lens === 'last-used'
            ? 'todo'
            : profileEngine.getProfile().navigation?.default_landing_lens || 'todo';
        await openCatalogLens(bubble.bubble_id, defaultKind);
      }
    }
    state.viewMode = 'detail';
    dom.shell.dataset.viewMode = 'detail';
    renderAll();
  }

  function closeSplitDetail() {
    if (state.viewMode === 'hub') return;
    teardownMountedLens();
    state.viewMode = 'hub';
    dom.shell.dataset.viewMode = 'hub';
    renderAll();
  }

  async function openCatalogLens(bubbleId, catalogKind, title = undefined, props = {}) {
    const res = await rpc.call('minosd.lens.open', {
      bubble_id: bubbleId,
      title,
      spec: {
        kind: 'catalog',
        catalog_kind: catalogKind,
        props,
      },
    });
    return res;
  }

  async function adaptUiWithFeedback(patch, reason) {
    try {
      state.studioGuardrailNotice = null;
      await rpc.call('minosd.ui.adapt', { patch, reason });
    } catch (err) {
      state.studioGuardrailNotice = err.message || 'Modifica bloccata dai Guardrail UI';
      pushSystemToast(`🛡 Bloccato: ${state.studioGuardrailNotice}`);
      if (state.studioOpen) renderStudio();
    }
  }

  async function rollbackUi() {
    try {
      state.studioGuardrailNotice = null;
      await rpc.call('minosd.ui.rollback', {});
      pushSystemToast('↶ Ripristinata revisione UI precedente');
    } catch (err) {
      pushSystemToast(`Rollback UI: ${err.message}`);
    }
  }

  async function resetUi(reason = 'Safe-Mode Factory Reset (User)') {
    try {
      state.studioGuardrailNotice = null;
      await rpc.call('minosd.ui.reset', { reason });
      pushSystemToast('↺ UI riportata alle impostazioni di fabbrica MinOS');
    } catch (err) {
      pushSystemToast(`Reset UI: ${err.message}`);
    }
  }

  async function triggerPanicRevoke() {
    try {
      if (rpc.isOnline()) {
        // Deny all pending approvals on live daemon and notify user
        const pending = (state.snapshot?.approvals || []).filter((a) => a.status === 'pending');
        for (const gate of pending) {
          await rpc
            .call('minosd.approval.resolve', {
              approval_id: gate.approval_id,
              confirm_token: gate.confirm_token || '',
              decision: 'deny',
            })
            .catch(() => {});
        }
      } else {
        await rpc.call('minosd.lease.panic_revoke', {});
      }
      dom.leaseBtn.classList.add('is-revoked');
      setTimeout(() => dom.leaseBtn.classList.remove('is-revoked'), 1400);
      state.openPopover = null;
      renderPopovers();
      pushSystemToast('⚡ PANIC REVOKE: Lease UXP e gate in sospeso revocati');
    } catch (err) {
      pushSystemToast(`Panic Revoke: ${err.message}`);
    }
  }

  // ==========================================================================
  // Rendering Pipeline
  // ==========================================================================

  function renderTransportBadge() {
    const online = state.mode === 'ws' || state.mode === 'http';
    dom.transportDot.className = `status-dot ${online ? 'is-online' : 'is-offline'}`;
    const modeLabel =
      state.mode === 'ws' ? 'WS' : state.mode === 'http' ? 'HTTP' : 'Offline Sim';
    const fpsLabel =
      state.fpsMode === 'sleep'
        ? '0fps sleep'
        : state.fpsMode === 'idle'
          ? '8fps idle'
          : '60fps';
    dom.transportLabel.textContent = `minosd/v1 · ${modeLabel} · ${fpsLabel}`;
  }

  function renderTopBar() {
    const snap = state.snapshot;
    if (!snap) return;
    const room = getActiveRoom();
    if (room) {
      dom.roomIcon.textContent = ROOM_ICONS[room.icon] || '✦';
      dom.roomTitle.textContent = room.title;
    }

    const activeBubbles = getRoomBubbles(false);
    const totalFocus = activeBubbles.reduce((s, b) => s + (b.focus_pct || 0), 0);
    dom.focusBudgetPill.textContent = `Focus ${totalFocus}% · ${activeBubbles.length}/${snap.ui_profile?.layout?.max_active_bubbles || 5}`;

    renderTransportBadge();

    const leaseCount =
      snap.active_leases?.length ||
      snap.bubbles.reduce((acc, b) => acc + (b.lease_ids?.length || 0), 0);
    dom.leaseCountLabel.textContent = `${leaseCount} ${leaseCount === 1 ? 'Lease' : 'Leases'}`;
    dom.leaseBtn.classList.toggle('has-leases', leaseCount > 0);

    const uiRev = snap.ui_revision ?? snap.ui_history?.ui_revision ?? 1;
    const isAdapted = uiRev > 1;
    dom.uiResetPill.classList.toggle('is-adapted', isAdapted);
    dom.uiRevBadge.textContent = isAdapted ? `UI Adapted · v${uiRev}` : 'UI v1';
    dom.uiUndoBtn.hidden = !isAdapted;

    // Sediment count
    const sediment = getSedimentBubbles();
    dom.sedimentCount.textContent = String(sediment.length);

    // Omni context label
    const focused = getFocusedBubble();
    if (state.createBubbleMode || !focused) {
      dom.omniModeBtn.classList.add('is-create-mode');
      dom.omniContextLabel.textContent = `+ Nuova Bolla (${room?.title || 'Stanza'})`;
    } else {
      dom.omniModeBtn.classList.remove('is-create-mode');
      dom.omniContextLabel.textContent = `✦ ${focused.title}`;
    }
  }

  function renderPopovers() {
    const snap = state.snapshot;
    if (!snap) return;

    // 1. Room Switcher Popover
    dom.roomPopover.hidden = state.openPopover !== 'room';
    dom.roomBtn.setAttribute('aria-expanded', String(state.openPopover === 'room'));
    if (state.openPopover === 'room') {
      dom.roomPopover.innerHTML = `
        <div class="popover-title">Stanze Spaziali</div>
        ${snap.rooms
          .map((r) => {
            const count = snap.bubbles.filter((b) => b.room_id === r.room_id && !b.archived).length;
            const active = r.room_id === snap.active_room_id;
            return `
              <button type="button" class="popover-item ${active ? 'is-active' : ''}"
                      data-switch-room="${escHtml(r.room_id)}">
                <span>${escHtml(ROOM_ICONS[r.icon] || '✦')} <strong>${escHtml(r.title)}</strong></span>
                <span class="tier-badge">${count} bolle</span>
              </button>`;
          })
          .join('')}
        <form id="new-room-form" class="popover-form">
          <input type="text" name="room_title" class="popover-input" placeholder="Nuova stanza…" required />
          <button type="submit" class="btn-secondary">+</button>
        </form>
      `;
      dom.roomPopover.querySelectorAll('[data-switch-room]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const rid = btn.dataset.switchRoom;
          state.openPopover = null;
          if (state.viewMode === 'detail') closeSplitDetail();
          await rpc.call('minosd.room.switch', { room_id: rid });
        });
      });
      dom.roomPopover.querySelector('#new-room-form')?.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        const fd = new FormData(ev.currentTarget);
        const title = String(fd.get('room_title') || '').trim();
        if (!title) return;
        const slug = title.toLowerCase().replace(/[^a-z0-9_-]+/g, '-');
        state.openPopover = null;
        await rpc.call('minosd.room.switch', {
          room_id: slug,
          title,
          create_if_missing: true,
        });
      });
    }

    // 2. UXP Lease & Panic Revoke Popover
    dom.leasePopover.hidden = state.openPopover !== 'lease';
    if (state.openPopover === 'lease') {
      const leases = snap.active_leases || [];
      dom.leasePopover.innerHTML = `
        <div class="popover-title">UXP Capability Leases Attivi</div>
        ${
          leases.length === 0
            ? `<div style="font-size:0.8rem;color:var(--minos-text-secondary);padding:6px 0;">
                 Nessun lease UXP attivo in questa sessione.
               </div>`
            : leases
                .slice(0, 6)
                .map(
                  (l) => `
                <div class="popover-item" style="cursor:default;">
                  <div>
                    <div style="font-size:0.8rem;font-weight:600;">${escHtml(
                      l.holder || l.principal || l.lease_id
                    )}</div>
                    <div style="font-size:0.7rem;color:var(--minos-text-secondary);">
                      ${escHtml((l.rid_prefixes || l.rids || ['ux://me/home/minos']).join(', '))}
                    </div>
                  </div>
                  <span class="tier-badge tier-frontier">UXP</span>
                </div>`
                )
                .join('')
        }
        <div style="margin-top:10px;display:flex;justify-content:flex-end;">
          <button type="button" id="panic-revoke-confirm-btn" class="btn-danger-outline" style="width:100%;">
            ⚡ Panic Revoke Tutti i Lease
          </button>
        </div>
      `;
      dom.leasePopover
        .querySelector('#panic-revoke-confirm-btn')
        ?.addEventListener('click', () => triggerPanicRevoke());
    }

    // 3. Sediment Archive Tray Popover
    dom.sedimentPopover.hidden = state.openPopover !== 'sediment';
    dom.sedimentBtn.setAttribute('aria-expanded', String(state.openPopover === 'sediment'));
    if (state.openPopover === 'sediment') {
      const sediment = getSedimentBubbles();
      dom.sedimentPopover.innerHTML = `
        <div class="popover-title">Sediment Archive (${sediment.length})</div>
        ${
          sediment.length === 0
            ? `<div style="font-size:0.8rem;color:var(--minos-text-secondary);padding:6px 0;">
                 Nessuna bolla in Sediment. Le bolle archiviate o oltre il limite attivo compaiono qui.
               </div>`
            : sediment
                .map((b) => {
                  const reason =
                    b.residency?.reason === 'capacity_overflow'
                      ? 'Overflow capacità'
                      : 'Archiviata';
                  return `
                  <div class="popover-item" style="cursor:default;">
                    <div style="min-width:0;flex:1;">
                      <div style="font-weight:600;font-size:0.84rem;">${escHtml(b.title)}</div>
                      <div style="font-size:0.72rem;color:var(--minos-text-secondary);">${escHtml(
                        reason
                      )} · ${escHtml(b.harness)}</div>
                    </div>
                    <div style="display:flex;gap:5px;">
                      <button type="button" class="inline-pill-btn" data-unarchive-bubble="${escHtml(
                        b.bubble_id
                      )}">Ripristina</button>
                      <button type="button" class="mini-icon-btn" data-pop-sediment="${escHtml(
                        b.bubble_id
                      )}" title="Elimina (8s Undo)">✕</button>
                    </div>
                  </div>`;
                })
                .join('')
        }
      `;
      dom.sedimentPopover.querySelectorAll('[data-unarchive-bubble]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const bid = btn.dataset.unarchiveBubble;
          state.openPopover = null;
          await rpc.call('minosd.bubble.unarchive', { bubble_id: bid });
        });
      });
      dom.sedimentPopover.querySelectorAll('[data-pop-sediment]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          const bid = btn.dataset.popSediment;
          await popBubbleWithUndo(bid);
        });
      });
    }
  }

  function renderApprovalGates() {
    const snap = state.snapshot;
    if (!snap) return;
    const pending = (snap.approvals || []).filter((a) => a.status === 'pending');
    const focused = getFocusedBubble();

    const targetContainer =
      state.viewMode === 'detail' ? dom.detailApprovalContainer : dom.globalApprovalSlot;
    const inactiveContainer =
      state.viewMode === 'detail' ? dom.globalApprovalSlot : dom.detailApprovalContainer;
    inactiveContainer.innerHTML = '';

    if (pending.length === 0) {
      targetContainer.innerHTML = '';
      return;
    }

    if (pluginCtx.genUi?.renderApprovalBanner) {
      pluginCtx.genUi.renderApprovalBanner({
        container: targetContainer,
        approvals: pending,
        bubbleId: focused?.bubble_id || pending[0].bubble_id,
        rpc,
      });
      return;
    }

    // Built-in OS-Trusted Approval Gate Renderer
    targetContainer.innerHTML = pending
      .map(
        (gate) => `
        <div class="approval-gate-card" data-approval-id="${escHtml(gate.approval_id)}">
          <div class="approval-gate-info">
            <div class="approval-eyebrow">🛡 OS-TRUSTED APPROVAL GATE · ${escHtml(
              String(gate.severity || 'high').toUpperCase()
            )}</div>
            <div class="approval-title">${escHtml(gate.title)}</div>
            <div class="approval-sub">${escHtml(gate.summary)} · Tool: <code>${escHtml(
              gate.tool_name
            )}</code></div>
          </div>
          <div class="approval-actions">
            <button type="button" class="btn-primary"
                    data-resolve-approval="${escHtml(gate.approval_id)}"
                    data-decision="allow_once">Allow Once</button>
            <button type="button" class="btn-secondary"
                    data-resolve-approval="${escHtml(gate.approval_id)}"
                    data-decision="allow_for_lease">Allow for Lease</button>
            <button type="button" class="btn-danger-outline"
                    data-resolve-approval="${escHtml(gate.approval_id)}"
                    data-decision="deny">Deny</button>
          </div>
        </div>`
      )
      .join('');

    targetContainer.querySelectorAll('[data-resolve-approval]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const approvalId = btn.dataset.resolveApproval;
        const decision = btn.dataset.decision;
        const gate = pending.find((a) => a.approval_id === approvalId);
        await rpc.call('minosd.approval.resolve', {
          approval_id: approvalId,
          confirm_token: gate?.confirm_token || '',
          decision,
        });
      });
    });
  }

  function renderSpatialHubAndStage() {
    const snap = state.snapshot;
    if (!snap) return;
    const profile = profileEngine.getProfile();
    const activeBubbles = getRoomBubbles(false);
    const focused = getFocusedBubble();

    const layoutItems = computeTopologyLayout({
      bubbles: activeBubbles,
      focusedBubbleId: focused?.bubble_id || null,
      topology: profile.layout.topology,
      cardDensity: profile.layout.card_density,
      viewMode: state.viewMode,
      detailSplitRatio: profile.layout.detail_split_ratio,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
    });

    const focusedLenses = focused ? getBubbleLenses(focused) : [];
    stage.syncLayoutTargets({
      layoutItems,
      focusedBubbleId: focused?.bubble_id || null,
      viewMode: state.viewMode,
      lensCount: focusedLenses.length,
    });

    dom.hubStage.hidden = state.viewMode !== 'hub';
    dom.detailStage.hidden = state.viewMode !== 'detail';

    if (state.viewMode === 'hub') {
      renderHubCards(activeBubbles, layoutItems, profile);
    } else {
      renderSplitDetail(focused, activeBubbles);
    }
  }

  function renderHubCards(activeBubbles, layoutItems, profile) {
    const byId = new Map(activeBubbles.map((b) => [b.bubble_id, b]));
    const isDockedColumns = profile.layout.topology === 'docked-columns';

    dom.bubbleNodesLayer.innerHTML = layoutItems
      .map((item) => {
        const b = byId.get(item.bubble_id);
        if (!b) return '';
        const lenses = getBubbleLenses(b);
        const isZenWhisper = item.role === 'zen-whisper';
        const awaiting = b.status === 'awaiting_approval';

        return `
          <article
            class="bubble-card ${item.focused ? 'is-focused' : ''} ${
              isZenWhisper ? 'is-zen-whisper' : ''
            } ${awaiting ? 'is-awaiting-approval' : ''}"
            data-bubble-card="${escHtml(b.bubble_id)}"
            style="left:${item.x}px; top:${item.y}px; width:${item.cardWidth}px; height:${item.cardHeight}px;"
          >
            <div class="bubble-card-top">
              <div class="bubble-headings">
                <div class="bubble-title-row">
                  <span class="bubble-status-dot status-${escHtml(b.status)}"></span>
                  <h3 class="bubble-title">${escHtml(b.title)}</h3>
                </div>
                <p class="bubble-subtitle">${escHtml(b.subtitle || b.workspace_dir)}</p>
              </div>
              ${isZenWhisper ? '' : focusRingSvgMarkup(b.bubble_id, b.focus_pct)}
            </div>

            <div class="bubble-card-footer">
              <div class="badge-row">
                <span class="tier-badge tier-${escHtml(b.model_tier)}">${escHtml(
                  String(b.model_tier).toUpperCase()
                )}</span>
                <span class="harness-badge">${escHtml(b.harness)}</span>
                ${
                  lenses.length > 0
                    ? `<span class="lens-count-badge">${lenses.length} lenti</span>`
                    : ''
                }
              </div>
              <div class="bubble-quick-actions">
                <button type="button" class="mini-icon-btn" data-open-detail="${escHtml(
                  b.bubble_id
                )}" title="Apri Lenti & Dettaglio">↗</button>
                <button type="button" class="mini-icon-btn" data-archive-bubble="${escHtml(
                  b.bubble_id
                )}" title="Archivia in Sediment">⏷</button>
                <button type="button" class="mini-icon-btn" data-hold-pop-btn="${escHtml(
                  b.bubble_id
                )}" title="Tieni premuto per chiudere la bolla (Hold-to-Pop)">✕</button>
              </div>
            </div>
          </article>
        `;
      })
      .join('');

    bindBubbleCardInteractions(dom.bubbleNodesLayer);

    // In `docked-columns`, render the clean right-hand workspace summary alongside the left dock rail!
    dom.columnsOverview.hidden = !isDockedColumns || activeBubbles.length === 0;
    if (isDockedColumns && activeBubbles.length > 0) {
      const focused = getFocusedBubble();
      const tasks = (state.snapshot?.tasks || []).filter(
        (t) => t.room_id === state.snapshot?.active_room_id
      );
      dom.columnsOverview.innerHTML = `
        <div style="display:flex;align-items:center;justify-content:space-between;gap:12px;">
          <div>
            <div class="studio-eyebrow">VISTA COLONNE · ${escHtml(
              getActiveRoom()?.title || ''
            )}</div>
            <h2 style="margin:4px 0 0;font-size:1.2rem;">${escHtml(
              focused?.title || 'Workspace'
            )}</h2>
            <p style="margin:4px 0 0;font-size:0.84rem;color:var(--minos-text-secondary);">
              ${escHtml(focused?.subtitle || '')}
            </p>
          </div>
          ${
            focused
              ? `<button type="button" class="btn-primary" id="col-open-split-btn">
                   Apri Lenti & Whiteboard ↗
                 </button>`
              : ''
          }
        </div>

        <div class="task-list">
          <div class="studio-section-label">Azioni Stanza (${tasks.length})</div>
          ${tasks
            .slice(0, 5)
            .map(
              (t) => `
              <div class="task-row ${t.status === 'done' ? 'is-done' : ''}">
                <label class="task-check-label">
                  <input type="checkbox" data-col-toggle-task="${escHtml(t.task_id)}" ${
                    t.status === 'done' ? 'checked' : ''
                  } />
                  <span class="task-title-text">${escHtml(t.title)}</span>
                </label>
                <span class="tier-badge">${escHtml(t.priority)}</span>
              </div>`
            )
            .join('')}
        </div>
      `;
      dom.columnsOverview
        .querySelector('#col-open-split-btn')
        ?.addEventListener('click', () => focused && openSplitDetail(focused.bubble_id));
      dom.columnsOverview.querySelectorAll('[data-col-toggle-task]').forEach((chk) => {
        chk.addEventListener('change', () =>
          rpc.call('minosd.task.toggle', { task_id: chk.dataset.colToggleTask })
        );
      });
    }
  }

  function renderSplitDetail(focused, activeBubbles) {
    if (!focused) {
      closeSplitDetail();
      return;
    }

    // 1. Left Hero Summary & Controls
    const harnesses = ['claude-code', 'codex', 'gemini', 'dsh', 'opencode', 'mock'];
    dom.detailHeroCard.innerHTML = `
      <div class="detail-hero-topbar">
        <button type="button" id="back-to-hub-btn" class="back-hub-btn">← Spazio (Esc)</button>
        <div style="display:flex;align-items:center;gap:6px;">
          <select id="detail-harness-select" class="harness-select" aria-label="Harness Agente">
            ${harnesses
              .map(
                (h) =>
                  `<option value="${h}" ${focused.harness === h ? 'selected' : ''}>${h}</option>`
              )
              .join('')}
          </select>
          <button type="button" class="mini-icon-btn" id="detail-archive-btn" title="Archivia in Sediment">⏷</button>
          <button type="button" class="mini-icon-btn" id="detail-pop-btn" title="Chiudi bolla (8s Undo)">✕</button>
        </div>
      </div>

      <div style="display:flex;align-items:center;justify-content:space-between;gap:12px;">
        <div style="min-width:0;">
          <div class="bubble-title-row">
            <span class="bubble-status-dot status-${escHtml(focused.status)}"></span>
            <h2 class="bubble-title" style="font-size:1.08rem;">${escHtml(focused.title)}</h2>
          </div>
          <p class="bubble-subtitle">${escHtml(focused.subtitle)}</p>
        </div>
        ${focusRingSvgMarkup(focused.bubble_id, focused.focus_pct)}
      </div>
    `;

    dom.detailHeroCard
      .querySelector('#back-to-hub-btn')
      ?.addEventListener('click', () => closeSplitDetail());
    dom.detailHeroCard
      .querySelector('#detail-harness-select')
      ?.addEventListener('change', (ev) => {
        rpc.call('minosd.harness.switch', {
          bubble_id: focused.bubble_id,
          harness: ev.target.value,
        });
      });
    dom.detailHeroCard.querySelector('#detail-archive-btn')?.addEventListener('click', async () => {
      await rpc.call('minosd.bubble.archive', { bubble_id: focused.bubble_id });
      closeSplitDetail();
    });
    dom.detailHeroCard.querySelector('#detail-pop-btn')?.addEventListener('click', async () => {
      await popBubbleWithUndo(focused.bubble_id);
    });
    bindFocusRingDrag(dom.detailHeroCard);

    // 2. Conversation Stream
    const msgs = focused.messages || [];
    dom.detailMessages.innerHTML = msgs
      .map(
        (m) => `
        <div class="msg-bubble role-${escHtml(m.role)}">
          <div class="msg-role-meta">${escHtml(m.role)}</div>
          <div>${escHtml(m.content)}</div>
        </div>`
      )
      .join('');
    dom.detailMessages.scrollTop = dom.detailMessages.scrollHeight;

    // 3. Docked Sibling Bubbles Strip
    dom.detailSiblings.innerHTML = activeBubbles
      .map(
        (b) => `
        <button type="button" class="sibling-chip ${
          b.bubble_id === focused.bubble_id ? 'is-active' : ''
        }" data-switch-detail-bubble="${escHtml(b.bubble_id)}">
          ${escHtml(b.title)} · ${b.focus_pct}%
        </button>`
      )
      .join('');
    dom.detailSiblings.querySelectorAll('[data-switch-detail-bubble]').forEach((btn) => {
      btn.addEventListener('click', () => focusBubble(btn.dataset.switchDetailBubble));
    });

    // 4. Right Whiteboard Lens Nav & Active Lens Surface
    const lenses = getBubbleLenses(focused);
    const activeLens =
      lenses.find((l) => l.lens_id === focused.active_lens_id) || lenses[0] || null;
    const navStyle = profileEngine.getProfile().navigation.lens_nav_style;
    const room = getActiveRoom();

    const quickAddButtons = [
      ['todo', '+ Todo'],
      ['emails', '+ Email'],
      ['chart', '+ Chart'],
      ['pdf', '+ PDF'],
      ['terminal', '>_ Shell'],
      ['trace', '◈ Trace'],
    ]
      .map(
        ([kind, label]) =>
          `<button type="button" class="lens-add-btn" data-add-catalog-lens="${kind}">${label}</button>`
      )
      .join('');

    if (navStyle === 'minimal-breadcrumbs') {
      dom.lensNavBar.innerHTML = `
        <div class="breadcrumb-trail">
          <span>${escHtml(room?.title || 'Room')}</span>
          <span>/</span>
          <span>${escHtml(focused.title)}</span>
          <span>/</span>
          <select id="breadcrumb-lens-select" class="harness-select">
            ${
              lenses.length === 0
                ? '<option value="">Nessuna lente</option>'
                : lenses
                    .map(
                      (l) =>
                        `<option value="${escHtml(l.lens_id)}" ${
                          l.lens_id === activeLens?.lens_id ? 'selected' : ''
                        }>${escHtml(l.title)}</option>`
                    )
                    .join('')
            }
          </select>
        </div>
        <div class="lens-add-group">${quickAddButtons}</div>
      `;
      dom.lensNavBar
        .querySelector('#breadcrumb-lens-select')
        ?.addEventListener('change', (ev) => {
          selectBubbleLens(focused, ev.target.value);
        });
    } else {
      dom.lensNavBar.innerHTML = `
        <div class="lens-tabs-group">
          ${lenses
            .map((l, idx) => {
              const ck = l.spec?.kind === 'mcp_app' ? 'mcp_app' : l.spec?.catalog_kind;
              const icon = LENS_ICONS[ck] || '◈';
              const isAct = l.lens_id === activeLens?.lens_id;
              const keybindBadge =
                navStyle === 'keybind-tabs' && idx < 9
                  ? `<span class="keybind-tag">Alt+${idx + 1}</span>`
                  : '';
              return `
                <button type="button" class="lens-tab-btn ${isAct ? 'is-active' : ''}"
                        data-select-lens="${escHtml(l.lens_id)}">
                  ${keybindBadge}
                  <span>${escHtml(icon)} ${escHtml(l.title)}</span>
                  <span class="lens-close-x" data-close-lens="${escHtml(
                    l.lens_id
                  )}" title="Chiudi lente">×</span>
                </button>`;
            })
            .join('')}
        </div>
        <div class="lens-add-group">${quickAddButtons}</div>
      `;

      dom.lensNavBar.querySelectorAll('[data-select-lens]').forEach((btn) => {
        btn.addEventListener('click', (ev) => {
          const closeId = ev.target?.dataset?.closeLens;
          if (closeId) {
            ev.stopPropagation();
            if (state.mountedPersistentLensKey?.includes(closeId)) {
              teardownMountedLens();
            }
            rpc.call('minosd.lens.close', { lens_id: closeId });
            return;
          }
          selectBubbleLens(focused, btn.dataset.selectLens);
        });
      });
    }

    dom.lensNavBar.querySelectorAll('[data-add-catalog-lens]').forEach((btn) => {
      btn.addEventListener('click', () => {
        openCatalogLens(focused.bubble_id, btn.dataset.addCatalogLens);
      });
    });

    mountActiveLensSurface(focused, activeLens);
  }

  function selectBubbleLens(bubble, lensId) {
    bubble.active_lens_id = lensId;
    renderSplitDetail(bubble, getRoomBubbles(false));
  }

  function teardownMountedLens() {
    if (typeof state.activeLensCleanup === 'function') {
      try {
        state.activeLensCleanup();
      } catch {}
    }
    state.activeLensCleanup = null;
    state.mountedPersistentLensKey = null;
  }

  function mountActiveLensSurface(bubble, lens) {
    const container = dom.lensSurfaceContainer;
    if (!lens) {
      teardownMountedLens();
      container.innerHTML = `
        <div style="height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;color:var(--minos-text-secondary);gap:10px;">
          <div style="font-size:1.5rem;">◈</div>
          <div>Nessuna lente aperta su questa bolla. Apri <strong>+ Todo</strong>, <strong>+ Chart</strong> o <strong>&gt;_ Shell</strong>.</div>
        </div>`;
      return;
    }

    const isPersistentKind =
      lens.spec?.kind === 'mcp_app' ||
      lens.spec?.catalog_kind === 'terminal' ||
      lens.spec?.catalog_kind === 'trace';
    const persistentKey = `${bubble.bubble_id}::${lens.lens_id}`;

    // Keep live MCP App iframes and PTY terminals mounted across unrelated state ticks!
    if (isPersistentKind && state.mountedPersistentLensKey === persistentKey) {
      return;
    }

    teardownMountedLens();
    container.innerHTML = '';

    // 1. Primary delegation to `./genui/index.js` if present
    if (pluginCtx.genUi?.renderLensSurface) {
      const cleanup = pluginCtx.genUi.renderLensSurface({
        container,
        bubble,
        lens,
        snapshot: state.snapshot,
        rpc,
        uiProfile: profileEngine.getProfile(),
        onOpenCatalogLens: (ck, title, props) =>
          openCatalogLens(bubble.bubble_id, ck, title, props),
      });
      if (typeof cleanup === 'function') {
        state.activeLensCleanup = cleanup;
      }
      if (isPersistentKind) {
        state.mountedPersistentLensKey = persistentKey;
      }
      return;
    }

    // 2. Direct delegation to `./hood-latch/index.js` for terminal/trace if genui is absent
    const ck = lens.spec?.catalog_kind;
    if (ck === 'terminal' && pluginCtx.hoodLatch?.renderTerminalLens) {
      const cleanup = pluginCtx.hoodLatch.renderTerminalLens({
        container,
        bubble,
        lens,
        snapshot: state.snapshot,
        rpc,
      });
      if (typeof cleanup === 'function') state.activeLensCleanup = cleanup;
      state.mountedPersistentLensKey = persistentKey;
      return;
    }
    if (ck === 'trace' && pluginCtx.hoodLatch?.renderTraceLens) {
      const cleanup = pluginCtx.hoodLatch.renderTraceLens({
        container,
        bubble,
        lens,
        snapshot: state.snapshot,
        rpc,
      });
      if (typeof cleanup === 'function') state.activeLensCleanup = cleanup;
      state.mountedPersistentLensKey = persistentKey;
      return;
    }

    // 3. Built-in Zero-Dependency Fallback Renderer (works 100% standalone on `ui-core`!)
    if (isPersistentKind) {
      state.mountedPersistentLensKey = persistentKey;
    }
    state.activeLensCleanup = renderBuiltinFallbackLens({ container, bubble, lens });
  }

  function renderBuiltinFallbackLens({ container, bubble, lens }) {
    if (lens.spec?.kind === 'mcp_app') {
      const port = window.location.port || '4319';
      const src = `http://${encodeURIComponent(lens.spec.view_uuid)}.views.localhost:${port}/frame`;
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">⬡ ${escHtml(lens.title)}</h3>
            <span class="tier-badge">SEP-1865 Isolated Origin</span>
          </div>
          <iframe
            class="mcp-app-iframe"
            src="${escHtml(src)}"
            sandbox="allow-scripts allow-forms"
            referrerpolicy="no-referrer"
          ></iframe>
        </div>`;
      return null;
    }

    const ck = lens.spec?.catalog_kind || 'todo';
    const props = lens.spec?.props || {};

    if (ck === 'todo') {
      const tasks = (state.snapshot?.tasks || []).filter(
        (t) =>
          t.bubble_id === bubble.bubble_id ||
          (!props.filter_bubble && t.room_id === bubble.room_id)
      );
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">☑ ${escHtml(lens.title)}</h3>
            <span class="tier-badge">${tasks.filter((t) => t.status === 'done').length}/${
              tasks.length
            } completati</span>
          </div>
          <div class="task-list">
            ${tasks
              .map(
                (t) => `
                <div class="task-row ${t.status === 'done' ? 'is-done' : ''}">
                  <label class="task-check-label">
                    <input type="checkbox" data-fallback-task="${escHtml(t.task_id)}" ${
                      t.status === 'done' ? 'checked' : ''
                    } />
                    <div>
                      <div class="task-title-text" style="font-weight:500;">${escHtml(
                        t.title
                      )}</div>
                      ${
                        t.notes
                          ? `<div style="font-size:0.75rem;color:var(--minos-text-secondary);">${escHtml(
                              t.notes
                            )}</div>`
                          : ''
                      }
                    </div>
                  </label>
                  <span class="tier-badge">${escHtml(t.priority)}</span>
                </div>`
              )
              .join('')}
          </div>
          <form id="fallback-add-task-form" class="popover-form">
            <input type="text" name="title" class="popover-input" placeholder="Aggiungi nuova azione…" required />
            <button type="submit" class="btn-primary">+ Task</button>
          </form>
        </div>`;

      container.querySelectorAll('[data-fallback-task]').forEach((chk) => {
        chk.addEventListener('change', () =>
          rpc.call('minosd.task.toggle', { task_id: chk.dataset.fallbackTask })
        );
      });
      container.querySelector('#fallback-add-task-form')?.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        const fd = new FormData(ev.currentTarget);
        const title = String(fd.get('title') || '').trim();
        if (!title) return;
        await rpc.call('minosd.task.upsert', {
          bubble_id: bubble.bubble_id,
          room_id: bubble.room_id,
          title,
        });
      });
      return null;
    }

    if (ck === 'emails') {
      const messages = props.messages || [];
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">✉ ${escHtml(lens.title)}</h3>
            <span class="tier-badge tier-frontier">${messages.length} messaggi</span>
          </div>
          ${messages
            .map(
              (m) => `
              <div class="email-thread-card">
                <div style="display:flex;justify-content:space-between;font-size:0.78rem;color:var(--minos-text-secondary);">
                  <strong>${escHtml(m.from)}</strong>
                  <span class="tier-badge">${escHtml(m.priority || 'normal')}</span>
                </div>
                <div style="font-weight:600;margin:4px 0;">${escHtml(m.subject)}</div>
                <div style="font-size:0.84rem;color:var(--minos-text-secondary);">${escHtml(
                  m.snippet
                )}</div>
              </div>`
            )
            .join('')}
        </div>`;
      return null;
    }

    if (ck === 'chart') {
      const labels = props.labels || ['Q1', 'Q2', 'Q3', 'Q4'];
      const series = props.series || [{ name: 'Metric', values: [12, 19, 15, 22] }];
      const unit = props.unit || '';
      const allVals = series.flatMap((s) => s.values || []);
      const maxVal = Math.max(1, ...allVals);

      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">📊 ${escHtml(lens.title)}</h3>
            <span class="tier-badge">Unità: ${escHtml(unit || 'val')}</span>
          </div>
          <div style="display:flex;flex-direction:column;gap:14px;padding-top:8px;">
            ${labels
              .map(
                (lbl, idx) => `
                <div>
                  <div style="font-size:0.78rem;font-weight:600;margin-bottom:4px;">${escHtml(
                    lbl
                  )}</div>
                  <div style="display:flex;flex-direction:column;gap:5px;">
                    ${series
                      .map((s, sIdx) => {
                        const v = Number(s.values?.[idx] ?? 0);
                        const wPct = Math.round((v / maxVal) * 100);
                        const barCol =
                          sIdx === 0
                            ? 'var(--minos-accent-primary)'
                            : 'var(--minos-accent-secondary)';
                        return `
                          <div style="display:flex;align-items:center;gap:10px;font-size:0.76rem;">
                            <span style="width:140px;color:var(--minos-text-secondary);">${escHtml(
                              s.name
                            )}</span>
                            <div style="flex:1;height:10px;background:rgba(148,163,184,0.14);border-radius:999px;overflow:hidden;">
                              <div style="width:${wPct}%;height:100%;background:${barCol};border-radius:999px;"></div>
                            </div>
                            <strong style="width:62px;text-align:right;">${v} ${escHtml(
                              unit
                            )}</strong>
                          </div>`;
                      })
                      .join('')}
                  </div>
                </div>`
              )
              .join('')}
          </div>
        </div>`;
      return null;
    }

    if (ck === 'pdf') {
      const highlights = props.highlights || [];
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">📄 ${escHtml(lens.title)}</h3>
            <span class="tier-badge">Pag. ${escHtml(props.active_page || 1)} / ${escHtml(
              props.pages || 1
            )}</span>
          </div>
          <div style="font-family:var(--minos-mono-family);font-size:0.75rem;color:var(--minos-text-secondary);">
            RID: ${escHtml(props.rid || 'ux://me/home/minos/document.pdf')}
          </div>
          ${highlights
            .map(
              (h) => `
              <div class="pdf-highlight-card">
                <span style="color:var(--minos-accent-primary);font-weight:700;">❝</span>
                ${escHtml(h)}
              </div>`
            )
            .join('')}
        </div>`;
      return null;
    }

    if (ck === 'terminal') {
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">&gt;_ ${escHtml(lens.title)}</h3>
            <span class="tier-badge">Persistent PTY</span>
          </div>
          <div class="pty-fallback-box">
            <pre id="fallback-pty-pre" class="pty-fallback-output">Connessione a minosd.pty.open…</pre>
            <form id="fallback-pty-form" style="display:flex;gap:6px;">
              <input type="text" id="fallback-pty-input" class="popover-input" style="color:#ECFEFF;" placeholder="Comando shell (es. ls, pwd, status)…" autocomplete="off" />
              <button type="submit" class="btn-secondary">Invia</button>
            </form>
          </div>
        </div>`;

      const pre = container.querySelector('#fallback-pty-pre');
      const form = container.querySelector('#fallback-pty-form');
      const inp = container.querySelector('#fallback-pty-input');
      let currentPtyId = null;

      rpc
        .call('minosd.pty.open', { bubble_id: bubble.bubble_id, cols: 100, rows: 28 })
        .then(async (res) => {
          currentPtyId = res.pty_id;
          const hist = await rpc.call('minosd.pty.history', { pty_id: currentPtyId });
          if (pre && hist?.data_b64) {
            pre.textContent = atob(hist.data_b64);
            pre.scrollTop = pre.scrollHeight;
          }
        })
        .catch((err) => {
          if (pre) pre.textContent = `PTY error: ${err.message}`;
        });

      const unsub = rpc.onEvent((ev) => {
        if ((ev.type === 'pty.output' || ev.event === 'pty.output') && ev.pty_id === currentPtyId) {
          if (pre) {
            pre.textContent += ev.text || (ev.data_b64 ? atob(ev.data_b64) : '');
            pre.scrollTop = pre.scrollHeight;
          }
        }
      });

      form?.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        if (!currentPtyId || !inp) return;
        const cmd = inp.value;
        inp.value = '';
        await rpc.call('minosd.pty.input', {
          pty_id: currentPtyId,
          data_b64: btoa(`${cmd}\n`),
        });
      });

      return () => unsub();
    }

    if (ck === 'trace') {
      container.innerHTML = `
        <div class="fallback-lens-card">
          <div class="fallback-lens-header">
            <h3 class="fallback-lens-title">◈ ${escHtml(lens.title)}</h3>
            <span class="tier-badge">trace.jsonl</span>
          </div>
          <div id="fallback-trace-list" class="task-list">Caricamento eventi…</div>
        </div>`;
      const listEl = container.querySelector('#fallback-trace-list');
      const load = () => {
        rpc
          .call('minosd.trace.list', { bubble_id: bubble.bubble_id, limit: 30 })
          .then((res) => {
            if (!listEl) return;
            const evs = res.events || [];
            listEl.innerHTML = evs
              .slice()
              .reverse()
              .map(
                (e) => `
                <div class="task-row">
                  <div>
                    <strong style="font-family:var(--minos-mono-family);font-size:0.76rem;color:var(--minos-accent-primary);">${escHtml(
                      e.kind
                    )}</strong>
                    <div style="font-size:0.82rem;">${escHtml(e.summary || JSON.stringify(e))}</div>
                  </div>
                  <span class="tier-badge">#${escHtml(e.seq)}</span>
                </div>`
              )
              .join('');
          })
          .catch(() => {});
      };
      load();
      const unsub = rpc.onEvent((ev) => {
        if (ev.type === 'trace.event') load();
      });
      return () => unsub();
    }

    container.innerHTML = `
      <div class="fallback-lens-card">
        <h3 class="fallback-lens-title">${escHtml(lens.title)}</h3>
        <pre style="font-family:var(--minos-mono-family);font-size:0.78rem;white-space:pre-wrap;">${escHtml(
          JSON.stringify(props, null, 2)
        )}</pre>
      </div>`;
    return null;
  }

  function renderStudio() {
    dom.studioDrawer.hidden = !state.studioOpen;
    dom.customizeBtn.setAttribute('aria-expanded', String(state.studioOpen));
    if (!state.studioOpen || !state.snapshot) return;

    renderPersonalizationStudio({
      container: dom.studioDrawer,
      profile: profileEngine.getProfile(),
      computedContrast: profileEngine.getComputedContrast(),
      uiHistory: state.snapshot.ui_history,
      guardrailNotice: state.studioGuardrailNotice,
      onAdaptPatch: (patch, reason) => adaptUiWithFeedback(patch, reason),
      onRollback: () => rollbackUi(),
      onReset: () => resetUi('Safe-Mode Factory Reset (Studio)'),
      onClose: () => {
        state.studioOpen = false;
        renderStudio();
      },
    });
  }

  function renderToastStack() {
    const now = Date.now();
    state.systemToasts = state.systemToasts.filter((t) => t.expiresAt > now);
    const pops = (state.snapshot?.pop_snapshots || []).filter((p) => p.expires_at_ms > now);

    const popMarkup = pops
      .map((p) => {
        const remSec = Math.max(0, (p.expires_at_ms - now) / 1000).toFixed(1);
        return `
          <div class="toast-card is-pop-undo">
            <span>Bolla <strong>${escHtml(p.title)}</strong> chiusa (${remSec}s)</span>
            <button type="button" class="btn-primary" data-restore-pop="${escHtml(
              p.bubble_id
            )}">Annulla</button>
          </div>`;
      })
      .join('');

    const sysMarkup = state.systemToasts
      .slice(-2)
      .map(
        (t) => `
        <div class="toast-card">
          <span>${escHtml(t.text)}</span>
        </div>`
      )
      .join('');

    dom.toastStack.innerHTML = popMarkup + sysMarkup;

    dom.toastStack.querySelectorAll('[data-restore-pop]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const bid = btn.dataset.restorePop;
        try {
          await rpc.call('minosd.bubble.restore', { bubble_id: bid });
          pushSystemToast('✓ Bolla ripristinata con lenti e focus intatti');
        } catch (err) {
          pushSystemToast(`Ripristino scaduto: ${err.message}`);
        }
      });
    });
  }

  function renderAll() {
    if (!state.snapshot) return;
    profileEngine.applyProfile(state.snapshot.ui_profile);
    renderTopBar();
    renderPopovers();
    renderApprovalGates();
    renderSpatialHubAndStage();
    renderStudio();
    renderToastStack();
  }

  // ==========================================================================
  // Interactive Gestures: Focus-% Ring Drag & Hold-to-Pop Tension Ring
  // ==========================================================================

  function bindFocusRingDrag(rootEl) {
    rootEl.querySelectorAll('[data-focus-ring]').forEach((ringEl) => {
      ringEl.addEventListener('pointerdown', (ev) => {
        ev.stopPropagation();
        ev.preventDefault();
        const bid = ringEl.dataset.focusRing;
        const bubble = state.snapshot?.bubbles.find((b) => b.bubble_id === bid);
        if (!bubble) return;

        const startY = ev.clientY;
        const startPct = bubble.focus_pct ?? 25;
        let currentPct = startPct;
        ringEl.setPointerCapture(ev.pointerId);

        const labelEl = ringEl.querySelector('.focus-ring-label');
        const arcEl = ringEl.querySelector('.focus-ring-value');
        const circ = 2 * Math.PI * 17.5;

        const onMove = (moveEv) => {
          const dy = startY - moveEv.clientY;
          currentPct = Math.max(0, Math.min(100, Math.round(startPct + dy * 0.65)));
          if (labelEl) labelEl.textContent = `${currentPct}%`;
          if (arcEl) arcEl.setAttribute('stroke-dashoffset', (circ * (1 - currentPct / 100)).toFixed(2));
          stage.wake('focus_drag');
        };

        const onUp = async (upEv) => {
          ringEl.removeEventListener('pointermove', onMove);
          ringEl.removeEventListener('pointerup', onUp);
          ringEl.removeEventListener('pointercancel', onUp);
          try {
            ringEl.releasePointerCapture(upEv.pointerId);
          } catch {}
          if (currentPct !== startPct) {
            await rpc.call('minosd.harness.switch', {
              bubble_id: bid,
              focus_pct: currentPct,
            });
          }
        };

        ringEl.addEventListener('pointermove', onMove);
        ringEl.addEventListener('pointerup', onUp);
        ringEl.addEventListener('pointercancel', onUp);
      });
    });
  }

  async function popBubbleWithUndo(bubbleId) {
    stage.triggerPopBurst(bubbleId);
    if (state.viewMode === 'detail' && state.snapshot?.focused_bubble_id === bubbleId) {
      closeSplitDetail();
    }
    await rpc.call('minosd.bubble.pop', { bubble_id: bubbleId });
  }

  function startHoldToPopGesture(ev, bubbleId, immediateWindup = false) {
    const startX = ev.clientX;
    const startY = ev.clientY;
    const startedAt = performance.now();
    const delayMs = immediateWindup ? 0 : 180;
    const durationMs = immediateWindup ? 650 : 780;
    let raf = null;
    let cancelled = false;
    let completed = false;

    const cleanup = () => {
      cancelled = true;
      if (raf) cancelAnimationFrame(raf);
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onEnd);
      window.removeEventListener('pointercancel', onEnd);
      if (!completed) {
        stage.setHoldToPopState({ bubbleId: null, progress: 0 });
      }
    };

    const onMove = (mEv) => {
      if (Math.hypot(mEv.clientX - startX, mEv.clientY - startY) > 14) {
        cleanup();
      }
    };

    const onEnd = () => cleanup();

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onEnd);
    window.addEventListener('pointercancel', onEnd);

    const tick = (now) => {
      if (cancelled) return;
      const elapsed = now - startedAt;
      if (elapsed > delayMs) {
        const progress = Math.min(1, (elapsed - delayMs) / durationMs);
        stage.setHoldToPopState({ bubbleId, progress });
        if (progress >= 1) {
          completed = true;
          cleanup();
          popBubbleWithUndo(bubbleId);
          return;
        }
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
  }

  function bindBubbleCardInteractions(layerEl) {
    bindFocusRingDrag(layerEl);

    layerEl.querySelectorAll('[data-open-detail]').forEach((btn) => {
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        openSplitDetail(btn.dataset.openDetail);
      });
    });

    layerEl.querySelectorAll('[data-archive-bubble]').forEach((btn) => {
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        rpc.call('minosd.bubble.archive', { bubble_id: btn.dataset.archiveBubble });
      });
    });

    layerEl.querySelectorAll('[data-hold-pop-btn]').forEach((btn) => {
      btn.addEventListener('pointerdown', (ev) => {
        ev.stopPropagation();
        startHoldToPopGesture(ev, btn.dataset.holdPopBtn, true);
      });
    });

    layerEl.querySelectorAll('[data-bubble-card]').forEach((cardEl) => {
      const bid = cardEl.dataset.bubbleCard;

      cardEl.addEventListener('pointerdown', (ev) => {
        if (
          ev.button !== 0 ||
          ev.target.closest('button') ||
          ev.target.closest('[data-focus-ring]')
        ) {
          return;
        }
        startHoldToPopGesture(ev, bid, false);
      });

      cardEl.addEventListener('click', (ev) => {
        if (ev.target.closest('button') || ev.target.closest('[data-focus-ring]')) return;
        if (state.snapshot?.focused_bubble_id === bid) {
          openSplitDetail(bid);
        } else {
          focusBubble(bid);
        }
      });

      cardEl.addEventListener('dblclick', () => {
        openSplitDetail(bid);
      });
    });
  }

  // ==========================================================================
  // Orizzonte Push-to-Talk Voice (`Space` Hold + WebAudio / Simulated Fallback)
  // ==========================================================================

  async function startVoiceCapture() {
    if (state.voice.active) return;
    state.voice.active = true;
    state.voice.transcript = '';
    dom.omniVoiceBtn.classList.add('is-active');
    dom.topbarMicBtn.classList.add('is-recording');
    dom.omniInput.placeholder = '🎙 Orizzonte in ascolto… Rilascia per inviare';

    // Optional Web Speech API recognition if browser supports it offline/locally
    const SpeechRec = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (SpeechRec) {
      try {
        const rec = new SpeechRec();
        rec.lang = 'it-IT';
        rec.interimResults = true;
        rec.onresult = (ev) => {
          let txt = '';
          for (let i = 0; i < ev.results.length; i++) {
            txt += ev.results[i][0].transcript;
          }
          state.voice.transcript = txt;
          dom.omniInput.value = txt;
        };
        rec.start();
        state.voice.recognition = rec;
      } catch {}
    }

    // Try WebAudio microphone level analyser, falling back cleanly to simulated cadence
    let useSimulated = true;
    if (navigator.mediaDevices?.getUserMedia && typeof AudioContext !== 'undefined') {
      try {
        const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
        if (!state.voice.active) {
          stream.getTracks().forEach((t) => t.stop());
          return;
        }
        const audioCtx = new AudioContext();
        const source = audioCtx.createMediaStreamSource(stream);
        const analyser = audioCtx.createAnalyser();
        analyser.fftSize = 256;
        source.connect(analyser);
        state.voice.stream = stream;
        state.voice.audioCtx = audioCtx;
        state.voice.analyser = analyser;
        useSimulated = false;
      } catch {
        useSimulated = true;
      }
    }

    const buf = state.voice.analyser ? new Uint8Array(state.voice.analyser.fftSize) : null;
    const pumpAudioLevel = (now) => {
      if (!state.voice.active) return;
      let level = 0.45;
      if (!useSimulated && state.voice.analyser && buf) {
        state.voice.analyser.getByteTimeDomainData(buf);
        let sumSq = 0;
        for (let i = 0; i < buf.length; i++) {
          const v = (buf[i] - 128) / 128;
          sumSq += v * v;
        }
        level = Math.min(1, Math.sqrt(sumSq / buf.length) * 4.2 + 0.15);
      } else {
        level =
          0.35 +
          0.3 * Math.sin(now * 0.011) +
          0.2 * Math.cos(now * 0.027);
      }
      stage.setVoiceState({ active: true, level });
      state.voice.rafId = requestAnimationFrame(pumpAudioLevel);
    };
    state.voice.rafId = requestAnimationFrame(pumpAudioLevel);
  }

  async function stopVoiceCapture() {
    if (!state.voice.active) return;
    state.voice.active = false;
    dom.omniVoiceBtn.classList.remove('is-active');
    dom.topbarMicBtn.classList.remove('is-recording');
    dom.omniInput.placeholder = "Scrivi un intento, +Nuova bolla, o 'personalizza ui'…";
    stage.setVoiceState({ active: false, level: 0 });

    if (state.voice.rafId) {
      cancelAnimationFrame(state.voice.rafId);
      state.voice.rafId = null;
    }
    if (state.voice.recognition) {
      try {
        state.voice.recognition.stop();
      } catch {}
      state.voice.recognition = null;
    }
    if (state.voice.stream) {
      state.voice.stream.getTracks().forEach((t) => t.stop());
      state.voice.stream = null;
    }
    if (state.voice.audioCtx) {
      state.voice.audioCtx.close().catch(() => {});
      state.voice.audioCtx = null;
    }

    const captured = dom.omniInput.value.trim();
    if (captured) {
      await handleOmniSubmit(captured);
      dom.omniInput.value = '';
    }
  }

  // ==========================================================================
  // Omni Command / Thought Submission & Event Bindings
  // ==========================================================================

  async function handleOmniSubmit(rawInput) {
    const text = String(rawInput || '').trim();
    if (!text) return;

    const rect = dom.omniInput.getBoundingClientRect();
    stage.spawnThoughtMotes({
      sourceX: rect.left + Math.min(rect.width * 0.45, 160),
      sourceY: rect.top + rect.height * 0.5,
      count: 8,
    });

    // 1. Check natural-language UI Studio / Personalization intents first
    const uiIntent = parseNaturalUiIntent(text);
    if (uiIntent) {
      if (uiIntent.kind === 'open_studio') {
        state.studioOpen = true;
        renderStudio();
        return;
      }
      if (uiIntent.kind === 'reset') {
        await resetUi(uiIntent.reason);
        return;
      }
      if (uiIntent.kind === 'rollback') {
        await rollbackUi();
        return;
      }
      if (uiIntent.kind === 'adapt') {
        await adaptUiWithFeedback(uiIntent.patch, uiIntent.reason);
        return;
      }
    }

    // 2. Explicit `+Bubble Title` or `/new Title` or Create-Bubble mode
    const createPrefix = text.match(/^(?:\+|\/new\s+)(.+)$/i);
    const focused = getFocusedBubble();
    if (createPrefix || state.createBubbleMode || !focused) {
      const titleRaw = (createPrefix ? createPrefix[1] : text).trim();
      const [titlePart, ...promptParts] = titleRaw.split(':');
      state.createBubbleMode = false;
      await rpc.call('minosd.bubble.create', {
        room_id: state.snapshot?.active_room_id,
        title: titlePart.trim() || 'Nuova Bolla',
        prompt: promptParts.join(':').trim() || undefined,
        focus_pct: 25,
      });
      return;
    }

    // 3. Send prompt to focused bubble
    await rpc.call('minosd.bubble.send', {
      bubble_id: focused.bubble_id,
      prompt: text,
    });
  }

  // Bind Top-bar & Bottom Chrome Controls
  dom.roomBtn.addEventListener('click', () => {
    state.openPopover = state.openPopover === 'room' ? null : 'room';
    renderPopovers();
  });

  dom.leaseBtn.addEventListener('click', (ev) => {
    if (ev.shiftKey) {
      triggerPanicRevoke();
      return;
    }
    state.openPopover = state.openPopover === 'lease' ? null : 'lease';
    renderPopovers();
  });

  // Middle-click instant Panic Revoke (matching `cosmic-applet-uxp`)
  dom.leaseBtn.addEventListener('auxclick', (ev) => {
    if (ev.button === 1) {
      ev.preventDefault();
      triggerPanicRevoke();
    }
  });

  dom.sedimentBtn.addEventListener('click', () => {
    state.openPopover = state.openPopover === 'sediment' ? null : 'sediment';
    renderPopovers();
  });

  dom.uiUndoBtn.addEventListener('click', () => rollbackUi());
  dom.uiResetBtn.addEventListener('click', () => resetUi('Safe-Mode Factory Reset (Top Bar)'));

  dom.customizeBtn.addEventListener('click', () => {
    state.studioOpen = !state.studioOpen;
    renderStudio();
  });

  dom.hoodLatchBtn.addEventListener('click', async () => {
    if (pluginCtx.hoodLatch?.toggleSupervisorOverlay) {
      pluginCtx.hoodLatch.toggleSupervisorOverlay();
      return;
    }
    const focused = getFocusedBubble();
    if (focused) {
      const res = await openCatalogLens(focused.bubble_id, 'terminal', `>_ Shell · ${focused.title}`);
      await openSplitDetail(focused.bubble_id, res?.lens_id);
    }
  });

  dom.topbarMicBtn.addEventListener('click', () => {
    if (state.voice.active) stopVoiceCapture();
    else startVoiceCapture();
  });

  dom.omniVoiceBtn.addEventListener('pointerdown', (ev) => {
    ev.preventDefault();
    startVoiceCapture();
    const stopOnUp = () => {
      window.removeEventListener('pointerup', stopOnUp);
      window.removeEventListener('pointercancel', stopOnUp);
      stopVoiceCapture();
    };
    window.addEventListener('pointerup', stopOnUp);
    window.addEventListener('pointercancel', stopOnUp);
  });

  dom.omniModeBtn.addEventListener('click', () => {
    state.createBubbleMode = !state.createBubbleMode;
    renderTopBar();
    dom.omniInput.focus();
  });

  dom.omniInput.addEventListener('input', () => {
    const rect = dom.omniInput.getBoundingClientRect();
    stage.spawnThoughtMotes({
      sourceX: rect.left + Math.min(rect.width * 0.5, 40 + dom.omniInput.value.length * 6),
      sourceY: rect.top + rect.height * 0.5,
      count: 2,
    });
  });

  dom.omniForm.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const val = dom.omniInput.value;
    dom.omniInput.value = '';
    await handleOmniSubmit(val);
  });

  // Close popovers when clicking outside
  document.addEventListener('pointerdown', (ev) => {
    if (state.openPopover && !ev.target.closest('.popover-anchor')) {
      state.openPopover = null;
      renderPopovers();
    }
  });

  // Pointer wake for WebGL2 stage
  window.addEventListener(
    'pointermove',
    (ev) => {
      stage.setPointer(ev.clientX, ev.clientY);
    },
    { passive: true }
  );

  window.addEventListener('resize', () => {
    stage.resize();
    renderSpatialHubAndStage();
  });

  // Global Protected & Spatial Keyboard Shortcuts
  let spaceHoldTimer = null;
  window.addEventListener('keydown', (ev) => {
    // 1. Protected Safe-Mode Factory Reset: `Ctrl+Alt+R`
    if (ev.ctrlKey && ev.altKey && (ev.code === 'KeyR' || ev.key.toLowerCase() === 'r')) {
      ev.preventDefault();
      resetUi('Safe-Mode Factory Reset (Ctrl+Alt+R)');
      return;
    }

    // 2. Fallback `Ctrl+Backquote` when `hood-latch` module is not mounted on isolated branch
    if (ev.ctrlKey && !ev.shiftKey && ev.code === 'Backquote' && !pluginCtx.hoodLatch) {
      ev.preventDefault();
      const focused = getFocusedBubble();
      if (focused) {
        Promise.all([
          openCatalogLens(focused.bubble_id, 'terminal', `>_ Shell · ${focused.title}`),
          openCatalogLens(focused.bubble_id, 'trace', `◈ Trace · ${focused.title}`),
        ]).then(([termRes]) => openSplitDetail(focused.bubble_id, termRes?.lens_id));
      }
      return;
    }

    // 3. `Alt+1..9` Keybind Lens Navigation
    if (ev.altKey && !ev.ctrlKey && !ev.metaKey && /^Digit[1-9]$/.test(ev.code)) {
      const idx = parseInt(ev.code.slice(5), 10) - 1;
      const focused = getFocusedBubble();
      const lenses = focused ? getBubbleLenses(focused) : [];
      if (focused && lenses[idx]) {
        ev.preventDefault();
        if (state.viewMode !== 'detail') {
          openSplitDetail(focused.bubble_id, lenses[idx].lens_id);
        } else {
          selectBubbleLens(focused, lenses[idx].lens_id);
        }
      }
      return;
    }

    // 4. `Escape`: close popover -> close Studio -> exit Split Detail
    if (ev.key === 'Escape') {
      if (state.voice.active) {
        stopVoiceCapture();
        return;
      }
      if (state.openPopover) {
        state.openPopover = null;
        renderPopovers();
        return;
      }
      if (state.studioOpen) {
        state.studioOpen = false;
        renderStudio();
        return;
      }
      if (state.viewMode === 'detail') {
        closeSplitDetail();
      }
      return;
    }

    // 5. `Space` Hold Push-to-Talk (only when not typing in an interactive field)
    const tag = document.activeElement?.tagName;
    const isEditable =
      tag === 'INPUT' ||
      tag === 'TEXTAREA' ||
      tag === 'SELECT' ||
      document.activeElement?.isContentEditable ||
      document.activeElement?.closest?.('.xterm');
    if (ev.code === 'Space' && !ev.repeat && !isEditable && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      if (!spaceHoldTimer && !state.voice.active) {
        spaceHoldTimer = setTimeout(() => {
          spaceHoldTimer = null;
          startVoiceCapture();
        }, 210);
      }
    }
  });

  window.addEventListener('keyup', (ev) => {
    if (ev.code === 'Space') {
      if (spaceHoldTimer) {
        clearTimeout(spaceHoldTimer);
        spaceHoldTimer = null;
      }
      if (state.voice.active) {
        stopVoiceCapture();
      }
    }
  });

  // Live Clock & 8s Hold-to-Pop Undo Countdown Ticker
  const updateClock = () => {
    const d = new Date();
    dom.clock.textContent = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  };
  updateClock();
  setInterval(updateClock, 15000);

  setInterval(() => {
    const hasActivePops = (state.snapshot?.pop_snapshots || []).length > 0;
    const hasSysToasts = state.systemToasts.length > 0;
    if (hasActivePops || hasSysToasts) {
      if (state.mode === 'offline') {
        state.snapshot = rpc.simulator.getSnapshot();
      }
      renderToastStack();
    }
  }, 200);

  // Subscribe to RPC store updates & start render loop
  rpc.subscribe((snapshot, mode) => {
    state.snapshot = snapshot;
    state.mode = mode;
    renderAll();
  });

  stage.start();
  await rpc.connect();
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', () => bootAgentShell());
  } else {
    bootAgentShell();
  }
}
