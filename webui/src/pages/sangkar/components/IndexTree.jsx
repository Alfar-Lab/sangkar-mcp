import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { basename, buildDirectoryTree, buildSymbolTree, mergeEntries } from '../helper.ts';

const EXPLORER_PANE = 'flex min-h-0 min-w-0 flex-col gap-2 overflow-y-auto overscroll-contain p-3 [&>*]:shrink-0';
const EXPLORER_LIST = 'min-h-0 flex-1 overflow-auto overscroll-contain rounded-md border border-border bg-control p-1';
const ROW = 'block w-full rounded px-2 py-1 text-start wrap-anywhere hover:bg-hover aria-[current=true]:bg-accent-soft aria-[current=true]:text-accent';
const NEST = 'ms-3 border-s border-border ps-2';

const RESTART = 'Index changed while loading. Restarted from the first page.';
const FILES_EMPTY = Object.freeze({ status: 'loading', entries: [], generation: null, error: '', notice: '' });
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
            <summary class={ROW + ' cursor-pointer list-none text-[13px]'}>{dir.name}/</summary>
            <div class={NEST}>
              <FileNodes node={dir} active={active} onOpen={onOpen} />
            </div>
          </details>
        </li>
      ))}
      {node.files.map(file => (
        <li key={file.path}>
          <button
            type="button"
            class={ROW + ' text-[13px]'}
            aria-current={active === file.path ? 'true' : undefined}
            aria-label={file.path}
            onClick={() => onOpen(file)}
          >
            <span>{basename(file.path)}</span>
            {file.language && <span class="ms-2 text-[11px] text-subtle">{file.language}</span>}
          </button>
        </li>
      ))}
    </ul>
  );
}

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

function FileExplorerComponent({ files, query, onQuery, shownEntries, activeFile, onOpen, retry }) {
  return (
    <section aria-labelledby="index-tree-title" data-slot="file-explorer" class={EXPLORER_PANE}>
      <div class="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-1">
        <h2 id="index-tree-title" class="text-sm font-semibold">Explorer</h2>
        {files.generation && <p class="font-mono text-[11px] text-subtle wrap-anywhere">generation {files.generation}</p>}
      </div>
      {files.status === 'loading' && <p role="status" class="text-[13px] text-muted">Loading indexed files…</p>}
      {files.status === 'missing' && (
        <div role="status" class="grid gap-2 text-[13px] text-muted">
          <p>No published index for this project. Index the repository, then refresh the tree.</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Refresh tree</button>
        </div>
      )}
      {files.status === 'error' && (
        <div role="alert" class="grid gap-1.5 rounded-md border border-danger bg-danger-soft p-2.5 text-[13px] text-danger wrap-anywhere">
          <p>Could not load indexed files: {files.error}</p>
          <button type="button" class="dashboard-control w-fit px-3" onClick={retry}>Retry</button>
        </div>
      )}
      {files.status === 'ready' && files.entries.length === 0 && <p class="text-[13px] text-muted">No indexed files.</p>}
      {files.entries.length > 0 && (
        <>
          <label class="grid gap-1">
            <span class="sr-only">Filter indexed files</span>
            <input
              type="search"
              class="dashboard-control w-full px-2"
              placeholder="Filter indexed files"
              value={query}
              onInput={event => onQuery(event.currentTarget.value)}
            />
          </label>
          <p class="font-mono text-[11px] text-subtle wrap-anywhere">{shownEntries.length} of {files.entries.length} indexed files shown.</p>
          <div tabIndex={0} aria-label="Indexed files" class={EXPLORER_LIST}>
            {shownEntries.length > 0
              ? <FileNodes node={buildDirectoryTree(shownEntries)} active={activeFile} onOpen={onOpen} />
              : <p class="p-2 text-[13px] text-muted">No indexed file matches this filter.</p>}
          </div>
        </>
      )}
      {files.notice && <p role="status" class="rounded-md border border-warning bg-warning-soft p-2.5 text-[13px] text-warning">{files.notice}</p>}
    </section>
  );
}

function SymbolsExplorerComponent({ outline, selectedId, onSelectSymbol }) {
  return (
    <section aria-labelledby="index-symbols-title" data-slot="symbols-explorer" class={EXPLORER_PANE + ' border-t border-border'}>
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

export default function LeftPanelComponent({ project, revision, selected, onSelectSymbol, onGeneration }) {
  const [files, setFiles] = useState(FILES_EMPTY);
  const [outline, setOutline] = useState(OUTLINE_IDLE);
  const [reloads, setReloads] = useState(0);
  const [query, setQuery] = useState('');
  const outlineRef = useRef(null);
  const followed = useRef(null);

  useEffect(() => {
    const controller = new AbortController();
    setFiles(FILES_EMPTY);
    setOutline(OUTLINE_IDLE);
    followed.current = null;
    onGeneration?.(null);
    loadFiles(controller.signal);
    return () => {
      controller.abort();
      outlineRef.current?.abort();
    };
  }, [project.id, revision, reloads]);

  async function loadFiles(signal) {
    const entries = [];
    let after;
    let restarted = false;
    for (;;) {
      let page;
      try {
        page = await fetchTree(project, { after }, signal);
      } catch (error) {
        if (signal.aborted) return;
        if (error.code === 'stale_cursor' && !restarted) {
          restarted = true;
          entries.length = 0;
          after = undefined;
          continue;
        }
        const status = error.code === 'not_indexed' ? 'missing' : 'error';
        setFiles({ ...FILES_EMPTY, status, error: error.message });
        return;
      }
      if (signal.aborted) return;
      entries.push(...page.entries);
      if (page.next === null) {
        setFiles({ ...FILES_EMPTY, status: 'ready', entries, generation: page.generation, notice: restarted ? RESTART : '' });
        onGeneration?.(page.generation);
        return;
      }
      after = page.next;
    }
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

  // A selection made outside the Explorer (a graph node, a neighbour) opens its file once so the Symbols
  // pane shows the same node. It follows each new selection object, not the outline, so browsing to another
  // file afterwards is not forced back — a tree click already has that outline open, which is a no-op here.
  useEffect(() => {
    if (!selected || followed.current === selected) return;
    followed.current = selected;
    if (selected.file && selected.file !== outline.file) openFile({ path: selected.file });
  }, [selected]);

  // Ids arrive as numbers from the tree and may be strings from a trace payload: compare as text.
  const selectedId = selected && outline.file === selected.file ? String(selected.id) : null;
  const retry = () => setReloads(value => value + 1);
  const needle = query.trim().toLowerCase();
  const shownEntries = needle ? files.entries.filter(file => file.path.toLowerCase().includes(needle)) : files.entries;

  return (
    <aside data-slot="left-panel" aria-label="Indexed files and symbols"
      class="grid h-144 min-h-0 min-w-0 grid-rows-2 bg-panel lg:h-auto lg:border-e lg:border-border">
      <FileExplorerComponent files={files} query={query} onQuery={setQuery} shownEntries={shownEntries}
        activeFile={outline.file} onOpen={openFile} retry={retry} />
      <SymbolsExplorerComponent outline={outline} selectedId={selectedId} onSelectSymbol={onSelectSymbol} />
    </aside>
  );
}
