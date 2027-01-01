use super::survey::creased_about;
use super::{Blocks, Corner, Corners, Crease, CreasedCache, Found, MAX_CREASED_PER_SHAPE, shared_creased, shared_surface};
use crate::cells::place;
use crate::eval::{Ctx, eval_points_par};
use crate::occupancy::at_xi;
use crate::solution::Solution;
use crate::tape::Tape;
use ink_core::{V3, v3};
use ink_kernel::cache;
use rayon::prelude::*;
use std::sync::atomic::AtomicUsize;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) struct Surface {
    pub(super) pts: Vec<(V3, V3, f64)>,
    pub(super) pairs: Blocks,
    /// Per-scale spatial grids `(own_bits, blocks)` for refined cells whose `2 * own` search radius
    /// is much smaller than `2 * largest`, avoiding O(N^2) scans over coarse `2 * largest` buckets.
    pub(super) pairs_by_scale: Vec<(u64, Blocks)>,
    pub(crate) cands: Vec<(std::ops::Range<usize>, V3, f64)>,
    pub(super) largest: f64,
    /// Read only when a solve asks for that candidate, so one grid never alters another's mask.
    pub(super) creases: Mutex<Vec<Option<Option<Crease>>>>,
}

pub(crate) struct Geometry {
    pub(crate) surface: Arc<Surface>,
    pub(super) creased: Option<Arc<CreasedCache>>,
    pub(super) ctx: Ctx,
    pub(super) cells: Blocks,
    pub(crate) reach: f64,
    pub(crate) near_read: Blocks,
    /// Only what this run surveyed, so a read is the same whatever ran before it.
    pub(crate) found: Mutex<Vec<Option<Found>>>,
    /// Candidate indices whose `found[c]` holds `Some(Corner)`, appended as discovered so
    /// `LeftOut::take_in` is O(new corners) instead of scanning all candidates.
    pub(crate) found_corners: Mutex<Vec<u32>>,
    pub(crate) generation: AtomicUsize,
    pub(super) read_back: Vec<Option<Found>>,
    pub(super) kept_at: Option<u128>,
    pub(super) n_cells: usize,
    pub(super) surveyed: AtomicUsize,
    /// Each candidate's groove, once read: a study's claims ask in turn.
    pub(super) grooves: Vec<OnceLock<Option<V3>>>,
    pub(super) kept: Mutex<usize>,
    #[cfg(test)]
    pub(super) creased_calls: AtomicUsize,
}

pub(super) fn read_back(kept: Vec<(u32, Found)>, cands: usize, cells: usize) -> Option<Vec<Option<Found>>> {
    let bad = |f: &Corner| {
        let c = &f.crease;
        !(c.at.iter().chain(c.along.iter()).all(|x| x.is_finite()) && c.lo.is_finite() && c.hi.is_finite() && c.lo <= c.hi)
            || f.near.iter().chain(f.close.iter()).any(|&i| i as usize >= cells)
    };
    let mut out = vec![None; cands];
    for (c, f) in kept {
        let slot = out.get_mut(c as usize)?;
        if slot.is_some() || f.as_ref().is_some_and(bad) {
            return None;
        }
        *slot = Some(f);
    }
    Some(out)
}

