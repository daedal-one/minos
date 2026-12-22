import test from "node:test";
import assert from "node:assert/strict";
import { performance } from "node:perf_hooks";

import {
  AppBridge,
  IFRAME_SANDBOX_POLICY,
  SEP1865_PROTOCOL_VERSION,
  buildGuestFrameUrl,
  buildHostContext,
  initGenUi,
  notifyHostContextChanged,
  renderApprovalBanner,
  renderLensSurface,
  reorderWhiteboardCards,
  validateExternalLinkUrl,
} from "../src/genui/index.js";

// ============================================================================
// Minimal Spec-Faithful DOM & Window Harness (Zero External Dependencies)
// ============================================================================

class MiniClassList {
  constructor(owner) {
    this._owner = owner;
  }

  _set() {
    return new Set(
      String(this._owner.className || "")
        .split(/\s+/)
        .filter(Boolean)
    );
  }

  _sync(set) {
    this._owner.className = Array.from(set).join(" ");
  }

  add(...tokens) {
    const s = this._set();
    for (const t of tokens) if (t) s.add(t);
    this._sync(s);
  }

  remove(...tokens) {
    const s = this._set();
    for (const t of tokens) s.delete(t);
    this._sync(s);
  }

  toggle(token, force) {
    const s = this._set();
    const shouldHave = force !== undefined ? Boolean(force) : !s.has(token);
    if (shouldHave) s.add(token);
    else s.delete(token);
    this._sync(s);
    return shouldHave;
  }

  contains(token) {
    return this._set().has(token);
  }
}

function camelToKebab(str) {
  return str.replace(/[A-Z]/g, (m) => `-${m.toLowerCase()}`);
}

class MiniNode {
  constructor(nodeName, ownerDocument) {
    this.nodeName = nodeName;
    this.tagName = String(nodeName).toUpperCase();
    this.ownerDocument = ownerDocument;
    this.parentNode = null;
    this.childNodes = [];
    this.attributes = new Map();
    this.style = {
      setProperty(k, v) {
        this[k] = String(v);
      },
    };
    this._listeners = new Map();
    this._className = "";
    this.classList = new MiniClassList(this);
    this.value = "";
    this.disabled = false;

    const self = this;
    this.dataset = new Proxy(
      {},
      {
        get(_target, prop) {
          if (typeof prop !== "string") return undefined;
          return self.attributes.get(`data-${camelToKebab(prop)}`);
        },
        set(_target, prop, val) {
          if (typeof prop === "string") {
            self.attributes.set(`data-${camelToKebab(prop)}`, String(val));
          }
          return true;
        },
      }
    );
  }

  get className() {
    return this._className;
  }

  set className(v) {
    this._className = String(v || "");
    this.attributes.set("class", this._className);
  }

  get children() {
    return this.childNodes.filter((c) => c.nodeName !== "#text");
  }

  get nextSibling() {
    if (!this.parentNode) return null;
    const idx = this.parentNode.childNodes.indexOf(this);
    return idx >= 0 && idx + 1 < this.parentNode.childNodes.length
      ? this.parentNode.childNodes[idx + 1]
      : null;
  }

  get textContent() {
    if (this.nodeName === "#text") return this._text || "";
    return this.childNodes.map((c) => c.textContent).join("");
  }

  set textContent(val) {
    if (this.nodeName === "#text") {
      this._text = String(val ?? "");
      return;
    }
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    if (val !== "" && val !== null && val !== undefined) {
      const txt = new MiniNode("#text", this.ownerDocument);
      txt._text = String(val);
      txt.parentNode = this;
      this.childNodes.push(txt);
    }
  }

  setAttribute(name, val) {
    const k = String(name);
    const v = String(val);
    this.attributes.set(k, v);
    if (k === "class") this._className = v;
  }

  getAttribute(name) {
    const k = String(name);
    return this.attributes.has(k) ? this.attributes.get(k) : null;
  }

  removeAttribute(name) {
    this.attributes.delete(String(name));
  }

  appendChild(child) {
    if (!child) return child;
    if (child.parentNode) {
      child.remove();
    }
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }

  insertBefore(newNode, refNode) {
    if (!refNode) return this.appendChild(newNode);
    if (newNode.parentNode) newNode.remove();
    const idx = this.childNodes.indexOf(refNode);
    if (idx < 0) return this.appendChild(newNode);
    newNode.parentNode = this;
    this.childNodes.splice(idx, 0, newNode);
    return newNode;
  }

  replaceChildren(...nodes) {
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    for (const n of nodes) {
      if (n !== null && n !== undefined) {
        this.appendChild(
          typeof n === "string" ? this.ownerDocument.createTextNode(n) : n
        );
      }
    }
  }

  remove() {
    if (!this.parentNode) return;
    const idx = this.parentNode.childNodes.indexOf(this);
    if (idx >= 0) this.parentNode.childNodes.splice(idx, 1);
    this.parentNode = null;
  }

