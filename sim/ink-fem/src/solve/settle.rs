//! Settles the split cells: slivers taken by a neighbour, kept on their own field, or left
//! (their claims unknown), laminates, the nodes, and what the cells leave unresolved.

use crate::cells::{AIR, K, MATERIAL, MIN_FRACTION, Numbering, PROPERTY, Placed, in_cell, meet_by_an_edge, number, place, rounded};
use crate::gaps::{Around, Gap};
use crate::memory;
use crate::occupancy::Classified;
use crate::octree::Grid;
use crate::report::rounded_width;
use ink_core::V3;
use rayon::prelude::*;

use super::SolveError;
use super::classify::{Left, key, left_at_floor};
use super::study::Study;

mod absorb;
mod kept;
mod laminates;
#[cfg(test)]
mod tests;
mod ties;

use absorb::absorb_slivers;
pub(super) use absorb::shares_material;
pub(super) use kept::{keep, kept};
use laminates::{glued, interface_shared, laminates, stepped};
use ties::{dropped_apart, tied};

#[derive(Clone)]
pub(super) struct Cells {
    pub(super) classified: Vec<Classified>,
    pub(super) depth: u8,
    pub(super) cell_nodes: Vec<[u32; 8]>,
    pub(super) node_idx: Vec<[i64; 3]>,
    pub(super) hang: Vec<(u32, Vec<(u32, f64)>)>,
    pub(super) taken_pairs: Vec<(usize, usize)>,
    pub(super) taken_alone: bool,
    /// Pre-barrier material component ID per cell (populated only when rigid hold barriers decouple nodes).
    pub(super) material_comp: Vec<u32>,
    /// Per cell, whether it is a piece of a cell its holds part (`parted`; empty where none is).
    pub(super) parted: Vec<bool>,
    pub(super) counted: memory::Cells,
    pub(super) slivers: Slivers,
    pub(super) missed: Option<(V3, String)>,
    pub(super) unresolved: Unresolved,
}

impl Cells {
    pub(super) fn classified_at(&self, st: &Study, idx: [i64; 3]) -> std::ops::Range<usize> {
        in_cell(&self.classified, st.dims, idx)
    }
}

#[derive(Clone, Default)]
pub(super) struct Slivers {
    /// Each taken sliver's taker.
    pub(super) taken: std::collections::HashMap<([i64; 3], u8, [u16; 3]), ([i64; 3], u8, [u16; 3])>,
    pub(super) left: Vec<Classified>,
    pub(super) volume: f64,
    pub(super) unalike: Vec<V3>,
    pub(super) apart: Option<(V3, String)>,
}