impl Geometry {
    pub(super) fn new(c: &Corners, sol: &Solution) -> Geometry {
        let projected = c.ctx.project(&[&c.shape]);
        let shape_fp = {
            let mut fp = ink_core::graph::Fingerprint::default();
            cache::question(&mut fp, &[&c.shape], &projected).map(|_| fp.value())
        };
        let g = sol.grid();
        let coarser = c.judge < sol.h * (1.0 - 1e-9);
        let own_pts: Vec<(V3, V3, f64)> = sol
            .surface_own
            .iter()
            .zip(sol.surface_normals.iter())
            .filter_map(|(&(ci, xi), &n)| {
                let (ctr, size) = place(&g, &sol.cells[ci as usize]);
                (!coarser || size <= c.judge * (1.0 + 1e-9)).then(|| (at_xi(ctr, size, xi), n, size))
            })
            .collect();
        let build_surface = |mut pts: Vec<(V3, V3, f64)>| -> Arc<Surface> {
            if coarser {
                pts.extend(crate::surface::surface_facets(&c.shape, &projected, sol.bounds.0, sol.bounds.1, c.judge).into_iter().map(|f| (f.at, f.normal, 2.0 * f.step)));
            }
            // Facets pair with ones two of their cells off: their images across a mirror, as near it. (What lies on the
            // plane is the half's cut, material in the whole, dropped below.)
            for &(axis, at) in &c.mirrors {
                let image = |v: V3, to: f64| -> V3 { std::array::from_fn(|a| if a == axis { to - v[a] } else { v[a] }) };
                let near: Vec<_> = pts.iter().filter(|(p, _, own)| (p[axis] - at).abs() <= 2.0 * own).map(|&(p, n, own)| (image(p, 2.0 * at), image(n, 0.0), own)).collect();
                pts.extend(near);
            }
            // A facet with material just beyond it is where two bodies meet, not surface.
            let beyond: Vec<V3> = pts.iter().map(|&(p, n, own)| v3::add(p, v3::scale(n, own.min(c.judge) / 16.0))).collect();
            let air = eval_points_par(&c.shape, &projected, &beyond);
            let mut kept = air.iter().map(|v| !(*v <= 0.0));
            pts.retain(|_| kept.next().expect("one each"));
            let cell_of = |p: &(V3, V3, f64)| p.0.map(|v| (v / p.2).floor() as i64);
            // A stable sort's order, each key computed once: ties fall to the earlier point.
            let mut order: Vec<(([i64; 3], u64), u32)> = pts.par_iter().enumerate().map(|(i, p)| ((cell_of(p), p.2.to_bits()), i as u32)).collect();
            order.par_sort_unstable();
            let pts: Vec<(V3, V3, f64)> = order.iter().map(|&(_, i)| pts[i as usize]).collect();
            let mut cands: Vec<(std::ops::Range<usize>, V3, f64)> = Vec::new();
            for (i, &((cell, _), _)) in order.iter().enumerate() {
                match cands.last_mut() {
                    Some(r) if order[r.0.start].0 == order[i].0 => r.0.end = i + 1,
                    _ => {
                        let own = pts[i].2;
                        cands.push((i..i + 1, cell.map(|k| (k as f64 + 0.5) * own), own));
                    }
                }
            }
            let largest = pts.iter().map(|p| p.2).fold(0.0, f64::max);
            let mut fine_owns: Vec<u64> = cands.iter().map(|c| c.2).filter(|&own| own > 0.0 && own < 0.75 * largest).map(f64::to_bits).collect();
            fine_owns.sort_unstable();
            fine_owns.dedup();
            // Cap to at most 8 distinct refined scales (grid refinement has at most MAX_DEPTH = 3).
            if fine_owns.len() > 8 {
                fine_owns.clear();
            }
            let (pairs, pairs_by_scale) = rayon::join(
                || Blocks::new((2.0 * largest).max(f64::MIN_POSITIVE), pts.iter().map(|p| p.0)),
                || {
                    fine_owns
                        .par_iter()
                        .map(|&bits| {
                            let own = f64::from_bits(bits);
                            let bin = (4.0 * own * own * (1.0 + 1e-9)).sqrt().next_up().max(f64::MIN_POSITIVE);
                            (bits, Blocks::new(bin, pts.iter().map(|p| p.0)))
                        })
                        .collect::<Vec<_>>()
                },
            );
            let n = cands.len();
            Arc::new(Surface { pts, pairs, pairs_by_scale, cands, largest, creases: Mutex::new(vec![None; n]) })
        };
        #[cfg(test)]
        let allow_share = !c.unshared;
        #[cfg(not(test))]
        let allow_share = true;
        let surface = match (allow_share && coarser && own_pts.is_empty()).then_some(shape_fp).flatten() {
            Some(fp) => shared_surface((fp, sol.bounds.0.map(f64::to_bits), sol.bounds.1.map(f64::to_bits), c.judge.to_bits()), || build_surface(Vec::new())),
            None => build_surface(own_pts),
        };
        let creased = allow_share.then_some(shape_fp).flatten().map(shared_creased);
        let largest = surface.largest;
        // A cell reads up to half a cell past its box; a corner lies within four of its
        // candidate's cells of its centre (`Crease::within`).
        let diagonal = 3f64.sqrt() * sol.h;
        let cells = Blocks::new(c.margin + 3f64.sqrt() * largest + diagonal, (0..sol.cells.len()).map(|i| sol.cell_center(i)));
        let reach = c.margin + 5.0 * largest + diagonal;
        let near_read = Blocks::new(reach.max(f64::MIN_POSITIVE), surface.cands.iter().map(|c| c.1));
        let (n, n_cells, kept_at) = (surface.cands.len(), sol.cells.len(), allow_share.then(|| c.kept(sol, shape_fp)).flatten());
        let read_back = kept_at.and_then(|k| cache::load("corners", k)).and_then(|e| read_back(e, n, n_cells));
        if read_back.is_some() {
            cache::served();
        }
        Geometry {
            surface,
            creased,
            ctx: projected,
            cells,
            reach,
            near_read,
            found: Mutex::new(vec![None; n]),
            found_corners: Mutex::new(Vec::new()),
            generation: AtomicUsize::new(0),
            read_back: read_back.unwrap_or_else(|| vec![None; n]),
            kept_at,
            n_cells,
            surveyed: AtomicUsize::new(0),
            grooves: (0..n).map(|_| OnceLock::new()).collect(),
            kept: Mutex::new(0),
            #[cfg(test)]
            creased_calls: AtomicUsize::new(0),
        }
    }

