//! Bores that break out through a side of the part, whatever process makes them.

use super::geom::{PartField, Sample, axpy, basis, cross, dist, dot, norm, normalize, scale, sub};
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt};
use ink_core::V3;
use ink_core::interval::I;
use rayon::prelude::*;
use std::sync::Arc;

/// How far off the wall a curvature probe starts, and how far it looks: it reads arcs of up to
/// about 40 mm radius (it meets the wall again `2 sqrt(2 R PROBE_MM)` along).
const PROBE_MM: f64 = 0.05;
const PROBE_REACH_MM: f64 = 4.0;
/// A bore's wall runs straight along its axis: this far each way (mm), to this error.
const STRAIGHT_MM: f64 = 0.1;
const STRAIGHT_TOL_MM: f64 = 1e-4;
/// Most a bore's radius may grow per mm along it: past a core's draft, short of any countersink.
const TAPER: f64 = 0.1;
/// How far off its circle a round wall may be, in radii: a 40-sided hole is within this.
const ROUND_FIT: f64 = 0.005;
/// Steps along a bore's wall where its solid is not certain in one piece: a slot narrower than
/// this across a bore does not end it.
const LINE_STEP_MM: f64 = 0.2;
/// Directions a section is read in.
const N: usize = 72;
const STEP: f64 = std::f64::consts::TAU / N as f64;
/// A face within a degree of the axis (the sine of it) is a side: no bore goes in or out through it.
const MOUTH_MIN_SLOPE: f64 = 0.02;
/// A rim goes from one face onto another where the normal turns this much (the cosine) at once.
const CREASE_COS: f64 = 0.966;
/// Two faces the axis leaves through within this many radii of each other (a ridge) are one mouth.
const RIDGE: f64 = 0.05;

/// Bores of a printed part, or across a turned one, that break out through a side. A milled bore lies along a setup, a
/// printed one along any line: two normals of one cylinder are square to its axis, however the
/// probe between them ran.
pub(super) fn printed_breakouts(ctx: &PartCtx, field: &PartField, samples: &[Sample], min_wall: f64, pfx: &str) -> (Vec<DfmDiagnostic>, Vec<Arc<Rim>>) {
    let (rims, walls) = trace_bores(field, samples);
    let sections: Vec<RoundHoleHit> = walls.into_par_iter().flat_map_iter(|(h, on_wall)| sections(field, h, on_wall, min_wall)).collect();
    let bitten: Vec<_> = rims
        .par_iter()
        .filter_map(|r| {
            let mut d = r.bitten(field, min_wall, pfx)?;
            functional(ctx, field, &RoundHoleHit { center: d.location_mm, ..r.bore.clone() }, &mut d);
            Some((r.bore.axis, d))
        })
        .collect();
    (breakouts(ctx, field, &sections, bitten, min_wall, pfx), rims)
}

/// Trace each distinct rim once. A powder-vent recheck needs the
/// passages alone, without measuring breakout distances a second time.
pub(super) fn trace_bores(field: &PartField, samples: &[Sample]) -> (Vec<Arc<Rim>>, Vec<(RoundHoleHit, V3)>) {
    let mut lines: Vec<Vec<(RoundHoleHit, V3)>> = Vec::new();
    for (h, on_wall) in round_walls(field, samples) {
        match lines.iter_mut().find(|l| l[0].0.coaxial(&h)) {
            Some(l) => l.push((h, on_wall)),
            None => lines.push(vec![(h, on_wall)]),
        }
    }
    // Each stretch of wall on one axis is followed round once.
    let traced = |line: Vec<(RoundHoleHit, V3)>| {
        let mut rims: Vec<Arc<Rim>> = Vec::new();
        let mut walls: Vec<(RoundHoleHit, V3)> = Vec::new();
        for (h, on_wall) in line {
            let known = rims.iter().find(|r| r.holds(on_wall)).cloned();
            let rim = known.unwrap_or_else(|| {
                rims.push(Arc::new(Rim::trace(field, &h, on_wall)));
                rims[rims.len() - 1].clone()
            });
            if rim.is_bore && !rim.ends_at(on_wall) {
                // Directions are counted about the rim's own axis.
                walls.push((RoundHoleHit { axis: rim.bore.axis, rim: Some(rim), ..h }, on_wall));
            }
        }
        rims.retain(|r| r.is_bore);
        (rims, walls)
    };
    let (rims, walls): (Vec<Vec<Arc<Rim>>>, Vec<Vec<(RoundHoleHit, V3)>>) = lines.into_par_iter().map(traced).unzip();
    (rims.concat(), walls.concat())
}

