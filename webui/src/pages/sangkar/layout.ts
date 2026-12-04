// Deterministic weighted force-directed layout for the dashboard. Pure: no DOM, no clock and no
// randomness, so a Worker can run it off the main thread and identical input yields identical output.
//
// The force model is the server layout's (rust/crates/sangkar-index/src/layout.rs): Barnes-Hut
// repulsion over a quadtree, springs proportional to `ln(1 + weight)` scaled by an edge-kind pull, and
// a weak gravity. Published coordinates seed the run after a similarity transform into the server's
// initial frame, so the filter keeps the spatial structure the server published; the result is always
// normalized back into `0..LAYOUT_SPACE` so every filter lands in the world the camera understands.

export const LAYOUT_SPACE = 10_000;

// A containment edge should hold a file's symbols together harder than a call; an import is the
// weakest evidence of proximity. Unknown kinds pull like a call (see `pullOf`).
export const KIND_PULL = Object.freeze({
  contains: 1.0,
  inherits: 0.6,
  implements: 0.6,
  calls: 0.4,
  imports: 0.15,
});

const DEFAULT_PULL = KIND_PULL.calls;
const THETA = 0.8;
const THETA_SQUARED = THETA * THETA;
const GRAVITY = 0.02;
// Depth cap for quadtree splits: bodies that still share a leaf past this depth stay in one leaf
// range, which is how coincident points avoid infinite recursion.
const MAX_DEPTH = 40;
const GOLDEN_ANGLE = 2.399963229728653;
const MIN_ITERATIONS = 1;
const MAX_ITERATIONS = 500;
const DEFAULT_MIN_ITERATIONS = 50;
const DEFAULT_MAX_ITERATIONS = 80;

export function pullOf(kind) {
  return typeof kind === 'string' && Object.hasOwn(KIND_PULL, kind) ? KIND_PULL[kind] : DEFAULT_PULL;
}

// Sunflower slot for one index: the same spiral the server uses, so a node the server never
// positioned still has a stable place.
function placeOnSpiral(positions, i) {
  const radius = Math.sqrt(i + 0.5);
  const angle = i * GOLDEN_ANGLE;
  positions[2 * i] = radius * Math.cos(angle);
  positions[2 * i + 1] = radius * Math.sin(angle);
}

function growInt32(from, capacity) {
  const to = new Int32Array(capacity);
  to.set(from);
  return to;
}

function growFloat64(from, capacity) {
  const to = new Float64Array(capacity);
  to.set(from);
  return to;
}

/**
 * Barnes-Hut tree over interleaved positions, in preallocated typed arrays.
 *
 * The body order is partitioned down the tree (a counting sort per cell), so every leaf owns a
 * contiguous range of `order`. That keeps the build sequential and makes the leaf walk in `repel`
 * read the body list linearly instead of following a pointer chain. Cell data, centre of mass and
 * size are packed per cell because a cell is read far more often than it is written.
 */
class Quadtree {
  count;
  sumX;
  sumY;
  // Per cell, packed: centre x, centre y, squared cell size, body count. One array keeps a traversal
  // step within one or two cache lines instead of touching four.
  data;
  // First of four contiguous children, or -1 for a leaf.
  kids;
  // Bit `q` set when quadrant `q` holds at least one body.
  occupied;
  leafStart;
  leafEnd;
  order;
  scratch;
  pos;
  stack;
  // Build stack: cell index plus the body range it still has to partition.
  buildCell;
  buildLow;
  buildHigh;
  buildX;
  buildY;
  buildHalf;
  buildDepth;
  capacity;
  cells;
  cx;
  cy;
  radius;

