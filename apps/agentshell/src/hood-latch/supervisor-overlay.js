/**
 * Global Quake-Style Drop-Down Supervisor Console (`Ctrl+Shift+Backquote`, `Escape` closes).
 *
 * Includes:
 * 1. Live `htop`-style table of all Rooms & Bubbles (status, active harness, Focus-% & ModelTier,
 *    active PTYs, UXP lease IDs, workspace path, 1-click jump into bubble `>_ Shell` / `◈ Trace`).
 * 2. Trust & Guardrails Panel: 1-click UXP Panic Revoke, `UiProfile` audit history (`user` vs
 *    `agent:<id>` + `reason`) with Rollback 1 Step (`minosd.ui.rollback`) and Safe-Mode Factory
 *    Reset (`minosd.ui.reset`).
 * 3. Raw `minosd` JSON-RPC Console for executing arbitrary `minosd.*` calls and inspecting JSON.
 */

function formatRelativeOrTime(timestampMs) {
  if (!timestampMs || !Number.isFinite(timestampMs)) return 'n/a';
  const d = new Date(timestampMs);
  const pad = (n) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function statusDotClass(status) {
  switch (status) {
    case 'running':
      return 'hl-dot hl-dot-running';
    case 'awaiting_approval':
      return 'hl-dot hl-dot-warn';
    case 'failed':
      return 'hl-dot hl-dot-failed';
    default:
      return 'hl-dot';
  }
}

export class SupervisorOverlay {
  constructor({
    mountRoot = null,
    rpc,
    getSnapshot = null,
    subscribe = null,
    onJumpToBubbleLens = null,
    onPanicRevoke = null,
  }) {
    this.mountRoot = mountRoot || globalThis.document?.body || null;
    this.rpc = rpc;
    this.getSnapshot = getSnapshot;
    this.subscribe = subscribe;
    this.onJumpToBubbleLens = onJumpToBubbleLens;
    this.onPanicRevoke = onPanicRevoke;

    this.isOpen = false;
    this.activeTab = 'htop'; // 'htop' | 'guardrails' | 'rpc'
    this.snapshot = typeof this.getSnapshot === 'function' ? this.getSnapshot() : null;
    this.uiState = null;
    this.bannerMessage = '';
    this.bannerIsError = false;

    this.rpcMethodInput = 'minosd.status';
    this.rpcParamsText = '{}';
    this.rpcOutputText = '// Ready — enter any minosd.* JSON-RPC method and click Send';
    this.rpcLatencyMs = null;

    this._mounted = false;
    this._destroyed = false;
    this._unsubscribe = null;

    if (typeof this.subscribe === 'function') {
      this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
    }
  }

  _ensureMounted() {
    if (this._mounted || !this.mountRoot) return;
    const doc = this.mountRoot.ownerDocument || globalThis.document;
    if (!doc) return;

    this.backdropEl = doc.createElement('div');
    this.backdropEl.className = 'hl-quake-backdrop';
    this.backdropEl.dataset.minosSupervisor = 'true';
    this.backdropEl.addEventListener('mousedown', (ev) => {
      if (ev.target === this.backdropEl) {
        this.close();
      }
    });

    this.drawerEl = doc.createElement('aside');
    this.drawerEl.className = 'hl-quake-drawer';
    this.drawerEl.setAttribute('role', 'dialog');
    this.drawerEl.setAttribute('aria-modal', 'true');
    this.drawerEl.setAttribute('aria-label', 'MinOS Quake Supervisor Console');

    const header = doc.createElement('header');
    header.className = 'hl-quake-header';

    const brand = doc.createElement('div');
    brand.className = 'hl-quake-brand';
    this.brandStatsEl = doc.createElement('span');
    this.brandStatsEl.className = 'hl-badge';
    this.brandStatsEl.textContent = 'minosd/v1';
    brand.append('▲ MINOS SUPERVISOR', this.brandStatsEl);

    const tabs = doc.createElement('div');
    tabs.className = 'hl-quake-tabs';
    tabs.setAttribute('role', 'tablist');

    this.tabButtons = new Map();
    const tabDefs = [
      ['htop', '1 · Rooms & Bubbles (htop)'],
      ['guardrails', '2 · Trust & Guardrails'],
      ['rpc', '3 · Raw JSON-RPC'],
    ];
    for (const [id, label] of tabDefs) {
      const btn = doc.createElement('button');
      btn.type = 'button';
      btn.className = `hl-quake-tab${this.activeTab === id ? ' is-active' : ''}`;
      btn.dataset.tab = id;
      btn.textContent = label;
      btn.addEventListener('click', () => {
        this.activeTab = id;
        this._syncTabs();
        this._renderBody();
      });
      this.tabButtons.set(id, btn);
      tabs.append(btn);
    }

    const headerActions = doc.createElement('div');
    headerActions.className = 'hl-hotswap-group';

    const panicQuickBtn = doc.createElement('button');
    panicQuickBtn.type = 'button';
    panicQuickBtn.className = 'hl-btn hl-btn-danger';
    panicQuickBtn.dataset.action = 'panic-revoke-header';
    panicQuickBtn.textContent = '⚡ Panic Revoke';
    panicQuickBtn.addEventListener('click', () => this.executePanicRevoke());

    const refreshBtn = doc.createElement('button');
    refreshBtn.type = 'button';
    refreshBtn.className = 'hl-btn';
    refreshBtn.dataset.action = 'refresh-supervisor';
    refreshBtn.textContent = 'Refresh';
    refreshBtn.addEventListener('click', () => this.refreshData());

    const closeBtn = doc.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'hl-btn';
    closeBtn.dataset.action = 'close-supervisor';
    closeBtn.textContent = 'Esc · Close';
    closeBtn.addEventListener('click', () => this.close());

    headerActions.append(panicQuickBtn, refreshBtn, closeBtn);
    header.append(brand, tabs, headerActions);

    this.bodyEl = doc.createElement('div');
    this.bodyEl.className = 'hl-quake-body';

    this.drawerEl.append(header, this.bodyEl);
    this.backdropEl.append(this.drawerEl);
    this.mountRoot.append(this.backdropEl);

    this._onEscapeKey = (ev) => {
      if (!this.isOpen) return;
      if (ev.key === 'Escape') {
        if (typeof ev.preventDefault === 'function') ev.preventDefault();
        if (typeof ev.stopPropagation === 'function') ev.stopPropagation();
        this.close();
      }
    };
    const keyTarget = doc.defaultView || doc;
    keyTarget.addEventListener?.('keydown', this._onEscapeKey, { capture: true });

    this._mounted = true;
  }

  async open() {
    if (this._destroyed) return false;
    this._ensureMounted();
    this.isOpen = true;
    if (this.backdropEl) {
      this.backdropEl.classList.add('is-open');
    }
    this._renderBody();
    await this.refreshData();
    return true;
  }

  close() {
    this.isOpen = false;
    if (this.backdropEl) {
      this.backdropEl.classList.remove('is-open');
    }
    return false;
  }

  async toggle() {
    if (this.isOpen) {
      return this.close();
    }
    return this.open();
  }

  async refreshData() {
    if (this._destroyed || typeof this.rpc !== 'function') {
      if (typeof this.getSnapshot === 'function') {
        this.snapshot = this.getSnapshot() || this.snapshot;
      }
      this._renderBody();
      return;
    }

    try {
      const [snapRes, uiRes] = await Promise.all([
        this.rpc('minosd.state.get', {}),
        this.rpc('minosd.ui.get', { include_history: true }).catch(() => null),
      ]);
      if (this._destroyed) return;
      if (snapRes && typeof snapRes === 'object') {
        this.snapshot = snapRes;
      }
      if (uiRes && typeof uiRes === 'object') {
        this.uiState = uiRes;
      }
      this._renderBody();
    } catch (err) {
      if (!this._destroyed) {
        this._setBanner(`Refresh failed: ${err?.message || String(err)}`, true);
        this._renderBody();
      }
    }
  }

  handleDaemonEvent(ev) {
    if (this._destroyed || !ev) return;
    const kind = ev.type || ev.event || ev.params?.event;
    if (
      kind === 'state.updated' ||
      kind === 'bubble.updated' ||
      kind === 'ui.adapted' ||
      kind === 'approval.requested' ||
      kind === 'approval.resolved' ||
      kind === 'pty.opened'
    ) {
      if (typeof this.getSnapshot === 'function') {
        const latest = this.getSnapshot();
        if (latest) this.snapshot = latest;
      }
      if (this.isOpen) {
        this.refreshData();
      }
    }
  }

  async executePanicRevoke() {
    const snap = this.snapshot || (typeof this.getSnapshot === 'function' ? this.getSnapshot() : null);
    const pendingApprovals = Array.isArray(snap?.approvals)
      ? snap.approvals.filter((a) => a.status === 'pending')
      : [];
    const activeLeases = Array.isArray(snap?.active_leases) ? snap.active_leases : [];
    const runningBubbles = Array.isArray(snap?.bubbles)
      ? snap.bubbles.filter((b) => !b.archived && b.focus_pct > 0 && b.status === 'running')
      : [];

    let deniedGates = 0;
    let suspendedBubbles = 0;

    if (typeof this.rpc === 'function') {
      for (const gate of pendingApprovals) {
        try {
          await this.rpc('minosd.approval.resolve', {
            approval_id: gate.approval_id,
            confirm_token: gate.confirm_token || '',
            decision: 'deny',
          });
          deniedGates += 1;
        } catch {
          // Continue revoking remaining gates
        }
      }

      for (const bubble of runningBubbles) {
        try {
          await this.rpc('minosd.harness.switch', {
            bubble_id: bubble.bubble_id,
            harness: bubble.harness,
            focus_pct: 0,
          });
          suspendedBubbles += 1;
        } catch {
          // Continue suspending remaining active bubbles
        }
      }
    }

    if (typeof this.onPanicRevoke === 'function') {
      await this.onPanicRevoke({
        deniedGates,
        activeLeaseCount: activeLeases.length,
        suspendedBubbles,
      });
    }

    if (typeof globalThis.window?.dispatchEvent === 'function' && typeof CustomEvent === 'function') {
      globalThis.window.dispatchEvent(
        new CustomEvent('minos:panic-revoke', {
          detail: { deniedGates, activeLeaseCount: activeLeases.length, suspendedBubbles },
        })
      );
    }

    this._setBanner(
      `UXP Panic Revoke engaged: ${deniedGates} pending gate(s) denied, ${activeLeases.length} lease(s) flagged/revoked, ${suspendedBubbles} running bubble(s) suspended to 0% focus.`,
      false
    );
    await this.refreshData();
  }

  async rollbackUiStep(targetUiRevision = undefined) {
    if (typeof this.rpc !== 'function') return null;
    try {
      const params =
        typeof targetUiRevision === 'number' ? { target_ui_revision: targetUiRevision } : { steps: 1 };
      const res = await this.rpc('minosd.ui.rollback', params);
      this._setBanner(
        `Rolled back UiProfile to revision #${res?.restored_from_ui_revision ?? ''} (now ui_revision #${res?.ui_revision ?? ''}).`,
        false
      );
      await this.refreshData();
      return res;
    } catch (err) {
      this._setBanner(`UI Rollback failed: ${err?.message || String(err)}`, true);
      this._renderBody();
      return null;
    }
  }

  async factoryResetUi() {
    if (typeof this.rpc !== 'function') return null;
    try {
      const res = await this.rpc('minosd.ui.reset', {
        reason: 'Supervisor Safe-Mode Factory Reset',
      });
      this._setBanner(
        `Safe-Mode Factory Reset complete (ui_revision #${res?.ui_revision ?? ''}).`,
        false
      );
      await this.refreshData();
      return res;
    } catch (err) {
      this._setBanner(`Factory Reset failed: ${err?.message || String(err)}`, true);
      this._renderBody();
      return null;
    }
  }

  async executeRawRpc(methodStr, paramsJsonStr) {
    if (typeof this.rpc !== 'function') return null;
    const method = String(methodStr || '').trim();
    if (!method) {
      this.rpcOutputText = '// Error: method name is required (e.g. "minosd.state.get")';
      this._renderBody();
      return null;
    }
    let parsedParams = {};
    const trimmed = String(paramsJsonStr || '').trim();
    if (trimmed) {
      try {
        parsedParams = JSON.parse(trimmed);
      } catch (err) {
        this.rpcOutputText = `// Invalid JSON params:\n${err.message}`;
        this._renderBody();
        return null;
      }
    }

    this.rpcMethodInput = method;
    this.rpcParamsText = trimmed || '{}';

    const t0 = Date.now();
    try {
      const result = await this.rpc(method, parsedParams);
      this.rpcLatencyMs = Date.now() - t0;
      this.rpcOutputText = JSON.stringify(result, null, 2);
      this._renderBody();
      return result;
    } catch (err) {
      this.rpcLatencyMs = Date.now() - t0;
      this.rpcOutputText = JSON.stringify(
        {
          error: {
            code: err?.code ?? -32000,
            message: err?.message || String(err),
            data: err?.data ?? undefined,
          },
        },
        null,
        2
      );
      this._renderBody();
      return null;
    }
  }

  _setBanner(msg, isError = false) {
    this.bannerMessage = msg;
    this.bannerIsError = isError;
  }

  _syncTabs() {
    if (!this.tabButtons) return;
    for (const [id, btn] of this.tabButtons.entries()) {
      btn.classList.toggle('is-active', id === this.activeTab);
    }
  }

  _extractUiAuditEntries() {
    const fromUiGet = Array.isArray(this.uiState?.history) ? this.uiState.history : null;
    const fromSnap = Array.isArray(this.snapshot?.ui_history?.entries)
      ? this.snapshot.ui_history.entries
      : null;
    const raw = fromUiGet || fromSnap || [];
    return [...raw].reverse();
  }

  _renderBody() {
    if (!this._mounted || !this.bodyEl) return;
    const doc = this.bodyEl.ownerDocument;
    const snap = this.snapshot || {};
    const rooms = Array.isArray(snap.rooms) ? snap.rooms : [];
    const bubbles = Array.isArray(snap.bubbles) ? snap.bubbles : [];
    const ptys = Array.isArray(snap.ptys) ? snap.ptys : [];
    const leases = Array.isArray(snap.active_leases) ? snap.active_leases : [];
    const approvals = Array.isArray(snap.approvals) ? snap.approvals : [];
    const pendingCount = approvals.filter((a) => a.status === 'pending').length;

    if (this.brandStatsEl) {
      this.brandStatsEl.textContent = `${snap.protocol_version || 'minosd/v1'} · rev ${snap.revision ?? 0} · ${rooms.length} rooms · ${bubbles.length} bubbles · ${ptys.length} ptys · ${leases.length} leases${pendingCount ? ` · ${pendingCount} pending!` : ''}`;
    }

    this.bodyEl.innerHTML = '';

    if (this.bannerMessage) {
      const banner = doc.createElement('div');
      banner.className = `hl-status-banner${this.bannerIsError ? ' is-error' : ''}`;
      banner.style.marginBottom = '12px';
      banner.textContent = this.bannerMessage;
      this.bodyEl.append(banner);
    }

    if (this.activeTab === 'htop') {
      this._renderHtopTable(doc, snap, rooms, bubbles);
    } else if (this.activeTab === 'guardrails') {
      this._renderGuardrailsPanel(doc, snap, leases, approvals);
    } else {
      this._renderRpcConsole(doc, snap);
    }
  }

  _renderHtopTable(doc, snap, rooms, bubbles) {
    const roomMap = new Map(rooms.map((r) => [r.room_id, r]));
    const wrap = doc.createElement('div');
    wrap.className = 'hl-htop-table-wrap';

    const table = doc.createElement('table');
    table.className = 'hl-htop-table';

    const thead = doc.createElement('thead');
    const headRow = doc.createElement('tr');
    for (const col of [
      'Room',
      'Bubble / Residency',
      'Status',
      'Harness',
      'Focus / Tier',
      'PTYs',
      'UXP Leases',
      'Workspace',
      'Jump',
    ]) {
      const th = doc.createElement('th');
      th.textContent = col;
      headRow.append(th);
    }
    thead.append(headRow);

    const tbody = doc.createElement('tbody');
    if (bubbles.length === 0) {
      const tr = doc.createElement('tr');
      const td = doc.createElement('td');
      td.colSpan = 9;
      td.textContent = 'No bubbles registered in minosd snapshot.';
      td.style.color = 'var(--hl-text-dim)';
      tr.append(td);
      tbody.append(tr);
    }

    for (const b of bubbles) {
      const tr = doc.createElement('tr');
      if (snap.focused_bubble_id === b.bubble_id) {
        tr.classList.add('is-focused');
      }
      const room = roomMap.get(b.room_id);

      // 1. Room
      const tdRoom = doc.createElement('td');
      tdRoom.textContent = `${room?.icon ? `${room.icon} ` : ''}${b.room_id}`;

      // 2. Bubble + Residency
      const tdBubble = doc.createElement('td');
      const titleStrong = doc.createElement('strong');
      titleStrong.textContent = b.title || b.bubble_id;
      const subId = doc.createElement('div');
      const resInfo =
        b.residency?.tier === 'sediment'
          ? `sediment (${b.residency.reason || 'archived'})`
          : `slot #${b.residency?.slot_index ?? 0}${b.residency?.pinned ? ' 📌' : ''}`;
      subId.textContent = `${b.bubble_id} · ${resInfo}`;
      subId.style.color = 'var(--hl-text-dim)';
      subId.style.fontSize = '10px';
      tdBubble.append(titleStrong, subId);

      // 3. Status
      const tdStatus = doc.createElement('td');
      const statusBadge = doc.createElement('span');
      statusBadge.className = 'hl-badge';
      const dot = doc.createElement('span');
      dot.className = statusDotClass(b.status);
      statusBadge.append(dot, b.status || 'idle');
      tdStatus.append(statusBadge);

      // 4. Harness
      const tdHarness = doc.createElement('td');
      const harnessBadge = doc.createElement('span');
      harnessBadge.className = 'hl-badge';
      harnessBadge.textContent = b.harness || 'mock';
      tdHarness.append(harnessBadge);

      // 5. Focus-% & ModelTier
      const tdFocus = doc.createElement('td');
      const meter = doc.createElement('div');
      meter.className = 'hl-focus-meter';
      const bar = doc.createElement('div');
      bar.className = 'hl-focus-bar';
      const fill = doc.createElement('div');
      fill.className = 'hl-focus-bar-fill';
      fill.style.width = `${Math.max(0, Math.min(100, b.focus_pct || 0))}%`;
      bar.append(fill);
      const tierSpan = doc.createElement('span');
      tierSpan.className = `hl-tier-pill hl-tier-${b.model_tier || 'suspended'}`;
      tierSpan.textContent = `${b.focus_pct ?? 0}% ${b.model_tier || 'suspended'}`;
      meter.append(bar, tierSpan);
      tdFocus.append(meter);

      // 6. Active PTYs
      const tdPtys = doc.createElement('td');
      const ptyList = Array.isArray(b.pty_ids) ? b.pty_ids : [];
      tdPtys.textContent = ptyList.length > 0 ? ptyList.join(', ') : '—';

      // 7. UXP Leases
      const tdLeases = doc.createElement('td');
      const leaseList = Array.isArray(b.lease_ids) ? b.lease_ids : [];
      tdLeases.textContent = leaseList.length > 0 ? leaseList.join(', ') : 'none';

      // 8. Workspace Path
      const tdCwd = doc.createElement('td');
      tdCwd.textContent = b.workspace_dir || room?.working_dir || '—';
      tdCwd.style.maxWidth = '210px';
      tdCwd.style.overflow = 'hidden';
      tdCwd.style.textOverflow = 'ellipsis';
      tdCwd.style.whiteSpace = 'nowrap';
      tdCwd.title = b.workspace_dir || '';

      // 9. 1-Click Jump Actions (`>_ Shell` & `◈ Trace`)
      const tdJump = doc.createElement('td');
      const jumpWrap = doc.createElement('div');
      jumpWrap.className = 'hl-hotswap-group';

      const jumpShellBtn = doc.createElement('button');
      jumpShellBtn.type = 'button';
      jumpShellBtn.className = 'hl-btn hl-btn-primary';
      jumpShellBtn.dataset.jumpShell = b.bubble_id;
      jumpShellBtn.textContent = '>_ Shell';
      jumpShellBtn.addEventListener('click', async () => {
        if (typeof this.onJumpToBubbleLens === 'function') {
          await this.onJumpToBubbleLens({
            roomId: b.room_id,
            bubbleId: b.bubble_id,
            catalogKind: 'terminal',
          });
        }
        this.close();
      });

      const jumpTraceBtn = doc.createElement('button');
      jumpTraceBtn.type = 'button';
      jumpTraceBtn.className = 'hl-btn';
      jumpTraceBtn.dataset.jumpTrace = b.bubble_id;
      jumpTraceBtn.textContent = '◈ Trace';
      jumpTraceBtn.addEventListener('click', async () => {
        if (typeof this.onJumpToBubbleLens === 'function') {
          await this.onJumpToBubbleLens({
            roomId: b.room_id,
            bubbleId: b.bubble_id,
            catalogKind: 'trace',
          });
        }
        this.close();
      });

      jumpWrap.append(jumpShellBtn, jumpTraceBtn);
      tdJump.append(jumpWrap);

      tr.append(tdRoom, tdBubble, tdStatus, tdHarness, tdFocus, tdPtys, tdLeases, tdCwd, tdJump);
      tbody.append(tr);
    }

    table.append(thead, tbody);
    wrap.append(table);
    this.bodyEl.append(wrap);
  }

  _renderGuardrailsPanel(doc, snap, leases, approvals) {
    const grid = doc.createElement('div');
    grid.className = 'hl-guardrails-grid';

    // Left Card: UXP Trust Anchors & Panic Revoke
    const trustCard = doc.createElement('section');
    trustCard.className = 'hl-card';

    const trustTitle = doc.createElement('h3');
    trustTitle.className = 'hl-card-title';
    const contrastVal = this.uiState?.computed_contrast;
    const contrastBadge = doc.createElement('span');
    contrastBadge.className = 'hl-badge';
    contrastBadge.textContent = contrastVal
      ? `WCAG ${Number(contrastVal).toFixed(2)}:1`
      : 'WCAG Enforced';
    trustTitle.append('OS Trust Anchors & UXP Kill-Switch', contrastBadge);

    const anchors = snap.ui_profile?.trust_anchors || {
      panic_revoke_visible: true,
      approval_gates_enforced: true,
      omni_input_visible: true,
      reset_ui_accessible: true,
    };

    const anchorGrid = doc.createElement('div');
    anchorGrid.className = 'hl-anchor-list';
    for (const [key, val] of Object.entries(anchors)) {
      const badge = doc.createElement('div');
      badge.className = 'hl-badge';
      badge.textContent = `${val ? '✔' : '✖'} ${key}`;
      anchorGrid.append(badge);
    }

    const statsLine = doc.createElement('div');
    statsLine.style.fontFamily = 'var(--hl-font-mono)';
    statsLine.style.fontSize = '11px';
    statsLine.style.color = 'var(--hl-text-muted)';
    const pendingGates = approvals.filter((a) => a.status === 'pending').length;
    statsLine.textContent = `Active UXP Leases: ${leases.length} · Pending Approval Gates: ${pendingGates}`;

    const panicBtn = doc.createElement('button');
    panicBtn.type = 'button';
    panicBtn.className = 'hl-btn hl-btn-danger';
    panicBtn.dataset.action = 'panic-revoke';
    panicBtn.style.padding = '8px 14px';
    panicBtn.style.justifyContent = 'center';
    panicBtn.textContent = '⚡ 1-Click UXP Panic Revoke (Deny Gates + Suspend Running Agents)';
    panicBtn.addEventListener('click', () => this.executePanicRevoke());

    const uiControlsRow = doc.createElement('div');
    uiControlsRow.className = 'hl-hotswap-group';

    const rollbackBtn = doc.createElement('button');
    rollbackBtn.type = 'button';
    rollbackBtn.className = 'hl-btn hl-btn-primary';
    rollbackBtn.dataset.action = 'ui-rollback-step';
    rollbackBtn.textContent = '↩ Rollback 1 Step (minosd.ui.rollback)';
    rollbackBtn.addEventListener('click', () => this.rollbackUiStep());

    const resetBtn = doc.createElement('button');
    resetBtn.type = 'button';
    resetBtn.className = 'hl-btn';
    resetBtn.dataset.action = 'ui-factory-reset';
    resetBtn.textContent = '⟲ Safe-Mode Factory Reset (minosd.ui.reset)';
    resetBtn.addEventListener('click', () => this.factoryResetUi());

    uiControlsRow.append(rollbackBtn, resetBtn);
    trustCard.append(trustTitle, anchorGrid, statsLine, panicBtn, uiControlsRow);

    // Right Card: UiProfile Audit History (`user` vs `agent:<id>`)
    const historyCard = doc.createElement('section');
    historyCard.className = 'hl-card';

    const histTitle = doc.createElement('h3');
    histTitle.className = 'hl-card-title';
    const currentUiRev =
      this.uiState?.ui_revision ?? snap.ui_history?.ui_revision ?? snap.ui_revision ?? 1;
    const revBadge = doc.createElement('span');
    revBadge.className = 'hl-badge';
    revBadge.textContent = `ui_revision #${currentUiRev}`;
    histTitle.append('UiProfile Adaptation Audit Log', revBadge);

    const auditList = doc.createElement('div');
    auditList.className = 'hl-audit-list';

    const entries = this._extractUiAuditEntries();
    if (entries.length === 0) {
      const empty = doc.createElement('div');
      empty.style.fontFamily = 'var(--hl-font-mono)';
      empty.style.fontSize = '11px';
      empty.style.color = 'var(--hl-text-dim)';
      empty.textContent = 'No UI adaptations recorded yet (running baseline profile).';
      auditList.append(empty);
    } else {
      for (const entry of entries) {
        const item = doc.createElement('div');
        item.className = 'hl-audit-item';

        const left = doc.createElement('div');
        left.style.display = 'flex';
        left.style.flexDirection = 'column';
        left.style.gap = '3px';

        const topRow = doc.createElement('div');
        topRow.className = 'hl-hotswap-group';

        const actor = String(entry.actor || 'user');
        const isAgent = actor.startsWith('agent:');
        const actorBadge = doc.createElement('span');
        actorBadge.className = `hl-badge ${isAgent ? 'hl-actor-agent' : 'hl-actor-user'}`;
        actorBadge.textContent = actor;

        const revText = doc.createElement('span');
        revText.style.color = 'var(--hl-text-dim)';
        revText.textContent = `rev #${entry.ui_revision} · ${formatRelativeOrTime(entry.timestamp_ms)}`;

        topRow.append(actorBadge, revText);

        const reasonDiv = doc.createElement('div');
        reasonDiv.textContent = entry.reason || '(no reason)';

        left.append(topRow, reasonDiv);

        const restoreBtn = doc.createElement('button');
        restoreBtn.type = 'button';
        restoreBtn.className = 'hl-btn';
        restoreBtn.textContent = `Restore #${entry.ui_revision}`;
        restoreBtn.disabled = entry.ui_revision === currentUiRev;
        restoreBtn.addEventListener('click', () => this.rollbackUiStep(entry.ui_revision));

        item.append(left, restoreBtn);
        auditList.append(item);
      }
    }

    historyCard.append(histTitle, auditList);
    grid.append(trustCard, historyCard);
    this.bodyEl.append(grid);
  }

  _renderRpcConsole(doc, snap) {
    const wrap = doc.createElement('div');
    wrap.className = 'hl-rpc-console';

    const leftCard = doc.createElement('section');
    leftCard.className = 'hl-card';

    const title = doc.createElement('h3');
    title.className = 'hl-card-title';
    title.textContent = 'Raw minosd JSON-RPC 2.0 Request';

    const presetsRow = doc.createElement('div');
    presetsRow.className = 'hl-trace-chips';
    const activeBid = snap.focused_bubble_id || snap.bubbles?.[0]?.bubble_id || 'bub_1';
    const presets = [
      ['minosd.status', {}],
      ['minosd.state.get', {}],
      ['minosd.ui.get', { include_history: true }],
      ['minosd.trace.list', { bubble_id: activeBid, limit: 25 }],
      ['minosd.pty.open', { bubble_id: activeBid, cols: 100, rows: 30 }],
    ];
    for (const [m, p] of presets) {
      const chip = doc.createElement('button');
      chip.type = 'button';
      chip.className = 'hl-chip';
      chip.textContent = m;
      chip.addEventListener('click', () => {
        methodInput.value = m;
        paramsArea.value = JSON.stringify(p, null, 2);
        this.rpcMethodInput = m;
        this.rpcParamsText = paramsArea.value;
      });
      presetsRow.append(chip);
    }

    const methodInput = doc.createElement('input');
    methodInput.type = 'text';
    methodInput.className = 'hl-input';
    methodInput.dataset.rpcField = 'method';
    methodInput.placeholder = 'minosd.state.get';
    methodInput.value = this.rpcMethodInput;

    const paramsArea = doc.createElement('textarea');
    paramsArea.className = 'hl-textarea';
    paramsArea.dataset.rpcField = 'params';
    paramsArea.value = this.rpcParamsText;

    const sendBtn = doc.createElement('button');
    sendBtn.type = 'button';
    sendBtn.className = 'hl-btn hl-btn-primary';
    sendBtn.dataset.action = 'send-raw-rpc';
    sendBtn.textContent = '▶ Execute JSON-RPC (Ctrl+Enter)';
    sendBtn.addEventListener('click', () => {
      this.executeRawRpc(methodInput.value, paramsArea.value);
    });

    paramsArea.addEventListener('keydown', (ev) => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key === 'Enter') {
        ev.preventDefault();
        this.executeRawRpc(methodInput.value, paramsArea.value);
      }
    });

    leftCard.append(title, presetsRow, methodInput, paramsArea, sendBtn);

    const rightCard = doc.createElement('section');
    rightCard.className = 'hl-card';

    const outTitle = doc.createElement('h3');
    outTitle.className = 'hl-card-title';
    const latBadge = doc.createElement('span');
    latBadge.className = 'hl-badge';
    latBadge.textContent = this.rpcLatencyMs !== null ? `${this.rpcLatencyMs} ms` : 'idle';
    outTitle.append('Formatted Response', latBadge);

    const outPre = doc.createElement('pre');
    outPre.className = 'hl-json-pre';
    outPre.style.maxHeight = '360px';
    outPre.style.flex = '1 1 auto';
    outPre.textContent = this.rpcOutputText;

    rightCard.append(outTitle, outPre);
    wrap.append(leftCard, rightCard);
    this.bodyEl.append(wrap);
  }

  destroy() {
    if (this._destroyed) return;
    this._destroyed = true;
    this.isOpen = false;
    if (typeof this._unsubscribe === 'function') {
      this._unsubscribe();
      this._unsubscribe = null;
    }
    if (this._mounted && this.backdropEl) {
      const doc = this.backdropEl.ownerDocument;
      const keyTarget = doc?.defaultView || doc;
      if (this._onEscapeKey) {
        keyTarget?.removeEventListener?.('keydown', this._onEscapeKey, { capture: true });
      }
      this.backdropEl.remove();
    }
  }
}
