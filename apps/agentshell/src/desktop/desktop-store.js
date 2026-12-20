/**
 * MinOS AgentShell — Usable Desktop Domain Store (`src/desktop/desktop-store.js`)
 *
 * Pure, deterministic state & actions powering real daily desktop workflows:
 * 1. Unified App & File Launcher (`minos-launcher` continuum in Orizzonte)
 * 2. Virtual File System, `ArtCraft` Native/Stage Documents (`WordCraft`, `PdfCraft`,
 *    `PhotoCraft`, `VectorCraft`) with live Orizzonte AI co-editing, and USB Stick
 *    hotplug, atomic copy, and safe eject (`udisks2` semantics)
 * 3. Calendar & Today Agenda (`pim.*`) + Live Video Call Stage
 * 4. Unified Messages & Phone Calls (`comms.*` + `@phone` sync)
 * 5. Media / YouTube / WebApp Stage + Automatic Corner Picture-in-Picture (`PiP`)
 */

export const APP_CATALOG = [
  {
    id: 'wordcraft',
    name: 'WordCraft',
    category: 'craft',
    badge: 'App nativa · Craft',
    summary: 'Documenti, scrittura assistita, tabelle e contratti',
    keywords: ['word', 'wordcraft', 'documento', 'scrivi', 'testo', 'contratto', 'doc', 'editor'],
    supportsMcp: true,
    icon: 'doc',
  },
  {
    id: 'pdfcraft',
    name: 'PdfCraft',
    category: 'craft',
    badge: 'App nativa · Craft',
    summary: 'Lettura, firma, evidenziazione e compressione PDF',
    keywords: ['pdf', 'pdfcraft', 'firma', 'allegato', 'fattura', 'budget'],
    supportsMcp: true,
    icon: 'pdf',
  },
  {
    id: 'photocraft',
    name: 'PhotoCraft',
    category: 'craft',
    badge: 'App nativa · Craft',
    summary: 'Ritocco fotografico, luce, colore ed esportazione rapida',
    keywords: ['photo', 'photocraft', 'foto', 'immagine', 'ritocco', 'png', 'jpg'],
    supportsMcp: true,
    icon: 'image',
  },
  {
    id: 'vectorcraft',
    name: 'VectorCraft',
    category: 'craft',
    badge: 'App nativa · Craft',
    summary: 'Illustrazioni vettoriali, loghi, schemi e slide SVG',
    keywords: ['vector', 'vectorcraft', 'svg', 'schema', 'slide', 'diagramma', 'logo'],
    supportsMcp: true,
    icon: 'vector',
  },
  {
    id: 'files',
    name: 'File e Raccolta',
    category: 'files',
    badge: 'Sistema',
    summary: 'File recenti, cartelle, dispositivi e chiavette USB',
    keywords: ['file', 'files', 'cartelle', 'raccolta', 'chiavetta', 'usb', 'disco', 'documenti'],
    supportsMcp: false,
    icon: 'folder',
  },
  {
    id: 'youtube',
    name: 'YouTube & Video',
    category: 'media',
    badge: 'Web & Media · PiP',
    summary: 'Guarda video a 60fps e continua in Picture-in-Picture',
    keywords: ['youtube', 'video', 'guarda', 'riproduci', 'player', 'musica', 'stream', 'mpv'],
    supportsMcp: false,
    icon: 'play',
  },
  {
    id: 'browser',
    name: 'Browser Web',
    category: 'browser',
    badge: 'WebApp',
    summary: 'Navigazione web completa isolata nella stanza attiva',
    keywords: ['browser', 'web', 'sito', 'internet', 'http', 'https', 'cerca online'],
    supportsMcp: false,
    icon: 'globe',
  },
  {
    id: 'calendar',
    name: 'Calendario',
    category: 'pim',
    badge: 'Agenda & Call',
    summary: 'Eventi della settimana, promemoria e accesso rapido alle call',
    keywords: ['calendario', 'agenda', 'oggi', 'riunione', 'appuntamento', 'evento', 'orario'],
    supportsMcp: true,
    icon: 'calendar',
  },
  {
    id: 'comms',
    name: 'Messaggi e Chiamate',
    category: 'comms',
    badge: 'Telefono & Chat',
    summary: 'Chat recenti da WhatsApp, Telegram, Teams e chiamate dal telefono',
    keywords: ['messaggi', 'chat', 'chiamate', 'telefono', 'whatsapp', 'telegram', 'teams', 'chiama'],
    supportsMcp: true,
    icon: 'chat',
  },
  {
    id: 'settings',
    name: 'Impostazioni',
    category: 'system',
    badge: 'MinOS',
    summary: 'Personalizza aspetto, disposizione, dispositivi e applicazioni',
    keywords: ['impostazioni', 'personalizza', 'aspetto', 'tema', 'stile', 'layout', 'preferenze'],
    supportsMcp: false,
    icon: 'sliders',
  },
];

