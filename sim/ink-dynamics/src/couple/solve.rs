use super::basis::Least;
#[cfg(test)]
use super::blocks::{CompMovePrep, tension_move_prepped_into};
use super::{Balance, Basis, Line, TERM};
use crate::exact::Exact;
use crate::model::times_up;
use ink_core::interval::add_up;

#[cfg(test)]
pub(crate) fn tensions(basis: &Basis, eqs: &[Balance], lines: &[Line], line: &dyn Fn(usize) -> String) -> Result<(Vec<f64>, Vec<Option<usize>>, Vec<f64>), String> {
    tensions_in(basis, eqs, lines, line, &mut false)
}

/// Whether tightening alike every one-way line the balances leave free (`loose`) moves none of them (each balance's
/// coefficients of those cancel, as a mesh's two flanks or a belt's two spans do about every axis), links held: then tensions
/// meeting the balances can be lifted until every one of them pulls, however lines in parallel share them. Cords in parallel
/// asked to push have no such lift.
fn pull_together(eqs: &[Balance], lines: &[Line], loose: &dyn Fn(usize) -> bool) -> bool {
    let one_way = || (0..lines.len()).filter(|&l| !lines[l].link && loose(l));
    one_way().next().is_some()
        && eqs.iter().all(|e| {
            let (sum, size, most) = one_way().fold((0.0, 0.0, 0.0f64), |(s, z, m), l| (s + e.row[l], z + e.row[l].abs(), m.max(e.row[l].abs())));
            let least = one_way().map(|l| e.row[l].abs()).filter(|&a| a > 64.0 * f64::EPSILON * most).fold(size, f64::min);
            sum.abs() <= crate::model::ROUNDING * least
        })
}

