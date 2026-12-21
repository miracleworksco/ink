use super::brick::{B, Brick, N, cell_of, vidx};
use super::report::Ran;
use crate::octree::Grid;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval, eval_interval_clamped, eval_interval_clamped_ssa, eval_interval_grad_live_in, rotation_tights};
use ink_core::interval::{G, I, add_o, mul_o};
use ink_core::sign::inside;
use ink_core::tape::{Pass, PointValues, Sheet, SheetScratch, Tape};
use ink_core::v3::norm;
use rayon::prelude::*;

thread_local! {
    static PROOF_G: std::cell::Cell<Vec<G>> = const { std::cell::Cell::new(Vec::new()) };
    static PROOF_CH: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
    static PROOF_VALS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    static PROOF_SCRATCH: std::cell::Cell<SheetScratch> = std::cell::Cell::new(SheetScratch::default());
}

#[inline]
fn take_g() -> Vec<G> {
    PROOF_G.with(std::cell::Cell::take)
}

#[inline]
fn put_g(v: Vec<G>) {
    if v.capacity() * size_of::<G>() <= 4 << 20 {
        PROOF_G.with(|c| c.set(v));
    }
}

#[inline]
fn take_ch(len: usize) -> Vec<u8> {
    let mut v = PROOF_CH.with(std::cell::Cell::take);
    v.clear();
    v.resize(len, ink_core::tape::BOTH);
    v
}

#[inline]
fn put_ch(v: Vec<u8>) {
    if v.capacity() <= 65536 {
        PROOF_CH.with(|c| c.set(v));
    }
}

#[inline]
fn take_vals() -> Vec<I> {
    PROOF_VALS.with(std::cell::Cell::take)
}

#[inline]
fn put_vals(v: Vec<I>) {
    if v.capacity() <= 65536 {
        PROOF_VALS.with(|c| c.set(v));
    }
}

#[inline]
fn take_scratch() -> SheetScratch {
    PROOF_SCRATCH.with(std::cell::Cell::take)
}

#[inline]
fn put_scratch(s: SheetScratch) {
    PROOF_SCRATCH.with(|c| c.set(s));
}

pub(super) const INSIDE: u8 = 1;
pub(super) const PROVEN: u8 = 2;
pub(super) const FOUND: u8 = 4;
pub(super) const CROSSED: u8 = 8;
pub(super) const SEAM: u8 = 16;

pub(super) fn proven(tape: &Tape, ctx: &Ctx, grid: &Grid, lo: V3, hi: V3, inside_: bool) -> bool {
    let b: [I; 3] = std::array::from_fn(|a| I::new(lo[a].max(grid.clip.0[a]), hi[a].min(grid.clip.1[a])));
    if b.iter().any(|i| !(i.lo <= i.hi)) {
        return true;
    }
    if inside_ { ink_core::sign::solid(tape, ctx, b) } else { ink_core::sign::air(tape, ctx, b) }
}

#[derive(Default)]
pub(super) struct Proofs<'a> {
    pub(super) open: Vec<(u16, u8, f64)>,
    pub(super) read: usize,
    pub(super) tapes: usize,
    pub(super) settled: bool,
    pub(super) untried: Vec<(u16, u8)>,
    pub(super) only: Option<(&'a [bool], &'a [u8])>,
    pub(super) meshed: Option<&'a [bool]>,
    pub(super) root_focused: bool,
}

