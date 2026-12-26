//! Every motor placed in a design, for a proof to ask it, or name it with why nothing here can.
mod shaft;
use crate::package::{Rms, actuators, effort_claim};
use crate::path;
use crate::simulation::Command;
use crate::{drive_rate, gravity, joint};
use ink_core::eval::{Ctx, eval_interval};
use ink_core::graph::{NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_lang::view::ModelView;
use ink_lang::{AssertDef, Claim, Cmp, Item, Joint, Quantity, Scope, Value};
use serde_json::{Value as J, json};
use std::collections::HashMap;

/// A piece of a motor: a body whose file's record is a motor's.
struct Piece {
    label: String,
    body: String,
    file: u32,
    /// The assembly it is placed in.
    of: String,
    /// The most its record says it ever gives, N mm.
    most: Option<f64>,
    /// Its current is its driver's, whatever it carries: so is its heat.
    stepper: bool,
}

/// The body, where its file's record says it is a motor.
fn piece(s: &ModelView, it: &Item) -> Option<Piece> {
    let body = s.doc.body(&it.instance.as_ref()?.0)?;
    let said = body.attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == "spec" => d.value().get("motor"),
        _ => None,
    });
    let motor = said.or_else(|| s.doc.record_of(body.scope())?.get("motor").filter(|m| m.is_object()))?;
    let most = ["stall-torque-Nm", "peak-torque-Nm"].iter().filter_map(|k| motor.get(k)?.as_f64()).reduce(f64::max).map(|x| 1000.0 * x);
    let stepper = motor.get("step-angle-deg").is_some();
    Some(Piece { label: it.label.clone(), body: it.instance.as_ref()?.0.clone(), file: body.scope().file, of: parent(&it.label).into(), most, stepper })
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(up, _)| up)
}

/// In a few words, and in full.
type Why = (&'static str, &'static str);
const STILL: Why =
    ("a still part", "placed as a still part, so nothing says how fast it turns: place the `drive` assembly of its file, where it has one, turned by the angle the motion needs");
const NO_CURVE: Why = ("no curve", "the motor's file gives no torque over speed at this supply");
const FLAT: Why = ("one limit for every speed", "the joint states a limit that is the same at every speed, not the maker's torque over speed");
const UNASKED: Why = ("not asked", "the torque over speed is known and no requirement asks it: (require NAME (within-ratings PATH)), PATH the motor's assembly or one above it");
const TOO_FAST: &str = "the motion turns the drive no faster than its torque is known: past there it gives none";

const CROSSED: &str = "the limits the drive's joint states, which change with time, leave it something to give at every moment";

const CLAIMED: Why = ("no answer", "its joint claims its limits, and this proof has no answer to that claim");
const NO_MOTOR: Why =
    ("no motor's record", "a driven joint with no motor's record, and no requirement holds it to its limits: (effort-limits LO HI) in place of (actuator LO HI) asks them");