    pub(super) fn find_crease(&self, corners: &Corners, c: usize) -> Option<Crease> {
        let (shape, judge) = (&corners.shape, corners.judge);
        let (_, ctr, own) = self.surface.cands[c];
        if let Some((i, _, x, along)) = self.surface.sharpest(c)
            && self.creased_about(shape, x, self.surface.pts[i].2.min(judge))
        {
            return Some(Crease::within(x, along, ctr, own));
        }
        // (surveyed at about its own height, and at a few sizes: points on a lattice in line with a step can all miss its
        // foot, and at twice its height most do)
        // (each foot once: every facet of a bump finds the same one. Beside it, across the step, may stand another as high)
        let mut done: Vec<(V3, f64)> = Vec::new();
        let mut sharp = |(x, along, high): (V3, Option<V3>, f64)| {
            let same = |&(y, h): &(V3, f64)| {
                let apart = v3::sub(x, y);
                let across = along.map_or(apart, |a| v3::sub(apart, v3::scale(a, v3::dot(apart, a))));
                v3::norm(apart) < 0.25 * own && v3::norm(across) < 0.5 * high && (0.8..1.25).contains(&(high / h))
            };
            if done.iter().any(same) {
                return None;
            }
            done.push((x, high));
            [1.0, 0.7, 0.45].iter().any(|k| self.creased_about(shape, x, k * high.min(judge))).then(|| Crease::within(x, along, ctr, own))
        };
        // (a step on a face that turns as much as it rises shows in no two facets: it is looked for along the surface itself)
        let step = self.surface.rises(c).into_iter().find_map(|rise| sharp(self.low_step(shape, rise, own)?));
        step.or_else(|| {
            self.feet(shape, c).into_iter().find_map(|(p, q)| {
                let ((p, n), (q, m)) = (self.on(shape, p)?, self.on(shape, q)?);
                sharp(self.side(shape, (p, n), (q, m), v3::dot(v3::sub(q, p), n))?)
            })
        })
    }

    /// The radius of candidate `c`'s tightest inside round, and where, if it is under `under` of its cells and no corner.
    pub(super) fn round(&self, shape: &Arc<Tape>, judge: f64, c: usize, under: f64) -> Option<(f64, V3)> {
        let own = self.surface.cands[c].2;
        let (i, _, x, _) = self.surface.tightest(c, under)?;
        let seen = self.surface.pts[i].2.min(judge);
        if self.creased_about(shape, x, seen) {
            return None;
        }
        let (at, r) = super::surface_radius(shape, &self.ctx, x, 1.5 * seen, seen / 8.0)?;
        (r > 0.0 && r < under * own).then_some((r, at))
    }

    /// A step between two facets that face alike, one above the other, its own side too low for a facet: halfway up it,
    /// along it, and how high it is. Its foot is as sharp a corner as a high one's.
    fn low_step(&self, shape: &Arc<Tape>, (p, q): (V3, V3), own: f64) -> Option<(V3, Option<V3>, f64)> {
        // Read again on the surface itself: beside an edge the facets of one flat face lie some off it, each its own way.
        let ((p, n), (q, m)) = (self.on(shape, p)?, self.on(shape, q)?);
        self.side(shape, (p, n), (q, m), rise(p, n, q, m, own)?)
    }

    /// The surface beside `x`, and the way it faces there.
    fn on(&self, shape: &Arc<Tape>, x: V3) -> Option<(V3, V3)> {
        let [f, g @ ..] = crate::eval::eval_grads(shape, &self.ctx, &[x])[0];
        Some((v3::sub(x, v3::scale(g, f / v3::dot(g, g))), v3::direction(g)?))
    }

