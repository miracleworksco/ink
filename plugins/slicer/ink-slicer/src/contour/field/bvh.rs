//! Bounding-volume hierarchy and exact distance/ray queries over 2D `C_0` primitives.

use super::super::geom::{closest_point_on_arc_sq, closest_point_on_segment_sq};

#[derive(Clone, Copy)]
pub(in crate::contour) struct PrimBbox {
    pub(in crate::contour) prim: PrimGeom,
    pub(in crate::contour) lo: [f64; 2],
    pub(in crate::contour) hi: [f64; 2],
    pub(in crate::contour) is_hole: bool,
    pub(in crate::contour) loop_id: usize,
}

impl PrimBbox {
    // The full circles set the origin of both wall and compensated-hole grids.
    // Keep their sampling phase independent of the tighter search boxes.
    pub(in crate::contour) fn extend_grid_bounds(&self, lo: &mut [f64; 2], hi: &mut [f64; 2]) {
        for k in 0..2 {
            let (a, b) = match self.prim {
                PrimGeom::Line { .. } => (self.lo[k], self.hi[k]),
                PrimGeom::Arc { center, radius, .. } => (center[k] - radius, center[k] + radius),
            };
            lo[k] = lo[k].min(a);
            hi[k] = hi[k].max(b);
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::contour) enum PrimGeom {
    Line {
        a: [f64; 2],
        b: [f64; 2],
    },
    Arc {
        start: [f64; 2],
        end: [f64; 2],
        center: [f64; 2],
        radius: f64,
        a0: f64,
        sweep: f64,
        ccw: bool,
    },
}

impl PrimGeom {
    /// Exact squared distance and closest point from `p` to this primitive.
    #[inline]
    pub(in crate::contour) fn closest_sq(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        match *self {
            Self::Line { a, b } => closest_point_on_segment_sq(p, a, b),
            Self::Arc {
                start,
                end,
                center,
                radius,
                a0,
                sweep,
                ccw,
            } => closest_point_on_arc_sq(p, start, end, center, radius, a0, sweep, ccw),
        }
    }

    /// Whether the `+X` ray from `(px, py)` crosses this primitive an odd number of times,
    /// splitting arcs at vertical extrema `±pi/2` into Y-monotonic pieces so shared line/arc
    /// endpoints use the exact same half-open Y convention with zero chord-sagitta sign mismatch.
    #[inline]
    pub(in crate::contour) fn ray_toggles(&self, px: f64, py: f64) -> bool {
        match *self {
            Self::Line { a, b } => {
                ((a[1] > py) != (b[1] > py))
                    && (px < a[0] + (b[0] - a[0]) * (py - a[1]) / (b[1] - a[1]))
            }
            Self::Arc {
                start,
                end,
                center,
                radius,
                a0,
                sweep,
                ccw,
            } => {
                let dir = if ccw { 1.0 } else { -1.0 };
                let mut splits = [0.0f64; 4];
                let mut n_sp = 0usize;
                splits[n_sp] = 0.0;
                n_sp += 1;
                for target in [std::f64::consts::FRAC_PI_2, -std::f64::consts::FRAC_PI_2] {
                    let u = (dir * (target - a0)).rem_euclid(std::f64::consts::TAU);
                    if u > 1e-12 && u < sweep - 1e-12 {
                        splits[n_sp] = u;
                        n_sp += 1;
                    }
                }
                splits[n_sp] = sweep;
                n_sp += 1;
                splits[..n_sp].sort_by(|a, b| a.total_cmp(b));

                let pt_at = |i: usize, u: f64| -> [f64; 2] {
                    if i == 0 {
                        start
                    } else if i + 1 == n_sp {
                        end
                    } else {
                        let th = a0 + dir * u;
                        [center[0] + radius * th.cos(), center[1] + radius * th.sin()]
                    }
                };

                let mut toggled = false;
                for k in 0..(n_sp - 1) {
                    let ua = splits[k];
                    let ub = splits[k + 1];
                    let pa = pt_at(k, ua);
                    let pb_pt = pt_at(k + 1, ub);
                    if (pa[1] > py) != (pb_pt[1] > py) {
                        let dy = py - center[1];
                        let dx = (radius * radius - dy * dy).max(0.0).sqrt();
                        let th_mid = a0 + dir * 0.5 * (ua + ub);
                        let x_hit = if th_mid.cos() >= 0.0 {
                            center[0] + dx
                        } else {
                            center[0] - dx
                        };
                        if px < x_hit {
                            toggled = !toggled;
                        }
                    }
                }
                toggled
            }
        }
    }
}

/// Which primitives a boundary query considers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::contour) enum Which {
    Any,
    Holes,
    Outers,
}

/// Bounding-volume tree over a slice's boundary primitives: nodes split at the median along
/// the longer axis of their primitive centres, up to [`PrimBvh::LEAF`] primitives per leaf.
/// Queries are exact; the tree only prunes primitives that cannot matter.
#[derive(Default)]
pub(in crate::contour) struct PrimBvh {
    nodes: Vec<BvhNode>,
    /// Primitive indices, grouped so each leaf owns a contiguous range.
    order: Vec<u32>,
}

#[derive(Clone, Copy)]
struct BvhNode {
    lo: [f64; 2],
    hi: [f64; 2],
    /// Whether the subtree holds any hole / any outer primitive.
    holes: bool,
    outers: bool,
    /// Leaf: `order[first..first + count]`. Internal (`count == 0`): children are the next
    /// node and node `first`.
    first: u32,
    count: u32,
}

/// Squared distance from `p` to the box `[lo, hi]` (0 inside). Monotone in the box, so a
/// node's bound never exceeds the bound of any primitive box it encloses.
#[inline]
pub(in crate::contour) fn box_dist2(p: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    let dx = if p[0] < lo[0] {
        lo[0] - p[0]
    } else if p[0] > hi[0] {
        p[0] - hi[0]
    } else {
        0.0
    };
    let dy = if p[1] < lo[1] {
        lo[1] - p[1]
    } else if p[1] > hi[1] {
        p[1] - hi[1]
    } else {
        0.0
    };
    dx * dx + dy * dy
}

/// The nearest of the primitives `candidates` (in any order) to `p` with squared
/// distance `<= max_d2`: `(squared distance, closest point, index)`, the lowest index on a tie.
#[inline]
pub(super) fn nearest_in(
    prims: &[PrimBbox],
    candidates: impl Iterator<Item = usize>,
    p: [f64; 2],
    max_d2: f64,
) -> Option<(f64, [f64; 2], usize)> {
    let mut best: Option<(f64, [f64; 2], usize)> = None;
    for i in candidates {
        let pb = &prims[i];
        if box_dist2(p, pb.lo, pb.hi) > best.map_or(max_d2, |b| b.0) {
            continue;
        }
        let (d2, q) = pb.prim.closest_sq(p);
        let better = match best {
            None => d2 <= max_d2,
            Some((bd2, _, bi)) => d2 < bd2 || (d2 == bd2 && i < bi),
        };
        if better {
            best = Some((d2, q, i));
        }
    }
    best
}

impl PrimBvh {
    const LEAF: usize = 4;

