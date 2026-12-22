/**
 * MinOS AgentShell — GenUI & SEP-1865 MCP Apps Public Facade (`src/genui/index.js`)
 *
 * Dynamically imported by `ui-core` (`import('./genui/index.js')`) with zero shared-file
 * merge conflicts across `ui-core`, `genui-mcp-apps`, and `hood-latch`.
 */

import {
  AppBridge,
  HOST_INFO,
  IFRAME_SANDBOX_POLICY,
  MAX_IFRAME_HEIGHT_PX,
  MIN_IFRAME_HEIGHT_PX,
  PostMessageTransport,
  SEP1865_PROTOCOL_VERSION,
  buildGuestFrameUrl,
  buildHostContext,
  mountMcpAppLens,
  validateExternalLinkUrl,
} from "./mcp-app-host.js";
import { renderCatalogLens, reorderWhiteboardCards } from "./catalog-lenses.js";
import { renderApprovalGates } from "./approval-gate.js";

const GENUI_STYLESHEET_MARKER = "minos-genui-stylesheet";

/** @type {Set<AppBridge>} */
const mountedBridges = new Set();

/** @type {WeakMap<object, () => void>} */
const surfaceCleanups = new WeakMap();

/** @type {WeakMap<object, () => void>} */
const approvalCleanups = new WeakMap();

let registeredCtx = null;

function resolveStylesheetHref(doc) {
  try {
    if (typeof import.meta?.url === "string" && import.meta.url.startsWith("http")) {
      return new URL("../../styles/genui.css", import.meta.url).href;
    }
  } catch {
    // fallback below
  }
  const baseHref = doc?.location?.href || globalThis.location?.href || "";
  if (typeof baseHref === "string" && baseHref.startsWith("http")) {
    try {
      return new URL("./styles/genui.css", baseHref).href;
    } catch {
      // fallback below
    }
  }
  return "./styles/genui.css";
}

/**
 * Ensure `styles/genui.css` is injected into `document.head` once and register the GenUI
 * facade on the shared `AgentShell` host context `ctx`.
 *
 * @param {object} [ctx]
 */
export function initGenUi(ctx = {}) {
  registeredCtx = ctx && typeof ctx === "object" ? ctx : {};
  const doc = registeredCtx.doc || globalThis.document;

  if (doc && doc.head && typeof doc.createElement === "function") {
    const existing =
      typeof doc.head.querySelector === "function"
        ? doc.head.querySelector(`link[data-${GENUI_STYLESHEET_MARKER}]`) ||
          doc.head.querySelector('link[href$="styles/genui.css"]')
        : null;

    if (!existing) {
      const link = doc.createElement("link");
      link.setAttribute("rel", "stylesheet");
      link.setAttribute("href", resolveStylesheetHref(doc));
      link.setAttribute(`data-${GENUI_STYLESHEET_MARKER}`, "true");
      doc.head.appendChild(link);
    }
  }

  const facade = {
    initGenUi,
    renderLensSurface,
    renderApprovalBanner,
    notifyHostContextChanged,
    getMountedBridges: () => Array.from(mountedBridges),
    destroy() {
      for (const bridge of Array.from(mountedBridges)) {
        bridge.destroy();
      }
      mountedBridges.clear();
    },
  };

  if (ctx && typeof ctx === "object") {
    ctx.genui = facade;
  }

  return facade;
}

function runPriorCleanup(map, container) {
  if (!container || typeof container !== "object") return;
  const prev = map.get(container);
  if (typeof prev === "function") {
    map.delete(container);
    try {
      prev();
    } catch {
      // ignore stale cleanup errors
    }
  }
}

