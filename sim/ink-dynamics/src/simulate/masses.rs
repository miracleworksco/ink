//! First-order mass sensitivities S_j' = J S_j + (0, g_j), stepped by the exponential rule
//! S_j1 = e^X S_j0 + h (phi1(X) g_j0 + the sum over k = 1..4 of k! phi_k+1(X) c_jk), X = h (J0 + J1) / 2, the forcing
//! over the step the quartic g_j0 + the sum of c_jk x^k through its values at the step's ends and three moments
//! between them (`BETWEEN`): exact for constant J and a forcing quartic over the step (quintic, in what it leaves at
//! the step's end).
//!
//! The steps' error control is no judge of the forcing. They take whole a motion whose accelerations are quadratic in
//! t (a quadratic pulse of torque on a free rotor is one step), and a motion that is no motion at all, whatever
//! moves under it (a slider kept still on an accelerating base by a force to match is one step, and its
//! mass is forced by the whole of the base's acceleration). So the forcing is judged here: each step is also taken
//! by the parabola through the forcing at its ends and middle alone, and how far that is from the quartic's
//! (`Step::off`) is what the steps are cut by (`Simulation::step`). The two between moments are Gauss's two points
//! on the step, which no forcing zero at the ends and the middle is zero at for being so.
//!
//! Nor does a band right at a step's ends say it is right between them. The band is kept as the quintic through each
//! end's sensitivity, its rate and its acceleration, and a forcing may leave all six as they are and the acceleration
//! between them another (over one step the kept band said the masses moved a slider's acceleration at
//! the middle by nothing, where they forced it). So the kept band is asked the equation it stands for at the step's
//! middle, where a quintic through the ends is furthest from an acceleration it does not follow: how far its
//! acceleration there is from what the sensitivity it gives there and the forcing read there make of it
//! (`Step::defect`) cuts the steps too, the band kept itself and no other quintic through its ends (`at_middle`).

use super::Trajectory;
use super::forces::{Eval, forces, said};
use super::linalg::{Lu, exp_phi};
use super::stepping::jacobian_at;
use super::trajectory::quintic;
use super::types::{Grip, Layout};
use crate::model::Model;

#[derive(Clone)]
struct Group {
    members: Vec<(usize, f64)>,
    s: Vec<f64>,
    a: Vec<f64>,
    g: Vec<f64>,
    /// Whether its members' masses force it. One that none forces is half of what the order of speeds turning back
    /// at one moment changes of its members' sensitivities (`turn`): it moves on as they do, by the motion alone.
    forced: bool,
}

pub(super) struct Sensitivity {
    groups: Vec<Group>,
    jac: Vec<Vec<f64>>,
}

/// The moments of a step, as shares of it, its masses' forcing is read at between its ends: its middle, and to
/// either side Gauss's two points, 1 / (2 sqrt 3) from it.
const BETWEEN: [f64; 3] = [0.5 - 0.288_675_134_594_812_9, 0.5, 0.5 + 0.288_675_134_594_812_9];

/// The masses' sensitivities over a step.
pub(super) struct Step {
    /// At the step's end.
    pub(super) next: Sensitivity,
    pub(super) pieces: Pieces,
    /// The band at the step's end: each stepped component's place, then each one's speed.
    pub(super) band: Vec<f64>,
    /// How far from it the forcing at the step's ends and middle alone would leave the band.
    pub(super) off: Vec<f64>,
    /// The band of each stepped component's acceleration at the step's middle, by the equation there: what the
    /// state's rate of change makes of the sensitivity the quintic through the step's ends gives there, and the
    /// forcing read there.
    pub(super) middle: Vec<f64>,
    /// How far that quintic's own acceleration there is from that.
    pub(super) defect: Vec<f64>,
}

pub(super) type Pieces = Vec<(f64, Vec<[f64; 6]>)>;

