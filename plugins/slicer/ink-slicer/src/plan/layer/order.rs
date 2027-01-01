//! Deterministic travel minimization for islands, wall rings, hidden inner-wall entries,
//! open thin walls/bridges, and per-island infill polylines.
//!
//! Preserves configured `WallOrder`, winding direction, `OuterWall`/`HoleOuterWall` seam
//! placement, and monotonic skin scanline ordering while minimizing non-extruding travel and
//! retractions across layers, islands, holes, and infill.

use crate::contour::{hypot2, point_in_loop};
use crate::plan::{PathRole, PathSegment, ToolPath};

/// Max 2-opt candidate window for open polyline chains (`O(n * W)`).
const OPEN_TWO_OPT_WINDOW: usize = 48;
/// Max 2-opt refinement passes for open polyline chains.
const OPEN_TWO_OPT_PASSES: usize = 3;
/// Max 2-opt refinement passes for closed wall-ring / island tours.
const TOUR_TWO_OPT_PASSES: usize = 6;
/// Minimum travel savings (mm) before splitting a long straight hidden inner-wall line segment.
const SPLIT_LINE_MIN_GAIN_MM: f64 = 0.5;
/// Minimum distance (mm) from either endpoint when splitting a straight inner-wall line segment.
const SPLIT_LINE_MIN_END_DIST_MM: f64 = 0.5;

/// Per-island pre-travel feature buckets.
#[derive(Default)]
pub(super) struct IslandFeatures {
    /// `(iso_level_bits, ToolPath)` in configured `WallOrder` ring sequence.
    pub(super) walls: Vec<(Option<u64>, ToolPath)>,
    pub(super) thin_walls: Vec<ToolPath>,
    pub(super) bridges: Vec<ToolPath>,
    pub(super) bottom_skins: Vec<ToolPath>,
    pub(super) top_skins: Vec<ToolPath>,
    pub(super) infill: Vec<ToolPath>,
}

impl IslandFeatures {
    pub(super) fn is_empty(&self) -> bool {
        self.walls.is_empty()
            && self.thin_walls.is_empty()
            && self.bridges.is_empty()
            && self.bottom_skins.is_empty()
            && self.top_skins.is_empty()
            && self.infill.is_empty()
    }

    pub(super) fn iter_paths(&self) -> impl Iterator<Item = &ToolPath> {
        self.walls
            .iter()
            .map(|(_, tp)| tp)
            .chain(&self.thin_walls)
            .chain(&self.bridges)
            .chain(&self.bottom_skins)
            .chain(&self.top_skins)
            .chain(&self.infill)
    }

    /// Representative XY anchor of this island for inter-island tour planning (prefers the
    /// island's first wall / `OuterWall` seam start, falling back to any feature start).
    fn anchor(&self) -> Option<[f64; 2]> {
        if let Some((_, tp)) = self
            .walls
            .iter()
            .find(|(_, p)| p.role == PathRole::OuterWall)
            && let Some(s) = tp.segments.first()
        {
            return Some(s.start());
        }
        self.iter_paths()
            .find_map(|tp| tp.segments.first().map(PathSegment::start))
    }

    /// Finalize this island's features in-order starting from `cursor`, updating `cursor` to the
    /// island's final exit point.
    fn emit_into(mut self, cursor: &mut Option<[f64; 2]>, out: &mut Vec<ToolPath>) {
        // Lookahead anchor for layer-0 island-0 when no prior cursor exists: start buried inner
        // walls near the island's outer-wall seam so inner-to-outer transitions stay short.
        let lookahead = (*cursor).or_else(|| self.anchor());
        order_island_walls(&mut self.walls, cursor, lookahead);
        out.extend(self.walls.into_iter().map(|(_, tp)| tp));

        if !self.thin_walls.is_empty() {
            *cursor = order_open_paths_nn_2opt(&mut self.thin_walls, *cursor);
            out.extend(self.thin_walls);
        }
        if !self.bridges.is_empty() {
            *cursor = order_open_paths_nn_2opt(&mut self.bridges, *cursor);
            out.extend(self.bridges);
        }
        // Preserve monotonic scanline ordering inside bottom and top skins.
        for tp in self.bottom_skins {
            if let Some(last) = tp.segments.last() {
                *cursor = Some(last.end());
            }
            out.push(tp);
        }
        for tp in self.top_skins {
            if let Some(last) = tp.segments.last() {
                *cursor = Some(last.end());
            }
            out.push(tp);
        }
        if !self.infill.is_empty() {
            *cursor = order_open_paths_nn_2opt(&mut self.infill, *cursor);
            out.extend(self.infill);
        }
    }
}

