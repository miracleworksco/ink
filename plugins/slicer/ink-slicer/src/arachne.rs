//! Local medial wall allocation. The public Arachne names are retained for
//! callers of the original opt-in wall policy.
mod allocate;
mod graph;
pub(crate) use allocate::{Allocation, Insets};

mod apply;
mod coverage;
mod params;
pub use apply::{ArachneLayerStats, ArachneReport, apply_arachne, wall_report};
pub use coverage::{CoverageReport, measure_coverage, measure_layer_coverage};

pub use params::{ArachneConfig, BeadParams, ThicknessSample, VariableBead, local_thickness};
