//! Coverage is an index of the evidence in this answer, never a release decision.
//! Each pillar has a state and a short reason. The line groups them in fixed order.
use crate::{Args, Item, J, Session, json};
use std::sync::OnceLock;

pub enum Probe<'a> {
    /// Can these parts be made by this process? Every one of them is asked.
    Making(Making<'a>),
    Fasteners {
        target: Option<&'a str>,
        all: &'a str,
    },
    Retention,
    Attachments,
    Sourcing(Option<&'a str>),
}

/// A process as the check that knows it names it, and the limits a caller sets.
#[derive(Default)]
pub struct Making<'a> {
    /// As the caller names it: `cnc-turn` asks more than `cnc`.
    pub process: &'a str,
    pub min_bend_radius: Option<f64>,
    pub max_overhang: Option<f64>,
    pub max_bridge: Option<f64>,
    pub bead_width: Option<f64>,
    /// Judge a print standing as it is placed and no other way: what a mesh file holds is printed so.
    pub as_placed: bool,
}

pub enum Evidence {
    Passed(J),
    Failed(J),
    Incomplete(J),
    /// Nothing to check, and what it would have asked had it been able to.
    NotApplicable(Vec<String>),
}

/// Why a screw's host or nut axial limit cannot be settled (stays open, never yes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrewPullOpen {
    /// The design omits a required fact (such as the host part's material).
    Lacks,
    /// The stated material is outside Ink's material table.
    Outside,
    /// The thread engagement or receiver could not be read.
    Undecided,
}

/// What holds a screw's thread in its host, nut, or insert when an axial pull is stated on it.
#[derive(Clone, Debug)]
pub struct ScrewPullLimit {
    pub screw: String,
    pub rule: &'static str,
    pub limit_name: &'static str,
    pub from: String,
    /// `(value_n, uncertainty_band_n, is_estimated)` when known; `None` when open.
    pub limit_n: Option<(f64, Option<(f64, f64)>, bool)>,
    pub open: Option<ScrewPullOpen>,
    pub notes: Vec<String>,
}

type Hook = fn(Probe<'_>, &mut Session, &[Item]) -> Result<Evidence, String>;
pub(super) static PROBE: OnceLock<Hook> = OnceLock::new();

type ScrewPullHook = fn(&mut ink::lang::Doc, &ink::eval::Ctx, &str, &[&str]) -> Result<Vec<ScrewPullLimit>, String>;
static SCREW_PULL: OnceLock<ScrewPullHook> = OnceLock::new();

/// Install the distribution's offline checks before serving any requests.
pub fn set_readiness_probe(hook: Hook) {
    PROBE.set(hook).expect("readiness probe already installed");
}

/// Install the fastener host/nut axial pull check used by `within-ratings` when a screw states an axial pull.
pub fn set_screw_pull_hook(hook: ScrewPullHook) {
    let _ = SCREW_PULL.set(hook);
}

pub(crate) fn screw_pull_limits(doc: &mut ink::lang::Doc, ctx: &ink::eval::Ctx, top: &str, screws: &[&str]) -> Result<Vec<ScrewPullLimit>, String> {
    match SCREW_PULL.get() {
        Some(hook) => hook(doc, ctx, top, screws),
        None => Ok(vec![]),
    }
}

/// One thing to ask of a design, the command that answers it, and why it is not named where the file gives it nothing to
/// answer.
pub(crate) struct Question {
    pub ask: &'static str,
    run: &'static str,
    without: &'static str,
}

/// The one list: `ink --help` prints it, and a proof names the rows it leaves open.
pub(crate) const QUESTIONS: [Question; 6] = [
    Question { ask: "Is it sound? Loose parts, overlaps over its motion, and its requirements", run: "ink check FILE --stage proof", without: "" },
    Question { ask: "Will its screws hold, and can a driver reach them? A proof asks this too", run: "ink verify fastener-fit FILE", without: "" },
    Question { ask: "Can its parts be made?", run: "ink verify dfm FILE", without: "No part says how it is made: (attr process \"3d-print\"), cnc, sheet-metal or molded-plastic" },
    Question { ask: "Is it strong and stiff enough?", run: "ink solve FILE", without: "The file has no (study ...): ink spec --section Studies" },
    Question { ask: "Can it be put together, in some order?", run: "ink verify draft-sequence FILE", without: "" },
    Question { ask: "What must be bought and made?", run: "ink bom inspect FILE", without: "" },
];

/// What the process check says of `items`. None in an `ink` without one.
pub(crate) fn making(s: &mut Session, items: &[Item], how: Making<'_>) -> Option<Result<Evidence, String>> {
    PROBE.get().map(|probe| probe(Probe::Making(how), s, items))
}

impl Question {
    /// Its command, or why there is none here.
    pub fn answer(&self) -> Result<&'static str, String> {
        crate::help::lacking(self.run.split(' ').nth(1).expect("a command")).map_or(Ok(self.run), Err)
    }
}

fn fastener_rows(screws: &J) -> impl Iterator<Item = &J> {
    std::iter::once(screws).chain(screws["other_assemblies"].as_object().into_iter().flat_map(|others| others.values()))
}

fn on_estimate(screws: &J, code: &str) -> bool {
    screws["by_estimate"].as_array().into_iter().flatten().any(|f| f["code"] == code)
}

/// Whether an answer rests on one of these quantities, at any depth.
fn rests(row: &J, on: &[&str]) -> bool {
    row["rests_on"].as_array().into_iter().flatten().any(|r| r["name"].as_str().is_some_and(|name| on.contains(&name)) || rests(r, on))
}

/// The answer that holds a motor to its torque over speed, if any: its joint's own claim, or a rating of one of its parts that
/// rests on both the torque asked of it and its speed.
fn motor_asked<'a>(rows: &'a [J], motor: &J) -> Option<&'a J> {
    let on = |r: &J| motor["on"].as_array().is_some_and(|on| on.contains(&r["on"]));
    let whole = |r: &J| rests(r, &["speed"]) && rests(r, &["torque", "force"]);
    let all: Vec<&J> = rows.iter().flat_map(|r| std::iter::once(r).chain(r["rests_on"].as_array().into_iter().flatten())).collect();
    let mut asked = all.into_iter().filter(|r| motor["claim"].is_string() && r["name"] == motor["claim"] || on(r) && whole(r));
    let answered = |r: &J| r["verdict"] == "yes" || r["verdict"] == "no";
    let first = asked.next()?;
    Some(if answered(first) { first } else { asked.find(|r| answered(r)).unwrap_or(first) })
}

