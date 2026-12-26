use super::configuration::{Found, Published};
use super::measure::{KnownBody, KnownIds, KnownMeasurement, holds_material, mass_box};
use super::*;
use ink_core::eval::eval_interval;
use ink_core::interval::{I, add_o, div_o, mul_o, sub_o};
use ink_core::save::{Loader, Save, Saver};
use std::sync::{Arc, OnceLock};

/// By its shapes. Its tapes are compiled of them where a provider is first asked for (`provider`): a load
/// started from a kept one (`warm`) may never ask.
#[derive(Clone)]
pub(crate) struct PublishedMass {
    pub(super) name: String,
    pub(super) shared: Vec<(NodeId, f64)>,
    pub(super) shared_shapes: Vec<(NodeId, f64)>,
    pub(super) own: Vec<KnownIds>,
    pub(super) mass: NodeId,
    pub(super) at: Vec<(usize, f64)>,
    pub(super) moment: Option<f64>,
    pub(super) owns: [usize; 1],
    pub(super) uses_t: bool,
    /// Where the shapes here are not those it is published for, what those are, and what was found of them.
    pub(super) elsewhere: Option<Arc<Published>>,
    pub(super) found: Option<Found>,
    /// A product weight assumed at a changed configuration. It yields an estimate only.
    pub(super) unverified: Option<String>,
    pub(super) tapes: Arc<OnceLock<Tapes>>,
}

pub(super) struct Tapes {
    shared: Vec<(Arc<Tape>, f64)>,
    own: Vec<KnownBody>,
    mass: Tape,
}

impl Save for PublishedMass {
    fn save(&self, w: &mut Saver) {
        let PublishedMass { name, shared, shared_shapes, own, mass, at, moment, owns, uses_t, elsewhere, unverified, found: _, tapes: _ } = self;
        ink_core::saved!(to w; name, shared, shared_shapes, own, mass);
        ink_core::saved!(to w; at, moment, owns, uses_t, elsewhere, unverified);
    }
    fn load(r: &mut Loader) -> Option<PublishedMass> {
        let ((name, shared, shared_shapes, own, mass), (at, moment, owns, uses_t, elsewhere), unverified) = Save::load(r)?;
        Some(PublishedMass { name, shared, shared_shapes, own, mass, at, moment, owns, uses_t, elsewhere, unverified, found: None, tapes: Default::default() })
    }
}

ink_core::saved! {
#[derive(Debug, PartialEq)]
pub(crate) struct Allocation {
    shapes: Vec<(NodeId, f64)>,
    configuration: Vec<(u32, f64, Option<(f64, f64)>)>,
    estimate: f64,
    mass: I,
}
}

impl Allocation {
    fn copies(&self, bodies: &[KnownBody], param: usize, ctx: &Ctx) -> Option<f64> {
        if !self.configuration.iter().all(|&(k, value, span)| ctx.params[k as usize] == value && ctx.p_spans.get(k) == span) {
            return None;
        }
        let mut counts = std::collections::BTreeMap::<NodeId, f64>::new();
        for b in bodies.iter().filter(|b| b.density_param == Some(param)) {
            let n = counts.entry(b.shape_id).or_default();
            *n = graph::exact_bin(BinOp::Add, *n, b.copies)?;
        }
        let mut copies = None;
        for &(shape, n) in &self.shapes {
            let ratio = graph::exact_bin(BinOp::Div, counts.remove(&shape)?, n)?;
            if copies.is_some_and(|k| k != ratio) {
                return None;
            }
            copies = Some(ratio);
        }
        copies.filter(|_| counts.is_empty())
    }
}

impl Form for PublishedMass {
    fn name(&self) -> &str {
        &self.name
    }

    fn provider(&self, doc: &Doc) -> Option<Arc<dyn ParamProvider>> {
        self.tapes.get_or_init(|| Tapes {
            shared: self.shared.iter().map(|&(s, n)| (Arc::new(Tape::new(&doc.g, s)), n)).collect(),
            own: self.own.iter().map(|b| KnownBody::new(&doc.g, b)).collect(),
            mass: Tape::new(&doc.g, self.mass),
        });
        Some(Arc::new(self.found_in(doc)))
    }
}