/// All un-traveled extruding features of one layer, grouped by island plus orphans.
pub(crate) struct LayerFeatures {
    pub(super) islands: Vec<IslandFeatures>,
    pub(super) orphans: IslandFeatures,
}

impl LayerFeatures {
    pub(super) fn iter_paths(&self) -> impl Iterator<Item = &ToolPath> {
        self.islands
            .iter()
            .flat_map(IslandFeatures::iter_paths)
            .chain(self.orphans.iter_paths())
    }

    /// Order islands and per-island features deterministically starting from `prev_layer_end`,
    /// returning the ordered extruding toolpaths and this layer's final nozzle exit point.
    pub(crate) fn order(
        self,
        prev_layer_end: Option<[f64; 2]>,
    ) -> (Vec<ToolPath>, Option<[f64; 2]>) {
        let mut islands: Vec<IslandFeatures> = self
            .islands
            .into_iter()
            .filter(|isl| !isl.is_empty())
            .collect();

        if islands.len() >= 2 {
            let anchors: Vec<[f64; 2]> = islands
                .iter()
                .map(|isl| isl.anchor().unwrap_or([0.0, 0.0]))
                .collect();
            let tour = order_points_nn_2opt(&anchors, prev_layer_end);
            let mut slots: Vec<Option<IslandFeatures>> = islands.into_iter().map(Some).collect();
            islands = tour.into_iter().map(|i| slots[i].take().unwrap()).collect();
        }

        let cap: usize = islands
            .iter()
            .map(|i| i.iter_paths().count())
            .sum::<usize>()
            + self.orphans.iter_paths().count();
        let mut out = Vec::with_capacity(cap);
        let mut cursor = prev_layer_end;

        for isl in islands {
            isl.emit_into(&mut cursor, &mut out);
        }
        if !self.orphans.is_empty() {
            self.orphans.emit_into(&mut cursor, &mut out);
        }
        (out, cursor)
    }
}

#[inline]
fn is_hidden_inner_wall(role: PathRole) -> bool {
    matches!(role, PathRole::InnerWall | PathRole::HoleInnerWall)
}

#[inline]
fn path_start(tp: &ToolPath) -> [f64; 2] {
    tp.segments[0].start()
}

#[inline]
fn path_end(tp: &ToolPath) -> [f64; 2] {
    tp.segments.last().unwrap().end()
}

#[inline]
fn is_reversible_open_path(tp: &ToolPath) -> bool {
    !tp.closed
        && tp
            .segments
            .iter()
            .all(|s| matches!(s, PathSegment::Line { .. }))
}

fn reverse_line_path(tp: &mut ToolPath) {
    tp.segments.reverse();
    for seg in &mut tp.segments {
        let PathSegment::Line { start, end, .. } = seg else {
            unreachable!("reverse_line_path only called on line-only open paths")
        };
        std::mem::swap(start, end);
    }
}

/// Minimum Euclidean distance from `target` to any point along closed loop `tp` (checking every
/// segment start vertex and exact orthogonal projection onto every straight `Line` segment).
fn closest_point_on_closed_loop(tp: &ToolPath, target: [f64; 2]) -> (f64, usize, Option<[f64; 2]>) {
    let mut best_v_dist = f64::INFINITY;
    let mut best_v_idx = 0usize;
    let mut best_proj: Option<(f64, usize, [f64; 2])> = None;

    for (i, seg) in tp.segments.iter().enumerate() {
        let s = seg.start();
        let dv = hypot2(s, target);
        if dv < best_v_dist {
            best_v_dist = dv;
            best_v_idx = i;
        }
        if let PathSegment::Line { start, end, .. } = *seg {
            let dx = end[0] - start[0];
            let dy = end[1] - start[1];
            let l2 = dx * dx + dy * dy;
            if l2 > 4.0 * SPLIT_LINE_MIN_END_DIST_MM * SPLIT_LINE_MIN_END_DIST_MM {
                let t = (((target[0] - start[0]) * dx + (target[1] - start[1]) * dy) / l2)
                    .clamp(0.0, 1.0);
                let p = [start[0] + t * dx, start[1] + t * dy];
                if hypot2(p, start) >= SPLIT_LINE_MIN_END_DIST_MM
                    && hypot2(p, end) >= SPLIT_LINE_MIN_END_DIST_MM
                {
                    let dp = hypot2(p, target);
                    if best_proj.is_none_or(|(bd, _, _)| dp < bd) {
                        best_proj = Some((dp, i, p));
                    }
                }
            }
        }
    }

    if let Some((dp, idx, p)) = best_proj
        && dp + SPLIT_LINE_MIN_GAIN_MM < best_v_dist
    {
        return (dp, idx, Some(p));
    }
    (best_v_dist, best_v_idx, None)
}

