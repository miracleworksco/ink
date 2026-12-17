//! Sticking, as a hybrid system whose events are found on the steps (Karnopp 1985 holds a band of speeds; here the
//! speed is zero itself). A simulated coordinate a coupling's loss turns with is held where its speed reaches zero
//! while what drives it lies within what that friction holds, its place kept exactly (the anchor of Steel's
//! position-holding friction: Skild AI and NVIDIA, Apache-2.0), and let go the moment the drive passes it.

use super::forces::{Eval, band, forces, forces_of, groups, turning};
use super::simulation::Progress;
use super::trajectory::{crossings, quintic};
use super::types::{Fail, Grip, Layout};
use super::{Simulation, TOLERANCE};
use crate::model::Model;

/// Each held coordinate, and what is left of its drive charged back and on, with their rounding (`forces::band`).
pub(super) type Holds = Vec<(usize, [f64; 3])>;

pub(super) struct Settled {
    pub(super) grip: Vec<Grip>,
    pub(super) ev: Eval,
    pub(super) holds: Holds,
}

/// The most coordinates at rest at once, of those that act on one another, whose every way of holding or slipping is
/// tried (3 ways each).
const SEARCHED: usize = 10;

/// Each simulated coordinate's grip at a state, and the accelerations under them. One at rest is held where its
/// drive lies within what its couplings' friction holds (static friction first: Painlevé's other motion, a
/// self-locking coupling running away from rest, is not taken), else slips the way the drive passes it. Those
/// `pending` keep the grip given: their speeds turned at this moment too, and each is settled in its turn.
///
/// Each is first let go as its drive passes what holds it, and held again where it would slip back. Where that finds
/// no balance (a self-locking coupling let go has none where the inertia it leaves is negative, though held it may
/// lie within what the others' accelerations make its friction hold) or comes round to grips it left, every way
/// those at rest may be held or slip is tried, the fewest let go first: the first whose forces ask for no other
/// stands, and only where none does is there no motion to give.
///
/// Where those at rest are more than are tried every way of together, they are tried by the groups that act on one
/// another (`forces::groups`), each group on its own rows alone (`forces_of`): how one group is held asks nothing of
/// another's, so a screw at rest beside the mechanism is no part of its search, and a group that has no balance until
/// its own are let go does not keep another from finding its own (with the forces of all of them asked
/// at each try, two such groups each waited on the other). What the groups find is then asked of all of them at
/// once before it stands.
pub(super) fn settle(model: &Model, lay: &Layout, t: f64, q: &[f64], v: &[f64], guess: &[f64], evaluations: &mut usize, pending: &[(usize, Grip)]) -> Result<Settled, Fail> {
    let turns = turning(model, lay, t, q, v)?;
    let kept = |i: usize| pending.iter().find(|p| p.0 == i).map(|p| p.1);
    let start: Vec<Grip> = (0..lay.ns)
        .map(|i| match kept(i) {
            Some(grip) => grip,
            None if !turns[i] => Grip::Free,
            None if v[i] == 0.0 => Grip::Held,
            None => Grip::Slip(v[i].signum()),
        })
        .collect();
    // The grips the forces under these ask for (the same, where these stand), or why no accelerations balance them:
    // of all the rows, or of one group's (`rows`) with only its own coordinates asked.
    let mut trial = |grip: &[Grip], rows: Option<&[bool]>| -> Result<Result<(Vec<Grip>, Eval, Holds), Fail>, Fail> {
        *evaluations += 1;
        let ev = match forces_of(model, lay, grip, t, q, v, guess, rows) {
            Ok(ev) => ev,
            Err(f @ Fail::Unbalanced { .. }) => return Ok(Err(f)),
            Err(f) => return Err(f),
        };
        let asked = |i: usize| rows.is_none_or(|rows| rows[i]);
        let holds = band(model, lay, grip, t, q, v, &ev.acc, &asked)?;
        *evaluations += 2 * holds.len();
        let mut next = grip.to_vec();
        for &(i, [back, on, tol]) in &holds {
            if on > tol {
                next[i] = Grip::Slip(1.0);
            } else if back < -tol {
                next[i] = Grip::Slip(-1.0);
            }
        }
        for i in (0..lay.ns).filter(|&i| asked(i)) {
            if let Grip::Slip(way) = grip[i]
                && v[i] == 0.0
                && way * ev.acc[i] < 0.0
                && kept(i).is_none()
            {
                next[i] = Grip::Held;
            }
        }
        Ok(Ok((next, ev, holds)))
    };
    // Each grips tried (with the group whose rows were asked alone) and what they asked for (none: no balance), and
    // the last of all the rows that balanced, whole.
    let mut tried: Vec<(Option<usize>, Vec<Grip>, Option<Vec<Grip>>)> = Vec::new();
    let mut last: Option<(Vec<Grip>, Eval, Holds)> = None;
    // Why none stands: a self-locking coupling's negative inertia says more of it than a round of grips, and that
    // more than a balance not found after one.
    let (mut failed, round) = (None, std::cell::Cell::new(false));
    let mut asks = |grip: &[Grip], rows: Option<(usize, &[bool])>| -> Result<Option<Vec<Grip>>, Fail> {
        if let Some(known) = tried.iter().find(|t| t.0 == rows.map(|r| r.0) && t.1 == grip) {
            return Ok(known.2.clone());
        }
        let next = match trial(grip, rows.map(|r| r.1))? {
            Ok((next, ev, holds)) => {
                if rows.is_none() {
                    last = Some((grip.to_vec(), ev, holds));
                }
                Some(next)
            }
            Err(f) => {
                let locked = |f: &Option<Fail>| matches!(f, Some(Fail::Unbalanced { locked: true, .. }));
                let f = Some(f);
                if if locked(&f) { !locked(&failed) } else { failed.is_none() && !round.get() } {
                    failed = f;
                }
                None
            }
        };
        tried.push((rows.map(|r| r.0), grip.to_vec(), next.clone()));
        Ok(next)
    };
    // The grips of `part` that ask for no other of it, the rest as `base` has them: followed from `base` as each
    // asks, then, where that finds none, every way of them, the fewest let go first.
    let mut settled = |part: &[usize], base: &[Grip], rows: Option<(usize, &[bool])>| -> Result<Option<Vec<Grip>>, Fail> {
        let stands = |grip: &[Grip], next: &[Grip]| part.iter().all(|&i| next[i] == grip[i]);
        let (mut grip, mut walked) = (base.to_vec(), Vec::new());
        while let Some(next) = asks(&grip, rows)? {
            if stands(&grip, &next) {
                return Ok(Some(grip));
            }
            walked.push(grip.clone());
            part.iter().for_each(|&i| grip[i] = next[i]);
            if walked.contains(&grip) {
                round.set(true);
                break;
            }
        }
        if part.len() > SEARCHED {
            return Ok(None);
        }
        for free in 0..=part.len() {
            for set in (0u32..1 << part.len()).filter(|set| set.count_ones() as usize == free) {
                for ways in 0u32..1 << free {
                    let (mut grip, mut k) = (base.to_vec(), 0);
                    for (b, &i) in part.iter().enumerate() {
                        grip[i] = if set >> b & 1 == 0 {
                            Grip::Held
                        } else {
                            k += 1;
                            Grip::Slip(if ways >> (k - 1) & 1 == 0 { 1.0 } else { -1.0 })
                        };
                    }
                    if asks(&grip, rows)?.is_some_and(|next| stands(&grip, &next)) {
                        return Ok(Some(grip));
                    }
                }
            }
        }
        Ok(None)
    };
    let open: Vec<usize> = (0..lay.ns).filter(|&i| start[i] == Grip::Held && kept(i).is_none()).collect();
    // All of them as one first: where each is let go as its drive passes what holds it, that is the whole of it.
    let mut found = settled(&open, &start, None)?;
    if found.is_none() && open.len() > SEARCHED {
        let group = groups(model, lay, t, q, v)?;
        let mut parts: Vec<Vec<usize>> = Vec::new();
        for &i in &open {
            match parts.iter_mut().find(|part| group[part[0]] == group[i]) {
                Some(part) => part.push(i),
                None => parts.push(vec![i]),
            }
        }
        // Each group on its own rows, whatever the others have found or have yet to; then all of them at once.
        let mut grip = Some(start.clone());
        for part in &parts {
            let rows: Vec<bool> = group.iter().map(|g| *g == group[part[0]]).collect();
            let own = settled(part, &start, Some((group[part[0]], &rows)))?;
            grip = grip.zip(own).map(|(mut grip, own)| {
                part.iter().for_each(|&i| grip[i] = own[i]);
                grip
            });
        }
        if let Some(grip) = grip {
            found = settled(&open, &grip, None)?;
        }
    }
    let Some(grip) = found else {
        return Err(failed.unwrap_or_else(|| Fail::Unbalanced {
            locked: false,
            why: "which of them at rest their couplings' friction holds does not settle: letting one go changes what holds another".into(),
        }));
    };
    let (ev, holds) = match last.take_if(|l| l.0 == grip) {
        Some((_, ev, holds)) => (ev, holds),
        None => match trial(&grip, None)? {
            Ok((_, ev, holds)) => (ev, holds),
            Err(f) => return Err(f),
        },
    };
    Ok(Settled { grip, ev, holds })
}

