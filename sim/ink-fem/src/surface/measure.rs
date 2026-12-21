use super::Facet;
use super::cut::{SPLIT_BLOCK, facet_cut_tape, finest};
use crate::RegionSel;
use crate::cells::Placed;
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::octree::Grid;
use crate::tape::Tape;
use ink_core::{V3, eval, interval, tape, v3};
use rayon::prelude::*;

const RIM_LINES: usize = 16;

#[derive(Clone, Copy, Default)]
pub(crate) struct Patch {
    pub(crate) lines: f64,
    pub(crate) var: f64,
    pub(crate) rim: f64,
}

/// Cauchy-Crofton: each line crossing counts as the line's cross-section.
pub(crate) fn surface_measure<T: Placed>(
    shape: &Tape,
    local: Option<&crate::octree::Local>,
    ctx: &Ctx,
    grid: &Grid,
    dims: [i64; 3],
    cells: &[T],
    split: &[([i64; 3], u8)],
    region: &RegionSel,
    mesh_lo: V3,
) -> Vec<([i64; 3], Patch)> {
    let h = grid.h;
    let boxed = |i: [i64; 3], n: i64| -> [interval::I; 3] {
        let (lo, hi) = (grid.pos(i.map(|x| x - n)), grid.pos(i.map(|x| x + 1 + n)));
        std::array::from_fn(|a| interval::I::new(lo[a], hi[a]))
    };
    let meets = |b: [interval::I; 3]| {
        if !region.may_touch(ctx, b) {
            return false;
        }
        let f = match local {
            Some(l) => eval_interval(&l.tape_over(&b), ctx, b, None),
            None => eval_interval(shape, ctx, b, None),
        };
        f.lo <= 0.0 && f.hi >= 0.0
    };
    let mut block_level: Vec<([i64; 3], u8)> = split.iter().map(|&(i, l)| (i.map(|x| x.div_euclid(SPLIT_BLOCK)), l)).collect();
    finest(&mut block_level);
    let level_of = |i: [i64; 3]| -> u8 {
        if split.binary_search_by(|c| c.0.cmp(&i)).is_err() {
            return 0;
        }
        let b = i.map(|x| x.div_euclid(SPLIT_BLOCK));
        block_level.binary_search_by(|c| c.0.cmp(&b)).map_or(0, |k| block_level[k].1)
    };
    let field = match region {
        RegionSel::Field(t) => Some(t),
        RegionSel::Face { .. } => None,
    };
    let mut held: Vec<[i64; 3]> = cells.iter().map(|c| c.idx()).collect();
    held.sort_unstable();
    held.dedup();
    let mut near: Vec<[i64; 3]> = held
        .into_par_iter()
        .filter(|&i| meets(boxed(i, 1)))
        .flat_map_iter(|i| (0..27).map(move |d| [i[0] + d % 3 - 1, i[1] + d / 3 % 3 - 1, i[2] + d / 9 - 1]))
        .filter(|i| (0..3).all(|a| (0..dims[a]).contains(&i[a])))
        .collect();
    near.par_sort_unstable();
    near.dedup();
    let mut per: Vec<([i64; 3], Patch)> = near
        .into_par_iter()
        .filter(|&i| meets(boxed(i, 0)))
        .map(|i| {
            let level = level_of(i);
            let n = 2usize << level;
            let s = h / n as f64;
            let (lo, hi) = (grid.pos(i), grid.pos(i.map(|x| x + 1)));
            let o = if level == 0 { mesh_lo } else { grid.origin };
            let first: [i64; 3] = std::array::from_fn(|a| ((lo[a] - o[a]) / s - 1.5).floor() as i64);
            let count: [usize; 3] = std::array::from_fn(|a| (((hi[a] - o[a]) / s + 0.5).ceil() as i64 - first[a] + 1) as usize);
            let mut pts: Vec<(V3, usize)> = Vec::new();
            let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
            for axis in 0..3 {
                let (b, d) = ((axis + 1) % 3, (axis + 2) % 3);
                for j in 0..n {
                    for k in 0..n {
                        let start = pts.len();
                        for t in 0..count[axis] {
                            let mut p = lo;
                            p[axis] = o[axis] + (first[axis] as f64 + t as f64 + 0.5) * s;
                            p[b] += (j as f64 + 0.5) * s;
                            p[d] += (k as f64 + 0.5) * s;
                            pts.push((p, axis));
                        }
                        runs.push(start..pts.len());
                    }
                }
            }
            let t_arc = local.map(|l| l.tape_over(&boxed(i, 1)));
            let shape = t_arc.as_deref().unwrap_or(shape);
            let holds_serial = |pts: &[V3]| -> Vec<bool> {
                match region {
                    RegionSel::Field(rt) => {
                        let mut v = Vec::with_capacity(pts.len());
                        eval_points(rt, ctx, pts, &mut v);
                        v.into_iter().map(|v| v <= 1e-9 * h).collect()
                    }
                    _ => region.holds_on_surface(ctx, pts, h),
                }
            };
            let at: Vec<V3> = pts.iter().map(|p| p.0).collect();
            let mut f = Vec::new();
            eval_points(shape, ctx, &at, &mut f);
            let mut segs: Vec<(V3, f64, V3, f64, usize)> = Vec::new();
            for r in &runs {
                for t in r.start..r.end - 1 {
                    let (fa, fb) = (f[t], f[t + 1]);
                    if fa.is_finite() && fb.is_finite() && (fa < 0.0) != (fb < 0.0) {
                        segs.push(if fa < 0.0 { (at[t], fa, at[t + 1], fb, pts[t].1) } else { (at[t + 1], fb, at[t], fa, pts[t].1) });
                    }
                }
            }
            let inside_box = |p: V3| (0..3).all(|a| p[a] >= lo[a] && p[a] < hi[a]);
            let zeros = crossings(shape, ctx, &segs);
            let under = |k: usize, z: V3| -> V3 {
                let (a, axis) = (segs[k].0, segs[k].4);
                let mut q = z;
                q[axis] += 1e-6 * h * (a[axis] - z[axis]).signum();
                q
            };
            let mut patch = Patch::default();
            let mine: Vec<(usize, V3)> = zeros.iter().enumerate().filter(|(k, z)| inside_box(under(*k, **z))).map(|(k, z)| (k, *z)).collect();
            if mine.is_empty() {
                return (i.map(|x| x.div_euclid(SPLIT_BLOCK)), patch);
            }
            let w = s * s;
            let at: Vec<V3> = mine.iter().map(|m| m.1).collect();
            let inside = holds_serial(&at);
            let rims: Vec<(usize, usize)> = match field {
                Some(t) => {
                    let g = eval::eval_grads(t, ctx, &at);
                    let sn = eval::eval_grads(shape, ctx, &at);
                    let edges: Vec<V3> = mine
                        .iter()
                        .flat_map(|&(k, z)| {
                            let axis = segs[k].4;
                            [(axis + 1) % 3, (axis + 2) % 3].into_iter().flat_map(move |c| {
                                [-0.5, 0.5].map(|u| {
                                    let mut p = z;
                                    p[c] += u * s;
                                    p
                                })
                            })
                        })
                        .collect();
                    let at_edges = holds_serial(&edges);
                    mine.iter()
                        .zip(g.iter().zip(&sn))
                        .zip(at_edges.chunks(4).zip(&inside))
                        .filter_map(|((&(k, _), (g, sn)), (e, &centre))| {
                            let axis = segs[k].4;
                            let (b, d) = ((axis + 1) % 3, (axis + 2) % 3);
                            let n = v3::direction([sn[1], sn[2], sn[3]]).unwrap_or([0.0; 3]);
                            let gn = g[1] * n[0] + g[2] * n[1] + g[3] * n[2];
                            let gt: V3 = std::array::from_fn(|a| g[1 + a] - gn * n[a]);
                            let reach = 0.5 * s * (gt[b].abs() + gt[d].abs() + gt[axis].abs()) / n[axis].abs().max(0.2);
                            let differ = [e[0..2].iter().filter(|x| **x != centre).count(), e[2..4].iter().filter(|x| **x != centre).count()];
                            let across = match differ {
                                [x, y] if x > y => b,
                                [x, y] if y > x => d,
                                _ if gt[b].abs() >= gt[d].abs() => b,
                                _ => d,
                            };
                            (g[0].abs() <= reach || differ != [0, 0]).then_some((k, across))
                        })
                        .collect()
                }
                None => Vec::new(),
            };
            let near_rim: std::collections::HashSet<usize> = rims.iter().map(|r| r.0).collect();
            for ((k, _), inn) in mine.iter().zip(&inside) {
                if !near_rim.contains(k) && *inn {
                    patch.lines += w;
                    patch.var += w * w;
                }
            }
            if !rims.is_empty() {
                let sub: Vec<[V3; 4]> = rims
                    .iter()
                    .flat_map(|&(k, across)| {
                        let (a, _, b, _, _) = segs[k];
                        (0..RIM_LINES).map(move |m| {
                            let off = ((m as f64 + 0.5) / RIM_LINES as f64 - 0.5) * s;
                            std::array::from_fn(|t| {
                                let u = t as f64 - 1.0;
                                let mut p: V3 = std::array::from_fn(|c| a[c] + u * (b[c] - a[c]));
                                p[across] += off;
                                p
                            })
                        })
                    })
                    .collect();
                let t_rim_arc = local.map(|l| l.tape_over(&boxed(i, 2)));
                let rim_shape = t_rim_arc.as_deref().unwrap_or(shape);
                let ends: Vec<V3> = sub.iter().flatten().copied().collect();
                eval_points(rim_shape, ctx, &ends, &mut f);
                let picked: Vec<Option<(V3, f64, V3, f64, usize)>> = sub
                    .iter()
                    .zip(f.chunks(4))
                    .map(|(p, v)| {
                        [1usize, 0, 2].into_iter().find_map(|t| {
                            let (fa, fb) = (v[t], v[t + 1]);
                            (fa.is_finite() && fb.is_finite() && (fa < 0.0) != (fb < 0.0)).then(|| if fa < 0.0 { (p[t], fa, p[t + 1], fb, 0) } else { (p[t + 1], fb, p[t], fa, 0) })
                        })
                    })
                    .collect();
                let crossed: Vec<bool> = picked.iter().map(Option::is_some).collect();
                let sub: Vec<(V3, f64, V3, f64, usize)> = picked.iter().map(|p| p.unwrap_or((lo, -1.0, lo, 1.0, 0))).collect();
                let z = crossings(rim_shape, ctx, &sub);
                let held = holds_serial(&z);
                let ws = w / RIM_LINES as f64;
                for line in held.chunks(RIM_LINES).zip(crossed.chunks(RIM_LINES)) {
                    let ins: Vec<bool> = line.0.iter().zip(line.1).map(|(h, c)| *h && *c).collect();
                    let k = ins.iter().filter(|x| **x).count() as f64;
                    patch.lines += k * ws;
                    let rims = ins.windows(2).filter(|p| p[0] != p[1]).count() as f64;
                    patch.rim += rims * 0.5 * ws;
                }
            }
            (i.map(|x| x.div_euclid(SPLIT_BLOCK)), patch)
        })
        .collect();
    per.sort_unstable_by_key(|p| p.0);
    let mut out: Vec<([i64; 3], Patch)> = Vec::new();
    for (k, p) in per {
        match out.last_mut() {
            Some(last) if last.0 == k => {
                last.1.lines += p.lines;
                last.1.var += p.var;
                last.1.rim += p.rim;
            }
            _ => out.push((k, p)),
        }
    }
    out.retain(|p| p.1.lines > 0.0 || p.1.rim > 0.0);
    out
}

