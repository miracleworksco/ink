//! A formula shortened for a box: each min, max and select the box decides replaced by the
//! operand it takes, and what nothing reads left out.

use super::Step;
use super::rounded;
use crate::compiled::{BINARY, UNARY};
use ink_core::interval::{self, I};
#[cfg(test)]
use std::borrow::Cow;

pub fn shorten(ssa: &[Step], lo: [f32; 3], hi: [f32; 3]) -> Option<Vec<Step>> {
    let mut out = Vec::new();
    match shorten_into(ssa, lo, hi, false, &mut out)? {
        (_, true) => Some(out),
        (s, false) => Some(s.to_vec()),
    }
}

/// What `shorten` reads and marks, kept by each thread: a cut shortens a formula for every box
/// fitted above the cell, and each cell's, and most take nothing away.
#[derive(Default)]
struct Marks {
    take: Vec<u8>,
    v: Vec<I>,
    need: Vec<bool>,
    rep: Vec<u32>,
}

/// `f` over this thread's `Marks` (a spare's where they are lent already).
fn with_marks<R>(f: impl FnOnce(&mut Marks) -> R) -> R {
    thread_local! {
        static MARKS: std::cell::RefCell<Marks> = std::cell::RefCell::new(Marks::default());
    }
    MARKS.with(|m| {
        let (mut spare, mut lent) = (Marks::default(), m.try_borrow_mut());
        f(lent.as_deref_mut().unwrap_or(&mut spare))
    })
}

/// The formula over the box with each min, max and select it decides there replaced by the
/// operand it takes, and what nothing reads left out; the formula itself where that is all of
/// it. None where the box holds no surface.
#[cfg(test)]
pub fn shorten_cow<'a>(ssa: &'a [Step], lo: [f32; 3], hi: [f32; 3]) -> Option<Cow<'a, [Step]>> {
    let mut out = Vec::new();
    let shortened = shorten_into(ssa, lo, hi, false, &mut out)?.1;
    Some(if shortened { Cow::Owned(out) } else { Cow::Borrowed(ssa) })
}

/// Zero-allocation `shorten`: writes the shortened steps into `out` when shortened (returning
/// `Some((&out[..], true))`), or returns `Some((ssa, false))` without touching `out` when nothing
/// was decided. When `compacted` is true, `ssa` is known to contain no unreachable steps, so an
/// undecided pass returns immediately without scanning backwards.
pub fn shorten_into<'a>(ssa: &'a [Step], lo: [f32; 3], hi: [f32; 3], compacted: bool, out: &'a mut Vec<Step>) -> Option<(&'a [Step], bool)> {
    with_marks(|m| shorten_in(ssa, lo.map(f64::from), hi.map(f64::from), compacted, m, out))
}

/// How many steps `shorten` keeps over the box (0 where it holds no surface).
pub(super) fn shorten_len(ssa: &[Step], lo: [f32; 3], hi: [f32; 3]) -> usize {
    with_marks(|m| {
        let bx = [I::new(lo[0] as f64, hi[0] as f64), I::new(lo[1] as f64, hi[1] as f64), I::new(lo[2] as f64, hi[2] as f64)];
        let (root, taken) = eval_shorten_steps(ssa, bx, &mut m.v, &mut m.take);
        if root.lo > 0.0 || root.hi < 0.0 {
            return 0;
        }
        if !taken {
            return ssa.len();
        }
        mark_needed(ssa, &m.take, true, &mut m.need)
    })
}

/// Marks in `need` each step the root reads, through the operand each decided step takes
/// (`take`, where `taken`); the count of those not decided.
fn mark_needed(ssa: &[Step], take: &[u8], taken: bool, need: &mut Vec<bool>) -> usize {
    let n = ssa.len();
    need.clear();
    need.resize(n, false);
    need[n - 1] = true;
    let mut kept = 0;
    for k in (0..n).rev() {
        if !need[k] {
            continue;
        }
        let (x, t) = (ssa[k], if taken { take[k] } else { 0 });
        kept += (t == 0) as usize;
        if x.op >= 5 && (t == 0 || t == 1) {
            need[x.a as usize] = true;
        }
        if x.op >= 15 && (t == 0 || t == 2) {
            need[x.b as usize] = true;
        }
        if x.op == 24 && (t == 0 || t == 3) {
            need[x.c as usize] = true;
        }
    }
    kept
}

