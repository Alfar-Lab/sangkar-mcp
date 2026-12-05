import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  CLOSURE_KINDS,
  blastDerived,
  cycleEdgeKeys,
  cyclesForAudit,
  hopCaption,
  instabilityText,
  isGraphBlast,
  isGraphHealth,
  isOrphanPage,
  orphanMatches,
} from '../src/pages/sangkar/health.ts';

// The payloads mirror `rust/crates/sangkar-cli/src/webui/health.rs`: ids are numbers, `next` is a
// string offset or null, and an unmeasured ratio is null rather than 0.
const located = (id, extra = {}) => ({
  id, qn: `src/main.ts::symbol_${id}`, kind: 'function', path: 'src/main.ts', start_line: id * 10, ...extra,
});

const health = (overrides = {}) => ({
  generation: 'g1',
  basis: {
    schema: '0004',
    cycle_source: 'scc_id',
    coupling_source: 'ca/ce',
    hub_filter: { min_fan_in: 25, max_instability: 0.3 },
    blast: { nodes: 3, edges: 2, complete: true },
  },
  totals: { cycles: 1, cycle_nodes: 2, orphans: 0, hubs: 1 },
  relations: { cycles: 'eq', hubs: 'eq', orphans: 'eq' },
  limits: { cycles: 100, hubs: 50, members_per_cycle: 12, orphan_candidates: 2000 },
  cycles: [{ scc_id: 1, size: 2, crosses_files: false, members: [located(1), located(2)], members_truncated: false }],
  hubs: [located(1, { in_degree: 30, out_degree: 4, ca: 30, ce: 4, instability: 0.1176, blast_size: 30 })],
  ...overrides,
});

const dependent = (id, hop, extra = {}) => ({ ...located(id), hop, via: 'calls', is_test: false, ...extra });

const dependents = (items, overrides = {}) => ({
  items,
  total: items.length,
  relation: 'eq',
  truncated: false,
  max_hop: items.reduce((deepest, item) => Math.max(deepest, item.hop), 0),
  kinds: ['calls', 'imports'],
  ...overrides,
});

const blast = (overrides = {}) => ({
  generation: 'g1',
  node: { ...located(7), name: 'symbol_7', end_line: 75, is_test: false },
  metrics: { in_degree: 2, out_degree: 0, ca: 2, ce: 0, instability: 0, tested_depth: null, cycle: null },
  dependents: dependents([dependent(10, 1)]),
  tests: [],
  entry_points: [],
  absence: { entry_points: 'no published entry-point rows: is_entry is unpopulated and no endpoint pass runs' },
  ...overrides,
});

const edge = (source, target, kind = 'calls') => ({ source: String(source), target: String(target), kind, weight: 1 });

describe('graph health payload contract', () => {
  it('accepts the census with its basis, relations, limits and both lists', () => {
    assert.equal(isGraphHealth(health()), true);
  });

  it('tolerates keys this page does not read yet, at any depth', () => {
    const page = health({ census_ms: 4 });
    page.basis.schema_note = 'raw/0004_graph_health';
    page.basis.blast.nodes_truncated = false;
    page.cycles[0].members[0].degree = 3;
    page.hubs[0].qn_note = 'widget';
    assert.equal(isGraphHealth(page), true);
    assert.equal(isGraphHealth(health({ hubs: [] })), true, 'an empty hub list is a measurement too');
  });

  it('rejects a payload without its generation, basis, totals, relations or limits', () => {
    assert.equal(isGraphHealth(health({ generation: undefined })), false);
    assert.equal(isGraphHealth(health({ basis: undefined })), false);
    assert.equal(isGraphHealth(health({ totals: undefined })), false);
    assert.equal(isGraphHealth(health({ relations: undefined })), false);
    assert.equal(isGraphHealth(health({ limits: {} })), false, 'a limit that is not published is not a cap');
    assert.equal(isGraphHealth(health({ cycles: undefined })), false);
  });

  it('rejects a wrongly typed relation, hub or cycle member', () => {
    assert.equal(isGraphHealth(health({ relations: { cycles: 'eq', hubs: 'eq', orphans: 'gt' } })), false);
    assert.equal(isGraphHealth(health({ hubs: [{ ...health().hubs[0], instability: '0.12' }] })), false);
    assert.equal(isGraphHealth(health({ hubs: [{ ...health().hubs[0], ca: 30.5 }] })), false);
    assert.equal(isGraphHealth(health({ cycles: [{ ...health().cycles[0], members: [located('1')] }] })), false);
    assert.equal(isGraphHealth(health({ cycles: [{ ...health().cycles[0], members_truncated: undefined }] })), false);
    assert.equal(isGraphHealth(health({ basis: { ...health().basis, blast: { nodes: 3, edges: 2, complete: 'yes' } } })), false);
  });
});

