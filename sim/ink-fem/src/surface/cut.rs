use super::measure::quarter;
use super::{Facet, conforming_facets, fan, over_face, surface_facets};
use crate::cells::Placed;
use crate::eval::{Ctx, eval_interval};
use crate::octree::{Cell, Grid};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, tape};
use rayon::prelude::*;
use std::sync::Arc;

pub(crate) const ON_SURFACE: f64 = 1.0 / 3.0;

/// Dunavant's degree-4 triangle rule: exact for a trilinear shape function times an affine pressure.
pub(crate) fn six_points(f: &Facet) -> impl Iterator<Item = (V3, f64)> + '_ {
    let area = f.area_at();
    [(0.108103018168070, 0.223381589678011), (0.816847572980459, 0.109951743655322)].into_iter().flat_map(move |(corner, weight)| {
        [0, 1, 2].map(|j| {
            let mut w = [0.5 * (1.0 - corner); 3];
            w[j] = corner;
            (std::array::from_fn(|a| corner * f.corners[j][a] + 0.5 * (1.0 - corner) * (f.corners[(j + 1) % 3][a] + f.corners[(j + 2) % 3][a])), weight * area(w))
        })
    })
}

/// Cuts at exact shared plane coordinates, so a flat face on a cell plane is never lost to 1-ULP rounding.
pub(crate) fn facet_in_cells(f: &Facet, origin: V3, h: f64, leaf: &dyn Fn(V3) -> Option<f64>) -> Vec<Facet> {
    let mut out = Vec::with_capacity(1);
    let mut todo = Vec::new();
    let mut current = Some((*f, h));
    while let Some((piece, size)) = current.take().or_else(|| todo.pop()) {
        let mut mins = [0.0; 3];
        let mut maxs = [0.0; 3];
        let mut has_cut = false;
        for a in 0..3 {
            let min_a = piece.corners[0][a].min(piece.corners[1][a]).min(piece.corners[2][a]);
            let max_a = piece.corners[0][a].max(piece.corners[1][a]).max(piece.corners[2][a]);
            mins[a] = min_a;
            maxs[a] = max_a;
            let i0 = ((min_a - origin[a]) / size).floor() as i64;
            let i1 = ((max_a - origin[a]) / size).floor() as i64;
            for k in (i0 - 1)..=(i1 + 1) {
                let c = origin[a] + k as f64 * size;
                if c > min_a && c < max_a {
                    has_cut = true;
                    break;
                }
            }
        }
        if !has_cut {
            match leaf(piece.at) {
                Some(side) if side < 0.75 * size => current = Some((piece, side)),
                _ => out.push(piece),
            }
            continue;
        }
        let spans: [Vec<f64>; 3] = std::array::from_fn(|a| {
            let (min_a, max_a) = (mins[a], maxs[a]);
            let i0 = ((min_a - origin[a]) / size).floor() as i64;
            let i1 = ((max_a - origin[a]) / size).floor() as i64;
            let mut cuts = vec![min_a - size];
            for k in (i0 - 1)..=(i1 + 1) {
                let c = origin[a] + k as f64 * size;
                if c > min_a && c < max_a {
                    cuts.push(c);
                }
            }
            cuts.push(max_a + size);
            cuts
        });
        for x in spans[0].windows(2) {
            for y in spans[1].windows(2) {
                for z in spans[2].windows(2) {
                    for part in piece.clipped([x[0], y[0], z[0]], [x[1], y[1], z[1]]) {
                        match leaf(part.at) {
                            Some(side) if side < 0.75 * size => todo.push((part, side)),
                            _ => out.push(part),
                        }
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn facet_cut(f: &Facet, field: &dyn Fn(V3) -> f64, range: Option<&dyn Fn([V3; 3]) -> interval::I>, depth: u8, within: &mut Vec<Facet>, without: &mut Vec<Facet>) {
    if let Some(range) = range {
        let iv = range(f.corners);
        if iv.lo <= iv.hi {
            if iv.hi <= 0.0 {
                within.push(*f);
                return;
            }
            if iv.lo > 0.0 {
                without.push(*f);
                return;
            }
        }
    }
    let v = f.corners.map(field);
    let vc = field(f.at);
    let parts = quarter(f.corners);
    let vm = parts[3].map(field);
    let finite = v.iter().chain(vm.iter()).chain(std::iter::once(&vc)).all(|x| x.is_finite());
    let max_abs = v.iter().chain(vm.iter()).chain(std::iter::once(&vc)).fold(0.0f64, |m, x| m.max(x.abs()));
    let affine = if !finite {
        false
    } else if max_abs == 0.0 {
        true
    } else {
        let nv = v.map(|x| x / max_abs);
        let nvc = vc / max_abs;
        let nvm = vm.map(|x| x / max_abs);
        (nvc - (nv[0] + nv[1] + nv[2]) / 3.0).abs() <= 1e-9 && (0..3).all(|k| (nvm[k] - 0.5 * (nv[k] + nv[(k + 1) % 3])).abs() <= 1e-9)
    };
    let same_sign = (v[0] <= 0.0) == (v[1] <= 0.0) && (v[1] <= 0.0) == (v[2] <= 0.0);
    if (!affine || (same_sign && range.is_some())) && depth > 0 {
        for corners in parts {
            if let Some(part) = f.part(corners) {
                facet_cut(&part, field, range, depth - 1, within, without);
            }
        }
        return;
    }
    let zero = |a: V3, b: V3, va: f64, vb: f64| -> V3 {
        let along = |s: f64| -> V3 { std::array::from_fn(|i| a[i] + s * (b[i] - a[i])) };
        if affine {
            let scale = va.abs().max(vb.abs());
            if scale > 0.0 && scale.is_finite() {
                let (na, nb) = (va / scale, vb / scale);
                return along((na / (na - nb)).clamp(0.0, 1.0));
            }
        }
        let (mut lo, mut hi) = if va <= 0.0 { (0.0, 1.0) } else { (1.0, 0.0) };
        for _ in 0..50 {
            let mid = 0.5 * (lo + hi);
            if field(along(mid)) <= 0.0 { lo = mid } else { hi = mid }
        }
        along(0.5 * (lo + hi))
    };
    let crossings: [Option<V3>; 3] = std::array::from_fn(|k| ((v[k] <= 0.0) != (v[(k + 1) % 3] <= 0.0)).then(|| zero(f.corners[k], f.corners[(k + 1) % 3], v[k], v[(k + 1) % 3])));
    for (keep, out) in [(true, within), (false, without)] {
        let mut poly: Vec<V3> = Vec::new();
        for k in 0..3 {
            if (v[k] <= 0.0) == keep {
                poly.push(f.corners[k]);
            }
            poly.extend(crossings[k]);
        }
        out.extend(fan(&poly, std::convert::identity).filter_map(|c| f.part(c)));
    }
}

pub(crate) fn facet_cut_tape(f: &Facet, rt: &Tape, ctx: &Ctx, carried: &dyn Fn(V3) -> V3, depth: u8, within: &mut Vec<Facet>, without: &mut Vec<Facet>) {
    // Read on the face over the facet.
    let face = f.face();
    let over = over_face(face.as_ref(), carried);
    let on = |x: V3| eval::eval_point(rt, ctx, over(x));
    let range = |corners: [V3; 3]| {
        let (cs, bow) = (corners.map(&over), face.as_ref().map_or(0.0, |f| f.bow(&corners)));
        let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(cs[0][a].min(cs[1][a]).min(cs[2][a]) - bow, cs[0][a].max(cs[1][a]).max(cs[2][a]) + bow));
        eval_interval(rt, ctx, b, None)
    };
    facet_cut(f, &on, Some(&range), depth, within, without);
}

pub(crate) const CUT_DEPTH: u8 = 3;

pub(crate) fn integrate_pressure(pt: &Tape, ctx: &Ctx, facet: &Facet, tolerance: f64, subdivide: bool, samples: &mut Vec<(V3, f64, f64)>) -> bool {
    // Error bound: each derivative's range times the span. Half the allowance scales with area, half is
    // shared among MAX_VISITS leaves so a vanishing sliver at a kink need not resolve its derivative.
    const MAX_VISITS: usize = 256;
    let mut todo = vec![facet.corners.to_vec()];
    let mut choices = vec![tape::BOTH; pt.len()];
    let mut visits = 0;
    while let Some(poly) = todo.pop() {
        visits += 1;
        if visits > MAX_VISITS {
            return false;
        }
        let triangles: Vec<_> = fan(&poly, std::convert::identity).filter_map(|c| facet.part(c)).collect();
        let area: f64 = triangles.iter().map(|p| p.area).sum();
        if area == 0.0 {
            continue;
        }
        let allowed = 0.5 * tolerance * (1.0 + facet.area / (area * MAX_VISITS as f64));
        let bounds = std::array::from_fn(|a| {
            let x = poly.iter().map(|p| p[a]);
            interval::I::new(x.clone().fold(f64::INFINITY, f64::min), x.fold(f64::NEG_INFINITY, f64::max))
        });
        let p = eval_interval(pt, ctx, bounds, Some(&mut choices));
        let mut error = p.hi - p.lo;
        let mut blur = bounds.map(|r| r.hi - r.lo);
        if error > allowed && pt.continuous(pt.len() - 1, &choices) {
            let d = eval::eval_interval_grad(pt, ctx, bounds).d;
            blur = std::array::from_fn(|a| if blur[a] == 0.0 { 0.0 } else { blur[a] * (d[a].hi - d[a].lo) });
            error = error.min(2.0 * blur.iter().sum::<f64>());
        }
        if error <= allowed {
            samples.extend(triangles.iter().flat_map(six_points).map(|(point, area)| (point, eval::eval_point(pt, ctx, point), area)));
        } else {
            if !subdivide {
                return false;
            }
            let a = (0..3).max_by(|&a, &b| blur[a].total_cmp(&blur[b])).unwrap();
            let mid = (bounds[a].lo + bounds[a].hi) * 0.5;
            if !(mid > bounds[a].lo && mid < bounds[a].hi) {
                return false;
            }
            for side in [-1.0, 1.0] {
                let part = clip_poly(&poly, a, mid, side);
                if part.len() >= 3 {
                    todo.push(part);
                }
            }
        }
    }
    true
}

/// Sutherland-Hodgman.
pub(super) fn clip_poly(poly: &[V3], axis: usize, at: f64, way: f64) -> Vec<V3> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    for (k, p) in poly.iter().enumerate() {
        let q = poly[(k + 1) % poly.len()];
        let (dp, dq) = (way * (p[axis] - at), way * (q[axis] - at));
        if dp >= 0.0 {
            out.push(*p);
        }
        if (dp >= 0.0) != (dq >= 0.0) {
            let t = dp / (dp - dq);
            out.push(std::array::from_fn(|a| p[a] + t * (q[a] - p[a])));
        }
    }
    out
}

pub(crate) fn split_cells<T: Placed>(cells: &[T], dims: [i64; 3]) -> Vec<([i64; 3], u8)> {
    let mut split: Vec<([i64; 3], u8)> = cells
        .chunk_by(|a, b| a.idx() == b.idx())
        .filter_map(|group| {
            let level = group.iter().map(Placed::level).max()?;
            (level > 0).then(|| (group[0].idx(), level))
        })
        .flat_map(|(i, l)| (0..27).map(move |d| ([i[0] + d % 3 - 1, i[1] + d / 3 % 3 - 1, i[2] + d / 9 - 1], l)))
        .filter(|c| (0..3).all(|a| (0..dims[a]).contains(&c.0[a])))
        .collect();
    finest(&mut split);
    split.shrink_to_fit();
    split
}

pub(super) fn finest(v: &mut Vec<([i64; 3], u8)>) {
    v.sort_unstable();
    v.reverse();
    v.dedup_by_key(|c| c.0);
    v.reverse();
}

pub(crate) fn part_surface(shape: &Arc<Tape>, local: Option<&crate::octree::Local>, ctx: &Ctx, grid: &Grid, lo: V3, hi: V3, split: &[([i64; 3], u8)]) -> Vec<Facet> {
    part_surface_filtered(shape, local, ctx, grid, lo, hi, split, None)
}

/// Like `part_surface`, optionally restricting meshing to spatial blocks where at least one tape
/// in `regions` may reach `<= 1e-9 * h` (exact interval filter: skips meshing the rest of the part).
pub(crate) fn part_surface_filtered(
    shape: &Arc<Tape>,
    local: Option<&crate::octree::Local>,
    ctx: &Ctx,
    grid: &Grid,
    lo: V3,
    hi: V3,
    split: &[([i64; 3], u8)],
    regions: Option<&[&Tape]>,
) -> Vec<Facet> {
    let mut out = Vec::new();
    visit_part_surface(shape, local, ctx, grid, lo, hi, split, regions, &mut |batch| out.extend_from_slice(batch));
    out
}

/// `part_surface` on the part's own faces and rims, for what is integrated over them.
pub(crate) fn conforming_surface(shape: &Arc<Tape>, local: &crate::octree::Local, ctx: &Ctx, grid: &Grid, lo: V3, hi: V3, split: &[([i64; 3], u8)]) -> Vec<Facet> {
    let mut out = Vec::new();
    visit_surface(&conforming_facets, shape, Some(local), ctx, grid, lo, hi, split, None, &mut |batch| out.extend_from_slice(batch));
    out
}

/// Base facets then refined blocks in grid order. A stress read needs only one batch at a time.
pub(crate) fn visit_part_surface(
    shape: &Arc<Tape>,
    local: Option<&crate::octree::Local>,
    ctx: &Ctx,
    grid: &Grid,
    lo: V3,
    hi: V3,
    split: &[([i64; 3], u8)],
    regions: Option<&[&Tape]>,
    visit: &mut dyn FnMut(&[Facet]),
) {
    visit_surface(&|shape, _, ctx, lo, hi, h| surface_facets(shape, ctx, lo, hi, h), shape, local, ctx, grid, lo, hi, split, regions, visit);
}

type Draw<'a> = dyn Fn(&Arc<Tape>, Option<&crate::octree::Local>, &Ctx, V3, V3, f64) -> Vec<Facet> + Sync + 'a;

fn visit_surface(
    draw: &Draw,
    shape: &Arc<Tape>,
    local: Option<&crate::octree::Local>,
    ctx: &Ctx,
    grid: &Grid,
    lo: V3,
    hi: V3,
    split: &[([i64; 3], u8)],
    regions: Option<&[&Tape]>,
    visit: &mut dyn FnMut(&[Facet]),
) {
    let h = grid.h;
    let index = |p: V3| -> [i64; 3] { std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64) };
    // A facet belongs to the cell holding the material just under its centroid, so one on a cell face is one cell's.
    let owner = |f: &Facet| index(std::array::from_fn(|a| f.at[a] - 1e-6 * h * f.normal[a]));
    let is_split = |i: [i64; 3]| split.binary_search_by(|c| c.0.cmp(&i)).is_ok();
    let region_touches = |blo: V3, bhi: V3, pad: f64| -> bool {
        let Some(regs) = regions else { return true };
        let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a] - pad, bhi[a] + pad));
        regs.iter().any(|t| !(eval_interval(t, ctx, b, None).lo > 1e-9 * h))
    };
    let pieces = |f: &Facet, keep: &dyn Fn([i64; 3]) -> bool| -> Vec<Facet> {
        let a = index(std::array::from_fn(|k| f.corners[0][k].min(f.corners[1][k]).min(f.corners[2][k]) - 1e-6 * h));
        let b = index(std::array::from_fn(|k| f.corners[0][k].max(f.corners[1][k]).max(f.corners[2][k]) + 1e-6 * h));
        if a == b {
            return if keep(a) { vec![*f] } else { Vec::new() };
        }
        let mut all_keep = true;
        let mut any_keep = false;
        for x in a[0]..=b[0] {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    if keep([x, y, z]) {
                        any_keep = true;
                    } else {
                        all_keep = false;
                    }
                }
            }
        }
        if all_keep {
            return vec![*f];
        }
        if !any_keep {
            return Vec::new();
        }
        let mut out = Vec::new();
        for x in a[0]..=b[0] {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    let i = [x, y, z];
                    if keep(i) {
                        // A hair over, for a face on the cell's own side: a rounding past it, it was no cell's.
                        let (lo, hi) = grid.cell_bounds(Cell { i, size: 1 });
                        out.extend(f.clipped(lo.map(|x| x - 1e-9 * h), hi.map(|x| x + 1e-9 * h)).into_iter().filter(|p| owner(p) == i));
                    }
                }
            }
        }
        out
    };
    let base = draw(shape, local, ctx, lo, hi, h);
    for chunk in base.chunks(65536) {
        let batch: Vec<Facet> = chunk.par_iter().flat_map_iter(|f| pieces(f, &|i| !is_split(i))).collect();
        visit(&batch);
    }
    drop(base);
    let mut blocks: Vec<([i64; 3], [i64; 3], u8)> = split.iter().map(|&(i, l)| (i.map(|x| x.div_euclid(SPLIT_BLOCK)), i, l)).collect();
    blocks.sort_unstable();
    let blocks: Vec<&[([i64; 3], [i64; 3], u8)]> = blocks.chunk_by(|a, b| a.0 == b.0).collect();
    let refine = |cells: &&[([i64; 3], [i64; 3], u8)]| {
        let level = cells.iter().map(|c| c.2).max().unwrap_or(0);
        let step = h / f64::from(1u32 << level);
        let lo: V3 = std::array::from_fn(|a| cells.iter().map(|c| grid.pos(c.1)[a]).fold(f64::INFINITY, f64::min) - step);
        let hi: V3 = std::array::from_fn(|a| cells.iter().map(|c| grid.pos(c.1)[a] + h).fold(f64::NEG_INFINITY, f64::max) + step);
        if !region_touches(lo, hi, 2.0 * step) {
            return Vec::new();
        }
        let ours = |i: [i64; 3]| cells.binary_search_by(|c| c.1.cmp(&i)).is_ok();
        let block_shape = if let Some(loc) = local {
            let h_mesh = 0.5 * step;
            let (mgrid, mroot) = crate::octree::root_for(lo.map(|v| v - h_mesh), hi.map(|v| v + h_mesh), h_mesh, 8);
            let bx = mgrid.cell_box(mroot).map(|r| interval::I::new(r.lo - h_mesh, r.hi + h_mesh));
            let t = loc.tape_over(&bx);
            if t.len() > 32 {
                let mut ch = vec![tape::BOTH; t.len()];
                eval_interval(&t, ctx, bx, Some(&mut ch));
                t.narrowed(&ch)
            } else {
                t
            }
        } else {
            shape.clone()
        };
        draw(&block_shape, None, ctx, lo, hi, step).iter().flat_map(|f| pieces(f, &ours)).collect::<Vec<Facet>>()
    };
    for chunk in blocks.chunks(128) {
        let batch: Vec<Facet> = chunk.par_iter().flat_map_iter(refine).collect();
        visit(&batch);
    }
}

pub(crate) const SPLIT_BLOCK: i64 = 4;
