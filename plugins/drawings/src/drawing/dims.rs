//! Automatic feature dimensions for part drawings: radii/fillets (`R...`), chamfers
//! (`C...` or `depth × angle°`), and silhouette steps/shoulders (including cylindrical boss
//! diameters `Ø...`), all read from the exact traced geometry and placed collision-free.

mod angles;
mod radii;
mod walls;

use super::furniture::side_index;
use super::{Composer, Placed};
use crate::edges::NONE;
use crate::features::{Hole, RoundKind, same_size};
use crate::geom::*;
use crate::view::View;

/// Model axes shown by each orthographic view `(u_axis, v_axis)`:
/// front = (X, Z), top = (X, Y), right = (Y, Z).
pub(super) fn view_axes(name: &str) -> Option<(usize, usize)> {
    match name {
        "front" => Some((0, 2)),
        "top" => Some((0, 1)),
        "right" => Some((1, 2)),
        _ => None,
    }
}

/// A dimension of a view along its `axis` (0 x, 1 y) from `a` to `b`, from its edge either side:
/// `(feat_a, feat_b, edge_a, edge_b, outward)` above (or right of) the view, then below (or left of) it.
/// `feat_a` and `feat_b` sit on the actual silhouette at `a` and `b` so extension lines stay
/// visually grounded on stepped geometry instead of floating in empty air.
fn across(v: &Placed, axis: usize, a: f64, b: f64) -> [(P, P, P, P, P); 2] {
    let (lo, hi) = (v.view.lo, v.view.hi);
    let perp_axis = 1 - axis;
    let delta = 1.5 * v.view.scan.pitch[axis];
    let edge_span = |coord: f64| -> (f64, f64) {
        let mut s_lo = f64::INFINITY;
        let mut s_hi = f64::NEG_INFINITY;
        for c in [coord, coord - delta, coord + delta] {
            if let Some((l, h)) = silhouette_span(v, axis, c) {
                s_lo = s_lo.min(l);
                s_hi = s_hi.max(h);
            }
        }
        if s_lo <= s_hi { (s_lo.max(lo[perp_axis]), s_hi.min(hi[perp_axis])) } else { (lo[perp_axis], hi[perp_axis]) }
    };
    let (a_lo, a_hi) = edge_span(a);
    let (b_lo, b_hi) = edge_span(b);
    if axis == 0 {
        [(v.at([a, a_hi]), v.at([b, b_hi]), v.at([a, hi[1]]), v.at([b, hi[1]]), [0.0, -1.0]), (v.at([a, a_lo]), v.at([b, b_lo]), v.at([a, lo[1]]), v.at([b, lo[1]]), [0.0, 1.0])]
    } else {
        [(v.at([a_hi, a]), v.at([b_hi, b]), v.at([hi[0], a]), v.at([hi[0], b]), [1.0, 0.0]), (v.at([a_lo, a]), v.at([b_lo, b]), v.at([lo[0], a]), v.at([lo[0], b]), [-1.0, 0.0])]
    }
}

/// Whether a view has a visible line at least `least` long along its `axis` at `coord` (within `tol`).
fn has_line(view: &View, axis: usize, coord: f64, least: f64, tol: f64) -> bool {
    view.curves.iter().any(|k| k.visible && matches!(k.prim, Prim::Line { a, b } if dist(a, b) >= least && (a[axis] - coord).abs() <= tol && (b[axis] - coord).abs() <= tol))
}

/// Silhouette span `[min, max]` along `scan_axis` (0=x across row `y`, 1=y along col `x`)
/// from the view's exact ray scan grid.
fn silhouette_span(v: &Placed, const_axis: usize, coord: f64) -> Option<(f64, f64)> {
    let scan = &v.view.scan;
    let (nx, ny) = (scan.nx, scan.ny);
    if nx == 0 || ny == 0 {
        return None;
    }
    if const_axis == 1 {
        // Horizontal slice at y = coord -> scan x across row j.
        let j = ((coord - scan.origin[1]) / scan.pitch[1]).round() as isize;
        if j < 0 || j >= ny as isize {
            return None;
        }
        let row = j as usize * nx;
        let first = (0..nx).find(|&i| scan.seen[row + i] != NONE)?;
        let last = (0..nx).rev().find(|&i| scan.seen[row + i] != NONE)?;
        Some((scan.node(first, j as usize)[0], scan.node(last, j as usize)[0]))
    } else {
        // Vertical slice at x = coord -> scan y along column i.
        let i = ((coord - scan.origin[0]) / scan.pitch[0]).round() as isize;
        if i < 0 || i >= nx as isize {
            return None;
        }
        let col = i as usize;
        let first = (0..ny).find(|&j| scan.seen[j * nx + col] != NONE)?;
        let last = (0..ny).rev().find(|&j| scan.seen[j * nx + col] != NONE)?;
        Some((scan.node(col, first)[1], scan.node(col, last)[1]))
    }
}

