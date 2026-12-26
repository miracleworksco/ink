//! A field that reads t through several drives, read again through one
//! combination of them: a belt whose route runs from a head moved by two
//! motors, whose teeth at a wheel pass with x - y alone.
//!
//! Every node of the claim is read as a polynomial of atoms with bounds for
//! coefficients, true at every point of a region and every moment of the span:
//! the three coordinates, t, and each node that is no polynomial (a sine, a
//! max neither side of which wins, the fraction a floor takes off), which is an
//! atom of its own with the range its operation gives. Sums and products are
//! taken term by term, so what cancels in real numbers cancels here: an arc's
//! start station, a running sum of spans that each read x and y, less the
//! point it is read at. Where real numbers make a node simpler than its
//! operation says, it is read so, the difference bounded:
//!
//! - min, max, abs and a select whose sides the bounds order are the side
//!   that wins (a route's far pieces, a run's cut at its far end);
//! - floor(e) is e less a fraction in 0..1 (so mod(a, p) is p times one);
//! - a square root of P that reads no coordinate is |Q| with P = Q^2 + R, Q
//!   of one sign and |R| <= r: within r / sqrt(min Q^2 - r) of it;
//! - a quotient N / D of such forms is c with N = c D + R: within the bounds
//!   of R / D of it (a run's unit direction);
//! - any such form whose range is narrow is that range (an arc's sweep).
//!
//! A form is the node's value only as the evaluator computes it, so three things
//! are never taken for a number of real arithmetic:
//!
//! - a node of constants and of params that are each one number is the float the
//!   evaluator computes for it (`floats`), whatever real numbers would make of
//!   its sums: (A + 4) - A is 0 where A + 4 rounds to A;
//! - an atom whose range has no finite bounds (a logarithm at 0, a quotient
//!   whose divisor may be 0) is in no sum or product, so it never cancels: two
//!   infinities do not;
//! - every sum, product and quotient is its form to within one rounding of its
//!   result, which the form is widened by (`rounded`), and a form whose range
//!   has no finite bounds (an operation that may overflow) is no form.
//!
//! A param read within a band its claim has yet to range (an allowance on the
//! shape built) is no number either: it is read ranged over the band
//! (`over_bands`), an atom written as itself, so the claim asked still ranges
//! it.
//!
//! A bound that takes the place of a value varies only with t, never across
//! space: it is written as a number within its bounds, which a search ranges
//! over whole at every box. So the written field at a point and a moment is
//! the field's own for one value of those numbers, and what a search shows
//! for every value of them it shows of the field. Only a yes is taken from
//! it: a point found is one value of them, not the field's.
//!
//! The claim is then written again. A node that reads no t is itself. A node
//! whose form reads no t, or reads it plainly (the combination
//! U = sum of a_i drive_i alone, to the first power, a node of the graph, and
//! each term varying across space through one thing at most), is written from
//! the form, one drive replaced by U: what is left of the other drives is
//! bounded over their ranges (`smear`, refused past a small share of the
//! accuracy: a looser reading would settle nothing). Every other node is
//! built again from its written parts, so the shapes the kernel bounds as such
//! stay as they are built: a remainder a - p floor(a / p), degrees turned to
//! radians, a sum of squares under its root. The result reads t through U
//! alone (or not at all) and is asked as a single drive is, over one period
//! of U: the period reader shows the period, of what is written, itself.

use super::*;
use interval::I;
use std::collections::HashMap;

pub(super) const COMBINED: &str = "asked of its fields read again where they meet (a belt's route near one wheel or jaw, in the frame that rides it): there every read of t passes through one combination of the drives, or none, each sum cancelled and each quotient and root read as the number it is, within bounds the search ranges over";

mod reading;
mod unturned;
mod writing;

use reading::*;
#[cfg(test)]
pub(super) use unturned::shape_rounding;
use unturned::*;
use writing::*;

/// The most nodes a value is read through for its range: a claim's own arithmetic,
/// not a shape's field probed at a point.
const VALUE_NODES: usize = 4096;

