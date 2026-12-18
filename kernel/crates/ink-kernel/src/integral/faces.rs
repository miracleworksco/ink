//! A box's material where its faces meet, measured as a region of half-spaces.
//!
//! Over a box each term lies between two bounds, its value at the centre and the least or the greatest of its slopes
//! along each axis: each is linear on each side of the centre. A join's material is then held between two regions,
//! the one its terms' upper bounds make (all of it material) and the one their lower bounds make (all the material
//! there is). Each is a region of half-spaces and is measured by cutting the box: at the plane of a face that reads
//! one axis, else in halves, until one face is left (measured exactly) or the cuts run out (the faces left are then
//! bounded from their volumes alone).
//!
//! A round term (a cylinder's, a cone's or a ball's distance: the length of a linear map, plus a linear term) is
//! bounded again on each piece, from its own form: below by a tangent, above by the plane through its greatest
//! corner. Its pieces are halved while their bounds stay apart by a share of the box that matters.
//!
//! Two faces a region lies in both of bound it once more, with no cut (`opposed`): where their terms' sum is at least
//! -e over the box, either is within e of 0 wherever both are at most 0, and a term that rises along an axis at no
//! less than a rate crosses that band of e in no more than e over the rate. Two flat faces' sum is bounded by their
//! slopes' sum; a cylinder's and a bore's (round terms of opposite signs) by their squares' difference, which is a
//! polynomial whose coefficients cancel however each one's frame is turned about the axis. A shaft flush in its
//! bore, or a face flush on a face at any angle, is so held to its rounding where a cut holds it to its curvature
//! or to its pieces.
//!
//! The same pieces bound the material's moments: of each product of the coordinates from the box's low corner, none
//! below 0 there, a piece all material holds its own integral, and any other at least its least value and at most
//! its greatest times the material it holds. A piece one face is left in is taken in slabs across the face.

mod cut;
mod cut_both;
mod opposed;
mod round_fit;

use cut::Cut;
use cut_both::CutBoth;
use ink_core::V3;
use ink_core::graph::UnOp;
use ink_core::interval::{I, add_dir, add_o, mul_o, un};

pub(super) const NEVER: u32 = 0;
pub(super) const ALWAYS: u32 = 1;
/// Not known: none of it is counted from below, all of it from above.
pub(super) const MAYBE: u32 = 2;

const FACES: usize = 32;
const PARTS: usize = 64;
const ROUNDS: usize = 8;

/// The halvings one box's region is cut to, and the cuts in all one of its bounds may take.
const HALVINGS: u32 = 5;
const CUTS: u32 = 32;
/// A piece is cut on while what it leaves open may be over this share of the box.
const MATTERS: f64 = 1.0 / 256.0;
/// The slabs a piece one face is left in is weighed in.
const SLABS: usize = 4;

/// The moments bounded with a volume: of x, y, z, their squares, and xy, yz, zx, from the box's low corner.
pub(super) const MOMENTS: usize = 9;

const NO: u8 = 0;
const YES: u8 = 1;
const OPEN: u8 = 2;
const EPS: f64 = f64::EPSILON;
/// Over the root of what a square can lose to underflow.
const UNDERFLOW: f64 = 1e-150;

#[derive(Clone, Copy)]
enum Part {
    Fixed,
    Face(u32),
    And(u32, u32),
    Or(u32, u32),
    /// A region and a face that bounds the same term on its own: either holds material, both hold all of it.
    Known(u32, u32),
}

/// A term less its level over the box: `fc + d . (x - c)`.
#[derive(Clone, Copy)]
struct Face {
    fc: I,
    d: [I; 3],
    round: Option<u8>,
    /// Whether `d` holds the term's own slopes (a round form's are its form's: the term is within `k` of it).
    own: bool,
}

/// A round term less its level: `s |L(x)| + q . (x - c) + k`, each row of L its value at the centre c and its slopes.
/// When `nonneg_u[i]` is true, row `i` is a lower bound `L_i(x) <= X_i(x)` of the true component under `|.|`
/// (e.g. `max(L_i, ...)`), so `s |X(x)| >= s (u . L(x))` holds only for `s > 0` and supporting vectors with `u[i] >= 0`;
/// such lower-only rounds are used strictly for upper volume bounds (`round_flat_at_least`) and never in `Cut::fit`.
#[derive(Clone, Copy)]
pub(super) struct Round {
    pub(super) s: f64,
    pub(super) rows: [[f64; 4]; 3],
    pub(super) n: usize,
    pub(super) q: [f64; 3],
    pub(super) k: I,
    pub(super) nonneg_u: [bool; 3],
}