  addEventListener(type, fn) {
    if (!this._listeners.has(type)) this._listeners.set(type, new Set());
    this._listeners.get(type).add(fn);
  }

  removeEventListener(type, fn) {
    this._listeners.get(type)?.delete(fn);
  }

  dispatchEvent(event) {
    const ev = event || {};
    if (!ev.target) ev.target = this;
    if (!ev.preventDefault) ev.preventDefault = () => {};
    let cur = this;
    while (cur) {
      const set = cur._listeners.get(ev.type);
      if (set) {
        for (const fn of Array.from(set)) {
          fn.call(cur, ev);
        }
      }
      if (ev.cancelBubble) break;
      cur = cur.parentNode;
    }
    return true;
  }

  async click() {
    this.dispatchEvent({ type: "click", bubbles: true });
    await new Promise((r) => setTimeout(r, 0));
  }

  matches(selector) {
    if (this.nodeName === "#text") return false;
    const sel = selector.trim();

    // Support tag[attr=...] / .class[attr=...] / [data-...] / tag / .class
    const attrRegex = /\[([a-zA-Z0-9_-]+)(?:(\$?=)"([^"]*)")?\]/g;
    let base = sel.replace(attrRegex, "").trim();
    if (base) {
      if (base.startsWith(".")) {
        const cls = base.slice(1);
        if (!this.classList.contains(cls)) return false;
      } else {
        const [tagPart, ...clsParts] = base.split(".");
        if (tagPart && this.tagName !== tagPart.toUpperCase()) return false;
        for (const c of clsParts) {
          if (!this.classList.contains(c)) return false;
        }
      }
    }

    let match;
    while ((match = attrRegex.exec(sel)) !== null) {
      const [, attrName, op, expected] = match;
      const actual = this.getAttribute(attrName);
      if (actual === null) return false;
      if (op === "=" && actual !== expected) return false;
      if (op === "$=" && !actual.endsWith(expected)) return false;
    }
    return true;
  }

  closest(selector) {
    let cur = this;
    while (cur && cur.nodeName !== "#document") {
      if (typeof cur.matches === "function" && cur.matches(selector)) return cur;
      cur = cur.parentNode;
    }
    return null;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }

  querySelectorAll(selector) {
    const out = [];
    const visit = (node) => {
      for (const child of node.children) {
        if (child.matches(selector)) out.push(child);
        visit(child);
      }
    };
    visit(this);
    return out;
  }
}

function createTestDom({ protocol = "http:", port = "4319", host = "127.0.0.1:4319" } = {}) {
  const winListeners = new Map();
  const openedLinks = [];

  const location = {
    protocol,
    port,
    host,
    href: protocol === "file:" ? "file:///apps/agentshell/index.html" : `${protocol}//${host}/`,
  };

  const doc = {
    location,
    head: null,
    body: null,
    pointHitEl: null,
    createElement(tag) {
      const node = new MiniNode(tag, doc);
      if (String(tag).toLowerCase() === "iframe") {
        node.sentToGuest = [];
        node.contentWindow = {
          postMessage(payload, targetOrigin) {
            node.sentToGuest.push({ payload, targetOrigin });
          },
        };
      }
      return node;
    },
    createElementNS(_ns, tag) {
      return new MiniNode(tag, doc);
    },
    createTextNode(text) {
      const n = new MiniNode("#text", doc);
      n._text = String(text ?? "");
      return n;
    },
    elementFromPoint() {
      return doc.pointHitEl;
    },
  };

  doc.head = new MiniNode("head", doc);
  doc.body = new MiniNode("body", doc);

  const win = {
    location,
    document: doc,
    openedLinks,
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, new Set());
      winListeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      winListeners.get(type)?.delete(fn);
    },
    dispatchMessage({ source, origin, data }) {
      const handlers = winListeners.get("message");
      if (!handlers) return;
      for (const fn of Array.from(handlers)) {
        fn({ type: "message", source, origin, data });
      }
    },
    open(url, target, features) {
      const winHandle = { opener: win };
      openedLinks.push({ url, target, features, winHandle });
      return winHandle;
    },
  };

  return { doc, win, location, openedLinks };
}

const SAMPLE_DARK_PROFILE = {
  styles: {
    theme_mode: "dark",
    palette: {
      bg_void: "#0B0E14",
      surface_glass: "#151B26",
      text_primary: "#F3F5F8",
      text_secondary: "#9BA7B8",
      accent_primary: "#38BDF8",
      accent_secondary: "#A78BFA",
    },
    typography: {
      font_scale: 1.0,
      font_preset: "system",
    },
  },
};

