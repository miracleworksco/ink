//! Slivers and followed material that join what the mesh holds apart.

use crate::cells::{K, MAX_DEPTH, cell_box, in_cell, lattice, place, rounded, touching};
use crate::eval::Ctx;
use crate::occupancy::Classified;
use crate::slivers;
use crate::solve::classify::{LOST_FLOOR, key, material_in, pieces_in};
use crate::solve::study::Study;
use crate::tape::Tape;
use ink_core::{V3, v3};
use ink_kernel::mesh::find;
use rayon::prelude::*;

use super::Slivers;

pub(super) fn dropped_apart(
    st: &Study,
    classified: &[Classified],
    slivers: &Slivers,
    took: &[Classified],
    cell_nodes: &[[u32; 8]],
    hung_on: &[(u32, Vec<u32>)],
) -> (Option<(V3, String)>, Vec<V3>, Vec<Deferred>) {
    let Study { s, ctx, dims, ref grid, .. } = *st;
    let left: Vec<&Classified> = slivers.left.iter().filter(|sl| sl.moments.as_ref().is_some_and(|m| m[0] > 1e-12 * 8.0 * sl.coef)).collect();
    let mut taken: Vec<&Classified> = took.iter().collect();
    taken.sort_unstable_by_key(|sl| st.order(sl));
    sorted_apart(classified, (&left, &taken), dims, (cell_nodes, hung_on), &|c| place(grid, c), (&s.shape, ctx))
}

/// Slivers by `apart`: the first told joining pieces apart, else a point of material in each cell
/// whose boxes only suggest a join, and every piece of material in each `Deferred` cell. A deferred
/// cell whose material cannot all be given points is told as joining what its boxes span.
pub(super) fn sorted_apart(
    cells: &[Classified],
    (left, taken): (&[&Classified], &[&Classified]),
    dims: [i64; 3],
    (cell_nodes, hung_on): (&[[u32; 8]], &[(u32, Vec<u32>)]),
    place: &dyn Fn(&Classified) -> (V3, f64),
    (shape, ctx): (&Tape, &Ctx),
) -> (Option<(V3, String)>, Vec<V3>, Vec<Deferred>) {
    let of = |i: usize| left.get(i).copied().unwrap_or_else(|| taken[i - left.len()]);
    let (unsure, mut deferred) = match apart(cells, left, taken, dims, cell_nodes, hung_on) {
        Err((i, what)) => return (Some((rounded(place(of(i)).0), what)), Vec::new(), Vec::new()),
        Ok(sorted) => sorted,
    };
    let floor = |size: f64| size / K as f64 / LOST_FLOOR;
    let points = unsure
        .into_iter()
        .filter(|i| !deferred.iter().any(|d| d.0 == *i))
        .filter_map(|i| {
            let (ctr, size) = place(of(i));
            material_in(of(i).tape.as_deref().unwrap_or(shape), ctx, cell_box(ctr, size), floor(size))
        })
        .collect();
    // Slivers of one cell share its box: its material is followed once, told by the most places.
    deferred.sort_by_key(|&(i, places)| (key(of(i)), std::cmp::Reverse(places)));
    deferred.dedup_by_key(|d| key(of(d.0)));
    let mut followed = Vec::new();
    for (i, places) in deferred {
        let (ctr, size) = place(of(i));
        match pieces_in(of(i).tape.as_deref().unwrap_or(shape), ctx, cell_box(ctr, size), floor(size), PIECES) {
            Some(seeds) => followed.push(Deferred { at: rounded(ctr), places, seeds }),
            None => return (Some((rounded(ctr), joins_apart(places))), Vec::new(), Vec::new()),
        }
    }
    (None, points, followed)
}

/// The most parts a deferred cell is halved into to give each piece of its material a point.
pub(super) const PIECES: usize = 1 << 12;