impl Round {
    pub(super) fn is_exact(&self) -> bool {
        !self.nonneg_u.iter().any(|&b| b)
    }

    /// Its value at the centre and its slopes over any box: a length's slope along an axis is at most its rows' there.
    pub(super) fn slopes(&self) -> (I, [I; 3]) {
        let sq = |v: f64| un(UnOp::Square, I::point(v));
        let len = |v: [f64; 3]| un(UnOp::Sqrt, add_o(add_o(sq(v[0]), sq(v[1])), sq(v[2])));
        let rows = |k: usize| std::array::from_fn(|i| if i < self.n { self.rows[i][k] } else { 0.0 });
        let fc = add_o(mul_o(I::point(self.s), len(rows(0))), self.k);
        let d = std::array::from_fn(|k| {
            let most = mul_o(I::point(self.s.abs()), len(rows(1 + k))).hi;
            add_o(I::point(self.q[k]), I::new(-most, most))
        });
        (fc, d)
    }
}

/// One bound of a face: `r` at `c`, rising by `neg` below it and `pos` above it along each axis.
#[derive(Clone, Copy)]
struct Bound {
    r: f64,
    neg: [f64; 3],
    pos: [f64; 3],
    c: V3,
}

pub(super) struct Region {
    parts: Vec<Part>,
    faces: Vec<Face>,
    rounds: Vec<Round>,
    bounds: Vec<Bound>,
    bounds_out: Vec<Bound>,
}

impl Default for Region {
    fn default() -> Self {
        Region { parts: vec![Part::Fixed; 3], faces: Vec::new(), rounds: Vec::new(), bounds: Vec::new(), bounds_out: Vec::new() }
    }
}

impl Region {
    pub(super) fn clear(&mut self) {
        self.parts.truncate(3);
        self.faces.clear();
        self.rounds.clear();
    }

    /// Where `fc + d . (x - c)` is below 0.
    #[cfg(test)]
    pub(super) fn face(&mut self, fc: I, d: [I; 3]) -> u32 {
        self.round(fc, d, None, false)
    }

    /// A face that is the round term `round` too; `closed`, where it is at most 0.
    ///
    /// A closed face's low end is taken a step down: where its bound is 0 over a stretch (a term flat at 0 there),
    /// all of the stretch may be at most 0, though none of it is below.
    pub(super) fn round(&mut self, fc: I, d: [I; 3], round: Option<Round>, closed: bool) -> u32 {
        self.term(fc, d, round, closed, true)
    }

    /// A face that is the round form `round` alone, bounded by the form's own slopes.
    pub(super) fn form(&mut self, round: Round, closed: bool) -> u32 {
        let (fc, d) = round.slopes();
        self.term(fc, d, Some(round), closed, false)
    }

    fn term(&mut self, fc: I, d: [I; 3], round: Option<Round>, closed: bool, own: bool) -> u32 {
        let shut = |v: I| if closed { I::new(v.lo.next_down(), v.hi) } else { v };
        // A round term bounds itself where its slopes have no other bound.
        let (fc, d, own) = match &round {
            Some(r) if r.is_exact() && (!fc.is_finite() || d.iter().any(|x| !x.is_finite())) => {
                let (fc, d) = r.slopes();
                (fc, d, false)
            }
            _ => (fc, d, own),
        };
        if !fc.is_finite() || d.iter().any(|x| !x.is_finite()) || self.faces.len() >= FACES || self.parts.len() >= PARTS {
            return MAYBE;
        }
        let round = round.filter(|_| self.rounds.len() < ROUNDS).map(|r| {
            self.rounds.push(Round { k: shut(r.k), ..r });
            self.rounds.len() as u8 - 1
        });
        self.faces.push(Face { fc: shut(fc), d, round, own });
        self.push(Part::Face(self.faces.len() as u32 - 1))
    }

    /// Whether the part is one face bounded by its slopes alone.
    pub(super) fn is_flat(&self, part: u32) -> bool {
        matches!(self.parts[part as usize], Part::Face(i) if self.faces[i as usize].round.is_none_or(|r| !self.rounds[r as usize].is_exact()))
    }

