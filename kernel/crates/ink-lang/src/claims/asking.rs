use super::*;

pub fn check(v: &mut ModelView, claim: Claim, bound: Option<u32>, opts: ClaimOptions) -> Result<Check, InkError> {
    ask(v, claim, bound, opts)?.wait(v)
}

/// Whether two fields keep `gap` apart: at 0, that nothing deeper than the accuracy is inside both. The one way to ask
/// it of a pair, since a yes here lets someone build: an estimate shows no gap, so what it would hold is unknown.
pub fn stand_apart(v: &mut ModelView, a: u32, b: u32, gap: f64, opts: ClaimOptions) -> Result<Check, InkError> {
    Ok(kept_apart(check(v, apart_by(a, b, gap), None, opts)?))
}

pub(crate) fn apart_by(a: u32, b: u32, gap: f64) -> Claim {
    if gap > 0.0 { Claim::Clearance(a, b, gap) } else { Claim::Disjoint(a, b) }
}

/// An answer to `apart_by`, no yes of it an estimate.
pub(crate) fn kept_apart(c: Check) -> Check {
    if c.status == Status::Holds && !c.holds_guaranteed() {
        Check { status: Status::Unknown, note: c.note.or(Some("a shape here is known only by samples, and those prove no gap")), ..c }
    } else {
        c
    }
}

pub fn ask(v: &mut ModelView, claim: Claim, bound: Option<u32>, opts: ClaimOptions) -> Result<Asked<Check>, InkError> {
    ask_in(v, claim, bound, bound, opts, None)
}

pub(crate) fn ask_with_box(v: &mut ModelView, claim: Claim, bound: Option<u32>, opts: ClaimOptions, proven: Option<crate::motion::ProvenBox>) -> Result<Asked<Check>, InkError> {
    ask_in(v, claim, bound, bound, opts, proven)
}

pub(super) fn ask_bounded(v: &mut ModelView, claim: Claim, bound: Option<u32>, original_bound: Option<u32>, opts: ClaimOptions) -> Result<Asked<Check>, InkError> {
    ask_in(v, claim, bound, original_bound, opts, None)
}

/// The tie of a claim, or of several that must all hold: of an answer that stopped at the gap asked, whether the gap is that.
/// `ask` asks the same of another gap, by the way any answer to it is reached. Only its own yes, with no estimate in it,
/// says the parts are never nearer than that.
pub(crate) fn at_the_gap(
    v: &mut ModelView,
    c: &Check,
    gap: f64,
    mut ask: impl FnMut(&mut ModelView, f64) -> Result<Option<Check>, InkError>,
) -> Result<Option<Box<AtGap>>, InkError> {
    let Some(hair) = c.stuck() else { return Ok(None) };
    // Each as the number it is written as, to be asked for again.
    let written = |x: f64, digits: usize, round: fn(f64) -> f64| -> f64 {
        let scale = 10f64.powi(digits as i32);
        format!("{:.digits$}", round(x * scale) / scale).parse().expect("a number")
    };
    let digits = (-hair.log10()).round().max(0.0) as usize;
    let proven = written(gap - hair + 1e-6 * hair, digits, f64::floor);
    let holds = proven > 0.0 && proven < gap && ask(v, proven)?.is_some_and(|c| c.holds_guaranteed() && !c.unbounded);
    if !holds {
        return Ok(None);
    }
    for digits in [digits + 2, digits] {
        let more = written(gap + 10f64.powi(-(digits as i32)), digits, f64::ceil);
        if let Some(found) = ask(v, more)?.filter(|c| c.status == Status::Fails) {
            return Ok(Some(Box::new(AtGap { asked: gap, proven, found })));
        }
    }
    Ok(None)
}

