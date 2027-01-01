//! The sheet's furniture and plain marks: labels, the border and its zones, the title block,
//! a view's curves and dimensions.

use super::callouts::segment_hits_box;
use super::layout::find_free;
use super::{Composer, H_DIM, Options, Placed, TB_W, bounded, mass_text, overlap, scale_label, segment_box};
use crate::geom::*;
use crate::model::Model;
use crate::sheet::{Anchor, Item, Layer, Sheet};
use crate::text::{self, number};

impl Composer {
    /// A line drawn off the views (a leader, an extension line) taken, so no lettering is placed
    /// across it: in pieces 2 mm long, as a slanted line's own box would close off the corner
    /// it crosses.
    pub(super) fn take_line(&mut self, a: P, b: P) {
        let n = (dist(a, b) / 2.0).ceil().max(1.0) as usize;
        for k in 0..n {
            let (p, q) = (lerp(a, b, k as f64 / n as f64), lerp(a, b, (k + 1) as f64 / n as f64));
            self.taken.push(segment_box(p, q, 0.2));
        }
    }

    /// A circle drawn about a view (a bolt circle's pitch circle, which may run past the view's
    /// edges) taken as `take_line` takes a line: in chords 2 mm long.
    pub(super) fn take_circle(&mut self, c: P, r: f64) {
        let n = (std::f64::consts::TAU * r / 2.0).ceil().max(8.0) as usize;
        let at = |k: usize| polar(c, r, std::f64::consts::TAU * k as f64 / n as f64);
        for k in 0..n {
            self.take_line(at(k), at(k + 1));
        }
    }

    /// The detail letter sits inside the parent view, so test its annotations
    /// directly instead of treating the entire view as occupied.
    pub(super) fn crosses_annotation(&self, b: (P, P)) -> bool {
        self.no_cross.iter().any(|t| overlap(*t, b, 0.6))
            || self.sheet.items.iter().any(|item| {
                let (crate::sheet::Item::Dashed { whole, layer: Layer::Center | Layer::Bend, .. }
                | crate::sheet::Item::Stroke { prim: whole, layer: Layer::Center | Layer::Bend | Layer::Dimension }) = item
                else {
                    return false;
                };
                let pts: Vec<P> = match whole {
                    Prim::Line { a, b } => vec![*a, *b],
                    Prim::Circle { c, r } => (0..=96).map(|k| polar(*c, *r, std::f64::consts::TAU * k as f64 / 96.0)).collect(),
                    Prim::Arc { c, r, a0, a1 } => (0..=32).map(|k| polar(*c, *r, a0 + (a1 - a0) * k as f64 / 32.0)).collect(),
                    Prim::Poly { pts, .. } => pts.clone(),
                };
                pts.windows(2).any(|w| segment_hits_box(w[0], w[1], b, 0.6))
            })
    }

    pub(super) fn label(&mut self, at: P, h: f64, s: &str, anchor: Anchor) {
        let bx = Sheet::text_box(at, h, s, anchor);
        self.taken.push(bx);
        self.no_cross.push(bx);
        self.sheet.text(at, h, s, anchor, Layer::Text);
    }

    /// The frame and the grid that names its fields: numbers across, letters down. An ISO sheet's
    /// fields are 50 mm from its middle out, what is left over in the corner ones, on all four sides
    /// (A4: above and right), with its size at the lower right and marks to trim it by (ISO 5457).
    pub(super) fn border(&mut self) {
        let (lo, hi) = self.frame;
        let s = &mut self.sheet;
        let (outer, iso) = (([lo[0] - 5.0, lo[1] - 5.0], [hi[0] + 5.0, hi[1] + 5.0]), s.iso());
        s.rect(outer.0, outer.1, if iso { Layer::Border } else { Layer::Dimension });
        s.rect(lo, hi, Layer::Frame);
        let (rule, h) = if iso { (Layer::Border, 3.5) } else { (Layer::Dimension, 2.4) };
        let all_round = s.size != "A4";
        for k in 0..2 {
            let whole = [s.w, s.h][k];
            let ends: Vec<f64> = if iso {
                let (mid, n) = (0.5 * whole, ((0.5 * whole - 25.0) / 50.0).floor() as i32);
                std::iter::once(lo[k]).chain((-n..=n).map(|i| mid + 50.0 * i as f64)).chain([hi[k]]).collect()
            } else {
                let n = ((hi[k] - lo[k]) / 50.0).round().max(2.0) as usize;
                (0..=n).map(|i| lo[k] + (hi[k] - lo[k]) * i as f64 / n as f64).collect()
            };
            // The bands the fields are named in: above and below, or right and left.
            let bands = if k == 0 { [(outer.0[1], lo[1]), (hi[1], outer.1[1])] } else { [(hi[0], outer.1[0]), (outer.0[0], lo[0])] };
            for (b0, b1) in bands.into_iter().take(if all_round { 2 } else { 1 }) {
                let at = |along: f64, across: f64| if k == 0 { [along, across] } else { [across, along] };
                for (i, w) in ends.windows(2).enumerate() {
                    if i > 0 {
                        s.line(at(w[0], b0), at(w[0], b1), rule);
                    }
                    let name = if k == 0 { (i + 1).to_string() } else { b"ABCDEFGHJKLMNPQRSTUVWXYZ".get(i).map_or_else(String::new, |c| (*c as char).to_string()) };
                    let mid = at(0.5 * (w[0] + w[1]), 0.5 * (b0 + b1));
                    s.text([mid[0], mid[1] + 0.5 * h], h, name, Anchor::Middle, Layer::Border);
                }
            }
        }
        if iso {
            s.text([hi[0] - 1.0, hi[1] + 2.5 + 0.5 * h], h, s.size, Anchor::End, Layer::Border);
            for (x, y) in [(0.0, 0.0), (s.w, 0.0), (0.0, s.h), (s.w, s.h)] {
                let (dx, dy) = (if x > 0.0 { -1.0 } else { 1.0 }, if y > 0.0 { -1.0 } else { 1.0 });
                for (w, h) in [(10.0, 5.0), (5.0, 10.0)] {
                    s.items.push(Item::Fill { pts: vec![[x, y], [x + dx * w, y], [x + dx * w, y + dy * h], [x, y + dy * h]], layer: Layer::Frame });
                }
            }
        }
    }

