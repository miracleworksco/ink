//! Walking a box down to the material its samples miss.

use super::Lattice;
use super::follow::{THICK, thick};
use super::missed::{DEEP, Deep, points};
use super::near::{CURVE_FROM, CURVE_ON, CURVE_TURN, FLAT, GENTLE, Near, OWN, RefTape, Region, SampleTangent, beyond_planes};
use crate::cells::K;
use crate::eval::{Ctx, eval_interval, eval_interval_sign, eval_points};
use crate::occupancy::{is_smooth_tape, read_offset, region_faces_from_tangent, tangent_near, unit_normal, unit_plane};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, v3};

/// Offsets differ per axis so no probe lies in the seam itself.
pub(super) fn on_seam(lat: &Lattice, ctx: &Ctx, c: V3) -> bool {
    let at: Vec<V3> = (0..8).map(|q| std::array::from_fn(|a| c[a] + (if q >> a & 1 == 1 { SEAM } else { -SEAM } + [1e-6, 1.618e-6, 2.718e-6][a]) * lat.s)).collect();
    let shape = lat.tape_around(ctx, c, (SEAM + 1e-5) * lat.s);
    let mut f = Vec::new();
    eval_points(&shape, ctx, &at, &mut f);
    f.iter().all(|&v| v < 0.0)
}

fn world_plane(g: &[f64; 4], at: V3) -> Option<[f64; 4]> {
    unit_plane(g).map(|(n, d)| [n[0], n[1], n[2], v3::dot(n, at) + d])
}

