use crate::compiled::{BINARY, Step, arity, plain};
use crate::repeat::bound;
use ink_core::interval::{self, I};

/// A paint's copies about an axis as the cell has them (repeat.rs): one wedge's a turn, no
/// atan2, sine or cosine, so what reads it is decided. (A row's floor of one index is
/// decided as it stands, by its range: `bound`.)
fn repeats(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> Option<(Vec<Step>, [i32; 6])> {
    if !code.iter().any(|s| s.op == 14) || !code.iter().any(|s| s.op == 21) {
        return None;
    }
    let steps: Vec<crate::fit::Step> = code.iter().map(|s| crate::fit::Step { op: s.op as u8, a: s.a, b: s.b, c: s.c, v: s.v }).collect();
    let read: Vec<u32> = roots.iter().filter(|&&r| r >= 0).map(|&r| r as u32).collect();
    let made = crate::repeat::collapse(&steps, &read, lo.map(f64::from), hi.map(f64::from), 1, true)?;
    let mut at = made.roots.iter();
    let roots = roots.map(|r| if r < 0 { r } else { *at.next().unwrap() as i32 });
    Some((made.code.iter().map(|s| Step { op: s.op as u32, a: s.a, b: s.b, c: s.c, v: s.v }).collect(), roots))
}

pub(super) type AxisCut = (usize, f32, [f32; 3], [f32; 3]);
type Collapsed = (Vec<Step>, [i32; 6]);

/// Candidate midpoint cuts along every coordinate axis read by `code`.
pub(super) fn axis_cuts(code: &[Step], lo: [f32; 3], hi: [f32; 3]) -> ([AxisCut; 3], usize) {
    let mut reads = [false; 3];
    for s in code {
        if (1..=3).contains(&s.op) {
            reads[s.op as usize - 1] = true;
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
pub(super) fn min_cut_steps(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> Option<usize> {
    let (axes, n) = axis_cuts(code, lo, hi);
    axes[..n].iter().map(|&(_, _, l_hi, r_lo)| prune_steps(code, roots, lo, l_hi) + prune_steps(code, roots, r_lo, hi)).min()
}

pub(super) fn prune_steps(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> usize {
    SCRATCH.with_borrow_mut(|s| prune_mark(s, code, roots, lo, hi).1)
}

/// The steps the roots need over the box, each select, min and max decided
/// there read through to the operand it takes. A step's interval bounds the
/// real number its steps make of the shader's f32 constants over the box;
/// `err` bounds how far the shader's f32 arithmetic is from it (each
/// rounding a share of the result's size, propagated through the step: repeat.rs
/// `bound`; none
/// for a coordinate, a constant, a sign, min or max), so an operand is
/// decided only where it is apart by more than that.
pub(super) fn prune(code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> (Vec<Step>, [i32; 6], I) {
    SCRATCH.with_borrow_mut(|s| prune_in(s, code, roots, lo, hi))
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
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = Default::default();
}

/// Evaluate and mark live steps in `room`, returning `(optional collapsed repeats, non-const kept steps count)`.
fn prune_mark(room: &mut Scratch, code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> (Option<Collapsed>, usize) {
    let repeats = repeats(code, roots, lo, hi);
    let (code, roots) = repeats.as_ref().map_or((code, roots), |(code, roots)| (&code[..], roots));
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
                    let take = if x.hi + err[a] <= y.lo - err[b] {
                        Some(a)
                    } else if y.hi + err[b] <= x.lo - err[a] {
                        Some(b)
                    } else {
                        None
                    };
                    (interval::bin(BINARY[s.op as usize - 15], v[a], v[b]).0, err[a].max(err[b]), take)
                }
                24 => {
                    // (Two pieces of one finish: the nearer's is the other's.)
                    let (x, y) = (code[rep[b] as usize], code[rep[c] as usize]);
                    let alike = rep[b] == rep[c] || x.op == 0 && y.op == 0 && plain(x.v).to_bits() == plain(y.v).to_bits();
                    let take = if alike || v[a].hi + err[a] < 0.0 {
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
                19 => {
                    let (ra, rb) = (rep[s.a as usize] as usize, rep[s.b as usize] as usize);
                    if v[ra].lo - err[ra] >= 0.0 {
                        rep[k] = rb as u32;
                        need_sign[rb] = true;
                        need_sign[k] = false;
                    } else if v[rb].lo - err[rb] >= 0.0 {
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
                    if v[ra].hi + err[ra] < 0.0 {
                        rep[k] = rb as u32;
                        need_sign[rb] = true;
                        need_sign[k] = false;
                    } else if v[rb].hi + err[rb] < 0.0 {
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
    let non_const = (0..n).filter(|&k| (need_val[k] || need_sign[k]) && code[k].op != 0).count();
    (repeats, non_const)
}

fn prune_in(room: &mut Scratch, code: &[Step], roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3]) -> (Vec<Step>, [i32; 6], I) {
    let (repeats, _) = prune_mark(room, code, roots, lo, hi);
    let (code, roots) = repeats.as_ref().map_or((code, roots), |(code, roots)| (&code[..], roots));
    let n = code.len();
    let Scratch { v, rep, need_val, need_sign, to, .. } = room;
    for k in 0..n {
        rep[k] = rep[rep[k] as usize];
    }
    to.clear();
    to.resize(n, u32::MAX);
    let kept = (0..n).filter(|&k| need_val[k] || need_sign[k]).count();
    let mut out = Vec::with_capacity(kept);
    for k in (0..n).filter(|&k| need_val[k] || need_sign[k]) {
        let mut s = code[k];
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
    let first = roots.iter().find(|&&r| r >= 0).map_or(I::ENTIRE, |&r| v[r as usize]);
    (out, roots.map(|r| if r < 0 { r } else { to[rep[r as usize] as usize] as i32 }), first)
}
