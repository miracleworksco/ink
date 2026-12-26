//! What a design's joints leave unsaid, for a proof to name: what drives or holds one, how far it may go and how fast.
use crate::{coupling, joint};
use ink_core::graph::{NodeId, Var};
use ink_lang::claims::sig_up;
use ink_lang::view::ModelView;
use ink_lang::{Doc, Item, Joint, Reload, Value};
use serde_json::{Value as J, json};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

/// Joints that move together: all that read one moving coordinate, or that a coupling ties. What one of them states of its
/// drive, its travel or its speed is stated of the rest.
struct Train {
    joints: Vec<usize>,
    /// The params its joints read that are coordinates, moving or not.
    coords: BTreeSet<usize>,
    moves: bool,
    /// Whether couplings alone tie its joints, so that what they lose is known.
    coupled: bool,
}

/// What `n` rests on: the coordinates it reads, at any depth, and whether it moves with t.
fn rests(d: &Doc, n: NodeId) -> (BTreeSet<usize>, bool) {
    let (mut coords, mut moves) = (BTreeSet::new(), false);
    let (mut todo, mut seen) = (vec![n], HashSet::new());
    while let Some(n) = todo.pop() {
        moves |= d.g.depends_on_t(n);
        let owned = d.solves_read(&[n]);
        moves |= owned.iter().any(|&i| d.solves[i].on_t);
        let read = d.g.params_depended_on(n).into_iter().map(|k| k as usize);
        for k in read.chain(owned.iter().flat_map(|&i| d.solves[i].reads.iter().copied())).filter(|k| seen.insert(*k)).collect::<Vec<_>>() {
            if let Some(c) = d.coords.iter().find(|c| c.param == k) {
                coords.insert(k);
                todo.push(c.value);
            }
        }
    }
    (coords, moves)
}

fn trains(d: &mut Doc, target: &str, items: &[Item], joints: &[(String, Joint)]) -> Vec<Train> {
    let rests: Vec<_> = joints.iter().map(|(_, j)| rests(d, j.drive)).collect();
    // A size read by two joints ties nothing: only what moves.
    let moving: HashSet<usize> = d.coords.iter().map(|c| (c.param, c.value)).collect::<Vec<_>>().into_iter().filter(|&(_, v)| self::rests(d, v).1).map(|(k, _)| k).collect();
    let mut of: Vec<usize> = (0..joints.len()).collect();
    let mut coupled = of.clone();
    let join = |of: &mut [usize], a: usize, b: usize| {
        let (a, b) = (of[a], of[b]);
        of.iter_mut().filter(|x| **x == b).for_each(|x| *x = a);
    };
    for a in 0..joints.len() {
        for b in 0..a {
            if rests[a].0.intersection(&rests[b].0).any(|k| moving.contains(k)) {
                join(&mut of, b, a);
            }
        }
    }
    let carried: Vec<HashSet<&str>> = joints.iter().map(|(p, _)| items.iter().filter(|it| it.links.iter().any(|l| l.path == *p)).map(|it| it.label.as_str()).collect()).collect();
    for r in coupling::related(d, target).iter().filter(|r| r.couple.is_some()) {
        let parted: Vec<usize> = (0..joints.len()).filter(|&j| carried[j].contains(r.a.as_str()) != carried[j].contains(r.b.as_str())).collect();
        for w in parted.windows(2) {
            join(&mut of, w[0], w[1]);
            join(&mut coupled, w[0], w[1]);
        }
    }
    let mut out: Vec<(usize, Train)> = Vec::new();
    for (j, (coords, moves)) in rests.into_iter().enumerate() {
        match out.iter_mut().find(|(o, _)| *o == of[j]) {
            Some((_, t)) => {
                t.joints.push(j);
                t.coords.extend(coords);
                t.moves |= moves;
                t.coupled &= coupled[j] == coupled[t.joints[0]];
            }
            None => out.push((of[j], Train { joints: vec![j], coords, moves, coupled: true })),
        }
    }
    out.into_iter().map(|(_, t)| t).collect()
}

/// A mechanism, and it at moments of its motion.
struct Run {
    model: crate::Model,
    at: Vec<Arc<crate::Moment>>,
    /// The stretches where it jumps, or varies faster than was followed: what it takes there is not in `at`.
    missed: Vec<(f64, f64)>,
}

/// What a train takes of what drives it, at its first joint: N mm of a turn, N of a slide.
struct Need {
    most: f64,
    /// What it passes through that states no loss, so that `most` is without it, and how to state it.
    lossless: Option<String>,
}

