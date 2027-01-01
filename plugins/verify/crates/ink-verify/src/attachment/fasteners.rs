//! Threaded fastener retention at the given poses: for each catalog screw, is its own thread
//! engaged in a tapped part or a nut, and does one of its faces bear on the stack it clamps?
//!
//! What its thread is in is the joint's own record ([`crate::joints`]); this looks for its flanks there.
//! Sampling only looks for witnesses; whatever is not witnessed is reported unknown, never
//! cleared. A declared contact zone hides a thread's overlap from interference, so a screw
//! whose thread is not witnessed here is checked by nothing else, and the finding says so.

use super::Finding;
use crate::fastener::{FastenerKind, thread_play_mm};
use crate::joints::screw::{Bite, SEAT_INSET_MM, SEAT_PROBE_MM, Screw};
use crate::scene::AssemblyScene;
use crate::spatial::retention::solid_at;

const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
const DIRS: [[f64; 2]; 8] = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [H, H], [-H, H], [H, -H], [-H, -H]];
/// Radial margin of the core and crest probes, mm.
const MARGIN_MM: f64 = 0.1;

/// Retained part pairs: every part of a clamped stack (a seated face, continuous material down to
/// an engaged thread) with the screw and the threaded part, and the screw with that part.
pub(super) fn inspect(scene: &AssemblyScene, findings: &mut Vec<Finding>) -> Vec<(usize, usize)> {
    use rayon::prelude::*;

    let per_screw: Vec<(Vec<Finding>, Vec<(usize, usize)>)> = (0..scene.parts.len())
        .into_par_iter()
        .filter(|&s| scene.parts[s].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Screw))
        .map(|s| {
            let mut local_findings = Vec::new();
            let Some(joint) = scene.screw(s) else {
                local_findings.push(Finding::new("thread", s, s, false, "Supply thread diameter and pitch.".into()));
                return (local_findings, Vec::new());
            };
            let masked: Vec<_> = (0..scene.parts.len()).filter(|&k| k != s && scene.contact_pair(s, k).is_some()).collect();
            let local_ties = screw(&Probe::new(scene, s, &joint), &joint, &masked, &mut local_findings);
            (local_findings, local_ties)
        })
        .collect();

    let mut ties = Vec::new();
    for (local_findings, local_ties) in per_screw {
        findings.extend(local_findings);
        ties.extend(local_ties);
    }
    let mut masked: Vec<_> = scene.contact_pairs.keys().copied().collect();
    masked.sort_unstable();
    for (a, b) in masked {
        if !findings.iter().any(|r| r.kind == "thread" && !r.evidence && ((r.a, r.b) == (a, b) || (r.a, r.b) == (b, a))) {
            findings.push(Finding::new(
                "contact",
                a,
                b,
                false,
                "A contact zone exempts overlap. Check the full masked region for unintended interference beyond any mating threads.".into(),
            ));
        }
    }
    for t in &mut ties {
        *t = (t.0.min(t.1), t.0.max(t.1));
    }
    ties.sort_unstable();
    ties.dedup();
    ties
}

/// `(screw, part)` for the part each catalog screw's thread holds in ([`Screw::holds`]).
pub(crate) fn threads(scene: &AssemblyScene) -> Vec<(usize, usize)> {
    use rayon::prelude::*;
    (0..scene.parts.len()).into_par_iter().filter_map(|s| scene.screw(s).filter(|j| j.holds() == Some(true)).and_then(|j| Some((s, j.thread?.part)))).collect()
}

/// What the catalog screws `known` to hold ([`Screw::holds`]) hold together, or the others stand in: `(screw, part)` for the part the
/// thread is in and for every part with material under the head between head and thread (or tip, where it is in none). Sampled,
/// like `inspect`, but without its bearing-path proof: a part with a gap under the head is held too.
pub(crate) fn captures(scene: &AssemblyScene, known: bool) -> Vec<(usize, usize)> {
    use rayon::prelude::*;

    (0..scene.parts.len())
        .into_par_iter()
        .flat_map_iter(|s| {
            let Some(joint) = scene.screw(s).filter(|j| (j.holds() == Some(true)) == known) else { return Vec::new() };
            let (into, top) = joint.thread.map_or((None, joint.profile.z_tip), |t| (Some(t.part), t.engaged_z.1));
            let headed = joint.profile.is_headed || joint.profile.is_countersunk;
            let under = scene.round(s).into_iter().flatten().filter(|&&(k, z)| headed && Some(k) != into && z >= top).map(|r| r.0);
            let mut pairs: Vec<_> = into.into_iter().chain(under).map(|k| (s, k)).collect();
            pairs.sort_unstable();
            pairs
        })
        .collect()
}

