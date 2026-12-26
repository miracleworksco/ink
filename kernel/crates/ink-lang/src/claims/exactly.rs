//! Compare at the bounds of the written numbers. Collect affine terms first, so repeated
//! reads of the same parameter cancel. Beyond sums, a bound can prove a claim, but only
//! a bound attained at a single consistent assignment can refute one.

use super::*;
use ink_core::exact::{Exact, Fraction, Ratio};
use ink_core::graph::{BinOp, Node, NodeId, UnOp};
use ink_core::interval;
use std::collections::{BTreeMap, HashMap};

/// What a sum ranges over: param k, or t.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Over {
    Param(u32),
    T,
}

#[derive(Clone)]
struct Sum {
    fixed: Ratio,
    each: BTreeMap<Over, Ratio>,
}

const NONE: Ratio = Ratio { n: 0, d: 1 };

impl Sum {
    fn of(fixed: Ratio) -> Sum {
        Sum { fixed, each: BTreeMap::new() }
    }

    fn times(&self, k: Ratio) -> Option<Sum> {
        let each = self.each.iter().map(|(&o, &r)| Some((o, r.times(k)?))).collect::<Option<BTreeMap<_, _>>>()?;
        Some(Sum { fixed: self.fixed.times(k)?, each: each.into_iter().filter(|(_, r)| r.n != 0).collect() })
    }

    fn plus(&self, o: &Sum) -> Option<Sum> {
        let mut out = Sum { fixed: self.fixed.plus(o.fixed)?, each: self.each.clone() };
        for (&k, &r) in &o.each {
            let sum = out.each.get(&k).map_or(Some(r), |a| a.plus(r))?;
            if sum.n == 0 {
                out.each.remove(&k)
            } else {
                out.each.insert(k, sum)
            };
        }
        Some(out)
    }

    fn fraction(&self) -> Option<Ratio> {
        self.each.is_empty().then_some(self.fixed)
    }
}

#[derive(Clone)]
struct End {
    value: Exact,
    wide: Option<Fraction>,
    // true chooses the upper input end. None means this is a bound only.
    at: Option<BTreeMap<Over, bool>>,
}

type Bounds = [End; 2];

impl End {
    fn small(r: Ratio) -> Self {
        Self { value: Exact::of(r), wide: None, at: Some(BTreeMap::new()) }
    }

    fn fraction(&self) -> Option<Fraction> {
        self.value.ratio.map(Fraction::from).or_else(|| self.wide.clone())
    }

    fn order(&self, other: &Self) -> Option<std::cmp::Ordering> {
        if let Some((a, b)) = self.value.ratio.zip(other.value.ratio) {
            Some(a.order(b))
        } else if let Some((a, b)) = self.fraction().zip(other.fraction()) {
            Some(a.cmp(&b))
        } else if self.value.band.hi < other.value.band.lo {
            Some(std::cmp::Ordering::Less)
        } else if self.value.band.lo > other.value.band.hi {
            Some(std::cmp::Ordering::Greater)
        } else {
            None
        }
    }

    fn both(&self, other: &Self, op: BinOp) -> Option<Self> {
        let value = self
            .value
            .ratio
            .zip(other.value.ratio)
            .and_then(|(a, b)| a.bin(op, b))
            .map_or_else(|| Exact { ratio: None, band: interval::bin(op, self.value.band, other.value.band).0 }, Exact::of);
        if !value.band.is_finite() {
            return None;
        }
        let at = self.at.clone().zip(other.at.as_ref()).and_then(|(mut a, b)| {
            for (&k, &v) in b {
                if a.insert(k, v).is_some_and(|old| old != v) {
                    return None;
                }
            }
            Some(a)
        });
        let wide = if value.ratio.is_none() { self.fraction().zip(other.fraction()).and_then(|(a, b)| a.bin(op, &b)) } else { None };
        Some(Self { value, at, wide })
    }
}

