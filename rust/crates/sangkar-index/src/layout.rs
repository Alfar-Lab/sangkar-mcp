//! Deterministic Barnes-Hut force-directed layout for weighted graphs.
//!
//! Repulsion between all node pairs is approximated with a quadtree (Barnes-Hut, `THETA`).
//! Edges pull endpoints together in proportion to their log-normalized weight: the caller scales a
//! call by its call sites and a structural relation by a kind multiplier, so a file's symbols land
//! in one cluster even when they never call each other. A weak gravity
//! keeps disconnected components bounded. Initial positions form a sunflower spiral and the
//! loop is sequential with no randomness, so identical input yields identical output.
//!
//! ponytail: fixed iteration budget, no convergence check. Ceiling is layout quality on very large
//! dense graphs (budget may be too short). Upgrade: stop early when max displacement falls below a threshold.

/// Output coordinate range is `0..=SPACE` on the longer axis; the shorter axis is centered.
const SPACE: f64 = 10_000.0;
const NONE: u32 = u32::MAX;
/// Depth cap for quadtree splits. Bodies sharing a leaf past this depth chain through `next`.
const MAX_DEPTH: u32 = 40;
/// Barnes-Hut opening criterion: a cell is approximated when `size / distance < THETA`.
const THETA: f64 = 0.8;
const GRAVITY: f64 = 0.02;
/// `PI * (3 - sqrt(5))`, the sunflower angle.
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;

#[derive(Clone, Copy)]
struct Cell {
    count: u32,
    sx: f64,
    sy: f64,
    /// Index of the first of four contiguous children, or `NONE` for a leaf.
    kids: u32,
    /// Leaf body list head (linked through `Tree::next`), or `NONE`.
    head: u32,
}

impl Cell {
    const EMPTY: Cell = Cell {
        count: 0,
        sx: 0.0,
        sy: 0.0,
        kids: NONE,
        head: NONE,
    };
}

struct Tree {
    cells: Vec<Cell>,
    next: Vec<u32>,
    cx: f64,
    cy: f64,
    half: f64,
}

impl Tree {
    fn build(pos: &[(f64, f64)]) -> Tree {
        let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for &(x, y) in pos {
            minx = minx.min(x);
            miny = miny.min(y);
            maxx = maxx.max(x);
            maxy = maxy.max(y);
        }
        let half = ((maxx - minx).max(maxy - miny) / 2.0).max(1.0);
        let mut tree = Tree {
            cells: vec![Cell::EMPTY],
            next: vec![NONE; pos.len()],
            cx: (minx + maxx) / 2.0,
            cy: (miny + maxy) / 2.0,
            half,
        };
        for body in 0..pos.len() {
            tree.insert(pos, body as u32);
        }
        tree
    }

    fn insert(&mut self, pos: &[(f64, f64)], body: u32) {
        let (mut c, mut cx, mut cy, mut half, mut depth) =
            (0usize, self.cx, self.cy, self.half, 0u32);
        loop {
            let (x, y) = pos[body as usize];
            let cell = &mut self.cells[c];
            cell.count += 1;
            cell.sx += x;
            cell.sy += y;
            if cell.kids == NONE {
                let head = cell.head;
                if head == NONE {
                    cell.head = body;
                    self.next[body as usize] = NONE;
                    return;
                }
                if depth >= MAX_DEPTH {
                    self.next[body as usize] = head;
                    cell.head = body;
                    return;
                }
                // Split: move the single resident body into a fresh child.
                cell.head = NONE;
                let first = self.cells.len();
                self.cells.resize(first + 4, Cell::EMPTY);
                self.cells[c].kids = first as u32;
                let (hx, hy) = pos[head as usize];
                let q = quadrant(hx, hy, cx, cy);
                self.cells[first + q] = Cell {
                    count: 1,
                    sx: hx,
                    sy: hy,
                    kids: NONE,
                    head,
                };
                self.next[head as usize] = NONE;
            }
            let kids = self.cells[c].kids as usize;
            let q = quadrant(x, y, cx, cy);
            let h = half / 2.0;
            cx += if q & 1 != 0 { h } else { -h };
            cy += if q & 2 != 0 { h } else { -h };
            half = h;
            depth += 1;
            c = kids + q;
        }
    }

    /// Repulsive force on `i` from every other body, with unit body masses.
    fn repulsion(&self, pos: &[(f64, f64)], i: u32, theta: f64) -> (f64, f64) {
        let mut acc = (0.0, 0.0);
        self.accumulate(pos, i, 0, self.cx, self.cy, self.half, theta, &mut acc);
        acc
    }