/// `tensions`, and in `shared` whether the only reason none are found is how lines in parallel share a tension every
/// one-way line can take (`pull_together`), or how drives joined to nothing but one another do: every other check has passed,
/// and what the train carries is found all the same.
/// Where `basis.has_spill()`, each free set's sub-millionth shares on the other sets' lines (`Basis::spill`) are always
/// installed with it (a property of the balance matrix alone, never of the current loads), and the pretension conditions
/// are verified after the rounds settle.
pub(super) fn tensions_in(
    basis: &Basis,
    eqs: &[Balance],
    lines: &[Line],
    line: &dyn Fn(usize) -> String,
    shared: &mut bool,
) -> Result<(Vec<f64>, Vec<Option<usize>>, Vec<f64>), String> {
    let n = lines.len();
    if let Some(e) = eqs.iter().find(|e| !e.need.is_finite() || !e.noise.is_finite() || !e.row.iter().all(|x| x.is_finite())) {
        return Err(format!("the balance of {} along its motion is not a finite number, so it fixes no coupling's tension", e.joint));
    }
    if let Some(l) = lines.iter().position(|l| l.t0.is_none()) {
        return Err(format!("{} has unknown installed pretension: give the installed force per span to find its tensions", line(l)));
    }
    if let Some(l) = (0..n).find(|&l| !(lines[l].installed().is_finite() && lines[l].length >= 0.0 && lines[l].length.is_finite())) {
        return Err(format!("the pretension or the length of {} is not a finite number (a length at least 0), so no tension is found for it", line(l)));
    }
    if let Some(l) = (0..n).find(|&l| eqs.iter().all(|e| e.row[l] == 0.0)) {
        // Lines between driven joints alone: whatever they pull, those drives' efforts take it up.
        *shared = eqs.iter().all(|e| e.row.iter().all(|x| *x == 0.0));
        return Err(format!(
            "nothing fixes the force of {}: no part it acts on rides a passive joint (one with no effort-limits), whose balance along its motion \
             would give it",
            line(l)
        ));
    }
    let need: Vec<f64> = eqs.iter().map(|e| e.need).collect();
    let b = basis.scaled(&need);
    if let Some(e) = (0..eqs.len()).find(|&e| !b[e].is_finite()) {
        return Err(format!("the balance of {} along its motion, over its lines' coefficients, is not a finite number, so it fixes no coupling's tension", eqs[e].joint));
    }
    if let Some((_, why)) = undetermined(basis, lines, line) {
        return Err(why);
    }
    // A one-way line's push is refused past its terms' own reading (`pull`), however loosely its balances fix it: their
    // rounding widens what its tension is read to, and forgives no push.
    let Least { mut x, mut rounding, mut pull } = basis.least(&b);
    let noise = |e: usize| basis.over(e, eqs[e].noise);
    if let Some((e, by)) = basis.unmet(&b, &noise, &x) {
        return Err(format!(
            "the balance of {} along its motion is not met by the couplings acting on what it carries (off by {by:.6}): something no coupling \
             declares drives it (a part rigidly driving it: place it on its driver's frame, or relate the two)",
            eqs[e].joint
        ));
    }
    let modes = &basis.modes;
    let names = |ls: &[(usize, f64)]| ls.iter().map(|&(l, _)| line(l)).collect::<Vec<_>>().join(", ");
    if modes.len() != basis.free {
        *shared = pull_together(eqs, lines, &|l| basis.is_loose(l)) && (0..n).all(|l| lines[l].link || basis.is_loose(l) || x[l] >= -pull[l]);
        let all: Vec<String> = modes.iter().map(|ls| names(ls)).collect();
        return Err(format!(
            "the parts' balances leave the couplings' tensions undetermined beyond each one's pretension ({} free, in {} sets: {}): couplings in \
             parallel (two belts between one pair of shafts) share by their stiffness, and two actuators driving one coupled train as their \
             control does, neither of which the model gives (pass (share WEIGHT) on parallel couplings to declare their load split)",
            basis.free,
            modes.len(),
            all.join("; ")
        ));
    }
    let has_spill = basis.has_spill();
    let mut mode = vec![None; n];
    for (k, ls) in modes.iter().enumerate() {
        let sign = ls[0].1.signum();
        if ls.iter().any(|&(_, c)| c.signum() != sign) {
            return Err(format!("a tension the balances leave free would pull some of {} and push the others, so no pretension sets it", names(ls)));
        }
        let held = ls.iter().filter(|&&(l, _)| lines[l].held).count();
        if held != 0 && held != ls.len() {
            return Err(format!("{} tighten together, and some are held by a tensioner and some locked: state one for the belt", names(ls)));
        }
        ls.iter().for_each(|&(l, _)| mode[l] = Some(k));
    }
    // Each set lifted in turn by what its pretension asks of its own lines; where `has_spill`, its free direction is
    // installed on the other sets' lines too, which moves their lines and so their lifts across rounds until settled.
    let rounds = if has_spill { 16 } else { 1 };
    for _ in 0..rounds {
        let mut moved = false;
        for (k, ls) in modes.iter().enumerate() {
            let sign = ls[0].1.signum();
            let lifts: Vec<f64> = candidates(ls, sign, lines, &x, &[]).iter().map(|c| c.0).collect();
            if lifts.iter().any(|c| !c.is_finite()) {
                return Err(format!("the pretension lift of {} is not a finite number: their pretensions and their loads, summed, are past what is carried", names(ls)));
            }
            let lift = lifts.into_iter().fold(f64::NEG_INFINITY, f64::max);
            if lift == 0.0 {
                continue;
            }
            moved = true;
            for &(l, c) in ls.iter().chain(&basis.spill[k]) {
                x[l] += lift * c * sign;
                let lifted = times_up(TERM, times_up(lift.abs(), c.abs()));
                (rounding[l], pull[l]) = (add_up(rounding[l], lifted), add_up(pull[l], lifted));
            }
        }
        if !moved {
            break;
        }
    }
    if let Some(l) = (0..n).find(|&l| !x[l].is_finite() || !rounding[l].is_finite()) {
        return Err(format!("the tension of {} is not a finite number: its pretension and its load, summed, are past what is carried", line(l)));
    }
    // A set's lines are those with a millionth of its tension or more: a line with less is lifted by none (unless it is
    // another set's line carried by `Basis::spill`), and where the balances then go unmet, the pretension reaches it
    // through a share too small to install.
    if !modes.is_empty()
        && let Some((e, by)) = basis.unmet(&b, &noise, &x)
    {
        return Err(format!(
            "the balance of {} along its motion is not met once the tensions its couplings leave free are installed (off by {by:.6}): a pretension \
             reaches a line there through a share of it under a millionth, which is not installed",
            eqs[e].joint
        ));
    }
    // A line its set dropped may sit where the balances are met without it (their coefficient of it small too): the free
    // tension reaches it all the same, by a share that is not installed, so its tension is not the one read.
    if let Some(l) = (0..n).find(|&l| mode[l].is_none() && basis.is_loose(l)) {
        return Err(format!("a tension the balances leave free reaches {} through a share of it under a millionth, which is not installed: its tension is not found", line(l)));
    }
    if let Some(l) = (0..n).find(|&l| !lines[l].link && x[l] < -pull[l]) {
        return Err(format!("the motion needs {} to push, by {:.6} N: a belt, chain or tooth flank only pulls or presses one way", line(l), -x[l]));
    }
    // After multi-round spill lifting, verify in exact arithmetic that every set's pretension condition still holds
    // within its rounding allowance (`pull`): a later set's share can shift an earlier set's line below its held floor
    // or off its stretch balance, and exact sums avoid weight underflow across wide line-length ratios.
    if has_spill {
        for ls in modes {
            let held = ls.iter().any(|&(l, _)| lines[l].held);
            if held {
                let below = ls.iter().any(|&(l, _)| !(&Exact::of(lines[l].installed()) - &Exact::of(x[l])).at_most(&Exact::of(pull[l])));
                let seated = ls.iter().any(|&(l, _)| (&Exact::of(x[l]) - &Exact::of(lines[l].installed())).at_most(&Exact::of(pull[l])));
                if below || !seated {
                    return Err(format!("the pretension of {} does not settle under the other sets' shares of its lines", names(ls)));
                }
            } else {
                let has_stretch = ls.iter().any(|&(l, _)| lines[l].length > 0.0);
                let (mut deficit, mut slack_allow) = (Exact::zero(), Exact::zero());
                if has_stretch {
                    for &(l, _) in ls {
                        let len = Exact::of(lines[l].length);
                        deficit = &deficit + &(&len * &(&Exact::of(lines[l].installed()) - &Exact::of(x[l])));
                        slack_allow = &slack_allow + &(&len * &Exact::of(pull[l]));
                    }
                }
                let below_stretch = has_stretch && !deficit.at_most(&slack_allow);
                let at_stretch = has_stretch && (-&deficit).at_most(&slack_allow);
                let at_zero = ls.iter().any(|&(l, _)| x[l] <= pull[l]);
                if below_stretch || !(at_stretch || at_zero) {
                    return Err(format!("the pretension of {} does not settle under the other sets' shares of its lines", names(ls)));
                }
            }
        }
    }
    let scale = rounding.iter().map(|r| r * 1e8).collect();
    Ok((x, mode, scale))
}

