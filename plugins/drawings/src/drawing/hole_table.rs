//! ASME Y14.5-style Hole Coordinate Table (`--hole-table`) for parts with dense hole patterns:
//! marks the lower-left datum origin `(0, 0)` on the primary hole view, places a compact
//! multi-column `TAG | X | Y | SIZE` coordinate table in free sheet space, and anchors crisp
//! `A1, A2, B1...` tags to every hole with zero overlapping text.

use super::callouts::{segment_hits_box, segments_cross};
use super::{Composer, Placed, edge_dist, overlap};
use crate::features::Hole;
use crate::geom::*;
use crate::sheet::{Anchor, Item, Layer, Sheet};
use crate::text::{self, number};
use std::f64::consts::{FRAC_PI_2, PI};

/// One row of the ASME Y14.5 hole coordinate table.
#[derive(Clone, Debug)]
pub struct HoleTableEntry {
    /// Datum tag printed on the view and in the table (`A1`, `A2`, `B1`, ...).
    pub tag: String,
    /// Orthographic view on which this hole is tagged (`top`, `front`, or `right`).
    pub view: String,
    /// X coordinate from the view's lower-left datum origin, in model millimetres.
    pub x: f64,
    /// Y coordinate from the view's lower-left datum origin, in model millimetres.
    pub y: f64,
    /// Single-line hole specification (e.g. `Ø4 THRU`, `Ø10 THRU / ⌴ Ø16 ↧6`).
    pub size: String,
    /// Cut intervals from the outside of this view, when needed to identify a wall.
    pub wall: Option<String>,
    /// Hole centre in the view's own model coordinates (or pattern centre for a perforation grid).
    pub at: P,
    /// Mouth diameter facing the viewer, in model millimetres.
    pub mouth_dia: f64,
    /// Bounding box `(lo, hi)` of hole centres in view millimetres when this row summarises a
    /// certified 2D perforation grid (`None` for an individual hole).
    pub grid_bounds: Option<(P, P)>,
}

