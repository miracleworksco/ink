use crate::{self as dynamics, Model, Moment};
use ink_lang::InkError;
use ink_lang::command::{Args, Command, Opt, bounds, n, t_span};
use ink_lang::view::ModelView;
use serde_json::{Value as J, json};

pub(crate) static COMMANDS: [Command; 1] = [Command {
    name: "effort",
    options: &[Opt::reads("target"), Opt::reads("t-span"), Opt::reads("series"), Opt::writes("out"), Opt::reads("least-time"), Opt::reads("modes")],
    help: "The effort each actuator (a joint with effort-limits) supplies along the written motion, by inverse
                dynamics, at --t or over --t-span (default the file's): effort, rate, limits, margin and reflected
                inertia (over a span: peak, RMS, least margin); the effort along each coordinate (an argument the
                target's instances pass that a joint's drive reads); what no actuator supplies (unpowered).
                Needs (gravity gx gy gz). Peaks are estimates. loaded_motion checks bounded effort over the span. [--target ASSEMBLY] (default root)
                [--series N] every one of these at N even moments, in one run: the way to a graph over time (`series`: t,
                position, rate, effort, limits, power, tensions, reactions), and beside it each actuator's proven least and
                most over the whole span (`extremes`), which no sample proves. [--out loads.csv] writes the series as a table
                [--modes] (natural frequencies at the pose at --t, from stated stiffness; needs no gravity)
                example: ink effort examples/arm.ink --series 200",
    tool: r#"The effort each actuator (a joint with effort-limits) supplies along the written motion, by inverse dynamics, at t or over a span: effort, rate, limits, margin, reflected inertia (over a span: peak, RMS, least margin), effort along each coordinate, what no actuator supplies (unpowered). A rate needs nothing more; an effort needs (gravity gx gy gz) and its bodies' masses, else `lacks` says why. loaded_motion separates prescribed motion from bounded actuator effort under gravity and declared loads. modes: the natural frequencies at t's pose, lowest first, each with the joints moving in it, from stated stiffness (a belt's EA, a stepper's holding stiffness). An estimate. series: N even moments in one call, for a graph over time, with each actuator's proven extremes beside them (out: the same as a .csv). {"series": 200, "t-span": "0:2"} or {"modes": true, "t": 0}"#,
    run: ink_lang::command::Run::Model(cmd_effort),
}];

fn cmd_effort(s: &mut ModelView, a: &Args) -> Result<J, InkError> {
    if a.get("least-time").is_some() {
        return Err(InkError::msg(
            "--least-time is not in this release of ink: the least time to run a path within its actuators' limits is held back until it is ready to rely on",
        ));
    }
    let target = a.get("target").unwrap_or("root");
    let reload = s.doc.reloader().ok_or_else(|| InkError::msg("ink effort needs the file's source"))?;
    if a.flag("modes")? {
        return modes(s, &reload, target);
    }
    let gravity = dynamics::gravity(&s.doc);
    let span = t_span(a)?.or(s.doc.t_span.filter(|_| a.get("t").is_none()));
    let sampled = match (crate::series::asked(a)?, span) {
        (Some(count), Some(span)) => Some((span, count)),
        (Some(_), None) => return Err(InkError::msg("a series is over a span of time: give --t-span A:B, or a (t-span A B) in the file, and no --t")),
        (None, _) => None,
    };
    let run = read_kinematic(s, target, span)?;
    let loaded = crate::loaded::report(s, target, &run);
    let simulation = dynamics::simulation(&s.doc);
    let sprung = dynamics::with_springs(simulation.clone());
    let sampled = sampled.map(|(span, count)| crate::series::report(&run, sprung.as_ref(), span, count));
    let table = sampled.as_ref().filter(|_| a.get("out").is_some()).map(|(series, extremes)| crate::series::csv(&run.model, series, extremes));
    let Read { model, steps, at, gaps, method, weightless, .. } = run;
    let mut out = json!({"target": target, "loaded_motion": loaded, "gravity": gravity.map(|g| g.map(n))});
    let moments = at.clone();
    let (mut actuators, mut coordinates, mut unpowered, mut reactions, mut couplings) = match (span, steps) {
        (Some(span), Some(mut steps)) => {
            steps.loose.extend(gaps.into_iter().flatten());
            steps.loose.sort_by(|a, b| a.0.total_cmp(&b.0));
            let spans = |v: &[(f64, f64)]| J::Array(joined(v).into_iter().map(|(a, b)| bounds(a, b)).collect());
            let middles = at.iter().filter(|(width, _)| *width > 0.0).count();
            out["motion"] = json!({"span": bounds(span.0, span.1), "steps": middles, "basis": steps.basis, "unchecked": spans(&steps.unchecked),
                "loose": spans(&steps.loose), "partial": !(steps.unchecked.is_empty() && steps.loose.is_empty())});
            if !steps.strays.is_empty() {
                out["motion"]["not_followed"] = json!(steps.strays);
            }
            over_span(&model, span, &at)
        }
        _ => {
            let m = &at[0].1;
            out["t"] = n(m.t);
            at_moment(&model, m)
        }
    };
    withhold(&model, weightless, &moments, [&mut actuators, &mut coordinates, &mut unpowered, &mut reactions, &mut couplings]);
    if !model.massless.is_empty() {
        out["without_mass"] = json!(model.massless.iter().map(|(label, ..)| label).collect::<Vec<_>>());
    }
    out["actuators"] = J::Array(actuators);
    out["coordinates"] = J::Array(coordinates);
    out["reactions"] = J::Array(reactions);
    if !couplings.is_empty() {
        out["couplings"] = J::Array(couplings);
    }
    if !unpowered.is_empty() {
        out["unpowered"] = J::Array(unpowered);
    }
    out["driven_by_nothing"] = json!(model.driven_by_nothing);
    out["carried"] = J::Array(model.carried.iter().map(|(t, m)| json!({"target": t, "mass": n(*m)})).collect());
    out["deforming"] = J::Array(model.deforming.iter().map(|(t, m)| json!({"target": t, "mass": m.map(n)})).collect());
    if !model.left_out.is_empty() {
        out["left_out"] = model.left_out.iter().map(|(t, why)| json!({"target": t, "reason": why})).collect();
    }
    if let Some(why) = model.any_wires() {
        out["wires_left_out"] = json!(why);
    }
    let mut off: Vec<String> = (0..model.actuators.len()).filter_map(|a| model.effort_wires_off(a).map(|why| format!("{}: {why}", model.actuators[a].path))).collect();
    if !off.is_empty() {
        off.sort_unstable();
        out["wires_not_counted"] = json!(off);
    }
    if let Some(why) = model.any_friction() {
        out["friction_left_out"] = json!(why);
    }
    out["method"] = if span.is_some() {
        json!(format!(
            "{method} The rms estimate integrates between samples. A direct upper limit on effort-rms uses the high end of the estimated range. For unequal allowances, see rms_bounds."
        ))
    } else {
        json!(method)
    };
    out["accuracy"] = J::Null;
    supplied(&mut out["actuators"], &model, sprung.as_ref(), span.ok_or(s.ctx.t));
    for i in 0..model.actuators.len() {
        out["actuators"][i]["nonzero_rate"] = out["loaded_motion"]["actuators"][i]["nonzero_rate"].clone();
    }
    if !model.simulated.is_empty() || simulation.is_some() {
        let names: Vec<&str> = model.simulated.iter().map(|&(k, _)| model.coords[k].name.as_str()).collect();
        out["simulated"] = json!({"coordinates": names});
        match simulation {
            Some(Ok(sim)) => {
                let r = sim.stepped();
                let stopped = r.stopped.as_ref().map_or(J::Null, |(t, why)| json!({"t": n(*t), "why": why}));
                for (key, v) in [("end", n(r.end)), ("stopped", stopped), ("steps", json!(r.steps)), ("rejected", json!(r.rejected)), ("evaluations", json!(r.evaluations))] {
                    out["simulated"][key] = v;
                }
                out["simulated"]["method"] = json!(sim.note());
                out["simulated"]["accuracy"] = J::Null;
                let left: Vec<J> = sim.left().iter().map(|(j, why)| json!({"joint": sim.model().released()[*j].0, "why": why})).collect();
                if !left.is_empty() {
                    out["simulated"]["left"] = J::Array(left);
                }
                let r = sim.springs();
                if !r.joints.is_empty() || !r.held.is_empty() {
                    out["simulated"]["springs"] = springs(&r);
                }
            }
            Some(Err(why)) => out["simulated"]["refused"] = json!(why),
            None => {}
        }
    }
    let res = if model.measured > 0 { json!([n(model.res.0), n(model.res.1)]) } else { J::Null };
    out["masses"] = json!({"bodies": model.measured, "published": model.published, "spin_inertia": model.spin_inertia, "res": res, "unsettled": model.unsettled.iter().chain(&model.unsettled_carried).collect::<Vec<_>>()});
    if let Some((mut series, extremes)) = sampled {
        if let (Some(path), Some(table)) = (a.get("out"), table) {
            let folder = std::path::Path::new(path).parent().filter(|d| !d.as_os_str().is_empty());
            folder.map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(path, table)).map_err(|e| InkError::msg(format!("cannot write {path}: {e}")))?;
            series = json!({"points": series["points"], "reads": series["reads"]});
            out["out"] = json!(path);
        }
        (out["extremes"], out["series"]) = (extremes, series);
    }
    Ok(out)
}

