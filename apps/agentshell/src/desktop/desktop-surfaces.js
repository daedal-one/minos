/**
 * MinOS AgentShell — Desktop Surfaces Controller (`src/desktop/desktop-surfaces.js`)
 *
 * Turns AgentShell into a complete daily-driver desktop:
 * - Right-click Desktop Context Menu & Dedicated Settings Sheet (`Impostazioni MinOS`)
 * - Clickable Clock → Today & Calendar Drawer + Full Calendar & Video Call Stage
 * - Comms Tray → Unified Phone Calls & Messages (`WhatsApp`, `Telegram`, `Teams`)
 * - Floating USB Stick Pill + Drag-and-Drop Copy + Safe Eject + Two-Pane File Browser
 * - Docked `WordCraft`, `PdfCraft`, `PhotoCraft`, `VectorCraft`, `Browser`, and `YouTube`
 *   with `⤢ Tutto schermo` toggle and automatic draggable Corner Picture-in-Picture (`PiP`)
 * - Unified Orizzonte App & File Launcher (`minos-launcher`)
 */

import {
  addCalendarEvent,
  APP_CATALOG,
  applyCraftAiEdit,
  copyFileToVolume,
  ejectVolume,
  formatBytes,
  MEDIA_CATALOG,
  mountVolume,
  searchLauncherItems,
  sendCommsReply,
  totalUnreadComms,
} from './desktop-store.js';

const escapeHtml = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const DESKTOP_ICONS = {
  doc: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/></svg>',
  pdf: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><path d="M9 15h6"/></svg>',
  image: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2.5"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>',
  vector: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 19 7-7 3 3-7 7-3-3z"/><path d="m18 13-1.5-7.5L2 2l3.5 14.5L13 18l5-5z"/><circle cx="11" cy="11" r="2"/></svg>',
  folder: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>',
  play: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="6 4 20 12 6 20 6 4"/></svg>',
  globe: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><line x1="2" y1="12" x2="22" y2="12"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/></svg>',
  calendar: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="18" rx="2.5"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/></svg>',
  chat: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>',
  sliders: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/></svg>',
  sparkles: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c.5 4.5 2.5 6.5 7 7-4.5.5-6.5 2.5-7 7-.5-4.5-2.5-6.5-7-7 4.5-.5 6.5-2.5 7-7Z"/></svg>',
  usb: '<svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><circle cx="10" cy="7" r="1"/><circle cx="4" cy="20" r="1"/><path d="M4.7 19.3 19 5"/><path d="m21 3-3 1 2 2Z"/><path d="M9.26 7.68 5 12l2 5"/><path d="m10 14 5 2 3.5-3.5"/><path d="m18 12 1-1 1 1-1 1Z"/></svg>',
  eject: '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 5 5 14 19 14 12 5"/><line x1="5" y1="19" x2="19" y2="19"/></svg>',
};

export const DOCKED_VIEW_IDS = new Set([
  'app-files',
  'app-wordcraft',
  'app-pdfcraft',
  'app-photocraft',
  'app-vectorcraft',
  'app-youtube',
  'app-browser',
  'app-calendar',
  'app-comms',
  'app-call',
]);

export const DOCKED_TAB_META = {
  'app-files': { label: 'File e Raccolta', eyebrow: 'Archivio & Dispositivi' },
  'app-wordcraft': { label: 'WordCraft', eyebrow: 'Applicazione nativa · Craft' },
  'app-pdfcraft': { label: 'PdfCraft', eyebrow: 'Applicazione nativa · Craft' },
  'app-photocraft': { label: 'PhotoCraft', eyebrow: 'Applicazione nativa · Craft' },
  'app-vectorcraft': { label: 'VectorCraft', eyebrow: 'Applicazione nativa · Craft' },
  'app-youtube': { label: 'YouTube & Video', eyebrow: 'Media · 60fps & Picture-in-Picture' },
  'app-browser': { label: 'Browser Web', eyebrow: 'Navigazione Web' },
  'app-calendar': { label: 'Calendario', eyebrow: 'Agenda & Riunioni' },
  'app-comms': { label: 'Messaggi & Chiamate', eyebrow: 'Telefono & Chat sincronizzate' },
  'app-call': { label: 'Videochiamata', eyebrow: 'In comunicazione · Audio/Video' },
};

export function extractYoutubeEmbedId(rawUrl) {
  const s = String(rawUrl || '').trim();
  const m1 = s.match(/[?&]v=([a-zA-Z0-9_-]{11})/);
  if (m1) return m1[1];
  const m2 = s.match(/youtu\.be\/([a-zA-Z0-9_-]{11})/);
  if (m2) return m2[1];
  const m3 = s.match(/youtube\.com\/embed\/([a-zA-Z0-9_-]{11})/);
  if (m3) return m3[1];
  return null;
}