/// Convert a zero-based hole-type index into an ASME Y14.5 letter series (`A..Z`, `AA..`).
fn series_label(mut idx: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

/// Choose the primary orthographic hole view and build deterministic `A1, A2, B1...` hole-table
/// entries measured from that view's lower-left corner `(view.lo[0], view.lo[1])`.
pub(super) fn build_hole_table(views: &[Placed], called: &[(String, Hole)], fits: &[super::Fit]) -> (Option<String>, Vec<HoleTableEntry>) {
    // Prefer `top`, then `front`, then `right` on ties (sheet-metal flats & plates live in `top`).
    let priority = ["top", "front", "right"];
    let mut best_view: Option<&Placed> = None;
    let mut best_count = 0usize;
    for &name in &priority {
        let Some(v) = views.iter().find(|v| v.name == name) else { continue };
        let count: usize = called.iter().filter(|(vn, h)| vn == name && h.axis.is_none()).map(|(_, h)| h.at.len()).sum();
        if count > best_count {
            best_count = count;
            best_view = Some(v);
        }
    }
    let Some(v) = best_view else {
        return (None, Vec::new());
    };

    // Merge axial holes on the primary view that print the exact same specification into one series.
    // Certified 2D perforation grids collapse into a single grouped pattern row per grille.
    struct Group {
        dia: f64,
        grid_count: usize,
        spec: String,
        wall: Option<String>,
        holes: Vec<(P, f64, Option<(P, P)>)>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (vn, hole) in called {
        if vn != &v.name || hole.axis.is_some() {
            continue;
        }
        let mut base_spec = hole.shop_lines(hole.spec()).iter().map(|l| super::fitted(fits, l)).collect::<Vec<_>>().join(" / ");
        if hole.walls > 1 {
            base_spec.push_str(&format!(" / {} WALLS", hole.walls));
        }
        let mouth = hole.mouth_diameter();
        let (spec, grid_count, items): (String, usize, Vec<(P, f64, Option<(P, P)>)>) = match hole.grid {
            Some(grid) => (grid.table_size(&base_spec, hole.at.len()), hole.at.len(), vec![(grid.centre, mouth, Some(grid.bounds))]),
            None => (base_spec, 0, hole.at.iter().map(|&p| (p, mouth, None)).collect()),
        };
        match groups.iter_mut().find(|g| g.spec == spec && g.wall == hole.wall) {
            Some(g) => {
                g.dia = g.dia.max(hole.dia);
                g.grid_count = g.grid_count.max(grid_count);
                for (p, m, gb) in items {
                    if !g.holes.iter().any(|(q, _, _)| dist(*q, p) < 1e-3) {
                        g.holes.push((p, m, gb));
                    }
                }
            }
            None => {
                let mut holes = Vec::with_capacity(items.len());
                for (p, m, gb) in items {
                    if !holes.iter().any(|(q, _, _): &(P, f64, Option<(P, P)>)| dist(*q, p) < 1e-3) {
                        holes.push((p, m, gb));
                    }
                }
                groups.push(Group { dia: hole.dia, grid_count, spec, wall: hole.wall.clone(), holes });
            }
        }
    }

    // Order series largest nominal diameter first, then larger grid count, then lexicographically.
    groups.sort_by(|a, b| b.dia.total_cmp(&a.dia).then_with(|| b.grid_count.cmp(&a.grid_count)).then_with(|| a.spec.cmp(&b.spec)));

    let lo = v.view.lo;
    let mut entries = Vec::with_capacity(groups.iter().map(|g| g.holes.len()).sum());
    for (gi, mut g) in groups.into_iter().enumerate() {
        let series = series_label(gi);
        // Cartesian reading order: ascending X (to 0.01 mm), then ascending Y.
        g.holes.sort_by(|a, b| {
            let ax = ((a.0[0] - lo[0]) * 100.0).round() as i64;
            let bx = ((b.0[0] - lo[0]) * 100.0).round() as i64;
            let ay = ((a.0[1] - lo[1]) * 100.0).round() as i64;
            let by = ((b.0[1] - lo[1]) * 100.0).round() as i64;
            ax.cmp(&bx).then_with(|| ay.cmp(&by))
        });
        for (hi, (at, mouth_dia, grid_bounds)) in g.holes.into_iter().enumerate() {
            entries.push(HoleTableEntry {
                tag: format!("{series}{}", hi + 1),
                view: v.name.clone(),
                x: at[0] - lo[0],
                y: at[1] - lo[1],
                size: g.spec.clone(),
                wall: g.wall.clone(),
                at,
                mouth_dia,
                grid_bounds,
            });
        }
    }
    (Some(v.name.clone()), entries)
}

/// Ray from `origin` toward `target`, clipped so it stops `pad` millimetres outside `bx`.
fn clip_before_box(origin: P, target: P, bx: (P, P), pad: f64) -> Option<P> {
    let lo = [bx.0[0] - pad, bx.0[1] - pad];
    let hi = [bx.1[0] + pad, bx.1[1] + pad];
    let d = sub(target, origin);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for k in 0..2 {
        if d[k].abs() < 1e-12 {
            if origin[k] < lo[k] || origin[k] > hi[k] {
                return None;
            }
        } else {
            let (u, v) = ((lo[k] - origin[k]) / d[k], (hi[k] - origin[k]) / d[k]);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
            if t0 > t1 {
                return None;
            }
        }
    }
    (t0 > 0.0 && t0 <= 1.0).then(|| add(origin, mul(d, t0)))
}

/// Quarter-circle filled wedge from `a0` to `a1` (radians on paper, y down).
fn quadrant_wedge(c: P, r: f64, a0: f64, a1: f64) -> Vec<P> {
    let steps = 8;
    let mut pts = Vec::with_capacity(steps + 2);
    pts.push(c);
    for k in 0..=steps {
        let a = a0 + (a1 - a0) * k as f64 / steps as f64;
        pts.push(polar(c, r, a));
    }
    pts
}

/// Direction out of view `rect` from sheet point `p` toward its nearest edge, leaning up-right.
fn aim_out_view((lo, hi): (P, P), p: P) -> P {
    let out = [(p[0] - lo[0], [-1.0, -0.5]), (hi[0] - p[0], [1.0, -0.5]), (p[1] - lo[1], [0.5, -1.0]), (hi[1] - p[1], [0.5, 1.0])];
    unit(out.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1)
}

impl Composer {
    /// Mark the `(0, 0)` datum origin at the lower-left corner of the hole-table view with a
    /// classic ASME Y14.5 bullseye target and a collision-free `(0,0)` callout.
    pub(super) fn datum_origin(&mut self, v: &Placed) {
        let origin_s = v.at([v.view.lo[0], v.view.lo[1]]);
        let r = 1.4;
        self.sheet.stroke(Prim::Circle { c: origin_s, r }, Layer::Dimension);
        // Classic filled opposite quadrants (top-right and bottom-left on paper, y down).
        self.sheet.items.push(Item::Fill { pts: quadrant_wedge(origin_s, r, -FRAC_PI_2, 0.0), layer: Layer::Dimension });
        self.sheet.items.push(Item::Fill { pts: quadrant_wedge(origin_s, r, FRAC_PI_2, PI), layer: Layer::Dimension });
        let target_box = ([origin_s[0] - r - 0.4, origin_s[1] - r - 0.4], [origin_s[0] + r + 0.4, origin_s[1] + r + 0.4]);
        self.taken.push(target_box);
        self.no_cross.push(target_box);

        // Place `(0,0)` outside the corner without crossing existing dimensions or lettering.
        let label = "(0,0)";
        let h = super::H_DIM;
        let tw = text::width(label, h);
        // Sheet angles (y down): 135 deg = down-left, 90 = straight down, 180 = straight left.
        let angles_deg: [f64; 11] = [135.0, 115.0, 155.0, 95.0, 175.0, 75.0, 200.0, 55.0, 225.0, -135.0, -45.0];
        let dists: [f64; 6] = [5.5, 7.5, 10.0, 13.0, 16.5, 21.0];
        'outer: for allow_dim_cross in [false, true] {
            for &d in &dists {
                for &deg in &angles_deg {
                    let a = deg.to_radians();
                    let dir = [a.cos(), a.sin()];
                    let cx = origin_s[0] + dir[0] * (d + 0.5 * tw);
                    let cy = origin_s[1] + dir[1] * (d + 0.5 * h);
                    let baseline = [cx, cy + 0.5 * h];
                    let bx = Sheet::text_box(baseline, h, label, Anchor::Middle);
                    if !self.fits(bx, 0.8) {
                        continue;
                    }
                    if self.dim_lines.iter().any(|&(p, q)| segment_hits_box(p, q, bx, 0.4)) {
                        continue;
                    }
                    let tip = add(origin_s, mul(dir, r));
                    let Some(end) = clip_before_box(tip, [cx, cy], bx, 0.7) else { continue };
                    if dist(tip, end) < 0.8 {
                        continue;
                    }
                    if self.no_cross.iter().any(|b| !overlap(*b, target_box, 0.0) && segment_hits_box(tip, end, *b, 0.4)) {
                        continue;
                    }
                    if !allow_dim_cross && self.dim_lines.iter().any(|&(p, q)| segments_cross(tip, end, p, q)) {
                        continue;
                    }
                    self.sheet.line(tip, end, Layer::Dimension);
                    self.sheet.text(baseline, h, label, Anchor::Middle, Layer::Dimension);
                    self.take_line(tip, end);
                    self.leaders.push((tip, end));
                    self.taken.push(bx);
                    self.no_cross.push(bx);
                    break 'outer;
                }
            }
        }
    }

    /// Place the `TAG | X | Y | SIZE` hole coordinate table in free sheet space, automatically
    /// wrapping into side-by-side column blocks when a single column would be too tall.
    pub(super) fn place_hole_table(&mut self, view_name: &str, entries: &[HoleTableEntry]) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let wall = entries.iter().any(|e| e.wall.is_some());
        let rows: Vec<_> = entries
            .iter()
            .map(|e| [e.tag.clone(), self.figures(&number(e.x, 2)), self.figures(&number(e.y, 2)), self.figures(&e.size), self.figures(e.wall.as_deref().unwrap_or("-"))])
            .collect();
        let from = format!("FROM {}", view_name.to_uppercase());
        let headers = ["TAG", "X", "Y", "SIZE", &from];
        let headers = &headers[..if wall { 5 } else { 4 }];
        let key_full = format!("HOLE TABLE   /   {} VIEW   /   DATUM (0, 0) LOWER LEFT (MM)", view_name.to_uppercase());
        let key_short = format!("HOLE TABLE / {} / DATUM (0,0) MM", view_name.to_uppercase());

        let h = super::H_DIM;
        let row_h = 2.0 * h;
        let mut col_w = [0.0_f64; 5];
        for (j, hdr) in headers.iter().enumerate() {
            col_w[j] = text::width(hdr, h) + 1.6 * h;
        }
        for r in &rows {
            for (j, cell) in r.iter().take(headers.len()).enumerate() {
                col_w[j] = col_w[j].max(text::width(cell, h) + 1.6 * h);
            }
        }
        let block_w: f64 = col_w.iter().sum();

        let mut prev_per_col = usize::MAX;
        for ncols in 1..=6usize {
            let per_col = rows.len().div_ceil(ncols);
            if per_col == prev_per_col {
                continue;
            }
            prev_per_col = per_col;

            let raw_w = block_w * ncols as f64;
            let key = if text::width(&key_full, h) + 1.6 * h <= raw_w.max(95.0) { &key_full } else { &key_short };
            let total_w = raw_w.max(text::width(key, h) + 1.6 * h);
            let total_h = row_h * (2 + per_col) as f64;
            let Some([x, y]) = self.table_spot([total_w, total_h]) else {
                continue;
            };

            // Distribute any extra width evenly to each block's SIZE column so dividers align.
            let extra_per_block = (total_w - raw_w) / ncols as f64;
            let mut adj_w = col_w;
            adj_w[3] += extra_per_block;
            let adj_block_w = block_w + extra_per_block;

            let bounds = ([x, y], [x + total_w, y + total_h]);
            self.taken.push(bounds);
            self.no_cross.push(bounds);

            let s = &mut self.sheet;
            s.rect(bounds.0, bounds.1, Layer::Border);
            // Key banner row.
            s.text([x + 0.5 * total_w, y + 0.75 * row_h], h, key, Anchor::Middle, Layer::Text);
            let hdr_top = y + row_h;
            let data_top = hdr_top + row_h;
            s.line([x, hdr_top], [x + total_w, hdr_top], Layer::Border);
            s.line([x, data_top], [x + total_w, data_top], Layer::Border);

            // Horizontal row dividers across the data body.
            for r_idx in 1..per_col {
                let ry = data_top + row_h * r_idx as f64;
                s.line([x, ry], [x + total_w, ry], Layer::Dimension);
            }

            // Draw each column block.
            for blk in 0..ncols {
                let bx0 = x + adj_block_w * blk as f64;
                if blk > 0 {
                    s.line([bx0, hdr_top], [bx0, y + total_h], Layer::Border);
                }
                let mut cx = bx0;
                for (j, hdr) in headers.iter().enumerate() {
                    if j > 0 {
                        s.line([cx, hdr_top], [cx, y + total_h], Layer::Dimension);
                    }
                    s.text([cx + 0.5 * adj_w[j], hdr_top + 0.75 * row_h], h, *hdr, Anchor::Middle, Layer::Text);
                    cx += adj_w[j];
                }
                for r_idx in 0..per_col {
                    let idx = blk * per_col + r_idx;
                    let Some(cells) = rows.get(idx) else { break };
                    let ry = data_top + row_h * r_idx as f64;
                    let mut cx = bx0;
                    for (j, cell) in cells.iter().take(headers.len()).enumerate() {
                        if j == 3 {
                            // Left-align SIZE for clean scanning.
                            s.text([cx + 0.7 * h, ry + 0.75 * row_h], h, cell.as_str(), Anchor::Start, Layer::Text);
                        } else {
                            s.text([cx + 0.5 * adj_w[j], ry + 0.75 * row_h], h, cell.as_str(), Anchor::Middle, Layer::Text);
                        }
                        cx += adj_w[j];
                    }
                }
            }
            return Ok(());
        }
        Err("No room for the hole table. Use a larger sheet or omit the detail view with --no-detail.".into())
    }

    /// Anchor crisp `A1, A2, B1...` datum tags to every hole (and perforation grid frame) in
    /// `entries` on view `v` with zero overlapping text and zero leader lines crossing lettering.
    /// `all_holes` lists every physical hole rim `(centre_model, mouth_dia_model)` on `v` so tags
    /// also stay strictly clear of every hole inside a grouped perforation grid.
    pub(super) fn place_hole_tags(&mut self, v: &Placed, entries: &[HoleTableEntry], all_holes: &[(P, f64)], s: f64) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let tag_h = 1.8;
        let v_rect = v.rect();
        let holes_s: Vec<(P, f64)> = entries.iter().map(|e| (v.at(e.at), 0.5 * e.mouth_dia * s)).collect();
        let all_holes_s: Vec<(P, f64)> = all_holes.iter().map(|&(at, dia)| (v.at(at), 0.5 * dia * s)).collect();

        // Boxes outside the primary view (other views, title block, tables, notes, overall dims).
        let other_taken: Vec<(P, P)> = self.taken.iter().copied().filter(|t| !(dist(t.0, v_rect.0) < 1e-6 && dist(t.1, v_rect.1) < 1e-6)).collect();

        // Nearest-neighbor rim clearance and local outward repulsion vector for each hole.
        let mut nn_gap = vec![f64::INFINITY; holes_s.len()];
        let mut aims = vec![[0.0, 0.0]; holes_s.len()];
        for i in 0..holes_s.len() {
            let (ci, ri) = holes_s[i];
            let mut rep = [0.0, 0.0];
            for (j, &(cj, rj)) in holes_s.iter().enumerate() {
                if i == j {
                    continue;
                }
                let d = dist(ci, cj);
                nn_gap[i] = nn_gap[i].min(d - ri - rj);
                if d > 1e-6 && d < 18.0 {
                    let w = 1.0 / d.max(0.5);
                    let u = mul(sub(ci, cj), 1.0 / d);
                    rep = add(rep, mul(u, w));
                }
            }
            aims[i] = if rep[0].hypot(rep[1]) > 1e-4 { unit(rep) } else { aim_out_view(v_rect, ci) };
        }

        // Place sparse holes first (they sit cleanly right next to their rims), then cluster
        // holes ordered from perimeter inward so outer holes claim short radial exits first.
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by(|&a, &b| {
            let sa = nn_gap[a] >= 3.2;
            let sb = nn_gap[b] >= 3.2;
            sb.cmp(&sa).then_with(|| edge_dist(v_rect, holes_s[a].0).total_cmp(&edge_dist(v_rect, holes_s[b].0)))
        });

        let mut tag_boxes: Vec<(P, P)> = Vec::with_capacity(entries.len());
        let mut tag_leaders: Vec<(P, P)> = Vec::with_capacity(entries.len());
        let (flo, fhi) = self.frame;

        let in_frame = |b: (P, P)| b.0[0] >= flo[0] + 2.0 && b.1[0] <= fhi[0] - 2.0 && b.0[1] >= flo[1] + 2.0 && b.1[1] <= fhi[1] - 2.0;

        // Collect sheet-space geometry of `v`'s visible/hidden edges (lines, sampled arcs, and
        // circles), bend/section lines, centre marks, and any Detail B crop circle on `v`, so tags
        // never straddle boss rings, plate outlines, rounded corners, centre ticks, or crops.
        let mut view_lines: Vec<(P, P)> = Vec::new();
        let mut view_circles: Vec<(P, f64)> = Vec::new();
        for c in &v.view.curves {
            match &c.prim {
                Prim::Line { a, b } => view_lines.push((v.at(*a), v.at(*b))),
                Prim::Circle { c: cc, r: cr } => view_circles.push((v.at(*cc), cr * v.scale)),
                Prim::Arc { c: ac, r: ar, a0, a1 } => {
                    let steps = (((a1 - a0).abs() * ar * v.scale / 1.5).ceil() as usize).clamp(6, 32);
                    let mut prev = v.at(polar(*ac, *ar, *a0));
                    for k in 1..=steps {
                        let a = a0 + (a1 - a0) * k as f64 / steps as f64;
                        let cur = v.at(polar(*ac, *ar, a));
                        view_lines.push((prev, cur));
                        prev = cur;
                    }
                }
                Prim::Poly { pts, closed } => {
                    for w in pts.windows(2) {
                        view_lines.push((v.at(w[0]), v.at(w[1])));
                    }
                    if *closed && pts.len() >= 2 {
                        view_lines.push((v.at(*pts.last().unwrap()), v.at(pts[0])));
                    }
                }
            }
        }
        let mut bend_lines: Vec<(P, P)> = Vec::new();
        let mut centre_lines: Vec<(P, P)> = Vec::new();
        let mut crop_circles: Vec<(P, f64)> = Vec::new();
        for item in &self.sheet.items {
            match item {
                Item::Stroke { prim, layer: Layer::Bend | Layer::Section } | Item::Dashed { whole: prim, layer: Layer::Bend | Layer::Section, .. } => match prim {
                    Prim::Line { a, b } => bend_lines.push((*a, *b)),
                    Prim::Poly { pts, .. } => {
                        for w in pts.windows(2) {
                            bend_lines.push((w[0], w[1]));
                        }
                    }
                    _ => {}
                },
                Item::Stroke { prim, layer: Layer::Center } | Item::Dashed { whole: prim, layer: Layer::Center, .. } => {
                    if let Prim::Line { a, b } = prim {
                        centre_lines.push((*a, *b));
                    }
                }
                // Detail B crop circle on the parent view (exclude the tiny 1.4 mm datum target).
                Item::Stroke { prim: Prim::Circle { c, r }, layer: Layer::Dimension }
                    if *r > 2.0 && c[0] >= v_rect.0[0] - *r && c[0] <= v_rect.1[0] + *r && c[1] >= v_rect.0[1] - *r && c[1] <= v_rect.1[1] + *r =>
                {
                    crop_circles.push((*c, *r));
                }
                _ => {}
            }
        }

        let box_hits_circle = |b: (P, P), c: P, r: f64, pad: f64| -> bool {
            let qx = c[0].clamp(b.0[0], b.1[0]);
            let qy = c[1].clamp(b.0[1], b.1[1]);
            dist([qx, qy], c) < r + pad
        };

        let box_hits_ring = |b: (P, P), c: P, r: f64, pad: f64| -> bool {
            // Check whether circle outline of radius `r` comes within `pad` of box `b`.
            let qx = c[0].clamp(b.0[0], b.1[0]);
            let qy = c[1].clamp(b.0[1], b.1[1]);
            let d_min = dist([qx, qy], c);
            let corners = [b.0, [b.1[0], b.0[1]], b.1, [b.0[0], b.1[1]]];
            let d_max = corners.iter().map(|&p| dist(p, c)).fold(0.0_f64, f64::max);
            d_min <= r + pad && d_max >= (r - pad).max(0.0)
        };

        let box_hits_curves = |b: (P, P)| -> bool {
            if bend_lines.iter().any(|&(p, q)| segment_hits_box(p, q, b, 0.5)) {
                return true;
            }
            if crop_circles.iter().any(|&(c, r)| box_hits_ring(b, c, r, 0.55)) {
                return true;
            }
            if centre_lines.iter().any(|&(p, q)| segment_hits_box(p, q, b, 0.35)) {
                return true;
            }
            if view_lines.iter().any(|&(p, q)| segment_hits_box(p, q, b, 0.5)) {
                return true;
            }
            view_circles.iter().any(|&(c, r)| box_hits_ring(b, c, r, 0.5))
        };

        let coarse_angles: [f64; 24] =
            [0.0, 15.0, -15.0, 30.0, -30.0, 45.0, -45.0, 60.0, -60.0, 75.0, -75.0, 90.0, -90.0, 105.0, -105.0, 120.0, -120.0, 135.0, -135.0, 150.0, -150.0, 165.0, -165.0, 180.0];
        let reaches: [f64; 19] = [2.8, 4.2, 5.8, 7.8, 10.2, 13.2, 16.8, 21.0, 26.0, 32.0, 39.0, 47.0, 56.0, 66.0, 78.0, 92.0, 108.0, 126.0, 146.0];

        for &idx in &order {
            let entry = &entries[idx];
            let (centre, r) = holes_s[idx];
            let aim = aims[idx];
            let tw = text::width(&entry.tag, tag_h);

            let box_clear = |this: &Composer, bx: (P, P), tag_boxes: &[(P, P)], tag_leaders: &[(P, P)]| -> bool {
                if !in_frame(bx) {
                    return false;
                }
                if other_taken.iter().any(|t| overlap(*t, bx, 0.6)) || this.no_cross.iter().any(|t| overlap(*t, bx, 0.6)) || tag_boxes.iter().any(|t| overlap(*t, bx, 0.5)) {
                    return false;
                }
                // Never let a tag box sit over any dimension/leader segment (keeps lettering 100% clear).
                if this.dim_lines.iter().any(|&(p, q)| segment_hits_box(p, q, bx, 0.4))
                    || this.leaders.iter().any(|&(p, q)| segment_hits_box(p, q, bx, 0.4))
                    || tag_leaders.iter().any(|&(p, q)| segment_hits_box(p, q, bx, 0.4))
                {
                    return false;
                }
                if all_holes_s.iter().any(|&(hc, hr)| box_hits_circle(bx, hc, hr, 0.55)) {
                    return false;
                }
                if box_hits_curves(bx) {
                    return false;
                }
                true
            };

            let tag_box_at = |way: P, gap_from_rim: f64| -> (P, P, (P, P)) {
                // Place box so its closest corner/edge sits `gap_from_rim` beyond the rim along `way`.
                let half_proj = 0.5 * tw * way[0].abs() + 0.5 * tag_h * way[1].abs();
                let center = add(centre, mul(way, r + gap_from_rim + half_proj));
                let baseline = [center[0], center[1] + 0.5 * tag_h];
                let bx = Sheet::text_box(baseline, tag_h, &entry.tag, Anchor::Middle);
                (center, baseline, bx)
            };

            // Perforation grid entry: anchor a single crisp tag to the outer perimeter of the
            // grid's centre-line boundary frame so it clearly labels the entire grille.
            if let Some((glo, ghi)) = entry.grid_bounds {
                let pad_m = 0.5 * entry.mouth_dia + 0.8 / s;
                let a = v.at([glo[0] - pad_m, ghi[1] + pad_m]);
                let b = v.at([ghi[0] + pad_m, glo[1] - pad_m]);
                let anchors: [(P, P); 8] = [
                    ([b[0], a[1]], unit([1.0, -1.0])),
                    ([a[0], a[1]], unit([-1.0, -1.0])),
                    ([b[0], b[1]], unit([1.0, 1.0])),
                    ([a[0], b[1]], unit([-1.0, 1.0])),
                    ([0.5 * (a[0] + b[0]), a[1]], [0.0, -1.0]),
                    ([0.5 * (a[0] + b[0]), b[1]], [0.0, 1.0]),
                    ([b[0], 0.5 * (a[1] + b[1])], [1.0, 0.0]),
                    ([a[0], 0.5 * (a[1] + b[1])], [-1.0, 0.0]),
                ];
                let mut placed_grid = false;
                'grid_place: for strict_dim in [true, false] {
                    for &reach in &reaches {
                        for &(tip, base_dir) in &anchors {
                            for &deg in &[0.0_f64, 25.0, -25.0, 50.0, -50.0] {
                                let way = turned(base_dir, deg);
                                let half_proj = 0.5 * tw * way[0].abs() + 0.5 * tag_h * way[1].abs();
                                let bc = add(tip, mul(way, reach + half_proj));
                                let baseline = [bc[0], bc[1] + 0.5 * tag_h];
                                let bx = Sheet::text_box(baseline, tag_h, &entry.tag, Anchor::Middle);
                                if !box_clear(self, bx, &tag_boxes, &tag_leaders) {
                                    continue;
                                }
                                let Some(end) = clip_before_box(tip, bc, bx, 0.7) else { continue };
                                if dist(tip, end) < 0.8 {
                                    continue;
                                }
                                if self.no_cross.iter().any(|b| segment_hits_box(tip, end, *b, 0.4)) || tag_boxes.iter().any(|b| segment_hits_box(tip, end, *b, 0.4)) {
                                    continue;
                                }
                                if self.leaders.iter().any(|&(p, q)| segments_cross(tip, end, p, q)) {
                                    continue;
                                }
                                if strict_dim && self.dim_lines.iter().any(|&(p, q)| segments_cross(tip, end, p, q)) {
                                    continue;
                                }
                                if all_holes_s.iter().any(|&(hc, hr)| Prim::Line { a: tip, b: end }.distance(hc) < hr + 0.3) {
                                    continue;
                                }
                                self.sheet.line(tip, end, Layer::Dimension);
                                self.sheet.dot(tip, 0.35, Layer::Dimension);
                                self.sheet.text(baseline, tag_h, &entry.tag, Anchor::Middle, Layer::Dimension);
                                tag_boxes.push(bx);
                                tag_leaders.push((tip, end));
                                self.taken.push(bx);
                                self.no_cross.push(bx);
                                self.leaders.push((tip, end));
                                self.take_line(tip, end);
                                placed_grid = true;
                                break 'grid_place;
                            }
                        }
                    }
                }
                if !placed_grid {
                    return Err(format!("No room for hole table tag '{}' on view '{}'. Use a larger sheet or --no-detail.", entry.tag, v.name));
                }
                continue;
            }

            // Pass 1: direct adjacent tag (no leader needed) for well-separated holes, strictly
            // staying off boss circles, plate edges, hidden edges, centre marks, bend lines, and
            // Detail B crop circles.
            let mut placed = false;
            if nn_gap[idx] >= 3.2 {
                'direct: for &gap in &[1.1_f64, 1.8] {
                    for &deg in &[0.0_f64, 45.0, -45.0, 90.0, -90.0, 135.0, -135.0, 180.0, 22.5, -22.5, 67.5, -67.5, 112.5, -112.5, 157.5, -157.5] {
                        let way = turned(aim, deg);
                        let (bc, baseline, bx) = tag_box_at(way, gap);
                        if !box_clear(self, bx, &tag_boxes, &tag_leaders) {
                            continue;
                        }
                        // Unambiguous: strictly closer to this hole than to any other hole.
                        let own_d = dist(bc, centre);
                        let nearest_other = all_holes_s.iter().filter(|&&(cj, _)| dist(cj, centre) > 1e-4).map(|&(cj, _)| dist(bc, cj)).fold(f64::INFINITY, f64::min);
                        if nearest_other < own_d + 1.5 {
                            continue;
                        }
                        self.sheet.text(baseline, tag_h, &entry.tag, Anchor::Middle, Layer::Dimension);
                        tag_boxes.push(bx);
                        self.taken.push(bx);
                        self.no_cross.push(bx);
                        placed = true;
                        break 'direct;
                    }
                }
            }
            if placed {
                continue;
            }

            // Never run a tag leader through another hole or a leader. If the
            // pattern is too dense at this scale, let the drawing try a larger sheet.
            'place: for (strict_dim, fine) in [(true, false), (false, false), (false, true)] {
                for &reach in &reaches {
                    let angle_iter: Vec<f64> =
                        if fine { (0..72).map(|k| if k % 2 == 0 { (k / 2) as f64 * 5.0 } else { -((k / 2 + 1) as f64 * 5.0) }).collect() } else { coarse_angles.to_vec() };
                    for deg in angle_iter {
                        let way = turned(aim, deg);
                        let tip = add(centre, mul(way, r));
                        let (bc, baseline, bx) = tag_box_at(way, reach);
                        if !box_clear(self, bx, &tag_boxes, &tag_leaders) {
                            continue;
                        }
                        let Some(end) = clip_before_box(tip, bc, bx, 0.7) else { continue };
                        if dist(tip, end) < 0.8 {
                            continue;
                        }
                        // Leader MUST NEVER cross any text or framed block (including earlier tags).
                        if self.no_cross.iter().any(|b| segment_hits_box(tip, end, *b, 0.4)) || tag_boxes.iter().any(|b| segment_hits_box(tip, end, *b, 0.4)) {
                            continue;
                        }
                        if self.leaders.iter().any(|&(p, q)| segments_cross(tip, end, p, q)) {
                            continue;
                        }
                        if strict_dim && self.dim_lines.iter().any(|&(p, q)| segments_cross(tip, end, p, q)) {
                            continue;
                        }
                        if all_holes_s.iter().any(|&(hc, hr)| dist(hc, centre) > 1e-4 && Prim::Line { a: tip, b: end }.distance(hc) < hr + 0.3) {
                            continue;
                        }
                        self.sheet.line(tip, end, Layer::Dimension);
                        self.sheet.dot(tip, 0.35, Layer::Dimension);
                        self.sheet.text(baseline, tag_h, &entry.tag, Anchor::Middle, Layer::Dimension);
                        tag_boxes.push(bx);
                        tag_leaders.push((tip, end));
                        self.taken.push(bx);
                        self.no_cross.push(bx);
                        self.leaders.push((tip, end));
                        self.take_line(tip, end);
                        placed = true;
                        break 'place;
                    }
                }
            }

            if !placed {
                return Err(format!("No room for hole table tag '{}' on view '{}'. Use a larger sheet or --no-detail.", entry.tag, v.name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_labels_follow_asme_alphabet_sequence() {
        assert_eq!(series_label(0), "A");
        assert_eq!(series_label(1), "B");
        assert_eq!(series_label(25), "Z");
        assert_eq!(series_label(26), "AA");
        assert_eq!(series_label(27), "AB");
    }

    #[test]
    fn clip_before_box_stops_cleanly_outside_text_pad() {
        let bx = ([10.0, 20.0], [16.0, 22.0]);
        let end = clip_before_box([0.0, 21.0], [13.0, 21.0], bx, 0.7).unwrap();
        assert!((end[0] - 9.3).abs() < 1e-9 && (end[1] - 21.0).abs() < 1e-9, "{end:?}");
    }
}