/// `x` to four figures.
fn figures(x: f64) -> String {
    let p = 10f64.powi(3 - x.abs().max(1e-300).log10().floor() as i32);
    if x == 0.0 {
        return "0".into();
    }
    let x = if p.is_finite() { (x * p).round() / p } else { x };
    x.to_string()
}

/// What a proof asked itself of the drive at `path`: that it turns no faster than its torque is known, and has the torque.
fn motor_rows<'a>(checks: &'a J, path: &str) -> [Option<&'a J>; 2] {
    let row = |of: &str| checks["motors"]["motors"].as_array()?.iter().find(|r| r["name"].as_str().and_then(|n| n.strip_prefix(of)) == Some(path));
    ["motor-speed:", "effort-limits:"].map(row)
}

// Keep these in not_checked. A drive on another shaft or a coupling
// transmitting torque alone says nothing about a sideways pull here.
fn quiet_shaft(shaft: &J) -> bool {
    shaft["no_side_load"] == true || (shaft["weight_only"] == true && shaft["limit_N"].is_null())
}

/// The motors placed at the given inputs, with what is left open of them at a case, or of one placed only there.
pub(super) fn motors_at_cases(motors: &mut J, cases: &J) {
    let Some(motors) = motors.as_array_mut() else { return };
    // Torque and shaft load can be worst at different inputs. Keep the entire
    // shaft observation from one case, never the force and moment from two.
    let rank = |shaft: &J| {
        let priority = match shaft["status"].as_str() {
            Some("failed") => 3,
            Some("unknown") => 2,
            Some("estimated") => 1,
            _ => 0,
        };
        let force = shaft["peak_N"].as_f64().or_else(|| shaft["installed_N"].as_f64()).unwrap_or(0.);
        let bend = shaft["peak_bending_N_mm"].as_f64().or_else(|| shaft["installed_bending_N_mm"].as_f64()).unwrap_or(0.);
        let lever = shaft["rated_offset_mm"].as_f64().filter(|&d| d > 0.).unwrap_or(f64::INFINITY);
        (priority, !quiet_shaft(shaft), force.max(bend / lever) / shaft["limit_N"].as_f64().unwrap_or(1.))
    };
    for at in cases.as_array().into_iter().flatten() {
        for m in at["motors"].as_array().into_iter().flatten() {
            let mut here = m.clone();
            let case = &at["case"];
            if let Some(why) = m["why"].as_str() {
                here["why"] = json!(format!("{}, {why}", where_case(case)));
            }
            if let Some(shaft) = here.get_mut("shaft_load") {
                shaft["case"] = case.clone();
                shaft["detail"] = json!(format!("{}: {}", where_case(case), shaft["detail"].as_str().unwrap_or_default()));
            }
            let Some(k) = motors.iter_mut().find(|k| k["path"] == m["path"]) else {
                motors.push(here);
                continue;
            };
            if rank(&here["shaft_load"]) > rank(&k["shaft_load"]) {
                k["shaft_load"] = here["shaft_load"].take();
            }
            if m["claim"].is_null() && !k["claim"].is_null() {
                if let Some(shaft) = k.get_mut("shaft_load") {
                    here["shaft_load"] = shaft.take();
                }
                *k = here;
            } else if k["beside"].is_null() {
                k["beside"] = m["beside"].clone();
            }
        }
    }
    if let Some(at) = cases.as_array().into_iter().flatten().find(|at| at["not_loaded"] == true) {
        for m in motors.iter_mut().filter(|m| m["shaft_load"]["status"] == "estimated") {
            m["shaft_load"] = json!({"status":"unknown", "case":at["case"], "detail":format!("Shaft load not checked at case {}", at["case"])});
        }
    }
}

/// `where pull is 200 and mode is fast`.
fn where_case(case: &J) -> String {
    let said = |v: &J| v.as_str().map_or_else(|| v.as_f64().map_or_else(|| v.to_string(), figures), str::to_owned);
    let of: Vec<String> = case.as_object().into_iter().flatten().map(|(k, v)| format!("{k} is {}", said(v))).collect();
    format!("where {}", of.join(" and "))
}

/// The answer a claim fails by, and the case it is of where the given inputs' holds.
fn failed_at(row: &J) -> (&J, Option<&J>) {
    let fails = |r: &J| r["status"] == "fails" || r["status"] == "failed" || r["verdict"] == "no";
    if fails(&row["at_values_result"]) {
        return (row, None);
    }
    row["cases"].as_array().into_iter().flatten().find(|c| fails(c)).map_or((row, None), |c| (c, Some(&c["case"])))
}

/// The first motor its own motion asks too much of, with what it asks and what it can give.
pub(super) fn motor_failed(checks: &J) -> Option<String> {
    let motors = checks["load"]["motors"].as_array()?;
    let (motor, speed, row) = motors.iter().find_map(|m| {
        let [speed, torque] = motor_rows(checks, m["path"].as_str()?).map(|r| r.filter(|r| r["verdict"] == "no"));
        Some((m, speed.is_some(), speed.or(torque)?))
    })?;
    let (row, case) = failed_at(row);
    let case = case.map(|c| format!(" {}", where_case(c))).unwrap_or_default();
    let turns = motor["turns"] != false;
    let of = |k: &str| row["terms"][k].as_f64().map(figures);
    let at = row["t"].as_f64().map(|t| format!(" at t = {}{case}", figures(t))).unwrap_or(case);
    let rate = row["terms"]["rate"].as_f64().map(|r| if turns { format!("{} rpm", figures(r.abs() / 6.0)) } else { format!("{} mm/s", figures(r.abs())) })?;
    let path = motor["path"].as_str()?;
    if speed && motor["limits_follow_speed"] == false {
        return Some(format!(
            "{path} can give nothing{at}, at {rate}: the limits its joint states leave no room there. They change with time and not with its speed, so check the limits. Slowing it does not help."
        ));
    }
    if speed {
        return Some(format!("{path} moves at {rate}{at}, past the last speed its torque is known at, so its motion is faster than it can be shown to go."));
    }
    let unit = if turns { "N*mm" } else { "N" };
    let gives = match (of("lo"), of("hi")) {
        (Some(lo), Some(hi)) => format!("{lo} to {hi}"),
        (Some(lo), None) => format!("no less than {lo}"),
        (None, hi) => format!("no more than {}", hi?),
    };
    let shared = row["notes"].as_array().into_iter().flatten().filter_map(J::as_str).find(|n| n.contains("how they share"));
    let shared = shared.map(|n| format!(" {n}.")).unwrap_or_default();
    Some(format!("{path} needs {} {unit} at {rate}{at}, and can give {gives} {unit} there.{shared}", of("effort")?))
}

