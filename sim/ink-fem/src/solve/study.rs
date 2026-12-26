//! What a solve fixes before its cells: the grid, a cell's samples, and the material fields' reads over a box.

use crate::cells::{K, MAX_DEPTH, PROPERTY_ROUNDING, PROPERTY_SHRINK, PROPERTY_UNSEEN};
use crate::element::sample_xi;
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::occupancy::Classified;
use crate::octree::{Cell, Grid, Local, root_for};
use crate::report::{NamedMessage, Subject};
use crate::tape::Tape;
use crate::{Boundary, Held, Physics, Setup};
use ink_core::tape::Names;
use ink_core::{V3, grid, interval};
use std::sync::atomic::AtomicU64;

use super::SolveError;

mod contract;
mod fields;
mod samples;

use contract::shared_with_shape;

pub(super) struct Study<'a> {
    pub(super) s: &'a Setup,
    pub(super) ctx: &'a Ctx,
    pub(super) ndof: usize,
    pub(super) ne: usize,
    pub(super) h: f64,
    pub(super) mirrors: Vec<(usize, f64)>,
    pub(super) dims: [i64; 3],
    pub(super) lo: V3,
    pub(super) total_cells: i64,
    pub(super) budget: crate::memory::Budget,
    pub(super) grid: Grid,
    pub(super) root: Cell,
    pub(super) local: Local<'a>,
    pub(super) xis: Vec<V3>,
    pub(super) w_q: f64,
    pub(super) full_xi: Vec<V3>,
    pub(super) default_nu: f64,
    pub(super) props: Vec<&'a Tape>,
    /// Per tape in `props`: SSA pairs `(shape_idx, prop_idx)` computing the same sub-expression
    /// as `s.shape`, so `shape <= 0` bounds clamp them (`solid_fields`).
    shared: Vec<Vec<(usize, usize)>>,
    pub(super) series: bool,
    pub(super) judge: f64,
    pub(super) tiles: usize,
    /// A fix with free motions holds its region's mean motion (RBE3) unless rigid: held rigidly,
    /// a pinned column's end could not spread and read Euler's factor 0.6% low at nu 0.3.
    pub(super) distributing: Vec<bool>,
    pub(super) timed: Vec<bool>,
    held_t: AtomicU64,
    first_temperature: std::sync::OnceLock<f64>,
    pub(super) thermal_drive: std::sync::atomic::AtomicBool,
}

