use crate::compiled::{BINARY, Step, arity, plain};
use crate::repeat::bound;
use ink_core::interval::{self, I};
use std::sync::Arc;

/// A tie at zero can choose between +0 and -0, observable through atan2.
/// An infinite error is never evidence of separation.
#[inline(always)]
pub(super) fn ordered(upper: f64, lower: f64) -> bool {
    upper < lower || upper == lower && upper != 0.0 && upper.is_finite()
}

#[inline(always)]
pub(super) fn alike(code: &[Step], b: u32, c: u32) -> bool {
    let (x, y) = (code[b as usize], code[c as usize]);
    b == c || x.op == 0 && y.op == 0 && plain(x.v).to_bits() == plain(y.v).to_bits()
}

/// An entire polar sector may have one floor index. Replace only that index:
/// rewriting radius * cos(angle) as a rotation changes f32 rounding, and even
/// one ulp can flip a later select. Keep floor(-0) when its sign is uncertain.
fn fixed_floor(s: Step, k: usize, v: &[I], err: &[f64]) -> bool {
    s.op == 14 && err[k] == 0.0 && v[k].lo == v[k].hi && (v[k].lo != 0.0 || v[s.a as usize].lo > err[s.a as usize])
}

pub(super) type AxisCut = (usize, f32, [f32; 3], [f32; 3]);

/// Candidate midpoint cuts along every coordinate axis read by `code`.
pub(super) fn axis_cuts(code: &[Step], lo: [f32; 3], hi: [f32; 3]) -> ([AxisCut; 3], usize) {
    let mut reads = [false; 3];
    for s in code {
        if (1..=3).contains(&s.op) {
            reads[s.op as usize - 1] = true;
            if reads[0] && reads[1] && reads[2] {
                break;
            }
        }
    }
    let mut buf = [(0, 0.0, [0.0; 3], [0.0; 3]); 3];
    let mut n = 0;
    for axis in 0..3 {
        if !reads[axis] {
            continue;
        }
        let mid = (lo[axis] + hi[axis]) * 0.5;
        if !(mid > lo[axis] && mid < hi[axis]) {
            continue;
        }
        let (mut l_hi, mut r_lo) = (hi, lo);
        l_hi[axis] = mid.next_down();
        r_lo[axis] = mid;
        buf[n] = (axis, mid, l_hi, r_lo);
        n += 1;
    }
    (buf, n)
}

/// Minimum `steps(left) + steps(right)` across all splittable axes, without allocating output step vecs.
pub(super) fn min_cut_steps(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool) -> Option<usize> {
    let (axes, n) = axis_cuts(code, lo, hi);
    axes[..n].iter().map(|&(_, _, l_hi, r_lo)| prune_steps(code, roots, lo, l_hi, polar) + prune_steps(code, roots, r_lo, hi, polar)).min()
}

pub(super) fn prune_steps(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool) -> usize {
    SCRATCH.with_borrow_mut(|s| eval_and_mark(s, code, roots, lo, hi, polar))
}

pub(super) struct Pruned {
    pub(super) code: Arc<Vec<Step>>,
    pub(super) roots: [i32; 6],
    pub(super) range: I,
    pub(super) changed: bool,
    pub(super) prunable: bool,
}

/// The steps the roots need over the box, each select, min and max decided
/// there read through to the operand it takes. A step's interval bounds the
/// real number its steps make of the shader's f32 constants over the box;
/// `err` bounds how far the shader's f32 arithmetic is from it (each
/// rounding a share of the result's size, propagated through the step: repeat.rs
/// `bound`; none
/// for a coordinate, a constant, a sign, min or max), so an operand is
/// decided only where it is apart by more than that.
#[cfg(test)]
pub(super) fn prune(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool) -> (Vec<Step>, [i32; 6], I) {
    let shared = Arc::new(code.to_vec());
    let out = prune_shared(&shared, roots, lo, hi, polar, false);
    (Arc::unwrap_or_clone(out.code), out.roots, out.range)
}

/// Like `prune`, but shares `code` via `Arc::clone` with zero allocation when no step is
/// simplified or dropped, and optionally proves whether any sub-box can ever simplify the result.
pub(super) fn prune_shared(code: &Arc<Vec<Step>>, roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool, check_prunable: bool) -> Pruned {
    SCRATCH.with_borrow_mut(|s| prune_shared_in(s, code, roots, lo, hi, polar, check_prunable))
}