export const MEDIA_CATALOG = [
  {
    id: 'yt-calm-tech',
    title: 'Designing Calm Technology & Spatial Interfaces',
    channel: 'Design & Systems Studio',
    durationSec: 864,
    durationLabel: '14:24',
    views: '148K visualizzazioni · 4K 60fps',
    palette: ['#0ea5e9', '#2ef2b8', '#6366f1'],
    youtubeId: null,
    chapters: ['00:00 Introduzione', '03:40 Oltre le finestre', '08:15 Attenzione calma', '12:10 Conclusioni'],
  },
  {
    id: 'yt-rust-wayland',
    title: 'Building Zero-Copy Wayland Compositors in Rust',
    channel: 'Systems Craft',
    durationSec: 1330,
    durationLabel: '22:10',
    views: '64K visualizzazioni · HD 60fps',
    palette: ['#f59e0b', '#ec4899', '#8b5cf6'],
    youtubeId: null,
    chapters: ['00:00 Architettura DRM/KMS', '06:20 Layer-shell & XDG', '14:50 Hardware VA-API'],
  },
  {
    id: 'yt-lofi-focus',
    title: 'Deep Focus Ambient Session — Dolomiti Alba Live',
    channel: ' Orizzonte Sound',
    durationSec: 3600,
    durationLabel: '60:00',
    views: '312K visualizzazioni · Audio Hi-Res',
    palette: ['#10b981', '#06b6d4', '#3b82f6'],
    youtubeId: null,
    chapters: ['00:00 Alba', '20:00 Quota 2400m', '42:00 Vento calmo'],
  },
];

export function formatBytes(bytes) {
  const n = Math.max(0, Number(bytes) || 0);
  if (n >= 1e9) return `${(n / 1e9).toFixed(1).replace('.', ',')} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace('.', ',')} MB`;
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
  return `${n} B`;
}

