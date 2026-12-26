use crate::model::bodies::weigh;
use crate::model::{M3, ROUNDING, V3, mv};
use ink_core::graph::{NodeId, Var};
use ink_core::interval::{add_up, mul_up};
use ink_core::v3::{cross, dot, norm};
use ink_kernel::rigid::Moments;
use ink_kernel::stop::Stopped;
use ink_lang::view::ModelView;

type RoundInertia = (V3, M3, f64, f64, bool, bool, V3, V3);

#[cfg(test)]
pub(in crate::model) fn own_round(v: &mut ModelView, shape: NodeId, rho: Option<NodeId>, m: &ink_kernel::query::Measured, axis: (V3, V3)) -> Result<Option<RoundInertia>, Stopped> {
    own_round_in(v, shape, rho, m, axis, &std::collections::HashMap::new())
}

pub(in crate::model) fn own_round_in(
    v: &mut ModelView,
    shape: NodeId,
    rho: Option<NodeId>,
    m: &ink_kernel::query::Measured,
    (o, u): (V3, V3),
    preweighed: &std::collections::HashMap<(NodeId, Option<NodeId>, bool), Result<Option<ink_kernel::query::Measured>, Stopped>>,
) -> Result<Option<RoundInertia>, Stopped> {
    use ink_core::symmetry::{Order, nearly_about};
    let Some(k) = (0..3).find(|&k| (u[k].abs() - 1.0).abs() <= ROUNDING) else { return Ok(None) };
    if rho.is_some_and(|r| v.doc.g.depends_on(r, |x| matches!(x, Var::X | Var::Y | Var::Z))) {
        return Ok(None);
    }
    let Some(near) = nearly_about(&mut v.doc.g, shape, k, o).filter(|n| n.symmetry.slack == 0.0 || n.added.is_some() || n.cut.is_some()) else { return Ok(None) };
    let every = match near.symmetry.order {
        Order::Every | Order::Of(3..) => true,
        Order::Of(2) => false,
        Order::Of(_) => return Ok(None),
    };
    let times = |m: Moments, k: f64| Moments { about: m.about, m: m.m.map(|x| k * x) };
    let mut core = m.moments();
    let mut parts: Vec<(Moments, f64)> = Vec::new();
    let (mut first, mut second) = (0.0, 0.0);
    for (part, sign) in [(near.added, 1.0), (near.cut, -1.0)] {
        let Some(part) = part else { continue };
        let pm = match preweighed.get(&(part, rho, true)) {
            Some(res) => res.clone()?,
            None => weigh(v, part, rho, true)?,
        };
        let Some(pm) = pm else { continue };
        let of = pm.moments();
        core = core.plus(&times(of, -sign));
        let size = |r: std::ops::Range<usize>| r.map(|j| pm.error(j).powi(2)).sum::<f64>().sqrt();
        let (d, mass) = (norm(std::array::from_fn(|k| of.about[k] - near.at[k])), pm.error(0).abs());
        first += size(1..4) + d * mass;
        second += size(4..10) + 2.0 * d * size(1..4) + d * d * mass;
        parts.push((of, sign));
    }
    let Some(p) = ink_kernel::rigid::mass_props(&core) else { return Ok(None) };
    let mut line = [0.0; 3];
    line[k] = 1.0;
    let along = (0..3).map(|j| (p.center[j] - near.at[j]) * line[j]).sum::<f64>();
    let centre: V3 = std::array::from_fn(|j| near.at[j] + along * line[j]);
    let inertia = match every {
        true => about_axis(p.mass, centre, &p.inertia, (near.at, line)).1,
        false => std::array::from_fn(|a| std::array::from_fn(|b| if (a == k) != (b == k) { 0.0 } else { p.inertia[a][b] })),
    };
    if near.symmetry.slack > 0.0 {
        let d_core: V3 = std::array::from_fn(|j| p.center[j] - near.at[j]);
        let spread_core = 0.5 * (p.inertia[0][0] + p.inertia[1][1] + p.inertia[2][2]);
        let core_reach1 = p.mass * norm(d_core) + (p.mass * spread_core.max(0.0)).sqrt();
        let core_reach2 = spread_core.abs() + p.mass * dot(d_core, d_core);
        let core_h = p.mass * norm(std::array::from_fn(|j| p.center[j] - centre[j]));
        let core_di: f64 = (0..3).flat_map(|a| (0..3).map(move |b| (p.inertia[a][b] - inertia[a][b]).powi(2))).sum::<f64>().sqrt();
        first = add_up(first, add_up(core_h, mul_up(2.0 * near.symmetry.slack, core_reach1)));
        second = add_up(second, add_up(core_di, mul_up(4.0 * near.symmetry.slack, core_reach2)));
    }
    let half = 0.5 * (inertia[0][0] + inertia[1][1] + inertia[2][2]);
    let about = |a: usize, b: usize| (if a == b { half } else { 0.0 }) - inertia[a][b];
    let mut whole = Moments { about: centre, m: [p.mass, 0.0, 0.0, 0.0, about(0, 0), about(1, 1), about(2, 2), about(0, 1), about(1, 2), about(2, 0)] };
    for (of, sign) in parts {
        whole = whole.plus(&times(of, sign));
    }
    let exact_sym = near.added.is_none() && near.cut.is_none() && near.symmetry.slack == 0.0;
    Ok(ink_kernel::rigid::mass_props(&whole).map(|p| {
        let whole_along = (0..3).map(|j| (p.center[j] - near.at[j]) * line[j]).sum::<f64>();
        let pivot: V3 = std::array::from_fn(|j| near.at[j] + whole_along * line[j]);
        (p.center, p.inertia, first, second + 2.0 * norm(std::array::from_fn(|k| p.center[k] - near.at[k])) * first, every, exact_sym, line, pivot)
    }))
}

