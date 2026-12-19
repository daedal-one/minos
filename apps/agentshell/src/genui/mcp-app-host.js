/**
 * MinOS AgentShell — SEP-1865 (`@modelcontextprotocol/ext-apps`) MCP App Host Bridge
 *
 * Implements origin-isolated `<view_uuid>.views.localhost:<port>/frame` iframe mounting,
 * strict `event.source` + `event.origin` verification (`PostMessageTransport`),
 * JSON-RPC 2.0 `AppBridge` lifecycle, `AbortController`-scoped tool forwarding,
 * safe external link opening, live `UiProfile` -> SEP-1865 CSS token synchronization,
 * and `ui/resource-teardown` cleanup.
 */

export const SEP1865_PROTOCOL_VERSION = "2025-03-26";
export const HOST_INFO = Object.freeze({
  name: "MinOS AgentShell",
  version: "0.1.0",
});

export const IFRAME_SANDBOX_POLICY = "allow-scripts allow-same-origin allow-forms";
export const MIN_IFRAME_HEIGHT_PX = 150;
export const MAX_IFRAME_HEIGHT_PX = 900;
export const DEFAULT_IFRAME_HEIGHT_PX = 360;

const VIEW_UUID_PATTERN = /^[a-zA-Z0-9_-]+$/;
const HEX_COLOR_PATTERN = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;

const DEFAULT_DARK_PALETTE = Object.freeze({
  bg_void: "#0B0E14",
  surface_glass: "#151B26",
  text_primary: "#F3F5F8",
  text_secondary: "#9BA7B8",
  accent_primary: "#38BDF8",
  accent_secondary: "#A78BFA",
});

const DEFAULT_LIGHT_PALETTE = Object.freeze({
  bg_void: "#F6F4EF",
  surface_glass: "#ECE8DF",
  text_primary: "#18181B",
  text_secondary: "#3F3F46",
  accent_primary: "#1D4ED8",
  accent_secondary: "#0F766E",
});

const FONT_PRESET_MAP = Object.freeze({
  system: '"Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif',
  geometric: '"Space Grotesk", "Plus Jakarta Sans", system-ui, sans-serif',
  editorial: '"Instrument Serif", "Newsreader", Georgia, serif',
  mono: '"JetBrains Mono", "SF Mono", "Fira Code", ui-monospace, monospace',
});

function sanitizeColor(candidate, fallback) {
  if (typeof candidate === "string") {
    const trimmed = candidate.trim();
    if (HEX_COLOR_PATTERN.test(trimmed)) {
      return trimmed;
    }
  }
  return fallback;
}