/// A thread's room for `prune`, kept between calls: a cell's cuts prune
/// its paint a few times over, on every thread at once (`split`).
#[derive(Default)]
struct Scratch {
    v: Vec<I>,
    err: Vec<f64>,
    rep: Vec<u32>,
    need_val: Vec<bool>,
    need_sign: Vec<bool>,
    to: Vec<u32>,
    always_inf: Vec<bool>,
    mono: Vec<bool>,
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = Default::default();
}

fn eval_and_mark(room: &mut Scratch, code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool) -> usize {
    let n = code.len();
    let Scratch { v, err, rep, need_val, need_sign, .. } = room;
    #[cfg(target_arch = "x86_64")]
    let ran_fma = if std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: CPU support for `fma` was checked immediately above.
        unsafe { super::fma::eval_prune_fma(code, lo, hi, v, err, rep) };
        true
    } else {
        false
    };
    #[cfg(not(target_arch = "x86_64"))]
    let ran_fma = false;
    if !ran_fma {
        v.clear();
        err.clear();
        rep.clear();
        rep.extend(0..n as u32);
        for (k, s) in code.iter().enumerate() {
            let (a, b, c) = (s.a as usize, s.b as usize, s.c as usize);
            let (r, e, take) = match s.op {
                0 => (I::point(plain(s.v) as f64), 0.0, None),
                1..=3 => (I::new(lo[s.op as usize - 1] as f64, hi[s.op as usize - 1] as f64), 0.0, None),
                19 | 20 => {
                    let (x, y) = if s.op == 19 { (v[a], v[b]) } else { (I::new(-v[a].hi, -v[a].lo), I::new(-v[b].hi, -v[b].lo)) };
                    let take = if ordered(x.hi + err[a], y.lo - err[b]) {
                        Some(a)
                    } else if ordered(y.hi + err[b], x.lo - err[a]) {
                        Some(b)
                    } else {
                        None
                    };
                    (interval::bin(BINARY[s.op as usize - 15], v[a], v[b]).0, err[a].max(err[b]), take)
                }
                24 => {
                    // (Two pieces of one finish: the nearer's is the other's.)
                    let take = if alike(code, rep[b], rep[c]) || v[a].hi + err[a] < 0.0 {
                        Some(b)
                    } else if v[a].lo - err[a] >= 0.0 {
                        Some(c)
                    } else {
                        None
                    };
                    // (b where b - c < 0, else c, is min(b, c), whose bound is
                    // tighter than either's: so `paint` finds the nearest piece;
                    // c where c - b < 0, else b, is max(b, c).)
                    let q = code[a];
                    let r = match (q.op == 16).then(|| (rep[q.a as usize], rep[q.b as usize])) {
                        Some(d) if d == (rep[b], rep[c]) => interval::bin(BINARY[4], v[b], v[c]).0,
                        Some(d) if d == (rep[c], rep[b]) => interval::bin(BINARY[5], v[b], v[c]).0,
                        _ => interval::select(I::new(v[a].lo - err[a], v[a].hi + err[a]), v[b], v[c]).0,
                    };
                    (r, err[b].max(err[c]), take)
                }
                5..=23 => {
                    let (r, e) = bound(s.op as u8, (v[a], err[a]), if s.op < 15 { (v[a], err[a]) } else { (v[b], err[b]) });
                    (r, e, None)
                }
                _ => (I::ENTIRE, f64::INFINITY, None),
            };
            match take {
                Some(j) => {
                    rep[k] = rep[j];
                    v.push(v[j]);
                    err.push(err[j]);
                }
                None => {
                    v.push(r);
                    err.push(if e.is_nan() { f64::INFINITY } else { e });
                }
            }
        }
    }
    need_val.clear();
    need_val.resize(n, false);
    need_sign.clear();
    need_sign.resize(n, false);
    for &r in roots.iter().filter(|&&r| r >= 0) {
        need_val[rep[r as usize] as usize] = true;
    }
    for k in (0..n).rev() {
        let s = code[k];
        if polar && fixed_floor(s, k, v, err) {
            continue;
        }
        if need_val[k] {
            if s.op == 24 {
                // `select(a, b, c)` only observes the sign (`a < 0`) of its condition.
                need_sign[rep[s.a as usize] as usize] = true;
                need_val[rep[s.b as usize] as usize] = true;
                need_val[rep[s.c as usize] as usize] = true;
            } else {
                for &j in &[s.a, s.b, s.c][..arity(s.op)] {
                    need_val[rep[j as usize] as usize] = true;
                }
            }
        } else if need_sign[k] {
            // Only the sign (`< 0` vs `>= 0`) of node `k` is ever observed:
            // - `min(a, b) < 0` is identical to `b < 0` when `a >= 0` (and to `a < 0` when `b >= 0`).
            // - `max(a, b) < 0` is identical to `b < 0` when `a < 0` (and to `a < 0` when `b < 0`).
            match s.op {
                // A NaN compares nonnegative, but min/max can discard it. Replacing
                // max(-1, NaN) by NaN flips the sign test. Even dropping +1 from
                // min(+1, NaN) can expose a NaN to a later max.
                19 => {
                    let (ra, rb) = (rep[s.a as usize] as usize, rep[s.b as usize] as usize);
                    if err[rb].is_finite() && v[ra].lo - err[ra] >= 0.0 {
                        rep[k] = rb as u32;
                        need_sign[rb] = true;
                        need_sign[k] = false;
                    } else if err[ra].is_finite() && v[rb].lo - err[rb] >= 0.0 {
                        rep[k] = ra as u32;
                        need_sign[ra] = true;
                        need_sign[k] = false;
                    } else {
                        need_sign[ra] = true;
                        need_sign[rb] = true;
                    }
                }
                20 => {
                    let (ra, rb) = (rep[s.a as usize] as usize, rep[s.b as usize] as usize);
                    if err[rb].is_finite() && v[ra].hi + err[ra] < 0.0 {
                        rep[k] = rb as u32;
                        need_sign[rb] = true;
                        need_sign[k] = false;
                    } else if err[ra].is_finite() && v[rb].hi + err[rb] < 0.0 {
                        rep[k] = ra as u32;
                        need_sign[ra] = true;
                        need_sign[k] = false;
                    } else {
                        need_sign[ra] = true;
                        need_sign[rb] = true;
                    }
                }
                24 => {
                    need_sign[rep[s.a as usize] as usize] = true;
                    need_sign[rep[s.b as usize] as usize] = true;
                    need_sign[rep[s.c as usize] as usize] = true;
                }
                _ => {
                    for &j in &[s.a, s.b, s.c][..arity(s.op)] {
                        need_val[rep[j as usize] as usize] = true;
                    }
                }
            }
        }
    }
    (0..n).filter(|&k| (need_val[k] || need_sign[k]) && code[k].op != 0 && !(polar && fixed_floor(code[k], k, v, err))).count()
}

