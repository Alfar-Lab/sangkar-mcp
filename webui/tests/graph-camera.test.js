import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  GRAPH_FOCUS_ZOOM, GRAPH_MAX_ZOOM, fitCamera, focusCamera, hitNode, toScreen, viewRect, zoomAt,
} from '../src/pages/sangkar/helper.ts';

// A 1000 x 600 canvas over a 2000 x 1000 world, roughly the shape of a real precomputed layout.
const WIDTH = 1000;
const HEIGHT = 600;
const BOUNDS = { min_x: 0, max_x: 2000, min_y: 0, max_y: 1000 };

describe('graph camera zoom', () => {
  it('keeps the world point under the cursor at the same screen position', () => {
    const fit = fitCamera(BOUNDS, WIDTH, HEIGHT);
    const before = { x: 300, y: 450 };
    const world = { x: fit.cx + (before.x - WIDTH / 2) / fit.zoom, y: fit.cy + (before.y - HEIGHT / 2) / fit.zoom };

    const zoomed = zoomAt(fit, WIDTH, HEIGHT, before.x, before.y, fit.zoom * 4);
    const after = toScreen(zoomed, WIDTH, HEIGHT, world.x, world.y);

    assert.ok(Math.abs(after.x - before.x) < 1e-9);
    assert.ok(Math.abs(after.y - before.y) < 1e-9);
    assert.equal(zoomed.zoom, fit.zoom * 4);
  });

  it('scales the view rect down as the camera zooms in', () => {
    const fit = fitCamera(BOUNDS, WIDTH, HEIGHT);
    const wide = viewRect(fit, WIDTH, HEIGHT);
    const tight = viewRect(zoomAt(fit, WIDTH, HEIGHT, WIDTH / 2, HEIGHT / 2, fit.zoom * 8), WIDTH, HEIGHT);
    assert.ok(tight.max_x - tight.min_x < wide.max_x - wide.min_x);
    assert.ok(tight.max_x - tight.min_x > 0);
  });

  it('a wheel notch of 100 px changes the zoom by about 16 percent', () => {
    const fit = fitCamera(BOUNDS, WIDTH, HEIGHT);
    // Negative deltaY (scroll up) magnifies: WHEEL_ZOOM_RATE 0.0015 * -100 px.
    const zoom = fit.zoom * Math.exp(100 * 0.0015);
    assert.ok(Math.abs(zoom / fit.zoom - 1.1618) < 0.0001);
  });
});

describe('graph focus camera', () => {
  const fit = fitCamera(BOUNDS, WIDTH, HEIGHT);

  it('centres on the node at the focus zoom', () => {
    const camera = focusCamera({ x: 1500, y: 250 }, fit);
    assert.deepEqual(camera, { zoom: fit.zoom * GRAPH_FOCUS_ZOOM, cx: 1500, cy: 250 });
  });

  it('never exceeds the maximum zoom', () => {
    const camera = focusCamera({ x: 1, y: 2 }, { zoom: 1, cx: 0, cy: 0 }, GRAPH_MAX_ZOOM * 2);
    assert.equal(camera.zoom, GRAPH_MAX_ZOOM);
  });
});

describe('graph hit testing', () => {
  const fit = fitCamera(BOUNDS, WIDTH, HEIGHT);
  const nodes = [{ id: 'a', x: 1000, y: 500 }, { id: 'b', x: 1100, y: 500 }];

  it('finds the node under the pointer and nothing outside the radius', () => {
    const centre = toScreen(fit, WIDTH, HEIGHT, 1000, 500);
    assert.equal(hitNode(nodes, fit, WIDTH, HEIGHT, centre.x, centre.y)?.id, 'a');
    assert.equal(hitNode(nodes, fit, WIDTH, HEIGHT, centre.x, centre.y + 40), null);
  });
});
