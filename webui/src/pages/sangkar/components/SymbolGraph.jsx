import { LockKeyhole } from 'lucide-preact';
import { symbolName } from '../helper.ts';
import ProjectGraph from './ProjectGraph.jsx';

// The overview canvas; the one-hop detail for the focused symbol lives in the right column.
export default function SymbolGraph({ project, revision, selectionKey, symbol, previous, onSelect, onClear, lockMessage, onDismissLock }) {
  return (
    <section aria-labelledby="symbol-graph-title" class="graph-panel">
      <div class="graph-toolbar">
        <h2 id="symbol-graph-title" class="sr-only">Symbol graph</h2>
        <div class="flex min-w-0 items-center gap-2 font-mono text-xs text-muted">
          {previous && <><button type="button" class="max-w-[40%] truncate hover:text-accent" onClick={() => onSelect(previous)}>{symbolName(previous)}</button><span aria-hidden="true">›</span></>}
          <span class="truncate rounded bg-accent-soft px-2 py-1 text-accent">{symbol ? symbolName(symbol) : 'Project overview'}</span>
        </div>
        {symbol && <div class="flex flex-wrap gap-1">
          <button type="button" class="dashboard-tab graph-view" onClick={onClear}>Clear focus</button>
        </div>}
      </div>
      <div class="graph-body">
        {lockMessage && (
          <div class="graph-lock" role="alert">
            <LockKeyhole aria-hidden="true" class="size-4 shrink-0" />
            <div class="min-w-0 flex-1 wrap-anywhere"><strong>Index locked</strong><p>{lockMessage}</p></div>
            <button type="button" class="dashboard-control px-2 text-xs" onClick={onDismissLock}>Dismiss</button>
          </div>
        )}
        <ProjectGraph key={revision} project={project} selected={symbol} selectionKey={selectionKey}
          onSelect={onSelect} />
      </div>
    </section>
  );
}