/// Rotate (or split a long straight line on) a closed hidden inner wall (`InnerWall` or
/// `HoleInnerWall`) so it enters and exits at the point closest to `target`.
///
/// Preserves exact geometry, winding, arc definitions, bead widths, and feed rates.
pub(super) fn rotate_hidden_wall_nearest(tp: &mut ToolPath, target: [f64; 2]) {
    if !tp.closed || !is_hidden_inner_wall(tp.role) || tp.segments.is_empty() {
        return;
    }
    let (_, idx, split_pt) = closest_point_on_closed_loop(tp, target);
    if let Some(p) = split_pt {
        let mut tail = tp.segments[idx].clone();
        match (&mut tp.segments[idx], &mut tail) {
            (PathSegment::Line { end, .. }, PathSegment::Line { start, .. }) => {
                *end = p;
                *start = p;
            }
            _ => {
                tp.segments.rotate_left(idx);
                return;
            }
        }
        tp.segments.insert(idx + 1, tail);
        tp.segments.rotate_left(idx + 1);
    } else if idx != 0 {
        tp.segments.rotate_left(idx);
    }
}

/// Representative distance from `from` to closed wall `tp` (for hidden inner walls, checks the
/// closest entry anywhere along the loop; for cosmetic outer walls, uses its fixed seam start).
fn wall_entry_dist(tp: &ToolPath, from: [f64; 2]) -> f64 {
    if tp.closed && is_hidden_inner_wall(tp.role) {
        closest_point_on_closed_loop(tp, from).0
    } else {
        hypot2(from, path_start(tp))
    }
}