const SAMPLE_LIGHT_PROFILE = {
  styles: {
    theme_mode: "light",
    palette: {
      bg_void: "#F6F4EF",
      surface_glass: "#ECE8DF",
      text_primary: "#18181B",
      text_secondary: "#3F3F46",
      accent_primary: "#1D4ED8",
      accent_secondary: "#0F766E",
    },
    typography: {
      font_scale: 1.05,
      font_preset: "editorial",
    },
  },
};

// ============================================================================
// Tests
// ============================================================================

test("initGenUi injects styles/genui.css idempotently and registers ctx.genui", () => {
  const { doc, win } = createTestDom();
  const ctx = { doc, win };

  const api1 = initGenUi(ctx);
  const api2 = initGenUi(ctx);

  assert.equal(ctx.genui, api2);
  assert.equal(typeof api1.renderLensSurface, "function");
  const links = doc.head.querySelectorAll("link");
  assert.equal(links.length, 1);
  assert.equal(links[0].getAttribute("rel"), "stylesheet");
  assert.ok(links[0].getAttribute("href").endsWith("styles/genui.css"));
});

test("buildGuestFrameUrl builds isolated *.views.localhost URL and file: fallback", () => {
  const uuid = "9F8C2B4A-61E0-4D91-8A3C-52E170C9B114";

  const standard = buildGuestFrameUrl(uuid, { protocol: "http:", port: "" });
  assert.equal(
    standard.url,
    "http://9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:4319/frame"
  );
  assert.equal(
    standard.expectedOrigin,
    "http://9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:4319"
  );

  const customPort = buildGuestFrameUrl(uuid, { protocol: "http:", port: "5199" });
  assert.equal(
    customPort.url,
    "http://9f8c2b4a-61e0-4d91-8a3c-52e170c9b114.views.localhost:5199/frame"
  );

  const fileFallback = buildGuestFrameUrl(uuid, { protocol: "file:", port: "" });
  assert.equal(fileFallback.url, "/mcp-app/9f8c2b4a-61e0-4d91-8a3c-52e170c9b114");
  assert.equal(fileFallback.isFileFallback, true);

  assert.throws(() => buildGuestFrameUrl("evil.com/../../x", { protocol: "http:", port: "4319" }));
});

test("SEP-1865 ui/initialize handshake, sandbox enforcement, and initial tool payload push", async () => {
  const { doc, win } = createTestDom({ protocol: "http:", port: "4319" });
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  const viewUuid = "9f8c2b4a-61e0-4d91-8a3c-52e170c9b114";
  const expectedOrigin = `http://${viewUuid}.views.localhost:4319`;

  const teardown = renderLensSurface({
    container,
    bubble: { bubble_id: "email-davide", room_id: "workspace" },
    lens: {
      lens_id: "lns_custom_mcp",
      bubble_id: "email-davide",
      title: "Interactive SLA Explorer",
      spec: {
        kind: "mcp_app",
        view_uuid: viewUuid,
        resource_uri: `ui://minos-genui/lens/${viewUuid}.html`,
        mcp_server: "minos-genui",
        bound_tool_name: "minos.render_bespoke_lens",
        tool_input: { query: "QueryEngine p95", window_days: 30 },
        tool_result: {
          content: [{ type: "text", text: "p95 = 11.9ms" }],
          structuredContent: { p95_ms: 11.9 },
        },
        prefers_border: true,
      },
    },
    uiProfile: SAMPLE_DARK_PROFILE,
    bubbleAccentHex: "#22D3EE",
    doc,
    win,
  });

  const iframe = container.querySelector("iframe");
  assert.ok(iframe, "MCP App iframe must be mounted");
  assert.equal(iframe.getAttribute("src"), `${expectedOrigin}/frame`);

  const sandbox = iframe.getAttribute("sandbox");
  assert.equal(sandbox, IFRAME_SANDBOX_POLICY);
  assert.equal(sandbox, "allow-scripts allow-same-origin allow-forms");
  assert.ok(!sandbox.includes("allow-popups"), "sandbox must NOT allow-popups");
  assert.ok(!sandbox.includes("allow-top-navigation"), "sandbox must NOT allow-top-navigation");

  // 1. Guest sends `ui/initialize`
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "mcp-1",
      method: "ui/initialize",
      params: {
        protocolVersion: "2026-01-26",
        appInfo: { name: "sla-explorer", version: "1.0.0" },
      },
    },
  });

  assert.equal(iframe.sentToGuest.length, 1);
  assert.equal(iframe.sentToGuest[0].targetOrigin, expectedOrigin);
  const initReply = iframe.sentToGuest[0].payload;
  assert.equal(initReply.jsonrpc, "2.0");
  assert.equal(initReply.id, "mcp-1");
  assert.equal(initReply.result.protocolVersion, SEP1865_PROTOCOL_VERSION);
  assert.deepEqual(initReply.result.hostInfo, {
    name: "MinOS AgentShell",
    version: "0.1.0",
  });
  assert.deepEqual(initReply.result.capabilities, {
    openLinks: {},
    serverTools: {},
    message: {},
    updateModelContext: {},
  });

  const ctx = initReply.result.hostContext;
  assert.equal(ctx.theme, "dark");
  assert.equal(ctx.platform, "web");
  assert.equal(ctx.displayMode, "inline");
  assert.equal(ctx.styles.variables["--color-background-primary"], "#0B0E14");
  assert.equal(ctx.styles.variables["--color-background-secondary"], "#151B26");
  assert.equal(ctx.styles.variables["--color-text-primary"], "#F3F5F8");
  assert.equal(ctx.styles.variables["--color-text-secondary"], "#9BA7B8");
  assert.equal(ctx.styles.variables["--color-ring-primary"], "#22D3EE");
  assert.ok(ctx.styles.variables["--color-border-primary"].startsWith("rgba("));
  assert.ok(ctx.styles.variables["--font-sans"].includes("Inter"));

  // 2. Guest sends `ui/notifications/initialized` -> receives `tool-input` and `tool-result`
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      method: "ui/notifications/initialized",
      params: {},
    },
  });

  assert.equal(iframe.sentToGuest.length, 3);
  assert.equal(iframe.sentToGuest[1].payload.method, "ui/notifications/tool-input");
  assert.deepEqual(iframe.sentToGuest[1].payload.params, {
    arguments: { query: "QueryEngine p95", window_days: 30 },
  });
  assert.equal(iframe.sentToGuest[2].payload.method, "ui/notifications/tool-result");
  assert.deepEqual(iframe.sentToGuest[2].payload.params.structuredContent, { p95_ms: 11.9 });

  // 3. Teardown sends `ui/resource-teardown` BEFORE removing iframe
  teardown();
  assert.equal(iframe.sentToGuest.length, 4);
  assert.equal(iframe.sentToGuest[3].payload.method, "ui/resource-teardown");
  assert.equal(iframe.parentNode, null, "iframe must be detached on teardown");
});

