//! Following thin material to what it joins.

mod certify;
mod steps;

use super::FxMap;
use super::walk::{convex_below, convex_sublevel};
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::occupancy::{unit_normal, unit_plane};
use crate::tape::Tape;
pub(super) use certify::pieces;
use certify::{pieces_of, segment_certified, sphere, term_of, union_terms};
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::sync::Arc;

const STRIDE: f64 = 0.25;

/// The most halves of a segment `segment_certified` bounds the field over.
const HALVES: usize = 64;

const SHORTER: u32 = 5;

const BETWEEN: usize = 7;

const BESIDE: f64 = 0.75;

const LED: f64 = 0.9;

/// A point the ways tried lead from in no more directions than this may lie on a rod.
const ROD: usize = 4;

pub(super) const MOST: usize = 1 << 18;

const BLOCK: f64 = 16.0;

pub(super) const THICK: f64 = 0.125;

const DEPTH: usize = 16;

pub(super) fn thick((tape, within): (&Tape, [interval::I; 3]), whole: &Tape, local: Option<&crate::octree::Local>, ctx: &Ctx, pts: &[V3], t: f64) -> Vec<bool> {
    if pts.is_empty() {
        return Vec::new();
    }
    let inside = |x: &V3| (0..3).all(|a| within[a].lo <= x[a] && x[a] <= within[a].hi);
    // Fast exact path for chunks where `tape` is affine on `within` (constant finite gradient):
    // every point shares the exact same unit normal `n`, and if both the first and last depth boxes
    // are strictly inside `within` and `tape <= 0`, every intermediate depth is `<= 0` by linearity.
    if pts.len() >= 4 && within.iter().all(|iv| iv.lo.is_finite() && iv.hi.is_finite()) && pts.iter().all(inside) {
        let g_box = eval::eval_interval_grad(tape, ctx, within);
        if g_box.l.is_finite() && g_box.d.iter().all(|d| d.lo == d.hi && d.lo.is_finite()) {
            let grad = [0.0, g_box.d[0].lo, g_box.d[1].lo, g_box.d[2].lo];
            if let Some(n) = unit_normal(&grad) {
                let step1 = -t / DEPTH as f64;
                let stepn = -t;
                let (mut lo1, mut hi1) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                let (mut lon, mut hin) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                let mut all_in = true;
                for &p in pts {
                    let p1 = v3::add(p, v3::scale(n, step1));
                    let pn = v3::add(p, v3::scale(n, stepn));
                    if !inside(&p1) || !inside(&pn) {
                        all_in = false;
                        break;
                    }
                    for a in 0..3 {
                        lo1[a] = lo1[a].min(p1[a]);
                        hi1[a] = hi1[a].max(p1[a]);
                        lon[a] = lon[a].min(pn[a]);
                        hin[a] = hin[a].max(pn[a]);
                    }
                }
                if all_in {
                    let bx1: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lo1[a], hi1[a]));
                    let bxn: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lon[a], hin[a]));
                    if crate::eval::eval_interval_sign(tape, ctx, bx1).hi <= 0.0 && crate::eval::eval_interval_sign(tape, ctx, bxn).hi <= 0.0 {
                        let mut f0 = Vec::with_capacity(pts.len());
                        eval_points(tape, ctx, pts, &mut f0);
                        return f0.into_iter().map(|v| v <= 0.0).collect();
                    }
                }
            }
        }
    }
    let convex_in = pts.len() >= 4 && within.iter().all(|iv| iv.lo.is_finite() && iv.hi.is_finite()) && convex_sublevel(tape, ctx, within);
    let g = eval::eval_grads(tape, ctx, pts);
    let (mut at, mut of): (Vec<V3>, Vec<usize>) = (Vec::new(), Vec::new());
    let run = |e: V3, d: f64, n: usize| (1..=n).map(move |k| v3::scale(e, d * k as f64 / n as f64));
    for (i, (&p, g)) in pts.iter().zip(&g).enumerate() {
        match unit_normal(g) {
            Some(n) if convex_in => {
                let p1 = v3::add(p, v3::scale(n, -t / DEPTH as f64));
                let pn = v3::add(p, v3::scale(n, -t));
                if inside(&p1) && inside(&pn) {
                    at.push(p1);
                    at.push(pn);
                } else {
                    at.extend(run(n, -t, DEPTH).map(|d| v3::add(p, d)));
                }
            }
            Some(n) => at.extend(run(n, -t, DEPTH).map(|d| v3::add(p, d))),
            None => at.extend((0..6).flat_map(|q| run(std::array::from_fn(|a| f64::from(u8::from(q / 2 == a))), [0.5 * t, -0.5 * t][q % 2], DEPTH / 2)).map(|d| v3::add(p, d))),
        }
        of.resize(at.len(), i);
    }
    let mut thick: Vec<bool> = g.iter().map(|g| g[0] <= 0.0).collect();
    let (in_xs, in_is): (Vec<V3>, Vec<usize>) = at.iter().zip(&of).filter(|x| inside(x.0)).map(|(x, i)| (*x, *i)).unzip();
    let mut f = Vec::new();
    if !in_xs.is_empty() {
        let skip_in = in_xs.len() >= 4 && {
            let bx: [interval::I; 3] = std::array::from_fn(|a| {
                let (lo, hi) = in_xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
                interval::I::new(lo, hi)
            });
            crate::eval::eval_interval_sign(tape, ctx, bx).hi <= 0.0
        };
        if !skip_in {
            eval_points(tape, ctx, &in_xs, &mut f);
            in_is.iter().zip(&f).filter(|(_, f)| **f > 0.0).for_each(|(&i, _)| thick[i] = false);
        }
    }
    let (out_xs, out_is): (Vec<V3>, Vec<usize>) = at.iter().zip(&of).filter(|x| !inside(x.0)).map(|(x, i)| (*x, *i)).unzip();
    if !out_xs.is_empty() {
        let out_t = local.map(|l| {
            let bx: [interval::I; 3] = std::array::from_fn(|a| {
                let (lo, hi) = out_xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
                interval::I::new(lo, hi)
            });
            l.tape_over(&bx)
        });
        eval_points(out_t.as_deref().unwrap_or(whole), ctx, &out_xs, &mut f);
        out_is.iter().zip(&f).filter(|(_, f)| **f > 0.0).for_each(|(&i, _)| thick[i] = false);
    }
    thick
}

