/**
 * MinOS AgentShell — Lean Desktop Surfaces (`src/desktop/desktop-surfaces.js`)
 *
 * Zero fake web-UI app clones:
 * - Launching files, browsers, YouTube, media, or folders calls `minosd.app.launch` to spawn
 *   and dock the real native Wayland `xdg_toplevel` window (`wordcraft`, `pdfcraft`,
 *   `photocraft`, `vectorcraft`, `cosmic-files`, `chromium`, `mpv`), binding its context to
 *   the active Activity so Orizzonte stays agentic-native (`craft.*` MCP + bash).
 * - Desktop Right-Click Menu & Dedicated Settings Sheet (`Impostazioni MinOS`), including
 *   1-click zero-GPU "Squadrato e ordinato" (`ordered`) vs "Organico" (`organic`) mode.
 * - Clickable Clock → Calendar & Agenda + quiet grouped System Alerts (`Avvisi`).
 * - Comms Tray → 100% human-only Messages & Phone Calls (`comms.*`).
 * - USB Presence Pill → opens real `cosmic-files` on click, copies via `minosd.usb.copy` / bash
 *   on drop, and safely unmounts via `minosd.usb.eject` (`udisksctl`).
 */

import {
  addCalendarEvent,
  COSMIC_ACCENT_SWATCHES,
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
  grid: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/></svg>',
  sparkles: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/></svg>',
  organic: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="12" r="5"/><circle cx="15.5" cy="12" r="4.5"/></svg>',
  usb: '<svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><circle cx="10" cy="7" r="1"/><circle cx="4" cy="20" r="1"/><path d="M4.7 19.3 19 5"/><path d="m21 3-3 1 2 2Z"/><path d="M9.26 7.68 5 12l2 5"/><path d="m10 14 5 2 3.5-3.5"/><path d="m18 12 1-1 1 1-1 1Z"/></svg>',
  eject: '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 5 5 14 19 14 12 5"/><line x1="5" y1="19" x2="19" y2="19"/></svg>',
  window: '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/></svg>',
};

