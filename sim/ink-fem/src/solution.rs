mod climb;
mod reads;
mod spr;

use crate::cells::{ALPHA, SimCell, locate, place};
use crate::creases::{BATCH, Corners, Geometry, Left, Loads, Mask, MaterialRead, MaterialReadBounds};
use crate::occupancy::at_xi;
use crate::octree::Grid;
use crate::report::Report;
use crate::system::cells_at;
use crate::{GRAIN, Physics};
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

pub const SUPPORT_MARGIN_MM: f64 = 2.0;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Solution {
    pub physics: Physics,
    pub h: f64,
    pub bounds: (V3, V3),
    pub(crate) origin: V3,
    pub(crate) dims: [i64; 3],
    #[serde(with = "crate::packed::cells")]
    pub(crate) cells: Vec<SimCell>,
    #[serde(with = "crate::packed::vec")]
    pub(crate) cell_at: Vec<u32>,
    #[serde(with = "crate::packed::vec")]
    pub node_idx: Vec<[i64; 3]>,
    #[serde(default)]
    pub(crate) depth: u8,
    #[serde(with = "crate::packed::vec")]
    pub(crate) node_reliable: Vec<bool>,
    #[serde(with = "crate::packed::vec")]
    pub u: Vec<f64>,
    /// A temperature difference or nonzero assembled power at some step.
    #[serde(default)]
    pub thermal_drive: bool,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) rhs: Vec<f64>,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) rhs_source: Vec<u16>,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) rhs_lifted: Vec<f64>,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) rhs_lifted_source: Vec<u16>,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) rhs_lifted_held_abs: Vec<f64>,
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) held: Vec<(u32, [f64; 3])>,
    #[serde(with = "crate::packed::vec")]
    pub(crate) cell_field: Vec<[f64; 6]>,
    /// Rigid clamps give singular stresses at their edges (Saint-Venant), so
    /// stress within the support margin is reported apart from the peak.
    #[serde(with = "crate::packed::vec")]
    pub(crate) near_support: Vec<u16>,
    /// How many times the support margin's cells may be doubled (0 to 2) and still leave the cell out of it: a
    /// grid twice or four times as coarse reads no nearer the fixes than these.
    #[serde(default, with = "crate::packed::vec")]
    pub(crate) clear: Vec<u8>,
    #[serde(default, with = "crate::packed::vec")]
    pub plane_holds: Vec<bool>,
    // The document keeps both the solve and a warm start. All copies read the
    // same surface, which on a lattice can dwarf the nodal field.
    #[serde(default, with = "crate::packed::shared")]
    pub(crate) surface_points: Arc<Vec<(u32, V3)>>,
    #[serde(default, with = "crate::packed::shared")]
    pub(crate) surface_own: Arc<Vec<(u32, V3)>>,
    #[serde(default, with = "crate::packed::shared")]
    pub(crate) surface_normals: Arc<Vec<V3>>,
    #[serde(default)]
    pub(crate) surface_held: Arc<Vec<Option<(u8, [f64; 3])>>>,
    #[serde(skip)]
    pub(crate) corners: Option<Arc<Corners>>,
    #[serde(skip)]
    pub(crate) key: Option<u128>,
    #[serde(skip)]
    pub(crate) loads: OnceLock<Loads>,
    #[serde(skip)]
    pub(crate) left: Left,
    #[serde(skip)]
    pub(crate) fields_set: bool,
    #[serde(skip)]
    pub(crate) climbed: OnceLock<(Vec<(u32, V3)>, Vec<u32>)>,
    #[serde(skip)]
    pub(crate) peaks: OnceLock<Vec<(f64, V3)>>,
    #[serde(skip)]
    pub(crate) reads: OnceLock<Vec<(u32, f64, V3)>>,
    #[serde(skip)]
    pub(crate) spr_adj: OnceLock<spr::SprAdj>,
    pub report: Report,
    #[serde(with = "crate::packed::vecs")]
    pub(crate) mode_shapes: Vec<Vec<f64>>,
}

