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
use std::sync::{Arc, Mutex};

pub(crate) struct Surface {
    pub(super) pts: Vec<(V3, V3, f64)>,
    pub(super) pairs: Blocks,
    pub(crate) cands: Vec<(std::ops::Range<usize>, V3, f64)>,
    pub(super) largest: f64,
    /// Read only when a solve asks for that candidate, so one grid never alters another's mask.
    pub(super) creases: Mutex<Vec<Option<Option<Crease>>>>,
}

pub(crate) struct Geometry {
    pub(crate) surface: Arc<Surface>,
    pub(super) creased: Option<Arc<CreasedCache>>,
    ctx: Ctx,
    pub(super) cells: Blocks,
    pub(crate) reach: f64,
    pub(crate) near_read: Blocks,
    /// Only what this run surveyed, so a read is the same whatever ran before it.
    pub(crate) found: Mutex<Vec<Option<Found>>>,
    pub(crate) generation: AtomicUsize,
    pub(super) read_back: Vec<Option<Found>>,
    pub(super) kept_at: Option<u128>,
    pub(super) n_cells: usize,
    pub(super) surveyed: AtomicUsize,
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
            .zip(&sol.surface_normals)
            .filter_map(|(&(ci, xi), &n)| {
                let (ctr, size) = place(&g, &sol.cells[ci as usize]);
                (!coarser || size <= c.judge * (1.0 + 1e-9)).then(|| (at_xi(ctr, size, xi), n, size))
            })
            .collect();
        let build_surface = |mut pts: Vec<(V3, V3, f64)>| -> Arc<Surface> {
            if coarser {
                pts.extend(crate::surface::surface_facets(&c.shape, &projected, sol.bounds.0, sol.bounds.1, c.judge).into_iter().map(|f| (f.at, f.normal, 2.0 * f.step)));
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
            let pairs = Blocks::new((2.0 * largest).max(f64::MIN_POSITIVE), pts.iter().map(|p| p.0));
            let n = cands.len();
            Arc::new(Surface { pts, pairs, cands, largest, creases: Mutex::new(vec![None; n]) })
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
            generation: AtomicUsize::new(0),
            read_back: read_back.unwrap_or_else(|| vec![None; n]),
            kept_at,
            n_cells,
            surveyed: AtomicUsize::new(0),
            kept: Mutex::new(0),
            #[cfg(test)]
            creased_calls: AtomicUsize::new(0),
        }
    }

    pub(super) fn find_crease(&self, shape: &Arc<Tape>, judge: f64, c: usize) -> Option<Crease> {
        let (i, _, x, along) = self.surface.sharpest(c)?;
        let seen = self.surface.pts[i].2.min(judge);
        if !self.creased_about(shape, x, seen) {
            return None;
        }
        Some(Crease::within(x, along, self.surface.cands[c].1, self.surface.cands[c].2))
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

impl Surface {
    /// The candidate's point turning most to a neighbour as a corner's do, the last of
    /// equals. Consecutive points in one block share their neighbours, read once into one place.
    pub(super) fn sharpest(&self, c: usize) -> Option<(usize, f64, V3, Option<V3>)> {
        let (mut near, mut block, mut facing) = (Near::default(), None, Vec::new());
        let mut best: Option<(usize, f64, V3, Option<V3>)> = None;
        for i in self.cands[c].0.clone() {
            let p = self.pts[i].0;
            let k = Blocks::key(self.pairs.size, p);
            if block != Some(k) {
                near.fill(self.pairs.near(p).map(|j| (self.pts[j].0, self.pts[j].1)));
                block = Some(k);
            }
            if let Some((turn, x, along)) = self.corner(i, &near, &mut facing)
                && best.as_ref().is_none_or(|b| turn.total_cmp(&b.1).is_ge())
            {
                best = Some((i, turn, x, along));
            }
        }
        best
    }

    /// `near`: the facets of point `i`'s block's neighbourhood, in its order.
    pub(super) fn corner(&self, i: usize, near: &Near, facing: &mut Vec<bool>) -> Option<(f64, V3, Option<V3>)> {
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
                if !(up + down >= 0.5 * turn.min(std::f64::consts::FRAC_PI_2).sin() * s && turn > 2.0 * (0.5 * s / (crate::RESOLVED_RADIUS_CELLS * own)).min(1.0).asin()) {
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