    pub(in crate::contour) fn build(prims: &[PrimBbox]) -> Self {
        let mut bvh = Self {
            nodes: Vec::with_capacity(2 * prims.len() / Self::LEAF + 1),
            order: (0..prims.len() as u32).collect(),
        };
        if !prims.is_empty() {
            bvh.build_node(prims, 0, prims.len());
        }
        bvh
    }

    fn build_node(&mut self, prims: &[PrimBbox], start: usize, end: usize) -> usize {
        let mut node = BvhNode {
            lo: [f64::INFINITY; 2],
            hi: [f64::NEG_INFINITY; 2],
            holes: false,
            outers: false,
            first: start as u32,
            count: (end - start) as u32,
        };
        let (mut clo, mut chi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &i in &self.order[start..end] {
            let pb = &prims[i as usize];
            for k in 0..2 {
                node.lo[k] = node.lo[k].min(pb.lo[k]);
                node.hi[k] = node.hi[k].max(pb.hi[k]);
                let c = 0.5 * (pb.lo[k] + pb.hi[k]);
                clo[k] = clo[k].min(c);
                chi[k] = chi[k].max(c);
            }
            node.holes |= pb.is_hole;
            node.outers |= !pb.is_hole;
        }
        let id = self.nodes.len();
        self.nodes.push(node);
        if end - start <= Self::LEAF {
            return id;
        }
        let axis = usize::from(chi[1] - clo[1] > chi[0] - clo[0]);
        let mid = (start + end) / 2;
        let centre = |i: &u32| prims[*i as usize].lo[axis] + prims[*i as usize].hi[axis];
        self.order[start..end]
            .select_nth_unstable_by(mid - start, |a, b| centre(a).total_cmp(&centre(b)));
        self.build_node(prims, start, mid);
        let right = self.build_node(prims, mid, end);
        self.nodes[id].first = right as u32;
        self.nodes[id].count = 0;
        id
    }

    /// Nearest primitive of kind `which` passing `pred` with squared distance `<= max_d2`:
    /// `(squared distance, closest point, primitive index)`, the lowest index on a tie (as a
    /// linear scan in index order keeping strict improvements would pick).
    pub(in crate::contour) fn nearest<P: Fn(&PrimBbox) -> bool>(
        &self,
        prims: &[PrimBbox],
        p: [f64; 2],
        which: Which,
        pred: &P,
        max_d2: f64,
    ) -> Option<(f64, [f64; 2], usize)> {
        let wanted = |n: &BvhNode| match which {
            Which::Any => true,
            Which::Holes => n.holes,
            Which::Outers => n.outers,
        };
        let mut best: Option<(f64, [f64; 2], usize)> = None;
        let mut stack = [(0u32, 0.0f64); 64];
        let mut top = 0usize;
        if let Some(root) = self.nodes.first() {
            stack[0] = (0, box_dist2(p, root.lo, root.hi));
            top = 1;
        }
        while top > 0 {
            top -= 1;
            let (id, bound) = stack[top];
            // Equal bounds are still visited: they may hold a lower index at the same distance.
            if bound > best.map_or(max_d2, |b| b.0) {
                continue;
            }
            let node = &self.nodes[id as usize];
            if !wanted(node) {
                continue;
            }
            if node.count > 0 {
                let (s, e) = (node.first as usize, (node.first + node.count) as usize);
                let leaf = self.order[s..e].iter().map(|&i| i as usize).filter(|&i| {
                    let pb = &prims[i];
                    let kind_ok = match which {
                        Which::Any => true,
                        Which::Holes => pb.is_hole,
                        Which::Outers => !pb.is_hole,
                    };
                    kind_ok && pred(pb)
                });
                let cap = best.map_or(max_d2, |b| b.0);
                if let Some(b) = nearest_in(prims, leaf, p, cap)
                    && best.is_none_or(|(bd2, _, bi)| b.0 < bd2 || (b.0 == bd2 && b.2 < bi))
                {
                    best = Some(b);
                }
            } else {
                let (l, r) = (id + 1, node.first);
                let bl = box_dist2(p, self.nodes[l as usize].lo, self.nodes[l as usize].hi);
                let br = box_dist2(p, self.nodes[r as usize].lo, self.nodes[r as usize].hi);
                // Nearer child on top, so it tightens the bound before the farther one is seen.
                // A median-split tree over `u32` indices is far shallower than the stack.
                let (near, far) = if bl <= br {
                    ((l, bl), (r, br))
                } else {
                    ((r, br), (l, bl))
                };
                stack[top] = far;
                stack[top + 1] = near;
                top += 2;
            }
        }
        best
    }

    /// Primitives whose boxes lie within squared distance `r2` of the box `[lo, hi]`.
    pub(super) fn within_box(
        &self,
        prims: &[PrimBbox],
        lo: [f64; 2],
        hi: [f64; 2],
        r2: f64,
    ) -> Vec<u32> {
        let gap2 = |a: [f64; 2], b: [f64; 2]| {
            let dx = (a[0] - hi[0]).max(lo[0] - b[0]).max(0.0);
            let dy = (a[1] - hi[1]).max(lo[1] - b[1]).max(0.0);
            dx * dx + dy * dy
        };
        let mut out = Vec::new();
        let mut stack: Vec<u32> = Vec::with_capacity(64);
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id as usize];
            if gap2(node.lo, node.hi) > r2 {
                continue;
            }
            if node.count > 0 {
                let (s, e) = (node.first as usize, (node.first + node.count) as usize);
                out.extend(self.order[s..e].iter().copied().filter(|&i| {
                    let pb = &prims[i as usize];
                    gap2(pb.lo, pb.hi) <= r2
                }));
            } else {
                stack.push(node.first);
                stack.push(id + 1);
            }
        }
        out
    }