/// None where Ink cannot say, as through a drive that states a loss: what that takes is its motor's to answer.
fn needs(s: &mut ModelView, run: &Run, items: &[Item], joints: &[(String, Joint)], train: &Train) -> Option<Need> {
    let j = &joints[train.joints[0]].1;
    let names: Vec<(usize, String)> = s.doc.coords.iter().filter(|c| train.coords.contains(&c.param)).map(|c| (c.param, c.name.clone())).collect();
    let mut found = names.iter().filter_map(|(p, name)| Some((*p, run.model.coords.iter().position(|c| c.name == *name)?)));
    let ((param, k), None) = (found.next()?, found.next()) else { return None };
    let per = s.doc.derivative(j.drive, Var::Param(param as u32));
    let per = s.doc.g.constant_value(per).filter(|x| *x != 0.0)?;
    if !run.model.massless.is_empty() || run.at.iter().any(|m| run.model.coordinate_refusal(&[k], m).is_some() || run.model.states_a_loss(&[k], m)) {
        return None;
    }
    let most = run.at.iter().map(|m| if m.f[k].abs() > m.bound_f[k] { m.f[k].abs() } else { 0.0 }).fold(0.0, f64::max);
    // A turn's drive is in degrees.
    let per = if j.turn { per.to_radians() } else { per };
    let paths: Vec<&str> = train.joints.iter().map(|&j| joints[j].0.as_str()).collect();
    let lossless = run.model.no_loss_stated(&[k]).map(|name| format!("{name}, which states none: its efficiency goes last in what relates them"));
    let lossless = lossless.or_else(|| slack_drive(items, &paths).map(|name| format!("{name}, which states none: (tension N EFFICIENCY)")));
    let lossless = lossless.or_else(|| (!train.coupled).then(|| format!("what ties {}, which is not stated: (relate A B KIND)", few(&paths))));
    Some(Need { most: most / per.abs(), lossless })
}

/// A belt, chain or cable on what these joints carry whose tension is not stated: it is no coupling.
fn slack_drive<'a>(items: &'a [Item], joints: &[&str]) -> Option<&'a str> {
    let on = |label: &str| items.iter().any(|it| it.label == label && it.links.iter().any(|l| joints.contains(&l.path.as_str())));
    items.iter().find_map(|it| {
        let Some((_, Value::Data(drive))) = it.attrs.iter().find(|(k, _)| k == "drive") else { return None };
        let within = it.label.rsplit_once('/')?.0;
        let drive = drive.value();
        let mut parts = drive["stations"].as_array()?.iter().filter_map(|s| s["part"].as_str());
        (drive["coupled"] == false && parts.any(|part| on(&format!("{within}/{part}")))).then_some(it.label.as_str())
    })
}

/// The figure, and all it is without. "Up to" is said only where every moment and every loss is in it.
fn figure(need: &Need, run: &Run, j: &Joint, over: Option<(f64, f64)>, further: bool, wired: bool) -> String {
    let least = match over {
        _ if !run.missed.is_empty() => "at least ",
        Some(_) if need.lossless.is_none() => "up to ",
        _ => "",
    };
    let amount = if need.most <= NOTHING { "nothing".into() } else { format!("{least}{} {}", sig_up(need.most), if j.turn { "N mm" } else { "N" }) };
    let mut said = format!("{} it needs {amount}", if over.is_some() { "over this motion" } else { "as drawn" });
    if let Some(of) = &need.lossless {
        said += &format!(", without the loss of {of}");
    }
    if !run.missed.is_empty() {
        let s = |t: f64| format!("{}", (t * 1e4).round() / 1e4);
        let at: Vec<String> = run.missed.iter().map(|&(a, b)| if s(a) == s(b) { format!("{} s", s(a)) } else { format!("{} to {} s", s(a), s(b)) }).collect();
        said += &format!(", not counting where it jumps or varies too fast to follow: {}", few(&at));
    }
    if further {
        said += ", and its stated travel goes further";
    }
    if wired { said + ", wires aside" } else { said }
}

/// A force (N) or moment (N mm) that is none.
const NOTHING: f64 = 1e-6;

/// Four names and how many more.
fn few<S: std::borrow::Borrow<str>>(names: &[S]) -> String {
    let more = if names.len() > 4 { format!(" and {} more", names.len() - 4) } else { String::new() };
    format!("{}{more}", names[..names.len().min(4)].join(", "))
}

