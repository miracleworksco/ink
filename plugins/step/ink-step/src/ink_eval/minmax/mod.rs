//! `min` (union), shared field/region/clip dispatch, and `max` (intersection) re-exports.

mod max;

use super::*;

pub(crate) use self::max::eval_max;
pub(super) use self::max::eval_max_inner;

fn eval_num_extremum(args: &[Val], is_max: bool) -> Result<Val, EvalError> {
    let mut best = if is_max { f64::NEG_INFINITY } else { f64::INFINITY };
    let mut deg = false;
    for v in args {
        let (f, d) = as_num_deg(v)?;
        if if is_max { f > best } else { f < best } {
            best = f;
        }
        deg |= d;
    }
    Ok(Val::Num(best, deg))
}

fn plain_solid(body: Body, provenance: Vec<String>, threads: Vec<ThreadRecord>) -> SolidVal {
    SolidVal::single(body, provenance, threads)
}

/// Dropping a constraint preserves the region at this level, not its distances.
/// In particular max(g, -.1) and subtract(g, .1) clamp the inside distance a
/// fillet reads. Keep a slab as a clip and forget a profile's field witnesses.
pub(super) fn region_only(mut kept: Vec<Val>, op: &str, combine: fn(Vec<Val>) -> Result<Val, EvalError>) -> Result<Val, EvalError> {
    let v = if kept.len() == 1 { kept.remove(0) } else { combine(kept)? };
    Ok(match v {
        Val::Slab(s) => Val::Clip(vec![ClipItem::Slab(s)]),
        Val::Profile(mut p) => {
            p.exact = (false, false);
            p.radial = None;
            p.field = None;
            p.provenance.push(op.into());
            Val::Profile(p)
        }
        // A consumed leaf can return at another level. In particular,
        // min(empty, 10) must not turn into the scalar 10, or an outer
        // subtraction will do arithmetic instead of replaying the union.
        Val::Num(c, _) if c > level() => Val::Opaque(Refusal::new(op, OFFSET_GONE, "no material remains at this level", OFFSET_ROUTE)),
        v @ (Val::Linear(_) | Val::Convex(_) | Val::Field(_) | Val::DistCircle2D { .. }) => match Region::of(v) {
            Ok(r) => Val::Region(r),
            Err(v) => v,
        },
        v @ (Val::Opaque(_) | Val::Full) => v,
        v if !is_geometry(&v) => offset_refusal(op, "dropping a constraint preserves only the region at this level"),
        other => other,
    })
}

