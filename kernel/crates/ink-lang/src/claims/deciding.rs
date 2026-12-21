use super::*;

/// Whether the claim holds at the witness `at` in the numbers as written (`Doc::exact_value_at`), though their floats
/// fail it there. Unknown where they are not all exact fractions: the floats' answer stands.
fn met_as_written(v: &ModelView, f: ink_core::graph::NodeId, c: Comparison, at: &ink_kernel::scope::At) -> bool {
    use ink_core::exact::Ratio;
    let mut params = v.ctx.params.clone();
    at.params.iter().for_each(|&(k, x)| params[k as usize] = x);
    let ranged: Vec<u32> = at.params.iter().map(|p| p.0).collect();
    let exact = |n| v.doc.exact_value_at(n, &params, &ranged);
    let limit = v.doc.value_bounds.get(&(f, c.bound.to_bits())).map_or_else(|| Ratio::of_f64(c.bound), |&n| exact(n));
    let apart = exact(f).zip(limit).and_then(|(a, b)| a.minus(b));
    !at.params.is_empty() && apart.is_some_and(|d| point_status(Comparison { bound: 0.0, ..c }, d.n as f64 / d.d as f64) == Status::Holds)
}

/// Why a claim on `f` over the ranged params bounds nothing: it reads a derivative along a param (`Graph::along_param`)
/// of a value that may jump within them, where a select's branches part or a floor steps.
fn jumping(v: &ModelView, f: ink_core::graph::NodeId) -> Option<String> {
    use ink_core::graph::{ALONG_PARAM, Node, UnOp};
    let g = &v.doc.g;
    let jump = g.reachable(&[f]).into_iter().find_map(|n| {
        let Node::Deriv(_, of, ALONG_PARAM) = g.nodes[n as usize] else { return None };
        // No jump recorded is no jump only where every rate is bounded too: a switch two params set is not located.
        let (_, blur, parted) = ink_core::eval::eval_interval_scope_blur_jump(&Tape::new(g, of), &v.ctx, [I::point(0.0); 3], None);
        let steps = |n: &u32| {
            let over = matches!(g.nodes[*n as usize], Node::Un(UnOp::Floor, _)).then(|| ink_core::eval::eval_interval_scope(&Tape::new(g, *n), &v.ctx, [I::point(0.0); 3], None));
            over.is_some_and(|i| !(i.lo == i.hi))
        };
        if blur.iter().any(|b| !b.1.is_finite()) || g.reachable(&[of]).iter().any(steps) { Some(f64::INFINITY) } else { (!(parted == 0.0)).then_some(parted) }
    })?;
    let by = if jump.is_finite() { format!(" by up to {}", format!("{jump:.6}").trim_end_matches('0').trim_end_matches('.')) } else { String::new() };
    Some(format!(
        "it bounds a derivative along a param of a value that may jump{by} within the ranged params (a select's branches parting, or a floor stepping): \
         the derivative is each branch's own slope and says nothing of the jump. Claim the value itself over the range, or range the params clear of the switch"
    ))
}