/// False position (Illinois).
pub(crate) fn crossings(shape: &Tape, ctx: &Ctx, segs: &[(V3, f64, V3, f64, usize)]) -> Vec<V3> {
    let mut c: Vec<(V3, f64, V3, f64, i8)> = segs.iter().map(|s| (s.0, s.1, s.2, s.3, 0)).collect();
    let guess = |c: &[(V3, f64, V3, f64, i8)]| -> Vec<V3> {
        c.iter()
            .map(|&(a, fa, b, fb, _)| {
                let t = if fa == fb { 0.5 } else { (fa / (fa - fb)).clamp(0.0, 1.0) };
                std::array::from_fn(|k| a[k] + t * (b[k] - a[k]))
            })
            .collect()
    };
    let mut f = Vec::new();
    for _ in 0..6 {
        let m = guess(&c);
        eval_points(shape, ctx, &m, &mut f);
        for ((c, m), &v) in c.iter_mut().zip(m).zip(&f) {
            if !v.is_finite() {
                continue;
            }
            if v < 0.0 {
                (c.0, c.1) = (m, v);
                if c.4 < 0 {
                    c.3 *= 0.5;
                }
                c.4 = -1;
            } else {
                (c.2, c.3) = (m, v);
                if c.4 > 0 {
                    c.1 *= 0.5;
                }
                c.4 = 1;
            }
        }
    }
    guess(&c)
}