/// The round walls under `samples`, square to their axes, each with the point of it sampled.
fn round_walls(field: &PartField, samples: &[Sample]) -> Vec<(RoundHoleHit, V3)> {
    samples
        .par_iter()
        .filter(|s| !s.crease)
        .map_init(Vec::new, |slots, s| {
            let (u, v) = basis(s.n);
            [u, scale(u, -1.0), v, scale(v, -1.0)].into_iter().find_map(|along| {
                let turn = field.concave_radius(s.p, s.n, along, PROBE_MM, PROBE_REACH_MM, slots).filter(|h| !h.is_sharp)?;
                let axis = normalize(cross(s.n, turn.hit_normal))?;
                let beside: Vec<V3> = [STRAIGHT_MM, -STRAIGHT_MM]
                    .into_iter()
                    .map(|d| axpy(s.p, d, axis))
                    .filter(|&q| field.f(q).abs() < STRAIGHT_TOL_MM && field.normal(q).is_some_and(|n| dot(n, s.n) > 1.0 - 1e-6))
                    .collect();
                // Square to the axis, the turn is the bore's own circle, and no wider or tighter
                // beside it: a cone (a countersink, a thread's flank) runs straight too, but opens out.
                let round = cross(axis, s.n);
                [round, scale(round, -1.0)].into_iter().find_map(|t| {
                    let h = field.concave_radius(s.p, s.n, t, PROBE_MM, PROBE_REACH_MM, slots)?;
                    let center = axpy(h.hit, h.radius, h.hit_normal);
                    let same = |q: &V3| {
                        field.concave_radius(*q, s.n, t, PROBE_MM, PROBE_REACH_MM, slots).is_some_and(|o| (o.radius - h.radius).abs() <= TAPER * STRAIGHT_MM + 1e-3 * h.radius)
                    };
                    (!h.is_sharp && h.radius >= 0.5 && field.f(center) >= 0.5 * h.radius && beside.iter().any(same))
                        .then_some((RoundHoleHit { axis, center, radius: h.radius, lean: [0.0; 3], rim: None }, s.p))
                })
            })
        })
        .flatten()
        .collect()
}

/// The sections to read a round wall in at `on_wall`: square to its axis, unless the bore's own
/// mouth cuts that one. A slanted bore is read parallel to its mouth instead, where the mouth
/// neither opens the section nor thins what is left beside a side it breaks out of. A mouth that is
/// no plane (a rounded rim, a tube's outside) leaves the square section, its openings told apart.
fn sections(field: &PartField, square: RoundHoleHit, on_wall: V3, min_wall: f64) -> Vec<RoundHoleHit> {
    let axis = square.axis;
    let rim = square.rim.clone();
    let mouths = |h: &RoundHoleHit| -> Vec<Lip> { [PROBE_MM, min_wall].iter().flat_map(|&dr| h.lips(field, dr)).filter(|l| l.mouth).collect() };
    let found = mouths(&square);
    let mut planes: Vec<V3> = Vec::new();
    for l in &found {
        if planes.iter().all(|f| dot(*f, l.normal).abs() < 0.999) && square.ends_on(field, l.on, l.normal) {
            planes.push(l.normal);
        }
    }
    // The station is in the plane of the bore's own end.
    if planes.iter().any(|n| dot(*n, axis).abs() > 1.0 - 1e-6) {
        return Vec::new();
    }
    let along = planes.into_iter().map(|n| {
        let up = dot(n, axis);
        let center = axpy(square.center, dot(n, sub(on_wall, square.center)) / up, axis);
        let h = RoundHoleHit { center, lean: axpy(scale(n, 1.0 / up), -1.0, axis), ..square.clone() };
        let cut = !mouths(&h).is_empty();
        RoundHoleHit { rim: rim.clone().filter(|_| cut), ..h }
    });
    // Two mouths that are not parallel can leave no section clear of both.
    let (cut, clear): (Vec<_>, Vec<_>) = along.partition(|h| h.rim.is_some());
    if !clear.is_empty() {
        clear
    } else if !cut.is_empty() {
        cut
    } else {
        vec![RoundHoleHit { rim: rim.filter(|_| !found.is_empty()), ..square }]
    }
}

/// One section of a round wall: a whole bore or an arc of one.
#[derive(Clone)]
pub(super) struct RoundHoleHit {
    pub(super) axis: V3,
    /// Where the section crosses the axis.
    pub(super) center: V3,
    pub(super) radius: f64,
    /// How the section leans: a step along `d`, square to the axis, is `-dot(lean, d)` along it.
    pub(super) lean: V3,
    /// Where the bore ends, if a mouth of it cuts the section: that opening is not a side's.
    pub(super) rim: Option<Arc<Rim>>,
}

/// Where one line of a bore's wall ends: how far along the axis from the rim's centre, and the
/// outward normal of the face there.
#[derive(Clone, Copy)]
struct End {
    along: f64,
    normal: V3,
}

/// Where the wall of a bore ends, on lines all round it just outside its surface.
///
/// The mouth is the face most of the rim lies on, flat or curved, at any slope: a hole through a
/// roof or a round bar has one smooth rim. Past a crease another face can cut the rim short (the
/// side of the part, a bevel): there the bore breaks out through it, however steeply it is met.
pub(super) struct Rim {
    bore: RoundHoleHit,
    /// `[against the axis, along it]` at each direction; `None` where there is no wall at all.
    ends: [[Option<End>; N]; 2],
    /// The wall ends there on a side it breaks out through.
    side: [[bool; N]; 2],
    /// The wall goes more than half way round: not a fillet, a cradle or a slot's end.
    is_bore: bool,
}

pub(super) struct Passage {
    pub center: V3,
    pub axis: V3,
    pub radius: f64,
    /// On the axis just beyond each lip, including oblique mouths.
    pub lips: [V3; 2],
}

