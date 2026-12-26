//! A containing box alone cannot prove that two parts reach one another.
//! Bracket each end between certified empty space and a point in material.
use super::*;
use crate::eval::eval_interval;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

const CELLS: usize = 1024;

pub(super) fn end(g: &mut Graph, shape: NodeId, tape: &Tape, ctx: &Ctx, bounds: [I; 3], axis: usize, high: bool, res: f64) -> NodeId {
    let e = search(tape, ctx, bounds, axis, high, res);
    e.value(g, shape, axis, high, None)
}

struct End {
    outside: f64,
    inside: f64,
    witness: [f64; 3],
}

impl End {
    fn value(&self, g: &mut Graph, shape: NodeId, axis: usize, high: bool, run: Option<(u64, usize)>) -> NodeId {
        let mut id = DefaultHasher::new();
        ("shape end", shape, axis, high, run).hash(&mut id);
        g.within(self.outside.min(self.inside), self.outside.max(self.inside), self.outside, id.finish())
    }
}

fn cut_near(tape: &Tape, axis: usize, lo: f64, hi: f64, target: f64) -> Option<f64> {
    ink_core::sign::levels(tape)
        .iter()
        .filter(|&&(i, z)| ink_core::sign::axis(tape, i as usize) == Some(axis) && lo < z && z < hi)
        .map(|&(_, z)| z)
        .min_by(|a, b| (a - target).abs().total_cmp(&(b - target).abs()))
}

fn search(tape: &Tape, ctx: &Ctx, bounds: [I; 3], axis: usize, high: bool, res: f64) -> End {
    let I { lo, hi, .. } = bounds[axis];
    let (mut outside, mut inside) = if high { (hi, lo) } else { (lo, hi) };
    let mut point = bounds.map(|v| v.mid());
    let mut witness = point;
    let material = |mut p: [f64; 3], z| {
        p[axis] = z;
        eval_interval(tape, ctx, p.map(I::point), None).all_inside()
    };
    // Once we have a witness, try the nearest axial cut. A flush end can then be proved
    // exactly on the outside, even when bisection would miss the plane.
    // As for every other split, certify the whole slab before discarding it.
    let mut cut = cut_near(tape, axis, lo, hi, outside);
    let far = inside;
    let mut cells = CELLS;
    let mut finish = false;
    'search: while cells > 0 && !finish {
        // The first cut can belong to a hub or a web recess. Try a
        // final plane inside the remaining bracket before stopping.
        finish = (outside - inside).abs() <= res;
        let split = if finish {
            if inside == far {
                break;
            }
            let Some(z) = cut_near(tape, axis, inside.min(outside), inside.max(outside), outside) else { break };
            Some(z)
        } else if inside == far {
            None
        } else {
            cut.take()
        };
        let mid = split.filter(|&v| v > inside.min(outside) && v < inside.max(outside)).unwrap_or_else(|| outside.midpoint(inside));
        if mid == inside || mid == outside {
            break;
        }
        if material(point, mid) {
            witness = point;
            inside = mid;
            continue;
        }
        let mut slab = bounds;
        if inside != far {
            slab[axis] = I::new(outside.min(mid), outside.max(mid));
        }
        let mut pending = VecDeque::from([slab]);
        while let Some(b) = pending.pop_front() {
            if cells == 0 {
                break 'search;
            }
            cells -= 1;
            if eval_interval(tape, ctx, b, None).none_inside() {
                continue;
            }
            point = b.map(|v| v.mid());
            // A stepped part can be empty at the split. Find the first
            // witness anywhere in the part, then only in the outer slab.
            if let Some(z) = [mid, point[axis]].into_iter().find(|&z| material(point, z)) {
                witness = point;
                inside = z;
                // Advance on this line first. A miss here never cuts
                // the outer bound: another line can reach farther.
                let mut limit = outside;
                while (limit - inside).abs() > res {
                    let x = limit.midpoint(inside);
                    if x == limit || x == inside {
                        break;
                    }
                    if material(point, x) {
                        inside = x;
                    } else {
                        limit = x;
                    }
                }
                continue 'search;
            }
            let width = |k: usize| b[k].hi - b[k].lo;
            let k = (0..3).max_by(|&i, &j| width(i).total_cmp(&width(j))).unwrap();
            let mut left = b;
            let mut right = b;
            left[k] = I::new(b[k].lo, b[k].mid());
            right[k] = I::new(b[k].mid(), b[k].hi);
            pending.extend([left, right]);
        }
        // If the entire first search cleared, the band is empty.
        if inside == far {
            outside = far;
            break;
        }
        outside = mid;
    }
    End { outside, inside, witness }
}

