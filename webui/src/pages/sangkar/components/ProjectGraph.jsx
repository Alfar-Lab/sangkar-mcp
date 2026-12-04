import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { EDGE_FAMILIES, isGraphStats } from '../helper.ts';
import GraphBody from './main_panel/GraphBody.jsx';
import GraphHeader from './main_panel/GraphHeader.jsx';

const EMPTY = { status: 'loading' };
// All Relations with disconnected nodes hidden: every published relation, and nothing that has none of them.
const DEFAULT_FILTER = { families: [...EDGE_FAMILIES], hideDisconnected: true };

export default function MainPanelComponent({ project, symbol, previous, selectionKey, onSelect, onClear, lockMessage, onDismissLock,
  generation, complete, stale: staleIndex }) {
  const [state, setState] = useState(EMPTY);
  const [filter, setFilter] = useState(DEFAULT_FILTER);
  // What the canvas actually draws, reported up so the header counts the filtered graph, not the totals.
  const [active, setActive] = useState(null);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setState(EMPTY);
    setActive(null);
    api(projectPath(project.id, '/graph/stats'), { signal: controller.signal })
      .then(stats => {
        if (controller.signal.aborted) return;
        if (!isGraphStats(stats)) throw new TypeError('Unexpected project graph stats.');
        setState(stats.bounds === null || stats.total_nodes === 0
          ? { status: 'empty', nodes: 0, edges: stats.total_edges }
          : { status: 'ready', generation: stats.generation, bounds: stats.bounds, nodes: stats.total_nodes, edges: stats.total_edges });
      })
      .catch(error => {
        if (!controller.signal.aborted) setState({ status: error.code === 'not_indexed' ? 'missing' : 'error', message: error.message });
      });
    return () => controller.abort();
  }, [project.id, retry]);

  const reload = () => setRetry(value => value + 1);
  // A generation change mid-load means the cached stats are stale. Stop and let the user retry rather than loop.
  const stale = () => setState({ status: 'error', message: 'Graph changed while loading. Retry to reload.' });
  return (
    <section data-slot="main-panel" aria-labelledby="project-graph-title" class="flex min-h-0 min-w-0 flex-col">
      <GraphHeader state={state} symbol={symbol} previous={previous} onSelect={onSelect} onClear={onClear} generation={generation}
        complete={complete} staleIndex={staleIndex} lockMessage={lockMessage} onDismissLock={onDismissLock}
        filter={filter} onFilterChange={setFilter} active={active} />
      <GraphBody state={state} project={project} symbol={symbol} selectionKey={selectionKey} onSelect={onSelect} onStale={stale} onRetry={reload}
        filter={filter} onActive={setActive} />
    </section>
  );
}