/// A point on a grid plane lies in the closed cells on both sides; the first holding material wins.
fn cell_of(g: &Grid, dims: [i64; 3], cells: &[SimCell], cell_at: &[u32], p: V3) -> Option<(usize, V3)> {
    let [xs, ys, zs]: [Vec<i64>; 3] = std::array::from_fn(|a| {
        let plane = |i: i64| g.origin[a] + g.h * i as f64;
        let i = ((p[a] - g.origin[a]) / g.h).floor() as i64;
        [i, i - 1, i + 1].into_iter().filter(|&j| (0..dims[a]).contains(&j) && plane(j) <= p[a] && p[a] <= plane(j + 1)).collect()
    });
    let (xs, ys) = (&xs, &ys);
    zs.iter().flat_map(|&z| ys.iter().flat_map(move |&y| xs.iter().map(move |&x| [x, y, z]))).find_map(|i| locate(cells, cells_at(cells, cell_at, dims, i), g, p))
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Landing {
    pub physics: Physics,
    pub h: f64,
    pub bounds: (V3, V3),
    pub report: Report,
    pub(crate) origin: V3,
    pub(crate) dims: [i64; 3],
    #[serde(with = "crate::packed::cells")]
    pub(crate) cells: Vec<SimCell>,
    #[serde(with = "crate::packed::vec")]
    pub(crate) cell_at: Vec<u32>,
}

impl Landing {
    pub fn holds(&self, p: V3) -> bool {
        cell_of(&Grid::new(self.origin, self.h), self.dims, &self.cells, &self.cell_at, p).is_some()
    }
}

impl Solution {
    /// Trilinearly interpolates this solution's displacement/temperature field `u` onto `pos`
    /// (for warm-starting a finer or coarser grid solve of the same study). Any point outside this
    /// solution's cells stays `0.0`.
    pub fn interpolate_into(&self, pos: &[V3], out: &mut [f64]) {
        self.interpolate_field_into(&self.u, pos, out);
    }

    /// Trilinearly interpolates any nodal field of this solution (such as `u` or a `mode_shapes` entry)
    /// onto `pos`. Points outside this solution's cells stay `0.0`.
    pub fn interpolate_field_into(&self, field: &[f64], pos: &[V3], out: &mut [f64]) {
        let ndof = self.physics.ndof();
        if out.len() != pos.len() * ndof || self.cells.is_empty() || field.len() != self.u.len() || field.is_empty() {
            out.fill(0.0);
            return;
        }
        let g = Grid::new(self.origin, self.h);
        let eval_node = |p: V3, dst: &mut [f64]| {
            if let Some((ci, xi)) = cell_of(&g, self.dims, &self.cells, &self.cell_at, p) {
                let c = &self.cells[ci];
                let mut val = [0.0f64; 3];
                for k in 0..8 {
                    let w = crate::element::shape_n(k, xi);
                    let base = c.nodes[k] as usize * ndof;
                    for d in 0..ndof {
                        val[d] += w * field[base + d];
                    }
                }
                if val[..ndof].iter().all(|v| v.is_finite()) {
                    dst.copy_from_slice(&val[..ndof]);
                    return;
                }
            }
            dst.fill(0.0);
        };
        if out.len() >= crate::numerics::PAR_DOFS {
            out.par_chunks_mut(ndof).zip(pos.par_iter()).for_each(|(dst, &p)| eval_node(p, dst));
        } else {
            out.chunks_exact_mut(ndof).zip(pos.iter()).for_each(|(dst, &p)| eval_node(p, dst));
        }
    }
}

/// 1/factor is the largest eigenvalue of a matrix linear in the loads, so convex and
/// homogeneous in them: at a weighted sum it is at most the sum of |w| / each term's low.
pub fn buckle_of_sum(terms: &[(f64, &Solution)]) -> Result<f64, String> {
    let mut over = 0.0;
    for &(w, t) in terms.iter().filter(|(w, _)| w.abs() > 16.0 * f64::EPSILON) {
        let b = if w > 0.0 { t.report.buckle.as_ref() } else { t.report.buckle_reversed.as_ref() };
        let Some(b) = b else { return Err("a run it is summed from has no buckling analysis of its loads that way (a part cut at a mirror has none of them reversed)".into()) };
        let Some((low, _)) = b.answer() else { return Err(b.failure.clone().unwrap_or_else(|| "no factor resolved".into())) };
        over += w.abs() / low;
    }
    Ok(1.0 / over)
}

pub fn von_mises(s: &[f64; 6]) -> f64 {
    if s.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    if s.iter().any(|v| v.is_infinite()) {
        return f64::INFINITY;
    }
    // Scale normal components by 0.5 only when differences could overflow f64::MAX.
    let half_normal = s[0].abs().max(s[1].abs()).max(s[2].abs()) > 0.25 * f64::MAX;
    let (d0, d1, d2) = if half_normal { (0.5 * s[0] - 0.5 * s[1], 0.5 * s[1] - 0.5 * s[2], 0.5 * s[2] - 0.5 * s[0]) } else { (s[0] - s[1], s[1] - s[2], s[2] - s[0]) };
    let d_max = d0.abs().max(d1.abs()).max(d2.abs());
    let (d0, d1, d2, t0, t1, t2, scale) = if half_normal && d_max > 0.25 * f64::MAX {
        (d0, d1, d2, 0.5 * s[3], 0.5 * s[4], 0.5 * s[5], 2.0)
    } else if half_normal {
        (2.0 * d0, 2.0 * d1, 2.0 * d2, s[3], s[4], s[5], 1.0)
    } else {
        (d0, d1, d2, s[3], s[4], s[5], 1.0)
    };
    let m = d0.abs().max(d1.abs()).max(d2.abs()).max(t0.abs()).max(t1.abs()).max(t2.abs());
    if m == 0.0 {
        return 0.0;
    }
    let (a0, a1, a2) = (d0 / m, d1 / m, d2 / m);
    let (b0, b1, b2) = (t0 / m, t1 / m, t2 / m);
    let unit = (0.5 * (a0 * a0 + a1 * a1 + a2 * a2) + 3.0 * (b0 * b0 + b1 * b1 + b2 * b2)).sqrt();
    scale * (m * unit)
}

fn norm3_scaled(v: [f64; 3]) -> f64 {
    if v.iter().any(|x| x.is_nan()) {
        return f64::NAN;
    }
    let m = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if m == 0.0 || !m.is_finite() {
        return m;
    }
    let (a, b, c) = (v[0] / m, v[1] / m, v[2] / m);
    m * (a * a + b * b + c * c).sqrt()
}

fn f64_exp(m: f64) -> i32 {
    let bits = m.to_bits();
    let biased = (bits >> 52) as i32;
    if biased > 0 { biased - 1023 } else { -1022 - (bits.leading_zeros() as i32 - 11) }
}

/// Outward-rounded `[lo, hi]` bounds on the exact von Mises stress of `s`,
/// guaranteed `0.0 <= lo <= exact_vm <= hi` across subnormals and near `f64::MAX`.
pub fn von_mises_bounds(s: &[f64; 6]) -> (f64, f64) {
    use ink_core::graph::UnOp;
    use ink_core::interval::{I, add_o, mag, mul_o, sub_o, un};
    if s.iter().any(|v| !v.is_finite()) {
        return (0.0, f64::INFINITY);
    }
    let raw = [sub_o(I::point(s[0]), I::point(s[1])), sub_o(I::point(s[1]), I::point(s[2])), sub_o(I::point(s[2]), I::point(s[0]))];
    let (d0, d1, d2, t0, t1, t2, extra_shift) = if raw.iter().all(|d| d.is_finite()) {
        (raw[0], raw[1], raw[2], I::point(s[3]), I::point(s[4]), I::point(s[5]), 0i32)
    } else {
        let h = s.map(|x| mul_o(I::point(0.5), I::point(x)));
        (sub_o(h[0], h[1]), sub_o(h[1], h[2]), sub_o(h[2], h[0]), h[3], h[4], h[5], 1i32)
    };
    let m = [d0, d1, d2, t0, t1, t2].into_iter().map(mag).fold(0.0_f64, f64::max);
    if m == 0.0 {
        return (0.0, 0.0);
    }
    if !m.is_finite() {
        return (0.0, f64::INFINITY);
    }
    let e = -f64_exp(m);
    let (e1, e2) = (e / 2, e - e / 2);
    let (p1, p2) = (I::point(2.0_f64.powi(e1)), I::point(2.0_f64.powi(e2)));
    let sq = |x: I| un(UnOp::Square, mul_o(mul_o(x, p1), p2));
    let n2 = add_o(add_o(sq(d0), sq(d1)), sq(d2));
    let s2 = add_o(add_o(sq(t0), sq(t1)), sq(t2));
    let sum = add_o(mul_o(I::point(0.5), n2), mul_o(I::point(3.0), s2));
    let unit = un(UnOp::Sqrt, sum);
    let back = extra_shift - e;
    let (b1, b2) = (back / 2, back - back / 2);
    let res = mul_o(mul_o(unit, I::point(2.0_f64.powi(b1))), I::point(2.0_f64.powi(b2)));
    (res.lo.max(0.0), res.hi)
}

fn norm3_bounds(v: [f64; 3]) -> (f64, f64) {
    use ink_core::graph::UnOp;
    use ink_core::interval::{I, add_o, mul_o, un};
    if v.iter().any(|x| !x.is_finite()) {
        return (0.0, f64::INFINITY);
    }
    let m = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if m == 0.0 {
        return (0.0, 0.0);
    }
    let e = -f64_exp(m);
    let (e1, e2) = (e / 2, e - e / 2);
    let (p1, p2) = (I::point(2.0_f64.powi(e1)), I::point(2.0_f64.powi(e2)));
    let sq = |x: f64| un(UnOp::Square, mul_o(mul_o(I::point(x), p1), p2));
    let sum = add_o(add_o(sq(v[0]), sq(v[1])), sq(v[2]));
    let unit = un(UnOp::Sqrt, sum);
    let (b1, b2) = (-e / 2, -e - (-e / 2));
    let res = mul_o(mul_o(unit, I::point(2.0_f64.powi(b1))), I::point(2.0_f64.powi(b2)));
    (res.lo.max(0.0), res.hi)
}

fn cell_scalar_bounds(p: Physics, v: &[f64; 6]) -> (f64, f64) {
    match p {
        Physics::Elastic { .. } => von_mises_bounds(v),
        Physics::Heat => norm3_bounds([v[0], v[1], v[2]]),
    }
}

fn cell_scalar(p: Physics, v: &[f64; 6]) -> f64 {
    match p {
        Physics::Elastic { .. } => von_mises(v),
        Physics::Heat => norm3_scaled([v[0], v[1], v[2]]),
    }
}

pub struct GridFields {
    pub origin: V3,
    pub h: f64,
    pub dims: [usize; 3],
    pub cell_scalar: Vec<f32>,
    pub cell_frac: Vec<f32>,
    pub node_values: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct Extreme {
    pub value: f64,
    pub at: V3,
}

pub type Mixed<'a> = &'a dyn Fn(&[(V3, V3)]) -> Vec<Option<MixedCell>>;

/// The part's own E, nu and yield: the range of each over a box, and their values at points, the yield infinite outside it.
#[derive(Clone, Copy)]
pub struct Own<'a> {
    pub over: &'a (dyn Fn(V3, V3) -> [(f64, f64); 3] + Sync),
    pub at: &'a (dyn Fn(&[V3]) -> Vec<[f64; 3]> + Sync),
}

#[derive(Clone, Copy)]
enum Readout<'a> {
    Scalar,
    Ratio(&'a dyn Fn(&[V3]) -> Vec<f64>, Mixed<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixedCell {
    pub least: f64,
    pub stiffest: f64,
}

/// Just under 1.5 so a radius of exactly 1.5 cells passes, as the references did.
pub const RESOLVED_RADIUS_CELLS: f64 = 1.45;

pub(crate) const NO_FIX: u16 = u16::MAX;

#[derive(Clone, Copy, Debug)]
pub struct NearestSupport {
    pub fix: usize,
    pub distance: f64,
    pub beside: bool,
}

/// Tag in `Solution::rhs_source()` meaning `>= 2` distinct physical RHS sources touched the DOF.
pub const RHS_SOURCE_MULTI: u16 = u16::MAX;

/// Combines two per-DOF physical source tags (`0` = untouched, `1..u16::MAX` = single canonical
/// source ID, `RHS_SOURCE_MULTI` = `>= 2` distinct sources).
#[inline]
pub fn merge_rhs_source(a: u16, b: u16) -> u16 {
    if a == 0 {
        b
    } else if b == 0 || a == b {
        a
    } else {
        RHS_SOURCE_MULTI
    }
}

impl Solution {
    pub fn rhs(&self) -> &[f64] {
        &self.rhs
    }

    pub fn rhs_source(&self) -> &[u16] {
        &self.rhs_source
    }

    /// The RHS PCG actually solves with moved supports lifted, `f - K * lift`, on every row
    /// (held rows included); empty when no support moves.
    pub fn rhs_lifted(&self) -> &[f64] {
        &self.rhs_lifted
    }

    /// Per-DOF source tags of `rhs_lifted()`, with the supports' tag `1` wherever their lifted term
    /// stands above its own rounding; `0` on a nonzero row means rounding alone.
    pub fn rhs_lifted_source(&self) -> &[u16] {
        &self.rhs_lifted_source
    }

    /// Per-row scale of the moved supports' lifted term, `|f_held| + |K| |lift|`: its rounding
    /// rides on that row even where the term cancels to rounding and so tags no source there;
    /// empty when no support moves.
    pub fn rhs_lifted_held_abs(&self) -> &[f64] {
        &self.rhs_lifted_held_abs
    }

    pub(crate) fn grid(&self) -> Grid {
        Grid::new(self.origin, self.h)
    }

    pub fn node_pos(&self, n: usize) -> V3 {
        let step = self.h / (1i64 << self.depth) as f64;
        std::array::from_fn(|a| self.origin[a] + step * self.node_idx[n][a] as f64)
    }

    pub fn set_sum(&mut self, terms: &[(f64, &Solution)]) -> bool {
        if terms.iter().any(|(_, t)| {
            t.h != self.h || t.u.len() != self.u.len() || t.cell_field.len() != self.cell_field.len() || t.node_idx.len() != self.node_idx.len() || t.depth != self.depth
        }) {
            return false;
        }
        self.u.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, u)| *u = terms.iter().map(|(w, t)| w * t.u[i]).sum());
        self.cell_field.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, f)| *f = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.cell_field[i][k]).sum()));
        for (i, e) in self.report.applied.iter_mut().enumerate() {
            e.1 = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.report.applied.get(i).map_or(0.0, |a| a.1[k])).sum());
        }
        for (i, e) in self.report.reactions.iter_mut().enumerate() {
            e.1 = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.report.reactions.get(i).map_or(0.0, |a| a.1[k])).sum());
        }
        for (i, m) in self.report.applied_moments.iter_mut().enumerate() {
            *m = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.report.applied_moments.get(i).map_or(0.0, |a| a[k])).sum());
        }
        for (i, m) in self.report.reaction_moments.iter_mut().enumerate() {
            *m = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.report.reaction_moments.get(i).map_or(0.0, |a| a[k])).sum());
        }
        if !self.rhs.is_empty() && terms.iter().all(|(_, t)| t.rhs.len() == self.rhs.len()) {
            let have_src = self.rhs_source.len() == self.rhs.len() && terms.iter().all(|(_, t)| t.rhs_source.len() == self.rhs.len());
            if have_src {
                for i in 0..self.rhs.len() {
                    let mut tag = 0u16;
                    for &(w, t) in terms {
                        if w != 0.0 {
                            let s = t.rhs_source[i];
                            if s != 0 {
                                tag = merge_rhs_source(tag, s);
                            } else if t.rhs[i] != 0.0 {
                                tag = RHS_SOURCE_MULTI;
                            }
                        }
                    }
                    self.rhs_source[i] = tag;
                }
            } else {
                self.rhs_source.clear();
            }
            self.rhs.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, f)| *f = terms.iter().map(|(w, t)| w * t.rhs[i]).sum());
        } else {
            self.rhs.clear();
            self.rhs_source.clear();
        }
        // Conditioning reads the lifted RHS of each solve, never of a sum.
        self.rhs_lifted.clear();
        self.rhs_lifted_source.clear();
        self.rhs_lifted_held_abs.clear();
        if terms.iter().all(|(_, t)| t.held.len() == self.held.len() && t.held.iter().zip(&self.held).all(|(a, b)| a.0 == b.0)) {
            for (i, e) in self.held.iter_mut().enumerate() {
                e.1 = std::array::from_fn(|k| terms.iter().map(|(w, t)| w * t.held[i].1[k]).sum());
            }
        } else {
            self.held.clear();
        }
        self.fields_changed();
        true
    }

    pub fn valid(&self) -> Result<(), String> {
        match &self.report.failure {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    pub fn nodal(&self, n: usize) -> [f64; 3] {
        let nd = self.physics.ndof();
        match self.held.binary_search_by_key(&(n as u32), |h| h.0) {
            Ok(k) => self.held[k].1,
            Err(_) => std::array::from_fn(|d| if d < nd { self.u[n * nd + d] } else { 0.0 }),
        }
    }

    fn cell_values(&self, ci: usize) -> Vec<f64> {
        let (nd, c) = (self.physics.ndof(), &self.cells[ci]);
        let held = !self.held.is_empty() && c.nodes.iter().all(|n| self.held.binary_search_by_key(n, |h| h.0).is_ok());
        (0..8 * nd).map(|j| if held { self.nodal(c.nodes[j / nd] as usize)[j % nd] } else { self.u[c.nodes[j / nd] as usize * nd + j % nd] }).collect()
    }

    /// Void and held material keep ALPHA of the stiffness, stiffening the solve by up to ALPHA of
    /// the cells' share; the error scales with the field's span, not an offset it carries whole.
    pub fn precision_at(&self, x: f64) -> f64 {
        let g = self.grid();
        let cells: f64 = self.cells.iter().map(|c| place(&g, c).1.powi(3)).sum();
        (ALPHA * cells / self.report.volume.max(1e-300) + self.report.residual.max(0.0)) * self.span(x) / x.abs().max(1e-300)
    }

    pub fn span(&self, x: f64) -> f64 {
        let nd = self.physics.ndof();
        let any = self.node_reliable.iter().any(|&b| b);
        let (lo, hi) = (0..self.node_idx.len()).filter(|&n| !any || self.node_reliable[n]).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), n| {
            let u = self.nodal(n);
            let v = if nd == 3 { v3::norm(u) } else { u[0] };
            (a.min(v), b.max(v))
        });
        if hi >= lo { hi - lo } else { x.abs() }
    }

    pub fn max_nodal(&self) -> Result<Extreme, String> {
        self.extreme_nodal(1.0)
    }

    /// The least value, read where `max_nodal` reads the largest (the reliable nodes and the surface): a heated
    /// part's coldest point. A node outside the material carries its cell's extrapolation, and is no answer.
    pub fn min_nodal(&self) -> Result<Extreme, String> {
        self.extreme_nodal(-1.0).map(|e| Extreme { value: -e.value, ..e })
    }

    /// The largest of `sign` times the nodal value (a displacement's size, a temperature).
    fn extreme_nodal(&self, sign: f64) -> Result<Extreme, String> {
        self.valid()?;
        if self.node_idx.is_empty() {
            return Err("the solution has no nodes".into());
        }
        let nd = self.physics.ndof();
        let any = self.node_reliable.iter().any(|&b| b);
        let size = |v: &[f64]| sign * if nd == 3 { v.iter().map(|x| x * x).sum::<f64>().sqrt() } else { v[0] };
        let (n, v) = (0..self.node_idx.len())
            .filter(|&n| !any || self.node_reliable[n])
            .map(|n| {
                let u = self.nodal(n);
                (n, size(&u[..nd]))
            })
            .fold((0, f64::NEG_INFINITY), |b, x| if x.1 > b.1 { x } else { b });
        // Each point read in parallel, the first largest kept as a serial fold keeps it.
        let reads: Vec<(f64, V3)> = self
            .surface_own
            .par_iter()
            .enumerate()
            .map(|(k, &(ci, xi))| {
                let ci = ci as usize;
                let xi = xi.map(|v| v.clamp(-2.0, 2.0));
                let mut v = self.interpolate(ci, xi);
                if let Some(Some((mask, held))) = self.surface_held.get(k) {
                    (0..nd).filter(|&d| mask >> d & 1 == 1).for_each(|d| v[d] = held[d]);
                }
                (size(&v), at_xi(self.cell_center(ci), self.cell_size(ci), xi))
            })
            .collect();
        let at_surface = reads.into_iter().filter(|x| x.0.is_finite()).fold((f64::NEG_INFINITY, [0.0; 3]), |b, x| if x.0 > b.0 { x } else { b });
        if at_surface.0 > v {
            return Ok(Extreme { value: at_surface.0, at: at_surface.1 });
        }
        Ok(Extreme { value: v, at: self.node_pos(n) })
    }

    fn reliable(&self, mask: &Mask, i: usize) -> bool {
        self.cells[i].frac >= 0.5 && self.away(mask, i)
    }

    fn away(&self, mask: &Mask, i: usize) -> bool {
        self.near_support[i] == NO_FIX && (mask.count(i) == 0 || self.reads_of(i).iter().any(|r| r.1.is_finite() && mask.reads(i, r.2)))
    }

    fn reads_of(&self, i: usize) -> &[(u32, f64, V3)] {
        let reads = self.reads();
        &reads[reads.partition_point(|r| (r.0 as usize) < i)..reads.partition_point(|r| (r.0 as usize) <= i)]
    }

    pub(crate) fn material_reads(&self, i: usize) -> Vec<MaterialRead> {
        let c = &self.cells[i];
        let reads = self.reads_of(i);
        let Some(lam) = c.lam.as_deref() else {
            return reads.iter().map(|r| MaterialRead { at: r.2, value: r.1, coef: c.coef, yield_: None }).collect();
        };
        let (ctr, size) = place(&self.grid(), c);
        let xis: Vec<V3> = reads.iter().map(|r| std::array::from_fn(|a| (r.2[a] - ctr[a]) * 2.0 / size)).collect();
        let Some(fs) = self.laminate_fields(i, &xis, false) else {
            return vec![MaterialRead { at: ctr, value: f64::NAN, coef: c.coef, yield_: None }];
        };
        let read = |at: V3, f: Option<[f64; 6]>, (coef, _): (f64, f64), k: usize| {
            f.map(|f| MaterialRead { at, value: cell_scalar(self.physics, &f), coef, yield_: lam.yields.map(|y| y[k]) })
        };
        reads.iter().zip(fs).flat_map(|(r, [a, b])| [read(r.2, a, lam.a, 0), read(r.2, b, lam.b, 1)]).flatten().collect()
    }

    pub(crate) fn material_reads_bounded(&self, i: usize) -> Vec<MaterialReadBounds> {
        let c = &self.cells[i];
        let (ctr, size) = place(&self.grid(), c);
        let start = self.surface_points.partition_point(|p| (p.0 as usize) < i);
        let end = self.surface_points.partition_point(|p| (p.0 as usize) <= i);
        let surf = &self.surface_points[start..end];
        if let Some(lam) = c.lam.as_deref() {
            let mut xis = Vec::with_capacity(1 + surf.len());
            let mut ats = Vec::with_capacity(1 + surf.len());
            xis.push([0.0; 3]);
            ats.push(ctr);
            for &(_, xi) in surf {
                let xi = xi.map(|v| v.clamp(-2.0, 2.0));
                xis.push(xi);
                ats.push(at_xi(ctr, size, xi));
            }
            let Some(fs) = self.laminate_fields(i, &xis, false) else {
                return vec![MaterialReadBounds { at: ctr, layer: None, lo: 0.0, hi: f64::INFINITY, coef: c.coef, yield_: None }];
            };
            let read = |at: V3, f: Option<[f64; 6]>, (coef, _): (f64, f64), k: usize| {
                f.map(|f| {
                    let (lo, hi) = cell_scalar_bounds(self.physics, &f);
                    MaterialReadBounds { at, layer: Some(k as u8), lo, hi, coef, yield_: lam.yields.map(|y| y[k]) }
                })
            };
            return ats.into_iter().zip(fs).flat_map(|(at, [a, b])| [read(at, a, lam.a, 0), read(at, b, lam.b, 1)]).flatten().collect();
        }
        let mut out = Vec::with_capacity(1 + surf.len());
        let (lo, hi) = cell_scalar_bounds(self.physics, &self.cell_field[i]);
        out.push(MaterialReadBounds { at: ctr, layer: None, lo, hi, coef: c.coef, yield_: None });
        if !surf.is_empty() {
            let xis: Vec<V3> = surf.iter().map(|&(_, xi)| xi.map(|v| v.clamp(-2.0, 2.0))).collect();
            match self.fields_in_cell(i, &xis) {
                Some(fs) => {
                    for (xi, f) in xis.into_iter().zip(fs) {
                        let (lo, hi) = cell_scalar_bounds(self.physics, &f);
                        out.push(MaterialReadBounds { at: at_xi(ctr, size, xi), layer: None, lo, hi, coef: c.coef, yield_: None });
                    }
                }
                None => {
                    for xi in xis {
                        out.push(MaterialReadBounds { at: at_xi(ctr, size, xi), layer: None, lo: 0.0, hi: f64::INFINITY, coef: c.coef, yield_: None });
                    }
                }
            }
        }
        out
    }

    fn peak_beyond(&self, mask: &Mask, i: usize) -> (f64, V3) {
        if mask.count(i) == 0 {
            return self.peaks()[i];
        }
        self.reads_of(i).iter().filter(|r| mask.reads(i, r.2)).fold((f64::NEG_INFINITY, [0.0; 3]), |b, r| if r.1 > b.0 { (r.1, r.2) } else { b })
    }

    pub fn attach(&mut self, corners: Arc<Corners>) {
        self.corners = Some(corners);
        self.forget_reads();
    }

    pub fn crease_margin(&self) -> Option<f64> {
        self.corners.as_ref().map(|c| c.margin)
    }

    fn forget_reads(&mut self) {
        (self.peaks, self.reads, self.loads, self.climbed, self.spr_adj) = Default::default();
        self.left = Left::default();
    }

    fn fields_changed(&mut self) {
        self.forget_reads();
        self.fields_set = true;
    }

    pub(crate) fn loads(&self) -> Option<(&Corners, &Geometry, &Loads)> {
        let c = self.corners.as_deref()?;
        let geo = c.geometry(self);
        Some((c, geo, ink_kernel::once::get_or_compute(&self.loads, || Loads::new(self, c, geo))))
    }

    fn take_in(&self) -> bool {
        let Some((c, geo, loads)) = self.loads() else { return false };
        self.left.0.lock().expect("left out").take_in(geo, loads, c.margin)
    }

    fn left_mask(&self) -> Arc<Mask> {
        if self.corners.is_none() {
            return Arc::default();
        }
        self.take_in();
        self.left.0.lock().expect("left out").mask.clone()
    }

    fn settle_at(&self, a: usize, before: usize) -> bool {
        let Some((c, geo, loads)) = self.loads() else { return false };
        let moved = || self.left.0.lock().expect("left out").mask.count(a) != before;
        self.take_in();
        if moved() {
            return true;
        }
        let (ctr, size) = place(&self.grid(), &self.cells[a]);
        let gap = |p: V3| (0..3).map(|k| ((p[k] - ctr[k]).abs() - size).max(0.0).powi(2)).sum::<f64>().sqrt();
        let mut todo: Vec<(f64, usize)> = {
            let found = geo.found.lock().expect("corners");
            geo.near_read
                .near(ctr)
                .filter(|&k| loads.relevant[k] && found[k].is_none())
                .map(|k| (gap(geo.surface.cands[k].1), k))
                .filter(|&(d, k)| d <= c.margin + 5.0 * geo.surface.cands[k].2)
                .collect()
        };
        todo.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        let max_batch = (8 * rayon::current_num_threads()).max(BATCH);
        let mut batch = rayon::current_num_threads().max(16).min(max_batch);
        let mut pos = 0;
        while pos < todo.len() {
            let end = (pos + batch).min(todo.len());
            c.survey(self, &todo[pos..end].iter().map(|x| x.1).collect::<Vec<_>>());
            self.take_in();
            if moved() {
                return true;
            }
            pos = end;
            batch = (batch * 2).min(max_batch);
        }
        self.take_in();
        moved()
    }

    fn beyond(&self, read: impl Fn(&Mask) -> Result<Vec<(Extreme, usize)>, String>) -> Result<Option<Extreme>, String> {
        let out = self.settled_beyond(read);
        if let Some(c) = &self.corners {
            c.keep();
        }
        out
    }

    fn settled_beyond(&self, read: impl Fn(&Mask) -> Result<Vec<(Extreme, usize)>, String>) -> Result<Option<Extreme>, String> {
        'read: loop {
            let mask = self.left_mask();
            let top = read(&mask)?;
            if top.is_empty() {
                return Ok(None);
            }
            // Release our `Arc<Mask>` handle before `settle_at` mutates `self.left`'s mask via
            // `Arc::make_mut`, avoiding deep-cloning the mask map on every discovered corner.
            let counts: Vec<usize> = top.iter().map(|&(_, a)| mask.count(a)).collect();
            drop(mask);
            for ((e, a), before) in top.into_iter().zip(counts) {
                if !self.settle_at(a, before) {
                    return Ok(Some(e));
                }
                if self.away(&self.left_mask(), a) {
                    continue 'read;
                }
            }
        }
    }

    pub fn loaded_corner(&self) -> Option<V3> {
        let (c, geo, loads) = self.loads()?;
        *ink_kernel::once::get_or_compute(&self.left.1, || {
            self.corner_of(c, geo, loads).or_else(|| {
                let whole = c.whole.as_deref()?;
                let geo = whole.geometry(self);
                self.mirror_corner(c, whole, loads).or_else(|| self.corner_of(whole, geo, &Loads::new(self, whole, geo)))
            })
        })
    }

    fn corner_of(&self, c: &Corners, geo: &Geometry, loads: &Loads) -> Option<V3> {
        let first = loads.order.chunks(BATCH).find_map(|chunk| {
            let batch: Vec<usize> = chunk.iter().map(|&k| k as usize).collect();
            c.survey(self, &batch);
            let found = geo.found.lock().expect("corners");
            batch.iter().find_map(|&k| found[k].as_ref().and_then(|f| f.as_ref()).filter(|f| f.loaded(loads)).map(|f| f.crease.at))
        });
        c.keep();
        first
    }

    /// Band-wide sharp inside corner check over `u(dp) = u_0 + sum_k dp_k * u_k` with `|dp_k| <= |w_k|`.
    /// Returns `Ok(None)` only when triangle-inequality bounds prove no sharp inside corner can exceed
    /// `LOAD_FLOOR` of the global peak strain (or yield utilization) anywhere in the band box, and
    /// `Err` if any basis solution cannot be paired location-by-location with nominal.
    pub fn loaded_corner_over(&self, rates: &[(f64, &Solution)]) -> Result<Option<V3>, String> {
        let Some(c) = self.corners.as_deref() else {
            return Ok(None);
        };
        let geo = c.geometry(self);
        let Some(loads) = Loads::over(self, rates, c, geo) else {
            return Err("cannot pair stress reads across mismatched basis solutions".into());
        };
        if let Some(at) = self.corner_of(c, geo, &loads) {
            return Ok(Some(at));
        }
        let Some(whole) = c.whole.as_deref() else { return Ok(None) };
        if let Some(at) = self.mirror_corner(c, whole, &loads) {
            return Ok(Some(at));
        }
        let geo = whole.geometry(self);
        let Some(loads) = Loads::over(self, rates, whole, geo) else {
            return Err("cannot pair stress reads across mismatched basis solutions".into());
        };
        Ok(self.corner_of(whole, geo, &loads))
    }

    #[doc(hidden)]
    pub fn survey_every_corner(&self) {
        if let Some((c, _, loads)) = self.loads() {
            c.survey(self, &loads.order.iter().map(|&k| k as usize).collect::<Vec<_>>());
            c.keep();
            self.take_in();
        }
    }

    pub fn max_near_corners(&self) -> Option<(Extreme, f64)> {
        self.loaded_corner()?;
        let mask = &*self.left_mask();
        (0..self.cells.len())
            .filter(|&i| self.cells[i].frac >= 0.5 && self.near_support[i] == NO_FIX && mask.count(i) > 0)
            .flat_map(|i| self.reads_of(i).iter().filter(move |r| !mask.reads(i, r.2)))
            .map(|r| (r.1, r.2))
            .filter(|a| !a.0.is_nan())
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(value, at)| (Extreme { value, at }, self.crease_margin().unwrap_or(0.0)))
    }
}

