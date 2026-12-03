import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../../lib/helper.ts';
import Snapshot from './components/Snapshot.jsx';
import { TELEMETRY_WINDOWS, createTelemetryPoll, statusMessage, windowStartDate } from './helper.ts';

const IDLE = { status: 'idle', snapshot: null, snapshotAt: null, error: null, failedAt: null };

export default function Telemetry({ project }) {
  const [windowId, setWindowId] = useState('7d');
  const [poll, setPoll] = useState({ key: null, state: IDLE });
  const key = `${project.id}\u0000${windowId}`;

  useEffect(() => {
    const telemetry = createTelemetryPoll({
      fetchSnapshot: signal => api(projectPath(project.id, `/telemetry?since=${windowId}`), { signal }),
      onChange: state => setPoll({ key, state }),
    });
    telemetry.start();
    return () => telemetry.stop();
  }, [project.id, windowId]);

  // A window or project change shows loading until the new poll's first result arrives.
  const state = poll.key === key ? poll.state : { ...IDLE, status: 'loading' };
  const now = Date.now();

  return (
    <div class="grid min-w-0 gap-6">
      <h1 class="text-xl font-semibold text-foreground">Telemetry</h1>

      <fieldset class="grid gap-2">
        <legend class="text-sm font-semibold text-foreground">Window (UTC calendar days)</legend>
        <div class="flex flex-wrap gap-2">
          {TELEMETRY_WINDOWS.map(({ id, days, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={id === windowId}
              class="dashboard-control inline-flex flex-col items-start justify-center px-3 py-1 text-left hover:bg-hover aria-pressed:border-accent-border aria-pressed:bg-accent-soft aria-pressed:text-accent"
              onClick={() => setWindowId(id)}
            >
              <span class="font-semibold">{label}</span>
              <span class="font-mono text-xs text-subtle">since {windowStartDate(days, now)}</span>
            </button>
          ))}
        </div>
      </fieldset>

      <p role="status" class="text-sm text-muted">{statusMessage(state, windowId)}</p>

      {state.snapshot
        ? <Snapshot snapshot={state.snapshot} />
        : state.status === 'loading' || state.status === 'idle'
          ? <p class="text-sm text-subtle">Loading telemetry…</p>
          : null}
    </div>
  );
}
