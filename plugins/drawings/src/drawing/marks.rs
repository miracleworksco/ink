//! Centre marks where a round is seen along its axis, centre lines where it is seen from the
//! side (in every orthographic view and the section where the plane cuts it), slots' centre
//! lines, and bolt circles' pitch circles.

use super::{Composer, Placed, SectionInfo, segment_box};
use crate::features::{Hole, RoundKind};
use crate::geom::*;

/// A centre line from `a` to `b` on the sheet, run on 2.5 mm past either end, where it is longer
/// than `least`.
fn axis_line(lines: &mut Vec<(P, P)>, a: P, b: P, least: f64) {
    if dist(a, b) > least {
        let along = unit(sub(b, a));
        lines.push((sub(a, mul(along, 2.5)), add(b, mul(along, 2.5))));
    }
}

/// Lines on one carrier drawn once: overlapping centre lines made one.
fn merged(lines: Vec<(P, P)>) -> Vec<(P, P)> {
    let mut out: Vec<(P, P)> = Vec::new();
    'next: for (a, b) in lines {
        let d = unit(sub(b, a));
        for o in &mut out {
            let e = unit(sub(o.1, o.0));
            if cross(d, e).abs() > 1e-6 || cross(sub(a, o.0), e).abs() > 1e-3 {
                continue;
            }
            let (t0, t1) = (dot(sub(a, o.0), e), dot(sub(b, o.0), e));
            let (lo, hi) = (t0.min(t1), t0.max(t1));
            let len = dist(o.0, o.1);
            if lo <= len + 1.0 && hi >= -1.0 {
                *o = (add(o.0, mul(e, lo.min(0.0))), add(o.0, mul(e, hi.max(len))));
                continue 'next;
            }
        }
        out.push((a, b));
    }
    out
}

impl Composer {
    /// A centre mark's middle taken: a note may cross its arms, never its middle.
    pub(super) fn take_mark(&mut self, p: P) {
        self.taken.push(([p[0] - 1.5, p[1] - 1.5], [p[0] + 1.5, p[1] + 1.5]));
    }