pub(super) fn plane_at_on(shape: &Tape, lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Option<SampleTangent> {
    let p = lat.centre(k);
    let (share, g, near) = tangent_near(shape, ctx, &[p], 4.0 * lat.s);
    let (mut n, d) = unit_plane(&g[0])?;
    let z = v3::add(p, v3::scale(n, d));
    if d.abs() < lat.s
        && let Some(nz) = unit_normal(&eval::eval_grads(shape, ctx, &[z])[0])
    {
        n = nz;
    }
    Some(SampleTangent { plane: [n[0], n[1], n[2], v3::dot(n, z)], share: share[0], g: g[0], near: !near.is_empty() })
}

#[cfg(test)]
pub(super) fn plane_at(lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Option<SampleTangent> {
    let p = lat.centre(k);
    let shape = lat.tape_around(ctx, p, 2.0 * lat.s);
    plane_at_on(&shape, lat, ctx, k)
}

#[cfg(test)]
pub(super) fn region_at(lat: &Lattice, ctx: &Ctx, k: [i64; 3], t: SampleTangent) -> Region {
    let p = lat.centre(k);
    let shape = lat.tape_around(ctx, p, 3.0 * lat.s);
    region_at_on(&shape, || RefTape::Owned(shape.clone()), lat, ctx, k, t)
}

pub(super) fn region_at_on<'t>(shape: &Tape, wide: impl FnOnce() -> RefTape<'t>, lat: &Lattice, ctx: &Ctx, k: [i64; 3], t: SampleTangent) -> Region {
    let p = lat.centre(k);
    let smooth = is_smooth_tape(shape);
    let (mut r, read) = if smooth {
        let (o, off) = t.share;
        let mut planes = vec![t.plane];
        if o > 0.0 && o < 1.0 {
            let q = v3::add(p, off);
            let g = eval::eval_grads(shape, ctx, &[q])[0];
            planes.extend((g[0] > 0.0).then(|| world_plane(&g, q)).flatten());
        }
        let own = world_plane(&t.g, p);
        (Region { planes, any: false, tangent: Some(own.unwrap_or(t.plane)), trusted: true, band: OWN * lat.s, whole: false }, Vec::new())
    } else {
        let near: &[usize] = if t.near { &[0] } else { &[] };
        let (share, faces, read) = region_faces_from_tangent(shape, ctx, &[p], 4.0 * lat.s / K as f64, vec![t.share], &[t.g], near, true, true);
        let (o, off) = share[0];
        let several_planes: Option<Vec<[f64; 4]>> = if faces[0].planes.len() > 1 { faces[0].planes.iter().map(|g| world_plane(g, p)).collect() } else { None };
        let r = if let Some(planes) = several_planes {
            Region { planes, any: faces[0].any, tangent: None, trusted: true, band: OWN * lat.s, whole: false }
        } else {
            let mut planes = vec![t.plane];
            if o > 0.0 && o < 1.0 {
                let q = v3::add(p, off);
                let g = eval::eval_grads(shape, ctx, &[q])[0];
                planes.extend((g[0] > 0.0).then(|| world_plane(&g, q)).flatten());
            }
            let own = (faces[0].planes.len() == 1).then(|| world_plane(&faces[0].planes[0], p)).flatten();
            Region { planes, any: false, tangent: Some(own.unwrap_or(t.plane)), trusted: true, band: OWN * lat.s, whole: false }
        };
        (r, read)
    };
    let tol = OWN * lat.s;
    let (placed, any) = (r.placed(), r.any);
    let at: [V3; 16] = std::array::from_fn(|q| v3::add(p, read_offset(q, lat.s)));
    // Interior sample far from the surface: one interval-grad check proves all 16 points are
    // strictly inside and their projected faces lie more than `lat.s` from `p`, skipping 16 eval_grads.
    if !t.near && read.len() != 16 {
        let pad = (0.5 + 3e-6) * lat.s;
        let b16 = p.map(|v| interval::I::new(v - pad, v + pad));
        let ig = eval::eval_interval_grad(shape, ctx, b16);
        let lip = interval::lipschitz(&ig);
        if ig.v.hi < 0.0 && lip.is_finite() && -ig.v.hi > 2.6 * lat.s * lip {
            r.trusted = true;
            r.band = FLAT * lat.s;
            r.whole = (r.planes.len() == 1 || r.any) && r.band <= GENTLE * lat.s * (1.0 + 1e-9);
            return r;
        }
    }
    let within: [bool; 16] = std::array::from_fn(|q| beyond_planes(&placed, any, at[q]) < -tol);
    let read = if read.len() == 16 { read } else { eval::eval_grads(shape, ctx, &at) };
    let reads = (0..16).filter(|&q| within[q]).all(|q| read[q][0] <= 0.0 || unit_plane(&read[q]).is_some_and(|(_, d)| -d <= tol));
    let face = |q: usize, g: &[f64; 4]| -> Option<(V3, Option<V3>)> {
        match unit_plane(g) {
            Some((out, d)) => Some((v3::add(at[q], v3::scale(out, d)), Some(out))),
            None => (g[0] == 0.0).then_some((at[q], None)),
        }
    };
    let deep = |x: V3| (0..3).all(|a| (x[a] - p[a]).abs() <= 0.5 * lat.s) && beyond_planes(&placed, any, x) < -tol;
    let faces = || {
        let found: Vec<usize> = (0..16).filter(|&q| face(q, &read[q]).is_some_and(|f| deep(f.0))).collect();
        if found.is_empty() {
            return true;
        }
        let wide_shape = wide();
        let g = tangent_near(&wide_shape, ctx, &found.iter().map(|&q| at[q]).collect::<Vec<V3>>(), 4.0 * lat.s).1;
        let still: Vec<(V3, Option<V3>)> = found.iter().zip(&g).filter_map(|(&q, g)| face(q, g)).filter(|f| deep(f.0)).collect();
        let past: Vec<V3> = still.iter().filter_map(|(x, out)| out.map(|out| v3::add(*x, v3::scale(out, SEAM * lat.s)))).collect();
        let mut f = Vec::new();
        eval_points(shape, ctx, &past, &mut f);
        past.len() == still.len() && f.iter().all(|&v| v <= 0.0)
    };
    r.trusted = reads && faces();
    // A face of radius R read a across from where it meets a plane lies a^2 / 2R past it,
    // turned a / R: off = a sin(turn) / 2.
    let near = |x: V3| (0..3).all(|a| (x[a] - p[a]).abs() <= lat.s);
    let mut curve = 0.0f64;
    r.whole = r.trusted && (r.planes.len() == 1 || r.any);
    for (x, out) in (0..16).filter_map(|q| face(q, &read[q])).filter(|f| near(f.0)) {
        let (Some(out), Some((_, pl))) = (out, r.nearest(x)) else { continue };
        let n = [pl[0], pl[1], pl[2]];
        let sin = v3::norm(v3::cross(n, out));
        let off = beyond_planes(&placed, any, x);
        if sin <= CURVE_TURN && v3::dot(n, out) >= 0.0 {
            if off <= CURVE_FROM * lat.s * sin {
                curve = curve.max(off);
            }
        } else if off < -1e-6 * lat.s {
            r.whole = false;
        }
    }
    r.band = (CURVE_ON * curve).clamp(FLAT * lat.s, OWN * lat.s);
    r.whole &= r.band <= GENTLE * lat.s * (1.0 + 1e-9);
    r
}

/// Whether all sublevel sets on a box are convex. Track the same property for
/// superlevels so negation can reverse it. A monotone scalar transform preserves
/// convex level sets even across its rounding plateaus. Max intersects sublevels.
pub(super) fn convex_sublevel(tape: &Tape, ctx: &Ctx, bx: [interval::I; 3]) -> bool {
    let values = eval::eval_interval_every(tape, ctx, bx);
    values[tape.len() - 1].hi < 0.0 || level_sets(tape, &values)[tape.len() - 1].0
}

/// Whether the material strictly inside `bx`, where the field is below zero, is one convex piece
/// or none. As `convex_sublevel`, but at zero alone: a min one side of which is nowhere below zero
/// in the box is its other side there, so a foil's root against the face of the material beside
/// the box is the foil's alone.
pub(crate) fn convex_below(tape: &Tape, ctx: &Ctx, bx: [interval::I; 3]) -> bool {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let values = eval::eval_interval_every(tape, ctx, bx);
    let shape = level_sets(tape, &values);
    let fixed = |j: usize| values[j].is_finite() && values[j].lo == values[j].hi;
    // Each entry asks whether `{node < t}` (`under`) or `{node > t}` is convex in the box for
    // every real threshold `t` in the outward-rounded interval `level`; the set asked is convex
    // when every entry is.
    let mut asked = vec![(tape.len() - 1, interval::I::point(0.0), true)];
    let mut steps = 0usize;
    while let Some((i, level, under)) = asked.pop() {
        steps += 1;
        if steps > 4096 {
            return false;
        }
        let v = values[i];
        if !v.is_finite() || !level.is_finite() {
            return false;
        }
        // None of the box, or all of it, for every real threshold in `level`.
        if under && (v.lo >= level.hi || v.hi < level.lo) || !under && (v.hi <= level.lo || v.lo > level.hi) {
            continue;
        }
        let ins = &tape.ssa[i];
        let (args, n) = ins.args();
        if args[..n].iter().any(|&j| !values[j as usize].is_finite()) {
            return false;
        }
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz => asked.push((a, level, under)),
            Op::Un(UnOp::Neg) => asked.push((a, -level, !under)),
            // A union is its one side where the other is nowhere in the box; an intersection needs both.
            Op::Bin(BinOp::Min) if under && values[a].lo >= level.hi => asked.push((b, level, under)),
            Op::Bin(BinOp::Min) if under && values[b].lo >= level.hi => asked.push((a, level, under)),
            Op::Bin(BinOp::Max) if !under && values[a].hi <= level.lo => asked.push((b, level, under)),
            Op::Bin(BinOp::Max) if !under && values[b].hi <= level.lo => asked.push((a, level, under)),
            Op::Bin(BinOp::Max) if under => asked.extend([(a, level, under), (b, level, under)]),
            // The distance outside a corner is below a threshold no more than zero where both
            // its sides are: above zero wherever both are, else the greater of them.
            Op::Bin(BinOp::Emax) if under && level.hi <= 0.0 => asked.extend([(a, level, under), (b, level, under)]),
            Op::Bin(BinOp::Min) if !under => asked.extend([(a, level, under), (b, level, under)]),
            Op::Bin(BinOp::Add) if fixed(b) => asked.push((a, interval::sub_o(level, values[b]), under)),
            Op::Bin(BinOp::Add) if fixed(a) => asked.push((b, interval::sub_o(level, values[a]), under)),
            Op::Bin(BinOp::Sub) if fixed(b) => asked.push((a, interval::add_o(level, values[b]), under)),
            Op::Bin(BinOp::Sub) if fixed(a) => asked.push((b, interval::sub_o(values[a], level), !under)),
            Op::Bin(BinOp::Mul) if fixed(b) && values[b].lo != 0.0 => asked.push((a, interval::bin(BinOp::Div, level, values[b]).0, under == (values[b].lo > 0.0))),
            Op::Bin(BinOp::Mul) if fixed(a) && values[a].lo != 0.0 => asked.push((b, interval::bin(BinOp::Div, level, values[a]).0, under == (values[a].lo > 0.0))),
            Op::Bin(BinOp::Div) if fixed(b) && values[b].lo != 0.0 => asked.push((a, interval::mul_o(level, values[b]), under == (values[b].lo > 0.0))),
            _ if if under { shape[i].0 } else { shape[i].1 } => {}
            _ => return false,
        }
    }
    true
}

