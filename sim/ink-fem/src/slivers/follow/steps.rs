//! The walk: from a start, each point's leads and leavings followed to what the material joins.

use super::certify::{at_least_half_step, segment_certified, shorter};
use super::*;

impl<'a> Follow<'a> {
    /// Follows the material at `start` to what it joins, by the probes that lead on from each of
    /// its points, unless it is air, held by the cells (`seen` and thick), or a step from material
    /// already followed. A point they lead on from nowhere, or back only the one way, is shown to
    /// end there (`ends`); material leaving a point they lead on from more ways, that none of
    /// them meets, is not followed.
    pub(crate) fn from(&mut self, start: V3, seen: &dyn Fn(V3) -> bool) {
        self.walk(start, seen, false, false);
    }

    /// Follows all the material at `start`, which must be followed from there, as a tie is taken
    /// as none only where it is: air, or material the cells hold, is not shown followed (`short`),
    /// the walk starts even a step from material already followed, so that each piece it is given
    /// a point of is walked from that point, and what leaves each of its points' boxes where no
    /// step leads is followed too or the walk is short (`leaving`). Material followed by probes
    /// alone (`from`) is not all followed, so no such walk comes before this one.
    pub(crate) fn start_at(&mut self, start: V3, seen: &dyn Fn(V3) -> bool) {
        if self.probed {
            self.out.short.get_or_insert(start);
        }
        self.walk(start, seen, true, false);
    }

