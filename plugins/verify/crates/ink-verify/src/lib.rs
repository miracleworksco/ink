//! Assembly, serviceability and manufacturing checks (Runout-inspired) built natively on Ink.
//!
//! Proofs that parts can be put in and taken out along a path, wall thickness measured by rays inward from the surface,
//! and a manifest of checks, all of Ink's exact fields rather than of triangles. Whether parts clash is `ink interfere`'s
//! to say, at rest and in motion: [`interfere`] asks it.
//!
//! On the same core it answers design-for-assembly and design-for-manufacture questions:
//! - `tool_access`: DFA tool-access reach & swing-arc proofs (hex L-key, screwdriver,
//!   ratchet+socket, open-end wrench, finger pinch) + serviceability removal-depth checks.
//! - `spatial`: which straight ways off are clear (`free_directions`), and an order to build in and what stops it
//!   (`draft_sequence`).
//! - `dfm`: multi-process DFM suite (`3d-print`, `cnc`, `sheet-metal`, `molded-plastic`)
//!   returning structured diagnostics with exact 3D coordinates and fix hints.

pub mod attachment;
pub mod broadphase;
pub mod dfm;
pub mod fastener;
pub mod fastener_fit;
pub mod fields;
pub mod interfere;
mod joints;
pub mod manifest;
pub(crate) mod movement;
pub mod narrowphase;
pub mod octree;
pub mod report;
pub mod rigid;
pub mod scene;
pub mod sequence;
pub mod spatial;
pub mod swept;
pub mod tool_access;
pub mod types;
pub mod wall;

pub use fastener::{FastenerKind, FastenerSpec};
pub use rigid::{IntervalRigid, RigidTransform};
pub use scene::{AssemblyScene, ContactPairTapes, LocalShape, PlacedPart, SceneBuilder, SceneInfo};
pub use types::*;
