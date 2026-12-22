import test from 'node:test';
import assert from 'node:assert/strict';

import {
  initHoodLatch,
  Vt100Screen,
  encodeBase64Bytes,
  decodeBase64Bytes,
  encodeBase64Utf8,
  decodeBase64Utf8,
  encodeTerminalKeyEvent,
  filterTraceEvents,
  computeTraceSummary,
  inferModelTierForFocus,
  isHoodLatchShellShortcut,
  isSupervisorQuakeShortcut,
} from '../src/hood-latch/index.js';
import { ansi256ToHex } from '../src/hood-latch/vt100-terminal.js';

// ============================================================================
// Lightweight Zero-Dependency DOM Shim for View & Shortcut Integration Tests
// ============================================================================

class FakeClassList {
  constructor(el) {
    this._el = el;
    this._set = new Set();
  }
  _syncFromString(str) {
    this._set = new Set(String(str || '').split(/\s+/).filter(Boolean));
  }
  _toString() {
    return Array.from(this._set).join(' ');
  }
  add(...tokens) {
    for (const t of tokens) if (t) this._set.add(t);
    this._el._className = this._toString();
  }
  remove(...tokens) {
    for (const t of tokens) this._set.delete(t);
    this._el._className = this._toString();
  }
  toggle(token, force) {
    const shouldAdd = force === undefined ? !this._set.has(token) : Boolean(force);
    if (shouldAdd) this._set.add(token);
    else this._set.delete(token);
    this._el._className = this._toString();
    return shouldAdd;
  }
  contains(token) {
    return this._set.has(token);
  }
}

class FakeElement {
  constructor(tagName, ownerDocument) {
    this.tagName = String(tagName || 'div').toUpperCase();
    this.ownerDocument = ownerDocument;
    this.children = [];
    this.parentNode = null;
    this.dataset = {};
    this.style = {};
    this.attributes = new Map();
    this._className = '';
    this.classList = new FakeClassList(this);
    this._textContent = '';
    this._innerHTML = '';
    this._listeners = new Map();
    this.value = '';
    this.disabled = false;
    this.tabIndex = -1;
    this.scrollTop = 0;
    this.scrollHeight = 400;
    this.clientWidth = 820;
    this.clientHeight = 540;
  }

  get className() {
    return this._className;
  }
  set className(val) {
    this._className = String(val || '');
    this.classList._syncFromString(this._className);
  }

  get textContent() {
    if (this.children.length > 0) {
      return this.children.map((c) => (typeof c === 'string' ? c : c.textContent)).join('');
    }
    return this._textContent;
  }
  set textContent(val) {
    this.children = [];
    this._textContent = String(val ?? '');
    this._innerHTML = this._textContent;
  }

  get innerHTML() {
    return this._innerHTML;
  }
  set innerHTML(val) {
    this.children = [];
    this._innerHTML = String(val ?? '');
    this._textContent = this._innerHTML.replace(/<[^>]*>/g, '');
  }

  setAttribute(name, val) {
    this.attributes.set(name, String(val));
  }
  getAttribute(name) {
    return this.attributes.get(name) ?? null;
  }

  append(...nodes) {
    for (const node of nodes) {
      if (node === null || node === undefined) continue;
      if (typeof node === 'string') {
        const textSpan = new FakeElement('#text', this.ownerDocument);
        textSpan.textContent = node;
        textSpan.parentNode = this;
        this.children.push(textSpan);
      } else {
        node.parentNode = this;
        this.children.push(node);
      }
    }
  }

  remove() {
    if (!this.parentNode) return;
    const idx = this.parentNode.children.indexOf(this);
    if (idx >= 0) this.parentNode.children.splice(idx, 1);
    this.parentNode = null;
  }

  focus() {
    this.ownerDocument.activeElement = this;
  }

  getBoundingClientRect() {
    return { width: 76, height: 18, top: 0, left: 0, right: 76, bottom: 18 };
  }

  addEventListener(type, listener, options) {
    const capture = typeof options === 'boolean' ? options : Boolean(options?.capture);
    if (!this._listeners.has(type)) this._listeners.set(type, []);
    this._listeners.get(type).push({ listener, capture });
  }

  removeEventListener(type, listener, options) {
    const capture = typeof options === 'boolean' ? options : Boolean(options?.capture);
    const arr = this._listeners.get(type);
    if (!arr) return;
    this._listeners.set(
      type,
      arr.filter((entry) => !(entry.listener === listener && entry.capture === capture))
    );
  }