    /// Exact `+X` ray parity test against all `Line` and `Arc` primitives in `prims`.
    pub(super) fn ray_inside(&self, prims: &[PrimBbox], p: [f64; 2]) -> bool {
        self.ray_inside_where(prims, p, |_| true)
    }

    /// Exact `+X` ray parity test restricted to primitives belonging to `loop_id`.
    pub(in crate::contour) fn ray_inside_loop(
        &self,
        prims: &[PrimBbox],
        p: [f64; 2],
        loop_id: usize,
    ) -> bool {
        self.ray_inside_where(prims, p, |pb| pb.loop_id == loop_id)
    }

    #[inline]
    fn ray_inside_where<P: Fn(&PrimBbox) -> bool>(
        &self,
        prims: &[PrimBbox],
        p: [f64; 2],
        pred: P,
    ) -> bool {
        let (px, py) = (p[0], p[1]);
        let mut inside = false;
        let mut stack = [0u32; 64];
        let mut top = 0usize;
        if !self.nodes.is_empty() {
            stack[0] = 0;
            top = 1;
        }
        while top > 0 {
            top -= 1;
            let id = stack[top];
            let node = &self.nodes[id as usize];
            if py < node.lo[1] - 1e-12 || py > node.hi[1] + 1e-12 || px > node.hi[0] + 1e-12 {
                continue;
            }
            if node.count > 0 {
                let (s, e) = (node.first as usize, (node.first + node.count) as usize);
                for &idx in &self.order[s..e] {
                    let pb = &prims[idx as usize];
                    if py < pb.lo[1] - 1e-12
                        || py > pb.hi[1] + 1e-12
                        || px > pb.hi[0] + 1e-12
                        || !pred(pb)
                    {
                        continue;
                    }
                    if pb.prim.ray_toggles(px, py) {
                        inside = !inside;
                    }
                }
            } else {
                stack[top] = node.first;
                stack[top + 1] = id + 1;
                top += 2;
            }
        }
        inside
    }
}
