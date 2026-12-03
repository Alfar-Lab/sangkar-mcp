import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { basename, buildDirectoryTree, buildSymbolTree, mergeEntries } from '../helper.ts';
import './panels.css';

const RESTART = 'Index changed while loading. Restarted from the first page.';
const FILES_EMPTY = Object.freeze({ status: 'loading', entries: [], next: null, generation: null, error: '', notice: '' });
const OUTLINE_IDLE = Object.freeze({ status: 'idle', file: null, entries: [], generation: null, error: '', notice: '' });

async function fetchTree(project, params, signal) {
  const query = new URLSearchParams(Object.entries(params).filter(([, value]) => value !== undefined)).toString();
  const page = await api(projectPath(project.id, `/tree${query ? `?${query}` : ''}`), { signal });
  if (!page || !Array.isArray(page.entries) || typeof page.generation !== 'string'
    || !(page.next === null || typeof page.next === 'string')) {
    throw new TypeError('Unexpected tree response.');
  }
  return page;
}

function FileNodes({ node, active, onOpen }) {
  return (
    <ul class="grid gap-px">
      {[...node.dirs.values()].map(dir => (
        <li key={dir.path}>
          <details open>
            <summary class="panel-row cursor-pointer list-none">{dir.name}/</summary>
            <div class="panel-nest">
              <FileNodes node={dir} active={active} onOpen={onOpen} />
            </div>
          </details>
        </li>
      ))}
      {node.files.map(file => (
        <li key={file.path}>
          <button
            type="button"
            class="panel-row"
            aria-current={active === file.path ? 'true' : undefined}
            aria-label={file.path}
            onClick={() => onOpen(file)}
          >
            <span>{basename(file.path)}</span>
            {file.language && <span class="panel-kind ml-2 text-[11px]">{file.language}</span>}
          </button>
        </li>
      ))}
    </ul>
  );
}

