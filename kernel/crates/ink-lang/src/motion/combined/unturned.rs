use super::*;

/// What one operation carries of its operands' errors, and its own rounding,
/// `ulps` of its result's size: None where the result may overflow.
fn rounded_err(v: I, carried: f64, ulps: f64) -> Option<f64> {
    if !finite(v) || !carried.is_finite() {
        return None;
    }
    let r = interval::add_up(interval::mag(v), carried);
    if !(r < f64::MAX / 4.0) {
        return None;
    }
    let own = interval::add_up(interval::mul_up(r, interval::mul_up(ulps, f64::EPSILON)), f64::MIN_POSITIVE);
    let total = interval::add_up(carried, own);
    (total.is_finite() && interval::add_up(interval::mag(v), total) < f64::MAX / 4.0).then_some(total)
}

/// A square's value and error, from its operand's.
fn square_err((va, ea): (I, f64)) -> Option<(I, f64)> {
    let v = interval::un(UnOp::Square, va);
    let carried = interval::add_up(interval::mul_up(interval::mul_up(2.0, interval::mag(va)), ea), interval::mul_up(ea, ea));
    Some((v, rounded_err(v, carried, 1.0)?))
}

/// A sum's (or difference's, or `op`'s) value and error, from its operands'.
fn sum_err(op: BinOp, (va, ea): (I, f64), (vb, eb): (I, f64), ulps: f64) -> Option<(I, f64)> {
    let v = interval::bin(op, va, vb).0;
    Some((v, rounded_err(v, interval::add_up(ea, eb), ulps)?))
}

/// A product's value and error, from its operands'.
fn product_err((va, ea): (I, f64), (vb, eb): (I, f64)) -> Option<(I, f64)> {
    let v = interval::mul_o(va, vb);
    let carried = interval::add_up(interval::add_up(interval::mul_up(ea, interval::mag(vb)), interval::mul_up(eb, interval::mag(va))), interval::mul_up(ea, eb));
    Some((v, rounded_err(v, carried, 1.0)?))
}

/// Evaluate a scalar subgraph of constants and fixed (unranged) params in `f64`,
/// matching `eval_point` and `rigid::Reading::fixed`. Returns `None` if it reads
/// space, time, a ranged param, `Within`, or any unsupported node.
fn fixed_scalar_value(g: &ink_core::graph::Graph, over: &Ctx, root: u32, memo: &mut HashMap<u32, Option<f64>>) -> Option<f64> {
    if let Some(&v) = memo.get(&root) {
        return v;
    }
    let mut stack = vec![(root, false)];
    while let Some((n, done)) = stack.pop() {
        if memo.contains_key(&n) {
            continue;
        }
        if !done {
            match g.nodes[n as usize] {
                Node::Const(c) => {
                    memo.insert(n, Some(c));
                }
                Node::Var(Var::Param(k)) if over.p_spans.get(k).is_none() => {
                    memo.insert(n, over.params.get(k as usize).copied());
                }
                node @ (Node::Un(..) | Node::Tag(..) | Node::Bin(..) | Node::Select(..)) => {
                    stack.push((n, true));
                    let (c, k) = node.children();
                    stack.extend(c[..k].iter().rev().filter(|ch| !memo.contains_key(ch)).map(|&ch| (ch, false)));
                }
                _ => {
                    memo.insert(n, None);
                }
            }
        } else {
            let v = match g.nodes[n as usize] {
                Node::Tag(_, a) => memo[&a],
                Node::Un(op, a) => memo[&a].map(|x| ink_core::graph::un_f64(op, x)),
                Node::Bin(op, a, b) => memo[&a].zip(memo[&b]).map(|(x, y)| ink_core::graph::bin_f64(op, x, y)),
                Node::Select(c, a, b) => memo[&c].zip(memo[&a]).zip(memo[&b]).map(|((c, a), b)| if c < 0.0 { a } else { b }),
                _ => unreachable!("only compound nodes pushed with done=true"),
            };
            memo.insert(n, v);
        }
    }
    memo[&root]
}

