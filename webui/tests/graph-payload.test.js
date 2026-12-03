import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { isGraphNeighbors, isGraphViewport } from '../src/pages/sangkar/helper.ts';

const node = (id, x, y) => ({
  id, kind: 'function', name: id, qn: `src/main.ts::${id}`, path: 'src/main.ts',
  start_line: 1, end_line: 2, x, y, degree: 1,
});
const viewport = edges => ({
  generation: 'g1', nodes: [node('1', 0, 0), node('2', 100, 0)], edges, truncated: false, edges_truncated: false,
});

describe('graph payload contract', () => {
  it('accepts a viewport whose edges carry the relation kind', () => {
    // The canvas styles calls apart from containment, inheritance, imports and implementation, so
    // an edge without its kind would draw with the wrong weight.
    assert.equal(isGraphViewport(viewport([{ source: '1', target: '2', kind: 'contains', weight: 1 }])), true);
    assert.equal(isGraphViewport(viewport([{ source: '1', target: '2', kind: 'calls', weight: 3 }])), true);
  });

  it('rejects a viewport whose edges lost their kind', () => {
    assert.equal(isGraphViewport(viewport([{ source: '1', target: '2', weight: 1 }])), false);
    assert.equal(isGraphViewport(viewport([{ source: '1', target: '2', kind: 4, weight: 1 }])), false);
  });

  it('accepts one-hop neighbours with the strongest relation kind and rejects a kindless pair', () => {
    const fresh = {
      generation: 'g1', node: node('2', 100, 0),
      incoming: [{ node: node('1', 0, 0), kind: 'calls', weight: 3 }],
      outgoing: [{ node: node('3', 200, 0), kind: 'contains', weight: 1 }],
    };
    assert.equal(isGraphNeighbors(fresh), true);
    assert.equal(isGraphNeighbors({ ...fresh, incoming: [{ node: node('1', 0, 0), weight: 3 }] }), false);
  });
});
