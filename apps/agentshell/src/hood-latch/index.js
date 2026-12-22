/**
 * MinOS AgentShell — Hood Latch Power-User Entry Module (`src/hood-latch/index.js`).
 *
 * 100% invisible to casual users until unlocked via capture-phase shortcuts:
 * - `Ctrl+Backquote`: unlocks/focuses `>_ Shell` & `◈ Trace` lenses on active bubble in Split Detail Mode
 *   (or from Hub: focuses the active bubble and opens its `>_ Shell` lens).
 * - `Ctrl+Shift+Backquote`: toggles the global Quake-style Supervisor Console anywhere.
 */

import {
  Vt100Screen,
  TerminalLensView,
  renderTerminalLens as mountTerminalLens,
  encodeBase64Bytes,
  decodeBase64Bytes,
  encodeBase64Utf8,
  decodeBase64Utf8,
  encodeTerminalKeyEvent,
} from './vt100-terminal.js';
import {
  TraceInspectorView,
  renderTraceLens as mountTraceLens,
  TRACE_EVENT_KINDS,
  HARNESS_KINDS,
  filterTraceEvents,
  computeTraceSummary,
  inferModelTierForFocus,
} from './trace-inspector.js';
import { SupervisorOverlay } from './supervisor-overlay.js';
import { uiAuthHeaders } from '../core/ui-session.js';

export {
  Vt100Screen,
  TerminalLensView,
  TraceInspectorView,
  SupervisorOverlay,
  TRACE_EVENT_KINDS,
  HARNESS_KINDS,
  filterTraceEvents,
  computeTraceSummary,
  inferModelTierForFocus,
  encodeBase64Bytes,
  decodeBase64Bytes,
  encodeBase64Utf8,
  decodeBase64Utf8,
  encodeTerminalKeyEvent,
};

/**
 * Detect `Ctrl+Backquote` (without Shift/Alt/Meta) across US and international keyboard layouts.
 */
export function isHoodLatchShellShortcut(event) {
  if (!event || !event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) {
    return false;
  }
  return event.code === 'Backquote' || event.key === '`';
}

/**
 * Detect `Ctrl+Shift+Backquote` (without Alt/Meta) across US and international keyboard layouts.
 */
export function isSupervisorQuakeShortcut(event) {
  if (!event || !event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey) {
    return false;
  }
  return event.code === 'Backquote' || event.key === '~' || event.key === '`';
}

/**
 * Ensure `styles/hood-latch.css` `<link>` is injected once into `document.head`.
 */
export function ensureHoodLatchStylesheet(doc = globalThis.document) {
  if (!doc || !doc.head || typeof doc.createElement !== 'function') {
    return null;
  }
  const existing =
    doc.head.querySelector?.('link[data-minos-hood-latch-css]') ||
    Array.from(doc.head.querySelectorAll?.('link[rel="stylesheet"]') || []).find((el) =>
      String(el.getAttribute?.('href') || el.href || '').includes('hood-latch.css')
    );
  if (existing) {
    return existing;
  }

  let href = './styles/hood-latch.css';
  try {
    const resolved = new URL('../../styles/hood-latch.css', import.meta.url);
    if (
      resolved.protocol === 'http:' ||
      resolved.protocol === 'https:' ||
      resolved.protocol === 'minos-shell:' ||
      (typeof globalThis.window !== 'undefined' && resolved.protocol === 'file:')
    ) {
      href = resolved.href;
    }
  } catch {
    // Keep relative fallback `./styles/hood-latch.css`
  }

  const link = doc.createElement('link');
  link.rel = 'stylesheet';
  link.href = href;
  link.dataset.minosHoodLatchCss = 'true';
  doc.head.append(link);
  return link;
}

