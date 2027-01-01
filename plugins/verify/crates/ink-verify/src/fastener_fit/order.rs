//! Which parts over a screw's head can go on after it is driven.
//!
//! A cover, a bed sheet or a carriage over a rail's screws stands over a head without trapping it: the
//! screw is driven first. A part cannot go on later where the screw holds it (a bracket's own overhang
//! is on as soon as the bracket is), where it is trapped by the screw and all the screw holds, where
//! doing so ends with a screw that cannot be driven, or where nothing touches it at all. Otherwise
//! that order is named with what the model leaves open about it, never proven.

use super::{Block, Corridor, FastenerFitOptions};
use crate::fastener::{FastenerKind, ThreadZones};
use crate::narrowphase::{NarrowphaseOptions, pair_query};
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, ThreadedReceiverKind};
use crate::swept::{Budget, check_swept_with_budget};
use crate::types::{Aabb, PrecisionPreset, SweptOptions, SweptPath};
use ink::v3::{direction, dot, scale};
use ink_core::V3;
use ink_core::eval::Ctx;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::{Mutex, OnceLock};

/// Parts closer than this touch, as `retention` takes them to.
const TOUCH_MM: f64 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lift {
    Clear,
    Blocked,
    /// The part, or just the flexible wire, might lift.
    Open,
    /// One of the rigid fittings has no established way out.
    UnsettledEnd,
}

#[derive(Clone)]
pub(super) enum After {
    Possible(String),
    /// The guide too small for any free end, if one was identified.
    Unsettled(Option<String>),
}

#[derive(Clone)]
enum Feed {
    Clear,
    FittingsOnly,
    Stopped(String),
    Unsettled,
}

type Later = Result<After, String>;

pub(super) struct Order<'a> {
    scene: &'a AssemblyScene,
    /// Per part, its unit: the bodies of one bought unit go on together.
    unit: Vec<usize>,
    /// Per unit, the screws holding a part of it.
    held_by: FxHashMap<usize, Vec<usize>>,
    /// Answers of [`Order::later`], by screw and part.
    known: Mutex<FxHashMap<(usize, usize, bool), Later>>,
    /// Per installed wire, feeding it past every part at the loaded pose. A lift that
    /// excludes what a particular screw holds has to ask its own question.
    feeds: Vec<OnceLock<Feed>>,
    /// Per screw, the units it holds, and the parts over its head.
    holds: FxHashMap<usize, Vec<usize>>,
    over: FxHashMap<usize, Vec<Block>>,
    /// Per screw, the parts it holds that it slides into as it is, unturned: from the side (its head in an
    /// extrusion's slot), or straight in with its head in a pocket of its own shape, a nut turned on its end.
    /// It needs no round way in past them.
    aside: FxHashMap<usize, Vec<usize>>,
}

impl crate::scene::WireRun {
    fn free(&self) -> &[Vec<usize>] {
        &self.fittings[usize::from(!self.supplier.is_empty())..]
    }
}

