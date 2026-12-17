//! Editing a loop's edges: splitting arcs, merging straight runs, and finding where edges meet or cross.

use super::*;

impl Loop {
    pub(super) fn n(&self) -> usize {
        self.pts.len()
    }

    pub(super) fn split(&mut self, which: impl Fn(usize, f64) -> bool) {
        let (mut pts, mut bs, mut defs, mut ids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in 0..self.n() {
            let (a, q) = (self.pts[i], self.pts[(i + 1) % self.n()]);
            let mut stack = vec![(a, q, self.bs[i], which(i, self.bs[i]))];
            let mut out = Vec::new();
            while let Some((a, q, b, go)) = stack.pop() {
                if b != 0.0 && go {
                    let (m, h) = halve(a, q, b);
                    let more = h.abs() > QUARTER * (1.0 + 1e-12);
                    stack.push((m, q, h, more));
                    stack.push((a, m, h, more));
                } else {
                    out.push((a, b));
                }
            }
            for (k, (a, b)) in out.into_iter().enumerate() {
                pts.push(a);
                bs.push(b);
                if k == 0 {
                    defs.push(self.defs[i]);
                    ids.push(self.ids[i]);
                } else {
                    defs.push(Def::Half);
                    ids.push(self.next);
                    self.next += 1;
                }
            }
        }
        (self.pts, self.bs, self.defs, self.ids) = (pts, bs, defs, ids);
    }

    pub(super) fn split_at(&mut self, cuts: &[Cut]) -> bool {
        let n = self.n();
        let ang = |u: P, v: P| cross(u, v).atan2(dot(u, v));
        let mut place: Vec<Option<f64>> = vec![None; cuts.len()];
        let mut id: Vec<u32> = vec![0; cuts.len()];
        for i in 0..n {
            let (a, q, b) = (self.pts[i], self.pts[(i + 1) % n], self.bs[i]);
            let mut here: Vec<(f64, usize)> = cuts.iter().enumerate().filter(|c| c.1.e == i && b != 0.0).map(|(k, c)| (ang(sub(a, arc_of(a, q, b).c), c.n), k)).collect();
            if here.is_empty() {
                continue;
            }
            let (arc, sweep) = (arc_of(a, q, b), 4.0 * b.atan());
            let gap = sag_turn(arc.r, 10.0 * self.eps);
            here.sort_by(|x, y| (x.0 * sweep.signum()).total_cmp(&(y.0 * sweep.signum())));
            let mut last: Option<(f64, u32)> = None;
            for (t, k) in here {
                id[k] = if t * sweep.signum() <= gap {
                    self.ids[i]
                } else if (sweep - t) * sweep.signum() <= gap {
                    self.ids[(i + 1) % n]
                } else if let Some((lt, li)) = last
                    && (t - lt).abs() <= gap
                {
                    li
                } else {
                    place[k] = Some(t);
                    self.next += 1;
                    last = Some((t, self.next - 1));
                    self.next - 1
                };
            }
        }
        if place.iter().all(Option::is_none) {
            return false;
        }
        let (mut pts, mut bs, mut defs, mut ids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in 0..n {
            pts.push(self.pts[i]);
            defs.push(self.defs[i]);
            ids.push(self.ids[i]);
            let (a, q, b) = (self.pts[i], self.pts[(i + 1) % n], self.bs[i]);
            let mut at: Vec<(f64, usize)> = (0..cuts.len()).filter(|&k| cuts[k].e == i).filter_map(|k| place[k].map(|t| (t, k))).collect();
            if at.is_empty() {
                bs.push(b);
                continue;
            }
            let (arc, sweep) = (arc_of(a, q, b), 4.0 * b.atan());
            at.sort_by(|x, y| (x.0 * sweep.signum()).total_cmp(&(y.0 * sweep.signum())));
            let u = unit(sub(a, arc.c));
            let mut from = 0.0;
            for (t, k) in at {
                bs.push(((t - from) / 4.0).tan());
                pts.push(add(arc.c, mul(rot(u, t), arc.r)));
                defs.push(Def::Touch(match cuts[k].to {
                    To::Pt(j) => self.ids[j],
                    To::Cut(c) => id[c],
                }));
                ids.push(id[k]);
                from = t;
            }
            bs.push(((sweep - from) / 4.0).tan());
        }
        (self.pts, self.bs, self.defs, self.ids) = (pts, bs, defs, ids);
        true
    }

    pub(super) fn merge_straight(&mut self) {
        let mut k = 0;
        while k < self.n() && self.n() > 3 {
            let n = self.n();
            let (ip, inx) = ((k + n - 1) % n, (k + 1) % n);
            let (a, b, c) = (self.pts[ip], self.pts[k], self.pts[inx]);
            let d = sub(c, a);
            if self.bs[ip] == 0.0
                && self.bs[k] == 0.0
                && norm(d) > self.eps
                && cross(d, sub(b, a)).abs() / norm(d) <= self.eps
                && dot(sub(b, a), d) > 0.0
                && dot(sub(c, b), d) > 0.0
            {
                self.pts.remove(k);
                self.bs.remove(k);
                self.defs.remove(k);
                self.ids.remove(k);
                k = k.saturating_sub(1);
            } else {
                k += 1;
            }
        }
    }

    pub(super) fn area(&self) -> f64 {
        chord_area(&self.pts)
    }

    pub(super) fn reverse(&mut self) {
        let n = self.n();
        let pts: Vec<P> = (0..n).map(|k| self.pts[n - 1 - k]).collect();
        let bs: Vec<f64> = (0..n).map(|k| -self.bs[(2 * n - 2 - k) % n]).collect();
        self.pts = pts;
        self.bs = bs;
        self.defs.reverse();
        self.ids.reverse();
    }

    pub(super) fn meets(&self) -> Option<(usize, usize, P)> {
        let (n, eps) = (self.n(), self.eps);
        let drawn = |e: usize| {
            let (a, q, b) = (self.pts[e], self.pts[(e + 1) % n], self.bs[e]);
            (a, q, (b != 0.0).then(|| arc_of(a, q, b)), if b == 0.0 { mul(add(a, q), 0.5) } else { halve(a, q, b).0 })
        };
        // By unit directions, so products cannot underflow at any scale.
        let on = |e: usize, p: P| {
            let (a, q, arc, _) = drawn(e);
            match arc {
                None => {
                    let (d, l) = (unit(sub(q, a)), norm(sub(q, a)));
                    let t = dot(sub(p, a), d);
                    cross(d, sub(p, a)).abs() <= eps && t >= -eps && t <= l + eps
                }
                Some(o) => {
                    let (ua, uq, u) = (unit(sub(a, o.c)), unit(sub(q, o.c)), sub(p, o.c));
                    let (sg, w) = (cross(ua, uq).signum(), unit(u));
                    (norm(u) - o.r).abs() <= eps && sg * cross(ua, w) >= -eps / o.r && sg * cross(w, uq) >= -eps / o.r && dot(w, add(ua, uq)) > 0.0
                }
            }
        };
        let reach = |e: usize| {
            let (a, q, _, _) = drawn(e);
            let pad = (self.bs[e] * norm(sub(q, a)) / 2.0).abs() + eps;
            ([a[0].min(q[0]) - pad, a[1].min(q[1]) - pad], [a[0].max(q[0]) + pad, a[1].max(q[1]) + pad])
        };
        for i in 0..n {
            let (lo, hi) = reach(i);
            for j in i + 1..n {
                let (lo2, hi2) = reach(j);
                if lo[0] > hi2[0] || lo2[0] > hi[0] || lo[1] > hi2[1] || lo2[1] > hi[1] {
                    continue;
                }
                let shared: Vec<P> = [(j == i + 1).then(|| self.pts[j]), (i == (j + 1) % n).then(|| self.pts[i])].into_iter().flatten().collect();
                let (ei, ej) = (drawn(i), drawn(j));
                let mut cands = vec![ei.0, ei.1, ei.3, ej.0, ej.1, ej.3];
                match (ei.2, ej.2) {
                    (None, None) => {
                        let (d1, d2) = (sub(ei.1, ei.0), sub(ej.1, ej.0));
                        let den = cross(d1, d2);
                        if shared.is_empty() && den != 0.0 {
                            cands.push(add(ei.0, mul(d1, cross(sub(ej.0, ei.0), d2) / den)));
                        }
                    }
                    (None, Some(o)) | (Some(o), None) => {
                        let (a, q) = if ei.2.is_none() { (ei.0, ei.1) } else { (ej.0, ej.1) };
                        let u = unit(sub(q, a));
                        if let Some(&s) = shared.first() {
                            cands.push(sub(s, mul(u, 2.0 * dot(sub(s, o.c), u))));
                        } else {
                            let foot = add(a, mul(u, dot(sub(o.c, a), u)));
                            let h = norm(sub(foot, o.c));
                            if h <= o.r + eps {
                                let w = (o.r * o.r - h * h).max(0.0).sqrt();
                                cands.extend([add(foot, mul(u, w)), sub(foot, mul(u, w))]);
                            }
                        }
                    }
                    (Some(o1), Some(o2)) => {
                        let dc = sub(o2.c, o1.c);
                        let d = norm(dc);
                        if d <= eps {
                        } else if let Some(&s) = shared.first() {
                            let u = mul(dc, 1.0 / d);
                            let v = sub(s, o1.c);
                            cands.push(add(o1.c, sub(mul(u, 2.0 * dot(v, u)), v)));
                        } else if d <= o1.r + o2.r + eps && d >= (o1.r - o2.r).abs() - eps {
                            let u = mul(dc, 1.0 / d);
                            let a = (d * d + o1.r * o1.r - o2.r * o2.r) / (2.0 * d);
                            let h = (o1.r * o1.r - a * a).max(0.0).sqrt();
                            let m = add(o1.c, mul(u, a));
                            cands.extend([add(m, mul([-u[1], u[0]], h)), sub(m, mul([-u[1], u[0]], h))]);
                        }
                    }
                }
                let arcs: Vec<f64> = [ei.2, ej.2].iter().flatten().map(|o| o.r).collect();
                let apart = |p: P, s: P| {
                    let d = norm(sub(p, s));
                    d > 100.0 * eps && (arcs.is_empty() || arcs.iter().map(|&r| sag_over(r, d)).sum::<f64>() > 100.0 * eps)
                };
                if let Some(p) = cands.into_iter().find(|&p| shared.iter().all(|&s| apart(p, s)) && on(i, p) && on(j, p)) {
                    return Some((i, j, p));
                }
            }
        }
        None
    }

    pub(super) fn crossing(&self) -> Option<(usize, usize)> {
        let n = self.n();
        if n < 3 {
            return Some((0, 1 % n));
        }
        let eps = self.eps;
        let side = |a: P, b: P, c: P| cross(sub(b, a), sub(c, a));
        for i in 0..n {
            let (a, b) = (self.pts[i], self.pts[(i + 1) % n]);
            for j in i + 1..n {
                let adjacent = j == i + 1 || (i == 0 && j == n - 1);
                let (c, d) = (self.pts[j], self.pts[(j + 1) % n]);
                if a[0].min(b[0]) > c[0].max(d[0]) + eps || c[0].min(d[0]) > a[0].max(b[0]) + eps || a[1].min(b[1]) > c[1].max(d[1]) + eps || c[1].min(d[1]) > a[1].max(b[1]) + eps
                {
                    continue;
                }
                if adjacent {
                    let (p, q, r) = if j == i + 1 { (a, b, d) } else { (c, a, b) };
                    let (u, v) = (sub(p, q), sub(r, q));
                    if cross(u, v).abs() <= eps * norm(u).max(norm(v)) && dot(u, v) > 0.0 {
                        return Some((i, j));
                    }
                    continue;
                }
                let (d1, d2, d3, d4) = (side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b));
                if d1 * d2 <= 0.0 && d3 * d4 <= 0.0 {
                    return Some((i, j));
                }
            }
        }
        for i in (0..n).filter(|&i| self.bs[i] != 0.0) {
            let (a, q) = (self.pts[i], self.pts[(i + 1) % n]);
            let (arc, out) = (arc_of(a, q, self.bs[i]), mul(right(a, q), self.bs[i].signum()));
            let depth = |p: P| dot(sub(p, a), out).min(arc.r - norm(sub(p, arc.c)));
            for j in 0..n {
                if j != i && j != (i + 1) % n && depth(self.pts[j]) > eps {
                    return Some((i, i));
                }
                if j == i || self.bs[j] == 0.0 {
                    continue;
                }
                let o = arc_of(self.pts[j], self.pts[(j + 1) % n], self.bs[j]);
                let (d, f) = (sub(q, a), sub(a, o.c));
                let (aa, bb, cc) = (dot(d, d), 2.0 * dot(f, d), dot(f, f) - o.r * o.r);
                let disc = bb * bb - 4.0 * aa * cc;
                if disc <= 0.0 {
                    continue;
                }
                let (ua, uq) = (sub(self.pts[j], o.c), sub(self.pts[(j + 1) % n], o.c));
                let sg = cross(ua, uq).signum();
                let on = |t: f64| {
                    let u = sub(add(a, mul(d, t)), o.c);
                    t * norm(d) > eps && (1.0 - t) * norm(d) > eps && sg * cross(ua, u) > 0.0 && sg * cross(u, uq) > 0.0
                };
                let (t1, t2) = ((-bb - disc.sqrt()) / (2.0 * aa), (-bb + disc.sqrt()) / (2.0 * aa));
                if on(t1) && on(t2) {
                    let m = unit(add(sub(add(a, mul(d, t1)), o.c), sub(add(a, mul(d, t2)), o.c)));
                    if depth(add(o.c, mul(m, o.r))) > eps {
                        return Some((i, j));
                    }
                }
            }
        }
        None
    }

    pub(super) fn reach(&self, e: usize, n: P) -> f64 {
        let (a, q, b) = (self.pts[e], self.pts[(e + 1) % self.n()], self.bs[e]);
        let mut best = dot(n, a).max(dot(n, q));
        if b != 0.0 {
            let arc = arc_of(a, q, b);
            if within_sweep(sub(a, arc.c), sub(q, arc.c), n) {
                best = best.max(dot(n, arc.c) + arc.r);
            }
        }
        best
    }

    pub(super) fn edge(&self, i: usize, j: usize) -> (usize, bool) {
        if (i + 1) % self.n() == j { (i, true) } else { (j, false) }
    }
}