pub(super) fn unshown(
    tape: &Tape,
    ctx: &Ctx,
    grid: &Grid,
    pts: &[V3],
    vals: &[f64],
    crossed: &[bool],
    c: [usize; 3],
    n: usize,
    drawn: bool,
    untry: bool,
    tried_n: u8,
    p: &mut Proofs,
) {
    let (b, h) = (B as usize, grid.h);
    let cell = (c[0] + b * (c[1] + b * c[2])) as u16;
    let (lo, hi) = (pts[vidx(c[0], c[1], c[2])], pts[vidx(c[0] + n, c[1] + n, c[2] + n)]);
    let block = |q: usize| (c[0] + q % n) + b * ((c[1] + q / n % n) + b * (c[2] + q / (n * n)));
    if p.only.is_some_and(|(only, _)| !(0..n * n * n).any(|q| only[block(q)])) {
        return;
    }
    let Some(first) = (0..n * n * n).map(block).find(|&k| p.meshed.is_none_or(|m| m[k])) else { return };
    let any_crossed = (0..n * n * n).any(|q| crossed[block(q)]);
    let mut next_tried = tried_n;
    let (focused, drawn) = match (any_crossed, drawn) {
        (false, _) => {
            let side = inside(vals[vidx(first % b, first / b % b, first / (b * b))]);
            let bx: [I; 3] = std::array::from_fn(|a| I::new(lo[a].max(grid.clip.0[a]), hi[a].min(grid.clip.1[a])));
            if bx.iter().any(|i| !(i.lo <= i.hi)) {
                return;
            }
            let (focused, bound) = match n {
                1 => {
                    p.read += tape.work(Pass::Box);
                    let r = eval_interval(tape, ctx, bx, None);
                    if if side { r.all_inside() } else { r.none_inside() } {
                        return;
                    }
                    // `eval_interval(..., None)` ran plain only; let `solid_uncrossed`/`air_uncrossed`
                    // run affine if eligible (still skipping redundant corner checks).
                    (None, (!tape.affine_eligible()).then_some(r))
                }
                _ => {
                    p.read += tape.work(Pass::Box);
                    let mut ch = take_ch(tape.len());
                    let r = eval_interval(tape, ctx, bx, Some(&mut ch));
                    if if side { r.all_inside() } else { r.none_inside() } {
                        put_ch(ch);
                        return;
                    }
                    let simple = ch.iter().any(|&x| x != ink_core::tape::BOTH).then(|| tape.simplify(&ch));
                    put_ch(ch);
                    p.read += simple.as_ref().map_or(0, |s| tape.simplify_work(s));
                    // When `simple.is_none()`, `eval_interval(..., Some(&mut ch))` already ran affine.
                    let known = simple.is_none().then_some(r);
                    (simple, known)
                }
            };
            p.tapes += focused.is_some() as usize;
            let t = focused.as_ref().unwrap_or(tape);
            p.read += 4 * t.work(Pass::Box);
            if if side { ink_core::sign::solid_uncrossed(t, ctx, bx, bound) } else { ink_core::sign::air_uncrossed(t, ctx, bx, bound) } {
                return;
            }
            if n == 1 {
                p.open.push((cell, if side { INSIDE } else { 0 }, 0.0));
                return;
            }
            (focused, true)
        }
        (true, true) => (None, true),
        (true, false) => {
            let settling = untry || (p.settled && p.only.is_none());
            if settling && n == 1 {
                p.untried.push((cell, tried_n));
                return;
            }
            if settling
                && (0..n * n * n).all(|q| {
                    let k = block(q);
                    crossed[k] || p.meshed.is_some_and(|m| !m[k])
                })
            {
                for q in 0..n * n * n {
                    let k = block(q);
                    if crossed[k] && p.meshed.is_none_or(|m| m[k]) {
                        p.untried.push((k as u16, tried_n));
                    }
                }
                return;
            }
            if settling {
                let focused = if n > 1 && !(n == b && p.root_focused) {
                    let bx: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
                    focus(tape, ctx, bx, &mut p.read).1
                } else {
                    None
                };
                p.tapes += focused.is_some() as usize;
                let (t, m) = (focused.as_ref().unwrap_or(tape), n / 2);
                for k in 0..8 {
                    unshown(t, ctx, grid, pts, vals, crossed, [c[0] + (k & 1) * m, c[1] + (k >> 1 & 1) * m, c[2] + (k >> 2 & 1) * m], m, false, true, tried_n, p);
                }
                return;
            }
            let (lo, hi) = (lo.map(|x| x - 0.5 * h), hi.map(|x| x + 0.5 * h));
            let bx: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
            let only_count = p.only.map_or(usize::MAX, |(only, _)| (0..n * n * n).filter(|&q| only[block(q)]).count());
            let do_focus = n > 1 && !(n == b && p.root_focused);
            let (focused, all_both) = if do_focus {
                let f = focus(tape, ctx, bx, &mut p.read).1;
                let ab = f.is_none();
                (f, ab)
            } else {
                (None, n == b && p.root_focused)
            };
            p.tapes += focused.is_some() as usize;
            let t = focused.as_ref().unwrap_or(tape);
            let blocks_untried = |q: usize| p.only.is_some_and(|(only, tried)| only[block(q)] && tried[block(q)] > n as u8);
            if n > 1 && p.only.is_some() && (only_count <= 1 || !(0..n * n * n).any(blocks_untried)) {
                (focused, false)
            } else {
                let need_thin = n == 1 && p.only.is_none();
                let gap = min_sample_gap(h, lo, hi, Some(grid.origin));
                let (held, seam) = sheet_in(t, ctx, lo, hi, gap, need_thin, all_both, n > 1, &mut p.read);
                if n == 1 && held != Sheet::One {
                    let thin = match held {
                        Sheet::Thin(t) => t.min(2.0 * h),
                        _ => 2.0 * h,
                    };
                    p.settled |= thin >= 2.0 * h;
                    p.open.push((cell, CROSSED | if seam { SEAM } else { 0 }, thin));
                }
                if n > 1 && held != Sheet::One {
                    next_tried = next_tried.min(n as u8);
                }
                (focused, held == Sheet::One)
            }
        }
    };
    if n == 1 {
        return;
    }
    let (t, m) = (focused.as_ref().unwrap_or(tape), n / 2);
    for k in 0..8 {
        unshown(t, ctx, grid, pts, vals, crossed, [c[0] + (k & 1) * m, c[1] + (k >> 1 & 1) * m, c[2] + (k >> 2 & 1) * m], m, drawn, untry, next_tried, p);
    }
}

