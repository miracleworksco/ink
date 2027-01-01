//! Whether anything a claim reads may jump as t runs: a part in one place and then another is not a motion, and a claim
//! about each moment says nothing of the move between. Shown from the expressions, at every value of every setting at
//! once: what is not shown to be continuous leaves the claim open, so a clear is never one a jump was missed in.
//!
//! A setting (a ranged param, an allowance) stands at one value while t runs. It does not move, so a step from one of
//! its values to the next is no jump; a jump in t at any one of them is.
use super::*;
use ink_core::eval::{Inputs, eval_interval_rates_jump, unbroken_in_time};

mod direction;
mod taken;
use taken::taken;

/// The largest step in a number that is taken for none: what the rounding of a profile's constants leaves where its
/// pieces join, and what std lets a closed path miss by. Where a coordinate is read at under a thousandth
/// of its length, even a step that small can move a face. Those numbers are asked without slack (`taken`).
const ROUNDING: f64 = 1e-6;
/// What the last bits of a run round a loop leave.
const LAST_BITS: f64 = 1e-12;
/// How near each other two sides that join come, of their size: a loop of arcs and lines closes to about this.
const CLOSES: f64 = 1e-9;

/// What is found of one number, or of a joint's drive, over a span.
#[derive(Clone, Debug, PartialEq)]
enum Leap {
    /// Shown to jump in the piece of time: its value just before and just after.
    Shown(f64, f64, (f64, f64)),
    /// Not shown not to jump in the piece of time, and why.
    Open((f64, f64), String),
}

impl Leap {
    fn piece(&self) -> (f64, f64) {
        match self {
            Leap::Shown(_, _, s) | Leap::Open(s, _) => *s,
        }
    }
}

/// The first thing `roots` read that is not shown to be continuous over `span`, as the answer to a claim on them, and
/// where a failure of that claim is not taken as found: the piece a jump is shown in. (Where one is only not shown to be
/// none, a failure at a moment is one, as asking checks with `bounded_at`.)
///
/// What moves, moves by numbers that read t and no x, y or z (a joint's sine, an offset, a size, which of two shapes, a
/// level its field stands at): each is asked where the fields take it in (`taken`), whatever form wrote it. A number may
/// step where what is drawn from it does not: a belt's run less its whole pitches, a rope's arc written another way past
/// half a turn. So where one steps the shape itself is asked, just before and just after (`same_shape`), to `tol`, the
/// accuracy of the claim. `solid`: whether the claim is of where shapes are, not of what fields are. Each is worked out once
/// per span and scope.
pub(super) fn found(v: &mut ModelView, roots: &[u32], span: (f64, f64), tol: f64, solid: bool, stopped: impl Fn() -> bool + Copy) -> Option<(Check, Option<(f64, f64)>)> {
    if !(span.0 < span.1) || !claims::reads_t(v, roots) {
        return None;
    }
    // No coarser than parts are asked to be clear to: a sheet thinner than a claim's accuracy is inside anything by it.
    let tol = tol.min(crate::interfere::accuracy(v));
    // Asked over the span, whatever moment the view stands at.
    let at = (v.ctx.t, v.ctx.t_span);
    (v.ctx.t, v.ctx.t_span) = (span.0, Some(span));
    let key = leap_key(solid);
    let said = roots.iter().filter_map(|&r| v.per_body(key, r, &[], Some(tol), |v| of_shape(v, r, span, tol, solid, stopped)).as_ref().clone()).reduce(plainer);
    (v.ctx.t, v.ctx.t_span) = at;
    let (what, turn, leap) = said?;
    let (s, narrowed) = match &leap {
        Leap::Shown(_, _, s) => (*s, Some(*s)),
        Leap::Open(s, _) => (*s, None),
    };
    // The shortest decimal inside the piece the jump was found in.
    let m = ink_core::eval::span_mid(s);
    let (t, digits) = (0..=9).map(|k| ((m * 10f64.powi(k)).round() / 10f64.powi(k), k as usize)).find(|&(t, _)| s.0 <= t && t <= s.1).unwrap_or((m, 9));
    let nothing = "a part cannot be in one place and then another, and a claim at each moment says nothing of the move between";
    let why = match leap {
        Leap::Shown(from, to, _) => {
            let by = turn.map_or(String::new(), |turn| {
                let (unit, by) = if turn { ("degrees", turn_distance(from, to)) } else { ("mm", (to - from).abs()) };
                format!(" by {} {unit} at t = {t:.digits$} (from {} to {})", claims::sig(by), claims::sig(from), claims::sig(to))
            });
            let by = if turn.is_none() { format!(" at t = {t:.digits$}") } else { by };
            format!("{what} jumps{by}: {nothing}. Write the move as a ramp, or ask each side of it (--t-span)")
        }
        Leap::Open(_, why) => format!(
            "{what} is not shown not to jump between t = {} and {}: {why}. {}{}. Write the move as a ramp, or ask a span that leaves the switch out (--t-span)",
            claims::sig(s.0),
            claims::sig(s.1),
            nothing[..1].to_uppercase(),
            &nothing[1..]
        ),
    };
    let mut c = checked(Status::Unknown, Evidence::NotCovered(why));
    if let Some(claim_span) = v.motion {
        let m = Motion { undecided: vec![s], t: Some(m), ..Motion::none(ink_kernel::ranged::Status::Unknown, claim_span) };
        c.motion = Some(Stepped { ranged: true, ..Stepped::of(m, true, None) });
    }
    Some((c, narrowed))
}

fn leap_key(solid: bool) -> &'static str {
    if solid { "shape leap" } else { "field leap" }
}

/// What is told of a leap: what jumps, whether that is a joint's turn or its slide, and the leap.
type Said = (String, Option<bool>, Leap);

/// The one to tell: a jump shown before one only not ruled out.
fn plainer(a: Said, b: Said) -> Said {
    if matches!(b.2, Leap::Shown(..)) && !matches!(a.2, Leap::Shown(..)) { b } else { a }
}

/// The most switches a shape is followed through, and at how many of them it is asked whole whether it is the same
/// before and after: at most none of the numbers it is drawn from is moved.
const STEPS_ASKED: usize = 256;
const SHAPES_ASKED: usize = 16;

