//! Static SVG exports: one layer, or the stacked layers in an isometric view.

use super::{PreviewKind, PreviewLayer, PreviewModel, PreviewPath, esc};
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// Write runs of equal width as polylines.
fn write_runs<F: Fn([f64; 3]) -> [f64; 2]>(
    out: &mut String,
    p: &PreviewPath,
    project: F,
    width_scale: f64,
    color: &str,
) {
    let n = p.widths.len();
    let mut i = 0;
    while i < n {
        let w = p.widths[i];
        let mut j = i + 1;
        while j < n && (p.widths[j] - w).abs() <= 0.005 * w.max(1e-6) {
            j += 1;
        }
        let mut pts = String::new();
        for q in &p.pts[i..=j] {
            let s = project(*q);
            let _ = write!(pts, "{:.3},{:.3} ", s[0], s[1]);
        }
        if !p.kind.extrudes() {
            let _ = write!(
                out,
                "<polyline points=\"{}\" stroke=\"{color}\" stroke-width=\"{:.3}\" stroke-dasharray=\"{:.3}\"/>",
                pts.trim_end(),
                0.05 * width_scale,
                0.4 * width_scale
            );
        } else {
            let _ = write!(
                out,
                "<polyline points=\"{}\" stroke=\"{color}\" stroke-width=\"{:.4}\"/>",
                pts.trim_end(),
                w * width_scale
            );
        }
        i = j;
    }
}

fn path_color(model: &PreviewModel, p: &PreviewPath) -> String {
    if model.tool_colors.len() > 1 && p.kind.tool_colored() {
        return model.tool_colors[p.tool % model.tool_colors.len()].clone();
    }
    p.kind.color().to_string()
}

fn legend(out: &mut String, kinds: &[PreviewKind], x: f64, y: f64, scale: f64) {
    for (i, k) in kinds.iter().enumerate() {
        let yy = y + i as f64 * 5.0 * scale;
        let _ = write!(
            out,
            "<rect x=\"{x:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"{}\"/><text x=\"{:.2}\" y=\"{:.2}\" font-size=\"{:.2}\">{}</text>",
            yy - 3.0 * scale,
            3.0 * scale,
            3.0 * scale,
            k.color(),
            x + 4.5 * scale,
            yy,
            3.2 * scale,
            esc(k.label())
        );
    }
}

/// Export one layer as a standalone SVG (millimetre units, +Y up, beads at true width).
pub fn export_layer_svg(model: &PreviewModel, layer: usize) -> Result<String> {
    let l = model.layers.get(layer).ok_or_else(|| {
        SlicerError::InvalidConfig(format!(
            "layer {layer} out of range (0..{})",
            model.layers.len()
        ))
    })?;
    let (lo, hi) = model.bounds();
    let margin = 3.0;
    let w = (hi[0] - lo[0]).max(1.0) + 2.0 * margin;
    let h = (hi[1] - lo[1]).max(1.0) + 2.0 * margin;
    let legend_w = 42.0;
    let s = (w.max(h) / 120.0).max(0.25);
    let mut out = String::with_capacity(64 * 1024);
    let kinds: Vec<PreviewKind> = PreviewKind::ALL
        .iter()
        .copied()
        .filter(|k| l.paths.iter().any(|p| p.kind == *k))
        .collect();
    let drawn = l.paths.len();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{:.3} {:.3} {:.3} {:.3}\" width=\"{:.0}mm\" height=\"{:.0}mm\" data-layer=\"{}\" data-z=\"{:.4}\" data-paths=\"{drawn}\">",
        lo[0] - margin,
        -(hi[1] + margin),
        w + legend_w * s,
        h,
        w + legend_w * s,
        h,
        l.index,
        l.z_mm
    );
    let _ = write!(
        out,
        "<title>{} layer {} z={:.3} mm</title><rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"#fbfbfc\"/>",
        esc(&model.name),
        l.index,
        l.z_mm,
        lo[0] - margin,
        -(hi[1] + margin),
        w + legend_w * s,
        h
    );
    let _ = write!(
        out,
        "<g fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-opacity=\"0.9\">"
    );
    for p in &l.paths {
        let _ = write!(
            out,
            "<g class=\"p {}\" data-tool=\"{}\">",
            p.kind.css(),
            p.tool
        );
        let color = path_color(model, p);
        write_runs(&mut out, p, |q| [q[0], -q[1]], 1.0, &color);
        out.push_str("</g>");
    }
    out.push_str("</g>");
    for r in &model.risks {
        if r.xy_mm[0].is_finite() && l.z_mm >= r.z_min_mm - 1e-6 && l.z_mm <= r.z_max_mm + 0.5 {
            let _ = write!(
                out,
                "<circle class=\"risk\" cx=\"{:.3}\" cy=\"{:.3}\" r=\"{:.3}\" fill=\"none\" stroke=\"#fa5252\" stroke-width=\"{:.3}\"><title>{}</title></circle>",
                r.xy_mm[0],
                -r.xy_mm[1],
                1.5 * s,
                0.3 * s,
                esc(&r.detail)
            );
        }
    }
    let _ = write!(out, "<g font-family=\"sans-serif\" fill=\"#212529\">");
    legend(
        &mut out,
        &kinds,
        hi[0] + margin + 2.0 * s,
        -(hi[1] + margin) + 6.0 * s,
        s,
    );
    out.push_str("</g></svg>\n");
    Ok(out)
}

