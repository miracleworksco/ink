use super::super::bodies::weigh;
use super::super::couplings::belt_pieces;
use super::super::kinematics::{nums, partials, xf_entries};
use super::super::sampling::Tracker;
use super::super::{Applied, Balancing, Coupled, End, Input, Meets, Model, Num, Rides, Sets, V3};
use super::AlongCache;
use super::bodies::CompiledBodies;
use super::paths::{carried, end_outside_joint, left_out, path_frame, path_placement, rides_in};
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use ink_core::v3::norm;
use ink_lang::InkError;
use ink_lang::view::ModelView;
use std::collections::{HashMap, HashSet};

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_loads(
    v: &mut ModelView,
    items: &[ink_lang::Item],
    target: &str,
    wanted: &[String],
    carried_paths: &[HashSet<String>],
    env: &AlongCache,
    tracker: &mut Tracker,
    read: &mut super::Inputs,
    model: &mut Model,
) -> Result<Vec<String>, InkError> {
    let mut load_paths = Vec::new();
    for (path, [force, torque], at, stays, within) in crate::clause::pushes(&mut v.doc, target) {
        if !path.starts_with(&format!("{target}/")) {
            continue;
        }
        let on = path_placement(v, items, &path).ok_or_else(|| InkError::msg(format!("the load on {path}: no instance of that path is placed under {target}")))?;
        let mut inside: Vec<&str> = Vec::new();
        for it in items.iter().filter(|it| it.label.starts_with(&format!("{path}/"))) {
            for l in it.links.iter().filter(|l| l.path.len() > path.len() && l.path.starts_with(&path)) {
                if l.at.r.iter().flatten().chain(&l.at.t).any(|&e| env.changes(&v.doc.g, e)) && !inside.contains(&l.path.as_str()) {
                    inside.push(&l.path);
                }
            }
        }
        if !inside.is_empty() {
            return Err(InkError {
                hint: Some("put it on the part its point rides, the instance FRAME is a frame of: (load NAME root/arm/fore (force ...) (at (frame-of root/arm/fore tip)))".into()),
                ..InkError::msg(format!("the load on {path}: {path} moves inside ({}), so what it acts on does not move as one piece: name the part it acts on", inside.join(", ")))
            });
        }
        let (on, frame) = (xf_entries(&on), xf_entries(&at.unwrap_or(on)));
        let along = env.along_all(&v.doc, &on);
        let of: Vec<usize> = (0..wanted.len()).filter(|&r| carried_paths[r].contains(&path)).collect();
        for &r in &of {
            model.reactions[r].coords.extend(&along);
        }
        read.add(&along, force.iter().chain(&torque).chain(&frame[9..]).chain(&on).copied());
        let d = &mut v.doc;
        tracker.add(d, &force, None, None, &[]);
        tracker.add(d, &torque, None, None, &[]);
        tracker.arm(d, &on[9..], &[frame[9], frame[10], frame[11]], None);
        let dq = partials(d, &on, &along, &env.eps);
        let g = &d.g;
        let rest = model.bodies.iter().find(|b| b.label == path).and_then(|b| b.rest.as_ref()).map(|r| r.0.clone());
        model.loads.push(Applied {
            force: nums(g, &force),
            torque: nums(g, &torque),
            at: nums(g, &frame[9..]),
            on: nums(g, &on),
            dq,
            of,
            apart: false,
            path: path.clone(),
            released: Vec::new(),
            rest,
            stays,
            within,
            leans: Vec::new(),
        });
        load_paths.push(path);
    }
    Ok(load_paths)
}

