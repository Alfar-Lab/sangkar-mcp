import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { NODE_RADIUS, edgeCounts, edgeRadiusScale, nodeRadius, subgraph } from '../src/pages/sangkar/helper.ts';

describe('graph node radius', () => {
  it('draws the full circle up to 400 nodes and the small one from 1 000', () => {
    assert.equal(NODE_RADIUS, 4);
    assert.equal(nodeRadius(400, 1, 1), 4);
    assert.equal(nodeRadius(1000, 1, 1), 2);
    assert.equal(nodeRadius(2000, 1, 1), 2);
    // Below the density floor and above the ceiling are the same value: the clamp holds.
    assert.equal(nodeRadius(0, 1, 1), 4);
    assert.equal(nodeRadius(15_000, 1, 1), 2);
  });

  it('keeps leaves at base size and makes hubs visibly larger even at high density', () => {
    for (const [size, base] of [[400, 4], [1000, 2]]) {
      const [isolated, leaf, small, medium, hub, capped, extreme] = [0, 1, 4, 8, 16, 32, 35_000]
        .map(count => nodeRadius(size, 1, 1) * edgeRadiusScale(count));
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
    const mid = nodeRadius(700, 1, 1);
    assert.ok(mid > 2 && mid < 4, `mid density ${mid}`);
    assert.equal(mid, 3);
    assert.ok(nodeRadius(550, 1, 1) > mid);
    assert.ok(nodeRadius(850, 1, 1) < mid);
  });

  it('grows back to the full circle at four times the fit zoom', () => {
    assert.equal(nodeRadius(2000, 1, 1), 2);
    assert.equal(nodeRadius(2000, 2, 1), 3);
    assert.equal(nodeRadius(2000, 4, 1), 4);
    // Past four times the fit it stays at the full circle.
    assert.equal(nodeRadius(2000, 16, 1), 4);
    // Zoomed out below the fit, a dense graph draws its smallest circles.
    assert.equal(nodeRadius(2000, 0.25, 1), 2);
    assert.equal(nodeRadius(2000, 0.01, 1), 2);
    // A zoom of one against a fit of a quarter is four times the fit, so the full circle is back.
    assert.equal(nodeRadius(2000, 1, 0.25), 4);
  });

  it('never goes backwards as the zoom grows', () => {
    let previous = 0;
    for (const zoom of [0.01, 0.1, 0.25, 0.5, 1, 2, 3, 4, 8, 64]) {
      const radius = nodeRadius(2000, zoom, 1);
      assert.ok(radius >= previous, `radius fell from ${previous} to ${radius} at zoom ${zoom}`);
      previous = radius;
    }
    assert.equal(previous, 4);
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

  it('returns a finite radius in range for inputs it cannot use', () => {
    // An unknown fit means there is no ratio to zoom against, so the circle is drawn at full size.
    assert.equal(nodeRadius(2000, 1, 0), 4);
    assert.equal(nodeRadius(2000, 0, 1), 4);
    assert.equal(nodeRadius(2000, 1, Number.NaN), 4);
    assert.equal(nodeRadius(2000, Number.NaN, 1), 4);
    for (const [count, zoom, fit] of [
      [Number.NaN, 1, 1],
      [Number.POSITIVE_INFINITY, 1, 1],
      [Number.NEGATIVE_INFINITY, 1, 1],
      [2000, Number.POSITIVE_INFINITY, 1],
      [2000, 1, Number.POSITIVE_INFINITY],
      [-5, -1, -1],
    ]) {
      const radius = nodeRadius(count, zoom, fit);
      assert.ok(Number.isFinite(radius), `radius ${radius} for ${[count, zoom, fit]}`);
      assert.ok(radius >= 2 && radius <= 4, `radius ${radius} for ${[count, zoom, fit]}`);
    }
  });
});
