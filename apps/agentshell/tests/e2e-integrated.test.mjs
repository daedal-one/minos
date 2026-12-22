import test from 'node:test';
import assert from 'node:assert/strict';

import { MinosdRpcClient } from '../src/core/rpc-client.js';
import { ProfileEngine } from '../src/adaptation/profile-engine.js';
import { initGenUi } from '../src/genui/index.js';
import { initHoodLatch } from '../src/hood-latch/index.js';

function createMiniDom() {
  let docRef = null;
  const makeEl = (tag) => {
    const el = {
      get ownerDocument() {
        return docRef;
      },
      tagName: String(tag).toUpperCase(),
      className: '',
      id: '',
      textContent: '',
      innerHTML: '',
      style: {
        setProperty(k, v) {
          this[k] = v;
        },
        getPropertyValue(k) {
          return this[k] || '';
        },
      },
      dataset: {},
      attributes: {},
      children: [],
      listeners: new Map(),
      parentNode: null,
      contentWindow: {
        postMessage(msg, origin) {
          el._postedMessages = el._postedMessages || [];
          el._postedMessages.push({ msg, origin });
        },
      },
      setAttribute(k, v) {
        this.attributes[k] = String(v);
        if (k === 'id') this.id = String(v);
        if (k === 'class') this.className = String(v);
      },
      getAttribute(k) {
        return this.attributes[k] ?? null;
      },
      removeAttribute(k) {
        delete this.attributes[k];
      },
      appendChild(child) {
        if (child && typeof child === 'object') {
          child.parentNode = this;
          this.children.push(child);
        }
        return child;
      },
      append(...nodes) {
        for (const n of nodes) {
          if (typeof n === 'string') {
            this.textContent += n;
          } else {
            this.appendChild(n);
          }
        }
      },
      replaceChildren(...nodes) {
        this.children = [];
        this.innerHTML = '';
        this.append(...nodes);
      },
      remove() {
        if (this.parentNode) {
          this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
          this.parentNode = null;
        }
      },
      addEventListener(type, fn) {
        if (!this.listeners.has(type)) this.listeners.set(type, new Set());
        this.listeners.get(type).add(fn);
      },
      removeEventListener(type, fn) {
        this.listeners.get(type)?.delete(fn);
      },
      dispatchEvent(ev) {
        for (const fn of this.listeners.get(ev.type) || []) {
          fn(ev);
        }
      },
      querySelector() {
        return null;
      },
      querySelectorAll() {
        return [];
      },
      classList: {
        _set: new Set(),
        add(...c) {
          c.forEach((x) => this._set.add(x));
        },
        remove(...c) {
          c.forEach((x) => this._set.delete(x));
        },
        toggle(c, force) {
          const on = force === undefined ? !this._set.has(c) : Boolean(force);
          if (on) this._set.add(c);
          else this._set.delete(c);
          return on;
        },
        contains(c) {
          return this._set.has(c);
        },
      },
    };
    return el;
  };

  const winListeners = new Map();
  const win = {
    location: { protocol: 'http:', host: '127.0.0.1:4319', port: '4319', href: 'http://127.0.0.1:4319/' },
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, new Set());
      winListeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      winListeners.get(type)?.delete(fn);
    },
    dispatchMessage(ev) {
      for (const fn of winListeners.get('message') || []) {
        fn(ev);
      }
    },
  };

  const doc = {
    head: makeEl('head'),
    body: makeEl('body'),
    documentElement: makeEl('html'),
    location: win.location,
    createElement: makeEl,
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    getElementById: () => null,
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener: () => {},
    removeEventListener: () => {},
  };

  docRef = doc;
  return { doc, win, makeEl };
}