/// What a mass source at the far side of its bounds changes of what is left of the rows' drives (1e6 of it), `here`
/// and the `ways` power passes the couplings with none moved, `left` the same with the source a share of the way
/// there. The change is read on the ways power passes the couplings here, as the inertia that solves it is: the whole
/// way to the far side may cross to others (a nut unloading under the heavier body), and the change over a crossing
/// is the slope of neither side. So each share is tried toward the far side, then away from it, then nearer, until
/// the ways keep: a load a little to one side of its change of sign is crossed by every share one way and by none the
/// other, and the slope there is the one read on its own side (only shares toward the far side were
/// tried, and a load 1e-9 short of zero, with a slope of its own, was refused). None where no share keeps the ways,
/// down to 1e-6 of the bounds: nearer, the difference is the efforts' rounding.
///
/// A share that finds no forces at all (a one-way line the mass moved that far would have push) is no more a slope
/// than one that crosses: the shares after it are still tried (a line pulling by 1 + 2 mu refused the
/// whole way away from the far side, and the share an eighth of the way toward it, on the load's own side, was never
/// asked). Where none finds forces, the first refusal is the answer.
pub(super) fn change(here: &[f64], ways: &[bool], left: &mut dyn FnMut(f64) -> Result<(Vec<f64>, Vec<bool>), String>) -> Result<Option<Vec<f64>>, String> {
    let (mut share, mut refused, mut found) = (1.0, None, false);
    while share >= 1e-6 {
        for by in [share, -share] {
            match left(by) {
                Ok((far, there)) if there == ways => return Ok(Some(far.iter().zip(here).map(|(far, here)| 1e6 * (far - here) / by).collect())),
                Ok(_) => found = true,
                Err(why) => {
                    refused.get_or_insert(why);
                }
            }
        }
        share *= 0.125;
    }
    match refused {
        Some(why) if !found => Err(why),
        _ => Ok(None),
    }
}

/// The accelerations each mass source alone, at the far side of its bounds, adds at this state. Through a coupling's
/// loss a body's change asks of the coordinates what the loss makes of it (a lifted load's 1 / E of it, a rotor's
/// its own), so where a loss turns the efforts each source that changes any is read through the couplings, and
/// the accelerations are those the inertia the losses leave gives (`Eval::left`), not the generalized inertia's.
fn forcing(model: &Model, lay: &Layout, grip: &[Grip], t: f64, y: &[f64], ev: &Eval) -> Result<Vec<Vec<f64>>, String> {
    let (ns, n, nq) = (lay.ns, lay.n(), model.coords.len());
    let sim: Vec<[f64; 3]> = (0..ns).map(|i| [y[i], y[n + i], ev.acc[i]]).collect();
    let mut released = vec![[0.0; 3]; lay.nr];
    for (j, &w) in lay.w.iter().enumerate() {
        released[w] = [y[ns + j], y[n + ns + j], ev.acc[ns + j]];
    }
    let rows: Vec<usize> = model.simulated.iter().map(|s| s.0).chain(lay.w.iter().map(|&w| nq + w)).collect();
    let sources = model.mass_sources(t, &model.beside(t, &sim)?, &released)?;
    let left = |moved: Option<(usize, f64)>| super::forces::left(model, lay, grip, t, &y[..n], &y[n..], &ev.acc, moved).map_err(|f| said(model, t, &y[n..], f));
    let (mut lu, mut base) = (None, None);
    sources
        .iter()
        .enumerate()
        .map(|(j, source)| {
            let d = &source.needs;
            // Read through the couplings where a loss turns the efforts, whatever changes its body's force or moment:
            // one that asks nothing more of any coordinate (a payload two screws move by equal and opposite travel)
            // still changes what the couplings carry, and so what they lose. One whose body reaches no coupling that
            // moves a simulated coordinate (`Model::source_couples`) changes no loss along them: what it asks of the
            // rows is what it changes of them, and it is not moved through the couplings to read that, where a
            // coupling it does reach may find no tension.
            let lossy = ev.left.is_some() && (source.loads || d.iter().any(|x| *x != 0.0)) && model.source_couples(j);
            if lossy && base.is_none() {
                base = Some(left(None)?);
            }
            // One with no bounds is not measured along whatever it moves with, and through the couplings' losses
            // wherever what its body asks of what carries it reaches a stepped row. That it asks
            // something of what carries it does not say it does: a body of any weight on a mechanism beside this
            // one loads nothing of it (a payload standing by, not measured, left a lift's band unknown).
            // So it is moved, by its own size, and asked whether anything of the stepped rows changes.
            let bounded = source.known && d.iter().all(|x| x.is_finite());
            let mut unmeasured = rows.iter().any(|&k| !d[k].is_finite());
            if lossy && !bounded && !unmeasured {
                unmeasured = left(Some((j, 1.0)))?.reaches(base.as_ref().expect("read"));
                if !unmeasured {
                    return Ok(vec![0.0; n]);
                }
            }
            if unmeasured {
                return Err("a moment of a body the simulation moves is not measured".to_string());
            }
            let mut r: Vec<f64> = if lossy {
                let here = base.as_ref().expect("read");
                let mut moved = |by: f64| left(Some((j, by))).map(|far| (far.r, far.ways));
                change(&here.r, &here.ways, &mut moved)?.ok_or_else(|| {
                    format!(
                        "a coupling's load changes sign at t = {t} with the least change of a measured moment either way (power passes it neither way there): how the masses move the motion is not first order"
                    )
                })?
            } else {
                rows.iter().map(|&k| -1e6 * d[k]).collect()
            };
            // A held coordinate's row is its friction's to carry, whatever the masses.
            (0..ns).filter(|&a| grip[a] == Grip::Held).for_each(|a| r[a] = 0.0);
            if r.iter().any(|x| !x.is_finite()) {
                return Err("a moment of a body the simulation moves is not measured".to_string());
            }
            if r.iter().all(|x| *x == 0.0) {
                return Ok(r);
            }
            // The change is by the inertia the losses leave on the ways power passes the couplings here. Where a
            // load is zero here there is no one such inertia: the mass moved one way takes the motion to one side
            // of the load's change of sign and the other way to the other, each by its own side's (the
            // change at these accelerations left the nut carrying nothing, and one side's inertia was taken for
            // both, seven times the other's).
            if ev.edge {
                return Err(format!(
                    "a coupling's load changes sign at t = {t} (power passes it neither way there), and a measured moment moves the motion one way to one side of that and another to the other: how the masses move the motion is not first order"
                ));
            }
            if lu.is_none() {
                lu = Some(ev.gives().ok_or("the stepped components' generalized inertia is singular there")?);
            }
            Ok(lu.as_ref().expect("factored").solve(&r))
        })
        .collect()
}

