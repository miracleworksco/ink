//! Cells a rigid hold parts. A sample face proven strictly inside holds covering every axis passes
//! nothing between the material on its sides, so a cell with free material on both sides of a slab
//! is a piece on each, as if the slab were a gap: one field across it would slip through the hold.

use crate::cells::{ALL, K, MIN_FRACTION, Numbering, SLAB, face_neighbours, lattice, number_with_barriers, place};
use crate::eval::eval_interval;
use crate::occupancy::{Classified, Cov, occupied_spread, region_faces, spread_moments};
use crate::tape::Tape;
use crate::{Boundary, RegionSel};
use ink_core::{V3, interval};
use ink_kernel::mesh::find;
use rayon::prelude::*;

use super::holds::HeldPart;
use super::settle::Cells;
use super::study::Study;

/// How closely a hold's end is followed, of a sample's side.
const EDGE: f64 = 1e-7;
/// The least share of its edge a parted piece is held by. A piece is one field, held by most of its edge as by
/// all; flat slabs trace 1 of it, slabs of radius 12 and a round bar's 0.76 or more, a field with no slope there 0.
const TRACED: f64 = 0.5;

/// The field fixes that hold rigidly (index, region, axes held), where together they hold every axis; else none.
pub(in crate::solve) struct Barriers<'a> {
    pub(in crate::solve) fixes: Vec<(usize, &'a Tape, u8)>,
    pub(in crate::solve) every: u8,
}

pub(in crate::solve) fn barriers<'a>(st: &Study<'a>) -> Barriers<'a> {
    let Study { s, ndof, ref distributing, .. } = *st;
    let every = (1u8 << ndof) - 1;
    let mut fixes: Vec<(usize, &Tape, u8)> = s
        .fixes
        .iter()
        .enumerate()
        .filter(|&(fi, fx)| !distributing[fi] && !fx.normal && fx.film.is_none() && !matches!(fx.boundary, Boundary::Mirror { .. }))
        .filter_map(|(fi, fx)| {
            let mask = (0..ndof).fold(0u8, |m, d| m | (u8::from(fx.dofs[d]) << d));
            match &fx.region {
                RegionSel::Field(t) if mask != 0 => Some((fi, &**t, mask)),
                _ => None,
            }
        })
        .collect();
    if fixes.iter().fold(0u8, |m, f| m | f.2) != every {
        fixes.clear();
    }
    Barriers { fixes, every }
}

impl Barriers<'_> {
    /// Whether every axis is proven held strictly throughout `b`.
    pub(in crate::solve) fn hold(&self, st: &Study, b: [interval::I; 3]) -> bool {
        let mut covered = 0u8;
        self.fixes.iter().any(|&(_, t, mask)| {
            if mask & !covered != 0 && eval_interval(t, st.ctx, b, None).hi < 0.0 {
                covered |= mask;
            }
            covered == self.every
        })
    }
}

/// Whether the cells may be parted at holds: one material, whose piece is its samples' share.
pub(in crate::solve) fn partable(st: &Study) -> bool {
    st.s.coef_const.is_some() && st.s.nu.is_none()
}

fn occupancies(st: &Study, c: &Classified) -> Vec<(f64, V3, Cov)> {
    let (ctr, size) = place(&st.grid, c);
    if c.frac < 1.0 {
        let pts: Vec<V3> = st.xis.iter().map(|&xi| crate::occupancy::at_xi(ctr, size, xi)).collect();
        occupied_spread(c.tape.as_deref().unwrap_or(&st.s.shape), st.ctx, &pts, &st.xis, size)
    } else {
        let whole = (2.0 / K as f64).powi(2) / 12.0;
        st.xis.iter().map(|&xi| (1.0, xi, [whole, whole, whole, 0.0, 0.0, 0.0])).collect()
    }
}