impl<'a> Order<'a> {
    pub(super) fn new(scene: &'a AssemblyScene, screws: &[usize], want: impl Fn(usize) -> bool + Sync, opts: &FastenerFitOptions) -> Option<Self> {
        let (poses, boxes): (Vec<_>, Vec<_>) = scene.parts.iter().map(|p| (p.pose, p.world_aabb)).unzip();
        // A clear approach needs no assembly order. Only an obstruction can
        // require measuring what every other screw holds, chosen or not.
        let blocks = |s| Corridor::of(scene, s, opts).blocks(scene, &poses, &boxes, &scene.ctx);
        let found: Vec<_> = screws.par_iter().map(|&s| want(s).then(|| blocks(s))).collect();
        if found.iter().flatten().all(Vec::is_empty) {
            return None;
        }
        super::prepare_shapes(scene, screws.iter().zip(&found).filter_map(|(s, over)| over.is_none().then_some(s)), opts);
        let unit = crate::spatial::retention::components(scene.parts.len(), crate::spatial::retention::unit_bonds(scene));
        let read: Vec<(usize, Vec<usize>)> = screws
            .par_iter()
            .map(|s| {
                // One known to hold in nothing holds nothing on; one not known to may.
                let loose = scene.screw(*s).is_some_and(|j| j.holds() == Some(false));
                let mut holds: Vec<usize> = if loose { Vec::new() } else { scene.round(*s).into_iter().flatten().map(|r| unit[r.0]).collect() };
                holds.sort_unstable();
                holds.dedup();
                (*s, holds)
            })
            .collect();
        let feeds = scene.wires.iter().map(|_| OnceLock::new()).collect();
        let mut out = Self {
            scene,
            unit,
            feeds,
            held_by: FxHashMap::default(),
            holds: FxHashMap::default(),
            over: FxHashMap::default(),
            aside: FxHashMap::default(),
            known: Mutex::default(),
        };
        for (s, holds) in read {
            for &u in &holds {
                out.held_by.entry(u).or_default().push(s);
            }
            out.holds.insert(s, holds);
        }
        let read: Vec<(Vec<Block>, Vec<usize>)> = screws
            .par_iter()
            .zip(found)
            .map(|(s, over)| {
                let mut over = over.unwrap_or_else(|| blocks(*s));
                // A head in a pocket of its own shape fits it closely all the way out, which takes longer to prove. The
                // pocket holds the head still, so it is a way in only where a nut is turned instead.
                let evals = if out.on_a_nut(*s) { 2_000_000 } else { 50_000 };
                let aside = over
                    .iter()
                    .filter(|b| !b.tool && out.holds[s].contains(&out.unit[b.part]) && out.comes_off(*s, b.part, &[*s], evals) == Lift::Clear)
                    .map(|b| b.part)
                    .collect::<Vec<_>>();
                over.retain(|b| b.tool || !aside.contains(&b.part));
                (over, aside)
            })
            .collect();
        for (&s, (over, aside)) in screws.iter().zip(read) {
            out.over.insert(s, over);
            out.aside.insert(s, aside);
        }
        Some(out)
    }

    /// What stands in screw `s`'s way at `poses`, nearest first.
    pub(super) fn blocks(&self, corridor: &Corridor, poses: &[RigidTransform], boxes: &[Aabb], ctx: &Ctx) -> Vec<Block> {
        let mut found = corridor.blocks(self.scene, poses, boxes, ctx);
        found.retain(|b| b.tool || !self.aside[&corridor.s].contains(&b.part));
        found
    }

    /// The parts over screw `s`'s head, nearest first.
    pub(super) fn over(&self, s: usize) -> &[Block] {
        self.over.get(&s).map_or(&[], Vec::as_slice)
    }

    /// Whether part `b`, over screw `s`'s head, can go on after it: what the model leaves open about
    /// that (`""` for nothing), `Unsettled` for an unresolved wire, or why it cannot.
    pub(super) fn later(&self, s: usize, block: &Block) -> Later {
        let (b, keyed) = (block.part, block.keyed);
        if let Some(known) = self.known.lock().expect("no panic holds it").get(&(s, b, keyed)) {
            return known.clone();
        }
        let found = self.find_later(s, b, keyed);
        self.known.lock().expect("no panic holds it").insert((s, b, keyed), found.clone());
        found
    }

