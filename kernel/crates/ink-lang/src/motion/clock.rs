use super::*;

type Space = [interval::I; 3];

/// The claim reads a part only where `field` is at most 0 (`below`) or at least 0.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Side {
    field: u32,
    below: bool,
}

pub(super) fn required_drives(doc: &crate::Doc, roots: Vec<(u32, Space, Vec<Side>)>, fixed: bool) -> Vec<(DriveRead, Space, Vec<Side>, bool)> {
    let mut todo: Vec<_> = roots.into_iter().map(|(f, b, sides)| (f, b, sides, false)).collect();
    let mut providers = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    let mut drives = Vec::new();
    while let Some((f, b, sides, integrated)) = todo.pop() {
        for &read in doc.g.motion_reads(f) {
            match read {
                MotionRead::Param(k) => {
                    if let Some(s) = doc.solves.iter().find(|s| s.owns.contains(&(k as usize)))
                        && providers.insert((s.ext, integrated))
                    {
                        let form = &doc.ext[s.ext];
                        todo.extend(form.form.integration_inputs().iter().map(|&f| (f, [interval::I::ENTIRE; 3], Vec::new(), true)));
                        let checks = (fixed && !integrated).then_some(form.form.as_ref());
                        todo.extend(doc.collect_inputs(&form.reads, false, checks).into_iter().map(|f| (f, [interval::I::ENTIRE; 3], Vec::new(), integrated)));
                    }
                }
                MotionRead::Drive(d) if seen.insert((d, b.map(|i| (i.lo.to_bits(), i.hi.to_bits())), sides.clone(), integrated)) => drives.push((d, b, sides.clone(), integrated)),
                MotionRead::Drive(_) | MotionRead::Offset(_) => {}
            }
        }
    }
    drives
}

pub(crate) fn speed_params(doc: &crate::Doc, f: u32) -> impl Iterator<Item = u32> + '_ {
    doc.g.motion_reads(f).iter().filter_map(|r| match *r {
        MotionRead::Param(k) => doc.g.var_node(Var::Param(k)),
        _ => None,
    })
}

/// Inputs a speed check can ask for, including drives reached through an
/// estimate's condition. A folded derivative may no longer read them itself.
pub(crate) fn drive_inputs(doc: &crate::Doc, roots: &[u32]) -> Vec<u32> {
    if !doc.g.has_speed_reads() {
        return Vec::new();
    }
    let fields = roots.iter().map(|&f| (f, [interval::I::ENTIRE; 3], Vec::new())).collect();
    required_drives(doc, fields, false).into_iter().flat_map(|(d, ..)| std::iter::once(d.field).chain(d.at.into_iter().flatten())).collect()
}

pub(crate) fn needs_speed(doc: &crate::Doc, f: u32) -> bool {
    doc.g.has_speed_reads() && !doc.g.motion_reads(f).is_empty() && !required_drives(doc, vec![(f, [interval::I::ENTIRE; 3], Vec::new())], false).is_empty()
}

/// A select reads each input only on its side of the condition, so a drive beneath
/// one is checked only where the claim reads it. The walk passes only through
/// pointwise nodes that read nothing beyond their inputs.
pub(super) fn read_sides(doc: &crate::Doc, roots: Vec<(u32, Space, Vec<Side>)>) -> Vec<(u32, Space, Vec<Side>)> {
    const WALK: usize = 4096;
    let mut todo = roots;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    while let Some((f, b, sides)) = todo.pop() {
        let reads = doc.g.motion_reads(f);
        if reads.is_empty() || !seen.insert((f, b.map(|i| (i.lo.to_bits(), i.hi.to_bits())), sides.clone())) {
            continue;
        }
        let node = doc.g.nodes[f as usize];
        let (inputs, k) = node.children();
        let pointwise = matches!(node, Node::Un(..) | Node::Bin(..) | Node::Select(..) | Node::Tag(..) | Node::Real(..));
        if !pointwise || seen.len() > WALK || !reads.iter().any(|r| matches!(r, MotionRead::Drive(_))) || !reads_only(doc, f, &inputs[..k]) {
            out.push((f, b, sides));
            continue;
        }
        match node {
            Node::Select(c, x, y) => {
                let on = |below| [sides.as_slice(), &[Side { field: c, below }]].concat();
                todo.extend([(x, b, on(true)), (y, b, on(false)), (c, b, sides)]);
            }
            _ => todo.extend(inputs[..k].iter().map(|&n| (n, b, sides.clone()))),
        }
    }
    out
}

