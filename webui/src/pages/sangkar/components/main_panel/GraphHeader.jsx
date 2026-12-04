import { LockKeyhole } from 'lucide-preact';
import { GRAPH_KINDS, symbolName } from '../../helper.ts';
import GraphFilters from './GraphFilters.jsx';

const COLORS = [...GRAPH_KINDS, 'other'];

export default function GraphHeader({ state, symbol, previous, onSelect, onClear, generation, complete, staleIndex, lockMessage, onDismissLock,
  filter, onFilterChange, active }) {
  // The counter reads the filtered graph; until the projection is counted, the stats totals stand in.
  const totals = { nodes: state.nodes ?? 0, edges: state.edges ?? 0 };
  const shown = active ? { nodes: active.nodes, edges: active.edges } : totals;
  return (
    <header class="grid shrink-0 gap-2 border-b border-border bg-panel px-3 py-2">
      <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h2 id="project-graph-title" class="text-sm font-semibold">Project graph</h2>
        {(state.status === 'ready' || state.status === 'empty') && <p class="font-mono text-xs text-muted"
          title={`Published graph: ${totals.nodes} nodes · ${totals.edges} edges`}>{shown.nodes} nodes · {shown.edges} edges</p>}
      </div>
      {state.status === 'ready' && <>
        <GraphFilters filter={filter} onChange={onFilterChange} active={active} />
        <ul class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-muted" aria-label="Node types">
          {COLORS.map(kind => (
            <li key={kind} class="flex items-center gap-1.5">
              <span aria-hidden="true" class="size-2 rounded-full" style={{ backgroundColor: 'var(--color-node-' + kind + ')' }} />{kind}
            </li>
          ))}
        </ul>
        <p class="font-mono text-xs text-muted">Solid lines are calls; dotted lines are containment, inheritance and imports — filter them above.</p>
      </>}
      <div class="flex min-w-0 flex-wrap items-center justify-between gap-2">
        <div class="flex min-w-0 items-center gap-2 font-mono text-xs text-muted">
          {previous && <><button type="button" class="max-w-[40%] truncate hover:text-accent" onClick={() => onSelect(previous)}>{symbolName(previous)}</button><span aria-hidden="true">›</span></>}
          <span class="truncate rounded bg-accent-soft px-2 py-1 text-accent">{symbol ? symbolName(symbol) : 'Project overview'}</span>
          {symbol && <button type="button" class="dashboard-tab shrink-0 px-2 text-xs" onClick={onClear}>Clear focus</button>}
        </div>
        {generation && <div class="flex min-w-0 flex-wrap gap-1 font-mono text-[11px]" role="group" aria-label="Graph status">
          <span class="rounded border border-border bg-control px-2 py-1 text-muted wrap-anywhere">
            Gen <span class="text-accent">{generation}</span>
          </span>
          {typeof complete === 'boolean' && <span class={'rounded border border-border px-2 py-1 ' + (complete ? 'bg-accent-soft text-accent' : 'bg-warning-soft text-warning')}>
            Coverage: {complete ? 'complete' : 'partial'}
          </span>}
          {staleIndex && <span class="rounded border border-border bg-warning-soft px-2 py-1 text-warning">Stale index</span>}
        </div>}
      </div>
      {lockMessage && <div class="flex items-center gap-2 rounded-lg border border-danger bg-danger-soft p-2 text-sm text-danger" role="alert">
        <LockKeyhole aria-hidden="true" class="size-4 shrink-0" />
        <div class="min-w-0 flex-1 wrap-anywhere"><strong>Index locked</strong><p>{lockMessage}</p></div>
        <button type="button" class="dashboard-control px-2 text-xs" onClick={onDismissLock}>Dismiss</button>
      </div>}
    </header>
  );
}
