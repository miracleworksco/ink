//! Holds on the part's surface: a film's convection and a face's or contact's hold, facets clipped to cells
//! and landed piece by piece.

use crate::element::shape_n;
use crate::eval::{eval_interval, eval_points};
use crate::numerics::max_nonfinite;
use crate::occupancy::{Classified, surface_normals};
use crate::report::{Coverage, Gather, NamedMessage, Subject, Warning};
use crate::solve::SolveError;
use crate::solve::study::Study;
use crate::surface::{CUT_DEPTH, Facet, carrier, facet_cut_tape, over_face, six_points, split_by_hold};
use crate::tape::Tape;
use crate::{Boundary, Fix, RegionSel, hold};
use ink_core::hash::FxMap;
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;

use super::{Clamp, Holds, Landing, Surfaces, clamp, contact_normal_at, contradiction, held_part, quadrature, region_pieces};

/// Convection, facets clipped to cells and integrated piece by piece: a whole facet at its
/// centre misweighted nodes across cell planes and dropped facets over absorbed slivers.
pub(super) fn film_fix(st: &Study, land: &Landing<Classified>, surf: &mut Surfaces, fi: usize, out: &mut Holds) -> Result<(), SolveError> {
    let Study { s, ctx, ndof, ne, h, .. } = *st;
    let fx = &s.fixes[fi];
    // `RegionSel::Face::on_surface` only inspects facet centroids and never reads `samples`:
    // skip projecting 4 samples per facet when the convection region is a named face.
    let (facets, samples) = if matches!(fx.region, RegionSel::Face { .. }) { (surf.conforming(st), &[][..]) } else { surf.conforming_sampled(st) };
    let masks = crate::surface::FaceMasks::new(&fx.region, &s.shape, ctx, samples, h);
    let w = fx.region.surface_shares(ctx, facets, samples, h, &masks);
    // Build this fix's surface footprint gather now so `fix_footprints` never repeats `on_surface`.
    let mut gather = Gather::new();
    let mut cooled = Vec::new();
    for (i, (fc, &(share, at))) in facets.iter().zip(&w).enumerate() {
        if share <= 0.0 {
            continue;
        }
        if share >= 1.0 {
            fc.corners.iter().for_each(|c| gather.reach(*c));
        } else {
            gather.reach(at);
        }
        gather.weigh(at, share * fc.area);
        gather.area += share * fc.area;
        cooled.push((fc, (share, at), masks.get(i).unwrap_or(&fx.region)));
    }
    if fi < out.surface_gathers.len() {
        out.surface_gathers[fi] = Some(gather);
    }
    // `film_points` is only ever retained for cells that also have a rigid field fix (`held.rs`);
    // skip collecting millions of points when no field fix exists in the study.
    let need_film_points =
        s.fixes.iter().any(|f| f.film.is_none() && !matches!(f.boundary, Boundary::Mirror { .. }) && !((f.normal && ndof == 3) || matches!(f.region, RegionSel::Face { .. })));
    // Process facets in parallel sub-chunks, accumulating each chunk's per-cell 8x8 symmetric mass
    // and load terms locally, then merge into the final cell map in deterministic chunk order.
    const BATCH: usize = 4096;
    const SUB_CHUNK: usize = 256;
    let mut sums: std::collections::BTreeMap<usize, ([f64; 64], Vec<f64>, Vec<f64>)> = std::collections::BTreeMap::new();
    let mut covered = Coverage::default();
    for batch in cooled.chunks(BATCH) {
        let sub_results: Vec<(FxMap<usize, ([f64; 64], [f64; 8], [f64; 8])>, Coverage, Vec<(usize, usize, V3)>)> = batch
            .par_chunks(SUB_CHUNK)
            .map(|sub| {
                let mut local: FxMap<usize, ([f64; 64], [f64; 8], [f64; 8])> = FxMap::default();
                let mut cov_local = Coverage::default();
                let mut fp_local = Vec::new();
                let mut pts_buf: Vec<V3> = Vec::with_capacity(64);
                for &(fc, (reg, q), mask) in sub {
                    let carried = crate::surface::film_carrier(fc, &s.shape, ctx, h);
                    let pieces = region_pieces(st, land, fc, reg, mask, &carried);
                    let quad = quadrature(pieces.as_ref(), fc, reg, q);
                    let face = fc.face();
                    pts_buf.clear();
                    pts_buf.extend(quad.iter().map(|x| x.0));
                    let vals = st.values_at(fx, &pts_buf);
                    // A hair is one point, where a cell may hold too little: it lands with the facet's middle.
                    let mut on = land.facet(fc, if pieces.is_some() { q } else { fc.at });
                    for (&(p, weight), v) in quad.iter().zip(vals) {
                        let Some((ci, xi)) = on.land(p, fc.normal, weight, true) else {
                            continue;
                        };
                        cov_local.add(&st.grid, p, face.as_ref().map_or(fc.normal, |f| f.look(p)), weight, over_face(face.as_ref(), &carried));
                        if need_film_points {
                            fp_local.push((fi, ci, p));
                        }
                        let (m, g, g_abs) = local.entry(ci).or_insert_with(|| ([0.0; 64], [0.0; 8], [0.0; 8]));
                        let n: [f64; 8] = std::array::from_fn(|k| shape_n(k, xi));
                        let v0 = v[0];
                        let w_abs = weight.abs();
                        let v_abs = v0.abs();
                        for i in 0..8 {
                            let wn = weight * n[i];
                            let term = wn * v0;
                            g[i] += term;
                            let term_abs = ink_core::interval::mul_dir(ink_core::interval::mul_dir(w_abs, n[i].abs(), true), v_abs, true);
                            let ta = max_nonfinite(term_abs, term.abs());
                            g_abs[i] = ink_core::interval::add_dir(g_abs[i], ta, true);
                            for j in i..8 {
                                m[i * 8 + j] += wn * n[j];
                            }
                        }
                    }
                }
                (local, cov_local, fp_local)
            })
            .collect();
        for (local, cov_local, fp_local) in sub_results {
            if need_film_points {
                out.film_points.extend(fp_local);
            }
            covered.merge(cov_local);
            for (ci, (lm, lg, lg_abs)) in local {
                let (m, g, g_abs) = sums.entry(ci).or_insert_with(|| ([0.0; 64], vec![0.0; ne], vec![0.0; ne]));
                for i in 0..8 {
                    g[i * ndof] += lg[i];
                    g_abs[i * ndof] = ink_core::interval::add_dir(g_abs[i * ndof], lg_abs[i], true);
                    for j in i..8 {
                        m[i * 8 + j] += lm[i * 8 + j];
                    }
                }
            }
        }
    }
    for (m, _, _) in sums.values_mut() {
        for i in 0..8 {
            for j in 0..i {
                m[i * 8 + j] = m[j * 8 + i];
            }
        }
    }
    surf.measure(st, land.cells, &fx.name, "convection", Subject::Fix(fi), &covered, &fx.region);
    if sums.is_empty() {
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject(
                "convection '",
                Subject::Fix(fi),
                "' touches none of the part's surface (its region and the shape's surface do not meet): give it a region that \
                 holds the faces it cools",
            ),
        ));
    }
    out.clamps.extend(
        sums.into_iter()
            .map(|(ci, (m, g, g_abs))| Clamp { vol: m.iter().sum(), ..clamp(ci, fi, hold::penalty_with_abs(ndof, &fx.dofs, &m, &g, Some(&g_abs), fx.film.unwrap_or(0.0))) }),
    );
    Ok(())
}

