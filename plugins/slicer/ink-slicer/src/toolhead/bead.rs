//! Moves and deposited beads: the nozzle motion kinds, bead solids and the bead BVH that tells
//! fresh plastic apart from the part.

use serde::{Deserialize, Serialize};

/// How the nozzle is being used along a move, which decides what its tip may touch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Motion {
    /// Not extruding: the whole nozzle, tip included, is rigid crash geometry.
    Travel,
    /// Laying a bead along the surface whose outward normal at the tip is `surface_normal`. The
    /// wetted tip may touch plastic lying along that surface as the nozzle moves, and nothing
    /// else. A normal leaning further from vertical than the toolhead's
    /// [`crate::toolhead::ToolheadEnvelope::max_safe_tilt_deg`] is taken at that limit, so the exemption never
    /// reaches past what the nozzle's own geometry concedes.
    Extrude { surface_normal: [f64; 3] },
    /// Vertically lifting off (`to.z > from.z`) or plunging onto (`to.z < from.z`) a surface at
    /// `anchor_bed_mm` with outward normal `surface_normal`. Unlike [`Motion::Extrude`], the
    /// permitted surface stays fixed in bed coordinates at `anchor_bed_mm` rather than riding
    /// with the nozzle.
    Touch {
        surface_normal: [f64; 3],
        anchor_bed_mm: [f64; 3],
    },
}

/// A deposited bead in bed coordinates, included as collision geometry alongside the design SDF
/// whenever printed plastic extends outside the design surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepositedBead {
    /// Start and end of the nozzle-tip path along the top of the bead (bed coordinates, mm).
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// Half width of the bead in XY (mm).
    pub half_width_mm: f64,
    /// Height of the bead below its top (mm).
    pub height_mm: f64,
}

impl DepositedBead {
    pub fn aabb(&self) -> ([f64; 3], [f64; 3]) {
        let hw = self.half_width_mm;
        (
            [
                self.from[0].min(self.to[0]) - hw,
                self.from[1].min(self.to[1]) - hw,
                self.from[2].min(self.to[2]) - self.height_mm,
            ],
            [
                self.from[0].max(self.to[0]) + hw,
                self.from[1].max(self.to[1]) + hw,
                self.from[2].max(self.to[2]),
            ],
        )
    }

