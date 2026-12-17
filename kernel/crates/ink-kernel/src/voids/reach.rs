use super::Leaf;
use super::land::Lands;
use crate::octree::{Cell, Grid};
use ink_core::interval::{I, norm};
use rayon::prelude::*;

pub(super) const OUTSIDE: usize = usize::MAX;

/// Outward-rounded max_{p in c} min_{q in d} ||p - q||, scaled against overflow; below `tol`, a tol ball
/// of air about any p in c reaches d.
pub(super) fn max_dist_to(c: [I; 3], d: [I; 3]) -> f64 {
    let a = std::array::from_fn(|k| {
        let lo_gap = if d[k].lo > c[k].lo { (d[k].lo - c[k].lo).next_up() } else { 0.0 };
        let hi_gap = if c[k].hi > d[k].hi { (c[k].hi - d[k].hi).next_up() } else { 0.0 };
        lo_gap.max(hi_gap)
    });
    norm(a)
}

pub(super) fn settle_by_reach(
    grid: &Grid,
    root: Cell,
    leaves: &[Leaf],
    lands: &[Lands],
    sets: &[Vec<usize>],
    group_root: &[usize],
    outside: usize,
    tol: f64,
    at: &(impl Fn([i64; 3]) -> Option<usize> + Sync),
    beyond: &(impl Fn(Cell, usize, i64) -> Option<Vec<usize>> + Sync),
) -> Vec<(usize, Vec<usize>)> {
    if !(tol > 0.0) {
        return Vec::new();
    }
    let root_hi = grid.pos([root.size; 3]);
    let is_safe = |j: usize| j == OUTSIDE || lands[j] == Lands::None || matches!(lands[j], Lands::Group(g) if group_root[g] == outside);
    let record_near = |l: Lands, near_groups: &mut Vec<usize>, near_set: &mut Option<usize>| match l {
        Lands::Group(g) => {
            let r = group_root[g];
            if !near_groups.contains(&r) {
                near_groups.push(r);
            }
        }
        Lands::Groups(s_idx) if near_groups.is_empty() && near_set.is_none() => *near_set = Some(s_idx),
        _ => {}
    };
    (0..leaves.len())
        .into_par_iter()
        .filter(|&i| lands[i] == Lands::Open && (grid.h * leaves[i].cell.size as f64) < 2.0 * tol)
        .filter_map(|i| {
            let c = leaves[i].cell;
            let bc = grid.cell_box(c);
            let mut near_groups: Vec<usize> = Vec::new();
            let mut near_set: Option<usize> = None;
            for k in 0..3 {
                let mut safe_lo: Option<f64> = None;
                let mut safe_hi: Option<f64> = None;
                for s in [-1i64, 1] {
                    if let Some(v) = beyond(c, k, s) {
                        if v.iter().all(|&j| is_safe(j)) {
                            if (bc[k].hi - bc[k].lo).next_up() < tol {
                                return Some((i, Vec::new()));
                            }
                            if s < 0 {
                                safe_lo = Some(bc[k].lo);
                            } else {
                                safe_hi = Some(bc[k].hi);
                            }
                            continue;
                        }
                        for &j in &v {
                            if j == OUTSIDE {
                                continue;
                            }
                            let bd = grid.cell_box(leaves[j].cell);
                            if max_dist_to(bc, bd) < tol {
                                if is_safe(j) {
                                    return Some((i, Vec::new()));
                                }
                                record_near(lands[j], &mut near_groups, &mut near_set);
                            }
                        }
                    }
                    let mut cur = c;
                    for _ in 0..64 {
                        let mut p = [c.i[0] + c.size / 2, c.i[1] + c.size / 2, c.i[2] + c.size / 2];
                        p[k] = if s > 0 { cur.i[k] + cur.size } else { cur.i[k] - 1 };
                        if p[k] < 0 || p[k] >= root.size {
                            let plane = if s > 0 { root_hi[k] } else { grid.origin[k] };
                            let span = if s > 0 { (plane - bc[k].lo).next_up() } else { (bc[k].hi - plane).next_up() };
                            if span < tol {
                                return Some((i, Vec::new()));
                            }
                            if s < 0 {
                                safe_lo = Some(plane);
                            } else {
                                safe_hi = Some(plane);
                            }
                            break;
                        }
                        let Some(j) = at(p) else { break };
                        let bd = grid.cell_box(leaves[j].cell);
                        let covers = (0..3).all(|a| a == k || (bd[a].lo <= bc[a].lo && bc[a].hi <= bd[a].hi));
                        let axis_dist = if s > 0 { (bd[k].lo - bc[k].lo).next_up() } else { (bc[k].hi - bd[k].hi).next_up() };
                        if is_safe(j) {
                            if covers {
                                if axis_dist < tol {
                                    return Some((i, Vec::new()));
                                }
                                if s < 0 {
                                    safe_lo = Some(bd[k].hi);
                                } else {
                                    safe_hi = Some(bd[k].lo);
                                }
                                break;
                            } else if max_dist_to(bc, bd) < tol {
                                return Some((i, Vec::new()));
                            }
                        } else if max_dist_to(bc, bd) < tol {
                            record_near(lands[j], &mut near_groups, &mut near_set);
                        }
                        if !(axis_dist < 2.0 * tol) {
                            break;
                        }
                        cur = leaves[j].cell;
                    }
                }
                if let (Some(lo), Some(hi)) = (safe_lo, safe_hi)
                    && ((hi - lo).next_up() * 0.5).next_up() < tol
                {
                    return Some((i, Vec::new()));
                }
            }
            if !near_groups.is_empty() {
                Some((i, near_groups))
            } else if let Some(s_idx) = near_set {
                let mut roots: Vec<usize> = sets[s_idx].iter().map(|&a| group_root[a]).filter(|&g| g != outside).collect();
                roots.sort_unstable();
                roots.dedup();
                Some((i, roots))
            } else {
                None
            }
        })
        .collect()
}
