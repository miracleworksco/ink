//! What points about a cell show of which of its samples' material is joined.

use super::ways::{FEW, MOST, Point, Way, deep_enough, held_apart, steepness, ways};
use super::{beside, deepest_or_past, found_in, grown, sample_box};
use crate::cells::K;
use crate::eval::{Ctx, eval_interval, eval_interval_grad, eval_points};
use crate::slivers::{Found, convex_below};
use crate::tape::Tape;
use ink_core::{V3, interval};
use ink_kernel::mesh::find;

/// Samples a side about the cell, one past it each way.
const R: usize = K + 2;
/// No point of the material known.
const NONE: u32 = u32::MAX;

pub(super) enum Screen {
    /// Every sample is joined to all it touches.
    One,
    /// These pairs of the cell's samples are apart where they touch, and maybe others past it; by a point of the
    /// material each sample holds.
    Apart(Vec<(usize, usize)>, Vec<(u8, V3)>),
    /// Two that touch are shown neither.
    Unshown,
}

/// Which of the samples `material` of the cell are one piece with the samples beside them: joined where the way from
/// a point of one's material to a point of the next's, or by way of others, lies in it; apart where bounds show
/// theirs do not meet. `at`: a point of each sample's material, where one is known.
pub(super) fn read(t: &Tape, ctx: &Ctx, ctr: V3, size: f64, material: u64, at: &[Option<V3>]) -> Screen {
    let (s, b) = (size / K as f64, grown(ctr, 0.5 * size + size / K as f64));
    // One convex piece, or a field that only rises along each axis (its material slides to one corner).
    let g = eval_interval_grad(t, ctx, b);
    let low: [interval::I; 3] = std::array::from_fn(|a| {
        if g.d[a].lo >= 0.0 {
            interval::I::point(b[a].lo)
        } else if g.d[a].hi <= 0.0 {
            interval::I::point(b[a].hi)
        } else {
            b[a]
        }
    });
    if low.iter().all(|x| x.lo == x.hi) || eval_interval(t, ctx, low, None).hi < 0.0 || convex_below(t, ctx, low) {
        return Screen::One;
    }
    let index = |r: [usize; 3]| r[0] + R * (r[1] + R * r[2]);
    let place = |k: usize| [k % R, k / R % R, k / (R * R)];
    let bounds = |r: [usize; 3]| -> super::Box3 { std::array::from_fn(|a| interval::I::new(b[a].lo + s * r[a] as f64, b[a].lo + s * (r[a] + 1) as f64)) };
    let sample = |i: usize| [i % K + 1, i / K % K + 1, i / (K * K) + 1];
    let own: Vec<usize> = (0..K * K * K).filter(|&i| material >> i & 1 == 1).collect();

    // A point of each sample's material: its middle, else its own, else the deepest of a few.
    let middles: Vec<V3> = (0..R * R * R).map(|k| bounds(place(k)).map(|x| x.mid())).collect();
    let mut f = Vec::new();
    eval_points(t, ctx, &middles, &mut f);
    let steep = steepness(t, ctx, b, &middles.iter().step_by(5).copied().collect::<Vec<V3>>());
    let mut nodes: Vec<Point> = Vec::new();
    let mut node = [NONE; R * R * R];
    for k in (0..node.len()).filter(|&k| f[k] < 0.0) {
        node[k] = nodes.len() as u32;
        nodes.push((middles[k], f[k]));
    }
    let mut known = Vec::new();
    let asked: Vec<(usize, V3)> = own.iter().map(|&i| (i, index(sample(i)))).filter(|x| node[x.1] == NONE).filter_map(|(i, k)| Some((k, at.get(i).copied().flatten()?))).collect();
    eval_points(t, ctx, &asked.iter().map(|x| x.1).collect::<Vec<V3>>(), &mut known);
    for (&(k, p), &v) in asked.iter().zip(&known).filter(|x| *x.1 < 0.0) {
        node[k] = nodes.len() as u32;
        nodes.push((p, v));
    }
    let ours = |r: [usize; 3]| r.iter().all(|v| (1..=K).contains(v)) && material >> ((r[0] - 1) + K * ((r[1] - 1) + K * (r[2] - 1))) & 1 == 1;
    let edge = |r: [usize; 3]| r.iter().any(|&v| v == 0 || v == R - 1);
    // Past the cell, only where a face may cross the sample.
    let may_hold = |k: usize| f[k] <= steep * 0.5 * 3f64.sqrt() * s && eval_interval(t, ctx, bounds(place(k)), None).lo < 0.0;
    let lost: Vec<usize> = (0..node.len()).filter(|&k| node[k] == NONE && (ours(place(k)) || edge(place(k)) && may_hold(k))).collect();
    for (&k, p) in lost.iter().zip(deepest_or_past(t, ctx, &lost.iter().map(|&k| bounds(place(k))).collect::<Vec<_>>())) {
        match p {
            Some(p) => {
                node[k] = nodes.len() as u32;
                nodes.push(p);
            }
            // Past the cell, one bounds show empty touches nothing. Else what it holds is too little to tell here.
            None if !ours(place(k)) && matches!(found_in(t, ctx, &bounds(place(k))), Found::Empty) => {}
            None => return Screen::Unshown,
        }
    }

    let mut parent: Vec<u32> = (0..nodes.len() as u32).collect();
    let join = |parent: &mut Vec<u32>, mut edges: Vec<(u32, u32)>| {
        let ends = |e: &(u32, u32)| (nodes[e.0 as usize], nodes[e.1 as usize]);
        let link = |parent: &mut Vec<u32>, e: &(u32, u32)| {
            let (i, j) = (find(parent, e.0), find(parent, e.1));
            parent[i.max(j) as usize] = i.min(j);
            i != j
        };
        edges.retain(|e| {
            let deep = deep_enough(ends(e).0, ends(e).1, steep);
            if deep {
                link(parent, e);
            }
            !deep
        });
        // Then only ways that would join what is not yet: by a few pieces each, and last those that leaves unshown,
        // seams mostly, two at a time, for one way through a seam joins all it parts.
        let mut unshown = Vec::new();
        for (most, each) in [(FEW, usize::MAX), (MOST, 2)] {
            while !edges.is_empty() {
                let (mut as_if, mut now) = (parent.clone(), Vec::new());
                edges.retain(|e| {
                    if find(parent, e.0) == find(parent, e.1) {
                        return false;
                    }
                    let take = now.len() < each && link(&mut as_if, e);
                    if take {
                        now.push(*e);
                    }
                    !take
                });
                let lines: Vec<(Point, Point)> = now.iter().map(ends).collect();
                for (e, way) in now.into_iter().zip(ways(t, ctx, &lines, steep, most)) {
                    match way {
                        Way::Clear => _ = link(parent, &e),
                        Way::Unshown if most == FEW => unshown.push(e),
                        _ => {}
                    }
                }
            }
            edges = std::mem::take(&mut unshown);
        }
    };
    // Face to face first, then each of the cell's own with what it touches and is not joined to yet.
    let faces = (0..node.len()).filter(|&k| node[k] != NONE).flat_map(|k| {
        let (r, node) = (place(k), &node);
        (0..3).filter(move |&a| r[a] + 1 < R).filter_map(move |a| {
            let mut q = r;
            q[a] += 1;
            let to = node[index(q)];
            (to != NONE).then_some((node[k], to))
        })
    });
    join(&mut parent, faces.collect());
    let mut rest: Vec<(u32, u32)> = Vec::new();
    for &i in &own {
        let mine = node[index(sample(i))];
        rest.extend(round(sample(i)).map(|q| node[index(q)]).filter(|&n| n != NONE && find(&mut parent, n) != find(&mut parent, mine)).map(|n| (mine.min(n), mine.max(n))));
    }
    rest.sort_unstable();
    rest.dedup();
    join(&mut parent, rest);
    let (mut apart, mut any) = (Vec::new(), false);
    for &i in &own {
        let r = sample(i);
        let mine = find(&mut parent, node[index(r)]);
        for q in round(r).filter(|&q| node[index(q)] != NONE) {
            let within = ours(q);
            // Each of the cell's own pairs once; a sample past the cell that it does not hold is another's.
            let j = if within { (q[0] - 1) + K * ((q[1] - 1) + K * (q[2] - 1)) } else { usize::MAX };
            if j < i || !within && !edge(q) || find(&mut parent, node[index(q)]) == mine {
                continue;
            }
            if !held_apart(t, ctx, &sample_box(ctr, size, i), &bounds(q)) {
                return Screen::Unshown;
            }
            any = true;
            if within {
                apart.push((i, j));
            }
        }
    }
    debug_assert!(apart.iter().all(|&(i, j)| beside(i).any(|k| k == j)));
    if any { Screen::Apart(apart, own.iter().map(|&i| (i as u8, nodes[node[index(sample(i))] as usize].0)).collect()) } else { Screen::One }
}

/// The samples beside sample `r` of those about the cell.
fn round(r: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..27usize).filter(|&o| o != 13).filter_map(move |o| {
        let q: [i64; 3] = std::array::from_fn(|a| r[a] as i64 + (o / 3usize.pow(a as u32) % 3) as i64 - 1);
        q.iter().all(|v| (0..R as i64).contains(v)).then(|| q.map(|v| v as usize))
    })
}