impl ParamProvider for PublishedMass {
    fn name(&self) -> &str {
        &self.name
    }
    fn owns(&self) -> &[usize] {
        &self.owns
    }
    fn uses_t(&self) -> bool {
        self.uses_t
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

    fn over_ranged(&self, params: &[f64], t: f64, ranged: &[(usize, (f64, f64))]) -> Option<Result<(f64, (f64, f64)), Refused>> {
        if !self.weighed_here() {
            return None;
        }
        let mass_reads = self.tapes().mass.params_read();
        let shapes: Vec<u32> = self
            .tapes()
            .shared
            .iter()
            .flat_map(|(s, _)| s.params_read())
            .chain(self.tapes().own.iter().flat_map(|b| b.shape.params_read().into_iter().chain(b.density.params_read())))
            .collect();
        let only_mass = ranged.iter().all(|&(k, _)| mass_reads.contains(&(k as u32)) && !shapes.contains(&(k as u32)) && !self.at.iter().any(|a| a.0 == k));
        if !only_mass {
            return None;
        }
        let inputs: Vec<ProvidedParam> = ranged.iter().map(|&(k, (lo, hi))| ProvidedParam { param: k, range: I::new(lo, hi), allocation: None }).collect();
        let (mut values, mut bounds) = (params.to_vec(), Vec::new());
        Some(self.provide_with_bounds(&mut values, t, &inputs, &mut bounds).and_then(|_| {
            let k = self.owns[0];
            match bounds.iter().find(|b| b.param == k) {
                Some(b) if b.range.lo.is_finite() && b.range.hi.is_finite() => Ok((values[k], (b.range.lo, b.range.hi))),
                _ => Err(Refused::from(format!("{}: its density is not enclosed over the mass's tolerance", self.name))),
            }
        }))
    }

    fn provide_with_bounds(&self, params: &mut [f64], t: f64, inputs: &[ProvidedParam], bounds: &mut Vec<ProvidedParam>) -> Result<Option<String>, Refused> {
        use rayon::prelude::*;
        if let Some(there) = self.there()? {
            let (density, range, unsettled) = there.density(params, t)?;
            if self.unverified.is_none() {
                bounds.extend(range.map(|range| ProvidedParam { param: self.owns[0], range, allocation: None }));
            }
            params[self.owns[0]] = density;
            return Ok(unsettled.or_else(|| self.unverified.clone()));
        }
        let (ctx, mass, mass_bounds) = self.at(params, t, inputs)?;
        let (own, own_bounds, mut unsettled) = self.known_mass(&ctx, mass, mass_bounds, inputs, true, None)?;
        let (mut volume, mut volume_bounds) = (0.0, I::point(0.0));
        let measured_shared: Vec<Result<(f64, f64, I, Option<String>), Refused>> = if self.tapes().shared.len() <= 1 {
            self.tapes().shared.iter().map(|(s, n)| self.measure(s, &ctx).map(|(v, r, w)| (*n, v, r, w))).collect()
        } else {
            self.tapes().shared.par_iter().map(|(s, n)| self.measure(s, &ctx).map(|(v, r, w)| (*n, v, r, w))).collect()
        };
        for res in measured_shared {
            let (n, v, range, why) = res?;
            volume += n * v;
            volume_bounds = add_o(volume_bounds, mul_o(I::point(n), range));
            unsettled = unsettled.or(why);
        }
        if !(volume.is_finite() && volume > 0.0) {
            return Err(Refused::from(self.empty()));
        }
        if own_bounds.lo > mass_bounds.hi {
            return Err(Refused::from(self.outweighed(own_bounds.lo, mass)));
        }
        let remainder = sub_o(mass_bounds, own_bounds);
        let assigned = I::new(remainder.lo.max(0.0), remainder.hi);
        let range = div_o(assigned, volume_bounds);
        let density = (mass - own).max(0.0) / volume;
        if !DENSITY.covers(I::point(density)) {
            return Err(Refused::from(format!(
                "{}: {mass} g published mass implies density {density} g/mm³ after accounting for {} g over {volume} mm³. Its bounds {}..{} do not establish the expected {}. Check the volume and write the published mass with its unit, e.g. (attr mass 2.7kg)",
                self.name,
                own.abs(),
                range.lo,
                range.hi,
                DENSITY.expected()
            )));
        }
        if volume_bounds.lo > 0.0 && self.unverified.is_none() {
            let mut ks: Vec<u32> = self.tapes().shared.iter().flat_map(|(s, _)| s.params_read()).collect();
            ks.sort_unstable();
            ks.dedup();
            let allocation = Allocation {
                shapes: self.shared_shapes.clone(),
                configuration: ks.into_iter().map(|k| (k, ctx.params[k as usize], ctx.p_spans.get(k))).collect(),
                estimate: (mass - own).max(0.0),
                mass: assigned,
            };
            bounds.push(ProvidedParam { param: self.owns[0], range, allocation: Some(Arc::new(allocation)) });
        }
        params[self.owns[0]] = density;
        if remainder.lo < 0.0 {
            return Ok(Some("the bounds on the known bodies straddle the published mass; feasibility is undecided".into()));
        }
        Ok(unsettled
            .map(|why| format!("the known mass or shared volume is not measured to the requested accuracy: {why}. The density uses the finest measurement reached"))
            .or_else(|| self.unverified.clone()))
    }

    fn refusal(&self, params: &[f64], t: f64) -> Option<Refused> {
        self.feasibility(params, t, Some(&[])).err()
    }

    fn feasibility(&self, params: &[f64], t: f64, inputs: Option<&[ProvidedParam]>) -> Result<Option<String>, Refused> {
        use rayon::prelude::*;
        if let Some(there) = self.there()? {
            return Ok(there.feasibility(params, t)?.or_else(|| self.unverified.clone()));
        }
        let Some(inputs) = inputs else {
            return Ok(Some("published mass feasibility depends on measured inputs without bounds".into()));
        };
        let (ctx, mass, mass_bounds) = self.at(params, t, inputs)?;
        let shared_boxes: Vec<Option<(V3, V3)>> = if self.tapes().shared.len() <= 1 {
            self.tapes().shared.iter().map(|(s, _)| mass_box(&self.name, s, &ctx)).collect::<Result<_, _>>()?
        } else {
            self.tapes().shared.par_iter().map(|(s, _)| mass_box(&self.name, s, &ctx)).collect::<Result<Vec<_>, _>>()?
        };
        let mut solid = false;
        for ((s, _), region) in self.tapes().shared.iter().zip(&shared_boxes) {
            if let Some((lo, hi)) = *region {
                solid = solid || holds_material(s, &ctx, lo, hi);
                if solid {
                    break;
                }
            }
        }
        if !solid {
            let mut volume = I::point(0.0);
            for ((s, n), region) in self.tapes().shared.iter().zip(&shared_boxes) {
                let range = match *region {
                    Some(region) => Self::measure_in(s, None, &ctx, region).1,
                    None => I::point(0.0),
                };
                volume = add_o(volume, mul_o(I::point(*n), range));
            }
            if volume.hi <= 0.0 {
                return Err(Refused::from(self.empty()));
            }
            if !(volume.lo > 0.0 && volume.hi.is_finite()) {
                return Ok(Some(format!("{}: the measurement cannot establish positive finite volume", self.name)));
            }
        }
        let own_boxes: Vec<Option<(V3, V3)>> = if self.tapes().own.len() <= 1 {
            self.tapes().own.iter().map(|body| mass_box(&self.name, &body.shape, &ctx)).collect::<Result<_, _>>()?
        } else {
            self.tapes().own.par_iter().map(|body| mass_box(&self.name, &body.shape, &ctx)).collect::<Result<Vec<_>, _>>()?
        };
        let (mut most, mut unboxed) = (I::point(0.0), false);
        for (body, region) in self.tapes().own.iter().zip(&own_boxes) {
            match *region {
                Some(region) => most = add_o(most, I::point(body.box_mass(&ctx, region).hi)),
                None => unboxed = true,
            }
        }
        let mut room = I::point(0.0);
        for ((_, n), region) in self.tapes().shared.iter().zip(&shared_boxes) {
            match *region {
                Some((lo, hi)) => room = add_o(room, mul_o(I::point(*n), I::point((0..3).map(|k| hi[k] - lo[k]).product()))),
                None => room = I::new(0.0, f64::INFINITY),
            }
        }
        let least = (mass_bounds.lo - most.hi).max(0.0) / room.hi;
        if !unboxed && room.hi > 0.0 && least > DENSITY_RANGE.1 {
            return Err(Refused::from(format!(
                "{}: {mass} g published mass implies density at least {least} g/mm³: its bodies' boxes hold at most {} mm³{}. That is past the expected {}. Check the volume and write the published mass with its unit, e.g. (attr mass 2.7kg)",
                self.name,
                room.hi,
                if most.hi > 0.0 { format!(", less at most {} g its other bodies weigh", most.hi) } else { String::new() },
                DENSITY.expected()
            )));
        }
        if most.hi <= mass_bounds.lo {
            return Ok(self.unverified.clone());
        }
        let (_, own, _) = self.known_mass(&ctx, mass, mass_bounds, inputs, false, Some(&own_boxes))?;
        if own.lo > mass_bounds.hi {
            return Err(Refused::from(self.outweighed(own.lo, mass)));
        }
        Ok((own.hi > mass_bounds.lo)
            .then(|| format!("{}: the known bodies' mass bounds [{}, {}] g straddle the published mass", self.name, own.lo, own.hi))
            .or_else(|| self.unverified.clone()))
    }
}

impl PublishedMass {
    /// This, with what `doc` has found of it.
    pub(super) fn found_in(&self, doc: &Doc) -> PublishedMass {
        let ext = self.elsewhere.as_ref().and_then(|_| doc.solves.iter().find(|s| s.owns == self.owns)).map(|s| s.ext);
        PublishedMass { found: ext.and_then(|e| doc.found.get(&e).cloned()), ..self.clone() }
    }

