use super::cut::{CUT_DEPTH, facet_cut_tape};
use super::lines::crossings;
use super::{Face, Facet, over_face};
use crate::eval::{Ctx, eval_interval};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, tape, v3};
use rayon::prelude::*;

pub(crate) fn facet_samples(facets: &[Facet]) -> Vec<V3> {
    const W: [[f64; 3]; 4] = [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
    facets.iter().flat_map(|f| W.map(|w| std::array::from_fn(|k| w[0] * f.corners[0][k] + w[1] * f.corners[1][k] + w[2] * f.corners[2][k]))).collect()
}

/// Exact outward-rounded Mean Value Theorem enclosure of `t` over triangle `c` using `eval_interval_grad`
/// on the triangle's enclosing box `bx`: `t(p) in t(m) + conv_k(G . (c[k] - m))` for every `p` in `c`, or within `bow`
/// of it where the box is as much wider.
/// Returns `None` if `t` is non-Lipschitz/discontinuous or any bound is non-finite.
fn tri_mvt_bounds(t: &Tape, ctx: &Ctx, c: &[V3; 3], bow: f64, bx: [interval::I; 3]) -> Option<interval::I> {
    let m = centroid(c);
    if !m.iter().all(|v| v.is_finite()) || (0..3).any(|a| !(m[a] >= bx[a].lo && m[a] <= bx[a].hi)) {
        return None;
    }
    let g = eval::eval_interval_grad(t, ctx, bx);
    if !g.l.is_finite() || g.d.iter().any(|d| !d.lo.is_finite() || !d.hi.is_finite()) {
        return None;
    }
    let fm = eval_interval(t, ctx, m.map(interval::I::point), None);
    if !fm.lo.is_finite() || !fm.hi.is_finite() {
        return None;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for p in c {
        let mut dot = interval::I::point(0.0);
        for a in 0..3 {
            let dx = interval::sub_o(interval::I::new(p[a] - bow, p[a] + bow), interval::I::point(m[a]));
            dot = interval::add_o(dot, interval::mul_o(g.d[a], dx));
        }
        lo = lo.min(dot.lo);
        hi = hi.max(dot.hi);
    }
    let mv = interval::add_o(fm, interval::I::new(lo, hi));
    (mv.lo.is_finite() && mv.hi.is_finite()).then_some(mv)
}

pub(crate) fn region_share(t: &Tape, ctx: &Ctx, tri: [V3; 3], _slack: f64, tie: f64) -> (f64, V3) {
    share_under(t, ctx, tri, None, tie)
}

/// `region_share` of a facet, read on the face over it where that is given.
pub(crate) fn share_under(t: &Tape, ctx: &Ctx, tri: [V3; 3], face: Option<&Face>, tie: f64) -> (f64, V3) {
    let area = |c: &[V3; 3]| face.map_or_else(|| 0.5 * v3::norm(v3::normal(*c)), |f| f.area(c));
    let (mut held, mut moment) = (0.0, [0.0; 3]);
    let whole = held_parts(t, ctx, tri, face, tie, |c, share, _| {
        let (a, m) = (area(c) * share, centroid(c));
        held += a;
        (0..3).for_each(|k| moment[k] += a * m[k]);
        false
    });
    if whole {
        (1.0, centroid(&tri))
    } else if held > 0.0 {
        ((held / area(&tri)).min(1.0), moment.map(|m| m / held))
    } else {
        (0.0, centroid(&tri))
    }
}

/// Gives `each` the triangles of `tri` that region `t` holds any of, the share it holds, and a point of it there,
/// until one is enough. Whether it holds all of `tri`, which is then given to none. The region is read on the
/// `face` over the facet, where that is given.
fn held_parts(t: &Tape, ctx: &Ctx, tri: [V3; 3], face: Option<&Face>, tie: f64, mut each: impl FnMut(&[V3; 3], f64, V3) -> bool) -> bool {
    let on = |p: V3| face.map_or(p, |f| f.over(p));
    let boxed = |c: &[V3; 3]| {
        let (c, bow) = (c.map(on), face.map_or(0.0, |f| f.bow(c)));
        let bx = ulp_box(&c).map(|r| if bow > 0.0 { interval::I::new((r.lo - bow).next_down(), (r.hi + bow).next_up()) } else { r });
        (c, bow, bx)
    };
    let classify = |t: &Tape, c: &[V3; 3], use_mvt: bool| -> Option<bool> {
        let (c, bow, bx) = boxed(c);
        let r = eval_interval(t, ctx, bx, None);
        if r.hi <= tie {
            return Some(true);
        }
        if r.lo > tie {
            return Some(false);
        }
        if !use_mvt {
            return None;
        }
        let mv = tri_mvt_bounds(t, ctx, &c, bow, bx)?;
        if mv.hi <= tie {
            Some(true)
        } else if mv.lo > tie {
            Some(false)
        } else {
            None
        }
    };
    // Also false for a corner that is not a number.
    let some = v3::norm(v3::normal(tri)) > 0.0;
    match classify(t, &tri, true) {
        Some(held) => return held && some,
        None if !some => return false,
        None => {}
    }
    let near = narrowed(t, ctx, boxed(&tri).2);
    let t = near.as_ref().unwrap_or(t);
    let mut todo = Vec::with_capacity(16);
    todo.extend(quarter(tri).map(|q| (q, 1u32)));
    while let Some((c, depth)) = todo.pop() {
        let (share, at) = match classify(t, &c, depth < SHARE_DEPTH) {
            Some(false) => continue,
            Some(true) => (1.0, on(centroid(&c))),
            None if depth < SHARE_DEPTH => {
                todo.extend(quarter(c).map(|q| (q, depth + 1)));
                continue;
            }
            None => {
                // The region's edge crosses the last triangle: its part as the field runs between the corners. A
                // field that bends there is followed `SHARE_BEND` further, or a band as narrow as the triangle
                // reads a tenth off; one that jumps is all or none by its middle.
                let at = |p: V3| Some(eval::eval_point(t, ctx, on(p))).filter(|v| v.abs() > tie).unwrap_or(0.0);
                let (v, m) = (c.map(at), centroid(&c));
                let (mid, mean) = (at(m), (v[0] + v[1] + v[2]) / 3.0);
                let runs = (mid - mean).abs() <= 0.01 * v.iter().fold(0.0f64, |a, x| a.max(x.abs()));
                if !runs && depth < SHARE_DEPTH + SHARE_BEND {
                    todo.extend(quarter(c).map(|q| (q, depth + 1)));
                    continue;
                }
                let share = if runs { below(v) } else { f64::from(mid <= 0.0) };
                (share, on((0..3).find(|&k| v[k] <= 0.0).map_or(m, |k| c[k])))
            }
        };
        if share > 0.0 && each(&c, share, at) {
            return false;
        }
    }
    false
}

/// A long field, less what it never reads in a box: a facet meets a few of a mask's many parts, and is cut many times.
fn narrowed(t: &Tape, ctx: &Ctx, b: [interval::I; 3]) -> Option<Tape> {
    if t.len() <= 32 {
        return None;
    }
    let mut choices = vec![tape::BOTH; t.len()];
    eval_interval(t, ctx, b, Some(&mut choices));
    choices.iter().any(|&c| c != tape::BOTH).then(|| t.simplify(&choices))
}

/// The share of a triangle where a field of corner values `v`, linear between them, is at most 0.
fn below(v: [f64; 3]) -> f64 {
    let within = v.map(|x| x <= 0.0);
    let Some(k) = (0..3).find(|&k| within[k] != within[(k + 1) % 3] && within[k] != within[(k + 2) % 3]) else { return f64::from(within[0]) };
    let tip = [1, 2].map(|j| v[k] / (v[k] - v[(k + j) % 3])).iter().product::<f64>();
    let tip = if tip.is_finite() { tip } else { 0.5 };
    if within[k] { tip } else { 1.0 - tip }
}

/// Whether `area` of a facet is next to nothing: what a region holds of the faces beside its own, drawn a hair past it
/// to be sure of it.
pub(crate) fn is_hair(fc: &Facet, area: f64) -> bool {
    area <= fc.step * fc.step / 1024.0
}

/// The pieces of `fc` region `t` holds, and what brings them to `share`, the area measured of it. A cut that
/// misses more than a thousandth of the share, as all or half of a narrow band, is made again as deep as the
/// share is read, and last as the triangles it is read on: many small ones, so only then. `None` where all miss, and
/// for a hair, which one point stands for.
pub(crate) fn region_cut(t: &Tape, ctx: &Ctx, fc: &Facet, share: f64, carried: &dyn Fn(V3) -> V3, tie: f64) -> Option<(Vec<Facet>, f64)> {
    if is_hair(fc, share) {
        return None;
    }
    // What is carried of a facet lies between its carried corners, or its bow past them.
    let near = narrowed(t, ctx, padded_box(&fc.corners.map(carried), tie + fc.face().map_or(0.0, |f| f.bow(&fc.corners))));
    let t = near.as_ref().unwrap_or(t);
    let area = |ps: &[Facet]| ps.iter().map(|p| p.area).sum::<f64>();
    let missed = |ps: &[Facet]| (area(ps) - share).abs();
    let (mut within, mut without) = (Vec::new(), Vec::new());
    for depth in [CUT_DEPTH, SHARE_DEPTH as u8] {
        within.clear();
        without.clear();
        facet_cut_tape(fc, t, ctx, carried, depth, &mut within, &mut without);
        if missed(&within) <= 1e-3 * share {
            return Some((within, 1.0));
        }
    }
    if missed(&within) > SHARE_READ * share {
        within = region_facets(t, ctx, fc, carried, tie);
    }
    (!within.is_empty() && missed(&within) <= SHARE_READ * fc.area).then(|| {
        let by = share / area(&within);
        (within, by)
    })
}

/// Whether region `t`, holding part of facet `fc` (`tri` on the surface, or its own corners under a bent face), holds any
/// of the surface there.
pub(crate) fn any_on_surface(t: &Tape, shape: &Tape, ctx: &Ctx, fc: &Facet, tri: [V3; 3], tie: f64) -> bool {
    let on = |p: V3| {
        let v = eval::eval_point(shape, ctx, p);
        if v.abs() <= tie {
            return true;
        }
        // Under or over it, from as near as rounding: a wall may be thinner than a step.
        let across = |k: i32| {
            let q = v3::add(p, v3::scale(fc.normal, fc.step * f64::powi(1.0 / 16.0, k) * if v < 0.0 { 1.0 } else { -1.0 }));
            let w = eval::eval_point(shape, ctx, q);
            ((w < 0.0) != (v < 0.0)).then_some(if v < 0.0 { (p, v, q, w) } else { (q, w, p, v) })
        };
        (0..=8).rev().find_map(across).is_some_and(|seg| eval::eval_point(t, ctx, crossings(shape, ctx, &[seg], tie)[0]) <= tie)
    };
    let mut any = false;
    held_parts(t, ctx, tri, fc.face().as_ref(), tie, |_, _, at| {
        any = on(at);
        any
    }) || any
}

fn region_facets(t: &Tape, ctx: &Ctx, fc: &Facet, carried: &dyn Fn(V3) -> V3, tie: f64) -> Vec<Facet> {
    let face = fc.face();
    let over = over_face(face.as_ref(), carried);
    let mut out = Vec::new();
    let mut todo = vec![(fc.corners, 0u32)];
    while let Some((c, depth)) = todo.pop() {
        let r = eval_interval(t, ctx, padded_box(&c.map(&over), tie + face.as_ref().map_or(0.0, |f| f.bow(&c))), None);
        if r.hi <= tie {
            if let Some(sub) = fc.part(c) {
                out.push(sub);
            }
        } else if r.lo > tie {
            continue;
        } else if depth >= SHARE_DEPTH {
            if let Some(sub) = fc.part(c) {
                let mut discard = Vec::new();
                facet_cut_tape(&sub, t, ctx, carried, 1, &mut out, &mut discard);
            }
        } else {
            todo.extend(quarter(c).map(|q| (q, depth + 1)));
        }
    }
    out
}

pub(super) fn centroid(c: &[V3; 3]) -> V3 {
    std::array::from_fn(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0)
}

/// A triangle's four midpoint children; the last is the one of edge midpoints `[ab, bc, ca]`.
pub(super) fn quarter(c: [V3; 3]) -> [[V3; 3]; 4] {
    let mid = |p: V3, q: V3| -> V3 { std::array::from_fn(|k| 0.5 * (p[k] + q[k])) };
    let (ab, bc, ca) = (mid(c[0], c[1]), mid(c[1], c[2]), mid(c[2], c[0]));
    [[c[0], ab, ca], [ab, c[1], bc], [ca, bc, c[2]], [ab, bc, ca]]
}

fn ulp_box(c: &[V3; 3]) -> [interval::I; 3] {
    std::array::from_fn(|k| {
        let lo = c[0][k].min(c[1][k]).min(c[2][k]);
        let hi = c[0][k].max(c[1][k]).max(c[2][k]);
        interval::I::new(lo.next_down().next_down(), hi.next_up().next_up())
    })
}

fn padded_box(c: &[V3; 3], pad: f64) -> [interval::I; 3] {
    std::array::from_fn(|k| {
        let (lo, hi) = (c[0][k].min(c[1][k]).min(c[2][k]), c[0][k].max(c[1][k]).max(c[2][k]));
        interval::I::new(lo - pad, hi + pad)
    })
}

/// All bisections stay between the corners and their two possible endpoints. Discard a
/// branch only where the rounded point values stay strictly apart throughout that box.
fn near_face(shape: &Tape, ctx: &Ctx, pts: &[V3; 3], n: V3, reach: f64) -> Option<Tape> {
    use ink_core::graph::BinOp;
    use ink_core::tape::Op;
    if shape.len() <= 32 {
        return None;
    }
    let pad = reach * n.into_iter().map(f64::abs).fold(0.0, f64::max);
    let mut v = Vec::new();
    eval::eval_interval_rounded_while(shape, ctx, padded_box(pts, pad), &[], &mut v, || Ok::<_, ()>(())).unwrap()?;
    let mut choices = vec![tape::BOTH; shape.len()];
    for (i, ins) in shape.ssa.iter().enumerate() {
        if let Op::Bin(op @ (BinOp::Min | BinOp::Max | BinOp::Emax)) = ins.op {
            choices[i] = interval::bin(op, v[ins.a as usize], v[ins.b as usize]).1;
        }
    }
    choices.iter().any(|&c| c != tape::BOTH).then(|| shape.simplify(&choices))
}

/// Pressure already restricts the shape to a chunk of facets. A film starts with the whole part.
pub(crate) fn film_carrier<'a>(fc: &'a Facet, shape: &'a Tape, ctx: &'a Ctx, h: f64) -> impl Fn(V3) -> V3 + 'a {
    let on = std::cell::LazyCell::new(move || {
        let reach = fc.step.max(1e-9 * h);
        let near = near_face(shape, ctx, &fc.corners, fc.normal, reach);
        super::onto_face(near.as_ref().unwrap_or(shape), ctx, &fc.corners, fc.normal, reach)
    });
    move |x| super::carry_point(fc, &on, x)
}

