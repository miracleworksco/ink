//! The views cut out of the model: the section on its plane, with its cutting plane lettered on
//! the view it is seen edge on in, and the detail that magnifies the smallest hole.

use super::callouts::{Callout, Clear, segment_hits_box};
use super::layout::find_free;
use super::{Composer, DetailInfo, Options, Placed, SCALES, SectionInfo, edge_dist, scale_label, segment_box};
use crate::features::{HalfBore, Hole};
use crate::geom::*;
use crate::model::Model;
use crate::section::Section;
use crate::sheet::{Anchor, Item, Layer, Sheet};
use crate::view::View;

/// The widest of the `keep` holes and half bores' seats (its view's name, whether it runs along
/// a model axis) and its first coordinate in its view, the nearest `mid` of the widest.
fn widest(called: &[(String, Hole)], seats: &[(String, HalfBore)], keep: impl Fn(&str, bool) -> bool, mid: f64) -> Option<(f64, f64)> {
    let holes = called.iter().filter(|(view, h)| keep(view, h.axis.is_none())).flat_map(|(_, h)| {
        let widest = h.max_diameter();
        h.at.iter().map(move |p| (widest, p[0]))
    });
    let halves = seats.iter().filter(|(view, _)| keep(view, true)).map(|(_, h)| (2.0 * h.r, h.c[0]));
    holes.chain(halves).max_by(|a, b| a.0.total_cmp(&b.0).then((-(a.1 - mid).abs()).total_cmp(&-(b.1 - mid).abs())))
}

/// Where a part's section cuts square to x when none is asked: through the widest hole or half
/// bore's seat (`seats`) seen from above or the front (the nearest the model's `middle` of the
/// widest), else its middle.
pub(super) fn through_widest_hole(called: &[(String, Hole)], seats: &[(String, HalfBore)], middle: f64) -> f64 {
    widest(called, seats, |view, _| view != "right", middle).map_or(middle, |w| w.1)
}

/// Auto section plane `(axis, at)` for a part: cuts square to Y (`axis = 1`) longitudinally
/// through the widest X-axis gallery/bore or half bore's seat (seen in `right`) when it is
/// strictly wider than every hole seen in `front` or `top`, else cuts square to X (`axis = 0`)
/// through the widest hole in `front`/`top` (or the model's X middle). `seats` are a split
/// housing's, between the shoulders of its half bore: hidden behind them from either end, and
/// seen whole only where the section cuts along the bore.
pub(super) fn auto_section_plane(called: &[(String, Hole)], seats: &[(String, HalfBore)], middle: [f64; 3]) -> (usize, f64) {
    let best_ft = widest(called, seats, |view, along| view != "right" && along, middle[0]);
    let best_r = widest(called, seats, |view, along| view == "right" && along, middle[1]);
    if let Some((wr, yr)) = best_r
        && best_ft.is_none_or(|(wft, _)| wr > wft + 0.05)
    {
        return (1, yr);
    }
    (0, best_ft.map_or(middle[0], |w| w.1))
}

/// The hole selected for detail B and its view parameters, computed before tracing so `Section`
/// and detail B can trace concurrently without changing placement or layout.
pub(super) struct DetailPlan<'a> {
    pub(super) parent_idx: usize,
    pub(super) hole: &'a Hole,
    pub(super) centre: P,
    pub(super) radius: f64,
    pub(super) ds: f64,
    pub(super) window: (P, P),
}

pub(super) fn select_detail<'a>(views: &[Placed], called: &'a [(String, Hole)], s: f64) -> Option<DetailPlan<'a>> {
    let (view, hole, across) = called
        .iter()
        .filter(|(_, h)| !h.far_side)
        .map(|(view, h)| (view, h, h.mouth_diameter()))
        .filter(|(_, _, across)| across * s < 14.0)
        .min_by(|a, b| (a.1.dia, a.1.at[0][0]).partial_cmp(&(b.1.dia, b.1.at[0][0])).unwrap_or(std::cmp::Ordering::Equal))?;
    let radius = (0.8 * across).max(4.0 / s);
    let want = 46.0 / (2.0 * radius);
    let ds = *SCALES.iter().find(|&&d| d <= want && d >= 2.0 * s)?;
    let parent_idx = views.iter().position(|v| &v.name == view)?;
    // The hole furthest right and up: nearest the free corner of the sheet.
    let centre = hole.at.iter().copied().max_by(|a, b| (a[0] + a[1]).total_cmp(&(b[0] + b[1]))).unwrap();
    let window = ([centre[0] - radius, centre[1] - radius], [centre[0] + radius, centre[1] + radius]);
    Some(DetailPlan { parent_idx, hole, centre, radius, ds, window })
}

