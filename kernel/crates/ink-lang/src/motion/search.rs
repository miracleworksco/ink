use super::*;

pub(crate) enum WaitMode {
    Normal,
    Banded,
    Combined { asked: Claim, through: Option<u32> },
}

pub(crate) enum Ranged {
    Decided(Check),
    Left(String, Option<Check>),
    Wait(Search, bool, Vec<(u32, (f64, f64))>, WitnessScope, f64, WaitMode),
}

pub(crate) enum WitnessScope {
    Moment { world: Option<Frame>, periodic: bool },
    Drive(Box<DriveWitness>),
}

impl WitnessScope {
    /// What a search that decided nothing leaves, as an answer may show it. Asked in a frame that moves, it
    /// stopped at a cell of that frame, whose coordinates would read as the world's: the cell is given as the
    /// box of the world the frame carries it through, or left out where only a drive's phase places the frame.
    pub(super) fn undecided(&self, v: &ModelView, e: Evidence) -> Evidence {
        match self {
            WitnessScope::Moment { world: None, .. } => e,
            WitnessScope::Drive(d) if d.world.is_none() => e,
            WitnessScope::Moment { world: Some(w), .. } => w.confirmed(v, e.clone()).unwrap_or_else(|| uncelled(e)),
            WitnessScope::Drive(_) => uncelled(e),
        }
    }
}

/// `e` without the cell an undecided search stopped at.
fn uncelled(e: Evidence) -> Evidence {
    use ink_kernel::query::Verdict;
    let drop = |verdict: Verdict| match verdict {
        Verdict::Unknown { cells, volume, ended, attained, hunt, .. } => Verdict::Unknown { cells, volume, ended, cell: None, attained, hunt },
        decided => decided,
    };
    match e {
        Evidence::Empty(p) => Evidence::Empty(ink_kernel::ranged::Proof { verdict: drop(p.verdict), ..p }),
        Evidence::Overlaps(p, x) => Evidence::Overlaps(ink_kernel::ranged::Proof { verdict: drop(p.verdict), ..p }, x),
        Evidence::ClearanceSearch { verdict, pair, res } => Evidence::ClearanceSearch { verdict: drop(verdict), pair, res },
        Evidence::Touches { overlap, gap } => Evidence::Touches { overlap: Box::new(uncelled(*overlap)), gap: Box::new(uncelled(*gap)) },
        e => e,
    }
}

pub(super) fn decided(mut c: Check, k: u32, span: (f64, f64), own: bool) -> Ranged {
    // Two points about the gap apart are of the frame it was asked in, not the world.
    if let (Status::Unknown, Evidence::ClearanceSearch { pair, .. }) = (c.status, &mut c.evidence) {
        *pair = None;
    }
    match c.status {
        Status::Unknown => Ranged::Left(
            match own {
                true => "with t ranged over the span the search was not decided within half the call's time left".into(),
                false => "with t ranged over the span the search left it undecided".into(),
            },
            Some(c),
        ),
        status => {
            let t = witness_t(&c.evidence, k);
            let m = Motion { t, ..Motion::none(if status == Status::Holds { ink_kernel::ranged::Status::Proven } else { ink_kernel::ranged::Status::Disproven }, span) };
            Ranged::Decided(Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), ..c })
        }
    }
}

pub(crate) fn ranged(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Ranged, InkError> {
    if bound.is_none()
        && (matches!(claim, Claim::Disjoint(..)) || matches!(claim, Claim::Clearance(_, _, gap) if *gap > 0.0))
        && let Some((folded, drive)) = folded_phase(v, claim, span)
        && let Ranged::Decided(c) = ranged_as_read(v, &folded, None, span, ClaimOptions { beside: false, through: Some(drive), ..opts }, None)?
        && c.status == Status::Holds
    {
        return Ok(Ranged::Decided(Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), ..c }));
    }
    // A field that reads t through several drives is asked first as read through one
    // combination of them: whole, then in pieces of its period. Only its yes is the
    // claim's.
    if !opts.in_pieces
        && bound.is_none()
        && let Some((asked, through)) = {
            let tol = claims::claim_accuracy(v, claim, opts.accuracy);
            combined(v, claim, span, tol)
        }
    {
        if opts.beside {
            match ranged_as_read(v, &asked, None, span, ClaimOptions { beside: true, in_pieces: false, through, ..opts }, None)? {
                Ranged::Decided(c) if c.status == Status::Holds => {
                    return Ok(Ranged::Decided(Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..c }));
                }
                Ranged::Wait(search, whole, read, witness_scope, charged, _) => {
                    return Ok(Ranged::Wait(search, whole, read, witness_scope, charged, WaitMode::Combined { asked, through }));
                }
                _ => {}
            }
            if !ink_kernel::stop::reached()
                && let Ranged::Decided(c) = ranged_as_read(v, &asked, None, span, ClaimOptions { beside: false, in_pieces: true, through, ..opts }, None)?
                && c.status == Status::Holds
            {
                return Ok(Ranged::Decided(Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..c }));
            }
        } else {
            for in_pieces in [false, true] {
                if let Ranged::Decided(c) = ranged_as_read(v, &asked, None, span, ClaimOptions { beside: false, in_pieces, through, ..opts }, None)?
                    && c.status == Status::Holds
                {
                    return Ok(Ranged::Decided(Check { held: c.held.map(|_| claims::Held::ToAccuracy { near: None }), note: Some(COMBINED), ..c }));
                }
                if ink_kernel::stop::reached() {
                    break;
                }
            }
        }
    }
    ranged_as_read(v, claim, bound, span, opts, proven)
}

