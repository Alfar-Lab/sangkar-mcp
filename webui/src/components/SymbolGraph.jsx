import { useEffect, useState } from 'preact/hooks';
import { api, projectPath } from '../api.js';

// One-hop neighbourhood of a symbol, rendered from one trace call. The SVG is a visual aid; the list
// below it carries every row, so the same facts are reachable by keyboard and screen readers.
export const GRAPH_DEPTH = 1;
const MAX_DRAWN = 10;
const WIDTH = 720;
const ROW = 46;
const BOX_H = 38;
const LEFT_X = 10;
const CENTER_X = 275;
const CENTER_W = 170;
const RIGHT_X = 480;
const SIDE_W = 230;

// Exact qualified name selects the symbol; the file becomes a repo-relative prefix filter.
export function traceArguments({ qn, file }) {
  return { query: qn, path: file, depth: GRAPH_DEPTH };
}

// Flattens grouped trace rows into one row per neighbour, keeping edge direction and type.
export function neighbourRows(payload) {
  const rows = [];
  for (const [side, groups] of [['in', payload?.in], ['out', payload?.out]]) {
    if (!Array.isArray(groups)) continue;
    for (const group of groups) {
      if (!Array.isArray(group?.items)) continue;
      for (const item of group.items) {
        rows.push({ side, edge: String(group.edge ?? ''), tier: String(group.tier ?? ''), item });
      }
    }
  }
  return rows;
}

// Maps a tool envelope to one display state. Transport failures are handled by the caller.
export function graphState(envelope) {
  const { status, totals = {}, coverage = {}, read_status: read = {}, truncated, truncation_reason: reason } = envelope;
  const notes = [];
  if (coverage.complete === false) {
    notes.push(`Incomplete coverage: ${coverage.not_indexed?.length ?? 0} not indexed, ${coverage.failed ?? 0} failed.`);
  }
  if (truncated) notes.push(`Truncated${reason ? ` (${reason})` : ''}: showing the rows returned.`);
  if (read.stale) notes.push(`Index is stale${read.stale_reason ? `: ${read.stale_reason}` : '.'}`);
  const candidates = Array.isArray(envelope.payload?.candidates) ? envelope.payload.candidates
    : Array.isArray(envelope.payload?.near_misses) ? envelope.payload.near_misses : [];
  if (status === 'ok') {
    const rows = neighbourRows(envelope.payload);
    return { kind: 'ok', node: envelope.payload?.node ?? null, rows, notes, totals };
  }
  if (status === 'ambiguous') return { kind: 'ambiguous', candidates, notes, totals };
  if (status === 'not_found') return { kind: 'not_found', candidates, notes, totals };
  if (status === 'bootstrapping') return { kind: 'bootstrapping', summary: envelope.summary, notes };
  return { kind: 'error', summary: envelope.error?.message || envelope.summary || 'Trace failed.', notes };
}

const shorten = (text, max) => (text.length > max ? `${text.slice(0, max - 3)}...` : text);
const text = value => (value === null || value === undefined ? '' : String(value));

function Graph({ node, rows }) {
  const inRows = rows.filter(row => row.side === 'in');
  const outRows = rows.filter(row => row.side === 'out');
  const drawnIn = inRows.slice(0, MAX_DRAWN);
  const drawnOut = outRows.slice(0, MAX_DRAWN);
  const tallest = Math.max(drawnIn.length, drawnOut.length, 1);
  const height = tallest * ROW + 24;
  const mid = height / 2;
  const top = (count) => (height - count * ROW) / 2;
  const place = (list, index) => top(list.length) + index * ROW + ROW / 2;
  const hidden = (inRows.length - drawnIn.length) + (outRows.length - drawnOut.length);

  return (
    <svg
      role="img"
      viewBox={`0 0 ${WIDTH} ${height}`}
      class="h-auto w-full min-w-[32rem]"
      aria-label={`${inRows.length} incoming and ${outRows.length} outgoing neighbours of ${text(node?.qn)}`}
    >
      <defs>
        <marker id="sgraph-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
          <path d="M 0 0 L 10 5 L 0 10 z" class="fill-slate-400" />
        </marker>
      </defs>
      {drawnIn.map((row, index) => {
        const y = place(drawnIn, index);
        return (
          <g key={`in-${index}`} data-direction="in" data-edge={row.edge}>
            <line x1={LEFT_X + SIDE_W} y1={y} x2={CENTER_X} y2={mid} class="stroke-slate-400" stroke-width="1.5" marker-end="url(#sgraph-arrow)" />
            <rect x={LEFT_X} y={y - BOX_H / 2} width={SIDE_W} height={BOX_H} rx="4" class="fill-slate-950 stroke-slate-600" />
            <text x={LEFT_X + 8} y={y - 3} class="fill-slate-100 font-mono text-[11px]">{shorten(text(row.item.qn), 36)}</text>
            <text x={LEFT_X + 8} y={y + 11} class="fill-slate-400 text-[10px]">{`${row.edge} · ${row.tier} · in`}</text>
          </g>
        );
      })}
      {drawnOut.map((row, index) => {
        const y = place(drawnOut, index);
        return (
          <g key={`out-${index}`} data-direction="out" data-edge={row.edge}>
            <line x1={CENTER_X + CENTER_W} y1={mid} x2={RIGHT_X} y2={y} class="stroke-slate-400" stroke-width="1.5" marker-end="url(#sgraph-arrow)" />
            <rect x={RIGHT_X} y={y - BOX_H / 2} width={SIDE_W} height={BOX_H} rx="4" class="fill-slate-950 stroke-slate-600" />
            <text x={RIGHT_X + 8} y={y - 3} class="fill-slate-100 font-mono text-[11px]">{shorten(text(row.item.qn), 36)}</text>
            <text x={RIGHT_X + 8} y={y + 11} class="fill-slate-400 text-[10px]">{`${row.edge} · ${row.tier} · out`}</text>
          </g>
        );
      })}
      <g data-role="center">
        <rect x={CENTER_X} y={mid - 22} width={CENTER_W} height={44} rx="6" class="fill-sky-400/10 stroke-sky-300" />
        <text x={CENTER_X + 8} y={mid - 3} class="fill-slate-100 font-mono text-[12px]">{shorten(text(node?.name ?? node?.qn), 22)}</text>
        <text x={CENTER_X + 8} y={mid + 12} class="fill-slate-300 text-[10px]">{text(node?.kind)}</text>
      </g>
      {hidden > 0 && (
        <text x={WIDTH / 2} y={height - 6} text-anchor="middle" class="fill-slate-400 text-[11px]">
          {`${hidden} more not drawn; full list below.`}
        </text>
      )}
    </svg>
  );
}

