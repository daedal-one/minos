/**
 * Live Session Trace Inspector (`◈ Trace` lens) + Live Harness Hot-Swap Bar.
 * Zero external dependencies — pure ES module.
 */

export const TRACE_EVENT_KINDS = [
  'turn.start',
  'thought.delta',
  'message.delta',
  'tool.call',
  'tool.result',
  'approval.requested',
  'ui.adapted',
  'turn.end',
];

export const HARNESS_KINDS = [
  'claude-code',
  'codex',
  'gemini',
  'dsh',
  'opencode',
  'mock',
];

/**
 * Match `minos-harness::governor::ModelTier` Focus-% thresholds:
 * 0% -> suspended, 1..14% -> local, 15..39% -> fast, >=40% -> frontier.
 */
export function inferModelTierForFocus(focusPct) {
  const pct = Math.max(0, Math.min(100, Math.round(Number(focusPct) || 0)));
  if (pct === 0) return 'suspended';
  if (pct <= 14) return 'local';
  if (pct <= 39) return 'fast';
  return 'frontier';
}

/**
 * Filter normalized `TraceEvent` items by active `TraceEventKind` set and free-text query.
 */
export function filterTraceEvents(events, { activeKinds = null, query = '' } = {}) {
  const list = Array.isArray(events) ? events : [];
  const kindSet =
    activeKinds instanceof Set
      ? activeKinds
      : Array.isArray(activeKinds)
        ? new Set(activeKinds)
        : null;
  const restrictKinds = kindSet && kindSet.size > 0 && kindSet.size < TRACE_EVENT_KINDS.length;
  const trimmedQuery = String(query || '').trim().toLowerCase();

  return list.filter((ev) => {
    if (!ev || typeof ev !== 'object') return false;
    if (restrictKinds && !kindSet.has(ev.kind)) {
      return false;
    }
    if (!trimmedQuery) return true;

    const haystacks = [
      ev.kind,
      ev.summary,
      ev.harness,
      ev.model_tier,
      ev.session_id,
      ev.payload !== undefined ? safeJsonStringify(ev.payload) : '',
    ];
    return haystacks.some((part) => String(part || '').toLowerCase().includes(trimmedQuery));
  });
}

/**
 * Compute aggregate token & latency metrics across a list of `TraceEvent` records.
 */
export function computeTraceSummary(events) {
  const list = Array.isArray(events) ? events : [];
  let tokensIn = 0;
  let tokensOut = 0;
  let totalDurationMs = 0;
  let turnEnds = 0;
  let toolCalls = 0;
  const byKind = Object.fromEntries(TRACE_EVENT_KINDS.map((k) => [k, 0]));

  for (const ev of list) {
    if (!ev || typeof ev !== 'object') continue;
    if (ev.kind && Object.prototype.hasOwnProperty.call(byKind, ev.kind)) {
      byKind[ev.kind] += 1;
    }
    if (ev.kind === 'turn.end') turnEnds += 1;
    if (ev.kind === 'tool.call') toolCalls += 1;
    if (typeof ev.tokens_in === 'number' && Number.isFinite(ev.tokens_in)) {
      tokensIn += ev.tokens_in;
    }
    if (typeof ev.tokens_out === 'number' && Number.isFinite(ev.tokens_out)) {
      tokensOut += ev.tokens_out;
    }
    if (typeof ev.duration_ms === 'number' && Number.isFinite(ev.duration_ms)) {
      totalDurationMs += ev.duration_ms;
    }
  }

  return {
    totalEvents: list.length,
    tokensIn,
    tokensOut,
    totalTokens: tokensIn + tokensOut,
    totalDurationMs,
    turnEnds,
    toolCalls,
    byKind,
  };
}

function safeJsonStringify(value, space = 0) {
  try {
    return JSON.stringify(value, null, space);
  } catch {
    return String(value);
  }
}

