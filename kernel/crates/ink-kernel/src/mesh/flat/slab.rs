//! Slabs: a block read as a height field along its steepest axis, halved until each part is one, empty, or
//! too bent to draw whole; and grown past the block's faces where a sheet leaves through them (`reach`).

use super::{Even, Flat};
use crate::mesh::report::Ran;
use crate::octree::{Cell, Grid, Local};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_grads, eval_interval, eval_interval_grad_live};
use ink_core::interval::I;
use ink_core::tape::{Pass, Tape};
use ink_core::v3::{cross, norm, sub};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

#[allow(clippy::too_many_arguments)]
pub(in crate::mesh) fn flat(tape: &Arc<Tape>, local: &Local<'_>, ctx: &Ctx, grid: &Grid, c: Cell, within: f64, even: &Even<'_>, ran: &Ran) -> Option<Vec<Flat>> {
    let h = grid.h;
    let (lo, hi) = (grid.pos(c.i), grid.pos(c.i.map(|x| x + c.size)));
    if !(crate::mesh::proof::min_sample_gap(h, lo, hi, Some(grid.origin)) > 0.0) {
        return None;
    }
    ran.boxes.fetch_add(4 * tape.work(Pass::Box), Relaxed);
    let cube: [I; 3] = std::array::from_fn(|k| I::new(lo[k] - 0.5 * h, hi[k] + 0.5 * h));
    let g = ink_core::eval::eval_interval_grad(tape, ctx, cube).d;
    let a = (0..3).max_by(|&x, &y| ink_core::interval::mag(g[x]).total_cmp(&ink_core::interval::mag(g[y])))?;
    let across = [1, 2].map(|k| ink_core::interval::div_o(g[(a + k) % 3], I::point(ink_core::interval::mag(g[a]))));
    let side = hi[a] - lo[a] + h;
    let square = drawable(across, side, h, within).is_some()
        || near(across, side, h, within) && finer(tape, ctx, cube, a, None, h, ran).is_some_and(|f| drawable(f.1, side, h, within).is_some());
    // Turned, only where the rate along `a` keeps one sign: else no slab of the block is a height field along it.
    let line = match square {
        true => None,
        false if g[a].lo > 0.0 || g[a].hi < 0.0 => Some(turned_line(tape, ctx, cube, a, h, within, ran)?),
        false => return None,
    };
    let mut out = Vec::new();
    if slabs(tape, ctx, grid, c, a, line, c.i[a], c.i[a] + c.size, within, even, ran, &mut out) && out.iter().any(|f| !f.plain) {
        return Some(out);
    }
    reach(tape, local, ctx, grid, c, a, line, within, even, ran).map(|f| vec![f])
}

/// A block bent one way along a line across the grid's axes (a turned barrel's side): that line, square to the
/// field's gradient at the block's middle and to its change across the block, if the slopes read square to it and
/// along it (`turned`) draw the block whole, bent. Points read first spare the boxes' reads where the gradient
/// changes along two directions.
pub(super) fn turned_line(tape: &Tape, ctx: &Ctx, cube: [I; 3], a: usize, h: f64, within: f64, ran: &Ran) -> Option<V3> {
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let mid: V3 = std::array::from_fn(|k| cube[k].mid());
    let at = |k: usize, s: f64| {
        let mut p = mid;
        p[k] += s * 0.25 * (cube[k].hi - cube[k].lo);
        p
    };
    ran.boxes.fetch_add(5 * tape.work(Pass::Gradient), Relaxed);
    let g: Vec<V3> = eval_grads(tape, ctx, &[mid, at(u, 1.0), at(u, -1.0), at(v, 1.0), at(v, -1.0)]).iter().map(|x| [x[1], x[2], x[3]]).collect();
    let (du, dv) = (sub(g[1], g[2]), sub(g[3], g[4]));
    // Bent one way, the gradient changes along one direction only, whichever way across the block it is read.
    if norm(cross(du, dv)) > 0.25 * norm(du) * norm(dv) {
        return None;
    }
    let r = cross(g[0], if norm(du) >= norm(dv) { du } else { dv });
    let foot = r[u].hypot(r[v]);
    if !(foot > 0.0 && foot.is_finite()) {
        return None;
    }
    let line = r.map(|x| x / foot);
    let (_, _, slopes) = turned(tape, ctx, cube, a, line, ran)?;
    let side = turned_side(cube, a, line);
    let drawn = drawable(slopes, side, h, within).is_some()
        || near(slopes, side, h, within) && finer(tape, ctx, cube, a, Some(line), h, ran).is_some_and(|f| drawable(f.1, side, h, within).is_some());
    drawn.then_some(line)
}

