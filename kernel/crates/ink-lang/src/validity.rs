use crate::view::ModelView;
use crate::{Claim, Doc};
use ink_core::eval::Ctx;
use ink_core::graph::{Var, wild};
use ink_core::interval::I;
use ink_core::tape::Tape;

use ink_kernel::query::REACH;
const FINEST: f64 = 1e-6;
const RELATIVE: f64 = 1e-9;

pub(crate) fn outside(v: &mut ModelView, claim: &Claim, roots: &[u32], tol: f64, res: Option<f64>, scope: Ctx, known: Option<crate::Reach>) -> Option<String> {
    if let Some(why) = without_value(v, roots, &scope) {
        return Some(why);
    }
    let (mut far, mut finest) = (0.0f64, f64::INFINITY);
    match claim {
        Claim::Point { at, .. } => {
            for &n in at {
                let c = ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), &scope, [I::point(0.0); 3], None);
                far = far.max(c.lo.abs()).max(c.hi.abs());
            }
        }
        Claim::Value(..) => {}
        _ => {
            let targets = searched(v, claim, roots);
            let length = v.doc.accuracy_quantity(claim) == Some(crate::units::Quantity::Length);
            finest = asked(if length { tol } else { f64::INFINITY }, res, v.finest());
            if let Claim::Clearance(_, _, d) = *claim
                && d > 0.0
            {
                finest = finest.min(d);
            }
            let furthest = |reach: crate::Reach| reach.lo.iter().chain(&reach.hi).fold(0.0f64, |m, c| m.max(c.abs()));
            // A clearance is searched no further out than round the first, where that is bounded: only this asks how far the other goes.
            let mut searched = true;
            let mut check_one = |v: &mut ModelView, r: u32| -> f64 {
                let (reach, upper_bound) = known.map_or_else(|| v.validity_reach(r, searched), |r| (r, true));
                searched = !(reach.whole && matches!(claim, Claim::Clearance(..)));
                let r_far = furthest(reach);
                if upper_bound && scaled(r_far, finest).is_some() { furthest(v.reach(r)) } else { r_far }
            };
            // Known, and near enough: nothing is asked of the view.
            if let Some(near) = known.map(furthest).filter(|&f| !targets.is_empty() && scaled(f, finest).is_none()) {
                return scaled(far.max(near), finest);
            }
            for &r in &targets {
                let confirmed = if scope != v.ctx { v.at_point(scope.clone(), |v| check_one(v, r)) } else { check_one(v, r) };
                far = far.max(confirmed);
            }
        }
    }
    scaled(far, finest)
}

/// Why `roots` have no value to answer from in `scope`: a number they read, or rest on, has none.
pub(crate) fn without_value(v: &mut ModelView, roots: &[u32], scope: &Ctx) -> Option<String> {
    v.doc.unfounded.clone().or_else(|| numbers_cached(v, scope, roots)).or_else(|| v.doc.rests_of(roots).iter().find_map(|on| v.no_result(on, scope)))
}

pub(crate) fn scope(v: &ModelView) -> Ctx {
    Ctx { t_span: v.motion.or(v.ctx.t_span), ..v.ctx.clone() }
}

fn searched(v: &mut ModelView, claim: &Claim, roots: &[u32]) -> Vec<u32> {
    let g = &mut v.doc.g;
    match *claim {
        Claim::Empty(f) | Claim::Range(f, _) => vec![f],
        Claim::Print(ref p) => match p.region {
            Some(r) => vec![g.max(p.shape, r), p.shape],
            None => vec![p.shape],
        },
        Claim::Clearance(a, b, d) if d > 0.0 => crate::claims::simpler_first(g, a, b).into(),
        Claim::Disjoint(a, b) | Claim::Overlaps(a, b) | Claim::Clearance(a, b, _) => vec![g.max(a, b)],
        Claim::Subset(a, b) => vec![crate::claims::subset_reach(a, b)],
        Claim::Touches(a, b) => vec![g.max(a, b), a, b],
        Claim::Integral { ref parts, .. } => parts.iter().map(|p| p.0).collect(),
        Claim::Mean { ref parts, .. } => parts.iter().map(|p| p.0).collect(),
        Claim::Metric { ref metric, .. } => metric.shape.into_iter().collect(),
        _ => roots.iter().copied().filter(|&r| g.depends_on_spatial(r)).collect(),
    }
}

pub(crate) fn outside_region(doc: &Doc, ctx: &Ctx, (lo, hi): (ink_core::V3, ink_core::V3), moved: Option<&ink_kernel::rigid::Rigid>, tol: f64, res: Option<f64>) -> Option<String> {
    if let Some(why) = numbers(doc, ctx, &[]) {
        return Some(why);
    }
    let mut far = lo.iter().chain(&hi).fold(0.0f64, |m, c| m.max(c.abs()));
    if let Some(at) = moved {
        far = 2.0 * far + at.t.iter().fold(0.0f64, |m, c| m.max(c.abs()));
    }
    scaled(far, asked(tol, res, doc.finest()))
}

fn asked(tol: f64, res: Option<f64>, exact: f64) -> f64 {
    let a = if tol > 0.0 { tol } else { exact };
    res.filter(|&r| r > 0.0).map_or(a, |r| a.min(r))
}

pub fn refuse(doc: &Doc, ctx: &Ctx, fields: &[u32], boxes: impl IntoIterator<Item = (ink_core::V3, ink_core::V3)>, finest: f64) -> Result<(), crate::InkError> {
    let far = boxes.into_iter().flat_map(|(lo, hi)| lo.into_iter().chain(hi)).fold(0.0f64, |m, c| m.max(c.abs()));
    match numbers(doc, ctx, fields).or_else(|| scaled(far, finest)) {
        Some(why) => Err(crate::InkError::msg(why)),
        None => Ok(()),
    }
}

const RANGE: &str = "outside ink's range (0, or 1e-100 to 1e100 in size)";

