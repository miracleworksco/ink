//! The settled cells as the cache keeps them, for the solve or setup that next asks for the same
//! cells to start from: sampling them is most of a large model's setup. Every number is kept as its
//! bits, and a cut cell's field (not stored) is narrowed again as the descent and the split narrowed
//! it, so the cells read back are the cells settled, to the bit. Nothing here is of a solve or of
//! the loads: an entry says where the material is, never what it carries.

use crate::cells::MAX_DEPTH;
use crate::gaps::Gap;
use crate::laminate::Laminate;
use crate::memory;
use crate::occupancy::Classified;
use crate::packed::vec as bits;
use crate::tape::Tape;
use ink_core::V3;
use ink_kernel::cache;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::classify::{child_tape, leaf_tapes};
use super::super::study::Study;
use super::{Cells, Slivers, Unresolved};

const KIND: &str = "cells";
const BATCHES: &str = "cell-batches";

/// A cell's grid cell, level and place in it (`classify::key`), level and place as one array.
type At = ([i64; 3], [u16; 4]);

fn at_of(c: &Classified) -> At {
    (c.idx, [u16::from(c.level), c.sub[0], c.sub[1], c.sub[2]])
}

fn at_from((idx, [level, x, y, z]): At) -> Option<([i64; 3], u8, [u16; 3])> {
    Some((idx, u8::try_from(level).ok()?, [x, y, z]))
}

/// A point and what is said of it, the point as its bits.
type Said = Option<([u64; 3], String)>;

fn said(v: &Option<(V3, String)>) -> Said {
    v.as_ref().map(|(p, what)| (p.map(f64::to_bits), what.clone()))
}

fn said_back(v: Said) -> Option<(V3, String)> {
    v.map(|(p, what)| (p.map(f64::from_bits), what))
}

/// A count, a point and a size (0 where it has none), as bits.
type Counted = Option<(u64, [u64; 4])>;

fn counted(n: usize, at: V3, size: f64) -> (u64, [u64; 4]) {
    (n as u64, [at[0], at[1], at[2], size].map(f64::to_bits))
}

fn counted_back((n, v): (u64, [u64; 4])) -> (usize, V3, f64) {
    let [x, y, z, size] = v.map(f64::from_bits);
    (n as usize, [x, y, z], size)
}

/// Cells by column; the few with moments, a thinnest measure or a laminate listed by index.
#[derive(Serialize, Deserialize)]
struct Columns {
    #[serde(with = "bits")]
    idx: Vec<[i64; 3]>,
    /// frac, coef, nu.
    #[serde(with = "bits")]
    values: Vec<[f64; 3]>,
    /// mask, partial.
    #[serde(with = "bits")]
    masks: Vec<[u64; 2]>,
    /// thin, resolved, level, unconfirmed material, a field of its own.
    #[serde(with = "bits")]
    flags: Vec<[u8; 5]>,
    #[serde(with = "bits")]
    sub: Vec<[u16; 3]>,
    #[serde(with = "bits")]
    moments: Vec<(u32, [f64; 27])>,
    #[serde(with = "bits")]
    thinnest: Vec<(u32, f64)>,
    /// n, whether d and d, fa, a, b, whether yields and yields.
    #[serde(with = "bits")]
    lam: Vec<(u32, [f64; 13])>,
    /// The samples a gap parts: the cell, its sample and the other's; and the other cell.
    #[serde(with = "bits")]
    apart: Vec<([u32; 3], At)>,
    /// The gaps no cells part: the cell, how wide and where.
    #[serde(with = "bits")]
    bridge: Vec<(u32, [f64; 4])>,
}

impl Columns {
    fn of(cells: &[Classified]) -> Columns {
        let at = |i: usize| u32::try_from(i).expect("cells fit u32");
        let flag = |b: bool| f64::from(u8::from(b));
        let lam = |l: &Laminate| {
            let (d, y) = (l.d.unwrap_or(0.0), l.yields.unwrap_or([0.0; 2]));
            [l.n[0], l.n[1], l.n[2], flag(l.d.is_some()), d, l.fa, l.a.0, l.a.1, l.b.0, l.b.1, flag(l.yields.is_some()), y[0], y[1]]
        };
        let gaps = || cells.iter().enumerate().filter_map(|(i, c)| Some((at(i), c.gap.as_deref()?)));
        Columns {
            apart: gaps().flat_map(|(i, g)| g.apart.iter().map(move |&((idx, l, s), a, b)| ([i, u32::from(a), u32::from(b)], (idx, [u16::from(l), s[0], s[1], s[2]])))).collect(),
            bridge: gaps().filter_map(|(i, g)| g.bridge.map(|(w, p)| (i, [w, p[0], p[1], p[2]]))).collect(),
            idx: cells.iter().map(|c| c.idx).collect(),
            values: cells.iter().map(|c| [c.frac, c.coef, c.nu]).collect(),
            masks: cells.iter().map(|c| [c.mask, c.partial]).collect(),
            flags: cells.iter().map(|c| [c.thin, c.resolved, c.level, u8::from(c.unconfirmed_material), u8::from(c.tape.is_some())]).collect(),
            sub: cells.iter().map(|c| c.sub).collect(),
            moments: cells.iter().enumerate().filter_map(|(i, c)| c.moments.map(|m| (at(i), m))).collect(),
            thinnest: cells.iter().enumerate().filter_map(|(i, c)| c.thinnest.map(|t| (at(i), t))).collect(),
            lam: cells.iter().enumerate().filter_map(|(i, c)| c.lam.as_deref().map(|l| (at(i), lam(l)))).collect(),
        }
    }

