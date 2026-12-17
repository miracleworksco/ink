use super::ModelView;
use crate::{InkError, Item, Reach};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::Var;
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_kernel::query::{Bounds, max_extent};
use ink_kernel::rigid::{Rigid, TurnBounds};
use ink_kernel::stop::{Limit, Stopped};
use std::sync::Arc;

pub const COMPONENT_CELLS: f64 = 20000.0;
pub const COMPONENT_TRIANGLES: f64 = 25e6;

#[derive(Clone, Debug)]
pub struct Components {
    pub analysis: ink_kernel::mesh::Analysis,
    pub unresolved: ink_kernel::mesh::Unresolved,
    pub voids: ink_kernel::voids::Voids,
    pub res: f64,
}

pub const RIGID: f64 = 1e-9;

pub const UNSAMPLED: &str =
    "no surface sample fell on it at this spacing. Its walls or pieces are thinner than about the spacing, so nothing was measured. A finer res samples them";

pub const STOPPED: &str = "the call's time limit passed before it was measured";

fn slack_of(at: &Rigid) -> f64 {
    let r = at.r;
    let s = (0..3).map(|i| (0..3).map(|j| ((0..3).map(|k| r[k][i] * r[k][j]).sum::<f64>() - if i == j { 1.0 } else { 0.0 }).abs()).sum::<f64>()).fold(0.0, f64::max);
    if s < 1.0 { s / (1.0 - s) } else { f64::INFINITY }
}

fn moved(at: &Rigid, lo: V3, hi: V3) -> f64 {
    let most = lo.into_iter().chain(hi).map(f64::abs).fold(0.0, f64::max);
    let r = at.r.iter().map(|row| row.iter().map(|x| x.abs()).sum::<f64>()).fold(0.0, f64::max);
    2.0 * r * slack_of(at) * most
}

#[derive(Clone, Copy, Debug)]
pub struct Local {
    pub shape: u32,
    pub at: Rigid,
    pub det: ink_core::interval::I,
    slack: f64,
    err: f64,
}

impl Local {
    pub fn world_box(&self, lo: V3, hi: V3) -> (V3, V3) {
        use ink_core::interval::{I, add_o, add_up, mul_up, sub_o};
        let widen = |(lo, hi): (V3, V3), w: f64| match w == 0.0 {
            true => (lo, hi),
            false => (lo.map(|x| sub_o(I::point(x), I::point(w)).lo), hi.map(|x| add_o(I::point(x), I::point(w)).hi)),
        };
        let most = |lo: V3, hi: V3| lo.into_iter().chain(hi).map(f64::abs).fold(0.0, f64::max);
        let (lo, hi) = widen((lo, hi), mul_up(self.slack, most(lo, hi)));
        let y = most(lo, hi);
        widen(self.at.aabb(lo, hi), mul_up(self.err, add_up(1.0, mul_up(3.0, y))))
    }

    pub fn off(&self, lo: V3, hi: V3, reach: f64) -> f64 {
        let (lo, hi) = (lo.map(|x| x - reach), hi.map(|x| x + reach));
        moved(&self.at, lo, hi) + slack_of(&self.at) * reach
    }

    pub fn integral(&self, x: f64) -> f64 {
        x / self.det.mid()
    }
}

impl ModelView {
    pub fn rigid(&mut self, it: &Item, moments: &[Ctx]) -> Option<(String, Rigid)> {
        let (body, xf) = it.instance.as_ref()?;
        self.rigid_at(body, xf, moments, true)
    }

    /// Can the placement be read at a single value in this scope? Prefetch only
    /// needs this decision, before any entries have been evaluated.
    pub fn placement_is_fixed(&self, xf: &crate::Xf) -> bool {
        let (g, ctx) = (&self.doc.g, &self.ctx);
        if ctx.t_span.is_none() && ctx.p_spans.is_empty() {
            return true;
        }
        xf.entries().into_iter().all(|n| {
            g.enclosed_constant(n).is_some()
                || !g.depends_on(n, |var| match var {
                    Var::T => ctx.t_span.is_some(),
                    Var::Param(k) => ctx.p_spans.get(k).is_some(),
                    _ => false,
                })
        })
    }

