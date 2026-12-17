//! A polygon's corners and bulges to an exact 2D field tree: the solve's entry, its loop and the arc math it uses.

use super::*;

#[derive(Clone, Debug)]
pub(crate) enum T {
    Lin(f64, f64, f64, Option<Normal>),
    Disc(f64, f64, f64, Option<usize>),
    /// Exact Euclidean rounded corner tangent to two straight walls (normals `n0`, `n1`,
    /// center `c`, radius `r`). `drafted` preserves the per-segment chord/disc terms when
    /// lowered into a moving drafted profile.
    Round {
        c: P,
        r: f64,
        n0: P,
        n1: P,
        drafted: Vec<T>,
    },
    Max(Vec<T>),
    Neg(Box<T>),
    Min(Vec<T>),
}

pub(super) fn unit(a: P) -> P {
    mul(a, 1.0 / norm(a))
}

/// The longer of the sum and the rotated difference bisects the outward
/// normals without cancellation, even for a nearly semicircular round.
/// Only coordinate axes take the direct Emax path. A floating-point dot
/// product can round to zero for non-orthogonal vectors.
pub(super) fn round_frame(n0: P, n1: P) -> Option<(P, P, f64, f64, f64)> {
    if n1 == [-n0[1], n0[0]] && (n0[0] == 0.0 || n0[1] == 0.0) {
        return None;
    }
    let b = if dot(n0, n1) < 0.0 {
        let [x, y] = sub(n0, n1);
        unit([-y, x])
    } else {
        unit(add(n0, n1))
    };
    let w = [-b[1], b[0]];
    let (ca, sa) = (dot(b, n1), dot(w, n1).abs());
    let scale = ink_core::interval::mul_o(I::point(ink_core::interval::inv_norm_down(&b)), I::point(ink_core::interval::inv_norm_down(&[ca, sa]))).lo.min(1.0);
    Some((b, w, ca, sa, scale))
}

pub(super) fn rot(v: P, th: f64) -> P {
    [v[0] * th.cos() - v[1] * th.sin(), v[0] * th.sin() + v[1] * th.cos()]
}

pub(super) fn ib(op: BinOp, a: I, b: I) -> I {
    ink_core::interval::bin(op, a, b).0
}

pub(super) fn within_sweep(ua: P, uq: P, d: P) -> bool {
    let s = cross(ua, uq).signum();
    s * cross(ua, d) >= 0.0 && s * cross(d, uq) >= 0.0
}

pub(super) fn right(a: P, b: P) -> P {
    // Divide directly so an axis-aligned edge always gives a unit coefficient.
    // Multiplying by a rounded reciprocal can make even a rectangle need rebuilding.
    let [dx, dy] = sub(b, a);
    let len = dx.hypot(dy);
    [dy / len, -dx / len]
}

