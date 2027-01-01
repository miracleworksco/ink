//! The surface mesh drawn onto the part: its vertices on the surface, its rims on the rims.
//!
//! The mesher pulls a sharp edge's vertices toward their cells' middles, leaves a curved face's off it by
//! the face's bend, and joins the vertices of a round rim by chords. On a part's bulk that is nothing.
//! Beside a rim it is as wide as a thin band there: facets end short of the rim or lean across it, and
//! what a region takes of them is no share of the faces they stand for.

use super::strips::RIM;
use crate::eval::Ctx;
use crate::octree::Local;
use crate::tape::Tape;
use ink_core::hash::FxMap;
use ink_core::{V3, eval, interval::I, v3};
use rayon::prelude::*;
use std::sync::Arc;

/// A vertex moves to a rim at most this much of a mesh cell, and a rim's point of its edge: farther, it is
/// another face's. Its cell holds the surface, so it lies within a cell of that.
const MOST: f64 = 0.5;
/// One this near a rim once on its face is on it, whichever way its own slivers of facets lean.
const BESIDE: f64 = 1.0 / 16.0;
/// A rim is followed to this much of a mesh cell, in at most `CHORDS` chords an edge.
const BOW: f64 = 1.0 / 8192.0;
const CHORDS: usize = 16;
/// Corners a triangle beside a step may turn, one a round.
const TURNS: usize = 8;
/// Newton squares its error each step, and starts within half a cell.
const STEPS: usize = 12;
/// A face made of more smooth ones than this near one place is left whole.
const SMOOTH: usize = 32;