test('End-to-end integration across ui-core + genui-mcp-apps + hood-latch', async () => {
  const { doc, win, makeEl } = createMiniDom();
  const rpc = new MinosdRpcClient({ forceOffline: true });
  await rpc.connect();

  const profileEngine = new ProfileEngine({ doc });
  const pluginCtx = {
    doc,
    document: doc,
    win,
    keyTarget: win,
    rpc, // Pass raw MinosdRpcClient object to verify seamless callable normalization!
    client: rpc,
    callRpc: (m, p) => rpc.call(m, p),
    onEvent: (fn) => rpc.onEvent(fn),
    getSnapshot: () => rpc.getSnapshot(),
    getUiProfile: () => profileEngine.getProfile(),
    hoodLatch: null,
    genUi: null,
    autoConnectWs: false,
  };

  const hoodLatch = initHoodLatch(pluginCtx);
  const genUi = initGenUi(pluginCtx);
  assert.ok(hoodLatch.renderTerminalLens);
  assert.ok(genUi.renderLensSurface);

  const snap = rpc.getSnapshot();
  const bubble = snap.bubbles.find((b) => !b.archived);
  assert.ok(bubble, 'expected an active seeded bubble');

  // 1. Mount an SEP-1865 MCP App lens via genUi + push live UiProfile theme change
  const mcpContainer = makeEl('div');
  const teardownMcp = genUi.renderLensSurface({
    container: mcpContainer,
    bubble,
    lens: {
      lens_id: 'lens_mcp_1',
      bubble_id: bubble.bubble_id,
      room_id: bubble.room_id,
      title: 'Bespoke Calculator',
      spec: {
        kind: 'mcp_app',
        view_uuid: '12345678-1234-4123-8123-123456789abc',
        resource_uri: 'ui://minos-genui/lens/calc.html',
        mcp_server: 'minos-genui',
        tool_input: { rate: 3.5 },
        tool_result: { content: [], structuredContent: { monthly: 1420 } },
      },
    },
    snapshot: snap,
    rpc, // MinosdRpcClient object
    uiProfile: profileEngine.getProfile(),
    doc,
    win,
  });

  const findTag = (node, tag) => {
    if (!node) return null;
    if (node.tagName === tag) return node;
    for (const ch of node.children || []) {
      const hit = findTag(ch, tag);
      if (hit) return hit;
    }
    return null;
  };
  const iframe = findTag(mcpContainer, 'IFRAME');
  assert.ok(iframe, 'expected mounted MCP App iframe');
  assert.ok((iframe.attributes.sandbox || iframe.sandbox || '').includes('allow-scripts'));

  // Simulate SEP-1865 guest `ui/initialize` from isolated origin
  const guestOrigin = 'http://12345678-1234-4123-8123-123456789abc.views.localhost:4319';
  win.dispatchMessage({
    origin: guestOrigin,
    source: iframe.contentWindow,
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'ui/initialize',
      params: { protocolVersion: '2025-03-26', appInfo: { name: 'Calc', version: '1.0.0' } },
    },
  });

  assert.ok(iframe._postedMessages?.length >= 1, 'expected ui/initialize response to guest iframe');

  // Apply light calm-paper UI adaptation and propagate host context to mounted MCP Apps!
  await rpc.call('minosd.ui.adapt', {
    patch: {
      styles: {
        theme_mode: 'light',
        shader_preset: 'calm-paper',
        palette: {
          bg_void: '#F6F4EF',
          surface_glass: '#ECE8DF',
          text_primary: '#18181B',
          text_secondary: '#3F3F46',
          accent_primary: '#1D4ED8',
          accent_secondary: '#0F766E',
        },
      },
      layout: { topology: 'docked-columns' },
    },
    reason: 'e2e light calm-paper adaptation',
  });
  const updatedProfile = rpc.getSnapshot().ui_profile;
  profileEngine.applyProfile(updatedProfile);
  const notifiedCount = genUi.notifyHostContextChanged(updatedProfile, '#1D4ED8');
  assert.equal(notifiedCount, 1);

  const hostCtxMsg = iframe._postedMessages.find(
    (m) => m.msg?.method === 'ui/notifications/host-context-changed'
  );
  assert.ok(hostCtxMsg, 'expected ui/notifications/host-context-changed push');
  assert.equal(hostCtxMsg.msg.params.theme, 'light');
  teardownMcp();

  // 2. Delegate `trace` catalog lens through `genUi.renderLensSurface` -> `hoodLatch.renderTraceLens`
  const traceContainer = makeEl('div');
  const teardownTrace = genUi.renderLensSurface({
    container: traceContainer,
    bubble,
    lens: {
      lens_id: 'lens_trace_1',
      bubble_id: bubble.bubble_id,
      room_id: bubble.room_id,
      title: '◈ Trace',
      spec: { kind: 'catalog', catalog_kind: 'trace', props: {} },
    },
    snapshot: rpc.getSnapshot(),
    rpc, // MinosdRpcClient object!
    doc,
    win,
  });
  assert.ok(traceContainer.children.length > 0, 'expected trace inspector DOM mounted via genUi');

  // Switch harness via MinosdRpcClient
  await rpc.call('minosd.harness.switch', {
    bubble_id: bubble.bubble_id,
    harness: 'dsh',
    focus_pct: 55,
  });
  const switchedBubble = rpc.getSnapshot().bubbles.find((b) => b.bubble_id === bubble.bubble_id);
  assert.equal(switchedBubble.harness, 'dsh');
  teardownTrace();
  hoodLatch.destroy();
  genUi.destroy();
  rpc.destroy();
});