impl<'a> Study<'a> {
    pub(super) fn new(s: &'a Setup, ctx: &'a Ctx) -> Result<Self, SolveError> {
        let ndof = s.physics.ndof();
        let ne = 8 * ndof;
        let h = s.h;

        let mirrors: Vec<_> = s
            .fixes
            .iter()
            .filter_map(|f| match f.boundary {
                Boundary::Mirror { axis, at } => Some((axis, at)),
                _ => None,
            })
            .collect();
        let mut seen_axes = [false; 3];
        for &(axis, at) in &mirrors {
            if axis >= 3 || !at.is_finite() || std::mem::replace(&mut seen_axes[axis], true) || ndof != 3 {
                return Err(SolveError::InvalidMirror("declare at most one finite mirror coordinate per axis in an elastic study".into()));
            }
            if s.body.as_ref().is_some_and(|(_, g)| g[axis] != 0.0) {
                return Err(SolveError::InvalidMirror("gravity acts across a declared mirror. Model the whole part with the same gravity vector on both sides".into()));
            }
            let mut plane = std::array::from_fn(|a| interval::I::new(s.lo[a], s.hi[a]));
            plane[axis] = interval::I::point(at);
            for (fi, f) in s.fixes.iter().enumerate() {
                let u = match &f.value[axis] {
                    Held::Number(v) => interval::I::point(*v),
                    Held::Field(t) => eval_interval(t, ctx, plane, None),
                };
                if f.dofs[axis] && (u.lo != 0.0 || u.hi != 0.0) && f.region.may_touch(ctx, plane) {
                    return Err(SolveError::named(
                        s,
                        NamedMessage::with_subject(
                            "cannot establish zero normal displacement at the mirror under fix '",
                            Subject::Fix(fi),
                            "'. Move the support off the cut or model the whole part",
                        ),
                    ));
                }
            }
        }

        // Grid lines at multiples of h from the origin, not from the (slack) bounds: a face at a
        // round coordinate then lies on cell boundaries, and the 2h grid nests in this one.
        let first: [i64; 3] = std::array::from_fn(|a| ((s.lo[a] / h).floor() as i64).saturating_sub(1));
        let dims: [i64; 3] = std::array::from_fn(|a| ((s.hi[a] / h).ceil() as i64).saturating_add(1).saturating_sub(first[a]));
        let lo: V3 = std::array::from_fn(|a| first[a] as f64 * h);
        let total_cells = dims.into_iter().fold(1i64, i64::saturating_mul);
        if dims.iter().any(|&n| n <= 0) || total_cells > 400_000_000 {
            return Err(SolveError::Budget(format!("refinement grid budget exceeded at {h} mm: grid of {dims:?} cells is too fine; increase res")));
        }
        let budget = crate::memory::Budget::new(total_cells);
        budget.assembly(s, 0, 0)?;
        let hi_grid: V3 = [lo[0] + dims[0] as f64 * h, lo[1] + dims[1] as f64 * h, lo[2] + dims[2] as f64 * h];
        let (grid, root) = root_for(lo, hi_grid, h, 1);
        let local = Local::new(&s.shape, ctx, grid.origin, 4.0 * h).with_bounds(hi_grid);
        let xis = sample_xi(K);
        let w_q = 8.0 / xis.len() as f64;

        let default_nu = match s.physics {
            Physics::Elastic { nu } => nu,
            Physics::Heat => 0.0,
        };
        let mass_read = s.modes > 0 || s.transient.is_some();
        let props: Vec<&Tape> =
            [s.coef_const.is_none().then_some(&*s.coef), s.nu.as_deref(), s.strength.as_deref(), s.body.as_ref().map(|b| &*b.0), s.density.as_deref().filter(|_| mass_read)]
                .into_iter()
                .flatten()
                .collect();
        let shared = shared_with_shape(&s.shape, &props);
        let series = s.coef_const.is_none();
        let judge = s.split_as.unwrap_or(h);
        // Material is judged over the `split_as` grid's cells tiling a cell, so a coarser grid
        // stops splitting where the claim's grid does.
        let tiles = (h / judge).round().max(1.0) as usize;
        let distributing: Vec<bool> =
            s.fixes.iter().map(|f| !f.free.is_empty() && !f.rigid && f.film.is_none() && !matches!(f.boundary, Boundary::Mirror { .. }) && ndof == 3).collect();
        let full_xi = sample_xi(2);
        let timed: Vec<bool> = s.fixes.iter().map(|f| f.value.iter().any(|v| matches!(v, Held::Field(t) if Names::of(&[&**t], ctx).reads_t))).collect();
        if let Some(fi) = timed.iter().position(|&t| t)
            && s.transient.is_none()
        {
            return Err(SolveError::named(
                s,
                NamedMessage::with_subject("fix '", Subject::Fix(fi), "' holds a value that varies in time (t): only a transient study steps through time"),
            ));
        }
        let held_t = AtomicU64::new(s.transient.filter(|_| timed.contains(&true)).map_or(ctx.t, |tr| tr.duration).to_bits());
        Ok(Study {
            s,
            ctx,
            ndof,
            ne,
            h,
            mirrors,
            dims,
            lo,
            total_cells,
            budget,
            grid,
            root,
            local,
            xis,
            w_q,
            full_xi,
            default_nu,
            props,
            shared,
            series,
            judge,
            tiles,
            distributing,
            timed,
            held_t,
            first_temperature: Default::default(),
            thermal_drive: Default::default(),
        })
    }

    pub(super) fn in_grid(&self, i: [i64; 3]) -> bool {
        (0..3).all(|a| i[a] >= 0 && i[a] < self.dims[a])
    }

    pub(super) fn lin(&self, i: [i64; 3]) -> usize {
        grid::index(i.map(|v| v as usize), self.dims.map(|v| v as usize))
    }

    /// By grid cell, then a child's place on the finest lattice (a grid cell's children may differ in size).
    pub(super) fn order(&self, c: &Classified) -> (usize, u32, u32, u32) {
        let at = |a: usize| u32::from(c.sub[a]) << (MAX_DEPTH - c.level);
        (self.lin(c.idx), at(2), at(1), at(0))
    }

