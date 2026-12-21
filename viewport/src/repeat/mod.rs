//! A repeated shape, a cell at a time. std's `repeat-linear` and
//! `repeat-polar` draw n copies for the cost of one by warping space: a
//! point is taken to its copy's frame by the whole number of periods it is
//! from copy 0, a `floor` (clamped, for a row; of an `atan2`, about an
//! axis). Over all of space that floor is every copy at once: its range
//! over a box is every index, the warped point's range every copy's, and
//! nothing downstream is decided, fitted exactly or bounded in slope.
//!
//! Over one cell it is one copy, or two. `collapse` rewrites a formula for
//! a cell into what it is there:
//!
//! 1. **One index.** A floor whose operand's range, widened by the f32
//!    error below, lies in one [k, k + 1) is the constant k at every point
//!    of the cell, in the kernel's doubles and in a shader's f32 alike. The
//!    clamp and the offsets k dx fold (the same double operations the
//!    formula ran, run once: the value is the formula's, bit for bit), and
//!    the warp is a translation.
//! 2. **A turn.** With its floor a constant the polar warp's angle is
//!    theta + q, theta = atan2(y, x) and q a constant, and
//!    r cos(theta + q) = x cos q - y sin q, r sin(theta + q) = y cos q + x sin q
//!    for r = sqrt(x^2 + y^2), at the axis too (both sides 0): the warp is
//!    a rotation, no atan2, sine or cosine left. `Ang` carries p theta + q
//!    through the constants it is scaled and offset by; the rewrite is
//!    taken where |p - 1| <= `TURN`, so the rewritten point is within
//!    2^-38 r of the formula's (p's rounding, the snap of `turn`), less
//!    than the formula's own doubles are from its real numbers.
//! 3. **A few indices** (to `cases` outcomes). Each index is tried as a
//!    constant, and each side of atan2's cut where the cell crosses it (x
//!    below 0 throughout, y through 0: theta near pi above, near -pi
//!    below). Outcomes that come to the same steps are one: a row's end,
//!    where every index clamps to the last copy; the cut, where the index
//!    moves by n and the turn by a whole one; a seam the shape is far
//!    from, once each side's mins and maxes are decided. Those left are
//!    joined by selects on the side of each seam: operand - k for a floor
//!    (negative exactly where the floor is below k: a subtraction's sign is
//!    exact), y for the cut, and for a polar seam the side of its ray,
//!    cos(b) y - sin(b) x = r sin(theta - b), which has theta - b's sign
//!    within a quarter turn. A point within rounding of a seam may be given
//!    the copy on its other side, as the formula's own floor may.
//!
//! Nothing is decided on a range alone. Each step carries its interval
//! (the kernel's, outward rounded) and a bound on how far a shader's f32
//! arithmetic may be from it (`bound`: `ROUND` of the result a step, the
//! operands' errors carried through; paint.rs prunes by the same). A floor
//! is one index, and a min, max or select one operand, only where the
//! range and the error together leave no other: a cell within the error
//! of a seam is a cell on it. So no crossing is dropped: at every point of
//! the cell the rewritten steps are the formula's own, with the branches
//! it takes there.
use crate::compiled::{BINARY, UNARY};
use crate::fit::Step;
use crate::ink_open::program::{Node, Program};
use ink_core::interval::{self, I};
use std::collections::HashMap;
use std::f64::consts::PI;

mod maker;
mod seam;
#[cfg(test)]
mod tests;

pub(crate) use seam::slope;

use maker::{Ang, Maker, State};

/// What one f32 step of a shader may be off by, a share of its result:
/// eight units in the last place (WGSL's division and square root are
/// within 2.5, a fused multiply-add nearer than the two it replaces).
pub(crate) const ROUND: f64 = 1.0 / (1u64 << 20) as f64;
/// Absolute error floor for f32 flush-to-zero / subnormal underflow on GPUs.
const UNDERFLOW: f64 = f32::MIN_POSITIVE as f64;
/// Finite f32 ceiling above which intermediate values can overflow to infinity.
const OVERFLOW: f64 = f32::MAX as f64;
/// WGSL's atan2: within 4096 units in the last place, 2^-10 at pi.
const ATAN2: f64 = 1.0 / 1024.0;
/// WGSL's sine and cosine: within 2^-11 over -pi..pi.
const SINCOS: f64 = 1.0 / 2048.0;
/// How far from 1 an angle's scale may have rounded, and how near two turns' cosines and sines are one turn's.
const TURN: f64 = 1.0 / (1u64 << 40) as f64;
/// The indices a floor is tried at, at most.
const INDICES: f64 = 4.0;