    #[allow(clippy::too_many_arguments)]
    fn accumulate(
        &self,
        pos: &[(f64, f64)],
        i: u32,
        c: usize,
        cx: f64,
        cy: f64,
        half: f64,
        theta: f64,
        acc: &mut (f64, f64),
    ) {
        let cell = self.cells[c];
        if cell.count == 0 {
            return;
        }
        let (px, py) = pos[i as usize];
        if cell.kids == NONE {
            let mut j = cell.head;
            while j != NONE {
                if j != i {
                    let (qx, qy) = pos[j as usize];
                    add_repel(acc, px - qx, py - qy, 1.0);
                }
                j = self.next[j as usize];
            }
            return;
        }
        let inv = 1.0 / f64::from(cell.count);
        let (dx, dy) = (px - cell.sx * inv, py - cell.sy * inv);
        let d2 = dx * dx + dy * dy;
        let inside = (px - cx).abs() <= half && (py - cy).abs() <= half;
        let size = 2.0 * half;
        if !inside && d2 > 0.0 && size * size < theta * theta * d2 {
            add_repel(acc, dx, dy, f64::from(cell.count));
            return;
        }
        let h = half / 2.0;
        let kids = cell.kids as usize;
        for q in 0..4 {
            let qx = if q & 1 != 0 { cx + h } else { cx - h };
            let qy = if q & 2 != 0 { cy + h } else { cy - h };
            self.accumulate(pos, i, kids + q, qx, qy, h, theta, acc);
        }
    }
}

fn quadrant(x: f64, y: f64, cx: f64, cy: f64) -> usize {
    usize::from(x >= cx) | (usize::from(y >= cy) << 1)
}

/// Unit-strength repulsion `d / |d|^2` scaled by `mass`. Coincident points contribute nothing.
fn add_repel(acc: &mut (f64, f64), dx: f64, dy: f64, mass: f64) {
    let d2 = dx * dx + dy * dy;
    if d2 > 0.0 {
        acc.0 += mass * dx / d2;
        acc.1 += mass * dy / d2;
    }
}

/// Returns one `(a, b, weight)` per usable edge. Self-loops and out-of-range endpoints are dropped.
/// Weight is `ln(1 + w) / ln(1 + max_w)`, in `[0, 1]`, so one heavy edge cannot dominate.
fn springs(node_count: usize, edges: &[(usize, usize, f64)]) -> Vec<(usize, usize, f64)> {
    let valid = edges.iter().filter(|&&(a, b, w)| {
        a != b && a < node_count && b < node_count && w > 0.0 && w.is_finite()
    });
    let max_log = valid
        .clone()
        .map(|&(_, _, w)| w.ln_1p())
        .fold(0.0, f64::max);
    if max_log <= 0.0 {
        return Vec::new();
    }
    valid
        .map(|&(a, b, w)| (a, b, w.ln_1p() / max_log))
        .collect()
}

fn sunflower(node_count: usize) -> Vec<(f64, f64)> {
    (0..node_count)
        .map(|i| {
            let r = (i as f64 + 0.5).sqrt();
            let t = i as f64 * GOLDEN_ANGLE;
            (r * t.cos(), r * t.sin())
        })
        .collect()
}

/// Computes a layout for `node_count` nodes and `(a, b, weight)` edges.
///
/// Returns one `(x, y)` per node in `0..=10000`. The longer axis spans the full range, the shorter
/// axis is centered, and the aspect ratio is preserved. Isolated nodes float on the gravity ring.
/// Output is empty for `node_count == 0` and `(5000, 5000)` when the layout has no extent.
pub(crate) fn positions(node_count: usize, edges: &[(usize, usize, f64)]) -> Vec<(f64, f64)> {
    if node_count == 0 {
        return Vec::new();
    }
    let springs = springs(node_count, edges);
    let mut pos = sunflower(node_count);
    let iterations = if node_count <= 10_000 { 300 } else { 200 };
    let t0 = (0.1 * (node_count as f64).sqrt()).max(1.0);
    let mut force = vec![(0.0, 0.0); node_count];

    for it in 0..iterations {
        let temp = t0 * (1.0 - it as f64 / iterations as f64);
        let tree = Tree::build(&pos);
        for (i, f) in force.iter_mut().enumerate() {
            *f = tree.repulsion(&pos, i as u32, THETA);
            let (x, y) = pos[i];
            f.0 -= GRAVITY * x;
            f.1 -= GRAVITY * y;
        }
        for &(a, b, w) in &springs {
            let (dx, dy) = (pos[b].0 - pos[a].0, pos[b].1 - pos[a].1);
            force[a].0 += w * dx;
            force[a].1 += w * dy;
            force[b].0 -= w * dx;
            force[b].1 -= w * dy;
        }
        for (p, f) in pos.iter_mut().zip(&force) {
            let len = (f.0 * f.0 + f.1 * f.1).sqrt();
            if !len.is_finite() || len == 0.0 {
                continue;
            }
            let step = len.min(temp) / len;
            p.0 += f.0 * step;
            p.1 += f.1 * step;
        }
    }
    normalize(&pos)
}

