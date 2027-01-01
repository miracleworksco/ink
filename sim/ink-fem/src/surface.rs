use crate::eval::{Ctx, eval_interval};
use crate::hold;
use crate::octree::{Cell, Grid, root_for};
use crate::tape::Tape;
use crate::{RegionSel, Setup};
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::sync::Arc;

mod conform;
mod cut;
mod lines;
mod measure;
mod strips;

use cut::clip_poly;
pub(crate) use cut::{
    CUT_DEPTH, ON_SURFACE, SPLIT_BLOCK, conforming_surface, facet_cut_tape, facet_in_cells, integrate_pressure, part_surface, part_surface_filtered, six_points, split_cells,
    visit_part_surface,
};
pub(crate) use lines::{Patch, surface_measure};
use measure::centroid;
pub(crate) use measure::{any_on_surface, facet_samples, film_carrier, is_hair, region_cut, region_share, share_under, surface_samples};
pub(crate) use strips::{RIM, onto_face, onto_surface};

/// A region as each facet meets it. A part of its field that runs along the face under a facet (its level a hair
/// clear of a bore's wall) does not cut it there: the facet's chord would. It is held at its level on that face.
#[derive(Default)]
pub(crate) struct FaceMasks<'a> {
    /// The part, where its facets conform to it.
    pub(crate) shape: Option<&'a Tape>,
    masks: Vec<RegionSel>,
    /// Per facet, its mask.
    of: Vec<u32>,
}

/// The smooth parts of a field that its choices (a union's, a clamp's, a size's) read. One of those level at a facet's
/// four samples, which lie on its face, one within the others, is level there. A choice may not be: it can be level at
/// all four and turn between them, round a spot. None for a field that reads a slope, which no level keeps.
/// Then the parts worked out from a choice (a bore's wall by a repeat's or a mirror's own `x`), smooth where bounds
/// settle that: whether each is one, and the choices it reads.
fn smooth_parts(t: &Tape) -> (Vec<usize>, Vec<(usize, Vec<usize>)>) {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let picks = |i: usize| matches!(t.ssa[i].op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Un(UnOp::Abs | UnOp::Floor) | Op::Select | Op::Grid(..));
    let mut chooses = vec![false; t.ssa.len()];
    for (i, ins) in t.ssa.iter().enumerate() {
        let (args, n) = ins.args();
        chooses[i] = match ins.op {
            Op::Deriv(_) | Op::CornerReach(..) => return Default::default(),
            _ if picks(i) => true,
            _ => args[..n].iter().any(|&a| chooses[a as usize]),
        };
    }
    let (mut seen, mut out, mut made, mut todo) = (vec![false; t.ssa.len()], Vec::new(), Vec::new(), vec![(t.ssa.len() - 1, false)]);
    while let Some((i, within)) = todo.pop() {
        if t.axes_read(i) == 0 || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let ins = &t.ssa[i];
        if chooses[i] {
            // A field read or promised in a frame is its first argument alone: the frame stays the frame.
            let through = matches!(ins.op, Op::Read | Op::Lipschitz | Op::Tag(_) | Op::Real);
            let (args, n) = if through { ([ins.a; 3], 1) } else { ins.args() };
            let part = !picks(i) && !through;
            if part && !within {
                made.push(i);
            }
            todo.extend(args[..n].iter().map(|&a| (a as usize, part || through && within)));
        } else {
            out.push(i);
        }
    }
    let read = |i: usize| {
        let (mut seen, mut todo) = (std::collections::BTreeSet::new(), vec![i]);
        while let Some(i) = todo.pop() {
            if t.axes_read(i) != 0 && seen.insert(i) {
                let (args, n) = t.ssa[i].args();
                todo.extend(args[..n].iter().map(|&a| a as usize));
            }
        }
        seen.into_iter().filter(|&i| picks(i)).collect()
    };
    (out, made.into_iter().map(|i| (i, read(i))).collect())
}