/// The least and most a joint's drive is over the motion, or where it stands.
fn range(s: &ModelView, j: &Joint, span: Option<(f64, f64)>) -> (f64, f64) {
    let (a, b) = span.unwrap_or((s.ctx.t, s.ctx.t));
    let at = |i: usize| s.doc.scalar(j.drive, &ink_core::eval::Ctx { t: a + (b - a) * i as f64 / 256.0, ..s.ctx.clone() });
    (0..=256).map(at).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)))
}

/// Whether a turn comes round on itself in the motion: it has no travel to state.
fn comes_round(s: &ModelView, j: &Joint, span: (f64, f64)) -> bool {
    let (lo, hi) = range(s, j, Some(span));
    j.turn && hi - lo >= 360.0 * (1.0 - 1e-9)
}

/// Whether a joint's stated travel goes past where it is, or moves, here.
fn goes_further(s: &ModelView, j: &Joint, span: Option<(f64, f64)>) -> bool {
    let (lo, hi) = range(s, j, span);
    let slack = 1e-3 * (hi - lo).max(1.0);
    j.limits.is_some_and(|(a, b)| s.doc.scalar(a, &s.ctx) < lo - slack || s.doc.scalar(b, &s.ctx) > hi + slack)
}

fn joints(items: &[Item]) -> Vec<(String, Joint)> {
    let mut out: Vec<(String, Joint)> = Vec::new();
    for l in items.iter().flat_map(|it| &it.links) {
        if let Some(j) = &l.joint
            && !out.iter().any(|(p, _)| *p == l.path)
        {
            out.push((l.path.clone(), j.clone()));
        }
    }
    out
}

/// Whether it names feet, or a floor or bench it stands on: an instance, or the part one places. A bench supply is no bench.
fn on_feet(items: &[Item]) -> bool {
    let is = |w: &str, of: &[&str]| of.iter().any(|x| w.eq_ignore_ascii_case(x));
    let named = |name: &str| {
        name.split('/').any(|name| {
            let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty()).collect();
            words.iter().any(|w| is(w, &["foot", "feet"])) || words.last().is_some_and(|w| is(w, &["floor", "bench", "desk"]))
        })
    };
    items.iter().any(|it| named(&it.label) || it.instance.as_ref().is_some_and(|(part, _)| named(part)))
}

/// One row for each question the design under `target` leaves open: its `ask`, its `why_not`, how many `joints`, and all those `undriven`.
pub(crate) fn unstated(s: &mut ModelView, target: &str) -> Vec<J> {
    let Ok(items) = s.doc.items(target) else { return Vec::new() };
    let mut out = Vec::new();
    // Where its support's force acts is asked by a design that reads its whole reaction (std's zmp).
    if crate::gravity(&s.doc).is_some() && on_feet(&items) && !s.doc.forms::<crate::package::Want>().any(|w| w.path == target) {
        out.push(
            json!({"ask": "Does it stand, or tip over?", "why_not": "whether it stands on its feet or tips over is not checked. `ink spec --section Tipping` says how to ask"}),
        );
    }
    if joints(&items).is_empty() {
        return out;
    }
    // What moves together, and what that takes, is read from the coordinates its assemblies pass. Its wires are left out:
    // to lay them for wherever its joints may go can take minutes.
    let reload = s.doc.reloader().map(Reload::unwired);
    let read = reload.and_then(|r| Some((crate::mechanism::prepared(&r, target, s.ctx.t, &[]).ok()?, r)));
    let wired = s.doc.assemblies.iter().any(|a| !a.wirings.is_empty());
    out.extend(match read {
        Some((mut v, reload)) => of_joints(&mut v, Some(&reload), wired, target),
        // One that cannot be read so has each joint's own words, and no figure.
        None => of_joints(s, None, wired, target),
    });
    out
}

/// The motion over `span` of the mechanism `reload` gives, for what it takes.
fn run(s: &ModelView, reload: &Reload, target: &str, span: Option<(f64, f64)>) -> Option<Run> {
    let gravity = crate::gravity(&s.doc)?;
    let model = crate::build(reload, target, gravity, span.map_or(s.ctx.t, |s| s.0), &[], false).ok()?;
    let Some(span) = span else {
        let at = model.at(s.ctx.t);
        return at.unsolved.is_none().then(|| Run { model, at: vec![at], missed: Vec::new() });
    };
    let steps = model.steps(span);
    let middles = steps.ends.windows(2).filter(|w| !steps.unchecked.contains(&(w[0], w[1]))).map(|w| ink_core::eval::span_mid((w[0], w[1])));
    let ends = [span.0, span.1].into_iter().filter(|&t| !steps.unchecked.contains(&(t, t)));
    let at = middles.chain(ends).map(|t| model.over(span, t)).collect();
    let mut missed = [steps.unchecked, steps.loose].concat();
    missed.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Those that touch are one.
    missed.dedup_by(|b, a| {
        let touch = b.0 <= a.1;
        if touch {
            a.1 = a.1.max(b.1);
        }
        touch
    });
    Some(Run { model, at, missed })
}

