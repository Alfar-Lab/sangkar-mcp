import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { LAYOUT_SPACE, computeLayout, pullOf } from '../src/pages/sangkar/layout.ts';

const node = (id, x, y) => ({ id, kind: 'function', qn: `src/main.ts::${id}`, path: 'src/main.ts', x, y });
const edge = (source, target, kind = 'calls', weight = 1) => ({ source, target, kind, weight });
const point = (result, index) => ({ x: result.positions[2 * index], y: result.positions[2 * index + 1] });
const distance = (result, a, b) => {
  const from = point(result, a);
  const to = point(result, b);
  return Math.hypot(from.x - to.x, from.y - to.y);
};

// Deterministic pseudo-random source (LCG), so the synthetic graphs are the same on every run.
function random(seed) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

const FAMILIES = ['calls', 'contains', 'inherits', 'imports'];

function synthetic(count, edgeCount, seed) {
  const next = random(seed);
  const nodes = Array.from({ length: count }, (_, i) => ({ id: `n${i}`, kind: 'function', qn: `n${i}` }));
  const edges = Array.from({ length: edgeCount }, () => edge(
    `n${Math.floor(next() * count)}`,
    `n${Math.floor(next() * count)}`,
    FAMILIES[Math.floor(next() * FAMILIES.length)],
    1 + Math.floor(next() * 8),
  ));
  return { nodes, edges };
}

describe('graph layout determinism', () => {
  it('produces byte-identical positions for identical input', () => {
    const { nodes, edges } = synthetic(150, 320, 7);
    const warm = nodes.map((entry, i) => ({ ...entry, x: (i % 10) * 1000, y: Math.floor(i / 10) * 600 }));
    assert.deepEqual(computeLayout(warm, edges).positions, computeLayout(warm, edges).positions);
    assert.deepEqual(computeLayout(nodes, edges).positions, computeLayout(nodes, edges).positions);
  });
});

describe('graph layout warm start', () => {
  // Two published clusters in opposite corners, each internally connected. A warm start must keep them
  // as two groups; a cold spiral would be free to interleave them.
  const clusters = [
    { id: 'a', x: 800, y: 800 }, { id: 'b', x: 1300, y: 900 }, { id: 'c', x: 1000, y: 1300 },
    { id: 'd', x: 8800, y: 8800 }, { id: 'e', x: 9300, y: 8900 }, { id: 'f', x: 9000, y: 9300 },
  ];
  const clusterEdges = [
    edge('a', 'b', 'contains'), edge('b', 'c', 'contains'), edge('a', 'c', 'contains'),
    edge('d', 'e', 'contains'), edge('e', 'f', 'contains'), edge('d', 'f', 'contains'),
  ];

  it('keeps two published clusters as separate groups', () => {
    const result = computeLayout(clusters, clusterEdges);
    assert.equal(result.warm_started, true);

    const meanDistance = pairs => {
      let total = 0;
      for (const [a, b] of pairs) total += distance(result, a, b);
      return total / pairs.length;
    };
    const intra = meanDistance([[0, 1], [1, 2], [0, 2], [3, 4], [4, 5], [3, 5]]);
    const inter = meanDistance([[0, 3], [0, 4], [0, 5], [1, 3], [1, 4], [1, 5], [2, 3], [2, 4], [2, 5]]);
    assert.ok(intra < inter, `intra ${intra} inter ${inter}`);
    // The published orientation survives: the first cluster stays on the low side of the frame.
    assert.ok(point(result, 0).x < point(result, 3).x && point(result, 0).y < point(result, 3).y);
  });

  it('re-frames a corner subgraph into the full world', () => {
    const cluster = [
      { id: 'p', x: 800, y: 800 }, { id: 'q', x: 1400, y: 900 }, { id: 'r', x: 1100, y: 1100 },
    ];
    const result = computeLayout(cluster, [edge('p', 'q', 'contains'), edge('q', 'r', 'contains')]);
    assert.equal(result.warm_started, true);
    const spanX = result.bounds.max_x - result.bounds.min_x;
    const spanY = result.bounds.max_y - result.bounds.min_y;
    assert.equal(Math.max(spanX, spanY), LAYOUT_SPACE);
    assert.equal(spanX >= spanY ? result.bounds.min_x : result.bounds.min_y, 0);
    for (const value of result.positions) assert.ok(value >= 0 && value <= LAYOUT_SPACE);
  });

  it('re-frames a warm frame whose edges were all filtered out, keeping their order', () => {
    const corners = [
      { id: 'a', x: 0, y: 0 }, { id: 'b', x: 300, y: 200 },
      { id: 'c', x: 9700, y: 9800 }, { id: 'd', x: 10000, y: 10000 },
    ];
    const result = computeLayout(corners, []);
    assert.equal(result.warm_started, true);
    assert.equal(result.iterations, 0);
    assert.deepEqual(result.bounds, { min_x: 0, max_x: 10000, min_y: 0, max_y: 10000 });
    const xs = corners.map((entry, i) => result.positions[2 * i]);
    const ys = corners.map((entry, i) => result.positions[2 * i + 1]);
    for (let i = 1; i < corners.length; i += 1) {
      assert.ok(xs[i - 1] <= xs[i], 'x order changed');
      assert.ok(ys[i - 1] <= ys[i], 'y order changed');
    }
  });
});

