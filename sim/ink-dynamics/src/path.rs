//! Detect placements prescribed alongside an actuator before substituting a pose.
//! A shared input suggests a possible load, never transmission. A timed drive
//! distinguishes the clock from fixed sizing parameters. In a snapshot only
//! the parameter dependencies are available, so flag the ambiguity explicitly.
use crate::package::actuators;
use ink_core::graph::{Node, NodeId, UnOp, Var};
use ink_lang::{Doc, Item, Xf};
use std::collections::{BTreeSet, HashMap, HashSet};

fn nodes(x: &Xf) -> impl Iterator<Item = NodeId> + '_ {
    x.r.iter().flatten().chain(&x.t).copied()
}

// Stop at the actual frame expressions, not at every input they read. A local
// rotation composed with a moving frame can read the very same clock.
#[derive(Default)]
struct Inputs {
    parameters: BTreeSet<usize>,
    timed: HashSet<NodeId>,
    clock: bool,
}

impl Inputs {
    fn read(&mut self, doc: &Doc, mut todo: Vec<NodeId>, mut seen: HashSet<NodeId>) {
        while let Some(raw) = todo.pop() {
            let n = doc.g.numeric(raw);
            if !seen.insert(n) {
                continue;
            }
            match doc.g.nodes[n as usize] {
                Node::Var(Var::T) => self.clock = true,
                Node::Var(Var::Param(k)) => {
                    self.parameters.insert(k as usize);
                    for solve in doc.solves.iter().filter(|s| s.owns.contains(&(k as usize))) {
                        self.clock |= solve.on_t;
                        todo.extend(doc.form_motion_inputs(&doc.ext[solve.ext]));
                    }
                }
                node => {
                    if doc.g.depends_on_t(n) {
                        self.timed.insert(n);
                    }
                    let (children, count) = node.children();
                    todo.extend(&children[..count]);
                }
            }
        }
    }
}

pub(crate) struct Bypass {
    pub load: String,
    pub drive: String,
    shared: String,
}

impl Bypass {
    pub(crate) fn said(&self) -> String {
        format!("{} shares {} with actuator {}. There is no demonstrated load path for this motion.", self.load, self.shared, self.drive)
    }
}

pub(crate) fn bypasses(doc: &mut Doc, target: &str, items: &[Item]) -> Vec<Bypass> {
    beside(doc, target, items).0
}

/// The placements that may bypass a drive, and the first part that moves by its placement alone: in time, past what the frames
/// it rests on give it.
pub(crate) fn beside(doc: &mut Doc, target: &str, items: &[Item]) -> (Vec<Bypass>, Option<String>) {
    let drives: Vec<_> = actuators(items)
        .into_iter()
        .map(|(path, j)| {
            let mut by = Inputs::default();
            by.read(doc, vec![j.drive], HashSet::new());
            (path, doc.g.numeric(j.drive), by)
        })
        .collect();
    if drives.is_empty() {
        return (Vec::new(), None);
    }
    let links: HashMap<_, _> = items.iter().flat_map(|i| &i.links).map(|l| (l.path.as_str(), l)).collect();
    // A pin closing a four-bar acts on both the coupler and its crank. Follow
    // all joint boundaries the transmission crosses, not just the nearest
    // joint at either end. A relation wholly inside one body does no work there.
    let joints: Vec<_> = links.values().filter(|l| l.joint.is_some()).map(|l| l.path.clone()).collect();
    let mut powered: HashSet<_> = drives.iter().map(|(p, ..)| p.as_str()).collect();
    let mut carried = None;
    let edges: Vec<Vec<&str>> = doc
        .relations_under(target)
        .into_iter()
        .filter_map(|r| {
            crate::coupling::Couple::of(r.kind.as_deref()?)?;
            let sets = carried.get_or_insert_with(|| crate::carried(items, &joints).0);
            Some(joints.iter().zip(sets.iter()).filter_map(|(path, set)| (set.contains(&r.a) != set.contains(&r.b)).then_some(path.as_str())).collect())
        })
        .collect();
    loop {
        let before = powered.len();
        for edge in &edges {
            if edge.iter().any(|p| powered.contains(p)) {
                powered.extend(edge.iter().copied());
            }
        }
        if before == powered.len() {
            break;
        }
    }
    let mut seen = HashSet::new();
    let (mut out, mut loose) = (Vec::new(), None);
    for l in items.iter().flat_map(|it| &it.links) {
        if !seen.insert(l.path.as_str()) {
            continue;
        }
        // The joint accounts for its drive, not a prescribed movement of its base.
        let at = l.joint.as_ref().map_or(&l.at, |j| &j.anchor);
        let mut inherited = HashSet::new();
        for rest in &l.on {
            let mut base = l.path.as_str();
            for _ in 0..=rest.up {
                base = base.rsplit_once('/').map_or("", |(p, _)| p);
            }
            // A named frame can resolve to a part inside a moving assembly.
            // Each link contributes its local transform to the inherited pose.
            let mut path = base.to_owned();
            for part in rest.path.split('/') {
                path.push('/');
                path.push_str(part);
                if let Some(parent) = links.get(path.as_str()) {
                    // Composing with a reversed axis cancels a pair of
                    // negations. The unsigned component is still inherited.
                    for n in nodes(&parent.at) {
                        let n = doc.g.numeric(n);
                        inherited.insert(n);
                        if let Node::Un(UnOp::Neg, inner) = doc.g.nodes[n as usize] {
                            inherited.insert(doc.g.numeric(inner));
                        }
                    }
                }
            }
        }
        let mut moved = Inputs::default();
        moved.read(doc, nodes(at).collect(), inherited);
        if l.joint.is_none() && moved.clock {
            loose.get_or_insert_with(|| l.path.clone());
        }
        let passive = l.joint.as_ref().filter(|_| !powered.contains(l.path.as_str()));
        if let Some(j) = passive {
            moved.read(doc, vec![j.drive], HashSet::new());
        }
        for (drive, root, by) in &drives {
            // Two independent functions of time need not be a transmission.
            // Pair explicit use of a drive law, never the clock alone.
            let shared = if by.clock || moved.clock {
                if !moved.timed.contains(root) && !passive.is_some_and(|j| by.timed.contains(&doc.g.numeric(j.drive))) {
                    continue;
                }
                "a prescribed motion".to_string()
            } else {
                let names: Vec<_> = moved.parameters.intersection(&by.parameters).map(|&k| doc.params[k].name.as_str()).collect();
                if names.is_empty() {
                    continue;
                }
                names.join(", ")
            };
            out.push(Bypass { load: l.path.clone(), drive: drive.clone(), shared });
        }
    }
    (out, loose)
}

