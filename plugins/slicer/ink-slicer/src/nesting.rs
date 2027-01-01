//! Multi-part build-plate auto-nesting and verified multi-part plate composition.
//!
//! Packs multiple targets or all printable bodies from an Ink assembly onto one or more
//! build plates (with 0°/90° Z-rotation, configurable part-to-part spacing, and bed-edge
//! margins), verifies zero overlap and exact SDF disjointness, and composes each plate into
//! a standard bed-placed [`crate::SdfField`] for verified G-code and `.gcode.3mf` slicing.

mod pack;
mod scene;

pub use pack::{
    NestConfig, NestLayout, NestPartInput, OverflowPart, PlacedPart, PlateLayout, SkippedPart,
    material_family, pack_parts, verify_plate_layout,
};
pub use scene::{NestScene, NestSelection, NestedPlate};