pub(super) fn eval_min(args: Vec<Val>) -> Result<Val, EvalError> {
    if args.is_empty() {
        return Err(EvalError::Runtime("min requires at least 1 argument".into()));
    }
    // A leaf an offset consumed is empty: the union does without it.
    if args.iter().any(is_gone) && !args.iter().all(is_gone) {
        let args = args.into_iter().filter(|a| !is_gone(a)).collect();
        return region_only(args, "min", eval_min);
    }
    if args.iter().all(|v| matches!(v, Val::Num(_, _))) {
        return eval_num_extremum(&args, false);
    }
    // Exact lattice absorption: `min(U, max(A, B)) ≡ U` whenever `A ⊆ U` (e.g. a pure color
    // lettering inlay intersected with `sleeve` and unioned back into a body covering `sleeve`).
    if args.iter().any(|a| matches!(a, Val::Opaque(r) if r.subset_of.is_some())) && args.iter().any(|a| matches!(a, Val::Solid(_))) {
        let mut covered: std::collections::HashSet<u64> = std::collections::HashSet::new();
        for a in &args {
            if let Val::Solid(s) = a {
                covered.extend(s.covers.iter().copied());
            }
        }
        let orig_len = args.len();
        let filtered: Vec<Val> = args.into_iter().filter(|a| !matches!(a, Val::Opaque(r) if r.subset_of.is_some_and(|id| covered.contains(&id)))).collect();
        if filtered.len() < orig_len {
            if filtered.len() == 1 {
                return Ok(filtered.into_iter().next().unwrap());
            }
            return eval_min(filtered);
        }
        // Nothing was absorbed: fall through to standard refusal propagation below.
        return Ok(Val::Opaque(
            filtered
                .into_iter()
                .find_map(|a| match a {
                    Val::Opaque(r) => Some(r),
                    _ => None,
                })
                .unwrap(),
        ));
    }
    for a in &args {
        if let Val::Opaque(r) = a {
            return Ok(Val::Opaque(r.clone()));
        }
    }
    // A constant above the level is empty (a part's `(sw-union (vec))`, `(if c shape 1000)`), so
    // it adds nothing to a union of shapes.
    if args.iter().any(is_geometry) && args.iter().any(|v| matches!(v, Val::Num(c, _) if *c > level())) {
        let args: Vec<Val> = args.into_iter().filter(|v| !matches!(v, Val::Num(c, _) if *c > level())).collect();
        return region_only(args, "min", eval_min);
    }
    // Preserve the cap until the radius is known: min(distance, c) - r
    // fills the whole plane when c < r, even if c was positive at level zero.
    if args.iter().all(|v| matches!(v, Val::DistPolyline2D { .. } | Val::Num(..))) {
        let mut paths = Vec::new();
        let mut cap = f64::INFINITY;
        for item in args {
            match item {
                Val::DistPolyline2D { paths: ps, cap: c } => {
                    paths.extend(ps);
                    cap = cap.min(c);
                }
                Val::Num(c, _) => cap = cap.min(c),
                _ => unreachable!(),
            }
        }
        return Ok(Val::DistPolyline2D { paths, cap });
    }
    // 2D Profile union
    if args.iter().all(|v| matches!(v, Val::Profile(_))) {
        let mut iter = args.into_iter();
        let Val::Profile(mut acc) = iter.next().unwrap() else { unreachable!() };
        for item in iter {
            let Val::Profile(mut b) = item else { unreachable!() };
            acc.resolve_blend()?;
            b.resolve_blend()?;
            let field = union_field(&acc, &b);
            // min of true distances is the distance outside the union (not inside it).
            acc.exact = (acc.exact.0 && b.exact.0, false);
            acc.radial = None;
            acc.grow_limit = 0.0;
            acc.regions = ops::bool_2d(&acc.regions, &b.regions, BooleanOp::Union).map_err(EvalError::Runtime)?;
            acc.field = field.map(|f| Rc::new((f, acc.regions.clone())));
            acc.provenance.extend(b.provenance);
            acc.threads.extend(b.threads);
            acc.thread_base = None;
        }
        return Ok(Val::Profile(acc));
    }
    // Same-axis PlacedProfile union (infinite prisms in parallel planes)
    if args.iter().all(|v| matches!(v, Val::PlacedProfile { .. })) {
        let mut iter = args.into_iter();
        let Val::PlacedProfile { mut profile, frame } = iter.next().unwrap() else { unreachable!() };
        let mut all_parallel = true;
        for item in iter {
            let Val::PlacedProfile { profile: b, frame: bf } = item else { unreachable!() };
            let field = (0..4).all(|i| (0..4).all(|j| (bf[i][j] - frame[i][j]).abs() <= 1e-12)).then(|| union_field(&profile, &b)).flatten();
            let Some(proj) = project_placed_profile_into(&b, &bf, &frame) else {
                all_parallel = false;
                break;
            };
            profile.exact = (profile.exact.0 && proj.exact.0, false);
            profile.radial = None;
            profile.grow_limit = 0.0;
            profile.regions = ops::bool_2d(&profile.regions, &proj.regions, BooleanOp::Union).map_err(EvalError::Runtime)?;
            profile.field = field.map(|f| Rc::new((f, profile.regions.clone())));
            profile.provenance.extend(proj.provenance);
            profile.threads.extend(proj.threads);
            profile.thread_base = None;
        }
        if all_parallel {
            return Ok(Val::PlacedProfile { profile, frame });
        }
        return Ok(Val::Opaque(Refusal::new(
            "min",
            "class-2-mixed-union",
            "Cannot union unbounded plane-warped 2D profiles along different extrusion axes before bounding them.",
            "Bound each warped profile with a slab before uniting with `min`.",
        )));
    }
    // 3D Solid union (also supports mixing 2D profiles extruded over [-2000, 2000] with 3D solids)
    if args.iter().all(|v| matches!(v, Val::Solid(_) | Val::Profile(_))) {
        let (solids, others): (Vec<Val>, Vec<Val>) = args.into_iter().partition(|v| matches!(v, Val::Solid(_)));
        let solids = merge_prisms(
            solids
                .into_iter()
                .filter_map(|v| match v {
                    Val::Solid(s) => Some(s),
                    _ => None,
                })
                .collect(),
        )?;
        if others.is_empty() && solids.len() == 1 {
            return Ok(Val::Solid(solids.into_iter().next().unwrap()));
        }
        let args: Vec<Val> = solids.into_iter().map(Val::Solid).chain(others).collect();
        let mut all_bodies = Vec::new();
        let mut prov = Vec::new();
        let mut threads = Vec::new();
        let mut covers = vec![next_solid_id()];
        for (src_idx, item) in args.into_iter().enumerate() {
            match item {
                Val::Solid(s) => {
                    covers.extend(s.covers.iter().copied());
                    let one = s.bodies.len() == 1;
                    for b in s.bodies {
                        all_bodies.push((take_body(b)?, if one { s.diff.clone() } else { None }, src_idx));
                    }
                    prov.extend(s.provenance);
                    threads.extend(s.threads);
                }
                Val::Profile(p) => {
                    let pb = extrude_profile(&p, 'z', -2000.0, 2000.0, None)?;
                    all_bodies.push((pb, None, src_idx));
                    prov.extend(p.provenance);
                    threads.extend(p.threads);
                }
                _ => unreachable!(),
            }
        }
        let bodies = if all_bodies.len() <= 1 { all_bodies.into_iter().map(|(b, _, _)| Rc::new(b)).collect() } else { union_connected_bodies(all_bodies)? };
        return Ok(Val::Solid(SolidVal { prism: None, disc_z: None, made: None, torus_z: None, diff: None, bodies, provenance: prov, threads, covers }));
    }
    if let Some(v) = field_or_region(&args, false)? {
        return Ok(v);
    }
    Ok(Val::Opaque(Refusal::new("min", "class-2-mixed-union", format!("Unsupported mixed-type union in `min` of {}", kinds(&args)), "Export mesh via `ink mesh`.")))
}

/// The field of the union of two profiles, `min` of theirs, where both are known (Ink's).
fn union_field(a: &Profile2D, b: &Profile2D) -> Option<Field> {
    let (fa, fb) = (Field::of_profile(a)?, Field::of_profile(b)?);
    (fa.atom_count() + fb.atom_count() <= crate::region::MAX_ATOMS).then(|| Field::Min(vec![fa, fb]))
}

