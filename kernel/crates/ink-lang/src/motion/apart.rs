//! A claim that keeps many things clear of each other (a belt of a whole machine) joins what stands still to what is
//! carried along, and no one frame sees both at rest. Asked of what moves together, a group at a time, each has a frame
//! of its own. All of them apart is the whole apart.

use super::*;

/// Claims one may be asked as at most: groups of one side times groups of the other.
const MOST: usize = 12;

const APART: &str = "asked of what moves together, a group of its parts at a time: each group is clear";

/// The claim asked of each pair of its two sides' groups. Every one holding is it holding, and one that fails breaks it
/// at the same moment. None where there is but one pair, or where one is left open: the whole is asked as it is.
pub(super) fn by_motion(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let (a, b) = match *claim {
        Claim::Disjoint(a, b) => (a, b),
        Claim::Clearance(a, b, gap) if gap > 0.0 => (a, b),
        _ => return Ok(None),
    };
    let (ga, gb) = (groups(v, a), groups(v, b));
    if ga.len() * gb.len() < 2 || ga.len() * gb.len() > MOST {
        return Ok(None);
    }
    // Shapes apart only to the accuracy, each a little into the next, may be deeper in together.
    let outright = matches!(claim, Claim::Disjoint(..));
    let mut held = None;
    for &a in &ga {
        for &b in &gb {
            let part = match *claim {
                Claim::Clearance(_, _, gap) => Claim::Clearance(a, b, gap),
                _ => Claim::Disjoint(a, b),
            };
            let c = claims::check(v, part, None, ClaimOptions { beside: false, ..opts })?;
            match c.status {
                Status::Holds if holds_throughout(&c) && (!outright || c.held == Some(claims::Held::Outright)) => held = Some(c),
                Status::Fails if c.accuracy.is_some() => return Ok(Some(c)),
                _ => return Ok(None),
            }
        }
    }
    // The last may be of two that stand still, asked at a moment: all together are of the whole span.
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Ok(held.map(|c| Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), note: Some(APART), ..c }))
}

/// The members of a union, joined again by what moves them: all that stands still, then each motion's own. Parts told
/// apart that ride together cost a claim more, and no more: every pair of groups is asked.
pub(super) fn groups(v: &mut ModelView, f: u32) -> Vec<u32> {
    let (mut found, mut stack): (std::collections::BTreeMap<Vec<u32>, Vec<u32>>, _) = (Default::default(), vec![f]);
    while let Some(n) = stack.pop() {
        let g = &v.doc.g;
        let key = match v.doc.placement_of(n) {
            _ if !g.depends_on_t(n) => vec![],
            Some(p) if !g.depends_on_t(p.shape) => drives(g, &p.at),
            _ => vec![n],
        };
        match g.nodes[n as usize] {
            Node::Bin(BinOp::Min, a, b) if key == [n] => stack.extend([b, a]),
            Node::Tag(_, a) if key == [n] && matches!(g.nodes[a as usize], Node::Bin(BinOp::Min, ..)) => stack.push(a),
            _ => found.entry(key).or_default().push(n),
        }
    }
    let groups: Vec<Vec<u32>> = found.into_values().collect();
    groups.into_iter().filter_map(|g| g.into_iter().reduce(|a, b| v.doc.g.min(a, b))).collect()
}

