use super::*;
use ink_core::eval::{eval_grad, eval_point};
use ink_core::interval::{add_dir, mul_dir, mul_up};
use ink_core::tape::BOTH;

fn cube(p: V3, radius: f64) -> [I; 3] {
    p.map(|x| I::new((x - radius).next_down(), (x + radius).next_up()))
}

/// A search at one end of an allowance only proposes points. Check the ball at the
/// witness, then bound both readings on the original field over the whole band.
pub(super) fn confirm_penetration(g: &ink_core::graph::Graph, f: u32, at: impl FnOnce(f64, &[(u32, f64)]) -> Ctx, tol: f64, p: &mut Proof) -> bool {
    let Verdict::Disproven { witness, t, params, value } = &mut p.verdict else { return false };
    let at = at(*t, params);
    let tape = Arc::new(Tape::new(g, f));
    if !contains_ball(&tape, &at, *witness, tol) {
        return false;
    }
    (*value, p.deepest) = bound_depth(&tape, &at, *witness, p.deepest.map(|d| d.0));
    true
}

/// The proof puts the witness inside. Bound its field and keep a second point
/// only if it gives a better bound at the same pose on the same field.
pub(crate) fn bound_depth(tape: &Tape, at: &Ctx, witness: V3, deeper: Option<V3>) -> (f64, Option<(V3, f64)>) {
    let upper = |point: V3| eval_interval(tape, at, point.map(I::point), None).hi;
    let value = upper(witness).min(-0.0);
    (value, deeper.map(|p| (p, upper(p))).filter(|&(_, v)| v < value))
}

/// A diagonal clash can hold a ball of the requested radius but no axis-aligned
/// cube of that half-width. Only emptiness claims can use this witness. A
/// positive overlaps claim requires the cube itself.
pub(crate) fn try_ball(p: &mut Proof, tape: &Arc<Tape>, ctx: &Ctx, bounds: (V3, V3)) {
    let Verdict::Unknown { cell: Some(cell), ended: query::Ended::Finest, .. } = p.verdict else { return };
    let r = p.tol;
    if !(r > 0.0 && r.is_finite()) || ink_kernel::stop::reached() {
        return;
    }
    let at = ctx.into_scope().point();
    if !at.in_scope() {
        return;
    }
    let mid: V3 = std::array::from_fn(|k| 0.5 * cell[0][k] + 0.5 * cell[1][k]);
    // The unresolved cell often lies at the edge of the contact. Look one
    // radius either side for a centre. Only the interval check can accept it.
    let fits = |x| {
        let b = cube(x, r);
        (0..3).all(|k| b[k].is_finite() && bounds.0[k] <= b[k].lo && b[k].hi <= bounds.1[k])
    };
    let centre = std::array::from_fn(|k| 0.5 * bounds.0[k] + 0.5 * bounds.1[k]);
    let nearby = (0..125).map(|j| std::array::from_fn(|k| mid[k] + ((j / [1, 5, 25][k]) % 5 - 2) as f64 * (0.5 * r)));
    let mut pts: Vec<V3> = std::iter::once(centre).chain(nearby).filter(|&x| fits(x)).collect();
    if pts.is_empty() {
        return;
    }
    let mut values = Vec::new();
    let mut lowest = |pts: &[V3]| {
        eval_points(tape, &at, pts, &mut values);
        pts.iter().copied().zip(values.iter().copied()).filter(|&(_, v)| v < 0.0).min_by(|a, b| a.1.total_cmp(&b.1))
    };
    let Some((mut witness, mut best)) = lowest(&pts) else { return };
    if !contains_ball(tape, &at, witness, r) {
        // A ball can fit between samples. Refine the centre, keeping the
        // original radius and paying for at most one more interval check.
        let start = witness;
        let mut step = r;
        for _ in 0..7 {
            if ink_kernel::stop::reached() {
                return;
            }
            pts.clear();
            for j in 0..27 {
                let x = std::array::from_fn(|k| witness[k] + ((j / [1, 3, 9][k]) % 3 - 1) as f64 * step);
                if j != 13 && fits(x) {
                    pts.push(x);
                }
            }
            if let Some((x, v)) = lowest(&pts)
                && v < best
            {
                (witness, best) = (x, v);
            }
            step *= 0.5;
        }
        if witness == start || !contains_ball(tape, &at, witness, r) {
            return;
        }
    }
    let value = eval_point(tape, &at, witness);
    let At { t, params } = At::of(&at);
    p.verdict = Verdict::Disproven { witness, t, params, value };
}

/// Require the whole closed ball to be strictly inside, over every allowance
/// in the supplied context. The radius is a length regardless of field scale.
pub(crate) fn contains_ball(tape: &Arc<Tape>, ctx: &Ctx, centre: V3, radius: f64) -> bool {
    if radius == 0.0 {
        return eval_interval(tape, ctx, centre.map(I::point), None).all_inside();
    }
    let b = cube(centre, radius);
    if !b.iter().all(|i| i.is_finite()) || !(radius > 0.0) {
        return false;
    }
    let mut ch = vec![BOTH; tape.len()];
    if eval_interval(tape, ctx, b, Some(&mut ch)).all_inside() {
        return true;
    }
    let sub = tape.narrowed(&ch);
    let mut todo = vec![b];
    let r2 = mul_up(radius, radius);
    let limit = ink_kernel::stop::Limit::current();
    // One bounded attempt. Running out of boxes leaves the answer unknown.
    for _ in 0..2048 {
        if limit.reached() {
            return false;
        }
        let Some(b) = todo.pop() else { return true };
        // The nearest point gives a lower bound on the squared distance.
        // A box touching the sphere still needs a proof.
        let near: V3 = std::array::from_fn(|k| centre[k].clamp(b[k].lo, b[k].hi));
        let d2 = (0..3).fold(0.0, |sum, k| {
            let d = (near[k] - centre[k]).abs().next_down().max(0.0);
            add_dir(sum, mul_dir(d, d, false), false)
        });
        if d2 > r2 || eval_interval(&sub, ctx, b, None).all_inside() {
            continue;
        }
        if eval_point(&sub, ctx, near) >= 0.0 {
            return false;
        }
        // Estimate the change at the outer corner. At a box midpoint on
        // a symmetry axis a curved wall can have zero transverse slope.
        let far = std::array::from_fn(|k| if b[k].mid() < centre[k] { b[k].lo } else { b[k].hi });
        let g = eval_grad(&sub, ctx, far);
        let width = |i: usize| b[i].hi - b[i].lo;
        let score = |i: usize| width(i) * g[i + 1].abs();
        let k = (0..3).max_by(|&i, &j| score(i).total_cmp(&score(j)).then_with(|| width(i).total_cmp(&width(j)))).unwrap();
        let m = b[k].mid();
        if !(b[k].lo < m && m < b[k].hi) {
            return false;
        }
        let (mut a, mut z) = (b, b);
        a[k].hi = m;
        z[k].lo = m;
        todo.extend([a, z]);
    }
    false
}
