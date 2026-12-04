import { LockKeyhole, Maximize, Minus, Plus } from 'lucide-preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import {
  GRAPH_DEBOUNCE_MS, GRAPH_KINDS, GRAPH_MAX_ZOOM, GRAPH_VIEWPORT_LIMIT, fitCamera, focusCamera, glideCamera, graphLabel, placeLabel,
  graphSymbol, hitNode, hopSegments, isGraphNeighbors, isGraphStats, isGraphViewport, symbolName, toScreen, viewRect, zoomAt,
} from '../helper.ts';

const COLORS = [...GRAPH_KINDS, 'other'];
const EMPTY = { status: 'loading' };
const ZOOM_STEP = 1.6;
const MIN_ZOOM = 0.25; // Fraction of the fit zoom.
const NODE_RADIUS = 4;
const HIT_RADIUS = 8;
const LABEL_LIMIT = 400;
const EDGE_ALPHA = 0.5;
// Containment, inheritance and imports are the skeleton of a cluster, so they are drawn fainter and
// dotted under the solid calls: a file and its symbols connect even when nothing calls across them.
const STRUCTURE_ALPHA = 0.22;
const STRUCTURE_DASH = [2, 3];
const WHEEL_ZOOM_RATE = 0.0015; // Per pixel of wheel delta; a 100 px notch is about 16%.
const DRAG_THRESHOLD = 4;
// Long enough to read as a move, short enough not to lag behind a click.
const FOCUS_GLIDE_MS = 320;
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const kindOf = node => (GRAPH_KINDS.includes(node.kind) ? node.kind : 'other');
// Reading order, so Arrow keys walk nodes predictably.
const byPosition = (a, b) => a.y - b.y || a.x - b.x || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