fn focus(tape: &Tape, ctx: &Ctx, b: [I; 3], read: &mut usize) -> (I, Option<Tape>) {
    *read += tape.work(Pass::Box);
    let mut ch = take_ch(tape.len());
    let r = eval_interval(tape, ctx, b, Some(&mut ch));
    let simple = ch.iter().any(|&x| x != ink_core::tape::BOTH).then(|| tape.simplify(&ch));
    put_ch(ch);
    *read += simple.as_ref().map_or(0, |s| tape.simplify_work(s));
    (r, simple)
}

/// One sheet changes sign at most once along a direction, so it and the vertex lie within 2 sqrt 3 h. The box
/// is one cell's: half a step past it on every side.
#[cfg(test)]
pub(super) fn sheet(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, read: &mut usize) -> (Sheet, bool) {
    let gap = min_sample_gap(step_of(lo, hi), lo, hi, None);
    sheet_in(tape, ctx, lo, hi, gap, true, false, false, read)
}

#[cfg(test)]
pub(super) fn ways_along_with_origin(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, step: f64, origin: Option<V3>, dirs: &[V3]) -> Vec<i8> {
    let min_gap = min_sample_gap(step, lo, hi, origin);
    let part = Part { b: std::array::from_fn(|a| I::new(lo[a], hi[a])), clamps: Vec::new(), min_gap };
    ways(tape, ctx, &part, None, None, dirs, ink_core::sign::SPLITS, ink_core::sign::levels(tape), &mut 0)
}

/// Each direction's way through the box, one cell's: 1 below 0 then not, -1 the reverse, 2 one sign, 0 unknown.
#[cfg(test)]
pub(super) fn ways_along(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, dirs: &[V3]) -> Vec<i8> {
    ways_along_with_origin(tape, ctx, lo, hi, step_of(lo, hi), None, dirs)
}

#[cfg(test)]
fn step_of(lo: V3, hi: V3) -> f64 {
    0.5 * (0..3).map(|a| hi[a] - lo[a]).fold(f64::INFINITY, f64::min)
}

/// Conservative lower bound on actual Euclidean spacing between distinct grid samples
/// (cell corners and face centres) after `origin + h * i` float rounding.
pub(super) fn min_sample_gap(step: f64, lo: V3, hi: V3, origin: Option<V3>) -> f64 {
    let mut max_c = 0.0f64;
    for a in 0..3 {
        max_c = max_c.max(lo[a].abs()).max(hi[a].abs());
        if let Some(o) = origin {
            max_c = max_c.max(o[a].abs());
        }
    }
    if !(max_c.is_finite() && step.is_finite() && step > 0.0) {
        return 0.0;
    }
    let ulp = max_c.next_up() - max_c;
    // Nominal minimum corner-to-face-centre distance is step / sqrt(2) > 0.5 * step;
    // `origin + h * i` rounds each axis by <= ~1 ulp, shrinking Euclidean distance by < 4 * ulp.
    (0.5 * step - 4.0 * ulp).max(0.0)
}