pub(crate) fn decide(v: &mut ModelView, claim: Claim, opts: ClaimOptions) -> Result<Check, InkError> {
    let limit = ink_kernel::stop::Limit::current();
    let res = opts.res;
    let roots = v.doc.claim_roots(&claim);
    let tol = claim_accuracy(v, &claim, opts.accuracy);
    let value = match claim {
        Claim::Value(f, _, bound) => Some((f, bound)),
        _ => None,
    };
    if let Some(c) = estimated(v, &claim, &roots, tol, opts) {
        return Ok(Check { ranged: v.ranged_reads(&roots), ..c });
    }
    let jumps = match claim {
        Claim::Value(f, ..) if !v.ranged_reads(&[f]).is_empty() => jumping(v, f),
        _ => None,
    };
    let mut c = match claim {
        Claim::Empty(f) => shallow(v, f, tol, res),
        Claim::Print(p) => check_print(v, &p, res, tol),
        Claim::Range(f, _) => Check { held: None, ..shallow(v, f, tol, res) },
        Claim::Clearance(a, b, d) => apart(v, a, b, d, res, tol),
        Claim::Disjoint(a, b) => apart(v, a, b, 0.0, res, tol),
        Claim::Subset(a, b) => {
            let f = subset_field(&mut v.doc.g, a, b);
            shallow_except(v, f, Some((a, b)), tol, res)
        }
        Claim::Touches(a, b) => touches(v, a, b, tol, res),
        Claim::Point { f, at, inside } => point(v, f, at, inside),
        Claim::Integral { parts, frames, cmp, bound } => {
            let c = Comparison { cmp, bound, tol };
            let parts: Vec<Part> = parts.iter().enumerate().map(|(k, (s, gs))| (*s, gs.iter().map(|&g| Some(g)).collect(), frames.get(k).copied().flatten())).collect();
            let each = |i: &[f64]| -> Vec<Status> { i.iter().map(|&x| point_status(c, x)).collect() };
            let (s, sampled) = estimate_scope(v, &parts, res, |i| all_of(each(i).into_iter()));
            let integrals: Vec<(f64, Status)> = s.sums.iter().copied().zip(each(&s.sums)).collect();
            let sampled_scope = sampled.is_some();
            let bounds = s.bounds.filter(|_| !sampled_scope);
            let c = checked(s.status, Evidence::Integral { integrals, bounds, res: s.res, sampled });
            Check { unbounded: !s.whole, ..if sampled_scope { c.estimate() } else { c } }
        }
        Claim::Mean { parts, frames, cmp, bound } => mean(v, &parts, &frames, Comparison { cmp, bound, tol }, res),
        Claim::Metric { metric, cmp, value: bound, excluding } => {
            if !v.ranged_reads(&roots).is_empty() {
                let names = &v.doc.params;
                let num = |x: f64| (x * 1e9).round() / 1e9;
                let read: Vec<String> = v.ranged_reads(&roots).iter().map(|&(k, (a, b))| format!("{} ({}..{})", names[k as usize].name, num(a), num(b))).collect();
                let e = InkError {
                    hint: Some(at_one_value(v, &roots)),
                    ..InkError::msg(format!("a package's metric is solved at one value of each param, but this form reads ranged {}. No solve covers the range", read.join(", ")))
                };
                checked(Status::Unknown, Evidence::Unsolved(e))
            } else if let Some(reach) = metric.shape.map(|f| v.reach(f)).filter(|r| !r.whole) {
                if reach.stopped {
                    return Ok(checked(Status::Unknown, Evidence::Stopped));
                }
                Check { unbounded: true, ..checked(Status::Unknown, Evidence::Unexamined) }
            } else {
                let (tol, accuracy) = if metric.shape.is_some() && v.doc.registry.shape_accuracy(metric.metric) { (0.0, Some(tol)) } else { (tol, None) };
                metric_claim(v, &metric, Comparison { cmp, bound, tol }, if metric.shape.is_some() { res } else { None }, accuracy, &excluding)?
            }
        }
        Claim::Value(f, cmp, bound) if v.doc.g.real_value(f).is_some_and(|e| e.band.lo.is_finite() && e.band.hi.is_finite()) && v.ranged_reads(&[f]).is_empty() => {
            let (g, x) = (&v.doc.g, v.doc.g.constant_value(f).expect("a constant"));
            let (a, b) = (
                g.real_value(f).expect("a constant"),
                v.doc
                    .value_bounds
                    .get(&(f, bound.to_bits()))
                    .and_then(|&n| g.real_value(n))
                    .filter(|e| e.band.lo.is_finite() && e.band.hi.is_finite())
                    .unwrap_or(ink_core::exact::Exact { ratio: ink_core::exact::Ratio::of_f64(bound), band: I::point(bound) }),
            );
            let c = Comparison { cmp, bound: 0.0, tol };
            let status = match a.ratio.zip(b.ratio).and_then(|(p, q)| p.minus(q)) {
                Some(d) => point_status(c, d.n.signum() as f64),
                None => {
                    let d = ink_core::interval::bin(ink_core::graph::BinOp::Sub, a.band, b.band).0;
                    if c.holds_on(d) {
                        Status::Holds
                    } else if c.fails_on(d) {
                        Status::Fails
                    } else {
                        Status::Unknown
                    }
                }
            };
            Check { note: (status == Status::Unknown).then_some(BOUNDS_ACROSS), ..checked(status, Evidence::Value(x)) }
        }
        Claim::Value(f, cmp, bound) if v.ranged_reads(&[f]).is_empty() => {
            let x = v.doc.scalar(f, &v.ctx);
            let c = Comparison { cmp, bound, tol };
            let exact = |n: ink_core::graph::NodeId| v.doc.exact_value(n, &v.ctx.params);
            let limit = v.doc.value_bounds.get(&(f, bound.to_bits())).map_or_else(|| ink_core::exact::Ratio::of_f64(bound), |&n| exact(n));
            if let Some(d) = exact(f).zip(limit).and_then(|(a, b)| a.minus(b)) {
                checked(point_status(Comparison { cmp, bound: 0.0, tol }, d.n as f64 / d.d as f64), Evidence::Value(x))
            } else {
                let ctx = v.doc.params_read(&[f]).into_iter().fold(v.ctx.clone(), |c, k| c.with_band(k as u32, (v.ctx.params[k], v.ctx.params[k])));
                let tape = Tape::new(&v.doc.g, f);
                let iv = ink_core::eval::eval_interval_scope(&tape, &ctx, [I::point(0.0); 3], None);
                let value = if iv.contains(x) { x } else { iv.mid() };
                if c.holds_on(iv) {
                    checked(Status::Holds, Evidence::Value(value))
                } else if c.fails_on(iv) {
                    checked(Status::Fails, Evidence::Value(value))
                } else if v.doc.g.value_depends_on(f, |n| n == Var::T) && point_status(c, x) == Status::Holds {
                    Check { accuracy: None, ..checked(Status::Holds, Evidence::Value(x)) }
                } else {
                    // Read at one moment, a value that reads t is open for that, not for its bounds.
                    let widened = !v.doc.g.value_depends_on(f, |n| n == Var::T);
                    Check { note: widened.then_some(BOUNDS_ACROSS), ..checked(Status::Unknown, Evidence::Value(value)) }
                }
            }
        }
        // A derivative along a param is each branch's slope: where what it is of may jump within the ranged params
        // (an 80 mm step reads 0 either side), no bound on it says the value moves smoothly, and none is given.
        Claim::Value(..) if jumps.is_some() => checked(Status::Unknown, Evidence::Unproven(jumps.expect("found"))),
        Claim::Value(f, cmp, bound) => {
            let value = v.doc.ranged_value(f, &v.ctx);
            let (tape, c, options) = (Tape::new(&v.doc.g, value), Comparison { cmp, bound, tol }, v.proof_options(res, 0.0));
            // What cancels across the whole scope is shown at once: only what is left is searched in pieces.
            let mut result = match crate::motion::value_range(v, value).filter(|&whole| c.holds_on(whole)) {
                Some(whole) => ValueSpan::proven((whole.lo, whole.hi), 1, 0),
                None => ranged::value_span(&tape, &v.ctx, [0.0; 3], c, &options),
            };
            // A witness fails as its numbers are written, not as their floats round: 54.05 + 1 - 50.15 - 4.5 is 0.4, and its
            // floats' 0.3999999999999986 no violation of >= 0.4. Where the written numbers meet the bound the claim sits on
            // its limit there, and a violation is looked for either side of it.
            if let Some((at, x)) = result.witness.clone().filter(|w| met_as_written(v, f, c, &w.0)) {
                let (k, w) = at.params[0];
                let (lo, hi) = v.ctx.p_spans.get(k).expect("a witness's param is ranged");
                let beside = [(lo, w), (w, hi)].map(|side| ranged::value_span(&tape, &v.ctx.with_param(k, side), [0.0; 3], c, &options));
                let real = beside.into_iter().find(|side| side.witness.as_ref().is_some_and(|w| !met_as_written(v, f, c, &w.0)));
                result = match real {
                    Some(side) => ValueSpan { range: result.range, ..side },
                    None => ValueSpan { status: ranged::Status::Unknown, witness: None, witness_bounds: None, on_limit: Some((at, x)), ..result },
                };
            } else if result.status == ranged::Status::Unknown && value != f {
                // An outward bound can straddle the limit without producing a
                // witness. Keep the rounding diagnostic for the original centre.
                let centre = ink_kernel::scope::middle(&v.ctx, true);
                let at = ink_kernel::scope::At::of(&centre);
                let x = v.doc.scalar(f, &centre);
                if c.fails_on(I::point(x)) && met_as_written(v, f, c, &at) {
                    result.on_limit = Some((at, x));
                }
            }
            checked(Status::of(result.status), Evidence::ValueSpan(result))
        }
        Claim::Overlaps(a, b) => {
            let f = v.doc.g.max(a, b);
            let options = v.proof_options(res, tol);
            let (p, whole) = v.prove_with(f, &options);
            let apart = p.exact();
            let mut c = in_window(Status::of(p.status()), whole, Evidence::Overlaps(p, None));
            c.status = match c.status {
                Status::Fails => Status::Holds,
                Status::Holds if apart => Status::Fails,
                _ => Status::Unknown,
            };
            if c.status == Status::Unknown
                && whole
                && tol > 0.0
                && let (Some(i), Some(ea), Some(eb)) = (v.bounds(f), v.bounds(a), v.bounds(b))
                && let side = (0..3).map(|k| i.1[k].min(ea.1[k]).min(eb.1[k]) - i.0[k].max(ea.0[k]).max(eb.0[k])).fold(f64::INFINITY, f64::min)
                && side < 2.0 * tol
                && let Evidence::Overlaps(_, thin) = &mut c.evidence
            {
                *thin = Some(side.max(0.0));
            }
            if c.status == Status::Holds
                && !v.ranged_reads(&[a, b]).is_empty()
                && let Evidence::Overlaps(Proof { verdict: query::Verdict::Disproven { witness, .. }, .. }, _) = &c.evidence
            {
                let r = v.reach(f);
                let covered = query::overlaps_everywhere(&v.clipped(f), &v.ctx, r.lo, r.hi, *witness, &options, &|| limit.reached());
                if limit.reached() {
                    c = checked(Status::Unknown, Evidence::Stopped);
                } else if !covered {
                    c.status = Status::Unknown;
                    c.note = Some("overlap found at the reported values. The search could not confirm enough shared material across the full parameter range");
                }
            }
            c
        }
    };
    if c.unbounded && limit.reached() {
        c = checked(Status::Unknown, Evidence::Stopped);
    }
    if c.status == Status::Unknown
        && matches!(c.evidence, Evidence::Value(_) | Evidence::ValueSpan(_))
        && let Some((f, bound)) = value
        && let Some(why) = crate::validity::undecided_value(&v.doc, &v.ctx, f, bound)
    {
        c = Check { accuracy: None, ..checked(Status::Unknown, Evidence::Outside(why)) };
    }
    c.ranged = v.ranged_reads(&roots);
    c.accuracy = c.accuracy.map(|_| tol);
    Ok(c)
}