/// What `root` is of placed parts together, or less a zone, however they are nested: each part, and each zone or shape beside
/// them. `root` alone where it holds none placed: what one body is made of may hand over from one piece to the next, as a
/// belt does its teeth, and is asked whole.
fn parts_of(v: &ModelView, root: u32) -> Vec<u32> {
    let doc = &v.doc;
    if !matches!(doc.g.nodes[root as usize], Node::Bin(BinOp::Min | BinOp::Max, ..)) || doc.placement_of(root).is_some() {
        return vec![root];
    }
    let mut placed: std::collections::HashSet<u32> = doc.placements().into_iter().map(|(n, _)| n).collect();
    let own = placed.clone();
    let both = |n: u32| match doc.g.nodes[n as usize] {
        Node::Bin(BinOp::Min | BinOp::Max, a, b) if !own.contains(&n) && doc.g.depends_on_spatial(a) && doc.g.depends_on_spatial(b) => Some([a, b]),
        _ => None,
    };
    let (mut nested, mut todo) = (std::collections::BTreeSet::new(), vec![root]);
    while let Some(n) = todo.pop() {
        if nested.insert(n) {
            todo.extend(both(n).into_iter().flatten());
        }
    }
    // (A node stands after what it is made of.)
    for &n in &nested {
        if both(n).is_some_and(|ab| ab.iter().any(|x| placed.contains(x))) {
            placed.insert(n);
        }
    }
    let (mut parts, mut seen, mut todo) = (Vec::new(), std::collections::HashSet::new(), vec![root]);
    while let Some(n) = todo.pop() {
        if !seen.insert(n) {
            continue;
        }
        match both(n).filter(|_| placed.contains(&n)) {
            Some([a, b]) => todo.extend([b, a]),
            None => parts.push(n),
        }
    }
    parts
}

/// Whether the shape `root` may jump over `span`: `found`, of one.
fn of_shape(v: &mut ModelView, root: u32, span: (f64, f64), tol: f64, solid: bool, stopped: impl Fn() -> bool + Copy) -> Option<Said> {
    let key = leap_key(solid);
    // Parts together, or less a zone, jump only where one of them does.
    let parts = parts_of(v, root);
    if parts != [root] {
        return parts.into_iter().filter_map(|n| v.per_body(key, n, &[], Some(tol), |v| of_shape(v, n, span, tol, solid, stopped)).as_ref().clone()).reduce(plainer);
    }
    // A body and where it is put, each on its own: every copy of the body is asked with it.
    // (A shape is written before it is placed: one that is not is this same part, turned back.)
    if let Some(p) = v.doc.placement_of(root).filter(|p| p.shape < root && !p.at.entries().iter().any(|&n| v.doc.g.depends_on_spatial(n))) {
        let body = v.per_body(key, p.shape, &[], Some(tol), |v| of_shape(v, p.shape, span, tol, solid, stopped)).as_ref().clone();
        let entries = p.at.entries();
        let read: Vec<u32> = entries.into_iter().filter(|&n| claims::reads_t(v, &[n])).collect();
        if !read.is_empty() && !stopped() && direction::continuous(&v.doc.g, &entries, span, stopped) {
            return body;
        }
        let put = |v: &mut ModelView, way: &mut [(u32, u32)]| {
            let held = entries.map(|n| held_as(v, n, way));
            v.doc.warped(p.shape, &Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| held[3 * i + j])), t: std::array::from_fn(|i| held[9 + i]) })
        };
        // What no entry's step of this much moves any point of the body by more than `tol`.
        let slack = |v: &mut ModelView| {
            let far = v.bounds(p.shape).map(|b| b.0.iter().chain(&b.1).fold(1.0f64, |far, x| far.max(x.abs())));
            far.map_or(ROUNDING, |far| (tol / (8.0 * far)).max(ROUNDING))
        };
        let placed = of_numbers(v, read, &Drawn { switched: &entries, held: &put, tol, slack: &slack }, span, stopped);
        return body.into_iter().chain(placed).reduce(plainer);
    }
    let bands = claims::banded_reads(v, &[root]);
    let over = if bands.iter().all(|b| b.1.is_finite()) { claims::over_band(v, &bands) } else { v.ctx.clone() };
    let taken = taken(v, root, &over, solid);
    if let Some(why) = taken.why {
        return Some((READ.into(), None, Leap::Open(span, why)));
    }
    for n in taken.levels {
        if let Some(l) = v.per_body("leaps", n, &[], None, |v| leaps(v, &[n], n, span, ROUNDING, stopped)).first() {
            return Some((READ.into(), None, Leap::Open(l.piece(), "all of it, or a part, comes, goes or changes there at once".into())));
        }
    }
    for n in taken.fine {
        if let Some(l) = v.per_body("fine leaps", n, &[], None, |v| leaps(v, &[n], n, span, 0.0, stopped)).first() {
            return Some((READ.into(), None, l.clone()));
        }
    }
    for (shape, numbers) in taken.readings {
        // A section can be unbounded along the path. Compare it where the body can be, over the whole span.
        let held = |v: &mut ModelView, way: &mut [(u32, u32)]| {
            let f = held_as(v, shape, way);
            if bands.iter().any(|b| !b.1.is_finite()) {
                return f;
            }
            let r = if bands.is_empty() { v.reach(root) } else { v.doc.reach(root, &over) };
            if r.whole && !r.stopped { v.doc.clip(f, r.lo, r.hi) } else { f }
        };
        let drawn = Drawn { switched: &[shape], held: &held, tol, slack: &|_| ROUNDING };
        if let Some(said) = of_numbers(v, numbers, &drawn, span, stopped) {
            return Some(said);
        }
    }
    of_numbers(v, taken.numbers, &Drawn { switched: &[root], held: &|v, way| held_as(v, root, way), tol, slack: &|_| ROUNDING }, span, stopped)
}

/// What jumps, where no joint does.
const READ: &str = "a placement, a size or a shape it reads";

/// What is drawn from some numbers.
struct Drawn<'a> {
    /// The nodes all the switches of those numbers are under.
    switched: &'a [u32],
    /// It with its switches held as said.
    held: &'a dyn Fn(&mut ModelView, &mut [(u32, u32)]) -> u32,
    /// How near it is to be the same either side of a switch, and how much each number may step for it to be so (asked
    /// only where one steps: a body's bounds may take long).
    tol: f64,
    slack: &'a dyn Fn(&mut ModelView) -> f64,
}

