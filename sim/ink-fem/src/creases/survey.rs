use crate::eval::{Ctx, eval_grads, eval_interval, eval_points};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, tape, v3};
use std::sync::Arc;

/// Location and tightest concave radius within `reach`: 0 for a crease or an unresolved
/// round, infinity for flat or convex, None for an empty survey.
pub fn surface_radius(shape: &Arc<Tape>, ctx: &Ctx, p: V3, reach: f64, step: f64) -> Option<(V3, f64)> {
    let s = Survey::about(shape, ctx, p, reach, step);
    let most = s.bending_most(p, reach, false);
    let read = s.read_in_full(&most);
    let creased = s.creased(&read, false);
    let curved: Vec<(V3, V3)> = read.iter().zip(&creased).filter(|(_, c)| !**c).map(|(&(q, n, _), _)| (q, n)).collect();
    // A bend under a millionth of a step's is the bisection's rounding on a flat.
    let mut radii = s.concave(&curved, step, 16).into_iter().map(|(b, _)| if b <= 1e-6 / step { f64::INFINITY } else { 1.0 / b });
    let mut creased = creased.into_iter();
    let radius = |m: &Bent| match m.normal {
        None => 0.0,
        Some(_) if m.flat(s.d) => f64::INFINITY,
        Some(_) if creased.next().expect("read in full") => 0.0,
        Some(_) => radii.next().expect("curved"),
    };
    most.iter().map(radius).zip(&most).map(|(r, m)| (m.at, r)).min_by(|a, b| a.1.total_cmp(&b.1))
}

pub(super) fn creased_about(shape: &Arc<Tape>, ctx: &Ctx, p: V3, reach: f64, step: f64) -> bool {
    let s = Survey::about(shape, ctx, p, reach, step);
    let most = s.bending_most(p, reach, true);
    s.creased(&s.read_in_full(&most), true).contains(&true)
}

pub(super) struct Bent {
    pub(super) at: V3,
    pub(super) normal: Option<V3>,
    pub(super) bend: f64,
    pub(super) along: V3,
}

impl Bent {
    fn flat(&self, d: f64) -> bool {
        self.bend <= 1e-6 / d
    }
}

/// A normal turning by less than this (0.06 degrees) is no crease.
const KINK: f64 = 1e-3;

pub(super) struct Survey<'a> {
    pub(super) shape: Arc<Tape>,
    pub(super) ctx: &'a Ctx,
    pub(super) step: f64,
    pub(super) d: f64,
    box_lo: V3,
    box_hi: V3,
    thresh: f64,
}

