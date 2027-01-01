//! Two small deterministic spatial helpers for an agent, not an assembly planner:
//! - [`free_directions`]: which straight exits are clear for a part or group, each proven with
//!   the swept prover, with the blocker and witness for every blocked one.
//! - [`draft_sequence`]: an order to build in, found by taking the assembly apart, and what stops the rest.
//! - [`retention`]: which parts only touch, proven by lifting each clear of everything it touches.

pub mod draft_sequence;
pub mod free_directions;
pub mod retention;

pub use draft_sequence::{DraftSequenceOptions, DraftSequenceResult, DraftStep, Past, Stuck, SubassemblyGroup, draft_sequence};
pub use free_directions::{DirectionProbe, FreeDirectionsOptions, FreeDirectionsResult, free_directions};
pub use retention::{EmptyHole, Floating, FreePart, Hold, Motion, RetentionOptions, RetentionResult, check_retention};