    /// A mark at the middle of each of an ISO sheet's sides, from its grid to 10 mm inside the frame,
    /// or as far as the frame where something is drawn there. Drawn last, so it is over nothing.
    pub(super) fn centring_marks(&mut self) {
        if !self.sheet.iso() {
            return;
        }
        let ((lo, hi), mid) = (self.frame, [0.5 * self.sheet.w, 0.5 * self.sheet.h]);
        for (from, way) in [([mid[0], lo[1] - 5.0], [0.0, 1.0]), ([mid[0], hi[1] + 5.0], [0.0, -1.0]), ([lo[0] - 5.0, mid[1]], [1.0, 0.0]), ([hi[0] + 5.0, mid[1]], [-1.0, 0.0])] {
            let inside = add(from, mul(way, 15.0));
            let clear = !self.taken.iter().any(|t| overlap(*t, segment_box(add(from, mul(way, 5.0)), inside, 0.35), 1.0));
            self.sheet.line(from, if clear { inside } else { add(from, mul(way, 5.0)) }, Layer::Frame);
        }
    }
}

/// Title and parts-list values use the same stroke widths to measure, wrap and print.
/// Keep words together unless a single identifier is wider than the whole column.
pub(super) struct CellText {
    lines: Vec<String>,
    h: f64,
}

impl CellText {
    pub(super) fn fit(value: &str, room: f64, max_h: f64) -> Self {
        for h in [5.0, 3.5, 2.5, 1.8] {
            if h <= max_h && text::width(value, h) <= room {
                return Self { lines: vec![value.into()], h };
            }
        }
        // The title and identification row has space for two full lines at 2.5.
        if max_h >= 3.5 && text::width(value, 2.5) <= 2.0 * room {
            let pair = Self::wrap(value, room, 2.5);
            if pair.lines.len() == 2 {
                return pair;
            }
        }
        Self::wrap(value, room, 1.8)
    }

    fn wrap(value: &str, room: f64, h: f64) -> Self {
        let mut lines = Vec::new();
        let mut rest = value;
        while !rest.is_empty() {
            let mut end = 0;
            let mut space = None;
            for (i, ch) in rest.char_indices() {
                if ch == ' ' && i > 0 {
                    space = Some(i);
                }
                let next = i + ch.len_utf8();
                if i > 0 && text::width(&rest[..next], h) > room {
                    // Keep a catalog code's segments intact when they fit on the next line.
                    let segment = rest[..end].rfind(['-', '/']).map(|i| i + 1).filter(|&i| {
                        let next = rest[i..].split(['-', '/', ' ']).next().unwrap_or_default();
                        text::width(next, h) <= room
                    });
                    end = space.or(segment).unwrap_or(end);
                    break;
                }
                end = next;
            }
            lines.push(rest[..end].into());
            rest = rest[end..].trim_start();
        }
        Self { lines, h }
    }

    pub(super) fn is_dash(&self) -> bool {
        self.lines == ["-"]
    }

    pub(super) fn height(&self) -> f64 {
        self.h + (self.lines.len() - 1) as f64 * (self.h + 1.2)
    }

    pub(super) fn print(&self, sheet: &mut Sheet, x: f64, top: f64, anchor: Anchor) {
        for (i, line) in self.lines.iter().enumerate() {
            sheet.text([x, top + self.h + (self.h + 1.2) * i as f64], self.h, line, anchor, Layer::Text);
        }
    }
}

struct TitleCell {
    width: f64,
    label: String,
    value: CellText,
}

pub(super) struct TitleBlock {
    history: Vec<([CellText; 3], f64)>,
    rows: [Vec<TitleCell>; 4],
    heights: [f64; 4],
}

impl TitleBlock {
    /// Reserve the lettering before placing views. Scale and measured figures arrive after tracing.
    pub(super) fn new(model: &Model, title: &str, opts: &Options, file: &str, size: &str, scale: Option<f64>) -> Self {
        let cell = |width: f64, label: &str, value: &str, h| TitleCell { width, label: label.into(), value: CellText::fit(value, width - 3.0, h) };
        let material = match (model.is_assembly(), &model.parts[0].material) {
            (true, _) => "SEE PARTS LIST".to_string(),
            (false, Some(m)) => m.to_uppercase(),
            (false, None) => "NOT STATED".into(),
        };
        let figures = |s: String| if opts.decimal_comma { text::decimal_commas(&s) } else { s };
        let (scale, mass, volume) = if let Some(s) = scale {
            let mass = model.mass().zip(model.mass_bounds()).map_or("NOT STATED".into(), |(g, b)| mass_text(g, b));
            (scale_label(s), figures(mass), figures(format!("{} MM³", bounded(model.volume(), model.volume_bounds()))))
        } else {
            Default::default()
        };
        let tolerance = model.parts.iter().filter_map(|p| p.tolerance).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
        let tolerance = opts.tolerance.clone().or(tolerance.map(|t| format!("±{}", number(t, 3)))).unwrap_or("NOT STATED".into());
        let (k, n) = opts.sheet_number.unwrap_or((1, 1));
        let rows = [
            vec![cell(126.0, "TITLE", title, 5.0), cell(54.0, "IDENTIFICATION NUMBER", opts.number.as_deref().unwrap_or(file), 3.5)],
            vec![
                cell(58.0, "MATERIAL", &material, 2.5),
                cell(30.0, "MASS", &mass, 2.5),
                cell(36.0, "VOLUME", &volume, 2.5),
                cell(56.0, "GENERAL TOLERANCE", &figures(tolerance), 2.5),
            ],
            vec![
                cell(24.0, "SCALE", &scale, 3.5),
                cell(50.0, "PROJECTION", "", 2.5),
                cell(46.0, "DOCUMENT TYPE", if model.is_assembly() { "ASSEMBLY DRAWING" } else { "PART DRAWING" }, 2.5),
                cell(30.0, &format!("SIZE: {size}"), &format!("SHEET {k} OF {n}"), 2.5),
                cell(30.0, "DATE OF ISSUE", opts.issue_date().unwrap_or("NOT STATED"), 2.5),
            ],
            vec![
                cell(64.0, "LEGAL OWNER", opts.owner.as_deref().unwrap_or("NOT STATED"), 2.5),
                cell(58.0, "CREATED BY", opts.drawn_by.as_deref().unwrap_or("INK-DRAW"), 2.5),
                cell(58.0, "APPROVED BY", opts.approved_by.as_deref().unwrap_or("NOT STATED"), 2.5),
            ],
        ];
        let mut heights = [13.0, 9.0, 9.0, 9.0];
        for (row, height) in rows.iter().zip(&mut heights) {
            // 2.8 to the label baseline, 1.1 clear, and 1.6 under the last line.
            *height = row.iter().map(|cell| cell.value.height() + 5.5).fold(*height, f64::max);
        }
        let mut history = Vec::new();
        if !opts.revisions.is_empty() {
            let labels = std::iter::once((["REV", "DATE", "CHANGE"], 1.8));
            let changes = opts.revisions.iter().map(|r| ([r.id.as_str(), r.date.as_str(), r.change.as_str()], 2.5));
            for (values, h) in labels.chain(changes) {
                let cells = std::array::from_fn(|i| CellText::fit(values[i], REV_WIDTHS[i] - 3.0, h));
                let height = cells.iter().map(CellText::height).fold(0., f64::max) + 3.;
                history.push((cells, height));
            }
        }
        Self { history, rows, heights }
    }