/// The samples of each piece the holds part cell `c` into (one: all of it, nothing parts it), as few
/// as keep free material the cuts tell apart in pieces of its own; None where it cannot be parted.
pub(in crate::solve) fn hold_pieces(st: &Study, bar: &Barriers, c: &Classified) -> Option<Vec<u64>> {
    if !partable(st) || c.lam.is_some() || bar.fixes.is_empty() {
        return None;
    }
    let ((ctr, size), mask) = (place(&st.grid, c), c.mask);
    let whole = crate::cells::cell_box(ctr, size);
    if !bar.fixes.iter().any(|f| {
        let r = eval_interval(f.1, st.ctx, whole, None);
        r.lo < 0.0 && r.hi > 0.0
    }) {
        return Some(vec![mask]);
    }
    let (n, step) = (K * K * K, size / K as f64);
    let lo: V3 = std::array::from_fn(|a| ctr[a] - 0.5 * size);
    let inside = |k: usize| mask >> k & 1 == 1;
    let at = |k: usize| [k % K, (k / K) % K, k / (K * K)];
    let face = |p: [usize; 3], d: usize, up: usize| -> [interval::I; 3] {
        std::array::from_fn(|a| {
            let from = lo[a] + step * p[a] as f64;
            if a == d { interval::I::point(from + step * up as f64) } else { interval::I::new(from, from + step) }
        })
    };
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let mut cut: Vec<(usize, usize)> = Vec::new();
    for k in (0..n).filter(|&k| inside(k)) {
        let p = at(k);
        for (d, stride) in [1, K, K * K].into_iter().enumerate() {
            if p[d] + 1 == K || !inside(k + stride) {
                continue;
            }
            if bar.hold(st, face(p, d, 1)) {
                cut.push((k, k + stride));
            } else {
                let (a, b) = (find(&mut parent, k as u32), find(&mut parent, (k + stride) as u32));
                parent[a as usize] = b;
            }
        }
    }
    if cut.is_empty() {
        return Some(vec![mask]);
    }
    let pts: Vec<V3> = st.xis.iter().map(|&xi| crate::occupancy::at_xi(ctr, size, xi)).collect();
    let mut held = vec![0u8; n];
    for &(_, t, axes) in &bar.fixes {
        for (h, x) in held.iter_mut().zip(region_faces(t, st.ctx, &pts, size, true, false).0) {
            *h |= if x.0 >= 1.0 - 1e-9 { axes } else { 0 };
        }
    }
    let mut free = vec![false; n];
    for k in (0..n).filter(|&k| inside(k) && held[k] != bar.every) {
        free[find(&mut parent, k as u32) as usize] = true;
    }
    if !free.contains(&true) {
        return Some(vec![mask]);
    }
    // Wholly held material strictly inside the hold goes with a side: a piece of its own would only add
    // nodes. Where the hold's edge lies on the cell's wall it stays apart, the next cell's to meet: with
    // the far side's free material it held that at the edge too, and read it stiff.
    let mut edge = vec![false; n];
    for k in (0..n).filter(|&k| inside(k)) {
        let p = at(k);
        if (0..3).any(|d| (p[d] == 0 && !bar.hold(st, face(p, d, 0))) || (p[d] + 1 == K && !bar.hold(st, face(p, d, 1)))) {
            edge[find(&mut parent, k as u32) as usize] = true;
        }
    }
    for (k, j) in cut {
        let (a, b) = (find(&mut parent, k as u32) as usize, find(&mut parent, j as u32) as usize);
        let fixed = |x: usize| free[x] || edge[x];
        if a != b && !(fixed(a) && fixed(b)) {
            parent[a] = b as u32;
            (free[b], edge[b]) = (free[a] || free[b], edge[a] || edge[b]);
        }
    }
    let mut masks: Vec<(u32, u64)> = Vec::new();
    for k in (0..n).filter(|&k| inside(k)) {
        let r = find(&mut parent, k as u32);
        match masks.iter_mut().find(|m| m.0 == r) {
            Some(m) => m.1 |= 1 << k,
            None => masks.push((r, 1 << k)),
        }
    }
    if masks.len() < 2 {
        return Some(vec![mask]);
    }
    let occ = occupancies(st, c);
    let share = |m: u64| (0..n).filter(|&k| m >> k & 1 == 1).map(|k| occ[k].0).sum::<f64>() / n as f64;
    masks.iter().all(|m| share(m.1) >= MIN_FRACTION).then(|| masks.into_iter().map(|m| m.1).collect())
}

fn piece(st: &Study, c: &Classified, mask: u64, occ: &[(f64, V3, Cov)]) -> Classified {
    let (mut m, mut vol) = ([0.0; 27], 0.0);
    for &(o, xi, cov) in occ.iter().enumerate().filter(|(k, _)| mask >> k & 1 == 1).map(|x| x.1) {
        let w = st.w_q * o;
        vol += w;
        m.iter_mut().zip(spread_moments(xi, &cov)).for_each(|(m, v)| *m += w * c.coef * v);
    }
    Classified { frac: vol / 8.0, moments: Some(m), mask, ..c.clone() }
}

