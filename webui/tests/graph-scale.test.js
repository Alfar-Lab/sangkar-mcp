import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { NODE_RADIUS, edgeCounts, edgeRadiusScale, nodeRadius, subgraph } from '../src/pages/sangkar/helper.ts';

describe('graph node radius', () => {
  it('draws the full circle up to 400 nodes and the small one from 1 000', () => {
    assert.equal(NODE_RADIUS, 2.5);
    assert.equal(nodeRadius(400), 2.5);
    assert.equal(nodeRadius(1000), 1);
    assert.equal(nodeRadius(2000), 1);
    assert.equal(nodeRadius(0), 2.5);
    assert.equal(nodeRadius(15_000), 1);
  });

  it('keeps leaves at base size and makes hubs visibly larger even at high density', () => {
    for (const [size, base] of [[400, 2.5], [1000, 1]]) {
      const [isolated, leaf, small, medium, hub, capped, extreme] = [0, 1, 4, 8, 16, 32, 35_000]
        .map(count => nodeRadius(size) * edgeRadiusScale(count));
      assert.equal(isolated, base);
      assert.equal(leaf, base);
      assert.ok(small >= 1.75 * base);
      assert.ok(medium > small);
      assert.ok(hub > medium && hub >= 2.5 * base && hub < capped);
      assert.equal(capped, 3 * base);
      assert.equal(extreme, capped);
    }
  });

  it('shrinks smoothly between the two densities', () => {
    // 700 nodes is half way through the 400..1 000 ramp, so the circle is half way down.
    const mid = nodeRadius(700);
    assert.equal(mid, 1.75);
    assert.ok(nodeRadius(550) > mid);
    assert.ok(nodeRadius(850) < mid);
  });

  it('counts each filtered edge once per endpoint, regardless of weight', () => {
    const nodes = ['a', 'b', 'c', 'island'].map(id => ({ id }));
    const edges = [
      { source: 'a', target: 'b', kind: 'calls', weight: 20 },
      { source: 'b', target: 'b', kind: 'calls', weight: 1 },
      { source: 'c', target: 'b', kind: 'imports', weight: 1 },
      { source: 'b', target: 'missing', kind: 'calls', weight: 1 },
    ];
    const all = subgraph(nodes, edges, { families: ['calls', 'imports'] });
    const calls = subgraph(nodes, edges, { families: ['calls'] });
    assert.deepEqual(edgeCounts(all.edges), new Map([['a', 1], ['b', 3], ['c', 1]]));
    assert.deepEqual(edgeCounts(calls.edges), new Map([['a', 1], ['b', 2]]));
  });

  it('uses the full radius when the node count is invalid', () => {
    for (const count of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, -5]) {
      assert.equal(nodeRadius(count), NODE_RADIUS);
    }
  });
});