    pub(super) fn height(&self) -> f64 {
        self.heights.iter().sum::<f64>() + self.history.iter().map(|(_, h)| h).sum::<f64>()
    }
}

const REV_WIDTHS: [f64; 3] = [18., 32., TB_W - 50.];

impl Composer {
    pub(super) fn title_block(&mut self, block: TitleBlock, opts: &Options) {
        let (x, y) = (self.frame.1[0] - TB_W, self.frame.1[1] - block.height());
        let mut top = y;
        for (cells, height) in block.history {
            let mut left = x;
            for (cell, width) in cells.into_iter().zip(REV_WIDTHS) {
                self.sheet.rect([left, top], [left + width, top + height], Layer::Border);
                cell.print(&mut self.sheet, left + 1.5, top + 0.5 * (height - cell.height()), Anchor::Start);
                left += width;
            }
            top += height;
        }
        let projection_y = top + block.heights[0] + block.heights[1];
        for (row, height) in block.rows.into_iter().zip(block.heights) {
            let mut left = x;
            for cell in row {
                self.sheet.rect([left, top], [left + cell.width, top + height], Layer::Border);
                self.sheet.text([left + 1.2, top + 2.8], 1.8, cell.label, Anchor::Start, Layer::Text);
                cell.value.print(&mut self.sheet, left + 1.5, top + height - 1.6 - cell.value.height(), Anchor::Start);
                left += cell.width;
            }
            top += height;
        }
        // The cone from its side, small end left, and from that end (ISO 5456-2): the end seen from
        // the left goes on the left in third angle and across on the right in first.
        let s = &mut self.sheet;
        let mid = [x + 60.0, projection_y + 5.4];
        let (ends, side) = match opts.projection {
            super::Projection::Third => (mid[0] - 3.0, mid[0] + 2.9),
            super::Projection::First => (mid[0] + 3.4, mid[0] - 2.5),
        };
        let (big, small, half) = (2.375, 1.125, 2.5);
        for r in [small, big] {
            s.stroke(Prim::Circle { c: [ends, mid[1]], r }, Layer::Visible);
        }
        let (l, r) = (side - half, side + half);
        s.stroke(Prim::Poly { pts: vec![[l, mid[1] - small], [r, mid[1] - big], [r, mid[1] + big], [l, mid[1] + small]], closed: true }, Layer::Visible);
        s.centre_line([(ends - big).min(l) - 0.7, mid[1]], [(ends + big).max(r) + 0.7, mid[1]]);
        s.centre_line([ends, mid[1] - big - 0.7], [ends, mid[1] + big + 0.7]);
        s.text([x + 25.5, projection_y + 7.4], 2.5, format!("{} ANGLE", opts.projection.name().to_uppercase()), Anchor::Start, Layer::Text);
        self.taken.push(([x, y], self.frame.1));
        self.no_cross.push(([x, y], self.frame.1));
    }

    /// A view's curves on the sheet (visible/hidden object edges and thin visible tangent edges).
    pub(super) fn draw(&mut self, v: &Placed, clip: Option<(P, f64)>) {
        for c in &v.view.tangents {
            let prims = match clip {
                Some((centre, r)) => c.prim.clipped_to_circle(centre, r),
                None => vec![c.prim.clone()],
            };
            for prim in prims {
                self.sheet.stroke(prim.to_sheet(v.scale, v.origin), Layer::Tangent);
            }
        }
        for c in &v.view.curves {
            let layer = if c.visible { Layer::Visible } else { Layer::Hidden };
            let prims = match clip {
                Some((centre, r)) => c.prim.clipped_to_circle(centre, r),
                None => vec![c.prim.clone()],
            };
            for prim in prims {
                self.sheet.stroke(prim.to_sheet(v.scale, v.origin), layer);
            }
        }
    }

    /// A dimension between two sheet points `a` and `b` on a view edge, its line `off` away along
    /// `dir` (square to them), with extension lines starting 1.5 mm off the actual feature points
    /// `fa` and `fb`.
    pub(super) fn dimension_from(&mut self, fa: P, fb: P, a: P, b: P, dir: P, off: f64, value: &str) {
        let d = Dim::new(a, b, dir, off, value);
        let s = &mut self.sheet;
        let exts = [(add(fa, mul(dir, 1.5)), add(a, mul(dir, off + 2.0))), (add(fb, mul(dir, 1.5)), add(b, mul(dir, off + 2.0)))];
        for &(p0, p1) in &exts {
            s.line(p0, p1, Layer::Dimension);
        }
        let (start, end) = d.line();
        s.line(start, end, Layer::Dimension);
        let along = unit(sub(d.pb, d.pa));
        let first = if d.inside { mul(along, -1.0) } else { along };
        s.arrow(d.pa, first, Layer::Dimension);
        s.arrow(d.pb, mul(first, -1.0), Layer::Dimension);
        if d.turned {
            s.text_turned(d.at, H_DIM, value, Anchor::Middle, 90.0, Layer::Dimension);
        } else {
            s.text(d.at, H_DIM, value, Anchor::Middle, Layer::Dimension);
        }
        let boxes = d.boxes();
        self.no_cross.push(boxes[0]);
        self.taken.extend(boxes);
        self.dim_lines.push((start, end));
        self.arrow_dim_lines.push((start, end));
        for &(p0, p1) in &exts {
            self.take_line(p0, p1);
            self.dim_lines.push((p0, p1));
        }
    }

    /// A dimension between two sheet points, its line `off` away along `dir` (square to them).
    pub(super) fn dimension(&mut self, a: P, b: P, dir: P, off: f64, value: &str) {
        self.dimension_from(a, b, a, b, dir, off, value);
    }

