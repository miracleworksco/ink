use super::Simulation;
use super::forces::{Eval, forces, said};
use super::large::{too_far, unread};
use super::linalg::{radius, solve};
use super::masses::Step;
use super::simulation::{Progress, deriv};
use super::sticking::{Met, settle};
use super::trajectory::quintic;
use super::types::{Grip, Layout};
use super::{DEVIATION, MAX_STAGES, RESOLVE, TOLERANCE, out_of_time};
use crate::model::Model;

/// The share of the masses' band a step may leave it off by, past what the steps' own tolerance leaves the motion off
/// by: at its end, for how finely it reads the masses' forcing between its ends (`masses::Step::off`), and at its
/// middle, for how far the band kept over it is from the equation there (`masses::Step::defect`). Measured 2026-12-06
/// over this crate's 430 tests: 2096 steps are cut by it, 1974 of them by the middle alone (216 while the middle
/// asked a quintic with its ends' accelerations by the rule, not the band kept), no test's bound on its
/// evaluations is passed, and the tests take the 74 s they took. The slider kept still under a pulse zero at the
/// span's ends and middle (stick_tests) is cut 6 times, to 15 steps; the one whose forcing a single step
/// takes whole but for its middle once, to 4.
const BAND: f64 = 1e-3;

impl Simulation {
    pub(super) fn jacobian(&self, p: &mut Progress, t: f64) -> Result<Vec<Vec<f64>>, String> {
        jacobian_at(&self.model, &self.lay, &p.grip, t, &p.y, &p.last, &mut p.traj.evaluations)
    }

