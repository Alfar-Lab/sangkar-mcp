import { ChevronDown, X } from 'lucide-preact';
import { hopCaption, instabilityText } from '../../health.ts';

// The selected symbol's card: a props-only panel over the canvas that prints what the blast payload
// already measured — degrees, coupling, the cycle size, test reach, the dependents page and the
// entry-point absence. It fetches nothing, holds no state beyond the disclosure its caller owns, and
// prints an absent number as the house dash instead of a 0 that would read as a measurement. Every
// action goes back to `GraphBody` through a callback: a dependent opens its symbol, the cycle badge
// highlights the radius, the header collapses the card and the close button clears the selection.

const DASH = '—';
// A radius card summarises: five names under the count, which is always the whole closure.
const DEPENDENT_ROWS = 5;
const TITLE_ID = 'node-inspector-title';
const BODY_ID = 'node-inspector-body';
const KIND_CHIP = 'rounded bg-accent-soft px-1.5 py-0.5 font-mono text-[0.625rem] text-accent';
const CYCLE_BADGE = 'rounded border border-warning-soft bg-warning-soft px-1.5 py-0.5 font-mono text-[0.625rem] text-warning hover:border-warning/40';
const HEADER_BUTTON = 'flex min-w-0 items-center gap-1 rounded px-1 py-1 text-[11px] text-muted hover:bg-hover hover:text-foreground';
const CLOSE_BUTTON = 'inline-flex min-h-6 min-w-6 shrink-0 items-center justify-center rounded text-muted hover:bg-hover hover:text-foreground';
const ROW_BUTTON = 'flex w-full min-w-0 items-baseline gap-1.5 rounded px-0.5 py-0.5 text-left font-mono text-[11px] text-accent hover:bg-hover hover:underline';
const FACTS = 'grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-2 gap-y-0.5 font-mono text-[11px]';

const isObject = value => value !== null && typeof value === 'object';
// `health.ts` keeps this rule private; the card needs it for the integers that helper does not format.
const count = value => (Number.isInteger(value) ? String(value) : DASH);