export function createDesktopStore() {
  return {
    fullStage: false,
    settingsTab: 'appearance', // 'appearance' | 'layout' | 'devices' | 'apps'
    settingsOpen: false,
    calendarDrawerOpen: false,
    commsPopoverOpen: false,
    filesFilter: 'recent', // 'recent' | 'room' | 'phone' | 'usb' | 'folders'
    filesSplitUsb: false,
    selectedCalendarDate: '2026-12-20',

    volumes: [
      {
        id: 'usb-kingston',
        label: 'Chiavetta Kingston',
        mountPoint: '/run/media/carlo/Kingston 32GB',
        device: '/dev/sdb1',
        fsType: 'exFAT',
        totalBytes: 32_000_000_000,
        freeBytes: 24_800_000_000,
        mounted: true,
        busyProgress: 0,
        lastCopiedFileName: null,
      },
    ],

    files: [
      {
        id: 'file-budget-pdf',
        name: 'Budget_Q4_v3.pdf',
        kind: 'pdf',
        appId: 'pdfcraft',
        sizeBytes: 4_820_000,
        modifiedLabel: 'Oggi · 14:18',
        location: 'room',
        roomId: 'workspace',
        folder: 'Documenti/Workspace',
        deviceLabel: 'Questo computer',
        volumeId: null,
        summary: 'Preventivo infrastruttura Q4 allegato da Davide',
        pdfData: {
          pages: 4,
          highlight: true,
          compressed: false,
          signed: false,
          rows: [
            { label: 'Compute nodi core', val: '€ 11.400', highlight: false },
            { label: 'Storage replica & backup', val: '€ 6.900 (+14%)', highlight: true },
            { label: 'Rete & traffico CDN', val: '€ 3.700', highlight: false },
          ],
          total: '€ 22.000',
        },
      },
      {
        id: 'file-contratto-doc',
        name: 'Proposta_QueryEngine_2027.md',
        kind: 'doc',
        appId: 'wordcraft',
        sizeBytes: 184_000,
        modifiedLabel: 'Oggi · 11:40',
        location: 'room',
        roomId: 'workspace',
        folder: 'Documenti/Workspace',
        deviceLabel: 'Questo computer',
        volumeId: null,
        summary: 'Documento condiviso con sintesi esecutiva e SLA',
        docData: {
          heading: 'Proposta Architetturale QueryEngine v3',
          lead: 'Sintesi comparativa per la consegna di giovedì mattina a Davide.',
          paragraphs: [
            'L’adozione del motore ibrido riduce la latenza sulle query complesse del 34%, mantenendo invariato il budget mensile di calcolo.',
            'Per la voce Storage abbiamo predisposto la compattazione automatica degli snapshot oltre i 30 giorni, riallineando i costi al piano Q4.',
          ],
          table: [
            ['Voce', 'Attuale', 'Con QueryEngine v3'],
            ['Latenza p95', '118 ms', '62 ms (−47%)'],
            ['Costo Storage Q4', '€ 6.900', '€ 5.400'],
          ],
        },
      },
      {
        id: 'file-foto-studio',
        name: 'Mockup_Stanza_Studio.png',
        kind: 'image',
        appId: 'photocraft',
        sizeBytes: 6_450_000,
        modifiedLabel: 'Ieri · 19:05',
        location: 'phone',
        roomId: 'personale',
        folder: 'Foto/Telefono',
        deviceLabel: 'Telefono',
        volumeId: null,
        summary: 'Scatto sincronizzato dal telefono pronto per il ritocco',
        photoData: {
          exposure: 6,
          contrast: 12,
          warmth: 8,
          saturation: 10,
          preset: 'Naturale',
        },
      },
      {
        id: 'file-schema-svg',
        name: 'Schema_Flusso_Workspace.svg',
        kind: 'vector',
        appId: 'vectorcraft',
        sizeBytes: 92_000,
        modifiedLabel: 'Ieri · 16:30',
        location: 'room',
        roomId: 'lavoro',
        folder: 'Progetti/Architettura',
        deviceLabel: 'Portatile studio',
        volumeId: null,
        summary: 'Diagramma vettoriale a 3 nodi per le slide di giovedì',
        vectorData: {
          accent: '#2ef2b8',
          secondary: '#4f9cff',
          strokeWidth: 2.5,
          nodes: ['Ingresso Mail & Teams', 'Sintesi & Verifica', 'Consegna Cliente'],
        },
      },
      {
        id: 'file-fattura-indexer',
        name: 'Fattura_Indexer_042.pdf',
        kind: 'pdf',
        appId: 'pdfcraft',
        sizeBytes: 2_120_000,
        modifiedLabel: '18 dic · 17:20',
        location: 'room',
        roomId: 'workspace',
        folder: 'Amministrazione',
        deviceLabel: 'Questo computer',
        volumeId: null,
        summary: 'Fattura Q4 piattaforma e modulo integrazioni',
        pdfData: {
          pages: 2,
          highlight: true,
          compressed: false,
          signed: false,
          rows: [
            { label: 'Canone piattaforma Q4', val: '€ 4.200', highlight: false },
            { label: 'Modulo integrazioni extra', val: '€ 950', highlight: true },
            { label: 'IVA 22%', val: '€ 1.133', highlight: false },
          ],
          total: '€ 6.283',
        },
      },
      {
        id: 'file-usb-presentazione',
        name: 'Slide_Kickoff_Cliente.pdf',
        kind: 'pdf',
        appId: 'pdfcraft',
        sizeBytes: 8_400_000,
        modifiedLabel: '15 dic · 10:12',
        location: 'usb',
        roomId: 'workspace',
        folder: 'Kingston 32GB',
        deviceLabel: 'Chiavetta Kingston',
        volumeId: 'usb-kingston',
        summary: 'Copia già presente sulla chiavetta USB',
        pdfData: {
          pages: 12,
          highlight: false,
          compressed: true,
          signed: true,
          rows: [
            { label: 'Obiettivi Q1', val: 'Approvati', highlight: false },
            { label: 'Milestone rilascio', val: '15 Gennaio', highlight: true },
          ],
          total: '12 slide',
        },
      },
    ],

    calendarEvents: [
      {
        id: 'ev-standup',
        date: '2026-12-20',
        time: '09:30',
        endTime: '10:00',
        title: 'Allineamento Davide · Budget & QueryEngine',
        location: 'Videochiamata · Stanza Meet',
        color: '#2ef2b8',
        canJoinCall: true,
        participants: ['Davide R.', 'Marta B.'],
      },
      {
        id: 'ev-review',
        date: '2026-12-20',
        time: '14:30',
        endTime: '15:15',
        title: 'Revisione design & benchmark latenza',
        location: 'Studio / Condivisione schermo',
        color: '#4f9cff',
        canJoinCall: true,
        participants: ['Team Ricerca'],
      },
      {
        id: 'ev-dentist',
        date: '2026-12-20',
        time: '18:00',
        endTime: '19:00',
        title: 'Cena di fine anno con amici',
        location: 'Navigli · Milano',
        color: '#fbbf24',
        canJoinCall: false,
        participants: ['Marco', 'Elena', 'Sara'],
      },
      {
        id: 'ev-tomorrow',
        date: '2026-12-21',
        time: '11:00',
        endTime: '11:45',
        title: 'Consegna finale deck Q4 al cliente',
        location: 'Videochiamata',
        color: '#a78bfa',
        canJoinCall: true,
        participants: ['Davide R.', 'Cliente'],
      },
    ],

    commsThreads: [
      {
        id: 'chat-davide',
        contact: 'Davide R.',
        avatar: 'DR',
        channel: 'WhatsApp · Telefono',
        color: '#2ef2b8',
        time: '09:04',
        unread: 2,
        online: true,
        phone: '+39 348 512 9041',
        messages: [
          { from: 'them', time: '09:02', text: 'Ciao Carlo! Hai avuto modo di dare un occhio alla riga storage del PDF?' },
          { from: 'them', time: '09:04', text: 'Se riesci mettimi anche una copia sulla chiavetta prima che ci vediamo alle 9:30.' },
        ],
      },
      {
        id: 'chat-marta',
        contact: 'Marta B.',
        avatar: 'MB',
        channel: 'Teams',
        color: '#4f9cff',
        time: 'Ieri',
        unread: 1,
        online: true,
        phone: '+39 335 801 4420',
        messages: [
          { from: 'them', time: '18:14', text: 'Ho caricato i 3 vocali della riunione fornitori, quando vuoi li sintetizziamo.' },
        ],
      },
      {
        id: 'chat-elena',
        contact: 'Elena',
        avatar: 'EL',
        channel: 'Telegram · Telefono',
        color: '#f472b6',
        time: 'Ieri',
        unread: 0,
        online: false,
        phone: '+39 340 229 1183',
        messages: [
          { from: 'me', time: '19:40', text: 'Prenotato per 4 alle 20:30 sui Navigli!' },
          { from: 'them', time: '19:42', text: 'Perfetto, a domani sera ✨' },
        ],
      },
    ],

    callLogs: [
      { id: 'call-1', contact: 'Davide R.', kind: 'missed', time: '08:52', via: 'Telefono', duration: 'Chiamata persa' },
      { id: 'call-2', contact: 'Marta B.', kind: 'incoming', time: 'Ieri · 17:10', via: 'Teams Audio', duration: '11 min' },
      { id: 'call-3', contact: 'Studio Commercialista', kind: 'outgoing', time: '18 dic', via: 'Telefono', duration: '4 min' },
    ],

    activeCommsThreadId: 'chat-davide',
    activeCall: null, // { title, participants, muted, cameraOn, startedAtMs }

    media: {
      activeVideoId: 'yt-calm-tech',
      playing: false,
      progressSec: 128,
      customYoutubeUrl: null,
      customTitle: null,
      pipActive: false,
      pipX: null,
      pipY: null,
    },

    browser: {
      url: 'https://it.wikipedia.org/wiki/Calm_technology',
      title: 'Calm technology — Wikipedia',
      history: [
        { title: 'Calm technology — Wikipedia', url: 'https://it.wikipedia.org/wiki/Calm_technology' },
        { title: 'Hacker News', url: 'https://news.ycombinator.com' },
        { title: 'Previsioni Meteo Milano', url: 'https://meteo.it/milano' },
      ],
    },

    activeFileId: 'file-contratto-doc',
  };
}