/// What each value is, for a refusal's message.
pub(super) fn kinds(args: &[Val]) -> String {
    let kind = |v: &Val| match v {
        Val::Full => "full space",
        Val::Num(..) => "number",
        Val::Bool(_) => "bool",
        Val::Str(_) => "string",
        Val::Vec(_) => "vec",
        Val::Map(_) => "record",
        Val::Frame(_) => "frame",
        Val::Linear(_) => "linear field",
        Val::Convex(_) => "abs-linear field",
        Val::Clamped(_)
        | Val::SegOffset(_)
        | Val::DistCircle2D { .. }
        | Val::DistPolyline2D { .. }
        | Val::DistSeg2D { .. }
        | Val::DistRay2D { .. }
        | Val::DistDiscZ { .. }
        | Val::DistCapCylZ { .. } => "distance field",
        Val::Wire(_) => "wire distance",
        Val::Stepped(_) | Val::PeriodicAbs(_) => "cell-stepped field",
        Val::Slab(_) => "slab",
        Val::HalfSpace(_) => "half-space",
        Val::Clip(_) => "clip",
        Val::Neg(_) => "complement",
        Val::Profile(_) => "2D profile",
        Val::PlacedProfile { .. } => "placed 2D profile",
        Val::Solid(_) => "solid",
        Val::Field(_) => "cone field",
        Val::Region(_) => "unbounded region",
        Val::Closure(_) => "function",
        Val::BodyDef(_) | Val::AssemblyDef(_) | Val::Module(_) => "definition",
        Val::Opaque(_) => "refused value",
        Val::Lazy(_) => "definition not yet read",
        Val::Nil => "nil",
        Val::Free(_) | Val::FreeRing(_) | Val::FreePrism(..) | Val::Heights(_) | Val::Lifted(_) => "freeform field",
    };
    args.iter().map(kind).collect::<Vec<_>>().join(", ")
}

/// Partition `items` into AABB-overlapping connected components and unite only components with
/// 2+ overlapping solids; strictly disjoint solids stay separate in `SolidVal.bodies` without
/// paying O(N^2) boolean overhead (critical for dense grids like 1,241 mounting-tape stems).
fn union_connected_bodies(items: Vec<(Body, Option<Rc<(Body, Vec<Body>)>>, usize)>) -> Result<Vec<Rc<Body>>, EvalError> {
    let n = items.len();
    let bounds: Vec<Option<([f64; 3], [f64; 3])>> = if n >= 32 {
        let refs: Vec<&Body> = items.iter().map(|(b, _, _)| b).collect();
        par_bounds(&refs)
    } else {
        items.iter().map(|(b, _, _)| b.bounds().ok()).collect()
    };
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    const PAD: f64 = 1e-4;
    // Sweep-and-prune along X so disjoint grids (e.g. 1,241 mushrooms) run in O(N log N).
    let mut order: Vec<usize> = (0..n).collect();
    let mut unknown = Vec::new();
    order.retain(|&i| {
        if bounds[i].is_some() {
            true
        } else {
            unknown.push(i);
            false
        }
    });
    order.sort_by(|&a, &b| bounds[a].unwrap().0[0].total_cmp(&bounds[b].unwrap().0[0]));
    // Collect cross-source AABB-overlapping pairs (bodies from the same input SolidVal are
    // already disjoint/flush-trimmed with zero interior overlap).
    let mut cross_pairs: Vec<(usize, usize)> = Vec::new();
    let mut cross_deg = vec![0usize; n];
    for idx_i in 0..order.len() {
        let i = order[idx_i];
        let (ilo, ihi) = bounds[i].unwrap();
        for &j in &order[idx_i + 1..] {
            let (jlo, jhi) = bounds[j].unwrap();
            if jlo[0] > ihi[0] + PAD {
                break;
            }
            if items[i].2 == items[j].2 {
                continue;
            }
            if jlo[1] <= ihi[1] + PAD && ilo[1] <= jhi[1] + PAD && jlo[2] <= ihi[2] + PAD && ilo[2] <= jhi[2] + PAD {
                cross_pairs.push((i, j));
                cross_deg[i] += 1;
                cross_deg[j] += 1;
            }
        }
    }
    // For large dense assemblies (e.g. interlocking Dual Lock mushroom beds), two small stems
    // from opposite halves have low cross-degree (<= 16) and overlapping AABBs while being
    // 3D-disjoint. Hub plates (cross_deg >= 16) skip this filter and go straight to
    // `try_flush_stem_union`. Cache exact 3D intersection checks by `(sig_a, sig_b, delta)`.
    let use_disjoint_filter = n >= 32;
    let sigs: Vec<([u64; 3], usize)> = if use_disjoint_filter {
        items
            .iter()
            .zip(&bounds)
            .enumerate()
            .map(|(idx, ((b, _, _), bb))| {
                if cross_deg[idx] == 0 || cross_deg[idx] >= 16 {
                    return ([0; 3], usize::MAX);
                }
                let sz = bb.map_or([0.0; 3], |(lo, hi)| [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]]);
                let q = sz.map(|v| (v * 1e4).round() as i64 as u64);
                let nf = b.counts().map_or(usize::MAX, |c| c[0]);
                (q, nf)
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut pair_overlap_cache: HashMap<(([u64; 3], usize), ([u64; 3], usize), [i64; 3]), bool> = HashMap::new();
    for (i, j) in cross_pairs {
        if use_disjoint_filter && sigs[i].1 > 6 && sigs[i].1 <= 24 && sigs[j].1 > 6 && sigs[j].1 <= 24 {
            let (ilo, ihi) = bounds[i].unwrap();
            let (jlo, jhi) = bounds[j].unwrap();
            // Only test 3D disjointness when AABBs strictly overlap in interior volume on all
            // 3 axes (e.g. interlocking Dual Lock mushroom stems); bodies touching flush on a
            // coplanar face (e.g. Pi 5 SoC + heatspreader cap) MUST unite into one solid.
            let strict_3d_overlap = (0..3).all(|k| ihi[k].min(jhi[k]) - ilo[k].max(jlo[k]) > 1e-3);
            if strict_3d_overlap {
                let delta = [((jlo[0] - ilo[0]) * 1e4).round() as i64, ((jlo[1] - ilo[1]) * 1e4).round() as i64, ((jlo[2] - ilo[2]) * 1e4).round() as i64];
                let key = (sigs[i], sigs[j], delta);
                let overlaps = *pair_overlap_cache.entry(key).or_insert_with(|| {
                    let Ok(ca) = items[i].0.copy() else { return true };
                    let Ok(cb) = items[j].0.copy() else { return true };
                    !matches!(boolean::boolean(ca, cb, BooleanOp::Intersect), Ok(None))
                });
                if !overlaps {
                    continue;
                }
            }
        }
        let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
        if ri != rj {
            parent[rj] = ri;
        }
    }
    if let Some(&u0) = unknown.first() {
        for i in 0..n {
            let (ri, ru) = (find(&mut parent, i), find(&mut parent, u0));
            if ri != ru {
                parent[ri] = ru;
            }
        }
    }
    let mut groups: HashMap<usize, Vec<(Body, Option<Rc<(Body, Vec<Body>)>>, Option<([f64; 3], [f64; 3])>)>> = HashMap::new();
    let mut root_order = Vec::new();
    for (i, ((b, d, _), bb)) in items.into_iter().zip(bounds).enumerate() {
        let r = find(&mut parent, i);
        if !groups.contains_key(&r) {
            root_order.push(r);
        }
        groups.entry(r).or_default().push((b, d, bb));
    }
    let mut out = Vec::with_capacity(root_order.len());
    for r in root_order {
        let comp = groups.remove(&r).unwrap();
        if comp.len() == 1 {
            out.push(Rc::new(comp.into_iter().next().unwrap().0));
        } else if comp.len() >= 16 {
            let comp_bounds: Option<Vec<([f64; 3], [f64; 3])>> = comp.iter().map(|(_, _, bb)| *bb).collect();
            let comp_items: Vec<(Body, Option<Rc<(Body, Vec<Body>)>>)> = comp.into_iter().map(|(b, d, _)| (b, d)).collect();
            if let Some(bs) = comp_bounds
                && let Some(flush) = try_flush_stem_union(&comp_items, &bs)?
            {
                out.extend(flush.into_iter().map(Rc::new));
                continue;
            }
            out.push(Rc::new(union_bodies(comp_items)?));
        } else {
            let comp_items: Vec<(Body, Option<Rc<(Body, Vec<Body>)>>)> = comp.into_iter().map(|(b, d, _)| (b, d)).collect();
            out.push(Rc::new(union_bodies(comp_items)?));
        }
    }
    Ok(out)
}

/// Compute `Body::bounds()` across `&[&Body]` in parallel using scoped threads.
fn par_bounds(bodies: &[&Body]) -> Vec<Option<([f64; 3], [f64; 3])>> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let n = bodies.len();
    let workers = std::thread::available_parallelism().map_or(1, |w| w.get()).min(n).min(16);
    if workers <= 1 {
        return bodies.iter().map(|b| b.bounds().ok()).collect();
    }
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<([f64; 3], [f64; 3])>>> = (0..n).map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        let run = || loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                break;
            }
            if let Ok(bb) = bodies[i].bounds() {
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(bb);
            }
        };
        let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
        run();
        for h in handles {
            let _ = h.join();
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
}

