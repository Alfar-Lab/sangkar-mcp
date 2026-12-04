import { Maximize, Minus, Plus } from 'lucide-preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../../lib/helper.ts';
import {
  GRAPH_KINDS, GRAPH_MAX_ZOOM, fitCamera, focusCamera, glideCamera, graphLabel, nodeRadius, placeLabel, graphSymbol,
  hitNode, hopSegments, isGraphNeighbors, isGraphProjection, labelOrder, neighbourIds, subgraph, toScreen, zoomAt,
} from '../../helper.ts';

const COLORS = [...GRAPH_KINDS, 'other'];
const ZOOM_STEP = 1.6;
const MIN_ZOOM = 0.25; // Fraction of the fit zoom.
const HIT_RADIUS = 8;
const LABEL_LIMIT = 400;
// The box a label claims under its circle, and the text baseline inside it. The padding belongs to the
// claim, not to the glyphs, so two neighbouring names never touch.
const LABEL_TOP = 5;
const LABEL_BOTTOM = 19;
const LABEL_BASELINE = 16;
const LABEL_PAD_X = 2;
const LABEL_PAD_Y = 1;
// A forced label sits on a panel patch, so a line or a crowded neighbour cannot bury the name in focus.
const BACKED_ALPHA = 0.85;
const BACKED_PAD = 3;
const BACKED_RADIUS = 2;
const EDGE_ALPHA = 0.5;
// Containment, inheritance and imports are the skeleton of a cluster, so they are drawn fainter and
// dotted under the solid calls: a file and its symbols connect even when nothing calls across them.
const STRUCTURE_ALPHA = 0.22;
const STRUCTURE_DASH = [2, 3];
const WHEEL_ZOOM_RATE = 0.0015; // Per pixel of wheel delta; a 100 px notch is about 16%.
const DRAG_THRESHOLD = 4;
// Long enough to read as a move, short enough not to lag behind a click.
const FOCUS_GLIDE_MS = 320;
// The canvas holds the whole projection, so the draw loop culls to its own bounds. The margin keeps a
// circle or a label that straddles an edge from popping in a frame late.
const CULL_MARGIN = 32;
// Stand-in camera while no layout is on screen, so the handlers stay total without drawing anything.
const NO_VIEW = { zoom: 1, cx: 0, cy: 0 };
const IDLE_PROJECTION = { status: 'loading', nodes: null, edges: [], nodesTruncated: false, edgesTruncated: false, error: null };
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const kindOf = node => (GRAPH_KINDS.includes(node.kind) ? node.kind : 'other');
// Reading order, so Arrow keys walk nodes predictably.
const byPosition = (a, b) => a.y - b.y || a.x - b.x || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

// The background patch under a forced label. `roundRect` is optional, and a missing one must not throw.
function roundedBox(context, x, y, width, height, radius) {
  context.beginPath();
  if (typeof context.roundRect === 'function') context.roundRect(x, y, width, height, radius);
  else context.rect(x, y, width, height);
}

// The fit frames the nodes actually drawn: a filter that keeps one cluster fills the canvas instead of
// inheriting the whole published frame.
function boundsOf(nodes) {
  if (!nodes.length) return null;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const node of nodes) {
    if (node.x < minX) minX = node.x;
    if (node.x > maxX) maxX = node.x;
    if (node.y < minY) minY = node.y;
    if (node.y > maxY) maxY = node.y;
  }
  return { min_x: minX, max_x: maxX, min_y: minY, max_y: maxY };
}

