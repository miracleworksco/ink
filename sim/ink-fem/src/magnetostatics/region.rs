//! How B varies over a region: its least, largest and mean size, its spread and its tilt, each found on
//! a grid and bounded between the grid's points.
//!
//! **The bound.** Within a ball clear of every source by D from its centre c, B is harmonic. An element
//! of strength S adds to it a part of degree n (a polynomial in x - c) of at most (S/D^2) (n+1) q^n at
//! |x - c| = q D, so past degree N at most `tail`. What is left, P, is a polynomial of degree N, and
//! |P|^2 and |P x e|^2 of degree 2N. Carry the region to angles (x = a cos u on each side of a box; a
//! ball to the upper half of a sphere in 4D, a disc to one in 3D) and a polynomial of degree m is a
//! trigonometric one of degree m along every straight or great-circle path. One such, T, whose largest
//! size M is at u0, has T(u0 + d) >= M cos(m d) for m d < pi/2 (Riesz). So where every point lies
//! within d of a grid point, M is at most the grid's own largest size over cos(m d). Taking |P|^2 less
//! its middle value, that bounds how far past the grid's range it goes, by a share of that range: a
//! field even to a part in a billion has its spread bounded to a few percent of the spread.

use super::kernel::length;
use super::{Frame, Refused, Rig, Source};
use ink_core::V3;
use ink_core::v3::{cross, dot, sub};
use rayon::prelude::*;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Region {
    Ball {
        r: f64,
    },
    /// Its full sides.
    Box {
        size: V3,
    },
    /// Round z, its middle at the origin.
    Cylinder {
        r: f64,
        length: f64,
    },
}

/// A quantity's value on the grid, where, and the range the true one lies in (None: not bounded).
#[derive(Clone, Copy, Debug)]
pub struct Ranged {
    pub value: f64,
    pub at: V3,
    pub bounds: Option<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub struct Uniformity {
    /// |B|, T.
    pub least: Ranged,
    pub largest: Ranged,
    /// Over its volume (`at`: its centre).
    pub mean: Ranged,
    /// (largest - least) / mean. None where the mean may be none.
    pub spread: Option<Ranged>,
    /// The widest angle between B and the region's z, degrees. None where B may somewhere be none, and point no way.
    pub tilt: Option<Ranged>,
    /// Points it was read at.
    pub points: usize,
    /// Why nothing is bounded, where it is not.
    pub unbounded: Option<String>,
}

/// Grids tried, points a side (each a multiple of 4), until the bounds are close.
const GRIDS: [usize; 4] = [16, 32, 64, 96];
/// Element evaluations a grid may take.
const WORK: usize = 40_000_000;
/// The bounds are close enough where they are within this share of the range found.
const CLOSE: f64 = 0.1;

/// Clenshaw-Curtis weights at cos(j pi / n), j = 0..=n, n even: they sum to 2.
fn weights(n: usize) -> Vec<f64> {
    (0..=n)
        .map(|j| {
            let sum: f64 = (1..=n / 2).map(|k| (if 2 * k == n { 1.0 } else { 2.0 }) / ((4 * k * k - 1) as f64) * libm::cos(2.0 * PI * (k * j % n) as f64 / n as f64)).sum();
            (if j == 0 || j == n { 1.0 } else { 2.0 }) / n as f64 * (1.0 - sum)
        })
        .collect()
}

impl Region {
    pub fn refusal(&self) -> Option<String> {
        let sizes = match self {
            Region::Ball { r } => vec![*r],
            Region::Box { size } => size.to_vec(),
            Region::Cylinder { r, length } => vec![*r, *length],
        };
        sizes.iter().find(|s| !(**s > 0.0 && s.is_finite())).map(|s| format!("a region's sizes must be above 0 (got {s})"))
    }

    /// The radius of the ball about it.
    pub fn radius(&self) -> f64 {
        length(self.half())
            * match self {
                Region::Ball { .. } => 1.0 / 3f64.sqrt(),
                _ => 1.0,
            }
    }

    /// Half sides of the box about it.
    pub fn half(&self) -> V3 {
        match *self {
            Region::Ball { r } => [r; 3],
            Region::Box { size } => size.map(|s| 0.5 * s),
            Region::Cylinder { r, length } => [r, r, 0.5 * length],
        }
    }