/// A box's side across `a`, as long along a frame turned about `a` by `line`'s foot (its corners' span either way).
fn turned_side(b: [I; 3], a: usize, line: V3) -> f64 {
    (b[(a + 1) % 3].hi - b[(a + 1) % 3].lo) * (line[(a + 1) % 3].abs() + line[(a + 2) % 3].abs())
}

/// Over `b`, the field's value, its rate along `a` and the slopes across it read along a frame turned about it:
/// square to `line`'s foot, ν = (line[v], -line[u]) across `a`, and along `line` (the slope along its foot, less its
/// rise: its rate along `line` over that along `a`, which a sheet straight along `line` reads 0 wide where the
/// partials along the axes each vary). The slope along ν is s - D_n f / D_a f, n = ν + s a tangent at the box's
/// middle (slope s there): read about 0, the quotient keeps only the variation of the field's rate along n, not
/// that of its rate along a too. None where the rate along `a` may be 0.
pub(super) fn turned(tape: &Tape, ctx: &Ctx, b: [I; 3], a: usize, line: V3, ran: &Ran) -> Option<(I, I, [I; 2])> {
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    let value = eval_interval(tape, ctx, b, Some(&mut ch));
    let live = tape.live(&ch);
    let g = eval_interval_grad_live(tape, ctx, b, &ch, &live);
    // A non-finite live intermediate (NaN or infinite value enclosure) means the subtape is
    // ill-defined on `b`; its derivatives cannot be certified finite even where chain-rule
    // cancellation leaves the final gradient finite, so refuse to certify a slab here.
    if g.iter().zip(&live).any(|(gi, &l)| l && (!gi.v.lo.is_finite() || !gi.v.hi.is_finite())) {
        return None;
    }
    let along = g[g.len() - 1].d[a];
    ran.boxes.fetch_add(5 * tape.work(Pass::Box), Relaxed);
    if !(along.lo > 0.0 || along.hi < 0.0) {
        return None;
    }
    let sheets = tape.sheets_live(&ch, &g, live);
    ran.boxes.fetch_add(tape.work(Pass::Gradient) + 2 * sheets.reads(), Relaxed);
    let mut square = [0.0; 3];
    (square[u], square[v]) = (line[v], -line[u]);
    let mid = eval_grad(tape, ctx, std::array::from_fn(|k| b[k].mid()));
    let tilt = -(mid[1 + u] * square[u] + mid[1 + v] * square[v]) / mid[1 + a];
    let tilt = if tilt.is_finite() { tilt } else { 0.0 };
    square[a] = tilt;
    let q = [square, line].map(|d| ink_core::interval::div_o(sheets.rate(d), along));
    Some((value, along, [ink_core::interval::sub_o(I::point(tilt), q[0]), q[1]]))
}