impl Rim {
    /// A plane within a round wall, clear air past both rims. A blind
    /// pocket has material at the centre of its closed end.
    pub(super) fn passage(&self, field: &PartField) -> Option<Passage> {
        let h = &self.bore;
        let [lo, hi] = [0, 1].map(|k| self.ends[k].iter().map(|v| v.map(|e| e.along)).collect::<Option<Vec<_>>>());
        let (lo, hi) = (lo?, hi?);
        // On a slanted face the common cylinder stops inside the wall.
        // Opposite rim points straddle the plane's intersection with the axis.
        let lips = [(&lo, -1.), (&hi, 1.)].map(|(ring, sign)| axpy(h.center, ring.iter().sum::<f64>() / N as f64 + sign * PROBE_MM, h.axis));
        let lo = lo.into_iter().reduce(f64::max)?;
        let hi = hi.into_iter().reduce(f64::min)?;
        let z = lo.midpoint(hi);
        if hi - lo < 2. * PROBE_MM || !(0..N).all(|k| self.has_wall(field, k, z)) {
            return None;
        }
        let p = axpy(h.center, z, h.axis);
        let mut slots = vec![];
        let lip = (hi - lo) * 0.5 + PROBE_MM;
        for sign in [-1., 1.] {
            if field.march(p, scale(h.axis, sign), 0., lip, false, &mut slots).is_some() {
                return None;
            }
        }
        // The fit locates the axis. Measure the diameter between opposite
        // walls so the fit error cannot reject an on-limit vent.
        let u = basis(h.axis).0;
        let mut diameter = 0.;
        for d in [u, scale(u, -1.)] {
            let t = field.march(p, d, 0., 2. * h.radius, false, &mut slots)?;
            diameter += field.refine_crossing(p, d, t);
        }
        Some(Passage { center: p, axis: h.axis, radius: diameter * 0.5, lips })
    }

    /// The wall's line at `theta`, from the centre's level.
    fn line(&self, theta: f64) -> V3 {
        self.bore.at(theta, PROBE_MM)
    }

    /// Is `on_wall`, of a wall [`RoundHoleHit::coaxial`] with this one, on this stretch of it?
    fn holds(&self, on_wall: V3) -> bool {
        let from = sub(on_wall, self.bore.center);
        let along = dot(from, self.bore.axis);
        let k = self.bore.direction(from);
        matches!((self.ends[0][k], self.ends[1][k]), (Some(lo), Some(hi)) if along > lo.along - 0.2 && along < hi.along + 0.2)
    }

    /// Is `on_wall` at the wall's own end? What is open there is rounding: [`Self::bitten`] reads
    /// the rim itself.
    fn ends_at(&self, on_wall: V3) -> bool {
        let from = sub(on_wall, self.bore.center);
        let (k, along) = (self.bore.direction(from), dot(from, self.bore.axis));
        self.ends.iter().any(|e| e[k].is_some_and(|e| (e.along - along).abs() < PROBE_MM))
    }

    /// Follow the wall of `bore` round from the point `on_wall`.
    fn trace(field: &PartField, bore: &RoundHoleHit, on_wall: V3) -> Rim {
        let mut rim = Rim { bore: bore.clone(), ends: [[None; N]; 2], side: [[false; N]; 2], is_bore: false };
        let from = bore.direction(sub(on_wall, bore.center));
        let mut slots = Vec::new();
        for turn in [1, N - 1] {
            let mut last: Option<(usize, [End; 2])> = None;
            for i in 0..=N / 2 {
                let k = (from + i * turn) % N;
                let guess = match last {
                    None => [-0.5 * PROBE_MM, 0.5 * PROBE_MM],
                    Some((j, ends)) => rim.carried(j, ends, k),
                };
                let found = rim.span(field, k as f64 * STEP, guess, &mut slots);
                if let Some(ends) = found {
                    last = Some((k, ends));
                } else if i == 0 {
                    break;
                }
                for (e, at) in rim.ends.iter_mut().enumerate() {
                    at[k] = at[k].or(found.map(|ends| ends[e]));
                }
            }
        }
        let wall: Vec<usize> = (0..N).filter(|&k| rim.ends[0][k].is_some()).collect();
        let round = |&&k: &&usize| {
            let mid = 0.5 * (rim.ends[0][k].unwrap().along + rim.ends[1][k].unwrap().along);
            rim.has_wall(field, k, mid)
        };
        // A cone's flank, an oval's end or a cam's are curved alike, but on no one circle.
        if 2 * wall.len() <= N || widest_gap(&wall) > N / 2 || 2 * wall.iter().filter(round).count() < wall.len() {
            return rim;
        }
        rim.is_bore = true;
        for e in 0..2 {
            rim.side[e] = rim.sides(field, e, &mut slots);
        }
        rim
    }

    /// Is the bore's own surface there, not a rib, a ball or a pin that crosses it?
    fn has_wall(&self, field: &PartField, k: usize, along: f64) -> bool {
        field.f(axpy(self.bore.at(k as f64 * STEP, 0.0), along, self.bore.axis)).abs() < (ROUND_FIT * self.bore.radius).max(1e-3)
    }

    /// The wall's extent on the line at `theta`, looked for between `guess`.
    fn span(&self, field: &PartField, theta: f64, guess: [f64; 2], slots: &mut Vec<I>) -> Option<[End; 2]> {
        let (line, axis) = (self.line(theta), self.bore.axis);
        let inside = [0.5, 0.25, 0.75, 0.1, 0.9, 0.01, 0.99].iter().map(|f| guess[0] + f * (guess[1] - guess[0])).find(|&t| field.f(axpy(line, t, axis)) < 0.0)?;
        let mut end = |sign: f64| {
            let along = inside + sign * field.leaves(axpy(line, inside, axis), scale(axis, sign), 2.0 * field.diag, LINE_STEP_MM, slots)?;
            Some(End { along, normal: field.normal(axpy(line, along, axis))? })
        };
        Some([end(-1.0)?, end(1.0)?])
    }