fn ask_in(
    v: &mut ModelView,
    claim: Claim,
    bound: Option<u32>,
    original_bound: Option<u32>,
    opts: ClaimOptions,
    proven: Option<crate::motion::ProvenBox>,
) -> Result<Asked<Check>, InkError> {
    // The limit is a number only once what it reads is worked out. A refusal of it is answered with the claim's other inputs'.
    let claim = match bound {
        Some(b) if !v.doc.solves_read(&[b]).is_empty() => {
            let _ = v.want_for(&[b], v.motion.is_some() && v.ctx.p_spans.is_empty());
            v.doc.claim_at(&claim, bound, &v.ctx)
        }
        _ => claim,
    };
    let Claim::Clearance(a, b, gap) = claim else { return ask_once(v, claim, bound, original_bound, opts, proven) };
    if opts.level_gap != LevelGap::Say {
        return ask_once(v, claim, bound, original_bound, opts, proven);
    }
    let pass = ClaimOptions { level_gap: LevelGap::Pass, ..opts };
    ask_once(v, claim, bound, original_bound, ClaimOptions { level_gap: LevelGap::Stop, ..opts }, proven)?.then(v, move |v, c| {
        if c.stuck().is_none() {
            return Ok(Asked::Done(c));
        }
        let at = |v: &mut ModelView, gap: f64| ask_once(v, Claim::Clearance(a, b, gap), bound, original_bound, pass, None)?.wait(v);
        let at_gap = at_the_gap(v, &c, gap, |v, gap| at(v, gap).map(Some))?;
        // At one moment the search had nothing left to try.
        Ok(Asked::Done(if at_gap.is_some() || c.motion.is_none() { Check { at_gap, ..c } } else { at(v, gap)? }))
    })
}

/// A speed check can still read a parameter that folded out of the value.
pub(crate) fn solve_inputs(doc: &crate::Doc, claim: &Claim, original_bound: Option<u32>) -> Vec<u32> {
    let mut roots: Vec<u32> = doc.claim_roots(claim).into_iter().chain(original_bound).collect();
    let mut parameters: Vec<_> = roots.iter().filter(|&&f| crate::motion::needs_speed(doc, f)).flat_map(|&f| crate::motion::speed_params(doc, f)).collect();
    parameters.sort_unstable();
    parameters.dedup();
    roots.extend(parameters);
    roots
}

