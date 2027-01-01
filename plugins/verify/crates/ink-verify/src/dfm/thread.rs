//! Threads the model draws. A tap or a threading insert cuts them, so what an endmill or a
//! boring bar cannot do inside one says nothing about whether the part can be made.
//!
//! A thread is known by its helix, read by the kernel's own reader of a modelled thread
//! (`ink::fastener::read_bore`, which the fastener checks use): never by a sharp groove alone. The
//! model's `(attr threads ...)` names it, and a depth stated there bounds it.

mod bottom;
pub(super) use bottom::{BOTTOM, FLAT_TOOL};

use super::geom::{PartField, Sample, axpy, basis, dist, dot, normalize, scale, sub};
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt};
use crate::scene::DeclaredTap;
use ink_core::V3;
use ink_lang::threads::ISO_COARSE;
use rayon::prelude::*;

/// How far off its thread's bounds a finding's point may lie and still be the thread's: the
/// points are on the surface to 1e-6 mm (`geom::CROSSING_MM`, Newton projection), so this is
/// slack for the pose's rounding, not for the model.
const SURFACE_MM: f64 = 1e-3;
/// A 60 degree flank's normal lies `sin 60` along the axis. A thread's axis is sought only from
/// surface tilted so; whether there is a thread is the reader's to say.
const FLANK_TILT: f64 = 0.866_025_4;
const FLANK_TILT_TOL: f64 = 0.03;
/// An axis read off the part is fitted, to this share of the pitch.
const FIT: f64 = 0.05;

struct Thread<'a> {
    declared: Option<&'a DeclaredTap>,
    /// On the axis, at the thread's open end, with `out` pointing out of it.
    mouth: V3,
    out: V3,
    pitch: f64,
    /// The nearest the thread's surface comes to its axis, and the farthest: what lies inside, or
    /// beyond, is not the thread's.
    core: f64,
    reach: f64,
    /// Depths below the mouth, first to last. A relief through the teeth parts it in two.
    spans: Vec<(f64, f64)>,
    external: bool,
    /// Its helix was read on the part; a declaration alone may stand on a plain drilled hole.
    drawn: bool,
    /// Surface points and corners left to it.
    left: usize,
}

impl Thread<'_> {
    fn size(&self) -> String {
        format!("Ø{:.1} x {:.2} mm", 2.0 * self.reach - 2.0 * FIT * self.pitch, self.pitch)
    }

    fn depth(&self) -> f64 {
        self.spans.iter().fold(0.0, |m, s| m.max(s.1))
    }

    fn holds(&self, p: V3) -> bool {
        let rel = sub(p, self.mouth);
        let axial = dot(rel, self.out);
        let r = dist(rel, scale(self.out, axial));
        self.core - SURFACE_MM <= r && r <= self.reach + SURFACE_MM && self.spans.iter().any(|&(from, to)| from - SURFACE_MM <= -axial && -axial <= to + SURFACE_MM)
    }
}

/// Every thread one part models, and the findings left to it.
pub(super) struct Threads<'a>(Vec<Thread<'a>>);

/// A thread's helix about the axis `c + z a`: its pitch, and the heights it runs between.
struct Helix {
    c: V3,
    a: V3,
    pitch: f64,
    span: (f64, f64),
    core: f64,
    reach: f64,
}

