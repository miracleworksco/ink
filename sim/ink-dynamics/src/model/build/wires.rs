//! Which wires what joints ask leaves out. A wire held by parts on either side of a joint bends as that moves, in a cable chain or hanging, and pulls
//! on both: how hard is in no answer. And one that hangs so, that could not be laid, or that lies where the model stands and says nothing of what carries it, has no
//! weight in one either.

use super::super::{Model, Num, Sets, WireLeft};
use super::AlongCache;
use super::paths::carried;
use std::collections::HashSet;

/// Is a part, or what it is a hold or a pin of, in this?
fn on(set: &HashSet<String>, part: &str) -> bool {
    std::iter::successors(Some(part), |p| p.rsplit_once('/').map(|x| x.0)).any(|p| set.contains(p))
}

/// What a pull along one coordinate asks of others: what one motor drives, and what a coupling joins, which is one a joint moves one end of and not the
/// other. And of each coupling, what those joints read. `under`: what each joint carries.
pub(super) fn fed(doc: &ink_lang::Doc, joints: &[(String, ink_lang::Joint)], under: &[HashSet<String>], env: &AlongCache, model: &Model) -> (Sets, Vec<Vec<usize>>) {
    let all = 0..env.eps.len();
    let mut fed = Sets(all.clone().collect());
    for a in &model.actuators {
        fed.join(&all.clone().filter(|&k| !matches!(a.along[k], Num::C(x) if x == 0.0)).collect::<Vec<_>>());
    }
    let parted = |c: &super::super::Coupled| -> Vec<usize> {
        let [a, b] = c.ends.each_ref().map(|e| e.path.as_str());
        (0..joints.len()).filter(|&j| on(&under[j], a) != on(&under[j], b)).flat_map(|j| env.along_of(doc, joints[j].1.drive)).collect()
    };
    let parted: Vec<Vec<usize>> = model.couplings.iter().map(parted).collect();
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
) -> Vec<WireLeft> {
    let wires = doc.wires_held(target);
    if wires.is_empty() {
        return Vec::new();
    }
    let paths: Vec<String> = joints.iter().map(|j| j.0.clone()).collect();
    let under = carried(items, &paths).0;
    let all = 0..env.eps.len();
    let (mut fed, parted) = fed(doc, joints, &under, env, model);
    let mut out = Vec::new();
    for w in wires {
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
    out
}
