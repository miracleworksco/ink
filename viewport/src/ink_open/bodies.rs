use super::catalog::{CatalogPart, Product};
use super::cells::{LONG_IN_TIME, window_specialize_tape};
use super::motion::{Unsolved, solved_on_t, with_span};
use super::{BodyInfo, OpenCtx, V, corner};
use crate::lit::looks;
use crate::scene::Instance;
use ink::eval::{Ctx, eval_interval};
use ink::interval::I;
use ink::tape::Tape;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub(super) struct Source {
    pub(super) name: String,
    pub(super) tape: Arc<Tape>,
    pub(super) timed: bool,
    pub(super) lo: V,
    pub(super) hi: V,
    pub(super) look: [f32; 6],
    pub(super) finish: looks::Finish,
    pub(super) paint: Vec<(usize, Tape)>,
    pub(super) info: BodyInfo,
}

pub(super) struct ExtractedBodies {
    pub(super) bodies: Vec<Source>,
    pub(super) placed: Vec<(u32, Option<ink::lang::Xf>)>,
    pub(super) labels: Vec<String>,
    pub(super) placed_on: Vec<Vec<String>>,
    pub(super) products: Vec<Option<Product>>,
    pub(super) undrawn: Vec<String>,
    pub(super) left_out: Vec<String>,
    /// Whether each body is whole in the kernel's window (else `Opened::windowed` names it).
    pub(super) whole: Vec<bool>,
    pub(super) finish_notes: Vec<String>,
    pub(super) unsolved: Unsolved,
    pub(super) settling: Settling,
    /// Still bodies taken to end within the kernel's window while that is proved (`Unproven`).
    pub(super) unproven: Vec<Unproven>,
    /// Which of `placed` each item is, if it is drawn.
    pub(super) at_item: Vec<Option<usize>>,
}

/// Bodies whose shapes read `t`, bounded where the span starts for a still first picture while
/// their bounds over the whole span (`body_bounds`, often seconds of proof on a turning or
/// circulating part) are found. `settle` gives each the bounds, look and finish an open that
/// never deferred them would have, before anything exact is made from them.
#[derive(Default)]
pub(super) struct Settling {
    domain: (V, V),
    bodies: Vec<Unsettled>,
}

/// A body's bounds over the span: its box, and whether it is whole in the kernel's window.
type Bounded = Option<(V, V, bool)>;

struct Unsettled {
    k: usize,
    tape: Arc<Tape>,
    grain: Option<String>,
    clear: f32,
}

impl Settling {
    pub(super) fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.bodies.len()
    }

    pub(super) fn bound(&self, cx: &OpenCtx) -> Result<Vec<Bounded>, String> {
        self.bodies.par_iter().map(|u| body_bounds(&u.tape, self.domain, true, cx)).collect()
    }

    pub(super) fn settle(&self, found: Vec<Bounded>, bodies: &mut [Source], whole: &mut [bool], cx: &OpenCtx) {
        for (u, b) in self.bodies.iter().zip(found) {
            // A sound bound over the span holds the start's material. None is a
            // kernel fault: draw the body as it starts rather than drop it.
            let Some((lo, hi, w)) = b else { continue };
            let (lo, hi) = padded(lo, hi);
            let s = &mut bodies[u.k];
            (s.lo, s.hi, whole[u.k]) = (lo, hi, w);
            if let Some(g) = u.grain.as_deref().and_then(|n| looks::Finish::grain(n, lo.map(|v| v as f32), hi.map(|v| v as f32))) {
                s.finish = looks::Finish { glow: s.finish.glow, ..g };
            }
            if let Some((_, t)) = s.paint.iter().find(|(k, _)| *k == 5) {
                s.look[5] = clear_somewhere(t, &cx.all, lo, hi).unwrap_or(u.clear);
            }
        }
    }
}

/// A body's box, padded and rounded out to the `f32`s it is drawn in.
fn padded(lo: V, hi: V) -> (V, V) {
    let pad = (0..3).map(|k| hi[k] - lo[k]).fold(0., f64::max) * 1e-5 + 1e-5;
    (lo.map(|x| ((x - pad) as f32).next_down() as f64), hi.map(|x| ((x + pad) as f32).next_up() as f64))
}

pub(super) fn windowed(bodies: &[Source], whole: &[bool]) -> Vec<String> {
    bodies.iter().zip(whole).filter(|(_, w)| !**w).map(|(b, _)| b.name.clone()).collect()
}

