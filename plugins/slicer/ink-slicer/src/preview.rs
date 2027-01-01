//! Toolpath previews with zero external dependencies.
//!
//! A [`PreviewModel`] is built from a Stage 1 [`PrintPlan`](crate::plan::PrintPlan) (plus its
//! [`RiskReport`]) or parsed back from emitted G-code (which also shows scarf Z ramps and tool
//! colours). It exports:
//! - [`export_layer_svg`]: one layer as a crisp vector plot, every bead drawn at its true width,
//! - [`export_isometric_svg`]: the stacked layers in an isometric view,
//! - [`export_interactive_html`]: a single self-contained `.html` with a Canvas 2D layer scrubber,
//!   orbitable isometric view, role toggles, risk overlay panel and stats HUD.

mod from_gcode;
mod from_plan;
mod html;
mod svg;

pub use html::export_interactive_html;
pub use svg::{IsometricOptions, export_isometric_svg, export_layer_svg};

use crate::arc_fit::arc_sweep_angle;
use crate::plan::PathSegment;
use crate::risk::RiskReport;
use serde::{Deserialize, Serialize};

/// How the previews treat a kind.
#[derive(Clone, Copy, PartialEq)]
enum Drawn {
    /// Plastic, in its tool's colour when the print has several.
    Bead,
    /// Plastic that keeps its kind's colour whatever the tool.
    MarkedBead,
    /// A move that lays nothing: thin, dashed, hidden at first and never counted.
    Move,
}

/// One row per kind, so none can exist without its label, colour, SVG class and [`Drawn`].
macro_rules! preview_kinds {
    ($($(#[$doc:meta])* $kind:ident: $label:literal, $color:literal, $css:literal, $drawn:ident;)*) => {
        /// What a preview path is, for colour and toggles.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum PreviewKind {
            $($(#[$doc])* $kind,)*
        }

        impl PreviewKind {
            /// Every kind, each at its own number (`kind as usize`).
            pub const ALL: &[PreviewKind] = &[$(PreviewKind::$kind),*];

            fn row(self) -> (&'static str, &'static str, &'static str, Drawn) {
                match self {
                    $(PreviewKind::$kind => ($label, $color, $css, Drawn::$drawn),)*
                }
            }
        }
    };
}

preview_kinds! {
    OuterWall: "Outer wall", "#e8590c", "outer", Bead;
    HoleWall: "Hole wall", "#d6336c", "hole", Bead;
    InnerWall: "Inner wall", "#f5a524", "inner", Bead;
    /// A wall re-laid by Arachne with varying width.
    VariableWall: "Variable-width wall", "#2f9e44", "variable", Bead;
    /// A shared medial (thin-feature) bead.
    MedialBead: "Medial bead", "#12b886", "medial", Bead;
    ScarfSeam: "Scarf seam", "#7048e8", "scarf", MarkedBead;
    BottomSkin: "Bottom skin", "#1c7ed6", "bottom", Bead;
    TopSkin: "Top skin", "#4dabf7", "top", Bead;
    Infill: "Infill", "#b197fc", "infill", Bead;
    Support: "Support", "#40c057", "support", Bead;
    SupportInterface: "Support interface", "#0ca678", "support-if", Bead;
    PrimeTower: "Prime tower", "#868e96", "tower", MarkedBead;
    Travel: "Travel", "#adb5bd", "travel", Move;
}

impl PreviewKind {
    pub fn label(self) -> &'static str {
        self.row().0
    }

    pub fn color(self) -> &'static str {
        self.row().1
    }

    fn css(self) -> &'static str {
        self.row().2
    }

    /// Whether it lays plastic.
    fn extrudes(self) -> bool {
        self.row().3 != Drawn::Move
    }

    /// Whether it takes its tool's colour when the print has several.
    fn tool_colored(self) -> bool {
        self.row().3 == Drawn::Bead
    }
}

/// One drawn path: a polyline with a width per segment (`widths.len() == pts.len() - 1`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewPath {
    pub kind: PreviewKind,
    pub tool: usize,
    pub pts: Vec<[f64; 3]>,
    pub widths: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewLayer {
    pub index: usize,
    pub z_mm: f64,
    pub paths: Vec<PreviewPath>,
}