/// Whether each node's sublevel and superlevel sets are all convex on the box its `values` bound.
/// Besides, which nodes are the same everywhere (a constant known only within bounds, as a turn's
/// cosine), affine (as a turned plane's distance), or convex functions (as the exact distance
/// outside a corner, `Emax`, of convex sides): an affine node's level sets are half-spaces and a
/// convex one's sublevel sets convex, their faces moved by rounding no more than a monotone
/// transform's plateaus move them.
pub(super) fn level_sets(tape: &Tape, values: &[interval::I]) -> Vec<(bool, bool)> {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let mut shape = vec![(false, false); tape.len()];
    let (mut uniform, mut affine, mut convex) = (vec![false; tape.len()], vec![false; tape.len()], vec![false; tape.len()]);
    for (i, ins) in tape.ssa.iter().enumerate() {
        let fixed = |j: usize| values[j].is_finite() && values[j].lo == values[j].hi;
        if fixed(i) || matches!(ins.op, Op::Var(_) | Op::Const(_)) {
            shape[i] = (true, true);
            uniform[i] = !matches!(ins.op, Op::Var(_));
            affine[i] = true;
            convex[i] = true;
            continue;
        }
        let (args, n) = ins.args();
        if !values[i].is_finite() || args[..n].iter().any(|&j| !values[j as usize].is_finite()) {
            continue;
        }
        let (a, b) = (ins.a as usize, ins.b as usize);
        let flip = |(lo, hi)| (hi, lo);
        let scaled = |j: usize, k: f64| if k < 0.0 { flip(shape[j]) } else { shape[j] };
        shape[i] = match ins.op {
            Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz | Op::Un(UnOp::Sqrt | UnOp::Floor | UnOp::Rad | UnOp::Deg) => shape[a],
            Op::Un(UnOp::Neg) => flip(shape[a]),
            Op::Un(UnOp::Abs | UnOp::Square) => {
                if values[a].lo >= 0.0 {
                    shape[a]
                } else if values[a].hi <= 0.0 {
                    flip(shape[a])
                } else {
                    (shape[a].0 && shape[a].1, false)
                }
            }
            Op::Bin(BinOp::Min) if values[a].hi <= values[b].lo => shape[a],
            Op::Bin(BinOp::Min) if values[b].hi <= values[a].lo => shape[b],
            Op::Bin(BinOp::Max) if values[a].lo >= values[b].hi => shape[a],
            Op::Bin(BinOp::Max) if values[b].lo >= values[a].hi => shape[b],
            // The distance outside a corner is its greater side where the lesser is nowhere above zero.
            Op::Bin(BinOp::Emax) if values[b].hi <= 0.0 && values[a].lo >= values[b].hi => shape[a],
            Op::Bin(BinOp::Emax) if values[a].hi <= 0.0 && values[b].lo >= values[a].hi => shape[b],
            Op::Bin(BinOp::Max) => (shape[a].0 && shape[b].0, false),
            Op::Bin(BinOp::Min) => (false, shape[a].1 && shape[b].1),
            Op::Bin(BinOp::Add | BinOp::Sub) if fixed(b) => shape[a],
            Op::Bin(BinOp::Add) if fixed(a) => shape[b],
            Op::Bin(BinOp::Sub) if fixed(a) => flip(shape[b]),
            Op::Bin(BinOp::Mul | BinOp::Div) if fixed(b) => scaled(a, values[b].lo),
            Op::Bin(BinOp::Mul) if fixed(a) => scaled(b, values[a].lo),
            _ => (false, false),
        };
        let at_least = |j: usize, k: f64| values[j].lo >= k;
        uniform[i] = matches!(ins.op, Op::Un(_) | Op::Bin(_) | Op::Within(_)) && args[..n].iter().all(|&j| uniform[j as usize]);
        affine[i] = uniform[i]
            || match ins.op {
                Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Un(UnOp::Neg | UnOp::Rad | UnOp::Deg) => affine[a],
                Op::Bin(BinOp::Add | BinOp::Sub) => affine[a] && affine[b],
                Op::Bin(BinOp::Mul) => affine[a] && uniform[b] || uniform[a] && affine[b],
                Op::Bin(BinOp::Div) => affine[a] && uniform[b] && (values[b].lo > 0.0 || values[b].hi < 0.0),
                _ => false,
            };
        convex[i] = affine[i]
            || match ins.op {
                Op::Tag(_) | Op::Real | Op::Lipschitz => convex[a],
                // Nondecreasing where its argument lies, or of an affine one.
                Op::Un(UnOp::Abs | UnOp::Square) => affine[a] || convex[a] && at_least(a, 0.0),
                // The distance to the quadrant where both are below zero is convex and grows with each.
                Op::Bin(BinOp::Max | BinOp::Emax | BinOp::Add) => convex[a] && convex[b],
                Op::Bin(BinOp::Min) if values[a].hi <= values[b].lo => convex[a],
                Op::Bin(BinOp::Min) if values[b].hi <= values[a].lo => convex[b],
                Op::Bin(BinOp::Sub) => convex[a] && affine[b],
                Op::Bin(BinOp::Mul) => convex[a] && uniform[b] && at_least(b, 0.0) || uniform[a] && at_least(a, 0.0) && convex[b],
                Op::Bin(BinOp::Div) => convex[a] && uniform[b] && values[b].lo > 0.0,
                _ => false,
            };
        if affine[i] {
            shape[i] = (true, true);
        } else if convex[i] {
            shape[i].0 = true;
        }
    }
    shape
}

