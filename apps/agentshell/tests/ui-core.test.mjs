import test from 'node:test';
import assert from 'node:assert/strict';

import {
  applyUiProfilePatch,
  computeTopologyLayout,
  contrastRatioHex,
  createDefaultUiProfile,
  ERR_GUARDRAIL_CONTRAST,
  ERR_PROTECTED_CHROME,
  ERR_SANITIZATION_FAILED,
  parseNaturalUiIntent,
  ProfileEngine,
  relativeLuminanceHex,
  STUDIO_PRESETS,
  validateUiProfile,
} from '../src/adaptation/profile-engine.js';

import { IdleFpsGovernor, SHADER_PRESET_INDEX, WebGLStage } from '../src/stage/webgl-stage.js';

import {
  createSeedSnapshot,
  ERR_APPROVAL_TOKEN_INVALID,
  ERR_POP_EXPIRED,
  MinosdRpcClient,
  OfflineMinosdSimulator,
  tierForFocus,
} from '../src/core/rpc-client.js';

// ============================================================================
// 1. WCAG 2.1 AA Luminance & Contrast Math
// ============================================================================

test('WCAG 2.1 luminance and contrast ratio math matches normative thresholds', () => {
  assert.equal(relativeLuminanceHex('#000000'), 0);
  assert.ok(Math.abs(relativeLuminanceHex('#FFFFFF') - 1.0) < 1e-9);
  assert.ok(Math.abs(contrastRatioHex('#FFFFFF', '#000000') - 21.0) < 1e-6);
  assert.ok(Math.abs(contrastRatioHex('#38BDF8', '#38BDF8') - 1.0) < 1e-6);

  const def = createDefaultUiProfile();
  const computed = validateUiProfile(def);
  assert.ok(computed.text_primary_vs_void >= 4.5);
  assert.ok(computed.text_primary_vs_blended_surface >= 4.5);
  assert.ok(computed.text_secondary_vs_void >= 3.0);
  assert.ok(computed.text_secondary_vs_blended_surface >= 3.0);

  // Every curated Studio preset must strictly pass WCAG AA & bounds validation
  for (const preset of STUDIO_PRESETS) {
    const res = applyUiProfilePatch(def, preset.patch, preset.reason);
    assert.ok(
      res.computed_contrast.text_primary_vs_blended_surface >= 4.5,
      `Preset ${preset.id} failed WCAG AA primary contrast`
    );
    assert.ok(
      res.computed_contrast.text_secondary_vs_blended_surface >= 3.0,
      `Preset ${preset.id} failed secondary contrast`
    );
  }
});

// ============================================================================
// 2. Client-Side Guardrail Enforcer & Safe Fallback
// ============================================================================

test('Guardrails reject low-contrast palettes, disabled trust anchors, reserved shortcuts, and injection', () => {
  const base = createDefaultUiProfile();

  // A. Contrast violation (< 4.5:1)
  assert.throws(
    () =>
      applyUiProfilePatch(base, {
        palette: { bg_void: '#101216', text_primary: '#262A33' },
      }),
    (err) => err.code === ERR_GUARDRAIL_CONTRAST
  );

  // B. Attempt to hide Protected OS Trust Chrome (both flat & nested)
  for (const forbiddenPatch of [
    { panic_revoke_visible: false },
    { trust_anchors: { approval_gates_enforced: false } },
    { trust_anchors: { omni_input_visible: false } },
    { reset_ui_accessible: false },
  ]) {
    assert.throws(
      () => applyUiProfilePatch(base, forbiddenPatch),
      (err) => err.code === ERR_PROTECTED_CHROME
    );
  }

  // C. Attempt to rebind reserved OS trust shortcuts (`Ctrl+Backquote`, `Ctrl+Alt+R`, `Escape`, `Super`)
  assert.throws(
    () =>
      applyUiProfilePatch(base, {
        navigation: { custom_keybindings: { 'lens.open_todo': 'ctrl+`' } },
      }),
      (err) => err.code === ERR_PROTECTED_CHROME
  );
  assert.throws(
    () =>
      applyUiProfilePatch(base, {
        navigation: { custom_keybindings: { 'lens.next': 'Ctrl+Alt+R' } },
      }),
    (err) => err.code === ERR_PROTECTED_CHROME
  );
  assert.throws(
    () =>
      applyUiProfilePatch(base, {
        navigation: { custom_keybindings: { panic_revoke: 'Alt+P' } },
      }),
    (err) => err.code === ERR_PROTECTED_CHROME
  );

  // D. CSS / Script injection in reason or perspective strings
  assert.throws(
    () => applyUiProfilePatch(base, { topology: 'grid-bento' }, 'bad; url(javascript:alert(1))'),
    (err) => err.code === ERR_SANITIZATION_FAILED
  );
});