fn ask_once(
    v: &mut ModelView,
    claim: Claim,
    bound: Option<u32>,
    original_bound: Option<u32>,
    opts: ClaimOptions,
    proven: Option<crate::motion::ProvenBox>,
) -> Result<Asked<Check>, InkError> {
    v.scope_question()?;
    let real_bound = bound.filter(|&b| !v.doc.g.fixed_scalar(b));
    let (claim, bound, compared) = match (&claim, real_bound) {
        (Claim::Value(f, cmp, _), Some(b)) => (Claim::Value(v.doc.g.bin_real(ink_core::graph::BinOp::Sub, *f, b), *cmp, 0.0), None, true),
        _ => (claim, bound, false),
    };
    let roots = solve_inputs(&v.doc, &claim, original_bound);
    if let Err(e) = v.want_for(&roots, v.motion.is_some() && v.ctx.p_spans.is_empty()) {
        // A solve that found nothing for want of a number says which number, not how it stopped.
        let scope = judged_scope(v, &roots, v.motion).0;
        let why = crate::validity::without_value(v, &roots, &scope).map_or(Evidence::Unsolved(e), Evidence::Outside);
        return Ok(Asked::Done(checked(Status::Unknown, why).estimate()));
    }
    let tol = claim_accuracy(v, &claim, opts.accuracy);
    let inexact = v.inexact(&roots, &v.certified());
    if inexact.only_features() && original_bound.is_none_or(|b| v.doc.g.fixed_scalar(b) && !v.inexact(&[b], &v.certified()).any()) {
        // The envelope can drop operands. Conditions and numeric validity
        // must still hold on the original expression before replacing it.
        let (scope, span, _) = judged_scope(v, &roots, v.motion);
        if validate(v, &claim, &roots, tol, opts.res, scope, span, None).is_none()
            && let Some(c) = features::independent(v, &claim, ClaimOptions { accuracy: Some(tol), ..opts })
        {
            return Ok(Asked::Done(c));
        }
    }
    let inputs = v.doc.claim_motion_inputs(&claim, original_bound);
    let jump = if opts.goes_on { None } else { crate::motion::jumps(v, &claim, &inputs, tol) };
    let motion = v.motion.filter(|&s| moves(v, &inputs, s));
    let moment = v.ctx.t;
    // Where something may jump only a clash is told (below), so all there is to find is found before it is: an answer
    // finished later (`ModelView::upgrades`) would come after that, and say clear.
    let opts = ClaimOptions { accuracy: Some(tol), beside: opts.beside && jump.is_none(), goes_on: jump.is_none() && motion.is_some(), ..opts };
    if jump.is_none() && motion.is_none() && real_bound.is_none() && planar(v, &claim, &roots) {
        return v.in_plane(|v| {
            let (scope, span, _) = judged_scope(v, &roots, v.motion);
            let c = match validate(v, &claim, &roots, tol, opts.res, scope, span, None) {
                Some(c) => c,
                None => decide(v, claim.clone(), opts)?,
            };
            Ok(Asked::Done(finished(v, &claim, &roots, c, tol, inexact)))
        });
    }
    let (scope, span, _) = judged_scope(v, &roots, v.motion);
    if !compared && let Some(b) = real_bound {
        let iv = ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, b), &scope, [I::point(0.0); 3], None);
        if iv != I::point(v.doc.scalar(b, &v.ctx)) {
            let c = Check { note: Some("the comparison threshold is known only within rounding bounds"), ..checked(Status::Unknown, Evidence::Unexamined) };
            return Ok(Asked::Done(finished(v, &claim, &roots, c, tol, inexact)));
        }
    }
    // The original roots still govern conditions, numeric validity, error
    // reporting and scope. Only the spatial search needs the field at this t.
    let claim = match claim {
        _ if jump.is_some() => claim,
        Claim::Disjoint(a, b) => Claim::Disjoint(crate::motion::at_moment(v, a), crate::motion::at_moment(v, b)),
        Claim::Subset(a, b) => Claim::Subset(crate::motion::at_moment(v, a), crate::motion::at_moment(v, b)),
        other => other,
    };
    let refused = validate(v, &claim, &roots, tol, opts.res, scope.clone(), span, None);
    let outside = refused.is_some();
    let c = match (motion, refused) {
        // A wide enclosure can exceed coordinate or precision limits even when
        // every pose is valid. Ask only validated subintervals in that case: a
        // number with no value has none in a part of the span either.
        (Some(s), Some(c))
            if matches!(c.evidence, Evidence::Outside(_))
                && crate::validity::numbers(&v.doc, &scope, &roots).is_none()
                && matches!(claim, Claim::Clearance(_, _, d) if d > 0.0)
                && real_bound.is_none()
                && !v.doc.solves_read(&roots).iter().any(|&i| v.doc.solves[i].on_t) =>
        {
            let found = crate::motion::between(v, &claim, &roots, None, s, ClaimOptions { beside: false, ..opts }, c, false, None);
            v.set_moment(moment)?;
            Asked::Done(found?)
        }
        (_, Some(c)) => return Ok(Asked::Done(finished(v, &claim, &roots, c, tol, inexact))),
        (Some(span), None) => crate::motion::over_span(v, claim.clone(), bound, span, opts, proven)?.then(v, |_, c| {
            let ranged = c.motion.as_ref().is_some_and(|m| m.ranged);
            Ok(Asked::Done(Check { held: c.held.clone().filter(|_| ranged), ..c }))
        })?,
        (None, None) => Asked::Done(decide(v, claim.clone(), opts)?),
    };
    c.then(v, move |v, mut c| {
        if compared {
            c.note = threshold_note(c.note);
        }
        // Over a motion too, what its floats show is asked of the numbers as written: what a solve came to nobody wrote.
        if let (Claim::Value(..), Some(span)) = (&claim, motion)
            && tol == 0.0
            && v.doc.solves_read(&roots).is_empty()
        {
            c = as_written(v, &claim, span, c);
        }
        let Some((unknown, narrowed)) = jump else {
            return Ok(Asked::Done(finished(v, &claim, &roots, c, tol, inexact)));
        };
        let at = witness_moment(&c, moment);
        if c.status == Status::Fails && !narrowed.is_some_and(|(a, b)| at.is_none_or(|t| a <= t && t <= b)) {
            let done = finished(v, &claim, &roots, c, tol, inexact.clone());
            if done.inexact.any() || at.is_some_and(|t| crate::motion::bounded_at(v, &claim, &inputs, tol, t)) {
                return Ok(Asked::Done(done));
            }
        }
        // Two shapes that ride one frame keep to each other through any jump of it, which the search for it takes to be
        // in range.
        if let Some(span) = motion.filter(|_| !outside) {
            let rides = crate::motion::exact_still(v, &claim, span, ClaimOptions { beside: false, ..opts });
            v.set_moment(moment)?;
            if let Some(c) = rides?.filter(|c| c.status != Status::Unknown) {
                return Ok(Asked::Done(finished(v, &claim, &roots, c, tol, inexact)));
            }
        }
        Ok(Asked::Done(finished(v, &claim, &roots, unknown, tol, inexact)))
    })
}

