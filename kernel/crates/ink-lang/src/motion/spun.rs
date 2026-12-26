//! A wheel that spins in place stays within the round solid its turn sweeps, and that solid is the same at every
//! moment. What keeps clear of it keeps clear of the wheel however it is turned, so a pair that comes nowhere near the
//! teeth is asked once, at one moment, without following a tooth round.

use super::*;
use ink_core::symmetry::{Order, turn_symmetry};
use ink_kernel::query::radial_extent;

/// Slices along the axis whose reach is found, each apart.
const SLICES: usize = 16;
/// How near a slice's reach is found, of the widest there is, and the boxes read for it at most.
const NEAR: f64 = 1.0 / 128.0;
const READS: usize = 256;
/// Added to the round solid, of its size: what the floats of a turn move a point by, and far more.
pub(crate) const ROUNDING: f64 = 1e-9;
/// Boxes such a search may read: asked before all else, it must cost next to nothing where it shows nothing.
const BOXES: usize = 1 << 13;

const SPUN: &str = "asked at one moment of the round solid a wheel stays within however it is turned: what is clear of that is clear of the wheel at every moment";

/// A pair asked of the round solids its spinning shapes stay within. Its yes is the claim's, all else None.
pub(super) fn as_spun(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let (a, b) = match *claim {
        Claim::Disjoint(a, b) => (a, b),
        Claim::Clearance(a, b, gap) if gap > 0.0 => (a, b),
        _ => return Ok(None),
    };
    // A shape that reads what is solved for at each moment is not one shape over the span, though it reads no t.
    if v.doc.solves_read(&[a, b]).iter().any(|&i| v.doc.solves[i].on_t) {
        return Ok(None);
    }
    let reached: std::collections::HashSet<u32> = v.doc.g.reachable(&[a, b]).into_iter().filter(|&n| v.doc.g.depends_on_t(n)).collect();
    let spinning: Vec<(u32, crate::Placed)> = v.doc.placements().into_iter().filter(|(w, p)| reached.contains(w) && spins(v, p, span)).collect();
    // A name and what it names are both placed: the outer of two stands for both.
    let inner: std::collections::HashSet<u32> = spinning.iter().flat_map(|&(w, _)| v.doc.g.reachable(&[w]).into_iter().filter(move |&n| n != w)).collect();
    let spinning: Vec<(u32, crate::Placed)> = spinning.into_iter().filter(|(w, _)| !inner.contains(w)).collect();
    if spinning.is_empty() || ![a, b].iter().all(|&f| moves_only_by(&v.doc.g, f, &spinning)) {
        return Ok(None);
    }
    let mut by = std::collections::HashMap::new();
    for (w, p) in spinning {
        let Some(round) = round(v, p.shape) else { return Ok(None) };
        // Round about its own axis, it is the same solid turned as it is at one moment.
        let now = v.doc.g.constant(span.0);
        let at = {
            let g = &mut v.doc.g;
            let mut still = |n: u32| g.subst(n, &[(Var::T, now)]);
            Xf { r: p.at.r.map(|row| row.map(&mut still)), t: p.at.t.map(&mut still) }
        };
        let crate::Value::Field(world, _) = v.doc.to_world(&crate::Value::Field(round, None), &at) else { return Ok(None) };
        by.insert(w, world);
    }
    let [a, b] = [a, b].map(|f| v.doc.g.replace(f, &by));
    let asked = match *claim {
        Claim::Clearance(_, _, gap) => Claim::Clearance(a, b, gap),
        _ => Claim::Disjoint(a, b),
    };
    let (motion, boxes) = (v.motion.take(), v.search_boxes);
    v.search_boxes = BOXES.min(boxes);
    let c = claims::check(v, asked, None, ClaimOptions { beside: false, ..opts });
    (v.motion, v.search_boxes) = (motion, boxes);
    let c = c?;
    // To the accuracy alone, it says where the round solid is touched: a point no tooth need come to.
    if c.status != Status::Holds || !c.holds_guaranteed() || matches!(claim, Claim::Disjoint(..)) && c.held != Some(claims::Held::Outright) {
        return Ok(None);
    }
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Ok(Some(Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), note: Some(SPUN), ..c }))
}

