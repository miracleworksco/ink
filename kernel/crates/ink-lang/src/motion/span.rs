use super::*;

fn jacket(g: &ink_core::graph::Graph, mut f: u32) -> Option<u32> {
    let mut routed = false;
    while let Node::Tag(t, child) = g.nodes[f as usize] {
        routed |= g.tag_names[t as usize] == "routed-cable";
        f = child;
    }
    (routed && matches!(g.nodes[f as usize], Node::Lipschitz(..))).then_some(f)
}

/// The chord of a turning bow may include zero when read across a long span.
/// Subdivide time first, then bound space over each closed interval. This is
/// only an upper bound for numeric validation. Fall back to the usual search
/// if any piece is left open.
pub(crate) fn jacket_reach(v: &ModelView, f: u32) -> Option<crate::Reach> {
    use ink_kernel::query::{Extent, extent};
    let span = v.ctx.t_span?;
    let g = &v.doc.g;
    let f = jacket(g, f)?;
    if v.plane || span.0 >= span.1 || !g.depends_on_t(f) {
        return None;
    }
    let tape = std::sync::Arc::new(Tape::new(g, f));
    let window = v.doc.domain();
    let mut bounds = window;
    let covered = promise_over(&tape, &mut v.ctx.clone(), span, BETWEEN_ASKS, &mut |ctx| {
        match extent(&tape, ctx, window) {
            Extent::Bounded(lo, hi) => bounds = ink_core::v3::box_union(bounds, (lo, hi)),
            Extent::Empty => {}
            Extent::Unbounded | Extent::Stopped => return false,
        }
        true
    });
    covered.then_some(crate::Reach { lo: bounds.0, hi: bounds.1, whole: true, stopped: false })
}

