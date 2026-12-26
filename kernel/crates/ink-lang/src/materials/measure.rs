use super::*;
use ink_core::eval::eval_interval;
use ink_core::interval::{I, div_o, mul_o, sub_o};
use ink_core::save::{Loader, Save, Saver};
use std::sync::{Arc, OnceLock};

ink_core::saved! {
/// A body whose density is known: what its `KnownBody` is compiled of.
#[derive(Clone)]
pub(super) struct KnownIds {
    shape: NodeId,
    density: NodeId,
    copies: f64,
    /// A shape of revolution's section and its density by circumference.
    radial: Option<(NodeId, NodeId)>,
}
}

impl KnownIds {
    pub(super) fn new(g: &mut Graph, shape: NodeId, density: NodeId, copies: f64) -> Self {
        use ink_core::symmetry::{Order, turn_symmetry};
        let invariant = |n| {
            let s = turn_symmetry(g, n);
            s.order == Order::Every && s.slack == 0.0
        };
        let radial = (invariant(shape) && invariant(density)).then(|| {
            let zero = g.constant(0.0);
            let section = g.subst(shape, &[(Var::Y, zero)]);
            let density = g.subst(density, &[(Var::Y, zero)]);
            let x = g.var(Var::X);
            let full_turn = g.constant(360.0);
            let tau = g.un_real(UnOp::Rad, full_turn);
            let circumference = g.mul(tau, x);
            (section, g.mul(density, circumference))
        });
        Self { shape, density, copies, radial }
    }
}

pub(super) struct KnownBody {
    pub(super) shape_id: NodeId,
    pub(super) density_param: Option<usize>,
    pub(super) shape: Arc<Tape>,
    pub(super) density: Arc<Tape>,
    pub(super) copies: f64,
    pub(super) radial: Option<(Arc<Tape>, Arc<Tape>)>,
}

impl KnownBody {
    pub(super) fn new(g: &Graph, of: &KnownIds) -> Self {
        let tape = |n| Arc::new(Tape::new(g, n));
        let density_param = match g.nodes[of.density as usize] {
            graph::Node::Var(Var::Param(k)) => Some(k as usize),
            _ => None,
        };
        let radial = of.radial.map(|(section, weighted)| (tape(section), tape(weighted)));
        Self { shape_id: of.shape, density_param, shape: tape(of.shape), density: tape(of.density), copies: of.copies, radial }
    }

    pub(super) fn box_mass(&self, ctx: &Ctx, (lo, hi): (V3, V3)) -> I {
        let b: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
        let volume = b.iter().fold(I::point(self.copies), |v, side| mul_o(v, sub_o(I::point(side.hi), I::point(side.lo))));
        mul_o(I::new(0.0, volume.hi), eval_interval(&self.density, ctx, b, None))
    }
}

pub(super) struct KnownMeasurement<'a> {
    pub(super) body: &'a KnownBody,
    pub(super) region: (V3, V3),
    pub(super) estimate: f64,
    pub(super) range: I,
    pub(super) accuracy: Option<f64>,
    pub(super) limit: Option<String>,
}

impl KnownMeasurement<'_> {
    pub(super) fn error(&self) -> f64 {
        (self.estimate - self.range.lo).max(self.range.hi - self.estimate)
    }

    pub(super) fn priority(&self) -> f64 {
        self.error() * self.accuracy.unwrap_or(query::ACCURACY)
    }

    pub(super) fn can_refine(&self) -> bool {
        self.range.lo < self.range.hi && self.accuracy.is_none_or(|a| a == query::ACCURACY || (a > f64::EPSILON && self.limit.is_none()))
    }
}

#[derive(Clone)]
pub(super) struct KeptShare {
    pub(super) name: String,
    pub(super) shape: NodeId,
    pub(super) of: usize,
    pub(super) moment: f64,
    pub(super) owns: [usize; 1],
    /// `shape`'s, compiled where a provider is first asked for (`PublishedMass::tapes`).
    pub(super) tape: Arc<OnceLock<Arc<Tape>>>,
}

impl Save for KeptShare {
    fn save(&self, w: &mut Saver) {
        let KeptShare { name, shape, of, moment, owns, tape: _ } = self;
        ink_core::saved!(to w; name, shape, of, moment, owns);
    }
    fn load(r: &mut Loader) -> Option<KeptShare> {
        let (name, shape, of, moment, owns) = Save::load(r)?;
        Some(KeptShare { name, shape, of, moment, owns, tape: Default::default() })
    }
}

