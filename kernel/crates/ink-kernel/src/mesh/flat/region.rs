//! Flat blocks joined into regions drawn whole: each region's rim, its boundary loops triangulated as one disc,
//! and certified to stay within tolerance of the surface.

use super::slab::spread;
use super::triangulate::{bridge, ear_clip, orient_sign, relax, simple};
use super::{Flat, rim};
use crate::mesh::analysis::find;
use crate::mesh::report::Ran;
use crate::octree::Cell;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::interval::I;
use ink_core::tape::{Pass, Tape};
use ink_core::v3::{cross, norm};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;

pub(in crate::mesh) struct Blocks {
    pub(in crate::mesh) at: HashMap<([i64; 3], i64), Vec<u32>>,
    sizes: Vec<i64>,
    pub(in crate::mesh) region: Vec<Option<u32>>,
}

impl Blocks {
    pub(in crate::mesh) fn new(flats: &[Flat]) -> Blocks {
        let mut at: HashMap<([i64; 3], i64), Vec<u32>> = HashMap::new();
        for (k, f) in flats.iter().enumerate() {
            at.entry((f.cell.i, f.cell.size)).or_default().push(k as u32);
        }
        let mut sizes: Vec<i64> = flats.iter().map(|f| f.cell.size).collect();
        sizes.sort_unstable();
        sizes.dedup();
        Blocks { at, sizes, region: vec![None; flats.len()] }
    }

    pub(in crate::mesh) fn block(&self, c: [i64; 3]) -> &[u32] {
        self.sizes.iter().find_map(|&s| self.at.get(&(c.map(|x| x.div_euclid(s) * s), s))).map_or(&[], Vec::as_slice)
    }

    pub(in crate::mesh) fn of(&self, flats: &[Flat], c: [i64; 3]) -> Option<u32> {
        self.block(c).iter().copied().find(|&k| {
            let f = &flats[k as usize];
            (f.lo..f.hi).contains(&c[f.axis])
        })
    }

    pub(in crate::mesh) fn region(&self, flats: &[Flat], c: [i64; 3]) -> Option<u32> {
        self.of(flats, c).and_then(|k| self.region[k as usize])
    }
}

/// A region's slopes, whether it is bent, and the line it is straight along where that runs across the axes.
pub(in crate::mesh) type Kind = ([I; 2], bool, Option<V3>);

