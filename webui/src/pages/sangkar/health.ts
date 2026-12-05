// Pure health and blast arithmetic for the graph page: the shape checks for the three health payloads,
// the hop orientation a highlighted closure needs, the edges a component draws, and the two sentences
// the status line and the inspector read. No DOM, no network, no clock and no randomness; nothing
// here imports `helper.ts` state, so a truncated answer or a half-written row is a short result rather
// than a throw.
//
// The payloads are `graph/health`, `graph/health/orphans` and `graph/node/:id/blast` from
// `rust/crates/sangkar-cli/src/webui/health.rs`. Ids are **numbers** there and **strings** on the
// projection the canvas draws, so every key this module hands back is a string: one highlight set has
// to hold both. A shape check that fails is a contract violation, not a render state — the same rule
// `isGraphProjection` follows in `helper.ts`.

// The two relations the blast walk follows. `contains` is containment and `tested_by` is derived, so
// neither is part of a closure or a component.
export const CLOSURE_KINDS = Object.freeze(['calls', 'imports']);
const CLOSURE = new Set(CLOSURE_KINDS);

// The hub predicate's upper bound for instability (`HUB_MAX_INSTABILITY` in the store). A number at
// or below it is stable enough to be a hub; above it the node calls out as much as it is called.
const HUB_MAX_INSTABILITY = 0.3;

// The house dash for an unmeasured number (`telemetry/helper.ts` uses the same one).
const DASH = '—';

const RELATIONS = new Set(['eq', 'gte']);

const isObject = value => value !== null && typeof value === 'object';
const finite = value => typeof value === 'number' && Number.isFinite(value);
const integer = value => Number.isInteger(value);
const isRelation = value => RELATIONS.has(value);
// `start_line`/`end_line` are nullable because a file has no single line span.
const maybeLine = value => value === null || integer(value);
const every = (list, check) => Array.isArray(list) && list.every(check);

// Projection endpoints and payload ids meet in one namespace, keyed as text.
const key = value => String(value);
const edgeKey = edge => `${key(edge.source)}>${key(edge.target)}:${edge.kind}`;

// Identity, kind and a location the publish always wrote: the row all three payloads share.
const isLocated = value => isObject(value) && integer(value.id) && typeof value.qn === 'string'
  && typeof value.kind === 'string' && typeof value.path === 'string' && integer(value.start_line);

const isDependent = value => isLocated(value) && integer(value.hop) && typeof value.is_test === 'boolean'
  && (value.via === null || typeof value.via === 'string');

// A reached test names a location and a hop, and nothing else: `tests[]` is the one row shape the
// server writes without a `kind` (`webui/health.rs` builds it from the snapshot's id/`qn`/`path`
// alone), so demanding one here would reject every payload that reaches a test at all.
const isReachedTest = value => isObject(value) && integer(value.id) && typeof value.qn === 'string'
  && typeof value.path === 'string' && integer(value.start_line) && integer(value.hop);

// A cycle member is a location row and nothing else; `cycles[].members` is already capped.
const isCycleMember = isLocated;

const isCycle = value => isObject(value) && integer(value.scc_id) && integer(value.size)
  && typeof value.crosses_files === 'boolean' && every(value.members, isCycleMember)
  && typeof value.members_truncated === 'boolean';

// A hub row's `instability` is total over the list: the predicate's `ca >= min_fan_in` keeps the
// denominator non-zero, so it is never the unmeasured `null` a blast `metrics` carries.
const isHub = value => isLocated(value) && integer(value.in_degree) && integer(value.out_degree)
  && integer(value.ca) && integer(value.ce) && finite(value.instability) && integer(value.blast_size);

const isBasis = value => isObject(value) && typeof value.schema === 'string'
  && typeof value.cycle_source === 'string' && typeof value.coupling_source === 'string'
  && isObject(value.hub_filter) && integer(value.hub_filter.min_fan_in)
  && finite(value.hub_filter.max_instability)
  && isObject(value.blast) && integer(value.blast.nodes) && integer(value.blast.edges)
  && typeof value.blast.complete === 'boolean';

