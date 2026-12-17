use super::*;

impl Walls {
    /// A span its section changes in (an edge, or an arc wall, drafted to nothing; the
    /// section closing), read from z = 0, where the profile is drawn, outward: cut at
    /// each height it changes, the walls past it those left (a CAD trim: the vanished
    /// edge's neighbours meet), each part built as its own construction and the parts
    /// joined at the heights. Where the section closes, the polygon ends. Err(None)
    /// where no change explains why the span was not built.
    pub(super) fn staged(&self, z0: f64, z1: f64) -> Result<(Vec<Piece>, [Option<f64>; 2]), Option<String>> {
        let course = |to: f64| if to == 0.0 { Ok(Course::default()) } else { self.course(to) };
        let (down, up) = (course(z0.min(0.0)).map_err(Some)?, course(z1.max(0.0)).map_err(Some)?);
        let changed = down.stages.len() > 1 || up.stages.len() > 1 || down.closed.is_some() || up.closed.is_some();
        if !changed {
            return Err(None);
        }
        let mut stages: Vec<(Walls, [f64; 2])> = down.stages.into_iter().rev().map(|(w, [a, b])| (w, [b, a])).collect();
        let below = !stages.is_empty();
        for (k, (w, r)) in up.stages.into_iter().enumerate() {
            match stages.last_mut() {
                Some(s) if k == 0 && below => s.1[1] = r[1],
                _ => stages.push((w, r)),
            }
        }
        stages.retain_mut(|(_, r)| {
            (r[0], r[1]) = (r[0].max(z0), r[1].min(z1));
            r[0] < r[1]
        });
        let closed = [down.closed, up.closed];
        if stages.is_empty() {
            let at = closed.iter().flatten().next().copied().unwrap_or(0.0);
            return Err(Some(format!("the drafted polygon's section closes at z = {at}, outside its span z = {z0}..{z1}: there is nothing to build there")));
        }
        let mut pieces = Vec::new();
        for (w, [a, b]) in &stages {
            pieces.extend(w.pieces(*a, *b).map_err(Some)?);
        }
        Ok((pieces, closed))
    }

    /// The constructions from z = 0 to `to`, each over the heights it holds.
    fn course(&self, to: f64) -> Result<Course, String> {
        let mut c = Course::default();
        let (mut w, mut at) = (self.clone(), 0.0);
        // Each change leaves fewer walls, or watches a trimmed wall both ways: no more
        // changes than twice the walls.
        for _ in 0..=2 * self.walls.len() {
            let Some((z, next)) = w.event(at, to)? else {
                c.stages.push((w, [at, to]));
                return Ok(c);
            };
            c.stages.push((w, [at, z]));
            let Some(next) = next else {
                c.closed = Some(z);
                return Ok(c);
            };
            (w, at) = (next, z);
        }
        Err(format!("the drafted polygon changes more often than it has walls between z = 0 and {to}"))
    }