struct OnSurface<'a> {
    st: &'a Study<'a>,
    land: &'a Landing<'a, Classified>,
    fi: usize,
    fx: &'a Fix,
    facets: &'a [Facet],
    w: Vec<(f64, V3)>,
    active: Vec<usize>,
    others: Vec<(usize, &'a Fix, &'a Tape)>,
    face_normal: Option<V3>,
}

/// Traces by cell, facets covered with shares, and whether another fix already holds some.
type Traced = (Vec<(usize, hold::Trace)>, Vec<(Facet, f64)>, bool);

/// A named face, or a frictionless contact along the part's own normal (a bore's radial, so
/// a turn about its axis stays free; never the region's, so it holds however it is written).
pub(super) fn surface_fix(st: &Study, land: &Landing<Classified>, surf: &mut Surfaces, fi: usize, out: &mut Holds) -> Result<(), SolveError> {
    let Study { s, ctx, ndof, ne, h, ref distributing, .. } = *st;
    let fx = &s.fixes[fi];
    let normal = fx.normal && ndof == 3;
    let (facets, samples) = surf.sampled(st, false);
    let w = fx.region.on_surface(ctx, facets, samples, h);
    let others = s
        .fixes
        .iter()
        .enumerate()
        .filter(|(j, f)| *j != fi && f.film.is_none() && !f.normal && !distributing[*j] && !matches!(f.boundary, Boundary::Mirror { .. }))
        .filter_map(|(j, f)| match &f.region {
            RegionSel::Field(rt) => Some((j, f, &**rt)),
            RegionSel::Face { .. } => None,
        })
        .collect();
    let face_normal = match &fx.region {
        RegionSel::Face { normal: Some(n), .. } => v3::direction(*n),
        _ => None,
    };
    let active = (0..facets.len()).filter(|&k| w[k].0 > 0.0).collect();
    let fix = OnSurface { st, land, fi, fx, facets, w, active, others, face_normal };
    let (mut on, covered, subsumed) = if normal { fix.contact(&mut out.notes)? } else { fix.face()? };
    surf.measure(st, land.cells, &fx.name, "fix", Subject::Fix(fi), &Coverage::facets(&st.grid, &covered), &fx.region);
    if on.is_empty() && !subsumed {
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject(
                "fix '",
                Subject::Fix(fi),
                if normal {
                    "' holds along the surface's normal, and its region meets none of the part's surface: give it a region that takes in the faces it holds"
                } else {
                    "' touches no material (its region and the shape do not overlap)"
                },
            ),
        ));
    }
    on.sort_by_key(|a| a.0);
    out.held_parts.extend(on.chunk_by(|a, b| a.0 == b.0).map(|on| held_part(ne, on[0].0, fi, on.iter().map(|x| x.1).collect())));
    Ok(())
}