const isTotals = value => isObject(value) && ['cycles', 'cycle_nodes', 'orphans', 'hubs']
  .every(name => integer(value[name]));

const isRelations = value => isObject(value) && ['cycles', 'hubs', 'orphans']
  .every(name => isRelation(value[name]));

const isLimits = value => isObject(value) && ['cycles', 'hubs', 'members_per_cycle', 'orphan_candidates']
  .every(name => integer(value[name]));

// `graph/health`: the census, what it was read from, the caps that were applied and the two lists.
// A list is `"gte"` beside its total whenever a cap bit, so both are checked together, never one.
export function isGraphHealth(value) {
  return isObject(value) && typeof value.generation === 'string' && isBasis(value.basis)
    && isTotals(value.totals) && isRelations(value.relations) && isLimits(value.limits)
    && every(value.cycles, isCycle) && every(value.hubs, isHub);
}

// `graph/health/orphans`: one page of the filtered candidates. `next` is a string offset or `null`,
// never a number — the server keeps the offset off the JSON number line on purpose.
export function isOrphanPage(value) {
  return isObject(value) && typeof value.generation === 'string' && integer(value.total)
    && isRelation(value.relation) && (value.next === null || typeof value.next === 'string')
    && every(value.items, item => isLocated(item) && maybeLine(item.end_line));
}

// The seed's own facts. `name` is resolved separately on the server, so it may be absent.
const isBlastNode = value => isLocated(value) && (value.name === null || typeof value.name === 'string')
  && maybeLine(value.end_line) && typeof value.is_test === 'boolean';

// `ca + ce == 0` was not measured, so `instability` is `null` there rather than a `0.0` that would
// read as a perfectly stable node.
const isMetrics = value => isObject(value) && integer(value.in_degree) && integer(value.out_degree)
  && integer(value.ca) && integer(value.ce)
  && (value.instability === null || finite(value.instability))
  && (value.tested_depth === null || integer(value.tested_depth))
  && (value.cycle === null || (isObject(value.cycle) && integer(value.cycle.scc_id) && integer(value.cycle.size)));

const isDependents = value => isObject(value) && every(value.items, isDependent)
  && integer(value.total) && isRelation(value.relation) && typeof value.truncated === 'boolean'
  && integer(value.max_hop) && every(value.kinds, kind => typeof kind === 'string');

// `graph/node/:id/blast`: `metrics` is `null` for a node the publish never measured, and `absence`
// says why `entry_points` is empty instead of showing a list that reads like "none exist".
export function isGraphBlast(value) {
  return isObject(value) && typeof value.generation === 'string' && isBlastNode(value.node)
    && (value.metrics === null || isMetrics(value.metrics))
    && isDependents(value.dependents) && every(value.tests, isReachedTest)
    && Array.isArray(value.entry_points)
    && isObject(value.absence) && typeof value.absence.entry_points === 'string';
}

// The closure one blast payload highlights over the projection it is drawn on.
//
// `blast` is the `graph/node/:id/blast` payload, or its `dependents` object. The seed sits at hop 0
// and every returned dependent at the hop the payload measured; an edge is part of the closure only
// when the payload puts the changed symbol nearer its target (`hops.get(target) < hops.get(source)`),
// both endpoints are highlighted, and the kind is one the walk follows. So a truncated page
// highlights the rows it returned, a reject or a `contains` edge is never drawn as part of the blast,
// and an endpoint the payload does not know is skipped instead of thrown on.
export function blastDerived(edges, blast, seedId) {
  const page = isObject(blast) && isObject(blast.dependents) ? blast.dependents : blast;
  const items = Array.isArray(page?.items) ? page.items : [];
  const seed = key(seedId);
  const hops = new Map([[seed, 0]]);
  for (const item of items) {
    if (!isObject(item) || !integer(item.hop) || key(item.id) === seed) continue;
    hops.set(key(item.id), item.hop);
  }
  const nodes = new Set(hops.keys());
  const highlighted = new Set();
  for (const edge of Array.isArray(edges) ? edges : []) {
    if (!isObject(edge) || !CLOSURE.has(edge.kind)) continue;
    const source = hops.get(key(edge.source));
    const target = hops.get(key(edge.target));
    if (source === undefined || target === undefined) continue;
    if (target >= source) continue;
    highlighted.add(edgeKey(edge));
  }
  return {
    seedId: seed,
    hops,
    nodes,
    edges: highlighted,
    truncated: page?.truncated === true,
    maxHop: integer(page?.max_hop) ? page.max_hop : 0,
  };
}