export function initDesktopSurfaces(host) {
  const {
    desktopStore,
    getProfile,
    studioPresets,
    applyUiAdaptation,
    resetOriginalOrganicUi,
    rollbackUi,
    canRollbackUi,
    getSnapshot,
    openStageApp,
    getCurrentDetailView,
    isInDetailMode,
    rerenderStage,
    showToast,
    closeHostPopovers,
    omniInputEl,
  } = host;

  const ctxMenuEl = document.getElementById('desktop-context-menu');
  const settingsBackdropEl = document.getElementById('settings-backdrop');
  const calendarDrawerEl = document.getElementById('calendar-drawer');
  const commsPopoverEl = document.getElementById('comms-popover');
  const usbPillEl = document.getElementById('usb-hotplug-pill');
  const launcherPopupEl = document.getElementById('launcher-popup');
  const pipWindowEl = document.getElementById('pip-window');
  const stageExpandBtn = document.getElementById('stage-expand-btn');

  let launcherItems = [];
  let launcherSelectedIdx = 0;
  let launcherVisible = false;
  let mediaAnimFrame = null;

  /* =========================================================================
   * 1. DESKTOP RIGHT-CLICK CONTEXT MENU
   * ========================================================================= */
  function closeContextMenu() {
    ctxMenuEl?.classList.remove('open');
  }

  function openContextMenu(clientX, clientY) {
    if (!ctxMenuEl) return;
    closeHostPopovers();
    closeCalendarDrawer();
    closeCommsPopover();
    hideLauncher();

    const usbVol = desktopStore.volumes[0];
    const usbMounted = Boolean(usbVol?.mounted);

    ctxMenuEl.innerHTML = `
      <button type="button" class="ctx-menu-item" data-ctx="personalize">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Personalizza aspetto…</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="layout">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sparkles}<span>Disposizione bolle…</span></span>
      </button>
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="files">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.folder}<span>Apri File e Raccolta</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="calendar">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.calendar}<span>Agenda e Calendario</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="toggle-usb">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.usb}<span>${usbMounted ? 'Mostra Chiavetta USB' : 'Collega Chiavetta USB'}</span></span>
      </button>
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="settings">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Impostazioni MinOS…</span></span>
        <span class="ctx-menu-kbd">⌘,</span>
      </button>
    `;

    const menuW = 244;
    const menuH = 250;
    const x = Math.min(clientX, window.innerWidth - menuW - 14);
    const y = Math.min(clientY, window.innerHeight - menuH - 14);
    ctxMenuEl.style.left = `${Math.max(12, x)}px`;
    ctxMenuEl.style.top = `${Math.max(12, y)}px`;
    ctxMenuEl.classList.add('open');

    ctxMenuEl.querySelectorAll('[data-ctx]').forEach((btn) => {
      btn.onclick = () => {
        const act = btn.dataset.ctx;
        closeContextMenu();
        if (act === 'personalize') openSettings('appearance');
        else if (act === 'layout') openSettings('layout');
        else if (act === 'settings') openSettings('appearance');
        else if (act === 'files') openStageApp('app-files');
        else if (act === 'calendar') openStageApp('app-calendar');
        else if (act === 'toggle-usb') {
          if (!usbMounted) {
            mountVolume(desktopStore);
            renderUsbPill();
            showToast('Chiavetta Kingston (32 GB) collegata');
          } else {
            desktopStore.filesFilter = 'recent';
            desktopStore.filesSplitUsb = true;
            openStageApp('app-files');
          }
        }
      };
    });
  }

  document.addEventListener('contextmenu', (e) => {
    // Allow native context menu inside editable inputs, textareas, code/terminal, or board cards
    if (
      e.target.closest(
        'input, textarea, [contenteditable="true"], .hl-terminal-lens, .board-card, .docked-app-surface, .settings-sheet'
      )
    ) {
      return;
    }
    e.preventDefault();
    openContextMenu(e.clientX, e.clientY);
  });

  /* =========================================================================
   * 2. DEDICATED SETTINGS & PERSONALIZATION SHEET (`Impostazioni MinOS`)
   * ========================================================================= */
  function openSettings(tab = 'appearance') {
    desktopStore.settingsTab = tab;
    desktopStore.settingsOpen = true;
    closeHostPopovers();
    closeContextMenu();
    renderSettingsSheet();
    settingsBackdropEl?.classList.add('open');
  }

  function closeSettings() {
    desktopStore.settingsOpen = false;
    settingsBackdropEl?.classList.remove('open');
  }

  function renderSettingsSheet() {
    if (!settingsBackdropEl) return;
    const prof = getProfile();
    const curShader = prof.styles?.shader_preset || 'metaball-aurora';
    const curTheme = prof.styles?.theme_mode || 'dark';
    const curTopo = prof.layout?.topology || 'orbital-cluster';
    const curNav = prof.navigation?.lens_nav_style || 'floating-pills';
    const curVoiceHints = prof.navigation?.show_voice_hints !== false;
    const splitPct = Math.round((prof.layout?.detail_split_ratio || 0.42) * 100);
    const tab = desktopStore.settingsTab;
    const usbVol = desktopStore.volumes[0];

    let bodyHtml = '';
    if (tab === 'appearance') {
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Modalità colore</span><span> Contrasto verificato (WCAG AA)</span></div>
          <div class="settings-grid-2">
            <button type="button" class="settings-card-opt ${curTheme === 'dark' ? 'active' : ''}" data-set-theme="dark">
              <div class="settings-opt-title">Notte profonda</div>
              <div class="settings-opt-sub">Vetro rifrattivo su sfondo calmo scuro</div>
            </button>
            <button type="button" class="settings-card-opt ${curTheme === 'light' ? 'active' : ''}" data-set-theme="light">
              <div class="settings-opt-title">Carta chiara</div>
              <div class="settings-opt-sub">Luminoso ed editoriale per ambienti soleggiati</div>
            </button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Atmosfera del desktop</span></div>
          <div class="settings-grid-2">
            ${studioPresets
              .map(
                (p) => `
              <button type="button" class="settings-card-opt ${curShader === p.patch?.styles?.shader_preset ? 'active' : ''}" data-set-preset="${escapeHtml(p.id)}">
                <div class="settings-opt-title">${escapeHtml(p.title)}</div>
                <div class="settings-opt-sub">${escapeHtml(p.reason)}</div>
              </button>`
              )
              .join('')}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Ripristino sicuro</span><span>Ctrl+Alt+R</span></div>
          <div style="display:flex;gap:8px;flex-wrap:wrap;">
            ${canRollbackUi() ? '<button type="button" class="btn" id="settings-undo-ui">Annulla ultima modifica</button>' : ''}
            <button type="button" class="btn" id="settings-reset-ui">Ripristina aspetto originale</button>
          </div>
        </div>
      `;
    } else if (tab === 'layout') {
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Disposizione delle bolle</span></div>
          <div class="settings-grid-2">
            ${[
              ['orbital-cluster', 'Cluster di bolle fluido', 'Le 5 bolle si toccano al centro come schiuma viva'],
              ['docked-columns', 'Colonna laterale', 'Bolle ordinate lungo il bordo sinistro'],
              ['focus-zen', 'Focus Zen', 'La bolla principale al centro, le altre attorno'],
              ['grid-bento', 'Griglia ordinata', 'Disposizione simmetrica a schede distinte'],
            ]
              .map(
                ([id, title, sub]) => `
              <button type="button" class="settings-card-opt ${curTopo === id ? 'active' : ''}" data-set-topo="${id}">
                <div class="settings-opt-title">${title}</div>
                <div class="settings-opt-sub">${sub}</div>
              </button>`
              )
              .join('')}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Stile schede e viste aperte</span></div>
          <div class="settings-grid-2">
            ${[
              ['floating-pills', 'Pillole morbide', 'Barra leggera sopra la superficie attiva'],
              ['vertical-rail', 'Colonna viste', 'Elenco verticale compatto'],
              ['keybind-tabs', 'Scorciatoie visibili', 'Mostra ⌥1, ⌥2… accanto a ogni vista'],
              ['minimal-breadcrumbs', 'Essenziale', 'Nasconde le schede quando non servono'],
            ]
              .map(
                ([id, title, sub]) => `
              <button type="button" class="settings-card-opt ${curNav === id ? 'active' : ''}" data-set-nav="${id}">
                <div class="settings-opt-title">${title}</div>
                <div class="settings-opt-sub">${sub}</div>
              </button>`
              )
              .join('')}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Ampiezza colonna bolla (${splitPct}%)</span></div>
          <input type="range" min="30" max="54" value="${splitPct}" class="sys-slider" id="settings-split-slider" />
          <label style="display:flex;align-items:center;gap:8px;font-size:12.5px;color:var(--text-secondary);margin-top:6px;cursor:pointer;">
            <input type="checkbox" id="settings-voice-hints" ${curVoiceHints ? 'checked' : ''} />
            Mostra suggerimenti vocali “Prova a dire…” nella schermata principale
          </label>
        </div>
      `;
    } else if (tab === 'devices') {
      const snap = getSnapshot();
      const activeBubbles = (snap?.bubbles || []).filter(
        (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
      );
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Archiviazione rimovibile &amp; USB</span></div>
          <div class="sys-device-row" style="padding:11px 13px;">
            <div class="sys-row-main">
              <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
              <div>
                <div class="sys-row-title">${escapeHtml(usbVol.label)} (${escapeHtml(usbVol.fsType)})</div>
                <div class="sys-row-sub">${
                  usbVol.mounted
                    ? `${formatBytes(usbVol.freeBytes)} liberi su ${formatBytes(usbVol.totalBytes)} · ${escapeHtml(usbVol.mountPoint)}`
                    : 'Rimossa in sicurezza — pronta da ricollegare'
                }</div>
              </div>
            </div>
            <button type="button" class="btn" id="settings-usb-toggle">${usbVol.mounted ? '⏏ Espelli' : 'Collega'}</button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Dispositivi personali sincronizzati</span></div>
          <div class="sys-row-list">
            <div class="sys-device-row"><span class="sys-row-title">Questo computer</span><span class="sys-pill-state" style="color:#7dfce0;">In uso</span></div>
            <div class="sys-device-row"><span class="sys-row-title">Telefono · Messaggi, chiamate e foto</span><span class="sys-pill-state">Collegato</span></div>
            <div class="sys-device-row"><span class="sys-row-title">Portatile studio · Documenti</span><span class="sys-pill-state">In standby</span></div>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Permessi automatici delle bolle (${activeBubbles.length})</span></div>
          <button type="button" class="btn btn-pop" id="settings-revoke-btn" style="align-self:flex-start;">Sospendi tutti gli accessi automatici</button>
        </div>
      `;
    } else {
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Applicazioni integrate nello Stage Wayland</span></div>
          <div class="settings-grid-2">
            ${APP_CATALOG.filter((a) => a.id !== 'settings')
              .map(
                (app) => `
              <button type="button" class="settings-card-opt" data-launch-app="${escapeHtml(app.id)}">
                <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                  <span class="settings-opt-title">${escapeHtml(app.name)}</span>
                  <span class="source-tag">${escapeHtml(app.badge)}</span>
                </div>
                <div class="settings-opt-sub">${escapeHtml(app.summary)}</div>
              </button>`
              )
              .join('')}
          </div>
        </div>
      `;
    }

    const tabTitles = {
      appearance: 'Aspetto e Stile',
      layout: 'Disposizione e Viste',
      devices: 'Dispositivi e Archiviazione',
      apps: 'Applicazioni',
    };

    settingsBackdropEl.innerHTML = `
      <div class="settings-sheet glass" role="dialog" aria-label="Impostazioni MinOS">
        <aside class="settings-sidebar">
          <div class="settings-brand">Impostazioni MinOS</div>
          <button type="button" class="settings-nav-btn ${tab === 'appearance' ? 'active' : ''}" data-stab="appearance">${DESKTOP_ICONS.sliders}<span>Aspetto e Stile</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'layout' ? 'active' : ''}" data-stab="layout">${DESKTOP_ICONS.sparkles}<span>Disposizione</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'devices' ? 'active' : ''}" data-stab="devices">${DESKTOP_ICONS.usb}<span>Dispositivi &amp; USB</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'apps' ? 'active' : ''}" data-stab="apps">${DESKTOP_ICONS.folder}<span>Applicazioni</span></button>
        </aside>
        <div class="settings-main">
          <div class="settings-head">
            <div class="settings-title">${tabTitles[tab] || 'Impostazioni'}</div>
            <button type="button" class="settings-close" id="settings-close-btn" aria-label="Chiudi impostazioni">×</button>
          </div>
          <div class="settings-content">${bodyHtml}</div>
        </div>
      </div>
    `;

    settingsBackdropEl.querySelector('#settings-close-btn').onclick = closeSettings;
    settingsBackdropEl.querySelectorAll('[data-stab]').forEach((b) => {
      b.onclick = () => {
        desktopStore.settingsTab = b.dataset.stab;
        renderSettingsSheet();
      };
    });
    settingsBackdropEl.querySelectorAll('[data-set-theme]').forEach((b) => {
      b.onclick = () => {
        const mode = b.dataset.setTheme;
        const patch =
          mode === 'light'
            ? {
                styles: {
                  theme_mode: 'light',
                  shader_preset: 'calm-paper',
                  palette: { bg_void: '#F5F3EE', text_primary: '#18181B', text_muted: '#52525B', accent_primary: '#0F766E' },
                },
              }
            : {
                styles: {
                  theme_mode: 'dark',
                  shader_preset: 'metaball-aurora',
                  palette: { bg_void: '#05060C', text_primary: '#F3F6FC', text_muted: '#94A3B8', accent_primary: '#2EF2B8' },
                },
              };
        applyUiAdaptation(patch, `Tema ${mode}`).then(renderSettingsSheet);
      };
    });
    settingsBackdropEl.querySelectorAll('[data-set-preset]').forEach((b) => {
      b.onclick = () => {
        const p = studioPresets.find((x) => x.id === b.dataset.setPreset);
        if (p) applyUiAdaptation(p.patch, p.reason).then(renderSettingsSheet);
      };
    });
    settingsBackdropEl.querySelectorAll('[data-set-topo]').forEach((b) => {
      b.onclick = () =>
        applyUiAdaptation({ layout: { topology: b.dataset.setTopo } }, `Disposizione ${b.dataset.setTopo}`).then(
          renderSettingsSheet
        );
    });
    settingsBackdropEl.querySelectorAll('[data-set-nav]').forEach((b) => {
      b.onclick = () =>
        applyUiAdaptation({ navigation: { lens_nav_style: b.dataset.setNav } }, `Viste ${b.dataset.setNav}`).then(
          renderSettingsSheet
        );
    });
    const splitSlider = settingsBackdropEl.querySelector('#settings-split-slider');
    if (splitSlider) {
      splitSlider.onchange = () => {
        applyUiAdaptation({ layout: { detail_split_ratio: Number(splitSlider.value) / 100 } }, 'Proporzione stage').then(
          renderSettingsSheet
        );
      };
    }
    const hintsCheck = settingsBackdropEl.querySelector('#settings-voice-hints');
    if (hintsCheck) {
      hintsCheck.onchange = () => {
        applyUiAdaptation({ navigation: { show_voice_hints: hintsCheck.checked } }, 'Suggerimenti vocali').then(
          renderSettingsSheet
        );
      };
    }
    const undoBtn = settingsBackdropEl.querySelector('#settings-undo-ui');
    if (undoBtn) undoBtn.onclick = () => rollbackUi().then(renderSettingsSheet);
    const resetBtn = settingsBackdropEl.querySelector('#settings-reset-ui');
    if (resetBtn) resetBtn.onclick = () => resetOriginalOrganicUi().then(renderSettingsSheet);

    const usbToggle = settingsBackdropEl.querySelector('#settings-usb-toggle');
    if (usbToggle) {
      usbToggle.onclick = () => {
        if (usbVol.mounted) {
          ejectVolume(desktopStore, usbVol.id);
          showToast(`${usbVol.label} rimossa in sicurezza`);
        } else {
          mountVolume(desktopStore, usbVol.id);
          showToast(`${usbVol.label} collegata`);
        }
        renderUsbPill();
        renderSettingsSheet();
        rerenderStage();
      };
    }
    const revBtn = settingsBackdropEl.querySelector('#settings-revoke-btn');
    if (revBtn) {
      revBtn.onclick = () => showToast('Accessi automatici sospesi');
    }
    settingsBackdropEl.querySelectorAll('[data-launch-app]').forEach((b) => {
      b.onclick = () => {
        closeSettings();
        launchAppById(b.dataset.launchApp);
      };
    });
  }

  settingsBackdropEl?.addEventListener('click', (e) => {
    if (e.target === settingsBackdropEl) closeSettings();
  });

  /* =========================================================================
   * 3. CLICKABLE CLOCK → CALENDAR & AGENDA DRAWER (`Oggi & Calendario`)
   * ========================================================================= */
  function closeCalendarDrawer() {
    desktopStore.calendarDrawerOpen = false;
    calendarDrawerEl?.classList.remove('open');
    document.getElementById('clock')?.classList.remove('active');
  }

  function toggleCalendarDrawer() {
    const next = !calendarDrawerEl?.classList.contains('open');
    closeHostPopovers();
    closeContextMenu();
    closeCommsPopover();
    if (!next) {
      closeCalendarDrawer();
      return;
    }
    desktopStore.calendarDrawerOpen = true;
    renderCalendarDrawer();
    calendarDrawerEl?.classList.add('open');
    document.getElementById('clock')?.classList.add('active');
  }

  function renderCalendarDrawer() {
    if (!calendarDrawerEl) return;
    const selDate = desktopStore.selectedCalendarDate || '2026-12-20';
    const selDayNum = Number(selDate.split('-')[2]) || 20;
    const evDays = new Set(desktopStore.calendarEvents.map((e) => Number(e.date.split('-')[2])));
    const dayEvents = desktopStore.calendarEvents.filter((e) => e.date === selDate);

    // Dec 2026 starts on Tuesday (offset = 1 when Mon=0)
    const dows = ['L', 'M', 'M', 'G', 'V', 'S', 'D'];
    const cells = [];
    for (let k = 0; k < 1; k++) cells.push('<span></span>');
    for (let d = 1; d <= 31; d++) {
      const iso = `2026-12-${String(d).padStart(2, '0')}`;
      const cls = [
        'cal-day',
        d === 20 ? 'is-today' : '',
        iso === selDate ? 'is-selected' : '',
        evDays.has(d) ? 'has-ev' : '',
      ]
        .filter(Boolean)
        .join(' ');
      cells.push(`<button type="button" class="${cls}" data-cal-date="${iso}">${d}</button>`);
    }

    calendarDrawerEl.innerHTML = `
      <div class="sys-pop-label">
        <span>Dicembre 2026</span>
        <span>${selDayNum === 20 ? 'Oggi · Domenica 20' : `${selDayNum} Dicembre`}</span>
      </div>
      <div class="cal-mini-grid">
        ${dows.map((w) => `<span class="cal-dow">${w}</span>`).join('')}
        ${cells.join('')}
      </div>
      <div class="sys-pop-label" style="margin-top:2px;">
        <span>Programma (${dayEvents.length})</span>
        <button type="button" class="btn" id="cal-open-full" style="padding:3px 9px;font-size:11px;">Apri Calendario</button>
      </div>
      <div class="sys-row-list">
        ${
          dayEvents.length
            ? dayEvents
                .map(
                  (ev) => `
                <div class="cal-ev-item" style="--ev-col:${escapeHtml(ev.color)};">
                  <div class="cal-ev-time">
                    <span>${escapeHtml(ev.time)} – ${escapeHtml(ev.endTime)}</span>
                    <span>${escapeHtml(ev.location)}</span>
                  </div>
                  <div class="cal-ev-title">${escapeHtml(ev.title)}</div>
                  ${
                    ev.canJoinCall
                      ? `<button type="button" class="btn btn-primary" data-join-call="${escapeHtml(ev.id)}" style="align-self:flex-start;padding:4px 10px;font-size:11.5px;margin-top:2px;">Entra nella videochiamata</button>`
                      : ''
                  }
                </div>`
                )
                .join('')
            : '<div style="font-size:12px;color:var(--text-secondary);padding:6px 2px;">Nessun impegno per questa giornata.</div>'
        }
      </div>
      <form class="cal-quick-form" id="cal-quick-form">
        <input type="text" class="cal-quick-input" id="cal-quick-input" placeholder="Nuovo evento (es. 16:30 Call Marta)…" />
        <button type="button" class="btn" id="cal-quick-submit">+</button>
      </form>
    `;

    calendarDrawerEl.querySelectorAll('[data-cal-date]').forEach((b) => {
      b.onclick = (ev) => {
        ev.stopPropagation();
        desktopStore.selectedCalendarDate = b.dataset.calDate;
        renderCalendarDrawer();
      };
    });
    calendarDrawerEl.querySelector('#cal-open-full').onclick = () => {
      closeCalendarDrawer();
      openStageApp('app-calendar');
    };
    calendarDrawerEl.querySelectorAll('[data-join-call]').forEach((b) => {
      b.onclick = () => {
        const ev = desktopStore.calendarEvents.find((x) => x.id === b.dataset.joinCall);
        closeCalendarDrawer();
        startVideoCall(ev?.title || 'Videochiamata', ev?.participants || ['Davide R.']);
      };
    });
    const addEvNow = () => {
      const inp = calendarDrawerEl.querySelector('#cal-quick-input');
      const raw = inp?.value?.trim();
      if (!raw) return;
      const m = raw.match(/^(\d{1,2}:\d{2})\s+(.+)$/);
      const time = m ? m[1].padStart(5, '0') : '16:30';
      const title = m ? m[2] : raw;
      addCalendarEvent(desktopStore, {
        title,
        time,
        endTime: '17:00',
        canJoinCall: /call|meet|riunione|video/i.test(title),
      });
      renderCalendarDrawer();
      rerenderStage();
      showToast(`Aggiunto in agenda: ${title}`);
    };
    calendarDrawerEl.querySelector('#cal-quick-submit').onclick = addEvNow;
    calendarDrawerEl.querySelector('#cal-quick-form').onsubmit = (e) => {
      e.preventDefault();
      addEvNow();
    };
  }

  /* =========================================================================
   * 4. COMMS & PHONE CALLS POPOVER (`#comms-popover`)
   * ========================================================================= */
  function updateCommsBadge() {
    const pip = document.getElementById('comms-unread-pip');
    if (pip) pip.hidden = totalUnreadComms(desktopStore) === 0;
  }

  function closeCommsPopover() {
    desktopStore.commsPopoverOpen = false;
    commsPopoverEl?.classList.remove('open');
  }

  function toggleCommsPopover() {
    const next = !commsPopoverEl?.classList.contains('open');
    closeHostPopovers();
    closeContextMenu();
    closeCalendarDrawer();
    if (!next) {
      closeCommsPopover();
      return;
    }
    desktopStore.commsPopoverOpen = true;
    renderCommsPopover();
    commsPopoverEl?.classList.add('open');
  }

  function renderCommsPopover() {
    if (!commsPopoverEl) return;
    updateCommsBadge();
    const missed = desktopStore.callLogs.filter((c) => c.kind === 'missed');

    commsPopoverEl.innerHTML = `
      <div class="sys-pop-label">
        <span>Messaggi &amp; Chiamate</span>
        <button type="button" class="btn" id="comms-open-stage" style="padding:3px 9px;font-size:11px;">Apri tutto</button>
      </div>
      ${
        missed.length
          ? `<div class="sys-device-row" style="border-color:rgba(251,113,133,0.35);background:rgba(244,63,94,0.09);">
              <div>
                <div class="sys-row-title" style="color:#fda4af;">Chiamata persa · ${escapeHtml(missed[0].contact)}</div>
                <div class="sys-row-sub">${escapeHtml(missed[0].time)} · ${escapeHtml(missed[0].via)}</div>
              </div>
              <button type="button" class="btn btn-primary" data-call-contact="${escapeHtml(missed[0].contact)}" style="padding:4px 10px;font-size:11.5px;">Richiama</button>
            </div>`
          : ''
      }
      <div class="sys-row-list">
        ${desktopStore.commsThreads
          .map((th) => {
            const last = th.messages[th.messages.length - 1];
            return `
            <div class="comms-thread-item">
              <div class="comms-head-row">
                <div class="sys-row-main">
                  <span class="comms-avatar" style="background:${escapeHtml(th.color)};">${escapeHtml(th.avatar)}</span>
                  <div>
                    <div class="sys-row-title">${escapeHtml(th.contact)} ${th.unread ? `<span style="color:#38bdf8;font-size:11px;">(${th.unread})</span>` : ''}</div>
                    <div class="sys-row-sub">${escapeHtml(th.channel)} · ${escapeHtml(th.time)}</div>
                  </div>
                </div>
                <button type="button" class="btn" data-open-thread="${escapeHtml(th.id)}" style="padding:3px 8px;font-size:11px;">Apri</button>
              </div>
              <div style="font-size:12px;color:var(--text-secondary);line-height:1.38;">${escapeHtml(last?.text || '')}</div>
              <div class="comms-reply-row">
                <input type="text" class="cal-quick-input" data-reply-input="${escapeHtml(th.id)}" placeholder="Rispondi a ${escapeHtml(th.contact)}…" />
                <button type="button" class="btn btn-primary" data-reply-send="${escapeHtml(th.id)}" style="padding:5px 10px;font-size:11.5px;">Invia</button>
              </div>
            </div>`;
          })
          .join('')}
      </div>
    `;

    commsPopoverEl.querySelector('#comms-open-stage').onclick = () => {
      closeCommsPopover();
      openStageApp('app-comms');
    };
    commsPopoverEl.querySelectorAll('[data-call-contact]').forEach((b) => {
      b.onclick = () => {
        desktopStore.callLogs.forEach((c) => {
          if (c.kind === 'missed') c.kind = 'incoming';
        });
        updateCommsBadge();
        closeCommsPopover();
        startVideoCall(`Chiamata con ${b.dataset.callContact}`, [b.dataset.callContact]);
      };
    });
    commsPopoverEl.querySelectorAll('[data-open-thread]').forEach((b) => {
      b.onclick = () => {
        desktopStore.activeCommsThreadId = b.dataset.openThread;
        const th = desktopStore.commsThreads.find((t) => t.id === b.dataset.openThread);
        if (th) th.unread = 0;
        updateCommsBadge();
        closeCommsPopover();
        openStageApp('app-comms');
      };
    });
    commsPopoverEl.querySelectorAll('[data-reply-send]').forEach((b) => {
      const tid = b.dataset.replySend;
      const inp = commsPopoverEl.querySelector(`[data-reply-input="${tid}"]`);
      const sendNow = () => {
        const val = inp?.value?.trim();
        if (!val) return;
        const th = desktopStore.commsThreads.find((t) => t.id === tid);
        sendCommsReply(desktopStore, tid, val);
        updateCommsBadge();
        renderCommsPopover();
        rerenderStage();
        showToast(`Messaggio inviato a ${th?.contact || 'contatto'}`);
      };
      b.onclick = sendNow;
      inp?.addEventListener('keydown', (ev) => {
        if (ev.key === 'Enter') {
          ev.preventDefault();
          sendNow();
        }
      });
    });
  }

  /* =========================================================================
   * 5. USB STICK HOTPLUG PILL & SPATIAL FILE DRAG-AND-DROP
   * ========================================================================= */
  function handleDropFileToUsb(fileId) {
    const res = copyFileToVolume(desktopStore, fileId);
    if (!res.ok) {
      showToast(res.error);
      return;
    }
    renderUsbPill();
    rerenderStage();
    if (res.alreadyOnUsb) {
      showToast(`${res.file.name} è già sulla chiavetta`);
    } else {
      showToast(
        `${res.file.name} copiato su ${res.volume.label}`,
        res.undo
          ? () => {
              res.undo();
              renderUsbPill();
              rerenderStage();
            }
          : null
      );
    }
  }

  function renderUsbPill() {
    if (!usbPillEl) return;
    const vol = desktopStore.volumes[0];
    if (!vol || !vol.mounted) {
      usbPillEl.hidden = true;
      return;
    }
    const usbCount = desktopStore.files.filter((f) => f.volumeId === vol.id).length;
    usbPillEl.hidden = false;
    usbPillEl.innerHTML = `
      <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
      <div>
        <div class="usb-meta-title">${escapeHtml(vol.label)}</div>
        <div class="usb-meta-sub">${formatBytes(vol.freeBytes)} liberi · ${usbCount} file</div>
      </div>
      <button type="button" class="usb-eject-btn" id="usb-pill-eject" title="Espelli in sicurezza">${DESKTOP_ICONS.eject}</button>
    `;

    usbPillEl.onclick = (e) => {
      if (e.target.closest('#usb-pill-eject')) return;
      desktopStore.filesFilter = 'recent';
      desktopStore.filesSplitUsb = true;
      openStageApp('app-files');
    };
    const ej = usbPillEl.querySelector('#usb-pill-eject');
    if (ej) {
      ej.onclick = (e) => {
        e.stopPropagation();
        ejectVolume(desktopStore, vol.id);
        renderUsbPill();
        rerenderStage();
        showToast(`${vol.label} rimossa in sicurezza`, () => {
          mountVolume(desktopStore, vol.id);
          renderUsbPill();
          rerenderStage();
        });
      };
    }
  }

  if (usbPillEl) {
    usbPillEl.addEventListener('dragover', (e) => {
      e.preventDefault();
      usbPillEl.classList.add('drag-over');
    });
    usbPillEl.addEventListener('dragleave', () => usbPillEl.classList.remove('drag-over'));
    usbPillEl.addEventListener('drop', (e) => {
      e.preventDefault();
      usbPillEl.classList.remove('drag-over');
      const fid = e.dataTransfer?.getData('text/minos-file-id') || e.dataTransfer?.getData('text/plain');
      if (fid) handleDropFileToUsb(fid);
    });
  }

  /* =========================================================================
   * 6. UNIFIED ORIZZONTE LAUNCHER (`minos-launcher` Continuum)
   * ========================================================================= */
  function launchAppById(appId, opts = {}) {
    if (appId === 'settings') {
      openSettings('appearance');
      return;
    }
    if (opts.fileId) {
      desktopStore.activeFileId = opts.fileId;
    }
    if (appId === 'youtube') {
      desktopStore.media.playing = true;
      desktopStore.media.pipActive = false;
      renderPipWindow();
    }
    openStageApp(`app-${appId}`);
  }

  function executeLauncherSelection(item) {
    if (!item) return false;
    hideLauncher();
    if (omniInputEl) {
      omniInputEl.value = '';
      omniInputEl.dispatchEvent(new Event('input'));
    }
    if (item.type === 'app') {
      launchAppById(item.appId);
      return true;
    }
    if (item.type === 'file') {
      desktopStore.activeFileId = item.fileId;
      launchAppById(item.appId, { fileId: item.fileId });
      return true;
    }
    if (item.type === 'media') {
      desktopStore.media.activeVideoId = item.videoId;
      desktopStore.media.customYoutubeUrl = null;
      desktopStore.media.playing = true;
      desktopStore.media.pipActive = false;
      renderPipWindow();
      openStageApp('app-youtube');
      return true;
    }
    if (item.type === 'youtube-url') {
      desktopStore.media.customYoutubeUrl = item.url;
      desktopStore.media.customTitle = item.url;
      desktopStore.media.playing = true;
      desktopStore.media.pipActive = false;
      renderPipWindow();
      openStageApp('app-youtube');
      return true;
    }
    if (item.type === 'url') {
      desktopStore.browser.url = item.url;
      desktopStore.browser.title = item.url.replace(/^https?:\/\//, '');
      openStageApp('app-browser');
      return true;
    }
    return false; // 'ai' intent falls through to normal Orizzonte thought submission!
  }

  function renderLauncher(rawQuery, forceOpen = false) {
    if (!launcherPopupEl) return;
    const q = String(rawQuery || '').trim();
    if (!q && !forceOpen) {
      hideLauncher();
      return;
    }
    launcherItems = searchLauncherItems(q, desktopStore);
    // Only auto-open while typing if there is an actual App, File, URL, or Media match above the AI fallback
    if (!forceOpen && launcherItems.length <= 1 && launcherItems[0]?.type === 'ai') {
      hideLauncher();
      return;
    }
    launcherSelectedIdx = Math.min(launcherSelectedIdx, Math.max(0, launcherItems.length - 1));
    launcherVisible = true;

    launcherPopupEl.innerHTML = launcherItems
      .map(
        (it, idx) => `
        <button type="button" class="launcher-row ${idx === launcherSelectedIdx ? 'is-selected' : ''}" data-lidx="${idx}">
          <div class="launcher-row-left">
            <span class="launcher-icon">${DESKTOP_ICONS[it.icon] || DESKTOP_ICONS.sparkles}</span>
            <div style="min-width:0;">
              <div class="launcher-title">${escapeHtml(it.title)}</div>
              <div class="launcher-sub">${escapeHtml(it.subtitle)}</div>
            </div>
          </div>
          <div class="launcher-right">
            <span class="source-tag">${escapeHtml(it.badge)}</span>
            <span class="launcher-hint">${escapeHtml(it.enterHint)}</span>
          </div>
        </button>`
      )
      .join('');
    launcherPopupEl.classList.add('open');

    launcherPopupEl.querySelectorAll('[data-lidx]').forEach((btn) => {
      btn.onclick = () => {
        const chosen = launcherItems[Number(btn.dataset.lidx)];
        if (chosen?.type === 'ai') {
          const prompt = chosen.prompt;
          hideLauncher();
          host.submitAiPrompt(prompt);
        } else {
          executeLauncherSelection(chosen);
        }
      };
    });
  }

  function hideLauncher() {
    launcherVisible = false;
    launcherSelectedIdx = 0;
    launcherPopupEl?.classList.remove('open');
  }

  if (omniInputEl) {
    omniInputEl.addEventListener('input', () => {
      launcherSelectedIdx = 0;
      renderLauncher(omniInputEl.value, false);
    });
    omniInputEl.addEventListener('keydown', (e) => {
      if (!launcherVisible || !launcherItems.length) return;
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        launcherSelectedIdx = (launcherSelectedIdx + 1) % launcherItems.length;
        renderLauncher(omniInputEl.value, true);
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        launcherSelectedIdx = (launcherSelectedIdx - 1 + launcherItems.length) % launcherItems.length;
        renderLauncher(omniInputEl.value, true);
      } else if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        hideLauncher();
      } else if (e.key === 'Enter') {
        const chosen = launcherItems[launcherSelectedIdx];
        if (chosen && chosen.type !== 'ai') {
          e.preventDefault();
          e.stopPropagation();
          executeLauncherSelection(chosen);
        } else {
          hideLauncher();
        }
      }
    });
  }

  /* =========================================================================
   * 7. MEDIA / YOUTUBE ENGINE & AUTOMATIC CORNER PICTURE-IN-PICTURE (`PiP`)
   * ========================================================================= */
  function currentMediaVideo() {
    return (
      MEDIA_CATALOG.find((m) => m.id === desktopStore.media.activeVideoId) || MEDIA_CATALOG[0]
    );
  }

  function drawProceduralVideoFrame(canvas, nowMs) {
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const w = canvas.width;
    const h = canvas.height;
    const vid = currentMediaVideo();
    const t = desktopStore.media.playing ? nowMs * 0.0012 : desktopStore.media.progressSec * 0.05;

    const grad = ctx.createLinearGradient(0, 0, w, h);
    grad.addColorStop(0, '#070b18');
    grad.addColorStop(0.55, '#0f172a');
    grad.addColorStop(1, '#1e1b4b');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, w, h);

    vid.palette.forEach((hex, idx) => {
      const cx = w * (0.3 + 0.22 * idx + Math.sin(t * (0.8 + idx * 0.3) + idx * 2) * 0.16);
      const cy = h * (0.48 + Math.cos(t * (0.7 + idx * 0.25) + idx) * 0.22);
      const r = Math.min(w, h) * (0.42 + idx * 0.08);
      const rg = ctx.createRadialGradient(cx, cy, 4, cx, cy, r);
      rg.addColorStop(0, `${hex}aa`);
      rg.addColorStop(0.55, `${hex}33`);
      rg.addColorStop(1, 'transparent');
      ctx.fillStyle = rg;
      ctx.beginPath();
      ctx.arc(cx, cy, r, 0, Math.PI * 2);
      ctx.fill();
    });

    // Subtle cinema waveform / horizon lines
    ctx.strokeStyle = 'rgba(255,255,255,0.22)';
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    for (let x = 0; x <= w; x += 8) {
      const y =
        h * 0.56 +
        Math.sin(x * 0.018 + t * 2.4) * (h * 0.07) +
        Math.cos(x * 0.032 - t * 1.7) * (h * 0.04);
      if (x === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.stroke();
  }

  function ensureMediaLoop() {
    if (mediaAnimFrame) return;
    let lastSecTick = performance.now();
    const tick = (now) => {
      const stageCanvas = document.getElementById('stage-media-canvas');
      const pipCanvas = document.getElementById('pip-media-canvas');
      if (!stageCanvas && (!desktopStore.media.pipActive || !pipCanvas)) {
        mediaAnimFrame = null;
        return;
      }
      if (desktopStore.media.playing && now - lastSecTick >= 1000) {
        const vid = currentMediaVideo();
        desktopStore.media.progressSec = (desktopStore.media.progressSec + 1) % vid.durationSec;
        lastSecTick = now;
        const timeEl = document.getElementById('media-time-label');
        if (timeEl) timeEl.textContent = `${fmtSec(desktopStore.media.progressSec)} / ${vid.durationLabel}`;
      }
      if (stageCanvas) drawProceduralVideoFrame(stageCanvas, now);
      if (desktopStore.media.pipActive && pipCanvas) drawProceduralVideoFrame(pipCanvas, now);
      mediaAnimFrame = requestAnimationFrame(tick);
    };
    mediaAnimFrame = requestAnimationFrame(tick);
  }

  function fmtSec(s) {
    const m = Math.floor(s / 60);
    const r = Math.floor(s % 60);
    return `${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}`;
  }

  function syncMediaPipOnViewChange() {
    const view = getCurrentDetailView();
    const inDetail = isInDetailMode();
    const onMediaStage = inDetail && (view === 'app-youtube' || view === 'app-call');

    if (!onMediaStage && (desktopStore.media.playing || desktopStore.activeCall)) {
      desktopStore.media.pipActive = true;
    } else if (onMediaStage) {
      desktopStore.media.pipActive = false;
    }
    renderPipWindow();
  }

  function renderPipWindow() {
    if (!pipWindowEl) return;
    if (!desktopStore.media.pipActive) {
      pipWindowEl.hidden = true;
      return;
    }
    const isCall = Boolean(desktopStore.activeCall);
    const vid = currentMediaVideo();
    const title = isCall
      ? desktopStore.activeCall.title
      : desktopStore.media.customTitle || vid.title;

    pipWindowEl.hidden = false;
    if (desktopStore.media.pipX !== null && desktopStore.media.pipY !== null) {
      pipWindowEl.style.left = `${desktopStore.media.pipX}px`;
      pipWindowEl.style.top = `${desktopStore.media.pipY}px`;
      pipWindowEl.style.right = 'auto';
      pipWindowEl.style.bottom = 'auto';
    }

    pipWindowEl.innerHTML = `
      <canvas class="pip-canvas" id="pip-media-canvas" width="384" height="216"></canvas>
      <div class="pip-chrome">
        <div class="pip-top-row">
          <span class="source-tag" style="background:rgba(10,16,30,0.75);color:#7dfce0;">${isCall ? 'In chiamata' : 'Picture-in-Picture'}</span>
          <div style="display:flex;gap:5px;">
            <button type="button" class="pip-icon-btn" id="pip-expand-btn" title="Torna a schermo intero">⤢</button>
            <button type="button" class="pip-icon-btn" id="pip-close-btn" title="Chiudi">×</button>
          </div>
        </div>
        <div class="pip-bottom-row">
          <div class="pip-title">${escapeHtml(title)}</div>
          ${
            isCall
              ? '<button type="button" class="pip-icon-btn" id="pip-endcall-btn" style="background:rgba(244,63,94,0.8);">Chiudi call</button>'
              : `<button type="button" class="pip-icon-btn" id="pip-play-btn">${desktopStore.media.playing ? '❚❚' : '▶'}</button>`
          }
        </div>
      </div>
    `;

    pipWindowEl.querySelector('#pip-expand-btn').onclick = (e) => {
      e.stopPropagation();
      desktopStore.media.pipActive = false;
      renderPipWindow();
      openStageApp(isCall ? 'app-call' : 'app-youtube');
    };
    pipWindowEl.querySelector('#pip-close-btn').onclick = (e) => {
      e.stopPropagation();
      desktopStore.media.pipActive = false;
      desktopStore.media.playing = false;
      desktopStore.activeCall = null;
      renderPipWindow();
    };
    const playBtn = pipWindowEl.querySelector('#pip-play-btn');
    if (playBtn) {
      playBtn.onclick = (e) => {
        e.stopPropagation();
        desktopStore.media.playing = !desktopStore.media.playing;
        renderPipWindow();
        ensureMediaLoop();
      };
    }
    const endCallBtn = pipWindowEl.querySelector('#pip-endcall-btn');
    if (endCallBtn) {
      endCallBtn.onclick = (e) => {
        e.stopPropagation();
        desktopStore.activeCall = null;
        desktopStore.media.pipActive = false;
        renderPipWindow();
        showToast('Chiamata terminata');
      };
    }
    ensureMediaLoop();
  }

  // Draggable Corner PiP
  if (pipWindowEl) {
    const pipDrag = { active: false, sx: 0, sy: 0, ox: 0, oy: 0 };
    pipWindowEl.addEventListener('pointerdown', (e) => {
      if (e.target.closest('button')) return;
      const r = pipWindowEl.getBoundingClientRect();
      Object.assign(pipDrag, { active: true, sx: e.clientX, sy: e.clientY, ox: r.left, oy: r.top });
      pipWindowEl.setPointerCapture(e.pointerId);
    });
    pipWindowEl.addEventListener('pointermove', (e) => {
      if (!pipDrag.active) return;
      const nx = Math.max(12, Math.min(window.innerWidth - 344, pipDrag.ox + (e.clientX - pipDrag.sx)));
      const ny = Math.max(54, Math.min(window.innerHeight - 210, pipDrag.oy + (e.clientY - pipDrag.sy)));
      desktopStore.media.pipX = nx;
      desktopStore.media.pipY = ny;
      pipWindowEl.style.left = `${nx}px`;
      pipWindowEl.style.top = `${ny}px`;
      pipWindowEl.style.right = 'auto';
      pipWindowEl.style.bottom = 'auto';
    });
    pipWindowEl.addEventListener('pointerup', () => {
      pipDrag.active = false;
    });
  }

  function startVideoCall(title, participants = ['Davide R.']) {
    desktopStore.activeCall = {
      title,
      participants,
      muted: false,
      cameraOn: true,
      startedAtMs: Date.now(),
    };
    desktopStore.media.pipActive = false;
    renderPipWindow();
    openStageApp('app-call');
  }

  /* =========================================================================
   * 8. FULL-STAGE (`⤢`) TOGGLE & DOCKED NATIVE / WEBAPP STAGE RENDERERS
   * ========================================================================= */
  function setFullStage(enabled) {
    desktopStore.fullStage = Boolean(enabled);
    document.body.classList.toggle('mode-full-stage', desktopStore.fullStage);
    if (stageExpandBtn) {
      stageExpandBtn.innerHTML = desktopStore.fullStage ? '⤡ Riduci a fianco' : '⤢ Tutto schermo';
    }
  }

  if (stageExpandBtn) {
    stageExpandBtn.onclick = () => setFullStage(!desktopStore.fullStage);
  }

  function renderDockedStage(viewId, mountContainer, currentRoomId) {
    const usbVol = desktopStore.volumes[0];
    const usbMounted = Boolean(usbVol?.mounted);

    if (viewId === 'app-files') {
      const fFilter = desktopStore.filesFilter;
      const visibleFiles = desktopStore.files.filter((f) => {
        if (f.volumeId && !usbMounted) return false;
        if (fFilter === 'room') return f.roomId === currentRoomId && !f.volumeId;
        if (fFilter === 'phone') return f.location === 'phone';
        if (fFilter === 'usb') return Boolean(f.volumeId);
        return !f.volumeId || fFilter === 'recent';
      });
      const usbFiles = desktopStore.files.filter((f) => f.volumeId === usbVol?.id);

      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              ${[
                ['recent', 'Recenti'],
                ['room', 'Questa stanza'],
                ['phone', 'Dal Telefono'],
                ...(usbMounted ? [['usb', `Chiavetta (${usbFiles.length})`]] : []),
              ]
                .map(
                  ([id, lbl]) =>
                    `<button type="button" class="btn ${fFilter === id ? 'btn-primary' : ''}" data-ffilter="${id}">${escapeHtml(lbl)}</button>`
                )
                .join('')}
            </div>
            <div class="docked-toolbar-group">
              ${
                usbMounted
                  ? `<button type="button" class="btn ${desktopStore.filesSplitUsb ? 'btn-primary' : ''}" id="files-toggle-split">Affianca Chiavetta USB</button>
                     <button type="button" class="btn" id="files-eject-usb">⏏ Espelli USB</button>`
                  : `<button type="button" class="btn" id="files-mount-usb">+ Collega Chiavetta USB</button>`
              }
            </div>
          </div>

          <div class="files-layout ${usbMounted && desktopStore.filesSplitUsb ? 'is-split-usb' : ''}">
            <div class="files-grid">
              ${visibleFiles
                .map((f) => {
                  const appName = APP_CATALOG.find((a) => a.id === f.appId)?.name || 'Apri';
                  return `
                  <div class="file-item-card" draggable="true" data-file-drag="${escapeHtml(f.id)}">
                    <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                      <span class="launcher-icon" style="width:28px;height:28px;">${DESKTOP_ICONS[f.kind === 'image' ? 'image' : f.kind === 'vector' ? 'vector' : f.kind]}</span>
                      <span class="source-tag">${escapeHtml(f.deviceLabel)}</span>
                    </div>
                    <div style="font-size:13.5px;font-weight:580;word-break:break-word;">${escapeHtml(f.name)}</div>
                    <div style="font-size:11.5px;color:var(--text-secondary);line-height:1.35;">${escapeHtml(f.summary)}</div>
                    <div style="font-size:11px;color:var(--text-muted);">${formatBytes(f.sizeBytes)} · ${escapeHtml(f.modifiedLabel)}</div>
                    <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:auto;padding-top:4px;">
                      <button type="button" class="btn btn-primary" data-open-file="${escapeHtml(f.id)}" style="padding:4px 10px;font-size:11.5px;">Apri in ${escapeHtml(appName)}</button>
                      ${
                        usbMounted && !f.volumeId
                          ? `<button type="button" class="btn" data-copy-usb="${escapeHtml(f.id)}" style="padding:4px 9px;font-size:11.5px;">→ USB</button>`
                          : ''
                      }
                    </div>
                  </div>`;
                })
                .join('')}
            </div>

            ${
              usbMounted && desktopStore.filesSplitUsb
                ? `<div class="usb-drop-pane" id="usb-split-dropzone">
                    <div style="display:flex;justify-content:space-between;align-items:center;">
                      <div>
                        <div style="font-size:13.5px;font-weight:600;">${escapeHtml(usbVol.label)}</div>
                        <div style="font-size:11.5px;color:var(--text-secondary);">${formatBytes(usbVol.freeBytes)} disponibili su ${formatBytes(usbVol.totalBytes)}</div>
                      </div>
                      <span class="app-pill-badge">${escapeHtml(usbVol.fsType)}</span>
                    </div>
                    <div style="font-size:11.5px;color:var(--text-muted);">Trascina qui un file per copiarlo sulla chiavetta.</div>
                    <div class="sys-row-list">
                      ${usbFiles
                        .map(
                          (uf) => `
                        <div class="sys-device-row">
                          <div>
                            <div class="sys-row-title">${escapeHtml(uf.name)}</div>
                            <div class="sys-row-sub">${formatBytes(uf.sizeBytes)} · ${escapeHtml(uf.modifiedLabel)}</div>
                          </div>
                          <button type="button" class="btn" data-open-file="${escapeHtml(uf.id)}" style="padding:3px 9px;font-size:11px;">Apri</button>
                        </div>`
                        )
                        .join('')}
                    </div>
                  </div>`
                : ''
            }
          </div>
        </div>
      `;

      mountContainer.querySelectorAll('[data-ffilter]').forEach((b) => {
        b.onclick = () => {
          desktopStore.filesFilter = b.dataset.ffilter;
          rerenderStage();
        };
      });
      const splitBtn = mountContainer.querySelector('#files-toggle-split');
      if (splitBtn) {
        splitBtn.onclick = () => {
          desktopStore.filesSplitUsb = !desktopStore.filesSplitUsb;
          rerenderStage();
        };
      }
      const ejBtn = mountContainer.querySelector('#files-eject-usb');
      if (ejBtn) {
        ejBtn.onclick = () => {
          ejectVolume(desktopStore, usbVol.id);
          renderUsbPill();
          rerenderStage();
          showToast(`${usbVol.label} rimossa in sicurezza`);
        };
      }
      const mntBtn = mountContainer.querySelector('#files-mount-usb');
      if (mntBtn) {
        mntBtn.onclick = () => {
          mountVolume(desktopStore);
          desktopStore.filesSplitUsb = true;
          renderUsbPill();
          rerenderStage();
          showToast('Chiavetta Kingston collegata');
        };
      }
      mountContainer.querySelectorAll('[data-open-file]').forEach((b) => {
        b.onclick = () => {
          const f = desktopStore.files.find((x) => x.id === b.dataset.openFile);
          if (f) launchAppById(f.appId, { fileId: f.id });
        };
      });
      mountContainer.querySelectorAll('[data-copy-usb]').forEach((b) => {
        b.onclick = () => handleDropFileToUsb(b.dataset.copyUsb);
      });
      mountContainer.querySelectorAll('[data-file-drag]').forEach((card) => {
        card.addEventListener('dragstart', (ev) => {
          ev.dataTransfer?.setData('text/minos-file-id', card.dataset.fileDrag);
          ev.dataTransfer?.setData('text/plain', card.dataset.fileDrag);
        });
      });
      const dz = mountContainer.querySelector('#usb-split-dropzone');
      if (dz) {
        dz.addEventListener('dragover', (ev) => {
          ev.preventDefault();
          dz.classList.add('drag-over');
        });
        dz.addEventListener('dragleave', () => dz.classList.remove('drag-over'));
        dz.addEventListener('drop', (ev) => {
          ev.preventDefault();
          dz.classList.remove('drag-over');
          const fid = ev.dataTransfer?.getData('text/minos-file-id') || ev.dataTransfer?.getData('text/plain');
          if (fid) handleDropFileToUsb(fid);
        });
      }
      return;
    }

    if (viewId === 'app-wordcraft') {
      const file =
        desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === 'wordcraft') ||
        desktopStore.files.find((f) => f.appId === 'wordcraft');
      const d = file.docData;
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">WordCraft · Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)}</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="wc-add-row">+ Riga tabella</button>
              ${usbMounted ? `<button type="button" class="btn" id="wc-save-usb">Copia su USB</button>` : ''}
              <button type="button" class="btn btn-primary" id="wc-save">Salva</button>
            </div>
          </div>
          <div class="wordcraft-page" contenteditable="true" id="wc-editor" spellcheck="false">
            <h3>${escapeHtml(d.heading)}</h3>
            <div class="wordcraft-lead">${escapeHtml(d.lead)}</div>
            ${d.paragraphs.map((p) => `<p>${escapeHtml(p)}</p>`).join('')}
            <table class="wordcraft-table">
              <thead><tr>${d.table[0].map((h) => `<th>${escapeHtml(h)}</th>`).join('')}</tr></thead>
              <tbody>
                ${d.table
                  .slice(1)
                  .map((row) => `<tr>${row.map((cell) => `<td>${escapeHtml(cell)}</td>`).join('')}</tr>`)
                  .join('')}
              </tbody>
            </table>
          </div>
          <div style="font-size:11.5px;color:var(--text-muted);">Puoi scrivere direttamente nel foglio oppure chiedere a MinOS qui sotto (es. “aggiungi una riga alla tabella”).</div>
        </div>
      `;
      mountContainer.querySelector('#wc-add-row').onclick = () => {
        d.table.push(['Nuova voce', '—', 'Inclusa']);
        rerenderStage();
      };
      const usbBtn = mountContainer.querySelector('#wc-save-usb');
      if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
      mountContainer.querySelector('#wc-save').onclick = () => {
        const h3 = mountContainer.querySelector('#wc-editor h3');
        if (h3) d.heading = h3.textContent.trim() || d.heading;
        file.modifiedLabel = 'Adesso · Salvato';
        showToast(`${file.name} salvato`);
      };
      return;
    }

    if (viewId === 'app-pdfcraft') {
      const file =
        desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === 'pdfcraft') ||
        desktopStore.files.find((f) => f.appId === 'pdfcraft');
      const pd = file.pdfData;
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">PdfCraft · Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)} · ${pd.pages} pag.</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn ${pd.highlight ? 'btn-primary' : ''}" id="pc-hl">Evidenzia</button>
              <button type="button" class="btn ${pd.compressed ? 'btn-primary' : ''}" id="pc-comp">Comprimi</button>
              <button type="button" class="btn ${pd.signed ? 'btn-primary' : ''}" id="pc-sign">Firma</button>
              ${usbMounted ? `<button type="button" class="btn" id="pc-usb">→ Chiavetta USB</button>` : ''}
            </div>
          </div>
          <div class="pdf-page" draggable="true" id="pc-draggable-pdf" style="max-width:560px;margin:0 auto;width:100%;cursor:grab;">
            <div class="pdf-page-head"><span>${escapeHtml(file.name)}</span><span>${pd.compressed ? 'Ottimizzato (−74%)' : formatBytes(file.sizeBytes)}</span></div>
            <div style="font-size:16px;font-weight:700;margin:4px 0;">Riepilogo documento</div>
            ${pd.rows
              .map(
                (r) =>
                  `<div class="pdf-row ${pd.highlight && r.highlight ? 'highlighted' : ''}"><span>${escapeHtml(r.label)}</span><strong>${escapeHtml(r.val)}</strong></div>`
              )
              .join('')}
            <div class="pdf-row total"><span>Totale</span><span>${escapeHtml(pd.total)}</span></div>
            ${pd.signed ? '<div class="pdf-signature">Carlo A. Venditti — Firmato digitalmente</div>' : ''}
          </div>
          <div style="font-size:11.5px;color:var(--text-muted);text-align:center;">Suggerimento: puoi trascinare il foglio direttamente sulla Chiavetta Kingston in basso a sinistra.</div>
        </div>
      `;
      mountContainer.querySelector('#pc-hl').onclick = () => {
        pd.highlight = !pd.highlight;
        rerenderStage();
      };
      mountContainer.querySelector('#pc-comp').onclick = () => {
        pd.compressed = !pd.compressed;
        rerenderStage();
      };
      mountContainer.querySelector('#pc-sign').onclick = () => {
        pd.signed = !pd.signed;
        rerenderStage();
      };
      const usbBtn = mountContainer.querySelector('#pc-usb');
      if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
      mountContainer.querySelector('#pc-draggable-pdf').addEventListener('dragstart', (ev) => {
        ev.dataTransfer?.setData('text/minos-file-id', file.id);
        ev.dataTransfer?.setData('text/plain', file.id);
      });
      return;
    }

    if (viewId === 'app-photocraft') {
      const file =
        desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === 'photocraft') ||
        desktopStore.files.find((f) => f.appId === 'photocraft');
      const ph = file.photoData;
      const filterCss = `brightness(${100 + ph.exposure}%) contrast(${100 + ph.contrast}%) saturate(${100 + ph.saturation}%) sepia(${Math.max(0, ph.warmth)}%)`;

      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">PhotoCraft · Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)} · Preset: ${escapeHtml(ph.preset)}</span>
            </div>
            <div class="docked-toolbar-group">
              ${usbMounted ? `<button type="button" class="btn" id="ph-usb">Esporta su USB</button>` : ''}
              <button type="button" class="btn btn-primary" id="ph-save">Esporta PNG</button>
            </div>
          </div>
          <div class="photocraft-stage">
            <div class="photocraft-preview" id="ph-preview" style="filter:${filterCss};">
              <div style="background:rgba(8,12,24,0.68);backdrop-filter:blur(10px);padding:10px 14px;border-radius:12px;color:#f8fafc;">
                <div style="font-size:13px;font-weight:600;">${escapeHtml(file.name)}</div>
                <div style="font-size:11px;opacity:0.8;">Sincronizzata da ${escapeHtml(file.deviceLabel)} · 3840×2160 RAW</div>
              </div>
            </div>
            <div style="display:flex;flex-direction:column;gap:11px;">
              <div>
                <div class="sys-pop-label"><span>Esposizione</span><span>${ph.exposure > 0 ? `+${ph.exposure}` : ph.exposure}</span></div>
                <input type="range" min="-35" max="40" value="${ph.exposure}" class="sys-slider" data-ph="exposure" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Contrasto</span><span>${ph.contrast}</span></div>
                <input type="range" min="-30" max="45" value="${ph.contrast}" class="sys-slider" data-ph="contrast" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Calore</span><span>${ph.warmth}</span></div>
                <input type="range" min="0" max="55" value="${ph.warmth}" class="sys-slider" data-ph="warmth" />
              </div>
              <div>
                <div class="sys-pop-label"><span>Saturazione</span><span>${ph.saturation}</span></div>
                <input type="range" min="-100" max="50" value="${ph.saturation}" class="sys-slider" data-ph="saturation" />
              </div>
            </div>
          </div>
        </div>
      `;
      mountContainer.querySelectorAll('[data-ph]').forEach((sl) => {
        sl.oninput = () => {
          ph[sl.dataset.ph] = Number(sl.value);
          ph.preset = 'Personalizzato';
          rerenderStage();
        };
      });
      const usbBtn = mountContainer.querySelector('#ph-usb');
      if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
      mountContainer.querySelector('#ph-save').onclick = () => showToast(`${file.name} esportata`);
      return;
    }

    if (viewId === 'app-vectorcraft') {
      const file =
        desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === 'vectorcraft') ||
        desktopStore.files.find((f) => f.appId === 'vectorcraft');
      const vd = file.vectorData;
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">VectorCraft · Superficie Wayland</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">${escapeHtml(file.name)}</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="vc-add-node">+ Nodo</button>
              <button type="button" class="btn" id="vc-cycle-col">Cambia colore</button>
              ${usbMounted ? `<button type="button" class="btn" id="vc-usb">→ USB</button>` : ''}
            </div>
          </div>
          <svg viewBox="0 0 640 240" style="width:100%;height:240px;background:rgba(6,10,20,0.7);border-radius:14px;border:1px solid var(--border-subtle);">
            ${vd.nodes
              .map((label, i) => {
                const step = 560 / Math.max(1, vd.nodes.length);
                const x = 40 + i * step;
                const nx = 40 + (i + 1) * step;
                return `
                  ${i < vd.nodes.length - 1 ? `<line x1="${x + 128}" y1="120" x2="${nx}" y2="120" stroke="${vd.secondary}" stroke-width="${vd.strokeWidth}" stroke-dasharray="5 4"/>` : ''}
                  <rect x="${x}" y="86" width="128" height="68" rx="14" fill="rgba(255,255,255,0.05)" stroke="${i === 0 ? vd.accent : vd.secondary}" stroke-width="${vd.strokeWidth}"/>
                  <text x="${x + 64}" y="124" text-anchor="middle" fill="#f1f5f9" font-size="11.5" font-weight="550">${escapeHtml(label)}</text>
                `;
              })
              .join('')}
          </svg>
        </div>
      `;
      mountContainer.querySelector('#vc-add-node').onclick = () => {
        vd.nodes.push(`Step ${vd.nodes.length + 1}`);
        rerenderStage();
      };
      mountContainer.querySelector('#vc-cycle-col').onclick = () => {
        vd.accent = vd.accent === '#2ef2b8' ? '#fbbf24' : '#2ef2b8';
        rerenderStage();
      };
      const usbBtn = mountContainer.querySelector('#vc-usb');
      if (usbBtn) usbBtn.onclick = () => handleDropFileToUsb(file.id);
      return;
    }

    if (viewId === 'app-youtube') {
      const vid = currentMediaVideo();
      const ytId = extractYoutubeEmbedId(desktopStore.media.customYoutubeUrl);
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">YouTube &amp; Media · 60fps</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">Passa automaticamente in Picture-in-Picture se cambi bolla</span>
            </div>
            <div class="docked-toolbar-group">
              <button type="button" class="btn" id="yt-to-pip">Mini player in angolo (PiP)</button>
            </div>
          </div>

          <div class="media-player-viewport">
            ${
              ytId
                ? `<iframe src="https://www.youtube-nocookie.com/embed/${escapeHtml(ytId)}?autoplay=1" style="width:100%;height:100%;border:0;" allow="autoplay; encrypted-media; picture-in-picture" allowfullscreen title="YouTube Player"></iframe>`
                : `<canvas class="media-player-canvas" id="stage-media-canvas" width="768" height="432"></canvas>
                   <div class="media-overlay-bar">
                     <button type="button" class="btn btn-primary" id="yt-play-toggle" style="padding:5px 12px;">${desktopStore.media.playing ? '❚❚ Pausa' : '▶ Riproduci'}</button>
                     <div style="flex:1;min-width:0;">
                       <div style="font-size:13px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${escapeHtml(vid.title)}</div>
                       <div style="font-size:11px;opacity:0.78;">${escapeHtml(vid.channel)} · ${escapeHtml(vid.views)}</div>
                     </div>
                     <span id="media-time-label" style="font-size:11.5px;font-family:var(--font-mono);">${fmtSec(desktopStore.media.progressSec)} / ${escapeHtml(vid.durationLabel)}</span>
                   </div>`
            }
          </div>

          <div style="display:flex;gap:6px;align-items:center;">
            <input type="text" class="cal-quick-input" id="yt-url-input" placeholder="Cerca un video o incolla un link YouTube…" />
            <button type="button" class="btn" id="yt-url-go">Guarda</button>
          </div>

          <div class="files-grid">
            ${MEDIA_CATALOG.map(
              (m) => `
              <button type="button" class="settings-card-opt ${m.id === vid.id && !ytId ? 'active' : ''}" data-pick-vid="${escapeHtml(m.id)}">
                <div class="settings-opt-title">${escapeHtml(m.title)}</div>
                <div class="settings-opt-sub">${escapeHtml(m.channel)} · ${escapeHtml(m.durationLabel)}</div>
              </button>`
            ).join('')}
          </div>
        </div>
      `;

      const playToggle = mountContainer.querySelector('#yt-play-toggle');
      if (playToggle) {
        playToggle.onclick = () => {
          desktopStore.media.playing = !desktopStore.media.playing;
          rerenderStage();
        };
      }
      mountContainer.querySelector('#yt-to-pip').onclick = () => {
        desktopStore.media.playing = true;
        desktopStore.media.pipActive = true;
        host.exitDetailToHub();
        renderPipWindow();
      };
      mountContainer.querySelectorAll('[data-pick-vid]').forEach((b) => {
        b.onclick = () => {
          desktopStore.media.activeVideoId = b.dataset.pickVid;
          desktopStore.media.customYoutubeUrl = null;
          desktopStore.media.progressSec = 0;
          desktopStore.media.playing = true;
          rerenderStage();
        };
      });
      const goYt = () => {
        const raw = mountContainer.querySelector('#yt-url-input')?.value?.trim();
        if (!raw) return;
        if (extractYoutubeEmbedId(raw)) {
          desktopStore.media.customYoutubeUrl = raw;
          desktopStore.media.customTitle = raw;
        } else {
          const found = MEDIA_CATALOG.find((m) => m.title.toLowerCase().includes(raw.toLowerCase()));
          if (found) {
            desktopStore.media.activeVideoId = found.id;
            desktopStore.media.customYoutubeUrl = null;
          } else {
            MEDIA_CATALOG[0].title = raw;
            desktopStore.media.activeVideoId = MEDIA_CATALOG[0].id;
            desktopStore.media.customYoutubeUrl = null;
          }
        }
        desktopStore.media.playing = true;
        rerenderStage();
      };
      mountContainer.querySelector('#yt-url-go').onclick = goYt;
      mountContainer.querySelector('#yt-url-input').addEventListener('keydown', (ev) => {
        if (ev.key === 'Enter') goYt();
      });
      ensureMediaLoop();
      return;
    }

    if (viewId === 'app-browser') {
      const br = desktopStore.browser;
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div style="display:flex;gap:7px;flex:1;min-width:220px;">
              <input type="text" class="cal-quick-input" id="br-url-bar" value="${escapeHtml(br.url)}" />
              <button type="button" class="btn btn-primary" id="br-go">Vai</button>
            </div>
            <div class="docked-toolbar-group">
              ${br.history
                .map(
                  (h) =>
                    `<button type="button" class="btn" data-bm="${escapeHtml(h.url)}" style="font-size:11px;padding:4px 9px;">${escapeHtml(h.title.split('—')[0].trim())}</button>`
                )
                .join('')}
            </div>
          </div>
          <div style="border-radius:14px;padding:22px;background:rgba(255,255,255,0.035);border:1px solid var(--border-subtle);min-height:290px;">
            <div class="source-tag" style="display:inline-block;margin-bottom:10px;">Superficie Web isolata · ${escapeHtml(br.url)}</div>
            <h3 style="font-size:19px;font-weight:650;margin-bottom:8px;">${escapeHtml(br.title)}</h3>
            <p style="font-size:13.5px;color:var(--text-secondary);line-height:1.6;max-width:62ch;">
              In sessione Wayland (<code>labwc</code>), questa scheda ospita la finestra WebApp / Chromium con accelerazione hardware completa, login persistente per stanza e isolamento dei cookie.
            </p>
          </div>
        </div>
      `;
      const navTo = (u) => {
        const clean = /^https?:\/\//i.test(u) ? u : `https://${u}`;
        br.url = clean;
        br.title = clean.replace(/^https?:\/\//, '');
        rerenderStage();
      };
      mountContainer.querySelector('#br-go').onclick = () =>
        navTo(mountContainer.querySelector('#br-url-bar').value);
      mountContainer.querySelectorAll('[data-bm]').forEach((b) => {
        b.onclick = () => navTo(b.dataset.bm);
      });
      return;
    }

    if (viewId === 'app-calendar') {
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="docked-toolbar">
            <div class="docked-toolbar-group">
              <span class="app-pill-badge">Calendario &amp; Agenda</span>
              <span style="font-size:12.5px;color:var(--text-secondary);">Settimana del 20 Dicembre 2026</span>
            </div>
          </div>
          <div class="sys-row-list">
            ${desktopStore.calendarEvents
              .map(
                (ev) => `
              <div class="cal-ev-item" style="--ev-col:${escapeHtml(ev.color)};flex-direction:row;align-items:center;justify-content:space-between;padding:12px 14px;">
                <div>
                  <div class="cal-ev-time" style="gap:10px;justify-content:flex-start;">
                    <strong>${escapeHtml(ev.date === '2026-12-20' ? 'Oggi' : 'Domani')} · ${escapeHtml(ev.time)}–${escapeHtml(ev.endTime)}</strong>
                    <span>${escapeHtml(ev.location)}</span>
                  </div>
                  <div class="cal-ev-title" style="font-size:14px;margin-top:3px;">${escapeHtml(ev.title)}</div>
                </div>
                ${
                  ev.canJoinCall
                    ? `<button type="button" class="btn btn-primary" data-stage-call="${escapeHtml(ev.id)}">Entra nella call</button>`
                    : ''
                }
              </div>`
              )
              .join('')}
          </div>
        </div>
      `;
      mountContainer.querySelectorAll('[data-stage-call]').forEach((b) => {
        b.onclick = () => {
          const ev = desktopStore.calendarEvents.find((x) => x.id === b.dataset.stageCall);
          startVideoCall(ev?.title || 'Videochiamata', ev?.participants || ['Davide R.']);
        };
      });
      return;
    }

    if (viewId === 'app-comms') {
      const activeTh =
        desktopStore.commsThreads.find((t) => t.id === desktopStore.activeCommsThreadId) ||
        desktopStore.commsThreads[0];
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="files-layout is-split-usb" style="grid-template-columns:230px 1fr;">
            <div class="sys-row-list">
              ${desktopStore.commsThreads
                .map(
                  (th) => `
                <button type="button" class="sys-toggle-row ${th.id === activeTh.id ? 'is-on' : ''}" data-sel-th="${escapeHtml(th.id)}">
                  <div class="sys-row-main">
                    <span class="comms-avatar" style="background:${escapeHtml(th.color)};">${escapeHtml(th.avatar)}</span>
                    <div>
                      <div class="sys-row-title">${escapeHtml(th.contact)}</div>
                      <div class="sys-row-sub">${escapeHtml(th.channel)}</div>
                    </div>
                  </div>
                </button>`
                )
                .join('')}
            </div>
            <div style="display:flex;flex-direction:column;gap:10px;">
              <div class="docked-toolbar" style="padding-bottom:8px;">
                <div>
                  <div style="font-size:15px;font-weight:600;">${escapeHtml(activeTh.contact)}</div>
                  <div style="font-size:11.5px;color:var(--text-secondary);">${escapeHtml(activeTh.channel)} · ${escapeHtml(activeTh.phone)}</div>
                </div>
                <button type="button" class="btn btn-primary" id="comms-start-call">Avvia chiamata</button>
              </div>
              <div style="display:flex;flex-direction:column;gap:8px;min-height:190px;">
                ${activeTh.messages
                  .map(
                    (m) => `
                  <div style="align-self:${m.from === 'me' ? 'flex-end' : 'flex-start'};max-width:78%;padding:9px 12px;border-radius:13px;background:${m.from === 'me' ? 'rgba(46,242,184,0.18)' : 'rgba(255,255,255,0.06)'};font-size:13px;">
                    <div>${escapeHtml(m.text)}</div>
                    <div style="font-size:10px;opacity:0.6;margin-top:3px;text-align:right;">${escapeHtml(m.time)}</div>
                  </div>`
                  )
                  .join('')}
              </div>
              <form style="display:flex;gap:7px;" id="comms-stage-form">
                <input type="text" class="cal-quick-input" id="comms-stage-input" placeholder="Scrivi un messaggio a ${escapeHtml(activeTh.contact)}…" />
                <button type="submit" class="btn btn-primary">Invia</button>
              </form>
            </div>
          </div>
        </div>
      `;
      mountContainer.querySelectorAll('[data-sel-th]').forEach((b) => {
        b.onclick = () => {
          desktopStore.activeCommsThreadId = b.dataset.selTh;
          const th = desktopStore.commsThreads.find((t) => t.id === b.dataset.selTh);
          if (th) th.unread = 0;
          updateCommsBadge();
          rerenderStage();
        };
      });
      mountContainer.querySelector('#comms-start-call').onclick = () =>
        startVideoCall(`Chiamata con ${activeTh.contact}`, [activeTh.contact]);
      mountContainer.querySelector('#comms-stage-form').onsubmit = (e) => {
        e.preventDefault();
        const inp = mountContainer.querySelector('#comms-stage-input');
        if (!inp.value.trim()) return;
        sendCommsReply(desktopStore, activeTh.id, inp.value);
        updateCommsBadge();
        rerenderStage();
      };
      return;
    }

    if (viewId === 'app-call') {
      const call = desktopStore.activeCall || { title: 'Videochiamata', participants: ['Davide R.'], muted: false, cameraOn: true };
      mountContainer.innerHTML = `
        <div class="docked-app-surface">
          <div class="media-player-viewport" style="display:flex;flex-direction:column;align-items:center;justify-content:center;gap:12px;">
            <canvas class="media-player-canvas" id="stage-media-canvas" width="768" height="432" style="position:absolute;inset:0;opacity:0.55;"></canvas>
            <div style="position:relative;z-index:2;display:flex;gap:16px;flex-wrap:wrap;justify-content:center;">
              ${call.participants
                .map(
                  (p) => `
                <div style="padding:20px 28px;border-radius:18px;background:rgba(10,16,30,0.75);border:1px solid rgba(46,242,184,0.35);text-align:center;">
                  <div class="comms-avatar" style="width:44px;height:44px;font-size:15px;background:#2ef2b8;margin:0 auto 8px;">${escapeHtml(p.slice(0, 2).toUpperCase())}</div>
                  <div style="font-size:14px;font-weight:600;color:#fff;">${escapeHtml(p)}</div>
                  <div style="font-size:11px;color:#7dfce0;">Audio HD connesso</div>
                </div>`
                )
                .join('')}
            </div>
            <div style="position:relative;z-index:2;display:flex;gap:9px;margin-top:8px;">
              <button type="button" class="btn" id="call-mute-btn">${call.muted ? 'Riattiva microfono' : 'Muta microfono'}</button>
              <button type="button" class="btn" id="call-pip-btn">Continua in angolo (PiP)</button>
              <button type="button" class="btn btn-pop" id="call-end-btn">Termina chiamata</button>
            </div>
          </div>
        </div>
      `;
      mountContainer.querySelector('#call-mute-btn').onclick = () => {
        call.muted = !call.muted;
        rerenderStage();
      };
      mountContainer.querySelector('#call-pip-btn').onclick = () => {
        desktopStore.media.pipActive = true;
        host.exitDetailToHub();
        renderPipWindow();
      };
      mountContainer.querySelector('#call-end-btn').onclick = () => {
        desktopStore.activeCall = null;
        desktopStore.media.pipActive = false;
        renderPipWindow();
        host.exitDetailToHub();
        showToast('Chiamata conclusa');
      };
      ensureMediaLoop();
    }
  }

  /* =========================================================================
   * 9. TOP-BAR & GLOBAL WIRING
   * ========================================================================= */
  const clockEl = document.getElementById('clock');
  if (clockEl) {
    clockEl.onclick = (e) => {
      e.stopPropagation();
      toggleCalendarDrawer();
    };
  }
  const commsBtn = document.getElementById('comms-top-btn');
  if (commsBtn) {
    commsBtn.onclick = (e) => {
      e.stopPropagation();
      toggleCommsPopover();
    };
  }

  document.addEventListener('click', (e) => {
    if (ctxMenuEl && !ctxMenuEl.contains(e.target)) closeContextMenu();
    if (calendarDrawerEl && !calendarDrawerEl.contains(e.target) && !clockEl?.contains(e.target)) {
      closeCalendarDrawer();
    }
    if (commsPopoverEl && !commsPopoverEl.contains(e.target) && !commsBtn?.contains(e.target)) {
      closeCommsPopover();
    }
    if (launcherPopupEl && !launcherPopupEl.contains(e.target) && !omniInputEl?.contains(e.target)) {
      hideLauncher();
    }
  });

  window.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === ',') {
      e.preventDefault();
      openSettings('appearance');
    }
  });

  renderUsbPill();
  updateCommsBadge();

  return {
    openSettings,
    closeSettings,
    closeAllDesktopOverlays: () => {
      closeContextMenu();
      closeCalendarDrawer();
      closeCommsPopover();
      hideLauncher();
    },
    openLauncherDefault: () => renderLauncher(omniInputEl?.value || '', true),
    launchAppById,
    renderDockedStage,
    renderUsbPill,
    handleDropFileToUsb,
    syncMediaPipOnViewChange,
    setFullStage,
    tryCoEditOpenCraftApp: (prompt) => {
      const view = getCurrentDetailView();
      if (!isInDetailMode() || !['app-wordcraft', 'app-pdfcraft', 'app-photocraft', 'app-vectorcraft'].includes(view)) {
        return null;
      }
      const targetApp = view.replace('app-', '');
      const file =
        desktopStore.files.find((f) => f.id === desktopStore.activeFileId && f.appId === targetApp) ||
        desktopStore.files.find((f) => f.appId === targetApp);
      if (!file) return null;
      const msg = applyCraftAiEdit(desktopStore, file.id, prompt);
      if (msg) rerenderStage();
      return msg;
    },
  };
}
