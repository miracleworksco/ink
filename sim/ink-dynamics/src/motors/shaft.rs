//! Side pull at a motor flange. A maker's single test point gives no curve to extrapolate.
use super::{J, json, parent, piece, timed};
use crate::coupling::{Couple, related};
use crate::{Read, V3, joint_axis, riding};
use ink_core::v3::{add, cross, direction, dot, norm, scale, sub};
use ink_lang::view::ModelView;
use ink_lang::{Item, Value, Xf};

const TENSION: &str = "state the installed tension of the belt, chain or cable with (tension FORCE EFFICIENCY) on the drive, or give the tension in its coupling";
const LIMIT: &str = "place the motor with its record giving mechanical.max-radial-load-N and mechanical.max-radial-load-offset-mm from the flange";
const FLANGE: &str = "the turning joint is not located at a known motor mounting face or shaft shoulder";

fn open(why: &str) -> J {
    json!({"status":"unknown", "detail":why})
}

fn mechanical<'a>(s: &'a ModelView, item: &Item) -> Option<&'a J> {
    let body = s.doc.body(&item.instance.as_ref()?.0)?;
    let record = body
        .attrs
        .iter()
        .find_map(|(k, v)| match v {
            Value::Data(d) if k == "spec" && d.has("motor") => Some(d.value()),
            _ => None,
        })
        .or_else(|| s.doc.body_record(body))?;
    record.get("mechanical")
}

fn rating(s: &ModelView, item: &Item) -> Option<(f64, f64)> {
    let m = mechanical(s, item)?;
    let (f, d) = (m["max-radial-load-N"].as_f64()?, m["max-radial-load-offset-mm"].as_f64()?);
    (f > 0. && d >= 0.).then_some((f, d))
}

// A family figure is context for the author, never a limit for this shaft.
fn reference(s: &ModelView, item: &Item, force: f64) -> String {
    let Some(r) = mechanical(s, item).and_then(|m| m.get("radial-load-reference")) else { return String::new() };
    let (Some(load), Some(at), Some(who)) = (r["load-N"].as_f64(), r["offset-mm"].as_f64(), r["applies-to"].as_str()) else { return String::new() };
    if load <= 0. || at < 0. || who.trim().is_empty() {
        return String::new();
    }
    format!(". The reference figure for {who} is {load} N at {at} mm. This pull is {:.2} times that figure, which is unconfirmed for this motor", force / load)
}

// A joint can turn about anywhere on the axis. Only use its origin for bending if it
// coincides with the rated datum of this motor (the housing can be a sibling).
fn flange(s: &mut ModelView, items: &[Item], item: &Item, origin: V3, axis: V3) -> bool {
    let file = piece(s, item).map(|p| p.file);
    let shoulder =
        items.iter().filter_map(|i| s.doc.body(&i.instance.as_ref()?.0)).any(|body| Some(body.scope().file) == file && body.frames.iter().any(|(k, _)| k == "shaft-shoulder"));
    let datum = if shoulder { "shaft-shoulder" } else { "mount" };
    items.iter().any(|i| {
        let Some((name, at)) = &i.instance else { return false };
        let Some(body) = s.doc.body(name) else { return false };
        if Some(body.scope().file) != file {
            return false;
        }
        let Some(&(_, mount)) = body.frames.iter().find(|(k, _)| k == datum) else { return false };
        let face = s.doc.compose(&mount, at);
        let m = crate::placement_at(&s.doc, &face, &s.ctx);
        norm(sub([m[9], m[10], m[11]], origin)) < 1e-8 && dot([m[2], m[5], m[8]], axis).abs() > 1. - 1e-10
    })
}

// Between wheels shear is constant and bending varies linearly, so it suffices
// to cut on both sides of each wheel. An inclined cable exerts an axial
// force off centre, so bending as well as shear can jump at a wheel.
// Excess inside rules out a yes but cannot prove failure at the flange.
#[derive(Default)]
struct Sections {
    offset: f64,
    shear: f64,
    bending: f64,
}

