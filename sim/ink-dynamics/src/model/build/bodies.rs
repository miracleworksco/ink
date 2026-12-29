use super::super::bodies::{path_numbers, strip, strip_cut, weigh};
use super::super::kinematics::placement;
use super::super::sampling::Tracker;
use super::super::spin::{about_axis, core_error, known_round, own_round_in, project_measure, radial_shift_error, spin, spun, turning};
use super::super::{Body, FLOAT, Group, M3, MadeRound, Model, ROUNDING, Sets, SpinCentre, Turn, V3};
use super::AlongCache;
use super::paths::{left_out, own_published_mass, published_reach, reads_t_besides};
use ink_carried::Carried;
use ink_core::graph::{NodeId, Var};
use ink_core::v3::{dot, norm};
use ink_lang::view::ModelView;
use ink_lang::{Doc, InkError, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Whether a body is written to gain or lose mass as it moves: a published mass spread over a shape that moves does not,
/// though its density changes.
pub(super) fn mass_changes(v: &ModelView, env: &AlongCache, attrs: &[(String, Value)], rho: NodeId) -> bool {
    let given = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v);
    match given("mass") {
        Some(Value::Field(m, _)) => env.changes(&v.doc.g, *m),
        Some(_) => false,
        None => published_reach(v, rho).is_none() && env.changes(&v.doc.g, rho),
    }
}

pub(super) struct MovingItem<'a> {
    pub(super) it: &'a ink_lang::Item,
    pub(super) xf: ink_lang::Xf,
    pub(super) who: String,
    pub(super) entries: Vec<NodeId>,
    pub(super) deforms: bool,
    pub(super) carried: Option<Carried>,
    pub(super) along: Vec<usize>,
    pub(super) rho: Option<(NodeId, String)>,
    pub(super) of: Vec<usize>,
}

pub(super) struct CompiledBodies {
    pub(super) without_inertia: Vec<String>,
    pub(super) unverified: Vec<(String, Vec<usize>)>,
    pub(super) body_labels: Vec<String>,
    pub(super) strip_labels: Vec<String>,
    pub(super) strip_ends: Vec<Vec<[[NodeId; 3]; 2]>>,
    pub(super) deforming: Vec<(String, Vec<usize>, Option<f64>)>,
}

type WeighKey = (NodeId, Option<NodeId>, bool);
type WeighResult = Result<Option<ink_kernel::query::Measured>, ink_kernel::stop::Stopped>;

