import { useState } from 'preact/hooks';
import IndexTree from '../components/IndexTree.jsx';
import SymbolGraph from '../components/SymbolGraph.jsx';
import ToolConsole from '../components/ToolConsole.jsx';

// Page state is scoped to one project. App keys this component by project.id, so a project switch
// remounts it and drops selection, tree state, and in-flight graph requests from the previous project.
//
// Wiring contract for the ToolConsole closing task:
//   - Render <ToolConsole project={project} onIndexed={handleIndexed} /> inside the slot below.
//   - ToolConsole calls onIndexed(projectId) after a successful index run; handleIndexed bumps the
//     tree revision, which refetches the file list and clears any open outline.
export default function Sangkar({ project }) {
  const [revision, setRevision] = useState(0);
  // seq changes on every selection, including re-selecting the same symbol, so SymbolGraph refetches.
  const [selection, setSelection] = useState(null);

  function handleSelect(symbol) {
    setSelection(prev => ({ seq: (prev?.seq ?? 0) + 1, symbol }));
  }

  function handleIndexed(projectId) {
    if (projectId !== project.id) return;
    // The graph was built from the previous generation; drop it with the tree refresh.
    setSelection(null);
    setRevision(value => value + 1);
  }

  return (
    <div class="grid min-w-0 gap-6">
      <div class="grid min-w-0 gap-6 lg:grid-cols-[minmax(16rem,22rem)_minmax(0,1fr)]">
        <IndexTree
          project={project}
          revision={revision}
          selected={selection?.symbol ?? null}
          onSelectSymbol={handleSelect}
        />

        <section aria-labelledby="symbol-graph-title" class="dashboard-surface grid min-w-0 content-start gap-4 p-4">
          <h2 id="symbol-graph-title" class="text-base font-semibold">Relationships</h2>
          {selection === null && <p class="text-sm">Select a symbol to show its one-hop callers and callees.</p>}
          {selection !== null && (
            <SymbolGraph
              key={selection.seq}
              project={project}
              symbol={selection.symbol}
            />
          )}
        </section>
      </div>

      <div data-slot="tool-console" class="min-w-0">
        <ToolConsole project={project} onIndexed={handleIndexed} />
      </div>
    </div>
  );
}
