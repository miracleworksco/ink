use super::empty::no_nan;
use super::envelope::envelope;
use super::frame::{Turned, about_axis};
use super::{OverlapVolume, certify_overlap_volume_inner};
use ink_core::eval::{Ctx, eval_interval, eval_interval_every};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_dir, add_o, div_o, mul_up, sub_o, un};
use ink_core::tape::{BOTH, Ins, Op, Tape};
use std::sync::Arc;

/// Rewrite a screw-invariant tape on the `y = 0, x > 0` half-plane using exact positive-scaling
/// identities (`atan2(b x, a x) = atan2(b, a)` and `sqrt((a x)^2 + (b x)^2) = sqrt(a^2 + b^2) * x`),
/// keeping the constant `atan2`/`sqrt` as SSA ops (never pre-rounded floats) so `eval_interval`
/// bounds them with full outward rounding while eliminating spurious `x`-derivative smear.
///
/// Soundness guards:
/// - `base.fixed[i]` nodes (and any unchanged nodes) are NEVER cloned into `more`, preserving
///   `t.fixed` / `t.pmask` metadata so fixed parameter-only expressions keep exact `f64` semantics.
/// - `0 * other -> 0` requires outward-rounded `over[other].is_finite()` on `sec_box`.
/// - `Atan2` / `Sqrt` positive-scaling rewrites require both `sec_box[0]` (`x = r`) and every
///   nonzero coefficient `a, b` to lie strictly within `[1e-60, 1e60]`, ruling out f64 underflow
///   (e.g. `atan2(2^-1074 * 0.25, -2^-1074 * 0.25) = 0`) and overflow.
pub(in crate::integral) fn polar_section(kept: &Tape, ctx: &Ctx, sec_box: [I; 3]) -> Tape {
    let ys: Vec<(usize, f64)> = kept.ssa.iter().enumerate().filter(|x| matches!(x.1.op, Op::Var(Var::Y))).map(|x| (x.0, 0.0)).collect();
    scaled_from_axis(kept.with_consts(&ys), ctx, sec_box)
}