    pub fn numbers(&self, xf: &crate::Xf) -> Option<Rigid> {
        let num = |n| self.doc.g.enclosed_constant(n).map_or_else(|| self.doc.scalar(n, &self.ctx), |x| x.0);
        self.placement_is_fixed(xf).then(|| Rigid::from_entries(xf.entries().map(num)))
    }

    /// The same rotation and translation for the rigidity check and both
    /// animation writers. Compile shared expressions once per placement.
    pub fn placements_at(&self, xf: &crate::Xf, moments: &[Ctx]) -> impl Iterator<Item = Rigid> {
        let tape = Tape::from_roots(&self.doc.g, &xf.entries());
        let mut out = Vec::new();
        moments.iter().map(move |c| {
            ink_core::eval::eval_points_many(&tape, c, &[[0.; 3]], &mut out);
            Rigid::from_entries(out.as_slice().try_into().expect("twelve placement entries"))
        })
    }

    // A placement entry is often shared by many bodies and by every pair
    // involving them. Compile it once for both its value and its enclosure.
    pub(crate) fn placement_entry(&mut self, n: u32) -> (f64, I) {
        if let Some(x) = self.doc.g.enclosed_constant(n) {
            return x;
        }
        *self.per_body("placement-entry", n, &[], None, |v| {
            let tape = Tape::new(&v.doc.g, n);
            (ink_core::eval::eval_point(&tape, &v.ctx, [0.0; 3]), ink_core::eval::eval_interval(&tape, &v.ctx, [I::ENTIRE; 3], None))
        })
    }

    pub(crate) fn placement_numbers(&mut self, xf: &crate::Xf) -> Option<Rigid> {
        self.placement_is_fixed(xf).then(|| Rigid::from_entries(xf.entries().map(|n| self.placement_entry(n).0)))
    }

    pub(crate) fn placement_turn(&mut self, xf: &crate::Xf) -> Option<TurnBounds> {
        let r = xf.r.as_flattened();
        *self.per_body("placement-turn", r[0], &r[1..], None, |v| ink_kernel::rigid::turn_bounds(&v.doc.g, &xf.r, &v.ctx))
    }

    fn rigid_at(&mut self, body: &str, xf: &crate::Xf, moments: &[Ctx], proper: bool) -> Option<(String, Rigid)> {
        let at = self.placement_numbers(xf)?;
        let shape = self.doc.body(body)?.shape;
        let Some((lo, hi, _)) = self.bounds_checked(shape).ok()? else {
            return (!proper || at.det() > 0.0).then_some((body.to_string(), at));
        };
        let turn = |at: &Rigid| (!proper || at.det() > 0.0) && moved(at, lo, hi) <= RIGID * max_extent(lo, hi);
        if !turn(&at) {
            return None;
        }
        if !moments.is_empty() && crate::claims::reads_t(self, &xf.entries()) && !self.placements_at(xf, moments).all(|pose| turn(&pose)) {
            return None;
        }
        Some((body.to_string(), at))
    }

    pub fn item_bounds(&mut self, it: &Item) -> Option<(V3, V3, f64)> {
        let (local, f) = self.item_field(it);
        self.bounds(f).map(|b| Self::world_bounds(local, b))
    }

    fn world_bounds(local: Option<Local>, (lo, hi, h): Bounds) -> Bounds {
        let (lo, hi) = local.map_or((lo, hi), |l| l.world_box(lo, hi));
        (lo, hi, h)
    }

    fn item_field(&mut self, it: &Item) -> (Option<Local>, u32) {
        let local = self.local(it);
        let f = local.map_or_else(|| self.doc.placed_field(it), |l| l.shape);
        (local, f)
    }

    pub fn item_reach(&mut self, it: &Item) -> (Option<Local>, Reach) {
        let (local, f) = self.item_field(it);
        (local, self.reach(f))
    }

