//! The lips a hold leaves: a thin free lip past a trace, a dropped lip beside a hold, and the nodes only
//! held material reaches.

use crate::cells::{K, MIN_FRACTION, SLAB, face_neighbours, place, rounded};
use crate::eval::{eval_interval, eval_points};
use crate::occupancy::{Classified, at_xi};
use crate::report::{Actor, HeldIssue, NamedMessage, Subject};
use crate::solve::SolveError;
use crate::solve::holds::{HeldPart, Holds, material_of};
use crate::solve::settle::Cells;
use crate::solve::study::Study;
use crate::{Load, RegionSel, hold};
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Reads, ThinLip, axis, cell_box, free_exit, may_reach};

pub(super) fn thin_lip(reads: &Reads, held_parts: &[HeldPart], untraced: &[(usize, usize, hold::Trace)], absorbed: &HashMap<usize, f64>) -> Option<ThinLip> {
    let st = reads.st;
    let Study { s, ctx, ndof, h, ref grid, ref distributing, .. } = *st;
    let classified = &reads.cells.classified;
    let pieces: Vec<(usize, usize, hold::Trace)> =
        held_parts.iter().filter(|p| !distributing[p.fix]).flat_map(|p| p.traces.iter().map(move |t| (p.cell, p.fix, *t))).chain(untraced.iter().copied()).collect();
    // Pieces from `traced_pieces` on are untraced: their lips are held with their fix.
    let traced_pieces = pieces.len() - untraced.len();
    let sample = |ci: usize| place(grid, &classified[ci]).1 / K as f64;
    let from = |x: &(usize, usize, hold::Trace), d: f64| -> V3 {
        let (ctr, size) = place(grid, &classified[x.0]);
        let q = at_xi(ctr, size, x.2.xi);
        std::array::from_fn(|a| q[a] - x.2.n[a] * d)
    };
    let far_pts: Vec<V3> = pieces.iter().map(|x| from(x, K as f64 * sample(x.0))).collect();
    let beyond = st.local.eval(&far_pts);
    let cand: Vec<usize> = (0..pieces.len()).filter(|&i| beyond[i] > 0.0).collect();
    let ends: Vec<(usize, f64)> = cand
        .par_chunks(64)
        .flat_map_iter(|chunk| {
            let m = chunk.len();
            let mut qs = Vec::with_capacity(m);
            let mut ns = Vec::with_capacity(m);
            let mut lo = vec![0.0f64; m];
            let mut hi = Vec::with_capacity(m);
            let (mut blo, mut bhi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &i in chunk {
                let x = &pieces[i];
                let (ctr, size) = place(grid, &classified[x.0]);
                let q = at_xi(ctr, size, x.2.xi);
                let span = K as f64 * (size / K as f64);
                let end = std::array::from_fn::<f64, 3, _>(|a| q[a] - x.2.n[a] * span);
                for a in 0..3 {
                    blo[a] = blo[a].min(q[a].min(end[a]));
                    bhi[a] = bhi[a].max(q[a].max(end[a]));
                }
                qs.push(q);
                ns.push(x.2.n);
                hi.push(span);
            }
            let bx: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a], bhi[a]));
            let t = st.local.tape_over(&bx);
            let mut mid_pts = Vec::with_capacity(m);
            let mut vals = Vec::with_capacity(m);
            for _ in 0..40 {
                mid_pts.clear();
                for j in 0..m {
                    let mid = 0.5 * (lo[j] + hi[j]);
                    mid_pts.push(std::array::from_fn(|a| qs[j][a] - ns[j][a] * mid));
                }
                eval_points(&t, ctx, &mid_pts, &mut vals);
                for j in 0..m {
                    let mid = 0.5 * (lo[j] + hi[j]);
                    if vals[j] <= 0.0 {
                        lo[j] = mid;
                    } else {
                        hi[j] = mid;
                    }
                }
            }
            chunk.iter().zip(lo).filter_map(|(&i, d)| (d > if pieces[i].2.wt == 0.0 { 0.0 } else { 1e-9 * sample(pieces[i].0) }).then_some((i, d))).collect::<Vec<_>>()
        })
        .collect();
    let end_pts: Vec<V3> = ends.iter().map(|&(i, d)| from(&pieces[i], d)).collect();
    let faces = st.local.grads(&end_pts);
    let facing: Vec<(usize, f64)> = ends
        .iter()
        .zip(&faces)
        .filter(|((i, _), g)| v3::direction([g[1], g[2], g[3]]).is_some_and(|out| -v3::dot(out, pieces[*i].2.n) > std::f64::consts::FRAC_1_SQRT_2))
        .map(|(e, _)| *e)
        .collect();
    // A lip is of one thickness: half its edge's area within a tenth of its thickest. A fillet root or
    // shallow wedge tapers from nothing and joins material the cells carry.
    let of_one_thickness = |within: &dyn Fn(usize, f64) -> bool| -> Vec<(usize, f64)> {
        let mut by_fix: BTreeMap<usize, Vec<(usize, f64)>> = BTreeMap::new();
        facing.iter().filter(|x| within(x.0, x.1)).for_each(|&(i, d)| by_fix.entry(pieces[i].1).or_default().push((i, d)));
        by_fix
            .into_values()
            .filter_map(|mut of| {
                of.sort_by(|a, b| a.1.total_cmp(&b.1));
                let (all, thickest) = (of.iter().map(|x| pieces[x.0].2.w).sum::<f64>(), of.last()?.1);
                let mut below = 0.0;
                let middle = of.iter().find(|x| {
                    below += pieces[x.0].2.w;
                    below >= 0.5 * all
                })?;
                (middle.1 > 0.9 * thickest).then_some(of)
            })
            .flatten()
            .collect()
    };
    // Under a sample thick a lip may not carry a pressure or film on its face; under a cell and traced, no
    // node lies in it, so loads spread through its thickness cannot pass (a face pressure can).
    let lips = of_one_thickness(&|i, d| d < sample(pieces[i].0));
    let mut wide = of_one_thickness(&|i, _| i < traced_pieces);
    wide.extend(lips.iter().copied());
    let across: HashMap<usize, (usize, f64)> = facing
        .iter()
        .filter_map(|&(i, d)| {
            let (ci, _, t) = &pieces[i];
            let exit = free_exit(t, place(grid, &classified[*ci]).1);
            (i >= traced_pieces || t.wt == 0.0).then(|| reads.over(*ci, t)).flatten().filter(|&k| d > exit && classified[k].frac < MIN_FRACTION).map(|k| (i, (k, exit)))
        })
        .collect();
    wide.extend(facing.iter().copied().filter(|&(i, _)| across.contains_key(&i)));
    wide.sort_unstable_by_key(|x| x.0);
    wide.dedup_by_key(|x| x.0);
    // A traced, grid-aligned lip between parallel faces in one cell carries a pressure linearly across it,
    // if its free material survives the floor.
    let carries_pressure = |(i, d): (usize, f64)| {
        let (ci, _, trace) = pieces[i];
        let c = &classified[ci];
        if i >= traced_pieces
            || trace.wt != trace.w
            || !trace.n.iter().zip(trace.xi).any(|(n, xi)| n.abs() >= 1.0 - 1e-12 && xi.abs() < 1.0 - 1e-9)
            || absorbed.contains_key(&ci)
            || reads.free_of(ci)[0] < MIN_FRACTION * 8.0 * c.coef
        {
            return false;
        }
        let (ctr, size) = place(grid, c);
        let face = from(&pieces[i], d);
        let g = crate::eval::eval_grads(&s.shape, ctx, &[face])[0];
        d >= MIN_FRACTION * size
            && !st.stiffness_varies(ctr, size)
            && v3::direction([g[1], g[2], g[3]]).is_some_and(|out| -v3::dot(out, trace.n) >= 1.0 - 1e-12)
            && (0..3).all(|a| (face[a] - ctr[a]).abs() <= (0.5 + 1e-9) * size)
    };
    let face_of = |set: &[(usize, f64)]| -> Vec<V3> { set.iter().map(|&(j, d)| from(&pieces[j], d)).collect() };
    let holds = |r: &RegionSel, at: &[V3]| r.occupied(ctx, at, 1e-6 * h).iter().any(|o| o.0 > 0.0);
    // A load passes through the lip only on an axis its fix holds (an in-plane pull over a roller does not).
    let pushes = |t: &hold::Trace, force: V3| (0..ndof).any(|d| force[d] != 0.0 && t.p[d][d] != 0.0);
    let side_face = |r: &RegionSel, j: usize, d: f64, pressure: bool| {
        let (ci, fix, t) = &pieces[j];
        let exit = free_exit(t, place(grid, &classified[*ci]).1);
        let thin = d < sample(*ci);
        let free = |p| match &s.fixes[*fix].region {
            RegionSel::Field(t) => eval::eval_point(t, ctx, p) > 0.0,
            _ => true,
        };
        // On a side, only the pressure component along a held direction passes through the lip.
        let side_pressure = |_, n| v3::dot(n, t.n) >= -std::f64::consts::FRAC_1_SQRT_2 && v3::norm(t.p.map(|row| v3::dot(row, n))) > 1e-12;
        let on = |cell, mid| face_on_sliver(st, &classified[cell], r, from(&pieces[j], mid), free, pressure.then_some(&side_pressure));
        (thin && exit > 1e-9 * h && on(*ci, 0.5 * d.min(exit)))
            || across.get(&j).map(|&(cell, _)| cell).or_else(|| (thin && d > exit).then(|| reads.over(*ci, t)).flatten()).is_some_and(|cell| on(cell, 0.5 * (exit + d)))
    };
    // An untraced lip the part's face closes within its cell is held with its fix: what is spread through
    // it goes into the hold.
    let within = |i: usize, d: f64| i >= traced_pieces && d <= free_exit(&pieces[i].2, place(grid, &classified[pieces[i].0]).1);
    let span = |i: usize, end: f64| {
        let start = if i < traced_pieces { 0.0 } else { across.get(&i).map_or(0.0, |x| x.1) };
        let (a, b) = (from(&pieces[i], start), from(&pieces[i], end));
        std::array::from_fn(|k| interval::I::new(a[k].min(b[k]), a[k].max(b[k])))
    };
    // A lip held with its fix holds the cell's whole free material: what reaches any of it, between the
    // traces as on them, goes into the hold. Once per cell and fix.
    let reaches = |r: &RegionSel, seen: &mut HashSet<(usize, usize)>, (j, _): (usize, f64)| {
        let (ci, fix, _) = pieces[j];
        let (ctr, size) = place(grid, &classified[ci]);
        seen.insert((ci, fix)) && may_reach(st, r, fix, cell_box(ctr, size), 10)
    };
    let reaches_held = |r: &RegionSel| {
        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        wide.iter().copied().find(|&(j, d)| within(j, d) && reaches(r, &mut seen, (j, d)))
    };
    let through = |l: &Load| -> Option<(usize, f64)> {
        let r = &l.region;
        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        wide.iter().copied().filter(|x| l.total_t.is_some() || l.torque.is_some() || pushes(&pieces[x.0].2, l.total)).find(|&(j, d)| {
            if within(j, d) {
                return reaches(r, &mut seen, (j, d));
            }
            let has_span = j < traced_pieces || across.contains_key(&j);
            match r {
                RegionSel::Field(_) => has_span && r.touches_plane(ctx, span(j, d)),
                RegionSel::Face { .. } => (has_span && holds(r, &[from(&pieces[j], d)])) || side_face(r, j, d, false),
            }
        })
    };
    let area_of = |set: &[(usize, f64)]| set.iter().map(|&(j, _)| pieces[j].2.w).sum::<f64>();
    // Another fix holding the lip's face makes it no free face.
    let on_face = face_of(&lips);
    let fixes: HashSet<usize> = lips.iter().map(|&(j, _)| pieces[j].1).collect();
    let other = |film: bool| {
        let fixes = &fixes;
        s.fixes.iter().enumerate().filter(move |(j, f)| !fixes.contains(j) && f.film.is_some() == film)
    };
    let pressure_lips: Vec<_> = lips.iter().copied().filter(|&lip| !carries_pressure(lip)).collect();
    let pressure_faces = face_of(&pressure_lips);
    let thinnest_of = |set: &[(usize, f64)]| set.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1));
    let thinnest = thinnest_of(&pressure_lips);
    let on_side = |r, pressure| lips.iter().copied().find(|&(i, d)| side_face(r, i, d, pressure));
    let pressed = s
        .loads
        .iter()
        .enumerate()
        .filter(|(_, l)| l.pressure.is_some())
        .find_map(|(li, l)| {
            thinnest
                .filter(|_| holds(&l.region, &pressure_faces))
                .map(|at| (&pressure_lips, at))
                .or_else(|| on_side(&l.region, true).map(|at| (&lips, at)))
                .map(|(set, at)| (set, at, Actor::Load { index: li, heat: ndof == 1 }))
        })
        .or_else(|| {
            other(true).find_map(|(fi, f)| {
                let at = if holds(&f.region, &on_face) { thinnest_of(&lips) } else { on_side(&f.region, false) };
                at.map(|at| (&lips, at, Actor::Film(fi)))
            })
        });
    // A pressure reaching a held lip's free material anywhere in its cell goes into the hold, as a load does.
    let spread = s
        .loads
        .iter()
        .enumerate()
        .find_map(|(li, l)| if l.pressure.is_some() { reaches_held(&l.region) } else { through(l) }.map(|at| (Actor::Load { index: li, heat: ndof == 1 }, at)))
        .or_else(|| {
            let (rho, g) = s.body.as_ref()?;
            wide.iter()
                .copied()
                .find(|&(i, d)| {
                    across.contains_key(&i) && pushes(&pieces[i].2, *g) && {
                        let density = eval_interval(rho, ctx, span(i, d), None);
                        density.lo < 0.0 || density.hi > 0.0
                    }
                })
                .map(|at| (Actor::Gravity, at))
        });
    match (thinnest, pressed, spread) {
        (_, Some((set, (i, thin), by)), _) => {
            let ci = pieces[i].0;
            Some(ThinLip::Acted(HeldIssue::LipActed {
                fix: pieces[i].1,
                thin,
                at: rounded(from(&pieces[i], 0.0)),
                area: area_of(set),
                limit: sample(ci),
                two_cells: 2.0 * place(grid, &classified[ci]).1,
                within: false,
                by,
            }))
        }
        (_, _, Some((by, (i, thick)))) => {
            let ci = pieces[i].0;
            Some(ThinLip::Acted(HeldIssue::LipActed {
                fix: pieces[i].1,
                thin: thick,
                at: rounded(from(&pieces[i], 0.0)),
                area: area_of(&wide),
                limit: K as f64 * sample(ci),
                two_cells: 2.0 * place(grid, &classified[ci]).1,
                within: true,
                by,
            }))
        }
        (Some((i, thin)), None, None) => {
            let ci = pieces[i].0;
            let held_by = other(false).find(|(_, f)| holds(&f.region, &on_face)).map(|(j, _)| j);
            Some(ThinLip::Idle {
                fix: pieces[i].1,
                thin,
                at: rounded(from(&pieces[i], 0.0)),
                area: area_of(&pressure_lips),
                limit: sample(ci),
                two_cells: 2.0 * place(grid, &classified[ci]).1,
                held_by,
            })
        }
        (None, _, None) => None,
    }
}