function GraphCanvas({ project, generation, filter, selected, selectionKey, onSelect, onStale, onActive }) {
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
  const layoutWorker = useRef(null);
  // A worker that threw cannot be trusted with a later request; the canvas keeps the published frame.
  const workerFailed = useRef(false);
  const requestSeq = useRef(0);
  // The request whose answer may still be installed; a superseded filter's reply is dropped.
  const pendingLayout = useRef(null);
  const [size, setSize] = useState({ width: 0, height: 0, ratio: 1 });
  // Camera: `zoom` screen px per world unit; (cx, cy) is the world point at the canvas centre. Null = fit.
  const [camera, setCamera] = useState(null);
  const [projection, setProjection] = useState(IDLE_PROJECTION);
  // The worker's answer, tagged with the active set it was computed for.
  const [layout, setLayout] = useState(null);
  const [workerReady, setWorkerReady] = useState(false);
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
  // Which node the pointer is on, not just whether it is on one: a hovered name must never be dropped.
  const [hoverId, setHoverId] = useState(null);
  const [panning, setPanning] = useState(false);
  const { width, height, ratio } = size;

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

  // One module worker per canvas: the weighted layout runs off the main thread, and a filter change while
  // it works cancels nothing — the reply for a superseded request is simply ignored.
  useEffect(() => {
    let thread;
    try {
      thread = new Worker(new URL('../../graph-layout.worker.ts', import.meta.url), { type: 'module' });
    } catch {
      // Without a worker the published coordinates stay on screen; the canvas is still usable.
      setWorkerReady(false);
      return undefined;
    }
    layoutWorker.current = thread;
    setWorkerReady(true);
    thread.onmessage = ({ data }) => {
      const request = pendingLayout.current;
      if (!request || request.requestId !== data.requestId) return;
      const nodes = request.active.nodes;
      const positions = data.positions;
      if (data.error || !(positions instanceof Float64Array) || positions.length !== nodes.length * 2) {
        setLayout({ active: request.active, byId: null, bounds: null, error: data.error ? String(data.error) : 'Unexpected layout result.' });
        return;
      }
      const byId = new Map();
      for (let i = 0; i < nodes.length; i += 1) byId.set(nodes[i].id, { x: positions[2 * i], y: positions[2 * i + 1] });
      setLayout({ active: request.active, byId, bounds: data.bounds ?? null, error: null });
    };
    // A worker that dies before answering must not leave the canvas saying "Updating layout…" forever;
    // the published coordinates stay, and the note explains why they did not move.
    thread.onerror = event => {
      const request = pendingLayout.current;
      event.preventDefault();
      workerFailed.current = true;
      setWorkerReady(false);
      if (!request) return;
      pendingLayout.current = null;
      setLayout({ active: request.active, byId: null, bounds: null, error: 'The layout worker stopped.' });
    };
    return () => {
      pendingLayout.current = null;
      thread.terminate();
      layoutWorker.current = null;
    };
  }, []);

  // Wheel listeners are passive by default in some browsers, so register one that can preventDefault.
  useEffect(() => {
    const canvas = canvasRef.current;
    const onWheel = event => wheel.current?.(event);
    canvas.addEventListener('wheel', onWheel, { passive: false });
    return () => canvas.removeEventListener('wheel', onWheel);
  }, []);

  // The whole published graph, once per generation: filtering, layout and culling all happen here.
  useEffect(() => {
    const controller = new AbortController();
    setProjection(IDLE_PROJECTION);
    api(projectPath(project.id, '/graph/projection'), { signal: controller.signal })
      .then(payload => {
        if (controller.signal.aborted) return;
        if (!isGraphProjection(payload)) throw new TypeError('Unexpected project graph projection.');
        // A different generation means the stats are stale; reload them instead of mixing generations.
        if (payload.generation !== generation) {
          onStale();
          return;
        }
        setProjection({
          status: 'ready', nodes: payload.nodes, edges: payload.edges, nodesTruncated: payload.nodes_truncated,
          edgesTruncated: payload.edges_truncated, error: null,
        });
      })
      .catch(error => {
        if (controller.signal.aborted) return;
        setProjection({ status: 'error', nodes: null, edges: [], nodesTruncated: false, edgesTruncated: false, error: error.message });
      });
    return () => controller.abort();
  }, [project.id, generation]);

  // The active subgraph: the filter decides which relations exist, and which nodes are drawn with them.
  const active = useMemo(
    () => (projection.nodes === null ? null : subgraph(projection.nodes, projection.edges, filter)),
    [projection, filter],
  );
  // Positions belong to the active set they were computed for, so a filter change falls back to the
  // published coordinates immediately instead of mixing two layouts.
  const answered = layout !== null && layout.active === active;
  const current = answered ? layout : null;
  const computing = workerReady && active !== null && active.nodes.length > 0 && !answered;
  const rendered = useMemo(() => {
    const drawn = active?.nodes ?? [];
    const edges = active?.edges ?? [];
    if (!current?.byId) return { nodes: drawn, edges, bounds: boundsOf(drawn) };
    const moved = drawn.map(node => {
      const point = current.byId.get(node.id);
      return point ? { ...node, x: point.x, y: point.y } : node;
    });
    return { nodes: moved, edges, bounds: current.bounds ?? boundsOf(moved) };
  }, [active, current]);

  const nodes = rendered.nodes;
  const fit = useMemo(() => (rendered.bounds ? fitCamera(rendered.bounds, width, height) : null), [rendered.bounds, width, height]);
  const view = camera ?? fit ?? NO_VIEW;
  const { zoom, cx, cy } = view;
  // Circles shrink with the number of nodes drawn and grow back as the camera zooms past the fit, so a
  // dense frame keeps its edges and the whitespace between clusters visible.
  const nodeSize = nodeRadius(nodes.length, view.zoom, fit?.zoom ?? view.zoom);
  const ordered = useMemo(() => [...nodes].sort(byPosition), [nodes]);
  const activeNode = ordered.find(node => node.id === activeId) ?? null;
  const focusNode = activeNode ?? focus?.node ?? null;

  // The labels that must survive a crowded view: the node under the pointer and everything one hop from
  // it, the keyboard-active node, the focused node and its neighbours. The neighbour scan is memoised
  // because a 35k-edge subgraph must not be rescanned for every frame of a pointer move.
  const hoverNeighbours = useMemo(() => neighbourIds(rendered.edges, hoverId), [rendered.edges, hoverId]);
  const forcedIds = useMemo(() => {
    const ids = new Set(hoverNeighbours);
    for (const id of [hoverId, activeId, focus?.id]) {
      if (id !== undefined && id !== null) ids.add(String(id));
    }
    for (const entry of [...(focus?.incoming ?? []), ...(focus?.outgoing ?? [])]) {
      const id = entry?.node?.id;
      if (id !== undefined && id !== null) ids.add(String(id));
    }
    return ids;
  }, [hoverNeighbours, hoverId, activeId, focus]);

  // Every filter change re-extracts and re-lays out: only the active nodes and only the active edges reach
  // the worker, so a removed relation cannot keep pulling its endpoints.
  useEffect(() => {
    const thread = layoutWorker.current;
    if (!thread || workerFailed.current || active === null || active.nodes.length === 0) return;
    requestSeq.current += 1;
    const requestId = requestSeq.current;
    pendingLayout.current = { requestId, active };
    thread.postMessage({
      requestId,
      nodes: active.nodes.map(node => ({ id: node.id, path: node.path, x: node.x, y: node.y })),
      edges: active.edges.map(edge => ({ source: edge.source, target: edge.target, kind: edge.kind, weight: edge.weight })),
    });
  }, [active]);

  // The counts belong to the active set, not the published totals, so the header reads the filtered graph.
  useEffect(() => {
    if (projection.nodes === null || active === null) {
      onActive(null);
      return;
    }
    onActive({
      nodes: active.nodes.length,
      edges: active.edges.length,
      loading: computing,
      totalNodes: projection.nodes.length,
      totalEdges: projection.edges.length,
      truncated: projection.nodesTruncated || projection.edgesTruncated,
    });
  }, [active, computing, projection, onActive]);

  // A canvas that goes away (retry, new generation) must not leave its counts in the header.
  useEffect(() => () => onActive(null), [onActive]);

  // Reassigned every render so the listener above always reads the current camera.
  useEffect(() => {
    wheel.current = event => {
      event.preventDefault();
      if (!fit) return;
      const { left, top } = canvasRef.current.getBoundingClientRect();
      // Firefox reports lines (1) or pages (2) instead of pixels.
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? height : 1);
      const next = clamp(view.zoom * Math.exp(-delta * WHEEL_ZOOM_RATE), fit.zoom * MIN_ZOOM, fit.zoom * GRAPH_MAX_ZOOM);
      if (next === view.zoom) return;
      cancelAnimationFrame(motion.current);
      setCamera(zoomAt(view, width, height, event.clientX - left, event.clientY - top, next));
    };
  });

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas.getContext('2d');
    if (!context || !width || !height) return;
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    if (!nodes.length) return;
    const vars = getComputedStyle(canvas);
    const color = token => vars.getPropertyValue('--color-' + token).trim();
    const palette = new Map(COLORS.map(kind => [kind, color('node-' + kind)]));
    const at = node => toScreen(view, width, height, node.x, node.y);
    const near = point => point.x >= -CULL_MARGIN && point.x <= width + CULL_MARGIN
      && point.y >= -CULL_MARGIN && point.y <= height + CULL_MARGIN;

    // The canvas holds the whole projection, so every screen point is computed once and the draw loop
    // culls to the canvas: an edge is drawn only when both of its ends are near it.
    const screen = new Map();
    const inView = [];
    for (const node of nodes) {
      const point = at(node);
      screen.set(node.id, point);
      if (near(point)) inView.push(node);
    }

    // Structure first, so a call line stays readable where both connect the same pair.
    for (const [structure, { dash, alpha, width: lineWidth }] of [
      [true, { dash: STRUCTURE_DASH, alpha: STRUCTURE_ALPHA, width: 0.6 }],
      [false, { dash: [], alpha: EDGE_ALPHA, width: 0.65 }],
    ]) {
      context.beginPath();
      for (const edge of rendered.edges) {
        if ((edge.kind !== 'calls') !== structure) continue;
        const pa = screen.get(edge.source);
        const pb = screen.get(edge.target);
        if (!pa || !pb || !near(pa) || !near(pb)) continue;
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

    // 1-hop highlight from the neighbours endpoint. A focused node the filter removed keeps its detail
    // card but is not on the canvas, so it draws no ring and no hop line; a neighbour the filter removed
    // is not drawn either, or the line would point at a world slot nothing occupies. The map is only
    // built for a focus, so panning the whole projection allocates nothing per frame.
    let positions = null;
    let hopFocus = null;
    if (focus) {
      positions = new Map(nodes.map(node => [node.id, node]));
      const inGraph = node => positions.has(String(node?.id));
      if (positions.has(focus.id)) {
        hopFocus = {
          ...focus,
          incoming: focus.incoming.filter(entry => inGraph(entry.node)),
          outgoing: focus.outgoing.filter(entry => inGraph(entry.node)),
        };
      }
    }
    const hops = hopFocus ? hopSegments(hopFocus, positions) : [];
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
    // Circles in projection order: only the labels below are reordered by priority.
    for (const node of inView) {
      const { x, y } = screen.get(node.id);
      context.beginPath();
      context.arc(x, y, nodeSize, 0, Math.PI * 2);
      context.fillStyle = palette.get(kindOf(node));
      context.fill();
      if (node.id === focus?.id || node.id === activeId || related.has(node.id)) {
        context.beginPath();
        context.arc(x, y, nodeSize + 3, 0, Math.PI * 2);
        context.strokeStyle = color(node.id === activeId ? 'foreground' : 'accent');
        context.lineWidth = 1.5;
        context.stroke();
      }
    }

    // Only the nodes the canvas shows compete for a label, so a big projection still names a small view.
    // A forced name bypasses that budget — a fit view of thousands of nodes still names the node the
    // user is on — and over budget only those names are candidates, so the sort stays cheap.
    const budget = inView.length <= LABEL_LIMIT;
    const candidates = budget ? inView : inView.filter(node => forcedIds.has(node.id));
    const placed = [];
    const labels = [];
    for (const node of labelOrder(candidates, forcedIds)) {
      const mustDraw = forcedIds.has(node.id);
      const { x, y } = screen.get(node.id);
      const text = graphLabel(node);
      const half = context.measureText(text).width / 2;
      const box = [
        x - half - LABEL_PAD_X, y + LABEL_TOP - LABEL_PAD_Y,
        x + half + LABEL_PAD_X, y + LABEL_BOTTOM + LABEL_PAD_Y,
      ];
      // A forced name is drawn even over a claimed box: it is the one the eye is on, and the patch below
      // keeps it readable.
      if (!placeLabel(placed, box) && !mustDraw) continue;
      labels.push({ node, text, x, y, half, forced: mustDraw });
    }
    // The name under the pointer is painted last of all: a forced neighbour drawn after it must not
    // cover the label the user is reading.
    const underPointer = labels.findIndex(label => label.node.id === hoverId);
    if (underPointer !== -1) labels.push(...labels.splice(underPointer, 1));
    // Free names first, then the forced ones over a filled panel patch, so no line and no other label
    // can bury the hovered name.
    for (const backed of [false, true]) {
      for (const { node, text, x, y, half, forced } of labels) {
        if (forced !== backed) continue;
        if (backed) {
          const patchWidth = half * 2 + BACKED_PAD * 2;
          const patchHeight = LABEL_BOTTOM - LABEL_TOP + 2 * LABEL_PAD_Y;
          context.globalAlpha = BACKED_ALPHA;
          context.fillStyle = color('panel');
          roundedBox(context, x - half - BACKED_PAD, y + LABEL_TOP - LABEL_PAD_Y, patchWidth, patchHeight, BACKED_RADIUS);
          context.fill();
          context.globalAlpha = 1;
        }
        context.fillStyle = palette.get(kindOf(node));
        context.fillText(text, x, y + LABEL_BASELINE);
      }
    }
  }, [rendered, view, nodeSize, focus, activeId, forcedIds, hoverId, width, height, ratio]);

  function zoomBy(factor) {
    if (!fit) return;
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

  // Centres on a node at a readable zoom. A node on the canvas wins over the neighbours payload's
  // published position, so a recentre lands on the circle that is actually drawn.
  function focusOn(node) {
    if (!node || !fit) return;
    const drawn = nodes.find(candidate => candidate.id === String(node.id));
    const target = drawn ?? (Number.isFinite(node.x) && Number.isFinite(node.y) ? node : null);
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

  // Hover carries an identity, not just a boolean: the hovered node's name is a forced label.
  function hoverOn(hit) {
    setHover(hit !== null);
    setHoverId(hit === null ? null : String(hit.id));
  }

  function keydown(event) {
    const steps = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 };
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      const target = ordered.find(node => node.id === activeRef.current) ?? activeNode;
      if (target) inspect(target);
      return;
    }
    if (!ordered.length || (!(event.key in steps) && event.key !== 'Home' && event.key !== 'End')) return;
    event.preventDefault();
    const currentIndex = ordered.findIndex(node => node.id === (activeRef.current ?? focus?.id));
    const last = ordered.length - 1;
    let index;
    if (event.key === 'Home') index = 0;
    else if (event.key === 'End') index = last;
    else index = currentIndex < 0 ? 0 : clamp(currentIndex + steps[event.key], 0, last);
    const node = ordered[index];
    setActive(node.id);
    const p = toScreen(view, width, height, node.x, node.y);
    if (p.x < 22 || p.x > width - 22 || p.y < 22 || p.y > height - 22) {
      setCamera({ zoom, cx: node.x, cy: node.y });
    }
  }

  const notes = [];
  const total = projection.nodes?.length ?? 0;
  const shown = active?.nodes.length ?? 0;
  if (projection.status === 'error') notes.push(`Could not load the graph: ${projection.error}`);
  if (projection.nodesTruncated) notes.push('The published graph was truncated: some nodes are not shown.');
  if (projection.edgesTruncated) notes.push('Some published relations are not shown.');
  if (current?.error) notes.push(`Could not lay out this filter: ${current.error}`);
  // A filter that keeps no node has an empty canvas: say which control brings them back instead of
  // looking broken. With disconnected nodes kept, the nodes are there and only the lines are missing.
  if (projection.nodes !== null && total > 0 && shown === 0) {
    notes.push(`No nodes match this filter. Enable disconnected nodes to see all ${total}.`);
  } else if (projection.nodes !== null && shown > 0 && !active.edges.length && !filter.hideDisconnected) {
    notes.push('The active nodes share no selected relation.');
  }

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
            hoverOn(hitNode(nodes, view, width, height, event.clientX - left, event.clientY - top, HIT_RADIUS));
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
        onPointerLeave={() => hoverOn(null)}
        onLostPointerCapture={() => { drag.current = null; setPanning(false); hoverOn(null); }}
      />
      <div class="pointer-events-none absolute inset-x-0 bottom-0 flex items-center justify-between gap-2 bg-panel/90 px-2 py-1 text-[11px] text-muted">
        <p id="project-graph-help" class="min-w-0 truncate" aria-live="polite">
          {focusNode ? `${focusNode.kind}: ${focusNode.qn}` : projection.nodes === null ? 'Loading nodes…'
            : 'Drag to pan, scroll to zoom. Arrow keys move; Enter opens details.'}
          {focus && !activeNode && focus.loading ? ' · loading neighbours…' : ''}
          {focus && !activeNode && focus.error ? ` · neighbours: ${focus.error}` : ''}
          {focus && !activeNode && !focus.loading && !focus.error ? ` · ${focus.incoming.length} in, ${focus.outgoing.length} out` : ''}
        </p>
        <div class="pointer-events-auto flex shrink-0 gap-1">
          <button type="button" class="dashboard-control px-2" aria-label="Zoom out" disabled={!fit || view.zoom <= fit.zoom * MIN_ZOOM} onClick={() => zoomBy(1 / ZOOM_STEP)}><Minus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Zoom in" disabled={!fit || view.zoom >= fit.zoom * GRAPH_MAX_ZOOM} onClick={() => zoomBy(ZOOM_STEP)}><Plus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Fit graph" onClick={() => setCamera(null)}><Maximize class="size-3.5" /></button>
        </div>
      </div>
      {(computing || projection.status === 'loading') && <p role="status" aria-live="polite"
        class="pointer-events-none absolute bottom-8 left-2 rounded border border-border bg-panel/90 px-2 py-1 text-[11px] text-muted">
        {projection.status === 'loading' ? 'Loading graph…' : 'Updating layout…'}
      </p>}
      {notes.length > 0 && <p role="status" class="pointer-events-none absolute inset-x-0 top-0 bg-panel/90 px-2 py-1 text-xs text-muted">{notes.join(' ')}</p>}
    </>
  );
}

