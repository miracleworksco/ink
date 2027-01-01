//! What a pair must keep, the tolerance bands, and a body's field evaluated over boxes.

use crate::scene::LocalShape;
use crate::types::Aabb;
use ink_core::eval::{Ctx, eval_interval_in};
use ink_core::interval::I;
use ink_core::tape::Tape;

/// What a pair must keep along the path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Need {
    /// Touching and sliding are fine; running into each other is not.
    Contact,
    /// The gap must stay at least this many mm.
    Clearance(f64),
}

impl Need {
    pub(super) fn reach(self) -> f64 {
        match self {
            Need::Contact => 0.0,
            Need::Clearance(c) => c,
        }
    }
}

/// The preset tolerance split into the bands that keep "clear" and "blocked" both provable:
/// a pass tolerates more than a block demands, so nothing sits undecidable between them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tolerance {
    pub(super) solver: f64,
    /// A block is a point deeper than this inside both bodies.
    pub(super) witness: f64,
    /// A pass proves nothing is deeper than this inside both bodies.
    pub(super) certify: f64,
    /// Travel before a block that may stay unproven.
    pub(super) travel: f64,
    /// Travel resolution of the bisection that walks a block back to its start.
    pub(super) bisect: f64,
    /// Cells smaller than this are not split further.
    pub(super) atom: f64,
}

impl Tolerance {
    pub(super) fn of(solver: f64) -> Self {
        Self { solver, witness: solver / 8.0, certify: solver / 4.0, travel: solver, bisect: solver / 32.0, atom: solver / 128.0 }
    }
}

/// Tapes at most this long gain nothing from the octree's narrowed sub-tapes.
const NARROW_MIN_TAPE: usize = 64;

/// A shape's field with the context it is evaluated in.
#[derive(Clone, Copy)]
pub(super) struct Body<'a> {
    pub(super) shape: &'a LocalShape,
    pub(super) ctx: &'a Ctx,
    narrow: bool,
}

impl<'a> Body<'a> {
    pub(super) fn of(shape: &'a LocalShape, ctx: &'a Ctx) -> Self {
        Self { shape, ctx, narrow: shape.tape.len() > NARROW_MIN_TAPE && !shape.depends_on_t }
    }
}

impl Body<'_> {
    /// The shortest tape valid over `local`: an octree cell's narrowed tape holds only inside
    /// that cell, so a box reaching outside the shape's bounds gets the full tape.
    fn tape(&self, local: &[I; 3]) -> &Tape {
        let bb = &self.shape.local_aabb;
        if self.narrow && (0..3).all(|k| local[k].lo >= bb.lo[k] && local[k].hi <= bb.hi[k]) {
            let query = Aabb::new([local[0].lo, local[1].lo, local[2].lo], [local[0].hi, local[1].hi, local[2].hi]);
            self.shape.octree(self.ctx).tape_over(&query, &self.shape.tape)
        } else {
            &self.shape.tape
        }
    }

    /// Enclosure of the field over a local box.
    fn range(&self, local: &[I; 3], work: &mut Work) -> I {
        work.n_evals += 1;
        eval_interval_in(self.tape(local), self.ctx, *local, None, &mut work.slots)
    }

    /// `(lo, hi)` for sign questions, using that the solid lies inside the shape's bounds:
    /// `lo > 0` proves no solid in the box, `lo >= -d` that nothing in it is deeper than `d`,
    /// `hi < -d` that all of it is deeper than `d`. Not an enclosure outside the bounds.
    pub(super) fn sign_range(&self, local: &[I; 3], work: &mut Work) -> (f64, f64) {
        let bb = &self.shape.local_aabb;
        let mut inside = *local;
        let mut cut = false;
        for k in 0..3 {
            let (lo, hi) = (local[k].lo.max(bb.lo[k]), local[k].hi.min(bb.hi[k]));
            if lo > hi {
                return (f64::INFINITY, f64::INFINITY);
            }
            cut |= lo > local[k].lo || hi < local[k].hi;
            inside[k] = I::new(lo, hi);
        }
        let v = self.range(&inside, work);
        (v.lo, if cut { f64::INFINITY } else { v.hi })
    }
}

/// Scratch reused across one pair's evaluations.
#[derive(Default)]
pub(super) struct Work {
    pub(super) slots: Vec<I>,
    pub(super) n_evals: usize,
}
