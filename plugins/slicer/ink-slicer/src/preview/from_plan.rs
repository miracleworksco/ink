//! [`PreviewModel::from_plan`]: preview paths straight from a Stage 1 plan.

use super::{
    PreviewKind, PreviewLayer, PreviewModel, PreviewOptions, PreviewPath, risk_markers, tessellate,
};
use crate::plan::{PathRole, PathSegment, PrintPlan, ToolPath};
use crate::risk::RiskReport;

fn seg_width(seg: &PathSegment) -> f64 {
    match *seg {
        PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => width_mm,
        PathSegment::Travel { .. } => 0.0,
    }
}

fn kind_of(path: &ToolPath, nominal: (f64, f64)) -> PreviewKind {
    let varies = |w: f64| {
        path.segments.iter().any(|s| {
            !matches!(s, PathSegment::Travel { .. }) && (seg_width(s) - w).abs() > 0.01 * w
        })
    };
    match path.role {
        PathRole::OuterWall if varies(nominal.0) => PreviewKind::VariableWall,
        PathRole::HoleOuterWall if varies(nominal.0) => PreviewKind::VariableWall,
        PathRole::InnerWall | PathRole::HoleInnerWall if varies(nominal.1) => {
            PreviewKind::VariableWall
        }
        PathRole::OuterWall => PreviewKind::OuterWall,
        PathRole::HoleOuterWall => PreviewKind::HoleWall,
        PathRole::InnerWall | PathRole::HoleInnerWall => PreviewKind::InnerWall,
        PathRole::ThinWall => PreviewKind::MedialBead,
        PathRole::BottomSkin | PathRole::Bridge => PreviewKind::BottomSkin,
        PathRole::TopSkin | PathRole::InternalSolid => PreviewKind::TopSkin,
        PathRole::Infill => PreviewKind::Infill,
        PathRole::Support => PreviewKind::Support,
        PathRole::SupportInterface => PreviewKind::SupportInterface,
        PathRole::Travel => PreviewKind::Travel,
    }
}

impl PreviewModel {
    /// Build from a Stage 1 plan (and optionally its risk report).
    pub fn from_plan(plan: &PrintPlan, report: Option<&RiskReport>, opts: &PreviewOptions) -> Self {
        let nominal = (
            plan.settings.outer_wall_width_mm,
            plan.settings.inner_wall_width_mm,
        );
        let mut layers = Vec::with_capacity(plan.layers.len());
        for layer in &plan.layers {
            let z = layer.z_gcode_mm;
            let mut paths = Vec::new();
            for path in &layer.paths {
                let Some(first) = path.segments.first() else {
                    continue;
                };
                let kind = kind_of(path, nominal);
                let perim: f64 = path.segments.iter().map(|seg| seg.length_mm()).sum();
                let scarf_len = opts
                    .scarf_length_mm
                    .filter(|_| {
                        layer.index > 0
                            && matches!(path.role, PathRole::OuterWall | PathRole::HoleOuterWall)
                    })
                    .map(|l| l.min(0.5 * perim));
                let mut cur = PreviewPath {
                    kind,
                    tool: 0,
                    pts: vec![[first.start()[0], first.start()[1], z]],
                    widths: Vec::new(),
                };
                let mut s = 0.0;
                let mut in_scarf = scarf_len.is_some_and(|l| l > 0.0);
                if in_scarf {
                    cur.kind = PreviewKind::ScarfSeam;
                }
                for seg in &path.segments {
                    let w = seg_width(seg);
                    let seg_len = seg.length_mm();
                    if in_scarf
                        && let Some(l) = scarf_len
                        && s + seg_len >= l
                    {
                        // Split the segment at `l - s` so the scarf highlight ends at the exact
                        // scarf length rather than overrunning to the segment's end.
                        let mut seg_pts = vec![[seg.start()[0], seg.start()[1], z]];
                        tessellate(seg, z, &mut seg_pts);
                        let mut acc = s;
                        let mut split_done = false;
                        for win in seg_pts.windows(2) {
                            let d = (win[1][0] - win[0][0]).hypot(win[1][1] - win[0][1]);
                            if !split_done && acc + d >= l && d > 1e-12 {
                                let u = ((l - acc) / d).clamp(0.0, 1.0);
                                let mid = [
                                    win[0][0] + u * (win[1][0] - win[0][0]),
                                    win[0][1] + u * (win[1][1] - win[0][1]),
                                    z,
                                ];
                                cur.pts.push(mid);
                                cur.widths.push(w);
                                let done = std::mem::replace(
                                    &mut cur,
                                    PreviewPath {
                                        kind,
                                        tool: 0,
                                        pts: vec![mid],
                                        widths: Vec::new(),
                                    },
                                );
                                paths.push(done);
                                in_scarf = false;
                                split_done = true;
                                if u < 1.0 - 1e-9 {
                                    cur.pts.push(win[1]);
                                    cur.widths.push(w);
                                }
                            } else {
                                cur.pts.push(win[1]);
                                cur.widths.push(w);
                            }
                            acc += d;
                        }
                        if !split_done {
                            let last = *cur.pts.last().unwrap_or(&[0.0, 0.0, z]);
                            let done = std::mem::replace(
                                &mut cur,
                                PreviewPath {
                                    kind,
                                    tool: 0,
                                    pts: vec![last],
                                    widths: Vec::new(),
                                },
                            );
                            paths.push(done);
                            in_scarf = false;
                        }
                    } else {
                        let before = cur.pts.len();
                        tessellate(seg, z, &mut cur.pts);
                        for _ in before..cur.pts.len() {
                            cur.widths.push(w);
                        }
                    }
                    s += seg_len;
                }
                if cur.pts.len() >= 2 {
                    paths.push(cur);
                }
            }
            layers.push(PreviewLayer {
                index: layer.index,
                z_mm: z,
                paths,
            });
        }
        let mut stats = vec![
            ("Part".to_string(), plan.part_name.clone()),
            ("Machine".to_string(), plan.machine.name.clone()),
            ("Material".to_string(), plan.material.name.clone()),
            ("Layers".to_string(), plan.layers.len().to_string()),
            (
                "Layer height".to_string(),
                format!("{:.3} mm", plan.settings.layer_height_mm),
            ),
            ("Walls".to_string(), plan.settings.wall_count.to_string()),
        ];
        let mut risks = Vec::new();
        if let Some(r) = report {
            let s = &r.summary;
            stats.push((
                "Time".into(),
                format!("{:.1} min", s.estimated_time_s / 60.0),
            ));
            stats.push(("Filament".into(), format!("{:.2} g", s.filament_mass_g)));
            stats.push((
                "Peak flow".into(),
                format!(
                    "{:.2} / {:.0} mm³/s",
                    s.max_volumetric_flow_mm3_s, plan.machine.max_volumetric_flow_mm3_s
                ),
            ));
            stats.push(("Arcs".into(), s.total_arc_count.to_string()));
            risks = risk_markers(r);
        }
        Self {
            name: plan.part_name.clone(),
            bed_mm: plan.machine.bed_size_mm,
            layers,
            risks,
            stats,
            tool_colors: vec!["#e8590c".into()],
        }
    }
}
