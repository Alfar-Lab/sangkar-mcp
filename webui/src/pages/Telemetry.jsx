import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../api.js';
import { TELEMETRY_WINDOWS, createTelemetryPoll, windowStartDate } from '../telemetry-poll.js';

const IDLE = { status: 'idle', snapshot: null, snapshotAt: null, error: null, failedAt: null };

const number = value => (typeof value === 'number' && Number.isFinite(value)
  ? value.toLocaleString('en-US', { maximumFractionDigits: 2 })
  : '—');

const percent = value => (typeof value === 'number' && Number.isFinite(value)
  ? `${(value * 100).toFixed(1)}%`
  : '—');

const text = value => {
  if (value === null || value === undefined || value === '') return '—';
  return typeof value === 'object' ? JSON.stringify(value) : String(value);
};

const counts = map => {
  const entries = Object.entries(map ?? {});
  return entries.length ? entries.map(([key, count]) => `${key} ${count}`).join(', ') : '—';
};

const clock = time => (time ? new Date(time).toISOString().replace('T', ' ').slice(0, 19) + ' UTC' : '—');

function Stat({ label, value }) {
  return (
    <div class="min-w-0 rounded-md border border-slate-700 bg-slate-950 p-3">
      <dt class="text-xs text-slate-400">{label}</dt>
      <dd class="mt-1 font-mono text-lg wrap-anywhere">{value}</dd>
    </div>
  );
}

