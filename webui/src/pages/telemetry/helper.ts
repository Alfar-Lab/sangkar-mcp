// Polls one project's telemetry snapshot. A single request is in flight at a time, and the next one is
// scheduled only after the previous one settles, so a slow server slows the poll instead of stacking
// requests. Timers are injected so tests can drive the schedule without waiting.

export const POLL_INTERVAL_MS = 5000;

// Presets match the server's `Nd` window. The server floors `now - N days` to UTC midnight, so a window
// is a calendar range starting on `windowStartDate(days, now)` and including today; it is not rolling.
// The page shows that start date next to each preset.
export const TELEMETRY_WINDOWS = [
  { id: '1d', days: 1, label: '1 day' },
  { id: '7d', days: 7, label: '7 days' },
  { id: '30d', days: 30, label: '30 days' },
];

export function windowStartDate(days, now) {
  return new Date(now - days * 86_400_000).toISOString().slice(0, 10);
}

// Page-only formatters. Missing or non-finite values render as an em dash.
export const number = value => (typeof value === 'number' && Number.isFinite(value)
  ? value.toLocaleString('en-US', { maximumFractionDigits: 2 })
  : '—');

export const percent = value => (typeof value === 'number' && Number.isFinite(value)
  ? `${(value * 100).toFixed(1)}%`
  : '—');

export const text = value => {
  if (value === null || value === undefined || value === '') return '—';
  return typeof value === 'object' ? JSON.stringify(value) : String(value);
};

export const counts = map => {
  const entries = Object.entries(map ?? {});
  return entries.length ? entries.map(([key, count]) => `${key} ${count}`).join(', ') : '—';
};

export const clock = time => (time ? new Date(time).toISOString().replace('T', ' ').slice(0, 19) + ' UTC' : '—');

export function statusMessage(state, windowId) {
  const retry = 'Retrying every 5 seconds.';
  if (state.status === 'loading' || state.status === 'idle') return 'Loading telemetry…';
  if (state.status === 'ready') return `Updated ${clock(state.snapshotAt)}. Refreshes every 5 seconds.`;
  if (state.status === 'stale') {
    return `Showing snapshot from ${clock(state.snapshotAt)}. Latest refresh failed at ${clock(state.failedAt)}: ${state.error}. ${retry}`;
  }
  return `Could not load ${windowId} telemetry: ${state.error}. ${retry}`;
}

function isSnapshot(value) {
  const report = value?.report;
  return typeof value?.recording_enabled === 'boolean'
    && Boolean(report?.totals) && typeof report.totals === 'object'
    && Array.isArray(report.executions)
    && Array.isArray(report.tools)
    && Array.isArray(report.index_runs);
}

export function createTelemetryPoll({
  fetchSnapshot,
  onChange,
  now = () => Date.now(),
  setTimer = (callback, ms) => setTimeout(callback, ms),
  clearTimer = handle => clearTimeout(handle),
  intervalMs = POLL_INTERVAL_MS,
}) {
  let state = { status: 'idle', snapshot: null, snapshotAt: null, error: null, failedAt: null };
  let active = false;
  // Bumped by stop(), so a result from a stopped run is dropped even if its fetch ignores the abort.
  let epoch = 0;
  let timer = null;
  let inFlight = null;

  function emit(next) {
    state = next;
    onChange(state);
  }

  function schedule(run) {
    timer = setTimer(() => tick(run), intervalMs);
  }

  async function tick(run) {
    timer = null;
    const controller = new AbortController();
    inFlight = controller;
    let next = null;
    try {
      const snapshot = await fetchSnapshot(controller.signal);
      if (!isSnapshot(snapshot)) throw new TypeError('Telemetry response has an unexpected shape');
      next = { status: 'ready', snapshot, snapshotAt: now(), error: null, failedAt: null };
    } catch (error) {
      // Transient failure: keep the last good snapshot and mark it stale instead of blanking the page.
      if (run === epoch) {
        next = {
          ...state,
          status: state.snapshot ? 'stale' : 'error',
          error: error?.message || 'Telemetry request failed',
          failedAt: now(),
        };
      }
    } finally {
      if (inFlight === controller) inFlight = null;
    }
    if (run !== epoch) return;
    schedule(run);
    emit(next);
  }

  return {
    start() {
      if (active) return;
      active = true;
      const run = ++epoch;
      emit({ status: 'loading', snapshot: null, snapshotAt: null, error: null, failedAt: null });
      tick(run);
    },
    stop() {
      active = false;
      epoch += 1;
      if (timer !== null) clearTimer(timer);
      timer = null;
      inFlight?.abort();
      inFlight = null;
    },
  };
}