    fn push(&mut self, p: Part) -> u32 {
        if self.parts.len() >= PARTS {
            return MAYBE;
        }
        self.parts.push(p);
        self.parts.len() as u32 - 1
    }

    pub(super) fn and(&mut self, a: u32, b: u32) -> u32 {
        match (a, b) {
            (NEVER, _) | (_, NEVER) => NEVER,
            (ALWAYS, x) | (x, ALWAYS) => x,
            _ if a == b => a,
            _ => self.push(Part::And(a, b)),
        }
    }

    pub(super) fn or(&mut self, a: u32, b: u32) -> u32 {
        match (a, b) {
            (ALWAYS, _) | (_, ALWAYS) => ALWAYS,
            (NEVER, x) | (x, NEVER) => x,
            _ if a == b => a,
            _ => self.push(Part::Or(a, b)),
        }
    }

    /// The region `a` of a term whose own face is `face`.
    pub(super) fn known(&mut self, a: u32, face: u32) -> u32 {
        match (a, face) {
            (NEVER | ALWAYS, _) | (_, MAYBE) => a,
            (MAYBE, f) => f,
            _ if a == face => a,
            _ => self.push(Part::Known(a, face)),
        }
    }

    /// The bounds of the volume of `root` in the box `b`, of volume `vol` and centre `c`.
    #[cfg(test)]
    pub(super) fn volume(&mut self, root: u32, b: [I; 3], c: V3, vol: I) -> I {
        self.measure(root, b, c, vol, false).0
    }

    /// The volume's bounds and, where `moments` and the region is no whole or empty box, those of its moments from
    /// the box's low corner.
    pub(super) fn measure(&mut self, root: u32, b: [I; 3], c: V3, vol: I, moments: bool) -> (I, Option<[I; MOMENTS]>) {
        self.measure_budget(root, b, c, vol, moments, CUTS, HALVINGS, MATTERS)
    }

    pub(super) fn measure_budget(&mut self, root: u32, b: [I; 3], c: V3, vol: I, moments: bool, cuts: u32, halvings: u32, matters_frac: f64) -> (I, Option<[I; MOMENTS]>) {
        match root {
            NEVER => return (I::point(0.0), None),
            ALWAYS => return (vol, None),
            MAYBE => return (I::new(0.0, vol.hi), None),
            _ => {}
        }
        if !b.iter().all(|a| a.lo.is_finite() && a.hi.is_finite()) || !vol.lo.is_finite() || !vol.hi.is_finite() {
            return (I::new(0.0, vol.hi), None);
        }
        if moments {
            let (mut least, mut most) = ([0.0; MOMENTS], [0.0; MOMENTS]);
            let (lo, hi_b) = if halvings < HALVINGS {
                self.bound_both(root, b, c, Some((&mut least, &mut most)), cuts, halvings, matters_frac)
            } else {
                self.bound_sep(root, b, c, Some((&mut least, &mut most)), cuts, halvings, matters_frac)
            };
            let opp = if hi_b == 0.0 || self.faces.len() < 2 { vol.hi } else { self.opposed(root, b, c, vol.hi) };
            let hi = hi_b.min(vol.hi).min(opp);
            let held = std::array::from_fn(|j| I::new(least[j].max(0.0).min(most[j]), most[j]));
            return (I::new(lo.max(0.0).min(hi), hi), Some(held));
        }
        let (lo, hi_b) = self.bound_both(root, b, c, None, cuts, halvings, matters_frac);
        let opp = if hi_b == 0.0 || self.faces.len() < 2 { vol.hi } else { self.opposed(root, b, c, vol.hi) };
        let hi = hi_b.min(vol.hi).min(opp);
        (I::new(lo.max(0.0).min(hi), hi), None)
    }

