use ink_core::V3;
use ink_core::eval::{Ctx, Inputs, MAX_INPUTS, eval_interval_every_in, eval_interval_grad_every_in, eval_interval_scope_every};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{self, G, I, add_o, add_up, mag, mul_o, mul_up, norm, sub_o, sum_up};
use ink_core::tape::{Op, Tape};

mod twin;

/// Halved first, so it cannot overflow (on an unbounded axis, a finite end, else 0); the reach is rounded
/// up as the centre may round to one end.
pub(crate) fn centre_reach(b: [I; 3]) -> (V3, V3) {
    let c: V3 = b.map(|x| {
        assert!(x.lo <= x.hi, "invalid interval: {}..{}", x.lo, x.hi);
        match (0.5 * x.lo + 0.5 * x.hi).clamp(x.lo, x.hi) {
            m if m.is_finite() => m,
            _ if x.lo.is_finite() => x.lo,
            _ if x.hi.is_finite() => x.hi,
            _ => 0.0,
        }
    });
    (c, std::array::from_fn(|k| (c[k] - b[k].lo).max(b[k].hi - c[k]).next_up()))
}

pub fn centred_lower_max(parts: &[(&Tape, f64)], ctx: &Ctx, b: [I; 3]) -> Option<f64> {
    centred_bound(parts, ctx, b, None, true, 0.0).map(|(lo, _)| lo)
}