/// Geometry of the real field. A drawn sheet also needs the sampling tape's
/// signs at its corners and face centres (`Samples::drawn`) and sign brackets
/// on its edges. A nonzero derivative alone only proves the geometric half.
/// `min_gap` is the conservative lower bound on spacing between adjacent mesh samples.
#[allow(clippy::too_many_arguments)]
fn sheet_in(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, min_gap: f64, need_thin: bool, all_both: bool, skip_seam: bool, read: &mut usize) -> (Sheet, bool) {
    if !(min_gap > 0.0) {
        return (Sheet::Unknown, false);
    }
    let b: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
    let mut ch = take_ch(tape.len());
    if !all_both {
        *read += tape.work(Pass::Box);
        eval_interval(tape, ctx, b, Some(&mut ch));
    }
    let live = tape.live(&ch);
    if skip_seam && tape.has_seam(&ch, &live) {
        put_ch(ch);
        return (Sheet::Unknown, true);
    }
    *read += 3 * tape.work(Pass::Box);
    let mut g = take_g();
    eval_interval_grad_live_in(tape, ctx, b, &ch, &live, &mut g);
    let g_root = g[g.len() - 1].d;
    if g_root.iter().any(|i| i.lo > 0.0 || i.hi < 0.0) {
        put_g(g);
        put_ch(ch);
        return (Sheet::One, false);
    }
    let mid: V3 = std::array::from_fn(|a| 0.5 * (g_root[a].lo + g_root[a].hi));
    let unit = |v: V3| {
        let n = norm(v);
        (n > 0.0 && n.is_finite()).then(|| v.map(|x| x / n))
    };
    let u_mid = unit(mid);
    if let Some(u) = u_mid {
        let dot = ink_core::interval::add_o(
            ink_core::interval::add_o(ink_core::interval::mul_o(g_root[0], I::point(u[0])), ink_core::interval::mul_o(g_root[1], I::point(u[1]))),
            ink_core::interval::mul_o(g_root[2], I::point(u[2])),
        );
        if dot.lo > 0.0 || dot.hi < 0.0 {
            put_g(g);
            put_ch(ch);
            return (Sheet::One, false);
        }
    }
    let sheets = tape.sheets_live(&ch, &g, live);
    let seam = sheets.switches();
    let mut scratch = take_scratch();
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    *read += 3 * sheets.reads();
    if axes.iter().any(|&d| sheets.way_in(d, &mut scratch).0 == Sheet::One) {
        put_scratch(scratch);
        put_g(g);
        put_ch(ch);
        return (Sheet::One, seam);
    }
    let centre: V3 = std::array::from_fn(|a| b[a].mid());
    let at = eval_grad(tape, ctx, centre);
    let dirs = [u_mid, unit([at[1], at[2], at[3]])];
    if seam {
        let mut pv = PointValues::new(tape, ctx, centre, &ch, sheets.live());
        let half: V3 = std::array::from_fn(|a| ink_core::interval::mag(ink_core::interval::sub_o(b[a], I::point(centre[a]))));
        let mut best = Sheet::Unknown;
        for d in dirs.into_iter().flatten() {
            *read += sheets.reads();
            let held = sheets.sheet_lazy(&mut pv, half, need_thin, d, &mut scratch);
            if held == Sheet::One {
                *read += pv.read;
                put_scratch(scratch);
                put_g(g);
                put_ch(ch);
                return (Sheet::One, seam);
            }
            best = least(best, held);
        }
        *read += pv.read;
        put_scratch(scratch);
        put_g(g);
        put_ch(ch);
        return (best, seam);
    }
    let base: Vec<V3> = dirs.into_iter().flatten().collect();
    *read += 2 * sheets.reads();
    if base.iter().any(|&d| sheets.way_in(d, &mut scratch).0 == Sheet::One) {
        put_scratch(scratch);
        put_g(g);
        put_ch(ch);
        return (Sheet::One, seam);
    }
    put_scratch(scratch);
    let owned_ls;
    let ls: &[(u32, f64)] = if all_both || ch.iter().all(|&c| c == ink_core::tape::BOTH) {
        ink_core::sign::levels(tape)
    } else {
        owned_ls = ink_core::sign::levels_in(tape, &ch);
        &owned_ls
    };
    // A face at an angle is crossed along its normal, and where it meets another, along
    // a direction between theirs.
    let normals: Vec<V3> = ls
        .iter()
        .filter(|&&(i, c)| ink_core::sign::axis(tape, i as usize).is_none() && g[i as usize].v.lo < c && c < g[i as usize].v.hi)
        .filter_map(|&(i, _)| unit(g[i as usize].d.map(|x| x.mid())))
        .fold(Vec::new(), |mut ns: Vec<V3>, n| {
            if ns.len() < TURNED && !ns.iter().any(|m| (0..3).map(|k| m[k] * n[k]).sum::<f64>().abs() > ALIKE) {
                ns.push(n);
            }
            ns
        });
    let tilted = normals.iter().flat_map(|&n| base.iter().flat_map(move |&d| [1.0, -1.0].map(|s| -> V3 { std::array::from_fn(|k| d[k] + s * n[k]) }))).filter_map(unit);
    let dirs: Vec<V3> = base.iter().copied().chain(axes).chain(normals.iter().copied()).chain(tilted).collect();
    let part = Part { b, clamps: Vec::new(), min_gap };
    let at = Bounds { ch: &ch, live: sheets.live(), g: &g };
    let hit = split_in(tape, ctx, &part, Some(&at), &dirs, ink_core::sign::SPLITS, ls, true, read).iter().any(|&w| w != 0);
    put_g(g);
    put_ch(ch);
    if hit {
        return (Sheet::One, seam);
    }
    (Sheet::Unknown, seam)
}

/// The faces at an angle whose normals a crossed box is tried along, and the cosine
/// of the angle within which two are one.
const TURNED: usize = 2;
const ALIKE: f64 = 0.999;

