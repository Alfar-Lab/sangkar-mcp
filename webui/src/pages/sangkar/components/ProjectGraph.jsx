import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { isGraphHealth, isOrphanPage } from '../health.ts';
import { EDGE_FAMILIES, isGraphStats } from '../helper.ts';
import GraphBody from './main_panel/GraphBody.jsx';
import GraphHeader from './main_panel/GraphHeader.jsx';
import HealthDrawer from './main_panel/HealthDrawer.jsx';

const EMPTY = { status: 'loading' };
// All Relations with disconnected nodes hidden: every published relation, and nothing that has none of them.
const DEFAULT_FILTER = { families: [...EDGE_FAMILIES], hideDisconnected: true };
// The page size the orphan route is read with, and the quiet a typed needle needs before it is asked.
const ORPHAN_LIMIT = 100;
const QUERY_DEBOUNCE_MS = 250;
// "No census has settled yet". It is deliberately not `null`, which is the generation of a store with
// nothing published — a stamp a settled 409 reply really does belong to.
const UNSETTLED = Symbol('unsettled');

export default function MainPanelComponent({ project, symbol, previous, selectionKey, onSelect, onClear, lockMessage, onDismissLock,
  generation, complete, stale: staleIndex }) {
  const [state, setState] = useState(EMPTY);
  const [filter, setFilter] = useState(DEFAULT_FILTER);
  // What the canvas actually draws, reported up so the header counts the filtered graph, not the totals.
  const [active, setActive] = useState(null);
  const [retry, setRetry] = useState(0);
  // The health drawer: its disclosure, the census it prints, the orphan page it lists, the needle typed
  // into its search and the highlight a row click asks the canvas for. The drawer owns none of it — it
  // is unmounted while closed and fetches nothing itself, so the payload lives here between opens.
  const [healthOpen, setHealthOpen] = useState(false);
  const [health, setHealth] = useState(null);
  const [healthState, setHealthState] = useState('idle');
  const [orphans, setOrphans] = useState(null);
  const [orphansState, setOrphansState] = useState('idle');
  const [failure, setFailure] = useState('');
  const [query, setQuery] = useState('');
  // The request the orphan page is read for: the debounced needle and the offset the server pages by.
  const [search, setSearch] = useState({ q: '', after: 0 });
  // The generation whose census has settled, so the drawer opened again on the same publish asks for
  // nothing — the payload can only change with the generation it was read from.
  const censusFor = useRef(UNSETTLED);
  // The offsets already shown above the current page. The drawer knows the payload's `next` cursor and
  // the first page, so Previous walks back over this instead of restarting the list.
  const trail = useRef({ q: '', offsets: [] });
  // The seq the canvas applies a highlight on; a repeated one would not restart its glide.
  const highlightSeq = useRef(0);
  const [intent, setIntent] = useState(null);
  useEffect(() => {
    const controller = new AbortController();
    setState(EMPTY);
    setActive(null);
    api(projectPath(project.id, '/graph/stats'), { signal: controller.signal })
      .then(stats => {
        if (controller.signal.aborted) return;
        if (!isGraphStats(stats)) throw new TypeError('Unexpected project graph stats.');
        setState(stats.bounds === null || stats.total_nodes === 0
          ? { status: 'empty', nodes: 0, edges: stats.total_edges }
          : { status: 'ready', generation: stats.generation, bounds: stats.bounds, nodes: stats.total_nodes, edges: stats.total_edges });
      })
      .catch(error => {
        if (!controller.signal.aborted) setState({ status: error.code === 'not_indexed' ? 'missing' : 'error', message: error.message });
      });
    return () => controller.abort();
  }, [project.id, retry]);

  const reload = () => setRetry(value => value + 1);
  // A generation change mid-load means the cached stats are stale. Stop and let the user retry rather than loop.
  const stale = () => setState({ status: 'error', message: 'Graph changed while loading. Retry to reload.' });

  // The generation the canvas draws. The census describes that publish, so it is this string — not the
  // page's badge — that decides whether a held payload still belongs on screen.
  const published = state.status === 'ready' ? state.generation : null;

  // The census: fetched the first time the drawer opens, and again whenever the publish under it moves
  // while it is open. One controller per request, so a superseded reply cannot land; the guard on the
  // settled generation is what keeps a tab switch, a re-render and a reopen from asking again. A
  // failure is never settled, so opening the drawer again retries it — that is the retry action.
  useEffect(() => {
    if (!healthOpen) return undefined;
    if (censusFor.current === published) return undefined;
    // A failed stats read blanks the generation without a new publish behind it: the census held for
    // the last one is still the last published graph, so it is not asked for again.
    if (published === null && censusFor.current !== UNSETTLED) return undefined;
    const controller = new AbortController();
    setHealthState('loading');
    api(projectPath(project.id, '/graph/health'), { signal: controller.signal })
      .then(payload => {
        if (controller.signal.aborted) return;
        if (!isGraphHealth(payload)) throw new TypeError('Unexpected project graph health.');
        // A publish that landed between the stats read and this one: the canvas still draws `published`,
        // so this census is dropped rather than mixed with it. The move it describes refetches it anyway.
        if (published !== null && payload.generation !== published) {
          setHealth(null);
          setFailure('Graph changed while loading — reopen to retry');
          setHealthState('error');
          return;
        }
        censusFor.current = published;
        setHealth(payload);
        setHealthState('ready');
      })
      .catch(error => {
        if (controller.signal.aborted) return;
        // `not_indexed` is the store's "no generation published yet", which is a state the drawer already
        // has the sentence for and which the next publish will move. Any other failure keeps its message.
        const missing = error.code === 'not_indexed';
        if (missing) censusFor.current = published;
        setHealth(null);
        setFailure(missing ? 'No published index for this project.' : error.message);
        setHealthState(missing ? 'missing' : 'error');
      });
    return () => controller.abort();
  }, [project.id, healthOpen, published]);

  // One orphan page per (debounced needle, offset), asked only while the drawer is open. A new page or a
  // new needle aborts the reply the previous request would have landed, so the list never mixes two.
  useEffect(() => {
    if (!healthOpen) return undefined;
    const controller = new AbortController();
    setOrphansState('loading');
    const params = new URLSearchParams({ limit: String(ORPHAN_LIMIT), after: String(search.after) });
    // An empty `q` is not "no filter": it is an empty query value, which the API refuses as
    // `400 invalid_argument`. The parameter is sent only when there is a needle to match.
    if (search.q !== '') params.set('q', search.q);
    api(projectPath(project.id, `/graph/health/orphans?${params}`), { signal: controller.signal })
      .then(page => {
        if (controller.signal.aborted) return;
        if (!isOrphanPage(page)) throw new TypeError('Unexpected orphan candidates.');
        // The page names the generation it was filtered in. A list from another publish is no better
        // than no list: it is dropped, and the stats read that follows that publish asks for it again.
        if (published !== null && page.generation !== published) {
          setOrphans(null);
          setFailure('Graph changed while loading — reopen to retry');
          setOrphansState('error');
          return;
        }
        setOrphans(page);
        setOrphansState('ready');
      })
      .catch(error => {
        if (controller.signal.aborted) return;
        const missing = error.code === 'not_indexed';
        if (missing) setFailure('No published index for this project.');
        setOrphans(null);
        setOrphansState(missing ? 'missing' : 'error');
      });
    return () => controller.abort();
  }, [project.id, healthOpen, published, search]);

  // The typed needle reaches the route only after a quiet 250 ms, and a needle that actually moved
  // restarts the list at the first page: the state is replaced, never carried, so a page from the
  // previous needle cannot be shown under the new one.
  useEffect(() => {
    const timer = setTimeout(() => {
      const q = query.trim();
      setSearch(current => (current.q === q ? current : { q, after: 0 }));
    }, QUERY_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [query]);

  // The drawer is a disclosure over the canvas, so Escape is its way out: it closes the drawer and drops
  // the highlight this page asked for. The canvas keeps its own focus and radius, as its own Escape does.
  useEffect(() => {
    if (!healthOpen) return undefined;
    const onKeyDown = event => {
      if (event.key !== 'Escape') return;
      setHealthOpen(false);
      setIntent(null);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [healthOpen]);

  // A drawer row asks for the highlight the drawer already named: the ids it listed, its label, and a
  // new seq. Nothing here fetches — the canvas highlights what it has already drawn.
  function highlight(request) {
    const ids = Array.isArray(request?.ids) ? request.ids.map(String) : [];
    if (ids.length === 0) return;
    highlightSeq.current += 1;
    setIntent({ seq: highlightSeq.current, kind: request.kind, ids, label: request.label });
  }

  // `next` is the offset the payload pages forward to, `null` is the drawer's Previous. The trail is
  // keyed by the needle it was built under, so a page from the previous result list is never revisited.
  function pageOrphans(cursor) {
    const offsets = trail.current.q === search.q ? trail.current.offsets : [];
    if (cursor === null) {
      const after = offsets.pop();
      trail.current = { q: search.q, offsets };
      if (after === undefined) return;
      setSearch(current => ({ ...current, after }));
      return;
    }
    const after = Number(cursor);
    if (!Number.isInteger(after) || after < 0) return;
    offsets.push(search.after);
    trail.current = { q: search.q, offsets };
    setSearch(current => ({ ...current, after }));
  }

  return (
    <section data-slot="main-panel" aria-labelledby="project-graph-title" class="flex min-h-0 min-w-0 flex-col">
      <GraphHeader state={state} symbol={symbol} previous={previous} onSelect={onSelect} onClear={onClear} generation={generation}
        complete={complete} staleIndex={staleIndex} lockMessage={lockMessage} onDismissLock={onDismissLock}
        healthOpen={healthOpen} onHealthToggle={() => setHealthOpen(open => !open)}
        filter={filter} onFilterChange={setFilter} active={active} />
      {/* The drawer is a sibling of the canvas and shares its box, so it covers the graph and not the
          header that toggles it. It is mounted only while open; the payload and the page stay here. */}
      <div class="relative flex min-h-[clamp(16rem,56dvh,46rem)] min-w-0 flex-1 flex-col lg:min-h-0">
        <GraphBody state={state} project={project} symbol={symbol} selectionKey={selectionKey} intent={intent}
          onSelect={onSelect} onClear={onClear} onStale={stale} onRetry={reload} filter={filter} onActive={setActive} />
        {healthOpen && <HealthDrawer open health={health} state={healthState} error={failure} orphans={orphans}
          orphansState={orphansState} query={query} onQuery={setQuery} onPage={pageOrphans} onSelect={onSelect}
          onHighlight={highlight} onClose={() => setHealthOpen(false)} />}
      </div>
    </section>
  );
}
