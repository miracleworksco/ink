use super::sums::{NEAR, far_is_air};
use super::*;
use crate::query::proof::worked;
use ink_core::eval::{eval_interval_rounded_far, eval_interval_rounded_while};

/// Linear forms collect terms over the reals. Replay the original tape on the
/// complement before accepting a sector or compact-box cover of the rounded field.
/// When the box walk runs out of reads, keep the unexplored boxes for the next
/// round. It visits them in the same order as a single walk with the full budget.
pub(super) fn certify_on(tape: &Tape, ctx: &Ctx, proposal: Extent, limit: Limit, (cones, reads): (usize, usize), kept: &mut Option<Exterior>) -> Result<Option<Extent>, Undecided> {
    let mut proof = RoundedCover { tape, ctx, limit, clamps: Vec::new(), values: Vec::new() };
    Ok(match proposal {
        Extent::Bounded(lo, hi) => {
            let widened = certified_box(lo, hi, |slab| proof.air(slab, 0));
            if widened == Some((lo, hi)) {
                return Ok(Some(proposal));
            }
            proof.clamp_material();
            if kept.is_none() && proof.air_by_cones(lo, hi, cones) {
                return Ok(Some(proposal));
            }
            let Some(mut left) = kept.take().or_else(|| Exterior::of((lo, hi), EVERYWHERE)) else { return Ok(widened.map(|(lo, hi)| Extent::Bounded(lo, hi))) };
            match left.account(&mut |slab| proof.air(slab, 0), limit, reads) {
                Ok(true) => Some(proposal),
                Err(u) if reads < EXTERIOR_READS && !limit.reached() => {
                    *kept = Some(left);
                    return Err(u);
                }
                _ => widened.map(|(lo, hi)| Extent::Bounded(lo, hi)),
            }
        }
        Extent::Empty => proof.air([I::new(-f64::MAX, f64::MAX); 3], 0).then_some(proposal),
        _ => None,
    })
}

/// `certify_on`, from the start.
#[cfg(test)]
pub(super) fn certify_cover(tape: &Tape, ctx: &Ctx, proposal: Extent, limit: Limit, reads: usize) -> Result<Option<Extent>, Undecided> {
    certify_on(tape, ctx, proposal, limit, (reads, reads), &mut None)
}

/// Cones get one attempt. The box walk can resume, so advance it alongside the
/// walks proposing covers. A hard exterior can otherwise use a million reads
/// before a simpler bound is tried. The last round still allows the full search.
pub(super) fn certify_reads(budget: usize) -> (usize, usize) {
    let cones = budget.saturating_mul(1 << 12).min(EXTERIOR_READS);
    let boxes = if budget < super::extent::EXTENT_BUDGET { budget } else { EXTERIOR_READS };
    (cones, boxes)
}

pub(in crate::query) const EXTERIOR_READS: usize = 1 << 20;

/// An exterior not accounted for within the reads it was given.
#[derive(Debug, PartialEq)]
pub(in crate::query) struct Undecided;

#[test]
fn an_empty_cover_must_account_for_rounding_in_corner_reach() {
    use ink_core::eval::eval_point;
    use ink_core::graph::{Graph, Var};

    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (one, guard) = (g.constant(1.0), g.constant(-1.0));
    let reach = g.corner_reach(x, x, one, guard);
    let witness = [2f64.powi(54), 0.0, 0.0];
    let (q, zero) = (g.constant(witness[0]), g.constant(0.0));
    let neg_q = g.neg(q);
    let limited = g.max(x, neg_q);
    let limited = g.min(limited, q);
    let half = g.constant(0.5);
    let ctx = Ctx::new(0.0, vec![]);
    // Both frames reach q. The varying frame centres the interval calculation at zero.
    for frame_x in [q, limited] {
        let at = g.subst(reach, &[(Var::X, frame_x), (Var::Y, zero), (Var::Z, zero)]);
        let field = g.sub(half, at);
        let tape = Tape::new(&g, field);
        // q + (1 - q) rounds to zero, so the reach at the witness is one.
        assert_eq!(eval_point(&tape, &ctx, witness), -0.5);
        assert_eq!(ink_core::eval::eval_interval_rounded_while(&tape, &ctx, [I::ENTIRE; 3], &[], &mut Vec::new(), || Ok::<(), ()>(())), Ok(Some(I::ENTIRE)));
        assert_eq!(certify_cover(&tape, &ctx, Extent::Empty, Limit::NEVER, EXTERIOR_READS), Ok(None));
    }
}

