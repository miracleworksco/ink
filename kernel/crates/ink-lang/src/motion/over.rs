use super::*;

// Ignore `t - provider_param`, which is local time since that provider's step moment.
pub(super) fn reads_t_itself(v: &ModelView, roots: &[u32]) -> bool {
    let g = &v.doc.g;
    let moment = |n: u32| matches!(g.nodes[n as usize], Node::Var(Var::Param(k)) if v.doc.solves.iter().any(|s| s.on_t && s.owns.contains(&(k as usize))));
    let (mut seen, mut stack) = (std::collections::HashSet::new(), roots.to_vec());
    while let Some(n) = stack.pop() {
        if !seen.insert(n) {
            continue;
        }
        match g.nodes[n as usize] {
            Node::Var(Var::T) => return true,
            Node::Bin(BinOp::Sub, a, b) if matches!(g.nodes[a as usize], Node::Var(Var::T)) && moment(b) => {}
            node => {
                let (children, len) = node.children();
                stack.extend(&children[..len]);
            }
        }
    }
    false
}

pub(super) enum Over {
    Shown,
    Not,
    Fails(Box<Check>),
}

pub(super) fn shown_over(v: &mut ModelView, claim: &Claim, bound: Option<u32>, s: (f64, f64), span: (f64, f64), opts: ClaimOptions) -> Over {
    let Claim::Value(f, cmp, limit) = *claim else {
        let k = v.t_param();
        let tk = v.doc.g.var(Var::Param(k));
        let g = &mut v.doc.g;
        let Some(asked) = with_nodes(claim, &mut |n| g.subst(n, &[(Var::T, tk)])) else { return Over::Not };
        let (ctx, motion, boxes) = (v.ctx.clone(), v.motion.take(), v.give_boxes(BETWEEN_BOXES));
        v.ctx.params[k as usize] = ink_core::eval::span_mid(s);
        v.ctx.p_spans = v.ctx.p_spans.clone().with_band(k, s);
        let r = claims::decide(v, asked, opts);
        (v.ctx, v.motion, v.search_boxes) = (ctx, motion, boxes);
        return match r {
            Ok(c) if c.status == Status::Holds => Over::Shown,
            Ok(c) if c.status == Status::Fails && c.accuracy.is_some() => Over::Fails(Box::new(Check { accuracy: None, ..c })),
            _ => Over::Not,
        };
    };
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let (node, limit) = match bound {
        Some(b) => (v.doc.g.sub(f, b), 0.0),
        None => (f, limit),
    };
    // What it reads is known no better between the moments than at them.
    let (band, errors) = (bands(v, &[node], v.ctx.t, span), errors(v, &[node]));
    let Some(mut over) = over_both(v, &band, &errors, Ctx { t_span: Some(s), ..v.ctx.clone() }) else { return Over::Not };
    let (tape, at) = (Tape::new(&v.doc.g, node), [interval::I::point(0.0); 3]);
    let holds = |iv| ink_kernel::ranged::Comparison { cmp, bound: limit, tol }.holds_on(iv);
    // Across a join (a clamp's end: no rate over the step) by cases too: a slope of either side in all its terms at
    // once. Plain bounds pair one term's side with another's, and a smoothstep's rate, 0 on both sides, reads as
    // several times its peak.
    let joined = || ink_kernel::motion::rate(&tape, &v.ctx, at, s).is_none();
    let shown = |ctx: &Ctx| holds(ink_core::eval::eval_interval(&tape, ctx, at, None));
    if shown(&over) || joined() && holds(ink_core::eval::eval_interval_cases(&tape, &over, at)) {
        return Over::Shown;
    }
    // A sampled trajectory can read t - midpoint several times with opposite signs.
    // Split time once, keeping the same sample and its full uncertainty on both halves.
    let mid = ink_core::eval::span_mid(s);
    if band.is_empty() && errors.is_empty() || !(s.0 < mid && mid < s.1) {
        return Over::Not;
    }
    for half in [(s.0, mid), (mid, s.1)] {
        over.t_span = Some(half);
        over.t = ink_core::eval::span_mid(half);
        if ink_kernel::stop::reached() || !shown(&over) {
            return Over::Not;
        }
    }
    Over::Shown
}

