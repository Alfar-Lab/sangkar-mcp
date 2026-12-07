import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { LAYOUT_SPACE, computeLayout, minimumSeparation, pullOf } from '../src/pages/sangkar/layout.ts';
import { edgeRadiusScale, fitCamera, nodeRadius } from '../src/pages/sangkar/helper.ts';

const node = (id, x, y) => ({ id, kind: 'function', qn: `src/main.ts::${id}`, path: 'src/main.ts', x, y });
const edge = (source, target, kind = 'calls', weight = 1) => ({ source, target, kind, weight });
const point = (result, index) => ({ x: result.positions[2 * index], y: result.positions[2 * index + 1] });
const distance = (result, a, b) => {
  const from = point(result, a);
  const to = point(result, b);
  return Math.hypot(from.x - to.x, from.y - to.y);
};

// Axis-aligned box around one component's points in the laid-out frame.
const boxOf = (result, indices) => {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const index of indices) {
    const { x, y } = point(result, index);
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return { minX, maxX, minY, maxY };
};

const within = box => box.minX >= 0 && box.maxX <= LAYOUT_SPACE && box.minY >= 0 && box.maxY <= LAYOUT_SPACE;

// Bounding circle around one component's points in the laid-out frame: bounding-box centre and the
// farthest member, which is what the spiral packer separates.
const circleOf = (result, indices) => {
  const box = boxOf(result, indices);
  const cx = (box.minX + box.maxX) / 2;
  const cy = (box.minY + box.maxY) / 2;
  let radius = 0;
  for (const index of indices) {
    const { x, y } = point(result, index);
    radius = Math.max(radius, Math.hypot(x - cx, y - cy));
  }
  return { cx, cy, radius };
};

const circleGap = (result, a, b) => {
  const first = circleOf(result, a);
  const second = circleOf(result, b);
  return Math.hypot(first.cx - second.cx, first.cy - second.cy) / (first.radius + second.radius);
};

const minimumDistance = result => {
  const size = result.positions.length / 2;
  let best = Infinity;
  for (let i = 0; i < size; i += 1) {
    for (let j = i + 1; j < size; j += 1) best = Math.min(best, distance(result, i, j));
  }
  return best;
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

  it('produces byte-identical positions for a multi-component dense input', () => {
    // Two cliques and a chained cluster the server published at one point: pack, relax, twice.
    const nodes = [
      { id: 'a', x: 800, y: 800 }, { id: 'b', x: 1200, y: 900 }, { id: 'c', x: 1000, y: 1200 },
      { id: 'x', x: 8800, y: 8800 }, { id: 'y', x: 9200, y: 8900 }, { id: 'z', x: 9000, y: 9200 },
    ];
    for (let i = 0; i < 40; i += 1) nodes.push(node(`d${i}`, 5000, 5000));
    const edges = [
      edge('a', 'b', 'contains'), edge('b', 'c', 'contains'), edge('a', 'c', 'contains'),
      edge('x', 'y', 'contains'), edge('y', 'z', 'contains'), edge('x', 'z', 'contains'),
    ];
    for (let i = 1; i < 40; i += 1) edges.push(edge(`d${i - 1}`, `d${i}`, 'contains'));
    const once = computeLayout(nodes, edges);
    const twice = computeLayout(nodes, edges);
    assert.equal(once.components, 3);
    assert.equal(once.packed, true);
    assert.deepEqual(once.positions, twice.positions);
    for (const value of once.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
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
    // The pack order follows the circle radius and then the smallest node index, so the published
    // reading order no longer survives (shelf packing kept it by laying the boxes out left to right).
    // What must survive is separation: the two component circles stay clear of each other.
    assert.ok(circleGap(result, [0, 1, 2], [3, 4, 5]) >= 1.15,
      `component circles touch: ${circleGap(result, [0, 1, 2], [3, 4, 5])}`);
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
    // No springs at all: every node is its own component and nothing is packed.
    assert.equal(result.components, corners.length);
    assert.equal(result.packed, false);
    assert.deepEqual(result.bounds, { min_x: 0, max_x: 10000, min_y: 0, max_y: 10000 });
    const xs = corners.map((entry, i) => result.positions[2 * i]);
    const ys = corners.map((entry, i) => result.positions[2 * i + 1]);
    for (let i = 1; i < corners.length; i += 1) {
      assert.ok(xs[i - 1] <= xs[i], 'x order changed');
      assert.ok(ys[i - 1] <= ys[i], 'y order changed');
    }
  });
});

