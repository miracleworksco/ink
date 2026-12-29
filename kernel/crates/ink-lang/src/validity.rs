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
    use ink_core::interval::{bin, select, un};
    use ink_core::tape::Op;
    if let Some(r) = doc.exact_value(nodes[at], &ctx.params) {
        return r.n < 0;
    }
    let mut v: Vec<I> = Vec::with_capacity(at + 1);
    for (i, ins) in tape.ssa[..=at].iter().enumerate() {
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
    v[at].hi < 0.0
}

/// Why one of the numbers `fields` that a solve works by has no result at the moment of `ctx`, or whenever it is asked over
/// a span: the solve would read it as 0. One too small for a float is 0 to it.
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
    use ink_core::graph::{UnOp, undefined_bin_over, undefined_un_over};
    use ink_core::tape::{FIRST, Op, SECOND};
    let every = Lines::of(doc, fields);
    if let Some(why) = lost_in(doc, &every, &Ctx { t_span: Some(span), ..ctx.clone() }, Look::Undefined) {
        return Err(why);
    }
    // The fields whose bounds over a piece of the span cannot say that each has a result all over it.
    let unsure = |lines: &Lines, (a, b): (f64, f64)| -> Vec<u32> {
        let tape = &lines.tape;
        let over = ink_core::eval::eval_interval_by_rates(tape, &Ctx { t_span: Some((a, b)), ..Ctx::new(a, ctx.params.clone()) }, [I::ENTIRE; 3]);
        let ends = |i: u32| [over[i as usize].lo, over[i as usize].hi];
        let open = |ins: &ink_core::tape::Ins| match ins.op {
            Op::Un(UnOp::Sqrt) => ends(ins.a)[0].is_nan() || ends(ins.a)[0] < 0.0,
            Op::Un(op) => undefined_un_over(op, ends(ins.a)).is_some(),
            Op::Bin(op) => undefined_bin_over(op, ends(ins.a), ends(ins.b)).is_some(),
            _ => false,
        };
        let mut reads_open: Vec<bool> = Vec::with_capacity(tape.ssa.len());
        for ins in &tape.ssa[..lines.nodes.len()] {
            let (args, n) = ins.args();
            let read = |k: u32| reads_open[k as usize];
            let below = match ins.op {
                Op::Select => match picked(over[ins.a as usize]) {
                    FIRST => read(ins.a) || read(ins.b),
                    SECOND => read(ins.a) || read(ins.c),
                    _ => args[..n].iter().any(|&k| read(k)),
                },
                _ => args[..n].iter().any(|&k| read(k)),
            };
            reads_open.push(below || open(ins));
        }
        lines.roots.iter().filter(|&&r| reads_open[r as usize]).map(|&r| lines.nodes[r as usize]).collect()
    };
    let mut left = unsure(&every, span);
    left.retain(|&f| doc.g.depends_on_t(f));
    if left.is_empty() {
        return Ok(left);
    }
    // Halved where they cannot, and looked at once in each piece, at no moment a model would name: a piece without a
    // result for a while is met, and a moment is not.
    const LOOKS: usize = 256;
    const FINEST: f64 = 1.0 / 4096.0;
    let lines = Lines::of(doc, &left);
    let mut pieces = std::collections::VecDeque::from([span]);
    for _ in 0..LOOKS {
        let Some((a, b)) = pieces.pop_front() else { break };
        if unsure(&lines, (a, b)).is_empty() {
            continue;
        }
        if let Some(why) = lost_in(doc, &lines, &Ctx::new(a + 0.618_033_988_749_894_9 * (b - a), ctx.params.clone()), Look::Undefined) {
            return Err(why);
        }
        if b - a > FINEST * (span.1 - span.0) {
            let middle = a + 0.5 * (b - a);
            pieces.extend([(a, middle), (middle, b)]);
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
enum Look {
    All,
    /// The roots of negatives alone.
    Roots,
    /// All but a value floats round away.
    Undefined,
}

fn lost_in(doc: &Doc, lines: &Lines, ctx: &Ctx, look: Look) -> Option<String> {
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

fn check_arithmetic(doc: &Doc, lines: &Lines, ctx: &Ctx, look: Look, exact: Option<&std::collections::HashMap<u32, ink_core::exact::Ratio>>) -> Option<String> {
    let (tape, nodes) = (&lines.tape, &lines.nodes[..]);
    use ink_core::graph::{BinOp, UnOp, bin_f64, lost, un_f64};
    use ink_core::tape::{BOTH, FIRST, Op, SECOND};
    #[derive(Clone, Copy)]
    enum Problem {
        Lost,
        Undefined(&'static str),
    }
    let spans = ctx.t_span.is_some() || !ctx.p_spans.is_empty();
    let over = std::cell::LazyCell::new(|| ink_core::eval::eval_interval_by_rates(tape, ctx, [I::ENTIRE; 3]));
    let n = nodes.len();
    let number = !doc.g.depends_on_spatial(nodes[n - 1]);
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
        } else if look != Look::Undefined && !matches!(ins.op, Op::Const(_) | Op::Var(_)) && lost(x, &args, scales) {
            bad[i] = Some(Problem::Lost);
        }
        v[i] = x;
    }
    let Some(problem) = first_live(tape, &choices, &bad, &lines.roots) else {
        if number && spans && look == Look::All && exact.is_none() && changing {
            return switched_division(tape, ctx, Some((&choices, &over)));
        }
        return None;
    };
    match problem {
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
fn first_live<T: Clone>(tape: &Tape, choices: &[u8], bad: &[Option<T>], roots: &[u32]) -> Option<(usize, T)> {
    if bad.iter().all(Option::is_none) {
        return None;
    }
    // Tape::live simplifies a decided select to its chosen branch. Validation
    // must also check the condition: underflow can change which branch wins.
    let mut live = vec![false; tape.ssa.len()];
    roots.iter().for_each(|&r| live[r as usize] = true);
    for (i, ins) in tape.ssa.iter().enumerate().rev() {
        if !live[i] {
            continue;
        }
        if let Some(branch) = tape.pick(choices, i) {
            live[ins.a as usize] = true;
            live[branch as usize] = true;
        } else {
            let (args, n) = ins.args();
            for &a in &args[..n] {
                live[a as usize] = true;
            }
        }
    }
    bad.iter().zip(live).enumerate().find_map(|(i, (b, l))| b.clone().filter(|_| l).map(|b| (i, b)))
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
    first_live(&tape, &choices, &bad, &[tape.ssa.len() as u32 - 1]).map(|(_, why)| why)
}

fn scaled(far: f64, finest: f64) -> Option<String> {
    if !(far <= REACH) {
        return Some(format!("a coordinate {far:e} mm from the origin is outside ink's range (about 1 nm to 1,000 km)"));
    }
    let floor = FINEST.max(RELATIVE * far);
    (finest < floor).then(|| format!("a length of {finest:e} mm, {far:e} mm from the origin, is outside ink's range (no finer than {floor:e} mm there)"))
}
