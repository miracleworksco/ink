use super::{newton, surface_tolerance};
use crate::octree::{Cell, Grid, root_for};
use ink_core::V3;
use ink_core::eval::{Ctx, decided_names, eval_interval, names_on_paths};
use ink_core::tape::{BOTH, Tape};
use ink_core::v3::{add, cross, direction, norm, scale, sub, unit};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// (formed, unseen): a name on no path of any cell's simplified tape is proven to form none;
/// unseen is a sample's answer, not a bound.
pub fn surface_names(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> (Vec<u32>, Vec<(u32, usize, usize)>) {
    let ext = crate::query::max_extent(lo, hi);
    let h = ext / cells / FINER as f64;
    let (grid, top) = root_for(sub(lo, [h * FINER as f64; 3]), add(hi, [h * FINER as f64; 3]), h, 1);
    let found = Found { tol: surface_tolerance(ext), names: Mutex::new((HashMap::new(), HashSet::new())), later: Mutex::new(Vec::new()) };
    names_below(shape, ctx, &grid, top, &found);
    let mut later = std::mem::take(&mut *found.later.lock().unwrap());
    later.sort_by_key(|(c, _)| c.i);
    let (on, seen) = found.names.lock().unwrap().clone();
    let paths: Vec<Vec<u32>> = later.iter().map(|(_, sub)| names_on_paths(sub)).collect();
    let mut pick = vec![false; later.len()];
    let unseen_names: Vec<u32> = on.keys().filter(|t| !seen.contains(t)).copied().collect();
    for t in &unseen_names {
        let mine: Vec<usize> = (0..later.len()).filter(|&k| paths[k].contains(t)).collect();
        let m = mine.len().min(SOUGHT);
        (0..m).for_each(|k| pick[mine[k * mine.len() / m]] = true);
    }
    let sought: HashMap<u32, usize> = unseen_names.iter().map(|t| (*t, (0..later.len()).filter(|&k| pick[k] && paths[k].contains(t)).count())).collect();
    let later: Vec<_> = later.into_iter().zip(pick).filter_map(|(c, p)| p.then_some(c)).collect();
    later.par_iter().for_each(|(cell, sub)| cell.children().par_iter().for_each(|k| names_below(sub, ctx, &grid, *k, &found)));
    let (on, seen) = found.names.into_inner().unwrap();
    let sorted = |s: HashSet<u32>| {
        let mut v: Vec<u32> = s.into_iter().collect();
        v.sort_unstable();
        v
    };
    let mut unseen: Vec<(u32, usize, usize)> = on.into_iter().filter(|(t, _)| !seen.contains(t)).map(|(t, n)| (t, n, sought.get(&t).copied().unwrap_or(0))).collect();
    unseen.sort_unstable();
    (sorted(seen), unseen)
}

pub fn surface_names_over(
    shape: &Arc<Tape>,
    cells: f64,
    span: (f64, f64),
    names: &[u32],
    first: (Vec<u32>, Vec<(u32, usize, usize)>),
    mut at: impl FnMut(f64) -> Option<(Ctx, V3, V3)>,
    over: Option<(&Ctx, V3, V3)>,
) -> (Vec<u32>, Vec<(u32, usize, usize)>, usize) {
    let (mut formed, unseen) = first;
    let mut found: HashMap<u32, (usize, usize)> = unseen.into_iter().map(|(t, n, f)| (t, (n, f))).collect();
    let asked: Vec<u32> = names.iter().filter(|t| !formed.contains(t)).copied().collect();
    let mut can: HashSet<u32> = match over {
        Some((ctx, lo, hi)) => memo_names("names-over", shape, ctx, (lo, hi), cells, &asked, |c| names_over(shape, c, lo, hi, cells, &asked)),
        None => names_on_paths(shape).into_iter().collect(),
    };
    can.extend(found.keys());
    can.retain(|t| asked.contains(t));
    let mut looked = 1;
    let len = span.1 - span.0;
    let halvings = (1..MOMENTS.ilog2() + 1).flat_map(|d| (1..1u32 << d).step_by(2).map(move |k| k as f64 / (1u32 << d) as f64));
    for t in halvings.map(|f| span.0 + f * len) {
        if can.iter().all(|t| formed.contains(t)) {
            break;
        }
        let Some((ctx, lo, hi)) = at(t) else { continue };
        looked += 1;
        let (seen, unseen) = memo_names("surface-names", shape, &ctx, (lo, hi), cells, &[], |c| surface_names(shape, c, lo, hi, cells));
        formed.extend(seen.into_iter().filter(|t| !formed.contains(t)).collect::<Vec<_>>());
        for (t, n, f) in unseen {
            let e = found.entry(t).or_default();
            *e = (e.0.max(n), e.1.max(f));
        }
    }
    formed.sort_unstable();
    let mut unseen: Vec<(u32, usize, usize)> =
        can.into_iter().filter(|t| !formed.contains(t)).map(|t| (t, found.get(&t).map_or(0, |e| e.0), found.get(&t).map_or(0, |e| e.1))).collect();
    unseen.sort_unstable();
    (formed, unseen, looked)
}

const MOMENTS: u32 = 16;

fn memo_names<T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(
    query: &str,
    shape: &Arc<Tape>,
    ctx: &Ctx,
    region: (V3, V3),
    cells: f64,
    asked: &[u32],
    compute: impl FnOnce(&Ctx) -> T,
) -> T {
    let inputs = |fp: &mut ink_core::graph::Fingerprint| {
        asked.iter().for_each(|&t| _ = fp.word(t as u64));
        survey_inputs(shape, ctx, cells, true, fp)
    };
    crate::cache::memo_region(crate::code(), query, &[shape], ctx, region, inputs, compute)
}

fn names_over(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64, asked: &[u32]) -> HashSet<u32> {
    let h = crate::query::max_extent(lo, hi) / cells;
    let (grid, top) = root_for(sub(lo, [h; 3]), add(hi, [h; 3]), h, 1);
    let found = Mutex::new(HashSet::new());
    fn below(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, cell: Cell, asked: &[u32], found: &Mutex<HashSet<u32>>) {
        let mut ch = vec![BOTH; tape.len()];
        let r = eval_interval(tape, ctx, grid.cell_box(cell), Some(&mut ch));
        if r.none_inside() || r.all_inside() {
            return;
        }
        let sub = tape.narrowed(&ch);
        let names: Vec<u32> = names_on_paths(&sub).into_iter().filter(|t| asked.contains(t)).collect();
        {
            let mut f = found.lock().unwrap();
            if names.iter().all(|t| f.contains(t)) {
                return;
            }
            if cell.size <= 1 {
                f.extend(names);
                return;
            }
        }
        cell.children().par_iter().for_each(|k| below(&sub, ctx, grid, *k, asked, found));
    }
    below(shape, ctx, &grid, top, asked, &found);
    found.into_inner().unwrap()
}

const FINER: i64 = 8;
const SOUGHT: usize = 64;

struct Found {
    tol: f64,
    names: Mutex<(HashMap<u32, usize>, HashSet<u32>)>,
    later: Mutex<Vec<(Cell, Arc<Tape>)>>,
}

fn names_below(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, cell: Cell, found: &Found) {
    let mut ch = vec![BOTH; tape.len()];
    let r = eval_interval(tape, ctx, grid.cell_box(cell), Some(&mut ch));
    if r.none_inside() || r.all_inside() {
        return;
    }
    // Children's tapes are simplified from this one, so their paths are a subset of its own.
    let sub = tape.narrowed(&ch);
    let names = names_on_paths(&sub);
    {
        let mut f = found.names.lock().unwrap();
        if names.iter().all(|t| f.1.contains(t)) {
            return;
        }
        if cell.size == FINER {
            names.iter().for_each(|&t| *f.0.entry(t).or_default() += 1);
        }
    }
    if cell.size > FINER {
        cell.children().par_iter().for_each(|k| names_below(&sub, ctx, grid, *k, found));
    } else if !seen_in(&sub, ctx, grid, cell, &names, found) {
        if cell.size == FINER {
            found.later.lock().unwrap().push((cell, sub));
        } else if cell.size > 1 {
            cell.children().par_iter().for_each(|k| names_below(&sub, ctx, grid, *k, found));
        }
    }
}

fn seen_in(sub: &Tape, ctx: &Ctx, grid: &Grid, cell: Cell, names: &[u32], found: &Found) -> bool {
    let tol = found.tol;
    let (lo, hi) = grid.cell_bounds(cell);
    let h = hi[0] - lo[0];
    let starts: Vec<V3> = (0..27).map(|i| std::array::from_fn(|k| lo[k] + h * ((i / [1, 3, 9][k]) % 3) as f64 / 3.0 + h / 6.0)).collect();
    let e = 1e-3 * h;
    for (p, n) in onto(sub, ctx, starts, tol).into_iter().flatten() {
        if (0..3).any(|k| p[k] < lo[k] - 0.5 * h || p[k] > hi[k] + 0.5 * h) {
            continue;
        }
        // Surface only where the sign changes across it: a zero the field keeps one sign around is none.
        let Some(p) = ink_core::sign::crossing(sub, ctx, p, n, e, tol) else {
            continue;
        };
        let mut here = decided_names(sub, ctx, p, tol);
        here.retain(|t| !found.names.lock().unwrap().1.contains(t));
        if here.is_empty() {
            continue;
        }
        let u = unit(cross(n, if n[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
        let v = cross(n, u);
        let around: Vec<V3> = [u, v, scale(u, -1.0), scale(v, -1.0)].iter().map(|d| add(p, scale(*d, e))).collect();
        for q in onto(sub, ctx, around, tol) {
            match q {
                Some((q, _)) => {
                    let there = decided_names(sub, ctx, q, tol);
                    here.retain(|t| there.contains(t));
                }
                None => here.clear(),
            }
        }
        let mut f = found.names.lock().unwrap();
        f.1.extend(here);
        if names.iter().all(|t| f.1.contains(t)) {
            return true;
        }
    }
    false
}

fn onto(t: &Tape, ctx: &Ctx, mut pts: Vec<V3>, tol: f64) -> Vec<Option<(V3, V3)>> {
    let g = newton(t, ctx, &mut pts, tol, |_| {});
    pts.into_iter()
        .zip(g)
        .map(|(p, g)| {
            let n = direction([g[1], g[2], g[3]])?;
            ((g[0] / norm([g[1], g[2], g[3]])).abs() < tol).then_some((p, n))
        })
        .collect()
}

fn survey_inputs(shape: &Tape, ctx: &Ctx, cells: f64, names: bool, fp: &mut ink_core::graph::Fingerprint) {
    ink_core::tape::Names::of(&[shape], &ctx.project(&[shape])).raw(fp.f64(cells).word(names as u64));
}