pub(super) fn half(n: P, p: P, line: [usize; 2]) -> T {
    T::Lin(n[0], n[1], -dot(n, p), Some(Normal::Line(line[0], line[1])))
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Ob {
    Side { a: usize, b: usize, p: usize, on: bool },
    Along { p: usize, q: usize, a: usize, b: usize },
    Reach { e: usize, a: usize, b: usize },
    Turn { n: Normal, m: Normal },
    Sliver,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Normal {
    Line(usize, usize),
    Arc(usize, usize),
    Toward(usize, usize),
}

#[derive(Default)]
pub(crate) struct Trace {
    pub(crate) obs: Vec<Ob>,
    pub(super) pieces: usize,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Arc {
    pub(super) c: P,
    pub(super) r: f64,
}

pub(super) fn arc_of(a: P, q: P, b: f64) -> Arc {
    let e = sub(q, a);
    let l = norm(e);
    let s = b * l / 2.0; // signed sagitta, positive to the right
    let r = l * (1.0 + b * b) / (4.0 * b.abs());
    let rn = [e[1] / l, -e[0] / l];
    let apex = add(mul(add(a, q), 0.5), mul(rn, s));
    Arc { c: sub(apex, mul(rn, s.signum() * r)), r }
}

pub(super) fn halve(a: P, q: P, b: f64) -> (P, f64) {
    let e = sub(q, a);
    let m = add(mul(add(a, q), 0.5), mul([e[1], -e[0]], b / 2.0));
    (m, b / (1.0 + (1.0 + b * b).sqrt()))
}

pub(super) const QUARTER: f64 = 0.414_213_562_373_095_1; // tan(pi / 8): a quarter turn's bulge

pub(super) fn sag_turn(r: f64, d: f64) -> f64 {
    if d >= 2.0 * r { std::f64::consts::PI } else { (1.0 - d / r).acos() }
}

pub(super) fn sag_over(r: f64, d: f64) -> f64 {
    let q = ib(BinOp::Mul, I::point(0.5 * d), I::point(0.5 * d));
    let rest = ib(BinOp::Sub, ib(BinOp::Mul, I::point(r), I::point(r)), q);
    let root = if rest.lo > 0.0 { ink_core::interval::un(UnOp::Sqrt, rest).lo } else { 0.0 };
    ib(BinOp::Div, q, ib(BinOp::Add, I::point(r), I::point(root))).hi.min(r)
}

pub(super) fn turn_out(r: [f64; 2], d: f64) -> f64 {
    let mut sum: Option<(I, I)> = None;
    for &r in r.iter().filter(|&&r| r > 0.0) {
        if d >= 2.0 * r {
            return 1.0;
        }
        let q = ib(BinOp::Div, I::point(d), I::point(r));
        let (c, s) = (ib(BinOp::Sub, I::point(1.0), q), ink_core::interval::un(UnOp::Sqrt, ib(BinOp::Mul, q, ib(BinOp::Sub, I::point(2.0), q))));
        sum = Some(match sum {
            None => (c, s),
            Some((c0, s0)) => (ib(BinOp::Sub, ib(BinOp::Mul, c0, c), ib(BinOp::Mul, s0, s)), ib(BinOp::Add, ib(BinOp::Mul, s0, c), ib(BinOp::Mul, c0, s))),
        });
    }
    match sum {
        None => 0.0,
        Some((c, _)) if c.hi <= 0.0 => 1.0,
        Some((_, s)) => s.lo.max(0.0),
    }
}

#[cfg(test)]
pub(crate) fn polygon(input: &[[f64; 3]]) -> Result<T, String> {
    let (f, lp, _) = build(input, allowance(input))?;
    Ok(T::Max(vec![f, lp.bounds()]))
}

pub(super) fn polygon_with_box(input: &[[f64; 3]]) -> Result<(T, (P, P)), String> {
    let (f, lp, _) = build(input, allowance(input))?;
    let extent = lp.extent();
    Ok((T::Max(vec![f, lp.bounds()]), extent))
}

pub(super) const ALLOWED: f64 = 100.0;

/// The most corners a polygon is read exactly at: the work is their square times the tree's size.
const EXACT_CORNERS: usize = 96;

/// Check the original loop. The general solver may already have merged nearby corners,
/// hiding a crossing or even a second loop within its allowance.
fn axis_edges(input: &[[f64; 3]]) -> Option<Vec<(P, P)>> {
    let n = input.len();
    if !(4..=EXACT_CORNERS).contains(&n) || input.iter().any(|p| p[2] != 0.0 || !(p[0].is_finite() && p[1].is_finite())) {
        return None;
    }
    let edges: Vec<(P, P)> = (0..n).map(|i| ([input[i][0], input[i][1]], [input[(i + 1) % n][0], input[(i + 1) % n][1]])).collect();
    for (i, &(a, b)) in edges.iter().enumerate() {
        if a == b || (a[0] != b[0] && a[1] != b[1]) {
            return None;
        }
        // Closed boxes are the segments themselves. Only neighbours may meet, and
        // only at one point (turning back along the previous edge overlaps it).
        for (j, &(c, d)) in edges[..i].iter().enumerate() {
            let lo = [0, 1].map(|k| a[k].min(b[k]).max(c[k].min(d[k])));
            let hi = [0, 1].map(|k| a[k].max(b[k]).min(c[k].max(d[k])));
            if lo[0] <= hi[0] && lo[1] <= hi[1] && (lo != hi || !(j + 1 == i || j == 0 && i + 1 == n)) {
                return None;
            }
        }
    }
    Some(edges)
}

/// The lines in order, and a point strictly inside each cell between and beyond them.
fn cells(g: &mut Vec<f64>) -> Option<Vec<f64>> {
    g.sort_by(f64::total_cmp);
    g.dedup_by(|a, b| a == b);
    let mut at = vec![g[0] - 1.0];
    at.extend(g.windows(2).map(|w| w[0] + 0.5 * (w[1] - w[0])));
    at.push(g[g.len() - 1] + 1.0);
    let strictly = (0..at.len()).all(|i| at[i].is_finite() && (i == 0 || g[i - 1] < at[i]) && (i == g.len() || at[i] < g[i]));
    strictly.then_some(at)
}

/// How many times the polygon winds round a point on none of its edges' lines: the edges up and down that
/// a ray to +x crosses, none lying along it.
fn winding(edges: &[(P, P)], [x, y]: P) -> i32 {
    edges.iter().filter(|(a, b)| a[0] == b[0] && a[0] > x && (a[1] < y) != (b[1] < y)).map(|(a, b)| if b[1] > a[1] { 1 } else { -1 }).sum()
}

/// A polygon whose edges all run along the axes, as the union of the largest rectangles within it: every
/// face `v - at` at a corner's own coordinate, which a float holds exactly, where the hull-and-pockets tree
/// rounds the slanted lines it draws between corners. Each point inside is strictly inside one of the
/// rectangles, so the field is below 0 throughout. `exact_on_axes` says whether it is the polygon.
pub(super) fn rectangles(input: &[[f64; 3]]) -> Option<T> {
    let edges = axis_edges(input)?;
    let [mut gx, mut gy]: [Vec<f64>; 2] = [0, 1].map(|k| input.iter().map(|p| p[k]).collect());
    let (xs, ys) = (cells(&mut gx)?, cells(&mut gy)?);
    // Cell (i, j) lies between lines i and i + 1 of x, j and j + 1 of y.
    let (m, n) = (gx.len() - 1, gy.len() - 1);
    let inside: Vec<Vec<bool>> = (0..n).map(|j| (0..m).map(|i| winding(&edges, [xs[i + 1], ys[j + 1]]) != 0).collect()).collect();
    let mut found = Vec::new();
    for j0 in 0..n {
        let mut all = vec![true; m];
        for j1 in j0..n {
            (0..m).for_each(|i| all[i] &= inside[j1][i]);
            let mut i0 = 0;
            while i0 < m {
                if !all[i0] {
                    i0 += 1;
                    continue;
                }
                let i1 = (i0..m).take_while(|&i| all[i]).last().expect("a run from i0");
                // The largest: no row below or above is inside across the whole run.
                let row = |j: usize| (i0..=i1).all(|i| inside[j][i]);
                if !(j0 > 0 && row(j0 - 1) || j1 + 1 < n && row(j1 + 1)) {
                    found.push(box_of([gx[i0], gy[j0]], [gx[i1 + 1], gy[j1 + 1]]));
                }
                i0 = i1 + 1;
            }
        }
    }
    (!found.is_empty()).then_some(T::Min(found))
}

/// Whether the tree built is the polygon written, exactly: every edge runs along an axis, so does every line
/// of the tree, and in each cell of the grid those lines rule the tree's sign is the winding's. Both shapes
/// are unions of those cells, so alike in each they are one shape: the one built is the one written and takes
/// no allowance. A cell is read at a point strictly within it, where a line's `v - at` has an exact sign.
/// Checked against the corners alone, it trusts nothing of how the tree was built or where it was kept.
pub(super) fn exact_on_axes(tree: &T, input: &[[f64; 3]]) -> bool {
    let Some(edges) = axis_edges(input) else { return false };
    let mut grid: [Vec<f64>; 2] = [0, 1].map(|k| input.iter().map(|p| p[k]).collect());
    fn lines(t: &T, grid: &mut [Vec<f64>; 2]) -> bool {
        match t {
            &T::Lin(a, b, c, _) => {
                let k = match (a.abs() == 1.0 && b == 0.0, a == 0.0 && b.abs() == 1.0) {
                    (true, _) => 0,
                    (_, true) => 1,
                    _ => return false,
                };
                // Where +-v + c is 0: -c or c, either exact.
                grid[k].push(if [a, b][k] > 0.0 { -c } else { c });
                c.is_finite()
            }
            T::Disc(..) | T::Round { .. } => false,
            T::Neg(a) => lines(a, grid),
            T::Max(v) | T::Min(v) => v.iter().all(|a| lines(a, grid)),
        }
    }
    if !lines(tree, &mut grid) {
        return false;
    }
    let [gx, gy] = &mut grid;
    let (Some(xs), Some(ys)) = (cells(gx), cells(gy)) else { return false };
    fn value(t: &T, p: P) -> f64 {
        match t {
            &T::Lin(a, b, c, _) => a * p[0] + b * p[1] + c,
            T::Disc(..) | T::Round { .. } => f64::NAN,
            T::Neg(a) => -value(a, p),
            T::Max(v) => v.iter().map(|a| value(a, p)).fold(f64::NEG_INFINITY, f64::max),
            T::Min(v) => v.iter().map(|a| value(a, p)).fold(f64::INFINITY, f64::min),
        }
    }
    xs.iter().all(|&x| {
        ys.iter().all(|&y| {
            // Wound twice, which of two fills is meant is not the tree's to say.
            let (turns, v) = (winding(&edges, [x, y]), value(tree, [x, y]));
            turns.abs() <= 1 && v != 0.0 && !v.is_nan() && (v < 0.0) == (turns != 0)
        })
    })
}

pub(super) fn allowance<const N: usize>(input: &[[f64; N]]) -> f64 {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in input {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    1e-9 * norm(sub(hi, lo)).max(1e-300)
}

pub(super) fn corners<const N: usize>(input: &[[f64; N]], eps: f64) -> Vec<(usize, usize)> {
    let point = |i: usize| [input[i][0], input[i][1]];
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for i in 0..input.len() {
        if let Some((first, last)) = runs.last_mut()
            && norm(sub(point(i), point(*first))) <= eps
        {
            *last = i;
        } else {
            runs.push((i, i));
        }
    }
    while runs.len() > 1 && norm(sub(point(runs[0].0), point(runs.last().unwrap().0))) <= eps {
        runs.pop();
    }
    runs
}

pub(super) fn closes(n: usize, bs: &[f64]) -> Result<(), String> {
    if n < 2 || (n < 3 && bs.iter().all(|&b| b == 0.0)) {
        return Err(format!("a polygon needs 3 corners (or arcs to close it); it has {n}"));
    }
    Ok(())
}

pub(super) fn chord_area(pts: &[P]) -> f64 {
    pts[1..].windows(2).map(|edge| cross(sub(edge[0], pts[0]), sub(edge[1], pts[0]))).sum()
}

pub(super) fn build(input: &[[f64; 3]], eps: f64) -> Result<(T, Loop, Trace), String> {
    let indices = corners(input, eps);
    let pts: Vec<P> = indices.iter().map(|&(i, _)| [input[i][0], input[i][1]]).collect();
    let mut bs: Vec<f64> = indices.iter().map(|&(_, i)| input[i][2]).collect();
    let defs = indices.into_iter().map(|(i, _)| Def::Given(i)).collect();
    for i in 0..pts.len() {
        let l = norm(sub(pts[(i + 1) % pts.len()], pts[i]));
        if (bs[i] * l / 2.0).abs() <= eps {
            bs[i] = 0.0;
        }
    }
    closes(pts.len(), &bs)?;
    let ids = (0..pts.len() as u32).collect();
    let next = pts.len() as u32;
    let mut lp = Loop { pts, bs, eps, defs, ids, next };
    lp.split(|_, b| b.abs() > QUARTER * (1.0 + 1e-12));
    lp.merge_straight();
    if let Some((i, j, p)) = lp.meets() {
        let (a, b) = (lp.pts[i], lp.pts[j]);
        return Err(format!(
            "the polygon crosses itself at ({}, {}): its edges from ({}, {}) and from ({}, {}) meet there (hint: if vertices come from sin/cos, trig takes radians — write 90deg or (deg->rad a))",
            p[0], p[1], a[0], a[1], b[0], b[1]
        ));
    }
    loop {
        if let Some((i, j)) = lp.crossing() {
            let sag = |e: usize| (lp.bs[e] * norm(sub(lp.pts[(e + 1) % lp.n()], lp.pts[e])) / 2.0).abs();
            let halve = [i, j].map(|e| (sag(e) > eps).then_some(e));
            if halve.iter().any(Option::is_some) {
                lp.split(|e, _| halve.contains(&Some(e)));
                continue;
            }
            let (a, b) = (lp.pts[i], lp.pts[j]);
            return Err(format!(
                "the polygon crosses itself: its edges from ({}, {}) and from ({}, {}) meet (hint: if vertices come from sin/cos, trig takes radians — write 90deg or (deg->rad a))",
                a[0], a[1], b[0], b[1]
            ));
        }
        if lp.area() < 0.0 {
            lp.reverse();
        }
        let mut cuts = Vec::new();
        let mut tr = Trace::default();
        let root: Vec<usize> = (0..lp.pts.len()).collect();
        let f = lp.piece(&root, false, &[], &mut cuts, &mut tr)?;
        if cuts.is_empty() {
            return Ok((f, lp, tr));
        }
        if !lp.split_at(&cuts) {
            return Err("a polygon's arcs reach past the hull of their corners where the hull touches them (is the profile self-touching?)".into());
        }
    }
}

pub(crate) struct Loop {
    pub(super) pts: Vec<P>,
    pub(super) bs: Vec<f64>,
    pub(super) eps: f64,
    pub(crate) defs: Vec<Def>,
    pub(super) ids: Vec<u32>,
    pub(super) next: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Def {
    Given(usize),
    Half,
    Touch(u32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cut {
    pub(super) e: usize,
    pub(super) n: P,
    pub(super) to: To,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum To {
    Pt(usize),
    Cut(usize),
}