/// The band kept over a step (`each`, each stepped component's place over the step of length `h`) at the step's
/// middle, against the equation it stands for there: each component's acceleration as the rule's rate of change
/// `mean` makes it of the sensitivity and rate the kept band gives there and the forcing there `g`, and the kept
/// band's own acceleration there. The band asked is the one kept, whose ends' accelerations are each end's own: a
/// quintic through the ends with their accelerations by the rule's rate of change is another, which the band kept
/// need not be near (with the rate of change -1 at a step's start and 1 at its end, the mean 0, that
/// quintic was the equation's at the middle to the bit while the one kept was off it by a quarter).
pub(super) fn at_middle(each: &[[f64; 6]], mean: &[Vec<f64>], g: &[f64], h: f64) -> Vec<(f64, f64)> {
    let kept = |d: usize| each.iter().map(move |m| Trajectory::derived(m, h, d).iter().rev().fold(0.0, |y, c| 0.5 * y + c));
    let given: Vec<f64> = times(mean, &kept(0).chain(kept(1)).collect::<Vec<_>>()).iter().zip(g).map(|(a, b)| a + b).collect();
    given.into_iter().zip(kept(2)).collect()
}

fn times(m: &[Vec<f64>], x: &[f64]) -> Vec<f64> {
    m.iter().map(|row| row.iter().zip(x).map(|(a, b)| a * b).sum()).collect()
}

fn share(key: &[f64], lead: &[f64], n: usize) -> Option<f64> {
    let (kk, kl) = (key.iter().zip(lead).map(|(a, b)| a * b).sum::<f64>(), lead.iter().map(|b| b * b).sum::<f64>());
    let c = if kl > 0.0 { kk / kl } else { 1.0 };
    key.chunks(n)
        .zip(lead.chunks(n))
        .all(|(ka, la)| {
            let most = ka.iter().zip(la).map(|(a, b)| a.abs().max((c * b).abs())).fold(0.0, f64::max);
            ka.iter().zip(la).all(|(a, b)| (a - c * b).abs() <= 1e-9 * (a.abs() + (c * b).abs()) + 1e-12 * most)
        })
        .then_some(c)
}

fn gather(keys: &[(usize, Vec<f64>)], n: usize) -> Vec<Vec<(usize, f64)>> {
    let mut groups: Vec<(usize, Vec<(usize, f64)>)> = Vec::new();
    for (k, (j, key)) in keys.iter().enumerate() {
        match groups.iter_mut().find_map(|(lead, members)| share(key, &keys[*lead].1, n).map(|c| (members, c))) {
            Some((members, c)) => members.push((*j, c)),
            None => groups.push((k, vec![(*j, 1.0)])),
        }
    }
    groups.into_iter().map(|(_, m)| m).collect()
}