/// Sound proof of whether any sub-box `B' ⊆ B` could ever decide a `min`, `max`, `select`, or
/// polar repeat in the kept steps of `code`.
///
/// Assuming no earlier step is decided on `B'`, `always_inf[k]` holds only when `err'[k]` is
/// guaranteed `+inf` on every `B' ⊆ B`, and `mono[k]` holds only when `v'[k] ⊆ v[k]` is guaranteed
/// on every `B' ⊆ B`. Returning `false` proves that every sub-box of `B` produces the exact same
/// pruned paint, so splitting `B` further can never shed a single step.
fn can_ever_prune(code: &[Step], v: &[I], err: &[f64], always_inf: &mut Vec<bool>, mono: &mut Vec<bool>) -> bool {
    let n = code.len();
    let (mut has_branch, mut has_floor, mut has_atan2, mut any_inf) = (false, false, false, false);
    for k in 0..n {
        match code[k].op {
            19 | 20 | 24 => has_branch = true,
            14 => has_floor = true,
            21 => has_atan2 = true,
            _ => {}
        }
        if !err[k].is_finite() {
            any_inf = true;
        }
    }
    if has_floor && has_atan2 {
        return true;
    }
    if !has_branch {
        return false;
    }
    if !any_inf {
        return true;
    }
    always_inf.clear();
    always_inf.resize(n, false);
    mono.clear();
    mono.resize(n, true);
    for k in 0..n {
        let s = code[k];
        match s.op {
            0..=3 => {}
            5..=8 => {
                let ra = s.a as usize;
                always_inf[k] = always_inf[ra];
                mono[k] = mono[ra];
            }
            9 | 10 | 13 => {
                let ra = s.a as usize;
                always_inf[k] = true;
                mono[k] = mono[ra];
            }
            11 | 12 => {
                let ra = s.a as usize;
                mono[k] = mono[ra];
                always_inf[k] = always_inf[ra] || (mono[ra] && (v[ra].lo > std::f64::consts::PI || v[ra].hi < -std::f64::consts::PI));
            }
            14 => {
                let ra = s.a as usize;
                always_inf[k] = always_inf[ra];
                mono[k] = mono[ra] && (err[ra].is_finite() || always_inf[ra]);
            }
            15..=18 | 21 | 23 => {
                let (ra, rb) = (s.a as usize, s.b as usize);
                always_inf[k] = always_inf[ra] || always_inf[rb];
                mono[k] = mono[ra] && mono[rb];
            }
            19 | 20 => {
                let (ra, rb) = (s.a as usize, s.b as usize);
                // Both value and sign-only pruning require finite errors on both sides.
                if !always_inf[ra] && !always_inf[rb] {
                    return true;
                }
                always_inf[k] = always_inf[ra] || always_inf[rb];
                mono[k] = mono[ra] && mono[rb];
            }
            22 => {
                let (ra, rb) = (s.a as usize, s.b as usize);
                always_inf[k] = true;
                mono[k] = mono[ra] && mono[rb];
            }
            24 => {
                let (ra, rb, rc) = (s.a as usize, s.b as usize, s.c as usize);
                // Sign-only rewrites and fixed sectors can make the arms alike
                // after the forward select test. The next pass drops that select.
                if !always_inf[ra] || alike(code, s.b, s.c) {
                    return true;
                }
                always_inf[k] = always_inf[rb] || always_inf[rc];
                mono[k] = mono[ra] && mono[rb] && mono[rc];
            }
            _ => {
                always_inf[k] = true;
                mono[k] = true;
            }
        }
    }
    false
}