    fn find_later(&self, s: usize, b: usize, keyed: bool) -> Later {
        let parts = &self.scene.parts;
        // A wiring's cable tie is pulled shut round its wires after all else is on, and cut off to come away.
        if self.scene.ties.get(b) == Some(&true) {
            return Ok(After::Possible(String::new()));
        }
        let wire = self.scene.wires.iter().zip(&self.feeds).find(|(w, _)| w.bodies.contains(&b));
        // A joint may carry a part clear. It does not let a plug pass a guide.
        let relative_motion = parts[b].is_moving != parts[s].is_moving;
        let fitted = wire.is_some_and(|(w, _)| w.free().iter().all(|end| !end.is_empty()));
        if relative_motion && !fitted {
            return Ok(After::Possible(if parts[s].is_moving { "still while the screw moves" } else { "moving while the screw is still" }.into()));
        }
        let (name, u) = (|k: usize| parts[k].name.as_str(), self.unit[b]);
        let holds = &self.holds[&s];
        if holds.contains(&u) {
            return Err(format!("'{}' holds it, so it is there first", name(s)));
        }
        // A screw the part leaves its driver a hole to can be put in loose and driven through it.
        // Else, a screw `t` joining a part that goes on after `s` to something `s` holds is driven after `s`
        // too, when all `s` holds is there. What stands over `t` goes on later still, and so on round,
        // until one of them stands under a part `s` holds. (A screw in the late part alone is driven
        // on the bench, before it goes on; one under a part it holds itself is its own error.)
        let mut late = vec![(u, b)];
        for i in 0.. {
            let Some(&(v, part)) = late.get(i).filter(|_| !keyed) else { break };
            for &t in self.held_by.get(&v).into_iter().flatten().filter(|&&t| t != s && self.holds[&t].iter().any(|h| holds.contains(h))) {
                for k in self.over(t).iter().filter(|b| !b.keyed).map(|b| b.part).filter(|&k| !self.holds[&t].contains(&self.unit[k])) {
                    if holds.contains(&self.unit[k]) {
                        let round = if i == 0 { String::new() } else { format!(": a ring of {} parts, each over the next one's screw", i + 2) };
                        return Err(format!("'{}', which holds '{}', would then be out of reach under '{}'{round}", name(t), name(part), name(k)));
                    }
                    if !late.iter().any(|&(l, _)| l == self.unit[k]) {
                        late.push((self.unit[k], k));
                    }
                }
            }
        }
        if !self.touched(b) {
            return Err("nothing touches it, so the model does not say how it goes on".into());
        }
        let held: Vec<usize> = holds.iter().flat_map(|&u| self.members(u)).chain([s]).collect();
        let off = self.comes_off(s, b, &held, 20_000);
        let needs_feed = matches!(off, Lift::Blocked | Lift::UnsettledEnd);
        if let Some((run, feed)) = wire {
            // A lift asks only about the screw and what it holds. A separate guide
            // still has to go over a free end, even if it goes on after the plate.
            if needs_feed || fitted {
                let result = if needs_feed {
                    // Compute outside the lock. Building a shape's octree can run another
                    // screw on this worker, asking about this very wire.
                    feed.get().cloned().unwrap_or_else(|| {
                        let result = self.threads(run, &[]);
                        feed.get_or_init(|| result).clone()
                    })
                } else {
                    self.threads(run, &held)
                };
                match result {
                    Feed::FittingsOnly => {
                        return Ok(After::Possible("the rigid fittings clear a straight pull past nearby obstacles at the loaded pose, but cable flex is unverified".into()));
                    }
                    Feed::Clear if needs_feed => return Ok(After::Possible("one end clears the wire's route at the loaded pose".into())),
                    Feed::Stopped(guide) if off == Lift::Blocked && !relative_motion => return Err(format!("the wire cannot lift clear, and no free end fits through {guide}")),
                    Feed::Stopped(guide) => return Ok(After::Unsettled(Some(guide))),
                    Feed::Unsettled => return Ok(After::Unsettled(None)),
                    Feed::Clear => {}
                }
            }
        } else if needs_feed {
            return Err(format!("it does not come off past '{}' and what that holds", name(s)));
        }
        let open = [(off == Lift::Open, "whether it comes off past the screw is not settled"), (!self.held_by.contains_key(&u), "nothing shows how it is fixed")];
        Ok(After::Possible(open.iter().filter(|o| o.0).map(|o| o.1).collect::<Vec<_>>().join(", and ")))
    }