/// A row for each motor under `target`: its `path`, the instance paths its ratings are answered `on`, the `claim` that holds it
/// to its torque over speed where its joint makes one, and `why` it is not checked where no requirement does.
pub(crate) fn motors(s: &mut ModelView, target: &str) -> Vec<J> {
    let Ok(items) = s.doc.items(target) else { return Vec::new() };
    let mut joints: Vec<(String, Joint)> = Vec::new();
    for l in items.iter().flat_map(|it| &it.links) {
        if let Some(j) = &l.joint
            && !joints.iter().any(|(p, _)| *p == l.path)
        {
            joints.push((l.path.clone(), j.clone()));
        }
    }
    let pieces: Vec<Piece> = items.iter().filter_map(|it| piece(s, it)).collect();
    // A part may be a drive's load that no joint shows to be: one that shares its input, or is moved by no joint at all.
    let (beside, loose) = path::beside(&mut s.doc, target, &items);
    let loose = loose.map(|part| format!("{part} is moved by no joint."));
    let mut out = Vec::new();
    for (path, j) in actuators(&items) {
        let Some(l) = joint::effort(&j) else { continue };
        // At rest a curve is one number.
        let curve = !timed(s, j.drive) || timed(s, l.lo) || timed(s, l.hi);
        let none = [l.lo, l.hi].iter().all(|&n| s.doc.g.as_const(n).is_some_and(f64::is_infinite));
        let own: Vec<&Piece> = pieces.iter().filter(|p| p.label == path || p.of == path).collect();
        let labels: Vec<&str> = own.iter().map(|p| p.label.as_str()).collect();
        // A limit its author wrote as a claim, of no motor's record and no curve, is asked as one.
        if l.claimed && !curve && labels.is_empty() {
            continue;
        }
        let (brief, why) = match (labels.is_empty(), l.claimed) {
            _ if curve && gravity(&s.doc).is_none() => ("no gravity", crate::NOT_CHECKED),
            (_, true) if curve => CLAIMED,
            (true, _) => NO_MOTOR,
            _ if none => NO_CURVE,
            _ if curve => UNASKED,
            _ => FLAT,
        };
        let beside = beside.iter().find(|b| b.drive == path).map(|b| b.said()).or_else(|| loose.clone());
        let stepper = !own.is_empty() && own.iter().all(|p| p.stepper);
        let most = own.iter().find_map(|p| p.most).filter(|_| j.turn).or_else(|| at_rest(s, &j, l.lo, l.hi));
        let cool = most.map_or(Vec::new(), |most| cools(s, &path, most));
        let by_speed = drive_rate(&mut s.doc, &j).is_some_and(|rate| follow_speed(s, rate, l.lo, l.hi));
        out.push(json!({"path": path, "on": labels, "turns": j.turn, "claim": curve.then(|| format!("effort-limits:{path}")), "brief": brief, "why": why, "beside": beside,
            "stepper": stepper, "most": most, "cooled_by": cool, "limits_follow_speed": by_speed}));
    }
    // A piece that turns by a joint above. Its motor's case may be placed an assembly or more above it: the nearest with a
    // still piece of its file, but the design's own, where two pieces are two motors' for all that is known.
    let limited = |path: &str| joints.iter().any(|(at, j)| at == path && joint::effort(j).is_some());
    let turns = |p: &Piece| limited(&p.label) || limited(&p.of);
    let home = |p: &Piece| -> String {
        let cased = |of: &str| pieces.iter().any(|q| q.file == p.file && q.of == of && !turns(q));
        let mut of = p.of.as_str();
        while turns(p) && !cased(of) && parent(of).contains('/') {
            of = parent(of);
        }
        if cased(of) { of.into() } else { p.of.clone() }
    };
    let homes: Vec<String> = pieces.iter().map(home).collect();
    // Its case, its cap and its cover may each be a piece, and a shaft another: what is in one assembly of one file is as many
    // motors as of the piece most often placed, less those that turn.
    let mut told: Vec<(&str, u32)> = Vec::new();
    for (p, at) in pieces.iter().zip(&homes) {
        let group = (at.as_str(), p.file);
        if told.contains(&group) {
            continue;
        }
        told.push(group);
        let all: Vec<&Piece> = pieces.iter().zip(&homes).filter(|(q, at)| (at.as_str(), q.file) == group).map(|(q, _)| q).collect();
        let (turning, still): (Vec<&Piece>, Vec<&Piece>) = all.into_iter().partition(|q| turns(q));
        let mut shafts: Vec<&str> = turning.iter().map(|q| if limited(&q.label) { q.label.as_str() } else { q.of.as_str() }).collect();
        shafts.dedup();
        let jointed = |q: &Piece| joints.iter().any(|(at, _)| *at == q.label);
        // Of as many, the piece with a joint says best which motor is meant.
        let count = |q: &Piece| (still.iter().filter(|r| r.body == q.body).count(), jointed(q));
        let Some(most) = still.iter().copied().rev().max_by_key(|q| count(q)) else { continue };
        for q in still.iter().filter(|q| q.body == most.body).skip(shafts.len()) {
            let (brief, why) = if jointed(q) { NO_CURVE } else { STILL };
            out.push(json!({"path": q.label, "on": [q.label], "claim": null, "brief": brief, "why": why}));
        }
    }
    let named: Vec<String> = out.iter().filter_map(|m| Some(m["path"].as_str()?.to_string())).collect();
    // One its own stiffness holds still is held by that. One written to move still needs what moves its spring's other end.
    let held = |j: &Joint| j.clauses.iter().any(|c| c.head == "stiffness") && !timed(s, j.drive);
    joints.retain(|(path, j)| joint::effort(j).is_none() && !held(j) && !named.contains(path));
    out.extend(unsupplied(s, target, &items, &joints));
    shaft::check(s, target, &items, &mut out);
    out
}

