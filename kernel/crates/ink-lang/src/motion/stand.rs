//! What stands for a shape in a search over a motion: a solid that holds it and repeats as its teeth do, one tooth being all
//! of them, and what else the shape is, asked on its own. So that being clear of both is being clear of the shape; that
//! either touches or reaches something says nothing of it.
//!
//! Only of what plain joins, bounds and cuts make: a solid less some of its bounds and cuts holds it. (A blend has material
//! outside both its sides, and stays one thing.)
use super::*;
use ink_core::symmetry::{Order, own_axis, turn_symmetry};

/// The claims that show `claim`, each side that repeats about its own axis but for some of it asked as what repeats and as
/// what is added to that; and whether both sides so asked repeat. None where neither side is one.
pub(super) fn repeating_parts(v: &mut ModelView, claim: &Claim) -> Option<(Vec<Claim>, bool)> {
    let (a, b, gap) = apart(claim)?;
    let (of_a, a_repeats) = repeating_part(v, a);
    let (of_b, b_repeats) = repeating_part(v, b);
    if of_a == [a] && of_b == [b] {
        return None;
    }
    let parts = of_a.iter().flat_map(|&a| of_b.iter().map(move |&b| (a, b))).map(|(a, b)| again(gap, a, b)).collect();
    Some((parts, a_repeats.is_some() && b_repeats.is_some()))
}

/// The claims that show a gear clear of a rack it runs on, and the accuracy to ask them to. Turned by one tooth, with the
/// rack a pitch on, what repeats of the gear stands to the row carried on for ever as it did, so those two are searched over
/// one tooth (`drive`). What is added to the gear is asked against the rack, and the gear against what else the rack is, over
/// the whole motion.
pub(super) fn on_a_rack(v: &mut ModelView, claim: &Claim, opts: ClaimOptions) -> Option<(Vec<Claim>, f64)> {
    let (a, b, gap) = apart(claim)?;
    // The two apart by more than what the search tells, so outright: so little that teeth with any play are.
    let accuracy = claims::claim_accuracy(v, claim, opts.accuracy).min(1e-3);
    for (gear, rack) in [(a, b), (b, a)] {
        let Some((w, p)) = placed_alone(v, rack) else { continue };
        let Some((row, rest)) = row_and_rest(v, p.shape) else { continue };
        let (of_gear, Some(Order::Of(3..))) = repeating_part(v, gear) else { continue };
        let row = in_place(v, rack, w, &p.at, row)?;
        let mut parts = vec![Claim::Clearance(of_gear[0], row, gap.filter(|&d| d > 0.0).unwrap_or(2.0 * accuracy))];
        parts.extend(of_gear[1..].iter().map(|&boss| again(gap, boss, rack)));
        if let Some(rest) = rest {
            parts.push(again(gap, gear, in_place(v, rack, w, &p.at, rest)?));
        }
        return Some((parts, accuracy));
    }
    None
}

/// The two sides of a claim that they are apart, and by how much where it says.
fn apart(claim: &Claim) -> Option<(u32, u32, Option<f64>)> {
    match *claim {
        Claim::Disjoint(a, b) => Some((a, b, None)),
        Claim::Clearance(a, b, d) => Some((a, b, Some(d))),
        _ => None,
    }
}

fn again(gap: Option<f64>, a: u32, b: u32) -> Claim {
    gap.map_or(Claim::Disjoint(a, b), |d| Claim::Clearance(a, b, d))
}

/// `side` with `part` in the place of its placed shape `w`.
fn in_place(v: &mut ModelView, side: u32, w: u32, at: &Xf, part: u32) -> Option<u32> {
    let crate::Value::Field(world, _) = v.doc.to_world(&crate::Value::Field(part, None), at) else { return None };
    // (Rebuilt, it would no longer be seen to be placed.)
    Some(if side == w { world } else { v.doc.g.replace(side, &[(w, world)].into()) })
}

/// The one placed shape `side` is made of, where a larger one in its place makes `side` no smaller.
fn placed_alone(v: &mut ModelView, side: u32) -> Option<(u32, crate::Placed)> {
    let reached: std::collections::HashSet<u32> = v.doc.g.reachable(&[side]).into_iter().collect();
    let placed: Vec<(u32, crate::Placed)> = v.doc.placements().into_iter().filter(|(w, _)| reached.contains(w)).collect();
    // (One at the origin is not said to be placed.)
    if placed.is_empty() && !v.doc.g.depends_on_t(side) {
        return Some((side, crate::Placed { shape: side, at: v.doc.identity() }));
    }
    let outer: Vec<(u32, crate::Placed)> = placed.iter().filter(|(w, _)| !placed.iter().any(|(o, _)| o != w && v.doc.g.reachable(&[*o]).contains(w))).copied().collect();
    let [(w, p)] = outer[..] else { return None };
    // What it is cut from would shrink instead.
    read_through(&v.doc.g, &[side], w, |n| matches!(n, Node::Bin(BinOp::Min | BinOp::Max, ..) | Node::Tag(..))).then_some((w, p))
}