pub(crate) fn withhold(model: &Model, weightless: bool, at: &[(f64, std::sync::Arc<Moment>)], rows: [&mut Vec<J>; 5]) {
    let why = |without: Vec<&str>| match (weightless, without.is_empty()) {
        (true, _) => Some(dynamics::no_gravity().message),
        (false, false) => Some(format!("these moving bodies it rests on have no mass: {}", model.massless_said(&without))),
        (false, true) => None,
    };
    let [actuators, coordinates, unpowered, reactions, couplings] = rows;
    let strip = |j: &mut J, keep: &[&str], why: String, invalid: Option<&str>| {
        let kept: serde_json::Map<String, J> = j.as_object().into_iter().flatten().filter(|(k, _)| keep.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        *j = J::Object(kept);
        match invalid {
            Some(error) => j["refused"] = json!(error),
            None => j["lacks"] = json!(why),
        }
    };
    let invalid = at.iter().find_map(|(_, m)| m.invalid_motion.as_deref());
    for (k, j) in actuators.iter_mut().enumerate() {
        let Some(why) = why(model.blocked(k)).or_else(|| model.missing_effort_pretension(k).map(|r| r.why)) else { continue };
        strip(j, &["path", "rate"], why, invalid.filter(|_| model.missing_effort_pretension(k).is_some()));
        if at.len() > 1
            && let Some((_, m)) = peak(at.iter(), |x| x.1.rate[k].abs())
        {
            j["peak"] = json!({"rate": n(m.rate[k]), "t": n(m.t)});
        }
    }
    let blocked: Vec<Option<String>> = (0..model.coords.len()).map(|k| why(model.blocks_coord(k)).or_else(|| model.missing_pretension(&[k]).map(|r| r.why))).collect();
    for (k, j) in coordinates.iter_mut().enumerate() {
        let Some(why) = blocked[k].clone() else { continue };
        strip(j, &["name", "value", "rate", "acceleration"], why, invalid.filter(|_| model.missing_pretension(&[k]).is_some()));
    }
    unpowered.retain(|j| !model.coords.iter().zip(&blocked).any(|(c, why)| why.is_some() && j["coordinate"] == json!(c.name)));
    for (r, j) in reactions.iter_mut().enumerate() {
        let Some(why) = why(model.blocks_reaction(r)) else { continue };
        strip(j, &["path"], why, None);
    }
    for (c, j) in couplings.iter_mut().enumerate() {
        let Some(why) = why(model.blocks_coupling(c)) else { continue };
        strip(j, &["relation"], why, None);
    }
}

pub struct Read {
    pub model: Model,
    pub span: Option<(f64, f64)>,
    pub steps: Option<ink_lang::Steps>,
    pub at: Vec<(f64, std::sync::Arc<Moment>)>,
    pub gaps: Vec<Vec<(f64, f64)>>,
    pub sprung: Vec<Result<bool, String>>,
    pub weightless: bool,
    pub method: &'static str,
}

pub fn read(s: &mut ModelView, target: &str, span: Option<(f64, f64)>) -> Result<Read, InkError> {
    read_as(s, target, span, false)
}

pub fn read_kinematic(s: &mut ModelView, target: &str, span: Option<(f64, f64)>) -> Result<Read, InkError> {
    read_as(s, target, span, true)
}

fn read_as(s: &mut ModelView, target: &str, span: Option<(f64, f64)>, kinematic: bool) -> Result<Read, InkError> {
    let reload = s.doc.reloader().ok_or_else(|| InkError::msg("ink effort needs the file's source"))?;
    let declared = dynamics::gravity(&s.doc);
    let gravity = match (declared, kinematic) {
        (Some(g), _) => g,
        (None, true) => [0.0; 3],
        (None, false) => return Err(dynamics::no_gravity()),
    };
    let held: Vec<(String, Vec<String>)> = dynamics::divided(&s.doc).into_iter().map(|d| (d.path, d.supports)).collect();
    dynamics::supports_near(s, target, &held)?;
    let paths = dynamics::joints(&mut s.doc, target)?;
    let mut model = if kinematic {
        dynamics::build_kinematic(&reload, target, gravity, span.map_or(s.ctx.t, |s| s.0), &paths)?
    } else {
        dynamics::build(&reload, target, gravity, span.map_or(s.ctx.t, |s| s.0), &paths, false)?
    };
    let sprung = dynamics::with_springs(dynamics::simulation(&s.doc));
    let history = sprung.as_ref().and_then(|r| r.as_ref().ok()).map(|sim| sim.model());
    model.check_loads(s, target, span.unwrap_or((s.ctx.t, s.ctx.t)), crate::model::LoadClock::Request(history));
    let (steps, at, gaps) = match span {
        None => {
            let m = model.at(s.ctx.t);
            if let Some(why) = &m.unsolved {
                return Err(InkError::msg(why.clone()));
            }
            (None, vec![(0.0, m)], Vec::new())
        }
        Some(span) => {
            let steps = model.steps(span);
            let gaps: Vec<Vec<(f64, f64)>> = (0..model.actuators.len()).map(|a| model.rating_gaps(a, span, &steps, 0.0)).collect();
            let skipped = |w: &[f64]| steps.unchecked.contains(&(w[0], w[1]));
            let middles = steps.ends.windows(2).filter(|w| !skipped(w)).map(|w| (w[1] - w[0], ink_core::eval::span_mid((w[0], w[1]))));
            let ends = |t: f64| (!steps.unchecked.contains(&(t, t))).then_some((0.0, t));
            let at = {
                use rayon::prelude::*;
                let pts: Vec<(f64, f64)> = ends(span.0).into_iter().chain(middles).chain(ends(span.1)).collect();
                pts.par_iter().map(|&(w, t)| (w, model.over(span, t))).collect()
            };
            (Some(steps), at, gaps)
        }
    };
    let sprung = (0..model.actuators.len())
        .map(|a| match &sprung {
            None => Ok(false),
            Some(sim) => dynamics::Sprung::of(sim, &model, a).map(|s| matches!(s, dynamics::Sprung::Spring { .. })),
        })
        .collect();
    Ok(Read { model, span, steps, at, gaps, sprung, weightless: declared.is_none(), method: if span.is_some() { EFFORT_SPAN } else { EFFORT_MOMENT } })
}

const EFFORT_MOMENT: &str = "inverse dynamics of the rigid mechanism at moment t, from the written motion's position, speed and acceleration there \
    and the masses measured (masses): an estimate";
const EFFORT_SPAN: &str = "inverse dynamics of the rigid mechanism at the span's ends and the middle of each step (motion.basis). Peaks and margins are estimates \
    from those samples. A `bound` only measures the effect of treating spinning bodies as round.";
const MODES: &str = "the mechanism linearised about its pose at t: its generalized inertia there on the stiffnesses stated (springs), each \
    joint they hold given a coordinate of its own (released), the rest rigid; gravity's and tensions' stiffness, damping and belts' mass are \
    left out; the bodies' masses, centres and inertias read as measured, exactly (no band for what their measures are known to): an \
    estimate";

const SPRING: &str = "its spring's force against its following error in the file's simulation (simulated.method), as its claims read it, its \
    limits at the commanded speed; over a span at the efforts' steps and where the spring's force turns back (`loose` where a limit may jump \
    across it inside a step), the RMS by Gauss-Legendre over the simulation's steps; `band` its stiffness times the following error's band at \
    the span's end and the masses' band: at a moment, the masses' there and, inside a step across a switch, that step's band too; over a span, \
    the masses' largest and the widest switch the span meets (a pulse shorter than 1e-9 of the span can still fall between stages); measured \
    (band_kind), not a bound: an estimate";

fn springs(r: &dynamics::simulate::Springs) -> J {
    let joints: Vec<J> = r
        .joints
        .iter()
        .map(|f| {
            let ringing = f.ringing.as_ref().map_or(J::Null, |g| json!({"from": n(g.from), "amplitude": n(g.amplitude), "frequency": g.frequency.map(n), "share": g.share.map(n)}));
            json!({"joint": f.path, "peak": n(f.peak), "at": n(f.at), "end": n(f.end), "ringing": ringing, "effort": f.effort.map(n)})
        })
        .collect();
    let spans: Vec<J> = r
        .spans
        .iter()
        .map(|sp| json!({"line": sp.name, "site": sp.site, "least": n(sp.least.1), "least_at": n(sp.least.0), "most": n(sp.most.1), "most_at": n(sp.most.0)}))
        .collect();
    json!({"joints": joints, "held": r.held, "spans": spans, "still": r.still.map(n)})
}

pub(crate) fn supplied(actuators: &mut J, model: &Model, sim: Option<&Result<std::sync::Arc<dynamics::simulate::Simulation>, String>>, at: Result<(f64, f64), f64>) {
    let Some(list) = actuators.as_array_mut() else { return };
    for (a, entry) in list.iter_mut().enumerate() {
        let commanded = model.commanded(a);
        let Some(sim) = sim else {
            entry["basis"] = json!(if commanded { "command" } else { "rigid" });
            continue;
        };
        let (sim, i, k) = match dynamics::Sprung::of(sim, model, a) {
            Err(why) => {
                let mut rigid = entry.take();
                rigid.as_object_mut().map(|o| o.remove("path"));
                *entry = json!({"path": model.actuators[a].path, "basis": "spring", "refused": why});
                // Its speed and limits are as written, whatever its effort.
                for key in ["rate", "lo", "hi"] {
                    if let Some(x) = rigid.get(key) {
                        entry[key] = x.clone();
                    }
                }
                entry["rigid"] = rigid;
                continue;
            }
            Ok(dynamics::Sprung::No) => {
                entry["basis"] = json!(if commanded { "command" } else { "rigid" });
                continue;
            }
            Ok(dynamics::Sprung::Spring { sim, i, k }) => (sim, i, k),
        };
        let mut rigid = entry.take();
        rigid.as_object_mut().map(|o| o.remove("path"));
        let mut j = json!({"path": model.actuators[a].path, "basis": "spring"});
        let read = |t: f64| -> Result<(f64, std::sync::Arc<Moment>), String> {
            let m = model.at(t);
            if let Some(why) = &m.unsolved {
                return Err(why.clone());
            }
            Ok((dynamics::spring_effort(&sim, i, k, t)?.0, m))
        };
        let margin = |e: f64, m: &Moment| (e - m.lo[a]).min(m.hi[a] - e);
        let row = |e: f64, m: &Moment| json!({"effort": n(e), "t": n(m.t), "rate": n(m.rate[a]), "lo": n(m.lo[a]), "hi": n(m.hi[a]), "margin": n(margin(e, m))});
        match at {
            Err(t) => match read(t) {
                Ok((e, m)) => {
                    for (key, v) in row(e, &m).as_object().unwrap() {
                        j[key] = v.clone();
                    }
                    j["band"] = n(k * sim.point_band(i, t));
                    j["band_kind"] = json!("measured");
                }
                Err(why) => j["refused"] = json!(why),
            },
            Ok(span) => {
                let steps = dynamics::spring_steps(model, a, &sim, i, k, span, 0.0);
                let mids = steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])));
                let moments: Result<Vec<(f64, std::sync::Arc<Moment>)>, (f64, String)> =
                    [span.0].into_iter().chain(mids).chain([span.1]).map(|t| read(t).map_err(|why| (t, why))).collect();
                match moments {
                    Err((t, why)) => j["refused"] = json!({"t": n(t), "why": why}),
                    Ok(v) => {
                        if let Some((e, m)) = peak(v.iter(), |x| x.0.abs()) {
                            j["peak"] = row(*e, m);
                        }
                        if let Some((e, m)) = v
                            .iter()
                            .filter(|(_, m)| m.lo[a] <= m.hi[a] && (m.lo[a].is_finite() || m.hi[a].is_finite()))
                            .min_by(|x, y| margin(x.0, &x.1).total_cmp(&margin(y.0, &y.1)))
                        {
                            j["margin"] = row(*e, m);
                        }
                        if let Ok(rms) = sim.rms(i, span) {
                            j["rms"] = n(k * rms);
                            j["rms_band"] = n(k * sim.rms_band(i, span));
                        } else {
                            j["rms"] = J::Null;
                        }
                        j["band"] = n(k * sim.widest(i, span));
                        j["band_kind"] = json!("measured");
                        j["loose"] = J::Array(joined(&steps.loose).into_iter().map(|(a, b)| bounds(a, b)).collect());
                        j["partial"] = json!(!steps.loose.is_empty());
                    }
                }
            }
        }
        if let Some(why) = model.wire_omission(a) {
            j["partial"] = json!(true);
            j["left_out_wires"] = json!(format!("Spring effort, margin and RMS exclude wire contact. {why}"));
        }
        j["method"] = json!(SPRING);
        j["rigid"] = rigid;
        *entry = j;
    }
}