const TOP: usize = 4096;

fn top(mut v: Vec<(f64, V3, usize)>) -> Vec<(Extreme, usize)> {
    v.retain(|x| !x.0.is_nan());
    let order = |a: &(f64, V3, usize), b: &(f64, V3, usize)| b.0.total_cmp(&a.0).then(a.2.cmp(&b.2));
    if v.len() > TOP {
        v.select_nth_unstable_by(TOP - 1, order);
        v.truncate(TOP);
    }
    v.sort_by(order);
    v.into_iter().map(|(value, at, ci)| (Extreme { value, at }, ci)).collect()
}

impl Readout<'_> {
    fn values(self, mut reads: impl Iterator<Item = (u32, f64, V3)>) -> impl Iterator<Item = (u32, f64, V3)> {
        let scaled = if let Self::Ratio(scale, _) = self {
            let (values, points): (Vec<_>, Vec<_>) = reads.by_ref().map(|(ci, v, at)| ((ci, v), at)).unzip();
            Some(values.into_iter().zip(scale(&points)).zip(points).map(|(((ci, v), s), at)| (ci, v / s, at)))
        } else {
            None
        };
        scaled.into_iter().flatten().chain(reads).filter(|r| !r.1.is_nan())
    }
}

fn peaks_by_cell(reads: impl Iterator<Item = (u32, f64, V3)>) -> Vec<(f64, V3, usize)> {
    let mut peaks = Vec::<(f64, V3, usize)>::new();
    for (ci, v, at) in reads {
        let ci = ci as usize;
        match peaks.last_mut() {
            Some(p) if p.2 == ci => {
                if v > p.0 {
                    *p = (v, at, ci);
                }
            }
            _ => peaks.push((v, at, ci)),
        }
    }
    peaks
}