/// Projects from within the lip, which can start past the cell's last material sample.
fn face_on_sliver(st: &Study, c: &Classified, r: &RegionSel, at: V3, free: impl Fn(V3) -> bool, pressure: Option<&dyn Fn(V3, V3) -> bool>) -> bool {
    let RegionSel::Face { shape, tag, normal, depth } = r else { return false };
    let Study { ctx, ref grid, .. } = *st;
    let (ctr, size) = place(grid, c);
    let touches = |n| {
        let on = crate::surface::onto_surface(shape, ctx, &[at], n, size);
        let p = on[0];
        if (0..3).any(|a| (p[a] - ctr[a]).abs() > (0.5 + 1e-9) * size) || !free(p) || !RegionSel::face_members(shape, *tag, *normal, ctx, &on, *depth, 1e-9 * size)[0] {
            return false;
        }
        pressure.is_none_or(|accepts| {
            let g = crate::eval::eval_grads(shape, ctx, &on)[0];
            v3::direction([g[1], g[2], g[3]]).is_some_and(|n| accepts(p, n))
        })
    };
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    normal.map_or_else(|| axes.into_iter().any(|a| touches(a) || touches(v3::scale(a, -1.0))), touches)
}

/// A dropped lip beside a hold has no trace, and its side can be missing from the cells or surface mesh.
pub(super) fn dropped_lip_load(reads: &Reads, holds: &Holds, absorbed: &HashMap<usize, f64>) -> Option<ThinLip> {
    let Study { s, ctx, ndof, ref grid, .. } = *reads.st;
    let faces: Vec<_> = s
        .fixes
        .iter()
        .enumerate()
        .filter(|(_, f)| f.film.is_some())
        .map(|(fi, f)| (&f.region, Actor::Film(fi), None))
        .chain(s.loads.iter().enumerate().map(|(li, l)| (&l.region, Actor::Load { index: li, heat: ndof == 1 }, Some(l))))
        .filter(|(r, ..)| matches!(r, RegionSel::Face { .. }))
        .collect();
    if faces.is_empty() {
        return None;
    }
    let cells = reads.cells;
    for sl in &cells.slivers.left {
        let Some(m) = sl.moments.as_ref().filter(|m| m[0] > 1e-12 * 8.0 * sl.coef) else { continue };
        let neighbours: Vec<_> = face_neighbours(&cells.classified, sl, |idx| cells.classified_at(reads.st, idx)).collect();
        if neighbours.iter().any(|&i| reads.free_of(i)[0] > 1e-9 * material_of(&cells.classified[i])[0] && !absorbed.contains_key(&i)) {
            continue;
        }
        let (ctr, size) = place(grid, sl);
        let centre = at_xi(ctr, size, [m[1] / m[0], m[3] / m[0], m[9] / m[0]]);
        for ci in neighbours {
            let Some(table) = reads.tables.get(&ci) else { continue };
            let free_on = |p, axes: [bool; 3]| (0..ndof).any(|d| axes[d] && holds.held_free_at(reads.st, ci, d, p).is_some());
            for &fi in &table.fixes {
                let RegionSel::Field(region) = &s.fixes[fi].region else { continue };
                let g = crate::eval::eval_grads(region, ctx, &[centre])[0];
                let Some(n) = v3::direction([g[1], g[2], g[3]]) else { continue };
                // Two projections bound the free material, even with the centroid inside the hold.
                let end = crate::surface::onto_surface(&s.shape, ctx, &[centre], n, size)[0];
                if !free_on(end, [true; 3]) {
                    continue;
                }
                let start = if g[0] > 0.0 { centre } else { crate::surface::onto_surface(region, ctx, &[centre], n, size)[0] };
                let mid = v3::scale(v3::add(start, end), 0.5);
                if let Some(&(_, by, _)) = faces.iter().find(|&&(r, _, load)| {
                    let pressure = load.is_some_and(|l| l.pressure.is_some());
                    let axes = std::array::from_fn(|d| load.is_none_or(|l| l.torque.is_some() || l.total_t.is_some() || l.total[d] != 0.0));
                    let free = |p| pressure || free_on(p, axes);
                    let along_normal = |p, n: V3| free_on(p, n.map(|v| v.abs() > 1e-12));
                    face_on_sliver(reads.st, sl, r, mid, free, pressure.then_some(&along_normal))
                }) {
                    return Some(ThinLip::Acted(HeldIssue::SliverActed { fix: fi, at: rounded(mid), by }));
                }
            }
        }
    }
    None
}

