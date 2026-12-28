import test from 'node:test';
import assert from 'node:assert/strict';
import { computeStageLayout } from '../src/stage/native-stage.js';

const screen = { width: 1000, height: 500 };
const dockRect = { left: 400, top: 100, width: 500, height: 300 };

test('a docked window gets the frame as fractions of the screen', () => {
  assert.deepEqual(computeStageLayout({ ...screen, dockedId: 'a', dockRect }), {
    overlay: false,
    windows: [{ session_id: 'a', rect: [0.4, 0.2, 0.5, 0.6] }],
  });
});

test('nothing is shown without a frame', () => {
  assert.deepEqual(computeStageLayout({ ...screen, dockedId: 'a', dockRect: null }).windows, []);
  assert.deepEqual(computeStageLayout({ ...screen, dockedId: null, dockRect }).windows, []);
});

test('only a menu that touches a window goes above the windows', () => {
  const at = (left, top) => [{ left, top, width: 50, height: 50 }];
  const overlay = (overlayRects) => computeStageLayout({ ...screen, dockedId: 'a', dockRect, overlayRects }).overlay;
  assert.equal(overlay(at(0, 0)), false);
  assert.equal(overlay(at(380, 120)), true);
  assert.equal(overlay([{ left: 450, top: 150, width: 0, height: 0 }]), false);
});

test('picture-in-picture windows stay on the screen and do not overlap', () => {
  const { windows } = computeStageLayout({ ...screen, dockedId: 'a', dockRect, pipIds: ['a', 'b'] });
  assert.deepEqual(windows.map((w) => w.session_id), ['a', 'b']);
  const [a, b] = windows.map((w) => w.rect);
  assert.ok(b[1] + b[3] <= a[1]);
  for (const [x, y, w, h] of [a, b]) assert.ok(x >= 0 && y >= 0 && x + w <= 1 && y + h <= 1);
});