pub(super) enum Met {
    /// At this share of the step: it is taken again up to there.
    Inside(f64),
    /// At the step's end: these coordinates' speeds turn back there, or what holds one is passed, or a loss begins
    /// or ends turning with one. The next step, the finest, settles the grips.
    Ends(Vec<usize>),
}

/// The first share of a step at which its interpolated speed, `way`-ward before, turns back (1 where it does not, 0
/// where it starts turned back and stays so), and the least that speed falls to over the step, times the step. The
/// speed is a quartic: between its extremes (the roots of its slope, each found between the slope's own extremes) it
/// rises or falls throughout, so its least is at one of them or an end, and each stretch on which it falls to zero
/// holds one crossing, bisected. No crossing lies between moments looked at.
pub(super) fn turned(m: &[f64; 6], way: f64) -> (f64, f64) {
    let c: [f64; 5] = std::array::from_fn(|k| way * (k + 1) as f64 * m[k + 1]);
    let speed = |x: f64| c.iter().rev().fold(0.0, |y, a| y * x + a);
    let slope: [f64; 4] = std::array::from_fn(|k| (k + 1) as f64 * c[k + 1]);
    let ends: Vec<f64> = crossings(&slope).into_iter().chain([1.0]).collect();
    let least = ends.iter().map(|&x| speed(x)).fold(speed(0.0), f64::min);
    let (mut from, mut before) = (0.0, speed(0.0));
    for to in ends {
        let after = speed(to);
        if after <= 0.0 && before <= 0.0 {
            return (from, least);
        }
        if after <= 0.0 {
            let (mut lo, mut hi) = (from, to);
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                if speed(mid) > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return (hi, least);
        }
        (from, before) = (to, after);
    }
    (1.0, least)
}

