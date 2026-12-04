// Deterministic weighted force-directed layout for the dashboard. Pure: no DOM, no clock and no
// randomness, so a Worker can run it off the main thread and identical input yields identical output.
//
// The force model is the server layout's (rust/crates/sangkar-index/src/layout.rs): Barnes-Hut
// repulsion over a quadtree, springs proportional to `ln(1 + weight)` scaled by an edge-kind pull, and
// a weak gravity. Endpoints in the same file or the same directory pull `MODULE_PULL` times harder, so
// a module's symbols stay one island instead of dissolving into the global field. Published coordinates
// seed the run after a similarity transform into the server's initial frame, so the filter keeps the
// spatial structure the server published; the result is always normalized back into `0..LAYOUT_SPACE`
// so every filter lands in the world the camera understands.
//
// A filtered subgraph is frequently disconnected. Components never attract each other, so letting one
// global repulsion settle them only spreads them onto a shared radius: a hollow ring with an empty
// middle. Each component therefore relaxes in its own frame, the frames are scaled into world units and
// packed as padded bounding circles on an outward spiral — by cumulative padded area with the size ends
// alternating, or, for a small mixed pack, by scanning that spiral from the centre so every gap is
// filled — and a light four-sweep collision pass at `nodeRadius * 1.15` afterwards only stabilises the
// worst overlaps: the clusters the simulation found survive instead of spreading into a uniform grid.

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
// The renderer draws a node as a circle up to 4 px across (helper.ts `nodeRadius` shrinks it with
// density, never below 2 px) over a canvas whose reference width is 900 px, so a world gap below the
// full footprint reads as one blob until the user zooms in.
const NODE_RADIUS = 4;
const REFERENCE_CANVAS = 900;
// Light stabilisation, not a packing pass: just over one footprint and four sweeps. A wider padding
// with eight sweeps spreads every cluster into a uniform tile grid instead.
const DEFAULT_OVERLAP_PADDING = 1.15;
const MAX_RELAXATION_SWEEPS = 4;
// Upper bound on grid cells along one axis for the overlap pass. Any cell size at or above the
// separation still finds every near pair, so a pathologically fine separation only loses precision,
// never correctness.
const GRID_SIDE = 1024;
// Endpoints in the same file or the same directory pull this much harder than the same edge across
// modules, so containment inside one file still beats a cross-module call.
const MODULE_PULL = 2.5;
// Gap between two packed component circles: a quarter of the radius, floored in world units so two
// point-like components still land as two separate islands.
const COMPONENT_GAP_RATIO = 0.25;
const MIN_COMPONENT_GAP = 32;
// The spiral gives each circle a little more area than its padded disc: the golden-angle layout is not a
// perfect packing, and the spare room is the whitespace that keeps two islands distinct.
const PACK_SPREAD = 1.3;
// A circle padded wider than this many times the smallest one is collision-tested directly instead of
// through the grid: its footprint would cover too many grid cells to register there cheaply.
const PACK_LARGE_RATIO = 4;
// Mixed-size packs up to this many components scan the spiral from the centre, so small islands fill
// the gaps between the big ones. Beyond it the area target is used, keeping a 5 000-component pack
// inside the worker's budget.
const PACK_FILL_LIMIT = 512;
// Numeric bucket keys pack `(col, row)` into one number while both stay inside this bound.
const PACK_HASH_LIMIT = 1 << 20;
// A component simulates far fewer bodies than the whole graph, so its budget does not need the global
// one: 30 iterations for a small box, 80 at 15 000 nodes.
const COMPONENT_MIN_ITERATIONS = 30;
const COMPONENT_MAX_ITERATIONS = 80;
const COMPONENT_ITERATION_STEP = 300;

export function pullOf(kind) {
  return typeof kind === 'string' && Object.hasOwn(KIND_PULL, kind) ? KIND_PULL[kind] : DEFAULT_PULL;
}

// Sunflower slot for one index: the same spiral the server uses, so a node the server never
// positioned still has a stable place.
function placeOnSpiral(positions, i) {
  placeOnSpiralAt(positions, i, i);
}