/// What `f` reads is exactly what its inputs read.
fn reads_only(doc: &crate::Doc, f: u32, inputs: &[u32]) -> bool {
    let mut reads: Vec<MotionRead> = inputs.iter().flat_map(|&n| doc.g.motion_reads(n).iter().copied()).collect();
    reads.sort_unstable();
    reads.dedup();
    reads == doc.g.motion_reads(f)
}

/// A range claim, `(max region violation)`, reads its violation only inside its
/// region, which reaches no further over the span once its own drives are checked
/// everywhere.
pub(super) fn inside_region(v: &mut crate::view::ModelView, f: u32, region: u32, span: (f64, f64)) -> Vec<(u32, Space, Vec<Side>)> {
    let space = [interval::I::ENTIRE; 3];
    let violation = match v.doc.g.nodes[f as usize] {
        Node::Bin(BinOp::Max, a, b) if a == region => b,
        Node::Bin(BinOp::Max, a, b) if b == region => a,
        _ => return vec![(f, space, Vec::new())],
    };
    if !reads_only(&v.doc, f, &[region, violation]) || v.doc.solves_read(&[region]).iter().any(|&i| v.doc.solves[i].on_t) {
        return vec![(f, space, Vec::new())];
    }
    // The region is bounded where the claim reads it: with its providers' values, not
    // their defaults. Unprovided (or an eager provider's default already refused), the
    // claim is checked over all of space.
    if v.want(&[region]).is_err() || v.refusal(&[region]).is_some() {
        return vec![(f, space, Vec::new())];
    }
    let mut ctx = v.ctx.clone();
    if span.0 < span.1 {
        (ctx.t, ctx.t_span) = (ink_core::eval::span_mid(span), Some(span));
    }
    let r = v.doc.reach(region, &ctx);
    if !r.whole || r.stopped || v.doc.g.motion_reads(violation).is_empty() {
        return vec![(region, space, Vec::new()), (violation, space, vec![Side { field: region, below: true }])];
    }
    // A region inside the 1 m window reaches the whole window; its cells that may be
    // inside bound it tighter, and none means the claim never reads its violation.
    let tape = std::sync::Arc::new(Tape::new(&v.doc.g, region));
    let (lo, hi) = match crate::query::bounds_with_limit(&tape, &ctx, r.lo, r.hi, ink_kernel::stop::Limit::current()) {
        Ok(Some((lo, hi, _))) => (lo, hi),
        Ok(None) => return vec![(region, space, Vec::new())],
        Err(_) => (r.lo, r.hi),
    };
    let inside = std::array::from_fn(|k| interval::I::new(lo[k], hi[k]));
    vec![(region, space, Vec::new()), (violation, inside, vec![Side { field: region, below: true }])]
}

/// What of `b` a side may read: a slab at either end of an axis the side reads,
/// proven unread, is shaved off, its far face found by bisecting the floats between
/// the ends. Only a slab tested unread is cut, so every point the side could read
/// stays, its condition's 0 and a non-finite condition included. `None` when none of
/// `b` is read. Past the deadline it stops and keeps the face it is on.
pub(super) fn shaved(mut b: Space, axes: [bool; 3], stopped: impl Fn() -> bool, unread: impl Fn(Space) -> bool) -> Option<Space> {
    // Floats in order as integers, so a bisection over them meets the infinities too.
    let key = |x: f64| i128::from(if x.is_sign_negative() { x.to_bits() as i64 ^ i64::MAX } else { x.to_bits() as i64 });
    let float = |k: i128| f64::from_bits((if k < 0 { k as i64 ^ i64::MAX } else { k as i64 }) as u64);
    if stopped() {
        return Some(b);
    }
    if unread(b) {
        return None;
    }
    for k in (0..3).filter(|&k| axes[k]) {
        for upper in [false, true] {
            if !(b[k].lo < b[k].hi) {
                continue;
            }
            let (end, other) = if upper { (b[k].hi, b[k].lo) } else { (b[k].lo, b[k].hi) };
            let slab = |m: f64| {
                let mut s = b;
                s[k] = if upper { interval::I::new(m, end) } else { interval::I::new(end, m) };
                s
            };
            if stopped() {
                return Some(b);
            }
            if !unread(slab(end)) {
                continue;
            }
            let (mut cut, mut kept) = (key(end), key(other));
            while (kept - cut).abs() > 1 {
                if stopped() {
                    return Some(b);
                }
                let m = cut + (kept - cut) / 2;
                if unread(slab(float(m))) { cut = m } else { kept = m }
            }
            let m = float(cut);
            b[k] = if upper { interval::I::new(b[k].lo, m) } else { interval::I::new(m, b[k].hi) };
        }
    }
    if stopped() {
        return Some(b);
    }
    if unread(b) { None } else { Some(b) }
}