/// Motors no requirement asks that a proof found to hold on an estimate, each with what it has in hand.
fn motors_held(checks: &J) -> Vec<(String, String)> {
    let held = |m: &J| {
        let path = m["path"].as_str()?;
        let spare = motor_rows(checks, path)[1]?["value"].as_f64()?;
        let unit = if m["turns"] != false { "N*mm" } else { "N" };
        (motor_left(checks, m)?.0 == HELD).then(|| (path.to_string(), format!("{} {unit} in hand at its tightest", figures(spare))))
    };
    checks["load"]["motors"].as_array().into_iter().flatten().filter_map(held).collect()
}

/// Motors that hold at every moment, where nothing asks whether they stay cool over them all.
fn motors_warm(checks: &J) -> Vec<String> {
    let rows = checks["requirements"]["requirements"].as_array().map_or(&[][..], Vec::as_slice);
    let warm = |m: &&J| motor_left(checks, m).is_some_and(|why| why.0 == HELD || why.0 == ASKED) && !cool(rows, m);
    checks["load"]["motors"].as_array().into_iter().flatten().filter(warm).filter_map(|m| Some(m["path"].as_str()?.to_string())).collect()
}

/// Whether an answer holds a motor's effort over its whole motion to less than it ever gives. A stepper's current, and so its
/// heat, is its driver's whatever it turns.
fn cool(rows: &[J], m: &J) -> bool {
    let by = |r: &J| m["cooled_by"].as_array().is_some_and(|by| by.contains(&r["name"]));
    let on = |r: &J| m["on"].as_array().is_some_and(|on| on.contains(&r["on"]));
    let limit = |r: &J| r["rests_on"].as_array().into_iter().flatten().find_map(|x| x["number"].as_f64());
    let rated = |r: &J| on(r) && rests(r, &["rms-torque"]) && limit(r).zip(m["most"].as_f64()).is_some_and(|(limit, most)| limit < most);
    let of = |r: &J| (r["verdict"] == "yes" || r["verdict"] == "no") && (by(r) || rated(r));
    m["stepper"] == true || rows.iter().any(|r| of(r) || r["rests_on"].as_array().is_some_and(|below| below.iter().any(of)))
}

const HELD: &str = "held on an estimate";
const ASKED: &str = "held";
const UNSETTLED: &str = "not settled";
/// What `Package::motors` calls a joint that is loaded and that nothing drives.
const UNDRIVEN: &str = "nothing supplies it";
const HEAT: &str = "Only the most they need at any moment is held, not whether they stay cool over the whole motion. Ask that, (require NAME (value (effort-rms PATH) < LIMIT)), \
    LIMIT what the maker says it gives for good: a rating at or above its stall torque is its gearbox's, and says nothing of its heat";

/// Why the question put to a motor has no answer, and the case it has none at.
fn unsettled(row: &J) -> Option<String> {
    let why = |r: &J| r["unavailable"].as_str().or(r["note"].as_str()).map(|w| w.trim_end_matches('.').to_string());
    why(row).or_else(|| why(&row["at_values_result"])).or_else(|| {
        let mut cases = row["cases"].as_array().into_iter().flatten();
        cases.find_map(|c| Some(format!("{}: {}", where_case(&c["case"]), why(c)?)))
    })
}

/// Why a motor is not proven to drive its motion, in a few words and in full; `HELD` or `ASKED` where it has the torque at
/// every moment, None where it is answered no.
fn motor_left(checks: &J, m: &J) -> Option<(String, String)> {
    // Named for the pull on its shaft alone: its own claim asks its torque.
    if m["why"].is_null() {
        return None;
    }
    let asked = &checks["requirements"];
    let rows = asked["requirements"].as_array().map_or(&[][..], Vec::as_slice);
    let why = || m["why"].as_str().unwrap_or_default().to_string();
    let brief = || m["brief"].as_str().unwrap_or("not asked").to_string();
    let [speed, torque] = motor_rows(checks, m["path"].as_str().unwrap_or_default());
    let is = |r: Option<&J>, said: &str| r.is_some_and(|r| r["verdict"] == said);
    let asked_yes = Some((ASKED.to_string(), String::new()));
    // Under its stall line at every moment, with no torque its maker says it can keep up: the rating stays open, and what is
    // left to ask of the motor is its heat.
    let unrated = ink_claims::Verdict::NotSettled(ink_claims::Unsettled::NoWorkingLimit).to_string();
    let within = |r: &J| r["verdict"] == "yes" || r["why"].as_str().is_some_and(|why| unrated.ends_with(why));
    match motor_asked(rows, m) {
        // One asked of it at some cases only leaves the rest to the proof.
        Some(r) if within(r) && torque.is_some() => {}
        Some(r) if within(r) => return asked_yes,
        Some(r) if r["verdict"] == "no" => return None,
        Some(r) => {
            let of = r["name"].as_str().unwrap_or("a rating");
            return Some((format!("{of} has no answer"), format!("{of} is asked of it and has no answer (checks.requirements)")));
        }
        None if asked["verdict"] == "stopped" || asked["counts"].is_null() => {
            return Some(("the proof stopped".into(), "the proof stopped before it read all its requirements".into()));
        }
        None => {}
    }
    if is(speed, "no") || is(torque, "no") {
        return None;
    }
    if speed.is_some() && !is(speed, "yes") || torque.is_some() && !is(torque, "yes") {
        let open = [speed, torque].into_iter().flatten().filter(|r| r["verdict"] != "yes").find_map(unsettled).unwrap_or("checks.motors has what was read".into());
        return Some((UNSETTLED.into(), format!("the proof asked whether it can drive its motion, and that is not settled: {open}")));
    }
    match torque {
        None => Some((brief(), why())),
        Some(_) if m["claim"].is_null() => Some((brief(), format!("{}. That limit it keeps, on an estimate", why()))),
        Some(_) if m["beside"].is_string() => {
            let part = m["beside"].as_str().unwrap_or_default().trim_end_matches('.');
            Some(("its load may not all be counted".into(), format!("what it carries may not all be counted: {part}")))
        }
        Some(r) if r["strength"] == "proven" => asked_yes,
        Some(_) => Some((HELD.into(), String::new())),
    }
}

/// The motors with no answer, by why.
fn motors_left(checks: &J) -> Vec<((String, String), Vec<String>)> {
    let mut left: Vec<((String, String), Vec<String>)> = Vec::new();
    for m in checks["load"]["motors"].as_array().into_iter().flatten() {
        let Some(why) = motor_left(checks, m).filter(|why| why.0 != HELD && why.0 != ASKED) else { continue };
        let path = m["path"].as_str().unwrap_or_default().to_string();
        match left.iter_mut().find(|(w, _)| *w == why) {
            Some((_, paths)) => paths.push(path),
            None => left.push((why, vec![path])),
        }
    }
    left
}