/// Bound `||R_f64^T - R_theta^T||_inf` for a proper z-rotation `r` already proven
/// orthogonal in exact reals (`Isometry::over` + `r[2][2] == 1`). Every `Sin(a)`
/// and `Cos(a)` whose angle `a` is guaranteed finite in point evaluation is
/// anchored at the exact real angle `a_f64`, leaving only the trig and matrix
/// arithmetic rounding above it.
fn z_turn_error(g: &ink_core::graph::Graph, r: &[[u32; 3]; 3], over: &Ctx) -> Option<f64> {
    use ink_core::eval::eval_interval_rounded_while;
    let mut fixed_memo = HashMap::new();
    let mut memo: HashMap<u32, (I, f64)> = HashMap::new();
    let mut vals = Vec::new();
    for &entry in r.iter().flatten() {
        let mut stack = vec![(entry, false)];
        while let Some((n, done)) = stack.pop() {
            if memo.contains_key(&n) {
                continue;
            }
            if !done {
                if let Some(c) = fixed_scalar_value(g, over, n, &mut fixed_memo) {
                    if !c.is_finite() {
                        return None;
                    }
                    memo.insert(n, (I::point(c), 0.0));
                    continue;
                }
                if let Some((rep, b)) = g.enclosed_constant(n) {
                    if !(rep.is_finite() && finite(b)) {
                        return None;
                    }
                    let err = interval::mag(interval::sub_o(b, I::point(rep)));
                    if !err.is_finite() {
                        return None;
                    }
                    memo.insert(n, (b, err));
                    continue;
                }
                match g.nodes[n as usize] {
                    Node::Const(c) if c.is_finite() => {
                        memo.insert(n, (I::point(c), 0.0));
                    }
                    Node::Var(Var::Param(k)) => {
                        let b = match over.p_spans.get(k) {
                            Some((lo, hi)) if lo.is_finite() && hi.is_finite() && lo <= hi => I::new(lo, hi),
                            None => {
                                let x = *over.params.get(k as usize)?;
                                if !x.is_finite() {
                                    return None;
                                }
                                I::point(x)
                            }
                            _ => return None,
                        };
                        memo.insert(n, (b, 0.0));
                    }
                    Node::Un(UnOp::Sin | UnOp::Cos, a) => {
                        let Ok(Some(ba)) = eval_interval_rounded_while(&Tape::new(g, a), over, [I::point(0.0); 3], &[], &mut vals, running) else {
                            return None;
                        };
                        if !(finite(ba) && ba.lo <= ba.hi) {
                            return None;
                        }
                        memo.insert(n, (I::new(-1.0, 1.0), 2.0 * f64::EPSILON));
                    }
                    node @ (Node::Tag(..) | Node::Real(_) | Node::Un(UnOp::Neg | UnOp::Square, _) | Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, ..)) => {
                        stack.push((n, true));
                        let (c, k) = node.children();
                        stack.extend(c[..k].iter().rev().filter(|ch| !memo.contains_key(ch)).map(|&ch| (ch, false)));
                    }
                    _ => return None,
                }
            } else {
                let (v, e) = match g.nodes[n as usize] {
                    Node::Tag(_, a) | Node::Real(a) => memo[&a],
                    Node::Un(UnOp::Neg, a) => {
                        let (va, ea) = memo[&a];
                        (-va, ea)
                    }
                    Node::Un(UnOp::Square, a) => square_err(memo[&a])?,
                    Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => sum_err(op, memo[&a], memo[&b], 1.0)?,
                    Node::Bin(BinOp::Mul, a, b) => product_err(memo[&a], memo[&b])?,
                    _ => unreachable!("only compound nodes pushed with done=true"),
                };
                memo.insert(n, (v, e));
            }
        }
    }
    let mut norm = 0.0f64;
    for j in 0..3 {
        let col = (0..3).fold(0.0, |s, i| interval::add_up(s, memo[&r[i][j]].1));
        norm = norm.max(col);
    }
    (norm.is_finite() && norm <= 1e-9).then_some(norm)
}