/// A sheet leaving the block through its faces along `a` (a barrel near 45°, or wherever the grid falls across it):
/// one slab held over the block's sides and grown past those faces, a block at most each way, until each face reads
/// one sign. It owns only the block's cells; the cells past a face it grew through are the next block's, which reads
/// the same sheet if its own slab's span meets this one's (`regions`), and the block's cells against them are drawn
/// as its rim (`rim_cell`).
#[allow(clippy::too_many_arguments)]
fn reach(tape: &Arc<Tape>, local: &Local<'_>, ctx: &Ctx, grid: &Grid, c: Cell, a: usize, line: Option<V3>, within: f64, even: &Even<'_>, ran: &Ran) -> Option<Flat> {
    let h = grid.h;
    let (clo, chi) = (grid.pos(c.i), grid.pos(c.i.map(|x| x + c.size)));
    let mut b: [I; 3] = std::array::from_fn(|k| I::new(clo[k] - 0.5 * h, chi[k] + 0.5 * h));
    let at = |i: i64| grid.pos([i; 3])[a];
    let definite = |r: I| r.all_inside() || r.clear_of_surface();
    let face = |t: &Tape, b: [I; 3], x: f64| {
        let mut f = b;
        f[a] = I::point(x);
        eval_interval(t, ctx, f, None)
    };
    ran.boxes.fetch_add(2 * tape.work(Pass::Box), Relaxed);
    let (lo, hi) = (c.i[a], c.i[a] + c.size);
    if definite(face(tape, b, at(lo))) && definite(face(tape, b, at(hi))) {
        return None;
    }
    // The block's own tape holds only half a cell past it: narrow via `local` over all the slab may grow to.
    b[a] = I::new(at(lo - c.size), at(hi + c.size));
    let base = local.tape_over(&b);
    let mut ch = vec![ink_core::tape::BOTH; base.len()];
    eval_interval(&base, ctx, b, Some(&mut ch));
    let t = base.narrowed(&ch);
    let simp = if Arc::ptr_eq(&t, &base) { 0 } else { base.simplify_work(&t) };
    ran.boxes.fetch_add(base.work(Pass::Box) + simp, Relaxed);
    // The least growth past each face (by doubling, then halving back) at which that face reads one sign.
    let grow = |from: i64, way: i64| -> Option<i64> {
        let reads = |k: i64| {
            ran.boxes.fetch_add(t.work(Pass::Box), Relaxed);
            definite(face(&t, b, at(from + way * k)))
        };
        if reads(0) {
            return Some(0);
        }
        let mut k = 1;
        while !reads(k) {
            k *= 2;
            if k > c.size {
                return None;
            }
        }
        let (mut no, mut yes) = (k / 2, k);
        while yes - no > 1 {
            let m = (no + yes) / 2;
            if reads(m) { yes = m } else { no = m }
        }
        Some(yes)
    };
    let (down, up) = (grow(lo, -1)?, grow(hi, 1)?);
    b[a] = I::new(at(lo - down), at(hi + up));
    match slab(&t, ctx, c, a, line, (lo, hi), b, None, h, within, even, ran) {
        Slab::Flat(f) => Some(f),
        _ => None,
    }
}

const PLAIN_SLABS: usize = 2;

#[allow(clippy::too_many_arguments)]
fn slabs(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, c: Cell, a: usize, line: Option<V3>, lo: i64, hi: i64, within: f64, even: &Even<'_>, ran: &Ran, out: &mut Vec<Flat>) -> bool {
    let h = grid.h;
    let (clo, chi) = (grid.pos(c.i), grid.pos(c.i.map(|x| x + c.size)));
    let mut b: [I; 3] = std::array::from_fn(|k| I::new(clo[k] - 0.5 * h, chi[k] + 0.5 * h));
    b[a] = I::new(grid.pos([lo; 3])[a], grid.pos([hi; 3])[a]);
    ran.boxes.fetch_add(tape.work(Pass::Box), Relaxed);
    let r = eval_interval(tape, ctx, b, None);
    if r.clear_of_surface() || r.all_inside() {
        return true;
    }
    match slab(tape, ctx, c, a, line, (lo, hi), b, None, h, within, even, ran) {
        Slab::Flat(f) => {
            out.push(f);
            return true;
        }
        Slab::Empty => return true,
        Slab::Stop => return false,
        Slab::Halve => {}
    }
    if hi - lo == 1 {
        // Never past the cell's side: the cells there are meshed apart, and a sheet would be drawn twice.
        let (s0, s1) = (b[a].lo, b[a].hi);
        let q = 0.25 * (s1 - s0);
        for t in [0.5, 0.25, 0.75] {
            let at = s0 + t * (s1 - s0);
            for (one, rest, beyond, past) in [((s0, at), (at, s1), (s1, s1 + q), 1.0), ((at, s1), (s0, at), (s0 - q, s0), -1.0)] {
                let part = |r: (f64, f64)| {
                    let mut p = b;
                    p[a] = I::new(r.0, r.1);
                    p
                };
                ran.boxes.fetch_add(tape.work(Pass::Box), Relaxed);
                let r = eval_interval(tape, ctx, part(one), None);
                if !(r.all_inside() || r.clear_of_surface()) {
                    continue;
                }
                if let Slab::Flat(f) = slab(tape, ctx, c, a, line, (lo, hi), part(rest), None, h, within, even, ran) {
                    out.push(f);
                    return true;
                }
                ran.boxes.fetch_add(tape.work(Pass::Box), Relaxed);
                if eval_interval(tape, ctx, part(beyond), None).none_inside()
                    && let Slab::Flat(f) = slab(tape, ctx, c, a, line, (lo, hi), part(rest), Some(past), h, within, even, ran)
                    && f.way == past
                {
                    out.push(f);
                    return true;
                }
            }
        }
        let plain = Flat {
            cell: c,
            axis: a,
            lo,
            hi,
            span: (b[a].lo, b[a].hi),
            foot: [b[(a + 1) % 3], b[(a + 2) % 3]],
            plain: true,
            bent: false,
            line: None,
            slopes: [I::point(0.0); 2],
            rate: 0.0,
            way: 0.0,
            tape: tape.clone(),
        };
        out.push(plain);
        return out.iter().filter(|f| f.plain).count() <= PLAIN_SLABS;
    }
    let mid = lo + (hi - lo) / 2;
    slabs(tape, ctx, grid, c, a, line, lo, mid, within, even, ran, out) && slabs(tape, ctx, grid, c, a, line, mid, hi, within, even, ran, out)
}