    /// Feed a free end along the wire's whole route, including every hold and the stretches
    /// inside a chain. A ball enclosing the smaller free fitting must clear that same route.
    fn threads(&self, wire: &crate::scene::WireRun, lifted_past: &[usize]) -> Feed {
        let scene = self.scene;
        let parts = &scene.parts;
        let radius = |end: &[usize]| {
            let bounds = end.iter().map(|&k| parts[k].world_aabb).reduce(|a, b| a.union(&b));
            bounds.map_or(wire.radius, |b| 0.5 * b.diag())
        };
        let free = wire.free();
        // When the source lifts too, a separate guide could go over that end.
        // Count the whole purchased unit, including bodies outside the port.
        let source = (!lifted_past.is_empty() && !wire.supplier.is_empty()).then(|| wire.supplier.iter().flat_map(|&k| self.members(self.unit[k])).collect::<Vec<_>>());
        let ends = || free.iter().chain(source.as_ref());
        let r = ends().map(|end| radius(end)).fold(f64::INFINITY, f64::min);
        let extra = (r - wire.radius).max(0.0);
        let opts = NarrowphaseOptions { max_dist_mm: extra, precision: PrecisionPreset::Metrology };
        let mut close = Vec::new();
        let mut disk_radius = None;
        // Only a single span between sockets facing the same way can use a straight pull.
        let mut pull = match wire.pins {
            [Some(a), Some(b)] if !lifted_past.is_empty() && wire.bodies.len() == 1 => {
                let pins = [a, b].map(|(k, pin)| parts[k].pose.compose(&pin));
                let [u, v] = pins.map(|p| p.apply_vec([0.0, 0.0, 1.0]));
                (u == v).then_some((pins, u))
            }
            _ => None,
        };
        for &k in &wire.bodies {
            let a = &parts[k];
            let reach = a.world_aabb.expand(extra);
            for b in parts {
                let j = b.id;
                if reach.intersect(&b.world_aabb).is_none() || b.tie || wire.bodies.contains(&j) || lifted_past.contains(&j) {
                    continue;
                }
                let at_end = [wire.bodies.first(), wire.bodies.last()];
                if (0..2).any(|i| at_end[i] == Some(&k) && wire.fittings[i].contains(&j)) {
                    continue;
                }
                let obstacle = &scene.shapes[b.shape_id];
                let pins = wire.pins.iter().zip(at_end).filter_map(|(p, end)| {
                    let (id, pin) = (*p)?;
                    (id == j && end == Some(&k)).then_some(pin)
                });
                // A loop can land both ends on this body. Keep both contacts in the same cut.
                let clipped = past_pins(scene, obstacle, pins, r + wire.radius);
                let obstacle = clipped.as_ref().unwrap_or(obstacle);
                let path = &scene.shapes[a.shape_id];
                let q = pair_query(path, &a.pose, obstacle, &b.pose, &scene.ctx, &opts);
                if q.lower_bound_mm >= extra {
                    continue;
                }
                close.push(j);

                let disk = *disk_radius.get_or_insert_with(|| {
                    ends().map(|end| end.iter().map(|&f| disk(&scene.shapes[parts[f].shape_id], &scene.ctx)).fold(0.0, f64::max)).fold(f64::INFINITY, f64::min)
                });
                pull = pull.filter(|&(pins, _)| self.lead_follows_pins(k, j, pins));
                if disk <= wire.radius {
                    // The ball was not proven clear and the disk is too small to prove a stop.
                    // Once a straight pull is out too, no later obstacle can change the answer.
                    if pull.is_none() {
                        return Feed::Unsettled;
                    }
                    continue;
                }
                // Look along each terminal axis for a closed rim actually pierced by the
                // route. A bend can leave that axis: absence of a witness decides nothing.
                for (part, pin) in wire.pins.iter().flatten() {
                    let at = parts[*part].pose.compose(pin);
                    let relative = at.inverse().compose(&b.pose);
                    let along = at.apply_vec([0.0, 0.0, 1.0]);
                    let to = ink::v3::sub(b.world_aabb.center(), at.t);
                    let middle = dot(to, along);
                    let extent = 0.5 * b.world_aabb.diag();
                    let lo = (middle - extent).max(0.0);
                    let hi = middle + extent;
                    if hi <= lo {
                        continue;
                    }
                    let steps = ((hi - lo) / wire.radius).clamp(1.0, 512.0) as usize;
                    for i in 0..steps {
                        let z = lo + (hi - lo) * (i as f64 + 0.5) / steps as f64;
                        let centre = at.apply_point([0.0, 0.0, z]);
                        if !(scene.shapes[b.shape_id].eval_world(centre, &b.pose, &scene.ctx) > 0.0 && path.eval_world(centre, &a.pose, &scene.ctx) < 0.0) {
                            continue;
                        }
                        // A thin eyelet can end inside the fitting's disk.
                        if [disk, (disk + wire.radius) * 0.5].into_iter().any(|r| solid_ring(obstacle, &scene.ctx, &relative, z, r, r)) {
                            return Feed::Stopped(format!("the guide on '{}' at ({:.2}, {:.2}, {:.2}) mm at t = {} s", b.name, centre[0], centre[1], centre[2], scene.ctx.t));
                        }
                    }
                }
            }
        }
        if close.is_empty() {
            Feed::Clear
        } else if pull.is_some_and(|(_, u)| self.fittings_pull_through(wire, lifted_past, &close, u)) {
            Feed::FittingsOnly
        } else {
            Feed::Unsettled
        }
    }