/// Which of [`captures`] a screw known to hold leaves loose: the parts between its head and its thread, where there is more than `slack` mm of
/// air among them, as they are drawn. The head does not press on them then, and they are held only by what they cannot get past. A
/// head that seats on a cone is not sampled, and taken to press.
pub(crate) fn loose(scene: &AssemblyScene, slack: f64) -> Vec<(usize, usize)> {
    use rayon::prelude::*;
    captures(scene, true)
        .into_par_iter()
        .filter(|&(s, k)| {
            let Some(joint) = scene.screw(s).filter(|j| j.profile.is_headed) else { return false };
            let Some(thread) = joint.thread.filter(|t| t.part != k) else { return false };
            // Down to where the part the thread is in comes nearest the head; or, of one that is round less than half of the screw, to it.
            let layers = scene.layers(s).unwrap_or_default();
            let face = layers.iter().find(|l| l.part == thread.part).map_or(thread.engaged_z.1, |l| l.top);
            let end = if layers.iter().any(|l| l.part == k) { face } else { scene.round(s).and_then(|r| r.iter().find(|r| r.0 == k)).map_or(face, |r| r.1) };
            let filled: f64 = layers.iter().filter(|l| l.part != thread.part && l.top > end).map(|l| l.top - l.bottom.max(end)).sum();
            -end - filled > slack
        })
        .collect()
}

/// A screw's neighbours, sampled in its frame.
struct Probe<'a> {
    scene: &'a AssemblyScene,
    s: usize,
    d: f64,
    p: f64,
    /// Its thread is left-hand: its flanks are where a right-hand one's are in a mirror.
    left: bool,
    major: f64,
    minor: f64,
    head_seat: bool,
    bearing_r: f64,
    /// Parts whose boxes reach the screw's.
    near: Vec<usize>,
}

impl<'a> Probe<'a> {
    fn new(scene: &'a AssemblyScene, s: usize, joint: &Screw) -> Self {
        let world = |k: usize| scene.parts[k].world_aabb;
        let mine = world(s);
        let near = (0..scene.parts.len()).filter(|&k| k != s && world(k).intersect(&mine).is_some()).collect();
        let (d, p) = (joint.profile.d, joint.profile.p);
        let seat = scene.parts[s].fastener.as_ref().expect("a screw");
        // ISO external thread minor radius (d3 = d - 1.22687 p).
        Self { scene, s, d, p, left: joint.profile.left, major: 0.5 * d, minor: 0.5 * d - 0.613_435 * p, head_seat: seat.has_planar_seat, bearing_r: seat.bearing_radius_mm, near }
    }

    /// World point at radius `r`, direction `dir`, height `z` in the screw's frame.
    fn world(&self, r: f64, dir: [f64; 2], z: f64) -> [f64; 3] {
        self.scene.parts[self.s].pose.apply_point([r * dir[0], r * dir[1], z])
    }

    /// Is part `k` solid at radius `r`, direction `dir`, height `z` in the screw's frame?
    #[inline]
    fn solid(&self, k: usize, r: f64, dir: [f64; 2], z: f64) -> bool {
        let w = self.world(r, dir, z);
        let part = &self.scene.parts[k];
        self.scene.shapes[part.shape_id].is_solid_world(w, &part.pose, &self.scene.ctx)
    }

    /// Part `k` occupies the screw's core at `z` (a nominal overlap no thread explains).
    fn in_core(&self, k: usize, z: f64) -> bool {
        DIRS.iter().any(|&dir| self.solid(k, self.minor - MARGIN_MM, dir, z))
    }

    /// The radius the flanks are sampled at.
    fn flank_r(&self) -> f64 {
        self.major - 0.27 * self.p
    }

    /// Is part `k` solid all round at that radius, as nylon is and a metal thread, being a helix, is not?
    fn ringed(&self, k: usize, z: f64) -> bool {
        DIRS.iter().all(|&dir| self.solid(k, self.flank_r(), dir, z))
    }