/// Whether what is `drawn` from the numbers `read` may jump.
fn of_numbers(v: &mut ModelView, read: Vec<u32>, drawn: &Drawn, span: (f64, f64), stopped: impl Fn() -> bool + Copy) -> Option<Said> {
    let mut left: Vec<(u32, Vec<Leap>)> = Vec::new();
    for n in read {
        if v.per_body("goes round", n, &[], None, |v| goes_round(v, n, span, stopped)).as_ref() == &true {
            continue;
        }
        let ask = |v: &mut ModelView, n: u32| v.per_body("leaps", n, &[], None, |v| leaps(v, &[n], n, span, ROUNDING, stopped));
        let leaps = ask(v, n);
        if !leaps.is_empty() && less_whole_steps(v, drawn.switched, n).is_none_or(|n| !ask(v, n).is_empty()) {
            left.push((n, leaps.as_ref().clone()));
        }
    }
    let first = |l: &[Leap]| l.iter().find(|l| matches!(l, Leap::Shown(..))).or(l.first()).cloned();
    let (n, leap) =
        left.iter().map(|(n, l)| (*n, first(l).expect("a leap"))).reduce(|a, b| if matches!(b.1, Leap::Shown(..)) && !matches!(a.1, Leap::Shown(..)) { b } else { a })?;
    let named = joint(v, n, span, stopped);
    if let Some((name, turn, leap @ Leap::Shown(..))) = named {
        return Some((format!("joint '{name}'"), Some(turn), leap));
    }
    let mut pieces: Vec<(f64, f64)> = left.iter().flat_map(|l| &l.1).map(|l| l.piece()).collect();
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pieces.dedup();
    let nodes: Vec<u32> = left.iter().map(|l| l.0).collect();
    let mut shapes = SHAPES_ASKED;
    if pieces.len() <= STEPS_ASKED && pieces.iter().all(|&s| !stopped() && same_shape(v, drawn, &nodes, s, &mut shapes)) {
        return None;
    }
    Some(match named {
        Some((name, turn, leap)) => (format!("joint '{name}'"), Some(turn), leap),
        None => (READ.into(), None, leap),
    })
}

/// Whether `n` is shown to go on because it goes round: what moves in it is read only less its whole turns, `w - L floor(w / L)`,
/// as the way round a closed belt or chain is. Then it is one function of `w`, the same a turn on. Where that goes on over one
/// turn, and `w` over the span, so does `n`, however many turns it makes. (Asked over the span itself, each passing of the
/// place a turn starts at would be told apart from a jump on its own, at a moment known only as well as `w` is bounded.)
fn goes_round(v: &mut ModelView, n: u32, span: (f64, f64), stopped: impl Fn() -> bool + Copy) -> bool {
    let Some((ways, w, turn)) = turns(v, n) else { return false };
    if !leaps(v, &[w], w, span, LAST_BITS, stopped).is_empty() {
        return false;
    }
    let g = &mut v.doc.g;
    let (t, l) = (g.var(Var::T), g.constant(turn));
    let mut by = std::collections::HashMap::new();
    for (way, off) in ways {
        let off = g.constant(off);
        let on = g.add(t, off);
        let turns = g.bin(BinOp::Div, on, l);
        let whole = g.un(UnOp::Floor, turns);
        let whole = g.mul(l, whole);
        by.insert(way, g.sub(on, whole));
    }
    let once = v.doc.g.replace(n, &by);
    // From no place one is likely to start or end at, so that each is passed inside it, and a hair over a turn: the last bits
    // of its two ends leave no moment out.
    let over = (0.381_966 * turn, 1.381_967 * turn);
    let at = (v.ctx.t, v.ctx.t_span);
    (v.ctx.t, v.ctx.t_span) = (over.0, Some(over));
    let left = leaps(v, &[once], once, over, ROUNDING, stopped);
    // (A number is asked as one, never as a shape: none is asked whole.)
    let one = Drawn { switched: &[once], held: &|v, way| held_as(v, once, way), tol: ROUNDING, slack: &|_| ROUNDING };
    let goes = left.len() <= STEPS_ASKED && left.iter().all(|l| !stopped() && same_shape(v, &one, &[once], l.piece(), &mut 0));
    (v.ctx.t, v.ctx.t_span) = at;
    goes
}

/// What moves in `n`, where that is read only as `w + c` less its whole turns, of one `w` and one length: each such reading
/// and its `c`, then `w` and the length. None where anything else in it moves.
fn turns(v: &ModelView, n: u32) -> Option<(Vec<(u32, f64)>, u32, f64)> {
    let follow = followed(v);
    let g = &v.doc.g;
    // (A turn written as a product, `5 * (60 * floor)`, is the same to its last bits.)
    let alike = |a: f64, b: f64| (a - b).abs() <= 4.0 * f64::EPSILON * b;
    let of = |u: u32| {
        let Node::Bin(BinOp::Sub, w, mut k) = g.nodes[u as usize] else { return None };
        let mut by = 1.0;
        let q = loop {
            match g.nodes[k as usize] {
                Node::Un(UnOp::Floor, q) => break q,
                Node::Bin(BinOp::Mul, a, b) => {
                    let (c, rest) = if let Some(c) = g.as_const(a) { (c, b) } else { (g.as_const(b)?, a) };
                    (by, k) = (by * c, rest);
                }
                _ => return None,
            }
        };
        let Node::Bin(BinOp::Div, a, turn) = g.nodes[q as usize] else { return None };
        let turn = g.as_const(turn).filter(|l| l.is_finite() && *l > 0.0)?;
        (a == w && alike(by, turn)).then_some((w, turn))
    };
    // What moves in it, each after what it is made of; and which of it reads something less its whole turns.
    let mut moves = std::collections::BTreeSet::new();
    let mut reads = g.reachable(&[n]);
    reads.sort_unstable();
    for n in reads {
        let (args, count) = g.nodes[n as usize].children();
        let follows = matches!(g.nodes[n as usize], Node::Var(Var::Param(k)) if follow.contains(&k));
        if follows || g.depends_on_t(n) || args[..count].iter().any(|a| moves.contains(a)) {
            moves.insert(n);
        }
    }
    let mut round = std::collections::HashSet::new();
    for &n in &moves {
        let (args, count) = g.nodes[n as usize].children();
        if of(n).is_some() || args[..count].iter().any(|a| round.contains(a)) {
            round.insert(n);
        }
    }
    // (`x + c` is `x`, and `c` on.)
    let on = |mut w: u32| {
        let mut off = 0.0;
        loop {
            (off, w) = match g.nodes[w as usize] {
                Node::Bin(BinOp::Add, a, b) if let Some(c) = g.as_const(b) => (off + c, a),
                Node::Bin(BinOp::Add, a, b) if let Some(c) = g.as_const(a) => (off + c, b),
                Node::Bin(BinOp::Sub, a, b) if let Some(c) = g.as_const(b) => (off - c, a),
                _ => return (w, off),
            }
        }
    };
    let (mut ways, mut first, mut seen, mut todo) = (Vec::new(), None, std::collections::HashSet::new(), vec![n]);
    while let Some(n) = todo.pop() {
        if !moves.contains(&n) || !seen.insert(n) {
            continue;
        }
        // (One round a way that itself goes round is within a turn of that.)
        if let Some((w, l)) = of(n).filter(|(w, _)| !round.contains(w)) {
            let (base, off) = on(w);
            if *first.get_or_insert((base, l)) != (base, l) {
                return None;
            }
            ways.push((n, off));
            continue;
        }
        let (args, count) = g.nodes[n as usize].children();
        if count == 0 || matches!(g.nodes[n as usize], Node::CornerReach(..)) {
            return None;
        }
        todo.extend(&args[..count]);
    }
    let (w, turn) = first?;
    Some((ways, w, turn))
}

