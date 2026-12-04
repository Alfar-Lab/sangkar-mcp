import { basename, buildDirectoryTree } from '../../helper.ts';

const EXPLORER_PANE = 'flex min-h-0 min-w-0 flex-col gap-2 overflow-y-auto overscroll-contain p-3 [&>*]:shrink-0';
const EXPLORER_LIST = 'min-h-0 flex-1 overflow-auto overscroll-contain rounded-md border border-border bg-control p-1';
const ROW = 'block w-full rounded px-2 py-1 text-start wrap-anywhere hover:bg-hover aria-[current=true]:bg-accent-soft aria-[current=true]:text-accent';
const NEST = 'ms-3 border-s border-border ps-2';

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

export default function FileExplorerComponent({ files, query, onQuery, shownEntries, activeFile, onOpen, retry }) {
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