fn joined(v: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut v = v.to_vec();
    v.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(v.len());
    for (a, b) in v {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn modes(s: &ModelView, reload: &ink_lang::Reload, target: &str) -> Result<J, InkError> {
    let m = dynamics::modes::modes(reload, target, s.ctx.t)?;
    let modes: Vec<J> = m
        .modes
        .iter()
        .map(|x| {
            let moves: Vec<J> = x
                .moves
                .iter()
                .map(|v| match v.motion {
                    Some(mo) => json!({"joint": v.joint, "motion": n(mo), "energy": n(v.energy)}),
                    None => json!({"body": v.joint, "energy": n(v.energy)}),
                })
                .collect();
            json!({"frequency": n(x.frequency), "moves": moves})
        })
        .collect();
    let springs: Vec<J> = m
        .springs
        .iter()
        .map(|sp| {
            let per = if sp.turn { json!("radian") } else { J::Null };
            json!({"what": sp.what, "stiffness": n(sp.stiffness), "per": per, "site": sp.site})
        })
        .collect();
    let model = &m.model;
    let res = if model.measured > 0 { json!([n(model.res.0), n(model.res.1)]) } else { J::Null };
    Ok(json!({
        "target": target,
        "t": n(m.t),
        "pose": m.pose.iter().map(|(name, v)| json!({"name": name, "value": n(*v)})).collect::<Vec<_>>(),
        "modes": modes,
        "springs": springs,
        "released": m.released,
        "rigid": m.rigid,
        "carried": model.carried.iter().map(|(t, mass)| json!({"target": t, "mass": n(*mass)})).collect::<Vec<_>>(),
        "deforming": model.deforming.iter().map(|(t, mass)| json!({"target": t, "mass": mass.map(n)})).collect::<Vec<_>>(),
        "method": MODES,
        "accuracy": J::Null,
        "masses": {"bodies": model.measured, "published": model.published, "spin_inertia": model.spin_inertia, "res": res, "unsettled": model.unsettled},
    }))
}

fn bound(j: &mut J, over: impl Iterator<Item = f64>) {
    let b = over.fold(0.0, f64::max);
    if b > 0.0 {
        j["bound"] = n(b);
    }
}

fn leaves_out(j: &mut J, a: &dynamics::Actuator) {
    if !a.leaves_out.is_empty() {
        j["leaves_out"] = json!(a.leaves_out);
    }
}

/// Several motors on one coordinate: what each reading takes for granted of what joins them.
fn assumes(j: &mut J, model: &Model, a: usize) {
    if let Some(what) = model.assumes(a) {
        j["assumes"] = json!(what);
    }
}

fn loss_unknown(j: &mut J, couplings: Vec<&str>) {
    if !couplings.is_empty() {
        j["loss_unknown"] = json!(couplings);
    }
}

fn reaction(model: &Model, r: usize) -> J {
    let re = &model.reactions[r];
    let mut j = json!({"path": re.path});
    for (key, list) in [("without_mass", &re.without_mass), ("unbounded", &re.unbounded), ("leaves_out", &re.leaves_out), ("moves_with", &re.moves_with)] {
        if !list.is_empty() {
            j[key] = json!(list);
        }
    }
    if let Some(note) = model.reaction_screw_note(r, true) {
        j["loss_open"] = json!(note);
    } else if model.bearing_open(r) {
        j["loss_open"] = json!(crate::reactions::BEARING_OPEN);
    }
    j
}

fn coupling(model: &Model, m: &Moment, k: usize, name: &str, lines: &std::ops::Range<usize>) -> J {
    let mut j = match model.tension_refusal(m, k) {
        Some(why) => json!({"refused": why}),
        None => json!({lines_key(model, k): m.tensions[lines.clone()].iter().copied().map(n).collect::<Vec<_>>()}),
    };
    if m.lossless.contains(&k) {
        j["loss"] = json!(coupling_loss(model, name));
    }
    j
}

/// A coupling's lines' tensions (N), or a shaft coupling's torques (N mm), each way.
fn lines_key(model: &Model, k: usize) -> &'static str {
    if model.passes_torque(k) { "torques" } else { "tensions" }
}

fn coupling_loss(model: &Model, name: &str) -> &'static str {
    if model.gives_efficiency(name) { "unknown: its parts move apart in no one carrier's frame, where its loss would be found" } else { "unknown: no efficiency given" }
}