/// `n` without the whole steps it takes and `whole` is the same shape a step on from (`same_a_step_on`), if there are any.
fn less_whole_steps(v: &mut ModelView, whole: &[u32], n: u32) -> Option<u32> {
    let g = &v.doc.g;
    let steps = g.reachable(&[n]).into_iter().filter(|&k| matches!(g.nodes[k as usize], Node::Un(UnOp::Floor, a) if g.depends_on_t(a)));
    let steps: Vec<u32> = steps.filter(|&k| whole.iter().all(|&w| g.same_a_step_on(w, k))).collect();
    if steps.is_empty() {
        return None;
    }
    let zero = v.doc.g.constant(0.0);
    Some(v.doc.g.replace(n, &steps.into_iter().map(|k| (k, zero)).collect()))
}

/// How near its switch, of the span, a number is asked on its own either side.
const AT_A_SWITCH: f64 = 1e-13;

/// Whether what is `drawn` stays as it is wherever its `nodes` switch in the piece of time `s`: between two switches each
/// is continuous, and at each, it is the same just before and just after, and either way it may stand between.
/// `shapes`: how many more may be asked whole.
fn same_shape(v: &mut ModelView, drawn: &Drawn, nodes: &[u32], s: (f64, f64), shapes: &mut usize) -> bool {
    let all = [drawn.switched, nodes].concat();
    let read = v.doc.params_read(&all);
    let follows = followed(v).iter().any(|&k| read.contains(&(k as usize)));
    if follows || !claims::banded_reads(v, nodes).is_empty() || v.doc.params_read(nodes).iter().any(|&k| v.ctx.p_spans.get(k as u32).is_some()) {
        return false;
    }
    let g = &v.doc.g;
    let on = switches(g, &all, |c| g.depends_on_t(c) && !g.depends_on_spatial(c));
    let base = v.ctx.clone();
    let over = |s: (f64, f64)| Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..base.clone() };
    let origin = [interval::I::point(0.0); 3];
    let continuous = |v: &mut ModelView, nodes: &[u32], s: (f64, f64)| nodes.iter().all(|&n| Numbers::of(v, &[n], n, Vec::new(), ROUNDING).continuous(v, &over(s), true));
    let stand = |v: &ModelView, t: f64| -> Vec<f64> {
        let at = Ctx { t, t_span: None, ..base.clone() };
        on.iter()
            .map(|(n, c)| {
                let c = ink_core::eval::eval_point(c, &at, [0.0; 3]);
                if matches!(v.doc.g.nodes[*n as usize], Node::Select(..)) { f64::from(u8::from(c < 0.0)) } else { c.floor() }
            })
            .collect()
    };
    let opts = ClaimOptions { accuracy: Some(drawn.tol), ..Default::default() };
    let same = |v: &mut ModelView, a: u32, b: u32, t: f64| {
        a == b
            || v.at_point(Ctx { t, t_span: None, ..base.clone() }, |v| {
                v.motion = None;
                [(a, b), (b, a)].into_iter().all(|(a, b)| claims::check(v, Claim::Subset(a, b), None, opts).is_ok_and(|c| c.status == Status::Holds))
            })
    };
    let mut rest = s;
    for _ in 0..STATES_HELD {
        if continuous(v, nodes, rest) {
            return true;
        }
        let before = stand(v, rest.0);
        if before == stand(v, rest.1) {
            return false;
        }
        let (mut lo, mut hi) = rest;
        loop {
            let m = ink_core::eval::span_mid((lo, hi));
            if !(lo < m && m < hi) {
                break;
            }
            if stand(v, m) == before { lo = m } else { hi = m }
        }
        let w = AT_A_SWITCH * (hi.abs() + (s.1 - s.0));
        let about = ((lo - w).max(rest.0), (hi + w).min(rest.1));
        if rest.0 < about.0 && !continuous(v, nodes, (rest.0, about.0)) {
            return false;
        }
        let ctx = over(about);
        let bound = |tape: &Tape| ink_core::eval::eval_interval_scope(tape, &ctx, origin, None);
        let Some(mut ways) = together(v, &on, &bound).filter(|w| (2..=8).contains(&w.len())) else { return false };
        // Each number about the switch, its bound over every way: where none is moved, nor is what is drawn.
        let mut bounds: Vec<Option<interval::I>> = vec![None; nodes.len()];
        let mut still = true;
        for way in &mut ways {
            let nodes: Vec<u32> = nodes.iter().map(|&n| held_as(v, n, way)).collect();
            if !continuous(v, &nodes, about) {
                return false;
            }
            for (&n, b) in nodes.iter().zip(&mut bounds) {
                let x = bound(&Tape::new(&v.doc.g, n));
                still &= x.hi - x.lo <= ROUNDING;
                *b = Some(b.map_or(x, |b| interval::hull(b, x)));
            }
        }
        let most = bounds.iter().flatten().fold(0.0f64, |most, b| most.max(b.hi - b.lo));
        if !(most <= ROUNDING || most <= (drawn.slack)(v)) {
            if *shapes == 0 {
                return false;
            }
            *shapes -= 1;
            // However it goes from one way to another there, and back: each is asked against the first, at one moment,
            // so none may move while it does (`still`).
            let held: Vec<u32> = ways.iter_mut().map(|way| (drawn.held)(v, way)).collect();
            if !still || !held[1..].iter().all(|&b| same(v, held[0], b, lo)) {
                return false;
            }
        }
        if about.1 >= rest.1 {
            return true;
        }
        rest = (about.1, rest.1);
    }
    false
}