/// `eps` is a length, not a field value: a field need not be a distance. Fails closed.
pub(super) fn segment_in_material(shape: &Tape, ctx: &Ctx, a: V3, b: V3, eps: f64) -> bool {
    let mut stack = vec![(a, b)];
    let mut evals = 0usize;
    while let Some((p, q)) = stack.pop() {
        evals += 1;
        if evals > 256 {
            return false;
        }
        let bx: [interval::I; 3] = std::array::from_fn(|k| interval::I::new(p[k].min(q[k]), p[k].max(q[k])));
        let r = eval_interval(shape, ctx, bx, None);
        if r.hi <= 0.0 {
            continue;
        }
        if r.lo > 0.0 {
            return false;
        }
        if v3::norm(v3::sub(q, p)) <= eps {
            continue;
        }
        let mid: V3 = std::array::from_fn(|k| 0.5 * (p[k] + q[k]));
        if eval::eval_point(shape, ctx, mid) > 0.0 {
            return false;
        }
        stack.push((p, mid));
        stack.push((mid, q));
    }
    true
}

pub(super) fn anchors(lat: &Lattice, ctx: &Ctx, c: V3, region: Option<&Region>) -> Vec<V3> {
    let feet = region.map_or(Vec::new(), |r| r.feet(c, JOIN_IN * lat.s, lat.s));
    let normals: Vec<V3> = region.map_or(Vec::new(), |r| r.placed().iter().map(|p| [p[0], p[1], p[2]]).collect());
    let mut at = vec![c];
    at.extend(&feet);
    let shape = lat.tape_around(ctx, c, 2.0 * lat.s);
    let read = eval::eval_grads(&shape, ctx, &at);
    let stands = |g: &[f64; 4]| unit_normal(g).is_some_and(|u| normals.iter().any(|n| v3::dot(*n, u) >= ALONG));
    at.iter().zip(&read).enumerate().filter(|(i, (_, g))| g[0] <= 0.0 && (*i == 0 || stands(g))).map(|(_, (&x, _))| x).collect()
}

const SEAM: f64 = 1.0 / 64.0;

const ALONG: f64 = 0.95;

pub(super) fn joined(lat: &Lattice, ctx: &Ctx, near: &Near, g: [i64; 3], x: V3) -> bool {
    let inside = near.anchors_beside(lat, ctx, g);
    let eps = 1e-9 * lat.s;
    let straight = |x: V3| {
        let mut by: Vec<(f64, V3)> = inside.iter().map(|&c| (v3::norm(v3::sub(c, x)), c)).collect();
        by.sort_by(|a, b| a.0.total_cmp(&b.0));
        by.iter().take(4).any(|&(_, t)| {
            let bx: [interval::I; 3] = std::array::from_fn(|k| interval::I::new(x[k].min(t[k]), x[k].max(t[k])));
            segment_in_material(&lat.tape_over(ctx, &bx), ctx, x, t, eps)
        })
    };
    if straight(x) {
        return true;
    }
    let steps: Vec<V3> = [0.125, 0.25, 0.5]
        .iter()
        .flat_map(|&r| {
            (0..27).filter(|&n| n != 13).map(move |n: i32| {
                let d = [(n % 3 - 1) as f64, (n / 3 % 3 - 1) as f64, (n / 9 - 1) as f64];
                v3::add(x, v3::scale(d, r * lat.s / v3::norm(d)))
            })
        })
        .collect();
    let step_shape = lat.tape_around(ctx, x, 0.5 * lat.s);
    let mut f = Vec::new();
    eval_points(&step_shape, ctx, &steps, &mut f);
    steps.iter().zip(&f).filter(|(_, f)| **f <= 0.0).any(|(&y, _)| segment_in_material(&step_shape, ctx, x, y, eps) && straight(y))
}

const JOIN_IN: f64 = 1.0 / 32.0;

pub(super) fn box_of(lat: &Lattice, near: &Near, b: &[interval::I; 3]) -> Result<[i64; 3], [Option<f64>; 3]> {
    let mut g = [0i64; 3];
    let mut cuts = [None; 3];
    let mut all_in = true;
    for a in 0..3 {
        let e = near.edges(lat, a);
        if let Some(k) = (0..4).find(|&k| b[a].lo >= e[k] && b[a].hi <= e[k + 1]) {
            g[a] = near.base[a] + 4 + k as i64;
        } else {
            all_in = false;
            cuts[a] = (1..4).map(|k| e[k]).find(|&m| b[a].lo < m && m < b[a].hi).or_else(|| {
                let mid = b[a].mid();
                (b[a].lo < mid && mid < b[a].hi).then_some(mid)
            });
        }
    }
    if all_in { Ok(g) } else { Err(cuts) }
}