    fn prepare_meta(&mut self, b: [I; 3], c: V3, matters_frac: f64) -> ([[f64; 2]; 3], u32, RegionMeta) {
        self.bounds.clear();
        self.bounds_out.clear();
        let mut exact_round_mask = 0u32;
        let mut round_of_face = [u8::MAX; FACES];
        for (i, f) in self.faces.iter().enumerate() {
            // `bounds` = inner (UPPER=false: upper bound of f < 0), `bounds_out` = outer (UPPER=true: lower bound of f <= 0).
            self.bounds.push(Bound { r: f.fc.hi, neg: f.d.map(|x| x.lo), pos: f.d.map(|x| x.hi), c });
            self.bounds_out.push(Bound { r: f.fc.lo, neg: f.d.map(|x| x.hi), pos: f.d.map(|x| x.lo), c });
            if let Some(r) = f.round
                && self.rounds[r as usize].is_exact()
            {
                exact_round_mask |= 1u32 << i;
                round_of_face[i] = r;
            }
        }
        let mut round_reads = [0u8; ROUNDS];
        let mut round_l_reads = [0u8; ROUNDS];
        let mut round_row_abs = [[[0.0; 4]; 3]; ROUNDS];
        for (r, round) in self.rounds.iter().enumerate() {
            let mut l_mask = 0u8;
            let mut all_mask = 0u8;
            for i in 0..round.n {
                for j in 0..4 {
                    round_row_abs[r][i][j] = round.rows[i][j].abs();
                }
                for k in 0..3 {
                    if round.rows[i][1 + k] != 0.0 {
                        l_mask |= 1 << k;
                    }
                }
            }
            all_mask |= l_mask;
            for k in 0..3 {
                if round.q[k] != 0.0 {
                    all_mask |= 1 << k;
                }
            }
            round_l_reads[r] = l_mask;
            round_reads[r] = all_mask;
        }
        let face_mask = if self.bounds.is_empty() { 0 } else { u32::MAX >> (32 - self.bounds.len()) };
        let x = b.map(|x| [x.lo, x.hi]);
        let meta =
            RegionMeta { face_mask, exact_round_mask, round_of_face, round_reads, round_l_reads, round_row_abs, c, corner: b.map(|x| x.lo), matters: matters_frac * volume_of(&x) };
        (x, face_mask, meta)
    }

    fn bound_both(&mut self, root: u32, b: [I; 3], c: V3, moments: Option<(&mut [f64; MOMENTS], &mut [f64; MOMENTS])>, cuts: u32, halvings: u32, matters_frac: f64) -> (f64, f64) {
        let (x, face_mask, meta) = self.prepare_meta(b, c, matters_frac);
        let (weighed_in, weighed_out) = match moments {
            Some((a, b)) => (Some(a), Some(b)),
            None => (None, None),
        };
        let mut cut = CutBoth {
            parts: &self.parts,
            rounds: &self.rounds,
            bounds_in: &self.bounds,
            bounds_out: &self.bounds_out,
            meta: &meta,
            left_in: cuts,
            left_out: cuts,
            weighed_in,
            weighed_out,
        };
        let empty = FittedBothSet::default();
        cut.measure_both(x, 0, 0, 0, 0, face_mask, face_mask, root as usize, root as usize, halvings, &x, &empty, 0)
    }

    fn bound_sep(&mut self, root: u32, b: [I; 3], c: V3, moments: Option<(&mut [f64; MOMENTS], &mut [f64; MOMENTS])>, cuts: u32, halvings: u32, matters_frac: f64) -> (f64, f64) {
        let (x, face_mask, meta) = self.prepare_meta(b, c, matters_frac);
        let (weighed_in, weighed_out) = match moments {
            Some((a, b)) => (Some(a), Some(b)),
            None => (None, None),
        };
        let empty_f = Fitted::default();
        let mut cin = Cut::<false> { parts: &self.parts, rounds: &self.rounds, bounds: &self.bounds, meta: &meta, left: cuts, weighed: weighed_in };
        let lo = cin.measure(Sub { x, yes: 0, no: 0 }, face_mask, root as usize, halvings, &x, &empty_f, 0);
        let mut cout = Cut::<true> { parts: &self.parts, rounds: &self.rounds, bounds: &self.bounds_out, meta: &meta, left: cuts, weighed: weighed_out };
        let hi = cout.measure(Sub { x, yes: 0, no: 0 }, face_mask, root as usize, halvings, &x, &empty_f, 0);
        (lo, hi)
    }
}

/// A piece of the box, with the faces known to hold all of it and those known to hold none.
#[derive(Clone, Copy)]
struct Sub {
    x: [[f64; 2]; 3],
    yes: u32,
    no: u32,
}

struct RegionMeta {
    face_mask: u32,
    exact_round_mask: u32,
    round_of_face: [u8; FACES],
    round_reads: [u8; ROUNDS],
    round_l_reads: [u8; ROUNDS],
    round_row_abs: [[[f64; 4]; 3]; ROUNDS],
    c: V3,
    corner: V3,
    /// The volume left open that is worth a cut.
    matters: f64,
}