test('ProfileEngine falls back to last valid profile on hostile update and enforces DOM trust anchors', () => {
  const vars = new Map();
  const mockAnchors = [
    {
      attr: 'panic-revoke',
      hidden: true,
      ariaHidden: 'true',
      style: {
        display: 'none',
        visibility: 'hidden',
        opacity: '0.1',
        pointerEvents: 'none',
        removeProperty(prop) {
          delete this[prop];
        },
      },
      getAttribute(name) {
        if (name === 'data-trust-anchor') return this.attr;
        if (name === 'aria-hidden') return this.ariaHidden;
        return null;
      },
      removeAttribute(name) {
        if (name === 'hidden') this.hidden = false;
        if (name === 'aria-hidden') this.ariaHidden = null;
      },
    },
  ];

  const mockDoc = {
    documentElement: {
      dataset: {},
      style: {
        colorScheme: '',
        setProperty(k, v) {
          vars.set(k, v);
        },
      },
    },
    querySelectorAll(sel) {
      return sel === '[data-trust-anchor]' ? mockAnchors : [];
    },
  };

  const engine = new ProfileEngine({ doc: mockDoc });
  const lightAdapted = applyUiProfilePatch(
    engine.getProfile(),
    { theme_mode: 'light', topology: 'docked-columns', lens_nav_style: 'keybind-tabs' },
    'Switch to light columns'
  );
  const okRes = engine.applyProfile(lightAdapted.profile);
  assert.equal(okRes.accepted, true);
  assert.equal(mockDoc.documentElement.dataset.theme, 'light');
  assert.equal(mockDoc.documentElement.dataset.topology, 'docked-columns');
  assert.equal(mockDoc.documentElement.dataset.lensNav, 'keybind-tabs');

  // Verify hostile DOM styles on Protected Trust Anchor were forcibly cleared!
  assert.equal(mockAnchors[0].hidden, false);
  assert.equal(mockAnchors[0].ariaHidden, null);
  assert.equal(mockAnchors[0].style.display, undefined);
  assert.equal(mockAnchors[0].style.visibility, 'visible');
  assert.equal(mockAnchors[0].style.opacity, '1');
  assert.equal(mockAnchors[0].style.pointerEvents, 'auto');

  // Now feed a corrupt unreadable profile directly into applyProfile:
  const corrupt = createDefaultUiProfile();
  corrupt.styles.palette.text_primary = '#0C0F15'; // 1.02:1 contrast against #0B0E14
  const badRes = engine.applyProfile(corrupt);
  assert.equal(badRes.accepted, false);
  assert.equal(badRes.error.code, ERR_GUARDRAIL_CONTRAST);
  // Retains last valid profile (`light` + `docked-columns`)!
  assert.equal(engine.getProfile().styles.theme_mode, 'light');
  assert.equal(engine.getProfile().layout.topology, 'docked-columns');
});

test('Natural language UI intent parser handles Italian & English customization prompts', () => {
  assert.deepEqual(parseNaturalUiIntent('personalizza ui'), { kind: 'open_studio' });

  const intent = parseNaturalUiIntent('rendi la UI minimalista chiara con colonne');
  assert.equal(intent.kind, 'adapt');
  assert.equal(intent.patch.styles.theme_mode, 'light');
  assert.equal(intent.patch.styles.shader_preset, 'minimal-matte');
  assert.equal(intent.patch.layout.topology, 'docked-columns');
});

// ============================================================================
// 3. Idle FPS Power Governor (60fps -> ~8fps after 1.5s, 0fps on reduced_motion)
// ============================================================================