/// A step's range over the cell, and how far f32 arithmetic may be from it.
pub(crate) type Bound = (I, f64);
const UNKNOWN: Bound = (I::ENTIRE, f64::INFINITY);

pub(super) fn step_arity(op: u8) -> usize {
    if op < 5 { 0 } else { 1 + (op >= 15) as usize + (op >= 24) as usize }
}

fn mag(i: I) -> f64 {
    i.lo.abs().max(i.hi.abs())
}

fn least(i: I) -> f64 {
    if i.lo > 0.0 {
        i.lo
    } else if i.hi < 0.0 {
        -i.hi
    } else {
        0.0
    }
}

fn neg(i: I) -> I {
    I::new(-i.hi, -i.lo)
}

/// Whether a point of the cell, or f32's of it, may be on atan2's cut (y 0, x at or below 0).
fn at_cut((y, ey): Bound, (x, ex): Bound) -> bool {
    !(x.lo - ex > 0.0 || y.lo - ey > 0.0 || y.hi + ey < 0.0)
}

/// How far f32's atan2 may be from the real one's, for operands this far off: the angle
/// moves by at most the operands' errors over the least radius, off the cut.
fn atan2_error(y: Bound, x: Bound) -> f64 {
    let slack = y.1 + x.1;
    let far = least(y.0).hypot(least(x.0)) - slack;
    if far > 0.0 && !at_cut(y, x) { slack / far + ATAN2 } else { f64::INFINITY }
}

/// The range of an arithmetic step (5..=18, 21..=23) and its f32 error, from its operands':
/// f32's value of the step is in the range widened by the error, given its operands' are in
/// theirs. Infinite where no bound is known (an exponential, a power, a sine past -pi..pi,
/// atan2 on its cut).
pub(crate) fn bound(op: u8, a: Bound, b: Bound) -> Bound {
    let ((va, ea), (vb, eb)) = (a, b);
    let round = |r: I| ROUND * mag(r) + UNDERFLOW;
    let un = || interval::un(UNARY[op as usize - 5], va);
    let bin = || interval::bin(BINARY[op as usize - 15], va, vb).0;
    let (r, e) = match op {
        5 | 6 => (un(), ea),
        7 => {
            let r = un();
            let lo = va.lo - ea;
            let e = if lo > 0.0 { ea / (2.0 * lo.sqrt()) } else { f64::INFINITY };
            (r, e.min(ea.sqrt()) + round(r))
        }
        8 => {
            let r = un();
            (r, ea * (2.0 * mag(va) + ea) + round(r))
        }
        11 | 12 => (un(), if mag(va) + ea <= PI { ea + SINCOS } else { f64::INFINITY }),
        // (f32's floor is a whole number among those of its operand's range and error: its
        // range is them, exactly.)
        14 if ea.is_finite() => (I::new((va.lo - ea).floor(), (va.hi + ea).floor()), 0.0),
        14 => (un(), f64::INFINITY),
        9 | 10 | 13 => (un(), f64::INFINITY),
        15 | 16 => {
            let r = bin();
            (r, ea + eb + round(r))
        }
        23 => {
            let r = bin();
            let ma = (va.hi + ea).max(0.0);
            let mb = (vb.hi + eb).max(0.0);
            let e = if ma * ma + mb * mb < OVERFLOW * 0.5 { ea + eb + round(r) + 2.0 * UNDERFLOW.sqrt() } else { f64::INFINITY };
            (r, e)
        }
        17 => {
            let r = bin();
            (r, ea * mag(vb) + eb * mag(va) + ea * eb + round(r))
        }
        18 => {
            let r = bin();
            let low = if vb.lo > 0.0 { vb.lo - eb } else { -vb.hi - eb };
            let e = if low > 0.0 { (ea + mag(r) * eb) / low } else { f64::INFINITY };
            (r, e + round(r))
        }
        21 => (bin(), atan2_error(a, b)),
        _ => (bin(), f64::INFINITY),
    };
    let e = if e.is_nan() || (mag(r) + e).partial_cmp(&OVERFLOW) != Some(std::cmp::Ordering::Less) { f64::INFINITY } else { e };
    (r, e)
}