/// The requirements that pass though a point was found that breaks them, by less than their accuracy, each with its note.
fn passed_near(checks: &J) -> Vec<(&str, &str)> {
    let rows = checks["requirements"]["requirements"].as_array().into_iter().flatten();
    rows.filter_map(|r| Some((r["name"].as_str()?, r["near_note"].as_str()?))).collect()
}

/// The first four of them, and how many more.
fn few(parts: &[&str]) -> String {
    let more = if parts.len() > 4 { format!(" and {} more", parts.len() - 4) } else { String::new() };
    format!("{}{more}", parts[..parts.len().min(4)].join(", "))
}

/// Those of `motors_left` that are not among what the design never states, which says of a joint nothing drives what it needs.
fn motors_unsaid(checks: &J) -> Vec<((String, String), Vec<String>)> {
    let undriven: Vec<&J> = checks["load"]["unstated"].as_array().into_iter().flatten().filter_map(|r| r["undriven"].as_array()).flatten().collect();
    let mut left = motors_left(checks);
    left.iter_mut().filter(|((brief, _), _)| brief == UNDRIVEN).for_each(|(_, paths)| paths.retain(|p| !undriven.iter().any(|u| *u == p)));
    left.retain(|(_, paths)| !paths.is_empty());
    left
}

/// The parts under load that no rating covers, by why: how many, and the first four. Those the ratings asked found, then the
/// gears and belts nobody asked about.
fn unrated(checks: &J) -> Vec<(usize, String, String)> {
    let rows = checks["requirements"]["requirements"].as_array().into_iter().flatten();
    let mut found: Vec<(&str, &str)> = Vec::new();
    for (part, why) in
        rows.flat_map(|r| ["not_rated", "no_limit_stated"].map(|k| r["parts"][k].as_array())).flatten().flatten().filter_map(|p| Some((p["part"].as_str()?, p["why"].as_str()?)))
    {
        if !found.iter().any(|(p, _)| *p == part) {
            found.push((part, why));
        }
    }
    let meshes: Vec<&str> = checks["load"]["meshes_unrated"].as_array().into_iter().flatten().filter_map(J::as_str).filter(|p| !found.iter().any(|(q, _)| q == p)).collect();
    let loaded: Vec<&str> = found.iter().map(|(p, _)| *p).collect();
    let mut out = Vec::new();
    if let Some((_, why)) = found.first() {
        out.push((loaded.len(), few(&loaded), if loaded.len() == 1 { why.to_string() } else { format!("{}: {why}", loaded[0]) }));
    }
    if !meshes.is_empty() {
        out.push((meshes.len(), few(&meshes), "a gear, a belt or the like passes force between them, and its teeth or cord are not checked either".into()));
    }
    out
}

/// The verdict in a line of its own, with what the proof did not look at: who reads no further still sees it.
fn set_headline(summary: &mut J, checks: &J) {
    let few = |of: Vec<String>| {
        let more = of.len().saturating_sub(3);
        of[..of.len() - more].join(", ") + &if more > 0 { format!(" +{more} more") } else { String::new() }
    };
    let (mut open, mut unasked) = (Vec::new(), Vec::new());
    for ((brief, _), paths) in motors_left(checks) {
        match brief.as_str() {
            UNSETTLED => open.extend(paths),
            _ => unasked.extend(paths.into_iter().map(|p| format!("{p}: {brief}"))),
        }
    }
    let pulled = checks["load"]["motors"].as_array().into_iter().flatten().filter(|m| m["shaft_load"]["status"] == "unknown" && !quiet_shaft(&m["shaft_load"]));
    let pulled: Vec<String> = pulled.filter_map(|m| Some(m["path"].as_str()?.to_string())).collect();
    let left = [("motors not settled", open), ("motors not checked", unasked), ("the heat of motors", motors_warm(checks)), ("the pull on motors' shafts", pulled)];
    let mut left: Vec<String> = left.into_iter().filter(|(_, of)| !of.is_empty()).map(|(what, of)| format!("{what} ({})", few(of))).collect();
    left.extend(drives_open(checks));
    let held: Vec<String> = motors_held(checks).into_iter().map(|(path, _)| path).collect();
    let mut said = match summary["verdict"].as_str().unwrap_or_default() {
        "passed" if !left.is_empty() || !held.is_empty() => "passed what was asked".to_string(),
        verdict => verdict.replace('_', " "),
    };
    // The wiring search runs alongside clearance. A stopped stage can already have a counterexample.
    if summary["execution_status"] == "stopped" && summary["verdict"] == "failed" {
        let mut faults = checks["requirements"]["requirements"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["searched_for_faults"] == true && r["verdict"] == "no" && r["strength"] == "proven");
        if let Some(first) = faults.next() {
            let count = 1 + faults.count();
            let name = first["name"].as_str().unwrap_or_default();
            said += &format!(" on {count} wiring check{} before the proof stopped ({name})", if count == 1 { "" } else { "s" });
            if let Some(note) = first["notes"][0].as_str().filter(|s| s.len() <= 120) {
                said += &format!(" — {note}");
            }
            summary["next_action"] = json!("fix the reported wiring failures before retrying");
        }
    }
    if said.starts_with("passed") && !held.is_empty() {
        said += &format!(", motors held on an estimate ({})", few(held));
    }
    for (head, what) in [("OVERLAP", "overlap"), ("MISS", "a miss")] {
        let near: Vec<String> = passed_near(checks).into_iter().filter(|(_, note)| note.starts_with(head)).map(|(name, _)| name.to_string()).collect();
        if !near.is_empty() {
            said += &format!(", {what} found within the accuracy asked ({})", few(near));
        }
    }
    let substantial: Vec<_> = checks["load"]["motors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|motor| {
            let shaft = &motor["shaft_load"];
            if shaft["status"] != "estimated" || shaft["weight_only"] != true || shaft["peak_N"].as_f64()? <= shaft["limit_N"].as_f64()? / 4. {
                return None;
            }
            Some(motor["path"].as_str()?.to_string())
        })
        .collect();
    if !substantial.is_empty() {
        said += &format!(", attachments use over a quarter of the shaft load rating by estimate ({})", few(substantial));
    }
    summary["headline"] = json!(if left.is_empty() { said } else { format!("{said}; not looked at: {}", left.join(", ")) });
}