describe('orphan page payload contract', () => {
  const page = overrides => ({
    generation: 'g1',
    total: 1,
    relation: 'eq',
    items: [{ ...located(4), path: 'src/legacy/old.py', end_line: null }],
    next: null,
    ...overrides,
  });

  it('accepts a page whose next offset is a string or null', () => {
    assert.equal(isOrphanPage(page()), true);
    assert.equal(isOrphanPage(page({ next: '100', total: 1400, relation: 'gte' })), true);
    assert.equal(isOrphanPage(page({ items: [] })), true);
  });

  it('rejects a numeric offset, a missing generation and a wrongly typed row', () => {
    assert.equal(isOrphanPage(page({ next: 100 })), false, 'the offset stays a string');
    assert.equal(isOrphanPage(page({ generation: undefined })), false);
    assert.equal(isOrphanPage(page({ items: [{ ...located(4), end_line: '4' }] })), false);
    assert.equal(isOrphanPage(page({ items: [{ id: '4', qn: 'q', kind: 'function', path: 'p', start_line: 1 }] })), false);
    assert.equal(isOrphanPage(page({ total: undefined, items: [] })), false);
  });
});

describe('blast payload contract', () => {
  it('accepts a measured payload and one whose metrics the publish never wrote', () => {
    assert.equal(isGraphBlast(blast()), true);
    assert.equal(isGraphBlast(blast({ metrics: null })), true);
    assert.equal(isGraphBlast(blast({ node: { ...blast().node, name: null } })), true);
  });

  it('accepts an unmeasured ratio and an in-cycle node, and tolerates extra keys', () => {
    const unmeasured = blast({
      metrics: { in_degree: 0, out_degree: 0, ca: 0, ce: 0, instability: null, tested_depth: 0, cycle: { scc_id: 3, size: 2 } },
    });
    unmeasured.entry_points_note = 'unused';
    assert.equal(isGraphBlast(unmeasured), true);
  });

  it('rejects a payload without its generation, absence, dependents or metrics key', () => {
    assert.equal(isGraphBlast(blast({ generation: undefined })), false);
    assert.equal(isGraphBlast(blast({ absence: undefined })), false);
    assert.equal(isGraphBlast(blast({ absence: { } })), false);
    assert.equal(isGraphBlast(blast({ dependents: undefined })), false);
    assert.equal(isGraphBlast(blast({ metrics: undefined })), false, 'absent is null, never a missing key');
  });

  it('rejects a wrongly typed hop, via, test row or metrics ratio', () => {
    assert.equal(isGraphBlast(blast({ dependents: dependents([dependent(10, '1')]) })), false);
    assert.equal(isGraphBlast(blast({ dependents: dependents([dependent(10, 1, { via: 4 })]) })), false);
    assert.equal(isGraphBlast(blast({ dependents: dependents([dependent(10, 1)], { kinds: [1, 'imports'] }) })), false);
    assert.equal(isGraphBlast(blast({ tests: [{ ...located(9), hop: '1' }] })), false);
    assert.equal(isGraphBlast(blast({ metrics: { ...blast().metrics, instability: '0.4' } })), false);
    assert.equal(isGraphBlast(blast({ metrics: { ...blast().metrics, cycle: { scc_id: 1 } } })), false);
  });

  // `tests[]` is the one row the server writes without a `kind`, so a payload that reaches a test is
  // valid on exactly those five fields; demanding a sixth rejected every tested change.
  it('accepts a reached test written only as id, qn, path, start_line and hop', () => {
    const reached = { id: 9, qn: 'tests/t.rs::t', path: 'tests/t.rs', start_line: 3, hop: 1 };
    assert.equal(isGraphBlast(blast({ tests: [reached] })), true);
    assert.equal(isGraphBlast(blast({ tests: [{ ...reached, hop: null }] })), false);
  });
});

