//! Field normals at triangle corners, turning only where the shape may crease.

use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_core::v3::{norm, normal};
use ink_kernel::mesh::Mesh;
use ink_kernel::octree::Local;

/// The vertices a finer block must hold for its tape to be made for them (`Local::tapes_in`): making it
/// reads the block's parent's tape over it, as one vertex's crease does. Curves renders as fast at 2 as at 1,
/// and 2 to 3% slower at 3 or 4.
const CROWD: usize = 2;

/// Whether the shape may crease within `r` of each point (Tape::may_crease). Branches whose gradient bounds
/// cannot tell them apart are compared by their exact gradients at the point.
pub(super) fn creased(local: &Local, ctx: &Ctx, pts: &[V3], r: f64) -> Vec<bool> {
    use rayon::prelude::*;
    let boxes: Vec<[I; 3]> = pts.iter().map(|p| std::array::from_fn(|a| I::new(p[a] - r, p[a] + r))).collect();
    let tapes = local.tapes_in(&boxes, CROWD);
    pts.par_iter()
        .zip(&boxes)
        .zip(&tapes)
        .map(|((p, &b), tape)| creased_at(tape, ctx, b, |ch, live| ink_core::eval::eval_interval_grad_live(tape, ctx, p.map(I::point), ch, live)))
        .collect()
}

pub(super) fn creased_at(tape: &Tape, ctx: &Ctx, b: [I; 3], at: impl FnOnce(&[u8], &[bool]) -> Vec<ink_core::interval::G>) -> bool {
    use ink_core::interval::G;
    let mut ch = vec![ink_core::tape::BOTH; tape.len()];
    ink_core::eval::eval_interval(tape, ctx, b, Some(&mut ch));
    let live = tape.live(&ch);
    let over = ink_core::eval::eval_interval_grad_live(tape, ctx, b, &ch, &live);
    if tape.may_crease(&ch, &over) {
        return true;
    }
    if !tape.may_turn(&ch, &over) {
        return false;
    }
    let mixed: Vec<G> = over.iter().zip(at(&ch, &live)).map(|(o, a)| G { d: a.d, ..*o }).collect();
    tape.may_crease(&ch, &mixed)
}

/// Field unit normals at triangle corners: the vertex's where smooth; on a crease, the surface's a quarter of
/// the way toward the triangle's centre, else at the centre, else the vertex's, else the face's. `dense` is
/// told where the surface will be sought, some tens of values each.
pub(super) fn corner_normals(
    m: &Mesh,
    values: &dyn Fn(&[V3]) -> Vec<f64>,
    grads: &dyn Fn(&[V3]) -> Vec<[f64; 4]>,
    dense: &dyn Fn(&[V3]),
    creased: &[bool],
    reach: f64,
) -> Vec<[f32; 3]> {
    let unit = |v: V3| {
        let l = norm(v);
        (l > 0.0 && l.is_finite()).then(|| v.map(|x| x / l))
    };
    let grad = |g: [f64; 4]| unit([g[1], g[2], g[3]]);
    let vertex: Vec<Option<V3>> = grads(&m.verts).into_iter().map(grad).collect();
    let face: Vec<Option<V3>> = m.tris.iter().map(|t| unit(normal(t.map(|i| m.verts[i as usize])))).collect();
    let mut wanted: Vec<(usize, [V3; 2], V3)> = Vec::new();
    for (f, t) in m.tris.iter().enumerate() {
        let (Some(n), true) = (face[f], t.iter().any(|&i| creased[i as usize])) else { continue };
        let p = t.map(|i| m.verts[i as usize]);
        let c: V3 = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
        for (k, v) in p.iter().enumerate() {
            if creased[t[k] as usize] {
                wanted.push((3 * f + k, [std::array::from_fn(|a| v[a] + 0.25 * (c[a] - v[a])), c], n));
            }
        }
    }
    let found = |starts: &[V3], dirs: &[V3]| -> Vec<Option<V3>> {
        dense(starts);
        let on = onto(values, starts, dirs, reach);
        let at: Vec<V3> = on.iter().flatten().copied().collect();
        let mut g = grads(&at).into_iter().map(grad);
        on.iter().map(|p| p.and_then(|_| g.next().flatten())).collect()
    };
    let mut side: Vec<Option<V3>> = vec![None; 3 * m.tris.len()];
    let quarter = found(&wanted.iter().map(|w| w.1[0]).collect::<Vec<_>>(), &wanted.iter().map(|w| w.2).collect::<Vec<_>>());
    let missed: Vec<&(usize, [V3; 2], V3)> = wanted.iter().zip(&quarter).filter(|(_, q)| q.is_none()).map(|(w, _)| w).collect();
    let centre = found(&missed.iter().map(|w| w.1[1]).collect::<Vec<_>>(), &missed.iter().map(|w| w.2).collect::<Vec<_>>());
    for (w, q) in wanted.iter().zip(quarter) {
        side[w.0] = q;
    }
    for (w, c) in missed.iter().zip(centre) {
        side[w.0] = c;
    }
    m.tris
        .iter()
        .enumerate()
        .flat_map(|(f, t)| {
            let (vertex, side, face) = (&vertex, &side, &face);
            (0..3).map(move |c| {
                let v = vertex[t[c] as usize];
                let n = if creased[t[c] as usize] { side[3 * f + c].or(v).or(face[f]) } else { v.or(face[f]) };
                n.map_or([0.0, 0.0, 1.0], |n| n.map(|x| x as f32))
            })
        })
        .collect()
}