    // A flexible lead may rest against a wide guide. When the sockets face
    // the same way, check the actual rigid fittings straight out past every
    // close guide as well as the plate. This says nothing about cable flex.
    fn fittings_pull_through(&self, wire: &crate::scene::WireRun, held: &[usize], close: &[usize], direction: V3) -> bool {
        let scene = self.scene;
        let parts = &scene.parts;
        let mut ends: Vec<usize> = wire.fittings.iter().flatten().copied().chain(wire.supplier.iter().flat_map(|&k| self.members(self.unit[k]))).collect();
        ends.sort_unstable();
        ends.dedup();
        let placed: Vec<usize> = held.iter().chain(close).copied().collect();
        let bounds = |ks: &[usize]| ks.iter().map(|&k| parts[k].world_aabb).reduce(|a, b| a.union(&b)).unwrap();
        let names = |ks: &[usize]| ks.iter().map(|&k| parts[k].name.clone()).collect::<Vec<_>>();
        let travel_mm = travel_past(&bounds(&ends), &bounds(&placed), direction);
        let path = SweptPath::Linear { direction, travel_mm };
        let opts = SweptOptions { at_time_s: scene.ctx.t, precision: PrecisionPreset::Fine, ..SweptOptions::default() };
        let budget = Budget { max_evals: 2_000_000, decide: true, ..Budget::full() };
        check_swept_with_budget(scene, &names(&ends), Some(&names(&placed)), &path, &opts, budget, &ThreadZones::new(scene)).is_ok_and(|r| r.passed)
    }