/// The joint whose drive makes the number `n` jump, and what its drive does, in its own unit.
fn joint(v: &mut ModelView, n: u32, span: (f64, f64), stopped: impl Fn() -> bool + Copy) -> Option<(String, bool, Leap)> {
    let read = v.doc.g.reachable(&[n]);
    let mut joints: Vec<(String, bool, u32)> = Vec::new();
    for a in &v.doc.assemblies {
        for i in &a.instances {
            let Some(j) = &i.joint else { continue };
            if read.binary_search(&j.drive).is_ok() && !joints.iter().any(|d| d.1 == j.turn && d.2 == j.drive) {
                joints.push((format!("{}/{}", a.name, i.name), j.turn, j.drive));
            }
        }
    }
    joints.into_iter().find_map(|(name, turn, drive)| {
        let key = if turn { "turn leap" } else { "slide leap" };
        let found = v.per_body(key, drive, &[], None, |v| of_drive(v, drive, turn, span, stopped));
        found.as_ref().clone().map(|l| (name, turn, l))
    })
}

/// The first jump shown in a joint's drive, or the first piece it is not shown to have none in.
fn of_drive(v: &mut ModelView, drive: u32, turn: bool, span: (f64, f64), stopped: impl Fn() -> bool) -> Option<Leap> {
    // A turn is where its sine and cosine are: a whole turn at once moves neither.
    let numbers = if turn { crate::turn_sin_cos(&mut v.doc.g, drive).to_vec() } else { vec![drive] };
    let found = leaps(v, &numbers, drive, span, ROUNDING, stopped);
    let open = found.iter().map(Leap::piece).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    found.iter().find(|l| matches!(l, Leap::Shown(..))).cloned().or_else(|| match found.into_iter().next()? {
        Leap::Open(_, why) => Some(Leap::Open(open?, why)),
        shown => Some(shown),
    })
}

/// The params a solve sets that follow t: a simulated coordinate. (An estimate's only marks that its condition holds.)
fn followed(v: &ModelView) -> Vec<u32> {
    v.doc.solves.iter().filter(|s| s.on_t && crate::estimate::Estimate::of(&v.doc.ext[s.ext]).is_none()).flat_map(|s| s.owns.iter().map(|&k| k as u32)).collect()
}

/// Whether `n` is made only of operations that never jump, whatever finite numbers they are given.
fn smooth(v: &ModelView, n: u32, follow: &[u32]) -> bool {
    let g = &v.doc.g;
    let moving = |n: u32| g.depends_on_t(n) || !follow.is_empty() && g.depends_on(n, |x| matches!(x, Var::Param(k) if follow.contains(&k)));
    g.reachable(&[n]).into_iter().filter(|&n| moving(n)).all(|n| match g.nodes[n as usize] {
        Node::Var(_) | Node::Tag(..) | Node::Real(_) => true,
        Node::Un(op, _) => !matches!(op, UnOp::Floor | UnOp::Tan | UnOp::Ln | UnOp::Exp),
        Node::Bin(BinOp::Div, _, b) => !moving(b) && g.as_const(b).is_none_or(|b| b != 0.0),
        Node::Bin(op, ..) => !matches!(op, BinOp::Atan2 | BinOp::Pow),
        Node::Select(c, ..) => !moving(c),
        _ => false,
    })
}

/// The most pieces of time and settings a number is tried over.
const PIECES: usize = 1 << 13;
/// How many more are tried for a jump that can be shown, once one is left open among settings.
const PIECES_AFTER: usize = 64;
/// The finest a setting is cut: this many halvings of its range.
const SETTING_CUTS: u32 = 6;

/// The most states a number's switches may take together in a piece of time for the search to hold each.
const STATES_HELD: usize = 64;

/// A piece of time, and one of each setting ranged, each with how often it was halved.
type Piece = ((f64, f64), u32, Vec<((f64, f64), u32)>);

/// Where `numbers` are shown to jump in `span`, or not shown not to, at any value of the settings they read: none where
/// all of them are continuous over all of it. Halved in time and in each setting while that is not shown, to
/// `MAX_STEPS` pieces of the span; what `shown` does in a piece that small is then told (`across`). A search that
/// stops before the end leaves the rest open.
fn leaps(v: &mut ModelView, numbers: &[u32], shown: u32, span: (f64, f64), step: f64, stopped: impl Fn() -> bool) -> Vec<Leap> {
    let follow = followed(v);
    // (A simulated coordinate is bounded by its solve, and has no bound here to show it finite.)
    if !follow.is_empty() && numbers.iter().all(|&n| smooth(v, n, &follow)) {
        return Vec::new();
    }
    let open = |why: String| vec![Leap::Open(span, why)];
    let read = v.doc.params_read(numbers);
    let moves: Vec<u32> = follow.into_iter().filter(|&k| read.contains(&(k as usize))).collect();
    if moves.len() >= ink_core::eval::MAX_INPUTS {
        return open("it reads more simulated coordinates than are followed at once".into());
    }
    let bands = claims::banded_reads(v, numbers);
    let scope = match moves.is_empty() {
        true if bands.iter().all(|b| b.1.is_finite()) => claims::over_band(v, &bands),
        true => return open("a tolerance it reads has no bound".into()),
        false => match scope_over(v, numbers, span) {
            Ok((ctx, _)) => ctx,
            Err(why) => return open(why),
        },
    };
    // Each setting on its own over all of its range: what one is worked out from another says of both only bounds them closer.
    let base = Ctx { p_spans: ink_core::eval::ParamSpans::new(scope.p_spans.iter().map(|p| (p.k, p.span))), ..scope };
    let settings: Vec<(u32, (f64, f64))> =
        base.p_spans.iter().filter(|p| p.span.0 < p.span.1 && read.contains(&(p.k as usize)) && !moves.contains(&p.k)).map(|p| (p.k, p.span)).collect();
    let whole = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..base.clone() };
    if moves.iter().any(|&k| base.p_spans.get(k).is_none()) {
        return open("it reads a simulated coordinate with no bound over the motion".into());
    }
    let asked = Numbers::of(v, numbers, shown, moves, step);
    // Most go on by their operations alone.
    if asked.continuous(v, &whole, false) {
        return Vec::new();
    }
    let asked = asked.joined(v, &whole);
    let mut found = asked.search(v, &base, &settings, span, &stopped);
    if !found.is_empty() && !settings.is_empty() && !found.iter().any(|l| matches!(l, Leap::Shown(..))) {
        // One left open among all their values may be plain to show at one: at the middle of each range, or an end.
        let reads: [fn((f64, f64)) -> f64; 3] = [ink_core::eval::span_mid, |s| s.0, |s| s.1];
        found.extend(reads.into_iter().find_map(|read| {
            let at = settings.iter().fold(base.clone(), |c, &(k, s)| c.with_param(k, (read(s), read(s))));
            asked.search(v, &at, &[], span, &stopped).into_iter().find(|l| matches!(l, Leap::Shown(..)))
        }));
    }
    found
}

