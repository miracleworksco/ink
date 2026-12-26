#![allow(clippy::neg_cmp_op_on_partial_ord, clippy::nonminimal_bool)]
mod algebra;
mod boxes;
mod cut;
mod memo;
mod model;
mod shorten;
mod store;
mod stream;
#[cfg(test)]
mod tests;
mod tree;

pub use boxes::Part;
pub use cut::{Late, Source, fittable, guess_cells, lowered};
pub use stream::{Stored, fit_body, fit_each};
pub use tree::Built;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Step {
    pub op: u8,
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub v: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub tol: f64,
    pub least: f64,
    pub cuts: u32,
    pub levels: u32,
    pub surfaces: usize,
    /// For a stand-in drawn until the body is fitted: a box is tried once, and drawn as a plane
    /// near its formula where that finds nothing, so none is refused.
    pub rough: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options { tol: 0.01, least: 0.0005, cuts: 2, levels: 6, surfaces: 8, rough: false }
    }
}

/// What fits of several bodies share: their threads' scratch.
#[derive(Default)]
pub struct Memo {
    tables: tree::Tables,
}