/// `polar_section`'s rewrite, of a tape whose fields about the axis read no y already.
fn scaled_from_axis(base: Tape, ctx: &Ctx, sec_box: [I; 3]) -> Tape {
    const SAFE_LO: f64 = 1e-60;
    const SAFE_HI: f64 = 1e60;
    if !base.forms.is_empty() || !base.grids.is_empty() || !base.opaque.is_empty() {
        return base;
    }
    let safe_x = sec_box[0].lo >= SAFE_LO && sec_box[0].hi <= SAFE_HI;
    if !safe_x {
        return base;
    }
    let safe_coef = |c: f64| c == 0.0 || (c.abs() >= SAFE_LO && c.abs() <= SAFE_HI);
    let over = eval_interval_every(&base, ctx, sec_box);
    #[derive(Clone, Copy)]
    enum Sym {
        Zero,
        Const(f64),
        ScaleX(f64),
        SqScaleX(f64),
        SumSqScaleX(f64, f64),
        Other,
    }
    let base_len = base.ssa.len() as u32;
    let mut syms: Vec<Sym> = Vec::with_capacity(base.ssa.len());
    let mut more: Vec<Ins> = Vec::new();
    let mut map: Vec<u32> = Vec::with_capacity(base.ssa.len());
    let mut var_x: Option<u32> = None;
    let push = |more: &mut Vec<Ins>, op: Op, a: u32, b: u32, c: u32| -> u32 {
        let out = base_len + more.len() as u32;
        more.push(Ins { op, out, a, b, c });
        out
    };
    let mut rewrote = false;
    for (i, ins) in base.ssa.iter().enumerate() {
        if base.fixed[i] {
            let v = over[i];
            let sym = if v.lo == v.hi && v.lo.is_finite() { if v.lo == 0.0 { Sym::Zero } else { Sym::Const(v.lo) } } else { Sym::Other };
            syms.push(sym);
            map.push(i as u32);
            continue;
        }
        let (a, b) = (ins.a as usize, ins.b as usize);
        let sym = match ins.op {
            Op::Const(0.0) => Sym::Zero,
            Op::Const(v) if v.is_finite() => Sym::Const(v),
            Op::Var(Var::X) => Sym::ScaleX(1.0),
            Op::Tag(_) | Op::Lipschitz => syms[a],
            Op::Un(UnOp::Neg) => match syms[a] {
                Sym::Zero => Sym::Zero,
                Sym::Const(v) => Sym::Const(-v),
                Sym::ScaleX(v) => Sym::ScaleX(-v),
                _ => Sym::Other,
            },
            Op::Un(UnOp::Square) => match syms[a] {
                Sym::Zero => Sym::Zero,
                Sym::ScaleX(v) => Sym::SqScaleX(v),
                _ => Sym::Other,
            },
            Op::Bin(BinOp::Mul) => match (syms[a], syms[b]) {
                (Sym::Zero, _) if over[b].is_finite() => Sym::Zero,
                (_, Sym::Zero) if over[a].is_finite() => Sym::Zero,
                (Sym::Const(k), Sym::ScaleX(s)) | (Sym::ScaleX(s), Sym::Const(k)) if s == 1.0 || s == -1.0 => Sym::ScaleX(s * k),
                (Sym::ScaleX(v), Sym::ScaleX(_)) if a == b => Sym::SqScaleX(v),
                _ => Sym::Other,
            },
            Op::Bin(BinOp::Add) => match (syms[a], syms[b]) {
                (Sym::Zero, s @ (Sym::Zero | Sym::Const(_) | Sym::ScaleX(_) | Sym::SqScaleX(_) | Sym::SumSqScaleX(..)))
                | (s @ (Sym::Const(_) | Sym::ScaleX(_) | Sym::SqScaleX(_) | Sym::SumSqScaleX(..)), Sym::Zero) => s,
                (Sym::SqScaleX(u), Sym::SqScaleX(v)) => Sym::SumSqScaleX(u, v),
                _ => Sym::Other,
            },
            Op::Bin(BinOp::Sub) => match (syms[a], syms[b]) {
                (s @ (Sym::Zero | Sym::Const(_) | Sym::ScaleX(_) | Sym::SqScaleX(_) | Sym::SumSqScaleX(..)), Sym::Zero) => s,
                (Sym::Zero, Sym::Const(v)) => Sym::Const(-v),
                (Sym::Zero, Sym::ScaleX(v)) => Sym::ScaleX(-v),
                _ => Sym::Other,
            },
            _ => Sym::Other,
        };
        syms.push(sym);
        if matches!(ins.op, Op::Var(Var::X)) {
            var_x.get_or_insert(i as u32);
            map.push(i as u32);
            continue;
        }
        let mapped = match ins.op {
            Op::Bin(BinOp::Atan2) => {
                let by = match syms[a] {
                    Sym::Zero => Some(0.0),
                    Sym::ScaleX(v) => Some(v),
                    _ => None,
                };
                let ax = match syms[b] {
                    Sym::Zero => Some(0.0),
                    Sym::ScaleX(v) => Some(v),
                    _ => None,
                };
                if let (Some(by), Some(ax)) = (by, ax)
                    && (ax != 0.0 || by != 0.0)
                    && safe_coef(ax)
                    && safe_coef(by)
                {
                    rewrote = true;
                    let cy = push(&mut more, Op::Const(by), 0, 0, 0);
                    let cx = push(&mut more, Op::Const(ax), 0, 0, 0);
                    push(&mut more, Op::Bin(BinOp::Atan2), cy, cx, 0)
                } else if map[a] != a as u32 || map[b] != b as u32 {
                    push(&mut more, ins.op, map[a], map[b], 0)
                } else {
                    i as u32
                }
            }
            Op::Un(UnOp::Sqrt) => match syms[a] {
                Sym::SqScaleX(v) if safe_coef(v) => {
                    rewrote = true;
                    let vx = *var_x.get_or_insert_with(|| push(&mut more, Op::Var(Var::X), 0, 0, 0));
                    let av = v.abs();
                    if av == 1.0 {
                        vx
                    } else {
                        let ck = push(&mut more, Op::Const(av), 0, 0, 0);
                        push(&mut more, Op::Bin(BinOp::Mul), ck, vx, 0)
                    }
                }
                Sym::SumSqScaleX(u, v) if safe_coef(u) && safe_coef(v) => {
                    rewrote = true;
                    let vx = *var_x.get_or_insert_with(|| push(&mut more, Op::Var(Var::X), 0, 0, 0));
                    let cu = push(&mut more, Op::Const(u), 0, 0, 0);
                    let cv = push(&mut more, Op::Const(v), 0, 0, 0);
                    let su = push(&mut more, Op::Un(UnOp::Square), cu, 0, 0);
                    let sv = push(&mut more, Op::Un(UnOp::Square), cv, 0, 0);
                    let sm = push(&mut more, Op::Bin(BinOp::Add), su, sv, 0);
                    let rt = push(&mut more, Op::Un(UnOp::Sqrt), sm, 0, 0);
                    push(&mut more, Op::Bin(BinOp::Mul), rt, vx, 0)
                }
                _ => {
                    if map[a] != a as u32 {
                        push(&mut more, ins.op, map[a], 0, 0)
                    } else {
                        i as u32
                    }
                }
            },
            _ => {
                let (args, k) = ins.args();
                let changed = (0..k).any(|idx| map[args[idx] as usize] != args[idx]);
                if changed {
                    let mut cloned = *ins;
                    if k >= 1 {
                        cloned.a = map[args[0] as usize];
                    }
                    if k >= 2 {
                        cloned.b = map[args[1] as usize];
                    }
                    if k >= 3 {
                        cloned.c = map[args[2] as usize];
                    }
                    push(&mut more, cloned.op, cloned.a, cloned.b, cloned.c)
                } else {
                    i as u32
                }
            }
        };
        map.push(mapped);
    }
    if !rewrote {
        return base;
    }
    let out = *map.last().expect("non-empty tape") as usize;
    base.appended(&more).cone(out)
}

