import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  SESSION_KEY,
  clearSession,
  readSession,
  saveSession,
  sessionValid,
} from '../src/lib/helper.ts';

// A Storage-shaped double. The helpers take it injected, so node:test never touches a real browser store.
function fakeStorage(initial = {}) {
  const items = new Map(Object.entries(initial));
  return {
    getItem: key => (items.has(key) ? items.get(key) : null),
    setItem: (key, value) => items.set(key, String(value)),
    removeItem: key => items.delete(key),
    raw: key => items.get(key),
    size: () => items.size,
  };
}

const FAR_FUTURE = 2_000_000_000;

describe('session storage', () => {
  it('round-trips the token and expiry under the sangkar.session key', () => {
    const storage = fakeStorage();
    assert.equal(SESSION_KEY, 'sangkar.session');

    // The password rides along in the caller's object on purpose: only the two fields may be stored.
    const saved = saveSession({ token: 'v1.2000000000.abc123', expires_at: FAR_FUTURE, password: 'hunter2' }, storage);

    assert.equal(saved, true);
    assert.deepEqual(readSession(storage), { token: 'v1.2000000000.abc123', expires_at: FAR_FUTURE });
    const raw = storage.raw(SESSION_KEY);
    assert.deepEqual(Object.keys(JSON.parse(raw)), ['token', 'expires_at']);
    assert.equal(raw.includes('hunter2'), false, 'the password must never reach storage');
  });

  it('compares expiry in Unix seconds and treats the boundary as spent', () => {
    const session = { token: 'v1.1000.abc', expires_at: 1_000 };

    assert.equal(sessionValid(session, 999), true);
    assert.equal(sessionValid(session, 1_000), false, 'expires_at === now is invalid');
    assert.equal(sessionValid(session, 1_001), false);

    // A millisecond comparison would place `now` three orders of magnitude past this expiry.
    assert.equal(sessionValid({ token: 'v1.x.y', expires_at: FAR_FUTURE }), true);
    assert.equal(sessionValid(null), false);
    assert.equal(sessionValid({ token: 'v1.x.y' }), false);
  });

  it('returns null for missing, corrupt or wrongly shaped values', () => {
    assert.equal(readSession(fakeStorage()), null, 'missing key');

    const corrupt = [
      '{not json',
      'null',
      '[]',
      '5',
      JSON.stringify({ token: '', expires_at: FAR_FUTURE }),
      JSON.stringify({ token: 'v1.x.y' }),
      JSON.stringify({ token: 'v1.x.y', expires_at: '2000000000' }),
      JSON.stringify({ token: 'v1.x.y', expires_at: null }),
      JSON.stringify({ token: 1, expires_at: FAR_FUTURE }),
      JSON.stringify({ expires_at: FAR_FUTURE }),
    ];
    for (const raw of corrupt) {
      assert.equal(readSession(fakeStorage({ [SESSION_KEY]: raw })), null, raw);
    }
  });

  it('survives storage that throws or refuses every operation', () => {
    const blocked = () => {
      throw new Error('storage is blocked');
    };
    const hostile = { getItem: blocked, setItem: blocked, removeItem: blocked };

    assert.equal(readSession(hostile), null);
    assert.equal(saveSession({ token: 'v1.x.y', expires_at: FAR_FUTURE }, hostile), false);
    assert.equal(clearSession(hostile), false);
    assert.equal(readSession({ getItem: () => 42 }), null, 'a non-string value is not a session');
  });

  it('refuses to store a value without a token or a numeric expiry', () => {
    const storage = fakeStorage();

    assert.equal(saveSession({ token: '', expires_at: FAR_FUTURE }, storage), false);
    assert.equal(saveSession({ token: 'v1.x.y', expires_at: 'tomorrow' }, storage), false);
    assert.equal(saveSession(null, storage), false);
    assert.equal(storage.size(), 0);
  });

  it('overwrites an existing session and removes it on clear', () => {
    const storage = fakeStorage();

    saveSession({ token: 'first', expires_at: FAR_FUTURE }, storage);
    saveSession({ token: 'second', expires_at: FAR_FUTURE + 60 }, storage);
    assert.deepEqual(readSession(storage), { token: 'second', expires_at: FAR_FUTURE + 60 });

    assert.equal(clearSession(storage), true);
    assert.equal(readSession(storage), null);
    assert.equal(storage.size(), 0);
  });
});