/// What a body's own mass error leaves unknown of its departure from round about `(o, u)`, of the first and second moments
/// about its centre `c`: its core, round about the line through `n`, is what the measure leaves of the body less its
/// parts, which are weighed for themselves. `dm`: how far the body's mass may be off; `share`: how far one mass its
/// parts and core have between them may be spread otherwise, of itself; `along`: how far its first moment along the line
/// may be. What a core off the axis gains is an imbalance there, and what the parts gain of a given mass is one anywhere.
pub(in crate::model) fn core_error(mass: f64, c: V3, inertia: &M3, n: V3, (o, u): (V3, V3), [dm, share, along]: [f64; 3]) -> [f64; 2] {
    let across = |a: V3, b: V3| -> f64 {
        let d: V3 = std::array::from_fn(|k| a[k] - b[k]);
        let z = dot(d, u);
        norm(std::array::from_fn(|k| d[k] - z * u[k]))
    };
    let (s, d) = (across(n, o), across(c, n));
    let round = round_part(inertia, u);
    let unround = (0..3).flat_map(|a| (0..3).map(move |b| (a, b))).map(|(a, b)| (inertia[a][b] - round[a][b]).powi(2)).sum::<f64>().sqrt();
    let times = |a: f64, b: f64| if a == 0.0 || b == 0.0 { 0.0 } else { mul_up(a, b) };
    [add_up(times(s, dm), times(d, share * mass)), add_up(times(s, add_up(times(s, dm), along)), times(share, unround + 3.0 * mass * d * d))]
}

pub(in crate::model) fn round_part(inertia: &M3, u: V3) -> M3 {
    let (iu, trace) = (dot(u, mv(inertia, &u)), inertia[0][0] + inertia[1][1] + inertia[2][2]);
    std::array::from_fn(|a| std::array::from_fn(|b| iu * u[a] * u[b] + 0.5 * (trace - iu) * (if a == b { 1.0 } else { 0.0 } - u[a] * u[b])))
}

// The ring the centre's offset r sweeps about the line adds m r^2 (1 + u u^T) / 2.
pub(in crate::model) fn about_axis(mass: f64, c: V3, inertia: &M3, (o, u): (V3, V3)) -> (V3, M3) {
    let d: V3 = std::array::from_fn(|k| c[k] - o[k]);
    let along = dot(d, u);
    let r: V3 = std::array::from_fn(|k| d[k] - along * u[k]);
    let (iu, trace) = (dot(u, mv(inertia, &u)), inertia[0][0] + inertia[1][1] + inertia[2][2]);
    let ring = mass * dot(r, r);
    let i = std::array::from_fn(|a| {
        std::array::from_fn(|b| {
            let (uu, id) = (u[a] * u[b], if a == b { 1.0 } else { 0.0 });
            iu * uu + 0.5 * (trace - iu) * (id - uu) + 0.5 * ring * (id + uu)
        })
    });
    (std::array::from_fn(|k| o[k] + along * u[k]), i)
}

