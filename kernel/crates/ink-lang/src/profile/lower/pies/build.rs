use super::*;

/// The straight profile and its pies as read at m, with what must hold for them to be the
/// piece's profile (boxed over lo..hi).
pub(super) fn built(mv: &walls::Path, m: f64, lo: f64, hi: f64, allow: f64, corners: bool) -> Option<(Built, Vec<Cond>)> {
    use curve::{padd, pdot, pk, pscale, xlin, xsub};
    let n = mv.pts.len();
    let slack = 100.0 * mv.eps;
    let at = |p: &XP| curve::at(p, m);
    let v = |x: &X| x.at(m);
    let wall_of = |e: usize| mv.on_walls[e].iter().copied().find(|w| mv.on_walls[(e + 1) % n].contains(w) && mv.planes[*w].is_some());
    let alike = |a: usize, b: usize| {
        let ((c0, r0), (c1, r1)) = (&mv.circles[a], &mv.circles[b]);
        [0.0, 1.0].iter().all(|&t| norm(sub(curve::at(c0, t), curve::at(c1, t))) <= slack && (r0.at(t) - r1.at(t)).abs() <= slack)
    };
    // The loop as walls and arcs (an arc's run of edges on one circle), from a wall.
    enum F {
        Line(usize),
        Arc(usize, usize),
    }
    let start = (0..n).find(|&e| !mv.arcs[e])?;
    let mut feats = Vec::new();
    let mut k = 0;
    while k < n {
        let e = (start + k) % n;
        k += 1;
        if !mv.arcs[e] {
            wall_of(e)?;
            feats.push(F::Line(e));
            continue;
        }
        let mut last = e;
        while k < n && mv.arcs[(start + k) % n] && alike(e, (start + k) % n) {
            last = (start + k) % n;
            k += 1;
        }
        feats.push(F::Arc(e, last));
    }
    let nf = feats.len();
    let turn = chord_area(&mv.pts.iter().map(at).collect::<Vec<_>>()).signum();
    if turn == 0.0 {
        return None;
    }
    let mut pies: Vec<Pie> = Vec::new();
    let mut spts: Vec<(XP, Vec<usize>)> = Vec::new();
    let mut planes = mv.planes.clone();
    for (fi, f) in feats.iter().enumerate() {
        let prev = &feats[(fi + nf - 1) % nf];
        let F::Arc(first, last) = *f else {
            if let (F::Line(e), F::Line(_)) = (f, prev) {
                spts.push((mv.pts[*e].clone(), mv.on_walls[*e].clone()));
            }
            continue;
        };
        let (F::Line(ea), F::Line(eb)) = (prev, &feats[(fi + 1) % nf]) else { return None };
        let (c, r) = mv.circles[first].clone();
        if !linear_p(&c) || !curve::linear(&r) {
            return None;
        }
        let ends = [mv.pts[first].clone(), mv.pts[(last + 1) % n].clone()];
        let walls = [wall_of(*ea)?, wall_of(*eb)?];
        let plane = |w: usize| mv.planes[w].expect("a line wall");
        let n2 = walls.map(|w| plane(w).0);
        let k2 = walls.map(|w| {
            let (_, k, s) = plane(w);
            xlin(k + s * mv.z[0], k + s * mv.z[1])
        });
        let d2 = [0, 1].map(|j| xsub(&k2[j], &pdot(&pk(n2[j]), &c)));
        let q2 = [0, 1].map(|j| padd(&c, &pscale(&pk(n2[j]), &d2[j])));
        let (cm, rm, em) = (at(&c), v(&r), ends.clone().map(|p| at(&p)));
        let convex = turn * cross(sub(em[1], em[0]), sub(cm, em[0])) > 0.0;
        let w = if convex { turn } else { -turn };
        let mid = add(cm, mul(unit(add(sub(em[0], cm), sub(em[1], cm))), rm));
        let ray = cross(n2[0], n2[1]).abs() <= 1e-6 && dot(n2[0], n2[1]) > 0.0 && v(&d2[0]).signum() == v(&d2[1]).signum();
        if ray && norm(sub(at(&q2[1]), at(&q2[0]))) <= slack {
            // Its walls one line where it runs, the arc pokes past it by at most r - |d|.
            // The polygon's field is declared good only to its allowance (it is lowered
            // `allowed` by that width), and `vanished` holds that poke under three
            // quarters of it over the whole span by intervals, so reading the arc as that
            // line's corner stays within what the polygon promises, a quarter to spare.
            vanished(&c, &r, &ends, &d2, &q2, slack, 0.75 * allow, lo, hi)?;
            spts.push((q2[0].clone(), walls.to_vec()));
            continue;
        }
        let mut lines: Vec<(P, XP, f64)> = if ray {
            let u = sub(at(&q2[1]), at(&q2[0]));
            if !(norm(u) > slack) {
                return None;
            }
            vec![(perp(unit(u)), q2[0].clone(), 0.0)]
        } else {
            n2.iter().map(|&nv| (perp(nv), c.clone(), 0.0)).collect()
        };
        // A line through the centre keeps the side the other foot is on (the wedge between
        // the feet); one through both feet, the arc's.
        let other = [at(&q2[1]), at(&q2[0])];
        for (j, l) in lines.iter_mut().enumerate() {
            let sg = dot(l.0, sub(if ray { mid } else { other[j] }, at(&l.1)));
            if !(sg.abs() > slack) {
                return None;
            }
            l.2 = sg.signum();
        }
        let (mut side, mut ins) = ([None; 2], [true; 2]);
        for j in 0..2 {
            let l = &lines[j.min(lines.len() - 1)];
            let o = l.2 * dot(l.0, sub(em[j], at(&l.1)));
            let tangent = linear_p(&ends[j]) && o.abs() <= slack && (v(&d2[j]).abs() - rm).abs() <= slack;
            if tangent {
                continue;
            }
            // The arc leaves its first end, and reaches its last, on this side of the wall.
            let ward = if j == 0 { w } else { -w };
            let sd = (ward * cross(sub(em[j], cm), n2[j])).signum();
            if sd == 0.0 || !(o.abs() > slack) {
                return None;
            }
            side[j] = Some(sd);
            ins[j] = o > 0.0;
        }
        let at_s = spts.len();
        let corner = if corners && !ray { corner_of(&c, &r, &n2, &k2, &d2, &lines, m, lo, hi, slack) } else { None };
        if let Some(k) = corner {
            spts.push((k.v.clone(), walls.to_vec()));
            pies.push(Pie { c, r, ends, walls, n: n2, k: k2, d: d2, q: q2, side, lines, corner: Some(k), ins, convex, w, at: at_s, len: 1 });
            continue;
        }
        let mut on = [vec![walls[0]], vec![walls[1]]];
        if ray {
            let (tau, o) = (lines[0].0, [lin_of(&lines[0].1[0])?, lin_of(&lines[0].1[1])?]);
            let (a, b) = (tau[0] * o[0].0 + tau[1] * o[1].0, tau[0] * o[0].1 + tau[1] * o[1].1);
            let s = b / (mv.z[1] - mv.z[0]);
            planes.push(Some((tau, a - s * mv.z[0], s)));
            on.iter_mut().for_each(|w| w.push(planes.len() - 1));
        }
        let [on0, on1] = on;
        spts.push((q2[0].clone(), on0));
        if !ray {
            spts.push((c.clone(), vec![]));
        }
        spts.push((q2[1].clone(), on1));
        pies.push(Pie { c, r, ends, walls, n: n2, k: k2, d: d2, q: q2, side, lines, corner: None, ins, convex, w, at: at_s, len: spts.len() - at_s });
    }
    let ns = spts.len();
    if ns < 3 || pies.is_empty() || !spts.iter().all(|p| linear_p(&p.0)) {
        return None;
    }
    let poly: Vec<P> = spts.iter().map(|p| at(&p.0)).collect();
    let input: Vec<[f64; 3]> = poly.iter().map(|p| [p[0], p[1], 0.0]).collect();
    let (t, lp, tr) = build(&input, mv.eps).ok()?;
    if lp.n() != ns {
        return None;
    }
    let order: Vec<usize> = lp.defs.iter().map(|d| if let Def::Given(i) = *d { Some(i) } else { None }).collect::<Option<_>>()?;
    let pts: Vec<XP> = order.iter().map(|&i| spts[i].0.clone()).collect();
    let mut conds = straight(&pts, &tr.obs, mv.eps, m, lo, hi)?;
    for pie in &pies {
        // A point of the pie, beside its arc's middle, is off the straight profile where
        // the arc bulges out and on it where the arc bulges in.
        let cm = at(&pie.c);
        let u = unit(add(sub(at(&pie.ends[0]), cm), sub(at(&pie.ends[1]), cm)));
        let p = add(cm, mul(u, 0.999 * v(&pie.r)));
        let kept = (0..2).all(|j| {
            let l = &pie.lines[j.min(pie.lines.len() - 1)];
            let on = l.2 * dot(l.0, sub(p, at(&l.1))) > 0.0;
            match pie.side[j] {
                None => on,
                Some(sd) => {
                    let wall = sd * (dot(pie.n[j], p) - v(&pie.k[j])) > 0.0;
                    if pie.ins[j] { on && wall } else { on || wall }
                }
            }
        });
        // Off the loop through c where the arc bulges out, on it where in: the loop through
        // a corner, but for its kite.
        let (kite, wedge) = pie.corner.as_ref().map_or((false, false), |k| {
            let ahead = pie.lines.iter().map(|l| l.2 * dot(l.0, sub(p, at(&l.1))) > 0.0).collect::<Vec<_>>();
            let behind = [0, 1].map(|j| k.e[j] * (dot(pie.n[j], p) - v(&pie.k[j])) < 0.0);
            let kite = ahead.iter().all(|&a| a) && behind[0] && behind[1] && dot(k.u, sub(p, cm)) > k.ahead;
            (kite, (0..2).any(|j| k.wedges[j] && behind[j] && !behind[1 - j] && !ahead[j]))
        });
        if !kept || ((inside(&poly, p) && !kite) || wedge) == pie.convex {
            return None;
        }
        held(pie, &spts, slack, lo, hi, &mut conds);
    }
    // No disc of a corner reaches another pie's.
    let reach_of = |p: &Pie| {
        let r = curve::hull(|t| p.r.at(Sl::of(t)).e, lo, hi)?.hi;
        Some((curve::bounds(&p.c, lo, hi), p.corner.as_ref().map_or(r + slack, |k| k.reach)))
    };
    let discs: Vec<([I; 2], f64)> = pies.iter().map(reach_of).collect::<Option<_>>()?;
    for i in 0..pies.len() {
        for j in i + 1..pies.len() {
            let ((a, ra), (b, rb)) = (discs[i], discs[j]);
            let apart = (0..2).any(|k| a[k].hi + ra + rb < b[k].lo || b[k].hi + ra + rb < a[k].lo);
            if (pies[i].corner.is_some() || pies[j].corner.is_some()) && !apart {
                return None;
            }
        }
    }
    let walls: Vec<Vec<usize>> = order.iter().map(|&i| spts[i].1.clone()).collect();
    // Where the loop's reflex corners are notches its neighbours' walls close over, it is
    // read as that convex loop with each notch carved back out, so no hull line turns.
    if let Some((fpts, fwalls, fills, more)) = filled(&pts, &walls, &planes, mv.z, m, mv.eps) {
        let input: Vec<[f64; 3]> = fpts.iter().map(at).map(|p| [p[0], p[1], 0.0]).collect();
        if let Ok((ft, flp, ftr)) = build(&input, mv.eps)
            && flp.n() == fpts.len()
            && let Some(forder) = flp.defs.iter().map(|d| if let Def::Given(i) = *d { Some(i) } else { None }).collect::<Option<Vec<usize>>>()
        {
            let fpts: Vec<XP> = forder.iter().map(|&i| fpts[i].clone()).collect();
            if let Some(fconds) = straight(&fpts, &ftr.obs, mv.eps, m, lo, hi) {
                conds.extend(fconds);
                conds.extend(more);
                let fwalls = forder.iter().map(|&i| fwalls[i].clone()).collect();
                return Some((Built { t: ft, pts: fpts, walls: fwalls, planes, pies, fills }, conds));
            }
        }
    }
    Some((Built { t, pts, walls, planes, pies, fills: Vec::new() }, conds))
}

