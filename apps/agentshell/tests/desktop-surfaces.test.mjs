import test from 'node:test';
import assert from 'node:assert/strict';

import {
  addCalendarEvent,
  computeActivityRelevance,
  COSMIC_ACCENT_SWATCHES,
  createDesktopStore,
  ejectUsbVolumeLocal,
  formatBytes,
  markAllSystemAlertsRead,
  mountUsbVolumeLocal,
  NATIVE_APP_CATALOG,
  searchLauncherItems,
  sendCommsReply,
  stageCopyToUsbVolume,
  totalUnreadHumanComms,
  totalUnreadSystemAlerts,
} from '../src/desktop/desktop-store.js';

test('Orizzonte unified launcher resolves real Wayland apps, URLs, YouTube, and AI continuum without web clones', () => {
  const store = createDesktopStore();

  const defaults = searchLauncherItems('', store);
  assert.equal(defaults.length, 6);
  assert.equal(defaults[0].type, 'native-app');
  assert.equal(defaults[0].appId, 'firefox');
  assert.ok(NATIVE_APP_CATALOG.some((a) => a.id === 'wordcraft' && a.supportsMcp));

  const craftMatches = searchLauncherItems('wordcraft', store);
  assert.equal(craftMatches[0].type, 'native-app');
  assert.equal(craftMatches[0].appId, 'wordcraft');
  assert.equal(craftMatches[craftMatches.length - 1].type, 'ai');

  const ytUrlMatches = searchLauncherItems('https://youtu.be/dQw4w9WgXcQ', store);
  assert.equal(ytUrlMatches[0].type, 'native-app');
  assert.equal(ytUrlMatches[0].appId, 'firefox');
  assert.equal(ytUrlMatches[0].target, 'https://youtu.be/dQw4w9WgXcQ');

  const webUrlMatches = searchLauncherItems('news.ycombinator.com', store);
  assert.equal(webUrlMatches[0].type, 'native-app');
  assert.equal(webUrlMatches[0].appId, 'firefox');
  assert.equal(webUrlMatches[0].target, 'https://news.ycombinator.com');
});

test('Automatic attention-relevance sizing prioritizes approvals, active work, and bound native apps without manual Focus %', () => {
  const idleParked = computeActivityRelevance({ status: 'parked', nativeApps: {} }, false);
  const bgRunning = computeActivityRelevance({ status: 'background', nativeApps: {} }, false);
  const withNativeApp = computeActivityRelevance(
    { status: 'paused', nativeApps: { 'native-1': { app_id: 'wordcraft' } } },
    false
  );
  const activeFocused = computeActivityRelevance({ status: 'active', nativeApps: {} }, true);
  const awaitingApproval = computeActivityRelevance({ status: 'active', awaitingApproval: true }, false);

  assert.ok(awaitingApproval > activeFocused);
  assert.ok(activeFocused > withNativeApp);
  assert.ok(withNativeApp > bgRunning);
  assert.ok(bgRunning > idleParked);
});

test('USB stick copy, Undo, safe eject, and remount update volume space and launcher visibility', () => {
  const store = createDesktopStore();
  assert.equal(store.volumes.length, 0);
  store.volumes.push({
    id: 'usb-test-drive',
    label: 'Test USB 32GB',
    mountPoint: '/run/media/user/Test USB 32GB',
    device: '/dev/sdb1',
    fsType: 'exFAT',
    totalBytes: 32_000_000_000,
    freeBytes: 24_800_000_000,
    mounted: true,
    fileNames: [],
  });
  const initialFree = store.volumes[0].freeBytes;

  const res = stageCopyToUsbVolume(store, '~/Documents/report.pdf', 4_820_000);
  assert.equal(res.ok, true);
  assert.equal(res.fileName, 'report.pdf');
  assert.ok(store.volumes[0].freeBytes < initialFree);
  assert.equal(formatBytes(32_000_000_000), '32,0 GB');

  // Undo restores free space and removes copied entry
  res.undo();
  assert.equal(store.volumes[0].freeBytes, initialFree);

  // Safe eject hides USB mount shortcut from launcher search until remounted
  assert.ok(searchLauncherItems('chiavetta usb', store).some((m) => m.appId === 'cosmic-files' && m.target));
  const ej = ejectUsbVolumeLocal(store, 'usb-test-drive');
  assert.equal(ej.ok, true);
  assert.ok(!searchLauncherItems('chiavetta usb', store).some((m) => Boolean(m.target)));

  mountUsbVolumeLocal(store, 'usb-test-drive');
  assert.ok(searchLauncherItems('chiavetta usb', store).some((m) => m.appId === 'cosmic-files' && m.target));
});

test('Human Comms stay strictly separated from Clock System Alerts (Avvisi) and COSMIC theme defaults match libcosmic', () => {
  const store = createDesktopStore();
  assert.equal(store.appearanceMode, 'organic');
  assert.equal(store.cosmicTheme.accent_hex, '#63D0DF');
  assert.equal(store.cosmicTheme.is_frosted, true);
  assert.equal(store.cosmicTheme.roundness, 'round');
  assert.equal(store.cosmicTheme.interface_font, 'Fira Sans');
  assert.equal(COSMIC_ACCENT_SWATCHES.length, 9);
  assert.equal(totalUnreadHumanComms(store), 0);
  assert.equal(totalUnreadSystemAlerts(store), 0);

  store.commsThreads.push({
    id: 'chat-peer',
    contact: 'Alex',
    avatar: 'AX',
    channel: 'UXP',
    appUrl: 'https://example.com',
    color: '#2ef2b8',
    time: '11:42',
    unread: 2,
    messages: [{ from: 'them', time: '11:42', text: 'Ping' }],
  });
  store.systemAlerts.push(
    { id: 'a1', source: 'Sistema', time: '11:00', title: 'Test 1', body: 'ok', read: false },
    { id: 'a2', source: 'Sistema', time: '11:05', title: 'Test 2', body: 'ok', read: false }
  );

  const unreadHumanBefore = totalUnreadHumanComms(store);
  const unreadAlertsBefore = totalUnreadSystemAlerts(store);
  assert.equal(unreadHumanBefore, 2);
  assert.equal(unreadAlertsBefore, 2);

  // Replying to human chat decreases human Comms unread count without touching System Alerts
  const reply = sendCommsReply(store, 'chat-peer', 'Done!');
  assert.ok(reply);
  assert.equal(totalUnreadHumanComms(store), 0);
  assert.equal(totalUnreadSystemAlerts(store), 2);

  // Clearing System Alerts in Clock drawer leaves human Comms untouched
  markAllSystemAlertsRead(store);
  assert.equal(totalUnreadSystemAlerts(store), 0);
  assert.equal(totalUnreadHumanComms(store), 0);

  const added = addCalendarEvent(store, {
    title: 'Demo AgentShell Desktop',
    time: '17:00',
    endTime: '17:30',
  });
  assert.equal(added.title, 'Demo AgentShell Desktop');
  assert.ok(store.calendarEvents.some((e) => e.id === added.id));
});