/// What a place reads of t, without the fixed offsets and factors that tell one part of a carriage from the next.
fn drives(g: &ink_core::graph::Graph, at: &Xf) -> Vec<u32> {
    let mut stack: Vec<u32> = at.entries().into_iter().filter(|&n| g.depends_on_t(n)).collect();
    let mut found = Vec::new();
    while let Some(n) = stack.pop() {
        match g.nodes[n as usize] {
            Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, a, b) if g.depends_on_t(a) != g.depends_on_t(b) => stack.push(if g.depends_on_t(a) { a } else { b }),
            Node::Bin(BinOp::Add | BinOp::Sub, a, b) => stack.extend([a, b]),
            Node::Un(UnOp::Neg, a) => stack.push(a),
            _ => found.push(n),
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// A stationary part can be close only to what enters its box grown by
/// the gap. Check the moving members of a union over the entire span,
/// then ask the stationary remainder once, keeping its evidence.
pub(super) fn distant(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let Claim::Clearance(a, b, gap) = *claim else { return Ok(None) };
    let g = &v.doc.g;
    let (fixed, mut union) = match (g.depends_on_t(a), g.depends_on_t(b)) {
        (false, true) => (a, b),
        (true, false) => (b, a),
        _ => return Ok(None),
    };
    while let Node::Tag(_, inner) = g.nodes[union as usize] {
        union = inner;
    }
    if !(gap > 0.) || !matches!(g.nodes[union as usize], Node::Bin(BinOp::Min, ..)) || combined::reads_untrusted_solves(v, &[a, b]) {
        return Ok(None);
    }
    let rest = over_bands(v, &[a, b], |v, _| {
        let (lo, hi, _) = v.whole(fixed).then(|| v.bounds_checked(fixed).ok().flatten()).flatten()?;
        let region = std::array::from_fn(|i| interval::I::new((lo[i] - gap).next_down(), (hi[i] + gap).next_up()));
        let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
        let mut stack = vec![union];
        let mut still = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = stack.pop() {
            if ink_kernel::stop::reached() {
                return None;
            }
            if !seen.insert(n) {
                continue;
            }
            let g = &v.doc.g;
            if !g.depends_on_t(n) {
                still.push(n);
            } else if let Node::Bin(BinOp::Min, a, b) = g.nodes[n as usize] {
                stack.extend([b, a]);
            } else if !ink_core::eval::eval_interval(&Tape::new(g, n), &over, region, None).none_inside() && outside(v, n, &over, region) != Some(true) {
                return None;
            }
        }
        still.into_iter().reduce(|a, b| v.doc.g.min(a, b))
    });
    let Some(rest) = rest else { return Ok(None) };
    let sub = if fixed == a { Claim::Clearance(a, rest, gap) } else { Claim::Clearance(rest, b, gap) };
    let c = claims::check(v, sub, None, opts)?;
    if !holds_throughout(&c) {
        return Ok(None);
    }
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Ok(Some(Check {
        motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }),
        note: Some("the moving parts stay outside the required gap and the stationary parts are clear"),
        ..c
    }))
}

/// A rotating member can stay far away while its local coordinate
/// intervals include the origin. Carry its own box through the turn.
fn outside(v: &mut ModelView, n: u32, over: &Ctx, region: [interval::I; 3]) -> Option<bool> {
    let crate::Placed { shape, at, .. } = v.doc.placement_of(n)?;
    let g = &v.doc.g;
    if g.depends_on_t(shape) || at.entries().iter().any(|&x| g.depends_on_spatial(x)) {
        return None;
    }
    let mut reads = at.entries().to_vec();
    reads.push(shape);
    if combined::reads_untrusted_solves(v, &reads) || !claims::banded_reads(v, &reads).is_empty() {
        return None;
    }
    let slack = ink_kernel::rigid::turn_bounds(g, &at.r, over).and_then(|t| t.slack());
    let sweep = Sweep { r: at.r, t: at.t, slack };
    let (lo, hi, _) = v.whole(shape).then(|| v.bounds_checked(shape).ok().flatten()).flatten()?;
    // A wide box already clear of the gap needs no finer time slices.
    // If it reaches the gap, try the tighter sweep before giving up.
    for refine in [false, true] {
        let pieces = swept(&v.doc.g, over, &sweep, (lo, hi), over.t_span?, refine)?;
        if pieces.iter().all(|(_, (lo, hi))| (0..3).any(|i| lo[i] > region[i].hi || hi[i] < region[i].lo)) {
            return Some(true);
        }
    }
    Some(false)
}
