import { Activity, FolderGit2, Network, RefreshCw } from 'lucide-preact';
import { render } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { api } from './api.js';
import Telemetry from './pages/Telemetry.jsx';
import Sangkar from './pages/Sangkar.jsx';
import './style.css';

const views = [
  { id: 'telemetry', label: 'Telemetry', Icon: Activity, Page: Telemetry },
  { id: 'sangkar', label: 'Sangkar', Icon: Network, Page: Sangkar },
];

function currentView() {
  return views.find(({ id }) => window.location.hash === `#${id}`) ?? views[0];
}

function ProjectSelector({ projects, project, loading, error, onSelect, onRefresh }) {
  const status = loading
    ? (projects.length ? 'Refreshing registered projects…' : 'Loading registered projects…')
    : (!error && !projects.length ? 'No projects registered. Register a repository, then refresh.' : '');

  return (
    <div class="dashboard-surface mt-6 p-4 sm:px-5">
      <label for="project-select" class="mb-2 flex items-center gap-2 text-sm font-semibold">
        <FolderGit2 aria-hidden="true" class="size-4 text-sky-300" />
        Registered project
      </label>
      <div class="grid grid-cols-[minmax(0,1fr)_auto] gap-2 sm:gap-3">
        <select
          id="project-select"
          class="dashboard-control w-full min-w-0 px-2 sm:px-3"
          value={project?.id ?? ''}
          disabled={!projects.length}
          onChange={onSelect}
          aria-describedby={project ? 'project-root' : undefined}
        >
          {projects.length ? projects.map(({ id, name, root }) => (
            <option key={id} value={id}>{name} — {root}</option>
          )) : <option value="">No project selected</option>}
        </select>
        <button
          type="button"
          class="dashboard-control inline-flex items-center gap-2 px-3 hover:bg-slate-800 aria-disabled:cursor-wait aria-disabled:text-slate-400"
          aria-label="Refresh projects"
          aria-disabled={loading}
          onClick={onRefresh}
        >
          <RefreshCw aria-hidden="true" class="size-4" />
          Refresh
        </button>
      </div>
      {project && (
        <p id="project-root" class="mt-2 font-mono text-xs wrap-anywhere text-slate-300">{project.root}</p>
      )}
      <p role="status" class="text-sm text-slate-300 not-empty:mt-2">{status}</p>
      <p role="alert" class="text-sm text-rose-300 not-empty:mt-2">
        {error && (projects.length
          ? 'Could not refresh registered projects. Showing the last loaded list.'
          : 'Could not load registered projects. Select Refresh to try again.')}
      </p>
    </div>
  );
}

export function App() {
  const [view, setView] = useState(currentView);
  const [revision, setRevision] = useState(0);
  const [registry, setRegistry] = useState({ projects: [], selectedId: null, loading: true, error: false });

  useEffect(() => {
    const onHashChange = () => setView(currentView());
    window.addEventListener('hashchange', onHashChange);
    onHashChange();
    return () => window.removeEventListener('hashchange', onHashChange);
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    api('/projects', { signal: controller.signal }).then(({ projects }) => {
      if (controller.signal.aborted) return;
      if (!Array.isArray(projects) || !projects.every(project =>
        typeof project?.id === 'string' && project.id &&
        typeof project.name === 'string' && typeof project.root === 'string'
      )) {
        throw new Error('Invalid project list');
      }
      setRegistry(({ selectedId }) => ({
        projects,
        selectedId: projects.some(({ id }) => id === selectedId) ? selectedId : (projects[0]?.id ?? null),
        loading: false,
        error: false,
      }));
    }).catch(() => {
      if (!controller.signal.aborted) {
        setRegistry(previous => ({ ...previous, loading: false, error: true }));
      }
    });
    return () => controller.abort();
  }, [revision]);

  function refreshProjects() {
    if (registry.loading) return;
    setRegistry(previous => ({ ...previous, loading: true, error: false }));
    setRevision(previous => previous + 1);
  }

  function selectProject(event) {
    const selectedId = event.currentTarget.value;
    setRegistry(previous => ({ ...previous, selectedId }));
  }

  const project = registry.projects.find(({ id }) => id === registry.selectedId);
  const { label, Page } = view;

  return (
    <>
      <header class="border-b border-slate-700 bg-slate-900">
        <div class="dashboard-frame flex flex-col gap-3 py-3 sm:flex-row sm:items-center sm:justify-between">
          <div class="flex items-center gap-3">
            <span class="grid size-9 shrink-0 place-items-center rounded-md border border-sky-400/40 bg-sky-400/10">
              <Network aria-hidden="true" class="size-5 text-sky-300" />
            </span>
            <p class="text-lg font-semibold tracking-tight">Sangkar WebUI</p>
          </div>
          <nav aria-label="Dashboard views" class="flex gap-2">
            {views.map(({ id, label, Icon }) => (
              <a
                key={id}
                href={`#${id}`}
                aria-current={id === view.id ? 'page' : undefined}
                class="dashboard-tab inline-flex flex-1 items-center justify-center gap-2 px-3 text-sm font-medium"
              >
                <Icon aria-hidden="true" class="size-4 shrink-0" />
                {label}
              </a>
            ))}
          </nav>
        </div>
      </header>
      <div class="dashboard-frame">
        <ProjectSelector
          projects={registry.projects}
          project={project}
          loading={registry.loading}
          error={registry.error}
          onSelect={selectProject}
          onRefresh={refreshProjects}
        />
        <main class="mt-7 pb-8">
          <h1 class="mb-3 text-2xl font-semibold tracking-tight">{label}</h1>
          <div class="dashboard-surface p-4 text-slate-300 sm:p-5">
            {project ? <Page key={project.id} project={project} /> : <p>No project selected.</p>}
          </div>
        </main>
      </div>
    </>
  );
}

const mount = document.getElementById('app');
if (mount) render(<App />, mount);
