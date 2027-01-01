//! Self-contained HTML/SVG report of what clashes, what blocks a path and which walls are thin.
//!
//! Everything is inline (no CDN, no fonts, no external scripts): one `.html` file or one
//! `.svg` file an engineer or agent can open anywhere.

mod html;
mod overlay;
mod sim_overlay;

pub use html::render_html_report;
pub use overlay::render_svg_overlay;
pub use sim_overlay::render_sim_overlay_json;

use crate::types::ClearanceKind;
use ink_core::V3;
use ink_core::interval::{I, div_o, mul_dir};

/// Escape text for HTML/SVG element content and attribute values.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn num(v: f64, prec: usize) -> String {
    if v.is_finite() { format!("{v:.prec$}") } else { "—".into() }
}

fn mm(v: f64) -> String {
    if v.is_finite() { format!("{v:+.4} mm") } else { "—".into() }
}

/// The division back to mm must also round outward. At large magnitudes one
/// floating-point step can be wider than the last printed decimal place.
fn display_interval(lo: f64, hi: f64, scale: f64) -> I {
    let ticks = I::new(mul_dir(lo, scale, false).floor(), mul_dir(hi, scale, true).ceil());
    div_o(ticks, I::point(scale))
}

/// Round the printed certificate outward so it still contains the solver's interval.
pub fn clearance_interval_mm(lo: f64, hi: f64) -> String {
    let bounds = display_interval(lo, hi, 1_000_000.0);
    format!("[{:.6}, {:.6}] mm", bounds.lo, bounds.hi)
}

#[test]
fn printed_certificates_contain_the_gap_even_when_floats_are_coarser_than_the_display() {
    // At 2^33 mm the next representable gap is 1.907... millionths larger.
    let gap = 8_589_934_592.0_f64.next_up();
    assert_eq!(clearance_interval_mm(gap, gap), "[8589934592.000000, 8589934592.000004] mm");
    assert_eq!(clearance_interval_mm(-gap, -gap), "[-8589934592.000004, -8589934592.000000] mm");
    assert_eq!(clearance_interval_mm(0.0, f64::INFINITY), "[0.000000, inf] mm");
    let large = 2_199_023_255_552.0_f64.next_up();
    assert_eq!(clearance_mm(ClearanceKind::LowerBound, large, None), "≥ +2199023255552.0000 mm");
}

/// Describe a signed clearance without presenting a search cutoff as a measurement.
pub fn clearance_mm(kind: ClearanceKind, value: f64, witness: Option<f64>) -> String {
    match kind {
        ClearanceKind::LowerBound => {
            // Rounding to nearest could claim more than was proved.
            let lower = display_interval(value, value, 10_000.0).lo;
            let mut text = format!("≥ {}", mm(lower));
            if let Some(upper) = witness.filter(|v| v.is_finite()) {
                text += &format!(" (witness {})", mm(upper));
            }
            text
        }
        ClearanceKind::Witness => format!("witness {}", mm(value)),
        ClearanceKind::Measured => format!("≈ {}", mm(value)),
        ClearanceKind::Contact => "contact".into(),
        ClearanceKind::Unresolved => "unresolved".into(),
    }
}

fn opt_mm(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), mm)
}

fn v3(p: Option<V3>) -> String {
    match p {
        Some(p) if p.iter().all(|c| c.is_finite()) => format!("({:.3}, {:.3}, {:.3})", p[0], p[1], p[2]),
        _ => "—".into(),
    }
}

pub(crate) fn mid(a: V3, b: V3) -> V3 {
    [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])]
}

/// A 1-2-5 × 10^k step close to `raw`.
fn nice_step(raw: f64) -> f64 {
    if !(raw.is_finite() && raw > 0.0) {
        return 1.0;
    }
    let mag = 10f64.powf(raw.log10().floor());
    let f = raw / mag;
    let n = if f < 1.5 {
        1.0
    } else if f < 3.5 {
        2.0
    } else if f < 7.5 {
        5.0
    } else {
        10.0
    };
    n * mag
}

