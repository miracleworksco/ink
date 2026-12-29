use crate::eval::{Ctx, eval_interval};
use crate::hold;
use crate::octree::{Cell, Grid, root_for};
use crate::tape::Tape;
use crate::{RegionSel, Setup};
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::sync::Arc;

mod cut;
mod measure;
mod strips;

use cut::clip_poly;
pub(crate) use cut::{
    CUT_DEPTH, ON_SURFACE, SPLIT_BLOCK, facet_cut_tape, facet_in_cells, integrate_pressure, part_surface, part_surface_filtered, six_points, split_cells, visit_part_surface,
};
use measure::centroid;
pub(crate) use measure::{Patch, SHARE_READ, facet_samples, region_facets, region_share, surface_measure, surface_samples};
pub(crate) use strips::{RIM, Strip, face_strips, onto_face, onto_surface, rim_pieces};

/// Restrict a region to the part before clipping its facets. On a wall
/// F = c the mask must read exactly c for F, even between projected samples.
/// Keep the other coordinates free, so a trim can cut between all four samples.
#[derive(Default)]
pub(crate) struct WallMasks {
    walls: Vec<(Tape, RegionSel)>,
    pub(crate) empty: bool,
}

impl WallMasks {
    pub(crate) fn new(s: &Setup, region: &RegionSel, ctx: &Ctx, h: f64) -> Self {
        use ink_core::{graph::BinOp, interval::I, tape::Op};
        // Subdivide only to separate unrelated components whose boxes overlap
        // the field range. An inconclusive bound always falls back to clipping.
        fn air(shape: &Tape, ctx: &Ctx, b: [I; 3], side: (usize, I), depth: u8, vals: &mut Vec<I>) -> bool {
            eval::eval_interval_clamped(shape, ctx, b, &[side], vals).is_none_or(I::none_inside)
                || depth > 0 && (0..8).all(|o| air(shape, ctx, interval::octant(b, o), side, depth - 1, vals))
        }
        let mut masks = Self::default();
        let RegionSel::Field(t) = region else { return masks };
        let domain = std::array::from_fn(|a| I::new(s.lo[a], s.hi[a]));
        // Literal levels need no evaluation. Resolve parameter expressions in
        // this study, never freezing a time or parameter range at one value.
        let instant = s.transient.is_none() && ctx.t_span.is_none() && ctx.p_spans.is_empty();
        let levels = std::cell::OnceCell::new();
        let level = |k: u32| {
            let k = k as usize;
            match s.shape.ssa[k].op {
                Op::Const(c) => Some(c),
                _ if s.shape.fixed[k] => {
                    let v = levels.get_or_init(|| eval::eval_interval_every(&s.shape, ctx, domain))[k];
                    (v.lo == v.hi).then_some(v.lo)
                }
                _ if instant && s.shape.axes_read(k) == 0 => Some(eval::eval_point(&s.shape.cone(k), ctx, [0.0; 3])),
                _ => None,
            }
        };
        for &(index, sign) in ink_core::sign::faces(&s.shape) {
            let (i, positive) = (index as usize, sign > 0.0);
            let ins = s.shape.ssa[i];
            if !matches!(ins.op, Op::Bin(BinOp::Sub)) {
                continue;
            }
            let (j, c, below) = match (level(ins.a), level(ins.b)) {
                (None, Some(c)) => (ins.a, c, positive),
                (Some(c), None) => (ins.b, c, !positive),
                _ => continue,
            };
            if !c.is_finite() || matches!(s.shape.ssa[j as usize].op, Op::Var(_)) {
                continue;
            }
            // Tape::many interns identical expressions. A wall already present in
            // the region has an instruction no later than the region's root.
            let wall = s.shape.cone(j as usize);
            let both = Tape::many(&[t, &wall]);
            let ids = both.output_ids();
            let (mask, f) = (ids[0], ids[1]);
            if f > mask {
                continue;
            }
            // A wall of a union or a cutter need not bound the entire part.
            // Exclude the mask only if it misses one side and the *whole*
            // shape has no interior on the other, even across a rim.
            let (low, high) = (I::new(f64::NEG_INFINITY, c), I::new(c, f64::INFINITY));
            let (inside, outside) = if below { (low, high) } else { (high, low) };
            let mut vals = Vec::new();
            if eval::eval_interval_clamped(&both, ctx, domain, &[(f, inside)], &mut vals).is_some()
                && vals[mask].lo > 1e-9 * h
                && air(&s.shape, ctx, domain, (j as usize, outside), 2, &mut vals)
            {
                masks.empty = true;
                break;
            }
            let mut trim = both.with_consts(&[(f, c)]).cone(mask);
            // A constant negative limit clips the values used to interpolate
            // each crossing, even though it cannot clip the region itself.
            let cuts = trim.conjuncts();
            if cuts.len() > 1 {
                let bounds = eval::eval_interval_every(&trim, ctx, domain);
                let keep: Vec<_> = cuts.iter().filter(|&&(k, up, _)| !(if up { bounds[k].hi } else { -bounds[k].lo } < 0.0)).map(|&(k, up, _)| (k, up)).collect();
                if !keep.is_empty() && keep.len() < cuts.len() {
                    trim = trim.cone_terms(&keep);
                }
            }
            masks.walls.push((s.shape.cone_terms(&[(i, positive)]), RegionSel::Field(Arc::new(trim))));
        }
        masks
    }