fn least(a: Sheet, b: Sheet) -> Sheet {
    match (a, b) {
        (Sheet::One, _) | (_, Sheet::One) => Sheet::One,
        (Sheet::Thin(x), Sheet::Thin(y)) => Sheet::Thin(x.min(y)),
        (Sheet::Unknown, x) | (x, Sheet::Unknown) => x,
    }
}

/// A box, or the part of it where values the field reads keep within bounds
/// (`sign::solid_where`): a side of a face at an angle. `step` is how far apart
/// the samples are that a mesh of it is drawn from.
#[derive(Clone)]
pub(super) struct Part {
    pub(super) b: [I; 3],
    pub(super) clamps: Vec<(usize, I)>,
    pub(super) min_gap: f64,
}

/// A box's choices, the instructions they keep, and its bounds on each.
pub(super) struct Bounds<'a> {
    ch: &'a [u8],
    live: &'a [bool],
    g: &'a [G],
}

/// Reusable parent-box clamped evaluation state across `Cut::Level` splits on the same `Part`.
struct LevelBase {
    rot: Vec<I>,
    vals: Vec<I>,
    live: Vec<bool>,
}

#[allow(clippy::too_many_arguments)]
fn ways(tape: &Tape, ctx: &Ctx, part: &Part, at: Option<&Bounds>, pre_vals: Option<Option<&[I]>>, dirs: &[V3], depth: usize, ls: &[(u32, f64)], read: &mut usize) -> Vec<i8> {
    let mut ch = Vec::new();
    let mut live = Vec::new();
    let mut g = take_g();
    match at {
        Some(at) => {
            g.clear();
            g.extend_from_slice(at.g);
        }
        None => {
            *read += 4 * tape.work(Pass::Box);
            ch = take_ch(tape.len());
            eval_interval(tape, ctx, part.b, Some(&mut ch));
            live = tape.live(&ch);
            eval_interval_grad_live_in(tape, ctx, part.b, &ch, &live, &mut g);
        }
    }
    let (ch_ref, live_ref) = at.map_or((&ch[..], &live[..]), |at| (at.ch, at.live));
    if !part.clamps.is_empty() {
        match pre_vals {
            Some(None) => {
                put_g(g);
                if at.is_none() {
                    put_ch(ch);
                }
                return vec![2; dirs.len()];
            }
            Some(Some(vals)) => {
                ink_core::sign::within(&mut g, vals, Some(live_ref));
            }
            None => {
                *read += tape.work(Pass::Box);
                let mut vals = take_vals();
                // No point is in it.
                if eval_interval_clamped(tape, ctx, part.b, &part.clamps, &mut vals).is_none() {
                    put_vals(vals);
                    put_g(g);
                    if at.is_none() {
                        put_ch(ch);
                    }
                    return vec![2; dirs.len()];
                }
                ink_core::sign::within(&mut g, &vals, Some(live_ref));
                put_vals(vals);
            }
        }
    }
    let sheets = tape.sheets_live(ch_ref, &g, live_ref.to_vec());
    let mut scratch = take_scratch();
    let mut w: Vec<i8> = dirs
        .iter()
        .map(|&d| {
            *read += sheets.reads();
            match sheets.way_in(d, &mut scratch) {
                (Sheet::One, w) => w,
                _ => 0,
            }
        })
        .collect();
    put_scratch(scratch);
    let open: Vec<usize> = (0..dirs.len()).filter(|&k| w[k] == 0).collect();
    if depth > 0 && !open.is_empty() {
        let own = Bounds { ch: ch_ref, live: live_ref, g: &g };
        let found = split_in(tape, ctx, part, Some(&own), &open.iter().map(|&k| dirs[k]).collect::<Vec<_>>(), depth, ls, false, read);
        open.iter().zip(found).for_each(|(&k, f)| w[k] = f);
    }
    put_g(g);
    if at.is_none() {
        put_ch(ch);
    }
    w
}

/// Where the part is cut: a plane square to an axis, or the face where a value read
/// in several places is c.
#[derive(Clone, Copy)]
enum Cut {
    Axis(usize),
    Level(usize),
}

/// A cut square to an axis first; a direction it leaves open, then by a face at an angle:
/// the first level to cut a part may be no face of it, so each of a few in turn.
#[cfg(test)]
pub(super) fn split(tape: &Tape, ctx: &Ctx, part: &Part, at: Option<&Bounds>, dirs: &[V3], depth: usize, ls: &[(u32, f64)], read: &mut usize) -> Vec<i8> {
    split_in(tape, ctx, part, at, dirs, depth, ls, false, read)
}

