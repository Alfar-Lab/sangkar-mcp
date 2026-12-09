import { Fragment } from 'preact';
import { useState } from 'preact/hooks';
import { ChevronDown } from 'lucide-preact';
import { eventCounts, filterExecutions, localStamp, number, relativeTo, statusClass, text } from '../helper.ts';

const HEADERS = ['Time', 'Function', 'Status', 'Exit', 'Error Code', 'Duration (ms)', 'Args'];

const CHIPS = [
  { id: 'all', label: 'All' },
  { id: 'problems', label: 'Errors & Not Found' },
  { id: 'mcp', label: 'MCP' },
  { id: 'webui', label: 'WebUI' },
  { id: 'cli', label: 'CLI' },
];

const CHIP = 'dashboard-control inline-flex items-center px-2 text-xs hover:bg-hover aria-pressed:border-accent-border aria-pressed:bg-accent-soft aria-pressed:text-accent';

const BADGE = {
  ok: 'border-accent-border bg-accent-soft text-accent',
  not_found: 'border-warning/40 bg-warning-soft text-warning',
  error: 'border-danger/40 bg-danger-soft text-danger',
  other: 'border-border bg-control text-muted',
};

// The snapshot arrives oldest first; timestamps are fixed width, so a string compare is chronological.
const newestFirst = rows => [...rows].sort((a, b) => {
  const left = String(a?.timestamp ?? '');
  const right = String(b?.timestamp ?? '');
  if (left === right) return 0;
  return left < right ? 1 : -1;
});

// Local clock time only, off the same formatter the header uses; the row's date is the window's, and the
// second line already says how long ago the event landed.
const timeOf = timestamp => {
  const stamp = localStamp(timestamp);
  return stamp === '—' ? stamp : stamp.slice(11);
};

// Execution args carry names only, never values.
const argNames = args => {
  if (Array.isArray(args)) return args.map(String);
  if (args && typeof args === 'object') return Object.keys(args);
  return [];
};

const argsText = row => {
  const names = argNames(row?.args);
  return names.length ? names.join(', ') : '—';
};

function Field({ label, value }) {
  return (
    <div class="min-w-0">
      <dt class="text-[0.6875rem] text-subtle">{label}</dt>
      <dd class="font-mono text-xs break-words">{value}</dd>
    </div>
  );
}

export default function EventsTable({ executions, total, now }) {
  const [filter, setFilter] = useState('all');
  const [needle, setNeedle] = useState('');
  const [openKey, setOpenKey] = useState(null);

  const loaded = Array.isArray(executions) ? executions : [];
  const ordered = newestFirst(loaded);
  // Identity survives filtering: filterExecutions keeps the row objects, so the map still resolves a key.
  const keys = new Map(ordered.map((row, index) => [row, index]));
  const rows = filterExecutions(ordered, filter, needle);
  const counts = eventCounts(loaded);

  const toggle = key => setOpenKey(current => (current === key ? null : key));

  return (
    <section aria-labelledby="telemetry-executions" class="grid min-w-0 gap-3">
      <div class="grid min-w-0 gap-1">
        <h2 id="telemetry-executions" class="text-base font-semibold text-foreground">Execution Events</h2>
        <p class="text-xs text-muted">Latest execution events, newest first · Click any row to inspect payload</p>
        {typeof total === 'number' && Number.isFinite(total) && total > loaded.length && (
          <p class="text-xs text-subtle">
            Showing the newest {number(loaded.length)} of {number(total)} execution events in this window.
          </p>
        )}
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <div role="group" aria-label="Filter execution events" class="flex flex-wrap gap-2">
          {CHIPS.map(chip => (
            <button
              key={chip.id}
              type="button"
              aria-pressed={filter === chip.id}
              class={CHIP}
              onClick={() => setFilter(chip.id)}
            >
              {chip.label} ({number(counts[chip.id])})
            </button>
          ))}
        </div>
        <label class="flex min-w-48 flex-1 items-center gap-2 text-xs text-muted">
          Search
          <input
            type="search"
            value={needle}
            class="dashboard-control w-full px-2 font-mono text-xs"
            placeholder="Function or argument name"
            onInput={event => setNeedle(event.currentTarget.value)}
          />
        </label>
      </div>

      <div class="min-w-0 overflow-x-auto rounded-md border border-border bg-panel">
        <table class="w-full min-w-max border-collapse text-left text-xs">
          <thead>
            <tr class="border-b border-border text-muted">
              {HEADERS.map(header => <th scope="col" class="px-2 py-1 font-medium">{header}</th>)}
            </tr>
          </thead>
          <tbody>
            {rows.length ? rows.map(row => {
              const key = keys.get(row);
              const open = openKey === key;
              const status = statusClass(row?.status);
              return (
                <Fragment key={key}>
                  <tr class="cursor-pointer border-b border-border align-top hover:bg-hover" onClick={() => toggle(key)}>
                    <td class="px-2 py-1 font-mono">
                      <button
                        type="button"
                        aria-expanded={open}
                        class="flex w-full items-start gap-1 text-left"
                        onClick={event => {
                          event.stopPropagation();
                          toggle(key);
                        }}
                      >
                        <ChevronDown
                          class={open ? 'mt-0.5 size-3 shrink-0 rotate-180 text-subtle' : 'mt-0.5 size-3 shrink-0 text-subtle'}
                          aria-hidden="true"
                        />
                        <span class="grid min-w-0">
                          <span>{timeOf(row?.timestamp)}</span>
                          <span class="text-[0.6875rem] text-subtle">{relativeTo(row?.timestamp, now)}</span>
                        </span>
                      </button>
                    </td>
                    <td class="px-2 py-1 font-mono break-words">{text(row?.function)}</td>
                    <td class="px-2 py-1">
                      <span class={'inline-block rounded border px-1.5 py-0.5 font-mono text-[0.6875rem] ' + BADGE[status]}>
                        {text(row?.status)}
                      </span>
                    </td>
                    <td class="px-2 py-1 font-mono">{number(row?.exit_code)}</td>
                    <td class="px-2 py-1 font-mono">{text(row?.error_code)}</td>
                    <td class="px-2 py-1 font-mono">{number(row?.duration_ms)}</td>
                    <td class="px-2 py-1 font-mono break-words">{argsText(row)}</td>
                  </tr>
                  {open && (
                    <tr class="border-b border-border bg-control">
                      <td colSpan={HEADERS.length} class="px-2 py-2">
                        <dl class="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
                          <Field label="Args" value={argsText(row)} />
                          <Field label="Exit code" value={number(row?.exit_code)} />
                          <Field label="Error code" value={text(row?.error_code)} />
                          <Field label="Exit message" value={text(row?.exit_message)} />
                        </dl>
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            }) : (
              <tr>
                <td colSpan={HEADERS.length} class="px-2 py-2 text-muted">
                  No execution events match this filter.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </section>
  );
}