function EdgeList({ rows }) {
  return (
    <ol class="grid gap-1 text-sm" aria-label="Relationships">
      {rows.map((row, index) => (
        <li key={`${row.side}-${index}`} class="wrap-anywhere">
          <span class="font-semibold">{row.side === 'in' ? 'Incoming' : 'Outgoing'}</span>
          {` ${row.edge} (${row.tier}): `}
          <span class="font-mono text-xs">{text(row.item.qn)}</span>
          {row.item.file ? <span class="text-slate-400"> {`${row.item.file}${row.item.line ? `:${row.item.line}` : ''}`}</span> : null}
          {row.item.external ? <span class="text-slate-400"> (external)</span> : null}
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
            <span class="block text-xs text-slate-400 wrap-anywhere">{`${text(candidate.kind)} ${text(candidate.file)}:${text(candidate.lines?.[0])}`}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

export default function SymbolGraph({ project, symbol }) {
  // The parent keys this component by symbol, so request state here is always for one symbol.
  const [request, setRequest] = useState(() => traceArguments(symbol));
  const [result, setResult] = useState({ status: 'loading' });
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    setResult({ status: 'loading' });
    (async () => {
      try {
        const envelope = await api(projectPath(project.id, '/tools/trace'), {
          method: 'POST',
          body: request,
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        if (!envelope || typeof envelope.status !== 'string') throw new TypeError('Trace response is not an envelope.');
        setResult({ status: 'done', envelope });
      } catch (error) {
        if (controller.signal.aborted) return;
        setResult({ status: 'failed', code: error.code, message: error.message });
      }
    })();
    return () => controller.abort();
  }, [project.id, request, attempt]);

  if (result.status === 'loading') {
    return <p role="status" class="text-sm">Loading relationships for {symbol.name}...</p>;
  }
  if (result.status === 'failed') {
    if (result.code === 'not_indexed') {
      return <p role="status" class="text-sm">No published index for this project. Index the repository, then select the symbol again.</p>;
    }
    return (
      <div role="alert" class="grid gap-2 text-sm text-rose-300">
        <p>Could not load relationships: {result.message}</p>
        <button type="button" class="dashboard-control w-fit px-3 text-slate-100" onClick={() => setAttempt(value => value + 1)}>
          Retry
        </button>
      </div>
    );
  }

  const state = graphState(result.envelope);
  const notes = state.notes.map(note => <p key={note} role="status" class="text-sm text-amber-200">{note}</p>);

  if (state.kind === 'bootstrapping') {
    return <div class="grid gap-2"><p role="status" class="text-sm">{state.summary}</p>{notes}</div>;
  }
  if (state.kind === 'error') {
    return <div class="grid gap-2"><p role="alert" class="text-sm text-rose-300">{state.summary}</p>{notes}</div>;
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
              onPick={candidate => setRequest(traceArguments({ qn: candidate.qn, file: candidate.file }))}
            />
          )}
        {notes}
      </div>
    );
  }

  const { node, rows } = state;
  if (!node) return <div class="grid gap-2"><p role="alert" class="text-sm text-rose-300">Trace returned no node.</p>{notes}</div>;
  return (
    <div class="grid min-w-0 gap-4">
      <h3 class="font-mono text-sm wrap-anywhere">{text(node.qn)}</h3>
      {notes}
      {rows.length === 0 ? (
        <p role="status" class="text-sm">No callers or callees within {GRAPH_DEPTH} hop.</p>
      ) : (
        <>
          <div class="min-w-0 overflow-x-auto" tabIndex={0} aria-label="Relationship graph">
            <Graph node={node} rows={rows} />
          </div>
          <EdgeList rows={rows} />
        </>
      )}
    </div>
  );
}