pub(super) fn walk(tape: &Tape, ctx: &Ctx, b: [interval::I; 3], floor: f64, lat: &Lattice, near: &Near, known: Option<[i64; 3]>) -> Option<V3> {
    walk_checked(tape, ctx, b, floor, lat, near, known, false)
}

pub(super) fn walk_checked(tape: &Tape, ctx: &Ctx, b: [interval::I; 3], floor: f64, lat: &Lattice, near: &Near, known: Option<[i64; 3]>, prechecked: bool) -> Option<V3> {
    let w: V3 = std::array::from_fn(|a| b[a].hi - b[a].lo);
    let c: V3 = std::array::from_fn(|a| b[a].mid());
    let can_split = |a: usize, fl: f64| w[a] > fl * (1.0 + 1e-9) && b[a].lo < c[a] && c[a] < b[a].hi;
    let split = |fl: f64| -> Option<V3> {
        let halves =
            |a: usize| -> ([interval::I; 2], usize) { if !can_split(a, fl) { ([b[a], b[a]], 1) } else { ([interval::I::new(b[a].lo, c[a]), interval::I::new(c[a], b[a].hi)], 2) } };
        let ((h0, n0), (h1, n1), (h2, n2)) = (halves(0), halves(1), halves(2));
        h0[..n0].iter().find_map(|x| h1[..n1].iter().find_map(|y| h2[..n2].iter().find_map(|z| walk(tape, ctx, [*x, *y, *z], floor, lat, near, known))))
    };
    let t = tape_for(tape, lat.shape, &near.cell, &b);
    let g = match known {
        Some(g) => g,
        None => match box_of(lat, near, &b) {
            Ok(g) => g,
            Err(cuts) if cuts.iter().any(Option::is_some) => {
                let edges: [[f64; 5]; 3] = std::array::from_fn(|a| near.edges(lat, a));
                let ks = |a: usize| (0..4).filter(move |&k| edges[a][k + 1] >= b[a].lo && edges[a][k] <= b[a].hi);
                let seen = ks(0).any(|k0| ks(1).any(|k1| ks(2).any(|k2| near.seen([near.base[0] + 4 + k0 as i64, near.base[1] + 4 + k1 as i64, near.base[2] + 4 + k2 as i64]))));
                if !seen && eval_interval_sign(t, ctx, b).lo > 0.0 {
                    return None;
                }
                let pieces = |a: usize| -> ([interval::I; 2], usize) {
                    match cuts[a] {
                        Some(m) => ([interval::I::new(b[a].lo, m), interval::I::new(m, b[a].hi)], 2),
                        None => ([b[a], b[a]], 1),
                    }
                };
                let ((h0, n0), (h1, n1), (h2, n2)) = (pieces(0), pieces(1), pieces(2));
                return h0[..n0].iter().find_map(|x| h1[..n1].iter().find_map(|y| h2[..n2].iter().find_map(|z| walk(tape, ctx, [*x, *y, *z], floor, lat, near, None))));
            }
            Err(_) => {
                let r = eval_interval_sign(t, ctx, b);
                if r.lo > 0.0 || touched(t, lat.shape, lat.local, &near.cell, ctx, &b, r) {
                    return None;
                }
                return near.lose(c).then_some(c);
            }
        },
    };
    let mine = if near.seen(g) {
        Some(near.past(lat, tape, ctx, g)?)
    } else if near.whole(lat, tape, ctx, g) == Some(false) {
        return None;
    } else {
        None
    };
    let past = |x: &V3| mine.as_ref().is_none_or(|m| m.past(x));
    let beside = mine.is_some() || near.beside(g).next().is_some();
    let mut corners = [[0.0; 3]; 8];
    let mut n_corners = 0usize;
    if beside {
        let x_n = if b[0].lo < b[0].hi { 2 } else { 1 };
        let y_n = if b[1].lo < b[1].hi { 2 } else { 1 };
        let z_n = if b[2].lo < b[2].hi { 2 } else { 1 };
        let xs = [b[0].lo, b[0].hi];
        let ys = [b[1].lo, b[1].hi];
        let zs = [b[2].lo, b[2].hi];
        for &z in &zs[..z_n] {
            for &y in &ys[..y_n] {
                for &x in &xs[..x_n] {
                    corners[n_corners] = [x, y, z];
                    n_corners += 1;
                }
            }
        }
    }
    let corners = &corners[..n_corners];
    if beside && !corners.iter().any(past) {
        return None;
    }
    if !prechecked {
        let bmin = near.min_box(&b);
        let rmin = eval_interval_sign(t, ctx, bmin);
        if rmin.lo > 0.0 {
            return None;
        }
        let r = if bmin == b { rmin } else { eval_interval_sign(t, ctx, b) };
        if r.lo > 0.0 || touched(t, lat.shape, lat.local, &near.cell, ctx, &b, r) || flush_mouth_air_hint(t, lat.shape, lat.local, &near.cell, ctx, &b, r, near.can_flush_mouth) {
            return None;
        }
    }
    let tol = OWN * lat.s;
    let empty = |q: &[interval::I; 3]| mine.as_ref().is_some_and(|m| m.empty(tape_for(tape, lat.shape, &near.cell, q), ctx, q));
    if beside && (empty(&b) || near.own(lat, ctx, g, corners) || (mine.is_none() && near.own_clear(lat, tape, ctx, g, &b))) {
        return None;
    }
    let deep_empty = |q: &[interval::I; 3]| empty(q) || (mine.is_none() && near.own_clear(lat, tape, ctx, g, q));
    let band = |x: &V3| !past(x) || beside && near.own(lat, ctx, g, &[*x]);
    let counted = |x: V3| near.placing(lat, ctx, g).places(x, lat.s) || !near.unplaced(lat, ctx);
    let thin = |xs: &[V3]| {
        let thick = thick((t, near.cell), lat.shape, lat.local, ctx, xs, THICK * lat.s);
        near.joined.borrow_mut().extend(xs.iter().zip(thick).filter(|x| !x.1).map(|x| *x.0));
    };
    let lost = |x: V3| {
        if band(&x) {
            return false;
        }
        let own = beside && counted(x) && joined(lat, ctx, near, g, x);
        if own {
            thin(&[x]);
        }
        !own && near.lose(x)
    };
    let fl = if beside { floor } else { floor / 4.0 };
    if !(0..3).any(|a| can_split(a, fl)) {
        let pts = points(&b, 4);
        let mut v = Vec::new();
        eval_points(t, ctx, &pts, &mut v);
        if !beside {
            let x = pts.iter().zip(&v).find(|&(_, &v)| v <= 0.0).map_or(c, |(x, _)| *x);
            return near.lose(x).then_some(x);
        }
        let read: Vec<V3> = pts.iter().zip(&v).filter(|&(x, &v)| v <= 0.0 && !band(x)).map(|(x, _)| *x).collect();
        let lose = |x: V3| near.lose(x);
        let deep = Deep {
            tape,
            full: lat.shape,
            local: lat.local,
            cell: near.cell,
            mono_dir: near.mono_dir,
            can_flush_mouth: near.can_flush_mouth,
            ctx,
            floor: floor / DEEP,
            tol,
            empty: &deep_empty,
            band: &band,
            counted: &counted,
            lost: &lost,
            lose: &lose,
            thin: &thin,
        };
        return match deep.sort(&read, None, false) {
            Err(x) => Some(x),
            Ok((true, anchor)) => deep.split(&b, anchor),
            Ok((false, anchor)) => {
                // `b` was already checked for interval/touched/empty/corners and `points(&b, 4)` had no
                // solid points outside `band`: only check `c` (missed by the 4x4 grid) and Lipschitz before splitting.
                let vc = eval::eval_point(t, ctx, c);
                if vc <= 0.0 && !band(&c) && lost(c) {
                    Some(c)
                } else {
                    let bottom = !(0..3).any(|a| w[a] > deep.floor * (1.0 + 1e-9) && b[a].lo < c[a] && c[a] < b[a].hi);
                    if bottom {
                        return None;
                    }
                    let v_min = v.iter().copied().fold(f64::INFINITY, f64::min);
                    if vc > 0.0 || v_min > 0.0 {
                        let g_b = eval::eval_interval_grad(t, ctx, b);
                        if vc > 0.0 && vc >= interval::lipschitz(&g_b) * 0.5 * interval::norm(w) {
                            return None;
                        }
                        if v_min > 0.0 && g_b.d.iter().all(|d| d.lo.is_finite() && d.hi.is_finite()) {
                            let sub_bound = interval::mul_up(0.125_000_000_001, interval::sum_up((0..3).map(|a| interval::mul_up(interval::mag(g_b.d[a]), w[a]))));
                            if v_min > sub_bound {
                                return None;
                            }
                            return deep.split_pruned(&b, anchor, &v, sub_bound);
                        }
                    }
                    deep.split(&b, anchor)
                }
            }
        };
    }
    let vc = eval::eval_point(t, ctx, c);
    if vc <= 0.0 && lost(c) {
        return Some(c);
    }
    if vc > 0.0 && vc >= interval::lipschitz(&eval::eval_interval_grad(t, ctx, b)) * 0.5 * interval::norm(w) {
        return None;
    }
    split(fl)
}

