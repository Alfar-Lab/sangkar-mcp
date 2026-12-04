import { useEffect, useRef, useState } from 'preact/hooks';
import { api, saveSession } from '../lib/helper.ts';

// The only control the locked shell renders: `main.jsx` mounts nothing else in that state, so there is
// no background to focus-trap and no close affordance to offer. A password here is the whole gate.
export default function PasswordGate({ onUnlocked }) {
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const input = useRef(null);

  useEffect(() => {
    input.current?.focus();
  }, []);

  async function submit(event) {
    event.preventDefault();
    if (busy || !password) return;
    setBusy(true);
    setError(null);
    try {
      // `unauthenticated` keeps a wrong password's 401 from clearing a session or asking the shell to
      // lock again; this route is the one that never expects a token.
      const answer = await api('/session', { method: 'POST', body: { password }, unauthenticated: true });
      // The daemon was restarted without a password while this page was open: nothing to unlock.
      if (answer?.required === false) {
        onUnlocked();
        return;
      }
      if (typeof answer?.token !== 'string' || typeof answer?.expires_at !== 'number') {
        setError('The server sent an answer this page cannot use.');
        setBusy(false);
        return;
      }
      // A browser that refuses storage cannot hold the token, so unlocking would only produce a locked
      // dashboard on the next request. Stay here and say why.
      if (!saveSession({ token: answer.token, expires_at: answer.expires_at })) {
        setError('Could not save the session in this browser.');
        setBusy(false);
        return;
      }
      onUnlocked();
    } catch (failure) {
      // The typed value stays so a mistyped password is corrected, not retyped.
      setError(failure?.message || 'Could not unlock the dashboard.');
      setBusy(false);
    }
  }

  return (
    <main class="grid min-h-dvh place-items-center px-4 py-10">
      <section
        role="dialog"
        aria-modal="true"
        aria-labelledby="password-gate-title"
        class="dashboard-surface w-full max-w-sm p-6"
      >
        <h1 id="password-gate-title" class="text-base font-semibold">Password required</h1>
        <p class="mt-2 text-xs text-muted">
          This dashboard is protected by <code class="font-mono">SANGKAR_PASSWORD</code>. The session is kept in this
          browser and expires after seven days.
        </p>
        <form class="mt-4 grid gap-2" onSubmit={submit}>
          <label for="password-gate-password" class="text-xs font-medium">Password</label>
          <input
            ref={input}
            id="password-gate-password"
            type="password"
            autocomplete="current-password"
            autocapitalize="none"
            autocorrect="off"
            spellcheck={false}
            required
            aria-invalid={error ? 'true' : undefined}
            class="dashboard-control h-11 w-full px-2 text-base"
            value={password}
            onInput={event => setPassword(event.currentTarget.value)}
          />
          <button
            type="submit"
            class="dashboard-control mt-1 inline-flex h-11 w-full items-center justify-center px-3 enabled:hover:bg-hover"
            disabled={busy || !password}
          >
            Unlock
          </button>
        </form>
        {error && <p role="alert" class="mt-3 text-xs text-danger">{error}</p>}
      </section>
    </main>
  );
}