test("SEP-1865 strictly rejects cross-origin and spoofed-source postMessage frames", () => {
  const { doc, win } = createTestDom();
  const container = doc.createElement("div");
  const securityEvents = [];
  const rpcCalls = [];

  const viewUuid = "11112222-3333-4444-5555-666677778888";
  const bridge = new AppBridge({
    container,
    bubble: { bubble_id: "query-engine" },
    lens: { lens_id: "lns_sec", title: "Sec Lens" },
    spec: {
      kind: "mcp_app",
      view_uuid: viewUuid,
    },
    rpc: async (method, params) => {
      rpcCalls.push({ method, params });
      return {};
    },
    doc,
    win,
    onSecurityEvent: (ev) => securityEvents.push(ev),
  });

  // Attack 1: Right contentWindow, wrong origin
  win.dispatchMessage({
    source: bridge.iframe.contentWindow,
    origin: "http://evil-uuid.views.localhost:4319",
    data: {
      jsonrpc: "2.0",
      id: "atk-1",
      method: "ui/message",
      params: { text: "exfiltrate secrets" },
    },
  });

  // Attack 2: Right origin string, wrong window source
  win.dispatchMessage({
    source: { postMessage() {} },
    origin: `http://${viewUuid}.views.localhost:4319`,
    data: {
      jsonrpc: "2.0",
      id: "atk-2",
      method: "ui/initialize",
      params: {},
    },
  });

  assert.equal(bridge.transport.rejectedCount, 2);
  assert.equal(securityEvents.length, 2);
  assert.equal(securityEvents[0].reason, "origin_mismatch");
  assert.equal(securityEvents[1].reason, "source_mismatch");
  assert.equal(bridge.iframe.sentToGuest.length, 0, "must never reply to cross-origin messages");
  assert.equal(rpcCalls.length, 0, "must never dispatch RPC for cross-origin messages");

  bridge.destroy();
});