function renderEmptyOrFallbackSurface(doc, container, { bubble, rpc, onOpenCatalogLens, message }) {
  const root = doc.createElement("div");
  root.className = "genui-lens-root";

  const card = doc.createElement("section");
  card.className = "genui-card";

  const title = doc.createElement("h4");
  title.className = "genui-card-title";
  title.textContent = message || "Seleziona una lente per questa bolla";
  card.appendChild(title);

  const bar = doc.createElement("div");
  bar.className = "genui-ghost-bar";

  const label = doc.createElement("span");
  label.className = "genui-ghost-label";
  label.textContent = "Posso aprirti anche…";
  bar.appendChild(label);

  for (const [kind, text] of [
    ["todo", "✓ Checklist"],
    ["emails", "✉ Email"],
    ["chart", "📈 Grafico"],
    ["pdf", "📄 PDF"],
    ["diff", "± Diff"],
  ]) {
    const btn = doc.createElement("button");
    btn.type = "button";
    btn.className = "genui-ghost-chip";
    btn.dataset.suggestLens = kind;
    btn.textContent = text;
    btn.addEventListener("click", () => {
      if (typeof onOpenCatalogLens === "function") {
        onOpenCatalogLens(kind);
      } else if (typeof rpc === "function") {
        void rpc("minosd.lens.open", {
          bubble_id: bubble?.bubble_id,
          room_id: bubble?.room_id,
          target: { kind: "catalog", catalog_kind: kind, props: {} },
        });
      }
    });
    bar.appendChild(btn);
  }

  card.appendChild(bar);
  root.appendChild(card);
  container.replaceChildren(root);
  return () => {};
}

/**
 * Render either a Fast-Path Typed Catalog Lens (`todo`, `emails`, `chart`, `pdf`, `diff`),
 * delegate `terminal` / `trace` catalog lenses to `ctx.hoodLatch` if available, or mount
 * an origin-isolated SEP-1865 `mcp_app` iframe via `AppBridge`.
 *
 * @returns {() => void} Cleanup teardown callback.
 */
function normalizeRpcCallable(candidate) {
  if (typeof candidate === "function") return candidate;
  if (candidate && typeof candidate.call === "function") return candidate.call.bind(candidate);
  if (candidate && typeof candidate.rpc === "function") return candidate.rpc.bind(candidate);
  return null;
}

export function renderLensSurface({
  container,
  bubble = null,
  lens = null,
  snapshot = null,
  rpc = null,
  uiProfile = null,
  onOpenCatalogLens = null,
  bubbleAccentHex = undefined,
  hoodLatch = null,
  doc = registeredCtx?.doc || globalThis.document,
  win = registeredCtx?.win || globalThis.window || globalThis,
  location = undefined,
} = {}) {
  if (!container || !doc) {
    return () => {};
  }

  runPriorCleanup(surfaceCleanups, container);

  const effectiveRpc = normalizeRpcCallable(rpc) || normalizeRpcCallable(registeredCtx?.rpc) || normalizeRpcCallable(registeredCtx?.callRpc);
  const effectiveProfile = uiProfile || snapshot?.ui_profile || registeredCtx?.uiProfile || null;
  const effectiveHoodLatch = hoodLatch || registeredCtx?.hoodLatch || null;

  if (!lens || !lens.spec || typeof lens.spec !== "object") {
    const noop = renderEmptyOrFallbackSurface(doc, container, {
      bubble,
      rpc: effectiveRpc,
      onOpenCatalogLens,
      message: "Nessuna lente attiva — apri una superficie rapida",
    });
    surfaceCleanups.set(container, noop);
    return noop;
  }

  const specKind = String(lens.spec.kind || "catalog").toLowerCase();

  if (specKind === "mcp_app") {
    const bridge = mountMcpAppLens({
      container,
      bubble,
      lens,
      spec: lens.spec,
      rpc: effectiveRpc,
      uiProfile: effectiveProfile,
      bubbleAccentHex: bubbleAccentHex ?? bubble?.accent_hex ?? null,
      doc,
      win,
      location: location || win?.location || globalThis.location,
    });
    mountedBridges.add(bridge);

    let cleaned = false;
    const teardown = () => {
      if (cleaned) return;
      cleaned = true;
      mountedBridges.delete(bridge);
      if (surfaceCleanups.get(container) === teardown) {
        surfaceCleanups.delete(container);
      }
      bridge.destroy();
    };

    surfaceCleanups.set(container, teardown);
    return teardown;
  }

  const catalogKind = String(lens.spec.catalog_kind || "todo").toLowerCase();

  if (catalogKind === "terminal" || catalogKind === "pty" || catalogKind === "shell") {
    if (effectiveHoodLatch && typeof effectiveHoodLatch.renderTerminalLens === "function") {
      const subCleanup = effectiveHoodLatch.renderTerminalLens({
        container,
        bubble,
        lens,
        snapshot,
        rpc: effectiveRpc,
        uiProfile: effectiveProfile,
      });
      let cleaned = false;
      const teardown = () => {
        if (cleaned) return;
        cleaned = true;
        if (surfaceCleanups.get(container) === teardown) {
          surfaceCleanups.delete(container);
        }
        if (typeof subCleanup === "function") subCleanup();
      };
      surfaceCleanups.set(container, teardown);
      return teardown;
    }
    const fallbackCleanup = renderEmptyOrFallbackSurface(doc, container, {
      bubble,
      rpc: effectiveRpc,
      onOpenCatalogLens,
      message: ">_ Lente Terminale (in attesa del modulo Hood-Latch)",
    });
    surfaceCleanups.set(container, fallbackCleanup);
    return fallbackCleanup;
  }

  if (catalogKind === "trace" || catalogKind === "logs") {
    if (effectiveHoodLatch && typeof effectiveHoodLatch.renderTraceLens === "function") {
      const subCleanup = effectiveHoodLatch.renderTraceLens({
        container,
        bubble,
        lens,
        snapshot,
        rpc: effectiveRpc,
        uiProfile: effectiveProfile,
      });
      let cleaned = false;
      const teardown = () => {
        if (cleaned) return;
        cleaned = true;
        if (surfaceCleanups.get(container) === teardown) {
          surfaceCleanups.delete(container);
        }
        if (typeof subCleanup === "function") subCleanup();
      };
      surfaceCleanups.set(container, teardown);
      return teardown;
    }
    const fallbackCleanup = renderEmptyOrFallbackSurface(doc, container, {
      bubble,
      rpc: effectiveRpc,
      onOpenCatalogLens,
      message: "◈ Lente Trace (in attesa del modulo Hood-Latch)",
    });
    surfaceCleanups.set(container, fallbackCleanup);
    return fallbackCleanup;
  }

  const catalogCleanup = renderCatalogLens({
    container,
    bubble,
    lens,
    snapshot,
    rpc: effectiveRpc,
    onOpenCatalogLens,
    doc,
    win,
  });

  let cleaned = false;
  const teardown = () => {
    if (cleaned) return;
    cleaned = true;
    if (surfaceCleanups.get(container) === teardown) {
      surfaceCleanups.delete(container);
    }
    if (typeof catalogCleanup === "function") {
      catalogCleanup();
    }
  };

  surfaceCleanups.set(container, teardown);
  return teardown;
}