impl Sections {
    fn include(&mut self, origin: V3, axis: V3, pulls: &[(V3, V3, f64)]) {
        let z = |p| dot(sub(p, origin), axis);
        for &(p, _, _) in pulls {
            let d = z(p);
            self.offset = self.offset.max(d.abs());
            for outside in [false, true] {
                let (mut f, mut b, mut df, mut db) = ([0.; 3], [0.; 3], 0., 0.);
                let cut = add(origin, scale(axis, d));
                for &(q, force, error) in pulls {
                    let beyond = (z(q) - d) * d.signum();
                    if beyond < 0. || (outside && beyond == 0.) {
                        continue;
                    }
                    f = add(f, force);
                    b = add(b, cross(sub(q, cut), force));
                    df += error;
                    db += norm(sub(q, cut)) * error;
                }
                let upper = |v: f64| if v.is_finite() { v } else { f64::INFINITY };
                self.shear = self.shear.max(upper(norm(cross(axis, f)) + df));
                self.bending = self.bending.max(upper(norm(cross(axis, b)) + db));
            }
        }
    }
}

#[derive(Default)]
struct Peak {
    force: f64,
    bend: f64,
    upper_force: f64,
    upper_bend: f64,
    failed: bool,
    uncertain: bool,
    sections: Sections,
}

impl Peak {
    // Compare force and bending at the SAME moment. Two different peaks cannot establish a no.
    fn include(&mut self, (f, b): (f64, f64), (df, db): (f64, f64), (rf, rb): (f64, f64), (limit, at): (f64, f64)) {
        // Report the whole physical load, including unbalance. Rounding
        // enlarges the uncertainty of the comparison, not the load itself.
        self.force = self.force.max(f + df);
        self.bend = self.bend.max(b + db);
        let (df, db) = (crate::add_up(df, rf), crate::add_up(db, rb));
        self.upper_force = self.upper_force.max(f + df);
        self.upper_bend = self.upper_bend.max(b + db);
        // A rounded equality is not an overload. A couple left by opposing
        // pulls can bend the shaft more than the net pull at the rated point.
        let beyond = |value: f64, max: f64| value - max > crate::model::ROUNDING * value;
        self.failed |= beyond(f - df, limit) && beyond(b - db, limit * at);
        self.uncertain |= !(f + df <= limit && b + db <= limit * at) || beyond(b, f * at);
    }
}

fn motion(run: &Read, joint: &str, axis: usize, wheels: bool, rating: (f64, f64), peak: &mut Peak) -> Result<(), String> {
    let r = run.model.reactions.iter().position(|r| r.path == joint).ok_or("no reaction for the motor joint")?;
    if wheels && !run.model.coupled(r) {
        return Err("the drive load is missing from the reaction".into());
    }
    let missing = run.model.blocks_reaction(r);
    if !missing.is_empty() {
        return Err(format!("missing moving mass for {}", run.model.massless_said(&missing)));
    }
    let across = |v: V3| v[(axis + 1) % 3].hypot(v[(axis + 2) % 3]);
    let mut refused = None;
    for (_, m) in &run.at {
        if let Some(why) = run.model.reaction_refused(r, m) {
            refused.get_or_insert(why.why);
            continue;
        }
        let frame = m.reactions[r].frame;
        let pulls = run.model.shaft_pulls(r, m).ok_or("the individual wheel loads are unknown")?;
        peak.sections.include([frame[9], frame[10], frame[11]], [frame[axis], frame[axis + 3], frame[axis + 6]], &pulls);
        let (force, moment) = m.reactions[r].local();
        let (mut df, mut db) = crate::reaction_bound(run, joint, m.t);
        for (f, b) in crate::reaction_moves(run, joint, m.t, None) {
            df += across(f);
            db += across(b);
        }
        peak.include((across(force), across(moment)), (df, db), crate::reaction_rounding(run, joint, m.t, None), rating);
    }
    if let Some(why) = refused {
        return Err(why);
    }
    if run.at.is_empty() || run.steps.as_ref().is_some_and(|s| !s.unchecked.is_empty() || !s.strays.is_empty()) {
        return Err("the solver could not follow the whole motion".into());
    }
    Ok(())
}