/// A plane's signed reach at a moving point, n·p - (k + s z) times sg.
fn plane_at(pl: (P, f64, f64), sg: f64, p: &XP, z: [f64; 2]) -> X {
    use curve::exact::{kx, pdot, pk, xmul, xsub};
    xmul(&kx(sg), &xsub(&pdot(&pk(pl.0), p), &curve::xlin(pl.1 + pl.2 * z[0], pl.1 + pl.2 * z[1])))
}

/// The loop with each reflex corner X (between neighbours Y and Z) filled where the walls
/// before Y and after Z meet at G, and what keeps it the loop: the filled loop convex
/// throughout; G, and no other of its corners, in the quadrant X's two walls leave; X
/// inside it; Y and Z on G's edges. Then the filled loop meets that quadrant in just
/// X, Y, G, Z (its boundary there runs from Y through G to Z alone), which is what the
/// fill adds. None where no corner fills so.
fn filled(pts: &[XP], walls: &[Vec<usize>], planes: &[Option<(P, f64, f64)>], z: [f64; 2], m: f64, eps: f64) -> Option<(Vec<XP>, Vec<Vec<usize>>, Vec<Fill>, Vec<Cond>)> {
    use curve::exact::{pcross, pdot, psub};
    let n = pts.len();
    let at = |i: usize| curve::at(&pts[i % n], m);
    let poly: Vec<P> = (0..n).map(at).collect();
    let turn = chord_area(&poly).signum();
    let common = |i: usize, j: usize| walls[i % n].iter().copied().find(|w| walls[j % n].contains(w) && planes[*w].is_some());
    let plane = |w: usize| planes[w].expect("a line wall");
    let value = |w: usize, p: P| {
        let (nv, k, s) = plane(w);
        dot(nv, p) - (k + s * (z[0] + m * (z[1] - z[0])))
    };
    // Each fill: X's index, its planes in and out with their signs, and G.
    let mut found: Vec<(usize, [usize; 2], [f64; 2], XP, [usize; 2])> = Vec::new();
    let mut used = vec![false; n];
    for x in 0..n {
        let (y, zz) = ((x + n - 1) % n, (x + 1) % n);
        let bend = turn * cross(sub(at(x), at(y)), sub(at(zz), at(x)));
        if !(bend < -eps * (norm(sub(at(x), at(y))) + norm(sub(at(zz), at(x))))) || used[y] || used[x] || used[zz] {
            continue;
        }
        let (Some(pin), Some(pout), Some(py), Some(pz)) = (common(y, x), common(x, zz), common(y + n - 1, y), common(zz, zz + 1)) else { continue };
        let (ny, nz) = (plane(py).0, plane(pz).0);
        let det = cross(ny, nz);
        if pin == py || pout == pz || !(det.abs() > 1e-6) {
            continue;
        }
        let meet = |t: f64| {
            let h = |w: usize| {
                let (_, k, s) = plane(w);
                k + s * (z[0] + t * (z[1] - z[0]))
            };
            let (a, b) = (h(py), h(pz));
            [(a * nz[1] - b * ny[1]) / det, (ny[0] * b - nz[0] * a) / det]
        };
        let (g0, g1) = (meet(0.0), meet(1.0));
        if !g0.iter().chain(&g1).all(|v| v.is_finite()) {
            continue;
        }
        let g = curve::plin(g0, g1);
        let gm = curve::at(&g, m);
        // Positive in the quadrant: on Z's side of the wall in, Y's of the wall out.
        let signs = [value(pin, at(zz)).signum(), value(pout, at(y)).signum()];
        if signs.contains(&0.0) || !(signs[0] * value(pin, gm) > eps && signs[1] * value(pout, gm) > eps) {
            continue;
        }
        [y, x, zz].iter().for_each(|&i| used[i] = true);
        found.push((x, [pin, pout], signs, g, [py, pz]));
    }
    if found.is_empty() {
        return None;
    }
    let mut fpts: Vec<XP> = Vec::new();
    let mut fwalls: Vec<Vec<usize>> = Vec::new();
    let mut gs: Vec<usize> = Vec::new();
    for i in 0..n {
        if let Some(f) = found.iter().find(|f| f.0 == i) {
            gs.push(fpts.len());
            fpts.push(f.3.clone());
            fwalls.push(f.4.to_vec());
        } else if !used[i] {
            fpts.push(pts[i].clone());
            fwalls.push(walls[i].clone());
        }
    }
    let k = fpts.len();
    let fpoly: Vec<P> = fpts.iter().map(|p| curve::at(p, m)).collect();
    let convex = (0..k).all(|i| {
        let (a, b, c) = (fpoly[(i + k - 1) % k], fpoly[i], fpoly[(i + 1) % k]);
        turn * cross(sub(b, a), sub(c, b)) > eps * (norm(sub(b, a)) + norm(sub(c, b)))
    });
    if k < 3 || !convex {
        return None;
    }
    let mut conds: Vec<Cond> = Vec::new();
    for (f, &gi) in found.iter().zip(&gs) {
        let (x, [pin, pout], signs) = (f.0, f.1, f.2);
        let side = |p: &XP| vec![plane_at(plane(pin), signs[0], p, z), plane_at(plane(pout), signs[1], p, z)];
        conds.push((side(&fpts[gi]), Box::new(|b| b[0].lo > 0.0 && b[1].lo > 0.0)));
        for (_, p) in fpts.iter().enumerate().filter(|&(i, _)| i != gi) {
            conds.push((side(p), Box::new(|b| b[0].hi < 0.0 || b[1].hi < 0.0)));
        }
        let xp = &pts[x];
        let edges: Vec<X> = (0..k).map(|i| curve::exact::xmul(&curve::kx(turn), &pcross(&psub(&fpts[(i + 1) % k], &fpts[i]), &psub(xp, &fpts[i])))).collect();
        conds.push((edges, Box::new(|b| b.iter().all(|v| v.lo > 0.0))));
        let (y, zz) = (&pts[(x + n - 1) % n], &pts[(x + 1) % n]);
        let (w, g, nx) = (&fpts[(gi + k - 1) % k], &fpts[gi], &fpts[(gi + 1) % k]);
        let between = vec![pdot(&psub(y, w), &psub(g, y)), pdot(&psub(zz, g), &psub(nx, zz))];
        conds.push((between, Box::new(|b| b[0].lo > 0.0 && b[1].lo > 0.0)));
    }
    let fills = found.iter().map(|f| Fill { planes: f.1, signs: f.2 }).collect();
    Some((fpts, fwalls, fills, conds))
}