    // Follow the two opposing crests, the screw turned by `turn` of a turn
    // from how it is drawn and on the thread's own axis, by the joint's record.
    // A nylon insert is a plain bore under the crests: material on every
    // ray at the flank radius, where a metal thread is helical. Only a nut
    // whose record says it has one is read this way, and only at the ends.
    fn engagement(&self, k: usize, bottom: f64, top: f64, nylon: bool, turn: f64, off: [f64; 2]) -> Result<super::Engagement, String> {
        const PER_TURN: usize = 8;
        let spacing = self.p / PER_TURN as f64;
        let r = self.flank_r();
        let all = ((top - bottom) / spacing).round() as usize;
        let insert = |i: usize| nylon && self.ringed(k, bottom + i as f64 * spacing);
        let lo = (0..=all).find(|&i| !insert(i)).ok_or("Only the nylon insert overlaps the thread: no metal thread engaged.")?;
        let hi = (lo..=all).rev().find(|&i| !insert(i)).unwrap_or(lo);
        let nylon_mm = (lo + all - hi) as f64 * spacing;
        let (bottom, steps) = (bottom + lo as f64 * spacing, hi - lo);
        // The way to the thread's root at a height, turned from how the screw is drawn, and to its crest.
        let ways = |z: f64, turn: f64| {
            let (s, c) = ((z / self.p + turn) * std::f64::consts::TAU).sin_cos();
            let c = if self.left { -c } else { c };
            ([c, s], [-c, -s])
        };
        // The screw's own point has no crests to look at.
        let point = (0..steps).take_while(|&i| !self.solid(self.s, r, ways(bottom + i as f64 * spacing, 0.0).1, bottom + i as f64 * spacing)).count();
        let (bottom, steps) = (bottom + point as f64 * spacing, steps - point);
        let mut first = None;
        let mut last = 0;
        for i in 0..=steps {
            let z = bottom + i as f64 * spacing;
            let ((own_root, own_crest), (root, crest)) = (ways(z, 0.0), ways(z, turn));
            let part = |dir: [f64; 2]| solid_at(self.scene, k, self.scene.parts[self.s].pose.apply_point([off[0] + r * dir[0], off[1] + r * dir[1], z]));
            if self.solid(self.s, r, own_crest, z) && !part(crest) && !self.solid(self.s, r, own_root, z) && part(root) {
                // One station missed is a nick, as where another hole grazes this one: no break in the thread.
                if first.is_some() && i > last + 2 {
                    // A break in the runout allowed at either end is that end.
                    if i <= PER_TURN / 2 {
                        first = None;
                    } else if steps - last <= PER_TURN / 2 {
                        break;
                    } else {
                        return Err("Interrupted mating flanks. Check pitch and thread continuity.".into());
                    }
                }
                first.get_or_insert(i);
                last = i;
            }
        }
        // The candidate flank probe searches half a pitch on either side.
        // Allow that much runout only at the two ends of the overlap.
        let first = first.ok_or("No complementary flanks sampled.")?;
        if first > PER_TURN / 2 || steps - last > PER_TURN / 2 || last - first < PER_TURN {
            return Err("No continuous full turn across the overlap. Check pitch and engagement depth.".into());
        }
        Ok(super::Engagement {
            full_turns: (last - first) / PER_TURN,
            axial_coverage_mm: (last - first) as f64 * spacing,
            sample_spacing_mm: spacing,
            nylon_insert_mm: nylon.then_some(nylon_mm),
        })
    }
}