// A pure twist cannot bend the shaft. Thrust can, unless its line is
// the axis itself. Require constant directions and offsets, never just the
// alignment seen at the current instant.
fn axial(s: &mut ModelView, items: &[Item], joint: &str, path: &str, f: [u32; 3], m: [u32; 3], at: Option<Xf>) -> Option<bool> {
    let (item, k) = items.iter().find_map(|it| Some((it, it.links.iter().position(|l| l.path == joint)?)))?;
    let j = item.links[k].joint.as_ref()?;
    let above = item.links[..k].iter().fold(s.doc.identity(), |xf, l| s.doc.compose(&l.at, &xf));
    let base = s.doc.compose(&j.anchor, &above);
    let fixed = |v: [u32; 3]| {
        let [a, b, c] = v.map(|n| s.doc.g.as_const(n));
        Some([a?, b?, c?])
    };
    let axis = fixed(base.r.map(|r| r[j.axis]))?;
    let along = |v: V3| norm(v).is_finite() && norm(cross(axis, v)) <= 8. * f64::EPSILON * norm(v);
    // The magnitude may vary while all transverse components stay zero.
    let parallel = |v: [u32; 3]| {
        fixed(v).is_some_and(along)
            || v.into_iter().enumerate().all(|(i, n)| {
                let mut unit = [0.; 3];
                unit[i] = 1.;
                s.doc.g.as_const(n) == Some(0.) || along(unit)
            })
    };
    if !parallel(f) || !parallel(m) {
        return Some(false);
    }
    if fixed(f) == Some([0.; 3]) {
        return Some(true);
    }
    let location = at.or_else(|| items.iter().find(|i| i.label == path)?.instance.as_ref().map(|(_, xf)| *xf))?;
    Some(along(sub(fixed(location.t)?, fixed(base.t)?)))
}

struct Attachment<'a> {
    why: String,
    single: Option<&'a Item>,
    weight_only: bool,
    /// The motor's own key and nothing else.
    key: bool,
}

// One rigid attachment transfers one resultant to the shaft. Translating it
// to any cut up to the far edge adds at most reach × transverse force to the
// bending there. Separate attachments can cancel at the flange.
fn reach(s: &mut ModelView, motor: &Item, part: &Item, origin: V3, axis: V3) -> Option<f64> {
    if [motor, part].iter().any(|i| s.doc.placed_reads(std::slice::from_ref(*i)).into_iter().any(|n| timed(s, n))) {
        let held = s.held();
        let rigid = s.set_motion(s.doc.t_span).is_ok() && ink_lang::motion::carried(s, motor, part).is_some();
        s.put_back(held);
        if !rigid {
            return None;
        }
    }
    extent(s, part, origin, axis)
}

fn extent(s: &mut ModelView, part: &Item, origin: V3, axis: V3) -> Option<f64> {
    let (lo, hi, _) = s.item_bounds_checked(part).ok()?.0?;
    let mut d = 0_f64;
    for corner in 0..8 {
        let p = std::array::from_fn(|k| if corner >> k & 1 == 0 { lo[k] } else { hi[k] });
        let z = dot(sub(p, origin), axis);
        if !z.is_finite() {
            return None;
        }
        d = d.max(z.abs());
    }
    Some(d)
}

// The key a motor comes with rides its rotor without a joint, in the same file, fits in the key its record gives, side for side,
// and is at the shaft: its middle is no further from the axis than the shaft is wide.
fn supplied_key(s: &mut ModelView, motor: &Item, part: &Item, origin: V3, axis: V3) -> bool {
    let file = |i: &Item| Some(s.doc.body(&i.instance.as_ref()?.0)?.scope().file);
    if part.links.last().is_none_or(|l| l.joint.is_some()) || file(motor).is_none() || file(motor) != file(part) {
        return false;
    }
    let Some(record) = motor.instance.as_ref().and_then(|(name, _)| s.doc.body_record(s.doc.body(name)?)) else { return false };
    let size = |k: &str| record["geometry"][k].as_f64();
    let (Some(width), Some(length), Some(shaft)) = (size("key-width"), size("key-length"), size("shaft-diameter")) else { return false };
    let mut key = [width, size("key-height").unwrap_or(width), length];
    // Its box in its own coordinates, so the way the machine lies changes nothing.
    let (mut own, identity) = (part.clone(), s.doc.identity());
    let Some(at) = own.instance.as_mut().map(|(_, xf)| std::mem::replace(xf, identity)) else { return false };
    let Ok((Some((lo, hi, slack)), _)) = s.item_bounds_checked(&own) else { return false };
    let mut sides: V3 = std::array::from_fn(|k| hi[k] - lo[k]);
    [&mut key, &mut sides].into_iter().for_each(|d| d.sort_by(f64::total_cmp));
    let m = crate::placement_at(&s.doc, &at, &s.ctx);
    let mid: V3 = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.);
    let mid: V3 = std::array::from_fn(|i| m[9 + i] + (0..3).map(|k| m[3 * i + k] * mid[k]).sum::<f64>());
    (0..3).all(|k| sides[k] <= key[k] + 2. * slack) && norm(cross(axis, sub(mid, origin))) <= shaft
}

