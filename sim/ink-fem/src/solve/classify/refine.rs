//! Splitting the classified cells where a feature is thin, to MAX_DEPTH or the memory budget.

use super::*;

/// The cells split into an octree where thin; whether the budget stopped splitting short;
/// where a parent sample saw material its children miss, any unrepresented branch, and points of
/// material no reading of their samples' follows.
pub(in crate::solve) fn refine(
    st: &Study,
    classified: Vec<Classified>,
    refinements: &[Refinement],
    mut absent: BranchMisses,
) -> Result<(Vec<Classified>, bool, Vec<V3>, Option<(V3, String)>, Vec<V3>), SolveError> {
    let Study { s, ctx, h, judge, ref grid, ref xis, .. } = *st;
    // Depth from the claim's own grid (`judge`), so comparison grids split alike.
    let mut local = Vec::new();
    for Refinement { region, res } in refinements {
        if !res.is_finite() || *res <= 0.0 {
            return Err("local refinement needs a finite positive cell size".into());
        }
        let depth = (0..MAX_DEPTH).take_while(|&level| judge / f64::from(1u32 << level) > *res).count() as u8;
        if depth > 0 {
            local.push((region, depth));
        }
    }
    let refine_here = |c: &Classified| {
        local.iter().any(|&(region, depth)| {
            if c.level >= depth {
                return false;
            }
            let (center, size) = place(grid, c);
            // A region can cross a cell even when no sample lies in it.
            !(eval_interval(region, ctx, cell_box(center, size), None).lo >= 0.0)
        })
    };
    let children = |pieces: &[Classified]| {
        let b = &pieces[0];
        let level = b.level + 1;
        let size = h / f64::from(1u32 << level);
        let lo = grid.pos(b.idx);
        let (mut out, mut whole, mut lost) = (Vec::new(), Vec::new(), Vec::new());
        let (mut absent, mut apart) = (Vec::new(), Vec::new());
        let saw = pieces.iter().fold(0u64, |m, p| m | p.mask);
        for i in 0..8usize {
            let sub: [u16; 3] = std::array::from_fn(|a| 2 * b.sub[a] + ((i >> a) & 1) as u16);
            let ctr: V3 = std::array::from_fn(|a| lo[a] + size * (sub[a] as f64 + 0.5));
            let Some(parent_t) = &b.tape else {
                whole.push((b.idx, sub, ctr));
                continue;
            };
            let t = &child_tape(parent_t, ctx, ctr, size);
            let (pts, occ, material, raw_grads, _) = st.sampled_with_grads(t, ctr, size);
            let told = st.uncounted(t, size, &pts, &occ);
            absent.extend(unread(&told).map(|p| ((b.idx, level, sub), p)));
            apart.extend(told.apart);
            let corner: V3 = std::array::from_fn(|a| lo[a] + size * sub[a] as f64);
            lost.extend(lost_in(t, ctx, saw, material, i, corner, size));
            if material == 0 {
                continue;
            }
            if occ.iter().all(|&(o, _, _)| o == 1.0) {
                whole.push((b.idx, sub, ctr));
                continue;
            }
            out.extend(with_property(st, st.pieces_of_with_grads(t, b.idx, level, sub, size, &pts, &occ, material, raw_grads.as_deref()), ctr, size, level));
        }
        out.extend(whole_cells(st, &whole, size, level));
        (out, lost, absent, apart)
    };
    let budget = classified.iter().filter(|c| c.frac >= MIN_FRACTION).count().max(1 << 18);
    // A held slab thinner than THIN cells is split like a thin feature: else the free material
    // on both its sides shares the nodes across it and is held as one. Still parted at the floor: a piece
    // on each side where the cell can be (`solve::parted`), else refused.
    // Deduplicate fixes sharing an identical region tape (e.g. separate x/y/z fixes on the same slab).
    let mut regions: Vec<(usize, &Arc<Tape>)> = Vec::new();
    let mut seen_region_keys: Vec<u128> = Vec::new();
    for (fi, f) in s.fixes.iter().enumerate() {
        if f.film.is_none()
            && !f.normal
            && !matches!(f.boundary, Boundary::Mirror { .. })
            && let RegionSel::Field(t) = &f.region
        {
            let mut fp = ink_core::graph::Fingerprint::default();
            let key = ink_kernel::cache::question(&mut fp, &[t.as_ref()], ctx).map(|_| fp.value());
            if key.is_none_or(|k| !seen_region_keys.contains(&k)) {
                if let Some(k) = key {
                    seen_region_keys.push(k);
                }
                regions.push((fi, t));
            }
        }
    }
    let mut regions: Vec<(usize, Vec<&Arc<Tape>>)> = regions.into_iter().map(|(fi, t)| (fi, vec![t])).collect();
    // Fixes that hold the same axes are asked together too: each half of a slab lets by what the two stop.
    for (at, fi) in (0..regions.len()).map(|at| (at, regions[at].0)).collect::<Vec<_>>() {
        let same = |fj: usize| s.fixes[fj].dofs == s.fixes[fi].dofs && !st.distributing[fj];
        if same(fi) && !regions[..at].iter().any(|x| same(x.0)) {
            let all: Vec<&Arc<Tape>> = regions[at..].iter().filter(|x| x.1.len() == 1 && same(x.0)).map(|x| x.1[0]).collect();
            if all.len() > 1 {
                regions.push((fi, all));
            }
        }
    }
    // The regions' union, bounded and read.
    let bound = |rt: &[&Arc<Tape>], b: [interval::I; 3]| -> interval::I {
        rt.iter().map(|t| eval_interval(t, ctx, b, None)).reduce(|a, b| interval::I::new(a.lo.min(b.lo), a.hi.min(b.hi))).expect("a region")
    };
    let read = |rt: &[&Arc<Tape>], pts: &[V3]| -> Vec<f64> {
        let mut v = Vec::new();
        eval_points(rt[0], ctx, pts, &mut v);
        for t in &rt[1..] {
            let mut u = Vec::new();
            eval_points(t, ctx, pts, &mut u);
            v.iter_mut().zip(u).for_each(|(v, u)| *v = v.min(u));
        }
        v
    };
    let bar = barriers(st);
    let partable = partable(st) && !bar.fixes.is_empty();
    let parted_cache: std::sync::RwLock<ink_core::hash::FxMap<(usize, [u64; 3], u64, bool), bool>> = std::sync::RwLock::new(ink_core::hash::FxMap::default());
    let sample_at = sample_xi(K);
    // Whether `rt < 0` occurs anywhere on segment `[a, b]` (interval-pruned 1D search).
    let region_hits_segment = |rt: &Tape, a: V3, b: V3, tol: f64| -> bool {
        let len = v3::norm(v3::sub(b, a));
        if !(len > 0.0) {
            return eval::eval_point(rt, ctx, a) < 0.0;
        }
        let at = |t: f64| -> V3 { std::array::from_fn(|k| a[k] + t * (b[k] - a[k])) };
        let seg = |t0: f64, t1: f64| -> [interval::I; 3] {
            let (p0, p1) = (at(t0), at(t1));
            std::array::from_fn(|k| interval::I::new(p0[k].min(p1[k]), p0[k].max(p1[k])))
        };
        let mut stack = vec![(0.0_f64, 1.0_f64)];
        let mut steps = 0usize;
        while let Some((t0, t1)) = stack.pop() {
            let iv = eval_interval(rt, ctx, seg(t0, t1), None);
            if iv.lo >= 0.0 {
                continue;
            }
            if iv.hi < 0.0 {
                return true;
            }
            let mid = 0.5 * (t0 + t1);
            if eval::eval_point(rt, ctx, at(mid)) < 0.0 {
                return true;
            }
            if (t1 - t0) * len <= tol || steps >= 64 {
                return true;
            }
            steps += 1;
            stack.push((t0, mid));
            stack.push((mid, t1));
        }
        false
    };
    let face_dist = |rt: &Tape, p: V3| -> f64 {
        let g = crate::eval::eval_grads(rt, ctx, &[p])[0];
        match crate::occupancy::unit_plane(&g) {
            Some((_, d)) => -d,
            None => g[0],
        }
    };
    let seg_box = |a: V3, b: V3| -> [interval::I; 3] { std::array::from_fn(|k| interval::I::new(a[k].min(b[k]), a[k].max(b[k]))) };
    // Whether the region parts the free material in an n^3 sample box into two pieces. Free samples
    // join only where interval bounds prove the region absent between them (unproven: split for nothing).
    // A free strip between a sample and the part's face (behind a held sample OR a slab lying between a
    // free sample and the face with no held sample centre) is a piece too. `cut`: material is not joined
    // across the sample faces a cell may be parted at (`solve::parted`).
    let parted = |rt: &[&Arc<Tape>], ctr: V3, step: f64, n: usize, sliver_floor: f64, cut: bool| -> bool {
        let pts: Vec<V3> = (0..n * n * n).map(|k| std::array::from_fn(|a| ctr[a] + step * ([k % n, (k / n) % n, k / (n * n)][a] as f64 + 0.5 - 0.5 * n as f64))).collect();
        let v = read(rt, &pts);
        let mut m = Vec::new();
        eval_points(&s.shape, ctx, &pts, &mut m);
        let free = |k: usize| m[k] < 0.0 && v[k] > 0.0;
        // (material sample, axis, direction to the sample outside the part, point on the part's face)
        let mut strips: Vec<(usize, usize, bool, V3)> = Vec::new();
        for k in 0..pts.len() {
            if !(m[k] < 0.0) {
                continue;
            }
            for (d, at) in [1, n, n * n].into_iter().enumerate() {
                for up in [true, false] {
                    if (k / at) % n == if up { n - 1 } else { 0 } {
                        continue;
                    }
                    let j = if up { k + at } else { k - at };
                    if !(m[j] >= 0.0) {
                        continue;
                    }
                    let held_k = v[k] < 0.0;
                    if !held_k && bound(rt, seg_box(pts[k], pts[j])).lo >= 0.0 {
                        continue;
                    }
                    let along = |t: f64| -> V3 { std::array::from_fn(|a| pts[k][a] + t * (pts[j][a] - pts[k][a])) };
                    let (mut lo, mut hi, mut flo, mut fhi) = (0.0, 1.0, m[k], m[j]);
                    for _ in 0..SECANT_STEPS {
                        if !(fhi > flo) || fhi == 0.0 {
                            break;
                        }
                        let t = lo - flo * (hi - lo) / (fhi - flo);
                        let f = eval::eval_point(&s.shape, ctx, along(t));
                        if f < 0.0 { (lo, flo) = (t, f) } else { (hi, fhi) = (t, f) }
                    }
                    let face = if fhi > flo { (lo - flo * (hi - lo) / (fhi - flo)).clamp(lo, hi) } else { lo };
                    let face_pt = along(face);
                    // Under a cut cell's material floor it is held with the region.
                    if rt.iter().all(|t| face_dist(t, face_pt) > sliver_floor) && (held_k || rt.iter().any(|t| region_hits_segment(t, pts[k], face_pt, 1e-6 * step))) {
                        strips.push((k, d, up, face_pt));
                    }
                }
            }
        }
        let (mut joined, mut free_joined): (Vec<u32>, Vec<u32>) = ((0..pts.len() as u32).collect(), (0..(pts.len() + strips.len()) as u32).collect());
        for k in 0..pts.len() {
            for (d, at) in [1, n, n * n].into_iter().enumerate() {
                let j = k + at;
                if (k / at) % n == n - 1 || !(m[k] < 0.0 && m[j] < 0.0) {
                    continue;
                }
                let half = |a: usize| if a == d { 0.0 } else { 0.5 * step };
                let face = std::array::from_fn(|a| {
                    let mid = 0.5 * (pts[k][a] + pts[j][a]);
                    interval::I::new(mid - half(a), mid + half(a))
                });
                if !(cut && bar.hold(st, face)) {
                    let (a, b) = (find(&mut joined, k as u32), find(&mut joined, j as u32));
                    joined[a as usize] = b;
                }
                let segment: [interval::I; 3] = std::array::from_fn(|a| if a == d { interval::I::new(pts[k][a], pts[j][a]) } else { interval::I::point(pts[k][a]) });
                if free(k) && free(j) && bound(rt, segment).lo > 0.0 {
                    let (a, b) = (find(&mut free_joined, k as u32), find(&mut free_joined, j as u32));
                    free_joined[a as usize] = b;
                }
            }
        }
        for (i, &(k, d, up, fk)) in strips.iter().enumerate() {
            for at in [1, n, n * n].into_iter().enumerate().filter(|x| x.0 != d).map(|x| x.1) {
                for side in [true, false] {
                    if (k / at) % n == if side { n - 1 } else { 0 } {
                        continue;
                    }
                    let j = if side { k + at } else { k - at };
                    if let Some(q) = strips.iter().position(|x| (x.0, x.1, x.2) == (j, d, up)) {
                        if bound(rt, seg_box(fk, strips[q].3)).lo > 0.0 {
                            let (a, b) = (find(&mut free_joined, (pts.len() + i) as u32), find(&mut free_joined, (pts.len() + q) as u32));
                            free_joined[a as usize] = b;
                        }
                    } else if free(j) {
                        let mut corner = pts[j];
                        corner[d] = fk[d];
                        if bound(rt, seg_box(fk, corner)).lo > 0.0 && bound(rt, seg_box(corner, pts[j])).lo > 0.0 {
                            let (a, b) = (find(&mut free_joined, (pts.len() + i) as u32), find(&mut free_joined, j as u32));
                            free_joined[a as usize] = b;
                        }
                    }
                }
            }
        }
        let mut piece_of: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let pieces: Vec<(usize, usize)> = (0..pts.len()).filter(|&k| free(k)).map(|k| (k, k)).chain(strips.iter().enumerate().map(|(i, x)| (x.0, pts.len() + i))).collect();
        pieces.into_iter().any(|(k, node)| {
            let (m, f) = (find(&mut joined, k as u32), find(&mut free_joined, node as u32));
            *piece_of.entry(m).or_insert(f) != f
        })
    };
    // `left`: only a slab the cell, split no more, cannot be parted at.
    let thin_hold_at = |c: &Classified, ref_size: f64, left: bool| -> Option<usize> {
        let (ctr, size) = place(grid, c);
        let proactive = ref_size > size * (1.0 + 1e-9);
        let cell: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * size, ctr[a] + 0.5 * size));
        let pts: Vec<V3> = sample_at.iter().map(|&xi| at_xi(ctr, size, xi)).enumerate().filter(|(k, _)| c.mask >> k & 1 == 1).map(|x| x.1).collect();
        let sliver_floor = MIN_FRACTION * (judge.min(h) / f64::from(1u32 << MAX_DEPTH));
        let check_ctr: V3 = if proactive { std::array::from_fn(|a| ((ctr[a] / ref_size).floor() + 0.5) * ref_size) } else { ctr };
        let check_box: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(check_ctr[a] - 0.5 * ref_size, check_ctr[a] + 0.5 * ref_size));
        regions.iter().enumerate().find_map(|(at, (fi, rt))| {
            let fi = *fi;
            // `parted` reads twice the cell's width.
            let around = || std::array::from_fn(|a| interval::I::new(check_ctr[a] - ref_size, check_ctr[a] + ref_size));
            if rt.len() > 1 && rt.iter().filter(|t| eval_interval(t, ctx, around(), None).lo < 0.0).count() < 2 {
                return None;
            }
            let r = bound(rt, cell);
            if !(r.lo < 0.0 && if proactive { r.hi >= 0.0 } else { r.hi > 0.0 }) {
                return None;
            }
            if proactive {
                let rc = bound(rt, check_box);
                if !(rc.lo < 0.0 && rc.hi > 0.0) {
                    return None;
                }
            }
            let v = read(rt, &pts);
            let held: Vec<V3> = pts.iter().zip(&v).filter(|x| *x.1 < 0.0).map(|x| *x.0).collect();
            let thin = held.is_empty()
                || rt.iter().any(|t| {
                    let held: Vec<V3> = if rt.len() == 1 { held.clone() } else { held.iter().copied().filter(|&p| eval::eval_point(t, ctx, p) < 0.0).collect() };
                    sample_chords(t, None, None, ctx, &held, size, THIN * ref_size).iter().any(|ch| ch[0].is_some_and(|l| l < THIN * ref_size))
                });
            // A slab within one sample (free half a sample either way along the gradient) traces only
            // one face, leaving a sliver no sample centre sees, which `parted` misses.
            let sub = ref_size / K as f64;
            let hair = (size / K as f64) * f64::EPSILON.sqrt();
            let rt0 = rt[0];
            let within = rt.len() == 1
                && !proactive
                && held.iter().any(|&p| {
                    let probe: Vec<V3> = (0..6).map(|q| std::array::from_fn(|a| p[a] + if a == q / 2 { if q % 2 == 0 { hair } else { -hair } } else { 0.0 })).collect();
                    let mut g = Vec::new();
                    eval_points(rt0, ctx, &probe, &mut g);
                    let Some(n) = v3::direction(std::array::from_fn(|a| g[2 * a] - g[2 * a + 1])) else { return false };
                    let ends: Vec<V3> = [0.5, -0.5].iter().map(|&t| v3::add(p, v3::scale(n, t * sub))).collect();
                    let (mut r, mut at) = (Vec::new(), Vec::new());
                    eval_points(rt0, ctx, &[p, ends[0], ends[1]], &mut r);
                    if !(r[1] > 0.0 && r[2] > 0.0) {
                        return false;
                    }
                    // Midway past each face, since the part's face may lie on the end itself.
                    let mid: Vec<V3> = (0..2)
                        .map(|e| {
                            let t = r[0] / (r[0] - r[1 + e]);
                            let face = v3::add(p, v3::scale(v3::sub(ends[e], p), t));
                            v3::scale(v3::add(face, ends[e]), 0.5)
                        })
                        .collect();
                    eval_points(&s.shape, ctx, &mid, &mut at);
                    at.iter().all(|m| *m < 0.0)
                });
            let parted_cached = |cut: bool| {
                let key = (at, check_ctr.map(f64::to_bits), sub.to_bits(), cut);
                if let Some(&hit) = parted_cache.read().unwrap().get(&key) {
                    return hit;
                }
                let ans = parted(rt, check_ctr, sub, 2 * K, sliver_floor, cut);
                parted_cache.write().unwrap().insert(key, ans);
                ans
            };
            let parts = || left && partable && !proactive && !parted_cached(true) && hold_pieces(st, &bar, c).is_some();
            (within || (thin && parted_cached(false) && !parts())).then_some(fi)
        })
    };
    // Check own scale plus coarser ladder scales (1x, 2x of `judge` at level 0 so an unsplit base/x2
    // steps cleanly one grid finer when only x4 splits; 1x, 2x, 4x once split so `finest` grows by >= 2x per step).
    let thin_hold_split = |c: &Classified, left: bool| -> Option<usize> {
        let size = place(grid, c).1;
        if let Some(fi) = thin_hold_at(c, size, left) {
            return Some(fi);
        }
        let base_at = judge / f64::from(1u32 << c.level);
        let scales: &[f64] = if c.level == 0 { &[1.0, 2.0] } else { &[1.0, 2.0, 4.0] };
        scales.iter().find_map(|&k| {
            let s = k * base_at;
            (s > size * (1.0 + 1e-9)).then(|| thin_hold_at(c, s, left)).flatten()
        })
    };
    // A sample holding both sides of a gap: split until none does, where the floor's samples are as narrow.
    // By the claim's own cells (`judge`), as its comparison grids split alike.
    let floor_sample = judge / (K * (1 << MAX_DEPTH)) as f64;
    let bridges = |c: &Classified| {
        let reach = 3f64.sqrt() * judge / (K << c.level) as f64;
        c.gap.as_ref().and_then(|g| g.bridge).is_some_and(|(width, _)| (floor_sample..reach).contains(&width))
    };
    // Whether the gap is all smaller cells would find: no other air in the cell is as thin as a slot, whose sides the cell
    // holds as one (a foil across it then joins nothing apart, and is not told), and all its counts leave out is of
    // bodies, solid for a sample of its own some way, as what lies past the gap is and a foil or a web is not.
    let gap_alone = |c: &Classified, width: f64| {
        let (ctr, size) = place(grid, c);
        let step = size / K as f64;
        let body = |p: V3| {
            (0..8usize).any(|o| {
                let at: Vec<V3> =
                    (0..27usize).map(|k| std::array::from_fn(|a| p[a] + if o >> a & 1 == 1 { -0.5 } else { 0.5 } * step * [k % 3, k / 3 % 3, k / 9][a] as f64)).collect();
                let mut f = Vec::new();
                eval_points(&s.shape, ctx, &at, &mut f);
                f.iter().all(|v| *v < 0.0)
            })
        };
        let t = c.tape.as_ref().unwrap_or(&s.shape);
        let (pts, occ, _) = st.sampled(t, ctr, size);
        let slot = 2.0 * width..THIN * size;
        if sample_chords(&s.shape, Some(&st.local), Some(t), ctx, &pts, size, THIN * size).iter().any(|c| c[1].is_some_and(|air| slot.contains(&air))) {
            return false;
        }
        let told = crate::uncounted::uncounted_but(t, &s.shape, ctx, size, &pts, xis, &occ, &body);
        told.layer.is_none()
    };
    // A gap narrower than the floor's samples has both its sides in one of them however the cell is split, but where
    // a plane between them runs along it: what is found of it here is all there is to find. A hairline's 9 cells
    // were split to 576, 15 s, to say again that they glue it shut.
    let hopeless = |c: &Classified| {
        let sample = h / (K * (1 << MAX_DEPTH)) as f64;
        let Some((width, at)) = c.gap.as_ref().and_then(|g| g.bridge).filter(|(width, _)| *width > 0.0 && *width < sample) else { return false };
        let Some(n) = crate::occupancy::unit_normal(&crate::eval::eval_grads(&s.shape, ctx, &[at])[0]) else { return false };
        let a = (0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap_or(0);
        let off = (at[a] - grid.origin[a]) / sample;
        // A side is seen in a sample from half a block deep: of its coarse blocks, or, where the gap is narrower
        // than one and so not shown by them, of its fine (`gaps::FINE`).
        let held = if width < 0.25 * sample { 1.0 / 16.0 } else { 0.125 };
        (off - off.round()).abs() * sample > 0.5 * width / n[a].abs() + held * sample && gap_alone(c, width)
    };
    let thin = |c: &Classified| c.thinnest.is_some_and(|t| t < THIN * judge / f64::from(1u32 << c.level));
    let wants = |c: &Classified| bridges(c) || c.thin & PROPERTY != 0 || thin(c) && !hopeless(c);
    let mut cur = classified;
    let beside = |c: &Classified| {
        let (level, n) = (c.level, 1i64 << c.level);
        let g: [i64; 3] = std::array::from_fn(|a| c.idx[a] * n + i64::from(c.sub[a]));
        (0..27).filter(|&k| k != 13).map(move |k| {
            let o = [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1];
            let at: [i64; 3] = std::array::from_fn(|a| g[a] + o[a]);
            (at.map(|v| v.div_euclid(n)), level, at.map(|v| v.rem_euclid(n) as u16))
        })
    };
    let (mut missed, mut apart): (Vec<V3>, Vec<V3>) = (Vec::new(), Vec::new());
    let mut wanted = std::collections::HashSet::new();
    let short = loop {
        crate::solve::halt()?;
        cur.par_iter_mut().try_for_each(|c| {
            halt()?;
            if c.thin & PROPERTY != 0 && !c.unconfirmed_material {
                let (ctr, size) = place(grid, c);
                if st.material_held(ctr, size, c.level) {
                    c.thin &= !PROPERTY;
                }
            }
            Ok::<_, SolveError>(())
        })?;
        // A sliver splits beside a directly split cell, never beside a split sliver: a run would cascade.
        let cells: Vec<&[Classified]> = cur.chunk_by(|a, b| key(a) == key(b)).collect();
        let direct: Vec<bool> = cells
            .par_iter()
            .map(|cell| halt().map(|()| cell[0].level < MAX_DEPTH && (refine_here(&cell[0]) || cell.iter().any(wants) || cell.iter().any(|c| thin_hold_split(c, false).is_some()))))
            .collect::<Result<_, _>>()?;
        wanted.extend(cells.iter().zip(&direct).filter(|&(_, &d)| d).map(|(cell, _)| key(&cell[0])));
        let split: Vec<bool> = cells
            .iter()
            .zip(direct)
            .map(|(cell, d)| d || (cell[0].level < MAX_DEPTH && cell.iter().any(|c| c.frac < MIN_FRACTION) && beside(&cell[0]).any(|k| wanted.contains(&k))))
            .collect();
        let n_split = split.iter().filter(|&&s| s).count();
        if n_split == 0 {
            // (the gap it is told for is the layer its count leaves out)
            cur.iter().filter(|c| hopeless(c)).for_each(|c| _ = absent.remove(&key(c)));
            break false;
        }
        if cur.iter().filter(|c| c.level > 0 && c.frac >= MIN_FRACTION).count() + 8 * n_split > budget {
            if cells.par_iter().any(|cell| refine_here(&cell[0])) {
                return Err("local refinement exceeds the cells' splitting budget. Shrink its region or request larger local cells".into());
            }
            break true;
        }
        // Charge the projected children before materializing them. The settled
        // mesh is checked again with the actual surface and cut-cell counts.
        let projected = cur.len() + 7 * n_split;
        st.budget.check(s, memory::Cells { full: projected as f64, cut: 0.0, surface: 0.0 })?;
        let made: Vec<_> = cells.par_iter().zip(&split).filter(|&(_, &s)| s).map(|(cell, _)| halt().map(|()| children(cell))).collect::<Result<_, _>>()?;
        for (cell, &split) in cells.iter().zip(&split) {
            if split {
                absent.remove(&key(&cell[0]));
            }
        }
        let mut keep = cells.iter().zip(&split).flat_map(|(cell, &s)| std::iter::repeat_n(!s, cell.len())).collect::<Vec<_>>().into_iter();
        cur.retain(|_| keep.next().unwrap());
        for (made, lost, uncounted, loose) in made {
            cur.extend(made);
            missed.extend(lost);
            absent.extend(uncounted);
            apart.extend(loose);
        }
        cur.par_sort_unstable_by_key(|c| st.order(c));
    };
    crate::solve::halt()?;
    let slab = |c: &Classified, left: bool| if short && h < judge * (1.0 - 1e-9) { thin_hold_split(c, left) } else { thin_hold_at(c, place(grid, c).1, left) };
    let refused = cur.par_iter_mut().take_any_while(|_| !ink_kernel::stop::reached()).find_map_first(|c| {
        slab(c, false)?;
        let left = slab(c, true);
        c.resolved |= if left.is_none() { SLAB } else { 0 };
        left.map(|fi| (place(grid, c), fi))
    });
    if let Some((at, fi)) = refused {
        return Err(crate::solve::thin_slab(s, fi, at, if short { "where the cells' budget stopped their splitting" } else { "the finest they split to" }));
    }
    halt()?;
    // A layer told before material with no point found.
    let first = absent.values().find(|a| a.1).or(absent.values().next()).copied();
    let uncounted = first.map(|(at, told)| {
        let what = if told {
            "is a layer on a face they read that their count leaves out"
        } else {
            "could not be ruled out by the field's bounds, with no point of it found to follow to what it joins"
        };
        (at, what.to_string())
    });
    Ok((cur, short, missed, uncounted, sorted(apart)))
}