// Derivatives at endpoints/switches require a two-sided neighbourhood.
fn neighbourhood((a, b): (f64, f64)) -> (f64, f64) {
    (a.next_down(), b.next_up())
}

pub(super) fn drive_jump(
    v: &mut ModelView,
    read: DriveRead,
    b: Space,
    sides: &[Side],
    span: (f64, f64),
    stopped: impl Fn() -> bool + Copy,
) -> Option<((f64, f64), Evidence, bool)> {
    let (drive, at) = (read.field, read.at);
    let check = LocalDrive::new(&v.doc, read);
    // A side read on the model clock alone is enclosed in the drive's own scope. An
    // eager provider that has already refused leaves a stale default behind, so a side
    // the refusal covers would narrow space from an answer it cannot trust.
    let sides: Vec<Side> = sides
        .iter()
        .copied()
        .filter(|s| !v.doc.solves_read(&[s.field]).iter().any(|&i| v.doc.solves[i].on_t) && v.want(&[s.field]).is_ok() && v.refusal(&[s.field]).is_none())
        .collect();
    let sides: Vec<(Tape, bool, [bool; 3])> = sides
        .iter()
        .map(|s| {
            let tape = Tape::new(&v.doc.g, s.field);
            let axes = [Var::X, Var::Y, Var::Z].map(|a| tape.ssa.iter().any(|i| matches!(i.op, ink_core::tape::Op::Var(x) if x == a)));
            (tape, s.below, axes)
        })
        .collect();
    let spatial = sides.iter().any(|s| s.2.contains(&true));
    let moving: Vec<_> = v.doc.solves_read(&[drive]).into_iter().filter(|&i| v.doc.solves[i].on_t).collect();
    let roots: Vec<_> = std::iter::once(drive).chain(at.into_iter().flatten()).collect();
    if let Err(e) = v.want(&roots) {
        return Some((span, Evidence::Unsolved(e), false));
    }
    if let Some(e) = v.refusal(&roots) {
        return Some((span, Evidence::Unsolved(e), false));
    }
    // Simulated coordinates preserve C^1 continuity under globally Lipschitz unary ops.
    if !moving.is_empty() && at.is_none() && !read.near_params && !read.near_space.contains(&true) && v.ctx.p_spans.iter().next().is_none() {
        let coordinates: Vec<(u32, usize)> = moving.iter().filter_map(|&i| v.doc.ext[v.doc.solves[i].ext].form.integrated_coordinate().map(|q| (q, i))).collect();
        let speeds: Vec<(u32, u32, usize)> = coordinates.into_iter().map(|(q, i)| (v.doc.derivative(q, Var::T), q, i)).collect();
        let mut f = drive;
        loop {
            if let Some(r) = moving.iter().find_map(|&i| v.doc.ext[v.doc.solves[i].ext].form.integrated_on(f, span)) {
                return r.err().map(|why| (span, Evidence::NotCovered(why), false));
            }
            if let Some(&(_, q, i)) = speeds.iter().find(|s| s.0 == f)
                && let Some(r) = v.doc.ext[v.doc.solves[i].ext].form.integrated_on(q, span)
            {
                return r.err().map(|why| (span, Evidence::NotCovered(why), false));
            }
            match v.doc.g.nodes[f as usize] {
                Node::Tag(_, a) | Node::Real(a) | Node::Un(UnOp::Neg | UnOp::Abs | UnOp::Rad | UnOp::Deg | UnOp::Sin | UnOp::Cos, a) => f = a,
                _ => break,
            }
        }
    }
    let solved = v.doc.solves_read(&roots).into_iter().any(|i| v.doc.solves[i].on_t);
    if read.near_params && solved {
        return Some((span, Evidence::NotCovered("a mixed derivative needs the solve's path over a parameter neighbourhood as well as time".into()), false));
    }
    let scope = if solved {
        match scope_over(v, &roots, neighbourhood(span)) {
            Ok(scope) => Some(scope),
            Err(why) => return Some((span, Evidence::NotCovered(format!("the drive's rate cannot be bounded: {why}")), false)),
        }
    } else {
        None
    };
    let s = may_jump(span, stopped, |piece| {
        let s = neighbourhood(piece);
        let mut ctx = scope.as_ref().map_or_else(|| v.ctx.clone(), |(c, k)| c.with_param(*k, s));
        ctx.t = ink_core::eval::span_mid(s);
        ctx.t_span = Some(s);
        // Provider values/rates are enclosed on the model clock, not warped local time.
        ctx.p_spans = ink_core::eval::ParamSpans::new(ctx.p_spans.iter().map(|p| (p.k, p.span)));
        let unread = |tape: &Tape, below: bool, b: Space| {
            let c = ink_core::eval::eval_interval_scope(tape, &ctx, b, None);
            if below { c.lo > 0.0 } else { c.hi < 0.0 }
        };
        if sides.iter().any(|(tape, below, _)| unread(tape, *below, b)) {
            return true;
        }
        if !spatial {
            return check.bounded(ctx, b);
        }
        if check.bounded(ctx.clone(), b) {
            return true;
        }
        // Checked only where every side over space may read it. Past the deadline the
        // shaved box is only partially narrowed, so skip retrying the rate bound and let
        // `may_jump` return the pending interval.
        let within = sides.iter().try_fold(b, |w, (tape, below, axes)| shaved(w, *axes, stopped, |s| unread(tape, *below, s)));
        within.is_none_or(|w| !stopped() && check.bounded(ctx, w))
    })?;
    let why = match stopped() {
        true => format!("it reads the speed of a drive whose rate the time limit left unbounded for t in [{}, {}]. It may jump there, and a jump is unbounded speed", s.0, s.1),
        false => format!("it reads the speed of a drive whose rate has no bound for t in [{}, {}]. It may jump there, and a jump is unbounded speed", s.0, s.1),
    };
    Some((s, Evidence::NotCovered(why), true))
}