/// What a step made of a slipping coordinate's speed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Turn {
    /// It slips on.
    On,
    /// It turned back at the step's end, to within the finest step or the speed's tolerance.
    Ends,
    /// It turned back at this share of the step, which is taken again up to there.
    At(f64),
}

/// What a step of length `h` made of a speed whose place it interpolates by `piece`: `v1` the speed `way`-ward at
/// its end, `reach` the speed's tolerance. A speed that dips below zero by no more than its tolerance and is on
/// again has not turned. One that has turned did so at its first crossing, however near zero it is by the step's end
/// (a speed may cross early, fall far, and come back to within its tolerance): the step ends there only where the
/// crossing is within the finest step of its end, or where the step was cut to reach this turn (`aimed`) and the
/// speed has stayed within its tolerance of zero since. `last` takes the step's end, no nearer being looked for.
#[allow(clippy::too_many_arguments)]
pub(super) fn turn(piece: &[f64; 6], way: f64, v1: f64, reach: f64, h: f64, finest: f64, last: bool, aimed: bool) -> Turn {
    let (at, least) = if last { (1.0, v1 * h) } else { turned(piece, way) };
    let within = least >= -reach * h;
    if v1 > 0.0 && within {
        return if aimed && v1 <= reach { Turn::Ends } else { Turn::On };
    }
    if last || (1.0 - at) * h <= finest || (aimed && within && v1.abs() <= reach) { Turn::Ends } else { Turn::At(at) }
}

/// By how much the drive of the held coordinate nearest letting go passes what holds it (negative: within it).
fn past(bands: &[(usize, [f64; 3])]) -> f64 {
    bands.iter().map(|(_, [back, on, tol])| (on - tol).max(-back - tol)).fold(f64::NEG_INFINITY, f64::max)
}

impl Simulation {
    pub(super) fn finest(&self) -> f64 {
        1e-9 * (self.span.1 - self.span.0)
    }