impl RegionMeta {
    /// The round face `i` is exactly, if any.
    #[inline(always)]
    fn exact_round(&self, i: u32) -> Option<u8> {
        let r = self.round_of_face[i as usize];
        (r != u8::MAX).then_some(r)
    }
}

/// A fitted linear bound of a round face over one piece: `r + a . (x - c)` (`neg == pos == a`).
#[derive(Clone, Copy, Default)]
struct FittedBound {
    r: f64,
    a: [f64; 3],
    c: V3,
}

/// The round faces' linear bounds over one piece.
#[derive(Clone, Copy, Default)]
struct Fitted {
    bounds: [FittedBound; ROUNDS],
}

#[derive(Clone, Copy, Default)]
struct FittedBoth {
    /// Lower bound on f (used for UPPER=true / outer volume bound: f <= 0).
    r_out: f64,
    /// Upper bound on f (used for UPPER=false / inner volume bound: f < 0).
    r_in: f64,
    a: [f64; 3],
    c: V3,
}

#[derive(Clone, Copy, Default)]
struct FittedBothSet {
    bounds: [FittedBoth; ROUNDS],
}

impl FittedBothSet {
    #[inline]
    fn extract<const UPPER: bool>(&self, valid: u8) -> Fitted {
        let mut out = Fitted::default();
        let mut rem = valid;
        while rem != 0 {
            let r = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            let b = &self.bounds[r];
            out.bounds[r] = FittedBound { r: if UPPER { b.r_out } else { b.r_in }, a: b.a, c: b.c };
        }
        out
    }
}

#[inline]
fn volume_of(x: &[[f64; 2]; 3]) -> f64 {
    (x[0][1] - x[0][0]) * (x[1][1] - x[1][0]) * (x[2][1] - x[2][0])
}

/// `x - y` rounded up (`upper`) or down: the end of `sub_o` of the two points on that side, with one two-sum.
#[inline]
fn diff(x: f64, y: f64, upper: bool) -> f64 {
    add_dir(x, -y, upper)
}

/// A bound's least and greatest values over a piece, rounded outward.
#[inline]
fn range_bound(f: &Bound, x: &[[f64; 2]; 3]) -> (f64, f64) {
    let (mut lo, mut hi, mut size) = (f.r, f.r, f.r.abs());
    for k in 0..3 {
        let (c, [x0, x1]) = (f.c[k], x[k]);
        let e0 = if x0 < c { f.neg[k] } else { f.pos[k] } * (x0 - c);
        let e1 = if x1 > c { f.pos[k] } else { f.neg[k] } * (x1 - c);
        // Linear either side of the centre: its extremes are at the ends or there, where it adds 0.
        let (mut l, mut h) = if e0 <= e1 { (e0, e1) } else { (e1, e0) };
        if x0 < c && c < x1 {
            (l, h) = (l.min(0.0), h.max(0.0));
        }
        lo += l;
        hi += h;
        size += e0.abs().max(e1.abs());
    }
    // Four terms, each a rounded product of a rounded difference: under 8 ulps of their sizes' sum.
    let pad = 8.0 * EPS * size + f64::MIN_POSITIVE;
    (lo - pad, hi + pad)
}

#[inline(always)]
fn range_linear(f: &FittedBound, x: &[[f64; 2]; 3]) -> (f64, f64) {
    let (mut lo, mut hi, mut size) = (f.r, f.r, f.r.abs());
    for k in 0..3 {
        let ak = f.a[k];
        if ak != 0.0 {
            let ck = f.c[k];
            let e0 = ak * (x[k][0] - ck);
            let e1 = ak * (x[k][1] - ck);
            let (l, h) = if e0 <= e1 { (e0, e1) } else { (e1, e0) };
            lo += l;
            hi += h;
            size += e0.abs().max(e1.abs());
        }
    }
    let pad = 8.0 * EPS * size + f64::MIN_POSITIVE;
    (lo - pad, hi + pad)
}