/// Sound upper bound on the 3D overlap volume of a screw-invariant field `kept` via its 2D `(r, z)` section
/// (`y = 0`), over a box `region`; `Some((upper, tested))` only with `upper < target`.
///
/// When `kept` has exact real lead `L in [lead.lo, lead.hi]` (`L > 0`), for every point off the measure-zero
/// z-axis: `kept(r cos t, r sin t, z) = kept(r, 0, z - L t / (2 pi))` with period `L` in `z`.
/// Integrating in cylindrical coordinates over `region` with `r in [r_cut, r_hi]` (`r_cut > 0`) and
/// `K = ceil(dz / L_lo)` full periods yields:
///   `Vol_3({p in region : kept(p) < 0}) <= pi * r_cut^2 * dz + (2 pi) * r_hi * K * Area_2({(r, u) in [r_cut, r_hi] x [0, L_hi] : kept(r, 0, u) < 0})`.
fn section_upper(kept: &Tape, lead: I, ctx: &Ctx, region: [I; 3], target: f64, budget: usize) -> Option<(f64, usize)> {
    if !(lead.lo > 0.0 && lead.hi.is_finite()) || kept.conjuncts().len() < 2 || !no_nan(kept, ctx, region) {
        return None;
    }
    if ink_core::sign::air(kept, ctx, region) {
        return Some((0.0, 1));
    }
    let near = |x: I| x.lo.max(-x.hi).max(0.0);
    let far = |x: I| x.lo.abs().max(x.hi.abs());
    let (nx, ny) = (near(region[0]), near(region[1]));
    let (fx, fy) = (far(region[0]), far(region[1]));
    let r_lo = un(UnOp::Sqrt, add_o(un(UnOp::Square, I::point(nx)), un(UnOp::Square, I::point(ny)))).lo.max(0.0);
    let r_hi = un(UnOp::Sqrt, add_o(un(UnOp::Square, I::point(fx)), un(UnOp::Square, I::point(fy)))).hi;
    let dz = sub_o(I::point(region[2].hi), I::point(region[2].lo)).hi.max(0.0);
    if !(r_lo.is_finite() && r_hi.is_finite() && r_lo <= r_hi && dz.is_finite()) {
        return None;
    }
    if r_hi == 0.0 || dz == 0.0 {
        return Some((0.0, 1));
    }
    let pi_up = std::f64::consts::PI.next_up();
    let tau_up = (2.0 * std::f64::consts::PI).next_up();
    // Keep `x = r` strictly positive on the 2D section so `atan2(b x, a x) = atan2(b, a)` and
    // `sqrt((a x)^2 + (b x)^2) = sqrt(a^2 + b^2) x` hold identically; bound any tiny inner core
    // `r <= r_cut` directly by its cylinder volume `pi * r_cut^2 * dz`.
    let (r_cut, core_vol) = if r_lo > 0.0 {
        (r_lo, 0.0)
    } else {
        let cut = (target / (1000.0 * pi_up * dz.max(1e-12))).sqrt().min(1e-4 * r_hi).max(1e-9).min(r_hi);
        let core_box = [I::new(-cut, cut), I::new(-cut, cut), region[2]];
        if eval_interval(kept, ctx, core_box, None).none_inside() {
            (cut, 0.0)
        } else {
            let core = mul_up(mul_up(pi_up, mul_up(cut, cut)), dz);
            if !(core.is_finite() && core < target) {
                return None;
            }
            (cut, core)
        }
    };
    if r_cut >= r_hi {
        return (core_vol < target).then_some((core_vol, 1));
    }
    let rem_target = sub_o(I::point(target), I::point(core_vol)).lo;
    if !(rem_target > 0.0 && rem_target.is_finite()) {
        return None;
    }
    let periods = div_o(I::point(dz), I::point(lead.lo)).hi.ceil();
    if !(periods >= 1.0 && periods.is_finite()) {
        return None;
    }
    let factor = mul_up(mul_up(tau_up, r_hi), periods);
    if !(factor > 0.0 && factor.is_finite()) {
        return None;
    }
    let sec_threshold = div_o(I::point(rem_target), I::point(factor)).lo;
    if !(sec_threshold > 0.0 && sec_threshold.is_finite()) {
        return None;
    }
    let sec_box = [I::new(r_cut, r_hi), I::point(0.0), I::new(0.0, lead.hi)];
    let section = Arc::new(polar_section(kept, ctx, sec_box));
    let (verdict, sec_tested) = certify_overlap_volume_inner(&section, ctx, [r_cut, 0.0, 0.0], [r_hi, 1.0, lead.hi], sec_threshold, budget, false);
    match verdict {
        OverlapVolume::CertifiedBelow { upper } => {
            let lifted = add_dir(core_vol, mul_up(factor, upper), true);
            (lifted < target).then_some((lifted, sec_tested))
        }
        _ => None,
    }
}