    /// Where the faces the line at `j` ends on would end the one at `k`.
    fn carried(&self, j: usize, ends: [End; 2], k: usize) -> [f64; 2] {
        let step = sub(self.line(j as f64 * STEP), self.line(k as f64 * STEP));
        let reach = ends[1].along - ends[0].along + self.bore.radius;
        let at = ends.map(|e| {
            let up = dot(e.normal, self.bore.axis);
            let moved = if up.abs() < MOUTH_MIN_SLOPE { 0.0 } else { dot(e.normal, step) / up };
            e.along + moved.clamp(-reach, reach)
        });
        [at[0].min(at[1]), at[0].max(at[1])]
    }

    /// Where a face met at direction `k` crosses the axis.
    fn on_axis(&self, k: usize, end: End) -> f64 {
        end.along + dot(end.normal, sub(self.line(k as f64 * STEP), self.bore.center)) / dot(end.normal, self.bore.axis)
    }

    /// Does the rim go over a crease between directions `k` and `k + 1`? A tight round turns as
    /// far, but not at once.
    fn crease(&self, field: &PartField, e: usize, k: usize, slots: &mut Vec<I>) -> bool {
        let next = (k + 1) % N;
        let both = |k: usize| Some([self.ends[0][k]?, self.ends[1][k]?]);
        let (Some(mut a), Some(mut b)) = (both(k), both(next)) else { return true };
        let (mut from, mut to) = (k as f64 * STEP, (k + 1) as f64 * STEP);
        for _ in 0..12 {
            if dot(a[e].normal, b[e].normal) > CREASE_COS {
                return false;
            }
            let mid = 0.5 * (from + to);
            let guess = [0, 1].map(|e| 0.5 * (a[e].along + b[e].along));
            let Some(m) = self.span(field, mid, guess, slots) else { return true };
            if dot(a[e].normal, m[e].normal) < dot(m[e].normal, b[e].normal) {
                (to, b) = (mid, m);
            } else {
                (from, a) = (mid, m);
            }
        }
        true
    }

    /// The directions whose wall ends on a side rather than the mouth, at one end.
    fn sides(&self, field: &PartField, e: usize, slots: &mut Vec<I>) -> [bool; N] {
        let ends = &self.ends[e];
        let breaks: Vec<usize> = (0..N).filter(|&k| ends[k].is_some() || ends[(k + 1) % N].is_some()).filter(|&k| self.crease(field, e, k, slots)).collect();
        let mut out = [false; N];
        if breaks.len() < 2 {
            return out;
        }
        // The rim face by face; pieces of one plane (a mouth cut across by a side) are one face.
        let mut faces: Vec<Vec<usize>> = Vec::new();
        for (i, &b) in breaks.iter().enumerate() {
            let n = (breaks[(i + 1) % breaks.len()] + N - b - 1) % N + 1;
            let run: Vec<usize> = (1..=n).map(|s| (b + s) % N).filter(|&k| ends[k].is_some()).collect();
            let Some(&first) = run.first() else { continue };
            let of = |k: usize| (ends[k].expect("kept above"), axpy(self.line(k as f64 * STEP), ends[k].expect("kept above").along, self.bore.axis));
            let (face, at) = of(first);
            let same = faces.iter_mut().find(|f| {
                let (g, on) = of(f[0]);
                dot(face.normal, g.normal) > 0.9999 && dot(g.normal, sub(at, on)).abs() < 0.01
            });
            match same {
                Some(f) => f.extend(run),
                None => faces.push(run),
            }
        }
        let Some(main) = (0..faces.len()).max_by_key(|&i| (faces[i].len(), std::cmp::Reverse(i))) else { return out };
        let sign = if e == 0 { -1.0 } else { 1.0 };
        for (_, face) in faces.iter().enumerate().filter(|(i, _)| *i != main) {
            // A side falls away outwards, below where the mouth would have ended the wall. A step
            // up beside the bore, a groove across its mouth or a passage it meets does not.
            let falls = |&k: &usize| {
                let end = ends[k].expect("kept above");
                let apart = |j: usize| (j + N - k) % N;
                let j = *faces[main].iter().min_by_key(|&&j| apart(j).min(N - apart(j))).expect("a face has directions");
                let mouth = ends[j].expect("kept above");
                if dot(end.normal, self.bore.axis).abs() < MOUTH_MIN_SLOPE
                    || dot(mouth.normal, self.bore.axis).abs() < MOUTH_MIN_SLOPE
                    || !self.has_wall(field, k, end.along - sign * PROBE_MM)
                {
                    return false;
                }
                let line = self.line(k as f64 * STEP);
                let level = mouth.along + dot(mouth.normal, sub(self.line(j as f64 * STEP), line)) / dot(mouth.normal, self.bore.axis);
                sign * (level - end.along) > 1e-3
                    && dot(end.normal, self.bore.ray(k as f64 * STEP)) > MOUTH_MIN_SLOPE
                    && (self.on_axis(k, end) - self.on_axis(j, mouth)).abs() > RIDGE * self.bore.radius
            };
            if 2 * face.iter().filter(|k| falls(k)).count() > face.len() {
                face.iter().for_each(|&k| out[k] = true);
            }
        }
        out
    }

    /// Is the face of normal `n`, met beside direction `k`, the mouth at its end of the bore?
    fn is_mouth(&self, k: usize, n: V3) -> bool {
        let up = dot(n, self.bore.axis);
        let e = usize::from(up > 0.0);
        let near = [k, (k + 1) % N, (k + N - 1) % N, (k + 2) % N].into_iter().filter_map(|j| Some((dot(self.ends[e][j]?.normal, n), self.side[e][j])));
        up.abs() >= MOUTH_MIN_SLOPE && near.max_by(|a, b| a.0.total_cmp(&b.0)).is_some_and(|(same, side)| same > 0.9 && !side)
    }