    /// `prechecked`: `start` is one `keep_probe_starts` kept, so not turned back as air or held.
    pub(super) fn walk(&mut self, start: V3, seen: &dyn Fn(V3) -> bool, all: bool, prechecked: bool) {
        // A walk already short is told so whatever else it follows.
        if self.out.short.is_some() {
            return;
        }
        let stride = STRIDE * self.s;
        let (tb, tape) = self.over_with_box(start);
        let mut f = Vec::new();
        if !prechecked {
            eval_points(&tape, self.ctx, &[start], &mut f);
            if f[0] > 0.0 || seen(start) && thick((&tape, tb), self.shape, self.local, self.ctx, &[start], THICK * self.s)[0] {
                if all {
                    self.out.short.get_or_insert(start);
                }
                return;
            }
        }
        // A step from material already followed is not followed again (`from`).
        if !all && self.has_met_unheld(&tape, start, stride) {
            return;
        }
        let met: Vec<u32> = self.near(start, stride).into_iter().filter(|&q| self.joined(&tape, start, self.out.at[q as usize], stride)).collect();
        if self.left == 0 || ink_kernel::stop::reached() {
            self.out.short.get_or_insert(start);
            return;
        }
        self.probed |= !all;
        let start = self.middle(&tape, start, stride);
        let first = self.reach(start, false);
        met.into_iter().for_each(|q| self.step(first, q));
        let mut queue = std::collections::VecDeque::from([first]);
        let mut tried: Vec<u32> = Vec::new();
        while let Some(i) = queue.pop_front() {
            tried.push(i);
            let p = self.out.at[i as usize];
            if self.left == 0 || ink_kernel::stop::reached() {
                self.out.short.get_or_insert(p);
                return;
            }
            self.left -= 1;
            let (tb, tape) = self.over_with_box(p);
            let ways = Self::ways(&eval::eval_grads(&tape, self.ctx, &[p])[0]);
            let whole: Vec<V3> = ways.iter().map(|w| v3::add(p, v3::scale(*w, stride))).collect();
            eval_points(&tape, self.ctx, &whole, &mut f);
            let steps = shorter(stride);
            let (mut leads, mut to, mut rest): (Vec<V3>, Vec<V3>, Vec<V3>) = (Vec::new(), Vec::new(), Vec::new());
            for ((&way, &raw), &lands) in ways.iter().zip(&whole).zip(&f) {
                if let Some(q) = self.met(&tape, p, raw, BESIDE * stride, stride, i) {
                    leads.push(v3::sub(raw, p));
                    self.step(i, q);
                } else if let Some(q) = (lands <= 0.0).then(|| self.land(&tape, p, raw, way, stride)).flatten() {
                    leads.push(v3::sub(q, p));
                    to.push(q);
                } else {
                    rest.push(way);
                }
            }
            rest.retain(|way| !leads.iter().any(|l| v3::dot(*l, *way) > 0.5 * v3::norm(*l)));
            let mut short: Vec<V3> = Vec::new();
            for way in rest {
                let tries: Vec<V3> = steps.iter().map(|t| v3::add(p, v3::scale(way, *t))).collect();
                let mut lands = Vec::new();
                eval_points(&tape, self.ctx, &tries, &mut lands);
                let landed = (0..tries.len()).filter(|&j| lands[j] <= 0.0).find_map(|j| self.land(&tape, p, tries[j], way, steps[j]).map(|q| (q, steps[j])));
                short.extend(landed.filter(|(q, step)| v3::norm(v3::sub(*q, p)) >= 0.5 * step).map(|l| l.0));
            }
            let far = |q: &V3| v3::norm(v3::sub(*q, p));
            short.sort_by(|a, b| far(b).total_cmp(&far(a)));
            for q in short {
                let v = v3::sub(q, p);
                if !leads.iter().any(|l| v3::norm(*l) >= v3::norm(v) && v3::dot(*l, v) > LED * v3::norm(*l) * v3::norm(v)) {
                    leads.push(v);
                    to.push(q);
                }
            }
            // A rod thinner than the shortest step lies along none of the ways tried: few lead on, as on a
            // sheet's edge, where the search finds a sheet and adds nothing.
            if leads.len() <= ROD {
                to.extend(self.around(&tape, p, &leads, stride / f64::from(1u32 << SHORTER)));
            }
            for q in to {
                self.lead(&tape, tb, i, q, BESIDE * far(&q).min(stride), false, seen, &mut queue);
            }
            if all && !self.leave(&tape, tb, i, seen, &mut queue) {
                self.out.short.get_or_insert(p);
                return;
            }
        }
        if all {
            return;
        }
        // A point the probes lead on from nowhere, or back only the one way: that every probe
        // missed does not say the material ends there. Its end is shown, or it is not followed.
        let endpoints: Vec<(V3, Option<V3>, Arc<Tape>)> = tried
            .into_iter()
            .filter_map(|i| {
                let to = &self.next[i as usize];
                if to.len() > 1 {
                    return None;
                }
                let (p, toward) = (self.out.at[i as usize], to.first().map(|&j| self.out.at[j as usize]));
                let tape = self.over(p);
                Some((p, toward, tape))
            })
            .collect();
        if endpoints.len() >= 4 {
            if let Some((p, _, _)) = endpoints.par_iter().find_first(|(p, toward, tape)| !self.ends(tape, *p, *toward, stride)) {
                self.out.short.get_or_insert(*p);
            }
        } else {
            for (p, toward, tape) in endpoints {
                if !self.ends(&tape, p, toward, stride) {
                    self.out.short.get_or_insert(p);
                    return;
                }
            }
        }
    }

