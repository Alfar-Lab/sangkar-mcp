import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { graphLabel, placeLabel } from '../src/pages/sangkar/helper.ts';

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
});
