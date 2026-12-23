//! Two views of one program: `ssa` (arguments are instruction indices) for
//! simplification, and `code` (register-allocated slots) for the evaluators. The
//! last instruction is the output.

mod compile;
mod fingerprint;
mod held;
mod instruction;
mod joins;
mod kept;
mod many;
mod program;
mod promise;
mod recognize;
mod region;
mod rotations;
mod rounding;
mod simplify;

#[cfg(test)]
mod tests;

pub use fingerprint::Names;
pub use instruction::{Ins, Op, Pass};
pub use program::Tape;
pub use promise::Promise;
pub use region::{PointValues, Sheet, SheetScratch, Sheets};
pub(crate) use rotations::Rotation;
pub use simplify::{BOTH, FIRST, OWN_TAPE_AT_MOST, SECOND};