fn normalize(pos: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in pos {
        minx = minx.min(x);
        miny = miny.min(y);
        maxx = maxx.max(x);
        maxy = maxy.max(y);
    }
    let span = (maxx - minx).max(maxy - miny);
    if !span.is_finite() || span <= 0.0 {
        return vec![(SPACE / 2.0, SPACE / 2.0); pos.len()];
    }
    let scale = SPACE / span;
    let ox = (SPACE - (maxx - minx) * scale) / 2.0;
    let oy = (SPACE - (maxy - miny) * scale) / 2.0;
    pos.iter()
        .map(|&(x, y)| {
            (
                ((x - minx) * scale + ox).clamp(0.0, SPACE),
                ((y - miny) * scale + oy).clamp(0.0, SPACE),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_range(p: &[(f64, f64)]) -> bool {
        p.iter()
            .all(|&(x, y)| (0.0..=SPACE).contains(&x) && (0.0..=SPACE).contains(&y))
    }

    fn dist(p: &[(f64, f64)], a: usize, b: usize) -> f64 {
        ((p[a].0 - p[b].0).powi(2) + (p[a].1 - p[b].1).powi(2)).sqrt()
    }

    #[test]
    fn empty_and_singleton() {
        assert!(positions(0, &[]).is_empty());
        assert_eq!(positions(1, &[]), vec![(SPACE / 2.0, SPACE / 2.0)]);
    }

    #[test]
    fn bounds_and_extent() {
        let edges: Vec<_> = (0..99).map(|i| (i, i + 1, 3.0)).collect();
        let p = positions(100, &edges);
        assert_eq!(p.len(), 100);
        assert!(in_range(&p));
        let span = |f: fn(&(f64, f64)) -> f64| {
            let (lo, hi) = p
                .iter()
                .map(f)
                .fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
            hi - lo
        };
        let ext = span(|q| q.0).max(span(|q| q.1));
        assert!(
            (ext - SPACE).abs() < 1e-6,
            "longer axis must span full range, got {ext}"
        );
    }

    #[test]
    fn deterministic() {
        let edges = [(0, 1, 5.0), (1, 2, 1.0), (3, 4, 9.0), (2, 4, 2.0)];
        assert_eq!(positions(6, &edges), positions(6, &edges));
    }

    #[test]
    fn connected_closer_than_disconnected() {
        // Two cliques of 3 nodes each, no edges between them.
        let edges = [
            (0, 1, 4.0),
            (1, 2, 4.0),
            (0, 2, 4.0),
            (3, 4, 4.0),
            (4, 5, 4.0),
            (3, 5, 4.0),
        ];
        let p = positions(7, &edges); // node 6 isolated
        assert!(in_range(&p));
        assert!(dist(&p, 0, 1) < dist(&p, 0, 3));
        assert!(dist(&p, 3, 4) < dist(&p, 3, 0));
    }

    #[test]
    fn invalid_edges_ignored() {
        let clean = positions(3, &[(0, 1, 2.0)]);
        let noisy = positions(
            3,
            &[
                (0, 1, 2.0),
                (1, 1, 9.0),
                (0, 7, 9.0),
                (9, 2, 9.0),
                (0, 1, 0.0),
                (0, 1, f64::NAN),
            ],
        );
        assert_eq!(clean, noisy);
    }

    #[test]
    fn barnes_hut_matches_exact_at_theta_zero() {
        // Deterministic pseudo-random points via LCG; theta 0 opens every cell, so result must be exact.
        let mut s: u64 = 42;
        let mut next = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 11) as f64 / (1u64 << 53) as f64 * 100.0
        };
        let pos: Vec<(f64, f64)> = (0..300).map(|_| (next(), next())).collect();
        let tree = Tree::build(&pos);
        for i in [0usize, 77, 299] {
            let got = tree.repulsion(&pos, i as u32, 0.0);
            let mut exp = (0.0, 0.0);
            for j in 0..pos.len() {
                if j != i {
                    add_repel(&mut exp, pos[i].0 - pos[j].0, pos[i].1 - pos[j].1, 1.0);
                }
            }
            assert!(
                (got.0 - exp.0).abs() < 1e-9 && (got.1 - exp.1).abs() < 1e-9,
                "node {i}: {got:?} vs {exp:?}"
            );
        }
    }

    #[test]
    fn coincident_points_do_not_produce_nan() {
        let tree = Tree::build(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)]);
        let f = tree.repulsion(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)], 0, THETA);
        assert!(f.0.is_finite() && f.1.is_finite());
    }
}