    /// The bore's worst break through a side that cuts its rim short, read just inside the mouth
    /// beside the crease. What is sampled of the wall need not come near it.
    fn bitten(&self, field: &PartField, min_wall: f64, pfx: &str) -> Option<DfmDiagnostic> {
        let mut slots = Vec::new();
        let worst = (0..2).filter(|&e| self.side[e].contains(&true)).map(|e| {
            let mut width = f64::INFINITY;
            let mut center = self.bore.center;
            for k in 0..N {
                let next = (k + 1) % N;
                let (Some(a), Some(b)) = (self.ends[e][k], self.ends[e][next]) else { continue };
                if self.side[e][k] == self.side[e][next] {
                    continue;
                }
                let (mut wall, mut cut) = (k as f64 * STEP, (k + 1) as f64 * STEP);
                let (mut mouth, mut face) = (a, b);
                if self.side[e][k] {
                    std::mem::swap(&mut wall, &mut cut);
                    std::mem::swap(&mut mouth, &mut face);
                }
                let away = (wall - cut).signum();
                let level = self.on_axis(if self.side[e][k] { next } else { k }, mouth);
                for _ in 0..12 {
                    let mid = 0.5 * (wall + cut);
                    let guess = [0, 1].map(|e| 0.5 * (self.ends[e][k].map_or(0.0, |x| x.along) + self.ends[e][next].map_or(0.0, |x| x.along)));
                    let on_mouth = self.span(field, mid, guess, &mut slots).is_some_and(|m| dot(m[e].normal, mouth.normal) > dot(m[e].normal, face.normal));
                    if on_mouth { wall = mid } else { cut = mid }
                }
                let up = dot(mouth.normal, self.bore.axis);
                let read = |depth: f64| {
                    let at = level - depth * up.signum();
                    let h =
                        RoundHoleHit { center: axpy(self.bore.center, at, self.bore.axis), lean: axpy(scale(mouth.normal, 1.0 / up), -1.0, self.bore.axis), ..self.bore.clone() };
                    (h.center, edge(field, &h, wall, away, min_wall, &mut slots))
                };
                let found: Vec<_> = [PROBE_MM, 0.25 * min_wall].map(read).into_iter().filter_map(|(c, w)| Some((c, w?))).collect();
                match found.first() {
                    Some(&(c, w)) if w < width => (center, width) = (c, w),
                    _ if width.is_infinite() => center = axpy(self.bore.center, level, self.bore.axis),
                    _ => {}
                }
            }
            (width, center, self.side[e].iter().filter(|&&x| x).count())
        });
        let (width, center, open) = worst.min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(finding(field, &RoundHoleHit { center, ..self.bore.clone() }, width, open, min_wall, pfx))
    }
}

/// The most directions in a row, round the circle, without one of `wall`.
fn widest_gap(wall: &[usize]) -> usize {
    wall.iter().zip(wall.iter().cycle().skip(1)).map(|(&a, &b)| (b + N - a - 1) % N + 1).max().unwrap_or(N)
}

/// Where a ring about a bore passes from material into the open.
struct Lip {
    /// Between directions `k` and `k + 1`; the point, and the outward normal of the face there.
    k: usize,
    on: V3,
    normal: V3,
    /// The face is one the bore goes in or out through, not a side it breaks out of.
    mouth: bool,
}

impl RoundHoleHit {
    /// Round walls of one radius about one axis, wherever along it.
    fn coaxial(&self, other: &Self) -> bool {
        let off = sub(other.center, self.center);
        dot(self.axis, other.axis).abs() > 1.0 - 1e-6 && (self.radius - other.radius).abs() < 0.01 && dist(off, scale(self.axis, dot(off, self.axis))) < 0.02
    }

    /// The direction nearest `d`, which need not be square to the axis.
    fn direction(&self, d: V3) -> usize {
        let (u, v) = basis(self.axis);
        (dot(d, v).atan2(dot(d, u)) / STEP).round().rem_euclid(N as f64) as usize % N
    }

    /// The radial direction at `theta` in the section, a unit square to the axis.
    fn ray(&self, theta: f64) -> V3 {
        let (u, v) = basis(self.axis);
        let d = axpy(scale(u, theta.cos()), theta.sin(), v);
        axpy(d, -dot(self.lean, d), self.axis)
    }

    fn at(&self, theta: f64, dr: f64) -> V3 {
        axpy(self.center, self.radius + dr, self.ray(theta))
    }

    fn lips(&self, field: &PartField, dr: f64) -> Vec<Lip> {
        let Some(rim) = self.rim.as_deref() else { return Vec::new() };
        let open: [bool; N] = std::array::from_fn(|k| field.f(self.at(k as f64 * STEP, dr)) > 0.0);
        (0..N)
            .filter(|&k| open[k] != open[(k + 1) % N])
            .filter_map(|k| {
                let (mut air, mut wall) = (k as f64 * STEP, (k + 1) as f64 * STEP);
                if !open[k] {
                    std::mem::swap(&mut air, &mut wall);
                }
                for _ in 0..24 {
                    let mid = 0.5 * (air + wall);
                    if field.f(self.at(mid, dr)) > 0.0 { air = mid } else { wall = mid }
                }
                let on = self.at(wall, dr);
                let normal = field.normal(on)?;
                Some(Lip { k, on, normal, mouth: rim.is_mouth(k, normal) })
            })
            .collect()
    }