/// Bounds of a value over the whole scope asked (`v.ctx`: every ranged param, and
/// t over its span), read as a field's nodes are read here: each node a polynomial
/// of atoms with bounds for coefficients, sums and products taken term by term, so
/// what cancels in real numbers cancels (a speed less the same speed through a
/// gear ratio and back), each operation widened by its rounding and each atom
/// ranged over the whole scope. Terms cancel only between atoms with finite
/// ranges, and a node of fixed numbers is the float the evaluator computes. The
/// bounds hold of the value at every point of the scope, however wide: a search
/// that halves the scope finds the same cancellation only piece by piece.
///
/// None where the value reads a solve's params (their spans are no free ranges),
/// more nodes than a claim's own arithmetic, or no finite bounds come of it.
pub(crate) fn value_range(v: &ModelView, f: u32) -> Option<I> {
    if !v.doc.solves_read(&[f]).is_empty() {
        return None;
    }
    let g = &v.doc.g;
    let nodes = g.reachable(&[f]);
    let derived = |n: &u32| matches!(g.nodes[*n as usize], Node::Var(Var::Param(k)) if v.ctx.p_spans.is_derived(k));
    if nodes.len() > VALUE_NODES || nodes.iter().any(derived) {
        return None;
    }
    let mut r = Reading::default();
    r.rates = true;
    let span = v.ctx.t_span.unwrap_or((v.ctx.t, v.ctx.t));
    for n in nodes {
        running().ok()?;
        r.read(g, &v.ctx, n, &[I::point(0.0); 3], span);
    }
    let range = r.fine(&r.forms.get(&f)?.0);
    finite(range).then_some(range)
}

/// Whether to keep evaluating: until a deadline is reached.
fn running() -> Result<(), ()> {
    if ink_kernel::stop::reached() { Err(()) } else { Ok(()) }
}

