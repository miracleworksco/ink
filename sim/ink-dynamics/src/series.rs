//! `ink effort --series N`: what `--t` answers at one moment, at N even moments of the span in one run, as columns or a
//! CSV file. A sample bounds nothing: the extremes beside them are a separate answer, proven by intervals over every
//! moment (`extremes`) or said not to be.
use crate::command::{Read, at_moment, supplied, withhold};
use crate::{Model, simulate};
use ink_core::interval::{I, hull};
use ink_lang::InkError;
use ink_lang::command::{Args, n};
use rayon::prelude::*;
use serde_json::{Value as J, json};

const POINTS: usize = 200;
const MOST: usize = 10_000;

/// N or N mm: a load summed from parts that cancel leaves its rounding, 1e-13 N mm where a joint carries none.
const NOISE: f64 = 1e-9;

const READS: &str = "samples at even moments, each what --t gives there: a peak can fall between two, so none is a proof of one. \
    `extremes` answers for the whole span";

/// How many samples are asked for: `--series N`, or a file to write them to.
pub(crate) fn asked(a: &Args) -> Result<Option<usize>, InkError> {
    let count = match a.get("series") {
        None if a.get("out").is_none() => return Ok(None),
        None | Some("true") => POINTS,
        Some(given) => given
            .parse()
            .ok()
            .filter(|k| (2..=MOST).contains(k))
            .ok_or_else(|| InkError::msg(format!("--series expects how many moments to sample, a whole number from 2 to {MOST}, got '{given}'")))?,
    };
    Ok(Some(count))
}

/// A column's numbers to seven digits, 0 where one is the rounding of the column's largest or under `noise`: a sample is
/// an estimate, and a long series is read by a model.
fn short<'a>(cells: impl Iterator<Item = &'a J> + Clone, noise: f64) -> J {
    let noise = noise.max(1e-12 * cells.clone().filter_map(J::as_f64).fold(0.0, |most, x| x.abs().max(most)));
    cells.map(|v| v.as_f64().map_or(J::Null, |x| if x.abs() <= noise { json!(0.0) } else { n(format!("{x:.6e}").parse().unwrap_or(x)) })).collect()
}

/// The columns of each kind of row: its name's key, and its numbers'.
struct Kind {
    rows: &'static str,
    name: &'static str,
    keys: &'static [&'static str],
}

const KINDS: [Kind; 4] = [
    Kind { rows: "actuators", name: "path", keys: &["position", "rate", "effort", "lo", "hi", "power_w"] },
    Kind { rows: "coordinates", name: "name", keys: &["value", "rate", "acceleration"] },
    Kind { rows: "couplings", name: "relation", keys: &["tensions", "torques"] },
    Kind { rows: "reactions", name: "path", keys: &["force", "moment"] },
];

fn watts(turn: bool) -> f64 {
    if turn { 1e-3f64.to_radians() } else { 1e-3 }
}

/// Every kind's rows at moment `t`, as `--t` gives them, each actuator with its position and power too.
fn rows_at(run: &Read, sim: Option<&Result<std::sync::Arc<simulate::Simulation>, String>>, t: f64) -> [Vec<J>; 4] {
    let model = &run.model;
    let m = model.uncached(t);
    if let Some(why) = &m.unsolved {
        let named = |names: Vec<&str>, key: &str| names.into_iter().map(|x| json!({key: x, "refused": why})).collect();
        return [
            named(model.actuators.iter().map(|a| a.path.as_str()).collect(), "path"),
            named(model.coords.iter().map(|c| c.name.as_str()).collect(), "name"),
            named(model.couplings().into_iter().map(|c| c.0).collect(), "relation"),
            named(model.reactions.iter().map(|r| r.path.as_str()).collect(), "path"),
        ];
    }
    let (mut actuators, mut coordinates, mut unpowered, mut reactions, mut couplings) = at_moment(model, &m);
    withhold(model, run.weightless, &[(0.0, m)], [&mut actuators, &mut coordinates, &mut unpowered, &mut reactions, &mut couplings]);
    let mut actuators = J::Array(actuators);
    supplied(&mut actuators, model, sim, Err(t));
    let J::Array(mut actuators) = actuators else { unreachable!("a list") };
    for (k, row) in actuators.iter_mut().enumerate() {
        row["position"] = n(model.position(k, t));
        if let (Some(e), Some(w)) = (row["effort"].as_f64(), row["rate"].as_f64()) {
            row["power_w"] = n(e * w * watts(model.actuators[k].turn));
        }
    }
    [actuators, coordinates, couplings, reactions]
}

