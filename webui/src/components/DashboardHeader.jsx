import { FolderGit2, RefreshCw, Share2 } from 'lucide-preact';

export default function DashboardHeader({ views, activeView, registry, project, onSelect, onRefresh, children }) {
  const { projects, loading, error } = registry;
  const status = loading
    ? (projects.length ? 'Refreshing registered projects…' : 'Loading registered projects…')
    : (!error && !projects.length ? 'No projects registered. Register a repository, then refresh.' : '');

  return (
    <header class="border-b border-border bg-panel">
      <div class="flex min-h-14 flex-wrap items-center gap-x-5 gap-y-2 px-4 py-2">
        <a href="#sangkar" class="flex shrink-0 items-center gap-2" aria-label="Sangkar home">
          <span class="grid size-8 place-items-center rounded-lg border border-accent-border bg-accent-soft text-accent">
            <Share2 aria-hidden="true" class="size-4" />
          </span>
          <span>
            <span class="flex items-center gap-1.5 text-sm font-semibold leading-tight">
              Sangkar <span class="rounded bg-accent-soft px-1 font-mono text-[10px] text-accent">MCP</span>
            </span>
            <span class="block text-xs text-muted">SQLite Call Graph</span>
          </span>
        </a>

        <div class="order-last flex min-w-0 basis-full gap-2 sm:order-0 sm:max-w-[35rem] sm:flex-1 sm:basis-65">
          <label for="project-select" class="sr-only">Registered project</label>
          <div class="relative min-w-0 flex-1">
            <FolderGit2 aria-hidden="true" class="pointer-events-none absolute top-2.5 left-2.5 size-3.5 text-muted" />
            <select
              id="project-select"
              class="dashboard-control w-full truncate pr-5 pl-8 font-mono text-xs"
              value={project?.id ?? ''}
              title={project?.root}
              disabled={!projects.length}
              onChange={onSelect}
              aria-describedby={project ? 'project-root' : undefined}
            >
              {projects.length ? projects.map(({ id, name, root }) => (
                <option key={id} value={id}>{name} — {root}</option>
              )) : <option value="">No project selected</option>}
            </select>
            {project && <span id="project-root" class="sr-only">{project.root}</span>}
          </div>
          <button
            type="button"
            class="dashboard-control inline-flex shrink-0 items-center gap-1.5 px-2.5 text-xs text-muted hover:bg-hover aria-disabled:cursor-wait"
            aria-label="Refresh projects"
            aria-disabled={loading}
            onClick={onRefresh}
          >
            <RefreshCw aria-hidden="true" class="size-3.5" />
            Refresh
          </button>
        </div>

        <div class="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-2">
          {children}
          <nav aria-label="Dashboard views" class="flex gap-1">
            {views.map(({ id, label, Icon }) => (
              <a
                key={id}
                href={"#" + id}
                aria-current={id === activeView ? 'page' : undefined}
                class="dashboard-tab inline-flex items-center gap-1.5 px-2 text-xs font-medium"
              >
                <Icon aria-hidden="true" class="size-3.5 shrink-0" />
                {label}
              </a>
            ))}
          </nav>
        </div>
      </div>
      <p role="status" class="px-4 text-xs text-muted not-empty:pb-2">{status}</p>
      <p role="alert" class="px-4 text-xs text-danger not-empty:pb-2">
        {error && (projects.length
          ? 'Could not refresh registered projects. Showing the last loaded list.'
          : 'Could not load registered projects. Select Refresh to try again.')}
      </p>
    </header>
  );
}
