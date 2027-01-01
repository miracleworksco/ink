//! One solid's box cover: cells, their half-space cuts and linear models, and on-demand splitting.

use super::geom::{SHORT_TAPE, clamp_to, clip_box, grad_world, octree_of, project_in, slack, tape_for_box, tape_near_point, v_dot, v_norm, v_scale, v_sub};
use super::{EMPTY, GRAD_COST, LIN_NONE, LIN_SOME, LIN_UNTRIED, NONE, OPEN, SPLIT, TERMINAL};
use crate::octree::{CellSign, SdfOctree};
use crate::rigid::RigidTransform;
use crate::scene::LocalShape;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_every_in, eval_interval_grad_every_in, eval_interval_in, eval_point};
use ink_core::interval::{G, I, mag};
use ink_core::tape::{BOTH, Tape};
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// The solid's points `x` of a box have `g . (x - c) <= tau` about the box's centre `c`, and
/// the field is at least `base + g . (x - c)` throughout the box.
#[derive(Clone, Copy)]
pub(super) struct Half {
    pub(super) g: V3,
    pub(super) tau: f64,
    pub(super) base: f64,
}

/// At most this many half-spaces are kept per box.
pub(super) const MAX_HALVES: usize = 6;

/// One box of a solid's cover, in the solid's local frame.
pub(super) struct Cell {
    pub(super) lo: V3,
    pub(super) hi: V3,
    pub(super) f_lo: f64,
    pub(super) f_hi: f64,
    pub(super) tape: Arc<Tape>,
    pub(super) oct: u32,
    pub(super) first: u32,
    pub(super) n: u8,
    pub(super) state: u8,
    depth: u8,
    lin: u8,
    /// Where `lin == LIN_SOME`: this box's half-spaces, in the side's `halves`.
    half0: u32,
    halves: u8,
    /// How far, per axis, the partials of the terms shaping the solid here stray from
    /// constant: times the box's extent, how loosely a half-space can bound the solid. 0
    /// along an axis the solid is flat or an extrusion along: no split there says more.
    w: V3,
}

impl Cell {
    #[inline]
    pub(super) fn centre(&self) -> V3 {
        std::array::from_fn(|k| 0.5 * self.lo[k] + 0.5 * self.hi[k])
    }
    #[inline]
    pub(super) fn half(&self) -> V3 {
        let c = self.centre();
        std::array::from_fn(|k| (self.hi[k] - c[k]).max(c[k] - self.lo[k]))
    }
    /// How loosely the box bounds its solid: the most a half-space's slope can stray across it.
    #[inline]
    pub(super) fn loose(&self) -> f64 {
        (0..3).map(|k| self.w[k].min(1e6) * (self.hi[k] - self.lo[k])).fold(0.0, f64::max)
    }
}

/// One placed solid and its cover.
pub(super) struct Side<'a> {
    pub(super) shape: &'a LocalShape,
    pub(super) pose: &'a RigidTransform,
    pub(super) oct: Option<&'a SdfOctree>,
    pub(super) ctx: &'a Ctx,
    pub(super) cells: Vec<Cell>,
    halves: Vec<Half>,
    pub(super) slots: Vec<I>,
    choices: Vec<u8>,
    pub(super) grads: Vec<G>,
    pub(super) values: Vec<I>,
    /// Each tape's terms: the field is the largest of them, each as it is or negated. The
    /// tape is held so its address stays its own.
    terms: FxHashMap<usize, (Arc<Tape>, Arc<[(u32, bool)]>)>,
    pub(super) n_evals: usize,
    pub(super) work: u64,
    min_cell: f64,
    max_cells: usize,
    pub(super) refined: bool,
}

impl<'a> Side<'a> {
    pub(super) fn new(shape: &'a LocalShape, pose: &'a RigidTransform, ctx: &'a Ctx, min_cell: f64, max_cells: usize) -> Self {
        let oct = octree_of(shape, ctx);
        let mut s = Self {
            shape,
            pose,
            oct,
            ctx,
            cells: Vec::new(),
            halves: Vec::new(),
            slots: Vec::new(),
            choices: Vec::new(),
            grads: Vec::new(),
            values: Vec::new(),
            terms: FxHashMap::default(),
            n_evals: 0,
            work: 0,
            min_cell,
            max_cells,
            refined: false,
        };
        let root = match oct {
            Some(o) if !o.nodes.is_empty() => {
                let n = &o.nodes[0];
                s.cell(n.aabb.lo, n.aabb.hi, n.sdf_lo, n.sdf_hi, n.local().cloned().unwrap_or_else(|| Arc::clone(&shape.tape)), 0, 0)
            }
            _ => {
                let v = s.eval_box(&shape.tape, shape.local_aabb.lo, shape.local_aabb.hi);
                s.cell(shape.local_aabb.lo, shape.local_aabb.hi, v.lo, v.hi, Arc::clone(&shape.tape), NONE, 0)
            }
        };
        s.cells.push(root);
        s
    }

