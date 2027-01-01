mod bodies;
mod friction;
mod paths;
mod relations;
mod wires;

pub use paths::riding;
pub(crate) use paths::{carried, joint_axis};
pub(super) use paths::{path_frame, rides};

use self::bodies::{MovingItem, compile_bodies};
use self::paths::{ParamDeps, carried_length_invariant, depends_param, links_of, reads_t_besides, rides_in};
use self::relations::{compile_couplings, compile_loads, finalize_reactions};
use super::bodies::path_numbers;
use super::kinematics::nums;
use super::sampling::Tracker;
use super::{Actuator, Coordinate, Model, NO_MASS, Num, Reaction, Sets, Speed, States};
use ink_carried::Carried;
use ink_core::graph::{Graph, NodeId, Var};
use ink_lang::view::ModelView;
use ink_lang::{Doc, InkError, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Keep each body, load and command with the coordinates it can drive until
/// finalization has joined the coordinates that exchange effort. Transmission
/// inputs without a local owner apply to the whole mechanism.
#[derive(Default)]
struct Inputs {
    separate: bool,
    nodes: Vec<NodeId>,
    by_axis: Vec<(std::ops::Range<usize>, Vec<usize>)>,
}

impl Inputs {
    fn add(&mut self, along: &[usize], nodes: impl IntoIterator<Item = NodeId>) {
        let start = self.nodes.len();
        self.nodes.extend(nodes);
        if self.separate {
            self.by_axis.push((start..self.nodes.len(), along.to_vec()));
        }
    }

    fn for_drive(&self, drive: &Actuator) -> Vec<NodeId> {
        let mut nodes = Vec::new();
        for (range, along) in &self.by_axis {
            if along.is_empty() || along.iter().any(|k| drive.coupled.contains(k)) {
                nodes.extend_from_slice(&self.nodes[range.clone()]);
            }
        }
        let shared = self.by_axis.last().map_or(0, |(range, _)| range.end);
        nodes.extend_from_slice(&self.nodes[shared..]);
        nodes
    }
}

struct AlongCache {
    deps: ParamDeps,
    eps: Vec<u32>,
    solved: Vec<u32>,
    along_nodes: RefCell<HashMap<NodeId, Vec<usize>>>,
    changes_nodes: RefCell<HashMap<NodeId, bool>>,
}

impl AlongCache {
    fn new(deps: ParamDeps, eps: Vec<u32>, solved: Vec<u32>) -> Self {
        Self { deps, eps, solved, along_nodes: RefCell::new(HashMap::new()), changes_nodes: RefCell::new(HashMap::new()) }
    }

    fn along_of(&self, d: &Doc, n: NodeId) -> Vec<usize> {
        self.along_nodes
            .borrow_mut()
            .entry(n)
            .or_insert_with(|| {
                let solves = d.solves_read(&[n]);
                (0..self.eps.len())
                    .filter(|&k| self.deps.reads(&d.g, n, self.eps[k]) || solves.iter().any(|&i| d.solves[i].reads.contains(&(self.eps[k] as usize))))
                    .collect::<Vec<_>>()
            })
            .clone()
    }

    fn along_all(&self, d: &Doc, ns: &[NodeId]) -> Vec<usize> {
        let mut along: Vec<usize> = ns.iter().flat_map(|&e| self.along_of(d, e)).collect();
        along.sort_unstable();
        along.dedup();
        along
    }

    fn changes(&self, g: &Graph, n: NodeId) -> bool {
        *self.changes_nodes.borrow_mut().entry(n).or_insert_with(|| g.depends_on_t(n) || self.deps.reads_any(g, n, |k| self.solved.contains(&k) || self.eps.contains(&k)))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Purpose {
    Full,
    Springs,
    Partial,
    EffortCheck,
}

impl Model {
    // Only return the structural refusals. No numerical query may see a mechanism
    // without its rigid moments.
    pub(crate) fn check_efforts(v: &mut ModelView, gravity: [f64; 3]) -> Result<Vec<(String, crate::providers::EffortCheck)>, InkError> {
        let (model, ()) = Self::compile_in(v, "root", gravity, &[], true, Purpose::EffortCheck, |_, _, _| ())?;
        Ok(model.actuators.iter().enumerate().map(|(i, a)| (a.path.clone(), model.effort_check(i))).collect())
    }

    pub fn compile(v: &mut ModelView, target: &str, gravity: [f64; 3], wanted: &[String], claimed: bool) -> Result<Model, InkError> {
        Model::compile_in(v, target, gravity, wanted, claimed, Purpose::Full, |_, _, _| ()).map(|(model, ())| model)
    }

    pub fn compile_partial(v: &mut ModelView, target: &str, gravity: [f64; 3], wanted: &[String], claimed: bool) -> Result<Model, InkError> {
        Model::compile_in(v, target, gravity, wanted, claimed, Purpose::Partial, |_, _, _| ()).map(|(model, ())| model)
    }

    pub(super) fn compile_in<T>(
        v: &mut ModelView,
        target: &str,
        gravity: [f64; 3],
        wanted: &[String],
        claimed: bool,
        purpose: Purpose,
        joint_derivatives: impl FnOnce(&mut ModelView, &[u32], Vec<(String, ink_lang::Joint)>) -> T,
    ) -> Result<(Model, T), InkError> {
        let kinematic = matches!(purpose, Purpose::Partial | Purpose::EffortCheck);
        let sprung = purpose == Purpose::Springs;
        let items = v.doc.items(target).map_err(InkError::msg)?;
        let coords = v.doc.coords.clone();
        let mut joints: Vec<(String, ink_lang::Joint)> = Vec::new();
        for l in items.iter().flat_map(|it| &it.links) {
            if let Some(j) = &l.joint
                && !joints.iter().any(|(p, _)| *p == l.path)
            {
                joints.push((l.path.clone(), j.clone()));
            }
        }
        let deps = ParamDeps::default();
        let timed: Vec<u32> = (0..v.doc.solves.len()).filter(|&i| v.doc.solves[i].on_t).flat_map(|i| v.doc.solves[i].owns.iter().map(|&k| k as u32)).collect();
        let driven_params: Vec<u32> = coords.iter().filter(|c| joints.iter().any(|(_, j)| deps.reads(&v.doc.g, j.drive, c.param as u32))).map(|c| c.param as u32).collect();
        // A hanging wire changes shape as the joint turns. It is accounted
        // for separately below, and does not make the angle a part size.
        let wires: HashSet<_> = v.doc.wires_held(target).into_iter().flat_map(|w| w.bodies.into_iter().map(|(name, _)| name)).collect();
        let is_carried_pose = |v: &mut ModelView, it: &ink_lang::Item, param: usize| -> bool {
            let carried = Carried::in_attrs(&v.doc.g, &it.attrs).ok().flatten();
            let Some(car) = carried else { return false };
            if depends_param(&v.doc, &deps, car.profile, param) || !path_numbers(&car).iter().any(|&n| depends_param(&v.doc, &deps, n, param)) {
                return false;
            }
            carried_length_invariant(v, &deps, car.length, param, &driven_params)
        };
        let mut used: Vec<(&ink_lang::Coord, bool)> = Vec::new();
        for c in &coords {
            if !driven_params.contains(&(c.param as u32)) {
                continue;
            }
            let moving = v.doc.g.depends_on_t(c.value) || deps.reads_any(&v.doc.g, c.value, |k| timed.contains(&k));
            if moving || !items.iter().any(|it| depends_param(&v.doc, &deps, it.shape, c.param) && !wires.contains(&it.label) && !is_carried_pose(v, it, c.param)) {
                used.push((c, moving));
            }
        }
        let eps: Vec<u32> = used.iter().map(|(c, _)| c.param as u32).collect();
        let through: Vec<usize> = (0..v.doc.solves.len())
            .filter(|&i| v.doc.solves[i].on_t || v.doc.solves_under(&v.doc.solves[i].owns).iter().any(|&j| v.doc.solves[j].reads.iter().any(|k| eps.contains(&(*k as u32)))))
            .collect();
        let solved: Vec<u32> = through.iter().flat_map(|&i| v.doc.solves[i].owns.iter().map(|&k| k as u32)).collect();
        let env = AlongCache::new(deps, eps, solved);
        let commands: Vec<(String, NodeId)> = v.doc.forms::<crate::Command>().filter(|c| c.run).map(|c| (c.path.clone(), c.effort)).collect();
        let mut simulated = Vec::new();
        for s in v.doc.forms::<crate::Simulated>().filter(|_| target == "root") {
            let field = v.doc.g.numeric(s.field);
            let Some(k) = used.iter().position(|(c, _)| v.doc.g.numeric(c.value) == field) else {
                return Err(InkError {
                    hint: Some("pass it as an argument of an instance the target places, itself, read by a joint's drive: (instance arm (arm (simulate 30)))".into()),
                    ..InkError::msg(format!("(simulate ...) at line {} is no coordinate's motion: it is the motion of the argument it is passed as", s.line))
                });
            };
            simulated.push((k, s.owns));
        }
        let d = &mut v.doc;
        let passed: HashSet<NodeId> = used.iter().map(|(c, _)| d.g.numeric(c.passed)).collect();
        let mut t_clean: HashSet<NodeId> = HashSet::new();
        let link_of = links_of(&items);
        let mut coupling = Sets((0..used.len()).collect());
        let separate = used.len() > 1 && (purpose == Purpose::Partial || used.iter().any(|(_, moving)| !moving));
        let mut read = Inputs { separate, ..Inputs::default() };
        for (k, (c, _)) in used.iter().enumerate() {
            read.add(&[k], [c.value]);
        }
        let mut actuators = Vec::new();
        let mut axis_of = Vec::new();
        let mut shaped: Vec<(usize, Vec<u32>)> = Vec::new();
        for (path, j, lim) in joints.iter().filter_map(|(p, j)| Some((p, j, crate::joint::effort(j)?))) {
            let along: Vec<NodeId> = env.eps.iter().map(|&k| d.derivative(j.drive, Var::Param(k))).collect();
            let reads = env.along_of(d, j.drive);
            let moved: Vec<usize> = (0..along.len()).filter(|&k| d.g.constant_value(along[k]) != Some(0.0) && reads.contains(&k)).collect();
            let sizes: Vec<u32> = coords.iter().map(|c| c.param as u32).filter(|&k| !env.eps.contains(&k) && env.deps.reads(&d.g, j.drive, k)).collect();
            if moved.is_empty() && !sizes.is_empty() {
                shaped.push((actuators.len(), sizes));
            } else if moved.is_empty() {
                return Err(InkError {
                    hint: Some(format!(
                        "pass the motion as an argument of an assembly the target places, read by the joint's drive: (assembly (arm (angle 0)) ... (turn z angle) (effort-limits ...)) and (instance a (arm {})) in {target}",
                        j.text
                    )),
                    ..InkError::msg(format!("actuator {path}: its drive, {}, reads no coordinate (an argument {target}'s instances pass), so no effort is along it", j.text))
                });
            }
            coupling.join(&moved);
            let rate = d.derivative(j.drive, Var::T);
            let gap_node = (lim.hi != lim.lo).then(|| d.g.sub(lim.hi, lim.lo));
            let num = |n| Num::of(&d.g, n);
            let source = format!("{}:{}", lim.file, lim.line);
            let command = commands.iter().find(|c| c.0 == *path).map(|c| num(c.1));
            let lo = num(lim.lo);
            // One field is one Num: model/bounded/ reads equal limits as a fixed effort.
            let (hi, gap) = match gap_node {
                Some(g) => (num(lim.hi), num(g)),
                None => (lo.clone(), Num::C(0.0)),
            };
            let unavailable = d.why_none(&[j.drive, lim.lo, lim.hi], &v.ctx).map(|e| format!("the drive or the limits of {path} are not available: {}", e.message));
            read.add(&moved, [j.drive, lim.lo, lim.hi]);
            axis_of.push(j.axis);
            actuators.push(Actuator {
                unavailable,
                unverified_load: None,
                rms_refusal: None,
                estimated_join: false,
                estimated_inputs: Vec::new(),
                estimated_motion: Vec::new(),
                accuracy: lim.claimed.then_some(lim.accuracy.unwrap_or(0.0)),
                path: path.clone(),
                turn: j.turn,
                along: along.iter().map(|&a| num(a)).collect(),
                drive: num(j.drive),
                rate: num(rate),
                lo,
                hi,
                gap,
                coupled: moved,
                holding_screw: None,
                leaves_out: Vec::new(),
                source,
                command,
            });
        }
        let relations: Vec<crate::coupling::Related> =
            crate::coupling::related(d, target).into_iter().filter(|r| r.couple.as_ref().is_some_and(|c| !(sprung && c.lines.iter().any(|l| l.stiffness.is_some())))).collect();
        let passive: Vec<String> = joints.iter().filter(|(_, j)| crate::joint::effort(j).is_none()).map(|(p, _)| p.clone()).collect();
        let (passive_sets, _) = carried(&items, &passive);
        let reaches = |set: &HashSet<String>, r: &crate::coupling::Related| set.contains(&r.a) != set.contains(&r.b);
        let mut all: Vec<String> = wanted.to_vec();
        let mut balancing: Vec<(String, bool, usize)> = Vec::new();
        for (p, set) in passive.iter().zip(&passive_sets) {
            if relations.iter().any(|r| reaches(set, r)) {
                let j = &joints.iter().find(|(q, _)| q == p).unwrap().1;
                balancing.push((p.clone(), j.turn, j.axis));
                if !all.contains(p) {
                    all.push(p.clone());
                }
            }
        }
        // A simulation finds its coordinates' motion from what they need: it is not read at a joint.
        let drives = match sprung {
            true => Vec::new(),
            false => {
                let sims: Vec<usize> = simulated.iter().map(|s| s.0).collect();
                super::own::sharing(&actuators, &sims, env.eps.len(), &paths::moments(&v.ctx, d.t_span, 40))
            }
        };
        let at_joints: Vec<bool> =
            (0..actuators.len()).map(|a| !sprung && super::own::may_stand(&actuators[a]) || drives.iter().any(|d| d.motors.contains(&a) || d.held.contains(&a))).collect();
        for (a, _) in actuators.iter().zip(&at_joints).filter(|x| *x.1) {
            if !all.contains(&a.path) {
                all.push(a.path.clone());
            }
        }
        let linked: Vec<crate::coupling::Related> = crate::coupling::related(d, target).into_iter().filter(|r| r.couple.is_some()).collect();
        let mut unlinked: Vec<(String, Vec<String>)> = Vec::new();
        for (p, set) in passive.iter().zip(&passive_sets) {
            let j = &joints.iter().find(|(q, _)| q == p).unwrap().1;
            let direct: Vec<usize> = (0..env.eps.len())
                .filter(|&k| {
                    let along = d.derivative(j.drive, Var::Param(env.eps[k]));
                    env.deps.reads(&d.g, j.drive, env.eps[k]) && d.g.constant_value(along) != Some(0.0)
                })
                .collect();
            let by: Vec<String> = actuators.iter().filter(|a| a.coupled.iter().any(|k| direct.contains(k))).map(|a| a.path.clone()).collect();
            if !by.is_empty() && !linked.iter().any(|r| reaches(set, r)) {
                unlinked.push((p.clone(), by));
            }
        }
        let wanted: &[String] = &all;
        for (path, n) in &commands {
            let along = actuators.iter().find(|a| a.path == *path).map_or(&[][..], |a| a.coupled.as_slice());
            read.add(along, [*n]);
        }
        let mut read_carried: Vec<NodeId> = Vec::new();
        let mut coord_dq_raw: Vec<NodeId> = Vec::with_capacity(used.len());
        let mut model = Model {
            gravity,
            coords: used
                .iter()
                .map(|&(c, moves)| {
                    coord_dq_raw.push(d.g.diff(c.value, Var::T));
                    let dq = d.derivative(c.value, Var::T);
                    let ddq = d.derivative(dq, Var::T);
                    let dddq = d.derivative(ddq, Var::T);
                    let d4q = d.derivative(dddq, Var::T);
                    Coordinate {
                        unverified_load: None,
                        name: c.name.clone(),
                        q: Num::timed(d, c.value),
                        dq: Num::timed(d, dq),
                        ddq: Num::timed(d, ddq),
                        dddq: Num::timed(d, dddq),
                        d4q: Num::timed(d, d4q),
                        moves,
                    }
                })
                .collect(),
            actuators,
            bodies: Vec::new(),
            strips: Vec::new(),
            loads: Vec::new(),
            reactions: Vec::new(),
            couplings: Vec::new(),
            balances: Vec::new(),
            // Only kinematic models have a persistent step key. An RMS claim can
            // classify shared drives before the file's span is set (check_loads).
            cache_steps: purpose == Purpose::Partial && (!claimed || drives.is_empty()),
            drives,
            joints: Vec::new(),
            unseparated: Vec::new(),
            trains: Vec::new(),
            tracked: Vec::new(),
            groups: Vec::new(),
            estimated_inputs: Vec::new(),
            reads: Vec::new(),
            reads_carried: Vec::new(),
            span: None,
            load_stops: Vec::new(),
            params: Vec::new(),
            driven_by_nothing: Vec::new(),
            held_by_nothing: Vec::new(),
            unlinked,
            made_round: Vec::new(),
            spin_centres: Vec::new(),
            deforming: Vec::new(),
            left_out: Vec::new(),
            wires: Vec::new(),
            rubs: Vec::new(),
            carried: Vec::new(),
            measured: 0,
            published: 0,
            spin_inertia: Vec::new(),
            res: (f64::INFINITY, 0.0),
            wires_off: Vec::new(),
            unsettled: Vec::new(),
            unsettled_carried: Vec::new(),
            massless: Vec::new(),
            sets: Vec::new(),
            solves: Vec::new(),
            follow: None,
            states: d.state_t.map(|t0| States { of: used.iter().map(|(c, _)| (c.param, c.jet)).collect(), t0 }),
            simulated,
            roots: Mutex::new(HashMap::new()),
            leaves: Vec::new(),
            speeds: Vec::new(),
            springs: None,
            moments: Mutex::new(HashMap::new()),
            chosen: Mutex::new(HashMap::new()),
            swept: Mutex::new(HashMap::new()),
            static_bodies: std::sync::OnceLock::new(),
            reads_moment: false,
            twin: None,
        };
        if model.states.is_some() {
            for (path, j) in &joints {
                if let Some((lo, hi)) = j.speed_limits {
                    let rate = d.derivative(j.drive, Var::T);
                    model.speeds.push(Speed { path: path.clone(), rate: Num::of(&d.g, rate), lo: Num::of(&d.g, lo), hi: Num::of(&d.g, hi) });
                }
            }
        }
        for p in wanted {
            let frame = path_frame(v, &items, target, p).ok_or_else(|| InkError::msg(format!("a reaction of {p}: no instance of that path is placed under {target}")))?;
            let frame = nums(&v.doc.g, &frame);
            model.reactions.push(Reaction {
                guide_thread: None,
                unverified_load: None,
                path: p.clone(),
                frame,
                carries: Vec::new(),
                without_mass: Vec::new(),
                leaves_out: Vec::new(),
                coords: Vec::new(),
                moves_with: Vec::new(),
                moved_by_t: Vec::new(),
                belts: Vec::new(),
                unbounded: Vec::new(),
            });
        }
        let (carried_paths, partly) = carried(&items, wanted);
        for (r, set) in model.reactions.iter_mut().zip(&carried_paths) {
            r.carries = items.iter().filter(|it| set.contains(&it.label)).map(|it| it.label.clone()).collect();
        }
        let mut along_coords: Vec<(String, Vec<usize>)> = Vec::new();
        let carriers: Vec<Vec<usize>> = items.iter().map(|it| (0..wanted.len()).filter(|&r| carried_paths[r].contains(&it.label)).collect()).collect();
        let mut moving = Vec::new();
        let mut without: Vec<(String, Vec<String>)> = Vec::new();
        let mut unweighed: Vec<String> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let of = carriers[i].clone();
            let Some((name, xf)) = it.instance.clone() else { continue };
            let entries: Vec<NodeId> = xf.r.iter().flatten().chain(&xf.t).copied().collect();
            // An assembly can assign a different mass to each placement of the same body.
            let attrs = &it.attrs;
            let carried = Carried::in_attrs(&v.doc.g, attrs)
                .map_err(|e| InkError::msg(format!("{}: {e}", it.label)))?
                .filter(|c| !env.changes(&v.doc.g, c.profile) && path_numbers(c).iter().any(|&n| env.changes(&v.doc.g, n)));
            let deforms = carried.is_none() && env.changes(&v.doc.g, it.shape);
            let mut moved_by = entries.clone();
            moved_by.extend(carried.iter().flat_map(path_numbers));
            let moves = deforms || moved_by.iter().any(|&e| env.changes(&v.doc.g, e));
            let counts = moves || !of.is_empty();
            if let Some(e) = v.refused_over_motion(&it.reads()) {
                let wire = attrs.iter().any(|(k, x)| k == "harness" && matches!(x, Value::Str(s) if s == "wire"));
                if counts && !wire {
                    return Err(ink_lang::not_available(&it.label, &e));
                }
                if wire {
                    unweighed.push(it.label.clone());
                }
                model.left_out.push((it.label.clone(), e.message));
                continue;
            }
            if !counts {
                // (A wire laid where the model stands has a place that reads nothing of what carries it.)
                unweighed.push(it.label.clone());
                continue;
            }
            let along = env.along_all(&v.doc, &moved_by);
            if moved_by.iter().any(|&e| reads_t_besides(&v.doc, e, &passed, &mut t_clean)) {
                model.driven_by_nothing.push(it.label.clone());
                if rides_in(&link_of, &it.label, target).0.is_none() {
                    model.held_by_nothing.push(it.label.clone());
                    for &r in &of {
                        model.reactions[r].moved_by_t.push(it.label.clone());
                    }
                }
            }
            if along.is_empty() && !deforms && of.is_empty() {
                unweighed.push(it.label.clone());
                continue;
            }
            let who = v.doc.named(it);
            let rho = ink_lang::materials::mass_density(&mut v.doc, &who, attrs, None)?;
            // One measured mass is no more its own through the motion than a moving shape's.
            let deforms = deforms || carried.is_none() && !v.doc.states() && rho.as_ref().is_some_and(|(r, _)| bodies::mass_changes(v, &env, attrs, *r));
            if rho.is_none() && !deforms {
                if along.is_empty() {
                    for &r in &of {
                        model.reactions[r].without_mass.push(it.label.clone());
                    }
                    continue;
                }
                if kinematic {
                    for &r in &of {
                        model.reactions[r].without_mass.push(it.label.clone());
                        model.reactions[r].coords.extend(&along);
                    }
                    coupling.join(&along);
                    along_coords.push((it.label.clone(), along.clone()));
                    model.massless.push((it.label.clone(), name.clone(), along));
                    continue;
                }
                match without.iter_mut().find(|(b, _)| *b == name) {
                    Some((_, ls)) => ls.push(it.label.clone()),
                    None => without.push((name.clone(), vec![it.label.clone()])),
                }
            }
            for &r in &of {
                model.reactions[r].coords.extend(&along);
            }
            if !along.is_empty() {
                along_coords.push((it.label.clone(), along.clone()));
            }
            moving.push(MovingItem { it, xf, who, entries, deforms, carried, along, rho, of });
        }
        if !without.is_empty() {
            let list: Vec<String> = without.iter().map(|(b, ls)| format!("{b} ({})", ls.join(", "))).collect();
            return Err(InkError {
                hint: Some(NO_MASS.into()),
                open: Some(ink_lang::Open::Lacks),
                ..InkError::msg(format!("these moving bodies have no mass: {}", list.join("; ")))
            });
        }
        if kinematic && !model.massless.is_empty() {
            let mut sets = Sets(coupling.0.clone());
            moving.iter().for_each(|m| sets.join(&m.along));
            let without: Vec<usize> = model.massless.iter().flat_map(|(_, _, along)| along.clone()).map(|k| sets.find(k)).collect();
            let (kept, dropped): (Vec<_>, Vec<_>) = moving.into_iter().partition(|m| !m.along.iter().any(|&k| without.contains(&sets.find(k))));
            for m in &dropped {
                coupling.join(&m.along);
            }
            moving = kept;
        }
        let mut tracker = Tracker::default();
        let bodies = compile_bodies(
            v,
            &items,
            moving,
            purpose == Purpose::EffortCheck,
            &env,
            &passed,
            &mut t_clean,
            claimed,
            &mut coupling,
            &mut tracker,
            &mut read,
            &mut read_carried,
            &mut model,
        )?;
        let load_paths = compile_loads(v, &items, target, wanted, &carried_paths, &env, &mut tracker, &mut read, &mut model)?;
        compile_couplings(
            v,
            &items,
            target,
            wanted,
            &joints,
            &link_of,
            &carried_paths,
            &relations,
            &balancing,
            &coord_dq_raw,
            &bodies.strip_ends,
            &env,
            &mut coupling,
            &mut tracker,
            &mut read.nodes,
            &mut model,
        )?;
        let adrift = match model.couplings.is_empty() && !at_joints.contains(&true) {
            true => Vec::new(),
            false => paths::adrift(v, &items, target, &joints, &along_coords, &env.eps),
        };
        finalize_reactions(v, &items, target, wanted, &link_of, &carried_paths, &partly, &along_coords, &adrift, &bodies, &load_paths, shaped, &env, &mut coupling, &mut model)?;
        unweighed.extend(bodies.without_inertia);
        (model.wires, model.wires_off) = wires::left(&v.doc, &items, target, &joints, &carried_paths, &unweighed, &env, &model);
        model.rubs = friction::rubs(&v.doc, &items, &joints, &env, &model);
        let mut loose = match at_joints.contains(&true) {
            true => paths::by_formula(v, &items, target, &joints, &along_coords, &env),
            false => Vec::new(),
        };
        loose.extend(adrift.iter().cloned());
        model.joints = at_joints.iter().enumerate().map(|(a, &at)| at.then(|| super::own::Joint::of(&model, a, axis_of[a], &carried_paths, &loose)).flatten()).collect();
        let mut drives = std::mem::take(&mut model.drives);
        drives.iter_mut().for_each(|d| d.finish(&model, &adrift));
        model.drives = drives;
        let own: Vec<usize> = coords.iter().map(|c| c.param).collect();
        // Read tags while the graph that owns these nodes is still alive. Only the
        // explanatory text survives the reload used by the effort command.
        if purpose == Purpose::Partial {
            let certified = v.certified();
            model.estimated_inputs = v.inexact(&read.nodes, &certified).estimated;
            if !model.estimated_inputs.is_empty() {
                for a in &mut model.actuators {
                    let mut motion = a.coupled.iter().map(|&k| used[k].0.value).collect::<Vec<_>>();
                    motion.extend(joints.iter().filter(|(p, _)| *p == a.path).map(|(_, j)| j.drive));
                    a.estimated_motion = v.inexact(&motion, &certified).estimated;
                    a.estimated_inputs = v.inexact(&read.for_drive(a), &certified).estimated;
                }
            }
        }
        model.reads = v.doc.params_read(&read.nodes).into_iter().filter(|k| !own.contains(k)).map(|k| v.doc.params[k].name.clone()).collect();
        model.reads_moment = v.doc.params_read(&read.nodes).iter().any(|&k| v.doc.solves.iter().any(|s| s.on_t && s.owns.contains(&k)));
        model.reads_carried = v.doc.params_read(&read_carried).into_iter().filter(|k| !own.contains(k)).map(|k| v.doc.params[k].name.clone()).collect();
        let derivatives = joint_derivatives(v, &env.eps, joints);
        model.params = v.ctx.params.clone();
        model.params.extend(v.doc.params[model.params.len()..].iter().map(|p| p.default));
        let eps_read = |i: usize| v.doc.solves_under(&v.doc.solves[i].owns).iter().any(|&j| v.doc.solves[j].reads.iter().any(|k| env.eps.contains(&(*k as u32))));
        model.solves = (0..v.doc.solves.len()).filter(|&i| (v.doc.solves[i].on_t || eps_read(i)) && !v.doc.solves[i].on_demand).collect();
        // A zero speed at a sample says nothing about holding. Require a prescribed pose and
        // constant inputs, including loads, efficiencies and any solves that supply them.
        if !model.couplings.is_empty() && !sprung && model.states.is_none() && model.simulated.is_empty() {
            // A parked drive can be independent of another axis's motion.
            // Loads or efficiencies reading that axis still vary with it.
            let moving: Vec<_> = env.eps.iter().zip(&model.coords).filter_map(|(&k, c)| c.moves().then_some(k)).collect();
            let changes = |&n: &NodeId| v.doc.g.depends_on_t(n) || !moving.is_empty() && env.deps.reads_any(&v.doc.g, n, |k| moving.contains(&k));
            let fixed = model.solves.is_empty() && !model.reads_moment && !read_carried.iter().any(changes);
            // compile_couplings keeps relation order. The two numbers alone cannot
            // tell us whether std estimated EB or the author supplied it.
            let explicit_reverse = |k: usize| {
                relations[k].kind.as_ref().is_some_and(|kind| {
                    kind.name == "lead-screw"
                        && kind.data.iter().any(|(name, value)| name == "explicit-reverse" && matches!(value, Value::Field(n, _) if v.doc.g.constant_value(*n) == Some(1.0)))
                })
            };
            for a in 0..model.actuators.len() {
                let motor = &model.actuators[a];
                let fixed = fixed && !motor.coupled.iter().any(|&k| model.coords[k].moves()) && !read.for_drive(motor).iter().any(changes);
                model.actuators[a].holding_screw = model.static_screw(a, &v.ctx, fixed, explicit_reverse);
            }
            if fixed && moving.is_empty() && !read.nodes.iter().any(changes) {
                for b in model.balances.iter().filter(|b| !b.turn) {
                    model.reactions[b.reaction].guide_thread = model.guide_thread(b.reaction, &v.ctx, explicit_reverse);
                }
            }
        }
        model.follow = Some(v.doc.follow());
        // A solve made again at each moment is read at moments alone: what it solves from is followed between them.
        for &i in &model.solves {
            let inputs = v.doc.form_motion_inputs(&v.doc.ext[v.doc.solves[i].ext]);
            let inputs: Vec<NodeId> = inputs.into_iter().filter(|&n| !v.doc.g.depends_on_spatial(n)).collect();
            for n in inputs {
                tracker.add(&mut v.doc, &[n], None, None, &[]);
            }
        }
        model.tracked = tracker.finish(&mut v.doc, &model, v.ctx.t);
        Ok((model, derivatives))
    }
}