impl BodyInfo {
    pub(super) fn of(doc: &ink::lang::Doc, name: String, attrs: &[(String, ink::lang::Value)], densities: &mut HashMap<String, Option<f64>>) -> Self {
        use ink::lang::Value;
        let g = &doc.g;
        let body = doc.body(&name);
        let base = body.and_then(|b| b.of.as_deref()).unwrap_or(&name);
        let local = base.rsplit('.').next().unwrap_or(base);
        let def_key = match body.filter(|b| !b.params.is_empty()) {
            Some(b) => {
                let args: Vec<String> = b.params.iter().map(|(k, v)| format!("{k}={v}")).collect();
                format!("{local}({})", args.join(","))
            }
            None => local.to_owned(),
        };
        let catalog = CatalogPart::of_body(doc, body, attrs);
        let frames = body.map(|b| b.frames.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default();
        let given = attrs.iter().find(|(k, _)| k == "material").map(|(_, v)| v);
        let material = given.and_then(|v| match v {
            Value::Str(n) => Some(n.clone()),
            Value::Data(d) => d.value().get("name").and_then(|n| n.as_str()).map(str::to_string),
            _ => None,
        });
        let g_mm3 = match attrs.iter().find(|(k, _)| k == "density") {
            Some((_, Value::Field(f, _))) => g.as_const(*f),
            Some(_) => None,
            None => match given {
                Some(Value::Str(n)) => *densities.entry(n.clone()).or_insert_with(|| ink::materials::lookup(n).and_then(|m| m.get("density")?.as_f64())),
                Some(Value::Data(d)) => d.value().get("density").and_then(|d| d.as_f64()),
                _ => None,
            },
        };
        BodyInfo { name, def_key, material, density_kg_m3: g_mm3.map(|d| d * 1e6), catalog, frames, guess: None }
    }
}

/// A body's `(attr grain "brushed")` (looks::GRAINS) and `(attr glow 2)`
/// (light of its own, its colour's times): how it is shaded, never its shape.
/// Each is read alone: one written wrong is a note and is left out, and the
/// other is kept.
fn finish_of(doc: &ink::lang::Doc, attrs: &[(String, ink::lang::Value)], lo: [f32; 3], hi: [f32; 3], notes: &mut Vec<String>) -> looks::Finish {
    use ink::lang::Value;
    let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let grain = match get("grain") {
        None => Ok(looks::Finish::default()),
        Some(Value::Str(n)) => looks::Finish::grain(n, lo, hi).ok_or_else(|| format!("grain {n:?} is none of {:?}; drawn without it", looks::GRAINS)),
        Some(v) => Err(format!("grain is a {}, not one of {:?}; drawn without it", v.kind(), looks::GRAINS)),
    };
    let glow = match get("glow") {
        None => Ok(0.0),
        Some(Value::Field(n, _)) => match doc.g.as_const(*n) {
            Some(g) if (0.0..=looks::MOST_GLOW as f64).contains(&g) => Ok(g as f32),
            _ => Err(format!("glow is not a number in 0..{}; drawn without it", looks::MOST_GLOW)),
        },
        Some(v) => Err(format!("glow is a {}, not a number; drawn without it", v.kind())),
    };
    fn kept<T: Default>(r: Result<T, String>, notes: &mut Vec<String>) -> T {
        r.unwrap_or_else(|e| {
            notes.push(e);
            T::default()
        })
    }
    looks::Finish { glow: kept(glow, notes), ..kept(grain, notes) }
}

/// A transmission a field gives (`(select ... 0 .68)`: a clear shell over an opaque faceplate):
/// clear somewhere in the body's bounds, as far as its range says, puts the body with the clear
/// ones (looks.rs: 0.3 and over), whose faces the sheets pass draws region by region
/// (sheets.wgsl); never clear anywhere, it stays solid.
fn clear_somewhere(t: &Tape, ctx: &Ctx, lo: V, hi: V) -> Option<f32> {
    let r = eval_interval(t, ctx, std::array::from_fn(|a| I::new(lo[a], hi[a])), None);
    match r.hi {
        h if h >= 0.3 => Some(h.min(1.0) as f32),
        h if h.is_nan() => Some(1.0),
        _ => None,
    }
}

/// The items opening `target` shows (the file's default when `None`), and what it is: `root`,
/// `assembly NAME`, `body NAME` or the target as given.
pub fn items_for(doc: &mut ink::lang::Doc, target: Option<&str>) -> Result<(Vec<ink::lang::Item>, String), String> {
    let stop = doc.cancelled();
    items_until(doc, target, &stop)
}

#[cfg(test)]
pub(crate) fn items(doc: &mut ink::lang::Doc) -> Result<(Vec<ink::lang::Item>, String), String> {
    items_for(doc, None)
}

pub(super) fn items_until(doc: &mut ink::lang::Doc, target: Option<&str>, stop: &(dyn Fn() -> bool + Sync)) -> Result<(Vec<ink::lang::Item>, String), String> {
    if let Some(name) = target.map(str::trim).filter(|s| !s.is_empty()) {
        let items = doc.items(name)?;
        let what = if name == "root" {
            "root".into()
        } else if doc.assembly(name).is_some() {
            format!("assembly {name}")
        } else if doc.body(name).is_some() {
            format!("body {name}")
        } else {
            name.to_string()
        };
        return Ok((items, what));
    }
    if doc.body("root").is_some() || doc.assembly("root").is_some() {
        return Ok((doc.items("root")?, "root".into()));
    }
    if let Some(top) = doc.top_assemblies().first().map(|s| s.to_string()) {
        let items = doc.items(&top)?;
        return Ok((items, format!("assembly {top}")));
    }
    if !doc.bodies.is_empty() {
        return Ok((doc.default_items()?, "every body".into()));
    }
    let fields: Vec<_> = doc.defs.iter().filter_map(|(_, v)| if let ink::lang::Value::Field(f, _) = v { Some(vec![*f]) } else { None }).collect();
    let (ctx, _) = doc.pose(&[], doc.t_span.map_or(0.0, |s| s.0))?.each(doc, &fields);
    let space = |g: &ink::graph::Graph, f: ink::graph::NodeId| {
        use ink::graph::{Node, Var};
        g.reachable(&[f]).iter().any(|&n| matches!(g.nodes[n as usize], Node::Var(Var::X | Var::Y | Var::Z)))
    };
    let names: Vec<String> = doc.defs.iter().filter(|(n, v)| !n.contains('.') && matches!(v, ink::lang::Value::Field(f, _) if space(&doc.g, *f))).map(|(n, _)| n.clone()).collect();
    'field: for name in names.iter().rev() {
        if stop() {
            return Err("cancelled".into());
        }
        let items = doc.items(name)?;
        for it in &items {
            let tape = Arc::new(Tape::new(&doc.g, it.shape));
            let reach = ink::lang::reach_until(&tape, doc.domain(), &ctx, stop).ok_or("cancelled")?;
            if !reach.whole || ink::query::bounds_quick(&tape, &ctx, reach.lo, reach.hi).is_none() {
                continue 'field;
            }
        }
        return Ok((items, format!("definition {name}")));
    }
    Err(if names.is_empty() {
        "no body, assembly or field definition that reads space to draw".into()
    } else {
        format!("no bounded shape to draw: the field definitions ({}) are not bounded", names.join(", "))
    })
}