impl OnSurface<'_> {
    fn contact(&self, notes: &mut Vec<Warning>) -> Result<Traced, SolveError> {
        let OnSurface { st, land, fi, fx, facets, ref w, ref active, ref others, face_normal } = *self;
        let Study { s, ctx, h, .. } = *st;
        let own_field = match &fx.region {
            RegionSel::Field(rt) => Some(&**rt),
            RegionSel::Face { .. } => None,
        };
        // Holds u . n per quadrature point; where others hold some of n's axes, it holds u . m
        // (m: the rest of n) at what their values leave. Where they hold all of n, a differing
        // value contradicts, unless at a corner (on another region's face that this region
        // crosses) and the contact has a face of its own: then the piece is left to the other.
        struct PendingCorner {
            p: V3,
            weight: f64,
            all: bool,
            mine: f64,
            theirs: f64,
            differs: bool,
            holder: Option<usize>,
            face_of: Option<usize>,
            trace: Option<(usize, hold::Trace)>,
        }
        struct ContactFacet {
            fc: Facet,
            traces: Vec<(usize, hold::Trace)>,
            pending_corner: Vec<PendingCorner>,
            landed_area: f64,
            any_subsumed: bool,
            has_own_face: bool,
        }
        // A region with no gradient (a constant, a kink's crest) neither lies on a face nor crosses it.
        let leaning = |g: &[f64; 4], n: V3, on: bool| {
            let grad = [g[1], g[2], g[3]];
            let len = v3::norm(grad);
            len > 0.0 && (v3::dot(grad, n).abs() >= std::f64::consts::FRAC_1_SQRT_2 * len) == on
        };

        let normals_at = surface_normals(&s.shape, ctx, &active.iter().map(|&k| w[k].1).collect::<Vec<V3>>());
        let mut on: Vec<(usize, hold::Trace)> = Vec::new();
        let mut covered: Vec<(Facet, f64)> = Vec::new();
        let mut any_subsumed = false;
        let per_facet: Result<Vec<ContactFacet>, SolveError> = active
            .par_iter()
            .enumerate()
            .map(|(ai, &k)| {
                let fc = &facets[k];
                let (reg, q) = w[k];
                let n_q = normals_at[ai];
                let carried = carrier(fc, &s.shape, ctx, h);
                let reach = fc.reach();
                let relevant: Vec<(usize, &crate::Fix, &Tape, interval::I)> = others
                    .iter()
                    .filter_map(|&(j, f, rt)| {
                        let iv = eval_interval(rt, ctx, reach, None);
                        (iv.lo < 0.0).then_some((j, f, rt, iv))
                    })
                    .collect();
                // Cut at each nearby region's edge so a partly held piece keeps its free part.
                let pieces = region_pieces(st, land, fc, reg, &fx.region, &carried).map(|(mut ps, by)| {
                    for &(.., rt, iv) in &relevant {
                        if iv.hi < 0.0 {
                            continue;
                        }
                        ps = ps
                            .iter()
                            .flat_map(|piece| {
                                let (mut within, mut without) = (Vec::new(), Vec::new());
                                facet_cut_tape(piece, rt, ctx, &carried, CUT_DEPTH, &mut within, &mut without);
                                within.into_iter().chain(without)
                            })
                            .collect();
                    }
                    (ps, by)
                });
                let allow_centre = pieces.is_some();
                let quad = quadrature(pieces.as_ref(), fc, reg, q);
                let pts: Vec<V3> = quad.iter().map(|x| x.0).collect();
                let carried_pts: Vec<V3> = if allow_centre { pts.iter().map(|&p| carried(p)).collect() } else { pts.clone() };
                let normals_q = surface_normals(&s.shape, ctx, &pts);
                let n_pts: Vec<V3> = quad.iter().zip(normals_q).map(|(&(p, _), n_pt)| contact_normal_at(&s.shape, ctx, p, q, n_pt, n_q, fc, face_normal)).collect();
                let vals_q = st.values_at(fx, &pts);
                let mut taken_pt = vec![[false; 3]; pts.len()];
                let mut held_pt = vec![[0.0; 3]; pts.len()];
                let mut holder_pt: Vec<Option<usize>> = vec![None; pts.len()];
                let mut face_of_pt: Vec<Option<usize>> = vec![None; pts.len()];
                for &(j, f, rt, _) in &relevant {
                    let mut v_rt = Vec::new();
                    eval_points(rt, ctx, &carried_pts, &mut v_rt);
                    if !v_rt.iter().any(|&x| x < 0.0) {
                        continue;
                    }
                    let theirs = st.values_at(f, &pts);
                    let grads = own_field.map(|_| crate::eval::eval_grads(rt, ctx, &carried_pts));
                    for i in (0..v_rt.len()).filter(|&i| v_rt[i] < 0.0) {
                        for a in 0..3 {
                            if f.dofs[a] && !taken_pt[i][a] {
                                taken_pt[i][a] = true;
                                held_pt[i][a] = theirs[i][a];
                            }
                        }
                        let n = n_pts[i];
                        if (0..3).any(|a| f.dofs[a] && n[a].abs() > 1e-9) {
                            holder_pt[i].get_or_insert(j);
                            if face_of_pt[i].is_none()
                                && let Some(gs) = &grads
                            {
                                if leaning(&gs[i], n, true) {
                                    face_of_pt[i] = Some(j);
                                } else if let Some(gh) = v3::direction([gs[i][1], gs[i][2], gs[i][3]])
                                    && let Some(t) = v3::direction(v3::sub(v3::scale(gh, -1.0), v3::scale(n, -v3::dot(gh, n))))
                                {
                                    // Just inside a thin patch's cut edge, `rt`'s active branch can be
                                    // its side wall: step tangentially inward to read its face gradient.
                                    let step = fc.step.max(1e-6);
                                    let probes = [0.05 * step, 0.25 * step, step].map(|d| v3::add(carried_pts[i], v3::scale(t, d)));
                                    if crate::eval::eval_grads(rt, ctx, &probes).iter().any(|g| g[0] < 0.0 && leaning(g, n, true)) {
                                        face_of_pt[i] = Some(j);
                                    }
                                }
                            }
                        }
                    }
                }
                let own_grads = own_field.filter(|_| face_of_pt.iter().any(Option::is_some)).map(|rt| crate::eval::eval_grads(rt, ctx, &carried_pts));
                let mut traces = Vec::with_capacity(quad.len());
                let mut pending_corner = Vec::new();
                let mut landed = land.facet(fc, q);
                let mut facet_subsumed = false;
                let mut has_own_face = false;
                for (i, (&(p, weight), (&n, &v_pt))) in quad.iter().zip(n_pts.iter().zip(&vals_q)).enumerate() {
                    let t_pt = taken_pt[i];
                    let na: V3 = std::array::from_fn(|a| if t_pt[a] { n[a] } else { 0.0 });
                    if v3::dot(na, na) <= 1e-18 {
                        has_own_face = true;
                        let p_mat: [[f64; 3]; 3] = std::array::from_fn(|a| std::array::from_fn(|b| n[a] * n[b]));
                        let Some((ci, xi)) = landed.land(p, n, weight, allow_centre) else {
                            continue;
                        };
                        traces.push((ci, hold::Trace { hold: 0, xi, w: weight, wt: weight, n, v: v_pt, p: p_mat }));
                        continue;
                    }
                    let rest: V3 = std::array::from_fn(|a| if t_pt[a] { 0.0 } else { n[a] });
                    let left = v3::norm(rest);
                    let (mine, theirs) = (v3::dot(n, v_pt), v3::dot(na, held_pt[i]));
                    let wanted = mine - theirs;
                    let differs = fx.free.is_empty() && holder_pt[i].is_some_and(|j| s.fixes[j].free.is_empty()) && wanted.abs() > 1e-9 * mine.abs().max(theirs.abs()).max(1e-12);
                    let crosses_other = face_of_pt[i].is_some() && own_grads.as_ref().is_some_and(|g| leaning(&g[i], n, false));
                    let all = left * left <= 1e-18;
                    if all && !crosses_other {
                        if differs {
                            return Err(contradiction(s, fi, holder_pt[i], p, mine, theirs));
                        }
                        facet_subsumed = true;
                        landed.area += weight;
                        continue;
                    }
                    let trace = if all {
                        None
                    } else {
                        let m = rest.map(|c| c / left);
                        let along = wanted / left - v3::dot(m, v_pt);
                        let v = std::array::from_fn(|a| v_pt[a] + m[a] * along);
                        let p_mat = std::array::from_fn(|a| std::array::from_fn(|b| m[a] * m[b]));
                        landed.cell(p, n, allow_centre).map(|(ci, xi)| (ci, hold::Trace { hold: 0, xi, w: weight, wt: weight, n, v, p: p_mat }))
                    };
                    if crosses_other {
                        pending_corner.push(PendingCorner { p, weight, all, mine, theirs, differs, holder: holder_pt[i], face_of: face_of_pt[i], trace });
                    } else if let Some(t) = trace {
                        landed.area += weight;
                        traces.push(t);
                    }
                }
                Ok(ContactFacet { fc: *fc, traces, pending_corner, landed_area: landed.area, any_subsumed: facet_subsumed, has_own_face })
            })
            .collect();
        let results = per_facet?;
        let own_face = results.iter().any(|r| r.has_own_face);
        let mut corner_area = 0.0;
        let mut corner_fixes: Vec<usize> = Vec::new();
        for r in results {
            on.extend(r.traces);
            let mut landed_area = r.landed_area;
            any_subsumed |= r.any_subsumed;
            for pc in r.pending_corner {
                if own_face {
                    any_subsumed = true;
                    landed_area += pc.weight;
                    if pc.differs {
                        corner_area += pc.weight;
                        corner_fixes.extend(pc.face_of);
                    }
                } else if pc.all {
                    if pc.differs {
                        return Err(contradiction(s, fi, pc.holder, pc.p, pc.mine, pc.theirs));
                    }
                    any_subsumed = true;
                    landed_area += pc.weight;
                } else if let Some(t) = pc.trace {
                    landed_area += pc.weight;
                    on.push(t);
                }
            }
            if landed_area > 0.0 {
                covered.push((r.fc, landed_area / r.fc.area));
            }
        }
        if corner_area > 0.0 {
            corner_fixes.sort_unstable();
            corner_fixes.dedup();
            notes.push(Warning::ContactCorner { fix: fi, area: corner_area, owners: corner_fixes });
        }
        Ok((on, covered, any_subsumed))
    }

    /// A named face on the fix's axes, less pieces another field fix holds on shared axes.
    fn face(&self) -> Result<Traced, SolveError> {
        let OnSurface { st, land, fi, fx, facets, ref w, ref active, ref others, face_normal } = *self;
        let Study { s, ctx, ndof, h, .. } = *st;
        let proj: [[f64; 3]; 3] = std::array::from_fn(|a| std::array::from_fn(|b| if a == b && a < ndof && fx.dofs[a] { 1.0 } else { 0.0 }));
        let per_facet: Result<Vec<Traced>, SolveError> = active
            .par_iter()
            .map(|&k| {
                let fc = &facets[k];
                let (_, q) = w[k];
                let carried = carrier(fc, &s.shape, ctx, h);
                let reach = fc.reach();
                let mut cur: Vec<(Facet, [bool; 3])> = land.in_cells(fc, fc.normal).into_iter().map(|p| (p, [false; 3])).collect();
                let mut subsumed = false;
                for &(j, other, rt) in others {
                    let needs = |h: &[bool; 3]| (0..ndof).any(|a| fx.dofs[a] && other.dofs[a] && !h[a]);
                    if !cur.iter().any(|(_, h)| needs(h)) || eval_interval(rt, ctx, reach, None).lo >= 0.0 {
                        continue;
                    }
                    let mut clash = None;
                    let inside = |piece: &Facet, held: [bool; 3]| {
                        let within = piece.area > 1e-9 * fc.area && eval::eval_point(rt, ctx, carried(piece.at)) < 0.0;
                        if !within {
                            return held;
                        }
                        subsumed = true;
                        if clash.is_none() && fx.free.is_empty() && other.free.is_empty() {
                            let (mine, theirs) = (st.values_at(fx, &[piece.at])[0], st.values_at(other, &[piece.at])[0]);
                            clash = (0..ndof)
                                .filter(|&a| fx.dofs[a] && other.dofs[a] && !held[a])
                                .map(|a| (mine[a], theirs[a]))
                                .find(|(x, y)| (x - y).abs() > 1e-9 * x.abs().max(y.abs()).max(1e-12))
                                .map(|(x, y)| contradiction(s, fi, Some(j), piece.at, x, y));
                        }
                        std::array::from_fn(|a| held[a] || other.dofs[a])
                    };
                    cur = split_by_hold(cur, needs, inside, |piece, within, without| facet_cut_tape(piece, rt, ctx, &carried, CUT_DEPTH, within, without));
                    if let Some(e) = clash {
                        return Err(e);
                    }
                }
                let mut quad: Vec<(V3, f64, [[f64; 3]; 3])> = Vec::new();
                for (piece, held) in cur {
                    let mut p_mat = proj;
                    (0..3).filter(|&a| held[a]).for_each(|a| (0..3).for_each(|b| (p_mat[a][b], p_mat[b][a]) = (0.0, 0.0)));
                    if p_mat.iter().flatten().all(|v| *v == 0.0) {
                        continue;
                    }
                    quad.extend(six_points(&piece).map(|(pt, weight)| (pt, weight, p_mat)));
                }
                if quad.is_empty() {
                    return Ok((Vec::new(), Vec::new(), subsumed));
                }
                let pts: Vec<V3> = quad.iter().map(|x| x.0).collect();
                let normals_q = surface_normals(&s.shape, ctx, &pts);
                let vals_q = st.values_at(fx, &pts);
                let n_q = std::cell::OnceCell::new();
                let mut traces = Vec::with_capacity(quad.len());
                let mut landed = land.facet(fc, q);
                for (&(p, weight, p_mat), (n_pt, v_pt)) in quad.iter().zip(normals_q.into_iter().zip(vals_q)) {
                    let n_q = *n_q.get_or_init(|| surface_normals(&s.shape, ctx, &[q])[0]);
                    let n = contact_normal_at(&s.shape, ctx, p, q, n_pt, n_q, fc, face_normal);
                    let Some((ci, xi)) = landed.land(p, n, weight, true) else {
                        continue;
                    };
                    traces.push((ci, hold::Trace { hold: 0, xi, w: weight, wt: weight, n, v: v_pt, p: p_mat }));
                }
                Ok((traces, landed.covered().into_iter().collect(), subsumed))
            })
            .collect();
        let (mut on, mut covered, mut any_subsumed) = (Vec::new(), Vec::new(), false);
        for (traces, cov, sub) in per_facet? {
            on.extend(traces);
            covered.extend(cov);
            any_subsumed |= sub;
        }
        Ok((on, covered, any_subsumed))
    }
}
