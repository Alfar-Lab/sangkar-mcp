import { Activity, Share2 } from 'lucide-preact';
import { render } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import DashboardHeader from './components/DashboardHeader.jsx';
import { api } from './lib/helper.ts';
import Sangkar from './pages/sangkar/sangkar.jsx';
import Telemetry from './pages/telemetry/telemetry.jsx';
import './style.css';

const views = [
  { id: 'sangkar', label: 'Sangkar', Icon: Share2 },
  { id: 'telemetry', label: 'Telemetry', Icon: Activity },
];

function currentView() {
  return views.find(({ id }) => window.location.hash === '#' + id) ?? views[0];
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
  const sangkar = view.id === 'sangkar';
  const workspace = sangkar && project;

  return (
    <div class={workspace ? 'lg:flex lg:h-dvh lg:flex-col lg:overflow-clip' : undefined}>
      <DashboardHeader views={views} activeView={view.id} registry={registry} project={project}
        onSelect={selectProject} onRefresh={refreshProjects} />
      <main class={workspace ? 'lg:flex lg:min-h-0 lg:flex-1' : 'dashboard-frame py-6'}>
        {!project ? (
          <><h1 class="mb-3 text-xl font-semibold">{view.label}</h1><p class="text-muted">No project selected.</p></>
        ) : sangkar ? (
          <Sangkar key={project.id} project={project} />
        ) : (
          <Telemetry key={project.id} project={project} />
        )}
      </main>
    </div>
  );
}

const mount = document.getElementById('app');
if (mount) render(<App />, mount);