/// Bound `|eval_point(tape, ctx, q_f64) - real_value(tape, ctx, q_real)|` for all
/// `q_real, q_f64` in `q_box` with `||q_f64 - q_real||_inf <= input_err`.
/// Returns `None` if any reachable operation may overflow, become undefined, or
/// has no rounding rule here.
pub(in crate::motion) fn shape_rounding(tape: &Tape, ctx: &Ctx, q_box: [I; 3], input_err: f64) -> Option<f64> {
    use ink_core::tape::Op;
    let n = tape.ssa.len();
    if n == 0 || !input_err.is_finite() || input_err < 0.0 || !proper(&q_box) {
        return None;
    }
    let mut need = vec![false; n];
    let mut stack = vec![n - 1];
    while let Some(k) = stack.pop() {
        if need[k] {
            continue;
        }
        need[k] = true;
        let ins = tape.ssa[k];
        let args = [ins.a as usize, ins.b as usize, ins.c as usize];
        let read = match ins.op {
            Op::Const(_) | Op::Var(_) => 0,
            Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Un(_) => 1,
            Op::Bin(_) => 2,
            Op::Within(_) | Op::Select => 3,
            _ => return None,
        };
        stack.extend(args[..read].iter().copied().filter(|&a| !need[a]));
    }
    let mut fixed: Vec<Option<f64>> = vec![None; n];
    let mut val = vec![I::point(0.0); n];
    let mut err = vec![0.0f64; n];
    for (j, ins) in tape.ssa.iter().enumerate() {
        if !need[j] {
            continue;
        }
        let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
        let fx = match ins.op {
            Op::Const(x) => Some(x),
            Op::Var(Var::Param(k)) if ctx.p_spans.get(k).is_none() => ctx.params.get(k as usize).copied(),
            Op::Tag(_) => fixed[a],
            Op::Un(op) => fixed[a].map(|x| ink_core::graph::un_f64(op, x)),
            Op::Bin(op) => fixed[a].zip(fixed[b]).map(|(x, y)| ink_core::graph::bin_f64(op, x, y)),
            Op::Select => fixed[a].zip(fixed[b]).zip(fixed[c]).map(|((cond, t), f)| if cond < 0.0 { t } else { f }),
            _ => None,
        };
        if let Some(x) = fx {
            if !x.is_finite() {
                return None;
            }
            fixed[j] = Some(x);
            val[j] = I::point(x);
            err[j] = 0.0;
            continue;
        }
        let (v, e) = match ins.op {
            Op::Var(Var::Param(k)) => {
                let (lo, hi) = ctx.p_spans.get(k)?;
                if !(lo.is_finite() && hi.is_finite() && lo <= hi) {
                    return None;
                }
                (I::new(lo, hi), 0.0)
            }
            Op::Var(var) => (q_box[var.axis()?], input_err),
            Op::Within(_) => {
                let (lo, hi, rep) = (val[a], val[b], val[c]);
                if !(lo.lo == lo.hi && hi.lo == hi.hi && rep.lo == rep.hi && finite(lo) && finite(hi) && finite(rep) && lo.lo <= hi.hi) {
                    return None;
                }
                let v = I::new(lo.lo, hi.hi);
                let e = interval::add_up(interval::mag(interval::sub_o(v, rep)), err[c]);
                (v, e)
            }
            Op::Tag(_) | Op::Lipschitz | Op::Real => (val[a], err[a]),
            Op::Un(UnOp::Neg) => (-val[a], err[a]),
            Op::Un(UnOp::Abs) => (interval::un(UnOp::Abs, val[a]), err[a]),
            Op::Un(UnOp::Square) => square_err((val[a], err[a]))?,
            Op::Un(UnOp::Sqrt) => {
                let v = interval::un(UnOp::Sqrt, val[a]);
                let by_sqrt = interval::un(UnOp::Sqrt, I::point(err[a])).hi;
                let carried = if val[a].lo > 0.0 {
                    let denom = interval::un(UnOp::Sqrt, I::point(val[a].lo)).lo;
                    if denom > 0.0 { by_sqrt.min(interval::bin(BinOp::Div, I::point(err[a]), I::point(denom)).0.hi) } else { by_sqrt }
                } else {
                    by_sqrt
                };
                (v, rounded_err(v, carried, 1.0)?)
            }
            Op::Bin(op @ (BinOp::Min | BinOp::Max)) => (interval::bin(op, val[a], val[b]).0, err[a].max(err[b])),
            Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => sum_err(op, (val[a], err[a]), (val[b], err[b]), 1.0)?,
            Op::Bin(BinOp::Mul) => product_err((val[a], err[a]), (val[b], err[b]))?,
            Op::Bin(BinOp::Emax) => sum_err(BinOp::Emax, (val[a], err[a]), (val[b], err[b]), 4.0)?,
            _ => return None,
        };
        if !(finite(v) && v.lo <= v.hi && e.is_finite() && interval::add_up(interval::mag(v), e) < f64::MAX / 4.0) {
            return None;
        }
        val[j] = v;
        err[j] = e;
    }
    Some(err[n - 1])
}