/// The most effort these limits give their joint at rest.
fn at_rest(s: &mut ModelView, j: &Joint, lo: NodeId, hi: NodeId) -> Option<f64> {
    let rate = drive_rate(&mut s.doc, j)?;
    let zero = s.doc.g.constant(0.0);
    // The size of a number, never rounded above it, or None where it reads anything.
    let size = |s: &ModelView, n: NodeId| {
        if s.doc.g.depends_on(n, |_| true) {
            return None;
        }
        let i = eval_interval(&Tape::new(&s.doc.g, n), &Ctx::new(0.0, Vec::new()), [I::point(0.0); 3], None);
        (i.lo.is_finite() && i.hi.is_finite()).then(|| i.lo.max(-i.hi).max(0.0))
    };
    let still = if size(s, rate).is_some() { HashMap::new() } else { HashMap::from([(rate, zero)]) };
    let of = |n: NodeId, s: &mut ModelView| {
        let n = s.doc.g.replace(n, &still);
        size(s, n)
    };
    Some(of(lo, s)?.max(of(hi, s)?))
}

/// The claims that hold the RMS effort of the drive at `path` to less than the `most` it ever gives: a limit no heat reaches
/// says nothing of it.
fn cools(s: &mut ModelView, path: &str, most: f64) -> Vec<String> {
    let own: Vec<u32> = s.doc.forms::<Rms>().filter(|r| r.run && r.path == path).map(|r| r.owns as u32).collect();
    let claims: Vec<(String, NodeId, Cmp, f64)> = (s.doc.asserts.iter())
        .filter_map(|a| match a.claim {
            Claim::Value(n, cmp, limit) => Some((a.name.clone(), n, cmp, limit)),
            _ => None,
        })
        .collect();
    let most = s.doc.g.constant(most);
    let held = |(name, n, cmp, limit): (String, NodeId, Cmp, f64)| {
        let k = own.iter().find(|&&k| s.doc.g.depends_on(n, |v| v == Var::Param(k)))?;
        let n = s.doc.g.subst(n, &[(Var::Param(*k), most)]);
        let x = s.doc.g.as_const(n)?;
        let stands = match cmp {
            Cmp::Lt => x < limit,
            Cmp::Le => x <= limit,
            Cmp::Gt => x > limit,
            Cmp::Ge => x >= limit,
        };
        (!stands).then_some(name)
    };
    claims.into_iter().filter_map(held).collect()
}