/// Moves the vertices, follows the rims, and gives the ways the face under each triangle looks at its corners: a
/// sliver between points of a curved wall leans any way itself. 0 where no one face holds the triangle.
pub(super) fn conform(verts: &mut Vec<V3>, tris: &mut Vec<[u32; 3]>, shape: &Arc<Tape>, local: Option<&Local>, ctx: &Ctx, h: f64) -> Vec<[V3; 3]> {
    let over = |pts: &[V3]| {
        let side = |a: usize| pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
        let bounds = std::array::from_fn(|a| I::new(side(a).0 - h, side(a).1 + h));
        (local.map_or_else(|| shape.clone(), |l| l.tape_over(&bounds)), bounds)
    };
    let near = |pts: &[V3]| {
        let (tape, bounds) = over(pts);
        Faces::of(tape, ctx, bounds, h)
    };
    let normals: Vec<Option<V3>> = tris.iter().map(|t| v3::direction(v3::normal(t.map(|i| verts[i as usize])))).collect();
    let mut first = vec![0usize; verts.len() + 1];
    tris.iter().flatten().for_each(|&v| first[v as usize + 1] += 1);
    (0..verts.len()).for_each(|v| first[v + 1] += first[v]);
    let (mut next, mut touching) = (first.clone(), vec![0u32; 3 * tris.len()]);
    for (k, t) in tris.iter().enumerate() {
        for &v in t {
            touching[next[v as usize]] = k as u32;
            next[v as usize] += 1;
        }
    }
    // A vertex lies on a rim where its own facets lie on the faces that meet there.
    let faced = |v: u32, n: V3| touching[first[v as usize]..first[v as usize + 1]].iter().any(|&t| normals[t as usize].is_some_and(|m| v3::dot(m, n).abs() >= RIM));
    let at: &[V3] = verts;
    let moved: Vec<(u32, V3, Option<V3>, bool)> = blocks(at.iter().copied(), h)
        .par_iter()
        .flat_map_iter(|group| {
            let pts: Vec<V3> = group.iter().map(|&v| at[v as usize]).collect();
            let faces = near(&pts);
            let read = |pts: &[V3]| if faces.faces.len() > 1 { faces.read(ctx, pts, &faces.all()) } else { Vec::new() };
            // The rim each point is moved to, where it is close to two or three faces at once.
            let rims = |pts: &[V3], read: Vec<Vec<Option<(f64, V3)>>>, close: &dyn Fn(usize, f64, V3) -> bool| -> Vec<Option<V3>> {
                let rim = |(k, &p): (usize, &V3)| {
                    let mut on: Vec<(usize, f64, V3)> =
                        read.iter().enumerate().filter_map(|(i, g)| g[k].map(|(d, n)| (i, d.abs(), n))).filter(|&(_, d, n)| close(k, d, n)).collect();
                    on.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                    let mut meet: Vec<(usize, V3)> = Vec::new();
                    for (i, _, n) in on {
                        if meet.len() < 3 && meet.iter().all(|(_, m)| v3::dot(*m, n).abs() < RIM) {
                            meet.push((i, n));
                        }
                    }
                    (2..=meet.len()).rev().find_map(|n| faces.meet(ctx, &meet[..n].iter().map(|f| f.0).collect::<Vec<_>>(), p, MOST * h))
                };
                pts.iter().enumerate().map(rim).collect()
            };
            let by = read(&pts);
            // Whether two faces that look the same way lie as near as an edge is long.
            let step = |k: usize| {
                let near: Vec<V3> = by.iter().filter_map(|f| f[k]).filter(|(d, _)| d.abs() <= 2.0 * 3f64.sqrt() * h).map(|f| f.1).collect();
                (0..near.len()).any(|i| near[..i].iter().any(|m| v3::dot(*m, near[i]) >= RIM))
            };
            let stepped: FxMap<u32, bool> = group.iter().enumerate().map(|(k, &v)| (v, faces.jumps < faces.faces.len() || step(k))).collect();
            let mut out = Vec::with_capacity(pts.len());
            let mut open: Vec<(u32, V3)> = Vec::with_capacity(pts.len());
            for ((&v, &p), rim) in group.iter().zip(&pts).zip(rims(&pts, by, &|k, d, n| d <= MOST * h && faced(group[k], n))) {
                match rim {
                    Some(q) => out.push((v, q, None)),
                    None => open.push((v, p)),
                }
            }
            let moved = out.len();
            // The rest go where the field leads. A jump is no zero to lead to: one its facets lie along stays on it, and
            // so does one led nowhere.
            let jumps = faces.jumps_by(ctx, &open.iter().map(|o| o.1).collect::<Vec<V3>>());
            let mut open: Vec<(u32, V3, V3, Option<(V3, V3)>)> = open.into_iter().zip(jumps).map(|((v, p), jump)| (v, p, p, jump)).collect();
            let far = |q: V3, from: V3| v3::norm(v3::sub(q, from));
            open.retain(|&(v, p, _, jump)| match jump {
                Some((q, n)) if far(q, p) <= MOST * h && faced(v, n) => {
                    out.push((v, q, Some(n)));
                    false
                }
                _ => true,
            });
            for _ in 0..STEPS {
                if open.is_empty() {
                    break;
                }
                let read = eval::eval_grads(&faces.tape, ctx, &open.iter().map(|o| o.2).collect::<Vec<V3>>());
                let mut read = read.iter();
                open.retain_mut(|(v, from, q, jump)| {
                    if let Some((d, n)) = read.next().and_then(plane) {
                        if d.abs() <= 1e-3 * faces.tie(*q) {
                            out.push((*v, *q, Some(n)));
                            return false;
                        }
                        *q = v3::sub(*q, v3::scale(n, d));
                        if far(*q, *from) <= h {
                            return true;
                        }
                    }
                    out.extend(jump.map(|(q, n)| (*v, q, Some(n))));
                    false
                });
            }
            out.extend(open.into_iter().filter_map(|(v, _, _, jump)| jump.map(|(q, n)| (v, q, Some(n)))));
            let on: Vec<V3> = out[moved..].iter().map(|o| o.1).collect();
            for (o, rim) in out[moved..].iter_mut().zip(rims(&on, read(&on), &|_, d, _| d <= BESIDE * h)) {
                if let Some(q) = rim {
                    (o.1, o.2) = (q, None);
                }
            }
            out.into_iter().map(move |(v, p, n)| (v, p, n, stepped[&v]))
        })
        .collect();
    // Each vertex's own normal: none on a rim, and 0 for one that found no face.
    let mut normal = vec![Some([0.0; 3]); verts.len()];
    // Whether a step may lie beside it, whose two sides look the same way.
    let mut stepped = vec![false; verts.len()];
    for (v, p, n, step) in moved {
        verts[v as usize] = p;
        normal[v as usize] = n;
        stepped[v as usize] = step;
    }
    // An edge between points no one face holds cuts a rim's corner off. A rim's own edge is its chord: past a point
    // of the rim it skips it runs through that, then along the rim between. Beside a step a triangle can turn more
    // corners than two, until none is left to cut.
    let any = stepped.contains(&true);
    let rounds = [Pass::Corner, Pass::Skip].repeat(if any { TURNS } else { 2 });
    // Turning one edge can bare another fold beside it, as cutting a corner can.
    let flatten = |verts: &[V3], tris: &mut Vec<[u32; 3]>| loop {
        let mut folds = folds(verts, tris);
        if any && gather(verts, tris, &folds, h) {
            folds = self::folds(verts, tris);
        }
        if !unfold(verts, tris, folds, &near, ctx, h) {
            break;
        }
    };
    // Passes in a row that cut nothing.
    let mut idle = 0;
    for pass in rounds.into_iter().chain([Pass::Chord]) {
        let corner = pass == Pass::Corner;
        if idle == 2 && pass != Pass::Chord {
            continue;
        }
        flatten(verts, tris);
        // A triangle between three rims, each edge of it on a face, cuts off the corner where those meet.
        let corners: Vec<(usize, V3)> = if pass == Pass::Skip {
            tris.par_iter()
                .enumerate()
                .filter_map(|(i, t)| t.iter().all(|&v| normal[v as usize].is_none()).then(|| cut_corner(t.map(|v| verts[v as usize]), &near, ctx))?.map(|p| (i, p)))
                .collect()
        } else {
            Vec::new()
        };
        idle = if corners.is_empty() { idle + 1 } else { 0 };
        for (i, p) in corners {
            let ([a, b, c], v) = (tris[i], verts.len() as u32);
            verts.push(p);
            normal.push(None);
            stepped.push(any);
            tris[i] = [a, b, v];
            tris.extend([[b, c, v], [c, a, v]]);
        }
        let step = |a: u32, b: u32| stepped[a as usize] || stepped[b as usize];
        // Along one smooth face an edge leaves it at one end as it comes back at the other. Over a step it does not.
        let over = |a: u32, b: u32, m: V3, n: V3| v3::dot(v3::add(m, n), v3::sub(verts[b as usize], verts[a as usize])).abs() > BOW * h;
        let edges = edges(tris, |a, b| match (normal[a as usize], normal[b as usize]) {
            (Some(m), Some(n)) => corner && m != [0.0; 3] && n != [0.0; 3] && (v3::dot(m, n) < RIM || step(a, b) && over(a, b, m, n)),
            (None, None) => !corner || step(a, b),
            (Some(n), None) | (None, Some(n)) => corner && n != [0.0; 3],
        });
        let at: &[V3] = verts;
        let mut put: Vec<([u32; 2], Put)> = blocks(edges.iter().map(|e| at[e.0[0] as usize]), h)
            .par_iter()
            .flat_map_iter(|group| {
                let pts: Vec<V3> = group.iter().flat_map(|&k| edges[k as usize].0).map(|v| at[v as usize]).collect();
                let faces = near(&pts);
                let read = faces.read(ctx, &pts, &faces.all());
                let on = faces.on(&read, &pts);
                let bent = |k: usize, ids: &[u32; 4]| -> Option<Put> {
                    let step = step(ids[0], ids[1]);
                    let p = &pts[4 * k..4 * k + 4];
                    let held = |f: usize, i: usize| on[f][4 * k + i];
                    let with = |is: &dyn Fn(usize) -> bool| -> Vec<usize> { (0..on.len()).filter(|&f| is(f)).collect() };
                    let along = v3::sub(p[1], p[0]);
                    let chord = |t: f64| v3::add(p[0], v3::scale(along, t));
                    // Round a square corner a rim is just half the edge from its middle: beside a step, where many edges turn
                    // one, rounding is not to say which are cut.
                    let most = if step { 1.0 } else { MOST } * v3::norm(along);
                    let put = |pair: [usize; 2], t: f64| faces.meet(ctx, &pair, chord(t), most);
                    let bow = |pair| put(pair, 0.5).map(|p| v3::norm(v3::sub(p, chord(0.5))));
                    let pairs: Vec<[usize; 2]> = if corner {
                        // One of the faces that hold each end alone.
                        if (0..on.len()).any(|f| held(f, 0) && held(f, 1)) {
                            return None;
                        }
                        with(&|f| held(f, 0)).into_iter().flat_map(|f| with(&|g| held(g, 1)).into_iter().map(move |g| [f, g])).collect()
                    } else {
                        // The faces of the edge's two triangles. One between points of the rim lies on both by its
                        // corners, and on one by the way it looks.
                        let face = |i: usize| {
                            let n = v3::normal([p[0], p[1], p[i]]);
                            let facing = |f: usize| read[f][4 * k].map_or(0.0, |(_, m)| v3::dot(m, n).abs());
                            with(&|f| held(f, 0) && held(f, 1) && held(f, i)).into_iter().max_by(|&f, &g| facing(f).total_cmp(&facing(g)))
                        };
                        vec![[face(2)?, face(3)?]]
                    };
                    let Some((bow, pair)) = pairs.iter().filter(|[f, g]| f != g).filter_map(|&p| Some((bow(p)?, p))).min_by(|a, b| a.0.total_cmp(&b.0)) else {
                        // One from the top of a step to its foot, or to a ledge between: down the first face it crosses.
                        if !(corner && step) {
                            return None;
                        }
                        let ends = |f: usize| Some((read[f][4 * k]?, read[f][4 * k + 1]?.0));
                        let crossed = |f: usize| ends(f).filter(|((from, _), to)| from * to < 0.0).map(|((from, _), to)| (from / (from - to), f));
                        let mut risers: Vec<(f64, usize)> = (0..on.len()).filter_map(crossed).collect();
                        risers.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                        // Which way out a jump is its face does not say.
                        let alike = |f: usize, g: usize| match (ends(f), ends(g)) {
                            (Some(((_, m), _)), Some(((_, n), _))) if f.max(g) >= faces.jumps => v3::dot(m, n).abs() >= RIM,
                            (Some(((_, m), _)), Some(((_, n), _))) => v3::dot(m, n) >= RIM,
                            _ => false,
                        };
                        let down = |(t, riser): (f64, usize), top: usize| {
                            let at = |f: usize| faces.meet(ctx, &[f, riser], chord(t), most);
                            let from = at(top)?;
                            let far = |p: &V3| v3::norm(v3::sub(*p, from));
                            Some(vec![from, with(&|f| f != top && alike(top, f)).into_iter().filter_map(at).min_by(|a, b| far(a).total_cmp(&far(b)))?])
                        };
                        let tops = with(&|f| held(f, 0));
                        return risers.into_iter().find_map(|r| tops.iter().find_map(|&f| down(r, f))).map(Put::New);
                    };
                    if pass == Pass::Skip {
                        let between = |i: &usize| held(pair[0], *i) && held(pair[1], *i) && v3::dot(v3::sub(p[0], p[*i]), v3::sub(p[1], p[*i])) < 0.0;
                        return [2, 3].into_iter().find(between).map(|i| Put::Old(ids[i]));
                    }
                    let n = if corner { 2 } else { ((bow / (BOW * h)).sqrt().ceil() as usize).min(CHORDS) };
                    (1..n).map(|j| put(pair, j as f64 / n as f64)).collect::<Option<Vec<V3>>>().filter(|on| !on.is_empty()).map(Put::New)
                };
                let of = |(k, &e): (usize, &u32)| {
                    let ids = &edges[e as usize].0;
                    Some(([ids[0], ids[1]], bent(k, ids)?))
                };
                group.iter().enumerate().filter_map(of).collect::<Vec<_>>()
            })
            .collect();
        put.sort_unstable_by_key(|p| p.0);
        let mut along: FxMap<[u32; 2], (u32, u32)> = FxMap::default();
        for (e, on) in put {
            let at = match on {
                Put::Old(v) => (v, 1),
                Put::New(on) => {
                    let from = verts.len();
                    verts.extend(on);
                    (from as u32, (verts.len() - from) as u32)
                }
            };
            along.insert(e, at);
        }
        if !along.is_empty() {
            idle = 0;
        }
        normal.resize(verts.len(), None);
        stepped.resize(verts.len(), any);
        *tris = split(tris, &along);
    }
    round_edges(verts, tris, &mut normal, &|pts| over(pts).0, ctx, h);
    // Nor may the chords leave one folded over a hole.
    flatten(verts, tris);
    // A corner off the rims has its one face's normal. On a rim, that of the face that holds all three corners.
    let known = |t: &[u32; 3]| t.map(|v| normal[v as usize].unwrap_or([0.0; 3]));
    let mut looks: Vec<[V3; 3]> = tris.iter().map(known).collect();
    let rimmed: Vec<u32> = (0..tris.len() as u32).filter(|&t| tris[t as usize].iter().any(|&v| normal[v as usize].is_none())).collect();
    let read = blocks(rimmed.iter().map(|&t| verts[tris[t as usize][0] as usize]), h).into_par_iter().flat_map_iter(|group| {
        let group: Vec<usize> = group.into_iter().map(|k| rimmed[k as usize] as usize).collect();
        let pts: Vec<V3> = group.iter().flat_map(|&t| tris[t]).map(|v| verts[v as usize]).collect();
        let faces = near(&pts);
        let read = faces.read(ctx, &pts, &faces.all());
        let on = faces.on(&read, &pts);
        let look = |(k, t): (usize, usize)| {
            let sum = known(&tris[t]).into_iter().fold([0.0; 3], v3::add);
            let way = v3::direction(sum).or_else(|| v3::direction(v3::normal([0, 1, 2].map(|i| pts[3 * k + i])))).unwrap_or([0.0; 3]);
            let facing = |n: &[V3; 3]| v3::dot(n.iter().copied().fold([0.0; 3], v3::add), way);
            let held = (0..on.len()).filter(|&f| (0..3).all(|i| on[f][3 * k + i])).filter_map(|f| {
                let n = [read[f][3 * k]?.1, read[f][3 * k + 1]?.1, read[f][3 * k + 2]?.1];
                Some(if facing(&n) < 0.0 { n.map(|n| v3::scale(n, -1.0)) } else { n })
            });
            (t, held.max_by(|a, b| facing(a).total_cmp(&facing(b))).unwrap_or([v3::direction(sum).unwrap_or([0.0; 3]); 3]))
        };
        group.iter().copied().enumerate().map(look).collect::<Vec<_>>()
    });
    for (t, look) in read.collect::<Vec<_>>() {
        looks[t] = look;
    }
    looks
}

