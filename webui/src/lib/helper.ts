const API_BASE = '/webui/api';

// The one credential this browser persists. A session token, never the password: the token is
// stateless on the server and expires on its own, while a password change invalidates it.
export const SESSION_KEY = 'sangkar.session';

// Fired on a 401 that a stored session could not satisfy, so the shell can drop back to the gate.
export const UNAUTHORIZED_EVENT = 'sangkar:unauthorized';

// Reaching for `localStorage` itself throws where storage is blocked (private mode, a sandboxed or
// disabled origin), so even the property access is guarded.
function defaultStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function storageOf(storage) {
  return storage ?? defaultStorage();
}

// The two fields are the whole stored value: `expires_at` is Unix seconds, the unit the server's
// token carries, so the client and the server compare the same number.
function wellFormed(token, expiresAt) {
  return typeof token === 'string' && token.length > 0
    && typeof expiresAt === 'number' && Number.isFinite(expiresAt);
}

// Null for missing, corrupt or wrongly shaped values. A value that will not parse is not a session,
// and the caller's next step (probe, then maybe lock) is the same one an absent value takes.
export function readSession(storage) {
  const target = storageOf(storage);
  if (!target) return null;
  let raw;
  try {
    raw = target.getItem(SESSION_KEY);
  } catch {
    return null;
  }
  if (typeof raw !== 'string') return null;
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== 'object') return null;
  return wellFormed(parsed.token, parsed.expires_at)
    ? { token: parsed.token, expires_at: parsed.expires_at }
    : null;
}

// `nowSeconds` is injectable so tests pin the boundary without waiting on a clock. The boundary
// belongs to the refusal: a token that expires exactly now is spent, as the server treats it.
export function sessionValid(session, nowSeconds = Math.floor(Date.now() / 1000)) {
  if (!session || typeof session !== 'object') return false;
  return wellFormed(session.token, session.expires_at) && session.expires_at > nowSeconds;
}

// Writes only the two fields, so a caller's extra properties (a password among them) never reach
// the browser's storage. `false` means storage refused, which the gate reports instead of unlocking.
export function saveSession(session, storage) {
  const target = storageOf(storage);
  if (!target) return false;
  if (!session || typeof session !== 'object' || !wellFormed(session.token, session.expires_at)) return false;
  try {
    target.setItem(SESSION_KEY, JSON.stringify({ token: session.token, expires_at: session.expires_at }));
    return true;
  } catch {
    return false;
  }
}

export function clearSession(storage) {
  const target = storageOf(storage);
  if (!target) return false;
  try {
    target.removeItem(SESSION_KEY);
    return true;
  } catch {
    return false;
  }
}

export async function api(path, { method = 'GET', body, signal, unauthenticated = false } = {}) {
  // Validate the normalized path so requests cannot escape the API prefix.
  const url = new URL(API_BASE + path, 'http://localhost');
  if (!path.startsWith('/') || !url.pathname.startsWith(`${API_BASE}/`) || url.hash) {
    throw new TypeError('Expected a path relative to /webui/api');
  }

  const headers = { Accept: 'application/json' };
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  // Only a session still worth sending is attached: an expired token would turn every read into a
  // 401 and an unlock prompt, which is what the gate is for after the probe, not before it.
  if (!unauthenticated) {
    const session = readSession();
    if (sessionValid(session)) headers.Authorization = `Bearer ${session.token}`;
  }

  const response = await fetch(url.pathname + url.search, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
    mode: 'same-origin',
    redirect: 'error',
    cache: 'no-store',
  });
  if (response.ok) return response.json();

  // A 401 on an authenticated call means the stored token no longer satisfies the server: rotated
  // password, or an expiry the client had not noticed. The session is dropped and the shell told.
  if (response.status === 401 && !unauthenticated) {
    clearSession();
    if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent(UNAUTHORIZED_EVENT));
  }

  const payload = await response.json().catch(() => {
    signal?.throwIfAborted();
    return null;
  });
  const { code, message } = payload?.error ?? {};
  throw Object.assign(new Error(typeof message === 'string' && message ? message : `HTTP ${response.status}`), {
    status: response.status,
    code,
  });
}

export function projectPath(id, suffix = '') {
  return `/projects/${encodeURIComponent(id)}${suffix}`;
}
