//! Printability proofs: PASS uses only outward interval bounds, Clarke gradient bounds and triangle-inequality
//! distances (no raw field value is a distance); FAIL certifies a witness every support option leaves farther than delta.

use super::bounds::{bounds_quick, focus, max_extent};
use super::empty::lattice;
use super::proof::{Ended, Verdict, at_moment, box_samples, contract_in_promises, grow_box, in_span, intersect_boxes, signed};
use crate::scope::{self, At};
use crate::search;
use fail::{any_ray_looks_solid, certify_bridge_fail, certify_overhang_fail, descend_to_underside, step_into_solid, witness_contexts};
use implies::{MapP, TopOp, implies_inside, split_top};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_point, eval_points};
use ink_core::interval::{I, add_o, mul_o, sub_o};
use ink_core::sign::inside;
use ink_core::tape::{BOTH, Tape};
use shifts::{box_corners, support_envelope, unit_dir_bounds};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use support::{Support, overhang_directions};

mod bridge;
mod fail;
mod implies;
mod shifts;
mod support;
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct BridgeQuery {
    pub dirs: Vec<[Arc<Tape>; 2]>,
    pub span: Arc<Tape>,
    pub step: Arc<Tape>,
    pub fail_on_unbridged: bool,
}

impl BridgeQuery {
    fn size_bounds(&self, ctx: &Ctx, b: [I; 3]) -> [I; 2] {
        [&self.span, &self.step].map(|t| eval_interval(t, ctx, b, None))
    }

    fn directions<'a>(&'a self, ctx: &'a Ctx, b: [I; 3]) -> impl Iterator<Item = Option<(V3, f64)>> + 'a {
        self.dirs.iter().map(move |d| unit_dir_bounds(eval_interval(&d[0], ctx, b, None), eval_interval(&d[1], ctx, b, None)))
    }
}

#[derive(Clone)]
pub struct PrintSpec {
    pub shape: Arc<Tape>,
    pub region: Option<Arc<Tape>>,
    pub exclude: Option<Arc<Tape>>,
    pub bed: Arc<Tape>,
    pub slope: Arc<Tape>,
    pub height: Arc<Tape>,
    pub bridge: Option<BridgeQuery>,
}

impl PrintSpec {
    fn tapes(&self) -> Vec<&Tape> {
        std::iter::once(self.shape.as_ref()).chain(self.overhang_tapes()).chain(self.region.as_deref()).chain(self.exclude.as_deref()).chain(self.bridge_tapes()).collect()
    }

    fn overhang_tapes(&self) -> [&Tape; 3] {
        [&self.bed, &self.slope, &self.height]
    }