describe('graph layout springs', () => {
  it('weights the edge families as 1.0 : 0.6 : 0.4 : 0.15', () => {
    assert.equal(pullOf('contains'), 1);
    assert.equal(pullOf('inherits'), 0.6);
    assert.equal(pullOf('implements'), 0.6);
    assert.equal(pullOf('calls'), 0.4);
    assert.equal(pullOf('imports'), 0.15);
    // An unknown kind must not vanish from the simulation; it behaves like a call.
    assert.equal(pullOf('extends'), pullOf('calls'));
    assert.equal(pullOf(undefined), pullOf('calls'));
    // Decimal ratios, so the exact binary expansions differ in the last bit.
    assert.ok(Math.abs(pullOf('contains') / pullOf('calls') - 2.5) < 1e-12);
    assert.ok(Math.abs(pullOf('inherits') / pullOf('calls') - 1.5) < 1e-12);
    assert.ok(Math.abs(pullOf('imports') / pullOf('calls') - 0.375) < 1e-12);
  });

  it('pulls connected pairs closer than disconnected ones', () => {
    // Two cliques warmed at distinct positions plus one isolated node: the intent of the server's
    // connected_closer_than_disconnected test.
    const nodes = [
      { id: 'a', x: 800, y: 800 }, { id: 'b', x: 1000, y: 900 }, { id: 'c', x: 1200, y: 700 },
      { id: 'd', x: 8800, y: 8800 }, { id: 'e', x: 9000, y: 8600 }, { id: 'f', x: 9200, y: 8900 },
      { id: 'g', x: 5000, y: 5000 },
    ];
    const edges = [
      edge('a', 'b', 'calls', 4), edge('b', 'c', 'calls', 4), edge('a', 'c', 'calls', 4),
      edge('d', 'e', 'calls', 4), edge('e', 'f', 'calls', 4), edge('d', 'f', 'calls', 4),
    ];
    const result = computeLayout(nodes, edges);
    assert.equal(result.warm_started, true);
    assert.ok(distance(result, 0, 1) < distance(result, 0, 3));
    assert.ok(distance(result, 3, 4) < distance(result, 3, 0));
  });

  it('clamps an explicit iteration budget to 1..500 and defaults by node count', () => {
    const nodes = [{ id: 'a', x: 100, y: 100 }, { id: 'b', x: 900, y: 100 }];
    const edges = [edge('a', 'b')];
    assert.equal(computeLayout(nodes, edges).iterations, 50);
    assert.equal(computeLayout(nodes, edges, { iterations: 0 }).iterations, 1);
    assert.equal(computeLayout(nodes, edges, { iterations: 7 }).iterations, 7);
    assert.equal(computeLayout(nodes, edges, { iterations: 10_000 }).iterations, 500);
  });
});