    fn cell(&self, lo: V3, hi: V3, f_lo: f64, f_hi: f64, tape: Arc<Tape>, oct: u32, depth: u8) -> Cell {
        Cell { lo, hi, f_lo, f_hi, tape, oct, first: NONE, n: 0, state: if f_lo > 0.0 { EMPTY } else { OPEN }, depth, lin: LIN_UNTRIED, half0: 0, halves: 0, w: [1.0; 3] }
    }

    #[inline]
    pub(super) fn halves_of(&self, ci: usize) -> &[Half] {
        let c = &self.cells[ci];
        &self.halves[c.half0 as usize..c.half0 as usize + c.halves as usize]
    }

    /// A point evaluation's cost in tape instructions: the tape there is not looked up twice.
    #[inline]
    fn point_cost(&self) -> u64 {
        self.shape.tape.len().min(1024) as u64
    }

    pub(super) fn terms_of(&mut self, tape: &Arc<Tape>) -> Arc<[(u32, bool)]> {
        let key = Arc::as_ptr(tape) as usize;
        if let Some((_, t)) = self.terms.get(&key) {
            return Arc::clone(t);
        }
        let t: Arc<[(u32, bool)]> = tape.conjuncts().into_iter().map(|(i, below, _)| (i as u32, below)).collect();
        self.terms.insert(key, (Arc::clone(tape), Arc::clone(&t)));
        t
    }

    pub(super) fn eval_box(&mut self, tape: &Tape, lo: V3, hi: V3) -> I {
        self.n_evals += 1;
        self.work += tape.len() as u64;
        eval_interval_in(tape, self.ctx, [I::new(lo[0], hi[0]), I::new(lo[1], hi[1]), I::new(lo[2], hi[2])], None, &mut self.slots)
    }

    /// Certified range of the field at a world point.
    pub(super) fn range_at(&mut self, p: V3) -> I {
        let b = self.pose.inv_apply_box(&[I::point(p[0]), I::point(p[1]), I::point(p[2])]);
        let bx = Aabb::new([b[0].lo, b[1].lo, b[2].lo], [b[0].hi, b[1].hi, b[2].hi]);
        self.n_evals += 1;
        self.work += self.point_cost();
        eval_interval_in(tape_for_box(self.shape, self.oct, &bx), self.ctx, b, None, &mut self.slots)
    }

    pub(super) fn value(&mut self, p: V3) -> f64 {
        let q = self.pose.inv_apply_point(p);
        self.n_evals += 1;
        self.work += self.point_cost();
        eval_point(tape_near_point(self.shape, self.oct, q), self.ctx, q)
    }

    pub(super) fn grad(&mut self, p: V3) -> [f64; 4] {
        self.n_evals += 1;
        self.work += 2 * self.point_cost();
        grad_world(self.shape, self.oct, self.pose, self.ctx, p)
    }

    pub(super) fn project(&mut self, p: V3, tol: f64) -> Option<V3> {
        let before = self.n_evals;
        let r = project_in(self.shape, self.oct, self.pose, self.ctx, p, tol, &mut self.n_evals);
        self.work += 2 * self.point_cost() * (self.n_evals - before) as u64;
        r
    }

    /// A point of the solid, proven, within a few steps inward of `p`.
    pub(super) fn settle_inside(&mut self, p: V3) -> Option<V3> {
        let mut q = p;
        let mut eps = 4.0 * f64::EPSILON * (1.0 + p.iter().fold(0.0f64, |m, x| m.max(x.abs())));
        for _ in 0..8 {
            let hi = self.range_at(q).hi;
            if hi <= 0.0 {
                return Some(q);
            }
            let g = self.grad(q);
            let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
            if !(n2 > 1e-24 && n2.is_finite() && hi.is_finite()) {
                return None;
            }
            let step = (hi + eps * n2.sqrt()) / n2;
            q = [q[0] - step * g[1], q[1] - step * g[2], q[2] - step * g[3]];
            eps *= 8.0;
        }
        None
    }