    /// Place a dimension anchored at true feature points `fa, fb` (whose extension lines may reach
    /// into the view's bounding box through empty silhouette air) if its figures, line, and
    /// extension lines fit clear of everything placed.
    pub(super) fn try_dimension_from(&mut self, fa: P, fb: P, a: P, b: P, dir: P, off: f64, value: &str) -> Option<(P, P)> {
        let all = Dim::new(a, b, dir, off, value).boxes_extended(a, b, dir, off);
        if !all.iter().all(|bx| self.fits(*bx, 1.0)) {
            return None;
        }
        // Check any interior extension run from the feature point out to the view edge: it stays
        // inside the view's own box (where centre marks/lines live), so keep it clear of lettering.
        for (f, e) in [(fa, a), (fb, b)] {
            if dist(f, e) > 1e-6 {
                let p0 = add(f, mul(dir, 1.5));
                if self.no_cross.iter().any(|t| segment_hits_box(p0, e, *t, 0.5)) {
                    return None;
                }
            }
        }
        self.dimension_from(fa, fb, a, b, dir, off, value);
        let union = all.into_iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |u, b| ([u.0[0].min(b.0[0]), u.0[1].min(b.0[1])], [u.1[0].max(b.1[0]), u.1[1].max(b.1[1])]));
        Some(union)
    }

    /// Attach an axis mark in line with a diameter dimension, never to the
    /// outline. The size is a reference. Both arrowheads must fit inside it
    /// so the datum triangle or frame arrow can meet one from outside.
    pub(super) fn axis_feet(&mut self, v: &Placed, axis: super::callouts::Axis) -> Result<Vec<(P, P)>, String> {
        let dia = 2.0 * axis.radius;
        let nominal = if self.precision.near(true, dia) { self.precision.diameter(dia) } else { number(dia, 3) };
        let mut size = format!("(Ø{nominal})");
        if let Some(item) = axis.item {
            size.push_str(&format!(" ITEM {item}"));
        }
        let (lo, hi) = v.rect();
        let c = v.at(axis.centre);
        for out in [[0.0, -1.0], [0.0, 1.0], [1.0, 0.0], [-1.0, 0.0]] {
            let along = perp(out);
            let half = mul(along, axis.radius * v.scale);
            let edge = if out[0] + out[1] > 0.0 { hi } else { lo };
            let mid = add(c, mul(out, dot(sub(edge, c), out)));
            let (a, b) = (sub(mid, half), add(mid, half));
            // Allow the diameter to stand outside a column of ordinates or a
            // pitch circle. Stop at the frame, as for every other dimension.
            for off in (9..).step_by(7).map(f64::from) {
                if super::edge_dist(self.frame, add(mid, mul(out, off))) <= 0.0 {
                    break;
                }
                let d = Dim::new(a, b, out, off, &size);
                if d.inside && self.try_dimension_from(sub(c, half), add(c, half), a, b, out, off, &size).is_some() {
                    return Ok(vec![(d.pb, along), (d.pa, mul(along, -1.0))]);
                }
            }
        }
        Err(format!("no clear room for the coaxiality diameter {size} in view '{}': increase the scale or sheet size", v.name))
    }

    /// Place a dimension if its figures, line, and both extension lines fit clear of everything
    /// placed. Returns the overall bounding box placed, or `None` if it would collide.
    pub(super) fn try_dimension(&mut self, a: P, b: P, dir: P, off: f64, value: &str) -> Option<(P, P)> {
        self.try_dimension_from(a, b, a, b, dir, off, value)
    }

    /// Whether a box is inside the frame (2 mm in) and clear of everything placed by `pad`.
    pub(super) fn fits(&self, b: (P, P), pad: f64) -> bool {
        let (lo, hi) = self.frame;
        b.0[0] >= lo[0] + 2.0 && b.1[0] <= hi[0] - 2.0 && b.0[1] >= lo[1] + 2.0 && b.1[1] <= hi[1] - 2.0 && !self.taken.iter().any(|t| overlap(*t, b, pad))
    }

    /// The top-left of a free spot for a table of `size`, 4 mm inside the frame and 2.5 mm clear
    /// of everything placed, else 2 mm in and 2 mm clear.
    pub(super) fn table_spot(&self, size: P) -> Option<P> {
        let inset = |m: f64| ([self.frame.0[0] + m, self.frame.0[1] + m], [self.frame.1[0] - m, self.frame.1[1] - m]);
        find_free(size, &self.taken, inset(4.0), 2.5).or_else(|| find_free(size, &self.taken, inset(2.0), 2.0))
    }

    /// Place an angular dimension centred at sheet point `vertex`, spanning sheet angles `a0..a1`
    /// (`0 < a1 - a0 < pi`, increasing clockwise on paper) at paper radius `r_arc`. Extension
    /// lines run from `ext_start[0]` / `ext_start[1]` out to `r_arc + 2.0` when shorter, and cross
    /// no lettering placed (its own figures included); once drawn, they are taken (`take_line`).
    /// When `allow_in_view` is `None`, the text and arc must stay outside all views (`self.fits`);
    /// when `Some(v)`, placement inside `v.rect()` is also allowed if clear of `v`'s curves and
    /// all text/annotation boxes.
    pub(super) fn try_angular_dimension(&mut self, vertex: P, a0: f64, a1: f64, r_arc: f64, ext_start: [f64; 2], value: &str, allow_in_view: Option<&Placed>) -> bool {
        let sweep = a1 - a0;
        if sweep <= 1e-4 || sweep >= std::f64::consts::PI - 1e-4 || r_arc < 3.0 {
            return false;
        }
        let arc_len = r_arc * sweep;
        let tw = text::width(value, H_DIM);
        let inside = arc_len >= tw.max(6.0) + 8.0;
        let tail = if inside { 0.0 } else { (5.0 / r_arc).min(0.35) };
        let (arc_a0, arc_a1) = (a0 - tail, a1 + tail);
        let mid_a = 0.5 * (a0 + a1);
        let u_mid = [mid_a.cos(), mid_a.sin()];
        let r_text = r_arc + 1.5 + 0.5 * tw * u_mid[0].abs() + 0.5 * H_DIM * u_mid[1].abs();
        let mut tc_cands = vec![polar(vertex, r_text, mid_a)];
        if !inside {
            for (end_a, sign) in [(arc_a0, -1.0_f64), (arc_a1, 1.0_f64)] {
                let extra = (2.0 + 0.5 * tw) / r_arc;
                let a = end_a + sign * extra;
                let u = [a.cos(), a.sin()];
                let rt = r_arc + 0.6 * H_DIM * u[1].abs();
                tc_cands.push(polar(vertex, rt, a));
            }
        }
        let (flo, fhi) = self.frame;
        let in_frame = |b: (P, P)| b.0[0] >= flo[0] + 2.0 && b.1[0] <= fhi[0] - 2.0 && b.0[1] >= flo[1] + 2.0 && b.1[1] <= fhi[1] - 2.0;
        let v_rect = allow_in_view.map(Placed::rect);
        let box_clear = |b: (P, P), pad: f64| -> bool {
            if !in_frame(b) {
                return false;
            }
            if self.no_cross.iter().any(|t| overlap(*t, b, pad)) {
                return false;
            }
            match allow_in_view {
                None => !self.taken.iter().any(|t| overlap(*t, b, pad)),
                Some(v) => {
                    let vr = v_rect.unwrap();
                    let same_vr = |t: (P, P)| dist(t.0, vr.0) < 1e-6 && dist(t.1, vr.1) < 1e-6;
                    if self.taken.iter().any(|t| !same_vr(*t) && overlap(*t, b, pad)) {
                        return false;
                    }
                    // Keep text clear of all curves in the view (corners + center).
                    let margin = 1.2 / v.scale;
                    let pts = [b.0, [b.1[0], b.0[1]], b.1, [b.0[0], b.1[1]], lerp(b.0, b.1, 0.5)];
                    pts.iter().all(|sp| {
                        let vp = [(sp[0] - v.origin[0]) / v.scale, (v.origin[1] - sp[1]) / v.scale];
                        v.view.curves.iter().all(|c| c.prim.distance(vp) > margin)
                    })
                }
            }
        };
        let arc_prim = Prim::Arc { c: vertex, r: r_arc, a0: arc_a0, a1: arc_a1 };
        let arc_box = arc_prim.bbox();
        if !in_frame(arc_box) {
            return false;
        }
        // Keep the arc itself clear of existing text/framed blocks (and views/dimensions when
        // placing outside the view).
        if (0..=6).any(|k| {
            let a = arc_a0 + (arc_a1 - arc_a0) * k as f64 / 6.0;
            let p = polar(vertex, r_arc, a);
            let pb = ([p[0] - 0.3, p[1] - 0.3], [p[0] + 0.3, p[1] + 0.3]);
            match allow_in_view {
                None => !self.fits(pb, 0.3),
                Some(_) => self.no_cross.iter().any(|t| overlap(*t, pb, 0.5)),
            }
        }) {
            return false;
        }
        let extensions: Vec<(P, P)> =
            [a0, a1].iter().zip(&ext_start).filter(|(_, rs)| **rs < r_arc + 2.0).map(|(&a, &rs)| (polar(vertex, rs, a), polar(vertex, r_arc + 2.0, a))).collect();
        let crosses = |b: (P, P)| extensions.iter().any(|&(p, q)| segment_hits_box(p, q, b, 0.5));
        if self.no_cross.iter().any(|b| crosses(*b)) {
            return false;
        }
        let chosen = tc_cands.into_iter().find_map(|tc| {
            let baseline = [tc[0], tc[1] + 0.5 * H_DIM];
            let tb = Sheet::text_box(baseline, H_DIM, value, Anchor::Middle);
            (box_clear(tb, 1.0) && !crosses(tb)).then_some((baseline, tb))
        });
        let Some((baseline, tb)) = chosen else { return false };

        for &(p, q) in &extensions {
            self.sheet.line(p, q, Layer::Dimension);
            self.take_line(p, q);
        }
        self.sheet.stroke(arc_prim, Layer::Dimension);
        let (p0, p1) = (polar(vertex, r_arc, a0), polar(vertex, r_arc, a1));
        if inside {
            self.sheet.arrow(p0, [a0.sin(), -a0.cos()], Layer::Dimension);
            self.sheet.arrow(p1, [-a1.sin(), a1.cos()], Layer::Dimension);
        } else {
            self.sheet.arrow(p0, [-a0.sin(), a0.cos()], Layer::Dimension);
            self.sheet.arrow(p1, [a1.sin(), -a1.cos()], Layer::Dimension);
        }
        self.sheet.text(baseline, H_DIM, value, Anchor::Middle, Layer::Dimension);
        self.no_cross.push(tb);
        self.taken.push(tb);
        self.taken.push(([arc_box.0[0] - 0.5, arc_box.0[1] - 0.5], [arc_box.1[0] + 0.5, arc_box.1[1] + 0.5]));
        true
    }

    /// A cutting plane square to y or z, seen edge on across a view as a line at `at` (the
    /// view's own y), run out past the view's sides, its arrows pointing `way` (down the sheet
    /// where positive) and lettered A beyond them. Its ends are kept clear of the view's overall
    /// dimension on the left and of any lettering placed.
    pub(super) fn cutting_plane_across(&mut self, v: &Placed, at: f64, way: f64) {
        let py = v.at([0.0, at])[1];
        let (lo, hi) = v.rect();
        let end_box = |x: f64, out: f64| Self::cut_end([x, py], [out, 0.0], [0.0, way]);
        // The overall dimension's line is 10 out on the left and its figures further: the
        // plane's end goes between them and the view where it is clear.
        let clear = |ends: [(P, P); 2]| ends.iter().all(|b| !self.taken.iter().any(|t| overlap(*t, *b, 0.3)));
        let out = [3.0, 2.2, 4.5, 6.5].into_iter().find(|out| clear(end_box(lo[0] - out, -1.0)) && clear(end_box(hi[0] + out, 1.0))).unwrap_or(3.0);
        let (left, right) = (lo[0] - out, hi[0] + out);
        self.sheet.line([left, py], [right, py], Layer::Section);
        self.cut_arrow([left, py], [-1.0, 0.0], [0.0, way]);
        self.cut_arrow([right, py], [1.0, 0.0], [0.0, way]);
        // Where the plane runs on past the view, nothing is lettered over it.
        self.taken.push(([left - 0.3, py - 0.3], [lo[0], py + 0.3]));
        self.taken.push(([hi[0], py - 0.3], [right + 0.3, py + 0.3]));
    }

    /// Where a view's holes and bend centres are, from its left and bottom edges (the datums): each centre's
    /// distance along x above the view (falling back to below if above has no room), along y
    /// right of it (falling back to left if right has no room). One or two are dimensioned as
    /// stacked baseline dimensions; more, or two with no room for those, as ordinate dimensions
    /// (ASME Y14.5): a 0 at the edge and each centre's distance at the end of its own extension
    /// line, jogged where two would crowd.
    pub(super) fn feature_positions(&mut self, v: &Placed, centres: &[P], bends: &[(usize, f64)], axis_marks: bool) -> HolePosResult {
        let mut result = HolePosResult::default();
        for axis in 0..2 {
            let (lo, hi) = (v.view.lo[axis], v.view.hi[axis]);
            let mut coords: Vec<_> = centres
                .iter()
                .map(|c| (c[axis], false))
                .chain(bends.iter().filter(|(k, _)| *k == axis).map(|&(_, x)| (x, true)))
                .filter(|(x, _)| *x > lo + 1e-2 && *x < hi - 1e-2)
                .map(|(x, bend)| (x, number(x - lo, 2), bend))
                .collect();
            coords.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Share only identical printed offsets. A tolerance based on blank size
            // can erase a distinct hole row on a large panel.
            coords.dedup_by(|a, b| {
                if a.1 != b.1 {
                    return false;
                }
                b.2 |= a.2;
                true
            });
            let positions = coords.iter().map(|c| c.0).collect();
            if axis == 0 {
                result.x_coords = positions;
            } else {
                result.y_coords = positions;
            }
            if coords.is_empty() {
                continue;
            }
            // Prefer above for x and right for y, then try the opposite side.
            let before = self.sheet.items.len();
            let sides: [P; 2] = if axis == 0 { [[0.0, -1.0], [0.0, 1.0]] } else { [[1.0, 0.0], [-1.0, 0.0]] };
            // Try both sides at the normal lettering height before the next
            // smaller ISO 3098 size. Keep holes and bend lines on one datum.
            // An arrow's tail crosses its neighbour only where both would be lost.
            'side: for (height, tails_cross, dir) in [(H_DIM, false), (1.8, false), (H_DIM, true)].into_iter().flat_map(|(h, t)| sides.map(|d| (h, t, d))) {
                let label = |value: &str, bend: bool| {
                    if !bend {
                        value.to_owned()
                    } else if height == H_DIM {
                        format!("BEND {value}")
                    } else {
                        format!("BL {value}")
                    }
                };
                let (corner, foot): (P, Box<dyn Fn(f64) -> P>) = if axis == 0 {
                    let y_edge = if dir[1] < 0.0 { v.view.hi[1] } else { v.view.lo[1] };
                    (v.at([lo, y_edge]), Box::new(move |x: f64| v.at([x, y_edge])))
                } else {
                    let x_edge = if dir[0] > 0.0 { v.view.hi[0] } else { v.view.lo[0] };
                    (v.at([x_edge, lo]), Box::new(move |y: f64| v.at([x_edge, y])))
                };
                // A baseline across half a disc blocks a diameter's
                // extension lines. Leave just the ordinate ticks there.
                if !axis_marks && height == H_DIM && coords.len() <= 2 && coords.windows(2).all(|w| (w[1].0 - w[0].0) * v.scale >= Ordinates::PITCH) {
                    let dims: Vec<(P, f64, String)> = coords.iter().zip([8.0, 14.5]).map(|((x, value, bend), off)| (foot(*x), off, label(value, *bend))).collect();
                    let boxes: Vec<_> = dims.iter().map(|(b, off, value)| Dim::new(corner, *b, dir, *off, value).boxes_extended(corner, *b, dir, *off)).collect();
                    // A short first span puts its figures and its arrows' tails outside
                    // it, where the second extension can run through either.
                    let crosses = boxes.windows(2).any(|w| overlap(w[0][0], w[1][3], 0.5) || (!tails_cross && overlap(w[0][1], w[1][3], 0.5)));
                    if !crosses && boxes.iter().flatten().all(|bx| self.fits(*bx, 1.0)) {
                        let max_y = boxes.iter().flatten().map(|bx| bx.1[1]).fold(f64::NEG_INFINITY, f64::max);
                        for (b, off, value) in dims {
                            self.dimension(corner, b, dir, off, &value);
                        }
                        if dir[1] > 0.0 {
                            result.bottom_max_y = Some(result.bottom_max_y.map_or(max_y, |m| m.max(max_y)));
                        }
                        break 'side;
                    }
                }
                let ticks: Vec<_> = std::iter::once((corner, "0".to_string())).chain(coords.iter().map(|(x, value, bend)| (foot(*x), label(value, *bend)))).collect();
                // Last, out past a cutting plane's letter on the same line.
                for extra in [0.0, 3.0, 6.0, 9.5] {
                    let set = Ordinates::new(&ticks, dir, 1.5 + extra, height);
                    if set.boxes.iter().all(|b| self.fits(*b, 1.0)) {
                        self.figure_height = self.figure_height.min(height);
                        for w in set.lines.iter().flat_map(|l| l.windows(2)) {
                            self.sheet.line(w[0], w[1], Layer::Dimension);
                            self.dim_lines.push((w[0], w[1]));
                        }
                        for (at, value) in &set.labels {
                            self.sheet.text_turned(*at, height, value.as_str(), set.anchor, set.angle, Layer::Dimension);
                        }
                        if dir[1] > 0.0 {
                            let max_y = set.boxes.iter().map(|b| b.1[1]).fold(f64::NEG_INFINITY, f64::max);
                            result.bottom_max_y = Some(result.bottom_max_y.map_or(max_y, |m| m.max(max_y)));
                            result.bottom_is_ordinate = true;
                        }
                        if let Some(side_idx) = side_index(dir) {
                            result.ordinate_sides[side_idx] = true;
                        }
                        self.no_cross.extend(set.label_boxes);
                        self.taken.extend(set.boxes);
                        break 'side;
                    }
                }
            }
            result.lost |= self.sheet.items.len() == before;
        }
        result
    }
}