/// A seed for a band's node, the same for the same parts.
fn seed(parts: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// Every side of the box a finite range, its ends in order.
fn proper(b: &[I; 3]) -> bool {
    b.iter().all(|&x| finite(x) && x.lo <= x.hi)
}

/// The min (or max) of these operands is the value of the whole node. Only
/// names and the same associative operation can be crossed.
fn operands(g: &ink_core::graph::Graph, root: u32, op: BinOp) -> Vec<u32> {
    let mut stack = vec![root];
    let mut seen = std::collections::HashSet::new();
    let mut leaves = Vec::new();
    while let Some(n) = stack.pop() {
        if seen.insert(n) {
            match g.nodes[n as usize] {
                Node::Tag(_, a) => stack.push(a),
                Node::Bin(o, a, b) if o == op => stack.extend([b, a]),
                _ => leaves.push(n),
            }
        }
    }
    leaves
}

/// On each closed time slice, just one face of a max needs to exceed the
/// cutoff throughout the spatial box. Check the model enclosure (including
/// Within bands) and the point evaluator, which rounds its intermediates.
/// A non-finite intermediate or a tie supplies no certificate.
fn above(faces: &[Tape], over: &Ctx, region: [I; 3], cutoff: f64, depth: u8, values: &mut Vec<I>) -> bool {
    use ink_core::eval::{eval_interval_clamped_while, eval_interval_rounded_while};
    if ink_kernel::stop::reached() {
        return false;
    }
    let greater = |bound: Result<Option<I>, ()>, values: &[I]| matches!(bound, Ok(Some(b)) if b.lo > cutoff) && values.iter().all(|b| finite(*b) && b.lo <= b.hi);
    if faces.iter().any(|tape| {
        greater(eval_interval_clamped_while(tape, over, region, &[], values, running), values)
            && greater(eval_interval_rounded_while(tape, over, region, &[], values, running), values)
    }) {
        return true;
    }
    let (lo, hi) = over.t_span.expect("a ranged motion");
    let mid = ink_core::eval::span_mid((lo, hi));
    depth > 0
        && lo < mid
        && mid < hi
        && [(lo, mid), (mid, hi)].into_iter().all(|span| {
            let slice = Ctx { t_span: Some(span), t: ink_core::eval::span_mid(span), ..over.clone() };
            above(faces, &slice, region, cutoff, depth - 1, values)
        })
}

/// min(cutoff, field) has the same solid for a positive cutoff and is
/// everywhere <= field. Eliminate a member only when this extra operand
/// strictly beats it on every point and moment. Capping the surviving union
/// keeps the rewritten field conservative even where the removed member
/// would have been the smallest positive value.
pub(super) fn near_pieces(g: &mut ink_core::graph::Graph, ctx: &Ctx, region: [I; 3], field: u32, cutoff: f64) -> Option<u32> {
    const MAX_HALVINGS: u8 = 6;
    if !(cutoff > 0.0 && cutoff.is_finite()) {
        return None;
    }
    let members = operands(g, field, BinOp::Min);
    if members.len() < 2 {
        return None;
    }
    let mut keep = Vec::new();
    let mut values = Vec::new();
    for &n in &members {
        let mut faces: Vec<_> = operands(g, n, BinOp::Max).into_iter().map(|p| Tape::new(g, p)).collect();
        faces.sort_by_key(Tape::len);
        if !above(&faces, ctx, region, cutoff, MAX_HALVINGS, &mut values) {
            keep.push(n);
        }
    }
    (keep.len() < members.len()).then(|| {
        let cap = g.constant(cutoff);
        let near = keep.into_iter().fold(cap, |a, b| g.min(a, b));
        g.with_reads_of(near, field)
    })
}

/// True if `roots` (directly or through derived `p_spans` sources) read any
/// solver whose value in `v.ctx.params` cannot be trusted as constant over
/// `span`: time-varying, resting on a ranged or allowance parameter, unmeasured
/// on-demand, or refused.
pub(super) fn reads_untrusted_solves(v: &ModelView, roots: &[u32]) -> bool {
    if v.doc.solves.is_empty() {
        return false;
    }
    let mut ks = v.doc.params_read(roots);
    let mut extra = Vec::new();
    for &k in &ks {
        for s in v.ctx.p_spans.sources(k as u32) {
            let s = s as usize;
            if !ks.contains(&s) && !extra.contains(&s) {
                extra.push(s);
            }
        }
    }
    ks.extend(extra);
    let solves = v.doc.solves_under(&ks);
    if solves.is_empty() {
        return false;
    }
    let follow = v.doc.follow();
    let has_allowance = |r: usize| v.doc.allowances.iter().any(|&(k, w)| k == r && w != 0.0);
    solves.iter().any(|&i| {
        let s = &v.doc.solves[i];
        s.on_t
            || !v.doc.provided_always(i)
            || (s.on_demand && !v.unsolved.is_empty())
            || v.unsolved.iter().any(|(u, _)| *u == i)
            || follow.rests_on(i).iter().any(|&r| v.ctx.p_spans.get(r as u32).is_some() || has_allowance(r))
    })
}

/// The claim written again of fields that read t through one combination of its
/// drives (and that combination's node, the drive to try first), in the frame
/// its placed side's translation rides. None where it is not a moving field
/// against one placed instance, or no combination carries it.
pub(super) fn combined(v: &mut ModelView, claim: &Claim, span: (f64, f64), tol: f64) -> Option<(Claim, Option<u32>)> {
    let roots = v.doc.claim_roots(claim);
    if reads_untrusted_solves(v, &roots) {
        return None;
    }
    over_bands(v, &roots, |v, banded| combined_over(v, claim, span, tol, banded))
}

fn combined_over(v: &mut ModelView, claim: &Claim, span: (f64, f64), tol: f64, banded: &[u32]) -> Option<(Claim, Option<u32>)> {
    let (a, b, gap) = match *claim {
        Claim::Disjoint(a, b) => (a, b, 0.0),
        Claim::Clearance(a, b, d) if d > 0.0 => (a, b, d),
        _ => return None,
    };
    let again = |a: u32, b: u32| if gap > 0.0 { Claim::Clearance(a, b, gap) } else { Claim::Disjoint(a, b) };
    for (field, side, first) in [(a, b, true), (b, a, false)] {
        if ink_kernel::stop::reached() {
            return None;
        }
        if !own_field_moves(v, field) {
            continue;
        }
        let reached: std::collections::HashSet<u32> = v.doc.g.reachable(&[side]).into_iter().collect();
        let placed: Vec<(u32, crate::Placed)> = v.doc.placements().into_iter().filter(|(w, _)| reached.contains(w)).collect();
        let outer: Vec<(u32, crate::Placed)> = placed.iter().filter(|(w, _)| !placed.iter().any(|(o, _)| o != w && v.doc.g.reachable(&[*o]).contains(w))).copied().collect();
        let [(w, p)] = outer[..] else { continue };
        // The side is the instance alone (under names): nothing else of it stays where it was.
        let mut bare = side;
        while let (Node::Tag(_, inner), true) = (v.doc.g.nodes[bare as usize], bare != w) {
            bare = inner;
        }
        // Its bounds are the region's: an instance a band may grow has none to cut the field to.
        if bare != w || v.doc.g.depends_on(p.shape, |x| x == Var::T || matches!(x, Var::Param(k) if banded.contains(&k) || v.ctx.p_spans.get(k).is_some())) {
            continue;
        }
        let placement_nodes: Vec<u32> = std::iter::once(p.shape).chain(p.at.t).chain(p.at.r.into_iter().flatten()).collect();
        if reads_untrusted_solves(v, &placement_nodes) {
            continue;
        }
        let Some((lo, hi, _)) = v.whole(p.shape).then(|| v.bounds(p.shape)).flatten() else { continue };
        // The field in the frame that rides the instance's translation.
        let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
        let spatial = |n| v.doc.g.depends_on_spatial(n);
        if p.at.t.iter().chain(p.at.r.iter().flatten()).any(|&n| spatial(n)) || !ink_kernel::rigid::finite_over(&v.doc.g, &p.at.t, &over) {
            continue;
        }
        let ride: Vec<(Var, u32)> = [Var::X, Var::Y, Var::Z]
            .into_iter()
            .zip(p.at.t)
            .map(|(x, t)| {
                let at = v.doc.g.var(x);
                (x, v.doc.g.add(at, t))
            })
            .collect();
        let riding = v.doc.g.subst(field, &ride);
        let grow = interval::add_up(interval::add_up(gap, interval::mul_up(4.0, tol)), 1e-6 * (1.0 + ink_kernel::query::max_extent(lo, hi)));
        // A solid invariant under every turn about its z axis has the same
        // real field throughout a proper z rotation. Drop the spin only once
        // the rotation and shape rounding errors over the rotated box are both
        // bounded within a small slack, and keep the rotated box for pruning.
        let identity = v.doc.identity();
        let (rotation, region, slack) = match unturned(&v.doc.g, p, &identity, (lo, hi), (grow, tol), &over) {
            Some((region, slack)) => (identity.r, region, Some(slack)),
            None => {
                let Some(region) = rotated_region(&v.doc.g, p, &identity, (lo, hi), grow, &over) else {
                    continue;
                };
                (p.at.r, region, None)
            }
        };
        let turn: Vec<u32> = rotation.iter().flatten().copied().collect();
        if !region.iter().all(|x| finite(*x)) {
            continue;
        }
        for prune in [false, true] {
            let riding = if prune {
                let Some(local) = near_pieces(&mut v.doc.g, &over, region, riding, grow) else { break };
                local
            } else {
                riding
            };
            if let Some((field, at, node)) = write_local(v, riding, &turn, &over, region, span, tol) {
                let local_shape = match slack {
                    Some(e) if e > 0.0 => {
                        let band = v.doc.g.within(-e, e, 0.0, seed(("unturned", p.shape, e.to_bits())));
                        v.doc.g.add(p.shape, band)
                    }
                    _ => p.shape,
                };
                let crate::Value::Field(world, _) = v.doc.to_world(&crate::Value::Field(local_shape, None), &at) else { return None };
                let world = v.doc.g.replace(side, &[(w, world)].into());
                return Some((if first { again(field, world) } else { again(world, field) }, node));
            }
        }
    }
    None
}

/// A field read again in the frame that rides a travelling origin: at the point `at` + q for q in `region` (its
/// z turned over where `flip`), `at` reading no coordinate. What the field and the origin share is cancelled as
/// real numbers are, each bound that takes a value's place a band the written field keeps (`write_local`), so
/// over the region and every moment of the span the written field's bounds hold the field's values there. It
/// reads t as it did, through one combination of the drives at most (t itself is one), no stair folded: the
/// bounds are for one who ranges t, not for a search over a period. None where no such writing is found.
pub(super) fn riding(v: &mut ModelView, field: u32, at: [u32; 3], flip: bool, region: [I; 3], span: (f64, f64)) -> Option<u32> {
    let roots: Vec<u32> = std::iter::once(field).chain(at).collect();
    if reads_untrusted_solves(v, &roots) {
        return None;
    }
    let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
    let g = &mut v.doc.g;
    if at.iter().any(|&n| g.depends_on_spatial(n)) || !ink_kernel::rigid::finite_over(g, &at, &over) || !proper(&region) {
        return None;
    }
    let ride: Vec<(Var, u32)> = [Var::X, Var::Y, Var::Z]
        .into_iter()
        .zip(at)
        .map(|(x, t)| {
            let q = g.var(x);
            let q = if flip && x == Var::Z { g.neg(q) } else { q };
            (x, g.add(q, t))
        })
        .collect();
    let riding = g.subst(field, &ride);
    let tol = v.accuracy();
    write_as(v, riding, &[], &over, region, span, tol, false).map(|w| w.0)
}

fn write_local(v: &mut ModelView, riding: u32, turn: &[u32], over: &Ctx, region: [I; 3], span: (f64, f64), tol: f64) -> Option<(u32, Xf, Option<u32>)> {
    write_as(v, riding, turn, over, region, span, tol, true)
}

/// `periodic`: written for a search over one period of the combination, its stairs folded, t alone no
/// combination (the claim as it stands). Otherwise for bounds with t ranged: t alone is one, and stairs stay.
#[allow(clippy::too_many_arguments)]
fn write_as(v: &mut ModelView, riding: u32, turn: &[u32], over: &Ctx, region: [I; 3], span: (f64, f64), tol: f64, periodic: bool) -> Option<(u32, Xf, Option<u32>)> {
    let mut r = Reading::default();
    let roots: Vec<_> = turn.iter().copied().chain([riding]).collect();
    for n in v.doc.g.reachable(&roots) {
        if ink_kernel::stop::reached() {
            return None;
        }
        r.read(&v.doc.g, over, n, &region, span);
    }
    // No drive at all first: a field at rest in the frame.
    for dir in std::iter::once(None).chain(directions(&r, periodic).into_iter().map(Some)) {
        let drive = dir.map(|dir| {
            let g = &mut v.doc.g;
            let terms: Vec<u32> = dir
                .iter()
                .map(|&(a, w)| {
                    let of = match r.atoms[a as usize].what {
                        What::Node(n) => n,
                        _ => g.var(Var::T),
                    };
                    let w = g.constant(w);
                    g.mul(w, of)
                })
                .collect();
            let node = terms.into_iter().reduce(|x, y| g.add(x, y)).expect("a direction");
            (dir, node, r.atoms.len() as Atom)
        });
        let node = drive.as_ref().map(|d| d.1);
        let mut writing = Writing { r: &r, drive, done: HashMap::new(), planned: HashMap::new(), smear: 0.0, limit: SMEAR * tol };
        let Some(field) = writing.node(&mut v.doc.g, riding) else { continue };
        let Some(entries) = turn.iter().map(|&n| writing.node(&mut v.doc.g, n)).collect::<Option<Vec<u32>>>() else { continue };
        // What is written reads t through the combination alone.
        let g = &mut v.doc.g;
        let zero = g.constant(0.0);
        let free = |g: &mut ink_core::graph::Graph, n: u32| {
            let n = node.map_or(n, |u| g.replace(n, &[(u, zero)].into()));
            !g.depends_on_t(n)
        };
        if !free(g, field) || !entries.iter().all(|&n| free(g, n)) {
            continue;
        }
        // A stair the combination climbs is written over one step of it, bounded on
        // the region the field is cut to below (`stair`).
        let (field, entries, node) = match node.filter(|_| periodic) {
            None => (field, entries, node),
            Some(u) => {
                let roots: Vec<u32> = std::iter::once(field).chain(entries).collect();
                let Some((written, drive)) = super::stair::fold_stairs(g, &roots, u, over, region) else { continue };
                (written[0], written[1..].to_vec(), Some(drive))
            }
        };
        // The field is its own only on the region: cut to it, where the instance lies whole.
        let field = [Var::X, Var::Y, Var::Z].into_iter().zip(region).fold(field, |f, (x, r)| {
            let (at, lo, hi) = (g.var(x), g.constant(r.lo), g.constant(r.hi));
            let (below, above) = (g.sub(lo, at), g.sub(at, hi));
            let out = g.max(below, above);
            g.max(f, out)
        });
        // No turn asked: none written.
        let at = Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| entries.get(3 * i + j).copied().unwrap_or(zero))), t: [zero; 3] };
        return Some((field, at, node));
    }
    None
}