struct LocalDrive {
    tape: Tape,
    coords: Option<[Tape; 4]>,
    near_space: [bool; 3],
    near_params: Vec<usize>,
}

impl LocalDrive {
    fn new(doc: &crate::Doc, read: DriveRead) -> Self {
        Self {
            tape: Tape::new(&doc.g, read.field),
            coords: read.at.map(|at| at.map(|n| Tape::new(&doc.g, n))),
            near_space: read.near_space,
            near_params: if read.near_params { doc.params_read(&[read.field]) } else { Vec::new() },
        }
    }

    fn bounded(&self, mut ctx: Ctx, mut b: [interval::I; 3]) -> bool {
        if let Some(coords) = &self.coords {
            let p = coords.each_ref().map(|t| ink_core::eval::eval_interval_scope(t, &ctx, b, None));
            b = [p[0], p[1], p[2]];
            let t = neighbourhood((p[3].lo, p[3].hi));
            if !t.0.is_finite() || !t.1.is_finite() {
                return false;
            }
            ctx.t = ink_core::eval::span_mid(t);
            ctx.t_span = Some(t);
        }
        for (interval, near) in b.iter_mut().zip(self.near_space) {
            if near {
                *interval = interval::I::new(interval.lo.next_down(), interval.hi.next_up());
            }
        }
        for &k in &self.near_params {
            let point = ctx.params[k];
            let band = ctx.p_spans.get(k as u32).unwrap_or((point, point));
            ctx.p_spans = ctx.p_spans.with_band(k as u32, neighbourhood(band));
        }
        ink_kernel::motion::rate(&self.tape, &ctx, b, ctx.t_span.expect("time scope")).is_some()
    }
}

