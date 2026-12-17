//! A loop's field tree, built piece by piece: each piece's hull, the arcs that bulge past it, and its bounds.

use super::polygon::Arc;
use super::*;

struct Seg {
    a: P,
    n0: P,
    n1: P,
    kind: Kind,
    line: [usize; 2],
    hull: usize,
    edge: Option<usize>,
    src: [Normal; 2],
}

#[derive(Clone, Copy)]
enum Kind {
    Line,
    Lid,
    Out(Arc, P),
    Cut(Arc, P),
}

impl Loop {
    pub(super) fn piece(&self, vs: &[usize], pocket: bool, within: &[(P, P, [usize; 2])], cuts: &mut Vec<Cut>, tr: &mut Trace) -> Result<T, String> {
        let p = |k: usize| self.pts[vs[k]];
        let m = vs.len();
        tr.pieces += 1;
        let mut chain: Vec<(usize, usize)> = (1..m).map(|k| (k - 1, k)).collect();
        if !pocket {
            chain.push((m - 1, 0));
        }
        let bulge = |a: usize, b: usize| {
            let (e, fwd) = self.edge(vs[a], vs[b]);
            (e, if fwd { self.bs[e] } else { -self.bs[e] })
        };
        for &(a, b) in &chain {
            let (e, bl) = bulge(a, b);
            if bl != 0.0 {
                tr.obs.extend(within.iter().map(|&(_, _, [a, b])| Ob::Reach { e, a, b }));
            }
        }
        let hull = {
            let pts: Vec<P> = (0..m).map(p).collect();
            let mut h = hull(&pts, self.eps);
            h.sort_unstable();
            h
        };
        if hull.len() < 3 {
            tr.obs.push(Ob::Sliver);
            return Ok(T::Lin(0.0, 0.0, 1.0, None));
        }
        let h = hull.len();
        for k in 0..h {
            let (a, b, c) = (vs[hull[k]], vs[hull[(k + 1) % h]], vs[hull[(k + h - 1) % h]]);
            let side = |q: usize| cross(sub(self.pts[b], self.pts[a]), sub(self.pts[q], self.pts[a])).abs() <= self.eps * norm(sub(self.pts[b], self.pts[a]));
            tr.obs.extend(vs.iter().filter(|&&q| q != a && q != b).map(|&q| Ob::Side { a, b, p: q, on: side(q) }));
            if h > 3 {
                tr.obs.push(Ob::Side { a: b, b: c, p: a, on: false });
            }
        }
        let lines: Vec<(P, P, [usize; 2])> = (0..h).map(|k| (right(p(hull[k]), p(hull[(k + 1) % h])), p(hull[k]), [vs[hull[k]], vs[hull[(k + 1) % h]]])).collect();
        let mut segs: Vec<Seg> = Vec::new();
        let mut pockets: Vec<Vec<usize>> = Vec::new();
        for k in 0..h {
            let (s, f) = (hull[k], hull[(k + 1) % h]);
            let wrap = k + 1 == h;
            let run: Vec<usize> = if wrap { (s..m).chain(0..=f).collect() } else { (s..=f).collect() };
            let (a, b) = (p(s), p(f));
            let n = right(a, b);
            let line = [vs[s], vs[f]];
            let flat = [Normal::Line(vs[s], vs[f]); 2];
            if pocket && wrap && s == m - 1 && f == 0 {
                segs.push(Seg { a, n0: n, n1: n, kind: Kind::Lid, line, hull: k, edge: None, src: flat });
                continue;
            }
            let on_line = (run.len() == 2 || run.windows(2).all(|w| bulge(w[0], w[1]).1 <= 0.0))
                && run[1..run.len() - 1].iter().all(|&i| dot(sub(p(i), a), n).abs() <= self.eps)
                && run.windows(2).all(|w| dot(sub(p(w[1]), p(w[0])), sub(b, a)) > 0.0);
            if !on_line {
                pockets.push(run.iter().rev().map(|&i| vs[i]).collect());
                segs.push(Seg { a, n0: n, n1: n, kind: Kind::Line, line, hull: k, edge: None, src: flat });
                continue;
            }
            for w in run.windows(2) {
                let (i, j) = (vs[w[0]], vs[w[1]]);
                tr.obs.push(Ob::Along { p: i, q: j, a: vs[s], b: vs[f] });
                let (pi, pj) = (self.pts[i], self.pts[j]);
                let (e, bl) = bulge(w[0], w[1]);
                let seg = if bl == 0.0 {
                    Seg { a: pi, n0: n, n1: n, kind: Kind::Line, line, hull: k, edge: Some(e), src: flat }
                } else {
                    let arc = arc_of(pi, pj, bl);
                    if bl > 0.0 {
                        let (n0, n1) = (unit(sub(pi, arc.c)), unit(sub(pj, arc.c)));
                        Seg { a: pi, n0, n1, kind: Kind::Out(arc, n), line, hull: k, edge: Some(e), src: [Normal::Arc(e, i), Normal::Arc(e, j)] }
                    } else {
                        let (n0, n1) = (unit(sub(arc.c, pi)), unit(sub(arc.c, pj)));
                        Seg { a: pi, n0, n1, kind: Kind::Cut(arc, n), line, hull: k, edge: Some(e), src: [Normal::Toward(e, i), Normal::Toward(e, j)] }
                    }
                };
                segs.push(seg);
            }
        }
        let ns = segs.len();
        let mut relax: Vec<Vec<(P, P, Normal)>> = vec![Vec::new(); ns];
        let mut free: Vec<[Option<(P, Normal)>; 2]> = vec![[None; 2]; ns];
        let slack = 100.0 * self.eps;
        let place = |v: usize| vs.iter().position(|&x| x == v).expect("a seg's point is the piece's");
        for k in 0..ns {
            let Kind::Out(arc, _) = segs[k].kind else { continue };
            let (ip, inx) = ((k + ns - 1) % ns, (k + 1) % ns);
            let meets = |u: P, v: P, r: f64| cross(u, v) >= -turn_out([r, 0.0], slack) && dot(u, v) > 0.0;
            let past = -sag_turn(arc.r, slack).sin();
            match segs[inx].kind {
                Kind::Cut(b, c) if meets(segs[k].n1, segs[inx].n0, arc.r.max(b.r)) && cross(segs[k].n1, c) < past => {
                    relax[inx].push((segs[k].n1, segs[inx].a, segs[k].src[1]));
                    free[k][1] = Some((segs[inx].n0, segs[inx].src[0]));
                }
                Kind::Line if segs[inx].edge.is_none() && cross(segs[k].n1, segs[inx].n0) < past => {
                    let at = place(segs[inx].line[0]);
                    let (_, bl) = bulge(at, (at + 1) % m);
                    let n = right(p(at), p((at + 1) % m));
                    if bl == 0.0 && meets(segs[k].n1, n, arc.r) {
                        let src = Normal::Line(vs[at], vs[(at + 1) % m]);
                        relax[inx].push((n, p(at), src));
                        free[k][1] = Some((n, src));
                    }
                }
                _ => {}
            }
            match segs[ip].kind {
                Kind::Cut(b, c) if meets(segs[ip].n1, segs[k].n0, arc.r.max(b.r)) && cross(c, segs[k].n0) < past => {
                    relax[ip].push((segs[k].n0, segs[k].a, segs[k].src[0]));
                    free[k][0] = Some((segs[ip].n1, segs[ip].src[1]));
                }
                Kind::Line if segs[ip].edge.is_none() && cross(segs[ip].n0, segs[k].n0) < past => {
                    let at = place(segs[ip].line[1]);
                    let (_, bl) = bulge((at + m - 1) % m, at);
                    let n = right(p((at + m - 1) % m), p(at));
                    if bl == 0.0 && meets(n, segs[k].n0, arc.r) {
                        let src = Normal::Line(vs[(at + m - 1) % m], vs[at]);
                        relax[ip].push((n, p(at), src));
                        free[k][0] = Some((n, src));
                    }
                }
                _ => {}
            }
        }
        let pokes: Vec<usize> = chain
            .iter()
            .filter_map(|&(a, b)| {
                let (e, bl) = bulge(a, b);
                let own = segs.iter().position(|s| s.edge == Some(e));
                (bl > 0.0
                    && lines.iter().enumerate().any(|(k, &(n, q, _))| {
                        let skip = own.is_some_and(|s| {
                            segs[s].hull == k || (free[s][1].is_some() && segs[(s + 1) % ns].hull == k) || (free[s][0].is_some() && segs[(s + ns - 1) % ns].hull == k)
                        });
                        !skip && self.reach(e, n) - dot(n, q) > 100.0 * self.eps
                    }))
                .then_some(e)
            })
            .collect();
        let mut turns: Vec<usize> = Vec::new();
        for k in 0..ns {
            let Kind::Out(arc, _) = segs[k].kind else { continue };
            for end in [0, 1] {
                let o = if end == 1 { (k + 1) % ns } else { (k + ns - 1) % ns };
                let nb = &segs[o];
                let (theirs, r) = match (free[k][end], nb.kind) {
                    (Some((n, _)), _) => (n, 0.0),
                    (None, Kind::Cut(_, c)) => (c, 0.0),
                    (None, Kind::Out(b, _)) => (if end == 1 { nb.n0 } else { nb.n1 }, b.r),
                    (None, _) => (nb.n0, 0.0),
                };
                let mine = if end == 1 { segs[k].n1 } else { segs[k].n0 };
                let sin = if end == 1 { cross(mine, theirs) } else { cross(theirs, mine) };
                // Each normal is within a few ulps of the emitted geometry's, so their cross is within TOL.
                const TOL: f64 = 64.0 * f64::EPSILON;
                let s = turn_out([arc.r, r], slack);
                if !(sin >= TOL || (sin >= TOL - s && dot(mine, theirs) > 0.0)) {
                    turns.extend(segs[k].edge);
                    if let Kind::Out(..) = nb.kind {
                        turns.extend(nb.edge);
                    }
                }
            }
        }
        if !pokes.is_empty() || !turns.is_empty() {
            let pts: Vec<P> = (0..m).map(p).collect();
            let arcs: Vec<(usize, Arc, usize, usize)> = chain
                .iter()
                .filter_map(|&(a, b)| {
                    let (e, bl) = bulge(a, b);
                    (bl > 0.0).then(|| (e, arc_of(p(a), p(b), bl), a, b))
                })
                .collect();
            let touch = hull_contacts(&pts, &arcs, self.eps);
            let mut keep: Vec<bool> = touch.iter().map(|c| pokes.contains(&c.e) || turns.contains(&c.e)).collect();
            if !pokes.is_empty() && !keep.contains(&true) {
                keep.iter_mut().for_each(|k| *k = true);
            }
            for k in 0..touch.len() {
                if keep[k]
                    && let To::Cut(o) = touch[k].to
                {
                    keep[o] = true;
                }
            }
            if keep.contains(&true) {
                let base = cuts.len();
                let renum: Vec<usize> = keep
                    .iter()
                    .scan(0, |n, &k| {
                        let at = *n;
                        *n += k as usize;
                        Some(at)
                    })
                    .collect();
                cuts.extend(touch.iter().zip(&keep).filter(|c| *c.1).map(|(c, _)| Cut {
                    e: c.e,
                    n: c.n,
                    to: match c.to {
                        To::Pt(i) => To::Pt(vs[i]),
                        To::Cut(o) => To::Cut(base + renum[o]),
                    },
                }));
                return Ok(T::Lin(0.0, 0.0, 1.0, None));
            }
            if !pokes.is_empty() {
                return Err("a polygon's arcs reach past the hull of their corners, which touches none of them (is the profile self-touching?)".into());
            }
        }
        let mut children = Vec::with_capacity(pockets.len());
        for c in &pockets {
            children.push(self.piece(c, true, &lines, cuts, tr)?);
        }
        let from = |q: &Seg, end: usize| if let Kind::Cut(..) = q.kind { Normal::Line(q.line[0], q.line[1]) } else { q.src[end] };
        for k in 0..ns {
            if let Kind::Out(..) = segs[k].kind {
                let (pv, nx) = (&segs[(k + ns - 1) % ns], &segs[(k + 1) % ns]);
                tr.obs.push(Ob::Turn { n: free[k][0].map_or(from(pv, 1), |f| f.1), m: segs[k].src[0] });
                tr.obs.push(Ob::Turn { n: segs[k].src[1], m: free[k][1].map_or(from(nx, 0), |f| f.1) });
            }
        }
        let give_way = |h: T, r: &[(P, P, Normal)]| {
            if r.is_empty() {
                return h;
            }
            let mut give = vec![h];
            give.extend(r.iter().map(|&(t, q, src)| T::Lin(t[0], t[1], -dot(t, q), Some(src))));
            T::Min(give)
        };
        let mut terms: Vec<T> = Vec::with_capacity(2 * ns + children.len());
        let same_arc = |a: Arc, b: Arc| norm(sub(a.c, b.c)) <= 10.0 * self.eps && (a.r - b.r).abs() <= 10.0 * self.eps;
        let mut emitted = vec![false; ns];
        for k in 0..ns {
            if emitted[k] {
                continue;
            }
            let (s, r) = (&segs[k], &relax[k]);
            match s.kind {
                Kind::Lid => emitted[k] = true,
                Kind::Line => {
                    terms.push(give_way(half(s.n0, s.a, s.line), r));
                    emitted[k] = true;
                }
                Kind::Cut(arc, n) => {
                    terms.push(T::Neg(Box::new(T::Disc(arc.c[0], arc.c[1], arc.r, s.edge))));
                    terms.push(give_way(half(n, s.a, s.line), r));
                    emitted[k] = true;
                }
                Kind::Out(arc, _) => {
                    // Collect a maximal contiguous run of `Kind::Out` segments on this circle.
                    let mut start = k;
                    while let Kind::Out(prev_arc, _) = segs[(start + ns - 1) % ns].kind
                        && same_arc(prev_arc, arc)
                        && (start + ns - 1) % ns != k
                    {
                        start = (start + ns - 1) % ns;
                    }
                    let mut run = vec![start];
                    loop {
                        let nxt = (*run.last().unwrap() + 1) % ns;
                        if nxt == start {
                            break;
                        }
                        if let Kind::Out(next_arc, _) = segs[nxt].kind
                            && same_arc(next_arc, arc)
                        {
                            run.push(nxt);
                        } else {
                            break;
                        }
                    }
                    let mut drafted = Vec::with_capacity(run.len());
                    let mut sweep = 0.0f64;
                    for &idx in &run {
                        emitted[idx] = true;
                        let Kind::Out(a, n) = segs[idx].kind else { unreachable!() };
                        let seg_sweep = cross(segs[idx].n0, segs[idx].n1).atan2(dot(segs[idx].n0, segs[idx].n1));
                        sweep += seg_sweep.max(0.0);
                        drafted.push(T::Min(vec![half(n, segs[idx].a, segs[idx].line), T::Disc(a.c[0], a.c[1], a.r, segs[idx].edge)]));
                    }
                    let ip = (start + ns - 1) % ns;
                    let inx = (*run.last().unwrap() + 1) % ns;
                    let (n0, n1) = (segs[start].n0, segs[*run.last().unwrap()].n1);
                    let wall_ok = |idx: usize, want: P| {
                        matches!(segs[idx].kind, Kind::Line)
                            && relax[idx].is_empty()
                            && dot(segs[idx].n0, want) >= 1.0 - 1e-12
                            && cross(segs[idx].n0, want).abs() <= 1e-9
                            && (dot(segs[idx].n0, sub(segs[idx].a, arc.c)) - arc.r).abs() <= 10.0 * self.eps
                    };
                    if run.len() < ns && sweep > 1e-9 && sweep < std::f64::consts::PI - 1e-6 && cross(n0, n1) > 1e-9 && wall_ok(ip, n0) && wall_ok(inx, n1) {
                        terms.push(T::Round { c: arc.c, r: arc.r, n0: segs[ip].n0, n1: segs[inx].n0, drafted });
                    } else {
                        terms.extend(drafted);
                    }
                }
            }
        }
        terms.extend(children.into_iter().map(|c| T::Neg(Box::new(c))));
        Ok(T::Max(terms))
    }