    /// The first height from `from` toward `to` where this construction stops being
    /// its section, and the walls past it (None where the section closes there): an
    /// edge or arc wall drafted to nothing is trimmed, its neighbours meeting. Any
    /// other change is refused, as the construction refuses it. The heights it holds
    /// over are certified (its corners and edges as curves in z, each check bounded
    /// over each part of the span), not sampled: a change between samples is found.
    pub(super) fn event(&self, from: f64, to: f64) -> Result<Option<(f64, Option<Walls>)>, String> {
        self.solve(from)?;
        let (conds, edges, own) = self.traced(from, to);
        let (up, fail, which) = reach(&conds, 0.0, 1.0);
        let Some(which) = which else { return Ok(None) };
        let height = |t: f64| if t >= 1.0 { to } else { from + (to - from) * t };
        let t_span = |a: f64, b: f64| {
            let h = I::new(a.min(b), a.max(b));
            let raw = ib(BinOp::Div, ib(BinOp::Sub, h, I::point(from)), ib(BinOp::Sub, I::point(to), I::point(from)));
            I::new(raw.lo.clamp(0.0, 1.0), raw.hi.clamp(0.0, 1.0))
        };
        let (mut t, mut bad) = (up, height(fail));
        if self.solve(height(t)).is_err() {
            // The curves round apart from `solve` by ulps: read it where it holds.
            let mut no = t;
            t = 0.0;
            loop {
                let m = 0.5 * (t + no);
                if m == t || m == no {
                    break;
                }
                if self.solve(height(m)).is_ok() { t = m } else { no = m }
            }
            bad = height(no);
        }
        let mut z = height(t);
        if z != from && (t_span(z, z).hi > t || self.solve(z).is_err()) {
            z = retreat_height(from, z, |m| t_span(m, m).hi <= t && self.solve(m).is_ok());
        }
        if which >= own {
            let k = conds[which].at;
            let g = &self.ghosts[k];
            // A straight wall watched from one side whose line the corner crosses,
            // cutting no edge there, stays trimmed: past here it is watched both ways,
            // the corner crossing back judged as it does.
            if matches!((g.watch, g.run[0].0), (Some(s), Wall::Line(..)) if s != 0.0) {
                let mut next = self.clone();
                next.ghosts[k].watch = Some(0.0);
                if next.ghosts[k].conds(&next, from, to).iter().all(|c| c.over(I::point(fail))) {
                    return Ok(Some((z, Some(next))));
                }
            }
            return Err(format!(
                "the polygon's {}, trimmed where it was drafted to nothing, comes back at z = {bad}: ink cuts a drafted span where an edge vanishes for good: shorten the span or the drafts",
                g.what[0]
            ));
        }
        // Keep `z` at the `reach`-certified height, and step one float at a time toward
        // `to` without skipping a single float to find the first failing float `failed_at`
        // when interval rounding stopped `reach` a few ulps early. Stop before stepping
        // across any interval where a ghost condition is not proven to hold.
        let step_one = |h: f64| if to >= from { h.next_up().min(to) } else { h.next_down().max(to) };
        let ghosts_over = |a: f64, b: f64| {
            let span = t_span(a, b);
            conds[own..].iter().all(|c| c.over(span))
        };
        let mut cursor = z;
        let mut failed_at = None;
        for _ in 0..64 {
            let cand = step_one(cursor);
            if cand == cursor || !ghosts_over(cursor, cand) {
                break;
            }
            if self.solve(cand).is_err() {
                failed_at = Some(cand);
                break;
            }
            cursor = cand;
        }
        let n = self.walls.len();
        let slack = 100.0 * self.eps;
        let (w, ends) = self.ends(z)?;
        let at_next = failed_at.and_then(|fz| self.ends(fz).ok());
        let gone_at_next = |i: usize| {
            let Some((wn, en)) = &at_next else { return false };
            let (t1, next) = (en[i].1, en[(i + 1) % n].0);
            match wn[i] {
                Wall::Line(..) => dot(sub(next, t1), sub(self.pts[(i + 1) % n], self.pts[i])) <= 0.0,
                Wall::Circle(c, _, _) => self.sweep(i, c, t1, next).is_none(),
            }
        };
        // An edge is drafted to nothing where it is under the allowance and shrinking
        // fast enough to have no length within the allowance's height too (or already
        // vanishes at the very next float height `next_z` where `solve` first fails): a
        // short edge growing past here stays, and so does one still open at `next_z` (a
        // thin bar's end, where a spur beside it closes, stays open there). A line's
        // length is its chord's; an arc's is r times its sweep, read on from the sweep
        // it was drawn with (a major arc whose ends close up is still long).
        let length = |i: usize| {
            let (u, v) = (ends[i].1, ends[(i + 1) % n].0);
            match w[i] {
                Wall::Line(..) => norm(sub(v, u)),
                Wall::Circle(c, r, s) => r * s * drawn(cross(sub(u, c), sub(v, c)).atan2(dot(sub(u, c), sub(v, c))), 4.0 * self.bs[i].atan()),
            }
        };
        let vanishing = |i: usize| {
            let (l, g) = (length(i), self.growth(i, &edges[i], t, z, to - from));
            l <= slack && g < 0.0 && (l * (to - from).abs() <= -g * slack || gone_at_next(i))
        };
        let mut gone: Vec<bool> = (0..n).map(vanishing).collect();
        // A wall left between two it lies along (a pocket's floor drafted up to
        // where its sides vanished) bounds nothing past there: it goes too.
        let along = |a: usize, b: usize| matches!((w[a], w[b]), (Wall::Line(na, _), Wall::Line(nb, _)) if dot(na, nb) > 1.0 - 1e-12) && self.flush(a, b, z);
        loop {
            let keep: Vec<usize> = (0..n).filter(|&i| !gone[i]).collect();
            let k = keep.len();
            let flat = (0..k)
                .map(|a| (keep[(a + k - 1) % k], keep[a], keep[(a + 1) % k]))
                .find(|&(p, m, j)| k > 2 && (gone[(m + n - 1) % n] || gone[(m + 1) % n]) && along(p, m) && along(m, j));
            let Some((_, m, _)) = flat else { break };
            gone[m] = true;
        }
        let past = gone.contains(&true).then(|| self.trimmed(&gone, from, z, &w, &ends));
        // The section closes where it has: all of it within the allowance of one
        // segment (a point or a ridge, not merely small against its perimeter, as a
        // wide part joined to a long thin one is), not growing, and the walls left
        // past the edges vanishing there collapsed (too few to close, or opposite
        // walls meeting). A thin section an edge vanishes from, the walls left still
        // a section, carries on; one whose trim is refused (beside a round, say) is
        // refused, not closed. Its area grows where its rate is over what rounding
        // can make of it, however thin it is.
        let scale = ends.iter().flat_map(|e| [e.0, e.1]).flatten().fold(1e9 * self.eps, |m, x| m.max(x.abs()));
        let rounding = 1e3 * f64::EPSILON * scale * self.slopes.iter().map(|s| s.abs()).sum::<f64>();
        let (q, _) = self.solve(z)?;
        let shrink = -self.swell(z) * (to - from).signum();
        // With no edge read as vanishing (each shrinking too slowly to tell, at the
        // floats near it), nothing says the section has collapsed: it has closed only
        // where all of its area is gone within the allowance's height as it shrinks.
        // Else part of it has met while the rest is still there.
        let pts: Vec<P> = q.iter().map(|p| [p[0], p[1]]).collect();
        let area = 0.5 * (chord_area(&pts) + (0..q.len()).map(|i| segment(pts[i], pts[(i + 1) % q.len()], q[i][2])).sum::<f64>());
        let met = past.is_some() || area <= shrink.max(0.0) * slack;
        if thin(&q, slack) && shrink >= -rounding && matches!(past, None | Some(Err(Cut::Collapsed(_)))) {
            if met {
                return Ok(Some((z, None)));
            }
            return Err(format!(
                "the polygon's section is drafted shut in part at z = {z} while walls left still bound the rest: it pinches there (ink ends a drafted span only where all of its section is drafted shut): shorten the span or the drafts"
            ));
        }
        if let Some(i) = (0..n).find(|&i| ends[i].2 != 0.0 && norm(sub(ends[i].1, ends[i].0)) <= slack) {
            return Err(format!(
                "the polygon's round at {} vanishes at z = {z}: ink cuts a drafted span where an edge vanishes, not a round: shorten the span or the drafts",
                self.at(i)
            ));
        }
        match past {
            Some(Ok(t)) => Ok(Some((z, Some(t)))),
            Some(Err(Cut::Collapsed(e) | Cut::Refused(e))) => Err(e),
            None => {
                let c = &conds[which];
                let fail_z = failed_at.unwrap_or(bad);
                Err(self.solve(fail_z).err().unwrap_or_else(|| format!("the polygon's corner at {}: {} at z = {fail_z}", self.at(c.at), c.what)))
            }
        }
    }

