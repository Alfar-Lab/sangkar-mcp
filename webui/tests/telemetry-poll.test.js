import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { POLL_INTERVAL_MS, TELEMETRY_WINDOWS, createTelemetryPoll, localDate, windowStartDate } from '../src/pages/telemetry/helper.ts';

// Synthetic snapshot with the ReportData keys the page reads. No real telemetry is used.
const snapshot = (records = 1) => ({
  project_id: 'a'.repeat(64),
  recording_enabled: true,
  report: {
    totals: { records, calls: records, index_runs: 0, sessions: 0, execution_records: records, unparsed: 0, install_ids: 1, days: 1 },
    // The page's derived sections read this fold; the snapshot is refused without it.
    execution_summary: {
      calls: records,
      latency_ms: { p50: 0, p95: 0, mean: 0, max: 0 },
      statuses: {},
      functions: [],
      surfaces: [],
      days: [],
    },
    executions: [],
    tools: [],
    index_runs: [],
  },
});

function fakeTimers() {
  let now = 0;
  let nextId = 1;
  const timers = new Map();
  return {
    setTimer(callback, ms) {
      const id = nextId++;
      timers.set(id, { at: now + ms, callback });
      return id;
    },
    clearTimer(id) {
      timers.delete(id);
    },
    get pending() {
      return timers.size;
    },
    // Runs every timer due by `ms` in order, without waiting on wall-clock time.
    async advance(ms) {
      const target = now + ms;
      for (;;) {
        const due = [...timers.entries()].filter(([, timer]) => timer.at <= target).sort((a, b) => a[1].at - b[1].at)[0];
        if (!due) break;
        const [id, timer] = due;
        timers.delete(id);
        now = timer.at;
        timer.callback();
        await flush();
      }
      now = target;
    },
  };
}

const flush = () => new Promise(resolve => setImmediate(resolve));

// Each fetch call is parked until the test settles it, so overlap and cancellation are observable.
function deferredFetch() {
  const calls = [];
  const fetchSnapshot = signal => new Promise((resolve, reject) => {
    calls.push({ signal, resolve, reject });
  });
  return { calls, fetchSnapshot };
}

function harness() {
  const timers = fakeTimers();
  const { calls, fetchSnapshot } = deferredFetch();
  const changes = [];
  let clock = 1_000;
  const poll = createTelemetryPoll({
    fetchSnapshot,
    onChange: state => changes.push(state),
    now: () => clock,
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });
  return { poll, timers, calls, changes, setClock: value => { clock = value; } };
}

describe('telemetry poll schedule', () => {
  it('waits 5 seconds after a successful response before the next request', async () => {
    const { poll, timers, calls, changes } = harness();
    poll.start();
    assert.equal(calls.length, 1);
    assert.equal(timers.pending, 0, 'no timer while the request is in flight');

    calls[0].resolve(snapshot());
    await flush();
    assert.equal(changes.at(-1).status, 'ready');
    assert.equal(timers.pending, 1);

    await timers.advance(POLL_INTERVAL_MS - 1);
    assert.equal(calls.length, 1, 'no request before 5000 ms');
    await timers.advance(1);
    assert.equal(calls.length, 2);
  });

  it('never overlaps requests: a slow response delays the next timer', async () => {
    const { poll, timers, calls } = harness();
    poll.start();
    calls[0].resolve(snapshot());
    await flush();

    await timers.advance(POLL_INTERVAL_MS);
    assert.equal(calls.length, 2);
    // Advance far past the interval while request 2 is still pending: no third request starts.
    await timers.advance(POLL_INTERVAL_MS * 4);
    assert.equal(calls.length, 2);
    assert.equal(timers.pending, 0);

    calls[1].resolve(snapshot());
    await flush();
    await timers.advance(POLL_INTERVAL_MS);
    assert.equal(calls.length, 3);
  });

  it('start is idempotent while running', async () => {
    const { poll, calls } = harness();
    poll.start();
    poll.start();
    assert.equal(calls.length, 1);
  });
});

describe('telemetry poll cancellation', () => {
  it('stop aborts the in-flight request and drops its late result', async () => {
    const { poll, calls, changes } = harness();
    poll.start();
    const changesBefore = changes.length;
    poll.stop();
    assert.equal(calls[0].signal.aborted, true);

    calls[0].reject(Object.assign(new Error('aborted'), { name: 'AbortError' }));
    calls[0].resolve(snapshot());
    await flush();
    assert.equal(changes.length, changesBefore, 'no state change after stop');
  });

  it('stop clears the pending timer so no further request is made', async () => {
    const { poll, timers, calls } = harness();
    poll.start();
    calls[0].resolve(snapshot());
    await flush();
    assert.equal(timers.pending, 1);

    poll.stop();
    assert.equal(timers.pending, 0);
    await timers.advance(POLL_INTERVAL_MS * 3);
    assert.equal(calls.length, 1);
  });

  it('start after stop begins a fresh schedule', async () => {
    const { poll, calls } = harness();
    poll.start();
    poll.stop();
    poll.start();
    assert.equal(calls.length, 2);
    assert.equal(calls[0].signal.aborted, true);
    assert.equal(calls[1].signal.aborted, false);
  });
});