pub fn centred_at_least(parts: &[(&Tape, f64)], ctx: &Ctx, b: [I; 3], level: f64) -> bool {
    centred_bound(parts, ctx, b, Some(level), true, 0.0).is_some_and(|(lo, _)| lo >= level)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settles {
    No,
    AtLeast,
    Covered,
}

pub fn centred_settles(tape: &Tape, ctx: &Ctx, b: [I; 3], tol: f64, bounded: bool) -> Settles {
    match centred_bound(&[(tape, 0.0)], ctx, b, Some(0.0), bounded, tol) {
        Some((lo, _)) if !ink_core::sign::inside(lo) => Settles::AtLeast,
        Some((_, true)) => Settles::Covered,
        _ => Settles::No,
    }
}

const MAX_TERMS: usize = 16;

const MAX_CHOICES: usize = 8;

/// The choices within choices looked into for one bound: a value read by many is met once by each.
const MAX_NESTED: usize = 32;

/// Counted without wrapping: 16 choices of 16 make 2^64 ways, which would wrap to none.
fn ways(members: impl IntoIterator<Item = usize>) -> Option<usize> {
    members.into_iter().try_fold(1usize, usize::checked_mul).filter(|w| (1..=MAX_CHOICES).contains(w))
}

fn centred_bound(parts: &[(&Tape, f64)], ctx: &Ctx, b: [I; 3], enough: Option<f64>, bound: bool, tol: f64) -> Option<(f64, bool)> {
    if parts.iter().any(|&(tape, _)| tape.ssa.is_empty()) {
        return None;
    }
    let plain = parts.iter().map(|&(tape, _)| max_terms(tape, &[], false, false, false, I::point(0.0), None).map(|(t, ..)| t.len())).sum::<Option<usize>>();
    if plain.is_none_or(|n| n > MAX_TERMS) {
        return None;
    }
    let (mid, hw) = centre_reach(b);
    let c = mid.map(I::point);
    // Only values are read at the centre: bit for bit the gradient run's (`eval_interval_every`).
    let at_cs: Vec<Values> = parts.iter().map(|&(tape, _)| Values::every(tape, ctx, c)).collect();
    let centre = parts.iter().zip(&at_cs).map(|(&(_, s), v)| (v[v.len() - 1].hi - s).next_up()).fold(f64::NEG_INFINITY, f64::max);
    let bound = bound && enough.is_none_or(|level| centre >= level);
    // The slope at the centre matters only where the centre is below the level: elsewhere no
    // slope (at least 0) makes the gap above it.
    let cover = tol > 0.0
        && enough.is_some_and(|level| {
            !(level - centre > 0.0) || {
                let root = |g: &Slots| interval::norm(g[g.len() - 1].d.map(interval::mag));
                let slope = parts.iter().map(|&(tape, _)| root(&Slots::every(tape, ctx, c))).fold(0.0, f64::max);
                !(level - centre > 2.0 * tol * slope)
            }
        });
    if !bound && !cover {
        return Some((f64::NEG_INFINITY, false));
    }
    let inputs = Inputs::of(parts.iter().map(|&(tape, _)| tape), ctx);
    let hu = inputs.half_widths(ctx);
    let mut evals = Vec::with_capacity(parts.len());
    for (&(tape, s), mut at_c) in parts.iter().zip(at_cs) {
        let over = Slots::every(tape, ctx, b);
        let scoped = (!inputs.is_empty()).then(|| eval_interval_scope_every(tape, ctx, &inputs, c, true));
        if let Some(sc) = &scoped {
            for (g, v) in at_c.iter_mut().zip(&sc.v) {
                *g = *v;
            }
        }
        evals.push((tape, s, at_c, over, scoped));
    }
    let n = inputs.len();
    let as_g = |t: &[Term], k: usize| -> Vec<TermBounds> {
        let (_, s, at_c, over, scoped) = &evals[k];
        t.iter()
            .map(|tm| {
                let signed = |v: I, neg: bool| if neg { I::new(-v.hi, -v.lo) } else { v };
                let term = |g: &interval::G| {
                    let (v, d) = if tm.neg { (signed(g.v, true), g.d.map(|x| signed(x, true))) } else { (g.v, g.d) };
                    interval::G { v: add_o(v, tm.shift), d, l: g.l, s2: None, m: interval::NO_GRAM }
                };
                // At the centre only the value is read.
                let at = |v: I| interval::G { v: add_o(signed(v, tm.neg), tm.shift), d: [I::point(0.0); 3], l: 0.0, s2: None, m: interval::NO_GRAM };
                let inputs = scoped.as_ref().filter(|sc| tm.by.is_some() && !sc.d.is_empty()).map(|sc| {
                    let (mut m, mut r) = (add_o(signed(sc.m[tm.i], tm.neg), I::point(-s)), [I::point(0.0); MAX_INPUTS]);
                    for (j, r) in r.iter_mut().enumerate().take(n) {
                        *r = signed(sc.rate(tm.i, n, j), tm.neg);
                    }
                    for &(k, neg) in tm.by.as_ref().map_or(&[][..], |b| b.as_slice()) {
                        m = add_o(m, signed(sc.m[k as usize], neg));
                        for (j, r) in r.iter_mut().enumerate().take(n) {
                            *r = add_o(*r, signed(sc.rate(k as usize, n, j), neg));
                        }
                    }
                    Box::new((m, r))
                });
                TermBounds { at_c: at(at_c[tm.i]), over: term(&over[tm.i]), inputs, same: Same::of(k, tm) }
            })
            .collect()
    };
    let collect = |flat: bool, choose: bool| {
        let (mut terms, mut choices, mut split) = (Vec::new(), Vec::new(), Vec::new());
        for (k, (tape, s, _, over, _)) in evals.iter().enumerate() {
            let (t, c, sp) = max_terms(tape, over, flat, choose, !inputs.is_empty(), I::point(-s), enough)?;
            terms.extend(as_g(&t, k));
            choices.extend(c.into_iter().map(|alts| alts.into_iter().map(|a| as_g(&a, k)).collect::<Vec<_>>()));
            split.extend(as_g(&sp, k));
        }
        let largest = terms.len() + choices.iter().map(|a: &Vec<Vec<_>>| a.iter().map(Vec::len).max().unwrap_or(0)).sum::<usize>();
        (largest <= MAX_TERMS && ways(choices.iter().map(Vec::len)).is_some()).then_some((terms, choices, split))
    };
    let (terms, choices, split) = collect(true, true).or_else(|| collect(true, false)).or_else(|| collect(false, false))?;
    if terms.is_empty() && choices.is_empty() {
        return None;
    }
    // Whether a corner's distance was asked by its faces.
    let rounded = enough.is_some_and(f64::is_finite) && !choices.is_empty() && evals.iter().any(|(tape, ..)| tape.ssa.iter().any(|x| matches!(x.op, Op::Bin(BinOp::Emax))));
    let level = enough.unwrap_or(0.0);
    let enough = enough.unwrap_or(f64::INFINITY);
    let twins: std::cell::RefCell<Vec<twin::Twin>> = std::cell::RefCell::new(evals.iter().map(|(tape, _, at_c, over, _)| twin::Twin::new(tape, at_c, over, mid, hw)).collect());
    // Two faces on one surface, the material of each on its own side of it, however curved: max(u + r, s - v) is at
    // least half of u - v + r + s.
    let faces = |a: &TermBounds, c: &TermBounds| -> f64 {
        let (x, y) = (&a.same, &c.same);
        let across = |s: f64| (0..3).map(|k| a.over.d[k].mid() + s * c.over.d[k].mid()).map(|d| d * d).sum::<f64>();
        // Elsewhere the slopes tell all there is to know: only where this may help is it asked.
        let facing = across(1.0) < 0.1 * across(-1.0) && add_o(a.at_c.v, c.at_c.v).hi >= -2.0 * tol;
        if x.part != y.part || x.neg == y.neg || !facing {
            return f64::NEG_INFINITY;
        }
        let (u, v) = if y.neg { (x.i, y.i) } else { (y.i, x.i) };
        let apart = twins.borrow_mut()[x.part].apart(u, v);
        let half = 0.5 * add_o(apart, add_o(x.shift, y.shift)).lo;
        if half.is_nan() { f64::NEG_INFINITY } else { half.next_down() }
    };
    // The least a weighed sum of a way's values comes to: they are all of one part, or it is not told.
    let together = |of: &[(&Same, f64)]| -> f64 {
        let part = of[0].0.part;
        if of.iter().any(|(x, _)| x.part != part) {
            return f64::NEG_INFINITY;
        }
        twins.borrow_mut()[part].sum_lower(of.iter().map(|&(x, w)| (x.i, if x.neg { -w } else { w }, mul_o(I::point(w), x.shift))))
    };
    // Of two round faces whose slopes cancel, what each curves by does too.
    let bent = |a: &TermBounds, c: &TermBounds| -> f64 {
        if a.at_c.v.hi.max(c.at_c.v.hi) + 2.0 * tol < level {
            return f64::NEG_INFINITY;
        }
        let l = pair_weight(&a.over, &c.over);
        let rest = 1.0 - l;
        let left = (0..3).map(|k| (l * a.over.d[k].mid() + rest * c.over.d[k].mid()).abs()).fold(0.0, f64::max);
        // Only where they do is the sum worth telling.
        if left < 0.25 * l.min(rest) && l > 0.0 && l < 1.0 { together(&[(&a.same, 1.0 - rest), (&c.same, rest)]) } else { f64::NEG_INFINITY }
    };
    let pairs = |t: &[TermBounds]| {
        let mut best = f64::NEG_INFINITY;
        for (k, a) in t.iter().enumerate() {
            best = best.max(term_lower(a.at_c, a.over, hw));
            // What was split into terms is a term as well: a hole cut by the very thread it takes is one term of it.
            for x in &split {
                best = best.max(a.same.opposed(&x.same));
                if best < enough {
                    best = best.max(faces(a, x));
                }
            }
            for b in &t[k + 1..] {
                if best >= enough {
                    return best;
                }
                best = best.max(a.same.opposed(&b.same));
                best = best.max(max_lower_centred_paired(a.at_c, b.at_c, a.over, b.over, hw));
                if best < enough {
                    best = best.max(faces(a, b));
                }
                if best < enough && cover {
                    best = best.max(bent(a, b));
                }
                // On an unbounded axis, independent rounding of a common slope cannot show opposite faces cancel.
                let (x, y) = (&a.same, &b.same);
                if best < enough
                    && hw.contains(&f64::INFINITY)
                    && x.part != y.part
                    && x.neg != y.neg
                    && x.opposite_shifts(y) > best
                    && parts[x.part].0.axes_read(x.i) != 0
                    && parts[x.part].0.cone(x.i).same(&parts[y.part].0.cone(y.i))
                {
                    best = best.max(x.opposite_shifts(y));
                }
                if let (Some(x), Some(y)) = (&a.inputs, &b.inputs) {
                    best = best.max(max_lower_centred_inputs((x.0, &x.1[..n]), (y.0, &y.1[..n]), &a.over, &b.over, hw, &hu[..n]));
                }
            }
        }
        best
    };
    // max(T, min(u, v)) = min(max(T, u), max(T, v)): the least over every way through the choices.
    let mut worst = if bound { f64::INFINITY } else { f64::NEG_INFINITY };
    // The ways not shown empty here.
    let mut open: Vec<Vec<TermBounds>> = Vec::new();
    let mut hopeless = false;
    for w in 0..ways(choices.iter().map(Vec::len))? {
        let mut t = terms.clone();
        let mut rest = w;
        for c in &choices {
            t.extend_from_slice(&c[rest % c.len()]);
            rest /= c.len();
        }
        if bound {
            let mut least = pairs(&t);
            if least < enough && centre_at(&t) >= level {
                least = trios(&t, hw, &together).iter().map(|x| x.lower).fold(least, f64::max);
            }
            worst = worst.min(least);
            if least >= enough || enough.is_infinite() {
                continue;
            }
        }
        // A sum of values weighed is no more than the largest is at the centre: where that is too far under the level, no step of
        // `tol` leads out.
        if !cover || centre_at(&t) + tol * steepest(&t) < level {
            hopeless = true;
            break;
        }
        open.push(t);
    }
    if rounded && worst < level {
        // Under it a corner is at most sqrt(2) further than its faces are.
        worst = sub_o(I::point(level), mul_o(I::point(std::f64::consts::SQRT_2.next_up()), sub_o(I::point(level), I::point(worst)))).lo;
    }
    if worst >= enough || !cover || hopeless {
        // A condition may have shown it: that is enough, and no bound past it.
        return Some((worst.min(enough), false));
    }
    let under: Vec<Vec<f64>> = open
        .iter()
        .map(|t| {
            // Where the whole way is under the level, no value of it is by more than this.
            let mut under = vec![f64::INFINITY; t.len()];
            let mut say = |k: usize, w: f64, lower: f64| {
                let by = ((level - lower).next_up().max(0.0) / w).next_up();
                if by < under[k] {
                    under[k] = by;
                }
            };
            for (k, a) in t.iter().enumerate() {
                for (n, c) in t[k + 1..].iter().enumerate() {
                    if let Some((lower, l)) = facing(a, c, &faces, &bent, hw) {
                        say(k, l, lower);
                        say(k + 1 + n, 1.0 - l, lower);
                    }
                }
                for c in &split {
                    if let Some((lower, l)) = facing(a, c, &faces, &bent, hw) {
                        say(k, l, lower);
                    }
                }
            }
            for x in trios(t, hw, &together) {
                x.of.iter().for_each(|&(k, w)| say(k, w, x.lower));
            }
            under
        })
        .collect();
    let covers = !open.is_empty() && steps_out(&open, &under, terms.len(), b.map(|x| (0.5 * (x.hi - x.lo)).next_down()), tol);
    Some((worst, covers))
}

/// `eval_interval_grad_every`'s values in a buffer the thread keeps: a search
/// bounds a box by them twice a part, and each is a tape long.
struct Slots(Vec<interval::G>);

thread_local! {
    static SLOTS: std::cell::RefCell<Vec<Vec<interval::G>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `eval_interval_every`'s values, over a buffer the thread keeps likewise.
struct Values(Vec<I>);

thread_local! {
    static VALUES: std::cell::RefCell<Vec<Vec<I>>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Values {
    fn every(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Values {
        let mut s = VALUES.with(|p| p.borrow_mut().pop()).unwrap_or_default();
        s.clear();
        eval_interval_every_in(tape, ctx, b, &mut s);
        Values(s)
    }
}

impl std::ops::Deref for Values {
    type Target = [I];
    fn deref(&self) -> &[I] {
        &self.0
    }
}

impl std::ops::DerefMut for Values {
    fn deref_mut(&mut self) -> &mut [I] {
        &mut self.0
    }
}

impl Drop for Values {
    fn drop(&mut self) {
        let s = std::mem::take(&mut self.0);
        if s.capacity() * size_of::<I>() <= 4 << 20 {
            _ = VALUES.try_with(|p| p.try_borrow_mut().map(|mut p| (p.len() < 8).then(|| p.push(s))));
        }
    }
}

impl Slots {
    fn every(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Slots {
        let mut s = SLOTS.with(|p| p.borrow_mut().pop()).unwrap_or_default();
        // Emptied, so filled afresh as a new one would be.
        s.clear();
        eval_interval_grad_every_in(tape, ctx, b, &mut s);
        Slots(s)
    }
}

impl std::ops::Deref for Slots {
    type Target = [interval::G];
    fn deref(&self) -> &[interval::G] {
        &self.0
    }
}

impl std::ops::DerefMut for Slots {
    fn deref_mut(&mut self) -> &mut [interval::G] {
        &mut self.0
    }
}

impl Drop for Slots {
    fn drop(&mut self) {
        let s = std::mem::take(&mut self.0);
        if s.capacity() * size_of::<interval::G>() <= 4 << 20 {
            _ = SLOTS.try_with(|p| p.try_borrow_mut().map(|mut p| (p.len() < 8).then(|| p.push(s))));
        }
    }
}

/// The most any of a way's values is at the box's centre.
fn centre_at(t: &[TermBounds]) -> f64 {
    t.iter().map(|t| t.at_c.v.hi).fold(f64::NEG_INFINITY, f64::max)
}

/// The most any of them can climb in a step along each axis at once.
fn steepest(t: &[TermBounds]) -> f64 {
    t.iter().map(|t| sum_up(t.over.d.into_iter().map(mag))).fold(0.0, f64::max)
}

/// What the larger of a and c is at least all over the box, and the weight of a (the rest is c's) at which their sum says so.
fn facing(a: &TermBounds, c: &TermBounds, faces: &dyn Fn(&TermBounds, &TermBounds) -> f64, bent: &dyn Fn(&TermBounds, &TermBounds) -> f64, hw: [f64; 3]) -> Option<(f64, f64)> {
    let exact = a.same.opposed(&c.same);
    let (lower, l) = match exact > f64::NEG_INFINITY {
        true => (exact, 0.5),
        false => {
            let (sloped, l) = max_lower_centred_paired_weighted(a.at_c, c.at_c, a.over, c.over, hw);
            let alike = faces(a, c);
            if alike > sloped { (alike, 0.5) } else { (sloped.max(bent(a, c)), l) }
        }
    };
    (l > 0.0 && l < 1.0 && lower.is_finite()).then_some((lower, l))
}

/// Whether from every point of the box some point within `tol`, and within the box, is in none of the ways: each has a value over the
/// level there. Along a line on which a value climbs, a way that holds a point has it under the level by no more than `under`, and has
/// it over the level from that far over its slope on: the way holds no more of the line than that. Ways left by one value (the first
/// `shared` are every way's) hold no more together than the most one does; ways left by several, no more than all of them add up to. The
/// line is along an axis or midway between them; which will do depends on the ends of the box a point is nearer.
fn steps_out(open: &[Vec<TermBounds>], under: &[Vec<f64>], shared: usize, half: [f64; 3], tol: f64) -> bool {
    let far = |v: [i8; 3]| -> f64 {
        let steps = |t: &[TermBounds], under: &[f64]| -> Vec<f64> {
            let step = |(t, &by): (&TermBounds, &f64)| {
                let climb = (0..3).fold(I::point(0.0), |s, k| match v[k] {
                    0 => s,
                    1 => add_o(s, t.over.d[k]),
                    _ => sub_o(s, t.over.d[k]),
                });
                if climb.lo > 0.0 && by.is_finite() { (by / climb.lo).next_up() } else { f64::INFINITY }
            };
            t.iter().zip(under).map(step).collect()
        };
        let steps: Vec<Vec<f64>> = open.iter().zip(under).map(|(t, by)| steps(t, by)).collect();
        let by_one = (0..shared).map(|k| steps.iter().map(|s| s[k]).fold(0.0, f64::max)).fold(f64::INFINITY, f64::min);
        let mut each: Vec<(&Same, f64)> = Vec::new();
        for (t, steps) in open.iter().zip(&steps) {
            let Some((k, &step)) = steps.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)) else { return f64::INFINITY };
            match each.iter_mut().find(|(x, _)| x.is(&t[k].same)) {
                Some((_, most)) => *most = most.max(step),
                None => each.push((&t[k].same, step)),
            }
        }
        by_one.min(sum_up(each.into_iter().map(|(_, step)| step)))
    };
    let does = |v: [i8; 3]| {
        let of = v.iter().filter(|&&x| x != 0).count() as f64;
        let most = (0..3).filter(|&k| v[k] != 0).map(|k| half[k]).fold((tol / of.sqrt().next_up()).next_down(), f64::min);
        far(v) <= most
    };
    // Along one axis, both ways: most boxes on a face.
    let axis = |k: usize, x: i8| -> [i8; 3] { std::array::from_fn(|i| if i == k { x } else { 0 }) };
    let straight: [[bool; 2]; 3] = std::array::from_fn(|k| [does(axis(k, 1)), does(axis(k, -1))]);
    if straight.iter().any(|s| s[0] && s[1]) {
        return true;
    }
    (0..8usize).all(|corner| {
        let to = |k: usize| if corner >> k & 1 == 0 { 1 } else { -1 };
        (0..3).any(|k| straight[k][corner >> k & 1])
            || (1..8usize).filter(|on| on.count_ones() > 1).any(|on| does(std::array::from_fn(|k| if on >> k & 1 == 1 { to(k) } else { 0 })))
    })
}

/// Three of a way's values, by their places in it, weighed so that they cannot all be under `lower` anywhere in the box.
struct Trio {
    of: [(usize, f64); 3],
    lower: f64,
}

/// The values nearest to being the largest that are weighed by threes.
const NEAREST: usize = 6;

/// Three faces that meet along an edge, no two of them facing one another: at a corner a slanted side makes with a flat one, or
/// where a face ends on its mate. Weighed so that their slopes cancel, their sum tells what no two of them do.
fn trios(t: &[TermBounds], hw: [f64; 3], together: &dyn Fn(&[(&Same, f64)]) -> f64) -> Vec<Trio> {
    let mut near: Vec<usize> = (0..t.len()).filter(|&k| t[k].over.v.hi.is_finite() && t[k].over.d.iter().all(|d| d.is_finite())).collect();
    near.sort_by(|&a, &b| t[b].at_c.v.lo.total_cmp(&t[a].at_c.v.lo));
    near.truncate(NEAREST);
    let n = near.len();
    let mut out = Vec::new();
    for i in 0..n {
        for j in i + 1..n {
            for k in j + 1..n {
                let of = [near[i], near[j], near[k]];
                out.extend(weighed(of.map(|k| &t[k]), hw, together).map(|(w, lower)| Trio { of: [(of[0], w[0]), (of[1], w[1]), (of[2], w[2])], lower }));
            }
        }
    }
    out
}

/// The weights whose sum of three values changes least over the box, and what that sum is at least: the largest of the three is no
/// less.
fn weighed(t: [&TermBounds; 3], hw: [f64; 3], together: &dyn Fn(&[(&Same, f64)]) -> f64) -> Option<([f64; 3], f64)> {
    let g = t.map(|t| -> V3 { std::array::from_fn(|k| t.over.d[k].mid() * hw[k]) });
    let dot = |a: V3, b: V3| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
    let less = |a: V3, b: V3| -> V3 { std::array::from_fn(|k| a[k] - b[k]) };
    let (e, f) = (less(g[0], g[2]), less(g[1], g[2]));
    let (ee, ff, ef, eg, fg) = (dot(e, e), dot(f, f), dot(e, f), dot(e, g[2]), dot(f, g[2]));
    let det = ee * ff - ef * ef;
    // Two alike, or three in a line: two of them say as much.
    if !(det > 1e-12 * ee * ff) {
        return None;
    }
    let (u, v) = ((ef * fg - ff * eg) / det, (ef * eg - ee * fg) / det);
    let w = [u, v, 1.0 - u - v];
    if !w.iter().all(|&w| w > 1e-9) {
        return None;
    }
    let sum = |of: &dyn Fn(usize) -> I| (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(I::point(w[k]), of(k))));
    let change = sum_up((0..3).map(|k| match mag(sum(&|i| t[i].over.d[k])) {
        0.0 => 0.0,
        s => mul_up(s, hw[k]),
    }));
    let mut least = sub_o(sum(&|i| t[i].at_c.v), I::point(change)).lo;
    // Round faces: what each curves by goes with its slope, and is gone from the sum as the slopes are.
    if least < 0.0 {
        least = least.max(together(&[(&t[0].same, w[0]), (&t[1].same, w[1]), (&t[2].same, w[2])]));
    }
    // The weights come to 1 but for a rounding.
    let all = sum(&|_| I::point(1.0));
    let lower = (least / if least >= 0.0 { all.hi } else { all.lo }).next_down();
    lower.is_finite().then_some((w, lower))
}

#[derive(Clone)]
struct TermBounds {
    at_c: interval::G,
    over: interval::G,
    inputs: Option<Box<(I, [I; MAX_INPUTS])>>,
    same: Same,
}

#[derive(Clone, Copy)]
struct Same {
    part: usize,
    i: usize,
    neg: bool,
    shift: I,
}

impl Same {
    fn of(part: usize, tm: &Term) -> Same {
        Same { part, i: tm.i, neg: tm.neg, shift: tm.shift }
    }

    fn is(&self, o: &Same) -> bool {
        (self.part, self.i, self.neg, self.shift.lo, self.shift.hi) == (o.part, o.i, o.neg, o.shift.lo, o.shift.hi)
    }

    fn opposed(&self, o: &Same) -> f64 {
        if !(self.part == o.part && self.i == o.i && self.neg != o.neg) {
            return f64::NEG_INFINITY;
        }
        self.opposite_shifts(o)
    }

    fn opposite_shifts(&self, o: &Same) -> f64 {
        // Halving is exact but for a subnormal sum.
        let (sum, half) = (add_o(self.shift, o.shift).lo, 0.5 * add_o(self.shift, o.shift).lo);
        if 2.0 * half == sum { half } else { half.next_down() }
    }
}

const SHIFTS: usize = 4;

#[derive(Clone, Copy)]
struct Term {
    i: usize,
    neg: bool,
    shift: I,
    by: Option<Shifts>,
}

#[derive(Clone, Copy)]
struct Shifts {
    at: [(u32, bool); SHIFTS],
    n: u8,
}

impl Shifts {
    const NONE: Shifts = Shifts { at: [(0, false); SHIFTS], n: 0 };

    fn with(mut self, x: (u32, bool)) -> Option<Shifts> {
        let n = self.n as usize;
        (n < SHIFTS).then(|| {
            self.at[n] = x;
            self.n += 1;
            self
        })
    }

    fn as_slice(&self) -> &[(u32, bool)] {
        &self.at[..self.n as usize]
    }
}

impl Term {
    fn then(&self, i: usize, neg: bool, shift: I, add: Option<(u32, bool)>) -> Term {
        let by = match add {
            None => self.by,
            Some(x) => self.by.and_then(|b| b.with(x)),
        };
        Term { i, neg, shift, by }
    }
}

type Terms = (Vec<Term>, Vec<Vec<Vec<Term>>>, Vec<Term>);

fn max_terms(tape: &Tape, over: &[interval::G], flat: bool, choose: bool, by: bool, shift: I, enough: Option<f64>) -> Option<Terms> {
    let Some(root) = tape.ssa.len().checked_sub(1) else { return Some((Vec::new(), Vec::new(), Vec::new())) };
    let (mut choices, mut split) = (Vec::new(), Vec::new());
    let start = Term { i: root, neg: false, shift, by: by.then_some(Shifts::NONE) };
    let terms = terms_from(tape, over, flat, start, choose.then_some(&mut choices), &mut split, enough, &mut { MAX_NESTED })?;
    Some((terms, choices, split))
}

fn terms_from(
    tape: &Tape,
    over: &[interval::G],
    flat: bool,
    start: Term,
    mut choices: Option<&mut Vec<Vec<Vec<Term>>>>,
    split: &mut Vec<Term>,
    enough: Option<f64>,
    nested: &mut usize,
) -> Option<Vec<Term>> {
    let ssa = &tape.ssa;
    let untag = |mut j: usize| {
        while let Op::Tag(_) = ssa[j].op {
            j = ssa[j].a as usize;
        }
        j
    };
    // max(T, s - e) where e is a corner's distance, at most sqrt(2) times its further face's: over `enough` where each face is by
    // so much less.
    let rounds = |op: Op, neg: bool| flat && neg && matches!(op, Op::Bin(BinOp::Emax));
    let level = |j: usize| over[j].l == 0.0 && over[j].d.iter().all(|x| x.lo == 0.0 && x.hi == 0.0);
    let signed = |v: I, neg: bool| if neg { I::new(-v.hi, -v.lo) } else { v };
    let splits = |op: Op, neg: bool| match op {
        Op::Bin(BinOp::Max | BinOp::Emax) => !neg,
        Op::Bin(BinOp::Min) => neg && flat,
        _ => false,
    };
    let chooses = |op: Op, neg: bool| {
        flat && match op {
            Op::Bin(BinOp::Min) => !neg,
            Op::Bin(BinOp::Max) => neg,
            _ => false,
        }
    };
    let mut terms = Vec::new();
    let mut stack = vec![start];
    while let Some(tm) = stack.pop() {
        let (i, neg, s) = (tm.i, tm.neg, tm.shift);
        let ins = &ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) => stack.push(tm.then(a, neg, s, None)),
            op if splits(op, neg) => {
                split.push(tm);
                stack.extend([tm.then(a, neg, s, None), tm.then(b, neg, s, None)]);
            }
            Op::Un(UnOp::Neg) if flat => stack.push(tm.then(a, !neg, s, None)),
            Op::Bin(BinOp::Add) if flat && level(b) => stack.push(tm.then(a, neg, add_o(s, signed(over[b].v, neg)), Some((b as u32, neg)))),
            Op::Bin(BinOp::Add) if flat && level(a) => stack.push(tm.then(b, neg, add_o(s, signed(over[a].v, neg)), Some((a as u32, neg)))),
            Op::Bin(BinOp::Sub) if flat && level(b) => stack.push(tm.then(a, neg, sub_o(s, signed(over[b].v, neg)), Some((b as u32, !neg)))),
            Op::Bin(BinOp::Sub) if flat && level(a) => stack.push(tm.then(b, !neg, add_o(s, signed(over[a].v, neg)), Some((a as u32, neg)))),
            Op::Lipschitz => {
                terms.push(tm);
                let a = untag(a);
                if matches!(ssa[a].op, Op::Lipschitz) || splits(ssa[a].op, neg) {
                    stack.push(tm.then(a, neg, s, None));
                }
            }
            op if chooses(op, neg) && choices.is_some() => {
                let (mut members, mut more) = (Vec::new(), vec![a, b]);
                while let Some(j) = more.pop() {
                    let j = untag(j);
                    if matches!((ssa[j].op, op), (Op::Bin(x), Op::Bin(y)) if x == y) {
                        more.extend([ssa[j].a as usize, ssa[j].b as usize]);
                    } else {
                        members.push(j);
                        if members.len() > MAX_TERMS {
                            return None;
                        }
                    }
                }
                // One that is enough by itself is settled whatever else holds: it is no way left to ask.
                let settled = |t: &Term| enough.is_some_and(|enough| !over.is_empty() && add_o(signed(over[t.i].v, t.neg), t.shift).lo >= enough);
                let mut alts: Vec<Vec<Term>> =
                    members.into_iter().map(|m| each_way(tape, over, tm.then(m, neg, s, None), enough, nested)).collect::<Option<Vec<_>>>()?.into_iter().flatten().collect();
                let last = alts.last().cloned();
                alts.retain(|t| !t.iter().any(settled));
                if alts.is_empty() {
                    alts.extend(last);
                }
                let choices = choices.as_deref_mut().expect("checked");
                choices.push(alts);
                ways(choices.iter().map(Vec::len))?;
            }
            op if rounds(op, neg) && choices.is_some() && enough.is_some_and(f64::is_finite) => {
                let enough = enough.expect("checked");
                let room = sub_o(s, I::point(enough)).lo;
                let room = if room > 0.0 { (room * std::f64::consts::FRAC_1_SQRT_2).next_down().next_down() } else { room };
                let shift = I::point(add_o(I::point(enough), I::point(room)).lo);
                let face = |j: usize| terms_from(tape, over, flat, Term { i: j, neg, shift, by: None }, None, &mut Vec::new(), None, &mut 0);
                let choices = choices.as_deref_mut().expect("checked");
                choices.push(vec![face(a)?, face(b)?]);
                ways(choices.iter().map(Vec::len))?;
            }
            // Under 0 the one, over 0 the other: where the one is asked the condition is under 0, so a condition over 0
            // says as much as a value over what is enough.
            Op::Select if flat && choices.is_some() => {
                let side = |not: bool, value: usize| -> Option<Vec<Term>> {
                    let mut t = terms_from(tape, over, flat, tm.then(value, neg, s, None), None, &mut Vec::new(), enough, &mut 0)?;
                    t.extend(enough.map(|enough| Term { i: a, neg: not, shift: I::point(enough.next_down()), by: None }));
                    Some(t)
                };
                let choices = choices.as_deref_mut().expect("checked");
                choices.push(vec![side(false, b)?, side(true, ins.c as usize)?]);
                ways(choices.iter().map(Vec::len))?;
            }
            _ => terms.push(tm),
        }
        if terms.len() > MAX_TERMS {
            return None;
        }
    }
    Some(terms)
}