fn prune_shared_in(room: &mut Scratch, input: &Arc<Vec<Step>>, roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], polar: bool, check_prunable: bool) -> Pruned {
    let code = input.as_slice();
    eval_and_mark(room, code, roots, lo, hi, polar);
    let n = code.len();
    let Scratch { v, err, rep, need_val, need_sign, to, always_inf, mono, .. } = room;
    let mut unchanged = true;
    let mut kept = 0usize;
    for k in 0..n {
        let r = rep[rep[k] as usize];
        rep[k] = r;
        let live = need_val[k] || need_sign[k];
        kept += usize::from(live);
        if unchanged && (!live || r != k as u32 || polar && fixed_floor(code[k], k, v, err)) {
            unchanged = false;
        }
    }
    let first = roots.iter().find(|&&r| r >= 0).map_or(I::ENTIRE, |&r| v[r as usize]);
    if unchanged {
        let prunable = check_prunable && can_ever_prune(code, v, err, always_inf, mono);
        return Pruned { code: Arc::clone(input), roots: *roots, range: first, changed: false, prunable };
    }
    to.clear();
    to.resize(n, u32::MAX);
    let mut out = Vec::with_capacity(kept);
    for k in 0..n {
        if !(need_val[k] || need_sign[k]) {
            continue;
        }
        let mut s = code[k];
        if polar && fixed_floor(s, k, v, err) {
            s = Step { op: 0, a: 0, b: 0, c: 0, v: v[k].lo };
        }
        let at = |j: u32| to[rep[j as usize] as usize];
        let m = arity(s.op);
        if m > 0 {
            s.a = at(s.a);
        }
        if m > 1 {
            s.b = at(s.b);
        }
        if m > 2 {
            s.c = at(s.c);
        }
        to[k] = out.len() as u32;
        out.push(s);
    }
    // Prove prunability on exactly the program the child will read. Compact
    // its bounds only after the last fixed_floor lookup in the original code.
    if check_prunable {
        for (k, &j) in to.iter().enumerate() {
            if j != u32::MAX {
                v[j as usize] = v[k];
                err[j as usize] = err[k];
            }
        }
    }
    let prunable = check_prunable && can_ever_prune(&out, v, err, always_inf, mono);
    let out_roots = roots.map(|r| if r < 0 { r } else { to[rep[r as usize] as usize] as i32 });
    Pruned { code: Arc::new(out), roots: out_roots, range: first, changed: true, prunable }
}