#[allow(clippy::too_many_arguments)]
fn slab(
    tape: &Arc<Tape>,
    ctx: &Ctx,
    c: Cell,
    a: usize,
    line: Option<V3>,
    (lo, hi): (i64, i64),
    b: [I; 3],
    zero: Option<f64>,
    h: f64,
    within: f64,
    even: &Even<'_>,
    ran: &Ran,
) -> Slab {
    let (along, mut slopes) = match line {
        None => {
            ran.boxes.fetch_add(4 * tape.work(Pass::Box), Relaxed);
            let g = ink_core::eval::eval_interval_grad(tape, ctx, b).d;
            // Compact-code gradients can cancel through a non-finite intermediate and still
            // report finite partials, so verify every SSA value enclosure is finite before
            // trusting the slopes to certify monotonicity along `a`.
            ran.boxes.fetch_add(tape.work(Pass::Box), Relaxed);
            let vals = ink_core::eval::eval_interval_every(tape, ctx, b);
            if vals.iter().any(|v| !v.lo.is_finite() || !v.hi.is_finite()) {
                return Slab::Halve;
            }
            (g[a], [1, 2].map(|k| ink_core::interval::div_o(g[(a + k) % 3], g[a])))
        }
        Some(l) => match turned(tape, ctx, b, a, l, ran) {
            Some(t) => (t.1, t.2),
            None => return Slab::Halve,
        },
    };
    let rate = if along.lo > 0.0 {
        along.lo
    } else if along.hi < 0.0 {
        -along.hi
    } else {
        0.0
    };
    if !(rate > 0.0 && rate.is_finite()) {
        return Slab::Halve;
    }
    // Turned, the slab is bent (or flat as read along its line: the triangles are bounded in that frame all the same).
    let side = match line {
        None => b[(a + 1) % 3].hi - b[(a + 1) % 3].lo,
        Some(l) => turned_side(b, a, l),
    };
    let mut rate = rate;
    let bent = match drawable(slopes, side, h, within) {
        Some(bent) => bent || line.is_some(),
        None if !near(slopes, side, h, within) => return Slab::Stop,
        None => match finer(tape, ctx, b, a, line, h, ran) {
            Some((r, s)) if drawable(s, side, h, within).is_some() => {
                (rate, slopes) = (r, s);
                drawable(s, side, h, within).unwrap() || line.is_some()
            }
            _ => return Slab::Stop,
        },
    };
    let face = |x: f64| {
        let mut f = b;
        f[a] = I::point(x);
        eval_interval(tape, ctx, f, None)
    };
    ran.boxes.fetch_add(2 * tape.work(Pass::Box), Relaxed);
    let (below, above) = (face(b[a].lo), face(b[a].hi));
    let side = |r: I, end: f64| {
        if r.all_inside() {
            -1
        } else if r.clear_of_surface() || zero == Some(end) && r.none_inside() {
            1
        } else {
            0
        }
    };
    match (side(below, -1.0), side(above, 1.0)) {
        (0, _) | (_, 0) => Slab::Halve,
        // Monotone, one sign at both ends: no sign change across it.
        (x, y) if x == y => Slab::Empty,
        _ if !even(b) => Slab::Stop,
        _ => Slab::Flat(Flat {
            cell: c,
            axis: a,
            lo,
            hi,
            span: (b[a].lo, b[a].hi),
            foot: [b[(a + 1) % 3], b[(a + 2) % 3]],
            plain: false,
            bent,
            line,
            slopes,
            rate,
            way: along.lo.signum(),
            tape: tape.clone(),
        }),
    }
}