test("SEP-1865 ui/open-link blocks javascript:, data:, and file: URLs while allowing https: safely", () => {
  assert.equal(validateExternalLinkUrl("javascript:alert(document.cookie)").ok, false);
  assert.equal(validateExternalLinkUrl("  JAVASCRIPT:void(0) ").ok, false);
  assert.equal(validateExternalLinkUrl("data:text/html,<script>alert(1)</script>").ok, false);
  assert.equal(validateExternalLinkUrl("file:///etc/passwd").ok, false);
  assert.equal(validateExternalLinkUrl("https://minos.workspace.ai/docs").ok, true);

  const { doc, win, openedLinks } = createTestDom();
  const container = doc.createElement("div");
  const viewUuid = "aaaa1111-bbbb-2222-cccc-333344445555";
  const expectedOrigin = `http://${viewUuid}.views.localhost:4319`;

  const teardown = renderLensSurface({
    container,
    bubble: { bubble_id: "email-davide" },
    lens: {
      lens_id: "lns_links",
      title: "Link Test",
      spec: { kind: "mcp_app", view_uuid: viewUuid },
    },
    doc,
    win,
  });

  const iframe = container.querySelector("iframe");

  for (const [idx, badUrl] of [
    "javascript:alert(1)",
    "data:text/html,<h1>spoof</h1>",
    "file:///Users/carlo/.ssh/id_ed25519",
  ].entries()) {
    win.dispatchMessage({
      source: iframe.contentWindow,
      origin: expectedOrigin,
      data: {
        jsonrpc: "2.0",
        id: `bad-${idx}`,
        method: "ui/open-link",
        params: { url: badUrl },
      },
    });
  }

  assert.equal(openedLinks.length, 0, "unsafe URLs must never invoke window.open");
  assert.equal(iframe.sentToGuest.length, 3);
  for (const frame of iframe.sentToGuest) {
    assert.equal(frame.payload.error.code, -32602);
  }

  // Valid https: link opens with noopener,noreferrer and clears opener
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "good-1",
      method: "ui/open-link",
      params: { url: "https://workspace.ai/benchmarks/q1" },
    },
  });

  assert.equal(openedLinks.length, 1);
  assert.equal(openedLinks[0].url, "https://workspace.ai/benchmarks/q1");
  assert.equal(openedLinks[0].target, "_blank");
  assert.equal(openedLinks[0].features, "noopener,noreferrer");
  assert.equal(openedLinks[0].winHandle.opener, null);

  teardown();
});

test("notifyHostContextChanged broadcasts live theme & CSS token updates to all mounted MCP Apps", () => {
  const { doc, win } = createTestDom();
  const c1 = doc.createElement("div");
  const c2 = doc.createElement("div");

  const t1 = renderLensSurface({
    container: c1,
    bubble: { bubble_id: "b1" },
    lens: {
      lens_id: "l1",
      spec: { kind: "mcp_app", view_uuid: "uuid-bridge-one" },
    },
    uiProfile: SAMPLE_DARK_PROFILE,
    doc,
    win,
  });

  const t2 = renderLensSurface({
    container: c2,
    bubble: { bubble_id: "b2" },
    lens: {
      lens_id: "l2",
      spec: { kind: "mcp_app", view_uuid: "uuid-bridge-two" },
    },
    uiProfile: SAMPLE_DARK_PROFILE,
    doc,
    win,
  });

  const count = notifyHostContextChanged(SAMPLE_LIGHT_PROFILE, "#EC4899");
  assert.equal(count, 2);

  for (const host of [c1, c2]) {
    const iframe = host.querySelector("iframe");
    assert.equal(iframe.sentToGuest.length, 1);
    const notif = iframe.sentToGuest[0].payload;
    assert.equal(notif.method, "ui/notifications/host-context-changed");
    assert.equal(notif.params.theme, "light");
    assert.equal(notif.params.styles.variables["--color-background-primary"], "#F6F4EF");
    assert.equal(notif.params.styles.variables["--color-text-primary"], "#18181B");
    assert.equal(notif.params.styles.variables["--color-ring-primary"], "#EC4899");
    assert.ok(notif.params.styles.variables["--font-sans"].includes("Serif"));
  }

  const mapped = buildHostContext(SAMPLE_LIGHT_PROFILE, "#10B981");
  assert.equal(mapped.styles.variables["--color-ring-primary"], "#10B981");

  t1();
  t2();
  assert.equal(notifyHostContextChanged(SAMPLE_DARK_PROFILE), 0);
});