    pub(super) fn step(&self, p: &mut Progress, until: f64) {
        let (model, lay, (a, b)) = (&self.model, &self.lay, self.span);
        // What starts to fall is not followed to the end: a claim it has not broken by then is open.
        let b = if lay.falls.is_some() { a + 0.999 * (b - a) } else { b };
        // Never integrate across a possible impulse hidden by differentiation.
        // An independent group can still run with the affected joint left out.
        let stop = model.load_stops.iter().find(|(_, joint, _)| joint.is_none_or(|j| !lay.left.iter().any(|l| l.0 == j)));
        let b = stop.map_or(b, |s| s.0.min(b));
        let (ns, n) = (lay.ns, lay.n());
        let finest = self.finest();
        let mut t = *p.traj.t.last().expect("a knot");
        if t < until && std::mem::take(&mut p.limited) {
            p.traj.stopped = None;
        }
        while t < until && p.traj.stopped.is_none() {
            if let Some((at, joint, why)) = stop
                && t >= *at
            {
                (p.gave, p.traj.stopped) = (*joint, Some((t, why.clone())));
                break;
            }
            if let Some((j, why)) = lay.falls.as_ref().filter(|_| t >= b) {
                (p.gave, p.traj.stopped) = (Some(*j), Some((t, why.clone())));
                break;
            }
            if out_of_time(self.span, p.traj.evaluations) {
                p.traj.stopped = Some((t, format!("the call's time limit passed at t = {t} (--timeout, or ink mcp's limit): a longer limit steps further")));
                p.limited = true;
                break;
            }
            if p.traj.evaluations > MAX_STAGES {
                let cause = if p.switches * 8 > p.traj.t.len() {
                    format!("what drives it switched {} times, each stepped across", p.switches)
                } else if p.sticks * 8 > p.traj.t.len() {
                    format!("its couplings' friction took hold of it or let it go {} times, each found and stepped across", p.sticks)
                } else {
                    "a mechanism whose motion its steps must follow in fine detail (a fast oscillation they resolve, or a force far past what it moves)".into()
                };
                let why = format!("past {MAX_STAGES} stages evaluated, {} steps accepted and {} rejected, its steps {:.3e} s ({cause})", p.traj.t.len() - 1, p.traj.rejected, p.h);
                p.traj.stopped = Some((t, why));
                break;
            }
            let mut h = p.h.min(b - t);
            let sim: Vec<[f64; 3]> = (0..ns).map(|i| [p.y[i], p.y[n + i], p.last.acc[i]]).collect();
            let mut across = false;
            // The grips to settle past this knot (a speed turned back at it, or a held coordinate's drive passed what
            // holds it): the finest step across, they settled at its end.
            let due = p.due.take();
            if due.is_some() {
                p.resume.get_or_insert(p.h);
                (h, across) = (finest.max(8.0 * (t.next_up() - t)).min(b - t), true);
            } else if h > finest && model.switches((t, t + h), &sim) {
                let (mut lo, mut hi) = (t, t + h);
                while hi - lo > finest {
                    let mid = ink_core::eval::span_mid((lo, hi));
                    if mid == lo || mid == hi {
                        break;
                    }
                    if model.switches((lo, mid), &sim) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                if lo > t {
                    p.resume.get_or_insert(p.h);
                    h = lo - t;
                } else {
                    h = hi - t;
                    across = true;
                }
            }
            if t + h == t {
                p.traj.stopped = Some((t, "its steps shrank to nothing".into()));
                break;
            }
            let t1 = if b - (t + h) < 1e-12 * (b - a) { b } else { t + h };
            let attempt = if p.stiff { self.radau(p, t, h, t1, across) } else { self.dopri(p, t, h, t1, across) };
            let (mut delta, mut ev, mut hnew, cont) = match attempt {
                Attempt::Failed(at, why) => {
                    p.traj.rejected += 1;
                    if h < finest || across {
                        p.traj.stopped = Some((at, why));
                        break;
                    }
                    p.h = h * 0.25;
                    p.reject = true;
                    continue;
                }
                Attempt::Reject(hnew) => {
                    p.traj.rejected += 1;
                    p.reject = true;
                    p.h = hnew;
                    continue;
                }
                Attempt::Accept { delta, knot, hnew, cont } => (delta, knot, hnew, cont),
            };
            let mut y1: Vec<_> = p.y.iter().zip(&delta).map(|(y, dy)| y + dy).collect();
            // A held coordinate keeps its place to the bit: what its speed's slot stepped was only watched.
            for &(i, _) in &ev.watch {
                (y1[i], y1[n + i], delta[i]) = (p.y[i], 0.0, 0.0);
            }
            delta.truncate(n);
            if across && !lay.w.is_empty() {
                for (j, &w) in lay.w.iter().enumerate() {
                    let (d0, d1) = (p.last.drives[w], ev.drives[w]);
                    delta[ns + j] -= d1[0] - d0[0] - d0[1] * h - 0.5 * d0[2] * h * h;
                    y1[ns + j] = p.y[ns + j] + delta[ns + j];
                    y1[n + ns + j] -= d1[1] - d0[1] - d0[2] * h;
                }
                p.traj.evaluations += 1;
                ev = match forces(model, lay, &p.grip, t1, &y1[..n], &y1[n..], &ev.acc) {
                    Ok(ev) => ev,
                    Err(f) => {
                        p.traj.stopped = Some((t1, said(model, t1, &y1[n..], f)));
                        break;
                    }
                };
            }
            let settling = due.is_some();
            match due {
                // Every speed that turned back by this step's end is at rest there.
                Some(mut stops) => {
                    for i in (0..ns).filter(|&i| matches!(p.grip[i], Grip::Slip(way) if way * y1[n + i] <= 0.0)) {
                        if !stops.contains(&i) {
                            stops.push(i);
                        }
                    }
                    p.due = Some(stops);
                }
                None => match self.met(p, (t, t1), &y1, &ev, &delta, across) {
                    Ok(Some(Met::Inside(share))) => {
                        p.resume.get_or_insert(p.h);
                        p.h = share * h;
                        p.cuts += 1;
                        p.traj.rejected += 1;
                        continue;
                    }
                    Ok(Some(Met::Ends(stops))) => p.due = Some(stops),
                    Ok(None) => {}
                    Err(f) => {
                        p.traj.stopped = Some((t1, said(model, t1, &y1[n..], f)));
                        break;
                    }
                },
            }
            // What pushes it between the moments the method read, which nothing the state did at them shows.
            if !settling
                && !across
                && h > 4.0 * finest
                && let Some(before) = self.unread(p, (t, t1 - t), &self.motion(p, (&y1, &ev), &delta, t1 - t))
            {
                p.traj.rejected += 1;
                p.reject = true;
                (p.due, p.holds) = (None, None);
                (p.cuts, p.aimed) = (0, Vec::new());
                p.h = h * before.clamp(0.125, 0.5);
                if let Some(resume) = p.resume.as_mut() {
                    *resume = resume.min(p.h);
                }
                continue;
            }
            // The masses' band over the step. The steps' error control answers for the motion and not for what forces
            // its masses between a step's ends (a motion that is none, under a pulse of the base's acceleration and a
            // force to match, is one step): where the forcing read at the step's ends and middle alone would leave
            // the band off by more than its share, the step is taken again, shorter.
            let mut carried = None;
            if !settling {
                carried = self.over(p, (t, t1 - t), &y1, &ev, &delta);
                if let Some(Ok(step)) = &carried
                    && !across
                    && h > 4.0 * finest
                {
                    let scal = self.scales(p, h);
                    let off = (0..2 * n).map(|i| step.off[i] / (BAND * step.band[i] + scal[i]));
                    // The band kept over the step, at its middle: its acceleration there against the equation's, by
                    // its share of the band there and what would move a speed by its tolerance over the step.
                    let kept = (0..n).map(|i| step.defect[i] / (BAND * step.middle[i] + scal[n + i] / h));
                    let off = off.chain(kept).fold(0.0, f64::max);
                    // The parabola's part is off by the fifth power of the step (the kept band's, at its middle, by
                    // the fourth: cut a little less than it could be).
                    let fits = 0.9 * off.max(1e-10).powf(-0.2);
                    if off > 1.0 {
                        p.traj.rejected += 1;
                        p.reject = true;
                        (p.due, p.holds) = (None, None);
                        (p.cuts, p.aimed) = (0, Vec::new());
                        p.h = h * fits.clamp(0.2, 0.5);
                        if let Some(resume) = p.resume.as_mut() {
                            *resume = resume.min(p.h);
                        }
                        continue;
                    }
                    hnew = hnew.min(h * fits.clamp(0.2, 5.0));
                }
            }
            (p.cuts, p.aimed) = (0, Vec::new());
            let mut turn = None;
            if let Some(stops) = p.due.take_if(|_| settling) {
                // Every speed that turned back is at rest at this one moment, and the grips settled for them all:
                // which turned first is not the steps' to say (the masses' band takes either order, `Sensitivity::turn`).
                let stepped = y1.clone();
                for &i in &stops {
                    y1[n + i] = 0.0;
                }
                match settle(model, lay, t1, &y1[..n], &y1[n..], &ev.acc, &mut p.traj.evaluations, &[]) {
                    Ok(settled) => {
                        p.holds = Some(settled.holds);
                        turn = Some((settled.grip, std::mem::replace(&mut ev, settled.ev), stops, stepped));
                    }
                    Err(f) => {
                        p.traj.stopped = Some((t1, said(model, t1, &y1[n..], f)));
                        break;
                    }
                }
            }
            if let Some((j, why)) = too_far(model, lay, &y1, &ev) {
                (p.gave, p.traj.stopped) = (Some(j), Some((t1, why)));
                break;
            }
            let inside = across.then(|| self.inside(p, (t, t1), &y1, &ev));
            p.cont = cont;
            p.hold = h;
            p.f0 = deriv(&y1, &ev);
            p.traj.t.push(t1);
            p.traj.displacement.push(delta);
            p.traj.across.push(inside);
            p.traj.x.push((0..n).map(|i| [y1[i], y1[n + i], ev.acc[i]]).collect());
            p.traj.tensions.push(ev.tensions.clone());
            p.scale = lay.furthest(&p.scale, &y1);
            p.traj.scale.push(p.scale.clone());
            let unread = unread(p.traj.unread.last().expect("the start's"), lay, &y1, &ev);
            p.traj.unread.push(unread);
            p.y = y1;
            match turn {
                None => {
                    p.last = ev;
                    self.keep(p, carried);
                }
                Some((grip, before, stops, stepped)) => {
                    p.last = before;
                    self.carry(p, t1 - t);
                    let before = std::mem::replace(&mut p.last, ev).acc;
                    let slipping = std::mem::replace(&mut p.grip, grip);
                    // The accelerations with these of the speeds turning back at rest and the others slipping on yet.
                    let mut sorted = stops.clone();
                    sorted.sort_unstable();
                    let mut read: Vec<(Vec<usize>, Vec<f64>)> = vec![(Vec::new(), before), (sorted.clone(), p.last.acc.clone())];
                    let mut regime = |turned: &[usize]| -> Result<Vec<f64>, String> {
                        if let Some(known) = read.iter().find(|r| r.0 == turned) {
                            return Ok(known.1.clone());
                        }
                        let mut y = stepped.clone();
                        turned.iter().for_each(|&i| y[n + i] = 0.0);
                        let pending: Vec<(usize, Grip)> = stops.iter().filter(|i| !turned.contains(i)).map(|&i| (i, slipping[i])).collect();
                        let acc = settle(model, lay, t1, &y[..n], &y[n..], &read[0].1, &mut 0, &pending).map_err(|f| said(model, t1, &y[n..], f))?.ev.acc;
                        read.push((turned.to_vec(), acc.clone()));
                        Ok(acc)
                    };
                    if let Some(Err(why)) = p.sens.as_mut().map(|s| s.turn(model, lay, &p.grip, t1, &p.y, &p.last, &sorted, &mut regime)) {
                        (p.sens, p.traj.lost) = (None, Some((t1, why)));
                    }
                    (p.jac, p.cont) = (None, None);
                    p.sticks += 1;
                }
            }
            if p.reject {
                hnew = hnew.min(h);
            }
            p.reject = false;
            p.first = false;
            t = t1;
            if across {
                p.jac = None;
                p.cont = None;
                p.switches += usize::from(!settling);
                p.h = p.resume.take().unwrap_or(hnew);
                continue;
            }
            p.h = hnew;
            // Back to Dormand-Prince once the spectral radius falls to a tenth of Radau's entry and h rho < 1.6
            // (LSODA's switch). Springs stay on Radau: DOPRI's |R(1.55i)| = 1.004 grows undamped ringing.
            if p.stiff && lay.nr == 0 {
                p.calm += 1;
                if p.calm >= 15 {
                    p.calm = 0;
                    p.jac = None;
                    if let Ok(j) = self.jacobian(p, t) {
                        let r = radius(&j);
                        if r < 0.1 * p.rho && h * r < 1.6 {
                            (p.stiff, p.stiffs, p.cont, p.rho) = (false, 0, None, 0.0);
                        }
                        p.jac = Some(j);
                    }
                }
            }
        }
    }

    /// The masses' sensitivities over a step of length `h` from the last knot at `t` to the state `y1` (`ev` there,
    /// its places moved by `delta`), where they are carried.
    fn over(&self, p: &Progress, (t, h): (f64, f64), y1: &[f64], ev: &Eval, delta: &[f64]) -> Option<Result<Step, String>> {
        let motion = self.motion(p, (y1, ev), delta, h);
        p.sens.as_ref().map(|s| s.step(&self.model, &self.lay, &p.grip, (t, h), &motion, y1, ev))
    }

    /// The motion over a step of length `h` from the last knot to the state `y1` (`ev` there, its places moved by `delta`).
    fn motion(&self, p: &Progress, (y1, ev): (&[f64], &Eval), delta: &[f64], h: f64) -> Vec<[f64; 6]> {
        let (n, from) = (self.lay.n(), p.traj.x.last().expect("a knot"));
        (0..n).map(|i| quintic(from[i], [y1[i], y1[n + i], ev.acc[i]], delta[i], h)).collect()
    }

    /// The masses' band over the step just taken, to the last knot.
    fn keep(&self, p: &mut Progress, step: Option<Result<Step, String>>) {
        match step {
            Some(Ok(step)) => {
                p.traj.push_mass(step.pieces);
                p.sens = Some(step.next);
            }
            Some(Err(why)) => (p.sens, p.traj.lost) = (None, Some((*p.traj.t.last().expect("a knot"), why))),
            None => {}
        }
    }

    /// The masses' band over the step just taken, to the knot `p.y` and `p.last` are at.
    fn carry(&self, p: &mut Progress, h: f64) {
        let (n, t, from) = (self.lay.n(), *p.traj.t.last().expect("a knot"), p.traj.x.len() - 2);
        let motion: Vec<[f64; 6]> = (0..n).map(|i| quintic(p.traj.x[from][i], [p.y[i], p.y[n + i], p.last.acc[i]], p.traj.displacement[from][i], h)).collect();
        let step = p.sens.as_ref().map(|s| s.step(&self.model, &self.lay, &p.grip, (t - h, h), &motion, &p.y, &p.last));
        self.keep(p, step);
    }

    fn inside(&self, p: &Progress, span: (f64, f64), y1: &[f64], ev: &Eval) -> Vec<[[f64; 2]; 3]> {
        let (ns, n, h) = (self.lay.ns, self.lay.n(), span.1 - span.0);
        let start: Vec<[f64; 3]> = (0..ns).map(|i| [p.y[i], p.y[n + i], p.last.acc[i]]).collect();
        let end: Vec<[f64; 3]> = (0..ns).map(|i| [y1[i], y1[n + i], ev.acc[i]]).collect();
        let reach = self.model.drive_reach(span, &start, &end);
        let unbounded = [f64::NEG_INFINITY, f64::INFINITY];
        let bounded = |lo: f64, hi: f64| if lo.is_finite() && hi.is_finite() && lo <= hi { [lo.next_down(), hi.next_up()] } else { unbounded };
        (self.lay.w.iter().enumerate())
            .map(|(j, &w)| {
                let Some(drive) = reach.get(w) else { return [unbounded; 3] };
                let (c0, c1) = (p.last.drives[w], ev.drives[w]);
                let k = ns + j;
                let (d0, d1) = ([p.y[k], p.y[n + k], p.last.acc[k]], [y1[k], y1[n + k], ev.acc[k]]);
                // Relative to the drive's start: a motor's angle after thousands of turns loses precision.
                let c = |o: usize| {
                    let moved = c1[o] - c0[o];
                    ((drive[o][0] - c0[o]).min(0.0).min(moved), (drive[o][1] - c0[o]).max(0.0).max(moved))
                };
                let own = |o: usize| (d0[o], d1[o] + c1[o] - c0[o]);
                let (speed, acc) = ((d0[1] + c0[1]).abs().max((d1[1] + c1[1]).abs()), (d0[2] + c0[2]).abs().max((d1[2] + c1[2]).abs()));
                let deviation = |o: usize, r: f64| {
                    let ((x0, x1), (lo, hi)) = (own(o), c(o));
                    bounded(x0.min(x1) - r - hi, x0.max(x1) + r - lo)
                };
                let x = deviation(0, h * (speed + h * acc));
                let pull = self.lay.own[k] * self.lay.own[k] * (x[1] - x[0]);
                [x, deviation(1, h * (acc + pull)), deviation(2, pull)]
            })
            .collect()
    }

    pub(super) fn scales(&self, p: &Progress, h: f64) -> Vec<f64> {
        let (n, ns, lay) = (self.lay.n(), self.lay.ns, &self.lay);
        (0..2 * n)
            .map(|i| {
                let k = i % n;
                let absolute = if k < ns { TOLERANCE } else { DEVIATION.max(RESOLVE * p.scale[k]) / lay.gyration[k] };
                match (i < n, p.stiff) {
                    (true, _) => TOLERANCE * p.y[i].abs() + absolute,
                    (false, true) => (TOLERANCE * p.y[k].abs() + absolute) / h,
                    (false, false) => TOLERANCE * p.y[i].abs() + absolute * lay.own[k],
                }
            })
            .collect()
    }

    /// A step whose evaluations, taken in turn from its start, pass a loop's dead point between two of them: none need land
    /// in the band where a moment refuses it (a loop coasting through, its link's force none on either side; or one that
    /// turns over and back between two of them, which then read alike), so each pair's closures are held to have lost no
    /// rank on the curve their values and rates fix between them (`Closure::may_fold_before`). Refused, the step is retried
    /// shorter, and at the finest the simulation stops there.
    pub(super) fn folds(&self, p: &Progress, stages: &[Eval], t: f64) -> Option<Attempt> {
        let before = std::iter::once(&p.last).chain(stages);
        before.zip(stages).any(|(a, b)| a.closure.may_fold_before(&b.closure)).then(|| {
            let why = format!(
                "a dead point past t = {t}: a loop's closure turns over within a step from there (its links come into line, where a force along \
                 them moves nothing and the motion's rates are not defined: the simulated coordinates cannot carry the motion through)"
            );
            Attempt::Failed(t, why)
        })
    }

    pub(super) fn grown(&self, p: &Progress, stages: &[Eval], h: f64, across: bool) -> Option<Attempt> {
        let grows = stages.iter().any(|e| e.inertia.iter().zip(&p.last.inertia).any(|(v, last)| *v > 2.0 * last || *last > 2.0 * v));
        (grows && !across).then_some(Attempt::Reject(h * 0.5))
    }
}

/// The state's rate of change by the state. A held coordinate has no speed to change its place nor to vary: what
/// is left along it is how its place moves the rest.
pub(super) fn jacobian_at(model: &Model, lay: &Layout, grip: &[Grip], t: f64, y: &[f64], base: &Eval, evaluations: &mut usize) -> Result<Vec<Vec<f64>>, String> {
    let n = lay.n();
    let nn = 2 * n;
    let held = |i: usize| i < lay.ns && grip[i] == Grip::Held;
    let mut jac = vec![vec![0.0; nn]; nn];
    for i in (0..n).filter(|&i| !held(i)) {
        jac[i][n + i] = 1.0;
    }
    let nw = lay.w.len();
    for (j, by_speed) in (0..nw).flat_map(|j| [(j, false), (j, true)]) {
        let mut rhs: Vec<f64> = (0..n).map(|a| if held(a) { 0.0 } else { -base.give[usize::from(by_speed)][a][j] }).collect();
        for l in (0..nw).filter(|_| !by_speed) {
            rhs[lay.ns + l] -= 1e6 * base.keff[l][j];
        }
        let col = match &base.left {
            None => solve(&base.mss, &rhs),
            Some(_) => base.gives().map(|lu| lu.solve(&rhs)),
        }
        .unwrap_or_else(|| vec![0.0; n]);
        for i in 0..n {
            jac[n + i][lay.ns + j + if by_speed { n } else { 0 }] = col[i];
        }
    }
    for c in (0..lay.ns).chain((n..n + lay.ns).filter(|c| !held(c - n))) {
        let delta = 1e-7 * y[c].abs().max(1.0);
        let mut y = y.to_vec();
        y[c] += delta;
        *evaluations += 1;
        let ev = forces(model, lay, grip, t, &y[..n], &y[n..], &base.acc).map_err(|f| said(model, t, &y[n..], f))?;
        for i in 0..n {
            jac[n + i][c] = (ev.acc[i] - base.acc[i]) / delta;
        }
    }
    Ok(jac)
}

pub(super) enum Attempt {
    Accept { delta: Vec<f64>, knot: Eval, hnew: f64, cont: Option<[Vec<f64>; 3]> },
    Reject(f64),
    Failed(f64, String),
}

pub(super) fn folded(at: f64, fold: f64) -> String {
    format!(
        "a dead point at t = {at}: the simulated coordinates' generalized inertia has grown {fold:.3e}-fold since the start (a loop folding there: \
         they cannot carry the motion on)"
    )
}
