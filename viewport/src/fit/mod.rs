#![allow(clippy::neg_cmp_op_on_partial_ord, clippy::nonminimal_bool)]
mod algebra;
mod boxes;
mod eval;
mod input;
mod memo;
mod narrow;
mod plain;
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
mod rounded;
mod shorten;
mod store;
mod stream;
#[cfg(test)]
mod tests;
mod tree;

pub use boxes::Part;
pub use input::{Late, body_until, body_until_lowered, fittable, guess_cells, lowered};
pub use narrow::Memo;
pub use stream::{Stored, fit_each};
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

/// A box the cut kept: its formula there (`program`), and the formula it was made from before
/// its repeats were written out for it (`raw_program`), the slope's (`store::cell_slope`).
#[derive(Clone, Copy, Debug)]
pub struct InCell {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub program: u32,
    pub raw_program: u32,
}

#[derive(Clone, Debug)]
pub struct BodyIn {
    pub name: String,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub programs: Vec<Vec<Step>>,
    pub cells: Vec<InCell>,
    pub full: u32,
    pub fitted: Vec<Part>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyFit {
    pub parts: Vec<Vec<Part>>,
}
