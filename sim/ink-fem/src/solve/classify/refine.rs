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
    let Study { s, ctx, h, judge, ref grid, .. } = *st;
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
    // on both its sides shares the nodes across it and is held as one. Still parted at the floor: refused.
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
    let parted_cache: std::sync::RwLock<ink_core::hash::FxMap<(usize, [u64; 3], u64), bool>> = std::sync::RwLock::new(ink_core::hash::FxMap::default());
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
    // free sample and the face with no held sample centre) is a piece too.
    let parted = |fi: usize, ctr: V3, step: f64, n: usize, sliver_floor: f64| -> bool {
        let RegionSel::Field(rt) = &s.fixes[fi].region else { return false };
        let pts: Vec<V3> = (0..n * n * n).map(|k| std::array::from_fn(|a| ctr[a] + step * ([k % n, (k / n) % n, k / (n * n)][a] as f64 + 0.5 - 0.5 * n as f64))).collect();
        let (mut v, mut m) = (Vec::new(), Vec::new());
        eval_points(rt, ctx, &pts, &mut v);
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
                    if !held_k && eval_interval(rt, ctx, seg_box(pts[k], pts[j]), None).lo >= 0.0 {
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
                    if face_dist(rt, face_pt) > sliver_floor && (held_k || region_hits_segment(rt, pts[k], face_pt, 1e-6 * step)) {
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
                let (a, b) = (find(&mut joined, k as u32), find(&mut joined, j as u32));
                joined[a as usize] = b;
                let segment: [interval::I; 3] = std::array::from_fn(|a| if a == d { interval::I::new(pts[k][a], pts[j][a]) } else { interval::I::point(pts[k][a]) });
                if free(k) && free(j) && eval_interval(rt, ctx, segment, None).lo > 0.0 {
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
                        if eval_interval(rt, ctx, seg_box(fk, strips[q].3), None).lo > 0.0 {
                            let (a, b) = (find(&mut free_joined, (pts.len() + i) as u32), find(&mut free_joined, (pts.len() + q) as u32));
                            free_joined[a as usize] = b;
                        }
                    } else if free(j) {
                        let mut corner = pts[j];
                        corner[d] = fk[d];
                        if eval_interval(rt, ctx, seg_box(fk, corner), None).lo > 0.0 && eval_interval(rt, ctx, seg_box(corner, pts[j]), None).lo > 0.0 {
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
    let thin_hold_at = |c: &Classified, ref_size: f64| -> Option<usize> {
        let (ctr, size) = place(grid, c);
        let proactive = ref_size > size * (1.0 + 1e-9);
        let cell: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * size, ctr[a] + 0.5 * size));
        let pts: Vec<V3> = sample_at.iter().map(|&xi| at_xi(ctr, size, xi)).enumerate().filter(|(k, _)| c.mask >> k & 1 == 1).map(|x| x.1).collect();
        let sliver_floor = MIN_FRACTION * (judge.min(h) / f64::from(1u32 << MAX_DEPTH));
        let check_ctr: V3 = if proactive { std::array::from_fn(|a| ((ctr[a] / ref_size).floor() + 0.5) * ref_size) } else { ctr };
        let check_box: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(check_ctr[a] - 0.5 * ref_size, check_ctr[a] + 0.5 * ref_size));
        regions.iter().find_map(|&(fi, rt)| {
            let r = eval_interval(rt, ctx, cell, None);
            if !(r.lo < 0.0 && if proactive { r.hi >= 0.0 } else { r.hi > 0.0 }) {
                return None;
            }
            if proactive {
                let rc = eval_interval(rt, ctx, check_box, None);
                if !(rc.lo < 0.0 && rc.hi > 0.0) {
                    return None;
                }
            }
            let mut v = Vec::new();
            eval_points(rt, ctx, &pts, &mut v);
            let held: Vec<V3> = pts.iter().zip(&v).filter(|x| *x.1 < 0.0).map(|x| *x.0).collect();
            let thin = held.is_empty() || sample_chords(rt, None, None, ctx, &held, size, THIN * ref_size).iter().any(|ch| ch[0].is_some_and(|l| l < THIN * ref_size));
            // A slab within one sample (free half a sample either way along the gradient) traces only
            // one face, leaving a sliver no sample centre sees, which `parted` misses.
            let sub = ref_size / K as f64;
            let hair = (size / K as f64) * f64::EPSILON.sqrt();
            let within = !proactive
                && held.iter().any(|&p| {
                    let probe: Vec<V3> = (0..6).map(|q| std::array::from_fn(|a| p[a] + if a == q / 2 { if q % 2 == 0 { hair } else { -hair } } else { 0.0 })).collect();
                    let mut g = Vec::new();
                    eval_points(rt, ctx, &probe, &mut g);
                    let Some(n) = v3::direction(std::array::from_fn(|a| g[2 * a] - g[2 * a + 1])) else { return false };
                    let ends: Vec<V3> = [0.5, -0.5].iter().map(|&t| v3::add(p, v3::scale(n, t * sub))).collect();
                    let (mut r, mut at) = (Vec::new(), Vec::new());
                    eval_points(rt, ctx, &[p, ends[0], ends[1]], &mut r);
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
            let parted_cached = || {
                let key = (fi, check_ctr.map(f64::to_bits), sub.to_bits());
                if let Some(&hit) = parted_cache.read().unwrap().get(&key) {
                    return hit;
                }
                let ans = parted(fi, check_ctr, sub, 2 * K, sliver_floor);
                parted_cache.write().unwrap().insert(key, ans);
                ans
            };
            (within || (thin && parted_cached())).then_some(fi)
        })
    };
    let thin_hold = |c: &Classified| -> Option<usize> { thin_hold_at(c, place(grid, c).1) };
    // Check own scale plus coarser ladder scales (1x, 2x of `judge` at level 0 so an unsplit base/x2
    // steps cleanly one grid finer when only x4 splits; 1x, 2x, 4x once split so `finest` grows by >= 2x per step).
    let thin_hold_split = |c: &Classified| -> Option<usize> {
        let size = place(grid, c).1;
        if let Some(fi) = thin_hold_at(c, size) {
            return Some(fi);
        }
        let base_at = judge / f64::from(1u32 << c.level);
        let scales: &[f64] = if c.level == 0 { &[1.0, 2.0] } else { &[1.0, 2.0, 4.0] };
        scales.iter().find_map(|&k| {
            let s = k * base_at;
            (s > size * (1.0 + 1e-9)).then(|| thin_hold_at(c, s)).flatten()
        })
    };
    let wants = |c: &Classified| c.thin & PROPERTY != 0 || c.thinnest.is_some_and(|t| t < THIN * judge / f64::from(1u32 << c.level));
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
            .map(|cell| halt().map(|()| cell[0].level < MAX_DEPTH && (refine_here(&cell[0]) || cell.iter().any(wants) || cell.iter().any(|c| thin_hold_split(c).is_some()))))
            .collect::<Result<_, _>>()?;
        wanted.extend(cells.iter().zip(&direct).filter(|&(_, &d)| d).map(|(cell, _)| key(&cell[0])));
        let split: Vec<bool> = cells
            .iter()
            .zip(direct)
            .map(|(cell, d)| d || (cell[0].level < MAX_DEPTH && cell.iter().any(|c| c.frac < MIN_FRACTION) && beside(&cell[0]).any(|k| wanted.contains(&k))))
            .collect();
        let n_split = split.iter().filter(|&&s| s).count();
        if n_split == 0 {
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
    if let Some((c, fi)) = cur
        .par_iter()
        .take_any_while(|_| !ink_kernel::stop::reached())
        .find_map_first(|c| if short && h < judge * (1.0 - 1e-9) { thin_hold_split(c) } else { thin_hold(c) }.map(|fi| (c, fi)))
    {
        let (ctr, size) = place(grid, c);
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject(
                "fix '",
                Subject::Fix(fi),
                format!(
                    "' holds a slab of the part thinner than its cells resolve near {:?} mm: its region leaves free material on both its sides within a cell of {size} mm, {}. Write the hold at least two cells thick; where it leaves a sliver of the part free beyond it, extend the hold to the face; where it stands for a plane of symmetry, model one side and declare the cut (mirror name axis coordinate); or refine (res r)",
                    ctr.map(|v| (v * 1000.0).round() / 1000.0),
                    if short { "where the cells' budget stopped their splitting" } else { "the finest they split to" }
                ),
            ),
        ));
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