    /// The side of a step `high` over the face at `p`, facing `n`, up to `q`, facing `m`: about halfway up it, along it, and how high it is.
    fn side(&self, shape: &Arc<Tape>, (p, n): (V3, V3), (q, m): (V3, V3), high: f64) -> Option<(V3, Option<V3>, f64)> {
        if !(high > 0.0) {
            return None;
        }
        let holds = |x: V3| ink_core::eval::eval_point(shape, &self.ctx, x) < 0.0;
        // Level with the middle of the rise it is air over the low facet and material under the high one.
        let across = v3::sub(v3::sub(q, p), v3::scale(n, high));
        let (mut air, mut solid) = (v3::add(p, v3::scale(n, 0.5 * high)), v3::add(p, v3::add(across, v3::scale(n, 0.5 * high))));
        if !holds(solid) {
            // (`q` is on the side itself, which leans out over the low face)
            solid = v3::sub(q, v3::scale(m, 0.5 * high));
        }
        if holds(air) || !holds(solid) {
            return None;
        }
        for _ in 0..40 {
            let m = v3::scale(v3::add(air, solid), 0.5);
            if holds(m) { solid = m } else { air = m }
        }
        let g = crate::eval::eval_grads(shape, &self.ctx, &[air])[0];
        let side = v3::direction([g[1], g[2], g[3]])?;
        // (a slope this gentle is a bend, or a taper a facet lies on)
        (v3::dot(side, n) < STEEP).then(|| (air, v3::direction(v3::cross(n, side)), high))
    }

    fn creased_about(&self, shape: &Arc<Tape>, x: V3, seen: f64) -> bool {
        let key = (x.map(f64::to_bits), seen.to_bits());
        if let Some(c) = &self.creased
            && let Some(&hit) = c.read().expect("creased").get(&key)
        {
            return hit;
        }
        #[cfg(test)]
        self.creased_calls.fetch_add(1, Ordering::Relaxed);
        let hit = creased_about(shape, &self.ctx, x, 1.5 * seen, seen / 8.0);
        if let Some(c) = &self.creased {
            let mut map = c.write().expect("creased");
            if map.len() < MAX_CREASED_PER_SHAPE {
                map.insert(key, hit);
            }
        }
        hit
    }
}

/// A block's neighbourhood of facets, coordinate by coordinate so its tests run together.
#[derive(Default)]
pub(super) struct Near {
    q: [Vec<f64>; 3],
    m: [Vec<f64>; 3],
}

impl Near {
    pub(super) fn fill(&mut self, facets: impl Iterator<Item = (V3, V3)>) {
        self.q.iter_mut().chain(&mut self.m).for_each(Vec::clear);
        for (q, m) in facets {
            for a in 0..3 {
                self.q[a].push(q[a]);
                self.m[a].push(m[a]);
            }
        }
    }
}

/// The cosine of the least slope a low step's side rises at, about 15 degrees.
const STEEP: f64 = 0.966;
/// The least step told, in cells: under it two faces are flush.
const FLUSH: f64 = 1e-3;

/// How far the surface at `q`, facing `m`, stands over that at `p`, facing `n`, where they face alike and it is a step's
/// rise: under a cell, and the one over the other from either. Of a bend's two facets each lies over the other's plane, or
/// each under.
fn rise(p: V3, n: V3, q: V3, m: V3, own: f64) -> Option<f64> {
    if v3::dot(n, m) <= 0.98 {
        return None;
    }
    let d = v3::sub(q, p);
    let (over, under) = (v3::dot(d, n), v3::dot(d, m));
    let high = 0.5 * (over + under);
    (high.abs() < own && high.abs() > FLUSH * own && over * under > 0.0).then_some(high)
}

