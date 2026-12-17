//! A pin can tilt inside a round opening. Bound the pin's radius in each
//! section of the opening, including the motion of both centres.
use super::*;
use crate::Placed;
use ink_core::eval::{Inputs, eval_interval, eval_interval_scope_every};
use ink_core::interval::{I, add_o, add_up, div_o, mag, mul_o, mul_up, norm, sub_o};
use ink_core::symmetry::{Order, Symmetry, turn_symmetry};

pub(super) fn clear(v: &mut ModelView, claim: &Claim, span: (f64, f64)) -> Option<Check> {
    let Claim::Disjoint(a, b) = *claim else { return None };
    let (p, q) = (v.doc.placement_of(a)?, v.doc.placement_of(b)?);
    let g = &v.doc.g;
    // A varying local z axis makes this proof worth trying. Keep the
    // ordinary search for shapes that deform or have outstanding bands.
    if ![p, q].iter().any(|p| p.at.r.iter().any(|row| g.depends_on_t(row[2])))
        || !v.ctx.p_spans.is_empty()
        || !claims::banded_reads(v, &[a, b]).is_empty()
        || v.doc.inexact(&[a, b], &[]).any()
    {
        return None;
    }
    for p in [p, q] {
        if g.depends_on_t(p.shape)
            || p.at.motion_sensitive_fractions(&v.doc)
            || g.motion_sensitive_fractions(&[p.shape])
            || p.at.r.as_flattened().iter().chain(&p.at.t).any(|&n| g.depends_on_spatial(n))
        {
            return None;
        }
    }
    if [a, b].iter().any(|&n| g.motion_reads(n).iter().any(|m| matches!(m, MotionRead::Drive(_)))) {
        return None;
    }
    if v.doc.warped(p.shape, &p.at) != a || v.doc.warped(q.shape, &q.at) != b {
        return None;
    }
    prove(v, p, q, span).or_else(|| prove(v, q, p, span))?;
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Some(Check {
        motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }),
        held: Some(claims::Held::Outright),
        note: Some("the full tilt stays inside the round opening"),
        ..checked(Status::Holds, Evidence::Stepped)
    })
}

// Every negative term of an intersection cuts material away. Only exact
// surfaces of revolution can be read on a single radial half-plane.
fn openings(g: &ink_core::graph::Graph, root: u32) -> Vec<Tape> {
    let mut terms = vec![(root, false)];
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    while let Some((n, neg)) = terms.pop() {
        if !seen.insert((n, neg)) {
            continue;
        }
        match g.nodes[n as usize] {
            Node::Tag(_, a) | Node::Lipschitz(a, ..) => terms.push((a, neg)),
            Node::Un(UnOp::Neg, a) => terms.push((a, !neg)),
            Node::Bin(op, a, b) if matches!((op, neg), (BinOp::Min, true) | (BinOp::Max, false)) => terms.extend([(a, neg), (b, neg)]),
            _ if neg && turn_symmetry(g, n) == (Symmetry { order: Order::Every, slack: 0. }) => out.push(Tape::new(g, n)),
            _ => {}
        }
    }
    out
}

fn prove(v: &mut ModelView, pin: Placed, socket: Placed, span: (f64, f64)) -> Option<()> {
    let holes = openings(&v.doc.g, socket.shape);
    if holes.is_empty() || !v.doc.g.depends_on(pin.shape, |v| v == Var::Z) || !v.whole(pin.shape) {
        return None;
    }
    let (lo, hi, _) = v.bounds_checked(pin.shape).ok()??;
    // Even a partial radial search returns an upper bound: it includes
    // every open box. Keep all heights together when splitting in x and y.
    let tape = Tape::new(&v.doc.g, pin.shape);
    let radius = ink_kernel::query::radial_extent(&tape, &v.ctx, lo, hi, false, 0., 8192)?.1;
    if !radius.is_finite() {
        return None;
    }
    let mut ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let g = &mut v.doc.g;
    // Bound the difference directly, so shared travel cancels before
    // interval evaluation. Keep the actual columns of both placements.
    let delta: [u32; 3] = std::array::from_fn(|i| g.bin_real(BinOp::Sub, pin.at.t[i], socket.at.t[i]));
    let roots = [pin.at.r.as_flattened(), socket.at.r.as_flattened(), &delta].concat();
    let path = Tape::from_roots(g, &roots);
    let inputs = Inputs::of([&path], &ctx);
    // The scoped evaluator indexes instructions, not output slots.
    let out: Vec<_> = path.outputs().iter().map(|&s| path.code.iter().rposition(|i| i.out as usize == s)).collect::<Option<_>>()?;
    covered(I::new(span.0, span.1), 12, &mut |t| {
        ctx.t = t.mid();
        ctx.t_span = Some((t.lo, t.hi));
        let scope = eval_interval_scope_every(&path, &ctx, &inputs, [I::point(0.); 3], false);
        let read = |i: usize| scope.v[out[i]];
        let columns = |start: usize| std::array::from_fn(|j| std::array::from_fn(|i| read(start + 3 * i + j)));
        let offset = std::array::from_fn(|i| read(18 + i));
        section(columns(0), columns(9), offset, radius, I::new(lo[2], hi[2])).is_some_and(|s| s.fits(&holes, &ctx))
    })
    .then_some(())
}