/// Order walls within one island:
/// 1. For consecutive `HoleInnerWall` rings (multiple concentric inner rings around multiple holes),
///    group concentric rings by enclosing outermost `HoleInnerWall` so each hole prints its inner
///    rings consecutively (`k=2 -> k=1`, 0.42 mm step) instead of touring all holes once per ring.
/// 2. Within every same-`(role, iso)` ring (or hole-inner stack), order via nearest-neighbor +
///    bounded 2-opt from the live `cursor`.
/// 3. Rotate every closed buried `InnerWall` / `HoleInnerWall` loop to enter nearest `cursor`.
fn order_island_walls(
    walls: &mut [(Option<u64>, ToolPath)],
    cursor: &mut Option<[f64; 2]>,
    lookahead: Option<[f64; 2]>,
) {
    if walls.is_empty() {
        return;
    }

    // Collect each `HoleOuterWall` and `OuterWall` fixed seam start so buried inner walls align
    // directly behind their matching outer seam (`0.42 mm` step-over, zero retract).
    let hole_outer_seams: Vec<[f64; 2]> = walls
        .iter()
        .filter(|(_, tp)| tp.role == PathRole::HoleOuterWall && !tp.segments.is_empty())
        .map(|(_, tp)| path_start(tp))
        .collect();
    let outer_seams: Vec<[f64; 2]> = walls
        .iter()
        .filter(|(_, tp)| tp.role == PathRole::OuterWall && !tp.segments.is_empty())
        .map(|(_, tp)| path_start(tp))
        .collect();

    let nearest_seam = |tp: &ToolPath, seams: &[[f64; 2]]| -> Option<[f64; 2]> {
        seams.iter().copied().min_by(|&a, &b| {
            closest_point_on_closed_loop(tp, a)
                .0
                .total_cmp(&closest_point_on_closed_loop(tp, b).0)
        })
    };

    // Walk contiguous same-(role, iso) rings (and grouped hole-inner runs), ordering multi-loop
    // rings by NN + 2-opt and rotating every buried inner wall to eliminate interior ping-pong
    // and extra `InnerWall -> OuterWall` / `HoleInnerWall -> HoleOuterWall` retractions.
    let mut idx = 0;
    while idx < walls.len() {
        let role = walls[idx].1.role;
        let iso = walls[idx].0;

        if role == PathRole::HoleInnerWall {
            let mut end = idx + 1;
            while end < walls.len() && walls[end].1.role == PathRole::HoleInnerWall {
                end += 1;
            }
            let single_iso = walls[idx..end].iter().all(|(k, _)| *k == iso);
            if !single_iso && end - idx > 1 {
                group_hole_inner_run(&mut walls[idx..end], *cursor);
            } else if single_iso && end - idx > 1 {
                order_wall_ring(&mut walls[idx..end], *cursor);
            }
            // Align each buried HoleInnerWall to its matching HoleOuterWall seam when one follows
            // in this island (0.42 mm step-over into HoleOuterWall), else to the live cursor.
            let has_following_hole_outer = walls[end..]
                .iter()
                .any(|(_, tp)| tp.role == PathRole::HoleOuterWall);
            for (_, tp) in &mut walls[idx..end] {
                let target = if has_following_hole_outer {
                    nearest_seam(tp, &hole_outer_seams)
                        .or(*cursor)
                        .or(lookahead)
                } else {
                    (*cursor).or(lookahead)
                };
                if let Some(c) = target {
                    rotate_hidden_wall_nearest(tp, c);
                }
                if let Some(last) = tp.segments.last() {
                    *cursor = Some(last.end());
                }
            }
            idx = end;
            continue;
        }

        let mut end = idx + 1;
        while end < walls.len() && walls[end].1.role == role && walls[end].0 == iso {
            end += 1;
        }
        if end - idx > 1 {
            order_wall_ring(&mut walls[idx..end], *cursor);
        }
        // Look ahead past the entire contiguous `InnerWall` run (all inner k levels) to choose
        // the optimal entry/exit point:
        // - If `OuterWall` follows immediately (no holes in between), align `InnerWall` directly
        //   behind `OuterWall`'s fixed seam so `InnerWall -> OuterWall` is a 0.42 mm step-over
        //   (strictly shorter by triangle inequality AND zero extra retraction!).
        // - If `HoleInnerWall` / `HoleOuterWall` follows next, align `InnerWall` nearest to the
        //   first hole seam so `InnerWall -> HoleInnerWall` crosses only the wall thickness.
        // - Otherwise (e.g. `OuterFirst`, where `OuterWall` already printed), enter nearest `cursor`.
        let inner_target = if role == PathRole::InnerWall {
            let mut after_inners = end;
            while after_inners < walls.len() && walls[after_inners].1.role == PathRole::InnerWall {
                after_inners += 1;
            }
            match walls.get(after_inners).map(|(_, tp)| tp.role) {
                Some(PathRole::OuterWall) => None, // resolve per-loop against `outer_seams`
                Some(PathRole::HoleInnerWall | PathRole::HoleOuterWall) => {
                    // Prefer the hole seam closest to `cursor` (or first hole seam).
                    let hole_pick = if let Some(c) = *cursor {
                        hole_outer_seams
                            .iter()
                            .copied()
                            .min_by(|&a, &b| hypot2(c, a).total_cmp(&hypot2(c, b)))
                    } else {
                        hole_outer_seams.first().copied()
                    };
                    Some(hole_pick.or(*cursor).or(lookahead))
                }
                _ => Some((*cursor).or(lookahead)),
            }
        } else {
            None
        };

        for (_, tp) in &mut walls[idx..end] {
            if is_hidden_inner_wall(tp.role) {
                let target = match inner_target {
                    Some(t) => t,
                    None => nearest_seam(tp, &outer_seams).or(*cursor).or(lookahead),
                };
                if let Some(c) = target {
                    rotate_hidden_wall_nearest(tp, c);
                }
            }
            if let Some(last) = tp.segments.last() {
                *cursor = Some(last.end());
            }
        }
        idx = end;
    }
}