#[allow(clippy::too_many_arguments)]
fn split_in(tape: &Tape, ctx: &Ctx, part: &Part, at: Option<&Bounds>, dirs: &[V3], depth: usize, ls: &[(u32, f64)], any_only: bool, read: &mut usize) -> Vec<i8> {
    let b = part.b;
    let plane = ls.iter().find_map(|&(i, c)| ink_core::sign::axis(tape, i as usize).filter(|&k| b[k].lo < c && c < b[k].hi).map(|k| (Cut::Axis(k), c)));
    let mut cuts: [(Cut, f64); LEVELS + 1] = [(Cut::Axis(0), 0.0); LEVELS + 1];
    let mut n_cuts = 0usize;
    if let Some(p) = plane {
        cuts[n_cuts] = p;
        n_cuts += 1;
    }
    if let Some(at) = at {
        let every = take_ch(tape.len());
        let mut added = 0usize;
        for &(i, c) in ls {
            let i = i as usize;
            if ink_core::sign::axis(tape, i).is_none() && at.live[i] && at.g[i].v.lo < c && c < at.g[i].v.hi && tape.continuous(i, &every) {
                cuts[n_cuts] = (Cut::Level(i), c);
                n_cuts += 1;
                added += 1;
                if added == LEVELS {
                    break;
                }
            }
        }
        put_ch(every);
    }
    let mut out = vec![0; dirs.len()];
    let mut level_base: Option<Option<LevelBase>> = None;
    for &cut in &cuts[..n_cuts] {
        let open: Vec<usize> = (0..dirs.len()).filter(|&q| out[q] == 0).collect();
        if open.is_empty() {
            break;
        }
        let open_dirs: Vec<V3> = open.iter().map(|&q| dirs[q]).collect();
        let found = split_at(tape, ctx, part, at, cut, &open_dirs, depth, ls, any_only, &mut level_base, read);
        let mut any_hit = false;
        for (&q, f) in open.iter().zip(found) {
            out[q] = f;
            any_hit |= f != 0;
        }
        if any_only && any_hit {
            break;
        }
    }
    if let Some(Some(lb)) = level_base {
        put_vals(lb.vals);
    }
    out
}

/// The faces at an angle a part is cut by, each in turn.
const LEVELS: usize = 3;