describe('telemetry poll recovery', () => {
  it('keeps the last good snapshot on a transient failure and stamps the failure time', async () => {
    const { poll, timers, calls, changes, setClock } = harness();
    const good = snapshot(7);
    poll.start();
    calls[0].resolve(good);
    await flush();

    setClock(9_000);
    await timers.advance(POLL_INTERVAL_MS);
    calls[1].reject(new Error('network down'));
    await flush();

    const stale = changes.at(-1);
    assert.equal(stale.status, 'stale');
    assert.deepEqual(stale.snapshot, good);
    assert.equal(stale.snapshotAt, 1_000);
    assert.equal(stale.failedAt, 9_000);
    assert.equal(stale.error, 'network down');
    assert.equal(timers.pending, 1, 'polling continues after a failure');
  });

  it('recovers to ready with a new snapshot after a failure', async () => {
    const { poll, timers, calls, changes, setClock } = harness();
    poll.start();
    calls[0].reject(new Error('boom'));
    await flush();
    assert.equal(changes.at(-1).status, 'error');
    assert.equal(changes.at(-1).snapshot, null);

    setClock(6_000);
    await timers.advance(POLL_INTERVAL_MS);
    const recovered = snapshot(3);
    calls[1].resolve(recovered);
    await flush();
    assert.equal(changes.at(-1).status, 'ready');
    assert.deepEqual(changes.at(-1).snapshot, recovered);
    assert.equal(changes.at(-1).snapshotAt, 6_000);
    assert.equal(changes.at(-1).error, null);
  });

  it('treats a malformed response as a failure and keeps the last good snapshot', async () => {
    const { poll, timers, calls, changes } = harness();
    poll.start();
    calls[0].resolve(snapshot());
    await flush();
    await timers.advance(POLL_INTERVAL_MS);
    calls[1].resolve({ project_id: 'x', recording_enabled: true });
    await flush();
    assert.equal(changes.at(-1).status, 'stale');
    assert.equal(changes.at(-1).snapshot.report.totals.records, 1);
    assert.match(changes.at(-1).error, /unexpected shape/);
  });

  it('uses the configured interval for injected timers', async () => {
    const { calls, timers } = harness();
    const custom = createTelemetryPoll({
      fetchSnapshot: signal => {
        calls.push(signal);
        return Promise.resolve(snapshot());
      },
      onChange: () => {},
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      intervalMs: 250,
    });
    custom.start();
    await flush();
    await timers.advance(249);
    assert.equal(calls.length, 1);
    await timers.advance(1);
    assert.equal(calls.length, 2);
    custom.stop();
  });
});

describe('telemetry refresh deadline', () => {
  it('publishes the instant the next request is scheduled for', async () => {
    const { poll, timers, calls, changes, setClock } = harness();
    poll.start();
    assert.equal(changes.at(-1).status, 'loading');
    assert.equal(changes.at(-1).nextRefreshAt, null, 'nothing is scheduled while the first request runs');

    calls[0].resolve(snapshot());
    await flush();
    assert.equal(changes.at(-1).status, 'ready');
    assert.equal(changes.at(-1).nextRefreshAt, 1_000 + POLL_INTERVAL_MS);

    setClock(4_000);
    await timers.advance(POLL_INTERVAL_MS);
    calls[1].resolve(snapshot());
    await flush();
    assert.equal(changes.at(-1).nextRefreshAt, 4_000 + POLL_INTERVAL_MS);
  });

  it('publishes a deadline on a failure too, because the poll keeps running', async () => {
    const { poll, timers, calls, changes, setClock } = harness();
    poll.start();
    setClock(9_000);
    calls[0].reject(new Error('network down'));
    await flush();

    assert.equal(changes.at(-1).status, 'error');
    assert.equal(changes.at(-1).nextRefreshAt, 9_000 + POLL_INTERVAL_MS);
    assert.equal(timers.pending, 1);
  });
});

describe('telemetry windows', () => {
  it('offers 1d, 7d and 30d presets', () => {
    assert.deepEqual(TELEMETRY_WINDOWS.map(({ id }) => id), ['1d', '7d', '30d']);
    assert.deepEqual(TELEMETRY_WINDOWS.map(({ days }) => days), [1, 7, 30]);
  });

  it('labels a window with its local calendar start date', () => {
    // A local instant, and the expectation is the local calendar date `days` back: neither side reads UTC,
    // so every host zone agrees. Calendar arithmetic also keeps this true across a DST change.
    const now = new Date(2026, 11, 2, 13, 45);
    const back = days => {
      const at = new Date(now);
      at.setDate(at.getDate() - days);
      return localDate(at);
    };
    assert.equal(windowStartDate(1, now), back(1));
    assert.equal(windowStartDate(7, now), back(7));
    assert.equal(windowStartDate(30, now), back(30));
    assert.equal(windowStartDate(1, now), '2026-12-01');
    assert.equal(windowStartDate(7, now), '2026-11-25');
    assert.equal(windowStartDate(30, now), '2026-11-02');
  });
});