/// The steps the roots need, as made.
pub(crate) struct Collapsed {
    pub code: Vec<Step>,
}

#[derive(Default)]
struct PassBuf {
    out: Vec<Step>,
    seen: HashMap<(u8, u32, u32, u32, u64), u32, ink_core::hash::MixHash>,
    ang: Vec<Ang>,
    turns: Vec<(f64, f64)>,
    st_id: Vec<u32>,
    st_val: Vec<Bound>,
}

impl PassBuf {
    fn clear(&mut self) {
        self.out.clear();
        self.seen.clear();
        self.ang.clear();
        self.turns.clear();
    }

    fn reclaim(&mut self, m: Maker<'_>, st: State) {
        self.out = m.out;
        self.seen = m.seen;
        self.ang = m.ang;
        self.turns = m.turns;
        self.st_id = st.id;
        self.st_val = st.val;
    }

    fn trim(&mut self) {
        if self.seen.capacity() > 16_384 {
            self.seen = HashMap::default();
            self.out = Vec::new();
            self.ang = Vec::new();
            self.st_id = Vec::new();
            self.st_val = Vec::new();
        }
    }
}

#[derive(Default)]
struct CollapseScratch {
    need: Vec<bool>,
    a: PassBuf,
    b: PassBuf,
    kept: Vec<bool>,
    to: Vec<u32>,
}

/// The formula over the cell with each floor that is one index there a constant, each polar
/// warp so fixed a turn, and each min, max and select decided there taken; where a floor is
/// a few indices or the cell crosses atan2's cut, one formula an outcome, joined by selects,
/// if the outcomes are `cases` at most. None where nothing changes (no floor among the
/// steps the roots need, or none settled).
///
/// `shared`: the steps are kept among those of other cells (a shader's variants, a paint's
/// leaves: a few, each many cells'). A row's floor of one index then stays a floor, its
/// range the index: a constant would make every copy's steps its own, twenty where one
/// served. A turn is still taken: its steps are a wedge's own, and no atan2, sine or cosine.
pub(crate) fn collapse(code: &[Step], roots: &[u32], lo: [f64; 3], hi: [f64; 3], cases: usize, shared: bool) -> Option<Collapsed> {
    let mut out_code = Vec::new();
    let mut out_roots = Vec::new();
    collapse_into(code, roots, lo, hi, cases, shared, &mut out_code, &mut out_roots).then_some(Collapsed { code: out_code })
}