/// One detected silhouette step along a view axis (`axis = 0` vertical edge at `coord = x`,
/// `axis = 1` horizontal edge at `coord = y`).
#[derive(Clone, Debug)]
struct StepCandidate {
    coord: f64,
    /// Span `[lo, hi]` of the step edge along the perpendicular view axis.
    span: (f64, f64),
    /// Silhouette extent jump on the low side vs high side of the perpendicular axis.
    jump_lo: f64,
    jump_hi: f64,
}

impl StepCandidate {
    fn measured(&self, view: &View, axis: usize, ext: f64, precision: &super::Precision, size: f64) -> f64 {
        let mut centre = [0.5 * (self.span.0 + self.span.1); 2];
        centre[axis] = self.coord;
        let mut normal = [0.0; 2];
        normal[axis] = 1.0;
        match crate::view::face_offset(&view.scan.chains, centre, normal, 0.5 * (self.span.1 - self.span.0), true, ext) {
            Some(offset) => self.coord + offset,
            None => {
                precision.uncertain_face(size);
                self.coord
            }
        }
    }

    fn jump(&self) -> f64 {
        self.jump_lo.max(self.jump_hi)
    }
}

/// Find true silhouette step coordinates along `axis` (0 = vertical lines at x, 1 = horizontal lines at y).
fn extract_steps(v: &Placed, axis: usize, ext: f64) -> Vec<StepCandidate> {
    let perp_axis = 1 - axis;
    let view_lo = v.view.lo[axis];
    let view_hi = v.view.hi[axis];
    let view_span = view_hi - view_lo;
    let perp_span = v.view.hi[perp_axis] - v.view.lo[perp_axis];
    if view_span <= 1e-6 || perp_span <= 1e-6 {
        return Vec::new();
    }
    let edge_margin = (0.015 * view_span).max(0.25);
    let cluster_tol = (1e-3 * ext).max(1e-3);

    // Cluster visible axis-aligned lines strictly inside the view's bounding box.
    let mut clusters: Vec<(f64, f64, f64, f64)> = Vec::new(); // (coord, total_len, span_lo, span_hi)
    for curve in &v.view.curves {
        if !curve.visible {
            continue;
        }
        let Prim::Line { a, b } = curve.prim else { continue };
        let l = dist(a, b);
        if l < 1e-6 {
            continue;
        }
        if (b[axis] - a[axis]).abs() > 1e-3 * l {
            continue;
        }
        let coord = 0.5 * (a[axis] + b[axis]);
        if coord <= view_lo + edge_margin || coord >= view_hi - edge_margin {
            continue;
        }
        let (s0, s1) = (a[perp_axis].min(b[perp_axis]), a[perp_axis].max(b[perp_axis]));
        if let Some(c) = clusters.iter_mut().find(|c| (c.0 - coord).abs() <= cluster_tol) {
            c.1 += l;
            c.2 = c.2.min(s0);
            c.3 = c.3.max(s1);
        } else {
            clusters.push((coord, l, s0, s1));
        }
    }

    let min_len = (0.08 * perp_span).min(3.5 / v.scale).max(1.0);
    let step_delta = (2.5 * v.view.scan.pitch[axis]).max(0.015 * view_span);
    let min_jump = (4.0 * v.view.scan.pitch[perp_axis]).max(0.04 * perp_span);

    let mut out = Vec::new();
    for (coord, total_len, span_lo, span_hi) in clusters {
        // A thin return's end face can be only one gauge tall. Keep it
        // when it terminates the silhouette across a real gap.
        let terminal = span_lo <= v.view.lo[perp_axis] + cluster_tol || span_hi >= v.view.hi[perp_axis] - cluster_tol;
        if total_len < min_len && !terminal {
            continue;
        }
        let Some((a_lo, a_hi)) = silhouette_span(v, axis, coord - step_delta) else { continue };
        let Some((b_lo, b_hi)) = silhouette_span(v, axis, coord + step_delta) else { continue };
        let jump_lo = (b_lo - a_lo).abs();
        let jump_hi = (b_hi - a_hi).abs();
        if jump_lo.max(jump_hi) < min_jump {
            continue;
        }
        out.push(StepCandidate { coord, span: (span_lo, span_hi), jump_lo, jump_hi });
    }
    out
}