    // The plug sweep is relevant only if the cable uses the same opening.
    // Below the top of this guide, separate the two legs by the mid-plane
    // between the pins. Bound every slice of each leg all the way to its pin
    // axis. A remote eyelet on the same part cannot be ignored just because
    // the part's box also contains the pin.
    fn lead_follows_pins(&self, body: usize, guide: usize, pins: [RigidTransform; 2]) -> bool {
        let scene = self.scene;
        let (a, b) = (&scene.parts[body], &scene.parts[guide]);
        let (lead, eye) = (&scene.shapes[a.shape_id], &scene.shapes[b.shape_id]);
        if !lead.bounds_proven || !eye.bounds_proven {
            return false;
        }
        let frame = pins[0].inverse();
        let (wire_at, eye_at) = (frame.compose(&a.pose), frame.compose(&b.pose));
        let other = frame.apply_point(pins[1].t);
        let k = usize::from(other[1].abs() > other[0].abs());
        let mid = other[k] * 0.5;
        let mut region = wire_at.apply_aabb(&lead.local_aabb);
        region.hi[2] = region.hi[2].min(eye_at.apply_aabb(&eye.local_aabb).hi[2]);
        if mid == 0.0 || !region.is_valid() {
            return false;
        }
        let mut stack = vec![region];
        let mut slots = Vec::new();
        for _ in 0..20_000 {
            let Some(cell) = stack.pop() else { return true };
            if lead.eval_world_interval(&cell.to_intervals(), &wire_at, &scene.ctx, &mut slots).lo > 0.0 {
                continue;
            }
            if cell.hi[k] < mid || cell.lo[k] > mid {
                let axis = if (cell.lo[k] > mid) == (mid > 0.0) { other } else { [0.0; 3] };
                let mut span = cell;
                for i in 0..2 {
                    span.lo[i] = span.lo[i].min(axis[i]);
                    span.hi[i] = span.hi[i].max(axis[i]);
                }
                if eye.eval_world_interval(&span.to_intervals(), &eye_at, &scene.ctx, &mut slots).lo > 0.0 {
                    continue;
                }
            }
            let size = cell.extents();
            let i = (0..3).max_by(|&i, &j| size[i].total_cmp(&size[j])).unwrap();
            let cut = cell.center()[i];
            if cut <= cell.lo[i] || cut >= cell.hi[i] {
                return false;
            }
            let (mut left, mut right) = (cell, cell);
            left.hi[i] = cut;
            right.lo[i] = cut;
            stack.extend([left, right]);
        }
        false
    }