test('IdleFpsGovernor drops from 60fps to 8fps after 1.5s stillness and sleeps under reduced_motion', () => {
  assert.deepEqual(Object.keys(SHADER_PRESET_INDEX), [
    'metaball-aurora',
    'calm-paper',
    'cyber-grid',
    'minimal-matte',
  ]);

  const gov = new IdleFpsGovernor({ nowMs: 0 });
  assert.equal(gov.getState(100).mode, 'active');
  assert.equal(gov.getState(100).targetFps, 60);
  assert.equal(gov.shouldRenderFrame(100), true);
  assert.equal(gov.shouldRenderFrame(104), false); // throttled within 16.6ms
  assert.equal(gov.shouldRenderFrame(118), true);

  // After 1,500ms of zero activity -> drops to 8fps (125ms interval)
  const idleState = gov.getState(1600);
  assert.equal(idleState.mode, 'idle');
  assert.equal(idleState.targetFps, 8);
  assert.equal(gov.shouldRenderFrame(1600), true);
  assert.equal(gov.shouldRenderFrame(1650), false); // < 125ms
  assert.equal(gov.shouldRenderFrame(1730), true); // >= 125ms

  // Continuous voice / hold-to-pop tension wakes immediately back to 60fps
  gov.setContinuousActivity({ holdPopActive: true }, 1800);
  assert.equal(gov.getState(4000).mode, 'active');
  assert.equal(gov.getState(4000).targetFps, 60);

  // Releasing tension returns to 8fps after another 1.5s
  gov.setContinuousActivity({ holdPopActive: false }, 4000);
  assert.equal(gov.getState(5600).mode, 'idle');

  // Enabling reduced_motion renders 1 static frame then sleeps at 0fps
  gov.setReducedMotion(true, 5700);
  assert.equal(gov.shouldRenderFrame(5700), true);
  assert.equal(gov.getState(5750).mode, 'sleep');
  assert.equal(gov.getState(5750).targetFps, 0);
  assert.equal(gov.shouldRenderFrame(6000), false);
});

// ============================================================================
// 4. Spatial Topology Geometry Engine (4 Topologies + Split Detail)
// ============================================================================

test('computeTopologyLayout computes distinct valid coordinates across all 4 topologies', () => {
  const seed = createSeedSnapshot(1000);
  const workspaceActive = seed.bubbles.filter((b) => b.room_id === 'workspace' && !b.archived);
  assert.equal(workspaceActive.length, 4);

  const orbital = computeTopologyLayout({
    bubbles: workspaceActive,
    focusedBubbleId: 'email-davide',
    topology: 'orbital-cluster',
    viewportWidth: 1440,
    viewportHeight: 900,
  });
  assert.equal(orbital.length, 4);
  assert.equal(orbital[0].role, 'orbital-hero');

  const columns = computeTopologyLayout({
    bubbles: workspaceActive,
    focusedBubbleId: 'email-davide',
    topology: 'docked-columns',
    viewportWidth: 1440,
    viewportHeight: 900,
  });
  // All bubbles in `docked-columns` align cleanly on the same left dock rail X coordinate
  const uniqueColumnXs = new Set(columns.map((c) => c.x));
  assert.equal(uniqueColumnXs.size, 1);
  assert.ok(columns[0].y < columns[1].y && columns[1].y < columns[2].y);

  const zen = computeTopologyLayout({
    bubbles: workspaceActive,
    focusedBubbleId: 'query-engine',
    topology: 'focus-zen',
    viewportWidth: 1440,
    viewportHeight: 900,
  });
  const zenHero = zen.find((z) => z.bubble_id === 'query-engine');
  assert.equal(zenHero.role, 'zen-hero');
  assert.equal(zenHero.x, 720);
  assert.equal(zen.filter((z) => z.role === 'zen-whisper').length, 3);

  const bento = computeTopologyLayout({
    bubbles: workspaceActive,
    focusedBubbleId: 'email-davide',
    topology: 'grid-bento',
    viewportWidth: 1440,
    viewportHeight: 900,
  });
  assert.equal(bento.length, 4);
  assert.notEqual(bento[0].x, bento[1].x);
  assert.notEqual(bento[0].y, bento[2].y);

  const detail = computeTopologyLayout({
    bubbles: workspaceActive,
    focusedBubbleId: 'email-davide',
    viewMode: 'detail',
    detailSplitRatio: 0.4,
    viewportWidth: 1440,
    viewportHeight: 900,
  });
  const detailHero = detail.find((d) => d.bubble_id === 'email-davide');
  assert.equal(detailHero.role, 'hero-detail');
  assert.ok(detailHero.x < 1440 * 0.4);
});

// ============================================================================
// 5. Offline & Online `MinosdRpcClient` Store State
// ============================================================================