    fn bridge_tapes(&self) -> impl Iterator<Item = &Tape> {
        self.bridge.iter().flat_map(|b| [&*b.span, &*b.step].into_iter().chain(b.dirs.iter().flatten().map(Arc::as_ref)))
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrintProof {
    pub verdict: Verdict,
    pub tol: f64,
    pub res: f64,
    pub exact: bool,
}

impl PrintProof {
    pub fn stopped(&self) -> bool {
        matches!(self.verdict, Verdict::Unknown { ended: Ended::Stopped, .. } | Verdict::Unknown { hunt: Some(search::Hunt { stopped: search::HuntEnd::Time, .. }), .. })
    }

    pub fn status(&self) -> crate::ranged::Status {
        match self.verdict {
            Verdict::Proven => crate::ranged::Status::Proven,
            Verdict::Disproven { .. } => crate::ranged::Status::Disproven,
            Verdict::Unknown { .. } => crate::ranged::Status::Unknown,
        }
    }
}

pub fn prove_print(spec: &PrintSpec, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, tol: f64, boxes: usize) -> PrintProof {
    let tapes = spec.tapes();
    let fail_flag = spec.bridge.as_ref().map_or(2u64, |b| u64::from(b.fail_on_unbridged));
    let n_dirs = spec.bridge.as_ref().map_or(0usize, |b| b.dirs.len()) as u64;
    let mask_flags = u64::from(spec.region.is_some()) | (u64::from(spec.exclude.is_some()) << 1);
    let (key, projected) = crate::cache::ask_region(crate::code(), "print", &tapes, ctx, (lo, hi), |fp| {
        fp.f64(tol).f64(res.unwrap_or(-1.0)).word(boxes as u64).word(fail_flag).word(n_dirs).word(mask_flags);
    });
    let p = crate::cache::answer_if(key, || prove_print_now(spec, &projected, lo, hi, res, tol, boxes), |p| !p.stopped());
    PrintProof { verdict: at_moment(p.verdict, ctx, &tapes), ..p }
}

fn unknown_proof(tol: f64, res: f64, ended: Ended, cell: Option<[V3; 2]>) -> PrintProof {
    PrintProof {
        verdict: Verdict::Unknown { cells: 1, volume: cell.map_or(f64::INFINITY, |[a, b]| (0..3).map(|k| b[k] - a[k]).product()), ended, cell, attained: None, hunt: None },
        tol,
        res,
        exact: false,
    }
}

fn prove_print_now(spec: &PrintSpec, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, tol: f64, boxes: usize) -> PrintProof {
    let limit = crate::stop::Limit::current();
    let ctx = Arc::new(in_span(ctx));
    if !(tol > 0.0 && tol.is_finite()) || spec.bed.space_read().iter().any(|&r| r) {
        return unknown_proof(tol, 0.0, Ended::Finest, Some([lo, hi]));
    }
    let bounds = || {
        let (a, b, _) = bounds_quick(&spec.shape, &ctx, lo, hi)?;
        let material = std::array::from_fn(|k| I::new(a[k], b[k]));
        let clipped = if let Some(reg) = &spec.region {
            let (rlo, rhi, _) = bounds_quick(reg, &ctx, a, b)?;
            intersect_boxes(material, std::array::from_fn(|k| I::new(rlo[k], rhi[k])))?
        } else {
            material
        };
        (!spec.exclude.as_ref().is_some_and(|ex| eval_interval(ex, &ctx, clipped, None).all_inside())).then_some(clipped)
    };
    let Some(root_box) = bounds() else {
        return PrintProof { verdict: Verdict::Proven, res: max_extent(lo, hi) / 32.0, tol, exact: true };
    };
    let (blo, bhi) = (root_box.map(|a| a.lo), root_box.map(|a| a.hi));
    let ext = max_extent(blo, bhi).max(tol);
    let floor = res.map_or(0.25 * tol, |r| r.min(0.25 * tol)).max(1e-9 * ext);
    let mut finest = (ext / 16.0).max(floor);
    while finest > floor {
        finest *= 0.5;
    }
    let Some(root) = lattice(blo, bhi, finest) else {
        return unknown_proof(tol, finest, Ended::Limit, Some([blo, bhi]));
    };

    let h_iv = eval_interval(&spec.height, &ctx, root_box, None);
    let s_iv = eval_interval(&spec.slope, &ctx, root_box, None);
    if h_iv.lo.is_nan() || h_iv.hi.is_nan() || h_iv.hi <= tol || h_iv.lo == f64::INFINITY || s_iv.lo.is_nan() || s_iv.hi.is_nan() || s_iv.hi < 0.0 || s_iv.lo == f64::INFINITY {
        return unknown_proof(tol, finest, Ended::Finest, Some([blo, bhi]));
    }
    let bridge_bounds = spec.bridge.as_ref().map(|bq| bq.size_bounds(&ctx, root_box));
    if spec.bridge.as_ref().is_some_and(|bq| bq.dirs.is_empty())
        || bridge_bounds.is_some_and(|sizes| sizes.iter().any(|i| i.lo.is_nan() || i.hi.is_nan() || i.hi <= 0.0 || i.lo == f64::INFINITY))
    {
        return unknown_proof(tol, finest, Ended::Finest, Some([blo, bhi]));
    }
    let shape_focused =
        support_envelope(root_box, h_iv, s_iv, bridge_bounds, tol).map_or_else(|| spec.shape.clone(), |env| focus(&spec.shape, &ctx, env.map(|a| a.lo), env.map(|a| a.hi)));

    let q = PrintQuestion { spec: PrintSpec { shape: shape_focused, ..spec.clone() }, region_box: root_box, tol, used_tol: AtomicBool::new(false) };
    let root_node = search::Node {
        b: root,
        ctx: ctx.clone(),
        state: BoxState { local_shape: q.spec.shape.clone(), local_region: q.spec.region.clone(), local_exclude: q.spec.exclude.clone() },
    };
    let mut s = search::Search::new(&q, vec![root_node], search::Precision::holds(1.5 * finest));
    let mut outcome = s.finish(&q, boxes);
    if let search::Outcome::Unknown(u) = &outcome
        && !u.stopped()
        && !limit.reached()
        && q.can_fail()
    {
        s.hunt();
        outcome = s.finish(&q, boxes);
    }
    let reached = finest * (s.res() / finest).log2().round().exp2();
    let verdict = match outcome {
        search::Outcome::Proven => Verdict::Proven,
        search::Outcome::Found((witness, at, value)) => Verdict::Disproven { witness, t: at.t, value, params: at.params },
        search::Outcome::Unknown(mut u) => {
            if !u.stopped() && limit.reached() {
                if let Some(h) = &mut u.hunt {
                    h.stopped = search::HuntEnd::Time;
                } else {
                    u.ended = Ended::Stopped;
                }
            }
            let volume = s.left().filter_map(|n| q.clip(n.b)).map(|b| b.iter().map(|x| x.hi - x.lo).product::<f64>()).sum();
            let cell = u.cell.and_then(|[a, b]| q.clip(std::array::from_fn(|k| I::new(a[k], b[k])))).map(|b| [b.map(|x| x.lo), b.map(|x| x.hi)]);
            Verdict::Unknown { cells: u.cells, volume, ended: u.ended, cell, attained: None, hunt: u.hunt }
        }
    };
    PrintProof { verdict, tol, res: reached, exact: !q.used_tol.load(Ordering::Relaxed) }
}

#[derive(Clone)]
struct BoxState {
    local_shape: Arc<Tape>,
    local_region: Option<Arc<Tape>>,
    local_exclude: Option<Arc<Tape>>,
}

type PrintWitness = (V3, At, f64);

struct PrintQuestion {
    spec: PrintSpec,
    region_box: [I; 3],
    tol: f64,
    used_tol: AtomicBool,
}

impl PrintQuestion {
    fn can_fail(&self) -> bool {
        self.spec.bridge.as_ref().is_none_or(|b| b.fail_on_unbridged)
    }

    fn clip(&self, b: [I; 3]) -> Option<[I; 3]> {
        intersect_boxes(b, self.region_box)
    }

    fn prove_box_for(&self, part: &Arc<Tape>, local_region: Option<&Tape>, local_exclude: Option<&Arc<Tape>>, ctx: &Ctx, mut b: [I; 3], union_depth: u32) -> Option<bool> {
        if crate::stop::reached() {
            return None;
        }
        let f_iv = eval_interval(part, ctx, b, None);
        if f_iv.none_inside() {
            return Some(true);
        }
        if let Some(reg) = local_region
            && eval_interval(reg, ctx, b, None).none_inside()
        {
            return Some(true);
        }
        if let Some(ex) = local_exclude
            && eval_interval(ex, ctx, b, None).all_inside()
        {
            return Some(true);
        }
        b = match contract_in_promises(part, ctx, b) {
            Some(c) => c,
            None => return Some(true),
        };
        if let Some(ex) = local_exclude
            && eval_interval(ex, ctx, b, None).all_inside()
        {
            return Some(true);
        }
        let h_iv = eval_interval(&self.spec.height, ctx, b, None);
        let s_iv = eval_interval(&self.spec.slope, ctx, b, None);
        // Tolerance must be strictly below the lookdown height, or a tol ball covers the whole segment.
        if !(h_iv.lo > self.tol && h_iv.hi.is_finite() && s_iv.lo >= 0.0 && s_iv.hi.is_finite()) {
            return None;
        }
        let bed_iv = eval_interval(&self.spec.bed, ctx, b, None);
        if !bed_iv.lo.is_finite() {
            return None;
        }
        if sub_o(I::point(b[2].hi), I::point(bed_iv.lo)).hi <= 0.0 {
            return Some(true);
        }
        let within_bed_tol = sub_o(I::point(b[2].hi), I::point(bed_iv.lo)).hi <= self.tol;
        if b[2].lo < bed_iv.lo {
            b[2] = I::new(bed_iv.lo, b[2].hi);
            if eval_interval(part, ctx, b, None).none_inside() {
                return Some(true);
            }
        }
        let f_b = signed(part, ctx, b);
        if let Some(ex) = local_exclude {
            let id_map = MapP::sweep([0.0; 3], 0.0, 0.0);
            if implies_inside(&f_b, ex, ctx, b, id_map, None) {
                return Some(true);
            }
        }
        let f = &self.spec.shape;
        let bed_lo = bed_iv.lo;
        let h_hi = h_iv.hi;
        let delta = self.tol;
        let support = Support { f_b: &f_b, f, ctx, b, bed_lo, delta };

        if let Some(exact) = support.prove_segment([0.0, 0.0, -1.0], 0.0, h_hi, true, 0, &mut 20) {
            return Some(exact);
        }

        if union_depth < 3
            && let TopOp::Or(a, b_part) = split_top(&f_b)
        {
            if let Some(ok_a) = self.prove_box_for(&a, local_region, local_exclude, ctx, b, union_depth + 1)
                && let Some(ok_b) = self.prove_box_for(&b_part, local_region, local_exclude, ctx, b, union_depth + 1)
            {
                return Some(ok_a && ok_b);
            }
            return within_bed_tol.then_some(false);
        }

        if let Some(bq) = &self.spec.bridge
            && let Some(exact) = support.prove_bridge(bq, h_hi)
        {
            return Some(exact);
        }

        let t_max = s_iv.lo;
        if t_max > 0.0 {
            let dirs = overhang_directions(&f_b, f, ctx, b, t_max, h_hi, bed_lo);
            let solid_pts: Vec<V3> = {
                let mut pts = Vec::with_capacity(4);
                let c: V3 = std::array::from_fn(|k| b[k].mid());
                if inside(eval_point(&f_b, ctx, c)) {
                    pts.push(c);
                }
                for p in box_corners(b) {
                    if pts.len() >= 4 {
                        break;
                    }
                    if inside(eval_point(&f_b, ctx, p)) {
                        pts.push(p);
                    }
                }
                pts
            };
            let mut tried = 0usize;
            for d in dirs {
                if crate::stop::reached() {
                    return None;
                }
                let blocked = solid_pts.iter().any(|&p| {
                    let s_max = h_hi.min((p[2] - bed_lo - delta).max(0.0));
                    s_max > 0.0
                        && [s_max, 0.5 * s_max, 0.25 * s_max].into_iter().any(|s_check| {
                            let q = [p[0] + s_check * d[0], p[1] + s_check * d[1], p[2] + s_check * d[2]];
                            q[2] - bed_lo > delta && !inside(eval_point(f, ctx, q)) && eval_interval(f, ctx, grow_box(q.map(I::point), delta), None).none_inside()
                        })
                });
                if blocked {
                    continue;
                }
                let mut nodes = if tried < 3 { 20usize } else { 1usize };
                tried += 1;
                if let Some(exact) = support.prove_segment(d, 0.0, h_hi, true, 0, &mut nodes) {
                    return Some(exact);
                }
            }
        }

        if within_bed_tol {
            return Some(false);
        }

        None
    }

    fn find_witness(&self, local_shape: &Tape, local_region: Option<&Tape>, local_exclude: Option<&Tape>, ctx: &Ctx, b: [I; 3]) -> Option<PrintWitness> {
        if !self.can_fail() || crate::stop::reached() {
            return None;
        }
        let spec_tapes = self.spec.tapes();
        let contexts = witness_contexts(local_shape, &spec_tapes, ctx, b);
        let samples = box_samples(b, 3);
        let center: V3 = std::array::from_fn(|k| b[k].mid());
        for c_pt in contexts {
            if crate::stop::reached() {
                return None;
            }
            let mut candidates: Vec<V3> = Vec::with_capacity(16);
            if inside(eval_point(local_shape, &c_pt, center)) {
                candidates.push(center);
            }
            let mut vals = Vec::new();
            eval_points(local_shape, &c_pt, &samples, &mut vals);
            let mut in_pts: Vec<(f64, V3)> = Vec::new();
            let mut out_pts: Vec<(f64, V3)> = Vec::new();
            for (&p, v) in samples.iter().zip(vals) {
                if inside(v) {
                    in_pts.push((v, p));
                } else if v.is_finite() {
                    out_pts.push((v, p));
                }
            }
            in_pts.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, p) in in_pts.iter().take(2) {
                candidates.push(*p);
                if let Some(u) = descend_to_underside(local_shape, &c_pt, *p, b[2].lo, self.tol) {
                    candidates.push(u);
                }
            }
            out_pts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let step_count = if in_pts.is_empty() { 4 } else { 2 };
            for &(_, p) in out_pts.iter().take(step_count) {
                if let Some(q) = step_into_solid(local_shape, &c_pt, p, b) {
                    candidates.push(q);
                    if let Some(u) = descend_to_underside(local_shape, &c_pt, q, b[2].lo, self.tol) {
                        candidates.push(u);
                    }
                }
            }
            for p in candidates {
                if crate::stop::reached() {
                    return None;
                }
                if let Some(w) = self.certify_witness(local_region, local_exclude, &c_pt, p) {
                    return Some(w);
                }
            }
        }
        None
    }

    fn certify_witness(&self, local_region: Option<&Tape>, local_exclude: Option<&Tape>, ctx: &Ctx, p: V3) -> Option<PrintWitness> {
        if crate::stop::reached() || !ctx.in_scope() || !p.iter().all(|x| x.is_finite()) {
            return None;
        }
        let at = p.map(I::point);
        let f_iv = eval_interval(&self.spec.shape, ctx, at, None);
        if !f_iv.all_inside() {
            return None;
        }
        if let Some(reg) = local_region
            && !eval_interval(reg, ctx, at, None).all_inside()
        {
            return None;
        }
        if let Some(ex) = local_exclude
            && !eval_interval(ex, ctx, at, None).none_inside()
        {
            return None;
        }
        let bed_iv = eval_interval(&self.spec.bed, ctx, at, None);
        let h_iv = eval_interval(&self.spec.height, ctx, at, None);
        let s_iv = eval_interval(&self.spec.slope, ctx, at, None);
        if !(bed_iv.hi.is_finite() && h_iv.lo > self.tol && s_iv.hi >= 0.0 && s_iv.hi.is_finite()) {
            return None;
        }
        if !(sub_o(I::point(p[2]), I::point(bed_iv.hi)).lo > self.tol) {
            return None;
        }
        if !certify_overhang_fail(&self.spec.shape, ctx, p, bed_iv.hi, s_iv.hi, h_iv.lo, self.tol) {
            return None;
        }
        if let Some(bq) = &self.spec.bridge {
            let [l_iv, w_iv] = bq.size_bounds(ctx, at);
            if !(l_iv.hi > 0.0 && l_iv.hi.is_finite() && w_iv.lo > 0.0 && w_iv.lo.is_finite()) {
                return None;
            }
            for direction in bq.directions(ctx, at) {
                let (dir, dir_err) = direction?;
                let reach = add_o(I::point(l_iv.hi), I::point(w_iv.lo)).hi;
                let extra = mul_o(I::point(reach), I::point(dir_err)).hi;
                let delta_eff = add_o(I::point(self.tol), I::point(extra)).hi;
                if !certify_bridge_fail(&self.spec.shape, ctx, p, bed_iv.hi, h_iv.lo, dir, l_iv.hi, w_iv.lo, delta_eff) {
                    return None;
                }
            }
        }
        Some((p, At::of(ctx), f_iv.hi))
    }
}

impl search::Question for PrintQuestion {
    type State = BoxState;
    type Witness = PrintWitness;