/// A turned box's exterior is accounted for only by splitting it. Too few reads leave the
/// cover undecided, not refused, and the last budget reads as many as any certification.
#[test]
fn a_cover_undecided_within_its_reads_is_certified_with_more() {
    use super::extent::EXTENT_BUDGET;
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (c, s) = (g.constant(0.8), g.constant(0.6));
    let (cx, sy, sx, cy) = (g.bin(BinOp::Mul, c, x), g.bin(BinOp::Mul, s, y), g.bin(BinOp::Mul, s, x), g.bin(BinOp::Mul, c, y));
    let (u, v) = (g.bin(BinOp::Add, cx, sy), g.bin(BinOp::Sub, cy, sx));
    let side = |g: &mut Graph, a, h: f64| {
        let a = g.un(UnOp::Abs, a);
        let h = g.constant(h);
        g.bin(BinOp::Sub, a, h)
    };
    let (su, sv, sz) = (side(&mut g, u, 3.0), side(&mut g, v, 1.0), side(&mut g, z, 1.0));
    let uv = g.bin(BinOp::Max, su, sv);
    let field = g.bin(BinOp::Max, uv, sz);
    let tape = Arc::new(Tape::new(&g, field));
    let ctx = Ctx::new(0.0, vec![]);
    // Its box: 0.8 * 3 + 0.6 * 1 across x, 0.6 * 3 + 0.8 * 1 across y.
    let proposal = Extent::Bounded([-3.001, -2.601, -1.001], [3.001, 2.601, 1.001]);
    assert_eq!(certify_cover(&tape, &ctx, proposal, Limit::NEVER, 1), Err(Undecided));
    assert_eq!(certify_cover(&tape, &ctx, proposal, Limit::NEVER, EXTERIOR_READS), Ok(Some(proposal)));
    let (cones, boxes) = certify_reads(EXTENT_BUDGET >> 10);
    assert!(boxes < cones);
    assert_eq!(certify_reads(EXTENT_BUDGET), (EXTERIOR_READS, EXTERIOR_READS));
    // Asked a little more at a time it ends as it does asked once, having read each box once.
    let whole = {
        let mut left = Exterior::of(([-3.001, -2.601, -1.001], [3.001, 2.601, 1.001]), EVERYWHERE).unwrap();
        let mut proof = RoundedCover { tape: &tape, ctx: &ctx, limit: Limit::NEVER, clamps: Vec::new(), values: Vec::new() };
        assert_eq!(left.account(&mut |b| proof.air(b, 0), Limit::NEVER, EXTERIOR_READS), Ok(true));
        left.read
    };
    let mut left = Exterior::of(([-3.001, -2.601, -1.001], [3.001, 2.601, 1.001]), EVERYWHERE).unwrap();
    let (mut proof, mut asked) = (RoundedCover { tape: &tape, ctx: &ctx, limit: Limit::NEVER, clamps: Vec::new(), values: Vec::new() }, 0);
    for reads in (1..).map(|k| k * whole / 7) {
        let got = left.account(
            &mut |b| {
                asked += 1;
                proof.air(b, 0)
            },
            Limit::NEVER,
            reads,
        );
        assert_eq!(got, if reads < whole { Err(Undecided) } else { Ok(true) }, "{reads} of {whole}");
        if got.is_ok() {
            break;
        }
    }
    assert_eq!(asked, whole);
}