fn tick_label(v: f64, step: f64) -> String {
    let decimals = if step >= 1.0 { 0 } else { (-step.log10().floor()) as usize };
    let s = format!("{v:.decimals$}");
    if s == "-0" { "0".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::VerifyReport;
    use crate::rigid::RigidTransform;
    use crate::scene::{AssemblyScene, SceneBuilder};
    use crate::types::CheckVerdict;
    use serde_json::{Value, json};

    fn clash_scene() -> AssemblyScene {
        let mut b = SceneBuilder::new("<fixture> & \"quotes\"");
        let (n, aabb) = b.box_centered([5.0, 5.0, 5.0]);
        let sid = b.add_shape("cube", n, aabb);
        b.add_part("a<script>", sid, RigidTransform::IDENTITY);
        b.add_part("b", sid, RigidTransform::from_translation([9.0, 0.0, 0.0]));
        b.add_part("c", sid, RigidTransform::from_translation([0.0, 10.3, 0.0]));
        b.build()
    }

    /// What `ink interfere --min-clearance 1` answers of it, one pair left open.
    fn clash_report(scene: &AssemblyScene) -> VerifyReport {
        let answer = json!({
            "verdict": "failed", "accuracy": 0.001, "overlap_passed": 0.002, "overlapping_pairs": 1, "undecided_pairs": 1,
            "pairs": [
                {"pair": ["a<script>", "b"], "status": "fails", "depth": 0.5, "depth_at": [4.5, 0.0, 0.0], "witness": [4.1, 1.0, 1.0], "t": 0.25},
                {"pair": ["a<script>", "c"], "status": "holds", "clearance": {"status": "fails", "gap": 0.3, "required": 1.0,
                    "witness_pair": {"in_first": [0.0, 5.0, 0.0], "in_second": [0.0, 5.3, 0.0]}}},
                {"pair": ["b", "c"], "status": "unknown", "hint": "ask for longer"}
            ],
        });
        VerifyReport {
            passed: false,
            verdict: CheckVerdict::Failed,
            assembly: scene.source.clone(),
            interfere: Some(answer),
            sequence_result: None,
            wall_results: Vec::new(),
            problems: vec!["[interfere] <b>bad</b>".into()],
            total_wall_ms: 1.0,
        }
    }

    #[test]
    fn escape_handles_markup() {
        assert_eq!(escape_html(r#"<a href="x">&'</a>"#), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;");
    }

    #[test]
    fn nice_steps() {
        assert_eq!(nice_step(0.13), 0.1);
        assert_eq!(nice_step(2.6), 2.0);
        assert_eq!(nice_step(4.0), 5.0);
        assert_eq!(nice_step(80.0), 100.0);
    }

    #[test]
    fn overlay_marks_clash_and_escapes_names() {
        let scene = clash_scene();
        let svg = render_svg_overlay(&scene, clash_report(&scene).interfere.as_ref(), &[]);
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.ends_with("</svg>"));
        assert!(svg.contains(r#"<g class="clash"><g>"#), "clash marker missing");
        assert!(svg.contains("a&lt;script&gt;"));
        assert!(!svg.contains("a<script>"));
        assert!(svg.contains("TOP · XY") && svg.contains("FRONT · XZ") && svg.contains("SIDE · YZ"));
    }

    #[test]
    fn sim_overlay_shows_what_fails_and_what_is_not_known() {
        let scene = clash_scene();
        let parsed: Value = serde_json::from_str(&render_sim_overlay_json(&scene, &clash_report(&scene))).expect("valid JSON");
        assert_eq!(parsed["id"], "verify:report");
        let seen: Vec<_> = parsed["witnesses"].as_array().unwrap().iter().map(|w| (w["severity"].as_str().unwrap(), &w["camera_focus"]["target_mm"])).collect();
        assert_eq!(seen[0], ("error", &json!([4.5, 0.0, 0.0])));
        assert_eq!(seen[1].0, "error");
        assert!(seen[2].0 == "warning" && seen[2].1.is_array() && seen.len() == 3, "{parsed}");
    }

    #[test]
    fn html_report_is_self_contained_and_says_the_verdict_it_was_given() {
        let scene = clash_scene();
        let mut report = clash_report(&scene);
        let html = render_html_report(&scene, &report);
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains(r#"<span class="pill big fail">FAILED</span>"#));
        assert!(html.contains("0.5000 mm deep") && html.contains("0.3000 mm apart") && html.contains("ask for longer"));
        assert!(html.contains("&lt;b&gt;bad&lt;/b&gt;"));
        assert!(!html.contains("<b>bad</b>"));
        assert!(!html.contains("a<script>"));
        for needle in ["src=\"http", "href=\"http", "@import"] {
            assert!(!html.contains(needle), "external reference {needle}");
        }
        report.verdict = CheckVerdict::Incomplete;
        report.interfere.as_mut().unwrap()["verdict"] = json!("incomplete");
        let html = render_html_report(&scene, &report);
        assert!(html.contains(r#"<span class="pill big warn">INCOMPLETE</span>"#) && !html.contains(">PASSED<"), "nothing short of a pass reads as one");
    }
}