    /// The file it is weighed in, if not this load's.
    fn there(&self) -> Result<Option<&super::configuration::There>, Refused> {
        match (&self.elsewhere, &self.found) {
            (None, _) => Ok(None),
            (_, Some(Found::There(there))) => Ok(Some(there)),
            (_, Some(Found::Unknown(why))) => Err(why.clone()),
            (Some(_), None) => Err(Refused::time_limit(format!("{}: loading the file at the configuration its mass is published for", self.name))),
        }
    }

    pub(super) fn weighed_here(&self) -> bool {
        self.elsewhere.is_none() && self.unverified.is_none()
    }

    fn tapes(&self) -> &Tapes {
        self.tapes.get().expect("compiled by `provider`")
    }

    fn at(&self, params: &[f64], t: f64, inputs: &[ProvidedParam]) -> Result<(Ctx, f64, I), String> {
        let mut values = params.to_vec();
        for &(k, v) in &self.at {
            values[k] = v;
        }
        let mut ctx = Ctx::new(self.moment.unwrap_or(t), values);
        let bands: Vec<_> = inputs.iter().map(|b| (b.param as u32, (b.range.lo, b.range.hi))).collect();
        ctx.p_spans = ctx.p_spans.with_derived(&bands);
        let mass = eval_point(&self.tapes().mass, &ctx, [0.0; 3]);
        if !mass.is_finite() || mass < 0.0 {
            return Err(format!("{}: mass must be finite and nonnegative (grams)", self.name));
        }
        let bounds = eval_interval(&self.tapes().mass, &ctx, [I::point(0.0); 3], None);
        Ok((ctx, mass, bounds))
    }