/// Fast exact union when `>= 16` pairwise-disjoint identical stems sit on a single horizontal
/// exterior face `z = z_cut` of a backing plate, with every buried stub proven strictly inside
/// the backing plate via batched `classify_points`. Trims one prototype stem flush at `z_cut`,
/// places translated copies, and returns `[base, trimmed_stems...]` with zero overlap volume.
fn try_flush_stem_union(comp: &[(Body, Option<Rc<(Body, Vec<Body>)>>)], bounds: &[([f64; 3], [f64; 3])]) -> Result<Option<Vec<Body>>, EvalError> {
    use solidcore_ops::measure::PointClass;
    let n = comp.len();
    // Identify the largest cluster of bodies sharing identical face/edge/vertex counts,
    // AABB dimensions, and Z range (the repeated stems); everything else forms `base`.
    let mut clusters: HashMap<([usize; 3], [i64; 5]), Vec<usize>> = HashMap::new();
    for i in 0..n {
        let Ok(cnt) = comp[i].0.counts() else {
            return Ok(None);
        };
        let (lo, hi) = bounds[i];
        let q = |v: f64| (v * 1e4).round() as i64;
        let key = (cnt, [q(hi[0] - lo[0]), q(hi[1] - lo[1]), q(hi[2] - lo[2]), q(lo[2]), q(hi[2])]);
        clusters.entry(key).or_default().push(i);
    }
    let Some(stem_idxs) = clusters.into_values().max_by_key(Vec::len) else {
        return Ok(None);
    };
    if stem_idxs.len() < 16 || n - stem_idxs.len() == 0 || n - stem_idxs.len() > 8 {
        return Ok(None);
    }
    let mut is_stem = vec![false; n];
    for &si in &stem_idxs {
        is_stem[si] = true;
    }
    let base_idxs: Vec<usize> = (0..n).filter(|&i| !is_stem[i]).collect();

    // Verify all stems are pairwise AABB-disjoint via X sweep-and-prune.
    const PAD: f64 = 1e-4;
    let mut sorted_stems = stem_idxs.clone();
    sorted_stems.sort_by(|&a, &b| bounds[a].0[0].total_cmp(&bounds[b].0[0]));
    for a in 0..sorted_stems.len() {
        let (alo, ahi) = bounds[sorted_stems[a]];
        for &sb in &sorted_stems[a + 1..] {
            let (blo, bhi) = bounds[sb];
            if blo[0] > ahi[0] + PAD {
                break;
            }
            if alo[1] <= bhi[1] + PAD && blo[1] <= ahi[1] + PAD {
                return Ok(None);
            }
        }
    }
    // Pick the stem closest to the XY origin whose record extracts cleanly (avoiding NURBS
    // conic precision drift on tiny revolved stems translated far from the origin).
    let mut s0_candidates = stem_idxs.clone();
    s0_candidates.sort_by(|&a, &b| {
        let d2 = |idx: usize| {
            let (lo, hi) = bounds[idx];
            let cx = 0.5 * (lo[0] + hi[0]);
            let cy = 0.5 * (lo[1] + hi[1]);
            cx * cx + cy * cy
        };
        d2(a).total_cmp(&d2(b))
    });
    let Some(s0) = s0_candidates.into_iter().find(|&si| crate::step_io::safe_to_record(&comp[si].0).is_ok()) else {
        return Ok(None);
    };
    let (s0_lo, s0_hi) = bounds[s0];
    let Ok(cnt0) = comp[s0].0.counts() else { return Ok(None) };
    let s0_mid = [0.5 * (s0_lo[0] + s0_hi[0]), 0.5 * (s0_lo[1] + s0_hi[1]), 0.5 * (s0_lo[2] + s0_hi[2])];
    let s0_sz = [s0_hi[0] - s0_lo[0], s0_hi[1] - s0_lo[1], s0_hi[2] - s0_lo[2]];
    let shape_probes: Vec<[f64; 3]> = vec![
        s0_mid,
        [s0_mid[0] + 0.23 * s0_sz[0], s0_mid[1] + 0.11 * s0_sz[1], s0_mid[2] + 0.27 * s0_sz[2]],
        [s0_mid[0] - 0.19 * s0_sz[0], s0_mid[1] + 0.21 * s0_sz[1], s0_mid[2] - 0.29 * s0_sz[2]],
        [s0_mid[0] + 0.13 * s0_sz[0], s0_mid[1] - 0.25 * s0_sz[1], s0_mid[2] + 0.17 * s0_sz[2]],
        [s0_mid[0] - 0.27 * s0_sz[0], s0_mid[1] - 0.14 * s0_sz[1], s0_mid[2] + 0.31 * s0_sz[2]],
        [s0_mid[0] + 0.31 * s0_sz[0], s0_mid[1] + 0.29 * s0_sz[1], s0_mid[2] - 0.21 * s0_sz[2]],
    ];
    let Ok(s0_classes) = comp[s0].0.classify_points(&shape_probes) else { return Ok(None) };
    let s0_cls: Vec<Option<PointClass>> = s0_classes.into_iter().map(Result::ok).collect();
    // Verify every stem in parallel across threads using `&Body` (Send + Sync).
    let comp_bodies: Vec<&Body> = comp.iter().map(|(b, _)| b).collect();
    let verify_stem = |si: usize| -> bool {
        if si == s0 {
            return true;
        }
        let (lo, hi) = bounds[si];
        if (lo[2] - s0_lo[2]).abs() > 1e-6 || (hi[2] - s0_hi[2]).abs() > 1e-6 || ((hi[0] - lo[0]) - s0_sz[0]).abs() > 1e-6 || ((hi[1] - lo[1]) - s0_sz[1]).abs() > 1e-6 {
            return false;
        }
        let Ok(cnti) = comp_bodies[si].counts() else { return false };
        if cnti != cnt0 {
            return false;
        }
        let (dx, dy) = (lo[0] - s0_lo[0], lo[1] - s0_lo[1]);
        let shifted: Vec<[f64; 3]> = shape_probes.iter().map(|p| [p[0] + dx, p[1] + dy, p[2]]).collect();
        let Ok(cls_i) = comp_bodies[si].classify_points(&shifted) else { return false };
        !cls_i.into_iter().map(Result::ok).zip(&s0_cls).any(|(a, b)| a != *b)
    };
    let all_match = {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(stem_idxs.len()).min(16);
        let ok = AtomicBool::new(true);
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            let run = || loop {
                if !ok.load(Ordering::Relaxed) {
                    break;
                }
                let k = next.fetch_add(1, Ordering::Relaxed);
                if k >= stem_idxs.len() {
                    break;
                }
                if !verify_stem(stem_idxs[k]) {
                    ok.store(false, Ordering::Relaxed);
                    break;
                }
            };
            let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
            run();
            for h in handles {
                let _ = h.join();
            }
        });
        ok.load(Ordering::Relaxed)
    };
    if !all_match {
        return Ok(None);
    }
    // Build the united backing plate first (at most 8 bodies).
    let base_copies: Vec<(Body, Option<Rc<(Body, Vec<Body>)>>)> = base_idxs
        .iter()
        .map(|&i| {
            let b = comp[i].0.copy().map_err(|e| EvalError::Runtime(e.to_string()))?;
            Ok((b, comp[i].1.clone()))
        })
        .collect::<Result<_, EvalError>>()?;
    let base = if base_copies.len() == 1 { base_copies.into_iter().next().unwrap().0 } else { union_bodies(base_copies)? };
    let Ok((b_lo, b_hi)) = base.bounds() else { return Ok(None) };
    // Determine whether stems sit on top (+z, z_cut = b_hi[2]) or bottom (-z, z_cut = b_lo[2]).
    let (z_cut, top_side) = if s0_lo[2] < b_hi[2] - 1e-6 && s0_lo[2] > b_lo[2] + 1e-3 && s0_hi[2] > b_hi[2] + 1e-3 {
        (b_hi[2], true)
    } else if s0_hi[2] > b_lo[2] + 1e-6 && s0_hi[2] < b_hi[2] - 1e-3 && s0_lo[2] < b_lo[2] - 1e-3 {
        (b_lo[2], false)
    } else {
        return Ok(None);
    };
    // Verify the prototype stem's buried stub lies strictly inside `base` for every stem position.
    let (buried_nrm, buried_off, keep_nrm, keep_off) =
        if top_side { ([0.0, 0.0, 1.0], z_cut, [0.0, 0.0, -1.0], -z_cut) } else { ([0.0, 0.0, -1.0], -z_cut, [0.0, 0.0, 1.0], z_cut) };
    let reach = (b_hi[0].abs().max(b_lo[0].abs()) + b_hi[1].abs().max(b_lo[1].abs()) + b_hi[2].abs().max(b_lo[2].abs())) + 10.0;
    let Ok(buried_box) = ops::make_halfspace_box_with_reach(buried_nrm, buried_off, reach) else {
        return Ok(None);
    };
    let Ok(s0_cp) = comp[s0].0.copy() else { return Ok(None) };
    let Ok(Some(stub)) = boolean::boolean(s0_cp, buried_box, BooleanOp::Intersect) else {
        return Ok(None);
    };
    let Ok((stub_rec, _)) = stub.to_record() else { return Ok(None) };
    let z_inset = if top_side { -1e-3 } else { 1e-3 };
    let mut proto_probes: Vec<[f64; 3]> = Vec::new();
    for v in &stub_rec.vertices {
        let mut p = v.point;
        if (p[2] - z_cut).abs() < 1e-4 {
            p[2] = z_cut + z_inset;
        }
        proto_probes.push(p);
    }
    if let Ok((st_lo, st_hi)) = stub.bounds() {
        proto_probes.push([0.5 * (st_lo[0] + st_hi[0]), 0.5 * (st_lo[1] + st_hi[1]), 0.5 * (st_lo[2] + st_hi[2])]);
    }
    if proto_probes.is_empty() {
        return Ok(None);
    }
    // Check that every stem's buried stub points classify strictly Inside `base`.
    let mut all_probes = Vec::with_capacity(stem_idxs.len() * proto_probes.len());
    let mut offsets = Vec::with_capacity(stem_idxs.len());
    for &si in &stem_idxs {
        let (lo, _) = bounds[si];
        let dx = lo[0] - s0_lo[0];
        let dy = lo[1] - s0_lo[1];
        offsets.push((dx, dy));
        for &p in &proto_probes {
            all_probes.push([p[0] + dx, p[1] + dy, p[2]]);
        }
    }
    let Ok(classes) = base.classify_points(&all_probes) else {
        return Ok(None);
    };
    if !classes.iter().all(|c| matches!(c, Ok(PointClass::Inside))) {
        return Ok(None);
    }
    let Ok(keep_box) = ops::make_halfspace_box_with_reach(keep_nrm, keep_off, reach) else {
        return Ok(None);
    };
    let Ok(s0_cp2) = comp[s0].0.copy() else { return Ok(None) };
    let Ok(Some(trimmed0)) = boolean::boolean(s0_cp2, keep_box, BooleanOp::Intersect) else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(1 + offsets.len());
    out.push(base);
    for (dx, dy) in offsets {
        let cp = trimmed0.copy().map_err(|e| EvalError::Runtime(e.to_string()))?;
        if dx != 0.0 || dy != 0.0 {
            cp.transform(&ops::mat_translate(dx, dy, 0.0)).map_err(|e| EvalError::Runtime(e.to_string()))?;
        }
        out.push(cp);
    }
    Ok(Some(out))
}

