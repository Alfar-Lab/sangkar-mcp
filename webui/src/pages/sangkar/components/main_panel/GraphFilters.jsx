import { EDGE_FAMILIES, GRAPH_PRESETS, presetId } from '../../helper.ts';

// The filter bar asks two questions: which relation families exist, and whether a node with none of them is
// still drawn. Presets are one click for the four common answers; the chips compose a custom set.
export default function GraphFilters({ filter, onChange, active }) {
  const selected = new Set(filter.families);
  const preset = presetId(filter.families);
  const toggle = family => onChange({
    ...filter,
    families: EDGE_FAMILIES.filter(candidate => (candidate === family ? !selected.has(candidate) : selected.has(candidate))),
  });

  return (
    <div class="grid gap-1">
      <div class="flex flex-wrap items-center gap-1" role="group" aria-label="Relation presets">
        {GRAPH_PRESETS.map(option => (
          <button key={option.id} type="button" class="dashboard-tab px-2 text-xs" aria-pressed={preset === option.id}
            onClick={() => onChange({ ...filter, families: [...option.families] })}>{option.label}</button>
        ))}
      </div>
      <div class="flex flex-wrap items-center gap-x-2 gap-y-1" role="group" aria-label="Edge types">
        {EDGE_FAMILIES.map(family => (
          <button key={family} type="button" class="dashboard-tab flex items-center gap-1.5 px-2 text-xs" aria-pressed={selected.has(family)}
            onClick={() => toggle(family)}>
            <span aria-hidden="true" class="inline-block w-3"
              style={{ borderTopStyle: family === 'calls' ? 'solid' : 'dotted', borderTopWidth: '1.5px', borderTopColor: 'currentColor' }} />
            {family}
          </button>
        ))}
        <label class="ml-1 flex items-center gap-1.5 text-[11px] text-muted">
          <input type="checkbox" class="size-3.5 accent-accent" checked={filter.hideDisconnected}
            onChange={event => onChange({ ...filter, hideDisconnected: event.currentTarget.checked })} />
          Hide disconnected nodes
        </label>
      </div>
      {active && <p class="font-mono text-[11px] text-muted" aria-live="polite">
        Showing {active.nodes} of {active.totalNodes} nodes · {active.edges} of {active.totalEdges} edges
      </p>}
    </div>
  );
}
