/**
 * Trusted-UI credential for `minosd`.
 *
 * The session supervisor opens the shell with a single-use `#bootstrap=<code>` fragment,
 * which is exchanged once at `POST /api/session` for a session token. The token lives in
 * `sessionStorage`: scoped to this exact origin (port included) and never sent ambiently,
 * unlike a cookie, which other loopback ports would receive.
 */

const STORAGE_KEY = 'minos.ui.token';
let memoryToken = null;

function storage() {
  try {
    return globalThis.window?.sessionStorage || null;
  } catch {
    return null;
  }
}

export function loadUiToken() {
  return memoryToken || storage()?.getItem(STORAGE_KEY) || null;
}

export function uiAuthHeaders() {
  const token = loadUiToken();
  return token ? { Authorization: `Bearer ${token}` } : {};
}

/** Redeem a `#bootstrap=` code if present, removing it from the address bar and history. */
export async function establishUiSession({
  locationObj,
  fetchImpl,
  httpBaseUrl,
  historyObj = globalThis.window?.history,
}) {
  const match = /^#bootstrap=([0-9a-f]{64})$/.exec(locationObj?.hash || '');
  if (!match || !fetchImpl) return loadUiToken();
  historyObj?.replaceState?.(null, '', `${locationObj.pathname || '/'}${locationObj.search || ''}`);
  try {
    const resp = await fetchImpl(`${httpBaseUrl}/api/session`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: match[1] }),
    });
    if (resp.ok) {
      const { token } = await resp.json();
      if (typeof token === 'string' && token) {
        memoryToken = token;
        storage()?.setItem(STORAGE_KEY, token);
      }
    }
  } catch {
    // Stays unauthenticated; the daemon refuses everything privileged.
  }
  return loadUiToken();
}