    pub(crate) fn select<'a>(&'a self, region: &'a RegionSel, shape: &Tape, ctx: &Ctx, samples: &[V3], h: f64) -> Vec<&'a RegionSel> {
        if self.walls.is_empty() {
            return Vec::new();
        }
        samples
            .par_chunks_exact(4)
            .map(|ps| {
                // Samples identify the active wall, never membership in its trim.
                let active = |wall: &Tape| {
                    ps.iter().all(|&p| {
                        let v = eval::eval_point(wall, ctx, p);
                        v.abs() <= 1e-9 * h && v == eval::eval_point(shape, ctx, p)
                    })
                };
                self.walls.iter().find(|(wall, _)| active(wall)).map_or(region, |x| &x.1)
            })
            .collect()
    }
}

pub(crate) fn surface_facets(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Vec<Facet> {
    let m = crate::mesh::mesh(shape, ctx, lo, hi, 0.5 * h);
    m.tris.iter().filter_map(|t| Facet::new(t.map(|i| m.verts[i as usize]), None, 0.5 * h)).collect()
}

pub(crate) fn lattice_surface(s: &Setup, ctx: &Ctx) -> Option<Vec<Facet>> {
    let step = s.pressure_grid;
    if (0..3).map(|a| ((s.hi[a] - s.lo[a]) / step).ceil() + 2.0).product::<f64>() > 400_000_000.0 {
        return None;
    }
    let lo = s.lo.map(|x| ((x / step).floor() - 1.0) * step);
    let hi = s.hi.map(|x| ((x / step).ceil() + 1.0) * step);
    let (grid, root) = root_for(lo, hi, step, 1);
    // A box touching both a face and an absolute value's kink can have a flat derivative bound:
    // subdivide to separate them; a plateau at zero never counts as proved material.
    fn filled(t: &Tape, ctx: &Ctx, bounds: [interval::I; 3], depth: u8) -> bool {
        if t.zeros_thin(&eval::eval_interval_grad_every(t, ctx, bounds)) {
            return true;
        }
        depth > 0
            && (0..8).all(|corner| {
                let child = std::array::from_fn(|a| {
                    let r = bounds[a];
                    let mid = (r.lo + r.hi) * 0.5;
                    if corner & (1 << a) == 0 { interval::I::new(r.lo, mid) } else { interval::I::new(mid, r.hi) }
                });
                filled(t, ctx, child, depth - 1)
            })
    }
    fn boundary(t: &Tape, ctx: &Ctx, grid: &Grid, cell: Cell, cells: &mut Vec<[i64; 3]>) -> Option<()> {
        let range = eval_interval(t, ctx, grid.cell_box(cell), None);
        if range.lo >= 0.0 || range.hi < 0.0 {
            return Some(());
        }
        if cell.size == 1 {
            if !(range.hi <= 0.0 && filled(t, ctx, grid.cell_box(cell), 2)) {
                return None;
            }
            cells.push(cell.i);
        } else {
            for child in cell.children() {
                boundary(t, ctx, grid, child, cells)?;
            }
        }
        Some(())
    }
    let mut cells = Vec::new();
    boundary(&s.shape, ctx, &grid, root, &mut cells)?;
    let spans = |low: f64, high: f64| {
        let first = (low / s.h).floor() as i64 + 1;
        let end = (high / s.h).ceil() as i64;
        let mut cuts = vec![low];
        cuts.extend((first..end).map(|i| i as f64 * s.h).filter(|x| *x > low && *x < high));
        cuts.push(high);
        cuts
    };
    let mut facets = Vec::new();
    for idx in cells {
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for sign in [-1, 1] {
                let mut neighbor = idx;
                neighbor[axis] += sign;
                if eval_interval(&s.shape, ctx, grid.cell_box(Cell { i: neighbor, size: 1 }), None).lo < 0.0 {
                    continue;
                }
                let mut corner = idx;
                corner[axis] += i64::from(sign > 0);
                let origin = grid.pos(corner);
                let mut opposite = corner;
                opposite[u] += 1;
                opposite[v] += 1;
                let end = grid.pos(opposite);
                let rows = spans(origin[u], end[u]);
                let cols = spans(origin[v], end[v]);
                let mut normal = [0.0; 3];
                normal[axis] = sign as f64;
                for row in rows.windows(2) {
                    for col in cols.windows(2) {
                        let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(a, b)| {
                            let mut p = origin;
                            p[u] = row[a];
                            p[v] = col[b];
                            p
                        });
                        let mid = std::array::from_fn(|k| (corners[0][k] + corners[2][k]) * 0.5);
                        for j in 0..4 {
                            facets.extend(Facet::new([mid, corners[j], corners[(j + 1) % 4]], Some(normal), s.h.min(step)));
                        }
                    }
                }
            }
        }
    }
    Some(facets)
}