    pub(super) fn coef_at(&self, pts: &[V3]) -> Vec<f64> {
        match self.s.coef_const {
            Some(c) => vec![c; pts.len()],
            None => eval_at(&self.s.coef, self.ctx, pts),
        }
    }

    pub(super) fn nu_at(&self, pts: &[V3]) -> Vec<f64> {
        match &self.s.nu {
            None => vec![self.default_nu; pts.len()],
            Some(t) => eval_at(t, self.ctx, pts),
        }
    }

    pub(super) fn hulls(&self, ctr: V3, size: f64) -> Vec<interval::I> {
        eval_fields(&self.props, self.series, self.ctx, shrunk(ctr, size))
    }
}

fn eval_at(t: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
    let mut v = Vec::new();
    eval_points(t, ctx, pts, &mut v);
    v
}

fn shrunk(ctr: V3, size: f64) -> [interval::I; 3] {
    let half = 0.5 * size * (1.0 - PROPERTY_SHRINK);
    std::array::from_fn(|a| interval::I::new(ctr[a] - half, ctr[a] + half))
}

fn flat(r: &[interval::I]) -> bool {
    r.iter().all(|i| width(i) == 0.0)
}

fn meet(a: interval::I, b: interval::I) -> Option<interval::I> {
    let (lo, hi) = (a.lo.max(b.lo), a.hi.min(b.hi));
    (lo <= hi).then_some(interval::I { lo, hi })
}

/// Air neighbours and non-finite values are ignored, so neither a skin clamped into air nor an
/// inward dip can widen the allowed range past values taken inside the part.
fn seen_bounds(round: &[f64; 27], in_part: &[bool; 27]) -> (f64, f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for j in 0..27 {
        if in_part[j] && round[j].is_finite() {
            lo = lo.min(round[j]);
            hi = hi.max(round[j]);
        }
    }
    (round[13], lo, hi)
}

/// `r` no wider than the slopes `g` allow from the centre's value `at` (mean value theorem).
fn within(r: interval::I, at: f64, g: &interval::G, h: f64) -> interval::I {
    let reach = h * g.d.iter().map(|d| interval::mag(*d)).sum::<f64>().min(3f64.sqrt() * g.l);
    let (lo, hi) = (r.lo.max(at - reach), r.hi.min(at + reach));
    if lo <= hi { interval::I { lo, hi } } else { r }
}

/// Bounds round outward at each tape step (200 x 1e-3 is not a point): a range within rounding is none.
pub(super) fn width(i: &interval::I) -> f64 {
    match i.hi - i.lo {
        w if !w.is_finite() => f64::INFINITY,
        w if w <= PROPERTY_ROUNDING * i.lo.abs().max(i.hi.abs()) => 0.0,
        w => w,
    }
}

pub(super) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= PROPERTY_ROUNDING * a.abs().max(b.abs())
}

pub(super) fn alike(a: f64, b: f64) -> bool {
    (a - b).abs() <= PROPERTY_UNSEEN * a.abs().max(b.abs())
}

const SOLID_FIELDS_DEPTH: u8 = 2;

fn inv_range(k: interval::I) -> interval::I {
    if k.lo > 0.0 && k.hi.is_finite() { interval::I::new(1.0 / k.hi, 1.0 / k.lo) } else { interval::I::new(f64::NEG_INFINITY, f64::INFINITY) }
}

/// In series (E, k) a cell's one value stands for a stack whose 1/k sums, so 1/k is a property
/// too: a dip toward k = 0 is smooth while 1/k is near singular there.
fn eval_fields(props: &[&Tape], series: bool, ctx: &Ctx, b: [interval::I; 3]) -> Vec<interval::I> {
    let mut r: Vec<interval::I> = props.iter().map(|t| eval_interval(t, ctx, b, None)).collect();
    if series {
        r.push(inv_range(r[0]));
    }
    r
}

pub(super) fn tiling(ctr: V3, size: f64, n: usize) -> impl Iterator<Item = V3> {
    let w = size / n as f64;
    (0..n * n * n).map(move |i| -> V3 { std::array::from_fn(|a| ctr[a] - 0.5 * size + w * ((i / n.pow(a as u32) % n) as f64 + 0.5)) })
}

#[cfg(test)]
mod tests;