pub(crate) fn facet_samples(facets: &[Facet]) -> Vec<V3> {
    const W: [[f64; 3]; 4] = [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
    facets.iter().flat_map(|f| W.map(|w| std::array::from_fn(|k| w[0] * f.corners[0][k] + w[1] * f.corners[1][k] + w[2] * f.corners[2][k]))).collect()
}

/// Exact outward-rounded Mean Value Theorem enclosure of `t` over triangle `c` using `eval_interval_grad`
/// on the triangle's enclosing box `bx`: `t(p) in t(m) + conv_k(G . (c[k] - m))` for every `p` in `c`.
/// Returns `None` if `t` is non-Lipschitz/discontinuous or any bound is non-finite.
fn tri_mvt_bounds(t: &Tape, ctx: &Ctx, c: &[V3; 3], bx: [interval::I; 3]) -> Option<interval::I> {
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
            let dx = interval::sub_o(interval::I::point(p[a]), interval::I::point(m[a]));
            dot = interval::add_o(dot, interval::mul_o(g.d[a], dx));
        }
        lo = lo.min(dot.lo);
        hi = hi.max(dot.hi);
    }
    let mv = interval::add_o(fm, interval::I::new(lo, hi));
    (mv.lo.is_finite() && mv.hi.is_finite()).then_some(mv)
}