/// Every step of the views' silhouettes: an axis of the model, and a place along it.
pub(super) fn step_places(views: &[Placed], ext: f64) -> Vec<(usize, f64)> {
    let along = |v: &Placed, axis: usize| view_axes(&v.name).map(|(x, y)| [x, y][axis]);
    views
        .iter()
        .flat_map(|v| [0, 1].into_iter().filter_map(move |axis| along(v, axis).map(|k| (v, axis, k))))
        .flat_map(|(v, axis, k)| extract_steps(v, axis, ext).into_iter().map(move |s| (k, s.coord)))
        .collect()
}

impl Composer {
    /// The first of `sides` (`across`) not `blocked` (by ordinates, `side_index`) where `label`
    /// fits at one of the offsets `offs`, dimensioned there; and how far below view `v` it
    /// reaches, where it is below, kept in `bottom`.
    fn place_across(&mut self, v: &Placed, sides: [(P, P, P, P, P); 2], offs: &[f64], label: &str, blocked: [bool; 4], bottom: Option<&mut f64>) -> bool {
        let label = &super::fitted(&self.precision.fits, label);
        for (fa, fb, pa, pb, dir) in sides {
            if side_index(dir).is_some_and(|s| blocked[s]) {
                continue;
            }
            for &off in offs {
                if let Some(bx) = self.try_dimension_from(fa, fb, pa, pb, dir, off, label) {
                    if dir[1] > 0.0
                        && let Some(bottom) = bottom
                    {
                        *bottom = bottom.max(bx.1[1] - v.rect().1[1]);
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Dimension cylindrical boss diameters (`Ø...`) and silhouette steps/shoulders on the
    /// orthographic views (`front`, `top`, `right`), avoiding duplicates across views and never
    /// colliding with overall sizes, hole positions, or existing annotations.
    ///
    /// Updates `bottom_reach[vi]` whenever a dimension is placed below view `vi`. Returns what each
    /// step's dimension gives: a model axis and the two places along it.
    pub(super) fn dimension_steps(
        &mut self,
        views: &[Placed],
        hole_coords: &[(Vec<f64>, Vec<f64>); 3],
        ordinate_sides: &[[bool; 4]; 3],
        bottom_reach: &mut [f64; 3],
        ext: f64,
    ) -> Vec<(usize, f64, f64)> {
        let mut given: Vec<(usize, f64, f64)> = Vec::new();
        let mut done_axis_val: Vec<(usize, f64)> = Vec::new();
        let mut done_boss: Vec<(usize, f64)> = Vec::new(); // (axis, diameter)
        let mut boss_walls: [Vec<f64>; 3] = [Vec::new(), Vec::new(), Vec::new()];

        // 1. Cylindrical boss diameters: read from perpendicular view's `RoundKind::Boss` rounds
        //    and dimensioned across their silhouette walls in the longitudinal view (`Ø...`).
        //    - `top` bosses (Z axis) -> visible in `front` (along x) and `right` (along y).
        //    - `front` bosses (Y axis) -> visible in `top` (along x) and `right` (along y? x is y).
        //    - `right` bosses (X axis) -> visible in `front` (along z) and `top` (along y).
        let boss_sources: [(usize, usize, [(usize, usize); 2]); 3] = [
            // (source_view_idx, boss_3d_axis, [(target_view_idx, target_wall_axis)])
            (1, 2, [(0, 0), (2, 0)]), // top (Z-axis boss) -> front x, right x
            (0, 1, [(1, 0), (2, 1)]), // front (Y-axis boss) -> top x, right y
            (2, 0, [(0, 1), (1, 1)]), // right (X-axis boss) -> front z, top y
        ];
        for (src_vi, boss_axis, targets) in boss_sources {
            let src = &views[src_vi];
            let mut bosses: Vec<(P, f64, f64, f64)> = Vec::new();
            for rd in &src.view.rounds {
                if let RoundKind::Boss { from, to } = rd.kind
                    && !bosses.iter().any(|b| dist(b.0, rd.c) <= 1e-3 * ext && self.precision.same_diameter(2.0 * b.1, 2.0 * rd.r))
                {
                    bosses.push((rd.c, rd.r, from, to));
                }
            }
            // Largest bosses first, cap at 2 per axis.
            bosses.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (c, r, from, to) in bosses.into_iter().take(2) {
                let dia = 2.0 * r;
                if dia * views[0].scale < 6.0 {
                    continue;
                }
                let mid_world = src.view.cam.point(c, 0.5 * (from + to));
                if done_boss.iter().any(|&(ax, d)| ax == boss_axis && self.precision.same_diameter(d, dia)) {
                    continue;
                }
                let label = format!("\u{d8}{}", self.precision.diameter(dia));
                for (t_vi, wall_axis) in targets {
                    let tv = &views[t_vi];
                    let span = tv.view.hi[wall_axis] - tv.view.lo[wall_axis];
                    // Skip if boss diameter equals the overall view size (already dimensioned!).
                    if dia >= span - 0.15 {
                        continue;
                    }
                    let (cp, _) = tv.view.cam.project(mid_world);
                    let (w0, w1) = (cp[wall_axis] - r, cp[wall_axis] + r);
                    // Verify both silhouette walls exist as visible lines in `tv`.
                    if !has_line(&tv.view, wall_axis, w0, 1.5, 0.05) || !has_line(&tv.view, wall_axis, w1, 1.5, 0.05) {
                        continue;
                    }
                    // Anchor points on the view boundary closest to the boss end.
                    if self.place_across(tv, across(tv, wall_axis, w0, w1), &[8.0, 14.5, 18.0], &label, ordinate_sides[t_vi], Some(&mut bottom_reach[t_vi])) {
                        done_boss.push((boss_axis, dia));
                        // Record walls on BOTH front and right so step extraction won't re-dimension them.
                        for &(tv2, wa2) in &targets {
                            let (cp2, _) = views[tv2].view.cam.project(mid_world);
                            if wa2 == 0 {
                                boss_walls[tv2].push(cp2[0] - r);
                                boss_walls[tv2].push(cp2[0] + r);
                            }
                        }
                        break;
                    }
                }
            }
        }

        // 2. Silhouette steps/shoulders along each view's axes (front, right, top).
        //    Order front -> right -> top so height steps (`Z`) prefer front/right and plan steps go to top.
        for vi in [0usize, 2, 1] {
            let v = &views[vi];
            let Some((u_axis, v_axis)) = view_axes(&v.name) else { continue };
            for axis in [1usize, 0] {
                let model_axis = if axis == 0 { u_axis } else { v_axis };
                let view_lo = v.view.lo[axis];
                let view_hi = v.view.hi[axis];
                let holes = if axis == 0 { &hole_coords[vi].0 } else { &hole_coords[vi].1 };

                let mut steps = extract_steps(v, axis, ext);
                // Filter out coordinates already covered by boss walls, hole coords, or another view.
                steps.retain(|s| {
                    if axis == 0 && boss_walls[vi].iter().any(|w| (w - s.coord).abs() <= 0.08) {
                        return false;
                    }
                    if holes.iter().any(|h| (h - s.coord).abs() <= 0.08) {
                        return false;
                    }
                    let rel = s.coord - view_lo;
                    if done_axis_val.iter().any(|&(ax, val)| ax == model_axis && (val - rel).abs() <= 0.08) {
                        return false;
                    }
                    // Also check distance from the opposite overall edge (symmetric/mirrored view).
                    let from_hi = view_hi - s.coord;
                    !(rel < 0.25 || from_hi < 0.25)
                });
                if steps.is_empty() {
                    continue;
                }

                // Check for a symmetric centered pair (e.g., centered rectangular boss or waist):
                // if two steps are symmetric about the view midpoint and share a similar span,
                // dimension their width directly once instead of two offsets from the left/bottom edge.

                let mut used = vec![false; steps.len()];
                let mut direct_pairs: Vec<(f64, f64, f64, bool)> = Vec::new(); // (a, b, jump, returns)
                for i in 0..steps.len() {
                    if used[i] {
                        continue;
                    }
                    for j in i + 1..steps.len() {
                        if used[j] {
                            continue;
                        }
                        let (left, right) = if steps[i].coord < steps[j].coord { (&steps[i], &steps[j]) } else { (&steps[j], &steps[i]) };
                        let (mut a, mut b) = (left.coord, right.coord);
                        if same_size(a - view_lo, view_hi - b)
                            && (steps[i].span.0 - steps[j].span.0).abs() <= 0.1 * (v.view.hi[1 - axis] - v.view.lo[1 - axis])
                            && (steps[i].span.1 - steps[j].span.1).abs() <= 0.1 * (v.view.hi[1 - axis] - v.view.lo[1 - axis])
                        {
                            // A jump beyond both end faces means separated returns.
                            // Show the two legs for a wide opening. Preserve
                            // the clear width when the opening is a narrow slot.
                            let returns = a - view_lo < b - a && [&steps[i], &steps[j]].iter().all(|s| s.jump() > s.span.1 - s.span.0 + 2.0 * v.view.scan.pitch[1 - axis]);
                            let size = if returns { a - view_lo } else { b - a };
                            if self.precision.near(false, size) || (returns && self.precision.near(false, view_hi - b)) {
                                a = left.measured(&v.view, axis, ext, &self.precision, size);
                                b = right.measured(&v.view, axis, ext, &self.precision, size);
                            }
                            if returns && !self.precision.same(a - view_lo, view_hi - b) {
                                continue;
                            }
                            used[i] = true;
                            used[j] = true;
                            direct_pairs.push((a, b, steps[i].jump().max(steps[j].jump()), returns));
                            break;
                        }
                    }
                }

                // Keep up to 1 centered width pair per axis per view.
                direct_pairs.sort_by(|a, b| b.2.total_cmp(&a.2));
                for (a, b, _, returns) in direct_pairs.into_iter().take(1) {
                    let w = b - a;
                    if done_axis_val.iter().any(|&(ax, val)| ax == model_axis && self.precision.same(val, w)) {
                        continue;
                    }
                    let (start, end, label) = if returns { (view_lo, a, format!("2× {}", self.precision.size(a - view_lo))) } else { (a, b, self.precision.size(w)) };
                    if self.place_across(v, across(v, axis, start, end), &[8.0, 14.5], &label, ordinate_sides[vi], Some(&mut bottom_reach[vi])) {
                        // Centred on the view, or it would be two offsets.
                        given.extend([(model_axis, a, b), (model_axis, view_lo, a)]);
                        done_axis_val.extend([(model_axis, w), (model_axis, a - view_lo), (model_axis, b - view_lo)]);
                    }
                }

                // Remaining single steps: pick up to 2 with the largest silhouette jump,
                // then order by distance from datum so stacked lines nest cleanly!
                let mut single: Vec<StepCandidate> = steps.into_iter().enumerate().filter(|(i, _)| !used[*i]).map(|(_, s)| s).collect();
                single.sort_by(|a, b| b.jump().total_cmp(&a.jump()));
                single.truncate(2);
                single.sort_by(|a, b| a.coord.total_cmp(&b.coord));

                let mut placed_here = 0usize;
                for mut s in single {
                    let size = s.coord - view_lo;
                    if self.precision.near(false, size) {
                        s.coord = s.measured(&v.view, axis, ext, &self.precision, size);
                    }
                    let rel = s.coord - view_lo;
                    // Prefer the side without an overall dimension: right for Y/Z (unless the
                    // jump is strongly left-only), above for X (free of the overall width).
                    let prefer_hi = axis == 0 || s.jump_hi >= 0.5 * s.jump_lo;
                    let mut sides = across(v, axis, view_lo, s.coord);
                    if !prefer_hi {
                        sides.reverse();
                    }
                    let base_off = if placed_here == 0 { 8.0 } else { 14.5 };
                    if self.place_across(v, sides, &[base_off, base_off + 6.5, base_off + 13.0], &self.precision.size(rel), ordinate_sides[vi], Some(&mut bottom_reach[vi])) {
                        given.push((model_axis, view_lo, s.coord));
                        done_axis_val.push((model_axis, rel));
                        placed_here += 1;
                    }
                }
            }
        }
        given
    }

    /// A section depth belongs to an individual recess. Its two arrowheads and
    /// its label come from the same mouth and floor, even for a shared callout.
    pub(super) fn dimension_section_depths(&mut self, sec: &Placed, views: &[Placed], bores: &[Vec<Hole>], ext: f64) {
        let cut = sec.view.cut.unwrap();
        let tol = 2e-7 * ext; // fit tolerance of the section lines
        let mut done: Vec<(usize, f64, f64)> = Vec::new();
        for (parent, holes) in views.iter().zip(bores) {
            let cam = parent.view.cam;
            let (dir, along) = sec.view.cam.project(cam.d);
            if along != 0.0 {
                continue; // looking down the recess
            }
            let axis = usize::from(dir[1] != 0.0);
            let local = |p| cam.project(sec.view.cam.point(p, cut)).0;
            let mut dimension = |mouth: f64, floor: f64, on_floor: &dyn Fn(P, P) -> bool| {
                let (a, b) = (mouth * dir[axis], floor * dir[axis]);
                let (lo, hi) = (a.min(b), a.max(b));
                if hi - lo <= tol || done.iter().any(|&(k, l, h)| k == axis && (lo - l).abs() <= tol && (hi - h).abs() <= tol) {
                    return;
                }
                // Map an actual visible floor edge back into the recess footprint
                // at the cut. A line elsewhere on the part cannot stand in for it.
                let visible = sec.view.curves.iter().find_map(|edge| {
                    let Prim::Line { a: p, b: q } = edge.prim else { return None };
                    (edge.visible && dist(p, q) >= 1.0 && (p[axis] - b).abs() <= tol && (q[axis] - b).abs() <= tol && on_floor(local(p), local(q))).then_some(lerp(p, q, 0.5))
                });
                let Some(edge) = visible else { return };
                let mut sides = across(sec, axis, lo, hi);
                let cross = 1 - axis;
                if edge[cross] < 0.5 * (sec.view.lo[cross] + sec.view.hi[cross]) {
                    sides.reverse();
                }
                if self.place_across(sec, sides, &[8.0, 14.5], &self.precision.size(hi - lo), [false; 4], None) {
                    done.push((axis, lo, hi));
                }
            };
            for p in &parent.view.pockets {
                if p.through || p.depth.is_none() {
                    continue;
                }
                let (a, b) = p.span;
                dimension(if p.far_side { b } else { a }, if p.far_side { a } else { b }, &|u, v| {
                    let d = sub(lerp(u, v, 0.5), p.centre);
                    let x = dot(d, p.u).abs() - 0.5 * p.length + p.corner_r;
                    let y = dot(d, perp(p.u)).abs() - 0.5 * p.width + p.corner_r;
                    let inset = p.corner_r - x.max(0.0).hypot(y.max(0.0)) - x.max(y).min(0.0);
                    inset > tol && p.ring.is_none_or(|width| inset < width - tol)
                });
            }
            for h in holes {
                // Neither a tap's drill floor nor a cone specifies thread or seat depth.
                if h.thread.is_some() || h.csink.is_some() || h.csink_far.is_some() {
                    continue;
                }
                let (a, b) = h.span;
                // A continuous projected edge can run across the pilot. Test the
                // radial interval of the entire segment against the annular seat.
                let crosses = |p, q, inner: f64, outer: f64| {
                    let c = h.at[0];
                    Prim::Line { a: p, b: q }.distance(c) < outer - tol && dist(c, p).max(dist(c, q)) > inner + tol
                };
                if !h.through && h.depth.is_some() {
                    dimension(if h.far_side { b } else { a }, if h.far_side { a } else { b }, &|p, q| crosses(p, q, 0.0, 0.5 * h.dia));
                }
                for (steps, mouth, sign) in [(h.near_cbores().collect::<Vec<_>>(), a, 1.0), (h.far_cbores().collect::<Vec<_>>(), b, -1.0)] {
                    let mut inner_d = h.dia;
                    for (dia, depth) in steps {
                        let inner_r = 0.5 * inner_d;
                        dimension(mouth, mouth + sign * depth, &|p, q| crosses(p, q, inner_r, 0.5 * dia));
                        inner_d = dia;
                    }
                }
            }
        }
    }

    /// Repeat the controlling callout's diameters as references at the open
    /// ends of a section. An off-centre chord is never a diameter. Both walls
    /// must actually reach that mouth and run down to the same shoulder.
    pub(super) fn section_bore_references(&mut self, sec: &Placed, views: &[Placed], bores: &[Vec<Hole>], ext: f64) {
        let tol = 2e-7 * ext;
        let mut given = Vec::new();
        for (parent, holes) in views.iter().zip(bores) {
            let cam = parent.view.cam;
            let (dir, along) = sec.view.cam.project(cam.d);
            if along != 0.0 {
                continue;
            }
            let axis = usize::from(dir[1] != 0.);
            let cross = 1 - axis;
            for h in holes {
                if h.thread.is_some() || h.across || h.csink.is_some() || h.csink_far.is_some() || h.walls > 1 || h.wall.is_some() || h.axis.is_some() {
                    continue;
                }
                let (a, b) = h.span;
                let (centre, depth) = sec.view.cam.project(cam.point(h.at[0], a));
                if (depth - sec.view.cut.unwrap()).abs() > tol {
                    continue;
                }
                for far in [false, true] {
                    if !h.through && h.far_side != far {
                        continue;
                    }
                    let (mouth, sign, step, other) = if far { (b, -1., h.far_cbores().last(), h.cbore) } else { (a, 1., h.near_cbores().last(), h.cbore_far) };
                    let (dia, length) = step.unwrap_or((h.dia, b - a - other.map_or(0., |(_, d)| d)));
                    if length <= tol || self.precision.near(true, dia) || given.iter().any(|&d| self.precision.same_diameter(d, dia)) {
                        continue;
                    }
                    let start = mouth * dir[axis];
                    let end = (mouth + sign * length) * dir[axis];
                    let walls = [centre[cross] - dia / 2., centre[cross] + dia / 2.];
                    if !walls.iter().all(|&x| {
                        sec.view.curves.iter().any(|edge| {
                            let Prim::Line { a: p, b: q } = edge.prim else { return false };
                            edge.visible
                                && (p[cross] - x).abs() <= tol
                                && (q[cross] - x).abs() <= tol
                                && p[axis].min(q[axis]) <= start.min(end) + tol
                                && p[axis].max(q[axis]) >= start.max(end) - tol
                        })
                    }) {
                        continue;
                    }
                    let at = |x| sec.at(if axis == 0 { [start, x] } else { [x, start] });
                    let (_, _, pa, pb, out) = across(sec, cross, walls[0], walls[1])[usize::from(start < end)];
                    let label = format!("(Ø{})", self.precision.diameter(dia));
                    if [8., 14.5, 21.].into_iter().any(|off| self.try_dimension_from(at(walls[0]), at(walls[1]), pa, pb, out, off, &label).is_some()) {
                        given.push(dia);
                    }
                }
            }
        }
    }

    /// A half bore's length along its axis, on a section cut along that axis: the width of a seat
    /// between its shoulders (a bearing's), or how far in a blind one runs. Its walls are hidden
    /// from both ends and seen whole only there. One that runs right through is as long as the part.
    pub(super) fn dimension_half_bore_seats(&mut self, sec: &Placed, views: &[Placed], ext: f64) {
        let cut = sec.view.cut.unwrap();
        let tol = 2e-7 * ext; // fit tolerance of the section lines
        let mut done: Vec<(usize, f64, f64)> = Vec::new();
        for parent in views {
            let cam = parent.view.cam;
            let (dir, along) = sec.view.cam.project(cam.d);
            if along != 0.0 {
                continue; // looking down the bore
            }
            let axis = usize::from(dir[1] != 0.0);
            for h in parent.view.half_bores.iter().filter(|h| !(h.near && h.far)) {
                let (centre, depth) = sec.view.cam.project(cam.point(h.c, 0.5 * (h.span.0 + h.span.1)));
                let (a, b) = (h.span.0 * dir[axis], h.span.1 * dir[axis]);
                let (lo, hi) = (a.min(b), a.max(b));
                // Cut along its axis, both its ends drawn there as edges square to it.
                let drawn = |at: f64| has_line(&sec.view, axis, at, 1e-3 * ext, tol);
                if (depth - cut).abs() > tol || !drawn(lo) || !drawn(hi) || done.iter().any(|&(k, l, u)| k == axis && (lo - l).abs() <= tol && (hi - u).abs() <= tol) {
                    continue;
                }
                // On the side it opens to, where the split face leaves room.
                let mut sides = across(sec, axis, lo, hi);
                let cross = 1 - axis;
                if centre[cross] < 0.5 * (sec.view.lo[cross] + sec.view.hi[cross]) {
                    sides.reverse();
                }
                if self.place_across(sec, sides, &[8.0, 14.5, 21.0], &self.precision.size(hi - lo), [false; 4], None) {
                    done.push((axis, lo, hi));
                }
            }
        }
    }
}
