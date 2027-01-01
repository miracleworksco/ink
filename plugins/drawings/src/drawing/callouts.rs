//! Notes with leaders: hole callouts, feature control frames and datum features.

use super::{Composer, Datum, DrawError, Gdt, H_DIM, Options, Placed, overlap};
use crate::geom::*;
use crate::model::Model;
use crate::sheet::{Anchor, Layer};
use crate::text;

/// Whether the line segment `a..b` intersects axis-aligned box `bx` inflated by `pad`.
pub(super) fn segment_hits_box(a: P, b: P, bx: (P, P), pad: f64) -> bool {
    let (lo, hi) = ([bx.0[0] - pad, bx.0[1] - pad], [bx.1[0] + pad, bx.1[1] + pad]);
    let d = sub(b, a);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for k in 0..2 {
        if d[k].abs() < 1e-12 {
            if a[k] < lo[k] || a[k] > hi[k] {
                return false;
            }
        } else {
            let (u, v) = ((lo[k] - a[k]) / d[k], (hi[k] - a[k]) / d[k]);
            let (u, v) = if u <= v { (u, v) } else { (v, u) };
            t0 = t0.max(u);
            t1 = t1.min(v);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// Whether segments `a..b` and `c..d` cross, each strictly between its ends.
pub(super) fn segments_cross(a: P, b: P, c: P, d: P) -> bool {
    let side = |p: P, q: P, r: P| cross(sub(q, p), sub(r, p));
    side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
}

/// How strictly a leader avoids existing sheet geometry when routing out of a view.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Clear {
    /// Keep clear of text boxes, other leaders, other hole rims, and dimension/extension lines.
    All,
    /// Keep clear of text boxes, other leaders, and other hole rims (may cross extension lines).
    Strict,
    /// Keep clear of text boxes only (last-resort fallback).
    TextOnly,
}

#[derive(Clone, Copy)]
pub(super) struct Callout<'a> {
    lines: &'a [String],
    width: f64,
}

impl<'a> Callout<'a> {
    pub(super) fn new(lines: &'a [String]) -> Self {
        Self { lines, width: lines.iter().map(|l| text::width(l, H_DIM)).fold(0.0, f64::max) }
    }
}

#[derive(Clone, Copy)]
enum Route {
    Straight(Clear),
    Detour(Clear),
}

/// The selected cylinder in view coordinates and, on an assembly, its parts-list entry.
#[derive(Clone, Copy)]
pub(super) struct Axis {
    pub centre: P,
    pub radius: f64,
    pub item: Option<usize>,
}

impl Composer {
    /// Whether a leader line (`tip -> elbow -> shoulder`) stays clear of all text and framed
    /// boxes, and according to `clear`, of other holes, other leaders, and dimension/extension lines.
    fn leader_clear(&self, tip: P, elbow: P, shoulder: P, clear: Clear) -> bool {
        let legs = [(tip, elbow), (elbow, shoulder)];
        if self.no_cross.iter().any(|b| legs.iter().any(|&(p, q)| segment_hits_box(p, q, *b, 0.5))) {
            return false;
        }
        if clear == Clear::TextOnly {
            return true;
        }
        if self.rims.iter().any(|&(c, r)| dist(tip, c) > r + 0.3 && legs.iter().any(|&(p, q)| Prim::Line { a: p, b: q }.distance(c) < r + 0.5))
            || self.leaders.iter().any(|&(c, d)| legs.iter().any(|&(p, q)| segments_cross(p, q, c, d)))
            || self.arrow_dim_lines.iter().any(|&(c, d)| legs.iter().any(|&(p, q)| segments_cross(p, q, c, d)))
        {
            return false;
        }
        clear != Clear::All || !self.dim_lines.iter().any(|&(c, d)| legs.iter().any(|&(p, q)| segments_cross(p, q, c, d)))
    }

    /// A leader drawn: taken, so no lettering is placed across it nor another leader across it.
    fn take_leader(&mut self, tip: P, elbow: P, shoulder: P) {
        self.take_line(tip, elbow);
        self.take_line(elbow, shoulder);
        self.leaders.extend([(tip, elbow), (elbow, shoulder)]);
    }

    /// Where a note's leader would cross its own lettering: a leader meeting its elbow from the
    /// side its lines run out to (the shoulder turning back over it) runs through the lines under
    /// the first. Its lines span `w` wide and `n` deep, their first at the elbow.
    fn crosses_own(tip: P, elbow: P, right: bool, w: f64, n: usize) -> bool {
        let x0 = if right { elbow[0] + 3.0 } else { elbow[0] - 3.0 - w };
        let lines = ([x0, elbow[1] - 0.5 * H_DIM], [x0 + w, elbow[1] + 0.5 * H_DIM + 4.0 * (n.max(1) - 1) as f64]);
        segment_hits_box(tip, elbow, lines, 0.3)
    }

    /// Try a fixed tip, first aiming square to the feature, then threading gaps between lettering.
    pub(super) fn callout(&mut self, tip: P, aim: P, note: Callout<'_>) -> Result<(), String> {
        let angles = [45.0, 135.0, -45.0, -135.0, 20.0, 160.0, -20.0, -160.0, 70.0, 110.0, -70.0, -110.0];
        let reaches = [10.0, 14.0, 19.0, 25.0, 32.0, 40.0, 50.0, 62.0, 76.0, 92.0, 110.0, 130.0, 155.0];
        let first = (-aim[1]).atan2(aim[0]).to_degrees();
        let preferred = reaches.into_iter().flat_map(|r| std::iter::once(first).chain(angles).map(move |a| (r, a)));
        let gaps = reaches.into_iter().flat_map(|r| (0..36).map(|k| -175.0 + 10.0 * k as f64).filter(|a| !angles.contains(a)).map(move |a| (r, a)));
        // Relax clearance from dimension lines, then other leaders/holes, then try a dogleg around lettering.
        for route in [
            Route::Straight(Clear::All),
            Route::Straight(Clear::Strict),
            Route::Straight(Clear::TextOnly),
            Route::Detour(Clear::All),
            Route::Detour(Clear::Strict),
            Route::Detour(Clear::TextOnly),
        ] {
            for (reach, angle) in preferred.clone().chain(gaps.clone()) {
                let (sin, cos) = angle.to_radians().sin_cos();
                let elbow = [tip[0] + reach * cos, tip[1] - reach * sin];
                if self.place_callout(note, tip, elbow, cos >= 0.0, route) {
                    return Ok(());
                }
            }
        }
        Err(format!("No clear leader for '{}'. Use a larger sheet or omit the detail view with --no-detail.", note.lines.join(" / ")))
    }

    pub(super) fn callout_along(&mut self, tip: P, way: P, reach: f64, note: Callout<'_>, clear: Clear) -> bool {
        let elbow = add(tip, mul(way, reach));
        let pref_right = way[0] >= 0.0;
        // Steep leaders (|way[0]| < 0.85) may turn their horizontal shoulder either way if the
        // preferred side is occupied.
        let dirs: &[bool] = if way[0].abs() < 0.85 { &[pref_right, !pref_right] } else { &[pref_right] };
        dirs.iter().any(|&right| !Self::crosses_own(tip, elbow, right, note.width, note.lines.len()) && self.place_callout(note, tip, elbow, right, Route::Straight(clear)))
    }

    fn place_callout(&mut self, note: Callout<'_>, tip: P, elbow: P, right: bool, route: Route) -> bool {
        let (lo, hi) = self.frame;
        let w = note.width;
        let tall = 4.0 * note.lines.len() as f64;
        let shoulder = [elbow[0] + if right { 2.2 } else { -2.2 }, elbow[1]];
        let x0 = if right { elbow[0] } else { elbow[0] - 3.0 - w };
        let boxed = ([x0, elbow[1] - 3.2], [x0 + 3.0 + w, elbow[1] - 3.2 + tall + 0.6]);
        if boxed.0[0] < lo[0] + 2.0
            || boxed.1[0] > hi[0] - 2.0
            || boxed.0[1] < lo[1] + 2.0
            || boxed.1[1] > hi[1] - 2.0
            || self.taken.iter().any(|t| overlap(*t, boxed, 1.5))
            || matches!(route, Route::Straight(clear) if !self.leader_clear(tip, elbow, shoulder, clear))
        {
            return false;
        }
        // A row of dimensions can block every straight route. The corner that
        // clears the row may belong to a label the straight line never hits.
        let start = if let Route::Detour(clear) = route {
            let length = |p| dist(tip, p) + dist(p, elbow);
            let via = self
                .no_cross
                .iter()
                .flat_map(|&(a, b)| [a[0] - 1.0, b[0] + 1.0].into_iter().flat_map(move |x| [[x, a[1] - 1.0], [x, b[1] + 1.0]]))
                .filter(|&p| {
                    // Leave room for the arrowhead and stay inside the frame.
                    dist(p, tip) >= 3.0
                        && dot(sub(p, tip), sub(elbow, tip)) > 0.0
                        && (0..2).all(|i| lo[i] + 2.0 <= p[i] && p[i] <= hi[i] - 2.0)
                        && !segment_hits_box(tip, p, boxed, 0.0)
                        && !Self::crosses_own(p, elbow, right, w, note.lines.len())
                        && self.leader_clear(tip, p, elbow, clear)
                })
                .min_by(|&a, &b| length(a).total_cmp(&length(b)));
            let Some(p) = via else { return false };
            self.sheet.line(tip, p, Layer::Dimension);
            self.take_line(tip, p);
            self.leaders.push((tip, p));
            p
        } else {
            tip
        };
        let s = &mut self.sheet;
        s.line(start, elbow, Layer::Dimension);
        s.line(elbow, shoulder, Layer::Dimension);
        s.arrow(tip, sub(tip, if start == tip { elbow } else { start }), Layer::Dimension);
        for (i, line) in note.lines.iter().enumerate() {
            let x = if right { shoulder[0] + 0.8 } else { shoulder[0] - 0.8 };
            s.text([x, elbow[1] + 0.5 * H_DIM + 4.0 * i as f64], H_DIM, line.as_str(), if right { Anchor::Start } else { Anchor::End }, Layer::Dimension);
        }
        self.take_leader(start, elbow, shoulder);
        self.taken.push(boxed);
        self.no_cross.push(boxed);
        true
    }

    /// The seen curve of a view nearest a point (a line, an arc, a circle or a free curve), the
    /// point of it a leader meets, and the way the leader leaves, square to the curve there. On a
    /// line or an arc the point is kept a seventh of its length off each end, so it never reads
    /// as pointing at the next edge. The leader leaves on the side the asked point is; for a
    /// point on the curve, outward from a circle's centre, or away from the view's middle.
    fn foot(v: &Placed, at: P) -> Option<(P, P)> {
        use std::f64::consts::TAU;
        let curve = v.view.curves.iter().filter(|c| c.visible).min_by(|x, y| x.prim.distance(at).total_cmp(&y.prim.distance(at)))?;
        let on_line = |a: P, b: P, keep: f64| {
            let run = sub(b, a);
            let t = (dot(sub(at, a), run) / dot(run, run).max(1e-300)).clamp(keep, 1.0 - keep);
            (add(a, mul(run, t)), perp(unit(run)), false)
        };
        // The point on the curve, the curve's normal there, and whether that normal is a radius.
        let (q, mut n, round) = match &curve.prim {
            Prim::Line { a, b } => on_line(*a, *b, 1.0 / 7.0),
            Prim::Circle { c, r } => {
                let dir = if dist(at, *c) > 1e-9 { unit(sub(at, *c)) } else { [1.0, 0.0] };
                (add(*c, mul(dir, *r)), dir, true)
            }
            Prim::Arc { c, r, a0, a1 } => {
                let (sweep, turn) = (a1 - a0, (angle_of(*c, at) - a0).rem_euclid(TAU));
                // Past the arc's end, the nearer end.
                let turn = if turn <= sweep {
                    turn
                } else if turn - sweep < TAU - turn {
                    sweep
                } else {
                    0.0
                };
                let dir = polar([0.0, 0.0], 1.0, a0 + turn.clamp(sweep / 7.0, sweep * 6.0 / 7.0));
                (add(*c, mul(dir, *r)), dir, true)
            }
            Prim::Poly { pts, closed } => {
                let mut pts = pts.clone();
                if *closed {
                    pts.push(pts[0]);
                }
                let w = pts.windows(2).min_by(|x, y| (Prim::Line { a: x[0], b: x[1] }).distance(at).total_cmp(&(Prim::Line { a: y[0], b: y[1] }).distance(at)))?;
                on_line(w[0], w[1], 0.0)
            }
        };
        let off = dot(sub(at, q), n);
        let (lo, hi) = (v.view.lo, v.view.hi);
        if off < -1e-6 || (off.abs() <= 1e-6 && !round && dot(n, sub(q, lerp(lo, hi, 0.5))) < 0.0) {
            n = mul(n, -1.0);
        }
        // Up in the view is up the sheet.
        Some((v.at(q), [n[0], -n[1]]))
    }

    /// Where a mark asked for at `at` may stand: its `foot`, then along the same straight edge
    /// either way, which it marks as well, where something is in the way there: never past where
    /// another edge meets it, and not at all in an assembly, where past that is another part.
    fn feet(&self, v: &Placed, at: P) -> Vec<(P, P)> {
        let Some(first) = Self::foot(v, at) else { return Vec::new() };
        if self.assembly {
            return vec![first];
        }
        let along = perp(first.1);
        let meets: Vec<P> = v.view.curves.iter().filter(|c| c.visible).filter_map(|c| c.prim.ends()).flat_map(|(a, b)| [v.at(a), v.at(b)]).collect();
        let whole = |p: P| !meets.iter().any(|m| Prim::Line { a: first.0, b: p }.distance(*m) < 1e-3);
        let near = |p: P| [(p[0] - v.origin[0]) / v.scale, (v.origin[1] - p[1]) / v.scale];
        let on_line =
            v.view.curves.iter().filter(|c| c.visible && matches!(c.prim, Prim::Line { .. })).map(|c| c.prim.to_sheet(v.scale, v.origin)).find(|l| l.distance(first.0) < 1e-6);
        let slid = [4.0, -4.0, 8.0, -8.0, 12.0, -12.0, 17.0, -17.0, 23.0, -23.0].map(|d| add(first.0, mul(along, d)));
        let slid = slid
            .into_iter()
            .filter(|p| whole(*p) && on_line.as_ref().is_some_and(|l| l.distance(*p) < 1e-6))
            .filter_map(|p| Self::foot(v, near(p)).filter(|(q, _)| dist(*q, p) < 1e-6));
        std::iter::once(first).chain(slid.map(|(q, _)| (q, first.1)).collect::<Vec<_>>()).collect()
    }

    /// Whether a mark's leader or stem from `a` to `b` runs through no lettering or framed block.
    fn runs_clear(&self, a: P, b: P) -> bool {
        !self.no_cross.iter().any(|t| segment_hits_box(a, b, *t, 0.3))
    }

    /// Check both ends before placing either. A control and its datum must
    /// identify distinct cylinders on the same nominal axis in one end view.
    pub(super) fn marks(&mut self, model: &Model, views: &[Placed], rows: &[super::BomRow], called: &[(String, crate::features::Hole)], opts: &Options) -> Result<(), DrawError> {
        let mut axes = vec![None; opts.datums.len()];
        for g in &opts.gdt {
            let v = views.iter().find(|v| v.name == g.view).ok_or_else(|| format!("no view '{}' for a tolerance frame: front, top or right", g.view))?;
            let axis = if g.characteristic == "coaxiality" {
                let (i, datum) = opts.datums.iter().enumerate().find(|(_, d)| d.letter.eq_ignore_ascii_case(&g.datums[0])).expect("checked by marks_stand");
                let cylinder = |what: &str, at: P| {
                    let (centre, radius, part) = crate::features::cylinder_at(model, &v.view, at).ok_or_else(|| {
                        DrawError::Input(format!(
                            "--gdt: coaxiality {what} at {at:?} in view '{}' needs one cylindrical wall: name a point on its full visible circular rim, seen end-on",
                            v.name
                        ))
                    })?;
                    // A tapped pilot or nominal placeholder does not name
                    // a finished cylinder. Other steps remain available.
                    if called.iter().any(|(name, h)| {
                        *name == v.name
                            && h.thread.is_some()
                            && h.at.iter().any(|&p| dist(p, centre) <= 1e-5 * model.extent())
                            && super::threads::threaded_bore(h).is_some_and(|(dia, _)| crate::features::same_size(dia, 2.0 * radius))
                    }) {
                        return Err(DrawError::Input(format!("--gdt: coaxiality {what} at {at:?} in view '{}' names a threaded bore: choose a plain cylinder", v.name)));
                    }
                    let item = self.assembly.then(|| rows.iter().find(|row| row.parts.contains(&part)).expect("every part has a row").item);
                    Ok::<_, DrawError>(Axis { centre, radius, item })
                };
                let target = cylinder("feature", g.at)?;
                let reference = cylinder(&format!("datum {}", datum.letter), datum.at)?;
                // Only the curve fit's numerical uncertainty, never the requested shop tolerance.
                if dist(target.centre, reference.centre) > 2e-7 * model.extent() || (target.radius - reference.radius).abs() * v.scale <= Layer::Visible.width() {
                    return Err(DrawError::Input(format!(
                        "--gdt: coaxiality needs two distinct cylinders with the same nominal centre in view '{}', one for datum {}",
                        v.name, datum.letter
                    )));
                }
                if self.assembly && axes[i].is_none() {
                    let c = v.at(target.centre);
                    self.sheet.centre_mark(c, target.radius.max(reference.radius) * v.scale + 2.0);
                    self.take_mark(c);
                }
                axes[i] = Some(reference);
                Some(target)
            } else {
                None
            };
            self.gdt(v, g, axis)?;
        }
        for (d, axis) in opts.datums.iter().zip(axes) {
            let v = views.iter().find(|v| v.name == d.view).ok_or_else(|| format!("no view '{}' for a datum: front, top or right", d.view))?;
            self.datum(v, d, axis)?;
        }
        Ok(())
    }

    /// Edge marks can face either way. A mark on a diameter must face out.
    fn mark_feet(&mut self, v: &Placed, at: P, axis: Option<Axis>) -> Result<Vec<(P, P)>, String> {
        if let Some(rim) = axis {
            return self.axis_feet(v, rim);
        }
        Ok(self.feet(v, at).into_iter().flat_map(|(p, n)| [(p, n), (p, mul(n, -1.0))]).collect())
    }

    /// A feature control frame: the characteristic's symbol, its tolerance and its datums, each
    /// boxed, with a leader square to the edge it marks.
    fn gdt(&mut self, v: &Placed, g: &Gdt, axis: Option<Axis>) -> Result<(), String> {
        let feet = self.mark_feet(v, g.at, axis)?;
        if feet.is_empty() {
            return Err(format!("no seen edge in view '{}' for a tolerance frame", g.view));
        }
        let tolerance = if axis.is_some() { format!("Ø{}", zone_diameter(g)) } else { g.tolerance.to_uppercase() };
        let cells: Vec<String> = std::iter::once(String::new()).chain([tolerance]).chain(g.datums.iter().map(|d| d.to_uppercase())).collect();
        let widths: Vec<f64> = cells.iter().enumerate().map(|(i, t)| if i == 0 { FRAME } else { (text::width(t, H_DIM) + 2.0).max(FRAME) }).collect();
        let (w, tall) = (widths.iter().sum::<f64>(), FRAME);
        // Out the way the edge faces first; where that has no room (a point asked just inside
        // an edge faces into the view), the other way.
        let ways = |(foot, out): (P, P)| [12.0, 16.0, 21.0, 27.0, 34.0, 42.0, 52.0, 64.0].map(|r| (foot, out, r));
        for (foot, out, reach) in feet.into_iter().flat_map(ways) {
            let elbow = add(foot, mul(out, reach));
            let right = out[0] >= 0.0;
            let x0 = if right { elbow[0] + 3.0 } else { elbow[0] - 3.0 - w };
            let boxed = ([x0, elbow[1] - 0.5 * tall], [x0 + w, elbow[1] + 0.5 * tall]);
            if !self.fits(boxed, 1.5) || !self.runs_clear(foot, elbow) {
                continue;
            }
            let s = &mut self.sheet;
            s.line(foot, elbow, Layer::Dimension);
            s.line(elbow, [if right { boxed.0[0] } else { boxed.1[0] }, elbow[1]], Layer::Dimension);
            s.arrow(foot, mul(out, -1.0), Layer::Dimension);
            s.rect(boxed.0, boxed.1, Layer::Dimension);
            let mut x = x0;
            for (i, (cell, cw)) in cells.iter().zip(&widths).enumerate() {
                if i > 0 {
                    s.line([x, boxed.0[1]], [x, boxed.1[1]], Layer::Dimension);
                    s.text([x + 0.5 * cw, elbow[1] + 0.5 * H_DIM], H_DIM, cell.as_str(), Anchor::Middle, Layer::Dimension);
                } else {
                    for prim in characteristic(&g.characteristic, [x + 0.5 * cw, elbow[1]]).ok_or_else(|| format!("no geometric characteristic '{}'", g.characteristic))? {
                        s.stroke(prim, Layer::Dimension);
                    }
                }
                x += cw;
            }
            self.take_line(foot, elbow);
            self.leaders.push((foot, elbow));
            self.taken.push(boxed);
            self.no_cross.push(boxed);
            return Ok(());
        }
        if axis.is_some() {
            return Err(format!("no clear room for the coaxiality frame on its diameter in view '{}': name a larger sheet", g.view));
        }
        Err(format!("no clear room for the tolerance frame at {:?} in view '{}': name another point of its edge, or a larger sheet", g.at, g.view))
    }

    /// A datum feature: a filled triangle on the edge, its base on it, and the boxed letter on a
    /// stem as long as it takes to find room. An error where the view has no seen edge or the
    /// sheet no room: a datum asked for is never dropped.
    fn datum(&mut self, v: &Placed, d: &Datum, axis: Option<Axis>) -> Result<(), String> {
        let feet = self.mark_feet(v, d.at, axis)?;
        if feet.is_empty() {
            return Err(format!("no seen edge in view '{}' for datum {}", d.view, d.letter));
        }
        // Out the way the edge faces first, then the other way; then along the edge.
        let ways = |(foot, out): (P, P)| [9.0, 13.0, 18.0, 24.0, 31.0].map(|r| (foot, out, r));
        let stem = feet.into_iter().flat_map(ways).find(|&(foot, o, reach)| {
            let c = add(foot, mul(o, reach));
            self.runs_clear(foot, c) && self.fits(([c[0] - 0.5 * FRAME, c[1] - 0.5 * FRAME], [c[0] + 0.5 * FRAME, c[1] + 0.5 * FRAME]), 1.5)
        });
        if axis.is_some() && stem.is_none() {
            return Err(format!("no clear room for datum {} on its diameter in view '{}': name a larger sheet", d.letter, d.view));
        }
        let (foot, out, reach) =
            stem.ok_or_else(|| format!("no clear room for datum {} at {:?} in view '{}': name another point of its edge, or a larger sheet", d.letter, d.at, d.view))?;
        let across = mul(perp(out), 1.4);
        let apex = add(foot, mul(out, 2.4));
        let s = &mut self.sheet;
        s.items.push(crate::sheet::Item::Fill { pts: vec![sub(foot, across), apex, add(foot, across)], layer: Layer::Dimension });
        let centre = add(foot, mul(out, reach));
        s.line(apex, add(foot, mul(out, reach - 0.5 * FRAME)), Layer::Dimension);
        s.rect([centre[0] - 0.5 * FRAME, centre[1] - 0.5 * FRAME], [centre[0] + 0.5 * FRAME, centre[1] + 0.5 * FRAME], Layer::Dimension);
        s.text([centre[0], centre[1] + 0.5 * H_DIM], H_DIM, d.letter.to_uppercase(), Anchor::Middle, Layer::Dimension);
        self.take_line(apex, add(foot, mul(out, reach - 0.5 * FRAME)));
        self.leaders.push((apex, add(foot, mul(out, reach - 0.5 * FRAME))));
        self.taken.push(([centre[0] - 0.5 * FRAME, centre[1] - 0.5 * FRAME], [centre[0] + 0.5 * FRAME, centre[1] + 0.5 * FRAME]));
        self.no_cross.push(([centre[0] - 0.5 * FRAME, centre[1] - 0.5 * FRAME], [centre[0] + 0.5 * FRAME, centre[1] + 0.5 * FRAME]));
        Ok(())
    }
}

/// Whether the tolerance frames and datums asked for can stand together: each datum lettered once,
/// and each a frame names lettered.
pub(super) fn marks_stand(gdt: &[Gdt], datums: &[Datum]) -> Result<(), String> {
    let bad = |l: &str| l.is_empty() || !l.chars().all(|c| c.is_ascii_alphabetic()) || text::width(&l.to_uppercase(), H_DIM) > FRAME - 0.8;
    if let Some(d) = datums.iter().find(|d| bad(&d.letter)) {
        return Err(format!("--datum: '{}' is no datum's name: one letter, or one twice (AA)", d.letter));
    }
    let known: Vec<String> = datums.iter().map(|d| d.letter.to_uppercase()).collect();
    if let Some(twice) = known.iter().enumerate().find_map(|(i, l)| known[..i].contains(l).then_some(l)) {
        return Err(format!("--datum: {twice} is lettered twice, on two features: give each its own letter"));
    }
    for g in gdt {
        datums_stand(g, &known)?;
        if g.characteristic == "concentricity" {
            return Err("--gdt: concentricity needs a centre point in a specified section, which an edge cannot identify. Use coaxiality only for a median line".into());
        }
        if g.characteristic != "coaxiality" {
            continue;
        }
        if g.datums.len() != 1 || !matches!(g.view.as_str(), "front" | "top" | "right") || !datums.iter().any(|d| d.letter.eq_ignore_ascii_case(&g.datums[0]) && d.view == g.view) {
            return Err("--gdt: coaxiality supports one unmodified datum axis in the same front, top or right view".into());
        }
        let d = zone_diameter(g);
        if !d.chars().all(|c| c.is_ascii_digit() || c == '.') || !d.parse::<f64>().is_ok_and(|x| x.is_finite() && x > 0.0) {
            return Err("--gdt: coaxiality needs a positive decimal zone diameter in mm".into());
        }
    }
    Ok(())
}

/// A plain number for coaxiality specifies the zone diameter in mm.
fn zone_diameter(g: &Gdt) -> &str {
    g.tolerance.strip_prefix(['Ø', 'ø', '⌀']).unwrap_or(&g.tolerance)
}

/// A tolerance frame's height, and a datum's box: twice its lettering's (ISO 7083).
const FRAME: f64 = 2.0 * H_DIM;

/// The datums a frame names, against its characteristic (ISO 1101) and the `known` letters on the
/// sheet: a form has none, an orientation or a coaxiality one at least, and each is on the sheet.
fn datums_stand(g: &Gdt, known: &[String]) -> Result<(), String> {
    let (name, count) = (&g.characteristic, g.datums.len());
    match name.as_str() {
        "flatness" | "circularity" | "roundness" if count > 0 => return Err(format!("--gdt: {name} is a tolerance of form and refers to no datum, not {}", g.datums.join(", "))),
        "perpendicularity" | "parallelism" | "concentricity" | "coaxiality" if count == 0 => {
            return Err(format!("--gdt: {name} is held to a datum: name one, {name}:{}:A", g.tolerance));
        }
        _ => {}
    }
    for letter in g.datums.iter().flat_map(|d| d.split('-')) {
        // A datum's letters, and any modifiers in brackets after them; `A-B` is a common datum of two.
        let name_end = letter.find('(').unwrap_or(letter.len());
        let (letters, modifiers) = letter.split_at(name_end);
        let modified = modifiers.split_inclusive(')').all(|m| ["(M)", "(L)", "(P)"].contains(&m.to_uppercase().as_str()));
        if letters.is_empty() || !letters.chars().all(|c| c.is_ascii_alphabetic()) || !modified {
            return Err(format!(
                "--gdt: '{}' is no datum: name each by its letter, one to a colon ({name}:{}:A:B), a common one A-B, modified A(M)",
                g.datums.join(":"),
                g.tolerance
            ));
        }
        if !known.contains(&letters.to_uppercase()) {
            return Err(format!("--gdt: {name} refers to datum {letters}, which nothing on the sheet is: letter it with --datum VIEW:X,Y:{letters}"));
        }
    }
    Ok(())
}

/// A geometric characteristic's symbol about a centre (ASME Y14.5 / ISO 1101), for a cell `FRAME` square.
fn characteristic(name: &str, c: P) -> Option<Vec<Prim>> {
    let l = |a: P, b: P| Prim::Line { a: add(c, mul(a, 0.8)), b: add(c, mul(b, 0.8)) };
    let o = |r: f64| Prim::Circle { c, r: 0.8 * r };
    Some(match name {
        "flatness" => vec![Prim::Poly { pts: [[-2.2, 1.2], [-0.8, -1.2], [2.2, -1.2], [0.8, 1.2]].iter().map(|p| add(c, mul(*p, 0.8))).collect(), closed: true }],
        "perpendicularity" => vec![l([-2.0, 1.6], [2.0, 1.6]), l([0.0, 1.6], [0.0, -1.8])],
        "parallelism" => vec![l([-1.8, 1.6], [-0.4, -1.6]), l([0.4, 1.6], [1.8, -1.6])],
        "position" => vec![o(1.3), l([-2.2, 0.0], [2.2, 0.0]), l([0.0, -2.2], [0.0, 2.2])],
        "circularity" | "roundness" => vec![o(1.7)],
        "coaxiality" => vec![o(1.9), o(0.9)],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Sheet;

    #[test]
    fn a_blocked_callout_is_reported_without_drawing_through_text() {
        // A view fills the left side. A column of lettering separates it from all free space.
        let frame = ([0.0, 0.0], [100.0, 60.0]);
        let column = ([40.0, 0.0], [48.0, 60.0]);
        let mut c = Composer {
            figure_height: H_DIM,
            precision: Default::default(),
            comma: false,
            assembly: false,
            sheet: Sheet::new("test", 100.0, 60.0),
            taken: vec![(frame.0, column.1)],
            no_cross: vec![column],
            rims: vec![],
            leaders: vec![],
            dim_lines: vec![],
            arrow_dim_lines: vec![],
            frame,
        };
        let blocked = c.callout([30.0, 30.0], [1.0, 0.0], Callout::new(&["Ø12 THRU".into()]));
        assert!(blocked.unwrap_err().contains("Ø12 THRU"));
        assert!(c.sheet.items.is_empty());
    }
}
