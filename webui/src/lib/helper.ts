const API_BASE = '/webui/api';

export async function api(path, { method = 'GET', body, signal } = {}) {
  // Validate the normalized path so requests cannot escape the API prefix.
  const url = new URL(API_BASE + path, 'http://localhost');
  if (!path.startsWith('/') || !url.pathname.startsWith(`${API_BASE}/`) || url.hash) {
    throw new TypeError('Expected a path relative to /webui/api');
  }

  const headers = { Accept: 'application/json' };
  if (body !== undefined) headers['Content-Type'] = 'application/json';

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