/// The answer `c` to a value over the motion `span`, where its written bounds settle it: 0.1 and 0.3 s are no floats.
fn as_written(v: &ModelView, claim: &Claim, span: (f64, f64), c: Check) -> Check {
    use crate::motion::Stepped;
    use ink_kernel::motion::Motion;
    use ink_kernel::ranged::Status as S;
    let Claim::Value(f, cmp, x) = *claim else { return c };
    let stepped = |status, t| Some(Stepped { ranged: true, ..Stepped::rigid(Motion { t, ..Motion::none(status, span) }) });
    match (c.status, exactly(v, f, cmp, limit_of(v, f, x), Some(span))) {
        (Status::Fails, Some(exactly::Decision::Fails(..))) if c.accuracy.is_some() => c,
        (_, Some(exactly::Decision::OnLimit)) => Check { note: Some(BOUNDS_ACROSS), ..checked(Status::Unknown, Evidence::Unexamined) },
        (_, Some(exactly::Decision::Fails(at, value))) => {
            let motion = stepped(S::Disproven, Some(at.t));
            let found = ValueSpan { status: S::Disproven, witness: Some((at, value)), ..ValueSpan::proven((value, value), 1, 0) };
            Check { status: Status::Fails, accuracy: Some(0.0), evidence: Evidence::ValueSpan(found), motion, held: None, ..c }
        }
        (Status::Fails | Status::Unknown, Some(exactly::Decision::Holds)) => {
            Check { motion: stepped(S::Proven, None), accuracy: Some(0.0), ..checked(Status::Holds, Evidence::Stepped) }
        }
        _ => c,
    }
}

fn witness_moment(c: &Check, moment: f64) -> Option<f64> {
    let at = match &c.evidence {
        Evidence::ValueSpan(ValueSpan { witness: Some((at, _)), .. }) => Some(at.t),
        _ => None,
    };
    match &c.motion {
        Some(m) => m.motion.t.or(at.filter(|_| m.ranged)),
        None => Some(at.unwrap_or(moment)),
    }
}

fn planar(v: &ModelView, claim: &Claim, roots: &[u32]) -> bool {
    let same = match claim {
        Claim::Empty(_) | Claim::Range(..) | Claim::Clearance(..) | Claim::Disjoint(..) | Claim::Subset(..) | Claim::Touches(..) | Claim::Overlaps(..) => true,
        Claim::Metric { metric, .. } => metric.shape.is_some() && v.doc.registry.plane_metric(metric.metric),
        _ => false,
    };
    same && roots.iter().all(|&r| !v.doc.g.value_depends_on(r, |x| x == Var::Z))
}

