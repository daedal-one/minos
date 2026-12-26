/**
 * MinOS AgentShell — Lean Desktop Orchestration Store (`src/desktop/desktop-store.js`)
 *
 * AgentShell does NOT reimplement file managers, document editors, browsers, or media players.
 * Instead it:
 * 1. Resolves unified Orizzonte queries (`minos-launcher` continuum) to real native Wayland
 *    applications discovered via `minosd.app.list` (`firefox`, `cosmic-files`, `cosmic-term`,
 *    `cosmic-edit`, `wordcraft`, `pdfcraft`, `photocraft`, `vectorcraft`, `mpv`), URLs, or
 *    real agent harness turns (`minosd.bubble.send`).
 * 2. Tracks real removable USB volumes (`minosd.usb.list` / `udisks2`), delegating GUI browsing
 *    to native `cosmic-files` and file operations to atomic POSIX copy / `udisksctl`.
 * 3. Separates human Communications (`comms.*`) from Calendar & System Alerts under the Clock.
 */

export const COSMIC_ACCENT_SWATCHES = [
  { id: 'cyan', label: 'Ciano COSMIC', darkHex: '#63D0DF', lightHex: '#006B77' },
  { id: 'blue', label: 'Blu', darkHex: '#3B82F6', lightHex: '#1D4ED8' },
  { id: 'indigo', label: 'Indaco', darkHex: '#6366F1', lightHex: '#4338CA' },
  { id: 'purple', label: 'Viola', darkHex: '#A855F7', lightHex: '#7E22CE' },
  { id: 'pink', label: 'Rosa', darkHex: '#EC4899', lightHex: '#BE185D' },
  { id: 'red', label: 'Rosso', darkHex: '#EF4444', lightHex: '#B91C1C' },
  { id: 'orange', label: 'Arancio', darkHex: '#F97316', lightHex: '#C2410C' },
  { id: 'yellow', label: 'Ambra', darkHex: '#EAB308', lightHex: '#A16207' },
  { id: 'green', label: 'Verde', darkHex: '#22C55E', lightHex: '#15803D' },
];