/// Each of these joints, no actuator's, that nothing drives and something loads: a motor with no record, or a drive never written.
fn unsupplied(s: &mut ModelView, target: &str, items: &[Item], joints: &[(String, Joint)]) -> Vec<J> {
    if joints.is_empty() {
        return Vec::new();
    }
    let mut loads: Vec<String> = s.doc.forms::<crate::Load>().filter(|l| l.run).map(|l| l.path.clone()).collect();
    loads.extend(crate::clause::loads_under(&mut s.doc, target).into_iter().map(|l| l.path));
    let on: Vec<String> = loads.iter().filter_map(|path| crate::riding(items, target, path)).collect();
    let weighed = gravity(&s.doc).is_some();
    if !weighed && on.is_empty() {
        return Vec::new();
    }
    let span = s.motion.or(s.doc.t_span);
    let run = crate::read_kinematic(s, target, span);
    let mut out = Vec::new();
    for (path, j) in joints {
        let needs = run.as_ref().ok().and_then(|run| run.model.unsupplied_along(path, j.turn, j.axis, run.at.iter().map(|(_, m)| &**m)));
        let unread = timed(s, j.drive) && on.contains(path) && (run.is_err() || run.as_ref().is_ok_and(|r| r.model.moves_undriven(path)));
        let said = match needs {
            Some((effort, t)) => format!("it needs {} {} at t = {}", figures(effort), if j.turn { "N*mm" } else { "N" }, figures(t)),
            None if unread => "it is loaded".into(),
            None if run.as_ref().is_ok_and(|run| run.model.loaded_still(path, j.turn, j.axis, run.at.iter().map(|(_, m)| &**m))) => {
                // At rest a screw or a worm may hold it with no motor.
                let loses = run.as_ref().is_ok_and(|run| run.at.first().is_some_and(|(_, m)| run.model.loses(path, m.t)));
                format!("it stands under load{}", if loses { " (the friction of what couples it may hold some, which Ink does not judge)" } else { "" })
            }
            None => continue,
        };
        let why = format!("{said} and nothing in the design supplies that: say what its motor can give, (actuator LO HI) on its joint, or what couples it to one");
        out.push(json!({"path": path, "on": [], "turns": j.turn, "claim": null, "brief": "nothing supplies it", "why": why}));
    }
    out
}

/// `x` to three figures.
fn figures(x: f64) -> f64 {
    format!("{x:.2e}").parse().unwrap_or(x)
}

/// What a proof asks of `target`'s drives itself (`Package::motor_claims`). One a requirement of ratings covers is asked its
/// torque by that alone.
pub(crate) fn claims(s: &mut ModelView, target: &str) -> Vec<AssertDef> {
    let Ok(items) = s.doc.items(target) else { return Vec::new() };
    let weighed = target == "root" && gravity(&s.doc).is_some();
    let mut out = Vec::new();
    for (path, j) in actuators(&items) {
        let Some(l) = joint::effort(&j) else { continue };
        let Some(rate) = drive_rate(&mut s.doc, &j) else { continue };
        // The file run gives the motion, whichever file the drive is from.
        let scope = Scope { file: 1 };
        if timed(s, l.lo) || timed(s, l.hi) {
            let room = s.doc.g.sub(l.hi, l.lo);
            out.push(AssertDef {
                name: format!("motor-speed:{path}"),
                claim: Claim::Value(room, Cmp::Ge, 0.0),
                text: if follow_speed(s, rate, l.lo, l.hi) { TOO_FAST } else { CROSSED }.into(),
                bound: None,
                res: None,
                accuracy: None,
                quantity: Some(if j.turn { Quantity::Torque } else { Quantity::Force }),
                file: l.file.clone(),
                scope,
                line: l.line,
                terms: vec![("rate".into(), rate)],
                fixed: Vec::new(),
            });
        }
        let within = |of: &str| path == of || path.strip_prefix(of).is_some_and(|rest| rest.starts_with('/'));
        let rated = s.doc.requires.iter().any(|r| r.within.as_deref().is_some_and(within) && !r.excluding.iter().any(|x| within(x)));
        let free = [l.lo, l.hi].iter().all(|&n| s.doc.g.as_const(n).is_some_and(f64::is_infinite));
        if !weighed || l.claimed || rated || free || s.doc.forms::<Command>().any(|c| c.run && c.path == path) {
            continue;
        }
        let Some(k) = s.doc.params.iter().position(|p| p.name == format!("effort:{path}")) else { continue };
        out.push(effort_claim(&mut s.doc.g, &path, &j, l, k, rate, scope));
    }
    out
}

/// Whether a drive's limits read its speed. Those that change while it turns evenly, or read its speed nowhere, change with time.
fn follow_speed(s: &ModelView, rate: NodeId, lo: NodeId, hi: NodeId) -> bool {
    timed(s, rate) && s.doc.g.reachable(&[lo, hi]).contains(&rate)
}

fn timed(s: &ModelView, n: NodeId) -> bool {
    s.doc.g.depends_on(n, |v| v == Var::T) || s.doc.solves_read(&[n]).iter().any(|&i| s.doc.solves[i].on_t)
}