fn unary(op: UnOp, [a, b]: &Bounds) -> Option<Bounds> {
    let apply = |e: &End| {
        let value = e.value.ratio.and_then(|r| r.un(op)).map_or_else(|| Exact { ratio: None, band: interval::un(op, e.value.band) }, Exact::of);
        let wide = if value.ratio.is_none() { e.fraction().and_then(|a| a.un(op)) } else { None };
        End { value, wide, at: e.at.clone() }
    };
    let (mut low, mut high) = (apply(a), apply(b));
    if !low.value.band.is_finite() || !high.value.band.is_finite() {
        return None;
    }
    if matches!(op, UnOp::Abs | UnOp::Square) {
        if low.order(&high)?.is_gt() {
            std::mem::swap(&mut low, &mut high);
        }
        if a.value.band.lo < 0.0 && b.value.band.hi > 0.0 {
            low = End { at: None, ..End::small(NONE) };
        }
    } else if op != UnOp::Floor {
        // Endpoints suffice for a monotone function. Across a turning point
        // or a pole leave the ordinary interval search in charge.
        let whole = interval::hull(a.value.band, b.value.band);
        let [slope] = interval::d_un(op, whole, interval::un(op, whole), [I::point(1.0)])?;
        if slope.hi <= 0.0 {
            std::mem::swap(&mut low, &mut high);
        } else if slope.lo < 0.0 {
            return None;
        }
    }
    Some([low, high])
}

fn binary(op: BinOp, a: &Bounds, b: &Bounds) -> Option<Bounds> {
    use BinOp::*;
    match op {
        Div if b[0].value.band.lo <= 0.0 && b[1].value.band.hi >= 0.0 => return None,
        Pow if b[0].value == b[1].value
            && let Some(Ratio { n: power @ 1..=64, d: 1 }) = b[0].value.ratio =>
        {
            let abs;
            let a = if power % 2 == 0 {
                abs = unary(UnOp::Abs, a)?;
                &abs
            } else {
                a
            };
            return Some([a[0].both(&b[0], op)?, a[1].both(&b[1], op)?]);
        }
        Add => return Some([a[0].both(&b[0], op)?, a[1].both(&b[1], op)?]),
        Sub => return Some([a[0].both(&b[1], op)?, a[1].both(&b[0], op)?]),
        Mul | Div if b[0].value == b[1].value && b[0].value.ratio.is_some() => {
            let i = usize::from(b[0].value.band.hi < 0.0);
            return Some([a[i].both(&b[0], op)?, a[1 - i].both(&b[1], op)?]);
        }
        Mul if a[0].value == a[1].value && a[0].value.ratio.is_some() => return binary(op, b, a),
        Mul | Div | Min | Max => {}
        _ => return None,
    }
    let mut low = a[0].both(&b[0], op)?;
    let mut high = low.clone();
    for (x, y) in [(&a[0], &b[1]), (&a[1], &b[0]), (&a[1], &b[1])] {
        let e = x.both(y, op)?;
        if e.order(&low)?.is_lt() || e.value == low.value && e.wide == low.wide && low.at.is_none() {
            low = e.clone();
        }
        if e.order(&high)?.is_gt() || e.value == high.value && e.wide == high.wide && high.at.is_none() {
            high = e;
        }
    }
    Some([low, high])
}

struct Reader<'a> {
    v: &'a ModelView,
    /// The motion asked over, if one is.
    span: Option<(f64, f64)>,
    /// What nothing it ranges over moves, as written.
    fixed: HashMap<NodeId, Ratio>,
    made: HashMap<NodeId, Option<Sum>>,
}