    /// How fast edge i (its ends u to v as curves in t, at height z there, z moving
    /// `run` a unit of t) grows at t: a line along itself; an arc by its length, r
    /// times its sweep, read round its circle (wherever on it the arc has moved, a
    /// major arc's sweep its own, not wrapped to its chord's other side), or, its
    /// radius drafted under the allowance, by its radius.
    fn growth(&self, i: usize, (u, v): &(XP, XP), t: f64, z: f64, run: f64) -> f64 {
        use curve::{pcross, pdot, pk, psub};
        match self.walls[i] {
            Wall::Line(n, _) => Ex::d(&pdot(&psub(v, u), &pk([-n[1], n[0]]))).at(I::point(t)).hi,
            Wall::Circle(c, r, s) => {
                let (r, dr) = (r + s * self.slopes[i] * z, s * self.slopes[i] * run);
                if r.abs() <= 100.0 * self.eps {
                    return r.signum() * dr;
                }
                let (a, b) = (psub(u, &pk(c)), psub(v, &pk(c)));
                let (x, y) = (pdot(&a, &b), pcross(&a, &b));
                let (xv, yv, dx, dy) = (x.at(t), y.at(t), Ex::d(&x).at(t), Ex::d(&y).at(t));
                s * (dr * drawn(yv.atan2(xv), 4.0 * self.bs[i].atan()) + r * (xv * dy - yv * dx) / (xv * xv + yv * yv))
            }
        }
    }

