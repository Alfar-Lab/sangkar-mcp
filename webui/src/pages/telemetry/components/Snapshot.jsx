import { clock, counts, number, percent, text } from '../helper.ts';
import Table from './Table.jsx';

function Stat({ label, value }) {
  return (
    <div class="min-w-0 rounded-md border border-border bg-control p-3">
      <dt class="text-xs text-subtle">{label}</dt>
      <dd class="mt-1 font-mono text-lg wrap-anywhere">{value}</dd>
    </div>
  );
}

export default function Snapshot({ snapshot }) {
  const { report, recording_enabled: recording } = snapshot;
  const { totals, tools, relations, coverage, truncation, sessions, window } = report;

  return (
    <div class="grid min-w-0 gap-6">
      {!recording && (
        <p class="rounded-md border border-warning/40 bg-warning-soft p-3 text-sm text-warning">
          Recording is off. Existing records in this window are shown; new calls are not recorded.
        </p>
      )}
      {totals.records === 0 ? (
        <p class="text-sm text-muted">
          No telemetry records in this window.{recording ? ' Calls to this project will appear here.' : ''}
        </p>
      ) : null}

      <section aria-labelledby="telemetry-totals" class="grid min-w-0 gap-3">
        <h2 id="telemetry-totals" class="text-base font-semibold text-foreground">Totals</h2>
        <p class="text-xs text-muted">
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
        <h2 id="telemetry-tools" class="text-base font-semibold text-foreground">Tools</h2>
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
        <h2 id="telemetry-coverage" class="text-base font-semibold text-foreground">Relations and coverage</h2>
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
        <p class="text-xs text-muted">
          Sessions by mode: {counts(sessions.by_mode)} · root kind: {counts(sessions.by_root_kind)} · size: {counts(sessions.by_size_bucket)}
        </p>
      </section>

      <section aria-labelledby="telemetry-index" class="grid min-w-0 gap-3">
        <h2 id="telemetry-index" class="text-base font-semibold text-foreground">Index history</h2>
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
        <h2 id="telemetry-executions" class="text-base font-semibold text-foreground">Execution events</h2>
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