/// Whether a motor, its heat or its shaft is among what the proof did not look at or settle.
pub(super) fn motors_open(checks: &J) -> bool {
    let shaft = |m: &J| m["shaft_load"]["status"] == "unknown" && !quiet_shaft(&m["shaft_load"]);
    !motors_left(checks).is_empty() || !motors_warm(checks).is_empty() || checks["load"]["motors"].as_array().is_some_and(|m| m.iter().any(shaft))
}

/// How many screw leads and shaft couplings no record settled, counted in each assembly apart.
fn drives(checks: &J, of: &str) -> usize {
    checks["load"]["unstated"].as_array().into_iter().flatten().filter_map(|r| r[of].as_u64()).sum::<u64>() as usize
}

/// The screw leads the proof compared with nothing, and the shaft couplings whose fit it did not judge.
pub(super) fn drives_open(checks: &J) -> Vec<String> {
    let kinds = [("screw_motion", "the motion", "screw drive"), ("leads", "the lead", "screw drive"), ("couplings", "the fit", "shaft coupling")];
    let counted = kinds.map(|(of, what, part)| (drives(checks, of), what, part));
    counted.into_iter().filter(|(n, ..)| *n > 0).map(|(n, what, part)| format!("{what} of {n} {part}{}", if n == 1 { "" } else { "s" })).collect()
}