    pub(super) fn bounds(&self) -> T {
        let (lo, hi) = self.extent();
        box_of(lo, hi)
    }

    pub(super) fn extent(&self) -> (P, P) {
        extent(&self.pts, &self.bs, 100.0 * self.eps)
    }
}

pub(super) fn box_of(lo: P, hi: P) -> T {
    T::Max(vec![T::Lin(1.0, 0.0, -hi[0], None), T::Lin(-1.0, 0.0, lo[0], None), T::Lin(0.0, 1.0, -hi[1], None), T::Lin(0.0, -1.0, lo[1], None)])
}

// Arc bounds include rounding allowance when an axis lies just outside the sweep.
pub(super) fn extent(pts: &[P], bs: &[f64], d: f64) -> (P, P) {
    let n = pts.len();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    let mut take = |p: [I; 2]| {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k].lo);
            hi[k] = hi[k].max(p[k].hi);
        }
    };
    let iv = |op: BinOp, a: f64, b: f64| ib(op, I::point(a), I::point(b));
    for i in 0..n {
        let (a, q, b) = (pts[i], pts[(i + 1) % n], bs[i]);
        take([I::point(a[0]), I::point(a[1])]);
        if b != 0.0 {
            let arc = arc_of(a, q, b);
            let (ua, uq) = (sub(a, arc.c), sub(q, arc.c));
            for d in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]] {
                if within_sweep(ua, uq, d) {
                    take([iv(BinOp::Add, arc.c[0], d[0] * arc.r), iv(BinOp::Add, arc.c[1], d[1] * arc.r)]);
                }
            }
        }
    }
    let grow = |v: f64, op: BinOp| iv(op, v, d);
    ([grow(lo[0], BinOp::Sub).lo, grow(lo[1], BinOp::Sub).lo], [grow(hi[0], BinOp::Add).hi, grow(hi[1], BinOp::Add).hi])
}