const JOINED: &str = "joined";

/// Numbers asked together whether they jump, and the one a jump is told by.
struct Numbers<'a> {
    nodes: &'a [u32],
    tapes: Vec<Tape>,
    shown: u32,
    switches: Vec<(u32, Tape)>,
    /// The switches of all of them on settings alone, and on t.
    chosen: Vec<(u32, Tape)>,
    flipped: Vec<(u32, Tape)>,
    /// The tag of a condition its select's sides are shown to join at.
    joined: Option<u32>,
    /// The largest step taken for none.
    step: f64,
    /// What moves: t, and the params that follow it.
    inputs: Inputs,
}

impl<'a> Numbers<'a> {
    fn of(v: &ModelView, nodes: &'a [u32], shown: u32, moves: Vec<u32>, step: f64) -> Numbers<'a> {
        let g = &v.doc.g;
        let on_t = |n: u32| g.depends_on_t(n) || g.depends_on(n, |x| matches!(x, Var::Param(k) if moves.contains(&k)));
        Numbers {
            nodes,
            tapes: nodes.iter().map(|&n| Tape::new(g, n)).collect(),
            shown,
            switches: switches(g, &[shown], on_t),
            chosen: switches(g, nodes, |n| !on_t(n)),
            flipped: switches(g, nodes, on_t),
            joined: None,
            step,
            inputs: Inputs { t: true, params: moves },
        }
    }

    /// With each select shown to join marked so (`JOINED`): its two sides the same wherever its condition is 0, at every
    /// value `ctx` ranges. Written of one thing, `(select (- s k) f g)`, that is f and g at s = k, whatever s is: a
    /// profile that starts at a moment a setting sets joins where one that starts at a number does.
    fn joined(mut self, v: &mut ModelView, ctx: &Ctx) -> Self {
        let mut map = std::collections::HashMap::new();
        for (sw, _) in &self.flipped {
            let Node::Select(on, x, y) = v.doc.g.nodes[*sw as usize] else { continue };
            let mut same = vec![(on, v.doc.g.constant(0.0))];
            match v.doc.g.nodes[on as usize] {
                Node::Bin(BinOp::Sub, a, b) => same.extend([(a, b), (b, a)]),
                Node::Un(UnOp::Neg, a) => same.push((a, same[0].1)),
                _ => {}
            }
            let joins = same.into_iter().any(|(a, b)| {
                if v.doc.g.as_const(a).is_some() {
                    return false;
                }
                let map = std::collections::HashMap::from([(a, b)]);
                let (x, y) = (v.doc.g.replace(x, &map), v.doc.g.replace(y, &map));
                let gap = v.doc.g.sub(y, x);
                // Of their own size: what reads them may scale them up.
                let [gap, x, y] = [gap, x, y].map(|n| interval::mag(ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), ctx, [interval::I::point(0.0); 3], None)));
                gap == 0.0 || self.step > 0.0 && gap.is_finite() && gap <= CLOSES * x.max(y)
            });
            let [on2, x, y] = [on, x, y].map(|n| v.doc.g.replace(n, &map));
            let on2 = if joins { v.doc.g.tag(JOINED, on2) } else { on2 };
            let to = v.doc.g.select(on2, x, y);
            map.insert(*sw, to);
        }
        self.tapes = self
            .nodes
            .iter()
            .map(|&n| {
                let n = v.doc.g.replace(n, &map);
                Tape::new(&v.doc.g, n)
            })
            .collect();
        self.joined = v.doc.g.tag_id(JOINED);
        self
    }

    /// Whether all are continuous over `ctx.t_span` at every value `ctx` ranges. `held`: each switch held in turn too.
    fn continuous(&self, v: &mut ModelView, ctx: &Ctx, held: bool) -> bool {
        let shown = |tape: &Tape| {
            unbroken_in_time(tape, ctx, &self.inputs.params, self.joined) || {
                let (_, rates, jump) = eval_interval_rates_jump(tape, ctx, [interval::I::point(0.0); 3], &self.inputs);
                jump <= self.step && rates.iter().all(|r| r.is_finite())
            }
        };
        self.nodes
            .iter()
            .zip(&self.tapes)
            .all(|(&n, tape)| shown(tape) || held && self.by_sides(v, n, ctx).is_some_and(|sides| sides.iter().all(|&n| shown(&Tape::new(&v.doc.g, n)))))
    }

    /// `n` in each state the switches on settings may stand in, which none leaves as t runs. In each, where all that may
    /// flip flips on one condition, as one choice between its two sides: two selects that part and one that takes as
    /// much back are no jump together. None where nothing may flip, or in more ways than are followed.
    fn by_sides(&self, v: &mut ModelView, n: u32, ctx: &Ctx) -> Option<Vec<u32>> {
        let at = [interval::I::point(0.0); 3];
        let over = |tape: &Tape| ink_core::eval::eval_interval_scope(tape, ctx, at, None);
        let chosen = together(v, &self.chosen, &over)?;
        let one = match &mut together(v, &self.flipped, &over)?[..] {
            [below, above] => {
                // What they part on first, before what that switches in turn.
                let (sw, above_it) = below.iter().filter_map(|b| above.iter().find(|a| a.0 == b.0 && a.1 != b.1).copied()).min()?;
                let on = match v.doc.g.nodes[sw as usize] {
                    Node::Select(c, ..) => c,
                    Node::Un(UnOp::Floor, u) => v.doc.g.sub(u, above_it),
                    _ => return None,
                };
                let (x, y) = (held_as(v, n, below), held_as(v, n, above));
                Some(v.doc.g.select(on, x, y))
            }
            _ => None,
        };
        if one.is_none() && chosen.len() < 2 {
            return None;
        }
        let n = one.unwrap_or(n);
        Some(chosen.into_iter().map(|mut states| held_as(v, n, &mut states)).collect())
    }

    /// `leaps` over `settings`, each ranged; `base` holds what else they read.
    fn search(&self, v: &mut ModelView, base: &Ctx, settings: &[(u32, (f64, f64))], span: (f64, f64), stopped: impl Fn() -> bool) -> Vec<Leap> {
        let cuts = MAX_STEPS.ilog2();
        let mut todo: Vec<Piece> = vec![(span, 0, settings.iter().map(|s| (s.1, 0)).collect())];
        let (mut held, mut left, mut found) = (Standing::default(), PIECES, Vec::new());
        while let Some((s, cut, set)) = todo.pop() {
            if stopped() {
                // The pieces still to try lie from this one's start to the span's end, and with settings anywhere.
                let from = if settings.is_empty() { s.0 } else { span.0 };
                found.push(Leap::Open((from, span.1), "the search for where it switches reached its deadline there".into()));
                return found;
            }
            if left == 0 {
                let why = match found.first() {
                    Some(Leap::Open(_, why)) => why.clone(),
                    _ => "it switches at more moments, over the values its settings take, than the search follows".into(),
                };
                return vec![Leap::Open(span, why)];
            }
            left -= 1;
            let ctx = settings.iter().zip(&set).fold(base.clone(), |c, (&(k, _), &(piece, _))| c.with_param(k, piece));
            let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..ctx };
            let asked_whole = set.iter().all(|s| s.1 == 0) && (cut == 0 || cut == cuts / 2);
            if self.continuous(v, &ctx, asked_whole) {
                continue;
            }
            // Time first: most switches are at one moment, whatever the settings.
            let halve = |s: (f64, f64)| Some(ink_core::eval::span_mid(s)).filter(|&m| s.0 < m && m < s.1);
            let setting = (0..set.len()).filter(|&i| set[i].1 < SETTING_CUTS && halve(set[i].0).is_some()).min_by_key(|&i| set[i].1);
            let time = (cut < cuts).then(|| halve(s)).flatten();
            if let Some(m) = time.filter(|_| cut < cuts / 2 || setting.is_none_or(|i| cut - cuts / 2 <= set[i].1)) {
                todo.extend([((m, s.1), cut + 1, set.clone()), ((s.0, m), cut + 1, set)]);
                continue;
            }
            if let Some(i) = setting {
                let ((lo, hi), n) = set[i];
                let m = ink_core::eval::span_mid((lo, hi));
                for half in [(m, hi), (lo, m)] {
                    let mut set = set.clone();
                    set[i] = (half, n + 1);
                    todo.push((s, cut, set));
                }
                continue;
            }
            // Asked last, of the pieces with a switch in them: it is another expression for each side it flips to.
            if self.continuous(v, &ctx, true) {
                continue;
            }
            found.push(if self.inputs.params.is_empty() {
                // One value of each setting, inside its piece: a jump at it is one.
                let point = settings.iter().zip(&set).fold(base.clone(), |c, (&(k, _), &(piece, _))| {
                    let m = ink_core::eval::span_mid(piece);
                    c.with_param(k, (m, m))
                });
                let ctx = std::mem::replace(&mut v.ctx, point);
                let leap = across(v, self.shown, &self.switches, s, &mut held);
                v.ctx = ctx;
                leap
            } else {
                Leap::Open(s, "it switches on a simulated coordinate".into())
            });
            if !settings.is_empty() {
                left = left.min(PIECES_AFTER);
            }
            // A jump is known, and at more switches than a shape is asked at.
            if found.len() > SHAPES_ASKED && found.iter().any(|l| matches!(l, Leap::Shown(..))) {
                break;
            }
        }
        found
    }
}