/// Placements that may bypass the actuator, including when no gravity or time law was supplied.
pub(crate) fn missing_paths(doc: &mut Doc, target: &str) -> Result<Vec<String>, String> {
    let items = doc.items(target)?;
    Ok(bypasses(doc, target, &items).into_iter().map(|b| format!("{} Put the load on the moving frame or model the joints and transmission.", b.said())).collect())
}

#[cfg(test)]
mod tests {
    use super::missing_paths;
    use ink_lang::Doc;
    use std::path::Path;

    use crate::tests::REGISTRY;

    fn gaps(src: &str) -> Vec<String> {
        let src = format!("(import \"std\") (body block (shape (box 10 10 10)) (attr density 1g/cm3)) {src}");
        let mut d = Doc::load_str_in(&REGISTRY, &src, "path.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line));
        missing_paths(&mut d, "root").unwrap()
    }

    /// Trial 48: the table is turned by `tilt` and the ram extended by a function of `tilt`, with no joint between them.
    #[test]
    fn a_placement_positioned_by_the_actuators_input_is_named() {
        let g = gaps(
            "(param tilt 0)
             (assembly (ram (e 0)) (instance case block (at)) (instance rod block (frame-of case) (slide x e) (actuator)))
             (assembly root
               (instance table block (at (rot-x tilt)))
               (instance r (ram (* 2 tilt)) (at (rot-x (* 0.5 tilt)) (move 0 500 -500))))",
        );
        assert_eq!(g.len(), 2, "{g:?}");
        assert!(g[0].starts_with("root/table shares tilt with actuator root/r/rod"), "{g:?}");
    }

    #[test]
    fn a_time_driven_placement_is_named() {
        let g = gaps(
            "(t-span 0 1s) (param size 20)
             (assembly (m (a 0)) (instance base block (at (move size 0 0))) (instance c block (at) (slide x a) (actuator)) (instance lid block (at (rot-x (* 2 a)) (move 0 0 50) (frame-of base))))
             (assembly root (instance d (m (* size (sin (* 180deg/s t))))))",
        );
        assert_eq!(g.len(), 1, "{g:?}");
        assert!(g[0].starts_with("root/d/lid shares a prescribed motion with actuator root/d/c"), "{g:?}");
    }

    #[test]
    fn an_axis_reversed_twice_still_rides_the_moving_frame() {
        let g = gaps(
            "(assembly (arm (a 0))
               (instance shaft block (at) (turn z a) (actuator))
               (instance mount block (at (rot-z 90) (rot-x -90) (frame-of shaft)))
               (instance payload block (at (rot-y 90) (frame-of mount))))
             (assembly root (instance m (arm (* 60 (/ t 1s)))))",
        );
        assert!(g.is_empty(), "{g:?}");
    }