/// What `side` lies within: what of it repeats about its own axis, then what is added to that. `side` alone where it repeats
/// as it is, or nothing of it is seen to. And by what the first of them repeats.
fn repeating_part(v: &mut ModelView, side: u32) -> (Vec<u32>, Option<Order>) {
    let Some((w, p)) = placed_alone(v, side) else { return (vec![side], None) };
    let of = |v: &ModelView, shape: u32| Some(turn_symmetry(&v.doc.g, shape).order).filter(|&o| o != Order::Of(1));
    if let Some((core, added)) = most_alike(v, p.shape) {
        let placed: Option<Vec<u32>> = std::iter::once(core).chain(added).map(|part| in_place(v, side, w, &p.at, part)).collect();
        if let Some(parts) = placed {
            return (parts, of(v, core));
        }
    }
    (vec![side], of(v, p.shape))
}

/// Of a join (`join`), what is joined; else what bounds `n`. A mark on one thing stays on it.
fn operands(g: &ink_core::graph::Graph, join: bool, n: u32) -> Vec<u32> {
    match g.nodes[n as usize] {
        Node::Tag(_, a) | Node::Lipschitz(a, ..) => match &operands(g, join, a)[..] {
            [_] => vec![n],
            more => more.to_vec(),
        },
        Node::Bin(BinOp::Min, a, b) if join => [a, b].iter().flat_map(|&n| operands(g, join, n)).collect(),
        Node::Bin(BinOp::Max | BinOp::Emax, a, b) if !join => [a, b].iter().flat_map(|&n| operands(g, join, n)).collect(),
        _ => vec![n],
    }
}

/// `shape` as the solids it is joined from, and what is cut from them all.
fn solids(v: &mut ModelView, shape: u32) -> Option<(Vec<u32>, Vec<u32>)> {
    let cut = |g: &ink_core::graph::Graph, n: u32| match g.nodes[g.peel_tags(n) as usize] {
        Node::Un(UnOp::Neg, c) => Some(c),
        _ => None,
    };
    let bounds = operands(&v.doc.g, false, shape);
    let cuts = bounds.iter().filter_map(|&n| cut(&v.doc.g, n)).flat_map(|c| operands(&v.doc.g, true, c)).collect();
    let kept: Vec<u32> = bounds.into_iter().filter(|&n| cut(&v.doc.g, n).is_none()).collect();
    let whole = bounded_by(v, shape, &|n| kept.contains(&n))?;
    let solids = operands(&v.doc.g, true, whole);
    Some((solids, cuts))
}

/// `n` by those of its bounds alone that `keep` says, put together as they were; None where it says none.
fn bounded_by(v: &mut ModelView, n: u32, keep: &dyn Fn(u32) -> bool) -> Option<u32> {
    match v.doc.g.nodes[n as usize] {
        Node::Tag(_, a) | Node::Lipschitz(a, ..) if operands(&v.doc.g, false, n).len() > 1 => bounded_by(v, a, keep).map(|kept| if kept == a { n } else { kept }),
        Node::Bin(op @ (BinOp::Max | BinOp::Emax), a, b) => match (bounded_by(v, a, keep), bounded_by(v, b, keep)) {
            (Some(x), Some(y)) if (x, y) == (a, b) => Some(n),
            (Some(x), Some(y)) => Some(v.doc.g.bin(op, x, y)),
            (x, y) => x.or(y),
        },
        _ => keep(n).then_some(n),
    }
}

/// Any of `solids`, less every cut.
fn joined_less(v: &mut ModelView, solids: &[u32], cuts: &[u32]) -> Option<u32> {
    let whole = solids.iter().copied().reduce(|a, b| v.doc.g.min(a, b))?;
    Some(cuts.iter().fold(whole, |n, &c| {
        let out = v.doc.g.neg(c);
        v.doc.g.max(n, out)
    }))
}