/// Groups alike in all they carry become one. One the masses force and one they do not stay apart: alike now, they
/// part as soon as the forcing is not zero.
fn merged(groups: Vec<Group>, n: usize) -> Vec<Group> {
    let (forced, free): (Vec<Group>, Vec<Group>) = groups.into_iter().partition(|gr| gr.forced);
    [forced, free]
        .into_iter()
        .flat_map(|groups| {
            let keys: Vec<(usize, Vec<f64>)> = groups.iter().enumerate().map(|(k, gr)| (k, gr.s.iter().chain(&gr.a).chain(&gr.g).copied().collect())).collect();
            let mut slots: Vec<Option<Group>> = groups.into_iter().map(Some).collect();
            gather(&keys, n)
                .into_iter()
                .map(|same| {
                    let mut lead = slots[same[0].0].take().expect("a group");
                    for &(k, c) in &same[1..] {
                        lead.members.extend(slots[k].take().expect("a group").members.into_iter().map(|(j, x)| (j, c * x)));
                    }
                    lead
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A group by what each member's own forcing `g` is now: those it is the leader's (by their shares) stay, and the
/// others part, alike ones together, each new group with its share of what the group carries. None is left another's
/// forcing: the caller gives each group its own leader's.
fn parted(gr: Group, g: &[Vec<f64>], n: usize) -> Vec<Group> {
    if !gr.forced {
        return vec![gr];
    }
    let lead = &g[gr.members[0].0];
    let (stay, part): (Vec<(usize, f64)>, Vec<(usize, f64)>) =
        gr.members.iter().partition(|&&(j, c)| share(&g[j], &lead.iter().map(|x| c * x).collect::<Vec<_>>(), n).is_some_and(|x| (x - 1.0).abs() <= 1e-9));
    // Alike in what each carries from the group (its share of all of it: where the group has moved nothing yet, of
    // what forced it) and in what forces it now.
    let keys: Vec<(usize, Vec<f64>)> = part.iter().map(|&(j, c)| (j, gr.s.iter().chain(&gr.a).chain(&gr.g).map(|x| c * x).chain(g[j].iter().copied()).collect())).collect();
    let mut groups = Vec::new();
    for members in gather(&keys, n) {
        let c = part.iter().find(|m| m.0 == members[0].0).expect("a member parting").1;
        let at = |v: &[f64]| v.iter().map(|x| c * x).collect::<Vec<f64>>();
        groups.push(Group { members, s: at(&gr.s), a: at(&gr.a), g: at(&gr.g), forced: true });
    }
    if !stay.is_empty() {
        groups.push(Group { members: stay, ..gr });
    }
    groups
}

/// A sensitivity `s` across a moment the speeds of `stops` turn back at, the motion before it stepped (the saltation
/// of Aizerman and Gantmakher). A mass moved makes each turn sooner or later by its speed's sensitivity over its
/// acceleration, and for that long the motion takes the accelerations before in place of those after. Where several
/// turn at the moment, the mass moved one way (`sign`) parts them in time: the soonest turns first, the rest move on
/// under the accelerations with it at rest (`regime`, by which have turned), and so on. A coordinate let go changes
/// none: its acceleration starts from the zero it was held at.
///
/// Each turn is sooner by its own speed's sensitivity over its own acceleration, as both stand when its turn comes:
/// one the mass does not move the speed of turns at the moment itself, whenever those before it turned. Only one
/// left with neither (its speed unmoved and no acceleration: at rest from the turn before) turns with that turn.
fn across(s: &[f64], sign: f64, stops: &[usize], regime: &mut dyn FnMut(&[usize]) -> Result<Vec<f64>, String>, n: usize, t: f64) -> Result<Vec<f64>, String> {
    let (mut s, mut turned, mut rest, mut last) = (s.to_vec(), Vec::new(), stops.to_vec(), None);
    rest.sort_unstable();
    let mut acc = regime(&turned)?;
    while !rest.is_empty() {
        let mut sooner = Vec::with_capacity(rest.len());
        for &i in &rest {
            sooner.push(if acc[i] != 0.0 {
                // 0, not -0, where the mass does not move its speed: the turns are put in order by these.
                -s[n + i] / acc[i] + 0.0
            } else if s[n + i] == 0.0 {
                last.unwrap_or(0.0)
            } else {
                return Err(format!("a coordinate's speed turns back at t = {t} with no acceleration: how the masses move that moment is not first order"));
            });
        }
        let first = (0..rest.len()).min_by(|&a, &b| (sign * sooner[a]).total_cmp(&(sign * sooner[b]))).expect("a turn");
        // One that would have turned before the last did, under the accelerations the last's turn left, does not slow
        // to its turn under them: it has no moment to turn at.
        if last.is_some_and(|last: f64| sign * sooner[first] < sign * last - 1e-9 * (sooner[first].abs() + last.abs())) {
            return Err(format!("speeds turn back together at t = {t}, and one's turn leaves another none: how the masses move that moment is not first order"));
        }
        last = Some(sooner[first]);
        turned.push(rest.remove(first));
        turned.sort_unstable();
        let after = regime(&turned)?;
        for k in 0..n {
            s[n + k] += (acc[k] - after[k]) * sooner[first];
        }
        acc = after;
    }
    Ok(s)
}

/// One sensitivity for a mass moved either way, where the two ways leave different ones (the order of speeds turning
/// back at one moment): their mean, and half their difference where there is one. The larger of |m + d| and |m - d|
/// is |m| + |d|, so a band summing the sizes of both is the larger of the two ways' from there on.
fn either(one: Vec<f64>, other: Vec<f64>) -> (Vec<f64>, Option<Vec<f64>>) {
    let most = one.iter().chain(&other).fold(0.0f64, |m, x| m.max(x.abs()));
    if !one.iter().zip(&other).any(|(a, b)| (a - b).abs() > 1e-9 * most) {
        return (one, None);
    }
    (one.iter().zip(&other).map(|(a, b)| 0.5 * (a + b)).collect(), Some(one.iter().zip(&other).map(|(a, b)| 0.5 * (a - b)).collect()))
}

impl Sensitivity {
    pub(super) fn start(model: &Model, lay: &Layout, grip: &[Grip], t: f64, y: &[f64], ev: &Eval, still: &[[f64; 3]]) -> Result<Option<Sensitivity>, String> {
        let (ns, n, nq) = (lay.ns, lay.n(), model.coords.len());
        let mut leant = vec![[0.0; 3]; lay.nr];
        lay.w.iter().zip(&y[ns..n]).for_each(|(&w, &d)| leant[w][0] = d);
        let at_rest = model.mass_sources(t, still, &leant)?;
        if at_rest.is_empty() {
            return Ok(None);
        }
        let lu = (!lay.w.is_empty())
            .then(|| Lu::of(if lay.falls.is_some() { ev.keff.clone() } else { ev.held(ns) }).ok_or("the springs' stiffness is singular at the start"))
            .transpose()?;
        let mut s = Vec::with_capacity(at_rest.len());
        for source in &at_rest {
            let mut sj = vec![0.0; 2 * n];
            if let Some(lu) = &lu {
                let moved = lu.solve(&lay.w.iter().map(|&w| -source.needs[nq + w]).collect::<Vec<_>>());
                if moved.iter().any(|x| !x.is_finite()) {
                    return Err("a moment of a body the springs move is not measured".into());
                }
                sj[ns..n].copy_from_slice(&moved);
            }
            s.push(sj);
        }
        let jac = jacobian_at(model, lay, grip, t, y, ev, &mut 0)?;
        let g = forcing(model, lay, grip, t, y, ev)?;
        let keys: Vec<(usize, Vec<f64>)> = s.iter().zip(&g).enumerate().map(|(j, (s, g))| (j, s.iter().chain(g).copied().collect())).collect();
        let groups = gather(&keys, n)
            .into_iter()
            .map(|members| {
                let lead = members[0].0;
                let a = times(&jac[n..], &s[lead]).iter().zip(&g[lead]).map(|(x, y)| x + y).collect();
                Group { members, s: s[lead].clone(), a, g: g[lead].clone(), forced: true }
            })
            .collect();
        Ok(Some(Sensitivity { groups: merged(groups, n), jac }))
    }

    /// Over the step of length `h` from `t0` to the state `y` (`ev` there), the motion between them `motion` (each
    /// stepped component's place over the step, as the trajectory reads it).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step(&self, model: &Model, lay: &Layout, grip: &[Grip], (t0, h): (f64, f64), motion: &[[f64; 6]], y: &[f64], ev: &Eval) -> Result<Step, String> {
        let (n, t) = (lay.n(), t0 + h);
        let jac = jacobian_at(model, lay, grip, t, y, ev, &mut 0)?;
        let g = forcing(model, lay, grip, t, y, ev)?;
        // The forcing between the step's ends, on the motion there.
        let mut between = Vec::with_capacity(BETWEEN.len());
        for x in BETWEEN {
            let place = motion.iter().map(|m| m.iter().rev().fold(0.0, |y, c| x * y + c));
            let speed = motion.iter().map(|m| (1..6).rev().fold(0.0, |y, k| x * y + k as f64 * m[k]) / h);
            let (at, state): (f64, Vec<f64>) = (t0 + x * h, place.chain(speed).collect());
            let there = forces(model, lay, grip, at, &state[..n], &state[n..], &ev.acc).map_err(|f| said(model, at, &state[n..], f))?;
            between.push(forcing(model, lay, grip, at, &state, &there)?);
        }
        let none = vec![0.0; n];
        // Members of one group are forced alike between the step's ends as at its end.
        let all: Vec<Vec<f64>> = (0..g.len()).map(|j| between.iter().flat_map(|b| &b[j]).chain(&g[j]).copied().collect()).collect();
        let mut groups: Vec<Group> = self.groups.iter().cloned().flat_map(|gr| parted(gr, &all, n)).collect();
        let x: Vec<Vec<f64>> = jac.iter().zip(&self.jac).map(|(r1, r0)| r1.iter().zip(r0).map(|(a, b)| 0.5 * h * (a + b)).collect()).collect();
        let [e, phi, phi2, phi3, phi4, phi5] = exp_phi(&x);
        // The accelerations' rate of change by the state as the rule has it over the step: the mean of its ends'.
        let mean: Vec<Vec<f64>> = x[n..].iter().map(|row| row.iter().map(|v| v / h).collect()).collect();
        // What a forcing of 1, x, x^2, x^3 and x^4 over the step leaves at its end.
        let by = [(phi, h), (phi2, h), (phi3, 2.0 * h), (phi4, 6.0 * h), (phi5, 24.0 * h)]
            .map(|(phi, by)| phi.iter().map(|row| row[n..].iter().map(|v| by * v).collect()).collect::<Vec<Vec<f64>>>());
        // The quartic through the forcing at the between moments and the end, from that at the start.
        let moments = [BETWEEN[0], BETWEEN[1], BETWEEN[2], 1.0];
        let through = Lu::of(moments.iter().map(|x| (1..=4).map(|k| x.powi(k)).collect()).collect()).expect("four moments apart");
        let (mut pieces, mut band, mut off) = (Pieces::with_capacity(groups.len()), vec![0.0; 2 * n], vec![0.0; 2 * n]);
        let (mut middle, mut defect) = (vec![0.0; n], vec![0.0; n]);
        for gr in &mut groups {
            let lead = gr.members[0].0;
            let (gb, g1): ([&Vec<f64>; 3], &Vec<f64>) = if gr.forced { ([&between[0][lead], &between[1][lead], &between[2][lead]], &g[lead]) } else { ([&none; 3], &none) };
            let mut quartic = vec![vec![0.0; n]; 4];
            for i in 0..n {
                let c = through.solve(&[gb[0][i] - gr.g[i], gb[1][i] - gr.g[i], gb[2][i] - gr.g[i], g1[i] - gr.g[i]]);
                (0..4).for_each(|k| quartic[k][i] = c[k]);
            }
            // The parabola through the forcing at the start, the middle and the end.
            let parabola: [Vec<f64>; 2] =
                [(0..n).map(|i| -3.0 * gr.g[i] + 4.0 * gb[1][i] - g1[i]).collect(), (0..n).map(|i| 2.0 * gr.g[i] - 4.0 * gb[1][i] + 2.0 * g1[i]).collect()];
            let forced = |c: &[Vec<f64>]| -> Vec<f64> {
                let mut sum = times(&by[0], &gr.g);
                for (k, c) in c.iter().enumerate() {
                    sum.iter_mut().zip(times(&by[k + 1], c)).for_each(|(s, x)| *s += x);
                }
                sum
            };
            let (fine, coarse) = (forced(&quartic), forced(&parabola));
            let mut s1: Vec<f64> = times(&e, &gr.s).into_iter().zip(&fine).map(|(a, b)| a + b).collect();
            let mut apart: Vec<f64> = fine.iter().zip(&coarse).map(|(a, b)| (a - b).abs()).collect();
            // A held coordinate's place moves with the masses as it did when it stopped, to the bit, and its speed not at all.
            for &(i, _) in &ev.watch {
                (s1[i], s1[n + i]) = (gr.s[i], 0.0);
                (apart[i], apart[n + i]) = (0.0, 0.0);
            }
            let a1: Vec<f64> = times(&jac[n..], &s1).iter().zip(g1).map(|(a, b)| a + b).collect();
            if s1.iter().chain(&a1).any(|x| !x.is_finite()) {
                return Err(format!("the motion's sensitivity to the masses is not finite at t = {t}"));
            }
            let each: Vec<[f64; 6]> = (0..n).map(|i| quintic([gr.s[i], gr.s[n + i], gr.a[i]], [s1[i], s1[n + i], a1[i]], s1[i] - gr.s[i], h)).collect();
            let size: f64 = gr.members.iter().map(|m| m.1.abs()).sum();
            for i in 0..2 * n {
                band[i] += size * s1[i].abs();
                off[i] += size * apart[i];
            }
            for (i, (given, own)) in at_middle(&each, &mean, gb[1], h).into_iter().enumerate() {
                middle[i] += size * given.abs();
                defect[i] += size * (own - given).abs();
            }
            pieces.push((size, each));
            (gr.s, gr.a, gr.g) = (s1, a1, g1.clone());
        }
        Ok(Step { next: Sensitivity { groups: merged(groups, n), jac }, pieces, band, off, middle, defect })
    }

    /// Across a moment the grips change, the motion before it stepped: each group's sensitivity across the speeds
    /// turning back there (`across`), then each member under its own forcing after it (a group alike before, a held
    /// lift's rotor and load, need not be after).
    ///
    /// Where several speeds turn at the moment and one's turn changes another's acceleration, a mass moved one way
    /// turns them in one order and the other way in the other, and the motion after is not one slope in that mass but
    /// two. The group then carries their mean, and a group the masses do not force carries half their difference:
    /// the band, which sums the groups' sizes, is the larger of the two from there on (|m + d| or |m - d|, whichever
    /// is more, is |m| + |d|), whichever coordinate is written first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn turn(
        &mut self,
        model: &Model,
        lay: &Layout,
        grip: &[Grip],
        t: f64,
        y: &[f64],
        ev: &Eval,
        stops: &[usize],
        regime: &mut dyn FnMut(&[usize]) -> Result<Vec<f64>, String>,
    ) -> Result<(), String> {
        let n = lay.n();
        let jac = jacobian_at(model, lay, grip, t, y, ev, &mut 0)?;
        let g = forcing(model, lay, grip, t, y, ev)?;
        let mut groups = Vec::new();
        for mut gr in std::mem::take(&mut self.groups) {
            let one = across(&gr.s, 1.0, stops, regime, n, t)?;
            let other = if stops.len() > 1 { across(&gr.s, -1.0, stops, regime, n, t)? } else { one.clone() };
            let (mean, swing) = either(one, other);
            gr.s = mean;
            let free = swing.map(|s| Group { members: gr.members.clone(), s, a: vec![0.0; n], g: vec![0.0; n], forced: false });
            for mut gr in parted(gr, &g, n).into_iter().chain(free) {
                for &(i, _) in &ev.watch {
                    gr.s[n + i] = 0.0;
                }
                gr.g = if gr.forced { g[gr.members[0].0].clone() } else { vec![0.0; n] };
                gr.a = times(&jac[n..], &gr.s).iter().zip(&gr.g).map(|(a, b)| a + b).collect();
                if gr.s.iter().chain(&gr.a).any(|x| !x.is_finite()) {
                    return Err(format!("the motion's sensitivity to the masses is not finite at t = {t}"));
                }
                groups.push(gr);
            }
        }
        (self.groups, self.jac) = (merged(groups, n), jac);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{across, either};

    /// Coordinates 0 and 1 of three turn back at one moment, 2 moves on; each one's turn changes the other's
    /// acceleration (given here by which have turned), so which turns first changes what the moment leaves.
    #[test]
    fn speeds_turning_back_at_one_moment_take_the_order_the_mass_moved_gives_them() {
        let n = 3;
        let coupled = |turned: &[usize]| -> Result<Vec<f64>, String> {
            Ok(match turned {
                [] => vec![-2.0, -4.0, 1.0],
                [0] => vec![0.0, -1.0, 3.0],
                [1] => vec![-3.0, 0.0, 0.5],
                _ => vec![0.0; 3],
            })
        };
        let s = [0.1, 0.2, 0.3, 1.0, 1.0, 0.0];
        let near = |got: &[f64], want: [f64; 6]| assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-12), "{got:?} against {want:?}");
        // The mass moved up: 1 turns 0.25 sooner per unit, then 0 under the accelerations that leaves, 1.25 / 3 sooner.
        // Moved down, 0 turns first (0.5 later), then 1. Whichever is written first.
        for stops in [[0, 1], [1, 0]] {
            let one = across(&s, 1.0, &stops, &mut { coupled }, n, 0.0).unwrap();
            near(&one, [0.1, 0.2, 0.3, 0.0, 0.0, 1.0 / 3.0]);
            let other = across(&s, -1.0, &stops, &mut { coupled }, n, 0.0).unwrap();
            near(&other, [0.1, 0.2, 0.3, 0.0, 0.0, -2.5]);
            // The band of the two together is the larger way's, 2.5, not the 1 / 3 of the order they are written in.
            let (mean, swing) = either(one, other);
            let swing = swing.expect("the two ways differ");
            assert!((mean[5].abs() + swing[5].abs() - 2.5).abs() < 1e-12, "{mean:?} {swing:?}");
            assert!((0..5).all(|k| swing[k].abs() < 1e-12), "{swing:?}");
        }
        // Each one's turn leaving the other's acceleration alone: either order leaves the same, and one sensitivity.
        let apart = |turned: &[usize]| -> Result<Vec<f64>, String> {
            let (a, b) = (if turned.contains(&0) { 0.0 } else { -2.0 }, if turned.contains(&1) { 0.0 } else { -4.0 });
            Ok(vec![a, b, 1.0 - 0.5 * a - 0.25 * b])
        };
        let (one, other) = (across(&s, 1.0, &[0, 1], &mut { apart }, n, 0.0).unwrap(), across(&s, -1.0, &[0, 1], &mut { apart }, n, 0.0).unwrap());
        near(&one, [0.1, 0.2, 0.3, 0.0, 0.0, 0.75]);
        assert!(either(one, other).1.is_none());
        // One turn alone is the saltation of one event: sooner by its speed's sensitivity over its acceleration.
        near(&across(&s, 1.0, &[0], &mut { coupled }, n, 0.0).unwrap(), [0.1, 0.2, 0.3, 0.0, 1.0 - 1.5, 0.0 - 1.0]);
        // A turn with no acceleration, or one another's turn leaves speeding up again, is no first-order moment.
        let still = |_: &[usize]| -> Result<Vec<f64>, String> { Ok(vec![0.0; 3]) };
        assert!(across(&s, 1.0, &[0], &mut { still }, n, 0.0).unwrap_err().contains("no acceleration"));
        let on = |turned: &[usize]| -> Result<Vec<f64>, String> { Ok(if turned.is_empty() { vec![-2.0, -4.0, 0.0] } else { vec![1.0, 1.0, 0.0] }) };
        assert!(across(&s, 1.0, &[0, 1], &mut { on }, n, 0.0).unwrap_err().contains("leaves another none"));
    }

    /// The mass moves the speed of coordinate 0 alone, and 1 slows whether or not 0 has turned: 1
    /// turns at the moment itself, not when 0 does. Moved one way 0 turns a unit sooner and for that long 2 is left
    /// the acceleration 0's turn gives it; moved the other 1 turns first and 0's turn then changes nothing of 2.
    #[test]
    fn a_turn_the_mass_does_not_move_the_speed_of_is_at_the_moment_itself() {
        let n = 3;
        let regime = |turned: &[usize]| -> Result<Vec<f64>, String> {
            Ok(match turned {
                [] => vec![-1.0, -1.0, 0.0],
                [0] => vec![0.0, -1.0, 1.0],
                [1] => vec![-1.0, 0.0, 0.0],
                _ => vec![0.0; 3],
            })
        };
        let s = [0.0, 0.0, 0.0, -1.0, 0.0, 0.0];
        for stops in [[0, 1], [1, 0]] {
            let one = across(&s, 1.0, &stops, &mut { regime }, n, 0.0).unwrap();
            assert_eq!(one[3..], [0.0, 0.0, 1.0], "0 a unit sooner, then 1 at the moment: {one:?}");
            let other = across(&s, -1.0, &stops, &mut { regime }, n, 0.0).unwrap();
            assert_eq!(other[3..], [0.0, 0.0, 0.0], "1 at the moment, then 0 a unit later: {other:?}");
            let (mean, swing) = either(one, other);
            let swing = swing.expect("the two ways differ");
            assert_eq!(mean[5].abs() + swing[5].abs(), 1.0, "the third coordinate's band: {mean:?} {swing:?}");
        }
        // One with no acceleration either, its speed unmoved, has no moment of its own: it is at rest as the turn
        // before it leaves it, and turns with that turn, so 2 is never left what 0's turn alone would give it.
        let rests = |turned: &[usize]| -> Result<Vec<f64>, String> {
            Ok(match turned {
                [] | [1] => vec![-1.0, 0.0, 0.0],
                [0] => vec![0.0, 0.0, 1.0],
                _ => vec![0.0; 3],
            })
        };
        assert_eq!(across(&s, 1.0, &[0, 1], &mut { rests }, n, 0.0).unwrap()[3..], [0.0, 0.0, 0.0]);
    }
}