#[inline(always)]
fn range_linear_both(f: &FittedBoth, x: &[[f64; 2]; 3]) -> ((f64, f64), (f64, f64)) {
    let (mut lo_lin, mut hi_lin, mut size_lin) = (0.0, 0.0, 0.0);
    for k in 0..3 {
        let ak = f.a[k];
        if ak != 0.0 {
            let ck = f.c[k];
            let e0 = ak * (x[k][0] - ck);
            let e1 = ak * (x[k][1] - ck);
            let (l, h) = if e0 <= e1 { (e0, e1) } else { (e1, e0) };
            lo_lin += l;
            hi_lin += h;
            size_lin += e0.abs().max(e1.abs());
        }
    }
    let pad_in = 8.0 * EPS * (f.r_in.abs() + size_lin) + f64::MIN_POSITIVE;
    let pad_out = 8.0 * EPS * (f.r_out.abs() + size_lin) + f64::MIN_POSITIVE;
    ((f.r_in + lo_lin - pad_in, f.r_in + hi_lin + pad_in), (f.r_out + lo_lin - pad_out, f.r_out + hi_lin + pad_out))
}

/// Each part's value with the faces `yes` all hold and `no` none, and where `OPENS`, the open faces it turns on.
fn eval_values<const UPPER: bool, const OPENS: bool>(parts: &[Part], yes: u32, no: u32, root: usize, val: &mut [u8], open: &mut [u32]) {
    (val[NEVER as usize], val[ALWAYS as usize], val[MAYBE as usize]) = (NO, YES, if UPPER { YES } else { NO });
    for p in 3..=root {
        let part = parts[p];
        let (v, o) = match part {
            Part::Fixed => unreachable!("the first three"),
            Part::Face(i) if yes >> i & 1 == 1 => (YES, 0),
            Part::Face(i) if no >> i & 1 == 1 => (NO, 0),
            Part::Face(i) => (OPEN, 1 << i),
            Part::And(a, b) | Part::Or(a, b) | Part::Known(a, b) => {
                let (a, b) = (a as usize, b as usize);
                // An and ends at a no and passes a yes; an or the reverse.
                let is_and = matches!(part, Part::And(..)) || (UPPER && matches!(part, Part::Known(..)));
                let (ends, passes) = if is_and { (NO, YES) } else { (YES, NO) };
                let open_of = |q: usize| if OPENS { open[q] } else { 0 };
                if val[a] == ends || val[b] == ends {
                    (ends, 0)
                } else if val[a] == passes {
                    (val[b], open_of(b))
                } else if val[b] == passes {
                    (val[a], open_of(a))
                } else {
                    (OPEN, open_of(a) | open_of(b))
                }
            }
        };
        val[p] = v;
        if OPENS {
            open[p] = o;
        }
    }
}

/// Narrow `root` past any joins whose one child already passes.
#[inline]
fn narrow_root<const UPPER: bool>(parts: &[Part], mut root: usize, val: &[u8]) -> usize {
    while let Part::And(a, b) | Part::Or(a, b) | Part::Known(a, b) = parts[root] {
        let (a, b) = (a as usize, b as usize);
        let is_and = matches!(parts[root], Part::And(..)) || (UPPER && matches!(parts[root], Part::Known(..)));
        let passes = if is_and { YES } else { NO };
        if val[a] == passes {
            root = b;
        } else if val[b] == passes {
            root = a;
        } else {
            break;
        }
    }
    root
}

/// Bitmask of halvable axes whose change `slopes[k] * (x[k][1] - x[k][0])` is at least half the largest.
#[inline(always)]
fn change_mask(x: &[[f64; 2]; 3], slopes: [f64; 3]) -> u8 {
    let change: [f64; 3] = std::array::from_fn(|k| {
        let [x0, x1] = x[k];
        let m = 0.5 * x0 + 0.5 * x1;
        if x0 < m && m < x1 { slopes[k] * (x1 - x0) } else { 0.0 }
    });
    let most = change[0].max(change[1]).max(change[2]);
    if !(most > 0.0) {
        return 0;
    }
    let mut mask = 0u8;
    for k in 0..3 {
        if change[k] >= 0.5 * most {
            mask |= 1 << k;
        }
    }
    mask
}

#[inline(always)]
fn halve_box(x: [[f64; 2]; 3], mask: u8) -> ([[[f64; 2]; 3]; 8], usize) {
    let mut pieces = [x; 8];
    let mut count = 1;
    for k in 0..3 {
        if (mask >> k) & 1 != 0 {
            let m = 0.5 * x[k][0] + 0.5 * x[k][1];
            for idx in 0..count {
                pieces[count + idx] = pieces[idx];
                pieces[idx][k][1] = m;
                pieces[count + idx][k][0] = m;
            }
            count *= 2;
        }
    }
    (pieces, count)
}