/// The least and most effort `k` may be over these moments, where that is past what it reads (`Model::effort_open`).
fn loss_open<'a>(j: &mut J, model: &Model, k: usize, at: impl Iterator<Item = &'a Moment> + Clone) {
    let screw = model.screw_note(k);
    if screw.is_some() || at.clone().any(|m| model.effort_open(k, m).iter().any(|x| *x > m.noise(k))) {
        let [least, most] = at.map(|m| model.effort_ends(k, m)).fold([f64::INFINITY, f64::NEG_INFINITY], |[l, h], [x, y]| [l.min(x), h.max(y)]);
        j["loss_open"] = json!({"effort": [n(least), n(most)], "why": screw.as_deref().unwrap_or(crate::reactions::BEARING_OPEN)});
    }
}

fn unseparated(j: &mut J, model: &Model) {
    if !model.unseparated.is_empty() {
        j["unseparated"] = json!(model.unseparated);
    }
}

pub(crate) fn at_moment(model: &Model, m: &Moment) -> (Vec<J>, Vec<J>, Vec<J>, Vec<J>, Vec<J>) {
    let acts = model
        .actuators
        .iter()
        .enumerate()
        .map(|(k, a)| {
            let mut j = json!({"path": a.path, "effort": n(m.effort[k]), "rate": n(m.rate[k]), "lo": n(m.lo[k]), "hi": n(m.hi[k]), "margin": n(m.margin(k)),
                   "reflected_inertia": n(m.reflected[k])});
            leaves_out(&mut j, a);
            assumes(&mut j, model, k);
            loss_unknown(&mut j, model.unknown_losses(k, m));
            if m.loss_bound[k] > 0.0 {
                j["loss_bound"] = n(m.loss_bound[k]);
            }
            loss_open(&mut j, model, k, [m].into_iter());
            if !model.effort_whole(k, m) {
                if !j["effort"].is_null() && model.own_refusal(k, m, true).is_none() {
                    j["effort_incomplete"] = j["effort"].take();
                }
                j["effort"] = J::Null;
            }
            if let Some(why) = model.refusal(k, m) {
                j["margin"] = J::Null;
                j["refused"] = json!(why);
            }
            j
        })
        .collect();
    let coords = model
        .coords
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let mut j = json!({"name": c.name, "value": n(m.q[k][0]), "rate": n(m.q[k][1]), "acceleration": n(m.q[k][2]), "effort": n(m.f[k])});
            if let Some(why) = model.coordinate_refusal(&[k], m) {
                (j["effort"], j["refused"]) = (J::Null, json!(why));
            }
            j
        })
        .collect();
    let given = |k: usize, u: f64| if model.coordinate_refusal(&[k], m).is_some() { J::Null } else { n(u) };
    let unpowered = model.coords.iter().zip(&m.unpowered).enumerate().filter_map(|(k, (c, u))| Some(json!({"coordinate": c.name, "effort": given(k, (*u)?)}))).collect();
    let reactions = (0..model.reactions.len())
        .map(|r| {
            let mut j = reaction(model, r);
            match model.reaction_refusal(r, m) {
                Some(why) => (j["force"], j["moment"], j["refused"]) = (J::Null, J::Null, json!(why)),
                None => {
                    let (f, mo) = m.reactions[r].local();
                    (j["force"], j["moment"]) = (json!(f.map(n)), json!(mo.map(n)));
                }
            }
            j
        })
        .collect();
    let couplings = model
        .couplings()
        .into_iter()
        .enumerate()
        .map(|(k, (name, lines))| {
            let mut j = coupling(model, m, k, name, &lines);
            j["relation"] = json!(name);
            unseparated(&mut j, model);
            j
        })
        .collect();
    (acts, coords, unpowered, reactions, couplings)
}