export function initDesktopSurfaces(host) {
  const {
    desktopStore,
    rpc,
    getProfile,
    studioPresets,
    applyUiAdaptation,
    updateCosmicTheme,
    resetOriginalOrganicUi,
    rollbackUi,
    canRollbackUi,
    getSnapshot,
    onAppearanceModeChanged,
    launchNativeAppInActiveActivity,
    setNativeAppSlot,
    closeNativeAppInActivity,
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
  const stageExpandBtn = document.getElementById('stage-expand-btn');

  let launcherItems = [];
  let launcherSelectedIdx = 0;
  let launcherVisible = false;

  /* =========================================================================
   * 1. POLYMORPHIC APPEARANCE MODE (`organic` vs zero-GPU `ordered` / blocky)
   * ========================================================================= */
  function setAppearanceMode(mode, { announce = true } = {}) {
    const next = mode === 'ordered' ? 'ordered' : 'organic';
    desktopStore.appearanceMode = next;
    document.documentElement.setAttribute('data-appearance', next);
    onAppearanceModeChanged?.(next);
    if (announce) {
      showToast(
        next === 'ordered'
          ? 'Vista squadrata e ordinata attiva (WebGL disattivato)'
          : 'Vista organica fluida attiva'
      );
    }
    if (desktopStore.settingsOpen) renderSettingsSheet();
  }

  /* =========================================================================
   * 2. DESKTOP RIGHT-CLICK CONTEXT MENU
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

    const isOrdered = desktopStore.appearanceMode === 'ordered';
    const usbVol = desktopStore.volumes.find((v) => v.mounted);

    ctxMenuEl.innerHTML = `
      <button type="button" class="ctx-menu-item" data-ctx="toggle-appearance">
        <span class="ctx-menu-item-left">${isOrdered ? DESKTOP_ICONS.organic : DESKTOP_ICONS.grid}<span>${
          isOrdered ? 'Passa a vista organica' : 'Passa a vista squadrata e ordinata'
        }</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="personalize">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Personalizza aspetto…</span></span>
      </button>
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="cosmic-files">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.folder}<span>Apri File (COSMIC Files)</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="browser">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.globe}<span>Apri Browser (Firefox)</span></span>
      </button>
      <button type="button" class="ctx-menu-item" data-ctx="terminal">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sparkles}<span>Apri Terminale</span></span>
      </button>
      ${
        usbVol
          ? `<button type="button" class="ctx-menu-item" data-ctx="open-usb">
              <span class="ctx-menu-item-left">${DESKTOP_ICONS.usb}<span>Apri ${escapeHtml(usbVol.label)} in File</span></span>
            </button>`
          : ''
      }
      <div class="popover-divider"></div>
      <button type="button" class="ctx-menu-item" data-ctx="settings">
        <span class="ctx-menu-item-left">${DESKTOP_ICONS.sliders}<span>Impostazioni MinOS…</span></span>
        <span class="ctx-menu-kbd">⌘,</span>
      </button>
    `;

    const x = Math.min(clientX, window.innerWidth - 264);
    const y = Math.min(clientY, window.innerHeight - 280);
    ctxMenuEl.style.left = `${Math.max(12, x)}px`;
    ctxMenuEl.style.top = `${Math.max(12, y)}px`;
    ctxMenuEl.classList.add('open');

    ctxMenuEl.querySelectorAll('[data-ctx]').forEach((btn) => {
      btn.onclick = () => {
        const act = btn.dataset.ctx;
        closeContextMenu();
        if (act === 'toggle-appearance') {
          setAppearanceMode(isOrdered ? 'organic' : 'ordered');
        } else if (act === 'personalize' || act === 'settings') {
          openSettings('appearance');
        } else if (act === 'cosmic-files') {
          launchNativeAppInActiveActivity('cosmic-files', null, 'split_detail');
        } else if (act === 'browser') {
          launchNativeAppInActiveActivity('firefox', null, 'split_detail');
        } else if (act === 'terminal') {
          launchNativeAppInActiveActivity('cosmic-term', null, 'split_detail');
        } else if (act === 'open-usb' && usbVol) {
          launchNativeAppInActiveActivity('cosmic-files', usbVol.mountPoint, 'split_detail');
        }
      };
    });
  }

  document.addEventListener('contextmenu', (e) => {
    if (
      e.target.closest(
        'input, textarea, [contenteditable="true"], .hl-terminal-lens, .board-card, .native-stage-anchor, .settings-sheet'
      )
    ) {
      return;
    }
    e.preventDefault();
    openContextMenu(e.clientX, e.clientY);
  });

  /* =========================================================================
   * 3. DEDICATED SETTINGS SHEET (`Impostazioni MinOS`)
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
    const ct = desktopStore.cosmicTheme || {};
    const isDark = ct.is_dark !== false;
    const isFrosted = ct.is_frosted !== false;
    const curAccent = (ct.accent_hex || '#63D0DF').toUpperCase();
    const curRoundness = ct.roundness || 'round';
    const curNav = prof.navigation?.lens_nav_style || 'floating-pills';
    const curVoiceHints = prof.navigation?.show_voice_hints !== false;
    const splitPct = Math.round((prof.layout?.detail_split_ratio || 0.42) * 100);
    const isOrdered = desktopStore.appearanceMode === 'ordered';
    const tab = desktopStore.settingsTab;
    const usbVol = desktopStore.volumes[0];

    let bodyHtml = '';
    if (tab === 'appearance') {
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Disposizione spazio</span><span>1 clic</span></div>
          <div class="settings-grid-2">
            <button type="button" class="settings-card-opt ${!isOrdered ? 'active' : ''}" data-set-mode="organic">
              <div class="settings-opt-title">Organica spaziale</div>
              <div class="settings-opt-sub">Cluster fluido con transizioni continue</div>
            </button>
            <button type="button" class="settings-card-opt ${isOrdered ? 'active' : ''}" data-set-mode="ordered">
              <div class="settings-opt-title">Squadrata e ordinata</div>
              <div class="settings-opt-sub">Riquadri strutturati COSMIC e 0% WebGL</div>
            </button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Modalità tema COSMIC</span><span>Sincronizzata con le app native</span></div>
          <div class="settings-grid-2">
            <button type="button" class="settings-card-opt ${isDark ? 'active' : ''}" data-set-cosmic-dark="true">
              <div class="settings-opt-title">Scuro</div>
              <div class="settings-opt-sub">Superfici COSMIC antracite (#1B1B1F)</div>
            </button>
            <button type="button" class="settings-card-opt ${!isDark ? 'active' : ''}" data-set-cosmic-dark="false">
              <div class="settings-opt-title">Chiaro</div>
              <div class="settings-opt-sub">Superfici COSMIC chiare (#F4F4F7)</div>
            </button>
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Colore di accento</span><span>Condiviso con COSMIC Files &amp; Terminale</span></div>
          <div class="cosmic-swatch-row">
            ${COSMIC_ACCENT_SWATCHES.map((sw) => {
              const hex = (isDark ? sw.darkHex : sw.lightHex).toUpperCase();
              const active = curAccent === sw.darkHex.toUpperCase() || curAccent === sw.lightHex.toUpperCase();
              return `<button type="button" class="cosmic-swatch ${active ? 'active' : ''}" data-set-accent="${hex}" title="${escapeHtml(sw.label)}" aria-label="${escapeHtml(sw.label)}" style="--sw:${hex};"></button>`;
            }).join('')}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Trasparenza, sfocatura e angoli (cosmic-comp)</span></div>
          <button type="button" class="sys-toggle-row ${isFrosted ? 'is-on' : ''}" id="settings-frosted-toggle">
            <div>
              <div class="sys-row-title">Effetto vetro smerigliato (Blur dual-Kawase)</div>
              <div class="sys-row-sub">Sfocatura pannelli e finestre COSMIC (<code>is_frosted</code>)</div>
            </div>
            <span class="sys-pill-state">${isFrosted ? 'Attivo' : 'Opaco'}</span>
          </button>
          <div class="settings-grid-3" style="margin-top:4px;">
            ${[
              ['round', 'Arrotondato', '16px'],
              ['slightly_round', 'Morbido', '8px'],
              ['square', 'Squadrato', '2px'],
            ]
              .map(
                ([rid, label, hint]) => `
              <button type="button" class="settings-card-opt ${curRoundness === rid ? 'active' : ''}" data-set-roundness="${rid}">
                <div class="settings-opt-title">${label}</div>
                <div class="settings-opt-sub">Raggio ${hint}</div>
              </button>`
              )
              .join('')}
          </div>
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Ripristino</span><span>Ctrl+Alt+R</span></div>
          <div style="display:flex;gap:8px;flex-wrap:wrap;">
            ${canRollbackUi() ? '<button type="button" class="btn" id="settings-undo-ui">Annulla ultima modifica</button>' : ''}
            <button type="button" class="btn" id="settings-reset-ui">Ripristina valori predefiniti</button>
          </div>
        </div>
      `;
    } else if (tab === 'layout') {
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Navigazione tra viste e finestre</span></div>
          <div class="settings-grid-2">
            ${[
              ['floating-pills', 'Schede compatte', 'Barra orizzontale sopra lo stage attivo'],
              ['vertical-rail', 'Elenco verticale', 'Colonna viste compatta'],
              ['keybind-tabs', 'Scorciatoie tastiera', 'Mostra ⌥1, ⌥2… su ogni scheda'],
              ['minimal-breadcrumbs', 'Essenziale', 'Solo percorso in alto senza barra schede'],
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
          <div class="settings-sec-label"><span>Proporzione colonna sinistra (${splitPct}%)</span></div>
          <input type="range" min="28" max="52" value="${splitPct}" class="sys-slider" id="settings-split-slider" />
          <label style="display:flex;align-items:center;gap:8px;font-size:12.5px;color:var(--text-secondary);margin-top:6px;cursor:pointer;">
            <input type="checkbox" id="settings-voice-hints" ${curVoiceHints ? 'checked' : ''} />
            Mostra suggerimenti rapidi “Prova a dire…” nella panoramica
          </label>
        </div>
      `;
    } else if (tab === 'harness') {
      const harnesses = desktopStore.harnesses?.length
        ? desktopStore.harnesses
        : [
            { id: 'claude-code', binary: 'claude', installed: false, is_external: true, is_default: desktopStore.defaultHarness === 'claude-code' },
            { id: 'codex', binary: 'codex', installed: false, is_external: true, is_default: desktopStore.defaultHarness === 'codex' },
            { id: 'gemini', binary: 'gemini', installed: false, is_external: true, is_default: desktopStore.defaultHarness === 'gemini' },
            { id: 'dsh', binary: 'dsh', installed: false, is_external: true, is_default: desktopStore.defaultHarness === 'dsh' },
            { id: 'opencode', binary: 'opencode', installed: false, is_external: true, is_default: desktopStore.defaultHarness === 'opencode' },
            { id: 'mock', binary: 'mock', installed: true, is_external: false, is_default: desktopStore.defaultHarness === 'mock' },
          ];
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Execution Harness (minos-harness)</span><span>Predefinito: ${escapeHtml(desktopStore.defaultHarness)}</span></div>
          <div style="font-size:12.5px;color:var(--text-secondary);line-height:1.45;">
            Seleziona il CLI agent harness usato da <code>minosd</code> per eseguire i turni nelle attività. Se il binario scelto non è installato su <code>$PATH</code>, MinOS instrada automaticamente al primo harness installato.
          </div>
          <div class="settings-grid-2">
            ${harnesses
              .map(
                (h) => `
              <button type="button" class="settings-card-opt ${h.id === desktopStore.defaultHarness ? 'active' : ''}" data-set-harness="${escapeHtml(h.id)}">
                <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                  <span class="settings-opt-title">${escapeHtml(h.id)}</span>
                  <span class="source-tag" style="${h.installed ? 'color:#7dfce0;' : 'opacity:0.65;'}">${h.installed ? 'Installato' : 'Non trovato'}</span>
                </div>
                <div class="settings-opt-sub">Binario: <code>${escapeHtml(h.binary)}</code></div>
              </button>`
              )
              .join('')}
          </div>
        </div>
      `;
    } else if (tab === 'devices') {
      const snap = getSnapshot();
      const activeItems = (snap?.bubbles || []).filter(
        (b) => !b.archived && Array.isArray(b.lease_ids) && b.lease_ids.length > 0
      );
      const mountedVols = (desktopStore.volumes || []).filter((v) => v.mounted);
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Unità USB &amp; Archiviazione esterna (udisks2)</span></div>
          ${
            mountedVols.length
              ? mountedVols
                  .map(
                    (vol) => `
              <div class="sys-device-row" style="padding:11px 13px;">
                <div class="sys-row-main">
                  <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
                  <div>
                    <div class="sys-row-title">${escapeHtml(vol.label)} (${escapeHtml(vol.fsType || 'USB')})</div>
                    <div class="sys-row-sub">${formatBytes(vol.freeBytes)} liberi · ${escapeHtml(vol.mountPoint)}</div>
                  </div>
                </div>
                <div style="display:flex;gap:6px;">
                  <button type="button" class="btn" data-usb-open="${escapeHtml(vol.mountPoint)}">Apri in File</button>
                  <button type="button" class="btn" data-usb-eject="${escapeHtml(vol.id)}">⏏ Espelli</button>
                </div>
              </div>`
                  )
                  .join('')
              : '<div style="font-size:12.5px;color:var(--text-secondary);padding:6px 2px;">Nessuna unità USB montata.</div>'
          }
        </div>

        <div class="settings-section">
          <div class="settings-sec-label"><span>Attività con permessi AI attivi (${activeItems.length})</span></div>
          <button type="button" class="btn btn-pop" id="settings-revoke-btn" style="align-self:flex-start;">Revoca tutti i lease AI</button>
        </div>
      `;
    } else {
      const appList = (desktopStore.installedApps?.length ? desktopStore.installedApps : NATIVE_APP_CATALOG.filter((a) => a.id !== 'settings')).map((app) => ({
        id: app.app_id || app.id,
        name: app.name,
        badge: app.supports_mcp ? 'Wayland · MCP' : app.badge || 'Wayland',
        summary: app.summary || '',
      }));
      bodyHtml = `
        <div class="settings-section">
          <div class="settings-sec-label"><span>Applicazioni Wayland native (${appList.length})</span></div>
          <div style="font-size:12.5px;color:var(--text-secondary);line-height:1.45;">
            MinOS avvia le applicazioni native su <code>cosmic-comp</code> condividendo tema, accento e sfocatura COSMIC.
          </div>
          <div class="settings-grid-2">
            ${appList
              .map(
                (app) => `
              <button type="button" class="settings-card-opt" data-launch-native="${escapeHtml(app.id)}">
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
      harness: 'AI Harness',
      devices: 'Dispositivi e USB',
      apps: 'Applicazioni Native',
    };

    settingsBackdropEl.innerHTML = `
      <div class="settings-sheet glass" role="dialog" aria-label="Impostazioni MinOS">
        <aside class="settings-sidebar">
          <div class="settings-brand">Impostazioni MinOS</div>
          <button type="button" class="settings-nav-btn ${tab === 'appearance' ? 'active' : ''}" data-stab="appearance">${DESKTOP_ICONS.sliders}<span>Aspetto e Stile</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'layout' ? 'active' : ''}" data-stab="layout">${DESKTOP_ICONS.grid}<span>Disposizione</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'harness' ? 'active' : ''}" data-stab="harness">${DESKTOP_ICONS.sparkles}<span>AI Harness</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'devices' ? 'active' : ''}" data-stab="devices">${DESKTOP_ICONS.usb}<span>Dispositivi &amp; USB</span></button>
          <button type="button" class="settings-nav-btn ${tab === 'apps' ? 'active' : ''}" data-stab="apps">${DESKTOP_ICONS.window}<span>Applicazioni</span></button>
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
    settingsBackdropEl.querySelectorAll('[data-set-mode]').forEach((b) => {
      b.onclick = () => setAppearanceMode(b.dataset.setMode);
    });
    settingsBackdropEl.querySelectorAll('[data-set-cosmic-dark]').forEach((b) => {
      b.onclick = () => {
        const nextDark = b.dataset.setCosmicDark === 'true';
        updateCosmicTheme({ is_dark: nextDark }, nextDark ? 'Tema COSMIC Scuro' : 'Tema COSMIC Chiaro').then(
          renderSettingsSheet
        );
      };
    });
    settingsBackdropEl.querySelectorAll('[data-set-accent]').forEach((b) => {
      b.onclick = () => {
        updateCosmicTheme({ accent_hex: b.dataset.setAccent }, `Accento COSMIC ${b.dataset.setAccent}`).then(
          renderSettingsSheet
        );
      };
    });
    const frostedBtn = settingsBackdropEl.querySelector('#settings-frosted-toggle');
    if (frostedBtn) {
      frostedBtn.onclick = () => {
        const nextFrosted = !(desktopStore.cosmicTheme?.is_frosted !== false);
        updateCosmicTheme(
          { is_frosted: nextFrosted },
          nextFrosted ? 'Sfocatura COSMIC attiva' : 'Superfici COSMIC opache'
        ).then(renderSettingsSheet);
      };
    }
    settingsBackdropEl.querySelectorAll('[data-set-roundness]').forEach((b) => {
      b.onclick = () => {
        updateCosmicTheme({ roundness: b.dataset.setRoundness }, `Angoli ${b.dataset.setRoundness}`).then(
          renderSettingsSheet
        );
      };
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
    if (resetBtn) {
      resetBtn.onclick = () => {
        setAppearanceMode('organic', { announce: false });
        resetOriginalOrganicUi().then(renderSettingsSheet);
      };
    }
    settingsBackdropEl.querySelectorAll('[data-set-harness]').forEach((b) => {
      b.onclick = () => {
        const harness = b.dataset.setHarness;
        rpc
          .call('minosd.harness.switch', { harness })
          .then(() => {
            desktopStore.defaultHarness = harness;
            showToast(`Harness predefinito: ${harness}`);
            renderSettingsSheet();
          })
          .catch((err) => showToast(`Errore cambio harness: ${err?.message || err}`));
      };
    });
    settingsBackdropEl.querySelectorAll('[data-usb-open]').forEach((b) => {
      b.onclick = () => {
        closeSettings();
        launchNativeAppInActiveActivity('cosmic-files', b.dataset.usbOpen, 'split_detail');
      };
    });
    settingsBackdropEl.querySelectorAll('[data-usb-eject]').forEach((b) => {
      b.onclick = () => {
        const vid = b.dataset.usbEject;
        rpc.call('minosd.usb.eject', { volume_id: vid }).catch(() => {});
        ejectUsbVolumeLocal(desktopStore, vid);
        showToast('Unità rimossa in sicurezza');
        renderUsbPill();
        renderSettingsSheet();
      };
    });
    const revBtn = settingsBackdropEl.querySelector('#settings-revoke-btn');
    if (revBtn) {
      revBtn.onclick = () => {
        rpc
          .call('minosd.lease.panic_revoke', {})
          .then(() => showToast('Tutti i lease AI sono stati revocati'))
          .catch((err) => showToast(`Revoca fallita: ${err?.message || err}`));
      };
    }

    settingsBackdropEl.querySelectorAll('[data-launch-native]').forEach((b) => {
      b.onclick = () => {
        closeSettings();
        launchNativeAppInActiveActivity(b.dataset.launchNative, null, 'split_detail');
      };
    });
  }

  settingsBackdropEl?.addEventListener('click', (e) => {
    if (e.target === settingsBackdropEl) closeSettings();
  });

  /* =========================================================================
   * 4. CLOCK DRAWER → CALENDAR + QUIET SYSTEM ALERTS (`Avvisi`)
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
    const now = new Date();
    const year = now.getFullYear();
    const month = now.getMonth();
    const todayNum = now.getDate();
    const monthNames = [
      'Gennaio', 'Febbraio', 'Marzo', 'Aprile', 'Maggio', 'Giugno',
      'Luglio', 'Agosto', 'Settembre', 'Ottobre', 'Novembre', 'Dicembre',
    ];
    const todayIso = `${year}-${String(month + 1).padStart(2, '0')}-${String(todayNum).padStart(2, '0')}`;
    const selDate = desktopStore.selectedCalendarDate || todayIso;
    const selDayNum = Number(selDate.split('-')[2]) || todayNum;
    const monthPrefix = `${year}-${String(month + 1).padStart(2, '0')}-`;
    const evDays = new Set(
      desktopStore.calendarEvents
        .filter((e) => e.date.startsWith(monthPrefix))
        .map((e) => Number(e.date.split('-')[2]))
    );
    const dayEvents = desktopStore.calendarEvents.filter((e) => e.date === selDate);
    const unreadAlerts = totalUnreadSystemAlerts(desktopStore);
    const alerts = desktopStore.systemAlerts || [];

    const dows = ['L', 'M', 'M', 'G', 'V', 'S', 'D'];
    const firstDow = (new Date(year, month, 1).getDay() + 6) % 7; // Monday = 0
    const daysInMonth = new Date(year, month + 1, 0).getDate();
    const cells = Array.from({ length: firstDow }, () => '<span></span>');
    for (let d = 1; d <= daysInMonth; d++) {
      const iso = `${monthPrefix}${String(d).padStart(2, '0')}`;
      const cls = [
        'cal-day',
        d === todayNum ? 'is-today' : '',
        iso === selDate ? 'is-selected' : '',
        evDays.has(d) ? 'has-ev' : '',
      ]
        .filter(Boolean)
        .join(' ');
      cells.push(`<button type="button" class="${cls}" data-cal-date="${iso}">${d}</button>`);
    }

    calendarDrawerEl.innerHTML = `
      <div class="sys-pop-label">
        <span>${monthNames[month]} ${year}</span>
        <span>${selDate === todayIso ? `Oggi · ${todayNum} ${monthNames[month]}` : `${selDayNum} ${monthNames[month]}`}</span>
      </div>
      <div class="cal-mini-grid">
        ${dows.map((w) => `<span class="cal-dow">${w}</span>`).join('')}
        ${cells.join('')}
      </div>

      <div class="sys-pop-label" style="margin-top:2px;">
        <span>Agenda (${dayEvents.length})</span>
      </div>
      <div class="sys-row-list">
        ${
          dayEvents.length
            ? dayEvents
                .map(
                  (ev) => `
                <div class="cal-ev-item">
                  <div class="cal-ev-time">
                    <span>${escapeHtml(ev.time)} – ${escapeHtml(ev.endTime)}</span>
                    <span>${escapeHtml(ev.location)}</span>
                  </div>
                  <div class="cal-ev-title">${escapeHtml(ev.title)}</div>
                  ${
                    ev.canJoinCall
                      ? `<button type="button" class="btn btn-primary" data-join-call="${escapeHtml(ev.id)}" style="align-self:flex-start;padding:4px 10px;font-size:11.5px;margin-top:2px;">Partecipa</button>`
                      : ''
                  }
                </div>`
                )
                .join('')
            : '<div style="font-size:12px;color:var(--text-secondary);padding:4px 2px;">Nessun impegno in programma.</div>'
        }
      </div>
      <form class="cal-quick-form" id="cal-quick-form">
        <input type="text" class="cal-quick-input" id="cal-quick-input" placeholder="Aggiungi impegno (es. 16:30 Call Marta)…" />
        <button type="button" class="btn" id="cal-quick-submit">+</button>
      </form>

      <div class="popover-divider"></div>
      <div class="sys-pop-label">
        <span>Avvisi di sistema ${unreadAlerts ? `(${unreadAlerts})` : ''}</span>
        ${
          alerts.length
            ? '<button type="button" class="btn" id="cal-clear-alerts" style="padding:2px 8px;font-size:10.5px;">Segna letti</button>'
            : ''
        }
      </div>
      <div class="sys-row-list">
        ${
          alerts.length
            ? alerts
                .map(
                  (a) => `
                <div class="sys-device-row" style="opacity:${a.read ? '0.62' : '1'};">
                  <div>
                    <div class="sys-row-title">${escapeHtml(a.title)}</div>
                    <div class="sys-row-sub">${escapeHtml(a.source)} · ${escapeHtml(a.time)} — ${escapeHtml(a.body)}</div>
                  </div>
                </div>`
                )
                .join('')
            : '<div style="font-size:11.5px;color:var(--text-muted);">Nessun avviso di sistema.</div>'
        }
      </div>
    `;

    calendarDrawerEl.querySelectorAll('[data-cal-date]').forEach((b) => {
      b.onclick = (ev) => {
        ev.stopPropagation();
        desktopStore.selectedCalendarDate = b.dataset.calDate;
        renderCalendarDrawer();
      };
    });
    calendarDrawerEl.querySelectorAll('[data-join-call]').forEach((b) => {
      b.onclick = () => {
        const ev = desktopStore.calendarEvents.find((x) => x.id === b.dataset.joinCall);
        closeCalendarDrawer();
        if (ev?.url) launchNativeAppInActiveActivity('firefox', ev.url, 'split_detail');
      };
    });
    const clearAlertsBtn = calendarDrawerEl.querySelector('#cal-clear-alerts');
    if (clearAlertsBtn) {
      clearAlertsBtn.onclick = (ev) => {
        ev.stopPropagation();
        markAllSystemAlertsRead(desktopStore);
        renderCalendarDrawer();
      };
    }
    const addEvNow = () => {
      const inp = calendarDrawerEl.querySelector('#cal-quick-input');
      const raw = inp?.value?.trim();
      if (!raw) return;
      const m = raw.match(/^(\d{1,2}:\d{2})\s+(.+)$/);
      const time = m ? m[1].padStart(5, '0') : '16:30';
      const title = m ? m[2] : raw;
      addCalendarEvent(desktopStore, { title, time, endTime: '17:00' });
      renderCalendarDrawer();
      showToast(`Aggiunto in agenda: ${title}`);
    };
    calendarDrawerEl.querySelector('#cal-quick-submit').onclick = addEvNow;
    calendarDrawerEl.querySelector('#cal-quick-form').onsubmit = (e) => {
      e.preventDefault();
      addEvNow();
    };
  }

  /* =========================================================================
   * 5. COMMS POPOVER — STRICTLY HUMAN COMMUNICATIONS (`comms.*`)
   * ========================================================================= */
  function updateCommsBadge() {
    const pip = document.getElementById('comms-unread-pip');
    if (pip) pip.hidden = totalUnreadHumanComms(desktopStore) === 0;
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
        <span>Messaggi e chiamate</span>
        <span>${desktopStore.commsThreads.length ? `${desktopStore.commsThreads.length} chat` : 'Nessun canale attivo'}</span>
      </div>
      ${
        missed.length
          ? `<div class="sys-device-row" style="border-color:rgba(251,113,133,0.35);background:rgba(244,63,94,0.09);">
              <div>
                <div class="sys-row-title" style="color:#fda4af;">Chiamata persa · ${escapeHtml(missed[0].contact)}</div>
                <div class="sys-row-sub">${escapeHtml(missed[0].time)} · ${escapeHtml(missed[0].via)}</div>
              </div>
              <button type="button" class="btn btn-primary" data-call-back="${escapeHtml(missed[0].contact)}" style="padding:4px 10px;font-size:11.5px;">Richiama</button>
            </div>`
          : ''
      }
      <div class="sys-row-list">
        ${
          desktopStore.commsThreads.length
            ? desktopStore.commsThreads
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
                <button type="button" class="btn" data-open-chat-app="${escapeHtml(th.id)}" style="padding:3px 8px;font-size:11px;">Apri app</button>
              </div>
              <div style="font-size:12px;color:var(--text-secondary);line-height:1.38;">${escapeHtml(last?.text || '')}</div>
              <div class="comms-reply-row">
                <input type="text" class="cal-quick-input" data-reply-input="${escapeHtml(th.id)}" placeholder="Risposta rapida a ${escapeHtml(th.contact)}…" />
                <button type="button" class="btn btn-primary" data-reply-send="${escapeHtml(th.id)}" style="padding:5px 10px;font-size:11.5px;">Invia</button>
              </div>
            </div>`;
                })
                .join('')
            : '<div style="font-size:12px;color:var(--text-secondary);padding:6px 2px;">Nessun messaggio recente. Collega un telefono tramite UXP per ricevere chat e chiamate.</div>'
        }
      </div>
    `;

    commsPopoverEl.querySelectorAll('[data-call-back]').forEach((b) => {
      b.onclick = () => {
        desktopStore.callLogs.forEach((c) => {
          if (c.kind === 'missed') c.kind = 'incoming';
        });
        updateCommsBadge();
        closeCommsPopover();
        showToast(`Chiamata avviata verso ${b.dataset.callBack} tramite Telefono`);
      };
    });
    commsPopoverEl.querySelectorAll('[data-open-chat-app]').forEach((b) => {
      b.onclick = () => {
        const th = desktopStore.commsThreads.find((t) => t.id === b.dataset.openChatApp);
        if (th) th.unread = 0;
        updateCommsBadge();
        closeCommsPopover();
        launchNativeAppInActiveActivity('firefox', th?.appUrl || 'https://web.whatsapp.com', 'split_detail');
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
        showToast(`Inviato a ${th?.contact || 'contatto'}`);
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
   * 6. USB PRESENCE PILL → OPENS REAL `cosmic-files` OR ATOMIC COPY / EJECT
   * ========================================================================= */
  function handleUsbCopy(filePathOrName) {
    const vol = desktopStore.volumes.find((v) => v.mounted);
    if (!vol) {
      showToast('Nessuna chiavetta USB collegata');
      return;
    }
    rpc
      .call('minosd.usb.copy', { source_path: filePathOrName, volume_id: vol.id })
      .catch(() => {});
    const res = stageCopyToUsbVolume(desktopStore, filePathOrName);
    if (!res.ok) {
      showToast(res.error);
      return;
    }
    renderUsbPill();
    showToast(`${res.fileName} copiato su ${res.volume.label}`, res.undo ? () => { res.undo(); renderUsbPill(); } : null);
  }

  function renderUsbPill() {
    if (!usbPillEl) return;
    const vol = desktopStore.volumes.find((v) => v.mounted);
    if (!vol) {
      usbPillEl.hidden = true;
      return;
    }
    usbPillEl.hidden = false;
    usbPillEl.innerHTML = `
      <span class="usb-icon-box">${DESKTOP_ICONS.usb}</span>
      <div>
        <div class="usb-meta-title">${escapeHtml(vol.label)}</div>
        <div class="usb-meta-sub">${formatBytes(vol.freeBytes)} liberi · ${vol.fileNames.length} file</div>
      </div>
      <button type="button" class="usb-eject-btn" id="usb-pill-eject" title="Espelli in sicurezza (udisksctl)">${DESKTOP_ICONS.eject}</button>
    `;

    usbPillEl.onclick = (e) => {
      if (e.target.closest('#usb-pill-eject')) return;
      launchNativeAppInActiveActivity('cosmic-files', vol.mountPoint, 'split_detail');
    };
    const ej = usbPillEl.querySelector('#usb-pill-eject');
    if (ej) {
      ej.onclick = (e) => {
        e.stopPropagation();
        rpc.call('minosd.usb.eject', { volume_id: vol.id }).catch(() => {});
        ejectUsbVolumeLocal(desktopStore, vol.id);
        renderUsbPill();
        showToast(`${vol.label} rimossa in sicurezza`, () => {
          mountUsbVolumeLocal(desktopStore, vol.id);
          renderUsbPill();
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
      const fpath = e.dataTransfer?.getData('text/minos-file-path') || e.dataTransfer?.getData('text/plain');
      if (fpath) handleUsbCopy(fpath);
    });
  }

  /* =========================================================================
   * 7. UNIFIED ORIZZONTE LAUNCHER (`minos-launcher`)
   * ========================================================================= */
  function executeLauncherSelection(item) {
    if (!item) return false;
    hideLauncher();
    if (omniInputEl) {
      omniInputEl.value = '';
      omniInputEl.dispatchEvent(new Event('input'));
    }
    if (item.type === 'settings') {
      openSettings('appearance');
      return true;
    }
    if (item.type === 'native-app') {
      launchNativeAppInActiveActivity(item.appId, item.target, item.stageSlot || 'split_detail');
      return true;
    }
    return false;
  }

  function renderLauncher(rawQuery, forceOpen = false) {
    if (!launcherPopupEl) return;
    const q = String(rawQuery || '').trim();
    if (!q && !forceOpen) {
      hideLauncher();
      return;
    }
    launcherItems = searchLauncherItems(q, desktopStore);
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
   * 8. REAL WAYLAND `xdg_toplevel` STAGE DOCK ANCHOR (ZERO FAKE APP CLONES!)
   * ========================================================================= */
  function setFullStage(enabled) {
    desktopStore.fullStage = Boolean(enabled);
    document.body.classList.toggle('mode-full-stage', desktopStore.fullStage);
    if (stageExpandBtn) {
      stageExpandBtn.textContent = desktopStore.fullStage ? 'Affianca' : 'Espandi';
    }
  }

  if (stageExpandBtn) {
    stageExpandBtn.onclick = () => setFullStage(!desktopStore.fullStage);
  }

  function renderNativeAppStageAnchor(appSession, activity, mountContainer) {
    const cmdPreview = [appSession.exec_program, ...(appSession.exec_args || [])].join(' ');

    mountContainer.innerHTML = `
      <div class="native-stage-anchor">
        <div class="docked-toolbar">
          <div class="cosmic-segmented" role="group" aria-label="Posizione finestra">
            <button type="button" class="cosmic-seg-btn ${appSession.stage_slot === 'split_detail' ? 'active' : ''}" data-wslot="split_detail">Affiancata</button>
            <button type="button" class="cosmic-seg-btn ${appSession.stage_slot === 'full_stage' ? 'active' : ''}" data-wslot="full_stage">Schermo intero</button>
            <button type="button" class="cosmic-seg-btn ${appSession.stage_slot === 'corner_pip' ? 'active' : ''}" data-wslot="corner_pip">PiP</button>
          </div>
          <button type="button" class="btn btn-pop" id="native-close-win">Chiudi finestra</button>
        </div>

        <div class="native-window-viewport">
          <div class="native-win-status">
            ${
              appSession.spawn_mode === 'wayland_spawned'
                ? `Finestra Wayland attiva su cosmic-comp · PID ${escapeHtml(appSession.pid)}`
                : String(appSession.spawn_mode || '').startsWith('spawn_failed:')
                  ? `Errore avvio applicazione: ${escapeHtml(appSession.spawn_mode.slice('spawn_failed:'.length).trim())}`
                  : `Area finestra Wayland gestita da cosmic-comp`
            }
          </div>
          <div class="native-win-cmd"><code>${escapeHtml(cmdPreview)}</code></div>
          <div class="native-win-meta">
            <span>Contesto condiviso: <code>${escapeHtml(appSession.target || appSession.workspace_dir)}</code></span>
            <span>·</span>
            <span>${appSession.supports_mcp ? 'Ponte MCP attivo' : 'Accesso POSIX attivo'}</span>
          </div>
        </div>
      </div>
    `;

    mountContainer.querySelectorAll('[data-wslot]').forEach((b) => {
      b.onclick = () => {
        const nextSlot = b.dataset.wslot;
        setFullStage(nextSlot === 'full_stage');
        setNativeAppSlot(activity, appSession.session_id, nextSlot);
      };
    });
    mountContainer.querySelector('#native-close-win').onclick = () => {
      setFullStage(false);
      closeNativeAppInActivity(activity, appSession.session_id);
    };
  }

  /* =========================================================================
   * 9. GLOBAL WIRING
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
    setAppearanceMode,
    getAppearanceMode: () => desktopStore.appearanceMode,
    closeAllDesktopOverlays: () => {
      closeContextMenu();
      closeCalendarDrawer();
      closeCommsPopover();
      hideLauncher();
    },
    openLauncherDefault: () => renderLauncher(omniInputEl?.value || '', true),
    renderNativeAppStageAnchor,
    renderUsbPill,
    handleUsbCopy,
    setFullStage,
  };
}