export const NATIVE_APP_CATALOG = [
  {
    id: 'firefox',
    name: 'Firefox',
    category: 'browser',
    badge: 'Browser Wayland',
    summary: 'Apre siti web e applicazioni online nel browser nativo',
    keywords: ['browser', 'firefox', 'web', 'sito', 'internet', 'youtube'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'globe',
  },
  {
    id: 'cosmic-files',
    name: 'File (COSMIC Files)',
    category: 'files',
    badge: 'App Wayland',
    summary: 'Esplora cartelle e chiavette USB nell’app File nativa',
    keywords: ['file', 'files', 'cosmic-files', 'cartelle', 'chiavetta', 'usb', 'disco', 'archivio'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'folder',
  },
  {
    id: 'cosmic-term',
    name: 'Terminale (COSMIC Term)',
    category: 'system',
    badge: 'App Wayland',
    summary: 'Terminale nativo Wayland GPU-accelerated',
    keywords: ['terminal', 'terminale', 'shell', 'bash', 'console', 'cosmic-term'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'sparkles',
  },
  {
    id: 'cosmic-edit',
    name: 'Editor di testo (COSMIC Edit)',
    category: 'productivity',
    badge: 'App Wayland',
    summary: 'Editor di testo e codice nativo COSMIC',
    keywords: ['edit', 'editor', 'testo', 'note', 'codice', 'cosmic-edit'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'doc',
  },
  {
    id: 'cosmic-settings',
    name: 'Impostazioni di sistema',
    category: 'system',
    badge: 'COSMIC',
    summary: 'Configurazione completa di sistema COSMIC & MinOS',
    keywords: ['cosmic-settings', 'sistema', 'display', 'tastiera', 'rete'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'sliders',
  },
  {
    id: 'wordcraft',
    name: 'WordCraft',
    category: 'craft',
    badge: 'App Wayland · MCP',
    summary: 'Editor nativo per documenti e scrittura assistita',
    keywords: ['word', 'wordcraft', 'documento', 'scrivi', 'testo', 'doc'],
    supportsMcp: true,
    defaultSlot: 'split_detail',
    icon: 'doc',
  },
  {
    id: 'pdfcraft',
    name: 'PdfCraft',
    category: 'craft',
    badge: 'App Wayland · MCP',
    summary: 'Visore ed editor PDF nativo per firma, annotazioni e stampa',
    keywords: ['pdf', 'pdfcraft', 'firma', 'allegato'],
    supportsMcp: true,
    defaultSlot: 'split_detail',
    icon: 'pdf',
  },
  {
    id: 'photocraft',
    name: 'PhotoCraft',
    category: 'craft',
    badge: 'App Wayland · MCP',
    summary: 'Applicazione nativa per sviluppo e ritocco fotografico',
    keywords: ['photo', 'photocraft', 'foto', 'immagine', 'ritocco', 'png', 'jpg'],
    supportsMcp: true,
    defaultSlot: 'split_detail',
    icon: 'image',
  },
  {
    id: 'vectorcraft',
    name: 'VectorCraft',
    category: 'craft',
    badge: 'App Wayland · MCP',
    summary: 'Applicazione nativa per grafica vettoriale e diagrammi SVG',
    keywords: ['vector', 'vectorcraft', 'svg', 'schema', 'diagramma', 'logo'],
    supportsMcp: true,
    defaultSlot: 'split_detail',
    icon: 'vector',
  },
  {
    id: 'mpv',
    name: 'Player Video (mpv)',
    category: 'media',
    badge: 'Wayland · PiP',
    summary: 'Riproduzione video nativa VA-API con supporto Picture-in-Picture',
    keywords: ['mpv', 'video', 'player', 'film', 'stream', 'pip'],
    supportsMcp: false,
    defaultSlot: 'corner_pip',
    icon: 'play',
  },
  {
    id: 'settings',
    name: 'Impostazioni MinOS',
    category: 'system',
    badge: 'MinOS',
    summary: 'Stile organico o squadrato, harness AI, dispositivi e app',
    keywords: ['impostazioni', 'personalizza', 'aspetto', 'squadrato', 'ordinato', 'tema', 'stile', 'harness'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'sliders',
  },
];

export const WORKSPACE_RECENT_TARGETS = [];

export function formatBytes(bytes) {
  const n = Math.max(0, Number(bytes) || 0);
  if (n >= 1e9) return `${(n / 1e9).toFixed(1).replace('.', ',')} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace('.', ',')} MB`;
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
  return `${n} B`;
}

export function todayIsoDate() {
  const now = new Date();
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

/**
 * Automatic attention-relevance sizing:
 * Urgent items awaiting user input > actively running tasks > foreground/bound-app tasks > idle/parked.
 */
export function computeActivityRelevance(activity, isFocused = false) {
  if (!activity || activity.popped || activity.isEmpty) return 15;
  if (activity.awaitingApproval || activity.statusLabel === 'Conferma richiesta') return 95;
  const hasNativeApp = Object.keys(activity.nativeApps || {}).length > 0;
  if (activity.status === 'active' && isFocused) return 85;
  if (activity.status === 'active') return 72;
  if (isFocused || hasNativeApp) return 60;
  if (activity.status === 'background') return 46;
  return 30;
}

export function createDesktopStore() {
  return {
    appearanceMode: 'organic', // 'organic' | 'ordered' (zero-GPU COSMIC desktop mode)
    cosmicTheme: {
      is_dark: true,
      is_frosted: true,
      accent_hex: '#63D0DF',
      on_accent_hex: '#111317',
      bg_color_hex: '#1B1B1F',
      primary_container_hex: '#242429',
      secondary_container_hex: '#2E2E34',
      bg_component_hex: '#33333B',
      text_tint_hex: '#F2F2F5',
      neutral_tint_hex: '#A8A8B3',
      roundness: 'round', // 'round' | 'slightly_round' | 'square'
      radii_px: [0, 4, 8, 16, 32, 160],
      glass_blur_px: 20,
      surface_alpha: 0.80,
      density: 'standard',
      interface_font: 'Fira Sans',
      monospace_font: 'Fira Mono',
    },
    fullStage: false,
    settingsTab: 'appearance', // 'appearance' | 'layout' | 'harness' | 'devices' | 'apps'
    settingsOpen: false,
    calendarDrawerOpen: false,
    commsPopoverOpen: false,
    selectedCalendarDate: todayIsoDate(),

    // Real system catalogs populated from `minosd`
    installedApps: [],
    harnesses: [],
    defaultHarness: 'claude-code',
    systemStatus: null,

    // Real removable USB volumes populated from `minosd.usb.list`
    volumes: [],

    // User-managed calendar events & system alerts
    calendarEvents: [],
    systemAlerts: [],

    // Human-only communications (empty until connected)
    commsThreads: [],
    callLogs: [],
  };
}

function effectiveAppCatalog(desktopStore) {
  const installed = Array.isArray(desktopStore?.installedApps) ? desktopStore.installedApps : [];
  if (!installed.length) return NATIVE_APP_CATALOG;
  const knownById = new Map(NATIVE_APP_CATALOG.map((a) => [a.id, a]));
  const merged = [];
  const seen = new Set();
  for (const app of installed) {
    const id = app.app_id || app.id;
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const base = knownById.get(id);
    merged.push({
      id,
      name: app.name || base?.name || id,
      category: app.category || base?.category || 'system',
      badge: app.supports_mcp ? 'App Wayland · MCP' : base?.badge || 'App Wayland',
      summary: app.summary || base?.summary || 'Applicazione Wayland nativa',
      keywords: base?.keywords || [id.toLowerCase(), (app.name || '').toLowerCase()],
      supportsMcp: Boolean(app.supports_mcp ?? base?.supportsMcp),
      defaultSlot: app.default_slot || base?.defaultSlot || 'split_detail',
      icon: base?.icon || (app.category === 'browser' ? 'globe' : app.category === 'files' ? 'folder' : app.category === 'media' ? 'play' : 'window'),
    });
  }
  if (!seen.has('settings')) {
    const settingsEntry = knownById.get('settings');
    if (settingsEntry) merged.push(settingsEntry);
  }
  return merged;
}

/**
 * Unified `minos-launcher` continuum in Orizzonte:
 * Resolves to real native Wayland apps (`firefox`, `cosmic-files`, `cosmic-term`, `wordcraft`,
 * `pdfcraft`, `mpv`), URLs, mounted USB volumes, or an agent harness turn (`minosd.bubble.send`).
 */
export function searchLauncherItems(rawQuery, desktopStore) {
  const q = String(rawQuery || '').trim();
  const lower = q.toLowerCase();
  const results = [];
  const catalog = effectiveAppCatalog(desktopStore);

  if (!q) {
    ['firefox', 'cosmic-files', 'cosmic-term', 'wordcraft', 'pdfcraft', 'settings'].forEach((id) => {
      const app = catalog.find((a) => a.id === id);
      if (app) {
        results.push({
          type: app.id === 'settings' ? 'settings' : 'native-app',
          id: `app-${app.id}`,
          appId: app.id,
          target: null,
          stageSlot: app.defaultSlot,
          title: app.name,
          subtitle: app.summary,
          badge: app.badge,
          enterHint: `↵ Apri ${app.name}`,
          icon: app.icon,
        });
      }
    });
    return results;
  }

  // 1. Direct URL -> real native `firefox`
  if (/^(https?:\/\/\S+|([a-z0-9-]+\.)+(it|com|org|net|io|dev|ai|app|tv|be)(\/\S*)?)$/i.test(q)) {
    const normalizedUrl = /^https?:\/\//i.test(q) ? q : `https://${q}`;
    const isYt = /youtube\.com|youtu\.be/i.test(normalizedUrl);
    results.push({
      type: 'native-app',
      id: `url-${normalizedUrl}`,
      appId: 'firefox',
      target: normalizedUrl,
      stageSlot: 'split_detail',
      title: isYt ? `Apri YouTube in Firefox: ${q}` : `Apri in Firefox: ${normalizedUrl}`,
      subtitle: 'Finestra Wayland nativa accelerata (VA-API / PiP)',
      badge: 'Browser Wayland',
      enterHint: '↵ Apri nel Browser',
      icon: isYt ? 'play' : 'globe',
    });
  }

  // 2. Natural YouTube / Video watch request -> launches real `firefox` at YouTube
  if (/(youtube|guarda\s+video|cerca\s+su\s+youtube)/i.test(lower)) {
    const searchQ = q.replace(/su\s+youtube|youtube|guarda\s+video|cerca/gi, '').trim();
    const ytUrl = searchQ
      ? `https://www.youtube.com/results?search_query=${encodeURIComponent(searchQ)}`
      : 'https://www.youtube.com';
    results.push({
      type: 'native-app',
      id: `yt-${ytUrl}`,
      appId: 'firefox',
      target: ytUrl,
      stageSlot: 'split_detail',
      title: searchQ ? `YouTube: “${searchQ}”` : 'Apri YouTube',
      subtitle: 'Apre la finestra Wayland nativa di Firefox',
      badge: 'App Wayland',
      enterHint: '↵ Apri YouTube',
      icon: 'play',
    });
  }

  // 3. Installed native desktop apps
  for (const app of catalog) {
    const matches =
      app.name.toLowerCase().includes(lower) ||
      app.id.toLowerCase().includes(lower) ||
      (app.keywords || []).some((k) => k.includes(lower) || (lower.length >= 3 && lower.includes(k)));
    if (matches) {
      results.push({
        type: app.id === 'settings' ? 'settings' : 'native-app',
        id: `app-${app.id}`,
        appId: app.id,
        target: null,
        stageSlot: app.defaultSlot,
        title: app.name,
        subtitle: app.summary,
        badge: app.badge,
        enterHint: `↵ Apri ${app.name}`,
        icon: app.icon,
      });
    }
  }

  // 4. Mounted USB volume -> opens real `cosmic-files` at `/run/media/...`
  const usb = (desktopStore?.volumes || []).find((v) => v.mounted);
  if (usb && (/(usb|chiavetta)/i.test(lower) || usb.label.toLowerCase().includes(lower))) {
    results.push({
      type: 'native-app',
      id: `usb-${usb.id}`,
      appId: 'cosmic-files',
      target: usb.mountPoint,
      stageSlot: 'split_detail',
      title: `${usb.label} (${formatBytes(usb.freeBytes)} liberi)`,
      subtitle: `Apre ${usb.mountPoint} in COSMIC Files`,
      badge: 'COSMIC Files',
      enterHint: '↵ Apri cartella USB',
      icon: 'folder',
    });
  }

  // 5. Always append the AI / harness task continuum option
  results.push({
    type: 'ai',
    id: 'ai-intent',
    prompt: q,
    title: `Chiedi a MinOS: “${q}”`,
    subtitle: `Esegui tramite harness (${desktopStore?.defaultHarness || 'agent'}) nell’attività corrente`,
    badge: 'Agente',
    enterHint: '↵ Esegui con MinOS',
    icon: 'sparkles',
  });

  return results.slice(0, 7);
}

export function stageCopyToUsbVolume(desktopStore, fileNameOrPath, sizeBytes = 2_400_000, volumeId = null) {
  const vol = volumeId
    ? desktopStore.volumes.find((v) => v.id === volumeId && v.mounted)
    : desktopStore.volumes.find((v) => v.mounted);
  if (!vol) return { ok: false, error: 'Nessuna chiavetta USB collegata' };

  const baseName = String(fileNameOrPath || '').split('/').pop() || 'Documento';
  const existed = vol.fileNames.includes(baseName);
  if (!existed) {
    vol.fileNames.push(baseName);
    vol.freeBytes = Math.max(0, vol.freeBytes - sizeBytes);
  }
  return {
    ok: true,
    fileName: baseName,
    volume: vol,
    existed,
    undo: () => {
      if (!existed) {
        vol.fileNames = vol.fileNames.filter((n) => n !== baseName);
        vol.freeBytes += sizeBytes;
      }
    },
  };
}

export function ejectUsbVolumeLocal(desktopStore, volumeId = null) {
  const vol = volumeId
    ? desktopStore.volumes.find((v) => v.id === volumeId)
    : desktopStore.volumes.find((v) => v.mounted);
  if (!vol || !vol.mounted) return { ok: false, error: 'Unità già espulsa' };
  vol.mounted = false;
  return { ok: true, volume: vol };
}

export function mountUsbVolumeLocal(desktopStore, volumeId = null) {
  const vol = volumeId
    ? desktopStore.volumes.find((v) => v.id === volumeId)
    : desktopStore.volumes[0];
  if (!vol) return { ok: false };
  vol.mounted = true;
  return { ok: true, volume: vol };
}

export function addCalendarEvent(desktopStore, { title, time = '16:00', endTime = '16:30', date = null, url = null }) {
  const cleanTitle = String(title || '').trim();
  if (!cleanTitle) return null;
  const canJoinCall = Boolean(url) || /call|meet|riunione|video/i.test(cleanTitle);
  const ev = {
    id: `ev-${Date.now()}`,
    date: date || desktopStore.selectedCalendarDate || todayIsoDate(),
    time,
    endTime,
    title: cleanTitle,
    location: canJoinCall ? 'Videochiamata' : 'Promemoria',
    url: url || null,
    color: '#2ef2b8',
    canJoinCall: Boolean(url),
  };
  desktopStore.calendarEvents.push(ev);
  desktopStore.calendarEvents.sort((a, b) => a.time.localeCompare(b.time));
  return ev;
}

export function markAllSystemAlertsRead(desktopStore) {
  (desktopStore.systemAlerts || []).forEach((a) => {
    a.read = true;
  });
}

export function sendCommsReply(desktopStore, threadId, text) {
  const clean = String(text || '').trim();
  if (!clean) return null;
  const thread = desktopStore.commsThreads.find((t) => t.id === threadId);
  if (!thread) return null;
  const now = new Date();
  const hhmm = `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
  const msg = { from: 'me', time: hhmm, text: clean };
  thread.messages.push(msg);
  thread.unread = 0;
  thread.time = hhmm;
  return msg;
}

export function totalUnreadHumanComms(desktopStore) {
  const chatUnread = (desktopStore.commsThreads || []).reduce((acc, t) => acc + (t.unread || 0), 0);
  const missedCalls = (desktopStore.callLogs || []).filter((c) => c.kind === 'missed').length;
  return chatUnread + missedCalls;
}

export function totalUnreadSystemAlerts(desktopStore) {
  return (desktopStore.systemAlerts || []).filter((a) => !a.read).length;
}