function Table({ caption, headers, rows, empty = 'No rows in this window.' }) {
  return (
    <div class="min-w-0 overflow-x-auto">
      <table class="w-full min-w-max border-collapse text-left text-xs">
        <caption class="mb-2 text-left text-sm font-semibold text-slate-200">{caption}</caption>
        <thead>
          <tr class="border-b border-slate-700 text-slate-400">
            {headers.map(header => <th scope="col" class="px-2 py-1 font-medium">{header}</th>)}
          </tr>
        </thead>
        <tbody>
          {rows.length ? rows.map(cells => (
            <tr class="border-b border-slate-800 align-top">
              {cells.map(cell => <td class="px-2 py-1 font-mono">{cell}</td>)}
            </tr>
          )) : (
            <tr><td colSpan={headers.length} class="px-2 py-2 text-slate-400">{empty}</td></tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

function statusMessage(state, windowId) {
  const retry = 'Retrying every 5 seconds.';
  if (state.status === 'loading' || state.status === 'idle') return 'Loading telemetry…';
  if (state.status === 'ready') return `Updated ${clock(state.snapshotAt)}. Refreshes every 5 seconds.`;
  if (state.status === 'stale') {
    return `Showing snapshot from ${clock(state.snapshotAt)}. Latest refresh failed at ${clock(state.failedAt)}: ${state.error}. ${retry}`;
  }
  return `Could not load ${windowId} telemetry: ${state.error}. ${retry}`;
}

function Snapshot({ snapshot }) {
  const { report, recording_enabled: recording } = snapshot;
  const { totals, tools, relations, coverage, truncation, sessions, window } = report;

  return (
    <div class="grid min-w-0 gap-6">
      {!recording && (
        <p class="rounded-md border border-amber-400/40 bg-amber-400/10 p-3 text-sm text-amber-100">
          Recording is off. Existing records in this window are shown; new calls are not recorded.
        </p>
      )}
      {totals.records === 0 ? (
        <p class="text-sm text-slate-300">
          No telemetry records in this window.{recording ? ' Calls to this project will appear here.' : ''}
        </p>
      ) : null}

      <section aria-labelledby="telemetry-totals" class="grid min-w-0 gap-3">
        <h2 id="telemetry-totals" class="text-base font-semibold text-slate-100">Totals</h2>
        <p class="text-xs text-slate-400">
          First record {clock(window.first_ts)} · last record {clock(window.last_ts)}
        </p>
        <dl class="grid grid-cols-2 gap-2 sm:grid-cols-4">
          <Stat label="Records" value={number(totals.records)} />
          <Stat label="Tool calls" value={number(totals.calls)} />
          <Stat label="Execution events" value={number(totals.execution_records)} />
          <Stat label="Index runs" value={number(totals.index_runs)} />
          <Stat label="Sessions" value={number(totals.sessions)} />
          <Stat label="Install IDs" value={number(totals.install_ids)} />
          <Stat label="Days" value={number(totals.days)} />
          <Stat label="Unparsed lines" value={number(totals.unparsed)} />
        </dl>
      </section>

      <section aria-labelledby="telemetry-tools" class="grid min-w-0 gap-3">
        <h2 id="telemetry-tools" class="text-base font-semibold text-slate-100">Tools</h2>
        <Table
          caption="Per-tool counts and latency (ms)"
          headers={['Tool', 'Calls', 'Statuses', 'Error codes', 'p50', 'p95', 'Mean', 'Max', 'Truncated', 'eq / gte']}
          rows={tools.map(tool => [
            text(tool.tool),
            number(tool.calls),
            counts(tool.statuses),
            counts(tool.error_codes),
            number(tool.duration_ms.p50),
            number(tool.duration_ms.p95),
            number(tool.duration_ms.mean),
            number(tool.duration_ms.max),
            number(tool.truncated),
            `${number(tool.eq)} / ${number(tool.gte)}`,
          ])}
          empty="No tool calls in this window."
        />
      </section>

      <section aria-labelledby="telemetry-coverage" class="grid min-w-0 gap-3">
        <h2 id="telemetry-coverage" class="text-base font-semibold text-slate-100">Relations and coverage</h2>
        <dl class="grid grid-cols-2 gap-2 sm:grid-cols-4">
          <Stat label="Exact totals (eq)" value={number(relations.eq)} />
          <Stat label="Lower bound (gte)" value={number(relations.gte)} />
          <Stat label="Exact ratio" value={percent(relations.eq_ratio)} />
          <Stat label="Stale calls" value={number(coverage.stale_calls)} />
          <Stat label="Mean unresolved edges" value={number(coverage.mean_unresolved_edges)} />
          <Stat label="Truncated calls" value={number(truncation.count)} />
          <Stat label="Truncation rate" value={percent(truncation.rate)} />
          <Stat label="Truncation reasons" value={counts(truncation.reasons)} />
        </dl>
        <p class="text-xs text-slate-400">
          Sessions by mode: {counts(sessions.by_mode)} · root kind: {counts(sessions.by_root_kind)} · size: {counts(sessions.by_size_bucket)}
        </p>
      </section>

      <section aria-labelledby="telemetry-index" class="grid min-w-0 gap-3">
        <h2 id="telemetry-index" class="text-base font-semibold text-slate-100">Index history</h2>
        <Table
          caption="Index runs, oldest first (latest 200)"
          headers={['Time', 'Mode', 'Exit', 'Duration ms', 'Seen', 'Indexed', 'Skipped', 'Failed', 'Changed', 'Unresolved', 'DB bytes', 'Advanced']}
          rows={report.index_runs.map(run => [
            text(run.ts),
            text(run.mode),
            number(run.exit_code),
            number(run.duration_ms),
            number(run.files_seen),
            number(run.files_indexed),
            number(run.files_skipped),
            number(run.files_failed),
            number(run.files_changed_in_run),
            percent(run.unresolved_ratio),
            number(run.db_size_bytes),
            run.generation_advanced ? 'yes' : 'no',
          ])}
          empty="No index runs in this window."
        />
      </section>

      <section aria-labelledby="telemetry-executions" class="grid min-w-0 gap-3">
        <h2 id="telemetry-executions" class="text-base font-semibold text-slate-100">Execution events</h2>
        <Table
          caption="Latest execution events, oldest first (latest 200)"
          headers={['Time', 'Function', 'Status', 'Exit', 'Error code', 'Duration ms', 'Args']}
          rows={report.executions.map(event => [
            text(event.timestamp),
            text(event.function),
            text(event.status),
            text(event.exit_code),
            text(event.error_code),
            number(event.duration_ms),
            event.args.length ? event.args.join(', ') : '—',
          ])}
          empty="No execution events in this window."
        />
      </section>
    </div>
  );
}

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
      <fieldset class="grid gap-2">
        <legend class="text-sm font-semibold text-slate-200">Window (UTC calendar days)</legend>
        <div class="flex flex-wrap gap-2">
          {TELEMETRY_WINDOWS.map(({ id, days, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={id === windowId}
              class="dashboard-control inline-flex flex-col items-start justify-center px-3 py-1 text-left hover:bg-slate-800 aria-pressed:border-sky-400/50 aria-pressed:bg-sky-400/10 aria-pressed:text-sky-200"
              onClick={() => setWindowId(id)}
            >
              <span class="font-semibold">{label}</span>
              <span class="font-mono text-xs text-slate-400">since {windowStartDate(days, now)}</span>
            </button>
          ))}
        </div>
      </fieldset>

      <p role="status" class="text-sm text-slate-300">{statusMessage(state, windowId)}</p>

      {state.snapshot
        ? <Snapshot snapshot={state.snapshot} />
        : state.status === 'loading' || state.status === 'idle'
          ? <p class="text-sm text-slate-400">Loading telemetry…</p>
          : null}
    </div>
  );
}