/// Reuse the tight integration boxes for wire moment arms. The search
/// region alone may reach far past a short lever.
fn batch_weigh(v: &mut ModelView, to_weigh: &[WeighKey]) -> (HashMap<WeighKey, WeighResult>, HashMap<NodeId, [V3; 2]>) {
    if to_weigh.len() <= 1 && !v.doc.assemblies.iter().any(|a| !a.wirings.is_empty()) {
        return (HashMap::new(), HashMap::new());
    }
    use rayon::prelude::*;
    let shapes: Vec<NodeId> = to_weigh.iter().map(|&(s, _, _)| s).collect();
    v.reach_all(&shapes);
    let limit = ink_kernel::stop::Limit::current();
    let mut jobs: Vec<_> = to_weigh
        .iter()
        .filter_map(|&(shape, rho, inertia)| {
            let r = v.reach(shape);
            if r.stopped || !r.whole {
                return None;
            }
            let t = Arc::new(ink_core::tape::Tape::new(&v.doc.g, shape));
            let rt = rho.map(|f| ink_core::tape::Tape::new(&v.doc.g, f));
            Some(((shape, rho, inertia), r, t, rt))
        })
        .collect();
    // Longest Processing Time First: launch largest CSG tapes first to minimize parallel tail latency.
    jobs.sort_by_key(|a| std::cmp::Reverse(a.2.code.len()));
    let ctx = &v.ctx;
    let (preweighed, boxes): (HashMap<_, _>, Vec<_>) = jobs
        .into_par_iter()
        .map(|(key, r, t, rt)| {
            let accuracy = ink_kernel::query::ACCURACY;
            let until = if key.2 { ink_kernel::query::Until::Moments(accuracy) } else { ink_kernel::query::Until::Accuracy(accuracy) };
            let bounds = ink_kernel::query::bounds_with_limit(&t, ctx, r.lo, r.hi, limit);
            let boxed = bounds.as_ref().ok().copied().flatten().map(|(lo, hi, _)| (key.0, [lo, hi]));
            let res = bounds.map(|b| b.map(|(lo, hi, _)| ink_lang::materials::weighed(&t, rt.as_ref(), ctx, lo, hi, until)));
            let res = if limit.reached() { Err(ink_kernel::stop::Stopped) } else { res };
            ((key, res), boxed)
        })
        .collect();
    (preweighed, boxes.into_iter().flatten().collect())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_bodies(
    v: &mut ModelView,
    items: &[ink_lang::Item],
    moving: Vec<MovingItem<'_>>,
    check_only: bool,
    env: &AlongCache,
    passed: &HashSet<NodeId>,
    t_clean: &mut HashSet<NodeId>,
    claimed: bool,
    coupling: &mut Sets,
    tracker: &mut Tracker,
    read: &mut super::Inputs,
    read_carried: &mut Vec<NodeId>,
    model: &mut Model,
) -> Result<CompiledBodies, InkError> {
    let mut unverified = Vec::new();
    let mut without_inertia = Vec::new();
    let mut turns: Vec<Arc<Turn>> = Vec::new();
    let (mut body_labels, mut strip_labels): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut strip_ends: Vec<Vec<[[NodeId; 3]; 2]>> = Vec::new();
    let changes_fn = |g: &ink_core::graph::Graph, n: NodeId| env.changes(g, n);
    let turning = if check_only { Vec::new() } else { turning(v, items, &changes_fn, &env.eps, &env.solved) };
    let mut deforming: Vec<(String, Vec<usize>, Option<f64>)> = Vec::new();
    // Validate densities in original body order, discover spinning own_round parts, then batch-weigh all unique shapes in parallel.
    let mut strip_cuts: Vec<Option<(f64, NodeId, NodeId)>> = Vec::with_capacity(moving.len());
    let mut pre_spins: Vec<Option<super::super::spin::Spin>> = Vec::with_capacity(moving.len());
    let mut to_weigh: Vec<WeighKey> = Vec::new();
    let mut seen_key: HashSet<WeighKey> = HashSet::new();
    let mut seen_near: HashSet<(NodeId, Option<NodeId>, usize)> = HashSet::new();
    for item in &moving {
        if let Some((rho, _)) = &item.rho {
            if v.doc.states() && env.changes(&v.doc.g, *rho) || item.carried.is_some() && mass_changes(v, env, &item.it.attrs, *rho) {
                return Err(InkError::msg(format!(
                    "{}: its mass or density changes with t or with a coordinate that moves, and a body's mass and inertia are measured once and held \
                     through the motion: give it one, and what it gains or loses as a body of its own or a load",
                    item.who
                )));
            }
            v.want(&[*rho])?;
        }
        if let Some(c) = &item.carried {
            let (rho, _) = item.rho.as_ref().expect("a density");
            let (length, cut, density) = strip_cut(v, c, *rho);
            strip_cuts.push(Some((length, cut, density)));
            pre_spins.push(None);
            let key = (cut, Some(density), true);
            if !check_only && seen_key.insert(key) {
                to_weigh.push(key);
            }
        } else {
            strip_cuts.push(None);
            if item.deforms {
                pre_spins.push(None);
                if let Some((rho, _)) = &item.rho {
                    let key = (item.it.shape, Some(*rho), false);
                    if seen_key.insert(key) {
                        to_weigh.push(key);
                    }
                }
            } else if check_only {
                pre_spins.push(None);
            } else {
                let (rho, _) = item.rho.as_ref().expect("a density");
                let key = (item.it.shape, Some(*rho), true);
                if seen_key.insert(key) {
                    to_weigh.push(key);
                }
                let sp = spin(v, item.it, Some(*rho), &changes_fn, &turning, &env.eps, &env.solved);
                if let Some(ref s) = sp
                    && !s.round
                    && let Some(axis_k) = (0..3).find(|&k| (s.axis.1[k].abs() - 1.0).abs() <= ROUNDING)
                    && !v.doc.g.depends_on(*rho, |x| matches!(x, Var::X | Var::Y | Var::Z))
                    && seen_near.insert((item.it.shape, Some(*rho), axis_k))
                    && let Some(near) =
                        ink_core::symmetry::nearly_about(&mut v.doc.g, item.it.shape, axis_k, s.axis.0).filter(|n| n.symmetry.slack == 0.0 || n.added.is_some() || n.cut.is_some())
                    && matches!(near.symmetry.order, ink_core::symmetry::Order::Every | ink_core::symmetry::Order::Of(2..))
                {
                    for part in [near.added, near.cut].into_iter().flatten() {
                        let pkey = (part, Some(*rho), true);
                        if seen_key.insert(pkey) {
                            to_weigh.push(pkey);
                        }
                    }
                }
                pre_spins.push(sp);
            }
        }
    }
    if check_only {
        let shapes: Vec<_> = moving.iter().zip(&strip_cuts).filter_map(|(m, cut)| cut.map(|(_, f, _)| f).or_else(|| (!m.deforms).then_some(m.it.shape))).collect();
        v.reach_all(&shapes);
    }
    let (preweighed, boxes) = batch_weigh(v, &to_weigh);
    type OwnRoundKey = (NodeId, Option<NodeId>, usize, [u64; 2]);
    type OwnRoundVal = Option<(V3, M3, f64, f64, bool, bool, V3, V3)>;
    let mut own_round_cache: HashMap<OwnRoundKey, OwnRoundVal> = HashMap::new();
    for ((item, strip_cut_info), pre_spin) in moving.into_iter().zip(strip_cuts).zip(pre_spins) {
        let MovingItem { it, xf, who, entries, deforms, carried, along, rho, of } = item;
        let attrs = &it.attrs;
        let rho_node = rho.as_ref().map(|r| r.0);
        // The force needs moments. Missing mass and omitted deformation only
        // need the same region proof and coupling, including for a carried cut.
        if check_only && (carried.is_some() || !deforms) {
            coupling.join(&along);
            let shape = strip_cut_info.map_or(it.shape, |(_, cut, _)| cut);
            let limit = ink_kernel::stop::Limit::current();
            let present = *v.per_body("moment region", shape, &[], None, |v| v.moment_region(shape).map(|b| b.is_some()));
            let present = if limit.reached() { Err(ink_kernel::stop::Stopped) } else { present };
            if carried.is_some() {
                if !present.map_err(|_| InkError::time_limit(format!("measuring the carried profile of {who}")))? {
                    return Err(InkError::msg(format!("{who}: its carried profile is not proven bounded, so its mass is not measured")));
                }
            } else {
                if !present.map_err(|_| InkError::time_limit(format!("measuring the inertia of {who}")))? {
                    return Err(InkError::msg(format!("{who}: not proven bounded, so its mass is not measured")));
                }
                if !v.whole(it.shape) && !along.is_empty() {
                    return Err(InkError::msg(format!("{who} ({}): not proven bounded, so its mass is measured over the window alone", it.label)));
                }
            }
            continue;
        }
        if let Some(c) = carried {
            let (rho, what) = rho.expect("a density");
            coupling.join(&along);
            read.add(&along, path_numbers(&c).into_iter().chain([c.profile, c.length, rho]).chain(entries.iter().copied()));
            let (length, cut, density) = strip_cut_info.expect("a carried profile");
            let measured = preweighed.get(&(cut, Some(density), true)).cloned().unwrap_or_else(|| weigh(v, cut, Some(density), true));
            let Some(m) = measured.map_err(|_| InkError::time_limit(format!("measuring the carried profile of {who}")))? else {
                return Err(InkError::msg(format!("{who}: its carried profile is not proven bounded, so its mass is not measured")));
            };
            let mass_per_mm = if length > 0.0 { m.sums[0] / length } else { 0.0 };
            let (mut strip, ends) = strip(v, &it.label, &c, &xf, mass_per_mm, &along, &env.eps, of, tracker);
            strip.err = match published_reach(v, rho).unwrap_or(0.0) {
                _ if length <= 0.0 => 0.0,
                reach if reach.is_finite() => (m.error(0) * (1.0 + reach) + m.sums[0].abs() * reach) / length,
                _ => {
                    unverified.push((it.label.clone(), along.clone()));
                    f64::INFINITY
                }
            };
            model.measured += 1;
            model.published += usize::from(what.starts_with("published mass"));
            model.res = (model.res.0.min(m.res), model.res.1.max(m.res));
            if let Some(why) = m.unsettled() {
                model.unsettled.push(format!("{}: {why}", it.label));
            }
            model.carried.push((it.label.clone(), m.sums[0]));
            model.strips.push(strip);
            strip_ends.push(ends);
            strip_labels.push(it.label.clone());
            continue;
        }
        if deforms {
            let mut reads = env.along_of(&v.doc, it.shape);
            reads.extend(rho_node.iter().flat_map(|&r| env.along_of(&v.doc, r)));
            reads.extend(along);
            coupling.join(&reads);
            let mass = match rho {
                Some((rho, _)) => {
                    let m = match preweighed.get(&(it.shape, Some(rho), false)) {
                        Some(res) => res.clone(),
                        None => weigh(v, it.shape, Some(rho), false),
                    };
                    m.map_err(|_| InkError::time_limit(format!("measuring the mass of {who}")))?.map(|m| m.sums[0])
                }
                None => None,
            };
            for &r in of.iter().filter(|_| mass != Some(0.0)) {
                model.reactions[r].leaves_out.push(left_out(&it.label, mass));
            }
            model.deforming.push((it.label.clone(), mass));
            deforming.push((it.label.clone(), reads, mass));
            continue;
        }
        let (rho, what) = rho.expect("a density");
        coupling.join(&along);
        let found = match preweighed.get(&(it.shape, Some(rho), true)) {
            Some(res) => res.clone(),
            None => weigh(v, it.shape, Some(rho), true),
        }
        .map_err(|_| InkError::time_limit(format!("measuring the inertia of {who}")))?;
        let j = attrs.iter().find_map(|(k, v)| match v {
            Value::Field(f, _) if k == "spin-inertia" => Some(*f),
            _ => None,
        });
        let inputs = [it.shape, rho].into_iter().chain(entries.iter().copied()).chain(j);
        let unsettled = if along.is_empty() {
            read_carried.extend(inputs);
            &mut model.unsettled_carried
        } else {
            read.add(&along, inputs);
            &mut model.unsettled
        };
        let reach = v.reach(it.shape);
        reach.check_stopped(&it.label)?;
        let Some(m) = found else { return Err(InkError::msg(format!("{who}: not proven bounded, so its mass is not measured"))) };
        if !reach.whole {
            if !along.is_empty() {
                return Err(InkError::msg(format!("{who} ({}): not proven bounded, so its mass is measured over the window alone", it.label)));
            }
            for &r in &of {
                model.reactions[r].unbounded.push(it.label.clone());
            }
            continue;
        }
        model.measured += 1;
        model.published += usize::from(what.starts_with("published mass"));
        model.res = (model.res.0.min(m.res), model.res.1.max(m.res));
        if let Some(why) = m.unsettled() {
            unsettled.push(format!("{}: {why}", it.label));
        }
        let own = own_published_mass(v, it, attrs, rho).filter(|_| m.sums[0] > 0.0);
        let to = own.map_or(1.0, |mass| mass / m.sums[0]);
        let moments = ink_kernel::rigid::Moments { about: m.about, m: std::array::from_fn(|j| to * m.sums[j]) };
        let error = |j: usize| to * m.error(j);
        let Some(p) = ink_kernel::rigid::mass_props(&moments) else {
            // A mass accounted for by the parent can still leave a long lever.
            without_inertia.push(it.label.clone());
            continue;
        };
        // Own published mass: e0 / (s0 - e0) = c / (1 - c), so 1 + common = 1 / (1 - c).
        let (first, common) = match own {
            Some(_) => {
                let (e0, s0) = (m.error(0), m.sums[0].abs());
                (1, if e0 < s0 { e0 / (s0 - e0) } else { f64::INFINITY })
            }
            None => (0, published_reach(v, rho).unwrap_or(0.0)),
        };
        if own.is_none() && !common.is_finite() {
            unverified.push((it.label.clone(), along.clone()));
        }
        let not_known = || vec![(f64::INFINITY, [0.0; 3], [[0.0; 3]; 3])];
        let change = |s: &ink_kernel::rigid::Moments| -> Option<(f64, V3, M3)> {
            let q = ink_kernel::rigid::mass_props(s)?;
            Some((q.mass - p.mass, std::array::from_fn(|k| q.center[k] - p.center[k]), std::array::from_fn(|r| std::array::from_fn(|c| q.inertia[r][c] - p.inertia[r][c]))))
        };
        let mut measure: Vec<(f64, V3, M3)> = match common.is_finite() {
            true => (first..10)
                .filter_map(|j| {
                    let e = error(j) * (1.0 + common);
                    if !e.is_finite() {
                        return Some(not_known()[0]);
                    }
                    let mut s = moments;
                    s.m[j] += e;
                    change(&s).filter(|_| e > 0.0)
                })
                .collect(),
            false => not_known(),
        };
        if common > 0.0 && common.is_finite() {
            let mut s = moments;
            s.m[first..].iter_mut().for_each(|x| *x *= 1.0 + common);
            measure.extend(change(&s));
        }
        let factor = if common.is_finite() { 1.0 + common } else { f64::INFINITY };
        let moved = |k: std::ops::Range<usize>| k.map(|j| (error(j) * factor).powi(2)).sum::<f64>().sqrt();
        let off = norm(std::array::from_fn(|k| p.center[k] - m.about[k]));
        let known = [moved(1..4), moved(4..10) + 2.0 * off * moved(1..4)];
        let spin = pre_spin;
        let serves: Vec<usize> = if along.is_empty() { of.clone() } else { Vec::new() };
        let track = along.is_empty().then_some(claimed);
        let mut unknown = [0.0; 2];
        let mut every = true;
        let mut exact_sym_axis: Option<V3> = None;
        let mut com_keep_axis: Option<V3> = None;
        let mut measure_pivot: Option<V3> = None;
        let dm_err = if first == 0 { error(0) * factor } else { 0.0 };
        let (center, mut inertia, round, measure_center) = match &spin {
            Some(s) if s.round => {
                let (c, i) = about_axis(p.mass, p.center, &p.inertia, s.axis);
                (c, i, [true; 2], p.center)
            }
            Some(s)
                if let Some((c, i, first, second, all, sym, sym_line, sym_at)) = ({
                    let axis_k = (0..3).find(|&k| (s.axis.1[k].abs() - 1.0).abs() <= ROUNDING);
                    match axis_k {
                        None => Ok(None),
                        Some(k) => {
                            let key = (it.shape, rho_node, k, [1, 2].map(|j| s.axis.0[(k + j) % 3].to_bits()));
                            if let Some(cached) = own_round_cache.get(&key) {
                                Ok(*cached)
                            } else {
                                match own_round_in(v, it.shape, rho_node, &m, s.axis, &preweighed) {
                                    Ok(res) => {
                                        own_round_cache.insert(key, res);
                                        Ok(res)
                                    }
                                    Err(e) => Err(e),
                                }
                            }
                        }
                    }
                })
                .map_err(|_| InkError::time_limit(format!("measuring the spinning parts of {who}")))?
                .map(|(c, i, f, g, all, sym, sym_line, sym_at)| (c, i.map(|r| r.map(|x| to * x)), to * f, to * g, all, sym, sym_line, sym_at))
                .filter(|o| o.2 <= known[0]) =>
            {
                // The parts are added back at their estimates, known only to what they leave unknown: a departure
                // from round within that is their measure's error too, no imbalance, as for a body measured whole.
                // Recenter the uncertainty radius by the snapped departure (`E + |h|`) so the band about zero
                // still encloses `[h - E, h + E]`.
                let share = if common.is_finite() { common } else { 0.0 };
                let along = known[0] + (dm_err + share * p.mass) * dot(std::array::from_fn(|k| sym_at[k] - m.about[k]), s.axis.1).abs();
                let of_core = core_error(p.mass, c, &i, sym_at, s.axis, [dm_err, share, along]);
                let (c_proj, i, made, snapped) = known_round(p.mass, c, &i, s.axis, [first, second]);
                // When the entire body has exact symmetry (`sym`: no added/cut parts and zero
                // symmetry slack about coordinate axis `sym_line`), `first == 0` and `second == 0`, `known_round`
                // snaps nothing (`made == [false, false]`, `c_proj == c`), and `measure` is projected strictly
                // onto `sym_line` (preserving any axial COM error even if `s.axis` is slightly tilted).
                let (first_u, second_u) = if sym {
                    (0.0, 0.0)
                } else {
                    let first_u = ink_core::interval::add_up(first, snapped[0]);
                    let shift_h = if made[0] { ink_core::interval::add_up(known[0], first) } else { known[0] };
                    let second_u = ink_core::interval::add_up(ink_core::interval::add_up(second, snapped[1]), radial_shift_error(c, m.about, s.axis, made[0], shift_h, dm_err));
                    (ink_core::interval::add_up(first_u, of_core[0]), ink_core::interval::add_up(second_u, of_core[1]))
                };
                unknown = [first_u, second_u];
                if unknown != [0.0; 2] {
                    model.made_round.push(MadeRound { body: it.label.clone(), first: first_u, second: second_u });
                }
                every = all;
                exact_sym_axis = sym.then_some(sym_line);
                // When the center was not snapped onto `s.axis`, keep the axial COM perturbation along the
                // core symmetry axis `sym_line` so a core mass error about an axially offset `m.about` retains
                // its `|dm| * |z_core - z_about| * sin(tilt)` transverse component in `Model::departure`.
                com_keep_axis = (!sym && !made[0]).then_some(sym_line);
                // For exact-symmetry bodies `c_proj` IS the true CM on the symmetry axis (even if
                // axially shifted along a tilted axis); for bodies with asymmetric parts `sym_at` is
                // the projected core CM on `(near.at, e_k)` (preserving any axial shift along a tilted
                // axis without double-counting core mass error against asymmetric hole offset).
                measure_pivot = Some(if sym { c_proj } else { sym_at });
                if first_u > 0.0 && p.mass > 0.0 {
                    model.spin_centres.push(SpinCentre { body: it.label.clone(), within: first_u / p.mass, of: of.clone() });
                }
                (c_proj, i, [true; 2], c)
            }
            Some(s) => {
                let (c, i, made, snapped) = known_round(p.mass, p.center, &p.inertia, s.axis, known);
                let u0 = if made[0] { ink_core::interval::add_up(known[0], snapped[0]) } else { 0.0 };
                let mut u1 = if made[1] { ink_core::interval::add_up(known[1], snapped[1]) } else { 0.0 };
                if made[1] {
                    u1 = ink_core::interval::add_up(u1, radial_shift_error(p.center, m.about, s.axis, made[0], known[0], dm_err));
                }
                let within_h = if made[0] { u0 } else { known[0] };
                if within_h > 0.0 && p.mass > 0.0 {
                    model.spin_centres.push(SpinCentre { body: it.label.clone(), within: within_h / p.mass, of: of.clone() });
                }
                unknown = [u0, u1];
                if made != [false; 2] {
                    model.made_round.push(MadeRound { body: it.label.clone(), first: unknown[0], second: unknown[1] });
                }
                measure_pivot = (!made[0]).then_some(p.center);
                (c, i, made, p.center)
            }
            None => (p.center, p.inertia, [false; 2], p.center),
        };
        if let Some(s) = spin.as_ref().filter(|_| round != [false; 2]) {
            let (proj_axis, exact_sym) = match exact_sym_axis {
                Some(sym_u) => ((measure_center, sym_u), true),
                None => (s.axis, false),
            };
            for d in measure.iter_mut().filter(|d| d.0.is_finite()) {
                let kept_com = com_keep_axis.map(|ax| {
                    let along = dot(d.1, ax);
                    ax.map(|x| x * along)
                });
                project_measure(p.mass, measure_center, center, proj_axis, round, every, exact_sym, d);
                if let Some(dc) = kept_com {
                    d.1 = dc;
                }
            }
        }
        if let Some(j) = j {
            let j = v.doc.scalar(j, &v.ctx);
            // Its mass at its centre has m r^2 of it alone: less is no part's (a moment about its own centre, most often).
            let off = (p.center[0].hypot(p.center[1]) - known[0] / p.mass).max(0.0);
            let least = p.mass * off * off;
            if least > j {
                return Err(InkError::msg(format!(
                    "{who}: its spin-inertia is {} g mm2 about its own z axis, where its {} g centred {} mm off it have {} g mm2 or more. State the moment about that axis (one about its own centre plus m r^2), or leave spin-inertia out and it is measured from the shape",
                    ink_lang::claims::sig(j),
                    ink_lang::claims::sig(p.mass),
                    ink_lang::claims::sig(off),
                    ink_lang::claims::sig(least)
                )));
            }
            spun(p.mass, &center, &mut inertia, j);
            model.spin_inertia.push(it.label.clone());
        }
        let d = &mut v.doc;
        let turn = spin.as_ref().map(|s| match turns.iter().find(|t| t.link == s.link) {
            Some(t) => t.clone(),
            None => {
                turns.push(Arc::new(Turn::of(d, s, &env.eps)));
                turns[turns.len() - 1].clone()
            }
        });
        let group = spin.as_ref().zip(turn.as_ref()).filter(|(s, _)| !s.round).map(|(_, turn)| match model.groups.iter().position(|gr| gr.turn.link == turn.link) {
            Some(k) => k,
            None => {
                model.groups.push(Group { turn: turn.clone(), members: Vec::new(), effort: !along.is_empty() });
                model.groups.len() - 1
            }
        });
        if let (Some(k), Some(s)) = (group, &spin) {
            model.groups[k].members.push((it.label.clone(), model.bodies.len(), s.within.0, s.within.1));
        }
        let mut views = vec![match &spin {
            Some(s) => (s.rest.to_vec(), Some((s.angle, s.radians)), None),
            None => (entries.clone(), None, None),
        }];
        if group.is_some() {
            views.push((entries.clone(), None, group));
        }
        // A cable chain's links are one thing, named as that.
        let links = attrs.iter().any(|(k, x)| matches!(x, Value::Data(d) if k == "drive" && d.value()["member"] == "cable-chain"));
        tracker.of = Some(it.label.rsplit_once('/').filter(|_| links).map_or_else(|| it.label.clone(), |(chain, _)| format!("the cable chain {chain}")));
        for (placed, angle, group) in views.iter().filter(|_| track != Some(false)) {
            let acc: Vec<NodeId> = placed[9..]
                .iter()
                .map(|&e| {
                    let de = d.derivative(e, Var::T);
                    d.derivative(de, Var::T)
                })
                .collect();
            tracker.add(d, &placed[..9], Some(1.0), *group, &serves);
            tracker.rates(d, &acc, *group, &serves);
            if let Some((a, _)) = angle.filter(|&(a, _)| reads_t_besides(d, a, passed, t_clean)) {
                let w = d.derivative(a, Var::T);
                let wd = d.derivative(w, Var::T);
                tracker.rates(d, &[w], *group, &serves);
                tracker.rates(d, &[wd], *group, &serves);
            }
            for &k in &along {
                let along_k = |d: &mut Doc, ns: &[NodeId]| -> Vec<NodeId> { ns.iter().map(|&e| d.derivative(e, Var::Param(env.eps[k]))).collect() };
                let mut rotation = along_k(d, placed);
                let translation = rotation.split_off(9);
                if let Some((a, radians)) = *angle {
                    let rad = d.g.constant(radians);
                    rotation.extend(along_k(d, &[a]).into_iter().map(|da| d.g.mul(rad, da)));
                }
                tracker.partial(d, [&rotation, &translation], *group, &serves);
            }
        }
        tracker.of = None;
        model.bodies.push(Body {
            label: it.label.clone(),
            mass: p.mass,
            center,
            inertia,
            at: placement(d, &entries, &along, &env.eps),
            spin: group.zip(spin.as_ref()).map(|(k, s)| (k, s.axis)),
            // Only where its placement is its link's frame spun to within the floats themselves.
            rest: turn.zip(spin.as_ref()).filter(|(_, s)| s.slack <= FLOAT).map(|(turn, s)| (turn, s.within.0, s.within.1)),
            unknown,
            measure_pivot,
            measure,
            reach: boxes.get(&it.shape).copied().unwrap_or([reach.lo, reach.hi]),
            of,
            apart: false,
            released: Vec::new(),
        });
        body_labels.push(it.label.clone());
    }
    Ok(CompiledBodies { without_inertia, unverified, body_labels, strip_labels, strip_ends, deforming })
}