pub(crate) fn numbers(doc: &Doc, ctx: &Ctx, fields: &[u32]) -> Option<String> {
    if let Some(why) = numbers_header(doc, ctx) {
        return Some(why);
    }
    // Placed instances share shapes and often coordinates. Preserve the first
    // diagnostic in input order, compiling each expression only once.
    let mut seen = std::collections::HashSet::new();
    fields.iter().copied().filter(|&f| fields.len() == 1 || seen.insert(f)).find_map(|f| no_number(doc, ctx, f))
}

fn numbers_cached(v: &mut ModelView, ctx: &Ctx, fields: &[u32]) -> Option<String> {
    if let Some(why) = numbers_header(&v.doc, ctx) {
        return Some(why);
    }
    let mut seen = std::collections::HashSet::new();
    for &f in fields {
        if fields.len() > 1 && !seen.insert(f) {
            continue;
        }
        if let Some(bad) = v.cached_lost(f, ctx, |doc| no_number(doc, ctx, f)) {
            return Some(bad);
        }
    }
    None
}

fn wild_msg(x: f64) -> String {
    if wild(x) {
        format!("the number {x:e} is {RANGE}")
    } else {
        format!("an {} (a value floats rounded to {:e}) is {RANGE}", if x.is_infinite() { "overflow" } else { "underflow" }, x.abs())
    }
}

fn numbers_header(doc: &Doc, ctx: &Ctx) -> Option<String> {
    if let Some(x) = doc.g.wild() {
        return Some(match doc.wild_written.as_ref().filter(|w| w.0.to_bits() == x.to_bits()) {
            Some((_, at)) => format!("the number {x:e} written at {at} is {RANGE}"),
            None => wild_msg(x),
        });
    }
    let name = |k: usize| doc.params.get(k).map_or("?", |p| p.name.as_str());
    if let Some((k, x)) = ctx.params.iter().enumerate().find(|p| wild(*p.1)) {
        return Some(format!("param '{}' is {x:e}, {RANGE}", name(k)));
    }
    let band = ctx.p_spans.iter().find_map(|s| [s.span.0, s.span.1].into_iter().find(|&x| wild(x)).map(|x| (s.k, x)));
    if let Some((k, x)) = band {
        return Some(format!("param '{}' ranges to {x:e}, {RANGE}", name(k as usize)));
    }
    let (a, b) = ctx.t_span.unwrap_or((ctx.t, ctx.t));
    if let Some(t) = [ctx.t, a, b].into_iter().find(|&t| wild(t)) {
        return Some(format!("the moment {t:e} s is {RANGE}"));
    }
    None
}

/// `lost_in`, and where a root read as a number is of what may be negative somewhere in the
/// spans asked, whether it is at one of the values looked at: that one is no number. A bound
/// alone would refuse what only its own blur takes below 0.
pub(crate) fn no_number(doc: &Doc, ctx: &Ctx, root: u32) -> Option<String> {
    use ink_core::graph::UnOp;
    use ink_core::tape::Op;
    let lines = Lines::of(doc, &[root]);
    let (tape, nodes) = (&lines.tape, &lines.nodes);
    let why = lost_in(doc, &lines, ctx, Look::All);
    if why.is_some() || (ctx.t_span.is_none() && ctx.p_spans.is_empty()) {
        return why;
    }
    let number = !doc.g.depends_on_spatial(root);
    let roots: Vec<usize> = (0..tape.len()).filter(|&i| matches!(tape.ssa[i].op, Op::Un(UnOp::Sqrt)) && (number || doc.g.is_number(nodes[i]))).collect();
    if roots.is_empty() {
        return None;
    }
    let over = ink_core::eval::eval_interval_by_rates(tape, ctx, [I::ENTIRE; 3]);
    if !roots.iter().any(|&i| over[tape.ssa[i].a as usize].lo < 0.0) {
        return None;
    }
    // Both ends, then points spread over every span at once.
    const LOOKS: usize = 64;
    let spans: Vec<(Option<u32>, (f64, f64))> = ctx.t_span.map(|s| (None, s)).into_iter().chain(ctx.p_spans.iter().filter(|s| !s.derived).map(|s| (Some(s.k), s.span))).collect();
    (0..LOOKS + 2).find_map(|n| {
        let mut at = Ctx::new(ctx.t, ctx.params.clone());
        for (j, &(k, (lo, hi))) in spans.iter().enumerate() {
            let share = match n {
                0 => 0.0,
                1 => 1.0,
                _ => ((n - 1) as f64 * (0.618_033_988_749_894_9 + j as f64 * std::f64::consts::SQRT_2)).fract(),
            };
            let x = (lo + share * (hi - lo)).clamp(lo, hi);
            match k {
                Some(k) => at.params[k as usize] = x,
                None => at.t = x,
            }
        }
        lost_in(doc, &lines, &at, Look::Roots)
    })
}

/// A divisor may be zero on one side of a switch even when the evaluator
/// bounds the whole quotient (it supplies zero there). Check the divisor itself.
pub(crate) fn switched_division(tape: &Tape, ctx: &Ctx, decisions: Option<(&[u8], &[I])>) -> Option<String> {
    use ink_core::graph::BinOp;
    use ink_core::tape::{FIRST, Op, SECOND};
    if !tape.ssa.iter().any(|i| matches!(i.op, Op::Bin(BinOp::Div))) {
        return None;
    }
    let origin = [I::point(0.0); 3];
    let bounds;
    let over = match decisions {
        Some((_, over)) => over,
        None => {
            bounds = ink_core::eval::eval_interval_by_rates(tape, ctx, origin);
            &bounds
        }
    };
    let mut switched = vec![false; tape.ssa.len()];
    for (i, ins) in tape.ssa.iter().enumerate() {
        let (args, n) = ins.args();
        switched[i] = match ins.op {
            Op::Select => match decisions.map_or_else(|| picked(over[ins.a as usize]), |(choices, _)| choices[i]) {
                FIRST => switched[ins.b as usize],
                SECOND => switched[ins.c as usize],
                _ => true,
            },
            _ => args[..n].iter().any(|&j| switched[j as usize]),
        };
        // Folding two equal arms can erase the switch altogether.
        if matches!(ins.op, Op::Bin(BinOp::Div))
            && (switched[ins.b as usize] || over[ins.b as usize] == I::point(0.0))
            && over[ins.b as usize].contains(0.0)
            && !(ink_core::eval::eval_interval_cases(&guarded_divisor(tape, i), ctx, origin).lo > 0.0)
        {
            return Some("cannot rule out division by zero across these choices, no verdict".into());
        }
    }
    None
}