/// Whether choice `i` goes one way wherever `over` bounds what it reads.
fn settled(t: &Tape, i: usize, over: &[interval::I]) -> bool {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let ins = &t.ssa[i];
    let (a, b) = (over[ins.a as usize], over[ins.b as usize]);
    let (sided, apart) = (|r: interval::I| r.lo >= 0.0 || r.hi < 0.0, a.lo > b.hi || b.lo > a.hi);
    match ins.op {
        Op::Un(UnOp::Abs) | Op::Select => sided(a),
        Op::Un(UnOp::Floor) => a.lo.floor() == a.hi.floor(),
        Op::Bin(BinOp::Min | BinOp::Max) => apart,
        Op::Bin(BinOp::Emax) => sided(a) && sided(b) && (apart || a.lo >= 0.0 && b.lo >= 0.0),
        _ => false,
    }
}

impl<'a> FaceMasks<'a> {
    pub(crate) fn new(region: &RegionSel, shape: &'a Tape, ctx: &Ctx, samples: &[V3], h: f64) -> Self {
        let RegionSel::Field(t) = region else { return Self::default() };
        let (mut parts, made) = smooth_parts(t);
        let sure = parts.len();
        parts.extend(made.iter().map(|m| m.0));
        if parts.is_empty() {
            return FaceMasks { shape: Some(shape), ..Self::default() };
        }
        let tie = 1e-9 * h;
        let cones: Vec<Tape> = parts.iter().map(|&k| t.cone(k)).collect();
        let cones = Tape::many(&cones.iter().collect::<Vec<_>>());
        // Per facet, the parts level there, each at its level in ties.
        type Levels = Vec<(u32, i64)>;
        let along: Vec<Levels> = samples
            .par_chunks(4 * 256)
            .flat_map_iter(|pts| {
                let mut read = Vec::new();
                eval::eval_points_many(&cones, ctx, pts, &mut read);
                let level = |i: usize, j: usize| {
                    let v: [f64; 4] = std::array::from_fn(|k| read[(4 * i + k) * parts.len() + j]);
                    let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| (lo.min(v), hi.max(v)));
                    (hi - lo <= tie && v.iter().all(|v| v.is_finite())).then(|| (j as u32, (0.5 * (lo + hi) / tie).round() as i64))
                };
                let of = |i: usize| -> Levels {
                    let mut on: Levels = (0..parts.len()).filter_map(|j| level(i, j)).collect();
                    if on.last().is_some_and(|l| l.0 as usize >= sure) {
                        // The facet, a hair within its corners: a seam it only ends on does not cross it.
                        let s = &pts[4 * i..4 * i + 4];
                        let corner = |k: usize, a: usize| s[3][a] + (2.0 - 1e-6) * (s[k][a] - s[3][a]);
                        let bounds = std::array::from_fn(|a| (1..3).fold(interval::I::point(corner(0, a)), |r, k| interval::hull(r, interval::I::point(corner(k, a)))));
                        let over = eval::eval_interval_every(t, ctx, bounds);
                        on.retain(|l| (l.0 as usize) < sure || made[l.0 as usize - sure].1.iter().all(|&c| settled(t, c, &over)));
                    }
                    on
                };
                (0..pts.len() / 4).map(of).collect::<Vec<Levels>>()
            })
            .collect();
        let mut kinds: Vec<&Levels> = along.iter().collect();
        kinds.par_sort_unstable();
        kinds.dedup();
        // A facet's corners lie within its own size of its samples.
        let domain: [interval::I; 3] = std::array::from_fn(|a| {
            let (lo, hi) = samples.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
            interval::I::new(lo - 2.0 * h, hi + 2.0 * h)
        });
        let constant = |c: f64| {
            let mut g = ink_core::graph::Graph::new();
            let c = g.constant(c);
            Tape::new(&g, c)
        };
        let mask = |levels: &&Levels| {
            if levels.is_empty() {
                return RegionSel::Field(t.clone());
            }
            let held: Vec<(usize, f64)> = levels.iter().map(|&(j, v)| (parts[j as usize], v as f64 * tie)).collect();
            let cut = t.with_consts(&held).cone(t.ssa.len() - 1);
            // A term settled over the whole part would clip the values a cut is placed by, or leaves nothing.
            let bounds = eval::eval_interval_every(&cut, ctx, domain);
            let over = |&(k, below, _): &(usize, bool, u8)| if below { (bounds[k].lo, bounds[k].hi) } else { (-bounds[k].hi, -bounds[k].lo) };
            let mut terms = cut.conjuncts();
            let outside = terms.iter().any(|c| over(c).0 > tie);
            terms.retain(|c| !(over(c).1 <= tie));
            RegionSel::Field(Arc::new(if outside {
                constant(1.0)
            } else if terms.is_empty() {
                constant(-1.0)
            } else {
                cut.cone_terms(&terms.iter().map(|&(k, below, _)| (k, below)).collect::<Vec<_>>())
            }))
        };
        let of = along.par_iter().map(|a| kinds.binary_search(&a).expect("a kind") as u32).collect();
        FaceMasks { shape: Some(shape), of, masks: kinds.par_iter().map(mask).collect() }
    }

    pub(crate) fn get(&self, facet: usize) -> Option<&RegionSel> {
        self.of.get(facet).map(|&m| &self.masks[m as usize])
    }
}