/// An arc's walls' corner, where their sides away from c turn under 84 degrees apart:
/// then the profile through c is the profile through the corner but for the kite (where
/// the corner lies past both feet) or with a wedge added (where before one), each
/// bounded, and the kite's part behind its cut lies in the disc (the feet's directions
/// are under 42 degrees from their bisector, and the cut is half the least radius ahead
/// of c). The corner moves linearly, as both walls do.
#[allow(clippy::too_many_arguments)]
fn corner_of(c: &XP, r: &X, n: &[P; 2], k: &[X; 2], d: &[X; 2], lines: &[(P, XP, f64)], m: f64, lo: f64, hi: f64, slack: f64) -> Option<Corner> {
    let det = cross(n[0], n[1]);
    let e = [0, 1].map(|j| d[j].at(m).signum());
    let dirs = [mul(n[0], e[0]), mul(n[1], e[1])];
    let cos = dot(dirs[0], dirs[1]);
    if !(det.abs() > 1e-6 && e.iter().all(|&s| s != 0.0) && cos > 0.1 && linear_p(c)) {
        return None;
    }
    let u = unit(add(dirs[0], dirs[1]));
    let most = |x: &X| curve::hull(|t| x.at(Sl::of(t)).e, lo, hi);
    let rs = most(r)?;
    if !(rs.lo > 0.0) {
        return None;
    }
    let meet = |t: f64| {
        let (a, b) = (k[0].at(t), k[1].at(t));
        [(a * n[1][1] - b * n[0][1]) / det, (n[0][0] * b - n[1][0] * a) / det]
    };
    let (v0, v1) = (meet(0.0), meet(1.0));
    if !v0.iter().chain(&v1).all(|x| x.is_finite()) {
        return None;
    }
    let v = curve::plin(v0, v1);
    let ahead = 0.5 * rs.lo;
    // A wall's wedge is empty where the corner lies past its foot throughout.
    let past = |l: &(P, XP, f64)| most(&curve::exact::xmul(&curve::kx(l.2), &curve::exact::pdot(&curve::pk(l.0), &curve::exact::psub(&v, &l.1)))).map(|i| i.lo > 0.0);
    let wedges = [!past(&lines[0])?, !past(&lines[1])?];
    // The kite and wedges lie within c, the feet, the corner, each line through c where it
    // meets the other wall (|d| / cos out), and a wedge's reach back along its wall.
    let far = most(&curve::pnorm(&curve::psub(&v, c)))?.hi;
    let feet = d.iter().map(|x| most(x).map(|i| i.lo.abs().max(i.hi.abs()))).collect::<Option<Vec<f64>>>()?;
    let mut reach = rs.hi.max(far).max(feet[0].max(feet[1]) / cos);
    if wedges.contains(&true) {
        reach = reach.max(far + ahead / det.abs());
    }
    let reach = reach + slack;
    reach.is_finite().then_some(Corner { v, e, u, ahead, wedges, reach })
}

