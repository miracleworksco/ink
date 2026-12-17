use super::ask::Ask;
use super::{Kind, Leaf, State};
use crate::octree::{Cell, Grid};
use crate::query::Ended;
use crate::search::{BATCH, Node, Outcome, Precision, Search, Smear, Test};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, eval_interval_grad_every};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{self, I, norm};
use ink_core::tape::{BOTH, Op, Tape};
use rayon::prelude::*;

pub(super) fn search(roots: Vec<(Node<State>, Test<State, ()>)>, grid: &Grid, ask: &Ask, h: f64, limit: usize) -> (Vec<Leaf>, usize, Option<Ended>) {
    let mut s = Search::start(roots, Precision { finest: h, splits: 0, maps: true, closing: false });
    let mut leaves = Vec::new();
    let ended = loop {
        let mut sorted = Vec::new();
        let round = s.round_by(limit, BATCH, |nodes| {
            let tests: Vec<(Test<State, ()>, Option<Leaf>)> = nodes.par_iter().map(|n| sort(n, grid, ask)).collect();
            tests
                .into_iter()
                .map(|(t, l)| {
                    sorted.extend(l);
                    t
                })
                .collect()
        });
        leaves.extend(sorted);
        match round {
            Some(Outcome::Unknown(u)) if u.ended != Ended::Finest => break Some(u.ended),
            Some(_) => break None,
            None if 8 * s.tested() >= limit && s.forecast() > limit as f64 => break Some(Ended::Limit),
            None => {}
        }
    };
    leaves.extend(s.left().map(|n| Leaf::new(cell_of(grid, n.b), Kind::Open, n.state.0.clone())));
    (leaves, s.tested(), ended)
}

fn cell_of(grid: &Grid, b: [I; 3]) -> Cell {
    Cell { i: std::array::from_fn(|k| ((b[k].lo - grid.origin[k]) / grid.h).round() as i64), size: ((b[0].hi - b[0].lo) / grid.h).round() as i64 }
}

pub(super) fn sort(n: &Node<State>, grid: &Grid, ask: &Ask) -> (Test<State, ()>, Option<Leaf>) {
    let ((tape, settles), b) = (&n.state, n.b);
    let leaf = |kind: Kind| (Test::Settled, Some(Leaf::new(cell_of(grid, b), kind, tape.clone())));
    let mut ch = vec![BOTH; tape.len()];
    let r = eval_interval(tape, &n.ctx, b, Some(&mut ch));
    if r.all_inside() || ask.material && r.hi <= 0.0 {
        return leaf(Kind::Airless);
    }
    if ask.full(r) {
        return leaf(Kind::Air);
    }
    let sub = tape.narrowed(&ch);
    if ask.material {
        // A cell including zeros may join its neighbours across a flush
        // face only if the zeros take up no volume in the cell.
        if ink_core::sign::holds_by_cuts(&sub, &n.ctx, b, &I::none_inside) && sub.zeros_thin(&eval_interval_grad_every(&sub, &n.ctx, b)) {
            return leaf(Kind::Air);
        }
    } else if let Some(k) = by_signs(&sub, &n.ctx, b) {
        return leaf(k);
    }
    if let Some(k) = slope(&sub, &n.ctx, b) {
        return leaf(k);
    }
    if *settles && ask.thin(&sub, &n.ctx, b) {
        return leaf(Kind::Thin);
    }
    let w = b[0].hi - b[0].lo;
    // Visit large material cells first. A partial search can already
    // prove a split if it has covered the gaps across the whole shape.
    (Test::Open { bound: if ask.material { -w } else { 0.0 }, smear: Smear { space: [w; 3], ..Default::default() }, state: (sub, *settles) }, None)
}

fn by_signs(tape: &Tape, ctx: &ink_core::eval::Ctx, b: [I; 3]) -> Option<Kind> {
    if ink_core::sign::holds_by_cuts(tape, ctx, b, &|r: I| r.all_inside()) {
        return Some(Kind::Airless);
    }
    ink_core::sign::holds_by_cuts(tape, ctx, b, &|r: I| r.none_inside()).then_some(Kind::Air)
}

fn slope(t: &Tape, ctx: &Ctx, b: [I; 3]) -> Option<Kind> {
    let flat = match rising(&eval_interval_grad(t, ctx, b)) {
        Some((d, true)) => return Some(Kind::Slope(d)),
        d => d.map(|d| d.0),
    };
    let every = eval_interval_grad_every(t, ctx, b);
    let (mut ways, mut rises) = (0u8, true);
    for (i, s) in terms_of(t, &every) {
        let Some((r, d)) = way(t, &every, i, s) else {
            return flat.map(Kind::Slope);
        };
        rises &= r.lo > 0.0;
        ways |= faces_of(d);
    }
    match flat {
        Some(d) if !rises || ways == 0 => Some(Kind::Slope(d)),
        _ => (ways != 0).then_some(Kind::Slope(ways)),
    }
}

fn terms_of(t: &Tape, every: &[ink_core::interval::G]) -> Vec<(usize, f64)> {
    let (mut out, mut stack) = (Vec::new(), vec![(t.ssa.len() - 1, 1.0)]);
    while let Some((i, s)) = stack.pop() {
        let ins = t.ssa[i];
        match ins.op {
            Op::Bin(BinOp::Max | BinOp::Emax) if s > 0.0 => stack.extend([(ins.a as usize, s), (ins.b as usize, s)]),
            Op::Bin(BinOp::Min) if s < 0.0 => stack.extend([(ins.a as usize, s), (ins.b as usize, s)]),
            Op::Un(UnOp::Neg) => stack.push((ins.a as usize, -s)),
            Op::Tag(_) => stack.push((ins.a as usize, s)),
            _ if (if s > 0.0 { every[i].v.hi < 0.0 } else { every[i].v.lo > 0.0 }) => {}
            _ => out.push((i, s)),
        }
    }
    out
}