/// A child cell's field: its parent's, narrowed to the child where the parent's chooses between
/// branches. The cells a cache keeps are read back with the fields this gives them (`settle::kept`).
pub(in crate::solve) fn child_tape(parent: &Arc<Tape>, ctx: &Ctx, ctr: V3, size: f64) -> Arc<Tape> {
    use crate::tape::Op;
    use ink_core::graph::BinOp;
    if !parent.ssa.iter().any(|ins| matches!(ins.op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select)) {
        return parent.clone();
    }
    let mut ch = vec![crate::tape::BOTH; parent.len()];
    eval_interval(parent, ctx, cell_box(ctr, size), Some(&mut ch));
    parent.narrowed(&ch)
}

/// Material a parent's sample saw that none of child `i`'s samples see: it lies between them,
/// thinner, and unfollowed would leave a ribbon untied with nothing said (`settle::tied`).
fn lost_in(tape: &Tape, ctx: &Ctx, saw: u64, material: u64, i: usize, corner: V3, size: f64) -> Vec<V3> {
    let k = K as u64;
    let o: [u64; 3] = std::array::from_fn(|a| (i >> a & 1) as u64);
    let bit = |j: [u64; 3]| j[0] + k * j[1] + k * k * j[2];
    (0..8u64)
        .filter_map(|q| {
            let q: [u64; 3] = std::array::from_fn(|a| q >> a & 1);
            let theirs: [u64; 3] = std::array::from_fn(|a| 2 * o[a] + q[a]);
            if saw >> bit(theirs) & 1 == 0 || (0..8u64).any(|r| material >> bit(std::array::from_fn(|a| 2 * q[a] + (r >> a & 1))) & 1 == 1) {
                return None;
            }
            let half = 0.5 * size;
            let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(corner[a] + q[a] as f64 * half, corner[a] + (q[a] + 1) as f64 * half));
            material_in(tape, ctx, b, half / LOST_FLOOR)
        })
        .collect()
}