  constructor(size) {
    this.capacity = Math.max(16, size * 4);
    this.count = new Int32Array(this.capacity);
    this.sumX = new Float64Array(this.capacity);
    this.sumY = new Float64Array(this.capacity);
    this.data = new Float64Array(this.capacity * 4);
    this.kids = new Int32Array(this.capacity);
    this.occupied = new Int32Array(this.capacity);
    this.leafStart = new Int32Array(this.capacity);
    this.leafEnd = new Int32Array(this.capacity);
    this.order = new Int32Array(size);
    for (let i = 0; i < size; i += 1) this.order[i] = i;
    this.scratch = new Int32Array(size);
    // Depth-first traversal keeps at most three pending siblings per level.
    const stackSize = MAX_DEPTH * 4 + 8;
    this.stack = new Int32Array(stackSize);
    this.buildCell = new Int32Array(stackSize);
    this.buildLow = new Int32Array(stackSize);
    this.buildHigh = new Int32Array(stackSize);
    this.buildX = new Float64Array(stackSize);
    this.buildY = new Float64Array(stackSize);
    this.buildHalf = new Float64Array(stackSize);
    this.buildDepth = new Int32Array(stackSize);
    this.cells = 0;
    this.cx = 0;
    this.cy = 0;
    this.radius = 1;
  }

  grow() {
    const capacity = this.capacity * 2;
    this.count = growInt32(this.count, capacity);
    this.sumX = growFloat64(this.sumX, capacity);
    this.sumY = growFloat64(this.sumY, capacity);
    this.data = growFloat64(this.data, capacity * 4);
    this.kids = growInt32(this.kids, capacity);
    this.occupied = growInt32(this.occupied, capacity);
    this.leafStart = growInt32(this.leafStart, capacity);
    this.leafEnd = growInt32(this.leafEnd, capacity);
    this.capacity = capacity;
  }

