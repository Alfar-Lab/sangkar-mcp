import { useEffect, useRef } from 'preact/hooks';
import { buildSymbolTree } from '../../helper.ts';

const EXPLORER_PANE = 'flex min-h-0 min-w-0 flex-col gap-2 overflow-y-auto overscroll-contain p-3 [&>*]:shrink-0 border-t border-border';
const EXPLORER_LIST = 'min-h-0 flex-1 overflow-auto overscroll-contain rounded-md border border-border bg-control p-1';
const ROW = 'block w-full rounded px-2 py-1 text-start wrap-anywhere hover:bg-hover aria-[current=true]:bg-accent-soft aria-[current=true]:text-accent';
const NEST = 'ms-3 border-s border-border ps-2';

function SymbolNodes({ nodes, selectedId, onSelect }) {
  const list = useRef(null);
  // A selection can arrive from the graph or a neighbour, so the row can mount below the fold.
  useEffect(() => {
    list.current?.querySelector('[aria-current="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [selectedId]);
  return (
    <ul ref={list} class="grid gap-px">
      {nodes.map(({ symbol, children }) => (
        <li key={symbol.id}>
          <button
            type="button"
            class={ROW + ' font-mono text-xs'}
            aria-current={selectedId === String(symbol.id) ? 'true' : undefined}
            title={symbol.qn}
            onClick={() => onSelect(symbol)}
          >
            <span class="text-subtle">{symbol.kind}</span> {symbol.name}
            <span class="text-subtle"> :{symbol.line}</span>
          </button>
          {children.length > 0 && (
            <div class={NEST}>
              <SymbolNodes nodes={children} selectedId={selectedId} onSelect={onSelect} />
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

export default function SymbolsExplorerComponent({ outline, selectedId, onSelectSymbol }) {
  return (
    <section aria-labelledby="index-symbols-title" data-slot="symbols-explorer" class={EXPLORER_PANE}>
      <h3 id="index-symbols-title" class="text-[13px] font-semibold wrap-anywhere">
        {outline.file ? `Symbols in ${outline.file}` : 'Symbols'}
      </h3>
      {outline.status === 'idle' && <p class="text-[13px] text-muted">Select a file to list its symbols.</p>}
      {outline.status === 'loading' && (
        <p role="status" class="text-[13px] text-muted">Loading symbols… {outline.entries.length} loaded</p>
      )}
      {outline.status === 'error' && <p role="alert" class="grid gap-1.5 rounded-md border border-danger bg-danger-soft p-2.5 text-[13px] text-danger wrap-anywhere">Could not load symbols: {outline.error}</p>}
      {outline.status === 'ready' && outline.entries.length === 0 && <p class="text-[13px] text-muted">No symbols indexed in this file.</p>}
      {outline.status === 'ready' && outline.entries.length > 0 && (
        <div tabIndex={0} aria-label="Symbols" class={EXPLORER_LIST}>
          <SymbolNodes
            nodes={buildSymbolTree(outline.entries)}
            selectedId={selectedId}
            onSelect={symbol => onSelectSymbol({ ...symbol, file: outline.file })}
          />
        </div>
      )}
      {outline.notice && <p role="status" class="rounded-md border border-warning bg-warning-soft p-2.5 text-[13px] text-warning">{outline.notice}</p>}
    </section>
  );
}