/// Group a contiguous slice of `HoleInnerWall` loops across multiple concentric `k` levels into
/// per-hole concentric stacks (`k=wall_count-1 .. 1`) using exact loop containment, then order
/// those hole stacks via NN + 2-opt from `cursor`.
fn group_hole_inner_run(slice: &mut [(Option<u64>, ToolPath)], cursor: Option<[f64; 2]>) {
    // Extract the distinct iso levels in their original emission order (e.g. k=2 then k=1).
    // For hole walls, deeper `k` (more negative iso level) is LARGER and encloses shallower `k`!
    let first_iso = slice[0].0;
    let mut seeds: Vec<(usize, Vec<[f64; 2]>, ([f64; 2], [f64; 2]))> = Vec::new();
    for (idx, (iso, tp)) in slice.iter().enumerate() {
        if *iso == first_iso && tp.closed && !tp.segments.is_empty() {
            let pts: Vec<[f64; 2]> = tp.segments.iter().map(PathSegment::start).collect();
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for &p in &pts {
                lo[0] = lo[0].min(p[0]);
                lo[1] = lo[1].min(p[1]);
                hi[0] = hi[0].max(p[0]);
                hi[1] = hi[1].max(p[1]);
            }
            seeds.push((idx, pts, (lo, hi)));
        }
    }
    if seeds.len() <= 1 {
        return;
    }

    let mut stacks: Vec<Vec<usize>> = seeds.iter().map(|(idx, _, _)| vec![*idx]).collect();
    let mut orphans: Vec<usize> = Vec::new();
    for (idx, (iso, tp)) in slice.iter().enumerate() {
        if *iso == first_iso {
            continue;
        }
        let Some(p) = tp.segments.first().map(PathSegment::start) else {
            orphans.push(idx);
            continue;
        };
        let owner = seeds
            .iter()
            .enumerate()
            .find_map(|(si, (_, pts, (lo, hi)))| {
                (p[0] >= lo[0] - 1e-6
                    && p[0] <= hi[0] + 1e-6
                    && p[1] >= lo[1] - 1e-6
                    && p[1] <= hi[1] + 1e-6
                    && point_in_loop(p, pts))
                .then_some(si)
            });
        if let Some(si) = owner {
            stacks[si].push(idx);
        } else {
            orphans.push(idx);
        }
    }

    // Order the hole stacks via NN + 2-opt using each stack's seed bbox center.
    let centers: Vec<[f64; 2]> = seeds
        .iter()
        .map(|(_, _, (lo, hi))| [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])])
        .collect();
    let tour = order_points_nn_2opt(&centers, cursor);

    let mut order = Vec::with_capacity(slice.len());
    for si in tour {
        // Inside each stack, if multiple inner loops sit at the same iso level (e.g. merged
        // peanut outer ring enclosing two inner holes), keep iso-level order.
        order.extend(stacks[si].iter().copied());
    }
    order.extend(orphans);

    // Apply permutation in place.
    let mut taken: Vec<Option<(Option<u64>, ToolPath)>> = slice
        .iter_mut()
        .map(|item| {
            Some(std::mem::replace(
                item,
                (
                    None,
                    ToolPath {
                        role: PathRole::Travel,
                        closed: false,
                        target_iso_level_mm: None,
                        segments: Vec::new(),
                    },
                ),
            ))
        })
        .collect();
    for (dst, src_idx) in slice.iter_mut().zip(order) {
        *dst = taken[src_idx].take().unwrap();
    }
}

/// Order a single `(role, iso)` ring of `> 1` wall loops via NN + bounded 2-opt from `cursor`.
fn order_wall_ring(ring: &mut [(Option<u64>, ToolPath)], cursor: Option<[f64; 2]>) {
    let n = ring.len();
    if n <= 1 {
        return;
    }
    // For closed loops, every loop starts and ends at the same point (or nearest point for hidden
    // inner walls). Build an exact NN tour first, then polish with 2-opt.
    let mut cur = cursor;
    for i in 0..n {
        if let Some(p) = cur {
            let mut best = (i, f64::INFINITY);
            for (k, (_, tp)) in ring.iter().enumerate().skip(i) {
                let d = wall_entry_dist(tp, p);
                if d < best.1 {
                    best = (k, d);
                }
            }
            ring.swap(i, best.0);
        }
        let tp = &ring[i].1;
        cur = if let Some(p) = cur
            && tp.closed
            && is_hidden_inner_wall(tp.role)
        {
            let (_, idx, sp) = closest_point_on_closed_loop(tp, p);
            Some(sp.unwrap_or_else(|| tp.segments[idx].start()))
        } else {
            tp.segments.last().map(PathSegment::end)
        };
    }

    if n >= 3 {
        // Anchor each closed wall by its centroid (for hidden inner walls) or start point (for
        // fixed-seam outer walls) for symmetric 2-opt tour improvement.
        let pts: Vec<[f64; 2]> = ring
            .iter()
            .map(|(_, tp)| {
                if tp.closed && is_hidden_inner_wall(tp.role) && !tp.segments.is_empty() {
                    let mut sx = 0.0;
                    let mut sy = 0.0;
                    for seg in &tp.segments {
                        let s = seg.start();
                        sx += s[0];
                        sy += s[1];
                    }
                    let inv = 1.0 / tp.segments.len() as f64;
                    [sx * inv, sy * inv]
                } else {
                    path_start(tp)
                }
            })
            .collect();
        let mut perm: Vec<usize> = (0..n).collect();
        if two_opt_open_tour(&mut perm, &pts, cursor) {
            let mut slots: Vec<Option<(Option<u64>, ToolPath)>> = ring
                .iter_mut()
                .map(|item| {
                    Some(std::mem::replace(
                        item,
                        (
                            None,
                            ToolPath {
                                role: PathRole::Travel,
                                closed: false,
                                target_iso_level_mm: None,
                                segments: Vec::new(),
                            },
                        ),
                    ))
                })
                .collect();
            for (dst, src) in ring.iter_mut().zip(perm) {
                *dst = slots[src].take().unwrap();
            }
        }
    }
}