pub(super) fn undetermined_reason(free: &[usize], line: &dyn Fn(usize) -> String) -> String {
    format!(
        "the parts' balances do not fix the force of {}: either the loop is redundant (links in parallel, or a closure holding what a joint \
         already holds: they share by their stiffness, which the model does not give), or it is at a dead point here (its links in line, where \
         a force along them moves nothing and the motion's rates are not defined)",
        free.iter().map(|&l| line(l)).collect::<Vec<_>>().join(", ")
    )
}

/// A belt's free tension is installed; a link's is not: it pushes as it pulls, so what its parts' balances leave free is
/// statically indeterminate, and no share of it is guessed. The links' lines left free, and why: read from all that the
/// balances leave free, before a pretension's sets drop the lines with a small share of it (a link with a ten-millionth of a
/// belt's free tension is still not fixed).
pub(crate) fn undetermined(basis: &Basis, lines: &[Line], line: &dyn Fn(usize) -> String) -> Option<(Vec<usize>, String)> {
    let free: Vec<usize> = (0..lines.len()).filter(|&l| lines[l].link && basis.is_loose(l)).collect();
    (!free.is_empty()).then(|| {
        let why = undetermined_reason(&free, line);
        (free, why)
    })
}

fn candidates(ls: &[(usize, f64)], sign: f64, lines: &[Line], x: &[f64], units: &[Vec<f64>]) -> Vec<(f64, Vec<f64>)> {
    let line = |l: usize, c: f64, floor: f64| ((floor - x[l]) / (c * sign), units.iter().map(|dx| -dx[l] / (c * sign)).collect());
    if ls.iter().any(|&(l, _)| lines[l].held) {
        return ls.iter().map(|&(l, c)| line(l, c, lines[l].installed())).collect();
    }
    let w = weights(ls, lines);
    let den = ls.iter().zip(&w).map(|(&(_, c), w)| w * c * sign).sum::<f64>();
    let num = ls.iter().zip(&w).map(|(&(l, _), w)| w * (lines[l].installed() - x[l])).sum::<f64>();
    let stretch = (den > 0.0).then(|| (num / den, units.iter().map(|dx| -ls.iter().zip(&w).map(|(&(l, _), w)| w * dx[l]).sum::<f64>() / den).collect()));
    stretch.into_iter().chain(ls.iter().map(|&(l, c)| line(l, c, 0.0))).collect()
}

