import test from 'node:test';
import assert from 'node:assert/strict';

import {
  addCalendarEvent,
  applyCraftAiEdit,
  copyFileToVolume,
  createDesktopStore,
  ejectVolume,
  formatBytes,
  mountVolume,
  searchLauncherItems,
  sendCommsReply,
  totalUnreadComms,
} from '../src/desktop/desktop-store.js';
import { extractYoutubeEmbedId } from '../src/desktop/desktop-surfaces.js';

test('Orizzonte unified launcher matches Craft apps, files, YouTube/URLs, and preserves AI continuum', () => {
  const store = createDesktopStore();

  const defaults = searchLauncherItems('', store);
  assert.equal(defaults.length, 5);
  assert.equal(defaults[0].type, 'app');

  const craftMatches = searchLauncherItems('wordcraft', store);
  assert.equal(craftMatches[0].type, 'app');
  assert.equal(craftMatches[0].appId, 'wordcraft');
  assert.equal(craftMatches[craftMatches.length - 1].type, 'ai');

  const fileMatches = searchLauncherItems('Budget_Q4', store);
  assert.ok(fileMatches.some((m) => m.type === 'file' && m.fileId === 'file-budget-pdf'));

  const ytUrlMatches = searchLauncherItems('https://youtu.be/dQw4w9WgXcQ', store);
  assert.equal(ytUrlMatches[0].type, 'youtube-url');
  assert.equal(extractYoutubeEmbedId('https://youtu.be/dQw4w9WgXcQ'), 'dQw4w9WgXcQ');
  assert.equal(extractYoutubeEmbedId('https://www.youtube.com/watch?v=abc123XYZ_-'), 'abc123XYZ_-');

  const webUrlMatches = searchLauncherItems('news.ycombinator.com', store);
  assert.equal(webUrlMatches[0].type, 'url');
  assert.equal(webUrlMatches[0].url, 'https://news.ycombinator.com');
});

test('USB stick copy, Undo, safe eject, and remount update volume space and launcher visibility', () => {
  const store = createDesktopStore();
  const initialFree = store.volumes[0].freeBytes;

  const res = copyFileToVolume(store, 'file-budget-pdf', 'usb-kingston');
  assert.equal(res.ok, true);
  assert.equal(res.file.volumeId, 'usb-kingston');
  assert.ok(store.volumes[0].freeBytes < initialFree);
  assert.equal(formatBytes(32_000_000_000), '32,0 GB');

  // Undo restores free space and removes copied entry
  res.undo();
  assert.equal(store.volumes[0].freeBytes, initialFree);

  // Safe eject hides USB files from launcher search until remounted
  assert.ok(searchLauncherItems('Slide_Kickoff', store).some((m) => m.type === 'file'));
  const ej = ejectVolume(store, 'usb-kingston');
  assert.equal(ej.ok, true);
  assert.ok(!searchLauncherItems('Slide_Kickoff', store).some((m) => m.type === 'file'));

  mountVolume(store, 'usb-kingston');
  assert.ok(searchLauncherItems('Slide_Kickoff', store).some((m) => m.type === 'file'));
});

test('ArtCraft live AI co-editing updates WordCraft, PdfCraft, PhotoCraft, and VectorCraft documents', () => {
  const store = createDesktopStore();

  const docRowsBefore = store.files.find((f) => f.id === 'file-contratto-doc').docData.table.length;
  const wcMsg = applyCraftAiEdit(store, 'file-contratto-doc', 'Aggiungi una riga alla tabella costi');
  assert.ok(wcMsg.includes('WordCraft'));
  assert.equal(
    store.files.find((f) => f.id === 'file-contratto-doc').docData.table.length,
    docRowsBefore + 1
  );

  const pdfMsg = applyCraftAiEdit(store, 'file-budget-pdf', 'Firma questo PDF');
  assert.ok(pdfMsg.includes('Firma'));
  assert.equal(store.files.find((f) => f.id === 'file-budget-pdf').pdfData.signed, true);

  const photoMsg = applyCraftAiEdit(store, 'file-foto-studio', 'Rendi i toni più caldo tramonto');
  assert.ok(photoMsg.includes('PhotoCraft'));
  assert.equal(store.files.find((f) => f.id === 'file-foto-studio').photoData.preset, 'Caldo editoriale');

  const vecMsg = applyCraftAiEdit(store, 'file-schema-svg', 'Archiviazione su USB');
  assert.ok(vecMsg.includes('VectorCraft'));
  assert.equal(store.files.find((f) => f.id === 'file-schema-svg').vectorData.nodes.length, 4);
});

test('Calendar event creation and unified Comms replies update unread badge state', () => {
  const store = createDesktopStore();
  const unreadBefore = totalUnreadComms(store);
  assert.ok(unreadBefore >= 3);

  const reply = sendCommsReply(store, 'chat-davide', 'Ciao Davide, PDF firmato e copiato sulla chiavetta!');
  assert.ok(reply);
  assert.equal(totalUnreadComms(store), unreadBefore - 2);

  const added = addCalendarEvent(store, {
    title: 'Demo AgentShell Desktop',
    time: '17:00',
    endTime: '17:30',
    canJoinCall: true,
  });
  assert.equal(added.title, 'Demo AgentShell Desktop');
  assert.ok(store.calendarEvents.some((e) => e.id === added.id));
});
