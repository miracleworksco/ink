//! A probe may ride a tooth even when no rigid frame carries the belt.
//! Enclose the whole probe in each target's coordinates on closed drive
//! intervals. Only the sufficient, strict sign test can answer the claim.
use super::*;

use ink_core::period::{Shown, period};
use rayon::prelude::*;

pub(super) fn check(v: &mut ModelView, a: u32, b: u32, span: (f64, f64)) -> Option<()> {
    let g = &v.doc.g;
    if !matches!(g.nodes[b as usize], Node::Bin(BinOp::Max, ..)) {
        return None;
    }
    let mut sources = vec![];
    let mut targets = vec![];
    let mut stack = vec![(a, false, true), (b, true, true)];
    // A union of probes must satisfy every term of the intersection.
    // Negation swaps min and max, and reverses the sign to prove.
    while let Some((n, target, positive)) = stack.pop() {
        if sources.len() + targets.len() + stack.len() > 32 {
            return None;
        }
        if let Some(p) = v.doc.placement_of(n) {
            if target {
                targets.push((p, positive));
            } else {
                sources.push(p);
            }
            continue;
        }
        let split = if target && positive { BinOp::Max } else { BinOp::Min };
        match g.nodes[n as usize] {
            Node::Bin(op, i, j) if op == split => stack.extend([(i, target, positive), (j, target, positive)]),
            Node::Un(UnOp::Neg, i) if target => stack.push((i, true, !positive)),
            _ => return None,
        }
    }
    if !targets.iter().any(|(p, _)| g.depends_on_t(p.shape)) || !sources.iter().all(|p| !g.depends_on_t(p.shape) && p.at.t.iter().any(|&n| g.depends_on_t(n))) {
        return None;
    }
    if !supported(v, [a, b], sources.iter().copied().chain(targets.iter().map(|&(p, _)| p))) {
        return None;
    }
    let k = v.t_param();
    let d = *drives::tries(v, &[a, b], k)?.last()?;
    if v.doc.g.depends_on_spatial(d) {
        return None;
    }
    over_bands(v, &[a, b], |v, _| {
        let over = Ctx { t_span: Some(span), ..v.ctx.clone() };
        let mut jobs = vec![];
        for p in sources {
            let det = ink_kernel::rigid::turn_bounds(&v.doc.g, &p.at.r, &over)?.det;
            if !det.is_finite() || det.contains(0.) || !v.whole(p.shape) {
                return None;
            }
            let (lo, hi, _) = v.bounds_checked(p.shape).ok()??;
            let probe = Tape::new(&v.doc.g, p.shape);
            let mut body = std::array::from_fn(|i| I::new(lo[i], hi[i]));
            if body.iter().any(|x| !x.is_finite()) {
                return None;
            }
            for i in 0..3 {
                trim(&mut body, i, |slice| eval_interval(&probe, &over, slice, None).none_inside());
            }
            for &(target, inside) in &targets {
                let path = Path::new(v, &over, d, k, p.at, target)?;
                jobs.push((path, body, det, inside));
            }
        }
        jobs.par_iter().all(|(path, body, det, inside)| path.prove(*body, *det, *inside)).then_some(())
    })
}

struct Path {
    path: Tape,
    field: Tape,
    ctx: Ctx,
    k: u32,
    window: I,
}

impl Path {
    fn new(v: &mut ModelView, over: &Ctx, drive: u32, k: u32, probe: Xf, target: Placed) -> Option<Self> {
        let g = &mut v.doc.g;
        let mut roots = vec![];
        for f in [probe, target.at] {
            roots.extend(f.t);
            roots.extend(f.r.into_iter().flatten());
        }
        roots.push(target.shape);
        let (written, shifted) = stair::fold_travel(g, &roots, drive, over)?;
        let range = eval_interval_scope(&Tape::new(g, shifted), over, ORIGIN, None);
        if !range.is_finite() {
            return None;
        }
        let by = [(shifted, g.var(Var::Param(k)))].into();
        let mut roots = written.iter().map(|&n| g.replace(n, &by)).collect::<Vec<_>>();
        if roots.iter().any(|&n| g.depends_on_t(n)) {
            return None;
        }
        let ctx = v.ctx.with_band(k, (range.lo, range.hi));
        // Each output must repeat, including every entry of both placements.
        // Use single-output tapes here because the period reader checks the root.
        let mut tapes = roots.iter().map(|&n| Tape::new(g, n)).collect::<Vec<_>>();
        let window = match period(&tapes.iter().collect::<Vec<_>>(), Var::Param(k), &ctx) {
            Some(Shown::Base(c)) => c.window((range.lo, range.hi)).map_or(range, |(l, h)| I::new(l, h)),
            _ => range,
        };
        roots.pop();
        Some(Self { path: Tape::from_roots(g, &roots), field: tapes.pop()?, ctx, k, window })
    }

    fn prove(&self, body: Box3, det: I, inside: bool) -> bool {
        ink_kernel::cache::memo_region(
            crate::code(),
            "probe-drive",
            &[&self.path, &self.field],
            &self.ctx,
            (body.map(|i| i.lo), body.map(|i| i.hi)),
            |fp| {
                fp.f64(det.lo).f64(det.hi).f64(self.window.lo).f64(self.window.hi).word(inside as u64).word(self.k as u64);
            },
            |ctx| self.trace(ctx.clone(), body, det, inside).is_some(),
        )
    }