pub(crate) fn surface_facets(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Vec<Facet> {
    let m = crate::mesh::mesh(shape, ctx, lo, hi, 0.5 * h);
    m.tris.iter().filter_map(|t| Facet::new(t.map(|i| m.verts[i as usize]), None, 0.5 * h)).collect()
}

/// `surface_facets` on the part's own faces and rims, for what is integrated over them.
fn conforming_facets(shape: &Arc<Tape>, local: Option<&crate::octree::Local>, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Vec<Facet> {
    let mut m = crate::mesh::mesh(shape, ctx, lo, hi, 0.5 * h);
    let looks = conform::conform(&mut m.verts, &mut m.tris, shape, local, ctx, 0.5 * h);
    m.tris.iter().zip(looks).filter_map(|(t, n)| Facet::under(t.map(|i| m.verts[i as usize]), n, 0.5 * h)).collect()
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
                facets.extend(fan(&poly, |p| v3::add(mid, p)).filter_map(|c| Facet::new(c, Some(normal), 0.5 * s.h)));
            }
        }
    }
    (!facets.is_empty()).then_some(facets)
}

fn fan(poly: &[V3], point: impl Fn(V3) -> V3) -> impl Iterator<Item = [V3; 3]> {
    (2..poly.len()).map(move |k| [poly[0], poly[k - 1], poly[k]].map(&point))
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
            fan(&poly, |p| v3::add(mid, p)).filter_map(|c| f.part(c)).collect()
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct Facet {
    pub(crate) at: V3,
    /// The way the face it stands for looks, and how much of that face lies over it.
    pub(crate) normal: V3,
    pub(crate) area: f64,
    /// How far over it that face runs: at its corners, and halfway to the next. 0 for one flat, or not known smooth.
    pub(crate) rise: [f64; 6],
    pub(crate) corners: [V3; 3],
    pub(crate) step: f64,
}

impl Facet {
    fn new([a, b, c]: [V3; 3], normal: Option<V3>, step: f64) -> Option<Facet> {
        let n = v3::normal([a, b, c]);
        let len = v3::norm(n);
        let shadow = normal.map_or(len, |m| v3::dot(m, n).abs());
        (shadow > 0.0).then(|| Facet { at: centroid(&[a, b, c]), normal: normal.unwrap_or(n.map(|x| x / len)), area: 0.5 * shadow, rise: [0.0; 6], corners: [a, b, c], step })
    }

    /// Under a face that looks along `n` at its corners, 0 where no one face holds them.
    fn under(corners: [V3; 3], n: [V3; 3], step: f64) -> Option<Facet> {
        // One no wider than its corners' own rounding is two of a rim's edges drawn as one, and nothing lies over it.
        let size = corners.iter().flatten().fold(0.0f64, |s, x| s.max(x.abs()));
        let long = (0..3).map(|k| v3::norm(v3::sub(corners[k], corners[(k + 1) % 3]))).fold(0.0, f64::max);
        if v3::norm(v3::normal(corners)) <= 4.0 * f64::EPSILON * size * long {
            return None;
        }
        let look = v3::direction(v3::add(n[0], v3::add(n[1], n[2])));
        let mut f = Facet::new(corners, look, step)?;
        if let Some(m) = look.filter(|m| n.iter().all(|n| v3::dot(*n, *m) > RIM)) {
            f.rise = rise(corners, n, m);
            f.area = f.face().map_or(f.area, |face| face.area(&corners));
        }
        Some(f)
    }

    /// A piece of it, under the same face.
    pub(crate) fn part(&self, corners: [V3; 3]) -> Option<Facet> {
        let mut f = Facet::new(corners, Some(self.normal), self.step)?;
        if let Some(face) = self.face() {
            f.rise = six(&corners).map(|p| face.height(face.shares(p)).0);
            f.area = face.area(&corners);
        }
        Some(f)
    }

    /// The smooth face over it. None over a sliver so thin that rounding tells how the face runs across it.
    pub(crate) fn face(&self) -> Option<Face<'_>> {
        let r = &self.rise;
        if *r == [0.0; 6] {
            return None;
        }
        let (grows, lean) = spread(&self.corners, self.normal);
        let bends = std::array::from_fn(|k| 4.0 * r[3 + k] - 2.0 * (r[k] + r[(k + 1) % 3]));
        let bend = (0..3).map(|k| 2.0 * bends[k] * v3::dot(grows[k], grows[(k + 1) % 3])).sum();
        let face = Face { of: self, grows, bends, bend, lean };
        // A face looks within 45 degrees of its facet's way, and is no more than twice its shadow.
        let real = |w: [f64; 3]| {
            let slope = v3::add(face.height(w).1, face.lean);
            v3::dot(slope, slope) < 1.0 && face.more(w).abs() < 1.0
        };
        SIX.into_iter().all(real).then_some(face)
    }

    /// Itself, to read a region on: under the parabola through the points of the part `off` over it, one by each corner
    /// and one in the middle as `facet_samples` has them, where its own misses those. Across a seam, where a flat face
    /// starts to round, the slopes at the corners do not tell how far over it the face runs.
    pub(crate) fn through(&self, off: [f64; 4]) -> Facet {
        const W: [[f64; 3]; 4] = [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
        let (mut f, r) = (*self, self.rise);
        let bow = r.iter().fold(0.0f64, |m, h| m.max(h.abs()));
        let misses = |face: Face| (0..4).any(|k| (face.height(W[k]).0 - off[k]).abs() > bow / 16.0);
        if self.face().is_some_and(misses) {
            let over: [f64; 3] = std::array::from_fn(|k| off[k] - (0..3).map(|i| W[k][i] * r[i]).sum::<f64>());
            let all: f64 = over.iter().sum();
            (0..3).for_each(|k| f.rise[3 + k] = 0.5 * (r[k] + r[(k + 1) % 3]) + 4.0 / 3.0 * all - 3.0 * over[(k + 2) % 3]);
        }
        f
    }

    /// Its area at a point by each corner's share of that, were it all as there.
    fn area_at(&self) -> impl Fn([f64; 3]) -> f64 + '_ {
        let face = self.face();
        let mean = face.as_ref().map_or(0.0, |f| SIX[3..].iter().map(|w| f.more(*w)).sum::<f64>() / 3.0);
        move |w| face.as_ref().map_or(self.area, |f| self.area * (1.0 + f.more(w)) / (1.0 + mean))
    }

    pub(crate) fn clipped(&self, lo: V3, hi: V3) -> Vec<Facet> {
        let mut poly = self.corners.to_vec();
        for a in 0..3 {
            poly = clip_poly(&poly, a, lo[a], 1.0);
            poly = clip_poly(&poly, a, hi[a], -1.0);
        }
        fan(&poly, std::convert::identity).filter_map(|c| self.part(c)).collect()
    }

    /// Its area as lines along each axis see it.
    pub(crate) fn axial(&self) -> V3 {
        self.normal.map(|n| self.area * n.abs())
    }

    pub(crate) fn reach(&self) -> [interval::I; 3] {
        std::array::from_fn(|a| {
            let xs = self.corners.map(|p| p[a]);
            interval::I::new(xs.into_iter().fold(f64::INFINITY, f64::min) - self.step, xs.into_iter().fold(f64::NEG_INFINITY, f64::max) + self.step)
        })
    }
}