pub(crate) fn half_spaces(tape: &Tape, ctx: &Ctx, mid: V3, bounds: [interval::I; 3]) -> Option<Vec<[f64; 4]>> {
    use crate::graph::{BinOp, UnOp};
    use crate::tape::Op;

    let ssa = &tape.ssa;
    let over = eval::eval_interval_grad_every(tape, ctx, bounds);
    let constant = |i: usize| {
        let g = &over[i];
        (g.l == 0.0 && g.v.lo == g.v.hi && g.v.lo.is_finite()).then_some(g.v.lo)
    };
    // Terms are sign * instruction + offset <= 0; only split ops where that equals intersecting the terms.
    let mut pending = vec![(ssa.len() - 1, 1.0, 0.0)];
    let mut seen = Vec::new();
    let mut terms = Vec::new();
    while let Some(term @ (i, sign, offset)) = pending.pop() {
        if seen.contains(&term) {
            continue;
        }
        if seen.len() >= 2 * ssa.len() {
            return None;
        }
        seen.push(term);
        let ins = &ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) | Op::Lipschitz | Op::Real => pending.push((a, sign, offset)),
            // An air branch can lose everywhere in material even when its
            // field overlaps the other branch's interval in air.
            Op::Bin(BinOp::Min) if sign > 0.0 && offset == 0.0 && over[a].v.lo > 0.0 => pending.push((b, sign, offset)),
            Op::Bin(BinOp::Min) if sign > 0.0 && offset == 0.0 && over[b].v.lo > 0.0 => pending.push((a, sign, offset)),
            Op::Bin(BinOp::Mul) if offset == 0.0 && constant(a).is_some_and(|v| v > 0.0) => pending.push((b, sign, offset)),
            Op::Bin(BinOp::Mul) if offset == 0.0 && constant(b).is_some_and(|v| v > 0.0) => pending.push((a, sign, offset)),
            Op::Bin(BinOp::Max) if sign > 0.0 => pending.extend([(a, sign, offset), (b, sign, offset)]),
            Op::Bin(BinOp::Emax) if sign > 0.0 && offset >= 0.0 => pending.extend([(a, sign, offset), (b, sign, offset)]),
            Op::Un(UnOp::Abs) if sign > 0.0 && offset < 0.0 => pending.extend([(a, sign, offset), (a, -sign, offset)]),
            _ if constant(i).is_some_and(|v| sign * v + offset < 0.0) => {}
            _ if over[i].l.is_finite() && over[i].d.iter().all(|d| d.lo == d.hi && d.lo.is_finite()) => terms.push(term),
            Op::Bin(BinOp::Sub) if constant(b).is_some() => pending.push((a, sign, offset - sign * constant(b)?)),
            Op::Bin(BinOp::Add) if constant(b).is_some() => pending.push((a, sign, offset + sign * constant(b)?)),
            Op::Bin(BinOp::Add) if constant(a).is_some() => pending.push((b, sign, offset + sign * constant(a)?)),
            _ => return None,
        }
    }
    terms.sort_unstable_by_key(|t| t.0);
    let mut ids: Vec<usize> = terms.iter().map(|t| t.0).collect();
    ids.dedup();
    let grads = eval::eval_grads_at(tape, ctx, &[mid], &ids);
    let mut planes: Vec<[f64; 4]> = Vec::new();
    for (i, sign, offset) in terms {
        let [v, x, y, z] = grads[ids.binary_search(&i).ok()?][0];
        let len = v3::norm([x, y, z]);
        let plane = [(sign * v + offset) / len, sign * x / len, sign * y / len, sign * z / len];
        if !plane.iter().all(|v| v.is_finite()) {
            return None;
        }
        match planes.iter_mut().find(|p| p[1..] == plane[1..]) {
            Some(p) => p[0] = p[0].max(plane[0]),
            None => planes.push(plane),
        }
    }
    Some(planes)
}