pub(super) fn inert(reads: &Reads, held_parts: &[HeldPart], absorbed: &HashMap<usize, f64>) -> Vec<[bool; 3]> {
    let Study { s, ndof, .. } = *reads.st;
    let Cells { ref classified, ref cell_nodes, ref node_idx, .. } = *reads.cells;
    let mut wholly: HashMap<usize, [bool; 3]> = HashMap::new();
    for on in held_parts.chunk_by(|a, b| a.cell == b.cell) {
        let ci = on[0].cell;
        let whole = material_of(&classified[ci])[0];
        let absorbed = absorbed.contains_key(&ci);
        if absorbed || reads.free_of(ci)[0] <= 1e-9 * whole {
            let mut axes = [false; 3];
            for p in on.iter().filter(|p| p.vol > 0.0) {
                (0..ndof).for_each(|d| axes[d] |= s.fixes[p.fix].dofs[d]);
            }
            if !absorbed {
                for (d, a) in axes.iter_mut().enumerate().take(ndof) {
                    *a &= reads.material_where(ci, &reads.free_on(axis(d)))[0] <= 1e-9 * whole;
                }
            }
            wholly.insert(ci, axes);
        }
    }
    let mut inert = vec![[true; 3]; node_idx.len()];
    for (ci, nodes) in cell_nodes.iter().enumerate() {
        let axes = wholly.get(&ci).copied().unwrap_or([false; 3]);
        for &n in nodes {
            (0..3).for_each(|d| inert[n as usize][d] &= axes[d]);
        }
    }
    inert
}