const SHARE_DEPTH: u32 = 8;
const SHARE_BEND: u32 = 2;

const SHARE_READ: f64 = 1.0 / 64.0;

pub(crate) fn surface_samples(shape: &Tape, local: Option<&crate::octree::Local>, ctx: &Ctx, facets: &[Facet]) -> Vec<V3> {
    const W: [[f64; 3]; 4] = [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
    if facets.is_empty() {
        return Vec::new();
    }
    let block = facets.iter().map(|f| f.step).fold(0.0f64, f64::max).max(1e-9) * 2.0;
    let mut order: Vec<([i64; 3], usize)> = facets.iter().enumerate().map(|(i, f)| (f.at.map(|v| (v / block).floor() as i64), i)).collect();
    order.par_sort_unstable();
    let mut groups: Vec<&[([i64; 3], usize)]> = Vec::new();
    for g in order.chunk_by(|a, b| a.0 == b.0) {
        for c in g.chunks(64) {
            groups.push(c);
        }
    }
    let solved: Vec<Vec<(usize, [V3; 4])>> = groups
        .par_iter()
        .map(|chunk| {
            let m = chunk.len() * 4;
            let mut pts = Vec::with_capacity(m);
            let mut along = Vec::with_capacity(m);
            let (mut blo, mut bhi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &(_, fi) in *chunk {
                let f = &facets[fi];
                let cap = 0.5 * f.step;
                for w in W {
                    let p: V3 = std::array::from_fn(|k| w[0] * f.corners[0][k] + w[1] * f.corners[1][k] + w[2] * f.corners[2][k]);
                    for a in 0..3 {
                        let reach = cap * f.normal[a].abs();
                        blo[a] = blo[a].min(p[a] - reach);
                        bhi[a] = bhi[a].max(p[a] + reach);
                    }
                    pts.push(p);
                    along.push((f.normal, cap));
                }
            }
            let chunk_box: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a], bhi[a]));
            let local_tape = local.map(|l| {
                let base = l.tape_over(&chunk_box);
                if base.len() <= 32 {
                    return base;
                }
                thread_local! {
                    static CH: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
                }
                let mut ch = CH.try_with(std::cell::Cell::take).unwrap_or_default();
                ch.clear();
                ch.resize(base.len(), tape::BOTH);
                eval_interval(&base, ctx, chunk_box, Some(&mut ch));
                let t = base.narrowed(&ch);
                if ch.capacity() <= 65536 {
                    let _ = CH.try_with(|c| c.set(ch));
                }
                t
            });
            let t: &Tape = local_tape.as_deref().unwrap_or(shape);
            let on = super::strips::crossed(t, ctx, &pts, &along);
            chunk.iter().zip(on.as_chunks::<4>().0).map(|(&(_, fi), on)| (fi, *on)).collect()
        })
        .collect();
    let mut out = vec![[0.0; 3]; facets.len() * 4];
    for chunk in solved {
        for (fi, ps) in chunk {
            out[4 * fi..4 * fi + 4].copy_from_slice(&ps);
        }
    }
    out
}