/// A risk marker anchored in the print.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskMarker {
    pub kind: String,
    pub z_min_mm: f64,
    pub z_max_mm: f64,
    pub xy_mm: [f64; 2],
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewModel {
    pub name: String,
    pub bed_mm: [f64; 3],
    pub layers: Vec<PreviewLayer>,
    pub risks: Vec<RiskMarker>,
    pub stats: Vec<(String, String)>,
    /// Display colour per tool slot.
    pub tool_colors: Vec<String>,
}

/// Options for [`PreviewModel::from_plan`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PreviewOptions {
    /// Highlight the first `L` mm of each outer-wall loop above layer 0 as a scarf seam
    /// (matching [`crate::seam::compile_gcode_with_scarf`]).
    pub scarf_length_mm: Option<f64>,
}

const ARC_STEP_MM: f64 = 0.25;

fn tessellate(seg: &PathSegment, z: f64, out: &mut Vec<[f64; 3]>) {
    match *seg {
        PathSegment::Line { end, .. } | PathSegment::Travel { end, .. } => {
            out.push([end[0], end[1], z]);
        }
        PathSegment::Arc {
            start,
            end,
            center,
            radius_mm,
            ccw,
            ..
        } => {
            let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
            let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
            let sweep = arc_sweep_angle(a0, a1, ccw);
            let n = ((radius_mm * sweep / ARC_STEP_MM).ceil() as usize).clamp(2, 256);
            for k in 1..=n {
                let th = sweep * k as f64 / n as f64;
                let a = if ccw { a0 + th } else { a0 - th };
                out.push([
                    center[0] + radius_mm * a.cos(),
                    center[1] + radius_mm * a.sin(),
                    z,
                ]);
            }
        }
    }
}

impl PreviewModel {
    /// Bounding box of all extruding geometry `(lo, hi)`.
    pub fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for l in &self.layers {
            for p in &l.paths {
                if !p.kind.extrudes() {
                    continue;
                }
                for q in &p.pts {
                    for a in 0..3 {
                        lo[a] = lo[a].min(q[a]);
                        hi[a] = hi[a].max(q[a]);
                    }
                }
            }
        }
        if !lo[0].is_finite() {
            return ([0.0; 3], self.bed_mm);
        }
        (lo, hi)
    }

}

fn risk_markers(r: &RiskReport) -> Vec<RiskMarker> {
    let mut out = Vec::new();
    for o in &r.overhangs {
        out.push(RiskMarker {
            kind: "overhang".into(),
            z_min_mm: o.z_min_mm,
            z_max_mm: o.z_max_mm,
            xy_mm: o.sample_xy_mm,
            detail: format!(
                "{:.0}° overhang, ~{:.1} mm² (z {:.2}–{:.2})",
                o.max_angle_deg, o.estimated_area_mm2, o.z_min_mm, o.z_max_mm
            ),
        });
    }
    for f in &r.floating_islands {
        out.push(RiskMarker {
            kind: "island".into(),
            z_min_mm: f.z_mm,
            z_max_mm: f.z_mm,
            xy_mm: f.centroid_xy_mm,
            detail: format!(
                "floating island {:.1} mm² at layer {}",
                f.area_mm2, f.layer_index
            ),
        });
    }
    for t in &r.thin_walls {
        out.push(RiskMarker {
            kind: "thin".into(),
            z_min_mm: t.z_min_mm,
            z_max_mm: t.z_max_mm,
            xy_mm: t.sample_xy_mm,
            detail: format!(
                "thin wall {:.2} mm (nozzle {:.2})",
                t.min_thickness_mm, t.nozzle_diameter_mm
            ),
        });
    }
    for h in &r.thermal_hotspots {
        out.push(RiskMarker {
            kind: "thermal".into(),
            z_min_mm: h.z_mm,
            z_max_mm: h.z_mm,
            xy_mm: [f64::NAN, f64::NAN],
            detail: format!(
                "layer {} slowed to {:.0}% ({:.1}s -> {:.1}s), fan {:.0}%",
                h.layer_index,
                h.speed_scale * 100.0,
                h.raw_time_s,
                h.throttled_time_s,
                h.fan_percent
            ),
        });
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