/// Break the enlarged view where the crop cuts material (ISO 128-3:2022
/// §4.12). Keep the actual clipped edges, including true arcs. Pin the free
/// curve to their cut ends and limit its excursion by the nearest edge.
fn detail_break(model: &Model, v: &Placed, centre: P, radius: f64, drawn: &[Item]) -> Vec<Prim> {
    use std::f64::consts::TAU;
    let (c, r) = (v.at(centre), radius * v.scale);
    let edges: Vec<_> = drawn
        .iter()
        .filter_map(|item| match item {
            Item::Stroke { prim, .. } => Some(prim),
            _ => None,
        })
        .collect();
    let mut cuts: Vec<_> =
        edges.iter().filter_map(|e| e.ends()).flat_map(|(a, b)| [a, b]).filter(|&p| (dist(p, c) - r).abs() < 1e-6).map(|p| angle_of(c, p).rem_euclid(TAU)).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    if cuts.is_empty() {
        cuts.push(0.0);
    }
    cuts.push(cuts[0] + TAU);
    let tracer = crate::trace::Tracer::of(model, v.view.cam, (v.view.lo, v.view.hi), radius, None, true, None);
    cuts.windows(2)
        .filter_map(|span| {
            let (a, b) = (span[0], span[1]);
            // The sheet's angles run clockwise, the camera's anticlockwise.
            tracer.seen(polar(centre, radius, -0.5 * (a + b)), f64::INFINITY)?;
            let n = ((b - a) * r / Layer::Dimension.width()).ceil().max(1.0) as usize;
            let pts = (0..=n)
                .map(|i| {
                    let t = a + (b - a) * i as f64 / n as f64;
                    let p = polar(c, r, t);
                    let clearance = edges.iter().map(|edge| edge.distance(p)).fold(r, f64::min);
                    let inset = 0.9 + 0.45 * (5.0 * t).sin() + 0.27 * (9.0 * t).cos() + 0.15 * (16.0 * t).sin();
                    polar(c, r - inset.min(0.5 * clearance), t)
                })
                .collect();
            Some(Prim::Poly { pts, closed: false })
        })
        .collect()
}

impl Composer {
    /// The section `cut` square to the model's `axis` at `x`, placed at `at` and hatched.
    pub(super) fn section_view(&mut self, cut: Section, axis: usize, x: f64, at: P, s: f64) -> (Placed, SectionInfo) {
        let placed = Placed::new("section", cut.view, s, at);
        self.draw(&placed, None);
        for (a, b, _) in &cut.hatch {
            self.sheet.line(placed.at(*a), placed.at(*b), Layer::Hatch);
        }
        self.name_above(&placed, "A-A");
        (placed, SectionInfo { axis, at: x, area: cut.area })
    }

    /// What the top and the bottom `A` arrow on `FRONT` take when a section is cut square to x.
    pub(super) fn front_section_ends(front: &Placed, x: f64) -> [[(P, P); 2]; 2] {
        let ((flo, fhi), px) = (front.rect(), front.at([x, 0.0])[0]);
        [(flo[1] - 4.0, -1.0), (fhi[1] + 4.0, 1.0)].map(|(y, out)| Self::cut_end([px, y], [0.0, out], [-1.0, 0.0]))
    }

    /// What an end of a cutting plane takes: the arrow whose tip is on it at `tip`, pointing `way`;
    /// and the line run on a little past that along `out`, with the letter beyond.
    pub(super) fn cut_end(tip: P, out: P, way: P) -> [(P, P); 2] {
        let across = |v: P, r: f64| mul([v[1].abs(), v[0].abs()], r);
        let boxed = |a: P, b: P, side: P| ([a[0].min(b[0]) - side[0], a[1].min(b[1]) - side[1]], [a[0].max(b[0]) + side[0], a[1].max(b[1]) + side[1]]);
        [boxed(tip, sub(tip, mul(way, 7.0)), across(way, 0.9)), boxed(tip, add(tip, mul(out, 6.0)), across(out, 1.7))]
    }

    /// Whether an end of a cutting plane is clear of everything placed.
    pub(super) fn cut_end_fits(&self, ends: [(P, P); 2], pad: f64) -> bool {
        ends.iter().all(|b| self.fits(*b, pad))
    }

    /// That end drawn (ISO 128-3): its box taken, and kept clear of leaders.
    pub(super) fn cut_arrow(&mut self, tip: P, out: P, way: P) {
        let end = add(tip, mul(out, 1.5));
        self.sheet.line(tip, end, Layer::Visible);
        self.sheet.line(sub(tip, mul(way, 7.0)), sub(tip, mul(way, 2.5)), Layer::Visible);
        self.sheet.arrow(tip, way, Layer::Visible);
        let mid = add(end, mul(out, 0.8 + 0.5 * if out[0] == 0.0 { 3.5 } else { crate::text::width("A", 3.5) }));
        self.sheet.text([mid[0], mid[1] + 1.75], 3.5, "A", Anchor::Middle, Layer::Text);
        let ends = Self::cut_end(tip, out, way);
        self.taken.extend(ends);
        self.no_cross.extend(ends);
    }

