//! A tape read over a cube: its bounds there, its values at the centre, and its choices.

use super::TERMS;
use super::sets::{Ids, Key, Set, TINY, and, and2, decide, ease, eased, exp_threshold, less, ln_threshold, or, or2, picked};
use super::volume::Follows;
use crate::cells::cell_box;
use crate::eval::Ctx;
use crate::tape::{BOTH, FIRST, Op, SECOND, Tape};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{G, I, add_dir, add_up, mul_dir, mul_up};
use ink_core::{V3, eval, interval, v3};
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct ReadBufs {
    over: Vec<G>,
    roundoff: Vec<f64>,
    v: Vec<I>,
    at: Vec<I>,
    ch: Vec<u8>,
    live: Vec<bool>,
    id: Vec<u32>,
    joined: Vec<bool>,
}

thread_local! {
    static READ_POOL: RefCell<Vec<ReadBufs>> = const { RefCell::new(Vec::new()) };
}

fn take_bufs() -> ReadBufs {
    READ_POOL.try_with(|p| p.borrow_mut().pop()).ok().flatten().unwrap_or_default()
}

fn put_bufs(bufs: ReadBufs) {
    if bufs.over.capacity() <= 8192 {
        let _ = READ_POOL.try_with(|p| {
            let mut v = p.borrow_mut();
            if v.len() < 4 {
                v.push(bufs);
            }
        });
    }
}

/// Which bound of a set expression will be evaluated (`Both` for `least`+`most`, `Lower` for `least`, `Upper` for `most`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Both,
    Lower,
    Upper,
}

/// A tape's bounds over a cube and its values at the cube's centre, its choices as `ch` has them
/// (as written where BOTH).
pub(super) struct Read<'a> {
    tape: &'a Tape,
    over: Vec<G>,
    /// Error of the rounded scalar program relative to the real function differentiated by the tape
    /// (lazily computed on demand; negative sentinel means not yet computed).
    roundoff: RefCell<Vec<f64>>,
    /// Each term's values over the cube: where the reading is of a part of the cube, over that part.
    v: Vec<I>,
    at: Vec<I>,
    ch: Vec<u8>,
    live: Vec<bool>,
    id: Vec<u32>,
    /// Whether a choice that can add material, which the cube leaves open, lies under a term.
    joined: Vec<bool>,
    /// Each term's steepest slope within a sample's side of the cube, for a set grown.
    pub(super) lip: Option<&'a dyn Fn() -> &'a [f64]>,
    half: f64,
    /// The most a term's gradient turns across the cube, as a share of its slope.
    pub(super) turn: Cell<f64>,
    /// Whether a term has no bounds the cube's halves could narrow.
    pub(super) open: Cell<bool>,
    left: Cell<usize>,
}

impl Drop for Read<'_> {
    fn drop(&mut self) {
        put_bufs(ReadBufs {
            over: std::mem::take(&mut self.over),
            roundoff: std::mem::take(self.roundoff.get_mut()),
            v: std::mem::take(&mut self.v),
            at: std::mem::take(&mut self.at),
            ch: std::mem::take(&mut self.ch),
            live: std::mem::take(&mut self.live),
            id: std::mem::take(&mut self.id),
            joined: std::mem::take(&mut self.joined),
        });
    }
}