/// Ask the cheaper overlap question when a moving jacket has a known slope.
/// At every point less than d from a negative point of f, f < slope * d.
/// The converse need not hold. Only outright separation proves the gap.
fn jacket_clear(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Option<Check> {
    let Claim::Clearance(a, b, gap) = *claim else { return None };
    let g = &v.doc.g;
    if !(gap > 0. && g.depends_on_t(a) && g.motion_reads(a).is_empty() && g.motion_reads(b).is_empty()) {
        return None;
    }
    let mut scope = crate::validity::scope(v);
    let f = jacket(g, v.doc.placement_of(a).filter(|p| p.at.preserves_distances(g, &scope)).map_or(a, |p| p.shape))?;
    // A cable tag only selects this search. The promise and its frame supply the bound.
    if !v.doc.solves_read(&[a, b]).is_empty() || !claims::banded_reads(v, &[a, b]).is_empty() {
        return None;
    }
    let Node::Lipschitz(_, k, frame) = g.nodes[f as usize] else { return None };
    let Node::Frame(xyz) = g.nodes[frame as usize] else { return None };
    let slope = g.as_const(k)?;
    let offset = interval::mul_up(slope, gap);
    if !(slope > 0. && offset > 0. && offset.is_finite()) || ink_core::graph::wild(offset) || xyz.map(Some) != [Var::X, Var::Y, Var::Z].map(|axis| g.var_node(axis)) {
        return None;
    }
    // A bow divides by its chord. Subdivide until its formula is known
    // to be real over every interval, as required for the slope promise.
    if !promise_over(&Tape::new(g, f), &mut scope, span, BETWEEN_ASKS, &mut |_| true) {
        return None;
    }
    let delta = v.doc.g.constant(offset);
    let grown = v.doc.g.sub(a, delta);
    let t0 = v.ctx.t;
    for part in apart::groups(v, b) {
        let probe = Claim::Disjoint(grown, part);
        let check = over_whole(v, &probe, None, span, opts, None).ok()?;
        v.set_moment(t0).ok()?;
        if !matches!(check, Ranged::Decided(c) if c.status == Status::Holds && c.held == Some(claims::Held::Outright)) {
            return None;
        }
    }
    Some(super::proven(span, "the wire stays clear even enlarged by the required gap"))
}

fn promise_over(tape: &Tape, scope: &mut Ctx, span: (f64, f64), pieces: usize, check: &mut impl FnMut(&Ctx) -> bool) -> bool {
    if ink_kernel::stop::reached() {
        return false;
    }
    scope.t = ink_core::eval::span_mid(span);
    scope.t_span = Some(span);
    if ink_core::eval::promise_valid(tape, scope, tape.ssa.len() - 1, [interval::I::ENTIRE; 3]) {
        return check(scope);
    }
    let (a, b) = span;
    let m = a.midpoint(b);
    pieces > 1 && a < m && m < b && promise_over(tape, scope, (a, m), pieces / 2, check) && promise_over(tape, scope, (m, b), pieces / 2, check)
}

pub(crate) fn over_span(v: &mut ModelView, claim: Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Asked<Check>, InkError> {
    let t0 = v.ctx.t;
    let bound = bound.filter(|&b| claims::reads_t(v, &[b]));
    Asked::Done(()).then(v, move |v, ()| {
        let rigid = crate::carried::over_span(v, &claim, bound, span, opts);
        v.set_moment(t0)?;
        if let Some(c) = rigid? {
            return Ok(Asked::Done(c));
        }
        let roots: Vec<u32> = v.doc.claim_roots(&claim).into_iter().chain(bound).collect();
        let solves = v.doc.solves_read(&roots);
        let solved = solves.iter().any(|&i| v.doc.solves[i].on_t);
        if bound.is_none()
            && !solved
            && let Some(check) = belts::clear(v, &claim, span)
        {
            return Ok(Asked::Done(check));
        }
        if bound.is_none()
            && !solved
            && let Some(check) = sockets::clear(v, &claim, span)
        {
            return Ok(Asked::Done(check));
        }
        if bound.is_none()
            && !solved
            && let Some(check) = chains::supported(v, &claim, span, opts.accuracy.unwrap_or(0.0))
        {
            return Ok(Asked::Done(check));
        }
        if bound.is_none()
            && !solved
            && let Some(check) = rollers::clear(v, &claim, span)
        {
            return Ok(Asked::Done(check));
        }
        if !opts.beside && bound.is_none() && !solved {
            let short = apart::distant(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = short? {
                return Ok(Asked::Done(c));
            }
            let still = chains::clear(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = still? {
                return Ok(Asked::Done(c));
            }
        }
        if !opts.beside && bound.is_none() && !solved {
            let clear = jacket_clear(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = clear {
                return Ok(Asked::Done(c));
            }
            let apart = apart::by_motion(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = apart? {
                return Ok(Asked::Done(c));
            }
        }
        if !opts.beside && bound.is_none() && !solved {
            let still = as_standing(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = still? {
                return Ok(Asked::Done(c));
            }
        }
        if !opts.beside && bound.is_none() && !solved {
            let spun = spun::as_spun(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = spun? {
                return Ok(Asked::Done(c));
            }
        }
        if !opts.beside && bound.is_none() && !solved && !roots.iter().any(|&r| !v.doc.g.motion_reads(r).is_empty()) {
            let still = exact_still(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = still? {
                return Ok(Asked::Done(c));
            }
        }
        let keep = |sampled: Check, why: String, answer: Option<Check>| Check {
            motion: sampled.motion.map(|s| Stepped { left: Some(why), left_answer: answer.map(Box::new), ..s }),
            ..sampled
        };
        if opts.beside && !solved {
            let r = over_whole(v, &claim, bound, span, opts, proven);
            v.set_moment(t0)?;
            let finish_left = move |v: &mut ModelView, claim: Claim, roots: Vec<u32>, why: String, answer: Option<Check>| -> Result<Check, InkError> {
                // A moment already seen too close to call rules out a yes, not a clash at another: the rest is searched for one.
                let open = match opts.level {
                    Some(t) => v.afresh(|v| at_one(v, &claim, t, ClaimOptions { beside: false, ..opts }))?.filter(|c| !c.stopped()),
                    None => None,
                };
                if open.as_ref().is_some_and(|c| c.status == Status::Fails) {
                    return Ok(open.expect("a failure"));
                }
                let at_moments = |v: &mut ModelView| measured(v, claim.clone(), bound, span, ClaimOptions { beside: false, ..opts });
                let mut sampled = at_moments(v);
                if sampled.status == Status::Unknown && open.is_none() && !v.known.is_empty() && !ink_kernel::stop::reached() {
                    // (One of many hard ones, only where that settles the moment it was first left open at.)
                    let first = sampled.motion.as_ref().and_then(|m| m.motion.undecided.first()).map(|s| s.0);
                    if !hurried(v) || first.is_some_and(|t| matches!(v.afresh(|v| at_one(v, &claim, t, ClaimOptions { beside: false, ..opts })), Ok(None))) {
                        sampled = v.afresh(at_moments);
                    }
                }
                v.set_moment(t0)?;
                if sampled.status == Status::Fails && sampled.accuracy.is_some() {
                    return Ok(sampled);
                }
                let limit = answer.as_ref().is_some_and(|a| at_limit(&a.evidence));
                let left = match open {
                    Some(open) => with_moments(open, sampled),
                    None => keep(sampled, why, answer),
                };
                if !stepped_on(&claim, &left) {
                    return Ok(left);
                }
                let c = between(v, &claim, &roots, bound, span, ClaimOptions { beside: false, ..opts }, left, limit, proven);
                v.set_moment(t0)?;
                c
            };
            // What one search beside others leaves is asked further only once each of them has had its own: the
            // rest is searched here, one claim at a time, and a hard one would hold up all that wait for it.
            let after = move |v: &mut ModelView, claim: Claim, roots: Vec<u32>, why: String, answer: Option<Check>, more: Option<Resolve>| -> Result<Check, InkError> {
                let m = Motion { stopped: 1, ..Motion::none(ink_kernel::ranged::Status::Unknown, span) };
                let base = answer.clone().unwrap_or_else(|| checked(Status::Unknown, Evidence::Unproven(why.clone())));
                let open = Check { status: Status::Unknown, accuracy: None, motion: Some(Stepped { left: Some(why.clone()), ..Stepped::of(m, false, None) }), ..base };
                v.upgrades.push(Upgrade {
                    start: Box::new(move |v| {
                        let c = match more.map_or(Ok(None), |more| more(v))? {
                            Some(c) => c,
                            None => finish_left(v, claim.clone(), roots, why, answer)?,
                        };
                        Ok(claims::finish_later(v, &claim, bound, c, opts))
                    }),
                });
                Ok(open)
            };
            return match r? {
                Ranged::Decided(c) => Ok(Asked::Done(c)),
                Ranged::Left(why, answer) => Ok(Asked::Done(after(v, claim, roots, why, answer, None)?)),
                Ranged::Wait(search, whole, read, witness_scope, charged, wait_mode) => {
                    let k_t = v.t_param();
                    let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
                    let asked_in = (search.tape.clone(), search.ctx.clone());
                    // Only what a search is asked by t itself tells a moment of the motion.
                    let meets = matches!(witness_scope, WitnessScope::Moment { .. });
                    let (first, met) = (Search { meets, ..search.clone() }, claim.clone());
                    let rest = move |v: &mut ModelView, found: Found| {
                        let whole = found.whole.unwrap_or(whole);
                        let Some(p) = found.proof else {
                            let c = claims::checked(Status::Unknown, claims::Evidence::Stopped);
                            return Ok(Asked::Done(after(v, claim, roots, "the time limit stopped the bounds search".into(), Some(c), None)?));
                        };
                        let why = "with t ranged over the span the search left it undecided".to_string();
                        use ink_kernel::ranged::Status as S;
                        if whole && (p.status() == S::Proven || p.status() == S::Disproven && matches!(wait_mode, WaitMode::Normal)) {
                            let c = in_steps_share(v, |v| {
                                resolve_wait(v, &claim, bound, span, t0, opts, proven, p, whole, read, &witness_scope, charged, &asked_in, wait_mode, still_exact)
                            })?;
                            if let Some(c) = c {
                                return Ok(Asked::Done(c));
                            }
                            return Ok(Asked::Done(after(v, claim, roots, why, None, None)?));
                        }
                        let limit_ev = claims::in_window(Status::of(p.status()), whole, witness_scope.undecided(v, Evidence::Empty(p.clone())));
                        let asked = claim.clone();
                        let more: Resolve = Box::new(move |v| {
                            in_steps_share(v, |v| {
                                resolve_wait(v, &asked, bound, span, t0, opts, proven, p, whole, read, &witness_scope, charged, &asked_in, wait_mode, still_exact)
                            })
                        });
                        Ok(Asked::Done(after(v, claim, roots, why, Some(limit_ev), Some(more))?))
                    };
                    Ok(Asked::Wait(
                        first,
                        Box::new(move |v, found| match found.meets {
                            Some(t) => Ok(match clash_at(v, &met, t, span, opts) {
                                Some(c) => Asked::Done(c),
                                None => Asked::Wait(search, Box::new(rest)),
                            }),
                            None => rest(v, found),
                        }),
                    ))
                }
            };
        }
        let beside = opts.beside;
        let opts = ClaimOptions { beside: false, ..opts };
        // Contact and threaded pairs can have a much cheaper proof in the moving
        // frame than at even one world pose. Only change the order of the
        // two searches. Keep the ranged result if we need a witness hunt.
        let early = if !solved && (matches!(claim, Claim::Touches(..)) || matches!(claim, Claim::Disjoint(..)) && helical_pair(&v.doc.g, &roots)) {
            let r = over_whole(v, &claim, bound, span, opts, proven);
            v.set_moment(t0)?;
            match r? {
                Ranged::Decided(c) => return Ok(Asked::Done(c)),
                left => Some(left),
            }
        } else {
            None
        };
        let sampled = measured(v, claim.clone(), bound, span, opts);
        v.set_moment(t0)?;
        if sampled.status == Status::Fails && sampled.accuracy.is_some() && !solved {
            return Ok(Asked::Done(sampled));
        }
        let over = move |v: &mut ModelView, claim: &Claim, sampled: Check| -> Result<Check, InkError> {
            let r = early.map_or_else(|| over_whole(v, claim, bound, span, opts, proven), Ok);
            v.set_moment(t0)?;
            Ok(match r? {
                Ranged::Decided(c) => c,
                Ranged::Left(why, answer) if stepped_on(claim, &sampled) => {
                    let limit = answer.as_ref().is_some_and(|a| at_limit(&a.evidence));
                    let c = between(v, claim, &roots, bound, span, opts, keep(sampled, why, answer), limit, proven);
                    v.set_moment(t0)?;
                    c?
                }
                Ranged::Left(why, answer) => keep(sampled, why, answer),
                Ranged::Wait(..) => unreachable!("only beside other searches is t ranged searched apart"),
            })
        };
        // A hold settles the pair and cancels its deferred search. If every solve that reads t is a condition,
        // the field can be searched between samples. Finish that search before reporting a hold.
        let needs_intervals = sampled.status == Status::Holds && apart(&claim) && solves.iter().all(|&i| !v.doc.solves[i].on_t || v.doc.is_conditional(i));
        if beside && !needs_intervals && !ink_kernel::stop::reached() {
            let first = keep(sampled.clone(), "t ranged is tried once every pair has an answer, with the time left: it did not decide it".into(), None);
            v.upgrades.push(Upgrade { start: Box::new(move |v| over(v, &claim, sampled).map(|c| claims::finish_later(v, &claim, bound, c, opts))) });
            return Ok(Asked::Done(first));
        }
        Ok(Asked::Done(over(v, &claim, sampled)?))
    })
}

/// What `open` says of the moment it was left undecided at, over the moments `sampled` asked as well.
fn with_moments(mut open: Check, sampled: Check) -> Check {
    if let (Some(o), Some(s)) = (&mut open.motion, sampled.motion) {
        o.step = s.step;
        o.motion.steps += s.motion.steps;
        o.motion.stopped += s.motion.stopped;
        o.motion.undecided.extend(s.motion.undecided);
        o.motion.undecided.sort_by(|a, b| a.0.total_cmp(&b.0));
        o.motion.undecided.dedup();
    }
    open
}

/// Whether so little may be read for each of so many hard questions that none is asked in more than one way: a machine of
/// hundreds of them is told of all, and no one takes minutes to be asked again what it did not say.
pub(super) fn hurried(v: &ModelView) -> bool {
    v.most_boxes <= HURRIED
}

const HURRIED: usize = 1 << 12;

/// The rest of what a finished search may still settle.
type Resolve = Box<dyn FnOnce(&mut ModelView) -> Result<Option<Check>, InkError> + Send>;

#[allow(clippy::too_many_arguments)]
fn resolve_wait(
    v: &mut ModelView,
    asked: &Claim,
    bound: Option<u32>,
    span: (f64, f64),
    t0: f64,
    opts: ClaimOptions,
    proven: Option<ProvenBox>,
    p: ink_kernel::ranged::Proof,
    whole: bool,
    read: Vec<(u32, (f64, f64))>,
    witness_scope: &WitnessScope,
    charged: f64,
    asked_in: &(std::sync::Arc<Tape>, Ctx),
    wait_mode: WaitMode,
    still_exact: bool,
) -> Result<Option<Check>, InkError> {
    match wait_mode {
        WaitMode::Combined { asked: combined_claim, through } => {
            if p.status() == ink_kernel::ranged::Status::Proven && whole {
                let c =
                    Check { ranged: read, held: Some(claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..claims::in_window(Status::Holds, true, Evidence::Empty(p)) };
                if let Ranged::Decided(c) = decided(c, v.t_param(), span, false) {
                    return Ok(Some(c));
                }
            }
            let alone = ClaimOptions { beside: false, ..opts };
            if !ink_kernel::stop::reached() {
                let r = ranged_as_read(v, &combined_claim, None, span, ClaimOptions { in_pieces: true, through, ..alone }, None);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r?
                    && c.status == Status::Holds
                {
                    let c = Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..c };
                    return Ok(Some(c));
                }
            }
            if !hurried(v) && !ink_kernel::stop::reached() {
                let r = ranged_as_read(v, asked, bound, span, alone, proven);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r? {
                    return Ok(Some(c));
                }
            }
            Ok(None)
        }
        WaitMode::Banded => {
            if p.status() == ink_kernel::ranged::Status::Proven && whole {
                let (held, note) = match witness_scope {
                    WitnessScope::Drive(_) => {
                        let held = held_beside(v, &p, asked_in, None).map(|h| match h.charged(charged) {
                            claims::Held::Outright => claims::Held::Outright,
                            claims::Held::ToAccuracy { .. } => claims::Held::ToAccuracy { near: None },
                            h @ claims::Held::SetAside { .. } => h,
                        });
                        (held, Some(DRIVE))
                    }
                    WitnessScope::Moment { world, periodic } => {
                        let held = held_beside(v, &p, asked_in, world.as_ref()).map(|h| h.charged(charged));
                        (held, (*periodic).then_some(DRIVE))
                    }
                };
                let c = Check { ranged: read, held, note, ..claims::in_window(Status::Holds, true, Evidence::Empty(p)) };
                if let Ranged::Decided(c) = decided(c, v.t_param(), span, false) {
                    return Ok(Some(c));
                }
            }
            if !hurried(v) && !ink_kernel::stop::reached() {
                let alone = ClaimOptions { beside: false, ..opts };
                let r = ranged_as_read(v, asked, bound, span, alone, proven);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r? {
                    return Ok(Some(c));
                }
            }
            Ok(None)
        }
        WaitMode::Normal => {
            let resolved = (|| -> Option<Check> {
                let (evidence, held, note) = match witness_scope {
                    WitnessScope::Drive(_) if p.status() == ink_kernel::ranged::Status::Proven => {
                        let held = held_beside(v, &p, asked_in, None).map(|h| match h.charged(charged) {
                            claims::Held::Outright => claims::Held::Outright,
                            claims::Held::ToAccuracy { .. } => claims::Held::ToAccuracy { near: None },
                            h @ claims::Held::SetAside { .. } => h,
                        });
                        (Evidence::Empty(p.clone()), held, Some(DRIVE))
                    }
                    WitnessScope::Drive(d) if p.status() == ink_kernel::ranged::Status::Disproven => (d.confirmed(v, asked, bound, Evidence::Empty(p.clone()))?, None, None),
                    WitnessScope::Drive(_) => return None,
                    WitnessScope::Moment { world, periodic } => {
                        let held = held_beside(v, &p, asked_in, world.as_ref()).map(|h| h.charged(charged));
                        let evidence = match world {
                            Some(w) if p.status() != ink_kernel::ranged::Status::Unknown => w.confirmed(v, Evidence::Empty(p.clone()))?,
                            _ => Evidence::Empty(p.clone()),
                        };
                        let note = (*periodic && p.status() == ink_kernel::ranged::Status::Proven).then_some(DRIVE);
                        (evidence, held, note)
                    }
                };
                let c = Check { ranged: read, held, note, ..claims::in_window(Status::of(p.status()), whole, evidence) };
                match decided(c, v.t_param(), span, false) {
                    Ranged::Decided(c) => Some(c),
                    _ => None,
                }
            })();
            if let Some(c) = resolved {
                return Ok(Some(c));
            }
            if !still_exact && !hurried(v) && !ink_kernel::stop::reached() {
                let alone = ClaimOptions { beside: false, ..opts };
                let near = ranged_near(v, asked, bound, span, alone);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = near? {
                    return Ok(Some(c));
                }
            }
            Ok(None)
        }
    }
}

// A scheduling hint only. The kernel has to prove the rotation and phase
// relation on the actual fields with all parameter spans in effect.
fn helical_pair(g: &ink_core::graph::Graph, roots: &[u32]) -> bool {
    let (mut folded, mut angles, mut wrapped) = (false, 0, false);
    for n in g.reachable(roots) {
        match g.nodes[n as usize] {
            Node::Un(UnOp::Floor, _) => folded = true,
            Node::Bin(BinOp::Atan2, y, x) => {
                angles += 1;
                wrapped |= matches!(g.nodes[y as usize], Node::Un(UnOp::Abs, _)) && matches!(g.nodes[x as usize], Node::Bin(BinOp::Add, ..));
            }
            _ => {}
        }
    }
    folded && wrapped && angles >= 3
}

const BETWEEN_ASKS: usize = 64;

const PERIOD_PIECES: usize = 16;

// A cover is only as strong as its weakest piece. A near point belongs to
// one piece, and an estimate in any piece makes the whole an estimate.
fn include_hold(total: &mut Check, piece: &Check) {
    use claims::Held;
    // A piece's bounds describe only that piece. Keep existential witnesses
    // so the drive can confirm them at a real moment in the world.
    if !matches!(total.evidence, Evidence::Overlaps(..) | Evidence::Touches { .. }) {
        total.evidence = Evidence::Stepped;
    }
    total.accuracy = total.accuracy.zip(piece.accuracy).map(|(a, b)| a.max(b));
    total.held = match (&total.held, &piece.held) {
        (Some(Held::Outright), Some(Held::Outright)) => Some(Held::Outright),
        (Some(_), Some(_)) => Some(Held::ToAccuracy { near: None }),
        _ => None,
    };
}

pub(super) fn in_pieces(v: &mut ModelView, asked: &Claim, opts: ClaimOptions, k: u32, window: (f64, f64), world_reach: Option<(u32, crate::Reach)>) -> Result<Check, InkError> {
    let boxes = v.give_boxes(ink_kernel::query::BOXES / PERIOD_PIECES);
    let at = |i: usize| if i == PERIOD_PIECES { window.1 } else { window.0 + (window.1 - window.0) * i as f64 / PERIOD_PIECES as f64 };
    if let Some(total) = in_pieces_parallel(v, asked, opts, k, world_reach, at) {
        v.search_boxes = boxes;
        v.ctx.p_spans.narrow(k, window);
        v.ctx.params[k as usize] = ink_core::eval::span_mid(window);
        v.ctx.derive();
        return Ok(total);
    }
    let mut held = None;
    let mut ended = None;
    for i in 0..PERIOD_PIECES {
        let piece = (at(i), at(i + 1));
        v.ctx.p_spans.narrow(k, piece);
        v.ctx.params[k as usize] = ink_core::eval::span_mid(piece);
        v.ctx.derive();
        if let Some((target, r)) = world_reach {
            v.seed_reach(target, r);
        }
        match claims::decide(v, asked.clone(), opts) {
            Ok(c) if c.status == Status::Holds => match &mut held {
                Some(total) => include_hold(total, &c),
                None => held = Some(c),
            },
            other => {
                ended = Some(other);
                break;
            }
        }
    }
    v.search_boxes = boxes;
    v.ctx.p_spans.narrow(k, window);
    v.ctx.params[k as usize] = ink_core::eval::span_mid(window);
    v.ctx.derive();
    match ended {
        Some(other) => other,
        None => Ok(held.expect("a piece")),
    }
}

/// Parallel evaluation of all `PERIOD_PIECES` sub-intervals for pure `Disjoint`/`Subset`
/// claims with no banded reads. Only returns `Some` when every piece is proven clear; any
/// non-proven piece falls back cleanly to the serial loop for exact witness/unknown handling.
fn in_pieces_parallel(v: &mut ModelView, asked: &Claim, opts: ClaimOptions, k: u32, world_reach: Option<(u32, crate::Reach)>, at: impl Fn(usize) -> f64) -> Option<Check> {
    use rayon::prelude::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    if v.plane || ink_kernel::stop::reached() {
        return None;
    }
    let roots = v.doc.claim_roots(asked);
    if !claims::banded_reads(v, &roots).is_empty() {
        return None;
    }
    let (node, except, reach_target) = match *asked {
        Claim::Disjoint(a, b) => {
            if matches!(v.doc.g.nodes[v.doc.g.peel_tags(a) as usize], Node::Read(..)) && matches!(v.doc.g.nodes[v.doc.g.peel_tags(b) as usize], Node::Read(..)) {
                return None;
            }
            let f = v.doc.g.max(a, b);
            (f, None, f)
        }
        Claim::Subset(a, b) => (claims::subset_field(&mut v.doc.g, a, b), Some((a, b)), claims::subset_reach(a, b)),
        _ => return None,
    };
    let tol = claims::claim_accuracy(v, asked, opts.accuracy);
    let proof_opts = v.proof_options(opts.res, tol);
    let domain = v.doc.domain();
    let seeded = world_reach.filter(|&(target, _)| target == reach_target).map(|(_, r)| r);
    let (tape, except_tapes, reach_tape) = match seeded {
        Some(r) => {
            let clip = v.clip_to(node, r);
            let tape = Arc::new(Tape::new(&v.doc.g, clip));
            let except = except.map(|(a, b)| {
                let ca = v.clip_to(a, r);
                ink_kernel::query::Except { a: Arc::new(Tape::new(&v.doc.g, ca)), b: Arc::new(Tape::new(&v.doc.g, b)) }
            });
            (tape, except, None)
        }
        None => {
            let tape = Arc::new(Tape::new(&v.doc.g, node));
            let except = except.map(|(a, b)| ink_kernel::query::Except { a: Arc::new(Tape::new(&v.doc.g, a)), b: Arc::new(Tape::new(&v.doc.g, b)) });
            let reach_tape = if reach_target == node { tape.clone() } else { Arc::new(Tape::new(&v.doc.g, reach_target)) };
            (tape, except, Some(reach_tape))
        }
    };
    let mut ctxs: Vec<Ctx> = Vec::with_capacity(PERIOD_PIECES);
    for i in 0..PERIOD_PIECES {
        let piece = (at(i), at(i + 1));
        let mut c = v.ctx.clone();
        c.p_spans.narrow(k, piece);
        c.params[k as usize] = ink_core::eval::span_mid(piece);
        c.derive();
        ctxs.push(c);
    }
    let failed = AtomicBool::new(false);
    let run_piece = |ctx: &Ctx| -> Option<Check> {
        if failed.load(Relaxed) || ink_kernel::stop::reached() {
            return None;
        }
        let r = match seeded {
            Some(r) => r,
            None => crate::reach_of(reach_tape.as_ref().expect("reach tape"), domain, ctx),
        };
        if r.stopped || !r.whole {
            failed.store(true, Relaxed);
            return None;
        }
        let p = ink_kernel::ranged::prove_except(&tape, except_tapes.as_ref(), ctx, r.lo, r.hi, &proof_opts);
        if p.stopped() || p.status() != ink_kernel::ranged::Status::Proven {
            failed.store(true, Relaxed);
            return None;
        }
        let points = if p.exact { Vec::new() } else { claims::Held::scoped(&p, &tape, ctx) };
        let held = Some(claims::Held::confirmed_at(p.exact, points, &tape, ctx));
        Some(Check { held, accuracy: Some(tol), ..claims::emptied(p, true) })
    };
    let results: Vec<Option<Check>> = if ink_kernel::runners::here() { ink_kernel::runners::each(&ctxs, run_piece) } else { ctxs.par_iter().map(run_piece).collect() };
    if results.iter().any(Option::is_none) {
        return None;
    }
    let mut total: Option<Check> = None;
    for c in results.into_iter().flatten() {
        match &mut total {
            Some(acc) => include_hold(acc, &c),
            None => total = Some(c),
        }
    }
    let mut total = total?;
    total.ranged = v.ranged_reads(&roots);
    Some(total)
}

const BETWEEN_FAR: f64 = 16.0;

fn at_limit(e: &Evidence) -> bool {
    use ink_kernel::query::{Ended, Verdict};
    let limit = |v: &Verdict| matches!(v, Verdict::Unknown { ended: Ended::Limit, .. });
    match e {
        Evidence::Empty(p) | Evidence::Overlaps(p, _) => limit(&p.verdict),
        Evidence::Print(p) => limit(&p.verdict),
        Evidence::ClearanceSearch { verdict, .. } => limit(verdict),
        Evidence::Touches { overlap, gap } => at_limit(overlap) || at_limit(gap),
        _ => false,
    }
}

pub(super) const BETWEEN_FIRST: usize = 4;

pub(super) const BETWEEN_BOXES: usize = 1 << 13;

/// Whether steps between its moments may settle what they left: for a yes, where they all held; else for a clash
/// alone, where one was too close to call.
fn stepped_on(claim: &Claim, left: &Check) -> bool {
    (left.status == Status::Holds || left.status == Status::Unknown && apart(claim)) && left.motion.as_ref().is_some_and(|s| s.basis.is_none())
}

/// A claim whose search can be run beside others.
fn apart(claim: &Claim) -> bool {
    matches!(claim, Claim::Disjoint(..) | Claim::Subset(..))
}

/// What a claim is given over its whole motion, and over each step of it where that left it open. A search costs about in
/// proportion to the motion it covers, so a pair the steps settle (teeth meshing over a turn) costs about the same in
/// one search or in steps, and one they do not has spent little on finding out.
const STEP_BOXES: usize = ink_kernel::query::BOXES / 8;

/// A clearance is searched over one step after another, not side by side, so stopping short of an answer over the whole
/// costs far more than going on: it is given all its boxes there.
fn over_whole(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Ranged, InkError> {
    let ask = |v: &mut ModelView| ranged(v, claim, bound, span, opts, proven);
    if apart(claim) { in_steps_share(v, ask) } else { ask(v) }
}

fn in_steps_share<T>(v: &mut ModelView, ask: impl FnOnce(&mut ModelView) -> T) -> T {
    let boxes = v.search_boxes;
    v.search_boxes = boxes.min(STEP_BOXES);
    let r = ask(v);
    v.search_boxes = boxes;
    r
}

/// `claim` over each of `steps`, their searches run side by side: one search alone keeps few threads busy.
/// A step that refutes it ends them all, and those after it say nothing.
#[allow(clippy::too_many_arguments)]
fn over_steps(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    bound: Option<u32>,
    steps: &[(f64, f64)],
    opts: ClaimOptions,
    validated: Option<f64>,
    proven: Option<ProvenBox>,
) -> Result<Vec<Ranged>, InkError> {
    let refuted = |r: &Ranged| matches!(r, Ranged::Decided(c) if c.status != Status::Holds);
    let t0 = v.ctx.t;
    let mut out = Vec::with_capacity(steps.len());
    let (mut searches, mut waits) = (Vec::new(), Vec::new());
    for (i, &s) in steps.iter().enumerate() {
        // The search needs only a varying bound, but validation still needs
        // every original input, including the expression for a fixed distance.
        let r = if let Some(tol) = validated
            && let Some(c) = claims::validate(v, claim, roots, tol, opts.res, Ctx { t_span: Some(s), ..v.ctx.clone() }, Some(s), None)
        {
            match c.evidence {
                Evidence::Outside(why) => Ranged::Left(why, None),
                _ => Ranged::Decided(c),
            }
        } else if let Some((travel, own)) = sweeps(v, roots, s, BETWEEN_FAR) {
            Ranged::Left(
                format!("a body it reads travels {travel:.1} within the step, over {BETWEEN_FAR} times its size ({own:.2}): further than the search a step is given follows"),
                None,
            )
        } else {
            ranged_whole(v, claim, bound, s, ClaimOptions { beside: apart(claim), ..opts }, proven)?
        };
        let end = refuted(&r);
        out.push(match r {
            Ranged::Wait(search, whole, read, scope, charged, mode) => {
                searches.push(search);
                waits.push((i, whole, read, scope, charged, mode));
                Ranged::Left(String::new(), None)
            }
            r => r,
        });
        if end {
            return Ok(out);
        }
    }
    let k_t = v.t_param();
    let ran = ink_kernel::runners::each(&searches, |s| s.run());
    for ((search, found), (i, whole, read, scope, charged, mode)) in searches.into_iter().zip(ran).zip(waits) {
        let whole = found.whole.unwrap_or(whole);
        let Some(p) = found.proof else {
            out[i] = Ranged::Left("the time limit stopped the bounds search".into(), Some(checked(Status::Unknown, Evidence::Stopped)));
            continue;
        };
        let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
        let open = claims::in_window(Status::of(p.status()), whole, scope.undecided(v, Evidence::Empty(p.clone())));
        let clash = p.disproven();
        let c = resolve_wait(v, claim, bound, steps[i], t0, opts, proven, p, whole, read, &scope, charged, &(search.tape, search.ctx), mode, still_exact)?;
        out[i] = match c {
            Some(c) => Ranged::Decided(c),
            // A clash not confirmed where it was found is looked for again in the world.
            None if clash => ranged_whole(v, claim, bound, steps[i], opts, proven)?,
            None => Ranged::Left("with t ranged over the span the search left it undecided".into(), Some(open)),
        };
        if refuted(&out[i]) {
            break;
        }
    }
    Ok(out)
}

// A sampled hold or a range refusal contributes no proof between moments.
#[allow(clippy::too_many_arguments)]
pub(crate) fn between(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    bound: Option<u32>,
    span: (f64, f64),
    opts: ClaimOptions,
    prior: Check,
    limit: bool,
    proven: Option<ProvenBox>,
) -> Result<Check, InkError> {
    let outside = matches!(prior.evidence, Evidence::Outside(_));
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let mut moments = claims::samples(span);
    moments.dedup();
    let steps: Vec<(f64, f64)> = moments.windows(2).map(|w| (w[0], w[1])).collect();
    // Its first steps lie all along the motion: it may be hard to settle in one part of it only.
    let stride = steps.len().div_ceil(BETWEEN_FIRST).max(1);
    let mut todo: std::collections::VecDeque<(f64, f64)> = (0..stride).flat_map(|k| steps.iter().skip(k).step_by(stride)).copied().collect();
    let (mut asks, mut gaps, mut last) = (0, Vec::new(), None);
    // Too close to call at some moment, no step over it holds: the steps are searched for a clash alone.
    let open = prior.status != Status::Holds && !outside;
    // (A hunt takes longer than all else a hard pair is asked, and finds next to none: one of many goes without.)
    if open && hurried(v) {
        return Ok(prior);
    }
    let mut hunt = open;
    if !outside
        && !hunt
        && !hurried(v)
        && !ink_kernel::stop::reached()
        && let Ranged::Decided(c) = over_whole(v, claim, bound, span, ClaimOptions { in_pieces: true, ..opts }, proven)?
    {
        return Ok(c);
    }
    let boxes = v.search_boxes;
    // One told to be brief is asked at half as many.
    let most = if v.most_boxes < STEP_BOXES { BETWEEN_ASKS / 2 } else { BETWEEN_ASKS };
    let first = todo.len();
    let (mut held, mut left) = (0, 0);
    let mut cover = Check { held: Some(claims::Held::Outright), ..checked(Status::Holds, Evidence::Stepped) };
    // A few steps go first (of one told to be brief, one). Where any holds, all there are follow, side by side; where none does, the rest are only
    // searched for a clash.
    while !ink_kernel::stop::reached() && !todo.is_empty() {
        hunt |= asks > 0 && held == 0;
        // (Of one told to be brief, as many steps are to hold as are left open, or it is a motion left open.)
        if asks >= most || hurried(v) && left > held || !hunt && first + 2 * left > BETWEEN_ASKS || hunt && !apart(claim) {
            gaps.extend(todo.drain(..));
            break;
        }
        let n = if asks == 0 && !hunt { if hurried(v) { 1 } else { BETWEEN_FIRST } } else { most - asks };
        let steps: Vec<(f64, f64)> = todo.drain(..n.min(todo.len())).collect();
        asks += steps.len();
        v.give_boxes(if hunt { BETWEEN_BOXES.min(boxes / 16) } else { STEP_BOXES });
        let found = over_steps(v, claim, roots, bound, &steps, opts, outside.then_some(tol), proven);
        v.search_boxes = boxes;
        for (s, r) in steps.into_iter().zip(found?) {
            match r {
                Ranged::Decided(c) if c.status == Status::Holds => {
                    include_hold(&mut cover, &c);
                    held += 1;
                }
                Ranged::Decided(mut c) => {
                    // One step refutes the full claim. A deeper clash may be found in another step.
                    if let Some(m) = &mut c.motion {
                        m.motion.span = span;
                    }
                    if let Some((_, time)) = c.ranged.iter_mut().find(|(k, _)| Some(*k) == v.t_param) {
                        *time = span;
                    }
                    return Ok(c);
                }
                Ranged::Left(w, a) => {
                    left += 1;
                    let mid = ink_core::eval::span_mid(s);
                    match !hunt && s.0 < mid && mid < s.1 {
                        true => todo.extend([(s.0, mid), (mid, s.1)]),
                        false => gaps.push(s),
                    }
                    last = Some((w, a));
                }
                Ranged::Wait(..) => unreachable!("each step's search was run"),
            }
        }
    }
    if open {
        return Ok(prior);
    }
    gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let joined = join_gaps(gaps);
    // Only a deadline leaves work in the queue. Count the intervals we
    // report, keeping them separate from gaps that were actually examined.
    if !todo.is_empty() {
        todo.make_contiguous().sort_by(|a, b| a.0.total_cmp(&b.0));
        let stopped = join_gaps(todo);
        let mut step = prior.motion.unwrap_or_else(|| {
            let m = Motion { steps: held, ..Motion::none(ink_kernel::ranged::Status::Unknown, span) };
            Stepped { ranged: true, ..Stepped::of(m, true, None) }
        });
        step.motion.status = ink_kernel::ranged::Status::Unknown;
        step.motion.stopped += stopped.len();
        step.motion.undecided.extend(stopped);
        step.motion.undecided.extend(joined);
        let mut result = Check { status: Status::Unknown, accuracy: None, motion: Some(step), ..prior };
        // The whole-span enclosure was provisional. If every unresolved
        // interval ran out of time, no range refusal has been established.
        if outside && result.stopped() {
            result.evidence = Evidence::Stopped;
        }
        return Ok(result);
    }
    let reason = if limit {
        "the search over the whole span ended at its limit of boxes, and so did those over steps of it"
    } else {
        "what it reads may move further within a step than the room the claim has at the moments"
    };
    let Some(gap) = not_followed_joined(reason, &joined) else {
        if held == 0 {
            return Ok(prior);
        }
        // Only holding leaves cover time. A split replaces its parent with
        // both closed halves, so an empty queue and no gaps cover the span.
        let m = Motion { steps: held, ..Motion::none(ink_kernel::ranged::Status::Proven, span) };
        cover.motion = Some(Stepped { ranged: true, ..Stepped::of(m, true, None) });
        cover.ranged.push((v.t_param(), span));
        return Ok(cover);
    };
    let Some(mut s) = prior.motion else {
        let m = Motion { steps: held, undecided: joined, ..Motion::none(ink_kernel::ranged::Status::Unknown, span) };
        return Ok(Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), ..prior });
    };
    let (w, a) = last.unwrap_or_else(|| (s.left.take().unwrap_or_default(), s.left_answer.take().map(|a| *a)));
    let contact = a.as_ref().is_some_and(|a| a.note == Some(claims::AT_ONE_VALUE));
    let (w, a) = if contact || limit || a.is_none() { (w, a) } else { (format!("the search between moments held over {held} intervals in {asks} attempts"), None) };
    let motion = Some(Stepped {
        motion: Motion { status: ink_kernel::ranged::Status::Unknown, loose: joined, ..s.motion },
        left: Some(w),
        left_answer: a.map(Box::new),
        between: Some(gap),
        ..s
    });
    Ok(Check { status: Status::Unknown, accuracy: None, motion, ..prior })
}

pub(crate) fn bounded_at(v: &mut ModelView, claim: &Claim, roots: &[u32], tol: f64, t: f64) -> bool {
    let ctx = v.ctx.clone();
    v.at_point(ctx, |v| {
        v.motion = None;
        v.set_moment(t).is_ok() && jumps(v, claim, roots, tol).is_none()
    })
}

/// `tol`: how near a shape is to be the same either side of a switch, the claim's accuracy.
pub(crate) fn jumps(v: &mut ModelView, claim: &Claim, roots: &[u32], tol: f64) -> Option<(Check, Option<(f64, f64)>)> {
    jumps_with_stop(v, claim, roots, tol, ink_kernel::stop::reached, ink_kernel::stop::reached)
}

pub(super) fn jumps_with_stop(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    tol: f64,
    stopped: impl Fn() -> bool + Copy,
    between_drives_stopped: impl Fn() -> bool,
) -> Option<(Check, Option<(f64, f64)>)> {
    let span = v.motion.unwrap_or((v.ctx.t, v.ctx.t));
    // A scalar bound (including joint position limits) applies to the values the drive takes.
    // Only spatial claims need the move between them. Speed reads still need a bounded rate below.
    if !matches!(claim, Claim::Value(..))
        && let Some(jump) = leaps::found(v, roots, span, tol, !matches!(claim, Claim::Range(..) | Claim::Point { .. }), stopped)
    {
        return Some(jump);
    }
    if !v.doc.g.has_speed_reads() {
        return None;
    }
    let origin = [interval::I::point(0.0); 3];
    let space = [interval::I::ENTIRE; 3];
    let mut todo = Vec::new();
    match claim {
        Claim::Point { f, at, .. } => {
            if !v.doc.g.motion_reads(*f).is_empty() {
                let (mut ctx, _, covers) = claims::judged_scope(v, at, Some(span));
                ctx.t_span = Some(span);
                let b = if covers { at.map(|n| ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), &ctx, origin, None)) } else { space };
                todo.push((*f, b, Vec::new()));
            }
            todo.extend(roots[1..].iter().map(|&f| (f, origin, Vec::new())));
        }
        Claim::Value(..) => todo.extend(roots.iter().map(|&f| (f, origin, Vec::new()))),
        Claim::Range(f, region) => {
            for &r in roots {
                todo.extend(if r == *f { inside_region(v, r, *region, span) } else { vec![(r, space, Vec::new())] });
            }
        }
        _ => todo.extend(roots.iter().map(|&f| (f, space, Vec::new()))),
    }
    let todo = read_sides(&v.doc, todo);
    let drives = required_drives(&v.doc, todo, v.ctx.p_spans.is_empty());
    let n = drives.len();
    for (i, (read, b, sides, integrated)) in drives.into_iter().enumerate() {
        let from = if integrated { v.doc.t_span.map_or(span.0, |s| s.0.min(span.0)) } else { span.0 };
        if let Some((s, evidence, narrowed)) = drive_jump(v, read, b, &sides, (from, span.1), stopped) {
            let mut c = checked(Status::Unknown, evidence);
            // Past the deadline before every required drive is checked, the unchecked
            // suffix a narrowing covers is not trustworthy: an unchecked drive may jump
            // in the prefix too. Mark the whole claim span undecided so a witness there
            // cannot be accepted without rechecking.
            let later_unchecked = i + 1 < n && between_drives_stopped();
            if let Some(claim_span) = v.motion {
                // A failed input before this span invalidates the state from its start,
                // and a later unchecked drive could jump anywhere in it.
                let s = if later_unchecked || s.0 < claim_span.0 { claim_span } else { s };
                let m = Motion { undecided: vec![s], t: Some(ink_core::eval::span_mid(s)), ..Motion::none(ink_kernel::ranged::Status::Unknown, claim_span) };
                c.motion = Some(Stepped { ranged: true, ..Stepped::of(m, true, None) });
            }
            let claim_span = v.motion.unwrap_or(span);
            return Some((c, narrowed_bound(narrowed, s, claim_span, later_unchecked)));
        }
    }
    None
}

/// How much of the claim's span may be undecided given the drive-jump outcome.
/// Past the deadline before every required drive has been checked, the whole claim
/// span is undecided — an unchecked drive may jump in the prefix a drive 1 cleared.
#[inline]
fn narrowed_bound(narrowed: bool, s: (f64, f64), claim_span: (f64, f64), later_unchecked: bool) -> Option<(f64, f64)> {
    if later_unchecked { Some(claim_span) } else { narrowed.then_some(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turning_jackets_reach_includes_the_excursion_between_its_ends() {
        use crate::motion::tests::{field, view};
        let span = (0., 1.);
        let mut v = view(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def d (+ (square u) (square (- 1 u))))
            (def jacket (tag routed-cable (lipschitz 1 (move (box 2 2 2) (/ (* 4000 u (- 1 u)) d) 0 0))))"#,
            span,
        );
        v.ctx.t_span = Some(span);
        // Each term of d can vanish, but not on the same half. At t = 0.5 the box is at x = 2000.
        let reach = jacket_reach(&v, field(&v, "jacket")).unwrap();
        assert!(reach.whole && reach.hi[0] >= 2001.);
    }

    #[test]
    fn a_moving_jacket_keeps_the_gap_only_with_its_full_slope() {
        use crate::motion::tests::{field, view};
        let span = (0., 1.);
        let mut v = view(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def jacket (tag routed-cable (lipschitz 2 (* 2 (move (box 2 2 2) u 0 0)))))
            (def block (move (box 2 2 2) 0.5 (+ 2.75 (square (- u 0.5))) 0))"#,
            span,
        );
        v.set_motion(Some(span)).unwrap();
        let (a, b) = (field(&v, "jacket"), field(&v, "block"));
        let mut clear = |gap| jacket_clear(&mut v, &Claim::Clearance(a, b, gap), span, ClaimOptions::default()).is_some();
        // 1 mm apart at either end, 0.75 mm at the middle.
        assert!(clear(0.5));
        assert!(!clear(0.9));
    }

    #[test]
    fn an_interval_cover_keeps_the_weakest_hold_in_any_order() {
        use claims::Held;
        let exact = Check { held: Some(Held::Outright), ..checked(Status::Holds, Evidence::Value(1.0)) };
        let loose = Check { accuracy: Some(0.1), held: Some(Held::ToAccuracy { near: Some((0.03, None)) }), ..exact.clone() };
        for (mut total, next) in [(exact.clone(), &loose), (loose.clone(), &exact)] {
            include_hold(&mut total, next);
            assert!(matches!(total.evidence, Evidence::Stepped));
            assert_eq!(total.held, Some(Held::ToAccuracy { near: None }));
            assert_eq!(total.clone().settle(0.02).accuracy, Some(0.1));
            include_hold(&mut total, &exact.clone().estimate());
            include_hold(&mut total, &exact);
            assert_eq!(total.settle(0.02).accuracy, None);
        }
    }

    #[test]
    fn a_position_limit_checks_both_sides_of_a_jump_while_speed_and_clearance_stay_unknown() {
        let src = r#"(import "std")
            (t-span 0 1s)
            (body arm (shape (move (box 40 2 2) 25 0 0)))
            (assembly root (instance a arm (at) (turn z (select (- t 0.5s) 0 30)) (limits -90 90) (speed-limits -300deg/s 300deg/s)))
            (require clear (disjoint (shape-of root/a) (move (cylinder-z 1.5 10) 30 8 0)))"#;
        let rows = crate::motion::tests::asserted(src);
        let status = |name| rows.iter().find(|r| r.name == name).unwrap().check.status;
        assert_eq!(status("limits:root/a"), Status::Holds);
        assert_eq!(status("speed-limits:root/a"), Status::Unknown);
        assert_eq!(status("clear"), Status::Unknown);
        let outside = crate::motion::tests::asserted(&src.replace("limits -90 90", "limits -90 20"));
        assert_eq!(outside.iter().find(|r| r.name == "limits:root/a").unwrap().check.status, Status::Fails);
    }

    /// When a later required drive stays unchecked because the deadline passed, the
    /// whole claim span must be reported as undecided: a witness in the prefix a
    /// drive before cleared could still be inside an unchecked drive's jump region,
    /// so asking must refuse to accept the failure without rechecking.
    #[test]
    fn deadline_before_later_drive_marks_whole_claim_span() {
        let claim = (0.0, 1.0);
        let suffix = (0.8, 1.0);
        assert_eq!(narrowed_bound(true, suffix, claim, true), Some(claim), "narrowed suffix with later drive unchecked must widen to the claim span");
        assert_eq!(narrowed_bound(false, suffix, claim, true), Some(claim), "unnarrowed with later drive unchecked must widen too");
    }

    /// Without a pending later drive or without an expired deadline, nothing widens.
    #[test]
    fn last_drive_or_no_stop_keeps_the_drive_s_narrowing() {
        let claim = (0.0, 1.0);
        let suffix = (0.8, 1.0);
        assert_eq!(narrowed_bound(true, suffix, claim, false), Some(suffix));
        assert_eq!(narrowed_bound(false, suffix, claim, false), None);
    }
}