// Re-check a sampled failure with `t` as a point-span param so outward real bounds catch float cancellation.
pub(super) fn certified(v: &mut ModelView, claim: &Claim, bound: Option<u32>, c: Check, opts: ClaimOptions) -> Check {
    let roots = v.doc.claim_motion_inputs(claim, bound);
    if c.accuracy.is_none() || !roots.iter().any(|&f| v.doc.g.depends_on_t(f)) {
        return c;
    }
    let estimate = |c: Check| Check { accuracy: None, ..c };
    let k = v.t_param();
    let tk = v.doc.g.var(Var::Param(k));
    let g = &mut v.doc.g;
    let mut on = |n: u32| g.subst(n, &[(Var::T, tk)]);
    let Some(asked) = with_nodes(claim, &mut on) else { return estimate(c) };
    let asked = match (asked, bound.map(&mut on)) {
        (Claim::Value(f, cmp, _), Some(b)) => Claim::Value(v.doc.g.sub(f, b), cmp, 0.0),
        (_, Some(_)) => return estimate(c),
        (a, None) => a,
    };
    // What is known of where its parts lie holds of them so written too.
    let mut known = v.known.clone();
    if !known.is_empty() {
        let read = v.doc.g.reachable(&v.doc.claim_roots(claim));
        for (&f, pieces) in v.known.iter().filter(|(f, _)| read.contains(f)) {
            known.insert(v.doc.g.subst(f, &[(Var::T, tk)]), pieces.clone());
        }
    }
    std::mem::swap(&mut v.known, &mut known);
    let (ctx, motion) = (v.ctx.clone(), v.motion.take());
    let t = v.ctx.t;
    v.ctx.params[k as usize] = t;
    v.ctx.p_spans = v.ctx.p_spans.clone().with_band(k, (t, t));
    let r = claims::decide(v, asked, opts);
    (v.ctx, v.motion, v.known) = (ctx, motion, known);
    match r {
        Ok(r) if r.status == Status::Fails && r.accuracy.is_some() => Check { evidence: r.evidence, ..c },
        _ => estimate(c),
    }
}

/// How far what `roots` read may be, over its step at `t`, from what it reads there with parts that spin at rest: each width, and that reading.
fn bands(v: &ModelView, roots: &[u32], t: f64, span: (f64, f64)) -> Vec<(usize, f64, f64)> {
    let mut band: Vec<(usize, f64, f64)> = Vec::new();
    let solves = v.doc.solves_read(roots);
    for &i in &solves {
        let s = &v.doc.solves[i];
        let Some(p) = v.doc.ext[s.ext].form.provider(&v.doc) else { continue };
        if let Some((w, centre)) = p.band(&v.ctx.params, t, Some(span)) {
            band.extend(s.owns.iter().zip(w.into_iter().zip(centre)).map(|(&k, (w, c))| (k, w, c)));
        }
    }
    let read = v.doc.params_read(roots);
    band.retain(|b| read.contains(&b.0) && b.1 != 0.0);
    for b in band.iter_mut().filter(|b| solves.iter().any(|&i| v.doc.solves[i].reads.contains(&b.0))) {
        b.1 = f64::INFINITY;
    }
    band
}

/// How far the real values `roots` read may be from what they read, each way: a loss may move one just one way.
fn errors(v: &ModelView, roots: &[u32]) -> Vec<(usize, interval::I)> {
    let read = v.doc.params_read(roots);
    let mut errors = claims::error_intervals(v, roots, true).0;
    errors.extend(v.doc.allowances.iter().filter(|a| a.1 != 0.0 && read.contains(&a.0)).map(|&(k, w)| (k, interval::I::new(-w, w))));
    errors
}

/// `ctx` with those ranged over both. None where one has no end.
fn over_both(v: &ModelView, band: &[(usize, f64, f64)], errors: &[(usize, interval::I)], mut ctx: Ctx) -> Option<Ctx> {
    if !band.iter().all(|b| b.1.is_finite()) || !errors.iter().all(|e| e.1.is_finite()) {
        return None;
    }
    let within = |c: f64, e| interval::add_o(interval::I::point(c), e);
    let error = |k: usize| errors.iter().find(|e| e.0 == k).map_or(interval::I::point(0.0), |e| e.1);
    let spans: Vec<(u32, (f64, f64))> = band
        .iter()
        .map(|&(k, w, c)| (k, interval::add_o(within(c, interval::I::new(-w, w)), error(k))))
        .chain(errors.iter().filter(|e| !band.iter().any(|b| b.0 == e.0)).map(|&(k, e)| (k, within(v.ctx.params[k], e))))
        .map(|(k, b)| (k as u32, (b.lo, b.hi)))
        .collect();
    for &(k, _, c) in band {
        ctx.params[k] = c;
    }
    Some(Ctx { p_spans: ctx.p_spans.clone().with_derived(&spans), ..ctx })
}