describe('graph layout degenerate input', () => {
  it('keeps coincident warm starts finite instead of exploding the quadtree', () => {
    const nodes = [
      { id: '1', x: 5000, y: 5000 }, { id: '2', x: 5000, y: 5000 }, { id: '3', x: 5000, y: 5000 },
      { id: '4', x: 0, y: 0 }, { id: '5', x: 10000, y: 10000 },
    ];
    const edges = [edge('1', '2', 'contains'), edge('2', '3', 'contains'), edge('3', '1', 'contains')];
    const result = computeLayout(nodes, edges);
    assert.equal(result.warm_started, true);
    for (const value of result.positions) {
      assert.ok(Number.isFinite(value));
      assert.ok(value >= 0 && value <= LAYOUT_SPACE);
    }
  });

  it('starts from the sunflower when every warm position is identical', () => {
    const nodes = Array.from({ length: 4 }, (_, i) => ({ id: `${i}`, x: 5000, y: 5000 }));
    const edges = [edge('0', '1'), edge('1', '2'), edge('2', '3')];
    const result = computeLayout(nodes, edges);
    assert.equal(result.warm_started, false);
    const span = Math.max(result.bounds.max_x - result.bounds.min_x, result.bounds.max_y - result.bounds.min_y);
    assert.ok(Math.abs(span - LAYOUT_SPACE) < 1e-9, `span ${span}`);
    for (const value of result.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
  });

  it('handles empty and single-node input', () => {
    const empty = computeLayout([], []);
    assert.equal(empty.positions.length, 0);
    assert.equal(empty.bounds, null);
    assert.equal(empty.warm_started, true);
    assert.equal(empty.iterations, 0);

    const single = computeLayout([{ id: 'a', x: 4321, y: 7654 }], []);
    assert.deepEqual(Array.from(single.positions), [4321, 7654]);
    assert.deepEqual(single.bounds, { min_x: 4321, max_x: 4321, min_y: 7654, max_y: 7654 });
    assert.equal(single.warm_started, true);

    // Without a published position the node takes its sunflower slot, which a one-node layout
    // normalizes to the centre, exactly like the server's layout.
    const cold = computeLayout([{ id: 'a' }], []);
    assert.equal(cold.warm_started, false);
    assert.deepEqual(Array.from(cold.positions), [5000, 5000]);
    assert.deepEqual(cold.bounds, { min_x: 5000, max_x: 5000, min_y: 5000, max_y: 5000 });
  });

  it('ignores self loops, unknown endpoints and weights that cannot pull', () => {
    const nodes = [{ id: 'a', x: 1000, y: 1000 }, { id: 'b', x: 2000, y: 1500 }, { id: 'c', x: 1500, y: 2500 }];
    const clean = computeLayout(nodes, [edge('a', 'b')], { iterations: 10 });
    const noisy = computeLayout(nodes, [
      edge('a', 'b'),
      edge('a', 'a'),
      edge('a', 'ghost'),
      edge('ghost', 'b'),
      edge('b', 'c', 'calls', 0),
      edge('b', 'c', 'calls', -2),
      edge('b', 'c', 'calls', Number.NaN),
      edge('b', 'c', 'calls', Number.POSITIVE_INFINITY),
    ], { iterations: 10 });
    assert.deepEqual(noisy.positions, clean.positions);
    assert.equal(noisy.iterations, clean.iterations);
  });
});

describe('graph layout scale', () => {
  it('lays out a 2 000-node, 5 000-edge graph in bounded time and space', () => {
    const { nodes, edges } = synthetic(2000, 5000, 42);
    const started = performance.now();
    const result = computeLayout(nodes, edges);
    const elapsed = performance.now() - started;

    assert.equal(result.positions.length, 4000);
    assert.equal(result.warm_started, false);
    assert.ok(elapsed < 3000, `layout took ${elapsed.toFixed(0)} ms`);
    for (const value of result.positions) {
      assert.ok(Number.isFinite(value));
      assert.ok(value >= 0 && value <= LAYOUT_SPACE);
    }
  });
});