/// Cell taking surface point `p`, inward side first: exact index lookup steps inward only on a
/// face, so a 1-ULP sliver at 1e8 or a non-binary plane (3.5 / 0.7) resolves inward.
pub(super) fn surface_cell<T: Placed>(
    cells: &[T],
    at: &dyn Fn([i64; 3]) -> std::ops::Range<usize>,
    grid: &Grid,
    finest: u8,
    p: V3,
    normal: V3,
    fallback_normal: Option<V3>,
) -> Option<(usize, V3)> {
    let finest_size = grid.h / (1u64 << finest) as f64;
    let xi_of = |c: &T| -> V3 {
        let lo = grid.pos(c.idx());
        let csize = grid.h / (1u64 << c.level()) as f64;
        std::array::from_fn(|a| ((p[a] - lo[a]) - csize * (c.sub()[a] as f64 + 0.5)) * 2.0 / csize)
    };
    let exact_at = |q: V3, n: V3| -> Option<(usize, V3)> {
        let cell_at = |level: u8, m: i64, gk: [i64; 3]| -> Option<(usize, V3)> {
            let idx = gk.map(|v| v.div_euclid(m));
            let sub = gk.map(|v| v.rem_euclid(m) as u16);
            let mut hit_buf = [0usize; 8];
            let mut hit_len = 0usize;
            let mut hit_overflow: Vec<usize> = Vec::new();
            for i in at(idx) {
                if cells[i].level() == level && cells[i].sub() == sub {
                    if hit_len < hit_buf.len() {
                        hit_buf[hit_len] = i;
                    } else {
                        if hit_overflow.is_empty() {
                            hit_overflow.extend_from_slice(&hit_buf);
                        }
                        hit_overflow.push(i);
                    }
                    hit_len += 1;
                }
            }
            if hit_len > 0 {
                let hits: &[usize] = if hit_overflow.is_empty() { &hit_buf[..hit_len] } else { &hit_overflow };
                let xi = xi_of(&cells[hits[0]]);
                let pick = if hits.len() == 1 {
                    0
                } else {
                    let lo = grid.pos(idx);
                    let csize = grid.h / m as f64;
                    let k = K as i64;
                    let step = csize / k as f64;
                    let xi_bin: V3 = std::array::from_fn(|a| {
                        let plane = |j: i64| lo[a] + step * (sub[a] as i64 * k + j) as f64;
                        let mut j = (((q[a] - plane(0)) / step).floor() as i64).clamp(0, k - 1);
                        while j > 0 && q[a] < plane(j) {
                            j -= 1;
                        }
                        while j + 1 < k && q[a] >= plane(j + 1) {
                            j += 1;
                        }
                        if q[a] == plane(j) && n[a] > 0.0 && j > 0 {
                            j -= 1;
                        }
                        (j as f64 + 0.5) * 2.0 / k as f64 - 1.0
                    });
                    crate::cells::nearest_piece(hits.iter().map(|&i| cells[i].mask()), xi_bin)
                };
                return Some((hits[pick], xi));
            }
            None
        };
        let mut per_level_buf = [(0u8, 0i64, [0i64; 3], [false; 3]); 16];
        let mut per_level_len = 0usize;
        let mut per_level_overflow: Vec<(u8, i64, [i64; 3], [bool; 3])> = Vec::new();
        for level in (0..=finest).rev() {
            let m = 1i64 << level;
            let size = grid.h / m as f64;
            let mut g = [0i64; 3];
            let mut below = [false; 3];
            for a in 0..3 {
                let u = (q[a] - grid.origin[a]) / size;
                if !u.is_finite() {
                    return None;
                }
                let face = |k: i64| grid.origin[a] + grid.h * k.div_euclid(m) as f64 + size * k.rem_euclid(m) as f64;
                let mut k = u.floor() as i64;
                for _ in 0..8 {
                    if q[a] < face(k) {
                        k -= 1;
                    } else if q[a] >= face(k + 1) {
                        k += 1;
                    } else {
                        break;
                    }
                }
                if q[a] == face(k) {
                    if n[a] > 0.0 {
                        k -= 1;
                    } else if n[a] == 0.0 && k.rem_euclid(m) > 0 {
                        below[a] = true;
                    }
                }
                g[a] = k;
            }
            if let Some(hit) = cell_at(level, m, g) {
                return Some(hit);
            }
            if below.iter().any(|&b| b) {
                let entry = (level, m, g, below);
                if per_level_len < per_level_buf.len() {
                    per_level_buf[per_level_len] = entry;
                } else {
                    if per_level_overflow.is_empty() {
                        per_level_overflow.extend_from_slice(&per_level_buf);
                    }
                    per_level_overflow.push(entry);
                }
                per_level_len += 1;
            }
        }
        let per_level = if per_level_overflow.is_empty() { &per_level_buf[..per_level_len] } else { &per_level_overflow };
        per_level.iter().copied().find_map(|(level, m, g, below)| {
            (1..8)
                .filter(|&b| (0..3).all(|a| b >> a & 1 == 0 || below[a]))
                .find_map(|b| cell_at(level, m, [g[0] - (b & 1) as i64, g[1] - (b >> 1 & 1) as i64, g[2] - (b >> 2 & 1) as i64]))
        })
    };
    let tied = |q: V3, n: V3| -> V3 { std::array::from_fn(|a| if q[a] == p[a] { n[a] } else { 0.0 }) };
    let rounding = |a: usize| (64.0 * f64::EPSILON * p[a].abs().max(1.0)).min(0.25 * finest_size);
    let inward_cell = |n: V3| {
        exact_at(p, n).or_else(|| {
            let eps = 1e-6 * finest_size;
            let pin: V3 = std::array::from_fn(|a| p[a] - rounding(a).max(eps) * n[a]);
            exact_at(pin, tied(pin, n))
        })
    };
    if let Some(hit) = inward_cell(normal).or_else(|| fallback_normal.and_then(inward_cell)) {
        return Some(hit);
    }
    let step_inward = |n: V3| -> Option<(usize, V3)> {
        (0..=finest).rev().find_map(|level| {
            let size = grid.h / (1u64 << level) as f64;
            let q: V3 = std::array::from_fn(|a| p[a] - 0.5 * size * n[a]);
            exact_at(q, tied(q, n))
        })
    };
    if let Some(hit) = step_inward(normal).or_else(|| fallback_normal.and_then(step_inward)) {
        return Some(hit);
    }
    let (ci, xi) = exact_at(p, [0.0; 3])?;
    let c = &cells[ci];
    let m = 1i64 << c.level();
    let csize = grid.h / m as f64;
    let on_outward_wall = (0..3).any(|a| {
        let face = |k: i64| grid.origin[a] + grid.h * k.div_euclid(m) as f64 + csize * k.rem_euclid(m) as f64;
        let k0 = c.idx()[a] * m + c.sub()[a] as i64;
        ((p[a] <= face(k0) || xi[a] <= -1.0 + 1e-9) && normal[a] > 1e-6) || ((p[a] >= face(k0 + 1) || xi[a] >= 1.0 - 1e-9) && normal[a] < -1e-6)
    });
    (!on_outward_wall).then_some((ci, xi))
}

