mod basis;
mod blocks;
mod closure;
mod exact_ties;
mod solve;
#[cfg(test)]
mod tests;

pub use closure::Closure;
pub use solve::{Lift, Slopes};

pub(crate) use basis::{Basis, svd};
pub(crate) use blocks::{Blocks, MovePlan, tension_move_blocks, tension_slopes_blocks, tensions_blocks, undetermined_blocks};
pub(crate) use solve::{Moved, unmet_by_pulls};
#[cfg(test)]
pub(crate) use solve::{tension_move, tension_slopes, tensions, undetermined};

#[derive(Clone)]
pub struct Balance {
    pub joint: String,
    pub row: Vec<f64>,
    pub need: f64,
    pub noise: f64,
    /// What its lines' forces are read over: the most a line could turn or push its joint by (a moment's arm at most how far
    /// the line runs from the joint's axis, a force along a slide at most the force). A coefficient over it is the share of
    /// that reach the balance reads a line through, which falls to nothing at a dead point.
    pub reach: f64,
    /// Its coefficients' rates over t along the motion (none read: taken as still).
    pub rate: Vec<f64>,
    /// Whether a link acts on what it balances: one that reads its lines through under DEAD of its reach is at a dead point.
    pub linked: bool,
}

#[derive(Clone, Copy)]
pub struct Line {
    /// None for a real belt whose installed force per span is unknown.
    pub t0: Option<f64>,
    pub length: f64,
    pub held: bool,
    /// A link's line: it pushes as it pulls, so no pretension sets it and no push refuses it.
    pub link: bool,
}

impl Line {
    pub(crate) fn installed(&self) -> f64 {
        self.t0.expect("only components with known pretension have tension solutions and slopes")
    }
}

/// A solve's terms are read to a hundred-millionth of each, as they were before a direction's own rounding was counted: a one-way
/// line is refused past this, not past the rounding of a solve its balances barely fix.
const TERM: f64 = 1e-8;

/// A balance reading its links' forces through less than this share of their reach is at a dead point.
pub(crate) const DEAD: f64 = 1e-6;

/// A direction the balances, each over its own size, fix through no more than this share of what they fix best is left
/// free: at a moment (`Basis::of`), and so all along a step (`Closure::clear`).
const KEPT: f64 = 1e-5;

/// A line's share of what the balances leave free is none within this: the last bits of the free direction's own parts.
const LOOSE: f64 = 64.0 * f64::EPSILON;

/// A set's free direction reaches another set's line, over that line's share of its own set, by at most this, or its share
/// there is not installed with it (`Basis::spill`): within it, each round of lifting the sets one after another contracts
/// the residual by `most_rho < 0.5`, settling them to their rounding (verified after the rounds).
const SPILL: f64 = 1e-6;

/// Inline-or-heap scratch buffer avoiding heap allocations for small components (`len <= N`).
pub(super) struct Scratch<T: Copy, const N: usize> {
    stack: [T; N],
    heap: Vec<T>,
}

impl<T: Copy, const N: usize> Scratch<T, N> {
    #[inline]
    pub(super) fn new(fill: T) -> Self {
        Self { stack: [fill; N], heap: Vec::new() }
    }

    #[inline]
    pub(super) fn zeroed(&mut self, len: usize, fill: T) -> &mut [T] {
        if len <= N {
            self.stack[..len].fill(fill);
            &mut self.stack[..len]
        } else {
            self.heap.clear();
            self.heap.resize(len, fill);
            &mut self.heap
        }
    }

    #[inline]
    pub(super) fn slice(&mut self, len: usize, fill: T) -> &mut [T] {
        if len <= N {
            &mut self.stack[..len]
        } else {
            self.heap.resize(len, fill);
            &mut self.heap
        }
    }
}
