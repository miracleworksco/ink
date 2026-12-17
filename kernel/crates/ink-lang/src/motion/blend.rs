//! A blended shape taken apart into shapes that together contain it.
//!
//! std's smooth-union is s = min(m, m - c w^2), m = min(a, b),
//! w = max(0, 1 - |a - b| / k), c = k / 4: the union of a and b, and between
//! them the blend, which adds material only outside both and only where they
//! are within k of each other. Take a point inside s (s < 0) and inside
//! neither part (m >= 0). Then c w^2 > m >= 0, so w > 0 and |a - b| < k; w is
//! in 0..1, so w^2 <= w and
//!
//!   m + (c / k) |a - b| - c  =  m - c w  <=  m - c w^2  =  s  <  0.
//!
//! With p + q = 1 and 0 <= q <= min(c / k, 1/2), m + q |a - b| is
//! min(p a + q b, p b + q a). So with any e > 0 the point is inside
//!
//!   zone = max(min(p a + q b, p b + q a) - c, |a - b| - k, -(m + e)),
//!
//! each of the three below 0 there, and the shape of s lies in a's, b's and
//! the zone's together: each a member. The zone is the blend's square read as
//! its chord, kept to where a and b are within k of each other and no deeper
//! than e inside them. It reads a and b as they are (a blend inside one is
//! that part's own value), each once in each sum, so its slope is bounded by
//! theirs and a box far from where they meet drops it. A union's members are
//! its parts' members; under an intersection each member is cut by what it is
//! intersected with. Only these are taken apart: a shape grown, shrunk or cut
//! from another is one member, whole.

use super::*;

pub(super) const BLEND_MEMBERS: &str = "asked of each member of its blended unions in turn, and of each smooth union's blend as a member of its own (where its two parts are within the blend's width of each other, read as their chord): together they contain the shape, so clear of each is clear of it";

struct Blend {
    a: u32,
    b: u32,
    k: interval::I,
    c: interval::I,
}

fn bare(g: &ink_core::graph::Graph, mut n: u32) -> u32 {
    while let Node::Tag(_, a) = g.nodes[n as usize] {
        n = a;
    }
    n
}

/// The real number a constant stands for, enclosed.
fn number(g: &ink_core::graph::Graph, n: u32) -> Option<interval::I> {
    let n = bare(g, n);
    let band = match g.nodes[n as usize] {
        Node::Real(a) => g.real_value(a)?.band,
        Node::Const(_) => g.real_value(n)?.band,
        Node::Within(..) => g.enclosed_constant(n)?.1,
        _ => return None,
    };
    (band.lo.is_finite() && band.hi.is_finite()).then_some(band)
}

fn is(g: &ink_core::graph::Graph, n: u32, x: f64) -> bool {
    number(g, n).is_some_and(|b| b.lo == x && b.hi == x)
}

/// n as min(m, m - c w^2) with m = min(a, b) and w = max(0, 1 - |a - b| / k), each
/// node the one the other names: nothing else is a blend.
fn blend(g: &ink_core::graph::Graph, n: u32) -> Option<Blend> {
    let either = |n: u32, op: BinOp| match g.nodes[n as usize] {
        Node::Bin(o, x, y) if o == op => Some([(x, y), (y, x)]),
        _ => None,
    };
    either(n, BinOp::Min)?.into_iter().find_map(|(m, blended)| {
        let Node::Bin(BinOp::Min, a, b) = g.nodes[m as usize] else { return None };
        let Node::Bin(BinOp::Sub, from, less) = g.nodes[bare(g, blended) as usize] else { return None };
        if from != m {
            return None;
        }
        // c w^2 as a product of numbers and one square, in any order.
        let (mut c, mut w, mut factors) = (interval::I::point(1.0), None, vec![less]);
        while let Some(f) = factors.pop() {
            match g.nodes[f as usize] {
                Node::Bin(BinOp::Mul, x, y) => factors.extend([x, y]),
                Node::Un(UnOp::Square, x) if w.is_none() => w = Some(x),
                _ => c = interval::mul_o(c, number(g, f)?),
            }
        }
        let ramp = either(w?, BinOp::Max)?.into_iter().find_map(|(zero, ramp)| is(g, zero, 0.0).then_some(ramp))?;
        let Node::Bin(BinOp::Sub, one, over) = g.nodes[ramp as usize] else { return None };
        let Node::Bin(BinOp::Div, apart, k) = g.nodes[over as usize] else { return None };
        let Node::Un(UnOp::Abs, d) = g.nodes[apart as usize] else { return None };
        let Node::Bin(BinOp::Sub, p, q) = g.nodes[d as usize] else { return None };
        let k = number(g, k)?;
        let parts = (p, q) == (a, b) || (p, q) == (b, a);
        (is(g, one, 1.0) && parts && k.lo > 0.0 && c.lo >= 0.0 && c.hi.is_finite()).then_some(Blend { a, b, k, c })
    })
}