    /// Does screw `s` go into a loose nut, one that can be turned while the screw stays still?
    fn on_a_nut(&self, s: usize) -> bool {
        let parts = &self.scene.parts;
        let turns = |p: &crate::scene::PlacedPart| {
            p.fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut) && !matches!(p.receiver_kind, Some(ThreadedReceiverKind::TNut | ThreadedReceiverKind::ClinchNut))
        };
        self.scene.round(s).into_iter().flatten().any(|r| turns(&parts[r.0]))
    }

    fn members(&self, u: usize) -> Vec<usize> {
        (0..self.unit.len()).filter(|&k| self.unit[k] == u).collect()
    }

    fn touched(&self, b: usize) -> bool {
        let parts = &self.scene.parts;
        let opts = NarrowphaseOptions { max_dist_mm: TOUCH_MM, precision: PrecisionPreset::Draft };
        self.members(self.unit[b]).into_iter().any(|m| {
            let (a, reach) = (&parts[m], parts[m].world_aabb.expand(TOUCH_MM));
            (0..parts.len()).filter(|&k| self.unit[k] != self.unit[b] && parts[k].world_aabb.intersect(&reach).is_some()).any(|k| {
                pair_query(&self.scene.shapes[a.shape_id], &a.pose, &self.scene.shapes[parts[k].shape_id], &parts[k].pose, &self.scene.ctx, &opts).upper_bound_mm <= TOUCH_MM
            })
        })
    }

    /// Does `b`'s unit slide straight off, along screw `s`'s axis or one of its own, clear of `placed`? An open
    /// question about lifting a flexible run must not stand in for clearance of its rigid ends.
    fn comes_off(&self, s: usize, b: usize, placed: &[usize], evals: usize) -> Lift {
        let parts = &self.scene.parts;
        let names = |ks: &[usize]| ks.iter().map(|&k| parts[k].name.clone()).collect::<Vec<_>>();
        let mut moving = self.members(self.unit[b]);
        // Lifting just the insulation through a hole leaves its plugs behind.
        let mut ends = Vec::new();
        if let Some(wire) = self.scene.wires.iter().find(|w| w.bodies.contains(&b)) {
            moving.extend(wire.bodies.iter().chain(wire.fittings.iter().flatten()).copied());
            // A supplied lead cannot be lifted off its source, even on a straight path.
            for &part in &wire.supplier {
                moving.extend(self.members(self.unit[part]));
            }
            if moving.iter().any(|m| placed.contains(m)) {
                return Lift::Blocked;
            }
            moving.sort_unstable();
            moving.dedup();
            ends.extend(moving.iter().copied().filter(|k| !wire.bodies.contains(k)));
        }
        let boxed = |ks: &[usize]| ks.iter().map(|&k| parts[k].world_aabb).reduce(|a, b| a.union(&b)).expect("not empty");
        let (from, past) = (boxed(&moving), boxed(placed));
        let ways = std::iter::once(parts[s].pose.apply_vec([0.0, 0.0, 1.0]))
            .chain([[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]].map(|v| parts[b].pose.apply_vec(v)));
        let opts = SweptOptions { at_time_s: self.scene.ctx.t, precision: PrecisionPreset::Draft, ..SweptOptions::default() };
        let zones = ThreadZones::new(self.scene);
        // A way out at a glance settles it; only what is left open is asked again in full.
        let mut open: Vec<(V3, f64)> = Vec::new();
        for u in ways.filter_map(direction) {
            if !open.iter().any(|(v, _)| dot(*v, u) > 1.0 - 1e-6) {
                open.push((u, travel_past(&from, &past, u)));
            }
        }
        let mut touching = Vec::new();
        for max_evals in [2_000, evals] {
            let mut left = Vec::new();
            for (direction, travel_mm) in open {
                let budget = Budget { max_evals, decide: true, ..Budget::full() };
                let path = SweptPath::Linear { direction, travel_mm };
                let lift = |ks: &[usize], opts: &SweptOptions, budget| check_swept_with_budget(self.scene, &names(ks), Some(&names(placed)), &path, opts, budget, &zones);
                let result = lift(&moving, &opts, budget);
                match result {
                    Ok(ref r) if r.status == "blocked" && r.failure_t_mm.is_some_and(|t| t > 0.0) => {}
                    Ok(ref r) if r.status == "blocked" => touching.push((direction, travel_mm)),
                    _ if max_evals == evals || result.as_ref().is_ok_and(|r| r.passed) => {
                        // Keep the usual conditional order for the wire itself, but a draft lift
                        // cannot settle a tight fit. Check all rigid ends in that same direction.
                        if !ends.is_empty() {
                            let fine = SweptOptions { precision: PrecisionPreset::Fine, ..opts.clone() };
                            let thorough = Budget { max_evals: 2_000_000, ..budget };
                            if !lift(&ends, &fine, thorough).is_ok_and(|r| r.passed) {
                                return Lift::UnsettledEnd;
                            }
                        }
                        return if result.is_ok_and(|r| r.passed) { Lift::Clear } else { Lift::Open };
                    }
                    _ => left.push((direction, travel_mm)),
                }
            }
            open = left;
        }
        // Parts drawn a hair into each other stop every way at once: there only running deeper in counts.
        if touching.into_iter().all(|(u, travel)| self.runs_deeper(&moving, placed, u, travel)) {
            Lift::Blocked
        } else if ends.is_empty() {
            Lift::Open
        } else {
            Lift::UnsettledEnd
        }
    }

    /// Is one of `moving` deeper in one of `placed`, somewhere on its straight way along `u`, than at rest?
    fn runs_deeper(&self, moving: &[usize], placed: &[usize], u: V3, travel: f64) -> bool {
        let opts = NarrowphaseOptions { precision: PrecisionPreset::Draft, max_dist_mm: 0.0 };
        let depth = |m: usize, k: usize, by: f64| {
            let (a, b) = (&self.scene.parts[m], &self.scene.parts[k]);
            let pose = RigidTransform::from_translation(scale(u, by)).compose(&a.pose);
            let (sa, sb) = (&self.scene.shapes[a.shape_id], &self.scene.shapes[b.shape_id]);
            pose.apply_aabb(&sa.local_aabb).intersect(&b.world_aabb).map_or(0.0, |_| pair_query(sa, &pose, sb, &b.pose, &self.scene.ctx, &opts).max_penetration_mm)
        };
        moving.iter().any(|&m| {
            placed.iter().any(|&k| {
                let rest = depth(m, k, 0.0);
                std::iter::successors(Some(0.5), |by| Some(by * 1.5)).take_while(|&by| by < travel).any(|by| depth(m, k, by) > rest + 0.2)
            })
        })
    }
}