pub(super) fn reads_t_any(doc: &ink::lang::Doc, roots: &[ink::graph::NodeId]) -> bool {
    use ink::graph::{Node, Var};
    doc.g.reachable(roots).iter().any(|&n| matches!(doc.g.nodes[n as usize], Node::Var(Var::T))) || doc.solves_read(roots).iter().any(|&i| doc.solves[i].on_t)
}

pub(super) fn window_ends(t0: f64, t1: f64, mut windows: usize) -> Vec<f64> {
    if t1 <= t0 {
        return vec![t0, t1];
    }
    let span = t1 - t0;
    loop {
        let mut ends: Vec<_> = (0..windows)
            .map(|k| {
                let u = k as f64 / windows as f64;
                if span.is_finite() { t0 + u * span } else { (1.0 - u) * t0 + u * t1 }
            })
            .chain([t1])
            .collect();
        ends.dedup();
        if ends.len() == windows + 1 {
            return ends;
        }
        windows = ends.len() - 1;
    }
}

/// Sound enclosing bounds for one body over `[t0, t1]`.
///
/// Static bodies (or zero-length spans) are bounded in one pass. Deforming bodies whose shape
/// reads `t` are bounded as the union over a partition of `[t0, t1]` into continuous time
/// sub-intervals: every sub-interval is still evaluated conservatively over its full `[ta, tb]`
/// range (never point-sampled, so no geometry is dropped), preventing full-span interval
/// dependency blow-up (e.g. `trapezoid-position` or piecewise `select` over a multi-second span).
fn body_bounds(tape: &Arc<Tape>, domain: (V, V), timed: bool, cx: &OpenCtx) -> Result<Option<(V, V, bool)>, String> {
    if !spans(timed, cx) {
        return Ok(bounds_within(tape, domain, body_reach(tape, domain, &cx.all, cx)?, &cx.all));
    }
    // Stationary-envelope deforming bodies (e.g. circulating chains and belts on fixed pulleys)
    // have no full-span interval blow-up: check whether full-span `bounds_quick` stays within 5%
    // of a single sub-window's tight bounds. Probe 3 stratified sub-windows first (~40 ms in
    // parallel) so sweeping bodies (e.g. CoreXY belts) skip the expensive full-span `reach_of`
    // (`extent_in_pieces` over [t0, t1]) completely while reusing all 3 probes in the union.
    let n = cx.windows.clamp(8, 48);
    let ends = window_ends(cx.t0, cx.t1, n);
    let nw = ends.len() - 1;
    // Certify domain containment in coarse time slabs (~6 fine windows per slab) via `extent`:
    // proving a 1/8 slab stays inside `domain` takes ~0.12 s and covers 6 fine windows at once,
    // avoiding 48 redundant `reach_of` calls (~10 s on CoreXY belts) while falling back to
    // exact per-window `reach_of` on any slab that returns Unbounded/Stopped or extends outside
    // `domain` beyond rounding.
    #[derive(Clone, Copy)]
    enum SlabReach {
        Empty,
        Within(V, V),
        Fallback,
    }
    let slab_size = (nw / 8).max(1);
    let n_slabs = nw.div_ceil(slab_size);
    let slab_of = |w: usize| w / slab_size;
    // A window's own tape, its formulas of t worked out once: a routed cable following a slider
    // is five times as much t as space, asked again at every box (34 s of a 36 s open).
    let in_window = |sub: &Ctx| window_specialize_tape(tape, sub);
    let long = tape.len() > LONG_IN_TIME;
    let diag = |lo: V, hi: V| ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    let extent = |tape: &Arc<Tape>, ctx: &Ctx| ink::stop::until(&|| cx.stopped(), |limit| ink::query::extent_with_limit(tape, ctx, domain, limit));
    let prove_slab = |s: usize| -> Result<SlabReach, String> {
        cx.check()?;
        let a = s * slab_size;
        let b = (a + slab_size).min(nw);
        if b - a <= 1 {
            return Ok(SlabReach::Fallback);
        }
        let sub = with_span(&cx.ctx0, ends[a], ends[b]);
        // None of a long formula: a slab moves it too far to bound, where a window does not.
        let own = in_window(&sub);
        if own.is_none() && long {
            return Ok(SlabReach::Fallback);
        }
        Ok(match extent(own.as_ref().unwrap_or(tape), &sub) {
            ink::query::Extent::Empty => SlabReach::Empty,
            ink::query::Extent::Bounded(rlo, rhi) => {
                let (wlo, whi) = domain;
                let near_domain = (0..3).all(|k| {
                    let tol = 1e-9 * (whi[k] - wlo[k]).abs().max(1.0);
                    rlo[k] >= wlo[k] - tol && rhi[k] <= whi[k] + tol
                });
                if !near_domain {
                    SlabReach::Fallback
                } else if (0..3).any(|k| rlo[k] < wlo[k] || rhi[k] > whi[k]) {
                    SlabReach::Within(rlo, rhi)
                } else {
                    SlabReach::Within(wlo, whi)
                }
            }
            ink::query::Extent::Unbounded | ink::query::Extent::Stopped => SlabReach::Fallback,
        })
    };
    type WindowEval = (bool, (V, V), Option<(V, V)>);
    let eval_window_with = |w: usize, slab: SlabReach| -> Result<WindowEval, String> {
        cx.check()?;
        let sub = with_span(&cx.ctx0, ends[w], ends[w + 1]);
        let own = if matches!(slab, SlabReach::Empty) { None } else { in_window(&sub) };
        let tape = own.as_ref().unwrap_or(tape);
        match slab {
            SlabReach::Empty => Ok((true, domain, None)),
            SlabReach::Within(rlo, rhi) => {
                let b = ink::query::bounds_quick(tape, &sub, rlo, rhi).map(|(lo, hi, _)| (lo, hi));
                Ok((true, (rlo, rhi), b))
            }
            SlabReach::Fallback => {
                // As wide as the search began, to one of its cells: a long formula skips the slab
                // that would have narrowed it, so it is found again within what was found.
                let narrower = |mut b: (V, V)| {
                    for _ in 0..if long { 4 } else { 0 } {
                        let was = diag(b.0, b.1);
                        let Some((lo, hi, _)) = ink::query::bounds_quick(tape, &sub, b.0, b.1) else { break };
                        b = (lo, hi);
                        if diag(lo, hi) > 0.8 * was {
                            break;
                        }
                    }
                    b
                };
                let reach = body_reach(tape, domain, &sub, cx)?;
                let b = ink::query::bounds_quick(tape, &sub, reach.lo, reach.hi).map(|(lo, hi, _)| narrower((lo, hi)));
                Ok((reach.whole, (reach.lo, reach.hi), b))
            }
        }
    };
    let w_mid = nw / 2;
    let w_q = nw / 4;
    let (s0, s_mid, s_q) = (slab_of(0), slab_of(w_mid), slab_of(w_q));
    let ((r_s0, r_smid), r_sq) = rayon::join(
        || rayon::join(|| prove_slab(s0), || if s_mid != s0 { Some(prove_slab(s_mid)) } else { None }),
        || if s_q != s0 && s_q != s_mid { Some(prove_slab(s_q)) } else { None },
    );
    let slab_s0 = r_s0?;
    let slab_smid = r_smid.transpose()?.unwrap_or(slab_s0);
    let slab_sq = r_sq.transpose()?.unwrap_or(if s_q == s0 { slab_s0 } else { slab_smid });
    let ((p0, p_mid), p_q) = rayon::join(
        || rayon::join(|| eval_window_with(0, slab_s0), || if w_mid != 0 { Some(eval_window_with(w_mid, slab_smid)) } else { None }),
        || if w_q != 0 && w_q != w_mid { Some(eval_window_with(w_q, slab_sq)) } else { None },
    );
    let (whole0, (reach0_lo, reach0_hi), b0) = p0?;
    let p_mid = p_mid.transpose()?;
    let p_q = p_q.transpose()?;
    let stationary_candidate = match b0 {
        Some((lo0, hi0)) => [&p_mid, &p_q]
            .into_iter()
            .flatten()
            .all(|(_, _, bm)| bm.is_some_and(|(lom, him)| (0..3).all(|k| (hi0[k].max(him[k]) - lo0[k].min(lom[k])) <= (hi0[k] - lo0[k]) * 1.05 + 1.0))),
        None => [&p_mid, &p_q].into_iter().flatten().all(|(_, _, bm)| bm.is_none()),
    };
    // Quick 6-slab exterior test over `[t0, t1]` (<0.1 ms): if interval arithmetic over the full
    // time span blows up outside the probed AABB (e.g. CoreXY belts sweeping inside fixed frame
    // pulleys), skip full-span `extent` (which otherwise burns 75+ CPU-s failing up to 8192 boxes)
    // and go straight to the parallel sub-window union below.
    let full_span_tight = stationary_candidate
        && match b0 {
            Some((lo0, hi0)) if whole0 => {
                let (dlo, dhi) = domain;
                let pad: V = std::array::from_fn(|k| (hi0[k] - lo0[k]) * 0.05 + 2.0);
                let ilo: V = std::array::from_fn(|k| (lo0[k] - pad[k]).max(dlo[k]));
                let ihi: V = std::array::from_fn(|k| (hi0[k] + pad[k]).min(dhi[k]));
                let mut clear = true;
                for axis in 0..3 {
                    for side in 0..2 {
                        let (slo, shi) = if side == 0 { (dlo[axis], ilo[axis]) } else { (ihi[axis], dhi[axis]) };
                        if shi <= slo {
                            continue;
                        }
                        let mut bx = [I::new(dlo[0], dhi[0]), I::new(dlo[1], dhi[1]), I::new(dlo[2], dhi[2])];
                        bx[axis] = I::new(slo, shi);
                        if eval_interval(tape, &cx.all, bx, None).lo <= 0.0 {
                            clear = false;
                            break;
                        }
                    }
                    if !clear {
                        break;
                    }
                }
                clear
            }
            None => eval_interval(tape, &cx.all, [I::new(domain.0[0], domain.1[0]), I::new(domain.0[1], domain.1[1]), I::new(domain.0[2], domain.1[2])], None).lo > 0.0,
            _ => false,
        };
    if full_span_tight {
        let reach_all = match extent(tape, &cx.all) {
            ink::query::Extent::Empty => return Ok(None),
            ink::query::Extent::Bounded(lo, hi) if (0..3).any(|k| lo[k] < domain.0[k] || hi[k] > domain.1[k]) => Some((lo, hi)),
            ink::query::Extent::Bounded(..) => Some(domain),
            ink::query::Extent::Unbounded | ink::query::Extent::Stopped => None,
        };
        if let Some((rlo, rhi)) = reach_all
            && diag(rlo, rhi) <= diag(reach0_lo, reach0_hi) * 1.25 + 1.0
        {
            let b_all = ink::query::bounds_quick(tape, &cx.all, rlo, rhi).map(|(lo, hi, _)| (lo, hi));
            if let (Some((alo, ahi)), Some((blo, bhi))) = (b_all, b0) {
                let tight = (0..3).all(|k| (ahi[k] - alo[k]) <= (bhi[k] - blo[k]) * 1.05 + 1.0);
                if tight {
                    return Ok(Some((alo, ahi, true)));
                }
            } else if b_all.is_none() {
                return Ok(None);
            }
        }
    }
    let slabs: Vec<SlabReach> = (0..n_slabs)
        .into_par_iter()
        .map(|s| {
            if s == s0 {
                Ok(slab_s0)
            } else if s == s_mid {
                Ok(slab_smid)
            } else if s == s_q {
                Ok(slab_sq)
            } else {
                prove_slab(s)
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    let rest: Vec<(bool, Option<(V, V)>)> = (0..nw)
        .into_par_iter()
        .filter(|&w| w != 0 && w != w_mid && w != w_q)
        .map(|w| {
            let (whole, _, b) = eval_window_with(w, slabs[slab_of(w)])?;
            Ok((whole, b))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let mut whole = true;
    let mut any = false;
    let probed = [Some((whole0, b0)), p_mid.map(|(w, _, b)| (w, b)), p_q.map(|(w, _, b)| (w, b))];
    for (pw, bounds) in probed.into_iter().flatten().chain(rest) {
        whole &= pw;
        if let Some((plo, phi)) = bounds {
            any = true;
            for k in 0..3 {
                lo[k] = lo[k].min(plo[k]);
                hi[k] = hi[k].max(phi[k]);
            }
        }
    }
    Ok(any.then_some((lo, hi, whole)))
}

/// An open that waits for the proof itself, including when a worker could not be started.
fn body_reach(tape: &Arc<Tape>, window: (V, V), ctx: &Ctx, cx: &OpenCtx) -> Result<ink::lang::Reach, String> {
    if cx.cancel.is_none() {
        return Ok(ink::lang::reach_of(tape, window, ctx));
    }
    ink::lang::reach_until(tape, window, ctx, &|| cx.stopped()).ok_or_else(|| "cancelled".into())
}

/// A still body's bounds, given how far it may reach: found in the kernel's window where nothing of
/// it lies past that, however far its proof had to allow for, so they are the same before the proof
/// (`Unproven`) and after.
fn bounds_within(tape: &Arc<Tape>, (wlo, whi): (V, V), reach: ink::lang::Reach, ctx: &Ctx) -> Bounded {
    let within = |lo: V, hi: V| ink::query::bounds_quick(tape, ctx, lo, hi).map(|(lo, hi, _)| (lo, hi, reach.whole));
    let far = within(reach.lo, reach.hi)?;
    let past = (0..3).any(|a| far.0[a] < wlo[a] || far.1[a] > whi[a]);
    if past || (reach.lo, reach.hi) == (wlo, whi) { Some(far) } else { within(wlo, whi).or(Some(far)) }
}

/// A body, by its index, taken to end within the kernel's window; and the proof on its way.
pub(super) struct Unproven {
    pub(super) k: usize,
    tape: Arc<Tape>,
    window: (V, V),
    /// On its way, or not begun.
    proof: Option<std::sync::mpsc::Receiver<ink::lang::Reach>>,
    found: std::cell::OnceCell<ink::lang::Reach>,
}

/// When a still body is proved to end within the kernel's window. One whose proof is not at hand is taken
/// to (`ExtractedBodies::unproven`).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Prove {
    /// Before anything is made of it.
    Now,
    /// Beside the rest, waited for no longer than `PROOF`.
    Beside,
    /// Once a first picture is up (`Unproven::begin`): it has every thread to itself. One that is kept is read back now.
    After,
    /// By the open that follows: a first picture has every thread to itself.
    Later,
}

impl Unproven {
    /// The proofs not begun of these, on their way from now, a few at a time: as many threads as a printer has parts, all
    /// at once, held up whatever else the program was to answer. None is begun once nobody waits for it.
    pub(super) fn begin(all: &mut [Unproven], cx: &OpenCtx, cancelled: impl Fn() -> bool + Clone + Send + Sync + 'static) {
        let mut waiting = Vec::new();
        let mut asked = std::collections::VecDeque::new();
        for u in all.iter_mut().filter(|u| u.proof.is_none() && u.found.get().is_none()) {
            let (tx, rx) = std::sync::mpsc::channel();
            asked.push_back((u.tape.clone(), u.window, tx));
            waiting.push((u, rx));
        }
        if asked.is_empty() {
            return;
        }
        let hands = rayon::current_num_threads().div_ceil(4).min(asked.len());
        let (asked, ctx) = (Arc::new(std::sync::Mutex::new(asked)), Arc::new(cx.all.clone()));
        let hand = |_: &usize| {
            let (asked, ctx, stop) = (asked.clone(), ctx.clone(), cancelled.clone());
            let prove = move || {
                crate::load::give_way();
                let next = || asked.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                while let Some((tape, window, tx)) = next().filter(|_| !stop()) {
                    // (Whoever waits for one that panicked is told so by its end of the channel.)
                    let reach = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ink::lang::reach_until(&tape, window, &ctx, &stop)));
                    if let Ok(Some(reach)) = reach {
                        _ = tx.send(reach);
                    }
                }
            };
            std::thread::Builder::new().name("ink-open-reach".into()).stack_size(16 << 20).spawn(prove).is_ok()
        };
        // With no thread to be had, leave these for `settle` to prove itself.
        if (0..hands).filter(hand).count() > 0 {
            for (u, rx) in waiting {
                u.proof = Some(rx);
            }
        }
    }

    /// Waits for the proof till `by`: whether it is there.
    pub(super) fn wait(&self, by: std::time::Instant, cx: &OpenCtx) -> Result<bool, String> {
        while let (None, Some(proof)) = (self.found.get(), &self.proof) {
            let left = by.saturating_duration_since(std::time::Instant::now());
            match proof.recv_timeout(left.min(std::time::Duration::from_millis(50))) {
                Ok(r) => _ = self.found.set(r),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if left.is_zero() => return Ok(false),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => cx.check()?,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    cx.check()?;
                    return Err("how far a body reaches could not be proved".into());
                }
            }
        }
        Ok(true)
    }

    /// Waits for the proofs, on no thread they have work for (rayon's). Then says of each body whether it is whole in the box
    /// it was given, or none where it goes past that and is to be opened again (the proof is kept).
    pub(super) fn settle(all: &[Unproven], bodies: &[Source], cx: &OpenCtx) -> Result<Vec<(usize, Option<bool>)>, String> {
        let mut proved = Vec::with_capacity(all.len());
        for u in all {
            while !u.wait(std::time::Instant::now() + std::time::Duration::from_secs(1), cx).map_err(|e| format!("{}: {e}", bodies[u.k].name))? {}
            let reach = match u.found.get() {
                Some(&reach) => reach,
                None => body_reach(&u.tape, u.window, &cx.all, cx)?,
            };
            proved.push((u.k, &u.tape, u.window, reach));
        }
        let whole = |(k, tape, window, reach): (usize, &Arc<Tape>, _, _)| {
            let found = bounds_within(tape, window, reach, &cx.all).map(|(lo, hi, whole)| (padded(lo, hi), whole));
            (k, found.filter(|(at, _)| *at == (bodies[k].lo, bodies[k].hi)).map(|(_, whole)| whole))
        };
        Ok(proved.into_par_iter().map(whole).collect())
    }
}

/// A shorter formula than this is proved as it is bounded.
const LONG: usize = 500;

/// As near the window's side as this (mm), a body is taken to reach it.
const EDGE: f64 = 0.01;

/// How long an open waits for its still bodies' proofs that they are bounded.
const PROOF: std::time::Duration = std::time::Duration::from_millis(50);

/// No proof is at hand in time, kept or not: as on a machine too slow or too busy to read one back within `PROOF`.
#[cfg(test)]
pub(super) static PROVE_LATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn prove_late() -> bool {
    #[cfg(test)]
    return PROVE_LATE.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(test))]
    false
}

