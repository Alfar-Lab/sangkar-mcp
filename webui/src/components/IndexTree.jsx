import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../api.js';

const RESTART = 'Index changed while loading. Restarted from the first page.';
const FILES_EMPTY = Object.freeze({ status: 'loading', entries: [], next: null, generation: null, error: '', notice: '' });
const OUTLINE_IDLE = Object.freeze({ status: 'idle', file: null, entries: [], generation: null, error: '', notice: '' });

// Directory nodes from exact graph-relative paths. Input order is kept; directories and files stay separate.
export function buildDirectoryTree(files) {
  const root = { name: '', path: '', dirs: new Map(), files: [] };
  for (const file of files) {
    let node = root;
    for (const part of file.path.split('/').slice(0, -1)) {
      if (!node.dirs.has(part)) {
        node.dirs.set(part, { name: part, path: node.path ? `${node.path}/${part}` : part, dirs: new Map(), files: [] });
      }
      node = node.dirs.get(part);
    }
    node.files.push(file);
  }
  return root;
}

// Nested symbols from parent_id across merged pages. A symbol whose parent is absent, or sits in a
// parent cycle, is shown at top level instead of being dropped.
export function buildSymbolTree(symbols) {
  const byId = new Map(symbols.map(symbol => [symbol.id, symbol]));
  const ordered = [...symbols].sort((a, b) => a.line - b.line || a.id - b.id);
  const children = new Map();
  const roots = [];
  for (const symbol of ordered) {
    const parent = symbol.parent_id;
    if (parent !== null && parent !== symbol.id && byId.has(parent)) {
      if (!children.has(parent)) children.set(parent, []);
      children.get(parent).push(symbol);
    } else {
      roots.push(symbol);
    }
  }
  const seen = new Set();
  const build = symbol => {
    seen.add(symbol.id);
    const nested = [];
    for (const child of children.get(symbol.id) ?? []) {
      if (!seen.has(child.id)) nested.push(build(child));
    }
    return { symbol, children: nested };
  };
  const tree = roots.map(build);
  for (const symbol of ordered) {
    if (!seen.has(symbol.id)) tree.push(build(symbol));
  }
  return tree;
}

function mergeEntries(current, incoming, key) {
  const merged = new Map(current.map(entry => [entry[key], entry]));
  for (const entry of incoming) merged.set(entry[key], entry);
  return [...merged.values()];
}

async function fetchTree(project, params, signal) {
  const query = new URLSearchParams(Object.entries(params).filter(([, value]) => value !== undefined)).toString();
  const page = await api(projectPath(project.id, `/tree${query ? `?${query}` : ''}`), { signal });
  if (!page || !Array.isArray(page.entries) || typeof page.generation !== 'string'
    || !(page.next === null || typeof page.next === 'string')) {
    throw new TypeError('Unexpected tree response.');
  }
  return page;
}

function basename(path) {
  return path.slice(path.lastIndexOf('/') + 1);
}

function FileNodes({ node, active, onOpen }) {
  return (
    <ul class="grid gap-0.5">
      {[...node.dirs.values()].map(dir => (
        <li key={dir.path}>
          <details open>
            <summary class="cursor-pointer rounded px-2 py-1 text-sm wrap-anywhere hover:bg-slate-800">{dir.name}/</summary>
            <div class="ml-3 border-l border-slate-700 pl-2">
              <FileNodes node={dir} active={active} onOpen={onOpen} />
            </div>
          </details>
        </li>
      ))}
      {node.files.map(file => (
        <li key={file.path}>
          <button
            type="button"
            class="w-full rounded px-2 py-1 text-left text-sm hover:bg-slate-800 aria-[current=true]:bg-sky-400/10 aria-[current=true]:text-sky-200"
            aria-current={active === file.path ? 'true' : undefined}
            aria-label={file.path}
            onClick={() => onOpen(file)}
          >
            <span class="wrap-anywhere">{basename(file.path)}</span>
            {file.language && <span class="ml-2 text-xs text-slate-400">{file.language}</span>}
          </button>
        </li>
      ))}
    </ul>
  );
}