function hexToRgba(hex, alpha = 0.34) {
  if (typeof hex !== "string" || !HEX_COLOR_PATTERN.test(hex.trim())) {
    return `rgba(56, 189, 248, ${alpha})`;
  }
  let raw = hex.trim().slice(1);
  if (raw.length === 3) {
    raw = raw
      .split("")
      .map((ch) => ch + ch)
      .join("");
  }
  const r = Number.parseInt(raw.slice(0, 2), 16);
  const g = Number.parseInt(raw.slice(2, 4), 16);
  const b = Number.parseInt(raw.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

/**
 * Resolve the origin-isolated SEP-1865 guest iframe URL and expected `postMessage` origin.
 *
 * @param {string} viewUuid
 * @param {Location | { protocol?: string, port?: string | number } | null} [loc]
 */
export function buildGuestFrameUrl(viewUuid, loc = globalThis.location) {
  const rawUuid = typeof viewUuid === "string" ? viewUuid.trim() : "";
  if (!rawUuid || !VIEW_UUID_PATTERN.test(rawUuid)) {
    throw new Error(`Invalid MCP App view_uuid '${String(viewUuid)}'`);
  }
  const normalizedUuid = rawUuid.toLowerCase();
  const rawPort = loc && loc.port !== undefined && loc.port !== null ? String(loc.port).trim() : "";
  const port = rawPort && /^\d+$/.test(rawPort) ? rawPort : "4319";
  const expectedOrigin = `http://${normalizedUuid}.views.localhost:${port}`;
  const isFileProtocol = Boolean(loc && loc.protocol === "file:");
  const url = isFileProtocol ? `/mcp-app/${normalizedUuid}` : `${expectedOrigin}/frame`;

  return {
    url,
    expectedOrigin,
    port,
    viewUuid: normalizedUuid,
    isFileFallback: isFileProtocol,
  };
}

/**
 * Map MinOS `UiProfile` + optional `bubbleAccentHex` to standard SEP-1865 `hostContext`
 * including standard CSS variables (`--color-background-primary`, etc.).
 *
 * @param {object | null | undefined} uiProfile
 * @param {string | null | undefined} [bubbleAccentHex]
 */
export function buildHostContext(uiProfile, bubbleAccentHex) {
  const styles = uiProfile && typeof uiProfile === "object" ? uiProfile.styles || {} : {};
  const theme = styles.theme_mode === "light" ? "light" : "dark";
  const defaults = theme === "light" ? DEFAULT_LIGHT_PALETTE : DEFAULT_DARK_PALETTE;
  const palette = styles.palette && typeof styles.palette === "object" ? styles.palette : {};

  const bgPrimary = sanitizeColor(palette.bg_void, defaults.bg_void);
  const bgSecondary = sanitizeColor(palette.surface_glass, defaults.surface_glass);
  const textPrimary = sanitizeColor(palette.text_primary, defaults.text_primary);
  const textSecondary = sanitizeColor(palette.text_secondary, defaults.text_secondary);
  const accentPrimary = sanitizeColor(palette.accent_primary, defaults.accent_primary);
  const ringPrimary = sanitizeColor(bubbleAccentHex, accentPrimary);
  const borderPrimary = hexToRgba(ringPrimary, theme === "light" ? 0.28 : 0.36);

  const fontPreset = String(styles?.typography?.font_preset || "system").toLowerCase();
  const fontSans = FONT_PRESET_MAP[fontPreset] || FONT_PRESET_MAP.system;

  return {
    theme,
    platform: "web",
    displayMode: "inline",
    styles: {
      variables: {
        "--color-background-primary": bgPrimary,
        "--color-background-secondary": bgSecondary,
        "--color-text-primary": textPrimary,
        "--color-text-secondary": textSecondary,
        "--color-border-primary": borderPrimary,
        "--color-ring-primary": ringPrimary,
        "--font-sans": fontSans,
      },
    },
  };
}

/**
 * Validate an external link requested via SEP-1865 `ui/open-link`.
 * Strictly permits `http:` and `https:` only, rejecting `javascript:`, `data:`, `file:`, etc.
 *
 * @param {unknown} rawUrl
 * @returns {{ ok: true, url: string } | { ok: false, error: string }}
 */
export function validateExternalLinkUrl(rawUrl) {
  if (typeof rawUrl !== "string" || !rawUrl.trim()) {
    return { ok: false, error: "URL must be a non-empty string" };
  }
  let parsed;
  try {
    parsed = new URL(rawUrl.trim());
  } catch {
    return { ok: false, error: "Malformed URL" };
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return {
      ok: false,
      error: `Blocked unsafe URL protocol '${parsed.protocol}'; only http: and https: are allowed`,
    };
  }
  return { ok: true, url: parsed.href };
}

/**
 * Origin- and window-verified `postMessage` JSON-RPC 2.0 transport for SEP-1865 guest frames.
 */
export class PostMessageTransport {
  /**
   * @param {{
   *   iframe: HTMLIFrameElement,
   *   expectedOrigin: string,
   *   win?: Window,
   *   onMessage?: (msg: object, event: MessageEvent) => void,
   *   onRejectedMessage?: (detail: { reason: string, origin: string, expectedOrigin: string }) => void,
   * }} options
   */
  constructor({ iframe, expectedOrigin, win, onMessage, onRejectedMessage }) {
    this.iframe = iframe;
    this.expectedOrigin = expectedOrigin;
    this.win = win || globalThis.window || globalThis;
    this.onMessage = onMessage || null;
    this.onRejectedMessage = onRejectedMessage || null;
    this.rejectedCount = 0;
    this._started = false;
    this._closed = false;
    this._handleWindowMessage = this._handleWindowMessage.bind(this);
  }

  start() {
    if (this._started || this._closed) return;
    this._started = true;
    if (this.win && typeof this.win.addEventListener === "function") {
      this.win.addEventListener("message", this._handleWindowMessage);
    }
  }

  _handleWindowMessage(event) {
    if (this._closed || !this.iframe) return;
    const guestWin = this.iframe.contentWindow;
    if (!guestWin || event.source !== guestWin) {
      if (event && event.data && typeof event.data === "object" && event.data.jsonrpc === "2.0") {
        this.rejectedCount += 1;
        if (typeof this.onRejectedMessage === "function") {
          this.onRejectedMessage({
            reason: "source_mismatch",
            origin: String(event.origin || ""),
            expectedOrigin: this.expectedOrigin,
          });
        }
      }
      return;
    }

    if (event.origin !== this.expectedOrigin) {
      this.rejectedCount += 1;
      if (typeof this.onRejectedMessage === "function") {
        this.onRejectedMessage({
          reason: "origin_mismatch",
          origin: String(event.origin || ""),
          expectedOrigin: this.expectedOrigin,
        });
      }
      return;
    }

    const payload = event.data;
    if (!payload || typeof payload !== "object" || payload.jsonrpc !== "2.0") {
      return;
    }

    if (typeof this.onMessage === "function") {
      this.onMessage(payload, event);
    }
  }

  /**
   * Send a JSON-RPC 2.0 response, request, or notification strictly to `expectedOrigin`.
   * @param {object} message
   * @returns {boolean}
   */
  send(message) {
    if (this._closed || !this.iframe || !this.iframe.contentWindow) {
      return false;
    }
    const guestWin = this.iframe.contentWindow;
    if (typeof guestWin.postMessage !== "function") {
      return false;
    }
    guestWin.postMessage(message, this.expectedOrigin);
    return true;
  }

  close() {
    if (this._closed) return;
    this._closed = true;
    if (this._started && this.win && typeof this.win.removeEventListener === "function") {
      this.win.removeEventListener("message", this._handleWindowMessage);
    }
  }
}

function extractMessageText(params) {
  if (!params) return "";
  if (typeof params === "string") return params.trim();
  if (typeof params.text === "string" && params.text.trim()) return params.text.trim();
  if (typeof params.prompt === "string" && params.prompt.trim()) return params.prompt.trim();

  const content = params.content;
  if (typeof content === "string") return content.trim();
  if (Array.isArray(content)) {
    const parts = [];
    for (const item of content) {
      if (typeof item === "string" && item.trim()) {
        parts.push(item.trim());
      } else if (item && typeof item === "object" && typeof item.text === "string" && item.text.trim()) {
        parts.push(item.text.trim());
      }
    }
    return parts.join("\n").trim();
  }
  if (content && typeof content === "object" && typeof content.text === "string") {
    return content.text.trim();
  }
  return "";
}

function summarizeContextPills(context) {
  if (!context || typeof context !== "object") return [];
  const pills = [];

  if (context.structuredContent && typeof context.structuredContent === "object") {
    for (const [key, val] of Object.entries(context.structuredContent)) {
      const formatted =
        val === null || val === undefined
          ? "null"
          : typeof val === "object"
            ? JSON.stringify(val)
            : String(val);
      pills.push(`${key}: ${formatted.slice(0, 36)}`);
      if (pills.length >= 4) return pills;
    }
  }

  if (Array.isArray(context.content)) {
    for (const item of context.content) {
      if (item && typeof item.text === "string" && item.text.trim()) {
        pills.push(item.text.trim().slice(0, 42));
      }
      if (pills.length >= 4) return pills;
    }
  }

  if (pills.length === 0) {
    for (const [key, val] of Object.entries(context)) {
      if (key === "content" || key === "structuredContent") continue;
      const formatted =
        typeof val === "object" && val !== null ? JSON.stringify(val) : String(val ?? "");
      pills.push(`${key}: ${formatted.slice(0, 36)}`);
      if (pills.length >= 4) break;
    }
  }

  return pills;
}

function normalizeMcpToolResult(rawResult) {
  if (rawResult && typeof rawResult === "object" && Array.isArray(rawResult.content)) {
    return rawResult;
  }
  const text =
    typeof rawResult === "string"
      ? rawResult
      : JSON.stringify(rawResult !== undefined ? rawResult : {});
  return {
    content: [{ type: "text", text }],
    structuredContent:
      rawResult && typeof rawResult === "object" && !Array.isArray(rawResult) ? rawResult : {},
  };
}

function isMethodNotFoundError(err) {
  if (!err) return false;
  if (err.code === -32601) return true;
  const msg = String(err.message || err).toLowerCase();
  return msg.includes("unknown minosd rpc method") || msg.includes("method not found");
}

/**
 * SEP-1865 Host `AppBridge` managing a single sandboxed MCP App `<iframe>` lifecycle.
 */
export class AppBridge {
  /**
   * @param {{
   *   container?: HTMLElement | null,
   *   bubble?: object | null,
   *   lens?: object | null,
   *   spec: object,
   *   rpc?: (method: string, params?: object, opts?: { signal?: AbortSignal }) => Promise<any>,
   *   uiProfile?: object | null,
   *   bubbleAccentHex?: string | null,
   *   doc?: Document,
   *   win?: Window,
   *   location?: Location | { protocol?: string, port?: string | number },
   *   autoInitFallbackMs?: number,
   *   onSecurityEvent?: (detail: object) => void,
   * }} options
   */
  constructor(options) {
    const {
      container = null,
      bubble = null,
      lens = null,
      spec,
      rpc = null,
      uiProfile = null,
      bubbleAccentHex = null,
      doc = globalThis.document,
      win = globalThis.window || globalThis,
      location = win?.location || globalThis.location,
      autoInitFallbackMs = 25,
      onSecurityEvent = null,
    } = options || {};

    if (!spec || typeof spec !== "object" || !spec.view_uuid) {
      throw new Error("AppBridge requires an mcp_app spec with a valid view_uuid");
    }
    if (!doc || typeof doc.createElement !== "function") {
      throw new Error("AppBridge requires a DOM Document implementation");
    }

    this.container = container;
    this.bubble = bubble;
    this.bubbleId = bubble?.bubble_id || lens?.bubble_id || null;
    this.lens = lens;
    this.lensId = lens?.lens_id || null;
    this.spec = spec;
    this.rpc = rpc;
    this.uiProfile = uiProfile;
    this.bubbleAccentHex = bubbleAccentHex;
    this.doc = doc;
    this.win = win;
    this.location = location;
    this.autoInitFallbackMs = autoInitFallbackMs;
    this.onSecurityEvent = onSecurityEvent;

    this._abortController = new AbortController();
    this._initialized = false;
    this._initialPayloadsDelivered = false;
    this._initFallbackTimer = null;
    this._destroyed = false;
    this._teardownSeq = 1;
    this.attachedContext = bubble?.ui_model_context || null;

    const frameTarget = buildGuestFrameUrl(spec.view_uuid, this.location);
    this.frameUrl = frameTarget.url;
    this.expectedOrigin = frameTarget.expectedOrigin;
    this.viewUuid = frameTarget.viewUuid;
    this.port = frameTarget.port;

    this.rootEl = null;
    this.contextPillsEl = null;
    this.iframe = null;
    this.transport = null;

    this._mountDom();
  }

  _mountDom() {
    const doc = this.doc;
    const root = doc.createElement("div");
    root.className = "genui-lens-root genui-mcp-host";
    root.dataset.lensKind = "mcp_app";
    root.dataset.viewUuid = this.viewUuid;

    // Header toolbar with title, origin pill, and attached model-context pills
    const toolbar = doc.createElement("div");
    toolbar.className = "genui-lens-toolbar";

    const titleGroup = doc.createElement("div");
    titleGroup.className = "genui-lens-title-group";

    const badge = doc.createElement("span");
    badge.className = "genui-kind-badge";
    badge.textContent = "MCP App · SEP-1865";

    const heading = doc.createElement("h3");
    heading.className = "genui-lens-heading";
    heading.textContent = this.lens?.title || this.spec.bound_tool_name || "MCP App Lens";

    const originPill = doc.createElement("span");
    originPill.className = "genui-mcp-origin-pill";
    originPill.textContent = `${this.viewUuid.slice(0, 8)}.views.localhost:${this.port}`;
    originPill.setAttribute("title", this.expectedOrigin);

    titleGroup.appendChild(badge);
    titleGroup.appendChild(heading);
    titleGroup.appendChild(originPill);

    const pillsContainer = doc.createElement("div");
    pillsContainer.className = "genui-context-pills";
    pillsContainer.dataset.role = "model-context-pills";
    this.contextPillsEl = pillsContainer;
    this._renderContextPills(this.attachedContext);

    toolbar.appendChild(titleGroup);
    toolbar.appendChild(pillsContainer);

    // Sandboxed iframe wrapper
    const frameWrap = doc.createElement("div");
    frameWrap.className =
      this.spec.prefers_border === false
        ? "genui-mcp-frame-wrap"
        : "genui-mcp-frame-wrap genui-mcp-frame-wrap--bordered";

    const iframe = doc.createElement("iframe");
    iframe.className = "genui-mcp-iframe";
    iframe.setAttribute("sandbox", IFRAME_SANDBOX_POLICY);
    iframe.setAttribute("referrerpolicy", "no-referrer");
    iframe.setAttribute(
      "allow",
      "camera 'none'; microphone 'none'; geolocation 'none'; payment 'none'; usb 'none'"
    );
    iframe.setAttribute("title", this.lens?.title || `MCP App ${this.viewUuid}`);
    iframe.style.height = `${DEFAULT_IFRAME_HEIGHT_PX}px`;

    this.iframe = iframe;
    this.transport = new PostMessageTransport({
      iframe,
      expectedOrigin: this.expectedOrigin,
      win: this.win,
      onMessage: (msg) => {
        void this._handleGuestJsonRpc(msg);
      },
      onRejectedMessage: (detail) => {
        if (typeof this.onSecurityEvent === "function") {
          this.onSecurityEvent(detail);
        }
      },
    });
    this.transport.start();

    // Assign `src` after transport listener is bound so even instant synchronous frames are caught
    iframe.setAttribute("src", this.frameUrl);

    frameWrap.appendChild(iframe);
    root.appendChild(toolbar);
    root.appendChild(frameWrap);
    this.rootEl = root;

    if (this.container) {
      this.container.replaceChildren(root);
    }
  }

  _renderContextPills(context) {
    if (!this.contextPillsEl) return;
    const pills = summarizeContextPills(context);
    const nodes = [];
    for (const label of pills) {
      const chip = this.doc.createElement("span");
      chip.className = "genui-context-pill";
      chip.textContent = `◈ ${label}`;
      nodes.push(chip);
    }
    this.contextPillsEl.replaceChildren(...nodes);
  }

  getHostContext() {
    return buildHostContext(this.uiProfile, this.bubbleAccentHex);
  }

  /**
   * Push live theme & typography updates (`ui/notifications/host-context-changed`)
   * to the mounted SEP-1865 MCP App iframe.
   *
   * @param {object} uiProfile
   * @param {string | null} [bubbleAccentHex]
   */
  updateHostContext(uiProfile, bubbleAccentHex) {
    if (uiProfile !== undefined) {
      this.uiProfile = uiProfile;
    }
    if (bubbleAccentHex !== undefined) {
      this.bubbleAccentHex = bubbleAccentHex;
    }
    const hostContext = this.getHostContext();
    if (!this._destroyed && this.transport) {
      this.transport.send({
        jsonrpc: "2.0",
        method: "ui/notifications/host-context-changed",
        params: hostContext,
      });
    }
    return hostContext;
  }

  _clearInitFallbackTimer() {
    if (this._initFallbackTimer !== null) {
      clearTimeout(this._initFallbackTimer);
      this._initFallbackTimer = null;
    }
  }

  _deliverInitialToolPayloads() {
    if (this._destroyed || this._initialPayloadsDelivered || !this.transport) {
      return;
    }
    this._clearInitFallbackTimer();
    this._initialPayloadsDelivered = true;

    const toolInputArgs =
      this.spec.tool_input && typeof this.spec.tool_input === "object" ? this.spec.tool_input : {};
    const toolResult = this.spec.tool_result || {
      content: [],
      structuredContent: {},
    };

    this.transport.send({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-input",
      params: {
        arguments: toolInputArgs,
      },
    });

    this.transport.send({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-result",
      params: toolResult,
    });
  }

  _replyResult(id, result) {
    if (id === undefined || id === null || this._destroyed || !this.transport) return;
    this.transport.send({
      jsonrpc: "2.0",
      id,
      result,
    });
  }

  _replyError(id, code, message, data) {
    if (id === undefined || id === null || this._destroyed || !this.transport) return;
    const error = { code, message };
    if (data !== undefined) {
      error.data = data;
    }
    this.transport.send({
      jsonrpc: "2.0",
      id,
      error,
    });
  }

  async _handleGuestJsonRpc(msg) {
    if (this._destroyed || !msg || typeof msg.method !== "string") {
      return;
    }

    const { id, method } = msg;
    const params = msg.params && typeof msg.params === "object" ? msg.params : {};

    switch (method) {
      case "ui/initialize": {
        this._initialized = true;
        const capabilities = {
          openLinks: {},
          serverTools: {},
          message: {},
          updateModelContext: {},
        };
        this._replyResult(id, {
          protocolVersion: SEP1865_PROTOCOL_VERSION,
          hostInfo: { ...HOST_INFO },
          capabilities,
          hostCapabilities: capabilities,
          hostContext: this.getHostContext(),
        });

        // Deliver initial payloads upon `ui/notifications/initialized` or fallback timeout
        if (!this._initialPayloadsDelivered && this.autoInitFallbackMs >= 0) {
          this._clearInitFallbackTimer();
          this._initFallbackTimer = setTimeout(() => {
            this._deliverInitialToolPayloads();
          }, this.autoInitFallbackMs);
          this._initFallbackTimer?.unref?.();
        }
        return;
      }

      case "ui/notifications/initialized": {
        this._deliverInitialToolPayloads();
        return;
      }

      case "ui/notifications/size-changed": {
        const rawHeight = Number(params.height);
        if (Number.isFinite(rawHeight) && this.iframe) {
          const clamped = Math.max(
            MIN_IFRAME_HEIGHT_PX,
            Math.min(MAX_IFRAME_HEIGHT_PX, Math.round(rawHeight))
          );
          this.iframe.style.height = `${clamped}px`;
          this._replyResult(id, { height: clamped });
        } else {
          this._replyError(id, -32602, "size-changed requires a finite numeric 'height'");
        }
        return;
      }

      case "ui/open-link": {
        const check = validateExternalLinkUrl(params.url);
        if (!check.ok) {
          if (typeof this.onSecurityEvent === "function") {
            this.onSecurityEvent({
              reason: "blocked_open_link",
              url: String(params.url || ""),
              error: check.error,
            });
          }
          this._replyError(id, -32602, check.error);
          return;
        }
        if (this.win && typeof this.win.open === "function") {
          const opened = this.win.open(check.url, "_blank", "noopener,noreferrer");
          if (opened && typeof opened === "object") {
            try {
              opened.opener = null;
            } catch {
              // ignore read-only opener in strict environments
            }
          }
        }
        this._replyResult(id, {});
        return;
      }

      case "ui/message": {
        const text = extractMessageText(params);
        if (!text) {
          this._replyError(id, -32602, "ui/message requires non-empty text content");
          return;
        }
        if (typeof this.rpc !== "function" || !this.bubbleId) {
          this._replyError(id, -32603, "minosd RPC or owning bubble_id unavailable");
          return;
        }
        try {
          const signal = this._abortController.signal;
          const res = await this.rpc(
            "minosd.bubble.send",
            {
              bubble_id: this.bubbleId,
              prompt: text,
            },
            { signal }
          );
          if (signal.aborted || this._destroyed) return;
          this._replyResult(id, { isError: false, turn: res || {} });
        } catch (err) {
          if (this._abortController.signal.aborted || this._destroyed) return;
          this._replyError(id, err?.code || -32000, err?.message || String(err));
        }
        return;
      }

      case "ui/update-model-context": {
        this.attachedContext = params;
        this._renderContextPills(params);
        if (typeof this.rpc === "function" && this.bubbleId) {
          try {
            const signal = this._abortController.signal;
            await this.rpc(
              "minosd.lens.update_context",
              {
                bubble_id: this.bubbleId,
                context: params,
              },
              { signal }
            );
            if (signal.aborted || this._destroyed) return;
          } catch (err) {
            if (this._abortController.signal.aborted || this._destroyed) return;
            this._replyError(id, err?.code || -32000, err?.message || String(err));
            return;
          }
        }
        this._replyResult(id, {});
        return;
      }

      case "tools/call": {
        await this._handleToolsCall(id, params);
        return;
      }

      case "ping": {
        this._replyResult(id, {});
        return;
      }

      default: {
        this._replyError(id, -32601, `Unsupported SEP-1865 host method '${method}'`);
      }
    }
  }

  async _handleToolsCall(id, params) {
    const toolName = typeof params.name === "string" ? params.name.trim() : "";
    if (!toolName) {
      this._replyError(id, -32602, "tools/call missing required string 'name'");
      return;
    }

    // Never permit guest iframes to invoke privileged host-only trust mutations
    if (
      toolName === "minosd.approval.resolve" ||
      toolName === "minos.approval.resolve" ||
      toolName === "minosd.ui.reset" ||
      toolName === "minos.reset_ui"
    ) {
      this._replyError(id, -32004, `Privileged host method '${toolName}' is forbidden to MCP Apps`);
      return;
    }

    if (typeof this.rpc !== "function") {
      this._replyError(id, -32603, "minosd RPC transport unavailable");
      return;
    }

    const toolArgs =
      params.arguments && typeof params.arguments === "object" ? params.arguments : {};
    const callAbort = new AbortController();
    const onParentAbort = () => callAbort.abort(this._abortController.signal.reason);
    if (this._abortController.signal.aborted) {
      return;
    }
    this._abortController.signal.addEventListener("abort", onParentAbort, { once: true });

    try {
      const signal = callAbort.signal;
      let rawResult;
      try {
        rawResult = await this.rpc(
          "minosd.mcp.call_tool",
          {
            bubble_id: this.bubbleId,
            lens_id: this.lensId,
            mcp_server: this.spec.mcp_server || "minos-genui",
            name: toolName,
            arguments: toolArgs,
          },
          { signal }
        );
      } catch (rpcErr) {
        if (!isMethodNotFoundError(rpcErr)) {
          throw rpcErr;
        }
        rawResult = await this._fallbackBuiltinMcpTool(toolName, toolArgs, signal);
      }

      if (signal.aborted || this._destroyed) return;
      this._replyResult(id, normalizeMcpToolResult(rawResult));
    } catch (err) {
      if (callAbort.signal.aborted || this._destroyed) return;
      this._replyError(id, err?.code || -32000, err?.message || String(err));
    } finally {
      this._abortController.signal.removeEventListener("abort", onParentAbort);
    }
  }

  async _fallbackBuiltinMcpTool(toolName, toolArgs, signal) {
    const bubbleId = this.bubbleId;
    switch (toolName) {
      case "minos.upsert_task":
      case "minos.task_upsert":
        return this.rpc(
          "minosd.task.upsert",
          {
            task_id: toolArgs.task_id,
            bubble_id: bubbleId,
            title: toolArgs.title,
            notes: toolArgs.notes,
            status: toolArgs.status,
            priority: toolArgs.priority,
          },
          { signal }
        );

      case "minos.toggle_task":
      case "minos.task.toggle":
        return this.rpc(
          "minosd.task.toggle",
          {
            task_id: toolArgs.task_id,
            status: toolArgs.status,
          },
          { signal }
        );

      case "minos.open_catalog_lens":
      case "minos.genui.open_catalog_lens":
        return this.rpc(
          "minosd.lens.open",
          {
            bubble_id: bubbleId,
            title: toolArgs.title,
            target: {
              kind: "catalog",
              catalog_kind: toolArgs.lens || toolArgs.catalog_kind,
              props: toolArgs.props || {},
            },
          },
          { signal }
        );

      case "minos.render_bespoke_lens":
      case "minos.genui.render_app":
        return this.rpc(
          "minosd.lens.open",
          {
            bubble_id: bubbleId,
            title: toolArgs.title || this.lens?.title || "MCP App Lens",
            target: {
              kind: "mcp_app",
              html: toolArgs.html,
              mcp_server: "minos-genui",
              bound_tool_name: "minos.render_bespoke_lens",
              tool_input: toolArgs.structured_content || {},
              tool_result: {
                content: [],
                structuredContent: toolArgs.structured_content || {},
              },
              csp: toolArgs.csp || {},
            },
          },
          { signal }
        );

      case "minos.adapt_ui":
        return this.rpc(
          "minosd.ui.adapt",
          {
            reason: toolArgs.reason || "MCP App UI adaptation",
            patch: toolArgs.patch || {},
          },
          { signal }
        );

      case "minos.request_approval":
        return this.rpc(
          "minosd.approval.request",
          {
            bubble_id: bubbleId,
            title: toolArgs.title,
            summary: toolArgs.summary,
            severity: toolArgs.severity,
            tool_name: toolArgs.tool_name,
            args: toolArgs.args || {},
          },
          { signal }
        );

      case "resources/read":
      case "minos.read_resource":
        return this.rpc(
          "minosd.lens.read_resource",
          {
            uri: toolArgs.uri || this.spec.resource_uri,
          },
          { signal }
        );

      default:
        return this.rpc(
          "minosd.bubble.send",
          {
            bubble_id: bubbleId,
            prompt: `[MCP App Tool ${toolName}] ${JSON.stringify(toolArgs)}`,
          },
          { signal }
        );
    }
  }

  /**
   * Gracefully send `ui/resource-teardown`, abort pending `tools/call` promises,
   * detach window message listeners, and remove the iframe from the DOM.
   */
  destroy() {
    if (this._destroyed) return;
    this._destroyed = true;
    this._clearInitFallbackTimer();
    this._abortController.abort(new Error("MCP App lens unmounted"));

    // Send `ui/resource-teardown` BEFORE detaching transport or removing iframe
    if (this.transport) {
      this.transport.send({
        jsonrpc: "2.0",
        id: `teardown-${this._teardownSeq++}`,
        method: "ui/resource-teardown",
        params: {
          reason: "lens_unmounted",
          view_uuid: this.viewUuid,
        },
      });
      this.transport.close();
    }

    if (this.iframe && typeof this.iframe.remove === "function") {
      this.iframe.remove();
    }
    if (this.rootEl && typeof this.rootEl.remove === "function") {
      this.rootEl.remove();
    }
  }
}

/**
 * Convenience helper to mount an SEP-1865 MCP App lens inside `container`.
 */
export function mountMcpAppLens(options) {
  return new AppBridge(options);
}
