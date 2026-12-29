//! Which wires what joints ask leaves out. A wire held by parts on either side of a joint bends as that moves, in a cable chain or hanging, and pulls
//! on both: how hard is in no answer. And one that hangs so, that could not be laid, or that lies where the model stands and says nothing of what carries it, has no
//! weight in one either.

use super::super::{Model, Num, OmittedWires, Sets, WireLeft};
use super::AlongCache;
use super::paths::carried;
use std::collections::HashSet;

/// Is a part, or what it is a hold or a pin of, in this?
fn on(set: &HashSet<String>, part: &str) -> bool {
    std::iter::successors(Some(part), |p| p.rsplit_once('/').map(|x| x.0)).any(|p| set.contains(p))
}

/// The joints that move one end of a coupling and not the other.
fn parts<'a>(c: &super::super::Coupled, under: &'a [HashSet<String>]) -> impl Iterator<Item = usize> + 'a {
    let [a, b] = c.ends.each_ref().map(|e| e.path.clone());
    (0..under.len()).filter(move |&j| on(&under[j], &a) != on(&under[j], &b))
}

/// The joints whose load is in the effort of actuator `a`: its own, those that read its coordinates where its effort is what they need, and what a coupling
/// joins to these. Never another actuator's, which bears what lies on it.
fn loads(a: usize, joints: &[(String, ink_lang::Joint)], reads: &[Vec<usize>], coupled: &[Vec<usize>], model: &Model) -> Vec<usize> {
    let path = |j: usize| joints[j].0.as_str();
    let own: Vec<usize> = model.own_coords(a).collect();
    let alone = model.drives_of(a).is_some();
    let free: Vec<bool> = (0..joints.len()).map(|j| !model.actuators.iter().any(|b| b.path == path(j))).collect();
    let mut loads: Vec<usize> = (0..joints.len()).filter(|&j| path(j) == model.actuators[a].path || !alone && free[j] && reads[j].iter().any(|k| own.contains(k))).collect();
    loop {
        let more: Vec<usize> = coupled.iter().filter(|c| c.iter().any(|j| loads.contains(j))).flatten().copied().filter(|j| free[*j] && !loads.contains(j)).collect();
        if more.is_empty() {
            return loads;
        }
        loads.extend(more);
    }
}