/// Every way through the choices within `start`, each by all its terms; it whole, where they are too many.
fn each_way(tape: &Tape, over: &[interval::G], start: Term, enough: Option<f64>, nested: &mut usize) -> Option<Vec<Vec<Term>>> {
    let mut choices = Vec::new();
    let into = nested.checked_sub(1).and_then(|left| {
        *nested = left;
        terms_from(tape, over, true, start, Some(&mut choices), &mut Vec::new(), enough, nested)
    });
    let Some(terms) = into else {
        return Some(vec![terms_from(tape, over, true, start, None, &mut Vec::new(), enough, &mut 0)?]);
    };
    let mut out = vec![terms];
    for alts in choices {
        out = out.into_iter().flat_map(|t| alts.iter().map(move |a| t.iter().chain(a).cloned().collect::<Vec<_>>()).collect::<Vec<_>>()).collect();
    }
    Some(out)
}

/// max(a, b) >= l a + (1 - l) b for any l in [0, 1], bounded to first order by the mean value theorem.
pub fn max_lower_centred_paired(ac: G, bc: G, a: G, b: G, hw: [f64; 3]) -> f64 {
    max_lower_centred_paired_weighted(ac, bc, a, b, hw).0
}

pub fn max_lower_centred_paired_weighted(ac: G, bc: G, a: G, b: G, hw: [f64; 3]) -> (f64, f64) {
    let l = pair_weight(&a, &b);
    let v = pair_lower(ac, bc, a, b, hw, l);
    (if v.is_nan() { f64::NEG_INFINITY } else { v }, 1.0 - (1.0 - l))
}