/// The questions a proof left open, each with the command to run or why none is named.
fn not_checked(a: &Args, checks: &J, target: Option<&str>) -> J {
    // Unlike proof, these commands inspect a single build. Never silently pick
    // its nominal dimensions or replace a selected assembly with the root.
    let single = ink::lang::command::param_args(a).is_ok_and(|p| p.ranges.is_empty());
    let follow_up = |ask: &str, template: &str| {
        // Keep a JSON handoff in JSON, even for tools that default to a text report.
        let study = template == "ink solve FILE";
        let selected = if study { None } else { target };
        let command = if study { template.to_owned() } else { template.replace("FILE", "--json FILE") };
        let why = if !single {
            "Choose one value for each ranged --param. This command cannot check a range."
        } else if study && (a.get("target").is_some() || checks["load"]["studies"] != 1) {
            "Select the relevant study with --study NAME, keeping the same --param overrides."
        } else if let Some(run) = super::scoped_command(a, &command, selected, false) {
            return json!({"ask": ask, "run": run});
        } else {
            "Quote the file and arguments safely. Keep the same target and --param overrides."
        };
        json!({"ask": ask, "why_not": format!("{template}: {why}")})
    };
    let screws = &checks["fasteners"];
    let joined = checks["bom"]["instances"].as_u64().is_none_or(|n| n > 1);
    let mut open = Vec::new();
    if let Some(why) = checks["load"]["spring_motion"].as_str() {
        open.push(json!({"ask":"Do the parts stay clear when the spring gives?", "why_not":why}));
    }
    if let Some(why) = checks["requirements"]["wiring_not_proven_safe"].as_str() {
        open.push(json!({"ask":"Is its wiring safe?", "why_not":why}));
    }
    for why in checks["requirements"]["wiring_unasked"].as_array().into_iter().flatten() {
        open.push(json!({"ask":"Is all said that its wiring goes by, does its stop stop it, and is its metal earthed?", "why_not":why}));
    }
    for why in checks["requirements"]["rail_travel_unchecked"].as_array().into_iter().flatten() {
        open.push(json!({"ask":"Do the carriages stay on their rails throughout the motion?", "why_not":why}));
    }
    for row in checks["requirements"]["requirements"].as_array().into_iter().flatten() {
        if let Some(name) = row["name"].as_str()
            && (name.ends_with("/on-rail") || name.ends_with("/along-rail"))
            && !matches!(row["verdict"].as_str(), Some("yes" | "no"))
        {
            let terms = &row["terms"];
            let sizes = match (terms["block-length"].as_f64(), terms["sealed-length"].as_f64()) {
                (Some(l), Some(s)) if s > l => format!(" (block {l} mm, with seals or end caps {s} mm)"),
                _ => String::new(),
            };
            open.push(json!({"ask":"Do the carriages stay on their rails throughout the motion?", "why_not":format!("{name}: travel was not settled{sizes}")}));
        }
    }
    let near = passed_near(checks);
    if let Some((name, note)) = near.first() {
        let more: Vec<&str> = near[1..].iter().map(|(name, _)| *name).collect();
        let more = if more.is_empty() { String::new() } else { format!(". Also {}: each says where in near_note", few(&more)) };
        open.push(json!({"ask":"Do its parts still fit where a requirement passed only by its accuracy?", "why_not":format!("{name}: {note}{more}")}));
    }
    if let Some(nuts) = checks["load"]["nuts_unasked"].as_array() {
        let names = nuts.iter().filter_map(J::as_str).collect::<Vec<_>>().join(", ");
        open.push(json!({"ask":"Do the nuts stay on the thread throughout the motion?",
            "why_not":format!("{names}: no screw paired with these nuts. Use (relate screw nut (lead-screw lead))")}));
    }
    for why in checks["load"]["wires_unasked"].as_array().into_iter().flatten() {
        open.push(json!({"ask":"Do its wires keep clear as the joints move?", "why_not":why}));
    }
    if let Some(why) = checks["requirements"]["wires_unheld_note"].as_str() {
        open.push(json!({"ask":"Are its wires held often enough?", "why_not":why}));
    }
    if let Some(why) = checks["requirements"]["wires_taut_note"].as_str() {
        open.push(json!({"ask":"Have its wires slack enough where joints move?", "why_not":why}));
    }
    for screws in fastener_rows(screws) {
        if let Some([first, rest @ ..]) = screws["by_estimate"].as_array().map(Vec::as_slice) {
            let more = if rest.is_empty() { String::new() } else { format!(" (+{} more: {})", rest.len(), screws["all"].as_str().unwrap_or_default()) };
            let ask = if on_estimate(screws, "fastener_stock_estimate") {
                "Do its threads hold in the stock you buy?"
            } else if first["code"] == "fastener_set_screw" {
                "Do its set screws hold what they lock?"
            } else {
                "Do its screws in plastic hold what they carry?"
            };
            open.push(json!({"ask":ask, "why_not":format!("{}{more}", first["detail"].as_str().unwrap_or_default())}));
        }
    }
    let retention = &checks["retention"];
    for why in retention["not_checked"].as_array().into_iter().flatten() {
        open.push(json!({"ask":"What holds the loaded parts?", "why_not":why}));
    }
    if joined && retention["checked"].is_null() {
        let mut question = follow_up("Can a loaded part slide out?", "ink verify retention FILE");
        if question["why_not"].is_null() {
            question["why_not"] = json!(retention["detail"].as_str().unwrap_or("Loaded retention was not checked"));
        }
        open.push(question);
    }
    for ((_, why), motors) in motors_unsaid(checks) {
        let is = if motors.len() == 1 { "is" } else { "are" };
        open.push(json!({"ask":"Can its motors drive this motion?", "why_not":format!("{} {is} not checked for speed and torque: {why}", motors.join(", "))}));
    }
    let held: Vec<String> = motors_held(checks).into_iter().map(|(path, spare)| format!("{path} ({spare})")).collect();
    if !held.is_empty() {
        open.push(json!({"ask":"Can its motors drive this motion?",
            "why_not":format!("Yes at peak load, on an estimate and not proven: {}. To keep it asked, (require NAME (within-ratings PATH)), or effort-limits in place of actuator on its joint", held.join(", "))}));
    }
    let warm = motors_warm(checks);
    if !warm.is_empty() {
        open.push(json!({"ask":"Do its motors stay cool?", "why_not":format!("Not judged for {}. {HEAT}", warm.join(", "))}));
    }
    for (n, parts, why) in unrated(checks) {
        let (carry, them) = if n == 1 { ("carries", "it") } else { ("carry", "them") };
        open.push(json!({"ask":"Are its loaded parts strong enough?", "why_not":format!("{parts} {carry} no rating, so nothing checks {them}: {why}")}));
    }
    for why in checks["requirements"]["ratings_not_checked"].as_array().into_iter().flatten() {
        open.push(json!({"ask":"Is the part within its rating?", "why_not":why}));
    }
    let left_out: Vec<String> = (checks["requirements"]["facts_left_out"].as_array().into_iter().flatten())
        .filter_map(|f| Some(format!("{}, with {} written on it", f["on"].as_str()?, f["facts"].as_str()?)))
        .collect();
    if !left_out.is_empty() {
        let more = if left_out.len() > 4 { format!("; and {} more", left_out.len() - 4) } else { String::new() };
        open.push(json!({"ask":"Are the parts it leaves out within their ratings?", "why_not":format!("Left out of the ratings asked, on purpose: {}{more}", left_out[..left_out.len().min(4)].join("; "))}));
    }
    let mut shafts: Vec<(&J, Vec<&str>)> = Vec::new();
    for motor in checks["load"]["motors"].as_array().into_iter().flatten() {
        let shaft = &motor["shaft_load"];
        if shaft["status"] == "unknown" {
            let path = motor["path"].as_str().unwrap_or_default();
            let why = &shaft["detail"];
            if let Some((_, paths)) = shafts.iter_mut().find(|(reason, _)| *reason == why) {
                paths.push(path);
            } else {
                shafts.push((why, vec![path]));
            }
        }
    }
    for (why, paths) in shafts {
        let ask = if let [path] = paths.as_slice() {
            format!("Can {path} carry the sideways pull on its shaft?")
        } else {
            format!("Can these motor shafts carry their sideways loads? ({})", paths.join(", "))
        };
        open.push(json!({"ask":ask, "why_not":why}));
    }
    for row in checks["load"]["unstated"].as_array().into_iter().flatten() {
        open.push(json!({"ask":row["ask"], "why_not":row["why_not"]}));
    }
    for left in checks["clearance"]["not_asked"].as_array().into_iter().flatten().filter(|l| l["pairs"] != 0 && l["claimed_by"].is_null()) {
        let (within, why) = (left["within"].as_str().unwrap_or_default(), left["why"].as_str().unwrap_or_default());
        open.push(
            json!({"ask":format!("Do the parts of {within} keep off each other?"), "why_not":format!("{} pairs in it are left out of what is proven clear: {why}", left["pairs"])}),
        );
    }
    for q in QUESTIONS.iter().skip(1).filter(|q| joined || !q.run.contains("draft-sequence")) {
        if q.run.contains("fastener-fit") {
            let left = screws["not_checked"].as_array().into_iter().flatten();
            open.extend(left.map(|what| json!({"ask":"Will its screws hold, and its bearings fit?", "why_not":what})));
            if screws["screws"].is_number() {
                continue;
            }
            if screws["reason"] == "no_checks_declared" {
                if joined {
                    open.push(json!({"ask":"How are the parts held together?",
                        "why_not":"Ink found no fastener it could measure. If screws hold these parts, declare their dimensions or use catalog screws."}));
                }
                continue;
            }
        }
        let unknown = checks["bom"]["unknown_process"].as_array().map_or(&[][..], Vec::as_slice);
        if q.run.contains("dfm") {
            open.extend(unknown.iter().map(|why| json!({"ask": q.ask, "why_not": why})));
        }
        let mut silent = J::Null;
        let mut run = match q.answer() {
            Ok(run) => Some(run),
            Err(why) => {
                open.push(json!({"ask":q.ask, "why_not":why}));
                continue;
            }
        };
        if q.run.contains("dfm") && checks["bom"]["made_by"].is_null() || q.run.contains("solve") && checks["load"]["studies"].is_null() {
            open.push(json!({"ask":q.ask, "why_not":"The proof stopped before it read this"}));
            continue;
        } else if q.run.contains("dfm") {
            // It asks each part by the process it states.
            if checks["bom"]["made_by"].as_array().is_none_or(Vec::is_empty) {
                run = None;
            }
            silent = checks["bom"]["no_process"].clone();
        } else if q.run.contains("solve") && checks["load"]["studies"] == 0 {
            run = None;
        }
        if let Some(template) = run {
            open.push(follow_up(q.ask, template));
        } else if unknown.is_empty() || !q.run.contains("dfm") {
            open.push(json!({"ask":q.ask, "why_not":q.without}));
            continue;
        }
        let silent: Vec<&str> = silent.as_array().into_iter().flatten().filter_map(J::as_str).collect();
        if !silent.is_empty() {
            let more = if silent.len() > 4 { format!(" and {} more", silent.len() - 4) } else { String::new() };
            let named = silent.iter().take(4).copied().collect::<Vec<_>>().join(", ");
            open.push(json!({"ask":q.ask, "why_not":format!("Not asked of {named}{more}: no process given, by (attr process ...)")}));
        }
    }
    J::Array(open)
}

const PILLARS: [&str; 5] = ["clearance", "contacts", "attachments", "manufacturing", "sourcing"];

