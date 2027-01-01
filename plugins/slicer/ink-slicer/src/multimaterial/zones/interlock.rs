//! Exact touching-zone tests and the two alternating SDF material partitions.

use super::{InterlockConfig, InterlockFieldSet, InterlockPhase, MultiMaterialPart};
use crate::error::{Result, SlicerError};
use crate::sdf::SdfField;
use ink_core::eval::{Ctx, eval_interval, eval_point};
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::sync::Arc;

impl MultiMaterialPart {
    /// Construct exact paired even-band and odd-band SDFs for mechanical interlocking across
    /// touching material boundaries. Returns `Ok(None)` when interlocking is disabled, when
    /// fewer than 2 zones exist, or when no zones physically touch.
    pub(in crate::multimaterial) fn build_interlock_fields(
        &self,
        cfg: &InterlockConfig,
    ) -> Result<Option<InterlockFieldSet>> {
        cfg.validate()?;
        if !cfg.is_enabled() || self.zones.len() < 2 {
            return Ok(None);
        }
        let Some(src) = &self.interlock_source else {
            return Err(SlicerError::InvalidConfig(
                "SDF mechanical interlock requires a multi-material part loaded from .ink source"
                    .into(),
            ));
        };
        let k = self.zones.len();
        if src.tie_nodes.len() != k {
            return Ok(None);
        }

        // 1. Identify pairs of tie-broken zones that actually touch (within 0.05 mm) so separate
        //    islands with air gaps never falsely bridge.
        let tie_tapes: Vec<Tape> = src
            .tie_nodes
            .iter()
            .map(|&n| Tape::new(&src.graph, n))
            .collect();
        let mut touching_pairs = Vec::new();
        let mut touches = vec![vec![false; k]; k];
        for i in 0..k {
            for j in (i + 1)..k {
                let z_lo = src.z_bounds[i][0].max(src.z_bounds[j][0]);
                let z_hi = src.z_bounds[i][1].min(src.z_bounds[j][1]);
                if z_hi < z_lo - 0.05 {
                    continue;
                }
                let box3 = [
                    I::new(src.model_lo[0], src.model_hi[0]),
                    I::new(src.model_lo[1], src.model_hi[1]),
                    I::new(z_lo.min(z_hi) - 0.05, z_lo.max(z_hi) + 0.05),
                ];
                if zones_touch(&tie_tapes[i], &tie_tapes[j], &src.ctx, box3, 0.05) {
                    touching_pairs.push((i, j));
                    touches[i][j] = true;
                    touches[j][i] = true;
                }
            }
        }
        if touching_pairs.is_empty() {
            return Ok(None);
        }

        let h = 0.5 * cfg.depth_mm;
        let mut g = src.graph.clone();

        // 2. Build the exact pinch-free sealed union `W_sealed` of all tie-broken zones.
        let mut u_tie = src.tie_nodes[0];
        for &n in &src.tie_nodes[1..] {
            u_tie = g.min(u_tie, n);
        }
        let w_sealed = if let Some(shape) = src.shared_shape {
            shape
        } else {
            // Ensure sealed depth exceeds both `h` and any configured `exterior_inset_mm`.
            let delta = (1.5 * h + 0.5)
                .max(1.5 * cfg.exterior_inset_mm + 0.5)
                .max(0.75);
            let x_var = g.var(Var::X);
            let y_var = g.var(Var::Y);
            let d_pos = g.constant(delta);
            let d_neg = g.constant(-delta);
            let xp = g.add(x_var, d_pos);
            let xm = g.add(x_var, d_neg);
            let yp = g.add(y_var, d_pos);
            let ym = g.add(y_var, d_neg);

            // Cache 4 cardinal XY shifts for each zone involved in at least one touching pair.
            let mut shifted: Vec<Option<[NodeId; 4]>> = vec![None; k];
            for &(i, j) in &touching_pairs {
                for idx in [i, j] {
                    if shifted[idx].is_none() {
                        let root = src.tie_nodes[idx];
                        let s_px = g.subst(root, &[(Var::X, xp)]);
                        let s_mx = g.subst(root, &[(Var::X, xm)]);
                        let s_py = g.subst(root, &[(Var::Y, yp)]);
                        let s_my = g.subst(root, &[(Var::Y, ym)]);
                        shifted[idx] = Some([s_px, s_mx, s_py, s_my]);
                    }
                }
            }
            let mut d_bridge: Option<NodeId> = None;
            for &(i, j) in &touching_pairs {
                let si = shifted[i].unwrap();
                let sj = shifted[j].unwrap();
                let b0 = g.max(si[1], sj[0]);
                let b1 = g.max(si[0], sj[1]);
                let b2 = g.max(si[3], sj[2]);
                let b3 = g.max(si[2], sj[3]);
                let m01 = g.min(b0, b1);
                let m23 = g.min(b2, b3);
                let pair_b = g.min(m01, m23);
                d_bridge = Some(match d_bridge {
                    Some(prev) => g.min(prev, pair_b),
                    None => pair_b,
                });
            }
            if let Some(db) = d_bridge {
                let eps = g.constant(1e-5);
                let cond = g.sub(u_tie, eps);
                let w_in = g.min(u_tie, db);
                g.select(cond, w_in, u_tie)
            } else {
                u_tie
            }
        };

        // 3. Build Z-gated, optionally exterior-inset expanded candidates per tie-broken zone.
        let z_var = g.var(Var::Z);
        let h_node = g.constant(h);
        let big = g.constant(1000.0);
        let inset_cond = if cfg.exterior_inset_mm > 0.0 {
            let neg_inset = g.constant(-cfg.exterior_inset_mm);
            Some(g.sub(w_sealed, neg_inset))
        } else {
            None
        };

        let mut expanded = Vec::with_capacity(k);
        for i in 0..k {
            let tie_i = src.tie_nodes[i];
            let z_lo = g.constant(src.z_bounds[i][0] - 1e-4);
            let z_hi = g.constant(src.z_bounds[i][1] + 1e-4);
            let below = g.sub(z_lo, z_var);
            let above = g.sub(z_var, z_hi);
            let z_slab = g.max(below, above);
            let shifted_i = g.sub(tie_i, h_node);
            let z_gated = g.select(z_slab, shifted_i, big);
            let eff = match inset_cond {
                Some(dc) => g.select(dc, z_gated, tie_i),
                None => z_gated,
            };
            expanded.push(eff);
        }

        // Forward and reverse priority expand into the zones that follow in each phase.
        // Keep the original graph insertion order, including the ascending neighbor order.
        let mut phase_nodes = |phase| {
            let mut nodes = vec![0; k];
            let mut earlier = None;
            for step in 0..k {
                let (i, later) = match phase {
                    InterlockPhase::Even => (step, (step + 1)..k),
                    InterlockPhase::Odd => {
                        let i = k - 1 - step;
                        (i, 0..i)
                    }
                };
                let neighbors: Vec<usize> = later.filter(|&j| touches[i][j]).collect();
                let own = if neighbors.is_empty() {
                    src.tie_nodes[i]
                } else {
                    let mut reach_union = src.tie_nodes[i];
                    for &j in &neighbors {
                        reach_union = g.min(reach_union, src.tie_nodes[j]);
                    }
                    let allowed = if neighbors.len() + 1 == k {
                        w_sealed
                    } else {
                        let eps = g.constant(1e-5);
                        let in_allowed = g.sub(reach_union, eps);
                        g.select(in_allowed, w_sealed, reach_union)
                    };
                    g.max(allowed, expanded[i])
                };
                nodes[i] = exclude_earlier(&mut g, own, earlier);
                earlier = Some(include_in_union(&mut g, earlier, own));
            }
            nodes
        };
        let even_nodes = phase_nodes(InterlockPhase::Even);
        let odd_nodes = phase_nodes(InterlockPhase::Odd);

        // 6. Compile paired SdfFields sharing the exact same model bounds. If an interlock phase
        //    completely absorbs a thin zone (`InvalidGeometry`), store `None` (print nothing on
        //    that phase) instead of falling back to the overlapping un-interlocked zone!
        let mut even_fields = Vec::with_capacity(k);
        let mut odd_fields = Vec::with_capacity(k);
        for i in 0..k {
            let zname = &self.zones[i].name;
            let et = Tape::new(&g, even_nodes[i]);
            let ot = Tape::new(&g, odd_nodes[i]);
            let compile = |phase: &str, tape| match SdfField::from_tape(
                format!("{}[{zname}:{phase}]", self.name),
                Arc::new(tape),
                src.ctx.clone(),
                src.model_lo,
                src.model_hi,
            ) {
                Ok(f) => Ok(Some(f)),
                Err(SlicerError::InvalidGeometry(_)) => Ok(None),
                Err(e) => Err(e),
            };
            even_fields.push(compile("even", et)?);
            odd_fields.push(compile("odd", ot)?);
        }

        Ok(Some(InterlockFieldSet {
            even_fields,
            odd_fields,
            touching_pairs,
        }))
    }