/// Whether cells `a` and `b` meet nowhere but inside the holds.
pub(in crate::solve) fn meet_held(st: &Study, bar: &Barriers, depth: u8, a: &Classified, b: &Classified) -> bool {
    let (la, lb) = (lattice(a, depth), lattice(b, depth));
    let unit = st.h / (1i64 << depth) as f64;
    let (from, to): ([i64; 3], [i64; 3]) = (std::array::from_fn(|d| la.0[d].max(lb.0[d])), std::array::from_fn(|d| (la.0[d] + la.1).min(lb.0[d] + lb.1)));
    if (0..3).any(|d| from[d] > to[d]) {
        return false;
    }
    let shared: [interval::I; 3] = std::array::from_fn(|d| interval::I::new(st.lo[d] + unit * from[d] as f64, st.lo[d] + unit * to[d] as f64));
    if bar.hold(st, shared) {
        return true;
    }
    // Whole cells meet at every point of what they share, its corners too.
    if a.frac == 1.0
        && b.frac == 1.0
        && a.mask == ALL
        && b.mask == ALL
        && (0..8).any(|i| !bar.hold(st, std::array::from_fn(|d| interval::I::point(if i >> d & 1 == 1 { shared[d].hi } else { shared[d].lo }))))
    {
        return false;
    }
    let k = K as i64;
    let step = st.h / ((1i64 << depth) * k) as f64;
    let samples = |c: &Classified| -> Vec<([i64; 3], i64)> {
        let (lo, side) = lattice(c, depth);
        (0..k * k * k).filter(|i| c.mask >> i & 1 == 1).map(|i| [i % k, i / k % k, i / (k * k)]).map(|p| (std::array::from_fn(|x| lo[x] * k + p[x] * side), side)).collect()
    };
    let near = |x: &([i64; 3], i64), c: &Classified| {
        let (lo, side) = lattice(c, depth);
        (0..3).all(|d| x.0[d] <= (lo[d] + side) * k && lo[d] * k <= x.0[d] + x.1)
    };
    let (mut sa, mut sb) = (samples(a), samples(b));
    sa.retain(|x| near(x, b));
    sb.retain(|x| near(x, a));
    !sa.iter().any(|&(p, u)| {
        sb.iter().any(|&(q, v)| {
            let from: [i64; 3] = std::array::from_fn(|d| p[d].max(q[d]));
            let to: [i64; 3] = std::array::from_fn(|d| (p[d] + u).min(q[d] + v));
            (0..3).all(|d| from[d] <= to[d]) && !bar.hold(st, std::array::from_fn(|d| interval::I::new(st.lo[d] + step * from[d] as f64, st.lo[d] + step * to[d] as f64)))
        })
    })
}

/// Whether each side the holds part is held at their edge: from every face a cell's piece ends at strictly
/// inside the holds, the hold is followed (proven, step by step) to where it ends in the piece's material,
/// and there, on each axis, the traces the solve holds by must cover it. A field with no slope to read an
/// edge off (a square's middle through a sample's centre) has none, and its far side would be loose.
/// Err: a fix whose edge is missed, and its cell.
pub(in crate::solve) fn sides_held(st: &Study, cells: &Cells, held_parts: &[HeldPart]) -> Result<(), (usize, usize)> {
    if !cells.classified.iter().any(|c| c.resolved & SLAB != 0) {
        return Ok(());
    }
    let bar = barriers(st);
    let on = |ci: usize| &held_parts[held_parts.partition_point(|p| p.cell < ci)..held_parts.partition_point(|p| p.cell <= ci)];
    match (0..cells.classified.len()).into_par_iter().find_map_first(|ci| loose_side(st, &bar, cells, ci, &on).map(|fi| (fi, ci))) {
        Some(loose) => Err(loose),
        None => Ok(()),
    }
}

