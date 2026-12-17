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
        if bound.is_none() && !solved && !roots.iter().any(|&r| !v.doc.g.motion_reads(r).is_empty()) {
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
        let keep = |sampled: Check, why: String, answer: Option<Check>| Check { motion: sampled.motion.map(|s| Stepped { left: Some(why), left_answer: answer.map(Box::new), ..s }), ..sampled };
        let later = move |v: &mut ModelView, asked: &Claim, roots: &[u32], sampled: &Check, limit: bool| -> Result<Option<Check>, InkError> {
            if sampled.status != Status::Holds || sampled.motion.as_ref().is_none_or(|s| s.basis.is_some()) || ink_kernel::stop::reached() {
                return Ok(None);
            }
            let alone = ClaimOptions { beside: false, ..opts };
            let c = between(v, asked, roots, bound, span, alone, sampled.clone(), limit, proven);
            v.set_moment(t0)?;
            let c = c?;
            if c.status == Status::Unknown && ink_kernel::stop::reached() {
                return Ok(None);
            }
            let sampled = c.status == Status::Holds && !c.motion.as_ref().is_some_and(|s| s.ranged);
            Ok(Some(if sampled { c } else { claims::finish_later(v, asked, bound, c, opts) }))
        };
        if opts.beside && v.doc.claim_motion_inputs(&claim, None).iter().any(|&f| own_field_moves(v, f)) {
            let kept = keep(sampled, "a shape's own field reads t (a belt's teeth running round, a chain's links). Beside other pairs, finding its region over the span is a search of its own, so t ranged is tried once every pair has an answer. Where the two mesh on purpose (a belt's teeth in its pulley's grooves, a chain's rollers in its sprocket's seats), declare it: (contact A B ZONE), a band over the teeth, is proven as a band".into(), None);
            let (asked, first) = (claim.clone(), kept.clone());
            v.upgrades.push(Upgrade {
                start: Box::new(move |v| {
                    let alone = ClaimOptions { beside: false, ..opts };
                    let r = ranged(v, &asked, bound, span, alone, proven);
                    v.set_moment(t0)?;
                    Ok(Later::Now(match r? {
                        Ranged::Decided(c) => Some(claims::finish_later(v, &asked, bound, c, opts)),
                        Ranged::Left(_, a) => later(v, &asked, &roots, &first, a.is_some_and(|a| at_limit(&a.evidence)))?,
                        Ranged::Wait(..) => unreachable!("only beside other searches is t ranged searched apart"),
                    }))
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
                        Ranged::Left(_, a) => Later::Now(later(v, &asked, &roots, &first, a.is_some_and(|a| at_limit(&a.evidence)))?),
                        Ranged::Wait(search, whole, read, witness_scope, charged) => {
                            let k_t = v.t_param();
                            let still_exact = charged == 0.0 && !read.iter().any(|&(pk, _)| pk == k_t);
                            let (again, first) = (asked.clone(), first.clone());
                            let asked_in = (search.0.clone(), search.1.clone());
                            let then = move |v: &mut ModelView, p: Found| -> Result<Option<Check>, InkError> {
                                let (evidence, held, note) = match &witness_scope {
                                    WitnessScope::Drive(_) if p.status() == ink_kernel::ranged::Status::Proven => {
                                        let held = held_beside(v, &p, &asked_in, None).map(|h| match h.charged(charged) {
                                            claims::Held::Outright => claims::Held::Outright,
                                            claims::Held::ToAccuracy { .. } => claims::Held::ToAccuracy { near: None },
                                            h @ claims::Held::SetAside { .. } => h,
                                        });
                                        (Evidence::Empty(p.clone()), held, Some(DRIVE))
                                    }
                                    WitnessScope::Drive(d) if p.status() == ink_kernel::ranged::Status::Disproven => match d.confirmed(v, &asked, bound, Evidence::Empty(p.clone())) {
                                        Some(e) => (e, None, None),
                                        None => return Ok(None),
                                    },
                                    WitnessScope::Drive(_) => return Ok(None),
                                    WitnessScope::Moment { world, periodic } => {
                                        let held = held_beside(v, &p, &asked_in, world.as_ref()).map(|h| h.charged(charged));
                                        let evidence = match world {
                                            Some(w) if p.status() != ink_kernel::ranged::Status::Unknown => match w.confirmed(v, Evidence::Empty(p.clone())) {
                                                Some(e) => e,
                                                None => return Ok(None),
                                            },
                                            _ => Evidence::Empty(p.clone()),
                                        };
                                        let note = (*periodic && p.status() == ink_kernel::ranged::Status::Proven).then_some(DRIVE);
                                        (evidence, held, note)
                                    }
                                };
                                let c = Check { ranged: read, held, note, ..claims::in_window(Status::of(p.status()), whole, evidence) };
                                Ok(match decided(c, v.t_param(), span, false) {
                                    Ranged::Decided(c) => Some(claims::finish_later(v, &asked, bound, c, opts)),
                                    _ => None,
                                })
                            };
                            Later::Wait(
                                search,
                                Box::new(move |v: &mut ModelView, p: Found| {
                                    let limit = at_limit(&Evidence::Empty(p.clone()));
                                    match then(v, p)? {
                                        Some(c) => Ok(Some(c)),
                                        None => {
                                            if !still_exact && !ink_kernel::stop::reached() {
                                                let alone = ClaimOptions { beside: false, ..opts };
                                                let near = ranged_near(v, &again, bound, span, alone);
                                                v.set_moment(t0)?;
                                                if let Ranged::Decided(c) = near? {
                                                    return Ok(Some(claims::finish_later(v, &again, bound, c, opts)));
                                                }
                                            }
                                            later(v, &again, &roots, &first, limit)
                                        }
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
    if !v.doc.g.has_speed_reads() {
        return None;
    }
    let span = v.motion.unwrap_or((v.ctx.t, v.ctx.t));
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