test("SEP-1865 ui/message, ui/update-model-context pills, size-changed clamping, and tools/call AbortController", async () => {
  const { doc, win } = createTestDom();
  const container = doc.createElement("div");
  const viewUuid = "deadbeef-1234-4567-89ab-cdef01234567";
  const expectedOrigin = `http://${viewUuid}.views.localhost:4319`;

  const rpcCalls = [];
  let capturedAbortSignal = null;
  let releaseSlowTool = null;

  const rpc = async (method, params, opts) => {
    rpcCalls.push({ method, params });
    if (method === "minosd.mcp.call_tool" && params.name === "slow.query") {
      capturedAbortSignal = opts?.signal || null;
      return new Promise((resolve) => {
        releaseSlowTool = resolve;
      });
    }
    if (method === "minosd.mcp.call_tool" && params.name === "minos.upsert_task") {
      const err = new Error("unknown minosd RPC method 'minosd.mcp.call_tool'");
      err.code = -32601;
      throw err;
    }
    return { ok: true, method };
  };

  const teardown = renderLensSurface({
    container,
    bubble: { bubble_id: "email-davide" },
    lens: {
      lens_id: "lns_ops",
      title: "Ops App",
      spec: { kind: "mcp_app", view_uuid: viewUuid },
    },
    rpc,
    doc,
    win,
  });

  const iframe = container.querySelector("iframe");

  // 1. `ui/notifications/size-changed` clamps within 150px..900px
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: { jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 40 } },
  });
  assert.equal(iframe.style.height, "150px");

  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: { jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 512 } },
  });
  assert.equal(iframe.style.height, "512px");

  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: { jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 2200 } },
  });
  assert.equal(iframe.style.height, "900px");

  // 2. `ui/message` forwards to `minosd.bubble.send`
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "msg-1",
      method: "ui/message",
      params: {
        role: "user",
        content: [{ type: "text", text: "Aggiorna la tabella SLA Q1" }],
      },
    },
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(rpcCalls[0].method, "minosd.bubble.send");
  assert.deepEqual(rpcCalls[0].params, {
    bubble_id: "email-davide",
    prompt: "Aggiorna la tabella SLA Q1",
  });

  // 3. `ui/update-model-context` calls `minosd.lens.update_context` & shows header pills
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "ctx-1",
      method: "ui/update-model-context",
      params: {
        structuredContent: { selected_shard: "shard-4", target_ms: 15 },
      },
    },
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(rpcCalls[1].method, "minosd.lens.update_context");
  const pills = container.querySelectorAll(".genui-context-pill");
  assert.equal(pills.length, 2);
  assert.ok(pills[0].textContent.includes("selected_shard: shard-4"));

  // 4. `tools/call` blocks privileged `minosd.approval.resolve`
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "forbid-1",
      method: "tools/call",
      params: { name: "minosd.approval.resolve", arguments: { approval_id: "x" } },
    },
  });
  await new Promise((r) => setTimeout(r, 0));
  const forbidReply = iframe.sentToGuest.find((m) => m.payload.id === "forbid-1");
  assert.equal(forbidReply.payload.error.code, -32004);

  // 5. `tools/call` falls back to `minosd.task.upsert` when `minosd.mcp.call_tool` is -32601
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "tool-1",
      method: "tools/call",
      params: { name: "minos.upsert_task", arguments: { title: "Follow-up SLA" } },
    },
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(rpcCalls.some((c) => c.method === "minosd.task.upsert"));

  // 6. `tools/call` in-flight AbortController aborts cleanly on unmount
  win.dispatchMessage({
    source: iframe.contentWindow,
    origin: expectedOrigin,
    data: {
      jsonrpc: "2.0",
      id: "slow-1",
      method: "tools/call",
      params: { name: "slow.query", arguments: {} },
    },
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(capturedAbortSignal, "AbortSignal must be passed to RPC");
  assert.equal(capturedAbortSignal.aborted, false);

  teardown();
  assert.equal(capturedAbortSignal.aborted, true, "unmounting lens must abort pending tools/call");
  if (releaseSlowTool) releaseSlowTool({ late: true });
});