/// `at` is the part's box's. A value that is continuous and whose rate along d keeps
/// one sign over the box rises (or falls) all along each line along d: the line is
/// in the part below its level, then in the part above, each over one stretch.
#[allow(clippy::too_many_arguments)]
fn split_at(
    tape: &Tape,
    ctx: &Ctx,
    part: &Part,
    at: Option<&Bounds>,
    (cut, c): (Cut, f64),
    dirs: &[V3],
    depth: usize,
    ls: &[(u32, f64)],
    any_only: bool,
    level_base: &mut Option<Option<LevelBase>>,
    read: &mut usize,
) -> Vec<i8> {
    let b = part.b;
    let (mut lower, mut upper) = (part.clone(), part.clone());
    match cut {
        Cut::Axis(k) => {
            lower.b[k] = I::new(b[k].lo, c);
            upper.b[k] = I::new(c, b[k].hi);
        }
        Cut::Level(i) => {
            lower.clamps.push((i, I::new(f64::NEG_INFINITY, c)));
            upper.clamps.push((i, I::new(c, f64::INFINITY)));
        }
    }
    let parts = [lower, upper];
    // The parts of a box cut at a level share its bounds.
    let shared = at.filter(|_| matches!(cut, Cut::Level(_)));
    let rounding = std::cell::OnceCell::new();
    let rounding = |i: usize, at: &Bounds| *rounding.get_or_init(|| tape.rounding(i, &|j| at.live[j].then(|| at.g[j].v)));
    // Along d, the cut's value rises (above 0), falls, or keeps still (0: a line along d stays in one part). None:
    // unknown, or a face whose value's rounding may turn two samples' order.
    let rise = |d: V3| -> Option<f64> {
        match cut {
            Cut::Axis(k) => Some(d[k]),
            Cut::Level(i) => {
                let at = at?;
                if !(part.min_gap > 0.0) {
                    return None;
                }
                let scale = d[0].abs().max(d[1].abs()).max(d[2].abs());
                if !(scale > 0.0 && scale.is_finite()) {
                    return None;
                }
                use ink_core::interval::{add_up, div_o, mag, mul_up, sqrt_up};
                let s = I::point(scale);
                let u: [I; 3] = [div_o(I::point(d[0]), s), div_o(I::point(d[1]), s), div_o(I::point(d[2]), s)];
                let g = at.g[i].d;
                let r = add_o(add_o(mul_o(g[0], u[0]), mul_o(g[1], u[1])), mul_o(g[2], u[2]));
                let (way, rate) = if r.lo > 0.0 {
                    (1.0, r.lo)
                } else if r.hi < 0.0 {
                    (-1.0, -r.hi)
                } else {
                    return None;
                };
                let [m0, m1, m2] = u.map(mag);
                let norm_u = sqrt_up(add_up(add_up(mul_up(m0, m0), mul_up(m1, m1)), mul_up(m2, m2)));
                let lhs = mul_up(mul_up(2.0, rounding(i, at)?), norm_u);
                let rhs = mul_o(I::point(rate), I::point(part.min_gap)).lo;
                (lhs.is_finite() && rhs.is_finite() && lhs < rhs).then_some(way)
            }
        }
    };
    let rises: Vec<Option<f64>> = dirs.iter().map(|&d| rise(d)).collect();
    let mut out = vec![0; dirs.len()];
    let active_idx: Vec<usize> = rises.iter().enumerate().filter_map(|(q, r)| r.is_some().then_some(q)).collect();
    if active_idx.is_empty() {
        return out;
    }
    let active_dirs: Vec<V3> = active_idx.iter().map(|&q| dirs[q]).collect();
    // Lazily evaluate clamped SSA values once per half for `Cut::Level`, sharing
    // parent `rot_tight`, `base_vals[..cut_i]`, and `live` between `is_air` and `ways`.
    let level_cut = match cut {
        Cut::Level(i) => Some(i),
        Cut::Axis(_) => None,
    };
    if level_cut.is_some() && level_base.is_none() {
        let rot = rotation_tights(tape, ctx, part.b);
        let mut vals = take_vals();
        if eval_interval_clamped_ssa(tape, ctx, part.b, &part.clamps, &rot, 0, None, &mut vals).is_some() {
            let mut live = Vec::new();
            ink_core::sign::live_from_vals(tape, &vals, &part.clamps, &mut live);
            *level_base = Some(Some(LevelBase { rot, vals, live }));
        } else {
            put_vals(vals);
            *level_base = Some(None);
        }
    }
    if level_cut.is_some() && level_base.as_ref().is_some_and(Option::is_none) {
        return vec![2; dirs.len()];
    }
    let lb_ref = level_base.as_ref().and_then(Option::as_ref);
    let mut part_vals: [Option<Option<Vec<I>>>; 2] = [None, None];
    fn eval_half_vals<'a>(
        tape: &Tape,
        ctx: &Ctx,
        part: &Part,
        level_cut: Option<usize>,
        lb_ref: Option<&LevelBase>,
        slot_opt: &'a mut Option<Option<Vec<I>>>,
        read: &mut usize,
    ) -> Option<Option<&'a [I]>> {
        let cut_i = level_cut?;
        let lb = lb_ref?;
        let slot = slot_opt.get_or_insert_with(|| {
            *read += tape.work(Pass::Box);
            let mut vals = take_vals();
            vals.clear();
            vals.extend_from_slice(&lb.vals);
            let use_live = lb.live.get(cut_i).copied().unwrap_or(false).then_some(lb.live.as_slice());
            if eval_interval_clamped_ssa(tape, ctx, part.b, &part.clamps, &lb.rot, cut_i, use_live, &mut vals).is_some() {
                Some(vals)
            } else {
                put_vals(vals);
                None
            }
        });
        Some(slot.as_deref())
    }
    let mut halves: [Option<Vec<i8>>; 2] = [None, None];
    let mut airs: [Option<bool>; 2] = [None, None];
    let mut solids: [Option<bool>; 2] = [None, None];
    for (aq, &q) in active_idx.iter().enumerate() {
        let rise = rises[q].unwrap();
        // d along the plane: each line along d stays in one half, so the halves need only agree.
        if rise == 0.0 {
            let wl = halves[0].get_or_insert_with(|| {
                let pv = eval_half_vals(tape, ctx, &parts[0], level_cut, lb_ref, &mut part_vals[0], read);
                ways(tape, ctx, &parts[0], shared, pv, &active_dirs, depth - 1, ls, read)
            })[aq];
            let wu = halves[1].get_or_insert_with(|| {
                let pv = eval_half_vals(tape, ctx, &parts[1], level_cut, lb_ref, &mut part_vals[1], read);
                ways(tape, ctx, &parts[1], shared, pv, &active_dirs, depth - 1, ls, read)
            })[aq];
            let agreed = match (wl, wu) {
                (0, _) | (_, 0) => 0,
                (2, w) | (w, 2) => w,
                (a, b) if a == b => a,
                _ => 0,
            };
            if agreed != 0 {
                out[q] = agreed;
                if any_only {
                    break;
                }
                continue;
            }
        }
        let mut hit = false;
        for (air, other, s) in [(0, 1, -1.0), (1, 0, 1.0)] {
            let is_air = *airs[air].get_or_insert_with(|| {
                let p = &parts[air];
                if p.clamps.is_empty() {
                    *read += 2 * tape.work(Pass::Box);
                    ink_core::sign::air(tape, ctx, p.b)
                } else if let Some(pv) = eval_half_vals(tape, ctx, p, level_cut, lb_ref, &mut part_vals[air], read) {
                    *read += tape.work(Pass::Box);
                    pv.is_none_or(|v| v[v.len() - 1].none_inside())
                } else {
                    *read += 2 * tape.work(Pass::Box);
                    let mut vals = take_vals();
                    let ok = eval_interval_clamped(tape, ctx, p.b, &p.clamps, &mut vals).is_none_or(|r| r.none_inside());
                    put_vals(vals);
                    ok
                }
            });
            if !is_air {
                continue;
            }
            let toward = rise * s;
            let mut w = halves[other].get_or_insert_with(|| {
                let pv = eval_half_vals(tape, ctx, &parts[other], level_cut, lb_ref, &mut part_vals[other], read);
                ways(tape, ctx, &parts[other], shared, pv, &active_dirs, depth - 1, ls, read)
            })[aq];
            if w == 0
                && *solids[other].get_or_insert_with(|| {
                    let p = &parts[other];
                    let h = p.b;
                    if !p.clamps.is_empty() {
                        *read += 5 * tape.work(Pass::Box);
                        return ink_core::sign::solid_where(tape, ctx, h, &p.clamps);
                    }
                    let at = |c: usize, a: usize| match c {
                        8 => h[a].mid(),
                        _ if c >> a & 1 == 0 => h[a].lo,
                        _ => h[a].hi,
                    };
                    let pts: [V3; 9] = std::array::from_fn(|c| std::array::from_fn(|a| at(c, a)));
                    let mut v = Vec::with_capacity(9);
                    *read += 9 * tape.work(Pass::Point);
                    ink_core::eval::eval_points(tape, ctx, &pts, &mut v);
                    !v.iter().any(|&x| x > 0.0) && {
                        *read += 4 * tape.work(Pass::Box);
                        ink_core::sign::solid(tape, ctx, h)
                    }
                })
            {
                w = 2;
            }
            out[q] = match w {
                w @ (1 | -1) if toward == 0.0 || f64::from(w) * toward > 0.0 => w,
                2 if toward == 0.0 => 2,
                2 => {
                    if toward > 0.0 {
                        1
                    } else {
                        -1
                    }
                }
                _ => 0,
            };
            if any_only && out[q] != 0 {
                hit = true;
            }
            break;
        }
        if hit {
            break;
        }
    }
    for pv in part_vals.into_iter().flatten().flatten() {
        put_vals(pv);
    }
    out
}