    /// None where a column is short, a cell lies off the grid or below the floor, or a cell with a
    /// field of its own finds none in `fields`.
    fn cells(self, st: &Study, fields: &HashMap<At, Arc<Tape>>) -> Option<Vec<Classified>> {
        let n = self.idx.len();
        if [self.values.len(), self.masks.len(), self.flags.len(), self.sub.len()].iter().any(|&m| m != n) {
            return None;
        }
        let mut cells: Vec<Classified> = (0..n)
            .map(|i| {
                let ([frac, coef, nu], [mask, partial], [thin, resolved, level, unconfirmed, own]) = (self.values[i], self.masks[i], self.flags[i]);
                let (idx, sub) = (self.idx[i], self.sub[i]);
                if !st.in_grid(idx) || level > MAX_DEPTH || sub.iter().any(|&v| v >> level != 0) {
                    return None;
                }
                let mut c = Classified {
                    idx,
                    frac,
                    coef,
                    nu,
                    moments: None,
                    tape: None,
                    mask,
                    partial,
                    thin,
                    resolved,
                    unconfirmed_material: unconfirmed != 0,
                    level,
                    sub,
                    thinnest: None,
                    lam: None,
                    gap: None,
                };
                if own != 0 {
                    c.tape = Some(fields.get(&at_of(&c))?.clone());
                }
                Some(c)
            })
            .collect::<Option<_>>()?;
        for (i, m) in self.moments {
            cells.get_mut(i as usize)?.moments = Some(m);
        }
        for (i, t) in self.thinnest {
            cells.get_mut(i as usize)?.thinnest = Some(t);
        }
        for (i, [n0, n1, n2, has_d, d, fa, a0, a1, b0, b1, has_y, y0, y1]) in self.lam {
            cells.get_mut(i as usize)?.lam =
                Some(Box::new(Laminate { n: [n0, n1, n2], d: (has_d != 0.0).then_some(d), fa, a: (a0, a1), b: (b0, b1), yields: (has_y != 0.0).then_some([y0, y1]) }));
        }
        let mut gaps: std::collections::BTreeMap<u32, Gap> = std::collections::BTreeMap::new();
        for ([i, a, b], other) in self.apart {
            gaps.entry(i).or_default().apart.push((at_from(other)?, u8::try_from(a).ok()?, u8::try_from(b).ok()?));
        }
        for (i, [w, x, y, z]) in self.bridge {
            gaps.entry(i).or_default().bridge = Some((w, [x, y, z]));
        }
        for (i, gap) in gaps {
            cells.get_mut(i as usize)?.gap = Some(Arc::new(gap));
        }
        Some(cells)
    }