pub fn check_local_clock(doc: &crate::Doc, ctx: &Ctx, f: u32, span: (f64, f64)) -> Result<(), InkError> {
    for &read in doc.g.motion_reads(f) {
        if let MotionRead::Drive(read) = read {
            let inputs: Vec<_> = std::iter::once(read.field).chain(read.at.into_iter().flatten()).collect();
            if doc.solves_read(&inputs).iter().any(|&i| doc.solves[i].on_t) {
                return Err(InkError::msg("the load's speed reads a moving model parameter on its own clock; its rate is not bounded over both clocks"));
            }
            let drive = LocalDrive::new(doc, read);
            if let Some((a, b)) = may_jump(span, ink_kernel::stop::reached, |piece| {
                let s = neighbourhood(piece);
                let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..ctx.clone() };
                drive.bounded(ctx, [interval::I::point(0.0); 3])
            }) {
                let left = if ink_kernel::stop::reached() { ", the time limit left it unbounded there" } else { "" };
                return Err(InkError::msg(format!("the load reads a speed whose drive may jump on its own clock in [{a}, {b}]{left}")));
            }
        }
    }
    Ok(())
}

pub(super) fn own_field_moves(v: &ModelView, f: u32) -> bool {
    match v.doc.placement_of(f) {
        Some(p) => claims::reads_t(v, &[p.shape]),
        None => match v.doc.g.nodes[f as usize] {
            Node::Bin(BinOp::Min | BinOp::Max, a, b) => own_field_moves(v, a) || own_field_moves(v, b),
            Node::Tag(_, a) | Node::Un(UnOp::Neg, a) => own_field_moves(v, a),
            _ => claims::reads_t(v, &[f]),
        },
    }
}

#[cfg(test)]
mod shaved_tests {
    use super::*;
    use std::cell::Cell;

    /// `shaved` must not probe the user's `unread` once the deadline has already passed.
    /// Each entry- and exit-probe counts against the same budget as the bisection.
    #[test]
    fn deadline_at_entry_skips_every_probe() {
        let b = [interval::I::new(0.0, 10.0), interval::I::ENTIRE, interval::I::ENTIRE];
        let calls = Cell::new(0);
        let probe = |_: Space| {
            calls.set(calls.get() + 1);
            false
        };
        let got = shaved(b, [true, false, false], || true, probe);
        assert_eq!(got, Some(b), "entry past the deadline should keep the whole box");
        assert_eq!(calls.get(), 0, "no probe should run past the deadline, got {}", calls.get());
    }

    /// With no stop, a side reading only `x >= 10` shaves the low face to the float just
    /// below 10 and keeps the condition's zero within the kept interval.
    #[test]
    fn narrows_lower_face_of_a_half_plane() {
        let b = [interval::I::new(0.0, 20.0), interval::I::new(-1.0, 1.0), interval::I::new(-1.0, 1.0)];
        let unread = |s: Space| s[0].hi < 10.0;
        let got = shaved(b, [true, false, false], || false, unread).expect("still read somewhere");
        assert_eq!(got[0].lo, 10.0_f64.next_down());
        assert_eq!(got[0].hi, 20.0);
    }

    /// Past the deadline mid-bisection the current face is kept; no new probe runs.
    #[test]
    fn deadline_mid_bisection_keeps_the_face_it_is_on() {
        let b = [interval::I::new(0.0, 20.0), interval::I::new(-1.0, 1.0), interval::I::new(-1.0, 1.0)];
        let calls = Cell::new(0);
        let unread = |s: Space| {
            calls.set(calls.get() + 1);
            s[0].hi < 10.0
        };
        // Expire past the entry probe and the first face probe; the bisection sees the
        // stop and returns the box it is on before any further work.
        let stopped = || calls.get() >= 2;
        assert_eq!(shaved(b, [true, false, false], stopped, unread), Some(b));
        assert_eq!(calls.get(), 2);
    }
}