pub(super) fn ranged_as_read(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Ranged, InkError> {
    // A blended shape is asked member by member first, each search reading one
    // member: all holding is it holding, and where one is left it is asked whole.
    if !opts.in_pieces
        && let Some(parts) = blend_members(v, claim)
    {
        let alone = ClaimOptions { beside: false, ..opts };
        let outright = each_outright(claim, parts.len());
        let mut held: Option<Check> = None;
        for part in &parts {
            match ranged_whole(v, part, bound, span, alone, None)? {
                Ranged::Decided(c) if c.status == Status::Holds && (!outright || c.held == Some(claims::Held::Outright)) => held = Some(c),
                _ => {
                    held = None;
                    break;
                }
            }
        }
        if let Some(c) = held {
            return Ok(Ranged::Decided(Check { note: Some(BLEND_MEMBERS), ..c }));
        }
    }
    // Where both repeat but for a bore's flat or a few holes, one tooth of each stands for all: asked first, as whole each
    // tooth is searched in turn (a 17:85 mesh, a flat in its pinion's bore: 36 s, and 2 s so). Not where the motion may jump:
    // it holds nowhere then. Nor where something is added to either: a hub's arm asked on its own is no less to search, and
    // asked four ways more (two links of an arm: 144 s for 1.4).
    let (parts, both) = stand::repeating_parts(v, claim).map_or((Vec::new(), false), |(parts, both)| (parts, both));
    let first = both && parts.len() == 1 && opts.goes_on;
    if first && let Some(c) = parts_hold(v, claim, &parts, bound, span, ClaimOptions { beside: false, ..opts }, PARTS)? {
        return Ok(Ranged::Decided(c));
    }
    if opts.goes_on
        && let Some((parts, accuracy)) = stand::on_a_rack(v, claim, opts)
        && let Some(c) = parts_hold(v, claim, &parts, bound, span, ClaimOptions { beside: false, accuracy: Some(accuracy), ..opts }, RACK)?
    {
        return Ok(Ranged::Decided(c));
    }
    let whole = ranged_whole(v, claim, bound, span, opts, proven)?;
    if matches!(whole, Ranged::Decided(_)) || !opts.in_pieces || first || parts.is_empty() {
        return Ok(whole);
    }
    Ok(parts_hold(v, claim, &parts, bound, span, opts, PARTS)?.map_or(whole, Ranged::Decided))
}

/// `claim`, shown by `parts` all holding, and outright where each does so; None where one does not hold.
fn parts_hold(v: &mut ModelView, claim: &Claim, parts: &[Claim], bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, note: &'static str) -> Result<Option<Check>, InkError> {
    let outright = each_outright(claim, parts.len());
    let (mut last, mut all) = (None, true);
    for part in parts {
        let Ranged::Decided(c) = ranged_whole(v, part, bound, span, opts, None)? else { return Ok(None) };
        // (Some way apart is apart outright.)
        let clear = c.held == Some(claims::Held::Outright) || matches!(claim, Claim::Disjoint(..)) && matches!(part, Claim::Clearance(..));
        if c.status != Status::Holds || outright && !clear {
            return Ok(None);
        }
        all &= clear;
        last = Some(c);
    }
    let held = |c: &Check| match claim {
        Claim::Disjoint(..) if all => Some(claims::Held::Outright),
        _ if all => c.held.clone(),
        _ => c.held.as_ref().map(|_| claims::Held::ToAccuracy { near: None }),
    };
    Ok(last.map(|c| Check { held: held(&c), note: Some(note), ..c }))
}

/// Whether a claim asked of several shapes that together contain one of its own
/// is theirs only where each holds outright. Shapes are apart to an accuracy
/// where they overlap no deeper than it, and two overlaps each under it can
/// make one over it: so shapes apart, and a clearance of 0 or less, which is
/// asked as they are (claims::decide). A clearance above 0 is the least of
/// each shape's own, and one shape alone stands for itself.
fn each_outright(claim: &Claim, parts: usize) -> bool {
    parts > 1 && !matches!(claim, Claim::Clearance(_, _, d) if *d > 0.0)
}

pub(super) const PARTS: &str = "asked of the part of a shape that repeats about its own axis (a wheel's teeth and flanges, without its bore's flat or its set screw's hole), and of what is added to it: the shape lies within them, so clear of them is clear of it";
const RACK: &str = "asked over one tooth: of what repeats of the gear, against the rack's row of teeth carried on for ever; and over the whole motion of what else either has. The row holds the rack's own, ends and all";

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameMode {
    Exact,
    World,
    NearRigid,
}

enum Try {
    Done(Ranged),
    Undecided(Ranged, bool, Option<([u32; 3], f64)>, bool),
    RetryOverT,
    RetryWorld,
}

#[cfg(test)]
pub(super) fn ranged_exact_only(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Ranged, InkError> {
    let (mut mode, mut through) = (FrameMode::Exact, true);
    loop {
        match ranged_in(v, claim, None, span, opts, mode, through, None, None)? {
            Try::Done(r) | Try::Undecided(r, ..) => return Ok(r),
            Try::RetryOverT if through => through = false,
            Try::RetryOverT | Try::RetryWorld if mode == FrameMode::Exact => {
                mode = FrameMode::World;
                through = true;
            }
            _ => unreachable!("a world search over t needs no confirming"),
        }
    }
}

pub(crate) fn exact_still(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let (Claim::Disjoint(a, b) | Claim::Clearance(a, b, _) | Claim::Touches(a, b) | Claim::Overlaps(a, b)) = *claim else { return Ok(None) };
    let roots = [a, b];
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let id_world = [Var::X, Var::Y, Var::Z].map(|x| v.doc.g.var(x));
    let kind = over_bands(v, &roots, |v, _| {
        let m = exact_moving_frame(v, claim, span, Some(tol))?;
        if m.2 != 0.0 {
            return None;
        }
        let mapped = [v.doc.g.replace(a, &m.0), v.doc.g.replace(b, &m.0)];
        if !v.doc.g.depends_on_t(mapped[0]) && !v.doc.g.depends_on_t(mapped[1]) {
            Some(true)
        } else if opts.beside && m.1 == id_world {
            // World-frame axisymmetric split (e.g. a rotating bearing's static outer ring
            // against a static plate): try a fast bounded exact ranged proof before falling
            // back to 17-moment sampling.
            Some(false)
        } else {
            None
        }
    });
    let Some(is_still) = kind else {
        return Ok(None);
    };
    let alone = ClaimOptions { beside: false, ..opts };
    let prev_boxes = if is_still { None } else { Some(v.give_boxes(1 << 16)) };
    let res = ranged_in(v, claim, None, span, alone, FrameMode::Exact, false, None, None);
    if let Some(prev) = prev_boxes {
        v.search_boxes = prev;
    }
    match res? {
        Try::Done(Ranged::Decided(c)) => Ok(Some(c)),
        Try::Undecided(Ranged::Left(why, Some(c)), false, _, true) if is_still => {
            let m = Motion::none(ink_kernel::ranged::Status::Unknown, span);
            Ok(Some(Check { motion: Some(Stepped { ranged: true, left: Some(why), ..Stepped::of(m, true, None) }), ..c }))
        }
        _ => Ok(None),
    }
}

/// A pair asked at one moment for all: what each shape stays within ([`standing`]), seen from the frame the pair moves
/// least in. It holds, or is stuck at the gap asked; else None.
pub(super) fn as_standing(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let (Claim::Disjoint(a, b) | Claim::Clearance(a, b, _)) = *claim else { return Ok(None) };
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    let k = v.t_param();
    let stands = over_bands(v, &[a, b], |v, _| {
        let m = exact_moving_frame(v, claim, span, Some(tol)).filter(|m| m.2 == 0.0)?;
        let read = [a, b].map(|f| v.doc.g.replace(f, &m.0));
        let wires = v.doc.wires_in(&read);
        let same = cancel_in_frame(v, &read, &wires, span, k, None);
        let [a, b] = read.map(|f| v.doc.g.replace_equal(f, &same));
        Some((standing::standing(&mut v.doc.g, a)?, standing::standing(&mut v.doc.g, b)?))
    });
    let Some((sa, sb)) = stands else { return Ok(None) };
    let (motion, boxes) = (v.motion.take(), v.search_boxes);
    v.search_boxes = STANDING_BOXES.min(boxes);
    let alone = ClaimOptions { beside: false, ..opts };
    let asked = match *claim {
        Claim::Clearance(_, _, d) => Claim::Clearance(sa, sb, d),
        _ => Claim::Disjoint(sa, sb),
    };
    let c = claims::check(v, asked, None, alone);
    (v.motion, v.search_boxes) = (motion, boxes);
    let c = c?;
    let over = |m: Motion, c: Check| Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), note: Some(STANDING), ..c };
    if c.status == Status::Holds {
        // To the accuracy alone, it says where they touch: a point of what they stay within, not of them.
        if matches!(claim, Claim::Disjoint(..)) && c.held != Some(claims::Held::Outright) {
            return Ok(None);
        }
        return Ok(Some(over(Motion::none(ink_kernel::ranged::Status::Proven, span), c)));
    }
    // What they stay within is as near as asked and no nearer: no moment is a no, and what is left is to say so.
    if opts.level_gap != claims::LevelGap::Stop || c.stuck().is_none() {
        return Ok(None);
    }
    let c = Check { evidence: uncelled(c.evidence.clone()), ..c };
    Ok(Some(over(Motion::none(ink_kernel::ranged::Status::Unknown, span), c)))
}