/// The rules a pass bounds sqrt, square, plus, minus, times and quotient by: the kernel's, or
/// the FMA-rounded ones that give the same bounds (`rounded`).
trait Rules {
    fn sqrt(a: I) -> I;
    fn square(a: I) -> I;
    fn add(a: I, b: I) -> I;
    fn sub(a: I, b: I) -> I;
    fn mul(a: I, b: I) -> I;
    fn div(a: I, b: I) -> I;
}

struct Kernel;

impl Rules for Kernel {
    #[inline(always)]
    fn sqrt(a: I) -> I {
        interval::un(UNARY[2], a)
    }
    #[inline(always)]
    fn square(a: I) -> I {
        interval::un(UNARY[3], a)
    }
    #[inline(always)]
    fn add(a: I, b: I) -> I {
        interval::add_o(a, b)
    }
    #[inline(always)]
    fn sub(a: I, b: I) -> I {
        interval::sub_o(a, b)
    }
    #[inline(always)]
    fn mul(a: I, b: I) -> I {
        interval::mul_o(a, b)
    }
    #[inline(always)]
    fn div(a: I, b: I) -> I {
        interval::div_o(a, b)
    }
}

#[cfg(target_arch = "x86_64")]
struct Fma;

#[cfg(target_arch = "x86_64")]
impl Rules for Fma {
    #[inline(always)]
    fn sqrt(a: I) -> I {
        rounded::sqrt(a)
    }
    #[inline(always)]
    fn square(a: I) -> I {
        rounded::square(a)
    }
    #[inline(always)]
    fn add(a: I, b: I) -> I {
        rounded::add(a, b)
    }
    #[inline(always)]
    fn sub(a: I, b: I) -> I {
        rounded::sub(a, b)
    }
    #[inline(always)]
    fn mul(a: I, b: I) -> I {
        rounded::mul(a, b)
    }
    #[inline(always)]
    fn div(a: I, b: I) -> I {
        rounded::div(a, b)
    }
}

#[inline]
fn eval_shorten_steps(ssa: &[Step], bx: [I; 3], v: &mut Vec<I>, take: &mut Vec<u8>) -> (I, bool) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("fma") {
            // SAFETY: CPU support for `fma` was checked immediately above.
            return unsafe { eval_shorten_steps_fma(ssa, bx, v, take) };
        }
    }
    eval_shorten_steps_by::<Kernel>(ssa, bx, v, take)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "fma")]
unsafe fn eval_shorten_steps_fma(ssa: &[Step], bx: [I; 3], v: &mut Vec<I>, take: &mut Vec<u8>) -> (I, bool) {
    eval_shorten_steps_by::<Fma>(ssa, bx, v, take)
}