/// Cardinal side index: 0 = above (`[0, -1]`), 1 = below (`[0, 1]`), 2 = right (`[1, 0]`),
/// 3 = left (`[-1, 0]`).
pub(super) fn side_index(dir: P) -> Option<usize> {
    if dir[1] < -0.5 {
        Some(0)
    } else if dir[1] > 0.5 {
        Some(1)
    } else if dir[0] > 0.5 {
        Some(2)
    } else if dir[0] < -0.5 {
        Some(3)
    } else {
        None
    }
}

/// Summary of what `feature_positions` placed on one view.
#[derive(Default)]
pub(super) struct HolePosResult {
    /// Whether the positions along either axis found no room on either side.
    pub(super) lost: bool,
    /// Bottom-most paper Y coordinate of any hole positions placed below the view.
    pub(super) bottom_max_y: Option<f64>,
    /// Whether the bottom placement used ordinate dimensions (whose datum `0` occupies the left edge).
    pub(super) bottom_is_ordinate: bool,
    /// Which cardinal sides (`side_index`) received ordinate dimensions on this view.
    pub(super) ordinate_sides: [bool; 4],
    pub(super) x_coords: Vec<f64>,
    pub(super) y_coords: Vec<f64>,
}

/// Where a dimension's parts go: its line's ends, whether its arrows fit inside them, and its
/// figures' place and whether they are turned to read from the right.
struct Dim {
    pa: P,
    pb: P,
    inside: bool,
    at: P,
    turned: bool,
    w: f64,
}

