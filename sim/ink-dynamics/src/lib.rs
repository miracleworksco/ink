#[cfg(test)]
mod answers;
mod clause;
mod command;
mod couple;
pub mod coupling;
mod effort;
mod exact;
pub mod joint;
mod loaded;
mod loads;
mod mechanism;
mod model;
mod motors;
mod package;
mod path;
mod providers;
mod reactions;
mod series;
pub mod simulate;
mod simulation;
mod split;
mod steps;
mod supports;
mod tension;
#[cfg(test)]
mod tests;
mod unstated;
#[cfg(test)]
mod validation;

pub use self::command::{Read, read, read_kinematic};
pub use self::loads::{Load, NotApplied, loads_not_applied, loads_to_ground};
pub use self::mechanism::{SpeedBound, build, build_kinematic, build_states, drive_rate, joints, rate_bounds};
pub use self::model::riding;
pub use self::model::*;
pub use self::package::{Gravity, NOT_CHECKED, gravity, no_gravity, not_checked};
pub(crate) use self::providers::{Sprung, spring_effort, spring_steps, with_springs};
pub use self::reactions::{BEARING_OPEN, Divided, divided, placement_at, reaction, reaction_band, reaction_bound, reaction_bounds, reaction_in, reaction_moves, reaction_rounding};
pub use self::simulation::{Command, Following, Simulated, Springs, simulation};
pub use self::supports::{sits_on, supports_floating, supports_near};
pub use ink_core::eval::Ctx;
use ink_core::graph::NodeId;
pub use ink_core::interval::{add_up, sum_up};
pub use ink_core::v3;
use ink_lang::InkError;

type R<T> = Result<T, InkError>;
type V3 = [f64; 3];

pub type Rate = NodeId;

pub struct Dynamics;

// `code()` (build.rs), last so it hashes the rest of the crate.
include!(concat!(env!("OUT_DIR"), "/code.rs"));
