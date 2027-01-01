use super::analysis::Mesh;
use super::brick::{B, Brick, N, brick, cell_of, padded_box};
use super::contour::{quads, split_quads, split_saddles};
use super::flat::{Blocks, Even, FLAT_MOST, Flat, disc, flat, open, regions, rim, rim_cell};
use super::proof::{CROSSED, FOUND, PROVEN, SEAM};
use super::report::{BRICK_TRIANGLES, Limit, MAX_REGIONS, Ran, Regions, Unresolved};
use super::search::{finest_length, search};
use super::solid::{Solid, untangle};
use crate::octree::{Cell, Grid, Local, root_for};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::hash::MixHash;
use ink_core::interval::I;
use ink_core::tape::{Pass, Tape};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Each cell holding patches: its first patch's place among the owners, and how many it holds.
pub(super) type Cells = HashMap<[i64; 3], (u32, u8), MixHash>;
pub(super) type CellSet = HashSet<[i64; 3], MixHash>;

pub fn mesh(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Mesh {
    sample(tape, ctx, lo, hi, h, None, 0.0, None, false).unwrap().0
}

pub fn mesh_in_time(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Option<Mesh> {
    sample(tape, ctx, lo, hi, h, None, 0.0, None, true).map(|m| m.0)
}

pub fn mesh_checked(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64, limit: Limit, within: f64) -> Option<(Mesh, Unresolved)> {
    mesh_whole(tape, ctx, lo, hi, h, limit, within, Some(&|_| true))
}

pub fn mesh_whole(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64, limit: Limit, within: f64, even: Option<&Even<'_>>) -> Option<(Mesh, Unresolved)> {
    sample(tape, ctx, lo, hi, h, Some(limit), within, even.filter(|_| within > 0.0), false).map(|(m, u, _)| (m, u))
}

/// As `mesh_whole`, also returning the warmed `Local` octree (block size `8 * h`, seeded with
/// every brick's already-narrowed tape) so callers can reuse it for simplification, paint, and
/// deviation without re-narrowing the field from scratch.
#[allow(clippy::too_many_arguments)]
pub fn mesh_whole_with_local<'a>(
    tape: &'a Arc<Tape>,
    ctx: &'a Ctx,
    lo: V3,
    hi: V3,
    h: f64,
    limit: Limit,
    within: f64,
    even: Option<&Even<'_>>,
) -> Option<(Mesh, Unresolved, Local<'a>)> {
    sample(tape, ctx, lo, hi, h, Some(limit), within, even.filter(|_| within > 0.0), false)
}

enum Found {
    Brick(Brick),
    Flat(Vec<Flat>),
}

#[derive(Clone, Copy)]
enum Part {
    All,
    Rim(Cell, usize, (i64, i64), [bool; 2]),
    Plain,
}

fn descend(
    tape: &Arc<Tape>,
    ctx: &Ctx,
    grid: &Grid,
    cell: Cell,
    part: Part,
    go: &(dyn Fn() -> bool + Sync),
    leaf: &(dyn Fn(&Arc<Tape>, Cell, Option<(Cell, usize)>) -> Option<Brick> + Sync),
    flat: &(dyn Fn(&Arc<Tape>, Cell) -> Option<Vec<Flat>> + Sync),
) -> Vec<Found> {
    if !grid.meets(cell) || !go() {
        return Vec::new();
    }
    if let Part::Rim(q, a, (lo, hi), open) = part
        && !rim(cell, q, a, open)
        && !(cell.i[a] < hi && lo < cell.i[a] + cell.size)
    {
        return Vec::new();
    }
    let b = padded_box(grid, cell);
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    let r = eval_interval(tape, ctx, b, Some(&mut ch));
    if r.clear_of_surface() || r.all_inside() {
        return Vec::new();
    }
    let sub = if ch.iter().any(|&c| c != ink_core::tape::BOTH) { Arc::new(tape.simplify(&ch)) } else { tape.clone() };
    if let Part::All = part
        && cell.size <= FLAT_MOST
        && let Some(f) = flat(&sub, cell)
    {
        return vec![Found::Flat(f)];
    }
    if cell.size <= B {
        let within = match part {
            Part::Rim(q, a, _, _) => Some((q, a)),
            _ => None,
        };
        return leaf(&sub, cell, within).map(Found::Brick).into_iter().collect();
    }
    let parts: Vec<Vec<Found>> = cell.children().par_iter().map(|k| descend(&sub, ctx, grid, *k, part, go, leaf, flat)).collect();
    parts.into_iter().flatten().collect()
}

fn sample<'a>(
    tape: &'a Arc<Tape>,
    ctx: &'a Ctx,
    lo: V3,
    hi: V3,
    h: f64,
    check: Option<Limit>,
    within: f64,
    even: Option<&Even<'_>>,
    timed: bool,
) -> Option<(Mesh, Unresolved, Local<'a>)> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let pad = [lo[0] - h, lo[1] - h, lo[2] - h];
    let (grid, root) = root_for(pad, [hi[0] + h, hi[1] + h, hi[2] + h], h, B);
    let local = Local::new(tape, ctx, grid.origin, B as f64 * h).with_bounds([hi[0] + h, hi[1] + h, hi[2] + h]);
    let (reached, most, ran) = (
        AtomicUsize::new(0),
        check.map_or(usize::MAX, |l| l.bricks.saturating_mul(N * N * N)),
        Ran { unsought: check.is_some_and(|l| l.search == Limit::UNSOUGHT), ..Default::default() },
    );
    let go = || reached.load(Relaxed) <= most && !(timed && crate::stop::reached());
    let leaf = |t: &Arc<Tape>, c: Cell, _: Option<(Cell, usize)>| {
        if c.size == B {
            let k = c.i.map(|x| x.div_euclid(B));
            let dom = padded_box(&grid, c);
            if local.domain_covers_block(0, k, &dom) {
                local.seed_block(0, k, t.clone());
            }
        }
        brick(t, tape, ctx, &grid, c, None, (&reached, most), check.is_some().then_some(&ran), true)
    };
    let whole = |t: &Arc<Tape>, c: Cell| {
        if c.size == B {
            let k = c.i.map(|x| x.div_euclid(B));
            let dom = padded_box(&grid, c);
            if local.domain_covers_block(0, k, &dom) {
                local.seed_block(0, k, t.clone());
            }
        }
        even.and_then(|e| flat(t, &local, ctx, &grid, c, within, e, &ran))
    };
    let none = |_: &Arc<Tape>, _: Cell| None;
    // Each brick's tape holds half a cell round it: `qef` may place a vertex that far out of its cell.
    let (mut bricks, mut flats): (Vec<Brick>, Vec<Flat>) = (Vec::new(), Vec::new());
    for f in descend(tape, ctx, &grid, root, Part::All, &go, &leaf, &whole) {
        match f {
            Found::Brick(b) => bricks.push(b),
            Found::Flat(f) => flats.extend(f),
        }
    }
    if !go() {
        return None;
    }
    let mut blocks = Blocks::new(&flats);
    let slopes = regions(&flats, &mut blocks, h, within);
    {
        let (blocks, flats) = (&blocks, &flats);
        let rim_leaf = |t: &Arc<Tape>, c: Cell, q: Option<(Cell, usize)>| {
            let (q, a) = q?;
            let slabs = &blocks.at[&(q.i, q.size)];
            let plain = |n: [i64; 3]| slabs.iter().any(|&k| flats[k as usize].plain && (flats[k as usize].lo..flats[k as usize].hi).contains(&n[a]));
            let open = open(&grid, flats, slabs, q);
            let meshed = |n: [i64; 3]| plain(n) || rim_cell(flats, blocks, q, a, open, n);
            brick(t, tape, ctx, &grid, c, Some(&meshed), (&reached, most), check.is_some().then_some(&ran), true)
        };
        let mut firsts: Vec<u32> = blocks.at.values().map(|k| k[0]).collect();
        firsts.sort_unstable();
        let rims: Vec<Vec<Found>> = firsts
            .par_iter()
            .map(|&k| {
                let f = &flats[k as usize];
                let slabs = blocks.block(f.cell.i).iter().map(|&j| &flats[j as usize]).filter(|g| g.plain);
                let heights = slabs.fold((i64::MAX, i64::MIN), |(lo, hi), g| (lo.min(g.lo), hi.max(g.hi)));
                let open = open(&grid, flats, &blocks.at[&(f.cell.i, f.cell.size)], f.cell);
                descend(&f.tape, ctx, &grid, f.cell, Part::Rim(f.cell, f.axis, heights, open), &go, &rim_leaf, &none)
            })
            .collect();
        bricks.extend(rims.into_iter().flatten().filter_map(|f| if let Found::Brick(b) = f { Some(b) } else { None }));
    }
    if !go() {
        return None;
    }
    let stopped = || timed && crate::stop::reached();
    let (mut cells, mut owners, mut verts, mut cell_of_vert, mut safe, mut quads_of, mut tris, stray, whole_regions);
    loop {
        let total: usize = bricks.iter().map(|b| b.patches.len()).sum();
        cells = Cells::with_capacity_and_hasher(total, MixHash::default());
        owners = Vec::with_capacity(total);
        verts = Vec::with_capacity(total);
        cell_of_vert = Vec::with_capacity(total);
        safe = Vec::with_capacity(total);
        for b in &bricks {
            for &(c, mask, p, q) in &b.patches {
                safe.push(q);
                let e = cells.entry(c).or_insert((owners.len() as u32, 0u8));
                e.1 += 1;
                owners.push((mask, verts.len() as u32));
                verts.push(p);
                cell_of_vert.push(c);
            }
        }
        if stopped() {
            return None;
        }
        let (blocks_, flats_) = (&blocks, &flats);
        let region_of = |c: [i64; 3]| if flats_.is_empty() { None } else { blocks_.region(flats_, c) };
        let made: Vec<(Vec<[u32; 4]>, Vec<(u32, [u32; 2])>)> =
            bricks.par_iter().map(|b| if stopped() { Default::default() } else { quads(b, &cells, &owners, &region_of) }).collect();
        let mut rims: Vec<Vec<[u32; 2]>> = vec![Vec::new(); slopes.len()];
        quads_of = Vec::with_capacity(made.iter().map(|m| m.0.len()).sum());
        for (q, r) in made {
            quads_of.extend(q);
            for (k, e) in r {
                rims[k as usize].push(e);
            }
        }
        let live: Vec<bool> = (0..slopes.len()).map(|r| blocks.region.contains(&Some(r as u32))).collect();
        let drawn: Vec<Option<(Vec<[u32; 3]>, f64)>> = (0..slopes.len())
            .into_par_iter()
            .map(|r| if live[r] { disc(&flats, &blocks, slopes[r], tape, ctx, &verts, &cell_of_vert, &rims[r], h, within, &ran) } else { Some((Vec::new(), 0.0)) })
            .collect();
        let mut failed: std::collections::BTreeSet<u32>;
        if drawn.iter().all(Option::is_some) {
            let mut stray_now = drawn.iter().flatten().fold(0.0f64, |m, d| m.max(d.1));
            let region_tris: Vec<Vec<[u32; 3]>> = drawn.into_iter().map(|d| d.map_or(Vec::new(), |d| d.0)).collect();
            let fans = split_saddles(&bricks, &cells, &owners, &cell_of_vert, &mut verts, &mut quads_of);
            tris = split_quads(&local, &verts, &cell_of_vert, quads_of, h, &stopped)?;
            tris.extend(fans);
            let has_discs = region_tris.iter().any(|t| !t.is_empty());
            for rt in &region_tris {
                tris.extend_from_slice(rt);
            }
            let before = has_discs.then(|| verts.clone());
            untangle(&mut verts, &safe, &tris, h);
            if stopped() {
                return None;
            }
            let mut moved_failed: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
            if let Some(before) = &before {
                for (r, rt) in region_tris.iter().enumerate() {
                    if rt.is_empty() || !rt.iter().any(|t| t.iter().any(|&v| verts[v as usize] != before[v as usize])) {
                        continue;
                    }
                    match super::flat::certify_disc(&flats, &blocks, slopes[r], tape, ctx, &verts, &cell_of_vert, rt, h, within, &ran) {
                        Some(s) => stray_now = stray_now.max(s),
                        None => {
                            moved_failed.insert(r as u32);
                        }
                    }
                }
            }
            if moved_failed.is_empty() {
                stray = stray_now;
                whole_regions = live.iter().filter(|l| **l).count();
                break;
            }
            failed = moved_failed;
        } else {
            failed = (0..slopes.len() as u32).filter(|&r| drawn[r as usize].is_none()).collect();
        }
        let mut gone: Vec<([i64; 3], i64)> = Vec::new();
        loop {
            let more: Vec<u32> = (0..flats.len())
                .filter(|&k| blocks.region[k].is_some_and(|r| failed.contains(&r)))
                .flat_map(|k| blocks.at[&(flats[k].cell.i, flats[k].cell.size)].iter().filter_map(|&j| blocks.region[j as usize]).collect::<Vec<_>>())
                .filter(|r| !failed.contains(r))
                .collect();
            if more.is_empty() {
                break;
            }
            failed.extend(more);
        }
        for k in 0..flats.len() {
            if blocks.region[k].is_some_and(|r| failed.contains(&r)) {
                blocks.region[k] = None;
                gone.push((flats[k].cell.i, flats[k].cell.size));
            }
        }
        gone.sort_unstable();
        gone.dedup();
        let held = |b: &Brick, (i, size): ([i64; 3], i64)| (0..3).all(|k| b.i0[k] >= i[k] && b.i0[k] < i[k] + size);
        bricks.retain(|b| !gone.iter().any(|&g| held(b, g)));
        for &(i, size) in &gone {
            let f = &flats[blocks.at[&(i, size)][0] as usize];
            bricks.extend(descend(&f.tape, ctx, &grid, f.cell, Part::Plain, &go, &leaf, &none).into_iter().filter_map(|f| if let Found::Brick(b) = f { Some(b) } else { None }));
        }
        if !go() {
            return None;
        }
    }
    ran.points.fetch_add(local.work() + local.blocks_work(), Relaxed);
    let unresolved = match check {
        Some(_) if ran.unsought => Unresolved {
            cost: reached.load(Relaxed) as f64 * BRICK_TRIANGLES / (N * N * N) as f64,
            read: ran.boxes.load(Relaxed),
            sampled: ran.points.load(Relaxed),
            whole: whole_regions,
            whole_within: stray,
            unsought: true,
            ..Default::default()
        },
        Some(limit) => {
            let mut failing: CellSet = bricks.iter().flat_map(|b| b.open.iter().filter(|o| o.1 & CROSSED != 0).map(move |o| cell_of(b.i0, o.0))).collect();
            // A real sheet with an undecided drawing sample cannot vouch for
            // neighbouring search boxes. Include both sides of grid boundaries.
            for p in bricks.iter().flat_map(|b| &b.zeros) {
                let c: [i64; 3] = std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64);
                failing.extend((0..27).map(|q| [c[0] + q % 3 - 1, c[1] + q / 3 % 3 - 1, c[2] + q / 9 - 1]));
            }
            let mut untried_cells: HashMap<[i64; 3], (usize, u16), MixHash> =
                bricks.iter().enumerate().flat_map(|(bi, b)| b.untried.iter().map(move |&(k, _)| (cell_of(b.i0, k), (bi, k)))).collect();
            let (found, searched, samples, spacing) = search(&mut bricks, tape, ctx, &grid, limit.search, finest_length(lo, hi), &cells, &mut failing, &mut untried_cells, &ran);
            let mut regions = Regions::default();
            let around = |c: [i64; 3]| (0..27).filter(|&q| q != 13).map(move |q| [c[0] + q % 3 - 1, c[1] + q / 3 % 3 - 1, c[2] + q / 9 - 1]);
            let (near_lo, near_hi) = flats.iter().filter(|f| !f.plain).fold(([i64::MAX; 3], [i64::MIN; 3]), |(lo, hi), f| {
                (std::array::from_fn(|k| lo[k].min(f.cell.i[k] - 1)), std::array::from_fn(|k| hi[k].max(f.cell.i[k] + f.cell.size)))
            });
            let near = |c: &[i64; 3]| (0..3).all(|k| near_lo[k] <= c[k] && c[k] <= near_hi[k]);
            let whole_beside: Vec<[i64; 3]> = if near_lo[0] <= near_hi[0] && near_lo[1] <= near_hi[1] && near_lo[2] <= near_hi[2] {
                let mut wb: Vec<[i64; 3]> =
                    found.par_iter().map(|f| f.0).filter(|c| near(c)).flat_map_iter(around).filter(|n| !cells.contains_key(n) && blocks.region(&flats, *n).is_some()).collect();
                let wb_bricks: Vec<[i64; 3]> = bricks
                    .par_iter()
                    .flat_map_iter(|b| {
                        let open = b.open.iter().filter(|o| o.1 & (PROVEN | FOUND) == 0).map(|o| cell_of(b.i0, o.0));
                        let untried = b.untried.iter().map(|u| cell_of(b.i0, u.0));
                        let zeros = b.zeros.iter().map(|p| std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64));
                        open.chain(untried).chain(zeros).filter(near).flat_map(around).filter(|n| !cells.contains_key(n) && blocks.region(&flats, *n).is_some())
                    })
                    .collect();
                wb.extend(wb_bricks);
                wb.par_sort_unstable();
                wb.dedup();
                wb
            } else {
                Vec::new()
            };
            let crossed_whole: CellSet = whole_beside
                .par_iter()
                .filter(|&&n| {
                    let f = &flats[blocks.of(&flats, n).unwrap() as usize];
                    let at: Vec<V3> = (0..8).map(|k| grid.pos([n[0] + (k & 1), n[1] + (k >> 1 & 1), n[2] + (k >> 2 & 1)])).collect();
                    let v: Vec<I> = at.iter().map(|p| eval_interval(&f.tape, ctx, p.map(I::point), None)).collect();
                    ran.boxes.fetch_add(at.len() * f.tape.work(Pass::Box), Relaxed);
                    v.iter().any(|r| r.all_inside()) && v.iter().any(|r| r.none_inside())
                })
                .copied()
                .collect();
            let beside = |c: [i64; 3]| around(c).any(|n| cells.contains_key(&n) || crossed_whole.contains(&n));
            let cost = (reached.load(Relaxed) as f64 + samples) * BRICK_TRIANGLES / (N * N * N) as f64;
            let mut u = Unresolved {
                searched,
                cost,
                read: ran.boxes.load(Relaxed),
                sampled: ran.points.load(Relaxed),
                tapes: ran.tapes.load(Relaxed),
                whole: whole_regions,
                whole_within: stray,
                ..Default::default()
            };
            let solid = if found.is_empty() {
                None
            } else {
                let query_pts: Vec<V3> = found.iter().map(|f| f.1).collect();
                Solid::new_for_queries(&verts, &tris, 4.0 * h, &query_pts, within)
            };
            let found_near: Vec<bool> = found.par_iter().map(|&(c, _, _, _)| beside(c)).collect();
            let mut far = None;
            for (&(c, p, material, across), near) in found.iter().zip(found_near) {
                u.cells += 1;
                u.beside += near as usize;
                u.at = u.at.or(Some(p));
                if solid.as_ref().is_some_and(|m| m.inside(&verts, &tris, p) == Some(material) || m.near(&verts, &tris, p, within)) {
                    u.undecided += 1;
                    u.away += !near as usize;
                    u.thinner_than = u.thinner_than.max(2.0 * h);
                    regions.add(&grid, c, |r| {
                        r.undecided += 1;
                        r.beside += near as usize;
                        r.thinner_than = r.thinner_than.max(2.0 * h);
                        r.searched = r.searched.max(h);
                        if r.cells == 1 {
                            r.at = p;
                        }
                    });
                    continue;
                }
                if material {
                    u.material += 1;
                    if across > 0.0 {
                        u.thinnest = if u.thinnest == 0.0 { across } else { u.thinnest.min(across) };
                    }
                }
                far = far.or((!near).then_some(p));
                regions.add(&grid, c, |r| {
                    (r.material, r.gaps) = (r.material + material as usize, r.gaps + !material as usize);
                    r.beside += near as usize;
                    if material && across > 0.0 {
                        r.thinnest = if r.thinnest == 0.0 { across } else { r.thinnest.min(across) };
                    }
                    if !r.found {
                        (r.at, r.found) = (p, true);
                    }
                });
            }
            let open_items: Vec<(usize, usize, u16, u8, [i64; 3], bool)> = bricks
                .par_iter()
                .enumerate()
                .flat_map_iter(|(bi, b)| {
                    b.open.iter().enumerate().filter(|o| o.1.1 & (PROVEN | FOUND) == 0).map(move |(oi, &(k, state))| {
                        let c = cell_of(b.i0, k);
                        (bi, oi, k, state, c, beside(c))
                    })
                })
                .collect();
            for (bi, oi, k, state, c, near) in open_items {
                let b = &bricks[bi];
                u.cells += 1;
                u.undecided += 1;
                u.beside += near as usize;
                u.away += !near as usize;
                u.seams += (state & SEAM != 0) as usize;
                let centre = grid.pos(c).map(|x| x + 0.5 * h);
                u.at = u.at.or(Some(centre));
                far = far.or((!near).then_some(centre));
                let s = spacing.get(&(bi as u32, k)).copied().unwrap_or(h);
                let thinner = match state & CROSSED != 0 {
                    true => b.thin[oi],
                    false => 3f64.sqrt() * s,
                };
                u.thinner_than = u.thinner_than.max(thinner);
                regions.add(&grid, c, |r| {
                    r.undecided += 1;
                    r.thinner_than = r.thinner_than.max(thinner);
                    r.seams += (state & SEAM != 0) as usize;
                    r.beside += near as usize;
                    r.searched = r.searched.max(s);
                    if r.cells == 1 {
                        r.at = centre;
                    }
                });
            }
            for p in bricks.iter().flat_map(|b| &b.zeros) {
                let c: [i64; 3] = std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64);
                let near = beside(c);
                u.cells += 1;
                u.undecided += 1;
                u.thinner_than = u.thinner_than.max(2.0 * h);
                u.beside += near as usize;
                u.away += !near as usize;
                u.at = u.at.or(Some(*p));
                far = far.or((!near).then_some(*p));
                regions.add(&grid, c, |r| {
                    r.undecided += 1;
                    r.thinner_than = r.thinner_than.max(2.0 * h);
                    r.beside += near as usize;
                    if r.cells == 1 {
                        r.at = *p;
                    }
                });
            }
            let untried_items: Vec<([i64; 3], bool)> = bricks
                .par_iter()
                .flat_map_iter(|b| {
                    b.untried.iter().map(move |&(k, _)| {
                        let c = cell_of(b.i0, k);
                        (c, beside(c))
                    })
                })
                .collect();
            for (c, near) in untried_items {
                (u.cells, u.untried, u.beside, u.away) = (u.cells + 1, u.untried + 1, u.beside + near as usize, u.away + !near as usize);
                u.thinner_than = u.thinner_than.max(2.0 * h);
                regions.add(&grid, c, |r| {
                    (r.untried, r.beside) = (r.untried + 1, r.beside + near as usize);
                    r.thinner_than = r.thinner_than.max(2.0 * h);
                });
            }
            u.at = far.or(u.at);
            u.regions = regions.merged(MAX_REGIONS);
            u
        }
        None => Default::default(),
    };
    Some((Mesh { verts, tris }, unresolved, local))
}
