//! Sparse manifold dual contouring: one QEF vertex per patch (not per cell) keeps thin walls manifold;
//! ambiguous faces are resolved by the field at the face centre, which both neighbours compute identically.

mod analysis;
mod brick;
mod build;
mod contour;
mod flat;
mod fold;
pub mod printability;
mod proof;
mod report;
mod samples;
mod search;
mod solid;

#[cfg(test)]
mod tests;

pub use analysis::{Analysis, Mesh, Shell, analyze, edge_counts, find};
pub use build::{mesh, mesh_checked, mesh_in_time, mesh_whole, mesh_whole_with_local};
pub use flat::Even;
pub use fold::{Coordinates, folded_faces, folded_triangles};
pub use report::{BRICK_TRIANGLES, Limit, MAX_REGIONS, Region, Unresolved};
pub use solid::crossing;