/// A stair's band (stair.rs in ink-lang) holds the original's floats, which may
/// be anywhere in it: 2^-35 + w, w in +-2^-34, is 2^-35 at the representative
/// and reaches -2^-35, as the far-boundary stair's float does. The rounded
/// replay reads the whole band and never certifies it air.
#[test]
fn an_empty_cover_must_read_every_number_in_a_band() {
    use ink_core::eval::eval_point;
    use ink_core::graph::{Graph, Var};

    let mut g = Graph::new();
    let x = g.var(Var::X);
    let w = g.within(-2f64.powi(-34), 2f64.powi(-34), 0.0, 1);
    let e = g.constant(2f64.powi(-35));
    let f = g.add(e, w);
    let (yes, no) = (g.constant(-1.0), g.constant(1.0));
    let field = g.select(f, yes, no);
    let field = g.max(field, x);
    let tape = Tape::new(&g, field);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(eval_point(&tape, &ctx, [-1.0, 0.0, 0.0]), 1.0);
    assert_eq!(certify_cover(&tape, &ctx, Extent::Empty, Limit::NEVER, EXTERIOR_READS), Ok(None));
    let left = [I::new(-2.0, -1.0), I::point(0.0), I::point(0.0)];
    let rounded = ink_core::eval::eval_interval_rounded_while(&tape, &ctx, left, &[], &mut Vec::new(), || Ok::<(), ()>(())).unwrap().unwrap();
    assert!(rounded.contains(-1.0), "{rounded:?}");
}

pub(super) struct RoundedCover<'a> {
    pub(super) tape: &'a Tape,
    pub(super) ctx: &'a Ctx,
    pub(super) limit: Limit<'a>,
    pub(super) clamps: Vec<(usize, I)>,
    pub(super) values: Vec<I>,
}