    /// Letter the cutting plane on the view it is seen edge on in (`views`: front, top).
    /// Placed after part feature positions so `FRONT` X-ordinates are never blocked by the
    /// bottom `A` arrow; when `FRONT` has bottom dimensions, the bottom `A` arrow steps cleanly
    /// below them and the vertical section line gaps around any dimension text it crosses.
    pub(super) fn cutting_plane(&mut self, views: &[Placed], axis: usize, x: f64, bottom_reach: Option<&mut f64>) {
        if axis == 0 {
            // The cutting plane on the front view, its arrows the way the section looks (-x).
            let (flo, fhi) = views[0].rect();
            // Clear of the top view's name, where that view is above.
            let above = views[1].rect().1[1];
            let top_floor = if above < flo[1] { above + 9.0 } else { self.frame.0[1] + 2.0 };
            let px = views[0].at([x, 0.0])[0];
            let end_box = |y: f64, out: f64| Self::cut_end([px, y], [0.0, out], [-1.0, 0.0]);
            let top = [4.0, 6.0, 8.0, 12.0].map(|up| flo[1] - up).into_iter().find(|&y| y - 6.0 >= top_floor && self.cut_end_fits(end_box(y, -1.0), 0.5)).unwrap_or(flo[1] - 4.0);
            let br = bottom_reach.as_deref().copied().unwrap_or(0.0);
            let mut bottom_cands = vec![fhi[1] + 4.0];
            if br > 0.0 {
                for extra in [2.5, 6.0, 10.0, 14.0] {
                    bottom_cands.push(fhi[1] + br + extra);
                }
            }
            let bottom = bottom_cands.into_iter().find(|&y| self.cut_end_fits(end_box(y, 1.0), 0.5)).unwrap_or(fhi[1] + 4.0);
            if let Some(reach) = bottom_reach {
                *reach = reach.max(bottom + 6.0 - fhi[1]);
            }
            // Break the vertical cutting-plane line cleanly around any dimension/ordinate text box.
            let mut gaps: Vec<(f64, f64)> = self
                .no_cross
                .iter()
                .filter(|(a, b)| px >= a[0] - 0.8 && px <= b[0] + 0.8 && b[1] > top && a[1] < bottom)
                .map(|(a, b)| ((a[1] - 1.2).max(top), (b[1] + 1.2).min(bottom)))
                .collect();
            gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut cur = top;
            for (g0, g1) in gaps {
                if g0 > cur + 0.5 {
                    self.sheet.line([px, cur], [px, g0], Layer::Section);
                }
                cur = cur.max(g1);
            }
            if bottom > cur + 0.5 {
                self.sheet.line([px, cur], [px, bottom], Layer::Section);
            }
            // Where the plane runs on past the view, nothing is lettered over it.
            self.taken.extend([segment_box([px, top], [px, flo[1]], 0.3), segment_box([px, fhi[1]], [px, bottom], 0.3)]);
            self.cut_arrow([px, top], [0.0, -1.0], [-1.0, 0.0]);
            self.cut_arrow([px, bottom], [0.0, 1.0], [-1.0, 0.0]);
        } else {
            // Square to y, the plane is seen edge on from above and the section looks +y (up
            // the sheet); square to z, from the front, and it looks -z (down the sheet).
            let (parent, way) = if axis == 1 { (&views[1], -1.0) } else { (&views[0], 1.0) };
            self.cutting_plane_across(parent, x, way);
        }
    }