/// The divisor's magnitude where the division is read, one elsewhere. Carry it
/// along every path to the root, following the same switches as the expression.
/// A proof by cases can then pair a guard with the choice it protects.
fn guarded_divisor(tape: &Tape, at: usize) -> Tape {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::{Ins, Op};
    let mut more = Vec::new();
    let mut add = |op, a, b, c| {
        let out = (tape.ssa.len() + more.len()) as u32;
        more.push(Ins { op, out, a, b, c });
        out
    };
    let safe = add(Op::Const(1.0), 0, 0, 0);
    let mut guard = vec![safe; tape.ssa.len()];
    guard[at] = add(Op::Un(UnOp::Abs), tape.ssa[at].b, 0, 0);
    for (j, ins) in tape.ssa.iter().enumerate().skip(at + 1) {
        let (args, mut n) = ins.args();
        let mut result = safe;
        if matches!(ins.op, Op::Select) {
            n = 1; // The condition is always read.
            let (left, right) = (guard[ins.b as usize], guard[ins.c as usize]);
            result = if left == right { left } else { add(Op::Select, ins.a, left, right) };
        }
        for &arg in &args[..n] {
            let next = guard[arg as usize];
            if next != safe && next != result {
                result = if result == safe { next } else { add(Op::Bin(BinOp::Min), result, next, 0) };
            }
        }
        guard[j] = result;
    }
    tape.appended(&more).cone(*guard.last().unwrap() as usize)
}

/// Whether the number `at` is below 0 whatever its rounding: by the numbers it was written
/// from, exactly where fractions carry it, else bounded outward.
fn negative(doc: &Doc, tape: &Tape, nodes: &[u32], ctx: &Ctx, at: usize) -> bool {
    if let Some(r) = doc.exact_value(nodes[at], &ctx.params) {
        return r.n < 0;
    }
    written_bands(doc, tape, nodes, ctx, at + 1)[at].hi < 0.0
}

fn written_bands(doc: &Doc, tape: &Tape, nodes: &[u32], ctx: &Ctx, n: usize) -> Vec<I> {
    use ink_core::interval::{bin, select, un};
    use ink_core::tape::Op;
    let mut v: Vec<I> = Vec::with_capacity(n);
    for (i, ins) in tape.ssa[..n].iter().enumerate() {
        let arg = |k: u32| v[k as usize];
        v.push(match ins.op {
            Op::Const(x) => doc.g.real_value(nodes[i]).map_or(I::point(x), |e| e.band),
            Op::Var(Var::T) => I::point(ctx.t),
            Op::Var(Var::Param(p)) => doc.exact_value(nodes[i], &ctx.params).map_or_else(|| I::point(ctx.params.get(p as usize).copied().unwrap_or(f64::NAN)), |r| r.band()),
            Op::Un(op) => un(op, arg(ins.a)),
            Op::Bin(op) => bin(op, arg(ins.a), arg(ins.b)).0,
            Op::Select => select(arg(ins.a), arg(ins.b), arg(ins.c)).0,
            Op::Tag(_) | Op::Real => arg(ins.a),
            Op::Within(_) => I::new(arg(ins.a).lo, arg(ins.b).hi),
            _ => I::ENTIRE,
        });
    }
    v
}

/// Why one of the numbers `fields` that a solve works by has no result at the moment of `ctx`, or whenever it is asked over
/// a span: the solve would read it as 0. A decay can end in 0, unless later scaling brings it back into range.
pub(crate) fn no_result(doc: &Doc, ctx: &Ctx, fields: &[u32]) -> Option<String> {
    alike(doc, fields).iter().find_map(|of| lost_in(doc, &Lines::of(doc, of), ctx, Look::Undefined))
}

/// `no_result` for a while of the span of `ctx`, or else those of `fields` that may have none at some moment of it. One
/// without a result only as it passes a moment (0 / 0 as two things meet) is the solve's to follow or refuse.
pub(crate) fn no_result_for_a_while(doc: &Doc, ctx: &Ctx, span: (f64, f64), fields: &[u32]) -> Result<Vec<u32>, String> {
    let left: Result<Vec<Vec<u32>>, String> = alike(doc, fields).iter().map(|of| while_of(doc, ctx, span, of)).collect();
    Ok(left?.concat())
}

/// `fields` in groups that compile as one: a number's root of a negative is not a shape's.
fn alike(doc: &Doc, fields: &[u32]) -> Vec<Vec<u32>> {
    let (shapes, numbers): (Vec<u32>, Vec<u32>) = fields.iter().partition(|&&f| doc.g.depends_on_spatial(f));
    [numbers, shapes].into_iter().filter(|of| !of.is_empty()).collect()
}

