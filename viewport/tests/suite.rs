//! Consolidated integration test binary for stateless CPU, shader-naga, and GPU-lit suites
//! (reduces 11 separate link steps and duplicate `support/` compilations into one binary while
//! keeping every test file at its original path).

#[path = "support/harness.rs"]
mod harness;
#[path = "support/host.rs"]
mod host;
#[path = "support/kernel.rs"]
mod kernel;
#[path = "support/model.rs"]
mod model;

#[path = "grids.rs"]
mod grids;
#[path = "ink_open.rs"]
mod ink_open;
#[path = "kernel_semantics.rs"]
mod kernel_semantics;
#[path = "layouts.rs"]
mod layouts;
#[path = "lit.rs"]
mod lit;
#[path = "mechanism.rs"]
mod mechanism;
#[path = "ranges.rs"]
mod ranges;
#[path = "regressions.rs"]
mod regressions;
#[path = "shaders.rs"]
mod shaders;
#[path = "sound.rs"]
mod sound;
#[path = "structure.rs"]
mod structure;