impl<'a> Read<'a> {
    /// None: no point of the cube has its terms `within` their bounds.
    pub(super) fn new(
        tape: &'a Tape,
        ctx: &Ctx,
        c: V3,
        q: f64,
        ch: Option<&[u8]>,
        within: Option<&[I]>,
        adds: &[bool],
        ids: &mut Ids,
        mut cache: Option<&mut eval::CubeEvalCache>,
    ) -> Option<Read<'a>> {
        let n = tape.len();
        let mut bufs = take_bufs();
        let bx = cell_box(c, q);
        match ch {
            None => {
                if let Some(cache) = cache.as_deref_mut() {
                    cache.eval_grad_into(tape, ctx, bx, None, &mut bufs.over);
                } else {
                    eval::eval_interval_grad_every_in(tape, ctx, bx, &mut bufs.over);
                }
                bufs.live.clear();
                bufs.live.resize(n, true);
                bufs.ch.clear();
                bufs.ch.resize(n, BOTH);
            }
            Some(ch) => {
                tape.live_into(ch, &mut bufs.live);
                if let Some(cache) = cache.as_deref_mut() {
                    cache.eval_grad_into(tape, ctx, bx, Some((ch, &bufs.live)), &mut bufs.over);
                } else {
                    eval::eval_interval_grad_live_in(tape, ctx, bx, ch, &bufs.live, &mut bufs.over);
                }
                bufs.ch.clear();
                bufs.ch.extend_from_slice(ch);
            }
        }
        bufs.v.clear();
        bufs.v.extend(bufs.over[..n].iter().map(|g| g.v));
        if let Some(w) = within {
            for i in 0..n {
                if !bufs.live[i] {
                    continue;
                }
                bufs.v[i] = I { lo: bufs.v[i].lo.max(w[i].lo), hi: bufs.v[i].hi.min(w[i].hi) };
                if !(bufs.v[i].lo <= bufs.v[i].hi) {
                    put_bufs(bufs);
                    return None;
                }
            }
        }
        let cp = c.map(I::point);
        match ch {
            None => {
                if let Some(cache) = cache {
                    cache.eval_every_into(tape, ctx, cp, None, &mut bufs.at);
                } else {
                    eval::eval_interval_every_in(tape, ctx, cp, &mut bufs.at);
                }
            }
            Some(ch) => {
                if let Some(cache) = cache {
                    cache.eval_every_into(tape, ctx, cp, Some((ch, &bufs.live)), &mut bufs.at);
                } else {
                    eval::eval_interval_every_live_in(tape, ctx, cp, ch, &bufs.live, &mut bufs.at);
                }
            }
        }
        bufs.roundoff.clear();
        bufs.roundoff.resize(n, -1.0);
        bufs.id.clear();
        bufs.id.resize(n, 0);
        bufs.joined.clear();
        bufs.joined.resize(n, false);
        let mut read = Read {
            tape,
            over: bufs.over,
            roundoff: RefCell::new(bufs.roundoff),
            v: bufs.v,
            at: bufs.at,
            ch: bufs.ch,
            live: bufs.live,
            id: bufs.id,
            joined: bufs.joined,
            lip: None,
            half: 0.5 * q,
            turn: Cell::new(0.0),
            open: Cell::new(false),
            left: Cell::new(TERMS),
        };
        for i in 0..n {
            if !read.live[i] {
                continue;
            }
            let ins = tape.ssa[i];
            let (args, k) = ins.args();
            let same = match ins.op {
                Op::Tag(_) | Op::Real | Op::Lipschitz => Some(ins.a as usize),
                // A term and nothing: the term.
                Op::Bin(BinOp::Add | BinOp::Sub) if read.v[ins.b as usize] == I::point(0.0) => Some(ins.a as usize),
                Op::Bin(BinOp::Add) if read.v[ins.a as usize] == I::point(0.0) => Some(ins.b as usize),
                _ => read.pick(i),
            };
            (read.id[i], read.joined[i]) = match same {
                Some(p) => (read.id[p], read.joined[p]),
                None => {
                    let of: [u32; 3] = std::array::from_fn(|x| if x < k { read.id[args[x] as usize] } else { u32::MAX });
                    let plain = (0..k).all(|x| of[x] == args[x]);
                    (if plain { i as u32 } else { ids.of(n, i, of) }, adds[i] || args[..k].iter().any(|&j| read.joined[j as usize]))
                }
            };
        }
        Some(read)
    }

    fn roundoff_of(&self, i: usize) -> f64 {
        let cached = self.roundoff.borrow()[i];
        if cached >= 0.0 {
            return cached;
        }
        let mut buf = self.roundoff.borrow_mut();
        self.ensure_roundoff(i, &mut buf)
    }

    fn ensure_roundoff(&self, i: usize, buf: &mut [f64]) -> f64 {
        if buf[i] >= 0.0 {
            return buf[i];
        }
        let val = if self.tape.fixed[i] {
            0.0
        } else if let Some(j) = self.tape.pick(&self.ch, i) {
            self.ensure_roundoff(j as usize, buf)
        } else {
            let ins = self.tape.ssa[i];
            let (a, b) = (ins.a as usize, ins.b as usize);
            let v = |j: usize| self.over[j].v;
            match ins.op {
                Op::Var(_) | Op::Const(_) => 0.0,
                Op::Tag(_) | Op::Real | Op::Read | Op::Lipschitz | Op::Un(UnOp::Neg | UnOp::Abs) => self.ensure_roundoff(a, buf),
                Op::Bin(BinOp::Min | BinOp::Max) => {
                    let ea = self.ensure_roundoff(a, buf);
                    let eb = self.ensure_roundoff(b, buf);
                    ea.max(eb)
                }
                _ => {
                    let propagated = match ins.op {
                        Op::Bin(BinOp::Add | BinOp::Sub) => {
                            let ea = self.ensure_roundoff(a, buf);
                            let eb = self.ensure_roundoff(b, buf);
                            add_up(ea, eb)
                        }
                        Op::Un(UnOp::Sqrt) if v(a).lo <= 0.0 => interval::sqrt_up(self.ensure_roundoff(a, buf)),
                        Op::Un(op) => {
                            let ea = self.ensure_roundoff(a, buf);
                            interval::d_un(op, v(a), v(i), [I::new(-ea, ea)]).map_or(f64::INFINITY, |d| interval::mag(d[0]))
                        }
                        Op::Bin(op) => {
                            let ea = self.ensure_roundoff(a, buf);
                            let eb = self.ensure_roundoff(b, buf);
                            interval::d_bin(op, v(a), v(b), v(i), BOTH, [I::new(-ea, ea)], [I::new(-eb, eb)]).map_or(f64::INFINITY, |d| interval::mag(d[0]))
                        }
                        _ => f64::INFINITY,
                    };
                    if propagated.is_finite() {
                        // Four ulps cover a libm call, including its subnormal range. A nonfinite
                        // radius disables the tangent while leaving the interval and operand bounds.
                        let m = interval::mag(v(i));
                        let local = 4.0 * (m.next_up() - m);
                        let total = add_up(propagated, local);
                        if total.is_finite() { total } else { f64::INFINITY }
                    } else {
                        f64::INFINITY
                    }
                }
            }
        };
        buf[i] = val;
        val
    }

    pub(super) fn fresh(&self) {
        self.left.set(TERMS);
    }

    pub(super) fn root_hi(&self) -> f64 {
        self.v[self.tape.len() - 1].hi
    }

    fn constant(&self, i: usize) -> Option<f64> {
        let g = &self.over[i];
        (g.v.lo == g.v.hi && g.v.lo.is_finite() && g.d.iter().all(|d| d.lo == 0.0 && d.hi == 0.0)).then_some(g.v.lo)
    }

    fn pick(&self, i: usize) -> Option<usize> {
        picked(self.tape, &self.ch, &self.v, i)
    }

    fn lip(&self, i: usize) -> f64 {
        self.lip.map_or_else(|| interval::lipschitz(&self.over[i]), |l| l()[i])
    }

    /// Where instruction `i` is below a level (`below`) or above it, the level's own points too
    /// unless `strict`; the level is somewhere in `lv`. Grown (`grow`), each face moved out by
    /// that. A set of no volume (a face, a term's zeros) is no part of either bound; a region
    /// where a term is at a level is, on the side the level's points are asked for.
    pub(super) fn set(&self, i: usize, lv: I, below: bool, strict: bool, grow: f64) -> Set {
        self.set_mode(i, lv, below, strict, grow, Mode::Both)
    }

    pub(super) fn set_mode(&self, i: usize, lv: I, below: bool, strict: bool, grow: f64, mode: Mode) -> Set {
        if self.left.get() == 0 {
            self.open.set(true);
            return Set::Open;
        }
        self.left.set(self.left.get() - 1);
        let ins = self.tape.ssa[i];
        if let Op::Tag(_) | Op::Real | Op::Lipschitz = ins.op {
            return self.set_mode(ins.a as usize, lv, below, strict, grow, mode);
        }
        if let Some(p) = self.pick(i) {
            return self.set_mode(p, lv, below, strict, grow, mode);
        }
        let reach = if grow > 0.0 { mul_up(grow, self.lip(i)) } else { 0.0 };
        if let Some(all) = decide(self.v[i], lv, below, strict, reach) {
            return if all { Set::All } else { Set::No };
        }
        let set = self.parts(i, lv, below, strict, grow, mode);
        match set {
            Set::All | Set::No | Set::Half { .. } | Set::Known(..) => set,
            _ if grow > 0.0 => set,
            _ => Set::Known(Key { id: self.id[i], lo: lv.lo, hi: lv.hi, below, strict }, Box::new(set)),
        }
    }

    /// `set`, by what the instruction is of its terms.
    fn parts(&self, i: usize, lv: I, below: bool, strict: bool, grow: f64, mode: Mode) -> Set {
        let ins = self.tape.ssa[i];
        let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
        let side = |j: usize, lv: I, below: bool, strict: bool| self.set_mode(j, lv, below, strict, grow, mode);
        let v = |j: usize| self.v[j];
        let fixed = |k: f64| match decide(I::point(k), lv, below, strict, 0.0) {
            Some(true) => Set::All,
            Some(false) => Set::No,
            None => Set::Open,
        };
        let zero = I::point(0.0);
        let at_zero = lv == zero;
        // Invert the entire rounding cell of the output before dividing by the
        // scale. This also covers a subnormal output rounded onto the level.
        let rounded = interval::widen(lv, 1);
        let times = |j: usize, k: f64| side(j, interval::div_o(rounded, I::point(k)), below == (k > 0.0), strict);
        // Either term at the level: all of both for the set that takes both (`all`), any else.
        // Short-circuit the second side when the first already determines the result.
        let both_lazy = |x: Set, y: &dyn Fn() -> Set, all: bool| {
            if all {
                if matches!(x, Set::No) { Set::No } else { and2(x, y()) }
            } else if matches!(x, Set::All) {
                Set::All
            } else {
                or2(x, y())
            }
        };
        // |u| against r: against r and against -r.
        let size = |j: usize, r: I| {
            let back = I::new(-r.hi, -r.lo);
            both_lazy(side(j, r, below, strict), &|| side(j, back, !below, strict), below)
        };
        // The size a square is against: a level under 0 is one no size is under.
        let root = |l: f64, upper: bool| {
            if l < 0.0 {
                return l;
            }
            let edge = if upper { l.next_up() } else { l.next_down().max(0.0) };
            let r = interval::un(UnOp::Sqrt, I::point(edge));
            if upper { r.hi } else { r.lo }
        };
        let signs = |a: usize, b: usize, div: bool| {
            // Outside these strips a nonzero product or quotient cannot round to zero.
            // Inside them rounding may turn a strict comparison into equality.
            let s = |j: usize, under: bool, band: f64| {
                let level = if under == strict { I::new(-band, 0.0) } else { I::new(0.0, band) };
                side(j, level, under, strict)
            };
            let (ea, eb) = if div { (mul_up(TINY, interval::mag(v(b))), 0.0) } else { (TINY.sqrt(), TINY.sqrt()) };
            let (sa, sb) = (|under| s(a, under, ea), |under| s(b, under, eb));
            if below { or([and([sa(true), sb(false)]), and([sa(false), sb(true)])]) } else { or([and([sa(false), sb(false)]), and([sa(true), sb(true)])]) }
        };
        if let Some(k) = self.constant(i) {
            return fixed(k);
        }
        match ins.op {
            Op::Un(UnOp::Neg) => side(a, I::new(-lv.hi, -lv.lo), !below, strict),
            Op::Bin(BinOp::Add) if self.constant(b).is_some() => side(a, less(lv, v(b)), below, strict),
            Op::Bin(BinOp::Add) if self.constant(a).is_some() => side(b, less(lv, v(a)), below, strict),
            Op::Bin(BinOp::Sub) if self.constant(b).is_some() => side(a, less(lv, -v(b)), below, strict),
            // k - u against a level: u against k less the level, the other way.
            Op::Bin(BinOp::Sub) if self.constant(a).is_some() => {
                let k = v(a).lo;
                side(b, I::new(ease(add_dir(k, -lv.hi, false), lv.hi, 0.0, false), ease(add_dir(k, -lv.lo, true), lv.lo, 0.0, true)), !below, strict)
            }
            // A term times itself is its square.
            Op::Bin(BinOp::Mul) if a == b => size(a, I::new(root(lv.lo, false), root(lv.hi, true))),
            Op::Un(UnOp::Square) => size(a, I::new(root(lv.lo, false), root(lv.hi, true))),
            Op::Un(UnOp::Abs) => size(a, lv),
            Op::Bin(BinOp::Mul) if self.constant(a).is_some_and(|k| k != 0.0 && k.is_finite()) => times(b, v(a).lo),
            Op::Bin(BinOp::Mul) if self.constant(b).is_some_and(|k| k != 0.0 && k.is_finite()) => times(a, v(b).lo),
            // Over a fixed k: against the levels times k. Over 0 it is 0.
            Op::Bin(BinOp::Div) if self.constant(b) == Some(0.0) => fixed(0.0),
            Op::Bin(BinOp::Div) if self.constant(b).is_some_and(f64::is_finite) => {
                let k = v(b).lo;
                side(a, interval::mul_o(rounded, I::point(k)), below == (k > 0.0), strict)
            }
            Op::Un(UnOp::Rad) => side(a, interval::div_o(rounded, interval::RAD), below, strict),
            Op::Un(UnOp::Deg) => side(a, interval::div_o(rounded, interval::DEG), below, strict),
            Op::Bin(BinOp::Mul | BinOp::Div) if at_zero && v(a).is_finite() && v(b).is_finite() => signs(a, b, matches!(ins.op, Op::Bin(BinOp::Div))),
            Op::Bin(BinOp::Min) => both_lazy(side(a, lv, below, strict), &|| side(b, lv, below, strict), !below),
            Op::Bin(BinOp::Max) => both_lazy(side(a, lv, below, strict), &|| side(b, lv, below, strict), below),
            // At most 0 an emax is its max; above, it rounds its corner: under a level t where
            // both terms are under t / sqrt 2, and nowhere a term is over t.
            Op::Bin(BinOp::Emax) => {
                let lo = if lv.lo > 0.0 { mul_dir(lv.lo, std::f64::consts::FRAC_1_SQRT_2.next_down(), false) } else { lv.lo };
                let l = eased(I::new(lo, lv.hi), 0.0);
                let l = I::new(if lv.lo > 0.0 { l.lo } else { lv.lo }, if lv.hi > 0.0 { l.hi } else { lv.hi });
                both_lazy(side(a, l, below, strict), &|| side(b, l, below, strict), below)
            }
            // A root is the root of its term, 0 where the term is under 0: never under 0, and 0
            // where the term is at most 0.
            Op::Un(UnOp::Sqrt) => {
                let never = f64::NEG_INFINITY;
                let at = |l: f64, upper: bool| {
                    if l > 0.0 {
                        let edge = if upper { l.next_up() } else { l.next_down() };
                        mul_dir(edge, edge, upper)
                    } else if l == 0.0 && below != strict {
                        0.0
                    } else {
                        never
                    }
                };
                side(a, I::new(at(lv.lo, false), at(lv.hi, true)), below, strict)
            }
            // A power of e is above 0, or 0 where it rounds to it (under e^-744).
            Op::Un(UnOp::Exp) => side(a, exp_threshold(lv), below, strict),
            // A logarithm is its term's above 0, under every level at 0, and 0 under it.
            Op::Un(UnOp::Ln) => {
                let e = ln_threshold(lv);
                let under = and([side(a, zero, true, true), fixed(0.0)]);
                if below { or([and([side(a, zero, false, false), side(a, e, true, strict)]), under]) } else { or([side(a, e, false, strict), under]) }
            }
            // A floor is under a level where its term is under the whole number at or over it.
            Op::Un(UnOp::Floor) => {
                if !lv.is_finite() && !v(a).is_finite() {
                    return Set::Open;
                }
                let at = |l: f64| if below == strict { l.ceil() } else { add_dir(l.floor(), 1.0, true) };
                side(a, I::new(at(lv.lo), at(lv.hi)), below, below)
            }
            Op::Select => {
                let left = both_lazy(side(a, zero, true, true), &|| side(b, lv, below, strict), true);
                both_lazy(left, &|| both_lazy(side(a, zero, false, false), &|| side(c, lv, below, strict), true), false)
            }
            // On the negative x axis the angle is +pi at either signed zero.
            // On its positive side a small y/x can round the angle to zero.
            Op::Bin(BinOp::Atan2) if at_zero && v(b).is_finite() => {
                let band = mul_up(TINY, v(b).hi.max(0.0));
                let threshold = if below == strict { I::new(-band, 0.0) } else { I::new(0.0, band) };
                or([and([side(b, zero, true, true), side(a, zero, below, below)]), and([side(b, zero, false, false), side(a, threshold, below, strict)])])
            }
            // For a positive fixed x, tan reverses atan2 on this range.
            Op::Bin(BinOp::Atan2) if self.constant(b).is_some_and(|k| k > 0.0 && k.is_finite()) && lv.lo > -1.5 && lv.hi < 1.5 => {
                let tangent = interval::un(UnOp::Tan, interval::widen(lv, 4));
                side(a, interval::mul_o(v(b), tangent), below, strict)
            }
            // A sum of two terms that vary: by its own tangent, and by either term against the
            // level less all the other may be, which keeps that term's own parts.
            Op::Bin(BinOp::Add | BinOp::Sub) => {
                let whole = self.half(i, lv, below, strict, grow, mode);
                let loose = matches!(whole, Set::Open);
                // A sum with one slope throughout is its tangent: nothing to add to it.
                if !loose && self.over[i].d.iter().all(|d| d.lo == d.hi) {
                    return whole;
                }
                let sub = matches!(ins.op, Op::Bin(BinOp::Sub));
                let one_sided = |j: usize| at_zero && (v(j).lo == 0.0 || v(j).hi == 0.0);
                let want_first = v(b).is_finite()
                    && match mode {
                        Mode::Lower => self.joined[a] || loose,
                        Mode::Both | Mode::Upper => self.joined[a] || loose || one_sided(b),
                    };
                let want_second = v(a).is_finite()
                    && match mode {
                        Mode::Lower => self.joined[b] || loose,
                        Mode::Both | Mode::Upper => self.joined[b] || loose || one_sided(a),
                    };
                let eval_first = || side(a, less(lv, if sub { -v(b) } else { v(b) }), below, strict);
                let eval_second = || {
                    if sub {
                        let va = v(a);
                        side(b, I::new(ease(add_dir(va.lo, -lv.hi, false), lv.hi, 0.0, false), ease(add_dir(va.hi, -lv.lo, true), lv.lo, 0.0, true)), !below, strict)
                    } else {
                        side(b, less(lv, v(a)), below, strict)
                    }
                };
                match mode {
                    Mode::Lower => {
                        if matches!(whole, Set::All) || (!want_first && !want_second) {
                            return whole;
                        }
                        let mut acc = whole;
                        if want_first {
                            acc = or2(acc, eval_first());
                            if matches!(acc, Set::All) {
                                return Set::All;
                            }
                        }
                        if want_second {
                            acc = or2(acc, eval_second());
                        }
                        acc
                    }
                    Mode::Upper => {
                        if matches!(whole, Set::No) || (!want_first && !want_second) {
                            return whole;
                        }
                        let mut acc = whole;
                        if want_first {
                            acc = and2(acc, eval_first());
                            if matches!(acc, Set::No) {
                                return Set::No;
                            }
                        }
                        if want_second {
                            acc = and2(acc, eval_second());
                        }
                        acc
                    }
                    Mode::Both => {
                        let by_first = want_first.then(eval_first);
                        let by_second = want_second.then(eval_second);
                        if by_first.is_none() && by_second.is_none() {
                            return whole;
                        }
                        let mut least = whole.clone();
                        let mut most = whole;
                        for (set, parted) in [(by_first, self.joined[a]), (by_second, self.joined[b])] {
                            if let Some(set) = set {
                                if parted || loose {
                                    least = or2(least, set.clone());
                                }
                                most = and2(most, set);
                            }
                        }
                        Set::Between(Box::new(least), Box::new(most))
                    }
                }
            }
            _ => self.half(i, lv, below, strict, grow, mode),
        }
    }

    /// By the mean value: the term differs from its tangent at the cube's centre by no more than
    /// its gradient's spread over the cube times the way there. Surely in the set where the
    /// tangent is past the level by that; in it nowhere the tangent is short of the level by it.
    fn half(&self, i: usize, lv: I, below: bool, strict: bool, grow: f64, mode: Mode) -> Set {
        let (g, p) = (&self.over[i], self.at[i]);
        if !(p.is_finite() && g.d.iter().all(|d| d.is_finite())) {
            self.open.set(true);
            return Set::Open;
        }
        let n: V3 = std::array::from_fn(|a| g.d[a].mid());
        // The gradient's largest part: its length squared may overflow where none of its parts does.
        let scale = n.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let pm = p.mid();
        let spread = (0..3).fold(0.0, |s, a| add_up(s, mul_up((g.d[a].hi - n[a]).max(n[a] - g.d[a].lo).next_up(), self.half)));
        // The derivative bounds variation of the real expression. Both the centre
        // and the comparison point may differ from it by the accumulated roundoff.
        let e = add_up(add_up((p.hi - pm).max(pm - p.lo).next_up(), spread), mul_up(2.0, self.roundoff_of(i)));
        if !(scale > 0.0 && scale.is_finite() && e.is_finite()) {
            return Set::Open;
        }
        let unit = n.map(|x| x / scale);
        let slope = scale * v3::norm(unit);
        let width = if lv.is_finite() { 0.5 * (lv.hi - lv.lo) } else { 0.0 };
        let share = (e + width) / (slope * self.half);
        self.turn.set(self.turn.get().max(if share.is_nan() { f64::INFINITY } else { share }));
        // The tangent's value at the centre past the level, the set's way, and `e` more or less.
        let past = |level: f64, e: f64, upper: bool| add_dir(if below { add_dir(pm, -level, upper) } else { add_dir(level, -pm, upper) }, e, upper);
        let (sure_at, may_at) = if below { (lv.lo, lv.hi) } else { (lv.hi, lv.lo) };
        // Grown, what may be in reaches the steepest slope's worth further; what surely is, the tangent's.
        let (sure_c, may_c) = if grow > 0.0 {
            (add_dir(past(sure_at, e, true), -(grow * slope), true), add_dir(past(may_at, -e, false), -mul_up(grow, self.lip(i)), false))
        } else {
            (past(sure_at, e, true), past(may_at, -e, false))
        };
        // The cube's reach along the unit normal, and what scaling the normal rounds across it.
        let span = mul_up(unit.iter().fold(0.0, |s, x| add_up(s, x.abs())), self.half);
        let slack = 16.0 * f64::EPSILON * self.half;
        let sign = if below { 1.0 } else { -1.0 };
        let plane = |c: f64, sure: bool| -> Result<[f64; 4], bool> {
            let c = c / scale;
            let c = if sure { c.next_up() + slack } else { c.next_down() - slack };
            if c + span <= 0.0 {
                Err(true)
            } else if !(c - span <= 0.0) {
                Err(false)
            } else {
                Ok([c, sign * unit[0], sign * unit[1], sign * unit[2]])
            }
        };
        let key = (grow == 0.0).then_some(Key { id: self.id[i], lo: lv.lo, hi: lv.hi, below, strict });
        match mode {
            Mode::Lower => match plane(sure_c, true) {
                Err(true) => Set::All,
                Err(false) => Set::No,
                Ok(p) => Set::Half { sure: Some(p), may: None, key },
            },
            Mode::Upper => match plane(may_c, false) {
                Err(false) => Set::No,
                Err(true) => {
                    if key.is_some() {
                        Set::Half { sure: None, may: None, key }
                    } else {
                        Set::All
                    }
                }
                Ok(p) => Set::Half { sure: None, may: Some(p), key },
            },
            Mode::Both => match (plane(sure_c, true), plane(may_c, false)) {
                (Err(true), _) => Set::All,
                (_, Err(false)) => Set::No,
                (sure, may) => Set::Half { sure: sure.ok(), may: may.ok(), key },
            },
        }
    }
}

