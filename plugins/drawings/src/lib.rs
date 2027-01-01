//! Direct-SDF 2D engineering drawings for ink: orthographic, isometric, section and detail views
//! traced from a model's exact field (no mesh), dimensioned and called out on a sheet, as PDF, PNG,
//! SVG and DXF. See README.md.

pub mod cli;
pub mod drawing;
pub mod edges;
pub mod features;
pub mod fit;
pub mod geom;
pub mod model;
pub mod package;
pub mod pdf;
pub mod png;
pub mod section;
pub mod sheet;
pub mod text;
mod thread_display;
pub mod trace;
pub mod view;

pub use drawing::{Cut, Datum, DrawError, Drawing, Gdt, HoleTableEntry, Options, Projection, Revision};
pub use model::Model;
pub use package::{CutProfileRecord, PackageManifest, SheetRecord, generate_package};
