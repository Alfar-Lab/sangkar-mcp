import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { hopSegments } from '../src/pages/sangkar/helper.ts';

const centre = { id: '2', x: 100, y: 0 };
const neighbour = (id, extra = {}) => ({ node: { id, kind: 'function', name: id, ...extra }, weight: 1 });
const focus = (incoming, outgoing) => ({ id: '2', node: centre, incoming, outgoing });

describe('graph 1-hop segments', () => {
  it('draws a line to a neighbour outside the viewport when it carries a position', () => {
    // The bug: only the focused node had coordinates, so a focused symbol whose callers sat off
    // screen showed no edges at all.
    const segments = hopSegments(focus([neighbour('1', { x: -4000, y: 900 })], []), new Map([['2', centre]]));

    assert.equal(segments.length, 1);
    assert.deepEqual(segments[0].from, { id: '1', kind: 'function', name: '1', x: -4000, y: 900 });
    assert.deepEqual(segments[0].to, centre);
    assert.equal(segments[0].related, '1');
  });

  it('points outgoing hops away from the centre and prefers the viewport copy of a neighbour', () => {
    const inView = { id: '3', x: 250, y: 40 };
    const segments = hopSegments(
      focus([], [neighbour('3', { x: -1, y: -1 })]),
      new Map([['2', centre], ['3', inView]]),
    );

    assert.deepEqual(segments[0].from, centre);
    assert.deepEqual(segments[0].to, inView);
  });

  it('skips a neighbour without a position and answers nothing without a focus', () => {
    assert.deepEqual(hopSegments(focus([neighbour('9')], []), new Map([['2', centre]])), []);
    assert.deepEqual(hopSegments(null, new Map([['2', centre]])), []);
    assert.deepEqual(hopSegments(focus([], []), new Map()), []);
  });
});