    /// What a step accepted to `y1` met: a slipping coordinate's speed turning back, or a held one's drive passing
    /// what holds it, anywhere on the step. Each is at the step's end where it is within the finest step of it (a
    /// turn the step was cut to reach, within the speed's tolerance).
    pub(super) fn met(&self, p: &mut Progress, (t, t1): (f64, f64), y1: &[f64], ev: &Eval, delta: &[f64], across: bool) -> Result<Option<Met>, Fail> {
        let (model, lay) = (&self.model, &self.lay);
        let (ns, n, h, finest) = (lay.ns, lay.n(), t1 - t, self.finest());
        let last = across || h <= 2.0 * finest || p.cuts > 40;
        let pieces: Vec<[f64; 6]> = (0..n).map(|i| quintic([p.y[i], p.y[n + i], p.last.acc[i]], [y1[i], y1[n + i], ev.acc[i]], delta[i], h)).collect();
        let (mut inside, mut stops, mut aimed) = (1.0f64, Vec::new(), Vec::new());
        for i in 0..ns {
            let Grip::Slip(way) = p.grip[i] else { continue };
            match turn(&pieces[i], way, way * y1[n + i], TOLERANCE * lay.own[i], h, finest, last, p.aimed.contains(&i)) {
                Turn::On => {}
                Turn::Ends => stops.push(i),
                Turn::At(at) => {
                    inside = inside.min(at);
                    aimed.push(i);
                }
            }
        }
        let mut lets = (0..ns).any(|i| ev.turns[i] != (p.grip[i] != Grip::Free));
        let mut holds = None;
        if p.grip.contains(&Grip::Held) {
            let start = match p.holds.take() {
                Some(start) => start,
                None => {
                    p.traj.evaluations += 2 * ev.watch.len();
                    band(model, lay, &p.grip, t, &p.y[..n], &p.y[n..], &p.last.acc, &|_| true)?
                }
            };
            p.traj.evaluations += 2 * ev.watch.len();
            let end = band(model, lay, &p.grip, t1, &y1[..n], &y1[n..], &ev.acc, &|_| true)?;
            let at = if last { (past(&end) > 0.0).then_some(1.0) } else { self.passed(p, (t, h), &pieces, &ev.acc, &start, &end)? };
            if let Some(at) = at {
                if (1.0 - at) * h <= 2.0 * finest {
                    lets = true;
                } else {
                    inside = inside.min(at);
                }
            }
            holds = Some((start, end));
        }
        // What holds each at the knot the next step starts from: this step's start where it is taken again.
        Ok(if inside < 1.0 {
            (p.aimed, p.holds) = (aimed, holds.map(|h| h.0));
            Some(Met::Inside(inside.max(finest / h)))
        } else {
            p.holds = holds.map(|h| h.1);
            (lets || !stops.is_empty()).then_some(Met::Ends(stops))
        })
    }

    /// The share of a step, to the finest step, at which what holds a coordinate is first passed on the step's
    /// interpolated motion (`first_passing`), or none where it holds throughout.
    fn passed(&self, p: &mut Progress, (t, h): (f64, f64), pieces: &[[f64; 6]], guess: &[f64], start: &Holds, end: &Holds) -> Result<Option<f64>, Fail> {
        let (model, lay) = (&self.model, &self.lay);
        let n = lay.n();
        let held = start.len();
        let mut over = |x: f64| -> Result<Holds, Fail> {
            let q: Vec<f64> = pieces.iter().map(|m| m.iter().rev().fold(0.0, |y, c| y * x + c)).collect();
            let v: Vec<f64> = pieces.iter().map(|m| (1..6).rev().fold(0.0, |y, k| y * x + k as f64 * m[k]) / h).collect();
            p.traj.evaluations += 2 * held;
            let acc = if held < n {
                p.traj.evaluations += 1;
                forces(model, lay, &p.grip, t + x * h, &q, &v, guess)?.acc
            } else {
                vec![0.0; n]
            };
            band(model, lay, &p.grip, t + x * h, &q, &v, &acc, &|_| true)
        };
        first_passing(start, end, self.finest() / h, &mut over)
    }
}

/// The moments of a step its held coordinates' drives are read at beside its ends: its thirds.
const THIRDS: [f64; 4] = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0];