/// An upper bound, under `target`, of the volume where `sub` is under 0 in `region`, by the section of a field
/// about one axis that is under 0 wherever in `region` `sub` is (`envelope`): of `sub`'s instructions that turn
/// with a screw about z as they stand, or else of its parts read about its threads' own axis
/// (`about_axis_field`), which is of a tape with no `NaN` in `region` alone.
fn by_section(sub: &Tape, ctx: &Ctx, region: [I; 3], target: f64, budget: usize) -> Option<(f64, usize)> {
    let over = no_nan(sub, ctx, region).then(|| eval_interval_every(sub, ctx, region));
    if let Some(s) = ink_core::screw::screw(sub)
        && let Some(kept) = envelope(sub, sub.len() - 1, over.as_deref(), |i| s.invariant(i).then_some((i as u32, i as u32)))
        && let Some(hit) = section_upper(&kept, s.lead, ctx, region, target, budget)
    {
        return Some(hit);
    }
    let (kept, lead, turned) = about_axis_field(sub, ctx, &over?, region)?;
    unrolled_upper(kept, lead, ctx, turned.region, target, budget)
}

/// `sub` about its threads' own axis (`about_axis`), for the points of `region`: a field that is at most `sub`
/// wherever they are taken, in the coordinates `Turned` reads, with the threads' lead. `over` is each of `sub`'s
/// instructions' values over `region`, and `sub` has no `NaN` there.
///
/// The field is `envelope`'s of the leaves alone, and of what reads no point. A promise's leaf is kept where its
/// field about the axis turns with one screw of the tape's lead (`ink_core::screw`, of that very instruction),
/// the round one first; a height is kept as it is.
pub(in crate::integral) fn about_axis_field(sub: &Tape, ctx: &Ctx, over: &[I], region: [I; 3]) -> Option<(Tape, I, Turned)> {
    let turned = about_axis(sub, ctx, over, region)?;
    let s = ink_core::screw::screw(&turned.classed)?;
    let mut leaf = vec![None; sub.ssa.len()];
    for l in turned.leaves.iter().filter(|l| l.about.is_none_or(|at| s.invariant(at as usize))) {
        leaf[l.at].get_or_insert((l.lower, l.upper));
    }
    let own = |i: usize| if sub.fixed[i] { Some((i as u32, i as u32)) } else { leaf[i] };
    let kept = envelope(&turned.tape, sub.len() - 1, Some(over), own)?;
    Some((kept, s.lead, turned))
}

