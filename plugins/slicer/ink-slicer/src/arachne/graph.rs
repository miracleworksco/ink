//! Walk the graph by incidence. At a junction the straightest pair owns
//! the crossing and the other arms terminate against that pair's flank.
use crate::contour::{MedialGraph, hypot2};
use crate::thin_wall::ThinWallPath;
type P = [f64; 2];

// A constant-width move on a linear taper displaces either flank by
// up to a quarter of the endpoint width difference. Limit this to the
// 8 µm contour budget, keeping each move at least 20 µm for E rounding.
pub(super) fn ramp(a: P, b: P, [w, v]: [f64; 2]) -> impl Iterator<Item = (P, f64)> {
    let n = (((w - v).abs() / (4. * crate::plan::layer::WALL_TOL_MM)).ceil() as usize)
        .min((hypot2(a, b) / 0.02) as usize)
        .max(1);
    (1..=n).map(move |i| {
        let t = i as f64 / n as f64;
        let end = if i == n {
            b
        } else {
            [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
        };
        let mid = (i as f64 - 0.5) / n as f64;
        (end, (1. - mid) * w + mid * v)
    })
}

impl MedialGraph {
    pub(crate) fn strands(
        &self,
        min_length: f64,
        width: impl Fn(P, f64) -> Option<f64>,
    ) -> Vec<ThinWallPath> {
        self.walk_strands(min_length, false, &[], &[], width)
    }

    /// `inset[i]` is how far the printed surface sits inside the boundary on average at
    /// node `i` (empty: nowhere), and `shift[i]` moves the strand from the ridge to the
    /// middle of the material left between its two surfaces (empty: the ridge). `width`
    /// gets the ridge point and the radius left after the inset.
    pub(super) fn walk_strands(
        &self,
        min_length: f64,
        variable: bool,
        inset: &[f64],
        shift: &[P],
        width: impl Fn(P, f64) -> Option<f64>,
    ) -> Vec<ThinWallPath> {
        let inset = |i: usize| inset.get(i).copied().unwrap_or(0.);
        let shift = |i: usize| shift.get(i).copied().unwrap_or([0.; 2]);
        let other = |i: usize, e: usize| self.edges[e][0] ^ self.edges[e][1] ^ i;
        let mut pair = vec![[None, None]; self.edges.len()];
        let side = |i: usize, e: usize| usize::from(self.edges[e][1] == i);
        for (i, edges) in self.incident.iter().enumerate() {
            let p = self.nodes[i].p;
            let dir = |e| {
                let q = self.nodes[other(i, e)].p;
                let l = hypot2(p, q);
                [(q[0] - p[0]) / l, (q[1] - p[1]) / l]
            };
            let mut best = None;
            for (j, &e) in edges.iter().enumerate() {
                let a = dir(e);
                for &f in &edges[..j] {
                    let b = dir(f);
                    let dot = a[0] * b[0] + a[1] * b[1];
                    if best.is_none_or(|(v, _, _)| dot < v) {
                        best = Some((dot, e, f))
                    }
                }
            }
            if let Some((_, e, f)) = best {
                pair[e][side(i, e)] = Some(f);
                pair[f][side(i, f)] = Some(e);
            }
        }
        let mut out = Vec::new();
        let mut used = vec![false; self.edges.len()];
        for cycles in [false, true] {
            for (e, &ends) in self.edges.iter().enumerate() {
                if used[e] {
                    continue;
                }
                let start = if pair[e][0].is_none() || cycles {
                    ends[0]
                } else if pair[e][1].is_none() {
                    ends[1]
                } else {
                    continue;
                };
                let first_path = out.len();
                let mut ids = vec![start];
                let (mut i, mut edge) = (start, e);
                while !used[edge] {
                    used[edge] = true;
                    i = other(i, edge);
                    ids.push(i);
                    let Some(next) = pair[edge][side(i, edge)] else {
                        break;
                    };
                    edge = next;
                }
                let mut pts = Vec::new();
                let mut widths = Vec::new();
                let mut length = 0.;
                for (k, window) in ids.windows(2).enumerate() {
                    let (a, b) = (self.nodes[window[0]], self.nodes[window[1]]);
                    let (ia, ib) = (inset(window[0]), inset(window[1]));
                    let (sa, sb) = (shift(window[0]), shift(window[1]));
                    let sample = |t: f64| {
                        let p = [
                            a.p[0] + t * (b.p[0] - a.p[0]),
                            a.p[1] + t * (b.p[1] - a.p[1]),
                        ];
                        let laid = [
                            p[0] + sa[0] + t * (sb[0] - sa[0]),
                            p[1] + sa[1] + t * (sb[1] - sa[1]),
                        ];
                        width(p, a.r + t * (b.r - a.r) - (ia + t * (ib - ia))).map(|w| (laid, w))
                    };
                    let (mut left, mut right) = (sample(0.), sample(1.));
                    let stop = right.is_none();
                    if left.is_some() != right.is_some() {
                        let (mut lo, mut hi) = (0., 1.);
                        for _ in 0..12 {
                            let m = 0.5 * (lo + hi);
                            if sample(m).is_some() == stop {
                                lo = m
                            } else {
                                hi = m
                            }
                        }
                        if stop {
                            right = sample(lo)
                        } else {
                            left = sample(hi)
                        }
                    }
                    if let (Some((p, w)), Some((q, v))) = (left, right)
                        && hypot2(p, q) > 1e-5
                    {
                        if pts.is_empty() {
                            pts.push(p)
                        }
                        if variable {
                            for (p, w) in ramp(p, q, [w, v]) {
                                pts.push(p);
                                widths.push(w);
                            }
                        } else {
                            pts.push(q);
                            widths.push((w + v) * 0.5);
                        }
                        length += hypot2(p, q);
                    }
                    if stop || k + 2 == ids.len() {
                        if length >= min_length && !widths.is_empty() {
                            out.push(ThinWallPath {
                                pts: std::mem::take(&mut pts),
                                min_thickness_mm: widths
                                    .iter()
                                    .copied()
                                    .fold(f64::INFINITY, f64::min),
                                widths: std::mem::take(&mut widths),
                            });
                        }
                        length = 0.;
                        pts.clear();
                        widths.clear();
                    }
                }
                if start != i {
                    for (id, front) in [(start, true), (i, false)] {
                        if self.incident[id].len() <= 2 {
                            continue;
                        }
                        let (p, s) = (self.nodes[id].p, shift(id));
                        let p = [p[0] + s[0], p[1] + s[1]];
                        if let Some(path) = out[first_path..].iter_mut().rev().find(|s| {
                            hypot2(
                                if front {
                                    s.pts[0]
                                } else {
                                    *s.pts.last().unwrap()
                                },
                                p,
                            ) < 1e-6
                        }) {
                            trim_arm(path, front);
                        }
                    }
                }
            }
        }
        out.retain(|s| !s.widths.is_empty());
        out
    }
}

fn trim_arm(path: &mut ThinWallPath, front: bool) {
    if front {
        path.pts.reverse();
        path.widths.reverse();
    }
    let mut trim = path.widths.last().copied().unwrap_or(0.) * 0.5;
    while path.pts.len() > 1 {
        let n = path.pts.len();
        let (a, b) = (path.pts[n - 2], path.pts[n - 1]);
        let l = hypot2(a, b);
        if l > trim + 1e-5 {
            path.pts[n - 1] = [
                b[0] + (a[0] - b[0]) * trim / l,
                b[1] + (a[1] - b[1]) * trim / l,
            ];
            break;
        }
        path.pts.pop();
        path.widths.pop();
        trim -= l;
    }
    if front {
        path.pts.reverse();
        path.widths.reverse();
    }
}