fn while_of(doc: &Doc, ctx: &Ctx, span: (f64, f64), fields: &[u32]) -> Result<Vec<u32>, String> {
    use ink_core::graph::{BinOp, UnOp, undefined_bin_over, undefined_un_over};
    use ink_core::tape::{BOTH, FIRST, Op, SECOND};
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Risk {
        Clear,
        Range,
        Domain,
    }
    let number = !doc.g.depends_on_spatial(fields[0]);
    let every = Lines::of(doc, fields);
    let exponential = number && every.tape.ssa.iter().any(|i| matches!(i.op, Op::Un(UnOp::Exp)));
    if let Some(why) = lost_in(doc, &every, &Ctx { t_span: Some(span), ..ctx.clone() }, Look::Undefined) {
        return Err(why);
    }
    // What the bounds over this piece leave open at each step.
    let unsure = |lines: &Lines, (a, b): (f64, f64)| {
        let tape = &lines.tape;
        let over = ink_core::eval::eval_interval_by_rates(tape, &Ctx { t_span: Some((a, b)), ..Ctx::new(a, ctx.params.clone()) }, [I::ENTIRE; 3]);
        let ends = |i: u32| {
            let I { lo, hi } = over[i as usize];
            // Keep a rounded exp near zero in the range queue. Its lower
            // bound alone could give sqrt a spurious domain failure.
            let lo = if exponential && matches!(tape.ssa[i as usize].op, Op::Un(UnOp::Exp)) { lo.max(0.0) } else { lo };
            [lo, hi]
        };
        // Fixed subexpressions are bounded at their float (even zero). Follow their
        // vanished factors through a switch. For varying ones, look where a scale
        // can lift a subnormal bound back into range. Following every decay would
        // exhaust the budget on a harmless one beside a real gap.
        let mut tiny = std::collections::HashMap::new();
        let mut scaled = |ins: &ink_core::tape::Ins, choice: &mut u8| {
            let value = over[ins.out as usize];
            // An unresolved switch can pass either vanished factor on.
            // Wait for a point before propagating a particular magnitude.
            let before = *choice;
            if matches!(ins.op, Op::Select) && before == BOTH && (tiny.contains_key(&ins.b) || tiny.contains_key(&ins.c)) {
                return true;
            }
            if value.lo == value.hi && rescaled(ins, value.lo, choice, |k| over[k as usize].hi, |k| over[k as usize], &mut tiny) {
                return true;
            }
            let small = |i| ends(i).into_iter().any(|x| x.is_subnormal() || x.is_infinite());
            match ins.op {
                Op::Select => before != *choice || small(ins.a),
                Op::Un(UnOp::Sqrt | UnOp::Ln | UnOp::Floor) => small(ins.a),
                Op::Bin(BinOp::Atan2 | BinOp::Pow) => small(ins.a) || small(ins.b),
                Op::Bin(BinOp::Mul | BinOp::Div) => (small(ins.a) || small(ins.b)) && ink_core::interval::mag(value) >= f64::MIN_POSITIVE,
                _ => false,
            }
        };
        let open = |ins: &ink_core::tape::Ins| match ins.op {
            Op::Un(UnOp::Sqrt) => ends(ins.a)[0].is_nan() || ends(ins.a)[0] < 0.0,
            Op::Un(op) => undefined_un_over(op, ends(ins.a)).is_some(),
            Op::Bin(op) => undefined_bin_over(op, ends(ins.a), ends(ins.b)).is_some(),
            _ => false,
        };
        let mut risks: Vec<Risk> = Vec::with_capacity(tape.ssa.len());
        for ins in &tape.ssa[..lines.nodes.len()] {
            let (args, n) = ins.args();
            let read = |k: u32| risks[k as usize];
            let mut choice = if matches!(ins.op, Op::Select) { picked(over[ins.a as usize]) } else { BOTH };
            let range = exponential && scaled(ins, &mut choice);
            let below = match choice {
                FIRST => read(ins.a).max(read(ins.b)),
                SECOND => read(ins.a).max(read(ins.c)),
                _ => args[..n].iter().copied().map(read).max().unwrap_or(Risk::Clear),
            };
            risks.push(if below == Risk::Domain || open(ins) {
                Risk::Domain
            } else if range {
                Risk::Range
            } else {
                below
            });
        }
        (risks, over)
    };
    let (risks, _) = unsure(&every, span);
    let left: Vec<u32> = every.roots.iter().filter(|&&r| risks[r as usize] != Risk::Clear).map(|&r| every.nodes[r as usize]).filter(|&f| doc.g.depends_on_t(f)).collect();
    if left.is_empty() {
        return Ok(left);
    }
    // Bounds guide the search, never diagnose a failure. Keep bisecting an uncertain scalar piece
    // while it has an interior float and there's work left. Two distinct interior readings avoid
    // turning a single instant (e.g. 0 / 0 at a crossing) into a refusal of the entire motion.
    const LOOKS: usize = 256;
    let lines = Lines::of(doc, &left);
    let always_open = !number && lines.always_open();
    let mut pieces = std::collections::VecDeque::from([span]);
    // A harmless decay can stay subnormal on every piece. Explore those
    // pieces after any that could contain a short gap in the domain.
    let mut range_only = std::collections::VecDeque::new();
    for _ in 0..LOOKS {
        let Some((a, b)) = pieces.pop_front().or_else(|| range_only.pop_front()) else { break };
        let middle = a.midpoint(b);
        if !(a < middle && middle < b) {
            continue;
        }
        let (risk, over) = if always_open {
            (Risk::Domain, Vec::new())
        } else {
            let (risks, over) = unsure(&lines, (a, b));
            (lines.roots.iter().map(|&r| risks[r as usize]).max().unwrap_or(Risk::Clear), over)
        };
        if risk == Risk::Clear {
            continue;
        }
        let at = |t| lost_in(doc, &lines, &Ctx::new(t, ctx.params.clone()), if number { Look::Interior(&over) } else { Look::Undefined });
        let t = if number { middle } else { a + 0.618_033_988_749_894_9 * (b - a) };
        if let Some(why) = at(t)
            && (!number || [t.next_up(), t.next_down()].into_iter().any(|s| a < s && s < b && at(s).is_some()))
        {
            return Err(why);
        }
        if number || b - a > (span.1 - span.0) / 4096.0 {
            let next = if risk == Risk::Range { &mut range_only } else { &mut pieces };
            next.extend([(a, middle), (middle, b)]);
        }
    }
    Ok(left)
}

