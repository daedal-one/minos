/* Tells the compositor (through `minosd.stage.update`) where the shell draws native windows, and
 * when one of its own menus or prompts has to be on top of them. */

const TICK_MS = 120;
/* minosd or the compositor may have restarted and lost the layout. */
const RESEND_MS = 5000;
const PIP = { w: 0.28, h: 0.3, margin: 20, bottom: 96 };

const OVERLAYS = [
  '.room-popover.open',
  '.sys-popover.open',
  '.calendar-drawer.open',
  '.sediment-popover.open',
  '.stream-popover.open',
  '.launcher-popup.open',
  '.desktop-context-menu.open',
  '.settings-backdrop.open',
  '#global-approval-slot > *',
  '#supervisor-overlay-slot > *',
].join(',');

const intersects = (a, b) =>
  a.width > 0 && a.height > 0 && a.left < b.left + b.width && b.left < a.left + a.width &&
  a.top < b.top + b.height && b.top < a.top + a.height;

/* Pure: rectangles in CSS pixels in, fractions of the screen out. */
export function computeStageLayout({ width, height, dockedId, dockRect, pipIds = [], overlayRects = [] }) {
  const boxes = [];
  if (dockedId && !pipIds.includes(dockedId) && dockRect?.width > 0 && dockRect?.height > 0) {
    boxes.push({ id: dockedId, left: dockRect.left, top: dockRect.top, width: dockRect.width, height: dockRect.height });
  }
  pipIds.forEach((id, i) => {
    const w = width * PIP.w;
    const h = height * PIP.h;
    boxes.push({
      id,
      left: width - w - PIP.margin,
      top: Math.max(PIP.margin, height - PIP.bottom - h - i * (h + PIP.margin)),
      width: w,
      height: h,
    });
  });
  return {
    overlay: boxes.some((box) => overlayRects.some((o) => intersects(o, box))),
    windows: boxes.map((b) => ({
      session_id: b.id,
      rect: [b.left / width, b.top / height, b.width / width, b.height / height].map((v) => Number(v.toFixed(5))),
    })),
  };
}

/* `getView()` returns `{ dockedId, pipIds }`, the sessions the shell shows now. */
export function startNativeStage({ rpc, getView }) {
  let seen = '';
  let sent = '';
  let sentAt = 0;
  const tick = () => {
    const { dockedId, pipIds } = getView();
    const shown = Boolean(dockedId || pipIds.length);
    const layout = computeStageLayout({
      width: window.innerWidth,
      height: window.innerHeight,
      dockedId,
      dockRect: dockedId ? document.querySelector('.native-window-viewport')?.getBoundingClientRect() : null,
      pipIds,
      overlayRects: shown ? [...document.querySelectorAll(OVERLAYS)].map((el) => el.getBoundingClientRect()) : [],
    });
    const key = JSON.stringify(layout);
    // While a panel slides in, resizing the window at every step would only make it flicker.
    const settled = key === seen;
    seen = key;
    const now = Date.now();
    if (!settled || (key === sent && now - sentAt < RESEND_MS)) return;
    sent = key;
    sentAt = now;
    rpc.call('minosd.stage.update', layout).catch(() => {
      sent = '';
    });
  };
  tick();
  return setInterval(tick, TICK_MS);
}
