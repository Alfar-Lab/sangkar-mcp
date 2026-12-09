import { activeDays, calendarDays, number, percent, successRate } from '../helper.ts';

// Missing or non-numeric input must read as a number, never as NaN in the DOM.
const countOf = value => (typeof value === 'number' && Number.isFinite(value) ? value : 0);

const statusMap = value => (value && typeof value === 'object' && !Array.isArray(value) ? value : {});

const STATUS_CHIPS = [
  ['ok', 'border-accent-border bg-accent-soft text-accent'],
  ['not_found', 'border-warning/40 bg-warning-soft text-warning'],
  ['error', 'border-danger/40 bg-danger-soft text-danger'],
];

// A negative delta reads with a typographic minus, and an absent comparison with an em dash.
function deltaChip(delta) {
  if (typeof delta !== 'number' || !Number.isFinite(delta)) return { label: '—', tone: 'border-border bg-control text-muted' };
  if (delta === 0) return { label: '0.0%', tone: 'border-border bg-control text-muted' };
  if (delta > 0) return { label: `+${delta.toFixed(1)}%`, tone: 'border-accent-border bg-accent-soft text-accent' };
  return { label: `−${Math.abs(delta).toFixed(1)}%`, tone: 'border-danger/40 bg-danger-soft text-danger' };
}

function Card({ label, value, unit, aside, footer, children }) {
  return (
    <section class="min-w-0 rounded-md border border-border bg-panel p-3">
      <div class="flex items-start justify-between gap-2">
        <h3 class="text-xs text-subtle">{label}</h3>
        {aside}
      </div>
      <p class="mt-1 font-mono text-lg text-foreground">
        {value}
        {unit ? <span class="ml-1 text-xs text-muted">{unit}</span> : null}
      </p>
      {children}
      {footer ? <p class="mt-2 text-xs text-muted">{footer}</p> : null}
    </section>
  );
}

function Sparkline({ summary, days, now }) {
  // A page that has not passed a clock yet still renders the zeroed calendar instead of throwing.
  const at = typeof now === 'number' && Number.isFinite(now) ? now : Date.now();
  const rows = activeDays(summary, days, at);
  const dates = calendarDays(days, at);
  const active = rows.filter(row => row.calls > 0).length;
  const peak = rows.reduce((max, row) => Math.max(max, row.calls), 0);
  const label = `Execution calls per calendar day (${dates.length} days): ${rows
    .map(row => `${row.date} ${countOf(row.calls)} ${row.calls === 1 ? 'call' : 'calls'}`)
    .join(', ')}`;

  return (
    <>
      <p class="mt-1 text-sm text-foreground">{`${number(active)} / ${number(dates.length)} days`}</p>
      <div role="img" aria-label={label} class="mt-2 flex h-12 gap-1">
        {rows.map(row => {
          const statuses = statusMap(row.statuses);
          const share = count => (peak > 0 ? `${Math.round((countOf(count) / peak) * 10000) / 100}%` : '0%');
          return (
            <div key={row.date} class="flex h-full min-w-0 flex-1 flex-col justify-end overflow-hidden rounded-sm bg-control">
              <div class="w-full bg-accent" style={{ height: share(statuses.ok) }} />
              <div class="w-full bg-warning" style={{ height: share(statuses.not_found) }} />
              <div class="w-full bg-danger" style={{ height: share(statuses.error) }} />
            </div>
          );
        })}
      </div>
      <div aria-hidden="true" class="mt-1 flex gap-1">
        {rows.map(row => (
          <span key={row.date} class="min-w-0 flex-1 text-center font-mono text-[10px] text-subtle">
            {Number(row.date.slice(8, 10))}
          </span>
        ))}
      </div>
    </>
  );
}

export default function KpiCards({ summary, totals, delta, days, now }) {
  const execution = totals ?? {};
  const latency = summary?.latency_ms ?? {};
  const statuses = statusMap(summary?.statuses);
  const statusTotals = Object.values(statuses).filter(value => typeof value === 'number' && Number.isFinite(value));
  const ok = countOf(statuses.ok);
  const total = statusTotals.reduce((sum, value) => sum + value, 0);

  const records = countOf(execution.records);
  const unparsed = countOf(execution.unparsed);
  const parsed = records - unparsed;
  const parsedShare = records > 0 ? parsed / records : null;

  const chip = deltaChip(delta);
  const span = typeof days === 'number' && Number.isFinite(days) && days > 0 ? days : 0;

  return (
    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
      <Card
        label="Execution Events"
        value={number(execution.execution_records)}
        aside={(
          <span
            title={`vs previous ${span} days`}
            class={`rounded-sm border px-1.5 py-0.5 font-mono text-xs ${chip.tone}`}
          >
            {chip.label}
          </span>
        )}
        footer={`${number(parsed)} parsed (${percent(parsedShare)}) · ${number(unparsed)} unparsed lines`}
      />

      <Card
        label="Success Rate"
        value={percent(successRate(statuses))}
        aside={(
          <span class="font-mono text-xs text-muted">{`${number(ok)} / ${number(total)}`}</span>
        )}
      >
        <div class="mt-2 flex flex-wrap gap-1">
          {STATUS_CHIPS.map(([key, tone]) => (
            <span key={key} class={`rounded-sm border px-1.5 py-0.5 font-mono text-xs ${tone}`}>
              {`${number(countOf(statuses[key]))} ${key}`}
            </span>
          ))}
        </div>
      </Card>

      <Card
        label="Median Latency (p50)"
        value={number(latency.p50)}
        unit="ms"
        footer={`p95: ${number(latency.p95)} ms · max: ${number(latency.max)} ms`}
      />

      <Card label="Active Days">
        <Sparkline summary={summary} days={span} now={now} />
      </Card>
    </div>
  );
}