    /// Bounds the partials of the field and of each of its terms over the box, once. The
    /// field is the largest of its terms, so the solid lies where each is at most 0: a
    /// half-space per term whose partials are bounded, which at an edge is one per face. The
    /// box shrinks to what those leave, and its range to what they allow.
    pub(super) fn ensure_lin(&mut self, ci: usize) {
        let c = &self.cells[ci];
        if c.lin != LIN_UNTRIED || c.state == EMPTY {
            return;
        }
        if c.f_hi < 0.0 || c.tape.ssa.is_empty() || !(c.depth >= 2 || c.tape.len() <= SHORT_TAPE) {
            self.cells[ci].lin = LIN_NONE;
            return;
        }
        let (lo, hi, centre, h, tape) = (c.lo, c.hi, c.centre(), c.half(), Arc::clone(&c.tape));
        let terms = self.terms_of(&tape);
        eval_interval_grad_every_in(&tape, self.ctx, [I::new(lo[0], hi[0]), I::new(lo[1], hi[1]), I::new(lo[2], hi[2])], &mut self.grads);
        eval_interval_every_in(&tape, self.ctx, [I::point(centre[0]), I::point(centre[1]), I::point(centre[2])], &mut self.values);
        self.n_evals += 2;
        self.work += (GRAD_COST + 1) * tape.len() as u64;
        let root = &self.grads[tape.ssa.len() - 1];
        // Half a partial's range: 0 for a plane's, unbounded where the partial is.
        let stray = |d: &[I; 3]| -> V3 { std::array::from_fn(|k| if d[k].is_finite() { 0.5 * (d[k].hi - d[k].lo) } else { f64::INFINITY }) };
        let mut w = [0.0f64; 3];
        let (mut f_lo, f_hi) = (self.cells[ci].f_lo.max(root.v.lo), self.cells[ci].f_hi.min(root.v.hi));
        let half0 = self.halves.len();
        let mut found: Vec<(f64, Half)> = Vec::new();
        for &(i, below) in terms.iter() {
            let g = &self.grads[i as usize];
            let (v_lo, v_hi) = if below { (g.v.lo, g.v.hi) } else { (-g.v.hi, -g.v.lo) };
            f_lo = f_lo.max(v_lo);
            // At most 0 throughout the box: it removes nothing here.
            if v_hi < 0.0 {
                continue;
            }
            let wt = stray(&g.d);
            w = std::array::from_fn(|k| w[k].max(wt[k]));
            if !g.d.iter().all(|d| d.is_finite()) {
                continue;
            }
            let at = self.values[i as usize];
            let (sign, at_lo) = if below { (1.0, at.lo) } else { (-1.0, -at.hi) };
            if !at_lo.is_finite() {
                continue;
            }
            let mid: V3 = std::array::from_fn(|k| 0.5 * g.d[k].lo + 0.5 * g.d[k].hi);
            let rad: V3 = std::array::from_fn(|k| (g.d[k].hi - mid[k]).max(mid[k] - g.d[k].lo));
            let e: f64 = (0..3).map(|k| rad[k] * h[k]).sum();
            let swing: f64 = (0..3).map(|k| mag(g.d[k]) * h[k]).sum();
            let s = slack(at_lo.abs() + swing);
            let lb_term = at_lo - swing - s;
            if lb_term.is_finite() {
                f_lo = f_lo.max(lb_term);
            }
            // Normalize the half-space to unit gradient so huge field scales (e.g. 1e200 * sdf)
            // never overflow downstream dot products or clip bounds.
            let ng = v_norm(mid);
            if ng > 0.0 && ng.is_finite() && e.is_finite() && s.is_finite() {
                let g_unit = v_scale(mid, sign / ng);
                let e_n = e / ng;
                let at_n = at_lo / ng;
                let s_n = s / ng + slack(e_n.abs() + at_n.abs() + h[0] + h[1] + h[2]);
                let tau = e_n - at_n + s_n;
                let base = at_n - e_n - s_n;
                if g_unit.iter().all(|v| v.is_finite()) && tau.is_finite() && base.is_finite() {
                    found.push((at_n, Half { g: g_unit, tau, base }));
                }
            }
        }
        let cell = &mut self.cells[ci];
        (cell.w, cell.f_lo, cell.f_hi, cell.lin) = (w, f_lo, f_hi, LIN_NONE);
        if f_lo > 0.0 {
            cell.state = EMPTY;
            return;
        }
        // The terms nearest their surfaces say the most.
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.truncate(MAX_HALVES);
        let (mut tlo, mut thi) = (lo, hi);
        for (_, x) in &found {
            match clip_box(tlo, thi, x.g, centre, x.tau) {
                Some(b) => (tlo, thi) = b,
                None => {
                    cell.state = EMPTY;
                    return;
                }
            }
        }
        // About the shrunk box's centre.
        let shift = v_sub(Aabb::new(tlo, thi).center(), centre);
        (cell.lo, cell.hi) = (tlo, thi);
        if !found.is_empty() && shift.iter().all(|v| v.is_finite()) {
            let mut kept = 0u8;
            for (_, x) in found {
                let along = v_dot(x.g, shift);
                let sa = slack(along);
                let tau = x.tau - along + sa;
                let base = x.base + along - sa;
                if along.is_finite() && sa.is_finite() && tau.is_finite() && base.is_finite() {
                    self.halves.push(Half { tau, base, ..x });
                    kept += 1;
                }
            }
            if kept > 0 {
                (cell.half0, cell.halves, cell.lin) = (half0 as u32, kept, LIN_SOME);
            }
        }
    }