/// Where material projects onto an axis. Two end witnesses alone say
/// nothing about what lies between. Certify a column across the interval
/// they enclose. Otherwise try again between the shape's axial cuts.
pub(super) fn runs(g: &mut Graph, shape: NodeId, tape: &Tape, ctx: &Ctx, mut bounds: [I; 3], axis: usize, res: f64) -> Vec<[NodeId; 2]> {
    let mut pending = vec![bounds[axis]];
    let mut runs: Vec<[End; 2]> = Vec::new();
    let covers = |from: &End, a: f64, z: f64| {
        let mut line = from.witness.map(I::point);
        line[axis] = I::new(a.min(z), a.max(z));
        eval_interval(tape, ctx, line, None).all_inside()
    };
    // Prove a solid column with a non-empty transverse section. This
    // includes a flush seam, and reaches the closure at an exact face.
    let solid = |p: [f64; 3], a: f64, z: f64| {
        let mut b = p.map(|v| I::new(v.next_down(), v.next_up()));
        b[axis] = I::new(a.min(z), a.max(z));
        ink_core::sign::solid(tape, ctx, b)
    };
    let reach = |from: &End, mut here: f64, to: f64| {
        let mut pending = vec![to];
        // A single line may go through many overlapping solids.
        // Keep only its contiguous, proven prefix.
        for _ in 0..CELLS {
            let Some(end) = pending.pop() else { break };
            if covers(from, here, end) {
                here = end;
            } else {
                let mid = here.midpoint(end);
                if (here - end).abs() <= res || mid == here || mid == end {
                    break;
                }
                pending.extend([end, mid]);
            }
        }
        here
    };
    while let Some(band) = pending.pop() {
        bounds[axis] = band;
        let mut lo = search(tape, ctx, bounds, axis, false, res);
        if lo.outside == band.hi {
            continue;
        }
        let mut hi = search(tape, ctx, bounds, axis, true, res);
        // The two columns can be different. Their projections must meet.
        let r = if lo.inside < hi.inside { reach(&lo, lo.inside, hi.inside) } else { hi.inside };
        let l = if r == hi.inside { r } else { reach(&hi, hi.inside, lo.inside) };
        if lo.inside >= hi.inside || r < l {
            let middle = lo.outside.midpoint(hi.outside);
            if let Some(z) = cut_near(tape, axis, lo.outside, hi.outside, middle) {
                pending.push(I::new(z, hi.outside));
                pending.push(I::new(lo.outside, z));
                continue;
            }
            if lo.inside >= hi.inside {
                // No certified width. Keep all remaining uncertainty.
                lo.inside = middle;
                hi.inside = middle;
            } else {
                // A twist can need a different column in the middle.
                // Otherwise retain only the longer proven interval.
                bounds[axis] = I::new(r, l);
                let bridge = search(tape, ctx, bounds, axis, false, res);
                if reach(&bridge, r, l) != l {
                    if r - lo.inside >= hi.inside - l {
                        hi.inside = r;
                        hi.witness = lo.witness;
                    } else {
                        lo.inside = l;
                        lo.witness = hi.witness;
                    }
                }
            }
        }
        // A contact over the entire face needs its exact ends. Only
        // tighten a run when the last slab is itself proven solid.
        if lo.inside < hi.inside {
            for end in [&mut lo, &mut hi] {
                if solid(end.witness, end.inside, end.outside) {
                    end.inside = end.outside;
                }
            }
        }
        // A zero at an interior seam is solid only with material on both sides.
        if let Some([_, prev]) = runs.last_mut()
            && [prev.witness, lo.witness].into_iter().any(|p| solid(p, prev.inside.next_down(), lo.inside.next_up()))
        {
            *prev = hi;
        } else {
            runs.push([lo, hi]);
        }
    }
    // Run selection depends on resolution. An outer end from (ends)
    // must never stand in for the endpoint of a continuous run.
    runs.into_iter()
        .enumerate()
        .map(|(i, [lo, hi])| {
            let run = Some((res.to_bits(), i));
            [lo.value(g, shape, axis, false, run), hi.value(g, shape, axis, true, run)]
        })
        .collect()
}