/// An enclosing ball proves clearance only. To rule out threading, look for the converse:
/// a solid disk inside every free fitting, and a smaller closed rim in the way on the wire.
/// Each sector below covers its full angle and (for the disk) every radius out to the edge.
fn solid_ring(shape: &crate::scene::LocalShape, ctx: &Ctx, pose: &RigidTransform, z: f64, inner: f64, outer: f64) -> bool {
    use ink_core::graph::UnOp::{Cos, Sin};
    use ink_core::interval::{I, mul_o, un};
    const STEP: f64 = std::f64::consts::TAU / 128.0;
    let mut slots = Vec::new();
    (0..128).all(|i| {
        let angle = I::new(i as f64 * STEP, (i + 1) as f64 * STEP);
        let r = I::new(inner, outer);
        let cell = [mul_o(r, un(Cos, angle)), mul_o(r, un(Sin, angle)), I::point(z)];
        shape.eval_world_interval(&cell, pose, ctx, &mut slots).hi < 0.0
    })
}

/// A lower bound on the radius of a disk through the middle of a fitting. No assumption
/// that the fitting is round, or that its box is tight.
fn disk(shape: &crate::scene::LocalShape, ctx: &Ctx) -> f64 {
    let b = shape.local_aabb;
    let at = RigidTransform::from_translation(scale(b.center(), -1.0));
    let (mut lo, mut hi) = (0.0, b.diag() / 2.0);
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        if solid_ring(shape, ctx, &at, 0.0, 0.0, mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The wire may touch a pin, and a plug may sit against its face. Cut away only the
/// material behind that face within reach of the end ball. A guide on the same part
/// farther up the wire is still an obstacle.
fn past_pins(scene: &AssemblyScene, shape: &crate::scene::LocalShape, pins: impl Iterator<Item = RigidTransform>, radius: f64) -> Option<crate::scene::LocalShape> {
    use ink_core::graph::{UnOp, Var};
    use ink_core::interval::I;
    use ink_core::tape::Tape;
    use std::sync::Arc;

    // Prove the whole front of the cut empty before making it. When this cannot be
    // established, test the unmodified socket instead.
    let tol = PrecisionPreset::Metrology.tol_mm();
    let across = I::new(-radius, radius);
    let front = [across, across, I::new(tol, radius)];
    let mut pins = pins.filter(|pin| shape.eval_world_interval(&front, &pin.inverse(), &scene.ctx, &mut Vec::new()).lo > 0.0).peekable();
    pins.peek()?;
    let fields = scene.fields.as_ref()?;
    let mut g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
    let mut rest = *fields.shapes.get(shape.id)?;
    let r = g.constant(radius);
    for pin in pins {
        let mut squared = g.constant(0.0);
        for (i, v) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            let (x, o) = (g.var(v), g.constant(pin.t[i]));
            let d = g.sub(x, o);
            let dd = g.un(UnOp::Square, d);
            squared = g.add(squared, dd);
        }
        let length = g.un(UnOp::Sqrt, squared);
        let cut = g.sub(r, length);
        rest = g.max(rest, cut);
    }
    let tape = Arc::new(Tape::new(&g, rest));
    Some(crate::scene::LocalShape::new(shape.id, shape.label.clone(), tape, shape.local_aabb, shape.bounds_proven, shape.depends_on_t))
}

/// How far `moving` goes along `u` before its box is past `rest`'s.
fn travel_past(moving: &Aabb, rest: &Aabb, u: V3) -> f64 {
    let along = |b: &Aabb, far: bool| (0..3).map(|c| if (u[c] > 0.0) == far { b.hi[c] * u[c] } else { b.lo[c] * u[c] }).sum::<f64>();
    (along(rest, true) - along(moving, false)).max(1.0)
}