pub(super) fn banded(v: &mut ModelView, claim: &Claim, roots: &[u32], t: f64, span: (f64, f64), opts: ClaimOptions) -> Option<Check> {
    let band = bands(v, roots, t, span);
    if band.is_empty() {
        return None;
    }
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let mut known = Vec::new();
    let x = match claim {
        Claim::Value(f, cmp, bound) => {
            known = errors(v, roots);
            let comparison = ink_kernel::ranged::Comparison { cmp: *cmp, bound: *bound, tol };
            let tape = Tape::new(&v.doc.g, *f);
            if let Some(over) = over_both(v, &band, &known, v.ctx.clone()) {
                let iv = ink_core::eval::eval_interval(&tape, &over, [interval::I::point(0.0); 3], None);
                if comparison.holds_on(iv) {
                    let worst = if matches!(cmp, crate::Cmp::Lt | crate::Cmp::Le) { iv.hi } else { iv.lo };
                    return Some(Check { accuracy: None, ..checked(Status::Holds, Evidence::Value(worst)) });
                }
            }
            let x = ink_core::eval::eval_point(&tape, &v.ctx, [0.0; 3]);
            let real = match known.is_empty() {
                true => Some(interval::I::point(x)),
                false => over_both(v, &[], &known, v.ctx.clone()).map(|over| ink_core::eval::eval_interval(&tape, &over, [interval::I::point(0.0); 3], None)),
            };
            if real.is_some_and(|iv| comparison.fails_on(iv)) {
                return Some(Check { accuracy: None, ..checked(Status::Fails, Evidence::Value(x)) });
            }
            Some(x)
        }
        _ => {
            let at = v.doc.claim_at(claim, None, &v.ctx);
            match claims::decide(v, at, opts) {
                Ok(c) if c.status == Status::Fails => return Some(c),
                _ => None,
            }
        }
    };
    let widths: Vec<String> = band.iter().map(|&(k, w, _)| format!("{} within {w:.6}", v.doc.params[k].name)).collect();
    let estimates = match known.is_empty() {
        true => String::new(),
        false => format!(
            ", the real value itself an estimate within a band of its own ({})",
            known.iter().map(|&(k, e)| format!("{} within {:.6}", v.doc.params[k].name, interval::mag(e))).collect::<Vec<_>>().join(", ")
        ),
    };
    let why = format!(
        "what it reads is set at the moment's real value, and over its step, with parts that spin read at rest, round, and a loss wherever it may fall, the real value within \
         a band of that ({}, in their units: motion.basis){estimates}: neither holding over that band nor failing at this moment's real value{}",
        widths.join(", "),
        x.map_or(String::new(), |x| format!(" ({x:.6})"))
    );
    Some(checked(Status::Unknown, Evidence::Unsolved(InkError::msg(why))))
}

pub(super) fn finish(deciding: Option<Check>, m: Motion, bound: bool, step: Option<f64>) -> Check {
    let status = Status::of(m.status);
    let c = deciding.unwrap_or_else(|| checked(status, Evidence::Stepped));
    let accuracy = c.accuracy.filter(|_| bound || status == Status::Fails);
    Check { status, accuracy, in_window: c.in_window.filter(|_| status == Status::Unknown), motion: Some(Stepped::of(m, bound, step)), ..c }
}

pub fn rigid_group(v: &ModelView, it: &crate::Item, span: (f64, f64)) -> Option<usize> {
    if claims::moves(v, &[it.shape], span) {
        return None;
    }
    let k = it.links.iter().rposition(|l| claims::moves(v, &l.at.entries(), span)).map_or(0, |i| i + 1);
    let bands = claims::banded_reads(v, &it.links[..k].iter().flat_map(|l| l.at.entries()).collect::<Vec<_>>());
    let over = Ctx { t_span: Some(span), ..claims::over_band(v, &bands) };
    it.links[..k].iter().all(|l| v.doc.isometry_over(&l.at, &over)).then_some(k)
}