    fn test(&self, n: &search::Node<BoxState>) -> search::Test<BoxState, PrintWitness> {
        use search::Test::{Open, Settled};
        let Some(b) = self.clip(n.b) else { return Settled };
        let ctx = &*n.ctx;
        let narrow = |tape: &Arc<Tape>, inactive: fn(I) -> bool| {
            let mut choices = vec![BOTH; tape.len()];
            let value = eval_interval(tape, ctx, b, Some(&mut choices));
            (!inactive(value)).then(|| tape.narrowed(&choices))
        };
        let Some(local_shape) = narrow(&n.state.local_shape, I::none_inside) else { return Settled };
        let local_region = if let Some(r) = &n.state.local_region {
            let Some(r) = narrow(r, I::none_inside) else { return Settled };
            Some(r)
        } else {
            None
        };
        let local_exclude = if let Some(ex) = &n.state.local_exclude {
            let Some(ex) = narrow(ex, I::all_inside) else { return Settled };
            Some(ex)
        } else {
            None
        };
        if let Some(exact) = self.prove_box_for(&local_shape, local_region.as_deref(), local_exclude.as_ref(), ctx, b, 0) {
            if !exact {
                self.used_tol.store(true, Ordering::Relaxed);
            }
            return Settled;
        }
        let h_iv = eval_interval(&self.spec.height, ctx, b, None);
        let s_iv = eval_interval(&self.spec.slope, ctx, b, None);
        let bridge_bounds = self.spec.bridge.as_ref().map(|bq| bq.size_bounds(ctx, b));
        let still = support_envelope(b, h_iv, s_iv, bridge_bounds, self.tol).map_or([false; 3], |env| {
            let mut read = signed(&self.spec.shape, ctx, env).space_read();
            for tape in self.spec.overhang_tapes().into_iter().chain(self.spec.bridge_tapes()).chain(local_region.as_deref()).chain(local_exclude.as_deref()) {
                let r = tape.space_read();
                for k in 0..3 {
                    read[k] |= r[k];
                }
            }
            [!read[0], !read[1], false]
        });

        let spec_tapes = self.spec.tapes();
        let mut ps = Vec::new();
        let mut ts = false;
        for t_tape in &spec_tapes {
            for k in scope::splittable(t_tape, ctx, scope::PARAM_SPLITS) {
                if !ps.contains(&k) {
                    ps.push(k);
                }
            }
            ts |= scope::spans_t(t_tape, ctx);
        }
        let mut params = Vec::new();
        let mut t = 0.0;
        for &k in &ps {
            let span = ctx.p_spans.get(k).map_or(0.0, |(a, b)| b - a);
            if span > 0.0 {
                let weight = if span > 0.5 * self.tol { span * 1e6 } else { span * 0.25 };
                params.push((k, weight));
            }
        }
        if ts {
            let span = ctx.t_span.map_or(0.0, |(a, b)| b - a);
            if span > 0.0 {
                t = span * 8.0;
            }
        }
        let mut bound = 0.0;
        if self.can_fail() && h_iv.lo > self.tol && s_iv.hi.is_finite() {
            let c: V3 = std::array::from_fn(|k| b[k].mid());
            let bed_hi = eval_interval(&self.spec.bed, ctx, b, None).hi;
            let at_mid = scope::middle(ctx, ctx.t_span.is_some()).point();
            let in_mask =
                local_region.as_deref().is_none_or(|r| inside(eval_point(r, &at_mid, c))) && local_exclude.as_deref().is_none_or(|ex| !inside(eval_point(ex, &at_mid, c)));
            if c[2] - bed_hi > self.tol
                && in_mask
                && inside(eval_point(&local_shape, &at_mid, c))
                && !any_ray_looks_solid(&self.spec.shape, &at_mid, c, bed_hi, s_iv.hi, h_iv.lo, self.tol)
            {
                bound = -1.0;
            }
        }
        let space: V3 = std::array::from_fn(|k| if still[k] { 0.0 } else { 0.5 * (n.b[k].hi - n.b[k].lo) });
        Open { bound, smear: search::Smear { space, params, t, still }, state: BoxState { local_shape, local_region, local_exclude } }
    }

    fn seek(&self, n: &search::Node<BoxState>) -> Option<PrintWitness> {
        let b = self.clip(n.b)?;
        self.find_witness(&n.state.local_shape, n.state.local_region.as_deref(), n.state.local_exclude.as_deref(), &n.ctx, b)
    }
}
