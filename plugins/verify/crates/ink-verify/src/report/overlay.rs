//! The 3-view orthographic SVG overlay: clash, too-close and thin-wall marks.

use super::{escape_html, mid, nice_step, tick_label};
use crate::interfere::{self, Finding};
use crate::scene::AssemblyScene;
use crate::types::{Aabb, WallThicknessResult};
use ink_core::V3;
use serde_json::Value;
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkKind {
    Clash,
    Near,
    Wall,
}

impl MarkKind {
    fn class(self) -> &'static str {
        match self {
            Self::Clash => "clash",
            Self::Near => "near",
            Self::Wall => "wall",
        }
    }
}

struct Mark {
    kind: MarkKind,
    a: V3,
    b: V3,
    label: String,
}

/// Up to this many thin-wall spots are drawn per part.
const WALL_SPOTS_SHOWN: usize = 12;

fn collect_marks(scene: &AssemblyScene, found: &[Finding], wall_res: &[WallThicknessResult]) -> Vec<Mark> {
    let mut marks = Vec::new();
    for f in found {
        let kind = if matches!(f.kind, "overlap" | "keep-out") { MarkKind::Clash } else { MarkKind::Near };
        if let Some([a, b]) = f.place(scene) {
            marks.push(Mark { kind, a, b, label: format!("{}  {} · {}", f.subject(), f.kind, f.measure) });
        }
    }
    for w in wall_res {
        let mut spots: Vec<_> = w.thin_spots.iter().collect();
        spots.sort_by(|a, b| a.thickness_mm.total_cmp(&b.thickness_mm));
        for s in spots.into_iter().take(WALL_SPOTS_SHOWN) {
            marks.push(Mark { kind: MarkKind::Wall, a: s.point_a, b: s.point_b, label: format!("{} wall {:.4} mm", w.part, s.thickness_mm) });
        }
        if w.thin_spots.is_empty()
            && w.passed == Some(false)
            && let (Some(a), Some(b)) = (w.worst_point_a, w.worst_point_b)
        {
            marks.push(Mark { kind: MarkKind::Wall, a, b, label: format!("{} wall {:.4} mm", w.part, w.thinnest_measured_mm) });
        }
    }
    marks.retain(|m| m.a.iter().chain(&m.b).all(|c| c.is_finite()));
    marks
}

const VIEW: f64 = 300.0; // drawing area side (px)
const MARGIN: f64 = 44.0; // around each drawing area (ticks + labels)
const CELL: f64 = VIEW + 2.0 * MARGIN;

struct Projector {
    h: usize,
    v: usize,
    x0: f64,
    y0: f64,
    lo: V3,
    off: [f64; 2],
    s: f64,
}

impl Projector {
    fn new(h: usize, v: usize, cell: (f64, f64), bounds: &Aabb, s: f64) -> Self {
        let e = bounds.extents();
        Self { h, v, x0: cell.0 * CELL + MARGIN, y0: cell.1 * CELL + MARGIN, lo: bounds.lo, off: [(VIEW - e[h] * s) * 0.5, (VIEW - e[v] * s) * 0.5], s }
    }
    fn x(&self, p: V3) -> f64 {
        self.x0 + self.off[0] + (p[self.h] - self.lo[self.h]) * self.s
    }
    fn y(&self, p: V3) -> f64 {
        self.y0 + VIEW - self.off[1] - (p[self.v] - self.lo[self.v]) * self.s
    }
}