/// Why a value read at one point (no ranged param, no t) stays undecided: its bounds, not its float, reach across the limit.
/// Said where nothing says more of the value (asking.rs: a claim against an enclosed threshold says what the value is).
pub(super) const BOUNDS_ACROSS: &str = "the value shown is its float, and its proven bounds reach across the limit: it sits on the limit to rounding, or the bounds have \
                             widened through an iterated solve or a difference quotient, which carry each step's rounding where the float cancels it. State \
                             the solved number by its digits, and write what the design never varies as a (def NAME ...), not a (param NAME ...)";

pub(crate) fn error_bands(v: &ModelView, roots: &[u32]) -> (Vec<(usize, f64)>, Vec<String>) {
    let mut band: Vec<(usize, f64)> = Vec::new();
    let solves = v.doc.solves_read(roots);
    for &i in &solves {
        let s = &v.doc.solves[i];
        let Some(p) = v.doc.ext[s.ext].form.provider(&v.doc) else { continue };
        if let Some(w) = p.error(&v.ctx.params, v.ctx.t) {
            band.extend(s.owns.iter().copied().zip(w));
        }
    }
    let read = v.doc.params_read(roots);
    let finite: Vec<(u32, (f64, f64))> = band
        .iter()
        .filter(|b| b.1.is_finite() && v.ctx.p_spans.get(b.0 as u32).is_none())
        .map(|&(k, w)| {
            let b = add_o(I::point(v.ctx.params[k]), I::new(-w, w));
            (k as u32, (b.lo, b.hi))
        })
        .collect();
    let over_bands = Ctx { p_spans: v.ctx.p_spans.clone().with_derived(&finite), ..v.ctx.clone() };
    let unbounded = |k: usize| band.iter().any(|b| b.0 == k && !b.1.is_finite());
    let mut crossed: Vec<String> = Vec::new();
    let through: std::collections::HashSet<usize> = solves
        .iter()
        .filter(|&&i| match v.doc.guard_over(i, &over_bands) {
            Some(Ok(())) => v.doc.solves[i].reads.iter().any(|&k| unbounded(k)),
            Some(Err(why)) => {
                crossed.push(why);
                true
            }
            None => true,
        })
        .flat_map(|&i| v.doc.solves[i].reads.iter().copied())
        .collect();
    let band = band
        .into_iter()
        .filter(|b| b.1 != 0.0)
        .filter_map(|b| match (read.contains(&b.0), through.contains(&b.0)) {
            (true, false) => Some(b),
            (_, true) => Some((b.0, f64::INFINITY)),
            (false, false) => None,
        })
        .collect();
    (band, crossed)
}

