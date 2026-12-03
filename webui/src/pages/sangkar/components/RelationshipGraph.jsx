import { ArrowRight, List, Maximize, Minus, Plus, Share2 } from 'lucide-preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../lib/helper.ts';
import { GRAPH_DEPTH, graphState, symbolName, traceArguments, zoomAt } from '../helper.ts';

const MAX_DRAWN = 10;
// The row geometry the map draws with, in px. Both values mirror the .relationship-body .graph-card
// height and the .graph-branch gap in sangkar.css, so the connectors meet the cards.
const CARD_HEIGHT = 52;
const ROW_GAP = 6;
const ROW_HEIGHT = CARD_HEIGHT + ROW_GAP;
const ZOOM_STEP = 1.6;
const MIN_ZOOM = 0.5; // Fraction of the fit zoom.
const MAX_ZOOM = 4;
const WHEEL_ZOOM_RATE = 0.0015; // Per pixel of wheel delta; a 100 px notch is about 16%.
const DRAG_THRESHOLD = 4;
const FIT_PAD = 8;
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const text = value => String(value ?? '');

function GraphCard({ symbol, focused = false, onSelect }) {
  const detail = (
    <>
      <span class="flex items-center justify-between gap-2 text-[10px] text-muted">
        <span class={symbol.kind === 'class' ? 'graph-kind is-class' : 'graph-kind'}>{focused && 'FOCUSED · '}{symbol.kind}</span>
        {(symbol.line ?? symbol.lines?.[0]) != null && <span>L{symbol.line ?? symbol.lines[0]}</span>}
      </span>
      <span class="truncate font-semibold text-foreground">{symbolName(symbol)}</span>
      <span class="truncate text-[11px] text-muted" title={symbol.file}>{symbol.file}</span>
    </>
  );

  return focused || symbol.external ? (
    <div class={'graph-card' + (focused ? ' graph-card-focused' : '')} title={symbol.qn}>{detail}</div>
  ) : (
    <button type="button" class="graph-card hover:border-accent-border hover:bg-hover" title={symbol.qn}
      aria-label={'Open ' + symbol.qn} onClick={() => onSelect(symbol)}>{detail}</button>
  );
}

function Branch({ rows, incoming, onSelect }) {
  return (
    <section class={'graph-branch ' + (incoming ? 'graph-branch-in' : 'graph-branch-out')}>
      <h4 class="graph-direction">{incoming ? 'Incoming (upstream)' : 'Outgoing (downstream)'}</h4>
      {rows.length ? rows.map(({ item, edge, tier }, index) => (
        <GraphCard key={item.qn + ':' + edge + ':' + tier + ':' + index} symbol={item} onSelect={onSelect} />
      )) : <p class="graph-no-edges">{incoming ? 'No incoming rows on this page' : 'No outgoing rows on this page'}</p>}
    </section>
  );
}

function Connections({ count, incoming }) {
  if (!count) return <div />;
  const height = count * ROW_HEIGHT;
  const mid = height / 2;
  return (
    <svg aria-hidden="true" viewBox={'0 0 24 ' + height} preserveAspectRatio="none" class="graph-connections"
      style={{ height }}>
      {Array.from({ length: count }, (_, index) => {
        const y = index * ROW_HEIGHT + ROW_HEIGHT / 2;
        const [start, end] = incoming ? [y, mid] : [mid, y];
        return <path key={index} d={'M0 ' + start + ' C12 ' + start + ', 12 ' + end + ', 24 ' + end} />;
      })}
    </svg>
  );
}

