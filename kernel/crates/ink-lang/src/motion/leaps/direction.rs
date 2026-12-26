//! A direction between two moving points can look undefined when both
//! coordinates share a long sum. Keep the common time through the subtraction.
//! If this cannot show continuity, leave the full search to check the placement.
use ink_core::{
    graph::{BinOp, Graph, UnOp, Var},
    interval::{self, I, add_o as add, div_o as div, mul_o as mul, sub_o as sub, un},
    tape::{Ins, Op, Tape},
};

const ZERO: I = I { lo: 0., hi: 0. };
const UNIT: I = I { lo: -1., hi: 1. };

// a + b u + c u² + d u³, for one u in [-1,1] shared by every entry.
// d includes the remainder and may depend on u.
type Series = [I; 4];

fn flat(v: I) -> Series {
    [v, ZERO, ZERO, ZERO]
}

fn range([a, b, c, d]: Series) -> I {
    add(a, mul(UNIT, add(b, mul(UNIT, add(c, mul(UNIT, d))))))
}

fn product(a: Series, b: Series) -> Series {
    let mut p = [ZERO; 4];
    for (i, x) in a.into_iter().enumerate() {
        for (j, y) in b.into_iter().enumerate() {
            if x == ZERO || y == ZERO {
                continue;
            }
            let term = mul(x, y);
            // Every positive power of u is in UNIT.
            let k = (i + j).min(3);
            p[k] = add(p[k], if i + j > 3 { mul(term, UNIT) } else { term });
        }
    }
    p
}

fn trig(op: UnOp, mut delta: Series) -> Series {
    let centre = std::mem::replace(&mut delta[0], ZERO);
    let f = un(op, centre);
    let slope = if op == UnOp::Sin { un(UnOp::Cos, centre) } else { -un(UnOp::Sin, centre) };
    // Taylor about the constant term. Either third derivative is in UNIT.
    let mut p = flat(div(UNIT, I::point(6.)));
    for c in [div(-f, I::point(2.)), slope, f] {
        p = product(delta, p);
        p[0] = c;
    }
    p
}

// At the negative x axis atan2 can change by one turn. Follow every use
// through sine or cosine, optionally converting to degrees and back. Keep
// the resulting component unscaled (at most a product of two unit entries)
// so even the last bits of the conversion cannot be magnified.
#[derive(Clone, Copy, PartialEq)]
enum Seam {
    None,
    Angle,
    Degrees,
    Converted,
    Component,
    Product,
}

/// None for operations that subdivision cannot help.
fn piece(code: &[Ins], outputs: &[usize], span: (f64, f64), values: &mut [(Series, Seam)]) -> Option<bool> {
    use Seam::{Angle, Component, Converted, Degrees, Product};
    let mid = I::point(ink_core::eval::span_mid(span));
    let half = I::point(interval::mag(sub(I::new(span.0, span.1), mid)));
    for (k, ins) in code.iter().enumerate() {
        let (p, seam) = match ins.op {
            Op::Const(c) => (flat(I::point(c)), Seam::None),
            Op::Var(Var::T) => ([mid, half, ZERO, ZERO], Seam::None),
            Op::Real | Op::Tag(_) => values[ins.a as usize],
            Op::Un(op) => {
                let (x, s) = values[ins.a as usize];
                let seam = match (s, op) {
                    (Seam::None, _) => Seam::None,
                    (Angle, UnOp::Deg) => Degrees,
                    (Degrees, UnOp::Rad) => Converted,
                    (Angle | Converted, UnOp::Sin | UnOp::Cos) => Component,
                    (Component | Product, UnOp::Neg) => s,
                    _ => return Some(false),
                };
                let p = match op {
                    UnOp::Sin | UnOp::Cos if s == Seam::None => trig(op, x),
                    UnOp::Sin | UnOp::Cos => flat(un(op, range(x))),
                    UnOp::Square => product(x, x),
                    UnOp::Neg => x.map(|a| -a),
                    UnOp::Sqrt | UnOp::Abs | UnOp::Deg | UnOp::Rad => flat(un(op, range(x))),
                    _ => return None,
                };
                (p, seam)
            }
            Op::Bin(op) => {
                let (x, a) = values[ins.a as usize];
                let (y, b) = values[ins.b as usize];
                let (l, r) = (range(x), range(y));
                let mut seam = match (a, b) {
                    (Seam::None, Seam::None) => Seam::None,
                    (Component | Seam::None, Component | Seam::None) if op == BinOp::Mul && interval::mag(l).max(interval::mag(r)) <= 2. => Product,
                    _ => return Some(false),
                };
                let p = match op {
                    BinOp::Add => std::array::from_fn(|i| add(x[i], y[i])),
                    BinOp::Sub => std::array::from_fn(|i| sub(x[i], y[i])),
                    BinOp::Mul => product(x, y),
                    BinOp::Div if r.contains(0.) => return Some(false),
                    BinOp::Div => x.map(|a| div(a, r)),
                    BinOp::Min if l.hi <= r.lo => x,
                    BinOp::Max if l.hi <= r.lo => y,
                    BinOp::Min if r.hi <= l.lo => y,
                    BinOp::Max if r.hi <= l.lo => x,
                    BinOp::Min | BinOp::Max => flat(interval::bin(op, l, r).0),
                    BinOp::Atan2 => {
                        if l.contains(0.) && r.lo <= 0. {
                            if r.contains(0.) {
                                return Some(false);
                            }
                            seam = Angle;
                        }
                        flat(interval::bin(op, l, r).0)
                    }
                    _ => return None,
                };
                (p, seam)
            }
            _ => return None,
        };
        if !range(p).is_finite() {
            return Some(false);
        }
        values[k] = (p, seam);
    }
    Some(outputs.iter().all(|&k| matches!(values[k].1, Seam::None | Component | Product)))
}

pub(super) fn continuous(g: &Graph, entries: &[u32], span: (f64, f64), stopped: impl Fn() -> bool) -> bool {
    let tape = Tape::from_roots(g, entries);
    if !tape.ssa.iter().any(|ins| matches!(ins.op, Op::Bin(BinOp::Atan2))) {
        return false;
    }
    let outputs = tape.output_ids();
    // A multi-output tape appends sums to keep all outputs live. Those
    // sums are not part of the placement and must not consume a turn.
    let code = &tape.ssa[..=*outputs.iter().max().unwrap()];
    let mut values = vec![(flat(ZERO), Seam::None); code.len()];
    let mut todo = vec![span];
    for _ in 0..super::PIECES {
        let Some(s) = todo.pop() else { return true };
        if stopped() {
            return false;
        }
        let Some(proven) = piece(code, &outputs, s, &mut values) else { return false };
        if !proven {
            let m = ink_core::eval::span_mid(s);
            if !(s.0 < m && m < s.1) {
                return false;
            }
            todo.extend([(m, s.1), (s.0, m)]);
        }
    }
    false
}
