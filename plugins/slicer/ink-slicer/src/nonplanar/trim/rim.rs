//! Bead-aware trimming of interior fill against the substrate-step contours under the skin.
//!
//! A step contour is a full bead laid along the rim of a substrate step. Interior fill beads
//! that run near it would deposit the same strip twice, so each keeps only what the contour
//! bead leaves free: a bead crossing the contour stops at its edge, and a bead running alongside
//! narrows to the free strip with its outer edge where it was, so the layer's coverage is
//! unchanged and every strip gets material once.

use crate::plan::PathSegment;
use crate::profile::bead_solid_spacing_mm;

/// Sampling step along a fill bead (mm).
const STEP_MM: f64 = 0.02;
/// Samples across a fill bead's width.
const CROSS_STEPS: usize = 40;
/// A free strip narrower than this gets no bead (mm): the squish of the beads either side
/// closes it, and the skin above straddles it.
const MIN_STRIP_MM: f64 = 0.08;
/// Pieces shorter than half a bead are blobs, not beads.
const MIN_PIECE_FRAC: f64 = 0.5;
/// Most samples one line of a narrowed bead spans (0.2 mm).
const NARROW_STRIDE: usize = 10;

/// The step-contour centrelines of one layer, binned for distance queries.
pub(super) struct Rim {
    segs: Vec<([f64; 2], [f64; 2])>,
    cell: f64,
    lo: [f64; 2],
    nx: usize,
    ny: usize,
    bins: Vec<Vec<usize>>,
    /// Contour bead width and its fused (area-equivalent) width at this layer height.
    contour_w: f64,
    contour_fused: f64,
    lh: f64,
}