impl Dim {
    fn new(a: P, b: P, dir: P, off: f64, value: &str) -> Dim {
        let (pa, pb) = (add(a, mul(dir, off)), add(b, mul(dir, off)));
        let along = unit(sub(pb, pa));
        let (length, w) = (dist(pa, pb), text::width(value, H_DIM));
        let inside = length >= w.max(6.0) + 8.0;
        let mid = lerp(pa, pb, 0.5);
        let turned = along[0].abs() <= along[1].abs();
        let at = if !turned {
            if inside { [mid[0], mid[1] - 1.2] } else { [pb[0].max(pa[0]) + 7.0 + 0.5 * w, mid[1] - 1.2] }
        } else {
            // Read from the right: the text runs up the sheet, left of its line.
            if inside { [mid[0] - 1.2, mid[1]] } else { [mid[0] - 1.2, pa[1].min(pb[1]) - 7.0 - 0.5 * w] }
        };
        Dim { pa, pb, inside, at, turned, w }
    }

    /// Short dimensions have inward arrows. Reserve the tails as well as
    /// drawing them, so later lettering stays off the entire line.
    fn line(&self) -> (P, P) {
        if self.inside {
            return (self.pa, self.pb);
        }
        let tail = mul(unit(sub(self.pb, self.pa)), 6.0);
        (sub(self.pa, tail), add(self.pb, tail))
    }

