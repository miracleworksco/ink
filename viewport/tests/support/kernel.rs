//! Independent oracle for bound and march tests: evaluates formulas through
//! `ink-core` directly rather than the viewport's own evaluator (`Changing::at`).
#![allow(dead_code)]
use ink_core::graph::{BinOp, UnOp, bin_f64, un_f64};
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::grids::Grid;

/// Op 5 on (same order as `ink_core::graph::UnOp`).
pub const UN: [UnOp; 10] = [UnOp::Neg, UnOp::Abs, UnOp::Sqrt, UnOp::Square, UnOp::Exp, UnOp::Ln, UnOp::Sin, UnOp::Cos, UnOp::Tan, UnOp::Floor];
/// Op 15 on (same order as `ink_core::graph::BinOp`).
pub const BIN: [BinOp; 9] = [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div, BinOp::Min, BinOp::Max, BinOp::Atan2, BinOp::Pow, BinOp::Emax];

/// Every step of `code` at `t` and `p`, evaluated by `ink-core`.
pub fn steps(code: &[Step], grids: &[Grid], t: f64, p: [f64; 3]) -> Vec<f64> {
    let mut v: Vec<f64> = Vec::with_capacity(code.len());
    for s in code {
        let x = {
            let r = |i: u32| v[i as usize];
            match s.op {
                0 => s.v,
                1..=3 => p[s.op as usize - 1],
                4 => t,
                5..=14 => un_f64(UN[s.op as usize - 5], r(s.a)),
                15..=23 => bin_f64(BIN[s.op as usize - 15], r(s.a), r(s.b)),
                24 => {
                    if r(s.a) < 0.0 {
                        r(s.b)
                    } else {
                        r(s.c)
                    }
                }
                25 => {
                    let w = s.v as u64;
                    grids[(w / 8) as usize].component([r(s.a), r(s.b), r(s.c)], (w % 8) as u32)
                }
                op => panic!("no step {op}"),
            }
        };
        v.push(x);
    }
    v
}

/// Evaluate `f`'s original (unfolded) steps at `t` and `p` via `ink-core`.
pub fn at(f: &Changing, t: f64, p: [f64; 3]) -> f64 {
    *steps(&f.given(), &f.grids, t, p).last().unwrap()
}

/// Every step of `f`'s original (unfolded) steps at `t` and `p` via `ink-core`.
pub fn values(f: &Changing, t: f64, p: [f64; 3]) -> Vec<f64> {
    steps(&f.given(), &f.grids, t, p)
}

/// Lower `code` (no grid step) into a kernel `Graph` and return its root.
pub fn graph(code: &[Step]) -> (ink_core::graph::Graph, ink_core::graph::NodeId) {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let mut ids = Vec::with_capacity(code.len());
    for s in code {
        let id = match s.op {
            0 => g.constant(s.v),
            1 => g.var(Var::X),
            2 => g.var(Var::Y),
            3 => g.var(Var::Z),
            4 => g.var(Var::T),
            5..=14 => g.un(UN[s.op as usize - 5], ids[s.a as usize]),
            15..=23 => g.bin(BIN[s.op as usize - 15], ids[s.a as usize], ids[s.b as usize]),
            24 => g.select(ids[s.a as usize], ids[s.b as usize], ids[s.c as usize]),
            op => panic!("no graph for step {op}"),
        };
        ids.push(id);
    }
    let root = *ids.last().unwrap();
    (g, root)
}

/// Evaluate `code` (no grid step) at `t` and `p` through `ink-core`'s `Tape` + `eval_point`.
pub fn eval_point(code: &[Step], t: f64, p: [f64; 3]) -> f64 {
    let (g, root) = graph(code);
    let tape = ink_core::tape::Tape::new(&g, root);
    ink_core::eval::eval_point(&tape, &ink_core::eval::Ctx::new(t, vec![]), p)
}