/// A cell of slivers whose samples touch no kept cell's but whose boxes span `places` pieces the
/// mesh holds apart: told as joining them unless the material at every one of `seeds`, a point of
/// each piece of material in the cell, is followed and joins none apart.
pub(super) struct Deferred {
    pub(super) at: V3,
    pub(super) places: usize,
    pub(super) seeds: Vec<V3>,
}

pub(super) fn beside(c: &Classified) -> impl Iterator<Item = [i64; 3]> {
    let n = 1i64 << MAX_DEPTH;
    let (lo, side) = lattice(c, MAX_DEPTH);
    let [(x0, x1), (y0, y1), (z0, z1)] = lo.map(|v| ((v - 1).div_euclid(n), (v + side).div_euclid(n)));
    (z0..=z1).flat_map(move |z| (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| [x, y, z])))
}

pub(super) fn slivers_by_cell<'a>(slivers: impl Iterator<Item = &'a Classified>) -> std::collections::HashMap<[i64; 3], Vec<usize>> {
    let mut by_cell = std::collections::HashMap::<_, Vec<_>>::new();
    for (i, sl) in slivers.enumerate() {
        by_cell.entry(sl.idx).or_default().push(i);
    }
    by_cell
}

/// The first left or taken sliver joining pieces the mesh holds apart, by sample contact alone;
/// else those whose boxes suggest a join their samples cannot confirm (for the material walk),
/// and those whose boxes alone span pieces apart, with how many (`Deferred`).
pub(super) fn apart(
    cells: &[Classified],
    left: &[&Classified],
    taken: &[&Classified],
    dims: [i64; 3],
    cell_nodes: &[[u32; 8]],
    hung_on: &[(u32, Vec<u32>)],
) -> Result<(Vec<usize>, Vec<(usize, usize)>), (usize, String)> {
    let at = |idx: [i64; 3]| in_cell(cells, dims, idx);
    let all: Vec<&Classified> = left.iter().chain(taken).copied().collect();
    let by_cell = slivers_by_cell(all.iter().copied());
    let places = |held: &[&[u32]]| held_groups_apart(held, &[], cell_nodes, hung_on);
    let disjoint = |a: &[u32], b: &[u32]| !a.iter().any(|c| b.binary_search(c).is_ok());
    let (held, (own, after)): (Vec<Vec<u32>>, (Vec<usize>, Vec<Vec<usize>>)) = all
        .par_iter()
        .enumerate()
        .map(|(i, sl)| {
            let (mut held, mut after) = (Vec::new(), Vec::new());
            for g in beside(sl) {
                held.extend(at(g).filter(|&j| touching(*sl, &cells[j])).map(|j| j as u32));
                after.extend(by_cell.get(&g).into_iter().flatten().copied().filter(|&j| j > i && touching(*sl, all[j])));
            }
            let own = places(&[&held]);
            (held, (own, after))
        })
        .unzip();
    let mut first: Option<(usize, usize)> = None;
    let mut joins = |i: usize, places: usize| {
        if places > 1 && first.is_none_or(|f| i < f.0) {
            first = Some((i, places));
        }
    };
    let touches = || after.iter().enumerate().flat_map(|(i, js)| js.iter().map(move |&j| (i, j)));
    let mut run: Vec<u32> = (0..all.len() as u32).collect();
    for (i, j) in touches().filter(|&(i, j)| held[i].is_empty() && held[j].is_empty()) {
        let (a, b) = (find(&mut run, i as u32), find(&mut run, j as u32));
        run[a.max(b) as usize] = a.min(b);
    }
    let mut ends: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
    for (i, j) in touches() {
        match (held[i].is_empty(), held[j].is_empty()) {
            (false, false) if disjoint(&held[i], &held[j]) => joins(i, places(&[&held[i], &held[j]])),
            (true, false) => ends.entry(find(&mut run, i as u32)).or_default().extend(&held[j]),
            (false, true) => ends.entry(find(&mut run, j as u32)).or_default().extend(&held[i]),
            _ => {}
        }
    }
    // A run with no held end (a foil stopping a sample short of both tines) is sorted by the boxes it touches:
    // runs whose reach spans the pieces the mesh holds apart are followed (`tied`), not told.
    let boxes_touch = |a: &Classified, b: &Classified| -> bool {
        let ((la, sa), (lb, sb)) = (lattice(a, MAX_DEPTH), lattice(b, MAX_DEPTH));
        (0..3).all(|d| la[d] <= lb[d] + sb && lb[d] <= la[d] + sa)
    };
    let reach: Vec<Vec<u32>> = all
        .iter()
        .zip(&held)
        .map(|(sl, held)| {
            if !held.is_empty() {
                return Vec::new();
            }
            beside(sl).flat_map(|g| at(g).filter(|&j| boxes_touch(sl, &cells[j])).map(|j| j as u32)).collect()
        })
        .collect();
    let mut loose: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
    for i in 0..all.len() {
        if held[i].is_empty() {
            let root = find(&mut run, i as u32);
            if !ends.contains_key(&root) {
                loose.entry(root).or_default().extend(&reach[i]);
            }
        }
    }
    own.iter().enumerate().for_each(|(i, &p)| joins(i, p));
    for (&i, held) in ends.iter_mut() {
        held.sort_unstable();
        held.dedup();
        joins(i as usize, places(&[held]));
    }
    for held in loose.values_mut() {
        held.sort_unstable();
        held.dedup();
    }
    if let Some((i, places)) = first {
        return Err((i, joins_apart(places)));
    }
    let mut unsure = Vec::new();
    // A loose run's reach rests on box overlap alone; where that spans pieces the mesh holds apart,
    // its slivers are told so unless all the material in their cells is followed (`Deferred`).
    let mut deferred = Vec::new();
    for (i, held) in held.iter().enumerate() {
        if !held.is_empty() {
            continue;
        }
        let root = find(&mut run, i as u32);
        if let Some(reach) = loose.get(&root) {
            let places = places(&[reach]);
            if places > 1 {
                deferred.push((i, places));
            }
        }
    }
    let sides: Vec<[&[u32]; 2]> = (0..all.len())
        .map(|i| -> [&[u32]; 2] {
            if !held[i].is_empty() {
                return [&held[i], &[]];
            }
            let root = find(&mut run, i as u32);
            if let Some(end) = ends.get(&root) {
                if !reach[i].is_empty() && places(&[end, &reach[i]]) > 1 {
                    unsure.push(i);
                }
                [end, &reach[i]]
            } else {
                [&loose[&root], &[]]
            }
        })
        .collect();
    for (i, sl) in all.iter().enumerate().filter(|(i, _)| sides[*i].iter().any(|s| !s.is_empty())) {
        let [a, b] = sides[i];
        for j in beside(sl).flat_map(|g| by_cell.get(&g).into_iter().flatten().copied()).filter(|&j| j > i) {
            let [c, d] = sides[j];
            if !(c.is_empty() && d.is_empty())
                && boxes_touch(sl, all[j])
                && !after[i].contains(&j)
                && sides[i].iter().all(|left| sides[j].iter().all(|right| disjoint(left, right)))
                && places(&[a, b, c, d]) > 1
            {
                unsure.extend([i, j]);
            }
        }
    }
    unsure.sort_unstable();
    unsure.dedup();
    // A grid cell is skin only when every left sliver in it is held.
    if left.is_empty() {
        return Ok((unsure, deferred));
    }
    let mut grid_skin: std::collections::HashMap<[i64; 3], bool> = std::collections::HashMap::new();
    let mut found: Vec<([i64; 3], V3)> = Vec::new();
    for (i, sl) in left.iter().enumerate() {
        let entry = grid_skin.entry(sl.idx).or_insert_with(|| {
            found.push((sl.idx, [0.0; 3]));
            true
        });
        *entry &= !held[i].is_empty();
    }
    let seen = |i: [i64; 3]| !at(i).is_empty();
    // A grid cluster the fallback would tell as "places apart" is told so unless all the material in
    // its slivers' cells is followed (`Deferred`). Clusters joining no material the cells hold, or
    // running more than a tip's span beside, still report here.
    let told = slivers::joins_with(found, &seen, &|idx| grid_skin.get(&idx).copied().unwrap_or(true), |cluster, places| {
        let before = deferred.len();
        deferred.extend(left.iter().enumerate().filter(|(_, sl)| cluster.contains(&sl.idx)).map(|(i, _)| (i, places)));
        deferred.len() > before
    });
    if let Some((cell, _, what)) = told {
        return Err((left.iter().position(|sl| sl.idx == cell).expect("a sliver of the cell"), what));
    }
    Ok((unsure, deferred))
}

