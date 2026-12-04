import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { mergeEntries } from '../helper.ts';
import FileExplorerComponent from './left_panel/FileExplorer.jsx';
import SymbolsExplorerComponent from './left_panel/SymbolsExplorer.jsx';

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