impl Reader<'_> {
    fn sum(&mut self, n: NodeId) -> Option<Sum> {
        let (g, spans) = (&self.v.doc.g, &self.v.ctx.p_spans);
        for m in g.reachable(&[n]) {
            if self.made.contains_key(&m) {
                continue;
            }
            let get = |a: NodeId| self.made.get(&a).and_then(Option::as_ref);
            let over = |o: Over| Sum { fixed: NONE, each: BTreeMap::from([(o, Ratio { n: 1, d: 1 })]) };
            let sum = match g.nodes[m as usize] {
                _ if let Some(&r) = self.fixed.get(&m) => Some(Sum::of(r)),
                Node::Var(Var::Param(k))
                    if self.v.doc.param_decimal.contains_key(&(k as usize))
                        || Some(k) == self.v.t_param
                        || spans.is_derived(k)
                        || self.v.doc.solved_params.contains(&(k as usize)) =>
                {
                    None
                }
                Node::Var(Var::Param(k)) if spans.get(k).is_some() => Some(over(Over::Param(k))),
                Node::Var(Var::T) if self.span.is_some() => Some(over(Over::T)),
                Node::Tag(_, a) | Node::Real(a) | Node::Deriv(a, ..) => get(a).cloned(),
                Node::Un(UnOp::Neg, a) => get(a).and_then(|a| a.times(Ratio { n: -1, d: 1 })),
                Node::Bin(BinOp::Add, a, b) => get(a).zip(get(b)).and_then(|(a, b)| a.plus(b)),
                Node::Bin(BinOp::Sub, a, b) => get(a).zip(get(b)).and_then(|(a, b)| a.plus(&b.times(Ratio { n: -1, d: 1 })?)),
                Node::Bin(BinOp::Mul, a, b) => get(a).zip(get(b)).and_then(|(a, b)| match (a.fraction(), b.fraction()) {
                    (Some(k), _) => b.times(k),
                    (_, Some(k)) => a.times(k),
                    _ => None,
                }),
                Node::Bin(BinOp::Div, a, b) => get(a).zip(get(b)).and_then(|(a, b)| a.times(Ratio { n: 1, d: 1 }.over(b.fraction().filter(|k| k.n != 0)?)?)),
                _ => None,
            };
            self.made.insert(m, sum);
        }
        self.made.get(&n).cloned().flatten()
    }

    fn end(&self, sum: &Sum, high: bool) -> Option<End> {
        let (mut value, mut at) = (sum.fixed, BTreeMap::new());
        for (&o, &k) in &sum.each {
            let ends = match o {
                Over::Param(k) => {
                    let span = self.v.ctx.p_spans.get(k)?;
                    self.v.doc.written_ends(k as usize, self.v.ctx.params[k as usize], span)?
                }
                Over::T => {
                    let span = self.span?;
                    (self.v.doc.written_t(span.0)?, self.v.doc.written_t(span.1)?)
                }
            };
            if ends.0.order(ends.1).is_gt() {
                return None;
            }
            let upper = (k.n > 0) == high;
            value = value.plus(k.times(if upper { ends.1 } else { ends.0 })?)?;
            at.insert(o, upper);
        }
        Some(End { at: Some(at), ..End::small(value) })
    }

    fn decimal_param(&self, k: u32) -> Option<Bounds> {
        let i = k as usize;
        let (bits, q) = self.v.doc.param_decimal.get(&i)?;
        let x = self.v.ctx.params[i];
        if *bits != x.to_bits() || self.v.ctx.p_spans.is_derived(k) || self.v.doc.solved_params.contains(&i) || self.v.t_param == Some(k) {
            return None;
        }
        let band = I::new(x.next_down().next_down().next_down(), x.next_up().next_up().next_up());
        let mut number = End { value: Exact { ratio: None, band }, wide: Some((**q).clone()), at: Some(BTreeMap::new()) };
        if let Some(span) = self.v.ctx.p_spans.get(k) {
            if self.v.doc.params[i].band(x) != Some(span) {
                return None;
            }
            let &(lo, hi) = self.v.doc.tol_exact.get(&i)?;
            let mut side = |upper, delta| {
                number.at = Some(BTreeMap::from([(Over::Param(k), upper)]));
                number.both(&End::small(delta), BinOp::Add)
            };
            Some([side(false, lo)?, side(true, hi)?])
        } else {
            Some([number.clone(), number])
        }
    }

    fn bounds(&self, f: NodeId) -> Option<Bounds> {
        let g = &self.v.doc.g;
        let mut bounds = HashMap::new();
        for n in g.reachable(&[f]) {
            let get = |k| bounds.get(&k);
            let range = match g.nodes[n as usize] {
                _ if let Some(Some(s)) = self.made.get(&n) => self.end(s, false).zip(self.end(s, true)).map(|(a, b)| [a, b]),
                Node::Const(_) => g.stands_for(n).map(|value| std::array::from_fn(|_| End { value, wide: g.decimal(n).cloned(), at: Some(BTreeMap::new()) })),
                Node::Var(Var::Param(k)) => self.decimal_param(k),
                Node::Tag(_, a) | Node::Real(a) | Node::Deriv(a, ..) => get(a).cloned(),
                Node::Un(op, a) => get(a).and_then(|a| unary(op, a)),
                Node::Bin(op, a, b) => get(a).zip(get(b)).and_then(|(a, b)| binary(op, a, b)),
                _ => None,
            };
            if let Some(range) = range {
                bounds.insert(n, range);
            }
        }
        bounds.remove(&f)
    }
}