impl<'a> Read<'a> {
    /// The field over the part of a cube where choice `j` falls the other way than `chosen` has
    /// it: its choices, that one so taken and every other the part's bounds then settle, and
    /// its terms' bounds over the part. `over` is the field's terms' bounds over the cube. None:
    /// the cube has no such part, or none of it is material.
    pub(super) fn falls(f: &Follows<'a>, c: V3, q: f64, over: &[I], j: usize) -> Option<(Vec<u8>, Vec<I>)> {
        let Follows { tape, ctx, chosen, .. } = *f;
        let ins = tape.ssa[j];
        let taken = tape.pick(chosen, j)? as usize;
        let none = f.none;
        if picked(tape, none, over, j) == Some(taken) {
            return None;
        }
        let (v, far) = (|k: usize| over[k], f64::INFINITY);
        // The other term is past the taken one there: each within the other's bounds.
        let mut bounds_buf = [(0usize, I::point(0.0)); 2];
        let (bounds_len, fallen): (usize, u8) = match ins.op {
            Op::Bin(op @ (BinOp::Min | BinOp::Max | BinOp::Emax)) => {
                let other = if taken == ins.a as usize { ins.b as usize } else { ins.a as usize };
                if other == taken {
                    return None;
                }
                let to = if other == ins.a as usize { FIRST } else { SECOND };
                match op {
                    BinOp::Min => {
                        bounds_buf[0] = (other, I::new(-far, v(taken).hi));
                        bounds_buf[1] = (taken, I::new(v(other).lo, far));
                        (2, to)
                    }
                    BinOp::Max => {
                        bounds_buf[0] = (other, I::new(v(taken).lo, far));
                        bounds_buf[1] = (taken, I::new(-far, v(other).hi));
                        (2, to)
                    }
                    // An emax is its taken term unless the other is above it, or both above 0.
                    _ => {
                        bounds_buf[0] = (other, I::new(v(taken).lo.min(0.0), far));
                        (1, BOTH)
                    }
                }
            }
            Op::Select if taken == ins.b as usize => {
                bounds_buf[0] = (ins.a as usize, I::new(0.0, far));
                (1, SECOND)
            }
            Op::Select => {
                bounds_buf[0] = (ins.a as usize, I::new(-far, 0.0));
                (1, FIRST)
            }
            _ => return None,
        };
        thread_local! {
            static VALS: Cell<Vec<I>> = const { Cell::new(Vec::new()) };
        }
        let mut vals = VALS.try_with(Cell::take).unwrap_or_default();
        let field = eval::eval_interval_clamped(tape, ctx, cell_box(c, q), &bounds_buf[..bounds_len], &mut vals);
        let Some(field) = field.filter(|f| f.lo < 0.0) else {
            if vals.capacity() <= 65536 {
                let _ = VALS.try_with(|cell| cell.set(vals));
            }
            return None;
        };
        let _ = field;
        let out_vals = vals.clone();
        if vals.capacity() <= 65536 {
            let _ = VALS.try_with(|cell| cell.set(vals));
        }
        let vals = out_vals;
        // Each choice the part's bounds settle, as `pick` settles them.
        let mut ch: Vec<u8> = (0..tape.len())
            .map(|k| {
                let ins = tape.ssa[k];
                match (ins.op, picked(tape, none, &vals, k)) {
                    (Op::Select, Some(p)) if p == ins.b as usize => FIRST,
                    (Op::Select, Some(_)) => SECOND,
                    (_, Some(p)) if p == ins.a as usize => FIRST,
                    (_, Some(_)) => SECOND,
                    _ => BOTH,
                }
            })
            .collect();
        if fallen != BOTH {
            ch[j] = fallen;
        }
        Some((ch, vals))
    }
}