pub(super) const EVERYWHERE: [interval::I; 3] = [interval::I::ENTIRE; 3];

pub(crate) struct Followed {
    pub(crate) at: Vec<V3>,
    pub(crate) held: Vec<bool>,
    pub(crate) steps: Vec<[u32; 2]>,
    pub(crate) short: Option<V3>,
}

pub(crate) struct Follow<'a> {
    shape: &'a Arc<Tape>,
    local: Option<&'a crate::octree::Local<'a>>,
    ctx: &'a Ctx,
    s: f64,
    out: Followed,
    reached: FxMap<[i64; 3], Vec<u32>>,
    over: FxMap<[i64; 3], ([interval::I; 3], Arc<Tape>)>,
    last_over: Option<([i64; 3], [interval::I; 3], Arc<Tape>)>,
    left: usize,
    /// Each point's other points a step joins it to.
    next: Vec<Vec<u32>>,
    /// Whether a walk has followed material by its probes alone (`from`).
    probed: bool,
    /// How many parts of boxes' faces the walk has bounded the field on.
    #[cfg(test)]
    parts: std::sync::atomic::AtomicUsize,
}

/// How finely a box's faces are parted to bound the field on them: into this many a side.
const PARTED: usize = 16;

/// How finely they are parted, at most, to find a point of each piece of material crossing them.
const FINEST: usize = 16 * PARTED;

/// How far a line's way must lean toward a face for the material crossing it to be taken as led
/// on by the line: about 20 degrees out of the face's plane. A step along a diagonal leads out
/// through both faces it lies between; one along a face, through neither side of it.
const TOWARD: f64 = 0.34;

/// How much finer than a part of a face a piece of material crossing it may be and be found, and
/// the most boxes searched for it: a part lying on a face of material, where the field is zero
/// all over it, is otherwise halved to that floor all over.
const FINDS: f64 = 4096.0;
const SEARCHED: usize = 4096;

/// The boxes searched for a piece of a part before it is sought beside the part.
const QUICK: usize = 64;

