// Polls one project's telemetry snapshot. A single request is in flight at a time, and the next one is
// scheduled only after the previous one settles, so a slow server slows the poll instead of stacking
// requests. Timers are injected so tests can drive the schedule without waiting.

export const POLL_INTERVAL_MS = 5000;

// Presets match the server's `Nd` window. The server floors `now - N days` to the daemon host's local
// midnight, so a window is a calendar range starting on `windowStartDate(days, now)` and including today;
// it is not rolling. Every date the page derives is local for the same reason: in the supported setup the
// browser and the daemon are the same machine, so one calendar governs both halves.
// The page shows that start date next to each preset.
export const TELEMETRY_WINDOWS = [
  { id: '1d', days: 1, label: '1 day' },
  { id: '7d', days: 7, label: '7 days' },
  { id: '30d', days: 30, label: '30 days' },
];

const pad = value => String(value).padStart(2, '0');

// Local calendar date. `getFullYear`/`getMonth`/`getDate` read the host's calendar, never UTC.
export function localDate(at) {
  const date = at instanceof Date ? at : new Date(at);
  if (Number.isNaN(date.getTime())) return '—';
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

// Local wall-clock stamp, no zone label: the header and the event rows both sit on this one clock.
export function localStamp(at) {
  if (at === null || at === undefined) return '—';
  const date = at instanceof Date ? at : new Date(at);
  if (Number.isNaN(date.getTime())) return '—';
  return `${localDate(date)} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

// Calendar arithmetic, not `now - days * 86_400_000`: a DST week is 167 or 169 hours, so subtracting
// milliseconds would land on the wrong date. The server steps the calendar the same way.
export function windowStartDate(days, now) {
  const at = new Date(now);
  at.setDate(at.getDate() - days);
  return localDate(at);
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

export const clock = time => localStamp(time);

// The comparison window doubles the selected one, so the previous period is the difference the page
// computes from a single extra request. A window without a comparison has no previous period.
const COMPARISON_WINDOWS = { '1d': '2d', '7d': '14d', '30d': '60d' };

export function comparisonWindow(windowId) {
  return COMPARISON_WINDOWS[windowId] ?? null;
}

// The server floors `now - N days` to the host's local midnight, so its window spans N + 1 local dates.
// Returning only N would drop the first day and make per-day bars sum to less than the Execution Events
// total. Steps one calendar day at a time, so a DST change cannot duplicate or skip a date.
export function calendarDays(days, now) {
  const cursor = new Date(now);
  cursor.setDate(cursor.getDate() - days);
  const today = localDate(now);
  const dates = [];
  // 'YYYY-MM-DD' compares chronologically as a string, so the end test never depends on the time of day.
  while (localDate(cursor) <= today) {
    dates.push(localDate(cursor));
    cursor.setDate(cursor.getDate() + 1);
  }
  return dates;
}

const countOf = value => (typeof value === 'number' && Number.isFinite(value) ? value : 0);

const statusMap = value => (value && typeof value === 'object' && !Array.isArray(value) ? value : {});

export function activeDays(summary, days, now) {
  const listed = new Map();
  for (const day of Array.isArray(summary?.days) ? summary.days : []) {
    if (day && typeof day.date === 'string') listed.set(day.date, day);
  }
  // The report's own order is not trusted; the calendar decides which dates appear and in what order.
  return calendarDays(days, now).map(date => {
    const day = listed.get(date);
    return { date, calls: countOf(day?.calls), statuses: statusMap(day?.statuses) };
  });
}

export function deltaPercent(current, previous) {
  if (typeof current !== 'number' || !Number.isFinite(current)) return null;
  if (typeof previous !== 'number' || !Number.isFinite(previous) || previous <= 0) return null;
  return ((current - previous) / previous) * 100;
}

export function relativeTo(timestamp, now) {
  const at = typeof timestamp === 'number' ? timestamp : Date.parse(timestamp);
  if (!Number.isFinite(at)) return '—';
  const seconds = Math.floor((now - at) / 1000);
  if (seconds < 5) return 'just now';
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

// Same rule the recorder applies when it names a surface: the segment before the first dot.
export function surfaceOf(fn) {
  if (typeof fn !== 'string') return 'other';
  const prefix = fn.slice(0, fn.indexOf('.'));
  return fn.includes('.') && prefix ? prefix : 'other';
}

// Only 'error' is a failure. A busy or bootstrapping call is a real answer, not a broken one.
export function statusClass(status) {
  if (status === 'ok') return 'ok';
  if (status === 'not_found') return 'not_found';
  if (status === 'error') return 'error';
  return 'other';
}

export function successRate(statuses) {
  const entries = Object.values(statusMap(statuses)).filter(value => typeof value === 'number' && Number.isFinite(value));
  const total = entries.reduce((sum, value) => sum + value, 0);
  if (total <= 0) return null;
  return countOf(statusMap(statuses).ok) / total;
}

export function functionRows(summary) {
  const functions = Array.isArray(summary?.functions) ? summary.functions : [];
  return functions.map(entry => {
    const name = typeof entry?.function === 'string' ? entry.function : '';
    const statuses = statusMap(entry?.statuses);
    const duration = statusMap(entry?.duration_ms);
    return {
      function: name,
      surface: typeof entry?.surface === 'string' && entry.surface ? entry.surface : surfaceOf(name),
      calls: countOf(entry?.calls),
      ok: countOf(statuses.ok),
      notFound: countOf(statuses.not_found),
      error: countOf(statuses.error),
      p50: countOf(duration.p50),
      p95: countOf(duration.p95),
      max: countOf(duration.max),
    };
  });
}

const NUMERIC_SORT_KEYS = new Set(['calls', 'ok', 'notFound', 'error', 'p50', 'p95', 'max']);

// The three surfaces the page offers as a split, in the order the events table names them; anything
// else the recorder produces is counted as `other` so the chips still add up to the table.
const SPLIT_SURFACES = ['webui', 'mcp', 'cli'];

// The surface a row belongs to, from the fold when it carries one and from the name when it does not.
const surfaceRowOf = row => {
  const surface = typeof row?.surface === 'string' && row.surface ? row.surface : surfaceOf(row?.function);
  return SPLIT_SURFACES.includes(surface) ? surface : 'other';
};

// How many functions each chip would show. `all` is the table's own row count, and `other` collects
// the prefixes the page does not offer a chip for, so a row is never hidden without a chip to reach it.
export function functionSurfaceCounts(rows) {
  const counts = { all: 0, webui: 0, mcp: 0, cli: 0, other: 0 };
  for (const row of Array.isArray(rows) ? rows : []) {
    counts.all += 1;
    counts[surfaceRowOf(row)] += 1;
  }
  return counts;
}

// A new array, so the caller's rows stay the fold's rows. `all` matches everything, including a row
// whose surface the page has no chip for.
export function filterFunctionRows(rows, surface) {
  const value = Array.isArray(rows) ? rows : [];
  if (!surface || surface === 'all') return [...value];
  return value.filter(row => surfaceRowOf(row) === surface);
}

// Ties fall back to the function name ascending, so the order is total and the table never reshuffles.
export function sortFunctionRows(rows, key, direction) {
  const sign = direction === 'desc' ? -1 : 1;
  const byFunction = (a, b) => String(a?.function ?? '').localeCompare(String(b?.function ?? ''));
  return [...(Array.isArray(rows) ? rows : [])].sort((a, b) => {
    const order = NUMERIC_SORT_KEYS.has(key) ? countOf(a?.[key]) - countOf(b?.[key]) : byFunction(a, b);
    return order === 0 ? byFunction(a, b) : order * sign;
  });
}

export function eventCounts(executions) {
  const rows = Array.isArray(executions) ? executions : [];
  const total = { all: rows.length, problems: 0, mcp: 0, webui: 0, cli: 0 };
  for (const row of rows) {
    // Wider than statusClass's 'error': every non-ok answer is worth the problems chip.
    if (row?.status !== 'ok') total.problems += 1;
    const surface = surfaceOf(row?.function);
    if (surface === 'mcp' || surface === 'webui' || surface === 'cli') total[surface] += 1;
  }
  return total;
}

const argNames = args => {
  if (Array.isArray(args)) return args.map(String);
  if (args && typeof args === 'object') return Object.keys(args);
  return [];
};

const matchesFilter = (row, filter) => {
  if (filter === 'problems') return row?.status !== 'ok';
  if (filter === 'mcp' || filter === 'webui' || filter === 'cli') return surfaceOf(row?.function) === filter;
  return true;
};

export function filterExecutions(executions, filter, needle) {
  const rows = Array.isArray(executions) ? executions : [];
  const query = typeof needle === 'string' ? needle.trim().toLowerCase() : '';
  return rows.filter(row => {
    if (!matchesFilter(row, filter)) return false;
    if (!query) return true;
    if (typeof row?.function === 'string' && row.function.toLowerCase().includes(query)) return true;
    return argNames(row?.args).some(name => name.toLowerCase().includes(query));
  });
}

export function statusMessage(state, windowId) {
  const retry = 'Retrying every 5 seconds.';
  if (state.status === 'loading' || state.status === 'idle') return 'Loading telemetry…';
  if (state.status === 'ready') return `Updated ${clock(state.snapshotAt)}. Refreshes every 5 seconds.`;
  if (state.status === 'stale') {
    return `Showing snapshot from ${clock(state.snapshotAt)}. Latest refresh failed at ${clock(state.failedAt)}: ${state.error}. ${retry}`;
  }
  return `Could not load ${windowId} telemetry: ${state.error}. ${retry}`;
}

const isObject = value => Boolean(value) && typeof value === 'object' && !Array.isArray(value);

function isSnapshot(value) {
  const report = value?.report;
  const summary = report?.execution_summary;
  return typeof value?.recording_enabled === 'boolean'
    && isObject(report?.totals)
    && Array.isArray(report.executions)
    && Array.isArray(report.tools)
    && Array.isArray(report.index_runs)
    && isObject(summary)
    && Number.isInteger(summary.calls)
    && Array.isArray(summary.functions)
    && Array.isArray(summary.surfaces)
    && Array.isArray(summary.days);
}

export function createTelemetryPoll({
  fetchSnapshot,
  onChange,
  now = () => Date.now(),
  setTimer = (callback, ms) => setTimeout(callback, ms),
  clearTimer = handle => clearTimeout(handle),
  intervalMs = POLL_INTERVAL_MS,
}) {
  let state = { status: 'idle', snapshot: null, snapshotAt: null, error: null, failedAt: null, nextRefreshAt: null };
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
    // The timer this just set fires at now() + intervalMs; the page counts down to that instant.
    next.nextRefreshAt = now() + intervalMs;
    emit(next);
  }

  return {
    start() {
      if (active) return;
      active = true;
      const run = ++epoch;
      emit({ status: 'loading', snapshot: null, snapshotAt: null, error: null, failedAt: null, nextRefreshAt: null });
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