    /// How fast the section's area grows with z at height z: each wall moving out
    /// at its slope along its part of the section, each round with its centre.
    fn swell(&self, z: f64) -> f64 {
        let n = self.walls.len();
        let Ok((w, ends)) = self.ends(z) else { return 0.0 };
        let out = |wl: Wall, x: P| match wl {
            Wall::Line(n, _) => n,
            Wall::Circle(c, _, s) => mul(unit(sub(x, c)), s),
        };
        let mut rate = 0.0;
        for i in 0..n {
            let (u, v) = (ends[i].1, ends[(i + 1) % n].0);
            let part = match w[i] {
                Wall::Line(..) => norm(sub(v, u)),
                Wall::Circle(c, r, _) => r.abs() * (4.0 * self.sweep(i, c, u, v).unwrap_or(0.0).atan()).abs(),
            };
            rate += self.slopes[i] * part;
            if ends[i].2 != 0.0 {
                // The round's centre moves along both walls' offsets: n_a.c' = s_a, n_b.c' = s_b.
                let (p, (t0, t1)) = ((i + n - 1) % n, (ends[i].0, ends[i].1));
                let (na, nb, sa, sb) = (out(w[p], t0), out(w[i], t1), self.slopes[p], self.slopes[i]);
                let det = cross(na, nb);
                let cv = [(sa * nb[1] - sb * na[1]) / det, (na[0] * sb - nb[0] * sa) / det];
                rate += dot(cv, [t1[1] - t0[1], t0[0] - t1[0]]);
            }
        }
        rate
    }

