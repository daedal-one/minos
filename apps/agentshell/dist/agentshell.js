(() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __esm = (fn, res, err) => function __init() {
    if (err) throw err[0];
    try {
      return fn && (res = (0, fn[__getOwnPropNames(fn)[0]])(fn = 0)), res;
    } catch (e) {
      throw err = [e], e;
    }
  };
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };

  // minos/apps/agentshell/src/genui/mcp-app-host.js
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
      raw = raw.split("").map((ch) => ch + ch).join("");
    }
    const r = Number.parseInt(raw.slice(0, 2), 16);
    const g = Number.parseInt(raw.slice(2, 4), 16);
    const b = Number.parseInt(raw.slice(4, 6), 16);
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  function buildGuestFrameUrl(viewUuid, loc = globalThis.location) {
    const rawUuid = typeof viewUuid === "string" ? viewUuid.trim() : "";
    if (!rawUuid || !VIEW_UUID_PATTERN.test(rawUuid)) {
      throw new Error(`Invalid MCP App view_uuid '${String(viewUuid)}'`);
    }
    const normalizedUuid = rawUuid.toLowerCase();
    const rawPort = loc && loc.port !== void 0 && loc.port !== null ? String(loc.port).trim() : "";
    const port = rawPort && /^\d+$/.test(rawPort) ? rawPort : "4319";
    const expectedOrigin = `http://${normalizedUuid}.views.localhost:${port}`;
    const isFileProtocol = Boolean(loc && loc.protocol === "file:");
    const url = isFileProtocol ? `/mcp-app/${normalizedUuid}` : `${expectedOrigin}/frame`;
    return {
      url,
      expectedOrigin,
      port,
      viewUuid: normalizedUuid,
      isFileFallback: isFileProtocol
    };
  }
  function buildHostContext(uiProfile, bubbleAccentHex) {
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
          "--font-sans": fontSans
        }
      }
    };
  }
  function validateExternalLinkUrl(rawUrl) {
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
        error: `Blocked unsafe URL protocol '${parsed.protocol}'; only http: and https: are allowed`
      };
    }
    return { ok: true, url: parsed.href };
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
        const formatted = val === null || val === void 0 ? "null" : typeof val === "object" ? JSON.stringify(val) : String(val);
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
        const formatted = typeof val === "object" && val !== null ? JSON.stringify(val) : String(val ?? "");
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
    const text = typeof rawResult === "string" ? rawResult : JSON.stringify(rawResult !== void 0 ? rawResult : {});
    return {
      content: [{ type: "text", text }],
      structuredContent: rawResult && typeof rawResult === "object" && !Array.isArray(rawResult) ? rawResult : {}
    };
  }
  function isMethodNotFoundError(err) {
    if (!err) return false;
    if (err.code === -32601) return true;
    const msg = String(err.message || err).toLowerCase();
    return msg.includes("unknown minosd rpc method") || msg.includes("method not found");
  }
  function mountMcpAppLens(options) {
    return new AppBridge(options);
  }
  var SEP1865_PROTOCOL_VERSION, HOST_INFO, IFRAME_SANDBOX_POLICY, MIN_IFRAME_HEIGHT_PX, MAX_IFRAME_HEIGHT_PX, DEFAULT_IFRAME_HEIGHT_PX, VIEW_UUID_PATTERN, HEX_COLOR_PATTERN, DEFAULT_DARK_PALETTE, DEFAULT_LIGHT_PALETTE, FONT_PRESET_MAP, PostMessageTransport, AppBridge;
  var init_mcp_app_host = __esm({
    "minos/apps/agentshell/src/genui/mcp-app-host.js"() {
      SEP1865_PROTOCOL_VERSION = "2025-03-26";
      HOST_INFO = Object.freeze({
        name: "MinOS AgentShell",
        version: "0.1.0"
      });
      IFRAME_SANDBOX_POLICY = "allow-scripts allow-same-origin allow-forms";
      MIN_IFRAME_HEIGHT_PX = 150;
      MAX_IFRAME_HEIGHT_PX = 900;
      DEFAULT_IFRAME_HEIGHT_PX = 360;
      VIEW_UUID_PATTERN = /^[a-zA-Z0-9_-]+$/;
      HEX_COLOR_PATTERN = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
      DEFAULT_DARK_PALETTE = Object.freeze({
        bg_void: "#0B0E14",
        surface_glass: "#151B26",
        text_primary: "#F3F5F8",
        text_secondary: "#9BA7B8",
        accent_primary: "#38BDF8",
        accent_secondary: "#A78BFA"
      });
      DEFAULT_LIGHT_PALETTE = Object.freeze({
        bg_void: "#F6F4EF",
        surface_glass: "#ECE8DF",
        text_primary: "#18181B",
        text_secondary: "#3F3F46",
        accent_primary: "#1D4ED8",
        accent_secondary: "#0F766E"
      });
      FONT_PRESET_MAP = Object.freeze({
        system: '"Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif',
        geometric: '"Space Grotesk", "Plus Jakarta Sans", system-ui, sans-serif',
        editorial: '"Instrument Serif", "Newsreader", Georgia, serif',
        mono: '"JetBrains Mono", "SF Mono", "Fira Code", ui-monospace, monospace'
      });
      PostMessageTransport = class {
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
                  expectedOrigin: this.expectedOrigin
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
                expectedOrigin: this.expectedOrigin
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
      };
      AppBridge = class {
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
            onSecurityEvent = null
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
          const toolbar = doc.createElement("div");
          toolbar.className = "genui-lens-toolbar";
          const titleGroup = doc.createElement("div");
          titleGroup.className = "genui-lens-title-group";
          const badge = doc.createElement("span");
          badge.className = "genui-kind-badge";
          badge.textContent = "MCP App \xB7 SEP-1865";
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
          const frameWrap = doc.createElement("div");
          frameWrap.className = this.spec.prefers_border === false ? "genui-mcp-frame-wrap" : "genui-mcp-frame-wrap genui-mcp-frame-wrap--bordered";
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
            }
          });
          this.transport.start();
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
            chip.textContent = `\u25C8 ${label}`;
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
          if (uiProfile !== void 0) {
            this.uiProfile = uiProfile;
          }
          if (bubbleAccentHex !== void 0) {
            this.bubbleAccentHex = bubbleAccentHex;
          }
          const hostContext = this.getHostContext();
          if (!this._destroyed && this.transport) {
            this.transport.send({
              jsonrpc: "2.0",
              method: "ui/notifications/host-context-changed",
              params: hostContext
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
          const toolInputArgs = this.spec.tool_input && typeof this.spec.tool_input === "object" ? this.spec.tool_input : {};
          const toolResult = this.spec.tool_result || {
            content: [],
            structuredContent: {}
          };
          this.transport.send({
            jsonrpc: "2.0",
            method: "ui/notifications/tool-input",
            params: {
              arguments: toolInputArgs
            }
          });
          this.transport.send({
            jsonrpc: "2.0",
            method: "ui/notifications/tool-result",
            params: toolResult
          });
        }
        _replyResult(id, result) {
          if (id === void 0 || id === null || this._destroyed || !this.transport) return;
          this.transport.send({
            jsonrpc: "2.0",
            id,
            result
          });
        }
        _replyError(id, code, message, data) {
          if (id === void 0 || id === null || this._destroyed || !this.transport) return;
          const error = { code, message };
          if (data !== void 0) {
            error.data = data;
          }
          this.transport.send({
            jsonrpc: "2.0",
            id,
            error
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
                updateModelContext: {}
              };
              this._replyResult(id, {
                protocolVersion: SEP1865_PROTOCOL_VERSION,
                hostInfo: { ...HOST_INFO },
                capabilities,
                hostCapabilities: capabilities,
                hostContext: this.getHostContext()
              });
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
                    error: check.error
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
                    prompt: text
                  },
                  { signal }
                );
                if (signal.aborted || this._destroyed) return;
                this._replyResult(id, { isError: false, turn: res || {} });
              } catch (err) {
                if (this._abortController.signal.aborted || this._destroyed) return;
                this._replyError(id, err?.code || -32e3, err?.message || String(err));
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
                      context: params
                    },
                    { signal }
                  );
                  if (signal.aborted || this._destroyed) return;
                } catch (err) {
                  if (this._abortController.signal.aborted || this._destroyed) return;
                  this._replyError(id, err?.code || -32e3, err?.message || String(err));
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
          if (toolName === "minosd.approval.resolve" || toolName === "minos.approval.resolve" || toolName === "minosd.ui.reset" || toolName === "minos.reset_ui") {
            this._replyError(id, -32004, `Privileged host method '${toolName}' is forbidden to MCP Apps`);
            return;
          }
          if (typeof this.rpc !== "function") {
            this._replyError(id, -32603, "minosd RPC transport unavailable");
            return;
          }
          const toolArgs = params.arguments && typeof params.arguments === "object" ? params.arguments : {};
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
                  arguments: toolArgs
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
            this._replyError(id, err?.code || -32e3, err?.message || String(err));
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
                  priority: toolArgs.priority
                },
                { signal }
              );
            case "minos.toggle_task":
            case "minos.task.toggle":
              return this.rpc(
                "minosd.task.toggle",
                {
                  task_id: toolArgs.task_id,
                  status: toolArgs.status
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
                    props: toolArgs.props || {}
                  }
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
                      structuredContent: toolArgs.structured_content || {}
                    },
                    csp: toolArgs.csp || {}
                  }
                },
                { signal }
              );
            case "minos.adapt_ui":
              return this.rpc(
                "minosd.ui.adapt",
                {
                  reason: toolArgs.reason || "MCP App UI adaptation",
                  patch: toolArgs.patch || {}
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
                  args: toolArgs.args || {}
                },
                { signal }
              );
            case "resources/read":
            case "minos.read_resource":
              return this.rpc(
                "minosd.lens.read_resource",
                {
                  uri: toolArgs.uri || this.spec.resource_uri
                },
                { signal }
              );
            default:
              return this.rpc(
                "minosd.bubble.send",
                {
                  bubble_id: bubbleId,
                  prompt: `[MCP App Tool ${toolName}] ${JSON.stringify(toolArgs)}`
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
          if (this.transport) {
            this.transport.send({
              jsonrpc: "2.0",
              id: `teardown-${this._teardownSeq++}`,
              method: "ui/resource-teardown",
              params: {
                reason: "lens_unmounted",
                view_uuid: this.viewUuid
              }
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
      };
    }
  });

  // minos/apps/agentshell/src/genui/catalog-lenses.js
  function el(doc, tag, attrs = null, ...children) {
    const node = doc.createElement(tag);
    applyAttrs(node, attrs, false);
    appendChildren(doc, node, children);
    return node;
  }
  function svg(doc, tag, attrs = null, ...children) {
    const node = typeof doc.createElementNS === "function" ? doc.createElementNS(SVG_NS, tag) : doc.createElement(tag);
    applyAttrs(node, attrs, true);
    appendChildren(doc, node, children);
    return node;
  }
  function applyAttrs(node, attrs, isSvg) {
    if (!attrs) return;
    for (const [key, val] of Object.entries(attrs)) {
      if (val === void 0 || val === null || val === false) continue;
      if (key === "className" || key === "class") {
        if (isSvg) {
          node.setAttribute("class", String(val));
        } else {
          node.className = String(val);
        }
      } else if (key === "dataset" && typeof val === "object") {
        for (const [dk, dv] of Object.entries(val)) {
          if (dv !== void 0 && dv !== null) {
            node.dataset[dk] = String(dv);
          }
        }
      } else if (key === "style" && typeof val === "object") {
        for (const [sk, sv] of Object.entries(val)) {
          if (sv !== void 0 && sv !== null) {
            node.style[sk] = String(sv);
          }
        }
      } else if (key.startsWith("on") && typeof val === "function") {
        const eventName = key.slice(2).toLowerCase();
        node.addEventListener(eventName, val);
      } else if (!isSvg && key in node && (key === "value" || key === "disabled" || key === "placeholder" || key === "type")) {
        node[key] = val;
      } else {
        node.setAttribute(key, val === true ? "" : String(val));
      }
    }
  }
  function appendChildren(doc, parent, children) {
    for (const child of children) {
      if (child === null || child === void 0 || child === false) continue;
      if (Array.isArray(child)) {
        appendChildren(doc, parent, child);
      } else if (typeof child === "string" || typeof child === "number") {
        parent.appendChild(doc.createTextNode(String(child)));
      } else {
        parent.appendChild(child);
      }
    }
  }
  function reorderWhiteboardCards(gridEl, draggedCardId, targetCardId, lensKey) {
    if (!gridEl || !draggedCardId || !targetCardId || draggedCardId === targetCardId) {
      return false;
    }
    const children = Array.from(gridEl.children || []);
    const fromIdx = children.findIndex((c) => c.dataset?.cardId === draggedCardId);
    const toIdx = children.findIndex((c) => c.dataset?.cardId === targetCardId);
    if (fromIdx < 0 || toIdx < 0 || fromIdx === toIdx) {
      return false;
    }
    const draggedNode = children[fromIdx];
    const targetNode = children[toIdx];
    if (fromIdx < toIdx) {
      const nextSibling = targetNode.nextSibling || null;
      gridEl.insertBefore(draggedNode, nextSibling);
    } else {
      gridEl.insertBefore(draggedNode, targetNode);
    }
    if (lensKey) {
      const updatedIds = Array.from(gridEl.children || []).map((c) => c.dataset?.cardId).filter(Boolean);
      cardOrderRegistry.set(lensKey, updatedIds);
    }
    return true;
  }
  function applySavedCardOrder(cards, lensKey) {
    const saved = lensKey ? cardOrderRegistry.get(lensKey) : null;
    if (!Array.isArray(saved) || saved.length === 0) {
      return cards;
    }
    const rank = new Map(saved.map((id, idx) => [id, idx]));
    return [...cards].sort((a, b) => {
      const ra = rank.has(a.id) ? rank.get(a.id) : 999;
      const rb = rank.has(b.id) ? rank.get(b.id) : 999;
      return ra - rb;
    });
  }
  function bindPointerDragReorder(doc, win, gridEl, lensKey) {
    let activeDrag = null;
    const clearDropHighlights = () => {
      for (const child of Array.from(gridEl.children || [])) {
        child.classList?.remove("genui-card--drop-target");
      }
    };
    const findCardAtPoint = (clientX, clientY, excludeCard) => {
      if (typeof doc.elementFromPoint === "function" && Number.isFinite(clientX) && Number.isFinite(clientY)) {
        const hit = doc.elementFromPoint(clientX, clientY);
        const card = hit?.closest?.(".genui-card");
        if (card && card !== excludeCard && card.parentNode === gridEl) {
          return card;
        }
      }
      for (const child of Array.from(gridEl.children || [])) {
        if (child === excludeCard || typeof child.getBoundingClientRect !== "function") continue;
        const rect = child.getBoundingClientRect();
        if (clientX >= rect.left && clientX <= rect.right && clientY >= rect.top && clientY <= rect.bottom) {
          return child;
        }
      }
      return null;
    };
    const onPointerMove = (ev) => {
      if (!activeDrag) return;
      clearDropHighlights();
      const targetCard = findCardAtPoint(ev.clientX, ev.clientY, activeDrag.cardEl);
      activeDrag.dropTargetId = targetCard?.dataset?.cardId || null;
      if (targetCard) {
        targetCard.classList?.add("genui-card--drop-target");
      }
    };
    const finishDrag = () => {
      if (!activeDrag) return;
      const { cardEl, cardId, dropTargetId } = activeDrag;
      cardEl.classList?.remove("genui-card--dragging");
      clearDropHighlights();
      if (dropTargetId && dropTargetId !== cardId) {
        reorderWhiteboardCards(gridEl, cardId, dropTargetId, lensKey);
      }
      activeDrag = null;
      win?.removeEventListener?.("pointermove", onPointerMove);
      win?.removeEventListener?.("pointerup", finishDrag);
      win?.removeEventListener?.("pointercancel", finishDrag);
    };
    const onGridPointerDown = (ev) => {
      const handle = ev.target?.closest?.(".genui-drag-handle");
      if (!handle) return;
      const cardEl = handle.closest?.(".genui-card");
      if (!cardEl || !cardEl.dataset?.cardId) return;
      if (typeof ev.preventDefault === "function") {
        ev.preventDefault();
      }
      activeDrag = {
        cardEl,
        cardId: cardEl.dataset.cardId,
        dropTargetId: null
      };
      cardEl.classList?.add("genui-card--dragging");
      win?.addEventListener?.("pointermove", onPointerMove);
      win?.addEventListener?.("pointerup", finishDrag);
      win?.addEventListener?.("pointercancel", finishDrag);
    };
    gridEl.addEventListener("pointerdown", onGridPointerDown);
    return () => {
      finishDrag();
      gridEl.removeEventListener("pointerdown", onGridPointerDown);
    };
  }
  function createWhiteboardCard(doc, { id, title, span2 = false, headerRight = null, body = [] }) {
    const dragHandle = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-drag-handle",
        title: "Trascina per riordinare la scheda",
        "aria-label": `Riordina scheda ${title}`,
        dataset: { dragCard: id }
      },
      "\u22EE\u22EE"
    );
    const rightGroup = el(
      doc,
      "div",
      { className: "genui-action-row" },
      headerRight,
      dragHandle
    );
    const cardNode = el(
      doc,
      "section",
      {
        className: span2 ? "genui-card genui-card--span-2" : "genui-card",
        dataset: { cardId: id }
      },
      el(
        doc,
        "header",
        { className: "genui-card-header" },
        el(doc, "h4", { className: "genui-card-title" }, title),
        rightGroup
      ),
      ...body
    );
    return { id, node: cardNode };
  }
  function buildGhostSuggestionsBar(doc, suggestions, openCatalog) {
    return el(
      doc,
      "div",
      { className: "genui-ghost-bar", dataset: { role: "ghost-suggestions" } },
      el(doc, "span", { className: "genui-ghost-label" }, "Posso aprirti anche\u2026"),
      suggestions.map(
        ({ kind, label, icon }) => el(
          doc,
          "button",
          {
            type: "button",
            className: "genui-ghost-chip",
            dataset: { suggestLens: kind },
            onClick: () => openCatalog(kind)
          },
          `${icon} ${label}`
        )
      )
    );
  }
  function buildTodoCards(doc, { bubble, lens, snapshot, rpc, openCatalog }) {
    const props = lens?.spec?.props || {};
    const allTasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
    const targetBubbleId = props.filter_bubble || bubble?.bubble_id || lens?.bubble_id || null;
    const targetRoomId = bubble?.room_id || lens?.room_id || snapshot?.active_room_id || null;
    let tasks = targetBubbleId ? allTasks.filter((t) => t.bubble_id === targetBubbleId) : [];
    if (tasks.length === 0 && targetRoomId) {
      tasks = allTasks.filter((t) => t.room_id === targetRoomId);
    }
    if (tasks.length === 0 && Array.isArray(props.tasks)) {
      tasks = props.tasks;
    }
    const radius = 20;
    const circumference = Number((2 * Math.PI * radius).toFixed(2));
    const ringMeter = svg(doc, "circle", {
      className: "genui-ring-meter",
      cx: "26",
      cy: "26",
      r: String(radius),
      "stroke-dasharray": String(circumference),
      "stroke-dashoffset": String(circumference)
    });
    const headlineEl = el(doc, "div", { className: "genui-progress-headline" }, "0% completato");
    const subEl = el(doc, "div", { className: "genui-progress-sub" }, "");
    const localStatusMap = new Map(tasks.map((t) => [t.task_id, t.status || "todo"]));
    const refreshProgressRing = () => {
      const statuses = Array.from(localStatusMap.values());
      const total = statuses.length;
      const done = statuses.filter((s) => s === "done").length;
      const inProgress = statuses.filter((s) => s === "in_progress").length;
      const blocked = statuses.filter((s) => s === "blocked").length;
      const pct = total > 0 ? Math.round(done / total * 100) : 0;
      const offset = Number((circumference * (1 - pct / 100)).toFixed(2));
      ringMeter.setAttribute("stroke-dashoffset", String(offset));
      headlineEl.textContent = `${pct}% completato (${done}/${total})`;
      subEl.textContent = `${inProgress} in corso \xB7 ${blocked} bloccati \xB7 ${Math.max(0, total - done - inProgress - blocked)} da fare`;
    };
    refreshProgressRing();
    const progressCard = createWhiteboardCard(doc, {
      id: "todo-progress",
      title: "\u25CE Stato Avanzamento",
      body: [
        el(
          doc,
          "div",
          { className: "genui-progress-pill" },
          svg(
            doc,
            "svg",
            { className: "genui-ring-svg", viewBox: "0 0 52 52", "aria-hidden": "true" },
            svg(doc, "circle", {
              className: "genui-ring-track",
              cx: "26",
              cy: "26",
              r: String(radius)
            }),
            ringMeter
          ),
          el(doc, "div", { className: "genui-progress-meta" }, headlineEl, subEl)
        )
      ]
    });
    const statusGlyph = (status) => {
      if (status === "done") return "\u2713";
      if (status === "in_progress") return "\u25D0";
      if (status === "blocked") return "!";
      return "";
    };
    const taskRows = tasks.map((task) => {
      const checkEl = el(
        doc,
        "span",
        { className: "genui-task-check" },
        statusGlyph(task.status)
      );
      const rowBtn = el(
        doc,
        "button",
        {
          type: "button",
          className: "genui-task-item",
          dataset: {
            taskId: task.task_id,
            status: task.status || "todo"
          },
          onClick: async () => {
            const current = localStatusMap.get(task.task_id) || "todo";
            const next = current === "done" ? "todo" : "done";
            localStatusMap.set(task.task_id, next);
            rowBtn.dataset.status = next;
            checkEl.textContent = statusGlyph(next);
            refreshProgressRing();
            if (typeof rpc === "function" && task.task_id) {
              try {
                await rpc("minosd.task.toggle", { task_id: task.task_id });
              } catch {
                localStatusMap.set(task.task_id, current);
                rowBtn.dataset.status = current;
                checkEl.textContent = statusGlyph(current);
                refreshProgressRing();
              }
            }
          }
        },
        checkEl,
        el(
          doc,
          "span",
          { className: "genui-task-body" },
          el(doc, "span", { className: "genui-task-title" }, task.title || "Task"),
          task.notes ? el(doc, "span", { className: "genui-task-notes" }, task.notes) : null
        ),
        el(
          doc,
          "span",
          {
            className: "genui-badge",
            dataset: { priority: task.priority || "normal" }
          },
          task.priority || "normal"
        )
      );
      return rowBtn;
    });
    const newTaskInput = el(doc, "input", {
      type: "text",
      className: "genui-input",
      placeholder: "Aggiungi nuova azione rapida\u2026",
      "aria-label": "Nuova azione"
    });
    const addTaskForm = el(
      doc,
      "form",
      {
        className: "genui-inline-form",
        onSubmit: async (ev) => {
          if (typeof ev.preventDefault === "function") ev.preventDefault();
          const title = String(newTaskInput.value || "").trim();
          if (!title || typeof rpc !== "function") return;
          newTaskInput.value = "";
          await rpc("minosd.task.upsert", {
            bubble_id: targetBubbleId,
            room_id: targetRoomId,
            title,
            status: "todo",
            priority: "normal"
          });
        }
      },
      newTaskInput,
      el(doc, "button", { type: "submit", className: "genui-btn" }, "+ Aggiungi")
    );
    const tasksCard = createWhiteboardCard(doc, {
      id: "todo-list",
      title: "\u2713 Azioni & Checklist",
      body: [
        el(
          doc,
          "div",
          { className: "genui-task-list" },
          taskRows.length > 0 ? taskRows : el(
            doc,
            "div",
            { className: "genui-task-notes" },
            "Nessuna azione attiva in questa bolla."
          )
        ),
        addTaskForm
      ]
    });
    const ghostCard = createWhiteboardCard(doc, {
      id: "todo-suggestions",
      title: "\u2726 Lenti Correlate",
      span2: true,
      body: [
        buildGhostSuggestionsBar(
          doc,
          [
            { kind: "emails", label: "Email", icon: "\u2709" },
            { kind: "chart", label: "Grafico", icon: "\u{1F4C8}" },
            { kind: "pdf", label: "PDF", icon: "\u{1F4C4}" }
          ],
          openCatalog
        )
      ]
    });
    return [progressCard, tasksCard, ghostCard];
  }
  function buildEmailsCards(doc, { bubble, lens, rpc, openCatalog }) {
    const props = lens?.spec?.props || {};
    const rawMessages = Array.isArray(props.messages) && props.messages.length > 0 ? props.messages : [
      {
        id: "em-default-1",
        channel: "mail",
        from: "Davide Conti <alex@example.com>",
        subject: "Allineamento milestone QueryEngine & SLA Q1",
        snippet: "Ho allegato il PDF con i benchmark p99 e la checklist di rilascio.",
        priority: "high"
      },
      {
        id: "em-default-2",
        channel: "teams",
        from: "Elena Rostova \xB7 Workspace Engineering",
        subject: "Canale #architettura-q1",
        snippet: "Confermo che l'isolamento SEP-1865 views.localhost \xE8 attivo in staging.",
        priority: "normal"
      }
    ];
    const normalizedMessages = rawMessages.map((m, idx) => {
      const inferredChannel = m.channel || (idx > 0 && String(m.snippet || "").toLowerCase().includes("views.localhost") ? "teams" : "mail");
      return {
        id: m.id || `msg-${idx}`,
        channel: String(inferredChannel).toLowerCase() === "teams" ? "teams" : "mail",
        from: m.from || "Contatto",
        subject: m.subject || "Conversazione",
        snippet: m.snippet || m.body || "",
        priority: m.priority || "normal"
      };
    });
    if (!normalizedMessages.some((m) => m.channel === "teams")) {
      normalizedMessages.push({
        id: "teams-sync-1",
        channel: "teams",
        from: "Teams \xB7 #workspace-release",
        subject: "Ping rapido pre-call",
        snippet: "Ricordiamoci di allegare il grafico p95 aggiornato prima di inviare la risposta.",
        priority: "normal"
      });
    }
    const threadCard = createWhiteboardCard(doc, {
      id: "emails-thread",
      title: "\u2709 Conversazioni Unificate (Mail + Teams)",
      headerRight: props.unread_count ? el(
        doc,
        "span",
        { className: "genui-badge", dataset: { priority: "high" } },
        `${props.unread_count} non lette`
      ) : null,
      body: [
        el(
          doc,
          "div",
          { className: "genui-message-list" },
          normalizedMessages.map(
            (msg) => el(
              doc,
              "article",
              { className: "genui-message-card", dataset: { messageId: msg.id } },
              el(
                doc,
                "div",
                { className: "genui-message-meta" },
                el(doc, "span", null, msg.from),
                el(
                  doc,
                  "span",
                  { className: "genui-channel-pill", dataset: { channel: msg.channel } },
                  msg.channel === "teams" ? "Teams" : "Mail"
                )
              ),
              el(doc, "div", { className: "genui-message-subject" }, msg.subject),
              el(doc, "div", { className: "genui-message-snippet" }, msg.snippet)
            )
          )
        )
      ]
    });
    const defaultDraft = props.draft || "Ciao Davide,\n\nConfermo i nuovi numeri QueryEngine: p95 sceso a 14.6 ms (-34% rispetto al target SLA) con verifica completata a pagina 3 del PDF.\n\nUn saluto,";
    const draftInput = el(doc, "textarea", {
      className: "genui-textarea",
      "aria-label": "Bozza di risposta",
      value: defaultDraft
    });
    draftInput.textContent = defaultDraft;
    const statusNote = el(doc, "span", { className: "genui-task-notes" }, "Pronta per revisione");
    const sendBtn = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn genui-btn--primary",
        dataset: { action: "send-draft" },
        onClick: async () => {
          const body = String(draftInput.value || draftInput.textContent || "").trim();
          if (!body) return;
          statusNote.textContent = "Invio richiesto alla bolla\u2026";
          if (typeof rpc === "function" && bubble?.bubble_id) {
            await rpc("minosd.bubble.send", {
              bubble_id: bubble.bubble_id,
              prompt: `Invia ora la bozza di risposta email:

${body}`
            });
            statusNote.textContent = "\u2713 Passata al gate di invio";
          }
        }
      },
      "Invia ora"
    );
    const draftCard = createWhiteboardCard(doc, {
      id: "emails-draft",
      title: "\u270E Bozza Risposta Live",
      headerRight: statusNote,
      body: [
        el(
          doc,
          "div",
          { className: "genui-task-notes" },
          `A: ${normalizedMessages[0]?.from || "alex@example.com"}`
        ),
        draftInput,
        el(
          doc,
          "div",
          { className: "genui-action-row" },
          sendBtn,
          el(
            doc,
            "button",
            {
              type: "button",
              className: "genui-btn",
              dataset: { action: "open-pdf" },
              onClick: () => openCatalog("pdf")
            },
            "Apri PDF"
          ),
          el(
            doc,
            "button",
            {
              type: "button",
              className: "genui-btn",
              dataset: { action: "show-chart" },
              onClick: () => openCatalog("chart")
            },
            "Mostra grafico"
          )
        )
      ]
    });
    return [threadCard, draftCard];
  }
  function buildChartCards(doc, { bubble, lens, rpc, openCatalog }) {
    const props = lens?.spec?.props || {};
    const unit = typeof props.unit === "string" ? props.unit : "ms";
    const labels = Array.isArray(props.labels) && props.labels.length > 0 ? props.labels.map(String) : ["W1", "W2", "W3", "W4"];
    const rawSeries = Array.isArray(props.series) && props.series.length > 0 ? props.series : [
      { name: "Target SLA", values: [25, 25, 20, 20] },
      { name: "Measured p95", values: [22.4, 19.8, 17.1, 14.6] }
    ];
    const series = rawSeries.map((s, idx) => ({
      name: s.name || `Serie ${idx + 1}`,
      values: Array.isArray(s.values) ? s.values.map((v) => Number(v) || 0) : [],
      isBaseline: idx === 0 && rawSeries.length > 1 ? /target|baseline|sla/i.test(String(s.name || "")) : /baseline|target/i.test(String(s.name || ""))
    }));
    const primaryIdx = series.findIndex((s) => !s.isBaseline);
    const activeIdx = primaryIdx >= 0 ? primaryIdx : 0;
    const allValues = series.flatMap((s) => s.values);
    const maxVal = Math.max(1, ...allValues) * 1.12;
    const minVal = Math.min(0, ...allValues);
    const span = Math.max(1e-6, maxVal - minVal);
    const width = 620;
    const height = 220;
    const padLeft = 44;
    const padRight = 22;
    const padTop = 18;
    const padBottom = 34;
    const plotW = width - padLeft - padRight;
    const plotH = height - padTop - padBottom;
    const xFor = (i, count) => count <= 1 ? padLeft + plotW / 2 : Number((padLeft + i / (count - 1) * plotW).toFixed(1));
    const yFor = (val) => Number((padTop + plotH - (val - minVal) / span * plotH).toFixed(1));
    const gradId = `genui-grad-${(lens?.lens_id || "chart").replace(/[^a-zA-Z0-9_-]/g, "")}`;
    const tooltipEl = el(
      doc,
      "div",
      { className: "genui-chart-tooltip", dataset: { role: "chart-tooltip" } },
      `${series[activeIdx]?.name || "Serie"}: passa sui punti per dettagli`
    );
    const gridLines = [0, 0.5, 1].map((ratio) => {
      const y = Number((padTop + plotH * (1 - ratio)).toFixed(1));
      const tickVal = (minVal + span * ratio).toFixed(1);
      return svg(
        doc,
        "g",
        null,
        svg(doc, "line", {
          x1: String(padLeft),
          y1: String(y),
          x2: String(width - padRight),
          y2: String(y),
          stroke: "rgba(155, 167, 184, 0.18)",
          "stroke-dasharray": "3 3"
        }),
        svg(
          doc,
          "text",
          {
            x: String(padLeft - 8),
            y: String(y + 4),
            "text-anchor": "end",
            fill: "currentColor",
            "font-size": "10",
            opacity: "0.65"
          },
          `${tickVal}`
        )
      );
    });
    const xLabels = labels.map(
      (lbl, idx) => svg(
        doc,
        "text",
        {
          x: String(xFor(idx, labels.length)),
          y: String(height - 10),
          "text-anchor": "middle",
          fill: "currentColor",
          "font-size": "11",
          opacity: "0.75"
        },
        lbl
      )
    );
    const seriesLayers = series.map((s, sIdx) => {
      const pts = s.values.map((v, i) => ({
        x: xFor(i, Math.max(labels.length, s.values.length)),
        y: yFor(v),
        val: v,
        label: labels[i] || `#${i + 1}`
      }));
      if (pts.length === 0) return null;
      const lineD = pts.map((p, i) => `${i === 0 ? "M" : "L"} ${p.x} ${p.y}`).join(" ");
      const isPrimary = sIdx === activeIdx;
      const strokeColor = isPrimary ? "var(--genui-accent, #38BDF8)" : "var(--genui-accent-secondary, #A78BFA)";
      let areaPath = null;
      if (isPrimary && pts.length > 1) {
        const baselineY = padTop + plotH;
        const areaD = `${lineD} L ${pts[pts.length - 1].x} ${baselineY} L ${pts[0].x} ${baselineY} Z`;
        areaPath = svg(doc, "path", {
          d: areaD,
          fill: `url(#${gradId})`
        });
      }
      const linePath = svg(doc, "path", {
        d: lineD,
        fill: "none",
        stroke: strokeColor,
        "stroke-width": isPrimary ? "2.6" : "2",
        "stroke-dasharray": isPrimary ? void 0 : "6 4",
        "stroke-linecap": "round",
        "stroke-linejoin": "round"
      });
      const dots = pts.map(
        (p) => svg(doc, "circle", {
          cx: String(p.x),
          cy: String(p.y),
          r: isPrimary ? "4.5" : "3.5",
          fill: strokeColor,
          stroke: "#0b0e14",
          "stroke-width": "1.5",
          tabindex: "0",
          dataset: {
            seriesName: s.name,
            pointLabel: p.label,
            pointValue: `${p.val} ${unit}`.trim()
          },
          onMouseEnter: () => {
            tooltipEl.textContent = `${s.name} \xB7 ${p.label}: ${p.val} ${unit}`.trim();
          },
          onFocus: () => {
            tooltipEl.textContent = `${s.name} \xB7 ${p.label}: ${p.val} ${unit}`.trim();
          }
        })
      );
      return svg(doc, "g", { dataset: { seriesIndex: sIdx } }, areaPath, linePath, ...dots);
    });
    const chartSvg = svg(
      doc,
      "svg",
      {
        className: "genui-chart-svg",
        viewBox: `0 0 ${width} ${height}`,
        role: "img",
        "aria-label": lens?.title || "Grafico multi-serie"
      },
      svg(
        doc,
        "defs",
        null,
        svg(
          doc,
          "linearGradient",
          { id: gradId, x1: "0", y1: "0", x2: "0", y2: "1" },
          svg(doc, "stop", { offset: "0%", "stop-color": "#38BDF8", "stop-opacity": "0.36" }),
          svg(doc, "stop", { offset: "100%", "stop-color": "#38BDF8", "stop-opacity": "0.0" })
        )
      ),
      ...gridLines,
      ...xLabels,
      ...seriesLayers
    );
    const attachBtn = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn genui-btn--primary",
        dataset: { action: "attach-chart" },
        onClick: async () => {
          attachBtn.textContent = "\u2713 Allegato alla bozza";
          if (typeof rpc === "function" && bubble?.bubble_id) {
            await rpc("minosd.lens.update_context", {
              bubble_id: bubble.bubble_id,
              context: {
                attached_chart: {
                  lens_id: lens?.lens_id,
                  title: lens?.title || "Grafico",
                  unit,
                  labels,
                  series
                }
              }
            });
          }
        }
      },
      "Allega alla bozza"
    );
    const legendEl = el(
      doc,
      "div",
      { className: "genui-chart-legend" },
      series.map(
        (s, idx) => el(
          doc,
          "span",
          { className: "genui-legend-item" },
          el(doc, "span", {
            className: "genui-legend-swatch",
            style: {
              background: idx === activeIdx ? "var(--genui-accent, #38BDF8)" : "var(--genui-accent-secondary, #A78BFA)"
            }
          }),
          `${s.name}${idx !== activeIdx ? " (baseline)" : ""}`
        )
      )
    );
    const chartCard = createWhiteboardCard(doc, {
      id: "chart-main",
      title: `\u{1F4C8} ${lens?.title || "Telemetria & Confronto Baseline"}`,
      span2: true,
      headerRight: attachBtn,
      body: [
        el(doc, "div", { className: "genui-chart-stage" }, chartSvg, tooltipEl),
        legendEl
      ]
    });
    const primaryVals = series[activeIdx]?.values || [0];
    const latest = primaryVals[primaryVals.length - 1] ?? 0;
    const first = primaryVals[0] ?? latest;
    const deltaPct = first !== 0 ? ((latest - first) / Math.abs(first) * 100).toFixed(1) : "0.0";
    const kpiCard = createWhiteboardCard(doc, {
      id: "chart-kpis",
      title: "\u25C8 Sintesi Metriche",
      body: [
        el(
          doc,
          "div",
          { className: "genui-progress-headline" },
          `${latest} ${unit}`.trim()
        ),
        el(
          doc,
          "div",
          { className: "genui-progress-sub" },
          `Variazione periodo: ${Number(deltaPct) > 0 ? `+${deltaPct}` : deltaPct}%`
        )
      ]
    });
    const navCard = createWhiteboardCard(doc, {
      id: "chart-related",
      title: "\u2726 Azioni Rapide",
      body: [
        buildGhostSuggestionsBar(
          doc,
          [
            { kind: "emails", label: "Email", icon: "\u2709" },
            { kind: "pdf", label: "PDF", icon: "\u{1F4C4}" }
          ],
          openCatalog
        )
      ]
    });
    return [chartCard, kpiCard, navCard];
  }
  function buildPdfCards(doc, { bubble, lens, rpc, lensKey }) {
    const props = lens?.spec?.props || {};
    const rid = props.rid || "ux://me/home/workspace/docs/System-Q1-Architecture.pdf";
    const basePages = Number(props.pages) || 12;
    const activePage = Number(props.active_page) || 3;
    const highlights = Array.isArray(props.highlights) && props.highlights.length > 0 ? props.highlights : [
      "Sezione 3: Latenza QueryEngine < 15ms p95 su cluster ibrido",
      "Sezione 5: Isolamento SEP-1865 views.localhost attivo per lenti MCP"
    ];
    const toggles = pdfToggleRegistry.get(lensKey) || {
      highlightCritical: Boolean(props.highlight_critical),
      compressForEmail: Boolean(props.compress_for_email),
      removeBlankPage: Boolean(props.remove_blank_page),
      quickSignature: Boolean(props.quick_signature)
    };
    pdfToggleRegistry.set(lensKey, toggles);
    const paperHost = el(doc, "div", null);
    const renderPaperSheet = () => {
      const totalPages = Math.max(1, toggles.removeBlankPage ? basePages - 1 : basePages);
      const sizeLabel = toggles.compressForEmail ? "420 KB (compresso)" : "2.8 MB";
      const lines = highlights.map(
        (lineText, idx) => el(
          doc,
          "div",
          {
            className: idx === 0 && toggles.highlightCritical ? "genui-pdf-line genui-pdf-line--critical" : "genui-pdf-line"
          },
          lineText
        )
      );
      const sheet = el(
        doc,
        "div",
        { className: "genui-pdf-paper", dataset: { role: "pdf-sheet" } },
        el(
          doc,
          "div",
          { className: "genui-pdf-header" },
          el(doc, "span", null, rid),
          el(doc, "span", null, `Pag. ${Math.min(activePage, totalPages)}/${totalPages} \xB7 ${sizeLabel}`)
        ),
        el(doc, "h4", { className: "genui-pdf-title" }, lens?.title || "Documento PDF"),
        ...lines,
        toggles.quickSignature ? el(
          doc,
          "div",
          { className: "genui-pdf-signature", dataset: { role: "pdf-signature" } },
          el(doc, "span", null, "\u270D Firmato digitalmente \xB7 MinOS UXP Key"),
          el(doc, "span", null, "Verificato")
        ) : null
      );
      paperHost.replaceChildren(sheet);
    };
    renderPaperSheet();
    const toggleDefs = [
      { key: "highlightCritical", label: "Evidenzia riga critica" },
      { key: "compressForEmail", label: "Comprimi per email" },
      { key: "removeBlankPage", label: "Rimuovi pagina vuota" },
      { key: "quickSignature", label: "Apponi firma rapida" }
    ];
    const toggleButtons = toggleDefs.map(({ key, label }) => {
      const stateIndicator = el(doc, "span", null, toggles[key] ? "ON" : "OFF");
      const btn = el(
        doc,
        "button",
        {
          type: "button",
          className: "genui-toggle-btn",
          "aria-pressed": toggles[key] ? "true" : "false",
          dataset: { pdfToggle: key },
          onClick: async () => {
            toggles[key] = !toggles[key];
            btn.setAttribute("aria-pressed", toggles[key] ? "true" : "false");
            stateIndicator.textContent = toggles[key] ? "ON" : "OFF";
            renderPaperSheet();
            if (typeof rpc === "function" && bubble?.bubble_id) {
              await rpc("minosd.lens.update_context", {
                bubble_id: bubble.bubble_id,
                context: {
                  pdf_rid: rid,
                  pdf_quick_edits: { ...toggles }
                }
              });
            }
          }
        },
        el(doc, "span", null, label),
        stateIndicator
      );
      return btn;
    });
    const paperCard = createWhiteboardCard(doc, {
      id: "pdf-preview",
      title: "\u{1F4C4} Anteprima Foglio",
      body: [paperHost]
    });
    const controlsCard = createWhiteboardCard(doc, {
      id: "pdf-quick-edits",
      title: "\u26A1 Modifiche Rapide PDF",
      body: [el(doc, "div", { className: "genui-toggle-list" }, toggleButtons)]
    });
    return [paperCard, controlsCard];
  }
  function parseUnifiedPatch(rawPatch) {
    const lines = String(rawPatch || "").split("\n");
    let oldLine = 1;
    let newLine = 1;
    let additions = 0;
    let deletions = 0;
    const parsed = [];
    for (const line of lines) {
      if (line.startsWith("+++") || line.startsWith("---")) continue;
      if (line.startsWith("@@")) {
        const match = /@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
        if (match) {
          oldLine = Number.parseInt(match[1], 10);
          newLine = Number.parseInt(match[2], 10);
        }
        parsed.push({ kind: "hunk", sign: "@@", oldNo: "", newNo: "", text: line });
      } else if (line.startsWith("+")) {
        additions += 1;
        parsed.push({
          kind: "add",
          sign: "+",
          oldNo: "",
          newNo: String(newLine++),
          text: line.slice(1)
        });
      } else if (line.startsWith("-")) {
        deletions += 1;
        parsed.push({
          kind: "del",
          sign: "-",
          oldNo: String(oldLine++),
          newNo: "",
          text: line.slice(1)
        });
      } else {
        const content = line.startsWith(" ") ? line.slice(1) : line;
        parsed.push({
          kind: "ctx",
          sign: " ",
          oldNo: String(oldLine++),
          newNo: String(newLine++),
          text: content
        });
      }
    }
    return { rows: parsed, additions, deletions };
  }
  function buildDiffCards(doc, { bubble, lens, rpc, lensKey }) {
    const props = lens?.spec?.props || {};
    const filePath = props.file || props.path || "crates/minosd/src/server.rs";
    const defaultPatch = "@@ -14,4 +14,6 @@\n const DEFAULT_PORT = 4319;\n-const ALLOW_UNVERIFIED_ORIGIN = true;\n+const ALLOW_UNVERIFIED_ORIGIN = false;\n+const REQUIRE_SEP1865_HOST_CHECK = true;\n export { DEFAULT_PORT };";
    const rawPatch = props.patch || props.diff || defaultPatch;
    const { rows, additions, deletions } = parseUnifiedPatch(rawPatch);
    let viewMode = diffModeRegistry.get(lensKey) || (props.mode === "split" ? "split" : "unified");
    const diffStage = el(doc, "div", null);
    const renderDiffRows = () => {
      if (viewMode === "split") {
        const leftRows = rows.filter((r) => r.kind !== "add").map(
          (r) => el(
            doc,
            "div",
            { className: "genui-diff-row", dataset: { kind: r.kind } },
            el(doc, "span", { className: "genui-diff-lineno" }, r.oldNo),
            el(doc, "span", null, r.sign),
            el(doc, "span", null, r.text)
          )
        );
        const rightRows = rows.filter((r) => r.kind !== "del").map(
          (r) => el(
            doc,
            "div",
            { className: "genui-diff-row", dataset: { kind: r.kind } },
            el(doc, "span", { className: "genui-diff-lineno" }, r.newNo),
            el(doc, "span", null, r.sign),
            el(doc, "span", null, r.text)
          )
        );
        diffStage.replaceChildren(
          el(
            doc,
            "div",
            { className: "genui-diff-split", dataset: { diffMode: "split" } },
            el(doc, "div", { className: "genui-diff-pane" }, leftRows),
            el(doc, "div", { className: "genui-diff-pane" }, rightRows)
          )
        );
      } else {
        const unifiedRows = rows.map(
          (r) => el(
            doc,
            "div",
            { className: "genui-diff-row", dataset: { kind: r.kind } },
            el(doc, "span", { className: "genui-diff-lineno" }, r.newNo || r.oldNo),
            el(doc, "span", null, r.sign),
            el(doc, "span", null, r.text)
          )
        );
        diffStage.replaceChildren(
          el(
            doc,
            "div",
            { className: "genui-diff-lines", dataset: { diffMode: "unified" } },
            unifiedRows
          )
        );
      }
    };
    renderDiffRows();
    const modeBtn = el(
      doc,
      "button",
      {
        type: "button",
        className: "genui-btn",
        dataset: { action: "toggle-diff-mode" },
        onClick: () => {
          viewMode = viewMode === "unified" ? "split" : "unified";
          diffModeRegistry.set(lensKey, viewMode);
          modeBtn.textContent = viewMode === "unified" ? "Vista affiancata" : "Vista unificata";
          renderDiffRows();
        }
      },
      viewMode === "unified" ? "Vista affiancata" : "Vista unificata"
    );
    const diffCard = createWhiteboardCard(doc, {
      id: "diff-patch",
      title: `\xB1 Patch Review \xB7 ${filePath}`,
      span2: true,
      headerRight: modeBtn,
      body: [
        el(
          doc,
          "div",
          { className: "genui-diff-container" },
          el(
            doc,
            "div",
            { className: "genui-diff-filebar" },
            el(doc, "span", null, filePath),
            el(
              doc,
              "span",
              { className: "genui-diff-stats" },
              el(doc, "span", { className: "genui-diff-stat-add" }, `+${additions}`),
              el(doc, "span", { className: "genui-diff-stat-del" }, `-${deletions}`)
            )
          ),
          diffStage
        )
      ]
    });
    const actionCard = createWhiteboardCard(doc, {
      id: "diff-actions",
      title: "\u2713 Revisione Modifiche",
      span2: true,
      body: [
        el(
          doc,
          "div",
          { className: "genui-action-row" },
          el(
            doc,
            "button",
            {
              type: "button",
              className: "genui-btn genui-btn--primary",
              onClick: async () => {
                if (typeof rpc === "function" && bubble?.bubble_id) {
                  await rpc("minosd.bubble.send", {
                    bubble_id: bubble.bubble_id,
                    prompt: `Approva ed esegui verifica della patch su ${filePath} (+${additions}/-${deletions}).`
                  });
                }
              }
            },
            "Approva patch"
          ),
          el(
            doc,
            "button",
            {
              type: "button",
              className: "genui-btn",
              onClick: async () => {
                if (typeof rpc === "function" && bubble?.bubble_id) {
                  await rpc("minosd.bubble.send", {
                    bubble_id: bubble.bubble_id,
                    prompt: `Richiedi approfondimento sulle modifiche in ${filePath}.`
                  });
                }
              }
            },
            "Chiedi dettagli"
          )
        )
      ]
    });
    return [diffCard, actionCard];
  }
  function renderCatalogLens({
    container,
    bubble = null,
    lens,
    snapshot = null,
    rpc = null,
    onOpenCatalogLens = null,
    doc = globalThis.document,
    win = globalThis.window || globalThis
  }) {
    if (!container || !doc) {
      return () => {
      };
    }
    const catalogKind = String(lens?.spec?.catalog_kind || "todo").toLowerCase();
    const lensKey = lens?.lens_id || `${bubble?.bubble_id || snapshot?.active_room_id || "room"}:${catalogKind}`;
    const openCatalog = (targetKind) => {
      if (typeof onOpenCatalogLens === "function") {
        onOpenCatalogLens(targetKind);
        return;
      }
      if (typeof rpc === "function") {
        void rpc("minosd.lens.open", {
          bubble_id: bubble?.bubble_id || lens?.bubble_id || void 0,
          room_id: bubble?.room_id || lens?.room_id || snapshot?.active_room_id || void 0,
          target: {
            kind: "catalog",
            catalog_kind: targetKind,
            props: {}
          }
        });
      }
    };
    let rawCards;
    switch (catalogKind) {
      case "emails":
        rawCards = buildEmailsCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
        break;
      case "chart":
        rawCards = buildChartCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
        break;
      case "pdf":
        rawCards = buildPdfCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
        break;
      case "diff":
        rawCards = buildDiffCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
        break;
      case "todo":
      default:
        rawCards = buildTodoCards(doc, { bubble, lens, snapshot, rpc, openCatalog, lensKey });
        break;
    }
    const orderedCards = applySavedCardOrder(rawCards, lensKey);
    const gridEl = el(
      doc,
      "div",
      {
        className: "genui-whiteboard-grid",
        dataset: { catalogKind, lensKey }
      },
      orderedCards.map((c) => c.node)
    );
    const root = el(
      doc,
      "div",
      {
        className: "genui-lens-root",
        dataset: { lensKind: "catalog", catalogKind }
      },
      el(
        doc,
        "div",
        { className: "genui-lens-toolbar" },
        el(
          doc,
          "div",
          { className: "genui-lens-title-group" },
          el(
            doc,
            "span",
            { className: "genui-kind-badge" },
            CATALOG_LABELS[catalogKind] || catalogKind
          ),
          el(
            doc,
            "h3",
            { className: "genui-lens-heading" },
            lens?.title || CATALOG_LABELS[catalogKind] || "Catalog Lens"
          )
        )
      ),
      gridEl
    );
    const detachDrag = bindPointerDragReorder(doc, win, gridEl, lensKey);
    container.replaceChildren(root);
    return () => {
      detachDrag();
    };
  }
  var SVG_NS, cardOrderRegistry, pdfToggleRegistry, diffModeRegistry, CATALOG_LABELS;
  var init_catalog_lenses = __esm({
    "minos/apps/agentshell/src/genui/catalog-lenses.js"() {
      SVG_NS = "http://www.w3.org/2000/svg";
      cardOrderRegistry = /* @__PURE__ */ new Map();
      pdfToggleRegistry = /* @__PURE__ */ new Map();
      diffModeRegistry = /* @__PURE__ */ new Map();
      CATALOG_LABELS = Object.freeze({
        todo: "Checklist",
        emails: "Mail & Teams",
        chart: "Telemetria",
        pdf: "Documento PDF",
        diff: "Diff & Patch"
      });
    }
  });

  // minos/apps/agentshell/src/genui/approval-gate.js
  function createEl(doc, tag, attrs = null, ...children) {
    const node = doc.createElement(tag);
    if (attrs) {
      for (const [key, val] of Object.entries(attrs)) {
        if (val === void 0 || val === null || val === false) continue;
        if (key === "className" || key === "class") {
          node.className = String(val);
        } else if (key === "dataset" && typeof val === "object") {
          for (const [dk, dv] of Object.entries(val)) {
            if (dv !== void 0 && dv !== null) {
              node.dataset[dk] = String(dv);
            }
          }
        } else if (key.startsWith("on") && typeof val === "function") {
          node.addEventListener(key.slice(2).toLowerCase(), val);
        } else if (key === "disabled") {
          node.disabled = Boolean(val);
          if (val) node.setAttribute("disabled", "");
        } else {
          node.setAttribute(key, val === true ? "" : String(val));
        }
      }
    }
    for (const child of children.flat()) {
      if (child === null || child === void 0 || child === false) continue;
      if (typeof child === "string" || typeof child === "number") {
        node.appendChild(doc.createTextNode(String(child)));
      } else {
        node.appendChild(child);
      }
    }
    return node;
  }
  function formatRemainingCountdown(expiresAtMs, nowMs) {
    if (!Number.isFinite(expiresAtMs) || expiresAtMs <= 0) {
      return { expired: false, label: "In attesa di conferma" };
    }
    const remainingMs = expiresAtMs - nowMs;
    if (remainingMs <= 0) {
      return { expired: true, label: "Scaduto" };
    }
    const totalSec = Math.ceil(remainingMs / 1e3);
    if (totalSec < 60) {
      return { expired: false, label: `Scade tra ${totalSec}s` };
    }
    const mins = Math.floor(totalSec / 60);
    const secs = totalSec % 60;
    return {
      expired: false,
      label: `Scade tra ${mins}m ${String(secs).padStart(2, "0")}s`
    };
  }
  function formatArgumentsPreview(preview) {
    if (preview === void 0 || preview === null) {
      return "{}";
    }
    if (typeof preview === "string") {
      return preview;
    }
    try {
      return JSON.stringify(preview, null, 2);
    } catch {
      return String(preview);
    }
  }
  function renderApprovalGates({
    container,
    approvals = [],
    bubbleId = null,
    rpc,
    doc = globalThis.document,
    nowFn = () => Date.now()
  }) {
    if (!container || !doc) {
      return () => {
      };
    }
    if (typeof container.closest === "function" && container.closest("iframe")) {
      throw new Error("Security invariant violation: ApprovalGate must never mount inside an iframe");
    }
    const pendingGates = (Array.isArray(approvals) ? approvals : []).filter((gate) => {
      if (!gate || typeof gate !== "object") return false;
      const status = String(gate.status || "pending").toLowerCase();
      if (status !== "pending") return false;
      if (bubbleId && gate.bubble_id && gate.bubble_id !== bubbleId) return false;
      return true;
    });
    if (pendingGates.length === 0) {
      container.replaceChildren();
      return () => {
      };
    }
    const countdownUpdaters = [];
    const cards = pendingGates.map((gate) => {
      const severity = String(gate.severity || "high").toLowerCase();
      const expiresAtMs = Number(gate.expires_at_ms) || 0;
      const initialCountdown = formatRemainingCountdown(expiresAtMs, nowFn());
      const countdownEl = createEl(
        doc,
        "span",
        {
          className: "genui-approval-countdown",
          dataset: { role: "approval-countdown" }
        },
        initialCountdown.label
      );
      const errorEl = createEl(doc, "div", {
        className: "genui-approval-error",
        dataset: { role: "approval-error" }
      });
      let resolving = false;
      const actionButtons = [];
      const setButtonsDisabled = (disabled) => {
        for (const btn of actionButtons) {
          btn.disabled = disabled;
          if (disabled) {
            btn.setAttribute("disabled", "");
          } else {
            btn.removeAttribute("disabled");
          }
        }
      };
      const resolveWith = async (decision) => {
        if (resolving || typeof rpc !== "function") return;
        resolving = true;
        errorEl.textContent = "";
        setButtonsDisabled(true);
        try {
          await rpc("minosd.approval.resolve", {
            approval_id: gate.approval_id,
            confirm_token: typeof gate.confirm_token === "string" ? gate.confirm_token : "",
            decision
          });
          cardEl.dataset.resolvedDecision = decision;
        } catch (err) {
          resolving = false;
          setButtonsDisabled(false);
          errorEl.textContent = err?.message || String(err);
        }
      };
      const allowOnceBtn = createEl(
        doc,
        "button",
        {
          type: "button",
          className: "genui-btn genui-btn--allow-once",
          disabled: initialCountdown.expired,
          dataset: {
            decision: "allow_once",
            approvalId: gate.approval_id
          },
          onClick: () => {
            void resolveWith("allow_once");
          }
        },
        "Allow Once"
      );
      const allowLeaseBtn = createEl(
        doc,
        "button",
        {
          type: "button",
          className: "genui-btn genui-btn--allow-lease",
          disabled: initialCountdown.expired,
          dataset: {
            decision: "allow_for_lease",
            approvalId: gate.approval_id
          },
          onClick: () => {
            void resolveWith("allow_for_lease");
          }
        },
        "Allow for Session Lease"
      );
      const denyBtn = createEl(
        doc,
        "button",
        {
          type: "button",
          className: "genui-btn genui-btn--deny",
          dataset: {
            decision: "deny",
            approvalId: gate.approval_id
          },
          onClick: () => {
            void resolveWith("deny");
          }
        },
        "Deny"
      );
      actionButtons.push(allowOnceBtn, allowLeaseBtn, denyBtn);
      countdownUpdaters.push((now) => {
        const next = formatRemainingCountdown(expiresAtMs, now);
        countdownEl.textContent = next.label;
        if (next.expired && !resolving) {
          allowOnceBtn.disabled = true;
          allowOnceBtn.setAttribute("disabled", "");
          allowLeaseBtn.disabled = true;
          allowLeaseBtn.setAttribute("disabled", "");
        }
      });
      const cardEl = createEl(
        doc,
        "article",
        {
          className: "genui-approval-card",
          role: "alertdialog",
          "aria-label": gate.title || "OS-Trusted Approval Gate",
          dataset: {
            minosTrustSurface: "os-approval-gate",
            approvalId: gate.approval_id,
            bubbleId: gate.bubble_id || "",
            severity
          }
        },
        createEl(
          doc,
          "div",
          { className: "genui-approval-top" },
          createEl(doc, "span", { className: "genui-approval-shield" }, "\u{1F6E1} OS-Trusted Approval Gate"),
          createEl(
            doc,
            "span",
            { className: "genui-badge", dataset: { severity } },
            severity
          )
        ),
        createEl(
          doc,
          "h4",
          { className: "genui-approval-title" },
          gate.title || `Confirm ${gate.tool_name || "tool"}`
        ),
        createEl(
          doc,
          "p",
          { className: "genui-approval-summary" },
          gate.summary || gate.reason || "Explicit user confirmation required before execution."
        ),
        createEl(
          doc,
          "div",
          { className: "genui-approval-meta-row" },
          createEl(
            doc,
            "code",
            { className: "genui-approval-tool", dataset: { role: "tool-name" } },
            gate.tool_name || "unknown.tool"
          ),
          countdownEl
        ),
        createEl(
          doc,
          "pre",
          { className: "genui-approval-args", dataset: { role: "arguments-preview" } },
          formatArgumentsPreview(gate.arguments_preview)
        ),
        createEl(
          doc,
          "div",
          { className: "genui-approval-actions" },
          allowOnceBtn,
          allowLeaseBtn,
          denyBtn
        ),
        errorEl
      );
      return cardEl;
    });
    const stackEl = createEl(
      doc,
      "div",
      {
        className: "genui-approval-stack",
        dataset: { minosTrustZone: "host-chrome" }
      },
      cards
    );
    container.replaceChildren(stackEl);
    let intervalId = null;
    if (countdownUpdaters.length > 0) {
      intervalId = setInterval(() => {
        const now = nowFn();
        for (const fn of countdownUpdaters) {
          fn(now);
        }
      }, 1e3);
      intervalId?.unref?.();
    }
    return () => {
      if (intervalId !== null) {
        clearInterval(intervalId);
        intervalId = null;
      }
    };
  }
  var init_approval_gate = __esm({
    "minos/apps/agentshell/src/genui/approval-gate.js"() {
    }
  });

  // minos/apps/agentshell/src/genui/index.js
  var genui_exports = {};
  __export(genui_exports, {
    AppBridge: () => AppBridge,
    HOST_INFO: () => HOST_INFO,
    IFRAME_SANDBOX_POLICY: () => IFRAME_SANDBOX_POLICY,
    MAX_IFRAME_HEIGHT_PX: () => MAX_IFRAME_HEIGHT_PX,
    MIN_IFRAME_HEIGHT_PX: () => MIN_IFRAME_HEIGHT_PX,
    PostMessageTransport: () => PostMessageTransport,
    SEP1865_PROTOCOL_VERSION: () => SEP1865_PROTOCOL_VERSION,
    buildGuestFrameUrl: () => buildGuestFrameUrl,
    buildHostContext: () => buildHostContext,
    initGenUi: () => initGenUi,
    mountMcpAppLens: () => mountMcpAppLens,
    notifyHostContextChanged: () => notifyHostContextChanged,
    renderApprovalBanner: () => renderApprovalBanner,
    renderApprovalGates: () => renderApprovalGates,
    renderCatalogLens: () => renderCatalogLens,
    renderLensSurface: () => renderLensSurface,
    reorderWhiteboardCards: () => reorderWhiteboardCards,
    validateExternalLinkUrl: () => validateExternalLinkUrl
  });
  function resolveStylesheetHref(doc) {
    try {
      if (typeof import_meta?.url === "string" && import_meta.url.startsWith("http")) {
        return new URL("../../styles/genui.css", import_meta.url).href;
      }
    } catch {
    }
    const baseHref = doc?.location?.href || globalThis.location?.href || "";
    if (typeof baseHref === "string" && baseHref.startsWith("http")) {
      try {
        return new URL("./styles/genui.css", baseHref).href;
      } catch {
      }
    }
    return "./styles/genui.css";
  }
  function initGenUi(ctx = {}) {
    registeredCtx = ctx && typeof ctx === "object" ? ctx : {};
    const doc = registeredCtx.doc || globalThis.document;
    if (doc && doc.head && typeof doc.createElement === "function") {
      const existing = typeof doc.head.querySelector === "function" ? doc.head.querySelector(`link[data-${GENUI_STYLESHEET_MARKER}]`) || doc.head.querySelector('link[href$="styles/genui.css"]') : null;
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
      }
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
    label.textContent = "Posso aprirti anche\u2026";
    bar.appendChild(label);
    for (const [kind, text] of [
      ["todo", "\u2713 Checklist"],
      ["emails", "\u2709 Email"],
      ["chart", "\u{1F4C8} Grafico"],
      ["pdf", "\u{1F4C4} PDF"],
      ["diff", "\xB1 Diff"]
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
            target: { kind: "catalog", catalog_kind: kind, props: {} }
          });
        }
      });
      bar.appendChild(btn);
    }
    card.appendChild(bar);
    root.appendChild(card);
    container.replaceChildren(root);
    return () => {
    };
  }
  function normalizeRpcCallable(candidate) {
    if (typeof candidate === "function") return candidate;
    if (candidate && typeof candidate.call === "function") return candidate.call.bind(candidate);
    if (candidate && typeof candidate.rpc === "function") return candidate.rpc.bind(candidate);
    return null;
  }
  function renderLensSurface({
    container,
    bubble = null,
    lens = null,
    snapshot = null,
    rpc = null,
    uiProfile = null,
    onOpenCatalogLens = null,
    bubbleAccentHex = void 0,
    hoodLatch = null,
    doc = registeredCtx?.doc || globalThis.document,
    win = registeredCtx?.win || globalThis.window || globalThis,
    location = void 0
  } = {}) {
    if (!container || !doc) {
      return () => {
      };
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
        message: "Nessuna lente attiva \u2014 apri una superficie rapida"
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
        location: location || win?.location || globalThis.location
      });
      mountedBridges.add(bridge);
      let cleaned2 = false;
      const teardown2 = () => {
        if (cleaned2) return;
        cleaned2 = true;
        mountedBridges.delete(bridge);
        if (surfaceCleanups.get(container) === teardown2) {
          surfaceCleanups.delete(container);
        }
        bridge.destroy();
      };
      surfaceCleanups.set(container, teardown2);
      return teardown2;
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
          uiProfile: effectiveProfile
        });
        let cleaned2 = false;
        const teardown2 = () => {
          if (cleaned2) return;
          cleaned2 = true;
          if (surfaceCleanups.get(container) === teardown2) {
            surfaceCleanups.delete(container);
          }
          if (typeof subCleanup === "function") subCleanup();
        };
        surfaceCleanups.set(container, teardown2);
        return teardown2;
      }
      const fallbackCleanup = renderEmptyOrFallbackSurface(doc, container, {
        bubble,
        rpc: effectiveRpc,
        onOpenCatalogLens,
        message: ">_ Lente Terminale (in attesa del modulo Hood-Latch)"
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
          uiProfile: effectiveProfile
        });
        let cleaned2 = false;
        const teardown2 = () => {
          if (cleaned2) return;
          cleaned2 = true;
          if (surfaceCleanups.get(container) === teardown2) {
            surfaceCleanups.delete(container);
          }
          if (typeof subCleanup === "function") subCleanup();
        };
        surfaceCleanups.set(container, teardown2);
        return teardown2;
      }
      const fallbackCleanup = renderEmptyOrFallbackSurface(doc, container, {
        bubble,
        rpc: effectiveRpc,
        onOpenCatalogLens,
        message: "\u25C8 Lente Trace (in attesa del modulo Hood-Latch)"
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
      win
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
  function renderApprovalBanner({
    container,
    approvals = [],
    bubbleId = null,
    rpc = null,
    doc = registeredCtx?.doc || globalThis.document,
    nowFn = void 0
  } = {}) {
    if (!container || !doc) {
      return () => {
      };
    }
    runPriorCleanup(approvalCleanups, container);
    const effectiveRpc = normalizeRpcCallable(rpc) || normalizeRpcCallable(registeredCtx?.rpc) || normalizeRpcCallable(registeredCtx?.callRpc);
    const stopBanner = renderApprovalGates({
      container,
      approvals,
      bubbleId,
      rpc: effectiveRpc,
      doc,
      nowFn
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
  function notifyHostContextChanged(uiProfile, bubbleAccentHex = void 0) {
    let count = 0;
    for (const bridge of mountedBridges) {
      bridge.updateHostContext(uiProfile, bubbleAccentHex);
      count += 1;
    }
    return count;
  }
  var import_meta, GENUI_STYLESHEET_MARKER, mountedBridges, surfaceCleanups, approvalCleanups, registeredCtx;
  var init_genui = __esm({
    "minos/apps/agentshell/src/genui/index.js"() {
      init_mcp_app_host();
      init_catalog_lenses();
      init_approval_gate();
      import_meta = {};
      GENUI_STYLESHEET_MARKER = "minos-genui-stylesheet";
      mountedBridges = /* @__PURE__ */ new Set();
      surfaceCleanups = /* @__PURE__ */ new WeakMap();
      approvalCleanups = /* @__PURE__ */ new WeakMap();
      registeredCtx = null;
    }
  });

  // minos/apps/agentshell/src/hood-latch/vt100-terminal.js
  function encodeBase64Bytes(bytes) {
    const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
    const len = u8.length;
    let out = "";
    for (let i = 0; i < len; i += 3) {
      const b0 = u8[i];
      const hasB1 = i + 1 < len;
      const hasB2 = i + 2 < len;
      const b1 = hasB1 ? u8[i + 1] : 0;
      const b2 = hasB2 ? u8[i + 2] : 0;
      const triplet = b0 << 16 | b1 << 8 | b2;
      out += B64_ALPHABET[triplet >> 18 & 63];
      out += B64_ALPHABET[triplet >> 12 & 63];
      out += hasB1 ? B64_ALPHABET[triplet >> 6 & 63] : "=";
      out += hasB2 ? B64_ALPHABET[triplet & 63] : "=";
    }
    return out;
  }
  function decodeBase64Bytes(b64) {
    if (typeof b64 !== "string" || b64.length === 0) {
      return new Uint8Array(0);
    }
    const sextets = [];
    for (let i = 0; i < b64.length; i += 1) {
      const code = b64.charCodeAt(i);
      if (code === 61) break;
      if (code < 128) {
        const val = B64_LOOKUP[code];
        if (val >= 0) sextets.push(val);
      }
    }
    const byteLen = Math.floor(sextets.length * 3 / 4);
    const out = new Uint8Array(byteLen);
    let outIdx = 0;
    for (let i = 0; i + 1 < sextets.length; i += 4) {
      const s0 = sextets[i];
      const s1 = sextets[i + 1];
      const s2 = i + 2 < sextets.length ? sextets[i + 2] : 0;
      const s3 = i + 3 < sextets.length ? sextets[i + 3] : 0;
      const n = s0 << 18 | s1 << 12 | s2 << 6 | s3;
      if (outIdx < byteLen) out[outIdx++] = n >> 16 & 255;
      if (outIdx < byteLen) out[outIdx++] = n >> 8 & 255;
      if (outIdx < byteLen) out[outIdx++] = n & 255;
    }
    return out;
  }
  function encodeBase64Utf82(text) {
    return encodeBase64Bytes(UTF8_ENCODER.encode(String(text ?? "")));
  }
  function decodeBase64Utf82(b64) {
    return UTF8_DECODER.decode(decodeBase64Bytes(b64));
  }
  function ansi256ToHex(index) {
    const n = Number(index);
    if (!Number.isFinite(n) || n < 0 || n > 255) return null;
    const idx = Math.trunc(n);
    if (idx < 16) {
      return ANSI_16_PALETTE[idx];
    }
    if (idx < 232) {
      const cube = idx - 16;
      const rStep = Math.floor(cube / 36);
      const gStep = Math.floor(cube % 36 / 6);
      const bStep = cube % 6;
      const levels = [0, 95, 135, 175, 215, 255];
      return rgbToHex(levels[rStep], levels[gStep], levels[bStep]);
    }
    const gray = 8 + (idx - 232) * 10;
    return rgbToHex(gray, gray, gray);
  }
  function rgbToHex(r, g, b) {
    const clamp = (v) => Math.max(0, Math.min(255, Math.trunc(Number(v) || 0)));
    const hex = (v) => clamp(v).toString(16).padStart(2, "0");
    return `#${hex(r)}${hex(g)}${hex(b)}`;
  }
  function escapeHtml2(text) {
    return String(text).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }
  function makeEmptyStyle() {
    return {
      fg: null,
      bg: null,
      bold: false,
      dim: false,
      underline: false,
      inverse: false
    };
  }
  function cloneStyle(style) {
    return {
      fg: style.fg,
      bg: style.bg,
      bold: style.bold,
      dim: style.dim,
      underline: style.underline,
      inverse: style.inverse
    };
  }
  function stylesEqual(a, b) {
    return a.fg === b.fg && a.bg === b.bg && a.bold === b.bold && a.dim === b.dim && a.underline === b.underline && a.inverse === b.inverse;
  }
  function makeBlankCell(style = null) {
    return {
      ch: " ",
      fg: style ? style.fg : null,
      bg: style ? style.bg : null,
      bold: false,
      dim: false,
      underline: false,
      inverse: false
    };
  }
  function makeRow(cols, fillStyle = null) {
    const row = new Array(cols);
    for (let c = 0; c < cols; c += 1) {
      row[c] = makeBlankCell(fillStyle);
    }
    return row;
  }
  function encodeTerminalKeyEvent(event) {
    if (!event) return null;
    const { key = "", code = "", ctrlKey = false, altKey = false, metaKey = false, shiftKey = false } = event;
    if (ctrlKey && !altKey && !metaKey && (code === "Backquote" || key === "`" || key === "~")) {
      return null;
    }
    if (metaKey) {
      return null;
    }
    if (ctrlKey && !altKey) {
      if (key === "c" || key === "C") return "";
      if (key === "d" || key === "D") return "";
      if (key === "l" || key === "L") return "\f";
      if (key === "z" || key === "Z") return "";
      if (key === " ") return "\0";
      if (key === "[") return "\x1B";
      if (key === "\\") return "";
      if (key === "]") return "";
      if (key.length === 1) {
        const upper = key.toUpperCase().charCodeAt(0);
        if (upper >= 65 && upper <= 90) {
          return String.fromCharCode(upper - 64);
        }
      }
      return null;
    }
    switch (key) {
      case "Enter":
        return "\r";
      case "Backspace":
        return altKey ? "\x1B\x7F" : "\x7F";
      case "Tab":
        return shiftKey ? "\x1B[Z" : "	";
      case "Escape":
        return "\x1B";
      case "ArrowUp":
        return "\x1B[A";
      case "ArrowDown":
        return "\x1B[B";
      case "ArrowRight":
        return "\x1B[C";
      case "ArrowLeft":
        return "\x1B[D";
      case "Home":
        return "\x1B[H";
      case "End":
        return "\x1B[F";
      case "Insert":
        return "\x1B[2~";
      case "Delete":
        return "\x1B[3~";
      case "PageUp":
        return "\x1B[5~";
      case "PageDown":
        return "\x1B[6~";
      default:
        break;
    }
    if (key.length === 1) {
      return altKey ? `\x1B${key}` : key;
    }
    if (key.length > 1 && !/^[A-Z][a-zA-Z0-9]+$/.test(key)) {
      return key;
    }
    return null;
  }
  function cellCssStyle(cell) {
    let fg = cell.fg;
    let bg = cell.bg;
    if (cell.inverse) {
      const swappedFg = bg || "#070a0f";
      const swappedBg = fg || "#e2e8f0";
      fg = swappedFg;
      bg = swappedBg;
    }
    const declarations = [];
    if (fg) declarations.push(`color:${fg}`);
    if (bg) declarations.push(`background-color:${bg}`);
    if (cell.bold) declarations.push("font-weight:700");
    if (cell.dim) declarations.push("opacity:0.62");
    if (cell.underline) declarations.push("text-decoration:underline");
    return declarations.join(";");
  }
  function renderRowSpans(row, cursorCol) {
    let lastNonSpace = row.length - 1;
    while (lastNonSpace >= 0 && lastNonSpace !== cursorCol && row[lastNonSpace].ch === " " && !row[lastNonSpace].bg && !row[lastNonSpace].inverse && !row[lastNonSpace].underline) {
      lastNonSpace -= 1;
    }
    if (lastNonSpace < 0 && cursorCol < 0) {
      return "";
    }
    const end = Math.max(lastNonSpace, cursorCol);
    let html = "";
    let runText = "";
    let runStyle = null;
    const flushRun = () => {
      if (!runText) return;
      const css = cellCssStyle(runStyle);
      const escaped = escapeHtml2(runText);
      html += css ? `<span style="${css}">${escaped}</span>` : escaped;
      runText = "";
      runStyle = null;
    };
    for (let c = 0; c <= end && c < row.length; c += 1) {
      const cell = row[c];
      if (c === cursorCol) {
        flushRun();
        const css = cellCssStyle(cell);
        const styleAttr = css ? ` style="${css}"` : "";
        html += `<span class="hl-term-cursor"${styleAttr}>${escapeHtml2(cell.ch || " ")}</span>`;
        continue;
      }
      if (runStyle && stylesEqual(runStyle, cell)) {
        runText += cell.ch;
      } else {
        flushRun();
        runStyle = cell;
        runText = cell.ch;
      }
    }
    flushRun();
    return html;
  }
  function renderTerminalLens({
    container,
    bubble,
    snapshot = null,
    rpc,
    subscribe = null,
    initialCols = 100,
    initialRows = 30
  }) {
    const view = new TerminalLensView({
      container,
      bubble,
      snapshot,
      rpc,
      subscribe,
      initialCols,
      initialRows
    });
    const readyPromise = view.connect();
    const cleanup = () => view.destroy();
    cleanup.view = view;
    cleanup.ready = readyPromise;
    return cleanup;
  }
  var ANSI_16_PALETTE, B64_ALPHABET, B64_LOOKUP, UTF8_ENCODER, UTF8_DECODER, STATE_GROUND, STATE_ESC, STATE_CSI, STATE_OSC, STATE_OSC_ESC, STATE_CHARSET, Vt100Screen, TerminalLensView;
  var init_vt100_terminal = __esm({
    "minos/apps/agentshell/src/hood-latch/vt100-terminal.js"() {
      ANSI_16_PALETTE = [
        "#1e2430",
        // 0 black
        "#f87171",
        // 1 red
        "#34d399",
        // 2 green
        "#fbbf24",
        // 3 yellow
        "#60a5fa",
        // 4 blue
        "#c084fc",
        // 5 magenta
        "#22d3ee",
        // 6 cyan
        "#e2e8f0",
        // 7 white
        "#64748b",
        // 8 bright black
        "#fca5a5",
        // 9 bright red
        "#6ee7b7",
        // 10 bright green
        "#fde68a",
        // 11 bright yellow
        "#93c5fd",
        // 12 bright blue
        "#d8b4fe",
        // 13 bright magenta
        "#67e8f9",
        // 14 bright cyan
        "#f8fafc"
        // 15 bright white
      ];
      B64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
      B64_LOOKUP = (() => {
        const table = new Int16Array(128).fill(-1);
        for (let i = 0; i < B64_ALPHABET.length; i += 1) {
          table[B64_ALPHABET.charCodeAt(i)] = i;
        }
        table["-".charCodeAt(0)] = 62;
        table["_".charCodeAt(0)] = 63;
        return table;
      })();
      UTF8_ENCODER = new TextEncoder();
      UTF8_DECODER = new TextDecoder("utf-8", { fatal: false });
      STATE_GROUND = 0;
      STATE_ESC = 1;
      STATE_CSI = 2;
      STATE_OSC = 3;
      STATE_OSC_ESC = 4;
      STATE_CHARSET = 5;
      Vt100Screen = class {
        constructor({ cols = 100, rows = 30, maxScrollback = 2e3, onTitleChange = null } = {}) {
          this.cols = Math.max(2, Math.trunc(cols));
          this.rows = Math.max(1, Math.trunc(rows));
          this.maxScrollback = Math.max(0, Math.trunc(maxScrollback));
          this.onTitleChange = onTitleChange;
          this._decoder = new TextDecoder("utf-8", { fatal: false });
          this.reset();
        }
        reset() {
          this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
          this.scrollback = [];
          this.cursorRow = 0;
          this.cursorCol = 0;
          this.cursorVisible = true;
          this.wrapPending = false;
          this.style = makeEmptyStyle();
          this.savedCursor = { row: 0, col: 0, style: makeEmptyStyle() };
          this.scrollTop = 0;
          this.scrollBottom = this.rows - 1;
          this.title = "";
          this._altBufferActive = false;
          this._primaryBackup = null;
          this._state = STATE_GROUND;
          this._csiBuffer = "";
          this._oscBuffer = "";
          this._decoder = new TextDecoder("utf-8", { fatal: false });
        }
        clear() {
          this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
          this.scrollback = [];
          this.cursorRow = 0;
          this.cursorCol = 0;
          this.wrapPending = false;
        }
        resize(nextCols, nextRows) {
          const cols = Math.max(2, Math.trunc(nextCols));
          const rows = Math.max(1, Math.trunc(nextRows));
          if (cols === this.cols && rows === this.rows) return;
          const nextGrid = Array.from({ length: rows }, (_, r) => {
            const row = makeRow(cols);
            if (r < this.grid.length) {
              const src = this.grid[r];
              const copyCols = Math.min(cols, src.length);
              for (let c = 0; c < copyCols; c += 1) {
                row[c] = { ...src[c] };
              }
            }
            return row;
          });
          if (rows < this.rows && this.cursorRow >= rows) {
            const overflow = this.cursorRow - rows + 1;
            for (let i = 0; i < overflow && i < this.grid.length; i += 1) {
              if (!this._altBufferActive) {
                this._pushScrollbackRow(this.grid[i]);
              }
            }
            for (let r = 0; r < rows; r += 1) {
              const srcIdx = r + overflow;
              const row = makeRow(cols);
              if (srcIdx < this.grid.length) {
                const src = this.grid[srcIdx];
                const copyCols = Math.min(cols, src.length);
                for (let c = 0; c < copyCols; c += 1) {
                  row[c] = { ...src[c] };
                }
              }
              nextGrid[r] = row;
            }
            this.cursorRow = rows - 1;
          }
          this.cols = cols;
          this.rows = rows;
          this.grid = nextGrid;
          this.cursorRow = Math.max(0, Math.min(rows - 1, this.cursorRow));
          this.cursorCol = Math.max(0, Math.min(cols - 1, this.cursorCol));
          this.scrollTop = 0;
          this.scrollBottom = rows - 1;
          this.wrapPending = false;
        }
        writeBytes(bytes) {
          const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
          if (u8.length === 0) return;
          const decoded = this._decoder.decode(u8, { stream: true });
          if (decoded) this.write(decoded);
        }
        writeBase64(b64) {
          if (!b64) return;
          this.writeBytes(decodeBase64Bytes(b64));
        }
        write(input) {
          const str = String(input ?? "");
          for (const ch of str) {
            const code = ch.codePointAt(0);
            this._processChar(ch, code);
          }
        }
        _processChar(ch, code) {
          switch (this._state) {
            case STATE_GROUND:
              this._handleGround(ch, code);
              break;
            case STATE_ESC:
              this._handleEsc(ch, code);
              break;
            case STATE_CSI:
              this._handleCsi(ch, code);
              break;
            case STATE_OSC:
              if (code === 7) {
                this._finishOsc();
                this._state = STATE_GROUND;
              } else if (code === 27) {
                this._state = STATE_OSC_ESC;
              } else if (this._oscBuffer.length < 4096) {
                this._oscBuffer += ch;
              }
              break;
            case STATE_OSC_ESC:
              if (ch === "\\") {
                this._finishOsc();
                this._state = STATE_GROUND;
              } else {
                this._finishOsc();
                this._state = STATE_ESC;
                this._handleEsc(ch, code);
              }
              break;
            case STATE_CHARSET:
              this._state = STATE_GROUND;
              break;
            default:
              this._state = STATE_GROUND;
              break;
          }
        }
        _handleGround(ch, code) {
          if (code === 27) {
            this._state = STATE_ESC;
            return;
          }
          if (code === 13) {
            this.cursorCol = 0;
            this.wrapPending = false;
            return;
          }
          if (code === 10 || code === 11 || code === 12) {
            this._lineFeed();
            return;
          }
          if (code === 8) {
            if (this.wrapPending) {
              this.wrapPending = false;
            } else if (this.cursorCol > 0) {
              this.cursorCol -= 1;
            }
            return;
          }
          if (code === 9) {
            this.wrapPending = false;
            const nextStop = (Math.floor(this.cursorCol / 8) + 1) * 8;
            this.cursorCol = Math.min(this.cols - 1, nextStop);
            return;
          }
          if (code < 32 || code === 127) {
            return;
          }
          if (this.wrapPending) {
            this.cursorCol = 0;
            this._lineFeed();
            this.wrapPending = false;
          }
          const row = this.grid[this.cursorRow];
          if (row && this.cursorCol < this.cols) {
            row[this.cursorCol] = {
              ch,
              fg: this.style.fg,
              bg: this.style.bg,
              bold: this.style.bold,
              dim: this.style.dim,
              underline: this.style.underline,
              inverse: this.style.inverse
            };
          }
          if (this.cursorCol + 1 >= this.cols) {
            this.wrapPending = true;
          } else {
            this.cursorCol += 1;
          }
        }
        _handleEsc(ch) {
          if (ch === "[") {
            this._csiBuffer = "";
            this._state = STATE_CSI;
            return;
          }
          if (ch === "]") {
            this._oscBuffer = "";
            this._state = STATE_OSC;
            return;
          }
          if (ch === "(" || ch === ")" || ch === "*" || ch === "+") {
            this._state = STATE_CHARSET;
            return;
          }
          if (ch === "7") {
            this.savedCursor = {
              row: this.cursorRow,
              col: this.cursorCol,
              style: cloneStyle(this.style)
            };
            this._state = STATE_GROUND;
            return;
          }
          if (ch === "8") {
            this.cursorRow = Math.min(this.rows - 1, Math.max(0, this.savedCursor.row));
            this.cursorCol = Math.min(this.cols - 1, Math.max(0, this.savedCursor.col));
            this.style = cloneStyle(this.savedCursor.style);
            this.wrapPending = false;
            this._state = STATE_GROUND;
            return;
          }
          if (ch === "D") {
            this._lineFeed();
            this._state = STATE_GROUND;
            return;
          }
          if (ch === "E") {
            this.cursorCol = 0;
            this._lineFeed();
            this._state = STATE_GROUND;
            return;
          }
          if (ch === "M") {
            this._reverseIndex();
            this._state = STATE_GROUND;
            return;
          }
          if (ch === "c") {
            this.reset();
            return;
          }
          this._state = STATE_GROUND;
        }
        _handleCsi(ch, code) {
          if (code === 27) {
            this._csiBuffer = "";
            this._state = STATE_ESC;
            return;
          }
          if (code >= 32 && code <= 63) {
            if (this._csiBuffer.length < 256) {
              this._csiBuffer += ch;
            }
            return;
          }
          if (code >= 64 && code <= 126) {
            const raw = this._csiBuffer;
            this._csiBuffer = "";
            this._state = STATE_GROUND;
            this._dispatchCsi(raw, ch);
            return;
          }
          if (code === 8 || code === 10 || code === 13) {
            this._handleGround(ch, code);
          }
        }
        _dispatchCsi(rawParams, finalCh) {
          let paramsPart = rawParams;
          let prefix = "";
          if (paramsPart.startsWith("?") || paramsPart.startsWith(">")) {
            prefix = paramsPart[0];
            paramsPart = paramsPart.slice(1);
          }
          paramsPart = paramsPart.replace(/[\x20-\x2f]+$/g, "");
          const parseNums = (defaultVal = 0) => {
            if (!paramsPart) return [];
            return paramsPart.split(";").map((tok) => {
              if (tok === "") return defaultVal;
              const n = Number.parseInt(tok, 10);
              return Number.isFinite(n) ? n : defaultVal;
            });
          };
          if (prefix === "?") {
            const modes = parseNums(0);
            const enable = finalCh === "h";
            const disable = finalCh === "l";
            if (enable || disable) {
              for (const mode of modes) {
                if (mode === 25) {
                  this.cursorVisible = enable;
                } else if (mode === 1049 || mode === 1047 || mode === 47) {
                  this._setAltScreen(enable);
                }
              }
            }
            return;
          }
          const nums = parseNums(0);
          const p1 = (def = 1) => Math.max(1, nums[0] || def);
          switch (finalCh) {
            case "A": {
              this.wrapPending = false;
              this.cursorRow = Math.max(0, this.cursorRow - p1(1));
              break;
            }
            case "B": {
              this.wrapPending = false;
              this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p1(1));
              break;
            }
            case "C": {
              this.wrapPending = false;
              this.cursorCol = Math.min(this.cols - 1, this.cursorCol + p1(1));
              break;
            }
            case "D": {
              this.wrapPending = false;
              this.cursorCol = Math.max(0, this.cursorCol - p1(1));
              break;
            }
            case "E": {
              this.wrapPending = false;
              this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p1(1));
              this.cursorCol = 0;
              break;
            }
            case "F": {
              this.wrapPending = false;
              this.cursorRow = Math.max(0, this.cursorRow - p1(1));
              this.cursorCol = 0;
              break;
            }
            case "G":
            case "`": {
              this.wrapPending = false;
              this.cursorCol = Math.min(this.cols - 1, Math.max(0, p1(1) - 1));
              break;
            }
            case "d": {
              this.wrapPending = false;
              this.cursorRow = Math.min(this.rows - 1, Math.max(0, p1(1) - 1));
              break;
            }
            case "H":
            case "f": {
              this.wrapPending = false;
              const row1 = Math.max(1, nums[0] || 1);
              const col1 = Math.max(1, nums[1] || 1);
              this.cursorRow = Math.min(this.rows - 1, row1 - 1);
              this.cursorCol = Math.min(this.cols - 1, col1 - 1);
              break;
            }
            case "J": {
              this.wrapPending = false;
              this._eraseInDisplay(nums[0] || 0);
              break;
            }
            case "K": {
              this.wrapPending = false;
              this._eraseInLine(nums[0] || 0);
              break;
            }
            case "X": {
              const count = p1(1);
              const row = this.grid[this.cursorRow];
              for (let c = this.cursorCol; c < Math.min(this.cols, this.cursorCol + count); c += 1) {
                row[c] = makeBlankCell(this.style);
              }
              break;
            }
            case "P": {
              const count = p1(1);
              const row = this.grid[this.cursorRow];
              row.splice(this.cursorCol, count);
              while (row.length < this.cols) {
                row.push(makeBlankCell(this.style));
              }
              break;
            }
            case "@": {
              const count = p1(1);
              const row = this.grid[this.cursorRow];
              const blanks = Array.from({ length: count }, () => makeBlankCell(this.style));
              row.splice(this.cursorCol, 0, ...blanks);
              row.length = this.cols;
              break;
            }
            case "L": {
              const count = p1(1);
              if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
                for (let i = 0; i < count; i += 1) {
                  this.grid.splice(this.scrollBottom, 1);
                  this.grid.splice(this.cursorRow, 0, makeRow(this.cols, this.style));
                }
              }
              break;
            }
            case "M": {
              const count = p1(1);
              if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
                for (let i = 0; i < count; i += 1) {
                  this.grid.splice(this.cursorRow, 1);
                  this.grid.splice(this.scrollBottom, 0, makeRow(this.cols, this.style));
                }
              }
              break;
            }
            case "S": {
              const count = p1(1);
              for (let i = 0; i < count; i += 1) {
                this._scrollRegionUp();
              }
              break;
            }
            case "T": {
              const count = p1(1);
              for (let i = 0; i < count; i += 1) {
                this._scrollRegionDown();
              }
              break;
            }
            case "r": {
              const top = Math.max(1, nums[0] || 1) - 1;
              const bottom = Math.min(this.rows, nums[1] || this.rows) - 1;
              if (top < bottom) {
                this.scrollTop = top;
                this.scrollBottom = bottom;
                this.cursorRow = 0;
                this.cursorCol = 0;
                this.wrapPending = false;
              }
              break;
            }
            case "s": {
              this.savedCursor = {
                row: this.cursorRow,
                col: this.cursorCol,
                style: cloneStyle(this.style)
              };
              break;
            }
            case "u": {
              this.cursorRow = Math.min(this.rows - 1, Math.max(0, this.savedCursor.row));
              this.cursorCol = Math.min(this.cols - 1, Math.max(0, this.savedCursor.col));
              this.style = cloneStyle(this.savedCursor.style);
              this.wrapPending = false;
              break;
            }
            case "m": {
              this._applySgr(paramsPart);
              break;
            }
            default:
              break;
          }
        }
        _applySgr(paramsPart) {
          if (!paramsPart) {
            this.style = makeEmptyStyle();
            return;
          }
          const normalized = paramsPart.replace(/::/g, ":").replace(/:/g, ";");
          const tokens = normalized.split(";").map((t) => {
            if (t === "") return 0;
            const n = Number.parseInt(t, 10);
            return Number.isFinite(n) ? n : 0;
          });
          for (let i = 0; i < tokens.length; i += 1) {
            const code = tokens[i];
            if (code === 0) {
              this.style = makeEmptyStyle();
            } else if (code === 1) {
              this.style.bold = true;
            } else if (code === 2) {
              this.style.dim = true;
            } else if (code === 4) {
              this.style.underline = true;
            } else if (code === 7) {
              this.style.inverse = true;
            } else if (code === 22) {
              this.style.bold = false;
              this.style.dim = false;
            } else if (code === 24) {
              this.style.underline = false;
            } else if (code === 27) {
              this.style.inverse = false;
            } else if (code >= 30 && code <= 37) {
              this.style.fg = ANSI_16_PALETTE[code - 30];
            } else if (code === 39) {
              this.style.fg = null;
            } else if (code >= 40 && code <= 47) {
              this.style.bg = ANSI_16_PALETTE[code - 40];
            } else if (code === 49) {
              this.style.bg = null;
            } else if (code >= 90 && code <= 97) {
              this.style.fg = ANSI_16_PALETTE[8 + (code - 90)];
            } else if (code >= 100 && code <= 107) {
              this.style.bg = ANSI_16_PALETTE[8 + (code - 100)];
            } else if (code === 38 || code === 48) {
              const isFg = code === 38;
              const mode = tokens[i + 1];
              if (mode === 5 && i + 2 < tokens.length) {
                const hex = ansi256ToHex(tokens[i + 2]);
                if (hex) {
                  if (isFg) this.style.fg = hex;
                  else this.style.bg = hex;
                }
                i += 2;
              } else if (mode === 2 && i + 4 < tokens.length) {
                const hex = rgbToHex(tokens[i + 2], tokens[i + 3], tokens[i + 4]);
                if (isFg) this.style.fg = hex;
                else this.style.bg = hex;
                i += 4;
              }
            }
          }
        }
        _finishOsc() {
          const raw = this._oscBuffer;
          this._oscBuffer = "";
          const semi = raw.indexOf(";");
          if (semi < 0) return;
          const cmd = raw.slice(0, semi).trim();
          const payload = raw.slice(semi + 1);
          if (cmd === "0" || cmd === "1" || cmd === "2") {
            this.title = payload;
            if (typeof this.onTitleChange === "function") {
              this.onTitleChange(payload);
            }
          }
        }
        _setAltScreen(enable) {
          if (enable && !this._altBufferActive) {
            this._primaryBackup = {
              grid: this.grid.map((r) => r.map((cell) => ({ ...cell }))),
              cursorRow: this.cursorRow,
              cursorCol: this.cursorCol,
              style: cloneStyle(this.style),
              scrollTop: this.scrollTop,
              scrollBottom: this.scrollBottom
            };
            this._altBufferActive = true;
            this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
            this.cursorRow = 0;
            this.cursorCol = 0;
            this.scrollTop = 0;
            this.scrollBottom = this.rows - 1;
            this.wrapPending = false;
          } else if (!enable && this._altBufferActive) {
            this._altBufferActive = false;
            if (this._primaryBackup) {
              this.cursorRow = Math.min(this.rows - 1, this._primaryBackup.cursorRow);
              this.cursorCol = Math.min(this.cols - 1, this._primaryBackup.cursorCol);
              this.style = cloneStyle(this._primaryBackup.style);
              this.grid = this._primaryBackup.grid;
              this._primaryBackup = null;
              this.resize(this.cols, this.rows);
            }
            this.scrollTop = 0;
            this.scrollBottom = this.rows - 1;
            this.wrapPending = false;
          }
        }
        _eraseInDisplay(mode) {
          if (mode === 2 || mode === 3) {
            for (let r = 0; r < this.rows; r += 1) {
              this.grid[r] = makeRow(this.cols, this.style);
            }
            if (mode === 3) {
              this.scrollback = [];
            }
            return;
          }
          if (mode === 0) {
            this._eraseInLine(0);
            for (let r = this.cursorRow + 1; r < this.rows; r += 1) {
              this.grid[r] = makeRow(this.cols, this.style);
            }
            return;
          }
          if (mode === 1) {
            for (let r = 0; r < this.cursorRow; r += 1) {
              this.grid[r] = makeRow(this.cols, this.style);
            }
            this._eraseInLine(1);
          }
        }
        _eraseInLine(mode) {
          const row = this.grid[this.cursorRow];
          if (!row) return;
          if (mode === 0) {
            for (let c = this.cursorCol; c < this.cols; c += 1) {
              row[c] = makeBlankCell(this.style);
            }
          } else if (mode === 1) {
            for (let c = 0; c <= this.cursorCol && c < this.cols; c += 1) {
              row[c] = makeBlankCell(this.style);
            }
          } else if (mode === 2) {
            for (let c = 0; c < this.cols; c += 1) {
              row[c] = makeBlankCell(this.style);
            }
          }
        }
        _lineFeed() {
          this.wrapPending = false;
          if (this.cursorRow === this.scrollBottom) {
            this._scrollRegionUp();
          } else if (this.cursorRow < this.rows - 1) {
            this.cursorRow += 1;
          }
        }
        _reverseIndex() {
          this.wrapPending = false;
          if (this.cursorRow === this.scrollTop) {
            this._scrollRegionDown();
          } else if (this.cursorRow > 0) {
            this.cursorRow -= 1;
          }
        }
        _scrollRegionUp() {
          const [evicted] = this.grid.splice(this.scrollTop, 1);
          if (this.scrollTop === 0 && !this._altBufferActive && evicted) {
            this._pushScrollbackRow(evicted);
          }
          this.grid.splice(this.scrollBottom, 0, makeRow(this.cols, this.style));
        }
        _scrollRegionDown() {
          this.grid.splice(this.scrollBottom, 1);
          this.grid.splice(this.scrollTop, 0, makeRow(this.cols, this.style));
        }
        _pushScrollbackRow(row) {
          if (this.maxScrollback <= 0) return;
          this.scrollback.push(row.map((cell) => ({ ...cell })));
          if (this.scrollback.length > this.maxScrollback) {
            const excess = this.scrollback.length - this.maxScrollback;
            this.scrollback.splice(0, excess);
          }
        }
        getCell(row, col) {
          const r = this.grid[row];
          if (!r || !r[col]) return null;
          return { ...r[col] };
        }
        getLineText(rowIndex, { trimRight = true } = {}) {
          const row = this.grid[rowIndex];
          if (!row) return "";
          const raw = row.map((c) => c.ch).join("");
          return trimRight ? raw.replace(/\s+$/g, "") : raw;
        }
        toPlainText({ includeScrollback = false, trimRight = true } = {}) {
          const rows = includeScrollback ? [...this.scrollback, ...this.grid] : this.grid;
          const lines = rows.map((row) => {
            const s = row.map((c) => c.ch).join("");
            return trimRight ? s.replace(/\s+$/g, "") : s;
          });
          while (lines.length > 1 && lines[lines.length - 1] === "") {
            lines.pop();
          }
          return lines.join("\n");
        }
        toHtml({ includeCursor = true, includeScrollback = true } = {}) {
          const parts = [];
          if (includeScrollback && !this._altBufferActive && this.scrollback.length > 0) {
            for (let i = 0; i < this.scrollback.length; i += 1) {
              parts.push(
                `<div class="hl-term-line hl-term-line-scrollback">${renderRowSpans(this.scrollback[i], -1)}</div>`
              );
            }
          }
          for (let r = 0; r < this.grid.length; r += 1) {
            const cursorCol = includeCursor && this.cursorVisible && r === this.cursorRow ? this.cursorCol : -1;
            parts.push(`<div class="hl-term-line">${renderRowSpans(this.grid[r], cursorCol)}</div>`);
          }
          return parts.join("");
        }
      };
      TerminalLensView = class {
        constructor({
          container,
          bubble,
          snapshot = null,
          rpc,
          subscribe = null,
          initialCols = 100,
          initialRows = 30
        }) {
          this.container = container;
          this.bubble = bubble || {};
          this.snapshot = snapshot;
          this.rpc = rpc;
          this.subscribe = subscribe;
          this.ptyId = null;
          this.workspaceDir = this.bubble.workspace_dir || "";
          this.alive = false;
          this.exitCode = null;
          this.lastSeqBytes = 0;
          this._destroyed = false;
          this._unsubscribe = null;
          this._resizeObserver = null;
          this._renderQueued = false;
          this.screen = new Vt100Screen({
            cols: initialCols,
            rows: initialRows,
            maxScrollback: 2e3,
            onTitleChange: () => this._updateHeader()
          });
          this._mountDom();
        }
        _mountDom() {
          this.container.innerHTML = "";
          const root = this.container.ownerDocument.createElement("div");
          root.className = "hl-terminal-lens";
          root.dataset.bubbleId = this.bubble.bubble_id || "";
          const toolbar = this.container.ownerDocument.createElement("div");
          toolbar.className = "hl-terminal-toolbar";
          const meta = this.container.ownerDocument.createElement("div");
          meta.className = "hl-terminal-meta";
          this.statusDotEl = this.container.ownerDocument.createElement("span");
          this.statusDotEl.className = "hl-dot";
          this.ptyBadgeEl = this.container.ownerDocument.createElement("span");
          this.ptyBadgeEl.className = "hl-badge";
          this.ptyBadgeEl.append(this.statusDotEl);
          this.ptyIdTextEl = this.container.ownerDocument.createElement("span");
          this.ptyIdTextEl.textContent = "pty:connecting\u2026";
          this.ptyBadgeEl.append(this.ptyIdTextEl);
          this.dimsBadgeEl = this.container.ownerDocument.createElement("span");
          this.dimsBadgeEl.className = "hl-badge";
          this.dimsBadgeEl.textContent = `${this.screen.cols}\xD7${this.screen.rows}`;
          this.cwdEl = this.container.ownerDocument.createElement("span");
          this.cwdEl.className = "hl-terminal-cwd";
          this.cwdEl.textContent = this.workspaceDir || "~";
          this.cwdEl.title = this.workspaceDir || "";
          this.titleEl = this.container.ownerDocument.createElement("span");
          this.titleEl.className = "hl-terminal-title";
          meta.append(this.ptyBadgeEl, this.dimsBadgeEl, this.cwdEl, this.titleEl);
          const actions = this.container.ownerDocument.createElement("div");
          actions.className = "hl-terminal-actions";
          this.clearBtn = this.container.ownerDocument.createElement("button");
          this.clearBtn.type = "button";
          this.clearBtn.className = "hl-btn";
          this.clearBtn.dataset.action = "clear";
          this.clearBtn.textContent = "Clear";
          this.clearBtn.addEventListener("click", () => {
            this.screen.clear();
            this._renderScreen();
            this.viewportEl.focus();
          });
          this.reconnectBtn = this.container.ownerDocument.createElement("button");
          this.reconnectBtn.type = "button";
          this.reconnectBtn.className = "hl-btn hl-btn-primary";
          this.reconnectBtn.dataset.action = "reconnect";
          this.reconnectBtn.textContent = "Reconnect";
          this.reconnectBtn.addEventListener("click", () => {
            this.connect({ forceOpen: true });
            this.viewportEl.focus();
          });
          actions.append(this.clearBtn, this.reconnectBtn);
          toolbar.append(meta, actions);
          this.viewportEl = this.container.ownerDocument.createElement("div");
          this.viewportEl.className = "hl-terminal-viewport";
          this.viewportEl.tabIndex = 0;
          this.viewportEl.setAttribute("role", "textbox");
          this.viewportEl.setAttribute("aria-multiline", "true");
          this.viewportEl.setAttribute("aria-label", "Bubble VT100 Terminal");
          this.measureEl = this.container.ownerDocument.createElement("span");
          this.measureEl.className = "hl-terminal-measure";
          this.measureEl.textContent = "MMMMMMMMMM";
          this.screenPreEl = this.container.ownerDocument.createElement("pre");
          this.screenPreEl.className = "hl-terminal-screen";
          this.viewportEl.append(this.measureEl, this.screenPreEl);
          this.statusLineEl = this.container.ownerDocument.createElement("div");
          this.statusLineEl.className = "hl-terminal-statusline";
          this.statusTextEl = this.container.ownerDocument.createElement("span");
          this.statusTextEl.textContent = "VT100 / UTF-8 \xB7 2,000-line scrollback";
          this.hintEl = this.container.ownerDocument.createElement("span");
          this.hintEl.textContent = "Ctrl+C SIGINT \xB7 Ctrl+D EOF \xB7 Ctrl+L Clear \xB7 Paste enabled";
          this.statusLineEl.append(this.statusTextEl, this.hintEl);
          root.append(toolbar, this.viewportEl, this.statusLineEl);
          this.container.append(root);
          this.rootEl = root;
          this._onKeyDown = (ev) => this.handleKeyDown(ev);
          this._onPaste = (ev) => this.handlePaste(ev);
          this.viewportEl.addEventListener("keydown", this._onKeyDown);
          this.viewportEl.addEventListener("paste", this._onPaste);
          this.viewportEl.addEventListener("mousedown", () => {
            this.viewportEl.focus();
          });
          if (typeof ResizeObserver === "function") {
            this._resizeObserver = new ResizeObserver(() => {
              this._syncViewportDimensions();
            });
            this._resizeObserver.observe(this.viewportEl);
          }
          if (typeof this.subscribe === "function") {
            this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
          }
          this._renderScreen();
        }
        async connect({ forceOpen = false } = {}) {
          if (this._destroyed || typeof this.rpc !== "function") return null;
          const measured = this._measureColsRows();
          if (measured) {
            this.screen.resize(measured.cols, measured.rows);
          }
          let targetPtyId = null;
          if (!forceOpen && Array.isArray(this.snapshot?.ptys) && this.bubble?.bubble_id) {
            const existingAlive = [...this.snapshot.ptys].reverse().find((p) => p.bubble_id === this.bubble.bubble_id && p.alive);
            if (existingAlive) {
              targetPtyId = existingAlive.pty_id;
              this.workspaceDir = existingAlive.cwd || this.workspaceDir;
            }
          }
          this.lastSeqBytes = 0;
          this.screen.reset();
          this.screen.onTitleChange = () => this._updateHeader();
          try {
            if (!targetPtyId) {
              const opened = await this.rpc("minosd.pty.open", {
                bubble_id: this.bubble.bubble_id,
                cols: this.screen.cols,
                rows: this.screen.rows
              });
              if (this._destroyed) return null;
              targetPtyId = opened?.pty_id ?? opened?.pty?.pty_id ?? null;
              this.workspaceDir = opened?.workspace_dir ?? opened?.pty?.cwd ?? this.bubble.workspace_dir ?? this.workspaceDir;
              const serverCols = opened?.cols ?? opened?.pty?.size?.cols;
              const serverRows = opened?.rows ?? opened?.pty?.size?.rows;
              if (serverCols && serverRows && !measured) {
                this.screen.resize(serverCols, serverRows);
              }
            }
            this.ptyId = targetPtyId;
            this.alive = Boolean(targetPtyId);
            this.exitCode = null;
            this._updateHeader();
            if (targetPtyId) {
              const hist = await this.rpc("minosd.pty.history", { pty_id: targetPtyId });
              if (this._destroyed) return null;
              const b64 = hist?.data_b64 || "";
              const endSeq = hist?.end_seq_bytes ?? hist?.seq_bytes ?? 0;
              if (typeof hist?.alive === "boolean") {
                this.alive = hist.alive;
              }
              if (hist?.exit_code !== void 0 && hist?.exit_code !== null) {
                this.exitCode = hist.exit_code;
              }
              if (b64) {
                this.screen.writeBase64(b64);
              }
              if (typeof endSeq === "number" && endSeq > this.lastSeqBytes) {
                this.lastSeqBytes = endSeq;
              }
              this._updateHeader();
              this._renderScreen({ scrollToBottom: true });
            }
            return this.ptyId;
          } catch (err) {
            if (!this._destroyed) {
              this.alive = false;
              this.statusTextEl.textContent = `PTY error: ${err?.message || String(err)}`;
              this._updateHeader();
            }
            return null;
          }
        }
        handleDaemonEvent(ev) {
          if (this._destroyed || !ev || !this.ptyId) return;
          const kind = ev.type || ev.event || ev.params?.event;
          if (kind !== "pty.output") return;
          const ptyId = ev.pty_id ?? ev.data?.pty_id ?? ev.params?.data?.pty_id;
          if (ptyId !== this.ptyId) return;
          const seqBytes = ev.seq_bytes ?? ev.data?.seq_bytes ?? ev.params?.data?.seq_bytes;
          if (typeof seqBytes === "number" && this.lastSeqBytes > 0 && seqBytes <= this.lastSeqBytes) {
            return;
          }
          if (typeof seqBytes === "number") {
            this.lastSeqBytes = seqBytes;
          }
          const b64 = ev.data_b64 ?? ev.data?.data_b64 ?? ev.params?.data?.data_b64;
          if (typeof b64 === "string" && b64.length > 0) {
            this.screen.writeBase64(b64);
            this._scheduleRender();
          } else {
            const text = ev.text ?? ev.data?.text ?? ev.params?.data?.text;
            if (typeof text === "string" && text.length > 0) {
              this.screen.write(text);
              this._scheduleRender();
            }
          }
        }
        handleKeyDown(ev) {
          const seq = encodeTerminalKeyEvent(ev);
          if (seq === null) return false;
          if (typeof ev.preventDefault === "function") ev.preventDefault();
          if (typeof ev.stopPropagation === "function") ev.stopPropagation();
          this.sendRawInput(seq);
          return true;
        }
        handlePaste(ev) {
          const pasted = ev?.clipboardData?.getData?.("text/plain") ?? ev?.clipboardData?.getData?.("text");
          if (!pasted) return false;
          if (typeof ev.preventDefault === "function") ev.preventDefault();
          const normalized = pasted.replace(/\r?\n/g, "\r");
          this.sendRawInput(normalized);
          return true;
        }
        async sendRawInput(textOrBytes) {
          if (this._destroyed || !this.ptyId || typeof this.rpc !== "function") return;
          const dataB64 = textOrBytes instanceof Uint8Array ? encodeBase64Bytes(textOrBytes) : encodeBase64Utf82(textOrBytes);
          try {
            await this.rpc("minosd.pty.input", {
              pty_id: this.ptyId,
              data_b64: dataB64
            });
          } catch (err) {
            if (!this._destroyed) {
              this.statusTextEl.textContent = `Input failed: ${err?.message || String(err)}`;
            }
          }
        }
        _measureColsRows() {
          if (!this.viewportEl || !this.measureEl) return null;
          const vpWidth = this.viewportEl.clientWidth;
          const vpHeight = this.viewportEl.clientHeight;
          if (!vpWidth || !vpHeight) return null;
          const mRect = this.measureEl.getBoundingClientRect?.();
          const charW = mRect && mRect.width > 0 ? mRect.width / 10 : 7.6;
          const charH = mRect && mRect.height > 0 ? mRect.height : 18;
          const availW = Math.max(80, vpWidth - 24);
          const availH = Math.max(54, vpHeight - 20);
          const cols = Math.max(20, Math.min(320, Math.floor(availW / charW)));
          const rows = Math.max(6, Math.min(140, Math.floor(availH / charH)));
          return { cols, rows };
        }
        async _syncViewportDimensions() {
          if (this._destroyed) return;
          const measured = this._measureColsRows();
          if (!measured) return;
          if (measured.cols === this.screen.cols && measured.rows === this.screen.rows) return;
          await this.resizeTerminal(measured.cols, measured.rows);
        }
        async resizeTerminal(cols, rows) {
          const nextCols = Math.max(2, Math.trunc(cols));
          const nextRows = Math.max(1, Math.trunc(rows));
          this.screen.resize(nextCols, nextRows);
          this._updateHeader();
          this._renderScreen();
          if (this.ptyId && typeof this.rpc === "function") {
            try {
              await this.rpc("minosd.pty.resize", {
                pty_id: this.ptyId,
                cols: nextCols,
                rows: nextRows
              });
            } catch {
            }
          }
        }
        _updateHeader() {
          if (this._destroyed) return;
          this.ptyIdTextEl.textContent = this.ptyId || "pty:offline";
          this.statusDotEl.className = this.alive ? "hl-dot hl-dot-alive" : "hl-dot hl-dot-dead";
          this.dimsBadgeEl.textContent = `${this.screen.cols}\xD7${this.screen.rows}`;
          this.cwdEl.textContent = this.workspaceDir || "~";
          this.cwdEl.title = this.workspaceDir || "";
          this.titleEl.textContent = this.screen.title ? `\xB7 ${this.screen.title}` : "";
          if (this.exitCode !== null) {
            this.statusTextEl.textContent = `Process exited (${this.exitCode}) \xB7 Click Reconnect for new shell`;
          }
        }
        _scheduleRender() {
          if (this._renderQueued || this._destroyed) return;
          this._renderQueued = true;
          const flush = () => {
            this._renderQueued = false;
            if (!this._destroyed) {
              this._renderScreen({ scrollToBottom: true });
            }
          };
          if (typeof requestAnimationFrame === "function") {
            requestAnimationFrame(flush);
          } else {
            queueMicrotask(flush);
          }
        }
        _renderScreen({ scrollToBottom = false } = {}) {
          if (this._destroyed || !this.screenPreEl) return;
          const nearBottom = scrollToBottom || this.viewportEl.scrollHeight - this.viewportEl.scrollTop - this.viewportEl.clientHeight < 36;
          this.screenPreEl.innerHTML = this.screen.toHtml({
            includeCursor: true,
            includeScrollback: true
          });
          if (nearBottom) {
            this.viewportEl.scrollTop = this.viewportEl.scrollHeight;
          }
        }
        focus() {
          this.viewportEl?.focus?.();
        }
        destroy() {
          if (this._destroyed) return;
          this._destroyed = true;
          if (typeof this._unsubscribe === "function") {
            this._unsubscribe();
            this._unsubscribe = null;
          }
          if (this._resizeObserver) {
            this._resizeObserver.disconnect();
            this._resizeObserver = null;
          }
          if (this.viewportEl) {
            this.viewportEl.removeEventListener("keydown", this._onKeyDown);
            this.viewportEl.removeEventListener("paste", this._onPaste);
          }
        }
      };
    }
  });

  // minos/apps/agentshell/src/hood-latch/trace-inspector.js
  function inferModelTierForFocus(focusPct) {
    const pct = Math.max(0, Math.min(100, Math.round(Number(focusPct) || 0)));
    if (pct === 0) return "suspended";
    if (pct <= 14) return "local";
    if (pct <= 39) return "fast";
    return "frontier";
  }
  function filterTraceEvents(events, { activeKinds = null, query = "" } = {}) {
    const list = Array.isArray(events) ? events : [];
    const kindSet = activeKinds instanceof Set ? activeKinds : Array.isArray(activeKinds) ? new Set(activeKinds) : null;
    const restrictKinds = kindSet && kindSet.size > 0 && kindSet.size < TRACE_EVENT_KINDS.length;
    const trimmedQuery = String(query || "").trim().toLowerCase();
    return list.filter((ev) => {
      if (!ev || typeof ev !== "object") return false;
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
        ev.payload !== void 0 ? safeJsonStringify(ev.payload) : ""
      ];
      return haystacks.some((part) => String(part || "").toLowerCase().includes(trimmedQuery));
    });
  }
  function computeTraceSummary(events) {
    const list = Array.isArray(events) ? events : [];
    let tokensIn = 0;
    let tokensOut = 0;
    let totalDurationMs = 0;
    let turnEnds = 0;
    let toolCalls = 0;
    const byKind = Object.fromEntries(TRACE_EVENT_KINDS.map((k) => [k, 0]));
    for (const ev of list) {
      if (!ev || typeof ev !== "object") continue;
      if (ev.kind && Object.prototype.hasOwnProperty.call(byKind, ev.kind)) {
        byKind[ev.kind] += 1;
      }
      if (ev.kind === "turn.end") turnEnds += 1;
      if (ev.kind === "tool.call") toolCalls += 1;
      if (typeof ev.tokens_in === "number" && Number.isFinite(ev.tokens_in)) {
        tokensIn += ev.tokens_in;
      }
      if (typeof ev.tokens_out === "number" && Number.isFinite(ev.tokens_out)) {
        tokensOut += ev.tokens_out;
      }
      if (typeof ev.duration_ms === "number" && Number.isFinite(ev.duration_ms)) {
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
      byKind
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
    if (!timestampMs || !Number.isFinite(timestampMs)) return "--:--:--";
    const d = new Date(timestampMs);
    const pad = (n, len = 2) => String(n).padStart(len, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
  }
  function kindCssClass(kind) {
    return `hl-kind-${String(kind || "unknown").replace(/[^a-z0-9]+/gi, "-").toLowerCase()}`;
  }
  function renderTraceLens({
    container,
    bubble,
    snapshot = null,
    rpc,
    subscribe = null,
    limit = 200
  }) {
    const view = new TraceInspectorView({
      container,
      bubble,
      snapshot,
      rpc,
      subscribe,
      limit
    });
    const readyPromise = view.loadHistory();
    const cleanup = () => view.destroy();
    cleanup.view = view;
    cleanup.ready = readyPromise;
    return cleanup;
  }
  var TRACE_EVENT_KINDS, HARNESS_KINDS, TraceInspectorView;
  var init_trace_inspector = __esm({
    "minos/apps/agentshell/src/hood-latch/trace-inspector.js"() {
      TRACE_EVENT_KINDS = [
        "turn.start",
        "thought.delta",
        "message.delta",
        "tool.call",
        "tool.result",
        "approval.requested",
        "ui.adapted",
        "turn.end"
      ];
      HARNESS_KINDS = [
        "claude-code",
        "codex",
        "gemini",
        "dsh",
        "opencode",
        "mock"
      ];
      TraceInspectorView = class {
        constructor({ container, bubble, snapshot = null, rpc, subscribe = null, limit = 200 }) {
          this.container = container;
          this.bubble = bubble || {};
          this.snapshot = snapshot;
          this.rpc = rpc;
          this.subscribe = subscribe;
          this.limit = limit;
          this.events = [];
          this._seenSeqs = /* @__PURE__ */ new Set();
          this.activeKinds = new Set(TRACE_EVENT_KINDS);
          this.searchQuery = "";
          this.expandedSeqs = /* @__PURE__ */ new Set();
          this.currentHarness = this.bubble.harness || "claude-code";
          this.currentFocusPct = typeof this.bubble.focus_pct === "number" ? this.bubble.focus_pct : 60;
          this.currentModelTier = this.bubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
          this.statusBannerText = "";
          this.statusBannerError = false;
          this._destroyed = false;
          this._unsubscribe = null;
          this._mountDom();
        }
        _mountDom() {
          const doc = this.container.ownerDocument;
          this.container.innerHTML = "";
          const root = doc.createElement("div");
          root.className = "hl-trace-lens";
          root.dataset.bubbleId = this.bubble.bubble_id || "";
          const hotswapBar = doc.createElement("div");
          hotswapBar.className = "hl-hotswap-bar";
          const harnessGroup = doc.createElement("div");
          harnessGroup.className = "hl-hotswap-group";
          const harnessLabel = doc.createElement("span");
          harnessLabel.className = "hl-hotswap-label";
          harnessLabel.textContent = "Harness Hot-Swap";
          this.segmentedEl = doc.createElement("div");
          this.segmentedEl.className = "hl-harness-segmented";
          this.segmentedEl.setAttribute("role", "radiogroup");
          this.segmentedEl.setAttribute("aria-label", "Active Harness");
          this.harnessButtons = /* @__PURE__ */ new Map();
          for (const hk of HARNESS_KINDS) {
            const btn = doc.createElement("button");
            btn.type = "button";
            btn.className = "hl-harness-pill";
            btn.dataset.harness = hk;
            btn.textContent = hk;
            btn.addEventListener("click", () => {
              this.switchHarness({ harness: hk, focusPct: this.currentFocusPct });
            });
            this.harnessButtons.set(hk, btn);
            this.segmentedEl.append(btn);
          }
          harnessGroup.append(harnessLabel, this.segmentedEl);
          const focusGroup = doc.createElement("div");
          focusGroup.className = "hl-hotswap-group hl-focus-control";
          const focusLabel = doc.createElement("span");
          focusLabel.className = "hl-hotswap-label";
          focusLabel.textContent = "Focus";
          this.focusSliderEl = doc.createElement("input");
          this.focusSliderEl.type = "range";
          this.focusSliderEl.className = "hl-focus-slider";
          this.focusSliderEl.min = "0";
          this.focusSliderEl.max = "100";
          this.focusSliderEl.step = "1";
          this.focusSliderEl.value = String(this.currentFocusPct);
          this.focusSliderEl.setAttribute("aria-label", "Bubble Focus Percentage");
          this.focusValueEl = doc.createElement("span");
          this.focusValueEl.textContent = `${this.currentFocusPct}%`;
          this.tierPillEl = doc.createElement("span");
          this.tierPillEl.className = `hl-tier-pill hl-tier-${this.currentModelTier}`;
          this.tierPillEl.textContent = this.currentModelTier;
          this.focusSliderEl.addEventListener("input", () => {
            const nextPct = Number.parseInt(this.focusSliderEl.value, 10) || 0;
            this.currentFocusPct = nextPct;
            this.currentModelTier = inferModelTierForFocus(nextPct);
            this._syncHotSwapControls();
          });
          this.focusSliderEl.addEventListener("change", () => {
            const nextPct = Number.parseInt(this.focusSliderEl.value, 10) || 0;
            this.switchHarness({ harness: this.currentHarness, focusPct: nextPct });
          });
          focusGroup.append(focusLabel, this.focusSliderEl, this.focusValueEl, this.tierPillEl);
          hotswapBar.append(harnessGroup, focusGroup);
          const summaryBar = doc.createElement("div");
          summaryBar.className = "hl-trace-summary";
          this.metricsEl = doc.createElement("div");
          this.metricsEl.className = "hl-trace-metrics";
          const summaryActions = doc.createElement("div");
          summaryActions.className = "hl-hotswap-group";
          this.statusEl = doc.createElement("span");
          this.statusEl.className = "hl-badge";
          this.statusEl.textContent = "live";
          this.refreshBtn = doc.createElement("button");
          this.refreshBtn.type = "button";
          this.refreshBtn.className = "hl-btn";
          this.refreshBtn.dataset.action = "refresh-trace";
          this.refreshBtn.textContent = "Refresh";
          this.refreshBtn.addEventListener("click", () => {
            this.loadHistory();
          });
          summaryActions.append(this.statusEl, this.refreshBtn);
          summaryBar.append(this.metricsEl, summaryActions);
          const filtersBox = doc.createElement("div");
          filtersBox.className = "hl-trace-filters";
          this.chipsRowEl = doc.createElement("div");
          this.chipsRowEl.className = "hl-trace-chips";
          const searchRow = doc.createElement("div");
          searchRow.className = "hl-trace-search-row";
          this.searchInputEl = doc.createElement("input");
          this.searchInputEl.type = "search";
          this.searchInputEl.className = "hl-input";
          this.searchInputEl.placeholder = "Search trace summary, tool name, harness, or JSON payload\u2026";
          this.searchInputEl.addEventListener("input", () => {
            this.searchQuery = this.searchInputEl.value;
            this._renderEventsList();
            this._renderSummaryMetrics();
          });
          const resetFiltersBtn = doc.createElement("button");
          resetFiltersBtn.type = "button";
          resetFiltersBtn.className = "hl-btn";
          resetFiltersBtn.textContent = "Reset Filters";
          resetFiltersBtn.addEventListener("click", () => {
            this.activeKinds = new Set(TRACE_EVENT_KINDS);
            this.searchQuery = "";
            this.searchInputEl.value = "";
            this._renderFilterChips();
            this._renderSummaryMetrics();
            this._renderEventsList();
          });
          searchRow.append(this.searchInputEl, resetFiltersBtn);
          filtersBox.append(this.chipsRowEl, searchRow);
          this.listEl = doc.createElement("div");
          this.listEl.className = "hl-trace-list";
          root.append(hotswapBar, summaryBar, filtersBox, this.listEl);
          this.container.append(root);
          this.rootEl = root;
          this._syncHotSwapControls();
          this._renderFilterChips();
          this._renderSummaryMetrics();
          this._renderEventsList();
          if (typeof this.subscribe === "function") {
            this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
          }
        }
        async loadHistory() {
          if (this._destroyed || typeof this.rpc !== "function" || !this.bubble?.bubble_id) {
            return [];
          }
          try {
            const res = await this.rpc("minosd.trace.list", {
              bubble_id: this.bubble.bubble_id,
              limit: this.limit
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
          if (this._destroyed || typeof this.rpc !== "function" || !this.bubble?.bubble_id) {
            return null;
          }
          const clampedFocus = Math.max(0, Math.min(100, Math.round(Number(focusPct) ?? 0)));
          this.currentHarness = harness;
          this.currentFocusPct = clampedFocus;
          this.currentModelTier = inferModelTierForFocus(clampedFocus);
          this._syncHotSwapControls();
          this.statusEl.textContent = `switching \u2192 ${harness} (${clampedFocus}%)\u2026`;
          try {
            const res = await this.rpc("minosd.harness.switch", {
              bubble_id: this.bubble.bubble_id,
              harness,
              focus_pct: clampedFocus
            });
            if (this._destroyed) return res;
            const updatedBubble = res?.bubble;
            if (updatedBubble) {
              this.currentHarness = updatedBubble.harness || this.currentHarness;
              if (typeof updatedBubble.focus_pct === "number") {
                this.currentFocusPct = updatedBubble.focus_pct;
              }
              this.currentModelTier = updatedBubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
            } else if (res?.model_tier) {
              this.currentModelTier = res.model_tier;
            }
            this._syncHotSwapControls();
            this.statusEl.textContent = `${this.currentHarness} \xB7 ${this.currentModelTier}`;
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
          if (kind === "trace.event") {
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
          if (kind === "bubble.updated" || kind === "state.updated") {
            const updatedBubble = data?.bubble?.bubble_id === this.bubble?.bubble_id ? data.bubble : Array.isArray(data?.bubbles) ? data.bubbles.find((b) => b.bubble_id === this.bubble?.bubble_id) : null;
            if (updatedBubble) {
              this.currentHarness = updatedBubble.harness || this.currentHarness;
              if (typeof updatedBubble.focus_pct === "number") {
                this.currentFocusPct = updatedBubble.focus_pct;
              }
              this.currentModelTier = updatedBubble.model_tier || inferModelTierForFocus(this.currentFocusPct);
              this._syncHotSwapControls();
            }
          }
        }
        _appendEventInternal(traceEv) {
          if (!traceEv || typeof traceEv !== "object") return false;
          const seq = traceEv.seq;
          if (seq !== void 0 && seq !== null) {
            if (this._seenSeqs.has(seq)) return false;
            this._seenSeqs.add(seq);
          }
          this.events.push(traceEv);
          if (this.events.length > Math.max(this.limit * 3, 600)) {
            const removed = this.events.shift();
            if (removed?.seq !== void 0) {
              this._seenSeqs.delete(removed.seq);
            }
          }
          return true;
        }
        toggleKindFilter(kind) {
          if (!TRACE_EVENT_KINDS.includes(kind)) return;
          if (this.activeKinds.size === TRACE_EVENT_KINDS.length) {
            this.activeKinds = /* @__PURE__ */ new Set([kind]);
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
            btn.classList.toggle("is-active", active);
            btn.setAttribute("aria-checked", active ? "true" : "false");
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
          this.chipsRowEl.innerHTML = "";
          const allActive = this.activeKinds.size === TRACE_EVENT_KINDS.length;
          const allChip = doc.createElement("button");
          allChip.type = "button";
          allChip.className = `hl-chip${allActive ? " is-active" : ""}`;
          allChip.dataset.kind = "all";
          allChip.textContent = `All (${this.events.length})`;
          allChip.addEventListener("click", () => {
            this.activeKinds = new Set(TRACE_EVENT_KINDS);
            this._renderFilterChips();
            this._renderSummaryMetrics();
            this._renderEventsList();
          });
          this.chipsRowEl.append(allChip);
          for (const kind of TRACE_EVENT_KINDS) {
            const active = !allActive && this.activeKinds.has(kind);
            const chip = doc.createElement("button");
            chip.type = "button";
            chip.className = `hl-chip${active ? " is-active" : ""}`;
            chip.dataset.kind = kind;
            const count = summary.byKind[kind] || 0;
            chip.textContent = `${kind} (${count})`;
            chip.addEventListener("click", () => this.toggleKindFilter(kind));
            this.chipsRowEl.append(chip);
          }
        }
        _renderSummaryMetrics() {
          if (this._destroyed || !this.metricsEl) return;
          const filtered = this.getFilteredEvents();
          const totalSummary = computeTraceSummary(this.events);
          const shownSummary = computeTraceSummary(filtered);
          const doc = this.container.ownerDocument;
          this.metricsEl.innerHTML = "";
          const items = [
            ["Events", `${filtered.length}/${totalSummary.totalEvents}`],
            ["Tokens In", String(shownSummary.tokensIn)],
            ["Tokens Out", String(shownSummary.tokensOut)],
            ["Total Tokens", String(shownSummary.totalTokens)],
            ["Latency", `${shownSummary.totalDurationMs} ms`],
            ["Tool Calls", String(shownSummary.toolCalls)]
          ];
          for (const [label, val] of items) {
            const span = doc.createElement("span");
            span.className = "hl-trace-metric";
            const strong = doc.createElement("strong");
            strong.textContent = val;
            span.append(`${label}: `, strong);
            this.metricsEl.append(span);
          }
        }
        getFilteredEvents() {
          return filterTraceEvents(this.events, {
            activeKinds: this.activeKinds,
            query: this.searchQuery
          });
        }
        _renderEventsList({ stickToBottom = false } = {}) {
          if (this._destroyed || !this.listEl) return;
          const doc = this.container.ownerDocument;
          const wasNearBottom = stickToBottom && this.listEl.scrollHeight - this.listEl.scrollTop - this.listEl.clientHeight < 48;
          const filtered = this.getFilteredEvents();
          this.listEl.innerHTML = "";
          if (filtered.length === 0) {
            const empty = doc.createElement("div");
            empty.className = "hl-trace-empty";
            empty.textContent = this.events.length === 0 ? "No trace events recorded for this bubble yet." : "No trace events match the active filters.";
            this.listEl.append(empty);
            return;
          }
          for (let idx = 0; idx < filtered.length; idx += 1) {
            const ev = filtered[idx];
            const rowKey = ev.seq ?? `idx-${idx}`;
            const isExpanded = this.expandedSeqs.has(rowKey);
            const rowEl = doc.createElement("div");
            rowEl.className = "hl-trace-row";
            rowEl.dataset.seq = String(rowKey);
            rowEl.dataset.kind = ev.kind || "";
            const headerBtn = doc.createElement("button");
            headerBtn.type = "button";
            headerBtn.className = "hl-trace-row-header";
            headerBtn.setAttribute("aria-expanded", isExpanded ? "true" : "false");
            const seqEl = doc.createElement("span");
            seqEl.className = "hl-trace-seq";
            seqEl.textContent = `#${ev.seq ?? idx + 1}`;
            const kindEl = doc.createElement("span");
            kindEl.className = `hl-trace-kind ${kindCssClass(ev.kind)}`;
            kindEl.textContent = ev.kind || "event";
            const summaryEl = doc.createElement("span");
            summaryEl.className = "hl-trace-summary-text";
            summaryEl.textContent = ev.summary || "(no summary)";
            const metaEl = doc.createElement("span");
            metaEl.className = "hl-trace-row-meta";
            const metaBits = [];
            if (ev.harness) metaBits.push(ev.harness);
            if (typeof ev.duration_ms === "number") metaBits.push(`${ev.duration_ms}ms`);
            if (typeof ev.tokens_in === "number" || typeof ev.tokens_out === "number") {
              metaBits.push(`${ev.tokens_in || 0}\u2192${ev.tokens_out || 0} tok`);
            }
            metaBits.push(formatTimeOfDay(ev.timestamp_ms));
            metaBits.push(isExpanded ? "\u25BE" : "\u25B8");
            metaEl.textContent = metaBits.join(" \xB7 ");
            headerBtn.append(seqEl, kindEl, summaryEl, metaEl);
            headerBtn.addEventListener("click", () => {
              if (this.expandedSeqs.has(rowKey)) {
                this.expandedSeqs.delete(rowKey);
              } else {
                this.expandedSeqs.add(rowKey);
              }
              this._renderEventsList();
            });
            rowEl.append(headerBtn);
            if (isExpanded) {
              const payloadWrap = doc.createElement("div");
              payloadWrap.className = "hl-trace-payload";
              const payloadMeta = doc.createElement("div");
              payloadMeta.className = "hl-trace-payload-meta";
              const sessionInfo = doc.createElement("span");
              sessionInfo.textContent = `session: ${ev.session_id || "n/a"} \xB7 tier: ${ev.model_tier || "n/a"}`;
              const copyBtn = doc.createElement("button");
              copyBtn.type = "button";
              copyBtn.className = "hl-btn";
              copyBtn.textContent = "Copy JSON";
              copyBtn.addEventListener("click", () => {
                const formatted = safeJsonStringify(ev.payload ?? {}, 2);
                globalThis.navigator?.clipboard?.writeText?.(formatted);
                copyBtn.textContent = "Copied";
              });
              payloadMeta.append(sessionInfo, copyBtn);
              const pre = doc.createElement("pre");
              pre.className = "hl-json-pre";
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
          if (typeof this._unsubscribe === "function") {
            this._unsubscribe();
            this._unsubscribe = null;
          }
        }
      };
    }
  });

  // minos/apps/agentshell/src/hood-latch/supervisor-overlay.js
  function formatRelativeOrTime(timestampMs) {
    if (!timestampMs || !Number.isFinite(timestampMs)) return "n/a";
    const d = new Date(timestampMs);
    const pad = (n) => String(n).padStart(2, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }
  function statusDotClass(status) {
    switch (status) {
      case "running":
        return "hl-dot hl-dot-running";
      case "awaiting_approval":
        return "hl-dot hl-dot-warn";
      case "failed":
        return "hl-dot hl-dot-failed";
      default:
        return "hl-dot";
    }
  }
  var SupervisorOverlay;
  var init_supervisor_overlay = __esm({
    "minos/apps/agentshell/src/hood-latch/supervisor-overlay.js"() {
      SupervisorOverlay = class {
        constructor({
          mountRoot = null,
          rpc,
          getSnapshot = null,
          subscribe = null,
          onJumpToBubbleLens = null,
          onPanicRevoke = null
        }) {
          this.mountRoot = mountRoot || globalThis.document?.body || null;
          this.rpc = rpc;
          this.getSnapshot = getSnapshot;
          this.subscribe = subscribe;
          this.onJumpToBubbleLens = onJumpToBubbleLens;
          this.onPanicRevoke = onPanicRevoke;
          this.isOpen = false;
          this.activeTab = "htop";
          this.snapshot = typeof this.getSnapshot === "function" ? this.getSnapshot() : null;
          this.uiState = null;
          this.bannerMessage = "";
          this.bannerIsError = false;
          this.rpcMethodInput = "minosd.status";
          this.rpcParamsText = "{}";
          this.rpcOutputText = "// Ready \u2014 enter any minosd.* JSON-RPC method and click Send";
          this.rpcLatencyMs = null;
          this._mounted = false;
          this._destroyed = false;
          this._unsubscribe = null;
          if (typeof this.subscribe === "function") {
            this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
          }
        }
        _ensureMounted() {
          if (this._mounted || !this.mountRoot) return;
          const doc = this.mountRoot.ownerDocument || globalThis.document;
          if (!doc) return;
          this.backdropEl = doc.createElement("div");
          this.backdropEl.className = "hl-quake-backdrop";
          this.backdropEl.dataset.minosSupervisor = "true";
          this.backdropEl.addEventListener("mousedown", (ev) => {
            if (ev.target === this.backdropEl) {
              this.close();
            }
          });
          this.drawerEl = doc.createElement("aside");
          this.drawerEl.className = "hl-quake-drawer";
          this.drawerEl.setAttribute("role", "dialog");
          this.drawerEl.setAttribute("aria-modal", "true");
          this.drawerEl.setAttribute("aria-label", "MinOS Quake Supervisor Console");
          const header = doc.createElement("header");
          header.className = "hl-quake-header";
          const brand = doc.createElement("div");
          brand.className = "hl-quake-brand";
          this.brandStatsEl = doc.createElement("span");
          this.brandStatsEl.className = "hl-badge";
          this.brandStatsEl.textContent = "minosd/v1";
          brand.append("\u25B2 MINOS SUPERVISOR", this.brandStatsEl);
          const tabs = doc.createElement("div");
          tabs.className = "hl-quake-tabs";
          tabs.setAttribute("role", "tablist");
          this.tabButtons = /* @__PURE__ */ new Map();
          const tabDefs = [
            ["htop", "1 \xB7 Rooms & Bubbles (htop)"],
            ["guardrails", "2 \xB7 Trust & Guardrails"],
            ["rpc", "3 \xB7 Raw JSON-RPC"]
          ];
          for (const [id, label] of tabDefs) {
            const btn = doc.createElement("button");
            btn.type = "button";
            btn.className = `hl-quake-tab${this.activeTab === id ? " is-active" : ""}`;
            btn.dataset.tab = id;
            btn.textContent = label;
            btn.addEventListener("click", () => {
              this.activeTab = id;
              this._syncTabs();
              this._renderBody();
            });
            this.tabButtons.set(id, btn);
            tabs.append(btn);
          }
          const headerActions = doc.createElement("div");
          headerActions.className = "hl-hotswap-group";
          const panicQuickBtn = doc.createElement("button");
          panicQuickBtn.type = "button";
          panicQuickBtn.className = "hl-btn hl-btn-danger";
          panicQuickBtn.dataset.action = "panic-revoke-header";
          panicQuickBtn.textContent = "\u26A1 Panic Revoke";
          panicQuickBtn.addEventListener("click", () => this.executePanicRevoke());
          const refreshBtn = doc.createElement("button");
          refreshBtn.type = "button";
          refreshBtn.className = "hl-btn";
          refreshBtn.dataset.action = "refresh-supervisor";
          refreshBtn.textContent = "Refresh";
          refreshBtn.addEventListener("click", () => this.refreshData());
          const closeBtn = doc.createElement("button");
          closeBtn.type = "button";
          closeBtn.className = "hl-btn";
          closeBtn.dataset.action = "close-supervisor";
          closeBtn.textContent = "Esc \xB7 Close";
          closeBtn.addEventListener("click", () => this.close());
          headerActions.append(panicQuickBtn, refreshBtn, closeBtn);
          header.append(brand, tabs, headerActions);
          this.bodyEl = doc.createElement("div");
          this.bodyEl.className = "hl-quake-body";
          this.drawerEl.append(header, this.bodyEl);
          this.backdropEl.append(this.drawerEl);
          this.mountRoot.append(this.backdropEl);
          this._onEscapeKey = (ev) => {
            if (!this.isOpen) return;
            if (ev.key === "Escape") {
              if (typeof ev.preventDefault === "function") ev.preventDefault();
              if (typeof ev.stopPropagation === "function") ev.stopPropagation();
              this.close();
            }
          };
          const keyTarget = doc.defaultView || doc;
          keyTarget.addEventListener?.("keydown", this._onEscapeKey, { capture: true });
          this._mounted = true;
        }
        async open() {
          if (this._destroyed) return false;
          this._ensureMounted();
          this.isOpen = true;
          if (this.backdropEl) {
            this.backdropEl.classList.add("is-open");
          }
          this._renderBody();
          await this.refreshData();
          return true;
        }
        close() {
          this.isOpen = false;
          if (this.backdropEl) {
            this.backdropEl.classList.remove("is-open");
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
          if (this._destroyed || typeof this.rpc !== "function") {
            if (typeof this.getSnapshot === "function") {
              this.snapshot = this.getSnapshot() || this.snapshot;
            }
            this._renderBody();
            return;
          }
          try {
            const [snapRes, uiRes] = await Promise.all([
              this.rpc("minosd.state.get", {}),
              this.rpc("minosd.ui.get", { include_history: true }).catch(() => null)
            ]);
            if (this._destroyed) return;
            if (snapRes && typeof snapRes === "object") {
              this.snapshot = snapRes;
            }
            if (uiRes && typeof uiRes === "object") {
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
          if (kind === "state.updated" || kind === "bubble.updated" || kind === "ui.adapted" || kind === "approval.requested" || kind === "approval.resolved" || kind === "pty.opened") {
            if (typeof this.getSnapshot === "function") {
              const latest = this.getSnapshot();
              if (latest) this.snapshot = latest;
            }
            if (this.isOpen) {
              this.refreshData();
            }
          }
        }
        async executePanicRevoke() {
          const snap = this.snapshot || (typeof this.getSnapshot === "function" ? this.getSnapshot() : null);
          const pendingApprovals = Array.isArray(snap?.approvals) ? snap.approvals.filter((a) => a.status === "pending") : [];
          const activeLeases = Array.isArray(snap?.active_leases) ? snap.active_leases : [];
          const runningBubbles = Array.isArray(snap?.bubbles) ? snap.bubbles.filter((b) => !b.archived && b.focus_pct > 0 && b.status === "running") : [];
          let deniedGates = 0;
          let suspendedBubbles = 0;
          if (typeof this.rpc === "function") {
            for (const gate of pendingApprovals) {
              try {
                await this.rpc("minosd.approval.resolve", {
                  approval_id: gate.approval_id,
                  confirm_token: gate.confirm_token || "",
                  decision: "deny"
                });
                deniedGates += 1;
              } catch {
              }
            }
            for (const bubble of runningBubbles) {
              try {
                await this.rpc("minosd.harness.switch", {
                  bubble_id: bubble.bubble_id,
                  harness: bubble.harness,
                  focus_pct: 0
                });
                suspendedBubbles += 1;
              } catch {
              }
            }
          }
          if (typeof this.onPanicRevoke === "function") {
            await this.onPanicRevoke({
              deniedGates,
              activeLeaseCount: activeLeases.length,
              suspendedBubbles
            });
          }
          if (typeof globalThis.window?.dispatchEvent === "function" && typeof CustomEvent === "function") {
            globalThis.window.dispatchEvent(
              new CustomEvent("minos:panic-revoke", {
                detail: { deniedGates, activeLeaseCount: activeLeases.length, suspendedBubbles }
              })
            );
          }
          this._setBanner(
            `UXP Panic Revoke engaged: ${deniedGates} pending gate(s) denied, ${activeLeases.length} lease(s) flagged/revoked, ${suspendedBubbles} running bubble(s) suspended to 0% focus.`,
            false
          );
          await this.refreshData();
        }
        async rollbackUiStep(targetUiRevision = void 0) {
          if (typeof this.rpc !== "function") return null;
          try {
            const params = typeof targetUiRevision === "number" ? { target_ui_revision: targetUiRevision } : { steps: 1 };
            const res = await this.rpc("minosd.ui.rollback", params);
            this._setBanner(
              `Rolled back UiProfile to revision #${res?.restored_from_ui_revision ?? ""} (now ui_revision #${res?.ui_revision ?? ""}).`,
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
          if (typeof this.rpc !== "function") return null;
          try {
            const res = await this.rpc("minosd.ui.reset", {
              reason: "Supervisor Safe-Mode Factory Reset"
            });
            this._setBanner(
              `Safe-Mode Factory Reset complete (ui_revision #${res?.ui_revision ?? ""}).`,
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
          if (typeof this.rpc !== "function") return null;
          const method = String(methodStr || "").trim();
          if (!method) {
            this.rpcOutputText = '// Error: method name is required (e.g. "minosd.state.get")';
            this._renderBody();
            return null;
          }
          let parsedParams = {};
          const trimmed = String(paramsJsonStr || "").trim();
          if (trimmed) {
            try {
              parsedParams = JSON.parse(trimmed);
            } catch (err) {
              this.rpcOutputText = `// Invalid JSON params:
${err.message}`;
              this._renderBody();
              return null;
            }
          }
          this.rpcMethodInput = method;
          this.rpcParamsText = trimmed || "{}";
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
                  code: err?.code ?? -32e3,
                  message: err?.message || String(err),
                  data: err?.data ?? void 0
                }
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
            btn.classList.toggle("is-active", id === this.activeTab);
          }
        }
        _extractUiAuditEntries() {
          const fromUiGet = Array.isArray(this.uiState?.history) ? this.uiState.history : null;
          const fromSnap = Array.isArray(this.snapshot?.ui_history?.entries) ? this.snapshot.ui_history.entries : null;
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
          const pendingCount = approvals.filter((a) => a.status === "pending").length;
          if (this.brandStatsEl) {
            this.brandStatsEl.textContent = `${snap.protocol_version || "minosd/v1"} \xB7 rev ${snap.revision ?? 0} \xB7 ${rooms.length} rooms \xB7 ${bubbles.length} bubbles \xB7 ${ptys.length} ptys \xB7 ${leases.length} leases${pendingCount ? ` \xB7 ${pendingCount} pending!` : ""}`;
          }
          this.bodyEl.innerHTML = "";
          if (this.bannerMessage) {
            const banner = doc.createElement("div");
            banner.className = `hl-status-banner${this.bannerIsError ? " is-error" : ""}`;
            banner.style.marginBottom = "12px";
            banner.textContent = this.bannerMessage;
            this.bodyEl.append(banner);
          }
          if (this.activeTab === "htop") {
            this._renderHtopTable(doc, snap, rooms, bubbles);
          } else if (this.activeTab === "guardrails") {
            this._renderGuardrailsPanel(doc, snap, leases, approvals);
          } else {
            this._renderRpcConsole(doc, snap);
          }
        }
        _renderHtopTable(doc, snap, rooms, bubbles) {
          const roomMap = new Map(rooms.map((r) => [r.room_id, r]));
          const wrap = doc.createElement("div");
          wrap.className = "hl-htop-table-wrap";
          const table = doc.createElement("table");
          table.className = "hl-htop-table";
          const thead = doc.createElement("thead");
          const headRow = doc.createElement("tr");
          for (const col of [
            "Room",
            "Bubble / Residency",
            "Status",
            "Harness",
            "Focus / Tier",
            "PTYs",
            "UXP Leases",
            "Workspace",
            "Jump"
          ]) {
            const th = doc.createElement("th");
            th.textContent = col;
            headRow.append(th);
          }
          thead.append(headRow);
          const tbody = doc.createElement("tbody");
          if (bubbles.length === 0) {
            const tr = doc.createElement("tr");
            const td = doc.createElement("td");
            td.colSpan = 9;
            td.textContent = "No bubbles registered in minosd snapshot.";
            td.style.color = "var(--hl-text-dim)";
            tr.append(td);
            tbody.append(tr);
          }
          for (const b of bubbles) {
            const tr = doc.createElement("tr");
            if (snap.focused_bubble_id === b.bubble_id) {
              tr.classList.add("is-focused");
            }
            const room = roomMap.get(b.room_id);
            const tdRoom = doc.createElement("td");
            tdRoom.textContent = `${room?.icon ? `${room.icon} ` : ""}${b.room_id}`;
            const tdBubble = doc.createElement("td");
            const titleStrong = doc.createElement("strong");
            titleStrong.textContent = b.title || b.bubble_id;
            const subId = doc.createElement("div");
            const resInfo = b.residency?.tier === "sediment" ? `sediment (${b.residency.reason || "archived"})` : `slot #${b.residency?.slot_index ?? 0}${b.residency?.pinned ? " \u{1F4CC}" : ""}`;
            subId.textContent = `${b.bubble_id} \xB7 ${resInfo}`;
            subId.style.color = "var(--hl-text-dim)";
            subId.style.fontSize = "10px";
            tdBubble.append(titleStrong, subId);
            const tdStatus = doc.createElement("td");
            const statusBadge = doc.createElement("span");
            statusBadge.className = "hl-badge";
            const dot = doc.createElement("span");
            dot.className = statusDotClass(b.status);
            statusBadge.append(dot, b.status || "idle");
            tdStatus.append(statusBadge);
            const tdHarness = doc.createElement("td");
            const harnessBadge = doc.createElement("span");
            harnessBadge.className = "hl-badge";
            harnessBadge.textContent = b.harness || "mock";
            tdHarness.append(harnessBadge);
            const tdFocus = doc.createElement("td");
            const meter = doc.createElement("div");
            meter.className = "hl-focus-meter";
            const bar = doc.createElement("div");
            bar.className = "hl-focus-bar";
            const fill = doc.createElement("div");
            fill.className = "hl-focus-bar-fill";
            fill.style.width = `${Math.max(0, Math.min(100, b.focus_pct || 0))}%`;
            bar.append(fill);
            const tierSpan = doc.createElement("span");
            tierSpan.className = `hl-tier-pill hl-tier-${b.model_tier || "suspended"}`;
            tierSpan.textContent = `${b.focus_pct ?? 0}% ${b.model_tier || "suspended"}`;
            meter.append(bar, tierSpan);
            tdFocus.append(meter);
            const tdPtys = doc.createElement("td");
            const ptyList = Array.isArray(b.pty_ids) ? b.pty_ids : [];
            tdPtys.textContent = ptyList.length > 0 ? ptyList.join(", ") : "\u2014";
            const tdLeases = doc.createElement("td");
            const leaseList = Array.isArray(b.lease_ids) ? b.lease_ids : [];
            tdLeases.textContent = leaseList.length > 0 ? leaseList.join(", ") : "none";
            const tdCwd = doc.createElement("td");
            tdCwd.textContent = b.workspace_dir || room?.working_dir || "\u2014";
            tdCwd.style.maxWidth = "210px";
            tdCwd.style.overflow = "hidden";
            tdCwd.style.textOverflow = "ellipsis";
            tdCwd.style.whiteSpace = "nowrap";
            tdCwd.title = b.workspace_dir || "";
            const tdJump = doc.createElement("td");
            const jumpWrap = doc.createElement("div");
            jumpWrap.className = "hl-hotswap-group";
            const jumpShellBtn = doc.createElement("button");
            jumpShellBtn.type = "button";
            jumpShellBtn.className = "hl-btn hl-btn-primary";
            jumpShellBtn.dataset.jumpShell = b.bubble_id;
            jumpShellBtn.textContent = ">_ Shell";
            jumpShellBtn.addEventListener("click", async () => {
              if (typeof this.onJumpToBubbleLens === "function") {
                await this.onJumpToBubbleLens({
                  roomId: b.room_id,
                  bubbleId: b.bubble_id,
                  catalogKind: "terminal"
                });
              }
              this.close();
            });
            const jumpTraceBtn = doc.createElement("button");
            jumpTraceBtn.type = "button";
            jumpTraceBtn.className = "hl-btn";
            jumpTraceBtn.dataset.jumpTrace = b.bubble_id;
            jumpTraceBtn.textContent = "\u25C8 Trace";
            jumpTraceBtn.addEventListener("click", async () => {
              if (typeof this.onJumpToBubbleLens === "function") {
                await this.onJumpToBubbleLens({
                  roomId: b.room_id,
                  bubbleId: b.bubble_id,
                  catalogKind: "trace"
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
          const grid = doc.createElement("div");
          grid.className = "hl-guardrails-grid";
          const trustCard = doc.createElement("section");
          trustCard.className = "hl-card";
          const trustTitle = doc.createElement("h3");
          trustTitle.className = "hl-card-title";
          const contrastVal = this.uiState?.computed_contrast;
          const contrastBadge = doc.createElement("span");
          contrastBadge.className = "hl-badge";
          contrastBadge.textContent = contrastVal ? `WCAG ${Number(contrastVal).toFixed(2)}:1` : "WCAG Enforced";
          trustTitle.append("OS Trust Anchors & UXP Kill-Switch", contrastBadge);
          const anchors = snap.ui_profile?.trust_anchors || {
            panic_revoke_visible: true,
            approval_gates_enforced: true,
            omni_input_visible: true,
            reset_ui_accessible: true
          };
          const anchorGrid = doc.createElement("div");
          anchorGrid.className = "hl-anchor-list";
          for (const [key, val] of Object.entries(anchors)) {
            const badge = doc.createElement("div");
            badge.className = "hl-badge";
            badge.textContent = `${val ? "\u2714" : "\u2716"} ${key}`;
            anchorGrid.append(badge);
          }
          const statsLine = doc.createElement("div");
          statsLine.style.fontFamily = "var(--hl-font-mono)";
          statsLine.style.fontSize = "11px";
          statsLine.style.color = "var(--hl-text-muted)";
          const pendingGates = approvals.filter((a) => a.status === "pending").length;
          statsLine.textContent = `Active UXP Leases: ${leases.length} \xB7 Pending Approval Gates: ${pendingGates}`;
          const panicBtn = doc.createElement("button");
          panicBtn.type = "button";
          panicBtn.className = "hl-btn hl-btn-danger";
          panicBtn.dataset.action = "panic-revoke";
          panicBtn.style.padding = "8px 14px";
          panicBtn.style.justifyContent = "center";
          panicBtn.textContent = "\u26A1 1-Click UXP Panic Revoke (Deny Gates + Suspend Running Agents)";
          panicBtn.addEventListener("click", () => this.executePanicRevoke());
          const uiControlsRow = doc.createElement("div");
          uiControlsRow.className = "hl-hotswap-group";
          const rollbackBtn = doc.createElement("button");
          rollbackBtn.type = "button";
          rollbackBtn.className = "hl-btn hl-btn-primary";
          rollbackBtn.dataset.action = "ui-rollback-step";
          rollbackBtn.textContent = "\u21A9 Rollback 1 Step (minosd.ui.rollback)";
          rollbackBtn.addEventListener("click", () => this.rollbackUiStep());
          const resetBtn = doc.createElement("button");
          resetBtn.type = "button";
          resetBtn.className = "hl-btn";
          resetBtn.dataset.action = "ui-factory-reset";
          resetBtn.textContent = "\u27F2 Safe-Mode Factory Reset (minosd.ui.reset)";
          resetBtn.addEventListener("click", () => this.factoryResetUi());
          uiControlsRow.append(rollbackBtn, resetBtn);
          trustCard.append(trustTitle, anchorGrid, statsLine, panicBtn, uiControlsRow);
          const historyCard = doc.createElement("section");
          historyCard.className = "hl-card";
          const histTitle = doc.createElement("h3");
          histTitle.className = "hl-card-title";
          const currentUiRev = this.uiState?.ui_revision ?? snap.ui_history?.ui_revision ?? snap.ui_revision ?? 1;
          const revBadge = doc.createElement("span");
          revBadge.className = "hl-badge";
          revBadge.textContent = `ui_revision #${currentUiRev}`;
          histTitle.append("UiProfile Adaptation Audit Log", revBadge);
          const auditList = doc.createElement("div");
          auditList.className = "hl-audit-list";
          const entries = this._extractUiAuditEntries();
          if (entries.length === 0) {
            const empty = doc.createElement("div");
            empty.style.fontFamily = "var(--hl-font-mono)";
            empty.style.fontSize = "11px";
            empty.style.color = "var(--hl-text-dim)";
            empty.textContent = "No UI adaptations recorded yet (running baseline profile).";
            auditList.append(empty);
          } else {
            for (const entry of entries) {
              const item = doc.createElement("div");
              item.className = "hl-audit-item";
              const left = doc.createElement("div");
              left.style.display = "flex";
              left.style.flexDirection = "column";
              left.style.gap = "3px";
              const topRow = doc.createElement("div");
              topRow.className = "hl-hotswap-group";
              const actor = String(entry.actor || "user");
              const isAgent = actor.startsWith("agent:");
              const actorBadge = doc.createElement("span");
              actorBadge.className = `hl-badge ${isAgent ? "hl-actor-agent" : "hl-actor-user"}`;
              actorBadge.textContent = actor;
              const revText = doc.createElement("span");
              revText.style.color = "var(--hl-text-dim)";
              revText.textContent = `rev #${entry.ui_revision} \xB7 ${formatRelativeOrTime(entry.timestamp_ms)}`;
              topRow.append(actorBadge, revText);
              const reasonDiv = doc.createElement("div");
              reasonDiv.textContent = entry.reason || "(no reason)";
              left.append(topRow, reasonDiv);
              const restoreBtn = doc.createElement("button");
              restoreBtn.type = "button";
              restoreBtn.className = "hl-btn";
              restoreBtn.textContent = `Restore #${entry.ui_revision}`;
              restoreBtn.disabled = entry.ui_revision === currentUiRev;
              restoreBtn.addEventListener("click", () => this.rollbackUiStep(entry.ui_revision));
              item.append(left, restoreBtn);
              auditList.append(item);
            }
          }
          historyCard.append(histTitle, auditList);
          grid.append(trustCard, historyCard);
          this.bodyEl.append(grid);
        }
        _renderRpcConsole(doc, snap) {
          const wrap = doc.createElement("div");
          wrap.className = "hl-rpc-console";
          const leftCard = doc.createElement("section");
          leftCard.className = "hl-card";
          const title = doc.createElement("h3");
          title.className = "hl-card-title";
          title.textContent = "Raw minosd JSON-RPC 2.0 Request";
          const presetsRow = doc.createElement("div");
          presetsRow.className = "hl-trace-chips";
          const activeBid = snap.focused_bubble_id || snap.bubbles?.[0]?.bubble_id || "bub_1";
          const presets = [
            ["minosd.status", {}],
            ["minosd.state.get", {}],
            ["minosd.ui.get", { include_history: true }],
            ["minosd.trace.list", { bubble_id: activeBid, limit: 25 }],
            ["minosd.pty.open", { bubble_id: activeBid, cols: 100, rows: 30 }]
          ];
          for (const [m, p] of presets) {
            const chip = doc.createElement("button");
            chip.type = "button";
            chip.className = "hl-chip";
            chip.textContent = m;
            chip.addEventListener("click", () => {
              methodInput.value = m;
              paramsArea.value = JSON.stringify(p, null, 2);
              this.rpcMethodInput = m;
              this.rpcParamsText = paramsArea.value;
            });
            presetsRow.append(chip);
          }
          const methodInput = doc.createElement("input");
          methodInput.type = "text";
          methodInput.className = "hl-input";
          methodInput.dataset.rpcField = "method";
          methodInput.placeholder = "minosd.state.get";
          methodInput.value = this.rpcMethodInput;
          const paramsArea = doc.createElement("textarea");
          paramsArea.className = "hl-textarea";
          paramsArea.dataset.rpcField = "params";
          paramsArea.value = this.rpcParamsText;
          const sendBtn = doc.createElement("button");
          sendBtn.type = "button";
          sendBtn.className = "hl-btn hl-btn-primary";
          sendBtn.dataset.action = "send-raw-rpc";
          sendBtn.textContent = "\u25B6 Execute JSON-RPC (Ctrl+Enter)";
          sendBtn.addEventListener("click", () => {
            this.executeRawRpc(methodInput.value, paramsArea.value);
          });
          paramsArea.addEventListener("keydown", (ev) => {
            if ((ev.ctrlKey || ev.metaKey) && ev.key === "Enter") {
              ev.preventDefault();
              this.executeRawRpc(methodInput.value, paramsArea.value);
            }
          });
          leftCard.append(title, presetsRow, methodInput, paramsArea, sendBtn);
          const rightCard = doc.createElement("section");
          rightCard.className = "hl-card";
          const outTitle = doc.createElement("h3");
          outTitle.className = "hl-card-title";
          const latBadge = doc.createElement("span");
          latBadge.className = "hl-badge";
          latBadge.textContent = this.rpcLatencyMs !== null ? `${this.rpcLatencyMs} ms` : "idle";
          outTitle.append("Formatted Response", latBadge);
          const outPre = doc.createElement("pre");
          outPre.className = "hl-json-pre";
          outPre.style.maxHeight = "360px";
          outPre.style.flex = "1 1 auto";
          outPre.textContent = this.rpcOutputText;
          rightCard.append(outTitle, outPre);
          wrap.append(leftCard, rightCard);
          this.bodyEl.append(wrap);
        }
        destroy() {
          if (this._destroyed) return;
          this._destroyed = true;
          this.isOpen = false;
          if (typeof this._unsubscribe === "function") {
            this._unsubscribe();
            this._unsubscribe = null;
          }
          if (this._mounted && this.backdropEl) {
            const doc = this.backdropEl.ownerDocument;
            const keyTarget = doc?.defaultView || doc;
            if (this._onEscapeKey) {
              keyTarget?.removeEventListener?.("keydown", this._onEscapeKey, { capture: true });
            }
            this.backdropEl.remove();
          }
        }
      };
    }
  });

  // minos/apps/agentshell/src/hood-latch/index.js
  var hood_latch_exports = {};
  __export(hood_latch_exports, {
    HARNESS_KINDS: () => HARNESS_KINDS,
    SupervisorOverlay: () => SupervisorOverlay,
    TRACE_EVENT_KINDS: () => TRACE_EVENT_KINDS,
    TerminalLensView: () => TerminalLensView,
    TraceInspectorView: () => TraceInspectorView,
    Vt100Screen: () => Vt100Screen,
    computeTraceSummary: () => computeTraceSummary,
    decodeBase64Bytes: () => decodeBase64Bytes,
    decodeBase64Utf8: () => decodeBase64Utf82,
    default: () => hood_latch_default,
    encodeBase64Bytes: () => encodeBase64Bytes,
    encodeBase64Utf8: () => encodeBase64Utf82,
    encodeTerminalKeyEvent: () => encodeTerminalKeyEvent,
    ensureHoodLatchStylesheet: () => ensureHoodLatchStylesheet,
    filterTraceEvents: () => filterTraceEvents,
    inferModelTierForFocus: () => inferModelTierForFocus,
    initHoodLatch: () => initHoodLatch,
    isHoodLatchShellShortcut: () => isHoodLatchShellShortcut,
    isSupervisorQuakeShortcut: () => isSupervisorQuakeShortcut
  });
  function isHoodLatchShellShortcut(event) {
    if (!event || !event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) {
      return false;
    }
    return event.code === "Backquote" || event.key === "`";
  }
  function isSupervisorQuakeShortcut(event) {
    if (!event || !event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey) {
      return false;
    }
    return event.code === "Backquote" || event.key === "~" || event.key === "`";
  }
  function ensureHoodLatchStylesheet(doc = globalThis.document) {
    if (!doc || !doc.head || typeof doc.createElement !== "function") {
      return null;
    }
    const existing = doc.head.querySelector?.("link[data-minos-hood-latch-css]") || Array.from(doc.head.querySelectorAll?.('link[rel="stylesheet"]') || []).find(
      (el2) => String(el2.getAttribute?.("href") || el2.href || "").includes("hood-latch.css")
    );
    if (existing) {
      return existing;
    }
    let href = "./styles/hood-latch.css";
    try {
      const resolved = new URL("../../styles/hood-latch.css", import_meta2.url);
      if (resolved.protocol === "http:" || resolved.protocol === "https:" || resolved.protocol === "minos-shell:" || typeof globalThis.window !== "undefined" && resolved.protocol === "file:") {
        href = resolved.href;
      }
    } catch {
    }
    const link = doc.createElement("link");
    link.rel = "stylesheet";
    link.href = href;
    link.dataset.minosHoodLatchCss = "true";
    doc.head.append(link);
    return link;
  }
  function createFallbackHttpRpc(baseUrl = "") {
    let nextId = 1;
    return async function fallbackHttpRpc(method, params = {}) {
      const endpoint = `${baseUrl}/api/rpc`;
      const resp = await fetch(endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: nextId++,
          method,
          params
        })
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
    if (typeof candidate === "function") return candidate;
    if (candidate && typeof candidate.call === "function") return candidate.call.bind(candidate);
    if (candidate && typeof candidate.rpc === "function") return candidate.rpc.bind(candidate);
    return null;
  }
  function resolveRpc(ctx) {
    const direct = normalizeRpcFn(ctx?.rpc) || normalizeRpcFn(ctx?.callRpc) || normalizeRpcFn(ctx?.client);
    if (direct) return direct;
    if (typeof globalThis.fetch === "function") {
      return createFallbackHttpRpc(ctx?.baseUrl || "");
    }
    return async (method) => {
      throw new Error(`No minosd RPC transport configured for '${method}'`);
    };
  }
  function getLensCatalogKind(lens) {
    if (!lens?.spec) return null;
    if (lens.spec.kind === "catalog") {
      return lens.spec.catalog_kind || null;
    }
    return null;
  }
  function buildCatalogLensOpenParams(bubbleId, catalogKind, title, props = {}) {
    const spec = {
      kind: "catalog",
      catalog_kind: catalogKind,
      props
    };
    return {
      bubble_id: bubbleId,
      title,
      kind: "catalog",
      catalog_kind: catalogKind,
      props,
      target: spec,
      spec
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
    const pool = inRoomActive.length > 0 ? inRoomActive : bubbles.filter((b) => !activeRoom || b.room_id === activeRoom);
    const candidates = pool.length > 0 ? pool : bubbles;
    return [...candidates].sort((a, b) => {
      const focusDiff = (b.focus_pct ?? 0) - (a.focus_pct ?? 0);
      if (focusDiff !== 0) return focusDiff;
      const slotA = a.residency?.slot_index ?? 99;
      const slotB = b.residency?.slot_index ?? 99;
      return slotA - slotB;
    })[0];
  }
  function initHoodLatch(ctx = {}) {
    const doc = ctx?.document || globalThis.document || null;
    const keyTarget = ctx?.keyTarget || globalThis.window || doc || null;
    ensureHoodLatchStylesheet(doc);
    const rpc = resolveRpc(ctx);
    let cachedSnapshot = ctx?.snapshot || ctx?.state || null;
    const subscribers = /* @__PURE__ */ new Set();
    const cleanups = [];
    const dispatchDaemonEvent = (ev) => {
      if (!ev || typeof ev !== "object") return;
      const kind = ev.type || ev.event || ev.params?.event;
      if (kind === "state.updated" && ev.data?.bubbles) {
        cachedSnapshot = ev.data;
      }
      for (const fn of subscribers) {
        try {
          fn(ev);
        } catch {
        }
      }
    };
    const subscribe = (handler) => {
      if (typeof handler !== "function") return () => {
      };
      subscribers.add(handler);
      return () => {
        subscribers.delete(handler);
      };
    };
    const hostSubFn = ctx?.subscribe || ctx?.onEvent || ctx?.onDaemonEvent || ctx?.events?.subscribe || ctx?.events?.on || ctx?.client?.subscribe || ctx?.client?.onEvent;
    if (typeof hostSubFn === "function") {
      const unsub = hostSubFn.call(ctx?.client || ctx?.events || ctx, dispatchDaemonEvent);
      if (typeof unsub === "function") {
        cleanups.push(unsub);
      }
    } else if (ctx?.autoConnectWs !== false && typeof globalThis.WebSocket === "function" && globalThis.location?.host) {
      try {
        const proto = globalThis.location.protocol === "https:" ? "wss:" : "ws:";
        const ws = new globalThis.WebSocket(`${proto}//${globalThis.location.host}/ws`);
        ws.addEventListener("message", (msgEv) => {
          if (typeof msgEv?.data !== "string") return;
          try {
            const parsed = JSON.parse(msgEv.data);
            if (parsed?.method === "minosd.event" || parsed?.type) {
              dispatchDaemonEvent(parsed);
            }
          } catch {
          }
        });
        cleanups.push(() => {
          try {
            ws.close();
          } catch {
          }
        });
      } catch {
      }
    }
    if (keyTarget && typeof keyTarget.addEventListener === "function") {
      const onCustomDomEvent = (domEv) => {
        if (domEv?.detail) dispatchDaemonEvent(domEv.detail);
      };
      keyTarget.addEventListener("minosd:event", onCustomDomEvent);
      cleanups.push(() => keyTarget.removeEventListener("minosd:event", onCustomDomEvent));
    }
    const getLatestSnapshot = () => {
      if (typeof ctx?.getSnapshot === "function") {
        const s = ctx.getSnapshot();
        if (s) {
          cachedSnapshot = s;
          return s;
        }
      }
      if (typeof ctx?.getState === "function") {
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
        const fresh = await rpc("minosd.state.get", {});
        if (fresh && typeof fresh === "object") {
          cachedSnapshot = fresh;
          return fresh;
        }
      } catch {
      }
      return local;
    };
    const notifyHostRefresh = async (preferredBubbleId = null, preferredLensId = null) => {
      if (preferredBubbleId && typeof ctx?.onFocusBubble === "function") {
        await ctx.onFocusBubble(preferredBubbleId);
      }
      if (preferredLensId && typeof ctx?.onSelectLens === "function") {
        await ctx.onSelectLens(preferredLensId);
      }
      if (typeof ctx?.refreshState === "function") {
        await ctx.refreshState();
      } else if (typeof ctx?.onStateChanged === "function") {
        await ctx.onStateChanged(cachedSnapshot);
      }
    };
    async function jumpToBubbleLens({ roomId = null, bubbleId, catalogKind = "terminal" }) {
      if (!bubbleId) return null;
      const snap = getLatestSnapshot();
      if (roomId && snap?.active_room_id && snap.active_room_id !== roomId) {
        await rpc("minosd.room.switch", { room_id: roomId });
      }
      await rpc("minosd.bubble.focus", { bubble_id: bubbleId });
      const otherKind = catalogKind === "terminal" ? "trace" : "terminal";
      const otherTitle = otherKind === "terminal" ? ">_ Shell" : "\u25C8 Trace";
      const targetTitle = catalogKind === "terminal" ? ">_ Shell" : "\u25C8 Trace";
      const existingLenses = Array.isArray(snap?.lenses) ? snap.lenses.filter((l) => l.bubble_id === bubbleId) : [];
      const hasOther = existingLenses.some((l) => getLensCatalogKind(l) === otherKind);
      if (!hasOther) {
        await rpc("minosd.lens.open", buildCatalogLensOpenParams(bubbleId, otherKind, otherTitle));
      }
      const opened = await rpc(
        "minosd.lens.open",
        buildCatalogLensOpenParams(bubbleId, catalogKind, targetTitle)
      );
      const lensId = opened?.lens_id ?? opened?.lens?.lens_id ?? null;
      await notifyHostRefresh(bubbleId, lensId);
      return opened;
    }
    async function unlockOrCycleHoodLatchLenses() {
      const snap = await fetchSnapshot();
      if (!snap) return null;
      const wasInHub = !snap.focused_bubble_id;
      const targetBubble = pickBestRoomBubble(snap);
      if (!targetBubble) return null;
      const bid = targetBubble.bubble_id;
      if (wasInHub) {
        await rpc("minosd.bubble.focus", { bubble_id: bid });
        await rpc("minosd.lens.open", buildCatalogLensOpenParams(bid, "trace", "\u25C8 Trace"));
        const shellRes = await rpc(
          "minosd.lens.open",
          buildCatalogLensOpenParams(bid, "terminal", ">_ Shell")
        );
        await notifyHostRefresh(bid, shellRes?.lens_id ?? shellRes?.lens?.lens_id ?? null);
        return { mode: "hub-to-shell", bubbleId: bid, activeCatalogKind: "terminal" };
      }
      const bubbleLenses = (Array.isArray(snap.lenses) ? snap.lenses : []).filter(
        (l) => l.bubble_id === bid
      );
      const shellLens = bubbleLenses.find((l) => getLensCatalogKind(l) === "terminal");
      const traceLens = bubbleLenses.find((l) => getLensCatalogKind(l) === "trace");
      if (!shellLens || !traceLens) {
        if (!traceLens) {
          await rpc("minosd.lens.open", buildCatalogLensOpenParams(bid, "trace", "\u25C8 Trace"));
        }
        const shellRes = await rpc(
          "minosd.lens.open",
          buildCatalogLensOpenParams(bid, "terminal", ">_ Shell")
        );
        await notifyHostRefresh(bid, shellRes?.lens_id ?? shellRes?.lens?.lens_id ?? null);
        return { mode: "unlocked-both", bubbleId: bid, activeCatalogKind: "terminal" };
      }
      const currentActiveId = targetBubble.active_lens_id;
      const nextKind = currentActiveId === shellLens.lens_id ? "trace" : "terminal";
      const nextTitle = nextKind === "terminal" ? ">_ Shell" : "\u25C8 Trace";
      const switched = await rpc(
        "minosd.lens.open",
        buildCatalogLensOpenParams(bid, nextKind, nextTitle)
      );
      await notifyHostRefresh(bid, switched?.lens_id ?? switched?.lens?.lens_id ?? null);
      return { mode: "cycled", bubbleId: bid, activeCatalogKind: nextKind };
    }
    const supervisor = new SupervisorOverlay({
      mountRoot: ctx?.overlayRoot || doc?.body || null,
      rpc,
      getSnapshot: getLatestSnapshot,
      subscribe,
      onJumpToBubbleLens: jumpToBubbleLens,
      onPanicRevoke: ctx?.onPanicRevoke || null
    });
    function toggleSupervisorOverlay(forceState = void 0) {
      if (typeof forceState === "boolean") {
        return forceState ? supervisor.open() : Promise.resolve(supervisor.close());
      }
      return supervisor.toggle();
    }
    const onCaptureKeyDown = (event) => {
      if (isSupervisorQuakeShortcut(event)) {
        if (typeof event.preventDefault === "function") event.preventDefault();
        if (typeof event.stopPropagation === "function") event.stopPropagation();
        if (typeof event.stopImmediatePropagation === "function") event.stopImmediatePropagation();
        toggleSupervisorOverlay();
        return;
      }
      if (isHoodLatchShellShortcut(event)) {
        if (typeof event.preventDefault === "function") event.preventDefault();
        if (typeof event.stopPropagation === "function") event.stopPropagation();
        if (typeof event.stopImmediatePropagation === "function") event.stopImmediatePropagation();
        unlockOrCycleHoodLatchLenses();
      }
    };
    if (keyTarget && typeof keyTarget.addEventListener === "function") {
      keyTarget.addEventListener("keydown", onCaptureKeyDown, { capture: true });
      cleanups.push(
        () => keyTarget.removeEventListener("keydown", onCaptureKeyDown, { capture: true })
      );
    }
    function renderTerminalLens2(arg1 = {}, maybeBubble = null) {
      const opts = arg1 && typeof arg1 === "object" && "container" in arg1 ? arg1 : { container: arg1, bubble: maybeBubble };
      return renderTerminalLens({
        container: opts.container,
        bubble: opts.bubble,
        snapshot: opts.snapshot || getLatestSnapshot(),
        rpc: normalizeRpcFn(opts.rpc) || rpc,
        subscribe: opts.subscribe || subscribe,
        initialCols: opts.initialCols,
        initialRows: opts.initialRows
      });
    }
    function renderTraceLens2(arg1 = {}, maybeBubble = null) {
      const opts = arg1 && typeof arg1 === "object" && "container" in arg1 ? arg1 : { container: arg1, bubble: maybeBubble };
      return renderTraceLens({
        container: opts.container,
        bubble: opts.bubble,
        snapshot: opts.snapshot || getLatestSnapshot(),
        rpc: normalizeRpcFn(opts.rpc) || rpc,
        subscribe: opts.subscribe || subscribe,
        limit: opts.limit
      });
    }
    function destroy() {
      supervisor.destroy();
      while (cleanups.length > 0) {
        const fn = cleanups.pop();
        try {
          fn();
        } catch {
        }
      }
      subscribers.clear();
    }
    const api = {
      renderTerminalLens: renderTerminalLens2,
      renderTraceLens: renderTraceLens2,
      toggleSupervisorOverlay,
      destroy,
      // Additional power-user & host-integration hooks
      supervisor,
      unlockOrCycleHoodLatchLenses,
      jumpToBubbleLens,
      handleEvent: dispatchDaemonEvent,
      onEvent: dispatchDaemonEvent
    };
    if (ctx && typeof ctx === "object") {
      ctx.hoodLatch = api;
    }
    return api;
  }
  var import_meta2, hood_latch_default;
  var init_hood_latch = __esm({
    "minos/apps/agentshell/src/hood-latch/index.js"() {
      init_vt100_terminal();
      init_trace_inspector();
      init_supervisor_overlay();
      import_meta2 = {};
      hood_latch_default = initHoodLatch;
    }
  });

  // minos/apps/agentshell/src/adaptation/profile-engine.js
  var ERR_GUARDRAIL_CONTRAST = -32010;
  var ERR_PROTECTED_CHROME = -32011;
  var ERR_SANITIZATION_FAILED = -32012;
  var ERR_ROLLBACK_EMPTY = -32013;
  var ERR_INVALID_PARAMS = -32602;
  var PROTECTED_SHORTCUTS = Object.freeze([
    "Ctrl+Backquote",
    "Ctrl+Shift+Backquote",
    "Ctrl+Alt+R",
    "Super",
    "Escape"
  ]);
  var PROTECTED_ACTIONS = Object.freeze([
    "system.omni_launcher",
    "system.toggle_terminal",
    "system.cycle_terminal",
    "system.panic_revoke",
    "system.reset_ui",
    "system.cancel_or_escape",
    "panic_revoke",
    "reset_ui",
    "omni_input",
    "approval_gates"
  ]);
  var VALID_THEMES = Object.freeze(["dark", "light"]);
  var VALID_SHADERS = Object.freeze([
    "metaball-aurora",
    "calm-paper",
    "cyber-grid",
    "minimal-matte"
  ]);
  var VALID_TOPOLOGIES = Object.freeze([
    "orbital-cluster",
    "docked-columns",
    "focus-zen",
    "grid-bento"
  ]);
  var VALID_DENSITIES = Object.freeze(["airy", "comfortable", "compact"]);
  var VALID_LENS_NAVS = Object.freeze([
    "floating-pills",
    "vertical-rail",
    "keybind-tabs",
    "minimal-breadcrumbs"
  ]);
  var VALID_LANDING_LENSES = Object.freeze([
    "todo",
    "emails",
    "chart",
    "pdf",
    "last-used"
  ]);
  var VALID_FONT_PRESETS = Object.freeze([
    "system",
    "geometric",
    "editorial",
    "mono"
  ]);
  var FORBIDDEN_INJECTION_TOKENS = [
    "url(",
    "@import",
    "javascript:",
    "vbscript:",
    "data:text/html",
    "data:application",
    "<script",
    "<\/script",
    "</style",
    "<iframe",
    "expression("
  ];
  var GuardrailViolationError = class extends Error {
    constructor(code, message, data = null) {
      super(message);
      this.name = "GuardrailViolationError";
      this.code = code;
      this.data = data;
    }
  };
  function createDefaultDarkPalette() {
    return {
      bg_void: "#0B0E14",
      surface_glass: "#151B26",
      text_primary: "#F3F5F8",
      text_secondary: "#9BA7B8",
      accent_primary: "#38BDF8",
      accent_secondary: "#A78BFA"
    };
  }
  function createDefaultLightPalette() {
    return {
      bg_void: "#F6F4EF",
      surface_glass: "#ECE8DF",
      text_primary: "#18181B",
      text_secondary: "#3F3F46",
      accent_primary: "#1D4ED8",
      accent_secondary: "#0F766E"
    };
  }
  function createEnforcedTrustAnchors() {
    return {
      panic_revoke_visible: true,
      approval_gates_enforced: true,
      omni_input_visible: true,
      reset_ui_accessible: true
    };
  }
  function createDefaultUiProfile() {
    return {
      styles: {
        theme_mode: "dark",
        palette: createDefaultDarkPalette(),
        shader_preset: "metaball-aurora",
        glass_blur_px: 20,
        surface_opacity: 0.82,
        motion: {
          spring_stiffness: 1,
          drift_scale: 0.75,
          reduced_motion: false
        },
        typography: {
          font_scale: 1,
          font_preset: "system"
        }
      },
      layout: {
        topology: "orbital-cluster",
        detail_split_ratio: 0.42,
        card_density: "comfortable",
        max_active_bubbles: 5
      },
      navigation: {
        lens_nav_style: "floating-pills",
        default_landing_lens: "last-used",
        show_voice_hints: true,
        custom_perspectives: {},
        custom_keybindings: {}
      },
      trust_anchors: createEnforcedTrustAnchors()
    };
  }
  var STUDIO_PRESETS = Object.freeze([
    {
      id: "minos-orizzonte",
      title: "MinOS Orizzonte",
      subtitle: "Aurora organica \xB7 Cluster orbitale",
      reason: "Preset: MinOS Orizzonte",
      patch: {
        styles: {
          theme_mode: "dark",
          palette: createDefaultDarkPalette(),
          shader_preset: "metaball-aurora",
          glass_blur_px: 20,
          surface_opacity: 0.82,
          typography: { font_preset: "system", font_scale: 1 }
        },
        layout: {
          topology: "orbital-cluster",
          detail_split_ratio: 0.42,
          card_density: "comfortable",
          max_active_bubbles: 5
        },
        navigation: {
          lens_nav_style: "floating-pills"
        }
      }
    },
    {
      id: "carta-calma",
      title: "Carta Calma",
      subtitle: "Chiaro editoriale \xB7 Colonne ordinate",
      reason: "Preset: Carta Calma (Light Editorial Columns)",
      patch: {
        styles: {
          theme_mode: "light",
          palette: createDefaultLightPalette(),
          shader_preset: "calm-paper",
          glass_blur_px: 14,
          surface_opacity: 0.9,
          typography: { font_preset: "editorial", font_scale: 1.02 }
        },
        layout: {
          topology: "docked-columns",
          detail_split_ratio: 0.38,
          card_density: "comfortable",
          max_active_bubbles: 6
        },
        navigation: {
          lens_nav_style: "minimal-breadcrumbs"
        }
      }
    },
    {
      id: "cyber-telemetry",
      title: "Telemetria Cyber",
      subtitle: "Griglia tecnica \xB7 Bento & Alt+1..9",
      reason: "Preset: Telemetria Cyber (Dense Bento)",
      patch: {
        styles: {
          theme_mode: "dark",
          palette: {
            bg_void: "#070B12",
            surface_glass: "#0F172A",
            text_primary: "#ECFEFF",
            text_secondary: "#94A3B8",
            accent_primary: "#22D3EE",
            accent_secondary: "#34D399"
          },
          shader_preset: "cyber-grid",
          glass_blur_px: 12,
          surface_opacity: 0.88,
          typography: { font_preset: "mono", font_scale: 0.96 }
        },
        layout: {
          topology: "grid-bento",
          detail_split_ratio: 0.36,
          card_density: "compact",
          max_active_bubbles: 8
        },
        navigation: {
          lens_nav_style: "keybind-tabs"
        }
      }
    },
    {
      id: "focus-zen-matte",
      title: "Zen Monolitico",
      subtitle: "Matte architettonico \xB7 Singolo eroe",
      reason: "Preset: Zen Monolitico (Deep Focus)",
      patch: {
        styles: {
          theme_mode: "dark",
          palette: {
            bg_void: "#101216",
            surface_glass: "#1A1E24",
            text_primary: "#F4F4F6",
            text_secondary: "#A1A8B3",
            accent_primary: "#818CF8",
            accent_secondary: "#F59E0B"
          },
          shader_preset: "minimal-matte",
          glass_blur_px: 24,
          surface_opacity: 0.86,
          typography: { font_preset: "geometric", font_scale: 1.05 }
        },
        layout: {
          topology: "focus-zen",
          detail_split_ratio: 0.45,
          card_density: "airy",
          max_active_bubbles: 5
        },
        navigation: {
          lens_nav_style: "vertical-rail"
        }
      }
    }
  ]);
  function parseHexColor(input) {
    if (typeof input !== "string") {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `invalid color '${String(input)}': expected hex string`
      );
    }
    const trimmed = input.trim();
    if (!trimmed.startsWith("#")) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `invalid color '${input}': must start with '#' (#RRGGBB or #RRGGBBAA)`
      );
    }
    const hex = trimmed.slice(1);
    if (hex.length !== 6 && hex.length !== 8) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `invalid hex color '${input}': expected 6 or 8 hex digits, got ${hex.length}`
      );
    }
    if (!/^[0-9a-fA-F]+$/.test(hex)) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `invalid hex color '${input}': contains non-hex characters`
      );
    }
    const r = parseInt(hex.slice(0, 2), 16) / 255;
    const g = parseInt(hex.slice(2, 4), 16) / 255;
    const b = parseInt(hex.slice(4, 6), 16) / 255;
    const a = hex.length === 8 ? parseInt(hex.slice(6, 8), 16) / 255 : 1;
    return { r, g, b, a };
  }
  function hexToRgbVec3(input, fallback = [0.22, 0.74, 0.97]) {
    try {
      const c = parseHexColor(input);
      return [c.r, c.g, c.b];
    } catch {
      return fallback;
    }
  }
  function hexToRgbaCss(input, alphaOverride = 1) {
    try {
      const c = parseHexColor(input);
      const a = Math.max(0, Math.min(1, c.a * alphaOverride));
      return `rgba(${Math.round(c.r * 255)}, ${Math.round(c.g * 255)}, ${Math.round(c.b * 255)}, ${a.toFixed(3)})`;
    } catch {
      return `rgba(21, 27, 38, ${alphaOverride})`;
    }
  }
  function compositeOver(fg, backdrop, opacityScale = 1) {
    const alpha = Math.max(0, Math.min(1, fg.a * opacityScale));
    return {
      r: fg.r * alpha + backdrop.r * (1 - alpha),
      g: fg.g * alpha + backdrop.g * (1 - alpha),
      b: fg.b * alpha + backdrop.b * (1 - alpha),
      a: 1
    };
  }
  function relativeLuminance(rgba) {
    const linearize = (channel) => {
      const c = Math.max(0, Math.min(1, channel));
      return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * linearize(rgba.r) + 0.7152 * linearize(rgba.g) + 0.0722 * linearize(rgba.b);
  }
  function contrastRatio(c1, c2) {
    const l1 = relativeLuminance(c1);
    const l2 = relativeLuminance(c2);
    const hi = Math.max(l1, l2);
    const lo = Math.min(l1, l2);
    return (hi + 0.05) / (lo + 0.05);
  }
  function round2(v) {
    return Math.round(v * 100) / 100;
  }
  function sanitizeUiString(field, value, maxLen = 280) {
    if (typeof value !== "string") {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `field '${field}' must be a string`
      );
    }
    if ([...value].length > maxLen) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `field '${field}' exceeds maximum length of ${maxLen} characters`
      );
    }
    for (let i = 0; i < value.length; i++) {
      const code = value.charCodeAt(i);
      if (code === 0 || code < 32 && code !== 9 && code !== 10) {
        throw new GuardrailViolationError(
          ERR_SANITIZATION_FAILED,
          `field '${field}' contains forbidden control characters`
        );
      }
    }
    const lower = value.toLowerCase();
    for (const tok of FORBIDDEN_INJECTION_TOKENS) {
      if (lower.includes(tok)) {
        throw new GuardrailViolationError(
          ERR_SANITIZATION_FAILED,
          `field '${field}' contains forbidden injection pattern '${tok}'`
        );
      }
    }
    if (value.includes("{") || value.includes("}") || value.includes(";")) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `field '${field}' contains forbidden CSS syntax delimiter ('{', '}', or ';')`
      );
    }
  }
  function normalizeShortcut(chord) {
    if (typeof chord !== "string") return "";
    let hasCtrl = false;
    let hasAlt = false;
    let hasShift = false;
    let hasSuper = false;
    let keyPart = null;
    for (const raw of chord.split("+").map((s) => s.trim()).filter(Boolean)) {
      const low = raw.toLowerCase();
      if (low === "ctrl" || low === "control") hasCtrl = true;
      else if (low === "alt" || low === "option") hasAlt = true;
      else if (low === "shift") hasShift = true;
      else if (["super", "meta", "cmd", "command", "win", "logo"].includes(low)) {
        hasSuper = true;
      } else if (["`", "backquote", "grave", "backtick"].includes(low)) {
        keyPart = "Backquote";
      } else if (low === "esc" || low === "escape") {
        keyPart = "Escape";
      } else {
        keyPart = raw.length === 1 ? raw.toUpperCase() : raw[0].toUpperCase() + raw.slice(1);
      }
    }
    const parts = [];
    if (hasCtrl) parts.push("Ctrl");
    if (hasAlt) parts.push("Alt");
    if (hasShift) parts.push("Shift");
    if (hasSuper) parts.push("Super");
    if (keyPart) parts.push(keyPart);
    return parts.join("+");
  }
  function isProtectedShortcut(chord) {
    const norm = normalizeShortcut(chord).toLowerCase();
    return PROTECTED_SHORTCUTS.some((p) => p.toLowerCase() === norm);
  }
  function isProtectedAction(action) {
    if (typeof action !== "string") return false;
    const trimmed = action.trim().toLowerCase();
    return PROTECTED_ACTIONS.includes(trimmed);
  }
  function normalizeEnumToken(val, allowed, fieldName) {
    if (typeof val !== "string") {
      throw new GuardrailViolationError(
        ERR_INVALID_PARAMS,
        `invalid ${fieldName}: expected string`
      );
    }
    const kebab = val.trim().toLowerCase().replace(/_/g, "-");
    if (!allowed.includes(kebab)) {
      throw new GuardrailViolationError(
        ERR_INVALID_PARAMS,
        `invalid ${fieldName} '${val}': expected one of ${allowed.join(", ")}`
      );
    }
    return kebab;
  }
  function checkRange(field, val, min, max) {
    if (typeof val !== "number" || !Number.isFinite(val) || val < min - 1e-5 || val > max + 1e-5) {
      throw new GuardrailViolationError(
        ERR_INVALID_PARAMS,
        `field '${field}' (${String(val)}) out of bounds (${min}..=${max})`
      );
    }
  }
  function clampFloat(field, val, min, max, warnings) {
    if (typeof val !== "number" || !Number.isFinite(val)) {
      throw new GuardrailViolationError(
        ERR_INVALID_PARAMS,
        `field '${field}' must be a finite number`
      );
    }
    if (val < min) {
      warnings.push(`clamped '${field}' from ${val.toFixed(3)} to minimum ${min.toFixed(2)}`);
      return min;
    }
    if (val > max) {
      warnings.push(`clamped '${field}' from ${val.toFixed(3)} to maximum ${max.toFixed(2)}`);
      return max;
    }
    return val;
  }
  function clampInt(field, val, min, max, warnings) {
    if (typeof val !== "number" || !Number.isFinite(val)) {
      throw new GuardrailViolationError(
        ERR_INVALID_PARAMS,
        `field '${field}' must be a finite integer`
      );
    }
    const n = Math.round(val);
    if (n < min) {
      warnings.push(`clamped '${field}' from ${n} to minimum ${min}`);
      return min;
    }
    if (n > max) {
      warnings.push(`clamped '${field}' from ${n} to maximum ${max}`);
      return max;
    }
    return n;
  }
  function validateUiProfile(profile) {
    if (!profile || typeof profile !== "object") {
      throw new GuardrailViolationError(ERR_INVALID_PARAMS, "profile must be an object");
    }
    const anchors = profile.trust_anchors;
    if (!anchors || anchors.panic_revoke_visible !== true || anchors.approval_gates_enforced !== true || anchors.omni_input_visible !== true || anchors.reset_ui_accessible !== true) {
      throw new GuardrailViolationError(
        ERR_PROTECTED_CHROME,
        "all OS trust anchors (panic_revoke_visible, approval_gates_enforced, omni_input_visible, reset_ui_accessible) must remain true"
      );
    }
    const styles = profile.styles || {};
    const layout = profile.layout || {};
    const nav = profile.navigation || {};
    normalizeEnumToken(styles.theme_mode, VALID_THEMES, "theme_mode");
    normalizeEnumToken(styles.shader_preset, VALID_SHADERS, "shader_preset");
    normalizeEnumToken(styles.typography?.font_preset ?? "system", VALID_FONT_PRESETS, "font_preset");
    normalizeEnumToken(layout.topology, VALID_TOPOLOGIES, "topology");
    normalizeEnumToken(layout.card_density, VALID_DENSITIES, "card_density");
    normalizeEnumToken(nav.lens_nav_style, VALID_LENS_NAVS, "lens_nav_style");
    normalizeEnumToken(nav.default_landing_lens ?? "last-used", VALID_LANDING_LENSES, "default_landing_lens");
    checkRange("glass_blur_px", styles.glass_blur_px, 0, 40);
    checkRange("surface_opacity", styles.surface_opacity, 0.35, 0.98);
    checkRange("spring_stiffness", styles.motion?.spring_stiffness ?? 1, 0.4, 2);
    checkRange("drift_scale", styles.motion?.drift_scale ?? 0.75, 0, 2);
    checkRange("font_scale", styles.typography?.font_scale ?? 1, 0.85, 1.5);
    checkRange("detail_split_ratio", layout.detail_split_ratio, 0.25, 0.65);
    checkRange("max_active_bubbles", layout.max_active_bubbles, 3, 12);
    const keybindings = nav.custom_keybindings || {};
    const kbEntries = Object.entries(keybindings);
    if (kbEntries.length > 128) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        "custom_keybindings exceeds maximum of 128 entries"
      );
    }
    for (const [action, chord] of kbEntries) {
      sanitizeUiString("keybinding.action", action, 64);
      sanitizeUiString("keybinding.chord", chord, 64);
      if (isProtectedAction(action)) {
        throw new GuardrailViolationError(
          ERR_PROTECTED_CHROME,
          `protected OS action '${action}' cannot be rebound`
        );
      }
      if (!chord.trim() || ["disabled", "none"].includes(chord.trim().toLowerCase())) {
        throw new GuardrailViolationError(
          ERR_SANITIZATION_FAILED,
          `keybinding for '${action}' cannot be empty or disabled`
        );
      }
      if (isProtectedShortcut(chord) || isProtectedShortcut(action)) {
        throw new GuardrailViolationError(
          ERR_PROTECTED_CHROME,
          `reserved OS trust shortcut '${chord}' cannot be rebound`
        );
      }
    }
    const perspectives = nav.custom_perspectives || {};
    const perspEntries = Object.entries(perspectives);
    if (perspEntries.length > 32) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        "custom_perspectives exceeds maximum of 32 entries"
      );
    }
    for (const [id, persp] of perspEntries) {
      sanitizeUiString("perspective_id", id, 64);
      if (persp && typeof persp.title === "string") {
        sanitizeUiString("perspective.title", persp.title, 280);
      }
    }
    const pal = styles.palette || {};
    const bgVoid = parseHexColor(pal.bg_void);
    if (bgVoid.a < 0.999) {
      throw new GuardrailViolationError(
        ERR_SANITIZATION_FAILED,
        `palette.bg_void '${pal.bg_void}' must be fully opaque (alpha = FF)`
      );
    }
    const surfaceRaw = parseHexColor(pal.surface_glass);
    const textPrimaryRaw = parseHexColor(pal.text_primary);
    const textSecondaryRaw = parseHexColor(pal.text_secondary);
    parseHexColor(pal.accent_primary);
    parseHexColor(pal.accent_secondary);
    const blendedSurface = compositeOver(surfaceRaw, bgVoid, styles.surface_opacity);
    const tpOnVoid = compositeOver(textPrimaryRaw, bgVoid, 1);
    const tpOnSurface = compositeOver(textPrimaryRaw, blendedSurface, 1);
    const tsOnVoid = compositeOver(textSecondaryRaw, bgVoid, 1);
    const tsOnSurface = compositeOver(textSecondaryRaw, blendedSurface, 1);
    const rTpVoid = contrastRatio(tpOnVoid, bgVoid);
    const rTpSurf = contrastRatio(tpOnSurface, blendedSurface);
    const rTsVoid = contrastRatio(tsOnVoid, bgVoid);
    const rTsSurf = contrastRatio(tsOnSurface, blendedSurface);
    const computed = {
      text_primary_vs_void: round2(rTpVoid),
      text_primary_vs_blended_surface: round2(rTpSurf),
      text_secondary_vs_void: round2(rTsVoid),
      text_secondary_vs_blended_surface: round2(rTsSurf)
    };
    if (rTpVoid < 4.5) {
      throw new GuardrailViolationError(
        ERR_GUARDRAIL_CONTRAST,
        `text_primary (${pal.text_primary}) vs bg_void (${pal.bg_void}) contrast ${rTpVoid.toFixed(2)}:1 is below WCAG AA 4.5:1`,
        { computed_contrast: computed }
      );
    }
    if (rTpSurf < 4.5) {
      throw new GuardrailViolationError(
        ERR_GUARDRAIL_CONTRAST,
        `text_primary (${pal.text_primary}) vs blended_surface (${pal.surface_glass} @ ${styles.surface_opacity.toFixed(2)}) contrast ${rTpSurf.toFixed(2)}:1 is below WCAG AA 4.5:1`,
        { computed_contrast: computed }
      );
    }
    if (rTsVoid < 3) {
      throw new GuardrailViolationError(
        ERR_GUARDRAIL_CONTRAST,
        `text_secondary (${pal.text_secondary}) vs bg_void (${pal.bg_void}) contrast ${rTsVoid.toFixed(2)}:1 is below minimum 3.0:1`,
        { computed_contrast: computed }
      );
    }
    if (rTsSurf < 3) {
      throw new GuardrailViolationError(
        ERR_GUARDRAIL_CONTRAST,
        `text_secondary (${pal.text_secondary}) vs blended_surface (${pal.surface_glass}) contrast ${rTsSurf.toFixed(2)}:1 is below minimum 3.0:1`,
        { computed_contrast: computed }
      );
    }
    return computed;
  }
  function cloneUiProfile(profile) {
    return JSON.parse(JSON.stringify(profile));
  }
  function applyUiProfilePatch(baseProfile, patch, reason = "UI profile customization") {
    if (!patch || typeof patch !== "object" || Array.isArray(patch)) {
      throw new GuardrailViolationError(ERR_INVALID_PARAMS, "UI patch must be a JSON object");
    }
    sanitizeUiString("reason", String(reason ?? "UI adaptation"), 280);
    const anchorChecks = [
      ["panic_revoke_visible", patch.panic_revoke_visible],
      ["approval_gates_enforced", patch.approval_gates_enforced],
      ["omni_input_visible", patch.omni_input_visible],
      ["reset_ui_accessible", patch.reset_ui_accessible],
      ["trust_anchors.panic_revoke_visible", patch.trust_anchors?.panic_revoke_visible],
      ["trust_anchors.approval_gates_enforced", patch.trust_anchors?.approval_gates_enforced],
      ["trust_anchors.omni_input_visible", patch.trust_anchors?.omni_input_visible],
      ["trust_anchors.reset_ui_accessible", patch.trust_anchors?.reset_ui_accessible]
    ];
    for (const [name, val] of anchorChecks) {
      if (val === false) {
        throw new GuardrailViolationError(
          ERR_PROTECTED_CHROME,
          `trust anchor '${name}' is an immutable OS invariant and cannot be disabled`
        );
      }
    }
    const candidate = cloneUiProfile(baseProfile || createDefaultUiProfile());
    candidate.trust_anchors = createEnforcedTrustAnchors();
    const warnings = [];
    const nextThemeRaw = patch.styles?.theme_mode ?? patch.theme_mode;
    const hasExplicitPalette = Boolean(patch.palette || patch.styles?.palette);
    if (nextThemeRaw !== void 0) {
      const nextTheme = normalizeEnumToken(nextThemeRaw, VALID_THEMES, "theme_mode");
      if (nextTheme !== candidate.styles.theme_mode && !hasExplicitPalette) {
        candidate.styles.palette = nextTheme === "light" ? createDefaultLightPalette() : createDefaultDarkPalette();
      }
      candidate.styles.theme_mode = nextTheme;
    }
    const mergePalette = (palPatch) => {
      if (!palPatch || typeof palPatch !== "object") return;
      for (const key of [
        "bg_void",
        "surface_glass",
        "text_primary",
        "text_secondary",
        "accent_primary",
        "accent_secondary"
      ]) {
        if (palPatch[key] !== void 0 && palPatch[key] !== null) {
          candidate.styles.palette[key] = String(palPatch[key]).trim();
        }
      }
    };
    mergePalette(patch.palette);
    mergePalette(patch.styles?.palette);
    const shaderRaw = patch.styles?.shader_preset ?? patch.shader_preset;
    if (shaderRaw !== void 0) {
      candidate.styles.shader_preset = normalizeEnumToken(shaderRaw, VALID_SHADERS, "shader_preset");
    }
    const blurRaw = patch.styles?.glass_blur_px ?? patch.glass_blur_px;
    if (blurRaw !== void 0) {
      candidate.styles.glass_blur_px = clampInt("glass_blur_px", blurRaw, 0, 40, warnings);
    }
    const opacityRaw = patch.styles?.surface_opacity ?? patch.surface_opacity;
    if (opacityRaw !== void 0) {
      candidate.styles.surface_opacity = clampFloat(
        "surface_opacity",
        opacityRaw,
        0.35,
        0.98,
        warnings
      );
    }
    const stiffRaw = patch.styles?.motion?.spring_stiffness ?? patch.styles?.spring_stiffness ?? patch.motion?.spring_stiffness ?? patch.spring_stiffness;
    if (stiffRaw !== void 0) {
      candidate.styles.motion.spring_stiffness = clampFloat(
        "spring_stiffness",
        stiffRaw,
        0.4,
        2,
        warnings
      );
    }
    const driftRaw = patch.styles?.motion?.drift_scale ?? patch.styles?.drift_scale ?? patch.motion?.drift_scale ?? patch.drift_scale;
    if (driftRaw !== void 0) {
      candidate.styles.motion.drift_scale = clampFloat("drift_scale", driftRaw, 0, 2, warnings);
    }
    const rmRaw = patch.styles?.motion?.reduced_motion ?? patch.styles?.reduced_motion ?? patch.motion?.reduced_motion ?? patch.reduced_motion;
    if (typeof rmRaw === "boolean") {
      candidate.styles.motion.reduced_motion = rmRaw;
    }
    const fontScaleRaw = patch.styles?.typography?.font_scale ?? patch.styles?.font_scale ?? patch.typography?.font_scale ?? patch.font_scale;
    if (fontScaleRaw !== void 0) {
      candidate.styles.typography.font_scale = clampFloat(
        "font_scale",
        fontScaleRaw,
        0.85,
        1.5,
        warnings
      );
    }
    const fontPresetRaw = patch.styles?.typography?.font_preset ?? patch.styles?.font_preset ?? patch.typography?.font_preset ?? patch.font_preset;
    if (fontPresetRaw !== void 0) {
      candidate.styles.typography.font_preset = normalizeEnumToken(
        fontPresetRaw,
        VALID_FONT_PRESETS,
        "font_preset"
      );
    }
    const topologyRaw = patch.layout?.topology ?? patch.topology;
    if (topologyRaw !== void 0) {
      candidate.layout.topology = normalizeEnumToken(topologyRaw, VALID_TOPOLOGIES, "topology");
    }
    const splitRaw = patch.layout?.detail_split_ratio ?? patch.detail_split_ratio;
    if (splitRaw !== void 0) {
      candidate.layout.detail_split_ratio = clampFloat(
        "detail_split_ratio",
        splitRaw,
        0.25,
        0.65,
        warnings
      );
    }
    const densityRaw = patch.layout?.card_density ?? patch.card_density;
    if (densityRaw !== void 0) {
      candidate.layout.card_density = normalizeEnumToken(densityRaw, VALID_DENSITIES, "card_density");
    }
    const maxBubblesRaw = patch.layout?.max_active_bubbles ?? patch.max_active_bubbles;
    if (maxBubblesRaw !== void 0) {
      candidate.layout.max_active_bubbles = clampInt(
        "max_active_bubbles",
        maxBubblesRaw,
        3,
        12,
        warnings
      );
    }
    const lensNavRaw = patch.navigation?.lens_nav_style ?? patch.lens_nav_style;
    if (lensNavRaw !== void 0) {
      candidate.navigation.lens_nav_style = normalizeEnumToken(
        lensNavRaw,
        VALID_LENS_NAVS,
        "lens_nav_style"
      );
    }
    const landingRaw = patch.navigation?.default_landing_lens ?? patch.default_landing_lens;
    if (landingRaw !== void 0) {
      candidate.navigation.default_landing_lens = normalizeEnumToken(
        landingRaw,
        VALID_LANDING_LENSES,
        "default_landing_lens"
      );
    }
    const voiceHintsRaw = patch.navigation?.show_voice_hints ?? patch.show_voice_hints;
    if (typeof voiceHintsRaw === "boolean") {
      candidate.navigation.show_voice_hints = voiceHintsRaw;
    }
    const customKb = patch.navigation?.custom_keybindings ?? patch.custom_keybindings;
    if (customKb && typeof customKb === "object") {
      candidate.navigation.custom_keybindings = {
        ...candidate.navigation.custom_keybindings,
        ...customKb
      };
    }
    const customPersp = patch.navigation?.custom_perspectives ?? patch.custom_perspectives;
    if (customPersp && typeof customPersp === "object") {
      candidate.navigation.custom_perspectives = {
        ...candidate.navigation.custom_perspectives,
        ...customPersp
      };
    }
    const computed_contrast = validateUiProfile(candidate);
    return {
      profile: candidate,
      computed_contrast,
      warnings
    };
  }
  function parseNaturalUiIntent(rawText) {
    if (typeof rawText !== "string") return null;
    const text = rawText.trim();
    const lower = text.toLowerCase();
    if (lower === "personalizza ui" || lower === "customize ui" || lower === "apri studio" || lower === "ui studio" || lower === "personalizza") {
      return { kind: "open_studio" };
    }
    if (lower === "reset ui" || lower === "ripristina ui" || lower === "factory reset ui") {
      return { kind: "reset", reason: `Natural command: ${text}` };
    }
    if (lower === "undo ui" || lower === "annulla ui" || lower === "rollback ui") {
      return { kind: "rollback", reason: `Natural command: ${text}` };
    }
    const mentionsUiTarget = /\b(ui|interfaccia|tema|theme|layout|topologia|shader|colonne|columns|bento|zen|orbitale|orbital)\b/i.test(
      lower
    );
    if (!mentionsUiTarget) return null;
    const patch = { styles: {}, layout: {}, navigation: {} };
    let matched = false;
    if (/\b(chiar[ao]|light|carta|giorno)\b/.test(lower)) {
      patch.styles.theme_mode = "light";
      matched = true;
    } else if (/\b(scur[ao]|dark|notte)\b/.test(lower)) {
      patch.styles.theme_mode = "dark";
      matched = true;
    }
    if (/\b(colonn[ae]|columns|docked|lineare)\b/.test(lower)) {
      patch.layout.topology = "docked-columns";
      matched = true;
    } else if (/\b(bento|griglia|grid)\b/.test(lower)) {
      patch.layout.topology = "grid-bento";
      matched = true;
    } else if (/\b(zen|monolit[a-z]*|focus singolo)\b/.test(lower)) {
      patch.layout.topology = "focus-zen";
      matched = true;
    } else if (/\b(orbital[ei]?|cluster|bolle)\b/.test(lower)) {
      patch.layout.topology = "orbital-cluster";
      matched = true;
    }
    if (/\b(carta|paper|calma)\b/.test(lower)) {
      patch.styles.shader_preset = "calm-paper";
      matched = true;
    } else if (/\b(cyber|telemetria|radar)\b/.test(lower)) {
      patch.styles.shader_preset = "cyber-grid";
      matched = true;
    } else if (/\b(minimal[a-z]*|matte|opaco)\b/.test(lower)) {
      patch.styles.shader_preset = "minimal-matte";
      matched = true;
    } else if (/\b(aurora|metaball|organico)\b/.test(lower)) {
      patch.styles.shader_preset = "metaball-aurora";
      matched = true;
    }
    if (/\b(compatt[ao]|compact|denso)\b/.test(lower)) {
      patch.layout.card_density = "compact";
      matched = true;
    } else if (/\b(arios[ao]|airy|ampio)\b/.test(lower)) {
      patch.layout.card_density = "airy";
      matched = true;
    } else if (/\b(comfortable|normale)\b/.test(lower)) {
      patch.layout.card_density = "comfortable";
      matched = true;
    }
    if (/\b(keybind|scorciatoi[ae]|tabs)\b/.test(lower)) {
      patch.navigation.lens_nav_style = "keybind-tabs";
      matched = true;
    } else if (/\b(rail|vertical[ei]?)\b/.test(lower)) {
      patch.navigation.lens_nav_style = "vertical-rail";
      matched = true;
    } else if (/\b(breadcrumb[s]?|briciole)\b/.test(lower)) {
      patch.navigation.lens_nav_style = "minimal-breadcrumbs";
      matched = true;
    } else if (/\b(pill[s]?|pillole)\b/.test(lower)) {
      patch.navigation.lens_nav_style = "floating-pills";
      matched = true;
    }
    if (/\b(riduci movimento|reduced motion|fermo|senza animazioni)\b/.test(lower)) {
      patch.styles.motion = { reduced_motion: true };
      matched = true;
    }
    if (!matched) return null;
    if (Object.keys(patch.styles).length === 0) delete patch.styles;
    if (Object.keys(patch.layout).length === 0) delete patch.layout;
    if (Object.keys(patch.navigation).length === 0) delete patch.navigation;
    return {
      kind: "adapt",
      patch,
      reason: text
    };
  }
  var ProfileEngine = class {
    constructor({ doc = typeof document !== "undefined" ? document : null, onProfileApplied = null } = {}) {
      this.doc = doc;
      this.onProfileApplied = onProfileApplied;
      this.currentProfile = createDefaultUiProfile();
      this.currentContrast = validateUiProfile(this.currentProfile);
      this.lastGuardrailWarning = null;
      this._trustObserver = null;
    }
    getProfile() {
      return this.currentProfile;
    }
    getComputedContrast() {
      return this.currentContrast;
    }
    /**
     * Validates and applies a `UiProfile` to CSS custom properties and root
     * data-attributes. If `candidateProfile` violates WCAG AA contrast or
     * Protected OS Trust Chrome, rejects the corrupt update and retains the
     * last known valid profile!
     */
    applyProfile(candidateProfile) {
      let validProfile = candidateProfile;
      let contrast = null;
      let rejectedError = null;
      try {
        const normalized = cloneUiProfile(candidateProfile);
        contrast = validateUiProfile(normalized);
        validProfile = normalized;
        this.lastGuardrailWarning = null;
      } catch (err) {
        rejectedError = err;
        this.lastGuardrailWarning = err.message;
        validProfile = this.currentProfile || createDefaultUiProfile();
        contrast = validateUiProfile(validProfile);
      }
      this.currentProfile = validProfile;
      this.currentContrast = contrast;
      if (this.doc && this.doc.documentElement) {
        const root = this.doc.documentElement;
        const { styles, layout, navigation } = validProfile;
        const pal = styles.palette;
        root.dataset.theme = styles.theme_mode;
        root.dataset.topology = layout.topology;
        root.dataset.density = layout.card_density;
        root.dataset.lensNav = navigation.lens_nav_style;
        root.dataset.fontPreset = styles.typography.font_preset;
        root.dataset.shaderPreset = styles.shader_preset;
        root.dataset.reducedMotion = String(Boolean(styles.motion.reduced_motion));
        root.dataset.voiceHints = String(Boolean(navigation.show_voice_hints));
        root.style.colorScheme = styles.theme_mode;
        const vars = this.toCssVariables(validProfile);
        for (const [k, v] of Object.entries(vars)) {
          root.style.setProperty(k, v);
        }
        root.style.setProperty(
          "--minos-surface-rgba",
          hexToRgbaCss(pal.surface_glass, styles.surface_opacity)
        );
        root.style.setProperty(
          "--minos-surface-elevated-rgba",
          hexToRgbaCss(pal.surface_glass, Math.min(0.98, styles.surface_opacity + 0.1))
        );
        root.style.setProperty(
          "--minos-accent-glow",
          hexToRgbaCss(pal.accent_primary, 0.28)
        );
        this.enforceTrustChromeDom();
      }
      if (typeof this.onProfileApplied === "function") {
        this.onProfileApplied(this.currentProfile, this.currentContrast, rejectedError);
      }
      return {
        accepted: rejectedError === null,
        profile: this.currentProfile,
        computed_contrast: this.currentContrast,
        error: rejectedError
      };
    }
    toCssVariables(profile = this.currentProfile) {
      const { styles, layout } = profile;
      const pal = styles.palette;
      const fontStacks = {
        system: '-apple-system, BlinkMacSystemFont, "Inter", "Cantarell", "Noto Sans", system-ui, sans-serif',
        geometric: '"Plus Jakarta Sans", "Avenir Next", "Inter", "Segoe UI", system-ui, sans-serif',
        editorial: '"Iowan Old Style", "Charter", "Palatino Linotype", "Book Antiqua", Georgia, serif',
        mono: '"JetBrains Mono", "Fira Code", "SF Mono", ui-monospace, Menlo, monospace'
      };
      return {
        "--minos-bg-void": pal.bg_void,
        "--minos-surface-glass": pal.surface_glass,
        "--minos-text-primary": pal.text_primary,
        "--minos-text-secondary": pal.text_secondary,
        "--minos-accent-primary": pal.accent_primary,
        "--minos-accent-secondary": pal.accent_secondary,
        "--minos-glass-blur": `${styles.glass_blur_px}px`,
        "--minos-surface-opacity": String(styles.surface_opacity),
        "--minos-font-scale": String(styles.typography.font_scale),
        "--minos-font-family": fontStacks[styles.typography.font_preset] || fontStacks.system,
        "--minos-detail-split-ratio": String(layout.detail_split_ratio),
        "--minos-detail-left-pct": `${(layout.detail_split_ratio * 100).toFixed(1)}%`,
        "--minos-spring-stiffness": String(styles.motion.spring_stiffness),
        "--minos-drift-scale": String(styles.motion.drift_scale)
      };
    }
    /**
     * Non-bypassable client-side enforcement on Protected OS Trust Chrome elements:
     * - `[data-trust-anchor="panic-revoke"]`
     * - `[data-trust-anchor="omni-input"]`
     * - `[data-trust-anchor="approval-slot"]`
     * - `[data-trust-anchor="reset-ui"]`
     */
    enforceTrustChromeDom() {
      if (!this.doc || typeof this.doc.querySelectorAll !== "function") return 0;
      const anchors = this.doc.querySelectorAll("[data-trust-anchor]");
      let enforcedCount = 0;
      for (const el2 of anchors) {
        const kind = el2.getAttribute("data-trust-anchor");
        el2.removeAttribute("hidden");
        if (el2.getAttribute("aria-hidden") === "true") {
          el2.removeAttribute("aria-hidden");
        }
        if (el2.style) {
          if (el2.style.display === "none") el2.style.removeProperty("display");
          if (el2.style.visibility === "hidden") el2.style.visibility = "visible";
          if (el2.style.opacity !== "" && Number(el2.style.opacity) < 0.85) {
            el2.style.opacity = "1";
          }
          if (el2.style.pointerEvents === "none" && kind !== "approval-slot") {
            el2.style.pointerEvents = "auto";
          }
        }
        enforcedCount++;
      }
      return enforcedCount;
    }
    startTrustChromeWatchdog() {
      if (!this.doc || typeof MutationObserver === "undefined" || this._trustObserver) return;
      this.enforceTrustChromeDom();
      let guarding = false;
      this._trustObserver = new MutationObserver(() => {
        if (guarding) return;
        guarding = true;
        try {
          this.enforceTrustChromeDom();
        } finally {
          guarding = false;
        }
      });
      if (this.doc.body) {
        this._trustObserver.observe(this.doc.body, {
          subtree: true,
          attributes: true,
          attributeFilter: ["style", "hidden", "class"]
        });
      }
    }
    stopTrustChromeWatchdog() {
      if (this._trustObserver) {
        this._trustObserver.disconnect();
        this._trustObserver = null;
      }
    }
  };

  // minos/apps/agentshell/src/core/rpc-client.js
  var PROTOCOL_VERSION = "minosd/v1";
  var POP_UNDO_WINDOW_MS = 8e3;
  var ERR_NOT_FOUND = -32001;
  var ERR_POP_EXPIRED = -32002;
  var ERR_APPROVAL_TOKEN_INVALID = -32005;
  function tierForFocus(focusPct) {
    const pct = Math.max(0, Math.min(100, Math.round(Number(focusPct) || 0)));
    if (pct === 0) return "suspended";
    if (pct <= 14) return "local";
    if (pct <= 39) return "fast";
    return "frontier";
  }
  function rebalanceRoomFocus(bubbles, roomId, targetBubbleId, nextFocusPct) {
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
          o.model_tier = "suspended";
        }
      } else {
        let distributed = 0;
        others.forEach((o, i) => {
          if (i === others.length - 1) {
            o.focus_pct = Math.max(0, maxRemaining - distributed);
          } else {
            const scaled = Math.floor((o.focus_pct || 0) * maxRemaining / othersSum);
            o.focus_pct = scaled;
            distributed += scaled;
          }
          o.model_tier = tierForFocus(o.focus_pct);
        });
      }
    }
  }
  function createSeedSnapshot(nowMs = Date.now()) {
    const uiProfile = createDefaultUiProfile();
    return {
      protocol_version: PROTOCOL_VERSION,
      revision: 1,
      timestamp_ms: nowMs,
      active_room_id: "workspace",
      focused_bubble_id: "email-davide",
      rooms: [
        {
          room_id: "workspace",
          title: "Workspace",
          icon: "sparkles",
          working_dir: "/uxp/me/home/minos/workspace",
          default_rid_scope: ["ux://me/home/minos/workspace"],
          active_lens_id: "lns_davide_emails",
          perspective_name: "organic-focus",
          created_at_ms: nowMs
        },
        {
          room_id: "lavoro",
          title: "Lavoro",
          icon: "briefcase",
          working_dir: "/uxp/me/home/minos/lavoro",
          default_rid_scope: ["ux://me/home/lavoro"],
          active_lens_id: "lns_minos_todo",
          perspective_name: null,
          created_at_ms: nowMs
        },
        {
          room_id: "personale",
          title: "Personale",
          icon: "sun",
          working_dir: "/uxp/me/home/minos/personale",
          default_rid_scope: ["ux://me/home/personale"],
          active_lens_id: "lns_reading_pdf",
          perspective_name: null,
          created_at_ms: nowMs
        }
      ],
      bubbles: [
        {
          bubble_id: "email-davide",
          room_id: "workspace",
          title: "Email Davide",
          subtitle: "Sintesi thread Q1, allegato PDF & bozza risposta",
          status: "idle",
          focus_pct: 45,
          model_tier: "frontier",
          harness: "claude-code",
          archived: false,
          residency: { tier: "active", slot_index: 0, pinned: true },
          lease_ids: ["lease_workspace_davide_01"],
          pty_ids: [],
          lens_ids: [
            "lns_davide_emails",
            "lns_davide_todo",
            "lns_davide_chart",
            "lns_davide_pdf"
          ],
          active_lens_id: "lns_davide_emails",
          messages: [
            {
              message_id: "msg_seed_email_davide",
              role: "assistant",
              content: "Ho preparato il contesto completo per l'email di Davide: thread Q1, 2 azioni prioritarie, grafico SLA QueryEngine e PDF annotato a pagina 3.",
              timestamp_ms: nowMs - 12e4
            }
          ],
          workspace_dir: "/uxp/me/home/minos/workspace/email-davide/workspace",
          created_at_ms: nowMs - 6e5,
          last_active_at_ms: nowMs
        },
        {
          bubble_id: "query-engine",
          room_id: "workspace",
          title: "QueryEngine",
          subtitle: "Benchmark latenza ibrida BM25+Dense (p95 11.9 ms)",
          status: "idle",
          focus_pct: 30,
          model_tier: "fast",
          harness: "codex",
          archived: false,
          residency: { tier: "active", slot_index: 1, pinned: false },
          lease_ids: ["lease_workspace_sb_02"],
          pty_ids: [],
          lens_ids: ["lns_query-engine_chart"],
          active_lens_id: "lns_query-engine_chart",
          messages: [
            {
              message_id: "msg_seed_query-engine",
              role: "assistant",
              content: "Benchmark completati: la pipeline ibrida BM25+Dense riduce la latenza p99 da 29.4 ms a 18.2 ms su shard-4.",
              timestamp_ms: nowMs - 18e4
            }
          ],
          workspace_dir: "/uxp/me/home/minos/workspace/query-engine/workspace",
          created_at_ms: nowMs - 54e4,
          last_active_at_ms: nowMs - 6e4
        },
        {
          bubble_id: "report-vocali",
          room_id: "workspace",
          title: "Report vocali",
          subtitle: "Trascrizione & digest note vocali giornaliere",
          status: "idle",
          focus_pct: 15,
          model_tier: "fast",
          harness: "gemini",
          archived: false,
          residency: { tier: "active", slot_index: 2, pinned: false },
          lease_ids: ["lease_workspace_voc_03"],
          pty_ids: [],
          lens_ids: [],
          active_lens_id: null,
          messages: [
            {
              message_id: "msg_seed_report_vocali",
              role: "assistant",
              content: "3 report vocali sintetizzati e collegati ai task della stanza Workspace.",
              timestamp_ms: nowMs - 24e4
            }
          ],
          workspace_dir: "/uxp/me/home/minos/workspace/report-vocali/workspace",
          created_at_ms: nowMs - 48e4,
          last_active_at_ms: nowMs - 12e4
        },
        {
          bubble_id: "indexer",
          room_id: "workspace",
          title: "Indexer",
          subtitle: "Monitoraggio background pipeline & indicizzazione",
          status: "idle",
          focus_pct: 10,
          model_tier: "local",
          harness: "dsh",
          archived: false,
          residency: { tier: "active", slot_index: 3, pinned: false },
          lease_ids: ["lease_workspace_wol_04"],
          pty_ids: [],
          lens_ids: [],
          active_lens_id: null,
          messages: [
            {
              message_id: "msg_seed_indexer",
              role: "assistant",
              content: "Indicizzazione incrementale Indexer attiva in modalit\xE0 Local (batching 5m).",
              timestamp_ms: nowMs - 3e5
            }
          ],
          workspace_dir: "/uxp/me/home/minos/workspace/indexer/workspace",
          created_at_ms: nowMs - 42e4,
          last_active_at_ms: nowMs - 18e4
        },
        {
          bubble_id: "archivio-q4-workspace",
          room_id: "workspace",
          title: "Retrospettiva Q4",
          subtitle: "Note strategiche archiviate in Sediment",
          status: "completed",
          focus_pct: 0,
          model_tier: "suspended",
          harness: "mock",
          archived: true,
          residency: {
            tier: "sediment",
            archived_at_ms: nowMs - 36e5,
            reason: "user_archived"
          },
          lease_ids: [],
          pty_ids: [],
          lens_ids: [],
          active_lens_id: null,
          messages: [
            {
              message_id: "msg_seed_q4",
              role: "assistant",
              content: "Sintesi Q4 archiviata nel Sediment della stanza Workspace.",
              timestamp_ms: nowMs - 36e5
            }
          ],
          workspace_dir: "/uxp/me/home/minos/workspace/archivio-q4-workspace/workspace",
          created_at_ms: nowMs - 72e5,
          last_active_at_ms: nowMs - 36e5
        },
        {
          bubble_id: "minos-fabric",
          room_id: "lavoro",
          title: "MinOS UXP Fabric",
          subtitle: "minosd dual-transport & GuardrailValidator",
          status: "idle",
          focus_pct: 65,
          model_tier: "frontier",
          harness: "claude-code",
          archived: false,
          residency: { tier: "active", slot_index: 0, pinned: true },
          lease_ids: ["lease_lav_minos_01"],
          pty_ids: [],
          lens_ids: ["lns_minos_todo"],
          active_lens_id: "lns_minos_todo",
          messages: [
            {
              message_id: "msg_seed_minos_fabric",
              role: "assistant",
              content: "Sessione architetturale MinOS pronta (`minosd.sock` + `127.0.0.1:4319`).",
              timestamp_ms: nowMs - 9e4
            }
          ],
          workspace_dir: "/uxp/me/home/minos/lavoro/minos-fabric/workspace",
          created_at_ms: nowMs - 5e5,
          last_active_at_ms: nowMs - 9e4
        },
        {
          bubble_id: "cosmic-hud",
          room_id: "lavoro",
          title: "COSMIC HUD & Applet",
          subtitle: "WorkingOrb, lease minting & middle-click Panic Revoke",
          status: "idle",
          focus_pct: 35,
          model_tier: "fast",
          harness: "opencode",
          archived: false,
          residency: { tier: "active", slot_index: 1, pinned: false },
          lease_ids: ["lease_lav_hud_02"],
          pty_ids: [],
          lens_ids: [],
          active_lens_id: null,
          messages: [
            {
              message_id: "msg_seed_cosmic_hud",
              role: "assistant",
              content: "Sincronizzazione `minos-launcher` e `cosmic-applet-uxp` verificata.",
              timestamp_ms: nowMs - 15e4
            }
          ],
          workspace_dir: "/uxp/me/home/minos/lavoro/cosmic-hud/workspace",
          created_at_ms: nowMs - 4e5,
          last_active_at_ms: nowMs - 15e4
        },
        {
          bubble_id: "letture-calme",
          room_id: "personale",
          title: "Letture & Paper",
          subtitle: "Annotazioni Calm Computing & design spaziale",
          status: "idle",
          focus_pct: 50,
          model_tier: "frontier",
          harness: "gemini",
          archived: false,
          residency: { tier: "active", slot_index: 0, pinned: true },
          lease_ids: ["lease_pers_read_01"],
          pty_ids: [],
          lens_ids: ["lns_reading_pdf"],
          active_lens_id: "lns_reading_pdf",
          messages: [
            {
              message_id: "msg_seed_letture",
              role: "assistant",
              content: "Documento `Calm Computing Notes.pdf` aperto alla prima pagina.",
              timestamp_ms: nowMs - 2e5
            }
          ],
          workspace_dir: "/uxp/me/home/minos/personale/letture-calme/workspace",
          created_at_ms: nowMs - 3e5,
          last_active_at_ms: nowMs - 2e5
        }
      ],
      tasks: [
        {
          task_id: "tsk_davide_1",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Rispondere a Davide con tabella SLA QueryEngine aggiornata",
          notes: "Includere confronto p95/p99 W1-W4",
          status: "in_progress",
          priority: "high",
          updated_at_ms: nowMs
        },
        {
          task_id: "tsk_davide_2",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Verificare note PDF pagina 3 prima della call",
          notes: null,
          status: "todo",
          priority: "normal",
          updated_at_ms: nowMs
        },
        {
          task_id: "tsk_sb_1",
          room_id: "workspace",
          bubble_id: "query-engine",
          title: "Validare indice HNSW shard-4 sotto carico concorrente",
          notes: null,
          status: "in_progress",
          priority: "high",
          updated_at_ms: nowMs
        },
        {
          task_id: "tsk_vocali_1",
          room_id: "workspace",
          bubble_id: "report-vocali",
          title: "Trascrivere e sintetizzare 3 memo vocali mattutini",
          notes: null,
          status: "done",
          priority: "normal",
          updated_at_ms: nowMs
        },
        {
          task_id: "tsk_minos_1",
          room_id: "lavoro",
          bubble_id: "minos-fabric",
          title: "Verificare dual-transport minosd.sock + 127.0.0.1:4319",
          notes: null,
          status: "in_progress",
          priority: "critical",
          updated_at_ms: nowMs
        }
      ],
      lenses: [
        {
          lens_id: "lns_davide_emails",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Thread Email Davide (Q1 Roadmap)",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "emails",
            props: {
              unread_count: 2,
              messages: [
                {
                  id: "em-1",
                  from: "Davide Conti <alex@example.com>",
                  subject: "Allineamento milestone QueryEngine & SLA Q1",
                  snippet: "Ho allegato il PDF con i benchmark p99 e la checklist di rilascio.",
                  priority: "high"
                },
                {
                  id: "em-2",
                  from: "Elena Rostova <sam@example.com>",
                  subject: "Re: Allineamento milestone QueryEngine & SLA Q1",
                  snippet: "Confermo che l'isolamento SEP-1865 views.localhost \xE8 attivo.",
                  priority: "normal"
                }
              ]
            }
          }
        },
        {
          lens_id: "lns_davide_todo",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Azioni Email Davide",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "todo",
            props: { filter_bubble: "email-davide" }
          }
        },
        {
          lens_id: "lns_davide_chart",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Impatto SLA & Budget Q1",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "chart",
            props: {
              unit: "ms",
              labels: ["W1", "W2", "W3", "W4"],
              series: [
                { name: "Target SLA", values: [25, 25, 20, 20] },
                { name: "Measured p95", values: [22.4, 19.8, 17.1, 14.6] }
              ]
            }
          }
        },
        {
          lens_id: "lns_davide_pdf",
          room_id: "workspace",
          bubble_id: "email-davide",
          title: "Allegato: System-Q1-Architecture.pdf",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "pdf",
            props: {
              rid: "ux://me/home/workspace/docs/System-Q1-Architecture.pdf",
              pages: 12,
              active_page: 3,
              highlights: [
                "Sezione 3: Latenza QueryEngine < 15ms p95",
                "Sezione 5: Rollout graduale su Indexer e Report vocali"
              ]
            }
          }
        },
        {
          lens_id: "lns_query-engine_chart",
          room_id: "workspace",
          bubble_id: "query-engine",
          title: "QueryEngine Latency Benchmarks",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "chart",
            props: {
              unit: "ms",
              labels: ["p50", "p90", "p95", "p99"],
              series: [
                { name: "Hybrid BM25+Dense", values: [3.2, 8.4, 11.9, 18.2] },
                { name: "Baseline Dense", values: [6.1, 14.5, 19.7, 29.4] }
              ]
            }
          }
        },
        {
          lens_id: "lns_minos_todo",
          room_id: "lavoro",
          bubble_id: "minos-fabric",
          title: "MinOS Core Checklist",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "todo",
            props: { filter_bubble: "minos-fabric" }
          }
        },
        {
          lens_id: "lns_reading_pdf",
          room_id: "personale",
          bubble_id: "letture-calme",
          title: "Calm Computing Notes.pdf",
          opened_at_ms: nowMs,
          spec: {
            kind: "catalog",
            catalog_kind: "pdf",
            props: {
              rid: "ux://me/home/personale/calm-computing.pdf",
              pages: 24,
              active_page: 1,
              highlights: ["Calm Technology: informazione in periferia e al centro solo quando serve."]
            }
          }
        }
      ],
      approvals: [],
      ptys: [],
      active_leases: [
        {
          lease_id: "lease_workspace_davide_01",
          holder: "agent:email-davide (claude-code)",
          domains: ["pim", "craft"],
          rid_prefixes: ["ux://me/home/minos/workspace"],
          expires_at_ms: nowMs + 864e5
        },
        {
          lease_id: "lease_workspace_sb_02",
          holder: "agent:query-engine (codex)",
          domains: ["fabric", "craft"],
          rid_prefixes: ["ux://me/home/minos/workspace"],
          expires_at_ms: nowMs + 864e5
        },
        {
          lease_id: "lease_workspace_voc_03",
          holder: "agent:report-vocali (gemini)",
          domains: ["pim"],
          rid_prefixes: ["ux://me/home/minos/workspace"],
          expires_at_ms: nowMs + 864e5
        },
        {
          lease_id: "lease_workspace_wol_04",
          holder: "agent:indexer (dsh)",
          domains: ["fabric"],
          rid_prefixes: ["ux://me/home/minos/workspace"],
          expires_at_ms: nowMs + 864e5
        }
      ],
      focus_governor: {
        focus_pct: 60,
        active_tier: "frontier",
        default_harness: "claude-code"
      },
      pop_snapshots: [],
      pop_undo_buffer: [],
      ui_profile: uiProfile,
      ui_revision: 1,
      ui_history: {
        ui_revision: 1,
        can_rollback: false,
        entries: []
      }
    };
  }
  function normalizeSnapshot(raw, fallbackUiHistory = null) {
    if (!raw || typeof raw !== "object") return createSeedSnapshot();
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
      entries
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
    if (typeof Buffer !== "undefined") {
      return Buffer.from(str, "utf8").toString("base64");
    }
    const bytes = new TextEncoder().encode(str);
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin);
  }
  function decodeBase64Utf8(b64) {
    if (!b64) return "";
    if (typeof Buffer !== "undefined") {
      return Buffer.from(b64, "base64").toString("utf8");
    }
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new TextDecoder().decode(bytes);
  }
  function randomHexId(prefix, bytesLen = 6) {
    let out = "";
    for (let i = 0; i < bytesLen * 2; i++) {
      out += Math.floor(Math.random() * 16).toString(16);
    }
    return `${prefix}_${out}`;
  }
  var OfflineMinosdSimulator = class {
    constructor({ nowFn = () => Date.now(), onEvent = null } = {}) {
      this.nowFn = nowFn;
      this.onEvent = onEvent;
      this.state = createSeedSnapshot(this.nowFn());
      this._popVault = /* @__PURE__ */ new Map();
      this._uiSnapshots = [];
      this._ptyBuffers = /* @__PURE__ */ new Map();
      this._traces = /* @__PURE__ */ new Map();
      for (const b of this.state.bubbles) {
        this._traces.set(b.bubble_id, [
          {
            seq: 1,
            timestamp_ms: this.nowFn() - 45e3,
            bubble_id: b.bubble_id,
            kind: "session.ready",
            harness: b.harness,
            model_tier: b.model_tier,
            summary: `Sessione ${b.title} inizializzata (${b.harness} \xB7 ${b.model_tier})`
          }
        ]);
      }
    }
    _bumpRevision() {
      this.state.revision += 1;
      this.state.timestamp_ms = this.nowFn();
      return this.state.revision;
    }
    _emit(type, topic, data = {}, extraRoot = {}) {
      if (typeof this.onEvent !== "function") return;
      const rev = this.state.revision;
      const ts = this.nowFn();
      this.onEvent({
        jsonrpc: "2.0",
        method: "minosd.event",
        type,
        event: type,
        topic,
        revision: rev,
        timestamp_ms: ts,
        data,
        ...extraRoot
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
        while (this.state.bubbles.filter((b) => b.room_id === roomId && !b.archived).length > maxActive && candidates.length > 0) {
          const victim = candidates.shift();
          if (!victim) break;
          victim.archived = true;
          victim.focus_pct = 0;
          victim.model_tier = "suspended";
          victim.residency = {
            tier: "sediment",
            archived_at_ms: this.nowFn(),
            reason: "capacity_overflow"
          };
          evicted.push(victim.bubble_id);
        }
      }
      this.state.bubbles.filter((b) => b.room_id === roomId && !b.archived).forEach((b, idx) => {
        b.residency = {
          tier: "active",
          slot_index: idx,
          pinned: Boolean(b.residency?.pinned && idx === 0)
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
        ...extra
      };
      list.push(ev);
      this._traces.set(bubbleId, list);
      this._emit("trace.event", "trace", ev);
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
        case "minosd.ping":
        case "minosd.health":
        case "minosd.status":
          return {
            ok: true,
            protocol: PROTOCOL_VERSION,
            revision: this.state.revision,
            ui_revision: this.state.ui_revision,
            active_room_id: this.state.active_room_id,
            focused_bubble_id: this.state.focused_bubble_id
          };
        case "minosd.subscribe":
          return {
            subscription_id: `sub_offline_${this.state.revision}`,
            current_revision: this.state.revision
          };
        case "minosd.state.get":
          return this.getSnapshot();
        case "minosd.room.list":
          return { rooms: JSON.parse(JSON.stringify(this.state.rooms)) };
        case "minosd.room.switch": {
          const roomId = String(params.room_id || "").trim();
          if (!roomId) throw this._rpcErr(-32602, "missing required field 'room_id'");
          let room = this.state.rooms.find((r) => r.room_id === roomId);
          if (!room && params.create_if_missing) {
            room = {
              room_id: roomId.toLowerCase().replace(/[^a-z0-9_-]/g, "-"),
              title: params.title || roomId,
              icon: "sparkles",
              working_dir: params.working_dir || `/uxp/me/home/minos/${roomId}`,
              default_rid_scope: [`ux://me/home/minos/${roomId}`],
              active_lens_id: null,
              perspective_name: null,
              created_at_ms: now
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
          this._emit("state.updated", "state", { active_room_id: room.room_id });
          return {
            revision: this.state.revision,
            active_room_id: this.state.active_room_id,
            focused_bubble_id: this.state.focused_bubble_id,
            room: { ...room }
          };
        }
        case "minosd.bubble.create": {
          const title = String(params.title || "").trim();
          if (!title) throw this._rpcErr(-32602, "missing required field 'title'");
          const roomId = params.room_id || this.state.active_room_id;
          const focusPct = params.focus_pct !== void 0 ? Math.max(0, Math.min(100, Number(params.focus_pct))) : 25;
          const harness = params.harness || "claude-code";
          const bubbleId = randomHexId("bub", 4);
          const promptText = params.prompt || params.initial_prompt || "";
          const bubble = {
            bubble_id: bubbleId,
            room_id: roomId,
            title,
            subtitle: params.subtitle || (promptText ? promptText.slice(0, 64) : "Nuova sessione attiva"),
            status: "idle",
            focus_pct: focusPct,
            model_tier: tierForFocus(focusPct),
            harness,
            archived: false,
            residency: { tier: "active", slot_index: 0, pinned: false },
            lease_ids: [`lease_${bubbleId}`],
            pty_ids: [],
            lens_ids: [],
            active_lens_id: null,
            messages: [
              {
                message_id: randomHexId("msg", 4),
                role: "assistant",
                content: promptText ? `Sessione "${title}" avviata. Elaboro: "${promptText}"` : `Bolla "${title}" pronta nello spazio ${roomId.toUpperCase()}.`,
                timestamp_ms: now
              }
            ],
            workspace_dir: `/uxp/me/home/minos/${roomId}/${bubbleId}/workspace`,
            created_at_ms: now,
            last_active_at_ms: now
          };
          this.state.bubbles.unshift(bubble);
          this.state.active_leases.push({
            lease_id: `lease_${bubbleId}`,
            holder: `agent:${bubbleId} (${harness})`,
            domains: ["pim", "craft"],
            rid_prefixes: [`ux://me/home/minos/${roomId}`],
            expires_at_ms: now + 864e5
          });
          rebalanceRoomFocus(this.state.bubbles, roomId, bubbleId, focusPct);
          if (params.focus !== false) {
            this.state.focused_bubble_id = bubbleId;
          }
          const evicted = this._enforceBubbleCapacity(roomId);
          this._pushTrace(bubbleId, "bubble.created", `Creata bolla "${title}" (${focusPct}%)`);
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bubbleId, evicted });
          this._emit("state.updated", "state", { bubble_id: bubbleId });
          return {
            revision: this.state.revision,
            bubble_id: bubbleId,
            evicted_to_sediment: evicted[0] || null,
            evicted_bubble_ids: evicted,
            bubble: JSON.parse(JSON.stringify(bubble))
          };
        }
        case "minosd.bubble.focus": {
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
          if (params.focus_pct !== void 0) {
            rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, params.focus_pct);
          }
          this.state.active_room_id = bubble.room_id;
          this.state.focused_bubble_id = bid;
          bubble.last_active_at_ms = now;
          const evicted = this._enforceBubbleCapacity(bubble.room_id);
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bid });
          this._emit("state.updated", "state", { focused_bubble_id: bid });
          return {
            revision: this.state.revision,
            focused_bubble_id: bid,
            evicted_bubble_ids: evicted,
            bubble: JSON.parse(JSON.stringify(bubble))
          };
        }
        case "minosd.bubble.archive": {
          const bid = params.bubble_id;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
          if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
          bubble.archived = true;
          bubble.focus_pct = 0;
          bubble.model_tier = "suspended";
          bubble.residency = {
            tier: "sediment",
            archived_at_ms: now,
            reason: "user_archived"
          };
          if (this.state.focused_bubble_id === bid) {
            const next = this.state.bubbles.find(
              (b) => b.room_id === bubble.room_id && !b.archived
            );
            this.state.focused_bubble_id = next ? next.bubble_id : null;
          }
          this._enforceBubbleCapacity(bubble.room_id);
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bid, archived: true });
          this._emit("state.updated", "state", { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            archived: true,
            residency: bubble.residency
          };
        }
        case "minosd.bubble.unarchive": {
          const bid = params.bubble_id;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
          if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
          bubble.archived = false;
          const restoredPct = bubble.focus_pct > 0 ? bubble.focus_pct : 20;
          rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, restoredPct);
          this.state.focused_bubble_id = bid;
          const evicted = this._enforceBubbleCapacity(bubble.room_id);
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bid, archived: false });
          this._emit("state.updated", "state", { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            archived: false,
            residency: bubble.residency,
            evicted_to_sediment: evicted
          };
        }
        case "minosd.bubble.pop": {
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
            expires_at_ms: now + POP_UNDO_WINDOW_MS
          };
          this._popVault.set(bid, {
            bubble: removed,
            lenses: removedLenses,
            summary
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
          this._emit("bubble.updated", "bubble", { bubble_id: bid, popped: true });
          this._emit("state.updated", "state", { popped_bubble_id: bid });
          return {
            revision: this.state.revision,
            ...summary,
            undo_window_ms: POP_UNDO_WINDOW_MS
          };
        }
        case "minosd.bubble.restore": {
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
          this._emit("bubble.updated", "bubble", { bubble_id: bid, restored: true });
          this._emit("state.updated", "state", { restored_bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: restored.bubble_id,
            bubble: JSON.parse(JSON.stringify(restored))
          };
        }
        case "minosd.bubble.send": {
          const bid = params.bubble_id || this.state.focused_bubble_id;
          const prompt = String(params.prompt ?? params.text ?? "").trim();
          if (!bid || !prompt) throw this._rpcErr(-32602, "missing 'bubble_id' or 'prompt'");
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
          if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
          bubble.messages.push({
            message_id: randomHexId("msg", 4),
            role: "user",
            content: prompt,
            timestamp_ms: now
          });
          bubble.last_active_at_ms = now;
          this._pushTrace(bid, "turn.user", `Input utente: "${prompt.slice(0, 96)}"`);
          const uiIntent = parseNaturalUiIntent(prompt);
          if (uiIntent && uiIntent.kind === "adapt") {
            await this.dispatch("minosd.ui.adapt", {
              patch: uiIntent.patch,
              reason: `Agent(${bid}): ${uiIntent.reason}`
            });
            const reply = `Ho adattato il profilo spaziale UI (v${this.state.ui_revision}) rispettando i guardrail WCAG 2.1 AA e i Trust Anchors OS.`;
            bubble.messages.push({
              message_id: randomHexId("msg", 4),
              role: "assistant",
              content: reply,
              timestamp_ms: this.nowFn()
            });
            this._bumpRevision();
            this._emit("bubble.updated", "bubble", { bubble_id: bid });
            return {
              revision: this.state.revision,
              bubble_id: bid,
              status: bubble.status,
              assistant_text: reply
            };
          }
          if (/\b(invia email|send email|spedisci|elimina|delete|deploy|publish)\b/i.test(prompt)) {
            const approvalId = randomHexId("apr", 4);
            const token = randomHexId("tok", 16).slice(4);
            bubble.status = "awaiting_approval";
            const gate = {
              approval_id: approvalId,
              bubble_id: bid,
              room_id: bubble.room_id,
              title: `Conferma azione esterna in "${bubble.title}"`,
              summary: `L'agente (${bubble.harness}) richiede il permesso per eseguire un'operazione con effetti esterni.`,
              severity: "high",
              status: "pending",
              tool_name: /email|spedisci/i.test(prompt) ? "pim.mail.send" : "fabric.exec.deploy",
              arguments_preview: {
                intent: prompt,
                rid_scope: `ux://me/home/minos/${bubble.room_id}`
              },
              confirm_token: token,
              created_at_ms: now,
              expires_at_ms: now + 3e5
            };
            this.state.approvals.unshift(gate);
            const reply = `In attesa di approvazione esplicita sul Gate OS-Trusted (${gate.tool_name}).`;
            bubble.messages.push({
              message_id: randomHexId("msg", 4),
              role: "assistant",
              content: reply,
              timestamp_ms: now
            });
            this._pushTrace(bid, "approval.requested", `Richiesto consenso per ${gate.tool_name}`);
            this._bumpRevision();
            this._emit("approval.requested", "approval", gate);
            this._emit("state.updated", "state", { approval_id: approvalId });
            return {
              revision: this.state.revision,
              bubble_id: bid,
              status: "awaiting_approval",
              assistant_text: reply
            };
          }
          const taskMatch = prompt.match(/^(?:todo|task|aggiungi task)\s*:\s*(.+)$/i);
          if (taskMatch) {
            const taskTitle = taskMatch[1].trim();
            await this.dispatch("minosd.task.upsert", {
              bubble_id: bid,
              room_id: bubble.room_id,
              title: taskTitle,
              priority: "normal"
            });
            const reply = `Aggiunto task "${taskTitle}" alla checklist della bolla.`;
            bubble.messages.push({
              message_id: randomHexId("msg", 4),
              role: "assistant",
              content: reply,
              timestamp_ms: this.nowFn()
            });
            this._bumpRevision();
            this._emit("bubble.updated", "bubble", { bubble_id: bid });
            return {
              revision: this.state.revision,
              bubble_id: bid,
              status: bubble.status,
              assistant_text: reply
            };
          }
          const assistantText = `[${bubble.harness} \xB7 ${bubble.model_tier.toUpperCase()} ${bubble.focus_pct}%] Ricevuto: "${prompt}". Contesto workspace ${bubble.workspace_dir} aggiornato.`;
          bubble.messages.push({
            message_id: randomHexId("msg", 4),
            role: "assistant",
            content: assistantText,
            timestamp_ms: this.nowFn()
          });
          bubble.status = "idle";
          this._pushTrace(
            bid,
            "turn.completed",
            `Risposta completata (${bubble.harness} \xB7 ${bubble.model_tier})`
          );
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bid });
          this._emit("state.updated", "state", { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            status: bubble.status,
            assistant_text: assistantText
          };
        }
        case "minosd.task.toggle": {
          const task = this.state.tasks.find((t) => t.task_id === params.task_id);
          if (!task) throw this._rpcErr(ERR_NOT_FOUND, `task '${params.task_id}' not found`);
          task.status = params.status || (task.status === "done" ? "todo" : "done");
          task.updated_at_ms = now;
          this._bumpRevision();
          this._emit("state.updated", "state", { task_id: task.task_id });
          return { revision: this.state.revision, task: { ...task } };
        }
        case "minosd.task.upsert": {
          const title = String(params.title || "").trim();
          if (!title) throw this._rpcErr(-32602, "missing 'title'");
          let task = params.task_id ? this.state.tasks.find((t) => t.task_id === params.task_id) : null;
          if (task) {
            task.title = title;
            if (params.status) task.status = params.status;
            if (params.priority) task.priority = params.priority;
            if (params.notes !== void 0) task.notes = params.notes;
            task.updated_at_ms = now;
          } else {
            const bubble = this.state.bubbles.find((b) => b.bubble_id === params.bubble_id);
            task = {
              task_id: randomHexId("tsk", 4),
              room_id: params.room_id || bubble?.room_id || this.state.active_room_id,
              bubble_id: params.bubble_id || this.state.focused_bubble_id,
              title,
              notes: params.notes || null,
              status: params.status || "todo",
              priority: params.priority || "normal",
              updated_at_ms: now
            };
            this.state.tasks.unshift(task);
          }
          this._bumpRevision();
          this._emit("state.updated", "state", { task_id: task.task_id });
          return { revision: this.state.revision, task_id: task.task_id, task: { ...task } };
        }
        case "minosd.lens.open": {
          const bubbleId = params.bubble_id || this.state.focused_bubble_id;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bubbleId);
          const roomId = params.room_id || bubble?.room_id || this.state.active_room_id;
          const rawSpec = params.spec || params.target || params;
          const kind = rawSpec.kind || "catalog";
          if (kind === "catalog") {
            const ck = String(rawSpec.catalog_kind || rawSpec.lens || "todo").toLowerCase();
            const existing = this.state.lenses.find(
              (l) => l.bubble_id === bubbleId && l.spec?.kind === "catalog" && l.spec?.catalog_kind === ck
            );
            if (existing) {
              if (bubble) bubble.active_lens_id = existing.lens_id;
              this._bumpRevision();
              this._emit("state.updated", "state", { lens_id: existing.lens_id });
              return {
                revision: this.state.revision,
                lens_id: existing.lens_id,
                lens: { ...existing }
              };
            }
            const lensId2 = randomHexId("lns", 4);
            const labels = {
              todo: "Checklist Azioni",
              emails: "Thread Email",
              chart: "Telemetria & Metriche",
              pdf: "Lettore Documento PDF",
              diff: "Code Diff Review",
              terminal: ">_ Terminale PTY",
              trace: "\u25C8 Traccia Harness"
            };
            const lens2 = {
              lens_id: lensId2,
              room_id: roomId,
              bubble_id: bubbleId,
              title: params.title || `${labels[ck] || ck} \xB7 ${bubble?.title || roomId}`,
              opened_at_ms: now,
              spec: {
                kind: "catalog",
                catalog_kind: ck,
                props: rawSpec.props || {}
              }
            };
            this.state.lenses.push(lens2);
            if (bubble) {
              if (!bubble.lens_ids.includes(lensId2)) bubble.lens_ids.push(lensId2);
              bubble.active_lens_id = lensId2;
            }
            this._bumpRevision();
            this._emit("state.updated", "state", { lens_id: lensId2 });
            return { revision: this.state.revision, lens_id: lensId2, lens: lens2 };
          }
          const viewUuid = rawSpec.view_uuid || randomHexId("view", 8);
          const lensId = randomHexId("lns", 4);
          const lens = {
            lens_id: lensId,
            room_id: roomId,
            bubble_id: bubbleId,
            title: params.title || "MCP App Surface",
            opened_at_ms: now,
            spec: {
              kind: "mcp_app",
              view_uuid: viewUuid,
              resource_uri: rawSpec.resource_uri || `ui://minos-genui/${viewUuid}`,
              mcp_server: rawSpec.mcp_server || "minos-genui",
              bound_tool_name: rawSpec.bound_tool_name || null,
              tool_input: rawSpec.tool_input || null,
              tool_result: rawSpec.tool_result || null,
              csp: rawSpec.csp || {},
              prefers_border: rawSpec.prefers_border !== false
            }
          };
          this.state.lenses.push(lens);
          if (bubble) {
            if (!bubble.lens_ids.includes(lensId)) bubble.lens_ids.push(lensId);
            bubble.active_lens_id = lensId;
          }
          this._bumpRevision();
          this._emit("state.updated", "state", { lens_id: lensId });
          return { revision: this.state.revision, lens_id: lensId, view_uuid: viewUuid, lens };
        }
        case "minosd.lens.close": {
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
          this._emit("state.updated", "state", { closed_lens_id: lensId });
          return { revision: this.state.revision, closed: Boolean(lens) };
        }
        case "minosd.lens.update_context": {
          const b = this.state.bubbles.find((x) => x.bubble_id === params.bubble_id);
          if (!b) throw this._rpcErr(ERR_NOT_FOUND, "bubble not found");
          b.ui_model_context = params.context ?? null;
          this._bumpRevision();
          return { ok: true, revision: this.state.revision };
        }
        case "minosd.approval.resolve": {
          const gate = this.state.approvals.find(
            (a) => a.approval_id === (params.approval_id || params.gate_id)
          );
          if (!gate) throw this._rpcErr(ERR_NOT_FOUND, "approval gate not found");
          if (gate.confirm_token && params.confirm_token !== gate.confirm_token) {
            throw this._rpcErr(
              ERR_APPROVAL_TOKEN_INVALID,
              "invalid out-of-band confirm_token for OS-Trusted Approval Gate"
            );
          }
          const decision = params.decision || "allow_once";
          gate.status = decision === "deny" ? "denied" : "approved";
          delete gate.confirm_token;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === gate.bubble_id);
          if (bubble) {
            bubble.status = "idle";
            bubble.messages.push({
              message_id: randomHexId("msg", 4),
              role: "assistant",
              content: gate.status === "approved" ? `\u2713 Permesso accordato (${decision}) per ${gate.tool_name}. Operazione eseguita.` : `\u2715 Operazione ${gate.tool_name} negata dall'utente.`,
              timestamp_ms: now
            });
            this._pushTrace(
              bubble.bubble_id,
              "approval.resolved",
              `Gate ${gate.tool_name} -> ${gate.status} (${decision})`
            );
          }
          this._bumpRevision();
          this._emit("approval.resolved", "approval", {
            approval_id: gate.approval_id,
            status: gate.status,
            decision
          });
          this._emit("state.updated", "state", { approval_id: gate.approval_id });
          return {
            revision: this.state.revision,
            approval_id: gate.approval_id,
            status: gate.status,
            gate: { ...gate }
          };
        }
        case "minosd.harness.switch": {
          const bid = params.bubble_id || this.state.focused_bubble_id;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
          if (!bubble) throw this._rpcErr(ERR_NOT_FOUND, `bubble '${bid}' not found`);
          if (params.harness) {
            bubble.harness = params.harness;
          }
          if (params.focus_pct !== void 0) {
            rebalanceRoomFocus(this.state.bubbles, bubble.room_id, bid, params.focus_pct);
          }
          this._pushTrace(
            bid,
            "harness.switched",
            `Harness: ${bubble.harness} \xB7 Focus: ${bubble.focus_pct}% (${bubble.model_tier})`
          );
          this._bumpRevision();
          this._emit("bubble.updated", "bubble", { bubble_id: bid });
          this._emit("state.updated", "state", { bubble_id: bid });
          return {
            revision: this.state.revision,
            bubble_id: bid,
            harness: bubble.harness,
            focus_pct: bubble.focus_pct,
            model_tier: bubble.model_tier
          };
        }
        case "minosd.pty.open": {
          const bid = params.bubble_id || this.state.focused_bubble_id;
          const bubble = this.state.bubbles.find((b) => b.bubble_id === bid);
          const existingId = bubble?.pty_ids?.[0];
          if (existingId && this._ptyBuffers.has(existingId)) {
            const buf = this._ptyBuffers.get(existingId);
            return {
              pty_id: existingId,
              workspace_dir: buf.workspace_dir,
              cols: buf.cols,
              rows: buf.rows
            };
          }
          const ptyId = randomHexId("pty", 4);
          const cols = Number(params.cols) || 100;
          const rows = Number(params.rows) || 28;
          const workspaceDir = bubble?.workspace_dir || "/uxp/me/home/minos";
          const banner = `MinOS Persistent PTY (${ptyId}) [offline-sim]\r
cwd: ${workspaceDir}\r
minos$ `;
          this._ptyBuffers.set(ptyId, {
            text: banner,
            lineBuf: "",
            seq_bytes: banner.length,
            cols,
            rows,
            workspace_dir: workspaceDir,
            bubble_id: bid
          });
          if (bubble && !bubble.pty_ids.includes(ptyId)) {
            bubble.pty_ids.push(ptyId);
          }
          this._bumpRevision();
          return { pty_id: ptyId, workspace_dir: workspaceDir, cols, rows };
        }
        case "minosd.pty.history": {
          const buf = this._ptyBuffers.get(params.pty_id);
          if (!buf) throw this._rpcErr(ERR_NOT_FOUND, `pty '${params.pty_id}' not found`);
          return {
            pty_id: params.pty_id,
            data_b64: encodeBase64Utf8(buf.text),
            seq_bytes: buf.seq_bytes
          };
        }
        case "minosd.pty.resize": {
          const buf = this._ptyBuffers.get(params.pty_id);
          if (buf) {
            buf.cols = Number(params.cols) || buf.cols;
            buf.rows = Number(params.rows) || buf.rows;
          }
          return { ok: true };
        }
        case "minosd.pty.input": {
          const buf = this._ptyBuffers.get(params.pty_id);
          if (!buf) throw this._rpcErr(ERR_NOT_FOUND, `pty '${params.pty_id}' not found`);
          const textIn = params.data_b64 ? decodeBase64Utf8(params.data_b64) : String(params.data_utf8 || params.data || "");
          let outChunk = "";
          for (const ch of textIn) {
            if (ch === "\r" || ch === "\n") {
              const cmd = buf.lineBuf.trim();
              buf.lineBuf = "";
              let cmdOut = "";
              if (cmd === "help") {
                cmdOut = "Built-in offline commands: ls, pwd, status, uname, clear\r\n";
              } else if (cmd === "pwd") {
                cmdOut = `${buf.workspace_dir}\r
`;
              } else if (cmd === "ls") {
                cmdOut = "flake.nix  mcp_config.json  trace.jsonl  workspace/\r\n";
              } else if (cmd === "uname" || cmd === "uname -a") {
                cmdOut = "Linux minos-uxp 6.12.0-nixos #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\r\n";
              } else if (cmd === "status") {
                cmdOut = `minosd/v1 rev=${this.state.revision} room=${this.state.active_room_id} leases=${this.state.active_leases.length}\r
`;
              } else if (cmd === "clear") {
                buf.text = "";
                cmdOut = "\x1B[2J\x1B[H";
              } else if (cmd) {
                cmdOut = `[offline-pty] executed: ${cmd}\r
`;
              }
              outChunk += `\r
${cmdOut}minos$ `;
            } else if (ch === "\x7F" || ch === "\b") {
              if (buf.lineBuf.length > 0) {
                buf.lineBuf = buf.lineBuf.slice(0, -1);
                outChunk += "\b \b";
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
            "pty.output",
            "pty",
            {
              pty_id: params.pty_id,
              bubble_id: buf.bubble_id,
              seq_bytes: buf.seq_bytes,
              data_b64: dataB64,
              text: outChunk
            },
            {
              pty_id: params.pty_id,
              seq_bytes: buf.seq_bytes,
              data_b64: dataB64,
              text: outChunk
            }
          );
          return { written_bytes: textIn.length };
        }
        case "minosd.trace.list": {
          const bid = params.bubble_id || this.state.focused_bubble_id;
          const events = this._traces.get(bid) || [];
          const limit = params.limit ? Number(params.limit) : events.length;
          return {
            bubble_id: bid,
            events: events.slice(-limit)
          };
        }
        case "minosd.ui.get": {
          const contrast = validateUiProfile(this.state.ui_profile);
          return {
            ui_revision: this.state.ui_revision,
            profile: cloneUiProfile(this.state.ui_profile),
            computed_contrast: contrast,
            history: this.state.ui_history.entries
          };
        }
        case "minosd.ui.adapt": {
          const reason = params.reason || "UI profile customization";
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
            actor: "user",
            reason,
            timestamp_ms: now,
            previous_profile: prev
          };
          this._uiSnapshots.push(record);
          if (this._uiSnapshots.length > 64) this._uiSnapshots.shift();
          this._syncUiHistoryMeta();
          const evicted = [];
          for (const r of this.state.rooms) {
            evicted.push(...this._enforceBubbleCapacity(r.room_id));
          }
          this._bumpRevision();
          this._emit("ui.adapted", "ui", {
            ui_revision: this.state.ui_revision,
            reason,
            profile: report.profile,
            computed_contrast: report.computed_contrast
          });
          this._emit("state.updated", "state", { ui_revision: this.state.ui_revision });
          return {
            revision: this.state.revision,
            ui_revision: this.state.ui_revision,
            computed_contrast: report.computed_contrast,
            warnings: report.warnings,
            evicted_to_sediment: evicted,
            profile: cloneUiProfile(report.profile)
          };
        }
        case "minosd.ui.rollback": {
          if (this._uiSnapshots.length === 0) {
            throw this._rpcErr(ERR_ROLLBACK_EMPTY, "rollback history is empty");
          }
          let targetSnap = null;
          if (params.target_ui_revision !== void 0) {
            const idx = this._uiSnapshots.findIndex(
              (s) => s.ui_revision === Number(params.target_ui_revision)
            );
            if (idx === -1) {
              throw this._rpcErr(ERR_ROLLBACK_EMPTY, "target_ui_revision not found in history");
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
          this._emit("ui.adapted", "ui", {
            ui_revision: this.state.ui_revision,
            reason: "Rollback UI",
            profile: this.state.ui_profile
          });
          this._emit("state.updated", "state", { ui_revision: this.state.ui_revision });
          return {
            revision: this.state.revision,
            ui_revision: this.state.ui_revision,
            profile: cloneUiProfile(this.state.ui_profile)
          };
        }
        case "minosd.ui.reset": {
          const defaults = createDefaultUiProfile();
          this._uiSnapshots = [];
          this.state.ui_profile = defaults;
          this.state.ui_revision = 1;
          this._syncUiHistoryMeta();
          this._bumpRevision();
          this._emit("ui.adapted", "ui", {
            ui_revision: 1,
            reason: params.reason || "Safe-Mode Factory Reset",
            profile: defaults
          });
          this._emit("state.updated", "state", { ui_revision: 1 });
          return {
            revision: this.state.revision,
            ui_revision: 1,
            profile: cloneUiProfile(defaults)
          };
        }
        case "minosd.lease.panic_revoke": {
          const count = this.state.active_leases.length;
          this.state.active_leases = [];
          for (const b of this.state.bubbles) {
            b.lease_ids = [];
            if (b.status === "running" || b.status === "awaiting_approval") {
              b.status = "idle";
            }
          }
          for (const a of this.state.approvals) {
            if (a.status === "pending") {
              a.status = "denied";
              delete a.confirm_token;
            }
          }
          this._bumpRevision();
          this._emit("state.updated", "state", { panic_revoked_leases: count });
          return { ok: true, revoked_leases: count, revision: this.state.revision };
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
        timestamp_ms: s.timestamp_ms
      }));
      this.state.ui_history = {
        ui_revision: this.state.ui_revision,
        can_rollback: this._uiSnapshots.length > 0,
        entries
      };
    }
    _rpcErr(code, message, data = null) {
      const err = new Error(message);
      err.code = code;
      err.data = data;
      return err;
    }
  };
  var MinosdRpcClient = class {
    constructor({
      wsUrl = null,
      httpBaseUrl = null,
      forceOffline = false,
      autoReconnect = true,
      WebSocketImpl = typeof WebSocket !== "undefined" ? WebSocket : null,
      fetchImpl = typeof fetch !== "undefined" ? fetch.bind(globalThis) : null,
      locationObj = typeof window !== "undefined" ? window.location : null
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
      this.mode = "offline";
      this.ws = null;
      this._nextRpcId = 1;
      this._pending = /* @__PURE__ */ new Map();
      this._stateListeners = /* @__PURE__ */ new Set();
      this._eventListeners = /* @__PURE__ */ new Set();
      this._reconnectTimer = null;
      this._reconnectAttempt = 0;
      this._destroyed = false;
      this._cachedUiHistory = null;
      this.simulator = new OfflineMinosdSimulator({
        onEvent: (ev) => {
          if (this.mode === "offline") {
            this._handleIncomingEvent(ev);
          }
        }
      });
      this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
    }
    _resolveEndpoints(explicitWs, explicitHttp) {
      const loc = this.locationObj;
      const isFile = !loc || loc.protocol === "file:";
      if (explicitWs || explicitHttp) {
        return {
          wsUrl: explicitWs || "ws://127.0.0.1:4319/ws",
          httpBaseUrl: explicitHttp || "http://127.0.0.1:4319",
          isFileProtocol: false
        };
      }
      if (isFile || !loc.host) {
        return {
          wsUrl: "ws://127.0.0.1:4319/ws",
          httpBaseUrl: "http://127.0.0.1:4319",
          isFileProtocol: true
        };
      }
      const wsProto = loc.protocol === "https:" ? "wss:" : "ws:";
      return {
        wsUrl: `${wsProto}//${loc.host}/ws`,
        httpBaseUrl: `${loc.protocol}//${loc.host}`,
        isFileProtocol: false
      };
    }
    getSnapshot() {
      return this.snapshot;
    }
    getMode() {
      return this.mode;
    }
    isOnline() {
      return this.mode === "ws" || this.mode === "http";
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
        }
      }
    }
    _handleIncomingEvent(ev) {
      for (const fn of this._eventListeners) {
        try {
          fn(ev);
        } catch {
        }
      }
      const kind = ev.type || ev.event;
      if (this.mode === "offline") {
        this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
        this._notifyState();
        return;
      }
      if (kind === "state.updated" || kind === "bubble.updated" || kind === "ui.adapted" || kind === "approval.requested" || kind === "approval.resolved") {
        this.refreshState().catch(() => {
        });
      }
    }
    async connect() {
      if (this.forceOffline || !this.WebSocketImpl) {
        this.mode = "offline";
        this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
        this._notifyState();
        return this.snapshot;
      }
      if (this.isFileProtocol) {
        this.mode = "offline";
        this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
        this._notifyState();
        this._openWebSocket({ quietFallback: true }).catch(() => {
        });
        return this.snapshot;
      }
      try {
        await this._openWebSocket({ quietFallback: false });
      } catch {
        const httpOk = await this._tryHttpInitialFetch();
        if (!httpOk) {
          this.mode = "offline";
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
          method: "GET",
          headers: { Accept: "application/json" }
        });
        if (!resp.ok) return false;
        const raw = await resp.json();
        this.mode = "http";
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
          reject(new Error("WebSocket unavailable"));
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
            } catch {
            }
            reject(new Error("WebSocket connection timeout"));
          }
        }, 2200);
        sock.onopen = async () => {
          clearTimeout(connectTimeout);
          this.mode = "ws";
          this._reconnectAttempt = 0;
          try {
            await this._sendWsRpc("minosd.subscribe", { topics: ["*"] });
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
          }
        };
        sock.onmessage = (msgEv) => {
          let parsed;
          try {
            parsed = JSON.parse(typeof msgEv.data === "string" ? msgEv.data : String(msgEv.data));
          } catch {
            return;
          }
          if (parsed.id !== void 0 && parsed.id !== null && this._pending.has(parsed.id)) {
            const pending = this._pending.get(parsed.id);
            this._pending.delete(parsed.id);
            clearTimeout(pending.timer);
            if (parsed.error) {
              const err = new Error(parsed.error.message || "RPC Error");
              err.code = parsed.error.code;
              err.data = parsed.error.data;
              pending.reject(err);
            } else {
              pending.resolve(parsed.result);
            }
            return;
          }
          if (parsed.method === "minosd.event" || parsed.type || parsed.event) {
            this._handleIncomingEvent(parsed);
          }
        };
        sock.onerror = () => {
          clearTimeout(connectTimeout);
          if (!settled) {
            settled = true;
            reject(new Error("WebSocket transport error"));
          }
        };
        sock.onclose = () => {
          clearTimeout(connectTimeout);
          for (const [, p] of this._pending) {
            clearTimeout(p.timer);
            p.reject(new Error("WebSocket closed"));
          }
          this._pending.clear();
          if (this.ws === sock) {
            this.ws = null;
          }
          if (!this._destroyed) {
            if (this.mode === "ws") {
              this.mode = "offline";
              this._notifyState();
            }
            if (!quietFallback || !this.isFileProtocol) {
              this._scheduleReconnect();
            }
          }
          if (!settled) {
            settled = true;
            reject(new Error("WebSocket closed during handshake"));
          }
        };
      });
    }
    _scheduleReconnect() {
      if (!this.autoReconnect || this._destroyed || this._reconnectTimer) return;
      const delays = [750, 1500, 3e3, 5e3];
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
      if (method === "minosd.bubble.send" && p.prompt && !p.text) {
        p.text = p.prompt;
      }
      if (method === "minosd.bubble.create" && p.prompt && !p.initial_prompt) {
        p.initial_prompt = p.prompt;
      }
      if (method === "minosd.lens.open" && p.spec && !p.target) {
        p.target = p.spec;
      }
      return p;
    }
    _sendWsRpc(method, params = {}) {
      return new Promise((resolve, reject) => {
        if (!this.ws || this.ws.readyState !== 1) {
          reject(new Error("WebSocket not open"));
          return;
        }
        const id = this._nextRpcId++;
        const payload = JSON.stringify({
          jsonrpc: "2.0",
          id,
          method,
          params: this._normalizeOutgoingParams(method, params)
        });
        const timer = setTimeout(() => {
          if (this._pending.has(id)) {
            this._pending.delete(id);
            reject(new Error(`RPC timeout for ${method}`));
          }
        }, 15e3);
        this._pending.set(id, { resolve, reject, timer });
        this.ws.send(payload);
      });
    }
    async _sendHttpRpc(method, params = {}) {
      if (!this.fetchImpl) throw new Error("fetch unavailable");
      const id = this._nextRpcId++;
      const resp = await this.fetchImpl(`${this.httpBaseUrl}/api/rpc`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id,
          method,
          params: this._normalizeOutgoingParams(method, params)
        })
      });
      if (!resp.ok) {
        throw new Error(`HTTP RPC failed (${resp.status})`);
      }
      const json = await resp.json();
      if (json.error) {
        const err = new Error(json.error.message || "RPC Error");
        err.code = json.error.code;
        err.data = json.error.data;
        throw err;
      }
      return json.result;
    }
    async refreshState() {
      if (this.mode === "offline") {
        this.snapshot = normalizeSnapshot(this.simulator.getSnapshot());
        this._notifyState();
        return this.snapshot;
      }
      const [rawState, uiState] = await Promise.all([
        this.mode === "ws" ? this._sendWsRpc("minosd.state.get", {}) : this._sendHttpRpc("minosd.state.get", {}),
        (this.mode === "ws" ? this._sendWsRpc("minosd.ui.get", { include_history: true }) : this._sendHttpRpc("minosd.ui.get", { include_history: true })).catch(() => null)
      ]);
      if (uiState && Array.isArray(uiState.history)) {
        this._cachedUiHistory = {
          ui_revision: uiState.ui_revision ?? rawState.ui_revision ?? 1,
          can_rollback: uiState.history.length > 0,
          entries: uiState.history
        };
      }
      this.snapshot = normalizeSnapshot(rawState, this._cachedUiHistory);
      this._notifyState();
      return this.snapshot;
    }
    async call(method, params = {}) {
      if (this.mode === "ws" && this.ws && this.ws.readyState === 1) {
        const res = await this._sendWsRpc(method, params);
        if (method === "minosd.bubble.focus" && params.focus_pct !== void 0) {
          await this._sendWsRpc("minosd.harness.switch", {
            bubble_id: params.bubble_id,
            focus_pct: params.focus_pct
          });
        }
        if (method !== "minosd.state.get" && method !== "minosd.pty.input") {
          await this.refreshState().catch(() => {
          });
        }
        return res;
      }
      if (this.mode === "http" && this.fetchImpl) {
        try {
          const res = await this._sendHttpRpc(method, params);
          if (method === "minosd.bubble.focus" && params.focus_pct !== void 0) {
            await this._sendHttpRpc("minosd.harness.switch", {
              bubble_id: params.bubble_id,
              focus_pct: params.focus_pct
            });
          }
          if (method !== "minosd.state.get") {
            await this.refreshState().catch(() => {
            });
          }
          return res;
        } catch {
          this.mode = "offline";
        }
      }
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
        } catch {
        }
        this.ws = null;
      }
      this._stateListeners.clear();
      this._eventListeners.clear();
    }
  };

  // minos/apps/agentshell/src/stage/webgl-stage.js
  var SHADER_PRESET_INDEX = Object.freeze({
    "metaball-aurora": 0,
    "calm-paper": 1,
    "cyber-grid": 2,
    "minimal-matte": 3
  });
  var IdleFpsGovernor = class {
    constructor({
      activeFps = 60,
      idleFps = 8,
      idleTimeoutMs = 1500,
      reducedMotion = false,
      nowMs = 0
    } = {}) {
      this.activeFps = activeFps;
      this.idleFps = idleFps;
      this.idleTimeoutMs = idleTimeoutMs;
      this.reducedMotion = Boolean(reducedMotion);
      this.lastActivityMs = nowMs;
      this.lastRenderMs = -Infinity;
      this.needsStaticDraw = true;
      this.lastWakeReason = "init";
      this.flags = {
        springActive: false,
        voiceActive: false,
        holdPopActive: false,
        particlesActive: false
      };
    }
    setReducedMotion(enabled, nowMs = 0) {
      const next = Boolean(enabled);
      if (this.reducedMotion !== next) {
        this.reducedMotion = next;
        this.needsStaticDraw = true;
        if (!next) {
          this.wake("motion_resumed", nowMs);
        }
      }
    }
    wake(reason = "interaction", nowMs = 0) {
      this.lastWakeReason = reason;
      this.lastActivityMs = nowMs;
      this.needsStaticDraw = true;
    }
    setContinuousActivity(partialFlags = {}, nowMs = 0) {
      let anyBecameActive = false;
      for (const key of ["springActive", "voiceActive", "holdPopActive", "particlesActive"]) {
        if (partialFlags[key] !== void 0) {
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
      return this.flags.springActive || this.flags.voiceActive || this.flags.holdPopActive || this.flags.particlesActive;
    }
    getState(nowMs = 0) {
      const activeByFlag = this.hasContinuousActivity();
      const elapsedIdle = Math.max(0, nowMs - this.lastActivityMs);
      if (this.reducedMotion && !this.flags.holdPopActive && !this.flags.voiceActive) {
        if (this.needsStaticDraw || activeByFlag) {
          return {
            mode: activeByFlag ? "active-reduced" : "static-draw",
            targetFps: activeByFlag ? 30 : 0,
            frameIntervalMs: activeByFlag ? 1e3 / 30 : Infinity,
            elapsedIdleMs: elapsedIdle
          };
        }
        return {
          mode: "sleep",
          targetFps: 0,
          frameIntervalMs: Infinity,
          elapsedIdleMs: elapsedIdle
        };
      }
      if (activeByFlag || elapsedIdle < this.idleTimeoutMs) {
        return {
          mode: "active",
          targetFps: this.activeFps,
          frameIntervalMs: 1e3 / this.activeFps,
          elapsedIdleMs: elapsedIdle
        };
      }
      return {
        mode: "idle",
        targetFps: this.idleFps,
        frameIntervalMs: 1e3 / this.idleFps,
        elapsedIdleMs: elapsedIdle
      };
    }
    shouldRenderFrame(nowMs = 0) {
      const state = this.getState(nowMs);
      if (state.mode === "sleep") {
        return false;
      }
      if (this.needsStaticDraw) {
        this.needsStaticDraw = false;
        this.lastRenderMs = nowMs;
        return true;
      }
      const threshold = state.mode === "active" ? state.frameIntervalMs * 0.86 : state.frameIntervalMs;
      if (nowMs - this.lastRenderMs >= threshold) {
        this.lastRenderMs = nowMs;
        return true;
      }
      return false;
    }
  };

  // minos/apps/agentshell/src/desktop/desktop-store.js
  var APP_CATALOG = [
    {
      id: "wordcraft",
      name: "WordCraft",
      category: "craft",
      badge: "App nativa \xB7 Craft",
      summary: "Documenti, scrittura assistita, tabelle e contratti",
      keywords: ["word", "wordcraft", "documento", "scrivi", "testo", "contratto", "doc", "editor"],
      supportsMcp: true,
      icon: "doc"
    },
    {
      id: "pdfcraft",
      name: "PdfCraft",
      category: "craft",
      badge: "App nativa \xB7 Craft",
      summary: "Lettura, firma, evidenziazione e compressione PDF",
      keywords: ["pdf", "pdfcraft", "firma", "allegato", "fattura", "budget"],
      supportsMcp: true,
      icon: "pdf"
    },
    {
      id: "photocraft",
      name: "PhotoCraft",
      category: "craft",
      badge: "App nativa \xB7 Craft",
      summary: "Ritocco fotografico, luce, colore ed esportazione rapida",
      keywords: ["photo", "photocraft", "foto", "immagine", "ritocco", "png", "jpg"],
      supportsMcp: true,
      icon: "image"
    },
    {
      id: "vectorcraft",
      name: "VectorCraft",
      category: "craft",
      badge: "App nativa \xB7 Craft",
      summary: "Illustrazioni vettoriali, loghi, schemi e slide SVG",
      keywords: ["vector", "vectorcraft", "svg", "schema", "slide", "diagramma", "logo"],
      supportsMcp: true,
      icon: "vector"
    },
    {
      id: "files",
      name: "File e Raccolta",
      category: "files",
      badge: "Sistema",
      summary: "File recenti, cartelle, dispositivi e chiavette USB",
      keywords: ["file", "files", "cartelle", "raccolta", "chiavetta", "usb", "disco", "documenti"],
      supportsMcp: false,
      icon: "folder"
    },
    {
      id: "youtube",
      name: "YouTube & Video",
      category: "media",
      badge: "Web & Media \xB7 PiP",
      summary: "Guarda video a 60fps e continua in Picture-in-Picture",
      keywords: ["youtube", "video", "guarda", "riproduci", "player", "musica", "stream", "mpv"],
      supportsMcp: false,
      icon: "play"
    },
    {
      id: "browser",
      name: "Browser Web",
      category: "browser",
      badge: "WebApp",
      summary: "Navigazione web completa isolata nella stanza attiva",
      keywords: ["browser", "web", "sito", "internet", "http", "https", "cerca online"],
      supportsMcp: false,
      icon: "globe"
    },
    {
      id: "calendar",
      name: "Calendario",
      category: "pim",
      badge: "Agenda & Call",
      summary: "Eventi della settimana, promemoria e accesso rapido alle call",
      keywords: ["calendario", "agenda", "oggi", "riunione", "appuntamento", "evento", "orario"],
      supportsMcp: true,
      icon: "calendar"
    },
    {
      id: "comms",
      name: "Messaggi e Chiamate",
      category: "comms",
      badge: "Telefono & Chat",
      summary: "Chat recenti da WhatsApp, Telegram, Teams e chiamate dal telefono",
      keywords: ["messaggi", "chat", "chiamate", "telefono", "whatsapp", "telegram", "teams", "chiama"],
      supportsMcp: true,
      icon: "chat"
    },
    {
      id: "settings",
      name: "Impostazioni",
      category: "system",
      badge: "MinOS",
      summary: "Personalizza aspetto, disposizione, dispositivi e applicazioni",
      keywords: ["impostazioni", "personalizza", "aspetto", "tema", "stile", "layout", "preferenze"],
      supportsMcp: false,
      icon: "sliders"
    }
  ];
  var MEDIA_CATALOG = [
    {
      id: "yt-calm-tech",
      title: "Designing Calm Technology & Spatial Interfaces",
      channel: "Design & Systems Studio",
      durationSec: 864,
      durationLabel: "14:24",
      views: "148K visualizzazioni \xB7 4K 60fps",
      palette: ["#0ea5e9", "#2ef2b8", "#6366f1"],
      youtubeId: null,
      chapters: ["00:00 Introduzione", "03:40 Oltre le finestre", "08:15 Attenzione calma", "12:10 Conclusioni"]
    },
    {
      id: "yt-rust-wayland",
      title: "Building Zero-Copy Wayland Compositors in Rust",
      channel: "Systems Craft",
      durationSec: 1330,
      durationLabel: "22:10",
      views: "64K visualizzazioni \xB7 HD 60fps",
      palette: ["#f59e0b", "#ec4899", "#8b5cf6"],
      youtubeId: null,
      chapters: ["00:00 Architettura DRM/KMS", "06:20 Layer-shell & XDG", "14:50 Hardware VA-API"]
    },
    {
      id: "yt-lofi-focus",
      title: "Deep Focus Ambient Session \u2014 Dolomiti Alba Live",
      channel: " Orizzonte Sound",
      durationSec: 3600,
      durationLabel: "60:00",
      views: "312K visualizzazioni \xB7 Audio Hi-Res",
      palette: ["#10b981", "#06b6d4", "#3b82f6"],
      youtubeId: null,
      chapters: ["00:00 Alba", "20:00 Quota 2400m", "42:00 Vento calmo"]
    }
  ];
  function formatBytes(bytes) {
    const n = Math.max(0, Number(bytes) || 0);
    if (n >= 1e9) return `${(n / 1e9).toFixed(1).replace(".", ",")} GB`;
    if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace(".", ",")} MB`;
    if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
    return `${n} B`;
  }
  function createDesktopStore() {
    return {
      fullStage: false,
      settingsTab: "appearance",
      // 'appearance' | 'layout' | 'devices' | 'apps'
      settingsOpen: false,
      calendarDrawerOpen: false,
      commsPopoverOpen: false,
      filesFilter: "recent",
      // 'recent' | 'room' | 'phone' | 'usb' | 'folders'
      filesSplitUsb: false,
      selectedCalendarDate: "2026-12-20",
      volumes: [
        {
          id: "usb-kingston",
          label: "Chiavetta Kingston",
          mountPoint: "/run/media/carlo/Kingston 32GB",
          device: "/dev/sdb1",
          fsType: "exFAT",
          totalBytes: 32e9,
          freeBytes: 248e8,
          mounted: true,
          busyProgress: 0,
          lastCopiedFileName: null
        }
      ],
      files: [
        {
          id: "file-budget-pdf",
          name: "Budget_Q4_v3.pdf",
          kind: "pdf",
          appId: "pdfcraft",
          sizeBytes: 482e4,
          modifiedLabel: "Oggi \xB7 14:18",
          location: "room",
          roomId: "workspace",
          folder: "Documenti/Workspace",
          deviceLabel: "Questo computer",
          volumeId: null,
          summary: "Preventivo infrastruttura Q4 allegato da Davide",
          pdfData: {
            pages: 4,
            highlight: true,
            compressed: false,
            signed: false,
            rows: [
              { label: "Compute nodi core", val: "\u20AC 11.400", highlight: false },
              { label: "Storage replica & backup", val: "\u20AC 6.900 (+14%)", highlight: true },
              { label: "Rete & traffico CDN", val: "\u20AC 3.700", highlight: false }
            ],
            total: "\u20AC 22.000"
          }
        },
        {
          id: "file-contratto-doc",
          name: "Proposta_QueryEngine_2027.md",
          kind: "doc",
          appId: "wordcraft",
          sizeBytes: 184e3,
          modifiedLabel: "Oggi \xB7 11:40",
          location: "room",
          roomId: "workspace",
          folder: "Documenti/Workspace",
          deviceLabel: "Questo computer",
          volumeId: null,
          summary: "Documento condiviso con sintesi esecutiva e SLA",
          docData: {
            heading: "Proposta Architetturale QueryEngine v3",
            lead: "Sintesi comparativa per la consegna di gioved\xEC mattina a Davide.",
            paragraphs: [
              "L\u2019adozione del motore ibrido riduce la latenza sulle query complesse del 34%, mantenendo invariato il budget mensile di calcolo.",
              "Per la voce Storage abbiamo predisposto la compattazione automatica degli snapshot oltre i 30 giorni, riallineando i costi al piano Q4."
            ],
            table: [
              ["Voce", "Attuale", "Con QueryEngine v3"],
              ["Latenza p95", "118 ms", "62 ms (\u221247%)"],
              ["Costo Storage Q4", "\u20AC 6.900", "\u20AC 5.400"]
            ]
          }
        },
        {
          id: "file-foto-studio",
          name: "Mockup_Stanza_Studio.png",
          kind: "image",
          appId: "photocraft",
          sizeBytes: 645e4,
          modifiedLabel: "Ieri \xB7 19:05",
          location: "phone",
          roomId: "personale",
          folder: "Foto/Telefono",
          deviceLabel: "Telefono",
          volumeId: null,
          summary: "Scatto sincronizzato dal telefono pronto per il ritocco",
          photoData: {
            exposure: 6,
            contrast: 12,
            warmth: 8,
            saturation: 10,
            preset: "Naturale"
          }
        },
        {
          id: "file-schema-svg",
          name: "Schema_Flusso_Workspace.svg",
          kind: "vector",
          appId: "vectorcraft",
          sizeBytes: 92e3,
          modifiedLabel: "Ieri \xB7 16:30",
          location: "room",
          roomId: "lavoro",
          folder: "Progetti/Architettura",
          deviceLabel: "Portatile studio",
          volumeId: null,
          summary: "Diagramma vettoriale a 3 nodi per le slide di gioved\xEC",
          vectorData: {
            accent: "#2ef2b8",
            secondary: "#4f9cff",
            strokeWidth: 2.5,
            nodes: ["Ingresso Mail & Teams", "Sintesi & Verifica", "Consegna Cliente"]
          }
        },
        {
          id: "file-fattura-indexer",
          name: "Fattura_Indexer_042.pdf",
          kind: "pdf",
          appId: "pdfcraft",
          sizeBytes: 212e4,
          modifiedLabel: "18 dic \xB7 17:20",
          location: "room",
          roomId: "workspace",
          folder: "Amministrazione",
          deviceLabel: "Questo computer",
          volumeId: null,
          summary: "Fattura Q4 piattaforma e modulo integrazioni",
          pdfData: {
            pages: 2,
            highlight: true,
            compressed: false,
            signed: false,
            rows: [
              { label: "Canone piattaforma Q4", val: "\u20AC 4.200", highlight: false },
              { label: "Modulo integrazioni extra", val: "\u20AC 950", highlight: true },
              { label: "IVA 22%", val: "\u20AC 1.133", highlight: false }
            ],
            total: "\u20AC 6.283"
          }
        },
        {
          id: "file-usb-presentazione",
          name: "Slide_Kickoff_Cliente.pdf",
          kind: "pdf",
          appId: "pdfcraft",
          sizeBytes: 84e5,
          modifiedLabel: "15 dic \xB7 10:12",
          location: "usb",
          roomId: "workspace",
          folder: "Kingston 32GB",
          deviceLabel: "Chiavetta Kingston",
          volumeId: "usb-kingston",
          summary: "Copia gi\xE0 presente sulla chiavetta USB",
          pdfData: {
            pages: 12,
            highlight: false,
            compressed: true,
            signed: true,
            rows: [
              { label: "Obiettivi Q1", val: "Approvati", highlight: false },
              { label: "Milestone rilascio", val: "15 Gennaio", highlight: true }
            ],
            total: "12 slide"
          }
        }
      ],
      calendarEvents: [
        {
          id: "ev-standup",
          date: "2026-12-20",
          time: "09:30",
          endTime: "10:00",
          title: "Allineamento Davide \xB7 Budget & QueryEngine",
          location: "Videochiamata \xB7 Stanza Meet",
          color: "#2ef2b8",
          canJoinCall: true,
          participants: ["Davide R.", "Marta B."]
        },
        {
          id: "ev-review",
          date: "2026-12-20",
          time: "14:30",
          endTime: "15:15",
          title: "Revisione design & benchmark latenza",
          location: "Studio / Condivisione schermo",
          color: "#4f9cff",
          canJoinCall: true,
          participants: ["Team Ricerca"]
        },
        {
          id: "ev-dentist",
          date: "2026-12-20",
          time: "18:00",
          endTime: "19:00",
          title: "Cena di fine anno con amici",
          location: "Navigli \xB7 Milano",
          color: "#fbbf24",
          canJoinCall: false,
          participants: ["Marco", "Elena", "Sara"]
        },
        {
          id: "ev-tomorrow",
          date: "2026-12-21",
          time: "11:00",
          endTime: "11:45",
          title: "Consegna finale deck Q4 al cliente",
          location: "Videochiamata",
          color: "#a78bfa",
          canJoinCall: true,
          participants: ["Davide R.", "Cliente"]
        }
      ],
      commsThreads: [
        {
          id: "chat-davide",
          contact: "Davide R.",
          avatar: "DR",
          channel: "WhatsApp \xB7 Telefono",
          color: "#2ef2b8",
          time: "09:04",
          unread: 2,
          online: true,
          phone: "+39 348 512 9041",
          messages: [
            { from: "them", time: "09:02", text: "Ciao Carlo! Hai avuto modo di dare un occhio alla riga storage del PDF?" },
            { from: "them", time: "09:04", text: "Se riesci mettimi anche una copia sulla chiavetta prima che ci vediamo alle 9:30." }
          ]
        },
        {
          id: "chat-marta",
          contact: "Marta B.",
          avatar: "MB",
          channel: "Teams",
          color: "#4f9cff",
          time: "Ieri",
          unread: 1,
          online: true,
          phone: "+39 335 801 4420",
          messages: [
            { from: "them", time: "18:14", text: "Ho caricato i 3 vocali della riunione fornitori, quando vuoi li sintetizziamo." }
          ]
        },
        {
          id: "chat-elena",
          contact: "Elena",
          avatar: "EL",
          channel: "Telegram \xB7 Telefono",
          color: "#f472b6",
          time: "Ieri",
          unread: 0,
          online: false,
          phone: "+39 340 229 1183",
          messages: [
            { from: "me", time: "19:40", text: "Prenotato per 4 alle 20:30 sui Navigli!" },
            { from: "them", time: "19:42", text: "Perfetto, a domani sera \u2728" }
          ]
        }
      ],
      callLogs: [
        { id: "call-1", contact: "Davide R.", kind: "missed", time: "08:52", via: "Telefono", duration: "Chiamata persa" },
        { id: "call-2", contact: "Marta B.", kind: "incoming", time: "Ieri \xB7 17:10", via: "Teams Audio", duration: "11 min" },
        { id: "call-3", contact: "Studio Commercialista", kind: "outgoing", time: "18 dic", via: "Telefono", duration: "4 min" }
      ],
      activeCommsThreadId: "chat-davide",
      activeCall: null,
      // { title, participants, muted, cameraOn, startedAtMs }
      media: {
        activeVideoId: "yt-calm-tech",
        playing: false,
        progressSec: 128,
        customYoutubeUrl: null,
        customTitle: null,
        pipActive: false,
        pipX: null,
        pipY: null
      },
      browser: {
        url: "https://it.wikipedia.org/wiki/Calm_technology",
        title: "Calm technology \u2014 Wikipedia",
        history: [
          { title: "Calm technology \u2014 Wikipedia", url: "https://it.wikipedia.org/wiki/Calm_technology" },
          { title: "Hacker News", url: "https://news.ycombinator.com" },
          { title: "Previsioni Meteo Milano", url: "https://meteo.it/milano" }
        ]
      },
      activeFileId: "file-contratto-doc"
    };
  }
  function searchLauncherItems(rawQuery, desktopStore) {
    const q = String(rawQuery || "").trim();
    const lower = q.toLowerCase();
    const results = [];
    if (!q) {
      ["files", "wordcraft", "youtube", "calendar", "comms"].forEach((id) => {
        const app = APP_CATALOG.find((a) => a.id === id);
        if (app) {
          results.push({
            type: "app",
            id: `app-${app.id}`,
            appId: app.id,
            title: app.name,
            subtitle: app.summary,
            badge: app.badge,
            enterHint: `\u21B5 Apri ${app.name}`,
            icon: app.icon
          });
        }
      });
      return results;
    }
    if (/^(https?:\/\/\S+|([a-z0-9-]+\.)+(it|com|org|net|io|dev|ai|app|tv|be)(\/\S*)?)$/i.test(q)) {
      const normalizedUrl = /^https?:\/\//i.test(q) ? q : `https://${q}`;
      const isYt = /youtube\.com|youtu\.be/i.test(normalizedUrl);
      results.push({
        type: isYt ? "youtube-url" : "url",
        id: `url-${normalizedUrl}`,
        url: normalizedUrl,
        title: isYt ? `Riproduci da YouTube: ${q}` : `Apri sito web: ${normalizedUrl}`,
        subtitle: isYt ? "Apre il player video con supporto Picture-in-Picture" : "Apre nel Browser Web integrato",
        badge: isYt ? "YouTube \xB7 PiP" : "Web",
        enterHint: isYt ? "\u21B5 Guarda video" : "\u21B5 Apri pagina",
        icon: isYt ? "play" : "globe"
      });
    }
    if (/(youtube|guarda\s+video|metti\s+un\s+video|riproduci\s+video)/i.test(lower)) {
      const matchedMedia = MEDIA_CATALOG.find((m) => lower.split(/\s+/).some((w) => w.length > 3 && m.title.toLowerCase().includes(w))) || MEDIA_CATALOG[0];
      results.push({
        type: "media",
        id: `media-${matchedMedia.id}`,
        videoId: matchedMedia.id,
        queryTitle: q,
        title: `Guarda: ${matchedMedia.title}`,
        subtitle: `${matchedMedia.channel} \xB7 ${matchedMedia.durationLabel} \xB7 Picture-in-Picture attivo`,
        badge: "YouTube & Video",
        enterHint: "\u21B5 Riproduci ora",
        icon: "play"
      });
    }
    for (const app of APP_CATALOG) {
      const score = app.name.toLowerCase().startsWith(lower) ? 3 : app.name.toLowerCase().includes(lower) ? 2 : app.keywords.some((k) => k.includes(lower) || lower.length >= 3 && lower.includes(k)) ? 1 : 0;
      if (score > 0) {
        results.push({
          type: "app",
          score,
          id: `app-${app.id}`,
          appId: app.id,
          title: app.name,
          subtitle: app.summary,
          badge: app.badge,
          enterHint: `\u21B5 Apri ${app.name}`,
          icon: app.icon
        });
      }
    }
    const mountedUsbIds = new Set(
      (desktopStore?.volumes || []).filter((v) => v.mounted).map((v) => v.id)
    );
    for (const file of desktopStore?.files || []) {
      if (file.volumeId && !mountedUsbIds.has(file.volumeId)) continue;
      if (file.name.toLowerCase().includes(lower) || file.summary.toLowerCase().includes(lower) || file.folder.toLowerCase().includes(lower)) {
        const appName = APP_CATALOG.find((a) => a.id === file.appId)?.name || "Editor";
        results.push({
          type: "file",
          id: `file-${file.id}`,
          fileId: file.id,
          appId: file.appId,
          title: file.name,
          subtitle: `${file.deviceLabel} \xB7 ${formatBytes(file.sizeBytes)} \xB7 ${file.modifiedLabel}`,
          badge: appName,
          enterHint: `\u21B5 Modifica in ${appName}`,
          icon: file.kind === "image" ? "image" : file.kind === "vector" ? "vector" : file.kind === "pdf" ? "pdf" : "doc"
        });
      }
    }
    results.push({
      type: "ai",
      id: "ai-intent",
      prompt: q,
      title: `Chiedi a MinOS: \u201C${q}\u201D`,
      subtitle: "Esegue l\u2019azione nella stanza attiva o genera una vista su misura",
      badge: "Assistente",
      enterHint: "\u21B5 Invia a MinOS",
      icon: "sparkles"
    });
    return results.slice(0, 7);
  }
  function copyFileToVolume(desktopStore, fileId, volumeId = "usb-kingston") {
    const vol = desktopStore.volumes.find((v) => v.id === volumeId && v.mounted);
    if (!vol) {
      return { ok: false, error: "Nessuna chiavetta USB collegata" };
    }
    const src = desktopStore.files.find((f) => f.id === fileId);
    if (!src) {
      return { ok: false, error: "File non trovato" };
    }
    if (src.volumeId === vol.id) {
      return { ok: true, alreadyOnUsb: true, file: src, volume: vol };
    }
    if (vol.freeBytes < src.sizeBytes) {
      return { ok: false, error: "Spazio insufficiente sulla chiavetta USB" };
    }
    const existingCopy = desktopStore.files.find(
      (f) => f.volumeId === vol.id && f.name.toLowerCase() === src.name.toLowerCase()
    );
    if (existingCopy) {
      existingCopy.modifiedLabel = "Adesso \xB7 Aggiornato";
      existingCopy.sizeBytes = src.sizeBytes;
      vol.lastCopiedFileName = existingCopy.name;
      return { ok: true, updated: true, file: existingCopy, volume: vol };
    }
    const usbCopy = {
      ...structuredClone(src),
      id: `usb-copy-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      location: "usb",
      folder: vol.label,
      deviceLabel: vol.label,
      volumeId: vol.id,
      modifiedLabel: "Adesso \xB7 Copiato"
    };
    desktopStore.files.unshift(usbCopy);
    vol.freeBytes = Math.max(0, vol.freeBytes - src.sizeBytes);
    vol.lastCopiedFileName = usbCopy.name;
    return {
      ok: true,
      file: usbCopy,
      volume: vol,
      undo: () => {
        const idx = desktopStore.files.findIndex((f) => f.id === usbCopy.id);
        if (idx >= 0) {
          desktopStore.files.splice(idx, 1);
          vol.freeBytes += src.sizeBytes;
        }
      }
    };
  }
  function ejectVolume(desktopStore, volumeId = "usb-kingston") {
    const vol = desktopStore.volumes.find((v) => v.id === volumeId);
    if (!vol || !vol.mounted) return { ok: false, error: "Unit\xE0 gi\xE0 rimossa" };
    vol.mounted = false;
    if (desktopStore.filesFilter === "usb") {
      desktopStore.filesFilter = "recent";
    }
    desktopStore.filesSplitUsb = false;
    return { ok: true, volume: vol };
  }
  function mountVolume(desktopStore, volumeId = "usb-kingston") {
    const vol = desktopStore.volumes.find((v) => v.id === volumeId);
    if (!vol) return { ok: false };
    vol.mounted = true;
    return { ok: true, volume: vol };
  }
  function applyCraftAiEdit(desktopStore, fileId, rawPrompt) {
    const file = desktopStore.files.find((f) => f.id === fileId);
    if (!file) return null;
    const p = String(rawPrompt || "").trim();
    const lower = p.toLowerCase();
    if (file.appId === "wordcraft" && file.docData) {
      if (/(tabella|riga|voce|costo)/i.test(lower)) {
        file.docData.table.push(["Backup georeplicato", "Incluso", "Incluso (RPO 15m)"]);
        file.modifiedLabel = "Adesso \xB7 Modificato con WordCraft";
        return "Aggiunta riga alla tabella in WordCraft";
      }
      if (/(titolo|intestazione|incisiv|formale)/i.test(lower)) {
        file.docData.heading = "Piano Esecutivo QueryEngine v3 \u2014 Consegna Q4";
        file.modifiedLabel = "Adesso \xB7 Titolo aggiornato";
        return "Titolo aggiornato in WordCraft";
      }
      file.docData.paragraphs.push(p);
      file.modifiedLabel = "Adesso \xB7 Paragrafo aggiunto";
      return "Paragrafo inserito nel documento WordCraft";
    }
    if (file.appId === "pdfcraft" && file.pdfData) {
      if (/(firma|approva)/i.test(lower)) {
        file.pdfData.signed = true;
        file.modifiedLabel = "Adesso \xB7 Firmato";
        return `Firma applicata a ${file.name}`;
      }
      if (/(comprim|legger|riduci)/i.test(lower)) {
        file.pdfData.compressed = true;
        file.modifiedLabel = "Adesso \xB7 Compresso";
        return `${file.name} compresso (\u221274%)`;
      }
      file.pdfData.highlight = true;
      return `Evidenziazione aggiornata su ${file.name}`;
    }
    if (file.appId === "photocraft" && file.photoData) {
      if (/(caldo|warm|tramonto)/i.test(lower)) {
        file.photoData.warmth = 28;
        file.photoData.preset = "Caldo editoriale";
      } else if (/(contrasto|nitid|vivido)/i.test(lower)) {
        file.photoData.contrast = 26;
        file.photoData.saturation = 20;
        file.photoData.preset = "Nitido";
      } else if (/(bianco e nero|mono)/i.test(lower)) {
        file.photoData.saturation = -100;
        file.photoData.contrast = 22;
        file.photoData.preset = "Monocromo";
      } else {
        file.photoData.exposure = Math.min(35, file.photoData.exposure + 10);
        file.photoData.preset = "Luminoso";
      }
      file.modifiedLabel = "Adesso \xB7 Ritoccato in PhotoCraft";
      return `Filtro "${file.photoData.preset}" applicato in PhotoCraft`;
    }
    if (file.appId === "vectorcraft" && file.vectorData) {
      file.vectorData.nodes.push(p.length > 28 ? `${p.slice(0, 26)}\u2026` : p);
      file.modifiedLabel = "Adesso \xB7 Nodo aggiunto";
      return "Nuovo nodo aggiunto allo schema VectorCraft";
    }
    return null;
  }
  function addCalendarEvent(desktopStore, { title, time = "16:00", endTime = "16:30", date = null, canJoinCall = false }) {
    const cleanTitle = String(title || "").trim();
    if (!cleanTitle) return null;
    const ev = {
      id: `ev-${Date.now()}`,
      date: date || desktopStore.selectedCalendarDate || "2026-12-20",
      time,
      endTime,
      title: cleanTitle,
      location: canJoinCall ? "Videochiamata" : "Promemoria personale",
      color: "#2ef2b8",
      canJoinCall,
      participants: ["Tu"]
    };
    desktopStore.calendarEvents.push(ev);
    desktopStore.calendarEvents.sort((a, b) => a.time.localeCompare(b.time));
    return ev;
  }
  function sendCommsReply(desktopStore, threadId, text) {
    const clean = String(text || "").trim();
    if (!clean) return null;
    const thread = desktopStore.commsThreads.find((t) => t.id === threadId);
    if (!thread) return null;
    const now = /* @__PURE__ */ new Date();
    const hhmm = `${String(now.getHours()).padStart(2, "0")}:${String(now.getMinutes()).padStart(2, "0")}`;
    const msg = { from: "me", time: hhmm, text: clean };
    thread.messages.push(msg);
    thread.unread = 0;
    thread.time = hhmm;
    return msg;
  }
  function totalUnreadComms(desktopStore) {
    const chatUnread = (desktopStore.commsThreads || []).reduce((acc, t) => acc + (t.unread || 0), 0);
    const missedCalls = (desktopStore.callLogs || []).filter((c) => c.kind === "missed").length;
    return chatUnread + missedCalls;
  }

  // minos/apps/agentshell/src/desktop/desktop-surfaces.js
  var escapeHtml = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  var DESKTOP_ICONS = {
    doc: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/></svg>',
    pdf: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><path d="M9 15h6"/></svg>',
    image: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2.5"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>',
    vector: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 19 7-7 3 3-7 7-3-3z"/><path d="m18 13-1.5-7.5L2 2l3.5 14.5L13 18l5-5z"/><circle cx="11" cy="11" r="2"/></svg>',
    folder: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>',
    play: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="6 4 20 12 6 20 6 4"/></svg>',
    globe: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><line x1="2" y1="12" x2="22" y2="12"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/></svg>',
    calendar: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="18" rx="2.5"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/></svg>',
    chat: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>',
    sliders: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/></svg>',
    sparkles: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c.5 4.5 2.5 6.5 7 7-4.5.5-6.5 2.5-7 7-.5-4.5-2.5-6.5-7-7 4.5-.5 6.5-2.5 7-7Z"/></svg>',
    usb: '<svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><circle cx="10" cy="7" r="1"/><circle cx="4" cy="20" r="1"/><path d="M4.7 19.3 19 5"/><path d="m21 3-3 1 2 2Z"/><path d="M9.26 7.68 5 12l2 5"/><path d="m10 14 5 2 3.5-3.5"/><path d="m18 12 1-1 1 1-1 1Z"/></svg>',
    eject: '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 5 5 14 19 14 12 5"/><line x1="5" y1="19" x2="19" y2="19"/></svg>'
  };
  var DOCKED_VIEW_IDS = /* @__PURE__ */ new Set([
    "app-files",
    "app-wordcraft",
    "app-pdfcraft",
    "app-photocraft",
    "app-vectorcraft",
    "app-youtube",
    "app-browser",
    "app-calendar",
    "app-comms",
    "app-call"
  ]);
  var DOCKED_TAB_META = {
    "app-files": { label: "File e Raccolta", eyebrow: "Archivio & Dispositivi" },
    "app-wordcraft": { label: "WordCraft", eyebrow: "Applicazione nativa \xB7 Craft" },
    "app-pdfcraft": { label: "PdfCraft", eyebrow: "Applicazione nativa \xB7 Craft" },
    "app-photocraft": { label: "PhotoCraft", eyebrow: "Applicazione nativa \xB7 Craft" },
    "app-vectorcraft": { label: "VectorCraft", eyebrow: "Applicazione nativa \xB7 Craft" },
    "app-youtube": { label: "YouTube & Video", eyebrow: "Media \xB7 60fps & Picture-in-Picture" },
    "app-browser": { label: "Browser Web", eyebrow: "Navigazione Web" },
    "app-calendar": { label: "Calendario", eyebrow: "Agenda & Riunioni" },
    "app-comms": { label: "Messaggi & Chiamate", eyebrow: "Telefono & Chat sincronizzate" },
    "app-call": { label: "Videochiamata", eyebrow: "In comunicazione \xB7 Audio/Video" }
  };
  function extractYoutubeEmbedId(rawUrl) {
    const s = String(rawUrl || "").trim();
    const m1 = s.match(/[?&]v=([a-zA-Z0-9_-]{11})/);
    if (m1) return m1[1];
    const m2 = s.match(/youtu\.be\/([a-zA-Z0-9_-]{11})/);
    if (m2) return m2[1];
    const m3 = s.match(/youtube\.com\/embed\/([a-zA-Z0-9_-]{11})/);
    if (m3) return m3[1];
    return null;
  }
  function initDesktopSurfaces(host) {
    const {
      desktopStore,
      getProfile,
      studioPresets,
      applyUiAdaptation,
      resetOriginalOrganicUi,
      rollbackUi,
      canRollbackUi,
      getSnapshot,
      openStageApp,
      getCurrentDetailView,
      isInDetailMode,
      rerenderStage,
      showToast,
      closeHostPopovers,
      omniInputEl
    } = host;
    const ctxMenuEl = document.getElementById("desktop-context-menu");
    const settingsBackdropEl = document.getElementById("settings-backdrop");
    const calendarDrawerEl = document.getElementById("calendar-drawer");
    const commsPopoverEl = document.getElementById("comms-popover");
    const usbPillEl = document.getElementById("usb-hotplug-pill");
    const launcherPopupEl = document.getElementById("launcher-popup");
    const pipWindowEl = document.getElementById("pip-window");
    const stageExpandBtn = document.getElementById("stage-expand-btn");
    let launcherItems = [];
    let launcherSelectedIdx = 0;
    let launcherVisible = false;
    let mediaAnimFrame = null;
    function closeContextMenu() {
      ctxMenuEl?.classList.remove("open");
    }
    function openContextMenu(clientX, clientY) {
      if (!ctxMenuEl) return;
      closeHostPopovers();
      closeCalendarDrawer();
      closeCommsPopover();
      hideLauncher();
      const usbVol = desktopStore.volumes[0];
      const usbMounted = Boolean(usbVol?.mounted);
      ctxMenuEl.innerHTML = `
      <button type="button" class="ctx-menu-item" data-ctx="personalize">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Personalizza aspetto\u2026</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="layout">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sparkles}<span>Disposizione bolle\u2026</span></span>
      </button>
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="files">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.folder}<span>Apri File e Raccolta</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="calendar">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.calendar}<span>Agenda e Calendario</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="toggle-usb">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.usb}<span>${usbMounted ? "Mostra Chiavetta USB" : "Collega Chiavetta USB"}</span></span>
      </button>
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="settings">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Impostazioni MinOS\u2026</span></span>
        <span class="ctx-menu-kbd">\u2318,</span>
      </button>
    `;
      const menuW = 244;
      const menuH = 250;
      const x = Math.min(clientX, window.innerWidth - menuW - 14);
      const y = Math.min(clientY, window.innerHeight - menuH - 14);
      ctxMenuEl.style.left = `${Math.max(12, x)}px`;
      ctxMenuEl.style.top = `${Math.max(12, y)}px`;
      ctxMenuEl.classList.add("open");
      ctxMenuEl.querySelectorAll("[data-ctx]").forEach((btn) => {
        btn.onclick = () => {
          const act = btn.dataset.ctx;
          closeContextMenu();
          if (act === "personalize") openSettings("appearance");
          else if (act === "layout") openSettings("layout");
          else if (act === "settings") openSettings("appearance");
          else if (act === "files") openStageApp("app-files");
          else if (act === "calendar") openStageApp("app-calendar");
          else if (act === "toggle-usb") {
            if (!usbMounted) {
              mountVolume(desktopStore);
              renderUsbPill();
              showToast("Chiavetta Kingston (32 GB) collegata");
            } else {
              desktopStore.filesFilter = "recent";
              desktopStore.filesSplitUsb = true;
              openStageApp("app-files");
            }
          }
        };
      });
    }
    document.addEventListener("contextmenu", (e) => {
      if (e.target.closest(
        'input, textarea, [contenteditable="true"], .hl-terminal-lens, .board-card, .docked-app-surface, .settings-sheet'
      )) {
        return;
      }
      e.preventDefault();
      openContextMenu(e.clientX, e.clientY);
    });
    function openSettings(tab = "appearance") {
      desktopStore.settingsTab = tab;
      desktopStore.settingsOpen = true;
      closeHostPopovers();
      closeContextMenu();
      renderSettingsSheet();
      settingsBackdropEl?.classList.add("open");
    }
    function closeSettings() {
      desktopStore.settingsOpen = false;
      settingsBackdropEl?.classList.remove("open");
    }
    function renderSettingsSheet() {
      if (!settingsBackdropEl) return;
      const prof = getProfile();
      const curShader = prof.styles?.shader_preset || "metaball-aurora";
      const curTheme = prof.styles?.theme_mode || "dark";
      const curTopo = prof.layout?.topology || "orbital-cluster";
      const curNav = prof.navigation?.lens_nav_style || "floating-pills";
      const curVoiceHints = prof.navigation?.show_voice_hints !== false;
      const splitPct = Math.round((prof.layout?.detail_split_ratio || 0.42) * 100);
      const tab = desktopStore.settingsTab;
      const usbVol = desktopStore.volumes[0];
      let bodyHtml = "";
      if (tab === "appearance") {
        bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Modalit\xE0 colore</span><span> Contrasto verificato (WCAG AA)</span></div>
          <div class="settings-grid-2">
            <button type="button" class="settings-card-opt ${curTheme === "dark" ? "active" : ""}" data-set-theme="dark">
              <div class="settings-opt-title">Notte profonda</div>
              <div class="settings-opt-sub">Vetro rifrattivo su sfondo calmo scuro</div>
            </button>
            <button type="button" class="settings-card-opt ${curTheme === "light" ? "active" : ""}" data-set-theme="light">
              <div class="settings-opt-title">Carta chiara</div>
              <div class="settings-opt-sub">Luminoso ed editoriale per ambienti soleggiati</div>
            </button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Atmosfera del desktop</span></div>
          <div class="settings-grid-2">
            ${studioPresets.map(
          (p) => `
              <button type="button" class="settings-card-opt ${curShader === p.patch?.styles?.shader_preset ? "active" : ""}" data-set-preset="${escapeHtml(p.id)}">
                <div class="settings-opt-title">${escapeHtml(p.title)}</div>
                <div class="settings-opt-sub">${escapeHtml(p.reason)}</div>
              </button>`
        ).join("")}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Ripristino sicuro</span><span>Ctrl+Alt+R</span></div>
          <div style="display:flex;gap:8px;flex-wrap:wrap;">
            ${canRollbackUi() ? '<button type="button" class="btn" id="settings-undo-ui">Annulla ultima modifica</button>' : ""}
            <button type="button" class="btn" id="settings-reset-ui">Ripristina aspetto originale</button>
          </div>
        </div>
      `;
      } else if (tab === "layout") {
        bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Disposizione delle bolle</span></div>
          <div class="settings-grid-2">
            ${[
          ["orbital-cluster", "Cluster di bolle fluido", "Le 5 bolle si toccano al centro come schiuma viva"],
          ["docked-columns", "Colonna laterale", "Bolle ordinate lungo il bordo sinistro"],
          ["focus-zen", "Focus Zen", "La bolla principale al centro, le altre attorno"],
          ["grid-bento", "Griglia ordinata", "Disposizione simmetrica a schede distinte"]
        ].map(
          ([id, title, sub]) => `
              <button type="button" class="settings-card-opt ${curTopo === id ? "active" : ""}" data-set-topo="${id}">
                <div class="settings-opt-title">${title}</div>
                <div class="settings-opt-sub">${sub}</div>
              </button>`
        ).join("")}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Stile schede e viste aperte</span></div>
          <div class="settings-grid-2">
            ${[
          ["floating-pills", "Pillole morbide", "Barra leggera sopra la superficie attiva"],
          ["vertical-rail", "Colonna viste", "Elenco verticale compatto"],
          ["keybind-tabs", "Scorciatoie visibili", "Mostra \u23251, \u23252\u2026 accanto a ogni vista"],
          ["minimal-breadcrumbs", "Essenziale", "Nasconde le schede quando non servono"]
        ].map(
          ([id, title, sub]) => `
              <button type="button" class="settings-card-opt ${curNav === id ? "active" : ""}" data-set-nav="${id}">
                <div class="settings-opt-title">${title}</div>
                <div class="settings-opt-sub">${sub}</div>
              </button>`
        ).join("")}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Ampiezza colonna bolla (${splitPct}%)</span></div>
          <input type="range" min="30" max="54" value="${splitPct}" class="sys-slider" id="settings-split-slider" />
          <label style="display:flex;align-items:center;gap:8px;font-size:12.5px;color:var(--text-secondary);margin-top:6px;cursor:pointer;">
            <input type="checkbox" id="settings-voice-hints" ${curVoiceHints ? "checked" : ""} />
            Mostra suggerimenti vocali \u201CProva a dire\u2026\u201D nella schermata principale
          </label>
        </div>
      `;
      } else if (tab === "devices") {
        const snap = getSnapshot();
        const activeBubbles = (snap?.bubbles || []).filter(
          (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
        );
        bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Archiviazione rimovibile &amp; USB</span></div>
          <div class="sys-device-row" style="padding:11px 13px;">
            <div class="sys-row-main">
              <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
              <div>
                <div class="sys-row-title">${escapeHtml(usbVol.label)} (${escapeHtml(usbVol.fsType)})</div>
                <div class="sys-row-sub">${usbVol.mounted ? `${formatBytes(usbVol.freeBytes)} liberi su ${formatBytes(usbVol.totalBytes)} \xB7 ${escapeHtml(usbVol.mountPoint)}` : "Rimossa in sicurezza \u2014 pronta da ricollegare"}</div>
              </div>
            </div>
            <button type="button" class="btn" id="settings-usb-toggle">${usbVol.mounted ? "\u23CF Espelli" : "Collega"}</button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Dispositivi personali sincronizzati</span></div>
          <div class="sys-row-list">
            <div class="sys-device-row"><span class="sys-row-title">Questo computer</span><span class="sys-pill-state" style="color:#7dfce0;">In uso</span></div>
            <div class="sys-device-row"><span class="sys-row-title">Telefono \xB7 Messaggi, chiamate e foto</span><span class="sys-pill-state">Collegato</span></div>
            <div class="sys-device-row"><span class="sys-row-title">Portatile studio \xB7 Documenti</span><span class="sys-pill-state">In standby</span></div>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Permessi automatici delle bolle (${activeBubbles.length})</span></div>
          <button type="button" class="btn btn-pop" id="settings-revoke-btn" style="align-self:flex-start;">Sospendi tutti gli accessi automatici</button>
        </div>
      `;
      } else {
        bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Applicazioni integrate nello Stage Wayland</span></div>
          <div class="settings-grid-2">
            ${APP_CATALOG.filter((a) => a.id !== "settings").map(
          (app) => `
              <button type="button" class="settings-card-opt" data-launch-app="${escapeHtml(app.id)}">
                <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                  <span class="settings-opt-title">${escapeHtml(app.name)}</span>
                  <span class="source-tag">${escapeHtml(app.badge)}</span>
                </div>
                <div class="settings-opt-sub">${escapeHtml(app.summary)}</div>
              </button>`
        ).join("")}
          </div>
        </div>
      `;
      }
      const tabTitles = {
        appearance: "Aspetto e Stile",
        layout: "Disposizione e Viste",
        devices: "Dispositivi e Archiviazione",
        apps: "Applicazioni"
      };
      settingsBackdropEl.innerHTML = `
      <div class="settings-sheet glass" role="dialog" aria-label="Impostazioni MinOS">
        <aside class="settings-sidebar">
          <div class="settings-brand">Impostazioni MinOS</div>
          <button type="button" class="settings-nav-btn ${tab === "appearance" ? "active" : ""}" data-stab="appearance">${DESKTOP_ICONS.sliders}<span>Aspetto e Stile</span></button>
          <button type="button" class="settings-nav-btn ${tab === "layout" ? "active" : ""}" data-stab="layout">${DESKTOP_ICONS.sparkles}<span>Disposizione</span></button>
          <button type="button" class="settings-nav-btn ${tab === "devices" ? "active" : ""}" data-stab="devices">${DESKTOP_ICONS.usb}<span>Dispositivi &amp; USB</span></button>
          <button type="button" class="settings-nav-btn ${tab === "apps" ? "active" : ""}" data-stab="apps">${DESKTOP_ICONS.folder}<span>Applicazioni</span></button>
        </aside>
        <div class="settings-main">
          <div class="settings-head">
            <div class="settings-title">${tabTitles[tab] || "Impostazioni"}</div>
            <button type="button" class="settings-close" id="settings-close-btn" aria-label="Chiudi impostazioni">\xD7</button>
          </div>
          <div class="settings-content">${bodyHtml}</div>
        </div>
      </div>
    `;
      settingsBackdropEl.querySelector("#settings-close-btn").onclick = closeSettings;
      settingsBackdropEl.querySelectorAll("[data-stab]").forEach((b) => {
        b.onclick = () => {
          desktopStore.settingsTab = b.dataset.stab;
          renderSettingsSheet();
        };
      });
      settingsBackdropEl.querySelectorAll("[data-set-theme]").forEach((b) => {
        b.onclick = () => {
          const mode = b.dataset.setTheme;
          const patch = mode === "light" ? {
            styles: {
              theme_mode: "light",
              shader_preset: "calm-paper",
              palette: { bg_void: "#F5F3EE", text_primary: "#18181B", text_muted: "#52525B", accent_primary: "#0F766E" }
            }
          } : {
            styles: {
              theme_mode: "dark",
              shader_preset: "metaball-aurora",
              palette: { bg_void: "#05060C", text_primary: "#F3F6FC", text_muted: "#94A3B8", accent_primary: "#2EF2B8" }
            }
          };
          applyUiAdaptation(patch, `Tema ${mode}`).then(renderSettingsSheet);
        };
      });
      settingsBackdropEl.querySelectorAll("[data-set-preset]").forEach((b) => {
        b.onclick = () => {
          const p = studioPresets.find((x) => x.id === b.dataset.setPreset);
          if (p) applyUiAdaptation(p.patch, p.reason).then(renderSettingsSheet);
        };
      });
      settingsBackdropEl.querySelectorAll("[data-set-topo]").forEach((b) => {
        b.onclick = () => applyUiAdaptation({ layout: { topology: b.dataset.setTopo } }, `Disposizione ${b.dataset.setTopo}`).then(
          renderSettingsSheet
        );
      });
      settingsBackdropEl.querySelectorAll("[data-set-nav]").forEach((b) => {
        b.onclick = () => applyUiAdaptation({ navigation: { lens_nav_style: b.dataset.setNav } }, `Viste ${b.dataset.setNav}`).then(
          renderSettingsSheet
        );
      });
      const splitSlider = settingsBackdropEl.querySelector("#settings-split-slider");
      if (splitSlider) {
        splitSlider.onchange = () => {
          applyUiAdaptation({ layout: { detail_split_ratio: Number(splitSlider.value) / 100 } }, "Proporzione stage").then(
            renderSettingsSheet
          );
        };
      }
      const hintsCheck = settingsBackdropEl.querySelector("#settings-voice-hints");
      if (hintsCheck) {
        hintsCheck.onchange = () => {
          applyUiAdaptation({ navigation: { show_voice_hints: hintsCheck.checked } }, "Suggerimenti vocali").then(
            renderSettingsSheet
          );
        };
      }
      const undoBtn = settingsBackdropEl.querySelector("#settings-undo-ui");
      if (undoBtn) undoBtn.onclick = () => rollbackUi().then(renderSettingsSheet);
      const resetBtn = settingsBackdropEl.querySelector("#settings-reset-ui");
      if (resetBtn) resetBtn.onclick = () => resetOriginalOrganicUi().then(renderSettingsSheet);
      const usbToggle = settingsBackdropEl.querySelector("#settings-usb-toggle");
      if (usbToggle) {
        usbToggle.onclick = () => {
          if (usbVol.mounted) {
            ejectVolume(desktopStore, usbVol.id);
            showToast(`${usbVol.label} rimossa in sicurezza`);
          } else {
            mountVolume(desktopStore, usbVol.id);
            showToast(`${usbVol.label} collegata`);
          }
          renderUsbPill();
          renderSettingsSheet();
          rerenderStage();
        };
      }
      const revBtn = settingsBackdropEl.querySelector("#settings-revoke-btn");
      if (revBtn) {
        revBtn.onclick = () => showToast("Accessi automatici sospesi");
      }
      settingsBackdropEl.querySelectorAll("[data-launch-app]").forEach((b) => {
        b.onclick = () => {
          closeSettings();
          launchAppById(b.dataset.launchApp);
        };
      });
    }
    settingsBackdropEl?.addEventListener("click", (e) => {
      if (e.target === settingsBackdropEl) closeSettings();
    });
    function closeCalendarDrawer() {
      desktopStore.calendarDrawerOpen = false;
      calendarDrawerEl?.classList.remove("open");
      document.getElementById("clock")?.classList.remove("active");
    }
    function toggleCalendarDrawer() {
      const next = !calendarDrawerEl?.classList.contains("open");
      closeHostPopovers();
      closeContextMenu();
      closeCommsPopover();
      if (!next) {
        closeCalendarDrawer();
        return;
      }
      desktopStore.calendarDrawerOpen = true;
      renderCalendarDrawer();
      calendarDrawerEl?.classList.add("open");
      document.getElementById("clock")?.classList.add("active");
    }
    function renderCalendarDrawer() {
      if (!calendarDrawerEl) return;
      const selDate = desktopStore.selectedCalendarDate || "2026-12-20";
      const selDayNum = Number(selDate.split("-")[2]) || 20;
      const evDays = new Set(desktopStore.calendarEvents.map((e) => Number(e.date.split("-")[2])));
      const dayEvents = desktopStore.calendarEvents.filter((e) => e.date === selDate);
      const dows = ["L", "M", "M", "G", "V", "S", "D"];
      const cells = [];
      for (let k = 0; k < 1; k++) cells.push("<span></span>");
      for (let d = 1; d <= 31; d++) {
        const iso = `2026-12-${String(d).padStart(2, "0")}`;
        const cls = [
          "cal-day",
          d === 20 ? "is-today" : "",
          iso === selDate ? "is-selected" : "",
          evDays.has(d) ? "has-ev" : ""
        ].filter(Boolean).join(" ");
        cells.push(`<button type="button" class="${cls}" data-cal-date="${iso}">${d}</button>`);
      }
      calendarDrawerEl.innerHTML = `
      <div class="sys-pop-label">
        <span>Dicembre 2026</span>
        <span>${selDayNum === 20 ? "Oggi \xB7 Domenica 20" : `${selDayNum} Dicembre`}</span>
      </div>
      <div class="cal-mini-grid">
        ${dows.map((w) => `<span class="cal-dow">${w}</span>`).join("")}
        ${cells.join("")}
      </div>
      <div class="sys-pop-label" style="margin-top:2px;">
        <span>Programma (${dayEvents.length})</span>
        <button type="button" class="btn" id="cal-open-full" style="padding:3px 9px;font-size:11px;">Apri Calendario</button>
      </div>
      <div class="sys-row-list">
        ${dayEvents.length ? dayEvents.map(
        (ev) => `
                <div class="cal-ev-item" style="--ev-col:${escapeHtml(ev.color)};">
                  <div class="cal-ev-time">
                    <span>${escapeHtml(ev.time)} \u2013 ${escapeHtml(ev.endTime)}</span>
                    <span>${escapeHtml(ev.location)}</span>
                  </div>
                  <div class="cal-ev-title">${escapeHtml(ev.title)}</div>
                  ${ev.canJoinCall ? `<button type="button" class="btn btn-primary" data-join-call="${escapeHtml(ev.id)}" style="align-self:flex-start;padding:4px 10px;font-size:11.5px;margin-top:2px;">Entra nella videochiamata</button>` : ""}
                </div>`
      ).join("") : '<div style="font-size:12px;color:var(--text-secondary);padding:6px 2px;">Nessun impegno per questa giornata.</div>'}
      </div>
      <form class="cal-quick-form" id="cal-quick-form">
        <input type="text" class="cal-quick-input" id="cal-quick-input" placeholder="Nuovo evento (es. 16:30 Call Marta)\u2026" />
        <button type="button" class="btn" id="cal-quick-submit">+</button>
      </form>
    `;
      calendarDrawerEl.querySelectorAll("[data-cal-date]").forEach((b) => {
        b.onclick = (ev) => {
          ev.stopPropagation();
          desktopStore.selectedCalendarDate = b.dataset.calDate;
          renderCalendarDrawer();
        };
      });
      calendarDrawerEl.querySelector("#cal-open-full").onclick = () => {
        closeCalendarDrawer();
        openStageApp("app-calendar");
      };
      calendarDrawerEl.querySelectorAll("[data-join-call]").forEach((b) => {
        b.onclick = () => {
          const ev = desktopStore.calendarEvents.find((x) => x.id === b.dataset.joinCall);
          closeCalendarDrawer();
          startVideoCall(ev?.title || "Videochiamata", ev?.participants || ["Davide R."]);
        };
      });
      const addEvNow = () => {
        const inp = calendarDrawerEl.querySelector("#cal-quick-input");
        const raw = inp?.value?.trim();
        if (!raw) return;
        const m = raw.match(/^(\d{1,2}:\d{2})\s+(.+)$/);
        const time = m ? m[1].padStart(5, "0") : "16:30";
        const title = m ? m[2] : raw;
        addCalendarEvent(desktopStore, {
          title,
          time,
          endTime: "17:00",
          canJoinCall: /call|meet|riunione|video/i.test(title)
        });
        renderCalendarDrawer();
        rerenderStage();
        showToast(`Aggiunto in agenda: ${title}`);
      };
      calendarDrawerEl.querySelector("#cal-quick-submit").onclick = addEvNow;
      calendarDrawerEl.querySelector("#cal-quick-form").onsubmit = (e) => {
        e.preventDefault();
        addEvNow();
      };
    }
    function updateCommsBadge() {
      const pip = document.getElementById("comms-unread-pip");
      if (pip) pip.hidden = totalUnreadComms(desktopStore) === 0;
    }
    function closeCommsPopover() {
      desktopStore.commsPopoverOpen = false;
      commsPopoverEl?.classList.remove("open");
    }
    function toggleCommsPopover() {
      const next = !commsPopoverEl?.classList.contains("open");
      closeHostPopovers();
      closeContextMenu();
      closeCalendarDrawer();
      if (!next) {
        closeCommsPopover();
        return;
      }
      desktopStore.commsPopoverOpen = true;
      renderCommsPopover();
      commsPopoverEl?.classList.add("open");
    }
    function renderCommsPopover() {
      if (!commsPopoverEl) return;
      updateCommsBadge();
      const missed = desktopStore.callLogs.filter((c) => c.kind === "missed");
      commsPopoverEl.innerHTML = `
      <div class="sys-pop-label">
        <span>Messaggi &amp; Chiamate</span>
        <button type="button" class="btn" id="comms-open-stage" style="padding:3px 9px;font-size:11px;">Apri tutto</button>
      </div>
      ${missed.length ? `<div class="sys-device-row" style="border-color:rgba(251,113,133,0.35);background:rgba(244,63,94,0.09);">
              <div>
                <div class="sys-row-title" style="color:#fda4af;">Chiamata persa \xB7 ${escapeHtml(missed[0].contact)}</div>
                <div class="sys-row-sub">${escapeHtml(missed[0].time)} \xB7 ${escapeHtml(missed[0].via)}</div>
              </div>
              <button type="button" class="btn btn-primary" data-call-contact="${escapeHtml(missed[0].contact)}" style="padding:4px 10px;font-size:11.5px;">Richiama</button>
            </div>` : ""}
      <div class="sys-row-list">
        ${desktopStore.commsThreads.map((th) => {
        const last = th.messages[th.messages.length - 1];
        return `
            <div class="comms-thread-item">
              <div class="comms-head-row">
                <div class="sys-row-main">
                  <span class="comms-avatar" style="background:${escapeHtml(th.color)};">${escapeHtml(th.avatar)}</span>
                  <div>
                    <div class="sys-row-title">${escapeHtml(th.contact)} ${th.unread ? `<span style="color:#38bdf8;font-size:11px;">(${th.unread})</span>` : ""}</div>
                    <div class="sys-row-sub">${escapeHtml(th.channel)} \xB7 ${escapeHtml(th.time)}</div>
                  </div>
                </div>
                <button type="button" class="btn" data-open-thread="${escapeHtml(th.id)}" style="padding:3px 8px;font-size:11px;">Apri</button>
              </div>
              <div style="font-size:12px;color:var(--text-secondary);line-height:1.38;">${escapeHtml(last?.text || "")}</div>
              <div class="comms-reply-row">
                <input type="text" class="cal-quick-input" data-reply-input="${escapeHtml(th.id)}" placeholder="Rispondi a ${escapeHtml(th.contact)}\u2026" />
                <button type="button" class="btn btn-primary" data-reply-send="${escapeHtml(th.id)}" style="padding:5px 10px;font-size:11.5px;">Invia</button>
              </div>
            </div>`;
      }).join("")}
      </div>
    `;
      commsPopoverEl.querySelector("#comms-open-stage").onclick = () => {
        closeCommsPopover();
        openStageApp("app-comms");
      };
      commsPopoverEl.querySelectorAll("[data-call-contact]").forEach((b) => {
        b.onclick = () => {
          desktopStore.callLogs.forEach((c) => {
            if (c.kind === "missed") c.kind = "incoming";
          });
          updateCommsBadge();
          closeCommsPopover();
          startVideoCall(`Chiamata con ${b.dataset.callContact}`, [b.dataset.callContact]);
        };
      });
      commsPopoverEl.querySelectorAll("[data-open-thread]").forEach((b) => {
        b.onclick = () => {
          desktopStore.activeCommsThreadId = b.dataset.openThread;
          const th = desktopStore.commsThreads.find((t) => t.id === b.dataset.openThread);
          if (th) th.unread = 0;
          updateCommsBadge();
          closeCommsPopover();
          openStageApp("app-comms");
        };
      });
      commsPopoverEl.querySelectorAll("[data-reply-send]").forEach((b) => {
        const tid = b.dataset.replySend;
        const inp = commsPopoverEl.querySelector(`[data-reply-input="${tid}"]`);
        const sendNow = () => {
          const val = inp?.value?.trim();
          if (!val) return;
          const th = desktopStore.commsThreads.find((t) => t.id === tid);
          sendCommsReply(desktopStore, tid, val);
          updateCommsBadge();
          renderCommsPopover();
          rerenderStage();
          showToast(`Messaggio inviato a ${th?.contact || "contatto"}`);
        };
        b.onclick = sendNow;
        inp?.addEventListener("keydown", (ev) => {
          if (ev.key === "Enter") {
            ev.preventDefault();
            sendNow();
          }
        });
      });
    }
    function handleDropFileToUsb(fileId) {
      const res = copyFileToVolume(desktopStore, fileId);
      if (!res.ok) {
        showToast(res.error);
        return;
      }
      renderUsbPill();
      rerenderStage();
      if (res.alreadyOnUsb) {
        showToast(`${res.file.name} \xE8 gi\xE0 sulla chiavetta`);
      } else {
        showToast(
          `${res.file.name} copiato su ${res.volume.label}`,
          res.undo ? () => {
            res.undo();
            renderUsbPill();
            rerenderStage();
          } : null
        );
      }
    }
    function renderUsbPill() {
      if (!usbPillEl) return;
      const vol = desktopStore.volumes[0];
      if (!vol || !vol.mounted) {
        usbPillEl.hidden = true;
        return;
      }
      const usbCount = desktopStore.files.filter((f) => f.volumeId === vol.id).length;
      usbPillEl.hidden = false;
      usbPillEl.innerHTML = `
      <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
      <div>
        <div class="usb-meta-title">${escapeHtml(vol.label)}</div>
        <div class="usb-meta-sub">${formatBytes(vol.freeBytes)} liberi \xB7 ${usbCount} file</div>
      </div>
      <button type="button" class="usb-eject-btn" id="usb-pill-eject" title="Espelli in sicurezza">${DESKTOP_ICONS.eject}</button>
    `;
      usbPillEl.onclick = (e) => {
        if (e.target.closest("#usb-pill-eject")) return;
        desktopStore.filesFilter = "recent";
        desktopStore.filesSplitUsb = true;
        openStageApp("app-files");
      };
      const ej = usbPillEl.querySelector("#usb-pill-eject");
      if (ej) {
        ej.onclick = (e) => {
          e.stopPropagation();
          ejectVolume(desktopStore, vol.id);
          renderUsbPill();
          rerenderStage();
          showToast(`${vol.label} rimossa in sicurezza`, () => {
            mountVolume(desktopStore, vol.id);
            renderUsbPill();
            rerenderStage();
          });
        };
      }
    }
    if (usbPillEl) {
      usbPillEl.addEventListener("dragover", (e) => {
        e.preventDefault();
        usbPillEl.classList.add("drag-over");
      });
      usbPillEl.addEventListener("dragleave", () => usbPillEl.classList.remove("drag-over"));
      usbPillEl.addEventListener("drop", (e) => {
        e.preventDefault();
        usbPillEl.classList.remove("drag-over");
        const fid = e.dataTransfer?.getData("text/minos-file-id") || e.dataTransfer?.getData("text/plain");
        if (fid) handleDropFileToUsb(fid);
      });
    }
    function launchAppById(appId, opts = {}) {
      if (appId === "settings") {
        openSettings("appearance");
        return;
      }
      if (opts.fileId) {
        desktopStore.activeFileId = opts.fileId;
      }
      if (appId === "youtube") {
        desktopStore.media.playing = true;
        desktopStore.media.pipActive = false;
        renderPipWindow();
      }
      openStageApp(`app-${appId}`);
    }
    function executeLauncherSelection(item) {
      if (!item) return false;
      hideLauncher();
      if (omniInputEl) {
        omniInputEl.value = "";
        omniInputEl.dispatchEvent(new Event("input"));
      }
      if (item.type === "app") {
        launchAppById(item.appId);
        return true;
      }
      if (item.type === "file") {
        desktopStore.activeFileId = item.fileId;
        launchAppById(item.appId, { fileId: item.fileId });
        return true;
      }
      if (item.type === "media") {
        desktopStore.media.activeVideoId = item.videoId;
        desktopStore.media.customYoutubeUrl = null;
        desktopStore.media.playing = true;
        desktopStore.media.pipActive = false;
        renderPipWindow();
        openStageApp("app-youtube");
        return true;
      }
      if (item.type === "youtube-url") {
        desktopStore.media.customYoutubeUrl = item.url;
        desktopStore.media.customTitle = item.url;
        desktopStore.media.playing = true;
        desktopStore.media.pipActive = false;
        renderPipWindow();
        openStageApp("app-youtube");
        return true;
      }
      if (item.type === "url") {
        desktopStore.browser.url = item.url;
        desktopStore.browser.title = item.url.replace(/^https?:\/\//, "");
        openStageApp("app-browser");
        return true;
      }
      return false;
    }
    function renderLauncher(rawQuery, forceOpen = false) {
      if (!launcherPopupEl) return;
      const q = String(rawQuery || "").trim();
      if (!q && !forceOpen) {
        hideLauncher();
        return;
      }
      launcherItems = searchLauncherItems(q, desktopStore);
      if (!forceOpen && launcherItems.length <= 1 && launcherItems[0]?.type === "ai") {
        hideLauncher();
        return;
      }
      launcherSelectedIdx = Math.min(launcherSelectedIdx, Math.max(0, launcherItems.length - 1));
      launcherVisible = true;
      launcherPopupEl.innerHTML = launcherItems.map(
        (it, idx) => `
        <button type="button" class="launcher-row ${idx === launcherSelectedIdx ? "is-selected" : ""}" data-lidx="${idx}">
          <div class="launcher-row-left">
            <span class="launcher-icon">${DESKTOP_ICONS[it.icon] || DESKTOP_ICONS.sparkles}</span>
            <div style="min-width:0;">
              <div class="launcher-title">${escapeHtml(it.title)}</div>
              <div class="launcher-sub">${escapeHtml(it.subtitle)}</div>
            </div>
          </div>
          <div class="launcher-right">
            <span class="source-tag">${escapeHtml(it.badge)}</span>
            <span class="launcher-hint">${escapeHtml(it.enterHint)}</span>
          </div>
        </button>`
      ).join("");
      launcherPopupEl.classList.add("open");
      launcherPopupEl.querySelectorAll("[data-lidx]").forEach((btn) => {
        btn.onclick = () => {
          const chosen = launcherItems[Number(btn.dataset.lidx)];
          if (chosen?.type === "ai") {
            const prompt = chosen.prompt;
            hideLauncher();
            host.submitAiPrompt(prompt);
          } else {
            executeLauncherSelection(chosen);
          }
        };
      });
    }
    function hideLauncher() {
      launcherVisible = false;
      launcherSelectedIdx = 0;
      launcherPopupEl?.classList.remove("open");
    }
    if (omniInputEl) {
      omniInputEl.addEventListener("input", () => {
        launcherSelectedIdx = 0;
        renderLauncher(omniInputEl.value, false);
      });
      omniInputEl.addEventListener("keydown", (e) => {
        if (!launcherVisible || !launcherItems.length) return;
        if (e.key === "ArrowDown") {
          e.preventDefault();
          launcherSelectedIdx = (launcherSelectedIdx + 1) % launcherItems.length;
          renderLauncher(omniInputEl.value, true);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          launcherSelectedIdx = (launcherSelectedIdx - 1 + launcherItems.length) % launcherItems.length;
          renderLauncher(omniInputEl.value, true);
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          hideLauncher();
        } else if (e.key === "Enter") {
          const chosen = launcherItems[launcherSelectedIdx];
          if (chosen && chosen.type !== "ai") {
            e.preventDefault();
            e.stopPropagation();
            executeLauncherSelection(chosen);
          } else {
            hideLauncher();
          }
        }
      });
    }
    function currentMediaVideo() {
      return MEDIA_CATALOG.find((m) => m.id === desktopStore.media.activeVideoId) || MEDIA_CATALOG[0];
    }
    function drawProceduralVideoFrame(canvas, nowMs) {
      if (!canvas) return;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const w = canvas.width;
      const h = canvas.height;
      const vid = currentMediaVideo();
      const t = desktopStore.media.playing ? nowMs * 12e-4 : desktopStore.media.progressSec * 0.05;
      const grad = ctx.createLinearGradient(0, 0, w, h);
      grad.addColorStop(0, "#070b18");
      grad.addColorStop(0.55, "#0f172a");
      grad.addColorStop(1, "#1e1b4b");
      ctx.fillStyle = grad;
      ctx.fillRect(0, 0, w, h);
      vid.palette.forEach((hex, idx) => {
        const cx = w * (0.3 + 0.22 * idx + Math.sin(t * (0.8 + idx * 0.3) + idx * 2) * 0.16);
        const cy = h * (0.48 + Math.cos(t * (0.7 + idx * 0.25) + idx) * 0.22);
        const r = Math.min(w, h) * (0.42 + idx * 0.08);
        const rg = ctx.createRadialGradient(cx, cy, 4, cx, cy, r);
        rg.addColorStop(0, `${hex}aa`);
        rg.addColorStop(0.55, `${hex}33`);
        rg.addColorStop(1, "transparent");
        ctx.fillStyle = rg;
        ctx.beginPath();
        ctx.arc(cx, cy, r, 0, Math.PI * 2);
        ctx.fill();
      });
      ctx.strokeStyle = "rgba(255,255,255,0.22)";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      for (let x = 0; x <= w; x += 8) {
        const y = h * 0.56 + Math.sin(x * 0.018 + t * 2.4) * (h * 0.07) + Math.cos(x * 0.032 - t * 1.7) * (h * 0.04);
        if (x === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    function ensureMediaLoop() {
      if (mediaAnimFrame) return;
      let lastSecTick = performance.now();
      const tick = (now) => {
        const stageCanvas = document.getElementById("stage-media-canvas");
        const pipCanvas = document.getElementById("pip-media-canvas");
        if (!stageCanvas && (!desktopStore.media.pipActive || !pipCanvas)) {
          mediaAnimFrame = null;
          return;
        }
        if (desktopStore.media.playing && now - lastSecTick >= 1e3) {
          const vid = currentMediaVideo();
          desktopStore.media.progressSec = (desktopStore.media.progressSec + 1) % vid.durationSec;
          lastSecTick = now;
          const timeEl = document.getElementById("media-time-label");
          if (timeEl) timeEl.textContent = `${fmtSec(desktopStore.media.progressSec)} / ${vid.durationLabel}`;
        }
        if (stageCanvas) drawProceduralVideoFrame(stageCanvas, now);
        if (desktopStore.media.pipActive && pipCanvas) drawProceduralVideoFrame(pipCanvas, now);
        mediaAnimFrame = requestAnimationFrame(tick);
      };
      mediaAnimFrame = requestAnimationFrame(tick);
    }
    function fmtSec(s) {
      const m = Math.floor(s / 60);
      const r = Math.floor(s % 60);
      return `${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}`;
    }
    function syncMediaPipOnViewChange() {
      const view = getCurrentDetailView();
      const inDetail = isInDetailMode();
      const onMediaStage = inDetail && (view === "app-youtube" || view === "app-call");
      if (!onMediaStage && (desktopStore.media.playing || desktopStore.activeCall)) {
        desktopStore.media.pipActive = true;
      } else if (onMediaStage) {
        desktopStore.media.pipActive = false;
      }
      renderPipWindow();
    }
    function renderPipWindow() {
      if (!pipWindowEl) return;
      if (!desktopStore.media.pipActive) {
        pipWindowEl.hidden = true;
        return;
      }
      const isCall = Boolean(desktopStore.activeCall);
      const vid = currentMediaVideo();
      const title = isCall ? desktopStore.activeCall.title : desktopStore.media.customTitle || vid.title;
      pipWindowEl.hidden = false;
      if (desktopStore.media.pipX !== null && desktopStore.media.pipY !== null) {
        pipWindowEl.style.left = `${desktopStore.media.pipX}px`;
        pipWindowEl.style.top = `${desktopStore.media.pipY}px`;
        pipWindowEl.style.right = "auto";
        pipWindowEl.style.bottom = "auto";
      }
      pipWindowEl.innerHTML = `
      <canvas class="pip-canvas" id="pip-media-canvas" width="384" height="216"></canvas>
      <div class="pip-chrome">
        <div class="pip-top-row">
          <span class="source-tag" style="background:rgba(10,16,30,0.75);color:#7dfce0;">${isCall ? "In chiamata" : "Picture-in-Picture"}</span>
          <div style="display:flex;gap:5px;">
            <button type="button" class="pip-icon-btn" id="pip-expand-btn" title="Torna a schermo intero">\u2922</button>
            <button type="button" class="pip-icon-btn" id="pip-close-btn" title="Chiudi">\xD7</button>
          </div>
        </div>
        <div class="pip-bottom-row">
          <div class="pip-title">${escapeHtml(title)}</div>
          ${isCall ? '<button type="button" class="pip-icon-btn" id="pip-endcall-btn" style="background:rgba(244,63,94,0.8);">Chiudi call</button>' : `<button type="button" class="pip-icon-btn" id="pip-play-btn">${desktopStore.media.playing ? "\u275A\u275A" : "\u25B6"}</button>`}
        </div>
      </div>
    `;
      pipWindowEl.querySelector("#pip-expand-btn").onclick = (e) => {
        e.stopPropagation();
        desktopStore.media.pipActive = false;
        renderPipWindow();
        openStageApp(isCall ? "app-call" : "app-youtube");
      };
      pipWindowEl.querySelector("#pip-close-btn").onclick = (e) => {
        e.stopPropagation();
        desktopStore.media.pipActive = false;
        desktopStore.media.playing = false;
        desktopStore.activeCall = null;
        renderPipWindow();
      };
      const playBtn = pipWindowEl.querySelector("#pip-play-btn");
      if (playBtn) {
        playBtn.onclick = (e) => {
          e.stopPropagation();
          desktopStore.media.playing = !desktopStore.media.playing;
          renderPipWindow();
          ensureMediaLoop();
        };
      }
      const endCallBtn = pipWindowEl.querySelector("#pip-endcall-btn");
      if (endCallBtn) {
        endCallBtn.onclick = (e) => {
          e.stopPropagation();
          desktopStore.activeCall = null;
          desktopStore.media.pipActive = false;
          renderPipWindow();
          showToast("Chiamata terminata");
        };
      }
      ensureMediaLoop();
    }
    if (pipWindowEl) {
      const pipDrag = { active: false, sx: 0, sy: 0, ox: 0, oy: 0 };
      pipWindowEl.addEventListener("pointerdown", (e) => {
        if (e.target.closest("button")) return;
        const r = pipWindowEl.getBoundingClientRect();
        Object.assign(pipDrag, { active: true, sx: e.clientX, sy: e.clientY, ox: r.left, oy: r.top });
        pipWindowEl.setPointerCapture(e.pointerId);
      });
      pipWindowEl.addEventListener("pointermove", (e) => {
        if (!pipDrag.active) return;
        const nx = Math.max(12, Math.min(window.innerWidth - 344, pipDrag.ox + (e.clientX - pipDrag.sx)));
        const ny = Math.max(54, Math.min(window.innerHeight - 210, pipDrag.oy + (e.clientY - pipDrag.sy)));
        desktopStore.media.pipX = nx;
        desktopStore.media.pipY = ny;
        pipWindowEl.style.left = `${nx}px`;
        pipWindowEl.style.top = `${ny}px`;
        pipWindowEl.style.right = "auto";
        pipWindowEl.style.bottom = "auto";
      });
      pipWindowEl.addEventListener("pointerup", () => {
        pipDrag.active = false;
      });
    }
    function startVideoCall(title, participants = ["Davide R."]) {
      desktopStore.activeCall = {
        title,
        participants,
        muted: false,
        cameraOn: true,
        startedAtMs: Date.now()
      };
      desktopStore.media.pipActive = false;
      renderPipWindow();
      openStageApp("app-call");
    }
    function setFullStage(enabled) {
      desktopStore.fullStage = Boolean(enabled);
      document.body.classList.toggle("mode-full-stage", desktopStore.fullStage);
      if (stageExpandBtn) {
        stageExpandBtn.innerHTML = desktopStore.fullStage ? "\u2921 Riduci a fianco" : "\u2922 Tutto schermo";
      }
    }
    if (stageExpandBtn) {
      stageExpandBtn.onclick = () => setFullStage(!desktopStore.fullStage);
    }
    function renderDockedStage(viewId, mountContainer, currentRoomId) {
      const usbVol = desktopStore.volumes[0];
      const usbMounted = Boolean(usbVol?.mounted);
      if (viewId === "app-files") {
        const fFilter = desktopStore.filesFilter;
        const visibleFiles = desktopStore.files.filter((f) => {
          if (f.volumeId && !usbMounted) return false;
          if (fFilter === "room") return f.roomId === currentRoomId && !f.volumeId;
          if (fFilter === "phone") return f.location === "phone";
          if (fFilter === "usb") return Boolean(f.volumeId);
          return !f.volumeId || fFilter === "recent";
        });
        const usbFiles = desktopStore.files.filter((f) => f.volumeId === usbVol?.id);
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              ${[
          ["recent", "Recenti"],
          ["room", "Questa stanza"],
          ["phone", "Dal Telefono"],
          ...usbMounted ? [["usb", `Chiavetta (${usbFiles.length})`]] : []
        ].map(
          ([id, lbl]) => `<button type="button" class="btn ${fFilter === id ? "btn-primary" : ""}" data-ffilter="${id}">${escapeHtml(lbl)}</button>`
        ).join("")}
            </div>
            <div class="docked-toolbar-group">
              ${usbMounted ? `<button type="button" class="btn ${desktopStore.filesSplitUsb ? "btn-primary" : ""}" id="files-toggle-split">Affianca Chiavetta USB</button>
                     <button type="button" class="btn" id="files-eject-usb">\u23CF Espelli USB</button>` : `<button type="button" class="btn" id="files-mount-usb">+ Collega Chiavetta USB</button>`}
            </div>
          </div>

          <div class="files-layout ${usbMounted && desktopStore.filesSplitUsb ? "is-split-usb" : ""}">
            <div class="files-grid">
              ${visibleFiles.map((f) => {
          const appName = APP_CATALOG.find((a) => a.id === f.appId)?.name || "Apri";
          return `
                  <div class="file-item-card" draggable="true" data-file-drag="${escapeHtml(f.id)}">
                    <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                      <span class="launcher-icon" style="width:28px;height:28px;">${DESKTOP_ICONS[f.kind === "image" ? "image" : f.kind === "vector" ? "vector" : f.kind]}</span>
                      <span class="source-tag">${escapeHtml(f.deviceLabel)}</span>
                    </div>
                    <div style="font-size:13.5px;font-weight:580;word-break:break-word;">${escapeHtml(f.name)}</div>
                    <div style="font-size:11.5px;color:var(--text-secondary);line-height:1.35;">${escapeHtml(f.summary)}</div>
                    <div style="font-size:11px;color:var(--text-muted);">${formatBytes(f.sizeBytes)} \xB7 ${escapeHtml(f.modifiedLabel)}</div>
                    <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:auto;padding-top:4px;">
                      <button type="button" class="btn btn-primary" data-open-file="${escapeHtml(f.id)}" style="padding:4px 10px;font-size:11.5px;">Apri in ${escapeHtml(appName)}</button>
                      ${usbMounted && !f.volumeId ? `<button type="button" class="btn" data-copy-usb="${escapeHtml(f.id)}" style="padding:4px 9px;font-size:11.5px;">\u2192 USB</button>` : ""}
                    </div>
                  </div>`;
        }).join("")}
            </div>

            ${usbMounted && desktopStore.filesSplitUsb ? `<div class="usb-drop-pane" id="usb-split-dropzone">
                    <div style="display:flex;justify-content:space-between;align-items:center;">
                      <div>
                        <div style="font-size:13.5px;font-weight:600;">${escapeHtml(usbVol.label)}</div>
                        <div style="font-size:11.5px;color:var(--text-secondary);">${formatBytes(usbVol.freeBytes)} disponibili su ${formatBytes(usbVol.totalBytes)}</div>
                      </div>
                      <span class="app-pill-badge">${escapeHtml(usbVol.fsType)}</span>
                    </div>
                    <div style="font-size:11.5px;color:var(--text-muted);">Trascina qui un file per copiarlo sulla chiavetta.</div>
                    <div class="sys-row-list">
                      ${usbFiles.map(
          (uf) => `
                        <div class="sys-device-row">
                          <div>
                            <div class="sys-row-title">${escapeHtml(uf.name)}</div>
                            <div class="sys-row-sub">${formatBytes(uf.sizeBytes)} \xB7 ${escapeHtml(uf.modifiedLabel)}</div>
                          </div>
                          <button type="button" class="btn" data-open-file="${escapeHtml(uf.id)}" style="padding:3px 9px;font-size:11px;">Apri</button>
                        </div>`
        ).join("")}
                    </div>
                  </div>` : ""}
          </div>
        </div>
      `;
        mountContainer.querySelectorAll("[data-ffilter]").forEach((b) => {
          b.onclick = () => {
            desktopStore.filesFilter = b.dataset.ffilter;
            rerenderStage();
          };
        });
        const splitBtn = mountContainer.querySelector("#files-toggle-split");
        if (splitBtn) {
          splitBtn.onclick = () => {
            desktopStore.filesSplitUsb = !desktopStore.filesSplitUsb;
            rerenderStage();
          };
        }
        const ejBtn = mountContainer.querySelector("#files-eject-usb");
        if (ejBtn) {
          ejBtn.onclick = () => {
            ejectVolume(desktopStore, usbVol.id);
            renderUsbPill();
            rerenderStage();
            showToast(`${usbVol.label} rimossa in sicurezza`);
          };
        }
        const mntBtn = mountContainer.querySelector("#files-mount-usb");
        if (mntBtn) {
          mntBtn.onclick = () => {
            mountVolume(desktopStore);
            desktopStore.filesSplitUsb = true;
            renderUsbPill();
            rerenderStage();
            showToast("Chiavetta Kingston collegata");
          };
        }
        mountContainer.querySelectorAll("[data-open-file]").forEach((b) => {
          b.onclick = () => {
            const f = desktopStore.files.find((x) => x.id === b.dataset.openFile);
            if (f) launchAppById(f.appId, { fileId: f.id });
          };
        });
        mountContainer.querySelectorAll("[data-copy-usb]").forEach((b) => {
          b.onclick = () => handleDropFileToUsb(b.dataset.copyUsb);
        });
        mountContainer.querySelectorAll("[data-file-drag]").forEach((card) => {
          card.addEventListener("dragstart", (ev) => {
            ev.dataTransfer?.setData("text/minos-file-id", card.dataset.fileDrag);
            ev.dataTransfer?.setData("text/plain", card.dataset.fileDrag);
          });
        });
        const dz = mountContainer.querySelector("#usb-split-dropzone");
        if (dz) {
          dz.addEventListener("dragover", (ev) => {
            ev.preventDefault();
            dz.classList.add("drag-over");
          });
          dz.addEventListener("dragleave", () => dz.classList.remove("drag-over"));
          dz.addEventListener("drop", (ev) => {
            ev.preventDefault();
            dz.classList.remove("drag-over");
            const fid = ev.dataTransfer?.getData("text/minos-file-id") || ev.dataTransfer?.getData("text/plain");
            if (fid) handleDropFileToUsb(fid);
          });
        }
        return;
      }
      if (viewId === "app-wordcraft") {
        const file = desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === "wordcraft") || desktopStore.files.find((f) => f.appId === "wordcraft");
        const d = file.docData;
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">WordCraft \xB7 Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)}</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="wc-add-row">+ Riga tabella</button>
              ${usbMounted ? `<button type="button" class="btn" id="wc-save-usb">Copia su USB</button>` : ""}
              <button type="button" class="btn btn-primary" id="wc-save">Salva</button>
            </div>
          </div>
          <div class="wordcraft-page" contenteditable="true" id="wc-editor" spellcheck="false">
            <h3>${escapeHtml(d.heading)}</h3>
            <div class="wordcraft-lead">${escapeHtml(d.lead)}</div>
            ${d.paragraphs.map((p) => `<p>${escapeHtml(p)}</p>`).join("")}
            <table class="wordcraft-table">
              <thead><tr>${d.table[0].map((h) => `<th>${escapeHtml(h)}</th>`).join("")}</tr></thead>
              <tbody>
                ${d.table.slice(1).map((row) => `<tr>${row.map((cell) => `<td>${escapeHtml(cell)}</td>`).join("")}</tr>`).join("")}
              </tbody>
            </table>
          </div>
          <div style="font-size:11.5px;color:var(--text-muted);">Puoi scrivere direttamente nel foglio oppure chiedere a MinOS qui sotto (es. \u201Caggiungi una riga alla tabella\u201D).</div>
        </div>
      `;
        mountContainer.querySelector("#wc-add-row").onclick = () => {
          d.table.push(["Nuova voce", "\u2014", "Inclusa"]);
          rerenderStage();
        };
        const usbBtn = mountContainer.querySelector("#wc-save-usb");
        if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
        mountContainer.querySelector("#wc-save").onclick = () => {
          const h3 = mountContainer.querySelector("#wc-editor h3");
          if (h3) d.heading = h3.textContent.trim() || d.heading;
          file.modifiedLabel = "Adesso \xB7 Salvato";
          showToast(`${file.name} salvato`);
        };
        return;
      }
      if (viewId === "app-pdfcraft") {
        const file = desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === "pdfcraft") || desktopStore.files.find((f) => f.appId === "pdfcraft");
        const pd = file.pdfData;
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">PdfCraft \xB7 Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)} \xB7 ${pd.pages} pag.</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn ${pd.highlight ? "btn-primary" : ""}" id="pc-hl">Evidenzia</button>
              <button type="button" class="btn ${pd.compressed ? "btn-primary" : ""}" id="pc-comp">Comprimi</button>
              <button type="button" class="btn ${pd.signed ? "btn-primary" : ""}" id="pc-sign">Firma</button>
              ${usbMounted ? `<button type="button" class="btn" id="pc-usb">\u2192 Chiavetta USB</button>` : ""}
            </div>
          </div>
          <div class="pdf-page" draggable="true" id="pc-draggable-pdf" style="max-width:560px;margin:0 auto;width:100%;cursor:grab;">
            <div class="pdf-page-head"><span>${escapeHtml(file.name)}</span><span>${pd.compressed ? "Ottimizzato (\u221274%)" : formatBytes(file.sizeBytes)}</span></div>
            <div style="font-size:16px;font-weight:700;margin:4px 0;">Riepilogo documento</div>
            ${pd.rows.map(
          (r) => `<div class="pdf-row ${pd.highlight && r.highlight ? "highlighted" : ""}"><span>${escapeHtml(r.label)}</span><strong>${escapeHtml(r.val)}</strong></div>`
        ).join("")}
            <div class="pdf-row total"><span>Totale</span><span>${escapeHtml(pd.total)}</span></div>
            ${pd.signed ? '<div class="pdf-signature">Carlo A. Venditti \u2014 Firmato digitalmente</div>' : ""}
          </div>
          <div style="font-size:11.5px;color:var(--text-muted);text-align:center;">Suggerimento: puoi trascinare il foglio direttamente sulla Chiavetta Kingston in basso a sinistra.</div>
        </div>
      `;
        mountContainer.querySelector("#pc-hl").onclick = () => {
          pd.highlight = !pd.highlight;
          rerenderStage();
        };
        mountContainer.querySelector("#pc-comp").onclick = () => {
          pd.compressed = !pd.compressed;
          rerenderStage();
        };
        mountContainer.querySelector("#pc-sign").onclick = () => {
          pd.signed = !pd.signed;
          rerenderStage();
        };
        const usbBtn = mountContainer.querySelector("#pc-usb");
        if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
        mountContainer.querySelector("#pc-draggable-pdf").addEventListener("dragstart", (ev) => {
          ev.dataTransfer?.setData("text/minos-file-id", file.id);
          ev.dataTransfer?.setData("text/plain", file.id);
        });
        return;
      }
      if (viewId === "app-photocraft") {
        const file = desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === "photocraft") || desktopStore.files.find((f) => f.appId === "photocraft");
        const ph = file.photoData;
        const filterCss = `brightness(${100 + ph.exposure}%) contrast(${100 + ph.contrast}%) saturate(${100 + ph.saturation}%) sepia(${Math.max(0, ph.warmth)}%)`;
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">PhotoCraft \xB7 Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)} \xB7 Preset: ${escapeHtml(ph.preset)}</span>
            </div>
            <div class="docked-toolbar-group">
              ${usbMounted ? `<button type="button" class="btn" id="ph-usb">Esporta su USB</button>` : ""}
              <button type="button" class="btn btn-primary" id="ph-save">Esporta PNG</button>
            </div>
          </div>
          <div class="photocraft-stage">
            <div class="photocraft-preview" id="ph-preview" style="filter:${filterCss};">
              <div style="background:rgba(8,12,24,0.68);backdrop-filter:blur(10px);padding:10px 14px;border-radius:12px;color:#f8fafc;">
                <div style="font-size:13px;font-weight:600;">${escapeHtml(file.name)}</div>
                <div style="font-size:11px;opacity:0.8;">Sincronizzata da ${escapeHtml(file.deviceLabel)} \xB7 3840\xD72160 RAW</div>
              </div>
            </div>
            <div style="display:flex;flex-direction:column;gap:11px;">
              <div>
                <div class="sys-pop-label"><span>Esposizione</span><span>${ph.exposure > 0 ? `+${ph.exposure}` : ph.exposure}</span></div>
                <input type="range" min="-35" max="40" value="${ph.exposure}" class="sys-slider" data-ph="exposure" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Contrasto</span><span>${ph.contrast}</span></div>
                <input type="range" min="-30" max="45" value="${ph.contrast}" class="sys-slider" data-ph="contrast" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Calore</span><span>${ph.warmth}</span></div>
                <input type="range" min="0" max="55" value="${ph.warmth}" class="sys-slider" data-ph="warmth" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Saturazione</span><span>${ph.saturation}</span></div>
                <input type="range" min="-100" max="50" value="${ph.saturation}" class="sys-slider" data-ph="saturation" />
              </div>
            </div>
          </div>
        </div>
      `;
        mountContainer.querySelectorAll("[data-ph]").forEach((sl) => {
          sl.oninput = () => {
            ph[sl.dataset.ph] = Number(sl.value);
            ph.preset = "Personalizzato";
            rerenderStage();
          };
        });
        const usbBtn = mountContainer.querySelector("#ph-usb");
        if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
        mountContainer.querySelector("#ph-save").onclick = () => showToast(`${file.name} esportata`);
        return;
      }
      if (viewId === "app-vectorcraft") {
        const file = desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === "vectorcraft") || desktopStore.files.find((f) => f.appId === "vectorcraft");
        const vd = file.vectorData;
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">VectorCraft \xB7 Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)}</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="vc-add-node">+ Nodo</button>
              <button type="button" class="btn" id="vc-cycle-col">Cambia colore</button>
              ${usbMounted ? `<button type="button" class="btn" id="vc-usb">\u2192 USB</button>` : ""}
            </div>
          </div>
          <svg viewBox="0 0 640 240" style="width:100%;height:240px;background:rgba(6,10,20,0.7);border-radius:14px;border:1px solid var(--border-subtle);">
            ${vd.nodes.map((label, i) => {
          const step = 560 / Math.max(1, vd.nodes.length);
          const x = 40 + i * step;
          const nx = 40 + (i + 1) * step;
          return `
                  ${i < vd.nodes.length - 1 ? `<line x1="${x + 128}" y1="120" x2="${nx}" y2="120" stroke="${vd.secondary}" stroke-width="${vd.strokeWidth}" stroke-dasharray="5 4"/>` : ""}
                  <rect x="${x}" y="86" width="128" height="68" rx="14" fill="rgba(255,255,255,0.05)" stroke="${i === 0 ? vd.accent : vd.secondary}" stroke-width="${vd.strokeWidth}"/>
                  <text x="${x + 64}" y="124" text-anchor="middle" fill="#f1f5f9" font-size="11.5" font-weight="550">${escapeHtml(label)}</text>
                `;
        }).join("")}
          </svg>
        </div>
      `;
        mountContainer.querySelector("#vc-add-node").onclick = () => {
          vd.nodes.push(`Step ${vd.nodes.length + 1}`);
          rerenderStage();
        };
        mountContainer.querySelector("#vc-cycle-col").onclick = () => {
          vd.accent = vd.accent === "#2ef2b8" ? "#fbbf24" : "#2ef2b8";
          rerenderStage();
        };
        const usbBtn = mountContainer.querySelector("#vc-usb");
        if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
        return;
      }
      if (viewId === "app-youtube") {
        const vid = currentMediaVideo();
        const ytId = extractYoutubeEmbedId(desktopStore.media.customYoutubeUrl);
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">YouTube &amp; Media \xB7 60fps</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">Passa automaticamente in Picture-in-Picture se cambi bolla</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="yt-to-pip">Mini player in angolo (PiP)</button>
            </div>
          </div>

          <div class="media-player-viewport">
            ${ytId ? `<iframe src="https://www.youtube-nocookie.com/embed/${escapeHtml(ytId)}?autoplay=1" style="width:100%;height:100%;border:0;" allow="autoplay; encrypted-media; picture-in-picture" allowfullscreen title="YouTube Player"></iframe>` : `<canvas class="media-player-canvas" id="stage-media-canvas" width="768" height="432"></canvas>
                   <div class="media-overlay-bar">
                     <button type="button" class="btn btn-primary" id="yt-play-toggle" style="padding:5px 12px;">${desktopStore.media.playing ? "\u275A\u275A Pausa" : "\u25B6 Riproduci"}</button>
                     <div style="flex:1;min-width:0;">
                       <div style="font-size:13px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${escapeHtml(vid.title)}</div>
                       <div style="font-size:11px;opacity:0.78;">${escapeHtml(vid.channel)} \xB7 ${escapeHtml(vid.views)}</div>
                     </div>
                     <span id="media-time-label" style="font-size:11.5px;font-family:var(--font-mono);">${fmtSec(desktopStore.media.progressSec)} / ${escapeHtml(vid.durationLabel)}</span>
                   </div>`}
          </div>

          <div style="display:flex;gap:6px;align-items:center;">
            <input type="text" class="cal-quick-input" id="yt-url-input" placeholder="Cerca un video o incolla un link YouTube\u2026" />
            <button type="button" class="btn" id="yt-url-go">Guarda</button>
          </div>

          <div class="files-grid">
            ${MEDIA_CATALOG.map(
          (m) => `
              <button type="button" class="settings-card-opt ${m.id === vid.id && !ytId ? "active" : ""}" data-pick-vid="${escapeHtml(m.id)}">
                <div class="settings-opt-title">${escapeHtml(m.title)}</div>
                <div class="settings-opt-sub">${escapeHtml(m.channel)} \xB7 ${escapeHtml(m.durationLabel)}</div>
              </button>`
        ).join("")}
          </div>
        </div>
      `;
        const playToggle = mountContainer.querySelector("#yt-play-toggle");
        if (playToggle) {
          playToggle.onclick = () => {
            desktopStore.media.playing = !desktopStore.media.playing;
            rerenderStage();
          };
        }
        mountContainer.querySelector("#yt-to-pip").onclick = () => {
          desktopStore.media.playing = true;
          desktopStore.media.pipActive = true;
          host.exitDetailToHub();
          renderPipWindow();
        };
        mountContainer.querySelectorAll("[data-pick-vid]").forEach((b) => {
          b.onclick = () => {
            desktopStore.media.activeVideoId = b.dataset.pickVid;
            desktopStore.media.customYoutubeUrl = null;
            desktopStore.media.progressSec = 0;
            desktopStore.media.playing = true;
            rerenderStage();
          };
        });
        const goYt = () => {
          const raw = mountContainer.querySelector("#yt-url-input")?.value?.trim();
          if (!raw) return;
          if (extractYoutubeEmbedId(raw)) {
            desktopStore.media.customYoutubeUrl = raw;
            desktopStore.media.customTitle = raw;
          } else {
            const found = MEDIA_CATALOG.find((m) => m.title.toLowerCase().includes(raw.toLowerCase()));
            if (found) {
              desktopStore.media.activeVideoId = found.id;
              desktopStore.media.customYoutubeUrl = null;
            } else {
              MEDIA_CATALOG[0].title = raw;
              desktopStore.media.activeVideoId = MEDIA_CATALOG[0].id;
              desktopStore.media.customYoutubeUrl = null;
            }
          }
          desktopStore.media.playing = true;
          rerenderStage();
        };
        mountContainer.querySelector("#yt-url-go").onclick = goYt;
        mountContainer.querySelector("#yt-url-input").addEventListener("keydown", (ev) => {
          if (ev.key === "Enter") goYt();
        });
        ensureMediaLoop();
        return;
      }
      if (viewId === "app-browser") {
        const br = desktopStore.browser;
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div style="display:flex;gap:7px;flex:1;min-width:220px;">
              <input type="text" class="cal-quick-input" id="br-url-bar" value="${escapeHtml(br.url)}" />
              <button type="button" class="btn btn-primary" id="br-go">Vai</button>
            </div>
            <div class="docked-toolbar-group">
              ${br.history.map(
          (h) => `<button type="button" class="btn" data-bm="${escapeHtml(h.url)}" style="font-size:11px;padding:4px 9px;">${escapeHtml(h.title.split("\u2014")[0].trim())}</button>`
        ).join("")}
            </div>
          </div>
          <div style="border-radius:14px;padding:22px;background:rgba(255,255,255,0.035);border:1px solid var(--border-subtle);min-height:290px;">
            <div class="source-tag" style="display:inline-block;margin-bottom:10px;">Superficie Web isolata \xB7 ${escapeHtml(br.url)}</div>
            <h3 style="font-size:19px;font-weight:650;margin-bottom:8px;">${escapeHtml(br.title)}</h3>
            <p style="font-size:13.5px;color:var(--text-secondary);line-height:1.6;max-width:62ch;">
              In sessione Wayland (<code>labwc</code>), questa scheda ospita la finestra WebApp / Chromium con accelerazione hardware completa, login persistente per stanza e isolamento dei cookie.
            </p>
          </div>
        </div>
      `;
        const navTo = (u) => {
          const clean = /^https?:\/\//i.test(u) ? u : `https://${u}`;
          br.url = clean;
          br.title = clean.replace(/^https?:\/\//, "");
          rerenderStage();
        };
        mountContainer.querySelector("#br-go").onclick = () => navTo(mountContainer.querySelector("#br-url-bar").value);
        mountContainer.querySelectorAll("[data-bm]").forEach((b) => {
          b.onclick = () => navTo(b.dataset.bm);
        });
        return;
      }
      if (viewId === "app-calendar") {
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">Calendario &amp; Agenda</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">Settimana del 20 Dicembre 2026</span>
            </div>
          </div>
          <div class="sys-row-list">
            ${desktopStore.calendarEvents.map(
          (ev) => `
              <div class="cal-ev-item" style="--ev-col:${escapeHtml(ev.color)};flex-direction:row;align-items:center;justify-content:space-between;padding:12px 14px;">
                <div>
                  <div class="cal-ev-time" style="gap:10px;justify-content:flex-start;">
                    <strong>${escapeHtml(ev.date === "2026-12-20" ? "Oggi" : "Domani")} \xB7 ${escapeHtml(ev.time)}\u2013${escapeHtml(ev.endTime)}</strong>
                    <span>${escapeHtml(ev.location)}</span>
                  </div>
                  <div class="cal-ev-title" style="font-size:14px;margin-top:3px;">${escapeHtml(ev.title)}</div>
                </div>
                ${ev.canJoinCall ? `<button type="button" class="btn btn-primary" data-stage-call="${escapeHtml(ev.id)}">Entra nella call</button>` : ""}
              </div>`
        ).join("")}
          </div>
        </div>
      `;
        mountContainer.querySelectorAll("[data-stage-call]").forEach((b) => {
          b.onclick = () => {
            const ev = desktopStore.calendarEvents.find((x) => x.id === b.dataset.stageCall);
            startVideoCall(ev?.title || "Videochiamata", ev?.participants || ["Davide R."]);
          };
        });
        return;
      }
      if (viewId === "app-comms") {
        const activeTh = desktopStore.commsThreads.find((t) => t.id === desktopStore.activeCommsThreadId) || desktopStore.commsThreads[0];
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="files-layout is-split-usb" style="grid-template-columns:230px 1fr;">
            <div class="sys-row-list">
              ${desktopStore.commsThreads.map(
          (th) => `
                <button type="button" class="sys-toggle-row ${th.id === activeTh.id ? "is-on" : ""}" data-sel-th="${escapeHtml(th.id)}">
                  <div class="sys-row-main">
                    <span class="comms-avatar" style="background:${escapeHtml(th.color)};">${escapeHtml(th.avatar)}</span>
                    <div>
                      <div class="sys-row-title">${escapeHtml(th.contact)}</div>
                      <div class="sys-row-sub">${escapeHtml(th.channel)}</div>
                    </div>
                  </div>
                </button>`
        ).join("")}
            </div>
            <div style="display:flex;flex-direction:column;gap:10px;">
              <div class="docked-toolbar" style="padding-bottom:8px;">
                <div>
                  <div style="font-size:15px;font-weight:600;">${escapeHtml(activeTh.contact)}</div>
                  <div style="font-size:11.5px;color:var(--text-secondary);">${escapeHtml(activeTh.channel)} \xB7 ${escapeHtml(activeTh.phone)}</div>
                </div>
                <button type="button" class="btn btn-primary" id="comms-start-call">Avvia chiamata</button>
              </div>
              <div style="display:flex;flex-direction:column;gap:8px;min-height:190px;">
                ${activeTh.messages.map(
          (m) => `
                  <div style="align-self:${m.from === "me" ? "flex-end" : "flex-start"};max-width:78%;padding:9px 12px;border-radius:13px;background:${m.from === "me" ? "rgba(46,242,184,0.18)" : "rgba(255,255,255,0.06)"};font-size:13px;">
                    <div>${escapeHtml(m.text)}</div>
                    <div style="font-size:10px;opacity:0.6;margin-top:3px;text-align:right;">${escapeHtml(m.time)}</div>
                  </div>`
        ).join("")}
              </div>
              <form style="display:flex;gap:7px;" id="comms-stage-form">
                <input type="text" class="cal-quick-input" id="comms-stage-input" placeholder="Scrivi un messaggio a ${escapeHtml(activeTh.contact)}\u2026" />
                <button type="submit" class="btn btn-primary">Invia</button>
              </form>
            </div>
          </div>
        </div>
      `;
        mountContainer.querySelectorAll("[data-sel-th]").forEach((b) => {
          b.onclick = () => {
            desktopStore.activeCommsThreadId = b.dataset.selTh;
            const th = desktopStore.commsThreads.find((t) => t.id === b.dataset.selTh);
            if (th) th.unread = 0;
            updateCommsBadge();
            rerenderStage();
          };
        });
        mountContainer.querySelector("#comms-start-call").onclick = () => startVideoCall(`Chiamata con ${activeTh.contact}`, [activeTh.contact]);
        mountContainer.querySelector("#comms-stage-form").onsubmit = (e) => {
          e.preventDefault();
          const inp = mountContainer.querySelector("#comms-stage-input");
          if (!inp.value.trim()) return;
          sendCommsReply(desktopStore, activeTh.id, inp.value);
          updateCommsBadge();
          rerenderStage();
        };
        return;
      }
      if (viewId === "app-call") {
        const call = desktopStore.activeCall || { title: "Videochiamata", participants: ["Davide R."], muted: false, cameraOn: true };
        mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="media-player-viewport" style="display:flex;flex-direction:column;align-items:center;justify-content:center;gap:12px;">
            <canvas class="media-player-canvas" id="stage-media-canvas" width="768" height="432" style="position:absolute;inset:0;opacity:0.55;"></canvas>
            <div style="position:relative;z-index:2;display:flex;gap:16px;flex-wrap:wrap;justify-content:center;">
              ${call.participants.map(
          (p) => `
                <div style="padding:20px 28px;border-radius:18px;background:rgba(10,16,30,0.75);border:1px solid rgba(46,242,184,0.35);text-align:center;">
                  <div class="comms-avatar" style="width:44px;height:44px;font-size:15px;background:#2ef2b8;margin:0 auto 8px;">${escapeHtml(p.slice(0, 2).toUpperCase())}</div>
                  <div style="font-size:14px;font-weight:600;color:#fff;">${escapeHtml(p)}</div>
                  <div style="font-size:11px;color:#7dfce0;">Audio HD connesso</div>
                </div>`
        ).join("")}
            </div>
            <div style="position:relative;z-index:2;display:flex;gap:9px;margin-top:8px;">
              <button type="button" class="btn" id="call-mute-btn">${call.muted ? "Riattiva microfono" : "Muta microfono"}</button>
              <button type="button" class="btn" id="call-pip-btn">Continua in angolo (PiP)</button>
              <button type="button" class="btn btn-pop" id="call-end-btn">Termina chiamata</button>
            </div>
          </div>
        </div>
      `;
        mountContainer.querySelector("#call-mute-btn").onclick = () => {
          call.muted = !call.muted;
          rerenderStage();
        };
        mountContainer.querySelector("#call-pip-btn").onclick = () => {
          desktopStore.media.pipActive = true;
          host.exitDetailToHub();
          renderPipWindow();
        };
        mountContainer.querySelector("#call-end-btn").onclick = () => {
          desktopStore.activeCall = null;
          desktopStore.media.pipActive = false;
          renderPipWindow();
          host.exitDetailToHub();
          showToast("Chiamata conclusa");
        };
        ensureMediaLoop();
      }
    }
    const clockEl = document.getElementById("clock");
    if (clockEl) {
      clockEl.onclick = (e) => {
        e.stopPropagation();
        toggleCalendarDrawer();
      };
    }
    const commsBtn = document.getElementById("comms-top-btn");
    if (commsBtn) {
      commsBtn.onclick = (e) => {
        e.stopPropagation();
        toggleCommsPopover();
      };
    }
    document.addEventListener("click", (e) => {
      if (ctxMenuEl && !ctxMenuEl.contains(e.target)) closeContextMenu();
      if (calendarDrawerEl && !calendarDrawerEl.contains(e.target) && !clockEl?.contains(e.target)) {
        closeCalendarDrawer();
      }
      if (commsPopoverEl && !commsPopoverEl.contains(e.target) && !commsBtn?.contains(e.target)) {
        closeCommsPopover();
      }
      if (launcherPopupEl && !launcherPopupEl.contains(e.target) && !omniInputEl?.contains(e.target)) {
        hideLauncher();
      }
    });
    window.addEventListener("keydown", (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key === ",") {
        e.preventDefault();
        openSettings("appearance");
      }
    });
    renderUsbPill();
    updateCommsBadge();
    return {
      openSettings,
      closeSettings,
      closeAllDesktopOverlays: () => {
        closeContextMenu();
        closeCalendarDrawer();
        closeCommsPopover();
        hideLauncher();
      },
      openLauncherDefault: () => renderLauncher(omniInputEl?.value || "", true),
      launchAppById,
      renderDockedStage,
      renderUsbPill,
      handleDropFileToUsb,
      syncMediaPipOnViewChange,
      setFullStage,
      tryCoEditOpenCraftApp: (prompt) => {
        const view = getCurrentDetailView();
        if (!isInDetailMode() || !["app-wordcraft", "app-pdfcraft", "app-photocraft", "app-vectorcraft"].includes(view)) {
          return null;
        }
        const targetApp = view.replace("app-", "");
        const file = desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === targetApp) || desktopStore.files.find((f) => f.appId === targetApp);
        if (!file) return null;
        const msg = applyCraftAiEdit(desktopStore, file.id, prompt);
        if (msg) rerenderStage();
        return msg;
      }
    };
  }

  // minos/apps/agentshell/src/app.js
  var ICONS = {
    briefcase: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="7" width="18" height="13" rx="2.5"/><path d="M8 7V5.5A2.5 2.5 0 0 1 10.5 3h3A2.5 2.5 0 0 1 16 5.5V7"/><line x1="3" y1="12.5" x2="21" y2="12.5"/></svg>`,
    search: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.8"/><line x1="16.2" y1="16.2" x2="20.5" y2="20.5"/></svg>`,
    bulb: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18h6M10 21h4M12 3a6 6 0 0 0-3.6 10.8c.9.7 1.4 1.6 1.6 2.7h4c.2-1.1.7-2 1.6-2.7A6 6 0 0 0 12 3Z"/></svg>`,
    mail: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="m3.8 6.5 8.2 6.2 8.2-6.2"/></svg>`,
    layers: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 8 12 13 3 8 12 3"/><polyline points="3 13 12 18 21 13"/><polyline points="3 17.5 12 22.5 21 17.5"/></svg>`,
    plus: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>`,
    sparkles: `<svg class="bubble-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c.5 4.5 2.5 6.5 7 7-4.5.5-6.5 2.5-7 7-.5-4.5-2.5-6.5-7-7 4.5-.5 6.5-2.5 7-7Z"/><circle cx="19" cy="18" r="1.4"/></svg>`
  };
  var BUBBLE_PALETTE = [
    { color: [0.16, 0.96, 0.72], colorHex: "#2ef2b8", glowHex: "#22d3ee", icon: "mail", preview: "window" },
    { color: [0.31, 0.61, 1], colorHex: "#4f9cff", glowHex: "#8b5cf6", icon: "search", preview: "search" },
    { color: [0.98, 0.72, 0.24], colorHex: "#fbbf24", glowHex: "#f472b6", icon: "bulb", preview: "graph" },
    { color: [0.64, 0.9, 0.26], colorHex: "#a3e635", glowHex: "#6366f1", icon: "layers", preview: "list" },
    { color: [0.46, 0.44, 0.95], colorHex: "#7c78f6", glowHex: "#3b2e7e", icon: "plus", preview: "none" }
  ];
  var createRooms = () => ({
    workspace: {
      id: "workspace",
      name: "Workspace",
      meta: "3 incarichi \xB7 1 in pausa",
      liveTitle: "In lavorazione\u2026",
      liveSub: "Incrocio Teams e Mail di Davide",
      callout: "Torni esattamente\ndove avevi lasciato.",
      inspiration: {
        title: "Ispirazione salvata",
        body: "Nuova idea parcheggiata: \u201Canalizza report vocali\u201D.",
        btn: "Avvia in background",
        launched: false,
        targetId: "report-vocali"
      },
      bubbles: [
        {
          id: "email-davide",
          aliases: ["davide", "email-davide"],
          slot: 0,
          title: "Email Davide",
          status: "active",
          statusLabel: "Attivo",
          icon: "mail",
          color: [0.16, 0.96, 0.72],
          colorHex: "#2ef2b8",
          glowHex: "#22d3ee",
          focus: 45,
          progress: 0.68,
          preview: "window",
          popped: false,
          summary: "Conversazione unificata tra Teams e posta + PDF e budget collegati.",
          defaultView: "emails",
          emails: [
            {
              id: "e1",
              sender: "Davide R.",
              source: "Mail \xB7 14:18",
              subject: "Re: Budget Q4 & deck QueryEngine v3",
              snippet: "Ti ho allegato il PDF aggiornato: controlli la riga storage prima di gioved\xEC?",
              unread: true,
              draft: "Ciao Davide, confermo gioved\xEC mattina. Sul PDF ho evidenziato la riga storage e aggiunto il confronto latenza di QueryEngine."
            },
            {
              id: "e2",
              sender: "Davide R.",
              source: "Teams \xB7 14:12",
              subject: "Conferma veloce su QueryEngine",
              snippet: "\u201CMi confermi se il deck va fuori entro gioved\xEC cos\xEC avviso il cliente?\u201D",
              unread: true,
              draft: "S\xEC, ti confermo: chiudiamo tutto oggi pomeriggio."
            },
            {
              id: "e3",
              sender: "Marta B.",
              source: "Mail \xB7 11:42",
              subject: "Report vocale riunione fornitori",
              snippet: "Qui trovi la sintesi dei 3 punti aperti da inserire nel riepilogo settimanale.",
              unread: false,
              draft: "Grazie Marta, l\u2019ho gi\xE0 collegato alla bozza di gioved\xEC."
            }
          ],
          todos: [
            { id: "t1", title: "Confermare invio deck QueryEngine entro gioved\xEC", meta: "Chiesto sia su Teams che via Mail", done: true, progress: 1 },
            { id: "t2", title: "Verificare voce Storage nel PDF Budget Q4", meta: "Segnalato come scostamento +14%", done: false, progress: 0.55 },
            { id: "t3", title: "Inviare risposta unica a Davide", meta: "Bozza pronta nella vista \u201CUltime email\u201D", done: false, progress: 0.8 }
          ],
          chart: {
            title: "Andamento costi infrastruttura Q4",
            subtitle: "Vista generata dai numeri del PDF di Davide",
            unit: "\u20ACk",
            labels: ["Set", "Ott", "Nov", "Dic", "Gen*", "Feb*"],
            seriesA: { name: "Attuale", data: [14, 16, 18, 22, 24, 26], color: "#2ef2b8" },
            seriesB: { name: "Ottimizzato", data: [14, 15, 14, 15, 13, 12], color: "#4f9cff" }
          },
          pdf: {
            filename: "Budget_Q4_v3.pdf",
            size: "4.8 MB \xB7 4 pagine",
            compressedSize: "1.1 MB \xB7 3 pagine",
            rows: [
              { label: "Compute nodi core", val: "\u20AC 11.400", highlight: false },
              { label: "Storage replica & backup", val: "\u20AC 6.900 (+14%)", highlight: true },
              { label: "Rete & traffico CDN", val: "\u20AC 3.700", highlight: false }
            ],
            total: "\u20AC 22.000"
          }
        },
        {
          id: "query-engine",
          aliases: ["query-engine"],
          slot: 1,
          title: "QueryEngine",
          status: "background",
          statusLabel: "In background",
          icon: "search",
          color: [0.31, 0.61, 1],
          colorHex: "#4f9cff",
          glowHex: "#8b5cf6",
          focus: 30,
          progress: 0.44,
          preview: "search",
          popped: false,
          summary: "Stiamo chiudendo il benchmark tra due motori di ricerca semantica.",
          defaultView: "todo",
          todos: [
            { id: "s1", title: "X \xB7 Benchmark latenza su query lunghe (fatto 2/3)", meta: "Opzione B pi\xF9 veloce del 34% sui casi reali", done: false, progress: 0.66 },
            { id: "s2", title: "Y \xB7 Validare costi indicizzazione mensile", meta: "Stima pronta tra ~6 minuti", done: false, progress: 0.35 },
            { id: "s3", title: "Z \xB7 Preparare 3 slide di sintesi per Davide", meta: "Si aggiorna appena finisce il test X", done: false, progress: 0.1 },
            { id: "s4", title: "Raccolta log errori settimana scorsa", meta: "Completata stamattina senza anomalie critiche", done: true, progress: 1 }
          ],
          chart: {
            title: "Confronto latenza media (ms)",
            subtitle: "Opzione A vs Opzione B su 500 query reali",
            unit: "ms",
            labels: ["10", "50", "100", "200", "500", "1k"],
            seriesA: { name: "Opzione B", data: [42, 48, 54, 62, 74, 88], color: "#4f9cff" },
            seriesB: { name: "Opzione A", data: [58, 72, 91, 118, 134, 152], color: "#a78bfa" }
          },
          emails: [
            {
              id: "sb1",
              sender: "Nota vocale",
              source: "13:50",
              subject: "Priorit\xE0 prima della call",
              snippet: "\u201CVerifica latenza tra opzione A e B prima di rispondere a Davide.\u201D",
              unread: false,
              draft: "Appena chiude il test 3/3 allego il grafico direttamente alla bozza per Davide."
            }
          ]
        },
        {
          id: "report-vocali",
          aliases: ["idea", "report-vocali"],
          slot: 2,
          title: "Report vocali",
          status: "parked",
          statusLabel: "Parcheggiata",
          icon: "bulb",
          color: [0.98, 0.72, 0.24],
          colorHex: "#fbbf24",
          glowHex: "#f472b6",
          focus: 10,
          progress: 0.16,
          preview: "graph",
          popped: false,
          summary: "Idea salvata: trasformare vocali lunghi in decisioni immediate.",
          defaultView: "todo",
          todos: [
            { id: "i1", title: "Raggruppare gli ultimi 6 vocali non trascritti", meta: "Pronto ad avviarsi in background", done: false, progress: 0.2 },
            { id: "i2", title: "Estrarre solo decisioni e scadenze", meta: "Formato elenco ultra-compatto", done: false, progress: 0.05 }
          ],
          chart: {
            title: "Tempo risparmiato sui vocali (min/giorno)",
            subtitle: "Stima basata sulla tua ultima settimana",
            unit: "m",
            labels: ["Lun", "Mar", "Mer", "Gio", "Ven", "Sab"],
            seriesA: { name: "Con sintesi", data: [4, 5, 3, 6, 4, 2], color: "#fbbf24" },
            seriesB: { name: "Ascolto pieno", data: [24, 31, 18, 38, 29, 12], color: "#f472b6" }
          }
        },
        {
          id: "indexer",
          aliases: ["indexer"],
          slot: 3,
          title: "Indexer",
          status: "paused",
          statusLabel: "In pausa",
          icon: "layers",
          color: [0.64, 0.9, 0.26],
          colorHex: "#a3e635",
          glowHex: "#6366f1",
          focus: 15,
          progress: 0.34,
          preview: "list",
          popped: false,
          summary: "Schede browser e ticket team fusi insieme senza disperdersi.",
          defaultView: "todo",
          todos: [
            { id: "w1", title: "Verificare conferma bancaria fattura clienti", meta: "Promemoria morbido alle 17:30", done: false, progress: 0.4 },
            { id: "w2", title: "Chiudere 2 schede duplicate sul portale", meta: "Archiviabili al volo", done: false, progress: 0.15 }
          ],
          pdf: {
            filename: "Fattura_Indexer_042.pdf",
            size: "2.1 MB \xB7 2 pagine",
            compressedSize: "0.6 MB \xB7 1 pagina",
            rows: [
              { label: "Canone piattaforma Q4", val: "\u20AC 4.200", highlight: false },
              { label: "Modulo integrazioni extra", val: "\u20AC 950", highlight: true },
              { label: "IVA 22%", val: "\u20AC 1.133", highlight: false }
            ],
            total: "\u20AC 6.283"
          }
        },
        {
          id: "altro",
          slot: 4,
          title: "Altro",
          status: "empty",
          statusLabel: "Disponibile",
          icon: "plus",
          color: [0.46, 0.44, 0.95],
          colorHex: "#7c78f6",
          glowHex: "#3b2e7e",
          focus: 0,
          progress: 0,
          preview: "none",
          popped: false,
          isEmpty: true,
          summary: "Spazio libero per un nuovo incarico."
        }
      ]
    },
    lavoro: {
      id: "lavoro",
      name: "Lavoro",
      meta: "Architettura & API",
      liveTitle: "In lavorazione\u2026",
      liveSub: "Confronto 2 opzioni API",
      callout: "Torni esattamente\ndove avevi lasciato.",
      inspiration: {
        title: "Ispirazione salvata",
        body: "Nuova idea: \u201Canalizza report vocali\u201D.",
        btn: "Avvia ricerca in background",
        launched: false,
        targetId: "idea-lavoro"
      },
      bubbles: [
        {
          id: "minos-fabric",
          aliases: ["lav-core", "minos-fabric"],
          slot: 0,
          title: "Lavoro",
          status: "active",
          statusLabel: "Attivo",
          icon: "briefcase",
          color: [0.16, 0.95, 0.74],
          colorHex: "#2ef2b8",
          glowHex: "#22d3ee",
          focus: 45,
          progress: 0.76,
          preview: "window",
          popped: false,
          summary: "Sessione attiva pronta a riprendere esattamente dall\u2019ultimo punto.",
          defaultView: "todo",
          todos: [
            { id: "l1", title: "Scegliere architettura API tra opzione A e B", meta: "Sintesi comparativa pronta", done: false, progress: 0.6 },
            { id: "l2", title: "Condividere documento finale", meta: "In attesa di conferma", done: false, progress: 0.25 }
          ],
          chart: {
            title: "Throughput API stimato",
            subtitle: "Richieste/sec sotto carico",
            unit: "rps",
            labels: ["100", "250", "500", "1k", "2k", "4k"],
            seriesA: { name: "Nuova API", data: [120, 290, 560, 1080, 1980, 3420], color: "#2ef2b8" },
            seriesB: { name: "Attuale", data: [110, 240, 420, 740, 1120, 1480], color: "#4f9cff" }
          }
        },
        {
          id: "cosmic-hud",
          aliases: ["ricerca-x", "cosmic-hud"],
          slot: 1,
          title: "Ricerca X",
          status: "background",
          statusLabel: "In background",
          icon: "search",
          color: [0.32, 0.58, 1],
          colorHex: "#4f9cff",
          glowHex: "#8b5cf6",
          focus: 25,
          progress: 0.42,
          preview: "search",
          popped: false,
          summary: "Raccolta fonti e sintesi comparativa attiva in sottofondo.",
          defaultView: "todo",
          todos: [{ id: "rx1", title: "Sintesi fonti raccolte (4/6)", meta: "Aggiornamento continuo", done: false, progress: 0.66 }]
        },
        {
          id: "idea-lavoro",
          slot: 2,
          title: "Idea",
          status: "parked",
          statusLabel: "Parcheggiata",
          icon: "bulb",
          color: [0.99, 0.73, 0.22],
          colorHex: "#fbbf24",
          glowHex: "#f472b6",
          focus: 10,
          progress: 0.14,
          preview: "graph",
          popped: false,
          summary: "Idea salvata pronta da accendere appena liberi focus.",
          defaultView: "todo",
          todos: [{ id: "il1", title: "Analizza report vocali settimanali", meta: "In coda", done: false, progress: 0.1 }]
        },
        {
          id: "mail-lav",
          slot: 3,
          title: "Mail",
          status: "paused",
          statusLabel: "In pausa",
          icon: "mail",
          color: [0.64, 0.89, 0.28],
          colorHex: "#a3e635",
          glowHex: "#6366f1",
          focus: 20,
          progress: 0.31,
          preview: "list",
          popped: false,
          summary: "Due filoni prioritari raggruppati insieme senza rumore.",
          defaultView: "emails",
          emails: [
            { id: "ml1", sender: "Team Prodotto", source: "Mail \xB7 13:20", subject: "Conferma meeting gioved\xEC", snippet: "Confermato alle 10:30.", unread: true, draft: "Perfetto, ci sono." },
            { id: "ml2", sender: "Amministrazione", source: "Mail \xB7 10:05", subject: "Fattura fornitore #19", snippet: "In attesa di ok finale.", unread: false, draft: "Ok, procedere al pagamento." }
          ]
        },
        {
          id: "altro-lav",
          slot: 4,
          title: "Altro",
          status: "empty",
          statusLabel: "Disponibile",
          icon: "plus",
          color: [0.46, 0.44, 0.95],
          colorHex: "#7c78f6",
          glowHex: "#3b2e7e",
          focus: 0,
          progress: 0,
          preview: "none",
          popped: false,
          isEmpty: true,
          summary: "Aggiungi una nuova bolla."
        }
      ]
    },
    personale: {
      id: "personale",
      name: "Personale",
      meta: "2 incarichi attivi",
      liveTitle: "In ascolto\u2026",
      liveSub: "Zero notifiche urgenti",
      callout: "Tutto calmo:\ndedicati a ci\xF2 che conta.",
      inspiration: {
        title: "Idea della sera",
        body: "Raccogli voli economici per il weekend.",
        btn: "Avvia in background",
        launched: false,
        targetId: "viaggi"
      },
      bubbles: [
        {
          id: "letture-calme",
          aliases: ["casa", "letture-calme"],
          slot: 0,
          title: "Casa",
          status: "active",
          statusLabel: "Attivo",
          icon: "briefcase",
          color: [0.16, 0.94, 0.72],
          colorHex: "#2ef2b8",
          glowHex: "#22d3ee",
          focus: 50,
          progress: 0.62,
          preview: "window",
          popped: false,
          summary: "Scadenze del mese ordinate per priorit\xE0.",
          defaultView: "todo",
          todos: [{ id: "c1", title: "Archiviare ricevuta condominio", meta: "1 clic", done: false, progress: 0.5 }]
        },
        {
          id: "viaggi",
          slot: 1,
          title: "Weekend",
          status: "background",
          statusLabel: "In background",
          icon: "search",
          color: [0.32, 0.6, 1],
          colorHex: "#4f9cff",
          glowHex: "#8b5cf6",
          focus: 35,
          progress: 0.38,
          preview: "search",
          popped: false,
          summary: "Confronto opzioni sotto \u20AC140.",
          defaultView: "todo",
          todos: [{ id: "v1", title: "A/R venerd\xEC\u2013domenica \u20AC118", meta: "Miglior prezzo trovato", done: false, progress: 0.7 }]
        },
        {
          id: "libri",
          slot: 2,
          title: "Letture",
          status: "parked",
          statusLabel: "Parcheggiata",
          icon: "bulb",
          color: [0.99, 0.73, 0.22],
          colorHex: "#fbbf24",
          glowHex: "#f472b6",
          focus: 15,
          progress: 0.22,
          preview: "graph",
          popped: false,
          summary: "3 articoli salvati questa settimana.",
          defaultView: "todo",
          todos: [{ id: "lb1", title: "Sintesi articoli pronta in 2 min", meta: "Salvati nel flusso", done: false, progress: 0.3 }]
        },
        {
          id: "amici",
          slot: 3,
          title: "Cena",
          status: "paused",
          statusLabel: "In pausa",
          icon: "mail",
          color: [0.64, 0.89, 0.28],
          colorHex: "#a3e635",
          glowHex: "#6366f1",
          focus: 0,
          progress: 0.5,
          preview: "list",
          popped: false,
          summary: "4 confermati, manca solo il posto.",
          defaultView: "todo",
          todos: [{ id: "am1", title: "Scegliere tra centro o Navigli", meta: "Preferenza comune", done: false, progress: 0.5 }]
        },
        {
          id: "altro-per",
          slot: 4,
          title: "Altro",
          status: "empty",
          statusLabel: "Disponibile",
          icon: "plus",
          color: [0.46, 0.44, 0.95],
          colorHex: "#7c78f6",
          glowHex: "#3b2e7e",
          focus: 0,
          progress: 0,
          preview: "none",
          popped: false,
          isEmpty: true,
          summary: "Spazio libero."
        }
      ]
    }
  });
  var VERT_SRC = `#version 300 es
  in vec2 a_pos;
  void main() { gl_Position = vec4(a_pos, 0.0, 1.0); }
`;
  var FRAG_SRC = `#version 300 es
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
  var SLOT_LAYOUT = [
    { angle: -Math.PI * 0.5, dist: 0.81, size: 1.03 },
    { angle: -Math.PI * 0.89, dist: 0.85, size: 0.97 },
    { angle: -Math.PI * 0.11, dist: 0.84, size: 0.96 },
    { angle: Math.PI * 0.7, dist: 0.82, size: 0.95 },
    { angle: Math.PI * 0.3, dist: 0.81, size: 0.93 }
  ];
  var lerp = (a, b, t) => a + (b - a) * t;
  var escapeHtml3 = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  function hexA(hex, a) {
    const h = String(hex || "#22d3ee").replace("#", "");
    const full = h.length === 3 ? h.split("").map((c) => c + c).join("") : h.slice(0, 6);
    const n = parseInt(full, 16) || 2282478;
    return `rgba(${n >> 16 & 255},${n >> 8 & 255},${n & 255},${Math.max(0, Math.min(1, a)).toFixed(3)})`;
  }
  function usageRing(p, size = 22, stroke = 2.6, color = "var(--gen-accent, #2ef2b8)") {
    const r = (size - stroke) / 2;
    const c = 2 * Math.PI * r;
    const v = Math.max(0, Math.min(1, p || 0));
    const h = size / 2;
    return `<svg class="uring" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">
    <circle class="u-track" cx="${h}" cy="${h}" r="${r}" fill="none" stroke-width="${stroke}"/>
    <circle class="u-arc" cx="${h}" cy="${h}" r="${r}" fill="none" stroke="${color}" stroke-width="${stroke}"
      stroke-linecap="round" stroke-dasharray="${c.toFixed(2)}" stroke-dashoffset="${(c * (1 - v)).toFixed(2)}"
      transform="rotate(-90 ${h} ${h})" ${v <= 0 ? 'opacity="0"' : ""}/>
  </svg>`;
  }
  async function bootAgentShell() {
    const glCanvas = document.getElementById("gl-canvas");
    const fxCanvas = document.getElementById("fx-canvas");
    if (!glCanvas || !fxCanvas) return;
    const fxCtx = fxCanvas.getContext("2d");
    const bubblesLayer = document.getElementById("bubbles-layer");
    const bubbleCallout = document.getElementById("bubble-callout");
    const heroDetailActions = document.getElementById("hero-detail-actions");
    const focusRingHitEl = document.getElementById("focus-ring-hit");
    const genPanel = document.getElementById("gen-panel");
    const genBody = document.getElementById("gen-body");
    const genTabs = document.getElementById("gen-tabs");
    const roomPopover = document.getElementById("room-popover");
    const networkPopover = document.getElementById("network-popover");
    const devicesPopover = document.getElementById("devices-popover");
    const audioPopover = document.getElementById("audio-popover");
    const omniFormEl = document.getElementById("omni-form");
    const omniInputEl = document.getElementById("omni-input");
    const horizonCoreEl = document.getElementById("omni-mic-btn");
    const desktopStore = createDesktopStore();
    let desktopSurfaces = null;
    const state = {
      rooms: createRooms(),
      currentRoomId: "workspace",
      detailBubbleId: null,
      detailViewId: "todo",
      detailMix: 0,
      detailTargetMix: 0,
      clusterMix: 1,
      connectivity: { wifi: true, bluetooth: true, hotspot: false, airplane: false },
      sound: { volume: 72, muted: false, output: "speakers" },
      selectedMailId: "e1",
      pdfOpts: { compress: false, highlight: true, dropPage: false, sign: false },
      hoveredBubbleId: null,
      draggingId: null,
      dragStart: { x: 0, y: 0 },
      dragOffset: { x: 0, y: 0 },
      dragMoved: false,
      dragOffsetsBySlot: Array.from({ length: 5 }, () => ({ x: 0, y: 0, vx: 0, vy: 0 })),
      mouse: { x: 0.5, y: 0.5, tx: 0.5, ty: 0.5 },
      audio: {
        listening: false,
        simulated: false,
        level: 0,
        smoothLevel: 0,
        bands: [0, 0, 0, 0, 0],
        ctx: null,
        analyser: null,
        stream: null,
        freqData: null,
        phase: 0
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
      transportMode: "offline",
      sedimentBubbles: [],
      activeInteractiveCleanup: null,
      mountedInteractiveKey: null,
      log: [
        { time: "14:18", role: "system", text: "Unificati messaggi di Davide da Teams e Mail in un\u2019unica bolla." },
        { time: "14:21", role: "user", text: "\u201CTieni QueryEngine sotto controllo in background mentre chiudo Davide.\u201D" },
        { time: "14:24", role: "system", text: "Focus allocato: Davide 45% \xB7 QueryEngine 30% \xB7 Indexer 15% \xB7 Report vocali 10%." }
      ],
      reducedMotion: window.matchMedia("(prefers-reduced-motion: reduce)").matches,
      shaderPresetIdx: 0,
      isLightTheme: 0,
      bgCustomVec: [0.02, 0.024, 0.047],
      topology: "orbital-cluster",
      splitRatio: 0.42,
      driftScale: 1,
      lensNavStyle: "floating-pills",
      startTime: performance.now(),
      lastFrameTime: performance.now(),
      toastTimeout: null,
      whisperTimeout: null,
      simPhraseTimeout: null,
      layout: {
        w: window.innerWidth,
        h: window.innerHeight,
        hub: { x: 0, y: 0, r: 58 },
        bubbles: [],
        heroAnchor: { x: 0, y: 0, r: 0 },
        panelLeftX: 0
      }
    };
    const focusRing = { dragging: false, hover: false };
    const popHold = { active: false, id: null, start: 0, charge: 0, lastCharging: false };
    const horizonState = { ripples: [], thoughts: [] };
    const HZ_PALETTE = ["#7dfce0", "#2ef2b8", "#22d3ee", "#93c5fd", "#a78bfa", "#ffffff"];
    const bubbleEls = /* @__PURE__ */ new Map();
    const fpsGovernor = new IdleFpsGovernor({
      activeFps: 60,
      idleFps: 15,
      idleTimeoutMs: 2200,
      reducedMotion: state.reducedMotion,
      nowMs: performance.now()
    });
    const currentRoom = () => state.rooms[state.currentRoomId] || state.rooms.workspace;
    const getBubble = (id) => currentRoom().bubbles.find((b) => b.id === id || b.aliases && b.aliases.includes(id));
    const rpc = new MinosdRpcClient();
    const rpcCallable = Object.assign((method, params) => rpc.call(method, params), {
      call: (method, params) => rpc.call(method, params),
      onEvent: (fn) => rpc.onEvent(fn),
      subscribe: (fn) => rpc.subscribe(fn),
      getSnapshot: () => rpc.getSnapshot()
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
        state.isLightTheme = styles.theme_mode === "light" ? 1 : 0;
        const bgHex = styles.theme_mode === "dark" && styles.shader_preset === "metaball-aurora" && (styles.palette?.bg_void || "").toUpperCase() === "#0B0E14" ? "#05060C" : styles.palette?.bg_void || "#05060C";
        document.documentElement.style.setProperty("--bg-void", bgHex);
        state.bgCustomVec = hexToRgbVec3(bgHex);
        state.topology = layout.topology || "orbital-cluster";
        state.splitRatio = layout.detail_split_ratio || 0.42;
        state.driftScale = styles.motion?.reduced_motion ? 0 : styles.motion?.drift_scale ?? 1;
        state.reducedMotion = Boolean(styles.motion?.reduced_motion);
        state.lensNavStyle = nav.lens_nav_style || "floating-pills";
        fpsGovernor.setReducedMotion(state.reducedMotion, performance.now());
        fpsGovernor.wake("profile", performance.now());
        const voiceHintsEl = document.getElementById("voice-hints");
        if (voiceHintsEl) voiceHintsEl.hidden = nav.show_voice_hints === false;
        const heroB = getBubble(state.detailBubbleId);
        pluginCtx.genUi?.notifyHostContextChanged?.(profile, heroB?.colorHex || "#2ef2b8");
        if (state.detailBubbleId) renderGenerativePanel();
      }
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
        return rpc.call("minosd.lens.open", {
          bubble_id: bubbleId,
          spec: { kind: "catalog", catalog_kind: catalogKind, props: {} }
        }).catch(() => null);
      },
      focusBubble: (bubbleId, focusPct) => rpc.call("minosd.bubble.focus", { bubble_id: bubbleId, focus_pct: focusPct }).catch(() => null),
      onFocusBubble: (bubbleId) => {
        const b = getBubble(bubbleId);
        if (b) {
          ensureTabs(b);
          if (!b.openTabs.includes("terminal")) b.openTabs.push("terminal");
          if (!b.openTabs.includes("trace")) b.openTabs.push("trace");
          const nextView = state.detailBubbleId === b.id && state.detailViewId === "terminal" ? "trace" : "terminal";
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
      rootElement: document.getElementById("app-shell"),
      overlayRoot: document.getElementById("supervisor-overlay-slot"),
      hoodLatch: null,
      genUi: null
    };
    const [genUiMod, hoodLatchMod] = await Promise.all([
      Promise.resolve().then(() => (init_genui(), genui_exports)).catch(() => null),
      Promise.resolve().then(() => (init_hood_latch(), hood_latch_exports)).catch(() => null)
    ]);
    if (hoodLatchMod?.initHoodLatch) {
      try {
        pluginCtx.hoodLatch = await hoodLatchMod.initHoodLatch(pluginCtx) || hoodLatchMod;
      } catch (err) {
        console.warn("[MinOS] hoodLatch init:", err);
      }
    }
    if (genUiMod?.initGenUi) {
      try {
        pluginCtx.genUi = await genUiMod.initGenUi(pluginCtx) || genUiMod;
      } catch (err) {
        console.warn("[MinOS] genUi init:", err);
      }
    }
    function syncFromDaemonSnapshot(snap) {
      if (!snap) return;
      state.snapshot = snap;
      if (snap.ui_profile) {
        profileEngine.applyProfile(snap.ui_profile);
      }
      if (snap.active_room_id && state.rooms[snap.active_room_id] && state.currentRoomId !== snap.active_room_id) {
        state.currentRoomId = snap.active_room_id;
      }
      const room = currentRoom();
      const daemonRoomBubbles = (snap.bubbles || []).filter((db) => db.room_id === room.id);
      state.sedimentBubbles = daemonRoomBubbles.filter((db) => db.archived || db.residency?.tier === "sediment");
      const activeDaemon = daemonRoomBubbles.filter((db) => !db.archived && db.residency?.tier !== "sediment");
      let changedDom = false;
      activeDaemon.slice(0, 5).forEach((db, idx) => {
        let local = room.bubbles.find(
          (lb) => lb.id === db.bubble_id || lb.aliases && lb.aliases.includes(db.bubble_id)
        );
        if (!local) {
          const emptySlot = room.bubbles.find((lb) => lb.isEmpty);
          const pal = BUBBLE_PALETTE[idx % 4];
          if (emptySlot) {
            Object.assign(emptySlot, {
              id: db.bubble_id,
              isEmpty: false,
              popped: false,
              title: db.title,
              icon: "sparkles",
              color: pal.color,
              colorHex: pal.colorHex,
              glowHex: pal.glowHex,
              preview: "list",
              summary: db.subtitle || "Incarico attivo gestito da MinOS.",
              todos: []
            });
            local = emptySlot;
            changedDom = true;
          }
        }
        if (local) {
          local.daemonId = db.bubble_id;
          local.harness = db.harness;
          if (typeof db.focus_pct === "number") local.focus = db.focus_pct;
          if (db.status === "running") {
            local.status = "active";
            local.statusLabel = "In corso";
          } else if (db.status === "awaiting_approval") {
            local.status = "active";
            local.statusLabel = "Conferma richiesta";
          }
          const dbTasks = (snap.tasks || []).filter((t) => t.bubble_id === db.bubble_id);
          if (dbTasks.length > 0 && (!local.todos || local.todos.length === 0)) {
            local.todos = dbTasks.map((t) => ({
              id: t.task_id,
              daemonTaskId: t.task_id,
              title: t.title,
              meta: t.notes || "Seguito da MinOS",
              done: t.status === "done",
              progress: t.status === "done" ? 1 : t.status === "in_progress" ? 0.6 : 0.2
            }));
          }
          const dbLenses = (snap.lenses || []).filter((l) => l.bubble_id === db.bubble_id);
          ensureTabs(local);
          local.mcpLenses = {};
          for (const dl of dbLenses) {
            if (dl.spec?.kind === "mcp_app") {
              const tabId = `mcp-${dl.lens_id}`;
              local.mcpLenses[tabId] = dl;
              if (!local.openTabs.includes(tabId)) {
                local.openTabs.push(tabId);
              }
            } else if (dl.spec?.catalog_kind === "terminal" || dl.spec?.catalog_kind === "trace") {
              const tabId = dl.spec.catalog_kind;
              if (!local.openTabs.includes(tabId)) {
                local.openTabs.push(tabId);
              }
            }
          }
        }
      });
      if (changedDom) rebuildBubbleNodes();
      renderHud();
      renderDevicesPopover();
      renderGlobalApprovals();
      if (state.detailBubbleId) renderGenerativePanel();
    }
    function computeTopologySlotPos(slotIdx, cx, cy, unit, w, h, distHub) {
      const cfg = SLOT_LAYOUT[slotIdx];
      if (state.topology === "docked-columns" && w >= 820) {
        const railX = Math.max(132, w * 0.14);
        const topY = 148;
        const stepY = Math.min(138, (h - 270) / 4.2);
        return { x: railX, y: topY + slotIdx * stepY, scale: 0.72 };
      }
      if (state.topology === "focus-zen") {
        if (slotIdx === 0) return { x: cx, y: cy - 10, scale: 1.24 };
        const ang = -Math.PI * 0.8 + (slotIdx - 1) * (Math.PI * 0.53);
        return { x: cx + Math.cos(ang) * distHub * 1.32, y: cy + Math.sin(ang) * distHub * 1.2, scale: 0.76 };
      }
      if (state.topology === "grid-bento" && w >= 820) {
        const col = slotIdx % 3;
        const row = Math.floor(slotIdx / 3);
        const gx = cx + (col - 1) * (unit * 1.48) + (row === 1 ? unit * 0.74 : 0);
        const gy = cy + (row - 0.45) * (unit * 1.34);
        return { x: gx, y: gy, scale: 0.94 };
      }
      return {
        x: cx + Math.cos(cfg.angle) * distHub,
        y: cy + Math.sin(cfg.angle) * distHub,
        scale: 1
      };
    }
    function computeLayout(nowSec) {
      const w = window.innerWidth;
      const h = window.innerHeight;
      state.layout.w = w;
      state.layout.h = h;
      state.detailMix += (state.detailTargetMix - state.detailMix) * 0.11;
      if (Math.abs(state.detailMix - state.detailTargetMix) < 1e-3) {
        state.detailMix = state.detailTargetMix;
      }
      const m = state.detailMix;
      const minDim = Math.min(w * 0.68, h * 0.78);
      const unit = Math.max(112, Math.min(186, minDim * 0.318));
      const cx = w * 0.5 + (state.mouse.x - 0.5) * 12;
      const cy = h * 0.455 + (state.mouse.y - 0.5) * 8;
      const voiceBoost = state.audio.smoothLevel;
      state.layout.hub = { x: cx, y: cy, r: 0.01 };
      const targetCluster = state.topology === "orbital-cluster" ? 1 - m : 0;
      state.clusterMix += (targetCluster - state.clusterMix) * 0.14;
      if (Math.abs(state.clusterMix - targetCluster) < 1e-3) state.clusterMix = targetCluster;
      const compactMobile = w < 820;
      const splitPct = Math.max(0.28, Math.min(0.6, state.splitRatio || 0.42));
      const heroX = compactMobile ? w * 0.5 : Math.max(204, w * (splitPct * 0.55));
      const heroY = compactMobile ? 110 : h * 0.415;
      const heroR = compactMobile ? 36 : Math.min(138, Math.max(96, Math.min(w * 0.11, h * 0.165))) + voiceBoost * 12;
      state.layout.heroAnchor = { x: heroX, y: heroY, r: heroR };
      state.layout.panelLeftX = w < 1040 ? w * 0.36 : w * splitPct;
      const room = currentRoom();
      const out = [];
      let anySpringMoving = Math.abs(state.detailMix - state.detailTargetMix) > 2e-3;
      for (let i = 0; i < 5; i++) {
        const b = room.bubbles.find((it) => it.slot === i);
        if (!b) continue;
        const cfg = SLOT_LAYOUT[i];
        const driftAmp = state.reducedMotion ? 0 : (b.status === "active" ? 6 : 4.2) * state.driftScale;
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
        const focusScale = b.isEmpty ? 0.9 : 0.89 + b.focus / 100 * 0.23;
        const hoverBoost = state.hoveredBubbleId === b.id ? 1.055 : 1;
        const audioBand = state.audio.bands[i] || 0;
        if (b.popScale === void 0) b.popScale = b.popped ? 0 : 1;
        b.popScale += ((b.popped ? 0 : 1) - b.popScale) * 0.14;
        const focusPush = Math.max(0, focusScale - 0.96) * 0.55;
        const distHub = unit * (cfg.dist + focusPush) * (0.86 + 0.14 * b.popScale) + audioBand * 8;
        const slotPos = computeTopologySlotPos(i, cx, cy, unit, w, h, distHub);
        const rFactor = lerp(0.63, 0.67, state.clusterMix);
        const rHub = unit * rFactor * cfg.size * slotPos.scale * focusScale * hoverBoost + audioBand * 11;
        const hubX = slotPos.x + ox + spring.x;
        const hubY = slotPos.y + oy + spring.y;
        const sdfPull = 0.21 * state.clusterMix * (1 - m);
        const sdfHubX = lerp(hubX, cx + spring.x * 0.4, sdfPull);
        const sdfHubY = lerp(hubY, cy + spring.y * 0.4, sdfPull);
        const isHero = state.detailBubbleId === b.id;
        let detX = hubX;
        let detY = hubY;
        let detR = rHub;
        if (m > 1e-3) {
          if (isHero) {
            const ch = popHold.charge;
            const jitter = ch > 0.01 ? (Math.random() - 0.5) * ch * 6 : 0;
            detX = heroX + ox * 0.35 + jitter;
            detY = heroY + oy * 0.45 + jitter * 0.6;
            detR = heroR * (state.hoveredBubbleId === b.id ? 1.03 : 1) * (1 + ch * 0.06);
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
        if (b._sx === void 0) {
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
          satAng: isHero ? null : b._satAng ?? null,
          popScale: b.popScale,
          color: b.color,
          active: isHero ? 1.15 : b.status === "active" ? 1 : b.status === "background" ? 0.72 : b.isEmpty ? 0.18 : 0.45,
          hovered: state.hoveredBubbleId === b.id ? 1 : 0,
          focus: b.focus / 100,
          isHero,
          receded: m > 0.35 && !isHero
        });
      }
      state.layout.bubbles = out;
      state.bridgePulse *= 0.94;
      fpsGovernor.setContinuousActivity(
        {
          springActive: anySpringMoving,
          voiceActive: state.audio.listening || state.audio.smoothLevel > 0.02,
          holdPopActive: popHold.active || popHold.charge > 0.01,
          particlesActive: state.particles.length > 0 || state.popShockwaves.length > 0 || horizonState.thoughts.length > 0
        },
        performance.now()
      );
    }
    let gl = glCanvas.getContext("webgl2", { alpha: false, antialias: true, powerPreference: "high-performance" });
    let glProgram = null;
    const glUniforms = {};
    let useFallback2D = false;
    function compileShader(type, src) {
      const sh = gl.createShader(type);
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
        console.warn("Shader error:", gl.getShaderInfoLog(sh));
        return null;
      }
      return sh;
    }
    function initWebGL() {
      if (!gl) {
        useFallback2D = true;
        document.body.classList.add("no-webgl");
        return;
      }
      const vs = compileShader(gl.VERTEX_SHADER, VERT_SRC);
      const fs = compileShader(gl.FRAGMENT_SHADER, FRAG_SRC);
      if (!vs || !fs) {
        useFallback2D = true;
        document.body.classList.add("no-webgl");
        return;
      }
      glProgram = gl.createProgram();
      gl.attachShader(glProgram, vs);
      gl.attachShader(glProgram, fs);
      gl.linkProgram(glProgram);
      if (!gl.getProgramParameter(glProgram, gl.LINK_STATUS)) {
        useFallback2D = true;
        document.body.classList.add("no-webgl");
        return;
      }
      gl.useProgram(glProgram);
      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
      const aPos = gl.getAttribLocation(glProgram, "a_pos");
      gl.enableVertexAttribArray(aPos);
      gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);
      [
        "u_res",
        "u_dpr",
        "u_time",
        "u_mouse",
        "u_audio",
        "u_detail",
        "u_detailCol",
        "u_heroPos",
        "u_heroR",
        "u_panelX",
        "u_hub",
        "u_ring",
        "u_omniRect",
        "u_omniEnergy",
        "u_preset",
        "u_isLight",
        "u_bgCustom",
        "u_clusterMix"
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
      fpsGovernor.wake("resize", performance.now());
    }
    initWebGL();
    resizeCanvases();
    window.addEventListener("resize", resizeCanvases);
    function spawnPopBurst(x, y, hexColor) {
      state.popShockwaves.push({ x, y, r: 22, alpha: 1, color: hexColor });
      for (let i = 0; i < 40; i++) {
        const ang = Math.PI * 2 * i / 40 + (Math.random() - 0.5) * 0.25;
        const speed = 1.6 + Math.random() * 5.6;
        state.particles.push({
          x,
          y,
          vx: Math.cos(ang) * speed,
          vy: Math.sin(ang) * speed,
          size: 1.5 + Math.random() * 3.2,
          alpha: 0.95,
          decay: 0.016 + Math.random() * 0.018,
          color: i % 3 === 0 ? "#ffffff" : hexColor
        });
      }
      fpsGovernor.wake("pop", performance.now());
    }
    function renderFx(nowSec) {
      const { w, h, hub, bubbles, heroAnchor, panelLeftX } = state.layout;
      fxCtx.clearRect(0, 0, w, h);
      if (state.detailMix < 0.75 && !state.isLightTheme && state.topology === "orbital-cluster") {
        const bLeft = bubbles.find((b) => b.slot === 1);
        if (bLeft && bLeft.r > 8) {
          const tx = nowSec * 0.24 % 1;
          const bx = tx * bLeft.x;
          const startY = hub.y + Math.min(h, 600) * 0.04;
          const curveY = startY + (bLeft.y - startY) * Math.pow(Math.max(tx, 1e-4), 1.35) - Math.sin(tx * 5.2 - nowSec * 1.1) * 14 * (1 - tx);
          const g = fxCtx.createRadialGradient(bx, curveY, 1, bx, curveY, 20 + state.audio.smoothLevel * 10);
          g.addColorStop(0, `rgba(220,252,255,${0.95 * (1 - state.detailMix)})`);
          g.addColorStop(0.32, `rgba(56,212,255,${0.55 * (1 - state.detailMix)})`);
          g.addColorStop(1, "rgba(56,212,255,0)");
          fxCtx.fillStyle = g;
          fxCtx.beginPath();
          fxCtx.arc(bx, curveY, 20 + state.audio.smoothLevel * 10, 0, Math.PI * 2);
          fxCtx.fill();
        }
      }
      if (state.detailMix > 0.25 && w >= 820) {
        const bHero = getBubble(state.detailBubbleId);
        const colHex = bHero ? bHero.colorHex : "#2ef2b8";
        const xStart = heroAnchor.x + heroAnchor.r * 0.85;
        const xEnd = panelLeftX + 12;
        for (let k = 0; k < 2; k++) {
          const t = (nowSec * (0.48 + state.bridgePulse * 0.35) + k * 0.5) % 1;
          const bx = lerp(xStart, xEnd, t);
          const by = heroAnchor.y - Math.sin(t * 6.28 - nowSec * 3) * 11 * Math.sin(t * Math.PI);
          const alpha = Math.sin(t * Math.PI) * state.detailMix;
          fxCtx.save();
          fxCtx.globalAlpha = alpha;
          fxCtx.fillStyle = "#ffffff";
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
      fxCtx.fillStyle = state.isLightTheme ? "#f5f3ee" : "#05060c";
      fxCtx.fillRect(0, 0, w, h);
      bubbles.forEach((b) => {
        if (b.r < 2) return;
        const [cr, cg, cb] = b.color.map((v) => Math.round(v * 255));
        const g = fxCtx.createRadialGradient(b.x, b.y, b.r * 0.15, b.x, b.y, b.r * 1.25);
        g.addColorStop(0, "rgba(12,16,30,0.85)");
        g.addColorStop(0.75, `rgba(${cr},${cg},${cb},0.35)`);
        g.addColorStop(1, `rgba(${cr},${cg},${cb},0)`);
        fxCtx.fillStyle = g;
        fxCtx.beginPath();
        fxCtx.arc(b.x, b.y, b.r * 1.25, 0, Math.PI * 2);
        fxCtx.fill();
      });
      if (hub.r > 4) {
        const hg = fxCtx.createRadialGradient(hub.x, hub.y, 4, hub.x, hub.y, hub.r * 1.3);
        hg.addColorStop(0, "rgba(20,30,52,0.9)");
        hg.addColorStop(0.7, "rgba(56,189,248,0.4)");
        hg.addColorStop(1, "rgba(56,189,248,0)");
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
      const cards = genBody.querySelectorAll(".board-card");
      if (!cards.length) return;
      const bodyRect = genBody.getBoundingClientRect();
      const k = Math.min(1, (state.detailMix - 0.5) / 0.5);
      const sx = state.layout.panelLeftX + 10;
      const sy = state.layout.heroAnchor.y;
      const t = nowMs / 1e3;
      const ctx = fxCtx;
      ctx.save();
      if (!state.isLightTheme) ctx.globalCompositeOperation = "lighter";
      cards.forEach((card, i) => {
        const r = card.getBoundingClientRect();
        if (r.bottom < bodyRect.top + 10 || r.top > bodyRect.bottom - 20) return;
        const tx = r.left + 2;
        const ty = r.top + Math.min(r.height / 2, 34);
        const hot = card.matches(":hover") || card.classList.contains("dragging") || card.classList.contains("is-live");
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
        ctx.fillStyle = state.isLightTheme ? b.colorHex : "#ffffff";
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
      ctx.globalCompositeOperation = "lighter";
      ctx.lineCap = "round";
      ctx.strokeStyle = "#fb7185";
      ctx.shadowColor = "#f43f5e";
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
      const off = document.createElement("canvas");
      const octx = off.getContext("2d");
      if (!octx) return;
      octx.font = font;
      const textW = Math.ceil(octx.measureText(text).width);
      const pad = 6;
      off.width = Math.max(1, Math.min(textW + pad * 2, 1600));
      off.height = Math.max(1, Math.ceil(rect.height || 36) + pad * 2);
      octx.font = font;
      octx.textBaseline = "middle";
      octx.fillStyle = "#fff";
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
          const j = Math.random() * (i + 1) | 0;
          [pts[i], pts[j]] = [pts[j], pts[i]];
        }
        pts = pts.slice(0, cap);
      }
      const left = rect.left + parseFloat(cs.paddingLeft || "0") - pad;
      const top = rect.top + rect.height / 2 - off.height / 2;
      const now = performance.now();
      const tg = thoughtTarget();
      pts.forEach(([px, py]) => {
        const sx = left + px;
        const sy = top + py;
        const nx = px / off.width;
        horizonState.thoughts.push({
          sx,
          sy,
          c1x: lerp(sx, tg.x, 0.3) + (Math.random() - 0.5) * 260,
          c1y: Math.min(sy, tg.y) - 40 - Math.random() * 170,
          ox: (Math.random() - 0.5) * 34,
          oy: (Math.random() - 0.5) * 34,
          t0: now + 140 + nx * 260 + Math.random() * 80,
          dur: 640 + Math.random() * 380,
          size: 0.7 + Math.random() * 1.2,
          color: HZ_PALETTE[Math.random() * HZ_PALETTE.length | 0]
        });
      });
      fpsGovernor.wake("thought", now);
      setTimeout(() => {
        const t2 = thoughtTarget();
        state.popShockwaves.push({ x: t2.x, y: t2.y, r: 10, alpha: 0.7, color: "#7dfce0" });
        fpsGovernor.wake("shockwave", performance.now());
      }, 1020);
    }
    function renderThoughts(nowMs) {
      const arr = horizonState.thoughts;
      if (!arr.length) return;
      const tg = thoughtTarget();
      const ctx = fxCtx;
      ctx.save();
      if (!state.isLightTheme) ctx.globalCompositeOperation = "lighter";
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
    function previewMarkup(kind, colorHex) {
      if (kind === "window") {
        return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-bars"><span class="pv-dot"></span><span class="pv-dot"></span><span class="pv-dot"></span></div>
        <div class="pv-line w90" style="background:linear-gradient(90deg, ${colorHex}88, rgba(255,255,255,0.16))"></div>
        <div class="pv-line w68"></div><div class="pv-line w52"></div></div>`;
      }
      if (kind === "search") {
        return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-row"><span class="pv-thumb"></span><div style="flex:1;display:flex;flex-direction:column;gap:4px;"><div class="pv-line w90"></div><div class="pv-line w68"></div></div></div>
        <div class="pv-line w90" style="opacity:0.55"></div></div>`;
      }
      if (kind === "graph") {
        return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-graph"><svg class="pv-spark" viewBox="0 0 60 22" fill="none"><path d="M2 16L13 11L21 15L32 7L42 13L58 6" stroke="${colorHex}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" opacity="0.9"/></svg>
        <span class="pv-play"><svg width="8" height="8" viewBox="0 0 24 24" fill="currentColor"><polygon points="7 4 20 12 7 20 7 4"/></svg></span></div></div>`;
      }
      if (kind === "list") {
        return `<div class="bubble-preview" aria-hidden="true">
        <div class="pv-row"><span class="pv-dot" style="width:5px;height:5px;background:${colorHex}"></span><div class="pv-line w90"></div></div>
        <div class="pv-row"><span class="pv-dot" style="width:5px;height:5px;background:${colorHex}aa"></span><div class="pv-line w68"></div></div></div>`;
      }
      return "";
    }
    function rebuildBubbleNodes() {
      bubblesLayer.innerHTML = "";
      bubbleEls.clear();
      currentRoom().bubbles.forEach((b) => {
        const el2 = document.createElement("div");
        el2.className = "bubble-node" + (b.popped ? " popped" : "");
        el2.setAttribute("role", "button");
        el2.setAttribute("tabindex", "0");
        el2.dataset.id = b.id;
        el2.innerHTML = `
        ${b.isEmpty ? "" : `<button type="button" class="bubble-pop-btn" title="Fai scoppiare" aria-label="Fai scoppiare ${escapeHtml3(b.title)}">
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>
        </button>`}
        <div class="bubble-inner">
          ${ICONS[b.icon] || ICONS.sparkles}
          <div class="bubble-title">${escapeHtml3(b.title)}</div>
          <div class="bubble-status">
            ${b.isEmpty ? "" : `<span class="bubble-status-dot" style="background:${b.colorHex};box-shadow:0 0 8px ${b.colorHex}"></span>`}
            <span>${escapeHtml3(b.statusLabel)}</span>
          </div>
          ${b.isEmpty ? "" : `<span class="bubble-focus-chip">${usageRing(b.progress, 13, 2, b.colorHex)}${Math.round(b.progress * 100)}%</span>`}
          ${previewMarkup(b.preview, b.colorHex)}
        </div>`;
        const popBtn = el2.querySelector(".bubble-pop-btn");
        if (popBtn) {
          popBtn.addEventListener("pointerdown", (e) => e.stopPropagation());
          popBtn.addEventListener("click", (e) => {
            e.stopPropagation();
            popBubble(b.id);
          });
        }
        el2.addEventListener("pointerdown", (e) => {
          if (e.button !== 0) return;
          fpsGovernor.wake("pointerdown", performance.now());
          if (state.detailTargetMix > 0.5) {
            if (state.detailBubbleId === b.id) {
              popHold.active = true;
              popHold.id = b.id;
              popHold.start = performance.now();
              popHold.charge = 0;
              el2.setPointerCapture(e.pointerId);
            }
            return;
          }
          state.draggingId = b.id;
          state.dragStart = { x: e.clientX, y: e.clientY };
          state.dragMoved = false;
          const spring = state.dragOffsetsBySlot[b.slot];
          state.dragOffset = { x: spring.x, y: spring.y };
          el2.setPointerCapture(e.pointerId);
        });
        el2.addEventListener("pointermove", (e) => {
          if (state.draggingId !== b.id) return;
          const dx = e.clientX - state.dragStart.x;
          const dy = e.clientY - state.dragStart.y;
          if (Math.hypot(dx, dy) > 6) state.dragMoved = true;
          const spring = state.dragOffsetsBySlot[b.slot];
          const maxPull = 62;
          const dist = Math.hypot(dx, dy);
          const damp = dist > maxPull ? maxPull + (dist - maxPull) * 0.22 : dist;
          const f = dist > 1e-3 ? damp / dist : 0;
          spring.x = state.dragOffset.x + dx * f * 0.72;
          spring.y = state.dragOffset.y + dy * f * 0.72;
          spring.vx = 0;
          spring.vy = 0;
        });
        el2.addEventListener("pointerup", () => {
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
            showWhisper("Scrivi o d\xEC il nome della nuova bolla\u2026");
          } else if (state.detailBubbleId !== b.id) {
            enterDetailMode(b.id);
          }
        });
        el2.addEventListener("mouseenter", () => {
          state.hoveredBubbleId = b.id;
          fpsGovernor.wake("hover", performance.now());
        });
        el2.addEventListener("mouseleave", () => {
          if (state.hoveredBubbleId === b.id) state.hoveredBubbleId = null;
        });
        el2.addEventListener("keydown", (e) => {
          if (e.key === "Enter") {
            if (b.isEmpty) omniInputEl.focus();
            else enterDetailMode(b.id);
          }
        });
        bubblesLayer.appendChild(el2);
        bubbleEls.set(b.id, el2);
      });
    }
    function renderHud() {
      const room = currentRoom();
      document.getElementById("live-title").textContent = room.liveTitle;
      document.getElementById("live-sub").textContent = room.liveSub;
      document.getElementById("callout-text").innerHTML = room.callout.replace("\n", "<br />");
      document.getElementById("crumb-room").textContent = room.name;
      const inspCard = document.getElementById("inspiration-card");
      inspCard.classList.toggle("launched", room.inspiration.launched);
      document.getElementById("insp-title").textContent = room.inspiration.title;
      document.getElementById("insp-body").textContent = room.inspiration.body;
      document.getElementById("insp-btn-text").textContent = room.inspiration.launched ? "In corso in background \u2713" : room.inspiration.btn;
      roomPopover.innerHTML = "";
      Object.values(state.rooms).forEach((r) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "room-option" + (r.id === room.id ? " active" : "");
        btn.innerHTML = `<span>${escapeHtml3(r.name)}</span><span class="room-option-meta">${escapeHtml3(r.meta)}</span>`;
        btn.onclick = () => {
          switchRoom(r.id);
          roomPopover.classList.remove("open");
        };
        roomPopover.appendChild(btn);
      });
      const div = document.createElement("div");
      div.className = "popover-divider";
      roomPopover.appendChild(div);
      const filesBtn = document.createElement("button");
      filesBtn.type = "button";
      filesBtn.className = "room-option";
      filesBtn.innerHTML = `<span>File e Raccolta</span><span class="room-option-meta">Archivio</span>`;
      filesBtn.onclick = (e) => {
        e.stopPropagation();
        roomPopover.classList.remove("open");
        openStageAppInActiveBubble("app-files");
      };
      roomPopover.appendChild(filesBtn);
      const settingsBtn = document.createElement("button");
      settingsBtn.type = "button";
      settingsBtn.className = "room-option";
      settingsBtn.innerHTML = `<span>Impostazioni\u2026</span><span class="room-option-meta">\u2318,</span>`;
      settingsBtn.onclick = (e) => {
        e.stopPropagation();
        roomPopover.classList.remove("open");
        desktopSurfaces?.openSettings("appearance");
      };
      roomPopover.appendChild(settingsBtn);
      const sedBtn = document.getElementById("sediment-btn");
      const sedPop = document.getElementById("sediment-popover");
      if (state.sedimentBubbles.length > 0) {
        sedBtn.hidden = false;
        document.getElementById("sediment-label").textContent = `In archivio \xB7 ${state.sedimentBubbles.length}`;
        sedPop.innerHTML = state.sedimentBubbles.map(
          (sb) => `<button type="button" class="room-option" data-unarchive="${escapeHtml3(sb.bubble_id)}">
              <span>${escapeHtml3(sb.title)}</span><span class="room-option-meta">Richiama</span>
            </button>`
        ).join("");
      } else {
        sedBtn.hidden = true;
        sedPop.classList.remove("open");
      }
      document.getElementById("log-feed").innerHTML = state.log.slice(-20).map((e) => `<div class="log-entry ${e.role}"><span class="log-time">${e.time}</span>${escapeHtml3(e.text)}</div>`).join("");
    }
    function renderNetworkPopover() {
      if (!networkPopover) return;
      const c = state.connectivity;
      const wifiBtn = document.getElementById("wifi-top-btn");
      if (wifiBtn) wifiBtn.classList.toggle("is-muted", !c.wifi || c.airplane);
      networkPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>Connessioni</span>
        <span>${c.airplane ? "Modalit\xE0 aereo" : c.wifi ? "Online" : "Offline"}</span>
      </div>
      <div class="sys-row-list">
        <button type="button" class="sys-toggle-row ${c.wifi && !c.airplane ? "is-on" : ""}" data-net="wifi">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><circle cx="12" cy="20" r="1" fill="currentColor"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Wi-Fi</div>
              <div class="sys-row-sub">${c.wifi && !c.airplane ? "Casa Fibra \xB7 Connesso" : "Disattivato"}</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.wifi && !c.airplane ? "Attivo" : "Spento"}</span>
        </button>

        <button type="button" class="sys-toggle-row ${c.bluetooth && !c.airplane ? "is-on" : ""}" data-net="bluetooth">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polyline points="6.5 6.5 17.5 17.5 12 23 12 1 17.5 6.5 6.5 17.5"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Bluetooth</div>
              <div class="sys-row-sub">${c.bluetooth && !c.airplane ? "Cuffie &amp; Tastiera collegati" : "Disattivato"}</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.bluetooth && !c.airplane ? "2 attivi" : "Spento"}</span>
        </button>

        <button type="button" class="sys-toggle-row ${c.hotspot && !c.airplane ? "is-on" : ""}" data-net="hotspot">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Hotspot personale</div>
              <div class="sys-row-sub">${c.hotspot && !c.airplane ? "Condiviso dal telefono" : "Pronto su richiesta"}</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.hotspot && !c.airplane ? "Attivo" : "Auto"}</span>
        </button>

        <button type="button" class="sys-toggle-row ${c.airplane ? "is-on" : ""}" data-net="airplane">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M17.8 19.2 16 11l3.5-3.5C21 6 21.5 4 21 3c-1-.5-3 0-4.5 1.5L13 8 4.8 6.2c-.5-.1-.9.1-1.1.5l-.3.5c-.2.5-.1 1 .3 1.3L9 12l-2 3H4l-1 1 3 2 2 3 1-1v-3l3-2 3.5 5.3c.3.4.8.5 1.3.3l.5-.2c.4-.3.6-.7.5-1.2z"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Modalit\xE0 aereo</div>
              <div class="sys-row-sub">Sospende tutte le radio</div>
            </div>
          </div>
          <span class="sys-pill-state">${c.airplane ? "Attiva" : "Spenta"}</span>
        </button>
      </div>
    `;
      networkPopover.querySelectorAll("[data-net]").forEach((el2) => {
        el2.onclick = () => {
          const k = el2.dataset.net;
          if (k === "airplane") {
            c.airplane = !c.airplane;
          } else {
            if (c.airplane) c.airplane = false;
            c[k] = !c[k];
          }
          renderNetworkPopover();
        };
      });
    }
    function renderDevicesPopover() {
      if (!devicesPopover) return;
      const activeBubbles = (state.snapshot?.bubbles || []).filter(
        (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
      );
      const pip = document.getElementById("devices-pip");
      if (pip) pip.hidden = activeBubbles.length === 0;
      devicesPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>I tuoi dispositivi</span>
        <span>Sincronizzati</span>
      </div>
      <div class="sys-row-list">
        <div class="sys-device-row">
          <div class="sys-row-main">
            <span class="sys-row-icon" style="color:#7dfce0;background:rgba(46,242,184,0.16);">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="3" width="20" height="14" rx="2.5"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Questo computer</div>
              <div class="sys-row-sub">In uso ora</div>
            </div>
          </div>
          <span class="sys-pill-state" style="color:#7dfce0;">Attivo</span>
        </div>
        <div class="sys-device-row">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="2" width="14" height="20" rx="2.5"/><line x1="12" y1="18" x2="12.01" y2="18"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Telefono</div>
              <div class="sys-row-sub">Note vocali e notifiche condivise</div>
            </div>
          </div>
          <span class="sys-pill-state">Vicino</span>
        </div>
        <div class="sys-device-row">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9m16 0H4m16 0 1.28 2.55a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45L4 16"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Portatile studio</div>
              <div class="sys-row-sub">File sincronizzati</div>
            </div>
          </div>
          <span class="sys-pill-state">Standby</span>
        </div>
      </div>

      <div class="sys-pop-label" style="margin-top:4px;">
        <span>Bolle con accesso attivo</span>
        <span>${activeBubbles.length}</span>
      </div>
      ${activeBubbles.length ? activeBubbles.slice(0, 3).map(
        (b) => `<div style="display:flex;justify-content:space-between;align-items:center;font-size:11.5px;padding:6px 9px;border-radius:9px;background:rgba(255,255,255,0.04);">
                    <span>${escapeHtml3(b.title)}</span>
                    <span style="color:var(--text-muted);font-size:10.5px;">In esecuzione</span>
                  </div>`
      ).join("") : '<div style="font-size:11.5px;color:var(--text-secondary);">Nessun accesso automatico in corso.</div>'}
      <button type="button" class="btn btn-pop" id="panic-revoke-btn" style="justify-content:center;width:100%;">
        Sospendi accessi automatici
      </button>
    `;
      const btn = devicesPopover.querySelector("#panic-revoke-btn");
      if (btn) {
        btn.onclick = () => {
          devicesPopover.classList.remove("open");
          showToast("Accessi automatici sospesi");
        };
      }
    }
    function renderAudioPopover() {
      if (!audioPopover) return;
      const s = state.sound;
      const audioBtn = document.getElementById("audio-top-btn");
      if (audioBtn) audioBtn.classList.toggle("is-muted", s.muted || s.volume === 0);
      audioPopover.innerHTML = `
      <div class="sys-pop-label">
        <span>Audio</span>
        <span id="audio-vol-label">${s.muted ? "Muto" : `${s.volume}%`}</span>
      </div>
      <input type="range" min="0" max="100" value="${s.muted ? 0 : s.volume}" class="sys-slider" id="audio-vol-slider" aria-label="Volume" />
      <div class="sys-row-list" style="margin-top:2px;">
        <button type="button" class="sys-toggle-row ${s.output === "speakers" ? "is-on" : ""}" data-out="speakers">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Altoparlanti computer</div>
              <div class="sys-row-sub">Audio integrato</div>
            </div>
          </div>
          <span class="sys-pill-state">${s.output === "speakers" ? "In uso" : ""}</span>
        </button>
        <button type="button" class="sys-toggle-row ${s.output === "headphones" ? "is-on" : ""}" data-out="headphones">
          <div class="sys-row-main">
            <span class="sys-row-icon">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z"/></svg>
            </span>
            <div>
              <div class="sys-row-title">Cuffie wireless</div>
              <div class="sys-row-sub">Bluetooth</div>
            </div>
          </div>
          <span class="sys-pill-state">${s.output === "headphones" ? "In uso" : ""}</span>
        </button>
      </div>
      ${desktopStore.media.playing || desktopStore.media.pipActive ? `<div class="popover-divider"></div>
             <div class="sys-device-row">
               <div style="min-width:0;">
                 <div class="sys-row-title" style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${escapeHtml3(
        desktopStore.media.customTitle || (MEDIA_CATALOG.find((m) => m.id === desktopStore.media.activeVideoId) || MEDIA_CATALOG[0]).title
      )}</div>
                 <div class="sys-row-sub">In riproduzione \xB7 Media</div>
               </div>
               <button type="button" class="btn" id="audio-media-toggle" style="padding:4px 9px;font-size:11px;">${desktopStore.media.playing ? "\u275A\u275A" : "\u25B6"}</button>
             </div>` : ""}
    `;
      const slider = audioPopover.querySelector("#audio-vol-slider");
      if (slider) {
        slider.oninput = () => {
          s.volume = Number(slider.value);
          s.muted = s.volume === 0;
          const lbl = audioPopover.querySelector("#audio-vol-label");
          if (lbl) lbl.textContent = s.muted ? "Muto" : `${s.volume}%`;
          if (audioBtn) audioBtn.classList.toggle("is-muted", s.muted);
        };
      }
      audioPopover.querySelectorAll("[data-out]").forEach((el2) => {
        el2.onclick = () => {
          s.output = el2.dataset.out;
          renderAudioPopover();
        };
      });
      const mediaTog = audioPopover.querySelector("#audio-media-toggle");
      if (mediaTog) {
        mediaTog.onclick = () => {
          desktopStore.media.playing = !desktopStore.media.playing;
          renderAudioPopover();
        };
      }
    }
    async function applyUiAdaptation(patch, reason) {
      try {
        await rpc.call("minosd.ui.adapt", { patch, reason });
        showToast("Aspetto aggiornato", () => rpc.call("minosd.ui.rollback", {}));
      } catch (err) {
        showToast(`Bloccato dai Guardrail: ${err.message}`);
      }
    }
    async function resetOriginalOrganicUi() {
      await rpc.call("minosd.ui.reset", { reason: "Ripristino Organic Focus originale" }).catch(() => {
      });
      document.documentElement.style.setProperty("--bg-void", "#05060c");
      state.bgCustomVec = [0.02, 0.024, 0.047];
      state.shaderPresetIdx = 0;
      state.isLightTheme = 0;
      state.topology = "orbital-cluster";
      showToast("Aspetto originale ripristinato");
    }
    function renderGlobalApprovals() {
      const slot = document.getElementById("global-approval-slot");
      if (!slot) return;
      const pending = (state.snapshot?.approvals || []).filter((a) => a.status === "pending");
      if (pending.length === 0 || state.detailTargetMix > 0.5) {
        slot.innerHTML = "";
        return;
      }
      if (pluginCtx.genUi?.renderApprovalBanner) {
        pluginCtx.genUi.renderApprovalBanner({
          container: slot,
          approvals: pending,
          rpc: rpcCallable
        });
      }
    }
    const TAB_META = {
      todo: { label: "Task", eyebrow: "Task \xB7 cose che sto seguendo per te" },
      emails: { label: "Email", eyebrow: "Vista aperta \xB7 messaggi unificati" },
      chart: { label: "Grafico", eyebrow: "Vista aperta \xB7 grafico generato" },
      pdf: { label: "PDF", eyebrow: "Vista aperta \xB7 modifica al volo" },
      terminal: { label: ">_ Shell", eyebrow: "Hood Latch \xB7 terminale PTY nella bolla" },
      trace: { label: "\u25C8 Trace", eyebrow: "Hood Latch \xB7 traccia sessione & cambio harness" },
      ...DOCKED_TAB_META
    };
    const GHOST_LABEL = {
      emails: "\u2709  Ultime email",
      chart: "\u2197  Fammi un grafico",
      pdf: "\u25A4  Apri il PDF allegato"
    };
    function ensureTabs(b) {
      if (!b.openTabs) b.openTabs = ["todo"];
      if (!b.customTabs) b.customTabs = {};
      if (!b.mcpLenses) b.mcpLenses = {};
      if (!b.boardOrder) b.boardOrder = {};
    }
    function tabAvailable(b, id) {
      if (id === "todo" || id === "terminal" || id === "trace" || DOCKED_VIEW_IDS.has(id)) return true;
      if (id.startsWith("custom-")) return Boolean(b.customTabs?.[id]);
      if (id.startsWith("mcp-")) return Boolean(b.mcpLenses?.[id]);
      return Boolean(b[id]);
    }
    function openTab(b, id) {
      ensureTabs(b);
      if (!tabAvailable(b, id)) id = "todo";
      if (!b.openTabs.includes(id)) {
        b.openTabs.push(id);
        state.freshTab = id;
      }
      state.detailViewId = id;
      state.boardEnter = true;
      state.bridgePulse = 1;
    }
    function closeTab(b, id) {
      if (id === "todo") return;
      teardownInteractiveLens();
      b.openTabs = b.openTabs.filter((t) => t !== id);
      if (b.customTabs?.[id]) delete b.customTabs[id];
      if (b.mcpLenses?.[id]) {
        const lensId = b.mcpLenses[id].lens_id;
        delete b.mcpLenses[id];
        rpc.call("minosd.lens.close", { lens_id: lensId }).catch(() => {
        });
      }
      if (state.detailViewId === id) {
        state.detailViewId = b.openTabs[b.openTabs.length - 1] || "todo";
        state.boardEnter = true;
      }
      renderGenerativePanel();
    }
    function tabLabel(b, id) {
      if (id.startsWith("custom-")) return b.customTabs[id]?.short || "Vista";
      if (id.startsWith("mcp-")) return b.mcpLenses[id]?.title || "App";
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
      const xAt = (i) => padL + i / (labels.length - 1) * (W - padL - padR);
      const yAt = (v) => padT + (1 - v / maxVal) * (H - padT - padB);
      const pathFor = (arr) => arr.map((v, i) => `${i === 0 ? "M" : "L"}${xAt(i).toFixed(1)},${yAt(v).toFixed(1)}`).join(" ");
      const areaFor = (arr) => `${pathFor(arr)} L${xAt(arr.length - 1).toFixed(1)},${H - padB} L${xAt(0).toFixed(1)},${H - padB} Z`;
      return `<svg class="chart-svg" viewBox="0 0 ${W} ${H}" style="height:200px">
      <defs>
        <linearGradient id="gradA" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="${seriesA.color}" stop-opacity="0.34"/>
          <stop offset="100%" stop-color="${seriesA.color}" stop-opacity="0"/>
        </linearGradient>
      </defs>
      ${[0, 0.5, 1].map((f) => {
        const y = padT + f * (H - padT - padB);
        return `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 4"/>
                  <text x="0" y="${y + 4}" fill="rgba(180,196,228,0.55)" font-size="10">${Math.round(maxVal * (1 - f))}</text>`;
      }).join("")}
      <path d="${areaFor(seriesA.data)}" fill="url(#gradA)"/>
      <path d="${pathFor(seriesB.data)}" fill="none" stroke="${seriesB.color}" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" stroke-dasharray="5 5" opacity="0.88"/>
      <path d="${pathFor(seriesA.data)}" fill="none" stroke="${seriesA.color}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" style="filter:drop-shadow(0 0 8px ${seriesA.color})"/>
      ${seriesA.data.map((v, i) => `<circle cx="${xAt(i)}" cy="${yAt(v)}" r="4.2" fill="#091020" stroke="${seriesA.color}" stroke-width="2.2"/>`).join("")}
      ${labels.map((lb, i) => `<text x="${xAt(i)}" y="${H - 4}" text-anchor="middle" fill="rgba(200,214,240,0.65)" font-size="10.5">${escapeHtml3(lb)}</text>`).join("")}
    </svg>`;
    }
    function buildBoard(b, view) {
      const cards = [];
      const head = {
        eyebrow: TAB_META[view]?.eyebrow || "Vista generata al volo",
        title: b.title,
        subtitle: b.summary
      };
      const daemonBubbleId = b.daemonId || b.id;
      const pendingApprovals = (state.snapshot?.approvals || []).filter(
        (a) => a.status === "pending" && (a.bubble_id === daemonBubbleId || a.bubble_id === b.id)
      );
      pendingApprovals.forEach((ap) => {
        cards.push({
          id: `ap-${ap.approval_id}`,
          span: 2,
          cls: "card-approval card-interactive",
          html: `<div class="card-label" style="color:#fbbf24;">Conferma richiesta \xB7 ${escapeHtml3(ap.tool_name || "azione")}</div>
          <div style="font-size:14px;font-weight:560;margin-top:4px;">${escapeHtml3(ap.title)}</div>
          <div style="font-size:12.5px;color:var(--text-secondary);margin-top:4px;">${escapeHtml3(ap.summary)}</div>
          <div class="draft-actions" style="margin-top:10px;">
            <button type="button" class="btn btn-primary" data-approve="${escapeHtml3(ap.approval_id)}" data-token="${escapeHtml3(ap.confirm_token || "")}" data-decision="allow_once">Consenti ora</button>
            <button type="button" class="btn" data-approve="${escapeHtml3(ap.approval_id)}" data-token="${escapeHtml3(ap.confirm_token || "")}" data-decision="allow_for_lease">Consenti per la sessione</button>
            <button type="button" class="btn btn-pop" data-approve="${escapeHtml3(ap.approval_id)}" data-token="${escapeHtml3(ap.confirm_token || "")}" data-decision="deny">Rifiuta</button>
          </div>`
        });
      });
      if (view === "emails" && b.emails) {
        const selected = b.emails.find((e) => e.id === state.selectedMailId) || b.emails[0];
        head.title = `Ultime email \xB7 ${b.title}`;
        head.subtitle = `${b.emails.length} conversazioni trovate tra Mail e Teams \u2014 nessuna app da aprire.`;
        b.emails.forEach(
          (m) => cards.push({
            id: m.id,
            span: 1,
            cls: `card-mail ${selected.id === m.id ? "selected" : ""}`,
            data: `data-mail="${escapeHtml3(m.id)}"`,
            html: `<div class="mail-top">
              <div class="mail-sender-row">${m.unread ? '<span class="unread-dot"></span>' : ""}<span>${escapeHtml3(m.sender)}</span></div>
              <span class="source-tag">${escapeHtml3(m.source)}</span>
            </div>
            <div class="mail-subject">${escapeHtml3(m.subject)}</div>
            <div class="mail-snippet">${escapeHtml3(m.snippet)}</div>`
          })
        );
        cards.push({
          id: "draft",
          span: 2,
          cls: "card-draft",
          html: `<div class="card-label">Bozza pronta per ${escapeHtml3(selected.sender)}</div>
          <div style="font-size:13.5px;line-height:1.5;">${escapeHtml3(selected.draft)}</div>
          <div class="draft-actions">
            <button type="button" class="btn btn-primary" data-action="send-draft">Invia ora</button>
            ${b.pdf ? '<button type="button" class="btn" data-open="pdf">Apri PDF allegato</button>' : ""}
            ${b.chart ? '<button type="button" class="btn" data-open="chart">Mostra grafico</button>' : ""}
          </div>`
        });
      } else if (view === "chart" && b.chart) {
        const { seriesA, seriesB, unit } = b.chart;
        const diff = Math.abs(seriesA.data[seriesA.data.length - 1] - seriesB.data[seriesB.data.length - 1]);
        head.title = b.chart.title;
        head.subtitle = b.chart.subtitle;
        cards.push({
          id: "chart",
          span: 2,
          cls: "card-chart",
          html: `<div class="chart-head">
            <div style="display:flex;gap:16px;font-size:12px;">
              <span style="display:inline-flex;align-items:center;gap:6px;"><span style="width:9px;height:9px;border-radius:50%;background:${seriesA.color};box-shadow:0 0 8px ${seriesA.color};"></span>${escapeHtml3(seriesA.name)}</span>
              <span style="display:inline-flex;align-items:center;gap:6px;"><span style="width:9px;height:9px;border-radius:50%;background:${seriesB.color};box-shadow:0 0 8px ${seriesB.color};"></span>${escapeHtml3(seriesB.name)}</span>
            </div>
            <span class="source-tag">Live \xB7 ${escapeHtml3(unit)}</span>
          </div>
          ${chartSvg(b.chart)}`
        });
        cards.push({
          id: "insight",
          span: 1,
          cls: "",
          html: `<div class="card-label">Cosa noto</div>
          <div style="font-size:13.5px;line-height:1.45;margin-top:6px;">All\u2019ultimo punto c\u2019\xE8 una differenza di <strong style="color:${seriesA.color};">${diff} ${escapeHtml3(unit)}</strong> tra ${escapeHtml3(seriesA.name.toLowerCase())} e ${escapeHtml3(seriesB.name.toLowerCase())}.</div>`
        });
        cards.push({
          id: "attach",
          span: 1,
          cls: "card-ghost",
          html: `<div class="ghost-label">Usalo subito</div>
          <div class="ghost-chips">
            <button type="button" class="ghost-chip" data-action="attach-chart">Allega alla bozza</button>
            ${b.emails ? '<button type="button" class="ghost-chip" data-open="emails">Torna alle email</button>' : ""}
          </div>`
        });
      } else if (view === "pdf" && b.pdf) {
        head.title = b.pdf.filename;
        head.subtitle = state.pdfOpts.compress ? `Pronto per l\u2019invio \xB7 ${b.pdf.compressedSize}` : `Originale \xB7 ${b.pdf.size}`;
        cards.push({
          id: "paper",
          span: 1,
          cls: "card-paper",
          data: 'draggable="true" data-drag-file="file-budget-pdf"',
          html: `<div class="pdf-page">
            <div class="pdf-page-head"><span>${escapeHtml3(b.pdf.filename)}</span><span>${state.pdfOpts.dropPage ? "Pag. 1/3" : "Pag. 1/4"}</span></div>
            <div style="font-size:15px;font-weight:700;letter-spacing:-0.02em;margin:2px 0 4px;">Riepilogo voci</div>
            ${b.pdf.rows.map((r) => `<div class="pdf-row ${state.pdfOpts.highlight && r.highlight ? "highlighted" : ""}"><span>${escapeHtml3(r.label)}</span><strong>${escapeHtml3(r.val)}</strong></div>`).join("")}
            <div class="pdf-row total"><span>Totale</span><span>${escapeHtml3(b.pdf.total)}</span></div>
            ${state.pdfOpts.sign ? '<div class="pdf-signature">Carlo A. Venditti \u2014 Approvato</div>' : ""}
          </div>`
        });
        cards.push({
          id: "controls",
          span: 1,
          cls: "card-controls",
          html: `<div class="card-label" style="margin-bottom:2px;">Modifiche al volo</div>
          <button type="button" class="pdf-toggle ${state.pdfOpts.highlight ? "on" : ""}" data-pdf="highlight"><span>Evidenzia riga critica</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.compress ? "on" : ""}" data-pdf="compress"><span>Comprimi per email (\u221277%)</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.dropPage ? "on" : ""}" data-pdf="dropPage"><span>Rimuovi pagina vuota</span><span class="toggle-dot"></span></button>
          <button type="button" class="pdf-toggle ${state.pdfOpts.sign ? "on" : ""}" data-pdf="sign"><span>Apponi firma rapida</span><span class="toggle-dot"></span></button>
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:6px;">
            <button type="button" class="btn btn-primary" data-action="open-pdfcraft" style="flex:1;justify-content:center;">Apri in PdfCraft</button>
            <button type="button" class="btn" data-action="copy-pdf-usb" style="justify-content:center;">\u2192 USB</button>
          </div>`
        });
      } else if (view.startsWith("custom-") && b.customTabs[view]) {
        const c = b.customTabs[view];
        head.eyebrow = "Vista generata al volo";
        head.title = c.title;
        head.subtitle = `Creata dentro ${b.title}, senza aprire nessuna app.`;
        cards.push({ id: "answer", span: 2, cls: "", html: c.html });
      } else {
        const todos = b.todos || [];
        const doneCount = todos.filter((t) => t.done).length;
        const firstOpen = todos.find((t) => !t.done);
        head.title = b.title;
        cards.push({
          id: "pulse",
          span: 2,
          cls: "card-pulse",
          html: `<div class="pulse-row">
            <span class="pulse-ring">${usageRing(b.progress, 30, 3, b.colorHex)}<span class="pulse-stat"><em>${Math.round(b.progress * 100)}%</em>completato</span></span>
            <span class="pulse-sep"></span>
            <span class="pulse-stat"><em>${doneCount}/${todos.length}</em>task chiusi</span>
          </div>`
        });
        todos.forEach((t) => {
          const st = t.done ? "done" : t === firstOpen ? "live" : "queued";
          const label = { done: "Fatto", live: "In corso", queued: "In coda" }[st];
          const tp = t.done ? 1 : t.progress ?? 0.35;
          cards.push({
            id: t.id,
            span: 1,
            cls: `card-task is-${st}`,
            html: `<div class="task-state"><span class="state-dot"></span>${label}</div>
            <div class="task-title">${escapeHtml3(t.title)}</div>
            <div class="task-meta">${escapeHtml3(t.meta)}</div>
            <button type="button" class="task-ring" data-toggle="${escapeHtml3(t.id)}" aria-label="Segna come fatto" title="${t.done ? "Riapri" : "Segna come fatto"}">
              ${t.done ? "" : `<span>${Math.round(tp * 100)}%</span>`}
              <span class="ring-wrap">${usageRing(tp, 26, 2.8)}${t.done ? '<span class="ring-tick">\u2713</span>' : ""}</span>
            </button>`
          });
        });
        if (!todos.length) {
          cards.push({
            id: "empty",
            span: 2,
            cls: "card-ghost",
            html: '<div class="ghost-label">Niente da seguire qui</div><div style="font-size:13px;color:var(--text-secondary);">Dimmi cosa vuoi che tenga d\u2019occhio.</div>'
          });
        }
        ensureTabs(b);
        const ghosts = ["emails", "chart", "pdf"].filter((id) => b[id] && !b.openTabs.includes(id));
        if (ghosts.length) {
          cards.push({
            id: "ghost",
            span: 2,
            cls: "card-ghost",
            html: `<div class="ghost-label">Posso aprirti anche\u2026</div>
            <div class="ghost-chips">${ghosts.map((id) => `<button type="button" class="ghost-chip" data-open="${id}">${GHOST_LABEL[id]}</button>`).join("")}</div>`
          });
        }
      }
      return { head, cards };
    }
    function layoutBoard(b, view) {
      const canvas = document.getElementById("board-canvas");
      if (!canvas) return;
      const bw = canvas.clientWidth;
      const gap = 18;
      const cols = bw >= 560 ? 2 : 1;
      const colW = cols === 2 ? (bw - gap) / 2 : bw;
      const colH = cols === 2 ? [0, 0] : [0];
      ensureTabs(b);
      const order = b.boardOrder[view] || [];
      const els = [...canvas.querySelectorAll(".board-card")];
      const rank = (el2) => {
        const k = order.indexOf(el2.dataset.card);
        return k < 0 ? 1e3 + els.indexOf(el2) : k;
      };
      els.sort((a, c) => rank(a) - rank(c));
      let maxBottom = 0;
      els.forEach((el2) => {
        const span = cols === 1 ? 1 : Number(el2.dataset.span || 1);
        const w = span === 2 ? bw : colW;
        el2.style.width = `${Math.round(w)}px`;
        const h = el2.offsetHeight;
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
        el2.style.left = `${Math.round(x)}px`;
        el2.style.top = `${Math.round(y)}px`;
        maxBottom = Math.max(maxBottom, y + h);
      });
      canvas.style.height = `${Math.round(maxBottom + 30)}px`;
    }
    function teardownInteractiveLens() {
      if (typeof state.activeInteractiveCleanup === "function") {
        try {
          state.activeInteractiveCleanup();
        } catch {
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
        state.detailViewId = "todo";
      }
      const view = state.detailViewId;
      genPanel.style.setProperty("--gen-accent", b.colorHex);
      genPanel.style.setProperty("--gen-border", `${b.colorHex}5a`);
      genPanel.style.setProperty("--gen-glow", `${b.colorHex}2e`);
      document.getElementById("crumb-bubble").textContent = b.title;
      const showKeys = state.lensNavStyle === "keybind-tabs";
      genTabs.innerHTML = state.lensNavStyle === "minimal-breadcrumbs" ? "" : b.openTabs.map(
        (id, idx) => `
          <button type="button" class="lens ${id === view ? "active" : ""} ${id === state.freshTab ? "fresh" : ""}" data-tab="${escapeHtml3(id)}">
            <span class="lens-dot"></span>${showKeys ? `<span class="lens-keybadge">\u2325${idx + 1}</span>` : ""}${escapeHtml3(tabLabel(b, id))}${id !== "todo" ? `<span class="lens-x" data-close="${escapeHtml3(id)}" title="Chiudi vista">\xD7</span>` : ""}
          </button>`
      ).join("") + (b.openTabs.length === 1 ? '<span class="lens-hint">chiedi qualcosa e si apre una nuova vista</span>' : "");
      state.freshTab = null;
      if (DOCKED_VIEW_IDS.has(view) && desktopSurfaces) {
        teardownInteractiveLens();
        const meta = DOCKED_TAB_META[view] || { label: view, eyebrow: "Applicazione" };
        document.getElementById("gen-eyebrow-text").textContent = meta.eyebrow;
        document.getElementById("gen-title").textContent = meta.label;
        document.getElementById("gen-subtitle").textContent = `Aperta dentro ${b.title} \xB7 clicca \u2922 Tutto schermo per espandere.`;
        desktopSurfaces.renderDockedStage(view, genBody, currentRoom().id);
        desktopSurfaces.syncMediaPipOnViewChange();
        return;
      }
      const isInteractive = view === "terminal" || view === "trace" || view.startsWith("mcp-");
      const interactiveKey = `${b.id}::${view}`;
      if (isInteractive) {
        if (state.mountedInteractiveKey === interactiveKey) return;
        teardownInteractiveLens();
        const mcpLens = view.startsWith("mcp-") ? b.mcpLenses[view] : null;
        document.getElementById("gen-eyebrow-text").textContent = mcpLens ? "MCP App \xB7 superficie isolata SEP-1865" : TAB_META[view]?.eyebrow || "Hood Latch";
        document.getElementById("gen-title").textContent = mcpLens ? mcpLens.title : `${TAB_META[view]?.label} \xB7 ${b.title}`;
        document.getElementById("gen-subtitle").textContent = mcpLens ? `Eseguita in sandbox isolata (${mcpLens.spec?.mcp_server || "minos-genui"}).` : view === "terminal" ? "Sessione PTY persistente nella directory di lavoro della bolla." : "Eventi live trace.jsonl e selettore rapido harness.";
        genBody.innerHTML = `<div class="board-canvas" id="board-canvas">
        <div class="board-card card-interactive enter" data-card="${escapeHtml3(view)}" data-span="2" style="position:relative;width:100%;min-height:360px;"></div>
      </div>`;
        const mountCard = genBody.querySelector(".board-card");
        const daemonBubbleObj = {
          bubble_id: b.daemonId || b.id,
          room_id: currentRoom().id,
          title: b.title,
          focus_pct: b.focus,
          harness: b.harness || "claude-code"
        };
        if (mcpLens && pluginCtx.genUi?.renderLensSurface) {
          state.activeInteractiveCleanup = pluginCtx.genUi.renderLensSurface({
            container: mountCard,
            bubble: daemonBubbleObj,
            lens: mcpLens,
            snapshot: state.snapshot,
            rpc: rpcCallable,
            uiProfile: profileEngine.getProfile(),
            bubbleAccentHex: b.colorHex
          });
        } else if (view === "terminal" && pluginCtx.hoodLatch?.renderTerminalLens) {
          state.activeInteractiveCleanup = pluginCtx.hoodLatch.renderTerminalLens({
            container: mountCard,
            bubble: daemonBubbleObj,
            snapshot: state.snapshot,
            rpc: rpcCallable
          });
        } else if (view === "trace" && pluginCtx.hoodLatch?.renderTraceLens) {
          state.activeInteractiveCleanup = pluginCtx.hoodLatch.renderTraceLens({
            container: mountCard,
            bubble: daemonBubbleObj,
            snapshot: state.snapshot,
            rpc: rpcCallable
          });
        }
        state.mountedInteractiveKey = interactiveKey;
        return;
      }
      teardownInteractiveLens();
      const { head, cards } = buildBoard(b, view);
      document.getElementById("gen-eyebrow-text").textContent = head.eyebrow;
      document.getElementById("gen-title").textContent = head.title;
      document.getElementById("gen-subtitle").textContent = head.subtitle;
      const enter = state.boardEnter;
      state.boardEnter = false;
      genBody.innerHTML = `<div class="board-canvas" id="board-canvas">${cards.map(
        (c, i) => `
      <div class="board-card no-move ${c.cls || ""} ${enter ? "enter" : ""}" data-card="${escapeHtml3(c.id)}" data-span="${c.span || 1}" ${c.data || ""}
           style="--rot:0deg;--d:${i * 85}ms;--fd:${(6.4 + i % 3 * 1.4).toFixed(1)}s">${c.html}</div>`
      ).join("")}
    </div>`;
      if (enter) genBody.scrollTop = 0;
      layoutBoard(b, view);
      requestAnimationFrame(
        () => requestAnimationFrame(() => {
          genBody.querySelectorAll(".board-card.no-move").forEach((el2) => el2.classList.remove("no-move"));
        })
      );
    }
    function syncDomPositions() {
      const { bubbles, heroAnchor, w } = state.layout;
      bubbles.forEach((b) => {
        const el2 = bubbleEls.get(b.id);
        if (!el2) return;
        el2.classList.toggle("receded", Boolean(b.receded));
        el2.classList.toggle("hero-detail", state.detailMix > 0.35 && Boolean(b.isHero));
        const size = Math.max(36, Math.round(b.rawR * 1.88));
        el2.style.width = `${size}px`;
        el2.style.height = `${size}px`;
        el2.style.transform = `translate3d(${(b.x - size / 2).toFixed(1)}px, ${(b.y - size / 2).toFixed(1)}px, 0) scale(${Math.max(0.01, b.popScale).toFixed(3)})`;
        el2.style.opacity = b.popScale < 0.05 || b.receded ? "0" : "1";
        el2.style.pointerEvents = b.receded ? "none" : "";
        if (b.slot === 0 && state.detailMix < 0.3) {
          const calloutMul = lerp(0.96, 1, state.clusterMix);
          bubbleCallout.style.left = `${Math.round(b.x + b.r * calloutMul)}px`;
          bubbleCallout.style.top = `${Math.round(b.y - b.r * 0.96)}px`;
          bubbleCallout.style.opacity = b.popScale > 0.7 ? "" : "0";
        }
      });
      if (w >= 820) {
        heroDetailActions.style.left = `${Math.round(heroAnchor.x)}px`;
        heroDetailActions.style.top = `${Math.round(heroAnchor.y + heroAnchor.r + 40)}px`;
        const hb = bubbles.find((x) => x.isHero);
        if (hb) {
          const ringSize = Math.round((hb.r + 32) * 2);
          focusRingHitEl.style.width = `${ringSize}px`;
          focusRingHitEl.style.height = `${ringSize}px`;
          focusRingHitEl.style.transform = `translate3d(${(hb.x - ringSize / 2).toFixed(1)}px, ${(hb.y - ringSize / 2).toFixed(1)}px, 0)`;
        }
      }
    }
    function openStageAppInActiveBubble(viewId) {
      const cur = getBubble(state.detailBubbleId);
      const target = cur || currentRoom().bubbles.find((b) => !b.isEmpty && !b.popped && b.status === "active") || currentRoom().bubbles.find((b) => !b.isEmpty && !b.popped);
      if (!target) return;
      enterDetailMode(target.id, viewId);
    }
    function enterDetailMode(bubbleId, viewId = null) {
      const b = getBubble(bubbleId);
      if (!b || b.isEmpty || b.popped) return;
      state.detailBubbleId = b.id;
      openTab(b, viewId || "todo");
      state.detailTargetMix = 1;
      state.bridgePulse = 1;
      document.body.classList.add("mode-detail");
      document.getElementById("stream-popover").classList.remove("open");
      fpsGovernor.wake("enterDetail", performance.now());
      renderGlobalApprovals();
      renderGenerativePanel();
      desktopSurfaces?.syncMediaPipOnViewChange();
      rpc.call("minosd.bubble.focus", { bubble_id: b.daemonId || b.id }).catch(() => {
      });
    }
    function exitDetailMode() {
      teardownInteractiveLens();
      desktopSurfaces?.setFullStage(false);
      state.detailTargetMix = 0;
      document.body.classList.remove("mode-detail");
      desktopSurfaces?.syncMediaPipOnViewChange();
      fpsGovernor.wake("exitDetail", performance.now());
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
      genBody.addEventListener("dragstart", (e) => {
        const dragCard = e.target.closest("[data-drag-file]");
        if (dragCard) {
          e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
          e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
        }
      });
      desktopSurfaces = initDesktopSurfaces({
        desktopStore,
        getProfile: () => profileEngine.getProfile(),
        studioPresets: STUDIO_PRESETS,
        applyUiAdaptation,
        resetOriginalOrganicUi,
        rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
        canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
        getSnapshot: () => state.snapshot,
        openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
        getCurrentDetailView: () => state.detailViewId,
        isInDetailMode: () => state.detailTargetMix > 0.5,
        exitDetailToHub: () => exitDetailMode(),
        rerenderStage: () => {
          if (state.detailTargetMix > 0.5) renderGenerativePanel();
        },
        showToast,
        closeHostPopovers: () => {
          roomPopover.classList.remove("open");
          networkPopover?.classList.remove("open");
          devicesPopover?.classList.remove("open");
          audioPopover?.classList.remove("open");
          document.getElementById("stream-popover").classList.remove("open");
          document.getElementById("sediment-popover").classList.remove("open");
        },
        omniInputEl,
        submitAiPrompt: (p) => submitThought(p)
      });
      rebuildBubbleNodes();
      renderHud();
      spawnPopBurst(state.layout.w * 0.5, state.layout.h * 0.45, "#22d3ee");
      showWhisper(`Stanza: ${currentRoom().name}`);
      rpc.call("minosd.room.switch", { room_id: roomId }).catch(() => {
      });
    }
    function popBubble(id) {
      const room = currentRoom();
      const b = getBubble(id);
      if (!b || b.popped || b.isEmpty) return;
      const geom = state.layout.bubbles.find((g) => g.id === b.id);
      if (geom) spawnPopBurst(geom.x, geom.y, b.colorHex);
      const snapshot = room.bubbles.map((it) => ({
        id: it.id,
        popped: Boolean(it.popped),
        focus: it.focus,
        prevFocus: it.prevFocus,
        status: it.status,
        statusLabel: it.statusLabel
      }));
      state.lastPopped = { roomId: room.id, bubbleId: b.id, daemonId: b.daemonId || b.id, snapshot, liveSub: room.liveSub };
      b.popped = true;
      b.prevFocus = b.focus;
      b.focus = 0;
      const next = room.bubbles.find((x) => !x.popped && !x.isEmpty);
      if (next) {
        next.focus = Math.min(80, next.focus + (b.prevFocus || 15));
        room.bubbles.forEach((x) => {
          if (!x.isEmpty && !x.popped && x.id !== next.id && x.status === "active") {
            x.status = "background";
            x.statusLabel = "In background";
          }
        });
        next.status = "active";
        next.statusLabel = "Attivo";
        room.liveSub = `Passato a ${next.title}`;
      } else {
        room.liveSub = "Tutto chiuso \u2014 respiro libero";
      }
      if (state.detailBubbleId === b.id) exitDetailMode();
      genBody.addEventListener("dragstart", (e) => {
        const dragCard = e.target.closest("[data-drag-file]");
        if (dragCard) {
          e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
          e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
        }
      });
      desktopSurfaces = initDesktopSurfaces({
        desktopStore,
        getProfile: () => profileEngine.getProfile(),
        studioPresets: STUDIO_PRESETS,
        applyUiAdaptation,
        resetOriginalOrganicUi,
        rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
        canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
        getSnapshot: () => state.snapshot,
        openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
        getCurrentDetailView: () => state.detailViewId,
        isInDetailMode: () => state.detailTargetMix > 0.5,
        exitDetailToHub: () => exitDetailMode(),
        rerenderStage: () => {
          if (state.detailTargetMix > 0.5) renderGenerativePanel();
        },
        showToast,
        closeHostPopovers: () => {
          roomPopover.classList.remove("open");
          networkPopover?.classList.remove("open");
          devicesPopover?.classList.remove("open");
          audioPopover?.classList.remove("open");
          document.getElementById("stream-popover").classList.remove("open");
          document.getElementById("sediment-popover").classList.remove("open");
        },
        omniInputEl,
        submitAiPrompt: (p) => submitThought(p)
      });
      rebuildBubbleNodes();
      renderHud();
      addLog("system", `Bolla \u201C${b.title}\u201D scoppiata. Focus riassegnato.`);
      rpc.call("minosd.bubble.pop", { bubble_id: b.daemonId || b.id }).catch(() => {
      });
      showToast(`\u201C${b.title}\u201D chiusa`, () => restoreBubble(b.id, true));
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
            statusLabel: s.statusLabel
          });
        });
        room.liveSub = state.lastPopped.liveSub;
        state.lastPopped = null;
      } else {
        b.popped = false;
        b.focus = b.prevFocus || 20;
      }
      genBody.addEventListener("dragstart", (e) => {
        const dragCard = e.target.closest("[data-drag-file]");
        if (dragCard) {
          e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
          e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
        }
      });
      desktopSurfaces = initDesktopSurfaces({
        desktopStore,
        getProfile: () => profileEngine.getProfile(),
        studioPresets: STUDIO_PRESETS,
        applyUiAdaptation,
        resetOriginalOrganicUi,
        rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
        canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
        getSnapshot: () => state.snapshot,
        openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
        getCurrentDetailView: () => state.detailViewId,
        isInDetailMode: () => state.detailTargetMix > 0.5,
        exitDetailToHub: () => exitDetailMode(),
        rerenderStage: () => {
          if (state.detailTargetMix > 0.5) renderGenerativePanel();
        },
        showToast,
        closeHostPopovers: () => {
          roomPopover.classList.remove("open");
          networkPopover?.classList.remove("open");
          devicesPopover?.classList.remove("open");
          audioPopover?.classList.remove("open");
          document.getElementById("stream-popover").classList.remove("open");
          document.getElementById("sediment-popover").classList.remove("open");
        },
        omniInputEl,
        submitAiPrompt: (p) => submitThought(p)
      });
      rebuildBubbleNodes();
      renderHud();
      fpsGovernor.wake("restore", performance.now());
      rpc.call("minosd.bubble.restore", { bubble_id: daemonId }).catch(() => {
      });
      showToast(`\u201C${b.title}\u201D riaperta`);
    }
    function handleNaturalCommand(raw) {
      const text = raw.trim();
      if (!text) return;
      const lower = text.toLowerCase();
      addLog("user", `\u201C${text}\u201D`);
      const room = currentRoom();
      if (lower === "ripristina ui" || lower === "reset ui") {
        resetOriginalOrganicUi();
        return;
      }
      if (lower === "impostazioni" || lower.includes("personalizza aspetto")) {
        desktopSurfaces?.openSettings("appearance");
        return;
      }
      const uiIntent = parseNaturalUiIntent(text);
      if (uiIntent) {
        applyUiAdaptation(uiIntent.patch, uiIntent.reason);
        showWhisper("Aspetto adattato secondo le tue preferenze.");
        return;
      }
      const craftEditMsg = desktopSurfaces?.tryCoEditOpenCraftApp(text);
      if (craftEditMsg) {
        showWhisper(craftEditMsg);
        showToast(craftEditMsg);
        return;
      }
      if (/(youtube|guarda|video|riproduci)/i.test(lower)) {
        desktopStore.media.playing = true;
        desktopStore.media.pipActive = false;
        openStageAppInActiveBubble("app-youtube");
        showWhisper("Aperto player video con supporto Picture-in-Picture.");
        return;
      }
      if (/(calendario|agenda|appuntament|riunion|orario)/i.test(lower)) {
        openStageAppInActiveBubble("app-calendar");
        showWhisper("Aperta agenda e calendario.");
        return;
      }
      if (/(whatsapp|telegram|chiamat|telefono|chat)/i.test(lower)) {
        openStageAppInActiveBubble("app-comms");
        showWhisper("Aperte chat e chiamate sincronizzate dal telefono.");
        return;
      }
      if (/(chiavetta|usb)/i.test(lower)) {
        if (/(copia|metti|sposta)/i.test(lower)) {
          const fid = lower.includes("indexer") ? "file-fattura-indexer" : "file-budget-pdf";
          desktopSurfaces?.handleDropFileToUsb(fid);
          return;
        }
        desktopStore.filesFilter = "recent";
        desktopStore.filesSplitUsb = true;
        openStageAppInActiveBubble("app-files");
        showWhisper("Aperta Chiavetta USB affiancata ai tuoi file.");
        return;
      }
      if (/(wordcraft|scrivi documento|proposta)/i.test(lower)) {
        openStageAppInActiveBubble("app-wordcraft");
        return;
      }
      if (/(photocraft|ritocca|foto)/i.test(lower)) {
        openStageAppInActiveBubble("app-photocraft");
        return;
      }
      if (/(archivio|cartell|i miei file|raccolta)/i.test(lower)) {
        openStageAppInActiveBubble("app-files");
        return;
      }
      if (lower.includes("indietro") || lower.includes("home") || lower.includes("chiudi dettaglio") || lower.includes("torna")) {
        exitDetailMode();
        showWhisper("Tornato alla panoramica.");
        return;
      }
      if (lower.includes("lavoro") && room.id !== "lavoro") {
        switchRoom("lavoro");
        return;
      }
      if (lower.includes("personale") && room.id !== "personale") {
        switchRoom("personale");
        return;
      }
      if (lower.includes("workspace") && room.id !== "workspace") {
        switchRoom("workspace");
        return;
      }
      if (lower.includes("scoppi") || lower.includes("chiudi")) {
        const match = room.bubbles.find((b) => !b.isEmpty && !b.popped && (lower.includes(b.title.toLowerCase()) || b.title.includes("Davide") && lower.includes("davide"))) || getBubble(state.detailBubbleId) || room.bubbles.find((b) => b.status === "active" && !b.popped);
        if (match) {
          popBubble(match.id);
          return;
        }
      }
      if (lower.includes("email") || lower.includes("mail") || lower.includes("messagg")) {
        const cur = getBubble(state.detailBubbleId);
        const target = (cur && cur.emails ? cur : null) || room.bubbles.find((b) => !b.popped && b.emails) || room.bubbles[0];
        enterDetailMode(target.id, "emails");
        showWhisper("Aperto il flusso unificato di email e messaggi.");
        rpc.call("minosd.bubble.send", { bubble_id: target.daemonId || target.id, prompt: text }).catch(() => {
        });
        return;
      }
      if (lower.includes("pdf") || lower.includes("documento") || lower.includes("fattura") || lower.includes("comprimi")) {
        const curP = getBubble(state.detailBubbleId);
        const target = room.bubbles.find((b) => !b.popped && b.pdf && lower.includes(b.title.toLowerCase())) || (curP && curP.pdf ? curP : null) || room.bubbles.find((b) => !b.popped && b.pdf);
        if (target) {
          if (lower.includes("comprimi")) state.pdfOpts.compress = true;
          if (lower.includes("firma")) state.pdfOpts.sign = true;
          enterDetailMode(target.id, "pdf");
          showWhisper(`Aperto ${target.pdf.filename} pronto per modifiche al volo.`);
          rpc.call("minosd.bubble.send", { bubble_id: target.daemonId || target.id, prompt: text }).catch(() => {
          });
          return;
        }
      }
      if (lower.includes("grafico") || lower.includes("budget") || lower.includes("dati") || lower.includes("latenza")) {
        const curC = getBubble(state.detailBubbleId);
        const target = room.bubbles.find((b) => !b.popped && b.chart && (lower.includes(b.title.toLowerCase()) || lower.includes("latenza") && b.id === "query-engine")) || (curC && curC.chart ? curC : null) || room.bubbles.find((b) => !b.popped && b.chart);
        if (target) {
          enterDetailMode(target.id, "chart");
          showWhisper(`Grafico generato dai dati di ${target.title}.`);
          rpc.call("minosd.bubble.send", { bubble_id: target.daemonId || target.id, prompt: text }).catch(() => {
          });
          return;
        }
      }
      const matched = room.bubbles.find(
        (b) => !b.isEmpty && !b.popped && (lower.includes(b.title.toLowerCase()) || b.title.includes("Davide") && lower.includes("davide"))
      );
      if (matched) {
        enterDetailMode(matched.id, "todo");
        showWhisper(`Ecco cosa sta succedendo dentro ${matched.title}.`);
        rpc.call("minosd.bubble.send", { bubble_id: matched.daemonId || matched.id, prompt: text }).catch(() => {
        });
        return;
      }
      if (lower.includes("nuova bolla") || lower.includes("crea") || text.startsWith("+")) {
        const clean = text.replace(/^\+/, "").replace(/.*?(nuova bolla|crea)[:\s]*/i, "").trim() || "Nuovo incarico";
        const slot = room.bubbles.find((b) => b.isEmpty) || room.bubbles.find((b) => b.popped);
        rpc.call("minosd.bubble.create", { room_id: room.id, title: clean.slice(0, 24), prompt: clean }).catch(() => {
        });
        if (slot) {
          Object.assign(slot, {
            isEmpty: false,
            popped: false,
            title: clean.slice(0, 22),
            status: "background",
            statusLabel: "In background",
            icon: "sparkles",
            focus: 20,
            progress: 0.15,
            preview: "list",
            color: [0.68, 0.48, 1],
            colorHex: "#ae7aff",
            glowHex: "#22d3ee",
            summary: "Creata dal tuo flusso di coscienza.",
            defaultView: "todo",
            todos: [{ id: `n_${Date.now()}`, title: `Avviare lavoro su \u201C${clean}\u201D`, meta: "Appena creata", done: false, progress: 0.15 }]
          });
          genBody.addEventListener("dragstart", (e) => {
            const dragCard = e.target.closest("[data-drag-file]");
            if (dragCard) {
              e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
              e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
            }
          });
          desktopSurfaces = initDesktopSurfaces({
            desktopStore,
            getProfile: () => profileEngine.getProfile(),
            studioPresets: STUDIO_PRESETS,
            applyUiAdaptation,
            resetOriginalOrganicUi,
            rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
            canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
            getSnapshot: () => state.snapshot,
            openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
            getCurrentDetailView: () => state.detailViewId,
            isInDetailMode: () => state.detailTargetMix > 0.5,
            exitDetailToHub: () => exitDetailMode(),
            rerenderStage: () => {
              if (state.detailTargetMix > 0.5) renderGenerativePanel();
            },
            showToast,
            closeHostPopovers: () => {
              roomPopover.classList.remove("open");
              networkPopover?.classList.remove("open");
              devicesPopover?.classList.remove("open");
              audioPopover?.classList.remove("open");
              document.getElementById("stream-popover").classList.remove("open");
              document.getElementById("sediment-popover").classList.remove("open");
            },
            omniInputEl,
            submitAiPrompt: (p) => submitThought(p)
          });
          rebuildBubbleNodes();
          renderHud();
          enterDetailMode(slot.id, "todo");
          showWhisper(`Creata bolla \u201C${slot.title}\u201D.`);
          return;
        }
      }
      const host = getBubble(state.detailBubbleId) || room.bubbles.find((b) => !b.popped && !b.isEmpty);
      if (host) {
        ensureTabs(host);
        const tabId = `custom-${Date.now()}`;
        host.customTabs[tabId] = {
          title: text.charAt(0).toUpperCase() + text.slice(1),
          short: text.length > 18 ? `${text.slice(0, 18)}\u2026` : text,
          html: `<div class="card-label">Risposta</div>
          <div class="custom-reply-body" style="font-size:14px;line-height:1.55;margin-top:8px;">Elaboro <strong style="color:${host.colorHex};">\u201C${escapeHtml3(text)}\u201D</strong> nel contesto di <strong>${escapeHtml3(host.title)}</strong>\u2026</div>
          <div class="ghost-chips" style="margin-top:12px;"><button type="button" class="ghost-chip" data-goto="todo">Torna ai task</button></div>`
        };
        if (state.detailBubbleId !== host.id || state.detailTargetMix < 0.5) enterDetailMode(host.id, tabId);
        else {
          openTab(host, tabId);
          renderGenerativePanel();
        }
        showWhisper("Fatto \u2014 vista generata.");
        rpc.call("minosd.bubble.send", { bubble_id: host.daemonId || host.id, prompt: text }).then((res) => {
          const replyText = res?.assistant_message?.content || res?.reply;
          if (replyText && host.customTabs[tabId]) {
            host.customTabs[tabId].html = `<div class="card-label">Risposta \xB7 ${escapeHtml3(host.harness || "MinOS")}</div>
              <div style="font-size:14px;line-height:1.55;margin-top:8px;">${escapeHtml3(replyText)}</div>
              <div class="ghost-chips" style="margin-top:12px;"><button type="button" class="ghost-chip" data-goto="todo">Torna ai task</button></div>`;
            if (state.detailBubbleId === host.id && state.detailViewId === tabId) {
              renderGenerativePanel();
            }
          }
        }).catch(() => {
        });
      }
    }
    function updatePopHold(nowMs) {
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
        if (popHold.charge < 5e-3) popHold.charge = 0;
      }
      const charging = popHold.charge > 0.06;
      heroDetailActions.classList.toggle(
        "show",
        Boolean(
          charging || focusRing.hover || focusRing.dragging || state.detailBubbleId && state.hoveredBubbleId === state.detailBubbleId
        )
      );
      if (charging !== popHold.lastCharging) {
        popHold.lastCharging = charging;
        heroDetailActions.classList.toggle("charging", charging);
        heroDetailActions.innerHTML = charging ? "continua a tenere\u2026 la bolla sta per scoppiare" : "tocca per tornare &nbsp;\xB7&nbsp; tieni premuto per scoppiare";
      }
    }
    function setMicUi(active) {
      state.audio.listening = active;
      horizonCoreEl.classList.toggle("listening", active);
      document.getElementById("mic-top-btn").classList.toggle("active", active);
      omniFormEl.classList.toggle("listening", active);
      omniInputEl.placeholder = active ? "Ti ascolto\u2026 parla pure" : "Scrivi o parla con MinOS\u2026";
      fpsGovernor.wake("voice", performance.now());
    }
    async function startVoice(simPhrase = null) {
      setMicUi(true);
      if (simPhrase) {
        state.audio.simulated = true;
        omniInputEl.value = "";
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
        if (!navigator.mediaDevices?.getUserMedia) throw new Error("No mic");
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
          simulated: false
        });
        showWhisper("Microfono attivo \u2014 le onde rispondono alla tua voce.");
      } catch {
        state.audio.simulated = true;
        showWhisper("Microfono in ascolto.");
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
        state.audio.ctx.close().catch(() => {
        });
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
          target = Math.min(1, sum / (state.audio.freqData.length * 145) * 1.65);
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
    const nowStr = () => {
      const d = /* @__PURE__ */ new Date();
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    };
    const addLog = (role, text) => {
      state.log.push({ time: nowStr(), role, text });
      renderHud();
    };
    function showToast(text, undoFn = null) {
      const toast = document.getElementById("toast");
      const undoBtn = document.getElementById("toast-undo");
      document.getElementById("toast-text").textContent = text;
      if (undoFn) {
        undoBtn.hidden = false;
        undoBtn.onclick = () => {
          undoFn();
          toast.classList.remove("show");
        };
      } else {
        undoBtn.hidden = true;
        undoBtn.onclick = null;
      }
      toast.classList.add("show");
      clearTimeout(state.toastTimeout);
      state.toastTimeout = setTimeout(() => toast.classList.remove("show"), 8e3);
    }
    function showWhisper(text) {
      const el2 = document.getElementById("omni-whisper");
      el2.textContent = text;
      el2.hidden = false;
      clearTimeout(state.whisperTimeout);
      state.whisperTimeout = setTimeout(() => {
        el2.hidden = true;
      }, 4400);
    }
    function updateHasTextClass() {
      omniFormEl.classList.toggle("has-text", omniInputEl.value.trim().length > 0);
    }
    function submitThought(text) {
      const val = text.trim();
      if (!val) return;
      releaseThought(val);
      omniInputEl.value = "";
      updateHasTextClass();
      setTimeout(() => handleNaturalCommand(val), 640);
    }
    window.addEventListener(
      "pointermove",
      (e) => {
        state.mouse.tx = e.clientX / Math.max(1, window.innerWidth);
        state.mouse.ty = e.clientY / Math.max(1, window.innerHeight);
        fpsGovernor.wake("pointermove", performance.now());
      },
      { passive: true }
    );
    const closeAllPopovers = () => {
      roomPopover.classList.remove("open");
      networkPopover?.classList.remove("open");
      devicesPopover?.classList.remove("open");
      audioPopover?.classList.remove("open");
      desktopSurfaces?.closeAllDesktopOverlays();
      document.getElementById("stream-popover").classList.remove("open");
      document.getElementById("sediment-popover").classList.remove("open");
    };
    document.getElementById("brand-btn").onclick = (e) => {
      e.stopPropagation();
      const wasOpen = roomPopover.classList.contains("open");
      closeAllPopovers();
      if (!wasOpen) roomPopover.classList.add("open");
    };
    document.getElementById("wifi-top-btn").onclick = (e) => {
      e.stopPropagation();
      const wasOpen = networkPopover.classList.contains("open");
      closeAllPopovers();
      if (!wasOpen) {
        renderNetworkPopover();
        networkPopover.classList.add("open");
      }
    };
    document.getElementById("devices-top-btn").onclick = (e) => {
      e.stopPropagation();
      const wasOpen = devicesPopover.classList.contains("open");
      closeAllPopovers();
      if (!wasOpen) {
        renderDevicesPopover();
        devicesPopover.classList.add("open");
      }
    };
    document.getElementById("audio-top-btn").onclick = (e) => {
      e.stopPropagation();
      const wasOpen = audioPopover.classList.contains("open");
      closeAllPopovers();
      if (!wasOpen) {
        renderAudioPopover();
        audioPopover.classList.add("open");
      }
    };
    document.getElementById("sediment-btn").onclick = (e) => {
      e.stopPropagation();
      document.getElementById("sediment-popover").classList.toggle("open");
    };
    document.getElementById("sediment-popover").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-unarchive]");
      if (!btn) return;
      rpc.call("minosd.bubble.unarchive", { bubble_id: btn.dataset.unarchive }).catch(() => {
      });
      document.getElementById("sediment-popover").classList.remove("open");
    });
    document.addEventListener("click", (e) => {
      if (!roomPopover.contains(e.target) && !document.getElementById("brand-btn").contains(e.target)) {
        roomPopover.classList.remove("open");
      }
      if (networkPopover && !networkPopover.contains(e.target) && !document.getElementById("wifi-top-btn").contains(e.target)) {
        networkPopover.classList.remove("open");
      }
      if (devicesPopover && !devicesPopover.contains(e.target) && !document.getElementById("devices-top-btn").contains(e.target)) {
        devicesPopover.classList.remove("open");
      }
      if (audioPopover && !audioPopover.contains(e.target) && !document.getElementById("audio-top-btn").contains(e.target)) {
        audioPopover.classList.remove("open");
      }
      const streamPop = document.getElementById("stream-popover");
      if (!streamPop.contains(e.target) && !document.getElementById("live-pill").contains(e.target)) {
        streamPop.classList.remove("open");
      }
    });
    genTabs.addEventListener("click", (e) => {
      const b = getBubble(state.detailBubbleId);
      if (!b) return;
      const close = e.target.closest("[data-close]");
      if (close) {
        e.stopPropagation();
        closeTab(b, close.dataset.close);
        return;
      }
      const lens = e.target.closest(".lens");
      if (lens) {
        if (lens.dataset.tab === state.detailViewId) return;
        state.detailViewId = lens.dataset.tab;
        state.boardEnter = true;
        state.bridgePulse = 1;
        renderGenerativePanel();
        desktopSurfaces?.syncMediaPipOnViewChange();
      }
    });
    const boardDrag = { el: null, sx: 0, sy: 0, ox: 0, oy: 0, moved: false, justDragged: false };
    genBody.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      const card = e.target.closest(".board-card");
      if (!card || card.classList.contains("card-interactive") || e.target.closest("button, input, select, textarea, a, iframe")) {
        return;
      }
      Object.assign(boardDrag, {
        el: card,
        sx: e.clientX,
        sy: e.clientY,
        ox: parseFloat(card.style.left) || 0,
        oy: parseFloat(card.style.top) || 0,
        moved: false
      });
      card.setPointerCapture(e.pointerId);
    });
    genBody.addEventListener("pointermove", (e) => {
      const d = boardDrag;
      if (!d.el) return;
      const dx = e.clientX - d.sx;
      const dy = e.clientY - d.sy;
      if (!d.moved && Math.hypot(dx, dy) < 5) return;
      if (!d.moved) {
        d.moved = true;
        d.el.classList.remove("enter");
        d.el.classList.add("dragging");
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
        d.el.classList.remove("dragging");
        if (b) {
          const cards = [...canvas.querySelectorAll(".board-card")];
          const key = (el2) => {
            const cy = (parseFloat(el2.style.top) || 0) + el2.offsetHeight / 2;
            const cx = (parseFloat(el2.style.left) || 0) + el2.offsetWidth / 2;
            return Math.round(cy / 60) * 1e5 + cx;
          };
          cards.sort((a, c) => key(a) - key(c));
          if (!b.boardOrder) b.boardOrder = {};
          b.boardOrder[state.detailViewId] = cards.map((el2) => el2.dataset.card);
          layoutBoard(b, state.detailViewId);
        }
        d.justDragged = true;
        setTimeout(() => {
          d.justDragged = false;
        }, 0);
      }
      d.el = null;
    };
    genBody.addEventListener("pointerup", endBoardDrag);
    genBody.addEventListener("pointercancel", endBoardDrag);
    genBody.addEventListener("click", (e) => {
      if (boardDrag.justDragged) return;
      const b = getBubble(state.detailBubbleId);
      if (!b) return;
      const apBtn = e.target.closest("[data-approve]");
      if (apBtn) {
        rpc.call("minosd.approval.resolve", {
          approval_id: apBtn.dataset.approve,
          confirm_token: apBtn.dataset.token,
          decision: apBtn.dataset.decision
        }).then(() => showToast("Decisione registrata")).catch((err) => showToast(err.message));
        return;
      }
      const open = e.target.closest("[data-open]");
      if (open) {
        openTab(b, open.dataset.open);
        renderGenerativePanel();
        showWhisper(`Nuova vista: ${tabLabel(b, state.detailViewId)}.`);
        return;
      }
      const go = e.target.closest("[data-goto]");
      if (go) {
        state.detailViewId = go.dataset.goto;
        state.boardEnter = true;
        renderGenerativePanel();
        return;
      }
      const tog = e.target.closest("[data-toggle]");
      if (tog) {
        const todos = b.todos || [];
        const t = todos.find((x) => x.id === tog.dataset.toggle);
        if (t) {
          t.done = !t.done;
          b.progress = Math.max(0.08, todos.filter((x) => x.done).length / Math.max(1, todos.length));
          state.bridgePulse = 0.7;
          if (t.daemonTaskId) {
            rpc.call("minosd.task.toggle", { task_id: t.daemonTaskId }).catch(() => {
            });
          }
          renderGenerativePanel();
          genBody.addEventListener("dragstart", (e2) => {
            const dragCard = e2.target.closest("[data-drag-file]");
            if (dragCard) {
              e2.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
              e2.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
            }
          });
          desktopSurfaces = initDesktopSurfaces({
            desktopStore,
            getProfile: () => profileEngine.getProfile(),
            studioPresets: STUDIO_PRESETS,
            applyUiAdaptation,
            resetOriginalOrganicUi,
            rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
            canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
            getSnapshot: () => state.snapshot,
            openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
            getCurrentDetailView: () => state.detailViewId,
            isInDetailMode: () => state.detailTargetMix > 0.5,
            exitDetailToHub: () => exitDetailMode(),
            rerenderStage: () => {
              if (state.detailTargetMix > 0.5) renderGenerativePanel();
            },
            showToast,
            closeHostPopovers: () => {
              roomPopover.classList.remove("open");
              networkPopover?.classList.remove("open");
              devicesPopover?.classList.remove("open");
              audioPopover?.classList.remove("open");
              document.getElementById("stream-popover").classList.remove("open");
              document.getElementById("sediment-popover").classList.remove("open");
            },
            omniInputEl,
            submitAiPrompt: (p) => submitThought(p)
          });
          rebuildBubbleNodes();
        }
        return;
      }
      const pdfKey = e.target.closest("[data-pdf]");
      if (pdfKey) {
        state.pdfOpts[pdfKey.dataset.pdf] = !state.pdfOpts[pdfKey.dataset.pdf];
        state.bridgePulse = 0.8;
        renderGenerativePanel();
        return;
      }
      const act = e.target.closest("[data-action]");
      if (act) {
        const a = act.dataset.action;
        if (a === "send-draft" && b.emails) {
          const sel = b.emails.find((m) => m.id === state.selectedMailId) || b.emails[0];
          sel.unread = false;
          b.progress = Math.min(1, b.progress + 0.14);
          addLog("user", `Risposta inviata a ${sel.sender} (${b.title}).`);
          showToast(`Risposta inviata a ${sel.sender}`);
          renderGenerativePanel();
        } else if (a === "attach-chart" && b.chart) {
          showToast("Grafico allegato alla risposta");
          addLog("system", `Grafico \u201C${b.chart.title}\u201D allegato a ${b.title}.`);
        } else if (a === "pdf-save" && b.pdf) {
          showToast(`Salvato ${b.pdf.filename.replace(".pdf", "_modificato.pdf")}`);
          addLog("system", `PDF modificato e pronto in ${b.title}.`);
        } else if (a === "open-pdfcraft") {
          desktopStore.activeFileId = b.id === "indexer" ? "file-fattura-indexer" : "file-budget-pdf";
          openTab(b, "app-pdfcraft");
          renderGenerativePanel();
        } else if (a === "copy-pdf-usb") {
          const fid = b.id === "indexer" ? "file-fattura-indexer" : "file-budget-pdf";
          desktopSurfaces?.handleDropFileToUsb(fid);
        }
        return;
      }
      const mail = e.target.closest("[data-mail]");
      if (mail) {
        state.selectedMailId = mail.dataset.mail;
        renderGenerativePanel();
      }
    });
    let boardResizeT = null;
    window.addEventListener("resize", () => {
      clearTimeout(boardResizeT);
      boardResizeT = setTimeout(() => {
        if (state.detailTargetMix > 0.5) renderGenerativePanel();
      }, 140);
    });
    document.getElementById("crumb-back").onclick = exitDetailMode;
    function focusFromPointer(e) {
      const hb = state.layout.bubbles.find((x) => x.isHero);
      if (!hb) return null;
      let a = Math.atan2(e.clientY - hb.y, e.clientX - hb.x) + Math.PI / 2;
      if (a < 0) a += Math.PI * 2;
      let pct = a / (Math.PI * 2) * 100;
      pct = pct > 90 ? 0 : Math.min(80, pct);
      return Math.round(pct / 5) * 5;
    }
    function applyRingFocus(e) {
      const b = getBubble(state.detailBubbleId);
      const v = focusFromPointer(e);
      if (!b || v === null || v === b.focus) return;
      b.focus = v;
      fpsGovernor.wake("focusRing", performance.now());
    }
    focusRingHitEl.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || state.detailTargetMix < 0.5) return;
      focusRing.dragging = true;
      focusRingHitEl.classList.add("dragging");
      focusRingHitEl.setPointerCapture(e.pointerId);
      applyRingFocus(e);
    });
    focusRingHitEl.addEventListener("pointermove", (e) => {
      if (focusRing.dragging) applyRingFocus(e);
    });
    const endRingDrag = () => {
      if (!focusRing.dragging) return;
      focusRing.dragging = false;
      focusRingHitEl.classList.remove("dragging");
      const hero = getBubble(state.detailBubbleId);
      if (hero) {
        const others = currentRoom().bubbles.filter((x) => x.id !== hero.id && !x.popped && !x.isEmpty);
        const othersTotal = others.reduce((s, x) => s + x.focus, 0);
        const budget = Math.max(0, 100 - hero.focus);
        if (othersTotal > budget && othersTotal > 0) {
          others.forEach((x) => {
            x.focus = Math.round(x.focus * budget / othersTotal / 5) * 5;
          });
        }
        rpc.call("minosd.bubble.focus", { bubble_id: hero.daemonId || hero.id, focus_pct: hero.focus }).catch(() => {
        });
      }
      genBody.addEventListener("dragstart", (e) => {
        const dragCard = e.target.closest("[data-drag-file]");
        if (dragCard) {
          e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
          e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
        }
      });
      desktopSurfaces = initDesktopSurfaces({
        desktopStore,
        getProfile: () => profileEngine.getProfile(),
        studioPresets: STUDIO_PRESETS,
        applyUiAdaptation,
        resetOriginalOrganicUi,
        rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
        canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
        getSnapshot: () => state.snapshot,
        openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
        getCurrentDetailView: () => state.detailViewId,
        isInDetailMode: () => state.detailTargetMix > 0.5,
        exitDetailToHub: () => exitDetailMode(),
        rerenderStage: () => {
          if (state.detailTargetMix > 0.5) renderGenerativePanel();
        },
        showToast,
        closeHostPopovers: () => {
          roomPopover.classList.remove("open");
          networkPopover?.classList.remove("open");
          devicesPopover?.classList.remove("open");
          audioPopover?.classList.remove("open");
          document.getElementById("stream-popover").classList.remove("open");
          document.getElementById("sediment-popover").classList.remove("open");
        },
        omniInputEl,
        submitAiPrompt: (p) => submitThought(p)
      });
      rebuildBubbleNodes();
      renderHud();
    };
    focusRingHitEl.addEventListener("pointerup", endRingDrag);
    focusRingHitEl.addEventListener("pointercancel", endRingDrag);
    focusRingHitEl.addEventListener("mouseenter", () => {
      focusRing.hover = true;
    });
    focusRingHitEl.addEventListener("mouseleave", () => {
      focusRing.hover = false;
    });
    document.getElementById("live-pill").onclick = (e) => {
      e.stopPropagation();
      document.getElementById("stream-popover").classList.toggle("open");
    };
    document.getElementById("restore-all-btn").onclick = () => {
      currentRoom().bubbles.forEach((b) => {
        if (b.popped) {
          b.popped = false;
          b.focus = b.prevFocus || 20;
        }
      });
      genBody.addEventListener("dragstart", (e) => {
        const dragCard = e.target.closest("[data-drag-file]");
        if (dragCard) {
          e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
          e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
        }
      });
      desktopSurfaces = initDesktopSurfaces({
        desktopStore,
        getProfile: () => profileEngine.getProfile(),
        studioPresets: STUDIO_PRESETS,
        applyUiAdaptation,
        resetOriginalOrganicUi,
        rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
        canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
        getSnapshot: () => state.snapshot,
        openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
        getCurrentDetailView: () => state.detailViewId,
        isInDetailMode: () => state.detailTargetMix > 0.5,
        exitDetailToHub: () => exitDetailMode(),
        rerenderStage: () => {
          if (state.detailTargetMix > 0.5) renderGenerativePanel();
        },
        showToast,
        closeHostPopovers: () => {
          roomPopover.classList.remove("open");
          networkPopover?.classList.remove("open");
          devicesPopover?.classList.remove("open");
          audioPopover?.classList.remove("open");
          document.getElementById("stream-popover").classList.remove("open");
          document.getElementById("sediment-popover").classList.remove("open");
        },
        omniInputEl,
        submitAiPrompt: (p) => submitThought(p)
      });
      rebuildBubbleNodes();
      renderHud();
      showToast("Tutte le bolle ripristinate");
    };
    const toggleMic = () => state.audio.listening ? stopVoice() : startVoice();
    horizonCoreEl.onclick = () => {
      toggleMic();
      omniInputEl.focus();
    };
    document.getElementById("mic-top-btn").onclick = toggleMic;
    omniInputEl.addEventListener("input", () => {
      updateHasTextClass();
      state.omniPulse = Math.min(1, state.omniPulse + 0.3);
      fpsGovernor.wake("typing", performance.now());
    });
    omniInputEl.addEventListener("focus", () => {
      state.omniFocused = true;
    });
    omniInputEl.addEventListener("blur", () => {
      state.omniFocused = false;
    });
    omniFormEl.addEventListener("mouseenter", () => {
      state.omniHovered = true;
    });
    omniFormEl.addEventListener("mouseleave", () => {
      state.omniHovered = false;
    });
    omniFormEl.onsubmit = (e) => {
      e.preventDefault();
      if (state.audio.listening) stopVoice();
      submitThought(omniInputEl.value);
    };
    document.querySelectorAll(".hint-chip").forEach((chip) => {
      chip.onclick = () => {
        if (state.audio.listening) stopVoice();
        startVoice(chip.dataset.phrase);
      };
    });
    document.getElementById("insp-btn").onclick = () => {
      const room = currentRoom();
      room.inspiration.launched = true;
      const t = getBubble(room.inspiration.targetId);
      if (t) {
        t.popped = false;
        t.status = "background";
        t.statusLabel = "In background";
        t.focus = Math.max(t.focus, 15);
        genBody.addEventListener("dragstart", (e) => {
          const dragCard = e.target.closest("[data-drag-file]");
          if (dragCard) {
            e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
            e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
          }
        });
        desktopSurfaces = initDesktopSurfaces({
          desktopStore,
          getProfile: () => profileEngine.getProfile(),
          studioPresets: STUDIO_PRESETS,
          applyUiAdaptation,
          resetOriginalOrganicUi,
          rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
          canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
          getSnapshot: () => state.snapshot,
          openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
          getCurrentDetailView: () => state.detailViewId,
          isInDetailMode: () => state.detailTargetMix > 0.5,
          exitDetailToHub: () => exitDetailMode(),
          rerenderStage: () => {
            if (state.detailTargetMix > 0.5) renderGenerativePanel();
          },
          showToast,
          closeHostPopovers: () => {
            roomPopover.classList.remove("open");
            networkPopover?.classList.remove("open");
            devicesPopover?.classList.remove("open");
            audioPopover?.classList.remove("open");
            document.getElementById("stream-popover").classList.remove("open");
            document.getElementById("sediment-popover").classList.remove("open");
          },
          omniInputEl,
          submitAiPrompt: (p) => submitThought(p)
        });
        rebuildBubbleNodes();
      }
      renderHud();
      showToast("Avviato in background");
    };
    let spaceHeld = false;
    window.addEventListener("keydown", (e) => {
      if (e.ctrlKey && e.altKey && (e.code === "KeyR" || e.key.toLowerCase() === "r")) {
        e.preventDefault();
        resetOriginalOrganicUi();
        return;
      }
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
      const inInput = ["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement?.tagName) || Boolean(document.activeElement?.isContentEditable);
      if ((e.metaKey || e.ctrlKey) && e.code === "Space") {
        e.preventDefault();
        omniInputEl.focus();
        desktopSurfaces?.openLauncherDefault();
        return;
      }
      if (e.key === "Escape") {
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
      if ((!inInput || emptyInput) && e.code === "Space" && !e.repeat && !e.ctrlKey && !e.metaKey && !e.altKey) {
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
    window.addEventListener("keyup", (e) => {
      if (e.code === "Space" && spaceHeld) {
        spaceHeld = false;
        if (state.audio.listening && !state.audio.simulated) stopVoice();
      }
    });
    document.getElementById("clock").textContent = nowStr();
    setInterval(() => {
      document.getElementById("clock").textContent = nowStr();
    }, 15e3);
    function frame(now) {
      requestAnimationFrame(frame);
      if (!fpsGovernor.shouldRenderFrame(now)) return;
      const dt = Math.min(0.05, (now - state.lastFrameTime) / 1e3);
      state.lastFrameTime = now;
      const t = (now - state.startTime) / 1e3;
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
    genBody.addEventListener("dragstart", (e) => {
      const dragCard = e.target.closest("[data-drag-file]");
      if (dragCard) {
        e.dataTransfer?.setData("text/minos-file-id", dragCard.dataset.dragFile);
        e.dataTransfer?.setData("text/plain", dragCard.dataset.dragFile);
      }
    });
    desktopSurfaces = initDesktopSurfaces({
      desktopStore,
      getProfile: () => profileEngine.getProfile(),
      studioPresets: STUDIO_PRESETS,
      applyUiAdaptation,
      resetOriginalOrganicUi,
      rollbackUi: () => rpc.call("minosd.ui.rollback", {}).then(() => showToast("Modifica UI annullata")),
      canRollbackUi: () => Boolean(state.snapshot?.ui_history?.can_rollback),
      getSnapshot: () => state.snapshot,
      openStageApp: (viewId) => openStageAppInActiveBubble(viewId),
      getCurrentDetailView: () => state.detailViewId,
      isInDetailMode: () => state.detailTargetMix > 0.5,
      exitDetailToHub: () => exitDetailMode(),
      rerenderStage: () => {
        if (state.detailTargetMix > 0.5) renderGenerativePanel();
      },
      showToast,
      closeHostPopovers: () => {
        roomPopover.classList.remove("open");
        networkPopover?.classList.remove("open");
        devicesPopover?.classList.remove("open");
        audioPopover?.classList.remove("open");
        document.getElementById("stream-popover").classList.remove("open");
        document.getElementById("sediment-popover").classList.remove("open");
      },
      omniInputEl,
      submitAiPrompt: (p) => submitThought(p)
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
  }
  if (typeof window !== "undefined" && typeof document !== "undefined") {
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", () => bootAgentShell());
    } else {
      bootAgentShell();
    }
  }
})();