    /// Compile continuous 1-Lipschitz tie-broken nominal zone fields (without painted `select`
    /// `+1.0` jumps) for independent interlock depth verification.
    pub(in crate::multimaterial) fn build_nominal_tie_fields(
        &self,
    ) -> Result<Option<Vec<SdfField>>> {
        let Some(src) = &self.interlock_source else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(self.zones.len());
        for (i, z) in self.zones.iter().enumerate() {
            let t = Tape::new(&src.graph, src.tie_nodes[i]);
            out.push(SdfField::from_tape(
                format!("{}[{}:nom]", self.name, z.name),
                Arc::new(t),
                src.ctx.clone(),
                src.model_lo,
                src.model_hi,
            )?);
        }
        Ok(Some(out))
    }
}

/// Compute tight model-space Z bounds `[z_lo, z_hi]` where `tape` can be `<= 0` inside `lo..hi`.
pub(super) fn tight_z_bounds(tape: &Tape, ctx: &Ctx, lo: [f64; 3], hi: [f64; 3]) -> [f64; 2] {
    let x_i = I::new(lo[0], hi[0]);
    let y_i = I::new(lo[1], hi[1]);
    let mut z_lo = lo[2];
    let mut z_hi = hi[2];
    let steps = 64usize;
    let dz = (hi[2] - lo[2]) / steps as f64;
    if dz <= 1e-9 {
        return [z_lo, z_hi];
    }
    let mut found_lo = None;
    let mut found_hi = None;
    for k in 0..steps {
        let a = lo[2] + k as f64 * dz;
        let b = (a + dz).min(hi[2]);
        let iv = eval_interval(tape, ctx, [x_i, y_i, I::new(a, b)], None);
        if iv.lo <= 1e-4 {
            if found_lo.is_none() {
                found_lo = Some(a);
            }
            found_hi = Some(b);
        }
    }
    if let (Some(a), Some(b)) = (found_lo, found_hi) {
        // Refine lower and upper bounds via bisection (10 steps => ~0.001 * dz precision).
        let mut lo_a = a;
        let mut lo_b = (a + dz).min(b);
        for _ in 0..10 {
            let mid = 0.5 * (lo_a + lo_b);
            if eval_interval(tape, ctx, [x_i, y_i, I::new(lo_a, mid)], None).lo <= 1e-4 {
                lo_b = mid;
            } else {
                lo_a = mid;
            }
        }
        z_lo = lo_a;

        let mut hi_a = (b - dz).max(a);
        let mut hi_b = b;
        for _ in 0..10 {
            let mid = 0.5 * (hi_a + hi_b);
            if eval_interval(tape, ctx, [x_i, y_i, I::new(mid, hi_b)], None).lo <= 1e-4 {
                hi_a = mid;
            } else {
                hi_b = mid;
            }
        }
        z_hi = hi_b;
    }
    [z_lo, z_hi]
}