/// Whether all that moves in `f` is these shapes, each only ever material added or met: a union or an intersection of
/// larger solids holds the one of theirs. What a wheel is cut from grows as the wheel shrinks, and is not such a one.
fn moves_only_by(g: &ink_core::graph::Graph, f: u32, shapes: &[(u32, crate::Placed)]) -> bool {
    let (mut seen, mut stack) = (std::collections::HashSet::new(), vec![f]);
    while let Some(n) = stack.pop() {
        if !seen.insert(n) || !g.depends_on_t(n) || shapes.iter().any(|s| s.0 == n) {
            continue;
        }
        match g.nodes[n as usize] {
            Node::Bin(BinOp::Min | BinOp::Max, a, b) => stack.extend([a, b]),
            Node::Tag(_, a) => stack.push(a),
            _ => return false,
        }
    }
    true
}

/// Whether a shape, itself the same at every moment, only turns about its own z over the span: its place and
/// the direction of its axis read no t, and it is placed by an isometry throughout.
pub(super) fn spins(v: &ModelView, p: &crate::Placed, span: (f64, f64)) -> bool {
    let g = &v.doc.g;
    let bands = claims::banded_reads(v, &p.at.entries());
    let still = |n: u32| !g.depends_on_t(n);
    let turns = p.at.r.iter().any(|row| !still(row[0]) || !still(row[1]));
    turns
        && p.at.t.iter().all(|&n| still(n))
        && p.at.r.iter().all(|row| still(row[2]))
        && still(p.shape)
        && turn_symmetry(g, p.shape).order != Order::Every
        && v.ranged_reads(&[p.shape]).is_empty()
        && bands.iter().chain(&claims::banded_reads(v, &[p.shape])).all(|b| b.1.is_finite())
        && v.doc.isometry_over(&p.at, &Ctx { t_span: Some(span), ..claims::over_band(v, &bands) })
}

/// A solid round about z that holds all of `shape`, at every value of what it knows only within a band.
pub(super) fn round(v: &mut ModelView, shape: u32) -> Option<u32> {
    let bands = claims::banded_reads(v, &[shape]);
    let over = claims::over_band(v, &bands);
    let ctx = std::mem::replace(&mut v.ctx, over);
    let found = round_over(v, shape);
    v.ctx = ctx;
    found
}

/// As far out in each slice of its height as the shape is proven to reach.
fn round_over(v: &mut ModelView, shape: u32) -> Option<u32> {
    if !v.whole(shape) {
        return None;
    }
    let (lo, hi, _) = v.bounds(shape)?;
    let tape = v.clipped(shape);
    round_within(&mut v.doc.g, &tape, &v.ctx, lo, hi)
}

/// The same of a shape that is all in this box.
pub(crate) fn round_within(g: &mut ink_core::graph::Graph, shape: &Tape, ctx: &Ctx, lo: V3, hi: V3) -> Option<u32> {
    use rayon::prelude::*;
    let far = lo[0].abs().max(hi[0].abs()).max(lo[1].abs()).max(hi[1].abs());
    let end = |k: usize| if k == SLICES { hi[2] } else { lo[2] + (hi[2] - lo[2]) * k as f64 / SLICES as f64 };
    let out: Vec<Option<f64>> =
        (0..SLICES).into_par_iter().map(|k| radial_extent(shape, ctx, [lo[0], lo[1], end(k)], [hi[0], hi[1], end(k + 1)], true, NEAR * far, READS).map(|r| r.1)).collect();
    if ink_kernel::stop::reached() || out.iter().flatten().any(|r| !r.is_finite()) {
        return None;
    }
    let pad = ROUNDING * far.max(lo[2].abs()).max(hi[2].abs());
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let squares = [x, y].map(|n| g.un(UnOp::Square, n));
    let sum = g.add(squares[0], squares[1]);
    let r = g.un(UnOp::Sqrt, sum);
    let slices: Vec<u32> = (0..SLICES)
        .filter_map(|k| {
            let [out, below, above] = [out[k]? + pad, end(k) - pad, end(k + 1) + pad].map(|c| g.constant(c));
            let (side, under, over) = (g.sub(r, out), g.sub(below, z), g.sub(z, above));
            let ends = g.max(under, over);
            Some(g.max(side, ends))
        })
        .collect();
    slices.into_iter().reduce(|a, b| g.min(a, b))
}