/**
 * Render OS-Trusted `ApprovalGate` cards (`AllowOnce` / `AllowForLease` / `Deny`)
 * strictly outside any guest iframe.
 */
export function renderApprovalBanner({
  container,
  approvals = [],
  bubbleId = null,
  rpc = null,
  doc = registeredCtx?.doc || globalThis.document,
  nowFn = undefined,
} = {}) {
  if (!container || !doc) {
    return () => {};
  }

  runPriorCleanup(approvalCleanups, container);

  const effectiveRpc = normalizeRpcCallable(rpc) || normalizeRpcCallable(registeredCtx?.rpc) || normalizeRpcCallable(registeredCtx?.callRpc);
  const stopBanner = renderApprovalGates({
    container,
    approvals,
    bubbleId,
    rpc: effectiveRpc,
    doc,
    nowFn,
  });

  let cleaned = false;
  const teardown = () => {
    if (cleaned) return;
    cleaned = true;
    if (approvalCleanups.get(container) === teardown) {
      approvalCleanups.delete(container);
    }
    if (typeof stopBanner === "function") {
      stopBanner();
    }
  };

  approvalCleanups.set(container, teardown);
  return teardown;
}

/**
 * Push live `ui/notifications/host-context-changed` CSS tokens and theme mode
 * to all currently mounted SEP-1865 MCP App `AppBridge` instances.
 *
 * @param {object} uiProfile
 * @param {string | undefined} [bubbleAccentHex]
 * @returns {number} Count of notified `AppBridge` instances.
 */
export function notifyHostContextChanged(uiProfile, bubbleAccentHex = undefined) {
  let count = 0;
  for (const bridge of mountedBridges) {
    bridge.updateHostContext(uiProfile, bubbleAccentHex);
    count += 1;
  }
  return count;
}

export {
  AppBridge,
  HOST_INFO,
  IFRAME_SANDBOX_POLICY,
  MAX_IFRAME_HEIGHT_PX,
  MIN_IFRAME_HEIGHT_PX,
  PostMessageTransport,
  SEP1865_PROTOCOL_VERSION,
  buildGuestFrameUrl,
  buildHostContext,
  mountMcpAppLens,
  renderApprovalGates,
  renderCatalogLens,
  reorderWhiteboardCards,
  validateExternalLinkUrl,
};