pub(crate) fn validate(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    tol: f64,
    res: Option<f64>,
    scope: Ctx,
    motion: Option<(f64, f64)>,
    known: Option<crate::Reach>,
) -> Option<Check> {
    if let Err(e) = v.doc.check_conditions(&scope, motion, &v.unsolved_solves(), false, Some(roots)) {
        return Some(Check { accuracy: None, ..checked(Status::Unknown, Evidence::Unsolved(e)) });
    }
    for i in v.doc.solves_read(roots) {
        let solve = &v.doc.solves[i];
        if v.doc.ext[solve.ext].package != "mass" {
            continue;
        }
        if let Some(why) = v.doc.unverified_mass(i) {
            return Some(Check { accuracy: None, ..checked(Status::Unknown, Evidence::Unsolved(InkError::msg(why))) });
        }
        let k = solve.owns[0];
        let field = v.doc.g.var(Var::Param(k as u32));
        let bounds = match scope.p_spans.get(k as u32) {
            Some((lo, hi)) => Some(I::new(lo, hi)),
            None => v.doc.provided_bounds(field, &scope),
        };
        if !bounds.is_some_and(|b| crate::materials::DENSITY.covers(b)) {
            let range = bounds.map_or_else(|| "unavailable".into(), |b| format!("{}..{}", b.lo, b.hi));
            let name = &v.doc.params[k].name;
            let advice = if scope.p_spans.get(k as u32).is_some_and(|(lo, _)| lo <= 0.0) {
                "Over the published mass's tolerance its low end leaves these bodies nothing: the bodies with a density of their own may weigh as much as it. \
                 Narrow the tolerance, or check the known bodies' densities"
            } else if crate::materials::DENSITY.covers(I::point(scope.params[k])) {
                "The density itself is in range: the mass is plausible, and ink's bounds on this shape's volume (a thread, fine features) are too loose to show it. \
                 A claim is decided only on bounds inside the range, so this one is not: no unit is wrong"
            } else {
                "Check the volume and the published mass unit"
            };
            let e = InkError::msg(format!("{name} = {} g/mm³ has measurement bounds {range}; expected {}. {advice}", scope.params[k], crate::materials::DENSITY.expected()));
            return Some(Check { accuracy: None, ..checked(Status::Unknown, Evidence::Unsolved(e)) });
        }
    }
    if let Some((what, why)) = v.inexact(roots, &[]).samples.iter().find_map(|s| Some((s.what.clone(), s.undecided.clone()?))) {
        let e = InkError::msg(format!("it reads {what}, on which no claim is decided: {why}"));
        return Some(Check { accuracy: None, ..checked(Status::Unknown, Evidence::Unsolved(e)) });
    }
    let why = crate::validity::outside(v, claim, roots, tol, res, scope, known)?;
    Some(Check { accuracy: None, ..checked(Status::Unknown, Evidence::Outside(why)) })
}

pub(crate) fn judged_scope(v: &mut ModelView, roots: &[u32], motion: Option<(f64, f64)>) -> (Ctx, Option<(f64, f64)>, bool) {
    match motion.filter(|_| v.doc.solves_read(roots).iter().any(|&i| v.doc.solves[i].on_t)) {
        Some(span) => match crate::motion::scope_over(v, roots, span) {
            Ok((c, _)) => (Ctx { t_span: Some(span), ..c }, Some(span), true),
            Err(_) => (Ctx { t_span: None, ..v.ctx.clone() }, None, false),
        },
        None => (crate::validity::scope(v), motion, true),
    }
}

fn finished(v: &ModelView, claim: &Claim, roots: &[u32], c: Check, tol: f64, inexact: crate::Inexact) -> Check {
    let mut ranged = v.ranged_reads(roots);
    for &r in &c.ranged {
        if !ranged.contains(&r) {
            ranged.push(r);
        }
    }
    answer(c, tol, inexact, v.doc.accuracy_quantity(claim), ranged)
}

pub(crate) fn finish_later(v: &ModelView, claim: &Claim, bound: Option<u32>, c: Check, opts: ClaimOptions) -> Check {
    let roots: Vec<u32> = v.doc.claim_roots(claim).into_iter().chain(bound).collect();
    let tol = claim_accuracy(v, claim, opts.accuracy);
    let inexact = v.inexact(&roots, &v.certified());
    finished(v, claim, &roots, c, tol, inexact)
}

/// What has to hold of a pair, made ready to be searched beside others, away from the view: the one way to a context such
/// a search may prove from, and to the answer it makes. The fields all come from the claims, a contact zone's with the
/// parts', so none a proof rests on is left out of either.
pub(crate) struct Prepared {
    /// Every one must hold.
    claims: Vec<Claim>,
    roots: Vec<u32>,
    tol: f64,
    /// Each allowance ranged over its band: a proof here is one at every value.
    over: Ctx,
    /// Whether it reads anything ranged: a failure found is at one value, and the claim says what that makes it.
    at_one_value: bool,
    /// Of one claim that nothing is deep inside a field: the field as it is at every value of the allowances.
    inside: Option<(u32, Ctx)>,
    /// The claim where its allowances add least to what breaks it, where each only ever adds: broken there, it is broken
    /// at every value.
    thinnest: Option<Claim>,
    /// Where `claims` was written with allowances at one end of their bands, each and that end.
    ends: Vec<(u32, f64)>,
}