function GraphCanvas({ project, generation, bounds, selected, selectionKey, onSelect, onStale }) {
  const canvasRef = useRef(null);
  const drag = useRef(null);
  const frame = useRef(0);
  // The running focus animation, so a new target or a drag can take the camera over mid-flight.
  const motion = useRef(0);
  const pendingCamera = useRef(null);
  const neighbourRequest = useRef(null);
  // The id this canvas itself selected; a selection echo must not recentre the camera under the pointer.
  const emitted = useRef(null);
  const wheel = useRef(null);
  const [size, setSize] = useState({ width: 0, height: 0, ratio: 1 });
  // Camera: `zoom` screen px per world unit; (cx, cy) is the world point at the canvas centre. Null = fit.
  const [camera, setCamera] = useState(null);
  const [viewport, setViewport] = useState({ nodes: null, edges: [], truncated: false, edgesTruncated: false, error: null });
  const [focus, setFocus] = useState(null);
  const [activeId, setActiveId] = useState(null);
  // Mirrors activeId for the key handler: two arrow presses inside one render would otherwise both
  // read the old id and land on the first node twice.
  const activeRef = useRef(null);
  const setActive = id => {
    activeRef.current = id;
    setActiveId(id);
  };
  const [hover, setHover] = useState(false);
  const [panning, setPanning] = useState(false);
  const { width, height, ratio } = size;
  const fit = useMemo(() => fitCamera(bounds, width, height), [bounds, width, height]);
  const view = camera ?? fit;
  const { zoom, cx, cy } = view;
  const nodes = viewport.nodes ?? [];
  const ordered = useMemo(() => [...nodes].sort(byPosition), [viewport.nodes]);
  const active = ordered.find(node => node.id === activeId) ?? null;
  const focusNode = active ?? focus?.node ?? null;

  useEffect(() => {
    const canvas = canvasRef.current;
    const observer = new ResizeObserver(([{ contentRect }]) => {
      setSize({ width: contentRect.width, height: contentRect.height, ratio: window.devicePixelRatio || 1 });
    });
    observer.observe(canvas);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame.current);
      cancelAnimationFrame(motion.current);
      neighbourRequest.current?.abort();
    };
  }, []);

  // Wheel listeners are passive by default in some browsers, so register one that can preventDefault.
  useEffect(() => {
    const canvas = canvasRef.current;
    const onWheel = event => wheel.current?.(event);
    canvas.addEventListener('wheel', onWheel, { passive: false });
    return () => canvas.removeEventListener('wheel', onWheel);
  }, []);

  // Reassigned every render so the listener above always reads the current camera.
  useEffect(() => {
    wheel.current = event => {
      event.preventDefault();
      const { left, top } = canvasRef.current.getBoundingClientRect();
      // Firefox reports lines (1) or pages (2) instead of pixels.
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? height : 1);
      const next = clamp(view.zoom * Math.exp(-delta * WHEEL_ZOOM_RATE), fit.zoom * MIN_ZOOM, fit.zoom * GRAPH_MAX_ZOOM);
      if (next === view.zoom) return;
      cancelAnimationFrame(motion.current);
      setCamera(zoomAt(view, width, height, event.clientX - left, event.clientY - top, next));
    };
  });

  // Viewport fetch: debounced, and the previous request is aborted whenever the camera or size moves again.
  useEffect(() => {
    if (!width || !height) return undefined;
    const controller = new AbortController();
    const rect = viewRect({ zoom, cx, cy }, width, height);
    const params = new URLSearchParams({
      min_x: rect.min_x, max_x: rect.max_x, min_y: rect.min_y, max_y: rect.max_y, limit: GRAPH_VIEWPORT_LIMIT,
    });
    const timer = setTimeout(async () => {
      try {
        const payload = await api(projectPath(project.id, '/graph/viewport?' + params), { signal: controller.signal });
        if (controller.signal.aborted) return;
        if (!isGraphViewport(payload)) throw new TypeError('Unexpected project graph viewport.');
        // A different generation means the stats are stale; reload them instead of mixing generations.
        if (payload.generation !== generation) {
          onStale();
          return;
        }
        setViewport({
          nodes: payload.nodes, edges: payload.edges, truncated: payload.truncated,
          edgesTruncated: payload.edges_truncated, error: null,
        });
      } catch (error) {
        if (!controller.signal.aborted) setViewport(prev => ({ ...prev, error: error.message }));
      }
    }, GRAPH_DEBOUNCE_MS);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [project.id, generation, width, height, zoom, cx, cy]);

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas.getContext('2d');
    if (!context || !width || !height || viewport.nodes === null) return;
    const vars = getComputedStyle(canvas);
    const color = token => vars.getPropertyValue('--color-' + token).trim();
    const palette = new Map(COLORS.map(kind => [kind, color('node-' + kind)]));
    const at = node => toScreen(view, width, height, node.x, node.y);
    const byId = new Map(nodes.map(node => [node.id, node]));
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);

    // Structure first, so a call line stays readable where both connect the same pair.
    for (const [structure, { dash, alpha, width: lineWidth }] of [
      [true, { dash: STRUCTURE_DASH, alpha: STRUCTURE_ALPHA, width: 0.6 }],
      [false, { dash: [], alpha: EDGE_ALPHA, width: 0.65 }],
    ]) {
      context.beginPath();
      for (const edge of viewport.edges) {
        if ((edge.kind !== 'calls') !== structure) continue;
        const a = byId.get(edge.source);
        const b = byId.get(edge.target);
        if (!a || !b) continue;
        const pa = at(a);
        const pb = at(b);
        context.moveTo(pa.x, pa.y);
        context.lineTo(pb.x, pb.y);
      }
      context.setLineDash(dash);
      context.strokeStyle = color('node-edge');
      context.lineWidth = lineWidth;
      context.globalAlpha = alpha;
      context.stroke();
    }
    context.setLineDash([]);

    // 1-hop highlight from the neighbours endpoint. A neighbour carries its published position,
    // so the line still reaches a node the viewport does not hold.
    const positions = new Map(byId);
    for (const { node } of focus ? [...focus.incoming, ...focus.outgoing] : []) {
      if (Number.isFinite(node.x) && Number.isFinite(node.y)) positions.set(String(node.id), node);
    }
    const hops = hopSegments(focus, positions);
    const related = new Set(hops.map(hop => hop.related));
    if (hops.length) {
      context.beginPath();
      for (const { from, to } of hops) {
        const pa = at(from);
        const pb = at(to);
        context.moveTo(pa.x, pa.y);
        context.lineTo(pb.x, pb.y);
      }
      context.strokeStyle = color('accent');
      context.lineWidth = 1.5;
      context.globalAlpha = 1;
      context.stroke();
    }
    context.globalAlpha = 1;

    context.textAlign = 'center';
    context.font = '11px monospace';
    const labels = nodes.length <= LABEL_LIMIT;
    const placed = [];
    for (const node of nodes) {
      const { x, y } = at(node);
      if (x < -NODE_RADIUS || x > width + NODE_RADIUS || y < -NODE_RADIUS || y > height + NODE_RADIUS) continue;
      context.beginPath();
      context.arc(x, y, NODE_RADIUS, 0, Math.PI * 2);
      context.fillStyle = palette.get(kindOf(node));
      context.fill();
      if (node.id === focus?.id || node.id === activeId || related.has(node.id)) {
        context.beginPath();
        context.arc(x, y, NODE_RADIUS + 3, 0, Math.PI * 2);
        context.strokeStyle = color(node.id === activeId ? 'foreground' : 'accent');
        context.lineWidth = 1.5;
        context.stroke();
      }
      if (labels) {
        const text = graphLabel(node);
        const half = context.measureText(text).width / 2;
        if (placeLabel(placed, [x - half, y + 5, x + half, y + 19])) context.fillText(text, x, y + 16);
      }
    }
  }, [viewport, focus, activeId, width, height, ratio, zoom, cx, cy]);

  function zoomBy(factor) {
    const next = clamp(view.zoom * factor, fit.zoom * MIN_ZOOM, fit.zoom * GRAPH_MAX_ZOOM);
    setCamera({ zoom: next, cx: view.cx, cy: view.cy });
  }

  // A focus change glides the camera instead of jumping, so the eye can follow where the node went.
  function animateTo(target, duration = FOCUS_GLIDE_MS) {
    cancelAnimationFrame(motion.current);
    const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduce || !duration) {
      setCamera(target);
      return;
    }
    const from = view;
    const started = performance.now();
    const step = now => {
      const t = Math.min(1, (now - started) / duration);
      setCamera(glideCamera(from, target, t));
      if (t < 1) motion.current = requestAnimationFrame(step);
    };
    motion.current = requestAnimationFrame(step);
  }

  // Centres on a node at a readable zoom, falling back to the viewport copy when the payload has no layout.
  function focusOn(node) {
    const target = Number.isFinite(node?.x) && Number.isFinite(node?.y) ? node : nodes.find(candidate => candidate.id === node?.id);
    if (!target) return;
    const next = focusCamera(target, fit);
    animateTo({
      zoom: clamp(Math.max(view.zoom, next.zoom), fit.zoom * MIN_ZOOM, fit.zoom * GRAPH_MAX_ZOOM),
      cx: target.x,
      cy: target.y,
    });
  }

  function inspect(node, { center = false, notify = true } = {}) {
    neighbourRequest.current?.abort();
    const controller = new AbortController();
    neighbourRequest.current = controller;
    // Layout ids are strings; tree symbols carry a numeric id, so normalise to compare and highlight.
    setFocus({ id: String(node.id), node, incoming: [], outgoing: [], loading: true, error: null });
    if (notify) {
      emitted.current = String(node.id);
      onSelect(graphSymbol(node));
    }
    api(projectPath(project.id, `/graph/node/${encodeURIComponent(node.id)}/neighbors`), { signal: controller.signal })
      .then(payload => {
        if (controller.signal.aborted) return;
        if (!isGraphNeighbors(payload)) throw new TypeError('Unexpected project graph neighbors.');
        if (payload.generation !== generation) {
          onStale();
          return;
        }
        const focused = payload.node ?? node;
        setFocus({ id: String(focused.id), node: focused, incoming: payload.incoming, outgoing: payload.outgoing, loading: false, error: null });
        if (center) focusOn(focused);
      })
      .catch(error => {
        if (!controller.signal.aborted) {
          setFocus({ id: String(node.id), node, incoming: [], outgoing: [], loading: false, error: error.message });
        }
      });
  }

  // A symbol picked outside the canvas (Explorer, a neighbour card, a re-selection) recentres the camera on
  // its node. A selection this canvas just emitted is skipped, so clicking a node never moves the view.
  useEffect(() => {
    const id = selected?.id === undefined || selected?.id === null ? null : String(selected.id);
    if (!id) return;
    if (emitted.current === id) {
      emitted.current = null;
      return;
    }
    if (id === focus?.id) focusOn(focus.node);
    else inspect(selected, { center: true, notify: false });
  }, [selectionKey, selected?.id]);

  function keydown(event) {
    const steps = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 };
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      const target = ordered.find(node => node.id === activeRef.current) ?? active;
      if (target) inspect(target);
      return;
    }
    if (!ordered.length || (!(event.key in steps) && event.key !== 'Home' && event.key !== 'End')) return;
    event.preventDefault();
    const current = ordered.findIndex(node => node.id === (activeRef.current ?? focus?.id));
    const last = ordered.length - 1;
    let index;
    if (event.key === 'Home') index = 0;
    else if (event.key === 'End') index = last;
    else index = current < 0 ? 0 : clamp(current + steps[event.key], 0, last);
    const node = ordered[index];
    setActive(node.id);
    const p = toScreen(view, width, height, node.x, node.y);
    if (p.x < 22 || p.x > width - 22 || p.y < 22 || p.y > height - 22) {
      setCamera({ zoom, cx: node.x, cy: node.y });
    }
  }

  const notes = [];
  if (viewport.truncated) notes.push(`Showing the first ${GRAPH_VIEWPORT_LIMIT} nodes in view. Zoom in for more.`);
  if (viewport.edgesTruncated) notes.push('Some edges in view are not shown.');
  if (viewport.error) notes.push(`Could not load nodes: ${viewport.error}`);
  // Structure is drawn too, so an empty edge list means the symbols in view share nothing at all;
  // say so instead of leaving an empty-looking canvas.
  if (!viewport.error && viewport.nodes?.length && !viewport.edges?.length) {
    notes.push('No relations among the symbols in view. Zoom out to reach their calls and containment.');
  }

  if (viewport.nodes !== null && !nodes.length && !viewport.error) notes.push('No nodes in this view. Fit the graph or pan.');

  return (
    <>
      <canvas
        ref={canvasRef} data-slot="project-canvas"
        class="absolute inset-0 block size-full cursor-grab touch-pinch-zoom active:cursor-grabbing focus-visible:-outline-offset-2"
        width={Math.round(width * ratio)} height={Math.round(height * ratio)}
        role="application" aria-label="Project graph canvas" aria-describedby="project-graph-help" tabIndex={0}
        style={panning ? { cursor: 'grabbing' } : hover ? { cursor: 'pointer' } : undefined}
        onKeyDown={keydown}
        onBlur={() => setActive(null)}
        onPointerDown={event => {
          if (event.button !== 0) return;
          cancelAnimationFrame(motion.current);
          drag.current = { x: event.clientX, y: event.clientY, view, moved: false };
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={event => {
          if (!drag.current) {
            const { left, top } = canvasRef.current.getBoundingClientRect();
            setHover(hitNode(nodes, view, width, height, event.clientX - left, event.clientY - top, HIT_RADIUS) !== null);
            return;
          }
          const start = drag.current;
          const dx = event.clientX - start.x;
          const dy = event.clientY - start.y;
          if (!start.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
          if (!start.moved) setPanning(true);
          start.moved = true;
          pendingCamera.current = { zoom: start.view.zoom, cx: start.view.cx - dx / start.view.zoom, cy: start.view.cy - dy / start.view.zoom };
          if (!frame.current) frame.current = requestAnimationFrame(() => {
            frame.current = 0;
            setCamera(pendingCamera.current);
          });
        }}
        onPointerUp={event => {
          if (drag.current && !drag.current.moved) {
            const { left, top } = canvasRef.current.getBoundingClientRect();
            const hit = hitNode(nodes, view, width, height, event.clientX - left, event.clientY - top, HIT_RADIUS);
            setActive(null);
            if (hit) inspect(hit);
          }
          drag.current = null;
          setPanning(false);
        }}
        onPointerLeave={() => setHover(false)}
        onLostPointerCapture={() => { drag.current = null; setPanning(false); }}
      />
      <div class="pointer-events-none absolute inset-x-0 bottom-0 flex items-center justify-between gap-2 bg-panel/90 px-2 py-1 text-[11px] text-muted">
        <p id="project-graph-help" class="min-w-0 truncate" aria-live="polite">
          {focusNode ? `${focusNode.kind}: ${focusNode.qn}` : viewport.nodes === null ? 'Loading nodes…'
            : 'Drag to pan, scroll to zoom. Arrow keys move; Enter opens details.'}
          {focus && !active && focus.loading ? ' · loading neighbours…' : ''}
          {focus && !active && focus.error ? ` · neighbours: ${focus.error}` : ''}
          {focus && !active && !focus.loading && !focus.error ? ` · ${focus.incoming.length} in, ${focus.outgoing.length} out` : ''}
        </p>
        <div class="pointer-events-auto flex shrink-0 gap-1">
          <button type="button" class="dashboard-control px-2" aria-label="Zoom out" disabled={view.zoom <= fit.zoom * MIN_ZOOM} onClick={() => zoomBy(1 / ZOOM_STEP)}><Minus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Zoom in" disabled={view.zoom >= fit.zoom * GRAPH_MAX_ZOOM} onClick={() => zoomBy(ZOOM_STEP)}><Plus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Fit graph" onClick={() => setCamera(null)}><Maximize class="size-3.5" /></button>
        </div>
      </div>
      {notes.length > 0 && <p role="status" class="pointer-events-none absolute inset-x-0 top-0 bg-panel/90 px-2 py-1 text-xs text-muted">{notes.join(' ')}</p>}
    </>
  );
}

export default function MainPanelComponent({ project, symbol, previous, selectionKey, onSelect, onClear, lockMessage, onDismissLock,
  generation, complete, stale: staleIndex }) {
  const [state, setState] = useState(EMPTY);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setState(EMPTY);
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
  return (
    <section data-slot="main-panel" aria-labelledby="project-graph-title" class="flex min-h-0 min-w-0 flex-col">
      <header class="grid shrink-0 gap-2 border-b border-border bg-panel px-3 py-2">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
          <h2 id="project-graph-title" class="text-sm font-semibold">Project graph</h2>
          {(state.status === 'ready' || state.status === 'empty') && <p class="font-mono text-xs text-muted">{state.nodes} nodes · {state.edges} edges</p>}
        </div>
        {state.status === 'ready' && <>
          <ul class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-muted" aria-label="Node types">
            {COLORS.map(kind => (
              <li key={kind} class="flex items-center gap-1.5">
                <span aria-hidden="true" class="size-2 rounded-full" style={{ backgroundColor: 'var(--color-node-' + kind + ')' }} />{kind}
              </li>
            ))}
          </ul>
          <p class="font-mono text-xs text-muted">Solid lines are calls; dotted lines are containment, inheritance and imports.</p>
        </>}
        <div class="flex min-w-0 flex-wrap items-center justify-between gap-2">
          <div class="flex min-w-0 items-center gap-2 font-mono text-xs text-muted">
            {previous && <><button type="button" class="max-w-[40%] truncate hover:text-accent" onClick={() => onSelect(previous)}>{symbolName(previous)}</button><span aria-hidden="true">›</span></>}
            <span class="truncate rounded bg-accent-soft px-2 py-1 text-accent">{symbol ? symbolName(symbol) : 'Project overview'}</span>
            {symbol && <button type="button" class="dashboard-tab shrink-0 px-2 text-xs" onClick={onClear}>Clear focus</button>}
          </div>
          {generation && <div class="flex min-w-0 flex-wrap gap-1 font-mono text-[11px]" role="group" aria-label="Graph status">
            <span class="rounded border border-border bg-control px-2 py-1 text-muted wrap-anywhere">
              Gen <span class="text-accent">{generation}</span>
            </span>
            {typeof complete === 'boolean' && <span class={'rounded border border-border px-2 py-1 ' + (complete ? 'bg-accent-soft text-accent' : 'bg-warning-soft text-warning')}>
              Coverage: {complete ? 'complete' : 'partial'}
            </span>}
            {staleIndex && <span class="rounded border border-border bg-warning-soft px-2 py-1 text-warning">Stale index</span>}
          </div>}
        </div>
        {lockMessage && <div class="flex items-center gap-2 rounded-lg border border-danger bg-danger-soft p-2 text-sm text-danger" role="alert">
          <LockKeyhole aria-hidden="true" class="size-4 shrink-0" />
          <div class="min-w-0 flex-1 wrap-anywhere"><strong>Index locked</strong><p>{lockMessage}</p></div>
          <button type="button" class="dashboard-control px-2 text-xs" onClick={onDismissLock}>Dismiss</button>
        </div>}
      </header>
      <div data-slot="graph-body" class="relative min-h-[clamp(16rem,56dvh,46rem)] min-w-0 flex-1 bg-panel bg-[radial-gradient(var(--color-grid-dot)_1px,transparent_1px)] bg-size-[18px_18px] lg:min-h-0">
        {state.status === 'loading' && <p role="status" class="p-3 text-sm text-muted">Loading project graph…</p>}
        {state.status === 'missing' && <p role="status" class="p-3 text-sm text-muted">No published index for this project.</p>}
        {state.status === 'error' && <div role="alert" class="grid gap-2 p-3 text-sm text-danger">
          <p>Could not load project graph: {state.message}</p>
          <button type="button" class="dashboard-control w-fit px-3 text-foreground" onClick={reload}>Retry graph</button>
        </div>}
        {state.status === 'empty' && <p role="status" class="p-3 text-sm text-muted">No nodes in the published graph.</p>}
        {state.status === 'ready' && <GraphCanvas key={state.generation} project={project} generation={state.generation} bounds={state.bounds}
          selected={symbol} selectionKey={selectionKey} onSelect={onSelect} onStale={stale} />}
      </div>
    </section>
  );
}