/// Read the helix about `c + z a` that has a flank at radius `r`, `z = 0` lying on it.
fn read(field: &PartField, c: V3, a: V3, r: f64, external: bool) -> Option<Helix> {
    let (u, v) = basis(a);
    let at = |[x, y, z]: V3| axpy(axpy(axpy(c, x, u), y, v), z, a);
    // The groove of an internal thread is air in metal, the ridge of an external one metal in air.
    let solid = |q: V3| (field.f(at(q)) < 0.0) != external;
    // Clear all round inside its crests and mostly not past its roots, a near or a far way off: or
    // there is no helix here, and to read for one is dear.
    let round = |r: f64| (0..8).map(|k| (std::f64::consts::FRAC_PI_4 * k as f64).sin_cos()).filter(|(s, c)| solid([r * c, r * s, 0.0])).count();
    if ![0.3, 0.1, 0.03].iter().any(|k| round(r * (1.0 - k)) == 0 && round(r * (1.0 + k)) >= 5) {
        return None;
    }
    let mut slots = Vec::new();
    // Crest and root, from the axis out or from outside in, over ever closer heights: a mouth, a
    // relief or a drill's point may lie within the first.
    let (pitch, crest, root) = [0.6, 0.2].iter().find_map(|k| {
        let (lo, hi) = (0..64)
            .filter_map(|i| {
                let z = (i as f64 / 63.0 - 0.5) * 2.0 * k * r;
                let d = [u, v][i % 2];
                let (from, d) = if external { (axpy(at([0.0, 0.0, z]), 1.3 * r, d), scale(d, -1.0)) } else { (at([0.0, 0.0, z]), d) };
                let t = field.march(from, d, 0.0, 1.3 * r, false, &mut slots)?;
                Some(if external { 1.3 * r - t } else { t }).filter(|q| (q / r - 1.0).abs() < 0.3)
            })
            .fold((f64::INFINITY, 0.0_f64), |(lo, hi), q| (lo.min(q), hi.max(q)));
        // ISO 68-1's thread is 0.5413 of its pitch deep. The pitch itself is the reader's to say.
        let guess = (hi - lo) / 0.541_265_9;
        if !(guess > 0.02 * r) {
            return None;
        }
        match ink::fastener::read_bore(&solid, 2.0 * hi, guess, (-3.0 * guess, 3.0 * guess)) {
            ink::fastener::Bore::Thread { pitch, .. } if (0.5..2.0).contains(&(pitch / guess)) => Some((pitch, lo, hi)),
            _ => None,
        }
    })?;
    let r = root - 0.15 * pitch;
    let ring = |z: f64| {
        (0..16)
            .filter(|&k| {
                let (s, c) = (std::f64::consts::TAU * k as f64 / 16.0).sin_cos();
                solid([r * c, r * s, z])
            })
            .count()
    };
    let turns = |z: f64| crate::joints::screw::helix_at_with(solid, r, pitch, z);
    let step = pitch / 8.0;
    // The last height the helix is seen whole, then its runout, cut by a mouth or run into a
    // shoulder, to where the ring is all air or all metal. Past that is the drill's point, or a
    // relief: not the thread's.
    let end = |dir: f64| {
        let (mut last, mut z) = (0.0, 0.0);
        while z - last < 0.5 * pitch && z < field.diag {
            z += step;
            if turns(dir * z) {
                last = z;
            }
        }
        let plain = |z: f64| matches!(ring(dir * z), 0 | 16);
        let Some(k) = (0..=16).find(|&k| plain(last + k as f64 * step)) else { return last };
        let (mut lo, mut hi) = (last + (k as f64 - 1.0) * step, last + k as f64 * step);
        for _ in 0..20 {
            let mid = 0.5 * (lo + hi);
            if plain(mid) { hi = mid } else { lo = mid }
        }
        hi
    };
    Some(Helix { c, a, pitch, span: (-end(-1.0), end(1.0)), core: crest, reach: root })
}

/// The axis three flanks of one thread share, on it at the first's height; their distance from
/// it, and whether they face out from it. A thread climbs, so its flanks' normals all pass the
/// axis at one distance, on the side they face: three of them give the axis and that distance.
fn axis(flanks: [(V3, V3, f64); 3], a: V3) -> Option<(V3, f64, bool)> {
    let (u, v) = basis(a);
    let o = flanks[0].0;
    // ny cx - nx cy - side e = ny px - nx py, by Cramer's rule.
    let rows = flanks.map(|(p, n, side)| {
        let (d, nx, ny) = (sub(p, o), dot(n, u), dot(n, v));
        ([ny, -nx, -side], ny * dot(d, u) - nx * dot(d, v))
    });
    let det = |m: [V3; 3]| dot(m[0], super::geom::cross(m[1], m[2]));
    let m = rows.map(|r| r.0);
    let whole = det(m);
    if whole.abs() < 0.05 {
        return None;
    }
    let solve = |k: usize| {
        let mut m = m;
        for (row, (_, rhs)) in m.iter_mut().zip(rows) {
            row[k] = rhs;
        }
        det(m) / whole
    };
    let c = axpy(axpy(o, solve(0), u), solve(1), v);
    let out = flanks.map(|(p, n, _)| {
        let rel = sub(p, c);
        let rel = axpy(rel, -dot(rel, a), a);
        (super::geom::norm(rel), dot(rel, n) > 0.0)
    });
    let r = (out[0].0 + out[1].0 + out[2].0) / 3.0;
    (r > 0.1 && out.iter().all(|o| (o.0 - r).abs() < 0.25 * r && o.1 == out[0].1)).then_some((c, r, out[0].1))
}