const STANDING: &str = "asked at one moment of what each shape stays within at all of them: without the cuts that move past the other, and with what slides as the strip it sweeps";

/// Boxes such a search may read: what stays within more than a shape does may touch where the shape never comes.
const STANDING_BOXES: usize = 1 << 20;

pub(super) fn ranged_near(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions) -> Result<Ranged, InkError> {
    let mut through = true;
    loop {
        match ranged_in(v, claim, bound, span, opts, FrameMode::NearRigid, through, None, None)? {
            Try::Done(r) | Try::Undecided(r, ..) => return Ok(r),
            Try::RetryOverT if through => through = false,
            Try::RetryOverT | Try::RetryWorld => return Ok(Ranged::Left("with t ranged over the span the search left it undecided".into(), None)),
        }
    }
}

pub(super) fn ranged_whole(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Ranged, InkError> {
    // A turning shape whose fold overruns the circle is asked first as its cover,
    // which repeats by the fold (each blend member as its own): only its yes is
    // the claim's. The search reads those placements, and no others, as covers.
    if bound.is_none()
        && let Some((asked, covers)) = covered(v, claim)
    {
        let kept = std::mem::replace(&mut v.covers, covers);
        let (asked, _) = ink_kernel::stop::within(0.5, || ranged_as_is(v, &asked, None, span, ClaimOptions { beside: false, ..opts }, None));
        v.covers = kept;
        if let Ok(Ranged::Decided(c)) = asked
            && c.status == Status::Holds
        {
            let held = c.held.map(|h| match h {
                h @ claims::Held::SetAside { .. } => h,
                _ => claims::Held::ToAccuracy { near: None },
            });
            return Ok(Ranged::Decided(Check { held, ..c }));
        }
    }
    ranged_as_is(v, claim, bound, span, opts, proven)
}

fn ranged_as_is(v: &mut ModelView, claim: &Claim, bound: Option<u32>, span: (f64, f64), opts: ClaimOptions, proven: Option<ProvenBox>) -> Result<Ranged, InkError> {
    let (mut mode, mut through) = (FrameMode::Exact, true);
    let mut tried_exact: Option<([u32; 3], f64)> = None;
    let mut exact_left: Option<Ranged> = None;
    loop {
        match ranged_in(v, claim, bound, span, opts, mode, through, tried_exact, proven)? {
            Try::Done(r) => return Ok(r),
            Try::Undecided(left, own, sig, still) => {
                let try_near = !(mode == FrameMode::NearRigid || (mode == FrameMode::Exact && still) || own || opts.in_pieces);
                if try_near && !ink_kernel::stop::reached() {
                    tried_exact = sig;
                    exact_left = Some(left);
                    mode = FrameMode::NearRigid;
                    through = true;
                } else {
                    return Ok(exact_left.unwrap_or(left));
                }
            }
            Try::RetryOverT if through => through = false,
            Try::RetryOverT | Try::RetryWorld if mode == FrameMode::Exact => {
                mode = FrameMode::World;
                through = true;
            }
            Try::RetryOverT | Try::RetryWorld if mode == FrameMode::NearRigid => {
                return Ok(exact_left.unwrap_or_else(|| Ranged::Left("with t ranged over the span the search left it undecided".into(), None)));
            }
            _ => unreachable!("a world search over t needs no confirming"),
        }
    }
}

// Internal search-mode dispatcher forwarding claim, frame, and retry context.
#[allow(clippy::too_many_arguments)]
fn ranged_in(
    v: &mut ModelView,
    claim: &Claim,
    bound: Option<u32>,
    span: (f64, f64),
    opts: ClaimOptions,
    mode: FrameMode,
    through: bool,
    tried_exact: Option<([u32; 3], f64)>,
    proven: Option<ProvenBox>,
) -> Result<Try, InkError> {
    let roots: Vec<u32> = v.doc.claim_roots(claim).into_iter().chain(bound).collect();
    let (scope, k) = match scope_over(v, &roots, span) {
        Ok(s) => s,
        Err(why) => return Ok(Try::Done(Ranged::Left(why, None))),
    };
    let (ctx, motion) = (std::mem::replace(&mut v.ctx, scope), v.motion.take());
    let r = scoped(v, claim, bound, span, opts, (mode, through), tried_exact, k, &roots, proven);
    (v.ctx, v.motion) = (ctx, motion);
    r
}

pub(crate) fn scope_over(v: &mut ModelView, roots: &[u32], span: (f64, f64)) -> Result<(Ctx, u32), String> {
    let k = v.t_param();
    solved_over_t(v, roots, span)?;
    let mut c = v.ctx.clone();
    c.params[k as usize] = ink_core::eval::span_mid(span);
    c.p_spans = c.p_spans.with_band(k, span);
    c.derive();
    Ok((c, k))
}

/// Bound the field's cancellations before narrowing the substituted drive to one period.
pub(super) fn cancel_in_frame(v: &mut ModelView, read: &[u32], wires: &[u32], span: (f64, f64), k: u32, drive: Option<&Drive>) -> std::collections::HashMap<u32, u32> {
    let mut over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
    if let Some(d) = drive {
        over.p_spans.narrow(k, d.range);
        over.params[k as usize] = ink_core::eval::span_mid(d.range);
    }
    // (A wire drawn in this frame has nothing left to cancel, and takes longest to find that of.)
    let one = v.doc.g.constant(1.0);
    let wires: std::collections::HashMap<u32, u32> = wires.iter().map(|&w| (w, one)).collect();
    let read: Vec<u32> = read.iter().map(|&n| if wires.is_empty() { n } else { v.doc.g.replace(n, &wires) }).collect();
    ink_kernel::rigid::cancelled(&mut v.doc.g, &read, &over, &|x| x == Var::T || x == Var::Param(k))
}

// Internal scoped search driver taking the active scope, frame mode, and claim state.
#[allow(clippy::too_many_arguments)]
fn scoped(
    v: &mut ModelView,
    claim: &Claim,
    bound: Option<u32>,
    span: (f64, f64),
    opts: ClaimOptions,
    (mode, through): (FrameMode, bool),
    tried_exact: Option<([u32; 3], f64)>,
    k: u32,
    roots: &[u32],
    proven: Option<ProvenBox>,
) -> Result<Try, InkError> {
    if mode != FrameMode::NearRigid
        && let Some(why) = sweeps_far(v, roots, span)
    {
        return Ok(Try::Undecided(Ranged::Left(why, None), false, None, false));
    }
    let t = v.doc.g.var(Var::Param(k));
    if opts.in_pieces && !through {
        return Ok(Try::Done(Ranged::Left("its motion shows no period to ask in pieces".into(), None)));
    }
    let tol = claims::claim_accuracy(v, claim, opts.accuracy);
    // A frame, what cancels in it and a period are each worked out with every band the
    // claim has yet to range ranged (`over_bands`): none holds of the one number a
    // param with an allowance is written as.
    let frame = match mode {
        FrameMode::Exact => over_bands(v, roots, |v, _| exact_moving_frame(v, claim, span, Some(tol))),
        FrameMode::World => None,
        FrameMode::NearRigid => {
            let Some(m) = over_bands(v, roots, |v, _| moving_frame(v, claim, span, Some(tol))) else {
                return Ok(Try::RetryWorld);
            };
            if tried_exact == Some((m.1, m.2)) {
                return Ok(Try::RetryWorld);
            }
            Some(m)
        }
    };
    let frame_sig = frame.as_ref().map(|f| (f.1, f.2));
    let charge = frame.as_ref().map_or(0.0, |f| f.2);
    let tn = v.doc.g.var(Var::T);
    let drive = match through {
        true => {
            let moves = roots.iter().any(|&n| {
                let n = frame.as_ref().map_or(n, |m| v.doc.g.replace(n, &m.0));
                v.doc.g.depends_on_t(n)
            });
            moves.then(|| drive(v, claim, roots, span, k, opts.through)).flatten()
        }
        false => None,
    };
    if opts.in_pieces && drive.is_none() {
        return Ok(Try::Done(Ranged::Left("its motion shows no period to ask in pieces".into(), None)));
    }
    let by: std::collections::HashMap<u32, u32> = [(drive.as_ref().map_or(tn, |d| d.node), t)].into();
    let moments = drive.as_ref().is_none_or(|d| d.node == tn && d.slack == 0.0);
    let witness_scope = match drive.as_ref().filter(|_| !moments) {
        Some(d) => WitnessScope::Drive(Box::new(DriveWitness {
            node: d.node,
            scope: v.ctx.clone(),
            k,
            span,
            world: frame.as_ref().map(|f| f.1),
            tol,
            charge: interval::add_up(charge, d.slack),
        })),
        None => WitnessScope::Moment { world: frame.as_ref().and_then(|f| Frame::new(v, claim, f.1, k, span, tol, charge)), periodic: drive.is_some() },
    };
    let mut wires = Vec::new();
    let mut on = |n: u32| {
        let n = match &frame {
            Some(m) => v.doc.g.replace(n, &m.0),
            None => n,
        };
        if frame.is_some() {
            wires.extend(v.doc.wires_in(&[n]));
        }
        v.doc.g.replace(n, &by)
    };
    let Some(asked) = with_nodes(claim, &mut on) else {
        return Ok(Try::Done(Ranged::Left("a claim of this kind is not ranged".into(), None)));
    };
    let asked = match (asked, bound.map(&mut on)) {
        (Claim::Value(f, cmp, _), Some(b)) => Claim::Value(v.doc.g.sub(f, b), cmp, 0.0),
        (_, Some(_)) => return Ok(Try::Done(Ranged::Left("its bound moves (reads t), and is not ranged".into(), None))),
        (c, None) => c,
    };
    let asked = match frame.is_some() {
        false => asked,
        true => {
            let read = v.doc.claim_roots(&asked);
            let wires: Vec<u32> = wires.iter().map(|&w| v.doc.g.replace(w, &by)).collect();
            let same = over_bands(v, roots, |v, _| Some(cancel_in_frame(v, &read, &wires, span, k, drive.as_ref()))).unwrap_or_default();
            if ink_kernel::stop::reached() {
                let c = claims::checked(Status::Unknown, claims::Evidence::Stopped);
                return Ok(Try::Done(Ranged::Left("the time limit stopped the moving frame search".into(), Some(c))));
            }
            match same.is_empty() {
                true => asked,
                false => with_nodes(&asked, &mut |n| v.doc.g.replace_equal(n, &same)).expect("a claim of its kind"),
            }
        }
    };
    let read = v.doc.claim_roots(&asked);
    if drive.is_some() && v.doc.g.reachable(&read).contains(&tn) {
        return Ok(Try::RetryOverT);
    }
    let slack = drive.as_ref().map_or(0.0, |d| d.slack);
    let charged = interval::add_up(charge, slack);
    let retry_charge = || if drive.is_some() && slack > 0.0 { Try::RetryOverT } else { Try::RetryWorld };
    let (asked, opts) = match asked {
        _ if charged == 0.0 => (asked, opts),
        // Printability is checked in world build (+z) coordinates.
        Claim::Print(..) => return Ok(retry_charge()),
        Claim::Clearance(a, b, gap) if gap > 0.0 => (Claim::Clearance(a, b, interval::add_up(gap, charged)), opts),
        Claim::Empty(..) | Claim::Disjoint(..) | Claim::Subset(..) | Claim::Clearance(..) => {
            let less = -interval::add_up(-tol, charged);
            if !(less > 0.0) {
                return Ok(retry_charge());
            }
            (asked, ClaimOptions { accuracy: Some(less), ..opts })
        }
        Claim::Overlaps(..) if slack == 0.0 => (asked, ClaimOptions { accuracy: Some(interval::add_up(tol, charged)), ..opts }),
        _ => return Ok(retry_charge()),
    };
    match &drive {
        Some(d) => {
            v.ctx.p_spans.narrow(k, d.window);
            v.ctx.params[k as usize] = ink_core::eval::span_mid(d.window);
        }
        None => {
            let tapes: Vec<Tape> = read.iter().map(|&n| Tape::new(&v.doc.g, n)).collect();
            // The search keeps its own scope: only spans the period actually shortens are taken.
            if let Some((changed, t_span)) = over_bands(v, roots, |v, _| {
                let one = ink_core::period::quotient(&tapes.iter().collect::<Vec<_>>(), &v.ctx)?;
                let changed: Vec<(u32, (f64, f64), f64)> =
                    one.p_spans.iter().filter(|s| !s.derived && v.ctx.p_spans.get(s.k) != Some(s.span)).map(|s| (s.k, s.span, one.params[s.k as usize])).collect();
                let t_span = (one.t_span != v.ctx.t_span).then_some((one.t_span, one.t));
                Some((changed, t_span))
            }) {
                for (pk, pspan, pval) in changed {
                    v.ctx.p_spans.narrow(pk, pspan);
                    v.ctx.params[pk as usize] = pval;
                }
                if let Some((ts, tv)) = t_span {
                    (v.ctx.t_span, v.ctx.t) = (ts, tv);
                }
            }
        }
    }
    let at_span = |mut r: Vec<(u32, (f64, f64))>| {
        if !moments && let Some(t) = r.iter_mut().find(|x| x.0 == k) {
            t.1 = span;
        }
        r
    };
    let world_reach: Option<(u32, crate::Reach)> = proven.and_then(|pb| {
        if frame.is_some() || drive.as_ref().is_some_and(|d| d.node != tn) {
            return None;
        }
        if v.ctx.t_span.is_some() || v.ctx.p_spans.is_derived(k) {
            return None;
        }
        let (k_lo, k_hi) = v.ctx.p_spans.get(k)?;
        if !(pb.span.0 <= k_lo && k_lo <= k_hi && k_hi <= pb.span.1) {
            return None;
        }
        let target = match (claim, &asked) {
            (Claim::Disjoint(ca, cb), Claim::Disjoint(aa, ab)) if v.doc.g.max(*ca, *cb) == pb.field => v.doc.g.max(*aa, *ab),
            (Claim::Subset(ca, _), Claim::Subset(aa, _)) if *ca == pb.field => *aa,
            _ => return None,
        };
        if v.doc.g.reachable(&[target]).contains(&tn) {
            return None;
        }
        Some((target, crate::Reach { lo: pb.region.0, hi: pb.region.1, whole: true, stopped: false }))
    });
    let bands = claims::banded_reads(v, roots);
    let banded_ctx = if !bands.is_empty()
        && opts.beside
        && !v.plane
        // (A conditional estimate has no error of its own to range: it applies, and is the number written, or has no value.)
        && v.doc.solves_read(roots).iter().all(|&i| v.doc.is_conditional(i))
        && bands.iter().all(|&(bk, w)| w.is_finite() && v.ctx.p_spans.get(bk as u32).is_none())
    {
        Some(claims::over_band(v, &bands))
    } else {
        None
    };
    let can_wait = !v.plane && (bands.is_empty() || banded_ctx.is_some());
    let wait_mode = if banded_ctx.is_some() { WaitMode::Banded } else { WaitMode::Normal };
    match (opts.beside && can_wait, &asked) {
        // A detached search runs the kernel on the context as written (or over finite
        // shape-allowance bands for `WaitMode::Banded`, accepting only `Proven`).
        (true, Claim::Disjoint(a, b)) => {
            let tol = claims::claim_accuracy(v, &asked, opts.accuracy);
            let f = v.doc.g.max(*a, *b);
            let search_ctx = banded_ctx.unwrap_or_else(|| v.ctx.clone());
            let use_cached = bands.is_empty();
            if use_cached
                && let Some((target, r)) = world_reach
                && target == f
            {
                v.seed_reach(f, r);
            }
            let (tape, region, whole, reach_pending) = match if use_cached { v.cached_reach(f) } else { None } {
                Some(r) => {
                    if r.stopped {
                        let c = claims::checked(Status::Unknown, claims::Evidence::Stopped);
                        return Ok(Try::Done(Ranged::Left("the time limit stopped the bounds search".into(), Some(c))));
                    }
                    (v.clipped(f), (r.lo, r.hi), r.whole, None)
                }
                None => {
                    let raw = std::sync::Arc::new(Tape::new(&v.doc.g, f));
                    let window = v.doc.domain();
                    (raw.clone(), window, false, Some((raw, window)))
                }
            };
            Ok(Try::Done(Ranged::Wait(
                Search { tape, except: None, ctx: search_ctx, region, reach_pending, opts: v.proof_options(opts.res, tol), meets: false },
                whole,
                at_span(v.ranged_reads(&read)),
                witness_scope,
                charged,
                wait_mode,
            )))
        }
        (true, Claim::Subset(a, b)) => {
            let tol = claims::claim_accuracy(v, &asked, opts.accuracy);
            let reach_target = claims::subset_reach(*a, *b);
            let search_ctx = banded_ctx.unwrap_or_else(|| v.ctx.clone());
            let use_cached = bands.is_empty();
            if use_cached
                && let Some((target, r)) = world_reach
                && target == reach_target
            {
                v.seed_reach(reach_target, r);
            }
            let f = claims::subset_field(&mut v.doc.g, *a, *b);
            let (tape, except, region, whole, reach_pending) = match if use_cached { v.cached_reach(reach_target) } else { None } {
                Some(r) => {
                    if r.stopped {
                        let c = claims::checked(Status::Unknown, claims::Evidence::Stopped);
                        return Ok(Try::Done(Ranged::Left("the time limit stopped the bounds search".into(), Some(c))));
                    }
                    let clip = v.clip_to(f, r);
                    let tape = std::sync::Arc::new(Tape::new(&v.doc.g, clip));
                    let except = Some(ink_kernel::query::Except { a: v.clipped(*a), b: std::sync::Arc::new(Tape::new(&v.doc.g, *b)) });
                    (tape, except, (r.lo, r.hi), r.whole, None)
                }
                None => {
                    let window = v.doc.domain();
                    let rt = std::sync::Arc::new(Tape::new(&v.doc.g, reach_target));
                    let tape = std::sync::Arc::new(Tape::new(&v.doc.g, f));
                    let except = Some(ink_kernel::query::Except {
                        a: if *a == reach_target { rt.clone() } else { std::sync::Arc::new(Tape::new(&v.doc.g, *a)) },
                        b: std::sync::Arc::new(Tape::new(&v.doc.g, *b)),
                    });
                    (tape, except, window, false, Some((rt, window)))
                }
            };
            Ok(Try::Done(Ranged::Wait(
                Search { tape, except, ctx: search_ctx, region, reach_pending, opts: v.proof_options(opts.res, tol), meets: false },
                whole,
                at_span(v.ranged_reads(&read)),
                witness_scope,
                charged,
                wait_mode,
            )))
        }
        _ => {
            let (c, own) = ink_kernel::stop::within(if opts.beside { 1.0 } else { 0.5 }, || match (&drive, opts.in_pieces) {
                (Some(d), true) => in_pieces(v, &asked, opts, k, d.window, world_reach),
                _ => {
                    if let Some((target, r)) = world_reach {
                        v.seed_reach(target, r);
                    }
                    claims::decide(v, asked, opts)
                }
            });
            let ranged = at_span(v.ranged_reads(&read));
            let c = c?;
            // Charged shapes cannot prove an overlap disjoint outright; retry uncharged.
            if charged > 0.0 && matches!(claim, Claim::Overlaps(..)) && c.status == Status::Fails {
                return Ok(retry_charge());
            }
            let mut c = Check { accuracy: c.accuracy.map(|_| tol), held: c.held.map(|h| h.charged(charged)), ..c };
            // A drive search records its near point at an angle. Reporting it as a time would put the point at a different pose.
            if let (WitnessScope::Drive(_), Some(claims::Held::ToAccuracy { near })) = (&witness_scope, &mut c.held) {
                *near = None;
            }
            let c = match (&witness_scope, c.status) {
                (WitnessScope::Drive(d), status) if status == Status::Fails || status == Status::Holds && matches!(claim, Claim::Overlaps(..) | Claim::Touches(..)) => {
                    let Some(evidence) = c.accuracy.and_then(|_| d.confirmed(v, claim, bound, c.evidence)) else {
                        return Ok(Try::RetryOverT);
                    };
                    Check { evidence, ..c }
                }
                (WitnessScope::Drive(_), Status::Holds) => Check { note: c.note.or(Some(DRIVE)), ..c },
                (WitnessScope::Moment { world: Some(w), .. }, status) if status != Status::Unknown => match w.confirmed(v, c.evidence.clone()) {
                    Some(evidence) => Check { evidence, held: c.held.clone().map(|h| w.held(v, h)), ..c },
                    None => return Ok(Try::RetryWorld),
                },
                (scope, Status::Unknown) => Check { evidence: scope.undecided(v, c.evidence), ..c },
                _ => c,
            };
            let c = if moments && drive.is_some() && c.status == Status::Holds { Check { note: c.note.or(Some(DRIVE)), ..c } } else { c };
            // Tightened `tol - charged` may exhaust boxes where an uncharged search at full `tol` decides.
            if charged > 0.0 && c.status == Status::Unknown && !own && !ink_kernel::stop::reached() && !opts.in_pieces {
                if drive.is_some() {
                    return Ok(Try::RetryOverT);
                }
                if frame.is_some() {
                    return Ok(Try::RetryWorld);
                }
            }
            let still = charged == 0.0
                && !v.doc.g.reachable(&read).iter().any(|&n| match v.doc.g.nodes[n as usize] {
                    Node::Var(Var::T) => true,
                    Node::Var(Var::Param(pk)) => pk == k,
                    _ => false,
                });
            let r = decided(Check { ranged, ..c }, k, span, own);
            Ok(match r {
                Ranged::Left(..) => Try::Undecided(r, own, frame_sig, still),
                other => Try::Done(other),
            })
        }
    }
}

fn solved_over_t(v: &ModelView, roots: &[u32], span: (f64, f64)) -> Result<(), String> {
    let follow = v.doc.follow();
    let mut guarded = Ok(());
    let unbounded = |i: &usize| {
        let s = &v.doc.solves[*i];
        let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
        let Some(shown) = v.doc.guard_within_allowances(*i, &over) else { return s.on_t };
        if let (Err(why), true) = (shown, guarded.is_ok()) {
            guarded = Err(crate::estimate::not_over(&why, span));
        }
        false
    };
    let found = v.doc.solves_read(roots).into_iter().find(unbounded);
    let Some(i) = found else { return guarded };
    if let Some(&r) = follow.rests_on(i).iter().find(|&&r| v.ctx.p_spans.get(r as u32).is_some()) {
        return Err(format!("it reads {}, which rests on ranged '{}' and is followed along t at one value of it", follow.followed(i).2, v.doc.params[r].name));
    }
    Err(format!("it reads {}, which rests on a value measured at moments along t (an effort at its steps, a simulation's state), not bounded", follow.followed(i).2))
}

pub(super) fn held_beside(v: &ModelView, p: &ink_kernel::ranged::Proof, (tape, ctx): &(std::sync::Arc<Tape>, Ctx), world: Option<&Frame>) -> Option<claims::Held> {
    if p.status() != ink_kernel::ranged::Status::Proven {
        return None;
    }
    let points = if p.exact { Vec::new() } else { claims::Held::scoped(p, tape, ctx) };
    let h = claims::Held::confirmed_at(p.exact, points, tape, ctx);
    Some(match world {
        Some(w) => w.held(v, h),
        None => h,
    })
}