pub(super) fn tape_for<'a>(tape: &'a Tape, full: &'a Tape, within: &[interval::I; 3], b: &[interval::I; 3]) -> &'a Tape {
    if (0..3).all(|a| b[a].lo >= within[a].lo && b[a].hi <= within[a].hi) { tape } else { full }
}

/// Bounds may dip below 0 by rounding alone (root-of-squares fields read -1e-17 at a face).
/// The grown box must be read on `full` once it leaves `within`, else a leap to air is missed.
pub(super) fn touched(tape: &Tape, full: &Tape, local: Option<&crate::octree::Local>, within: &[interval::I; 3], ctx: &Ctx, b: &[interval::I; 3], r: interval::I) -> bool {
    touched_with(tape, full, local, within, ctx, b, r, None)
}

pub(super) fn touched_with(
    tape: &Tape,
    full: &Tape,
    local: Option<&crate::octree::Local>,
    within: &[interval::I; 3],
    ctx: &Ctx,
    b: &[interval::I; 3],
    r: interval::I,
    max_step: Option<f64>,
) -> bool {
    use interval::I;
    let span = r.hi - r.lo;
    if !(r.lo <= 0.0 && span.is_finite() && r.lo >= -1e-9 * span) {
        return false;
    }
    (0..3).any(|a| {
        let e = 1e-9 * max_step.map_or(b[a].hi - b[a].lo, |s| (b[a].hi - b[a].lo).min(s));
        if !(e > 0.0 && e.is_finite()) {
            return false;
        }
        [true, false].into_iter().any(|low| {
            let (mut grown, mut q) = (*b, *b);
            if low {
                grown[a] = I::new(b[a].lo - e, b[a].hi);
                q[a] = I::new(b[a].lo + e, b[a].hi);
            } else {
                grown[a] = I::new(b[a].lo, b[a].hi + e);
                q[a] = I::new(b[a].lo, b[a].hi - e);
            }
            let moved = grown[a].is_finite() && (grown[a].lo < b[a].lo || grown[a].hi > b[a].hi);
            if !(moved && (q[a].lo > b[a].lo || q[a].hi < b[a].hi)) || eval_interval_sign(tape, ctx, q).lo <= 0.0 {
                return false;
            }
            let grown_local = if (0..3).all(|k| grown[k].lo >= within[k].lo && grown[k].hi <= within[k].hi) { None } else { local.map(|l| l.tape_over(&grown)) };
            let gt: &Tape = grown_local.as_deref().unwrap_or_else(|| tape_for(tape, full, within, &grown));
            let g = eval::eval_interval_grad(gt, ctx, grown);
            let slope = if low { g.d[a].lo >= 0.0 } else { g.d[a].hi <= 0.0 };
            g.d.iter().all(|d| d.is_finite()) && slope
        })
    })
}