impl<'a> Survey<'a> {
    #[cfg(test)]
    pub(super) fn plain(shape: Arc<Tape>, ctx: &'a Ctx, step: f64, d: f64) -> Survey<'a> {
        Survey { shape, ctx, step, d, box_lo: [0.0; 3], box_hi: [0.0; 3], thresh: f64::INFINITY }
    }

    pub(super) fn about(shape: &Arc<Tape>, ctx: &'a Ctx, p: V3, reach: f64, step: f64) -> Survey<'a> {
        let half = 5.0 * reach + 9.0 * step;
        let box_lo: V3 = std::array::from_fn(|a| p[a] - half);
        let box_hi: V3 = std::array::from_fn(|a| p[a] + half);
        let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(box_lo[a], box_hi[a]));
        let narrowed = {
            thread_local! {
                static CH: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
            }
            let mut ch = CH.try_with(std::cell::Cell::take).unwrap_or_default();
            ch.clear();
            ch.resize(shape.len(), tape::BOTH);
            eval_interval(shape, ctx, b, Some(&mut ch));
            let t = shape.narrowed(&ch);
            if ch.capacity() <= 65536 {
                let _ = CH.try_with(|c| c.set(ch));
            }
            t
        };
        let lip = interval::lipschitz(&eval::eval_interval_grad(&narrowed, ctx, b));
        let thresh = if lip.is_finite() { interval::mul_up(interval::mul_up(1e-6, step), lip) } else { f64::INFINITY };
        Survey { shape: narrowed, ctx, step, d: reach / LATTICE as f64, box_lo, box_hi, thresh }
    }

    /// Within 1e-6 step of material counts as it, so bodies that meet read as no slit.
    pub(super) fn inside(&self, q: &[V3]) -> Vec<bool> {
        if !self.thresh.is_finite() || q.is_empty() {
            return self.close(q);
        }
        let mut vals = Vec::with_capacity(q.len());
        eval_points(&self.shape, self.ctx, q, &mut vals);
        let mut out = vec![false; q.len()];
        let mut check_idx = Vec::new();
        let mut check_pts = Vec::new();
        for (i, (&p, &v)) in q.iter().zip(&vals).enumerate() {
            if v < 0.0 {
                out[i] = true;
            } else if v > self.thresh && (0..3).all(|a| p[a] >= self.box_lo[a] && p[a] <= self.box_hi[a]) {
                // Since |grad f| <= lip on [box_lo, box_hi], 1e-6 * step * |grad f| <= thresh < v.
                out[i] = false;
            } else {
                check_idx.push(i);
                check_pts.push(p);
            }
        }
        if !check_pts.is_empty() {
            for (&i, at) in check_idx.iter().zip(self.close(&check_pts)) {
                out[i] = at;
            }
        }
        out
    }

    /// Whether material lies within 1e-6 step of each of `q`: by the field's slope there, or where it gives none (a
    /// box's face, met flush by another part, reads 0 with no slope), by the field that far off each way.
    fn close(&self, q: &[V3]) -> Vec<bool> {
        let near = 1e-6 * self.step;
        let flat = |p: V3| {
            let round: Vec<V3> = (0..6).map(|k| std::array::from_fn(|a| p[a] + if a == k / 2 { near * [1.0, -1.0][k % 2] } else { 0.0 })).collect();
            let mut f = Vec::new();
            eval_points(&self.shape, self.ctx, &round, &mut f);
            f.iter().any(|v| *v < 0.0)
        };
        eval_grads(&self.shape, self.ctx, q)
            .iter()
            .zip(q)
            .map(|(g, &p)| {
                let n = v3::norm([g[1], g[2], g[3]]);
                g[0] < 0.0 || if n > 0.0 { g[0] <= near * n } else { flat(p) }
            })
            .collect()
    }

    /// The surface's crossings of `ends`' brackets within `reach` of `p`, in order. A
    /// bracket stops once all of it is surely farther (each rounding step of the
    /// distance is monotone in each coordinate's gap, and the last midpoint lies in it).
    pub(super) fn cross_within(&self, mut ends: Vec<(V3, V3, bool)>, p: V3, reach: f64) -> Vec<V3> {
        let beyond = |&(a, b, _): &(V3, V3, bool)| {
            let gap: V3 = std::array::from_fn(|k| {
                let (lo, hi) = (a[k].min(b[k]) - p[k], a[k].max(b[k]) - p[k]);
                if lo > 0.0 {
                    lo
                } else if hi < 0.0 {
                    -hi
                } else {
                    0.0
                }
            });
            (0..3).all(|k| (a[k] + b[k]).is_finite()) && v3::norm(gap) > reach
        };
        let mut live: Vec<usize> = (0..ends.len()).collect();
        for round in 0..=BISECTIONS {
            live.retain(|&j| !beyond(&ends[j]));
            if round == BISECTIONS {
                break;
            }
            self.halve(&mut ends, &live);
        }
        live.iter().map(|&j| midpoint(&ends[j])).filter(|&q| v3::norm(v3::sub(q, p)) <= reach).collect()
    }

    /// One bisection of each of `which`'s brackets: each point is read alone, so which
    /// others are read with it changes nothing.
    pub(super) fn halve(&self, ends: &mut [(V3, V3, bool)], which: &[usize]) {
        let mid: Vec<V3> = which.iter().map(|&j| midpoint(&ends[j])).collect();
        for (&j, (m, im)) in which.iter().zip(mid.iter().zip(self.inside(&mid))) {
            let (a, b, ia) = &mut ends[j];
            if im == *ia { *a = *m } else { *b = *m }
        }
    }

    fn normals(&self, q: &[V3]) -> Vec<Option<V3>> {
        let slope = |g: &[f64; 4]| v3::direction([g[1], g[2], g[3]]);
        let off = |q: V3| -> Option<V3> {
            let o: Vec<V3> = (0..3).flat_map(|a| [1.0, -1.0].map(|sg| std::array::from_fn(|b| q[b] + if a == b { sg * 1e-6 * self.step } else { 0.0 }))).collect();
            let gs = eval_grads(&self.shape, self.ctx, &o);
            v3::direction(gs.iter().fold([0.0; 3], |s, g| v3::add(s, slope(g).unwrap_or([0.0; 3]))))
        };
        eval_grads(&self.shape, self.ctx, q).iter().zip(q).map(|(g, &q)| slope(g).or_else(|| off(q))).collect()
    }

    /// Searches up when inside, down otherwise: searching both ways can hit a thin
    /// wall's far side and hide its crease.
    pub(super) fn heights(&self, lines: &[(V3, V3, V3, f64)]) -> Vec<f64> {
        self.heights_while(lines, |_, _| {})
    }

    /// `heights`, but before each bisection `still` is shown every line's bounds (exact:
    /// the last midpoint lies in its bracket, and each rounding step of its height is
    /// monotone) and may stop lines: a stopped line's height is only within its bounds.
    pub(super) fn heights_while(&self, lines: &[(V3, V3, V3, f64)], mut still: impl FnMut(&[(f64, f64)], &mut [bool])) -> Vec<f64> {
        const MID: usize = 16;
        let at = |&(q, nrm, u, s): &(V3, V3, V3, f64), k: usize| v3::add(v3::add(q, v3::scale(u, s)), v3::scale(nrm, 8.0 * s * (k as f64 - MID as f64) / MID as f64));
        let crossed = |inside: &[bool], from: usize, reach: usize| {
            let up = inside[MID - from];
            (0..reach).map(|k| if up { MID + k } else { MID - k - 1 }).find(|&k| inside[k - from] != inside[k + 1 - from]).map(|k| (k, inside[k - from]))
        };
        let middle = self.inside(&lines.iter().flat_map(|l| [MID - 1, MID, MID + 1].map(|k| at(l, k))).collect::<Vec<_>>());
        let mut gap: Vec<Option<(usize, bool)>> = middle.chunks(3).map(|m| crossed(m, MID - 1, 1)).collect();
        let rest: Vec<usize> = (0..lines.len()).filter(|&i| gap[i].is_none()).collect();
        let whole = self.inside(&rest.iter().flat_map(|&i| (0..=2 * MID).map(move |k| at(&lines[i], k))).collect::<Vec<_>>());
        for (&i, line) in rest.iter().zip(whole.chunks(2 * MID + 1)) {
            gap[i] = crossed(line, 0, MID);
        }
        let on: Vec<(usize, usize, bool)> = gap.iter().enumerate().filter_map(|(i, g)| g.map(|(k, under)| (i, k, under))).collect();
        let mut ends: Vec<(V3, V3, bool)> = on.iter().map(|&(i, k, under)| (at(&lines[i], k), at(&lines[i], k + 1), under)).collect();
        let mut heights: Vec<f64> = lines.iter().zip(middle.chunks(3)).map(|(l, m)| if m[1] { 8.0 * l.3 } else { -8.0 * l.3 }).collect();
        let height = |x: V3, (q, nrm, ..): &(V3, V3, V3, f64)| v3::dot(v3::sub(x, *q), *nrm);
        let mut bounds: Vec<(f64, f64)> = heights.iter().map(|&h| (h, h)).collect();
        let mut live = vec![true; lines.len()];
        for round in 0..=BISECTIONS {
            for (&(i, ..), &(a, b, _)) in on.iter().zip(&ends) {
                // Only finite sums keep `(a + b) * 0.5` inside the bracket; overflowing sums fall back to NaN bounds so the line stays live.
                bounds[i] = if (0..3).all(|k| (a[k] + b[k]).is_finite()) {
                    let corner = |up: bool| std::array::from_fn(|k| if (lines[i].1[k] >= 0.0) == up { a[k].max(b[k]) } else { a[k].min(b[k]) });
                    (height(corner(false), &lines[i]), height(corner(true), &lines[i]))
                } else {
                    (f64::NAN, f64::NAN)
                };
            }
            still(&bounds, &mut live);
            let which: Vec<usize> = (0..on.len()).filter(|&j| live[on[j].0]).collect();
            if round == BISECTIONS || which.is_empty() {
                break;
            }
            self.halve(&mut ends, &which);
        }
        for (&(i, ..), e) in on.iter().zip(&ends) {
            heights[i] = height(midpoint(e), &lines[i]);
        }
        heights
    }

    pub(super) fn concave(&self, at: &[(V3, V3)], s: f64, dirs: usize) -> Vec<(f64, V3)> {
        self.concave_most(at, s, dirs, usize::MAX, 0).into_iter().map(|b| b.expect("all kept")).collect()
    }

    /// `concave`'s bend at each of `at` that may be among the `keep` most bent, beside
    /// `certain` bent infinitely; None where `keep` others are surely bent more. A line
    /// stops bisecting once its point, or its direction at its point, surely cannot be
    /// the most bent, so every bend returned is the one `concave` reads.
    pub(super) fn concave_most(&self, at: &[(V3, V3)], s: f64, dirs: usize, keep: usize, certain: usize) -> Vec<Option<(f64, V3)>> {
        let across = |nrm: V3| -> (Vec<V3>, V3) {
            let a = if nrm[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let t1 = v3::unit(v3::cross(nrm, a));
            let t2 = v3::cross(nrm, t1);
            ((0..dirs).map(|k| std::f64::consts::PI * k as f64 / dirs as f64).map(|th| v3::add(v3::scale(t1, th.cos()), v3::scale(t2, th.sin()))).collect(), t1)
        };
        let across: Vec<(Vec<V3>, V3)> = at.iter().map(|&(_, nrm)| across(nrm)).collect();
        let lines: Vec<(V3, V3, V3, f64)> =
            at.iter().zip(&across).flat_map(|(&(q, nrm), (us, _))| us.iter().flat_map(move |&u| [(q, nrm, u, s), (q, nrm, v3::scale(u, -1.0), s)])).collect();
        // Each step of a bend rounds monotonically in its heights, so bounds carry over.
        let bend = |h0: f64, h1: f64| (h0 + h1) / (s * s);
        fn greatest(bs: impl Iterator<Item = f64>) -> f64 {
            bs.fold(0.0, |m, b| if b > m { b } else { m })
        }
        let (mut gone, mut dropped) = (vec![false; at.len()], vec![false; at.len() * dirs]);
        let h = self.heights_while(&lines, |b, live| {
            if keep >= at.len() + certain {
                return;
            }
            let dir = |k: usize| (bend(b[2 * k].0, b[2 * k + 1].0), bend(b[2 * k].1, b[2 * k + 1].1));
            // Each point's bend is at least its directions' greatest least and at most their
            // greatest most; a bound not a number keeps the point.
            let span = |p: usize| {
                let ds: Vec<(f64, f64)> = (p * dirs..(p + 1) * dirs).map(dir).collect();
                if ds.iter().any(|(lo, hi)| lo.is_nan() || hi.is_nan()) {
                    return (0.0, f64::INFINITY);
                }
                (greatest(ds.iter().map(|d| d.0)), greatest(ds.iter().map(|d| d.1)))
            };
            let spans: Vec<(f64, f64)> = (0..at.len()).map(|p| if gone[p] { (0.0, 0.0) } else { span(p) }).collect();
            let mut least: Vec<f64> = (0..at.len()).filter(|&p| !gone[p]).map(|p| spans[p].0).chain((0..certain).map(|_| f64::INFINITY)).collect();
            let floor = if least.len() < keep {
                f64::NEG_INFINITY
            } else {
                least.select_nth_unstable_by(keep - 1, |x, y| y.total_cmp(x));
                least[keep - 1]
            };
            for p in 0..at.len() {
                if gone[p] {
                    continue;
                }
                let (lo, hi) = spans[p];
                gone[p] = hi < floor;
                for k in p * dirs..(p + 1) * dirs {
                    dropped[k] |= gone[p] || dir(k).1 < lo;
                    if dropped[k] {
                        live[2 * k] = false;
                        live[2 * k + 1] = false;
                    }
                }
            }
        });
        (0..at.len())
            .map(|p| {
                let (us, first) = &across[p];
                let kept = us.iter().enumerate().filter(|&(k, _)| !dropped[p * dirs + k]);
                (!gone[p]).then(|| kept.map(|(k, &u)| (bend(h[2 * (p * dirs + k)], h[2 * (p * dirs + k) + 1]), u)).fold((0.0, *first), |m, b| if b.0 > m.0 { b } else { m }))
            })
            .collect()
    }

    fn turns(&self, at: &[(V3, V3, V3)], r: f64) -> Vec<Option<Option<f64>>> {
        if at.is_empty() {
            return Vec::new();
        }
        let sides: Vec<(V3, V3, V3, f64)> = at.iter().flat_map(|&(q, nrm, u)| [1.0, -1.0].map(|sg| (q, nrm, u, sg))).collect();
        let h = self.heights(&sides.iter().map(|&(q, nrm, u, sg)| (q, nrm, v3::scale(u, sg), r)).collect::<Vec<_>>());
        let on: Vec<usize> = (0..sides.len()).filter(|&i| h[i].abs() != 8.0 * r).collect();
        let normals =
            self.normals(&on.iter().map(|&i| (sides[i], h[i])).map(|((q, nrm, u, sg), h)| v3::add(v3::add(q, v3::scale(u, sg * r)), v3::scale(nrm, h))).collect::<Vec<_>>());
        let mut normal: Vec<Option<V3>> = vec![None; sides.len()];
        on.iter().zip(normals).for_each(|(&i, n)| normal[i] = n);
        (0..at.len())
            .map(|i| (h[2 * i] != 8.0 * r && h[2 * i + 1] != 8.0 * r).then(|| normal[2 * i].zip(normal[2 * i + 1]).map(|(a, b)| v3::dot(a, b).clamp(-1.0, 1.0).acos())))
            .collect()
    }

    fn creased(&self, at: &[(V3, V3, V3)], measured: bool) -> Vec<bool> {
        let held = |far: Option<Option<f64>>, near: Option<Option<f64>>| -> Option<bool> {
            match (far, near) {
                (Some(far), Some(near)) if measured => far.zip(near).map(|(far, near)| near > KINK && near > 0.75 * far),
                (Some(far), Some(near)) => Some(near.unwrap_or(0.0) > KINK && near.unwrap_or(0.0) > 0.75 * far.unwrap_or(0.0)),
                _ => Some(true),
            }
        };
        let (far, near) = (self.turns(at, 1.5 * self.d), self.turns(at, 0.75 * self.d));
        let first: Vec<Option<bool>> = far.into_iter().zip(&near).map(|(far, &near)| held(far, near)).collect();
        let open: Vec<usize> = (0..at.len()).filter(|&i| first[i].is_none()).collect();
        let mut nearer = self.turns(&open.iter().map(|&i| at[i]).collect::<Vec<_>>(), 0.375 * self.d).into_iter();
        first.into_iter().zip(near).map(|(first, near)| first.or_else(|| held(near, nearer.next().expect("open"))).unwrap_or(false)).collect()
    }

    pub(super) fn bending_most(&self, p: V3, reach: f64, sloped_only: bool) -> Vec<Bent> {
        self.bending(p, reach, sloped_only, MOST)
    }

    /// The `MOST` most bent points, every bend read where it may be among the `ranked` most.
    pub(super) fn bending(&self, p: V3, reach: f64, sloped_only: bool, ranked: usize) -> Vec<Bent> {
        let (found, normals) = self.surface_near(p, reach);
        let sloped: Vec<(V3, V3)> = found.iter().zip(&normals).filter_map(|(&q, n)| n.map(|n| (q, n))).collect();
        let certain = if sloped_only { 0 } else { found.len() - sloped.len() };
        let mut bends = self.concave_most(&sloped, self.d, 8, ranked, certain).into_iter();
        let mut most: Vec<Bent> = found
            .into_iter()
            .zip(normals)
            .filter_map(|(at, normal)| {
                let (bend, along) = match normal {
                    Some(_) => bends.next().expect("sloped")?,
                    None if sloped_only => return None,
                    None => (f64::INFINITY, [1.0, 0.0, 0.0]),
                };
                Some(Bent { at, normal, bend, along })
            })
            .collect();
        most.sort_by(|a, b| b.bend.total_cmp(&a.bend));
        most.truncate(MOST);
        most
    }

    /// The lattice's crossings of the surface within `reach` of `p`, each with its normal.
    pub(super) fn surface_near(&self, p: V3, reach: f64) -> (Vec<V3>, Vec<Option<V3>>) {
        let (n, d) = (LATTICE, self.d);
        let ix = |i: i64, j: i64, k: i64| (((i + n) * (2 * n + 1) + (j + n)) * (2 * n + 1) + (k + n)) as usize;
        let lattice: Vec<V3> = (-n..=n).flat_map(|i| (-n..=n).flat_map(move |j| (-n..=n).map(move |k| [p[0] + d * i as f64, p[1] + d * j as f64, p[2] + d * k as f64]))).collect();
        let sign = self.inside(&lattice);
        let mut crossed: Vec<(V3, V3, bool)> = Vec::new();
        for i in -n..=n {
            for j in -n..=n {
                for k in -n..=n {
                    for o in [[1, 0, 0], [0, 1, 0], [0, 0, 1]] {
                        let (a, b) = (ix(i, j, k), [i + o[0], j + o[1], k + o[2]]);
                        if b.iter().any(|&v| v > n) {
                            continue;
                        }
                        let b = ix(b[0], b[1], b[2]);
                        if sign[a] != sign[b] {
                            crossed.push((lattice[a], lattice[b], sign[a]));
                        }
                    }
                }
            }
        }
        let mut found: Vec<V3> = Vec::new();
        for q in self.cross_within(crossed, p, reach) {
            if found.iter().all(|f| v3::norm(v3::sub(*f, q)) > 0.75 * d) {
                found.push(q);
            }
        }
        let normals = self.normals(&found);
        (found, normals)
    }

    fn read_in_full(&self, most: &[Bent]) -> Vec<(V3, V3, V3)> {
        most.iter().filter(|m| !m.flat(self.d)).filter_map(|m| m.normal.map(|n| (m.at, n, m.along))).collect()
    }
}

const LATTICE: i64 = 4;
pub(super) const BISECTIONS: usize = 24;
/// How many of a survey's most bent points it reads in full.
pub(super) const MOST: usize = 4;

pub(super) fn midpoint(&(a, b, _): &(V3, V3, bool)) -> V3 {
    v3::scale(v3::add(a, b), 0.5)
}