/// The union of `bodies`, each with the subtraction it is (see `SolidVal::diff`). SolidCore
/// cannot unite some solids that share coplanar faces over an area (a nut's nylon insert in
/// its counterbore): there `(A − H) ∪ N` is built as `(A ∪ N) − ∪(Hi − N)`, the same set, and
/// where that is not to be had the two are united with their faces' parameter boxes given
/// rounding slack (`ops::boolean_slack`).
fn union_bodies(items: Vec<(Body, Option<Rc<(Body, Vec<Body>)>>)>) -> Result<Body, EvalError> {
    let cp = |x: &Body| x.copy().map_err(|e| EvalError::Runtime(e.to_string()));
    let copies = items.iter().map(|(b, _)| cp(b)).collect::<Result<Vec<_>, _>>()?;
    let first = match boolean::union_all(copies) {
        Ok(u) => return Ok(u),
        Err(e) => e.to_string(),
    };
    let fail = |why: String| EvalError::Runtime(format!("3d union failed: {first}; {why}"));
    let union2 = |a: Body, b: Body| -> Result<Body, String> {
        match boolean::boolean(a, b, BooleanOp::Union) {
            Ok(Some(u)) => Ok(u),
            Ok(None) => Err("empty union".into()),
            Err(e) => Err(e.to_string()),
        }
    };
    // (A − ∪Hi) ∪ N as (A ∪ N) − ∪(Hi − N).
    let via_diff = |d: &(Body, Vec<Body>), n: &Body| -> Result<Body, String> {
        let c = |x: &Body| x.copy().map_err(|e| e.to_string());
        let mut acc = union2(c(&d.0)?, c(n)?)?;
        for h in &d.1 {
            let Some(cut) = boolean::boolean(c(h)?, c(n)?, BooleanOp::Subtract).map_err(|e| e.to_string())? else {
                continue;
            };
            acc = boolean::boolean(acc, cut, BooleanOp::Subtract).map_err(|e| e.to_string())?.ok_or("empty")?;
        }
        Ok(acc)
    };
    let mut it = items.into_iter();
    let Some((mut acc, mut acc_diff)) = it.next() else {
        return Err(fail("nothing to unite".into()));
    };
    for (b, b_diff) in it {
        let direct = union2(cp(&acc)?, cp(&b)?);
        acc = match direct {
            Ok(u) => u,
            Err(e) => {
                let rewritten = match (&acc_diff, &b_diff) {
                    (Some(d), _) => via_diff(d, &b).or_else(|e2| match &b_diff {
                        Some(d2) => via_diff(d2, &acc).map_err(|e3| format!("{e}; via difference: {e2}; {e3}")),
                        None => Err(format!("{e}; via difference: {e2}")),
                    }),
                    (None, Some(d)) => via_diff(d, &acc).map_err(|e2| format!("{e}; via difference: {e2}")),
                    (None, None) => Err(e),
                };
                // Parts that touch on a rim (a board against the ceiling its screw holes open
                // in), with no difference to rewrite or one that fails too: the same union,
                // their faces given slack.
                match rewritten {
                    Ok(u) => u,
                    Err(why) => match ops::boolean_slack(cp(&acc)?, cp(&b)?, BooleanOp::Union) {
                        Ok(Some(u)) => u,
                        _ => match try_split_plane_union(&acc, &b) {
                            Some(u) => u,
                            None => return Err(fail(why)),
                        },
                    },
                }
            }
        };
        acc_diff = None;
    }
    let _ = acc_diff;
    Ok(acc)
}