describe('blast closure', () => {
  const edges = [edge(10, 7), edge(11, 10), edge(12, 7)];
  const page = dependents([dependent(10, 1), dependent(11, 2), dependent(12, 1)]);

  it('keeps the seed at hop 0 and orients every highlighted edge towards it', () => {
    const derived = blastDerived(edges, page, 7);

    assert.equal(derived.seedId, '7', 'the seed key is a string, like the projection node ids');
    assert.equal(derived.hops.get('7'), 0);
    assert.equal(derived.hops.get('10'), 1);
    assert.equal(derived.hops.get('11'), 2);
    assert.deepEqual([...derived.nodes].sort(), ['10', '11', '12', '7'], 'nodes is the seed plus every item');
    // 7 -> 10 points away from the changed symbol, so it is not a closure edge; 10 -> 7, 12 -> 7 and
    // the deeper 11 -> 10 all run towards the seed and are.
    assert.deepEqual([...derived.edges].sort(), ['10>7:calls', '11>10:calls', '12>7:calls']);
    assert.equal(derived.truncated, false);
    assert.equal(derived.maxHop, 2);
  });

  it('never highlights a relation the walk does not follow, an unknown endpoint or a peer', () => {
    const mined = blastDerived([edge(10, 7, 'contains'), edge(10, 99), edge(10, 12), edge(7, 10)], page, 7);

    assert.equal(mined.edges.size, 0, 'containment, an unknown id, a peer and the wrong direction all stay out');
    assert.deepEqual([...mined.nodes].sort(), ['10', '11', '12', '7'], 'the highlight set is unchanged');
  });

  it('highlights only the rows a truncated page returned', () => {
    const short = dependents([dependent(10, 1)], { total: 40, truncated: true, max_hop: 1 });
    const derived = blastDerived(edges, short, 7);

    assert.deepEqual([...derived.nodes].sort(), ['10', '7']);
    assert.deepEqual([...derived.edges], ['10>7:calls']);
    assert.equal(derived.truncated, true);
    assert.equal(derived.maxHop, 1);
  });

  it('answers an empty edge set when the seed appears in no edge', () => {
    const derived = blastDerived([edge(1, 2)], dependents([]), 7);

    assert.equal(derived.edges.size, 0);
    assert.deepEqual([...derived.nodes], ['7']);
    assert.equal(derived.hops.get('7'), 0);
    assert.equal(derived.maxHop, 0);
  });

  it('reads the dependents object alone or the whole payload, and never throws on nothing', () => {
    const whole = blastDerived(edges, blast({ dependents: page }), 7);
    const alone = blastDerived(edges, page, 7);
    assert.deepEqual([...whole.edges].sort(), [...alone.edges].sort());

    const nothing = blastDerived(null, null, 7);
    assert.equal(nothing.edges.size, 0);
    assert.deepEqual([...nothing.nodes], ['7']);
    assert.equal(nothing.truncated, false);
  });
});

describe('cycle edges', () => {
  it('keys closure edges whose two endpoints the cycle set names, in the same shape', () => {
    const edges = [edge(1, 2), edge(2, 1, 'imports'), edge(1, 2, 'contains'), edge(1, 3)];

    assert.deepEqual([...cycleEdgeKeys(edges, [1, 2])].sort(), ['1>2:calls', '2>1:imports']);
    assert.deepEqual([...cycleEdgeKeys(edges, ['2', '1'])].sort(), ['1>2:calls', '2>1:imports'], 'ids are compared as text');
    assert.deepEqual([...cycleEdgeKeys(edges, [1])], []);
  });

  it('answers an empty set for a missing list or a missing cycle', () => {
    assert.equal(cycleEdgeKeys(null, [1, 2]).size, 0);
    assert.equal(cycleEdgeKeys([edge(1, 2)], null).size, 0);
  });
});