impl Prepared {
    /// None where the claims themselves have to be asked: they read what no such search bounds (a solve, a shape known by
    /// samples or an offset known only roughly), may jump, or lie outside what can be judged.
    ///
    /// `known`: a box all that could break the claims is in, at every value, where one is known.
    pub(crate) fn of(v: &mut ModelView, claims: Vec<Claim>, opts: ClaimOptions, known: Option<crate::Reach>) -> Option<Prepared> {
        let mut roots: Vec<u32> = claims.iter().flat_map(|c| v.doc.claim_roots(c)).collect();
        roots.sort_unstable();
        roots.dedup();
        let bands = banded_reads(v, &roots);
        if !v.doc.solves_read(&roots).is_empty() || !bands.iter().all(|b| b.1.is_finite()) || v.inexact(&roots, &v.certified()).any() {
            return None;
        }
        let tol = claims.iter().map(|c| claim_accuracy(v, c, opts.accuracy)).reduce(f64::min)?;
        let (scope, span, _) = judged_scope(v, &roots, v.motion);
        for claim in &claims {
            let inputs = v.doc.claim_motion_inputs(claim, None);
            if crate::motion::jumps(v, claim, &inputs, tol).is_some() || validate(v, claim, &roots, tol, opts.res, scope.clone(), span, known).is_some() {
                return None;
            }
        }
        let over = if bands.is_empty() { v.ctx.clone() } else { over_band(v, &bands) };
        let at_one_value = !over.p_spans.is_empty();
        let field = match &claims[..] {
            [one] if !bands.is_empty() => breaking(v, one),
            _ => None,
        };
        let inside = field.map(|f| (f, over.clone()));
        // Where each allowance only ever adds to what breaks the claim, all of it at once is every value.
        Some(match field.and_then(|f| extremes(v, &claims[0], f, &bands)) {
            Some((full, ends, thin)) => {
                let thinnest = super::deciding::at_ends(v, &claims[0], &bands, &thin);
                let ends = bands.iter().zip(ends).map(|(b, x)| (b.0 as u32, x)).collect();
                Prepared { claims: vec![full], roots, tol, over: v.ctx.clone(), at_one_value, inside, thinnest, ends }
            }
            None => Prepared { claims, roots, tol, over, at_one_value, inside, thinnest: None, ends: Vec::new() },
        })
    }

    /// Which way each allowance of each claim moves what breaks it, found for all of them at once: [`Prepared::of`] asks it
    /// of one at a time, and it is most of what preparing a large shape takes.
    pub(crate) fn ways_ahead(v: &mut ModelView, claims: &[Claim]) {
        let mut asks = Vec::with_capacity(claims.len());
        for claim in claims {
            let bands = banded_reads(v, &v.doc.claim_roots(claim));
            asks.extend(breaking(v, claim).map(|f| (f, bands.iter().map(|b| b.0 as u32).collect())));
        }
        v.param_ways_batch(&asks);
    }

    /// Whether what a search found breaks the one claim at every value of the allowances, not only at the one it was
    /// found at.
    pub(crate) fn at_every_value(&self, g: &ink_core::graph::Graph, found: &mut Proof) -> bool {
        let Some((f, over)) = &self.inside else { return false };
        let at = |t, params: &[(u32, f64)]| {
            let ranged = params.iter().filter(|(k, _)| over.p_spans.get(*k).is_some() && !over.p_spans.is_derived(*k));
            ranged.fold(Ctx { t, t_span: None, ..over.clone() }, |at, &(k, x)| at.with_param(k, (x, x)))
        };
        ball::confirm_penetration(g, *f, at, self.tol, found)
    }

    /// Confirm candidates on the original field when the search used a fuller shape.
    pub(crate) fn original(&self) -> Option<(u32, &Ctx)> {
        self.inside.as_ref().filter(|_| !self.ends.is_empty()).map(|(f, over)| (*f, over))
    }

    pub(crate) fn thinnest(&self) -> Option<&Claim> {
        self.thinnest.as_ref()
    }

    pub(crate) fn ends(&self) -> &[(u32, f64)] {
        &self.ends
    }

    pub(crate) fn claims(&self) -> &[Claim] {
        &self.claims
    }

    pub(crate) fn tol(&self) -> f64 {
        self.tol
    }

