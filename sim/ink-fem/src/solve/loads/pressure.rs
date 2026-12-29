//! Pressure loads: facets clipped to cells and landed piece by piece, less what a hold already carries.

use crate::cells::place;
use crate::element::shape_n;
use crate::eval::{eval_interval, eval_points};
use crate::report::{Actor, Gather, HeldIssue, Incomplete, NamedMessage, PRESSURE_COVERAGE_LIMIT, Subject};
use crate::solve::SolveError;
use crate::solve::assemble::{Mesh, Model};
use crate::solve::holds::{Landing, Surfaces};
use crate::solve::study::Study;
use crate::surface::{
    CUT_DEPTH, Facet, ON_SURFACE, RIM, SHARE_READ, Strip, carrier, clip_facets, face_strips, facet_cut_tape, half_spaces, integrate_pressure, rim_pieces, six_points, split_by_hold,
};
use crate::system::System;
use crate::tape::Tape;
use crate::{Load, RegionSel};
use ink_core::{V3, eval, interval, tape, v3};
use rayon::prelude::*;
use std::sync::Arc;

use super::{Loads, add_axis_moment, holds_still};

pub(super) fn pressure_load(
    model: &Model,
    sys: &System,
    f: &mut [f64],
    f_loads_abs: &mut [f64],
    surf: &mut Surfaces,
    incomplete: &mut Vec<Incomplete>,
    out: &mut Loads,
    li: usize,
    l: &Load,
    pt: &Arc<Tape>,
) -> Result<bool, SolveError> {
    let Model { st, holds, mesh, .. } = *model;
    let Study { s, ctx, ndof, h, ref grid, .. } = *st;
    let Mesh { ref final_pos, ref held_geometry, ref classified_of, .. } = *mesh;
    let Loads {
        ref mut applied,
        ref mut applied_moments,
        ref mut held_load,
        ref mut held_moment,
        ref mut landed,
        ref mut pressure_lost,
        ref mut pressure_error,
        ref mut footprints,
        ..
    } = *out;
    // Every sample's load must land: load missing unevenly bends thin shells.
    let exact_surface = surf.pressure.is_some();
    let (pts, samples) = surf.sampled(st, exact_surface);
    let domain = std::array::from_fn(|a| interval::I::new(s.lo[a], s.hi[a]));
    let clipped = match &l.region {
        RegionSel::Field(t) if exact_surface => {
            let mid = std::array::from_fn(|a| domain[a].lo + 0.5 * (domain[a].hi - domain[a].lo));
            let bounds = domain.map(|r| interval::I::new(r.lo - h, r.hi + h));
            half_spaces(t, ctx, mid, bounds).map(|planes| clip_facets(pts, mid, &planes, 1e-9 * h))
        }
        _ => None,
    };
    let walls = if exact_surface { crate::surface::WallMasks::default() } else { crate::surface::WallMasks::new(s, &l.region, ctx, h) };
    let masks = walls.select(&l.region, &s.shape, ctx, samples, h);
    let (pts, mut inside) = match clipped.as_deref() {
        Some(facets) => (facets, facets.iter().map(|f| (1.0, f.at)).collect()),
        None if walls.empty => (&pts[..0], Vec::new()),
        None => (pts, l.region.surface_shares(ctx, pts, samples, h, &masks)),
    };
    let reach_box = |fc: &Facet| -> [interval::I; 3] {
        let pad = fc.step.max(1e-9 * h);
        std::array::from_fn(|a| {
            let xs = fc.corners.map(|p| p[a]);
            interval::I::new(xs.into_iter().fold(f64::INFINITY, f64::min) - pad, xs.into_iter().fold(f64::NEG_INFINITY, f64::max) + pad)
        })
    };
    let region_may_hold = |b: [interval::I; 3]| -> bool {
        match &l.region {
            RegionSel::Field(t) => eval_interval(t, ctx, b, None).lo <= 1e-9 * h,
            RegionSel::Face { shape, depth, .. } => {
                let r = if Arc::ptr_eq(shape, &s.shape) { eval_interval(&st.local.tape_over(&b), ctx, b, None) } else { eval_interval(shape, ctx, b, None) };
                r.lo <= *depth && r.hi >= -*depth
            }
        }
    };
    // A facet across a rim (samples' normals turned past RIM) is no surface plane: press its pieces projected onto
    // the surface (`rim_pieces`); its own share and normal put the pressure half across the rim and short.
    let (rims, strips) = if exact_surface {
        (vec![None; pts.len()], vec![Vec::new(); pts.len()])
    } else {
        let block = (2.0 * h).max(1e-9);
        let mut rim_order: Vec<([i64; 3], usize)> = (0..pts.len())
            .into_par_iter()
            .filter(|&i| inside[i].0 > 0.0 || region_may_hold(reach_box(&pts[i])))
            .map(|i| (pts[i].at.map(|v| (v / block).floor() as i64), i))
            .collect();
        rim_order.par_sort_unstable();
        let mut rim_chunks: Vec<&[([i64; 3], usize)]> = Vec::new();
        for g in rim_order.chunk_by(|a, b| a.0 == b.0) {
            for c in g.chunks(16) {
                rim_chunks.push(c);
            }
        }
        let rim_hits: Vec<(usize, Vec<(V3, f64)>)> = rim_chunks
            .par_iter()
            .flat_map_iter(|chunk| {
                let mut blo = [f64::INFINITY; 3];
                let mut bhi = [f64::NEG_INFINITY; 3];
                let mut batch_pts = Vec::with_capacity(chunk.len() * 4);
                for &(_, i) in *chunk {
                    let rb = reach_box(&pts[i]);
                    for a in 0..3 {
                        blo[a] = blo[a].min(rb[a].lo);
                        bhi[a] = bhi[a].max(rb[a].hi);
                    }
                    batch_pts.extend_from_slice(&samples[4 * i..4 * i + 4]);
                }
                let chunk_rb: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a], bhi[a]));
                let base = st.local.tape_over(&chunk_rb);
                let t = if base.len() > 32 {
                    let mut ch = vec![tape::BOTH; base.len()];
                    eval_interval(&base, ctx, chunk_rb, Some(&mut ch));
                    base.narrowed(&ch)
                } else {
                    base
                };
                let grads = crate::eval::eval_grads(&t, ctx, &batch_pts);
                let mut local_hits = Vec::new();
                for (k, &(_, i)) in chunk.iter().enumerate() {
                    let g = &grads[4 * k..4 * k + 4];
                    let n: [Option<V3>; 4] = std::array::from_fn(|j| v3::direction([g[j][1], g[j][2], g[j][3]]));
                    let turned = n.iter().flatten().any(|a| n.iter().flatten().any(|b| v3::dot(*a, *b) < RIM));
                    if turned {
                        local_hits.push((i, rim_pieces(&pts[i], &t, ctx, &l.region, h)));
                    }
                }
                local_hits
            })
            .collect();
        let mut rims: Vec<Option<Vec<(V3, f64)>>> = vec![None; pts.len()];
        for (i, pieces) in rim_hits {
            rims[i] = Some(pieces);
        }
        for (k, pieces) in rims.iter().enumerate() {
            if let Some(pieces) = pieces {
                let held: f64 = pieces.iter().map(|p| p.1).sum();
                inside[k] = if held > 0.0 { (held / pts[k].area, std::array::from_fn(|a| pieces.iter().map(|p| p.0[a] * p.1).sum::<f64>() / held)) } else { (0.0, pts[k].at) };
            }
        }
        let whole: Vec<bool> = inside.iter().zip(&rims).map(|(x, r)| x.0 >= 1.0 && r.is_none()).collect();
        let mut strips = face_strips(pts, &whole, &s.shape, Some(&st.local), ctx, Some(&l.region), h);
        let part: Vec<bool> = inside.iter().zip(&rims).map(|(x, r)| x.0 > 0.0 && x.0 < 1.0 && r.is_none()).collect();
        if matches!(l.region, RegionSel::Field(_)) && part.contains(&true) {
            for (k, more) in face_strips(pts, &part, &s.shape, Some(&st.local), ctx, None, h).into_iter().enumerate().filter(|(k, _)| part[*k]) {
                strips[k] = more;
            }
        }
        (rims, strips)
    };
    if inside.iter().all(|x| x.0 <= 0.0) {
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject(
                "load '",
                Subject::Load(li),
                "' (a pressure) touches none of the part's surface (its region and the shape's surface do not meet): give it a region \
                 that holds the faces it presses",
            ),
        ));
    }
    let pos: Vec<V3> = inside.iter().map(|x| x.1).collect();
    let pv = crate::eval::eval_points_par(pt, ctx, &pos);
    let mut total = [0.0; 3];
    let mut total_m = [0.0; 3];
    let finest = sys.cells.iter().map(|c| c.level).max().unwrap_or(0);
    let cells_at = |i: [i64; 3]| model.cells_at(&sys.cells, i);
    let land = Landing { cells: &sys.cells, at: &cells_at, grid, finest };
    let range = eval_interval(pt, ctx, domain, None);
    let mut worst = 0.0;
    // Area excess is only possible from sampling the mask where some loaded facet isn't proved inside the region.
    let exact_mask = match &l.region {
        RegionSel::Field(t) if exact_surface => Some(t),
        _ => None,
    };
    let mut sampled_mask = exact_mask.is_none();
    let holder = |p: V3| -> [Option<usize>; 3] {
        let mut by = [None; 3];
        for (fi, fx) in s.fixes.iter().enumerate().filter(|(_, fx)| holds_still(fx)) {
            if (0..ndof.min(3)).all(|d| by[d].is_some() || !fx.dofs[d]) {
                continue;
            }
            let RegionSel::Field(rt) = &fx.region else { continue };
            if eval::eval_point(rt, ctx, p) <= 0.0 {
                for d in 0..ndof.min(3) {
                    if by[d].is_none() && fx.dofs[d] {
                        by[d] = Some(fi);
                    }
                }
            }
        }
        by
    };
    struct ChunkOut {
        node_forces: Vec<(u32, [f64; 3], [f64; 3])>,
        cell_landed: Vec<(usize, f64)>,
        held_load: Vec<(usize, [f64; 3])>,
        held_moment: Vec<(usize, [f64; 3])>,
        total: [f64; 3],
        total_m: [f64; 3],
        meant: f64,
        lost: f64,
        sampled_mask: bool,
        worst: f64,
        unresolved: Option<(f64, usize, Incomplete)>,
        dropped_lip_load: Option<(usize, (usize, V3, f64))>,
        covered: Vec<(Facet, f64)>,
        footprint: Gather,
    }
    let tol = s.tol.min(1e-8);
    let block = (2.0 * h).max(1e-9);
    let mut active_facets: Vec<([i64; 3], usize)> = (0..pts.len()).filter(|&i| inside[i].0 > 0.0).map(|i| (pts[i].at.map(|v| (v / block).floor() as i64), i)).collect();
    active_facets.par_sort_unstable();
    let mut facet_chunks: Vec<&[([i64; 3], usize)]> = Vec::new();
    for g in active_facets.chunk_by(|a, b| a.0 == b.0) {
        for c in g.chunks(64) {
            facet_chunks.push(c);
        }
    }
    struct PrepFacet {
        i: usize,
        q: V3,
        facet_sampled_mask: bool,
        sampled: f64,
        error: f64,
        own: usize,
        pieces_some: bool,
        sample_start: usize,
        sample_len: usize,
    }
    let applied_idx = applied.len();
    let chunk_results: Vec<Result<ChunkOut, (usize, SolveError)>> = facet_chunks
        .par_iter()
        .map(|chunk| {
            crate::solve::halt().map_err(|e| (0, e))?;
            let chunk_shape = (!exact_surface).then(|| {
                let mut blo = [f64::INFINITY; 3];
                let mut bhi = [f64::NEG_INFINITY; 3];
                for &(_, i) in *chunk {
                    let rb = reach_box(&pts[i]);
                    for a in 0..3 {
                        blo[a] = blo[a].min(rb[a].lo);
                        bhi[a] = bhi[a].max(rb[a].hi);
                    }
                }
                let chunk_rb: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a], bhi[a]));
                let base = st.local.tape_over(&chunk_rb);
                if base.len() > 32 {
                    let mut ch = vec![tape::BOTH; base.len()];
                    eval_interval(&base, ctx, chunk_rb, Some(&mut ch));
                    base.narrowed(&ch)
                } else {
                    base
                }
            });
            let local_shape = chunk_shape.as_deref().unwrap_or(&s.shape);
            let est = chunk.len() * 6;
            let mut preps: Vec<PrepFacet> = Vec::with_capacity(chunk.len());
            let mut chunk_force_samples: Vec<(V3, f64, f64)> = Vec::with_capacity(est);
            let mut chunk_held_by: Vec<[Option<usize>; 3]> = Vec::with_capacity(est);
            let mut chunk_grad_pts: Vec<V3> = if exact_surface { Vec::new() } else { Vec::with_capacity(est) };
            let mut sample_facet: Vec<usize> = if exact_surface { Vec::new() } else { Vec::with_capacity(est) };
            let mut pv_tmp: Vec<f64> = Vec::new();
            for &(_, i) in *chunk {
                let fc = &pts[i];
                let (reg, q) = inside[i];
                let pr = &pv[i];
                let w = fc.area;
                let bounds = || {
                    std::array::from_fn(|a| {
                        let xs = fc.corners.map(|p| p[a]);
                        interval::I::new(xs.into_iter().fold(q[a], f64::min), xs.into_iter().fold(q[a], f64::max))
                    })
                };
                let facet_sampled_mask = exact_mask.is_some_and(|mask| eval_interval(mask, ctx, bounds(), None).hi > 0.0);
                let variation = if range.lo != range.hi {
                    let p = eval_interval(pt, ctx, bounds(), None);
                    (p.hi - pr).abs().max((p.lo - pr).abs()) * w * reg
                } else {
                    0.0
                };
                if *pr != 0.0 && st.cut_face(fc).is_some() {
                    return Err((
                        i,
                        SolveError::invalid_mirror_named(
                            s,
                            NamedMessage::with_subject(
                                "pressure '",
                                Subject::Load(li),
                                "' loads a symmetry cut that is internal to the reflected part. Select only the exposed faces or model the whole part",
                            ),
                        ),
                    ));
                }
                if *pr == 0.0 && variation > 0.0 && st.cut_face(fc).is_some() {
                    return Err((
                        i,
                        SolveError::named(
                            s,
                            NamedMessage::with_subject(
                                "cannot establish zero pressure '",
                                Subject::Load(li),
                                "' on an internal mirror face. Select only the exposed faces or refine (res r)",
                            ),
                        ),
                    ));
                }
                let carry = carrier(fc, local_shape, ctx, h);
                let carried = |x: V3| if exact_surface { x } else { carry(x) };
                let (pieces, edge): (Option<Vec<Facet>>, Vec<Strip>) = match masks.get(i).copied().unwrap_or(&l.region) {
                    _ if rims[i].is_some() => (None, Vec::new()),
                    _ if reg >= 1.0 => (Some(land.in_cells(fc, fc.normal)), strips[i].clone()),
                    RegionSel::Field(rt) => {
                        let on = |x: V3| eval::eval_point(rt, ctx, carried(x));
                        let (mut within, mut without) = (Vec::new(), Vec::new());
                        facet_cut_tape(fc, rt, ctx, &carried, CUT_DEPTH, &mut within, &mut without);
                        let cut: f64 = within.iter().map(|p| p.area).sum();
                        // A narrow strip can miss every coarse point. Keep its measured share.
                        if !within.is_empty() && (cut - w * reg).abs() <= SHARE_READ * w {
                            let (mut edge, mut off) = (Vec::new(), Vec::new());
                            strips[i].iter().for_each(|st| st.cut(&on, &mut edge, &mut off));
                            (Some(within.iter().flat_map(|p| land.in_cells(p, fc.normal)).collect()), edge)
                        } else {
                            (None, Vec::new())
                        }
                    }
                    RegionSel::Face { .. } => (None, Vec::new()),
                };
                let mut edge_by: Vec<(Strip, [Option<usize>; 3])> = edge.into_iter().map(|p| (p, [None; 3])).collect();
                let pieces: Option<Vec<(Facet, [Option<usize>; 3])>> = pieces.map(|pieces| {
                    let mut cur: Vec<(Facet, [Option<usize>; 3])> = pieces.into_iter().map(|p| (p, [None; 3])).collect();
                    for (fi, fx) in s.fixes.iter().enumerate().filter(|(_, fx)| holds_still(fx)) {
                        let RegionSel::Field(rt) = &fx.region else { continue };
                        let needs = |h: &[Option<usize>; 3]| (0..ndof.min(3)).any(|d| h[d].is_none() && fx.dofs[d]);
                        if !cur.iter().any(|(_, h)| needs(h)) && !edge_by.iter().any(|(_, h)| needs(h)) {
                            continue;
                        }
                        if eval_interval(rt, ctx, fc.reach(), None).lo > 0.0 {
                            continue;
                        }
                        let on = |x: V3| eval::eval_point(rt, ctx, carried(x));
                        let add = |h: [Option<usize>; 3]| std::array::from_fn(|d| h[d].or_else(|| (d < ndof && fx.dofs[d]).then_some(fi)));
                        cur = split_by_hold(cur, needs, |_, h| add(h), |piece, within, without| facet_cut_tape(piece, rt, ctx, &carried, CUT_DEPTH, within, without));
                        edge_by = split_by_hold(std::mem::take(&mut edge_by), needs, |_, h| add(h), |strip, within, without| strip.cut(&on, within, without));
                    }
                    cur
                });
                let area = w * reg;
                let sampled = pr.abs() * area;
                let mut error = variation;
                let sample_start = chunk_force_samples.len();
                if let Some(pieces) = &rims[i] {
                    let at: Vec<V3> = pieces.iter().map(|p| p.0).collect();
                    eval_points(pt, ctx, &at, &mut pv_tmp);
                    chunk_force_samples.extend(pieces.iter().zip(&pv_tmp).map(|(p, &v)| (p.0, v, p.1)));
                } else if let Some(pieces) = &pieces {
                    let from = |piece: &(Facet, [Option<usize>; 3]), samples: &mut Vec<(V3, f64, f64)>, held_by: &mut Vec<[Option<usize>; 3]>, varying: bool| -> bool {
                        let ok = if varying {
                            integrate_pressure(pt, ctx, &piece.0, tol * pr.abs(), error <= PRESSURE_COVERAGE_LIMIT * sampled, samples)
                        } else {
                            samples.extend(six_points(&piece.0).map(|(at, weight)| (at, *pr, weight)));
                            true
                        };
                        held_by.resize(samples.len(), piece.1);
                        ok
                    };
                    if error <= tol * sampled {
                        for piece in pieces {
                            from(piece, &mut chunk_force_samples, &mut chunk_held_by, false);
                        }
                    } else if pieces.iter().all(|piece| from(piece, &mut chunk_force_samples, &mut chunk_held_by, true)) {
                        error = tol * sampled;
                    } else {
                        chunk_force_samples.truncate(sample_start);
                        chunk_held_by.truncate(sample_start);
                        chunk_force_samples.push((q, *pr, area));
                    }
                } else {
                    chunk_force_samples.push((q, *pr, area));
                }
                let placed = chunk_held_by.len();
                chunk_held_by.extend(chunk_force_samples[placed..].iter().map(|x| holder(x.0)));
                let own = if rims[i].is_none() { chunk_force_samples.len() - sample_start } else { 0 };
                if !edge_by.is_empty() {
                    let at: Vec<V3> = edge_by.iter().map(|p| p.0.at()).collect();
                    eval_points(pt, ctx, &at, &mut pv_tmp);
                    chunk_force_samples.extend(edge_by.iter().zip(&at).zip(&pv_tmp).map(|((p, at), &v)| (*at, v, p.0.area())));
                    chunk_held_by.extend(edge_by.iter().map(|p| p.1));
                }
                let sample_len = chunk_force_samples.len() - sample_start;
                if !exact_surface {
                    for &(p, _, _) in &chunk_force_samples[sample_start..] {
                        chunk_grad_pts.push(p);
                        sample_facet.push(i);
                    }
                }
                preps.push(PrepFacet { i, q, facet_sampled_mask, sampled, error, own, pieces_some: pieces.is_some(), sample_start, sample_len });
            }
            // Press along the surface's normal on its own area, dA / (n_s . n_f); a facet chamfering a rim otherwise
            // loaded short and sideways (LE1 ~2%). Where the surface turns too far, the facet's normal is kept.
            let mut chunk_grads = if exact_surface || chunk_grad_pts.is_empty() { Vec::new() } else { crate::eval::eval_grads(local_shape, ctx, &chunk_grad_pts) };
            // Beside a sharp edge the field's normal is the other face's: re-read it a little out along the facet's.
            let turned_at = |g: &[f64; 4], fc_normal: V3| !v3::direction([g[1], g[2], g[3]]).is_some_and(|n| v3::dot(n, fc_normal) > ON_SURFACE);
            if !chunk_grads.is_empty() {
                for out_dist in [0.005, 0.02, 0.08] {
                    let mut again: Vec<usize> = Vec::new();
                    let mut shifted: Vec<V3> = Vec::new();
                    for (idx, g) in chunk_grads.iter().enumerate() {
                        let fc = &pts[sample_facet[idx]];
                        if turned_at(g, fc.normal) {
                            again.push(idx);
                            shifted.push(v3::add(chunk_grad_pts[idx], v3::scale(fc.normal, out_dist * fc.step)));
                        }
                    }
                    if again.is_empty() {
                        break;
                    }
                    let read = crate::eval::eval_grads(local_shape, ctx, &shifted);
                    for (&idx, g) in again.iter().zip(&read) {
                        if !turned_at(g, pts[sample_facet[idx]].normal) {
                            chunk_grads[idx] = *g;
                        }
                    }
                }
            }
            let mut node_forces: Vec<(u32, [f64; 3], [f64; 3])> = Vec::with_capacity(64);
            let mut cell_landed: Vec<(usize, f64)> = Vec::with_capacity(32);
            let mut held_load_local: Vec<(usize, [f64; 3])> = Vec::new();
            let mut held_moment_local: Vec<(usize, [f64; 3])> = Vec::new();
            let mut c_total = [0.0; 3];
            let mut c_total_m = [0.0; 3];
            let mut c_meant = 0.0;
            let mut c_lost = 0.0;
            let mut c_sampled_mask = false;
            let mut c_worst = 0.0f64;
            let mut c_unresolved: Option<(f64, usize, Incomplete)> = None;
            let mut c_lip: Option<(usize, (usize, V3, f64))> = None;
            let mut c_covered = Vec::with_capacity(preps.len());
            let mut c_footprint = Gather::new();
            let nd = ndof.min(3);
            for prep in preps {
                let fc = &pts[prep.i];
                let mut missed = 0.0;
                let mut on_cells = land.facet(fc, prep.q);
                c_sampled_mask |= prep.facet_sampled_mask;
                let fs_slice = &chunk_force_samples[prep.sample_start..prep.sample_start + prep.sample_len];
                let hb_slice = &chunk_held_by[prep.sample_start..prep.sample_start + prep.sample_len];
                let grads = if exact_surface { &[][..] } else { &chunk_grads[prep.sample_start..prep.sample_start + prep.sample_len] };
                let carry = carrier(fc, local_shape, ctx, h);
                let carried = |x: V3| if exact_surface { x } else { carry(x) };
                for (k, &(p, pressure, patch)) in fs_slice.iter().enumerate() {
                    let (nrm, patch) = match grads.get(k).and_then(|g| v3::direction([g[1], g[2], g[3]])) {
                        Some(n) if v3::dot(n, fc.normal) > ON_SURFACE => (n, patch / v3::dot(n, fc.normal)),
                        _ => (fc.normal, patch),
                    };
                    let force = pressure.abs() * patch;
                    c_meant += force;
                    if force == 0.0 {
                        on_cells.area += patch;
                        c_footprint.press(p, pressure, patch, force);
                        continue;
                    }
                    let still = hb_slice.get(k).copied().unwrap_or([None; 3]);
                    for d in 0..nd {
                        if let Some(fi) = still[d] {
                            let component = -pressure * nrm[d] * patch;
                            match held_load_local.iter_mut().find(|x| x.0 == fi) {
                                Some(e) => e.1[d] += component,
                                None => {
                                    let mut arr = [0.0; 3];
                                    arr[d] = component;
                                    held_load_local.push((fi, arr));
                                }
                            }
                            c_total[d] += component;
                            match held_moment_local.iter_mut().find(|x| x.0 == fi) {
                                Some(e) => add_axis_moment(ndof, &mut e.1, p, d, component),
                                None => {
                                    let mut arr = [0.0; 3];
                                    add_axis_moment(ndof, &mut arr, p, d, component);
                                    held_moment_local.push((fi, arr));
                                }
                            }
                            add_axis_moment(ndof, &mut c_total_m, p, d, component);
                        }
                    }
                    if (0..nd).all(|d| still[d].is_some()) {
                        on_cells.area += patch;
                        c_footprint.press(p, pressure, patch, force);
                        continue;
                    }
                    // At a corner the cells round, a point may land in none along the surface normal: `land` retries along the facet's.
                    let Some((cell_i, xi)) = on_cells.land(p, nrm, patch, k < prep.own) else {
                        missed += force;
                        continue;
                    };
                    c_footprint.press(p, pressure, patch, force);
                    match cell_landed.iter_mut().find(|x| x.0 == cell_i) {
                        Some(e) => e.1 += force,
                        None => cell_landed.push((cell_i, force)),
                    }
                    if s.modes == 0
                        && c_lip.as_ref().is_none_or(|(old_i, _)| prep.i < *old_i)
                        && let Some(g) = held_geometry[cell_i].as_deref()
                    {
                        let at = if k < prep.own && prep.pieces_some { carried(p) } else { p };
                        for d in (0..nd).filter(|&d| still[d].is_none() && nrm[d].abs() > 1e-6 && g.2[d] && g.1[d][0] == 0.0) {
                            if let Some(fi) = holds.held_free_at(st, classified_of[cell_i], d, at) {
                                c_lip = Some((prep.i, (fi, at, place(grid, &sys.cells[cell_i]).1)));
                                break;
                            }
                        }
                    }
                    let c = &sys.cells[cell_i];
                    let shape_vals: [f64; 8] = std::array::from_fn(|j| shape_n(j, xi));
                    let mut comps = [0.0; 3];
                    let mut free_d = [false; 3];
                    for d in 0..nd {
                        if still[d].is_none() {
                            comps[d] = -pressure * nrm[d] * patch;
                            free_d[d] = true;
                            c_total[d] += comps[d];
                        }
                    }
                    for j in 0..8 {
                        let node = c.nodes[j];
                        let pos = final_pos[node as usize];
                        let sj = shape_vals[j];
                        let entry = match node_forces.iter_mut().find(|x| x.0 == node) {
                            Some(e) => e,
                            None => {
                                node_forces.push((node, [0.0; 3], [0.0; 3]));
                                node_forces.last_mut().unwrap()
                            }
                        };
                        for d in 0..nd {
                            if free_d[d] {
                                let v = sj * comps[d];
                                entry.1[d] += v;
                                entry.2[d] = interval::add_dir(entry.2[d], v.abs(), true);
                                add_axis_moment(ndof, &mut c_total_m, pos, d, v);
                            }
                        }
                    }
                }
                c_lost += missed;
                if let Some(cov) = on_cells.covered() {
                    c_covered.push(cov);
                }
                let fraction = if prep.error + missed == 0.0 {
                    0.0
                } else if prep.sampled > 0.0 {
                    (prep.error + missed) / prep.sampled
                } else {
                    f64::INFINITY
                };
                c_worst = f64::max(c_worst, fraction);
                if (missed > 0.0 || prep.error > tol * prep.sampled)
                    && s.modes == 0
                    && c_unresolved.as_ref().is_none_or(|(old_f, old_i, _)| fraction > *old_f || (fraction == *old_f && prep.i < *old_i))
                {
                    c_unresolved = Some((fraction, prep.i, Incomplete::Pressure { applied: applied_idx, at: prep.q, lost: missed, variation: prep.error, meant: prep.sampled }));
                }
            }
            Ok(ChunkOut {
                node_forces,
                cell_landed,
                held_load: held_load_local,
                held_moment: held_moment_local,
                total: c_total,
                total_m: c_total_m,
                meant: c_meant,
                lost: c_lost,
                sampled_mask: c_sampled_mask,
                worst: c_worst,
                unresolved: c_unresolved,
                dropped_lip_load: c_lip,
                covered: c_covered,
                footprint: c_footprint,
            })
        })
        .collect();
    crate::solve::halt()?;
    let mut first_err: Option<(usize, SolveError)> = None;
    let mut chunks: Vec<ChunkOut> = Vec::with_capacity(chunk_results.len());
    for res in chunk_results {
        match res {
            Ok(chunk) => chunks.push(chunk),
            Err((i, err)) => {
                if first_err.as_ref().is_none_or(|(old_i, _)| i < *old_i) {
                    first_err = Some((i, err));
                }
            }
        }
    }
    if let Some((_, err)) = first_err {
        return Err(err);
    }
    let (mut meant, mut lost, mut covered) = (0.0, 0.0, Vec::with_capacity(active_facets.len()));
    let mut footprint = Gather::new();
    let mut best_unresolved: Option<(f64, usize, Incomplete)> = None;
    let mut best_lip: Option<(usize, (usize, V3, f64))> = None;
    let nd = ndof.min(3);
    for ch in chunks {
        sampled_mask |= ch.sampled_mask;
        meant += ch.meant;
        lost += ch.lost;
        worst = f64::max(worst, ch.worst);
        for d in 0..3 {
            total[d] += ch.total[d];
            total_m[d] += ch.total_m[d];
        }
        for (fi, hl) in ch.held_load {
            for d in 0..nd {
                held_load[fi][d] += hl[d];
            }
        }
        for (fi, hm) in ch.held_moment {
            for d in 0..3 {
                held_moment[fi][d] += hm[d];
            }
        }
        for (node, df, df_abs) in ch.node_forces {
            let base = node as usize * ndof;
            for d in 0..nd {
                f[base + d] += df[d];
                f_loads_abs[base + d] = interval::add_dir(f_loads_abs[base + d], df_abs[d], true);
            }
        }
        landed[li].extend(ch.cell_landed);
        covered.extend(ch.covered);
        footprint.merge(&ch.footprint);
        if let Some((frac, i, inc)) = ch.unresolved
            && best_unresolved.as_ref().is_none_or(|(old_f, old_i, _)| frac > *old_f || (frac == *old_f && i < *old_i))
        {
            best_unresolved = Some((frac, i, inc));
        }
        if let Some((i, lip)) = ch.dropped_lip_load
            && best_lip.as_ref().is_none_or(|(old_i, _)| i < *old_i)
        {
            best_lip = Some((i, lip));
        }
    }
    let unresolved = best_unresolved.map(|(frac, _, inc)| (frac, inc));
    let dropped_lip_load = best_lip.map(|(_, lip)| lip);
    pressure_error[applied.len()] = Some(worst);
    incomplete.extend(unresolved.map(|(_, why)| why));
    if let Some((fi, at, size)) = dropped_lip_load
        && !incomplete.iter().any(|e| matches!(e, Incomplete::Held(_)))
    {
        incomplete.push(Incomplete::Held(HeldIssue::AbsorbedActed {
            fix: fi,
            at: at.map(|v| (v * 1000.0).round() / 1000.0),
            by: Actor::Load { index: li, heat: false },
            refine: 0.5 * size,
        }));
    }
    if lost > 1e-3 * meant {
        pressure_lost.push((li, lost, meant));
    }
    let measure = surf.measure(st, &sys.cells, &l.name, "load", Subject::Load(li), &covered, &l.region);
    if !sampled_mask {
        measure.excess = 0.0;
    }
    measure.unused_pressure = s.modes > 0 || (range.lo == 0.0 && range.hi == 0.0);
    applied.push((l.name.clone(), total));
    applied_moments.push(total_m);
    footprints.push(footprint.footprint((s.lo, s.hi)));
    // Pressure carried directly by a clamp never reaches the nodal sums.
    Ok(meant > lost)
}