    /// Does the bore's wall end on the plane through `on`, on half the lines along it or more?
    fn ends_on(&self, field: &PartField, on: V3, normal: V3) -> bool {
        let up = dot(normal, self.axis);
        let step = PROBE_MM.max(0.1 * self.radius) * up.signum();
        let ends = (0..N).step_by(3).filter(|&k| {
            let p = self.at(k as f64 * STEP, PROBE_MM);
            let end = dot(normal, sub(on, p)) / up;
            field.f(axpy(p, end - step, self.axis)) < 0.0 && field.f(axpy(p, end + step, self.axis)) > 0.0
        });
        2 * ends.count() >= N / 3
    }

    /// Which directions are open `dr` past the wall, which of those only because of a mouth, and
    /// which of `lips` are the mouth's. An opening is a side's if either of its lips is, or if there
    /// is no wall at all somewhere in it.
    fn openings(&self, field: &PartField, dr: f64, lips: &[Lip]) -> ([bool; N], [bool; N], Vec<usize>) {
        let mut open: [bool; N] = std::array::from_fn(|k| field.f(self.at(k as f64 * STEP, dr)) > 0.0);
        let (mut mouth, mut of_mouth) = ([false; N], Vec::new());
        for lip in lips.iter().filter(|l| !open[l.k]) {
            let arc: Vec<usize> = (1..N).map(|i| (lip.k + i) % N).take_while(|&k| open[k]).collect();
            let far = arc.last().and_then(|&k| lips.iter().find(|l| l.k == k));
            let bare = self.rim.as_ref().is_some_and(|r| arc.iter().any(|&k| r.ends[0][k].is_none()));
            if !bare {
                of_mouth.extend([Some(lip), far].into_iter().flatten().filter(|l| l.mouth).map(|l| l.k));
            }
            if !bare && lip.mouth && far.is_none_or(|l| l.mouth) {
                arc.iter().for_each(|&k| mouth[k] = true);
            }
        }
        (0..N).for_each(|k| open[k] &= !mouth[k]);
        (open, mouth, of_mouth)
    }
}

/// A bore meeting a side at distance d has radial wall d/cos(theta) - r.
/// A widening opening distinguishes a cut through the side from a radial
/// slit. Check the remaining wedge one wall thickness along its midline
/// (radius r + t/2), independently of the thin-wall scan's opening angle.
/// A side can be relieved over part of a bore's length only, so every station along it is
/// read, half a wall apart, its two ends among them: the middle of a bore that breaks out at
/// one end is whole.
pub(super) fn breakouts(ctx: &PartCtx, field: &PartField, hits: &[RoundHoleHit], found: Vec<(V3, DfmDiagnostic)>, min_wall: f64, pfx: &str) -> Vec<DfmDiagnostic> {
    if min_wall <= 0.0 {
        return Vec::new();
    }
    let mut groups: Vec<Vec<&RoundHoleHit>> = Vec::new();
    for hit in hits {
        if let Some(g) = groups.iter_mut().find(|g| {
            let h = g[0];
            let delta = sub(hit.center, h.center);
            dot(h.axis, hit.axis).abs() >= 0.999 && dist(h.lean, hit.lean) <= 0.01 && (hit.radius - h.radius).abs() <= 0.05 && dist(delta, scale(h.axis, dot(delta, h.axis))) <= 0.2
        }) {
            g.push(hit);
        } else {
            groups.push(vec![hit]);
        }
    }
    let mut slots = Vec::new();
    let mut findings: Vec<(V3, DfmDiagnostic)> = Vec::new();
    // One stepped hole can break out at several diameters. Report
    // its worst edge once, retaining distinct tool axes.
    let mut keep = |axis: V3, d: DfmDiagnostic| {
        let same = findings.iter_mut().find(|(a, prev)| {
            let delta = sub(d.location_mm, prev.location_mm);
            dot(axis, *a).abs() >= 0.999 && dist(delta, scale(axis, dot(axis, delta))) <= 0.2
        });
        if let Some((_, prev)) = same {
            let full = |x: &DfmDiagnostic| x.severity == DfmSeverity::Error && x.limit == 0.;
            if d.severity < prev.severity
                || (d.severity == DfmSeverity::Error && if full(&d) { !full(prev) || d.measured > prev.measured } else { !full(prev) && d.measured < prev.measured })
            {
                *prev = d;
            }
        } else {
            findings.push((axis, d));
        }
    };
    found.into_iter().for_each(|(axis, d)| keep(axis, d));
    for mut group in groups {
        let axis = group[0].axis;
        group.sort_by(|a, b| dot(a.center, axis).total_cmp(&dot(b.center, axis)));
        let along = |h: &RoundHoleHit| dot(h.center, axis);
        let last = group.len() - 1;
        let mut read = f64::NEG_INFINITY;
        for (k, h) in group.iter().enumerate() {
            if k != last && along(h) < read + 0.5 * min_wall {
                continue;
            }
            read = along(h);
            if let Some(mut d) = breakout_at(field, h, min_wall, pfx, &mut slots) {
                functional(ctx, field, h, &mut d);
                keep(axis, d);
            }
        }
    }
    findings.into_iter().map(|(_, d)| d).collect()
}