/// Where line `l` meets its end `e`, and that point's partials along each coordinate that moves it.
fn meets(d: &mut ink_lang::Doc, l: &crate::coupling::CoupleLine, length: NodeId, e: usize, eps: &[u32]) -> Meets {
    let g = &mut d.g;
    // The line runs from its point on B toward A.
    let point: [NodeId; 3] = match e {
        1 => l.at,
        _ => {
            let square = l.dir.map(|u| g.bin_real(BinOp::Mul, u, u));
            let sum = square.into_iter().reduce(|a, b| g.bin_real(BinOp::Add, a, b)).expect("three");
            let size = g.un_real(UnOp::Sqrt, sum);
            std::array::from_fn(|k| {
                let u = g.bin_real(BinOp::Div, l.dir[k], size);
                let along = g.bin_real(BinOp::Mul, u, length);
                g.bin_real(BinOp::Add, l.at[k], along)
            })
        }
    };
    let mut partials = |of: [NodeId; 3]| -> Vec<[NodeId; 3]> { eps.iter().map(|&p| of.map(|n| d.derivative(n, Var::Param(p)))).collect() };
    let (moves, near) = (partials(point), partials(l.at));
    let still = |n: &[NodeId; 3]| n.iter().all(|&n| d.g.constant_value(n) == Some(0.0));
    let along = moves.iter().zip(&near).enumerate().filter(|(_, (m, n))| !(still(m) && still(n)));
    let along = along.map(|(k, (m, n))| (k, nums(&d.g, m), nums(&d.g, n))).collect();
    Meets { at: nums(&d.g, &point), along }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_couplings(
    v: &mut ModelView,
    items: &[ink_lang::Item],
    target: &str,
    wanted: &[String],
    joints: &[(String, ink_lang::Joint)],
    link_of: &HashMap<&str, &ink_lang::Link>,
    carried_paths: &[HashSet<String>],
    relations: &[crate::coupling::Related],
    balancing: &[(String, bool, usize)],
    coord_dq_raw: &[NodeId],
    strip_ends: &[Vec<[[NodeId; 3]; 2]>],
    env: &AlongCache,
    coupling: &mut Sets,
    tracker: &mut Tracker,
    read: &mut Vec<NodeId>,
    model: &mut Model,
) -> Result<(), InkError> {
    let mut span_ends: Vec<(usize, usize, [V3; 2])> = Vec::new();
    let loops = relations.iter().any(|r| r.couple.as_ref().is_some_and(crate::coupling::Couple::link));
    // A span checks the axial range of each end that rides a turning joint.
    // Find those ends once and bound their local shapes together. Placements
    // and any fallback to a world field are still checked in line order.
    let mut wheels = HashMap::new();
    for r in relations.iter().filter(|r| r.couple.as_ref().unwrap().lines.iter().any(|l| l.length.is_some())) {
        for path in [&r.a, &r.b] {
            let Some((jp, _)) = rides_in(link_of, path, target).0 else { continue };
            if let Some((p, j)) = joints.iter().find(|(p, _)| *p == jp)
                && j.turn
            {
                wheels.insert(path.as_str(), (p.as_str(), j.axis));
            }
        }
    }
    if !wheels.is_empty() {
        let shapes: Vec<_> = items.iter().filter(|it| it.links.iter().any(|l| wheels.contains_key(l.path.as_str()))).map(|it| it.shape).collect();
        v.bounds_all(&shapes);
    }
    // Each item's bounds once, however many lines end on it.
    let mut item_bounds: HashMap<usize, Option<ink_kernel::query::Bounds>> = HashMap::new();
    for r in relations {
        let c = r.couple.as_ref().unwrap();
        let first: usize = model.couplings.iter().map(|c| c.lines.len()).sum();
        for (i, l) in c.lines.iter().enumerate() {
            let Some(length) = l.length else { continue };
            let num = |v: &ModelView, n: NodeId| v.doc.scalar(n, &v.ctx);
            let (q, u, len) = (l.at.map(|n| num(v, n)), l.dir.map(|n| num(v, n)), num(v, length));
            let size = norm(u);
            if !(size > 0.0 && len.is_finite()) {
                continue;
            }
            let far: V3 = std::array::from_fn(|k| q[k] + u[k] / size * len);
            span_ends.push((model.couplings.len(), i, [far, q]));
            for (path, point) in [(&r.b, q), (&r.a, far)] {
                let Some(&(jp, k)) = wheels.get(path.as_str()) else { continue };
                let Some(frame) = path_frame(v, items, target, jp) else { continue };
                let frame = frame.map(|n| num(v, n));
                let (axis, origin): (V3, V3) = ([frame[k], frame[3 + k], frame[6 + k]], [frame[9], frame[10], frame[11]]);
                let h = (0..3).map(|k| (point[k] - origin[k]) * axis[k]).sum::<f64>();
                let beside = |low: f64, high: f64| h < low - 1.0 || h > high + 1.0;
                let below = format!("{path}/");
                let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
                for (k, it) in items.iter().enumerate().filter(|(_, it)| it.label == *path || it.label.starts_with(&below)) {
                    let bounds = match item_bounds.get(&k) {
                        Some(&b) => b,
                        None => {
                            let (b, _) = v.item_bounds_checked(it).map_err(|_| InkError::bounds_stopped(&it.label))?;
                            item_bounds.insert(k, b);
                            b
                        }
                    };
                    let Some((lo, hi, _)) = bounds else { continue };
                    for corner in 0..8 {
                        let p: V3 = std::array::from_fn(|k| if corner >> k & 1 == 0 { lo[k] } else { hi[k] });
                        let h = (0..3).map(|k| (p[k] - origin[k]) * axis[k]).sum::<f64>();
                        (low, high) = (low.min(h), high.max(h));
                    }
                    // More parts can only widen the range. A refusal still reads them all.
                    if !beside(low, high) {
                        break;
                    }
                }
                if low <= high && beside(low, high) {
                    let name = r.kind.as_ref().map_or("", |k| k.name.as_str());
                    return Err(InkError::msg(format!(
                        "the line of {}~{} ({name}) meets {path} {:.3} mm along its axis from its joint's origin, and {path} reaches from {:.3} to {:.3} there: the line is \
                         beside the wheel, not on it. Put the line in the wheel's plane (a belt's span at its pulley's belt centre), or the wheel where the line is",
                        r.a, r.b, h, low, high
                    )));
                }
            }
        }
        let d = &mut v.doc;
        let mut lines = Vec::new();
        for l in &c.lines {
            read.extend(l.at.iter().chain(&l.dir).chain([&l.pitch]).chain(&l.length));
            let length = l.length.map_or(Num::C(1.0), |n| Num::of(&d.g, n));
            lines.push((nums(&d.g, &l.at), nums(&d.g, &l.dir), Num::of(&d.g, l.pitch), length));
        }
        read.extend(c.pretension);
        read.extend(c.efficiency.iter().flat_map(|e| [e.0, e.1]));
        let side = carried_paths.iter().map(|s| i8::from(s.contains(&r.b)) - i8::from(s.contains(&r.a))).collect();
        let carries = carried_paths.iter().map(|s| [s.contains(&r.a), s.contains(&r.b)]).collect();
        let mut ends = Vec::new();
        let joint_input = |v: &mut ModelView, jp: &str, drive: NodeId| -> Input {
            let j = &joints.iter().find(|(p, _)| *p == jp).unwrap().1;
            let (axis, turn) = (j.axis, j.turn);
            let frame = path_frame(v, items, target, jp).expect("a joint placed under the target");
            let d = &mut v.doc;
            let rate = d.derivative(drive, Var::T);
            let mut partial_t = d.g.diff(drive, Var::T);
            let along: Vec<(usize, Num)> = (0..env.eps.len())
                .filter_map(|k| {
                    let dk = d.derivative(drive, Var::Param(env.eps[k]));
                    if d.g.constant_value(dk) == Some(0.0) {
                        return None;
                    }
                    let term = d.g.bin_real(ink_core::graph::BinOp::Mul, dk, coord_dq_raw[k]);
                    partial_t = d.g.bin_real(ink_core::graph::BinOp::Sub, partial_t, term);
                    Some((k, Num::of(&d.g, dk)))
                })
                .collect();
            Input { joint: jp.to_string(), frame: nums(&d.g, &frame), axis, turn, rate: Num::of(&d.g, rate), partial_t: Num::of(&d.g, partial_t), along }
        };
        let mut placed: Vec<[NodeId; 12]> = Vec::new();
        for path in [&r.a, &r.b] {
            let on = xf_entries(&path_placement(v, items, path).expect("a relation's end placed under the target"));
            placed.push(on);
            let (own, outward) = rides_in(link_of, path, target);
            let input = own.as_ref().map(|(jp, drive)| joint_input(v, jp, *drive));
            let outside = own.as_ref().and_then(|(jp, _)| end_outside_joint(v, items, path, jp)).map(|(base, below)| {
                let moves = !env.along_all(&v.doc, &base).is_empty() || !env.along_all(&v.doc, &below).is_empty();
                (nums(&v.doc.g, &base), nums(&v.doc.g, &below), moves)
            });
            let mut outward: Vec<String> = outward.into_iter().filter(|q| own.as_ref().is_none_or(|o| o.0 != *q)).collect();
            outward.sort();
            let moving: Vec<(String, NodeId)> = outward
                .iter()
                .filter_map(|q| joints.iter().find(|(p, _)| p == q).map(|(p, j)| (p.clone(), j.drive)))
                .filter(|(_, drive)| !env.along_of(&v.doc, *drive).is_empty())
                .collect();
            let carriers: Vec<Input> = moving.into_iter().map(|(p, drive)| joint_input(v, &p, drive)).collect();
            let d = &mut v.doc;
            let dt: Vec<NodeId> = on.iter().map(|&e| d.derivative(e, Var::T)).collect();
            let dt2: Option<Vec<NodeId>> = c.link().then(|| dt.iter().map(|&e| d.derivative(e, Var::T)).collect());
            let along = env.along_all(d, &on);
            let dq = partials(d, &on, &along, &env.eps);
            ends.push(End { path: path.clone(), on: nums(&d.g, &on), dt: nums(&d.g, &dt), dt2: dt2.map(|n| nums(&d.g, &n)), dq, input, outside, carriers, meets: None });
        }
        let d = &mut v.doc;
        // Its lines' tensions turn on all of this, not only on what its parts' motion asks of them.
        for l in &c.lines {
            for on in &placed {
                tracker.arm(d, &on[9..], &l.at, Some(&l.dir));
            }
            tracker.add(d, &l.dir, Some(1.0), None, &[]);
            tracker.add(d, &[l.pitch], None, None, &[]);
            tracker.add(d, l.length.as_slice(), None, None, &[]);
        }
        for n in c.pretension.into_iter().chain(c.share).chain(c.efficiency.iter().flat_map(|e| [e.0, e.1])) {
            tracker.add(d, &[n], None, None, &[]);
        }
        for (e, end) in ends.iter_mut().enumerate() {
            let lines = c.lines.iter().map(|l| Some(meets(&mut v.doc, l, l.length?, e, &env.eps)));
            end.meets = lines.collect::<Option<_>>();
        }
        let ends: [End; 2] = ends.try_into().unwrap_or_else(|_| unreachable!("a relation's two ends"));
        let holds = carried_paths.iter().map(|s| ends.each_ref().map(|e| e.chain().map(|i| s.contains(&i.joint)).collect())).collect();
        let g = &v.doc.g;
        let name = format!("{}~{} ({})", r.a, r.b, r.kind.as_ref().map_or("", |k| k.name.as_str()));
        let efficiency = c.efficiency.map(|(e, b)| (Num::of(g, e), Num::of(g, b)));
        let share = c.share.map(|w| Num::of(g, w));
        let (torque, link) = (c.torque(), c.link());
        let pretension = c.pretension.map(|n| Num::of(g, n));
        // Beside a loop every line's rate is read: the closure's rate over t is all its balances' coefficients' (`Closure`).
        let mut line_rates = Vec::new();
        for l in c.lines.iter().filter(|_| loops) {
            let d = &mut v.doc;
            let (dp, du): ([NodeId; 3], [NodeId; 3]) = (l.at.map(|n| d.derivative(n, Var::T)), l.dir.map(|n| d.derivative(n, Var::T)));
            let dh = d.derivative(l.pitch, Var::T);
            line_rates.push((nums(&d.g, &dp), nums(&d.g, &du), Num::of(&d.g, dh)));
        }
        model.couplings.push(Coupled { name, lines, torque, link, line_rates, first, pretension, held: c.held, efficiency, share, side, carries, holds, ends });
    }
    for (k, ends) in strip_ends.iter().enumerate() {
        let at: Vec<[V3; 2]> = ends.iter().map(|e| e.map(|p| p.map(|n| v.doc.scalar(n, &v.ctx)))).collect();
        let arcs: Vec<bool> = model.strips[k].sweeps.iter().map(Option::is_some).collect();
        if let Some(on) = belt_pieces(&at, &arcs, &span_ends) {
            model.strips[k].on = on;
        }
    }
    for (p, turn, axis) in balancing {
        let rate = loops.then(|| {
            let frame = path_frame(v, items, target, p).expect("a balance's joint placed under the target");
            let d = &mut v.doc;
            let dt: Vec<NodeId> = frame.iter().map(|&n| d.derivative(n, Var::T)).collect();
            nums(&d.g, &dt)
        });
        model.balances.push(Balancing { reaction: wanted.iter().position(|q| q == p).unwrap(), axis: *axis, turn: *turn, rate });
    }
    let nc = model.couplings.len();
    let mut trains = Sets((0..nc).collect());
    for b in &model.balances {
        trains.join(&(0..nc).filter(|&c| model.couplings[c].side[b.reaction] != 0).collect::<Vec<_>>());
    }
    for c in 0..nc {
        for d in 0..c {
            if model.couplings[c].ends.iter().any(|e| model.couplings[d].ends.iter().any(|f| f.path == e.path)) {
                trains.join(&[c, d]);
            }
        }
    }
    model.trains = (0..nc).map(|c| trains.find(c)).collect();
    for c in &model.couplings {
        let mut coords: Vec<usize> = c.ends.iter().flat_map(|e| e.dq.iter().map(|(k, _)| *k).chain(e.input.iter().flat_map(|i| i.along.iter().map(|(k, _)| *k)))).collect();
        for b in model.balances.iter().filter(|b| c.side[b.reaction] != 0) {
            coords.extend(&model.reactions[b.reaction].coords);
        }
        coupling.join(&coords);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_reactions(
    v: &mut ModelView,
    items: &[ink_lang::Item],
    target: &str,
    wanted: &[String],
    link_of: &HashMap<&str, &ink_lang::Link>,
    carried_paths: &[HashSet<String>],
    partly: &[Vec<String>],
    along_coords: &[(String, Vec<usize>)],
    adrift: &[(String, Vec<usize>)],
    bodies: &CompiledBodies,
    load_paths: &[String],
    shaped: Vec<(usize, Vec<u32>)>,
    env: &AlongCache,
    coupling: &mut Sets,
    model: &mut Model,
) -> Result<(), InkError> {
    let rode: Vec<(Vec<usize>, HashSet<String>)> = wanted
        .iter()
        .map(|p| {
            let (drive, supports) = rides_in(link_of, p, target);
            let own = match drive {
                Some((_, d)) => env.along_of(&v.doc, d),
                None => path_placement(v, items, p).map_or_else(Vec::new, |x| xf_entries(&x).iter().flat_map(|&e| env.along_of(&v.doc, e)).collect()),
            };
            (own, supports)
        })
        .collect();
    let mut accounted: HashSet<String> = HashSet::new();
    if !model.couplings.is_empty() || !model.drives.is_empty() {
        let driven: Vec<String> = model.actuators.iter().map(|a| a.path.clone()).collect();
        accounted.extend(carried(items, &driven).0.into_iter().flatten());
        accounted.extend(model.balances.iter().flat_map(|b| carried_paths[b.reaction].iter().cloned()));
        accounted.retain(|l| !adrift.iter().any(|(a, _)| a == l));
    }
    let mut separated: Vec<String> = model.strips.iter().filter(|s| !s.on.is_empty()).map(|s| s.label.clone()).collect();
    // A part a drive places on its own member as a piece of it (a chain's connecting link: the solved drive's
    // `rides`) moves with the member and pushes on the wheels through it, as the member's own material does.
    for k in 0..separated.len() {
        let Some(it) = items.iter().find(|it| it.label == separated[k]) else { continue };
        let Some((_, ink_lang::Value::Data(d))) = it.attrs.iter().find(|(key, _)| key == "drive") else { continue };
        let under = separated[k].rsplit_once('/').map_or(String::new(), |(asm, _)| format!("{asm}/"));
        let riders: Vec<String> = d.value()["rides"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).map(|r| format!("{under}{r}")).collect();
        separated.extend(riders);
    }
    let mut belts: Vec<Vec<String>> = vec![Vec::new(); model.reactions.len()];
    for s in model.strips.iter().filter(|s| !s.on.is_empty()) {
        for rides in &s.on {
            let (Rides::Span(c, _) | Rides::Wrap(c, _, _)) = *rides;
            for (r, b) in belts.iter_mut().enumerate() {
                if model.couplings[c].carries[r].iter().any(|&x| x) && !s.of.contains(&r) && !b.contains(&s.label) {
                    b.push(s.label.clone());
                }
            }
        }
    }
    for (k, r) in model.reactions.iter_mut().enumerate() {
        r.belts = std::mem::take(&mut belts[k]);
        r.coords.sort_unstable();
        r.coords.dedup();
        let (own, supports) = &rode[k];
        let coupled = model.couplings.iter().any(|c| c.side[k] != 0) || accounted.contains(&wanted[k]);
        let apart = |l: &String| (coupled && accounted.contains(l)) || carried_paths[k].contains(l) || supports.contains(l) || separated.contains(l);
        let mut with: Vec<String> = along_coords.iter().filter(|(l, a)| !apart(l) && a.iter().any(|c| own.contains(c))).map(|(l, _)| l.clone()).collect();
        for l in &partly[k] {
            if !with.contains(l) {
                with.push(l.clone());
            }
        }
        r.moves_with = with;
    }
    for b in &model.balances {
        for l in &model.reactions[b.reaction].moves_with {
            if !model.unseparated.contains(l) {
                model.unseparated.push(l.clone());
            }
        }
    }
    for (b, l) in model.bodies.iter_mut().zip(&bodies.body_labels) {
        b.apart = model.unseparated.contains(l);
    }
    for (s, l) in model.strips.iter_mut().zip(&bodies.strip_labels) {
        s.apart = model.unseparated.contains(l);
    }
    for (l, p) in model.loads.iter_mut().zip(load_paths) {
        l.apart = model.unseparated.iter().any(|u| u == p || u.starts_with(&format!("{p}/")));
    }
    model.leaves = bodies.deforming.iter().filter(|(_, _, mass)| *mass != Some(0.0)).map(|(l, reads, _)| (l.clone(), reads.clone())).collect();
    model.sets = (0..env.eps.len()).map(|k| coupling.find(k)).collect();
    for a in &mut model.actuators {
        let sets: Vec<usize> = a.coupled.iter().map(|&k| coupling.find(k)).collect();
        a.coupled = (0..env.eps.len()).filter(|&k| sets.contains(&coupling.find(k))).collect();
        if let Some((label, _)) = bodies.unverified.iter().find(|(_, reads)| reads.iter().any(|k| a.coupled.contains(k))) {
            a.unverified_load =
                Some(format!("The published mass of {label} is unverified at this size. Supply the weight for this size or declare the reference dimensions with mass-params."));
        }
        a.leaves_out =
            bodies.deforming.iter().filter(|(_, reads, mass)| reads.iter().any(|k| a.coupled.contains(k)) && *mass != Some(0.0)).map(|(l, _, mass)| left_out(l, *mass)).collect();
    }
    for (a, sizes) in shaped {
        let follows: Vec<&ink_lang::Item> = items.iter().filter(|it| env.deps.reads_any(&v.doc.g, it.shape, |k| sizes.contains(&k))).collect();
        for it in follows {
            let who = v.doc.named(it);
            let mass = match ink_lang::materials::mass_density(&mut v.doc, &who, &it.attrs, None)? {
                Some((rho, _)) => {
                    v.want(&[rho])?;
                    weigh(v, it.shape, Some(rho), false).map_err(|_| InkError::time_limit(format!("measuring the mass of {who}")))?.map(|m| m.sums[0])
                }
                None => None,
            };
            model.actuators[a].leaves_out.push(left_out(&it.label, mass));
        }
    }
    Ok(())
}