pub(super) fn point(v: &ModelView, f: NodeId, a: Option<Ratio>, cmp: Cmp, limit: Result<NodeId, f64>, b: Option<Ratio>) -> Option<Status> {
    if let Some((a, b)) = a.zip(b) {
        return Some(if holds(cmp, a.order(b)) { Status::Holds } else { Status::Fails });
    }
    match exactly(v, f, cmp, limit, None)? {
        Decision::Holds => Some(Status::Holds),
        Decision::Fails(..) => Some(Status::Fails),
        Decision::OnLimit => None,
    }
}

fn holds(cmp: Cmp, order: std::cmp::Ordering) -> bool {
    match cmp {
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => !order.is_lt(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => !order.is_gt(),
    }
}

pub(super) enum Decision {
    Holds,
    Fails(At, f64),
    OnLimit,
}

pub(super) fn exactly(v: &ModelView, f: NodeId, cmp: Cmp, limit: Result<NodeId, f64>, span: Option<(f64, f64)>) -> Option<Decision> {
    let roots: Vec<NodeId> = std::iter::once(f).chain(limit.ok()).collect();
    let moment = if span.is_none() { v.doc.written_t(v.ctx.t) } else { None };
    let fixed = v.doc.exact_nodes(&v.doc.g.reachable(&roots), &v.ctx.params, &[], moment, |n| v.doc.g.stands_for(n), |k| Some(k) == v.t_param || v.ctx.p_spans.get(k).is_some());
    let mut r = Reader { v, span, fixed, made: HashMap::new() };
    let bound = match limit {
        Ok(n) => r.sum(n),
        Err(x) => Some(Sum::of(Ratio::of_f64(x)?)),
    };
    let high = matches!(cmp, Cmp::Lt | Cmp::Le);
    let sum = r.sum(f);
    let (end, target, gap) = if let Some(b) = bound.as_ref().filter(|b| !b.each.is_empty()) {
        let gap = sum?.plus(&b.times(Ratio { n: -1, d: 1 })?)?;
        (r.end(&gap, high)?, End::small(NONE), true)
    } else {
        let end = match sum {
            Some(s) => r.end(&s, high)?,
            None => r.bounds(f)?[high as usize].clone(),
        };
        let target = match bound {
            Some(b) => End::small(b.fraction()?),
            None => {
                let [lo, hi] = r.bounds(limit.ok()?)?;
                if lo.value != hi.value || lo.wide != hi.wide || !lo.at.as_ref()?.is_empty() {
                    return None;
                }
                lo
            }
        };
        (end, target, false)
    };
    // More digits must not bypass Ink's numeric range. A fraction can even
    // cancel two products whose floating enclosures are much too large.
    if end.wide.is_some() && crate::validity::undecided_value(&v.doc, &v.ctx, f, target.value.band.mid()).is_some() {
        return None;
    }
    match end.order(&target) {
        Some(order) if holds(cmp, order) => return Some(Decision::Holds),
        Some(_) => {}
        None => {
            let difference = interval::sub_o(end.value.band, target.value.band);
            if cmp.holds_on(difference, 0.0) {
                return Some(Decision::Holds);
            }
            if !cmp.fails_on(difference, 0.0) {
                return end.at.is_some().then_some(Decision::OnLimit);
            }
        }
    }
    let mut at = At::of(&v.ctx);
    for (o, upper) in end.at? {
        let pick = |(lo, hi)| if upper { hi } else { lo };
        match o {
            Over::T => at.t = pick(span?),
            Over::Param(k) => at.params.iter_mut().find(|p| p.0 == k)?.1 = pick(v.ctx.p_spans.get(k)?),
        }
    }
    let value = match end.value.ratio {
        Some(r) if !gap => r.n as f64 / r.d as f64,
        _ => float_at(v, f, &at),
    };
    Some(Decision::Fails(at, value))
}