/// Prove how far a still body reaches on a thread of its own, once bounded in the window.
/// What the two share is worked out once by whichever comes first, and one that gives way holds
/// the other up (a printer's bodies took 0.45 s to bound beside their proofs, 0.13 s before them).
fn proving(tape: &Arc<Tape>, domain: (V, V), ctx: &Ctx, stop: impl Fn() -> bool + Sync + Send + 'static) -> Option<std::sync::mpsc::Receiver<ink::lang::Reach>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (tape, ctx) = (tape.clone(), ctx.clone());
    std::thread::Builder::new()
        .name("ink-open-reach".into())
        .stack_size(16 << 20)
        .spawn(move || {
            crate::load::give_way();
            if let Some(reach) = ink::lang::reach_until(&tape, domain, &ctx, &stop) {
                _ = tx.send(reach);
            }
        })
        .ok()?;
    Some(rx)
}

fn spans(timed: bool, cx: &OpenCtx) -> bool {
    timed && cx.t1 > cx.t0 && cx.t0.is_finite() && cx.t1.is_finite()
}

/// `defer`: bound the bodies whose shapes read `t` where the span starts, and leave their bounds
/// over it to `Settling`.
#[allow(clippy::too_many_arguments)]
pub(super) fn extract_bodies(
    doc: &mut ink::lang::Doc,
    path: &Path,
    items: Vec<ink::lang::Item>,
    mut item_products: Vec<Option<Product>>,
    window_ends: &[f64],
    defer: bool,
    prove: Prove,
    cx: &OpenCtx,
) -> Result<ExtractedBodies, String> {
    let mut moments: Option<Vec<(f64, Ctx)>> = None;
    let mut unsolved = Unsolved::given(&cx.o.params);
    // Each body once, in the order the items first name it: its shape solved on t (the doc's to
    // change, so one at a time), then its tape and bounds all at once, then its looks in order (so
    // its index, and the palette's colour it takes, are the order's).
    let mut first_of: HashMap<String, usize> = HashMap::new();
    let mut named: Vec<(usize, ink::graph::NodeId)> = Vec::new();
    let item_body: Vec<usize> = items
        .iter()
        .enumerate()
        .map(|(n, it)| {
            let key = it.instance.as_ref().map_or_else(|| format!("item:{}", it.label), |(n, _)| n.clone());
            *first_of.entry(key).or_insert_with(|| {
                named.push((n, solved_on_t(doc, it.shape, &mut moments, &cx.ctx0, window_ends, &mut unsolved)));
                named.len() - 1
            })
        })
        .collect();
    cx.check()?;
    let timed: Vec<bool> = named.iter().map(|&(_, shape)| reads_t_any(doc, &[shape])).collect();
    let (g, domain) = (&doc.g, doc.domain());
    let stop = cx.stop_proofs(doc);
    let mut bounded = named
        .par_iter()
        .zip(&timed)
        .map(|(&(_, shape), &is_timed)| {
            cx.check()?;
            let tape = Arc::new(Tape::new(g, shape));
            // A box for the first picture: what is in the kernel's window where the span starts,
            // unproven past it (proving a turned part's reach takes seconds, even at one instant).
            // With nothing there, the span decides whether it is drawn at all, as an open that
            // never deferred.
            if defer
                && spans(is_timed, cx)
                && let Some((lo, hi, _)) = ink::query::bounds_quick(&tape, &cx.ctx0, domain.0, domain.1)
            {
                return Ok((tape, Some((lo, hi, true)), true, None));
            }
            // (A proof that is kept is read back however long that takes: it is no search.)
            if matches!(prove, Prove::Beside | Prove::After)
                && !spans(is_timed, cx)
                && tape.len() >= LONG
                && !prove_late()
                && let Some(reach) = ink::lang::reach_kept(&tape, domain, &cx.all)
            {
                let b = bounds_within(&tape, domain, reach, &cx.all);
                return Ok((tape, b, false, None));
            }
            if prove != Prove::Now
                && !spans(is_timed, cx)
                && tape.len() >= LONG
                && let Some((lo, hi, _)) = ink::query::bounds_quick(&tape, &cx.all, domain.0, domain.1)
                // (An app shows no body cut at the window's side, where it likely goes on: that is proved first.)
                && !(defer && (0..3).any(|a| lo[a] <= domain.0[a] + EDGE || hi[a] >= domain.1[a] - EDGE))
            {
                let proof = if prove == Prove::Beside { proving(&tape, domain, &cx.all, stop.clone()).map(Some) } else { Some(None) };
                if let Some(proof) = proof {
                    return Ok((tape, Some((lo, hi, true)), false, Some(proof)));
                }
            }
            let b = body_bounds(&tape, domain, is_timed, cx)?;
            Ok((tape, b, false, None))
        })
        .collect::<Result<Vec<_>, String>>()?;
    // Those proved in a moment are bounded by that. Waited for here: a proof has work for the threads above.
    let by = std::time::Instant::now() + PROOF;
    let mut soon = Vec::new();
    for (n, (tape, .., proof)) in bounded.iter_mut().enumerate().filter(|_| !prove_late()) {
        let reach = proof.as_ref().and_then(|p| p.as_ref()?.recv_timeout(by.saturating_duration_since(std::time::Instant::now())).ok());
        if let Some(reach) = reach {
            *proof = None;
            soon.push((n, tape.clone(), reach));
        }
    }
    let soon: Vec<(usize, Bounded)> = soon.into_par_iter().map(|(n, tape, reach)| (n, bounds_within(&tape, domain, reach, &cx.all))).collect();
    soon.into_iter().for_each(|(n, b)| bounded[n].1 = b);
    let mut finish_notes: Vec<String> = Vec::new();
    let mut densities = HashMap::new();
    let mut bodies: Vec<Source> = Vec::new();
    let mut body_of: Vec<Option<u32>> = Vec::with_capacity(named.len());
    let mut painted: Vec<Vec<(usize, ink::graph::NodeId)>> = Vec::new();
    let mut left_out = Vec::new();
    let mut whole_of = Vec::new();
    let mut settling = Settling { domain, bodies: Vec::new() };
    let mut unproven = Vec::new();
    for ((&(n, _), (tape, b, deferred, proof)), timed) in named.iter().zip(bounded).zip(timed) {
        let it = &items[n];
        let key = it.instance.as_ref().map_or_else(|| format!("item:{}", it.label), |(n, _)| n.clone());
        let Some((lo, hi, whole)) = b else {
            left_out.push(format!("{key}: nothing of it in the kernel's window"));
            body_of.push(None);
            continue;
        };
        whole_of.push(whole);
        let ch = ink::lang::look::Look::of(&it.attrs).channels();
        let palette = ink::lang::look::PALETTE[bodies.len() % 12];
        let mut look = [palette[0], palette[1], palette[2], ink::lang::look::METALLIC, ink::lang::look::ROUGHNESS, ink::lang::look::TRANSMISSION];
        let mut paint = Vec::new();
        for (k, ch_node) in ch.into_iter().enumerate() {
            if let Some(n) = ch_node {
                let n = solved_on_t(doc, n, &mut moments, &cx.ctx0, window_ends, &mut unsolved);
                let n = cx.sweep.as_ref().map_or(n, |s| s.root(doc, n));
                match doc.g.as_const(n) {
                    Some(c) => look[k] = c.clamp(0.0, 1.0) as f32,
                    None => paint.push((k, n)),
                }
            }
        }
        let (lo, hi) = padded(lo, hi);
        let mut wrong = Vec::new();
        let finish = finish_of(doc, &it.attrs, lo.map(|v| v as f32), hi.map(|v| v as f32), &mut wrong);
        finish_notes.extend(wrong.into_iter().map(|e| format!("{key}: {e}")));
        let info = BodyInfo::of(doc, it.instance.as_ref().map_or_else(|| it.label.clone(), |(n, _)| super::pieces::whole_name(n).to_string()), &it.attrs, &mut densities);
        if deferred {
            let grain = match it.attrs.iter().find(|(k, _)| k == "grain") {
                Some((_, ink::lang::Value::Str(n))) => Some(n.clone()),
                _ => None,
            };
            settling.bodies.push(Unsettled { k: bodies.len(), tape: tape.clone(), grain, clear: look[5] });
        }
        unproven.extend(proof.map(|proof| Unproven { k: bodies.len(), tape: tape.clone(), window: domain, proof, found: Default::default() }));
        body_of.push(Some(bodies.len() as u32));
        painted.push(paint);
        bodies.push(Source { name: key, tape, timed, lo, hi, look, finish, paint: Vec::new(), info });
    }
    let g = &doc.g;
    bodies.par_iter_mut().zip(painted).for_each(|(b, p)| {
        b.paint = p.into_iter().map(|(k, n)| (k, Tape::new(g, n))).collect();
        if let Some((_, t)) = b.paint.iter().find(|(k, _)| *k == 5) {
            b.look[5] = clear_somewhere(t, &cx.all, b.lo, b.hi).unwrap_or(b.look[5]);
        }
    });
    let mut placed: Vec<(u32, Option<ink::lang::Xf>)> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut placed_on: Vec<Vec<String>> = Vec::new();
    let mut products: Vec<Option<Product>> = Vec::new();
    let mut undrawn: Vec<String> = Vec::new();
    let mut at_item = Vec::with_capacity(items.len());
    for (n, it) in items.iter().enumerate() {
        at_item.push(body_of[item_body[n]].map(|_| placed.len()));
        match body_of[item_body[n]] {
            Some(b) => {
                placed.push((b, it.instance.as_ref().map(|(_, x)| *x)));
                labels.push(it.label.clone());
                placed_on.push(super::on_of(it));
                products.push(item_products[n].take());
            }
            None => undrawn.push(it.label.clone()),
        }
    }
    let mut missing: HashMap<&str, Vec<String>> = HashMap::new();
    for (it, p) in items.iter().zip(&item_products) {
        if let Some(p) = p {
            missing.entry(p.id.as_str()).or_default().push(it.label.clone());
        }
    }
    for p in products.iter_mut().flatten() {
        if let Some(m) = missing.get(p.id.as_str()) {
            p.undrawn.clone_from(m);
        }
    }
    if placed.is_empty() {
        return Err(format!("{}: nothing bounded to draw ({})", path.display(), left_out.join("; ")));
    }
    cx.phase.mark("bodies");
    Ok(ExtractedBodies { bodies, placed, labels, placed_on, products, undrawn, left_out, whole: whole_of, finish_notes, unsolved, settling, unproven, at_item })
}

pub(super) fn scene_bounds(instances: &[Instance], bodies: &[Source]) -> (V, V) {
    let mut scene_lo = [f64::INFINITY; 3];
    let mut scene_hi = [f64::NEG_INFINITY; 3];
    for i in instances {
        let b = &bodies[i.body as usize];
        for k in 0..8 {
            let q = corner(b.lo, b.hi, k);
            for j in 0..3 {
                let x = (0..3).map(|k| i.xf[j * 4 + k] as f64 * q[k]).sum::<f64>() + i.xf[j * 4 + 3] as f64;
                if x.is_finite() {
                    scene_lo[j] = scene_lo[j].min(x);
                    scene_hi[j] = scene_hi[j].max(x);
                }
            }
        }
    }
    (scene_lo, scene_hi)
}

pub(super) fn dummy_tape() -> Arc<Tape> {
    let mut g = ink::graph::Graph::new();
    let z = g.constant(0.0);
    Arc::new(Tape::new(&g, z))
}