impl KeptShare {
    fn volume(&self, ctx: &Ctx) -> Result<(f64, I), Refused> {
        let shape = self.tape.get().expect("compiled by `provider`");
        let Some((lo, hi)) = mass_box(&self.name, shape, ctx)? else { return Ok((0.0, I::point(0.0))) };
        let v = query::measured(shape, &[None], true, ctx, lo, hi, query::Until::Accuracy(query::ACCURACY));
        Ok((v.sums[0], I::new(v.lo[0], v.hi[0])))
    }
}

impl Form for KeptShare {
    fn name(&self) -> &str {
        &self.name
    }

    fn provider(&self, doc: &Doc) -> Option<Arc<dyn ParamProvider>> {
        self.tape.get_or_init(|| Arc::new(Tape::new(&doc.g, self.shape)));
        Some(Arc::new(self.clone()))
    }
}

impl ParamProvider for KeptShare {
    fn name(&self) -> &str {
        &self.name
    }
    fn owns(&self) -> &[usize] {
        &self.owns
    }
    fn uses_t(&self) -> bool {
        true
    }
    fn on_demand(&self) -> bool {
        true
    }
    fn warm_starts(&self) -> bool {
        false
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
        self.provide_with_bounds(params, t, &[], &mut Vec::new())
    }
    fn provide_with_bounds(&self, params: &mut [f64], t: f64, inputs: &[ProvidedParam], bounds: &mut Vec<ProvidedParam>) -> Result<Option<String>, Refused> {
        let ((at, at_range), (now, now_range)) = (self.volume(&Ctx::new(self.moment, params.to_vec()))?, self.volume(&Ctx::new(t, params.to_vec()))?);
        if !(now > 0.0 && now_range.lo > 0.0) {
            return Err(Refused::from(format!("{}: the body has no volume at t = {t} to keep its mass in", self.name)));
        }
        let rho = params[self.of];
        let rho_range = inputs.iter().find(|b| b.param == self.of).map_or(I::point(rho), |b| b.range);
        params[self.owns[0]] = rho * at / now;
        bounds.push(ProvidedParam { param: self.owns[0], range: div_o(mul_o(rho_range, at_range), now_range), allocation: None });
        Ok(None)
    }
}

pub(super) fn mass_box(name: &str, shape: &Arc<Tape>, ctx: &Ctx) -> Result<Option<(V3, V3)>, Refused> {
    let reach = crate::reach_of(shape, DEFAULT_DOMAIN, ctx);
    let stopped = || Refused::time_limit(format!("{name}: the bounds search for a published mass"));
    if reach.stopped {
        return Err(stopped());
    }
    if !reach.whole {
        return Err(format!("{name}: a published mass needs bounded bodies").into());
    }
    Ok(query::bounds_with_limit(shape, ctx, reach.lo, reach.hi, ink_kernel::stop::Limit::current()).map_err(|_| stopped())?.map(|(lo, hi, _)| (lo, hi)))
}

pub fn weighed(shape: &Arc<Tape>, rho: Option<&Tape>, ctx: &Ctx, lo: V3, hi: V3, until: query::Until) -> query::Measured {
    query::measured(shape, &[rho, None], true, ctx, lo, hi, until)
}

/// The mass/volume measurement `ink mass` computes for `shape` at `rho`: `Ok(Some(m))` when bounded and non-empty,
/// `Ok(None)` when empty, `Err(_)` when unbounded or stopped.
pub fn weighed_in_box(shape: &Arc<Tape>, rho: Option<&Tape>, ctx: &Ctx) -> Result<Option<query::Measured>, String> {
    let Some((lo, hi)) = mass_box("", shape, ctx).map_err(|e| e.why)? else { return Ok(None) };
    Ok(Some(weighed(shape, rho, ctx, lo, hi, query::Until::Accuracy(query::ACCURACY))))
}

/// Whether a box shows some of it solid: kept by the shape, what it reads and the box.
pub(super) fn holds_material(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> bool {
    let (key, ctx) = crate::cache::ask_region(crate::code(), "holds material", &[shape], ctx, (lo, hi), |_| {});
    let limit = ink_kernel::stop::Limit::current();
    crate::cache::answer_if(key, || finds_material(shape, &ctx, lo, hi), |_| !limit.reached())
}

fn finds_material(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> bool {
    let scale = query::max_extent(lo, hi);
    let floor = 1e-6 * scale;
    if !(floor > 0.0 && floor.is_finite()) {
        return false;
    }
    let query::Verdict::Disproven { witness, .. } = query::prove_empty(shape, ctx, lo, hi, None, floor, 0.0).verdict else { return false };
    let Some(p) = query::confirm_inside(shape, ctx, witness, scale) else { return false };
    let e = 1e-9 * scale;
    eval_interval(shape, ctx, p.map(|x| I::new(x - e, x + e)), None).all_inside()
}