fn allowances(v: &ModelView, roots: &[u32]) -> impl Iterator<Item = (usize, f64)> {
    let read = v.doc.params_read(roots);
    v.doc.allowances.iter().copied().filter(move |a| a.1 != 0.0 && read.contains(&a.0))
}

/// The params these roots read within a band their claim has yet to range
/// (`estimated`), each with its half-width: an allowance on the shape built, or a
/// solve's error (infinite where its guard is not shown over the band). Until
/// the claim ranges it none is the one number it is written as, so nothing
/// worked out from that number (a rewrite, a symmetry) is the claim's.
pub(crate) fn banded_reads(v: &ModelView, roots: &[u32]) -> Vec<(usize, f64)> {
    let (mut band, _) = error_bands(v, roots);
    for (k, w) in allowances(v, roots) {
        match band.iter_mut().find(|b| b.0 == k) {
            Some(b) => b.1 = ink_core::interval::add_up(b.1.abs(), w.abs()),
            None => band.push((k, w.abs())),
        }
    }
    band.retain(|b| v.ctx.p_spans.get(b.0 as u32).is_none());
    band
}

/// The view's context with each banded param ranged over its band, rounded outward.
pub(crate) fn over_band(v: &ModelView, band: &[(usize, f64)]) -> Ctx {
    let spans: Vec<(u32, (f64, f64))> = band
        .iter()
        .map(|&(k, w)| {
            let b = add_o(I::point(v.ctx.params[k]), I::new(-w, w));
            (k as u32, (b.lo, b.hi))
        })
        .collect();
    Ctx { p_spans: v.ctx.p_spans.clone().with_derived(&spans), ..v.ctx.clone() }
}

fn substitute_ends(v: &mut ModelView, n: u32, band: &[(usize, f64)], ends: &[f64]) -> u32 {
    let at: Vec<_> = band.iter().zip(ends).map(|(&(k, _), &x)| (Var::Param(k as u32), v.doc.g.constant(x))).collect();
    v.subst(n, &at)
}

// When each parameter moves the field in only one direction, ask first at
// its fullest extent. Keep the opposite corner to confirm a penetration.
fn extremes(v: &mut ModelView, claim: &Claim, f: u32, band: &[(usize, f64)]) -> Option<(Claim, Vec<f64>)> {
    let ks: Vec<_> = band.iter().map(|&(k, _)| k as u32).collect();
    let ways = v.param_ways(f, &ks);
    let mut full = Vec::new();
    let mut thin = Vec::new();
    for (&(k, w), way) in band.iter().zip(ways) {
        let delta = match way {
            Some(0) => return None,
            Some(d) if d < 0 => w,
            _ => -w,
        };
        full.push(v.ctx.params[k] + delta);
        thin.push(v.ctx.params[k] - delta);
    }
    let mut end = |n| substitute_ends(v, n, band, &full);
    let claim = match *claim {
        Claim::Empty(a) => Claim::Empty(end(a)),
        Claim::Disjoint(a, b) => Claim::Disjoint(end(a), end(b)),
        Claim::Subset(a, b) => Claim::Subset(end(a), end(b)),
        _ => return None,
    };
    Some((claim, thin))
}