/// Each point moved along its direction to the nearest sign change within `reach` (doubling from reach / 64),
/// then Illinois false position; None where there is no surface.
pub(super) fn onto(values: &dyn Fn(&[V3]) -> Vec<f64>, pts: &[V3], dirs: &[V3], reach: f64) -> Vec<Option<V3>> {
    let along = |p: V3, d: V3, s: f64| -> V3 { std::array::from_fn(|k| p[k] + s * d[k]) };
    let at0 = values(pts);
    let side = |i: usize, f: f64| f.is_finite() && f != 0.0 && (f > 0.0) == (at0[i] > 0.0);
    let mut bracket: Vec<Option<[f64; 4]>> = at0.iter().map(|&f| (f == 0.0).then_some([0.0, 0.0, 0.0, 0.0])).collect();
    let mut before: Vec<[f64; 2]> = at0.iter().map(|&f| [f, f]).collect();
    let mut s = reach / 64.0;
    while s <= reach * (1.0 + 1e-9) {
        let open: Vec<usize> = (0..pts.len()).filter(|&i| bracket[i].is_none() && at0[i].is_finite()).collect();
        if open.is_empty() {
            break;
        }
        let q: Vec<V3> = open.iter().flat_map(|&i| [along(pts[i], dirs[i], -s), along(pts[i], dirs[i], s)]).collect();
        let f = values(&q);
        for (k, &i) in open.iter().enumerate() {
            let order = if at0[i] > 0.0 { [(0, -s), (1, s)] } else { [(1, s), (0, -s)] };
            if let Some(&(j, end)) = order.iter().find(|&&(j, _)| f[2 * k + j].is_finite() && !side(i, f[2 * k + j])) {
                let inner = if s <= reach / 64.0 * (1.0 + 1e-9) { 0.0 } else { end / 2.0 };
                bracket[i] = Some([inner, before[i][j], end, f[2 * k + j]]);
            }
            before[i] = [f[2 * k], f[2 * k + 1]];
        }
        s *= 2.0;
    }
    let tight = reach * 2f64.powi(-46);
    let (mut kept, mut was) = (vec![0i8; pts.len()], vec![[f64::INFINITY; 2]; pts.len()]);
    for _ in 0..64 {
        let open: Vec<usize> = (0..pts.len()).filter(|&i| bracket[i].is_some_and(|[a, _, b, _]| (b - a).abs() > tight)).collect();
        if open.is_empty() {
            break;
        }
        let mid: Vec<f64> = open
            .iter()
            .map(|&i| {
                let [a, fa, b, fb] = bracket[i].unwrap();
                let m = a + fa / (fa - fb) * (b - a);
                if (m - a) * (m - b) < 0.0 && (b - a).abs() <= 0.5 * was[i][0] { m } else { 0.5 * (a + b) }
            })
            .collect();
        let f = values(&open.iter().zip(&mid).map(|(&i, &m)| along(pts[i], dirs[i], m)).collect::<Vec<_>>());
        for ((&i, &m), &fm) in open.iter().zip(&mid).zip(&f) {
            let [a, fa, b, fb] = bracket[i].unwrap();
            was[i] = [was[i][1], (b - a).abs()];
            bracket[i] = Some(if fm == 0.0 || m == a || m == b {
                [m, fm, m, fm]
            } else if side(i, fm) || !fm.is_finite() {
                kept[i] = if kept[i] < 0 { -2 } else { -1 };
                [m, fm, b, if kept[i] == -2 { 0.5 * fb } else { fb }]
            } else {
                kept[i] = if kept[i] > 0 { 2 } else { 1 };
                [a, if kept[i] == 2 { 0.5 * fa } else { fa }, m, fm]
            });
        }
    }
    bracket.iter().enumerate().map(|(i, b)| b.map(|[_, _, end, _]| along(pts[i], dirs[i], end))).collect()
}