    /// Whether the region holds `p`, in its own frame.
    pub fn holds(&self, p: V3) -> bool {
        let half = self.half();
        match *self {
            Region::Ball { r } => length(p) <= r,
            Region::Box { .. } => (0..3).all(|k| p[k].abs() <= half[k]),
            Region::Cylinder { r, .. } => libm::hypot(p[0], p[1]) <= r && p[2].abs() <= half[2],
        }
    }

    /// Points, each with its share of the volume, exact for a polynomial of degree n; and the furthest, in
    /// angle, any point of the region is from one.
    fn grid(&self, n: usize) -> (Vec<(V3, f64)>, f64) {
        let c = |j: usize, n: usize| if 2 * j == n { 0.0 } else { libm::cos(PI * j as f64 / n as f64) };
        let step = PI / n as f64;
        let w = weights(n);
        let round = |j: usize| (PI * (j as f64) / n as f64, 1.0 / (2 * n) as f64);
        let mut out = Vec::new();
        let reach = match *self {
            Region::Box { size } => {
                for i in 0..=n {
                    for j in 0..=n {
                        out.extend((0..=n).map(|k| ([0.5 * size[0] * c(i, n), 0.5 * size[1] * c(j, n), 0.5 * size[2] * c(k, n)], w[i] * w[j] * w[k] / 8.0)));
                    }
                }
                0.5 * step
            }
            Region::Cylinder { r, length } => {
                // rho = r cos(j pi / n), j to n/2: rho^2 is even points of a rule of n/2.
                let across = weights(n / 2);
                for j in 0..=n / 2 {
                    let rho = r * c(j, n);
                    let turns = if 2 * j == n { 1 } else { 2 * n };
                    for t in 0..turns {
                        let (a, share) = if turns == 1 { (0.0, 1.0) } else { round(t) };
                        let (x, y) = (rho * libm::cos(a), rho * libm::sin(a));
                        out.extend((0..=n).map(|k| ([x, y, 0.5 * length * c(k, n)], across[j] * share * w[k] / 4.0)));
                    }
                }
                0.5 * step * 2f64.sqrt()
            }
            Region::Ball { r } => {
                for j in 0..=n / 2 {
                    let rho = r * c(j, n);
                    if 2 * j == n {
                        out.push(([0.0; 3], 0.0));
                        continue;
                    }
                    // 3/2 of rho^2 over the diameter, both halves.
                    let shell = 3.0 * w[j] * c(j, n) * c(j, n);
                    for i in 0..=n {
                        let (up, side) = (c(i, n), libm::sin(PI * i as f64 / n as f64));
                        let turns = if i == 0 || i == n { 1 } else { 2 * n };
                        for t in 0..turns {
                            let (a, share) = if turns == 1 { (0.0, 1.0) } else { round(t) };
                            let side = if turns == 1 { 0.0 } else { side };
                            out.push(([rho * side * libm::cos(a), rho * side * libm::sin(a), rho * up], shell * share * w[i] / 2.0));
                        }
                    }
                }
                0.5 * step * 3f64.sqrt()
            }
        };
        (out, reach)
    }
}

/// The share of a region's radius rounding may move a point of it by.
const SHARP: f64 = 1e-9;

/// The most the parts of B past degree `n` can come to within q D of the centre, over S / D^2:
/// the sum of (k + 1) q^k over k > n.
fn tail(n: i32, q: f64) -> f64 {
    q.powi(n + 1) * (f64::from(n + 2) - f64::from(n + 1) * q) / ((1.0 - q) * (1.0 - q))
}

/// A bound past the grid's own range `lo..hi` of a polynomial of degree `m` on it, no further than `d` between points.
fn past(lo: f64, hi: f64, m: f64, d: f64) -> (f64, f64) {
    let (mid, half) = (0.5 * (lo + hi), 0.5 * (hi - lo) / libm::cos(m * d));
    (mid - half, mid + half)
}

struct Read {
    least: (f64, V3),
    largest: (f64, V3),
    tilt: (f64, V3),
    /// The least the widest angle can be, by the error at each point.
    tilt_least: f64,
    /// Of |B| and |B|^2, over the largest |B|, and the range of |B x z|^2 over its square.
    mean: f64,
    mean_square: f64,
    across: (f64, f64),
    error: f64,
    points: usize,
    reach: f64,
}

/// What the bounds are: of |B| from below and above, of its mean, its spread and its tilt.
struct Bounds {
    size: (f64, f64),
    mean: (f64, f64),
    tilt: f64,
}

impl Rig {
    /// How B varies over `region`, placed at `at`.
    pub fn over(&self, region: &Region, at: &Frame) -> Result<Uniformity, Refused> {
        let a = region.radius();
        let clear: Vec<(f64, f64)> =
            self.sources.iter().flat_map(|s| s.elements.iter().map(|e| (e.distance(sub(at.origin, s.at.origin)), e))).map(|(d, e)| (e.strength(d), d)).collect();
        // Its elements, and the sides of its magnets and windings, where the field steps.
        let near = |s: &Source| {
            let c = sub(at.origin, s.at.origin);
            s.elements.iter().any(|e| e.distance(c) <= a) || s.sheets.iter().any(|b| b.depth(c).abs() <= a)
        };
        let inside = self.sources.iter().find(|s| near(s));
        // Its points, and its distance from each source, are only as good as the places' own digits.
        let places = self.sources.iter().map(|s| length(s.at.origin)).fold(length(at.origin) + a, f64::max);
        let blurred = !(4.0 * f64::EPSILON * places <= SHARP * a);
        let bounds_hold = inside.is_none() && !blurred;
        let mut found: Option<(Read, Option<Bounds>)> = None;
        for n in GRIDS {
            let (points, reach) = region.grid(n);
            if found.is_some() && points.len() * clear.len() > WORK {
                break;
            }
            let read = self.read(&points, reach, at)?;
            let bounds = if bounds_hold { bounded(&read, &clear, a) } else { None };
            let width = |b: &Bounds| b.size.1 - b.size.0;
            let range = read.largest.0 - read.least.0;
            let done = bounds.as_ref().is_some_and(|b| width(b) <= (1.0 + CLOSE) * range + 4.0 * read.error);
            found = Some((read, bounds));
            if done || !bounds_hold && n >= 32 {
                break;
            }
        }
        let (read, bounds) = found.expect("a grid");
        let (least, largest, mean) = (read.least.0, read.largest.0, read.mean * read.largest.0);
        let b = bounds.as_ref();
        let (low, low_mean) = b.map_or((least - read.error, mean - read.error), |b| (b.size.0, b.mean.0));
        Ok(Uniformity {
            least: Ranged { value: least, at: read.least.1, bounds: b.map(|b| (b.size.0, least + read.error)) },
            largest: Ranged { value: largest, at: read.largest.1, bounds: b.map(|b| ((largest - read.error).max(0.0), b.size.1)) },
            mean: Ranged { value: mean, at: at.origin, bounds: b.map(|b| b.mean) },
            spread: (low_mean > 0.0).then(|| Ranged {
                value: (largest - least) / mean,
                at: at.origin,
                bounds: b.map(|b| (((largest - least - 2.0 * read.error) / b.mean.1).max(0.0), (b.size.1 - b.size.0) / b.mean.0)),
            }),
            tilt: (low > 0.0).then(|| Ranged { value: read.tilt.0, at: read.tilt.1, bounds: b.map(|b| (read.tilt_least, b.tilt)) }),
            points: read.points,
            unbounded: bounds.is_none().then(|| match inside {
                Some(s) => format!("{} comes within the ball about the region ({a:.4} mm round its centre)", s.name),
                None if blurred => {
                    format!("a double holds its place only to {:.1e} mm, too coarse for a region {a:.4} mm in radius: put the model nearer the origin", f64::EPSILON * places)
                }
                None => "a source is too near for the grid to bound the field between its points".to_string(),
            }),
        })
    }