/// Prepared parallel proof question for a static allowance-banded `Disjoint` or `Subset` pair.
/// Matches the exact first-pass search of [`estimated`] so any `Proven` result is bit-for-bit
/// identical to [`claims::check`], while `Disproven`/`Unknown` fall back to [`claims::check`].
pub(crate) struct BandedQuery {
    pub node: u32,
    pub except: Option<(u32, u32)>,
    pub reach_target: u32,
    pub ctx: Ctx,
    pub uses_view_ctx: bool,
}

pub(crate) fn pair_claim(g: &mut ink_core::graph::Graph, (a, b): (u32, u32), zone: Option<u32>) -> Claim {
    match zone {
        None => Claim::Disjoint(a, b),
        Some(z) => Claim::Subset(g.max(a, b), z),
    }
}

/// A static allowance-banded pair as [`estimated`] first asks it, where `admit` lets it be: the roots it
/// reads, its claim at the view's moment, the allowances that claim reads (none already ranged, each
/// finite), and the field inside both parts (or the part outside its zone).
fn banded_at_moment(
    v: &mut ModelView,
    (a, b): (u32, u32),
    zone: Option<u32>,
    admit: impl FnOnce(&mut ModelView, &Claim, &[u32]) -> bool,
) -> Option<(Vec<u32>, Claim, Vec<(usize, f64)>, u32)> {
    if v.ctx.t_span.is_some() || v.plane {
        return None;
    }
    let claim = pair_claim(&mut v.doc.g, (a, b), zone);
    let roots = v.doc.claim_roots(&claim);
    if !v.doc.solves_read(&roots).is_empty()
        || crate::motion::jumps(v, &claim, &roots).is_some()
        || roots.iter().all(|&r| !v.doc.g.value_depends_on(r, |x| x == Var::Z))
        || !admit(v, &claim, &roots)
    {
        return None;
    }
    let (a, b) = (crate::motion::at_moment(v, a), crate::motion::at_moment(v, b));
    let zone = zone.map(|z| crate::motion::at_moment(v, z));
    let claim = pair_claim(&mut v.doc.g, (a, b), zone);
    let band: Vec<(usize, f64)> = allowances(v, &v.doc.claim_roots(&claim)).collect();
    if band.is_empty() || band.iter().any(|&(k, w)| !w.is_finite() || v.ctx.p_spans.get(k as u32).is_some()) {
        return None;
    }
    let inside = match claim {
        Claim::Disjoint(x, y) => v.doc.g.max(x, y),
        Claim::Subset(x, z) => subset_field(&mut v.doc.g, x, z),
        _ => return None,
    };
    Some((roots, claim, band, inside))
}

/// Graph-only prefetch keys for [`prepare_banded_pair`]: `(inside, param_ks)` for `param_ways_batch`
/// and the roots for `reach_all`, so tape compilation and reach searches run in parallel.
pub(crate) fn banded_pair_prefetch(v: &mut ModelView, pair: (u32, u32), zone: Option<u32>) -> Option<((u32, Vec<u32>), Vec<u32>)> {
    let (roots, _, band, inside) = banded_at_moment(v, pair, zone, |_, _, _| true)?;
    Some(((inside, band.iter().map(|&(k, _)| k as u32).collect()), roots))
}

pub(crate) fn prepare_banded_pair(v: &mut ModelView, pair: (u32, u32), zone: Option<u32>, tol: f64, res: Option<f64>) -> Option<BandedQuery> {
    let (_, claim, band, inside) = banded_at_moment(v, pair, zone, |v, claim, roots| {
        if v.motion.is_some_and(|s| super::reads::moves(v, roots, s)) {
            return false;
        }
        let (scope, span, _) = super::asking::judged_scope(v, roots, v.motion);
        super::asking::validate(v, claim, roots, tol, res, scope, span).is_none()
    })?;
    let (claim, ctx, uses_view_ctx) = match extremes(v, &claim, inside, &band) {
        Some((full, _)) => (full, v.ctx.clone(), true),
        None => (claim, over_band(v, &band), false),
    };
    let (node, except, reach_target) = match claim {
        Claim::Disjoint(fa, fb) => {
            let f = v.doc.g.max(fa, fb);
            (f, None, f)
        }
        Claim::Subset(fa, fz) => (subset_field(&mut v.doc.g, fa, fz), Some((fa, fz)), subset_reach(fa, fz)),
        _ => return None,
    };
    Some(BandedQuery { node, except, reach_target, ctx, uses_view_ctx })
}