/// Where the cubic through a drive's four readings (past one end of what holds it, at the step's `THIRDS`) peaks
/// inside the step above every reading before the peak, by more than `rounding` (a drive level to its readings'
/// rounding has no peak to read): where it may pass what holds it sooner than any reading says. The readings after
/// the peak are not asked: a drive that rises further later has still passed first at its first peak.
pub(super) fn peak(g: [f64; 4], rounding: f64) -> Option<f64> {
    let c = [
        g[0],
        (-11.0 * g[0] + 18.0 * g[1] - 9.0 * g[2] + 2.0 * g[3]) / 2.0,
        (18.0 * g[0] - 45.0 * g[1] + 36.0 * g[2] - 9.0 * g[3]) / 2.0,
        (-9.0 * g[0] + 27.0 * g[1] - 27.0 * g[2] + 9.0 * g[3]) / 2.0,
    ];
    crossings(&[c[1], 2.0 * c[2], 3.0 * c[3]]).into_iter().find(|&x| {
        let before = g.iter().zip(THIRDS).filter(|r| r.1 < x).fold(f64::NEG_INFINITY, |m, r| m.max(*r.0));
        2.0 * c[2] + 6.0 * c[3] * x < 0.0 && c.iter().rev().fold(0.0, |y, a| y * x + a) > before + rounding
    })
}

/// The share of a step, to within `width` of it, at which what holds a coordinate is first passed, what holds each
/// read at the step's `start` and `end` and by `over` at any share between; none where they hold throughout. A drive
/// may pass what holds it and come back inside one step (the steps' error control does not see a drive up to a cubic
/// in t, which they integrate exactly), so the step's ends do not say: each held coordinate's drive past either end
/// of what holds it is read at the step's thirds too, and wherever the cubic through its four readings peaks before
/// the first reading past (`peak`), at the peak. The first reading past of them all, in the order of their moments,
/// is bracketed from the one before it: a pair of moments `width` apart about the secant through the bracket's ends,
/// every third about its middle.
///
/// Whether the drive passes at a peak is the reading there's to say, by its own rounding. What a peak must rise by
/// to be read at all is the least rounding of the four: a reading known less well than the others, late in the step
/// or early, is no reason to leave a peak the others show unread (the peak was asked to rise by the
/// most of the four, and one reading known to 16 hid a drive past what held it by 1).
pub(super) fn first_passing(start: &Holds, end: &Holds, width: f64, over: &mut dyn FnMut(f64) -> Result<Holds, Fail>) -> Result<Option<f64>, Fail> {
    let thirds = [over(THIRDS[1])?, over(THIRDS[2])?];
    let read = [start, &thirds[0], &thirds[1], end];
    let mut marks: Vec<(f64, f64)> = THIRDS.iter().zip(read).map(|(&x, holds)| (x, past(holds))).collect();
    // A peak after a reading already past is not the first.
    let until = marks.iter().find(|m| m.1 > 0.0).map_or(1.0, |m| m.0);
    let sides: [fn(&[f64; 3]) -> f64; 2] = [|b| b[1], |b| -b[0]];
    let mut peaks = Vec::new();
    for k in 0..start.len() {
        let read = read.map(|holds| &holds[k].1);
        let rounding = read.iter().map(|b| b[2]).fold(f64::INFINITY, f64::min);
        peaks.extend(sides.iter().filter_map(|side| peak(read.map(side), rounding)).filter(|&x| x < until));
    }
    peaks.sort_by(f64::total_cmp);
    peaks.dedup();
    for x in peaks {
        marks.push((x, past(&over(x)?)));
    }
    marks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(first) = marks.iter().position(|m| m.1 > 0.0) else { return Ok(None) };
    if first == 0 {
        return Ok(Some(0.0));
    }
    let ((mut lo, mut flo), (mut hi, mut fhi)) = (marks[first - 1], marks[first]);
    for k in 0..64 {
        if hi - lo <= width {
            break;
        }
        let secant = lo - flo * (hi - lo) / (fhi - flo);
        let x = if k % 3 == 2 || !(secant > lo && secant < hi) { 0.5 * (lo + hi) } else { secant };
        let (a, b) = ((x - 0.5 * width).max(lo), (x + 0.5 * width).min(hi));
        if a <= lo && b >= hi {
            break;
        }
        if a > lo {
            let fa = past(&over(a)?);
            if fa > 0.0 {
                (hi, fhi) = (a, fa);
                continue;
            }
            (lo, flo) = (a, fa);
        }
        if b < hi {
            let fb = past(&over(b)?);
            if fb > 0.0 {
                (hi, fhi) = (b, fb);
            } else {
                (lo, flo) = (b, fb);
            }
        }
    }
    Ok(Some(hi))
}
