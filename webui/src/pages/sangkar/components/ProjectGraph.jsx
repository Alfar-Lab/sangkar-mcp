import { Maximize, Minus, Plus } from 'lucide-preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { GRAPH_CELL, GRAPH_KINDS, graphPoint, overviewLayout } from '../helper.ts';

const COLORS = [...GRAPH_KINDS, 'other'];
const EMPTY = { status: 'loading' };
const ZOOM_STEP = 1.6;
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));

function GraphCanvas({ layout, selected, onSelect }) {
  const canvasRef = useRef(null);
  const drag = useRef(null);
  const frame = useRef(0);
  const pendingCamera = useRef(null);
  const [size, setSize] = useState({ width: 0, height: 0, ratio: 1 });
  const [camera, setCamera] = useState(null);
  const [active, setActive] = useState(null);
  const { width, height, ratio } = size;
  const scale = Math.min(1, width / layout.width, height / layout.height) || 1;
  const view = camera ?? { scale, x: (width - layout.width * scale) / 2, y: (height - layout.height * scale) / 2 };
  const selectedIndex = layout.byQn.get(selected?.qn);
  const focus = layout.nodes[active ?? selectedIndex];

  useEffect(() => {
    const canvas = canvasRef.current;
    const observer = new ResizeObserver(([{ contentRect }]) => {
      setSize({ width: contentRect.width, height: contentRect.height, ratio: window.devicePixelRatio || 1 });
    });
    observer.observe(canvas);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame.current);
    };
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas.getContext('2d');
    if (!context || !width || !height) return;
    const vars = getComputedStyle(canvas);
    const color = token => vars.getPropertyValue('--color-' + token).trim();
    const palette = new Map(COLORS.map(kind => [kind, color('node-' + kind)]));
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    context.translate(view.x, view.y);
    context.scale(view.scale, view.scale);
    const left = -view.x / view.scale;
    const right = (width - view.x) / view.scale;
    const top = -view.y / view.scale;
    const bottom = (height - view.y) / view.scale;

    function drawEdges(focused) {
      context.beginPath();
      for (const edge of focused ? layout.adjacent.get(selectedIndex) ?? [] : layout.edges) {
        const [src, dst] = edge;
        const a = graphPoint(layout, src);
        const b = graphPoint(layout, dst);
        if (Math.max(a.x, b.x) < left || Math.min(a.x, b.x) > right
          || Math.max(a.y, b.y) < top || Math.min(a.y, b.y) > bottom) continue;
        context.moveTo(a.x, a.y);
        if (src === dst) context.arc(a.x + 8, a.y - 8, 11, 2.25, 8.53);
        else context.lineTo(b.x, b.y);
      }
      context.strokeStyle = color(focused ? 'accent' : 'node-edge');
      context.lineWidth = (focused ? 1.5 : 0.65) / view.scale;
      context.globalAlpha = focused ? 1 : Math.min(1, 0.09 + view.scale);
      context.stroke();
      context.globalAlpha = 1;
    }
    drawEdges(false);
    if (selectedIndex !== undefined) drawEdges(true);

    context.textAlign = 'center';
    context.font = '11px monospace';
    const labels = view.scale >= 0.62;
    const radius = clamp(2 / view.scale, 8, GRAPH_CELL.height / 4);
    const firstRow = Math.max(0, Math.floor((top - radius) / GRAPH_CELL.height));
    const lastRow = Math.min(Math.ceil(layout.nodes.length / layout.columns) - 1, Math.floor((bottom + radius) / GRAPH_CELL.height));
    const firstCol = Math.max(0, Math.floor((left - radius) / GRAPH_CELL.width));
    const lastCol = Math.min(layout.columns - 1, Math.floor((right + radius) / GRAPH_CELL.width));
    for (let row = firstRow; row <= lastRow; row++) {
      for (let col = firstCol; col <= lastCol; col++) {
        const i = row * layout.columns + col;
        const node = layout.nodes[i];
        if (!node) break;
        const { x, y } = graphPoint(layout, i);
        const kind = palette.has(node.kind) ? node.kind : 'other';
        context.beginPath();
        context.arc(x, y, radius, 0, Math.PI * 2);
        context.fillStyle = palette.get(kind);
        context.fill();
        if (i === active || i === selectedIndex) {
          context.beginPath();
          context.arc(x, y, radius + 3 / view.scale, 0, Math.PI * 2);
          context.strokeStyle = color('foreground');
          context.lineWidth = 1.5 / view.scale;
          context.stroke();
        }
        if (labels) context.fillText(kind, x, y + 23);
      }
    }
  }, [layout, width, height, ratio, view.x, view.y, view.scale, active, selectedIndex]);

  function zoom(factor) {
    const next = clamp(view.scale * factor, scale, 2.4);
    const x = width / 2;
    const y = height / 2;
    setCamera({ scale: next, x: x - (x - view.x) * next / view.scale, y: y - (y - view.y) * next / view.scale });
  }

  function pointAt(event) {
    const { left, top } = canvasRef.current.getBoundingClientRect();
    const x = (event.clientX - left - view.x) / view.scale;
    const y = (event.clientY - top - view.y) / view.scale;
    if (x < 0 || y < 0 || x >= layout.width) return null;
    const index = Math.floor(y / GRAPH_CELL.height) * layout.columns + Math.floor(x / GRAPH_CELL.width);
    if (index >= layout.nodes.length) return null;
    const center = graphPoint(layout, index);
    const hit = Math.hypot(center.x - x, center.y - y) <= Math.max(13, 5 / view.scale)
      || (view.scale >= 0.62 && y >= center.y + 11 && y <= center.y + 25 && Math.abs(x - center.x) <= 29);
    return hit ? index : null;
  }

  function select(index) {
    if (index === null) return;
    onSelect(layout.nodes[index]);
  }

  function keydown(event) {
    const steps = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -layout.columns, ArrowDown: layout.columns };
    const step = steps[event.key];
    if (step !== undefined || event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      const current = active ?? selectedIndex;
      const index = event.key === 'Home' ? 0 : event.key === 'End' ? layout.nodes.length - 1
        : clamp(current === undefined ? 0 : current + step, 0, layout.nodes.length - 1);
      setActive(index);
      const { x, y } = graphPoint(layout, index);
      if (x * view.scale + view.x < 22 || x * view.scale + view.x > width - 22
        || y * view.scale + view.y < 22 || y * view.scale + view.y > height - 22) {
        setCamera({ scale: view.scale, x: width / 2 - x * view.scale, y: height / 2 - y * view.scale });
      }
    } else if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      select(active ?? selectedIndex ?? 0);
    }
  }

  return (
    <>
      <canvas
        ref={canvasRef} class="project-graph-canvas" width={Math.round(width * ratio)} height={Math.round(height * ratio)}
        role="application" aria-label="Project graph canvas" aria-describedby="project-graph-help" tabIndex={0}
        onKeyDown={keydown}
        onBlur={() => setActive(null)}
        onPointerDown={event => {
          if (event.button !== 0) return;
          const point = { x: event.clientX, y: event.clientY };
          drag.current = { ...point, view, moved: false };
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={event => {
          if (!drag.current) return;
          const start = drag.current;
          const dx = event.clientX - start.x;
          const dy = event.clientY - start.y;
          if (!start.moved && Math.hypot(dx, dy) < 4) return;
          start.moved = true;
          pendingCamera.current = { ...start.view, x: start.view.x + dx, y: start.view.y + dy };
          if (!frame.current) frame.current = requestAnimationFrame(() => {
            frame.current = 0;
            setCamera(pendingCamera.current);
          });
        }}
        onPointerUp={event => {
          if (drag.current && !drag.current.moved) {
            setActive(null);
            select(pointAt(event));
          }
          drag.current = null;
        }}
        onLostPointerCapture={() => { drag.current = null; }}
      />
      <div class="project-graph-footer">
        <p id="project-graph-help" class="min-w-0 truncate" aria-live="polite">
          {focus ? `${focus.kind}: ${focus.qn}` : 'Drag to pan. Arrow keys move; Enter opens details.'}
        </p>
        <div class="flex shrink-0 gap-1">
          <button type="button" class="dashboard-control px-2" aria-label="Zoom out" disabled={view.scale <= scale} onClick={() => zoom(1 / ZOOM_STEP)}><Minus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Zoom in" disabled={view.scale >= 2.4} onClick={() => zoom(ZOOM_STEP)}><Plus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Fit graph" onClick={() => setCamera(null)}><Maximize class="size-3.5" /></button>
        </div>
      </div>
    </>
  );
}

export default function ProjectGraph({ project, selected, onSelect }) {
  const [state, setState] = useState(EMPTY);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setState(EMPTY);
    (async () => {
      let restarted = false;
      let generation;
      let after = null;
      const nodes = [];
      const edges = [];
      do {
        const query = after === null ? '' : '?' + new URLSearchParams({ after });
        let page;
        try {
          page = await api(projectPath(project.id, '/graph' + query), { signal: controller.signal });
        } catch (error) {
          if (controller.signal.aborted) return;
          if (error.code !== 'stale_cursor' || restarted || after === null) throw error;
          restarted = true;
          nodes.length = edges.length = 0;
          after = null;
          generation = undefined;
          continue;
        }
        if (controller.signal.aborted) return;
        if (!page || !Array.isArray(page.nodes) || !Array.isArray(page.edges) || typeof page.generation !== 'string'
          || (generation !== undefined && page.generation !== generation)
          || !(page.next === null || (typeof page.next === 'string' && page.next && page.next !== after))) {
          throw new TypeError('Unexpected project graph page.');
        }
        generation = page.generation;
        nodes.push(...page.nodes);
        edges.push(...page.edges);
        after = page.next;
        if (after === null) {
          setState({ status: 'ready', nodes, edges });
          return;
        }
      } while (!controller.signal.aborted);
    })().catch(error => {
      if (!controller.signal.aborted) setState({ status: error.code === 'not_indexed' ? 'missing' : 'error', message: error.message });
    });
    return () => controller.abort();
  }, [project.id, retry]);

  const layout = useMemo(() => state.status === 'ready' ? overviewLayout(state.nodes, state.edges) : null, [state]);
  return (
    <section class={'graph-canvas project-graph' + (selected ? ' project-graph-focused' : '')} aria-label="Project graph">
      <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h3 class="text-sm font-semibold">Project graph</h3>
        {layout && <p class="font-mono text-xs text-muted">{layout.nodes.length} nodes · {state.edges.length} edges</p>}
      </div>
      {state.status === 'loading' && <p role="status" class="text-sm text-muted">Loading project graph…</p>}
      {state.status === 'missing' && <p role="status" class="text-sm text-muted">No published index for this project.</p>}
      {state.status === 'error' && <div role="alert" class="grid gap-2 text-sm text-danger">
        <p>Could not load project graph: {state.message}</p>
        <button type="button" class="dashboard-control w-fit px-3 text-foreground" onClick={() => setRetry(value => value + 1)}>Retry graph</button>
      </div>}
      {layout && (layout.nodes.length ? <>
        <ul class="project-graph-legend" aria-label="Node types">
          {(layout.nodes.some(node => !GRAPH_KINDS.includes(node.kind)) ? COLORS : GRAPH_KINDS).map(kind => (
            <li key={kind} style={{ '--node-color': `var(--color-node-${kind})` }}><i aria-hidden="true" />{kind}</li>
          ))}
        </ul>
        <GraphCanvas layout={layout} selected={selected} onSelect={onSelect} />
      </> : <p role="status" class="text-sm text-muted">No nodes in the published graph.</p>)}
    </section>
  );
}