/// A cut ending flush with a part's face (e.g. a hole as tall as its plate or a slit flush with a
/// face) reads 0 on the shared plane and > 0 on both sides. Plain intervals over a box touching or
/// straddling that plane read `r.lo <= 0`, and `touched` fails because the gradient reverses across
/// the crease. Prove the box is air only when:
/// - every point has `f >= 0` (including the cut itself, at any field scale), AND
/// - `tape.zeros_thin` proves `{f == 0}` has zero 3D volume (rejecting zero-level solids such as
///   `sqrt(max(0, box))`).
///
/// Even a partially coincident slice may touch a real face. Thicken it along each flat
/// axis into a tiny 3D slab so a slice lying on a real solid face or thin skin is never cleared.
/// Conservative check whether `tape` has at least two faces (same op classification as
/// `ink_core::sign::faces`) whose interval bounds cross zero over `cell`. When false,
/// `none_inside_where_faces_meet` is guaranteed false for every sub-box `b3 ⊆ cell`.
pub(super) fn can_flush_mouth_in_cell(tape: &Tape, ctx: &Ctx, cell: [interval::I; 3]) -> bool {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let ssa = &tape.ssa;
    let Some(root) = ssa.len().checked_sub(1) else { return false };
    let mut ways = vec![0u8; ssa.len()];
    ways[root] = 1;
    let mut faces: Vec<usize> = Vec::new();
    for (i, ins) in ssa.iter().enumerate().rev() {
        let way = ways[i];
        if way == 0 {
            continue;
        }
        match ins.op {
            Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) => {
                ways[ins.a as usize] |= way;
                ways[ins.b as usize] |= way;
            }
            Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read => ways[ins.a as usize] |= way,
            Op::Un(UnOp::Neg) => ways[ins.a as usize] |= ((way & 1) << 1) | ((way & 2) >> 1),
            Op::Const(_) => {}
            _ => {
                if way & 1 != 0 {
                    faces.push(i);
                }
                if way & 2 != 0 {
                    faces.push(i);
                }
            }
        }
    }
    if faces.len() < 2 {
        return false;
    }
    let vals = eval::eval_interval_every(tape, ctx, cell);
    let mut crossing = 0usize;
    for f in faces {
        let v = vals[f];
        if !v.is_finite() || (v.lo <= 0.0 && 0.0 <= v.hi) {
            crossing += 1;
            if crossing >= 2 {
                return true;
            }
        }
    }
    false
}

pub(super) fn flush_mouth_air(tape: &Tape, full: &Tape, local: Option<&crate::octree::Local>, within: &[interval::I; 3], ctx: &Ctx, b: &[interval::I; 3], r: interval::I) -> bool {
    flush_mouth_air_hint(tape, full, local, within, ctx, b, r, true)
}

pub(super) fn flush_mouth_air_hint(
    tape: &Tape,
    full: &Tape,
    local: Option<&crate::octree::Local>,
    within: &[interval::I; 3],
    ctx: &Ctx,
    b: &[interval::I; 3],
    r: interval::I,
    can_flush_in_cell: bool,
) -> bool {
    use interval::I;
    if r.hi < 0.0 || !b.iter().all(|x| x.is_finite()) {
        return false;
    }
    let flat = b.iter().any(|x| x.lo == x.hi);
    if flat {
        let span = b.iter().fold(0.0f64, |m, x| m.max(x.hi - x.lo));
        let scale = b.iter().fold(1.0f64, |m, x| m.max(x.lo.abs()).max(x.hi.abs()));
        let e = (1e-6 * span).max(1e-9 * scale);
        if !(e > 0.0 && e.is_finite()) {
            return false;
        }
        let b3: [I; 3] = std::array::from_fn(|a| if b[a].lo == b[a].hi { I::new(b[a].lo - e, b[a].hi + e) } else { b[a] });
        if !b3.iter().all(|x| x.is_finite() && x.lo < x.hi) {
            return false;
        }
        let in_within = (0..3).all(|k| b3[k].lo >= within[k].lo && b3[k].hi <= within[k].hi);
        // If `r.lo < 0.0` and `b3 ⊆ within`, `r3.lo <= r.lo < 0.0`, so `flush_mouth_air_3d` can
        // only succeed via `none_inside_where_faces_meet`, which needs >= 2 zero-crossing faces.
        if r.lo < 0.0 && in_within && !can_flush_in_cell {
            return false;
        }
        // Any point in `b` lies in `b3`: refute before thickening/interval-evaluating `b3`.
        let mid: V3 = std::array::from_fn(|a| b[a].mid());
        if eval::eval_point(tape, ctx, mid) < 0.0 {
            return false;
        }
        let mut bc = [[0.0; 3]; 4];
        let mut nbc = 0usize;
        let xs = [b[0].lo, b[0].hi];
        let ys = [b[1].lo, b[1].hi];
        let zs = [b[2].lo, b[2].hi];
        let xn = if b[0].lo < b[0].hi { 2 } else { 1 };
        let yn = if b[1].lo < b[1].hi { 2 } else { 1 };
        let zn = if b[2].lo < b[2].hi { 2 } else { 1 };
        if xn * yn * zn <= 4 {
            for &z in &zs[..zn] {
                for &y in &ys[..yn] {
                    for &x in &xs[..xn] {
                        bc[nbc] = [x, y, z];
                        nbc += 1;
                    }
                }
            }
            for &p in &bc[..nbc] {
                if eval::eval_point(tape, ctx, p) < 0.0 {
                    return false;
                }
            }
        }
        let grown_local = if in_within { None } else { local.map(|l| l.tape_over(&b3)) };
        let t3: &Tape = grown_local.as_deref().unwrap_or_else(|| tape_for(tape, full, within, &b3));
        let r3 = eval_interval_sign(t3, ctx, b3);
        return r3.hi > 0.0 && flush_mouth_air_3d(t3, ctx, b3, r3);
    }
    if r.lo < 0.0 && !can_flush_in_cell && (0..3).all(|k| b[k].lo >= within[k].lo && b[k].hi <= within[k].hi) {
        return false;
    }
    let mid: V3 = std::array::from_fn(|a| b[a].mid());
    if eval::eval_point(tape, ctx, mid) < 0.0 {
        return false;
    }
    flush_mouth_air_3d(tape, ctx, *b, r)
}