function SymbolNodes({ nodes, selectedId, onSelect }) {
  return (
    <ul class="grid gap-0.5">
      {nodes.map(({ symbol, children }) => (
        <li key={symbol.id}>
          <button
            type="button"
            class="w-full rounded px-2 py-1 text-left font-mono text-xs wrap-anywhere hover:bg-slate-800 aria-[current=true]:bg-sky-400/10 aria-[current=true]:text-sky-200"
            aria-current={selectedId === symbol.id ? 'true' : undefined}
            title={symbol.qn}
            onClick={() => onSelect(symbol)}
          >
            <span class="text-slate-400">{symbol.kind}</span> {symbol.name}
            <span class="text-slate-400"> :{symbol.line}</span>
          </button>
          {children.length > 0 && (
            <div class="ml-3 border-l border-slate-700 pl-2">
              <SymbolNodes nodes={children} selectedId={selectedId} onSelect={onSelect} />
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

export default function IndexTree({ project, revision, selected, onSelectSymbol }) {
  const [files, setFiles] = useState(FILES_EMPTY);
  const [outline, setOutline] = useState(OUTLINE_IDLE);
  const [reloads, setReloads] = useState(0);
  const pagingRef = useRef(null);
  const outlineRef = useRef(null);

  // Project or index revision change restarts the whole tree. The cleanup aborts this run's load, any
  // "load more" request that replaced it, and any open outline, so stale responses are never applied.
  useEffect(() => {
    const controller = new AbortController();
    pagingRef.current = controller;
    setFiles(FILES_EMPTY);
    setOutline(OUTLINE_IDLE);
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

  return (
    <section aria-labelledby="index-tree-title" class="dashboard-surface grid min-w-0 content-start gap-4 p-4">
      <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h2 id="index-tree-title" class="text-base font-semibold">Indexed files</h2>
        {files.generation && <p class="font-mono text-xs text-slate-400">generation {files.generation}</p>}
      </div>

      {files.status === 'loading' && <p role="status" class="text-sm">Loading indexed files…</p>}
      {files.status === 'missing' && (
        <div role="status" class="grid gap-2 text-sm">
          <p>No published index for this project. Index the repository, then refresh the tree.</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Refresh tree</button>
        </div>
      )}
      {files.status === 'error' && (
        <div role="alert" class="grid gap-2 text-sm text-rose-300">
          <p>Could not load indexed files: {files.error}</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Retry</button>
        </div>
      )}
      {files.status === 'ready' && files.entries.length === 0 && <p class="text-sm">No indexed files.</p>}
      {files.entries.length > 0 && (
        <div tabIndex={0} aria-label="Indexed files" class="max-h-96 overflow-auto pr-1">
          <FileNodes node={buildDirectoryTree(files.entries)} active={outline.file} onOpen={openFile} />
        </div>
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
      {files.notice && <p role="status" class="text-sm text-amber-200">{files.notice}</p>}
      {files.error && files.entries.length > 0 && (
        <p role="alert" class="text-sm text-rose-300">Could not load more files: {files.error}</p>
      )}

      <div class="grid gap-3 border-t border-slate-700 pt-4">
        <h3 class="text-sm font-semibold wrap-anywhere">
          {outline.file ? `Symbols in ${outline.file}` : 'Symbols'}
        </h3>
        {outline.status === 'idle' && <p class="text-sm">Select a file to list its symbols.</p>}
        {outline.status === 'loading' && (
          <p role="status" class="text-sm">Loading symbols… {outline.entries.length} loaded</p>
        )}
        {outline.status === 'error' && <p role="alert" class="text-sm text-rose-300">Could not load symbols: {outline.error}</p>}
        {outline.status === 'ready' && outline.entries.length === 0 && <p class="text-sm">No symbols indexed in this file.</p>}
        {outline.status === 'ready' && outline.entries.length > 0 && (
          <div tabIndex={0} aria-label="Symbols" class="max-h-96 overflow-auto pr-1">
            <SymbolNodes
              nodes={buildSymbolTree(outline.entries)}
              selectedId={selectedId}
              onSelect={symbol => onSelectSymbol({ ...symbol, file: outline.file })}
            />
          </div>
        )}
        {outline.notice && <p role="status" class="text-sm text-amber-200">{outline.notice}</p>}
      </div>
    </section>
  );
}