pub(super) fn resolve_untried(bricks: &mut [Brick], by_brick: &std::collections::HashMap<usize, Vec<u16>>, ctx: &Ctx, grid: &Grid, ran: &Ran) -> Vec<[i64; 3]> {
    bricks
        .par_iter_mut()
        .enumerate()
        .filter_map(|(bi, b)| {
            let ks = by_brick.get(&bi)?;
            let (mut only, mut blocks) = (vec![false; (B * B * B) as usize], vec![0u8; (B * B * B) as usize]);
            let mut any = false;
            for &k in ks {
                if let Some(&(_, tried)) = b.untried.iter().find(|&&(u, _)| u == k) {
                    (only[k as usize], blocks[k as usize], any) = (true, tried, true);
                }
            }
            let tape = b.tape.clone().filter(|_| any)?;
            let pts: Vec<V3> = (0..N * N * N).map(|q| grid.pos([b.i0[0] + (q % N) as i64, b.i0[1] + (q / N % N) as i64, b.i0[2] + (q / (N * N)) as i64])).collect();
            let crossed: Vec<bool> = (0..(B * B * B) as usize)
                .map(|k| {
                    let (i, j, l) = (k % B as usize, k / B as usize % B as usize, k / (B * B) as usize);
                    let at = |c: usize| b.vals[vidx(i + (c & 1), j + (c >> 1 & 1), l + (c >> 2 & 1))];
                    (0..8).all(|c| !at(c).is_nan()) && (1..8).any(|c| inside(at(c)) != inside(at(0)))
                })
                .collect();
            let mut p = Proofs { only: Some((&only, &blocks)), root_focused: true, ..Default::default() };
            unshown(&tape, ctx, grid, &pts, &b.vals, &crossed, [0; 3], B as usize, false, false, 16, &mut p);
            ran.tapes.fetch_add(p.tapes, std::sync::atomic::Ordering::Relaxed);
            ran.boxes.fetch_add(p.read, std::sync::atomic::Ordering::Relaxed);
            b.untried.retain(|&(k, _)| !only[k as usize]);
            let failed: Vec<[i64; 3]> = p.open.iter().map(|&(k, _, _)| cell_of(b.i0, k)).collect();
            for (k, state, t) in p.open {
                b.open.push((k, state));
                b.thin.push(t);
            }
            Some(failed)
        })
        .flatten()
        .collect()
}
