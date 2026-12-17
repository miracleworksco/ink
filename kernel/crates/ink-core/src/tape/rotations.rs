//! `cos(θ)·u + sin(θ)·v` and `cos(θ)·v - sin(θ)·u` (twist-z, rotate-z, helical
//! gear), squared and summed, are `u² + v²` in exact real arithmetic: the plain
//! interval bound of the two rotated squares is as wide as the sweep they cover,
//! the real value is the untwisted norm. Detect the pair once on the tape and
//! intersect the sum's bound with `square(u) + square(v) + rest leaves` at
//! evaluation time.

use super::instruction::Ins;
use super::{Op, Tape};
use crate::graph::{BinOp, UnOp};

/// An SSA `Add` whose sum, through its Add-tree, holds a cos/sin rotated pair of
/// squares: `square(X') + square(Y') + rest`, with the pair bounded by
/// `square(u) + square(v)` in exact reals.
#[derive(Clone, Debug)]
pub(crate) struct Rotation {
    /// The SSA index of the Add that dominates both squared rotation terms. Its
    /// value is `square(u) + square(v) + sum(rest)` in exact reals.
    pub lca: u32,
    /// The angle SSA (shared by `Cos` and `Sin`). Its bound must stay finite over
    /// the evaluation box, else the identity `cos²+sin² = 1` fails in f64 (NaN
    /// -> 0 by the `defined` rule), and `a² + b²` would be 0 while `u² + v²` is
    /// not.
    pub theta: u32,
    pub u: u32,
    pub v: u32,
    /// The `Cos(θ)` SSA. Must not be `fixed` at evaluation: a fixed cos/sin
    /// takes its f64 point value, so `cos² + sin²` is not exactly 1 and the
    /// real-number identity `A + B = u² + v²` drops the rounding term.
    pub cos: u32,
    /// The `Sin(θ)` SSA. See `cos` for the fixed-skip rationale.
    pub sin: u32,
    /// The SSA of the X-squared term (`square(c·u + s·v)`). Checked for
    /// `fixed` so the shortcut skips when the whole x-sum is a point constant.
    pub a: u32,
    /// The SSA of the Y-squared term (`square(c·v - s·u)`). See `a`.
    pub b: u32,
    /// The non-pair leaves of the Add-tree rooted at `lca` (e.g., `square(z)`
    /// in a twisted sphere), whole and unflattened: a sibling `Add` node kept
    /// as one SSA preserves its f64 value under the fixed rule (which may
    /// overflow to ±inf while its two children do not), and the same leaf
    /// appearing twice stays twice (so `(A + x) + (B + x)` keeps both copies
    /// of `x`). An empty slice means the Add is exactly `square(X') +
    /// square(Y')` (e.g., a twisted cylinder's radial norm, or a torus's inner
    /// cross-section).
    pub rest: Box<[u32]>,
}