/// The smooth face over a facet whose corners lie on it: a parabola over the plane across the way it looks. Each point
/// is taken to the face along the way that looks there, by which facets side by side share the face between them with no
/// gap and no overlap. What is left goes with the fourth power of the turn.
pub(crate) struct Face<'a> {
    of: &'a Facet,
    /// The way each corner's share of a point grows.
    grows: [V3; 3],
    /// How the height bends from each corner to the next, and in all.
    bends: [f64; 3],
    bend: f64,
    /// The facet's own slope over that plane.
    lean: V3,
}

impl Face<'_> {
    /// Each corner's share of a point on the facet.
    fn shares(&self, p: V3) -> [f64; 3] {
        std::array::from_fn(|k| v3::dot(v3::sub(p, self.of.corners[(k + 1) % 3]), self.grows[k]).clamp(0.0, 1.0))
    }

    /// How far over the facet the face runs, and how that climbs.
    fn height(&self, w: [f64; 3]) -> (f64, V3) {
        (0..3).fold((0.0, [0.0; 3]), |(h, climb), k| {
            let (j, i, r) = ((k + 1) % 3, (k + 2) % 3, self.of.rise[k]);
            (h + w[k] * (r + self.bends[k] * w[j]), v3::add(climb, v3::scale(self.grows[k], r + self.bends[k] * w[j] + self.bends[i] * w[i])))
        })
    }

    /// How much more than its shadow on that plane lies there, by the shadow: no more than squares, so that a facet's
    /// parts add up to it.
    fn more(&self, w: [f64; 3]) -> f64 {
        let (h, climb) = self.height(w);
        0.5 * (v3::dot(self.lean, self.lean) - v3::dot(climb, climb)) - h * self.bend
    }

    /// How much of the face lies over a piece of the facet.
    pub(crate) fn area(&self, c: &[V3; 3]) -> f64 {
        let more: f64 = six(c)[3..].iter().map(|&p| self.more(self.shares(p))).sum();
        0.5 * v3::dot(v3::normal(*c), self.of.normal).abs() * (1.0 + more / 3.0)
    }

    /// The point of the face over one of the facet.
    pub(crate) fn over(&self, p: V3) -> V3 {
        let (h, climb) = self.height(self.shares(p));
        let slope = v3::add(climb, self.lean);
        v3::add(p, v3::scale(v3::sub(self.of.normal, slope), h / (1.0 + v3::dot(slope, slope))))
    }

    /// The way the face looks over a point of the facet.
    pub(crate) fn look(&self, p: V3) -> V3 {
        let slope = v3::add(self.height(self.shares(p)).1, self.lean);
        v3::scale(v3::sub(self.of.normal, slope), 1.0 / (1.0 + v3::dot(slope, slope)).sqrt())
    }

    /// The most the face over a piece of the facet runs from the flat between what lies over its corners. A parabola's
    /// most is at most 4/3 of its most over an edge's middle, and going along the slope adds next to nothing.
    pub(crate) fn bow(&self, c: &[V3; 3]) -> f64 {
        let w = c.map(|p| self.shares(p));
        let edge = |k: usize| {
            let d: [f64; 3] = std::array::from_fn(|i| w[(k + 1) % 3][i] - w[k][i]);
            0.25 * (0..3).map(|i| self.bends[i] * d[i] * d[(i + 1) % 3]).sum::<f64>().abs()
        };
        2.0 * (0..3).map(edge).fold(0.0, f64::max)
    }
}