pub(crate) fn prove_banded_ahead(v: &mut ModelView, pairs: &[((u32, u32), Option<u32>, f64, Option<(V3, V3)>)], res: Option<f64>) {
    let mut nominal_reaches = Vec::with_capacity(pairs.len());
    let mut specs = Vec::with_capacity(pairs.len());
    let mut way_reqs = Vec::with_capacity(pairs.len());
    for &((fa, fb), zone, tol, region) in pairs {
        if ink_kernel::stop::reached() {
            return;
        }
        let known_reach = region.filter(|(lo, hi)| lo.iter().chain(hi).all(|x| x.is_finite()) && (0..3).all(|d| lo[d] <= hi[d])).map(|(lo, hi)| crate::Reach {
            lo,
            hi,
            whole: true,
            stopped: false,
        });
        let (claim, inside, except, nom_reach) = match zone {
            None => {
                let (a, b) = (crate::motion::at_moment(v, fa), crate::motion::at_moment(v, fb));
                let f = v.doc.g.max(a, b);
                (Claim::Disjoint(a, b), f, None, f)
            }
            Some(z) => {
                let ab = v.doc.g.max(fa, fb);
                let (a, b) = (crate::motion::at_moment(v, ab), crate::motion::at_moment(v, z));
                let f = subset_field(&mut v.doc.g, a, b);
                (Claim::Subset(a, b), f, Some((a, b)), subset_reach(a, b))
            }
        };
        if let Some(r) = known_reach {
            v.insert_reach(nom_reach, r);
        } else {
            nominal_reaches.push(nom_reach);
        }
        let roots = v.doc.claim_roots(&claim);
        let (mut band, _) = error_bands(v, &roots);
        band.extend(allowances(v, &roots));
        if band.is_empty() || !band.iter().all(|b| b.1.is_finite()) || !band.iter().all(|b| v.ctx.p_spans.get(b.0 as u32).is_none()) {
            continue;
        }
        let ks: Vec<u32> = band.iter().map(|&(k, _)| k as u32).collect();
        way_reqs.push((inside, ks));
        specs.push((claim, inside, except, band, tol, known_reach));
    }
    if !nominal_reaches.is_empty() {
        v.reach_all(&nominal_reaches);
    }
    v.param_ways_batch(&way_reqs);
    let mut targets = Vec::with_capacity(specs.len());
    let mut meta = Vec::with_capacity(specs.len());
    for (claim, inside, except, band, tol, known_reach) in specs {
        if ink_kernel::stop::reached() {
            return;
        }
        let opts = v.proof_options(res, tol);
        match extremes(v, &claim, inside, &band) {
            Some((Claim::Disjoint(a, b), thin)) => {
                let f = v.doc.g.max(a, b);
                targets.push((f, None, v.ctx.clone(), opts, known_reach));
                meta.push((claim, inside, band, opts, true, vec![thin], f, None, v.ctx.clone(), known_reach));
            }
            Some((Claim::Subset(a, b), thin)) => {
                let f = subset_field(&mut v.doc.g, a, b);
                targets.push((f, Some((a, b)), v.ctx.clone(), opts, known_reach));
                meta.push((claim, inside, band, opts, true, vec![thin], f, Some((a, b)), v.ctx.clone(), known_reach));
            }
            _ => {
                let over = over_band(v, &band);
                let ends = |up: bool| band.iter().map(|&(k, w)| v.ctx.params[k] + if up { w } else { -w }).collect();
                let corners = vec![ends(false), ends(true)];
                targets.push((inside, except, over.clone(), opts, known_reach));
                meta.push((claim, inside, band, opts, false, corners, inside, except, over, known_reach));
            }
        }
    }
    v.prove_batch_ahead(targets);
    // Warm the second-pass corner proofs in parallel for pairs whose first pass did not hold.
    let mut pass2 = Vec::new();
    for (claim, inside, band, opts, monotone, corners, p1_f, p1_ex, p1_ctx, known_reach) in meta {
        if ink_kernel::stop::reached() {
            return;
        }
        let Some(p1) = v.prefetched_proof(p1_f, p1_ex, &p1_ctx) else { continue };
        if matches!(p1.verdict, Verdict::Proven) {
            continue;
        }
        let spent = monotone && matches!(p1.verdict, Verdict::Unknown { ended: query::Ended::Limit | query::Ended::Stopped, .. });
        if spent {
            continue;
        }
        match claim {
            Claim::Subset(a, b) => {
                let ends: Vec<(u32, u32)> = corners.iter().map(|e| (substitute_ends(v, a, &band, e), substitute_ends(v, b, &band, e))).collect();
                let ca = v.doc.reduce(ink_core::graph::BinOp::Max, &ends.iter().map(|e| e.0).collect::<Vec<_>>());
                let cb = v.doc.reduce(ink_core::graph::BinOp::Min, &ends.iter().map(|e| e.1).collect::<Vec<_>>());
                let both = subset_field(&mut v.doc.g, ca, cb);
                pass2.push((both, Some((ca, cb)), v.ctx.clone(), opts, known_reach));
            }
            _ => {
                let ends: Vec<u32> = corners.iter().map(|e| substitute_ends(v, inside, &band, e)).collect();
                let both = v.doc.reduce(ink_core::graph::BinOp::Max, &ends);
                pass2.push((both, None, v.ctx.clone(), opts, known_reach));
            }
        }
    }
    v.prove_batch_ahead(pass2);
}