pub(super) fn summarize(a: &Args, out: &J, summary: &mut J) {
    let edit = a.get("stage") == Some("edit");
    let checks = &out["checks"];
    let blocked = |name: &str| summary["blockers"].as_array().into_iter().flatten().filter(|b| b["check"] == name).min_by_key(|b| b["reason"] != "failed");
    let mut coverage = json!({});
    for pillar in PILLARS {
        let name = match pillar {
            "contacts" => "clearance",
            "manufacturing" => "dfm",
            _ => pillar,
        };
        let row = &checks[name];
        let reason = row["reason"].as_str();
        let (state, why) = match row["verdict"].as_str() {
            // A part nothing holds is no attachment, whether or not the probe ran.
            _ if pillar == "attachments" && checks["connectivity"]["verdict"] == "failed" => ("failed", "loose_parts"),
            Some("failed") => ("failed", reason.unwrap_or("check_failed")),
            Some("stopped") => ("incomplete", "stopped"),
            Some("unknown") => ("incomplete", reason.unwrap_or("unproved")),
            Some("passed") => {
                if let Some(b) = blocked(name) {
                    ("incomplete", b["reason"].as_str().unwrap_or("unproved"))
                } else if pillar == "contacts" {
                    ("passed", "contact_policy_applied")
                } else if pillar == "clearance" {
                    ("passed", if checks[name]["verification_scope"]["t_span"].is_array() { "motion_sweep" } else { "single_pose" })
                } else {
                    ("passed", reason.unwrap_or("checked"))
                }
            }
            _ if name == "clearance" && checks["bom"]["instances"].as_u64().is_some_and(|n| n < 2) => ("not_applicable", "no_pairs"),
            _ if reason == Some("no_checks_declared") => ("not_applicable", "no_checks_declared"),
            _ if reason.is_some() => ("not_run", reason.unwrap()),
            _ if name == "dfm" && out["press_brake"].is_object() => match blocked("press_brake") {
                Some(b) if b["reason"] == "failed" => ("failed", "press_brake"),
                Some(_) => ("incomplete", "press_brake"),
                None => ("passed", "press_brake"),
            },
            _ if blocked(name).is_some() => ("not_run", "not_reached"),
            _ if edit => ("not_run", "edit_stage"),
            _ => ("not_run", "not_requested"),
        };
        coverage[pillar] = json!({"state":state,"reason":why});
        if pillar == "manufacturing" && state == "not_run" && why == "no_native_sheet" {
            coverage[pillar]["hint"] = json!("Use (sheet-folded ...) or run ink verify dfm <file.ink> --process sheet-metal");
        }
    }
    let mut groups = Vec::new();
    for motor in checks["load"]["motors"].as_array().into_iter().flatten() {
        if quiet_shaft(&motor["shaft_load"]) {
            continue;
        }
        let state = match motor["shaft_load"]["status"].as_str() {
            Some("failed") => "failed",
            Some("unknown") => "NOT checked",
            Some("estimated") => "within limit by estimate",
            _ => continue,
        };
        groups.push(format!("{state}: shaft load ({})", motor["path"].as_str().unwrap_or_default()));
    }
    for warning in checks["retention"]["findings"].as_array().into_iter().flatten() {
        groups.push(format!("warning: retention ({})", warning["part"].as_str().unwrap_or_default()));
    }
    // A design can pass the collision check yet violate its own stated clearance.
    for check in ["requirements", "motors", "fasteners"] {
        if let Some(b) = blocked(check) {
            let state = if b["reason"] == "failed" { "failed" } else { "incomplete" };
            let name = b["subject"][0].as_str().map(|s| format!(" ({s})")).unwrap_or_default();
            groups.push(format!("{state}: {check}{name}"));
        }
    }
    let screws = &checks["fasteners"];
    let all = std::iter::once(screws).chain(screws["other_assemblies"].as_object().into_iter().flat_map(|others| others.values()));
    let threads: Vec<&str> = all.flat_map(|row| row["by_estimate"].as_array().into_iter().flatten()).filter_map(|f| f["part"].as_str()).collect();
    let guessed: Vec<&str> = summary["estimated_yes"].as_array().into_iter().flatten().filter_map(J::as_str).collect();
    let claims: Vec<&str> = guessed.iter().copied().filter(|name| !threads.contains(name)).collect();
    if !claims.is_empty() {
        groups.push(format!("on estimates, NOT proven: requirements ({})", claims.join(", ")));
    }
    if claims.len() < guessed.len() {
        let known = |code| fastener_rows(&checks["fasteners"]).any(|screws| on_estimate(screws, code));
        let what = if known("fastener_stock_estimate") || known("fastener_set_screw") { "thread strength" } else { "threads in plastic" };
        groups.push(format!("on estimates, NOT proven: {what} ({})", few(&threads)));
    }
    if checks["requirements"]["wiring_not_proven_safe"].is_string() {
        groups.push("searched for faults, NOT proven safe: wiring".into());
    }
    if let Some(ratings) = checks["requirements"]["ratings_not_checked"].as_array() {
        groups.push(format!("NOT checked: {} unreadable rating{}", ratings.len(), if ratings.len() == 1 { "" } else { "s" }));
    }
    if a.get("stage") == Some("proof") {
        let unstated = |of: &str| checks["load"]["unstated"].as_array().into_iter().flatten().filter_map(|r| r[of].as_u64()).max().unwrap_or(0) as usize;
        let motors: usize = motors_unsaid(checks).iter().map(|(_, m)| m.len()).sum();
        let held = [(motors_held(checks).len(), "motor")];
        let left = [
            (motors, "motor"),
            (unstated("joints"), "joint"),
            (unstated("ratings"), "rated part"),
            (drives(checks, "screw_motion"), "screw motion"),
            (drives(checks, "leads"), "screw lead"),
            (drives(checks, "couplings"), "coupling link"),
        ];
        for (of, how) in [(&held[..], "on estimates, NOT proven"), (&left[..], "NOT checked")] {
            let said: Vec<String> = of.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}{}", if *n == 1 { "" } else { "s" })).collect();
            if !said.is_empty() {
                groups.push(format!("{how}: {}", said.join(", ")));
            }
        }
    }
    for state in ["passed", "failed", "incomplete", "warning", "not_run", "not_applicable"] {
        let names: Vec<_> = PILLARS.into_iter().filter(|p| coverage[*p]["state"] == state).collect();
        if !names.is_empty() {
            groups.push(format!("{}: {}", state.replace('_', " "), names.join(", ")));
        }
    }
    if let Some(parts) = out["applied_scope"]["parts_with_estimates"].as_array() {
        let count = parts.len();
        let noun = if count == 1 { "part has" } else { "parts have" };
        groups.push(format!("at least {count} placed catalog {noun} estimates (see applied_scope.parts_with_estimates)"));
    }
    summary["coverage"] = coverage;
    summary["coverage_line"] = json!(groups.join(" | "));
    if a.get("stage") == Some("proof") {
        set_headline(summary, checks);
        summary["not_checked"] = not_checked(a, checks, out["applied_scope"]["target"].as_str().or_else(|| a.get("target")));
    }
}