/// Sound upper bound on the volume, in a box `region` about the z axis, of the points `w` with
/// `kept(r, w2, w2 - L t / (2 pi)) < 0`, for `w`'s distance `r` from the axis and angle `t` about it: `kept` has
/// period `L` in z, the lead (`L in [lead.lo, lead.hi]`, `L > 0`), which its fields about the axis have at y = 0.
/// `Some((upper, tested))` only with `upper < target`.
///
/// At a height and a distance, the angle's turn takes `u = w2 - L t / (2 pi)` once over a period, `dt = (2 pi / L)
/// du`, so with `r in [r_cut, r_hi]` (`r_cut > 0`) and a volume element `r dr dt dz`:
///   `Vol_3 <= pi r_cut^2 dz + (2 pi r_hi / L_lo) Vol_3({(r, z, u) in [r_cut, r_hi] x region[2] x [0, L_hi] : kept(r, z, u) < 0})`.
fn unrolled_upper(kept: Tape, lead: I, ctx: &Ctx, region: [I; 3], target: f64, budget: usize) -> Option<(f64, usize)> {
    let far = |x: I| x.lo.abs().max(x.hi.abs());
    let r_hi = un(UnOp::Sqrt, add_o(un(UnOp::Square, I::point(far(region[0]))), un(UnOp::Square, I::point(far(region[1]))))).hi;
    let dz = sub_o(I::point(region[2].hi), I::point(region[2].lo)).hi.max(0.0);
    if !(lead.lo > 0.0 && lead.hi.is_finite() && r_hi > 0.0 && r_hi.is_finite() && dz > 0.0 && dz.is_finite()) || kept.conjuncts().len() < 2 {
        return None;
    }
    let pi_up = std::f64::consts::PI.next_up();
    let tau_up = (2.0 * std::f64::consts::PI).next_up();
    // The core about the axis, where no angle is: counted whole, as a thousandth of the target.
    let r_cut = (target / (1000.0 * pi_up * dz)).sqrt().min(1e-4 * r_hi).max(1e-9).min(r_hi);
    let core = mul_up(mul_up(pi_up, mul_up(r_cut, r_cut)), dz);
    let rest = sub_o(I::point(target), I::point(core)).lo;
    let factor = div_o(I::point(mul_up(tau_up, r_hi)), I::point(lead.lo)).hi;
    let threshold = div_o(I::point(rest), I::point(factor)).lo;
    if !(core.is_finite() && rest > 0.0 && factor > 0.0 && factor.is_finite() && threshold > 0.0 && threshold.is_finite()) {
        return None;
    }
    let (lo, hi) = ([r_cut, region[2].lo, 0.0], [r_hi, region[2].hi, lead.hi]);
    let unrolled: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    if !no_nan(&kept, ctx, unrolled) {
        return None;
    }
    let section = Arc::new(scaled_from_axis(kept, ctx, unrolled));
    match certify_overlap_volume_inner(&section, ctx, lo, hi, threshold, budget, false) {
        (OverlapVolume::CertifiedBelow { upper }, tested) => {
            let lifted = add_dir(core, mul_up(factor, upper), true);
            (lifted < target).then_some((lifted, tested))
        }
        _ => None,
    }
}