/// An arc between two walls of one line (their feet on its centre within the slack),
/// held to them: it bulges past them by at most r - |d| (under `by`), over under a
/// quarter turn, its feet together. None where it does not.
#[allow(clippy::too_many_arguments)]
fn vanished(c: &XP, r: &X, ends: &[XP; 2], d: &[X; 2], q: &[XP; 2], slack: f64, by: f64, lo: f64, hi: f64) -> Option<()> {
    use curve::exact::{kx, pcross, pdot, psub, xmul, xsub};
    let mid = 0.5 * (lo + hi);
    let most = |x: &X| curve::hull(|t| x.at(Sl::of(t)).e, lo, hi);
    for dj in d {
        let ds = kx(dj.at(mid).signum());
        let past = most(&xsub(r, &xmul(&ds, dj)))?;
        if !(past.hi <= by && most(&xmul(&ds, dj))?.lo > 0.0) {
            return None;
        }
    }
    let gap = psub(&q[1], &q[0]);
    let (a, b) = (psub(&ends[0], c), psub(&ends[1], c));
    let (along, turn) = (most(&pdot(&a, &b))?, most(&pcross(&a, &b))?);
    (most(&pdot(&gap, &gap))?.hi <= slack * slack && along.lo > 0.0 && turn.lo.abs().max(turn.hi.abs()) < along.lo).then_some(())
}