/// One screw's thread and seat findings, and its retained pairs.
fn screw(sc: &Probe, joint: &Screw, masked: &[usize], findings: &mut Vec<Finding>) -> Vec<(usize, usize)> {
    let (scene, s) = (sc.scene, sc.s);
    let name = |k: usize| scene.parts[k].name.as_str();
    let size = format!("M{}x{}", sc.d, sc.p);
    let mask_note = |k: usize| if masked.contains(&k) { " The contact zone masks interference here." } else { "" };
    let dz = 0.25 * sc.p;
    let own = &joint.profile.thread_zs;
    if own.is_empty() {
        let b = masked.first().copied().unwrap_or(s);
        findings.push(Finding::new("thread", s, b, false, format!("No {size} thread found on {}'s own shape, so its engagement is unchecked.{}", name(s), mask_note(b))));
        return Vec::new();
    }
    let Some(thread) = joint.thread else {
        let filled = |k: usize| own.iter().filter(|&&z| sc.in_core(k, z)).count();
        let (b, why) = match sc.near.iter().map(|&k| (filled(k), k)).max().filter(|f| f.0 > 0) {
            Some((n, k)) => (k, format!(" {} fills its core over {:.2} mm: no bore there.", name(k), n as f64 * joint.profile.dz)),
            None => (masked.first().copied().unwrap_or(s), String::new()),
        };
        findings.push(Finding::new("thread", s, b, false, format!("No tapped part or nut found on {}'s {size} thread.{why}{}", name(s), mask_note(b))));
        return Vec::new();
    };
    let (anchor, (bottom, engaged_top)) = (thread.part, thread.engaged_z);
    let nut = scene.parts[anchor].fastener.as_ref().filter(|f| f.kind == FastenerKind::Nut);
    let matches = nut.is_none_or(|n| n.thread_diameter_mm == Some(sc.d) && n.thread_pitch_mm == Some(sc.p));
    let off = thread.off[0].hypot(thread.off[1]);
    let turn = if let Bite::Full { turn: Some(turn) } = thread.bite { turn } else { 0.0 };
    let engagement = if let Bite::Apart { from } = thread.bite {
        Err(format!("No one turn of the screw is right for its thread and for the one in {}.", name(from)))
    } else if thread.jams() {
        Err("No turn of the screw puts it in the thread there. Check its pitch, hand and size.".to_string())
    } else if let Some(stated) = thread.stated {
        let as_stated = if thread.as_stated() {
            "It is to cut its own thread there, and stands in the hole that is stated"
        } else {
            "It is to cut its own thread there, and is not in the hole that is stated"
        };
        Err(format!("{as_stated}, Ø{:.2} mm: `fastener-fit` measures what it cuts, and no flanks are modelled.", stated.hole))
    } else if let (Bite::Grazed, Some(hole)) = (thread.bite, thread.hole) {
        Err(format!("Only its crests are in the wall of a Ø{:.2} mm hole: whether that holds is not known.", hole.dia))
    } else if thread.beside {
        Err(format!("It is drawn {off:.2} mm beside the axis of its thread there: whether that holds is not known."))
    } else if thread.bite == Bite::Unread {
        Err("The hole geometry does not establish how the thread holds.".to_string())
    } else if own.iter().any(|&z| (z < bottom - dz || z > engaged_top + dz) && sc.in_core(anchor, z)) {
        Err("Material enters the screw core.".to_string())
    } else if !matches || (nut.is_some() && thread.engaged_mm + dz < thread.available_mm) {
        Err("Nut size, pitch or coverage does not match.".to_string())
    } else if let Bite::Full { turn: None } = thread.bite {
        Err("A plain hole stands for the thread there, so no flanks are drawn to look at.".to_string())
    } else {
        // A nylon insert is no metal thread, so the record's stretch leaves it out: it is read from where the thread is in it.
        let nylon = nut.is_some_and(|n| n.has_nylon_insert);
        let ends = own.iter().filter(|&&z| nylon && sc.ringed(anchor, z)).fold((bottom, engaged_top), |(lo, hi), &z| (lo.min(z), hi.max(z)));
        sc.engagement(anchor, ends.0, ends.1, nylon, turn, thread.off)
    };
    let e = match engagement {
        Ok(e) => e,
        Err(why) => {
            findings.push(Finding::new("thread", s, anchor, false, format!("{} in {} ({size}). {why}{}", name(s), name(anchor), mask_note(anchor))));
            return Vec::new();
        }
    };
    let insert = match e.nylon_insert_mm {
        Some(mm) if mm > 0.0 => format!(
            " Its nylon insert overlaps the screw's thread over {mm:.3} mm, as a prevailing-torque lock does: not metal interference, and its locking torque is not checked."
        ),
        Some(_) => " The screw does not reach its nylon insert, so the nut does not lock.".to_string(),
        None => String::new(),
    };
    // How a screw is turned is nothing a design settles.
    let mut turned = if turn.abs() * sc.p > thread_play_mm(sc.p) { format!(" It is drawn {:.2} of a turn from that.", turn.abs()) } else { String::new() };
    if off > 0.5 * thread_play_mm(sc.p) {
        turned += &format!(" It is drawn {off:.2} mm beside it.");
    }
    let mut finding = Finding::new(
        "thread",
        s,
        anchor,
        true,
        format!(
            "Complementary {size} flanks sampled in {} over {} full turn(s), {:.3} mm axial span.{turned} Check required depth for the load.{insert}",
            name(anchor),
            e.full_turns,
            e.axial_coverage_mm
        ),
    );
    finding.engagement = Some(e);
    findings.push(finding);
    let r_in = sc.major + SEAT_INSET_MM;
    let layers = scene.layers(s).expect("a screw");
    let Some(seat) = layers.first().filter(|l| sc.head_seat && sc.bearing_r - SEAT_PROBE_MM > r_in && l.top == 0.0).map(|l| l.part) else {
        // A flush screw's bearing radius can come from a conservative bounding box.
        // Look for actual head material outside the thread before reporting a cone.
        let detail = if sc.head_seat {
            format!("Check the head seat or shoulder stop on {}. No part bears on its head face.", name(s))
        } else if joint.profile.is_countersunk {
            format!("Check the head seat on {}. Its countersunk head seats on a cone, which is not sampled.", name(s))
        } else {
            format!("{} appears to be a headless set screw. Check contact at its tip and whether it holds the intended part.", name(s))
        };
        findings.push(Finding::new("seat", s, anchor, false, detail));
        return Vec::new();
    };
    let intrusion = sc.near.iter().find_map(|&i| DIRS.iter().find(|&&dir| sc.solid(i, r_in, dir, SEAT_PROBE_MM) && sc.solid(s, r_in, dir, SEAT_PROBE_MM)).map(|&dir| (i, dir)));
    if let Some((i, dir)) = intrusion {
        let [x, y, z] = sc.world(r_in, dir, SEAT_PROBE_MM);
        findings.push(Finding::new("seat", s, i, false, format!("{} intrudes into the head at ({x:.3}, {y:.3}, {z:.3}) mm. Check seating depth and counterbore.", name(i))));
        return Vec::new();
    }
    // Down from the head, each on the next, to the part the thread is in.
    let mut stack = vec![layers[0]];
    stack.extend(layers.windows(2).take_while(|w| w[0].part != anchor && w[0].bottom > engaged_top && w[0].bottom - w[1].top <= 2.0 * SEAT_PROBE_MM).map(|w| w[1]));
    let last = stack[stack.len() - 1];
    if last.part != anchor {
        let [x, y, w] = sc.world(r_in, DIRS[0], last.bottom);
        let below = match layers.get(stack.len()).filter(|l| l.top >= engaged_top) {
            Some(next) => format!(" An axial gap of {:.3} mm follows, down to {}.", last.bottom - next.top, name(next.part)),
            None => " Nothing bears again before the engaged thread.".to_string(),
        };
        let at = format!(" Bearing stops under {} at ({x:.3}, {y:.3}, {w:.3}) mm, {:.3} mm below the head face.{below}", name(last.part), -last.bottom);
        findings.push(Finding::new("seat", s, last.part, false, format!("No continuous sampled bearing path from head to thread.{at} Check stack gaps and bearing faces.")));
        return Vec::new();
    }
    if let Some(spring) = &scene.spring_motion
        && let Some(layer) = stack.iter().find(|l| spring.between(name(s), name(l.part)))
    {
        findings.push(Finding::new("seat", s, layer.part, false, "Spring travel can change the clamped stack. Check the bearing path under load.".into()));
        return Vec::new();
    }
    findings.push(Finding::new(
        "seat",
        s,
        seat,
        true,
        format!("{} bears on {} within {SEAT_PROBE_MM} mm, with sampled bearing down to its thread in {}.", name(s), name(seat), name(anchor)),
    ));
    let mut ties = vec![(s, anchor)];
    for k in stack.iter().map(|l| l.part).filter(|&k| k != anchor) {
        ties.extend([(s, k), (k, anchor)]);
    }
    ties
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn run(src: &str) -> (AssemblyScene, Vec<Finding>, Vec<(usize, usize)>) {
        let scene = AssemblyScene::load_str(src, "joint.ink", Path::new(env!("CARGO_MANIFEST_DIR")), None).unwrap();
        let mut rows = Vec::new();
        let ties = inspect(&scene, &mut rows);
        (scene, rows, ties)
    }

    fn row<'a>(scene: &AssemblyScene, rows: &'a [Finding], kind: &str) -> &'a Finding {
        rows.iter()
            .find(|r| r.kind == kind)
            .unwrap_or_else(|| panic!("no {kind}: {:?}", rows.iter().map(|r| (r.kind, scene.parts[r.a].name.as_str(), r.evidence, r.detail.as_str())).collect::<Vec<_>>()))
    }

    /// A screw with no catalog record, its overlap hidden by a declared contact zone, is unknown.
    #[test]
    fn contact_masked_screw_without_a_record_is_unknown() {
        let src = r#"(import "std")
            (body block (shape (move (box 8 8 5) 0 0 -2.5)))
            (body peg (shape (move (cylinder-z 1.5 8) 0 0 -2)))
            (assembly root (instance b block) (instance s peg)
              (contact s b (move (cylinder-z 2 10) 0 0 -2)))"#;
        let (scene, rows, ties) = run(src);
        let r = row(&scene, &rows, "contact");
        assert!(!r.evidence && r.detail.contains("contact zone") && ties.is_empty());
    }
}