fn joins_apart(places: usize) -> String {
    format!("joins the material the cells hold in {places} places apart")
}

/// How far past half their distance through the material the mesh may join two cells, in the
/// smaller one's sides: a cell into a lens's body from its rim.
const REACH: f64 = 2.0;

const REACH_MOST: f64 = 4.0;

/// The first material the walk took that leads into kept cells the mesh holds apart near it: a foil
/// across a slot joins its faces, which the mesh joins only round the slot's root. A `Deferred`
/// cell any of whose material is not followed to all it joins is told as joining what it spans.
pub(super) fn tied(
    cells: &[Classified],
    dims: [i64; 3],
    (o, h): (V3, f64),
    (shape, local, ctx): (&std::sync::Arc<Tape>, Option<&crate::octree::Local>, &Ctx),
    (cell_nodes, hung_on): (&[[u32; 8]], &[(u32, Vec<u32>)]),
    (taken, apart, deferred): (&[V3], &[V3], &[Deferred]),
) -> Option<(V3, String)> {
    if taken.is_empty() && apart.is_empty() && deferred.is_empty() {
        return None;
    }
    let k = K as i64;
    let n = k << MAX_DEPTH;
    let unit = h / n as f64;
    let finest = h / f64::from(1u32 << MAX_DEPTH);
    let samples = |p: V3| -> Vec<[i64; 3]> {
        let at = |e: f64| -> [i64; 3] { std::array::from_fn(|a| ((p[a] - o[a]) / unit + e).floor() as i64) };
        let (lo, hi) = (at(-1e-6), at(1e-6));
        (0..8usize).filter(|m| (0..3).all(|a| m >> a & 1 == 0 || hi[a] != lo[a])).map(|m| std::array::from_fn(|a| if m >> a & 1 == 1 { hi[a] } else { lo[a] })).collect()
    };
    let cells_at = |q: [i64; 3]| -> Vec<(u32, bool)> {
        in_cell(cells, dims, q.map(|v| v.div_euclid(n)))
            .filter_map(|i| {
                let c = &cells[i];
                let (lo, side) = lattice(c, MAX_DEPTH);
                let rel: [i64; 3] = std::array::from_fn(|a| q[a] - k * lo[a]);
                rel.iter().all(|v| (0..k * side).contains(v)).then(|| {
                    let j = rel.map(|v| v / side);
                    (i as u32, c.mask >> (j[0] + k * j[1] + k * k * j[2]) & 1 == 1)
                })
            })
            .collect()
    };
    let seen = |p: V3| samples(p).into_iter().any(|q| cells_at(q).iter().any(|c| c.1));
    let held_by = |p: V3| -> Vec<u32> {
        let mut all: Vec<u32> = samples(p).into_iter().flat_map(&cells_at).filter(|c| c.1).map(|c| c.0).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let mut follow = slivers::Follow::new(shape, ctx, h / K as f64);
    if let Some(loc) = local {
        follow = follow.with_local(loc);
    }
    // First, before any material is followed by probes alone: a deferred cell's is all followed.
    if let Some(told) = follow_deferred(&mut follow, deferred, &seen) {
        return Some(told);
    }
    for &x in taken {
        follow.from(x, &seen);
    }
    // Where a kept cell's sample holds it, the cells have it: followed only where none does.
    for &x in apart.iter().filter(|x| !seen(**x)) {
        follow.from(x, &seen);
    }
    let led = follow.followed();
    if let Some(at) = led.short {
        return Some((rounded(at), "is more than can be followed to all it joins".into()));
    }
    let len = |s: &[u32; 2]| v3::norm(v3::sub(led.at[s[0] as usize], led.at[s[1] as usize]));
    let mut next: Vec<Vec<(u32, f64)>> = vec![Vec::new(); led.at.len()];
    for s in &led.steps {
        next[s[0] as usize].push((s[1], len(s)));
        next[s[1] as usize].push((s[0], len(s)));
    }
    let (mut far, mut nearest) = (vec![f64::INFINITY; led.at.len()], vec![u32::MAX; led.at.len()]);
    let mut queue = std::collections::BinaryHeap::new();
    for (i, _) in led.held.iter().enumerate().filter(|h| *h.1) {
        (far[i], nearest[i]) = (0.0, i as u32);
        queue.push(std::cmp::Reverse((0u64, i as u32)));
    }
    // Non-negative f64s order as their bits.
    while let Some(std::cmp::Reverse((d, i))) = queue.pop() {
        if f64::from_bits(d) > far[i as usize] {
            continue;
        }
        for &(j, l) in &next[i as usize] {
            let to = far[i as usize] + l;
            if to < far[j as usize] {
                (far[j as usize], nearest[j as usize]) = (to, nearest[i as usize]);
                queue.push(std::cmp::Reverse((to.to_bits(), j)));
            }
        }
    }
    let mut meets: Vec<(f64, u32, u32, u32)> = led
        .steps
        .iter()
        .filter(|s| nearest[s[0] as usize] != u32::MAX && nearest[s[1] as usize] != u32::MAX && nearest[s[0] as usize] != nearest[s[1] as usize])
        .map(|s| {
            let (a, b) = (nearest[s[0] as usize], nearest[s[1] as usize]);
            let at = if led.held[s[0] as usize] { s[1] } else { s[0] };
            (far[s[0] as usize] + len(s) + far[s[1] as usize], a.min(b), a.max(b), at)
        })
        .collect();
    meets.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2, x.3).cmp(&(y.1, y.2, y.3))));
    let mut asked: std::collections::HashSet<(Vec<u32>, Vec<u32>)> = std::collections::HashSet::new();
    let mut apart: std::collections::HashMap<Vec<u32>, bool> = std::collections::HashMap::new();
    for (l, a, b, at) in meets {
        let (pa, pb) = (led.at[a as usize], led.at[b as usize]);
        let (ha, hb) = (held_by(pa), held_by(pb));
        let mut both: Vec<_> = ha.iter().chain(&hb).copied().collect();
        both.sort_unstable();
        both.dedup();
        if !*apart.entry(both.clone()).or_insert_with(|| held_apart(&both, cell_nodes, hung_on) > 1) {
            continue;
        }
        let largest = |of: &[u32]| of.iter().map(|&c| lattice(&cells[c as usize], MAX_DEPTH).1 as f64 * finest).fold(0.0, f64::max);
        let side = largest(&ha).min(largest(&hb));
        let mid = v3::scale(v3::add(pa, pb), 0.5);
        let r = (0.5 * l + REACH * side).min(REACH_MOST * h);
        let grid_at = |p: f64, a: usize| ((p - o[a]) / h).floor() as i64;
        let (lo, hi): ([i64; 3], [i64; 3]) = (std::array::from_fn(|a| grid_at(mid[a] - r, a)), std::array::from_fn(|a| grid_at(mid[a] + r, a)));
        let within = |i: &usize| {
            let (c, side) = lattice(&cells[*i], MAX_DEPTH);
            let gap: f64 = (0..3)
                .map(|a| {
                    let (l, u) = (o[a] + c[a] as f64 * finest, o[a] + (c[a] + side) as f64 * finest);
                    (l - mid[a]).max(mid[a] - u).max(0.0).powi(2)
                })
                .sum();
            gap <= r * r
        };
        let round: Vec<u32> = (lo[2]..=hi[2])
            .flat_map(|z| (lo[1]..=hi[1]).flat_map(move |y| (lo[0]..=hi[0]).map(move |x| [x, y, z])))
            .flat_map(|g| in_cell(cells, dims, g).filter(within).map(|i| i as u32))
            .collect();
        if !asked.insert((both.clone(), round.clone())) {
            continue;
        }
        let places = held_apart_through(&both, &round, cell_nodes, hung_on);
        if places > 1 {
            return Some((rounded(led.at[at as usize]), format!("joins the material the cells hold in {places} places apart")));
        }
    }
    None
}