pub(super) fn weights(ls: &[(usize, f64)], lines: &[Line]) -> Vec<f64> {
    let raw: Vec<f64> = ls.iter().map(|&(l, _)| lines[l].length).collect();
    let most = raw.iter().fold(0.0f64, |m, w| m.max(*w));
    raw.iter().map(|w| if most > 0.0 { w / most } else { 0.0 }).collect()
}

pub struct Lift {
    pub lines: Vec<(usize, f64)>,
    pub candidates: Vec<(f64, Vec<f64>)>,
    pub active: usize,
}

pub struct Slopes {
    pub least: Vec<Vec<f64>>,
    pub lifts: Vec<Lift>,
}

impl Slopes {
    /// The first line whose tension per unit of some balance's need is not a finite number: as the balances alone give it,
    /// or with any lift its set may take (`with`). A slope the balances give finite can pass the largest float once a
    /// held span's pretension is kept: a balance [8e-309, -4e-309] moves its two spans by [1e308, -5e307] N a unit, and
    /// holding the first at its pretension lifts both by 1e308 / 0.447 of what is free.
    pub fn lost(&self) -> Option<usize> {
        let lifted = |lift: &Lift| {
            let lines = lift.lines.iter().filter(|&&(l, k)| lift.candidates.iter().any(|(_, per)| self.least.iter().zip(per).any(|(s, d)| !(s[l] + k * d).is_finite())));
            lines.map(|x| x.0).min()
        };
        let least = (0..self.least.first().map_or(0, Vec::len)).find(|&l| self.least.iter().any(|s| !s[l].is_finite()));
        least.into_iter().chain(self.lifts.iter().filter_map(lifted)).min()
    }

    pub fn with(&self, taken: &[usize]) -> Vec<Vec<f64>> {
        let mut slopes = self.least.clone();
        for (lift, &c) in self.lifts.iter().zip(taken) {
            for (b, s) in slopes.iter_mut().enumerate() {
                for &(l, k) in &lift.lines {
                    s[l] += k * lift.candidates[c].1[b];
                }
            }
        }
        slopes
    }
}

pub(crate) fn tension_slopes(basis: &Basis, eqs: &[Balance], lines: &[Line], units: &[Vec<f64>]) -> Slopes {
    let x = basis.least(&basis.scaled(&eqs.iter().map(|e| e.need).collect::<Vec<_>>())).x;
    let least: Vec<Vec<f64>> = units.iter().map(|u| basis.least(&basis.scaled(u)).x).collect();
    let lifts = basis
        .modes
        .iter()
        .map(|ls| {
            let sign = ls[0].1.signum();
            let candidates = candidates(ls, sign, lines, &x, &least);
            let active = (0..candidates.len()).fold(0, |m, i| if candidates[i].0 > candidates[m].0 { i } else { m });
            Lift { lines: ls.iter().map(|&(l, c)| (l, c * sign)).collect(), candidates, active }
        })
        .collect();
    Slopes { least, lifts }
}