fn way(t: &Tape, every: &[ink_core::interval::G], i: usize, s: f64) -> Option<(I, V3)> {
    let g = &every[i];
    let mid: V3 = std::array::from_fn(|k| s * 0.5 * (g.d[k].lo + g.d[k].hi));
    let len = norm(mid);
    let axes = (0..6).map(|w| std::array::from_fn(|k| if k == w / 2 { if w % 2 == 1 { 1.0 } else { -1.0 } } else { 0.0 }));
    let mut along: Vec<(I, V3)> = axes.chain((len.is_finite() && len > 0.0).then(|| mid.map(|x| x / len))).map(|d: V3| (falls(g, s, d), d)).filter(|x| x.0.lo >= 0.0).collect();
    let axis = |d: &V3| d.iter().filter(|&&x| x != 0.0).count() == 1;
    along.sort_by(|a, b| {
        axis(&b.1).cmp(&axis(&a.1)).then(b.0.lo.total_cmp(&a.0.lo)).then(b.0.hi.total_cmp(&a.0.hi)).then(b.1.iter().sum::<f64>().total_cmp(&a.1.iter().sum::<f64>()))
    });
    along.into_iter().find(|&(_, d)| keeps(t, every, i, s, d))
}

fn faces_of(d: V3) -> u8 {
    (0..3).filter(|&k| d[k] != 0.0).fold(0, |w, k| w | 1 << (2 * k + (d[k] > 0.0) as usize))
}

pub(super) fn whole_terms(ask: &Ask, ctx: &Ctx, b: [I; 3]) -> Option<Vec<Term>> {
    let whole = &*ask.whole;
    let mut ch = vec![BOTH; whole.len()];
    eval_interval(whole, ctx, b, Some(&mut ch));
    let (sub, ids) = ask.simplified(&ch);
    let ids = ids?;
    let every = eval_interval_grad_every(&sub, ctx, b);
    let (mut out, mut stack) = (Vec::new(), vec![(sub.len() - 1, whole.len() - 1, 1.0)]);
    while let Some((k, w, s)) = stack.pop() {
        let (ins, of) = (sub.ssa[k], whole.ssa[ids[k] as usize]);
        match ins.op {
            Op::Bin(BinOp::Max | BinOp::Emax) if s > 0.0 => stack.extend([(ins.a as usize, of.a as usize, s), (ins.b as usize, of.b as usize, s)]),
            Op::Bin(BinOp::Min) if s < 0.0 => stack.extend([(ins.a as usize, of.a as usize, s), (ins.b as usize, of.b as usize, s)]),
            Op::Un(UnOp::Neg) => stack.push((ins.a as usize, of.a as usize, -s)),
            Op::Tag(_) => stack.push((ins.a as usize, of.a as usize, s)),
            _ if (if s > 0.0 { every[k].v.hi < 0.0 } else { every[k].v.lo > 0.0 }) => {}
            _ => out.push(Term { values: [w as u32, ids[k]], neg: s < 0.0, ways: faces_of(way(&sub, &every, k, s)?.1) }),
        }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Term {
    pub(super) values: [u32; 2],
    neg: bool,
    pub(super) ways: u8,
}

impl Term {
    pub(super) fn is(&self, o: &Term) -> bool {
        self.neg == o.neg && self.values.iter().any(|v| o.values.contains(v))
    }
}

pub(super) fn falls(g: &ink_core::interval::G, s: f64, d: V3) -> I {
    (0..3).fold(I::point(0.0), |acc, k| interval::bin(BinOp::Add, acc, interval::bin(BinOp::Mul, I::point(s * d[k]), g.d[k]).0).0)
}

fn keeps(t: &Tape, every: &[ink_core::interval::G], i: usize, s: f64, d: V3) -> bool {
    let mut stack = vec![(i, s)];
    while let Some((i, s)) = stack.pop() {
        let ins = t.ssa[i];
        match ins.op {
            Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) => stack.extend([(ins.a as usize, s), (ins.b as usize, s)]),
            Op::Un(UnOp::Neg) => stack.push((ins.a as usize, -s)),
            Op::Tag(_) => stack.push((ins.a as usize, s)),
            _ => {
                let g = &every[i];
                let kept = if s > 0.0 { g.v.lo >= 0.0 } else { g.v.hi <= 0.0 };
                if kept {
                    continue;
                }
                if !(falls(g, s, d).lo >= 0.0) {
                    return false;
                }
            }
        }
    }
    true
}

/// Steepest first, then the one rising, so two cells flat along an axis do not lead into each other.
fn rising(g: &ink_core::interval::G) -> Option<(u8, bool)> {
    (0..3)
        .flat_map(|k| [(k, -1, -g.d[k].hi, -g.d[k].lo), (k, 1, g.d[k].lo, g.d[k].hi)])
        .filter(|s| s.2 >= 0.0)
        .max_by(|a, b| a.2.partial_cmp(&b.2).expect("not NaN").then(a.3.total_cmp(&b.3)).then(a.1.cmp(&b.1)))
        .map(|(k, s, lo, _)| (1 << (2 * k + (s > 0) as usize), lo > 0.0))
}