/// The fix of `sides_held`, of one cell.
fn loose_side<'a>(st: &Study, bar: &Barriers, cells: &Cells, ci: usize, on: &dyn Fn(usize) -> &'a [HeldPart]) -> Option<usize> {
    let c = &cells.classified[ci];
    let (ctr, size) = place(&st.grid, c);
    let whole = crate::cells::cell_box(ctr, size);
    if bar.fixes.iter().all(|f| eval_interval(f.1, st.ctx, whole, None).lo >= 0.0) || bar.hold(st, whole) {
        return None;
    }
    let step = size / K as f64;
    let lo: V3 = std::array::from_fn(|a| ctr[a] - 0.5 * size);
    let shape = c.tape.as_deref().unwrap_or(&st.s.shape);
    let inside = |p: [i64; 3]| p.iter().all(|v| (0..K as i64).contains(v)) && c.mask >> (p[0] + K as i64 * (p[1] + K as i64 * p[2])) & 1 == 1;
    // The axes each set of fixes holds: one set for a clamp, however many axes it holds.
    let mut sets: Vec<(Vec<&(usize, &Tape, u8)>, u8)> = Vec::new();
    for a in 0..st.ndof {
        let by: Vec<_> = bar.fixes.iter().filter(|f| f.2 >> a & 1 == 1).collect();
        match sets.iter_mut().find(|s| s.0.iter().map(|f| f.0).eq(by.iter().map(|f| f.0))) {
            Some(s) => s.1 |= 1 << a,
            None => sets.push((by, 1 << a)),
        }
    }
    let beside = std::cell::OnceCell::new();
    // Per axis, the holds' edge in the piece, and how much of it is traced.
    let mut sides = [(0.0, 0.0); 3];
    for k in (0..K * K * K).filter(|k| c.mask >> k & 1 == 1) {
        let p = [k % K, (k / K) % K, k / (K * K)].map(|v| v as i64);
        for (d, dir) in (0..3).flat_map(|d| [(d, 1i64), (d, -1)]) {
            let mut q = p;
            q[d] -= dir;
            let from = lo[d] + step * (p[d] + i64::from(dir < 0)) as f64;
            let face = std::array::from_fn(|a| {
                let at = lo[a] + step * p[a] as f64;
                if a == d { interval::I::point(from) } else { interval::I::new(at, at + step) }
            });
            if inside(q) || !bar.hold(st, face) {
                continue;
            }
            let mut run = 0;
            q = p;
            while inside(q) {
                (run, q[d]) = (run + 1, q[d] + dir);
            }
            let far = step * run as f64;
            let wall = !(0..K as i64).contains(&q[d]);
            let ray = |i: usize, t: f64| -> V3 {
                let (u, v) = ((d + 1) % 3, (d + 2) % 3);
                let mut x: V3 = std::array::from_fn(|a| lo[a] + step * p[a] as f64);
                x[u] += step * (0.25 + 0.5 * (i % 2) as f64);
                x[v] += step * (0.25 + 0.5 * (i / 2) as f64);
                x[d] = from + dir as f64 * t;
                x
            };
            for (by, axes) in &sets {
                let mut ends: Vec<f64> = Vec::new();
                for i in 0..4 {
                    let (mut t, mut on) = (0.0, far);
                    while on > EDGE * step && t < far {
                        let to = (t + on).min(far);
                        let (a, b) = (ray(i, t), ray(i, to));
                        let part = std::array::from_fn(|x| interval::I::new(a[x].min(b[x]), a[x].max(b[x])));
                        if by.iter().any(|f| eval_interval(f.1, st.ctx, part, None).hi < 0.0) {
                            t = to;
                        } else {
                            on *= 0.5;
                        }
                    }
                    let mut m = Vec::new();
                    crate::eval::eval_points(if wall { &st.s.shape } else { shape }, st.ctx, &[ray(i, t + 1e-3 * step)], &mut m);
                    if t < far && m[0] < 0.0 {
                        ends.push(t);
                    }
                }
                if ends.is_empty() {
                    continue;
                }
                let near = ends.iter().fold(f64::INFINITY, |a, b| a.min(*b)) - 0.1 * step;
                let past = ends.iter().fold(0.0f64, |a, b| a.max(*b)) + 0.1 * step;
                for a in (0..st.ndof).filter(|a| axes >> a & 1 == 1) {
                    let holds = |h: &&HeldPart| by.iter().any(|f| f.0 == h.fix);
                    let edge_at = |t: &crate::hold::Trace, x: f64| {
                        let at = dir as f64 * (x - from);
                        t.p[a][a] > 0.0 && t.n[d] * (dir as f64) < 0.0 && near <= at && at <= past
                    };
                    let mut traced: f64 = on(ci)
                        .iter()
                        .filter(holds)
                        .flat_map(|h| h.traces.iter().zip(&h.samples))
                        .filter(|(t, k)| {
                            let column = [*k % K, (*k / K) % K, *k / (K * K)];
                            edge_at(t, lo[d] + 0.5 * size * (t.xi[d] + 1.0)) && (0..3).all(|b| b == d || column[b] as i64 == p[b])
                        })
                        .map(|(t, _)| t.w * t.n[d].abs())
                        .sum();
                    // An edge on the cell's wall is traced by the cell on either side of it.
                    if wall && past > far {
                        let beside = beside.get_or_init(|| face_neighbours(&cells.classified, c, |i| cells.classified_at(st, i)).collect::<Vec<_>>());
                        for &n in beside {
                            let (ctr, size) = place(&st.grid, &cells.classified[n]);
                            for t in on(n).iter().filter(holds).flat_map(|h| &h.traces) {
                                let x = crate::occupancy::at_xi(ctr, size, t.xi);
                                let within = |b: usize| (0.0 - 1e-6..=1.0 + 1e-6).contains(&((x[b] - lo[b]) / step - p[b] as f64));
                                if edge_at(t, x[d]) && (0..3).all(|b| b == d || within(b)) {
                                    traced += t.w * t.n[d].abs();
                                }
                            }
                        }
                    }
                    let edge = 0.25 * step * step * ends.len() as f64;
                    (sides[a].0, sides[a].1) = (sides[a].0 + edge, sides[a].1 + traced.min(edge));
                }
            }
        }
    }
    let loose = (0..st.ndof).find(|&a| sides[a].1 < TRACED * sides[a].0)?;
    bar.fixes.iter().find(|f| f.2 >> loose & 1 == 1).map(|f| f.0)
}