function createFallbackHttpRpc(baseUrl = '') {
  let nextId = 1;
  return async function fallbackHttpRpc(method, params = {}) {
    const endpoint = `${baseUrl}/api/rpc`;
    const resp = await fetch(endpoint, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...uiAuthHeaders() },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: nextId++,
        method,
        params,
      }),
    });
    const payload = await resp.json();
    if (payload?.error) {
      const err = new Error(payload.error.message || `RPC ${method} failed`);
      err.code = payload.error.code;
      err.data = payload.error.data;
      throw err;
    }
    return payload?.result;
  };
}

function normalizeRpcFn(candidate) {
  if (typeof candidate === 'function') return candidate;
  if (candidate && typeof candidate.call === 'function') return candidate.call.bind(candidate);
  if (candidate && typeof candidate.rpc === 'function') return candidate.rpc.bind(candidate);
  return null;
}

function resolveRpc(ctx) {
  const direct =
    normalizeRpcFn(ctx?.rpc) ||
    normalizeRpcFn(ctx?.callRpc) ||
    normalizeRpcFn(ctx?.client);
  if (direct) return direct;
  if (typeof globalThis.fetch === 'function') {
    return createFallbackHttpRpc(ctx?.baseUrl || '');
  }
  return async (method) => {
    throw new Error(`No minosd RPC transport configured for '${method}'`);
  };
}

function getLensCatalogKind(lens) {
  if (!lens?.spec) return null;
  if (lens.spec.kind === 'catalog') {
    return lens.spec.catalog_kind || null;
  }
  return null;
}

function buildCatalogLensOpenParams(bubbleId, catalogKind, title, props = {}) {
  const spec = {
    kind: 'catalog',
    catalog_kind: catalogKind,
    props,
  };
  return {
    bubble_id: bubbleId,
    title,
    kind: 'catalog',
    catalog_kind: catalogKind,
    props,
    target: spec,
    spec,
  };
}

function pickBestRoomBubble(snapshot) {
  const bubbles = Array.isArray(snapshot?.bubbles) ? snapshot.bubbles : [];
  if (bubbles.length === 0) return null;

  if (snapshot?.focused_bubble_id) {
    const focused = bubbles.find((b) => b.bubble_id === snapshot.focused_bubble_id);
    if (focused) return focused;
  }

  const activeRoom = snapshot?.active_room_id;
  const inRoomActive = bubbles.filter(
    (b) => (!activeRoom || b.room_id === activeRoom) && !b.archived
  );
  const pool =
    inRoomActive.length > 0
      ? inRoomActive
      : bubbles.filter((b) => !activeRoom || b.room_id === activeRoom);
  const candidates = pool.length > 0 ? pool : bubbles;

  return [...candidates].sort((a, b) => {
    const focusDiff = (b.focus_pct ?? 0) - (a.focus_pct ?? 0);
    if (focusDiff !== 0) return focusDiff;
    const slotA = a.residency?.slot_index ?? 99;
    const slotB = b.residency?.slot_index ?? 99;
    return slotA - slotB;
  })[0];
}

/**
 * Initialize the Hood Latch power-user plug-in module.
 */
