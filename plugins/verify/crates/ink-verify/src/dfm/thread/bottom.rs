//! Stock consumed beyond the last full thread. A conventional cut here means the
//! catalog's machine-tap (0.6 pitch radial taper at 0.2 mm/mm) and 118° jobber drill.
//! An interference calls for a shop decision, since
//! neither a tap nor its drill has actually been selected.

use super::{DfmDiagnostic, DfmSeverity, FIT, ISO_COARSE, PartField, Thread, V3, axpy, basis, diag, dot, fmt_pt, scale, sub};
use crate::dfm::geom::{CROSSING_MM, norm};
use crate::types::Aabb;
use std::collections::VecDeque;

pub(in crate::dfm) const BOTTOM: &str = "cnc_tap_bottom";
pub(in crate::dfm) const FLAT_TOOL: &str = "cnc_flat_pilot_tool_unknown";

struct Pilot {
    name: String,
    mouth: V3,
    into: V3,
    radius: f64,
    // Maximum cutting radius at the last full thread. A flat pilot makes
    // no assumption about the thread mill's runout.
    outer: f64,
    full: f64,
    shoulder: f64,
    point: f64,
}

impl Pilot {
    fn at(&self, z: f64) -> V3 {
        axpy(self.mouth, z, self.into)
    }

    fn tip(&self) -> f64 {
        self.shoulder + self.point
    }

    fn description(&self) -> String {
        let process = if self.point > 0. {
            format!("assumed 3-pitch lead {:.2} mm + 118° point {:.2} mm", self.shoulder - self.full, self.point)
        } else {
            "declared flat bottom at maximum depth".to_string()
        };
        format!("{} at {}, {:.2} mm full thread, Ø{:.2} pilot to {:.2} mm ({process})", self.name, fmt_pt(self.mouth), self.full, 2. * self.radius, self.tip())
    }

    // The lead cuts a tapered envelope outside the pilot, down to where
    // its cutting radius falls below the drill radius.
    fn end(&self, r: f64) -> f64 {
        if r > self.radius { self.full + (self.outer - r) / 0.2 } else { self.tip() - self.point * (r / self.radius) }
    }