fn flush_mouth_air_3d(tape: &Tape, ctx: &Ctx, b: [interval::I; 3], r: interval::I) -> bool {
    if r.hi <= 0.0 {
        return false;
    }
    let mut corners = [[0.0; 3]; 8];
    let mut nc = 0usize;
    let xs = [b[0].lo, b[0].hi];
    let ys = [b[1].lo, b[1].hi];
    let zs = [b[2].lo, b[2].hi];
    for &z in &zs[..if b[2].lo < b[2].hi { 2 } else { 1 }] {
        for &y in &ys[..if b[1].lo < b[1].hi { 2 } else { 1 }] {
            for &x in &xs[..if b[0].lo < b[0].hi { 2 } else { 1 }] {
                corners[nc] = [x, y, z];
                nc += 1;
            }
        }
    }
    let mut cv = Vec::with_capacity(nc);
    eval_points(tape, ctx, &corners[..nc], &mut cv);
    if cv.iter().any(|&v| v < 0.0) {
        return false;
    }
    let non_negative = r.lo >= 0.0 || ink_core::sign::none_inside_where_faces_meet(tape, ctx, b);
    non_negative && tape.zeros_thin(&eval::eval_interval_grad_every(tape, ctx, b))
}

/// Each bound rounded outward, so every real point of the part past the plane is kept.
pub(super) fn beyond(b: &[interval::I; 3], p: [f64; 4], tol: f64) -> Option<[interval::I; 3]> {
    use interval::{I, add_o, div_o, mul_o, sub_o};
    let n = [p[0], p[1], p[2]];
    let t = add_o(I::point(p[3]), I::point(tol));
    if !(t.is_finite() && n.iter().all(|v| v.is_finite()) && b.iter().all(|v| v.is_finite())) {
        return Some(*b);
    }
    let (mut lo, mut hi): (V3, V3) = (std::array::from_fn(|a| b[a].lo), std::array::from_fn(|a| b[a].hi));
    let dot = |lo: &V3, hi: &V3, skip: usize| (0..3).filter(|&k| k != skip).fold(I::point(0.0), |s, k| add_o(s, mul_o(I::point(n[k]), I::new(lo[k], hi[k]))));
    for _ in 0..2 {
        for a in 0..3 {
            if n[a] == 0.0 {
                continue;
            }
            let at = div_o(I::point(sub_o(t, dot(&lo, &hi, a)).lo), I::point(n[a]));
            if n[a] > 0.0 && at.lo.is_finite() {
                lo[a] = lo[a].max(at.lo);
            } else if n[a] < 0.0 && at.hi.is_finite() {
                hi[a] = hi[a].min(at.hi);
            }
        }
    }
    let none = (0..3).any(|a| lo[a] > hi[a]) || dot(&lo, &hi, 3).hi < t.lo;
    (!none).then(|| std::array::from_fn(|a| I::new(lo[a], hi[a])))
}

/// First-order form f(x) >= f(c) + g.(x - c), g bounded by an interval gradient valid over `q`;
/// f(c) by its interval, not the rounded point value, whose slope the gradient does not read.
pub(super) fn clear_past_with_grad(tape: &Tape, ctx: &Ctx, q: &[interval::I; 3], p: [f64; 4], tol: f64, g: &interval::G, last_cf: &mut Option<(V3, f64)>) -> bool {
    use interval::{I, add_o, mag, mul_o, mul_up, sub_o, sum_up};
    let n = [p[0], p[1], p[2]];
    let along: f64 = (0..3).map(|a| g.d[a].mid() * n[a]).sum();
    if !(along > 0.0 && along.is_finite() && g.d.iter().all(|d| d.is_finite())) {
        return false;
    }
    let c: V3 = std::array::from_fn(|a| q[a].mid());
    let f = if let Some((lc, lf)) = *last_cf
        && lc == c
    {
        lf
    } else {
        let lf = eval_interval(tape, ctx, c.map(I::point), None).lo;
        *last_cf = Some((c, lf));
        lf
    };
    let hw: V3 = std::array::from_fn(|a| (c[a] - q[a].lo).max(q[a].hi - c[a]).next_up());
    let spread = sum_up((0..3).map(|a| mul_up(mag(sub_o(g.d[a], mul_o(I::point(along), I::point(n[a])))), hw[a])));
    let nc = (0..3).fold(I::point(0.0), |s, a| add_o(s, mul_o(I::point(n[a]), I::point(c[a]))));
    let delta = sub_o(add_o(I::point(p[3]), I::point(tol)), nc);
    add_o(I::point(f), add_o(mul_o(I::point(along), delta), I::point(-spread))).lo > 0.0
}

/// First-order form f(x) >= f(c) + g.(x - c), g bounded by the interval gradient over `q`;
/// f(c) by its interval, not the rounded point value, whose slope the gradient does not read.
pub(super) fn clear_past(tape: &Tape, ctx: &Ctx, q: &[interval::I; 3], p: [f64; 4], tol: f64) -> bool {
    let g = eval::eval_interval_grad(tape, ctx, *q);
    let mut last_cf = None;
    clear_past_with_grad(tape, ctx, q, p, tol, &g, &mut last_cf)
}