test('OfflineMinosdSimulator handles Sediment overflow, Hold-to-Pop 8s Undo, Approvals, and UI Rollback', async () => {
  let fakeNow = 10_000;
  const sim = new OfflineMinosdSimulator({ nowFn: () => fakeNow });

  const initial = await sim.dispatch('minosd.state.get', {});
  assert.equal(initial.active_room_id, 'workspace');
  assert.deepEqual(
    initial.rooms.map((r) => r.room_id),
    ['workspace', 'lavoro', 'personale']
  );
  assert.equal(tierForFocus(45), 'frontier');
  assert.equal(tierForFocus(30), 'fast');
  assert.equal(tierForFocus(10), 'local');
  assert.equal(tierForFocus(0), 'suspended');

  // Capacity overflow: default max_active_bubbles = 5; workspace has 4 active -> creating 2 more evicts 1 to Sediment
  const c1 = await sim.dispatch('minosd.bubble.create', { room_id: 'workspace', title: 'Bolla 5' });
  assert.equal(c1.evicted_bubble_ids.length, 0);
  const c2 = await sim.dispatch('minosd.bubble.create', { room_id: 'workspace', title: 'Bolla 6' });
  assert.equal(c2.evicted_bubble_ids.length, 1);

  // Hold-to-Pop + Restore within 8s Undo window
  const popRes = await sim.dispatch('minosd.bubble.pop', { bubble_id: 'query-engine' });
  assert.equal(popRes.undo_window_ms, 8000);
  fakeNow += 4000; // 4.0s elapsed (< 8.0s)
  const restored = await sim.dispatch('minosd.bubble.restore', { bubble_id: 'query-engine' });
  assert.equal(restored.bubble_id, 'query-engine');

  // Hold-to-Pop expiry after >8s
  await sim.dispatch('minosd.bubble.pop', { bubble_id: 'indexer' });
  fakeNow += 8500;
  await assert.rejects(
    () => sim.dispatch('minosd.bubble.restore', { bubble_id: 'indexer' }),
    (err) => err.code === ERR_POP_EXPIRED
  );

  // Approval Gate confirm_token verification
  await sim.dispatch('minosd.bubble.send', {
    bubble_id: 'email-davide',
    prompt: 'Invia email a Davide con tabella SLA',
  });
  const snapWithGate = sim.getSnapshot();
  const gate = snapWithGate.approvals.find((a) => a.status === 'pending');
  assert.ok(gate && gate.confirm_token);

  await assert.rejects(
    () =>
      sim.dispatch('minosd.approval.resolve', {
        approval_id: gate.approval_id,
        confirm_token: 'wrong_token',
        decision: 'allow_once',
      }),
    (err) => err.code === ERR_APPROVAL_TOKEN_INVALID
  );
  const resolved = await sim.dispatch('minosd.approval.resolve', {
    approval_id: gate.approval_id,
    confirm_token: gate.confirm_token,
    decision: 'allow_once',
  });
  assert.equal(resolved.status, 'approved');

  // UI Adapt -> Rollback -> Reset
  const adapted = await sim.dispatch('minosd.ui.adapt', {
    patch: { topology: 'grid-bento', shader_preset: 'cyber-grid' },
    reason: 'Switch to cyber bento',
  });
  assert.equal(adapted.ui_revision, 2);
  assert.equal(adapted.profile.layout.topology, 'grid-bento');

  const rolled = await sim.dispatch('minosd.ui.rollback', {});
  assert.equal(rolled.profile.layout.topology, 'orbital-cluster');

  const reset = await sim.dispatch('minosd.ui.reset', { reason: 'Test reset' });
  assert.equal(reset.ui_revision, 1);
});