fn breakout_at(field: &PartField, h: &RoundHoleHit, min_wall: f64, pfx: &str, slots: &mut Vec<I>) -> Option<DfmDiagnostic> {
    let r = h.radius;
    let walled = |k: usize| field.f(h.at(k as f64 * STEP, 0.0)).abs() < (0.06 * r).max(1e-4);
    // Most arcs asked about are no bore's: with no mouth to look for, no wall on half of one says so.
    if h.rim.is_none() && (0..N).filter(|&k| !walled(7 * k % N)).nth(N / 2 - 1).is_some() {
        return None;
    }
    let open = |theta, dr| field.f(h.at(theta, dr)) > 0.0;
    let probe = 0.05_f64.min(0.5 * min_wall);
    let (cut, mouth, of_mouth) = h.openings(field, probe, &h.lips(field, probe));
    let missing = cut.iter().filter(|&&x| x).count();
    let wider = h.openings(field, min_wall, &h.lips(field, min_wall)).0.iter().filter(|&&x| x).count();
    let wall: Vec<usize> = (0..N).filter(|&k| !cut[k] && !mouth[k] && walled(k)).collect();
    // A bore: wall on more than half of what its mouths leave, and on no one side only.
    let within = N - mouth.iter().filter(|&&x| x).count();
    if 2 * wall.len() <= within || widest_gap(&wall) > N / 2 || missing == 0 || wider <= missing {
        return None;
    }
    // Nor a slot's round end: its flat sides stay within the probe a little past the half turn, and
    // leave the circle at once to a finer one.
    if 2 * (0..N).filter(|&k| mouth[k] || !open(k as f64 * STEP, 0.005)).count() <= N + 4 {
        return None;
    }
    let mut width = f64::INFINITY;
    let mut has_lip = false;
    for k in 0..N {
        let mut a = k as f64 * STEP;
        let mut b = a + STEP;
        if open(a, probe) == open(b, probe) || of_mouth.contains(&k) {
            continue;
        }
        if !open(a, probe) {
            std::mem::swap(&mut a, &mut b);
        }
        let side = (b - a).signum();
        // Find the lip itself, not the edge of the offset probe. The fit
        // to a sampled circle is approximate, so start just outside it.
        let lip = |theta| open(theta, 0.001_f64.min(probe));
        while !lip(a) && (b - a).abs() < std::f64::consts::PI && open(a, probe) {
            a -= side * STEP;
        }
        if !lip(a) {
            continue;
        }
        has_lip = true;
        for _ in 0..12 {
            let mid = 0.5 * (a + b);
            if lip(mid) { a = mid } else { b = mid }
        }
        width = width.min(edge(field, h, b, side, min_wall, slots).unwrap_or(f64::INFINITY));
    }
    if !has_lip {
        return None;
    }
    Some(finding(field, h, width, missing, min_wall, pfx))
}

/// The wall one minimum wall length round from the lip at `lip`, on its `side`, square to the axis:
/// infinite past `min_wall`, `None` where no wall starts.
fn edge(field: &PartField, h: &RoundHoleHit, lip: f64, side: f64, min_wall: f64, slots: &mut Vec<I>) -> Option<f64> {
    let r = h.radius;
    let probe = 0.05_f64.min(0.5 * min_wall);
    let theta = lip + side * min_wall / (r + 0.5 * min_wall);
    let (start, ray) = (h.at(theta, 0.0), h.ray(theta));
    // The section leans, the wall is measured square to the axis.
    let stretch = norm(ray);
    if !(field.f(start).abs() < 0.06 * r && field.f(axpy(start, probe, ray)) < 0.0) {
        return None;
    }
    let w = field.march(start, scale(ray, 1.0 / stretch), probe * stretch, min_wall * stretch, true, slots);
    Some(w.map_or(f64::INFINITY, |w| w / stretch))
}

fn finding(field: &PartField, h: &RoundHoleHit, width: f64, open: usize, min_wall: f64, pfx: &str) -> DfmDiagnostic {
    let (axis, c, r) = (h.axis, h.center, h.radius);
    let angle = open as f64 * STEP.to_degrees();
    let (severity, measure, limit, unit, why) = if width < min_wall {
        (DfmSeverity::Error, width, min_wall, "mm", format!("breaks out through the side with a knife edge only {width:.2} mm thick one minimum wall length from the opening"))
    } else {
        (DfmSeverity::Warning, angle, 0.0, "deg", "opens through the side. Check that this notch is intentional".to_string())
    };
    diag(
        severity,
        format!("{pfx}_bore_breakout"),
        &field.name,
        format!("closed bore with at least {min_wall:.2} mm wall"),
        measure,
        limit,
        unit,
        c,
        format!("Ø{:.2} mm bore along {} at {} {why} ({angle:.0}° open).", 2.0 * r, fmt_pt(axis), fmt_pt(c)),
        format!("Move the bore centre at least {:.2} mm from the edge or reduce its diameter.", r + min_wall),
    )
}