/// Fallback when two Z-stacked solids overlap only across a thin G1-tangent band `[z_lo, z_hi]`
/// (`<= 0.05 mm`, e.g. a sphere meeting a tangent rounded cap in `LIVOX-MID-360` `mid-360-window`):
/// split both cleanly at `z_mid = 0.5 * (z_lo + z_hi)` so the tangent curved overlap disappears,
/// then unite or sew their exterior faces across the exact matching cross-section at `z_mid`.
fn try_split_plane_union(a: &Body, b: &Body) -> Option<Body> {
    let (alo, ahi) = a.bounds().ok()?;
    let (blo, bhi) = b.bounds().ok()?;
    let (lower, upper, z_lo, z_hi) = if alo[2] < blo[2] - 1e-3 && ahi[2] > blo[2] && ahi[2] < bhi[2] - 1e-3 && ahi[2] - blo[2] <= 0.05 {
        (a, b, blo[2], ahi[2])
    } else if blo[2] < alo[2] - 1e-3 && bhi[2] > alo[2] && bhi[2] < ahi[2] - 1e-3 && bhi[2] - alo[2] <= 0.05 {
        (b, a, alo[2], bhi[2])
    } else {
        return None;
    };
    let z_mid = 0.5 * (z_lo + z_hi);
    let reach = alo.iter().chain(&ahi).chain(&blo).chain(&bhi).fold(0.0_f64, |m, v| m.max(v.abs())) + 10.0;
    let lo_box = ops::make_halfspace_box_with_reach([0.0, 0.0, 1.0], z_mid, reach).ok()?;
    let hi_box = ops::make_halfspace_box_with_reach([0.0, 0.0, -1.0], -z_mid, reach).ok()?;
    let lo_cut = boolean::boolean(lower.copy().ok()?, lo_box, BooleanOp::Intersect).ok()??;
    let hi_cut = boolean::boolean(upper.copy().ok()?, hi_box, BooleanOp::Intersect).ok()??;
    // Drop the two matching planar cap faces on `z = z_mid` and sew into one closed manifold solid.
    // `stitch::sew` only closes if the boundary curves of `lo_cut` and `hi_cut` at `z_mid` coincide
    // within geometric tolerance, proving the tangent cross-section matches.
    let open_at_z = |body: &Body| -> Option<Body> {
        let (rec, order) = body.to_record().ok()?;
        let mut cap_faces = Vec::new();
        for (fi, f) in rec.faces.iter().enumerate() {
            if !matches!(f.surface, solidcore_record::brep::Surface::Plane { .. } | solidcore_record::brep::Surface::PlaneThrough { .. }) {
                continue;
            }
            let on_mid = !f.loops.is_empty()
                && f.loops.iter().all(|lp| match lp {
                    solidcore_record::brep::Loop::Edges { edges } => edges.iter().all(|eu| {
                        let e = &rec.edges[eu.edge as usize];
                        e.vertices.iter().all(|&vi| (rec.vertices[vi as usize].point[2] - z_mid).abs() < 1e-4)
                    }),
                    _ => false,
                });
            if on_mid {
                cap_faces.push(fi);
            }
        }
        if cap_faces.is_empty() {
            return None;
        }
        solidcore_ops::trim::remove_faces(body, &order, &cap_faces).ok()
    };
    if let (Some(open_lo), Some(open_hi)) = (open_at_z(&lo_cut), open_at_z(&hi_cut)) {
        if let Ok(sewn) = solidcore_ops::stitch::sew(&[&open_lo, &open_hi], 1e-4)
            && sewn.closed
            && sewn.open_edges.is_empty()
        {
            return Some(sewn.body);
        }
    }
    if let Ok(Some(u)) = boolean::boolean(lo_cut.copy().ok()?, hi_cut.copy().ok()?, BooleanOp::Union) {
        return Some(u);
    }
    ops::boolean_slack(lo_cut, hi_cut, BooleanOp::Union).ok().flatten()
}