/// Exact interval branch-and-bound test: returns `true` if there exists a point in `root_box`
/// where both `ta <= tol` and `tb <= tol`.
fn zones_touch(ta: &Tape, tb: &Tape, ctx: &Ctx, root_box: [I; 3], tol: f64) -> bool {
    let mut stack = vec![root_box];
    let mut budget = 16384usize;
    while let Some(b) = stack.pop() {
        if budget == 0 {
            return false;
        }
        budget -= 1;
        let ia = eval_interval(ta, ctx, b, None);
        if ia.lo > tol {
            continue;
        }
        let ib = eval_interval(tb, ctx, b, None);
        if ib.lo > tol {
            continue;
        }
        let mid = [
            0.5 * (b[0].lo + b[0].hi),
            0.5 * (b[1].lo + b[1].hi),
            0.5 * (b[2].lo + b[2].hi),
        ];
        if eval_point(ta, ctx, mid) <= tol && eval_point(tb, ctx, mid) <= tol {
            return true;
        }
        let spans = [b[0].hi - b[0].lo, b[1].hi - b[1].lo, b[2].hi - b[2].lo];
        let (axis, max_span) = if spans[0] >= spans[1] && spans[0] >= spans[2] {
            (0, spans[0])
        } else if spans[1] >= spans[2] {
            (1, spans[1])
        } else {
            (2, spans[2])
        };
        if max_span <= 0.2 {
            // Check box corners at leaf resolution.
            for &dx in &[b[0].lo, b[0].hi] {
                for &dy in &[b[1].lo, b[1].hi] {
                    for &dz in &[b[2].lo, b[2].hi] {
                        if eval_point(ta, ctx, [dx, dy, dz]) <= tol
                            && eval_point(tb, ctx, [dx, dy, dz]) <= tol
                        {
                            return true;
                        }
                    }
                }
            }
            continue;
        }
        let m = 0.5 * (b[axis].lo + b[axis].hi);
        let mut left = b;
        let mut right = b;
        left[axis] = I::new(b[axis].lo, m);
        right[axis] = I::new(m, b[axis].hi);
        stack.push(left);
        stack.push(right);
    }
    false
}

pub(super) fn exclude_earlier(g: &mut Graph, own: NodeId, earlier: Option<NodeId>) -> NodeId {
    match earlier {
        Some(prev) => {
            let np = g.neg(prev);
            g.max(own, np)
        }
        None => own,
    }
}

pub(super) fn include_in_union(g: &mut Graph, earlier: Option<NodeId>, own: NodeId) -> NodeId {
    match earlier {
        Some(prev) => g.min(prev, own),
        None => own,
    }
}