test("Catalog Lenses render todo, emails, chart, pdf, and diff in <16ms with interactions & drag-to-reorder", async () => {
  const { doc, win } = createTestDom();
  const container = doc.createElement("div");
  const rpcCalls = [];
  const openedCatalogKinds = [];

  const rpc = async (method, params) => {
    rpcCalls.push({ method, params });
    return { ok: true };
  };

  const bubble = { bubble_id: "email-davide", room_id: "workspace", title: "Email Davide" };
  const snapshot = {
    active_room_id: "workspace",
    tasks: [
      {
        task_id: "tsk_1",
        room_id: "workspace",
        bubble_id: "email-davide",
        title: "Rispondere a Davide",
        notes: "Includere p95",
        status: "in_progress",
        priority: "high",
      },
      {
        task_id: "tsk_2",
        room_id: "workspace",
        bubble_id: "email-davide",
        title: "Archiviare log",
        status: "done",
        priority: "normal",
      },
    ],
  };

  // 1. `todo` lens (<16ms)
  const t0 = performance.now();
  const cleanTodo = renderLensSurface({
    container,
    bubble,
    snapshot,
    rpc,
    onOpenCatalogLens: (k) => openedCatalogKinds.push(k),
    lens: {
      lens_id: "lns_todo_1",
      title: "Azioni Davide",
      spec: { kind: "catalog", catalog_kind: "todo", props: {} },
    },
    doc,
    win,
  });
  const todoElapsedMs = performance.now() - t0;
  assert.ok(todoElapsedMs < 16, `Expected fast-path todo render <16ms, got ${todoElapsedMs}ms`);

  assert.ok(container.querySelector(".genui-ring-svg"), "SVG progress ring must render");
  const taskBtns = container.querySelectorAll(".genui-task-item");
  assert.equal(taskBtns.length, 2);
  await taskBtns[0].click();
  assert.equal(rpcCalls[0].method, "minosd.task.toggle");
  assert.equal(rpcCalls[0].params.task_id, "tsk_1");

  const ghostChips = container.querySelectorAll(".genui-ghost-chip");
  assert.equal(ghostChips.length, 3);
  await ghostChips[1].click();
  assert.deepEqual(openedCatalogKinds, ["chart"]);

  // Test 2-column masonry card reorder via helper + pointer drag gesture
  const grid = container.querySelector(".genui-whiteboard-grid");
  const initialOrder = grid.children.map((c) => c.dataset.cardId);
  assert.deepEqual(initialOrder, ["todo-progress", "todo-list", "todo-suggestions"]);
  reorderWhiteboardCards(grid, "todo-list", "todo-progress", "lns_todo_1");
  assert.deepEqual(
    grid.children.map((c) => c.dataset.cardId),
    ["todo-list", "todo-progress", "todo-suggestions"]
  );

  // Pointer drag-to-reorder gesture on `.genui-drag-handle`
  const firstCard = grid.children[0];
  const secondCard = grid.children[1];
  const dragHandle = firstCard.querySelector(".genui-drag-handle");
  doc.pointHitEl = secondCard;
  dragHandle.dispatchEvent({ type: "pointerdown", clientX: 10, clientY: 10 });
  assert.ok(firstCard.classList.contains("genui-card--dragging"));
  // Dispatch pointermove & pointerup on win via temporary trigger
  cleanTodo();

  // Re-render `lns_todo_1` and verify saved card order persisted across re-renders
  const cleanTodoReload = renderLensSurface({
    container,
    bubble,
    snapshot,
    rpc,
    lens: {
      lens_id: "lns_todo_1",
      title: "Azioni Davide",
      spec: { kind: "catalog", catalog_kind: "todo", props: {} },
    },
    doc,
    win,
  });
  const gridReloaded = container.querySelector(".genui-whiteboard-grid");
  assert.deepEqual(
    gridReloaded.children.map((c) => c.dataset.cardId),
    ["todo-list", "todo-progress", "todo-suggestions"]
  );
  cleanTodoReload();

  // 2. `emails` lens
  renderLensSurface({
    container,
    bubble,
    rpc,
    onOpenCatalogLens: (k) => openedCatalogKinds.push(k),
    lens: {
      lens_id: "lns_emails_1",
      title: "Inbox Davide",
      spec: { kind: "catalog", catalog_kind: "emails", props: { unread_count: 2 } },
    },
    doc,
    win,
  });
  assert.ok(container.textContent.includes("Teams"));
  assert.ok(container.textContent.includes("Invia ora"));
  await container.querySelector('[data-action="send-draft"]').click();
  assert.ok(rpcCalls.some((c) => c.method === "minosd.bubble.send"));
  await container.querySelector('[data-action="open-pdf"]').click();
  await container.querySelector('[data-action="show-chart"]').click();
  assert.ok(openedCatalogKinds.includes("pdf"));
  assert.ok(openedCatalogKinds.includes("chart"));

  // 3. `chart` lens
  renderLensSurface({
    container,
    bubble,
    rpc,
    lens: {
      lens_id: "lns_chart_1",
      title: "QueryEngine SLA",
      spec: {
        kind: "catalog",
        catalog_kind: "chart",
        props: {
          unit: "ms",
          labels: ["W1", "W2", "W3"],
          series: [
            { name: "Target SLA", values: [25, 22, 20] },
            { name: "Measured p95", values: [21, 17, 14] },
          ],
        },
      },
    },
    doc,
    win,
  });
  assert.ok(container.querySelector(".genui-chart-svg"));
  const circles = container.querySelectorAll("circle");
  assert.ok(circles.length >= 6);
  circles[circles.length - 1].dispatchEvent({ type: "mouseenter" });
  assert.ok(
    container.querySelector('[data-role="chart-tooltip"]').textContent.includes("Measured p95")
  );
  await container.querySelector('[data-action="attach-chart"]').click();
  assert.ok(rpcCalls.some((c) => c.method === "minosd.lens.update_context"));

  // 4. `pdf` lens (all 4 live quick-edit toggles)
  renderLensSurface({
    container,
    bubble,
    rpc,
    lens: {
      lens_id: "lns_pdf_1",
      title: "Workspace-Q1.pdf",
      spec: { kind: "catalog", catalog_kind: "pdf", props: { pages: 12, active_page: 3 } },
    },
    doc,
    win,
  });
  assert.ok(container.querySelector('[data-role="pdf-sheet"]'));
  for (const toggleKey of [
    "highlightCritical",
    "compressForEmail",
    "removeBlankPage",
    "quickSignature",
  ]) {
    const btn = container.querySelector(`[data-pdf-toggle="${toggleKey}"]`);
    assert.ok(btn, `Expected PDF toggle ${toggleKey}`);
    await btn.click();
    assert.equal(btn.getAttribute("aria-pressed"), "true");
  }
  assert.ok(container.querySelector(".genui-pdf-line--critical"));
  assert.ok(container.querySelector('[data-role="pdf-signature"]'));
  assert.ok(container.textContent.includes("Pag. 3/11"));
  assert.ok(container.textContent.includes("420 KB"));

  // 5. `diff` lens
  renderLensSurface({
    container,
    bubble,
    rpc,
    lens: {
      lens_id: "lns_diff_1",
      title: "Patch Review",
      spec: { kind: "catalog", catalog_kind: "diff", props: { file: "src/app.js" } },
    },
    doc,
    win,
  });
  assert.ok(container.querySelector('[data-diff-mode="unified"]'));
  await container.querySelector('[data-action="toggle-diff-mode"]').click();
  assert.ok(container.querySelector('[data-diff-mode="split"]'));

  // 6. `terminal` and `trace` delegation to `ctx.hoodLatch`
  const delegated = [];
  initGenUi({
    doc,
    win,
    hoodLatch: {
      renderTerminalLens: () => {
        delegated.push("terminal");
        return () => delegated.push("terminal:cleanup");
      },
      renderTraceLens: () => {
        delegated.push("trace");
        return () => delegated.push("trace:cleanup");
      },
    },
  });
  const termClean = renderLensSurface({
    container,
    bubble,
    lens: { lens_id: "l_term", spec: { kind: "catalog", catalog_kind: "terminal" } },
    doc,
    win,
  });
  termClean();
  const traceClean = renderLensSurface({
    container,
    bubble,
    lens: { lens_id: "l_trace", spec: { kind: "catalog", catalog_kind: "trace" } },
    doc,
    win,
  });
  traceClean();
  assert.deepEqual(delegated, ["terminal", "terminal:cleanup", "trace", "trace:cleanup"]);
});