/// Refuses free material thinner than a cell that another held value lies across: the two strain it by their
/// difference over its thickness. Left to a hold (`untraced`: under `MIN_FRACTION` of its cells, nothing freer
/// beyond) it is read as unstrained; in a cell parted there it can fill too little of any cell to be read.
/// Looked for along the hold's free normal, through the part.
pub(super) fn strained(st: &Study, cells: &Cells, held_parts: &[HeldPart], untraced: &[(usize, usize, hold::Trace)]) -> Result<(), SolveError> {
    let Study { s, ctx, ndof, ref grid, ref distributing, ref timed, .. } = *st;
    let regions: Vec<(usize, &crate::tape::Tape)> = s
        .fixes
        .iter()
        .enumerate()
        .filter(|&(fi, fx)| !distributing[fi] && !fx.normal && fx.film.is_none() && !matches!(fx.boundary, crate::Boundary::Mirror { .. }))
        .filter_map(|(fi, fx)| if let RegionSel::Field(t) = &fx.region { Some((fi, &**t)) } else { None })
        .collect();
    /// The most halvings of one line down to a rounding; past them its pieces are halved to `COARSE` of a cell alone,
    /// and one still not shown is taken for free material. A line along the part's own face is shown in neither the
    /// part nor the air at any length, and took a billion.
    const FINE: usize = 1024;
    const COARSE: f64 = 1.0 / 1024.0;
    let across = |&(ci, fi, ref t): &(usize, usize, hold::Trace)| -> Option<(usize, usize, V3, f64, f64, f64)> {
        let (ctr, size) = place(grid, &cells.classified[ci]);
        let q = at_xi(ctr, size, t.xi);
        let at = |d: f64| v3::sub(q, v3::scale(t.n, d));
        let least = 1e-9 * size;
        let along = |a: V3, b: V3| std::array::from_fn(|k| interval::I::new(a[k].min(b[k]), a[k].max(b[k])));
        if !regions.iter().any(|(_, r)| eval_interval(r, ctx, along(at(least), at(size)), None).lo < 0.0) {
            return None;
        }
        let value = |f: usize, p: V3| st.values_at(&s.fixes[f], &[p])[0];
        let own = value(fi, q);
        // Nearest first; the hold's own edge, a rounding off, is no other until free material is seen.
        let (mut todo, mut free, mut halved) = (vec![(least, size)], false, 0);
        while let Some((from, to)) = todo.pop() {
            let (a, b) = (at(from), at(to));
            let part = along(a, b);
            let solid = eval_interval(&s.shape, ctx, part, None);
            if solid.lo > 0.0 {
                return None;
            }
            let on: Vec<(usize, f64)> = regions.iter().map(|&(f, r)| (f, eval_interval(r, ctx, part, None))).filter(|x| x.1.lo < 0.0).map(|x| (x.0, x.1.hi)).collect();
            if on.is_empty() && solid.hi <= 0.0 {
                free = true;
                continue;
            }
            let floor = if halved < FINE { least } else { COARSE * size };
            if to - from > floor && !(solid.hi <= 0.0 && on.iter().all(|x| x.1 < 0.0)) {
                halved += 1;
                let mid = 0.5 * (from + to);
                todo.extend([(mid, to), (from, mid)]);
                continue;
            }
            free |= on.is_empty();
            for (f, _) in on.into_iter().filter(|x| x.0 != fi || free) {
                let other = value(f, a);
                // Another fix may move against this one by its free motions, or in time.
                let apart = f != fi && (!s.fixes[f].free.is_empty() || !s.fixes[fi].free.is_empty() || timed[f] || timed[fi]);
                if let Some(d) = (0..ndof).find(|&d| {
                    let (x, y) = (own[d], other[d]);
                    t.p[d][d] != 0.0 && s.fixes[f].dofs[d] && (apart || (x - y).abs() > 1e-9 * x.abs().max(y.abs()).max(1e-12))
                }) {
                    return Some((fi, f, q, from, own[d], other[d]));
                }
            }
        }
        None
    };
    let parted = cells.classified.iter().any(|c| c.resolved & SLAB != 0);
    let kept = || held_parts.par_iter().filter(|p| parted && !distributing[p.fix]).find_map_first(|p| p.traces.iter().find_map(|t| across(&(p.cell, p.fix, *t))));
    let Some((a, b, q, gap, x, y)) = untraced.par_iter().find_map_first(across).or_else(kept) else { return Ok(()) };
    let tail = format!(
        "' hold the part at different values ({x} and {y}) {gap:.3e} mm apart near {:?} mm: what they strain between them is thinner than a cell there, too thin for them to carry. Refine (res r) to under that gap, or hold both sides at one value",
        rounded(q)
    );
    Err(SolveError::named(s, NamedMessage::with_two("fixes '", Subject::Fix(a), "' and '", Subject::Fix(b), tail)))
}