impl Rim {
    pub(super) fn new(segs: Vec<([f64; 2], [f64; 2])>, contour_w: f64, lh: f64) -> Option<Self> {
        if segs.is_empty() {
            return None;
        }
        let cell = 0.5;
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for &(a, b) in &segs {
            for p in [a, b] {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
        }
        let nx = ((hi[0] - lo[0]) / cell).floor() as usize + 1;
        let ny = ((hi[1] - lo[1]) / cell).floor() as usize + 1;
        let mut bins = vec![Vec::new(); nx * ny];
        for (k, &(a, b)) in segs.iter().enumerate() {
            let (i0, j0) = Self::bin_of(lo, cell, [a[0].min(b[0]), a[1].min(b[1])]);
            let (i1, j1) = Self::bin_of(lo, cell, [a[0].max(b[0]), a[1].max(b[1])]);
            for j in j0.max(0)..=j1.min(ny as i64 - 1) {
                for i in i0.max(0)..=i1.min(nx as i64 - 1) {
                    bins[j as usize * nx + i as usize].push(k);
                }
            }
        }
        Some(Self {
            segs,
            cell,
            lo,
            nx,
            ny,
            bins,
            contour_w,
            contour_fused: bead_solid_spacing_mm(contour_w, lh),
            lh,
        })
    }

    fn bin_of(lo: [f64; 2], cell: f64, p: [f64; 2]) -> (i64, i64) {
        (
            ((p[0] - lo[0]) / cell).floor() as i64,
            ((p[1] - lo[1]) / cell).floor() as i64,
        )
    }

    /// Whether a contour centreline passes within `r` of `p`.
    fn within(&self, p: [f64; 2], r: f64) -> bool {
        let (i0, j0) = Self::bin_of(self.lo, self.cell, [p[0] - r, p[1] - r]);
        let (i1, j1) = Self::bin_of(self.lo, self.cell, [p[0] + r, p[1] + r]);
        let r2 = r * r;
        (j0.max(0)..=j1.min(self.ny as i64 - 1)).any(|j| {
            (i0.max(0)..=i1.min(self.nx as i64 - 1)).any(|i| {
                self.bins[j as usize * self.nx + i as usize]
                    .iter()
                    .any(|&k| {
                        let (a, b) = self.segs[k];
                        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                        let l2 = dx * dx + dy * dy;
                        let t = if l2 > 1e-18 {
                            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let (ex, ey) = (p[0] - a[0] - t * dx, p[1] - a[1] - t * dy);
                        ex * ex + ey * ey < r2
                    })
            })
        })
    }

    /// Append what remains of fill bead `a -> b` near the contours to `out`; true when it changed.
    ///
    /// At every sample the bead's cross-section (perpendicular to it, its fused width wide) is
    /// split into what the contour bead already covers and what it leaves free; the bead keeps
    /// the largest free stretch, narrowed and re-centred onto it. A bead crossing the contour is
    /// dropped where it would overlap it; one running alongside narrows to the strip the contour
    /// leaves free, outer edge unchanged.
    pub(super) fn trim_line(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        width_mm: f64,
        feed_mm_s: f64,
        out: &mut Vec<PathSegment>,
    ) -> bool {
        let len = dist(a, b);
        let half_f = 0.5 * bead_solid_spacing_mm(width_mm, self.lh);
        let half_c = 0.5 * self.contour_fused;
        let untouched = |out: &mut Vec<PathSegment>| {
            out.push(PathSegment::Line {
                start: a,
                end: b,
                width_mm,
                feed_mm_s,
            });
            false
        };
        if len < 1e-9 {
            return untouched(out);
        }
        let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let across = [-u[1], u[0]];
        let n = ((len / STEP_MM).ceil() as usize).max(1);
        let ds = 2.0 * half_f / CROSS_STEPS as f64;
        let mut covered = [false; CROSS_STEPS + 1];
        // Per sample: where the bead's centreline goes, how wide it is there, and whether it
        // was narrowed; `None` where it is dropped.
        let mut samples: Vec<Option<Sample>> = Vec::with_capacity(n + 1);
        let mut changed = false;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            let s = if !self.within(p, half_f + half_c) {
                Some(Sample {
                    p,
                    w: width_mm,
                    narrowed: false,
                })
            } else {
                for (i, c) in covered.iter_mut().enumerate() {
                    let o = -half_f + i as f64 * ds;
                    *c = self.within([p[0] + o * across[0], p[1] + o * across[1]], half_c);
                }
                // The longest run of free cross-section samples, each standing for `ds`.
                let (mut best, mut run_start) = ((0, 0), None);
                for i in 0..=CROSS_STEPS + 1 {
                    let free = i <= CROSS_STEPS && !covered[i];
                    match (free, run_start) {
                        (true, None) => run_start = Some(i),
                        (false, Some(i0)) => {
                            if i - i0 > best.1 - best.0 {
                                best = (i0, i);
                            }
                            run_start = None;
                        }
                        _ => {}
                    }
                }
                if best.1 - best.0 == CROSS_STEPS + 1 {
                    // Nothing covered, but a bead may not end on the contour bead.
                    (!self.within(p, 0.5 * self.contour_w)).then_some(Sample {
                        p,
                        w: width_mm,
                        narrowed: false,
                    })
                } else {
                    let lo = (-half_f + (best.0 as f64 - 0.5) * ds).max(-half_f);
                    let hi = (-half_f + (best.1 as f64 - 0.5) * ds).min(half_f);
                    let mid = 0.5 * (lo + hi);
                    (hi - lo >= MIN_STRIP_MM).then(|| Sample {
                        p: [p[0] + mid * across[0], p[1] + mid * across[1]],
                        w: width_for_fused(hi - lo, self.lh),
                        narrowed: true,
                    })
                }
            };
            // No bead, narrowed or not, is centred within half a bead of the contour's centreline.
            let s = s.filter(|s| !s.narrowed || !self.within(s.p, 0.5 * self.contour_w));
            changed |= s.is_none_or(|s| s.narrowed);
            samples.push(s);
        }
        if !changed {
            return untouched(out);
        }
        // Each run of kept samples is one piece: its whole-width stretches print as the original
        // straight line, its narrowed stretches follow the samples, straight runs merged.
        for run in samples.split(Option::is_none) {
            let run: Vec<Sample> = run.iter().flatten().copied().collect();
            let piece_len: f64 = run.windows(2).map(|w| dist(w[0].p, w[1].p)).sum();
            // Apply the half-bead rule to the bead we will print. Beside the rim
            // even its widest point can be much narrower than the original fill.
            let piece_width = run.iter().map(|s| s.w).fold(0.0, f64::max);
            if piece_len < MIN_PIECE_FRAC * piece_width {
                continue;
            }
            let mut i = 0;
            while i + 1 < run.len() {
                let mut j = i + 1;
                if run[i].narrowed || run[j].narrowed {
                    // Merge while the line stays on the samples it replaces: a chord across a
                    // curving contour would cut inside the half-bead clearance.
                    while j + 1 < run.len()
                        && j - i < NARROW_STRIDE
                        && run[j].narrowed
                        && run[i + 1..=j]
                            .iter()
                            .all(|m| off_line(m.p, run[i].p, run[j + 1].p) <= 5e-4)
                    {
                        j += 1;
                    }
                } else {
                    while j + 1 < run.len() && !run[j + 1].narrowed {
                        j += 1;
                    }
                }
                let w = run[i..=j].iter().map(|s| s.w).sum::<f64>() / (j - i + 1) as f64;
                if dist(run[i].p, run[j].p) > 1e-6 {
                    out.push(PathSegment::Line {
                        start: run[i].p,
                        end: run[j].p,
                        width_mm: w,
                        feed_mm_s,
                    });
                }
                i = j;
            }
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Sample {
    p: [f64; 2],
    w: f64,
    narrowed: bool,
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Distance from `m` to the line through `a` and `b`.
fn off_line(m: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let l = dist(a, b);
    if l < 1e-12 {
        return dist(m, a);
    }
    ((m[0] - a[0]) * (b[1] - a[1]) - (m[1] - a[1]) * (b[0] - a[0])).abs() / l
}

/// Printed width whose stadium bead has fused width `fused` at layer height `lh`.
fn width_for_fused(fused: f64, lh: f64) -> f64 {
    // `bead_solid_spacing_mm` is `w - lh * (1 - pi/4)` for `w >= lh`, and `pi/4 * w` below.
    let w = fused + lh * (1.0 - std::f64::consts::FRAC_PI_4);
    if w >= lh {
        w
    } else {
        fused / std::f64::consts::FRAC_PI_4
    }
}

#[test]
fn half_bead_cutoff_follows_the_trimmed_width() {
    // Beside a step on the Fine dome, a 0.15 mm piece of 0.42 mm fill shrinks
    // to about 0.2 mm wide. Dropping it leaves the skin above without backing.
    let rim = Rim::new(vec![([0., 0.], [1., 0.])], 0.42, 0.12).unwrap();
    let mut kept = Vec::new();
    rim.trim_line([0.2, 0.18], [0.35, 0.18], 0.42, 30., &mut kept);
    assert!(matches!(kept.as_slice(), [PathSegment::Line { width_mm, .. }] if *width_mm <= 0.3));
    kept.clear();
    rim.trim_line([0.2, 0.18], [0.26, 0.18], 0.42, 30., &mut kept);
    assert!(kept.is_empty());
}