/// What a pull along one coordinate asks of others: what one motor drives, and what a coupling joins, which is one a joint moves one end of and not the
/// other. And of each coupling, what those joints read. `under`: what each joint carries.
pub(super) fn fed(doc: &ink_lang::Doc, joints: &[(String, ink_lang::Joint)], under: &[HashSet<String>], env: &AlongCache, model: &Model) -> (Sets, Vec<Vec<usize>>) {
    let all = 0..env.eps.len();
    let mut fed = Sets(all.clone().collect());
    for a in &model.actuators {
        fed.join(&all.clone().filter(|&k| !matches!(a.along[k], Num::C(x) if x == 0.0)).collect::<Vec<_>>());
    }
    let parted: Vec<Vec<usize>> = model.couplings.iter().map(|c| parts(c, under).flat_map(|j| env.along_of(doc, joints[j].1.drive)).collect()).collect();
    parted.iter().for_each(|p| fed.join(p));
    (fed, parted)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn left(
    doc: &ink_lang::Doc,
    items: &[ink_lang::Item],
    target: &str,
    joints: &[(String, ink_lang::Joint)],
    carried_paths: &[HashSet<String>],
    unweighed: &[String],
    env: &AlongCache,
    model: &Model,
) -> (Vec<WireLeft>, Vec<Option<OmittedWires>>) {
    let wires = doc.wires_held(target);
    if wires.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let paths: Vec<String> = joints.iter().map(|j| j.0.clone()).collect();
    let under = carried(items, &paths).0;
    let all = 0..env.eps.len();
    let (mut fed, parted) = fed(doc, joints, &under, env, model);
    let mut out = Vec::new();
    for w in &wires {
        let crosses = |by: &[String], set: &HashSet<String>| by.iter().any(|p| on(set, p)) && !by.iter().all(|p| on(set, p));
        // A piece that hangs from both sides is of what neither carries. Of one in a chain that is not weighed, all that holds the wire is asked.
        let light = |(b, by): &(String, Vec<String>), set: &HashSet<String>| {
            let holds = if by.is_empty() { &w.by } else { by };
            crosses(by, set) || unweighed.contains(b) && holds.iter().any(|p| on(set, p))
        };
        for weighed in [true, false] {
            let takes = |set: &HashSet<String>| if weighed { crosses(&w.by, set) } else { w.bodies.iter().any(|b| light(b, set)) };
            let js: Vec<usize> = (0..joints.len()).filter(|&j| takes(&under[j])).collect();
            let reactions: Vec<usize> = (0..carried_paths.len()).filter(|&r| takes(&carried_paths[r])).collect();
            if js.is_empty() && reactions.is_empty() {
                continue;
            }
            let moved: Vec<usize> = js.iter().flat_map(|&j| env.along_of(doc, joints[j].1.drive)).map(|k| fed.find(k)).collect();
            let coords: Vec<usize> = all.clone().filter(|&k| moved.contains(&fed.find(k))).collect();
            let lines = (0..parted.len()).filter(|&c| parted[c].iter().any(|k| coords.contains(k))).collect();
            out.push(WireLeft { wire: w.wire.clone(), joints: js.iter().map(|&j| paths[j].clone()).collect(), reactions, coords, lines, weighed });
        }
    }
    // Include a crossing tether whose mass is omitted even when one end
    // is fastened to this joint. Count each wire once, not once per end.
    let reads: Vec<Vec<usize>> = joints.iter().map(|j| env.along_of(doc, j.1.drive)).collect();
    let mut off = Vec::new();
    let coupled: Vec<Vec<usize>> = model.couplings.iter().map(|c| parts(c, &under).collect()).collect();
    for a in 0..model.actuators.len() {
        let moved = loads(a, joints, &reads, &coupled, model);
        let held = |by: &[String]| by.iter().any(|p| moved.iter().any(|&j| on(&under[j], p)));
        // Those an effort and couplings feed alone: `coupled` joins all that one part moves with, as the axes of a stacked machine.
        let own: Vec<usize> = model.own_coords(a).map(|k| fed.find(k)).collect();
        let with: Vec<usize> = (0..joints.len()).filter(|&j| reads[j].iter().any(|&k| own.contains(&fed.find(k)))).collect();
        let stacked = items.iter().any(|it| with.iter().filter(|&&j| under[j].contains(&it.label)).count() > 1);
        let incomplete = unweighed.iter().any(|p| moved.iter().any(|&j| on(&under[j], p)));
        let skipped = |name: &str| out.iter().any(|w| !w.weighed && w.wire == name && model.wire_on(a, w));
        let missing = wires.iter().filter(|w| !held(&w.by) || skipped(&w.wire)).map(|w| (w.wire.as_str(), w.grams));
        off.push(omitted(missing.collect(), stacked, incomplete));
    }
    (out, off)
}

/// Summarise once per actuator, even when the same rating is read at many instants.
fn omitted(mut wires: Vec<(&str, Option<f64>)>, stacked: bool, incomplete: bool) -> Option<OmittedWires> {
    if wires.is_empty() {
        return None;
    }
    const NAMED: usize = 4;
    wires.sort_unstable_by(|(x, a), (y, b)| b.unwrap_or(f64::INFINITY).total_cmp(&a.unwrap_or(f64::INFINITY)).then_with(|| x.cmp(y)));
    let mut names = wires.iter().take(NAMED).map(|w| w.0).collect::<Vec<_>>().join(", ");
    if wires.len() > NAMED {
        names.push_str(&format!(", {} more", wires.len() - NAMED));
    }
    let grams = wires.iter().map(|w| w.1).sum::<Option<f64>>().filter(|g| g.is_finite());
    let total = grams.map_or_else(|| "total weight unknown".to_string(), |g| format!("{} g in all", ink_lang::materials::fmt_grams(g)));
    let note = format!("Wire support is unresolved ({names}, {total}). The effort excludes wire contact and pull. The allowance tests weight and rigid translation only.");
    let (note, grams) = if incomplete { (format!("{note} Some moving geometry has no measured contact arm."), None) } else { (note, grams) };
    Some(OmittedWires { note, grams, stacked })
}