/// Render a crisp 3-view (XY top, XZ front, YZ side) orthographic blueprint of the scene's part
/// envelopes with clash, too-close and thin-wall witness markers. Standalone SVG document.
pub fn render_svg_overlay(scene: &AssemblyScene, answer: Option<&Value>, wall_res: &[WallThicknessResult]) -> String {
    let found = answer.map(interfere::findings).unwrap_or_default();
    let marks = collect_marks(scene, &found, wall_res);
    let clashing: std::collections::HashSet<&str> = found.iter().filter(|f| matches!(f.kind, "overlap" | "keep-out")).flat_map(|f| f.parts.iter().map(String::as_str)).collect();

    let mut bounds = Aabb::empty();
    for p in scene.parts.iter().filter(|p| p.world_aabb.is_valid()) {
        bounds = bounds.union(&p.world_aabb);
    }
    for m in &marks {
        bounds = bounds.union(&Aabb::new(m.a, m.a)).union(&Aabb::new(m.b, m.b));
    }
    if !bounds.is_valid() {
        bounds = Aabb::new([-1.0; 3], [1.0; 3]);
    }
    let max_ext = bounds.extents().into_iter().fold(0.0_f64, f64::max).max(1e-3);
    bounds = bounds.expand(0.04 * max_ext);
    let max_ext = max_ext * 1.08;
    let s = VIEW / max_ext;
    let step = nice_step(max_ext / 6.0);

    let mut o = String::with_capacity(64 * 1024);
    let size = 2.0 * CELL;
    let _ = write!(
        o,
        r##"<svg xmlns="http://www.w3.org/2000/svg" class="iv-overlay" viewBox="0 0 {size} {size}" width="{size}" height="{size}" font-family="ui-monospace,SFMono-Regular,Menlo,Consolas,monospace" role="img" aria-label="Three-view orthographic verification drawing">"##
    );
    o.push_str(
        r##"<defs><marker id="iv-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="#ff4d6d"/></marker></defs>
<style>
.iv-overlay .bg{fill:#0a1a2e}.iv-overlay .sheet{fill:#0d2240;stroke:#2a5480;stroke-width:1}
.iv-overlay .grid{stroke:#173a63;stroke-width:.6}.iv-overlay .axis{stroke:#2f6aa3;stroke-width:1}
.iv-overlay .tick{fill:#6f9cc9;font-size:9px}.iv-overlay .title{fill:#cfe5ff;font-size:12px;font-weight:600;letter-spacing:.08em}
.iv-overlay .sub{fill:#7fa6cf;font-size:10px}
.iv-overlay .part{fill:rgba(111,183,255,.07);stroke:#6fb7ff;stroke-width:.8}
.iv-overlay .part:hover{fill:rgba(111,183,255,.25);stroke:#d6ecff}
.iv-overlay .part.hit{fill:rgba(255,77,109,.16);stroke:#ff4d6d;stroke-width:1.2}
.iv-overlay .clash line{stroke:#ff4d6d;stroke-width:2}.iv-overlay .clash circle{fill:none;stroke:#ff4d6d;stroke-width:1.6}
.iv-overlay .near line{stroke:#ffb020;stroke-width:1.4;stroke-dasharray:4 3}.iv-overlay .near circle{fill:#ffb020}
.iv-overlay .wall line{stroke:#22d3ee;stroke-width:1.6}.iv-overlay .wall circle{fill:none;stroke:#22d3ee;stroke-width:1.4}
.iv-overlay .badge{font-size:9px;font-weight:700}.iv-overlay .clash .badge{fill:#ff8fa3}.iv-overlay .near .badge{fill:#ffcf70}.iv-overlay .wall .badge{fill:#7ee8f8}
.iv-overlay .legend{fill:#a9c9ea;font-size:10px}
</style>
"##,
    );
    let _ = write!(o, r#"<rect class="bg" width="{size}" height="{size}"/>"#);

    let views = [("TOP", "XY", 0usize, 1usize, (0.0, 0.0)), ("FRONT", "XZ", 0, 2, (0.0, 1.0)), ("SIDE", "YZ", 1, 2, (1.0, 1.0))];
    const AXES: [&str; 3] = ["X", "Y", "Z"];
    for (name, plane, h, v, cell) in views {
        let pj = Projector::new(h, v, cell, &bounds, s);
        let (x0, y0) = (pj.x0, pj.y0);
        let _ = write!(o, r#"<g class="view"><rect class="sheet" x="{x0}" y="{y0}" width="{VIEW}" height="{VIEW}"/>"#);
        // Grid + ticks along each axis of this view.
        for (axis, horizontal) in [(h, true), (v, false)] {
            let first = (bounds.lo[axis] / step).ceil() as i64;
            let last = (bounds.hi[axis] / step).floor() as i64;
            for k in first..=last.min(first + 64) {
                let val = k as f64 * step;
                let mut p = bounds.lo;
                p[axis] = val;
                if horizontal {
                    let x = pj.x(p);
                    if !(x0..=x0 + VIEW).contains(&x) {
                        continue;
                    }
                    let cls = if k == 0 { "axis" } else { "grid" };
                    let _ = write!(
                        o,
                        r#"<line class="{cls}" x1="{x:.2}" y1="{y0}" x2="{x:.2}" y2="{}"/><text class="tick" x="{x:.2}" y="{}" text-anchor="middle">{}</text>"#,
                        y0 + VIEW,
                        y0 + VIEW + 13.0,
                        tick_label(val, step)
                    );
                } else {
                    let y = pj.y(p);
                    if !(y0..=y0 + VIEW).contains(&y) {
                        continue;
                    }
                    let cls = if k == 0 { "axis" } else { "grid" };
                    let _ = write!(
                        o,
                        r#"<line class="{cls}" x1="{x0}" y1="{y:.2}" x2="{}" y2="{y:.2}"/><text class="tick" x="{}" y="{:.2}" text-anchor="end">{}</text>"#,
                        x0 + VIEW,
                        x0 - 5.0,
                        y + 3.0,
                        tick_label(val, step)
                    );
                }
            }
        }
        let _ = write!(
            o,
            r#"<text class="title" x="{x0}" y="{}">{name} · {plane}</text><text class="sub" x="{}" y="{}" text-anchor="end">{} → · {} ↑</text>"#,
            y0 - 12.0,
            x0 + VIEW,
            y0 - 12.0,
            AXES[h],
            AXES[v]
        );
        // Part envelopes.
        o.push_str(r#"<g class="parts">"#);
        for p in scene.parts.iter().filter(|p| p.world_aabb.is_valid()) {
            let (a, b) = (pj.x(p.world_aabb.lo), pj.x(p.world_aabb.hi));
            let (c, d) = (pj.y(p.world_aabb.hi), pj.y(p.world_aabb.lo));
            let hit = if clashing.contains(p.name.as_str()) { " hit" } else { "" };
            let _ = write!(
                o,
                r#"<rect class="part{hit}" x="{a:.2}" y="{c:.2}" width="{:.2}" height="{:.2}"><title>{}</title></rect>"#,
                (b - a).max(0.5),
                (d - c).max(0.5),
                escape_html(&p.name)
            );
        }
        o.push_str("</g>");
        // Findings, drawn so clashes end up on top.
        for kind in [MarkKind::Wall, MarkKind::Near, MarkKind::Clash] {
            let _ = write!(o, r#"<g class="{}">"#, kind.class());
            for (i, m) in marks.iter().enumerate().filter(|(_, m)| m.kind == kind) {
                let (ax, ay, bx, by) = (pj.x(m.a), pj.y(m.a), pj.x(m.b), pj.y(m.b));
                let c = mid(m.a, m.b);
                let (cx, cy) = (pj.x(c), pj.y(c));
                let title = escape_html(&m.label);
                let _ = write!(o, "<g><title>#{} {title}</title>", i + 1);
                match kind {
                    MarkKind::Clash => {
                        let _ = write!(
                            o,
                            r#"<line x1="{ax:.2}" y1="{ay:.2}" x2="{bx:.2}" y2="{by:.2}" marker-end="url(#iv-arrow)"/><circle cx="{cx:.2}" cy="{cy:.2}" r="7"/><line x1="{:.2}" y1="{cy:.2}" x2="{:.2}" y2="{cy:.2}"/><line x1="{cx:.2}" y1="{:.2}" x2="{cx:.2}" y2="{:.2}"/>"#,
                            cx - 10.0,
                            cx + 10.0,
                            cy - 10.0,
                            cy + 10.0
                        );
                    }
                    MarkKind::Near => {
                        let _ = write!(
                            o,
                            r#"<line x1="{ax:.2}" y1="{ay:.2}" x2="{bx:.2}" y2="{by:.2}"/><circle cx="{ax:.2}" cy="{ay:.2}" r="2.2"/><circle cx="{bx:.2}" cy="{by:.2}" r="2.2"/>"#
                        );
                    }
                    MarkKind::Wall => {
                        let _ = write!(o, r#"<line x1="{ax:.2}" y1="{ay:.2}" x2="{bx:.2}" y2="{by:.2}"/><circle cx="{cx:.2}" cy="{cy:.2}" r="5.5"/>"#);
                    }
                }
                let _ = write!(o, r#"<text class="badge" x="{:.2}" y="{:.2}">{}</text></g>"#, cx + 8.0, cy - 7.0, i + 1);
            }
            o.push_str("</g>");
        }
        o.push_str("</g>");
    }

    // Legend sheet (top-right cell).
    let (lx, ly) = (CELL + MARGIN, MARGIN);
    let _ = write!(o, r#"<g class="legend-sheet"><rect class="sheet" x="{lx}" y="{ly}" width="{VIEW}" height="{VIEW}"/>"#);
    let mut name = scene.source.rsplit(['/', '\\']).next().unwrap_or(&scene.source).to_string();
    if name.chars().count() > 34 {
        name = format!("{}…", name.chars().take(33).collect::<String>());
    }
    let _ = write!(
        o,
        r#"<text class="title" x="{}" y="{}">INK-VERIFY · 3-VIEW</text><text class="sub" x="{}" y="{}">{} · {} parts</text>"#,
        lx + 14.0,
        ly + 22.0,
        lx + 14.0,
        ly + 38.0,
        escape_html(&name),
        scene.parts.len()
    );
    // Scale bar.
    let bar_mm = nice_step(VIEW * 0.4 / s);
    let bar_px = bar_mm * s;
    let (bx, by) = (lx + 14.0, ly + 62.0);
    let _ = write!(
        o,
        r##"<g><rect x="{bx}" y="{by}" width="{:.2}" height="5" fill="#cfe5ff"/><rect x="{:.2}" y="{by}" width="{:.2}" height="5" fill="#0d2240" stroke="#cfe5ff" stroke-width=".8"/><text class="legend" x="{bx}" y="{}">0</text><text class="legend" x="{:.2}" y="{}" text-anchor="end">{} mm</text><text class="sub" x="{:.2}" y="{}">grid {} mm</text></g>"##,
        bar_px * 0.5,
        bx + bar_px * 0.5,
        bar_px * 0.5,
        by + 17.0,
        bx + bar_px,
        by + 17.0,
        tick_label(bar_mm, bar_mm),
        bx + bar_px + 12.0,
        by + 6.0,
        tick_label(step, step)
    );
    let key = [("part", "part envelope (AABB)"), ("clash", "clash, at its deepest"), ("near", "too close, or not settled"), ("wall", "thin-wall spot")];
    for (i, (cls, text)) in key.iter().enumerate() {
        let y = ly + 98.0 + i as f64 * 17.0;
        let sw = match *cls {
            "part" => format!(r#"<rect class="part" x="{}" y="{}" width="16" height="10"/>"#, lx + 14.0, y - 8.0),
            c => format!(r#"<g class="{c}"><line x1="{}" y1="{}" x2="{}" y2="{}"/></g>"#, lx + 14.0, y - 3.0, lx + 30.0, y - 3.0),
        };
        let _ = write!(o, r#"{sw}<text class="legend" x="{}" y="{y}">{text}</text>"#, lx + 38.0);
    }
    let list_top = ly + 98.0 + 4.0 * 17.0 + 8.0;
    let room = ((VIEW - (list_top - ly) - 10.0) / 14.0).max(0.0) as usize;
    let n_show = if marks.len() > room { room.saturating_sub(1) } else { marks.len() };
    for (i, m) in marks.iter().take(n_show).enumerate() {
        let mut label = format!("{:>2} {}", i + 1, m.label);
        if label.chars().count() > 46 {
            label = format!("{}…", label.chars().take(45).collect::<String>());
        }
        let _ = write!(o, r#"<g class="{}"><text class="badge" x="{}" y="{}">{}</text></g>"#, m.kind.class(), lx + 14.0, list_top + i as f64 * 14.0, escape_html(&label));
    }
    if marks.len() > n_show {
        let _ = write!(o, r#"<text class="sub" x="{}" y="{}">+{} more findings</text>"#, lx + 14.0, list_top + n_show as f64 * 14.0, marks.len() - n_show);
    } else if marks.is_empty() {
        let _ = write!(o, r#"<text class="sub" x="{}" y="{list_top}">no clashes or thin walls to mark</text>"#, lx + 14.0);
    }
    o.push_str("</g></svg>");
    o
}