impl Surface {
    /// From each facet of candidate `c`, the highest `rise` to one near it: the lower's point and the higher's.
    fn rises(&self, c: usize) -> Vec<(V3, V3)> {
        let (range, _, own) = self.cands[c].clone();
        if !(own > 0.0 && own.is_finite()) {
            return Vec::new();
        }
        let blocks = self.pairs_by_scale.iter().find(|&&(bits, _)| bits == own.to_bits()).map_or(&self.pairs, |(_, b)| b);
        let far = 4.0 * own * own * (1.0 + 1e-9);
        // The facets near any of them, gathered once.
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for i in range.clone() {
            (lo, hi) = (std::array::from_fn(|a| lo[a].min(self.pts[i].0[a])), std::array::from_fn(|a| hi[a].max(self.pts[i].0[a])));
        }
        let pad = far.sqrt().next_up();
        let (lo, hi) = (lo.map(|v| v - pad), hi.map(|v| v + pad));
        let mut near: Vec<usize> = blocks.near_box(lo, hi).filter(|&j| (0..3).all(|a| (lo[a]..=hi[a]).contains(&self.pts[j].0[a]))).collect();
        near.sort_unstable();
        let near: Vec<(V3, V3)> = near.into_iter().map(|j| (self.pts[j].0, self.pts[j].1)).collect();
        let highest = |i: usize| {
            let (p, n, _) = self.pts[i];
            let beside = near.iter().filter(|(q, _)| v3::dot(v3::sub(*q, p), v3::sub(*q, p)) <= far);
            let (high, q) = beside.filter_map(|&(q, m)| Some((rise(p, n, q, m, own)?, q))).max_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))?;
            Some(if high > 0.0 { (p, q) } else { (q, p) })
        };
        range.filter_map(highest).collect()
    }

    /// The candidate's point turning most to a neighbour as a corner's do, the last of
    /// equals. Consecutive points in one block share their neighbours, read once into one place.
    pub(super) fn sharpest(&self, c: usize) -> Option<(usize, f64, V3, Option<V3>)> {
        self.tightest(c, crate::RESOLVED_RADIUS_CELLS)
    }

    /// `sharpest`, of the points turning tighter than a round of `under` cells does.
    pub(super) fn tightest(&self, c: usize, under: f64) -> Option<(usize, f64, V3, Option<V3>)> {
        let range = self.cands[c].0.clone();
        if range.is_empty() {
            return None;
        }
        let own = self.cands[c].2;
        if let Some((_, blocks)) = self.pairs_by_scale.iter().find(|&&(bits, _)| bits == own.to_bits())
            && own > 0.0
            && own.is_finite()
        {
            return self.sharpest_bounded(range, own, blocks, under);
        }
        // When `pairs_by_scale` is populated (real solves) and `own` is the coarsest scale,
        // still clip neighbours tightly to `[p_lo - rad, p_hi + rad]` once for the whole candidate.
        if !self.pairs_by_scale.is_empty() && own > 0.0 && own.is_finite() {
            return self.sharpest_bounded(range, own, &self.pairs, under);
        }
        let (mut near, mut block, mut facing) = (Near::default(), None, Vec::new());
        let mut best: Option<(usize, f64, V3, Option<V3>)> = None;
        for i in range {
            let p = self.pts[i].0;
            let k = Blocks::key(self.pairs.size, p);
            if block != Some(k) {
                near.fill(self.pairs.near(p).map(|j| (self.pts[j].0, self.pts[j].1)));
                block = Some(k);
            }
            if let Some((turn, x, along)) = self.corner(i, &near, &mut facing, under)
                && best.as_ref().is_none_or(|b| turn.total_cmp(&b.1).is_ge())
            {
                best = Some((i, turn, x, along));
            }
        }
        best
    }

    /// Gathers all neighbours within `[p_lo - rad, p_hi + rad]` once for candidate `range`
    /// using the scale-matched spatial grid `blocks`, then evaluates corners with tight short-circuiting.
    fn sharpest_bounded(&self, range: std::ops::Range<usize>, own: f64, blocks: &Blocks, under: f64) -> Option<(usize, f64, V3, Option<V3>)> {
        let far = 4.0 * own * own * (1.0 + 1e-9);
        let rad = far.sqrt().next_up();
        let (mut p_lo, mut p_hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for i in range.clone() {
            let p = self.pts[i].0;
            for a in 0..3 {
                p_lo[a] = p_lo[a].min(p[a]);
                p_hi[a] = p_hi[a].max(p[a]);
            }
        }
        let q_lo: V3 = std::array::from_fn(|a| p_lo[a] - rad);
        let q_hi: V3 = std::array::from_fn(|a| p_hi[a] + rad);
        let mut js: Vec<usize> = blocks
            .near_box(q_lo, q_hi)
            .filter(|&j| {
                let q = self.pts[j].0;
                q[0] >= q_lo[0] && q[0] <= q_hi[0] && q[1] >= q_lo[1] && q[1] <= q_hi[1] && q[2] >= q_lo[2] && q[2] <= q_hi[2]
            })
            .collect();
        js.sort_unstable();
        let mut near = Near::default();
        near.fill(js.into_iter().map(|j| (self.pts[j].0, self.pts[j].1)));
        let len = near.q[0].len();
        if len == 0 {
            return None;
        }
        let ([qx, qy, qz], [mx, my, mz]) = (near.q.each_ref().map(|v| &v[..len]), near.m.each_ref().map(|v| &v[..len]));
        let mut best: Option<(usize, f64, V3, Option<V3>)> = None;
        for i in range {
            let (p, n, own_i) = self.pts[i];
            let far_i = 4.0 * own_i * own_i * (1.0 + 1e-9);
            let mut best_i: Option<(f64, V3, Option<V3>)> = None;
            for k in 0..len {
                let dx = qx[k] - p[0];
                let dy = qy[k] - p[1];
                let dz = qz[k] - p[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if !(d2 <= far_i) {
                    continue;
                }
                let up = dx * n[0] + dy * n[1] + dz * n[2];
                if !(up > 0.0) {
                    continue;
                }
                let (mxk, myk, mzk) = (mx[k], my[k], mz[k]);
                let down = -(dx * mxk + dy * myk + dz * mzk);
                if !(down > 0.0) {
                    continue;
                }
                let cos = (n[0] * mxk + n[1] * myk + n[2] * mzk).clamp(-1.0, 1.0);
                if cos <= -0.99 {
                    continue;
                }
                let s = d2.sqrt();
                let turn = cos.acos();
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (under * own_i)).min(1.0).asin()) {
                    continue;
                }
                if best_i.as_ref().is_some_and(|b| turn.total_cmp(&b.0).is_lt()) {
                    continue;
                }
                let (q, m) = ([qx[k], qy[k], qz[k]], [mxk, myk, mzk]);
                let mid = v3::scale(v3::add(p, q), 0.5);
                let (rp, rq, det) = (-0.5 * up, -0.5 * down, 1.0 - cos * cos);
                let x = v3::add(mid, v3::add(v3::scale(n, (rp - cos * rq) / det), v3::scale(m, (rq - cos * rp) / det)));
                best_i = Some((turn, if v3::norm(v3::sub(x, mid)) <= s { x } else { mid }, v3::direction(v3::cross(n, m))));
            }
            if let Some((turn, x, along)) = best_i
                && best.as_ref().is_none_or(|b| turn.total_cmp(&b.1).is_ge())
            {
                best = Some((i, turn, x, along));
            }
        }
        best
    }

    /// `near`: the facets of point `i`'s block's neighbourhood, in its order.
    pub(super) fn corner(&self, i: usize, near: &Near, facing: &mut Vec<bool>, under: f64) -> Option<(f64, V3, Option<V3>)> {
        let (p, n, own) = self.pts[i];
        let far = 4.0 * own * own * (1.0 + 1e-9);
        let len = near.q[0].len();
        let ([qx, qy, qz], [mx, my, mz]) = (near.q.each_ref().map(|v| &v[..len]), near.m.each_ref().map(|v| &v[..len]));
        // Near enough, and each facet above the other's plane: tested for all at once.
        facing.clear();
        facing.extend((0..len).map(|k| {
            let d = [qx[k] - p[0], qy[k] - p[1], qz[k] - p[2]];
            let (up, down) = (v3::dot(d, n), -v3::dot(d, [mx[k], my[k], mz[k]]));
            !(v3::dot(d, d) > far) & (up > 0.0) & (down > 0.0)
        }));
        (0..len)
            .filter(|&k| facing[k])
            .filter_map(|k| {
                let (q, m) = ([qx[k], qy[k], qz[k]], [mx[k], my[k], mz[k]]);
                let d = v3::sub(q, p);
                let (up, down) = (v3::dot(d, n), -v3::dot(d, m));
                let cos = v3::dot(n, m).clamp(-1.0, 1.0);
                // Facing walls (a slot, drafted up to ~4 degrees each) never meet nearby.
                if cos <= -0.99 {
                    return None;
                }
                let s = v3::norm(d);
                let turn = cos.acos();
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (under * own)).min(1.0).asin()) {
                    return None;
                }
                let mid = v3::scale(v3::add(p, q), 0.5);
                let (rp, rq, det) = (-0.5 * v3::dot(n, d), 0.5 * v3::dot(m, d), 1.0 - cos * cos);
                let x = v3::add(mid, v3::add(v3::scale(n, (rp - cos * rq) / det), v3::scale(m, (rq - cos * rp) / det)));
                Some((turn, if v3::norm(v3::sub(x, mid)) <= s { x } else { mid }, v3::direction(v3::cross(n, m))))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }
}