/// Each cell's component of material its nodes join.
pub(in crate::solve) fn material_components(cells: &Cells) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..cells.node_idx.len() as u32).collect();
    let mut join = |a: u32, b: u32| {
        let (a, b) = (find(&mut parent, a), find(&mut parent, b));
        parent[b as usize] = a;
    };
    for nodes in &cells.cell_nodes {
        nodes[1..].iter().for_each(|&n| join(nodes[0], n));
    }
    for (n, masters) in &cells.hang {
        masters.iter().for_each(|m| join(*n, m.0));
    }
    cells.cell_nodes.iter().map(|nodes| find(&mut parent, nodes[0])).collect()
}

/// Parts the cells a slab was found to hold through (`SLAB`), their nodes apart but where the pieces meet outside the holds.
pub(in crate::solve) fn part_at_holds(st: &Study, cells: &mut Cells) {
    let bar = barriers(st);
    let found: Vec<Option<Vec<u64>>> = cells.classified.par_iter().map(|c| if c.resolved & SLAB == 0 { None } else { hold_pieces(st, &bar, c).filter(|p| p.len() > 1) }).collect();
    if found.iter().all(Option::is_none) {
        return;
    }
    let comp = material_components(cells);
    let (mut classified, mut material_comp, mut parted, mut at) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((c, masks), comp) in std::mem::take(&mut cells.classified).into_iter().zip(found).zip(comp) {
        at.push(classified.len());
        match masks {
            Some(masks) => {
                let occ = occupancies(st, &c);
                classified.extend(masks.iter().map(|&m| piece(st, &c, m, &occ)));
                parted.resize(classified.len(), true);
            }
            None => {
                classified.push(c);
                parted.push(false);
            }
        }
        material_comp.resize(classified.len(), comp);
    }
    // A taken sliver goes with the piece of its taker it meets.
    for (sl, by) in &mut cells.taken_pairs {
        (*sl, *by) = (at[*sl], at[*by]);
        while parted[*by]
            && meet_held(st, &bar, cells.depth, &classified[*sl], &classified[*by])
            && classified.get(*by + 1).is_some_and(|n| parted[*by + 1] && super::key(n) == super::key(&classified[*by]))
        {
            *by += 1;
        }
    }
    cells.counted = crate::memory::Cells::of(&classified, st.dims);
    (cells.classified, cells.material_comp, cells.parted) = (classified, material_comp, parted);
    let num = renumbered(st, &bar, cells, &vec![false; cells.classified.len()], &|_, _| false);
    (cells.cell_nodes, cells.node_idx, cells.hang) = (num.cell_nodes, num.node_idx, num.hang);
}

/// Whether cells `i` and `j`, one a piece the holds part, meet only inside them.
pub(in crate::solve) fn parted_from(st: &Study, bar: &Barriers, cells: &Cells, i: usize, j: usize) -> bool {
    let part = |i: usize| cells.parted.get(i).is_some_and(|p| *p);
    (part(i) || part(j)) && meet_held(st, bar, cells.depth, &cells.classified[i], &cells.classified[j])
}

/// Numbers the nodes afresh: none shared between the cells `blocked` tells apart (those with a
/// `barrier`), nor between a parted cell's piece and what it meets inside the holds alone.
pub(in crate::solve) fn renumbered(st: &Study, bar: &Barriers, cells: &Cells, barrier: &[bool], blocked: &(dyn Fn(usize, usize) -> bool + Sync)) -> Numbering {
    let apart = |i: usize, j: usize| blocked(i, j) || parted_from(st, bar, cells, i, j);
    number_with_barriers(&cells.classified, st.dims, cells.depth, &cells.taken_pairs, cells.taken_alone, Some((barrier, &apart)))
}