/// The rows of every moment turned into columns: a key's list over t, or a list of them where it has several numbers.
fn columns(kind: &Kind, ts: &[f64], at: &[&Vec<J>]) -> Vec<J> {
    (0..at[0].len())
        .map(|i| {
            let mut out = json!({kind.name: at[0][i][kind.name]});
            for &key in kind.keys {
                let cells: Vec<&J> = at.iter().map(|rows| &rows[i][key]).collect();
                out[key] = match cells.iter().find(|c| !c.is_null()) {
                    None => continue,
                    Some(J::Array(first)) => (0..first.len()).map(|c| short(cells.iter().map(|x| &x[c]), NOISE)).collect(),
                    Some(_) => short(cells.into_iter(), 0.0),
                };
            }
            if let Some((t, why)) = ts.iter().zip(at).find_map(|(t, rows)| rows[i]["refused"].as_str().map(|why| (t, why))) {
                out["refused"] = json!({"t": n(*t), "why": why});
            }
            for key in ["lacks", "assumes"] {
                if let Some(why) = at[0][i].get(key) {
                    out[key] = why.clone();
                }
            }
            out
        })
        .collect()
}

const PIECES: usize = 4096;

/// The least and most `bound` allows over every moment of the steps, each step past what was read there by over 1% of the
/// largest halved while that may bring it closer. Err: a step it has no bound over.
fn hulled(steps: &[(f64, f64)], read: (f64, f64), bound: impl Fn((f64, f64)) -> Option<I> + Sync) -> Result<I, (f64, f64)> {
    let near = 0.01 * read.0.abs().max(read.1.abs());
    let far = |x: &I| x.hi > read.1 + near || x.lo < read.0 - near;
    let (mut out, mut todo, mut asked) = (None::<I>, steps.to_vec(), 0);
    while !todo.is_empty() {
        asked += todo.len();
        let found: Vec<Option<I>> = todo.par_iter().map(|&s| bound(s).filter(|x| x.is_finite())).collect();
        let mut next = Vec::new();
        for (s, x) in todo.into_iter().zip(found) {
            let mid = ink_core::eval::span_mid(s);
            let halves = s.0 < mid && mid < s.1 && asked + next.len() < PIECES;
            match x {
                Some(x) if !(halves && far(&x)) => out = Some(out.map_or(x, |o| hull(o, x))),
                None if !halves => return Err(s),
                _ => next.extend([(s.0, mid), (mid, s.1)]),
            }
        }
        todo = next;
    }
    out.ok_or((f64::NAN, f64::NAN))
}

/// Each actuator's least and most effort, rate and power over the span: `proven` holds at every moment of it, by
/// intervals; `estimated` is the least and most of every moment read, the samples and the steps' own.
fn extremes(run: &Read, series: &[J]) -> Vec<J> {
    let (model, steps) = (&run.model, run.steps.as_ref().expect("a span has steps"));
    let list: Vec<(f64, f64)> = steps.ends.windows(2).map(|w| (w[0], w[1])).collect();
    let limit = |at: (f64, f64)| format!("no bound over t {} to {}", at.0, at.1);
    let of = |(k, columns): (usize, &J)| {
        let (act, mut out) = (&model.actuators[k], json!({"path": model.actuators[k].path}));
        let watt = watts(act.turn);
        let spring = columns["effort"].is_array() && !matches!(run.sprung[k], Ok(false));
        let plan = match columns.get("refused") {
            Some(r) => Err(format!("refused at t {}", r["t"])),
            None if spring => Err("the effort comes from a spring simulation, without interval bounds".into()),
            None if !act.estimated_inputs.is_empty() => Err(format!("the motion uses estimates ({})", act.estimated_inputs.join(", "))),
            None => model.wire_omission(k).map_or_else(|| model.bounded(k), Err),
        };
        let effort = |s| model.effort_range(plan.as_ref().ok()?, s);
        let rate = |s| model.rate_range(k, s);
        let power = |s| Some(ink_core::interval::mul_o(ink_core::interval::mul_o(effort(s)?, rate(s)?), I::new(watt.next_down(), watt.next_up())));
        let why = plan.as_ref().err().cloned();
        let rate_estimate = (!act.estimated_motion.is_empty()).then(|| format!("the rate uses estimates ({})", act.estimated_motion.join(", ")));
        type Bound<'a> = &'a (dyn Fn((f64, f64)) -> Option<I> + Sync);
        let asked: [(&str, Bound, Option<&String>, &(dyn Fn(&crate::Moment) -> f64 + Sync)); 3] = [
            ("effort", &effort, why.as_ref(), &|m| m.effort[k]),
            ("rate", &rate, rate_estimate.as_ref(), &|m| m.rate[k]),
            ("power_w", &power, why.as_ref(), &|m| m.effort[k] * m.rate[k] * watt),
        ];
        for (key, bound, why, value) in asked {
            let Some(samples) = columns[key].as_array() else { continue };
            // A spring's effort is its simulation's, which the steps' moments do not read.
            let moments = run.at.iter().filter(|(_, m)| key == "rate" || !spring && model.effort_whole(k, m)).map(|(_, m)| value(m));
            let read = samples.iter().filter_map(J::as_f64).chain(moments).filter(|x| x.is_finite());
            let (lo, hi) = read.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
            let proven = match why {
                Some(why) => Err(why.clone()),
                None if !steps.unchecked.is_empty() => Err(format!("its position or speed may jump at t {}", steps.unchecked[0].0)),
                None => hulled(&list, (lo, hi), bound).map_err(limit),
            };
            out[key] = json!({"proven": proven.as_ref().ok().map(|x| [x.lo, x.hi]), "estimated": [n(lo), n(hi)]});
            if let Err(why) = proven {
                out[key]["why"] = json!(format!("not proven: {why}"));
            }
        }
        out
    };
    series.iter().enumerate().map(of).collect()
}