pub fn max_lower_centred_inputs(am: (I, &[I]), bm: (I, &[I]), a: &G, b: &G, hw: [f64; 3], hu: &[f64]) -> f64 {
    let l = pair_weight(a, b);
    // Weights that sum to exactly 1: 1 - (1 - l) is exact (Sterbenz).
    let m = 1.0 - l;
    let (li, mi) = (I::point(1.0 - m), I::point(m));
    let comb = |x: I, y: I| add_o(mul_o(li, x), mul_o(mi, y));
    let space = sum_up((0..3).map(|k| spread(mag(comb(a.d[k], b.d[k])), hw[k])));
    let inputs = sum_up((0..hu.len()).map(|j| spread(mag(comb(am.1[j], bm.1[j])), hu[j])));
    let v = (comb(am.0, bm.0).lo - add_up(space, inputs)).next_down();
    if v.is_nan() { f64::NEG_INFINITY } else { v }
}

/// Halved before the sum and divided by the largest, so 1e308 slopes give a finite weight.
fn pair_weight(a: &G, b: &G) -> f64 {
    let mid = |g: &G| g.d.map(|x| x.mid());
    let (ga, gb) = (mid(a), mid(b));
    let s = ga.iter().chain(&gb).fold(0.0f64, |m, v| m.max(v.abs()));
    if !(s > 0.0 && s.is_finite()) {
        return 0.5;
    }
    let (ga, gb) = (ga.map(|v| v / s), gb.map(|v| v / s));
    let diff: [f64; 3] = std::array::from_fn(|k| ga[k] - gb[k]);
    let dd: f64 = diff.iter().map(|x| x * x).sum();
    if dd > 0.0 { (-(0..3).map(|k| diff[k] * gb[k]).sum::<f64>() / dd).clamp(0.0, 1.0) } else { 0.5 }
}

