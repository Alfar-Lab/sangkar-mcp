import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../../lib/helper.ts';
import LeftPanelComponent from './components/IndexTree.jsx';
import MainPanelComponent from './components/ProjectGraph.jsx';
import NodeRelationshipComponent from './components/right_panel/RelationshipGraph.jsx';
import ToolWorkbenchComponent from './components/right_panel/ToolConsole.jsx';

function RightPanelComponent({ children }) {
  return (
    <aside data-slot="right-panel" aria-label="Graph tools and relationships"
      class="grid min-h-0 min-w-0 grid-rows-[repeat(2,30rem)] bg-panel lg:grid-rows-2 lg:border-s lg:border-border">
      {children}
    </aside>
  );
}

// App keys the page by project so requests and selection cannot cross projects.
export default function BasePanel({ project }) {
  const [revision, setRevision] = useState(0);
  const [selection, setSelection] = useState(null);
  const [mode, setMode] = useState('graph');
  const [lockMessage, setLockMessage] = useState(null);
  const [requestedTool, setRequestedTool] = useState(null);
  const [generation, setGeneration] = useState(null);
  const [status, setStatus] = useState(null);

  const currentStatus = status?.read_status?.generation === generation ? status : null;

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
    <div data-slot="base-panel" class="grid min-w-0 lg:min-h-0 lg:flex-1 lg:grid-cols-[20%_minmax(0,1fr)_20%] lg:grid-rows-1">
      <h1 class="sr-only">Sangkar</h1>
      <LeftPanelComponent
        project={project}
        revision={revision}
        selected={selection?.symbol ?? null}
        onSelectSymbol={handleSelect}
        onGeneration={setGeneration}
      />
      <MainPanelComponent
        key={revision}
        generation={generation}
        complete={currentStatus?.coverage?.complete}
        stale={currentStatus?.read_status?.stale}
        selectionKey={selection?.seq ?? 0}
        project={project}
        lockMessage={lockMessage}
        onDismissLock={() => setLockMessage(null)}
        symbol={selection?.symbol}
        previous={selection?.previous}
        onSelect={handleSelect}
        onClear={() => setSelection(null)}
      />
      <RightPanelComponent>
        <ToolWorkbenchComponent project={project} onIndexed={handleIndexed} requestedTool={requestedTool} onIndexLock={setLockMessage} />
        <NodeRelationshipComponent
          project={project}
          selectionKey={selection?.seq ?? 0}
          symbol={selection?.symbol}
          mode={mode}
          onMode={setMode}
          onSelect={handleSelect}
          onImpact={symbol => setRequestedTool(prev => ({ name: 'impact', symbol, seq: (prev?.seq ?? 0) + 1 }))}
        />
      </RightPanelComponent>
    </div>
  );
}