/// Follows each deferred cell's material from a point of every piece of it; the first cell given no
/// point, or any of whose walks stops short of all its material joins (air or held where a piece
/// was, the budget spent, an end not shown), is told as joining what its boxes span.
pub(super) fn follow_deferred(follow: &mut slivers::Follow, deferred: &[Deferred], seen: &dyn Fn(V3) -> bool) -> Option<(V3, String)> {
    for d in deferred {
        if d.seeds.is_empty() {
            return Some((d.at, joins_apart(d.places)));
        }
        for &x in &d.seeds {
            follow.start_at(x, seen);
        }
        if follow.short().is_some() {
            return Some((d.at, joins_apart(d.places)));
        }
    }
    None
}

pub(super) fn held_apart(cells: &[u32], cell_nodes: &[[u32; 8]], hung_on: &[(u32, Vec<u32>)]) -> usize {
    held_apart_through(cells, &[], cell_nodes, hung_on)
}

pub(super) fn held_apart_through(held: &[u32], through: &[u32], cell_nodes: &[[u32; 8]], hung_on: &[(u32, Vec<u32>)]) -> usize {
    held_groups_apart(&[held], through, cell_nodes, hung_on)
}

/// How many pieces the mesh holds `held` in, joined only through their own and `through`'s cells:
/// a node hanging on a coarser cell joins it only where that cell is one of them (one of them
/// holds all the node's masters). Its masters resolved on through the cells those hang on reach
/// far past it: a tine's node 0.25 mm from a slot's root hangs, through a 0.5 mm cell, on the
/// root's 1 mm face, whose corner is at the slot's mouth and joins it to the other tine's.
fn held_groups_apart(held: &[&[u32]], through: &[u32], cell_nodes: &[[u32; 8]], hung_on: &[(u32, Vec<u32>)]) -> usize {
    let count: usize = held.iter().map(|group| group.len()).sum();
    if count < 2 {
        return count;
    }
    let held_cells = || held.iter().flat_map(|group| group.iter().copied());
    let cells = || held_cells().chain(through.iter().copied());
    let mut nodes: Vec<u32> = cells().flat_map(|c| cell_nodes[c as usize]).collect();
    nodes.sort_unstable();
    nodes.dedup();
    let slot = |n: u32| nodes.binary_search(&n).expect("a node of the cells") as u32;
    let mut parent: Vec<u32> = (0..nodes.len() as u32).collect();
    let mut join = |a: u32, b: u32| {
        let (ra, rb) = (find(&mut parent, slot(a)), find(&mut parent, slot(b)));
        parent[ra as usize] = rb;
    };
    for c in cells() {
        let of = cell_nodes[c as usize];
        of[1..].iter().for_each(|&m| join(of[0], m));
    }
    let mut holding: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    cells().for_each(|c| cell_nodes[c as usize].iter().for_each(|&n| holding.entry(n).or_default().push(c)));
    for &n in &nodes {
        let Ok(i) = hung_on.binary_search_by_key(&n, |h| h.0) else { continue };
        let on = &hung_on[i].1;
        if holding.get(&on[0]).is_some_and(|by| by.iter().any(|&c| on.iter().all(|m| cell_nodes[c as usize].contains(m)))) {
            join(n, on[0]);
        }
    }
    let pieces: std::collections::HashSet<u32> = held_cells().map(|c| find(&mut parent, slot(cell_nodes[c as usize][0]))).collect();
    pieces.len()
}
