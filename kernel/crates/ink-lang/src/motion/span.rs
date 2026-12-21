use super::*;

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
        let solved = v.doc.solves_read(&roots).iter().any(|&i| v.doc.solves[i].on_t);
        if bound.is_none() && !solved && let Some(check) = belts::clear(v, &claim, span) { return Ok(Asked::Done(check)); }
        if bound.is_none() && !solved && let Some(check) = sockets::clear(v, &claim, span) { return Ok(Asked::Done(check)); }
        if bound.is_none() && !solved && let Some(check) = rollers::clear(v, &claim, span) { return Ok(Asked::Done(check)); }
        if !opts.ranged_first && bound.is_none() && !solved && !roots.iter().any(|&r| !v.doc.g.motion_reads(r).is_empty()) {
            let still = exact_still(v, &claim, span, opts);
            v.set_moment(t0)?;
            if let Some(c) = still? {
                return Ok(Asked::Done(c));
            }
        }
        if opts.ranged_only {
            let alone = ClaimOptions { beside: false, ..opts };
            let r = ranged(v, &claim, bound, span, alone, proven);
            v.set_moment(t0)?;
            return Ok(Asked::Done(match r? {
                Ranged::Decided(c) => c,
                Ranged::Left(why, answer) => {
                    let stopped = usize::from(ink_kernel::stop::reached() || answer.as_ref().is_some_and(|a| a.evidence.stopped()));
                    let m = Motion { stopped, ..Motion::none(ink_kernel::ranged::Status::Unknown, span) };
                    let base = answer.unwrap_or_else(|| checked(Status::Unknown, if stopped > 0 { Evidence::Stopped } else { Evidence::Unproven(why.clone()) }));
                    Check { status: Status::Unknown, accuracy: None, motion: Some(Stepped { ranged: false, left: Some(why), ..Stepped::of(m, false, None) }), ..base }
                }
                Ranged::Wait(..) => unreachable!("ranged_only runs with beside: false"),
            }));
        }
        let keep = |sampled: Check, why: String, answer: Option<Check>| Check { motion: sampled.motion.map(|s| Stepped { left: Some(why), left_answer: answer.map(Box::new), ..s }), ..sampled };
        let later = move |v: &mut ModelView, asked: &Claim, roots: &[u32], sampled: &Check, limit: bool, finish_upgrade: bool| -> Result<Option<Check>, InkError> {
            if sampled.status != Status::Holds || sampled.motion.as_ref().is_none_or(|s| s.basis.is_some()) || ink_kernel::stop::reached() {
                return Ok(None);
            }
            let alone = ClaimOptions { beside: false, ranged_first: false, ..opts };
            let c = between(v, asked, roots, bound, span, alone, sampled.clone(), limit, proven);
            v.set_moment(t0)?;
            let c = c?;
            if c.status == Status::Unknown && ink_kernel::stop::reached() {
                return Ok(None);
            }
            let sampled = c.status == Status::Holds && !c.motion.as_ref().is_some_and(|s| s.ranged);
            Ok(Some(if sampled || !finish_upgrade { c } else { claims::finish_later(v, asked, bound, c, opts) }))
        };
        if opts.ranged_first && !solved && !v.doc.g.has_speed_reads() {
            let r = ranged(v, &claim, bound, span, opts, proven);
            v.set_moment(t0)?;
            let confirm_fail = move |v: &mut ModelView, claim: &Claim, c: Check| -> Result<Check, InkError> {
                if c.status == Status::Fails {
                    // Match baseline's earliest sampled witness when a moving pair fails at a
                    // sampled moment; if sampling misses a between-moments clash, keep `c`.
                    let sampled = measured(v, claim.clone(), bound, span, ClaimOptions { beside: false, ranged_first: false, ..opts });
                    v.set_moment(t0)?;
                    if sampled.status == Status::Fails && sampled.accuracy.is_some() {
                        return Ok(sampled);
                    }
                }
                Ok(c)
            };
            let finish_left = move |v: &mut ModelView, claim: Claim, roots: Vec<u32>, why: String, answer: Option<Check>| -> Result<Check, InkError> {
                let sampled = measured(v, claim.clone(), bound, span, ClaimOptions { beside: false, ranged_first: false, ..opts });
                v.set_moment(t0)?;
                if sampled.status == Status::Fails && sampled.accuracy.is_some() {
                    return Ok(sampled);
                }
                if sampled.status == Status::Holds && sampled.motion.as_ref().is_some_and(|s| s.basis.is_none()) {
                    let limit = answer.as_ref().is_some_and(|a| at_limit(&a.evidence));
                    let c = between(v, &claim, &roots, bound, span, ClaimOptions { beside: false, ranged_first: false, ..opts }, keep(sampled, why, answer), limit, proven);
                    v.set_moment(t0)?;
                    return c;
                }
                Ok(keep(sampled, why, answer))
            };
            return match r? {
                Ranged::Decided(c) => Ok(Asked::Done(confirm_fail(v, &claim, c)?)),
                Ranged::Left(why, answer) => Ok(Asked::Done(finish_left(v, claim, roots, why, answer)?)),
                Ranged::Wait(search, whole, read, witness_scope, charged, wait_mode) => {
                    let k_t = v.t_param();
                    let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
                    let asked_in = (search.tape.clone(), search.ctx.clone());
                    Ok(Asked::Wait(
                        search,
                        Box::new(move |v, found| {
                            let whole = found.whole.unwrap_or(whole);
                            let Some(p) = found.proof else {
                                let c = claims::checked(Status::Unknown, claims::Evidence::Stopped);
                                return Ok(Asked::Done(finish_left(v, claim, roots, "the time limit stopped the bounds search".into(), Some(c))?));
                            };
                            if let Some(c) = resolve_wait(v, &claim, bound, span, t0, opts, proven, p.clone(), whole, read, &witness_scope, charged, &asked_in, wait_mode, still_exact, false)? {
                                return Ok(Asked::Done(confirm_fail(v, &claim, c)?));
                            }
                            let why = "with t ranged over the span the search left it undecided".to_string();
                            let limit_ev = claims::in_window(Status::of(p.status()), whole, witness_scope.undecided(v, Evidence::Empty(p)));
                            Ok(Asked::Done(finish_left(v, claim, roots, why, Some(limit_ev))?))
                        }),
                    ))
                }
            };
        }
        // Contact and threaded pairs can have a much cheaper proof in the moving
        // frame than at even one world pose. Only change the order of the
        // two searches. Keep the ranged result if we need a witness hunt.
        let early = if !opts.beside && !solved && (matches!(claim, Claim::Touches(..)) || matches!(claim, Claim::Disjoint(..)) && helical_pair(&v.doc.g, &roots)) {
            let r = ranged(v, &claim, bound, span, opts, proven);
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
        if opts.beside && v.doc.claim_motion_inputs(&claim, None).iter().any(|&f| own_field_moves(v, f)) {
            let kept = keep(sampled, "a shape's own field reads t (a belt's teeth running round, a chain's links). Beside other pairs, finding its region over the span is a search of its own, so t ranged is tried once every pair has an answer. Where the two mesh on purpose (a belt's teeth in its pulley's grooves, a chain's rollers in its sprocket's seats), declare it: (contact A B ZONE), a band over the teeth, is proven as a band".into(), None);
            let (asked, first) = (claim.clone(), kept.clone());
            v.upgrades.push(Upgrade {
                start: Box::new(move |v| {
                    let r = ranged(v, &asked, bound, span, opts, proven);
                    v.set_moment(t0)?;
                    Ok(match r? {
                        Ranged::Decided(c) => Later::Now(Some(claims::finish_later(v, &asked, bound, c, opts))),
                        Ranged::Left(_, a) => Later::Now(later(v, &asked, &roots, &first, a.is_some_and(|a| at_limit(&a.evidence)), true)?),
                        Ranged::Wait(search, whole, read, witness_scope, charged, wait_mode) => {
                            let k_t = v.t_param();
                            let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
                            let asked_in = (search.tape.clone(), search.ctx.clone());
                            Later::Wait(
                                search,
                                Box::new(move |v, found| {
                                    let whole = found.whole.unwrap_or(whole);
                                    let Some(p) = found.proof else {
                                        return later(v, &asked, &roots, &first, false, true);
                                    };
                                    let limit = at_limit(&Evidence::Empty(p.clone()));
                                    match resolve_wait(v, &asked, bound, span, t0, opts, proven, p, whole, read, &witness_scope, charged, &asked_in, wait_mode, still_exact, true)? {
                                        Some(c) => Ok(Some(c)),
                                        None => later(v, &asked, &roots, &first, limit, true),
                                    }
                                }),
                            )
                        }
                    })
                }),
            });
            return Ok(Asked::Done(kept));
        }
        if opts.beside {
            let asked = claim.clone();
            let kept = keep(sampled, "t ranged is tried once every pair has an answer, with the time left: it did not decide it".into(), None);
            let first = kept.clone();
            v.upgrades.push(Upgrade {
                start: Box::new(move |v| {
                    let r = ranged(v, &asked, bound, span, opts, proven);
                    v.set_moment(t0)?;
                    Ok(match r? {
                        Ranged::Decided(c) => Later::Now(Some(claims::finish_later(v, &asked, bound, c, opts))),
                        Ranged::Left(_, a) => Later::Now(later(v, &asked, &roots, &first, a.is_some_and(|a| at_limit(&a.evidence)), true)?),
                        Ranged::Wait(search, whole, read, witness_scope, charged, wait_mode) => {
                            let k_t = v.t_param();
                            let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
                            let asked_in = (search.tape.clone(), search.ctx.clone());
                            Later::Wait(
                                search,
                                Box::new(move |v: &mut ModelView, found: Found| {
                                    let whole = found.whole.unwrap_or(whole);
                                    let Some(p) = found.proof else {
                                        return later(v, &asked, &roots, &first, false, true);
                                    };
                                    let limit = at_limit(&Evidence::Empty(p.clone()));
                                    match resolve_wait(v, &asked, bound, span, t0, opts, proven, p, whole, read, &witness_scope, charged, &asked_in, wait_mode, still_exact, true)? {
                                        Some(c) => Ok(Some(c)),
                                        None => later(v, &asked, &roots, &first, limit, true),
                                    }
                                }),
                            )
                        }
                    })
                }),
            });
            return Ok(Asked::Done(kept));
        }
        let r = early.map_or_else(|| ranged(v, &claim, bound, span, opts, proven), Ok);
        v.set_moment(t0)?;
        Ok(Asked::Done(match r? {
            Ranged::Decided(c) => c,
            Ranged::Left(why, answer) if sampled.status == Status::Holds && sampled.motion.as_ref().is_some_and(|s| s.basis.is_none()) => {
                let limit = answer.as_ref().is_some_and(|a| at_limit(&a.evidence));
                let c = between(v, &claim, &roots, bound, span, opts, keep(sampled, why, answer), limit, proven);
                v.set_moment(t0)?;
                c?
            }
            Ranged::Left(why, answer) => keep(sampled, why, answer),
            Ranged::Wait(..) => unreachable!("only beside other searches is t ranged searched apart"),
        }))
    })
}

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
    finish_upgrade: bool,
) -> Result<Option<Check>, InkError> {
    let finish = |v: &mut ModelView, c: Check| if finish_upgrade { claims::finish_later(v, asked, bound, c, opts) } else { c };
    match wait_mode {
        WaitMode::Combined { asked: combined_claim, through } => {
            if p.status() == ink_kernel::ranged::Status::Proven && whole {
                let c =
                    Check { ranged: read, held: Some(claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..claims::in_window(Status::Holds, true, Evidence::Empty(p)) };
                if let Ranged::Decided(c) = decided(c, v.t_param(), span, false) {
                    return Ok(Some(finish(v, c)));
                }
            }
            let alone = ClaimOptions { beside: false, ranged_first: false, ..opts };
            if !ink_kernel::stop::reached() {
                let r = ranged_as_read(v, &combined_claim, None, span, ClaimOptions { in_pieces: true, through, ..alone }, None);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r?
                    && c.status == Status::Holds
                {
                    let c = Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..c };
                    return Ok(Some(finish(v, c)));
                }
            }
            if !ink_kernel::stop::reached() {
                let r = ranged_as_read(v, asked, bound, span, alone, proven);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r? {
                    return Ok(Some(finish(v, c)));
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
                    return Ok(Some(finish(v, c)));
                }
            }
            if !ink_kernel::stop::reached() {
                let alone = ClaimOptions { beside: false, ranged_first: false, ..opts };
                let r = ranged_as_read(v, asked, bound, span, alone, proven);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = r? {
                    return Ok(Some(finish(v, c)));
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
                    Ranged::Decided(c) => Some(finish(v, c)),
                    _ => None,
                }
            })();
            if let Some(c) = resolved {
                return Ok(Some(c));
            }
            if !still_exact && !ink_kernel::stop::reached() {
                let alone = ClaimOptions { beside: false, ranged_first: false, ..opts };
                let near = ranged_near(v, asked, bound, span, alone);
                v.set_moment(t0)?;
                if let Ranged::Decided(c) = near? {
                    return Ok(Some(finish(v, c)));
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
    let boxes = std::mem::replace(&mut v.search_boxes, ink_kernel::query::BOXES / PERIOD_PIECES);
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
    // A shorter time range can separate the shapes before the spatial
    // clearance search needs a single box.
    let limit = limit && !matches!(claim, Claim::Clearance(_, _, d) if *d > 0.0);
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let mut moments = claims::samples(span);
    moments.dedup();
    let mut todo: std::collections::VecDeque<(f64, f64)> = moments.windows(2).map(|w| (w[0], w[1])).collect();
    let (mut asks, mut gaps, mut last) = (0, Vec::new(), None);
    if !outside
        && !ink_kernel::stop::reached()
        && let Ranged::Decided(c) = ranged(v, claim, bound, span, ClaimOptions { in_pieces: true, ..opts }, proven)?
    {
        return Ok(c);
    }
    let boxes = std::mem::replace(&mut v.search_boxes, BETWEEN_BOXES);
    let first = todo.len();
    let (mut held, mut left) = (0, 0);
    let mut cover = Check { held: Some(claims::Held::Outright), ..checked(Status::Holds, Evidence::Stepped) };
    while !ink_kernel::stop::reached()
        && let Some(s) = todo.pop_front()
    {
        if limit || asks >= BETWEEN_ASKS || first + 2 * left > BETWEEN_ASKS || (asks == BETWEEN_FIRST.min(first) && held == 0) {
            gaps.push(s);
            gaps.extend(todo.drain(..));
            break;
        }
        asks += 1;
        // The search needs only a varying bound, but validation still needs
        // every original input, including the expression for a fixed distance.
        let asked = if outside && let Some(c) = claims::validate(v, claim, roots, tol, opts.res, Ctx { t_span: Some(s), ..v.ctx.clone() }, Some(s)) {
            match c.evidence {
                Evidence::Outside(why) => Ok(Ranged::Left(why, None)),
                _ => {
                    v.search_boxes = boxes;
                    return Ok(c);
                }
            }
        } else if let Some((travel, own)) = sweeps(v, roots, s, BETWEEN_FAR) {
            Ok(Ranged::Left(
                format!("a body it reads travels {travel:.1} within the step, over {BETWEEN_FAR} times its size ({own:.2}): further than the search a step is given follows"),
                None,
            ))
        } else {
            ranged_whole(v, claim, bound, s, opts, proven)
        };
        if asked.is_err() {
            v.search_boxes = boxes;
        }
        match asked? {
            Ranged::Decided(c) if c.status == Status::Holds => {
                include_hold(&mut cover, &c);
                held += 1;
            }
            Ranged::Decided(c) => {
                v.search_boxes = boxes;
                return Ok(Check { motion: c.motion.map(|s| Stepped { motion: Motion { span, ..s.motion }, ..s }), ..c });
            }
            Ranged::Left(w, a) => {
                left += 1;
                let mid = ink_core::eval::span_mid(s);
                match s.0 < mid && mid < s.1 {
                    true => todo.extend([(s.0, mid), (mid, s.1)]),
                    false => gaps.push(s),
                }
                last = Some((w, a));
            }
            Ranged::Wait(..) => unreachable!("only beside other searches is t ranged searched apart"),
        }
    }
    v.search_boxes = boxes;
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
        "the search over the whole span ended at its limit of boxes, and a search over a step between two moments is given far fewer"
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

pub(crate) fn bounded_at(v: &mut ModelView, claim: &Claim, roots: &[u32], t: f64) -> bool {
    let ctx = v.ctx.clone();
    v.at_point(ctx, |v| {
        v.motion = None;
        v.set_moment(t).is_ok() && jumps(v, claim, roots).is_none()
    })
}

pub(crate) fn jumps(v: &mut ModelView, claim: &Claim, roots: &[u32]) -> Option<(Check, Option<(f64, f64)>)> {
    jumps_with_stop(v, claim, roots, ink_kernel::stop::reached, ink_kernel::stop::reached)
}

pub(super) fn jumps_with_stop(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    stopped: impl Fn() -> bool + Copy,
    between_drives_stopped: impl Fn() -> bool,
) -> Option<(Check, Option<(f64, f64)>)> {
    let span = v.motion.unwrap_or((v.ctx.t, v.ctx.t));
    // A scalar bound (including joint position limits) applies to the values the drive takes.
    // Only spatial claims need the move between them. Speed reads still need a bounded rate below.
    if !matches!(claim, Claim::Value(..))
        && let Some(jump) = switched_jump(v, roots, span, stopped)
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
    let drives = required_drives(&v.doc, todo);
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

/// A joint whose drive provably jumps inside the span is not a motion: what it carries is in one place and then
/// another, and a claim about each moment says nothing of the move between. The drive need read no speed for this
/// (a placement reads its sine and cosine), so it is looked for here, among the joints' drives that switch on t
/// (a select whose condition reads it, or a floor of it); most models have none. A dwell that ramps on from where it
/// stood is no jump; a switch between values apart that the search cannot follow (it may flip and back between the
/// moments it reads, or the search ran out) is not shown to be none, and a claim over it is not settled either.
/// Each drive is worked out once per span and scope.
fn switched_jump(v: &mut ModelView, roots: &[u32], span: (f64, f64), stopped: impl Fn() -> bool + Copy) -> Option<(Check, Option<(f64, f64)>)> {
    if !(span.0 < span.1) || !roots.iter().any(|&r| v.doc.g.depends_on_t(r)) {
        return None;
    }
    let mut joints: Vec<(String, bool, u32)> = Vec::new();
    for a in &v.doc.assemblies {
        for i in &a.instances {
            let Some(j) = &i.joint else { continue };
            if !joints.iter().any(|d| d.1 == j.turn && d.2 == j.drive) && v.doc.g.depends_on_t(j.drive) && v.doc.solves_read(&[j.drive]).is_empty() {
                joints.push((format!("{}/{}", a.name, i.name), j.turn, j.drive));
            }
        }
    }
    if joints.is_empty() {
        return None;
    }
    // Asked over the span, whatever moment the view stands at.
    let at = (v.ctx.t, v.ctx.t_span);
    (v.ctx.t, v.ctx.t_span) = (span.0, Some(span));
    let jumped: Vec<_> = joints
        .into_iter()
        .filter_map(|(joint, turn, drive)| {
            let key = if turn { "switched turn" } else { "switched slide" };
            v.per_body(key, drive, &[], None, |v| drive_jumps(v, drive, turn, span, stopped)).as_ref().clone().map(|j| (joint, turn, drive, j))
        })
        .collect();
    (v.ctx.t, v.ctx.t_span) = at;
    if jumped.is_empty() {
        return None;
    }
    let read = v.doc.g.reachable(roots);
    let (joint, turn, _, found) = jumped.into_iter().find(|j| read.binary_search(&j.2).is_ok())?;
    let unit = if turn { "degrees" } else { "mm" };
    // Where a claim's failure is not taken as found: the piece a jump is shown in. Where one is only not shown to be
    // none, a failure at a moment is one, as asking checks (`bounded_at`).
    let (s, narrowed) = match &found {
        Drive::Jumps(_, _, s) => (*s, Some(*s)),
        Drive::Unsettled(s, _) => (*s, None),
    };
    // The shortest decimal inside the piece the jump was found in.
    let m = ink_core::eval::span_mid(s);
    let (t, digits) = (0..=9).map(|k| ((m * 10f64.powi(k)).round() / 10f64.powi(k), k as usize)).find(|&(t, _)| s.0 <= t && t <= s.1).unwrap_or((m, 9));
    let why = match found {
        Drive::Jumps(from, to, _) => format!(
            "joint '{joint}' jumps by {} {unit} at t = {t:.digits$} (from {} to {}): a part cannot be in one place and then another, and a claim at \
             each moment says nothing of the move between. Write the move as a ramp, or ask each side of it (--t-span)",
            claims::sig(if turn { turn_distance(from, to) } else { (to - from).abs() }),
            claims::sig(from),
            claims::sig(to)
        ),
        Drive::Unsettled(_, why) => format!(
            "joint '{joint}' is not shown not to jump between t = {} and {}: {why}. A part cannot be in one place and then another, and a claim at \
             each moment says nothing of a move between. Write the move as a ramp, or ask a span that leaves the switch out (--t-span)",
            claims::sig(s.0),
            claims::sig(s.1)
        ),
    };
    let mut c = checked(Status::Unknown, Evidence::NotCovered(why));
    if let Some(claim_span) = v.motion {
        let m = Motion { undecided: vec![s], t: Some(m), ..Motion::none(ink_kernel::ranged::Status::Unknown, claim_span) };
        c.motion = Some(Stepped { ranged: true, ..Stepped::of(m, true, None) });
    }
    Some((c, narrowed))
}

fn turn_distance(from: f64, to: f64) -> f64 {
    let d = (to % 360.0 - from % 360.0).abs() % 360.0;
    d.min(360.0 - d)
}

/// What `drive_jumps` found of a drive in a span.
#[derive(Clone, Debug, PartialEq)]
enum Drive {
    /// Shown to jump in the piece of time: its value just before and just after.
    Jumps(f64, f64, (f64, f64)),
    /// Not shown not to jump in the piece of time, and why.
    Unsettled((f64, f64), String),
}

/// What one switch of a drive does in a piece of time (`jumps_across`).
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    /// It cannot flip there.
    Still,
    /// It may flip there, shown neither to jump nor not: between states whose values meet (a ramp may go on from where
    /// it stood), or where the ranged params the drive reads leave its ends open.
    Open,
    /// Shown to jump: the drive's value at the piece's start and at its end.
    Jumps(f64, f64),
    /// It may flip there between states whose values are apart, and back, unseen; or through more than the search follows.
    Unsettled(String),
}

/// The pieces a switch is left open in (`Piece::Open`) that the search follows.
const FOLLOWED: usize = 64;

/// The most whole numbers a floor may step through in a piece of time for the search to follow it.
const STEPS_FOLLOWED: f64 = 64.0;

/// Where `drive` is shown to jump in `span`, or not shown not to: bisected while its rate is not bounded, to
/// `MAX_STEPS` pieces of the span, each such piece then tried (`jumps_across`). A search that stops or runs out
/// before the span's end leaves the rest of it unsettled; a jump shown anywhere is told before a piece unsettled.
fn drive_jumps(v: &mut ModelView, drive: u32, turn: bool, span: (f64, f64), stopped: impl Fn() -> bool) -> Option<Drive> {
    let switches = switches(&v.doc.g, drive);
    if switches.is_empty() {
        return None;
    }
    // Like turn_rate, check both components on the circle. The rate bound cancels exact
    // whole turns at the switch, even when the arm also moves across the time interval.
    let components = if turn { crate::turn_sin_cos(&mut v.doc.g, drive).to_vec() } else { vec![drive] };
    let tapes: Vec<_> = components.into_iter().map(|n| Tape::new(&v.doc.g, n)).collect();
    let least = (span.1 - span.0) / MAX_STEPS as f64;
    // Reading params ranged here, it switches at a moment for each of their values: what pieces leave open past what
    // this search follows is the claim's own search's to follow over them.
    let ranged = v.doc.params_read(&[drive]).into_iter().any(|k| v.ctx.p_spans.get(k as u32).is_some());
    // Where it is unsettled so far (the pieces' hull), and why, first.
    let (mut todo, mut open, mut unsettled) = (vec![span], 0, None::<((f64, f64), String)>);
    let hull = |u: &Option<((f64, f64), String)>, s: (f64, f64)| u.as_ref().map_or(s, |(w, _)| (w.0.min(s.0), w.1.max(s.1)));
    while let Some(s) = todo.pop() {
        // The pieces still to try lie from this one's start to the span's end.
        let rest = |why: String| Some(Drive::Unsettled(hull(&unsettled, (s.0, span.1)), why));
        if stopped() {
            return rest("the search for where its drive switches reached its deadline there".into());
        }
        if open > FOLLOWED {
            return match ranged {
                true => unsettled.map(|(s, why)| Drive::Unsettled(s, why)),
                false => rest(format!("its drive may switch at more than {FOLLOWED} moments before there that the search shows neither to jump nor not, more than it follows")),
            };
        }
        let wide = (s.0.next_down(), s.1.next_up());
        let ctx = Ctx { t: ink_core::eval::span_mid(wide), t_span: Some(wide), ..v.ctx.clone() };
        if tapes.iter().all(|tape| ink_kernel::motion::rate(tape, &ctx, [interval::I::point(0.0); 3], wide).is_some()) {
            continue;
        }
        let m = ink_core::eval::span_mid(s);
        if s.1 - s.0 > least && s.0 < m && m < s.1 {
            todo.extend([(m, s.1), (s.0, m)]);
            continue;
        }
        for piece in switches.iter().map(|&sw| jumps_across(v, drive, sw, s)) {
            match piece {
                Piece::Jumps(from, to) => return Some(Drive::Jumps(from, to, s)),
                Piece::Unsettled(why) => unsettled = Some((hull(&unsettled, s), unsettled.map_or(why, |u| u.1))),
                Piece::Open => open += 1,
                Piece::Still => {}
            }
        }
    }
    unsettled.map(|(s, why)| Drive::Unsettled(s, why))
}

/// The nodes of `drive` that switch on t: a select whose condition reads it, a floor of something that does.
fn switches(g: &ink_core::graph::Graph, drive: u32) -> Vec<u32> {
    g.reachable(&[drive])
        .into_iter()
        .filter(|&n| match g.nodes[n as usize] {
            Node::Select(c, ..) | Node::Un(UnOp::Floor, c) => g.depends_on_t(c),
            _ => false,
        })
        .collect()
}

/// What switch `sw` of `drive` does inside `s`. Held in each state it can take there (a select's two branches where
/// its condition may change sign; each whole number a floor's argument may cross), the drive is bounded over all of
/// `s`, so it is always in one of those bounds. Where they fall apart into pieces, the drive at the start of `s` in
/// one and at its end in another takes values of each and none between, which no continuous move does: a jump. In
/// the same one, it may still have left it and come back unseen.
fn jumps_across(v: &mut ModelView, drive: u32, sw: u32, s: (f64, f64)) -> Piece {
    let at = |v: &ModelView, n: u32, t: f64| ink_core::eval::eval_interval(&Tape::new(&v.doc.g, n), &Ctx { t, t_span: None, ..v.ctx.clone() }, [interval::I::point(0.0); 3], None);
    let over = |v: &ModelView, n: u32| {
        let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..v.ctx.clone() };
        ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), &ctx, [interval::I::point(0.0); 3], None)
    };
    let states = match v.doc.g.nodes[sw as usize] {
        Node::Select(c, x, y) => {
            let c = over(v, c);
            if !(c.lo < 0.0 && c.hi >= 0.0) {
                return Piece::Still;
            }
            vec![x, y]
        }
        Node::Un(UnOp::Floor, u) => {
            let all = over(v, u);
            let (k, last) = (all.lo.floor(), all.hi.floor());
            if !(k < last) {
                return Piece::Still;
            }
            if !(last - k < STEPS_FOLLOWED) {
                return Piece::Unsettled(format!("its drive steps through more than {STEPS_FOLLOWED} whole numbers there, more than the search follows"));
            }
            (0..=(last - k) as usize).map(|i| v.doc.g.constant(k + i as f64)).collect()
        }
        _ => return Piece::Still,
    };
    let mut held: Vec<interval::I> = states
        .into_iter()
        .map(|state| {
            let map = std::collections::HashMap::from([(sw, state)]);
            let n = v.doc.g.replace(drive, &map);
            over(v, n)
        })
        .collect();
    // Bounds that meet join: what is left are the drive's pieces of value there, each apart from the others.
    held.sort_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut apart: Vec<interval::I> = Vec::new();
    for h in held {
        match apart.last_mut() {
            Some(l) if h.lo <= l.hi => l.hi = l.hi.max(h.hi),
            _ => apart.push(h),
        }
    }
    if apart.len() < 2 {
        return Piece::Open;
    }
    let (first, last) = (at(v, drive, s.0), at(v, drive, s.1));
    let within = |a: interval::I| apart.iter().position(|b| b.lo <= a.lo && a.hi <= b.hi);
    match (within(first), within(last)) {
        (Some(i), Some(j)) if i != j => Piece::Jumps(first.mid(), last.mid()),
        (Some(_), Some(_)) => Piece::Unsettled(format!(
            "its drive switches there between values apart, and may leave them and come back within {} s, between the moments the search reads",
            claims::sig(s.1 - s.0)
        )),
        // Its ends not each in one piece of value: params ranged, each of their values switching at its own moment.
        _ => Piece::Open,
    }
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

    /// What the search finds of `drive` over t 0 to 1 s, stopped where `stopped` says.
    fn drive(d: &str, stopped: impl Fn() -> bool) -> Option<Drive> {
        let mut v = crate::motion::tests::view(&format!("(import \"std\")\n(t-span 0 1s)\n(def drive {d})\n"), (0.0, 1.0));
        let f = crate::motion::tests::field(&v, "drive");
        drive_jumps(&mut v, f, false, (0.0, 1.0), stopped)
    }

    /// Audit P1-4: jumps the search used to pass. A floor stepping 2.4 whole numbers within each of its finest pieces
    /// (it tried only one); a pulse out to 90 degrees and back within one, both its ends at 0; and a jump at 0.9 s
    /// after more than `FOLLOWED` moments where the drive's sides meet, or after the deadline. Each is a jump shown,
    /// or a piece not shown to be none; a ramp, a dwell and a wave that switch on t without jumping stay passed.
    #[test]
    fn a_drive_that_jumps_between_the_moments_searched_is_not_passed() {
        let never = || false;
        let Some(Drive::Jumps(from, to, s)) = drive("(* 90 (floor (* 10000 (/ t 1s))))", never) else { panic!("a stepping floor jumps") };
        assert!((from, to) == (0.0, 180.0) && s.0 == 0.0 && s.1 <= 1.0 / MAX_STEPS as f64, "{from} {to} {s:?}");
        let pulse = drive("(select (- (* (- (/ t 1s) 0.3) (- (/ t 1s) 0.3)) 1e-10) 90 0)", never);
        let Some(Drive::Unsettled(s, why)) = pulse else { panic!("{pulse:?}") };
        assert!(s.0 < 0.3 && 0.3 < s.1 && s.1 - s.0 <= 1.0 / MAX_STEPS as f64 && why.contains("come back"), "{s:?} {why}");
        let wave = "(sin (* 200 pi (/ t 1s)))";
        let meets = format!("(select (- 0 {wave}) (* 50 (sqrt (abs {wave}))) (* -50 (sqrt (abs {wave}))))");
        let late = drive(&format!("(+ {meets} (select (- t 0.9s) 0 90))"), never);
        let Some(Drive::Unsettled(s, why)) = late else { panic!("{late:?}") };
        assert!(s.0 < 0.9 && s.1 == 1.0 && why.contains("more than 64 moments"), "{s:?} {why}");
        let step = "(select (- t 0.9s) 0 90)";
        assert!(matches!(drive(step, never), Some(Drive::Jumps(0.0, 90.0, s)) if s.0 < 0.9 && 0.9 <= s.1));
        let stopped = drive(step, || true);
        assert!(matches!(&stopped, Some(Drive::Unsettled((0.0, 1.0), why)) if why.contains("deadline")), "{stopped:?}");
        for still in [
            "(* 90 (clamp (/ t 1s) 0 1))",
            "(select (- t 0.5s) 0 (* 40 (/ (- t 0.5s) 1s)))",
            "(* 100 (abs (- (* 2 (- (* 300 (/ t 1s)) (floor (* 300 (/ t 1s))))) 1)))",
            "(+ (* 10 (sqrt (abs (sin (* 100 pi (/ t 1s)))))) (select (- t 0.9s) 0 (* 90 (/ (- t 0.9s) 1s))))",
        ] {
            assert_eq!(drive(still, never), None, "{still}");
        }
    }

    #[test]
    fn a_whole_turn_wrap_moves_neither_component_but_a_slide_still_jumps() {
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/turn-wraps.ink")).unwrap();
        let span = (0.0, 1.5);
        let mut v = crate::motion::tests::view(&src, span);
        for name in ["chosen", "wrapped", "flipped"] {
            let drive = v.doc.assemblies.iter().flat_map(|a| &a.instances).find(|i| i.name == name).unwrap().joint.as_ref().unwrap().drive;
            let turn = drive_jumps(&mut v, drive, true, span, || false);
            if name == "flipped" {
                assert!(matches!(turn, Some(Drive::Jumps(..))), "{turn:?}");
            } else {
                assert_eq!(turn, None, "{name}");
            }
            assert!(matches!(drive_jumps(&mut v, drive, false, span, || false), Some(Drive::Jumps(..))));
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

    /// A joint whose drive may flip out to 90 degrees and back between the moments searched leaves a claim over its
    /// span unsettled, saying where and why.
    #[test]
    fn a_joint_not_shown_not_to_jump_says_where_and_why() {
        let src = "(import \"std\")\n(t-span 0 1s)\n(body arm (shape (box 4 2 2)))\n\
                   (assembly root (instance a arm (at) (turn z (select (- (* (- (/ t 1s) 0.3) (- (/ t 1s) 0.3)) 1e-10) 90 0))))\n";
        let mut v = crate::motion::tests::view(src, (0.0, 1.0));
        v.set_motion(Some((0.0, 1.0))).unwrap();
        let drive = v.doc.assemblies.iter().flat_map(|a| &a.instances).find_map(|i| i.joint.as_ref()).unwrap().drive;
        let (c, s) = switched_jump(&mut v, &[drive], (0.0, 1.0), || false).expect("not passed");
        let Evidence::NotCovered(why) = &c.evidence else { panic!("{c:?}") };
        assert_eq!(c.status, Status::Unknown);
        assert!(why.starts_with("joint 'root/a' is not shown not to jump between t = 0.2998 and 0.3: its drive switches there between values apart"), "{why}");
        let undecided = c.motion.unwrap().motion.undecided;
        assert!(s.is_none() && undecided.len() == 1 && undecided[0].0 < 0.3 && 0.3 < undecided[0].1, "{undecided:?}");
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