    /// The centre marks and lines of a part's orthographic views (`views[..3]`, then the section
    /// where there is one), its holes' bolt circles (`called`) and its off-axis holes' axes
    /// (`off_axis`: their ends and outer radius). Returns how far each orthographic view's pitch
    /// circles run below it: its name goes under them.
    pub(super) fn centre_marks(
        &mut self,
        views: &[Placed],
        non_tabled: &[(String, Hole)],
        all_called: &[(String, Hole)],
        off_axis: &[([f64; 3], [f64; 3], f64)],
        section: Option<&SectionInfo>,
        ext: f64,
        s: f64,
    ) -> [f64; 3] {
        let mut pitch_below = [0.0_f64; 3];
        let mut lines: Vec<(P, P)> = Vec::new();
        // The views a round's axis is drawn in besides its own: the other orthographic ones,
        // and the section.
        let others = |i: usize| views.iter().enumerate().filter(move |(j, o)| *j != i && (*j < 3 || o.name == "section"));
        for i in 0..3 {
            let v = &views[i];
            let grid_holes: Vec<&Hole> = all_called.iter().filter(|(name, h)| *name == v.name && h.grid.is_some()).map(|(_, h)| h).collect();
            let in_grid = |c: P| grid_holes.iter().any(|h| h.at.iter().any(|p| dist(*p, c) <= 1e-4 * ext));
            let mut centres: Vec<(P, f64, f64, f64)> = Vec::new();
            for r in &v.view.rounds {
                if in_grid(r.c) {
                    continue;
                }
                let span = match r.kind {
                    RoundKind::Hole { from, to, .. } | RoundKind::Boss { from, to } => (from, to),
                    RoundKind::Cone { at, .. } => (at, at),
                    RoundKind::Blend { .. } | RoundKind::Unknown => continue,
                };
                match centres.iter_mut().find(|c| dist(c.0, r.c) <= 1e-4 * ext) {
                    Some(c) => *c = (c.0, c.1.max(r.r), c.2.min(span.0), c.3.max(span.1)),
                    None => centres.push((r.c, r.r, span.0, span.1)),
                }
            }
            // Perforation grids: replace dozens of overlapping individual crosshairs and side-view
            // ticks with a crisp centre-line pattern frame and single grid centre mark.
            for h in &grid_holes {
                let grid = h.grid.unwrap();
                let pad_m = 0.5 * h.mouth_diameter() + 0.8 / s;
                let (glo, ghi) = grid.bounds;
                let a = v.at([glo[0] - pad_m, ghi[1] + pad_m]);
                let b = v.at([ghi[0] + pad_m, glo[1] - pad_m]);
                self.sheet.centre_line([a[0], a[1]], [b[0], a[1]]);
                self.sheet.centre_line([b[0], a[1]], [b[0], b[1]]);
                self.sheet.centre_line([b[0], b[1]], [a[0], b[1]]);
                self.sheet.centre_line([a[0], b[1]], [a[0], a[1]]);
                let p = v.at(grid.centre);
                self.sheet.centre_mark(p, 4.0);
                self.take_mark(p);
                let (wa, wb) = (v.view.cam.point(grid.centre, h.span.0), v.view.cam.point(grid.centre, h.span.1));
                for (j, other) in others(i) {
                    if j >= 3 {
                        let Some(sec) = section else { continue };
                        let k = sec.axis;
                        if (wa[k] - sec.at).abs() > 0.5 * (ghi[0] - glo[0]).max(ghi[1] - glo[1]) {
                            continue;
                        }
                    }
                    let ((pa, _), (pb, _)) = (other.view.cam.project(wa), other.view.cam.project(wb));
                    axis_line(&mut lines, other.at(pa), other.at(pb), 1e-6);
                }
            }
            // Bolt circles: the pitch circle as a centre line, once, and its centre marked
            // where no round of its own marks it.
            let mut pitch: Vec<(P, f64)> = Vec::new();
            for bc in non_tabled.iter().filter(|(name, _)| *name == v.name).filter_map(|(_, h)| h.bolt_circle) {
                let r = 0.5 * bc.pcd;
                if pitch.iter().any(|(o, q)| dist(*o, bc.centre) <= 1e-4 * ext && (q - r).abs() <= 1e-4 * ext) {
                    continue;
                }
                pitch.push((bc.centre, r));
                let p = v.at(bc.centre);
                self.sheet.centre_circle(p, r * s);
                self.take_circle(p, r * s);
                pitch_below[i] = pitch_below[i].max(p[1] + r * s - v.rect().1[1]);
                if !centres.iter().any(|m| dist(m.0, bc.centre) <= 1e-4 * ext) {
                    self.sheet.centre_mark(p, (r * s + 2.5).max(3.0));
                    self.take_mark(p);
                }
                if bc.clock_deg.is_some() {
                    // Draw radial centre line from the bolt circle's centre through the
                    // reference hole, and ensure the cardinal reference axis reaches past the
                    // pitch circle.
                    let hole_sheet_a = -bc.ref_hole_angle;
                    let axis_sheet_a = -bc.ref_axis_angle;
                    let reach = r * s + 3.0;
                    lines.push((p, polar(p, reach, hole_sheet_a)));
                    let existing_reach = centres.iter().find(|m| dist(m.0, bc.centre) <= 1e-4 * ext).map_or((r * s + 2.5).max(3.0), |m| m.1 * s + 2.0);
                    if reach > existing_reach + 0.5 {
                        lines.push((polar(p, existing_reach, axis_sheet_a), polar(p, reach, axis_sheet_a)));
                    }
                }
            }
            for (centre, r, from, to) in centres {
                let (p, reach) = (v.at(centre), r * s + 2.0);
                self.sheet.centre_mark(p, reach);
                self.take_mark(p);
                for (j, other) in others(i) {
                    let (wa, wb) = (v.view.cam.point(centre, from), v.view.cam.point(centre, to));
                    let ((a, _), (b, _)) = (other.view.cam.project(wa), other.view.cam.project(wb));
                    if j >= 3 {
                        let Some(sec) = section else { continue };
                        let k = sec.axis;
                        // A round the plane cuts across, seen end on: its centre is marked.
                        if dist(a, b) <= 1e-6 * ext {
                            if sec.at >= wa[k].min(wb[k]) - 1e-6 * ext && sec.at <= wa[k].max(wb[k]) + 1e-6 * ext {
                                let p = other.at(a);
                                self.sheet.centre_mark(p, r * s + 2.0);
                                self.take_mark(p);
                            }
                            continue;
                        }
                        // A section shows the axes the plane cuts through.
                        if (wa[k] - sec.at).abs() > r {
                            continue;
                        }
                    }
                    axis_line(&mut lines, other.at(a), other.at(b), 1e-6);
                }
            }
            // Obround slots: connecting centre line through both end-arc centres plus
            // perpendicular crosshairs at each end arc, and projected centre line in side views.
            for slot in &v.view.slots {
                let (p1, p2) = (v.at(slot.c1), v.at(slot.c2));
                let rs = slot.r * s;
                let us = unit(sub(p2, p1));
                let ns = perp(us);
                lines.push((sub(p1, mul(us, rs + 2.0)), add(p2, mul(us, rs + 2.0))));
                lines.push((sub(p1, mul(ns, rs + 2.0)), add(p1, mul(ns, rs + 2.0))));
                lines.push((sub(p2, mul(ns, rs + 2.0)), add(p2, mul(ns, rs + 2.0))));
                self.take_mark(p1);
                self.take_mark(p2);
                let mid = slot.centre();
                let (wa, wb) = (v.view.cam.point(mid, slot.span.0), v.view.cam.point(mid, slot.span.1));
                let (w1, w2) = (v.view.cam.point(slot.c1, slot.span.0), v.view.cam.point(slot.c2, slot.span.0));
                for (j, other) in others(i) {
                    if j >= 3 {
                        let Some(sec) = section else { continue };
                        let k = sec.axis;
                        if sec.at < w1[k].min(w2[k]) - slot.r || sec.at > w1[k].max(w2[k]) + slot.r {
                            continue;
                        }
                    }
                    let ((a, _), (b, _)) = (other.view.cam.project(wa), other.view.cam.project(wb));
                    axis_line(&mut lines, other.at(a), other.at(b), 1e-6);
                }
            }
            // D-flat, double-D, and keyed panel cutouts: circular centre mark at bore centre
            // and projected axis line in side/section views.
            for pk in &v.view.pockets {
                let Some(prof) = pk.profile else { continue };
                let r = 0.5 * prof.dia();
                let p = v.at(pk.centre);
                self.sheet.centre_mark(p, r * s + 2.0);
                self.take_mark(p);
                let (wa, wb) = (v.view.cam.point(pk.centre, pk.span.0), v.view.cam.point(pk.centre, pk.span.1));
                for (j, other) in others(i) {
                    if j >= 3 {
                        let Some(sec) = section else { continue };
                        let k = sec.axis;
                        if (wa[k] - sec.at).abs() > r {
                            continue;
                        }
                    }
                    let ((a, _), (b, _)) = (other.view.cam.project(wa), other.view.cam.project(wb));
                    axis_line(&mut lines, other.at(a), other.at(b), 1e-6);
                }
            }
        }
        // Off-axis hole centre lines projected into front, top, right, and section (if cut).
        for (wa, wb, r) in off_axis {
            for (j, other) in views.iter().enumerate().filter(|(j, o)| *j < 3 || o.name == "section") {
                if j >= 3 {
                    let Some(sec) = section else { continue };
                    let k = sec.axis;
                    if sec.at < wa[k].min(wb[k]) - *r || sec.at > wa[k].max(wb[k]) + *r {
                        continue;
                    }
                }
                let ((a, _), (b, _)) = (other.view.cam.project(*wa), other.view.cam.project(*wb));
                axis_line(&mut lines, other.at(a), other.at(b), 1e-3);
            }
        }
        for (a, b) in merged(lines) {
            self.sheet.centre_line(a, b);
            // Where a centre line runs on past its view, notes keep off it.
            self.taken.push(segment_box(a, b, 0.3));
        }
        pitch_below
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_centre_lines_are_one() {
        let lines = vec![([0.0, 5.0], [10.0, 5.0]), ([8.0, 5.0], [20.0, 5.0]), ([0.0, 9.0], [10.0, 9.0]), ([40.0, 5.0], [50.0, 5.0])];
        let out = merged(lines);
        assert_eq!(out, [([0.0, 5.0], [20.0, 5.0]), ([0.0, 9.0], [10.0, 9.0]), ([40.0, 5.0], [50.0, 5.0])]);
    }
}