    fn with_fields(&self) -> impl Iterator<Item = At> + '_ {
        (0..self.idx.len().min(self.flags.len()).min(self.sub.len())).filter(|&i| self.flags[i][4] != 0).map(|i| {
            let [x, y, z] = self.sub[i];
            (self.idx[i], [u16::from(self.flags[i][2]), x, y, z])
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Kept {
    dims: [i64; 3],
    cells: Columns,
    depth: u8,
    #[serde(with = "bits")]
    cell_nodes: Vec<[u32; 8]>,
    #[serde(with = "bits")]
    node_idx: Vec<[i64; 3]>,
    /// Each hanging node and how many of `hang_on` are its.
    #[serde(with = "bits")]
    hang: Vec<(u32, u32)>,
    #[serde(with = "bits")]
    hang_on: Vec<(u32, f64)>,
    #[serde(with = "bits")]
    taken_pairs: Vec<[u64; 2]>,
    taken_alone: bool,
    /// full, cut, surface.
    #[serde(with = "bits")]
    counted: Vec<f64>,
    #[serde(with = "bits")]
    taken: Vec<(At, At)>,
    left: Columns,
    /// The slivers' volume alone.
    #[serde(with = "bits")]
    sliver_volume: Vec<f64>,
    #[serde(with = "bits")]
    unalike: Vec<[f64; 3]>,
    apart: Said,
    missed: Said,
    /// `solve_with`'s: where material was missed, by the walk, the cells or their count.
    missed_at: Said,
    stepped: Counted,
    glued: Counted,
    /// With how wide the narrowest is, where all of it is air.
    thin_left: Counted,
    material_left: Counted,
    interface_shared: Counted,
}

/// Cells on their way into the cache, packed and written beside the setup that goes on with them
/// (in line that took 0.7 s of the pressure vessel's 5 s setup); dropped, it waits for them.
pub(in crate::solve) struct Keeping(Option<std::thread::JoinHandle<()>>);

impl Drop for Keeping {
    fn drop(&mut self) {
        if let Some(writing) = self.0.take() {
            _ = writing.join();
        }
    }
}

/// Keeps the settled cells (before a hold touches them) and where material was missed under `key`,
/// replacing a damaged entry too. The cache keeps nothing past the call's time limit.
pub(in crate::solve) fn keep(key: u128, st: &Study, cells: &Cells, missed_at: &Option<(V3, String)>) -> Keeping {
    cache::store(BATCHES, key, &*st.budget.batches.lock().unwrap());
    let kept = Arc::new(Kept::of(st, cells, missed_at));
    // The solve that waits for this thread may be on one of rayon's own (claims solved side by side):
    // it packs alone, for what it asked of the pool the workers waiting on it would never run.
    let store = move |kept: &Kept| crate::packed::alone(|| cache::store(KIND, key, kept));
    let theirs = kept.clone();
    match std::thread::Builder::new().name("ink-cells".into()).spawn(move || store(&theirs)) {
        Ok(writing) => Keeping(Some(writing)),
        Err(_) => {
            store(&kept);
            Keeping(None)
        }
    }
}

/// The cells kept under `key` as `settle` left them, with where material was missed. None where
/// none is kept or what is kept is not whole cells of this study's grid: the cells are then sampled.
pub(in crate::solve) fn kept(key: Option<u128>, st: &Study) -> Result<Option<(Cells, Option<(V3, String)>)>, crate::SolveError> {
    let Some(key) = key else { return Ok(None) };
    // Before decompressing a large entry, replay the same checks as fresh sampling, including
    // the first batch that would refuse. A missing or damaged list forces a fresh sample.
    let Some(batches) = cache::load::<Vec<(memory::Cells, usize)>>(BATCHES, key) else { return Ok(None) };
    for (counts, scratch) in batches {
        st.budget.check_batch(st.s, counts, scratch)?;
    }
    Ok(cache::load::<Kept>(KIND, key).and_then(|k| k.cells(st)))
}

impl Kept {
    pub(super) fn of(st: &Study, cells: &Cells, missed_at: &Option<(V3, String)>) -> Kept {
        // Every field named, so one added is kept too (`material_comp` and `parted` are the holds', empty until them).
        let Cells { classified, depth, cell_nodes, node_idx, hang, taken_pairs, taken_alone, material_comp: _, parted: _, counted: n, slivers, missed, unresolved } = cells;
        let Slivers { taken, left, volume, unalike, apart } = slivers;
        let Unresolved { stepped, glued, thin_left, thin_gap, material_left, interface_shared } = unresolved;
        let mut taken: Vec<(At, At)> =
            taken.iter().map(|(&(i, l, s), &(bi, bl, bs))| ((i, [u16::from(l), s[0], s[1], s[2]]), (bi, [u16::from(bl), bs[0], bs[1], bs[2]]))).collect();
        taken.sort_unstable();
        let point = |v: &Option<(usize, V3)>| v.map(|(n, at)| counted(n, at, 0.0));
        let sized = |v: &Option<(usize, V3, f64)>| v.map(|(n, at, size)| counted(n, at, size));
        Kept {
            dims: st.dims,
            cells: Columns::of(classified),
            depth: *depth,
            cell_nodes: cell_nodes.clone(),
            node_idx: node_idx.clone(),
            hang: hang.iter().map(|(n, on)| (*n, on.len() as u32)).collect(),
            hang_on: hang.iter().flat_map(|(_, on)| on.iter().copied()).collect(),
            taken_pairs: taken_pairs.iter().map(|&(a, b)| [a as u64, b as u64]).collect(),
            taken_alone: *taken_alone,
            counted: vec![n.full, n.cut, n.surface],
            taken,
            left: Columns::of(left),
            sliver_volume: vec![*volume],
            unalike: unalike.clone(),
            apart: said(apart),
            missed: said(missed),
            missed_at: said(missed_at),
            stepped: point(stepped),
            glued: sized(glued),
            thin_left: thin_left.map(|(n, at)| counted(n, at, thin_gap.unwrap_or(0.0))),
            material_left: point(material_left),
            interface_shared: sized(interface_shared),
        }
    }

    pub(super) fn cells(self, st: &Study) -> Option<(Cells, Option<(V3, String)>)> {
        let k = self;
        if k.dims != st.dims {
            return None;
        }
        let fields = fields(st, k.cells.with_fields().chain(k.left.with_fields()).collect())?;
        let (classified, left) = (k.cells.cells(st, &fields)?, k.left.cells(st, &fields)?);
        let (n, nodes) = (classified.len(), k.node_idx.len());
        // What `Cells::classified_at` searches by.
        let in_order = classified.windows(2).all(|w| st.lin(w[0].idx) <= st.lin(w[1].idx));
        let node = |i: u32| (i as usize) < nodes;
        let hang_sum: usize = k.hang.iter().map(|h| h.1 as usize).sum();
        let &[full, cut, surface] = &k.counted[..] else { return None };
        let &[volume] = &k.sliver_volume[..] else { return None };
        if n == 0
            || !in_order
            || k.depth != classified.iter().map(|c| c.level).max()?
            || k.cell_nodes.len() != n
            || !k.cell_nodes.iter().flatten().all(|&i| node(i))
            || hang_sum != k.hang_on.len()
            || !k.hang.iter().all(|h| node(h.0))
            || !k.hang_on.iter().all(|h| node(h.0))
            || !k.taken_pairs.iter().flatten().all(|&i| (i as usize) < n)
        {
            return None;
        }
        let mut on = k.hang_on.into_iter();
        let hang = k.hang.into_iter().map(|(node, count)| (node, on.by_ref().take(count as usize).collect())).collect();
        let taken = k.taken.into_iter().map(|(sliver, by)| Some((at_from(sliver)?, at_from(by)?))).collect::<Option<_>>()?;
        let point = |v: Counted| v.map(counted_back).map(|(n, at, _)| (n, at));
        let cells = Cells {
            classified,
            depth: k.depth,
            cell_nodes: k.cell_nodes,
            node_idx: k.node_idx,
            hang,
            taken_pairs: k.taken_pairs.into_iter().map(|[a, b]| (a as usize, b as usize)).collect(),
            taken_alone: k.taken_alone,
            material_comp: Vec::new(),
            parted: Vec::new(),
            counted: memory::Cells { full, cut, surface },
            slivers: Slivers { taken, left, volume, unalike: k.unalike, apart: said_back(k.apart) },
            missed: said_back(k.missed),
            unresolved: Unresolved {
                stepped: point(k.stepped),
                glued: k.glued.map(counted_back),
                thin_left: point(k.thin_left),
                thin_gap: k.thin_left.map(counted_back).map(|(_, _, w)| w).filter(|w| *w > 0.0),
                material_left: point(k.material_left),
                interface_shared: k.interface_shared.map(counted_back),
            },
        };
        Some((cells, said_back(k.missed_at)))
    }
}

/// Each of `cells`' own field: its grid cell's as the descent narrows it, narrowed child by child
/// as the split narrows it. None where the descent reaches no field for one.
fn fields(st: &Study, cells: Vec<At>) -> Option<HashMap<At, Arc<Tape>>> {
    let Study { ctx, h, ref grid, .. } = *st;
    let mut by_cell: HashMap<[i64; 3], Vec<[u16; 4]>> = HashMap::new();
    for (idx, at) in cells {
        by_cell.entry(idx).or_default().push(at);
    }
    let leaves = leaf_tapes(st, &by_cell.keys().copied().collect::<HashSet<_>>());
    let found: Vec<Option<Vec<(At, Arc<Tape>)>>> = by_cell
        .into_par_iter()
        .map(|(idx, ats)| {
            let (leaf, lo) = (leaves.get(&idx)?, grid.pos(idx));
            let mut split: HashMap<(u16, [u16; 3]), Arc<Tape>> = HashMap::new();
            ats.into_iter()
                .map(|at| {
                    let [level, x, y, z] = at;
                    if level > u16::from(MAX_DEPTH) {
                        return None;
                    }
                    let mut t = leaf.clone();
                    for l in 1..=level {
                        let sub = [x, y, z].map(|v| v >> (level - l));
                        t = split
                            .entry((l, sub))
                            .or_insert_with(|| {
                                // As `refine`'s children are placed.
                                let size = h / f64::from(1u32 << l);
                                child_tape(&t, ctx, std::array::from_fn(|a| lo[a] + size * (f64::from(sub[a]) + 0.5)), size)
                            })
                            .clone();
                    }
                    Some(((idx, at), t))
                })
                .collect()
        })
        .collect();
    found.into_iter().collect::<Option<Vec<_>>>().map(|v| v.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests;