export default function GraphBody({ state, project, symbol, selectionKey, onSelect, onStale, onRetry, filter, onActive }) {
  return (
    <div data-slot="graph-body" class="relative min-h-[clamp(16rem,56dvh,46rem)] min-w-0 flex-1 bg-panel bg-[radial-gradient(var(--color-grid-dot)_1px,transparent_1px)] bg-size-[18px_18px] lg:min-h-0">
      {state.status === 'loading' && <p role="status" class="p-3 text-sm text-muted">Loading project graph…</p>}
      {state.status === 'missing' && <p role="status" class="p-3 text-sm text-muted">No published index for this project.</p>}
      {state.status === 'error' && <div role="alert" class="grid gap-2 p-3 text-sm text-danger">
        <p>Could not load project graph: {state.message}</p>
        <button type="button" class="dashboard-control w-fit px-3 text-foreground" onClick={onRetry}>Retry graph</button>
      </div>}
      {state.status === 'empty' && <p role="status" class="p-3 text-sm text-muted">No nodes in the published graph.</p>}
      {state.status === 'ready' && <GraphCanvas key={state.generation} project={project} generation={state.generation}
        filter={filter} selected={symbol} selectionKey={selectionKey} onSelect={onSelect} onStale={onStale} onActive={onActive} />}
    </div>
  );
}