/// Options for the isometric SVG.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct IsometricOptions {
    pub include_infill: bool,
    pub include_travel: bool,
    /// Vertical exaggeration of layer spacing.
    pub z_scale: f64,
    /// Upper bound on drawn polyline vertices; layers are strided to stay under it.
    pub max_vertices: usize,
}

impl Default for IsometricOptions {
    fn default() -> Self {
        Self {
            include_infill: false,
            include_travel: false,
            z_scale: 1.0,
            max_vertices: 400_000,
        }
    }
}

/// Export the stacked layers as an isometric SVG (painter's order, bottom to top).
pub fn export_isometric_svg(model: &PreviewModel, opts: &IsometricOptions) -> String {
    let (lo, hi) = model.bounds();
    let c30 = 30f64.to_radians().cos();
    let s30 = 0.5;
    let cx = 0.5 * (lo[0] + hi[0]);
    let cy = 0.5 * (lo[1] + hi[1]);
    let zs = opts.z_scale;
    let project = move |q: [f64; 3]| {
        let x = q[0] - cx;
        let y = q[1] - cy;
        [(x - y) * c30, (x + y) * s30 - q[2] * zs]
    };
    let keep = |p: &PreviewPath| match p.kind {
        PreviewKind::Infill => opts.include_infill,
        kind => kind.extrudes() || opts.include_travel,
    };
    let total: usize = model
        .layers
        .iter()
        .flat_map(|l| l.paths.iter())
        .filter(|p| keep(p))
        .map(|p| p.pts.len())
        .sum();
    let stride = total.div_ceil(opts.max_vertices.max(1)).max(1);
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for x in [lo[0], hi[0]] {
        for y in [lo[1], hi[1]] {
            for z in [lo[2], hi[2]] {
                let s = project([x, y, z]);
                min[0] = min[0].min(s[0]);
                min[1] = min[1].min(s[1]);
                max[0] = max[0].max(s[0]);
                max[1] = max[1].max(s[1]);
            }
        }
    }
    let m = 4.0;
    let mut out = String::with_capacity(256 * 1024);
    let drawn_layers: Vec<&PreviewLayer> = model
        .layers
        .iter()
        .enumerate()
        .filter(|(i, _)| i % stride == 0 || *i + 1 == model.layers.len())
        .map(|(_, l)| l)
        .collect();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{:.3} {:.3} {:.3} {:.3}\" data-layers=\"{}\" data-stride=\"{stride}\">",
        min[0] - m,
        min[1] - m,
        max[0] - min[0] + 2.0 * m,
        max[1] - min[1] + 2.0 * m,
        drawn_layers.len()
    );
    let _ = write!(
        out,
        "<title>{} isometric</title><rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"#fbfbfc\"/><g fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
        esc(&model.name),
        min[0] - m,
        min[1] - m,
        max[0] - min[0] + 2.0 * m,
        max[1] - min[1] + 2.0 * m
    );
    for l in drawn_layers {
        let _ = write!(out, "<g class=\"layer\" data-z=\"{:.4}\">", l.z_mm);
        for p in l.paths.iter().filter(|p| keep(p)) {
            let color = path_color(model, p);
            write_runs(&mut out, p, project, 1.0, &color);
        }
        out.push_str("</g>");
    }
    out.push_str("</g></svg>\n");
    out
}