export function initHoodLatch(ctx = {}) {
  const doc = ctx?.document || globalThis.document || null;
  const keyTarget = ctx?.keyTarget || globalThis.window || doc || null;
  ensureHoodLatchStylesheet(doc);

  const rpc = resolveRpc(ctx);
  let cachedSnapshot = ctx?.snapshot || ctx?.state || null;

  // Multiplexed event bus bridging host `ctx` subscriptions, DOM CustomEvents, and manual pushes
  const subscribers = new Set();
  const cleanups = [];

  const dispatchDaemonEvent = (ev) => {
    if (!ev || typeof ev !== 'object') return;
    const kind = ev.type || ev.event || ev.params?.event;
    if (kind === 'state.updated' && ev.data?.bubbles) {
      cachedSnapshot = ev.data;
    }
    for (const fn of subscribers) {
      try {
        fn(ev);
      } catch {
        // Keep other listeners alive
      }
    }
  };

  const subscribe = (handler) => {
    if (typeof handler !== 'function') return () => {};
    subscribers.add(handler);
    return () => {
      subscribers.delete(handler);
    };
  };

  // Connect to whichever event subscription hook `ui-core` provides on `ctx`
  const hostSubFn =
    ctx?.subscribe ||
    ctx?.onEvent ||
    ctx?.onDaemonEvent ||
    ctx?.events?.subscribe ||
    ctx?.events?.on ||
    ctx?.client?.subscribe ||
    ctx?.client?.onEvent;

  if (typeof hostSubFn === 'function') {
    const unsub = hostSubFn.call(ctx?.client || ctx?.events || ctx, dispatchDaemonEvent);
    if (typeof unsub === 'function') {
      cleanups.push(unsub);
    }
  } else if (
    ctx?.autoConnectWs !== false &&
    typeof globalThis.WebSocket === 'function' &&
    globalThis.location?.host
  ) {
    try {
      const proto = globalThis.location.protocol === 'https:' ? 'wss:' : 'ws:';
      const ws = new globalThis.WebSocket(`${proto}//${globalThis.location.host}/ws`);
      ws.addEventListener('message', (msgEv) => {
        if (typeof msgEv?.data !== 'string') return;
        try {
          const parsed = JSON.parse(msgEv.data);
          if (parsed?.method === 'minosd.event' || parsed?.type) {
            dispatchDaemonEvent(parsed);
          }
        } catch {
          // Ignore non-JSON frames
        }
      });
      cleanups.push(() => {
        try {
          ws.close();
        } catch {
          // Ignore close errors
        }
      });
    } catch {
      // Passive fallback only; host DOM events or RPC polling still work
    }
  }

  // Also listen for DOM CustomEvent('minosd:event', { detail }) if dispatched on window/document
  if (keyTarget && typeof keyTarget.addEventListener === 'function') {
    const onCustomDomEvent = (domEv) => {
      if (domEv?.detail) dispatchDaemonEvent(domEv.detail);
    };
    keyTarget.addEventListener('minosd:event', onCustomDomEvent);
    cleanups.push(() => keyTarget.removeEventListener('minosd:event', onCustomDomEvent));
  }

  const getLatestSnapshot = () => {
    if (typeof ctx?.getSnapshot === 'function') {
      const s = ctx.getSnapshot();
      if (s) {
        cachedSnapshot = s;
        return s;
      }
    }
    if (typeof ctx?.getState === 'function') {
      const s = ctx.getState();
      if (s) {
        cachedSnapshot = s;
        return s;
      }
    }
    if (ctx?.snapshot) return ctx.snapshot;
    if (ctx?.state) return ctx.state;
    return cachedSnapshot;
  };

  const fetchSnapshot = async () => {
    const local = getLatestSnapshot();
    try {
      const fresh = await rpc('minosd.state.get', {});
      if (fresh && typeof fresh === 'object') {
        cachedSnapshot = fresh;
        return fresh;
      }
    } catch {
      // Fall back to in-memory snapshot if offline or mocked
    }
    return local;
  };

  const notifyHostRefresh = async (preferredBubbleId = null, preferredLensId = null) => {
    if (preferredBubbleId && typeof ctx?.onFocusBubble === 'function') {
      await ctx.onFocusBubble(preferredBubbleId);
    }
    if (preferredLensId && typeof ctx?.onSelectLens === 'function') {
      await ctx.onSelectLens(preferredLensId);
    }
    if (typeof ctx?.refreshState === 'function') {
      await ctx.refreshState();
    } else if (typeof ctx?.onStateChanged === 'function') {
      await ctx.onStateChanged(cachedSnapshot);
    }
  };

  /**
   * Jump directly to a specific bubble & open/focus either `terminal` (`>_ Shell`) or `trace` (`◈ Trace`).
   */
  async function jumpToBubbleLens({ roomId = null, bubbleId, catalogKind = 'terminal' }) {
    if (!bubbleId) return null;
    const snap = getLatestSnapshot();
    if (roomId && snap?.active_room_id && snap.active_room_id !== roomId) {
      await rpc('minosd.room.switch', { room_id: roomId });
    }
    await rpc('minosd.bubble.focus', { bubble_id: bubbleId });

    // Ensure both power-user lenses are unlocked on the bubble, activating the requested one last
    const otherKind = catalogKind === 'terminal' ? 'trace' : 'terminal';
    const otherTitle = otherKind === 'terminal' ? '>_ Shell' : '◈ Trace';
    const targetTitle = catalogKind === 'terminal' ? '>_ Shell' : '◈ Trace';

    const existingLenses = Array.isArray(snap?.lenses)
      ? snap.lenses.filter((l) => l.bubble_id === bubbleId)
      : [];
    const hasOther = existingLenses.some((l) => getLensCatalogKind(l) === otherKind);
    if (!hasOther) {
      await rpc('minosd.lens.open', buildCatalogLensOpenParams(bubbleId, otherKind, otherTitle));
    }

    const opened = await rpc(
      'minosd.lens.open',
      buildCatalogLensOpenParams(bubbleId, catalogKind, targetTitle)
    );
    const lensId = opened?.lens_id ?? opened?.lens?.lens_id ?? null;
    await notifyHostRefresh(bubbleId, lensId);
    return opened;
  }

  /**
   * Handle `Ctrl+Backquote`:
   * - In Hub (`!focused_bubble_id`): focuses active bubble in Split Detail Mode and opens `>_ Shell` (& `◈ Trace`).
   * - In Bubble (`focused_bubble_id`): ensures `>_ Shell` & `◈ Trace` lenses are open, or toggles focus between them.
   */
  async function unlockOrCycleHoodLatchLenses() {
    const snap = await fetchSnapshot();
    if (!snap) return null;

    const wasInHub = !snap.focused_bubble_id;
    const targetBubble = pickBestRoomBubble(snap);
    if (!targetBubble) return null;

    const bid = targetBubble.bubble_id;
    if (wasInHub) {
      await rpc('minosd.bubble.focus', { bubble_id: bid });
      // Unlock `◈ Trace` tab in background and focus `>_ Shell` as active Split Detail lens
      await rpc('minosd.lens.open', buildCatalogLensOpenParams(bid, 'trace', '◈ Trace'));
      const shellRes = await rpc(
        'minosd.lens.open',
        buildCatalogLensOpenParams(bid, 'terminal', '>_ Shell')
      );
      await notifyHostRefresh(bid, shellRes?.lens_id ?? shellRes?.lens?.lens_id ?? null);
      return { mode: 'hub-to-shell', bubbleId: bid, activeCatalogKind: 'terminal' };
    }

    const bubbleLenses = (Array.isArray(snap.lenses) ? snap.lenses : []).filter(
      (l) => l.bubble_id === bid
    );
    const shellLens = bubbleLenses.find((l) => getLensCatalogKind(l) === 'terminal');
    const traceLens = bubbleLenses.find((l) => getLensCatalogKind(l) === 'trace');

    if (!shellLens || !traceLens) {
      if (!traceLens) {
        await rpc('minosd.lens.open', buildCatalogLensOpenParams(bid, 'trace', '◈ Trace'));
      }
      const shellRes = await rpc(
        'minosd.lens.open',
        buildCatalogLensOpenParams(bid, 'terminal', '>_ Shell')
      );
      await notifyHostRefresh(bid, shellRes?.lens_id ?? shellRes?.lens?.lens_id ?? null);
      return { mode: 'unlocked-both', bubbleId: bid, activeCatalogKind: 'terminal' };
    }

    // Both `>_ Shell` and `◈ Trace` are already open: toggle active lens between them!
    const currentActiveId = targetBubble.active_lens_id;
    const nextKind = currentActiveId === shellLens.lens_id ? 'trace' : 'terminal';
    const nextTitle = nextKind === 'terminal' ? '>_ Shell' : '◈ Trace';
    const switched = await rpc(
      'minosd.lens.open',
      buildCatalogLensOpenParams(bid, nextKind, nextTitle)
    );
    await notifyHostRefresh(bid, switched?.lens_id ?? switched?.lens?.lens_id ?? null);
    return { mode: 'cycled', bubbleId: bid, activeCatalogKind: nextKind };
  }

  const supervisor = new SupervisorOverlay({
    mountRoot: ctx?.overlayRoot || doc?.body || null,
    rpc,
    getSnapshot: getLatestSnapshot,
    subscribe,
    onJumpToBubbleLens: jumpToBubbleLens,
    onPanicRevoke: ctx?.onPanicRevoke || null,
  });

  function toggleSupervisorOverlay(forceState = undefined) {
    if (typeof forceState === 'boolean') {
      return forceState ? supervisor.open() : Promise.resolve(supervisor.close());
    }
    return supervisor.toggle();
  }

  // Capture-phase keybinding listener so custom keymaps or iframe/input handlers cannot swallow it
  const onCaptureKeyDown = (event) => {
    if (isSupervisorQuakeShortcut(event)) {
      if (typeof event.preventDefault === 'function') event.preventDefault();
      if (typeof event.stopPropagation === 'function') event.stopPropagation();
      if (typeof event.stopImmediatePropagation === 'function') event.stopImmediatePropagation();
      toggleSupervisorOverlay();
      return;
    }
    if (isHoodLatchShellShortcut(event)) {
      if (typeof event.preventDefault === 'function') event.preventDefault();
      if (typeof event.stopPropagation === 'function') event.stopPropagation();
      if (typeof event.stopImmediatePropagation === 'function') event.stopImmediatePropagation();
      unlockOrCycleHoodLatchLenses();
    }
  };

  if (keyTarget && typeof keyTarget.addEventListener === 'function') {
    keyTarget.addEventListener('keydown', onCaptureKeyDown, { capture: true });
    cleanups.push(() =>
      keyTarget.removeEventListener('keydown', onCaptureKeyDown, { capture: true })
    );
  }

  function renderTerminalLens(arg1 = {}, maybeBubble = null) {
    const opts =
      arg1 && typeof arg1 === 'object' && 'container' in arg1
        ? arg1
        : { container: arg1, bubble: maybeBubble };
    return mountTerminalLens({
      container: opts.container,
      bubble: opts.bubble,
      snapshot: opts.snapshot || getLatestSnapshot(),
      rpc: normalizeRpcFn(opts.rpc) || rpc,
      subscribe: opts.subscribe || subscribe,
      initialCols: opts.initialCols,
      initialRows: opts.initialRows,
    });
  }

  function renderTraceLens(arg1 = {}, maybeBubble = null) {
    const opts =
      arg1 && typeof arg1 === 'object' && 'container' in arg1
        ? arg1
        : { container: arg1, bubble: maybeBubble };
    return mountTraceLens({
      container: opts.container,
      bubble: opts.bubble,
      snapshot: opts.snapshot || getLatestSnapshot(),
      rpc: normalizeRpcFn(opts.rpc) || rpc,
      subscribe: opts.subscribe || subscribe,
      limit: opts.limit,
    });
  }

  function destroy() {
    supervisor.destroy();
    while (cleanups.length > 0) {
      const fn = cleanups.pop();
      try {
        fn();
      } catch {
        // Ignore teardown errors
      }
    }
    subscribers.clear();
  }

  const api = {
    renderTerminalLens,
    renderTraceLens,
    toggleSupervisorOverlay,
    destroy,
    // Additional power-user & host-integration hooks
    supervisor,
    unlockOrCycleHoodLatchLenses,
    jumpToBubbleLens,
    handleEvent: dispatchDaemonEvent,
    onEvent: dispatchDaemonEvent,
  };

  if (ctx && typeof ctx === 'object') {
    ctx.hoodLatch = api;
  }

  return api;
}

export default initHoodLatch;