// The drawer's ordering: a component that spans files is the one to break first, and inside each
// group the payload's own order (size, then smallest member) survives because the sort is stable.
describe('cycle audit order', () => {
  const cycle = (scc, crosses) => ({ scc_id: scc, crosses_files: crosses });

  it('puts the cross-file components first and keeps the rest in payload order', () => {
    const payload = [cycle(3, true), cycle(1, false), cycle(2, true), cycle(9, false)];
    assert.deepEqual(
      cyclesForAudit(payload).map(row => row.scc_id),
      [3, 2, 1, 9],
    );
  });

  it('leaves an all-single-file or empty list in the order the publish chose', () => {
    assert.deepEqual(cyclesForAudit([cycle(4, false), cycle(5, false)]).map(row => row.scc_id), [4, 5]);
    assert.deepEqual(cyclesForAudit([]), []);
    assert.deepEqual(cyclesForAudit(null), []);
  });
});

describe('instability', () => {
  it('dashes an unmeasured ratio and refuses to call it stable', () => {
    assert.deepEqual(instabilityText(null), { text: '—', basis: 'Ca — · Ce —', stable: false });
    assert.deepEqual(
      instabilityText({ ca: 0, ce: 0, instability: null }),
      { text: '—', basis: 'Ca 0 · Ce 0', stable: false },
      'a node with no coupling was not measured, it is not a stable 0',
    );
  });

  it('renders the ratio at four decimals and judges it against the 0.30 hub bound', () => {
    assert.deepEqual(
      instabilityText({ ca: 30, ce: 4, instability: 4 / 34 }),
      { text: '0.1176', basis: 'Ca 30 · Ce 4', stable: true },
    );
    assert.equal(instabilityText({ ca: 1, ce: 2, instability: 0.3 }).stable, true, 'the bound itself is stable');
    assert.equal(instabilityText({ ca: 1, ce: 2, instability: 0.3001 }).stable, false);
    assert.equal(instabilityText({ ca: 0, ce: 2, instability: 1 }).text, '1.0000');
  });
});

describe('hop caption', () => {
  it('states the count and the depth the page reached', () => {
    assert.equal(hopCaption(dependents([dependent(10, 1)])), '1 dependent within 1 hop');
    assert.equal(hopCaption(dependents([dependent(10, 1), dependent(11, 3)])), '2 dependents within 3 hops');
    assert.equal(
      hopCaption(dependents([dependent(10, 2)], { max_hop: 2 })),
      '1 dependent within 2 hops',
      'the deepest hop is the payload\'s, not a count of rows',
    );
  });

  it('shows X of Y whenever the page is short of its total', () => {
    assert.equal(
      hopCaption(dependents([dependent(10, 1)], { total: 40, truncated: true, max_hop: 1 })),
      '1 of 40 dependents within 1 hop',
    );
    assert.equal(
      hopCaption(dependents([dependent(10, 1)], { total: 5 })),
      '1 of 5 dependents within 1 hop',
      'a short list without the flag still cannot read as the whole closure',
    );
  });

  it('says so when nothing depends on the seed', () => {
    assert.equal(hopCaption(dependents([])), 'no dependents');
    assert.equal(hopCaption(null), 'no dependents');
    assert.equal(hopCaption({}), 'no dependents');
  });
});

describe('orphan matching', () => {
  const orphan = {
    id: 4, qn: 'src/legacy/old.py::helper', kind: 'function', path: 'src/legacy/old.py', start_line: 3, end_line: null,
  };

  it('matches a trimmed, case-insensitive substring of the qn or the path', () => {
    assert.equal(orphanMatches(orphan, '  LEGACY '), true);
    assert.equal(orphanMatches(orphan, 'HELPER'), true);
    assert.equal(orphanMatches(orphan, 'old.PY'), true);
    assert.equal(orphanMatches(orphan, 'src/none'), false);
  });

  it('treats an empty or whitespace query as no filter at all', () => {
    assert.equal(orphanMatches(orphan, ''), true);
    assert.equal(orphanMatches(orphan, '   '), true);
    assert.equal(orphanMatches(orphan, undefined), true);
    assert.equal(orphanMatches(null, 'legacy'), false);
  });
});

describe('closure kinds', () => {
  it('is the two relations the walk follows, and it cannot be widened at runtime', () => {
    assert.deepEqual([...CLOSURE_KINDS], ['calls', 'imports']);
    assert.equal(Object.isFrozen(CLOSURE_KINDS), true);
  });
});