/// Same as `collapse`, writing into caller-provided buffers so hot callers (`paint/prune.rs`)
/// reuse allocations across tens of thousands of prune probes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collapse_into(code: &[Step], roots: &[u32], lo: [f64; 3], hi: [f64; 3], cases: usize, shared: bool, out_code: &mut Vec<Step>, out_roots: &mut Vec<u32>) -> bool {
    thread_local! {
        static SCRATCH: std::cell::RefCell<CollapseScratch> = std::cell::RefCell::new(CollapseScratch::default());
    }
    SCRATCH.with(|cell| {
        let (mut spare, mut lent) = (CollapseScratch::default(), cell.try_borrow_mut());
        let sc = lent.as_deref_mut().unwrap_or(&mut spare);
        let n = code.len();
        sc.need.clear();
        sc.need.resize(n, false);
        roots.iter().for_each(|&r| sc.need[r as usize] = true);
        let mut floors = false;
        for k in (0..n).rev() {
            if sc.need[k] {
                let s = code[k];
                floors |= s.op == 14;
                [s.a, s.b, s.c][..step_arity(s.op)].iter().for_each(|&j| sc.need[j as usize] = true);
            }
        }
        if !floors {
            return false;
        }
        let need: &[bool] = &sc.need;
        let run_pass = |mut buf: PassBuf, left: usize, prove_seams: bool, max_leaves: Option<usize>| {
            buf.clear();
            buf.st_id.clear();
            buf.st_id.resize(n, 0);
            buf.st_val.clear();
            let mut st = State { id: buf.st_id, val: buf.st_val };
            let mut m = Maker {
                code,
                roots,
                need,
                lo,
                hi,
                out: buf.out,
                seen: buf.seen,
                ang: buf.ang,
                turns: buf.turns,
                shared,
                decide: true,
                left,
                wide: false,
                prove_seams,
                max_leaves,
                leaf_set: Vec::new(),
                aborted: false,
                changed: false,
            };
            let tree = m.run(&mut st, 0);
            (m, st, tree)
        };
        // (A floor of a few indices or the cut, met: tried at twice the outcomes wanted, as a
        // row's end and the cut are several that come to one.)
        let (mut m, mut st, mut tree) = run_pass(std::mem::take(&mut sc.a), 0, false, None);
        let mut used_b = false;
        if m.wide {
            let (mut tried, st_b, outcomes) = run_pass(std::mem::take(&mut sc.b), 2 * cases.max(2), cases > 1, Some(cases));
            if !tried.aborted {
                let mut found = Vec::new();
                outcomes.leaves(&mut found);
                if found.len() <= cases {
                    tried.changed |= found.len() > 1;
                    sc.a.reclaim(m, st);
                    (m, st, tree) = (tried, st_b, outcomes);
                    used_b = true;
                } else {
                    sc.b.reclaim(tried, st_b);
                }
            } else {
                sc.b.reclaim(tried, st_b);
            }
        }
        let result = if !m.changed {
            false
        } else {
            out_roots.clear();
            for r in 0..roots.len() {
                out_roots.push(m.join(&tree, r));
            }
            let out_len = m.out.len();
            sc.kept.clear();
            sc.kept.resize(out_len, false);
            out_roots.iter().for_each(|&r| sc.kept[r as usize] = true);
            for k in (0..out_len).rev() {
                if sc.kept[k] {
                    let s = m.out[k];
                    [s.a, s.b, s.c][..step_arity(s.op)].iter().for_each(|&j| sc.kept[j as usize] = true);
                }
            }
            sc.to.clear();
            sc.to.resize(out_len, u32::MAX);
            out_code.clear();
            out_code.reserve(sc.kept.iter().filter(|&&k| k).count());
            for k in (0..out_len).filter(|&k| sc.kept[k]) {
                let mut s = m.out[k];
                if s.op >= 5 {
                    s.a = sc.to[s.a as usize];
                }
                if s.op >= 15 {
                    s.b = sc.to[s.b as usize];
                }
                if s.op >= 24 {
                    s.c = sc.to[s.c as usize];
                }
                sc.to[k] = out_code.len() as u32;
                out_code.push(s);
            }
            for r in out_roots.iter_mut() {
                *r = sc.to[*r as usize];
            }
            true
        };
        if used_b {
            sc.b.reclaim(m, st);
        } else {
            sc.a.reclaim(m, st);
        }
        // Cap retained scratch so rare huge formulas don't pin memory across threads.
        sc.a.trim();
        sc.b.trim();
        result
    })
}

/// `collapse` of a program (its last step its root).
pub(crate) fn collapse_program(p: &Program, lo: [f64; 3], hi: [f64; 3], cases: usize, shared: bool) -> Option<Program> {
    if !p.code.iter().any(|n| n.op == 14) {
        return None;
    }
    let code: Vec<Step> = p.code.iter().map(|n| Step { op: n.op, a: n.a as u32, b: n.b as u32, c: n.c as u32, v: n.v }).collect();
    let made = collapse(&code, &[code.len() as u32 - 1], lo, hi, cases, shared)?;
    Some(Program { code: made.code.iter().map(|s| Node { op: s.op, a: s.a as usize, b: s.b as usize, c: s.c as usize, v: s.v }).collect() })
}