impl RoundedCover<'_> {
    fn range(&mut self, cell: [I; 3]) -> Result<Option<I>, Stopped> {
        worked(self.tape);
        eval_interval_rounded_while(self.tape, self.ctx, cell, &self.clamps, &mut self.values, || if self.limit.reached() { Err(Stopped) } else { Ok(()) })
    }

    /// A field can depend on z*x while a different term confines z. Keep a
    /// level constraint only after proving its excluded half contains no material.
    pub(super) fn clamp_material(&mut self) {
        let domain = [I::new(-f64::MAX, f64::MAX); 3];
        for &(i, level) in ink_core::sign::levels(self.tape).iter().take(64) {
            let below = I::new(f64::NEG_INFINITY, level);
            let above = I::new(level, f64::INFINITY);
            for (side, rest) in [(below, above), (above, below)] {
                self.clamps.push((i as usize, side));
                let range = self.range(domain);
                self.clamps.pop();
                match range {
                    Err(_) => return,
                    Ok(v) if v.is_none_or(I::none_inside) => {
                        self.clamps.push((i as usize, rest));
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether every float outside `lo`..`hi` is accounted for with most read as cones (`far_is_air`): the floats
    /// nearer than those start and farther than they end are read box by box.
    pub(super) fn air_by_cones(&mut self, lo: V3, hi: V3, reads: usize) -> bool {
        if !matches!(self.range([I::new(-f64::MAX, f64::MAX); 3]), Ok(Some(_))) {
            return false;
        }
        let (values, kept) = (self.values.clone(), self.clamps.len());
        let mut rates = Vec::new();
        let far = far_is_air(self.tape, &values, (lo, hi), |cell, ranges, rays| {
            self.clamps.extend_from_slice(ranges);
            worked(self.tape);
            let limit = self.limit;
            let range =
                eval_interval_rounded_far(self.tape, self.ctx, cell, &self.clamps, rays, &mut self.values, &mut rates, || if limit.reached() { Err(Stopped) } else { Ok(()) });
            self.clamps.truncate(kept);
            range.is_ok_and(|r| r.is_none_or(I::none_inside))
        });
        let Some((far_lo, far_hi)) = far else { return false };
        // Rounded out, so the boxes meet the cones.
        let near = |end: f64, other: f64| 0.5 * end + 0.5 * other + (2.0 * NEAR) * (0.5 * end - 0.5 * other);
        let start = (std::array::from_fn(|k| near(lo[k], hi[k])), std::array::from_fn(|k| near(hi[k], lo[k])));
        let limit = self.limit;
        let mut air = |slab| self.air(slab, 0);
        exterior_within((lo, hi), start, &mut air, limit, reads) == Ok(true) && partitioned_exterior(far_lo, far_hi, &mut air, limit, reads) == Ok(true)
    }

    /// A repeated operand must take the same value at every read, including
    /// when it overflows. Prove the finite and infinite cases separately.
    fn air(&mut self, cell: [I; 3], depth: usize) -> bool {
        match self.range(cell) {
            Err(_) => return false,
            Ok(range) if range.is_none_or(I::none_inside) => return true,
            _ => {}
        }
        if depth >= 6 {
            return false;
        }
        let Some((i, r)) = self.values.iter().copied().enumerate().find(|(_, r)| !r.is_finite() && r.lo != r.hi) else { return false };
        let cases = [I::new(-f64::MAX, f64::MAX), I::point(f64::NEG_INFINITY), I::point(f64::INFINITY)];
        cases.into_iter().filter(|c| c.lo <= r.hi && r.lo <= c.hi).all(|c| {
            self.clamps.push((i, c));
            let air = self.air(cell, depth + 1);
            self.clamps.pop();
            air
        })
    }
}

/// Certify one face at a time over the finite floats. Earlier axes can use
/// their proven ranges. If a tight face is undecided, move only that face out.
pub(in crate::query) fn certified_box(mut lo: V3, mut hi: V3, mut air: impl FnMut([I; 3]) -> bool) -> Option<(V3, V3)> {
    let width = max_extent(lo, hi);
    let mut remaining = [I::new(-f64::MAX, f64::MAX); 3];
    for k in 0..3 {
        for upper in [false, true] {
            let end = if upper { &mut hi[k] } else { &mut lo[k] };
            *end = [0.0, width, 2.0 * width].into_iter().find_map(|margin| {
                let edge = if upper { *end + margin } else { *end - margin };
                if !edge.is_finite() {
                    return None;
                }
                let mut slab = remaining;
                slab[k] = if upper { I::new(edge.next_up(), f64::MAX) } else { I::new(-f64::MAX, edge.next_down()) };
                (slab[k].lo > slab[k].hi || air(slab) || quadrants_are_air(slab, k, &mut air)).then_some(edge)
            })?;
        }
        remaining[k] = I::new(lo[k], hi[k]);
    }
    Some((lo, hi))
}

/// Plain intervals can lose the relation between coordinates on a whole face.
/// Cover its faces, edges and corners with disjoint boxes; bisect an undecided
/// box on its longest axis until every exterior float has been accounted for:
/// false at an undecided single float, undecided past `reads` or the limit.
pub(in crate::query) fn partitioned_exterior(lo: V3, hi: V3, air: &mut impl FnMut([I; 3]) -> bool, limit: Limit, reads: usize) -> Result<bool, Undecided> {
    exterior_within((lo, hi), EVERYWHERE, air, limit, reads)
}

const EVERYWHERE: (V3, V3) = ([-f64::MAX; 3], [f64::MAX; 3]);

/// `partitioned_exterior`, of the floats within `place` alone.
fn exterior_within(inner: (V3, V3), place: (V3, V3), air: &mut impl FnMut([I; 3]) -> bool, limit: Limit, reads: usize) -> Result<bool, Undecided> {
    Exterior::of(inner, place).map_or(Ok(false), |mut left| left.account(air, limit, reads))
}

/// The boxes of an exterior not yet accounted for, the next last, and how many have been read.
pub(super) struct Exterior {
    left: Vec<[I; 3]>,
    read: usize,
}

impl Exterior {
    /// Every float of `place` outside `lo`..`hi`. None where that is no box.
    fn of((lo, hi): (V3, V3), place: (V3, V3)) -> Option<Exterior> {
        let width = max_extent(lo, hi);
        if !(width.is_finite() && width > 0.0) {
            return None;
        }
        let bands: [[I; 3]; 3] = std::array::from_fn(|k| [I { lo: place.0[k], hi: lo[k].next_down() }, I::new(lo[k], hi[k]), I { lo: hi[k].next_up(), hi: place.1[k] }]);
        let left = (0..27).filter(|&n| n != 13).map(|n| [bands[0][n % 3], bands[1][n / 3 % 3], bands[2][n / 9]]).filter(|b| b.iter().all(|r| r.lo <= r.hi)).collect();
        Some(Exterior { left, read: 0 })
    }

    /// Reads on until `reads` have been read in all.
    fn account(&mut self, air: &mut impl FnMut([I; 3]) -> bool, limit: Limit, reads: usize) -> Result<bool, Undecided> {
        while let Some(&(mut b)) = self.left.last() {
            if limit.reached() || self.read >= reads {
                return Err(Undecided);
            }
            self.left.pop();
            self.read += 1;
            if air(b) {
                continue;
            }

            let widths = b.map(|r| 0.5 * r.hi - 0.5 * r.lo);
            let Some(k) = (0..3).filter(|&k| b[k].lo < b[k].hi).max_by(|&a, &b| widths[a].total_cmp(&widths[b])) else { return Ok(false) };
            let mid = exterior_split(b[k].lo, b[k].hi);
            let mut other = b;
            other[k].lo = mid.next_up();
            b[k].hi = mid;
            self.left.push(b);
            self.left.push(other);
        }
        Ok(true)
    }
}

/// Partition point `mid` with `lo <= mid < hi` for finite floats.
/// Splits across 0 and +/-1 first, and uses IEEE-754 bit midpoint when endpoints
/// span more than 4x so `[-f64::MAX, f64::MAX]` reaches object scale in ~10 steps
/// instead of >1000 linear halvings.
#[inline]
fn exterior_split(lo: f64, hi: f64) -> f64 {
    if lo < 0.0 && hi > 0.0 {
        return 0.0;
    }
    if lo == 0.0 && hi > 1.0 {
        return 1.0;
    }
    if lo < -1.0 && hi == 0.0 {
        return -1.0;
    }
    if lo > 0.0 && hi > 4.0 * lo {
        let (a, b) = (lo.to_bits(), hi.to_bits());
        return f64::from_bits(a + ((b - a) >> 1));
    }
    if hi < 0.0 && lo < 4.0 * hi {
        let (a, b) = ((-hi).to_bits(), (-lo).to_bits());
        return -f64::from_bits(a + ((b - a) >> 1));
    }
    I::new(lo, hi).mid().min(hi.next_down())
}

/// A sum and a difference can each span zero over a slab, but stay separated
/// once the signs of its other two coordinates are known.
fn quadrants_are_air(slab: [I; 3], k: usize, air: &mut impl FnMut([I; 3]) -> bool) -> bool {
    let (a, b) = ((k + 1) % 3, (k + 2) % 3);
    let halves = |r: I| [I::new(r.lo, r.hi.min(0.0)), I::new(r.lo.max(0.0), r.hi)];
    for x in halves(slab[a]) {
        for y in halves(slab[b]) {
            let mut part = slab;
            (part[a], part[b]) = (x, y);
            if x.lo <= x.hi && y.lo <= y.hi && !air(part) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod exterior_tests {
    use super::*;

    #[test]
    fn exterior_split_covers_huge_domain_in_logarithmic_steps() {
        let mut calls = 0usize;
        // Outside [-10, 10]^3 every slab is air once it does not straddle [-10, 10]^3.
        let mut air = |b: [I; 3]| {
            calls += 1;
            b[0].hi < -10.0 || b[0].lo > 10.0 || b[1].hi < -10.0 || b[1].lo > 10.0 || b[2].hi < -10.0 || b[2].lo > 10.0
        };
        let ok = partitioned_exterior([-12.0; 3], [12.0; 3], &mut air, Limit::current(), 256);
        assert_eq!(ok, Ok(true));
        assert!(calls < 32, "expected logarithmic splits across [-f64::MAX, f64::MAX], got {calls} calls");
    }
}