describe('graph layout components', () => {
  it('packs two disconnected cliques into disjoint boxes', () => {
    const nodes = [
      { id: 'a', x: 800, y: 800 }, { id: 'b', x: 1200, y: 900 }, { id: 'c', x: 1000, y: 1200 },
      { id: 'x', x: 8800, y: 8800 }, { id: 'y', x: 9200, y: 8900 }, { id: 'z', x: 9000, y: 9200 },
    ];
    const edges = [
      edge('a', 'b', 'contains'), edge('b', 'c', 'contains'), edge('a', 'c', 'contains'),
      edge('x', 'y', 'contains'), edge('y', 'z', 'contains'), edge('x', 'z', 'contains'),
    ];
    const result = computeLayout(nodes, edges);
    assert.equal(result.components, 2);
    assert.equal(result.packed, true);
    assert.equal(result.warm_started, true);
    const first = boxOf(result, [0, 1, 2]);
    const second = boxOf(result, [3, 4, 5]);
    for (const box of [first, second]) assert.ok(within(box), `box outside the frame ${JSON.stringify(box)}`);
    // Two component circles keep a positive gap on at least one axis, so two disconnected cliques
    // cannot bleed into each other.
    const gapOnX = Math.max(first.minX - second.maxX, second.minX - first.maxX);
    const gapOnY = Math.max(first.minY - second.maxY, second.minY - first.maxY);
    assert.ok(Math.max(gapOnX, gapOnY) > 0, `boxes intersect: ${JSON.stringify([first, second])}`);
    // The per-component budget is the floor of the ladder, and an explicit budget applies to every
    // component with the largest one reported back.
    assert.equal(result.iterations, 30);
    assert.equal(computeLayout(nodes, edges, { iterations: 7 }).iterations, 7);
  });

  it('keeps a twelve-triple subgraph off a hollow ring', () => {
    // Twelve little published clusters near the middle of the frame: one global repulsion used to
    // settle them all on a shared radius, leaving the middle of the canvas empty.
    const shape = [[-140, -80], [140, -80], [0, 170]];
    const nodes = [];
    const edges = [];
    for (let t = 0; t < 12; t += 1) {
      const angle = (t / 12) * Math.PI * 2;
      const centreX = LAYOUT_SPACE / 2 + 1500 * Math.cos(angle);
      const centreY = LAYOUT_SPACE / 2 + 1500 * Math.sin(angle);
      for (let k = 0; k < 3; k += 1) {
        nodes.push(node(`t${t}n${k}`, centreX + shape[k][0], centreY + shape[k][1]));
      }
      edges.push(
        edge(`t${t}n0`, `t${t}n1`),
        edge(`t${t}n1`, `t${t}n2`),
        edge(`t${t}n0`, `t${t}n2`),
      );
    }
    const result = computeLayout(nodes, edges);
    assert.equal(result.components, 12);
    assert.equal(result.packed, true);
    const centre = LAYOUT_SPACE / 2;
    let nearest = Infinity;
    for (let i = 0; i < nodes.length; i += 1) {
      const { x, y } = point(result, i);
      nearest = Math.min(nearest, Math.hypot(x - centre, y - centre));
    }
    assert.ok(nearest <= 0.15 * LAYOUT_SPACE, `nearest node ${nearest} from the centre`);
    const span = Math.max(result.bounds.max_x - result.bounds.min_x, result.bounds.max_y - result.bounds.min_y);
    assert.equal(span, LAYOUT_SPACE);
    for (const value of result.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
  });

  it('packs eleven disconnected clusters as clear circles instead of shelf rows', () => {
    // Eleven four-node clusters warmed on a ring: the shape one global repulsion turned into a hollow
    // circle. Every pair of final bounding circles must stay apart, and the centres must spread in both
    // dimensions, because shelf packing collapsed this same input into a handful of rows - the uniform
    // tile look the spiral replaces.
    const shape = [[-120, -70], [130, -90], [10, 160], [170, 60]];
    const clusters = 11;
    const nodes = [];
    const edges = [];
    for (let c = 0; c < clusters; c += 1) {
      const angle = (c / clusters) * Math.PI * 2;
      const centreX = LAYOUT_SPACE / 2 + 1200 * Math.cos(angle);
      const centreY = LAYOUT_SPACE / 2 + 1200 * Math.sin(angle);
      for (let k = 0; k < 4; k += 1) nodes.push(node(`c${c}n${k}`, centreX + shape[k][0], centreY + shape[k][1]));
      edges.push(
        edge(`c${c}n0`, `c${c}n1`, 'contains'),
        edge(`c${c}n1`, `c${c}n2`, 'contains'),
        edge(`c${c}n2`, `c${c}n3`, 'contains'),
        edge(`c${c}n0`, `c${c}n3`, 'contains'),
      );
    }
    const result = computeLayout(nodes, edges);
    assert.equal(result.components, clusters);
    assert.equal(result.packed, true);
    const members = c => [4 * c, 4 * c + 1, 4 * c + 2, 4 * c + 3];
    const circles = Array.from({ length: clusters }, (_, c) => circleOf(result, members(c)));
    for (let i = 0; i < circles.length; i += 1) {
      for (let j = i + 1; j < circles.length; j += 1) {
        const centreDistance = Math.hypot(circles[i].cx - circles[j].cx, circles[i].cy - circles[j].cy);
        const needed = 1.15 * (circles[i].radius + circles[j].radius);
        // 1.15 rather than the packer's 1.25: normalisation scales every coordinate uniformly, so the
        // ratio holds, and the light relaxation afterwards must not close it further than this.
        assert.ok(centreDistance >= needed,
          `circles ${i} and ${j} touch: ${centreDistance} for ${needed}`);
      }
    }
    const span = Math.max(result.bounds.max_x - result.bounds.min_x, result.bounds.max_y - result.bounds.min_y);
    const rows = new Set(circles.map(circle => Math.floor(circle.cy / (0.01 * span))));
    assert.ok(rows.size >= 0.6 * clusters,
      `only ${rows.size} distinct rows of ${clusters}: the pack fell back to shelf rows`);
    for (const value of result.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
  });

  it('fills the pack instead of ringing the rim when component sizes differ', () => {
    // Twenty-one clusters, 80 nodes down to 2, warmed on a ring. A largest-first rim placement leaves
    // the middle empty: measured here its median centre distance from the biggest island is 0.89 of the
    // pack radius. Restarting the spiral at the origin for each island fills the gaps and brings the
    // median to 0.70, so the pack reads as a disc rather than a rim around a hole.
    const sizes = [80, 60, 50, 40, 35, 30, 25, 20, 18, 16, 14, 12, 10, 9, 8, 7, 6, 5, 4, 3, 2];
    const nodes = [];
    const edges = [];
    const membersOf = [];
    let next = 0;
    for (let c = 0; c < sizes.length; c += 1) {
      const angle = (c / sizes.length) * Math.PI * 2;
      const centreX = LAYOUT_SPACE / 2 + 2500 * Math.cos(angle);
      const centreY = LAYOUT_SPACE / 2 + 2500 * Math.sin(angle);
      const members = [];
      for (let k = 0; k < sizes[c]; k += 1) {
        const a = (k / sizes[c]) * Math.PI * 2;
        members.push(next);
        nodes.push(node(`c${c}n${k}`, centreX + 60 * Math.cos(a), centreY + 60 * Math.sin(a)));
        next += 1;
      }
      for (let k = 1; k < members.length; k += 1) edges.push(edge(`c${c}n0`, `c${c}n${k}`, 'contains'));
      membersOf.push(members);
    }
    const result = computeLayout(nodes, edges);
    assert.equal(result.components, sizes.length);
    assert.equal(result.packed, true);
    const circles = membersOf.map(members => circleOf(result, members));
    // The largest island is placed first and seeds the pack, so distances are measured from its centre.
    const origin = circles[0];
    const distances = circles.map(circle => Math.hypot(circle.cx - origin.cx, circle.cy - origin.cy));
    const span = Math.max(...distances);
    const normalized = distances.map(distance => distance / span).sort((a, b) => a - b);
    const median = normalized[Math.floor(normalized.length / 2)];
    assert.ok(median <= 0.8, `median centre distance ${median} of the pack radius: the middle is empty`);
    for (const value of result.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
  });

  it('keeps the global pass for a single component', () => {
    const nodes = Array.from({ length: 60 }, (_, i) => node(`c${i}`, (i % 8) * 1200, Math.floor(i / 8) * 1400));
    const edges = Array.from({ length: 59 }, (_, i) => edge(`c${i}`, `c${i + 1}`, 'calls', 1 + (i % 3)));
    const result = computeLayout(nodes, edges);
    assert.equal(result.components, 1);
    assert.equal(result.packed, false);
    assert.equal(result.warm_started, true);
    assert.equal(result.iterations, 50);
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
    // Two cliques warmed at distinct positions plus a weakly imported node: the intent of the server's
    // connected_closer_than_disconnected test. The node is attached instead of left isolated because a
    // disconnected component now packs as its own box, where a cross-box pair can be closer than the
    // spread inside a clique; the spring strength itself is what this test is about.
    const nodes = [
      { id: 'a', x: 800, y: 800 }, { id: 'b', x: 1000, y: 900 }, { id: 'c', x: 1200, y: 700 },
      { id: 'd', x: 8800, y: 8800 }, { id: 'e', x: 9000, y: 8600 }, { id: 'f', x: 9200, y: 8900 },
      { id: 'g', x: 5000, y: 5000 },
    ];
    const edges = [
      edge('a', 'b', 'calls', 4), edge('b', 'c', 'calls', 4), edge('a', 'c', 'calls', 4),
      edge('d', 'e', 'calls', 4), edge('e', 'f', 'calls', 4), edge('d', 'f', 'calls', 4),
      edge('g', 'a', 'imports', 1),
    ];
    const result = computeLayout(nodes, edges);
    assert.equal(result.warm_started, true);
    assert.ok(distance(result, 0, 1) < distance(result, 0, 3));
    assert.ok(distance(result, 3, 4) < distance(result, 3, 0));
  });

  it('pulls a same-file pair harder than an equally weighted pair across directories', () => {
    // Four nodes, two equally weighted `calls` springs: `m0`/`m1` share a file, `d0`/`d1` live in
    // different directories. The only difference between the runs is the `path` field, so any distance
    // change is the module boost (MODULE_PULL) and not the topology or the warm start.
    const nodes = [
      { id: 'm0', x: 4000, y: 4200, path: 'src/core/alpha.ts' },
      { id: 'm1', x: 4600, y: 4400, path: 'src/core/alpha.ts' },
      { id: 'd0', x: 5400, y: 4600, path: 'src/left/one.ts' },
      { id: 'd1', x: 6000, y: 4800, path: 'src/right/two.ts' },
    ];
    const edges = [
      edge('m0', 'm1', 'calls', 4), edge('d0', 'd1', 'calls', 4), edge('m0', 'd0', 'calls', 4),
    ];
    const sameFile = computeLayout(nodes, edges, { iterations: 60 });
    // The parent-directory half of the rule: two files of one directory layer like one file does.
    const sameDirectory = computeLayout(nodes.map((entry, i) => (
      i < 2 ? { ...entry, path: `src/core/${i}.ts` } : entry
    )), edges, { iterations: 60 });
    // Control: every node in its own directory, so no edge is boosted and the two springs are equal.
    const spread = computeLayout(nodes.map((entry, i) => ({ ...entry, path: `p${i}/f${i}.ts` })), edges,
      { iterations: 60 });
    // `file` is the projection's fallback for the path: dropping `path` for `file` must change nothing.
    const byFile = computeLayout(nodes.map(({ path, ...entry }) => ({ ...entry, file: path })), edges,
      { iterations: 60 });

    const modulePair = distance(sameFile, 0, 1);
    const crossPair = distance(sameFile, 2, 3);
    assert.ok(modulePair < crossPair, `same file ${modulePair} cross-module ${crossPair}`);
    // The boost is what closes the module pair: unboosted, the same two pairs stay within a few percent
    // of each other, so the layering (a module spring stronger than the same kind across modules) is
    // what separates them, not the graph shape.
    assert.ok(Math.abs(distance(spread, 0, 1) - distance(spread, 2, 3)) < 0.1 * distance(spread, 2, 3));
    assert.ok(modulePair < 0.8 * distance(spread, 0, 1), `module ${modulePair} control ${distance(spread, 0, 1)}`);
    assert.deepEqual(sameDirectory.positions, sameFile.positions);
    assert.deepEqual(byFile.positions, sameFile.positions);
    // An endpoint the projection never attributed is not boosted: two pathless pairs stay the control.
    const pathless = computeLayout(nodes.map(({ path, ...entry }) => entry), edges, { iterations: 60 });
    assert.deepEqual(pathless.positions, spread.positions);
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

describe('graph layout overlap', () => {
  it('derives the minimum separation from the node footprint and the frame density', () => {
    // 2 * 4 px radius * 1.25 padding at the 900 px reference canvas.
    const footprint = 2 * 4 * 1.25 * (LAYOUT_SPACE / 900);
    assert.equal(minimumSeparation(400), footprint);
    assert.equal(minimumSeparation(2000), footprint);
    assert.equal(minimumSeparation(15_000), (1.15 * LAYOUT_SPACE) / Math.sqrt(15_000));
    assert.ok(minimumSeparation(15_000) < footprint, 'the density cap must bite at 15 000 nodes');
    assert.ok(Math.abs(minimumSeparation(400, 3.6) - 2 * 4 * 3.6 * (LAYOUT_SPACE / 900)) < 1e-9);
    assert.equal(minimumSeparation(400, 0), footprint, 'an unusable padding keeps the default');
    assert.equal(minimumSeparation(0), 0);
  });

  it('clears the circles around a hub without pushing equally spaced small nodes apart', () => {
    const nodes = [node('hub', 3000, 3000), node('near', 3250, 3000),
      node('small-a', 7000, 7000), node('small-b', 7250, 7000),
      node('far-a', 0, 0), node('far-b', 10000, 10000)];
    // Distinct loop relations grow the hub without adding springs or changing the seed geometry.
    const edges = Array.from({ length: 32 }, () => edge('hub', 'hub'));
    const viewport = { width: 860, height: 448 };
    const base = nodeRadius(nodes.length, 1, 1);
    const radiusSum = base * (edgeRadiusScale(edges.length) + 1);
    const before = computeLayout(nodes, edges, { viewport, preventOverlap: false });
    const after = computeLayout(nodes, edges, { viewport });
    const screenDistance = result => distance(result, 0, 1) * fitCamera(result.bounds, viewport.width, viewport.height).zoom;
    assert.ok(screenDistance(before) < radiusSum, 'fixture starts with overlapping circles');
    assert.ok(screenDistance(after) > radiusSum, 'hub and neighbour have a visible gap at final fit');
    assert.equal(distance(after, 2, 3), distance(before, 2, 3));
    const tall = computeLayout(nodes, edges, { viewport: { width: 860, height: 860 } });
    assert.equal(distance(tall, 0, 1), distance(before, 0, 1), 'a roomier canvas does not need the nudge');
    const invalid = computeLayout(nodes, edges, { viewport: { width: Infinity, height: 1 } });
    assert.deepEqual(invalid.positions, computeLayout(nodes, edges).positions);
  });

  it('separates a cluster whose warm coordinates coincide', () => {
    // Forty symbols the server published at one point, chained, with two distant anchors setting the
    // frame. Coincident bodies feel no repulsion, so only the overlap pass can uncover them.
    const cluster = 40;
    const nodes = [];
    for (let i = 0; i < cluster; i += 1) nodes.push(node(`c${i}`, 5000, 5000));
    nodes.push(node('far-a', 0, 0), node('far-b', 10000, 10000));
    const edges = [];
    for (let i = 1; i < cluster; i += 1) edges.push(edge(`c${i - 1}`, `c${i}`, 'contains', 2));
    edges.push(edge('c0', 'far-a', 'contains', 2), edge('c0', 'far-b', 'contains', 2));

    const separation = minimumSeparation(nodes.length);
    const relaxed = computeLayout(nodes, edges);
    const free = computeLayout(nodes, edges, { preventOverlap: false });
    assert.equal(relaxed.components, 1);
    // Bounded sweeps should clear the worst overlap without guaranteeing a perfect packing.
    assert.ok(minimumDistance(relaxed) >= 0.75 * separation,
      `min distance ${minimumDistance(relaxed)} for separation ${separation}`);
    assert.ok(minimumDistance(free) < 0.75 * separation,
      `without the pass the cluster stays dense: ${minimumDistance(free)}`);
    assert.notDeepEqual(relaxed.positions, free.positions);
    for (const value of relaxed.positions) assert.ok(Number.isFinite(value) && value >= 0 && value <= LAYOUT_SPACE);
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