/// Over `b` read in boxes about three cells across: the least rate along `a` over all of them (None unless one sign
/// holds throughout), and the slopes across `a` over those the surface may cross. The surface's slopes are what a
/// triangle on it strays by; one box's read also counts the slopes where no surface is, and loses more to its width.
/// Turned (`line`), the slopes are read as `turned` reads them, and any box whose rate along `a` may be 0 fails.
fn finer(tape: &Tape, ctx: &Ctx, b: [I; 3], a: usize, line: Option<V3>, h: f64, ran: &Ran) -> Option<(f64, [I; 2])> {
    let n: [usize; 3] = std::array::from_fn(|k| (((b[k].hi - b[k].lo) / (3.0 * h)).round() as usize).clamp(1, 4));
    let edge = |k: usize, j: usize| if j == n[k] { b[k].hi } else { b[k].lo + (b[k].hi - b[k].lo) * j as f64 / n[k] as f64 };
    let (mut along, mut slopes): (Option<I>, Option<[I; 2]>) = (None, None);
    for q in 0..n[0] * n[1] * n[2] {
        let j = [q % n[0], q / n[0] % n[1], q / (n[0] * n[1])];
        let part: [I; 3] = std::array::from_fn(|k| I::new(edge(k, j[k]), edge(k, j[k] + 1)));
        let (value, rate, s) = match line {
            None => {
                ran.boxes.fetch_add(4 * tape.work(Pass::Box), Relaxed);
                let g = ink_core::eval::eval_interval_grad(tape, ctx, part);
                ran.boxes.fetch_add(tape.work(Pass::Box), Relaxed);
                let vals = ink_core::eval::eval_interval_every(tape, ctx, part);
                if vals.iter().any(|v| !v.lo.is_finite() || !v.hi.is_finite()) {
                    return None;
                }
                (g.v, g.d[a], [1, 2].map(|k| ink_core::interval::div_o(g.d[(a + k) % 3], g.d[a])))
            }
            Some(l) => turned(tape, ctx, part, a, l, ran)?,
        };
        along = Some(along.map_or(rate, |x| ink_core::interval::hull(x, rate)));
        if value.all_inside() || value.clear_of_surface() {
            continue;
        }
        slopes = Some(slopes.map_or(s, |x| [0, 1].map(|k| ink_core::interval::hull(x[k], s[k]))));
    }
    let along = along?;
    let rate = if along.lo > 0.0 {
        along.lo
    } else if along.hi < 0.0 {
        -along.hi
    } else {
        return None;
    };
    (rate.is_finite()).then_some((rate, slopes?))
}

enum Slab {
    Flat(Flat),
    Empty,
    Halve,
    Stop,
}

/// Half the diagonal of the slopes' box: a height field's stray from a triangle on it, per unit side.
pub(super) fn spread(s: [I; 2]) -> f64 {
    0.5 * (s[0].hi - s[0].lo).hypot(s[1].hi - s[1].lo)
}

/// Whether a block `side` across whose slopes span `s` may be drawn whole: flat (`Some(false)`, one plane), or
/// bent along one direction only (`Some(true)`): straight enough along the other to span the block, and bent
/// gently enough across that triangles about a cell wide stay within.
fn drawable(s: [I; 2], side: f64, h: f64, within: f64) -> Option<bool> {
    let (flat, bent) = short(s, side, h, within);
    if flat <= 1.0 {
        return Some(false);
    }
    (bent <= 1.0).then_some(true)
}

/// How many times over half `within` a block `side` across whose slopes span `s` strays, drawn flat and drawn bent.
fn short(s: [I; 2], side: f64, h: f64, within: f64) -> (f64, f64) {
    let w = s.map(|s| 0.5 * (s.hi - s.lo));
    let bent = (w[0].min(w[1]) * side).max(w[0].max(w[1]) / side * h * h);
    (spread(s) * 2f64.sqrt() * side / (0.5 * within), bent / (0.5 * within))
}

/// Read finer (`finer`) only where one box's read misses by no more than a box's read overstates slopes by.
fn near(s: [I; 2], side: f64, h: f64, within: f64) -> bool {
    let (flat, bent) = short(s, side, h, within);
    flat.min(bent) <= NEAR
}

const NEAR: f64 = 3.0;