    pub(crate) fn at_one_value(&self) -> bool {
        self.at_one_value
    }

    pub(crate) fn moves(&self, v: &ModelView) -> bool {
        v.motion.is_some() && self.roots.iter().any(|&f| v.doc.g.depends_on_t(f))
    }

    pub(crate) fn at(&self, t: f64) -> Ctx {
        Ctx { t, t_span: None, ..self.over.clone() }
    }

    pub(crate) fn over(&self, span: (f64, f64)) -> Ctx {
        Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..self.over.clone() }
    }

    /// What a search found, as the answer: it rests on every field of every claim.
    pub(crate) fn finish(&self, v: &ModelView, mut c: Check) -> Check {
        if let (Some((f, over)), Some(held)) = (self.original(), &mut c.held) {
            held.confirm_near(&v.doc.g, f, over);
        }
        finished(v, &self.claims[0], &self.roots, c, self.tol, v.inexact(&self.roots, &v.certified()))
    }
}

/// The field that nothing may be deep inside, of a claim that is one.
fn breaking(v: &mut ModelView, claim: &Claim) -> Option<u32> {
    match *claim {
        Claim::Disjoint(a, b) => Some(v.doc.g.max(a, b)),
        Claim::Subset(a, b) => Some(subset_field(&mut v.doc.g, a, b)),
        _ => None,
    }
}

pub(crate) fn answer(c: Check, tol: f64, inexact: crate::Inexact, quantity: Option<crate::units::Quantity>, ranged: Vec<(u32, (f64, f64))>) -> Check {
    let c = if inexact.any() { c.estimate() } else { c };
    Check { inexact, quantity, ranged, ..c.settle(tol) }
}

pub(crate) fn claim_accuracy(v: &ModelView, claim: &Claim, given: Option<f64>) -> f64 {
    match claim.accuracy() {
        crate::Accuracy::Length => given.unwrap_or_else(|| parts_accuracy(v, claim).0),
        crate::Accuracy::Value if v.doc.shape_accuracy(claim) => given.unwrap_or_else(|| parts_accuracy(v, claim).0),
        crate::Accuracy::Value => given.unwrap_or(0.0),
        crate::Accuracy::Exact => 0.0,
    }
}

fn parts_accuracy(v: &ModelView, claim: &Claim) -> (f64, Vec<(String, f64)>) {
    if v.doc.bodies.iter().all(|b| v.doc.tolerance(&b.attrs).is_none()) {
        return (v.accuracy(), Vec::new());
    }
    finest(v.accuracy(), v.doc.claim_roots(claim).into_iter().flat_map(|f| v.doc.parts_of(f)))
}

pub fn finest(model: f64, parts: impl IntoIterator<Item = Option<(String, f64)>>) -> (f64, Vec<(String, f64)>) {
    let (mut declared, mut undeclared) = (Vec::new(), false);
    for p in parts {
        match p {
            Some(p) if !declared.contains(&p) => declared.push(p),
            Some(_) => {}
            None => undeclared = true,
        }
    }
    let tol = declared.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    match tol <= model || !undeclared {
        true if !declared.is_empty() => (tol, declared),
        _ => (model, Vec::new()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AccuracyBy {
    Claim,
    Run,
    Tolerance(Vec<(String, f64)>),
}

pub fn accuracy_by(v: &ModelView, c: &Claim, own: Option<f64>, run: Option<f64>) -> Option<AccuracyBy> {
    let length = c.accuracy_is_length() || v.doc.shape_accuracy(c);
    match (own, run) {
        (Some(_), _) => Some(AccuracyBy::Claim),
        _ if !length => None,
        (_, Some(_)) => Some(AccuracyBy::Run),
        _ => Some(parts_accuracy(v, c).1).filter(|parts| !parts.is_empty()).map(AccuracyBy::Tolerance),
    }
}

/// The note of a value asked against a threshold that is no fixed number. What the value shown is comes before why
/// its bounds leave it open; any other note of the answer's own stands.
pub(super) fn threshold_note(own: Option<&'static str>) -> Option<&'static str> {
    own.filter(|n| *n != super::deciding::BOUNDS_ACROSS).or(Some("the value checked is the expression minus its enclosed threshold, against zero"))
}