impl<'a> Threads<'a> {
    /// The threads along any of `axes`, found from the flanks among `samples`.
    pub fn new(ctx: &'a PartCtx, field: &PartField, samples: &[Sample], axes: &[V3]) -> Self {
        let part = &ctx.scene.parts[ctx.idx];
        let mut found = Self(Vec::new());
        for t in &part.taps {
            let (mouth, out) = (part.pose.apply_point(t.mouth), part.pose.apply_vec(t.out));
            // The declaration gives the axis and the size: read 0.15 pitch inside the major
            // radius, a turn or two below the mouth.
            let helix = [1.5, 3.0].iter().find_map(|k| {
                let deep = k * t.pitch_mm;
                read(field, axpy(mouth, -deep, out), out, t.radius_mm - 0.15 * t.pitch_mm, false).map(|h| (deep - h.span.0).min(field.diag))
            });
            // A stated depth bounds the thread whether or not a helix shows.
            if let Some(depth) = t.depth_mm.or(helix) {
                found.0.push(Thread {
                    declared: Some(t),
                    mouth,
                    out,
                    pitch: t.pitch_mm,
                    core: ink::fastener::tapped_inner(2.0 * t.radius_mm, t.pitch_mm),
                    reach: t.reach_mm(),
                    spans: vec![(0.0, depth)],
                    external: false,
                    drawn: helix.is_some(),
                    left: 0,
                });
            }
        }
        for &a in axes {
            // Each flank's point, its normal square to the axis, and which way it faces along it.
            let flanks: Vec<(V3, V3, f64)> = samples
                .iter()
                .filter(|s| (dot(s.n, a).abs() - FLANK_TILT).abs() < FLANK_TILT_TOL)
                .filter_map(|s| Some((s.p, normalize(axpy(s.n, -dot(s.n, a), a))?, dot(s.n, a).signum())))
                .collect();
            let mut done = vec![false; flanks.len()];
            for i in 0..flanks.len() {
                if done[i] || found.stated_or_read(flanks[i].0) {
                    continue;
                }
                let mut near: Vec<usize> = (0..flanks.len()).filter(|&j| j != i && !done[j]).collect();
                near.sort_by(|&x, &y| dist(flanks[x].0, flanks[i].0).total_cmp(&dist(flanks[y].0, flanks[i].0)));
                near.truncate(8);
                let mut reads = 0;
                'trio: for (n, &j) in near.iter().enumerate() {
                    for &k in &near[n + 1..] {
                        let Some((c, r, external)) = axis([flanks[i], flanks[j], flanks[k]], a) else { continue };
                        reads += 1;
                        if let Some(h) = read(field, c, a, r, external) {
                            for (l, f) in flanks.iter().enumerate() {
                                let rel = sub(f.0, h.c);
                                let z = dot(rel, a);
                                done[l] |= dist(rel, scale(a, z)) <= h.reach + SURFACE_MM && h.span.0 <= z && z <= h.span.1;
                            }
                            found.add(h, external);
                            break 'trio;
                        }
                        if reads == 6 {
                            break 'trio;
                        }
                    }
                }
            }
        }
        found
    }

    /// Read the thread `s` lies on, if it is one, from that point alone. A small hole in a large
    /// part may show too few flanks to fix its axis; one point does where the size is known, so the
    /// part's other threads' are tried, then ISO coarse. For a surface no tool reaches, not for
    /// every slope.
    pub fn adopt(&mut self, field: &PartField, s: &Sample, axes: &[V3]) -> bool {
        for &a in axes {
            if self.stated_or_read(s.p) {
                return self.holds(s.p);
            }
            let tilt = dot(s.n, a).abs();
            let (flank, root) = ((tilt - FLANK_TILT).abs() < FLANK_TILT_TOL, tilt < 0.01);
            let Some(n) = normalize(axpy(s.n, -dot(s.n, a), a)).filter(|_| flank || root) else { continue };
            let t = super::geom::cross(a, n);
            let known = self.0.iter().filter(|t| !t.external).map(|t| (2.0 * t.reach - 2.0 * FIT * t.pitch, t.pitch));
            // Where the axis would be, and a radius between crest and root to read at. A flank
            // climbs, so its normal leans off the axis; a root's does not.
            let tries: Vec<(V3, f64, f64)> = known
                .chain(ISO_COARSE)
                .flat_map(|(d, p)| {
                    let at = move |r: f64, lean: f64| axpy(axpy(s.p, r * lean.cos(), n), r * lean.sin(), t);
                    if root {
                        [0.0, 0.025, 0.05].map(|c| (at(0.5 * d + c, 0.0), 0.5 * d + c - 0.25 * p, p)).to_vec()
                    } else {
                        let lean = |r: f64| (FLANK_TILT * p / (std::f64::consts::PI * r)).atan();
                        [0.1, 0.2, 0.3, 0.4].map(|k| 0.5 * d - k * p).iter().flat_map(|&r| [(at(r, lean(r)), r, p), (at(r, -lean(r)), r, p)]).collect()
                    }
                })
                .collect();
            if let Some(h) = tries.into_par_iter().find_map_first(|(c, r, p)| read(field, c, a, r, false).filter(|h| (h.pitch - p).abs() < 0.05 * h.pitch)) {
                self.add(h, false);
                return self.holds(s.p);
            }
        }
        false
    }

    /// Is `p` on the axis line of a thread already known, inside its bore? A stated depth is the
    /// model's word: the helix below it is not read again as a thread of its own.
    fn stated_or_read(&self, p: V3) -> bool {
        self.0.iter().any(|t| {
            let rel = sub(p, t.mouth);
            let axial = dot(rel, t.out);
            t.holds(p) || (t.declared.is_some_and(|d| d.depth_mm.is_some()) && axial < 0.0 && dist(rel, scale(t.out, axial)) <= t.reach + SURFACE_MM)
        })
    }

    fn add(&mut self, h: Helix, external: bool) {
        let ends = |t: &Thread| {
            let e = [h.span.0, h.span.1].map(|z| -dot(sub(axpy(h.c, z, h.a), t.mouth), t.out));
            (e[0].min(e[1]), e[0].max(e[1]))
        };
        // Past a relief, a tap declared with no depth goes on; and one thread may be read twice.
        let on = |t: &&mut Thread| {
            let rel = sub(h.c, t.mouth);
            let (from, to) = ends(t);
            let known = match t.declared {
                Some(d) => d.depth_mm.is_none(),
                None => t.external == external && t.spans.iter().any(|s| s.0 <= to && from <= s.1),
            };
            known && dot(t.out, h.a).abs() > 0.9999 && dist(rel, scale(t.out, dot(rel, t.out))) < 2.0 * FIT * h.pitch && (t.pitch - h.pitch).abs() < 0.05 * t.pitch
        };
        if let Some(t) = self.0.iter_mut().find(on) {
            let (from, to) = ends(t);
            if t.declared.is_some() {
                t.spans.push((from, to));
            } else {
                // Its mouth is the higher of the two.
                let up = (-from).max(0.0);
                t.mouth = axpy(t.mouth, up, t.out);
                t.spans = vec![(0.0, t.depth().max(to) + up)];
                (t.core, t.reach) = (t.core.min(h.core - FIT * h.pitch), t.reach.max(h.reach + FIT * h.pitch));
            }
            return;
        }
        self.0.push(Thread {
            declared: None,
            mouth: axpy(h.c, h.span.1, h.a),
            out: h.a,
            pitch: h.pitch,
            core: h.core - FIT * h.pitch,
            reach: h.reach + FIT * h.pitch,
            spans: vec![(0.0, h.span.1 - h.span.0)],
            external,
            drawn: true,
            left: 0,
        });
    }

    /// Does `p` lie in a thread: between its crests and its roots, and its ends? A drill
    /// point, a relief through the thread or a feature past either bound is not the thread's, so
    /// a finding there stays.
    pub fn holds(&self, p: V3) -> bool {
        self.0.iter().any(|t| t.holds(p))
    }

    /// A point on the axis of each drawn thread, outside or inside, and its direction.
    pub fn axes(&self, external: bool) -> impl Iterator<Item = (V3, V3)> + '_ {
        self.0.iter().filter(move |t| t.drawn && t.external == external).map(|t| (t.mouth, t.out))
    }

    /// Both ends of each outside thread about the axis `c + z a`: its height, which way is off the
    /// thread, its pitch, and the radii of its root and its crest.
    pub fn outside_ends(&self, c: V3, a: V3) -> Vec<[f64; 5]> {
        let on = |t: &&Thread| {
            let rel = sub(t.mouth, c);
            t.drawn && t.external && dot(t.out, a).abs() > 0.999 && dist(rel, scale(a, dot(rel, a))) < 0.05
        };
        self.0
            .iter()
            .filter(on)
            .flat_map(|t| {
                let (top, up) = (dot(sub(t.mouth, c), a), dot(t.out, a).signum());
                let (root, crest) = (t.core + FIT * t.pitch, t.reach - FIT * t.pitch);
                [[top, up, t.pitch, root, crest], [top - up * t.depth(), -up, t.pitch, root, crest]]
            })
            .collect()
    }

    /// Each tapped hole: its mouth, and the ends (outward) a drill and a tap can come in at.
    pub fn tapped(&self, field: &PartField) -> Vec<(V3, Vec<V3>)> {
        let mut slots = Vec::new();
        self.0
            .iter()
            .filter(|t| t.drawn && !t.external)
            .map(|t| {
                let ends = [(t.mouth, t.out), (axpy(t.mouth, -t.depth(), t.out), scale(t.out, -1.0))];
                (t.mouth, ends.into_iter().filter(|&(p, d)| field.ray_escapes(p, d, d, 0.06, &mut slots)).map(|e| e.1).collect())
            })
            .collect()
    }

    /// The threads that are not on the axis `c + z a`: where each is, and what it is.
    pub fn off_axis(&self, c: V3, a: V3) -> Vec<(V3, String)> {
        self.0
            .iter()
            .filter(|t| {
                let rel = sub(t.mouth, c);
                dot(t.out, a).abs() < 0.999 || dist(rel, scale(a, dot(rel, a))) > 0.05
            })
            .map(|t| (t.mouth, t.declared.map_or_else(|| format!("tapped hole {}", t.size()), |d| format!("{} tapped hole", d.thread))))
            .collect()
    }

    /// Do both points lie in one thread (the metal between two of its own flanks)?
    pub fn holds_both(&self, p: V3, q: V3) -> bool {
        self.0.iter().any(|t| t.holds(p) && t.holds(q))
    }

    /// Leave `p` to its thread; false if it lies in none.
    pub fn take(&mut self, p: V3) -> bool {
        self.0.iter_mut().find(|t| t.holds(p)).map(|t| t.left += 1).is_some()
    }

    /// The samples that are not on a drawn thread. A tap or a threading tool cuts one whole, so
    /// milling and turning ask nothing of it.
    pub fn others(&mut self, samples: &[Sample]) -> Vec<Sample> {
        samples.iter().filter(|s| self.0.iter_mut().find(|t| t.drawn && t.holds(s.p)).map(|t| t.left += 1).is_none()).copied().collect()
    }

    /// What was left to each thread that something was left to.
    pub fn diags(&self, field: &PartField) -> Vec<DfmDiagnostic> {
        let part = &field.name;
        let mut out = bottom::check(field, &self.0);
        out.extend(self.0
            .iter()
            .filter(|t| t.left > 0)
            .map(|t| {
                let size = t.size();
                let (name, rule) = match t.declared {
                    Some(d) => (format!("declared tap {} ({})", d.frame, d.thread), format!("declared tap {} ({})", d.frame, d.thread)),
                    None if t.external => (format!("an external thread, {size}"), "helix read on the part".to_string()),
                    None => (format!("an undeclared tapped hole, {size}"), "helix read on the part".to_string()),
                };
                let measured = if t.declared.is_some_and(|d| d.depth_mm.is_some()) { String::new() } else { format!(" (depth ↧{:.2} mm measured from the modelled thread)", t.depth()) };
                diag(
                    DfmSeverity::Info,
                    "cnc_tap_thread_form",
                    part,
                    rule,
                    t.left as f64,
                    0.0,
                    "count",
                    t.mouth,
                    format!(
                        "Modeled thread form in {name}{measured} at {}: its {} surface point(s) are left to the {}. Not checked: tap drill access, tap bottom clearance, tool reach, workholding.{}",
                        fmt_pt(t.mouth),
                        t.left,
                        if t.external { "threading tool, not an endmill" } else { "tap, not an endmill" },
                        if t.external { "" } else { " Blind pilot breakout is screened separately (three-pitch lead and 118° point unless a flat pilot is stated)." }
                    ),
                    if t.declared.is_some() || t.external {
                        "None for the thread form; confirm the tap drill depth and the tap's reach on the drawing."
                    } else {
                        "Say which thread it is, so the drawing calls it out: a frame at its mouth, z out of it, and (attr threads \"FRAME=M3x0.5-6H\")."
                    },
                )
            })
        );
        out
    }
}