    // A fitted helix has no preferred orientation. Seek stock beyond the
    // thread, inside the drill AND in the lead's annulus: even a pilot much
    // deeper than the point need not clear the tap. Ignore the mouth plane.
    fn has_stock(&self, field: &PartField) -> bool {
        let (u, v) = basis(self.into);
        let mut slots = Vec::new();
        let mut stock = |o, r| field.march(o, self.into, self.full + super::SURFACE_MM, self.end(r), false, &mut slots).is_some();
        stock(self.mouth, 0.)
            || [0.95 * self.radius, 0.5 * (self.radius + self.outer)].into_iter().any(|r| {
                (0..8).any(|k| {
                    let (s, c) = (k as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
                    stock(axpy(axpy(self.mouth, r * c, u), r * s, v), r)
                })
            })
    }

    // Subdivide across the cut, discarding prisms that contain no air/metal
    // boundary. A centre bore may run deeper, or right through a stepped
    // pilot. Ask where each ray enters metal before looking for its next exit.
    fn breakout(&self, field: &PartField) -> Option<(V3, f64, f64, bool)> {
        let (u, v) = basis(self.into);
        let mut slots = Vec::new();
        let mut cells = VecDeque::from([(0_f64, 0_f64, self.outer)]);
        let from = self.full + 4. * CROSSING_MM;
        // As for other DFM surface samples, report a witnessed exit only.
        // Breadth first so a deep pilot's own wall cannot starve another side.
        for _ in 0..2048 {
            let (x, y, h) = cells.pop_front()?;
            let nearest = (x.abs() - h).max(0.).hypot((y.abs() - h).max(0.));
            if nearest >= self.outer {
                continue;
            }
            let last = self.end(nearest);
            let start = axpy(axpy(self.mouth, x, u), y, v);
            let half = (last - from) * 0.5;
            let edges = [scale(u, h), scale(v, h), scale(self.into, half)];
            if half <= 0. || !field.may_cross(axpy(start, from + half, self.into), edges, &mut slots) {
                continue;
            }
            let r = x.hypot(y);
            let end = self.end(r);
            if end > from
                && let Some(floor) = field.march(start, self.into, self.full, end, false, &mut slots)
                && floor + 2. * CROSSING_MM < end
                && let Some(exit) = field.march(start, self.into, floor + 2. * CROSSING_MM, end, true, &mut slots)
            {
                return Some((axpy(start, exit, self.into), exit, end, r > self.radius));
            }
            if h > CROSSING_MM {
                let k = h * 0.5;
                cells.extend([(x - k, y - k, k), (x + k, y - k, k), (x - k, y + k, k), (x + k, y + k, k)]);
            }
        }
        None
    }

    // Two allowances may intersect even when neither reaches the other's modelled
    // bore. Bound their intersection in world space, including skew holes. Each
    // constraint is 1-Lipschitz, so a box cannot reach a cut farther than its half
    // diagonal. A remaining grazing case is open, never a claim of penetration.
    fn bounds(&self) -> Aabb {
        let a = self.at(self.full);
        let b = self.at(self.shoulder);
        let tip = self.at(self.tip());
        let disk = |p, radius: f64| {
            let rim = self.into.map(|d| radius * (1. - d * d).max(0.).sqrt());
            Aabb::new(sub(p, rim), axpy(p, 1., rim))
        };
        disk(a, self.outer).union(&disk(b, self.radius)).union(&Aabb::new(tip, tip))
    }

    fn outside(&self, p: V3) -> f64 {
        let delta = sub(p, self.mouth);
        let z = dot(delta, self.into);
        let r = norm(axpy(delta, -z, self.into));
        let cone = ((z - self.tip()) * self.radius + r * self.point) / self.radius.hypot(self.point);
        let drill = (r - self.radius).max(cone);
        let lead = (r - self.outer + 0.2 * (z - self.full)) / 1.0_f64.hypot(0.2);
        // No cutting teeth past the tap's nose. For a flat pilot only the
        // declared cylinder is known.
        (self.full - z).max(if self.point > 0. { drill.min(lead.max(z - self.shoulder)) } else { drill })
    }

    // For opposite faces the two point depths cannot simply be added: the tips
    // are offset. At the closest shared radial line, flats absorb their radius
    // first, then every remaining mm costs cot(59°) mm of combined point depth.
    fn web(&self, other: &Self) -> Option<(f64, f64)> {
        if norm(axpy(self.into, 1., other.into)) > 1e-9 {
            return None;
        }
        let delta = sub(other.at(other.full), self.at(self.full));
        let gap = dot(delta, self.into);
        let offset = norm(axpy(delta, -gap, self.into));
        if offset > self.radius + other.radius {
            return None; // Only a tapered lead could touch here.
        }
        let flat = |p: &Pilot| if p.point == 0. { p.radius } else { 0. };
        let lost = (offset - flat(self) - flat(other)).max(0.) / 59_f64.to_radians().tan();
        Some((gap, (self.tip() - self.full) + (other.tip() - other.full) - lost))
    }

    fn overlap(&self, other: &Self) -> Option<(V3, bool)> {
        let mut stack = vec![self.bounds().intersect(&other.bounds())?];
        let mut open = None;
        for _ in 0..4096 {
            let Some(b) = stack.pop() else { break };
            let p = b.center();
            let outside = self.outside(p).max(other.outside(p));
            if outside > 0.5 * b.diag() {
                continue;
            }
            if outside < 0. {
                return Some((p, true));
            }
            if b.diag() < CROSSING_MM {
                open = Some(p);
                continue;
            }
            let e = b.extents();
            let k = (0..3).max_by(|&i, &j| e[i].total_cmp(&e[j])).unwrap();
            let (mut left, mut right) = (b, b);
            left.hi[k] = p[k];
            right.lo[k] = p[k];
            stack.extend([left, right]);
        }
        open.or_else(|| stack.last().map(Aabb::center)).map(|p| (p, false))
    }
}

fn pilot(field: &PartField, t: &Thread) -> Option<Pilot> {
    let full = t.depth();
    let flat = t.declared.and_then(|d| d.flat_pilot_mm);
    let (major, pitch, name) = if let Some(d) = t.declared {
        (2. * d.radius_mm, d.pitch_mm, format!("{} ({})", d.frame, d.thread))
    } else {
        // The drawn diameter includes clearance. Prefer the matching ISO coarse
        // nominal where both the pitch and major fit the modelled helix.
        let diameter = 2. * (t.reach - FIT * t.pitch);
        let (d, p) = ISO_COARSE.into_iter().find(|&(d, p)| (t.pitch - p).abs() < FIT * p && (diameter - d).abs() <= 0.25 * p).unwrap_or((diameter, t.pitch));
        (d, p, format!("inferred Ø{d:.2} × {p:.2}"))
    };
    let radius = (major - pitch) * 0.5;
    let (shoulder, point) = flat.map_or_else(|| (full + 3. * pitch, radius / 59_f64.to_radians().tan()), |(_, hi)| (hi, 0.));
    let outer = if flat.is_some() { radius } else { major * 0.5 };
    let mut cut = Pilot { name, mouth: t.mouth, into: scale(t.out, -1.), radius, outer, full, shoulder, point };
    if t.declared.and_then(|d| d.depth_mm).is_some() || cut.has_stock(field) {
        return Some(cut);
    }
    if t.declared.is_some() {
        return None;
    }
    cut.mouth = cut.at(full);
    cut.into = t.out;
    cut.has_stock(field).then_some(cut)
}

pub(super) fn check(field: &PartField, threads: &[Thread]) -> Vec<DfmDiagnostic> {
    let mut out = Vec::new();
    let mut pilots: Vec<Pilot> = Vec::new();
    let fix = "Separate the holes, shorten the required thread or specify a flat pilot and verify a suitable thread mill with the shop.";
    for t in threads.iter().filter(|t| !t.external) {
        let Some(a) = pilot(field, t) else { continue };
        // A stated full depth may itself be past the stock, even if the
        // modelled bore is open and never meets a floor on any ray.
        let stock = field.exit_distance(a.mouth, a.into);
        if t.declared.and_then(|d| d.depth_mm).is_some() && a.full > stock {
            out.push(diag(
                DfmSeverity::Warning,
                BOTTOM,
                &field.name,
                "stock bounds vs stated full thread depth",
                stock,
                a.full,
                "mm",
                a.at(stock),
                format!("{} at {} calls for {:.2} mm full thread, past the part bounds at {stock:.2} mm.", a.name, fmt_pt(a.mouth), a.full),
                "Check the frame, stock thickness and thread depth.",
            ));
        }
        if let Some((lo, hi)) = t.declared.and_then(|d| d.flat_pilot_mm) {
            let room = lo - a.full;
            let depth = if lo == hi { format!("{lo:.2}") } else { format!("{lo:.2}–{hi:.2}") };
            let message = format!(
                "{} at {} has a flat pilot {depth} mm deep. Tool reach and shank clearance for {:.2} mm of full thread are unverified. End runout must fit in {room:.2} mm.",
                a.name,
                fmt_pt(a.mouth),
                a.full
            );
            out.push(diag(
                DfmSeverity::Warning,
                FLAT_TOOL,
                &field.name,
                "minimum flat pilot depth vs full thread depth",
                lo,
                a.full,
                "mm",
                a.at(a.full),
                message,
                "Confirm the thread mill, shank, runout and depth tolerance with the shop.",
            ));
        }
        if let Some((p, exit, end, lead)) = a.breakout(field) {
            let cutter = if lead { "The tapered tap lead outside the pilot" } else { "The pilot" };
            out.push(diag(
                DfmSeverity::Warning,
                BOTTOM,
                &field.name,
                "metal to next opening vs required cut depth along a sampled ray",
                exit,
                end,
                "mm",
                p,
                format!("{}. {cutter} reaches another opening at {} after {exit:.2} mm. The cut needs {end:.2} mm on this ray.", a.description(), fmt_pt(p)),
                fix,
            ));
        }
        for b in &pilots {
            if let Some((p, hit)) = a.overlap(b) {
                let status = if hit { "intersect at" } else { "may touch near" };
                let mut message = format!("The machining allowances for {} and {} {status} {}.", a.description(), b.description(), fmt_pt(p));
                let (rule, measured, limit, unit) = if let Some((gap, required)) = a.web(b) {
                    message.push_str(&format!(" The {gap:.2} mm web between full threads needs more than {required:.2} mm for these pilots."));
                    ("web between full threads vs opposing pilot allowances", gap, required, "mm")
                } else {
                    ("independent blind pilots", 2., 1., "count")
                };
                out.push(diag(DfmSeverity::Warning, BOTTOM, &field.name, rule, measured, limit, unit, p, message, fix));
            }
        }
        pilots.push(a);
    }
    out
}