impl<'a> Follow<'a> {
    pub(crate) fn new(shape: &'a Arc<Tape>, ctx: &'a Ctx, s: f64) -> Follow<'a> {
        let out = Followed { at: Vec::new(), held: Vec::new(), steps: Vec::new(), short: None };
        Follow {
            shape,
            local: None,
            ctx,
            s,
            out,
            reached: FxMap::default(),
            over: FxMap::default(),
            last_over: None,
            left: MOST,
            next: Vec::new(),
            probed: false,
            #[cfg(test)]
            parts: Default::default(),
        }
    }

    pub(crate) fn with_local(mut self, local: &'a crate::octree::Local<'a>) -> Self {
        self.local = Some(local);
        self
    }

    #[cfg(test)]
    pub(crate) fn at_most(mut self, most: usize) -> Follow<'a> {
        self.left = most;
        self
    }

    /// Whether a way on from `p` to `q` joins a point followed at `r`, as `lead` would join them
    /// in material shown everywhere (`Tape` of a solid), within `reach` of `q`.
    #[cfg(test)]
    pub(super) fn meets_ahead(&mut self, solid: &Tape, p: V3, q: V3, r: V3, reach: f64) -> bool {
        let i = self.reach(p, false);
        let j = self.reach(r, false);
        [true, false].iter().any(|&certified| self.met_ahead(solid, i, q, reach, certified) == Some(j))
    }

    #[cfg(test)]
    pub(super) fn test_segment_certified(tape: &Tape, ctx: &Ctx, a: V3, b: V3) -> bool {
        segment_certified(tape, ctx, a, b, HALVES)
    }

    #[cfg(test)]
    pub(super) fn test_at_least_half_step(p: V3, c: V3, q: V3) -> bool {
        certify::at_least_half_step(p, c, q)
    }

    #[cfg(test)]
    pub(super) fn test_over(&mut self, p: V3) -> Arc<Tape> {
        self.over(p)
    }

    #[cfg(test)]
    pub(super) fn parts(&self) -> usize {
        self.parts.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn followed(self) -> Followed {
        self.out
    }

    /// Where a walk could not follow all its material to what it joins, if one could not.
    pub(crate) fn short(&self) -> Option<V3> {
        self.out.short
    }

    fn near(&self, p: V3, r: f64) -> Vec<u32> {
        if !(p.iter().all(|v| v.is_finite()) && r > 0.0 && r.is_finite()) {
            return Vec::new();
        }
        let k = p.map(|v| (v / (STRIDE * self.s)).floor() as i64);
        let far = |q: u32| v3::norm(v3::sub(self.out.at[q as usize], p));
        let mut all: Vec<u32> = (0..27i64)
            .filter_map(|n| {
                let key = [k[0].checked_add(n % 3 - 1)?, k[1].checked_add(n / 3 % 3 - 1)?, k[2].checked_add(n / 9 - 1)?];
                self.reached.get(&key)
            })
            .flatten()
            .copied()
            .filter(|&q| far(q) < r)
            .collect();
        all.sort_by(|&a, &b| far(a).total_cmp(&far(b)).then(a.cmp(&b)));
        all
    }

    fn met(&self, tape: &Tape, from: V3, p: V3, r: f64, step: f64, skip: u32) -> Option<u32> {
        self.near(p, r).into_iter().find(|&q| q != skip && self.joined(tape, from, self.out.at[q as usize], step))
    }

    /// A point already followed within `reach` of `q`, a way on from point `i`, to join `i` to:
    /// nearer `q` than `i`'s point `p` and on `q`'s side of `p`, so never `i` nor a point back past
    /// `p`, and joined to `q` through material (`segment_certified(q, r)` where `certified`, matching
    /// the walk's conservative box-exit step from `p` to `c` without requiring a straight chord
    /// through an L-bend inside the box). Squared distances and the way's dot product are bounded
    /// in outward-rounded arithmetic, so none that underflows or overflows passes.
    fn met_ahead(&self, tape: &Tape, i: u32, q: V3, reach: f64, certified: bool) -> Option<u32> {
        use interval::{I, add_o, mul_o, sub_o};
        let p = self.out.at[i as usize];
        if !(p.iter().chain(&q).all(|v| v.is_finite()) && reach > 0.0 && reach.is_finite()) {
            return None;
        }
        let less = |a: V3, b: V3| -> [I; 3] { std::array::from_fn(|k| sub_o(I::point(a[k]), I::point(b[k]))) };
        let dot = |a: &[I; 3], b: &[I; 3]| (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(a[k], b[k])));
        let within_iv = mul_o(I::point(reach), I::point(reach));
        if !(within_iv.lo > 0.0 && within_iv.hi.is_finite()) {
            return None;
        }
        let within = within_iv.lo;
        let (way, step) = (less(q, p), v3::norm(v3::sub(q, p)).min(STRIDE * self.s));
        self.near(q, reach).into_iter().find(|&j| {
            let r = self.out.at[j as usize];
            let (rq, rp) = (less(r, q), less(r, p));
            let apart = dot(&rq, &rq).hi;
            j != i
                && apart < within
                && apart < dot(&rp, &rp).lo
                && dot(&rp, &way).lo > 0.0
                && if certified { segment_certified(tape, self.ctx, q, r, HALVES) } else { self.joined(tape, q, r, step) }
        })
    }

    fn reach(&mut self, p: V3, held: bool) -> u32 {
        let i = self.waypoint(p, held);
        self.reached.entry(p.map(|v| (v / (STRIDE * self.s)).floor() as i64)).or_default().push(i);
        i
    }

    /// Adds a vertex to the walk graph without registering it as a spatial-hash merge target, so
    /// unqueued intermediate waypoints (`p -> c -> r`) preserve exact walk lengths without letting
    /// later probes merge onto an unexplored vertex.
    fn waypoint(&mut self, p: V3, held: bool) -> u32 {
        let i = self.out.at.len() as u32;
        self.out.at.push(p);
        self.out.held.push(held);
        self.next.push(Vec::new());
        i
    }

    fn step(&mut self, i: u32, j: u32) {
        self.out.steps.push([i, j]);
        if i != j {
            for (a, b) in [(i, j), (j, i)] {
                let at = &mut self.next[a as usize];
                if !at.contains(&b) {
                    at.push(b);
                }
            }
        }
    }

    /// Whether the material at `p` ends within a box about it, but for where it leaves `toward`
    /// the one point a step joins it to: no probe leading on from `p` says so, only this.
    fn ends(&self, tape: &Arc<Tape>, p: V3, toward: Option<V3>, stride: f64) -> bool {
        let far = toward.map(|q| v3::norm(v3::sub(q, p)));
        (1..=4).rev().any(|k| {
            let r = stride / f64::from(1u32 << k);
            self.enclosed(tape, p, far.map_or(r, |d| r.min(0.9 * d)), toward)
        })
    }

    /// Points of the material leaving a box about `p` other than where it leaves `toward` the
    /// points steps join it to, to be followed from: none where the box shows it leaves only so,
    /// `None` where it may leave somewhere no point of it is found. No probe leading on from `p`
    /// says where its material leaves, only this.
    fn leaving(&self, tape: &Arc<Tape>, p: V3, toward: &[V3], stride: f64) -> Option<Vec<(V3, u8)>> {
        let nearest = toward.iter().map(|q| v3::norm(v3::sub(*q, p))).fold(f64::INFINITY, f64::min);
        // Nearer `p` than the points steps join it to, so that each line to one leaves it, but no
        // smaller than the least box: one shrinking with the points it adds would never end, and
        // would cut through a sheet's thickness.
        let least = stride / 16.0;
        let rs: Vec<f64> = (1..=4).rev().map(|k| (stride / f64::from(1u32 << k)).min(0.9 * nearest).max(least)).collect();
        if rs.iter().any(|&r| self.crossing(tape, p, r, toward, false).is_some_and(|more| more.is_empty())) {
            return Some(Vec::new());
        }
        // A box's face may lie on a flat face of material, where no part of it is shown empty or
        // one piece: at most one of boxes of other sides does, so each is tried in turn. Any box
        // about `p` shows where material leaves it; `None` only where none of them does.
        let mut tried = rs;
        tried.dedup();
        if tried.len() == 1 {
            tried.extend([1.19 * least, 1.07 * least]);
        }
        tried.into_iter().find_map(|r| self.crossing(tape, p, r, toward, true))
    }

    /// Whether the material crossing the faces of the box of half side `r` about `p` crosses them
    /// only where it joins the line `toward` a point (`crossing`). With no point, air bounds the
    /// material.
    pub(super) fn enclosed(&self, tape: &Arc<Tape>, p: V3, r: f64, toward: Option<V3>) -> bool {
        self.crossing(tape, p, r, toward.as_slice(), false).is_some_and(|more| more.is_empty())
    }

    /// The material crossing the faces of the box of half side `r` about `p` other than where it
    /// joins a line `toward` a point: a part of the faces whose field's bounds may hold material
    /// joins one where it lies on a face such a line leans out through (`TOWARD`), and its
    /// material and that line's way out, in material, are one convex piece, or each term's of the
    /// union the field is is one with some such way out. `None` if a part is not shown to join
    /// one, or, `seeking`, a point of each piece of such material tagged with its box face
    /// `0..6`, `None` where a part is not shown to hold one piece with a point found.
    fn crossing(&self, tape: &Arc<Tape>, p: V3, r: f64, toward: &[V3], seeking: bool) -> Option<Vec<(V3, u8)>> {
        if !(r > 0.0) {
            return None;
        }
        // Where each line leaves the box, if in material, and its way.
        let outs: Vec<(V3, V3)> = toward
            .iter()
            .filter_map(|q| {
                let d = v3::sub(*q, p);
                let axis = (0..3).max_by(|&a, &b| d[a].abs().total_cmp(&d[b].abs())).expect("an axis");
                if d[axis].abs() < r {
                    return None;
                }
                let mut out: V3 = std::array::from_fn(|a| (p[a] + d[a] * (r / d[axis].abs())).clamp(p[a] - r, p[a] + r));
                out[axis] = p[axis] + r.copysign(d[axis]);
                (eval_interval(tape, self.ctx, out.map(interval::I::point), None).hi < 0.0).then_some((out, v3::unit(d)))
            })
            .collect();
        let hull = |b: &[interval::I; 3], out: &V3| std::array::from_fn(|j| interval::hull(b[j], interval::I::point(out[j])));
        let mut more = Vec::new();
        // A face's part is halved in both its directions until its bounds hold no material, or
        // each term of the union the field is there joins a way out or, seeking, is one piece
        // with a point found.
        let mut parts: Vec<([interval::I; 3], usize, u8)> = (0..6)
            .map(|f| {
                let (a, side) = (f / 2, if f % 2 == 0 { -r } else { r });
                (std::array::from_fn(|x| if x == a { interval::I::point(p[x] + side) } else { interval::I::new(p[x] - r, p[x] + r) }), 1, f as u8)
            })
            .collect();
        while let Some((b, n, face)) = parts.pop() {
            #[cfg(test)]
            self.parts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if eval::eval_interval_sign(tape, self.ctx, b).lo >= 0.0 {
                continue;
            }
            let within = eval::eval_interval_every(tape, self.ctx, b);
            let v = within[tape.len() - 1];
            if v.lo >= 0.0 {
                continue;
            }
            // The lines that lead out through the part's face.
            let here: Vec<V3> = outs.iter().filter(|(_, way)| (0..3).any(|a| b[a].lo == b[a].hi && (b[a].lo - p[a]) * way[a] >= TOWARD * r)).map(|o| o.0).collect();
            // If the solid sublevel set is convex here, every solid point of this part connects
            // to the line's way out within the box.
            if here.iter().any(|out| convex_sublevel(tape, self.ctx, hull(&b, out))) {
                continue;
            }
            // Else by the terms of the union the field is, over the part and its ways out
            // together, that may hold material in the part. One whose material is one convex
            // piece with a way out joins it; the rest are what leaves the box elsewhere.
            let all = here.iter().fold(b, |h, out| hull(&h, out));
            let mut terms = union_terms(tape, &eval::eval_interval_every(tape, self.ctx, all));
            terms.retain(|&t| within[t].lo < 0.0);
            let known = !terms.is_empty();
            terms.retain(|&t| {
                let term = term_of(tape, t);
                !here.iter().any(|out| eval_interval(&term, self.ctx, out.map(interval::I::point), None).hi < 0.0 && convex_below(&term, self.ctx, hull(&b, out)))
            });
            if known && terms.is_empty() {
                continue;
            }
            if seeking {
                // Wholly material, one piece, its middle a point of it.
                if v.hi < 0.0 {
                    more.push((std::array::from_fn(|a| b[a].mid()), face));
                    continue;
                }
                // The part and as much again of its face to each side.
                let around = std::array::from_fn(|x| {
                    let w = b[x].hi - b[x].lo;
                    interval::I::new((b[x].lo - w).max(p[x] - r), (b[x].hi + w).min(p[x] + r))
                });
                // Of the terms that join no way out; else of every term of the part's own union.
                if let Some(at) = known.then(|| pieces_of(tape, self.ctx, &terms, b, around)).flatten().or_else(|| pieces(tape, self.ctx, b, around)) {
                    more.extend(at.into_iter().map(|q| (q, face)));
                    continue;
                }
                if n >= FINEST {
                    return None;
                }
            } else if n >= PARTED {
                return None;
            }
            let split: Vec<usize> = (0..3).filter(|&x| b[x].lo < b[x].hi).collect();
            for h in 0..4usize {
                let mut part = b;
                for (k, &x) in split.iter().enumerate() {
                    let m = b[x].mid();
                    part[x] = if h >> k & 1 == 0 { interval::I::new(b[x].lo, m) } else { interval::I::new(m, b[x].hi) };
                }
                parts.push((part, 2 * n, face));
            }
        }
        Some(more)
    }

    fn over(&mut self, p: V3) -> Arc<Tape> {
        self.over_with_box(p).1
    }

    pub(super) fn over_with_box(&mut self, p: V3) -> ([interval::I; 3], Arc<Tape>) {
        use interval::{I, add_o, mul_o, sub_o};
        let (side, more) = (BLOCK * self.s, 4.0 * STRIDE * self.s);
        if !(side > 0.0 && side.is_finite() && more.is_finite() && p.iter().all(|v| v.is_finite())) {
            return (EVERYWHERE, self.shape.clone());
        }
        let need: [I; 3] = std::array::from_fn(|a| I::new(sub_o(I::point(p[a]), I::point(more)).lo, add_o(I::point(p[a]), I::point(more)).hi));
        if !need.iter().all(|iv| iv.is_finite()) {
            return (EVERYWHERE, self.shape.clone());
        }
        let mut k = [0i64; 3];
        for a in 0..3 {
            let q = (p[a] / side).floor();
            if !(-4.0e18..=4.0e18).contains(&q) {
                return (EVERYWHERE, self.shape.clone());
            }
            k[a] = q as i64;
        }
        if let Some((lk, lb, ref lt)) = self.last_over
            && lk == k
            && (0..3).all(|a| lb[a].lo <= need[a].lo && need[a].hi <= lb[a].hi)
        {
            return (lb, lt.clone());
        }
        let (shape, local, ctx) = (self.shape, self.local, self.ctx);
        let (b, tape) = self.over.entry(k).or_insert_with(|| {
            let b: [I; 3] = std::array::from_fn(|a| {
                let lo = sub_o(mul_o(I::point(k[a] as f64), I::point(side)), I::point(more)).lo;
                let hi = add_o(mul_o(I::point((k[a] + 1) as f64), I::point(side)), I::point(more)).hi;
                I::new(lo, hi)
            });
            if !b.iter().all(|iv| iv.is_finite()) {
                return ([I::ENTIRE; 3], shape.clone());
            }
            let base = local.map_or_else(|| shape.clone(), |l| l.tape_over(&b));
            if base.len() <= 32 {
                return (b, base);
            }
            let mut ch = vec![ink_core::tape::BOTH; base.len()];
            eval_interval(&base, ctx, b, Some(&mut ch));
            (b, base.narrowed(&ch))
        });
        let (b, tape) = (*b, tape.clone());
        self.last_over = Some((k, b, tape.clone()));
        if (0..3).all(|a| b[a].lo <= need[a].lo && need[a].hi <= b[a].hi) { (b, tape) } else { (EVERYWHERE, self.shape.clone()) }
    }

    /// `from` each of `starts` in turn; past a few hundred, those it would turn back at once (air,
    /// or held thick) are first set aside together, in parallel, a tape narrowed to each run of them.
    pub(crate) fn each_from(&mut self, starts: &[V3], seen: &(dyn Fn(V3) -> bool + Sync)) {
        if starts.len() < 256 {
            starts.iter().for_each(|&x| self.from(x, seen));
        } else {
            Self::keep_probe_starts(self.shape, self.local, self.ctx, self.s, starts, seen).into_iter().for_each(|x| self.walk(x, seen, false, true));
        }
    }

    /// The starts `from` does not turn back at once: in material (`f <= 0`) and not held thick
    /// (`seen && thick`), in order.
    pub(super) fn keep_probe_starts(shape: &Arc<Tape>, local: Option<&crate::octree::Local<'_>>, ctx: &Ctx, s: f64, pts: &[V3], seen: &(dyn Fn(V3) -> bool + Sync)) -> Vec<V3> {
        let thick_d = THICK * s;
        let check_chunk = |chunk: &[V3]| -> Vec<V3> {
            use interval::{I, add_o, sub_o};
            let mut valid = true;
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for &p in chunk {
                if !p.iter().all(|v| v.is_finite()) {
                    valid = false;
                    break;
                }
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            let (bx, tape): ([I; 3], Arc<Tape>) = if valid && thick_d.is_finite() {
                let b: [I; 3] = std::array::from_fn(|a| I::new(sub_o(I::point(lo[a]), I::point(thick_d)).lo, add_o(I::point(hi[a]), I::point(thick_d)).hi));
                if b.iter().all(|iv| iv.is_finite()) {
                    let base = local.map_or_else(|| shape.clone(), |l| l.tape_over(&b));
                    if base.len() > 32 {
                        let mut ch = vec![ink_core::tape::BOTH; base.len()];
                        eval_interval(&base, ctx, b, Some(&mut ch));
                        (b, base.narrowed(&ch))
                    } else {
                        (b, base)
                    }
                } else {
                    (EVERYWHERE, shape.clone())
                }
            } else {
                (EVERYWHERE, shape.clone())
            };
            let mut vals = Vec::with_capacity(chunk.len());
            eval_points(&tape, ctx, chunk, &mut vals);
            let mut check_thick_idx = Vec::new();
            let mut check_thick_pts = Vec::new();
            let mut keep = vec![false; chunk.len()];
            for (i, (&p, &v)) in chunk.iter().zip(&vals).enumerate() {
                if v <= 0.0 {
                    if seen(p) {
                        check_thick_idx.push(i);
                        check_thick_pts.push(p);
                    } else {
                        keep[i] = true;
                    }
                }
            }
            if !check_thick_pts.is_empty() {
                let th = thick((&tape, bx), shape, local, ctx, &check_thick_pts, thick_d);
                for (&i, &is_thick) in check_thick_idx.iter().zip(&th) {
                    if !is_thick {
                        keep[i] = true;
                    }
                }
            }
            chunk.iter().zip(keep).filter_map(|(&p, k)| k.then_some(p)).collect()
        };
        pts.par_chunks(128).flat_map_iter(check_chunk).collect()
    }

    /// Whether `near(p, r)` holds an unheld point joined to `p` (`p` in material), without its
    /// allocation and sort: the same distance test, so the walk turns back exactly where it would.
    /// Probes `p`'s own hash cell first.
    pub(super) fn has_met_unheld(&self, tape: &Tape, p: V3, r: f64) -> bool {
        if !(p.iter().all(|v| v.is_finite()) && r > 0.0 && r.is_finite()) {
            return false;
        }
        let k = p.map(|v| (v / (STRIDE * self.s)).floor() as i64);
        let check_bucket = |key: [i64; 3]| -> bool {
            let Some(bucket) = self.reached.get(&key) else {
                return false;
            };
            bucket.iter().any(|&q| {
                let at = self.out.at[q as usize];
                // A point at `p` itself is joined to it: `p` is in material.
                !self.out.held[q as usize] && v3::norm(v3::sub(at, p)) < r && (at == p || self.joined(tape, p, at, r))
            })
        };
        if check_bucket(k) {
            return true;
        }
        for dz in -1..=1i64 {
            let Some(kz) = k[2].checked_add(dz) else { continue };
            for dy in -1..=1i64 {
                let Some(ky) = k[1].checked_add(dy) else { continue };
                for dx in -1..=1i64 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let Some(kx) = k[0].checked_add(dx) else { continue };
                    if check_bucket([kx, ky, kz]) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn joined(&self, tape: &Tape, p: V3, q: V3, step: f64) -> bool {
        let d = v3::sub(q, p);
        let n = ((v3::norm(d) / step * (BETWEEN + 1) as f64).ceil() as usize).max(BETWEEN + 1);
        let inv_n = 1.0 / n as f64;
        thread_local! {
            static JOIN_F: std::cell::Cell<Vec<f64>> = const { std::cell::Cell::new(Vec::new()) };
        }
        let mut f = JOIN_F.try_with(std::cell::Cell::take).unwrap_or_default();
        let ok = if n - 1 <= 16 {
            let mut at = [[0.0; 3]; 16];
            for k in 1..n {
                let t = k as f64 * inv_n;
                at[k - 1] = [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
            }
            eval_points(tape, self.ctx, &at[..n - 1], &mut f);
            f.iter().all(|&v| v <= 0.0)
        } else {
            let at: Vec<V3> = (1..n).map(|k| v3::add(p, v3::scale(d, k as f64 * inv_n))).collect();
            eval_points(tape, self.ctx, &at, &mut f);
            f.iter().all(|&v| v <= 0.0)
        };
        let _ = JOIN_F.try_with(|c| c.set(f));
        ok
    }

    fn middle(&self, tape: &Tape, q: V3, most: f64) -> V3 {
        let g = eval::eval_grads(tape, self.ctx, &[q])[0];
        let Some((n, d)) = unit_plane(&g) else { return q };
        let at = |t: f64| v3::sub(q, v3::scale(n, t));
        let first = d.clamp(most / 4096.0, most);
        let ts: Vec<f64> = std::iter::successors(Some(first), |t| (*t < most).then_some((2.0 * t).min(most))).collect();
        let mut f = Vec::new();
        eval_points(tape, self.ctx, &ts.iter().map(|&t| at(t)).collect::<Vec<V3>>(), &mut f);
        let air = f.iter().position(|&v| v > 0.0).unwrap_or(f.len());
        let Some(least) = (0..air).min_by(|&a, &b| f[a].total_cmp(&f[b])) else { return q };
        if f[least] >= g[0] || least + 1 == f.len() {
            return q;
        }
        let (mut lo, mut hi) = (if least == 0 { 0.0 } else { ts[least - 1] }, ts[least + 1]);
        for _ in 0..6 {
            let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            eval_points(tape, self.ctx, &[at(a), at(b)], &mut f);
            if f[0] <= f[1] { hi = b } else { lo = a }
        }
        let mid = at(0.5 * (lo + hi));
        if eval::eval_point(tape, self.ctx, mid) <= 0.0 { mid } else { q }
    }

    fn across(&self, tape: &Tape, mut q: V3, along: &[V3], most: f64) -> V3 {
        let ts: Vec<f64> = (0..=5).rev().map(|k| most / f64::from(1u32 << k)).collect();
        let mut f = Vec::new();
        for &e in along {
            let at = |t: f64| v3::add(q, v3::scale(e, t));
            eval_points(tape, self.ctx, &[1.0, -1.0].iter().flat_map(|sg| ts.iter().map(move |t| sg * t)).map(at).collect::<Vec<V3>>(), &mut f);
            let first = |f: &[f64]| f.iter().position(|&v| v > 0.0).map(|k| (if k == 0 { 0.0 } else { ts[k - 1] }, ts[k]));
            let (Some(mut up), Some(mut down)) = (first(&f[..ts.len()]), first(&f[ts.len()..])) else { continue };
            for _ in 0..3 {
                let (a, b) = (0.5 * (up.0 + up.1), 0.5 * (down.0 + down.1));
                eval_points(tape, self.ctx, &[at(a), at(-b)], &mut f);
                up = if f[0] > 0.0 { (up.0, a) } else { (a, up.1) };
                down = if f[1] > 0.0 { (down.0, b) } else { (b, down.1) };
            }
            let mid = at(0.25 * (up.0 + up.1 - down.0 - down.1));
            if eval::eval_point(tape, self.ctx, mid) <= 0.0 {
                q = mid;
            }
        }
        q
    }

    fn land(&self, tape: &Tape, p: V3, raw: V3, way: V3, step: f64) -> Option<V3> {
        let mid = self.middle(tape, raw, step);
        let g = eval::eval_grads(tape, self.ctx, &[mid])[0];
        let unit = |e: V3| (v3::norm(e) > 0.1).then(|| v3::unit(e));
        let along: Vec<V3> = match unit_normal(&g) {
            Some(n) => unit(v3::cross(n, way)).into_iter().collect(),
            None => {
                let least = (0..3).min_by(|&a, &b| way[a].abs().total_cmp(&way[b].abs())).expect("an axis");
                let u = v3::unit(v3::cross(way, std::array::from_fn(|a| f64::from(a == least))));
                vec![u, v3::cross(way, u)]
            }
        };
        [self.across(tape, mid, &along, step), mid, raw].into_iter().find(|&q| self.joined(tape, p, q, step))
    }

    /// Where a rod thinner than `shortest` leaves `p`, off the ways `leads` took: where spheres a few
    /// of its widths across meet it, their points nearer each other than that width is seen from
    /// them. A sheet or a lump meets a sphere all round, and the ways tried follow those.
    fn around(&self, tape: &Tape, p: V3, leads: &[V3], shortest: f64) -> Vec<V3> {
        let mut f = Vec::new();
        // Its width: the least way through it along an axis, air to air.
        let ts: Vec<f64> = (0..=12).rev().map(|k| shortest / f64::from(1u32 << k)).collect();
        let rays: Vec<V3> = (0..6).flat_map(|q| ts.iter().map(move |&t| std::array::from_fn(|a| if a == q / 2 { [t, -t][q % 2] } else { 0.0 }))).collect();
        eval_points(tape, self.ctx, &rays.iter().map(|d| v3::add(p, *d)).collect::<Vec<V3>>(), &mut f);
        let air: Vec<Option<f64>> = f.chunks(ts.len()).map(|ray| ray.iter().position(|&v| v > 0.0).map(|k| ts[k])).collect();
        let Some(width) = (0..3).filter_map(|a| Some(air[2 * a]? + air[2 * a + 1]?)).min_by(f64::total_cmp) else {
            return Vec::new();
        };
        for r in [2.0 * width, 4.0 * width] {
            let at: Vec<V3> = sphere().iter().map(|d| v3::add(p, v3::scale(*d, r))).collect();
            eval_points(tape, self.ctx, &at, &mut f);
            let mut meets: Vec<V3> = Vec::new();
            for (d, _) in sphere().iter().zip(&f).filter(|x| *x.1 <= 0.0) {
                if !meets.iter().any(|m| v3::dot(*m, *d) > LED) {
                    meets.push(*d);
                }
            }
            if meets.len() > ROD {
                return Vec::new();
            }
            let found: Vec<V3> = meets
                .iter()
                .filter(|d| !leads.iter().any(|l| v3::dot(*l, **d) > LED * v3::norm(*l)))
                .filter_map(|d| self.land(tape, p, v3::add(p, v3::scale(*d, r)), *d, r))
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    fn ways(g: &[f64; 4]) -> Vec<V3> {
        let Some(n) = unit_normal(g) else {
            return (0..27i32)
                .map(|k| [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1])
                .filter(|d| matches!(d.iter().filter(|v| **v != 0).count(), 1 | 2))
                .map(|d| v3::unit(d.map(f64::from)))
                .collect();
        };
        let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).expect("an axis");
        let u = v3::unit(v3::cross(n, std::array::from_fn(|a| f64::from(a == least))));
        let w = v3::cross(n, u);
        (0..8).map(|k| f64::from(k) * std::f64::consts::FRAC_PI_4).map(|a| v3::add(v3::scale(u, a.cos()), v3::scale(w, a.sin()))).chain([v3::scale(n, -1.0)]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::graph;

    #[test]
    fn thick_affine_and_convex_fast_paths_match_point_sampling() {
        let ctx = Ctx::new(0.0, Vec::new());
        let within = [interval::I::new(-5.0, 5.0); 3];

        // Affine half-space: x - 1.0 <= 0.
        let mut g = graph::Graph::new();
        let x = g.var(graph::Var::X);
        let one = g.constant(1.0);
        let plane_expr = g.sub(x, one);
        let plane = Tape::new(&g, plane_expr);
        let pts = [[0.9, 0.0, 0.0], [0.5, 0.2, -0.3], [1.0, 0.0, 0.0], [1.05, 0.1, 0.0], [0.0, 0.0, 0.0]];
        let got = thick((&plane, within), &plane, None, &ctx, &pts, 0.5);
        assert_eq!(got, vec![true, true, true, false, true]);

        // Convex sphere: x^2 + y^2 + z^2 - 4.0 <= 0 (radius 2).
        let mut g2 = graph::Graph::new();
        let (x, y, z) = (g2.var(graph::Var::X), g2.var(graph::Var::Y), g2.var(graph::Var::Z));
        let x2 = g2.un(graph::UnOp::Square, x);
        let y2 = g2.un(graph::UnOp::Square, y);
        let z2 = g2.un(graph::UnOp::Square, z);
        let xy2 = g2.add(x2, y2);
        let r2 = g2.add(xy2, z2);
        let four = g2.constant(4.0);
        let sphere_expr = g2.sub(r2, four);
        let sphere = Tape::new(&g2, sphere_expr);
        // Point near surface at r = 1.99 with thickness 0.5 stays inside (r = 1.49 >= 0),
        // while r = 2.05 is outside; thickness 4.5 shoots past the opposite side (r = -2.51 > 2).
        let spts = [[1.99, 0.0, 0.0], [0.0, 1.99, 0.0], [0.0, 0.0, 1.99], [2.05, 0.0, 0.0]];
        assert_eq!(thick((&sphere, within), &sphere, None, &ctx, &spts, 0.5), vec![true, true, true, false]);
        assert_eq!(thick((&sphere, within), &sphere, None, &ctx, &spts, 4.5), vec![false, false, false, false]);
    }
}