/**
 * Progressive-disclosure unified search (`minos-launcher` continuum):
 * Matches Apps, Files (including USB), Video/YouTube intents, Web URLs, and AI tasks.
 */
export function searchLauncherItems(rawQuery, desktopStore) {
  const q = String(rawQuery || '').trim();
  const lower = q.toLowerCase();
  const results = [];

  if (!q) {
    // Calm default quick-picks when launcher opens empty
    ['files', 'wordcraft', 'youtube', 'calendar', 'comms'].forEach((id) => {
      const app = APP_CATALOG.find((a) => a.id === id);
      if (app) {
        results.push({
          type: 'app',
          id: `app-${app.id}`,
          appId: app.id,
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

  // 1. Direct URL or domain check
  if (/^(https?:\/\/\S+|([a-z0-9-]+\.)+(it|com|org|net|io|dev|ai|app|tv|be)(\/\S*)?)$/i.test(q)) {
    const normalizedUrl = /^https?:\/\//i.test(q) ? q : `https://${q}`;
    const isYt = /youtube\.com|youtu\.be/i.test(normalizedUrl);
    results.push({
      type: isYt ? 'youtube-url' : 'url',
      id: `url-${normalizedUrl}`,
      url: normalizedUrl,
      title: isYt ? `Riproduci da YouTube: ${q}` : `Apri sito web: ${normalizedUrl}`,
      subtitle: isYt ? 'Apre il player video con supporto Picture-in-Picture' : 'Apre nel Browser Web integrato',
      badge: isYt ? 'YouTube · PiP' : 'Web',
      enterHint: isYt ? '↵ Guarda video' : '↵ Apri pagina',
      icon: isYt ? 'play' : 'globe',
    });
  }

  // 2. Natural YouTube / Video watch intent
  if (/(youtube|guarda\s+video|metti\s+un\s+video|riproduci\s+video)/i.test(lower)) {
    const matchedMedia =
      MEDIA_CATALOG.find((m) => lower.split(/\s+/).some((w) => w.length > 3 && m.title.toLowerCase().includes(w))) ||
      MEDIA_CATALOG[0];
    results.push({
      type: 'media',
      id: `media-${matchedMedia.id}`,
      videoId: matchedMedia.id,
      queryTitle: q,
      title: `Guarda: ${matchedMedia.title}`,
      subtitle: `${matchedMedia.channel} · ${matchedMedia.durationLabel} · Picture-in-Picture attivo`,
      badge: 'YouTube & Video',
      enterHint: '↵ Riproduci ora',
      icon: 'play',
    });
  }

  // 3. Installed / Built-in Apps
  for (const app of APP_CATALOG) {
    const score =
      app.name.toLowerCase().startsWith(lower)
        ? 3
        : app.name.toLowerCase().includes(lower)
          ? 2
          : app.keywords.some((k) => k.includes(lower) || (lower.length >= 3 && lower.includes(k)))
            ? 1
            : 0;
    if (score > 0) {
      results.push({
        type: 'app',
        score,
        id: `app-${app.id}`,
        appId: app.id,
        title: app.name,
        subtitle: app.summary,
        badge: app.badge,
        enterHint: `↵ Apri ${app.name}`,
        icon: app.icon,
      });
    }
  }

  // 4. Files across computer, phone, and mounted USB sticks
  const mountedUsbIds = new Set(
    (desktopStore?.volumes || []).filter((v) => v.mounted).map((v) => v.id)
  );
  for (const file of desktopStore?.files || []) {
    if (file.volumeId && !mountedUsbIds.has(file.volumeId)) continue;
    if (
      file.name.toLowerCase().includes(lower) ||
      file.summary.toLowerCase().includes(lower) ||
      file.folder.toLowerCase().includes(lower)
    ) {
      const appName = APP_CATALOG.find((a) => a.id === file.appId)?.name || 'Editor';
      results.push({
        type: 'file',
        id: `file-${file.id}`,
        fileId: file.id,
        appId: file.appId,
        title: file.name,
        subtitle: `${file.deviceLabel} · ${formatBytes(file.sizeBytes)} · ${file.modifiedLabel}`,
        badge: appName,
        enterHint: `↵ Modifica in ${appName}`,
        icon: file.kind === 'image' ? 'image' : file.kind === 'vector' ? 'vector' : file.kind === 'pdf' ? 'pdf' : 'doc',
      });
    }
  }

  // 5. Always append the AI / Assistant continuum action so Enter on a natural sentence is explicit
  results.push({
    type: 'ai',
    id: 'ai-intent',
    prompt: q,
    title: `Chiedi a MinOS: “${q}”`,
    subtitle: 'Esegue l’azione nella stanza attiva o genera una vista su misura',
    badge: 'Assistente',
    enterHint: '↵ Invia a MinOS',
    icon: 'sparkles',
  });

  return results.slice(0, 7);
}

/**
 * Copy a file onto a mounted removable USB volume (idempotent / safe atomic copy model).
 */
export function copyFileToVolume(desktopStore, fileId, volumeId = 'usb-kingston') {
  const vol = desktopStore.volumes.find((v) => v.id === volumeId && v.mounted);
  if (!vol) {
    return { ok: false, error: 'Nessuna chiavetta USB collegata' };
  }
  const src = desktopStore.files.find((f) => f.id === fileId);
  if (!src) {
    return { ok: false, error: 'File non trovato' };
  }
  if (src.volumeId === vol.id) {
    return { ok: true, alreadyOnUsb: true, file: src, volume: vol };
  }
  if (vol.freeBytes < src.sizeBytes) {
    return { ok: false, error: 'Spazio insufficiente sulla chiavetta USB' };
  }

  const existingCopy = desktopStore.files.find(
    (f) => f.volumeId === vol.id && f.name.toLowerCase() === src.name.toLowerCase()
  );
  if (existingCopy) {
    existingCopy.modifiedLabel = 'Adesso · Aggiornato';
    existingCopy.sizeBytes = src.sizeBytes;
    vol.lastCopiedFileName = existingCopy.name;
    return { ok: true, updated: true, file: existingCopy, volume: vol };
  }

  const usbCopy = {
    ...structuredClone(src),
    id: `usb-copy-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    location: 'usb',
    folder: vol.label,
    deviceLabel: vol.label,
    volumeId: vol.id,
    modifiedLabel: 'Adesso · Copiato',
  };
  desktopStore.files.unshift(usbCopy);
  vol.freeBytes = Math.max(0, vol.freeBytes - src.sizeBytes);
  vol.lastCopiedFileName = usbCopy.name;
  return {
    ok: true,
    file: usbCopy,
    volume: vol,
    undo: () => {
      const idx = desktopStore.files.findIndex((f) => f.id === usbCopy.id);
      if (idx >= 0) {
        desktopStore.files.splice(idx, 1);
        vol.freeBytes += src.sizeBytes;
      }
    },
  };
}

export function ejectVolume(desktopStore, volumeId = 'usb-kingston') {
  const vol = desktopStore.volumes.find((v) => v.id === volumeId);
  if (!vol || !vol.mounted) return { ok: false, error: 'Unità già rimossa' };
  vol.mounted = false;
  if (desktopStore.filesFilter === 'usb') {
    desktopStore.filesFilter = 'recent';
  }
  desktopStore.filesSplitUsb = false;
  return { ok: true, volume: vol };
}

export function mountVolume(desktopStore, volumeId = 'usb-kingston') {
  const vol = desktopStore.volumes.find((v) => v.id === volumeId);
  if (!vol) return { ok: false };
  vol.mounted = true;
  return { ok: true, volume: vol };
}

/**
 * Co-edit an open ArtCraft document (`WordCraft`, `PdfCraft`, `PhotoCraft`, `VectorCraft`)
 * directly from a natural-language request in Orizzonte.
 */
export function applyCraftAiEdit(desktopStore, fileId, rawPrompt) {
  const file = desktopStore.files.find((f) => f.id === fileId);
  if (!file) return null;
  const p = String(rawPrompt || '').trim();
  const lower = p.toLowerCase();

  if (file.appId === 'wordcraft' && file.docData) {
    if (/(tabella|riga|voce|costo)/i.test(lower)) {
      file.docData.table.push(['Backup georeplicato', 'Incluso', 'Incluso (RPO 15m)']);
      file.modifiedLabel = 'Adesso · Modificato con WordCraft';
      return 'Aggiunta riga alla tabella in WordCraft';
    }
    if (/(titolo|intestazione|incisiv|formale)/i.test(lower)) {
      file.docData.heading = 'Piano Esecutivo QueryEngine v3 — Consegna Q4';
      file.modifiedLabel = 'Adesso · Titolo aggiornato';
      return 'Titolo aggiornato in WordCraft';
    }
    file.docData.paragraphs.push(p);
    file.modifiedLabel = 'Adesso · Paragrafo aggiunto';
    return 'Paragrafo inserito nel documento WordCraft';
  }

  if (file.appId === 'pdfcraft' && file.pdfData) {
    if (/(firma|approva)/i.test(lower)) {
      file.pdfData.signed = true;
      file.modifiedLabel = 'Adesso · Firmato';
      return `Firma applicata a ${file.name}`;
    }
    if (/(comprim|legger|riduci)/i.test(lower)) {
      file.pdfData.compressed = true;
      file.modifiedLabel = 'Adesso · Compresso';
      return `${file.name} compresso (−74%)`;
    }
    file.pdfData.highlight = true;
    return `Evidenziazione aggiornata su ${file.name}`;
  }

  if (file.appId === 'photocraft' && file.photoData) {
    if (/(caldo|warm|tramonto)/i.test(lower)) {
      file.photoData.warmth = 28;
      file.photoData.preset = 'Caldo editoriale';
    } else if (/(contrasto|nitid|vivido)/i.test(lower)) {
      file.photoData.contrast = 26;
      file.photoData.saturation = 20;
      file.photoData.preset = 'Nitido';
    } else if (/(bianco e nero|mono)/i.test(lower)) {
      file.photoData.saturation = -100;
      file.photoData.contrast = 22;
      file.photoData.preset = 'Monocromo';
    } else {
      file.photoData.exposure = Math.min(35, file.photoData.exposure + 10);
      file.photoData.preset = 'Luminoso';
    }
    file.modifiedLabel = 'Adesso · Ritoccato in PhotoCraft';
    return `Filtro "${file.photoData.preset}" applicato in PhotoCraft`;
  }

  if (file.appId === 'vectorcraft' && file.vectorData) {
    file.vectorData.nodes.push(p.length > 28 ? `${p.slice(0, 26)}…` : p);
    file.modifiedLabel = 'Adesso · Nodo aggiunto';
    return 'Nuovo nodo aggiunto allo schema VectorCraft';
  }

  return null;
}

export function addCalendarEvent(desktopStore, { title, time = '16:00', endTime = '16:30', date = null, canJoinCall = false }) {
  const cleanTitle = String(title || '').trim();
  if (!cleanTitle) return null;
  const ev = {
    id: `ev-${Date.now()}`,
    date: date || desktopStore.selectedCalendarDate || '2026-12-20',
    time,
    endTime,
    title: cleanTitle,
    location: canJoinCall ? 'Videochiamata' : 'Promemoria personale',
    color: '#2ef2b8',
    canJoinCall,
    participants: ['Tu'],
  };
  desktopStore.calendarEvents.push(ev);
  desktopStore.calendarEvents.sort((a, b) => a.time.localeCompare(b.time));
  return ev;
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

export function totalUnreadComms(desktopStore) {
  const chatUnread = (desktopStore.commsThreads || []).reduce((acc, t) => acc + (t.unread || 0), 0);
  const missedCalls = (desktopStore.callLogs || []).filter((c) => c.kind === 'missed').length;
  return chatUnread + missedCalls;
}
