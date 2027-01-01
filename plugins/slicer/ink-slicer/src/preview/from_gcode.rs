//! [`PreviewModel::from_gcode`]: preview paths parsed back from emitted G-code.

use super::{PreviewKind, PreviewLayer, PreviewModel, PreviewPath, risk_markers, tessellate};
use crate::error::{Result, SlicerError};
use crate::plan::{PathRole, PathSegment};
use crate::risk::RiskReport;

impl PreviewModel {
    /// Parse emitted G-code (any output of this crate) into a preview, including scarf Z ramps,
    /// tool changes and bead widths recovered from E.
    pub fn from_gcode(
        name: &str,
        gcode: &str,
        bed_mm: [f64; 3],
        filament_diameter_mm: f64,
        report: Option<&RiskReport>,
    ) -> Result<Self> {
        if !filament_diameter_mm.is_finite() || filament_diameter_mm <= 0.0 {
            return Err(SlicerError::InvalidConfig(
                "filament diameter must be positive".into(),
            ));
        }
        let fil = std::f64::consts::PI * 0.25 * filament_diameter_mm * filament_diameter_mm;
        let mut layers: Vec<PreviewLayer> = Vec::new();
        let (mut x, mut y, mut z) = (0.0f64, 0.0f64, 0.0f64);
        let mut lh = 0.2f64;
        let mut tool = 0usize;
        let mut max_tool = 0usize;
        let mut role = PreviewKind::Travel;
        let mut scarf = false;
        let mut tower = false;
        let mut cur: Option<PreviewPath> = None;
        let flush = |cur: &mut Option<PreviewPath>, layers: &mut Vec<PreviewLayer>| {
            if let Some(p) = cur.take()
                && p.pts.len() >= 2
                && let Some(l) = layers.last_mut()
            {
                l.paths.push(p);
            }
        };
        for raw in gcode.lines() {
            let line = raw.trim();
            if let Some(c) = line.strip_prefix(';') {
                let c = c.trim();
                if let Some(rest) = c.strip_prefix("LAYER:") {
                    flush(&mut cur, &mut layers);
                    let mut it = rest.split_whitespace();
                    let index = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(layers.len());
                    let mut lz = z;
                    for t in it {
                        if let Some(v) = t.strip_prefix("Z:") {
                            lz = v.parse().unwrap_or(lz);
                        } else if let Some(v) = t.strip_prefix("H:") {
                            lh = v.parse().unwrap_or(lh);
                        }
                    }
                    layers.push(PreviewLayer {
                        index,
                        z_mm: lz,
                        paths: Vec::new(),
                    });
                    tower = false;
                } else if let Some(r) = c.strip_prefix("ROLE:") {
                    flush(&mut cur, &mut layers);
                    let tok = r.split_whitespace().next().unwrap_or("");
                    tower = tok == "PrimeTowerWall" || tok == "PrimeTowerSupport";
                    role = match PathRole::from_label(tok) {
                        Some(PathRole::OuterWall) => PreviewKind::OuterWall,
                        Some(PathRole::HoleOuterWall) => PreviewKind::HoleWall,
                        Some(PathRole::InnerWall | PathRole::HoleInnerWall) => {
                            PreviewKind::InnerWall
                        }
                        Some(PathRole::ThinWall) => PreviewKind::MedialBead,
                        Some(PathRole::BottomSkin | PathRole::Bridge) => PreviewKind::BottomSkin,
                        Some(PathRole::TopSkin | PathRole::InternalSolid) => PreviewKind::TopSkin,
                        Some(PathRole::Infill) => PreviewKind::Infill,
                        Some(PathRole::Support) => PreviewKind::Support,
                        Some(PathRole::SupportInterface) => PreviewKind::SupportInterface,
                        Some(PathRole::Travel) => PreviewKind::Travel,
                        None if tower => PreviewKind::PrimeTower,
                        None if matches!(tok, "Reinforcement" | "Custom") => PreviewKind::Infill,
                        None if matches!(tok, "NonPlanarSkin" | "NonPlanarLeveling") => {
                            PreviewKind::TopSkin
                        }
                        None => role,
                    };
                } else if c.starts_with("SCARF_UP") {
                    flush(&mut cur, &mut layers);
                    scarf = true;
                } else if c.starts_with("SCARF_BODY") || c.starts_with("SCARF_END") {
                    flush(&mut cur, &mut layers);
                    scarf = false;
                } else if c.starts_with("SCARF_DOWN") {
                    flush(&mut cur, &mut layers);
                    scarf = true;
                } else if c.starts_with("PURGE_START") {
                    flush(&mut cur, &mut layers);
                    tower = true;
                } else if c.starts_with("PURGE_END") {
                    flush(&mut cur, &mut layers);
                }
                continue;
            }
            let code = line.split(';').next().unwrap_or("").trim();
            let mut parts = code.split_whitespace();
            let Some(cmd) = parts.next() else {
                continue;
            };
            if let Some(t) = cmd.strip_prefix('T')
                && let Ok(slot) = t.parse::<usize>()
            {
                flush(&mut cur, &mut layers);
                tool = slot;
                max_tool = max_tool.max(slot);
                continue;
            }
            if !matches!(cmd, "G0" | "G1" | "G2" | "G3") {
                continue;
            }
            let (mut nx, mut ny, mut nz) = (x, y, z);
            let (mut i_off, mut j_off, mut de) = (0.0, 0.0, 0.0);
            let mut has_xy = false;
            for tok in parts {
                let Some(p) = tok.chars().next() else {
                    continue;
                };
                let Ok(val) = tok[1..].parse::<f64>() else {
                    continue;
                };
                match p {
                    'X' => {
                        nx = val;
                        has_xy = true;
                    }
                    'Y' => {
                        ny = val;
                        has_xy = true;
                    }
                    'Z' => nz = val,
                    'I' => i_off = val,
                    'J' => j_off = val,
                    'E' => de = val,
                    _ => {}
                }
            }
            if has_xy && !layers.is_empty() {
                let extruding = cmd != "G0" && de > 0.0;
                let kind = if !extruding {
                    PreviewKind::Travel
                } else if tower {
                    PreviewKind::PrimeTower
                } else if scarf {
                    PreviewKind::ScarfSeam
                } else {
                    role
                };
                let mut pts = Vec::new();
                let len = if matches!(cmd, "G2" | "G3") {
                    let c = [x + i_off, y + j_off];
                    let r = i_off.hypot(j_off);
                    let seg = PathSegment::Arc {
                        start: [x, y],
                        end: [nx, ny],
                        center: c,
                        radius_mm: r,
                        ccw: cmd == "G3",
                        width_mm: 0.0,
                        feed_mm_s: 0.0,
                    };
                    tessellate(&seg, nz, &mut pts);
                    seg.length_mm()
                } else {
                    pts.push([nx, ny, nz]);
                    (nx - x).hypot(ny - y)
                };
                // Invert the stadium bead area A = (w - h) h + pi h^2 / 4 for the width.
                let width = if extruding && len > 1e-9 {
                    let area = de * fil / len;
                    (area / lh + lh * (1.0 - std::f64::consts::FRAC_PI_4)).max(0.0)
                } else {
                    0.0
                };
                let same = cur.as_ref().is_some_and(|p| {
                    p.kind == kind
                        && p.tool == tool
                        && p.pts
                            .last()
                            .is_some_and(|q| (q[0] - x).abs() < 1e-6 && (q[1] - y).abs() < 1e-6)
                });
                if !same {
                    flush(&mut cur, &mut layers);
                    cur = Some(PreviewPath {
                        kind,
                        tool,
                        pts: vec![[x, y, z]],
                        widths: Vec::new(),
                    });
                }
                if let Some(p) = cur.as_mut() {
                    for q in pts {
                        p.pts.push(q);
                        p.widths.push(width);
                    }
                }
            }
            x = nx;
            y = ny;
            z = nz;
        }
        flush(&mut cur, &mut layers);
        if layers.is_empty() {
            return Err(SlicerError::VerificationFailed(
                "G-code has no '; LAYER:' markers to preview".into(),
            ));
        }
        let palette = [
            "#e8590c", "#1c7ed6", "#2f9e44", "#f5a524", "#7048e8", "#d6336c", "#12b886", "#495057",
        ];
        let tool_colors = (0..=max_tool)
            .map(|t| palette[t % palette.len()].to_string())
            .collect();
        let mut stats = vec![
            ("Part".to_string(), name.to_string()),
            ("Layers".to_string(), layers.len().to_string()),
            ("Tools".to_string(), (max_tool + 1).to_string()),
        ];
        let risks = report.map(risk_markers).unwrap_or_default();
        if let Some(r) = report {
            stats.push((
                "Time".into(),
                format!("{:.1} min", r.summary.estimated_time_s / 60.0),
            ));
        }
        Ok(Self {
            name: name.to_string(),
            bed_mm,
            layers,
            risks,
            stats,
            tool_colors,
        })
    }
}