    fn known_mass(
        &self,
        ctx: &Ctx,
        mass: f64,
        mass_bounds: I,
        inputs: &[ProvidedParam],
        need_remainder: bool,
        precomputed_boxes: Option<&[Option<(V3, V3)>]>,
    ) -> Result<(f64, I, Option<String>), Refused> {
        use rayon::prelude::*;
        let (mut assigned, mut assigned_bounds) = (0.0, I::point(0.0));
        let mut accounted = Vec::new();
        for input in inputs {
            if let Some(a) = &input.allocation
                && let Some(n) = a.copies(&self.tapes().own, input.param, ctx)
            {
                assigned += n * a.estimate;
                assigned_bounds = add_o(assigned_bounds, mul_o(I::point(n), a.mass));
                accounted.push(input.param);
            }
        }
        let active_indices: Vec<usize> =
            self.tapes().own.iter().enumerate().filter(|(_, b)| !b.density_param.is_some_and(|p| accounted.contains(&p))).map(|(idx, _)| idx).collect();
        let measure_one = |idx: usize| -> Result<Option<KnownMeasurement<'_>>, Refused> {
            let body = &self.tapes().own[idx];
            let region = match precomputed_boxes {
                Some(boxes) => boxes[idx],
                None => mass_box(&self.name, &body.shape, ctx)?,
            };
            let Some(region) = region else { return Ok(None) };
            let (estimate, range, accuracy, limit) = if need_remainder {
                let (estimate, range, limit) = Self::measure_in(&body.shape, Some(&body.density), ctx, region);
                (body.copies * estimate, mul_o(I::point(body.copies), range), Some(query::ACCURACY), limit)
            } else {
                let range = body.box_mass(ctx, region);
                (range.mid(), range, None, None)
            };
            Ok(Some(KnownMeasurement { body, region, estimate, range, accuracy, limit }))
        };
        let mut measurements: Vec<KnownMeasurement<'_>> = if active_indices.len() <= 1 || (!need_remainder && precomputed_boxes.is_some()) {
            active_indices.into_iter().map(measure_one).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect()
        } else {
            active_indices.into_par_iter().map(measure_one).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect()
        };
        loop {
            let (mut own, mut range) = (assigned, assigned_bounds);
            let (mut fixed, mut active) = (assigned_bounds, I::point(0.0));
            for m in &measurements {
                own += m.estimate;
                range = add_o(range, m.range);
                if m.can_refine() {
                    active = add_o(active, m.range);
                } else {
                    fixed = add_o(fixed, m.range);
                }
            }
            let goal = query::ACCURACY * (mass - own).abs();
            let error = (own - range.lo).max(range.hi - own);
            let fits = range.hi <= mass_bounds.lo;
            let why = measurements.iter().find_map(|m| m.limit.clone());
            if range.lo > mass_bounds.hi || (need_remainder && error <= goal) || (!need_remainder && fits) {
                return Ok((own, range, why));
            }

            let least_upper = add_o(I::point(fixed.hi), I::point(active.lo)).lo;
            let greatest_lower = add_o(I::point(fixed.lo), I::point(active.hi)).hi;
            let can_decide = !fits && (least_upper <= mass_bounds.lo || greatest_lower > mass_bounds.hi);
            let biggest_remainder = (mass - range.lo).abs().max((mass - range.hi).abs());
            let can_settle = need_remainder && fixed.hi - fixed.lo <= 2.0 * query::ACCURACY * biggest_remainder;
            let stopped = ink_kernel::stop::reached();
            let next =
                if (can_decide || can_settle) && !stopped { measurements.iter_mut().filter(|m| m.can_refine()).max_by(|a, b| a.priority().total_cmp(&b.priority())) } else { None };
            let Some(m) = next else {
                let why = why.or_else(|| {
                    (need_remainder && !measurements.is_empty())
                        .then(|| if stopped { "the call's time limit passed" } else { "the remainder is below measurement precision" }.into())
                });
                return Ok((own, range, why));
            };

            let target = if need_remainder { goal } else { (mass_bounds.lo - own).max(own - mass_bounds.hi).max(0.0) };
            let accuracy = m.accuracy.map_or(query::ACCURACY, |a| {
                let other_error = ((own - range.lo) - (m.estimate - m.range.lo)).max((range.hi - own) - (m.range.hi - m.estimate));
                let desired = if other_error < target { target - other_error } else { m.error() * (target / error) };
                (desired.min(m.error() * 0.5) / m.estimate.abs()).min(a * 0.5).max(f64::EPSILON)
            });
            let body = m.body;
            let (lo, hi) = m.region;
            let (shape, density, lo, hi) = match &body.radial {
                Some((section, weight)) => (section, weight, [0.0, 0.0, lo[2]], [hi[0], 1.0, hi[2]]),
                None => (&body.shape, &body.density, lo, hi),
            };
            let v = query::measured(shape, &[Some(density)], false, ctx, lo, hi, query::Until::Accuracy(accuracy));
            let measured = mul_o(I::point(body.copies), I::new(v.lo[0], v.hi[0]));
            let (lo, hi) = (m.range.lo.max(measured.lo), m.range.hi.min(measured.hi));
            m.range = if lo <= hi { I::new(lo, hi) } else { measured };
            m.estimate = (body.copies * v.sums[0]).clamp(m.range.lo, m.range.hi);
            m.accuracy = Some(accuracy);
            m.limit = v.unsettled().or_else(|| v.sampled.map(|_| "the remaining uncertainty exceeds the integration budget".into()));
        }
    }

    fn measure(&self, shape: &Arc<Tape>, ctx: &Ctx) -> Result<(f64, I, Option<String>), Refused> {
        let Some(region) = mass_box(&self.name, shape, ctx)? else { return Ok((0.0, I::point(0.0), None)) };
        Ok(Self::measure_in(shape, None, ctx, region))
    }

    fn measure_in(shape: &Arc<Tape>, rho: Option<&Tape>, ctx: &Ctx, (lo, hi): (V3, V3)) -> (f64, I, Option<String>) {
        let v = weighed(shape, rho, ctx, lo, hi, query::Until::Accuracy(query::ACCURACY));
        (v.sums[0], I::new(v.lo[0], v.hi[0]), v.unsettled())
    }

    fn empty(&self) -> String {
        format!("{}: a published mass needs a body with positive finite volume", self.name)
    }

    fn outweighed(&self, own: f64, mass: f64) -> String {
        format!("{}: its bodies with a density of their own weigh {own:.4} g, more than its published {mass} g", self.name)
    }
}