function Graph({ node, inbound, outbound, onSelect }) {
  const viewportRef = useRef(null);
  const mapRef = useRef(null);
  const drag = useRef(null);
  const suppressClick = useRef(false);
  const wheel = useRef(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [world, setWorld] = useState({ width: 0, height: 0 });
  const [camera, setCamera] = useState(null);
  const [panning, setPanning] = useState(false);
  const { width, height } = size;
  // Fit is vertical only: the map is laid out at the viewport's width, so zoom 1 already fills it.
  const fit = useMemo(() => ({
    zoom: world.height && height ? Math.min(1, (height - FIT_PAD) / world.height) : 1,
    cx: world.width / 2,
    cy: world.height / 2,
  }), [world.width, world.height, height]);
  const view = camera ?? fit;

  // The canvas is static and never scrolls; the camera moves the map instead. Both boxes are measured:
  // the viewport for the camera math, the map for the world it frames.
  useEffect(() => {
    const viewport = viewportRef.current;
    const map = mapRef.current;
    if (!viewport || !map || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(entries => {
      for (const entry of entries) {
        const box = { width: entry.contentRect.width, height: entry.contentRect.height };
        if (entry.target === viewport) setSize(box);
        else setWorld(box);
      }
    });
    observer.observe(viewport);
    observer.observe(map);
    return () => observer.disconnect();
  }, []);

  // Wheel listeners are passive by default in some browsers, so register one that can preventDefault.
  useEffect(() => {
    const viewport = viewportRef.current;
    const onWheel = event => wheel.current?.(event);
    viewport.addEventListener('wheel', onWheel, { passive: false });
    return () => viewport.removeEventListener('wheel', onWheel);
  }, []);

  // Reassigned every render so the listener always reads the current camera.
  useEffect(() => {
    wheel.current = event => {
      if (!width || !height) return;
      event.preventDefault();
      const { left, top } = viewportRef.current.getBoundingClientRect();
      // Firefox reports lines (1) or pages (2) instead of pixels.
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? height : 1);
      const next = clamp(view.zoom * Math.exp(-delta * WHEEL_ZOOM_RATE), fit.zoom * MIN_ZOOM, fit.zoom * MAX_ZOOM);
      if (next === view.zoom) return;
      setCamera(zoomAt(view, width, height, event.clientX - left, event.clientY - top, next));
    };
  });

  const zoomBy = factor => {
    const next = clamp(view.zoom * factor, fit.zoom * MIN_ZOOM, fit.zoom * MAX_ZOOM);
    if (next !== view.zoom) setCamera({ zoom: next, cx: view.cx, cy: view.cy });
  };

  const left = inbound.slice(0, MAX_DRAWN);
  const right = outbound.slice(0, MAX_DRAWN);
  const hidden = inbound.length + outbound.length - left.length - right.length;
  const offset = { x: width / 2 - view.cx * view.zoom, y: height / 2 - view.cy * view.zoom };

  return (
    <div class="graph-canvas">
      <div class="graph-legend">
        <span><i /> Incoming</span><span><i /> Focused</span><span><i /> Outgoing</span>
      </div>
      <div class="graph-scroll" ref={viewportRef} tabIndex={0} aria-label="Relationship graph"
        title="Drag to pan, scroll to zoom" style={panning ? { cursor: 'grabbing' } : undefined}
        onPointerDown={event => {
          if (event.button !== 0) return;
          drag.current = { x: event.clientX, y: event.clientY, view, moved: false, id: event.pointerId };
        }}
        onPointerMove={event => {
          const start = drag.current;
          if (!start) return;
          const dx = event.clientX - start.x;
          const dy = event.clientY - start.y;
          if (!start.moved) {
            if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
            // Capture only once this is a drag: capturing on pointerdown would retarget the click and
            // swallow the card under the pointer.
            start.moved = true;
            event.currentTarget.setPointerCapture(start.id);
            setPanning(true);
          }
          setCamera({ zoom: start.view.zoom, cx: start.view.cx - dx / start.view.zoom, cy: start.view.cy - dy / start.view.zoom });
        }}
        onPointerUp={() => {
          // A drag that ended over a card must not also open that card.
          if (drag.current?.moved) suppressClick.current = true;
          drag.current = null;
          setPanning(false);
        }}
        onPointerCancel={() => { drag.current = null; setPanning(false); }}
        onLostPointerCapture={() => { drag.current = null; setPanning(false); }}
        onClickCapture={event => {
          if (!suppressClick.current) return;
          suppressClick.current = false;
          event.preventDefault();
          event.stopPropagation();
        }}>
        <div class="graph-map" ref={mapRef} style={{ transform: `translate(${offset.x}px, ${offset.y}px) scale(${view.zoom})` }}>
          <span role="img" class="sr-only" aria-label={inbound.length + ' incoming and ' + outbound.length + ' outgoing neighbours of ' + node.qn} />
          <Branch rows={left} incoming onSelect={onSelect} />
          <Connections count={left.length} incoming />
          <GraphCard symbol={node} focused />
          <Connections count={right.length} />
          <Branch rows={right} onSelect={onSelect} />
        </div>
        <div class="graph-zoom" onPointerDown={event => event.stopPropagation()}>
          <button type="button" class="dashboard-control px-2" aria-label="Zoom out relationships" disabled={view.zoom <= fit.zoom * MIN_ZOOM} onClick={() => zoomBy(1 / ZOOM_STEP)}><Minus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Zoom in relationships" disabled={view.zoom >= fit.zoom * MAX_ZOOM} onClick={() => zoomBy(ZOOM_STEP)}><Plus class="size-3.5" /></button>
          <button type="button" class="dashboard-control px-2" aria-label="Fit relationships" onClick={() => setCamera(null)}><Maximize class="size-3.5" /></button>
        </div>
      </div>
      {hidden > 0 && <p class="px-3 text-xs text-muted">{hidden} more relationships in Structured List.</p>}
      <p class="graph-signature" title={node.qn}>
        {node.signature && <span class="text-foreground">{node.signature}{'  '}</span>}{node.file}
      </p>
    </div>
  );
}

function EdgeList({ rows, onSelect }) {
  return (
    <ol class="graph-list" aria-label="Relationships">
      {rows.map(({ side, edge, tier, item }, index) => (
        <li key={index} class="dashboard-surface grid gap-1 p-3 wrap-anywhere">
          <span class="text-xs text-muted">{side === 'in' ? 'Incoming' : 'Outgoing'} {edge} ({tier})</span>
          {item.external ? <span class="font-mono text-xs">{item.qn} (external)</span> : (
            <button type="button" class="w-fit text-left font-mono text-xs text-accent hover:underline"
              onClick={() => onSelect(item)}>{item.qn}</button>
          )}
          {item.file && <span class="font-mono text-xs text-muted">{item.file}:{item.line}</span>}
        </li>
      ))}
    </ol>
  );
}

function CandidateList({ label, candidates, shown, total, onPick }) {
  return (
    <div class="grid gap-2">
      <p class="text-sm">
        {label}
        {total !== undefined && ` Showing ${shown ?? candidates.length} of ${total}.`}
      </p>
      <ul class="grid gap-1">
        {candidates.map((candidate, index) => (
          <li key={`${candidate.qn}-${index}`}>
            <button
              type="button"
              class="dashboard-control w-full px-2 py-1 text-left font-mono text-xs wrap-anywhere"
              onClick={() => onPick(candidate)}
            >
              {text(candidate.qn)}
            </button>
            <span class="block text-xs text-muted wrap-anywhere">{`${text(candidate.kind)} ${text(candidate.file)}:${text(candidate.lines?.[0])}`}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function TraceResult({ project, symbol, mode, onSelect, onImpact }) {
  const request = symbol ? traceArguments(symbol) : null;
  const query = request?.query;
  const path = request?.path;
  const [result, setResult] = useState({ status: 'loading' });
  const [attempt, setAttempt] = useState(0);
  const [cursor, setCursor] = useState(null);

  useEffect(() => {
    if (!query) return;
    const controller = new AbortController();
    setResult({ status: 'loading' });
    (async () => {
      try {
        const answer = await api(projectPath(project.id, '/tools/trace'), {
          method: 'POST',
          body: { query, path, depth: GRAPH_DEPTH, ...(cursor ? { cursor } : {}) },
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        if (!answer?.envelope || typeof answer.envelope.status !== 'string') throw new TypeError('Trace response is not an envelope.');
        setResult({ status: 'done', envelope: answer.envelope });
      } catch (error) {
        if (controller.signal.aborted) return;
        setResult({ status: 'failed', code: error.code, message: error.message });
      }
    })();
    return () => controller.abort();
  }, [project.id, query, path, attempt, cursor]);

  if (result.status === 'loading') {
    return <p role="status" class="text-sm text-muted">Loading relationships for {symbolName(symbol)}…</p>;
  }
  if (result.status === 'failed') {
    if (result.code === 'not_indexed') {
      return <p role="status" class="text-sm">No published index for this project. Index the repository, then select the symbol again.</p>;
    }
    return (
      <div role="alert" class="grid gap-2 text-sm text-danger">
        <p>Could not load relationships: {result.message}</p>
        <button type="button" class="dashboard-control w-fit px-3 text-foreground" onClick={() => setAttempt(value => value + 1)}>
          Retry
        </button>
        {cursor && <button type="button" class="dashboard-control w-fit px-3 text-foreground" onClick={() => setCursor(null)}>First page</button>}
      </div>
    );
  }

  const state = graphState(result.envelope);
  const notes = state.notes.map(note => <p key={note} role="status" class="text-sm text-warning">{note}</p>);

  if (state.kind === 'bootstrapping') {
    return <div class="grid gap-2"><p role="status" class="text-sm">{state.summary}</p>{notes}</div>;
  }
  if (state.kind === 'error') {
    return <div class="grid gap-2"><p role="alert" class="text-sm text-danger">{state.summary}</p>{notes}</div>;
  }
  if (state.kind === 'ambiguous' || state.kind === 'not_found') {
    const label = state.kind === 'ambiguous'
      ? `${state.totals.candidates_total ?? state.candidates.length} candidates matched; none preferred.`
      : 'No symbol matched. Near misses:';
    return (
      <div class="grid gap-3">
        {state.candidates.length === 0
          ? <p role="status" class="text-sm">No candidates returned.</p>
          : (
            <CandidateList
              label={label}
              candidates={state.candidates}
              shown={state.totals.candidates_shown}
              total={state.kind === 'ambiguous' ? state.totals.candidates_total : undefined}
              onPick={candidate => onSelect(candidate)}
            />
          )}
        {notes}
      </div>
    );
  }

  const { node, rows } = state;
  if (!node) return <div class="grid gap-2"><p role="alert" class="text-sm text-danger">Trace returned no node.</p>{notes}</div>;
  const inbound = rows.filter(row => row.side === 'in');
  const outbound = rows.filter(row => row.side === 'out');

  return (
    <>
      <div class="graph-title">
        <span class="graph-kind">{node.kind}</span>
        <h3 class="min-w-0 truncate font-mono text-base font-semibold" title={node.qn}>{symbolName(node)}</h3>
        <span class="font-mono text-xs text-muted">L{node.lines?.[0]}</span>
        <div class="flex flex-wrap gap-1.5">
          <span class="graph-stat">Incoming: {inbound.length}{state.totals.callers_total > inbound.length && ' / ' + state.totals.callers_total}</span>
          <span class="graph-stat">Outgoing: {outbound.length}{state.totals.callees_total > outbound.length && ' / ' + state.totals.callees_total}</span>
          <button type="button" class="graph-stat text-accent hover:bg-hover" onClick={() => onImpact(node)}>
            Analyze file impact <ArrowRight aria-hidden="true" class="size-3" />
          </button>
        </div>
      </div>
      {notes}
      {mode === 'graph' ? <Graph node={node} inbound={inbound} outbound={outbound} onSelect={onSelect} /> : (
        rows.length ? <EdgeList rows={rows} onSelect={onSelect} /> : <p role="status" class="graph-placeholder">No indexed relationships on this page.</p>
      )}
      {(cursor || result.envelope.next) && (
        <div class="flex flex-wrap gap-2" aria-label="Relationship pages">
          {cursor && <button type="button" class="dashboard-control px-3" onClick={() => setCursor(null)}>First page</button>}
          {result.envelope.next && (
            <button type="button" class="dashboard-control px-3" onClick={() => setCursor(result.envelope.next)}>Next relationships</button>
          )}
        </div>
      )}
    </>
  );
}

// Lives at the bottom of the right column: a fixed half of its height, so the workbench above keeps its own scroll.
export default function RelationshipGraph({ project, symbol, mode, onMode, selectionKey, onSelect, onImpact }) {
  return (
    <section aria-labelledby="relationship-graph-title" class="relationship-panel">
      <div class="relationship-head">
        <h2 id="relationship-graph-title" class="panel-title">One-hop relationships</h2>
        {symbol && (
          <div class="flex flex-wrap gap-1">
            <button type="button" class="dashboard-tab graph-view" aria-pressed={mode === 'graph'} onClick={() => onMode('graph')}>
              <Share2 aria-hidden="true" class="size-3.5" /> 1-Hop Visual Graph
            </button>
            <button type="button" class="dashboard-tab graph-view" aria-pressed={mode === 'list'} onClick={() => onMode('list')}>
              <List aria-hidden="true" class="size-3.5" /> Structured List
            </button>
          </div>
        )}
      </div>
      <div class="relationship-body">
        {symbol
          ? (
            <TraceResult key={selectionKey} project={project} symbol={symbol} mode={mode}
              onSelect={onSelect} onImpact={onImpact} />
          )
          : <p role="status" class="graph-placeholder">Select a symbol to see its incoming and outgoing relationships.</p>}
      </div>
    </section>
  );
}