/// Fields compiled as one: the graph node of each step, and the step that each field ends at. The steps past the last
/// node only add the fields up.
struct Lines {
    tape: Tape,
    nodes: Vec<u32>,
    roots: Vec<u32>,
}

impl Lines {
    fn of(doc: &Doc, fields: &[u32]) -> Lines {
        let (tape, nodes) = Tape::with_nodes(&doc.g, fields);
        let asked: std::collections::HashSet<u32> = fields.iter().copied().collect();
        let roots = (0..nodes.len() as u32).filter(|&i| asked.contains(&nodes[i as usize])).collect();
        Lines { tape, nodes, roots }
    }

    /// Does at least one field stay open on every time piece? A shifted or
    /// scaled coordinate still spans all space. The domain check sees the
    /// operands (e.g. ∞ − ∞), even when the result has a tighter bound.
    fn always_open(&self) -> bool {
        use ink_core::graph::BinOp;
        use ink_core::tape::Op;
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            Other,
            Axis,
            Open,
        }
        let code = &self.tape.ssa[..self.nodes.len()];
        let constant = |i: u32| matches!(code[i as usize].op, Op::Const(x) if x.is_finite() && x != 0.);
        let mut states = Vec::with_capacity(code.len());
        for ins in code {
            let (args, n) = ins.args();
            // A switch always reads its condition and one of its arms.
            let n = if matches!(ins.op, Op::Select) { 1 } else { n };
            let state = |i: u32| states[i as usize];
            let axis = |i| state(i) == State::Axis;
            states.push(match ins.op {
                Op::Var(Var::X | Var::Y | Var::Z) => State::Axis,
                // Leave identities such as a square to the ordinary evaluator.
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) if ins.a != ins.b && axis(ins.a) && axis(ins.b) => State::Open,
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul) if axis(ins.a) && constant(ins.b) || axis(ins.b) && constant(ins.a) => State::Axis,
                Op::Select if state(ins.b) == State::Open && state(ins.c) == State::Open => State::Open,
                _ if args[..n].iter().any(|&a| state(a) == State::Open) => State::Open,
                _ => State::Other,
            });
        }
        self.roots.iter().any(|&r| states[r as usize] == State::Open)
    }
}