    /// A payload on the tip of a link riding a second drive, on a link riding the first, both timed, rides both
    /// through their frames. A param in a frame's offset (a catalog motor's shaft length) changes no load path.
    #[test]
    fn a_payload_riding_two_timed_drives_in_series_is_no_gap_whatever_a_frames_offset_reads() {
        for shaft in ["20", "shaft"] {
            let g = gaps(&format!(
                "(t-span 0 2s) (param shaft 20)
                 (body rotor (shape (box 10 10 10)) (attr density 1g/cm3) (frame shaft (at (move 0 0 {shaft}))))
                 (body link (shape (box 10 10 10)) (attr density 1g/cm3) (frame tip (at (move 150 0 0))))
                 (assembly (drive (angle 0))
                   (instance housing block)
                   (instance rotor rotor (frame-of housing) (turn z angle) (actuator))
                   (frame shaft (frame-of rotor shaft)))
                 (assembly (arm (p 0) (q 0))
                   (instance sh (drive p))
                   (instance l1 link (frame-of sh shaft))
                   (instance el (drive q) (frame-of l1 tip))
                   (instance l2 link (frame-of el shaft))
                   (instance payload block (frame-of l2 tip)))
                 (assembly root (instance a (arm (* 60 (sin (* 180deg/s t))) (* 90 (sin (* 360deg/s t))))))"
            ));
            assert!(g.is_empty(), "shaft offset {shaft}: {g:?}");
        }
    }

    #[test]
    fn separate_motion_laws_do_not_share_a_drive_just_because_they_read_time() {
        let g = gaps(
            "(assembly (spin (a 0)) (instance motor block (at) (turn z a) (actuator)))
                      (assembly root (instance m (spin (* 60 (sin (* 180deg/s t))))) (instance other block (at (rot-z (* 72 (/ t 1s))))))",
        );
        assert!(g.is_empty(), "{g:?}");
    }

    /// What rides the driven joint, rigidly or read from its frame, and what moves with another input are not gaps.
    #[test]
    fn rigid_descendants_frame_followers_and_unrelated_motion_are_not_gaps() {
        let g = gaps(
            "(param s 0) (param other 0)
             (assembly carried (instance top block (at (move 0 0 50))))
             (assembly (m (a 0) (b 0))
               (instance c carried (at) (slide x a) (actuator))
               (instance follower block (frame-of c))
               (instance free block (at (rot-z b))))
             (assembly root (instance d (m s other)))",
        );
        assert!(g.is_empty(), "{g:?}");
    }

    /// Regression: stacked moving frames (gantry -> x-car -> z-head -> mounted parts) produce ALIAS nodes in
    /// `Graph::with_domain`; canonicalizing with `Graph::numeric` prevents false `missing_paths` while still
    /// catching genuine bypasses.
    #[test]
    fn stacked_moving_frames_through_domain_aliases_are_not_gaps() {
        let g = gaps(
            "(t-span 0 1s)
             (assembly (cnc (ya 0) (xa 0) (za 0))
               (instance gantry block (at) (slide y ya) (actuator))
               (instance x-car block (at (frame-of gantry) (move 0 0 20)) (slide x xa) (actuator))
               (instance x-screw block (at (move 5 0 10) (frame-of x-car)))
               (instance z-head block (at (frame-of x-car) (move 0 15 0)) (slide z za) (actuator))
               (instance z-nut block (at (move 0 0 -10) (frame-of z-head)))
               (instance z-bolt block (at (move 4 0 -10) (frame-of z-nut))))
             (assembly root (instance m (cnc (* 40 (/ t 1s)) (* 30 (/ t 1s)) (* 20 (/ t 1s)))))",
        );
        assert!(g.is_empty(), "stacked moving frames must not produce false missing_paths: {g:?}");

        // A sibling part reusing `xa` without riding `x-car` must still be caught as a genuine bypass.
        let bypass = gaps(
            "(t-span 0 1s)
             (assembly (cnc (ya 0) (xa 0) (za 0))
               (instance gantry block (at) (slide y ya) (actuator))
               (instance x-car block (at (frame-of gantry) (move 0 0 20)) (slide x xa) (actuator))
               (instance ghost block (at (move xa 0 80))))
             (assembly root (instance m (cnc (* 40 (/ t 1s)) (* 30 (/ t 1s)) (* 20 (/ t 1s)))))",
        );
        assert_eq!(bypass.len(), 1, "{bypass:?}");
        assert!(bypass[0].starts_with("root/m/ghost shares a prescribed motion with actuator root/m/x-car"), "{bypass:?}");
    }
}
