//! Slivers kept, left, or taken by a neighbour, and the materials cells share.

use crate::cells::{MATERIAL, MAX_DEPTH, Numbering, PROPERTY, Placed, cell_box, face_neighbours, in_cell, lattice, number, place, touch, touching};
use crate::eval::eval_interval;
use crate::gaps::parted;
use crate::occupancy::{Classified, at_xi};
use crate::solve::classify::key;
use crate::solve::study::{Study, alike, same};
use crate::{Boundary, RegionSel};
use ink_core::{V3, eval};
use rayon::prelude::*;

use super::Slivers;
use super::ties::{apart, beside, slivers_by_cell};

/// The slivers kept, left, and taken (returned apart: they join the mesh once its kept cells are asked).
pub(super) fn absorb_slivers(st: &Study, classified: &mut Vec<Classified>, slivers: Vec<Classified>) -> (Slivers, Vec<Classified>) {
    let Study { s, ctx, dims, ref grid, ref xis, .. } = *st;
    let mut taken = std::collections::HashMap::new();
    let mut took = Vec::new();
    if slivers.is_empty() {
        return (Slivers::default(), took);
    }
    let mut sliver_pieces = ink_core::hash::FxMap::<([i64; 3], u8, [u16; 3]), u32>::default();
    for c in &slivers {
        *sliver_pieces.entry(key(c)).or_default() += 1;
    }
    let pieces_count = |k: ([i64; 3], u8, [u16; 3])| -> u32 {
        let mut n = sliver_pieces.get(&k).copied().unwrap_or(0);
        for i in in_cell(classified, dims, k.0) {
            if key(&classified[i]) == k {
                n += 1;
            }
        }
        n
    };
    let whole_at = |k: ([i64; 3], u8, [u16; 3])| -> Option<usize> {
        if sliver_pieces.contains_key(&k) {
            return None;
        }
        let mut hit = None;
        for i in in_cell(classified, dims, k.0) {
            if key(&classified[i]) == k {
                if hit.is_some() {
                    return None;
                }
                hit = Some(i);
            }
        }
        let i = hit?;
        let c = &classified[i];
        (c.lam.is_none() && !c.unconfirmed_material).then_some(i)
    };
    let reached = |c: &Classified| -> bool {
        let (ctr, size) = place(grid, c);
        let b = cell_box(ctr, size);
        let pts = std::cell::OnceCell::new();
        // Films don't prescribe the material's field.
        s.fixes.iter().filter(|f| f.film.is_none()).any(|f| match f.boundary {
            Boundary::Mirror { axis, at } => b[axis].lo <= at && at <= b[axis].hi,
            _ if matches!(f.region, RegionSel::Face { .. }) => {
                f.region.touches_plane(ctx, b)
                    && f.region.occupied(ctx, pts.get_or_init(|| xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect::<Vec<_>>()), size).iter().any(|o| o.0 > 0.0)
            }
            _ => f.region.touches_plane(ctx, b),
        })
    };
    let beyond_hold = |c: &Classified, at: V3| {
        let (ctr, size) = place(grid, c);
        let b = cell_box(ctr, size * (1.0 - 1e-9));
        s.fixes.iter().any(|f| {
            f.film.is_none()
                && !f.normal
                && f.free.is_empty()
                && f.dofs[..st.ndof].iter().all(|&d| d)
                && !matches!(f.boundary, Boundary::Mirror { .. })
                && matches!(&f.region, RegionSel::Field(rt) if eval::eval_point(rt, ctx, at) > 0.0 && eval_interval(rt, ctx, b, None).hi <= 0.0)
        })
    };
    let materials_held = |sl: &Classified, ctr, size| -> Option<Vec<(f64, f64)>> {
        if !st.stiffness_varies(ctr, size) {
            return None;
        }
        let t = sl.tape.as_deref().unwrap_or(&s.shape);
        let (pts, occ, _) = st.sampled(t, ctr, size);
        let held: Vec<V3> = st.solid_sample_pts(t, size, &pts, &occ).into_iter().enumerate().filter(|&(i, _)| sl.mask >> i & 1 == 1).filter_map(|x| x.1).collect();
        Some(st.coef_at(&held).into_iter().zip(st.nu_at(&held)).collect())
    };
    enum Route {
        Take(usize),
        Keep { on_face: bool },
        Leave,
    }
    let routes: Vec<_> = slivers
        .par_iter()
        .map(|sl| {
            // A cell beyond a face on its plane can hold a rounding's worth.
            let Some(m) = sl.moments.as_ref().filter(|m| m[0] > 1e-12 * 8.0 * sl.coef) else { return (Route::Leave, false) };
            // Past the call's time limit the rest are left unrouted; `settle` stops on return.
            if sl.unconfirmed_material || sl.thin & PROPERTY != 0 || ink_kernel::stop::reached() {
                return (Route::Leave, false);
            }
            let centre = [m[1] / m[0], m[3] / m[0], m[9] / m[0]];
            let (ctr, size) = place(grid, sl);
            let at = at_xi(ctr, size, centre);
            let faces = std::cell::OnceCell::new();
            let faces = || faces.get_or_init(|| face_neighbours(classified, sl, |g| in_cell(classified, dims, g)).filter(|&i| touching(sl, &classified[i])).collect::<Vec<_>>());
            let material = std::cell::OnceCell::new();
            let material = || {
                material.get_or_init(|| {
                    let held = materials_held(sl, ctr, size);
                    let one = held.as_ref().is_none_or(|m| m.iter().all(|&(k, nu)| alike(k, sl.coef) && alike(nu, sl.nu)));
                    (held, one)
                })
            };
            let can_keep = sl.thin & MATERIAL == 0;
            let host = if pieces_count(key(sl)) == 1 {
                let reached_sliver = reached(sl);
                let n = 1i64 << sl.level;
                let g: [i64; 3] = std::array::from_fn(|a| sl.idx[a] * n + i64::from(sl.sub[a]));
                (0..27i64)
                    .filter(|&k| k != 13)
                    .filter_map(|k| {
                        let o = [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1];
                        if (0..3).any(|a| o[a] != 0 && o[a] as f64 * centre[a] <= 0.0) {
                            return None;
                        }
                        let p: [i64; 3] = std::array::from_fn(|a| g[a] + o[a]);
                        let i = whole_at((p.map(|v| v.div_euclid(n)), sl.level, p.map(|v| v.rem_euclid(n) as u16)))?;
                        let c = &classified[i];
                        if parted(sl, c) || !same(c.coef, sl.coef) || !same(c.nu, sl.nu) || !material().1 {
                            return None;
                        }
                        let keep = reached_sliver || reached(c);
                        let axes = o.iter().filter(|&&v| v != 0).count();
                        let supported = || if axes == 1 { faces().contains(&i) } else { touch(sl.mask, c.mask, o) };
                        (!keep || can_keep && supported() && !beyond_hold(c, at)).then_some((i, o, keep, axes))
                    })
                    // Prefer absorption, then more material, then a shared face or edge.
                    .max_by(|a, b| b.2.cmp(&a.2).then(classified[a.0].frac.total_cmp(&classified[b.0].frac)).then(b.3.cmp(&a.3)))
            } else {
                None
            };
            let host_on_face = host.is_some_and(|(i, o, keep, axes)| axes == 1 && (keep || touch(sl.mask, classified[i].mask, o)));
            let route = match host {
                Some((i, _, false, _)) => Route::Take(i),
                Some(_) => Route::Keep { on_face: host_on_face || !faces().is_empty() },
                None if can_keep && faces().iter().any(|&i| !beyond_hold(&classified[i], at)) => Route::Keep { on_face: true },
                None => Route::Leave,
            };
            // A mixed sliver's mean may match a neighbour without sharing either material.
            let unalike = !host_on_face && !faces().is_empty() && {
                let unmatched = |k, nu| !faces().iter().any(|&i| of_material(&classified[i], k, nu));
                let (held, one) = material();
                if *one { unmatched(sl.coef, sl.nu) } else { held.as_ref().is_none_or(|m| m.is_empty() || m.iter().any(|&(k, nu)| unmatched(k, nu))) }
            };
            (route, unalike)
        })
        .collect();

    let mut left = Vec::new();
    let mut kept = Vec::new();
    let mut unalike = Vec::new();
    for (sl, (route, lacks_material)) in slivers.into_iter().zip(routes) {
        if lacks_material {
            unalike.push(place(grid, &sl).0);
        }
        match route {
            Route::Leave => left.push(sl),
            Route::Keep { on_face } => kept.push((sl, on_face)),
            Route::Take(i) => {
                taken.insert(key(&sl), key(&classified[i]));
                took.push(sl);
            }
        }
    }

    // A sliver held by an edge alone is a hinge; leaving a bridge can unhold a run beyond it.
    leave_unheld(&mut kept, &mut left);
    // The partition in settle preserves the cell order used by bridges.
    let mut drop = bridges(classified, kept.iter().map(|(c, _)| c), dims);
    if !drop.is_empty() {
        drop.sort_unstable();
        leave_slivers(&mut kept, &mut left, |i| drop.binary_search(&i).is_ok());
        leave_unheld(&mut kept, &mut left);
    }
    if !kept.is_empty() {
        classified.extend(kept.into_iter().map(|(c, _)| c));
        classified.par_sort_by_key(|c| st.order(c));
    }
    let volume = left.iter().map(|c| c.frac * place(grid, c).1.powi(3)).sum();
    (Slivers { taken, left, volume, unalike, apart: None }, took)
}