/// `shape` as what of it repeats about its own z as its teeth do, and what is added to that: four lugs on a ring of 56 teeth,
/// or four holes in a wheel's web, leave it repeating four times a turn, and what stands for it by a tooth is less them. By
/// the most copies any one bound or cut of it has, exactly. None where all of it repeats so, or nothing does.
fn most_alike(v: &mut ModelView, shape: u32) -> Option<(u32, Option<u32>)> {
    let (solids, cuts) = solids(v, shape)?;
    let order = |v: &mut ModelView, n: u32| own_axis(&mut v.doc.g, n, 2).filter(|(at, s)| *at == [0.0; 3] && s.slack == 0.0).map(|(_, s)| s.order).filter(|&o| o != Order::Of(1));
    let bounds: Vec<Vec<(u32, Option<Order>)>> = solids.iter().map(|&s| operands(&v.doc.g, false, s).into_iter().map(|n| (n, order(v, n))).collect()).collect();
    let of_cuts: Vec<Option<Order>> = cuts.iter().map(|&c| order(v, c)).collect();
    // (A ring's teeth are cut.)
    let copies = bounds.iter().flatten().map(|b| b.1).chain(of_cuts.iter().copied());
    let most = copies.filter_map(|o| if let Some(Order::Of(n)) = o { Some(n) } else { None }).max();
    let alike = |o: Option<Order>| match (o, most) {
        (Some(Order::Every), _) => true,
        (Some(Order::Of(k)), Some(n)) => k % n == 0,
        _ => false,
    };
    let cut_teeth = !bounds.iter().flatten().any(|b| matches!(b.1, Some(Order::Of(_))));
    let (mut core, mut added, mut less) = (Vec::new(), Vec::new(), false);
    for (&solid, of) in solids.iter().zip(&bounds) {
        let kept: Vec<u32> = of.iter().filter(|b| alike(b.1)).map(|b| b.0).collect();
        let whole = kept.len() == of.len();
        // (Its teeth are worth more room than it takes, and so is what they are cut in; a boss bounded by something round is not.)
        if whole || of.iter().any(|b| alike(b.1) && (cut_teeth || b.1 != Some(Order::Every))) {
            core.push(bounded_by(v, solid, &|n| kept.contains(&n))?);
            less |= !whole;
        } else {
            added.push(solid);
        }
    }
    let own: Vec<u32> = cuts.iter().zip(&of_cuts).filter(|c| alike(*c.1)).map(|c| *c.0).collect();
    if !less && added.is_empty() && own.len() == cuts.len() {
        return None;
    }
    let core = joined_less(v, &core, &own)?;
    let repeats = turn_symmetry(&v.doc.g, core);
    let as_teeth = repeats.slack == 0.0 && repeats.order != Order::Of(1) && alike(Some(repeats.order));
    as_teeth.then(|| (core, joined_less(v, &added, &cuts)))
}

/// The pitch of a row without end along its own x, a rack's teeth: where every read of x is of `u - p floor(u / p)`, u being x
/// or its negative and a number more. As real numbers it is the same a pitch along, u / p being one more.
pub(super) fn row_pitch(v: &mut ModelView, shape: u32) -> Option<f64> {
    let x = v.doc.g.var(Var::X);
    let g = &v.doc.g;
    let along = |mut u: u32| loop {
        u = match g.nodes[u as usize] {
            _ if u == x => return true,
            Node::Un(UnOp::Neg, a) | Node::Tag(_, a) | Node::Real(a) => a,
            Node::Bin(BinOp::Add | BinOp::Sub, a, b) if !g.depends_on_spatial(b) => a,
            Node::Bin(BinOp::Add | BinOp::Sub, a, b) if !g.depends_on_spatial(a) => b,
            _ => return false,
        }
    };
    let less_pitches = |n: u32| {
        let Node::Bin(BinOp::Sub, u, k) = g.nodes[n as usize] else { return None };
        let Node::Bin(BinOp::Mul, a, b) = g.nodes[k as usize] else { return None };
        let (p, whole) = if let Some(p) = g.as_const(a) { (p, b) } else { (g.as_const(b)?, a) };
        let Node::Un(UnOp::Floor, q) = g.nodes[whole as usize] else { return None };
        let Node::Bin(BinOp::Div, w, by) = g.nodes[q as usize] else { return None };
        (w == u && g.as_const(by) == Some(p) && p.is_finite() && p > 0.0 && along(u)).then_some(p)
    };
    let found: Vec<(u32, f64)> = g.reachable(&[shape]).into_iter().filter_map(|n| Some((n, less_pitches(n)?))).collect();
    let pitch = found.first()?.1;
    if found.iter().any(|f| f.1 != pitch) || g.depends_on_t(shape) {
        return None;
    }
    let zero = v.doc.g.constant(0.0);
    let without = v.doc.g.replace(shape, &found.into_iter().map(|(n, _)| (n, zero)).collect());
    (!v.doc.g.depends_on(without, |v| v == Var::X)).then_some(pitch)
}

/// A rack as its row of teeth carried on for ever along x, which holds the row it has, ends and all, and what else it is
/// joined from. What bounds the row along x is left out of it, and every cut. None where it has no such row, or is one.
fn row_and_rest(v: &mut ModelView, shape: u32) -> Option<(u32, Option<u32>)> {
    let (solids, cuts) = solids(v, shape)?;
    let (at, row, bare) = solids.iter().enumerate().find_map(|(i, &solid)| {
        let bounds = operands(&v.doc.g, false, solid);
        let teeth: Vec<u32> = bounds.iter().copied().filter(|&n| row_pitch(v, n).is_some()).collect();
        let kept: Vec<u32> = bounds.iter().copied().filter(|n| teeth.contains(n) || !v.doc.g.depends_on(*n, |v| v == Var::X)).collect();
        (!teeth.is_empty()).then(|| Some((i, bounded_by(v, solid, &|n| kept.contains(&n))?, kept.len() == bounds.len()))).flatten()
    })?;
    row_pitch(v, row)?;
    let others: Vec<u32> = solids.iter().enumerate().filter(|s| s.0 != at).map(|s| *s.1).collect();
    (!(bare && others.is_empty() && cuts.is_empty())).then(|| (row, joined_less(v, &others, &cuts)))
}