/// Certify that a z-rotation on `p.shape` can be dropped soundly for BOTH exact
/// real and binary64 point evaluation. Returns the conservative rotated pruning
/// region (never shrunk by assuming float invariance) and the field slack to
/// enclose `p.shape` with so that the unturned enclosure covers the turned field.
pub(super) fn unturned(g: &ink_core::graph::Graph, p: crate::Placed, identity: &Xf, box_ext: (V3, V3), margins: (f64, f64), over: &Ctx) -> Option<([I; 3], f64)> {
    let ((lo, hi), (grow, tol)) = (box_ext, margins);
    if p.at.r == identity.r {
        return None;
    }
    let sym = ink_core::symmetry::turn_symmetry(g, p.shape);
    if sym.order != ink_core::symmetry::Order::Every
        || sym.slack != 0.0
        || ink_kernel::rigid::constant_over(g, p.at.r[2][2], over) != Some(1.0)
        || Isometry::over(g, &p.at.r, &identity.t, over).is_none()
        || !ink_kernel::rigid::algebraic_orthogonal(g, &p.at.r, over, true)
    {
        return None;
    }
    let r_err = z_turn_error(g, &p.at.r, over)?;
    let r_xy = xy_radius(lo, hi);
    let z_max = lo[2].abs().max(hi[2].abs());
    let delta = interval::add_up(r_err, interval::mul_up(16.0 * f64::EPSILON, interval::add_up(1.0, r_err)));
    let denom = interval::sub_o(I::point(1.0), I::point(interval::mul_up(2.0, delta)));
    if !(denom.lo > 0.5) {
        return None;
    }
    let p_max = interval::bin(BinOp::Div, I::point(interval::add_up(r_xy.max(z_max), 16.0 * f64::MIN_POSITIVE)), denom).0.hi;
    let q_pad = interval::add_up(interval::mul_up(delta, p_max), 8.0 * f64::MIN_POSITIVE);
    let xy_pad = interval::add_up(r_xy, interval::mul_up(std::f64::consts::SQRT_2.next_up(), q_pad));
    let rot_box = [I::new(-xy_pad, xy_pad), I::new(-xy_pad, xy_pad), interval::add_o(I::new(lo[2], hi[2]), I::new(-q_pad, q_pad))];
    let region = rot_box.map(|b| interval::add_o(b, I::new(-grow, grow)));
    if !proper(&region) {
        return None;
    }
    let reg_xy = interval::mag(region[0]).hypot(interval::mag(region[1])).next_up();
    let reg_max = region.iter().map(|&b| interval::mag(b)).fold(0.0, f64::max);
    let delta_q = interval::add_up(interval::mul_up(delta, reg_max), 8.0 * f64::MIN_POSITIVE);
    let q_xy = interval::add_up(reg_xy, delta_q);
    let q_box = [I::new(-q_xy, q_xy), I::new(-q_xy, q_xy), interval::add_o(region[2], I::new(-delta_q, delta_q))];
    if !proper(&q_box) {
        return None;
    }
    let tape = Tape::new(g, p.shape);
    let err_rot = shape_rounding(&tape, over, q_box, delta_q)?;
    let err_id = shape_rounding(&tape, over, q_box, 0.0)?;
    let slack = interval::add_up(err_rot, err_id);
    if !(slack.is_finite() && slack <= SMEAR * tol) {
        return None;
    }
    Some((region, if slack > 0.0 { slack.max(LEAST) } else { 0.0 }))
}