// A limit can only abandon the shortcut. Both closed halves must pass.
fn covered(range: I, depth: u32, check: &mut impl FnMut(I) -> bool) -> bool {
    if ink_kernel::stop::reached() || !range.is_finite() {
        return false;
    }
    if check(range) {
        return true;
    }
    let mid = range.mid();
    depth > 0 && range.lo < mid && mid < range.hi && covered(I::new(range.lo, mid), depth - 1, check) && covered(I::new(mid, range.hi), depth - 1, check)
}

type Row = [I; 3];
fn dot(a: Row, b: Row) -> I {
    (0..3).fold(I::point(0.), |s, i| add_o(s, mul_o(a[i], b[i])))
}

fn cross(a: Row, b: Row) -> Row {
    std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        sub_o(mul_o(a[j], b[k]), mul_o(a[k], b[j]))
    })
}

fn length(a: I, b: I) -> f64 {
    norm([mag(a), mag(b), 0.])
}

struct Section {
    height: I,
    intercept: f64,
    slope: f64,
}

fn section([u, v, w]: [Row; 3], socket: [Row; 3], delta: Row, r: f64, z: I) -> Option<Section> {
    // Ink reads local coordinates by dotting the displacement with each
    // frame column. Invert that actual map, even for computed axes.
    let inv = [cross(v, w), cross(w, u), cross(u, v)];
    let det = dot(u, inv[0]);
    if det.contains(0.) || !det.is_finite() {
        return None;
    }
    let [x, y, h] = socket.map(|axis| inv.map(|col| div_o(dot(axis, col), det)));
    let d = socket.map(|axis| dot(axis, delta));
    if h[2].contains(0.) || !h[2].is_finite() {
        return None;
    }
    let reach = mul_up(r, length(h[0], h[1]));
    let height = add_o(add_o(d[2], mul_o(h[2], z)), I::new(-reach, reach));
    // Eliminate pin z at fixed socket height. The disk maps to an
    // ellipse translated by a linear function of height.
    let [m, n] = [x, y].map(|row| div_o(row[2], h[2]));
    let [a, b, c, e] = [sub_o(x[0], mul_o(m, h[0])), sub_o(x[1], mul_o(m, h[1])), sub_o(y[0], mul_o(n, h[0])), sub_o(y[1], mul_o(n, h[1]))];
    // Largest singular value of [[a,b],[c,e]].
    let stretch = mul_up(0.5, add_up(length(add_o(a, e), sub_o(b, c)), length(sub_o(a, e), add_o(b, c))));
    let bias = length(sub_o(d[0], mul_o(m, d[2])), sub_o(d[1], mul_o(n, d[2])));
    let intercept = add_up(bias, mul_up(stretch, r));
    let slope = length(m, n);
    (height.is_finite() && intercept.is_finite() && slope.is_finite()).then_some(Section { height, intercept, slope })
}

impl Section {
    fn fits(&self, holes: &[Tape], ctx: &Ctx) -> bool {
        covered(self.height, 10, &mut |z| {
            let r = add_up(self.intercept, mul_up(self.slope, mag(z)));
            r.is_finite() && holes.iter().any(|t| eval_interval(t, ctx, [I::new(0., r), I::point(0.), z], None).all_inside())
        })
    }
}