  build(pos) {
    this.pos = pos;
    const size = pos.length / 2;
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (let i = 0; i < size; i += 1) {
      const x = pos[2 * i];
      const y = pos[2 * i + 1];
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    this.radius = Math.max(Math.max(maxX - minX, maxY - minY) / 2, 1);
    this.cx = (minX + maxX) / 2;
    this.cy = (minY + maxY) / 2;
    this.cells = 1;
    this.descend(0, 0, size, this.cx, this.cy, this.radius, 0);

    // Centre of mass, once per build instead of once per visit.
    const count = this.count;
    const data = this.data;
    const sumX = this.sumX;
    const sumY = this.sumY;
    for (let cell = 0; cell < this.cells; cell += 1) {
      const bodies = count[cell];
      const at = 4 * cell;
      data[at + 3] = bodies;
      if (bodies > 0) {
        const inv = 1 / bodies;
        data[at] = sumX[cell] * inv;
        data[at + 1] = sumY[cell] * inv;
      }
    }
  }

  // Partitions `order[low, high)` by quadrant and recurses into the four children. Iterative: the
  // build stack is preallocated, so a build allocates nothing.
  descend(root, low, high, cx, cy, half, depth) {
    this.buildCell[0] = root;
    this.buildLow[0] = low;
    this.buildHigh[0] = high;
    this.buildX[0] = cx;
    this.buildY[0] = cy;
    this.buildHalf[0] = half;
    this.buildDepth[0] = depth;
    let top = 1;
    while (top > 0) {
      top -= 1;
      const cell = this.buildCell[top];
      const lo = this.buildLow[top];
      const hi = this.buildHigh[top];
      const x = this.buildX[top];
      const y = this.buildY[top];
      const h = this.buildHalf[top];
      const level = this.buildDepth[top];
      const bodies = hi - lo;
      const pos = this.pos;
      this.count[cell] = bodies;
      if (bodies === 0) continue;
      let sx = 0;
      let sy = 0;
      if (bodies === 1 || level >= MAX_DEPTH) {
        for (let k = lo; k < hi; k += 1) {
          const body = this.order[k];
          sx += pos[2 * body];
          sy += pos[2 * body + 1];
        }
        this.sumX[cell] = sx;
        this.sumY[cell] = sy;
        this.kids[cell] = -1;
        this.leafStart[cell] = lo;
        this.leafEnd[cell] = hi;
        this.data[4 * cell + 2] = 4 * h * h;
        continue;
      }
      let n0 = 0;
      let n1 = 0;
      let n2 = 0;
      let n3 = 0;
      for (let k = lo; k < hi; k += 1) {
        const body = this.order[k];
        const bx = pos[2 * body];
        const by = pos[2 * body + 1];
        sx += bx;
        sy += by;
        const q = (bx >= x ? 1 : 0) | (by >= y ? 2 : 0);
        if (q === 0) n0 += 1;
        else if (q === 1) n1 += 1;
        else if (q === 2) n2 += 1;
        else n3 += 1;
      }
      this.sumX[cell] = sx;
      this.sumY[cell] = sy;
      this.kids[cell] = -1;
      this.leafStart[cell] = lo;
      this.leafEnd[cell] = hi;
      this.data[4 * cell + 2] = 4 * h * h;
      const empty = (n0 === 0 ? 1 : 0) + (n1 === 0 ? 1 : 0) + (n2 === 0 ? 1 : 0) + (n3 === 0 ? 1 : 0);
      if (empty >= 3) {
        // Every body landed in one quadrant: descend without spending cells on the empty ones. This
        // is a chain until the bodies separate, bounded by MAX_DEPTH.
        const q = n0 > 0 ? 0 : n1 > 0 ? 1 : n2 > 0 ? 2 : 3;
        this.buildCell[top] = cell;
        this.buildLow[top] = lo;
        this.buildHigh[top] = hi;
        this.buildX[top] = q & 1 ? x + h / 2 : x - h / 2;
        this.buildY[top] = q & 2 ? y + h / 2 : y - h / 2;
        this.buildHalf[top] = h / 2;
        this.buildDepth[top] = level + 1;
        top += 1;
        continue;
      }
      // Counting sort: offsets from the four quadrant counts, scatter into scratch, copy back.
      const start1 = lo + n0;
      const start2 = start1 + n1;
      const start3 = start2 + n2;
      let i0 = lo;
      let i1 = start1;
      let i2 = start2;
      let i3 = start3;
      for (let k = lo; k < hi; k += 1) {
        const body = this.order[k];
        const bx = pos[2 * body];
        const by = pos[2 * body + 1];
        const q = (bx >= x ? 1 : 0) | (by >= y ? 2 : 0);
        if (q === 0) this.scratch[i0++] = body;
        else if (q === 1) this.scratch[i1++] = body;
        else if (q === 2) this.scratch[i2++] = body;
        else this.scratch[i3++] = body;
      }
      for (let k = lo; k < hi; k += 1) this.order[k] = this.scratch[k];
      if (this.cells + 4 > this.capacity) this.grow();
      const first = this.cells;
      this.cells += 4;
      this.kids[cell] = first;
      this.occupied[cell] = 0;
      const childHalf = h / 2;
      for (let q = 0; q < 4; q += 1) {
        const child = first + q;
        this.occupied[cell] |= (q === 0 ? n0 : q === 1 ? n1 : q === 2 ? n2 : n3) > 0 ? 1 << q : 0;
        this.buildCell[top] = child;
        this.buildLow[top] = q === 0 ? lo : q === 1 ? start1 : q === 2 ? start2 : start3;
        this.buildHigh[top] = q === 0 ? start1 : q === 1 ? start2 : q === 2 ? start3 : hi;
        this.buildX[top] = q & 1 ? x + childHalf : x - childHalf;
        this.buildY[top] = q & 2 ? y + childHalf : y - childHalf;
        this.buildHalf[top] = childHalf;
        this.buildDepth[top] = level + 1;
        top += 1;
      }
    }
  }

  // Repulsion on body `i` from every other body, unit masses, accumulated into `out`.
  repel(pos, i, out) {
    const data = this.data;
    const kids = this.kids;
    const occupied = this.occupied;
    const leafStart = this.leafStart;
    const leafEnd = this.leafEnd;
    const order = this.order;
    const stack = this.stack;
    const px = pos[2 * i];
    const py = pos[2 * i + 1];
    let fx = 0;
    let fy = 0;
    stack[0] = 0;
    let top = 1;
    while (top > 0) {
      top -= 1;
      const cell = stack[top];
      const children = kids[cell];
      if (children === -1) {
        for (let k = leafStart[cell]; k < leafEnd[cell]; k += 1) {
          const j = order[k];
          if (j === i) continue;
          const dx = px - pos[2 * j];
          const dy = py - pos[2 * j + 1];
          const d2 = dx * dx + dy * dy;
          if (d2 > 0) {
            const inv = 1 / d2;
            fx += dx * inv;
            fy += dy * inv;
          }
        }
        continue;
      }
      const at = 4 * cell;
      const dx = px - data[at];
      const dy = py - data[at + 1];
      const d2 = dx * dx + dy * dy;
      // The Rust layout also opens the cell that contains the body; with THETA <= sqrt(2) the
      // distance criterion already does that, so the containment test is redundant here.
      if (d2 > 0 && data[at + 2] < THETA_SQUARED * d2) {
        const inv = data[at + 3] / d2;
        fx += dx * inv;
        fy += dy * inv;
        continue;
      }
      const mask = occupied[cell];
      if (mask & 1) stack[top++] = children;
      if (mask & 2) stack[top++] = children + 1;
      if (mask & 4) stack[top++] = children + 2;
      if (mask & 8) stack[top++] = children + 3;
    }
    out[0] = fx;
    out[1] = fy;
  }
}

function boundsOf(pos) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (let i = 0; i < pos.length; i += 2) {
    const x = pos[i];
    const y = pos[i + 1];
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return { min_x: minX, max_x: maxX, min_y: minY, max_y: maxY };
}

// The server's normalization: the longer axis spans 0..LAYOUT_SPACE, the shorter one is centred, and
// the aspect ratio is kept.
function normalize(pos, bounds) {
  const spanX = bounds.max_x - bounds.min_x;
  const spanY = bounds.max_y - bounds.min_y;
  const span = Math.max(spanX, spanY);
  const out = new Float64Array(pos.length);
  if (!(span > 0) || !Number.isFinite(span)) {
    out.fill(LAYOUT_SPACE / 2);
    return out;
  }
  const scale = LAYOUT_SPACE / span;
  const offsetX = (LAYOUT_SPACE - spanX * scale) / 2;
  const offsetY = (LAYOUT_SPACE - spanY * scale) / 2;
  for (let i = 0; i < pos.length; i += 2) {
    out[i] = Math.min(LAYOUT_SPACE, Math.max(0, (pos[i] - bounds.min_x) * scale + offsetX));
    out[i + 1] = Math.min(LAYOUT_SPACE, Math.max(0, (pos[i + 1] - bounds.min_y) * scale + offsetY));
  }
  return out;
}

/**
 * Computes a layout for `nodes` and `edges`, one `(x, y)` pair per node in input order.
 *
 * Published coordinates seed the run: the warm frame is mapped by a similarity transform onto the
 * server's own initial frame, so relative geometry survives while the Rust constants keep their
 * meaning. The result is always normalized into `0..LAYOUT_SPACE`, so every filter lands in the world
 * the camera and the fit already understand.
 */
export function computeLayout(nodes, edges, { iterations: requested } = {}) {
  const size = nodes.length;
  if (size === 0) {
    return { positions: new Float64Array(0), bounds: null, warm_started: true, iterations: 0 };
  }

  const index = new Map();
  for (let i = 0; i < size; i += 1) index.set(String(nodes[i].id), i);

  const positions = new Float64Array(2 * size);
  let published = true;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (let i = 0; i < size; i += 1) {
    const node = nodes[i];
    const x = node.x;
    const y = node.y;
    if (Number.isFinite(x) && Number.isFinite(y)) {
      positions[2 * i] = x;
      positions[2 * i + 1] = y;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    } else {
      published = false;
      placeOnSpiral(positions, i);
    }
  }

  // The simulation runs at the simulation's own scale: the warm bounding box is centred on the origin
  // and its longer axis is scaled to the sunflower's extent (`2 * sqrt(size)`). That is a similarity
  // transform, so the published geometry is unchanged up to scale and translation, while gravity and
  // the temperature keep the magnitudes the server tuned them to.
  const span = Math.max(maxX - minX, maxY - minY);
  const warm = published && span > 0;
  if (warm) {
    const scale = (2 * Math.sqrt(size)) / span;
    const centreX = (minX + maxX) / 2;
    const centreY = (minY + maxY) / 2;
    for (let i = 0; i < size; i += 1) {
      positions[2 * i] = (positions[2 * i] - centreX) * scale;
      positions[2 * i + 1] = (positions[2 * i + 1] - centreY) * scale;
    }
  }

  const springFrom = [];
  const springTo = [];
  const springWeight = [];
  let maxRaw = 0;
  for (const edge of edges) {
    const from = index.get(String(edge.source));
    const to = index.get(String(edge.target));
    if (from === undefined || to === undefined || from === to) continue;
    const weight = edge.weight;
    if (!Number.isFinite(weight) || weight <= 0) continue;
    const raw = pullOf(edge.kind) * Math.log1p(weight);
    if (raw <= 0) continue;
    springFrom.push(from);
    springTo.push(to);
    springWeight.push(raw);
    if (raw > maxRaw) maxRaw = raw;
  }
  const springs = springFrom.length;
  const springA = Int32Array.from(springFrom);
  const springB = Int32Array.from(springTo);
  const springW = Float64Array.from(springWeight);
  // The strongest spring is 1.0, so a heavy call edge cannot drown the kind ratios.
  for (let s = 0; s < springs; s += 1) springW[s] /= maxRaw;

  const iterations = Number.isFinite(requested)
    ? Math.min(MAX_ITERATIONS, Math.max(MIN_ITERATIONS, Math.round(requested)))
    : Math.min(DEFAULT_MAX_ITERATIONS,
      Math.max(DEFAULT_MIN_ITERATIONS, DEFAULT_MIN_ITERATIONS + Math.round(size / 400)));

  if (springs > 0 && published && !warm) {
    // A degenerate warm frame (every published position identical) carries no geometry to keep, so
    // the relaxation starts from the spiral.
    for (let i = 0; i < size; i += 1) placeOnSpiral(positions, i);
  }

  if (springs > 0) {
    const tree = new Quadtree(size);
    const force = new Float64Array(2 * size);
    const repulsion = new Float64Array(2);
    const t0 = Math.max(0.1 * Math.sqrt(size), 1);
    for (let it = 0; it < iterations; it += 1) {
      const temperature = t0 * (1 - it / iterations);
      tree.build(positions);
      // Bodies in tree order: spatial neighbours walk almost the same cells, so the tree stays hot.
      const order = tree.order;
      for (let k = 0; k < size; k += 1) {
        const i = order[k];
        tree.repel(positions, i, repulsion);
        force[2 * i] = repulsion[0] - GRAVITY * positions[2 * i];
        force[2 * i + 1] = repulsion[1] - GRAVITY * positions[2 * i + 1];
      }
      for (let s = 0; s < springs; s += 1) {
        const a = 2 * springA[s];
        const b = 2 * springB[s];
        const dx = positions[b] - positions[a];
        const dy = positions[b + 1] - positions[a + 1];
        const pull = springW[s];
        force[a] += pull * dx;
        force[a + 1] += pull * dy;
        force[b] -= pull * dx;
        force[b + 1] -= pull * dy;
      }
      for (let i = 0; i < size; i += 1) {
        const at = 2 * i;
        const fx = force[at];
        const fy = force[at + 1];
        const length = Math.sqrt(fx * fx + fy * fy);
        if (!Number.isFinite(length) || length === 0) continue;
        const step = Math.min(length, temperature) / length;
        positions[at] += fx * step;
        positions[at + 1] += fy * step;
      }
    }
  }

  const bounds = boundsOf(positions);
  if (springs === 0) {
    // Nothing to relax: hand back the warm frame itself, re-framed so the canvas still gets a
    // coherent world. A degenerate warm frame has no extent to re-frame, so it is kept point for point.
    if (published && !warm) return { positions, bounds, warm_started: true, iterations: 0 };
    const framed = normalize(positions, bounds);
    return { positions: framed, bounds: boundsOf(framed), warm_started: warm, iterations: 0 };
  }

  const framed = normalize(positions, bounds);
  return {
    positions: framed,
    bounds: boundsOf(framed),
    warm_started: warm,
    iterations,
  };
}