    pub fn item_bounds_checked(&mut self, it: &Item) -> Result<(Option<Bounds>, bool), Stopped> {
        let (local, f) = self.item_field(it);
        let reach = self.reach(f);
        let b = self.bounds_in(f, reach)?.map(|b| Self::world_bounds(local, b));
        Ok((b, reach.whole))
    }

    pub fn local(&mut self, it: &Item) -> Option<Local> {
        let (body, xf) = it.instance.as_ref()?;
        self.local_at(body, xf)
    }

    pub fn local_at(&mut self, body: &str, xf: &crate::Xf) -> Option<Local> {
        use ink_core::interval::{mag, sub_o};
        let (body, at) = self.rigid_at(body, xf, &[], false)?;
        let mut err = 0.0f64;
        for (&n, &x) in xf.r.iter().flatten().chain(&xf.t).zip(at.r.iter().flatten().chain(&at.t)) {
            if !x.is_finite() {
                return None;
            }
            if self.doc.g.as_const(n).is_none() {
                let e = self.placement_entry(n).1;
                let d = mag(sub_o(e, I::point(x)));
                if !(e.lo.is_finite() && e.hi.is_finite() && d.is_finite()) {
                    return None;
                }
                err = err.max(d);
            }
        }
        let turn = self.placement_turn(xf)?;
        let det = ink_core::interval::un(ink_core::graph::UnOp::Abs, turn.det);
        let slack = turn.slack()?;
        let shape = self.doc.body(&body)?.shape;
        (det.lo > 0.0 && self.whole(shape)).then_some(Local { shape, at, det, slack, err })
    }

    pub fn thickness(&mut self, f: u32, res: Option<f64>) -> Option<Result<(V3, f64, f64), (f64, &'static str)>> {
        let (mut lo, mut hi, _) = self.bounds(f)?;
        if self.flat(f) {
            (lo[2], hi[2]) = (0.0, 0.0);
        }
        let cells = res.map_or(128.0, |h| max_extent(lo, hi) / h);
        let tape = self.clipped(f);
        let thinnest = ink_kernel::feature::thickness_kept(&tape, &self.ctx, lo, hi, cells);
        let h = max_extent(lo, hi) / cells;
        Some(match thinnest {
            Ok(Some((at, t))) => Ok((at, t, h)),
            Ok(None) => Err((h, UNSAMPLED)),
            Err(_) => Err((h, STOPPED)),
        })
    }

    pub fn voids(&mut self, f: u32, res: Option<f64>, accuracy: f64) -> Result<Option<ink_kernel::voids::Voids>, InkError> {
        self.regions(f, res, accuracy, false)
    }

    pub fn solids(&mut self, f: u32, res: Option<f64>, accuracy: f64) -> Result<Option<ink_kernel::voids::Voids>, InkError> {
        self.regions(f, res, accuracy, true)
    }

    fn regions(&mut self, f: u32, res: Option<f64>, accuracy: f64, material: bool) -> Result<Option<ink_kernel::voids::Voids>, InkError> {
        if self.flat(f) {
            return Ok(None);
        }
        self.reach(f).require_whole("shape")?;
        let Some((lo, hi, _)) = self.bounds_checked(f).map_err(|_| InkError::bounds_stopped("shape"))? else { return Ok(None) };
        let ext = max_extent(lo, hi);
        if let Some(h) = res {
            crate::command::too_fine("res", h, ext, COMPONENT_CELLS, "the shape")?;
        }
        let tape = self.clipped(f);
        ink_kernel::cache::computed();
        let count = if material { ink_kernel::voids::solids } else { ink_kernel::voids::voids };
        Ok(Some(count(&tape, &self.ctx, lo, hi, res.unwrap_or(ext / COMPONENT_CELLS), accuracy)))
    }