pub(crate) fn region_share(t: &Tape, ctx: &Ctx, tri: [V3; 3], _slack: f64, tie: f64) -> (f64, V3) {
    let area = |c: &[V3; 3]| 0.5 * v3::norm(v3::normal(*c));
    let classify = |c: &[V3; 3], use_mvt: bool| -> Option<bool> {
        let bx = ulp_box(c);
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
        let mv = tri_mvt_bounds(t, ctx, c, bx)?;
        if mv.hi <= tie {
            Some(true)
        } else if mv.lo > tie {
            Some(false)
        } else {
            None
        }
    };
    match classify(&tri, true) {
        Some(false) => return (0.0, centroid(&tri)),
        Some(true) => {
            let whole = area(&tri);
            return if whole > 0.0 { (1.0, centroid(&tri)) } else { (0.0, centroid(&tri)) };
        }
        None => {}
    }
    let whole = area(&tri);
    if !(whole > 0.0) {
        return (0.0, centroid(&tri));
    }
    let (mut held, mut moment) = (0.0, [0.0; 3]);
    let mut todo = Vec::with_capacity(16);
    todo.extend(quarter(tri).map(|q| (q, 1u32)));
    while let Some((c, depth)) = todo.pop() {
        let inside = if let Some(b) = classify(&c, depth < SHARE_DEPTH) {
            Some(b)
        } else if depth >= SHARE_DEPTH {
            Some(eval::eval_point(t, ctx, centroid(&c)) <= tie)
        } else {
            None
        };
        match inside {
            Some(true) => {
                let (a, m) = (area(&c), centroid(&c));
                held += a;
                (0..3).for_each(|k| moment[k] += a * m[k]);
            }
            Some(false) => {}
            None => todo.extend(quarter(c).map(|q| (q, depth + 1))),
        }
    }
    if held > 0.0 { ((held / whole).min(1.0), moment.map(|m| m / held)) } else { (0.0, centroid(&tri)) }
}