/// Solids with prisms of one profile whose z ranges overlap or touch, each united as one prism.
pub(crate) fn merge_prisms(solids: Vec<SolidVal>) -> Result<Vec<SolidVal>, EvalError> {
    let (mut prisms, mut out): (Vec<SolidVal>, Vec<SolidVal>) = solids.into_iter().partition(|s| s.prism.is_some());
    if prisms.len() < 2 {
        out.extend(prisms);
        return Ok(out);
    }
    prisms.sort_by(|a, b| {
        let (pa, pb) = (a.prism.as_ref().map_or(0.0, |p| p.1), b.prism.as_ref().map_or(0.0, |p| p.1));
        pa.total_cmp(&pb)
    });
    let mut merged: Vec<SolidVal> = Vec::new();
    for s in prisms {
        let p = s.prism.clone().unwrap_or_else(|| Rc::new((vec![], 0.0, 0.0)));
        let joined = merged.iter_mut().find(|m| m.prism.as_ref().is_some_and(|q| q.0 == p.0 && p.1 <= q.2 + 1e-9 && q.1 <= p.2 + 1e-9));
        match joined {
            Some(m) => {
                let q = m.prism.clone().unwrap_or_else(|| Rc::new((vec![], 0.0, 0.0)));
                let (z0, z1) = (q.1.min(p.1), q.2.max(p.2));
                let body = ops::extrude_regions(&p.0, 'z', z0, z1).map_err(EvalError::Runtime)?;
                m.bodies = vec![Rc::new(body)];
                m.prism = Some(Rc::new((p.0.clone(), z0, z1)));
                m.made = Some(Rc::new((shared_walls::Made::Prism(p.0.clone(), z0, z1), IDENTITY)));
                m.provenance.extend(s.provenance);
                m.threads.extend(s.threads);
                m.covers.extend(s.covers);
            }
            None => merged.push(s),
        }
    }
    out.extend(merged);
    Ok(out)
}