/// Order open toolpaths (`Infill`, `Bridge`, `ThinWall`) starting from `cursor` via nearest-neighbor
/// (with endpoint reversal for line-only open paths) followed by bounded 2-opt with sub-chain
/// reversal. Returns the final nozzle exit point.
pub(super) fn order_open_paths_nn_2opt(
    paths: &mut Vec<ToolPath>,
    cursor: Option<[f64; 2]>,
) -> Option<[f64; 2]> {
    let n = paths.len();
    if n == 0 {
        return cursor;
    }
    if n == 1 {
        if let Some(c) = cursor
            && is_reversible_open_path(&paths[0])
            && hypot2(c, path_end(&paths[0])) + 1e-9 < hypot2(c, path_start(&paths[0]))
        {
            reverse_line_path(&mut paths[0]);
        }
        return Some(path_end(&paths[0]));
    }

    // Step A: Greedy Nearest-Neighbor with endpoint reversal starting from `cursor`.
    let rev_ok: Vec<bool> = paths.iter().map(is_reversible_open_path).collect();
    let mut ends: Vec<([f64; 2], [f64; 2])> = paths
        .iter()
        .map(|tp| (path_start(tp), path_end(tp)))
        .collect();
    let mut used = vec![false; n];
    let mut order: Vec<(usize, bool)> = Vec::with_capacity(n);

    let (first_idx, first_rev) = if let Some(c) = cursor {
        let mut best = (0usize, false, f64::INFINITY);
        for i in 0..n {
            let d0 = hypot2(c, ends[i].0);
            if d0 < best.2 {
                best = (i, false, d0);
            }
            if rev_ok[i] {
                let d1 = hypot2(c, ends[i].1);
                if d1 < best.2 {
                    best = (i, true, d1);
                }
            }
        }
        (best.0, best.1)
    } else {
        (0, false)
    };
    used[first_idx] = true;
    order.push((first_idx, first_rev));
    let mut cur = if first_rev {
        ends[first_idx].0
    } else {
        ends[first_idx].1
    };

    for _ in 1..n {
        let mut best = (0usize, false, f64::INFINITY);
        for i in 0..n {
            if used[i] {
                continue;
            }
            let d0 = hypot2(cur, ends[i].0);
            if d0 < best.2 {
                best = (i, false, d0);
            }
            if rev_ok[i] {
                let d1 = hypot2(cur, ends[i].1);
                if d1 < best.2 {
                    best = (i, true, d1);
                }
            }
        }
        used[best.0] = true;
        order.push((best.0, best.1));
        cur = if best.1 {
            ends[best.0].0
        } else {
            ends[best.0].1
        };
    }

    // Apply NN permutation and orientation.
    let mut slots: Vec<Option<ToolPath>> = paths.drain(..).map(Some).collect();
    let mut chain_rev_ok = Vec::with_capacity(n);
    ends.clear();
    for (idx, rev) in order {
        let mut tp = slots[idx].take().unwrap();
        if rev {
            reverse_line_path(&mut tp);
        }
        chain_rev_ok.push(rev_ok[idx]);
        ends.push((path_start(&tp), path_end(&tp)));
        paths.push(tp);
    }

    // Step B: Bounded 2-opt on the open chain (reversing sub-chain `i..=j` whenever every path
    // in `i..=j` is reversible, plus single-path orientation flips).
    let mut flip_parity = vec![false; n];
    for _pass in 0..OPEN_TWO_OPT_PASSES {
        let mut improved = false;
        // Single-path orientation flips first.
        for i in 0..n {
            if !chain_rev_ok[i] {
                continue;
            }
            let prev = if i == 0 { cursor } else { Some(ends[i - 1].1) };
            let next = (i + 1 < n).then(|| ends[i + 1].0);
            let before = prev.map_or(0.0, |p| hypot2(p, ends[i].0))
                + next.map_or(0.0, |q| hypot2(ends[i].1, q));
            let after = prev.map_or(0.0, |p| hypot2(p, ends[i].1))
                + next.map_or(0.0, |q| hypot2(ends[i].0, q));
            if after + 1e-6 < before {
                ends[i] = (ends[i].1, ends[i].0);
                flip_parity[i] = !flip_parity[i];
                improved = true;
            }
        }
        // Bounded 2-opt sub-chain reversals.
        for i in 0..n {
            if !chain_rev_ok[i] {
                continue;
            }
            let j_hi = (i + OPEN_TWO_OPT_WINDOW).min(n - 1);
            let mut j = i + 1;
            while j <= j_hi {
                if !chain_rev_ok[j] {
                    break;
                }
                let prev = if i == 0 { cursor } else { Some(ends[i - 1].1) };
                let next = (j + 1 < n).then(|| ends[j + 1].0);
                let before = prev.map_or(0.0, |p| hypot2(p, ends[i].0))
                    + next.map_or(0.0, |q| hypot2(ends[j].1, q));
                let after = prev.map_or(0.0, |p| hypot2(p, ends[j].1))
                    + next.map_or(0.0, |q| hypot2(ends[i].0, q));
                if after + 1e-6 < before {
                    paths[i..=j].reverse();
                    ends[i..=j].reverse();
                    flip_parity[i..=j].reverse();
                    for k in i..=j {
                        ends[k] = (ends[k].1, ends[k].0);
                        flip_parity[k] = !flip_parity[k];
                    }
                    improved = true;
                }
                j += 1;
            }
        }
        if !improved {
            break;
        }
    }
    for (tp, flipped) in paths.iter_mut().zip(flip_parity) {
        if flipped {
            reverse_line_path(tp);
        }
    }

    paths.last().map(path_end)
}