/// What a change of the balances' needs moves the tensions by: each line's least-norm move, what its terms' rounding may add
/// to it either way (`off`: a move its terms cancel to almost nothing is known only to their sizes), and each free set's lift.
pub(crate) struct Moved {
    pub(crate) dx: Vec<f64>,
    pub(crate) off: Vec<f64>,
    pub(crate) lifts: Vec<(f64, Vec<(usize, f64)>)>,
}

impl Moved {
    /// The most line `l`'s least-norm tension moves by, either way.
    pub(crate) fn most(&self, l: usize) -> f64 {
        let m = add_up(self.dx[l].abs(), self.off[l]);
        if m.is_nan() { f64::INFINITY } else { m }
    }
}

/// What a change of the balances' needs moves each tension by, outward-rounded throughout.
/// Where `basis.has_spill()`, each set's lift moves the other sets' lines by its share of them (`Basis::spill`), and so
/// moves the other sets' lifts, each by at most its lines' shares of the others' over their own (`rho`) of the largest
/// lift, itself at most the largest found alone over `1 - most_rho`.
#[cfg(test)]
pub(crate) fn tension_move(basis: &Basis, lines: &[Line], dneed: &[f64]) -> Moved {
    let n = basis.sigma.len();
    let prep = CompMovePrep::of_basis(basis, lines, |il| il);
    let mut dx = vec![0.0; n];
    let mut off = vec![0.0; n];
    let mut lifts = Vec::with_capacity(basis.modes.len());
    tension_move_prepped_into(basis, &prep, dneed, &mut dx, &mut off, &mut lifts);
    Moved { dx, off, lifts }
}

/// What is left of `asked` once pulls (each column's, none under 0) meet it as near as they can: Lawson and Hanson's least
/// squares, a pull let in while it would still help and let go where the others would have it push.
pub(crate) fn unmet_by_pulls(columns: &[Vec<f64>], asked: &[f64]) -> Vec<f64> {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let left = |x: &[f64]| columns.iter().zip(x).filter(|c| *c.1 != 0.0).fold(asked.to_vec(), |r, (c, x)| r.iter().zip(c).map(|(r, c)| r - c * x).collect());
    let most = asked.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    let (mut x, mut on, mut barred) = (vec![0.0; columns.len()], Vec::<usize>::new(), vec![false; columns.len()]);
    for _ in 0..4 * columns.len() {
        let r = left(&x);
        let helps = |j: &usize| dot(&columns[*j], &r);
        let next = (0..columns.len()).filter(|j| !barred[*j] && !on.contains(j)).max_by(|a, b| helps(a).total_cmp(&helps(b)));
        let Some(next) = next.filter(|j| helps(j) > 1e-12 * most) else { break };
        on.push(next);
        loop {
            let a = on.iter().map(|&i| on.iter().map(|&j| dot(&columns[i], &columns[j])).collect()).collect();
            let b: Vec<f64> = on.iter().map(|&i| dot(&columns[i], asked)).collect();
            let Some(z) = crate::simulate::linalg::Lu::of(a).map(|lu| lu.solve(&b)).filter(|z| z.iter().all(|v| v.is_finite())) else {
                on.pop();
                barred[next] = true;
                break;
            };
            let Some(by) = on.iter().zip(&z).filter(|(_, z)| **z <= 0.0).map(|(&i, z)| x[i] / (x[i] - z)).min_by(f64::total_cmp) else {
                on.iter().zip(&z).for_each(|(&i, z)| x[i] = *z);
                barred.fill(false);
                break;
            };
            let by = if by.is_finite() { by } else { 0.0 };
            on.iter().zip(&z).for_each(|(&i, z)| x[i] += by * (z - x[i]));
            let gone: Vec<usize> = on.iter().zip(&z).filter(|(i, z)| **z <= 0.0 && x[**i] <= 1e-12 * most).map(|(&i, _)| i).collect();
            on.retain(|i| !gone.contains(i));
            gone.iter().for_each(|&i| x[i] = 0.0);
            barred[next] |= gone.contains(&next);
            if gone.is_empty() || on.is_empty() {
                break;
            }
        }
    }
    left(&x)
}