    fn read(&self, points: &[(V3, f64)], reach: f64, at: &Frame) -> Result<Read, Refused> {
        let fields: Vec<(V3, V3, f64)> = points
            .par_iter()
            .map(|(q, _)| at.point(*q))
            .map(|p| match (self.refuses(p), self.b_from(p)) {
                (Some(r), _) => Err(r),
                // An unbounded error leaves the region without bounds; a field past a double's range is none.
                (None, (b, e)) if b.iter().all(|c| c.is_finite()) => Ok((p, b, e)),
                _ => Err(self.past_range()),
            })
            .collect::<Result<_, _>>()?;
        for s in &self.sources {
            for sheet in &s.sheets {
                let inside = |p: V3| sheet.depth(sub(p, s.at.origin)) < 0.0;
                if fields.iter().any(|f| inside(f.0) != inside(fields[0].0)) {
                    return Err(Refused {
                        source: s.name.clone(),
                        why: "the region is part inside it and part outside, and the field steps at its surface".to_string(),
                        hint: "keep the region to one side of it".to_string(),
                    });
                }
            }
        }
        let z = at.axes[2];
        let mut r = Read {
            least: (f64::INFINITY, [0.0; 3]),
            largest: (0.0, [0.0; 3]),
            tilt: (0.0, at.origin),
            tilt_least: 0.0,
            mean: 0.0,
            mean_square: 0.0,
            across: (f64::INFINITY, 0.0),
            error: 0.0,
            points: points.len(),
            reach,
        };
        // Squares are taken over the largest, so none leaves a double's range.
        let top = Some(fields.iter().map(|f| length(f.1)).fold(0.0, f64::max)).filter(|t| *t > 0.0).unwrap_or(1.0);
        for ((p, b, e), (_, w)) in fields.iter().zip(points) {
            let size = length(*b);
            if size < r.least.0 {
                r.least = (size, *p);
            }
            if size >= r.largest.0 {
                r.largest = (size, *p);
            }
            let across = length(cross(*b, z));
            let tilt = libm::atan2(across, dot(*b, z)).to_degrees();
            if tilt > r.tilt.0 {
                r.tilt = (tilt, *p);
            }
            // B is within `e` of `b`, and so within asin(e / |b|) of its direction.
            let sure = if *e < size { tilt - libm::asin(e / size).to_degrees() } else { 0.0 };
            r.tilt_least = r.tilt_least.max(sure);
            let (size, across) = (size / top, across / top);
            r.across = (r.across.0.min(across * across), r.across.1.max(across * across));
            r.mean += w * size;
            r.mean_square += w * size * size;
            r.error = r.error.max(*e);
        }
        Ok(r)
    }
}

/// The closest bounds any degree gives, or None where none does (`clear`: each element's strength and distance).
fn bounded(r: &Read, clear: &[(f64, f64)], a: f64) -> Option<Bounds> {
    let mut best: Option<Bounds> = None;
    // In units of the largest |B| read, as `Read`'s means are.
    let top = if r.largest.0 > 0.0 { r.largest.0 } else { 1.0 };
    for n in 1.. {
        let m = f64::from(2 * n);
        if m * r.reach > 1.4 {
            break;
        }
        let left: f64 = clear.iter().map(|(s, d)| s * tail(n, a / d)).sum();
        // How far P is from the field as computed.
        let off = (left + r.error) / top;
        let squared = 2.0 * off + off * off;
        let (least, largest) = (r.least.0 / top, r.largest.0 / top);
        let (lo, hi) = past(least * least - squared, largest * largest + squared, m, r.reach);
        let size = (lo.max(0.0).sqrt() - off, hi.sqrt() + off);
        let size = (size.0.max(0.0), size.1);
        // The rule is exact for |P|^2. |B| is at most its root mean square, and as a root is concave, at least
        // its square's place on the chord from least to largest.
        let mean = (((r.mean_square - squared).max(0.0) + size.0 * size.1) / (size.0 + size.1).max(f64::MIN_POSITIVE), (r.mean_square + squared).sqrt() + off);
        let aside = 2.0 * r.across.1.sqrt() * off + off * off;
        let across = past(r.across.0 - aside, r.across.1 + aside, m, r.reach).1.max(0.0).sqrt() + off;
        // Under a right angle everywhere, the sine of the tilt is |B x z| / |B|.
        let tilt = if across < size.0 && r.tilt.0 < 90.0 { libm::asin(across / size.0).to_degrees() } else { 180.0 };
        if !size.1.is_finite() {
            continue;
        }
        if best.as_ref().is_none_or(|b| size.1 - size.0 < b.size.1 - b.size.0) {
            best = Some(Bounds { size, mean, tilt });
        }
    }
    best.map(|b| Bounds { size: (b.size.0 * top, b.size.1 * top), mean: (b.mean.0 * top, b.mean.1 * top), tilt: b.tilt })
}

#[cfg(test)]
impl Region {
    /// The mean of x^i y^j z^k over the region by its grid of `n`.
    pub(super) fn moment(&self, n: usize, [i, j, k]: [i32; 3]) -> f64 {
        self.grid(n).0.iter().map(|(p, w)| w * p[0].powi(i) * p[1].powi(j) * p[2].powi(k)).sum()
    }
}