    /// The boxes its figures and its line take.
    fn boxes(&self) -> [(P, P); 2] {
        let (at, w) = (self.at, self.w);
        let (pa, pb) = self.line();
        let figures = if self.turned { ([at[0] - H_DIM, at[1] - 0.5 * w], [at[0], at[1] + 0.5 * w]) } else { ([at[0] - 0.5 * w, at[1] - H_DIM], [at[0] + 0.5 * w, at[1]]) };
        [figures, segment_box(pa, pb, 0.8)]
    }

    /// Its boxes and its extension lines', from the points `a` and `b` it dimensions.
    fn boxes_extended(&self, a: P, b: P, dir: P, off: f64) -> [(P, P); 4] {
        let extension = |p: P| segment_box(add(p, mul(dir, 1.5)), add(p, mul(dir, off + 2.0)), 0.2);
        let [figures, line] = self.boxes();
        [figures, line, extension(a), extension(b)]
    }
}

/// A set of ordinate dimensions off one edge of a view: each tick's extension line (a paper gap
/// off the view, then straight, jogged aside where its figures are moved apart from a
/// neighbour's, and straight again), its figures at the line's end, and every box they take.
struct Ordinates {
    lines: Vec<Vec<P>>,
    /// Where each figure's anchor sits (`anchor`, turned `angle`).
    labels: Vec<(P, String)>,
    anchor: Anchor,
    angle: f64,
    boxes: Vec<(P, P)>,
    label_boxes: Vec<(P, P)>,
}

impl Ordinates {
    /// The least distance between two figures' middles along the edge.
    const PITCH: f64 = 3.6;

    /// Ticks at sheet points on a view's edge, each with its figure, run out along `out`
    /// (`[0, -1]` above, `[0, 1]` below, `[1, 0]` right, `[-1, 0]` left) from `gap` off the edge.
    fn new(ticks: &[(P, String)], out: P, gap: f64, height: f64) -> Ordinates {
        // Along the edge: x for an edge above/below the view, y for one beside it.
        let k = if out[1] != 0.0 { 0 } else { 1 };
        let mut order: Vec<usize> = (0..ticks.len()).collect();
        order.sort_by(|a, b| ticks[*a].0[k].total_cmp(&ticks[*b].0[k]));
        let at: Vec<f64> = order.iter().map(|i| ticks[*i].0[k]).collect();
        let scale = height / H_DIM;
        let moved = spread(&at, Self::PITCH * scale);
        let has_jog = moved.iter().zip(&at).any(|(l, t)| (l - t).abs() >= 1e-9);
        let point = |base: P, along: f64, off: f64| {
            let mut p = add(base, mul(out, off));
            p[k] = along;
            p
        };
        let (straight, jog, last) = (2.5 * scale, 3.0 * scale, 2.0 * scale);
        let total_run = if has_jog { straight + jog + last } else { 5.0 * scale };
        let angle = if k == 0 { 90.0 } else { 0.0 };
        // Above (`out = [0, -1]`) and right (`out = [1, 0]`) extend away with `Anchor::Start`;
        // below (`out = [0, 1]`) and left (`out = [-1, 0]`) extend away with `Anchor::End`.
        let anchor = if (k == 0 && out[1] < 0.0) || (k == 1 && out[0] > 0.0) { Anchor::Start } else { Anchor::End };
        let (mut lines, mut labels, mut boxes, mut label_boxes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (n, i) in order.iter().enumerate() {
            let (base, value) = (&ticks[*i].0, &ticks[*i].1);
            let (t, l) = (at[n], moved[n]);
            let line = if (l - t).abs() < 1e-9 {
                vec![point(*base, t, gap), point(*base, t, gap + total_run)]
            } else {
                vec![point(*base, t, gap), point(*base, t, gap + straight), point(*base, l, gap + straight + jog), point(*base, l, gap + straight + jog + last)]
            };
            for w in line.windows(2) {
                boxes.push(segment_box(w[0], w[1], 0.2));
            }
            // The figures sit just past the line's end, centred on it across.
            let end = point(*base, l, gap + total_run + 0.8);
            let at_pt = if k == 0 { [end[0] + 0.5 * height, end[1]] } else { [end[0], end[1] + 0.5 * height] };
            let start = Sheet::text_start(at_pt, height, value, anchor, angle);
            let lb = lettering_box(start, height, value, angle);
            boxes.push(lb);
            label_boxes.push(lb);
            lines.push(line);
            labels.push((at_pt, value.clone()));
        }
        Ordinates { lines, labels, anchor, angle, boxes, label_boxes }
    }
}

/// Positions as near `at` (ascending) as they can be with every two at least `pitch` apart:
/// crowded runs are spread evenly about their middle.
fn spread(at: &[f64], pitch: f64) -> Vec<f64> {
    // Runs of neighbours, each its first index, its count, and where its first sits.
    let mut runs: Vec<(usize, usize, f64)> = Vec::new();
    for (i, &t) in at.iter().enumerate() {
        runs.push((i, 1, t));
        while runs.len() > 1 {
            let (b, a) = (runs[runs.len() - 1], runs[runs.len() - 2]);
            if a.2 + a.1 as f64 * pitch <= b.2 + 1e-9 {
                break;
            }
            runs.truncate(runs.len() - 2);
            let (first, count) = (a.0, a.1 + b.1);
            let start = (first..first + count).map(|j| at[j] - (j - first) as f64 * pitch).sum::<f64>() / count as f64;
            runs.push((first, count, start));
        }
    }
    let mut out = vec![0.0; at.len()];
    for (first, count, start) in runs {
        for j in first..first + count {
            out[j] = start + (j - first) as f64 * pitch;
        }
    }
    out
}

/// The box of a line of lettering as its strokes draw it, with the box its letters' cells fill:
/// a line of text starting at `at`, turned `angle` degrees (0 or 90).
fn lettering_box(at: P, h: f64, s: &str, angle: f64) -> (P, P) {
    let w = text::width(s, h);
    let cells = if angle == 0.0 { ([at[0], at[1] - h], [at[0] + w, at[1]]) } else { ([at[0] - h, at[1] - w], [at[0], at[1]]) };
    text::strokes(s, at, h, angle).into_iter().flatten().fold(cells, |b, p| ([b.0[0].min(p[0]), b.0[1].min(p[1])], [b.1[0].max(p[0]), b.1[1].max(p[1])]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outside_arrow_keeps_off_the_next_extension_line() {
        // Two cutouts 13.2 and 17.1 up: the 13.2's arrows go outside, and the upper tail would
        // run 6 mm on through the 17.1's extension line.
        let model = Model::load_str("(import \"std\") (body b (shape (box 40 10 28)))", "b", std::path::Path::new("."), None).unwrap();
        let view = crate::view::View::new(&model, crate::trace::Camera::FRONT, None, false, 1.0, None, false);
        let v = Placed::new("front", view, 1.0, [60.0, 60.0]);
        let (lo, hi) = v.rect();
        let row = |up: f64| hi[1] - up;
        // What is lettered, and whether anything upright crosses the 17.1's line beside the view.
        let place = |blocked: &[(P, P)]| {
            let frame = ([0.0, 0.0], [200.0, 150.0]);
            let mut c = Composer {
                figure_height: H_DIM,
                precision: Default::default(),
                comma: false,
                assembly: false,
                sheet: Sheet::new("test", frame.1[0], frame.1[1]),
                taken: [&[(lo, hi)], blocked].concat(),
                no_cross: vec![],
                rims: vec![],
                leaders: vec![],
                dim_lines: vec![],
                arrow_dim_lines: vec![],
                frame,
            };
            let up = |z: f64| [v.view.lo[0] + 20.0, v.view.lo[1] + z];
            c.feature_positions(&v, &[up(13.2), up(17.1)], &[], false);
            let figures: Vec<String> = c.sheet.items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None }).collect();
            let crossed = c.dim_lines.iter().any(|(p, q)| p[0] == q[0] && p[0] > hi[0] && p[1].min(q[1]) < row(17.1) - 0.1 && p[1].max(q[1]) > row(17.1) + 0.1);
            (figures, crossed)
        };
        let (figures, crossed) = place(&[]);
        assert!(!crossed && ["0", "13.2", "17.1"].iter().all(|f| figures.iter().any(|g| g == f)), "{figures:?}");
        // With the left side full and something just over the 17.1's figures, only the stacked
        // pair fits: a crossed tail, but neither height lost.
        let (figures, crossed) = place(&[([lo[0] - 30.0, lo[1]], [lo[0] - 2.0, hi[1]]), ([hi[0] + 11.0, row(19.5)], [hi[0] + 22.0, row(18.97)])]);
        assert!(crossed && ["13.2", "17.1"].iter().all(|f| figures.iter().any(|g| g == f)), "{figures:?}");
    }

    #[test]
    fn crowded_figures_are_spread_about_their_middle() {
        // 8 and 10 two apart: moved to 7.2 and 10.8 about their middle 9; 0 and 30 stay.
        let out = spread(&[0.0, 8.0, 10.0, 30.0], 3.6);
        let want = [0.0, 7.2, 10.8, 30.0];
        assert!(out.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-12), "{out:?}");
        // A run that reaches its neighbour takes it in.
        let out = spread(&[0.0, 1.0, 2.0, 3.0], 3.6);
        assert!(out.windows(2).all(|w| (w[1] - w[0] - 3.6).abs() < 1e-12) && (out.iter().sum::<f64>() / 4.0 - 1.5).abs() < 1e-12, "{out:?}");
        assert_eq!(spread(&[], 3.6), Vec::<f64>::new());
    }