/// Certified bounding box for the fallback path where `p.at.r` is kept.
/// Covers every point within `grow` (in the riding frame) of every finite `q`
/// whose exact-real `R^T q` or binary64 `fl(R^T q)` lands in `[lo, hi]`.
pub(super) fn rotated_region(g: &ink_core::graph::Graph, p: crate::Placed, identity: &Xf, box_ext: (V3, V3), grow: f64, over: &Ctx) -> Option<[I; 3]> {
    use ink_core::eval::eval_interval_rounded_while;
    let (lo, hi) = box_ext;
    if p.at.r == identity.r {
        let region = std::array::from_fn(|i| interval::add_o(I::new(lo[i], hi[i]), I::new(-grow, grow)));
        return proper(&region).then_some(region);
    }
    let r_err = z_turn_error(g, &p.at.r, over)?;
    // Accept either algebraic orthogonality (`R^T R - I === 0` via sin^2 + cos^2 = 1
    // with no leftover atoms, which holds at both exact-real and binary64-anchored
    // angles) or a fixed matrix (`r_err == 0`, where real and binary64 entries
    // coincide identically) with small Gram skew.
    let skew = if ink_kernel::rigid::algebraic_orthogonal(g, &p.at.r, over, false) {
        0.0
    } else if r_err == 0.0 {
        let tb = ink_kernel::rigid::turn_bounds(g, &p.at.r, over)?;
        if !(tb.skew <= 1e-9) {
            return None;
        }
        tb.skew
    } else {
        return None;
    };
    let mut vals = Vec::new();
    let mut entries = [[I::point(0.0); 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let tape = Tape::new(g, p.at.r[i][j]);
            let b_real = ink_core::eval::eval_interval_scope(&tape, over, [I::point(0.0); 3], None);
            let Ok(Some(b_f64)) = eval_interval_rounded_while(&tape, over, [I::point(0.0); 3], &[], &mut vals, running) else {
                return None;
            };
            if !(finite(b_real) && b_real.lo <= b_real.hi && finite(b_f64) && b_f64.lo <= b_f64.hi) {
                return None;
            }
            let b = I::new(b_real.lo.min(b_f64.lo), b_real.hi.max(b_f64.hi));
            entries[i][j] = interval::add_o(b, I::new(-r_err, r_err));
        }
    }
    let m: [f64; 3] = std::array::from_fn(|j| lo[j].abs().max(hi[j].abs()));
    let r_3d = m[0].hypot(m[1]).next_up().hypot(m[2]).next_up();
    let scale = interval::add_up(interval::add_up(1.0, skew), r_err);
    let delta = interval::add_up(r_err, interval::mul_up(16.0 * f64::EPSILON, scale));
    let denom = interval::sub_o(I::point(1.0), I::point(interval::add_up(skew, interval::mul_up(2.0, delta))));
    if !(r_3d.is_finite() && denom.lo > 0.5) {
        return None;
    }
    let p_max = interval::bin(BinOp::Div, I::point(interval::add_up(r_3d, 16.0 * f64::MIN_POSITIVE)), denom).0.hi;
    let q_err = interval::add_up(
        interval::mul_up(interval::add_up(skew, interval::mul_up(interval::add_up(1.0, skew), interval::mul_up(2.0, delta))), p_max),
        interval::mul_up(interval::add_up(1.0, skew), 16.0 * f64::MIN_POSITIVE),
    );
    if !q_err.is_finite() {
        return None;
    }
    let pad = interval::add_up(grow, q_err);
    let region: [I; 3] = std::array::from_fn(|i| {
        let x = (0..3).fold(I::point(0.0), |s, j| interval::add_o(s, interval::mul_o(entries[i][j], I::new(lo[j], hi[j]))));
        interval::add_o(x, I::new(-pad, pad))
    });
    proper(&region).then_some(region)
}