function SymbolNodes({ nodes, selectedId, onSelect }) {
  return (
    <ul class="grid gap-px">
      {nodes.map(({ symbol, children }) => (
        <li key={symbol.id}>
          <button
            type="button"
            class="panel-row panel-row-mono"
            aria-current={selectedId === symbol.id ? 'true' : undefined}
            title={symbol.qn}
            onClick={() => onSelect(symbol)}
          >
            <span class="panel-kind">{symbol.kind}</span> {symbol.name}
            <span class="panel-kind"> :{symbol.line}</span>
          </button>
          {children.length > 0 && (
            <div class="panel-nest">
              <SymbolNodes nodes={children} selectedId={selectedId} onSelect={onSelect} />
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

export default function IndexTree({ project, revision, selected, onSelectSymbol, onGeneration }) {
  const [files, setFiles] = useState(FILES_EMPTY);
  const [outline, setOutline] = useState(OUTLINE_IDLE);
  const [reloads, setReloads] = useState(0);
  const [query, setQuery] = useState('');
  const pagingRef = useRef(null);
  const outlineRef = useRef(null);

  // Project or index revision change restarts the whole tree. The cleanup aborts this run's load, any
  // "load more" request that replaced it, and any open outline, so stale responses are never applied.
  useEffect(() => {
    const controller = new AbortController();
    pagingRef.current = controller;
    setFiles(FILES_EMPTY);
    setOutline(OUTLINE_IDLE);
    onGeneration?.(null);
    loadFiles(undefined, controller.signal, '');
    return () => {
      controller.abort();
      pagingRef.current?.abort();
      outlineRef.current?.abort();
    };
  }, [project.id, revision, reloads]);

  async function loadFiles(after, signal, notice) {
    try {
      const page = await fetchTree(project, { after }, signal);
      if (signal.aborted) return;
      onGeneration?.(page.generation);
      setFiles(prev => ({
        status: 'ready',
        entries: after === undefined ? page.entries : mergeEntries(prev.entries, page.entries, 'path'),
        next: page.next,
        generation: page.generation,
        error: '',
        notice,
      }));
    } catch (error) {
      if (signal.aborted) return;
      if (error.code === 'stale_cursor' && after !== undefined) {
        setFiles(FILES_EMPTY);
        return loadFiles(undefined, signal, RESTART);
      }
      if (error.code === 'not_indexed') {
        setFiles({ ...FILES_EMPTY, status: 'missing' });
        return;
      }
      setFiles(prev => ({ ...prev, status: prev.entries.length ? 'ready' : 'error', error: error.message }));
    }
  }

  function loadMore() {
    if (files.status !== 'ready' || !files.next) return;
    const controller = new AbortController();
    pagingRef.current?.abort();
    pagingRef.current = controller;
    setFiles(prev => ({ ...prev, status: 'paging', error: '' }));
    loadFiles(files.next, controller.signal, '');
  }

  // Full outline is loaded before rendering, so parent_id links that cross page boundaries resolve.
  // ponytail: symbols of one file are fetched to completion; add lazy per-branch paging if a file has thousands.
  async function loadOutline(path, signal) {
    let after;
    let restarted = false;
    let notice = '';
    let entries = [];
    for (;;) {
      let page;
      try {
        page = await fetchTree(project, { file: path, after }, signal);
      } catch (error) {
        if (signal.aborted) return;
        if (error.code === 'stale_cursor' && !restarted) {
          restarted = true;
          after = undefined;
          entries = [];
          notice = RESTART;
          continue;
        }
        setOutline({ ...OUTLINE_IDLE, status: 'error', file: path, error: error.message });
        return;
      }
      if (signal.aborted) return;
      entries = mergeEntries(entries, page.entries, 'id');
      if (!page.next) {
        setOutline({ status: 'ready', file: path, entries, generation: page.generation, error: '', notice });
        return;
      }
      setOutline({ status: 'loading', file: path, entries, generation: page.generation, error: '', notice });
      after = page.next;
    }
  }

  function openFile(file) {
    outlineRef.current?.abort();
    const controller = new AbortController();
    outlineRef.current = controller;
    setOutline({ ...OUTLINE_IDLE, status: 'loading', file: file.path });
    loadOutline(file.path, controller.signal);
  }

  const selectedId = selected && outline.file === selected.file ? selected.id : null;
  const retry = () => setReloads(value => value + 1);
  // Filter applies to the files loaded so far only; it never queries the daemon.
  const needle = query.trim().toLowerCase();
  const shownEntries = needle ? files.entries.filter(file => file.path.toLowerCase().includes(needle)) : files.entries;

  return (
    <section aria-labelledby="index-tree-title" class="panel panel-explorer min-h-0 lg:h-full">
      <div class="panel-head">
        <h2 id="index-tree-title" class="panel-title">Explorer</h2>
        {files.generation && <p class="panel-meta">generation {files.generation}</p>}
      </div>

      {files.status === 'loading' && <p role="status" class="panel-muted">Loading indexed files…</p>}
      {files.status === 'missing' && (
        <div role="status" class="grid gap-2 panel-muted">
          <p>No published index for this project. Index the repository, then refresh the tree.</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Refresh tree</button>
        </div>
      )}
      {files.status === 'error' && (
        <div role="alert" class="panel-alert panel-alert-danger">
          <p>Could not load indexed files: {files.error}</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Retry</button>
        </div>
      )}
      {files.status === 'ready' && files.entries.length === 0 && <p class="panel-muted">No indexed files.</p>}
      {files.entries.length > 0 && (
        <>
          <label class="grid gap-1">
            <span class="sr-only">Filter loaded files</span>
            <input
              type="search"
              class="dashboard-control w-full px-2"
              placeholder="Filter loaded files"
              value={query}
              onInput={event => setQuery(event.currentTarget.value)}
            />
          </label>
          <p class="panel-meta">{shownEntries.length} of {files.entries.length} loaded files shown{files.next ? ', more available' : ''}.</p>
          <div tabIndex={0} aria-label="Indexed files" class="panel-list panel-list-files">
            {shownEntries.length > 0
              ? <FileNodes node={buildDirectoryTree(shownEntries)} active={outline.file} onOpen={openFile} />
              : <p class="panel-muted p-2">No loaded file matches this filter.</p>}
          </div>
        </>
      )}
      {files.next && (
        <button
          type="button"
          class="dashboard-control w-fit px-3"
          disabled={files.status !== 'ready'}
          onClick={loadMore}
        >
          {files.status === 'paging' ? 'Loading more files…' : 'Load more files'}
        </button>
      )}
      {files.notice && <p role="status" class="panel-alert panel-alert-warning">{files.notice}</p>}
      {files.error && files.entries.length > 0 && (
        <p role="alert" class="panel-alert panel-alert-danger">Could not load more files: {files.error}</p>
      )}

      <div class="panel-section">
        <h3 class="panel-label wrap-anywhere">
          {outline.file ? `Symbols in ${outline.file}` : 'Symbols'}
        </h3>
        {outline.status === 'idle' && <p class="panel-muted">Select a file to list its symbols.</p>}
        {outline.status === 'loading' && (
          <p role="status" class="panel-muted">Loading symbols… {outline.entries.length} loaded</p>
        )}
        {outline.status === 'error' && <p role="alert" class="panel-alert panel-alert-danger">Could not load symbols: {outline.error}</p>}
        {outline.status === 'ready' && outline.entries.length === 0 && <p class="panel-muted">No symbols indexed in this file.</p>}
        {outline.status === 'ready' && outline.entries.length > 0 && (
          <div tabIndex={0} aria-label="Symbols" class="panel-list panel-list-symbols">
            <SymbolNodes
              nodes={buildSymbolTree(outline.entries)}
              selectedId={selectedId}
              onSelect={symbol => onSelectSymbol({ ...symbol, file: outline.file })}
            />
          </div>
        )}
        {outline.notice && <p role="status" class="panel-alert panel-alert-warning">{outline.notice}</p>}
      </div>
    </section>
  );
}