fn leave_slivers(kept: &mut Vec<(Classified, bool)>, left: &mut Vec<Classified>, drop: impl Fn(usize) -> bool) {
    let mut i = 0;
    left.extend(
        kept.extract_if(.., |_| {
            let remove = drop(i);
            i += 1;
            remove
        })
        .map(|(c, _)| c),
    );
}

fn leave_unheld(kept: &mut Vec<(Classified, bool)>, left: &mut Vec<Classified>) {
    let mut held: Vec<bool> = kept.iter().map(|(_, on_face)| *on_face).collect();
    if held.iter().all(|&h| h) {
        return;
    }
    let by_cell = slivers_by_cell(kept.iter().map(|(c, _)| c));
    let mut visit: Vec<_> = (0..kept.len()).filter(|&i| held[i]).collect();
    while let Some(i) = visit.pop() {
        let c = &kept[i].0;
        for &j in beside(c).flat_map(|g| by_cell.get(&g).into_iter().flatten()) {
            if !held[j] && face_to_face(c, &kept[j].0) && touching(c, &kept[j].0) {
                held[j] = true;
                visit.push(j);
            }
        }
    }
    leave_slivers(kept, left, |i| !held[i]);
}

/// Slivers that would join cells the mesh holds apart; leaving one can clear a later one.
pub(super) fn bridges<'a>(cells: &[Classified], alone: impl IntoIterator<Item = &'a Classified>, dims: [i64; 3]) -> Vec<usize> {
    let mut on: Vec<_> = alone.into_iter().collect();
    if on.is_empty() {
        return Vec::new();
    }
    let Numbering { cell_nodes, hung_on, .. } = number(cells, dims, cells.iter().map(|c| c.level).max().unwrap_or(0), &[], false);
    let mut indices: Vec<_> = (0..on.len()).collect();
    let mut out = Vec::new();
    while let Err((i, _)) = apart(cells, &[], &on, dims, &cell_nodes, &hung_on) {
        on.remove(i);
        out.push(indices.remove(i));
    }
    out
}

pub(super) fn face_to_face(a: &impl Placed, b: &impl Placed) -> bool {
    let ((la, sa), (lb, sb)) = (lattice(a, MAX_DEPTH), lattice(b, MAX_DEPTH));
    let overlap: [i64; 3] = std::array::from_fn(|d| (la[d] + sa).min(lb[d] + sb) - la[d].max(lb[d]));
    overlap.iter().all(|&o| o >= 0) && overlap.iter().filter(|&&o| o == 0).count() == 1
}

fn materials(c: &Classified) -> impl Iterator<Item = (f64, f64)> {
    let (a, b) = c.lam.as_deref().map_or(((c.coef, c.nu), None), |l| (l.a, Some(l.b)));
    std::iter::once(a).chain(b)
}

fn of_material(c: &Classified, coef: f64, nu: f64) -> bool {
    materials(c).any(|(k, v)| alike(k, coef) && alike(v, nu))
}

pub(in crate::solve) fn shares_material(a: &Classified, b: &Classified) -> bool {
    materials(a).any(|(k, nu)| of_material(b, k, nu))
}
