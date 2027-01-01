//! Structured shape construction IR recorded opt-in during kernel evaluation.
//!
//! Normal document loads leave recording disabled (`Doc::construction` is `None`),
//! paying zero allocation or graph overhead. When enabled via the `*_with_construction`
//! loaders (or `ink inspect --construction`), the evaluator captures canonical primitives,
//! 2D profiles, transforms, booleans, modifiers, routed cables, and assembly metadata
//! alongside the SDF graph, with an explicit `OpaqueField` fallback for custom math fields.

mod features;
mod ir;
mod record;
mod resolve;

#[cfg(test)]
mod tests;

pub use features::{Feature, FeatureKind};
pub use ir::{
    AnalyticField, AssemblyChildConstruction, AssemblyConstruction, Axis, BlendBoolean, BodyConstruction, CONSTRUCTION_SCHEMA_VERSION, CablePiece, CableSection, DocConstruction,
    ExtrudeEndTreatment, FrameConstruction, InstanceConstruction, Mat4, MaterialInfo, MetricThreadInfo, PlacedFrameConstruction, PolygonDraft, PolygonVertex, Profile2D, ShapeNode,
    SweepKind, ThreadAnnotation, mat4_identity,
};
pub(crate) use record::{Recorder, is_canonical_std_op};