    pub fn components(&mut self, f: u32, res: Option<f64>) -> Result<Option<Components>, InkError> {
        let accuracy = self.accuracy();
        let Some(voids) = self.voids(f, res, accuracy)? else { return Ok(None) };
        let Some((lo, hi, _)) = self.bounds(f) else { return Ok(None) };
        let ext = max_extent(lo, hi);
        let tape = self.clipped(f);
        let mut h = res.unwrap_or(ext / 160.0);
        use ink_kernel::mesh::Limit;
        let limit = Limit { bricks: Limit::bricks_for(COMPONENT_TRIANGLES), search: Limit::samples_for(COMPONENT_TRIANGLES) };
        let checked = |h: f64| {
            let (mut at, mut limit) = (h, limit);
            loop {
                if let Some((m, mut u)) = ink_kernel::mesh::mesh_checked(&tape, &self.ctx, lo, hi, at, limit, 0.0) {
                    if at > h {
                        u.refused = h;
                    }
                    break (m, u, at);
                }
                at *= 2.0;
                limit.search *= 0.25;
            }
        };
        let (mut m, mut unresolved, mut made_at) = checked(h);
        while res.is_none() && unresolved.thinnest > 0.0 && made_at == h {
            let k = ((h / unresolved.thinnest).log2().floor().max(0.0) + 1.0).min(60.0);
            let finer = h / 2f64.powf(k);
            if ext / finer > COMPONENT_CELLS || (m.tris.len().max(1) as f64) * 4f64.powf(k) > COMPONENT_TRIANGLES {
                break;
            }
            h = finer;
            (m, unresolved, made_at) = checked(h);
        }
        Ok(Some(Components { analysis: ink_kernel::mesh::analyze(&m), unresolved, voids, res: made_at }))
    }

    pub fn moments(&mut self, shape: u32, rho: Option<u32>, res: Option<f64>) -> Option<ink_kernel::query::Measured> {
        self.moments_checked(shape, rho, res, false).ok().flatten()
    }

    /// The region a mass or inertia integral would measure, including the
    /// clipped window fallback. Structural checks need only this proof.
    pub fn moment_region(&mut self, shape: u32) -> Result<Option<(Arc<Tape>, Bounds)>, Stopped> {
        let r = self.reach(shape);
        if r.stopped {
            return Err(Stopped);
        }
        if r.whole && !self.flat(shape) {
            let t = Arc::new(Tape::new(&self.doc.g, shape));
            let b = ink_kernel::query::bounds_with_limit(&t, &self.ctx, r.lo, r.hi, Limit::current())?;
            return Ok(b.map(|b| (t, b)));
        }
        Ok(self.bounds_in(shape, r)?.map(|b| (self.clipped_to(shape, r), b)))
    }

    pub fn moments_checked(&mut self, shape: u32, rho: Option<u32>, res: Option<f64>, inertia: bool) -> Result<Option<ink_kernel::query::Measured>, Stopped> {
        let found = self.per_body(if inertia { "inertia" } else { "mass" }, shape, rho.as_slice(), res, |v| {
            let rho = rho.map(|f| Tape::new(&v.doc.g, f));
            let accuracy = ink_kernel::query::ACCURACY;
            let asked = if inertia { ink_kernel::query::Until::Moments(accuracy) } else { ink_kernel::query::Until::Accuracy(accuracy) };
            let until = res.map_or(asked, ink_kernel::query::Until::Res);
            let Some((t, (lo, hi, _))) = v.moment_region(shape)? else { return Ok(None) };
            Ok(Some(crate::materials::weighed(&t, rho.as_ref(), &v.ctx, lo, hi, until)))
        });
        (*found).clone()
    }

    pub fn per_body<T: Send + Sync + 'static>(&mut self, what: &'static str, shape: u32, with: &[u32], res: Option<f64>, compute: impl FnOnce(&mut ModelView) -> T) -> Arc<T> {
        let fields: Vec<u32> = std::iter::once(shape).chain(with.iter().copied()).collect();
        let key = ((what, shape, with.to_vec(), res.map(f64::to_bits)), self.scope(&fields));
        if let Some(v) = self.answers.found.get(&key).cloned().and_then(|v| v.downcast::<T>().ok()) {
            return v;
        }
        let limit = Limit::current();
        let v = Arc::new(compute(self));
        if !limit.reached() {
            self.answers.found.insert(key, v.clone());
        }
        v
    }
}