fn estimated(v: &mut ModelView, claim: &Claim, roots: &[u32], tol: f64, opts: ClaimOptions) -> Option<Check> {
    let (band, crossed) = error_bands(v, roots);
    let carried: Vec<usize> = match claim {
        Claim::Metric { metric: m, .. } if m.shape.is_none() => match v.doc.ext_form(Some(m.package), &m.form) {
            Some(e) if m.linear_in_worst(e.form.as_ref()).is_some() => v.doc.params_read(&e.form.worst_reads().iter().flat_map(|(_, n)| n.iter().copied()).collect::<Vec<u32>>()),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let mut band: Vec<(usize, f64)> = band.into_iter().filter(|b| !carried.contains(&b.0)).collect();
    let bounded = band.is_empty();
    let shape_or_value = !matches!(claim, Claim::Metric { .. } | Claim::Integral { .. } | Claim::Mean { .. });
    let allowed: Vec<_> = allowances(v, roots).collect();
    if shape_or_value {
        band.extend(allowed.iter().copied());
    }
    if band.is_empty() {
        return None;
    }
    let accuracy = |c: Option<f64>| if bounded { c.map(|_| tol) } else { None };
    if !matches!(claim, Claim::Value(..) | Claim::Metric { .. } | Claim::Integral { .. } | Claim::Mean { .. }) && band.iter().all(|b| b.1.is_finite()) {
        let missing: Vec<(usize, f64)> = band.iter().copied().filter(|b| v.ctx.p_spans.get(b.0 as u32).is_none()).collect();
        if missing.is_empty() {
            return None;
        }
        let band = missing;
        let over = over_band(v, &band);
        let inside = match *claim {
            Claim::Empty(a) | Claim::Range(a, _) => Some(a),
            Claim::Disjoint(a, b) => Some(v.doc.g.max(a, b)),
            Claim::Subset(a, b) => Some(subset_field(&mut v.doc.g, a, b)),
            _ => None,
        };
        let at_ends = |v: &mut ModelView, n, ends: &[f64]| substitute_ends(v, n, &band, ends);
        let extremes = inside.and_then(|f| extremes(v, claim, f, &band));
        let monotone = extremes.is_some();
        let (corners, asked) = match extremes {
            Some((full, thin)) => (vec![thin], decide(v, full, opts)),
            None => {
                let ends = |up: bool| band.iter().map(|&(k, w)| v.ctx.params[k] + if up { w } else { -w }).collect();
                (vec![ends(false), ends(true)], v.at_point(over.clone(), |v| decide(v, claim.clone(), opts)))
            }
        };
        if let Ok(c) = &asked
            && c.status == Status::Holds
        {
            return Some(Check { accuracy: accuracy(c.accuracy), ranged: Vec::new(), ..c.clone() });
        }
        if let Claim::Overlaps(..) = *claim
            && let Ok(c) = &asked
            && c.status == Status::Fails
        {
            // `decide` sets `Overlaps` to `Fails` only when `max(a, b)` is proven exact-empty
            // over all of space and every value in `over` (the full allowance band).
            return Some(Check { accuracy: accuracy(c.accuracy), ranged: Vec::new(), ..c.clone() });
        }
        if let Claim::Point { f, at, inside: is_in } = *claim {
            let p = at.map(|n| v.doc.scalar(n, &v.ctx));
            let iv = ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, f), &over, p.map(I::point), None);
            if (is_in && iv.lo >= 0.0) || (!is_in && iv.hi < 0.0) {
                return Some(Check { accuracy: accuracy(Some(tol)), ..checked(Status::Fails, Evidence::Point { at: p, bounds: (iv.lo, iv.hi) }) });
            }
        }
        // One moment and one value of each ranged param, still over all of the band.
        let at = |t: f64, params: &[(u32, f64)]| {
            let mut at = Ctx { t, t_span: None, ..over.clone() };
            for &(k, x) in params {
                at.params[k as usize] = x;
                at.p_spans.narrow(k, (x, x));
            }
            at
        };
        // The centre can remain inside while the thinnest allowed
        // shape no longer contains the requested depth.
        let penetrates = |v: &ModelView, f, found: &Verdict| match found {
            Verdict::Disproven { witness, t, params, .. } => ball::contains_ball(&Arc::new(Tape::new(&v.doc.g, f)), &at(*t, params), *witness, tol),
            _ => false,
        };
        if let Claim::Touches(a, b) = *claim
            && let Ok(c) = &asked
            && c.status == Status::Fails
            && let Evidence::Touches { overlap, gap } = &c.evidence
        {
            // A gap proven over the band rules out contact. A single
            // penetration must still be confirmed for every allowance.
            let apart = matches!(&**gap, Evidence::ClearanceSearch { verdict: Verdict::Proven, .. } | Evidence::Vacuous(_));
            let both = v.doc.g.max(a, b);
            if apart || matches!(&**overlap, Evidence::Empty(p) if penetrates(v, both, &p.verdict)) {
                return Some(Check { accuracy: accuracy(c.accuracy), ..c.clone() });
            }
        }
        if let Some(f) = inside {
            if let Ok(c) = &asked
                && let Evidence::Empty(found) = &c.evidence
                && penetrates(v, f, &found.verdict)
            {
                return Some(Check { accuracy: accuracy(Some(tol)), ..checked(Status::Fails, Evidence::Empty(found.clone())) });
            }
            let spent = monotone
                && matches!(&asked, Ok(c) if c.status == Status::Unknown
                    && matches!(&c.evidence, Evidence::Empty(p) if matches!(p.verdict, Verdict::Unknown { ended: query::Ended::Limit | query::Ended::Stopped, .. })));
            if !spent {
                let found = match *claim {
                    Claim::Subset(a, b) => {
                        let ends: Vec<(u32, u32)> = corners.iter().map(|e| (at_ends(v, a, e), at_ends(v, b, e))).collect();
                        let a = v.doc.reduce(ink_core::graph::BinOp::Max, &ends.iter().map(|e| e.0).collect::<Vec<_>>());
                        let b = v.doc.reduce(ink_core::graph::BinOp::Min, &ends.iter().map(|e| e.1).collect::<Vec<_>>());
                        let both = subset_field(&mut v.doc.g, a, b);
                        v.prove_except(both, Some((a, b)), opts.res, tol).0
                    }
                    _ => {
                        let ends: Vec<u32> = corners.iter().map(|e| at_ends(v, f, e)).collect();
                        let both = v.doc.reduce(ink_core::graph::BinOp::Max, &ends);
                        v.prove(both, opts.res, tol).0
                    }
                };
                if penetrates(v, f, &found.verdict) {
                    return Some(Check { accuracy: accuracy(Some(tol)), ..checked(Status::Fails, Evidence::Empty(found)) });
                }
            }
        }
        if let Claim::Clearance(a, b, d) = *claim {
            let (ta, tb) = (Tape::new(&v.doc.g, a), Tape::new(&v.doc.g, b));
            let smallest: Option<Vec<f64>> = band
                .iter()
                .map(|&(k, w)| {
                    let up = match (ta.param_way(k as u32), tb.param_way(k as u32)) {
                        (Some(0), _) | (_, Some(0)) => return None,
                        (Some(x), Some(y)) if x != y => return None,
                        (Some(x), _) | (_, Some(x)) => x > 0,
                        (None, None) => return Some(v.ctx.params[k]),
                    };
                    Some(v.ctx.params[k] + if up { w } else { -w })
                })
                .collect();
            if let Some(e) = smallest {
                let c = Claim::Clearance(at_ends(v, a, &e), at_ends(v, b, &e), d);
                if let Ok(c) = decide(v, c, opts)
                    && c.status == Status::Fails
                {
                    return Some(Check { accuracy: accuracy(c.accuracy), ..c });
                }
            }
            // Where no end of the band is the smallest shape: a pair found at the values written
            // fails the claim at every value in the band when each point is inside its shape at
            // every one. The points do not move with the band, so neither does their distance.
            let written: Vec<f64> = band.iter().map(|&(k, _)| v.ctx.params[k]).collect();
            let c = Claim::Clearance(at_ends(v, a, &written), at_ends(v, b, &written), d);
            if let Ok(c) = decide(v, c, opts)
                && c.status == Status::Fails
                && let Evidence::ClearanceSearch { verdict: Verdict::Disproven { t, params, .. }, pair: Some((p, q)), .. } = &c.evidence
                && query::distance_up(*p, *q) < d
            {
                let at = at(*t, params);
                let inside = |n: u32, x: &V3| eval_interval(&Tape::new(&v.doc.g, n), &at, x.map(I::point), None).hi < 0.0;
                if (inside(a, p) && inside(b, q)) || (inside(a, q) && inside(b, p)) {
                    return Some(Check { accuracy: accuracy(c.accuracy), ..c });
                }
            }
        }
        if monotone
            && let Ok(c) = asked
            && c.status == Status::Unknown
        {
            return Some(c);
        }
    }
    let mut at = None;
    if let Claim::Value(f, cmp, bound) = *claim
        && v.ranged_reads(&[f]).is_empty()
        && band.iter().all(|b| b.1.is_finite())
    {
        let c = Comparison { cmp, bound, tol };
        let over = over_band(v, &band);
        let tape = Tape::new(&v.doc.g, f);
        let iv = ink_core::eval::eval_interval(&tape, &over, [I::point(0.0); 3], None);
        let x = ink_core::eval::eval_point(&tape, &v.ctx, [0.0; 3]);
        if c.holds_on(iv) {
            let worst = if matches!(cmp, Cmp::Lt | Cmp::Le) { iv.hi } else { iv.lo };
            return Some(Check { accuracy: accuracy(Some(tol)), ..checked(Status::Holds, Evidence::Value(worst)) });
        }
        if c.fails_on(iv) || x.is_nan() {
            return Some(Check { accuracy: accuracy(Some(tol)), ..checked(Status::Fails, Evidence::Value(x)) });
        }
        at = Some(x);
    }
    let named = |b: &[(usize, f64)]| b.iter().map(|&(k, w)| format!("{} {:.6} within {w:.6}", v.doc.params[k].name, v.ctx.params[k])).collect::<Vec<_>>().join(", ");
    let (allowances, estimates): (Vec<(usize, f64)>, Vec<(usize, f64)>) = band.iter().partition(|b| allowed.iter().any(|a| a.0 == b.0));
    let what = match (allowances.is_empty(), estimates.is_empty()) {
        (true, _) => format!("it reads an estimate with a band either way ({}), from its own measure, not a bound (its note says how)", named(&estimates)),
        (false, true) => format!("it reads a shape built within an allowance of the one written ({}), a bound on how far the shape built may be from it", named(&allowances)),
        (false, false) => format!(
            "it reads an estimate with a band either way ({}), from its own measure, not a bound (its note says how), and a shape built within an allowance of the one written ({})",
            named(&estimates),
            named(&allowances)
        ),
    };
    let why = format!(
        "{what}. {}",
        match at {
            Some(x) => format!("Its value {x:.6} neither holds nor fails over all of that band"),
            None => "It neither holds at every value in that band nor fails at every one, or it reads the band through a solve, which carries none".into(),
        }
    );
    let why = match crossed.is_empty() {
        true => why,
        false => format!("{why}. An estimate it reads applies only under a condition the band may cross: {}", crossed.join("; ")),
    };
    Some(checked(Status::Unknown, Evidence::Unsolved(InkError::msg(why))))
}