/// A detected opening alone could be intentional. Require evidence that
/// this particular round wall must keep its whole circumference.
fn purpose(ctx: &PartCtx, h: &RoundHoleHit) -> Option<(&'static str, String)> {
    use ink_core::{eval::eval_point, graph::Node, tape::Tape};
    let part = &ctx.scene.parts[ctx.idx];
    let c = part.pose.inv_apply_point(h.center);
    let a = part.pose.inv_apply_vec(h.axis);
    let mut drill_tail = None;
    for t in &part.taps {
        let offset = sub(t.mouth, c);
        let depth = dot(offset, t.out);
        if dot(t.out, a).abs() > 1. - 1e-6
            && norm(cross(offset, t.out)) < 0.02
            && depth >= 0.
            && h.radius <= t.radius_mm + 0.01
            && h.radius >= ink::fastener::tapped_inner(2. * t.radius_mm, t.pitch_mm) - 0.01
        {
            if t.depth_mm.is_none_or(|end| depth <= end) {
                return Some(("tap", t.frame.clone()));
            }
            drill_tail = Some(("drill tail", t.frame.clone()));
        }
    }
    // The pilot can be deeper than the declared thread. A tag on
    // the drill or a nearby fastener cannot extend that thread.
    if drill_tail.is_some() {
        return drill_tail;
    }
    for (idx, mate) in ctx.scene.parts.iter().enumerate() {
        if idx == ctx.idx {
            continue;
        }
        let p = mate.pose.inv_apply_point(h.center);
        if p[0].hypot(p[1]) > 0.02 || mate.pose.inv_apply_vec(h.axis)[2].abs() < 1. - 1e-6 {
            continue;
        }
        if let Some(s) = mate.fastener.as_ref()
            && s.kind == crate::fastener::FastenerKind::Screw
            && (-s.length_mm..=0.).contains(&p[2])
            && let Some(major) = s.thread_diameter_mm
            && ctx.scene.contact_pair(ctx.idx, idx).is_some()
            && let Some(pitch) = s.thread_pitch_mm
            && h.radius >= ink::fastener::tapped_inner(major, pitch) - 0.01
            && 2. * h.radius < major
        {
            return Some(("tap", mate.name.clone()));
        }
    }
    // Press fits and bearings may stand proud of the side by
    // design. Only a named seat calls for the whole wall.
    // A label elsewhere on the same body says nothing about this hole.
    // Evaluate the named cutter in its own part coordinates at this
    // station, including the side where stock is absent.
    let fields = ctx.scene.fields.as_ref()?;
    let g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
    for id in g.reachable(&[fields.shapes[part.shape_id]]) {
        let Node::Tag(tag, node) = g.nodes[id as usize] else { continue };
        let label = &*g.tag_names[tag as usize];
        let kind = match label.rsplit('-').next()? {
            "tap" | "taps" | "tapped" => "tap",
            _ if label.ends_with("bearing-seat") || label.ends_with("bearing-seats") => "bearing seat",
            _ if label.ends_with("press-fit") => "press fit",
            _ if label.ends_with("screw-clearance") => "screw clearance",
            _ => continue,
        };
        let tape = Tape::new(&g, node);
        if eval_point(&tape, &ctx.scene.ctx, c) < 0.
            && (0..N).all(|i| {
                let p = part.pose.inv_apply_point(h.at(i as f64 * STEP, 0.));
                eval_point(&tape, &ctx.scene.ctx, p).abs() <= h.radius * ROUND_FIT
            })
        {
            return Some((kind, label.to_owned()));
        }
    }
    None
}

pub(super) fn pilot(ctx: &PartCtx, h: &RoundHoleHit) -> bool {
    matches!(purpose(ctx, h), Some(("tap" | "drill tail", _)))
}

/// Read how far the surface of the intended bore lies in air on the open
/// side. A relieved lip at the end is measured in the bore's own section.
fn functional(ctx: &PartCtx, field: &PartField, h: &RoundHoleHit, d: &mut DfmDiagnostic) {
    let air = |theta| field.f(h.at(theta, 0.));
    let Some(peak) = (0..N).map(|i| i as f64 * STEP).max_by(|&a, &b| air(a).total_cmp(&air(b))) else { return };
    let (mut lo, mut hi) = (peak - STEP, peak + STEP);
    for _ in 0..24 {
        let step = (hi - lo) / 3.;
        if air(lo + step) < air(hi - step) {
            lo += step;
        } else {
            hi -= step;
        }
    }
    let gap = air((lo + hi) * 0.5);
    if gap <= h.radius * ROUND_FIT {
        return;
    }
    let Some((kind, label)) = purpose(ctx, h) else {
        if d.severity == DfmSeverity::Warning {
            d.message.push_str(&format!(" Its circle extends {gap:.3} mm beyond the wall."));
        }
        return;
    };
    if kind == "drill tail" {
        d.message.push_str(&format!(" The pilot opens {gap:.3} mm beyond the wall below the thread for {label}."));
        return;
    }
    // A shaft and hub can be tapped together on the parting line.
    // Look for the other concave side of the same bore, not the
    // convex outside of a screw that happens to occupy the hole.
    if kind == "tap"
        && ctx.scene.parts.iter().enumerate().any(|(idx, mate)| {
            if idx == ctx.idx || mate.role == crate::scene::PartRole::Reference || mate.fastener.is_some() {
                return false;
            }
            let dr = h.radius * ROUND_FIT;
            let q = h.at((lo + hi) * 0.5, dr);
            if (0..3).any(|j| q[j] < mate.world_aabb.lo[j] || q[j] > mate.world_aabb.hi[j]) {
                return false;
            }
            let other = PartField::new(ctx.scene, idx);
            other.f(q) < 0. && (0..N).map(|i| i as f64 * STEP).filter(|&theta| air(theta) > dr).all(|theta| other.f(h.at(theta, -dr)) > 0. && other.f(h.at(theta, dr)) < 0.)
        })
    {
        d.message.push_str(&format!(" Another part follows the open side of this tap. Check that both parts are tapped together for the {gap:.3} mm projection."));
        if d.severity == DfmSeverity::Warning {
            d.fix_hint = "Confirm the shared drilling and tapping setup.".into();
        }
        return;
    }
    let before = if kind == "tap" { " before tapping" } else { "" };
    d.severity = DfmSeverity::Error;
    d.rule = format!("full wall for {kind} {label}");
    d.measured = gap;
    d.unit = "mm".into();
    d.limit = 0.;
    d.message = format!("The Ø{:.3} mm {kind} for {label} at {} projects {gap:.3} mm through the side{before}.", 2. * h.radius, fmt_pt(h.center));
    d.fix_hint = "Move the hole and its mate inward by the projection plus the wall needed for the finished bore.".into();
}