/// A section can read a promised field at coordinates outside the input box. Keep
/// every branch of that field and its frame, including any shared subexpressions.
/// Only the enclosing expression may use choices proved on the input box alone.
pub(in crate::integral) fn section_tape(tape: &Arc<Tape>, ctx: &Ctx, region: [I; 3]) -> Option<Arc<Tape>> {
    let mut choices = vec![BOTH; tape.len()];
    if eval_interval(tape, ctx, region, Some(&mut choices)).none_inside() {
        return None;
    }
    let mut keep = vec![false; tape.len()];
    for (i, ins) in tape.ssa.iter().enumerate().rev() {
        if keep[i] || matches!(ins.op, Op::Lipschitz) {
            choices[i] = BOTH;
            let (args, n) = ins.args();
            for &a in &args[..n] {
                keep[a as usize] = true;
            }
        }
    }
    Some(tape.narrowed(&choices))
}

/// `by_section` of `both` narrowed to `region`, a top-level union of it taken a branch at a time where the whole
/// is not bounded.
pub(super) fn screw_section_upper(both: &Arc<Tape>, ctx: &Ctx, region: [I; 3], threshold: f64, boxes: usize) -> Option<(f64, usize)> {
    let sub = section_tape(both, ctx, region)?;
    if !sub.ssa.iter().any(|x| matches!(x.op, Op::Bin(BinOp::Atan2))) {
        return None;
    }
    if let Some(hit) = by_section(&sub, ctx, region, threshold, boxes) {
        return Some(hit);
    }
    let s = ink_core::screw::screw(&sub)?;
    // If a body's thread conjunct is inside a top-level union `min(thread_capped, shoulder)` (e.g.
    // a panel indicator whose rear insulator barely touches the query box), split that union by
    // subadditivity `Vol(A u B) <= Vol(A) + Vol(B)` so the helical branch certifies in 2D and the
    // non-helical shoulder certifies directly in 3D.
    let conjs: Vec<(usize, bool)> = sub.conjuncts().into_iter().map(|t| (t.0, t.1)).collect();
    if conjs.iter().filter(|&&(idx, _)| s.invariant(idx)).count() == 1
        && let Some(pos) = conjs.iter().position(|&(idx, below)| below && matches!(sub.ssa[idx].op, Op::Bin(BinOp::Min)))
    {
        let ins = &sub.ssa[conjs[pos].0];
        let mut total_up = 0.0;
        let mut total_tested = 0usize;
        let half_thresh = threshold * 0.5;
        let half_boxes = (boxes / 2).max(64);
        for child in [ins.a as usize, ins.b as usize] {
            let mut branch_terms = conjs.clone();
            branch_terms[pos] = (child, true);
            let branch_tape = Arc::new(sub.cone_terms(&branch_terms));
            let branch_rem = sub_o(I::point(threshold), I::point(total_up)).lo;
            if !(branch_rem > 0.0) {
                return None;
            }
            let branch_target = branch_rem.min(half_thresh.max(branch_rem * 0.5));
            let (v, n) = if let Some(bnar) = section_tape(&branch_tape, ctx, region) {
                if let Some(hit) = by_section(&bnar, ctx, region, branch_target, half_boxes) {
                    (OverlapVolume::CertifiedBelow { upper: hit.0 }, hit.1)
                } else {
                    certify_overlap_volume_inner(&bnar, ctx, region.map(|x| x.lo), region.map(|x| x.hi), branch_target, half_boxes, false)
                }
            } else {
                (OverlapVolume::CertifiedBelow { upper: 0.0 }, 1)
            };
            total_tested += n;
            match v {
                OverlapVolume::CertifiedBelow { upper } => {
                    total_up = add_dir(total_up, upper, true);
                    if !(total_up < threshold) {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        return Some((total_up, total_tested));
    }
    None
}