    pub(super) fn eval_grad(&self, p: [f64; 3]) -> (f64, [f64; 3]) {
        let (ax, ay) = (self.from[0], self.from[1]);
        let (dx, dy) = (self.to[0] - ax, self.to[1] - ay);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-18 {
            (((p[0] - ax) * dx + (p[1] - ay) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = ax + t * dx;
        let cy = ay + t * dy;
        let rx = p[0] - cx;
        let ry = p[1] - cy;
        let r = rx.hypot(ry);
        let d_xy = r - self.half_width_mm;
        let z_top = self.from[2] + t * (self.to[2] - self.from[2]);
        let z_bot = z_top - self.height_mm;
        let d_above = p[2] - z_top;
        let d_below = z_bot - p[2];
        let (d_z, gz) = if d_above >= d_below {
            (d_above, 1.0)
        } else {
            (d_below, -1.0)
        };
        let (gx, gy) = if r > 1e-12 {
            (rx / r, ry / r)
        } else {
            (0.0, 0.0)
        };
        let dz = self.to[2] - self.from[2];
        let (dz_gx, dz_gy) = if len2 > 1e-18 && t > 0.0 && t < 1.0 && dz.abs() > 1e-12 {
            let s = -gz * dz / len2;
            (s * dx, s * dy)
        } else {
            (0.0, 0.0)
        };
        if d_xy <= 0.0 && d_z <= 0.0 {
            if d_xy >= d_z {
                (d_xy, [gx, gy, 0.0])
            } else {
                (d_z, [dz_gx, dz_gy, gz])
            }
        } else if d_xy > 0.0 && d_z > 0.0 {
            let v = d_xy.hypot(d_z);
            (
                v,
                [
                    (gx * d_xy + dz_gx * d_z) / v,
                    (gy * d_xy + dz_gy * d_z) / v,
                    gz * d_z / v,
                ],
            )
        } else if d_xy > 0.0 {
            (d_xy, [gx, gy, 0.0])
        } else {
            (d_z, [dz_gx, dz_gy, gz])
        }
    }

    pub(super) fn lower_bound_box(&self, lo: [f64; 3], hi: [f64; 3]) -> f64 {
        let (ax, ay) = (self.from[0], self.from[1]);
        let (dx, dy) = (self.to[0] - ax, self.to[1] - ay);
        let d_xy_lo = seg_box_dist_2d(
            [ax, ay],
            [self.to[0], self.to[1]],
            [lo[0], lo[1]],
            [hi[0], hi[1]],
        ) - self.half_width_mm;
        let len2 = dx * dx + dy * dy;
        let (z_top_lo, z_top_hi) = if len2 > 1e-18 {
            let x_lo = if dx >= 0.0 { lo[0] } else { hi[0] };
            let x_hi = if dx >= 0.0 { hi[0] } else { lo[0] };
            let y_lo = if dy >= 0.0 { lo[1] } else { hi[1] };
            let y_hi = if dy >= 0.0 { hi[1] } else { lo[1] };
            let t_lo = (((x_lo - ax) * dx + (y_lo - ay) * dy) / len2).clamp(0.0, 1.0);
            let t_hi = (((x_hi - ax) * dx + (y_hi - ay) * dy) / len2).clamp(0.0, 1.0);
            let dz = self.to[2] - self.from[2];
            let za = self.from[2] + t_lo * dz;
            let zb = self.from[2] + t_hi * dz;
            (za.min(zb), za.max(zb))
        } else {
            (self.from[2], self.from[2])
        };
        let z_bot_lo = z_top_lo - self.height_mm;
        let d_z_lo = (z_bot_lo - hi[2])
            .max(lo[2] - z_top_hi)
            .max(-0.5 * self.height_mm);
        if d_xy_lo > 0.0 && d_z_lo > 0.0 {
            d_xy_lo.hypot(d_z_lo)
        } else {
            d_xy_lo.max(d_z_lo)
        }
    }

    fn max_penetration(&self) -> f64 {
        self.half_width_mm.max(0.5 * self.height_mm)
    }
}

fn seg_point_dist_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 1e-18 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

fn point_box_dist_2d(p: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    let dx = (lo[0] - p[0]).max(0.0).max(p[0] - hi[0]);
    let dy = (lo[1] - p[1]).max(0.0).max(p[1] - hi[1]);
    dx.hypot(dy)
}

/// Exact Euclidean distance from segment `a..b` to the 2D axis-aligned box `[lo, hi]`.
fn seg_box_dist_2d(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    // Slab intersection test: if the segment enters the box, distance is zero.
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for axis in 0..2 {
        let d = b[axis] - a[axis];
        if d.abs() <= 1e-18 {
            if a[axis] < lo[axis] || a[axis] > hi[axis] {
                t0 = 2.0;
                break;
            }
        } else {
            let mut u0 = (lo[axis] - a[axis]) / d;
            let mut u1 = (hi[axis] - a[axis]) / d;
            if u0 > u1 {
                std::mem::swap(&mut u0, &mut u1);
            }
            t0 = t0.max(u0);
            t1 = t1.min(u1);
        }
    }
    if t0 <= t1 {
        return 0.0;
    }
    let mut best = point_box_dist_2d(a, lo, hi).min(point_box_dist_2d(b, lo, hi));
    for c in [
        [lo[0], lo[1]],
        [hi[0], lo[1]],
        [lo[0], hi[1]],
        [hi[0], hi[1]],
    ] {
        best = best.min(seg_point_dist_2d(c, a, b));
    }
    best
}

fn box_box_dist_3d(a_lo: [f64; 3], a_hi: [f64; 3], b_lo: [f64; 3], b_hi: [f64; 3]) -> f64 {
    let mut sum = 0.0;
    for i in 0..3 {
        let gap = (b_lo[i] - a_hi[i]).max(0.0).max(a_lo[i] - b_hi[i]);
        sum += gap * gap;
    }
    sum.sqrt()
}

fn point_box_dist_3d(p: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> f64 {
    let mut sum = 0.0;
    for i in 0..3 {
        let gap = (lo[i] - p[i]).max(0.0).max(p[i] - hi[i]);
        sum += gap * gap;
    }
    sum.sqrt()
}

#[derive(Clone, Debug)]
struct BeadBvhNode {
    lo: [f64; 3],
    hi: [f64; 3],
    max_pen: f64,
    kind: BeadBvhKind,
}

#[derive(Clone, Debug)]
enum BeadBvhKind {
    Leaf { start: usize, end: usize },
    Branch { left: usize, right: usize },
}

#[inline]
fn cell_edge(origin: f64, cell: f64, idx: usize) -> f64 {
    origin + idx as f64 * cell
}

/// Exact conservative 2D max-Z mipmap over all deposited beads in a [`BeadBvh`].
///
/// Level 0 stores, for each XY cell, the maximum top Z of every bead whose XY AABB overlaps that
/// cell (`-inf` when empty). Higher levels store the 2x2 maximum of their children. Querying the
/// pyramid over a query box dilated outward by `r >= 0` yields a provably sound lower bound
/// `min(r, lo.z - z_max)` on all beads in O(1) without touching the BVH.
#[derive(Clone, Debug, Default)]
struct BeadMaxZPyramid {
    origin: [f64; 2],
    hi: [f64; 2],
    cell: f64,
    n0: [usize; 2],
    levels: Vec<([usize; 2], Vec<f64>)>,
}

impl BeadMaxZPyramid {
    fn build(beads: &[DepositedBead], root_lo: [f64; 3], root_hi: [f64; 3]) -> Self {
        let span = [root_hi[0] - root_lo[0], root_hi[1] - root_lo[1]];
        if beads.is_empty() || span.iter().any(|&s| !s.is_finite() || s < 0.0) {
            return Self::default();
        }
        let area = span[0].max(1.0) * span[1].max(1.0);
        let mut cell = (area / 16_384.0).sqrt().max(1.0);
        let mut n0 = [0usize; 2];
        loop {
            for a in 0..2 {
                n0[a] = ((span[a] / cell).ceil() as usize).max(1);
            }
            if n0[0].saturating_mul(n0[1]) <= 65_536 {
                break;
            }
            cell *= 1.25;
        }
        let origin = [root_lo[0], root_lo[1]];
        for a in 0..2 {
            while cell_edge(origin[a], cell, n0[a]) < root_hi[a] {
                n0[a] += 1;
            }
        }
        let hi = [
            cell_edge(origin[0], cell, n0[0]),
            cell_edge(origin[1], cell, n0[1]),
        ];
        let [nx, ny] = n0;
        let mut level0 = vec![f64::NEG_INFINITY; nx * ny];
        for b in beads {
            let (blo, bhi) = b.aabb();
            let z_top = bhi[2];
            if !z_top.is_finite()
                || !blo[0].is_finite()
                || !blo[1].is_finite()
                || !bhi[0].is_finite()
                || !bhi[1].is_finite()
            {
                return Self::default();
            }
            let mut ix0 =
                (((blo[0] - origin[0]) / cell).floor() as isize).clamp(0, nx as isize - 1) as usize;
            while ix0 > 0 && cell_edge(origin[0], cell, ix0) > blo[0] {
                ix0 -= 1;
            }
            let mut ix1 =
                (((bhi[0] - origin[0]) / cell).floor() as isize).clamp(0, nx as isize - 1) as usize;
            while ix1 + 1 < nx && cell_edge(origin[0], cell, ix1 + 1) < bhi[0] {
                ix1 += 1;
            }
            let mut iy0 =
                (((blo[1] - origin[1]) / cell).floor() as isize).clamp(0, ny as isize - 1) as usize;
            while iy0 > 0 && cell_edge(origin[1], cell, iy0) > blo[1] {
                iy0 -= 1;
            }
            let mut iy1 =
                (((bhi[1] - origin[1]) / cell).floor() as isize).clamp(0, ny as isize - 1) as usize;
            while iy1 + 1 < ny && cell_edge(origin[1], cell, iy1 + 1) < bhi[1] {
                iy1 += 1;
            }
            for iy in iy0..=iy1 {
                let row = iy * nx;
                for ix in ix0..=ix1 {
                    let slot = &mut level0[row + ix];
                    if z_top > *slot {
                        *slot = z_top;
                    }
                }
            }
        }
        let mut levels = vec![(n0, level0)];
        loop {
            let (prev_n, prev) = levels.last().unwrap();
            if prev_n[0] <= 1 && prev_n[1] <= 1 {
                break;
            }
            let next_n = [prev_n[0].div_ceil(2), prev_n[1].div_ceil(2)];
            let [pnx, pny] = *prev_n;
            let [nnx, nny] = next_n;
            let mut next = vec![f64::NEG_INFINITY; nnx * nny];
            for iy in 0..nny {
                let y0 = iy * 2;
                let y1 = (y0 + 1).min(pny - 1);
                for ix in 0..nnx {
                    let x0 = ix * 2;
                    let x1 = (x0 + 1).min(pnx - 1);
                    let mut m = f64::NEG_INFINITY;
                    for y in y0..=y1 {
                        let row = y * pnx;
                        for x in x0..=x1 {
                            m = m.max(prev[row + x]);
                        }
                    }
                    next[iy * nnx + ix] = m;
                }
            }
            levels.push((next_n, next));
        }
        Self {
            origin,
            hi,
            cell,
            n0,
            levels,
        }
    }

    /// Sound lower bound on `min_{b} b.lower_bound_box(lo, hi)` using the dilated max-Z mipmap.
    /// Valid for any finite `r >= 0.0`. Returns `None` if the pyramid is empty or edge checks
    /// cannot certify coverage.
    #[inline]
    fn lower_bound(&self, lo: [f64; 3], hi: [f64; 3], r: f64) -> Option<f64> {
        if self.levels.is_empty() || !r.is_finite() || r < 0.0 {
            return None;
        }
        // Dilate query XY outward by `r` with outward IEEE-754 rounding so every bead outside
        // `[qlo, qhi]` is provably at 2D XY distance >= `r` from `[lo, hi]`.
        let qlo = [(lo[0] - r).next_down(), (lo[1] - r).next_down()];
        let qhi = [(hi[0] + r).next_up(), (hi[1] + r).next_up()];
        if qhi[0] < self.origin[0]
            || qlo[0] > self.hi[0]
            || qhi[1] < self.origin[1]
            || qlo[1] > self.hi[1]
        {
            return Some(r);
        }
        let clo = [qlo[0].max(self.origin[0]), qlo[1].max(self.origin[1])];
        let chi = [qhi[0].min(self.hi[0]), qhi[1].min(self.hi[1])];
        let max_span_cells = ((chi[0] - clo[0]) / self.cell).max((chi[1] - clo[1]) / self.cell);
        let mut lvl = 0usize;
        let mut scale = 1.0f64;
        while lvl + 1 < self.levels.len() && max_span_cells > 2.5 * scale {
            lvl += 1;
            scale *= 2.0;
        }
        let (dims, data) = &self.levels[lvl];
        let step = self.cell * scale;
        let mut i0 = [0usize; 2];
        let mut i1 = [0usize; 2];
        for a in 0..2 {
            let n_lvl = dims[a];
            let mut a0 = (((clo[a] - self.origin[a]) / step).floor() as isize)
                .clamp(0, n_lvl as isize - 1) as usize;
            while a0 > 0 && cell_edge(self.origin[a], self.cell, a0 << lvl) > clo[a] {
                a0 -= 1;
            }
            if cell_edge(self.origin[a], self.cell, a0 << lvl) > clo[a] {
                return None;
            }
            let mut a1 = (((chi[a] - self.origin[a]) / step).floor() as isize)
                .clamp(0, n_lvl as isize - 1) as usize;
            while a1 + 1 < n_lvl
                && cell_edge(self.origin[a], self.cell, ((a1 + 1) << lvl).min(self.n0[a])) < chi[a]
            {
                a1 += 1;
            }
            if cell_edge(self.origin[a], self.cell, ((a1 + 1) << lvl).min(self.n0[a])) < chi[a] {
                return None;
            }
            i0[a] = a0;
            i1[a] = a1;
        }
        let nx = dims[0];
        let mut z_max = f64::NEG_INFINITY;
        for iy in i0[1]..=i1[1] {
            let row = iy * nx;
            for ix in i0[0]..=i1[0] {
                z_max = z_max.max(data[row + ix]);
            }
        }
        if !z_max.is_finite() {
            return Some(r);
        }
        Some(r.min((lo[2] - z_max).next_down()))
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct BeadBvh {
    beads: Vec<DepositedBead>,
    nodes: Vec<BeadBvhNode>,
    max_z: BeadMaxZPyramid,
}

impl BeadBvh {
    pub(super) fn build(mut beads: Vec<DepositedBead>) -> Self {
        if beads.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(beads.len());
        fn build_node(
            beads: &mut [DepositedBead],
            offset: usize,
            nodes: &mut Vec<BeadBvhNode>,
        ) -> usize {
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            let mut max_pen = 0.0f64;
            for b in beads.iter() {
                let (blo, bhi) = b.aabb();
                max_pen = max_pen.max(b.max_penetration());
                for i in 0..3 {
                    lo[i] = lo[i].min(blo[i]);
                    hi[i] = hi[i].max(bhi[i]);
                }
            }
            let idx = nodes.len();
            if beads.len() <= 4 {
                nodes.push(BeadBvhNode {
                    lo,
                    hi,
                    max_pen,
                    kind: BeadBvhKind::Leaf {
                        start: offset,
                        end: offset + beads.len(),
                    },
                });
                return idx;
            }
            let span = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
            let axis = if span[0] >= span[1] && span[0] >= span[2] {
                0
            } else if span[1] >= span[2] {
                1
            } else {
                2
            };
            let mid = beads.len() / 2;
            beads.select_nth_unstable_by(mid, |a, b| {
                let ca = a.from[axis] + a.to[axis];
                let cb = b.from[axis] + b.to[axis];
                ca.total_cmp(&cb)
            });
            nodes.push(BeadBvhNode {
                lo,
                hi,
                max_pen,
                kind: BeadBvhKind::Leaf { start: 0, end: 0 },
            });
            let (l_slice, r_slice) = beads.split_at_mut(mid);
            let left = build_node(l_slice, offset, nodes);
            let right = build_node(r_slice, offset + mid, nodes);
            nodes[idx].kind = BeadBvhKind::Branch { left, right };
            idx
        }
        build_node(&mut beads, 0, &mut nodes);
        let max_z = BeadMaxZPyramid::build(&beads, nodes[0].lo, nodes[0].hi);
        Self {
            beads,
            nodes,
            max_z,
        }
    }

    #[inline]
    fn node_box_lb(node: &BeadBvhNode, lo: [f64; 3], hi: [f64; 3]) -> f64 {
        let d = box_box_dist_3d(lo, hi, node.lo, node.hi);
        if d > 0.0 { d } else { -node.max_pen }
    }

    #[inline]
    fn node_point_lb(node: &BeadBvhNode, p: [f64; 3]) -> f64 {
        let d = point_box_dist_3d(p, node.lo, node.hi);
        if d > 0.0 { d } else { -node.max_pen }
    }

    /// Lower bound of all beads over `[lo, hi]`, clamped by `best`.
    ///
    /// - Any subtree whose conservative node bound `d_node >= accept_above` is accepted directly
    ///   (`best = best.min(d_node)`) without descending into its children, since it already
    ///   certifies clearance `>= accept_above` while preserving a provably sound lower bound.
    /// - Pass `accept_above = f64::INFINITY` to resolve the tightest per-bead bound (used on
    ///   terminal cells).
    /// - Stops early as soon as `best < stop_below`.
    pub(super) fn lower_bound_box(
        &self,
        lo: [f64; 3],
        hi: [f64; 3],
        mut best: f64,
        accept_above: f64,
        stop_below: f64,
    ) -> f64 {
        if self.nodes.is_empty() {
            return best;
        }
        let d_root = Self::node_box_lb(&self.nodes[0], lo, hi);
        if d_root >= best {
            return best;
        }
        if d_root >= accept_above {
            return best.min(d_root);
        }
        if accept_above >= 0.0
            && accept_above.is_finite()
            && let Some(lb) = self.max_z.lower_bound(lo, hi, accept_above)
            && lb >= accept_above
        {
            return best.min(lb);
        }
        let mut stack = [0usize; 128];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp]];
            let d_node = Self::node_box_lb(node, lo, hi);
            if d_node >= best {
                continue;
            }
            if d_node >= accept_above {
                best = best.min(d_node);
                continue;
            }
            match node.kind {
                BeadBvhKind::Leaf { start, end } => {
                    for b in &self.beads[start..end] {
                        best = best.min(b.lower_bound_box(lo, hi));
                        if best < stop_below {
                            return best;
                        }
                    }
                }
                BeadBvhKind::Branch { left, right } => {
                    let dl = Self::node_box_lb(&self.nodes[left], lo, hi);
                    let dr = Self::node_box_lb(&self.nodes[right], lo, hi);
                    let mut visit = |child: usize, dc: f64, best: &mut f64, sp: &mut usize| {
                        if dc >= *best {
                            return;
                        }
                        if dc >= accept_above {
                            *best = (*best).min(dc);
                            return;
                        }
                        if *sp < stack.len() {
                            stack[*sp] = child;
                            *sp += 1;
                        } else {
                            // Fail closed: keep the node's own conservative lower bound.
                            *best = (*best).min(dc);
                        }
                    };
                    if dl <= dr {
                        visit(right, dr, &mut best, &mut sp);
                        visit(left, dl, &mut best, &mut sp);
                    } else {
                        visit(left, dl, &mut best, &mut sp);
                        visit(right, dr, &mut best, &mut sp);
                    }
                }
            }
        }
        best
    }

    /// Collect every bead whose lower bound over `[lo, hi]` is strictly below `threshold`, along
    /// with a provably sound lower bound `outside_lb >= threshold` covering every skipped bead.
    ///
    /// For any sub-box `[sub_lo, sub_hi] ⊆ [lo, hi]` and any point `p ∈ [lo, hi]`, every skipped
    /// bead is guaranteed to have distance `>= outside_lb`.
    pub(super) fn collect_within(
        &self,
        lo: [f64; 3],
        hi: [f64; 3],
        threshold: f64,
    ) -> (Vec<DepositedBead>, f64) {
        let mut out = Vec::new();
        let mut outside_lb = f64::INFINITY;
        if self.nodes.is_empty() {
            return (out, outside_lb);
        }
        let d_root = Self::node_box_lb(&self.nodes[0], lo, hi);
        if d_root >= threshold {
            return (out, d_root);
        }
        let mut stack = Vec::with_capacity(64);
        stack.push(0usize);
        while let Some(idx) = stack.pop() {
            let node = &self.nodes[idx];
            let d_node = Self::node_box_lb(node, lo, hi);
            if d_node >= threshold {
                outside_lb = outside_lb.min(d_node);
                continue;
            }
            match node.kind {
                BeadBvhKind::Leaf { start, end } => {
                    for &b in &self.beads[start..end] {
                        let lb = b.lower_bound_box(lo, hi);
                        if lb < threshold {
                            out.push(b);
                        } else {
                            outside_lb = outside_lb.min(lb);
                        }
                    }
                }
                BeadBvhKind::Branch { left, right } => {
                    stack.push(right);
                    stack.push(left);
                }
            }
        }
        (out, outside_lb)
    }

    pub(super) fn eval_grad(&self, p: [f64; 3], mut best: f64) -> Option<(f64, [f64; 3])> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_grad = [0.0; 3];
        let mut found = false;
        let mut stack = [0usize; 128];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp]];
            if Self::node_point_lb(node, p) >= best {
                continue;
            }
            match node.kind {
                BeadBvhKind::Leaf { start, end } => {
                    for b in &self.beads[start..end] {
                        let (v, g) = b.eval_grad(p);
                        if v < best {
                            best = v;
                            best_grad = g;
                            found = true;
                        }
                    }
                }
                BeadBvhKind::Branch { left, right } => {
                    let dl = Self::node_point_lb(&self.nodes[left], p);
                    let dr = Self::node_point_lb(&self.nodes[right], p);
                    if dl <= dr {
                        if dr < best && sp < stack.len() {
                            stack[sp] = right;
                            sp += 1;
                        }
                        if dl < best && sp < stack.len() {
                            stack[sp] = left;
                            sp += 1;
                        }
                    } else {
                        if dl < best && sp < stack.len() {
                            stack[sp] = left;
                            sp += 1;
                        }
                        if dr < best && sp < stack.len() {
                            stack[sp] = right;
                            sp += 1;
                        }
                    }
                }
            }
        }
        found.then_some((best, best_grad))
    }
}