pub(super) fn hull(pts: &[P], eps: f64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..pts.len()).collect();
    order.sort_by(|&a, &b| pts[a][0].total_cmp(&pts[b][0]).then(pts[a][1].total_cmp(&pts[b][1])));
    let drop = |o: usize, a: usize, b: usize| {
        let (u, v) = (sub(pts[a], pts[o]), sub(pts[b], pts[o]));
        let c = cross(u, v) / norm(v).max(1e-300);
        c <= 0.0 || (c <= eps && dot(u, v) > 0.0 && dot(u, v) < dot(v, v))
    };
    let mut lower: Vec<usize> = Vec::new();
    for &i in &order {
        while lower.len() >= 2 && drop(lower[lower.len() - 2], lower[lower.len() - 1], i) {
            lower.pop();
        }
        lower.push(i);
    }
    let mut upper: Vec<usize> = Vec::new();
    for &i in order.iter().rev() {
        while upper.len() >= 2 && drop(upper[upper.len() - 2], upper[upper.len() - 1], i) {
            upper.pop();
        }
        upper.push(i);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

pub(super) fn hull_contacts(pts: &[P], arcs: &[(usize, Arc, usize, usize)], eps: f64) -> Vec<Cut> {
    use std::f64::consts::{PI, TAU};
    let angle = |v: P| v[1].atan2(v[0]);
    let span: Vec<(f64, f64)> = arcs
        .iter()
        .map(|(_, c, a, b)| {
            let (u, v) = (sub(pts[*a], c.c), sub(pts[*b], c.c));
            (angle(u), cross(u, v).atan2(dot(u, v)).rem_euclid(TAU))
        })
        .collect();
    let part = |from: f64, len: f64, t0: f64, sw: f64| {
        let s = (from - t0).rem_euclid(TAU);
        [s, s - TAU].map(|s| (s.max(0.0), (s + len).min(sw))).into_iter().filter(|(lo, hi)| lo < hi)
    };
    let mut out: Vec<(usize, f64, To)> = Vec::new();
    for (k, &(_, c, a, b)) in arcs.iter().enumerate() {
        let (t0, sw) = span[k];
        let mut beat: Vec<(f64, f64, To)> = Vec::new();
        for (j, &q) in pts.iter().enumerate() {
            let v = sub(q, c.c);
            if j != a && j != b && norm(v) - c.r > eps {
                let w = (c.r / norm(v)).acos();
                beat.extend(part(angle(v) - w, 2.0 * w, t0, sw).map(|(lo, hi)| (lo, hi, To::Pt(j))));
            }
        }
        for (k2, &(_, d, ..)) in arcs.iter().enumerate() {
            let e = sub(d.c, c.c);
            if k2 == k || norm(e) + d.r - c.r <= eps {
                continue;
            }
            let w = if d.r - c.r >= norm(e) { PI } else { ((c.r - d.r) / norm(e)).clamp(-1.0, 1.0).acos() };
            for (lo, hi) in part(angle(e) - w, 2.0 * w, t0, sw) {
                for (l2, h2) in part(span[k2].0, span[k2].1, t0, sw) {
                    if lo.max(l2) < hi.min(h2) {
                        beat.push((lo.max(l2), hi.min(h2), To::Cut(k2)));
                    }
                }
            }
        }
        beat.sort_by(|x, y| x.0.total_cmp(&y.0));
        let gap = sag_turn(c.r, 10.0 * eps);
        let mut at = |u: f64, to: To| {
            if u > gap && u < sw - gap {
                out.push((k, t0 + u, to));
            }
        };
        let mut run: Option<(f64, To)> = None;
        for &(lo, hi, to) in &beat {
            match run {
                Some((h, _)) if lo <= h => {
                    if hi > h {
                        run = Some((hi, to));
                    }
                }
                _ => {
                    if let Some((h, t)) = run {
                        at(h, t);
                    }
                    at(lo, to);
                    run = Some((hi, to));
                }
            }
        }
        if let Some((h, t)) = run {
            at(h, t);
        }
    }
    out.iter()
        .map(|&(k, t, to)| Cut {
            e: arcs[k].0,
            n: [t.cos(), t.sin()],
            to: match to {
                To::Pt(i) => To::Pt(i),
                To::Cut(j) => out
                    .iter()
                    .position(|&(o, ot, oto)| o == j && matches!(oto, To::Cut(x) if x == k) && ((ot - t + PI).rem_euclid(TAU) - PI).abs() <= 1e-9)
                    .map_or_else(|| To::Pt(if (t - span[j].0).rem_euclid(TAU) < span[j].1 / 2.0 { arcs[j].2 } else { arcs[j].3 }), To::Cut),
            },
        })
        .collect()
}
