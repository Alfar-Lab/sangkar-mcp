import { useState } from 'preact/hooks';
import { ChevronDown } from 'lucide-preact';
import { counts, localStamp, number, percent, text } from '../helper.ts';
import Table from './Table.jsx';

const CARD = 'grid min-w-0 content-start gap-2 rounded-md border border-border bg-panel p-3';
const HEADING = 'text-sm font-semibold text-foreground';
const FOOTER = 'text-xs text-subtle';
const SUMMARY = 'flex cursor-pointer list-none flex-wrap items-center gap-x-2 gap-y-1 rounded-md border border-border bg-panel p-3 text-sm text-foreground';

function Value({ label, value }) {
  return (
    <div class="flex min-w-0 items-baseline justify-between gap-2 border-b border-border py-1 last:border-b-0">
      <dt class="text-xs text-subtle">{label}</dt>
      <dd class="font-mono text-xs break-words">{value}</dd>
    </div>
  );
}

export default function DetailPanels({ report }) {
  const [open, setOpen] = useState(false);
  const { totals, relations, coverage, truncation, sessions } = report;
  const tools = Array.isArray(report.tools) ? report.tools : [];
  const indexRuns = Array.isArray(report.index_runs) ? report.index_runs : [];
  // Calls that reported a total, either exactly or as a lower bound.
  const bounded = (relations?.eq ?? 0) + (relations?.gte ?? 0);

  return (
    <details
      class="min-w-0"
      onToggle={event => setOpen(event.currentTarget.open)}
    >
      <summary class={SUMMARY}>
        <ChevronDown
          class={open ? 'size-4 shrink-0 rotate-180 text-subtle' : 'size-4 shrink-0 text-subtle'}
          aria-hidden="true"
        />
        <span>
          Tools ({number(totals?.calls)} calls) · Relations & Coverage ({number(bounded)}) · Index History ({number(totals?.index_runs)} runs)
        </span>
        <span class="text-xs text-subtle">{open ? 'Click to collapse' : 'Click to expand'}</span>
      </summary>

      <div class="mt-3 grid min-w-0 gap-3 lg:grid-cols-3">
        <section aria-labelledby="telemetry-detail-tools" class={CARD}>
          <h3 id="telemetry-detail-tools" class={HEADING}>Tools · Per-tool latency</h3>
          <Table
            caption="Per-tool counts and latency (ms)"
            headers={['Tool', 'Calls', 'Statuses', 'Error codes', 'p50 (ms)', 'p95 (ms)', 'Mean (ms)', 'Max (ms)', 'Truncated', 'eq / gte']}
            rows={tools.map(tool => [
              text(tool?.tool),
              number(tool?.calls),
              counts(tool?.statuses),
              counts(tool?.error_codes),
              number(tool?.duration_ms?.p50),
              number(tool?.duration_ms?.p95),
              number(tool?.duration_ms?.mean),
              number(tool?.duration_ms?.max),
              number(tool?.truncated),
              `${number(tool?.eq)} / ${number(tool?.gte)}`,
            ])}
            empty="No tool calls recorded in this window."
          />
          <p class={FOOTER}>
            Sessions: {number(totals?.sessions)} · Install IDs: {number(totals?.install_ids)}
          </p>
        </section>

        <section aria-labelledby="telemetry-detail-coverage" class={CARD}>
          <h3 id="telemetry-detail-coverage" class={HEADING}>Relations & Coverage</h3>
          <dl class="grid min-w-0">
            <Value label="Exact totals (eq)" value={number(relations?.eq)} />
            <Value label="Lower bound (gte)" value={number(relations?.gte)} />
            <Value label="Exact ratio" value={percent(relations?.eq_ratio)} />
            <Value label="Stale calls" value={number(coverage?.stale_calls)} />
            <Value label="Mean unresolved edges" value={number(coverage?.mean_unresolved_edges)} />
            <Value label="Truncated calls" value={number(truncation?.count)} />
            <Value label="Truncation rate" value={percent(truncation?.rate)} />
            <Value label="Truncation reasons" value={counts(truncation?.reasons)} />
          </dl>
          <p class={FOOTER}>
            Sessions by mode: {counts(sessions?.by_mode)} · root kind: {counts(sessions?.by_root_kind)} · size: {counts(sessions?.by_size_bucket)}
          </p>
        </section>

        <section aria-labelledby="telemetry-detail-index" class={CARD}>
          <h3 id="telemetry-detail-index" class={HEADING}>Index History</h3>
          <Table
            caption="Index runs, oldest first (latest 200)"
            headers={['Time', 'Mode', 'Exit', 'Duration ms', 'Seen', 'Indexed', 'Skipped', 'Failed', 'Changed', 'Unresolved', 'DB bytes', 'Advanced']}
            rows={indexRuns.map(run => [
              localStamp(run?.ts),
              text(run?.mode),
              number(run?.exit_code),
              number(run?.duration_ms),
              number(run?.files_seen),
              number(run?.files_indexed),
              number(run?.files_skipped),
              number(run?.files_failed),
              number(run?.files_changed_in_run),
              percent(run?.unresolved_ratio),
              number(run?.db_size_bytes),
              run?.generation_advanced ? 'yes' : 'no',
            ])}
            empty="No background or manual index runs executed."
          />
          {indexRuns.length > 0 && (
            <p class={FOOTER}>
              Seen: {number(indexRuns.reduce((sum, run) => sum + (typeof run?.files_seen === 'number' ? run.files_seen : 0), 0))}
              {' · '}Indexed: {number(indexRuns.reduce((sum, run) => sum + (typeof run?.files_indexed === 'number' ? run.files_indexed : 0), 0))}
              {' · '}Failed: {number(indexRuns.reduce((sum, run) => sum + (typeof run?.files_failed === 'number' ? run.files_failed : 0), 0))}
            </p>
          )}
        </section>
      </div>
    </details>
  );
}
