use std::collections::HashSet;

use crate::backend::Rgba;

pub const MAX_STROKES: usize = 32;
pub const MAX_POINTS_PER_STROKE: usize = 256;
pub const MAX_TOTAL_POINTS: usize = 1024;
const MIN_STEP: f32 = 0.008;
const MIN_ARROW_LEN: f32 = 0.015;
const ARROW_HEAD_LEN: f32 = 0.018;
const MAX_HITS_PER_STROKE: usize = 5;
const MAX_PICK_SAMPLES: usize = 5;
const MAX_SUMMARY_PARTS: usize = 6;
const MAX_COORD_ABS: f32 = 100.0;
const COMPOSITE_BAND_H: usize = 64;

pub const INK_RGBA: [u8; 4] = [240, 82, 72, 245];
pub const HALO_RGBA: [u8; 4] = [12, 13, 15, 115];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkupTool {
    #[default]
    Pen,
    Arrow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkupHit {
    pub part_id: String,
    pub name: String,
    pub subsystem: String,
    pub point: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkupStroke {
    pub tool: MarkupTool,
    pub points: Vec<[f32; 2]>,
    pub hits: Vec<MarkupHit>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Markup {
    pub active: bool,
    pub tool: MarkupTool,
    pub strokes: Vec<MarkupStroke>,
    pub current: Option<MarkupStroke>,
}

pub fn to_markup_coord(x: f32, y: f32, size: (u32, u32)) -> Option<[f32; 2]> {
    if !x.is_finite() || !y.is_finite() || size.0 == 0 || size.1 == 0 {
        return None;
    }
    let w = size.0 as f32;
    let h = size.1 as f32;
    let nx = (x - 0.5 * w) / h;
    let ny = (y - 0.5 * h) / h;
    if !nx.is_finite() || !ny.is_finite() || nx.abs() > MAX_COORD_ABS || ny.abs() > MAX_COORD_ABS {
        return None;
    }
    Some([nx, ny])
}

pub fn from_markup_coord(pt: [f32; 2], width: f32, height: f32) -> (f32, f32) {
    (0.5 * width + pt[0] * height, 0.5 * height + pt[1] * height)
}

pub fn stroke_width_px(height: f32) -> f32 {
    (height * 0.0042).clamp(2.5, 6.0)
}

pub fn arrow_wings_norm(start: [f32; 2], end: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
    if !start[0].is_finite() || !start[1].is_finite() || !end[0].is_finite() || !end[1].is_finite() {
        return None;
    }
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let len = dx.hypot(dy);
    if !len.is_finite() || len < MIN_ARROW_LEN {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let head = ARROW_HEAD_LEN.min(len * 0.45);
    let back = head * 0.88;
    let spread = head * 0.47;
    let base_x = end[0] - ux * back;
    let base_y = end[1] - uy * back;
    Some(([base_x + px * spread, base_y + py * spread], [base_x - px * spread, base_y - py * spread]))
}

#[derive(Clone, Copy)]
struct Capsule {
    a: (f32, f32),
    b: (f32, f32),
    r: f32,
}

impl Markup {
    pub fn has_strokes(&self) -> bool {
        !self.strokes.is_empty()
    }

    pub fn is_drawing(&self) -> bool {
        self.current.is_some()
    }

    pub fn total_points(&self) -> usize {
        self.strokes.iter().map(|s| s.points.len()).sum()
    }

    pub fn all_strokes(&self) -> impl Iterator<Item = &MarkupStroke> {
        self.strokes.iter().chain(self.current.iter())
    }

    pub fn begin(&mut self, x: f32, y: f32, size: (u32, u32)) -> bool {
        let Some(pt) = to_markup_coord(x, y, size) else { return false };
        self.current = Some(MarkupStroke { tool: self.tool, points: vec![pt], hits: Vec::new() });
        true
    }

    pub fn extend(&mut self, x: f32, y: f32, size: (u32, u32)) -> bool {
        let Some(pt) = to_markup_coord(x, y, size) else { return false };
        let Some(stroke) = self.current.as_mut() else { return false };
        match stroke.tool {
            MarkupTool::Pen => {
                if stroke.points.len() >= MAX_POINTS_PER_STROKE {
                    return false;
                }
                if let Some(&last) = stroke.points.last()
                    && (pt[0] - last[0]).hypot(pt[1] - last[1]) < MIN_STEP
                {
                    return false;
                }
                stroke.points.push(pt);
                true
            }
            MarkupTool::Arrow => {
                if stroke.points.len() == 1 {
                    stroke.points.push(pt);
                } else if let Some(end) = stroke.points.last_mut() {
                    *end = pt;
                }
                true
            }
        }
    }

    pub fn finish(&mut self, size: (u32, u32), mut pick: impl FnMut(f32, f32) -> Option<MarkupHit>) -> bool {
        let Some(mut stroke) = self.current.take() else { return false };
        if stroke.points.is_empty() {
            return false;
        }
        let mut seen = HashSet::new();
        for (px, py) in sample_pick_coords(&stroke, size).into_iter().take(MAX_PICK_SAMPLES) {
            if stroke.hits.len() >= MAX_HITS_PER_STROKE {
                break;
            }
            if let Some(hit) = pick(px, py)
                && seen.insert(hit.part_id.clone())
            {
                stroke.hits.push(hit);
                if stroke.tool == MarkupTool::Arrow {
                    break;
                }
            }
        }
        while self.strokes.len() >= MAX_STROKES || (!self.strokes.is_empty() && self.total_points() + stroke.points.len() > MAX_TOTAL_POINTS) {
            self.strokes.remove(0);
        }
        self.strokes.push(stroke);
        true
    }

    pub fn cancel_current(&mut self) -> bool {
        self.current.take().is_some()
    }

    pub fn undo(&mut self) -> bool {
        if self.current.take().is_some() {
            return true;
        }
        self.strokes.pop().is_some()
    }

    pub fn clear_strokes(&mut self) -> bool {
        let had = !self.strokes.is_empty() || self.current.is_some();
        self.strokes.clear();
        self.current = None;
        had
    }

    pub fn clear_all(&mut self) -> bool {
        let had = self.active || !self.strokes.is_empty() || self.current.is_some();
        self.active = false;
        self.strokes.clear();
        self.current = None;
        had
    }

    pub fn hit_part_names(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        let mut names = Vec::new();
        for s in &self.strokes {
            for h in &s.hits {
                if seen.insert(h.part_id.as_str()) {
                    names.push(h.name.as_str());
                }
            }
        }
        names
    }

    pub fn short_label(&self) -> String {
        let n = self.strokes.len();
        if n == 1 { "1 mark".into() } else { format!("{n} marks") }
    }

    pub fn context_summary(&self, markup_id: u64) -> Option<String> {
        if self.strokes.is_empty() {
            return None;
        }
        let n = self.strokes.len();
        let n_pen = self.strokes.iter().filter(|s| s.tool == MarkupTool::Pen).count();
        let n_arrow = n - n_pen;
        let kind_desc = match (n_pen, n_arrow) {
            (1, 0) => "1 freehand mark".to_string(),
            (p, 0) => format!("{p} freehand marks"),
            (0, 1) => "1 arrow".to_string(),
            (0, a) => format!("{a} arrows"),
            (p, a) => format!("{n} marks ({p} freehand, {a} {})", if a == 1 { "arrow" } else { "arrows" }),
        };
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        for s in &self.strokes {
            for h in &s.hits {
                if parts.len() >= MAX_SUMMARY_PARTS {
                    break;
                }
                if seen.insert(h.part_id.as_str()) {
                    parts.push(format!(
                        "\"{}\" at ({}, {}, {}) mm",
                        ink_agent::partner::sanitize_label(&h.part_id, false),
                        fmt_mm(h.point[0]),
                        fmt_mm(h.point[1]),
                        fmt_mm(h.point[2])
                    ));
                }
            }
        }
        let where_clause = if parts.is_empty() { "on the current 3D view".to_string() } else { format!("over {}", parts.join(", ")) };
        Some(format!(
            "[3D Markup attached (markup_id={markup_id}): {kind_desc} {where_clause}. Call viewer_snapshot with {{\"markup_id\": {markup_id}}} to see the exact annotated 3D view as drawn.]"
        ))
    }

    pub fn composite_onto(&self, rgba: &mut Rgba) {
        let src = (rgba.width, rgba.height);
        self.composite_onto_fitted(rgba, src);
    }

    pub fn composite_onto_fitted(&self, rgba: &mut Rgba, src_size: (u32, u32)) {
        let strokes: Vec<&MarkupStroke> = self.all_strokes().collect();
        if strokes.is_empty() || rgba.width == 0 || rgba.height == 0 || src_size.0 == 0 || src_size.1 == 0 {
            return;
        }
        let Ok(out_w) = usize::try_from(rgba.width) else { return };
        let Ok(out_h) = usize::try_from(rgba.height) else { return };
        let Some(expected) = out_w.checked_mul(out_h).and_then(|n| n.checked_mul(4)) else { return };
        if rgba.pixels.len() != expected {
            return;
        }

        let src_w = src_size.0 as f32;
        let src_h = src_size.1 as f32;
        let out_wf = out_w as f32;
        let out_hf = out_h as f32;
        let sx = out_wf / src_w;
        let sy = out_hf / src_h;
        let src_sw = stroke_width_px(src_h);
        let sw = (src_sw * sy.min(1.0)).clamp(2.0, 6.0);
        let half_w = sw * 0.5;
        let dot_r = sw * 0.85;
        let halo_pad = (sw * 0.45).clamp(1.0, 2.5);

        let to_out = |pt: [f32; 2]| -> Option<(f32, f32)> {
            if !pt[0].is_finite() || !pt[1].is_finite() || pt[0].abs() > MAX_COORD_ABS || pt[1].abs() > MAX_COORD_ABS {
                return None;
            }
            let (x, y) = from_markup_coord(pt, src_w, src_h);
            let ox = x * sx;
            let oy = y * sy;
            (ox.is_finite() && oy.is_finite()).then_some((ox, oy))
        };

        let mut prims: Vec<Capsule> = Vec::new();
        let mut push_clipped = |a: (f32, f32), b: (f32, f32), r: f32| {
            let exp = r + halo_pad + 2.0;
            if let Some((ca, cb)) = clip_segment_to_rect(a, b, -exp, -exp, out_wf + exp, out_hf + exp) {
                prims.push(Capsule { a: ca, b: cb, r });
            }
        };

        for stroke in strokes {
            match stroke.tool {
                MarkupTool::Pen => match stroke.points.as_slice() {
                    [] => {}
                    [only] => {
                        if let Some(p) = to_out(*only) {
                            push_clipped(p, p, dot_r);
                        }
                    }
                    pts => {
                        for pair in pts.windows(2) {
                            if let (Some(a), Some(b)) = (to_out(pair[0]), to_out(pair[1])) {
                                push_clipped(a, b, half_w);
                            }
                        }
                    }
                },
                MarkupTool::Arrow => match stroke.points.as_slice() {
                    [] => {}
                    [only] => {
                        if let Some(p) = to_out(*only) {
                            push_clipped(p, p, dot_r);
                        }
                    }
                    [start, .., end] => {
                        if let Some((n_left, n_right)) = arrow_wings_norm(*start, *end) {
                            if let (Some(oa), Some(ob), Some(ol), Some(or)) = (to_out(*start), to_out(*end), to_out(n_left), to_out(n_right)) {
                                push_clipped(oa, ob, half_w);
                                push_clipped(ob, ol, half_w);
                                push_clipped(ob, or, half_w);
                            }
                        } else if let Some(oa) = to_out(*start) {
                            push_clipped(oa, oa, dot_r);
                        }
                    }
                },
            }
        }
        if prims.is_empty() {
            return;
        }

        let mut min_x = out_wf;
        let mut min_y = out_hf;
        let mut max_x = 0.0f32;
        let mut max_y = 0.0f32;
        for &Capsule { a, b, r } in &prims {
            let exp = r + halo_pad + 2.0;
            min_x = min_x.min(a.0.min(b.0) - exp);
            min_y = min_y.min(a.1.min(b.1) - exp);
            max_x = max_x.max(a.0.max(b.0) + exp);
            max_y = max_y.max(a.1.max(b.1) + exp);
        }
        let x0 = clamp_usize(min_x.floor(), out_w);
        let y0 = clamp_usize(min_y.floor(), out_h);
        let x1 = clamp_usize(max_x.ceil(), out_w);
        let y1 = clamp_usize(max_y.ceil(), out_h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let bw = x1 - x0;
        let halo_a_max = HALO_RGBA[3] as f32 / 255.0;
        let ink_a_max = INK_RGBA[3] as f32 / 255.0;

        let Some(band_cap) = bw.checked_mul(COMPOSITE_BAND_H.min(y1 - y0)) else { return };
        let mut sd_buf = vec![f32::INFINITY; band_cap];

        let mut band_y0 = y0;
        while band_y0 < y1 {
            let band_y1 = (band_y0 + COMPOSITE_BAND_H).min(y1);
            let bh = band_y1 - band_y0;
            let buf_len = bw * bh;
            sd_buf[..buf_len].fill(f32::INFINITY);

            let band_top_f = band_y0 as f32;
            let band_bot_f = band_y1 as f32;
            let mut band_touched = false;

            for &Capsule { a, b, r } in &prims {
                let exp = r + halo_pad + 2.0;
                let seg_y_min = a.1.min(b.1) - exp;
                let seg_y_max = a.1.max(b.1) + exp;
                if seg_y_max < band_top_f || seg_y_min > band_bot_f {
                    continue;
                }
                let ly0 = clamp_usize(seg_y_min.floor(), band_y1).max(band_y0);
                let ly1 = clamp_usize(seg_y_max.ceil(), band_y1).max(ly0);
                if ly0 >= ly1 {
                    continue;
                }
                let dy = b.1 - a.1;
                let dx = b.0 - a.0;
                band_touched = true;

                for py in ly0..ly1 {
                    let fy = py as f32 + 0.5;
                    let (sx_lo_f, sx_hi_f) = if dy.abs() <= 1e-6 {
                        (a.0.min(b.0) - exp, a.0.max(b.0) + exp)
                    } else {
                        let t_a = ((fy - exp - a.1) / dy).clamp(0.0, 1.0);
                        let t_b = ((fy + exp - a.1) / dy).clamp(0.0, 1.0);
                        let xa = a.0 + t_a * dx;
                        let xb = a.0 + t_b * dx;
                        (xa.min(xb) - exp, xa.max(xb) + exp)
                    };
                    let lx0 = clamp_usize(sx_lo_f.floor(), x1).max(x0);
                    let lx1 = clamp_usize(sx_hi_f.ceil(), x1).max(lx0);
                    if lx0 >= lx1 {
                        continue;
                    }
                    let row = (py - band_y0) * bw;
                    for px in lx0..lx1 {
                        let fx = px as f32 + 0.5;
                        let sd = point_to_segment_dist((fx, fy), a, b) - r;
                        let idx = row + (px - x0);
                        if sd < sd_buf[idx] {
                            sd_buf[idx] = sd;
                        }
                    }
                }
            }

            if band_touched {
                for row_y in 0..bh {
                    let py = band_y0 + row_y;
                    let sd_row = row_y * bw;
                    let px_row = py * out_w;
                    for col_x in 0..bw {
                        let sd = sd_buf[sd_row + col_x];
                        if sd > halo_pad + 1.0 {
                            continue;
                        }
                        let idx = (px_row + x0 + col_x) * 4;
                        let halo_cov = smoothstep(halo_pad + 1.0, halo_pad - 0.5, sd);
                        if halo_cov > 0.0 {
                            blend_over(&mut rgba.pixels[idx..idx + 4], HALO_RGBA, halo_cov * halo_a_max);
                        }
                        let ink_cov = smoothstep(0.75, -0.75, sd);
                        if ink_cov > 0.0 {
                            blend_over(&mut rgba.pixels[idx..idx + 4], INK_RGBA, ink_cov * ink_a_max);
                        }
                    }
                }
            }

            band_y0 = band_y1;
        }
    }
}

pub fn sample_pick_coords(stroke: &MarkupStroke, size: (u32, u32)) -> Vec<(f32, f32)> {
    if stroke.points.is_empty() || size.0 == 0 || size.1 == 0 {
        return Vec::new();
    }
    let w = size.0 as f32;
    let h = size.1 as f32;
    let mut out = Vec::with_capacity(MAX_PICK_SAMPLES);
    let push_in_bounds = |out: &mut Vec<(f32, f32)>, (x, y): (f32, f32)| {
        if out.len() < MAX_PICK_SAMPLES && x.is_finite() && y.is_finite() && x >= 0.0 && x < w && y >= 0.0 && y < h {
            out.push((x, y));
        }
    };

    match stroke.tool {
        MarkupTool::Arrow => {
            let start_n = stroke.points[0];
            let end_n = *stroke.points.last().unwrap();
            let target_n = if stroke.points.len() >= 2 && arrow_wings_norm(start_n, end_n).is_some() { end_n } else { start_n };
            let target = from_markup_coord(target_n, w, h);
            push_in_bounds(&mut out, target);
            let r = (h * 0.008).clamp(4.0, 10.0);
            for (ox, oy) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                push_in_bounds(&mut out, (target.0 + ox, target.1 + oy));
            }
        }
        MarkupTool::Pen => {
            if stroke.points.len() == 1 {
                let p = from_markup_coord(stroke.points[0], w, h);
                push_in_bounds(&mut out, p);
                let r = (h * 0.006).clamp(3.0, 8.0);
                for (ox, oy) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                    push_in_bounds(&mut out, (p.0 + ox, p.1 + oy));
                }
                return out;
            }
            let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in &stroke.points {
                min_x = min_x.min(p[0]);
                max_x = max_x.max(p[0]);
                min_y = min_y.min(p[1]);
                max_y = max_y.max(p[1]);
            }
            let diag = (max_x - min_x).hypot(max_y - min_y);
            let first = stroke.points[0];
            let last = *stroke.points.last().unwrap();
            let end_gap = (last[0] - first[0]).hypot(last[1] - first[1]);
            if stroke.points.len() >= 4 && diag > 0.035 && end_gap <= diag * 0.45 {
                let center = [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)];
                if point_in_polygon(center, &stroke.points) {
                    push_in_bounds(&mut out, from_markup_coord(center, w, h));
                }
            }
            let remaining = MAX_PICK_SAMPLES.saturating_sub(out.len());
            let n = stroke.points.len();
            let samples = n.min(remaining);
            for i in 0..samples {
                let idx = if samples <= 1 { 0 } else { i * (n - 1) / (samples - 1) };
                push_in_bounds(&mut out, from_markup_coord(stroke.points[idx], w, h));
            }
        }
    }
    out
}

fn point_in_polygon(pt: [f32; 2], poly: &[[f32; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = (poly[i][0], poly[i][1]);
        let (xj, yj) = (poly[j][0], poly[j][1]);
        let intersects = ((yi > pt[1]) != (yj > pt[1])) && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn clip_segment_to_rect(a: (f32, f32), b: (f32, f32), x0: f32, y0: f32, x1: f32, y1: f32) -> Option<((f32, f32), (f32, f32))> {
    if !a.0.is_finite() || !a.1.is_finite() || !b.0.is_finite() || !b.1.is_finite() {
        return None;
    }
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [(-dx, a.0 - x0), (dx, x1 - a.0), (-dy, a.1 - y0), (dy, y1 - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return None;
                }
                t1 = t1.min(r);
            }
        }
    }
    Some(((a.0 + t0 * dx, a.1 + t0 * dy), (a.0 + t1 * dx, a.1 + t1 * dy)))
}

fn clamp_usize(v: f32, max: usize) -> usize {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= max as f32 {
        max
    } else {
        v as usize
    }
}

fn fmt_mm(v: f32) -> String {
    let s = format!("{v:.1}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn point_to_segment_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let wx = p.0 - a.0;
    let wy = p.1 - a.1;
    let len_sq = vx * vx + vy * vy;
    if len_sq <= 1e-12 {
        return wx.hypot(wy);
    }
    let t = ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0);
    let cx = a.0 + t * vx;
    let cy = a.1 + t * vy;
    (p.0 - cx).hypot(p.1 - cy)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn blend_over(dst: &mut [u8], src: [u8; 4], src_a: f32) {
    let a = src_a.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let dst_a = dst[3] as f32 / 255.0;
    let out_a = a + dst_a * inv;
    if out_a <= 1e-6 {
        return;
    }
    for c in 0..3 {
        let blended = (src[c] as f32 * a + dst[c] as f32 * dst_a * inv) / out_a;
        dst[c] = blended.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(w: u32, h: u32) -> Rgba {
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for px in pixels.as_chunks_mut::<4>().0 {
            *px = [30, 32, 36, 255];
        }
        Rgba { width: w, height: h, pixels }
    }

    #[test]
    fn markup_coords_stay_locked_across_horizontal_width_changes() {
        let pt = to_markup_coord(620.0, 350.0, (1000, 800)).unwrap();
        let (x, y) = from_markup_coord(pt, 1460.0, 800.0);
        assert!((x - 850.0).abs() < 1e-4, "x={x}");
        assert!((y - 350.0).abs() < 1e-4, "y={y}");
        let (sx, sy) = from_markup_coord(pt, 730.0, 400.0);
        assert!((sx - 425.0).abs() < 1e-4, "sx={sx}");
        assert!((sy - 175.0).abs() < 1e-4, "sy={sy}");
    }

    #[test]
    fn to_markup_coord_rejects_non_finite_extreme_and_zero_size() {
        assert_eq!(to_markup_coord(f32::NAN, 10.0, (800, 600)), None);
        assert_eq!(to_markup_coord(10.0, f32::INFINITY, (800, 600)), None);
        assert_eq!(to_markup_coord(1e9, 10.0, (800, 600)), None);
        assert_eq!(to_markup_coord(10.0, 10.0, (0, 600)), None);
        assert_eq!(to_markup_coord(10.0, 10.0, (800, 0)), None);
    }

    #[test]
    fn sampling_handles_convex_loops_concave_loops_open_lines_arrows_and_off_canvas() {
        let mut loop_m = Markup::default();
        loop_m.begin(460.0, 300.0, (800, 600));
        loop_m.extend(400.0, 360.0, (800, 600));
        loop_m.extend(340.0, 300.0, (800, 600));
        loop_m.extend(400.0, 240.0, (800, 600));
        loop_m.extend(455.0, 295.0, (800, 600));
        let coords = sample_pick_coords(loop_m.current.as_ref().unwrap(), (800, 600));
        assert!((coords[0].0 - 400.0).abs() < 4.0 && (coords[0].1 - 300.0).abs() < 4.0, "convex loop center sampled first: {coords:?}");
        assert!(coords.len() <= MAX_PICK_SAMPLES);

        let mut concave = Markup::default();
        concave.begin(200.0, 200.0, (800, 600));
        concave.extend(200.0, 400.0, (800, 600));
        concave.extend(400.0, 400.0, (800, 600));
        concave.extend(400.0, 360.0, (800, 600));
        concave.extend(240.0, 360.0, (800, 600));
        concave.extend(240.0, 200.0, (800, 600));
        concave.extend(202.0, 202.0, (800, 600));
        let ccoords = sample_pick_coords(concave.current.as_ref().unwrap(), (800, 600));
        assert!(ccoords.iter().all(|&(x, y)| (x - 300.0).hypot(y - 300.0) > 40.0), "concave loop must not sample exterior bbox center: {ccoords:?}");

        let mut short_a = Markup { tool: MarkupTool::Arrow, ..Default::default() };
        short_a.begin(400.0, 300.0, (800, 600));
        short_a.extend(406.0, 300.0, (800, 600));
        let s1 = sample_pick_coords(short_a.current.as_ref().unwrap(), (800, 600));
        let s2 = sample_pick_coords(short_a.current.as_ref().unwrap(), (1600, 1200));
        assert!((s1[0].0 - 400.0).abs() < 1.0 && (s2[0].0 - 800.0).abs() < 1.0, "dot-arrow picks start at both 1x and 2x DPI");

        let mut off = Markup::default();
        off.begin(-50.0, -50.0, (800, 600));
        assert!(sample_pick_coords(off.current.as_ref().unwrap(), (800, 600)).is_empty());
    }

    #[test]
    fn composite_draws_visible_redline_strokes_and_preserves_non_uniform_resize() {
        let mut m = Markup::default();
        m.begin(100.0, 100.0, (400, 400));
        m.extend(300.0, 100.0, (400, 400));
        m.finish((400, 400), |_, _| None);

        m.tool = MarkupTool::Arrow;
        m.begin(100.0, 300.0, (400, 400));
        m.extend(300.0, 200.0, (400, 400));
        m.finish((400, 400), |_, _| None);

        let mut img = blank(400, 400);
        m.composite_onto(&mut img);
        let i = (100 * 400 + 200) * 4;
        assert!(img.pixels[i] > 200 && img.pixels[i + 1] < 100 && img.pixels[i + 2] < 100);
        let c = (10 * 400 + 10) * 4;
        assert_eq!(&img.pixels[c..c + 4], &[30, 32, 36, 255]);
        let t = (200 * 400 + 300) * 4;
        assert!(img.pixels[t] > 200 && img.pixels[t + 1] < 100);

        let mut extreme = Markup::default();
        extreme.begin(90.5, 1.5, (101, 3));
        extreme.finish((101, 3), |_, _| None);
        let mut tiny = blank(10, 1);
        extreme.composite_onto_fitted(&mut tiny, (101, 3));
        assert!(tiny.pixels[8 * 4] > 200 && tiny.pixels[9 * 4] > 200, "mark must land around x=8.96 on 10x1: {:?}", tiny.pixels);
        assert_eq!(&tiny.pixels[0..4], &[30, 32, 36, 255]);
    }

    #[test]
    fn worst_case_full_capacity_zigzags_stay_bounded() {
        let mut m = Markup::default();
        for s in 0..8 {
            m.begin(10.0, 50.0 + s as f32 * 80.0, (1600, 900));
            for i in 1..MAX_POINTS_PER_STROKE {
                let x = if i % 2 == 0 { 10.0 } else { 1590.0 };
                let y = 50.0 + s as f32 * 80.0 + (i as f32) * 0.2;
                m.extend(x, y, (1600, 900));
            }
            m.finish((1600, 900), |_, _| None);
        }
        assert!(m.total_points() <= MAX_TOTAL_POINTS, "total vertices bounded: {}", m.total_points());
        let mut img = blank(1600, 900);
        m.composite_onto(&mut img);
        assert!(img.pixels.as_chunks::<4>().0.iter().any(|p| p[0] > 200 && p[1] < 100), "worst-case strokes must still composite visibly");
    }

    #[test]
    fn context_summary_names_stroke_kinds_escapes_labels_and_includes_markup_id() {
        let mut m = Markup::default();
        assert_eq!(m.context_summary(1), None);

        m.begin(100.0, 100.0, (400, 400));
        m.extend(180.0, 180.0, (400, 400));
        m.finish((400, 400), |_, _| {
            Some(MarkupHit { part_id: "root/arm/beam\"evil\n\u{2028}line".into(), name: "Beam".into(), subsystem: "arm".into(), point: [12.5, -4.0, 18.25] })
        });
        m.tool = MarkupTool::Arrow;
        m.begin(200.0, 200.0, (400, 400));
        m.extend(280.0, 260.0, (400, 400));
        m.finish((400, 400), |_, _| Some(MarkupHit { part_id: "root/arm/claw".into(), name: "Claw".into(), subsystem: "arm".into(), point: [0.0, 10.0, -0.0] }));
        let summary = m.context_summary(7).unwrap();
        assert!(summary.contains("markup_id=7"), "{summary}");
        assert!(summary.contains("2 marks (1 freehand, 1 arrow)"), "{summary}");
        assert!(summary.contains("\"root/arm/beam\\\"evilline\" at (12.5, -4, 18.2) mm"), "{summary}");
        assert!(!summary.contains('\n') && !summary.contains('\u{2028}'), "{summary}");
        assert!(summary.contains("{\"markup_id\": 7}"), "{summary}");
        assert_eq!(m.hit_part_names(), vec!["Beam", "Claw"]);
    }
}