impl Tape {
    /// Scan `ssa` for twist/rotation squared-sum patterns. Returns an empty vec
    /// unless the tape actually carries the pattern, so unrotated tapes pay only
    /// the scan cost once at build time.
    pub(super) fn find_rotations(ssa: &[Ins]) -> Vec<Rotation> {
        let n = ssa.len();
        // Every Add's first operand, then its second, as it builds the chain.
        let mut first_add_consumer = vec![u32::MAX; n];
        for (j, ins) in ssa.iter().enumerate() {
            if let Op::Bin(BinOp::Add) = ins.op {
                for &a in &[ins.a, ins.b] {
                    let e = &mut first_add_consumer[a as usize];
                    if *e == u32::MAX {
                        *e = j as u32;
                    }
                }
            }
        }
        // Each squared SSA's rotation form, keyed by its underlying expression's
        // shape. The X form stores (sq_ssa, c_ssa, s_ssa, u_ssa, v_ssa, theta)
        // for an Add(c·u, s·v) under Square; the Y form, (sq_ssa, c, s, u, v,
        // theta) for a Sub(c·v, s·u) under Square.
        let (mut xs, mut ys): (Vec<(u32, u32, u32, u32, u32, u32)>, Vec<(u32, u32, u32, u32, u32, u32)>) = (Vec::new(), Vec::new());
        for (i, ins) in ssa.iter().enumerate() {
            let Some(inner) = squared_operand(ssa, ins) else { continue };
            let inner_ins = &ssa[inner as usize];
            match inner_ins.op {
                Op::Bin(BinOp::Add) => {
                    if let Some(t) = rotation_tuple(ssa, inner_ins.a, inner_ins.b, false) {
                        xs.push((i as u32, t.0, t.1, t.2, t.3, t.4));
                    }
                }
                Op::Bin(BinOp::Sub) => {
                    if let Some(t) = rotation_tuple(ssa, inner_ins.a, inner_ins.b, true) {
                        ys.push((i as u32, t.0, t.1, t.2, t.3, t.4));
                    }
                }
                _ => {}
            }
        }
        if xs.is_empty() || ys.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut used = vec![false; ys.len()];
        for &(sx, cx, sxx, ux, vx, tx) in &xs {
            // Pair each X-form square with exactly one unused Y-form that shares
            // the same (c, s, u, v, theta) tuple. Many X shapes against one tape
            // is rare, but keep the matching one-to-one so we never double-count.
            let Some(yk) = ys.iter().enumerate().position(|(k, y)| !used[k] && y.1 == cx && y.2 == sxx && y.3 == ux && y.4 == vx && y.5 == tx) else { continue };
            used[yk] = true;
            let sy = ys[yk].0;
            let Some((lca, rest)) = path_rest(sx, sy, ssa, &first_add_consumer) else { continue };
            out.push(Rotation { lca, theta: tx, u: ux, v: vx, cos: cx, sin: sxx, a: sx, b: sy, rest: rest.into_boxed_slice() });
        }
        out.sort_by_key(|r| r.lca);
        out
    }
}

/// `Square(a)` or `Mul(a, a)`: both come up (`Un(UnOp::Square)` from `square` and
/// `Bin(Mul)` with `a == b` from an identity simplifier pass).
fn squared_operand(_ssa: &[Ins], ins: &Ins) -> Option<u32> {
    match ins.op {
        Op::Un(UnOp::Square) => Some(ins.a),
        Op::Bin(BinOp::Mul) if ins.a == ins.b => Some(ins.a),
        _ => None,
    }
}

/// `Mul(trig, atom)` where `trig = Un(Cos | Sin, θ)` — returns `(trig_ssa,
/// atom_ssa, theta_ssa, is_sin)`. The two orders of the Mul are both tried so
/// ordering by `named_shape` at tape build doesn't miss it.
fn split_trig_product(ssa: &[Ins], m_ssa: u32) -> Option<(u32, u32, u32, bool)> {
    let m = &ssa[m_ssa as usize];
    if !matches!(m.op, Op::Bin(BinOp::Mul)) || m.a == m.b {
        return None;
    }
    for (t, atom) in [(m.a, m.b), (m.b, m.a)] {
        match ssa[t as usize].op {
            Op::Un(UnOp::Cos) => return Some((t, atom, ssa[t as usize].a, false)),
            Op::Un(UnOp::Sin) => return Some((t, atom, ssa[t as usize].a, true)),
            _ => continue,
        }
    }
    None
}

/// Returns `(c_ssa, s_ssa, u_ssa, v_ssa, theta_ssa)` for `Add(c·u, s·v)` (non-
/// subtract) or `Sub(c·v, s·u)` (subtract), where `c = Cos(θ)` and `s = Sin(θ)`
/// share `θ` by SSA index. The subtract form's first operand must be the
/// cos-side, its second the sin-side, matching the twist/rotate-z expansion.
fn rotation_tuple(ssa: &[Ins], left: u32, right: u32, subtract: bool) -> Option<(u32, u32, u32, u32, u32)> {
    let (tl, al, th_l, sl) = split_trig_product(ssa, left)?;
    let (tr, ar, th_r, sr) = split_trig_product(ssa, right)?;
    if th_l != th_r || sl == sr {
        return None;
    }
    if al == ar {
        return None;
    }
    // Pick c and s by trig kind.
    let (c_ssa, s_ssa, c_atom, s_atom) = if sl { (tr, tl, ar, al) } else { (tl, tr, al, ar) };
    // Add form: c·u + s·v → u = c_atom, v = s_atom.
    // Sub form: c·v - s·u → v = c_atom, u = s_atom.
    let (u_ssa, v_ssa) = if subtract { (s_atom, c_atom) } else { (c_atom, s_atom) };
    Some((c_ssa, s_ssa, u_ssa, v_ssa, th_l))
}

