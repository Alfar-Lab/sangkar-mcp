import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../../lib/helper.ts';
import IndexTree from './components/IndexTree.jsx';
import RelationshipGraph from './components/RelationshipGraph.jsx';
import SymbolGraph from './components/SymbolGraph.jsx';
import ToolConsole from './components/ToolConsole.jsx';
import './sangkar.css';

// App keys the page by project so requests and selection cannot cross projects.
export default function Sangkar({ project, onGraphInfo }) {
  const [revision, setRevision] = useState(0);
  const [selection, setSelection] = useState(null);
  const [mode, setMode] = useState('graph');
  const [lockMessage, setLockMessage] = useState(null);
  const [requestedTool, setRequestedTool] = useState(null);
  const [generation, setGeneration] = useState(null);
  const [status, setStatus] = useState(null);

  useEffect(() => {
    const current = status?.read_status?.generation === generation ? status : null;
    onGraphInfo({ projectId: project.id, generation, complete: current?.coverage?.complete, stale: current?.read_status?.stale });
    return () => onGraphInfo(null);
  }, [project.id, generation, status, onGraphInfo]);

  function handleSelect(symbol) {
    setSelection(prev => ({ seq: (prev?.seq ?? 0) + 1, symbol, previous: prev?.symbol }));
  }

  // Project-wide badges must not use a status result filtered by Workbench arguments.
  useEffect(() => {
    if (!generation) return;
    const controller = new AbortController();
    api(projectPath(project.id, '/tools/status'), {
      method: 'POST', body: {}, signal: controller.signal,
    }).then(answer => {
      if (!controller.signal.aborted) setStatus(answer?.envelope ?? null);
    }).catch(() => { /* Optional chrome; the workbench reports errors for explicit runs. */ });
    return () => controller.abort();
  }, [project.id, generation]);

  function handleIndexed(projectId) {
    if (projectId !== project.id) return;
    setSelection(null);
    setStatus(null);
    setLockMessage(null);
    setRevision(value => value + 1);
  }

  return (
    <div class="sangkar-workspace">
      <h1 class="sr-only">Sangkar</h1>
      <IndexTree
        project={project}
        revision={revision}
        selected={selection?.symbol ?? null}
        onSelectSymbol={handleSelect}
        onGeneration={setGeneration}
      />
      <SymbolGraph
        revision={revision}
        selectionKey={selection?.seq ?? 0}
        project={project}
        lockMessage={lockMessage}
        onDismissLock={() => setLockMessage(null)}
        symbol={selection?.symbol}
        previous={selection?.previous}
        onSelect={handleSelect}
        onClear={() => setSelection(null)}
      />
      <div data-slot="right-panel">
        <div data-slot="tool-console" class="min-w-0">
          <ToolConsole project={project} onIndexed={handleIndexed} requestedTool={requestedTool} onIndexLock={setLockMessage} />
        </div>
        <RelationshipGraph
          project={project}
          selectionKey={selection?.seq ?? 0}
          symbol={selection?.symbol}
          mode={mode}
          onMode={setMode}
          onSelect={handleSelect}
          onImpact={symbol => setRequestedTool(prev => ({ name: 'impact', symbol, seq: (prev?.seq ?? 0) + 1 }))}
        />
      </div>
    </div>
  );
}