    #[test]
    fn turned_lettering_runs_up_the_sheet_left_of_its_start() {
        let (lo, hi) = lettering_box([10.0, 20.0], 2.5, "80", 90.0);
        let w = text::width("80", 2.5);
        assert!(hi[0] <= 10.0 + 1e-9 && lo[0] >= 10.0 - 2.5 - 1e-9 && hi[1] <= 20.0 + 1e-9 && lo[1] >= 20.0 - w - 1e-9, "{lo:?} {hi:?}");
        // Ordinate figures above a view read upward, centred on their extension lines.
        let set = Ordinates::new(&[([0.0, 50.0], "0".into()), ([8.0, 50.0], "8".into()), ([10.0, 50.0], "10".into())], [0.0, -1.0], 1.5, H_DIM);
        assert_eq!(set.angle, 90.0);
        for (line, (start, _)) in set.lines.iter().zip(&set.labels) {
            let end = line.last().unwrap();
            assert!((start[0] - 0.5 * H_DIM - end[0]).abs() < 1e-12 && start[1] < end[1] && line[0][1] == 48.5, "{line:?} {start:?}");
        }
        // The crowded pair is jogged apart; the lone 0 runs straight.
        assert_eq!(set.lines[0].len(), 2);
        assert!(set.lines[1].len() == 4 && set.lines[2].len() == 4);
        assert!((set.lines[2].last().unwrap()[0] - set.lines[1].last().unwrap()[0] - 3.6).abs() < 1e-12);
        // Below-view ordinates run downward with Anchor::End, text staying below the tick end.
        let down = Ordinates::new(&[([0.0, 50.0], "0".into()), ([20.0, 50.0], "19.05".into())], [0.0, 1.0], 1.5, H_DIM);
        assert_eq!((down.angle, down.anchor), (90.0, Anchor::End));
        for (line, bx) in down.lines.iter().zip(&down.label_boxes) {
            let end = line.last().unwrap();
            assert!(bx.0[1] >= end[1] + 0.5, "downward ordinate text sits below line end: {end:?} {bx:?}");
        }
        // Left-side ordinates run leftward with Anchor::End, text staying left of the tick end.
        let left = Ordinates::new(&[([50.0, 10.0], "0".into()), ([50.0, 30.0], "12.5".into())], [-1.0, 0.0], 1.5, H_DIM);
        assert_eq!((left.angle, left.anchor), (0.0, Anchor::End));
        for (line, bx) in left.lines.iter().zip(&left.label_boxes) {
            let end = line.last().unwrap();
            assert!(bx.1[0] <= end[0] - 0.5, "leftward ordinate text sits left of line end: {end:?} {bx:?}");
        }
    }
}