    /// Follows the material leaving point `i`'s box other than toward the points steps join it to
    /// (`leaving`): that every probe from a point missed does not say no material leaves it there,
    /// as a rod thinner than the shortest step off a sheet's edge. `false` where it may leave
    /// somewhere no point of it is found.
    fn leave(&mut self, tape: &Arc<Tape>, tb: [interval::I; 3], i: u32, seen: &dyn Fn(V3) -> bool, queue: &mut std::collections::VecDeque<u32>) -> bool {
        let (p, stride) = (self.out.at[i as usize], STRIDE * self.s);
        let far = |q: &V3| v3::norm(v3::sub(*q, p));
        let toward: Vec<V3> = self.next[i as usize].iter().map(|&j| self.out.at[j as usize]).filter(|&q| self.joined(tape, p, q, stride)).collect();
        let Some(more) = self.leaving(tape, p, &toward, stride) else { return false };
        // A point of each piece crossing a face of the box: one joined to a point of a piece
        // already followed on the exact same box face (`face == df`), through one convex term
        // of the union the field is, is of that piece. Points on different faces are never
        // grouped even if they share a coordinate plane.
        let mut pieces: Vec<(V3, u8)> = Vec::new();
        for (c, face) in more {
            if pieces.iter().any(|&(d, df)| face == df && segment_certified(tape, self.ctx, c, d, 0)) {
                continue;
            }
            pieces.push((c, face));
            // Material a step from what is followed, ahead of `p` with `c -> r` certified in
            // material: record the two-step path `p -> c -> r` without queueing `c`, preserving
            // the exact walk distance `||c - p|| + ||r - c||` so shortest-path endpoint labels
            // in `ties.rs` are never altered by triangle-inequality shortening.
            if let Some(r) = self.met_ahead(tape, i, c, BESIDE * stride, true) {
                let held = seen(c) && thick((tape, tb), self.shape, self.local, self.ctx, &[c], THICK * self.s)[0];
                let j = self.waypoint(c, held);
                self.step(i, j);
                self.step(j, r);
                continue;
            }
            // Along the way it leaves, as far as a probe lands, else where it leaves: only where
            // it lands on, at least half as far as `c` (certified in outward-rounded intervals),
            // in material certified so and certified joined to `c`, as a probe's float field
            // may hold material where there is none.
            let step = far(&c);
            let on = |q: &V3| {
                at_least_half_step(p, c, *q) && eval_interval(tape, self.ctx, q.map(interval::I::point), None).hi < 0.0 && segment_certified(tape, self.ctx, c, *q, HALVES)
            };
            let way = v3::unit(v3::sub(c, p));
            let ts: Vec<f64> = std::iter::once(stride).chain(shorter(stride)).filter(|&t| t > step).collect();
            let tries: Vec<V3> = ts.iter().map(|t| v3::add(p, v3::scale(way, *t))).collect();
            let mut lands = Vec::new();
            eval_points(tape, self.ctx, &tries, &mut lands);
            let landed = (0..tries.len()).filter(|&j| lands[j] <= 0.0).find_map(|j| self.land(tape, p, tries[j], way, ts[j]).filter(on));
            let q = landed.unwrap_or_else(|| Some(self.middle(tape, c, step)).filter(on).unwrap_or(c));
            // At `c` itself, already shown to meet no point followed; when `q != c`, route
            // through `c` (`p -> c -> q` or `p -> c -> q -> r`) so the walk never shortens the
            // path through the box exit.
            if q == c {
                self.lead(tape, tb, i, c, 0.0, true, seen, queue);
            } else {
                let held_c = seen(c) && thick((tape, tb), self.shape, self.local, self.ctx, &[c], THICK * self.s)[0];
                let jc = self.waypoint(c, held_c);
                self.step(i, jc);
                if let Some(r) = self.met_ahead(tape, i, q, BESIDE * stride, true) {
                    let held_q = seen(q) && thick((tape, tb), self.shape, self.local, self.ctx, &[q], THICK * self.s)[0];
                    let jq = self.waypoint(q, held_q);
                    self.step(jc, jq);
                    self.step(jq, r);
                } else {
                    self.lead(tape, tb, jc, q, 0.0, true, seen, queue);
                }
            }
        }
        true
    }

    /// Joins point `i` to the material at `q`: to a point already followed beside it, ahead of `i`
    /// (`met_ahead`), else to a new point there, to be followed unless the cells hold it.
    fn lead(&mut self, tape: &Tape, tb: [interval::I; 3], i: u32, q: V3, reach: f64, certified: bool, seen: &dyn Fn(V3) -> bool, queue: &mut std::collections::VecDeque<u32>) {
        if let Some(r) = self.met_ahead(tape, i, q, reach, certified) {
            self.step(i, r);
            return;
        }
        let held = seen(q) && thick((tape, tb), self.shape, self.local, self.ctx, &[q], THICK * self.s)[0];
        let j = self.reach(q, held);
        self.step(i, j);
        if !held {
            queue.push_back(j);
        }
    }
}
