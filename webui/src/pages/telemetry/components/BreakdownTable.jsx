import { useState } from 'preact/hooks';
import { filterFunctionRows, functionRows, functionSurfaceCounts, number, sortFunctionRows, text } from '../helper.ts';

const COLUMNS = [
  { key: 'function', label: 'Function' },
  { key: 'calls', label: 'Calls', numeric: true },
  { key: 'ok', label: 'Ok', numeric: true, tone: 'text-accent' },
  { key: 'notFound', label: 'Not Found', numeric: true, tone: 'text-warning' },
  { key: 'error', label: 'Error', numeric: true, tone: 'text-danger' },
  { key: 'p50', label: 'p50 (ms)', numeric: true },
  { key: 'p95', label: 'p95 (ms)', numeric: true },
  { key: 'max', label: 'Max (ms)', numeric: true },
];

const INITIAL_SORT = { key: 'calls', direction: 'desc' };

// `other` is offered only when the fold holds a surface the page has no chip for, so every row is
// reachable by a chip and the counts still add up to All.
const CHIPS = [
  { id: 'all', label: 'All' },
  { id: 'webui', label: 'WebUI' },
  { id: 'mcp', label: 'MCP' },
  { id: 'cli', label: 'CLI' },
  { id: 'other', label: 'Other', conditional: true },
];

const CHIP = 'dashboard-control inline-flex items-center px-2 text-xs hover:bg-hover aria-pressed:border-accent-border aria-pressed:bg-accent-soft aria-pressed:text-accent';

// Same key toggles the direction; a new key opens on the order that reads best for it.
function nextSort(current, key) {
  if (current.key === key) return { key, direction: current.direction === 'asc' ? 'desc' : 'asc' };
  return { key, direction: key === 'function' ? 'asc' : 'desc' };
}

export default function BreakdownTable({ functions }) {
  const [sort, setSort] = useState(INITIAL_SORT);
  const [surface, setSurface] = useState('all');
  const all = functionRows({ functions });
  const counts = functionSurfaceCounts(all);
  const rows = sortFunctionRows(filterFunctionRows(all, surface), sort.key, sort.direction);
  const chips = CHIPS.filter(chip => !chip.conditional || counts[chip.id] > 0);

  return (
    <section aria-labelledby="telemetry-breakdown" class="grid min-w-0 gap-3">
      <h2 id="telemetry-breakdown" class="text-base font-semibold text-foreground">Execution Breakdown</h2>
      <div role="group" aria-label="Filter execution breakdown by surface" class="flex flex-wrap items-center gap-2">
        {chips.map(chip => (
          <button
            key={chip.id}
            type="button"
            aria-pressed={surface === chip.id}
            class={CHIP}
            onClick={() => setSurface(chip.id)}
          >
            {chip.label} ({number(counts[chip.id])})
          </button>
        ))}
      </div>
      <div class="min-w-0 overflow-x-auto">
        <table class="w-full min-w-max border-collapse text-left text-xs">
          <caption class="mb-2 text-left text-xs text-muted">
            Aggregated counts, status distribution, and latency percentiles per function (click headers to sort)
          </caption>
          <thead>
            <tr class="border-b border-border text-muted">
              {COLUMNS.map(column => (
                <th
                  key={column.key}
                  scope="col"
                  aria-sort={column.key === sort.key ? (sort.direction === 'asc' ? 'ascending' : 'descending') : 'none'}
                  class={`px-2 py-1 font-medium${column.numeric ? ' text-right' : ''}`}
                >
                  <button
                    type="button"
                    class="font-medium text-muted hover:text-foreground"
                    onClick={() => setSort(current => nextSort(current, column.key))}
                  >
                    {column.label}
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.length ? rows.map((row, index) => (
              <tr key={`${row.function}\u0000${index}`} class="border-b border-border">
                {COLUMNS.map(column => (
                  <td
                    key={column.key}
                    class={`px-2 py-1 font-mono${column.numeric ? ' text-right' : ''}${column.tone ? ` ${column.tone}` : ''}`}
                  >
                    {column.numeric ? number(row[column.key]) : text(row[column.key])}
                  </td>
                ))}
              </tr>
            )) : (
              <tr>
                <td colSpan={COLUMNS.length} class="px-2 py-2 text-muted">
                  {all.length ? 'No execution events match this filter.' : 'No execution events in this window.'}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </section>
  );
}