    /// Whether the box's children are the octree's: made without an evaluation.
    pub(super) fn splits_free(&self, ci: usize) -> bool {
        let c = &self.cells[ci];
        c.state == OPEN && c.f_hi >= 0.0 && c.oct != NONE && c.tape.len() > SHORT_TAPE && self.oct.is_some_and(|o| !o.nodes[c.oct as usize].is_leaf())
    }

    /// The nearest point of the shape's bounds, where its octree's tapes hold.
    pub(super) fn clamp_in(&self, p: V3) -> V3 {
        let b = &self.shape.local_aabb;
        self.pose.apply_point(clamp_to(self.pose.inv_apply_point(p), b.lo, b.hi))
    }

    /// Makes the box's children: the octree's while its tape is long (their tapes are already
    /// narrowed), else two halves along the axis its half-spaces are loosest along, so a box
    /// stays whole across a flat face and long along an extrusion. False where the box
    /// cannot be split or would gain nothing: its half-spaces are exact.
    pub(super) fn expand(&mut self, ci: usize) -> bool {
        match self.cells[ci].state {
            SPLIT => return true,
            OPEN => {}
            _ => return false,
        }
        if self.cells[ci].f_hi < 0.0 {
            self.cells[ci].state = TERMINAL;
            return false;
        }
        let first = self.cells.len() as u32;
        if let Some(o) = self.oct
            && self.cells[ci].oct != NONE
        {
            let node = &o.nodes[self.cells[ci].oct as usize];
            if !node.is_leaf() && self.cells[ci].tape.len() > SHORT_TAPE {
                let (depth, parent) = (self.cells[ci].depth, Arc::clone(&self.cells[ci].tape));
                for k in node.first_child..node.first_child + node.child_count as u32 {
                    let ch = &o.nodes[k as usize];
                    if ch.sign == CellSign::Outside {
                        continue;
                    }
                    let tape = ch.local().cloned().unwrap_or_else(|| Arc::clone(&parent));
                    let cell = self.cell(ch.aabb.lo, ch.aabb.hi, ch.sdf_lo, ch.sdf_hi, tape, k, depth.saturating_add(1));
                    self.cells.push(cell);
                }
                return self.finish(ci, first);
            }
        }
        self.ensure_lin(ci);
        let c = &self.cells[ci];
        if c.state == EMPTY {
            return false;
        }
        let axis = (0..3)
            .filter(|&k| c.w[k] > 0.0 && c.hi[k] - c.lo[k] > self.min_cell)
            .max_by(|&i, &j| (c.w[i].min(1e6) * (c.hi[i] - c.lo[i])).total_cmp(&(c.w[j].min(1e6) * (c.hi[j] - c.lo[j]))));
        let Some(axis) = axis else {
            self.cells[ci].state = TERMINAL;
            return false;
        };
        if self.cells.len() + 2 > self.max_cells || c.depth == u8::MAX {
            self.cells[ci].state = TERMINAL;
            return false;
        }
        let (lo, hi, depth, tape) = (c.lo, c.hi, c.depth, Arc::clone(&c.tape));
        let mid = 0.5 * (lo[axis] + hi[axis]);
        self.refined = true;
        for side in 0..2 {
            let (mut l, mut h) = (lo, hi);
            if side == 0 {
                h[axis] = mid
            } else {
                l[axis] = mid
            }
            let narrow = tape.len() > 64;
            let v = if narrow {
                self.choices.clear();
                self.choices.resize(tape.len(), BOTH);
                self.n_evals += 1;
                self.work += tape.len() as u64;
                eval_interval_in(&tape, self.ctx, [I::new(l[0], h[0]), I::new(l[1], h[1]), I::new(l[2], h[2])], Some(&mut self.choices), &mut self.slots)
            } else {
                self.eval_box(&tape, l, h)
            };
            if v.lo > 0.0 {
                continue;
            }
            let child_tape = if narrow && v.hi >= 0.0 { tape.narrowed(&self.choices) } else { Arc::clone(&tape) };
            let cell = self.cell(l, h, v.lo, v.hi, child_tape, NONE, depth + 1);
            self.cells.push(cell);
        }
        self.finish(ci, first)
    }

    fn finish(&mut self, ci: usize, first: u32) -> bool {
        let n = self.cells.len() as u32 - first;
        let cell = &mut self.cells[ci];
        if n == 0 {
            cell.state = EMPTY;
            return false;
        }
        cell.first = first;
        cell.n = n as u8;
        cell.state = SPLIT;
        true
    }
}