    fn trace(&self, mut ctx: Ctx, body: Box3, det: I, inside: bool) -> Option<()> {
        let path = &self.path;
        // Outputs remain live. The last writer of each slot supplies its bound.
        let out = path.outputs().iter().map(|&s| path.code.iter().rposition(|i| i.out as usize == s).unwrap()).collect::<Vec<_>>();
        let mut stack = vec![(self.window, 0)];
        let mut vals = vec![];
        // Charge each enclosure, including both sides of a seam and every
        // spatial subdivision. Exhaustion returns to the ordinary search.
        let remaining = std::cell::Cell::new(1usize << 29);
        let charge = |t: &Tape| {
            let left = remaining.get().saturating_sub(t.code.len());
            remaining.set(left);
            left > 0
        };
        while let Some((w, depth)) = stack.pop() {
            if remaining.get() == 0 || ink_kernel::stop::reached() {
                return None;
            }
            ctx.params[self.k as usize] = w.mid();
            ctx.p_spans.narrow(self.k, (w.lo, w.hi));
            let mut fits = |vals: &[I]| {
                let entries: [I; 24] = std::array::from_fn(|i| vals[out[i]]);
                if !entries.iter().all(|x| x.is_finite()) {
                    return false;
                }
                let (offset, mat) = relative(entries, det);
                // Refine the probe itself once time splits alone give little benefit.
                cover(body, if depth >= 14 { 6 } else { 0 }, &mut |piece| {
                    let b = std::array::from_fn(|i| add_o(offset[i], sum(|j| mul_o(mat[i][j], piece[j]))));
                    if !charge(&self.field) {
                        return false;
                    }
                    let iv = eval_interval(&self.field, &ctx, b, None);
                    if !inside {
                        return iv.lo > 0.;
                    }
                    iv.all_inside() || (depth >= 21 && cases(&self.field, &ctx, b, &charge, &mut vec![], &mut |v| v.last().is_some_and(|x| x.all_inside())))
                })
            };
            if depth >= 20 {
                if cases(path, &ctx, ORIGIN, &charge, &mut vec![], &mut fits) {
                    continue;
                }
            } else {
                if !charge(path) {
                    return None;
                }
                eval_interval_clamped(path, &ctx, ORIGIN, &[], &mut vals)?;
                if fits(&vals) {
                    continue;
                }
            }
            if depth >= 32 || w.mid() <= w.lo || w.mid() >= w.hi {
                return None;
            }
            stack.extend(halves(w).map(|piece| (piece, depth + 1)));
        }
        Some(())
    }
}

// The placed probe reads R^T(x-p), the target Q^T(x-q). R can include a
// rounded CAD rotation. Map local probe coordinates by Q^T R^-T using
// cofactors and the determinant enclosure for the original full motion.
fn relative(entries: [I; 24], det: I) -> (Box3, [Box3; 3]) {
    let r = |i: usize, j: usize| entries[3 + i % 3 * 3 + j % 3];
    let cof = |i: usize, j: usize| interval::div_o(sub_o(mul_o(r(i + 1, j + 1), r(i + 2, j + 2)), mul_o(r(i + 1, j + 2), r(i + 2, j + 1))), det);
    let q = |i: usize, j: usize| entries[15 + i * 3 + j];
    let offset = std::array::from_fn(|i| sum(|j| mul_o(q(j, i), sub_o(entries[j], entries[12 + j]))));
    let mat = std::array::from_fn(|i| std::array::from_fn(|j| sum(|l| mul_o(q(l, i), cof(l, j)))));
    (offset, mat)
}

// A tooth can be assigned to either adjacent piece. Split a shared
// integer once for all its uses, including the two ownership cuts.
// Exhaust every combination, even those no actual point can reach.
fn cases(t: &Tape, ctx: &Ctx, b: Box3, charge: &impl Fn(&Tape) -> bool, cuts: &mut Vec<(usize, I)>, test: &mut impl FnMut(&[I]) -> bool) -> bool {
    if !charge(t) {
        return false;
    }
    let mut vals = vec![];
    if eval_interval_clamped(t, ctx, b, cuts, &mut vals).is_none() || test(&vals) {
        return true;
    }
    if cuts.len() >= 6 || ink_kernel::stop::reached() {
        return false;
    }
    // Fork the earliest ambiguous floor first. Its choice can settle all
    // later floors (a lap decides the station, then the station the piece).
    for (i, ins) in t.ssa.iter().enumerate() {
        let x = vals[i];
        if matches!(ins.op, Op::Un(UnOp::Floor)) && x.hi - x.lo == 1. && x.lo.abs() < (1u64 << 52) as f64 {
            return [x.lo, x.hi].into_iter().all(|a| {
                cuts.push((i, I::point(a)));
                let ok = cases(t, ctx, b, charge, cuts, test);
                cuts.pop();
                ok
            });
        }
    }
    false
}