pub(crate) fn polyhedral_surface(s: &Setup, ctx: &Ctx) -> Option<Vec<Facet>> {
    let mid = std::array::from_fn(|a| s.lo[a] + 0.5 * (s.hi[a] - s.lo[a]));
    let side = (0..3).map(|a| s.hi[a] - s.lo[a]).fold(0.0, f64::max) + 2.0 * s.h;
    if !side.is_finite() || (0..3).any(|a| mid[a] + s.h == mid[a]) {
        return None;
    }
    let bounds = mid.map(|x| interval::I::new(x - 0.5 * side, x + 0.5 * side));
    let planes = half_spaces(&s.shape, ctx, mid, bounds)?;
    let mut facets = Vec::new();
    for (i, plane) in planes.iter().enumerate() {
        let normal = [plane[1], plane[2], plane[3]];
        let mut face = hold::plane_piece(plane, side, &[], &|_, _| true);
        for clip in planes[..i].iter().chain(&planes[i + 1..]) {
            face = hold::clip(&face, clip, 0.0);
        }
        let mut todo = vec![face];
        while let Some(poly) = todo.pop() {
            if poly.len() < 3 {
                continue;
            }
            let limits: [(f64, f64); 3] = std::array::from_fn(|a| poly.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a]))));
            let (axis, &(lo, hi)) = limits.iter().enumerate().max_by(|(_, a), (_, b)| (a.1 - a.0).total_cmp(&(b.1 - b.0)))?;
            if hi - lo > 0.5 * s.h {
                let at = lo + 0.5 * (hi - lo);
                todo.extend([-1.0, 1.0].map(|way| clip_poly(&poly, axis, at, way)));
            } else {
                facets.extend(polygon_facets(&poly, normal, 0.5 * s.h, |p| v3::add(mid, p)));
            }
        }
    }
    (!facets.is_empty()).then_some(facets)
}

fn polygon_facets<'a>(poly: &'a [V3], normal: V3, step: f64, point: impl Fn(V3) -> V3 + 'a) -> impl Iterator<Item = Facet> + 'a {
    (2..poly.len()).filter_map(move |k| Facet::new([poly[0], poly[k - 1], poly[k]].map(&point), Some(normal), step))
}

