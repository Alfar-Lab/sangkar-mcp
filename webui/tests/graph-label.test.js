import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { graphLabel } from '../src/pages/sangkar/helper.ts';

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
});