  dispatchEvent(event) {
    event.target = event.target || this;
    const arr = [...(this._listeners.get(event.type) || [])];
    // Capture listeners first, then bubble listeners
    const ordered = [...arr.filter((e) => e.capture), ...arr.filter((e) => !e.capture)];
    for (const entry of ordered) {
      if (event._immediateStopped) break;
      entry.listener(event);
    }
    return !event.defaultPrevented;
  }

  click() {
    const ev = createFakeEvent('click');
    this.dispatchEvent(ev);
  }

  findAll(predicate, acc = []) {
    for (const child of this.children) {
      if (child instanceof FakeElement) {
        if (predicate(child)) acc.push(child);
        child.findAll(predicate, acc);
      }
    }
    return acc;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }

  querySelectorAll(selector) {
    if (selector === 'link[data-minos-hood-latch-css]') {
      return this.findAll((el) => el.tagName === 'LINK' && Boolean(el.dataset.minosHoodLatchCss));
    }
    if (selector === 'link[rel="stylesheet"]') {
      return this.findAll((el) => el.tagName === 'LINK' && el.rel === 'stylesheet');
    }
    if (selector.startsWith('.')) {
      const cls = selector.slice(1);
      return this.findAll((el) => el.classList.contains(cls));
    }
    return this.findAll((el) => el.tagName === selector.toUpperCase());
  }
}

function createFakeDocument() {
  const doc = {
    activeElement: null,
    defaultView: null,
    createElement(tag) {
      return new FakeElement(tag, doc);
    },
  };
  doc.head = new FakeElement('head', doc);
  doc.body = new FakeElement('body', doc);
  const win = new FakeElement('window', doc);
  doc.defaultView = win;
  return { doc, win };
}

function createFakeEvent(type, props = {}) {
  return {
    type,
    defaultPrevented: false,
    _stopped: false,
    _immediateStopped: false,
    preventDefault() {
      this.defaultPrevented = true;
    },
    stopPropagation() {
      this._stopped = true;
    },
    stopImmediatePropagation() {
      this._stopped = true;
      this._immediateStopped = true;
    },
    ...props,
  };
}

// ============================================================================
// 1. Base64 UTF-8 Roundtrips & Multi-Chunk UTF-8 Streaming Tests
// ============================================================================

test('base64 UTF-8 roundtrips ASCII, accents, CJK, box-drawing, and emoji bytes accurately', () => {
  const samples = [
    '',
    'ls -la /nix/store\r',
    '>_ Shell · ◈ Trace · Caffè & Lavoro — €42',
    '┌──────────────────┐\n│ MinOS AgentShell │\n└──────────────────┘',
    '日本語テスト 🚀🦀✨ \x1b[38;2;56;189;248mCyan\x1b[0m',
  ];

  for (const sample of samples) {
    const b64 = encodeBase64Utf8(sample);
    assert.equal(decodeBase64Utf8(b64), sample);
  }

  // Raw binary roundtrip across 0..255
  const raw = new Uint8Array(256);
  for (let i = 0; i < 256; i += 1) raw[i] = i;
  const encoded = encodeBase64Bytes(raw);
  const decoded = decodeBase64Bytes(encoded);
  assert.deepEqual(Array.from(decoded), Array.from(raw));
});

test('Vt100Screen reassembles multi-byte UTF-8 codepoints split across separate PTY chunks', () => {
  const screen = new Vt100Screen({ cols: 40, rows: 5 });
  const rocketBytes = new TextEncoder().encode('🦀MinOS'); // 4-byte UTF-8 crab followed by ASCII
  // Split the 4-byte crab emoji right in the middle (2 bytes + rest)
  screen.writeBytes(rocketBytes.slice(0, 2));
  screen.writeBytes(rocketBytes.slice(2));
  assert.equal(screen.getLineText(0), '🦀MinOS');
});

// ============================================================================
// 2. Vt100Screen ANSI SGR Colors, Cursor Movements, Erase & Scrollback Tests
// ============================================================================