/// A blend's zone (the module's note): k the widest and c the most they can be
/// within their bounds, q no more than the least c / k can be and a multiple of
/// 2^-20, so that p = 1 - q is that number exactly. Where c is 0 nothing is added,
/// and the zone is empty.
fn zone(g: &mut ink_core::graph::Graph, b: &Blend) -> u32 {
    const STEPS: f64 = (1u32 << 20) as f64;
    let q = ((b.c.lo / b.k.hi).next_down().clamp(0.0, 0.5) * STEPS).floor() / STEPS;
    let (p, q, c, k) = (g.constant(1.0 - q), g.constant(q), g.constant(b.c.hi), g.constant(b.k.hi));
    let weighted = |g: &mut ink_core::graph::Graph, x: u32, y: u32| {
        let (px, qy) = (g.mul(p, x), g.mul(q, y));
        g.add(px, qy)
    };
    let (ab, ba) = (weighted(g, b.a, b.b), weighted(g, b.b, b.a));
    let chord = g.min(ab, ba);
    let chord = g.sub(chord, c);
    let d = g.sub(b.a, b.b);
    let apart = g.un(UnOp::Abs, d);
    let near = g.sub(apart, k);
    // e = c / 16 (k / 64 of std's): any depth above 0 keeps the parts' own faces in,
    // and none at all drops the blend where both parts are 0, where it is -c: so
    // never less than the least size a model's number has (the graph's `wild`),
    // whatever a float makes of a c under it.
    let (m, e) = (g.min(b.a, b.b), g.constant((b.c.hi / 16.0).max(1e-100)));
    let skin = g.add(m, e);
    let outside = g.neg(skin);
    let zone = g.max(chord, near);
    g.max(zone, outside)
}

/// Whether min, max and names lead from f to a blend.
fn blended(g: &ink_core::graph::Graph, f: u32) -> bool {
    let (mut seen, mut todo) = (std::collections::HashSet::new(), vec![f]);
    while let Some(n) = todo.pop() {
        if !seen.insert(n) {
            continue;
        }
        match g.nodes[n as usize] {
            _ if blend(g, n).is_some() => return true,
            Node::Bin(BinOp::Min | BinOp::Max, a, b) => todo.extend([a, b]),
            Node::Tag(_, a) => todo.push(a),
            _ => {}
        }
    }
    false
}

const MEMBERS: usize = 64;

const MEMBER_DEPTH: usize = 64;

/// Fields whose shapes together contain f's: a union's members, each blend's two
/// parts and its zone, every one under the intersections it is in. None past
/// MEMBERS of them.
fn members(g: &mut ink_core::graph::Graph, f: u32, depth: usize) -> Option<Vec<u32>> {
    let (mut out, mut todo) = (Vec::new(), vec![f]);
    while let Some(n) = todo.pop() {
        if out.len() + todo.len() > MEMBERS {
            return None;
        }
        match (blend(g, n), g.nodes[n as usize]) {
            (Some(b), _) => {
                out.push(zone(g, &b));
                todo.extend([b.a, b.b]);
            }
            (None, Node::Bin(BinOp::Min, a, b)) => todo.extend([a, b]),
            (None, Node::Tag(_, a)) => todo.push(a),
            (None, Node::Bin(BinOp::Max, a, b)) if depth > 0 && blended(g, n) => {
                let (ma, mb) = (members(g, a, depth - 1)?, members(g, b, depth - 1)?);
                if ma.len() * mb.len() > MEMBERS {
                    return None;
                }
                for &x in &ma {
                    out.extend(mb.iter().map(|&y| g.max(x, y)));
                }
            }
            _ => out.push(n),
        }
    }
    (out.len() <= MEMBERS).then_some(out)
}

/// A side's members as placed: the one instance it is made of taken apart in its
/// own frame and placed again, so each still rides the frame and turns with it.
fn side_members(v: &mut ModelView, side: u32) -> Option<Vec<u32>> {
    let reached: std::collections::HashSet<u32> = v.doc.g.reachable(&[side]).into_iter().collect();
    let placed: Vec<(u32, crate::Placed)> = v.doc.placements().into_iter().filter(|(w, _)| reached.contains(w)).collect();
    let outer: Vec<(u32, crate::Placed)> = placed.iter().filter(|(w, _)| !placed.iter().any(|(o, _)| o != w && v.doc.g.reachable(&[*o]).contains(w))).copied().collect();
    // The side is the instance alone, under names: a member placed is the side's.
    let alone = |g: &ink_core::graph::Graph, w: u32| {
        let mut n = side;
        while let (Node::Tag(_, inner), true) = (g.nodes[n as usize], n != w) {
            n = inner;
        }
        n == w
    };
    let (shape, placed) = match outer[..] {
        [] => (side, None),
        [(w, p)] if alone(&v.doc.g, w) => (p.shape, Some((w, p.at))),
        _ => return None,
    };
    if !blended(&v.doc.g, shape) {
        return Some(vec![side]);
    }
    let parts = members(&mut v.doc.g, shape, MEMBER_DEPTH)?;
    let Some((w, at)) = placed else { return Some(parts) };
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let crate::Value::Field(world, _) = v.doc.to_world(&crate::Value::Field(part, None), &at) else { return None };
        out.push(v.doc.g.replace(side, &[(w, world)].into()));
    }
    Some(out)
}

/// The claim asked of each pair of its two shapes' members (`members`): all
/// holding is it holding, a clearance as each is, shapes apart only where each
/// pair is apart outright (two overlaps each under the accuracy can make one
/// over it). None where neither side reads a blend, or there are too many.
pub(super) fn blend_members(v: &mut ModelView, claim: &Claim) -> Option<Vec<Claim>> {
    let (a, b, again): (u32, u32, &dyn Fn(u32, u32) -> Claim) = match *claim {
        Claim::Disjoint(a, b) => (a, b, &Claim::Disjoint),
        Claim::Clearance(a, b, d) => (a, b, &move |a, b| Claim::Clearance(a, b, d)),
        _ => return None,
    };
    // Min, max and names lead to a placed shape's blend as they do to its own.
    if !blended(&v.doc.g, a) && !blended(&v.doc.g, b) {
        return None;
    }
    let (ma, mb) = (side_members(v, a)?, side_members(v, b)?);
    if (ma[..] == [a] && mb[..] == [b]) || ma.len() * mb.len() > MEMBERS {
        return None;
    }
    Some(ma.iter().flat_map(|&x| mb.iter().map(move |&y| again(x, y))).collect())
}