/// What keeps a straight loop of linearly moving points the construction built for it at m
/// (its hull's sides and runs): its corners unfolded and its edges uncrossed.
fn straight(pts: &[XP], obs: &[Ob], eps: f64, m: f64, lo: f64, hi: f64) -> Option<Vec<Cond>> {
    let slack = 100.0 * eps;
    let mut out: Vec<Cond> = Vec::new();
    for k in 0..pts.len() {
        out.push(walls::corner_cond(pts, eps, m, k));
    }
    walls::crossing_conds(pts, eps, lo, hi, |qs, holds, _, _| out.push((qs, holds)));
    for ob in obs {
        match *ob {
            Ob::Side { a, b, p, on } => {
                let (qs, holds, _) = walls::side_cond(pts, a, b, p, on, slack);
                out.push((qs, holds));
            }
            Ob::Along { p, q, a, b } => {
                let (qs, holds, _) = walls::along_cond(pts, p, q, a, b);
                out.push((qs, holds));
            }
            Ob::Reach { .. } | Ob::Turn { .. } | Ob::Sliver => return None,
        }
    }
    Some(out)
}

/// What keeps a pie the region its path closes: its feet in its disc and on its lines'
/// far rays, its ends on their sides of its lines and under a half turn apart, each
/// angled meeting with a wall on one side and each tangent one tangent, and no other edge
/// of the straight loop in its disc.
fn held(pie: &Pie, spts: &[(XP, Vec<usize>)], slack: f64, lo: f64, hi: f64, out: &mut Vec<Cond>) {
    use curve::exact::{kx, pcross, pdot, pk, psub, xadd, xmul, xsub};
    let (c, r) = (&pie.c, &pie.r);
    let mid = 0.5 * (lo + hi);
    out.push((vec![r.clone()], Box::new(|b| b[0].lo > 0.0)));
    for j in 0..2 {
        let d = &pie.d[j];
        let ds = d.at(mid).signum();
        let gap = xsub(&xmul(&kx(ds), d), r);
        if pie.side[j].is_none() {
            out.push((vec![gap], Box::new(move |b| b[0].lo >= -slack && b[0].hi <= slack)));
            continue;
        }
        out.push((vec![gap, d.clone()], Box::new(move |b| b[0].hi <= slack && if ds > 0.0 { b[1].lo > 0.0 } else { b[1].hi < 0.0 })));
        let ward = if j == 0 { pie.w } else { -pie.w } * pie.side[j].expect("angled");
        out.push((vec![xmul(&kx(ward), &pcross(&psub(&pie.ends[j], c), &pk(pie.n[j])))], Box::new(|b| b[0].lo > 0.0)));
    }
    let line = |l: &(P, XP, f64), p: &XP| xmul(&kx(l.2), &pdot(&pk(l.0), &psub(p, &l.1)));
    let one = pie.lines.len() == 1;
    for j in 0..2 {
        let l = &pie.lines[j.min(pie.lines.len() - 1)];
        let mut qs = vec![line(l, &pie.ends[j]), line(l, &pie.ends[1 - j]), line(l, &pie.q[1 - j])];
        if one {
            qs.push(line(l, &pie.q[j]));
        }
        let (side, ins) = (pie.side[j], pie.ins[j]);
        out.push((
            qs,
            Box::new(move |b| {
                let mine = match side {
                    None => b[0].lo >= -slack && b[0].hi <= slack,
                    Some(_) if ins => b[0].lo > 0.0,
                    Some(_) => b[0].hi < 0.0,
                };
                let feet = if one { b[2].lo >= -slack && b[2].hi <= slack && b[3].lo >= -slack && b[3].hi <= slack } else { b[2].lo >= -slack };
                mine && b[1].lo >= -slack && feet
            }),
        ));
    }
    out.push((vec![xmul(&kx(pie.w), &pcross(&psub(&pie.ends[0], c), &psub(&pie.ends[1], c)))], Box::new(|b| b[0].lo > 0.0)));
    if !one {
        out.push((vec![xmul(&kx(pie.w), &pcross(&psub(&pie.q[0], c), &psub(&pie.q[1], c)))], Box::new(|b| b[0].lo > 0.0)));
    }
    let m = spts.len();
    // Its own path's edges, and the walls' edges into and out of it, are its own.
    let own = |e: usize| (e + m - pie.at) % m < pie.len || (e + 1) % m == pie.at;
    let reach = xadd(r, &kx(slack));
    let mut discs = vec![(xmul(&reach, &reach), r.at(lo).max(r.at(hi)) + slack)];
    if let Some(k) = &pie.corner {
        // The walls' edges into and out of its corner come from and go to the far sides
        // of its lines (so through its feet), and all it reads is clear of other edges.
        let (prev, next) = (&spts[(pie.at + m - 1) % m].0, &spts[(pie.at + 1) % m].0);
        out.push((vec![line(&pie.lines[0], prev), line(&pie.lines[1], next)], Box::new(|b| b[0].hi < 0.0 && b[1].hi < 0.0)));
        discs.push((kx(k.reach * k.reach), k.reach));
    }
    let disc = curve::bounds(c, lo, hi);
    for (rr, rl) in discs {
        for e in (0..m).filter(|&e| !own(e)) {
            let (u, v) = (&spts[e].0, &spts[(e + 1) % m].0);
            let (bu, bv) = (curve::bounds(u, lo, hi), curve::bounds(v, lo, hi));
            if (0..2).any(|k| bu[k].hi.max(bv[k].hi) + rl < disc[k].lo || bu[k].lo.min(bv[k].lo) - rl > disc[k].hi) {
                continue;
            }
            let (wv, ev, cv) = (psub(c, u), psub(v, u), psub(c, v));
            let qs = vec![
                xsub(&pdot(&wv, &wv), &rr),
                xsub(&pdot(&cv, &cv), &rr),
                xsub(&xmul(&pcross(&ev, &wv), &pcross(&ev, &wv)), &xmul(&rr, &pdot(&ev, &ev))),
                pdot(&wv, &ev),
                pdot(&cv, &ev),
            ];
            out.push((qs, Box::new(|b| b[0].lo > 0.0 && b[1].lo > 0.0 && (b[2].lo > 0.0 || b[3].hi < 0.0 || b[4].lo > 0.0))));
        }
    }
}