// The same slot written at `slot` of `positions` while the spiral is indexed by `index`, so a component
// frame can keep the whole-frame spiral slot of each member.
function placeOnSpiralAt(positions, slot, index) {
  const radius = Math.sqrt(index + 0.5);
  const angle = index * GOLDEN_ANGLE;
  positions[2 * slot] = radius * Math.cos(angle);
  positions[2 * slot + 1] = radius * Math.sin(angle);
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
 * Centre distance the overlap pass enforces, in world units: a node footprint at `padding` (1.15 by
 * default, so just over one circle) at the reference canvas scale, capped by the density the frame can
 * give every node. This is a light final stabilisation, not a packing pass: it only nudges the pairs
 * that would draw as one blob, so the edge-driven clusters the simulation found keep their shape. The
 * cap sits just above the hexagonal-packing limit (`sqrt(2/sqrt(3)) * LAYOUT_SPACE / sqrt(n)`), so a
 * 15 000-node frame never asks for a footprint the canvas cannot hold; where the cap binds, the four
 * sweeps stop near the frame's own packing limit instead of expanding the whole layout.
 */
export function minimumSeparation(nodeCount, padding = DEFAULT_OVERLAP_PADDING) {
  const pad = Number.isFinite(padding) && padding > 0 ? padding : DEFAULT_OVERLAP_PADDING;
  if (!(Number.isFinite(nodeCount) && nodeCount > 0)) return 0;
  const footprint = 2 * NODE_RADIUS * pad * (LAYOUT_SPACE / REFERENCE_CANVAS);
  const density = (1.15 * LAYOUT_SPACE) / Math.sqrt(nodeCount);
  return Math.min(footprint, density);
}

/**
 * Connected components over the spring list, by union-find. A node without a spring is its own
 * component. Every union keeps the smaller index as the root, so a component's id is its smallest node
 * index and the id order never depends on edge order.
 */
function componentsOf(size, springA, springB, springCount) {
  const parent = new Int32Array(size);
  for (let i = 0; i < size; i += 1) parent[i] = i;
  for (let s = 0; s < springCount; s += 1) {
    let a = springA[s];
    while (parent[a] !== a) {
      parent[a] = parent[parent[a]];
      a = parent[a];
    }
    let b = springB[s];
    while (parent[b] !== b) {
      parent[b] = parent[parent[b]];
      b = parent[b];
    }
    if (a < b) parent[b] = a;
    else if (b < a) parent[a] = b;
  }
  const idOf = new Int32Array(size).fill(-1);
  const members = [];
  for (let i = 0; i < size; i += 1) {
    let root = i;
    while (parent[root] !== root) {
      parent[root] = parent[parent[root]];
      root = parent[root];
    }
    if (root === i) {
      idOf[i] = members.length;
      members.push([i]);
    } else {
      // The root is the smallest index of the set, so it has already been assigned an id.
      idOf[i] = idOf[root];
      members[idOf[root]].push(i);
    }
  }
  return { count: members.length, idOf, members };
}

// One component's own simulation frame: its warm positions centred on the origin with the longer axis
// scaled to `2 * sqrt(m)`, the same similarity transform the global path applies to the whole frame, so
// gravity and the temperature keep the magnitudes the server tuned them to. A frame with no extent
// keeps the global path's fallback: the sunflower slot of each member. The frame is always centred on its
// own bounding box, even when it has no extent to scale (a one-node component), because the packer
// places circles by their centre and an off-centre frame would drag its member away from its slot.
function seedComponent(local, positions, ids, published) {
  const m = ids.length;
  for (let k = 0; k < m; k += 1) {
    local[2 * k] = positions[2 * ids[k]];
    local[2 * k + 1] = positions[2 * ids[k] + 1];
  }
  let bounds = boundsOf(local);
  let span = Math.max(bounds.max_x - bounds.min_x, bounds.max_y - bounds.min_y);
  if (!(span > 0) && published) {
    for (let k = 0; k < m; k += 1) placeOnSpiralAt(local, k, ids[k]);
    bounds = boundsOf(local);
    span = Math.max(bounds.max_x - bounds.min_x, bounds.max_y - bounds.min_y);
  }
  const centreX = (bounds.min_x + bounds.max_x) / 2;
  const centreY = (bounds.min_y + bounds.max_y) / 2;
  if (!Number.isFinite(centreX) || !Number.isFinite(centreY)) return;
  const scale = span > 0 && Number.isFinite(span) ? (2 * Math.sqrt(m)) / span : 1;
  for (let k = 0; k < m; k += 1) {
    local[2 * k] = (local[2 * k] - centreX) * scale;
    local[2 * k + 1] = (local[2 * k + 1] - centreY) * scale;
  }
}

// The server's force loop: Barnes-Hut repulsion, springs from the given frame-local endpoints, a weak
// gravity and a linearly cooling temperature. Mutates `pos` in place.
function runForceLoop(pos, springs, from, to, weight, iterations, t0) {
  const size = pos.length / 2;
  if (iterations <= 0 || springs <= 0 || size <= 1) return;
  const tree = new Quadtree(size);
  const force = new Float64Array(2 * size);
  const repulsion = new Float64Array(2);
  for (let it = 0; it < iterations; it += 1) {
    const temperature = t0 * (1 - it / iterations);
    tree.build(pos);
    // Bodies in tree order: spatial neighbours walk almost the same cells, so the tree stays hot.
    const order = tree.order;
    for (let k = 0; k < size; k += 1) {
      const i = order[k];
      tree.repel(pos, i, repulsion);
      force[2 * i] = repulsion[0] - GRAVITY * pos[2 * i];
      force[2 * i + 1] = repulsion[1] - GRAVITY * pos[2 * i + 1];
    }
    for (let s = 0; s < springs; s += 1) {
      const a = 2 * from[s];
      const b = 2 * to[s];
      const dx = pos[b] - pos[a];
      const dy = pos[b + 1] - pos[a + 1];
      const pull = weight[s];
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
      pos[at] += fx * step;
      pos[at + 1] += fy * step;
    }
  }
}

// Bucket key for the packer's grid: `(col, row)` packed into one number, with a string fallback past
// `PACK_HASH_LIMIT` cells (a cell is at least 64 world units, so that is 67 M units out from the
// origin) so a pathological pack can never alias two distant cells onto one bucket.
function packCellKey(col, row) {
  const span = 2 * PACK_HASH_LIMIT;
  if (col > -PACK_HASH_LIMIT && col < PACK_HASH_LIMIT
    && row > -PACK_HASH_LIMIT && row < PACK_HASH_LIMIT) {
    return (col + PACK_HASH_LIMIT) * span + (row + PACK_HASH_LIMIT);
  }
  return `${col}:${row}`;
}

// Deterministic spiral circle packing, in world units. Each component is a bounding circle (bounding-box
// centre, farthest member) padded by its own gap. Two modes share one collision grid:
//
// - A homogeneous or dominant pack (every island about one size, or one island filling the middle) places
//   the circles by cumulative padded area at golden-angle positions — the sunflower's `sqrt(k)` radius
//   generalised to varying sizes — alternating the largest and the smallest so the small ones are not
//   all pushed onto the rim. A taken target slides outward along its own ray.
// - A mixed pack of at most `PACK_FILL_LIMIT` components places the largest first and restarts the spiral
//   at the origin for each next one, so small islands fill the holes around the big ones instead of all
//   landing on the rim.
//
// Both modes grow the pack as one disc rather than as shelf rows or a hollow ring, and neither can put two
// padded circles on top of each other. A small circle is registered over every cell its padded disc
// covers and a candidate only queries its own padded disc, because two overlapping discs share a point
// inside both; a large circle is checked directly, so a huge component does not force a coarse grid on
// thousands of small ones. Only a translation is stored per component: the frame keeps the shape its own
// simulation found.
function packCircles(components) {
  const count = components.length;
  if (count === 0) return;
  const sorted = components.slice().sort((a, b) => b.radius - a.radius || a.first - b.first);
  let minPadded = Infinity;
  let maxPadded = 0;
  let totalArea = 0;
  for (const component of sorted) {
    component.padded = component.radius + Math.max(MIN_COMPONENT_GAP, component.radius * COMPONENT_GAP_RATIO);
    if (component.padded < minPadded) minPadded = component.padded;
    if (component.padded > maxPadded) maxPadded = component.padded;
    totalArea += Math.PI * component.padded * component.padded;
  }
  const homogeneous = maxPadded <= 1.5 * minPadded;
  const dominant = Math.PI * maxPadded * maxPadded >= 0.5 * totalArea;
  const fill = !homogeneous && !dominant && count <= PACK_FILL_LIMIT;
  // The slot order: size order when the walk fills gaps (the largest seeds the pack), alternating the
  // two ends when the area spiral places them.
  const order = new Array(count);
  if (fill) {
    for (let k = 0; k < count; k += 1) order[k] = sorted[k];
  } else {
    for (let lo = 0, hi = count - 1, k = 0; lo <= hi; lo += 1, hi -= 1) {
      order[k] = sorted[lo];
      k += 1;
      if (hi !== lo) {
        order[k] = sorted[hi];
        k += 1;
      }
    }
  }

  const cell = Math.max(1, 2 * minPadded);
  const largeLimit = PACK_LARGE_RATIO * minPadded;
  const large = [];
  const buckets = new Map();
  const placedX = new Float64Array(count);
  const placedY = new Float64Array(count);
  const register = k => {
    const p = order[k].padded;
    const x = placedX[k];
    const y = placedY[k];
    if (p > largeLimit) {
      large.push(k);
      return;
    }
    const c0 = Math.floor((x - p) / cell);
    const c1 = Math.floor((x + p) / cell);
    const r0 = Math.floor((y - p) / cell);
    const r1 = Math.floor((y + p) / cell);
    for (let r = r0; r <= r1; r += 1) {
      for (let c = c0; c <= c1; c += 1) {
        const key = packCellKey(c, r);
        const bucket = buckets.get(key);
        if (bucket === undefined) buckets.set(key, [k]);
        else bucket.push(k);
      }
    }
  };
  const collides = (x, y, p) => {
    for (let k = 0; k < large.length; k += 1) {
      const j = large[k];
      const dx = x - placedX[j];
      const dy = y - placedY[j];
      const limit = p + order[j].padded;
      if (dx * dx + dy * dy < limit * limit) return true;
    }
    const c0 = Math.floor((x - p) / cell);
    const c1 = Math.floor((x + p) / cell);
    const r0 = Math.floor((y - p) / cell);
    const r1 = Math.floor((y + p) / cell);
    for (let r = r0; r <= r1; r += 1) {
      for (let c = c0; c <= c1; c += 1) {
        const bucket = buckets.get(packCellKey(c, r));
        if (bucket === undefined) continue;
        for (let k = 0; k < bucket.length; k += 1) {
          const j = bucket[k];
          const dx = x - placedX[j];
          const dy = y - placedY[j];
          const limit = p + order[j].padded;
          if (dx * dx + dy * dy < limit * limit) return true;
        }
      }
    }
    return false;
  };

  let area = 0;
  for (let k = 0; k < count; k += 1) {
    const component = order[k];
    let x = 0;
    let y = 0;
    if (fill) {
      // The first free point nearest the origin along a fine golden-angle spiral: the spiral restarts
      // for every circle, so a gap left by a big island is available to the next small one.
      if (k > 0) {
        const step = Math.max(1, 0.5 * component.padded);
        for (let t = 1; ; t += 1) {
          const rho = step * Math.sqrt(t);
          const angle = t * GOLDEN_ANGLE;
          x = rho * Math.cos(angle);
          y = rho * Math.sin(angle);
          if (!collides(x, y, component.padded)) break;
        }
      }
    } else {
      const own = Math.PI * component.padded * component.padded;
      const target = k === 0 ? 0 : Math.sqrt(((area + 0.5 * own) * PACK_SPREAD) / Math.PI);
      const angle = k * GOLDEN_ANGLE;
      let radius = target;
      x = radius * Math.cos(angle);
      y = radius * Math.sin(angle);
      if (k > 0) {
        const nudge = Math.max(1, component.padded * 0.25);
        while (collides(x, y, component.padded)) {
          radius += nudge;
          x = radius * Math.cos(angle);
          y = radius * Math.sin(angle);
        }
      }
      area += own;
    }
    placedX[k] = x;
    placedY[k] = y;
    component.offsetX = x - component.centreX;
    component.offsetY = y - component.centreY;
    register(k);
  }
}

// Collision relaxation: every node moves away from each neighbour whose centre is closer than
// `separation`, taking half of each overlap, with the summed displacement capped at `separation` per
// sweep. Nodes are visited in index order, so the pass is deterministic; a uniform grid keeps the
// neighbour scan local. Coordinates that are exactly equal have no direction to separate along, so they
// use a slot-derived angle instead of leaving the pair stacked.
function relaxOverlaps(pos, size, separation) {
  if (size < 2 || !(separation > 0) || !Number.isFinite(separation)) return;
  const limit = separation * separation;
  const colOf = new Int32Array(size);
  const rowOf = new Int32Array(size);
  const cellOf = new Int32Array(size);
  for (let sweep = 0; sweep < MAX_RELAXATION_SWEEPS; sweep += 1) {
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
    const cell = Math.max(separation, Math.max(maxX - minX, maxY - minY) / GRID_SIDE);
    const cols = Math.floor((maxX - minX) / cell) + 1;
    const rows = Math.floor((maxY - minY) / cell) + 1;
    const cells = cols * rows;
    const start = new Int32Array(cells + 1);
    for (let i = 0; i < size; i += 1) {
      const col = Math.min(cols - 1, Math.floor((pos[2 * i] - minX) / cell));
      const row = Math.min(rows - 1, Math.floor((pos[2 * i + 1] - minY) / cell));
      const cellIndex = row * cols + col;
      colOf[i] = col;
      rowOf[i] = row;
      cellOf[i] = cellIndex;
      start[cellIndex + 1] += 1;
    }
    for (let c = 0; c < cells; c += 1) start[c + 1] += start[c];
    const items = new Int32Array(size);
    const cursor = Int32Array.from(start.subarray(0, cells));
    for (let i = 0; i < size; i += 1) items[cursor[cellOf[i]]++] = i;
    let moved = false;
    for (let i = 0; i < size; i += 1) {
      const px = pos[2 * i];
      const py = pos[2 * i + 1];
      const col = colOf[i];
      const row = rowOf[i];
      let dx = 0;
      let dy = 0;
      for (let r = row - 1; r <= row + 1; r += 1) {
        if (r < 0 || r >= rows) continue;
        for (let c = col - 1; c <= col + 1; c += 1) {
          if (c < 0 || c >= cols) continue;
          const at = r * cols + c;
          for (let k = start[at]; k < start[at + 1]; k += 1) {
            const j = items[k];
            if (j === i) continue;
            const vx = px - pos[2 * j];
            const vy = py - pos[2 * j + 1];
            const d2 = vx * vx + vy * vy;
            if (!(d2 < limit)) continue;
            const d = Math.sqrt(d2);
            const push = (separation - d) / 2;
            if (d > 0) {
              dx += (vx / d) * push;
              dy += (vy / d) * push;
            } else {
              const angle = GOLDEN_ANGLE * (i + 1);
              dx += Math.cos(angle) * push;
              dy += Math.sin(angle) * push;
            }
          }
        }
      }
      const length = Math.sqrt(dx * dx + dy * dy);
      if (length === 0 || !Number.isFinite(length)) continue;
      const step = Math.min(length, separation) / length;
      pos[2 * i] += dx * step;
      pos[2 * i + 1] += dy * step;
      moved = true;
    }
    // A sweep that moved nothing leaves every later sweep with the same positions and forces.
    if (!moved) break;
  }
}

// Keeps the frame the camera knows. Relaxation can push nodes outside `0..LAYOUT_SPACE`; content whose
// longer axis no longer fits is scaled down uniformly, anything else is translated back inside.
function fitFrame(pos, bounds) {
  const spanX = bounds.max_x - bounds.min_x;
  const spanY = bounds.max_y - bounds.min_y;
  const span = Math.max(spanX, spanY);
  const inside = bounds.min_x >= 0 && bounds.min_y >= 0
    && bounds.max_x <= LAYOUT_SPACE && bounds.max_y <= LAYOUT_SPACE;
  if (inside || !(span > 0) || !Number.isFinite(span)) return pos;
  if (span > LAYOUT_SPACE) return normalize(pos, bounds);
  const dx = bounds.min_x < 0 ? -bounds.min_x : Math.min(0, LAYOUT_SPACE - bounds.max_x);
  const dy = bounds.min_y < 0 ? -bounds.min_y : Math.min(0, LAYOUT_SPACE - bounds.max_y);
  const out = new Float64Array(pos.length);
  for (let i = 0; i < pos.length; i += 2) {
    out[i] = pos[i] + dx;
    out[i + 1] = pos[i + 1] + dy;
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
 *
 * A subgraph with more than one component lays each component out in its own frame, expresses the frames
 * in world units and packs their bounding circles on an outward spiral, so disconnected pieces cannot
 * settle onto a shared radius. A light overlap pass then keeps node centres roughly one node footprint
 * apart, so a cluster the simulation packed tightly still reads as separate circles.
 */
export function computeLayout(nodes, edges, options = {}) {
  const requested = options.iterations;
  const preventOverlap = options.preventOverlap !== false;
  const paddingGiven = options.overlapPadding;
  const overlapPadding = Number.isFinite(paddingGiven) && paddingGiven > 0
    ? paddingGiven
    : DEFAULT_OVERLAP_PADDING;
  const size = nodes.length;
  if (size === 0) {
    return {
      positions: new Float64Array(0),
      bounds: null,
      warm_started: true,
      iterations: 0,
      components: 0,
      packed: false,
    };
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
  // A same-module edge pulls `MODULE_PULL` times harder. `path` is the projection's field and `file`
  // the fallback the tree fills in; an endpoint with neither is never boosted, so a graph the
  // projection could not attribute keeps its plain spring model.
  const pathOf = new Array(size);
  const dirOf = new Array(size);
  for (let i = 0; i < size; i += 1) {
    const node = nodes[i];
    const path = typeof node.path === 'string' && node.path !== ''
      ? node.path
      : typeof node.file === 'string' && node.file !== '' ? node.file : '';
    pathOf[i] = path;
    dirOf[i] = path === '' ? '' : path.slice(0, Math.max(0, path.lastIndexOf('/')));
  }
  for (const edge of edges) {
    const from = index.get(String(edge.source));
    const to = index.get(String(edge.target));
    if (from === undefined || to === undefined || from === to) continue;
    const weight = edge.weight;
    if (!Number.isFinite(weight) || weight <= 0) continue;
    const fromPath = pathOf[from];
    const toPath = pathOf[to];
    const sameModule = fromPath !== '' && toPath !== '' && (fromPath === toPath || dirOf[from] === dirOf[to]);
    const raw = pullOf(edge.kind) * Math.log1p(weight) * (sameModule ? MODULE_PULL : 1);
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

  const explicit = Number.isFinite(requested);
  const iterations = explicit
    ? Math.min(MAX_ITERATIONS, Math.max(MIN_ITERATIONS, Math.round(requested)))
    : Math.min(DEFAULT_MAX_ITERATIONS,
      Math.max(DEFAULT_MIN_ITERATIONS, DEFAULT_MIN_ITERATIONS + Math.round(size / 400)));

  if (springs > 0 && published && !warm) {
    // A degenerate warm frame (every published position identical) carries no geometry to keep, so
    // the relaxation starts from the spiral.
    for (let i = 0; i < size; i += 1) placeOnSpiral(positions, i);
  }

  const graph = componentsOf(size, springA, springB, springs);
  // Disconnected components do not attract each other, so one global repulsion only settles them onto
  // a shared radius: the hollow ring. Each component relaxes in its own frame instead and the frames
  // are packed. A single component (and a frame with no springs at all) keeps the global pass.
  const packed = graph.count > 1 && springs > 0;
  let used = iterations;

  if (packed) {
    const compSprings = Array.from({ length: graph.count }, () => []);
    for (let s = 0; s < springs; s += 1) compSprings[graph.idOf[springA[s]]].push(s);
    const localOf = new Int32Array(size).fill(-1);
    // Every component frame is `2 * sqrt(m)` wide after `seedComponent`, so one divisor turns all of
    // them into world units at once: the packer's gap then means the same thing in every filter, and
    // a bigger component still keeps its sqrt(m) size.
    const packScale = LAYOUT_SPACE / (2 * Math.sqrt(size));
    const components = new Array(graph.count);
    used = 0;
    for (let c = 0; c < graph.count; c += 1) {
      const ids = graph.members[c];
      const m = ids.length;
      const own = compSprings[c];
      const local = new Float64Array(2 * m);
      seedComponent(local, positions, ids, published);
      if (m > 1 && own.length > 0) {
        const budget = explicit
          ? iterations
          : Math.min(COMPONENT_MAX_ITERATIONS,
            Math.max(COMPONENT_MIN_ITERATIONS,
              COMPONENT_MIN_ITERATIONS + Math.round(m / COMPONENT_ITERATION_STEP)));
        for (let k = 0; k < m; k += 1) localOf[ids[k]] = k;
        const from = new Int32Array(own.length);
        const to = new Int32Array(own.length);
        const weight = new Float64Array(own.length);
        for (let k = 0; k < own.length; k += 1) {
          from[k] = localOf[springA[own[k]]];
          to[k] = localOf[springB[own[k]]];
          weight[k] = springW[own[k]];
        }
        runForceLoop(local, own.length, from, to, weight, budget, Math.max(0.1 * Math.sqrt(m), 1));
        for (let k = 0; k < m; k += 1) localOf[ids[k]] = -1;
        if (budget > used) used = budget;
      }
      // World units after the force loop. The packer places a frame by its bounding-box centre and
      // separates it by its farthest member, so nothing else has to move here.
      for (let k = 0; k < 2 * m; k += 1) local[k] *= packScale;
      const bounds = boundsOf(local);
      const centreX = (bounds.min_x + bounds.max_x) / 2;
      const centreY = (bounds.min_y + bounds.max_y) / 2;
      let radius = 0;
      for (let k = 0; k < m; k += 1) {
        const dx = local[2 * k] - centreX;
        const dy = local[2 * k + 1] - centreY;
        const d = Math.sqrt(dx * dx + dy * dy);
        if (d > radius) radius = d;
      }
      if (!Number.isFinite(radius)) radius = 0;
      components[c] = { ids, local, first: ids[0], centreX, centreY, radius };
    }
    packCircles(components);
    for (const component of components) {
      const { ids, local, offsetX, offsetY } = component;
      for (let k = 0; k < ids.length; k += 1) {
        positions[2 * ids[k]] = local[2 * k] + offsetX;
        positions[2 * ids[k] + 1] = local[2 * k + 1] + offsetY;
      }
    }
  } else if (springs > 0) {
    runForceLoop(positions, springs, springA, springB, springW, iterations,
      Math.max(0.1 * Math.sqrt(size), 1));
  }

  // Nothing to relax: hand back the warm frame itself, re-framed so the canvas still gets a coherent
  // world. A degenerate warm frame has no extent to re-frame, so it is kept point for point.
  let started = warm;
  let framed;
  if (springs === 0) {
    used = 0;
    if (published && !warm) {
      framed = positions;
      started = true;
    } else {
      framed = normalize(positions, boundsOf(positions));
    }
  } else {
    framed = normalize(positions, boundsOf(positions));
  }

  if (preventOverlap) {
    relaxOverlaps(framed, size, minimumSeparation(size, overlapPadding));
    framed = fitFrame(framed, boundsOf(framed));
  }

  return {
    positions: framed,
    bounds: boundsOf(framed),
    warm_started: started,
    iterations: used,
    components: graph.count,
    packed,
  };
}