#[test]
fn a_stopped_proof_leads_with_only_the_wiring_failures_already_found() {
    let args = Args::parse(&["check", "jig.ink", "--stage", "proof"].map(str::to_owned));
    let request = super::Request::new(&args);
    let pending = json!({"verdict":"stopped","requirements":[
        {"name":"loose","verdict":"no"},
        {"name":"signal","searched_for_faults":true,"verdict":"not settled"},
        {"name":"drop","searched_for_faults":true,"verdict":"yes","strength":"estimated"}
    ]});
    let mut out = json!({"ok":true,"stopped":true,"next_action":"retry","checks":{"clearance":{"verdict":"stopped"},"requirements":pending}});
    request.reconcile(&args, &mut out);
    assert_eq!(out["headline"], "failed");
    assert_eq!(out["next_action"], "retry");
    for name in ["root/feed", "root/return"] {
        out["checks"]["requirements"]["requirements"].as_array_mut().unwrap().push(json!({
            "name":name,"searched_for_faults":true,"verdict":"no","strength":"proven","notes":["over the limit"]
        }));
    }
    request.reconcile(&args, &mut out);
    assert_eq!(out["headline"], "failed on 2 wiring checks before the proof stopped (root/feed) — over the limit");
    assert!(out["next_action"].as_str().unwrap().contains("wiring"));
    assert_eq!(out["execution_status"], "stopped");
    assert_eq!(out["checks"]["requirements"]["verdict"], "stopped");
}

#[test]
fn a_single_build_follow_up_keeps_its_placement_and_refuses_a_range() {
    let ask = |value: &str| {
        let a = Args::parse(&["check", "jig.ink", "--stage", "proof", "--param", value].map(str::to_owned));
        let open = not_checked(&a, &json!({"bom":{"instances":2}}), Some("left"));
        open.as_array().unwrap().iter().find(|q| q["ask"] == "Can a loaded part slide out?").unwrap().clone()
    };
    assert_eq!(ask("width=2cm")["run"], "ink verify retention --json --target left jig.ink --param width=2cm");
    let range = ask("width=19mm:21mm");
    assert!(range["run"].is_null() && range["why_not"].as_str().unwrap().contains("range"));
}

#[test]
fn only_skipped_native_sheet_checks_suggest_dfm() {
    let args = Args::parse(&["check".into()]);
    let manufacturing = |verdict: &str, reason: &str| {
        let mut summary = json!({});
        let out = json!({"checks":{"dfm":{"verdict":verdict,"reason":reason}}});
        summarize(&args, &out, &mut summary);
        summary["coverage"]["manufacturing"].take()
    };
    let row = manufacturing("skipped", "no_native_sheet");
    assert_eq!(row["state"], "not_run");
    assert_eq!(row["reason"], "no_native_sheet");
    assert!(row["hint"].as_str().unwrap().contains("ink verify dfm <file.ink> --process sheet-metal"));
    assert_eq!(manufacturing("skipped", "not_installed"), json!({"state":"not_run","reason":"not_installed"}));
    for verdict in ["passed", "failed"] {
        assert_eq!(manufacturing(verdict, "checked"), json!({"state":verdict,"reason":"checked"}));
    }
}

#[test]
fn a_motor_is_left_until_its_torque_and_speed_are_answered() {
    let left = |requirements: J| {
        let motor = json!({"path":"m/rotor","on":["m/rotor"],"claim":"effort-limits:m/rotor","why":"no requirement asks it"});
        motors_left(&json!({"load":{"motors":[motor]},"motors":{"motors":[]},"requirements":requirements})).into_iter().map(|((_, why), _)| why).collect::<Vec<_>>().join("; ")
    };
    let rating = |verdict: &str, on: &[&str]| {
        let on: Vec<J> = on.iter().map(|name| json!({"name":name,"on":"m/rotor shaft"})).collect();
        json!({"verdict":"passed","counts":{},"requirements":[{"name":"ok","verdict":verdict,"rests_on":[{"name":"pull-out","on":"m/rotor","verdict":verdict,"rests_on":on}]}]})
    };
    assert_eq!(left(json!({"verdict":"skipped","counts":{}})), "no requirement asks it");
    // Out of time before it came to them, it does not know what is asked.
    assert!(left(json!({"verdict":"skipped"})).contains("stopped before"));
    assert_eq!(left(rating("yes", &["torque", "speed"])), "");
    assert_eq!(left(rating("no", &["torque", "speed"])), "");
    assert_eq!(left(rating("yes", &["torque"])), "no requirement asks it");
    assert!(left(rating("not settled", &["torque", "speed"])).contains("pull-out is asked of it and has no answer"));
    assert_eq!(left(json!({"verdict":"passed","counts":{},"requirements":[{"name":"effort-limits:m/rotor","verdict":"yes"}]})), "");
    // What the proof asked itself: both its speed and its torque, and an estimate is said to be one.
    let asked = |speed: &str, torque: &str, strength: &str, beside: J| {
        let motor = json!({"path":"m/rotor","on":["m/rotor"],"claim":"effort-limits:m/rotor","why":"no requirement asks it","beside":beside});
        let rows = json!([{"name":"motor-speed:m/rotor","verdict":speed},{"name":"effort-limits:m/rotor","verdict":torque,"strength":strength,"value":12.0}]);
        motor_left(&json!({"load":{"motors":[motor]},"motors":{"motors":rows},"requirements":{"verdict":"skipped","counts":{}}}), &motor)
            .map(|(brief, why)| if brief == HELD || brief == ASKED { brief } else { why })
    };
    assert_eq!(asked("yes", "yes", "proven", J::Null).as_deref(), Some(ASKED));
    assert_eq!(asked("yes", "yes", "estimated", J::Null).as_deref(), Some(HELD));
    assert_eq!((asked("no", "not settled", "", J::Null), asked("yes", "no", "estimated", J::Null)), (None, None));
    for (speed, torque) in [("not settled", "yes"), ("yes", "not settled"), ("yes", "stopped")] {
        assert!(asked(speed, torque, "estimated", J::Null).unwrap().contains("not settled"), "{speed} {torque}");
    }
    assert!(asked("yes", "yes", "estimated", json!("a slab is moved by no joint.")).unwrap().contains("a slab is moved by no joint"));
}
