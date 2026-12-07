import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { edgeCounts, edgeRadiusScale, subgraph } from '../src/pages/sangkar/helper.ts';

describe('graph node radius', () => {
  it('keeps leaves at base size and grows hubs up to three times the base', () => {
    const [isolated, leaf, small, medium, hub, capped, extreme] = [0, 1, 4, 8, 16, 32, 35_000].map(edgeRadiusScale);
    assert.equal(isolated, 1);
    assert.equal(leaf, 1);
    assert.ok(small >= 1.75);
    assert.ok(medium > small);
    assert.ok(hub > medium && hub >= 2.5 && hub < capped);
    assert.equal(capped, 3);
    assert.equal(extreme, capped);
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
});