/// Where a flat face starts to round its normal does not change abruptly. A parabola fitted
/// across that join lifts the flat off its plane. Cut there first, then halve long arcs on
/// the rounded side. Cutting in one pass leaves diagonals running back across the join.
fn round_edges(verts: &mut Vec<V3>, tris: &mut Vec<[u32; 3]>, normal: &mut Vec<Option<V3>>, over: &(dyn Fn(&[V3]) -> Arc<Tape> + Sync), ctx: &Ctx, h: f64) {
    let tol = h * BOW;
    let mid = |p, q| v3::scale(v3::add(p, q), 0.5);
    for join in [true, false] {
        let cut = |a: u32, b: u32| {
            let (p, q) = (verts[a as usize], verts[b as usize]);
            let (n, m) = (normal[a as usize]?, normal[b as usize]?);
            let d = v3::sub(q, p);
            let (x, y) = (-v3::dot(d, n), v3::dot(d, m));
            let cos = v3::dot(n, m);
            if x * y <= 0.0 || !(0.0..1.0).contains(&cos) {
                return None;
            }
            // A circular chord stands off both tangent planes equally. If it runs on over
            // a flat at p, project onto the flat until the remaining chord has y = x.
            let start = if join {
                if y.abs() - x.abs() <= tol {
                    return None;
                }
                v3::add(p, v3::scale(v3::add(d, v3::scale(n, x)), (y - x) / (y + cos * x)))
            } else {
                if a > b || (x - y).abs() > tol {
                    return None;
                }
                p
            };
            let sum = v3::add(n, m);
            let c = 0.5 * v3::norm(sum); // cosine of half the turn
            // The greatest gap between a circular arc and the parabola through its
            // ends and midpoint is R(1-c)²/(4(1+c)), with |x| = 2R(1-c²).
            if !join && x.abs() * (1.0 - c) <= 8.0 * (1.0 + c).powi(2) * tol {
                return None;
            }
            let axis = v3::scale(sum, 0.5 / c);
            let half = v3::add(mid(start, q), v3::scale(axis, x / (2.0 + 2.0 * c)));
            Some(([a.min(b), a.max(b)], [half, start, mid(p, start)], [axis, n, n]))
        };
        let mut cuts = Vec::new();
        for t in tris.iter() {
            for i in 0..3 {
                if let Some(c) = cut(t[i], t[(i + 1) % 3]) {
                    cuts.push(c);
                }
            }
        }
        if cuts.is_empty() {
            continue;
        }
        cuts.sort_unstable_by_key(|c| c.0);
        cuts.dedup_by_key(|c| c.0);
        // Ask the part for both position and slope halfway round the arc. For a join
        // check the join itself and the middle of the flat too.
        let count = if join { 3 } else { 1 };
        let accepted: Vec<_> = blocks(cuts.iter().map(|c| c.1[0]), h)
            .into_par_iter()
            .flat_map_iter(|group| {
                let pts: Vec<V3> = group.iter().flat_map(|&i| &cuts[i as usize].1[..count]).copied().collect();
                let check = eval::eval_grads(&over(&pts), ctx, &pts);
                group
                    .into_iter()
                    .zip(check.chunks_exact(count))
                    .filter_map(|(i, found)| {
                        let (edge, ps, ns) = cuts[i as usize];
                        let agrees = ns.iter().zip(found).all(|(n, g)| plane(g).is_some_and(|(d, m)| d.abs() < tol && v3::norm(v3::sub(*n, m)) < BOW));
                        agrees.then_some((edge, ps[join as usize], ns[join as usize]))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut along = FxMap::default();
        for (edge, p, n) in accepted {
            along.insert(edge, (verts.len() as u32, 1));
            verts.push(p);
            normal.push(Some(n));
        }
        if !along.is_empty() {
            *tris = split(tris, &along);
        }
    }
}

fn cut_corner(p: [V3; 3], near: &(dyn Fn(&[V3]) -> Faces + Sync), ctx: &Ctx) -> Option<V3> {
    let faces = near(&p);
    let on = faces.on(&faces.read(ctx, &p, &faces.all()), &p);
    if on.iter().any(|on| on.iter().all(|x| *x)) {
        return None;
    }
    let [ab, bc, ca]: [Vec<usize>; 3] = std::array::from_fn(|k| (0..on.len()).filter(|&f| on[f][k] && on[f][(k + 1) % 3]).collect());
    let mid = v3::scale(v3::add(p[0], v3::add(p[1], p[2])), 1.0 / 3.0);
    let most = (0..3).map(|k| v3::norm(v3::sub(p[k], p[(k + 1) % 3]))).fold(0.0, f64::max);
    ab.iter().find_map(|&f| bc.iter().find_map(|&g| ca.iter().find_map(|&h| faces.meet(ctx, &[f, g, h], mid, most))))
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Corner,
    Skip,
    Chord,
}

/// What an edge is cut at: a vertex, or new points.
enum Put {
    Old(u32),
    New(Vec<V3>),
}

/// An edge with a triangle on either side: its ends, the corners across, and the triangles.
type Edge = ([u32; 4], [u32; 2]);

/// The edges `of` picks.
fn edges(tris: &[[u32; 3]], of: impl Fn(u32, u32) -> bool + Sync) -> Vec<Edge> {
    let side = |(i, t): (usize, &[u32; 3])| {
        let (t, i) = (*t, i as u32);
        [0, 1, 2].map(|k| (t[k], t[(k + 1) % 3], t[(k + 2) % 3])).into_iter().filter(|&(a, b, _)| of(a, b)).map(move |(a, b, c)| ([a.min(b), a.max(b)], c, i)).collect::<Vec<_>>()
    };
    let mut sides: Vec<([u32; 2], u32, u32)> = tris.par_iter().enumerate().flat_map_iter(side).collect();
    sides.par_sort_unstable();
    sides.chunk_by(|a, b| a.0 == b.0).filter_map(|s| <&[_; 2]>::try_from(s).ok()).map(|&[([a, b], c, s), (_, d, t)]| ([a, b, c, d], [s, t])).collect()
}

/// The edges whose two triangles lie back on each other.
fn folds(verts: &[V3], tris: &[[u32; 3]]) -> Vec<Edge> {
    let own = |t: [u32; 3]| v3::direction(v3::normal(t.map(|v| verts[v as usize]))).unwrap_or([0.0; 3]);
    edges(tris, |_, _| true).into_iter().filter(|(_, [s, t])| v3::dot(own(tris[*s as usize]), own(tris[*t as usize])) < -RIM).collect()
}

/// Where the points along a rim run back over themselves, the triangles beside it lie over each other, and turning an
/// edge does not part them: a face would take its load there twice. A point beside such a fold, or of three in a line,
/// is drawn into one beside it that lies on all its own faces, where its triangles then cover less.
fn gather(verts: &[V3], tris: &mut Vec<[u32; 3]>, folds: &[Edge], h: f64) -> bool {
    use std::collections::BTreeSet;
    let normal = |t: [u32; 3]| v3::normal(t.map(|v| verts[v as usize]));
    let size = |t: [u32; 3]| v3::norm(normal(t));
    let line = |t: [u32; 3]| size(t) <= tie(h, verts[t[0] as usize]) * (0..3).map(|k| v3::norm(v3::sub(verts[t[k] as usize], verts[t[(k + 1) % 3] as usize]))).fold(0.0, f64::max);
    let mut of: BTreeSet<u32> = folds.iter().flat_map(|e| e.0).collect();
    of.extend(tris.par_iter().filter(|&&t| line(t)).flat_map_iter(|t| *t).collect::<Vec<u32>>());
    if of.is_empty() {
        return false;
    }
    let mut about: FxMap<u32, Vec<u32>> = tris.iter().filter(|t| t.iter().any(|v| of.contains(v))).flatten().map(|&v| (v, Vec::new())).collect();
    for (i, t) in tris.iter().enumerate() {
        t.iter().for_each(|v| {
            if let Some(about) = about.get_mut(v) {
                about.push(i as u32);
            }
        });
    }
    let mut todo = of.clone();
    while let Some(v) = todo.pop_first() {
        let beside = |v: u32| about[&v].iter().flat_map(|&t| tris[t as usize]).filter(|&x| x != v).collect::<BTreeSet<u32>>();
        let (near, fan) = (beside(v), about[&v].clone());
        // Not one on the border of what is meshed, which its triangles do not go all the way round.
        if near.len() != fan.len() {
            continue;
        }
        let drawn = |t: u32, w: u32| tris[t as usize].map(|x| if x == v { w } else { x });
        let covers = |w: u32| fan.iter().map(|&t| size(drawn(t, w))).sum::<f64>();
        let held = |w: u32| {
            let off = v3::sub(verts[w as usize], verts[v as usize]);
            let on = |n: V3| v3::dot(n, off).abs() <= BOW * h;
            fan.iter().all(|&t| if line(tris[t as usize]) { line(drawn(t, w)) } else { v3::direction(normal(tris[t as usize])).is_none_or(on) })
        };
        // The two may share no more than the corners across their edge, or the mesh is tied there.
        let free = |w: u32| beside(w).intersection(&near).count() == 2;
        let best = near.iter().filter(|&&w| held(w) && free(w)).map(|&w| (covers(w), w)).min_by(|a, b| a.0.total_cmp(&b.0));
        let most = covers(v) * if fan.iter().any(|&t| line(tris[t as usize])) { 1.0 + 1e-9 } else { 1.0 - 1e-9 };
        let Some((_, w)) = best.filter(|b| b.0 <= most) else { continue };
        for t in fan {
            let gone = tris[t as usize].contains(&w);
            tris[t as usize] = tris[t as usize].map(|x| if x == v { w } else { x });
            if gone {
                tris[t as usize].iter().for_each(|x| about.get_mut(x).expect("beside it").retain(|&i| i != t));
            } else {
                about.get_mut(&w).expect("beside it").push(t);
            }
        }
        about.insert(v, Vec::new());
        todo.extend(near.intersection(&of));
    }
    let had = tris.len();
    tris.retain(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
    tris.len() < had
}

/// Two triangles of one face, folded back on each other beside its rim: turn their edge across.
fn unfold(verts: &[V3], tris: &mut [[u32; 3]], folds: Vec<Edge>, near: &(dyn Fn(&[V3]) -> Faces + Sync), ctx: &Ctx, h: f64) -> bool {
    let folds: Vec<Vec<Edge>> = blocks(folds.iter().map(|e| verts[e.0[0] as usize]), h)
        .par_iter()
        .map(|group| {
            let group: Vec<_> = group.iter().map(|&k| folds[k as usize]).collect();
            let pts: Vec<V3> = group.iter().flat_map(|e| e.0).map(|v| verts[v as usize]).collect();
            let faces = near(&pts);
            let on = faces.on(&faces.read(ctx, &pts, &faces.all()), &pts);
            group.into_iter().enumerate().filter(|(k, _)| on.iter().any(|on| on[4 * k..4 * k + 4].iter().all(|x| *x))).map(|(_, e)| e).collect()
        })
        .collect();
    let mut turned = vec![false; tris.len()];
    for ([a, b, c, d], [s, t]) in folds.into_iter().flatten() {
        let (s, t) = (s as usize, t as usize);
        if turned[s] || turned[t] {
            continue;
        }
        // As `s` runs along the edge.
        let k = tris[s].iter().position(|&v| v == c).expect("the corner across");
        let (a, b) = if tris[s][(k + 1) % 3] == a { (a, b) } else { (b, a) };
        let size = |t: [u32; 3]| v3::norm(v3::normal(t.map(|v| verts[v as usize])));
        // Laid flat the two cover less, so this ends.
        if size([a, d, c]) + size([d, b, c]) < (1.0 - 1e-9) * (size(tris[s]) + size(tris[t])) {
            (turned[s], turned[t]) = (true, true);
            (tris[s], tris[t]) = ([a, d, c], [d, b, c]);
        }
    }
    turned.contains(&true)
}

/// How near rounding brings a point to a face it is on.
fn tie(h: f64, p: V3) -> f64 {
    p.iter().fold(1e-9 * h, |t, x| t.max(1e4 * f64::EPSILON * x.abs()))
}

/// Points that lie together, by index.
fn blocks(pts: impl Iterator<Item = V3>, h: f64) -> Vec<Vec<u32>> {
    let mut order: Vec<([i64; 3], u32)> = pts.enumerate().map(|(k, p)| (p.map(|x| (x / (8.0 * h)).floor() as i64), k as u32)).collect();
    order.par_sort_unstable();
    order.chunk_by(|a, b| a.0 == b.0).flat_map(|g| g.chunks(256)).map(|g| g.iter().map(|x| x.1).collect()).collect()
}

/// Each triangle with the points put along its edges, fanned from the corner across. Points that skip each other bring
/// back an edge its own cut took away: that one stays, or there is no end to it.
pub(super) fn split(tris: &[[u32; 3]], along: &FxMap<[u32; 2], (u32, u32)>) -> Vec<[u32; 3]> {
    // Each cut point splits one triangle on either side. Most edges take a single point.
    let points: usize = along.values().map(|&(_, n)| n as usize).sum();
    let mut out = Vec::with_capacity(tris.len() + 2 * points);
    let mut todo = Vec::new();
    // Depth first, so each piece inherits a prefix of the current path.
    let mut done = Vec::new();
    for t in tris {
        todo.push((*t, 0));
        while let Some((t, depth)) = todo.pop() {
            done.truncate(depth);
            // One whose edge was cut at its own corner across.
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                continue;
            }
            let cut = (0..3).find_map(|k| {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let e = [a.min(b), a.max(b)];
                along.get(&e).filter(|_| !done.contains(&e)).map(|&(from, n)| (a, b, c, from, n))
            });
            let Some((a, b, c, from, n)) = cut else {
                out.push(t);
                continue;
            };
            done.push([a.min(b), a.max(b)]);
            let mut last = a;
            for j in 0..n {
                let p = if a < b { from + j } else { from + n - 1 - j };
                todo.push(([last, p, c], done.len()));
                last = p;
            }
            todo.push(([last, b, c], done.len()));
        }
    }
    out
}

/// A field's distance to its zero and the way it rises, by its own slope.
fn plane(g: &[f64; 4]) -> Option<(f64, V3)> {
    let len = v3::norm([g[1], g[2], g[3]]);
    (len > 0.0 && len.is_finite() && g[0].is_finite()).then(|| (g[0] / len, [g[1] / len, g[2] / len, g[3] / len]))
}

/// A value, its level on the face, and 1, or -1 where it falls on the way out of the part.
type Face = (usize, f64, f64);

/// The faces that join where value `from` is at its level: what its maxes and mins read, through any scale, offset,
/// shell or factor.
fn joined(tape: &Tape, constant: &dyn Fn(u32) -> Option<f64>, from: Face) -> Vec<Face> {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let mut todo = vec![from];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    while let Some((at, level, way)) = todo.pop() {
        if !seen.insert((at, f64::to_bits(level))) {
            continue;
        }
        let ins = &tape.ssa[at];
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Const(_) => {}
            Op::Bin(BinOp::Max | BinOp::Min) => todo.extend([(a, level, way), (b, level, way)]),
            Op::Bin(BinOp::Emax) if level == 0.0 => todo.extend([(a, level, way), (b, level, way)]),
            Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read => todo.push((a, level, way)),
            Op::Un(UnOp::Neg) => todo.push((a, -level, -way)),
            Op::Un(UnOp::Abs) if level > 0.0 => todo.extend([(a, level, way), (a, -level, -way)]),
            Op::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)) => match (op, constant(ins.a), constant(ins.b)) {
                (BinOp::Add, None, Some(c)) => todo.push((a, level - c, way)),
                (BinOp::Add, Some(c), None) => todo.push((b, level - c, way)),
                (BinOp::Sub, None, Some(c)) => todo.push((a, level + c, way)),
                (BinOp::Sub, Some(c), None) => todo.push((b, c - level, -way)),
                (BinOp::Mul, None, Some(c)) if c != 0.0 => todo.push((a, level / c, way * c.signum())),
                (BinOp::Mul, Some(c), None) if c != 0.0 => todo.push((b, level / c, way * c.signum())),
                (BinOp::Mul, None, None) if level == 0.0 => todo.extend([(a, level, way), (b, level, way)]),
                (BinOp::Div, None, Some(c)) if c != 0.0 => todo.push((a, level * c, way * c.signum())),
                (BinOp::Div, None, None) if level == 0.0 => todo.push((a, level, way)),
                _ => out.push((at, level, way)),
            },
            _ => out.push((at, level, way)),
        }
    }
    out
}

/// `faces`, with one that turns within `bounds` taken as the smooth faces that meet there: a gable of `|x|` as its two
/// slopes, a max under a factor as its terms. With them the faces where it may jump, which are no value's zero: what a
/// select asks, and each whole number a floor passes. The tape that reads them all, where any turns.
fn smooth(tape: &Tape, ctx: &Ctx, bounds: [I; 3], faces: &mut Vec<Face>, constant: &dyn Fn(u32) -> Option<f64>) -> (Option<Tape>, Vec<Face>) {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::{Ins, Op};
    use std::collections::BTreeSet;
    // What a value is made of here. What a frame reads stays whole.
    let args = |i: usize| {
        let ins = &tape.ssa[i];
        let n = match ins.op {
            Op::Un(_) | Op::Bin(_) | Op::Select | Op::Tag(_) | Op::Real => ins.args().1,
            Op::Lipschitz => 1,
            _ => 0,
        };
        [ins.a, ins.b, ins.c].into_iter().take(n).map(|a| a as usize)
    };
    let chooses = |i: usize| matches!(tape.ssa[i].op, Op::Un(UnOp::Abs | UnOp::Floor) | Op::Bin(BinOp::Min | BinOp::Max) | Op::Select);
    // What `at` is made of, each choice settled in `ways` as it goes.
    let cone = |at: usize, ways: &FxMap<usize, i32>| {
        let (mut seen, mut todo) = (BTreeSet::new(), vec![at]);
        while let Some(i) = todo.pop() {
            if tape.axes_read(i) != 0 && seen.insert(i) {
                let ins = &tape.ssa[i];
                match (ins.op, ways.get(&i)) {
                    (Op::Bin(_), Some(&way)) => todo.push([ins.a, ins.b][way as usize] as usize),
                    (Op::Select, Some(&way)) => todo.push([ins.b, ins.c][way as usize] as usize),
                    (Op::Un(UnOp::Floor), Some(_)) => {}
                    _ => todo.extend(args(i)),
                }
            }
        }
        seen
    };
    let made: BTreeSet<usize> = faces.iter().flat_map(|f| cone(f.0, &FxMap::default())).filter(|&i| chooses(i)).collect();
    if made.is_empty() {
        return (None, Vec::new());
    }
    let over = eval::eval_interval_every(tape, ctx, bounds);
    // The ways a choice may go here: its first or second, a floor's whole numbers.
    let turns = |i: usize| -> std::ops::Range<i32> {
        let ins = &tape.ssa[i];
        let (a, b) = (over[ins.a as usize], over[ins.b as usize]);
        match ins.op {
            Op::Un(UnOp::Floor) if a.lo.floor() < a.hi.floor() && a.lo.abs().max(a.hi.abs()) < 1e9 => a.lo.floor() as i32..a.hi.floor() as i32 + 1,
            Op::Bin(BinOp::Min | BinOp::Max) if !(a.lo > b.hi || b.lo > a.hi) => 0..2,
            Op::Un(UnOp::Abs) | Op::Select if !(a.lo > 0.0 || a.hi < 0.0) => 0..2,
            _ => 0..0,
        }
    };
    let mut more: Vec<Ins> = Vec::new();
    let mut split = |&(at, level, way): &Face| {
        let (mut todo, mut done) = (vec![FxMap::default()], Vec::new());
        while let Some(ways) = todo.pop() {
            let made = cone(at, &ways);
            match made.iter().rev().find(|&i| !turns(*i).is_empty() && !ways.contains_key(i)) {
                Some(&i) => todo.extend(turns(i).take(SMOOTH + 1).map(|way| {
                    let mut ways = ways.clone();
                    ways.insert(i, way);
                    ways
                })),
                None => done.push((ways, made)),
            }
            if todo.len() + done.len() > SMOOTH {
                return vec![(at, level, way)];
            }
        }
        let face = |(ways, made): (FxMap<usize, i32>, BTreeSet<usize>)| {
            // Each value as this face reads it, where that is another.
            let mut now: FxMap<usize, u32> = FxMap::default();
            for i in made {
                let ins = tape.ssa[i];
                let read = |a: u32| now.get(&(a as usize)).copied().unwrap_or(a);
                let [a, b, c] = [ins.a, ins.b, ins.c].map(read);
                let mut put = |op, a, b, c| {
                    more.push(Ins { op, out: 0, a, b, c });
                    (tape.ssa.len() + more.len() - 1) as u32
                };
                let new = match (ins.op, ways.get(&i)) {
                    (Op::Un(UnOp::Floor), Some(&n)) => put(Op::Const(f64::from(n)), 0, 0, 0),
                    (Op::Un(_) | Op::Bin(_), Some(0)) => a,
                    (Op::Un(_), Some(_)) => put(Op::Un(UnOp::Neg), a, 0, 0),
                    (Op::Bin(_), Some(_)) | (Op::Select, Some(0)) => b,
                    (Op::Select, Some(_)) => c,
                    _ if args(i).all(|a| !now.contains_key(&a)) => continue,
                    (Op::Tag(_) | Op::Real | Op::Lipschitz, _) => a,
                    (op, _) => put(op, a, b, c),
                };
                now.insert(i, new);
            }
            (now.get(&at).map_or(at, |&n| n as usize), level, way)
        };
        done.into_iter().map(face).collect::<Vec<_>>()
    };
    let jumps = |i: usize| {
        let levels = match tape.ssa[i].op {
            Op::Select if !turns(i).is_empty() => 0..1,
            Op::Un(UnOp::Floor) => turns(i).start + 1..turns(i).end,
            _ => 0..0,
        };
        levels.take(SMOOTH).flat_map(move |n| joined(tape, constant, (tape.ssa[i].a as usize, f64::from(n), 1.0)))
    };
    let jumps: Vec<Face> = made.into_iter().flat_map(jumps).collect();
    *faces = faces.iter().flat_map(&mut split).collect();
    let jumps = jumps.iter().flat_map(&mut split).collect();
    ((!more.is_empty()).then(|| tape.appended(&more)), jumps)
}

/// A field and the faces its zero joins, each a value and its level.
struct Faces {
    tape: Arc<Tape>,
    /// What reads the faces, where the field's own tape does not.
    by: Option<Tape>,
    faces: Vec<Face>,
    /// From here on they are where it jumps.
    jumps: usize,
    h: f64,
}

impl Faces {
    fn of(tape: Arc<Tape>, ctx: &Ctx, bounds: [I; 3], h: f64) -> Faces {
        // A radius or an offset may be a parameter.
        let constant = |i: u32| (tape.axes_read(i as usize) == 0).then(|| eval::eval_point(&tape.cone(i as usize), ctx, [0.0; 3]));
        let mut faces = joined(&tape, &constant, (tape.ssa.len() - 1, 0.0, 1.0));
        let (by, mut steps) = smooth(&tape, ctx, bounds, &mut faces, &constant);
        for faces in [&mut faces, &mut steps] {
            faces.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            faces.dedup();
        }
        let jumps = faces.len();
        faces.extend(steps);
        Faces { tape, by, faces, jumps, h }
    }

    /// Per face of `of`, the points' distances to it and its ways out of the part.
    fn read(&self, ctx: &Ctx, pts: &[V3], of: &[usize]) -> Vec<Vec<Option<(f64, V3)>>> {
        let mut ids: Vec<usize> = of.iter().map(|&f| self.faces[f].0).collect();
        ids.sort_unstable();
        ids.dedup();
        let read = eval::eval_grads_at(self.by.as_ref().unwrap_or(&self.tape), ctx, pts, &ids);
        let row = |f: &usize| {
            let (id, level, way) = self.faces[*f];
            read[ids.binary_search(&id).expect("read")].iter().map(|g| plane(&[way * (g[0] - level), way * g[1], way * g[2], way * g[3]])).collect()
        };
        of.iter().map(row).collect()
    }

    fn all(&self) -> Vec<usize> {
        (0..self.faces.len()).collect()
    }

    /// How near 0 a field reads on its face: no nearer than `p`'s own rounding.
    fn tie(&self, p: V3) -> f64 {
        tie(self.h, p)
    }

    /// Per face `read`, the points it holds.
    fn on(&self, read: &[Vec<Option<(f64, V3)>>], pts: &[V3]) -> Vec<Vec<bool>> {
        let holds = |f: &Vec<Option<(f64, V3)>>| f.iter().zip(pts).map(|(d, p)| d.is_some_and(|(d, _)| d.abs() <= self.tie(*p))).collect();
        read.iter().map(holds).collect()
    }

    /// Per point, the nearest of a jump that is the part's surface within a cell, and the way out of the part there.
    fn jumps_by(&self, ctx: &Ctx, pts: &[V3]) -> Vec<Option<(V3, V3)>> {
        let jumps: Vec<usize> = (self.jumps..self.faces.len()).collect();
        if jumps.is_empty() {
            return vec![None; pts.len()];
        }
        let read = self.read(ctx, pts, &jumps);
        let nearest = |(k, &p): (usize, &V3)| {
            let mut by: Vec<(f64, usize)> = read.iter().zip(&jumps).filter_map(|(r, &j)| Some((r[k]?.0.abs(), j))).filter(|b| b.0 <= self.h).collect();
            by.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let (q, j) = by.into_iter().find_map(|(_, j)| Some((self.meet(ctx, &[j], p, self.h)?, j)))?;
            let n = self.read(ctx, &[q], &[j])[0][0]?.1;
            let within = eval::eval_point(&self.tape, ctx, v3::add(q, v3::scale(n, self.tie(q)))) < 0.0;
            Some((q, if within { v3::scale(n, -1.0) } else { n }))
        };
        pts.iter().enumerate().map(nearest).collect()
    }

    /// Where the faces `on` meet on the part's own surface, by the least step from `p` to all at once.
    fn meet(&self, ctx: &Ctx, on: &[usize], p: V3, most: f64) -> Option<V3> {
        let mut q = p;
        for _ in 0..STEPS {
            let mut m = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            let (mut d, mut n) = ([0.0; 3], [[0.0; 3]; 3]);
            for (j, g) in self.read(ctx, &[q], on).iter().enumerate() {
                (d[j], n[j]) = g[0]?;
            }
            for a in 0..on.len() {
                for b in 0..on.len() {
                    m[a][b] = v3::dot(n[a], n[b]);
                }
            }
            let less = |d: V3| {
                let w = v3::solve3(&m, d);
                (0..on.len()).fold(q, |q, j| v3::sub(q, v3::scale(n[j], w[j])))
            };
            if d.iter().all(|d| d.abs() <= 1e-3 * self.tie(q)) {
                // A face may run on past its own within the part, and beside a jump the field need be 0 on neither side. Each
                // that meets here parts material from air: from some corner between them, a hair off it, to the one across.
                let tie = self.tie(q);
                let off = |c: usize, j: usize| if c >> j & 1 == 0 { tie } else { -tie };
                let corners: Vec<V3> = (0..1usize << on.len()).map(|c| less(std::array::from_fn(|j| if j < on.len() { off(c, j) } else { 0.0 }))).collect();
                let mut v = Vec::new();
                eval::eval_points(&self.tape, ctx, &corners, &mut v);
                return (0..on.len()).all(|j| (0..v.len()).any(|c| (v[c] < 0.0) != (v[c ^ (1 << j)] < 0.0))).then_some(q);
            }
            q = less(d);
            if !(v3::norm(v3::sub(q, p)) <= most) {
                return None;
            }
        }
        None
    }
}