/// Deterministic open-path Nearest-Neighbor + bounded 2-opt over `pts`, starting from `start`
/// (if `Some`, picking the nearest point first; if `None`, starting from index 0).
fn order_points_nn_2opt(pts: &[[f64; 2]], start: Option<[f64; 2]>) -> Vec<usize> {
    let n = pts.len();
    if n <= 1 {
        return (0..n).collect();
    }
    let mut used = vec![false; n];
    let mut perm = Vec::with_capacity(n);
    let first = match start {
        Some(c) => (0..n)
            .min_by(|&a, &b| {
                hypot2(c, pts[a])
                    .total_cmp(&hypot2(c, pts[b]))
                    .then(a.cmp(&b))
            })
            .unwrap_or(0),
        None => 0,
    };
    used[first] = true;
    perm.push(first);
    let mut cur = pts[first];
    for _ in 1..n {
        let next = (0..n)
            .filter(|&i| !used[i])
            .min_by(|&a, &b| {
                hypot2(cur, pts[a])
                    .total_cmp(&hypot2(cur, pts[b]))
                    .then(a.cmp(&b))
            })
            .unwrap();
        used[next] = true;
        perm.push(next);
        cur = pts[next];
    }
    two_opt_open_tour(&mut perm, pts, start);
    perm
}

