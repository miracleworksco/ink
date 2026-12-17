//! A mirror's plane: the cells it cuts, held to the reflection's motion.

use crate::cells::{K, place};
use crate::element::shape_n;
use crate::eval::eval_interval;
use crate::hold;
use crate::occupancy::{at_xi, occupied_spread};
use crate::report::{NamedMessage, Subject};
use crate::solve::settle::Cells;
use crate::solve::study::Study;
use crate::solve::{PENALTY, SolveError};
use ink_core::{V3, eval, interval};
use rayon::prelude::*;

use super::{Clamp, Holds, clamp};

pub(super) fn mirror_fix(st: &Study, cells: &Cells, fi: usize, axis: usize, at: f64, out: &mut Holds) -> Result<(), SolveError> {
    let Study { s, ctx, ndof, ne, ref grid, ref xis, .. } = *st;
    let classified = &cells.classified;
    let fx = &s.fixes[fi];
    // The other half is declared the reflection, loads included: material on one side only.
    let domain = std::array::from_fn(|a| interval::I::new(s.lo[a], s.hi[a]));
    let empty_side = |lower: bool| {
        let mut b = domain;
        if lower {
            b[axis].hi = at.min(b[axis].hi)
        } else {
            b[axis].lo = at.max(b[axis].lo)
        };
        b[axis].lo >= b[axis].hi || eval_interval(&s.shape, ctx, b, None).lo >= 0.0
    };
    let inward = match (empty_side(true), empty_side(false)) {
        (true, false) => 1.0,
        (false, true) => -1.0,
        _ => {
            return Err(SolveError::named(
                s,
                NamedMessage::with_subject(
                    "mirror '",
                    Subject::Fix(fi),
                    format!("' needs the entire part on one side of its cut at {at} mm. Cut the shape at the mirror or use a physical fix"),
                ),
            ));
        }
    };
    let found: Vec<Clamp> = classified
        .par_iter()
        .enumerate()
        .filter_map(|(ci, c)| {
            let (ctr, size) = place(grid, c);
            let t = 2.0 * (at - ctr[axis]) / size;
            if !(-1.0..=1.0).contains(&t) || t * inward >= 1.0 {
                return None;
            }
            let mut m = [0.0; 64];
            // A cut sample centred in air is held where its material is: read at centres, a
            // sliver on its own field was held nowhere.
            let solid = std::cell::OnceCell::new();
            let solid = |k: usize| {
                solid
                    .get_or_init(|| {
                        (c.frac < 1.0).then(|| {
                            let tape = c.tape.as_deref().unwrap_or(&s.shape);
                            let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
                            st.solid_sample_pts(tape, size, &pts, &occupied_spread(tape, ctx, &pts, xis, size))
                        })
                    })
                    .as_ref()
                    .and_then(|q| q[k])
            };
            for (k, &xi) in xis.iter().enumerate() {
                let layer = (k / K.pow(axis as u32)) % K;
                let nearest = (((t + 1.0) * 0.5 * K as f64) as usize).min(K - 1);
                if layer != nearest || c.mask & (1 << k) == 0 {
                    continue;
                }
                let on_plane = |xi: V3| {
                    let mut trace = xi;
                    trace[axis] = t;
                    let mut inside = at_xi(ctr, size, trace);
                    inside[axis] = at + inward * 1e-8 * size;
                    (eval::eval_point(&s.shape, ctx, inside) < 0.0).then_some(trace)
                };
                let Some(trace) = on_plane(xi).or_else(|| solid(k).and_then(|q| on_plane(std::array::from_fn(|a| (q[a] - ctr[a]) * 2.0 / size)))) else {
                    continue;
                };
                let n: [f64; 8] = std::array::from_fn(|i| shape_n(i, trace));
                for i in 0..8 {
                    for j in 0..8 {
                        m[i * 8 + j] += size.powi(3) * n[i] * n[j] / (K * K) as f64;
                    }
                }
            }
            m.iter().any(|v| *v > 0.0).then(|| {
                // Scaled per held volume, so as stiff however little it holds: per volume, a
                // quarter Lame tube's mirror slid and grew 3% too far.
                let vol: f64 = m.iter().sum();
                Clamp { vol, ..clamp(ci, fi, hold::penalty(ndof, &fx.dofs, &m, &[0.0; 24][..ne], PENALTY * c.coef * size / vol)) }
            })
        })
        .collect();
    if found.is_empty() {
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject("mirror '", Subject::Fix(fi), format!("' meets no material on its plane at {at} mm. Place it on the cut face or refine (res r)")),
        ));
    }
    // A support touching its reflection shares one amplitude; prove contact on the cut, since an
    // interval overlap alone admits a disjoint support with an independent copy.
    for (i, support) in s.fixes.iter().enumerate().filter(|(_, f)| !f.free.is_empty()) {
        let mut possible = false;
        let contact = found.iter().any(|cl| {
            let (ctr, size) = place(grid, &classified[cl.cell]);
            let mut trace = std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * size, ctr[a] + 0.5 * size));
            trace[axis] = interval::I::point(at);
            if !support.region.touches_plane(ctx, trace) {
                return false;
            }
            possible = true;
            // Edges included: end plates and pins can be far thinner than a quadrature spacing.
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let offsets = [-0.5 + 1e-8, -0.25, 0.0, 0.25, 0.5 - 1e-8];
            let points: Vec<_> = offsets
                .iter()
                .flat_map(|du| {
                    offsets.iter().map(move |dv| {
                        let mut p = ctr;
                        p[axis] = at;
                        p[u] += du * size;
                        p[v] += dv * size;
                        p
                    })
                })
                .collect();
            support.region.holds_on_surface(ctx, &points, 0.0).into_iter().zip(points).any(|(inside, mut p)| {
                if !inside || eval::eval_point(&s.shape, ctx, p) > 0.0 {
                    return false;
                }
                p[axis] += inward * 1e-8 * size;
                eval::eval_point(&s.shape, ctx, p) < 0.0
            })
        });
        if !contact && possible {
            return Err(SolveError::named(
                s,
                NamedMessage::with_subject(
                    "cannot establish whether the free support '",
                    Subject::Fix(i),
                    "' meets the mirror. Refine (res r), model the whole part, or mark a physical roller (support)",
                ),
            ));
        }
        if contact {
            // Reflection preserves only in-plane slides and turns about the plane normal.
            if support.free.iter().any(|m| m.v[axis] != 0.0 || (0..3).any(|d| d != axis && m.omega[d] != 0.0)) {
                return Err(SolveError::invalid_mirror_named(
                    s,
                    NamedMessage::with_subject(
                        "fix '",
                        Subject::Fix(i),
                        "' has a free motion on a support that may touch the mirror plane and changes under reflection. Model the whole part, or mark a physical roller (support)",
                    ),
                ));
            }
            out.shared_free[i] |= 1 << axis;
        }
    }
    out.clamps.extend(found);
    Ok(())
}
