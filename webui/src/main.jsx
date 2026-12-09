import { Activity, Share2 } from 'lucide-preact';
import { render } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import DashboardHeader from './components/DashboardHeader.jsx';
import PasswordGate from './components/PasswordGate.jsx';
import { UNAUTHORIZED_EVENT, api, clearSession, readSession, sessionValid } from './lib/helper.ts';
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

function Workspace() {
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
  // Telemetry owns its own wide container, so the shared 6xl frame would only narrow it.
  const frame = view.id === 'telemetry' ? 'py-6' : 'dashboard-frame py-6';

  return (
    <div class={workspace ? 'lg:flex lg:h-dvh lg:flex-col lg:overflow-clip' : undefined}>
      <DashboardHeader views={views} activeView={view.id} registry={registry} project={project}
        onSelect={selectProject} onRefresh={refreshProjects} />
      <main class={workspace ? 'lg:flex lg:min-h-0 lg:flex-1' : frame}>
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

// Auth state for the whole shell: `probing` asks the server, `locked` shows only the gate, `ready` mounts
// the dashboard. A stored valid session skips the probe; a probe that fails falls through to `ready`, so
// a dashboard with no password configured keeps today's posture (the pages show their own network errors)
// instead of being replaced by a password prompt.
export function App() {
  const [auth, setAuth] = useState(() => (sessionValid(readSession()) ? 'ready' : 'probing'));

  useEffect(() => {
    const onUnauthorized = () => {
      clearSession();
      setAuth('locked');
    };
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
  }, []);

  useEffect(() => {
    if (auth !== 'probing') return undefined;
    const controller = new AbortController();
    api('/session', { signal: controller.signal, unauthenticated: true })
      .then(answer => {
        if (!controller.signal.aborted) setAuth(answer?.required === true ? 'locked' : 'ready');
      })
      .catch(() => {
        if (!controller.signal.aborted) setAuth('ready');
      });
    return () => controller.abort();
  }, [auth]);

  if (auth === 'probing') {
    return (
      <main class="grid min-h-dvh place-items-center px-4 text-sm text-muted">
        <p role="status">Checking this dashboard's access…</p>
      </main>
    );
  }
  if (auth === 'locked') return <PasswordGate onUnlocked={() => setAuth('ready')} />;
  return <Workspace />;
}

const mount = document.getElementById('app');
if (mount) render(<App />, mount);
