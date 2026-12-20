/**
 * MinOS AgentShell — Lean Desktop Orchestration Store (`src/desktop/desktop-store.js`)
 *
 * AgentShell does NOT reimplement file managers, document editors, browsers, or media players.
 * Instead it:
 * 1. Resolves unified Orizzonte queries (`minos-launcher` continuum) to real native Wayland
 *    applications (`wordcraft`, `pdfcraft`, `photocraft`, `vectorcraft`, `cosmic-files`,
 *    `chromium`, `mpv`), workspace paths/URLs, or agent tasks (`minosd`).
 * 2. Tracks real removable USB volumes (`minosd.usb.*` / `udisks2`), delegating GUI browsing
 *    to native `cosmic-files` and agent file operations to bash / atomic POSIX copy.
 * 3. Separates 100% human Communications (`comms.*`: chats & phone calls) from Calendar &
 *    quiet grouped System Alerts (`Avvisi` / `org.freedesktop.Notifications`) under the Clock.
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
    id: 'wordcraft',
    name: 'WordCraft',
    category: 'craft',
    badge: 'App Wayland · MCP',
    summary: 'Editor nativo per documenti, contratti e scrittura assistita',
    keywords: ['word', 'wordcraft', 'documento', 'scrivi', 'testo', 'contratto', 'doc', 'proposta'],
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
    keywords: ['pdf', 'pdfcraft', 'firma', 'allegato', 'fattura', 'budget'],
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
    keywords: ['vector', 'vectorcraft', 'svg', 'schema', 'slide', 'diagramma', 'logo'],
    supportsMcp: true,
    defaultSlot: 'split_detail',
    icon: 'vector',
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
    id: 'chromium',
    name: 'Browser Web',
    category: 'browser',
    badge: 'App Wayland',
    summary: 'Apre siti web e applicazioni online nel browser nativo',
    keywords: ['browser', 'chromium', 'firefox', 'web', 'sito', 'internet', 'youtube'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'globe',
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
    name: 'Impostazioni',
    category: 'system',
    badge: 'MinOS',
    summary: 'Stile organico o squadrato, disposizione, dispositivi e app',
    keywords: ['impostazioni', 'personalizza', 'aspetto', 'squadrato', 'ordinato', 'tema', 'stile'],
    supportsMcp: false,
    defaultSlot: 'split_detail',
    icon: 'sliders',
  },
];

export const WORKSPACE_RECENT_TARGETS = [
  {
    id: 'ref-budget-pdf',
    name: 'Budget_Q4_v3.pdf',
    path: '~/Spazi/Workspace/Email-Davide/Budget_Q4_v3.pdf',
    appId: 'pdfcraft',
    sizeBytes: 4_820_000,
    deviceLabel: 'Questo computer',
  },
  {
    id: 'ref-proposta-md',
    name: 'Proposta_QueryEngine_2027.md',
    path: '~/Spazi/Workspace/QueryEngine/Proposta_QueryEngine_2027.md',
    appId: 'wordcraft',
    sizeBytes: 184_000,
    deviceLabel: 'Questo computer',
  },
  {
    id: 'ref-foto-png',
    name: 'Sopralluogo_Studio.png',
    path: '/uxp/dev/phone/DCIM/Sopralluogo_Studio.png',
    appId: 'photocraft',
    sizeBytes: 6_450_000,
    deviceLabel: 'Telefono',
  },
  {
    id: 'ref-schema-svg',
    name: 'Architettura_Flusso.svg',
    path: '~/Spazi/Lavoro/Architettura_Flusso.svg',
    appId: 'vectorcraft',
    sizeBytes: 92_000,
    deviceLabel: 'Portatile studio',
  },
  {
    id: 'ref-fattura-pdf',
    name: 'Fattura_Indexer_042.pdf',
    path: '~/Spazi/Workspace/Indexer/Fattura_Indexer_042.pdf',
    appId: 'pdfcraft',
    sizeBytes: 2_120_000,
    deviceLabel: 'Questo computer',
  },
];

export function formatBytes(bytes) {
  const n = Math.max(0, Number(bytes) || 0);
  if (n >= 1e9) return `${(n / 1e9).toFixed(1).replace('.', ',')} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace('.', ',')} MB`;
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
  return `${n} B`;
}

/**
 * Automatic attention-relevance sizing (replaces manual user-selected `Focus %`!).
 *Urgent items awaiting user input > actively running tasks > foreground/bound-app tasks > idle/parked.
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
    settingsTab: 'appearance', // 'appearance' | 'layout' | 'devices' | 'apps'
    settingsOpen: false,
    calendarDrawerOpen: false,
    commsPopoverOpen: false,
    selectedCalendarDate: '2026-12-20',

    volumes: [
      {
        id: 'usb-kingston-32gb',
        label: 'Kingston 32GB',
        mountPoint: '/run/media/carlo/Kingston 32GB',
        device: '/dev/sdb1',
        fsType: 'exFAT',
        totalBytes: 32_000_000_000,
        freeBytes: 24_800_000_000,
        mounted: true,
        fileNames: ['Slide_Kickoff_Cliente.pdf'],
      },
    ],

    calendarEvents: [
      {
        id: 'ev-standup',
        date: '2026-12-20',
        time: '12:30',
        endTime: '13:00',
        title: 'Allineamento Davide · Budget & QueryEngine',
        location: 'Videochiamata Meet',
        url: 'https://meet.jit.si/minos-davide-q4',
        color: '#2ef2b8',
        canJoinCall: true,
      },
      {
        id: 'ev-review',
        date: '2026-12-20',
        time: '15:30',
        endTime: '16:15',
        title: 'Revisione benchmark latenza',
        location: 'Condivisione schermo',
        url: 'https://meet.jit.si/minos-query-engine',
        color: '#4f9cff',
        canJoinCall: true,
      },
      {
        id: 'ev-dinner',
        date: '2026-12-20',
        time: '20:30',
        endTime: '22:30',
        title: 'Cena sui Navigli',
        location: 'Milano',
        url: null,
        color: '#fbbf24',
        canJoinCall: false,
      },
    ],

    // Quiet grouped non-human system alerts (`org.freedesktop.Notifications`), kept under Clock — NEVER mixed into Comms!
    systemAlerts: [
      {
        id: 'sys-alert-1',
        source: 'Sistema',
        time: '11:20',
        title: 'Aggiornamento MinOS scaricato',
        body: 'Verrà applicato automaticamente al prossimo riavvio.',
        read: false,
      },
      {
        id: 'sys-alert-2',
        source: 'Bluetooth',
        time: '10:05',
        title: 'Batteria tastiera wireless al 18%',
        body: 'Autonomia stimata: ~3 giorni.',
        read: false,
      },
    ],

    // 100% Human-only communications (`comms.*` + `@phone`)
    commsThreads: [
      {
        id: 'chat-davide',
        contact: 'Davide R.',
        avatar: 'DR',
        channel: 'WhatsApp · Telefono',
        appUrl: 'https://web.whatsapp.com',
        color: '#2ef2b8',
        time: '11:42',
        unread: 2,
        phone: '+39 348 512 9041',
        messages: [
          { from: 'them', time: '11:40', text: 'Ciao Carlo! Hai controllato la riga storage del PDF?' },
          { from: 'them', time: '11:42', text: 'Se riesci mettimene una copia sulla chiavetta prima della call.' },
        ],
      },
      {
        id: 'chat-marta',
        contact: 'Marta B.',
        avatar: 'MB',
        channel: 'Teams',
        appUrl: 'https://teams.microsoft.com',
        color: '#4f9cff',
        time: '10:15',
        unread: 1,
        phone: '+39 335 801 4420',
        messages: [
          { from: 'them', time: '10:15', text: 'Ho caricato i 3 vocali della riunione fornitori.' },
        ],
      },
      {
        id: 'chat-elena',
        contact: 'Elena',
        avatar: 'EL',
        channel: 'Telegram · Telefono',
        appUrl: 'https://web.telegram.org',
        color: '#f472b6',
        time: 'Ieri',
        unread: 0,
        phone: '+39 340 229 1183',
        messages: [
          { from: 'me', time: '19:40', text: 'Prenotato per 4 alle 20:30 sui Navigli!' },
          { from: 'them', time: '19:42', text: 'Perfetto, a stasera!' },
        ],
      },
    ],

    callLogs: [
      { id: 'call-1', contact: 'Davide R.', kind: 'missed', time: '11:38', via: 'Telefono' },
      { id: 'call-2', contact: 'Marta B.', kind: 'incoming', time: 'Ieri · 17:10', via: 'Teams Audio' },
    ],
  };
}

/**
 * Unified `minos-launcher` continuum in Orizzonte:
 * Resolves to real native Wayland apps (`wordcraft`, `cosmic-files`, `chromium`, `mpv`),
 * real files/URLs, or an agent task (`bash` / `craft.*` MCP via `minosd`).
 */