pub(crate) fn region_facets(t: &Tape, ctx: &Ctx, fc: &Facet, carried: &dyn Fn(V3) -> V3, tie: f64) -> Vec<Facet> {
    let mut out = Vec::new();
    let mut todo = vec![(fc.corners, 0u32)];
    while let Some((c, depth)) = todo.pop() {
        let r = eval_interval(t, ctx, padded_box(&c.map(carried), tie), None);
        if r.hi <= tie {
            if let Some(sub) = Facet::new(c, Some(fc.normal), fc.step) {
                out.push(sub);
            }
        } else if r.lo > tie {
            continue;
        } else if depth >= SHARE_DEPTH {
            if let Some(sub) = Facet::new(c, Some(fc.normal), fc.step) {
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

const SHARE_DEPTH: u32 = 8;

pub(crate) const SHARE_READ: f64 = 1.0 / 64.0;

pub(super) const SURFACE_HALVINGS: usize = 64;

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
            let mut dirs = Vec::with_capacity(m);
            let mut caps = Vec::with_capacity(m);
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
                    dirs.push(f.normal);
                    caps.push(cap);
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
            let mut f0 = Vec::with_capacity(m);
            eval_points(t, ctx, &pts, &mut f0);
            let far: Vec<f64> = f0.iter().zip(&caps).map(|(&f, &cap)| if f < 0.0 { cap } else { -cap }).collect();
            let far_pts: Vec<V3> = pts.iter().zip(&dirs).zip(&far).map(|((&p, &n), &s)| v3::add(p, v3::scale(n, s))).collect();
            let mut f1 = Vec::with_capacity(m);
            eval_points(t, ctx, &far_pts, &mut f1);

            let mut lo = vec![0.0; m];
            let mut hi = vec![0.0; m];
            let mut tol = vec![0.0; m];
            let mut crossed = vec![false; m];
            let mut active: Vec<usize> = Vec::with_capacity(m);
            for i in 0..m {
                if f0[i].is_finite() && f1[i].is_finite() && (f0[i] < 0.0) != (f1[i] < 0.0) {
                    crossed[i] = true;
                    if f0[i] == 0.0 {
                        continue;
                    }
                    // Relative to the bracket, not the point: a far-off point must not coarsen the search along the normal.
                    tol[i] = 2.0 * f64::EPSILON * caps[i];
                    (lo[i], hi[i]) = if far[i] > 0.0 { (0.0, far[i]) } else { (far[i], 0.0) };
                    if hi[i] - lo[i] > tol[i] {
                        active.push(i);
                    }
                }
            }
            let mut probe_s = Vec::with_capacity(active.len());
            let mut probe_pts = Vec::with_capacity(active.len());
            let mut fm = Vec::with_capacity(active.len());
            let mut next_active = Vec::with_capacity(active.len());
            // Plain bisection: a false-position probe can jump an air gap to a farther root.
            for _ in 0..SURFACE_HALVINGS {
                if active.is_empty() {
                    break;
                }
                probe_s.clear();
                probe_pts.clear();
                for &i in &active {
                    let mid = 0.5 * (lo[i] + hi[i]);
                    probe_s.push(mid);
                    probe_pts.push(v3::add(pts[i], v3::scale(dirs[i], mid)));
                }
                eval_points(t, ctx, &probe_pts, &mut fm);
                next_active.clear();
                for (k, &i) in active.iter().enumerate() {
                    if fm[k] < 0.0 {
                        lo[i] = probe_s[k];
                    } else {
                        hi[i] = probe_s[k];
                    }
                    if hi[i] - lo[i] > tol[i] {
                        next_active.push(i);
                    }
                }
                std::mem::swap(&mut active, &mut next_active);
            }
            chunk
                .iter()
                .enumerate()
                .map(|(j, &(_, fi))| {
                    let out: [V3; 4] = std::array::from_fn(|q| {
                        let idx = 4 * j + q;
                        let s = if crossed[idx] { 0.5 * (lo[idx] + hi[idx]) } else { 0.0 };
                        v3::add(pts[idx], v3::scale(dirs[idx], s))
                    });
                    (fi, out)
                })
                .collect()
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