test('MinosdRpcClient connects over WebSocket JSON-RPC 2.0, handles live DaemonEvents, and falls back offline', async () => {
  const backendSim = new OfflineMinosdSimulator();
  let lastSocket = null;

  class MockWebSocket {
    constructor(url) {
      this.url = url;
      this.readyState = 0;
      lastSocket = this;
      backendSim.onEvent = (ev) => {
        if (this.readyState === 1 && this.onmessage) {
          this.onmessage({ data: JSON.stringify(ev) });
        }
      };
      setTimeout(() => {
        this.readyState = 1;
        this.onopen?.();
      }, 5);
    }

    send(raw) {
      const req = JSON.parse(raw);
      backendSim
        .dispatch(req.method, req.params)
        .then((result) => {
          this.onmessage?.({
            data: JSON.stringify({ jsonrpc: '2.0', id: req.id, result }),
          });
        })
        .catch((err) => {
          this.onmessage?.({
            data: JSON.stringify({
              jsonrpc: '2.0',
              id: req.id,
              error: { code: err.code || -32603, message: err.message },
            }),
          });
        });
    }

    close() {
      this.readyState = 3;
      this.onclose?.();
    }
  }

  const receivedEvents = [];
  const client = new MinosdRpcClient({
    wsUrl: 'ws://127.0.0.1:4319/ws',
    httpBaseUrl: 'http://127.0.0.1:4319',
    autoReconnect: false,
    WebSocketImpl: MockWebSocket,
  });
  client.onEvent((ev) => receivedEvents.push(ev.type));

  const snap = await client.connect();
  assert.equal(client.getMode(), 'ws');
  assert.equal(snap.active_room_id, 'workspace');

  await client.call('minosd.room.switch', { room_id: 'lavoro' });
  assert.equal(client.getSnapshot().active_room_id, 'lavoro');
  assert.ok(receivedEvents.includes('state.updated'));

  // Simulate daemon disconnect -> client seamlessly switches to offline mode
  lastSocket.close();
  assert.equal(client.getMode(), 'offline');
  const offlineRes = await client.call('minosd.room.switch', { room_id: 'personale' });
  assert.equal(offlineRes.active_room_id, 'personale');

  client.destroy();
});

test('WebGLStage sizes WebGL2 framebuffer at 0.5x DPR and advances spring/mote/pop physics cleanly', () => {
  let drawCalls = 0;
  const mockGl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    TRIANGLES: 0x0004,
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    deleteShader: () => {},
    createProgram: () => ({}),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    deleteProgram: () => {},
    createVertexArray: () => ({}),
    deleteVertexArray: () => {},
    getUniformLocation: (_p, name) => ({ name }),
    viewport: () => {},
    useProgram: () => {},
    bindVertexArray: () => {},
    uniform1f: () => {},
    uniform1i: () => {},
    uniform2f: () => {},
    uniform3fv: () => {},
    uniform4fv: () => {},
    drawArrays: () => {
      drawCalls += 1;
    },
  };

  const mock2d = {
    save: () => {},
    restore: () => {},
    setTransform: () => {},
    clearRect: () => {},
    beginPath: () => {},
    moveTo: () => {},
    lineTo: () => {},
    arc: () => {},
    quadraticCurveTo: () => {},
    bezierCurveTo: () => {},
    stroke: () => {},
    fill: () => {},
    createLinearGradient: () => ({ addColorStop: () => {} }),
  };

  const glCanvas = {
    width: 0,
    height: 0,
    getContext: (kind) => (kind === 'webgl2' ? mockGl : null),
  };
  const fxCanvas = {
    width: 0,
    height: 0,
    getContext: (kind) => (kind === '2d' ? mock2d : null),
  };

  const stage = new WebGLStage({ glCanvas, fxCanvas });
  stage.width = 1440;
  stage.height = 900;
  stage.dpr = 2;
  stage.resize();

  // Half-resolution (0.5x DPR): 1440 * 2 * 0.5 = 1440, while FX overlay is full DPR (2880)
  assert.equal(glCanvas.width, 1440);
  assert.equal(glCanvas.height, 900);
  assert.equal(fxCanvas.width, 2880);
  assert.equal(fxCanvas.height, 1800);

  const seed = createSeedSnapshot(1000);
  const items = computeTopologyLayout({
    bubbles: seed.bubbles.filter((b) => b.room_id === 'workspace' && !b.archived),
    focusedBubbleId: 'email-davide',
  });
  stage.syncLayoutTargets({ layoutItems: items, focusedBubbleId: 'email-davide', viewMode: 'detail', lensCount: 3 });
  stage.spawnThoughtMotes({ sourceX: 720, sourceY: 850, count: 4 });
  stage.setHoldToPopState({ bubbleId: 'email-davide', progress: 0.65 });
  stage._tick(100);
  assert.ok(drawCalls >= 1);
  stage.triggerPopBurst('email-davide');
  assert.equal(stage.popSparks.length, 22);
  stage.destroy();
});