export default function NodeInspector({ open, inspect, dependents, onSelect, onHighlight, onClose, onToggle }) {
  // The canvas hands over its blast state: `data` is the payload once it lands, `error` the failure
  // when the route could not answer, and neither yet while the walk runs. A bare payload is accepted
  // too, so the card never has to know which envelope it was handed.
  const envelope = isObject(inspect) && 'data' in inspect;
  const data = envelope ? inspect.data : inspect;
  const payload = isObject(data) ? data : null;
  // Two one-line states stand in for the payload before it lands: the walk still running, or the
  // failure it ended with. Neither invents a number, and neither is a card with zeros in it.
  const error = envelope && typeof inspect.error === 'string' && inspect.error !== '' ? inspect.error : null;
  const failed = payload === null && error !== null;

  const node = isObject(payload?.node) ? payload.node : null;
  const metrics = isObject(payload?.metrics) ? payload.metrics : null;
  // `I` and the dash for its unmeasured case, plus the `Ca … · Ce …` basis it was read from.
  const coupling = instabilityText(metrics);
  const page = isObject(dependents) ? dependents : isObject(payload?.dependents) ? payload.dependents : null;
  const items = Array.isArray(page?.items) ? page.items.filter(isObject) : [];
  const shown = items.slice(0, DEPENDENT_ROWS);
  const tests = Array.isArray(payload?.tests) ? payload.tests : null;
  const cycle = isObject(metrics?.cycle) && Number.isInteger(metrics.cycle.size) ? metrics.cycle : null;
  const absence = typeof payload?.absence?.entry_points === 'string' && payload.absence.entry_points !== ''
    ? payload.absence.entry_points
    : null;
  // `tested_depth` is the minimum hops to a test node; `null` is the publish saying no test reaches it.
  const tested = metrics === null ? DASH : Number.isInteger(metrics.tested_depth) ? `depth ${metrics.tested_depth}` : 'not tested';
  // `tests` is cut by the same depth and limit the dependents page reports, so a truncated page can
  // only promise a lower bound — the same honesty `hopCaption` keeps in words.
  const reachedTests = tests === null ? DASH : page?.truncated === true ? `${tests.length}+` : count(tests.length);
  const kind = typeof node?.kind === 'string' && node.kind !== '' ? node.kind : DASH;
  const qn = typeof node?.qn === 'string' && node.qn !== '' ? node.qn : DASH;
  const name = typeof node?.name === 'string' && node.name !== '' ? node.name : qn;
  const location = typeof node?.path !== 'string' || node.path === '' ? DASH
    : Number.isInteger(node.start_line) ? `${node.path}:${node.start_line}` : node.path;

  return (
    <section data-slot="node-inspector" role="region" aria-labelledby={TITLE_ID}
      class="absolute top-12 left-2 z-10 max-h-[calc(100%-5.5rem)] w-[min(20rem,60%)] min-w-0 overflow-y-auto rounded-lg border border-border bg-panel shadow-lg">
      <div class="flex min-w-0 items-center gap-1 border-b border-border px-1 py-0.5">
        <button type="button" class={HEADER_BUTTON} aria-expanded={open} aria-controls={BODY_ID} onClick={onToggle}>
          <ChevronDown aria-hidden="true" class={'size-3.5 shrink-0 transition-transform' + (open ? '' : ' -rotate-90')} />
          <span id={TITLE_ID} class="shrink-0 font-semibold text-foreground">Node inspector</span>
        </button>
        <span class="min-w-0 flex-1 truncate text-right font-mono text-[11px] text-muted" title={qn}>{name}</span>
        <button type="button" class={CLOSE_BUTTON} aria-label="Close node inspector" title="Clears the selection" onClick={onClose}>
          <X aria-hidden="true" class="size-3.5" />
        </button>
      </div>
      <div id={BODY_ID} hidden={!open} class={open ? 'grid gap-1.5 px-2 py-1.5' : 'hidden'}>
        {payload === null ? (
          failed
            ? <p role="alert" class="text-[11px] text-danger">Blast radius unavailable: {error}</p>
            : <p role="status" class="text-[11px] text-muted">Measuring the blast radius…</p>
        ) : (
          <>
            <p class="flex min-w-0 flex-wrap items-center gap-1">
              <span class={KIND_CHIP}>{kind}</span>
              <span class="min-w-0 truncate font-mono text-xs font-semibold text-foreground" title={qn}>{qn}</span>
            </p>
            <p class="truncate font-mono text-[11px] text-muted" title={location}>{location}</p>
            <dl class={FACTS}>
              <dt class="text-subtle">In</dt><dd class="text-foreground">{count(metrics?.in_degree)}</dd>
              <dt class="text-subtle">Out</dt><dd class="text-foreground">{count(metrics?.out_degree)}</dd>
              <dt class="text-subtle">Ca</dt><dd>{count(metrics?.ca)}</dd>
              <dt class="text-subtle">Ce</dt><dd>{count(metrics?.ce)}</dd>
              <dt class="text-subtle">I</dt>
              <dd title={`I = Ce / (Ca + Ce) · ${coupling.basis}`}>{coupling.text}</dd>
              <dt class="text-subtle">Tested</dt><dd>{tested}</dd>
              <dt class="text-subtle">Reachable tests</dt>
              <dd title="Tests the reverse walk reaches, under the same depth and limit as the dependents">
                {reachedTests}
              </dd>
              <dt class="text-subtle">Cycle</dt>
              <dd>
                {cycle === null
                  ? <span class="text-muted">{metrics === null ? DASH : 'no cycle'}</span>
                  : (
                    <button type="button" class={CYCLE_BADGE} onClick={() => onHighlight(cycle)}
                      title={`scc ${cycle.scc_id} · ${cycle.size === 1 ? 'a self-call' : `${cycle.size} members`} · highlight the radius`}>
                      {cycle.size === 1 ? 'recursive' : `cycle ${cycle.size}`}
                    </button>
                  )}
              </dd>
            </dl>
            <div class="grid gap-1 border-t border-border pt-1.5">
              <p class="text-[11px] text-muted">{hopCaption(page)}</p>
              {shown.length > 0 && (
                <ul class="grid gap-0.5" aria-label="First dependents">
                  {shown.map(row => (
                    <li key={`${row.id}:${row.hop}`} class="min-w-0">
                      <button type="button" class={ROW_BUTTON}
                        title={[row.qn, row.via && `via ${row.via}`, Number.isInteger(row.hop) && `hop ${row.hop}`].filter(Boolean).join(' · ')}
                        onClick={() => onSelect(row)}>
                        <span class="min-w-0 flex-1 truncate">{row.qn}</span>
                        {Number.isInteger(row.hop) && <span class="shrink-0 text-subtle">{`hop ${row.hop}`}</span>}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              {items.length > shown.length && (
                <p class="text-[11px] text-subtle">{`${items.length - shown.length} more on this page`}</p>
              )}
            </div>
            {absence !== null && <p class="text-[11px] text-subtle wrap-anywhere">{absence}</p>}
            <p class="text-[10px] text-subtle">In/Out: every published edge · Ca/Ce: published coupling · I = Ce / (Ca + Ce)</p>
          </>
        )}
      </div>
    </section>
  );
}