test('Vt100Screen parses SGR 16-color, 256-color (38;5;n), TrueColor (38;2;r;g;b), attributes, and OSC title', () => {
  let latestTitle = '';
  const screen = new Vt100Screen({
    cols: 60,
    rows: 10,
    onTitleChange: (t) => {
      latestTitle = t;
    },
  });

  // Set OSC 0 window title + write styled text segments
  screen.write('\x1b]0;carlo@minos:~/Devel/system\x07');
  assert.equal(screen.title, 'carlo@minos:~/Devel/system');
  assert.equal(latestTitle, 'carlo@minos:~/Devel/system');

  // 16-color bold bright green (`1;92`) + inverse (`7`)
  screen.write('\x1b[1;4;92mOK\x1b[0m ');
  // 256-color fg (`38;5;208` -> orange `#ff8700`) and bg (`48;5;236` -> `#303030`)
  screen.write('\x1b[38;5;208;48;5;236mWARN\x1b[0m ');
  // 24-bit TrueColor fg (`38;2;56;189;248` -> `#38bdf8`) + dim + inverse
  screen.write('\x1b[2;7;38;2;56;189;248;48;2;9;12;18mTRUE\x1b[0m');

  assert.equal(screen.getLineText(0), 'OK WARN TRUE');

  const okCell = screen.getCell(0, 0);
  assert.equal(okCell.ch, 'O');
  assert.equal(okCell.bold, true);
  assert.equal(okCell.underline, true);
  assert.equal(okCell.fg, '#6ee7b7');

  const warnCell = screen.getCell(0, 3);
  assert.equal(warnCell.ch, 'W');
  assert.equal(warnCell.fg, ansi256ToHex(208));
  assert.equal(warnCell.fg, '#ff8700');
  assert.equal(warnCell.bg, '#303030');

  const trueCell = screen.getCell(0, 8);
  assert.equal(trueCell.ch, 'T');
  assert.equal(trueCell.dim, true);
  assert.equal(trueCell.inverse, true);
  assert.equal(trueCell.fg, '#38bdf8');
  assert.equal(trueCell.bg, '#090c12');

  const html = screen.toHtml({ includeCursor: true });
  assert.match(html, /color:#6ee7b7/);
  assert.match(html, /color:#ff8700/);
  assert.match(html, /hl-term-cursor/);
});

test('Vt100Screen handles CSI cursor movements (A..H), CR/LF/BS/TAB, and erase modes (J, K)', () => {
  const screen = new Vt100Screen({ cols: 30, rows: 6 });

  // Write header, tab, backspace, CR overwrite
  screen.write('abc\x08Z\thi\r\nsecond-line\r\nthird-line');
  assert.equal(screen.getLineText(0), 'abZ     hi');
  assert.equal(screen.getLineText(1), 'second-line');
  assert.equal(screen.getLineText(2), 'third-line');

  // CUP `H`: jump to row 2, col 8 (1-based) and erase to end of line (`\x1b[0K`)
  screen.write('\x1b[2;8H\x1b[0KWORLD');
  assert.equal(screen.getLineText(1), 'second-WORLD');

  // Move up 1 (`A`), back 5 (`D`), forward 2 (`C`), down 2 (`B`), col 1 (`G`)
  screen.write('\x1b[1A\x1b[5D\x1b[2C!\x1b[2B\x1b[1G>');
  assert.equal(screen.getLineText(2), '>hird-line');

  // Erase entire line 3 (`\x1b[2K`)
  screen.write('\x1b[2K');
  assert.equal(screen.getLineText(2), '');

  // Erase entire display (`\x1b[2J`) + home (`\x1b[H`)
  screen.write('\x1b[2J\x1b[Hclean');
  assert.equal(screen.toPlainText(), 'clean');
});

test('Vt100Screen caps scrollback buffer at 2,000 lines', () => {
  const screen = new Vt100Screen({ cols: 24, rows: 5, maxScrollback: 2000 });
  for (let i = 1; i <= 2105; i += 1) {
    screen.write(`line-${i}\r\n`);
  }
  assert.equal(screen.scrollback.length, 2000);
  const oldestRetained = screen.scrollback[0].map((c) => c.ch).join('').trim();
  assert.equal(oldestRetained, 'line-102');
});

test('encodeTerminalKeyEvent encodes special keys & Ctrl chords while leaving Hood Latch shortcuts untouched', () => {
  assert.equal(encodeTerminalKeyEvent({ key: 'Enter' }), '\r');
  assert.equal(encodeTerminalKeyEvent({ key: 'Backspace' }), '\x7f');
  assert.equal(encodeTerminalKeyEvent({ key: 'Tab' }), '\t');
  assert.equal(encodeTerminalKeyEvent({ key: 'ArrowUp' }), '\x1b[A');
  assert.equal(encodeTerminalKeyEvent({ key: 'ArrowDown' }), '\x1b[B');
  assert.equal(encodeTerminalKeyEvent({ key: 'ArrowRight' }), '\x1b[C');
  assert.equal(encodeTerminalKeyEvent({ key: 'ArrowLeft' }), '\x1b[D');
  assert.equal(encodeTerminalKeyEvent({ key: 'c', ctrlKey: true }), '\x03');
  assert.equal(encodeTerminalKeyEvent({ key: 'd', ctrlKey: true }), '\x04');
  assert.equal(encodeTerminalKeyEvent({ key: 'l', ctrlKey: true }), '\x0c');

  // Must NOT swallow Ctrl+` or Ctrl+Shift+`
  assert.equal(
    encodeTerminalKeyEvent({ key: '`', code: 'Backquote', ctrlKey: true }),
    null
  );
  assert.equal(
    encodeTerminalKeyEvent({ key: '~', code: 'Backquote', ctrlKey: true, shiftKey: true }),
    null
  );
});

// ============================================================================
// 3. Trace Event Filtering, Token/Latency Summary & Harness Hot-Swap RPC Tests
// ============================================================================

test('filterTraceEvents, computeTraceSummary, and inferModelTierForFocus behave accurately', () => {
  const sampleEvents = [
    {
      seq: 1,
      kind: 'turn.start',
      harness: 'claude-code',
      model_tier: 'frontier',
      summary: 'Turn started for kernel build',
      payload: { prompt: 'cargo test -p minosd' },
    },
    {
      seq: 2,
      kind: 'tool.call',
      harness: 'claude-code',
      model_tier: 'frontier',
      summary: 'exec bash cargo test',
      payload: { tool: 'bash', cmd: 'cargo test --workspace' },
      duration_ms: 45,
      tokens_in: 120,
      tokens_out: 30,
    },
    {
      seq: 3,
      kind: 'ui.adapted',
      harness: 'claude-code',
      model_tier: 'frontier',
      summary: 'Switched topology to focus-zen',
      payload: { topology: 'focus-zen' },
      duration_ms: 12,
    },
    {
      seq: 4,
      kind: 'turn.end',
      harness: 'claude-code',
      model_tier: 'frontier',
      summary: 'Completed turn',
      payload: { ok: true },
      duration_ms: 820,
      tokens_in: 480,
      tokens_out: 190,
    },
  ];

  const summary = computeTraceSummary(sampleEvents);
  assert.equal(summary.totalEvents, 4);
  assert.equal(summary.tokensIn, 600);
  assert.equal(summary.tokensOut, 220);
  assert.equal(summary.totalTokens, 820);
  assert.equal(summary.totalDurationMs, 877);
  assert.equal(summary.toolCalls, 1);
  assert.equal(summary.turnEnds, 1);

  const onlyTools = filterTraceEvents(sampleEvents, {
    activeKinds: new Set(['tool.call', 'tool.result']),
  });
  assert.equal(onlyTools.length, 1);
  assert.equal(onlyTools[0].seq, 2);

  const payloadQuery = filterTraceEvents(sampleEvents, { query: 'focus-zen' });
  assert.equal(payloadQuery.length, 1);
  assert.equal(payloadQuery[0].kind, 'ui.adapted');

  assert.equal(inferModelTierForFocus(0), 'suspended');
  assert.equal(inferModelTierForFocus(10), 'local');
  assert.equal(inferModelTierForFocus(25), 'fast');
  assert.equal(inferModelTierForFocus(75), 'frontier');
});

test('TraceInspectorView loads minosd.trace.list, streams live trace.event, and triggers minosd.harness.switch', async () => {
  const { doc, win } = createFakeDocument();
  const calls = [];
  let wsListener = null;

  const bubble = {
    bubble_id: 'bub_kernel',
    room_id: 'lavoro',
    title: 'Kernel Audit',
    harness: 'claude-code',
    focus_pct: 70,
    model_tier: 'frontier',
    workspace_dir: '/Users/carlo/Devel/system',
  };

  const hood = initHoodLatch({
    document: doc,
    keyTarget: win,
    subscribe(fn) {
      wsListener = fn;
      return () => {
        wsListener = null;
      };
    },
    async rpc(method, params) {
      calls.push({ method, params });
      if (method === 'minosd.trace.list') {
        return {
          bubble_id: params.bubble_id,
          events: [
            {
              seq: 1,
              timestamp_ms: 1700000000000,
              bubble_id: 'bub_kernel',
              session_id: 'sess_1',
              harness: 'claude-code',
              model_tier: 'frontier',
              kind: 'turn.start',
              summary: 'Initial prompt',
              payload: { prompt: 'inspect pty.rs' },
            },
          ],
        };
      }
      if (method === 'minosd.harness.switch') {
        return {
          bubble: {
            ...bubble,
            harness: params.harness,
            focus_pct: params.focus_pct,
            model_tier: inferModelTierForFocus(params.focus_pct),
          },
        };
      }
      return {};
    },
  });

  const container = doc.createElement('div');
  const cleanup = hood.renderTraceLens({ container, bubble });
  await cleanup.ready;

  assert.equal(calls[0].method, 'minosd.trace.list');
  assert.deepEqual(calls[0].params, { bubble_id: 'bub_kernel', limit: 200 });
  assert.equal(cleanup.view.events.length, 1);

  // Stream a live WebSocket `trace.event` notification
  wsListener({
    jsonrpc: '2.0',
    method: 'minosd.event',
    type: 'trace.event',
    topic: 'trace',
    revision: 9,
    data: {
      seq: 2,
      timestamp_ms: 1700000000500,
      bubble_id: 'bub_kernel',
      session_id: 'sess_1',
      harness: 'claude-code',
      model_tier: 'frontier',
      kind: 'tool.call',
      summary: 'Read crates/minosd/src/pty.rs',
      payload: { path: 'crates/minosd/src/pty.rs' },
      tokens_in: 250,
      tokens_out: 64,
      duration_ms: 38,
    },
  });
  assert.equal(cleanup.view.events.length, 2);

  // Hot-swap harness mid-session to `codex` at `30%` focus (`fast` tier)
  const codexBtn = container
    .findAll((el) => el.dataset?.harness === 'codex')[0];
  assert.ok(codexBtn, 'codex pill button should be rendered');
  cleanup.view.currentFocusPct = 30;
  codexBtn.click();
  await new Promise((r) => setTimeout(r, 0));

  const switchCall = calls.find((c) => c.method === 'minosd.harness.switch');
  assert.deepEqual(switchCall, {
    method: 'minosd.harness.switch',
    params: {
      bubble_id: 'bub_kernel',
      harness: 'codex',
      focus_pct: 30,
    },
  });
  assert.equal(cleanup.view.currentHarness, 'codex');
  assert.equal(cleanup.view.currentModelTier, 'fast');

  cleanup();
  hood.destroy();
});

// ============================================================================
// 4. TerminalLensView PTY Open / History / Live Output / Base64 Input Tests
// ============================================================================

test('TerminalLensView wires minosd.pty.open, minosd.pty.history, live pty.output, and base64 minosd.pty.input', async () => {
  const { doc, win } = createFakeDocument();
  const calls = [];
  let wsListener = null;

  const hood = initHoodLatch({
    document: doc,
    keyTarget: win,
    subscribe(fn) {
      wsListener = fn;
      return () => {
        wsListener = null;
      };
    },
    async rpc(method, params) {
      calls.push({ method, params });
      if (method === 'minosd.pty.open') {
        return {
          pty_id: 'pty_42',
          workspace_dir: '/Users/carlo/Devel/system',
          cols: params.cols,
          rows: params.rows,
        };
      }
      if (method === 'minosd.pty.history') {
        return {
          pty_id: 'pty_42',
          seq_bytes: 12,
          data_b64: encodeBase64Utf8('minos$ '),
        };
      }
      return { ok: true };
    },
  });

  const container = doc.createElement('div');
  const cleanup = hood.renderTerminalLens({
    container,
    bubble: {
      bubble_id: 'bub_shell',
      workspace_dir: '/Users/carlo/Devel/system',
    },
  });
  await cleanup.ready;

  assert.equal(calls[0].method, 'minosd.pty.open');
  assert.equal(calls[1].method, 'minosd.pty.history');
  assert.equal(cleanup.view.ptyId, 'pty_42');
  assert.equal(cleanup.view.screen.getLineText(0), 'minos$');

  // Duplicate seq_bytes <= 12 should be ignored; seq_bytes 26 should append
  wsListener({
    type: 'pty.output',
    pty_id: 'pty_42',
    seq_bytes: 12,
    data_b64: encodeBase64Utf8('DUPLICATE'),
  });
  wsListener({
    type: 'pty.output',
    pty_id: 'pty_42',
    seq_bytes: 26,
    data_b64: encodeBase64Utf8('uname -a\r\nLinux'),
  });
  assert.equal(cleanup.view.screen.getLineText(0), 'minos$ uname -a');
  assert.equal(cleanup.view.screen.getLineText(1), 'Linux');

  // Simulate Ctrl+C keydown on terminal viewport
  cleanup.view.handleKeyDown(createFakeEvent('keydown', { key: 'c', ctrlKey: true }));
  await new Promise((r) => setTimeout(r, 0));

  const inputCall = calls.find((c) => c.method === 'minosd.pty.input');
  assert.ok(inputCall);
  assert.equal(inputCall.params.pty_id, 'pty_42');
  assert.equal(decodeBase64Utf8(inputCall.params.data_b64), '\x03');

  // Simulate multi-line paste (LF normalized to CR) and resize
  cleanup.view.handlePaste({
    preventDefault() {},
    clipboardData: {
      getData: () => 'echo ciao\npwd\n',
    },
  });
  await cleanup.view.resizeTerminal(120, 40);

  const pasteCall = calls.filter((c) => c.method === 'minosd.pty.input')[1];
  assert.equal(decodeBase64Utf8(pasteCall.params.data_b64), 'echo ciao\rpwd\r');

  const resizeCall = calls.find((c) => c.method === 'minosd.pty.resize');
  assert.deepEqual(resizeCall, {
    method: 'minosd.pty.resize',
    params: { pty_id: 'pty_42', cols: 120, rows: 40 },
  });

  // Clear button resets viewport buffer; Reconnect button opens a fresh PTY
  cleanup.view.clearBtn.click();
  assert.equal(cleanup.view.screen.toPlainText(), '');

  cleanup.view.reconnectBtn.click();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(calls.filter((c) => c.method === 'minosd.pty.open').length, 2);

  cleanup();
  hood.destroy();
});

// ============================================================================
// 5. Capture-Phase Ctrl+Backquote & Ctrl+Shift+Backquote Shortcut Handling
// ============================================================================

test('Ctrl+Backquote focuses Hub bubble into >_ Shell, cycles >_ Shell <-> ◈ Trace, and Ctrl+Shift+Backquote toggles Quake Supervisor', async () => {
  const { doc, win } = createFakeDocument();
  const calls = [];

  let mockState = {
    protocol_version: 'minosd/v1',
    revision: 1,
    active_room_id: 'lavoro',
    focused_bubble_id: null,
    rooms: [{ room_id: 'lavoro', title: 'Lavoro', icon: '⚙', working_dir: '/work' }],
    bubbles: [
      {
        bubble_id: 'bub_alpha',
        room_id: 'lavoro',
        title: 'Build AgentShell',
        status: 'running',
        focus_pct: 80,
        model_tier: 'frontier',
        harness: 'claude-code',
        archived: false,
        residency: { tier: 'active', slot_index: 0, pinned: false },
        lease_ids: ['lease_fs_1'],
        pty_ids: [],
        lens_ids: [],
        active_lens_id: null,
        workspace_dir: '/work/system',
      },
    ],
    lenses: [],
    approvals: [
      {
        approval_id: 'appr_1',
        bubble_id: 'bub_alpha',
        status: 'pending',
        confirm_token: 'tok_secret_123',
      },
    ],
    active_leases: [{ lease_id: 'lease_fs_1' }],
    ui_history: {
      ui_revision: 2,
      can_rollback: true,
      entries: [
        { ui_revision: 1, actor: 'user', reason: 'Boot defaults', timestamp_ms: 1700000000000 },
        { ui_revision: 2, actor: 'agent:bub_alpha', reason: 'Focus mode', timestamp_ms: 1700000005000 },
      ],
    },
  };

  const hood = initHoodLatch({
    document: doc,
    keyTarget: win,
    getSnapshot: () => mockState,
    async rpc(method, params) {
      calls.push({ method, params });
      if (method === 'minosd.state.get') {
        return mockState;
      }
      if (method === 'minosd.bubble.focus') {
        mockState = { ...mockState, focused_bubble_id: params.bubble_id };
        return { focused_bubble_id: params.bubble_id };
      }
      if (method === 'minosd.lens.open') {
        const ck = params.catalog_kind || params.spec?.catalog_kind;
        let existing = mockState.lenses.find(
          (l) => l.bubble_id === params.bubble_id && l.spec.catalog_kind === ck
        );
        if (!existing) {
          existing = {
            lens_id: `lns_${ck}`,
            room_id: 'lavoro',
            bubble_id: params.bubble_id,
            title: params.title,
            spec: { kind: 'catalog', catalog_kind: ck, props: {} },
          };
          mockState = { ...mockState, lenses: [...mockState.lenses, existing] };
        }
        mockState = {
          ...mockState,
          bubbles: mockState.bubbles.map((b) =>
            b.bubble_id === params.bubble_id ? { ...b, active_lens_id: existing.lens_id } : b
          ),
        };
        return { lens_id: existing.lens_id, lens: existing };
      }
      if (method === 'minosd.ui.get') {
        return {
          ui_revision: 2,
          computed_contrast: 12.4,
          history: mockState.ui_history.entries,
        };
      }
      if (method === 'minosd.ui.rollback') {
        return { ui_revision: 3, restored_from_ui_revision: 1 };
      }
      if (method === 'minosd.ui.reset') {
        return { ui_revision: 4 };
      }
      return { ok: true };
    },
  });

  // CSS stylesheet link injected idempotently in document.head
  assert.equal(doc.head.querySelectorAll('link[data-minos-hood-latch-css]').length, 1);

  assert.equal(
    isHoodLatchShellShortcut({ ctrlKey: true, shiftKey: false, altKey: false, metaKey: false, code: 'Backquote', key: '`' }),
    true
  );
  assert.equal(
    isSupervisorQuakeShortcut({ ctrlKey: true, shiftKey: true, altKey: false, metaKey: false, code: 'Backquote', key: '~' }),
    true
  );

  // 1) Press Ctrl+Backquote while in Hub -> focuses `bub_alpha` and opens `◈ Trace` + `>_ Shell` (active)
  const ctrlBackquoteEv = createFakeEvent('keydown', {
    key: '`',
    code: 'Backquote',
    ctrlKey: true,
    shiftKey: false,
  });
  win.dispatchEvent(ctrlBackquoteEv);
  assert.equal(ctrlBackquoteEv.defaultPrevented, true);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(mockState.focused_bubble_id, 'bub_alpha');
  assert.equal(mockState.bubbles[0].active_lens_id, 'lns_terminal');

  // 2) Press Ctrl+Backquote again inside focused bubble -> cycles active lens from `>_ Shell` to `◈ Trace`
  win.dispatchEvent(
    createFakeEvent('keydown', { key: '`', code: 'Backquote', ctrlKey: true, shiftKey: false })
  );
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(mockState.bubbles[0].active_lens_id, 'lns_trace');

  // 3) Press Ctrl+Shift+Backquote -> opens Quake Supervisor Overlay
  const quakeEv = createFakeEvent('keydown', {
    key: '~',
    code: 'Backquote',
    ctrlKey: true,
    shiftKey: true,
  });
  win.dispatchEvent(quakeEv);
  assert.equal(quakeEv.defaultPrevented, true);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(hood.supervisor.isOpen, true);

  // Test Panic Revoke + UI Rollback + Factory Reset + Raw JSON-RPC Console on Supervisor
  await hood.supervisor.executePanicRevoke();
  assert.ok(
    calls.some(
      (c) =>
        c.method === 'minosd.approval.resolve' &&
        c.params.approval_id === 'appr_1' &&
        c.params.confirm_token === 'tok_secret_123' &&
        c.params.decision === 'deny'
    )
  );
  assert.ok(
    calls.some(
      (c) =>
        c.method === 'minosd.harness.switch' &&
        c.params.bubble_id === 'bub_alpha' &&
        c.params.focus_pct === 0
    )
  );

  await hood.supervisor.rollbackUiStep();
  assert.ok(calls.some((c) => c.method === 'minosd.ui.rollback'));

  await hood.supervisor.factoryResetUi();
  assert.ok(calls.some((c) => c.method === 'minosd.ui.reset'));

  await hood.supervisor.executeRawRpc('minosd.status', '{}');
  assert.ok(calls.some((c) => c.method === 'minosd.status'));

  // 4) Press Escape -> closes Quake Supervisor Overlay cleanly
  win.dispatchEvent(createFakeEvent('keydown', { key: 'Escape' }));
  assert.equal(hood.supervisor.isOpen, false);

  hood.destroy();
});