/// What the joints leave open, `s` with its coordinates where `reload` is given.
fn of_joints(s: &mut ModelView, reload: Option<&Reload>, wired: bool, target: &str) -> Vec<J> {
    let Ok(items) = s.doc.items(target) else { return Vec::new() };
    let joints = joints(&items);
    let simulated: HashSet<usize> = s.doc.forms::<crate::Simulated>().flat_map(|x| x.owns).collect();
    let span = s.doc.spans_hull();
    let trains = trains(&mut s.doc, target, &items, &joints);
    let free = |d: &Doc, t: &Train| t.joints.iter().any(|&j| d.params_read(&[joints[j].1.drive]).iter().any(|k| simulated.contains(k)));
    let trains: Vec<&Train> = trains.iter().filter(|t| !free(&s.doc, t)).collect();
    let any = |t: &Train, of: &dyn Fn(&Joint) -> bool| t.joints.iter().any(|&j| of(&joints[j].1));
    let undriven: Vec<&&Train> = trains.iter().filter(|t| !any(t, &|j| joint::effort(j).is_some() || joint::stiffness(j).is_some())).collect();
    // The forces are looked for only where a joint is to be named by them.
    let run = reload.filter(|_| !undriven.is_empty()).and_then(|r| run(s, r, target, span));
    let weighs = crate::gravity(&s.doc).is_some();
    let (mut said, mut named, mut loose) = (Vec::new(), BTreeSet::new(), Vec::new());
    for t in undriven {
        let (path, j) = &joints[t.joints[0]];
        let need = run.as_ref().and_then(|run| Some((needs(s, run, &items, &joints, t)?, run)));
        let further = goes_further(s, j, span);
        // One that stands still and carries nothing asks for nothing, unless its travel takes it where its weight may tell.
        // What is not known is no nothing.
        let nothing = need.as_ref().map_or(!weighs, |(n, run)| n.most <= NOTHING && run.missed.is_empty());
        if !t.moves && nothing && !(further && weighs) {
            continue;
        }
        named.insert(path);
        loose.extend(t.joints.iter().map(|&j| joints[j].0.as_str()));
        said.push(match need {
            Some((n, run)) if n.most > NOTHING || !t.moves && further => format!("{path} ({})", figure(&n, run, j, span.filter(|_| t.moves), further, wired)),
            _ => path.clone(),
        });
    }
    let mut parts = Vec::new();
    if !said.is_empty() {
        parts.push(format!("nothing says what moves or holds {}: (effort-limits LO HI) on the joint, or (actuator LO HI) for a motor's own limits", few(&said)));
    }
    if let Some(span) = span {
        let paths = |ts: Vec<&&Train>| ts.iter().map(|t| joints[t.joints[0]].0.clone()).collect::<Vec<_>>();
        let moving = || trains.iter().filter(|t| t.moves);
        let travel = paths(moving().filter(|t| !any(t, &|j| j.limits.is_some() || comes_round(s, j, span))).collect());
        // A motor's torque over speed ends at its top speed.
        let timed = |n: NodeId| rests(&s.doc, n).1;
        let paced = |j: &Joint| j.speed_limits.is_some() || joint::effort(j).is_some_and(|e| timed(e.lo) || timed(e.hi));
        let speed = paths(moving().filter(|t| !any(t, &paced)).collect());
        if !travel.is_empty() {
            parts.push(format!("no travel is stated for {}: (limits LO HI)", few(&travel)));
        }
        if !speed.is_empty() {
            parts.push(format!("no top speed is stated for {}: (speed-limits LO HI)", few(&speed)));
        }
        let of: Vec<&String> = joints.iter().map(|(p, _)| p).filter(|p| travel.contains(p) || speed.contains(p)).collect();
        named.extend(of);
    }
    if parts.is_empty() {
        return Vec::new();
    }
    vec![json!({"ask": "What drives its joints, how far may they go and how fast?", "joints": named.len(), "undriven": loose, "why_not": parts.join("; ")})]
}