fn pair_lower(ac: G, bc: G, a: G, b: G, hw: [f64; 3], l: f64) -> f64 {
    // Weights that sum to exactly 1: 1 - (1 - l) is exact (Sterbenz).
    let m = 1.0 - l;
    let (li, mi) = (I::point(1.0 - m), I::point(m));
    let comb = |x: I, y: I| add_o(mul_o(li, x), mul_o(mi, y));
    let spread = sum_up((0..3).map(|k| spread(mag(comb(a.d[k], b.d[k])), hw[k])));
    (comb(ac.v, bc.v).lo - spread).next_down()
}

fn spread(slope: f64, half: f64) -> f64 {
    if slope == 0.0 { 0.0 } else { mul_up(slope, half) }
}

pub fn term_lower(ac: G, a: G, hw: [f64; 3]) -> f64 {
    let by_partials = sum_up((0..3).map(|k| spread(mag(a.d[k]), hw[k])));
    let by_scalar = spread(a.l, norm(hw));
    let v = (ac.v.lo - by_partials.min(by_scalar)).next_down();
    if v.is_nan() { f64::NEG_INFINITY } else { v }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::eval::ParamSpans;
    use ink_core::graph::{Graph, Var, bin_f64, un_f64};
    use ink_core::interval::NO_GRAM;

    #[test]
    fn every_kept_value_of_a_fork_bounds_both_sides() {
        let mut cases = Vec::new();
        for jump in [0, 1] {
            let mut g = Graph::new();
            let (p, m1) = (g.var(Var::Param(0)), g.constant(-1.0));
            let a = if jump == 0 { g.bin(BinOp::Atan2, p, m1) } else { g.un(UnOp::Floor, p) };
            let s = g.un(UnOp::Sin, a);
            let f = g.bin(BinOp::Max, a, s);
            cases.push(Tape::new(&g, f));
        }
        let mut g = Graph::new();
        let (p, m1, half, x) = (g.var(Var::Param(0)), g.constant(-1.0), g.constant(0.5), g.var(Var::X));
        let a = g.bin(BinOp::Atan2, p, m1);
        let h = g.bin(BinOp::Mul, half, a);
        let s = g.un(UnOp::Sin, h);
        let f = g.bin(BinOp::Max, s, x);
        cases.push(Tape::new(&g, f));
        let ctx = Ctx { p_spans: ParamSpans::new([(0, (-0.1, 0.1))]), ..Ctx::new(0.0, vec![0.0]) };
        let inputs = Inputs { t: false, params: vec![0] };
        let b = [I::point(-5.0); 3];
        for tape in &cases {
            let sc = eval_interval_scope_every(tape, &ctx, &inputs, b, false);
            let lower = centred_lower_max(&[(tape, 0.0)], &ctx, b).unwrap_or(f64::NEG_INFINITY);
            for k in 0..=20 {
                let p = -0.1 + 0.01 * k as f64;
                let mut v = vec![0.0f64; tape.ssa.len()];
                for (n, ins) in tape.ssa.iter().enumerate() {
                    v[n] = match ins.op {
                        Op::Const(c) => c,
                        Op::Var(Var::Param(_)) => p,
                        Op::Var(_) => -5.0,
                        Op::Un(op) => un_f64(op, v[ins.a as usize]),
                        Op::Bin(op) => bin_f64(op, v[ins.a as usize], v[ins.b as usize]),
                        _ => unreachable!(),
                    };
                }
                for (n, &x) in v.iter().enumerate() {
                    assert!(sc.v[n].contains(x), "value {n} ({:?}) at p {p} = {x} outside {:?}", tape.ssa[n].op, sc.v[n]);
                }
                assert!(lower <= v[v.len() - 1], "centred lower {lower} above the field {} at p {p}", v[v.len() - 1]);
            }
        }
    }

    /// Shapes made at random of flat and round faces that all pass near one point, cut, joined and with their corners rounded: where
    /// a box about it is settled, no point of it is inside; where it is covered, every point inside has one that is not within
    /// the tolerance, along an axis or midway between them.
    #[test]
    fn a_box_settled_or_covered_is_so_at_every_point_of_it() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut roll = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let ways: Vec<V3> = (0..27).filter(|&k| k != 13).map(|k| [k % 3, k / 3 % 3, k / 9].map(|x| f64::from(x) - 1.0)).collect();
        let (mut settled, mut covered) = (0, 0);
        for case in 0..40_000 {
            let mut g = Graph::new();
            let axes = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
            let sum = |g: &mut Graph, of: V3, at: f64| {
                let parts = [0, 1, 2].map(|k| {
                    let c = g.constant(of[k]);
                    g.bin(BinOp::Mul, axes[k], c)
                });
                let (xy, c) = (g.bin(BinOp::Add, parts[0], parts[1]), g.constant(at));
                let xyz = g.bin(BinOp::Add, xy, parts[2]);
                g.bin(BinOp::Add, xyz, c)
            };
            let slip = [0.0, 0.0, 1e-7, 1e-3, 0.02];
            let (size, tol) = (0.01 * 30f64.powf(roll()), 0.001 * 20f64.powf(roll()));
            let mut faces = Vec::new();
            // Every other shape has two to five slabs side by side, none much thicker than the tolerance: a way out of one may lead
            // into the next.
            let slabs = if case % 2 == 0 { 0 } else { 2 + (roll() * 4.0) as usize };
            let (turn, tilt) = ((roll() * 8.0).floor() * std::f64::consts::FRAC_PI_4, (roll() * 3.0).floor() * std::f64::consts::FRAC_PI_4);
            let across = [turn.cos() * tilt.cos(), turn.sin() * tilt.cos(), tilt.sin()];
            let mut from = -3.0 * tol * roll();
            let mut row = None;
            for _ in 0..slabs {
                let to = from + tol * (0.2 + roll());
                let (low, high) = (sum(&mut g, across.map(|x| -x), from), sum(&mut g, across, -to));
                let slab = g.bin(BinOp::Max, low, high);
                row = Some(row.map_or(slab, |r| g.bin(BinOp::Min, r, slab)));
                from = to - tol * 0.3 * roll();
            }
            faces.extend(row);
            for _ in 0..if slabs > 0 { 1 + (roll() * 2.0) as usize } else { 3 + (roll() * 4.0) as usize } {
                let off = slip[(roll() * 5.0) as usize] * (2.0 * roll() - 1.0);
                // Few directions, so faces come to lie on and against each other.
                let turn = (roll() * 8.0).floor() * std::f64::consts::FRAC_PI_4;
                let (s, c) = turn.sin_cos();
                let f = match (roll() * 4.0) as usize {
                    0 => sum(&mut g, [0.0, 0.0, 1.0], off),
                    1 => sum(&mut g, [s, 0.0, c], off),
                    2 => sum(&mut g, [0.6 * c, 0.6 * s, 0.8], off),
                    _ => {
                        // A cylinder about z through the origin.
                        let r = 3.0;
                        let (x, y) = (sum(&mut g, [1.0, 0.0, 0.0], r * c), sum(&mut g, [0.0, 1.0, 0.0], r * s));
                        let (xx, yy) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
                        let rr = g.bin(BinOp::Add, xx, yy);
                        let (q, back) = (g.un(UnOp::Sqrt, rr), g.constant(r + off));
                        g.bin(BinOp::Sub, q, back)
                    }
                };
                faces.push(if roll() < 0.5 { g.un(UnOp::Neg, f) } else { f });
            }
            while faces.len() > 1 {
                let (a, b) = (faces.remove((roll() * faces.len() as f64) as usize), faces.pop().expect("one left"));
                let op = [BinOp::Max, BinOp::Max, BinOp::Min, BinOp::Emax][(roll() * 4.0) as usize];
                let f = g.bin(op, a, b);
                let f = if roll() < 0.25 {
                    let by = g.constant(0.02 * (2.0 * roll() - 1.0));
                    g.bin(BinOp::Add, f, by)
                } else {
                    f
                };
                faces.push(if roll() < 0.25 { g.un(UnOp::Neg, f) } else { f });
            }
            let tape = Tape::new(&g, faces[0]);
            let ctx = Ctx::new(0.0, Vec::new());
            let size = if slabs > 0 { tol * (0.2 + 4.0 * roll()) } else { size };
            let at: V3 = std::array::from_fn(|_| size * (roll() - 0.5));
            let b = at.map(|x| I::new(x - 0.5 * size, x + 0.5 * size));
            let said = centred_settles(&tape, &ctx, b, tol, roll() < 0.7);
            if said == Settles::No {
                continue;
            }
            let value = |p: V3| ink_core::eval::eval_point(&tape, &ctx, p);
            for _ in 0..40 {
                let p: V3 = std::array::from_fn(|k| b[k].lo + size * if roll() < 0.3 { roll().round() } else { roll() });
                if value(p) >= -1e-12 {
                    continue;
                }
                assert!(said == Settles::Covered, "case {case}: settled, but {p:?} is {} in", value(p));
                let out = ways.iter().any(|w| {
                    let n = w.iter().map(|x| x * x).sum::<f64>().sqrt();
                    let along = |k: f64| value(std::array::from_fn(|i| p[i] + w[i] * tol / n * k));
                    // The highest of 32 steps, then the top beside it: where two meet, a point alone is out.
                    let top = (1..=32).map(|k| f64::from(k) / 32.0).max_by(|&a, &b| along(a).total_cmp(&along(b))).expect("32 steps");
                    let (mut lo, mut hi) = ((top - 1.0 / 32.0).max(0.0), (top + 1.0 / 32.0).min(1.0));
                    along(top) >= -1e-12 || {
                        for _ in 0..60 {
                            let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
                            if along(a) < along(b) { lo = a } else { hi = b }
                        }
                        along(lo).max(along(hi)) >= -1e-9
                    }
                });
                assert!(out, "case {case}: covered, but nothing near {p:?} ({} in) is out", value(p));
            }
            if said == Settles::Covered { covered += 1 } else { settled += 1 }
        }
        assert!(settled > 1000 && covered > 1000, "{settled} settled, {covered} covered");
    }

    #[test]
    fn opposite_flat_faces_bound_their_max_over_unbounded_boxes() {
        let z = |s: f64| G { v: I::ENTIRE, d: [I::point(0.0), I::point(0.0), I::point(s)], l: 1.0, s2: None, m: NO_GRAM };
        let at = |v: f64, g: G| G { v: I::point(v), ..g };
        let hw = [f64::INFINITY; 3];
        let (a, b) = (z(1.0), z(-1.0));
        let lo = max_lower_centred_paired(at(-1.0, a), at(1.04, b), a, b, hw);
        assert!(lo > 0.0199 && lo <= 0.5 * 1.04 - 0.5, "{lo}");
        let b2 = z(-1.0 - f64::EPSILON);
        assert_eq!(max_lower_centred_paired(at(-1.0, a), at(1.04, b2), a, b2, hw), f64::NEG_INFINITY);
        let w = G { d: [I::point(0.0), I::point(0.0), I::new(0.9, 1.0)], ..a };
        assert_eq!(max_lower_centred_paired(at(-1.0, w), at(1.04, b), w, b, hw), f64::NEG_INFINITY);
        assert_eq!(term_lower(at(1.0, a), a, hw), f64::NEG_INFINITY);
        let flat = z(0.0);
        assert_eq!(term_lower(at(1.0, flat), G { l: 0.0, ..flat }, hw), 1.0f64.next_down());
    }

    #[test]
    fn pair_bounds_hold_their_strength_at_the_ends_of_the_range() {
        let z = |s: f64| G { v: I::ENTIRE, d: [I::point(0.0), I::point(0.0), I::point(s)], l: s.abs(), s2: None, m: NO_GRAM };
        let at = |v: f64, g: G| G { v: I::point(v), ..g };
        for (s, t) in [(1e308, -1e308), (1.5e308, -1e308), (5e-324, -5e-324), (1e-300, -3e-300)] {
            let (a, b) = (z(s), z(t));
            assert!((0.0..=1.0).contains(&pair_weight(&a, &b)));
            let lo = max_lower_centred_paired(at(1.0, a), at(1.0, b), a, b, [1.0; 3]);
            let want = if s == -t { 1.0f64.next_down() } else { f64::NEG_INFINITY };
            assert!(lo >= want && lo < 1.0, "{s}, {t}: {lo}");
        }
        assert_eq!(pair_weight(&z(1e308), &z(-1e308)), 0.5);
        assert_eq!(I::new(1e308, 1.5e308).mid(), 1.25e308);
        assert_eq!(I::new(5e-324, 5e-324).mid(), 5e-324);
    }
}