/// The way each corner's share of a point grows over the plane across `m`, and how the triangle slopes over that.
fn spread(x: &[V3; 3], m: V3) -> ([V3; 3], V3) {
    let flat = v3::normal(*x);
    let twice = v3::dot(flat, m);
    (std::array::from_fn(|k| v3::scale(v3::cross(m, v3::sub(x[(k + 2) % 3], x[(k + 1) % 3])), 1.0 / twice)), v3::sub(m, v3::scale(flat, 1.0 / twice)))
}

/// How far a smooth face that looks along `n` at a facet's corners runs over it along `m`: at the corners, and halfway
/// to the next. By the parabola through the corners that turns as the slopes `g` there do. Along a way in which the
/// face is straight, as a bore along its axis, it is as straight, and there may miss the corners by the fourth power of
/// the turn: so a level across the bore cuts the facet and its face as one.
fn rise(x: [V3; 3], n: [V3; 3], m: V3) -> [f64; 6] {
    let (grows, _) = spread(&x, m);
    // Between the tangent and the sine of the turn, by which the parabola is as high as a circle.
    let g = n.map(|n| v3::scale(v3::sub(v3::scale(m, v3::dot(n, m)), n), 0.5 + 0.5 / v3::dot(n, m)));
    let of = |v: &[V3; 3], w: [f64; 3]| (0..3).fold([0.0; 3], |s, k| v3::add(s, v3::scale(v[k], w[k])));
    let turn = |a: V3| of(&grows, g.map(|g| v3::dot(g, a)));
    let pairs = |f: &dyn Fn(usize, usize) -> f64| (0..9).map(|i| f(i / 3, i % 3)).sum::<f64>();
    let trace: f64 = (0..3).map(|k| v3::dot(grows[k], g[k])).sum();
    let square = pairs(&|j, k| v3::dot(grows[j], grows[k]) * v3::dot(g[j], g[k]));
    let det = 0.5 * (trace * trace - pairs(&|j, k| v3::dot(grows[j], g[k]) * v3::dot(g[j], grows[k])));
    let straight = det.abs() <= 1e-9 * square;
    let bend = |a: V3| {
        let t = turn(a);
        if straight { trace / square * v3::dot(t, t) } else { v3::dot(a, t) }
    };
    let (mid, mean) = (centroid(&x), of(&g, [1.0 / 3.0; 3]));
    let from = six(&x).map(|p| v3::sub(p, mid));
    let r = from.map(|d| {
        let up = v3::dot(d, m);
        v3::dot(mean, d) + 0.5 * bend(v3::sub(d, v3::scale(m, up))) - up
    });
    // What is left at the corners, and of it only what goes the way the face turns.
    let mut miss = of(&grows, [r[0], r[1], r[2]]);
    if straight {
        let t = turn(miss);
        miss = v3::scale(of(&g, grows.map(|w| v3::dot(w, t))), 1.0 / square);
    }
    let r: [f64; 6] = std::array::from_fn(|k| r[k] - (r[0] + r[1] + r[2]) / 3.0 - v3::dot(miss, from[k]));
    // One no higher than its corners' own rounding is flat.
    let size = x.iter().flatten().fold(0.0f64, |s, x| s.max(x.abs()));
    if r.iter().all(|h| h.is_finite()) && r.iter().any(|h| h.abs() > 4.0 * f64::EPSILON * size) { r } else { [0.0; 6] }
}

/// A triangle's corners, and halfway from each to the next, by each corner's share.
const SIX: [[f64; 3]; 6] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.5, 0.5, 0.0], [0.0, 0.5, 0.5], [0.5, 0.0, 0.5]];

fn six(c: &[V3; 3]) -> [V3; 6] {
    let mid = |k: usize| v3::scale(v3::add(c[k], c[(k + 1) % 3]), 0.5);
    [c[0], c[1], c[2], mid(0), mid(1), mid(2)]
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

/// Where a point of a facet lies on the face over it, the facet itself `carried` to the part.
pub(crate) fn over_face(face: Option<&Face>, carried: impl Fn(V3) -> V3) -> impl Fn(V3) -> V3 {
    move |x| face.map_or_else(|| carried(x), |f| v3::add(carried(x), v3::sub(f.over(x), x)))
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
