import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../../lib/helper.ts';
import Snapshot from './components/Snapshot.jsx';
import {
  TELEMETRY_WINDOWS,
  clock,
  comparisonWindow,
  createTelemetryPoll,
  statusMessage,
  windowStartDate,
} from './helper.ts';

const IDLE = { status: 'idle', snapshot: null, snapshotAt: null, error: null, failedAt: null, nextRefreshAt: null };

// The two statuses that mean the page is refreshing on its own schedule.
const LIVE_STATUSES = new Set(['ready', 'stale']);

export default function Telemetry({ project }) {
  const [windowId, setWindowId] = useState('7d');
  const [poll, setPoll] = useState({ key: null, state: IDLE });
  const [comparison, setComparison] = useState({ key: null, total: null });
  const [now, setNow] = useState(() => Date.now());
  const key = `${project.id}\u0000${windowId}`;

  useEffect(() => {
    const telemetry = createTelemetryPoll({
      fetchSnapshot: signal => api(projectPath(project.id, `/telemetry?since=${windowId}`), { signal }),
      onChange: state => setPoll({ key, state }),
    });
    telemetry.start();
    return () => telemetry.stop();
  }, [project.id, windowId]);

  // One clock for the page, so every consumer below agrees on the second.
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);

  // The comparison asks for the doubled window, so the composer subtracts this window's total to get the
  // previous period. It is a separate request: a failure leaves the delta unknown instead of delaying the page.
  useEffect(() => {
    const since = comparisonWindow(windowId);
    if (!since) {
      setComparison({ key, total: null });
      return undefined;
    }
    const controller = new AbortController();
    api(projectPath(project.id, `/telemetry?since=${since}`), { signal: controller.signal })
      .then(answer => {
        if (controller.signal.aborted) return;
        const records = answer?.report?.totals?.execution_records;
        setComparison({ key, total: typeof records === 'number' && Number.isFinite(records) ? records : null });
      })
      .catch(() => {
        if (!controller.signal.aborted) setComparison({ key, total: null });
      });
    return () => controller.abort();
  }, [project.id, windowId]);

  // A window or project change shows loading until the new poll's first result arrives.
  const state = poll.key === key ? poll.state : { ...IDLE, status: 'loading' };
  const comparisonTotal = comparison.key === key ? comparison.total : null;
  const live = LIVE_STATUSES.has(state.status);
  const fresh = live && Boolean(state.snapshot);
  const nextRefreshAt = typeof state.nextRefreshAt === 'number' ? state.nextRefreshAt : null;
  const refreshIn = nextRefreshAt === null ? null : Math.max(0, Math.ceil((nextRefreshAt - now) / 1000));
  const initial = project.name.trim().charAt(0).toUpperCase() || '?';
  // The ready case's clock is the header's, so its status-message sentence would print it twice.
  const message = state.status === 'ready' ? null : statusMessage(state, windowId);

  return (
    <div class="mx-auto w-full max-w-[100rem] px-4 sm:px-6 grid min-w-0 gap-6">
      <header class="flex min-w-0 flex-wrap items-start justify-between gap-x-6 gap-y-3">
        <div class="flex min-w-0 items-start gap-3">
          <span
            aria-hidden="true"
            class="grid size-10 shrink-0 place-items-center rounded-md border border-accent-border bg-accent-soft text-base font-semibold text-accent"
          >
            {initial}
          </span>
          <div class="min-w-0">
            <div class="flex flex-wrap items-center gap-2">
              <h1 class="text-xl font-semibold text-foreground">Telemetry</h1>
              {live && (
                <span class="rounded border border-accent-border bg-accent-soft px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-accent uppercase">
                  Live
                </span>
              )}
            </div>
            <p class="text-xs text-muted">Window (local calendar days) · Sangkar-MCP Execution &amp; Latency Observability</p>
          </div>
        </div>

        <div class="flex min-w-0 flex-wrap items-start gap-3">
          <div role="group" aria-label="Window" class="flex flex-wrap gap-2">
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
          {fresh && (
            <div class="flex flex-col items-start text-xs text-muted sm:items-end">
              <span class="font-mono text-foreground">Updated {clock(state.snapshotAt)}</span>
              {refreshIn !== null && <span>Refreshes in {refreshIn}s</span>}
            </div>
          )}
        </div>
      </header>

      <p role="status" class="text-sm text-muted empty:hidden">{message}</p>

      {state.snapshot
        ? <Snapshot snapshot={state.snapshot} comparison={comparisonTotal} now={now} />
        : state.status === 'loading' || state.status === 'idle'
          ? <p class="text-sm text-subtle">Loading telemetry…</p>
          : null}
    </div>
  );
}