/// The nodes of `numbers` that switch on something `on` picks, each with what it switches on: a select and its condition,
/// a floor and what it is of.
fn switches(g: &ink_core::graph::Graph, numbers: &[u32], on: impl Fn(u32) -> bool) -> Vec<(u32, Tape)> {
    g.reachable(numbers)
        .into_iter()
        .filter_map(|n| match g.nodes[n as usize] {
            Node::Select(c, ..) | Node::Un(UnOp::Floor, c) if on(c) => Some((n, Tape::new(g, c))),
            _ => None,
        })
        .collect()
}

/// What may flip where `over` bounds the values, by what it flips on, each with the nodes it leaves its switches as,
/// state by state: a select's two branches where its condition may change sign, the same for every select on that
/// condition; each whole number a floor's argument may cross.
#[allow(clippy::type_complexity)]
fn flips(v: &mut ModelView, switches: &[(u32, Tape)], over: impl Fn(&ModelView, &Tape) -> interval::I) -> Result<Vec<(u32, Vec<Vec<(u32, u32)>>)>, String> {
    let mut flips: Vec<(u32, Vec<Vec<(u32, u32)>>)> = Vec::new();
    for &(sw, ref reads) in switches {
        let at = over(v, reads);
        let (by, states) = match v.doc.g.nodes[sw as usize] {
            Node::Select(c, x, y) => {
                if !(at.lo < 0.0 && at.hi >= 0.0) {
                    continue;
                }
                (c, vec![x, y])
            }
            Node::Un(UnOp::Floor, _) => {
                let (k, last) = (at.lo.floor(), at.hi.floor());
                if !(k < last) {
                    continue;
                }
                if !(last - k < STATES_HELD as f64) {
                    return Err(format!("it steps through more than {STATES_HELD} whole numbers there, more than the search follows"));
                }
                (sw, (0..=(last - k) as usize).map(|i| v.doc.g.constant(k + i as f64)).collect())
            }
            _ => continue,
        };
        let states = states.into_iter().map(|state| (sw, state));
        match flips.iter_mut().find(|f| f.0 == by) {
            Some((_, held)) => held.iter_mut().zip(states).for_each(|(h, s)| h.push(s)),
            None => flips.push((by, states.map(|s| vec![s]).collect())),
        }
    }
    Ok(flips)
}