/// `series` and `extremes` over the run's span, `count` moments from its start to its end.
pub(crate) fn report(run: &Read, sim: Option<&Result<std::sync::Arc<simulate::Simulation>, String>>, span: (f64, f64), count: usize) -> (J, J) {
    let last = count - 1;
    let ts: Vec<f64> = (0..count).map(|k| if k == last { span.1 } else { span.0 + (span.1 - span.0) * (k as f64 / last as f64) }).collect();
    let at: Vec<[Vec<J>; 4]> = ts.par_iter().map(|&t| rows_at(run, sim, t)).collect();
    let mut series = json!({"points": count, "reads": READS, "t": ts});
    for (k, kind) in KINDS.iter().enumerate() {
        let rows: Vec<&Vec<J>> = at.iter().map(|m| &m[k]).collect();
        series[kind.rows] = J::Array(columns(kind, &ts, &rows));
    }
    let extremes = extremes(run, series["actuators"].as_array().expect("a list"));
    (series, J::Array(extremes))
}

/// The series as a table, a line a moment. An effort's proven least and most stand beside its samples on every line,
/// empty where nothing is proven, so the table alone never passes its largest sample off as the peak.
pub(crate) fn csv(model: &Model, series: &J, extremes: &J) -> String {
    let turn = |path: &J| model.actuators.iter().any(|a| path == a.path.as_str() && a.turn);
    let mut table: Vec<(String, Vec<String>)> = Vec::new();
    let cells = |v: &J| v.as_array().into_iter().flatten().map(|x| if x.is_null() { String::new() } else { x.to_string() }).collect::<Vec<_>>();
    let ts = cells(&series["t"]);
    table.push(("t [s]".into(), ts.clone()));
    for kind in &KINDS {
        for row in series[kind.rows].as_array().into_iter().flatten() {
            let (name, turn) = (row[kind.name].as_str().unwrap_or_default(), kind.rows == "actuators" && turn(&row["path"]));
            let mut column = |what: &str, unit: &str, v: Vec<String>| {
                let unit = if unit.is_empty() { String::new() } else { format!(" [{unit}]") };
                table.push((format!("{name} {what}{unit}"), v));
            };
            let several = |key: &str| row[key].as_array().into_iter().flatten().enumerate().map(|(i, v)| (i, cells(v))).collect::<Vec<_>>();
            let effort = if turn { "N mm" } else { "N" };
            for &key in kind.keys.iter().filter(|k| row[**k].is_array()) {
                match key {
                    "position" => column("position", if turn { "deg" } else { "mm" }, cells(&row[key])),
                    "rate" if kind.rows == "actuators" => column("rate", if turn { "deg/s" } else { "mm/s" }, cells(&row[key])),
                    "effort" => {
                        column("effort sampled", effort, cells(&row[key]));
                        let proven = extremes.as_array().into_iter().flatten().find(|e| e["path"] == row["path"]).map_or(&J::Null, |e| &e["effort"]["proven"]);
                        for (i, what) in ["effort proven least", "effort proven most"].into_iter().enumerate() {
                            column(what, effort, vec![proven.get(i).map_or(String::new(), J::to_string); ts.len()]);
                        }
                    }
                    "lo" => column("limit least", effort, cells(&row[key])),
                    "hi" => column("limit most", effort, cells(&row[key])),
                    "power_w" => column("power sampled", "W", cells(&row[key])),
                    "tensions" => several(key).into_iter().for_each(|(i, v)| column(&format!("tension {}", i + 1), "N", v)),
                    "torques" => several(key).into_iter().for_each(|(i, v)| column(&format!("torque {}", i + 1), "N mm", v)),
                    "force" => several(key).into_iter().for_each(|(i, v)| column(["fx", "fy", "fz"][i], "N", v)),
                    "moment" => several(key).into_iter().for_each(|(i, v)| column(["mx", "my", "mz"][i], "N mm", v)),
                    _ => column(key, "", cells(&row[key])),
                }
            }
        }
    }
    let quoted = |x: &str| if x.contains([',', '"', '\n']) { format!("\"{}\"", x.replace('"', "\"\"")) } else { x.to_string() };
    let mut out = table.iter().map(|c| quoted(&c.0)).collect::<Vec<_>>().join(",") + "\n";
    for i in 0..ts.len() {
        out += &(table.iter().map(|c| c.1[i].as_str()).collect::<Vec<_>>().join(",") + "\n");
    }
    out
}