// The cycle rows in the order an audit reads them: the components that cross files first, then the
// payload's own order (size, then smallest member id) inside each group. A cycle spanning files is the
// one a reviewer has to break, and nothing is re-derived here — `crosses_files` is the publish's answer,
// and `sort` is stable, so equal groups keep the order `read::health::cycles` chose.
export function cyclesForAudit(cycles) {
  const rows = Array.isArray(cycles) ? cycles.filter(isObject) : [];
  return [...rows].sort((a, b) => Number(b.crosses_files === true) - Number(a.crosses_files === true));
}

// Every closure edge whose two endpoints the cycle set names, keyed the same way `blastDerived` keys
// its edges so a caller can union both highlight sets. A component is an SCC of the closure graph, so
// a `contains` edge between two members is not part of the cycle.
export function cycleEdgeKeys(edges, ids) {
  const members = new Set();
  for (const id of Array.isArray(ids) ? ids : []) {
    if (id !== null && id !== undefined) members.add(key(id));
  }
  const keys = new Set();
  for (const edge of Array.isArray(edges) ? edges : []) {
    if (!isObject(edge) || !CLOSURE.has(edge.kind)) continue;
    if (!members.has(key(edge.source)) || !members.has(key(edge.target))) continue;
    keys.add(edgeKey(edge));
  }
  return keys;
}

const count = value => (integer(value) ? String(value) : DASH);

// `I` and its denominator. `value` is a blast `metrics` object or a hub row; `null` is the payload's
// own "not measured" (`metrics: null`), and an `instability` of `null` is a node whose coupling was
// never written. Four decimals so two nearby ratios stay distinguishable, and the dash so an
// absent number never renders as a stable 0.
export function instabilityText(value) {
  const measured = isObject(value) && finite(value.instability) ? value.instability : null;
  return {
    text: measured === null ? DASH : measured.toFixed(4),
    basis: `Ca ${count(isObject(value) ? value.ca : null)} · Ce ${count(isObject(value) ? value.ce : null)}`,
    stable: measured !== null && measured <= HUB_MAX_INSTABILITY,
  };
}

const deepestHop = items => items.reduce((deepest, item) => (isObject(item) && integer(item.hop) && item.hop > deepest
  ? item.hop
  : deepest), 0);

// The dependents sentence the status line and the inspector read. A page short of its total shows
// `X of Y`, because a list of twelve beside a total of forty must not read as the whole closure; the
// hop count is the deepest hop the page actually shows.
export function hopCaption(dependents) {
  const items = Array.isArray(dependents?.items) ? dependents.items : [];
  const total = integer(dependents?.total) ? dependents.total : items.length;
  if (total === 0) return 'no dependents';
  const maxHop = integer(dependents?.max_hop) ? dependents.max_hop : deepestHop(items);
  const shown = dependents?.truncated === true || items.length < total
    ? `${items.length} of ${total}`
    : String(total);
  const noun = total === 1 ? 'dependent' : 'dependents';
  const depth = maxHop > 0 ? ` within ${maxHop} hop${maxHop === 1 ? '' : 's'}` : '';
  return `${shown} ${noun}${depth}`;
}

// The browser-side twin of the server's `q` filter (same trimming, same case-insensitive substring,
// same "an empty pattern is not a filter"), so a keystroke over a page the client already holds cannot
// disagree with what the route would answer.
export function orphanMatches(item, query) {
  const needle = typeof query === 'string' ? query.trim().toLowerCase() : '';
  if (needle === '') return true;
  if (!isObject(item)) return false;
  return [item.qn, item.path].some(value => typeof value === 'string'
    && value.toLowerCase().includes(needle));
}