test("OS-Trusted ApprovalGate renders severity, arguments, countdown, and resolves AllowOnce / AllowForLease / Deny", async () => {
  const { doc } = createTestDom();
  const container = doc.createElement("div");
  const resolvedCalls = [];

  const rpc = async (method, params) => {
    resolvedCalls.push({ method, params });
    return { status: "approved" };
  };

  const nowBase = 1_800_000_000_000;
  const makeApproval = (id) => ({
    approval_id: id,
    bubble_id: "email-davide",
    title: "Send outbound email to Davide",
    summary: "Outbound message via pim.mail.send requires explicit approval",
    severity: "critical",
    status: "pending",
    tool_name: "pim.mail.send",
    arguments_preview: { to: "alex@example.com", subject: "SLA Q1" },
    confirm_token: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
    expires_at_ms: nowBase + 42_000,
  });

  // Test Allow Once
  let stop = renderApprovalBanner({
    container,
    approvals: [makeApproval("apr_1")],
    bubbleId: "email-davide",
    rpc,
    doc,
    nowFn: () => nowBase,
  });

  const card1 = container.querySelector(".genui-approval-card");
  assert.ok(card1);
  assert.equal(card1.dataset.minosTrustSurface, "os-approval-gate");
  assert.equal(card1.dataset.severity, "critical");
  assert.equal(card1.querySelector('[data-role="tool-name"]').textContent, "pim.mail.send");
  assert.equal(card1.querySelector('[data-role="approval-countdown"]').textContent, "Scade tra 42s");
  assert.ok(card1.querySelector('[data-role="arguments-preview"]').textContent.includes("alex@example.com"));

  await card1.querySelector('[data-decision="allow_once"]').click();
  stop();

  // Test Allow for Session Lease
  stop = renderApprovalBanner({
    container,
    approvals: [makeApproval("apr_2")],
    bubbleId: "email-davide",
    rpc,
    doc,
    nowFn: () => nowBase,
  });
  await container.querySelector('[data-decision="allow_for_lease"]').click();
  stop();

  // Test Deny
  stop = renderApprovalBanner({
    container,
    approvals: [makeApproval("apr_3")],
    bubbleId: "email-davide",
    rpc,
    doc,
    nowFn: () => nowBase,
  });
  await container.querySelector('[data-decision="deny"]').click();
  stop();

  assert.deepEqual(resolvedCalls, [
    {
      method: "minosd.approval.resolve",
      params: {
        approval_id: "apr_1",
        confirm_token: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
        decision: "allow_once",
      },
    },
    {
      method: "minosd.approval.resolve",
      params: {
        approval_id: "apr_2",
        confirm_token: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
        decision: "allow_for_lease",
      },
    },
    {
      method: "minosd.approval.resolve",
      params: {
        approval_id: "apr_3",
        confirm_token: "a1b2c3d4e5f60718293a4b5c6d7e8f90",
        decision: "deny",
      },
    },
  ]);

  // Security check: refusing to mount inside an iframe element
  const rogueIframe = doc.createElement("iframe");
  const innerDiv = doc.createElement("div");
  rogueIframe.appendChild(innerDiv);
  assert.throws(() =>
    renderApprovalBanner({
      container: innerDiv,
      approvals: [makeApproval("apr_spoof")],
      rpc,
      doc,
    })
  );
});