/// `n` with each of `states`' switches held as it says.
fn held_as(v: &mut ModelView, n: u32, states: &mut [(u32, u32)]) -> u32 {
    // A switch inside another's branch is held there too: children come before what reads them.
    states.sort_unstable();
    let mut map = std::collections::HashMap::new();
    for &(sw, state) in states.iter() {
        let state = v.doc.g.replace(state, &map);
        map.insert(sw, state);
    }
    v.doc.g.replace(n, &map)
}

/// Each way `switches` may stand together where `over` bounds the values: a switch on what another steps is asked with
/// that one held, so no two stand as they never do. None past `STATES_HELD`.
fn together(v: &mut ModelView, switches: &[(u32, Tape)], over: &dyn Fn(&Tape) -> interval::I) -> Option<Vec<Vec<(u32, u32)>>> {
    let mut done = Vec::new();
    // Each way so far, and the switches still to ask of it.
    let mut todo: Vec<(Vec<(u32, u32)>, Vec<(u32, u32, Tape)>)> = {
        let g = &v.doc.g;
        let on = |sw: u32| match g.nodes[sw as usize] {
            Node::Select(c, ..) | Node::Un(UnOp::Floor, c) => c,
            _ => unreachable!("only a select or a floor switches"),
        };
        vec![(Vec::new(), switches.iter().map(|(sw, tape)| (*sw, on(*sw), tape.clone())).collect())]
    };
    while let Some((held, mut left)) = todo.pop() {
        if done.len() + todo.len() >= STATES_HELD {
            return None;
        }
        // Children come before what reads them: the first that may flip is on no other.
        left.sort_by_key(|s| s.0);
        let mut flips = flips(v, &left.iter().map(|(sw, _, tape)| (*sw, tape.clone())).collect::<Vec<_>>(), |_, tape| over(tape)).ok()?;
        if flips.is_empty() {
            done.push(held);
            continue;
        }
        let (_, states) = flips.swap_remove(0);
        for state in states {
            let map: std::collections::HashMap<u32, u32> = state.iter().copied().collect();
            let mut rest = Vec::new();
            for (sw, on, tape) in &left {
                if map.contains_key(sw) {
                    continue;
                }
                let on2 = v.doc.g.replace(*on, &map);
                rest.push((*sw, on2, if on2 == *on { tape.clone() } else { Tape::new(&v.doc.g, on2) }));
            }
            todo.push(([&held[..], &state].concat(), rest));
        }
    }
    done.reverse();
    Some(done)
}

/// A drive with each of its switches held in a state, by those states.
type Standing = std::collections::HashMap<Vec<(u32, u32)>, Tape>;

/// What `drive` does inside `s`. Its `switches` held in each state they can take together there (a select's two
/// branches where its condition may change sign, the same for every select on that condition; each whole number a
/// floor's argument may cross), the drive is bounded over all of `s`, so it is always in one of those bounds. Where
/// they fall apart into pieces, the drive at the start of `s` in one and at its end in another takes values of each
/// and none between, which no continuous move does: a jump. In the same one, it may still have left it and come back
/// unseen. Where they meet, it may jump by less than it moves in all of `s`.
fn across(v: &mut ModelView, drive: u32, switches: &[(u32, Tape)], s: (f64, f64), held: &mut Standing) -> Leap {
    let origin = [interval::I::point(0.0); 3];
    let scope = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..v.ctx.clone() };
    let over = |tape: &Tape| ink_core::eval::eval_interval_scope(tape, &scope, origin, None);
    let unsettled = |why: String| Leap::Open(s, why);
    let Some(together) = together(v, switches, &over) else {
        return unsettled(format!("its switches may stand in more than {STATES_HELD} ways together there, more than the search follows"));
    };
    if together.len() < 2 {
        return unsettled("a setting moves a switch in it, and its two sides are not shown to meet at every value of the setting; or it may divide by zero there".into());
    }
    let mut bounds: Vec<interval::I> = Vec::new();
    for mut states in together {
        states.sort_unstable();
        if !held.contains_key(&states) {
            let n = held_as(v, drive, &mut states);
            held.insert(states.clone(), Tape::new(&v.doc.g, n));
        }
        bounds.push(over(&held[&states]));
    }
    // Bounds that meet join: what is left are the drive's pieces of value there, each apart from the others.
    bounds.sort_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut apart: Vec<interval::I> = Vec::new();
    for h in bounds {
        match apart.last_mut() {
            Some(l) if h.lo <= l.hi => l.hi = l.hi.max(h.hi),
            _ => apart.push(h),
        }
    }
    if apart.len() < 2 {
        return unsettled("the two sides of a switch in it are not shown to meet there".into());
    }
    let drive = Tape::new(&v.doc.g, drive);
    let at = |t: f64| ink_core::eval::eval_interval(&drive, &Ctx { t, t_span: None, ..v.ctx.clone() }, origin, None);
    let (first, last) = (at(s.0), at(s.1));
    let within = |a: interval::I| apart.iter().position(|b| b.lo <= a.lo && a.hi <= b.hi);
    match (within(first), within(last)) {
        (Some(i), Some(j)) if i != j => Leap::Shown(first.mid(), last.mid(), s),
        (Some(_), Some(_)) => {
            unsettled(format!("it switches there between values apart, and may leave them and come back within {} s, between the moments the search reads", claims::sig(s.1 - s.0)))
        }
        // A switch at the very moment the piece starts or ends, that moment known no closer than its rounding.
        _ => unsettled("it switches there between values apart, at a moment its condition gives only to rounding".into()),
    }
}

fn turn_distance(from: f64, to: f64) -> f64 {
    let d = (to % 360.0 - from % 360.0).abs() % 360.0;
    d.min(360.0 - d)
}

#[cfg(test)]
mod tests;