fn peak<T>(moments: impl Iterator<Item = T>, size: impl Fn(&T) -> f64) -> Option<T> {
    moments
        .fold(None, |best: Option<(f64, T)>, x| {
            let s = size(&x);
            match best {
                Some((b, y)) if !(s > b + crate::model::ROUNDING * b.abs()) => Some((b, y)),
                _ => Some((s, x)),
            }
        })
        .map(|(_, x)| x)
}

fn over_span(model: &Model, span: (f64, f64), at: &[(f64, std::sync::Arc<Moment>)]) -> (Vec<J>, Vec<J>, Vec<J>, Vec<J>, Vec<J>) {
    let peak_of = |v: &dyn Fn(&Moment) -> Option<f64>| peak(at.iter().filter_map(|(_, m)| Some((v(m)?, m.clone()))), |x| x.0.abs());
    let acts = model
        .actuators
        .iter()
        .enumerate()
        .map(|(k, a)| {
            let mut j = json!({"path": a.path});
            leaves_out(&mut j, a);
            assumes(&mut j, model, k);
            let mut unknown: Vec<&str> = Vec::new();
            for (_, m) in at {
                unknown.extend(model.unknown_losses(k, m).into_iter().filter(|c| !unknown.contains(c)).collect::<Vec<_>>());
            }
            loss_unknown(&mut j, unknown);
            let most = at.iter().map(|(_, m)| m.loss_bound[k]).fold(0.0, f64::max);
            if most > 0.0 {
                j["loss_bound"] = n(most);
            }
            loss_open(&mut j, model, k, at.iter().map(|(_, m)| &**m));
            let refusal = at.iter().find_map(|(_, m)| Some((m.t, model.refusal(k, m)?)));
            let refused = refusal.is_some();
            if let Some((t, why)) = refusal {
                j["refused"] = json!({"t": n(t), "why": why});
            }
            let unsplit = at.iter().any(|(_, m)| model.unsplit(k, m).is_some());
            if let Some((e, m)) = peak_of(&|m: &Moment| (!unsplit && model.own_refusal(k, m, true).is_none()).then_some(m.effort[k])) {
                let key = if at.iter().all(|(_, m)| model.effort_whole(k, m)) { "peak" } else { "peak_incomplete" };
                j[key] = json!({"effort": n(e), "t": n(m.t), "rate": n(m.rate[k]), "reflected_inertia": n(m.reflected[k])});
            }
            if !refused && let Ok((rms, error)) = model.rms_interval(k, span) {
                j["rms"] = n(rms);
                j["rms_band"] = n(ink_core::interval::mag(error));
                if -error.lo != error.hi {
                    let range = ink_core::interval::add_o(ink_core::interval::I::point(rms), error);
                    j["rms_bounds"] = json!([n(range.lo.max(0.0)), n(range.hi)]);
                }
            } else {
                j["rms"] = J::Null;
            }
            if !refused
                && let Some((_, m)) =
                    at.iter().filter(|(_, m)| m.lo[k] <= m.hi[k] && (m.lo[k].is_finite() || m.hi[k].is_finite())).map(|(_, m)| (m.margin(k), m)).min_by(|x, y| x.0.total_cmp(&y.0))
            {
                j["margin"] = json!({"margin": n(m.margin(k)), "t": n(m.t), "effort": n(m.effort[k]), "rate": n(m.rate[k]), "lo": n(m.lo[k]), "hi": n(m.hi[k])});
            }
            bound(&mut j, at.iter().map(|(_, m)| m.bound[k]));
            j
        })
        .collect();
    let coords = model
        .coords
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let mut j = json!({"name": c.name});
            if let Some((t, why)) = at.iter().find_map(|(_, m)| Some((m.t, model.coordinate_refusal(&[k], m)?))) {
                j["refused"] = json!({"t": n(t), "why": why});
                return j;
            }
            if let Some((e, m)) = peak_of(&|m: &Moment| Some(m.f[k])) {
                j["peak"] = json!({"effort": n(e), "t": n(m.t), "value": n(m.q[k][0]), "rate": n(m.q[k][1]), "acceleration": n(m.q[k][2])});
            }
            bound(&mut j, at.iter().map(|(_, m)| m.bound_f[k]));
            j
        })
        .collect();
    let unpowered = model
        .coords
        .iter()
        .enumerate()
        .filter_map(|(k, c)| {
            let (e, m) = peak_of(&|m: &Moment| m.unpowered[k])?;
            let refused = at.iter().any(|(_, m)| model.coordinate_refusal(&[k], m).is_some());
            let mut j = json!({"coordinate": c.name, "peak": {"effort": if refused { J::Null } else { n(e) }, "t": n(m.t)}});
            bound(&mut j, at.iter().map(|(_, m)| m.bound_u[k]));
            Some(j)
        })
        .collect();
    let reactions = (0..model.reactions.len())
        .map(|r| {
            let mut j = reaction(model, r);
            let coupled = model.train_reaches(r);
            let refused =
                |t: f64| model.reaction_refusal(r, &model.at(t)).or_else(|| if coupled { model.reaction_loss_unknown(r, &model.shaken(span, None, r, t).0) } else { None });
            if let Some((t, why)) = at.iter().find_map(|(_, m)| Some((m.t, refused(m.t)?))) {
                j["refused"] = json!({"t": n(t), "why": why});
                return j;
            }
            let read: Vec<(f64, [f64; 3], [f64; 3], f64, f64)> = at
                .iter()
                .map(|(_, m)| {
                    let (w, shakes) = model.shaken(span, None, r, m.t);
                    let w = &w.reactions[r];
                    let (f, mo) = w.local();
                    let o = [w.frame[9], w.frame[10], w.frame[11]];
                    let (bf, bm) = crate::reactions::shaken_band(&shakes, o);
                    (m.t, f, mo, bf, bm)
                })
                .collect();
            for (key, part) in [("peak_force", 0), ("peak_moment", 1)] {
                let size = |x: &(f64, [f64; 3], [f64; 3], f64, f64)| ink_core::v3::norm([x.1, x.2][part]);
                if let Some(x) = peak(read.iter(), |x| size(x)) {
                    j[key] = json!({"t": n(x.0), "force": x.1.map(n), "moment": x.2.map(n)});
                }
            }
            let (bf, bm) = read.iter().fold((0.0f64, 0.0f64), |b, x| (b.0.max(x.3), b.1.max(x.4)));
            if bf > 0.0 || bm > 0.0 {
                j["bound"] = json!({"force": n(bf), "moment": n(bm)});
            }
            j
        })
        .collect();
    let couplings = model
        .couplings()
        .into_iter()
        .enumerate()
        .map(|(k, (name, lines))| {
            let mut j = json!({"relation": name});
            if let Some((t, why)) = at.iter().find_map(|(_, m)| Some((m.t, model.tension_refusal(m, k)?))) {
                j["refused"] = json!({"t": n(t), "why": why});
                return j;
            }
            let tightest = |m: &Moment| model.tightest(k, m);
            if let Some((_, m)) = peak(at.iter(), |x| tightest(&x.1)) {
                j["peak"] = json!({"t": n(m.t), lines_key(model, k): m.tensions[lines.clone()].iter().copied().map(n).collect::<Vec<_>>()});
            }
            bound(&mut j, at.iter().flat_map(|(_, m)| model.tension_band(k, m.t, Some(span)).map_or(Vec::new(), |b| b.0)));
            if at.iter().any(|(_, m)| m.lossless.contains(&k)) {
                j["loss"] = json!(coupling_loss(model, name));
            }
            unseparated(&mut j, model);
            j
        })
        .collect();
    (acts, coords, unpowered, reactions, couplings)
}