// A drawn transmission can carry its specification without any force relations.
// Its geometry identifies it, never its name or its working load.
fn transmission(record: &J) -> bool {
    let g = &record["geometry"];
    record.get("belt").is_some()
        || (record.get("chain").is_some() && (g.get("links").is_some() || g.get("roller-diameter").is_some()))
        || record.get("wire-rope").is_some()
        || g.get("chain-pitch").is_some()
        || (g.get("teeth").is_some() && ["pitch", "module", "module-mm", "pressure-angle", "groove-polygon"].iter().any(|&k| g.get(k).is_some()))
}

struct End<'a> {
    path: String,
    joint: Option<String>,
    couple: Option<&'a Couple>,
    sign: f64,
    cable: bool,
}

pub(super) fn check(s: &mut ModelView, target: &str, items: &[Item], rows: &mut Vec<J>) {
    let drives = super::actuators(items);
    if rows.is_empty() && drives.is_empty() {
        return;
    }
    let links = related(&mut s.doc, target);
    let ride = |p: &str| riding(items, target, p);
    let end = |p: &str, couple, sign, cable| End { path: p.into(), joint: ride(p), couple, sign, cable };
    let mut ends = vec![];
    // Without (tension ...) a drive generates geometry but no coupled spans.
    for it in items {
        for (k, v) in it.attrs.iter() {
            let Value::Data(d) = v else { continue };
            if k == "drive" && d.value()["coupled"] == false {
                for part in d.value()["stations"].as_array().into_iter().flatten().filter(|p| p["kind"] != "clamp").filter_map(|p| p["part"].as_str()) {
                    ends.push(end(&format!("{}/{part}", parent(&it.label)), None, 0., false));
                }
            }
        }
    }
    for l in &links {
        let Some(kind) = &l.kind else { continue };
        if matches!(kind.name.as_str(), "belt-span" | "belt-drive" | "chain-drive" | "chain-span" | "cable-span" | "gear-mesh" | "rack-mesh" | "bevel-mesh") {
            let cable = kind.name == "cable-span";
            ends.push(end(&l.a, l.couple.as_ref(), -1., cable));
            ends.push(end(&l.b, l.couple.as_ref(), 1., cable));
        }
    }
    // Follow each turning actuator through everything its shaft carries.
    // A bare effort claim can cover torque and still leave this question open.
    let shafts: Vec<_> = drives.into_iter().filter_map(|(path, j)| j.turn.then_some(path)).collect();
    let (carried, partial) = crate::carried(items, &shafts);
    let placed = crate::clause::loads_under(&mut s.doc, target);
    let mut loads: Vec<_> = s.doc.forms::<crate::Load>().filter(|l| l.run).map(|l| (l.path.clone(), l.force, l.torque, l.at)).collect();
    loads.extend(placed.into_iter().map(|l| (l.path, l.force, l.torque, l.at)));
    let mut extra = std::collections::HashMap::new();
    let mut motors: std::collections::HashMap<String, &Item> = std::collections::HashMap::new();
    for ((path, parts), shared) in shafts.iter().zip(carried).zip(partial) {
        let driven = ends.iter().any(|e| e.joint.as_ref() == Some(path));
        let own = rows.iter().find(|r| r["path"] == *path).and_then(|r| r["on"].as_array());
        let line = joint_axis(s, items, target, path).filter(|l| l.0);
        let rides: Vec<&Item> = items.iter().filter(|i| i.instance.is_some() && i.label != *path && parts.contains(&i.label)).collect();
        // The body whose record the motor's is. Placed assemblies below the joint, it is the rated one with its mounting face at
        // the joint: a motor further out along a link has its own elsewhere.
        let motor = match own.and_then(|o| o.first()).and_then(|p| items.iter().find(|m| *p == m.label)) {
            Some(own) => Some(own),
            None => line.and_then(|(_, o, a)| rides.iter().copied().find(|i| rating(s, i).is_some() && flange(s, items, i, o, a))),
        };
        if !driven && motor.is_none() {
            continue;
        }
        if let Some(m) = motor {
            motors.insert(path.clone(), m);
        }
        let wheel = |p: &str| ends.iter().any(|e| p == e.path || p.strip_prefix(&e.path).is_some_and(|tail| tail.starts_with('/')));
        // A set screw seated in a wheel is part of that wheel. The reaction
        // still includes its mass. Loads written on it remain separate.
        let wheel_screw = |i: &Item| {
            let Some(l) = i.links.last() else { return false };
            let [rest] = l.on.as_slice() else { return false };
            l.joint.is_none()
                && rest.up == 0
                && wheel(&format!("{}/{}", parent(&l.path), rest.path))
                && i.attrs.iter().any(|(k, v)| k == "spec" && matches!(v, Value::Data(d) if d.value()["kind"] == "set screw"))
        };
        // Whatever rides the shaft loads it, whichever file draws it and whatever it says it is. Only the shaft itself does not:
        // the body the joint is on, or the only one that rides. The motor's key is told apart, not left out.
        let (keys, attached): (Vec<&Item>, Vec<&Item>) = rides
            .iter()
            .filter(|i| !(wheel(&i.label) || wheel_screw(i) || rides.len() == 1 && motor.is_some_and(|m| m.label == i.label)))
            .partition(|i| motor.zip(line).is_some_and(|(m, (_, o, a))| supplied_key(s, m, i, o, a)));
        let written: Vec<_> = loads
            .iter()
            .filter_map(|(p, force, torque, at)| {
                if !parts.contains(p) || axial(s, items, path, p, *force, *torque, *at) == Some(true) {
                    return None;
                }
                let point = at.is_none() && torque.iter().all(|&n| s.doc.g.as_const(n) == Some(0.)) && (s.doc.t_span.is_some() || !force.iter().any(|&n| timed(s, n)));
                Some((p, point))
            })
            .collect();
        let coupling = links.iter().filter(|l| l.couple.as_ref().is_some_and(|c| !c.torque())).flat_map(|l| [&l.a, &l.b]).find(|p| parts.contains(*p) && !wheel(p));
        let other = written.first().map(|l| l.0).or_else(|| shared.first()).or_else(|| attached.first().map(|i| &i.label)).or(coupling);
        if let Some(p) = other {
            let weight_only = !driven && written.is_empty() && coupling.is_none();
            let single = match attached.as_slice() {
                [part] if !driven && shared.is_empty() && coupling.is_none() && (written.is_empty() || matches!(written.as_slice(), [(path, true)] if **path == part.label)) => {
                    Some(*part)
                }
                _ => None,
            };
            extra.insert(
                path.as_str(),
                Attachment { why: format!("the reaction at the flange does not settle the load inside the shaft up to {p}"), single, weight_only, key: false },
            );
        } else if let [key, ..] = keys.as_slice()
            && !driven
        {
            let why = format!("the reaction at the flange does not settle the load inside the shaft up to {}", key.label);
            extra.insert(path.as_str(), Attachment { why, single: Some(*key).filter(|_| keys.len() == 1), weight_only: true, key: true });
        }
    }
    // A torque-only coupling turns a separate joint without saying the motor carries
    // the wheel's side load. Don't borrow that joint's reaction.
    let separate: Vec<_> = links
        .iter()
        .filter(|l| l.couple.as_ref().is_some_and(Couple::torque))
        .flat_map(|l| {
            let (a, b) = (ride(&l.a), ride(&l.b));
            [(a.clone(), b.clone()), (b, a)]
        })
        .collect();
    let drawn = items.iter().any(|it| {
        it.attrs.iter().any(|(k, v)| k == "spec" && matches!(v, Value::Data(d) if transmission(d.value())))
            || it.instance.as_ref().and_then(|(name, _)| s.doc.body(name)).and_then(|b| s.doc.body_record(b)).is_some_and(transmission)
    });
    let transmission = drawn || !ends.is_empty() || !separate.is_empty();
    if !transmission && extra.is_empty() {
        return;
    }
    for path in &shafts {
        if ends.iter().any(|e| e.joint.as_ref() == Some(path)) && !rows.iter().any(|r| r["path"] == *path) {
            rows.push(json!({"path":path,"on":[]}));
        }
    }
    let mut run = None;
    let mut keyed: Vec<(usize, J)> = vec![];
    for (k, row) in rows.iter_mut().enumerate() {
        // Account for every motor in a transmission design, even when the design
        // never connects its drawn belt or a separately turned wheel to the shaft.
        if transmission && row["turns"] != false && !row["on"][0].is_null() {
            row["shaft_load"] = if drawn && ends.is_empty() && separate.is_empty() {
                open("the transmission is drawn without a drive or coupling giving its pull on this shaft")
            } else {
                json!({"status":"unknown","detail":"no drive or coupling states a sideways pull on this motor shaft","no_side_load":true})
            };
        }
        let Some(path) = row["path"].as_str() else { continue };
        let item = items.iter().find(|i| row["on"][0] == i.label).or_else(|| motors.get(path).copied());
        let Some(joint) = ride(path) else {
            // A still case can be the only piece with a record. A wheel carrying
            // another piece of its file is a candidate, never evidence of a load.
            let Some(item) = item else { continue };
            let file = piece(s, item).map(|p| p.file);
            if let Some(e) = ends.iter().find(|e| {
                let p = &e.path;
                items.iter().flat_map(|i| &i.links).any(|l| l.path == *p && l.reads.iter().any(|r| format!("{}/{r}", parent(p)) == path))
                    || items.iter().any(|i| {
                        (i.label == *p || i.label.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
                            && i.instance.as_ref().and_then(|(n, _)| s.doc.body(n)).map(|b| b.scope().file) == file
                    })
            }) {
                row["shaft_load"] = open(if e.couple.is_none_or(|c| c.pretension.is_none()) { TENSION } else { "no turning joint connects this motor to the drive" });
            }
            continue;
        };
        // A piece that rides another motor's shaft is that one's load, and answered there.
        if path != joint && motors.contains_key(&joint) {
            continue;
        }
        let on: Vec<_> = ends.iter().filter(|e| e.joint.as_ref() == Some(&joint)).collect();
        let unverified = extra.get(joint.as_str());
        let torque_only = separate.iter().any(|(a, _)| a.as_ref() == Some(&joint));
        // A load written directly on the shaft can still fail, even with
        // another wheel on the same axis whose pull is unaccounted for.
        let mut separate_pull = None;
        let mut just_torque = false;
        if on.is_empty() {
            // Follow a train of torque couplings to the wheel, once per
            // joint even if the coupling graph closes on itself.
            let mut reached = std::collections::HashSet::new();
            let mut next = vec![joint.as_str()];
            while let Some(here) = next.pop() {
                if reached.insert(here) {
                    next.extend(separate.iter().filter(|(a, _)| a.as_deref() == Some(here)).filter_map(|(_, b)| b.as_deref()));
                }
            }
            let other: Vec<_> = ends.iter().filter(|e| e.joint.as_deref().is_some_and(|j| reached.contains(j))).collect();
            if !other.is_empty() {
                separate_pull = Some(if other.iter().any(|e| e.couple.is_none_or(|c| c.pretension.is_none())) {
                    TENSION.to_string()
                } else {
                    "a shaft coupling passes torque only. It does not say whether the motor carries the wheel's sideways pull".to_string()
                });
            } else if torque_only {
                just_torque = true;
                separate_pull = Some("a shaft coupling passes torque only. It states no sideways pull on the motor shaft".to_string());
            } else if let Some((true, o, a)) = joint_axis(s, items, target, &joint)
                && let Some(wheel) = ends.iter().find(|e| {
                    let Some(other) = e.joint.as_deref() else { return false };
                    let Some((true, p, b)) = joint_axis(s, items, target, other) else { return false };
                    if norm(cross(a, b)) >= 1e-8 {
                        return false;
                    }
                    // A parallel axis inside the rotor's transverse extent is
                    // reason to ask about a wheel, never evidence it is fixed.
                    let radial = cross(cross(a, sub(p, o)), a);
                    let Some(dir) = direction(radial) else { return true };
                    item.and_then(|motor| extent(s, motor, o, dir)).is_some_and(|r| norm(radial) <= r)
                })
            {
                let mut why = format!("{} turns near this shaft on a separate joint. The model does not establish whether the motor carries its pull", wheel.path);
                // The pull on that wheel is known independently of which shaft carries it.
                if let Some((force, _, _)) = installed(s, o, a, ends.iter().filter(|e| e.path == wheel.path), &mut Sections::default()) {
                    why.push_str(&format!(". Installed pull on the wheel is {force:.2} N"));
                    if let Some(item) = item {
                        why.push_str(&reference(s, item, force));
                    }
                }
                separate_pull = Some(why);
            } else if drawn && ends.is_empty() {
                separate_pull = Some("The transmission is drawn without a drive or coupling giving its pull on this shaft.".to_string());
            }
            if let Some(why) = &separate_pull {
                row["shaft_load"] = open(why);
                if just_torque && unverified.is_none_or(|a| a.weight_only) {
                    row["shaft_load"]["no_side_load"] = json!(true);
                }
            }
            if unverified.is_none() {
                continue;
            }
            if unverified.is_some_and(|a| a.key) {
                keyed.push((k, row["shaft_load"].clone()));
            }
        }
        if on.iter().any(|e| e.couple.is_none_or(|c| c.pretension.is_none())) {
            row["shaft_load"] = open(TENSION);
            continue;
        }
        let Some(item) = item else {
            row["shaft_load"] = open(LIMIT);
            continue;
        };
        let rated = rating(s, item);
        let weight_only = separate_pull.is_none() && unverified.is_some_and(|a| a.weight_only);
        if rated.is_none() && on.is_empty() {
            if weight_only {
                row["shaft_load"] = json!({"status":"unknown","detail":"the motor has no radial load rating for the weight of its attachments","weight_only":true});
            } else if separate_pull.is_none() && !torque_only {
                row["shaft_load"] = open(LIMIT);
            }
            continue;
        }
        let Some((true, origin, axis)) = joint_axis(s, items, target, &joint) else {
            row["shaft_load"] = open(FLANGE);
            continue;
        };
        if !flange(s, items, item, origin, axis) {
            row["shaft_load"] = open(FLANGE);
            continue;
        }
        if crate::divided(&s.doc).iter().any(|d| d.path == joint) {
            row["shaft_load"] = open("other supports share the shaft load");
            continue;
        }
        let mut peak = Peak::default();
        let Some((installed, bending, offset)) = installed(s, origin, axis, on.iter().copied(), &mut peak.sections) else {
            row["shaft_load"] = open("the drive's line of pull is unknown or has a component along the shaft");
            continue;
        };
        let Some((limit, at)) = rated else {
            row["shaft_load"] = open(LIMIT);
            if !on.is_empty() {
                let why = reference(s, item, installed);
                let more = if why.is_empty() { format!(". To check it, {LIMIT}") } else { why };
                row["shaft_load"] = open(&format!("Installed pull {installed:.2} N at up to {offset:.2} mm from the mounting face or shaft shoulder{more}"));
                row["shaft_load"]["installed_N"] = json!(installed);
                row["shaft_load"]["offset_mm"] = json!(offset);
            }
            continue;
        };
        // The machine's interval, not the union with examples in imported files.
        let span = s.doc.t_span;
        if span.is_none_or(|(lo, hi)| (lo..=hi).contains(&s.ctx.t)) {
            peak.include((installed, bending), (0., 0.), (0., 0.), (limit, at));
        } else {
            peak.sections = Sections::default();
        }
        let j = items.iter().flat_map(|it| &it.links).find(|l| l.path == joint).unwrap().joint.as_ref().unwrap();
        let why = if span.is_none()
            && (items.iter().flat_map(|it| &it.links).filter_map(|l| l.joint.as_ref()).any(|j| timed(s, j.drive))
                || on.iter().filter_map(|e| e.couple).flat_map(Couple::fields).any(|n| timed(s, n)))
        {
            Some("declare the motion with t-span".into())
        } else if !s.ctx.p_spans.is_empty() {
            Some("the reaction is known only at one parameter value".into())
        } else if crate::gravity(&s.doc).is_none() {
            Some("declare gravity to check the reaction during motion".into())
        } else {
            match run.get_or_insert_with(|| crate::read(s, target, span).map_err(|e| e.message)) {
                Ok(r) => motion(r, &joint, j.axis, !on.is_empty(), (limit, at), &mut peak).err(),
                Err(e) => Some(e.clone()),
            }
        };
        let distance = unverified.and_then(|a| a.single).and_then(|part| reach(s, item, part, origin, axis));
        let unverified = unverified.filter(|_| !distance.is_some_and(|d| d <= at && peak.upper_bend + d * peak.upper_force <= limit * at));
        let sections = &peak.sections;
        let offset = offset.max(sections.offset);
        // Turned with the machine, a wheel at the rated point is off it by its last digits.
        let past = offset - at > crate::model::ROUNDING * offset;
        let inside = sections.shear > limit || sections.bending > limit * at;
        let status = if peak.failed {
            "failed"
        } else if why.is_some() || separate_pull.is_some() || unverified.is_some() || peak.uncertain || past || inside {
            "unknown"
        } else {
            "estimated"
        };
        let scope = if why.is_none() {
            "Estimated peak pull up to"
        } else if installed == peak.force {
            "Installed pull"
        } else {
            "Observed pull"
        };
        let reason = if status == "unknown" {
            why.as_deref().or(separate_pull.as_deref()).or_else(|| unverified.map(|a| a.why.as_str())).unwrap_or(if past {
                "The outermost wheel is beyond the rated point."
            } else {
                "The maker's point does not settle this load."
            })
        } else {
            ""
        };
        let station = if let Some(d) = distance {
            format!(", attachment reaches {d:.2} mm from the mounting face or shaft shoulder")
        } else if on.is_empty() {
            String::new()
        } else {
            format!(", outermost wheel {offset:.2} mm from the mounting face or shaft shoulder")
        };
        let mut detail = if on.is_empty() && why.is_some() && !peak.failed {
            format!("The load on the attached parts is not checked: {reason}")
        } else {
            format!("{scope} {:.2} N{station}, bending up to {:.2} N mm. The maker allows {limit} N at {at} mm. {reason}", peak.force, peak.bend)
        };
        if torque_only && status == "unknown" && separate_pull.is_none() {
            detail.push_str(" The shaft coupling passes torque only. It gives no sideways force on the motor shaft.");
        }
        if inside && status == "unknown" && sections.shear.is_finite() && sections.bending.is_finite() {
            detail.push_str(&format!(" Shaft sections reach up to {:.2} N shear and {:.2} N mm bending under the wheel loads.", sections.shear, sections.bending));
        }
        row["shaft_load"] = json!({"status":status,"detail":detail.trim(),"limit_N":limit,"rated_offset_mm":at});
        if just_torque && status == "unknown" && why.is_none() && unverified.is_none() && peak.upper_force <= limit / 4. && extra.get(joint.as_str()).is_some_and(|a| a.weight_only)
        {
            row["shaft_load"]["no_side_load"] = json!(true);
        }
        if weight_only {
            row["shaft_load"]["weight_only"] = json!(true);
        }
        if let Some(d) = distance {
            row["shaft_load"]["reach_mm"] = json!(d);
        }
        if !on.is_empty() {
            row["shaft_load"]["installed_N"] = json!(installed);
            row["shaft_load"]["installed_bending_N_mm"] = json!(bending);
            row["shaft_load"]["offset_mm"] = json!(offset);
        }
        if why.is_none() {
            row["shaft_load"]["peak_N"] = json!(peak.force);
            row["shaft_load"]["peak_bending_N_mm"] = json!(peak.bend);
        }
    }
    // A motor with its key and nothing else on the shaft has nothing to say, unless what is drawn as the key loads it.
    for (k, before) in keyed {
        let shaft = &rows[k]["shaft_load"];
        let light = shaft["peak_N"].as_f64().zip(shaft["limit_N"].as_f64()).is_none_or(|(peak, limit)| peak <= limit / 4.);
        if shaft["status"] != "failed" && light {
            rows[k]["shaft_load"] = before;
        }
    }
}

// Installation is a separate load case, even when motion cannot be solved. Sum
// vectors and their moments about the flange, including both runs of every wheel.
fn installed<'a>(s: &ModelView, origin: V3, axis: V3, pulls: impl Iterator<Item = &'a End<'a>>, sections: &mut Sections) -> Option<(f64, f64, f64)> {
    let scalar = |n| s.doc.scalar(n, &s.ctx);
    let (mut f, mut b, mut offset) = ([0.; 3], [0.; 3], 0_f64);
    let mut loads = vec![];
    for e in pulls {
        let c = e.couple?;
        let tension = scalar(c.pretension?);
        if !(tension >= 0. && tension.is_finite()) {
            return None;
        }
        for line in &c.lines {
            let mut arm = sub(line.at.map(scalar), origin);
            let u = direction(line.dir.map(scalar))?;
            // A cable span runs from A to B. The line starts at B pointing back
            // to A. Use the tangent point at this end for the flange offset,
            // and keep the full angled force for bending before projecting.
            if e.cable && e.sign < 0. {
                arm = add(arm, scale(u, scalar(line.length?)));
            }
            if !e.cable && dot(u, axis).abs() > 1e-8 {
                return None;
            }
            let pull = scale(u, e.sign * tension);
            loads.push((add(origin, arm), pull, 0.));
            f = add(f, pull);
            b = add(b, cross(arm, pull));
            offset = offset.max(dot(arm, axis).abs());
        }
    }
    sections.include(origin, axis, &loads);
    let (f, b) = (norm(cross(axis, f)), norm(cross(axis, b)));
    (f.is_finite() && b.is_finite()).then_some((f, b, offset))
}

#[test]
fn inclined_cables_can_bend_the_shaft_more_just_outside_a_wheel() {
    let mut sections = Sections::default();
    let axis = [0., 0., 1.];
    let pair = [([0., 10., 15.], [20., 0., 54.], 0.), ([0., 10., 5.], [-20., 0., -54.], 0.)];
    sections.include([0.; 3], axis, &pair);
    // 200 N mm at the face. Just past z=5 only the outer drum pulls.
    assert_eq!(sections.shear, 20.);
    assert!((sections.bending - 540_f64.hypot(200.)).abs() < 1e-9);
}
