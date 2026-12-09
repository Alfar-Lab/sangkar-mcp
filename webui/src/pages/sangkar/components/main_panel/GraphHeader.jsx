import { useEffect, useState } from 'preact/hooks';
import { Activity, CircleHelp, LockKeyhole } from 'lucide-preact';
import { GraphFilterChips, GraphPresets } from './GraphFilters.jsx';

// The region `HealthDrawer.jsx` renders itself as, named here so the toggle can point at it.
const DRAWER_ID = 'health-drawer';
const HELP_ID = 'graph-line-styles';
// Every control on the toolbar wears the filter chrome at toolbar height, so the two rows stay near 70 px.
const HEALTH = 'dashboard-tab flex h-6 min-h-6 items-center gap-1.5 px-2 text-xs';
const HEALTH_OPEN = HEALTH + ' border-border bg-accent-soft text-accent';
const HELP = 'dashboard-tab flex size-6 min-h-6 items-center justify-center';
const number = value => value.toLocaleString('en-US');

export default function GraphHeader({ state, lockMessage, onDismissLock, healthOpen, onHealthToggle, filter, onFilterChange, active }) {
  // The counter pairs what the filter draws with the published graph it was drawn from; until the
  // projection is counted, everything published is drawn.
  const published = { nodes: state.nodes ?? 0, edges: state.edges ?? 0 };
  const shown = active ? { nodes: active.nodes, edges: active.edges } : published;
  const [helpOpen, setHelpOpen] = useState(false);
  // The line-style note is a disclosure, so Escape is its way out, as it is for the health drawer.
  useEffect(() => {
    if (!helpOpen) return undefined;
    const onKeyDown = event => {
      if (event.key !== 'Escape') return;
      setHelpOpen(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [helpOpen]);

  return (
    <header class="relative z-20 grid shrink-0 gap-1.5 border-b border-border bg-panel px-3 py-1.5">
      <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <div class="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <h2 id="project-graph-title" class="shrink-0 text-sm font-semibold">Project graph</h2>
          {state.status === 'ready' && <GraphPresets filter={filter} onChange={onFilterChange} />}
        </div>
        {(state.status === 'ready' || state.status === 'empty') && <p class="ml-auto shrink-0 font-mono text-xs text-muted" aria-live="polite"
          title={`Published graph: ${number(published.nodes)} nodes · ${number(published.edges)} edges`}>{number(shown.nodes)} / {number(published.nodes)} nodes · {number(shown.edges)} / {number(published.edges)} edges</p>}
      </div>
      <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <div class="flex min-w-0 flex-wrap items-center">
          {state.status === 'ready' && <GraphFilterChips filter={filter} onChange={onFilterChange} />}
        </div>
        {/* The census toggle sits on the filter row, and it is drawn whether or not there is a publish to
            filter: an absent index is one of the answers the drawer exists to give. */}
        <div class="flex shrink-0 items-center gap-1">
          <button type="button" class={healthOpen ? HEALTH_OPEN : HEALTH} aria-expanded={healthOpen} aria-controls={DRAWER_ID}
            onClick={onHealthToggle}>
            <Activity aria-hidden="true" class="size-3.5" />Health
          </button>
          <button type="button" class={helpOpen ? HELP + ' border-border bg-accent-soft text-accent' : HELP} aria-expanded={helpOpen}
            aria-controls={HELP_ID} aria-label="Line styles" onClick={() => setHelpOpen(open => !open)}>
            <CircleHelp aria-hidden="true" class="size-3.5" />
          </button>
        </div>
      </div>
      {/* The note hangs off the header, not the button, so a narrow viewport cannot push it off-screen. */}
      {helpOpen && <p id={HELP_ID} class="absolute top-full right-3 z-20 mt-1 w-60 max-w-[calc(100%-1.5rem)] rounded-lg border border-border bg-panel p-2 text-[11px] text-muted shadow-lg">
        Every relation is a solid line: colour and thickness name the family — calls green and thickest, inheritance amber, imports blue, containment grey and thinnest. Each chip at left turns its family on or off. Nodes with more edges in the active filter are larger.
      </p>}
      {lockMessage && <div class="flex items-center gap-2 rounded-lg border border-danger bg-danger-soft p-2 text-sm text-danger" role="alert">
        <LockKeyhole aria-hidden="true" class="size-4 shrink-0" />
        <div class="min-w-0 flex-1 wrap-anywhere"><strong>Index locked</strong><p>{lockMessage}</p></div>
        <button type="button" class="dashboard-control px-2 text-xs" onClick={onDismissLock}>Dismiss</button>
      </div>}
    </header>
  );
}