    /// This construction from `from` to `to` as curves in t (z = from + t (to -
    /// from)): what must hold for it to stay this construction (the checks `solve`
    /// makes, then each trimmed run's staying gone, from index `own` on), and each
    /// edge's ends.
    fn traced(&self, from: f64, to: f64) -> (Vec<Cond>, Vec<(XP, XP)>, usize) {
        use curve::{kx, pcross, pdot, pk, psub, xmul};
        let n = self.walls.len();
        let eps = self.eps;
        let wall = |i: usize, by: f64| (self.wall_at(i, from).moved(by), self.wall_at(i, to).moved(by));
        let mut conds: Vec<Cond> = Vec::new();
        let mut put = |x: X, strict: bool, what: &'static str, at: usize| {
            let holds: Box<dyn Fn(&[I]) -> bool> = if strict { Box::new(|b| b[0].lo > 0.0) } else { Box::new(|b| b[0].lo >= 0.0) };
            conds.push(Cond { qs: Tape::new(&[x]), holds, what, at, cert: false });
        };
        let mut ends: Vec<(XP, XP)> = Vec::with_capacity(n);
        for i in 0..n {
            let p = (i + n - 1) % n;
            let (corner, meets) = meet_x(wall(p, 0.0), wall(i, 0.0), self.pts[i], eps);
            if let Some(q) = meets {
                put(q, false, PART, i);
            }
            let r = self.rounds[i];
            if r == 0.0 {
                ends.push((corner.clone(), corner));
                continue;
            }
            let s = self.turn[i];
            let near = meet(self.wall_at(p, from), self.wall_at(i, from), self.pts[i], eps).unwrap_or(self.pts[i]);
            let (c, fits) = meet_x(wall(p, -s * r), wall(i, -s * r), near, eps);
            if let Some(q) = fits {
                put(q, false, MISFIT, i);
            }
            let (t0, t1) = (foot_x(wall(p, 0.0), &c), foot_x(wall(i, 0.0), &c));
            put(xmul(&kx(s), &pcross(&psub(&t0, &c), &psub(&t1, &c))), true, MISFIT, i);
            ends.push((t0, t1));
        }
        let mut edges = Vec::with_capacity(n);
        for i in 0..n {
            let (u, v) = (&ends[i].1, &ends[(i + 1) % n].0);
            match self.walls[i] {
                Wall::Line(nr, _) => put(pdot(&psub(v, u), &pk([-nr[1], nr[0]])), true, "the edge from it turns back", i),
                Wall::Circle(c, ..) => {
                    let (a, b) = (psub(u, &pk(c)), psub(v, &pk(c)));
                    let sweep = 4.0 * self.bs[i].atan();
                    let (cs, sn) = (kx(sweep.cos()), kx(sweep.sin()));
                    let turned = [curve::xsub(&xmul(&a[0], &cs), &xmul(&a[1], &sn)), curve::xadd(&xmul(&a[0], &sn), &xmul(&a[1], &cs))];
                    put(pdot(&turned, &b), true, "the arc from it turns back", i);
                    let side = xmul(&kx(sweep.signum()), &pcross(&a, &b));
                    if sweep.abs() <= std::f64::consts::FRAC_PI_2 {
                        put(side, true, "the arc from it turns back", i);
                    } else if sweep.abs() >= 3.0 * std::f64::consts::FRAC_PI_2 {
                        put(xmul(&kx(-1.0), &side), true, "the arc from it turns back", i);
                    }
                }
            }
            edges.push((u.clone(), v.clone()));
        }
        let own = conds.len();
        for (k, g) in self.ghosts.iter().enumerate() {
            conds.extend(g.conds(self, from, to).into_iter().map(|c| Cond { at: k, ..c }));
        }
        (conds, edges, own)
    }

    /// Whether straight walls a and b lie along one line at height z, facing either
    /// way: their offsets agree within the allowance, and the gap left between them
    /// closes within the allowance's height in z as they are drafted (or is rounding).
    /// Walls a little apart drafting together slowly have not met: the section
    /// between them is still there, for a while yet.
    fn flush(&self, a: usize, b: usize, z: f64) -> bool {
        match (self.wall_at(a, z), self.wall_at(b, z)) {
            (Wall::Line(na, ka), Wall::Line(nb, kb)) if cross(na, nb).abs() <= 1e-12 => {
                let d = dot(na, nb).signum();
                let (gap, rate) = ((ka - d * kb).abs(), (self.slopes[a] - d * self.slopes[b]).abs());
                let slack = 100.0 * self.eps;
                gap <= slack && gap <= slack * rate + 1e3 * f64::EPSILON * (ka.abs() + kb.abs() + 1e9 * self.eps)
            }
            _ => false,
        }
    }

    /// Where the section closes between a piece's end h and the span's end `end`
    /// (a point or a ridge exactly there, which the piece stopped just short of).
    /// Built there, it closes only where it has collapsed: within the allowance it
    /// is built to of a segment, not merely thin.
    pub(super) fn shut(&self, h: f64, end: f64) -> Option<f64> {
        match self.solve(end) {
            Ok((q, _)) => thin(&q, self.eps).then_some(end),
            Err(_) if h != end => match self.event(h, end) {
                Ok(Some((z, None))) => Some(z),
                _ => None,
            },
            Err(_) => None,
        }
    }

    /// These walls past height z where the edges `gone` vanish there: those
    /// left, each run of them gone replaced by one corner where the walls either
    /// side meet (within the allowance of the corners it replaces), and each
    /// corner and arc drawn as it is at z (this construction holding from `from`).
    /// Err where the walls left have collapsed (too few to close, or all along the
    /// one line two facing walls meet on), or the trim is refused.
    fn trimmed(&self, gone: &[bool], from: f64, z: f64, w: &[Wall], ends: &[(P, P, f64)]) -> Result<Walls, Cut> {
        let n = self.walls.len();
        let slack = 100.0 * self.eps;
        let keep: Vec<usize> = (0..n).filter(|&i| !gone[i]).collect();
        let k = keep.len();
        let vanish = |i: usize, why: &str| format!("the polygon's edge from {} to {} vanishes at z = {z}, {why}: shorten the span or the drafts", self.at(i), self.at((i + 1) % n));
        // Walls left side by side that face each other along one line have met: the
        // section between them has collapsed. All of it has (a ridge) only where every
        // wall left lies along that line (met there, not merely under the allowance
        // apart: see `flush`); else walls left still bound part of it (a spur or a
        // neck drafted shut beside a body that carries on, or a bar still drafting
        // shut): it pinches there, which ink refuses, never reads as the whole section
        // closing.
        let opposite = |a: usize, b: usize| matches!((w[a], w[b]), (Wall::Line(na, _), Wall::Line(nb, _)) if dot(na, nb) < 0.0) && self.flush(a, b, z);
        let ridge = |a: usize| keep.iter().all(|&i| self.flush(i, a, z));
        let unmet = |a: usize, b: usize, i: usize, why: &str| match (opposite(a, b), ridge(a)) {
            (true, true) => Cut::Collapsed(vanish(i, why)),
            (true, false) => Cut::Refused(vanish(
                i,
                "and the walls either side meet face to face while other walls left still bound the section: it pinches there (ink ends a drafted span only where all of its section is drafted shut)",
            )),
            _ => Cut::Refused(vanish(i, why)),
        };
        let first = (0..n).find(|&i| gone[i]).expect("an edge is gone");
        let mut t = Walls {
            pts: Vec::new(),
            bs: Vec::new(),
            slopes: Vec::new(),
            rounds: Vec::new(),
            walls: Vec::new(),
            turn: Vec::new(),
            given: Vec::new(),
            eps: self.eps,
            ghosts: Vec::new(),
        };
        for (a, &j) in keep.iter().enumerate() {
            let p = keep[(a + k - 1) % k];
            if k < 2 || (p + 1) % n == j {
                let why = "and the walls left do not close";
                let c = if k < 2 { Err(Cut::Collapsed(vanish(first, why))) } else { meet(w[p], w[j], self.pts[j], self.eps).ok_or_else(|| unmet(p, j, first, why)) };
                t.pts.push(c?);
                t.rounds.push(self.rounds[j]);
                t.turn.push(self.turn[j]);
                t.given.push(self.given[j]);
            } else {
                let replaced: Vec<usize> = (1..=(j + n - p) % n).map(|d| (p + d) % n).collect();
                if let Some(&c) = replaced.iter().find(|&&c| self.rounds[c] != 0.0) {
                    return Err(Cut::Refused(vanish((c + n - 1) % n, "beside a rounded corner (ink cuts a span where an edge vanishes only between sharp corners)")));
                }
                // Where the walls either side lie along one line, they meet anywhere on it.
                let on = |x: P, c: P| match (w[p], w[j]) {
                    (Wall::Line(np, kp), Wall::Line(nj, _)) if cross(np, nj).abs() <= 1e-12 => (dot(np, c) - kp).abs() <= slack,
                    _ => norm(sub(x, c)) <= slack,
                };
                let x = meet(w[p], w[j], ends[replaced[0]].0, self.eps)
                    .filter(|&x| replaced.iter().all(|&c| on(x, ends[c].0)))
                    .ok_or_else(|| unmet(p, j, replaced[0], "and the walls either side do not meet where it vanishes"))?;
                let s = cross(tangent(w[p], x), tangent(w[j], x));
                let run = &replaced[..replaced.len() - 1];
                // Each join of the chain the run is drawn back in by, as its corner
                // was when this construction began: (p, run[0]), ..., (run[last], j).
                let chain: Vec<Wall> = std::iter::once(p).chain(run.iter().copied()).chain([j]).map(|i| self.walls[i]).collect();
                t.ghosts.push(Ghost {
                    run: run.iter().map(|&i| (self.walls[i], self.slopes[i])).collect(),
                    side: [(a + k - 1) % k, a],
                    near: x,
                    branch: (1..chain.len()).map(|q| branch(chain[q - 1], chain[q], self.pts[replaced[q - 1]])).collect(),
                    watch: None,
                    what: run.iter().map(|&i| format!("edge from {} to {}", self.at(i), self.at((i + 1) % n))).collect(),
                });
                t.pts.push(x);
                t.rounds.push(0.0);
                t.turn.push(if s.abs() <= 1e-6 { 0.0 } else { s.signum() });
                t.given.push(self.given[replaced[0]]);
            }
            t.walls.push(self.walls[j]);
            t.slopes.push(self.slopes[j]);
        }
        for &j in &keep {
            let to = ends[(j + 1) % n].0;
            let b = match w[j] {
                Wall::Line(..) => 0.0,
                Wall::Circle(c, _, _) => self.sweep(j, c, ends[j].1, to).ok_or_else(|| Cut::Refused(vanish(j, "and an arc beside it turns back")))?,
            };
            t.bs.push(b);
        }
        closes(k, &t.bs).map_err(|_| Cut::Collapsed(vanish(first, "leaving too few walls to close")))?;
        // Runs trimmed before stay between the walls either side of them now: where
        // this trim takes one, the nearest left past it, met at the corner here.
        // There each wall of the run is watched against that corner (a run drawn
        // back in between walls it never met has lengths that say nothing), from the
        // side of it the corner is on: an arc against its circle; a straight wall
        // against its line, coming back only where, as the corner crosses it (each
        // time it does), it cuts an edge between those walls (read there, not here:
        // beside an arc, which turns as the corner moves round it, it may at a corner
        // convex or reflex). An arc anywhere in a run ended for good since this
        // construction began (past its cone's apex, or a wall beside it in the run
        // missing its circle) is retired: no later trim brings it back. The rest of
        // that run, with no chain left to draw back in, is watched wall by wall the
        // same way, whether or not this trim takes a wall beside it: a straight wall
        // in it can still come back.
        let left = |mut i: usize, step: usize| {
            while gone[i] {
                i = (i + step) % n;
            }
            keep.iter().position(|&j| j == i).expect("a wall is left")
        };
        for g in &self.ghosts {
            let ended = g.ended(self, from, z);
            let side = [left(g.side[0], n - 1), left(g.side[1], 1)];
            if !(ended.contains(&true) || gone[g.side[0]] || gone[g.side[1]]) {
                t.ghosts.push(Ghost { side, ..g.clone() });
                continue;
            }
            let x = t.pts[side[1]];
            for ((&(wl, s), what), _) in g.run.iter().zip(&g.what).zip(&ended).filter(|(_, e)| !**e) {
                // Which side of it the corner is on (+1 inside, -1 past it): on its
                // circle, either; on a straight wall's line, both ways (0).
                let (off, on) = match wl.moved(s * z) {
                    Wall::Circle(c, r, o) => (o * (norm(sub(x, c)) - r), &[1.0, -1.0][..]),
                    Wall::Line(nv, kv) => (dot(nv, x) - kv, &[0.0][..]),
                };
                let senses: &[f64] = if off > slack {
                    &[-1.0]
                } else if off < -slack {
                    &[1.0]
                } else {
                    on
                };
                for &sense in senses {
                    t.ghosts.push(Ghost { run: vec![(wl, s)], side, near: x, branch: Vec::new(), watch: Some(sense), what: vec![what.clone()] });
                }
            }
        }
        t.solve(z).map_err(Cut::Refused)?;
        Ok(t)
    }
}