/// The branch a select takes wherever its condition is in `cond`.
fn picked(cond: I) -> u8 {
    use ink_core::tape::{BOTH, FIRST, SECOND};
    if cond.hi < 0.0 {
        FIRST
    } else if cond.lo >= 0.0 {
        SECOND
    } else {
        BOTH
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Look<'a> {
    All,
    /// The roots of negatives alone.
    Roots,
    /// A solve's inputs, allowing a decay to round to zero.
    Undefined,
    /// A point used as evidence of an interval. Rounding may flatten
    /// an isolated crossing to zero at several adjacent floats.
    Interior(&'a [I]),
}

fn lost_in(doc: &Doc, lines: &Lines, ctx: &Ctx, look: Look<'_>) -> Option<String> {
    use ink_core::tape::Op;
    // Check what the point evaluator reads, then what a proof reads after folding
    // fixed fractions. Rounding can change a choice or turn a zero into a nonzero.
    let why = check_arithmetic(doc, lines, ctx, look, None);
    if why.is_some() || look == Look::Roots || doc.g.depends_on_spatial(*lines.nodes.last().unwrap()) || !lines.tape.ssa.iter().any(|i| matches!(i.op, Op::Select)) {
        return why;
    }
    let moment = if ctx.t_span.is_none() { doc.written_t(ctx.t) } else { None };
    let exact = doc.exact_nodes(&lines.nodes, &ctx.params, &[], moment, |n| doc.g.stands_for(n), |p| ctx.p_spans.get(p).is_some());
    check_arithmetic(doc, lines, ctx, look, Some(&exact))
}

/// Only for scalar inputs that ran out of exponent range. Keep their sign
/// and log magnitude until they die away or change a number the solve reads.
/// Bound the log outward: a difference such as (2e + e) − 3e must not
/// acquire a sign from rounding the logs. Never use this as the input.
#[derive(Clone, Copy)]
struct Magnitude {
    log: I,
    negative: bool,
}

fn rescaled(
    ins: &ink_core::tape::Ins,
    x: f64,
    choice: &mut u8,
    value: impl Fn(u32) -> f64,
    written: impl Fn(u32) -> I,
    lost: &mut std::collections::HashMap<u32, Magnitude>,
) -> bool {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::interval::{add_o, bin, mul_o, sub_o, un};
    use ink_core::tape::{BOTH, FIRST, Op};
    let (args, n) = ins.args();
    let affected = !lost.is_empty() && args[..n].iter().any(|k| lost.contains_key(k));
    let scales = matches!(ins.op, Op::Un(UnOp::Exp | UnOp::Square) | Op::Bin(BinOp::Mul | BinOp::Div | BinOp::Pow));
    if !affected && (x.is_normal() || !scales || args[..n].iter().any(|&k| value(k) == 0.0)) {
        return false;
    }
    let number = |v: I| Magnitude { log: if v.lo < 0.0 && v.hi >= 0.0 { I::ENTIRE } else { un(UnOp::Ln, un(UnOp::Abs, v)) }, negative: v.hi < 0.0 };
    let get = |j| lost.get(&j).copied().unwrap_or_else(|| number(written(j)));
    let y = match ins.op {
        Op::Un(UnOp::Exp) => Magnitude { log: written(ins.a), negative: false },
        Op::Un(op) => {
            let a = get(ins.a);
            match op {
                UnOp::Square => Magnitude { log: mul_o(I::point(2.0), a.log), negative: false },
                UnOp::Sqrt | UnOp::Ln if a.negative => return true,
                UnOp::Sqrt => Magnitude { log: mul_o(I::point(0.5), a.log), negative: false },
                UnOp::Ln => number(a.log),
                UnOp::Floor => return a.negative && x == 0.0,
                UnOp::Abs => Magnitude { negative: false, ..a },
                UnOp::Neg => Magnitude { negative: !a.negative, ..a },
                _ => return false,
            }
        }
        Op::Tag(_) | Op::Real => get(ins.a),
        Op::Select => {
            let first = lost.get(&ins.a).map_or(*choice == FIRST, |c| c.negative);
            let arm = if first { ins.b } else { ins.c };
            if first != (*choice == FIRST) {
                // A changed choice reads both arms for validation. Even if both
                // read as zero, one might be undefined or later scaled back up.
                *choice = BOTH;
                if !value(arm).is_nan() && value(arm) != x && !sub_o(written(ins.b), written(ins.c)).contains(0.0) {
                    return true;
                }
            }
            let Some(&m) = lost.get(&arm) else { return false };
            m
        }
        Op::Bin(op) => {
            let (a, b) = (get(ins.a), get(ins.b));
            let negative = a.negative != b.negative;
            match op {
                BinOp::Mul => Magnitude { log: add_o(a.log, b.log), negative },
                BinOp::Div => Magnitude { log: sub_o(a.log, b.log), negative },
                BinOp::Pow if a.negative && value(ins.b).fract() != 0.0 => return true,
                // A nonzero fractional exponent rounded to zero makes even
                // zero and negative bases appear to give one.
                BinOp::Pow if value(ins.b) == 0.0 && b.log.is_finite() && b.log.hi < 0.0 && (a.negative || written(ins.a) == I::point(0.0)) => return true,
                BinOp::Pow => Magnitude { log: mul_o(a.log, I::point(value(ins.b))), negative: a.negative && value(ins.b) % 2.0 != 0.0 },
                // Below the negative x-axis the angle must be negative.
                // Even at a common scale, y can round to zero and select +π.
                BinOp::Atan2 if a.negative && b.negative && x >= 0.0 => return true,
                // At a common scale the same operations work in ordinary
                // floats. Only the angle is independent of that scale.
                _ => {
                    let scale = I::point(a.log.hi.max(b.log.hi));
                    let unit = |v: Magnitude| {
                        // Outward rounding around zero must not change the
                        // sign of y at atan2's cut on the negative x-axis.
                        let mut m = un(UnOp::Exp, sub_o(v.log, scale));
                        m.lo = m.lo.max(0.0);
                        if v.negative { -m } else { m }
                    };
                    let z = number(bin(op, unit(a), unit(b)).0);
                    Magnitude { log: if op == BinOp::Atan2 { z.log } else { add_o(z.log, scale) }, ..z }
                }
            }
        }
        _ => return false,
    };
    if !y.log.is_finite() {
        return false;
    }
    let recovered = un(UnOp::Exp, y.log);
    if recovered.lo <= 0.0 || wild(recovered.lo) || wild(recovered.hi) || !recovered.is_finite() {
        lost.insert(ins.out, y);
        return false;
    }
    y.negative != (x < 0.0) || x.abs() < recovered.lo * (1.0 - RELATIVE) || x.abs() > recovered.hi * (1.0 + RELATIVE)
}

fn check_arithmetic(doc: &Doc, lines: &Lines, ctx: &Ctx, look: Look<'_>, exact: Option<&std::collections::HashMap<u32, ink_core::exact::Ratio>>) -> Option<String> {
    let (tape, nodes) = (&lines.tape, &lines.nodes[..]);
    use ink_core::graph::{BinOp, UnOp, bin_f64, lost, un_f64};
    use ink_core::tape::{BOTH, FIRST, Op, SECOND};
    #[derive(Clone, Copy)]
    enum Problem {
        Lost,
        Rescaled,
        Undefined(&'static str),
    }
    let spans = ctx.t_span.is_some() || !ctx.p_spans.is_empty();
    let over = std::cell::LazyCell::new(|| ink_core::eval::eval_interval_by_rates(tape, ctx, [I::ENTIRE; 3]));
    let n = nodes.len();
    let number = !doc.g.depends_on_spatial(nodes[n - 1]);
    let solving = matches!(look, Look::Undefined | Look::Interior(_));
    let solve_number = number && solving;
    let bands = std::cell::LazyCell::new(|| written_bands(doc, tape, nodes, ctx, n));
    let band = |k: u32| bands[k as usize];
    let mut tiny = std::collections::HashMap::new();
    let is_number = |i: usize| number || doc.g.is_number(nodes[i]);
    let mut changing = false;
    let (mut v, mut known, mut choices, mut bad) = (vec![f64::NAN; n], vec![false; n], vec![BOTH; n], vec![None; n]);
    for (i, ins) in tape.ssa[..n].iter().enumerate() {
        let (at, k) = ins.args();
        // Even a varying condition can pick one branch across the whole span.
        // Only that branch's inputs can make the selected value vary.
        if matches!(ins.op, Op::Select) {
            let cond = ins.a as usize;
            choices[i] = if known[cond] {
                picked(I::point(v[cond]))
            } else if spans {
                picked(over[cond])
            } else {
                BOTH
            };
            changing |= choices[i] == BOTH;
        }
        known[i] = match ins.op {
            Op::Const(_) => true,
            Op::Var(Var::Param(p)) => ctx.p_spans.get(p).is_none() && !doc.solved_params.contains(&(p as usize)),
            Op::Var(Var::T) => ctx.t_span.is_none(),
            Op::Select => match choices[i] {
                FIRST => known[ins.b as usize],
                SECOND => known[ins.c as usize],
                _ => at[..k].iter().all(|&a| known[a as usize]),
            },
            Op::Un(_) | Op::Bin(_) | Op::Tag(_) => at[..k].iter().all(|&a| known[a as usize]),
            _ => false,
        };
        if let Some(r) = exact.and_then(|values| values.get(&nodes[i])) {
            v[i] = r.n as f64 / r.d as f64;
            known[i] = true;
            continue;
        }
        if !known[i] {
            // A zero divisor is enough, even when the numerator varies.
            if matches!(ins.op, Op::Bin(BinOp::Div)) && look != Look::Roots && is_number(i) && v[ins.b as usize] == 0.0 {
                bad[i] = Some(Problem::Undefined("division by zero"));
            }
            continue;
        }
        let (a, b) = (v[ins.a as usize], v[ins.b as usize]);
        let (x, args, scales) = match ins.op {
            Op::Const(x) => (x, [x, x], false),
            Op::Var(Var::Param(p)) => (ctx.params.get(p as usize).copied().unwrap_or(f64::NAN), [0.0; 2], false),
            Op::Var(Var::T) => (ctx.t, [0.0; 2], false),
            Op::Un(op) => (un_f64(op, a), [a, a], matches!(op, UnOp::Square | UnOp::Exp)),
            Op::Bin(op) => (bin_f64(op, a, b), [a, b], matches!(op, BinOp::Mul | BinOp::Div | BinOp::Pow | BinOp::Emax)),
            Op::Select => {
                // The branch taken alone: the other is dead here, whatever it holds.
                let x = if choices[i] == FIRST { b } else { v[ins.c as usize] };
                (x, [x, x], false)
            }
            _ => (a, [a, a], false),
        };
        // The point evaluator supplies zero outside an operator's domain. Check
        // its operands here, before that zero can stand in for a number.
        let undefined = match ins.op {
            // In a field these are 0: a root of a negative, and arithmetic on `inf`, empty
            // space. Neither is a number to place or compare by, but a root that rounding
            // alone took below 0 is 0.
            Op::Un(UnOp::Sqrt) => (a < 0.0 && is_number(i) && negative(doc, tape, nodes, ctx, ins.a as usize)).then_some("sqrt of a negative number"),
            Op::Un(op) => ink_core::graph::undefined_un(op, a).filter(|_| a.is_finite() || is_number(i)),
            Op::Bin(op) => ink_core::graph::undefined_bin(op, a, b).filter(|_| (a.is_finite() && b.is_finite()) || is_number(i)),
            _ => None,
        };
        if look == Look::Roots && !matches!(ins.op, Op::Un(UnOp::Sqrt)) {
            // Bounds over the span cover the rest.
        } else if let Some(why) = undefined {
            bad[i] = Some(Problem::Undefined(why));
        } else if !solving && !matches!(ins.op, Op::Const(_) | Op::Var(_)) && lost(x, &args, scales) {
            bad[i] = Some(Problem::Lost);
        } else if solve_number && rescaled(ins, x, &mut choices[i], |k| v[k as usize], band, &mut tiny) {
            bad[i] = Some(Problem::Rescaled);
        }
        v[i] = x;
    }
    let moving = |k: u32| doc.g.depends_on_t(nodes[k as usize]);
    // A zero at one float may just be a rounded crossing. But a whole
    // piece can be exactly flat even if the written decimals used twice
    // in max(t, k) - k have independently widened bounds at the point.
    if let Look::Interior(over) = look
        && bad.iter().any(Option::is_some)
    {
        let at = |k: u32| {
            let i = k as usize;
            if let Some(r) = exact.and_then(|e| e.get(&nodes[i])) {
                r.band()
            } else if over[i] == I::point(0.0) {
                over[i]
            } else {
                band(k)
            }
        };
        for (i, ins) in tape.ssa[..n].iter().enumerate() {
            match ins.op {
                Op::Select if moving(ins.a) && picked(at(ins.a)) != choices[i] => choices[i] = BOTH,
                Op::Bin(BinOp::Div) if bad[i].is_some() && moving(ins.b) && v[ins.b as usize] == 0.0 && at(ins.b) != I::point(0.0) => bad[i] = None,
                _ => {}
            }
        }
    }
    let defer = |cond: u32| solve_number && (ctx.t_span.is_some() || matches!(look, Look::Interior(_))) && moving(cond) && !tiny.contains_key(&cond);
    let Some(problem) = first_live(tape, &choices, &bad, &lines.roots, defer) else {
        if number && spans && look == Look::All && exact.is_none() && changing {
            return switched_division(tape, ctx, Some((&choices, &over)));
        }
        return None;
    };
    match problem {
        (_, Problem::Rescaled) => Some("an underflow or overflow changes a number the solve uses. Rescale its inputs before combining them".into()),
        (i, Problem::Lost) => Some(wild_msg(v[i])),
        (i, Problem::Undefined(why)) => {
            let ins = &tape.ssa[i];
            let arg = |j: u32| match tape.ssa[j as usize].op {
                Op::Var(Var::Param(k)) => doc.params[k as usize].name.clone(),
                _ if !known[j as usize] => "…".to_owned(),
                _ => v[j as usize].to_string(),
            };
            let expr = match ins.op {
                Op::Bin(op) => {
                    let name = match op {
                        BinOp::Div => "/",
                        BinOp::Mul => "*",
                        BinOp::Add => "+",
                        BinOp::Sub => "-",
                        BinOp::Pow => "pow",
                        _ => unreachable!(),
                    };
                    format!("({name} {} {})", arg(ins.a), arg(ins.b))
                }
                Op::Un(op) => format!("({} {})", format!("{op:?}").to_lowercase(), arg(ins.a)),
                _ => unreachable!(),
            };
            Some(format!("undefined: {why} in {expr}, no verdict"))
        }
    }
}

/// The first step the values at `roots` read whose problem is `bad`'s, skipping the dead branch
/// of each decided select: an untaken branch never rejects or explains a claim.
fn first_live<T: Clone>(tape: &Tape, choices: &[u8], bad: &[Option<T>], roots: &[u32], defer: impl Fn(u32) -> bool) -> Option<(usize, T)> {
    if bad.iter().all(Option::is_none) {
        return None;
    }
    // Keep the earliest failing instruction each result must read. Even
    // when a moving switch is undecided, its condition is read, and if
    // both arms fail, it cannot choose a valid result.
    let clear = bad.len();
    let mut first: Vec<usize> = Vec::with_capacity(clear);
    for (i, ins) in tape.ssa[..clear].iter().enumerate() {
        let read = |j: u32| first[j as usize];
        let below = if let Some(branch) = tape.pick(choices, i) {
            read(ins.a).min(read(branch))
        } else if matches!(ins.op, ink_core::tape::Op::Select) && defer(ins.a) {
            let (l, r) = (read(ins.b), read(ins.c));
            if l == clear || r == clear { read(ins.a) } else { read(ins.a).min(l).min(r) }
        } else {
            let (args, n) = ins.args();
            args[..n].iter().copied().map(read).min().unwrap_or(clear)
        };
        first.push(if bad[i].is_some() { below.min(i) } else { below });
    }
    let i = roots.iter().map(|&r| first[r as usize]).min()?;
    bad.get(i)?.clone().map(|p| (i, p))
}

/// Why floats left a value claim undecided, when they did: a step of it, over the
/// params and moments asked, overflows, underflows, is undefined (0/0, inf - inf) or
/// reaches a size outside the range, or the value's own rounding does.
pub(crate) fn undecided_value(doc: &Doc, ctx: &Ctx, f: u32, bound: f64) -> Option<String> {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::interval::{bin, select, un};
    use ink_core::tape::Op;
    // An inverted or NaN span asks about no moment or value at all.
    if ctx.t_span.is_some_and(|(a, b)| !(a <= b)) || ctx.p_spans.iter().any(|s| !(s.span.0 <= s.span.1)) {
        return None;
    }
    let size = |r: I| r.lo.abs().max(r.hi.abs());
    if let Some(e) = doc.g.real_value(f) {
        let d = bin(BinOp::Sub, e.band, I::point(bound)).0;
        let far = size(e.band).max(size(d)).max(d.hi - d.lo);
        return (!(far <= 1e100) || wild(e.band.lo) || wild(e.band.hi)).then(|| format!("floats carry this value only to {:e}..{:e}, a size {RANGE}", e.band.lo, e.band.hi));
    }
    let tape = Tape::new(&doc.g, f);
    let n = tape.ssa.len();
    let (mut v, mut choices, mut bad): (Vec<Option<I>>, _, Vec<Option<String>>) = (vec![None; n], vec![ink_core::tape::BOTH; n], vec![None; n]);
    for (i, ins) in tape.ssa.iter().enumerate() {
        let (at, k) = ins.args();
        let args: Option<Vec<I>> = at[..k].iter().map(|&a| v[a as usize]).collect();
        let Some(args) = args else { continue };
        let r = match ins.op {
            Op::Const(x) => I::point(x),
            Op::Var(Var::Param(p)) => ctx.p_spans.get(p).map_or_else(|| I::point(ctx.params.get(p as usize).copied().unwrap_or(f64::NAN)), |(lo, hi)| I::new(lo, hi)),
            Op::Var(Var::T) => ctx.t_span.map_or(I::point(ctx.t), |(lo, hi)| I::new(lo, hi)),
            Op::Un(op) => un(op, args[0]),
            Op::Bin(op) => bin(op, args[0], args[1]).0,
            Op::Select => {
                let (r, c) = select(args[0], args[1], args[2]);
                choices[i] = c;
                r
            }
            Op::Tag(_) => args[0],
            _ => continue,
        };
        v[i] = Some(r);
        if matches!(ins.op, Op::Const(_) | Op::Var(_)) || !args.iter().all(|a| a.lo.is_finite() && a.hi.is_finite()) {
            continue;
        }
        // Infinite at a pole is the operator's domain, not floats overflowing: an interval
        // divisor reaching 0 may only be lost correlation, so it explains nothing.
        let pole = match ins.op {
            Op::Bin(BinOp::Div) => args[1].lo <= 0.0 && args[1].hi >= 0.0,
            Op::Bin(BinOp::Pow) | Op::Un(UnOp::Ln) => args[0].lo <= 0.0,
            Op::Un(UnOp::Tan) => true,
            _ => false,
        };
        let scales = matches!(ins.op, Op::Un(UnOp::Square | UnOp::Exp) | Op::Bin(BinOp::Mul | BinOp::Div | BinOp::Pow | BinOp::Emax));
        let apart = args.iter().all(|a| a.lo > 0.0 || a.hi < 0.0);
        let ends = [r.lo, r.hi];
        bad[i] = if pole && ends.iter().any(|e| e.is_infinite()) {
            None
        } else if r.lo == f64::NEG_INFINITY && r.hi == f64::INFINITY {
            Some(format!("a step of this value is undefined or unbounded in floats (such as an overflow both ways), {RANGE}"))
        } else if let Some(e) = ends.into_iter().find(|e| e.is_infinite()) {
            Some(format!("an overflow (a step of this value floats rounded to {e:e}) is {RANGE}"))
        } else if let Some(e) = ends.into_iter().find(|&e| (e != 0.0 && e.abs() < f64::MIN_POSITIVE) || (e == 0.0 && scales && apart)) {
            Some(format!("an underflow (a step of this value floats rounded to {e:e}) is {RANGE}"))
        } else {
            ends.into_iter().find(|&e| wild(e)).map(|e| format!("a step of this value reaches {e:e}, {RANGE}"))
        };
    }
    first_live(&tape, &choices, &bad, &[tape.ssa.len() as u32 - 1], |_| false).map(|(_, why)| why)
}

fn scaled(far: f64, finest: f64) -> Option<String> {
    if !(far <= REACH) {
        return Some(format!("a coordinate {far:e} mm from the origin is outside ink's range (about 1 nm to 1,000 km)"));
    }
    let floor = FINEST.max(RELATIVE * far);
    (finest < floor).then(|| format!("a length of {finest:e} mm, {far:e} mm from the origin, is outside ink's range (no finer than {floor:e} mm there)"))
}