/// In-place bounded 2-opt on an open tour `perm` anchored at `start`. Returns true if modified.
fn two_opt_open_tour(perm: &mut [usize], pts: &[[f64; 2]], start: Option<[f64; 2]>) -> bool {
    let n = perm.len();
    if n < 3 {
        return false;
    }
    let mut changed = false;
    for _ in 0..TOUR_TWO_OPT_PASSES {
        let mut improved = false;
        for i in 0..n {
            // Without an external start anchor, keep perm[0] fixed only when start is None and i==0
            // would just reverse the whole tour symmetrically; with `start`, even i==0 can improve.
            let prev = if i == 0 {
                start
            } else {
                Some(pts[perm[i - 1]])
            };
            let j_hi = (i + OPEN_TWO_OPT_WINDOW).min(n - 1);
            for j in (i + 1)..=j_hi {
                if i == 0 && start.is_none() && j == n - 1 {
                    continue;
                }
                let next = (j + 1 < n).then(|| pts[perm[j + 1]]);
                let before = prev.map_or(0.0, |p| hypot2(p, pts[perm[i]]))
                    + next.map_or(0.0, |q| hypot2(pts[perm[j]], q));
                let after = prev.map_or(0.0, |p| hypot2(p, pts[perm[j]]))
                    + next.map_or(0.0, |q| hypot2(pts[perm[i]], q));
                if after + 1e-6 < before {
                    perm[i..=j].reverse();
                    improved = true;
                    changed = true;
                }
            }
        }
        if !improved {
            break;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_path(role: PathRole, a: [f64; 2], b: [f64; 2]) -> ToolPath {
        ToolPath {
            role,
            closed: false,
            target_iso_level_mm: None,
            segments: vec![PathSegment::Line {
                start: a,
                end: b,
                width_mm: 0.42,
                feed_mm_s: 120.0,
            }],
        }
    }

    fn chain_travel(paths: &[ToolPath], cursor: Option<[f64; 2]>) -> f64 {
        let mut total = 0.0;
        let mut cur = cursor;
        for tp in paths {
            if let Some(c) = cur {
                total += hypot2(c, path_start(tp));
            }
            cur = Some(path_end(tp));
        }
        total
    }

    #[test]
    fn open_paths_nn_2opt_reduces_travel_and_preserves_every_bead() {
        // Scattered open infill segments whose naive index order zig-zags across 100 mm.
        let orig = vec![
            line_path(PathRole::Infill, [0.0, 0.0], [10.0, 0.0]),
            line_path(PathRole::Infill, [90.0, 80.0], [100.0, 80.0]),
            line_path(PathRole::Infill, [10.0, 2.0], [0.0, 2.0]),
            line_path(PathRole::Infill, [100.0, 82.0], [90.0, 82.0]),
            line_path(PathRole::Infill, [0.0, 4.0], [10.0, 4.0]),
            line_path(PathRole::Infill, [90.0, 84.0], [100.0, 84.0]),
        ];
        let start_pt = [100.0, 84.0];
        let start = Some(start_pt);
        let before = chain_travel(&orig, start);
        let mut opt = orig.clone();
        let exit = order_open_paths_nn_2opt(&mut opt, start);
        let after = chain_travel(&opt, start);

        assert!(exit.is_some());
        assert_eq!(opt.len(), orig.len());
        // Total bead length is conserved to floating-point exactness.
        let sum_len = |ps: &[ToolPath]| -> f64 {
            ps.iter()
                .flat_map(|p| &p.segments)
                .map(PathSegment::length_mm)
                .sum()
        };
        assert!((sum_len(&orig) - sum_len(&opt)).abs() < 1e-12);
        // Enters right at the cursor ([100, 84]) with zero initial jump and cuts travel > 60%.
        assert!(hypot2(start_pt, path_start(&opt[0])) < 1e-9);
        assert!(
            after < 0.35 * before,
            "expected >65% travel reduction: before={before:.1} mm, after={after:.1} mm"
        );
    }

    #[test]
    fn two_opt_uncrosses_figure_eight_island_tour() {
        let pts = [[0.0, 0.0], [100.0, 100.0], [100.0, 0.0], [0.0, 100.0]];
        let mut perm = vec![0, 1, 2, 3];
        let tour_len =
            |p: &[usize]| -> f64 { p.windows(2).map(|w| hypot2(pts[w[0]], pts[w[1]])).sum() };
        let before = tour_len(&perm);
        assert!(two_opt_open_tour(&mut perm, &pts, Some([0.0, 0.0])));
        let after = tour_len(&perm);
        assert!(
            after < before - 40.0,
            "2-opt should uncross figure-8: before={before:.1}, after={after:.1}"
        );
        // Starting from [0, 100] should pick the nearest point first.
        let from_top = order_points_nn_2opt(&pts, Some([0.0, 100.0]));
        assert_eq!(from_top[0], 3);
    }

    #[test]
    fn rotate_hidden_wall_splits_long_straight_edge_preserving_exact_perimeter() {
        let mut rect = ToolPath {
            role: PathRole::InnerWall,
            closed: true,
            target_iso_level_mm: Some(-0.63),
            segments: vec![
                PathSegment::Line {
                    start: [0.0, 0.0],
                    end: [140.0, 0.0],
                    width_mm: 0.42,
                    feed_mm_s: 150.0,
                },
                PathSegment::Line {
                    start: [140.0, 0.0],
                    end: [140.0, 80.0],
                    width_mm: 0.42,
                    feed_mm_s: 150.0,
                },
                PathSegment::Line {
                    start: [140.0, 80.0],
                    end: [0.0, 80.0],
                    width_mm: 0.42,
                    feed_mm_s: 150.0,
                },
                PathSegment::Line {
                    start: [0.0, 80.0],
                    end: [0.0, 0.0],
                    width_mm: 0.42,
                    feed_mm_s: 150.0,
                },
            ],
        };
        let orig_perim: f64 = rect.segments.iter().map(PathSegment::length_mm).sum();
        rotate_hidden_wall_nearest(&mut rect, [70.0, 0.42]);

        let new_perim: f64 = rect.segments.iter().map(PathSegment::length_mm).sum();
        assert!((orig_perim - new_perim).abs() < 1e-12);
        let entry = path_start(&rect);
        assert!(hypot2(entry, [70.0, 0.0]) < 1e-9, "entry={entry:?}");
        assert!(
            hypot2(entry, path_end(&rect)) < 1e-9,
            "loop must stay closed"
        );
        // Verify consecutive segment continuity.
        for w in rect.segments.windows(2) {
            assert!(hypot2(w[0].end(), w[1].start()) < 1e-9);
        }
    }
}