pub(super) fn surface_cell_or_centre<T: Placed>(
    cells: &[T],
    at: &dyn Fn([i64; 3]) -> std::ops::Range<usize>,
    grid: &Grid,
    finest: u8,
    p: V3,
    normal: V3,
    facet_normal: V3,
    q: V3,
    allow_centre: bool,
    centre: &mut Option<Option<(usize, V3, f64)>>,
) -> Option<(usize, V3)> {
    surface_cell(cells, at, grid, finest, p, normal, Some(facet_normal)).or_else(|| {
        let (ci, xi, size) = allow_centre
            .then(|| *centre.get_or_insert_with(|| surface_cell(cells, at, grid, finest, q, facet_normal, None).map(|(ci, xi)| (ci, xi, place(grid, &cells[ci]).1))))
            .flatten()?;
        Some((ci, std::array::from_fn(|a| xi[a] + (p[a] - q[a]) * 2.0 / size)))
    })
}

#[derive(Clone)]
pub(super) struct Unresolved {
    pub(super) stepped: Option<(usize, V3)>,
    pub(super) glued: Option<(usize, V3, f64)>,
    pub(super) thin_left: Option<(usize, V3)>,
    /// The narrowest of it, where all of it is air.
    pub(super) thin_gap: Option<f64>,
    pub(super) material_left: Option<(usize, V3)>,
    pub(super) interface_shared: Option<(usize, V3, f64)>,
}

/// The cells, each with a gap about it, or that meets another by an edge alone, told which of the samples it touches
/// are apart from it.
fn asked(st: &Study, mut cells: Vec<Classified>) -> Vec<Classified> {
    let Study { s, ctx, dims, ref grid, ref local, .. } = *st;
    let mut by_an_edge: ink_core::hash::FxMap<usize, Vec<usize>> = Default::default();
    for (i, j) in meet_by_an_edge(&cells, dims) {
        by_an_edge.entry(i).or_default().push(j);
        by_an_edge.entry(j).or_default().push(i);
    }
    let gaps: Vec<_> = cells
        .par_iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let (ctr, size) = place(grid, c);
            let (around, at) = (Around { shape: &s.shape, local: Some(local), ctx, ctr, size }, |o: &Classified| place(grid, o));
            let gap = match (&c.gap, by_an_edge.get(&i)) {
                (Some(gap), _) => {
                    let others = ties::beside(c).flat_map(|g| in_cell(&cells, dims, g)).filter(|&j| key(&cells[j]) != key(c)).map(|j| &cells[j]);
                    gap.ask(&around, c, others, &at)
                }
                (None, Some(others)) => Gap::default().ask(&around, c, others.iter().map(|&j| &cells[j]), &at),
                (None, None) => return None,
            };
            Some((i, gap))
        })
        .collect();
    for (i, gap) in gaps {
        cells[i].gap = (gap.bridge.is_some() || !gap.apart.is_empty()).then(|| std::sync::Arc::new(gap));
    }
    cells
}

