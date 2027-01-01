//! [`export_interactive_html`]: the self-contained Canvas 2D viewer page.
//!
//! The page is the fixed markup, stylesheet and script under `assets/`, with the escaped model
//! name in the two title slots and the compact JSON model in the data slot.

use super::{PreviewKind, PreviewModel, esc};
use std::fmt::Write;

/// Page head up to the `<title>` slot.
const HEAD: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>"#;
/// From the `<title>` slot to the `<h1>` slot, inlining the stylesheet.
const STYLE: &str = concat!(
    " toolpaths</title>\n<style>\n",
    include_str!("assets/viewer.css"),
    "</style></head><body>\n<header><h1>"
);
/// From the `<h1>` slot to the JSON data slot.
const BODY: &str = concat!(
    "</h1>\n",
    include_str!("assets/viewer_body.html"),
    r#"<script id="data" type="application/json">"#
);
/// After the JSON data slot, inlining the viewer script.
const SCRIPT: &str = concat!(
    "</script>\n<script>\n",
    include_str!("assets/viewer.js"),
    "</script></body></html>\n"
);

/// Export a single self-contained interactive HTML viewer (no CDN, no external files).
pub fn export_interactive_html(model: &PreviewModel) -> String {
    let (lo, hi) = model.bounds();
    // Compact data: coordinates as integer hundredths of a mm relative to `lo`.
    let q = |v: f64, o: f64| ((v - o) * 100.0).round() as i64;
    let mut data = String::with_capacity(1 << 20);
    data.push_str("{\"layers\":[");
    for (li, l) in model.layers.iter().enumerate() {
        if li > 0 {
            data.push(',');
        }
        let _ = write!(data, "{{\"i\":{},\"z\":{:.4},\"p\":[", l.index, l.z_mm);
        for (pi, p) in l.paths.iter().enumerate() {
            if pi > 0 {
                data.push(',');
            }
            let flat_z = p.pts.iter().all(|pt| (pt[2] - l.z_mm).abs() < 1e-6);
            let _ = write!(data, "[{},{},[", p.kind as usize, p.tool);
            for (k, pt) in p.pts.iter().enumerate() {
                if k > 0 {
                    data.push(',');
                }
                let _ = write!(data, "{},{}", q(pt[0], lo[0]), q(pt[1], lo[1]));
            }
            data.push_str("],[");
            for (k, w) in p.widths.iter().enumerate() {
                if k > 0 {
                    data.push(',');
                }
                let _ = write!(data, "{}", (w * 1000.0).round() as i64);
            }
            data.push(']');
            if !flat_z {
                data.push_str(",[");
                for (k, pt) in p.pts.iter().enumerate() {
                    if k > 0 {
                        data.push(',');
                    }
                    let _ = write!(data, "{}", q(pt[2], 0.0));
                }
                data.push(']');
            }
            data.push(']');
        }
        data.push_str("]}");
    }
    data.push_str("],\"kinds\":[");
    for (i, k) in PreviewKind::ALL.iter().enumerate() {
        if i > 0 {
            data.push(',');
        }
        let _ = write!(
            data,
            "[\"{}\",\"{}\",{},{}]",
            k.label(),
            k.color(),
            k.extrudes(),
            k.tool_colored()
        );
    }
    let _ = write!(
        data,
        "],\"lo\":[{:.4},{:.4},{:.4}],\"hi\":[{:.4},{:.4},{:.4}],\"tools\":{},\"risks\":[",
        lo[0],
        lo[1],
        lo[2],
        hi[0],
        hi[1],
        hi[2],
        serde_json::to_string(&model.tool_colors).unwrap_or_else(|_| "[]".into())
    );
    for (i, r) in model.risks.iter().enumerate() {
        if i > 0 {
            data.push(',');
        }
        let _ = write!(
            data,
            "{{\"k\":{},\"z0\":{:.4},\"z1\":{:.4},\"x\":{},\"y\":{},\"d\":{}}}",
            serde_json::to_string(&r.kind).unwrap_or_default(),
            r.z_min_mm,
            r.z_max_mm,
            if r.xy_mm[0].is_finite() {
                format!("{:.3}", r.xy_mm[0])
            } else {
                "null".into()
            },
            if r.xy_mm[1].is_finite() {
                format!("{:.3}", r.xy_mm[1])
            } else {
                "null".into()
            },
            serde_json::to_string(&r.detail).unwrap_or_default()
        );
    }
    data.push_str("],\"stats\":");
    data.push_str(&serde_json::to_string(&model.stats).unwrap_or_else(|_| "[]".into()));
    data.push('}');
    let data = data.replace("</", "<\\/");

    let title = esc(&model.name);
    let page: [&str; 7] = [HEAD, &title, STYLE, &title, BODY, &data, SCRIPT];
    let mut html = String::with_capacity(data.len() + 16 * 1024);
    for piece in page {
        html.push_str(piece);
    }
    html
}