export function searchLauncherItems(rawQuery, desktopStore) {
  const q = String(rawQuery || '').trim();
  const lower = q.toLowerCase();
  const results = [];

  if (!q) {
    ['cosmic-files', 'wordcraft', 'pdfcraft', 'chromium', 'settings'].forEach((id) => {
      const app = NATIVE_APP_CATALOG.find((a) => a.id === id);
      if (app) {
        results.push({
          type: 'native-app',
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

  // 1. Direct URL or YouTube link -> real native `chromium` (or `mpv` for direct video/YouTube PiP)
  if (/^(https?:\/\/\S+|([a-z0-9-]+\.)+(it|com|org|net|io|dev|ai|app|tv|be)(\/\S*)?)$/i.test(q)) {
    const normalizedUrl = /^https?:\/\//i.test(q) ? q : `https://${q}`;
    const isYt = /youtube\.com|youtu\.be/i.test(normalizedUrl);
    results.push({
      type: 'native-app',
      id: `url-${normalizedUrl}`,
      appId: 'chromium',
      target: normalizedUrl,
      stageSlot: 'split_detail',
      title: isYt ? `Apri YouTube nel Browser: ${q}` : `Apri nel Browser: ${normalizedUrl}`,
      subtitle: 'Finestra Wayland nativa accelerata (VA-API / PiP)',
      badge: 'Browser Wayland',
      enterHint: '↵ Apri nel Browser',
      icon: isYt ? 'play' : 'globe',
    });
  }

  // 2. Natural YouTube / Video watch request -> launches real `chromium` at YouTube search (or `mpv`)
  if (/(youtube|guarda\s+video|cerca\s+su\s+youtube)/i.test(lower)) {
    const searchQ = q.replace(/su\s+youtube|youtube|guarda\s+video|cerca/gi, '').trim();
    const ytUrl = searchQ
      ? `https://www.youtube.com/results?search_query=${encodeURIComponent(searchQ)}`
      : 'https://www.youtube.com';
    results.push({
      type: 'native-app',
      id: `yt-${ytUrl}`,
      appId: 'chromium',
      target: ytUrl,
      stageSlot: 'split_detail',
      title: searchQ ? `YouTube: “${searchQ}”` : 'Apri YouTube',
      subtitle: 'Apre la finestra Wayland nativa del Browser con supporto PiP del compositore',
      badge: 'App Wayland',
      enterHint: '↵ Apri YouTube',
      icon: 'play',
    });
  }

  // 3. Native desktop apps (`WordCraft`, `PdfCraft`, `PhotoCraft`, `VectorCraft`, `COSMIC Files`, `Chromium`, `mpv`)
  for (const app of NATIVE_APP_CATALOG) {
    const matches =
      app.name.toLowerCase().includes(lower) ||
      app.id.toLowerCase().includes(lower) ||
      app.keywords.some((k) => k.includes(lower) || (lower.length >= 3 && lower.includes(k)));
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

  // 4. Workspace & Device files -> opens directly in its real native ArtCraft app (`WordCraft`, `PdfCraft`, etc.)
  for (const f of WORKSPACE_RECENT_TARGETS) {
    if (f.name.toLowerCase().includes(lower) || f.path.toLowerCase().includes(lower)) {
      const app = NATIVE_APP_CATALOG.find((a) => a.id === f.appId);
      results.push({
        type: 'native-app',
        id: `file-${f.id}`,
        appId: f.appId,
        target: f.path,
        stageSlot: 'split_detail',
        title: f.name,
        subtitle: `${f.deviceLabel} · ${formatBytes(f.sizeBytes)} · ${f.path}`,
        badge: app?.name || f.appId,
        enterHint: `↵ Apri in ${app?.name || f.appId}`,
        icon: app?.icon || 'doc',
      });
    }
  }

  // 5. Mounted USB volume -> opens real `cosmic-files` at `/run/media/...`
  const usb = (desktopStore?.volumes || []).find((v) => v.mounted);
  if (usb && /(usb|chiavetta|kingston)/i.test(lower)) {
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

  // 6. Always append the AI / bash / MCP task continuum option
  results.push({
    type: 'ai',
    id: 'ai-intent',
    prompt: q,
    title: `Chiedi a MinOS: “${q}”`,
    subtitle: 'L’agente opera via bash / MCP nell’attività corrente',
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

  const baseName = String(fileNameOrPath || '').split('/').pop() || 'Documento.pdf';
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
    date: date || desktopStore.selectedCalendarDate || '2026-12-20',
    time,
    endTime,
    title: cleanTitle,
    location: canJoinCall ? 'Videochiamata' : 'Promemoria',
    url: url || (canJoinCall ? 'https://meet.jit.si/minos-call' : null),
    color: '#2ef2b8',
    canJoinCall,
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