/// Each step's bound over the box (`v`), and which operand each min, max and select it decides
/// takes (`take`: 1, 2 or 3, where any is taken); the root's bound and whether any was.
#[inline(always)]
fn eval_shorten_steps_by<R: Rules>(ssa: &[Step], bx: [I; 3], v: &mut Vec<I>, take: &mut Vec<u8>) -> (I, bool) {
    let n = ssa.len();
    if v.len() < n {
        v.resize(n, I::point(0.0));
    }
    let vs = &mut v[..n];
    let mut taken = false;
    macro_rules! mark_take {
        ($k:expr, $val:expr) => {{
            if !taken {
                take.clear();
                take.resize(n, 0);
                taken = true;
            }
            take[$k] = $val;
        }};
    }
    for (k, x) in ssa.iter().enumerate() {
        let r = match x.op {
            0 => I::point(x.v),
            1 => bx[0],
            2 => bx[1],
            3 => bx[2],
            4 => I::point(0.0),
            5 => rounded::neg(vs[x.a as usize]),
            6 => rounded::abs(vs[x.a as usize]),
            7 => R::sqrt(vs[x.a as usize]),
            8 => R::square(vs[x.a as usize]),
            14 => {
                let a = vs[x.a as usize];
                I::new(a.lo.floor(), a.hi.floor())
            }
            9..=13 => interval::un(UNARY[x.op as usize - 5], vs[x.a as usize]),
            15 => R::add(vs[x.a as usize], vs[x.b as usize]),
            16 => R::sub(vs[x.a as usize], vs[x.b as usize]),
            17 => R::mul(vs[x.a as usize], vs[x.b as usize]),
            18 => R::div(vs[x.a as usize], vs[x.b as usize]),
            19 => {
                let (a, b) = (vs[x.a as usize], vs[x.b as usize]);
                if a.hi < b.lo {
                    mark_take!(k, 1);
                    a
                } else if b.hi < a.lo {
                    mark_take!(k, 2);
                    b
                } else {
                    I::new(a.lo.min(b.lo), a.hi.min(b.hi))
                }
            }
            20 => {
                let (a, b) = (vs[x.a as usize], vs[x.b as usize]);
                if a.lo > b.hi {
                    mark_take!(k, 1);
                    a
                } else if b.lo > a.hi {
                    mark_take!(k, 2);
                    b
                } else {
                    I::new(a.lo.max(b.lo), a.hi.max(b.hi))
                }
            }
            21..=23 => interval::bin(BINARY[x.op as usize - 15], vs[x.a as usize], vs[x.b as usize]).0,
            24 => {
                let (c, a, b) = (vs[x.a as usize], vs[x.b as usize], vs[x.c as usize]);
                if c.hi < 0.0 {
                    mark_take!(k, 2);
                    a
                } else if c.lo >= 0.0 {
                    mark_take!(k, 3);
                    b
                } else {
                    I::new(a.lo.min(b.lo), a.hi.max(b.hi))
                }
            }
            op => panic!("a step of kind {op} in a fitted body"),
        };
        vs[k] = r;
    }
    (vs[n - 1], taken)
}

fn shorten_in<'a>(ssa: &'a [Step], lo: [f64; 3], hi: [f64; 3], compacted: bool, m: &mut Marks, out: &'a mut Vec<Step>) -> Option<(&'a [Step], bool)> {
    let n = ssa.len();
    let bx = [I::new(lo[0], hi[0]), I::new(lo[1], hi[1]), I::new(lo[2], hi[2])];
    let (root, taken) = eval_shorten_steps(ssa, bx, &mut m.v, &mut m.take);
    if root.lo > 0.0 || root.hi < 0.0 {
        return None;
    }
    if !taken && compacted {
        return Some((ssa, false));
    }
    let Marks { take, need, rep, .. } = m;
    let kept = mark_needed(ssa, take, taken, need);
    if !taken && kept == n {
        return Some((ssa, false));
    }
    if rep.len() < n {
        rep.resize(n, u32::MAX);
    }
    out.clear();
    out.reserve(kept);
    for k in 0..n {
        if !need[k] {
            continue;
        }
        let mut x = ssa[k];
        if taken && take[k] != 0 {
            rep[k] = rep[match take[k] {
                1 => x.a,
                2 => x.b,
                _ => x.c,
            } as usize];
            continue;
        }
        if x.op >= 5 {
            x.a = rep[x.a as usize];
        }
        if x.op >= 15 {
            x.b = rep[x.b as usize];
        }
        if x.op == 24 {
            x.c = rep[x.c as usize];
        }
        rep[k] = out.len() as u32;
        out.push(x);
    }
    Some((out.as_slice(), true))
}