    /// The detail: the smallest hole (`called`) that is small on paper, magnified at a standard
    /// scale where a free spot of the sheet holds it, and the circle it magnifies lettered on its
    /// parent view. Reuses `pretraced` when it was traced concurrently with the section view.
    pub(super) fn detail<'a>(
        &mut self,
        model: &Model,
        views: &[Placed],
        plan: Option<DetailPlan<'a>>,
        pretraced: Option<View>,
        opts: &Options,
        hidden: bool,
        s: f64,
    ) -> Option<(Placed, DetailInfo, &'a Hole)> {
        let DetailPlan { parent_idx, hole, centre, radius, ds, window } = plan?;
        let parent = &views[parent_idx];
        let side = 2.0 * radius * ds;
        let frame = self.frame;
        let region = ([frame.0[0] + 8.0, frame.0[1] + 8.0], [frame.1[0] - 8.0, frame.1[1] - 10.0]);
        let at = find_free([side, side + 8.0], &self.taken, region, 7.0)?;
        let p = parent.at(centre);
        // Its letter beside the circle, where the view's edges are furthest.
        let clear = |q: P| {
            let m = [(q[0] - parent.origin[0]) / s, (parent.origin[1] - q[1]) / s];
            parent.view.curves.iter().map(|k| k.prim.distance(m)).fold(f64::INFINITY, f64::min)
        };
        // Reserve a clear letter before drawing the optional detail.
        let letter = |q: P| Sheet::text_box([q[0], q[1] + 1.75], 3.5, "B", Anchor::Middle);
        let spot = [3.4, 5.0, 7.0].into_iter().find_map(|out| {
            (0..24)
                .map(|k| polar(p, radius * s + out, k as f64 * 15f64.to_radians()))
                .filter(|q| !self.crosses_annotation(letter(*q)))
                .max_by(|a, b| clear(*a).total_cmp(&clear(*b)))
        })?;
        let mut view = pretraced.unwrap_or_else(|| View::new(model, parent.view.cam, None, true, opts.pitch / ds, Some(window), false));
        if !hidden {
            // The hole it is of is drawn, hidden or not.
            let r = 0.5 * hole.max_diameter() * (1.0 + 1e-4);
            view.curves.retain(|c| c.visible || c.prim.sampled(view.h).iter().all(|p| dist(*p, centre) <= r));
        }
        // Its letter and scale go above it.
        let placed = Placed::new("detail", view, ds, [at[0], at[1] + 8.0]);
        let first = self.sheet.items.len();
        self.draw(&placed, Some((centre, radius)));
        for line in detail_break(model, &placed, centre, radius, &self.sheet.items[first..]) {
            self.sheet.stroke(line, Layer::Dimension);
        }
        self.taken.push((at, [at[0] + side, at[1] + side + 8.0]));
        self.name_above(&placed, &format!("B ({})", scale_label(ds)));
        // On its parent: the circle it magnifies and its letter.
        self.sheet.stroke(Prim::Circle { c: p, r: radius * s }, Layer::Dimension);
        self.label([spot[0], spot[1] + 1.75], 3.5, "B", Anchor::Middle);
        Some((placed, DetailInfo { of: parent.name.clone(), centre, radius, scale: ds, reference: None, shop_reference: None }, hole))
    }

    /// Repeat just the selected hole's specification as a reference. The parent
    /// owns the count, bolt circle and controlling dimensions. Never point to
    /// the crop circle, a hidden rim or a thread's pilot diameter as its size.
    pub(super) fn detail_reference(&mut self, view: &Placed, info: &DetailInfo, hole: &Hole) -> Option<String> {
        if hole.axis.is_some() || hole.walls > 1 || hole.wall.is_some() {
            return None;
        }
        let mouth = hole.mouth_diameter();
        let (centre, radius) = view.view.curves.iter().find_map(|edge| match edge.prim {
            Prim::Circle { c, r } if edge.visible && dist(c, info.centre) < 0.005 && hole.precision.same_diameter(2.0 * r, mouth) => Some((view.at(c), r * view.scale)),
            _ => None,
        })?;
        // The parent view's rims are at a different scale and location.
        // Include neighbours even when the crop shows only part of a rim.
        self.rims.extend(view.view.curves.iter().filter_map(|edge| match edge.prim {
            Prim::Circle { c, r } | Prim::Arc { c, r, .. } if dist(c, info.centre) < info.radius + r => Some((view.at(c), r * view.scale)),
            _ => None,
        }));
        let spec = hole.spec();
        let lines: Vec<_> = hole.shop_lines(spec).iter().map(|line| format!("({line})")).collect();
        let note = Callout::new(&lines);
        // Keep the optional note close to the detail. Its leader must clear
        // the other callouts, even when there is no room to show it.
        for extra in [4.0, 8.0, 12.0, 16.0, 20.0] {
            let reach = info.radius * view.scale - radius + extra;
            for angle in [30.0, 45.0, 15.0, 60.0, 75.0].into_iter().flat_map(|a| [-a, a - 180.0, a, 180.0 - a]) {
                let way = turned([1.0, 0.0], angle);
                let tip = add(centre, mul(way, radius));
                let elbow = add(tip, mul(way, reach));
                if self.taken.iter().any(|b| edge_dist(*b, centre) < 0.0 && segment_hits_box(tip, elbow, *b, 0.5)) {
                    continue;
                }
                if self.callout_along(tip, way, reach, note, Clear::Strict) {
                    return Some(lines.join(" / "));
                }
            }
        }
        None
    }
}