/// `a + s·b` as a cone / plane field, where both are fields and their sum is one.
pub(super) fn field_sum(a: &Val, b: &Val, s: f64) -> Option<Val> {
    if level() != 0.0 {
        return None;
    }
    Some(Field::add(Field::of(a)?, Field::of(b)?.scale(s))?.into_val())
}

/// `min` (or `max`) of values that are fields, or regions: as a field where all are fields and
/// one is not a plain profile, else as a region (built once bounded). `None` where neither.
fn field_or_region(args: &[Val], is_max: bool) -> Result<Option<Val>, EvalError> {
    if level() != 0.0 && !args.iter().all(|v| is_geometry(v) || (is_max && matches!(v, Val::Linear(_)))) {
        return Ok(None);
    }
    if level() != 0.0 {
        let rs = args.iter().map(|a| Region::of(a.clone())).collect::<Result<Vec<_>, _>>();
        return Ok(match rs {
            Ok(rs) => Some(if is_max { Region::Max(rs) } else { Region::Min(rs) }.into_val()?),
            Err(_) => None,
        });
    }
    // A bounded outline is built whole, in 2D, not from its field's walls and corners.
    let outlined = args.iter().any(|a| matches!(a, Val::Profile(p) if Field::of_profile(p).is_some_and(|f| f.has_outline())));
    let fields: Option<Vec<Field>> = if outlined { None } else { args.iter().map(Field::of).collect() };
    let fields = fields.filter(|fs| fs.iter().map(Field::atom_count).sum::<usize>() <= crate::region::MAX_ATOMS);
    if let Some(fs) = fields
        && args.iter().any(|a| matches!(a, Val::Field(_) | Val::Linear(_) | Val::Convex(_) | Val::DistCircle2D { .. }))
        && args.iter().any(|a| matches!(a, Val::Field(_) | Val::DistCircle2D { .. }) || !is_max)
    {
        return Ok(Some(if is_max { Field::Max(fs) } else { Field::Min(fs) }.into_val()));
    }
    let mut rs = Vec::with_capacity(args.len());
    for a in args {
        match Region::of(a.clone()) {
            Ok(r) => rs.push(r),
            Err(_) => return Ok(None),
        }
    }
    // Keep "outside the span or inside the profile" as the complement of
    // a single tool. A later intersection can then cut it directly.
    if !is_max && let [a, b] = rs.as_slice() {
        let pair = match (a, b) {
            (Region::Neg(span), profile) | (profile, Region::Neg(span)) => Some((span, profile)),
            _ => None,
        };
        if let Some((span, profile)) = pair {
            let cut = Region::Max(vec![*span.clone(), Region::Neg(Box::new(profile.clone()))]);
            return Ok(Some(Val::Region(Region::Neg(Box::new(cut)))));
        }
    }
    Ok(Some(if is_max { Region::Max(rs) } else { Region::Min(rs) }.into_val()?))
}

pub(super) fn to_clip_item(v: &Val) -> Option<Vec<ClipItem>> {
    match v {
        Val::Slab(s) => Some(vec![ClipItem::Slab(s.clone())]),
        Val::HalfSpace(h) => Some(vec![ClipItem::HalfSpace(h.clone())]),
        Val::Linear(l) => {
            let n = norm3(l.a);
            if n > 1e-12 { Some(vec![ClipItem::HalfSpace(HalfSpaceVal { normal: [l.a[0] / n, l.a[1] / n, l.a[2] / n], offset: (level() - l.c) / n })]) } else { None }
        }
        Val::Convex(c) => {
            let mut c = c.clone();
            c.linear.c -= level();
            Some(vec![ClipItem::Convex(c)])
        }
        Val::Clip(cs) => Some(cs.clone()),
        _ => None,
    }
}