// A measure's error is no imbalance: each departure part within what the measure knows (or ROUNDING
// of its reach) is made round, else a wheel measured a hair off its axis reads m |c| w^2.
// Returns the projected center and inertia about that center, which components were snapped, and the
// snapped departure magnitudes `[h, d2 + d1]` that callers add to the uncertainty radius so the band
// recentered on zero still encloses the original `[estimate - E, estimate + E]`.
pub(crate) fn known_round(mass: f64, c: V3, inertia: &M3, (o, u): (V3, V3), [known1, known2]: [f64; 2]) -> (V3, M3, [bool; 2], [f64; 2]) {
    let d: V3 = std::array::from_fn(|k| c[k] - o[k]);
    let along = dot(d, u);
    let r: V3 = std::array::from_fn(|k| d[k] - along * u[k]);
    let half = 0.5 * (inertia[0][0] + inertia[1][1] + inertia[2][2]);
    let mut s: M3 = std::array::from_fn(|p| std::array::from_fn(|q| if p == q { half } else { 0.0 } - inertia[p][q]));
    let spread = s[0][0] + s[1][1] + s[2][2];
    let k = (0..3).min_by(|&a, &b| u[a].abs().total_cmp(&u[b].abs())).unwrap_or(0);
    let e1 = {
        let x: V3 = std::array::from_fn(|i| f64::from(u8::from(i == k)) - u[k] * u[i]);
        let n = norm(x);
        x.map(|v| v / n)
    };
    let e2 = cross(u, e1);
    let (reach1, reach2) = (mass * norm(d) + (mass * spread.max(0.0)).sqrt(), spread.abs() + mass * dot(d, d));
    // Only snap when the measure actually carries uncertainty (`known > 0`); when `known == 0`,
    // keep any nominal departure in the model so small real offsets/asymmetries are never silently discarded.
    let within = |v: f64, reach: f64, known: f64| known > 0.0 && v <= (ROUNDING * reach).max(known);
    let mut made = [false; 2];
    let mut snapped = [0.0; 2];
    let mut center = c;
    let h = mass * norm(r);
    if within(h, reach1, known1) {
        made[0] |= h > 0.0;
        snapped[0] = h;
        center = std::array::from_fn(|i| o[i] + along * u[i]);
        // Shift second-moment tensor to the axis point (parallel-axis theorem: S_axis = S_cm + m r r^T),
        // preserving exact spin-axis inertia I_uu = I_cm_uu + m |r|^2.
        for p in 0..3 {
            for q in 0..3 {
                s[p][q] += mass * r[p] * r[q];
            }
        }
    }
    let sa = |s: &M3, a: V3, b: V3| dot(a, mv(s, &b));
    let (twice, once) = ([0.5 * (sa(&s, e1, e1) - sa(&s, e2, e2)), sa(&s, e1, e2)], [sa(&s, e1, u), sa(&s, e2, u)]);
    let mut take = |x: f64, a: V3, b: V3| {
        (0..3).for_each(|p| (0..3).for_each(|q| s[p][q] -= x * (a[p] * b[q] + b[p] * a[q])));
    };
    let t2 = twice[0].hypot(twice[1]);
    if within(t2, reach2, known2) {
        made[1] |= twice != [0.0, 0.0];
        snapped[1] = add_up(snapped[1], t2);
        take(0.5 * twice[0], e1, e1);
        take(-0.5 * twice[0], e2, e2);
        take(twice[1], e1, e2);
    }
    let t1 = once[0].hypot(once[1]);
    if within(t1, reach2, known2) {
        made[1] |= once != [0.0, 0.0];
        snapped[1] = add_up(snapped[1], t1);
        take(once[0], e1, u);
        take(once[1], e2, u);
    }
    let trace = s[0][0] + s[1][1] + s[2][2];
    (center, std::array::from_fn(|p| std::array::from_fn(|q| if p == q { trace } else { 0.0 } - s[p][q])), made, snapped)
}