pub(crate) fn clip_facets(facets: &[Facet], mid: V3, planes: &[[f64; 4]], tie: f64) -> Vec<Facet> {
    facets
        .par_iter()
        .flat_map_iter(|f| {
            let corners = f.corners.map(|p| v3::sub(p, mid));
            if planes.iter().all(|p| corners.iter().all(|c| p[0] + v3::dot([p[1], p[2], p[3]], *c) <= tie)) {
                return vec![*f];
            }
            let mut poly = corners.to_vec();
            for p in planes {
                poly = hold::clip(&poly, p, tie);
                if poly.len() < 3 {
                    break;
                }
            }
            polygon_facets(&poly, f.normal, f.step, |p| v3::add(mid, p)).collect()
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct Facet {
    pub(crate) at: V3,
    pub(crate) normal: V3,
    pub(crate) area: f64,
    pub(crate) corners: [V3; 3],
    pub(crate) step: f64,
}

impl Facet {
    fn new([a, b, c]: [V3; 3], normal: Option<V3>, step: f64) -> Option<Facet> {
        let n = v3::normal([a, b, c]);
        let len = v3::norm(n);
        (len > 0.0).then(|| Facet { at: centroid(&[a, b, c]), normal: normal.unwrap_or(n.map(|x| x / len)), area: 0.5 * len, corners: [a, b, c], step })
    }

    pub(crate) fn clipped(&self, lo: V3, hi: V3) -> Vec<Facet> {
        let mut poly = self.corners.to_vec();
        for a in 0..3 {
            poly = clip_poly(&poly, a, lo[a], 1.0);
            poly = clip_poly(&poly, a, hi[a], -1.0);
        }
        polygon_facets(&poly, self.normal, self.step, std::convert::identity).collect()
    }

    pub(crate) fn axial(&self) -> f64 {
        self.area * self.normal.iter().map(|n| n.abs()).sum::<f64>()
    }

    pub(crate) fn reach(&self) -> [interval::I; 3] {
        std::array::from_fn(|a| {
            let xs = self.corners.map(|p| p[a]);
            interval::I::new(xs.into_iter().fold(f64::INFINITY, f64::min) - self.step, xs.into_iter().fold(f64::NEG_INFINITY, f64::max) + self.step)
        })
    }
}

/// Barycentric by cross products against the normal: `|u|^2 |v|^2 - (u.v)^2` cancels on skinny triangles.
pub(crate) fn carry_point(fc: &Facet, on: &[V3], x: V3) -> V3 {
    let [a, b, c] = fc.corners;
    let (u, v, w) = (v3::sub(b, a), v3::sub(c, a), v3::sub(x, a));
    let n = v3::cross(u, v);
    let len = v3::norm(n);
    if len == 0.0 || !len.is_finite() {
        return x;
    }
    let n_hat = n.map(|v| v / len);
    let p = v3::dot(v3::cross(w, v), n_hat) / len;
    let q = v3::dot(v3::cross(u, w), n_hat) / len;
    if !p.is_finite() || !q.is_finite() {
        return x;
    }
    std::array::from_fn(|k| on[0][k] + p * (on[1][k] - on[0][k]) + q * (on[2][k] - on[0][k]))
}

pub(crate) fn carrier<'a>(fc: &'a Facet, shape: &'a Tape, ctx: &'a Ctx, h: f64) -> impl Fn(V3) -> V3 + 'a {
    let on = std::cell::OnceCell::new();
    move |x| carry_point(fc, on.get_or_init(|| onto_face(shape, ctx, &fc.corners, fc.normal, fc.step.max(1e-9 * h))), x)
}

pub(crate) fn split_by_hold<T, H: Copy>(
    pieces: Vec<(T, H)>,
    needs: impl Fn(&H) -> bool,
    mut inside: impl FnMut(&T, H) -> H,
    cut: impl Fn(&T, &mut Vec<T>, &mut Vec<T>),
) -> Vec<(T, H)> {
    let mut next = Vec::with_capacity(pieces.len());
    for (piece, held) in pieces {
        if !needs(&held) {
            next.push((piece, held));
            continue;
        }
        let (mut within, mut without) = (Vec::new(), Vec::new());
        cut(&piece, &mut within, &mut without);
        next.extend(within.into_iter().map(|p| {
            let h = inside(&p, held);
            (p, h)
        }));
        next.extend(without.into_iter().map(|p| (p, held)));
    }
    next
}

#[cfg(test)]
mod tests;
