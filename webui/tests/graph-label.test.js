import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { graphLabel, labelOrder, neighbourIds, placeLabel } from '../src/pages/sangkar/helper.ts';

const node = (id, degree, x = 0, y = 0) => ({ id, degree, x, y });

describe('graph labels', () => {
  it('names a file by its basename instead of its kind', () => {
    assert.equal(graphLabel({ kind: 'file', name: 'main.py', path: 'app/main.py' }), 'main.py');
    assert.equal(graphLabel({ kind: 'file', path: 'be/src/modules/chat/service.ts' }), 'service.ts');
  });

  it('reads a callable as a call', () => {
    assert.equal(graphLabel({ kind: 'function', name: 'main' }), 'main()');
    assert.equal(graphLabel({ kind: 'method', name: 'run' }), 'run()');
    assert.equal(graphLabel({ kind: 'test', name: 'rejects stale cursors' }), 'rejects stale cursors()');
    assert.equal(graphLabel({ kind: 'endpoint', name: 'GET /api/graph/stats' }), 'GET /api/graph/stats()');
  });

  it('leaves a non-callable and an already-called name alone', () => {
    assert.equal(graphLabel({ kind: 'class', name: 'AuthRepository' }), 'AuthRepository');
    assert.equal(graphLabel({ kind: 'module', name: 'helpers' }), 'helpers');
    assert.equal(graphLabel({ kind: 'function', name: 'main(int argc)' }), 'main(int argc)');
  });

  it('falls back to the qualified name, then to the kind, and never renders empty text', () => {
    assert.equal(graphLabel({ kind: 'function', qn: 'src/main.rs::helper' }), 'src/main.rs::helper()');
    assert.equal(graphLabel({ kind: 'class' }), 'class');
    assert.equal(graphLabel(null), 'node');
  });

  it('truncates a long label so one name cannot span the canvas', () => {
    const label = graphLabel({ kind: 'function', name: 'a'.repeat(60) });
    assert.equal(label.length, 28);
    assert.ok(label.endsWith('…'));
  });

  it('places a label only where no earlier label already sits', () => {
    const placed = [];
    assert.equal(placeLabel(placed, [0, 0, 10, 10]), true);
    assert.equal(placeLabel(placed, [5, 5, 15, 15]), false, 'overlapping box is refused');
    assert.equal(placeLabel(placed, [10, 0, 20, 10]), true, 'touching edges do not collide');
    assert.equal(placeLabel(placed, [0, 11, 10, 21]), true, 'stacked below is free');
    assert.equal(placed.length, 3);
  });

  it('refuses a padded box that would touch a label it otherwise clears', () => {
    // The draw loop claims a couple of pixels around the glyphs, so neighbouring names never touch.
    const pad = ([left, top, right, bottom]) => [left - 2, top - 1, right + 2, bottom + 1];
    const placed = [];
    assert.equal(placeLabel(placed, pad([0, 0, 10, 10])), true);

    assert.equal(placeLabel([], [11, 0, 21, 10]), true, 'the bare glyph boxes sit apart');
    assert.equal(placeLabel(placed, pad([11, 0, 21, 10])), false, 'the padded boxes touch sideways');

    assert.equal(placeLabel([], [0, 11, 10, 21]), true, 'the bare glyph boxes stack apart');
    assert.equal(placeLabel(placed, pad([0, 11, 10, 21])), false, 'the padded boxes touch vertically');
  });
});

describe('graph label order', () => {
  it('puts forced nodes first regardless of degree, then sorts each group by degree', () => {
    const nodes = [node('leaf', 1), node('hub', 9), node('mid', 5)];

    assert.deepEqual(labelOrder(nodes, new Set(['leaf'])).map(entry => entry.id), ['leaf', 'hub', 'mid']);
    assert.deepEqual(labelOrder(nodes).map(entry => entry.id), ['hub', 'mid', 'leaf']);
  });

  it('breaks a degree tie by y, then x, then id', () => {
    const nodes = [node('z', 2, 10, 10), node('b', 2, 0, 4), node('a', 2, 0, 4), node('hub', 7, 99, 99), node('y', 2, 3, 4)];

    assert.deepEqual(labelOrder(nodes).map(entry => entry.id), ['hub', 'a', 'b', 'y', 'z']);
    assert.deepEqual(labelOrder(nodes, new Set(['z', 'b'])).map(entry => entry.id), ['b', 'z', 'hub', 'a', 'y']);
  });

  it('is deterministic and leaves the input array untouched', () => {
    const nodes = [node('z', 2), node('a', 2), node('m', 9)];
    const forced = new Set(['z']);

    const order = labelOrder(nodes, forced);
    assert.deepEqual(order.map(entry => entry.id), labelOrder(nodes, forced).map(entry => entry.id));
    assert.notStrictEqual(order, nodes, 'a new array comes back');
    assert.deepEqual(nodes.map(entry => entry.id), ['z', 'a', 'm'], 'the caller list keeps its order');
    assert.deepEqual([...forced], ['z'], 'the forced set is read, not written');
  });
});

describe('graph neighbour ids', () => {
  it('collects both directions and dedupes the endpoints', () => {
    const edges = [
      { source: 'a', target: 'b' },
      { source: 'b', target: 'a' },
      { source: 'c', target: 'b' },
      { source: 'b', target: 'd' },
      { source: 'x', target: 'y' },
    ];

    assert.deepEqual([...neighbourIds(edges, 'b')].sort(), ['a', 'c', 'd']);
  });

  it('drops self edges, the node itself and half-written edges', () => {
    const edges = [{ source: 'b', target: 'b' }, { source: 'b' }, { target: 'b' }, null, { source: 'b', target: 'c' }];

    assert.deepEqual([...neighbourIds(edges, 'b')], ['c']);
  });

  it('answers an empty set for a missing list, a missing id or an untouched node', () => {
    assert.equal(neighbourIds(undefined, 'b').size, 0);
    assert.equal(neighbourIds(null, 'b').size, 0);
    assert.equal(neighbourIds([], 'b').size, 0);
    assert.equal(neighbourIds([{ source: 'a', target: 'b' }], 'zz').size, 0);
    assert.equal(neighbourIds([{ source: 'a', target: 'b' }], null).size, 0);
  });
});