/// `taken`: material the walk found beside the cells and took as the part's own; `apart`: points
/// of material no reading of their samples' follows. Each is followed to what it joins (`tied`).
pub(super) fn settle(st: &Study, cur: Vec<Classified>, short: bool, said: bool, taken: &[V3], apart: &[V3]) -> Result<Cells, SolveError> {
    let Study { s, ctx, h, dims, ref grid, .. } = *st;
    let cur = asked(st, cur);
    super::halt()?;
    // An almost empty cell has too little stiffness to carry its own nodes.
    let (mut classified, slivers): (Vec<Classified>, Vec<Classified>) = cur.into_iter().partition(|c| c.frac >= MIN_FRACTION);
    laminates(st, &mut classified);
    let stepped = stepped(st, &classified);
    super::halt()?;
    let (mut slivers, took) = absorb_slivers(st, &mut classified, slivers);
    super::halt()?;
    if classified.is_empty() {
        return Err("the study shape has no material inside its bounds".into());
    }
    let depth = classified.iter().map(|c| c.level).max().unwrap_or(0);
    // Stopped short of the floor by the budget: every thin feature is left.
    let whole = |c: &Classified, thin: u8| {
        let (at, size) = place(grid, c);
        Left { at, size, thin, width: c.thinnest.unwrap_or(0.0) }
    };
    let mut left: Vec<Left> = if short { classified.iter().filter(|c| c.thin != 0).map(|c| whole(c, c.thin)).collect() } else { left_at_floor(st, &classified) };
    // Unconfirmed or mixed-material slivers are left unresolved: taken, a copper skin over
    // plastic was carried as plastic.
    left.extend(slivers.left.iter().filter(|c| c.unconfirmed_material || c.thin & PROPERTY != 0).map(|c| whole(c, PROPERTY)));
    left.extend(slivers.unalike.iter().map(|&at| Left { at, size: h, thin: PROPERTY, width: 0.0 }));
    let counted = memory::Cells::of(&classified, dims);
    st.budget.check(s, counted)?;
    memory::warn(s, h, counted, said);
    super::halt()?;
    let glued = glued(classified.iter().chain(&took)).map(|(n, at, width)| {
        let (width, at) = if width > 0.0 { Around { shape: &s.shape, local: Some(&st.local), ctx, ctr: at, size: h }.narrowest((width, at)) } else { (width, at) };
        (n, at, width)
    });
    let Numbering { cell_nodes, node_idx, hang, hung_on } = number(&classified, dims, depth, &[], false);
    super::halt()?;
    let (unsure, deferred);
    (slivers.apart, unsure, deferred) = dropped_apart(st, &classified, &slivers, &took, &cell_nodes, &hung_on);
    super::halt()?;
    let missed = if slivers.apart.is_some() {
        None
    } else {
        tied(&classified, dims, (grid.pos([0; 3]), h), (&s.shape, Some(&st.local), ctx), (&cell_nodes, &hung_on), (&[taken, &unsure].concat(), apart, &deferred))
    };
    // A claim's coarser comparison grid (`h >= split_as`) may leave thin features: that only widens
    // the grids' difference. A grid finer than `split_as` is itself the one supplying the answer, so
    // its thin-feature and material-left diagnostics must be surfaced, as if `split_as` were unset.
    let supplies_answer = s.split_as.is_none_or(|j| h < j * (1.0 - 1e-9));
    let left_of = |kind: u8| -> Option<(usize, V3)> {
        let of: Vec<V3> = left.iter().filter(|l| l.thin & kind != 0).map(|l| l.at).collect();
        of.first().filter(|_| supplies_answer).map(|&at| (of.len(), rounded(at)))
    };
    let (thin_left, material_left) = (left_of(MATERIAL | AIR), left_of(PROPERTY));
    // How wide the narrowest gap is, where all that is left is air.
    let narrowest = left.iter().filter(|l| l.thin & AIR != 0).min_by(|a, b| a.width.total_cmp(&b.width));
    let thin_gap = narrowest.filter(|_| thin_left.is_some() && left.iter().all(|l| l.thin & MATERIAL == 0)).and_then(|l| {
        let width = Around { shape: &s.shape, local: Some(&st.local), ctx, ctr: l.at, size: l.size }.air_width()?;
        Some(rounded_width(width)).filter(|w| *w > 0.0)
    });
    super::halt()?;
    let interface_shared = interface_shared(st, &classified);
    super::halt()?;
    // The mesh asked above is the kept cells': where a sliver joins what they hold apart, it is told and
    // every taken sliver meets its taker alone, so that the study is solved untied.
    let taken_alone = slivers.apart.is_some() || missed.is_some();
    let (Numbering { cell_nodes, node_idx, hang, .. }, taken_pairs) = if took.is_empty() {
        (Numbering { cell_nodes, node_idx, hang, hung_on }, Vec::new())
    } else {
        classified.extend(took);
        classified.par_sort_by_key(|c| st.order(c));
        let find_key = |k: &([i64; 3], u8, [u16; 3])| -> usize { in_cell(&classified, dims, k.0).rfind(|&i| key(&classified[i]) == *k).expect("taken/taker cell") };
        let mut pairs: Vec<(usize, usize)> = slivers.taken.iter().map(|(sl, by)| (find_key(sl), find_key(by))).collect();
        pairs.sort_unstable();
        let num = number(&classified, dims, depth, &pairs, taken_alone);
        (num, pairs)
    };
    Ok(Cells {
        classified,
        depth,
        cell_nodes,
        node_idx,
        hang,
        taken_pairs,
        taken_alone,
        material_comp: Vec::new(),
        parted: Vec::new(),
        counted,
        slivers,
        missed,
        unresolved: Unresolved { stepped, glued, thin_left, thin_gap, material_left, interface_shared },
    })
}
