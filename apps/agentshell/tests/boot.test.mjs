import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

/* Boots the shipped bundle on a stub DOM. A shell that throws on the way leaves its menus and its
 * input without handlers, and no other test runs `bootAgentShell`. */
function stubDom() {
  const byId = new Map();
  const make = (id = '') => {
    const listeners = {};
    const own = {
      id, listeners, style: { setProperty() {}, removeProperty() {} }, dataset: {}, value: '', textContent: '',
      innerHTML: '', hidden: false, children: [], childNodes: [], offsetWidth: 100, offsetHeight: 40,
      clientWidth: 1280, clientHeight: 800, scrollHeight: 0, scrollTop: 0, width: 1280, height: 800,
      classList: { add() {}, remove() {}, toggle: () => false, contains: () => false },
      addEventListener: (type, fn) => (listeners[type] ??= []).push(fn),
      removeEventListener() {}, setAttribute() {}, removeAttribute() {}, getAttribute: () => null,
      hasAttribute: () => false, appendChild: (c) => c, append() {}, prepend() {}, insertBefore: (c) => c,
      replaceChildren() {}, remove() {}, focus() {}, blur() {}, contains: () => false, closest: () => null,
      matches: () => false, querySelector: () => make(), querySelectorAll: () => [], insertAdjacentHTML() {},
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 40, right: 100, bottom: 40, x: 0, y: 0 }),
      getContext: (kind) => (kind === '2d' ? context2d : null),
    };
    return own;
  };
  const gradient = { addColorStop() {} };
  const context2d = new Proxy({}, {
    get: (t, k) => (k in t ? t[k] : String(k).startsWith('create') ? () => gradient : k === 'measureText' ? () => ({ width: 10 }) : () => {}),
    set: (t, k, v) => ((t[k] = v), true),
  });
  const document = Object.assign(make('document'), {
    readyState: 'complete', body: make('body'), documentElement: make('html'), head: make('head'), hidden: false,
    visibilityState: 'visible', activeElement: null, cookie: '',
    getElementById: (id) => byId.get(id) ?? (byId.set(id, make(id)), byId.get(id)),
    createElement: () => make(), createElementNS: () => make(), createTextNode: () => make(),
  });
  return { document, byId };
}

test('the shipped bundle boots and wires its menus and its input', async () => {
  const { document, byId } = stubDom();
  const failures = [];
  const storage = { getItem: () => null, setItem() {}, removeItem() {} };
  const pending = () => new Promise(() => {});
  class Socket { addEventListener() {} send() {} close() {} }
  const window = {
    document, localStorage: storage, sessionStorage: storage, innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    location: new URL('http://127.0.0.1:4319/'), history: { replaceState() {} }, navigator: { userAgent: 'test', onLine: true },
    matchMedia: () => ({ matches: false, addEventListener() {}, addListener() {} }),
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
    addEventListener() {}, removeEventListener() {}, dispatchEvent() {}, requestAnimationFrame: () => 1,
    cancelAnimationFrame() {}, setTimeout: () => 1, clearTimeout() {}, setInterval: () => 1, clearInterval() {},
    fetch: pending, WebSocket: Socket, URL, URLSearchParams, performance, console, TextEncoder, TextDecoder,
    ResizeObserver: class { observe() {} disconnect() {} }, MutationObserver: class { observe() {} disconnect() {} },
    CustomEvent: class {}, Event: class {}, crypto: globalThis.crypto, structuredClone,
  };
  window.window = window.self = window.globalThis = window;
  const onRejection = (err) => failures.push(err);
  process.on('unhandledRejection', onRejection);
  vm.runInNewContext(await readFile(new URL('../dist/agentshell.js', import.meta.url), 'utf8'), window);
  await new Promise((resolve) => setTimeout(resolve, 50));
  process.off('unhandledRejection', onRejection);

  assert.deepEqual(failures.map((e) => e?.stack || String(e)), []);
  const wired = (id, type) => {
    const el = byId.get(id);
    return typeof el?.[`on${type}`] === 'function' || el?.listeners[type]?.length > 0;
  };
  for (const id of ['brand-btn', 'wifi-top-btn', 'devices-top-btn', 'audio-top-btn', 'comms-top-btn', 'clock']) {
    assert.ok(wired(id, 'click'), `${id} does nothing when clicked`);
  }
  assert.ok(wired('omni-form', 'submit'), 'the input does nothing when submitted');
});