/// Flat blocks joined while one plane holds them all, bent ones bent the same way (straight along one axis, or
/// along lines about parallel); each region's kind.
pub(in crate::mesh) fn regions(flats: &[Flat], blocks: &mut Blocks, h: f64, within: f64) -> Vec<Kind> {
    let n = flats.len();
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    let straight = |f: &Flat| f.slopes[0].hi - f.slopes[0].lo > f.slopes[1].hi - f.slopes[1].lo;
    // Each triangle is bounded along the region's own line (`bent_stray`), so one a little off only reads wider.
    let alike = |f: &Flat, g: &Flat| match (f.line, g.line) {
        (None, None) => straight(f) == straight(g),
        (Some(x), Some(y)) => norm(cross(x, y)) <= 1e-3 * norm(x) * norm(y),
        _ => false,
    };
    for (k, f) in flats.iter().enumerate().filter(|f| !f.1.plain) {
        // Across its sides, and along its axis (side 4, 5): two slabs over one line whose spans meet cross it at one
        // point (each crosses it once, turning the same way), so they hold one sheet.
        for side in 0..6 {
            let axis = (f.axis + 1 + side / 2) % 3;
            let mut c = f.cell.i;
            c[axis] += if side % 2 == 0 { -1 } else { f.cell.size };
            for &j in blocks.block(c) {
                let g = &flats[j as usize];
                if !g.plain
                    && g.bent == f.bent
                    && (!f.bent || alike(f, g))
                    && g.axis == f.axis
                    && g.way == f.way
                    && (g.lo < f.hi && f.lo < g.hi || g.span.0 < f.span.1 && f.span.0 < g.span.1)
                {
                    pairs.push(((k as u32).min(j), (k as u32).max(j)));
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let uv = |f: &Flat| ((f.axis + 1) % 3, (f.axis + 2) % 3);
    let mut slopes: Vec<[I; 2]> = flats.iter().map(|f| f.slopes).collect();
    let mut span: Vec<[i64; 4]> = flats
        .iter()
        .map(|f| {
            let (u, v) = uv(f);
            [f.cell.i[u], f.cell.i[v], f.cell.i[u] + f.cell.size, f.cell.i[v] + f.cell.size]
        })
        .collect();
    for (a, b) in pairs {
        let (ra, rb) = (find(&mut parent, a) as usize, find(&mut parent, b) as usize);
        if ra == rb {
            continue;
        }
        let s: [I; 2] = std::array::from_fn(|k| I::new(slopes[ra][k].lo.min(slopes[rb][k].lo), slopes[ra][k].hi.max(slopes[rb][k].hi)));
        let (x, y) = (span[ra], span[rb]);
        let box_: [i64; 4] = [x[0].min(y[0]), x[1].min(y[1]), x[2].max(y[2]), x[3].max(y[3])];
        let diagonal = ((box_[2] - box_[0] + 1) as f64 * h).hypot((box_[3] - box_[1] + 1) as f64 * h);
        if flats[a as usize].bent || spread(s) * diagonal <= 0.5 * within {
            let (keep, gone) = (ra.min(rb), ra.max(rb));
            parent[gone] = keep as u32;
            (slopes[keep], span[keep]) = (s, box_);
        }
    }
    let mut index: HashMap<u32, u32> = HashMap::new();
    let mut out = Vec::new();
    for k in (0..n as u32).filter(|&k| !flats[k as usize].plain) {
        let r = find(&mut parent, k);
        let next = index.len() as u32;
        let i = *index.entry(r).or_insert_with(|| {
            out.push((slopes[r as usize], flats[r as usize].bent, flats[r as usize].line));
            next
        });
        blocks.region[k as usize] = Some(i);
    }
    out
}

pub(in crate::mesh) fn rim_cell(flats: &[Flat], blocks: &Blocks, q: Cell, a: usize, open: [bool; 2], c: [i64; 3]) -> bool {
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    if !rim(Cell { i: c, size: 1 }, q, a, open) {
        return false;
    }
    let Some(r) = blocks.region(flats, c) else { return false };
    let held = |n: [i64; 3]| (0..3).all(|k| q.i[k] <= n[k] && n[k] < q.i[k] + q.size);
    // Past an axial face only where the sheet may cross it, but always check adjacent axial layers
    // that stay within this block's own axial bounds (so a transverse neighbor of different block size
    // cannot drop a crossing quad at a mixed-size block corner).
    let in_axial = |z: i64| q.i[a] <= z && z < q.i[a] + q.size;
    let steps = [(open[0] || in_axial(c[a] - 1)).then_some(-1), Some(0), (open[1] || in_axial(c[a] + 1)).then_some(1)];
    steps.into_iter().flatten().any(|d| {
        (0..9).any(|k| {
            let mut n = c;
            n[u] += k % 3 - 1;
            n[v] += k / 3 - 1;
            n[a] += d;
            (k != 4 || d != 0) && !held(n) && blocks.region(flats, n) != Some(r)
        })
    })
}

pub(in crate::mesh) fn disc(
    flats: &[Flat],
    blocks: &Blocks,
    (slopes, bent, line): Kind,
    whole: &Tape,
    ctx: &Ctx,
    verts: &[V3],
    cell: &[[i64; 3]],
    kept: &[[u32; 2]],
    h: f64,
    within: f64,
    ran: &Ran,
) -> Option<(Vec<[u32; 3]>, f64)> {
    let have: std::collections::HashSet<[u32; 2]> = kept.iter().copied().collect();
    let mut next: HashMap<u32, u32> = HashMap::new();
    for &[a, b] in kept {
        if !have.contains(&[b, a]) && next.insert(b, a).is_some() {
            return None;
        }
    }
    let first = &flats[blocks.of(flats, cell[*next.keys().next()? as usize])? as usize];
    let (axis, way) = (first.axis, first.way);
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for s in starts {
        if seen.contains(&s) {
            continue;
        }
        let mut ring = vec![s];
        seen.insert(s);
        let mut x = *next.get(&s)?;
        while x != s {
            if !seen.insert(x) {
                return None;
            }
            ring.push(x);
            x = *next.get(&x)?;
        }
        if ring.len() < 3 {
            return None;
        }
        loops.push(ring);
    }
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let ids: Vec<u32> = loops.iter().flatten().copied().collect();
    let place: HashMap<u32, usize> = ids.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let p: Vec<[f64; 2]> = ids.iter().map(|&i| [verts[i as usize][u], verts[i as usize][v]]).collect();
    let rings: Vec<Vec<usize>> = loops.iter().map(|l| l.iter().map(|i| place[i]).collect()).collect();
    if !simple(&p, &rings) {
        return None;
    }
    let fixed: std::collections::HashSet<(usize, usize)> = match bent {
        true => rings.iter().flat_map(|r| (0..r.len()).map(|k| (r[k].min(r[(k + 1) % r.len()]), r[k].max(r[(k + 1) % r.len()])))).collect(),
        false => Default::default(),
    };
    let area = |r: &[usize]| {
        (0..r.len())
            .map(|k| {
                let (a, b) = (p[r[k]], p[r[(k + 1) % r.len()]]);
                a[0] * b[1] - a[1] * b[0]
            })
            .sum::<f64>()
            * way
    };
    let (outer, holes): (Vec<Vec<usize>>, Vec<Vec<usize>>) = rings.into_iter().partition(|r| area(r) > 0.0);
    let [outer] = <[Vec<usize>; 1]>::try_from(outer).ok()?;
    let joined = bridge(&p, outer, holes)?;
    let tris = ear_clip(&p, &joined, way)?;
    let (tris, stray) = if bent {
        let w = slopes.map(|s| s.hi - s.lo);
        // Stretched along the straight way: across the axis or, turned, square to the line's foot (s0 s1 its unit
        // vector) and along it, a rotation keeping the rings' turn.
        let q: Vec<[f64; 2]> = match line {
            None => {
                let scale = if w[0] >= w[1] { [1.0, (w[1] / w[0]).clamp(1e-3, 1.0)] } else { [(w[0] / w[1]).clamp(1e-3, 1.0), 1.0] };
                p.iter().map(|x| [x[0] * scale[0], x[1] * scale[1]]).collect()
            }
            Some(l) => {
                let (s0, s1, k) = (l[u], l[v], if w[0] > 0.0 { (w[1] / w[0]).clamp(1e-3, 1.0) } else { 1.0 });
                p.iter().map(|x| [x[0] * s1 - x[1] * s0, k * (x[0] * s0 + x[1] * s1)]).collect()
            }
        };
        let tris = relax(&p, &q, tris, &fixed, way);
        let world_tris: Vec<[u32; 3]> = tris.iter().map(|t| t.map(|k| ids[k])).collect();
        let stray = certify_disc(flats, blocks, (slopes, true, line), whole, ctx, verts, cell, &world_tris, h, within, ran)?;
        (world_tris, stray)
    } else {
        let world_tris: Vec<[u32; 3]> = tris.iter().map(|t| t.map(|k| ids[k])).collect();
        let stray = certify_disc(flats, blocks, (slopes, false, line), whole, ctx, verts, cell, &world_tris, h, within, ran)?;
        (world_tris, stray)
    };
    Some((tris, stray))
}

/// Certify that every triangle of a drawn disc region stays within `0.5 * within` of the surface at `verts`.
/// Used both when building a disc and after `untangle` moves any vertex of a disc triangle.
#[allow(clippy::too_many_arguments)]
pub(in crate::mesh) fn certify_disc(
    flats: &[Flat],
    blocks: &Blocks,
    (slopes, bent, line): Kind,
    whole: &Tape,
    ctx: &Ctx,
    verts: &[V3],
    cell: &[[i64; 3]],
    tris: &[[u32; 3]],
    h: f64,
    within: f64,
    ran: &Ran,
) -> Option<f64> {
    if tris.is_empty() {
        return Some(0.0);
    }
    let first_block = blocks.of(flats, cell[tris[0][0] as usize])?;
    let (axis, way) = (flats[first_block as usize].axis, flats[first_block as usize].way);
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let uv = |i: u32| [verts[i as usize][u], verts[i as usize][v]];
    if tris.iter().any(|t| !(orient_sign(uv(t[0]), uv(t[1]), uv(t[2])) * way > 0.0)) {
        return None;
    }
    let mut ids: Vec<u32> = tris.iter().flat_map(|t| t.iter().copied()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut off: HashMap<u32, f64> = HashMap::with_capacity(ids.len());
    let mut by: HashMap<u32, Vec<u32>> = HashMap::new();
    for &i in &ids {
        by.entry(blocks.of(flats, cell[i as usize])?).or_default().push(i);
    }
    for (b, ks) in by {
        let f = &flats[b as usize];
        let at: Vec<V3> = ks.iter().map(|&i| verts[i as usize]).collect();
        let (lo, hi) = f.span;
        if at.iter().any(|p| !(lo <= p[axis] && p[axis] <= hi)) {
            return None;
        }
        for (&i, &pt) in ks.iter().zip(&at) {
            let val = eval_interval(&f.tape, ctx, pt.map(I::point), None);
            let bound = ink_core::interval::div_o(I::point(val.lo.abs().max(val.hi.abs())), I::point(f.rate)).hi;
            if !bound.is_finite() {
                return None;
            }
            off.insert(i, bound);
        }
        ran.boxes.fetch_add(at.len() * f.tape.work(Pass::Box), Relaxed);
    }
    let stray = if bent {
        let r = blocks.region(flats, cell[ids[0] as usize])?;
        let members: Vec<&Flat> = (0..flats.len()).filter(|&k| blocks.region[k] == Some(r)).map(|k| &flats[k]).collect();
        let a = members[0].axis;
        let mut held = [I::new(f64::INFINITY, f64::NEG_INFINITY); 3];
        for f in &members {
            for (k, rng) in [((a + 1) % 3, f.foot[0]), ((a + 2) % 3, f.foot[1]), (a, I::new(f.span.0, f.span.1))] {
                held[k] = I::new(held[k].lo.min(rng.lo), held[k].hi.max(rng.hi));
            }
        }
        let mut ch = vec![ink_core::tape::BOTH; whole.len()];
        eval_interval(whole, ctx, held, Some(&mut ch));
        ran.boxes.fetch_add(whole.work(Pass::Box), Relaxed);
        let near = whole.simplify(&ch);
        let mut most = 0.0f64;
        for t in tris {
            let max_off = t.iter().map(|i| off[i]).fold(0.0f64, f64::max);
            most = most.max(bent_stray(&members, &near, ctx, t.map(|i| verts[i as usize]), max_off, line, h, within, ran)?);
        }
        most
    } else {
        let side = |a: u32, b: u32| (verts[a as usize][u] - verts[b as usize][u]).hypot(verts[a as usize][v] - verts[b as usize][v]);
        let longest = tris.iter().map(|t| side(t[0], t[1]).max(side(t[1], t[2])).max(side(t[2], t[0]))).fold(0.0f64, f64::max);
        spread(slopes) * longest + off.values().copied().fold(0.0f64, f64::max)
    };
    (stray <= 0.5 * within).then_some(stray)
}

/// How far a bent region's surface strays from triangle `t` (corners within `off` of it, along the axis). The box
/// round the triangle is narrowed along the axis inside the slab of every block of the region it meets, so the
/// surface it crosses once there is the region's own sheet; slopes spanning widths `w` over it give (Σ w·extent) / 2,
/// since the triangle's value at a point is its corners' weighted by weights averaging to that point. Else None.
///
/// Turned (`line`), the slopes are read square to the line's foot and along it (`slab::turned`), and the extents
/// are the corners' spans those ways; a triangle long along a line across the axes has a wide box, so it is read
/// in strips covering it (`turned_stray`).
#[allow(clippy::too_many_arguments)]
pub(super) fn bent_stray(members: &[&Flat], whole: &Tape, ctx: &Ctx, t: [V3; 3], off: f64, line: Option<V3>, h: f64, within: f64, ran: &Ran) -> Option<f64> {
    let a = members[0].axis;
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let range = |k: usize| I::new(t.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min), t.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max));
    let b: [I; 3] = std::array::from_fn(range);
    if let Some(l) = line {
        return turned_stray(members, whole, ctx, t, b, off, l, h, within, ran);
    }
    held(members, whole, ctx, b, b[a], h, within, ran, |b| {
        ran.boxes.fetch_add(4 * whole.work(Pass::Box), Relaxed);
        let g = ink_core::eval::eval_interval_grad(whole, ctx, b).d;
        if !(g[a].lo > 0.0 || g[a].hi < 0.0) {
            return None;
        }
        // Compact-code gradients can cancel through a non-finite intermediate and still
        // report finite partials, so verify every SSA value enclosure is finite before
        // trusting the slopes to bound this triangle's stray.
        ran.boxes.fetch_add(whole.work(Pass::Box), Relaxed);
        thread_local! {
            static EVERY_SCRATCH: std::cell::RefCell<Vec<I>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let all_finite = EVERY_SCRATCH.with(|cell| {
            let (mut spare, mut lent) = (Vec::new(), cell.try_borrow_mut());
            let vals = lent.as_deref_mut().unwrap_or(&mut spare);
            ink_core::eval::eval_interval_every_in(whole, ctx, b, vals);
            vals.iter().all(|v| v.lo.is_finite() && v.hi.is_finite())
        });
        if !all_finite {
            return None;
        }
        let w = [u, v].map(|k| {
            let s = ink_core::interval::div_o(g[k], g[a]);
            let sw = ink_core::interval::sub_o(I::point(s.hi), I::point(s.lo));
            let ext = ink_core::interval::sub_o(I::point(b[k].hi), I::point(b[k].lo));
            ink_core::interval::mul_o(ink_core::interval::mul_o(I::point(0.5), sw), ext).hi
        });
        let half_sum = ink_core::interval::mul_o(I::point(0.5), ink_core::interval::add_o(I::point(w[0]), I::point(w[1])));
        Some(Some(ink_core::interval::add_o(half_sum, I::point(off)).hi).filter(|s| s.is_finite()))
    })
    .and_then(|(x, _)| x)
}

/// The most boxes a turned triangle is read in.
const COVER: usize = 256;

/// A turned region's stray from triangle `t` (in box `b`). With `l` = (s0, s1, rise) along the axes (u, v, a) and
/// x a point of the triangle's foot, x_i its corners' and λ_i their weights there (Σ λ_i (x_i - x) = 0), the height
/// h of the sheet strays from the triangle's by at most `off` and Σ λ_i ∇h(ξ_i)·(x_i - x), ξ_i between x and x_i.
/// Split d = x_i - x along σ = (s0, s1) and ν = (s1, -s0), square and alike long: d = (d·σ σ + d·ν ν) / |σ|², and
/// ∇h·σ = rise - D_l f / D_a f, ∇h·ν = -D_n f / D_a f (n = (ν, 0)), each D the field's rate that way. Less its
/// middle, each is at most half its width W apart, and Σ λ_i |d·σ| at most half the corners' span E along σ: the
/// stray is at most off + (W_σ E_σ + W_ν E_ν) / (4 |σ|²). The rates are read in strips covering the foot, each held
/// on the region's sheet as `held` holds one, halved where reading it widens the bound past half `within`.
#[allow(clippy::too_many_arguments)]
fn turned_stray(members: &[&Flat], whole: &Tape, ctx: &Ctx, t: [V3; 3], b: [I; 3], off: f64, l: V3, h: f64, within: f64, ran: &Ran) -> Option<f64> {
    use ink_core::interval::{add_o, div_o, hull, mul_o, sub_o};
    let a = members[0].axis;
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let o = I::point;
    let (s0, s1) = (l[u], l[v]);
    let span = |d: [f64; 2]| {
        let q = t.map(|p| add_o(mul_o(o(p[u]), o(d[0])), mul_o(o(p[v]), o(d[1]))));
        sub_o(o(q.iter().map(|q| q.hi).fold(f64::NEG_INFINITY, f64::max)), o(q.iter().map(|q| q.lo).fold(f64::INFINITY, f64::min))).hi
    };
    let (square, along) = (span([s1, -s0]), span([s0, s1]));
    let four = mul_o(o(4.0), add_o(mul_o(o(s0), o(s0)), mul_o(o(s1), o(s1))));
    let width = |x: I| sub_o(o(x.hi), o(x.lo)).hi;
    let bound = |q: [I; 2]| add_o(div_o(add_o(mul_o(o(width(q[0])), o(square)), mul_o(o(width(q[1])), o(along))), four), o(off)).hi;
    // Strips across the axis the line's foot runs most along (x), each held over the triangle's span along the other
    // (y) within it: at its corners there and where its sides cross the strip's ends (rounded outward).
    let (x, y) = if s0.abs() >= s1.abs() { (u, v) } else { (v, u) };
    let over = |r: I| {
        let mut most = I::new(f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..3 {
            let (p, q) = (t[k], t[(k + 1) % 3]);
            if r.lo <= p[x] && p[x] <= r.hi {
                most = hull(most, o(p[y]));
            }
            for end in [r.lo, r.hi] {
                if p[x] < end && end < q[x] || q[x] < end && end < p[x] {
                    let w = div_o(sub_o(o(end), o(p[x])), sub_o(o(q[x]), o(p[x])));
                    most = hull(most, add_o(o(p[y]), mul_o(w, sub_o(o(q[y]), o(p[y])))));
                }
            }
        }
        I::new(most.lo.max(b[y].lo), most.hi.min(b[y].hi))
    };
    // The triangle's heights over a box: its clipped vertices' and edge-boundary crossings'
    // axial coordinates interpolated with the same outward arithmetic as `over`. The strip's
    // transverse interval encloses the clipped triangle's own footprint in that direction,
    // so these edge-boundary crossings already bound the planar heights over the box; a
    // rounded plane-equation evaluation at the box corners would only widen that bound.
    // Clipped to the triangle's own corners along `a`; the empty-intersection case (no
    // edge contributes) falls back to that full axial span.
    let height = |q: [I; 3]| {
        let mut most = I::new(f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..3 {
            let (p, qq) = (t[k], t[(k + 1) % 3]);
            if q[u].lo <= p[u] && p[u] <= q[u].hi && q[v].lo <= p[v] && p[v] <= q[v].hi {
                most = hull(most, o(p[a]));
            }
            for (axis, other) in [(u, v), (v, u)] {
                for end in [q[axis].lo, q[axis].hi] {
                    if p[axis] < end && end < qq[axis] || qq[axis] < end && end < p[axis] {
                        let w = div_o(sub_o(o(end), o(p[axis])), sub_o(o(qq[axis]), o(p[axis])));
                        let i_other = add_o(o(p[other]), mul_o(w, sub_o(o(qq[other]), o(p[other]))));
                        if i_other.lo <= q[other].hi && q[other].lo <= i_other.hi {
                            most = hull(most, add_o(o(p[a]), mul_o(w, sub_o(o(qq[a]), o(p[a])))));
                        }
                    }
                }
            }
        }
        let (lo, hi) = (most.lo.max(b[a].lo), most.hi.min(b[a].hi));
        if lo <= hi { I::new(lo, hi) } else { b[a] }
    };
    let mut read: Option<[I; 2]> = None;
    // Each certified strip's x-range paired with the along-axis span its `held` narrowed to;
    // adjacent strips (sharing an x endpoint) must overlap in this span or they would rest
    // on separate roots, so a point between them could be far from the surface they share.
    let mut certified: Vec<(I, I)> = Vec::new();
    let (mut todo, mut boxes) = (vec![b[x]], 0);
    while let Some(r) = todo.pop() {
        boxes += 1;
        if boxes > COVER {
            return None;
        }
        let mut q = b;
        (q[x], q[y]) = (r, over(r));
        if !(q[y].lo <= q[y].hi) {
            return None;
        }
        let got = held(members, whole, ctx, q, height(q), h, within, ran, |q| super::slab::turned(whole, ctx, q, a, l, ran).map(|x| x.2));
        if let Some((slopes, along_span)) = got {
            if !certified.iter().all(|(xc, ac)| (xc.hi != r.lo && xc.lo != r.hi) || (ac.lo <= along_span.hi && along_span.lo <= ac.hi)) {
                return None;
            }
            let combined = read.map_or(slopes, |rd| [0, 1].map(|k| hull(rd[k], slopes[k])));
            if bound(combined) <= 0.5 * within {
                read = Some(combined);
                certified.push((r, along_span));
                continue;
            }
        }
        if r.hi - r.lo < 0.25 * h {
            return None;
        }
        let m = r.lo + 0.5 * (r.hi - r.lo);
        todo.extend([I::new(m, r.hi), I::new(r.lo, m)]);
    }
    Some(bound(read?)).filter(|s| s.is_finite())
}

/// Box `b` held along the axis about `along` on the region's sheet: narrowed inside every slab it meets; else,
/// where slabs grown past their blocks (`reach`) leave that too thin, merely meeting each one's span: a box crossed
/// once per line, turning the region's way, crosses each line it shares with a slab whose span it meets where that
/// slab does (`regions`). `read` the first whose faces read the sheet's sides, until it reads one. Returns the
/// read value paired with the narrowed `b[a]` whose sign change the caller certified, so adjacent regions can
/// verify they rest on one common root.
#[allow(clippy::too_many_arguments)]
fn held<T>(members: &[&Flat], whole: &Tape, ctx: &Ctx, mut b: [I; 3], along: I, h: f64, within: f64, ran: &Ran, mut read: impl FnMut([I; 3]) -> Option<T>) -> Option<(T, I)> {
    let (a, way) = (members[0].axis, members[0].way);
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let meets = |f: &&&Flat| f.foot[0].lo <= b[u].hi && b[u].lo <= f.foot[0].hi && f.foot[1].lo <= b[v].hi && b[v].lo <= f.foot[1].hi;
    let spans: Vec<(f64, f64)> = members.iter().filter(meets).map(|f| f.span).collect();
    let slab = spans.iter().copied().reduce(|s, f| (s.0.max(f.0), s.1.min(f.1)))?;
    let side = |r: I| {
        if r.all_inside() {
            -1.0
        } else if r.clear_of_surface() {
            1.0
        } else {
            0.0
        }
    };
    let narrowed = (0..3).map(|k| (true, [0.5 * within, 0.25 * h, h][k]));
    let meeting = (0..3).map(|k| (false, [0.5 * within, 0.25 * h, h][k]));
    for (narrow, reach) in narrowed.chain(meeting) {
        b[a] = match narrow {
            true => I::new((along.lo - reach).max(slab.0), (along.hi + reach).min(slab.1)),
            false => I::new(along.lo - reach, along.hi + reach),
        };
        if !(b[a].lo < b[a].hi) {
            continue;
        }
        if !narrow && !spans.iter().all(|s| s.0 < b[a].hi && b[a].lo < s.1) {
            continue;
        }
        ran.boxes.fetch_add(2 * whole.work(Pass::Box), Relaxed);
        let face = |x: f64| {
            let mut q = b;
            q[a] = I::point(x);
            side(eval_interval(whole, ctx, q, None))
        };
        if face(b[a].lo) != -way || face(b[a].hi) != way {
            continue;
        }
        if let Some(x) = read(b) {
            return Some((x, b[a]));
        }
    }
    None
}