function formatTimeOfDay(timestampMs) {
  if (!timestampMs || !Number.isFinite(timestampMs)) return '--:--:--';
  const d = new Date(timestampMs);
  const pad = (n, len = 2) => String(n).padStart(len, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
}

function kindCssClass(kind) {
  return `hl-kind-${String(kind || 'unknown').replace(/[^a-z0-9]+/gi, '-').toLowerCase()}`;
}

/**
 * Interactive `◈ Trace` lens view with Live Harness Hot-Swap Bar, filter chips,
 * text search, token/latency summary bar, and expandable JSON payload inspector.
 */
export class TraceInspectorView {
  constructor({ container, bubble, snapshot = null, rpc, subscribe = null, limit = 200 }) {
    this.container = container;
    this.bubble = bubble || {};
    this.snapshot = snapshot;
    this.rpc = rpc;
    this.subscribe = subscribe;
    this.limit = limit;

    this.events = [];
    this._seenSeqs = new Set();
    this.activeKinds = new Set(TRACE_EVENT_KINDS);
    this.searchQuery = '';
    this.expandedSeqs = new Set();

    this.currentHarness = this.bubble.harness || 'claude-code';
    this.currentFocusPct =
      typeof this.bubble.focus_pct === 'number' ? this.bubble.focus_pct : 60;
    this.currentModelTier =
      this.bubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
    this.statusBannerText = '';
    this.statusBannerError = false;

    this._destroyed = false;
    this._unsubscribe = null;

    this._mountDom();
  }

  _mountDom() {
    const doc = this.container.ownerDocument;
    this.container.innerHTML = '';

    const root = doc.createElement('div');
    root.className = 'hl-trace-lens';
    root.dataset.bubbleId = this.bubble.bubble_id || '';

    // 1. Live Harness Hot-Swap Bar
    const hotswapBar = doc.createElement('div');
    hotswapBar.className = 'hl-hotswap-bar';

    const harnessGroup = doc.createElement('div');
    harnessGroup.className = 'hl-hotswap-group';

    const harnessLabel = doc.createElement('span');
    harnessLabel.className = 'hl-hotswap-label';
    harnessLabel.textContent = 'Harness Hot-Swap';

    this.segmentedEl = doc.createElement('div');
    this.segmentedEl.className = 'hl-harness-segmented';
    this.segmentedEl.setAttribute('role', 'radiogroup');
    this.segmentedEl.setAttribute('aria-label', 'Active Harness');

    this.harnessButtons = new Map();
    for (const hk of HARNESS_KINDS) {
      const btn = doc.createElement('button');
      btn.type = 'button';
      btn.className = 'hl-harness-pill';
      btn.dataset.harness = hk;
      btn.textContent = hk;
      btn.addEventListener('click', () => {
        this.switchHarness({ harness: hk, focusPct: this.currentFocusPct });
      });
      this.harnessButtons.set(hk, btn);
      this.segmentedEl.append(btn);
    }

    harnessGroup.append(harnessLabel, this.segmentedEl);

    const focusGroup = doc.createElement('div');
    focusGroup.className = 'hl-hotswap-group hl-focus-control';

    const focusLabel = doc.createElement('span');
    focusLabel.className = 'hl-hotswap-label';
    focusLabel.textContent = 'Focus';

    this.focusSliderEl = doc.createElement('input');
    this.focusSliderEl.type = 'range';
    this.focusSliderEl.className = 'hl-focus-slider';
    this.focusSliderEl.min = '0';
    this.focusSliderEl.max = '100';
    this.focusSliderEl.step = '1';
    this.focusSliderEl.value = String(this.currentFocusPct);
    this.focusSliderEl.setAttribute('aria-label', 'Bubble Focus Percentage');

    this.focusValueEl = doc.createElement('span');
    this.focusValueEl.textContent = `${this.currentFocusPct}%`;

    this.tierPillEl = doc.createElement('span');
    this.tierPillEl.className = `hl-tier-pill hl-tier-${this.currentModelTier}`;
    this.tierPillEl.textContent = this.currentModelTier;

    this.focusSliderEl.addEventListener('input', () => {
      const nextPct = Number.parseInt(this.focusSliderEl.value, 10) || 0;
      this.currentFocusPct = nextPct;
      this.currentModelTier = inferModelTierForFocus(nextPct);
      this._syncHotSwapControls();
    });

    this.focusSliderEl.addEventListener('change', () => {
      const nextPct = Number.parseInt(this.focusSliderEl.value, 10) || 0;
      this.switchHarness({ harness: this.currentHarness, focusPct: nextPct });
    });

    focusGroup.append(focusLabel, this.focusSliderEl, this.focusValueEl, this.tierPillEl);
    hotswapBar.append(harnessGroup, focusGroup);

    // 2. Token / Latency Summary Bar
    const summaryBar = doc.createElement('div');
    summaryBar.className = 'hl-trace-summary';

    this.metricsEl = doc.createElement('div');
    this.metricsEl.className = 'hl-trace-metrics';

    const summaryActions = doc.createElement('div');
    summaryActions.className = 'hl-hotswap-group';

    this.statusEl = doc.createElement('span');
    this.statusEl.className = 'hl-badge';
    this.statusEl.textContent = 'live';

    this.refreshBtn = doc.createElement('button');
    this.refreshBtn.type = 'button';
    this.refreshBtn.className = 'hl-btn';
    this.refreshBtn.dataset.action = 'refresh-trace';
    this.refreshBtn.textContent = 'Refresh';
    this.refreshBtn.addEventListener('click', () => {
      this.loadHistory();
    });

    summaryActions.append(this.statusEl, this.refreshBtn);
    summaryBar.append(this.metricsEl, summaryActions);

    // 3. Filter Chips + Search Box
    const filtersBox = doc.createElement('div');
    filtersBox.className = 'hl-trace-filters';

    this.chipsRowEl = doc.createElement('div');
    this.chipsRowEl.className = 'hl-trace-chips';

    const searchRow = doc.createElement('div');
    searchRow.className = 'hl-trace-search-row';

    this.searchInputEl = doc.createElement('input');
    this.searchInputEl.type = 'search';
    this.searchInputEl.className = 'hl-input';
    this.searchInputEl.placeholder = 'Search trace summary, tool name, harness, or JSON payload…';
    this.searchInputEl.addEventListener('input', () => {
      this.searchQuery = this.searchInputEl.value;
      this._renderEventsList();
      this._renderSummaryMetrics();
    });

    const resetFiltersBtn = doc.createElement('button');
    resetFiltersBtn.type = 'button';
    resetFiltersBtn.className = 'hl-btn';
    resetFiltersBtn.textContent = 'Reset Filters';
    resetFiltersBtn.addEventListener('click', () => {
      this.activeKinds = new Set(TRACE_EVENT_KINDS);
      this.searchQuery = '';
      this.searchInputEl.value = '';
      this._renderFilterChips();
      this._renderSummaryMetrics();
      this._renderEventsList();
    });

    searchRow.append(this.searchInputEl, resetFiltersBtn);
    filtersBox.append(this.chipsRowEl, searchRow);

    // 4. Event List
    this.listEl = doc.createElement('div');
    this.listEl.className = 'hl-trace-list';

    root.append(hotswapBar, summaryBar, filtersBox, this.listEl);
    this.container.append(root);
    this.rootEl = root;

    this._syncHotSwapControls();
    this._renderFilterChips();
    this._renderSummaryMetrics();
    this._renderEventsList();

    if (typeof this.subscribe === 'function') {
      this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
    }
  }

  async loadHistory() {
    if (this._destroyed || typeof this.rpc !== 'function' || !this.bubble?.bubble_id) {
      return [];
    }
    try {
      const res = await this.rpc('minosd.trace.list', {
        bubble_id: this.bubble.bubble_id,
        limit: this.limit,
      });
      if (this._destroyed) return [];
      const incoming = Array.isArray(res?.events) ? res.events : [];
      this.events = [];
      this._seenSeqs.clear();
      for (const item of incoming) {
        this._appendEventInternal(item);
      }
      this._renderFilterChips();
      this._renderSummaryMetrics();
      this._renderEventsList();
      return this.events;
    } catch (err) {
      if (!this._destroyed) {
        this.statusEl.textContent = `error: ${err?.message || String(err)}`;
      }
      return [];
    }
  }

  async switchHarness({ harness = this.currentHarness, focusPct = this.currentFocusPct } = {}) {
    if (this._destroyed || typeof this.rpc !== 'function' || !this.bubble?.bubble_id) {
      return null;
    }
    const clampedFocus = Math.max(0, Math.min(100, Math.round(Number(focusPct) ?? 0)));
    this.currentHarness = harness;
    this.currentFocusPct = clampedFocus;
    this.currentModelTier = inferModelTierForFocus(clampedFocus);
    this._syncHotSwapControls();
    this.statusEl.textContent = `switching → ${harness} (${clampedFocus}%)…`;

    try {
      const res = await this.rpc('minosd.harness.switch', {
        bubble_id: this.bubble.bubble_id,
        harness,
        focus_pct: clampedFocus,
      });
      if (this._destroyed) return res;
      const updatedBubble = res?.bubble;
      if (updatedBubble) {
        this.currentHarness = updatedBubble.harness || this.currentHarness;
        if (typeof updatedBubble.focus_pct === 'number') {
          this.currentFocusPct = updatedBubble.focus_pct;
        }
        this.currentModelTier =
          updatedBubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
      } else if (res?.model_tier) {
        this.currentModelTier = res.model_tier;
      }
      this._syncHotSwapControls();
      this.statusEl.textContent = `${this.currentHarness} · ${this.currentModelTier}`;
      return res;
    } catch (err) {
      if (!this._destroyed) {
        this.statusEl.textContent = `switch failed: ${err?.message || String(err)}`;
      }
      throw err;
    }
  }

  handleDaemonEvent(ev) {
    if (this._destroyed || !ev) return;
    const kind = ev.type || ev.event || ev.params?.event;
    const data = ev.data ?? ev.params?.data ?? ev;

    if (kind === 'trace.event') {
      const bubbleId = data?.bubble_id ?? ev.bubble_id;
      if (bubbleId && bubbleId === this.bubble?.bubble_id) {
        if (this._appendEventInternal(data)) {
          this._renderFilterChips();
          this._renderSummaryMetrics();
          this._renderEventsList({ stickToBottom: true });
        }
      }
      return;
    }

    if (kind === 'bubble.updated' || kind === 'state.updated') {
      const updatedBubble =
        data?.bubble?.bubble_id === this.bubble?.bubble_id
          ? data.bubble
          : Array.isArray(data?.bubbles)
            ? data.bubbles.find((b) => b.bubble_id === this.bubble?.bubble_id)
            : null;
      if (updatedBubble) {
        this.currentHarness = updatedBubble.harness || this.currentHarness;
        if (typeof updatedBubble.focus_pct === 'number') {
          this.currentFocusPct = updatedBubble.focus_pct;
        }
        this.currentModelTier =
          updatedBubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
        this._syncHotSwapControls();
      }
    }
  }

  _appendEventInternal(traceEv) {
    if (!traceEv || typeof traceEv !== 'object') return false;
    const seq = traceEv.seq;
    if (seq !== undefined && seq !== null) {
      if (this._seenSeqs.has(seq)) return false;
      this._seenSeqs.add(seq);
    }
    this.events.push(traceEv);
    if (this.events.length > Math.max(this.limit * 3, 600)) {
      const removed = this.events.shift();
      if (removed?.seq !== undefined) {
        this._seenSeqs.delete(removed.seq);
      }
    }
    return true;
  }

  toggleKindFilter(kind) {
    if (!TRACE_EVENT_KINDS.includes(kind)) return;
    // If all kinds are currently active, clicking a single chip isolates that kind first;
    // clicking it again when isolated restores all kinds; otherwise toggles membership.
    if (this.activeKinds.size === TRACE_EVENT_KINDS.length) {
      this.activeKinds = new Set([kind]);
    } else if (this.activeKinds.has(kind)) {
      this.activeKinds.delete(kind);
      if (this.activeKinds.size === 0) {
        this.activeKinds = new Set(TRACE_EVENT_KINDS);
      }
    } else {
      this.activeKinds.add(kind);
    }
    this._renderFilterChips();
    this._renderSummaryMetrics();
    this._renderEventsList();
  }

  _syncHotSwapControls() {
    if (this._destroyed) return;
    for (const [hk, btn] of this.harnessButtons.entries()) {
      const active = hk === this.currentHarness;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-checked', active ? 'true' : 'false');
    }
    if (this.focusSliderEl) {
      this.focusSliderEl.value = String(this.currentFocusPct);
    }
    if (this.focusValueEl) {
      this.focusValueEl.textContent = `${this.currentFocusPct}%`;
    }
    if (this.tierPillEl) {
      this.tierPillEl.className = `hl-tier-pill hl-tier-${this.currentModelTier}`;
      this.tierPillEl.textContent = this.currentModelTier;
    }
  }

  _renderFilterChips() {
    if (this._destroyed || !this.chipsRowEl) return;
    const doc = this.container.ownerDocument;
    const summary = computeTraceSummary(this.events);
    this.chipsRowEl.innerHTML = '';

    const allActive = this.activeKinds.size === TRACE_EVENT_KINDS.length;
    const allChip = doc.createElement('button');
    allChip.type = 'button';
    allChip.className = `hl-chip${allActive ? ' is-active' : ''}`;
    allChip.dataset.kind = 'all';
    allChip.textContent = `All (${this.events.length})`;
    allChip.addEventListener('click', () => {
      this.activeKinds = new Set(TRACE_EVENT_KINDS);
      this._renderFilterChips();
      this._renderSummaryMetrics();
      this._renderEventsList();
    });
    this.chipsRowEl.append(allChip);

    for (const kind of TRACE_EVENT_KINDS) {
      const active = !allActive && this.activeKinds.has(kind);
      const chip = doc.createElement('button');
      chip.type = 'button';
      chip.className = `hl-chip${active ? ' is-active' : ''}`;
      chip.dataset.kind = kind;
      const count = summary.byKind[kind] || 0;
      chip.textContent = `${kind} (${count})`;
      chip.addEventListener('click', () => this.toggleKindFilter(kind));
      this.chipsRowEl.append(chip);
    }
  }

  _renderSummaryMetrics() {
    if (this._destroyed || !this.metricsEl) return;
    const filtered = this.getFilteredEvents();
    const totalSummary = computeTraceSummary(this.events);
    const shownSummary = computeTraceSummary(filtered);
    const doc = this.container.ownerDocument;
    this.metricsEl.innerHTML = '';

    const items = [
      ['Events', `${filtered.length}/${totalSummary.totalEvents}`],
      ['Tokens In', String(shownSummary.tokensIn)],
      ['Tokens Out', String(shownSummary.tokensOut)],
      ['Total Tokens', String(shownSummary.totalTokens)],
      ['Latency', `${shownSummary.totalDurationMs} ms`],
      ['Tool Calls', String(shownSummary.toolCalls)],
    ];

    for (const [label, val] of items) {
      const span = doc.createElement('span');
      span.className = 'hl-trace-metric';
      const strong = doc.createElement('strong');
      strong.textContent = val;
      span.append(`${label}: `, strong);
      this.metricsEl.append(span);
    }
  }

  getFilteredEvents() {
    return filterTraceEvents(this.events, {
      activeKinds: this.activeKinds,
      query: this.searchQuery,
    });
  }

  _renderEventsList({ stickToBottom = false } = {}) {
    if (this._destroyed || !this.listEl) return;
    const doc = this.container.ownerDocument;
    const wasNearBottom =
      stickToBottom &&
      this.listEl.scrollHeight - this.listEl.scrollTop - this.listEl.clientHeight < 48;

    const filtered = this.getFilteredEvents();
    this.listEl.innerHTML = '';

    if (filtered.length === 0) {
      const empty = doc.createElement('div');
      empty.className = 'hl-trace-empty';
      empty.textContent =
        this.events.length === 0
          ? 'No trace events recorded for this bubble yet.'
          : 'No trace events match the active filters.';
      this.listEl.append(empty);
      return;
    }

    for (let idx = 0; idx < filtered.length; idx += 1) {
      const ev = filtered[idx];
      const rowKey = ev.seq ?? `idx-${idx}`;
      const isExpanded = this.expandedSeqs.has(rowKey);

      const rowEl = doc.createElement('div');
      rowEl.className = 'hl-trace-row';
      rowEl.dataset.seq = String(rowKey);
      rowEl.dataset.kind = ev.kind || '';

      const headerBtn = doc.createElement('button');
      headerBtn.type = 'button';
      headerBtn.className = 'hl-trace-row-header';
      headerBtn.setAttribute('aria-expanded', isExpanded ? 'true' : 'false');

      const seqEl = doc.createElement('span');
      seqEl.className = 'hl-trace-seq';
      seqEl.textContent = `#${ev.seq ?? idx + 1}`;

      const kindEl = doc.createElement('span');
      kindEl.className = `hl-trace-kind ${kindCssClass(ev.kind)}`;
      kindEl.textContent = ev.kind || 'event';

      const summaryEl = doc.createElement('span');
      summaryEl.className = 'hl-trace-summary-text';
      summaryEl.textContent = ev.summary || '(no summary)';

      const metaEl = doc.createElement('span');
      metaEl.className = 'hl-trace-row-meta';
      const metaBits = [];
      if (ev.harness) metaBits.push(ev.harness);
      if (typeof ev.duration_ms === 'number') metaBits.push(`${ev.duration_ms}ms`);
      if (typeof ev.tokens_in === 'number' || typeof ev.tokens_out === 'number') {
        metaBits.push(`${ev.tokens_in || 0}→${ev.tokens_out || 0} tok`);
      }
      metaBits.push(formatTimeOfDay(ev.timestamp_ms));
      metaBits.push(isExpanded ? '▾' : '▸');
      metaEl.textContent = metaBits.join(' · ');

      headerBtn.append(seqEl, kindEl, summaryEl, metaEl);
      headerBtn.addEventListener('click', () => {
        if (this.expandedSeqs.has(rowKey)) {
          this.expandedSeqs.delete(rowKey);
        } else {
          this.expandedSeqs.add(rowKey);
        }
        this._renderEventsList();
      });

      rowEl.append(headerBtn);

      if (isExpanded) {
        const payloadWrap = doc.createElement('div');
        payloadWrap.className = 'hl-trace-payload';

        const payloadMeta = doc.createElement('div');
        payloadMeta.className = 'hl-trace-payload-meta';
        const sessionInfo = doc.createElement('span');
        sessionInfo.textContent = `session: ${ev.session_id || 'n/a'} · tier: ${ev.model_tier || 'n/a'}`;

        const copyBtn = doc.createElement('button');
        copyBtn.type = 'button';
        copyBtn.className = 'hl-btn';
        copyBtn.textContent = 'Copy JSON';
        copyBtn.addEventListener('click', () => {
          const formatted = safeJsonStringify(ev.payload ?? {}, 2);
          globalThis.navigator?.clipboard?.writeText?.(formatted);
          copyBtn.textContent = 'Copied';
        });

        payloadMeta.append(sessionInfo, copyBtn);

        const pre = doc.createElement('pre');
        pre.className = 'hl-json-pre';
        pre.textContent = safeJsonStringify(ev.payload ?? {}, 2);

        payloadWrap.append(payloadMeta, pre);
        rowEl.append(payloadWrap);
      }

      this.listEl.append(rowEl);
    }

    if (wasNearBottom) {
      this.listEl.scrollTop = this.listEl.scrollHeight;
    }
  }

  destroy() {
    if (this._destroyed) return;
    this._destroyed = true;
    if (typeof this._unsubscribe === 'function') {
      this._unsubscribe();
      this._unsubscribe = null;
    }
  }
}

/**
 * Mount the `◈ Trace` Live Trace Inspector Lens inside `container` and return a cleanup callback.
 */
export function renderTraceLens({
  container,
  bubble,
  snapshot = null,
  rpc,
  subscribe = null,
  limit = 200,
}) {
  const view = new TraceInspectorView({
    container,
    bubble,
    snapshot,
    rpc,
    subscribe,
    limit,
  });
  const readyPromise = view.loadHistory();
  const cleanup = () => view.destroy();
  cleanup.view = view;
  cleanup.ready = readyPromise;
  return cleanup;
}