/// The lowest Add dominating both `sx` and `sy` by `first_add_consumer`, along
/// with the siblings of the two paths from that LCA down to `sx` and `sy`.
/// Siblings are the operand not taken at each Add on the path, pushed into
/// `rest` whole and unflattened: never descend into them, so a nested `Add`
/// node's f64 point value (which can overflow where its real children do not)
/// stays one leaf, and a repeated sub-expression keeps its multiplicity.
fn path_rest(sx: u32, sy: u32, ssa: &[Ins], first_add_consumer: &[u32]) -> Option<(u32, Vec<u32>)> {
    let chain = |start: u32| -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        let mut j = start;
        while j != u32::MAX && out.last().copied() != Some(j) {
            out.push(j);
            let nxt = first_add_consumer[j as usize];
            if nxt == j || nxt == u32::MAX {
                break;
            }
            j = nxt;
        }
        out
    };
    let cx = chain(first_add_consumer[sx as usize]);
    let cy = chain(first_add_consumer[sy as usize]);
    if cx.is_empty() || cy.is_empty() {
        return None;
    }
    // Both chains ascend by SSA index. The first shared element is the LCA.
    let (mut ix, mut iy) = (0usize, 0usize);
    let lca = loop {
        if ix == cx.len() || iy == cy.len() {
            return None;
        }
        match cx[ix].cmp(&cy[iy]) {
            std::cmp::Ordering::Equal => break cx[ix],
            std::cmp::Ordering::Less => ix += 1,
            std::cmp::Ordering::Greater => iy += 1,
        }
    };
    // Walk from `start` up through the chain to (and including) the LCA. At
    // each Add, pick the operand that equals `came` as the path child; the
    // other becomes a sibling (whole, unflattened). If both operands equal
    // `came` (e.g. `A + A`), the first position is the path child and the
    // second is the sibling, so the duplicate stays in rest. Returns the
    // LCA operand on this path, or None if the chain is broken.
    let mut rest: Vec<u32> = Vec::new();
    let walk = |chain: &[u32], lca_pos: usize, start: u32, rest: &mut Vec<u32>| -> Option<u32> {
        let mut came = start;
        let mut path_at_lca: Option<u32> = None;
        for (k, &add_ssa) in chain[..=lca_pos].iter().enumerate() {
            let ins = &ssa[add_ssa as usize];
            if !matches!(ins.op, Op::Bin(BinOp::Add)) {
                return None;
            }
            let (path_child, sibling) = if ins.a == came {
                (ins.a, ins.b)
            } else if ins.b == came {
                (ins.b, ins.a)
            } else {
                return None;
            };
            if k == lca_pos {
                path_at_lca = Some(path_child);
            } else {
                rest.push(sibling);
                came = add_ssa;
            }
        }
        path_at_lca
    };
    let x_side = walk(&cx, ix, sx, &mut rest)?;
    let y_side = walk(&cy, iy, sy, &mut rest)?;
    // The LCA's two operands should be the two paths' sides. If they aren't
    // (e.g. a missed first_add_consumer edge), bail so the shortcut doesn't
    // fire on a mismatched tree.
    let lca_ins = &ssa[lca as usize];
    if !((lca_ins.a == x_side && lca_ins.b == y_side) || (lca_ins.a == y_side && lca_ins.b == x_side)) {
        return None;
    }
    Some((lca, rest))
}
