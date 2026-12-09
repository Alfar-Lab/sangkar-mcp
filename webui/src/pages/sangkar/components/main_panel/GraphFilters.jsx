import { EDGE_FAMILIES, EDGE_STYLES, GRAPH_PRESETS, presetId } from '../../helper.ts';

// The toolbar's two control rows: presets beside the title, family chips under them. Two exports because
// each row also carries content the other does not — the counter on the first, the census and line-style
// controls on the second.
const PRESET = 'dashboard-tab h-7 min-h-7 px-2 text-xs';
const CHIP = 'dashboard-tab flex h-6 min-h-6 items-center gap-1 px-2 text-[11px]';

// Presets are one click for the four common answers; the chips compose a custom set.
export function GraphPresets({ filter, onChange }) {
  const preset = presetId(filter.families);
  return (
    <div class="flex min-w-0 flex-wrap items-center gap-1" role="group" aria-label="Relation presets">
      {GRAPH_PRESETS.map(option => (
        <button key={option.id} type="button" class={PRESET} aria-pressed={preset === option.id}
          onClick={() => onChange({ ...filter, families: [...option.families] })}>{option.label}</button>
      ))}
    </div>
  );
}

// The chips turn one relation family on or off; a node with none of them is still drawn unless the
// checkbox says otherwise. The swatch previews the canvas's own encoding, a colour and a thickness.
export function GraphFilterChips({ filter, onChange }) {
  const selected = new Set(filter.families);
  const toggle = family => onChange({
    ...filter,
    families: EDGE_FAMILIES.filter(candidate => (candidate === family ? !selected.has(candidate) : selected.has(candidate))),
  });

  return (
    <div class="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1" role="group" aria-label="Edge types">
      {EDGE_FAMILIES.map(family => (
        <button key={family} type="button" class={CHIP} aria-pressed={selected.has(family)}
          onClick={() => toggle(family)}>
          <span aria-hidden="true" class="inline-block w-3"
            style={{ borderTopStyle: 'solid', borderTopWidth: `${EDGE_STYLES[family].width * 1.5}px`, borderTopColor: `var(--color-${EDGE_STYLES[family].token})` }} />
          {family}
        </button>
      ))}
      <label class="ml-1 flex items-center gap-1.5 text-[11px] text-muted">
        <input type="checkbox" class="size-3.5 accent-accent" checked={filter.hideDisconnected}
          onChange={event => onChange({ ...filter, hideDisconnected: event.currentTarget.checked })} />
        Hide disconnected nodes
      </label>
    </div>
  );
}