// Projects a measurement perturbation `(dm, dc, di)` for a spinning body whose center shifted from
// `center` to `projected` about `axis = (o, u)` and whose inertia is projected when `round[1]`.
// When `exact_sym` is true, `u` is the body's proven exact coordinate symmetry axis (zero slack,
// no added/cut parts) and `center == projected`, so true `dc_perp` about `u` is identically zero
// (while `dc` along `u` is kept intact, including any component transverse to a slightly tilted
// joint axis) and no parallel-axis shift into `d.2` is needed.
// Decomposes the parallel-axis shift into radial and mixed parts and projects them separately so:
// - `z^2 (I - u u^T)` cancels symbolically (large axial offsets never erase radial/axial inertia);
// - when `round[1]` is true, the mixed term `-(v_cross ⊗ u + u ⊗ v_cross)` is identically in the
//   kernel of the inertia projection and is skipped before rounding so it cannot swamp tiny radial
//   deltas on tilted axes (e.g. `u = (0.6, 0, 0.8)` at `z = 1e8 mm`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_measure(mass: f64, center: V3, projected: V3, (o, u): (V3, V3), round: [bool; 2], every: bool, exact_sym: bool, d: &mut (f64, V3, M3)) {
    let project_inertia = |m: &M3| -> M3 {
        match every {
            true => round_part(m, u),
            false => {
                let du: V3 = mv(m, &u);
                let uu = dot(u, du);
                std::array::from_fn(|a| std::array::from_fn(|b| m[a][b] - u[a] * du[b] - du[a] * u[b] + 2.0 * uu * u[a] * u[b]))
            }
        }
    };
    if exact_sym {
        let along_d = dot(d.1, u);
        d.1 = u.map(|x| x * along_d);
        if round[1] {
            d.2 = project_inertia(&d.2);
        }
        return;
    }
    if !round[0] {
        if round[1] {
            d.2 = project_inertia(&d.2);
        }
        return;
    }
    let d0: V3 = std::array::from_fn(|k| center[k] - o[k]);
    let z0 = dot(d0, u);
    let r0: V3 = std::array::from_fn(|k| d0[k] - z0 * u[k]);
    let dp0: V3 = std::array::from_fn(|k| projected[k] - o[k]);
    let zp0 = dot(dp0, u);
    let rp0: V3 = std::array::from_fn(|k| dp0[k] - zp0 * u[k]);
    let along_d = dot(d.1, u);
    let dc_perp: V3 = std::array::from_fn(|k| d.1[k] - along_d * u[k]);
    let rq: V3 = std::array::from_fn(|k| r0[k] + dc_perp[k]);
    let zq = z0 + along_d;
    let mq = mass + d.0;
    let dr: V3 = std::array::from_fn(|k| r0[k] - rp0[k]);
    // Radial contribution to `tr(S) I - S`: `m (2 r0·dc_perp + |dc_perp|^2) + dm (|rq|^2 - |rp0|^2)`.
    let delta_r2 = mass * (2.0 * dot(r0, dc_perp) + dot(dc_perp, dc_perp)) + d.0 * (dot(rq, rq) - dot(rp0, rp0));
    let radial: M3 = std::array::from_fn(|a| {
        std::array::from_fn(|b| {
            (if a == b { delta_r2 } else { 0.0 }) - (mass * (r0[a] * dc_perp[b] + dc_perp[a] * r0[b] + dc_perp[a] * dc_perp[b]) + d.0 * (rq[a] * rq[b] - rp0[a] * rp0[b]))
        })
    });
    if round[1] {
        let base = project_inertia(&d.2);
        let shift = match every {
            // `round_part` of a purely radial parallel-axis tensor `delta_r2 I - S_perp` is exact:
            // `0.5 * delta_r2 * (I + u u^T)`, never touching any `z`-scaled cross terms.
            true => std::array::from_fn(|a| std::array::from_fn(|b| 0.5 * delta_r2 * ((if a == b { 1.0 } else { 0.0 }) + u[a] * u[b]))),
            false => project_inertia(&radial),
        };
        for a in 0..3 {
            for b in 0..3 {
                d.2[a][b] = base[a][b] + shift[a][b];
            }
        }
    } else {
        let v_cross: V3 = std::array::from_fn(|k| (mass * along_d + d.0 * zq) * dr[k] + mq * zq * dc_perp[k]);
        for a in 0..3 {
            for b in 0..3 {
                d.2[a][b] += radial[a][b] - (v_cross[a] * u[b] + u[a] * v_cross[b]);
            }
        }
    }
    d.1 = u.map(|x| x * along_d);
}

// Bounds the non-round `(d2, d1)` second-moment uncertainty lost when `round[1]` strips
// non-round terms from `measure`, accounting for `c_before - o` (when snapped), `about - o`,
// and `c_before - about` (the CM-frame shift of raw mass error when `c_before` stays axially offset).
pub(crate) fn radial_shift_error(c_before: V3, about: V3, (o, u): (V3, V3), snapped_center: bool, first_err: f64, dm: f64) -> f64 {
    let split = |d: V3| -> (f64, f64) {
        let z = dot(d, u);
        let r = norm(std::array::from_fn(|k| d[k] - z * u[k]));
        (r, z.abs())
    };
    let (r_c, z_c) = split(std::array::from_fn(|k| c_before[k] - o[k]));
    let (r_a, z_a) = split(std::array::from_fn(|k| about[k] - o[k]));
    let (r_rel, z_rel) = split(std::array::from_fn(|k| c_before[k] - about[k]));
    let r_h = if snapped_center { r_c.max(r_a) } else { r_a };
    let h_term = if r_h == 0.0 || first_err == 0.0 { 0.0 } else { mul_up(r_h, first_err) };
    let r_m = r_h.max(r_rel);
    let z_m = z_c.max(z_a).max(z_rel).max(r_m);
    let m_term = if r_m == 0.0 || dm == 0.0 { 0.0 } else { mul_up(r_m, mul_up(z_m, dm)) };
    add_up(h_term, m_term)
}

pub(in crate::model) fn spun(mass: f64, center: &V3, inertia: &mut M3, j: f64) {
    inertia[2][2] = j - mass * (center[0] * center[0] + center[1] * center[1]);
}
