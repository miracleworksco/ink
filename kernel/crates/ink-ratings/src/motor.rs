//! Ratings at distinct supply voltages. Keep each speed/torque pair together:
//! the maker's line is in speed, never between voltages.
use super::*;
use ink_claims::{Claims, Tool, resting, same};
use ink_formula::Formulas;
use ink_lang::motor::Tolerance;
use std::collections::{BTreeMap, BTreeSet, HashMap};

// Supply volts, limit in kernel units, and (for a line or current cap)
// the free speed or stall current at that same voltage.
type Point = (f64, Option<f64>, Option<f64>);

pub struct Limits {
    pub tables: Formulas,
    pub engagement: HashMap<About, String>,
    motors: Vec<Limit>,
    pub supplies: BTreeMap<String, (f64, f64)>,
    pub operating_ranges: BTreeMap<String, (f64, f64)>,
}

impl Limits {
    pub(super) fn new(tables: Vec<Formula>, motors: Vec<Limit>, engagement: HashMap<About, String>) -> Self {
        Self { tables: Formulas(tables), motors, engagement, supplies: BTreeMap::new(), operating_ranges: BTreeMap::new() }
    }

    pub fn motor_roots(&self) -> BTreeSet<String> {
        self.motors.iter().filter(|m| !m.single).filter_map(|m| Some(m.part.split('/').next()?.to_owned())).collect()
    }
    fn supply(&self, m: &Limit) -> Option<(f64, f64)> {
        Self::lookup(&self.supplies, m)
    }

    fn allowed(&self, m: &Limit) -> Option<(f64, f64)> {
        m.allowed.or_else(|| Self::lookup(&self.operating_ranges, m))
    }

    fn lookup(map: &BTreeMap<String, (f64, f64)>, m: &Limit) -> Option<(f64, f64)> {
        // A drive carries its electrical terminals on the stationary case.
        map.get(&m.part)
            .or_else(|| {
                let (parent, body) = m.part.rsplit_once('/')?;
                if body == "rotor"
                    && let Some(drive) = parent.strip_suffix("/spin")
                {
                    return map.get(&format!("{drive}/stator"));
                }
                if !matches!(body, "rotor" | "output") {
                    return None;
                }
                map.get(&format!("{parent}/case"))
            })
            .copied()
    }

    fn rows<'a>(&self, m: &'a Limit) -> &'a [Point] {
        let (a, b) = self.supply(m).or_else(|| self.allowed(m)).unwrap_or((0., f64::INFINITY));
        // Find the bracketing voltages first, then include *every* reading
        // at either voltage. Repeated readings can disagree.
        let lo = m.points.iter().rev().find(|p| p.0 <= a || same(p.0, a)).unwrap_or(&m.points[0]).0;
        let hi = m.points.iter().find(|p| p.0 >= b || same(p.0, b)).map_or(f64::INFINITY, |p| p.0);
        let start = m.points.partition_point(|p| p.0 < lo && !same(p.0, lo));
        let end = m.points.partition_point(|p| p.0 <= hi || same(p.0, hi));
        &m.points[start..end]
    }

    /// At the tightest point on each joint's line. This is not necessarily
    /// the largest torque during the motion.
    pub fn motor_notes<'a>(&self, ratings: impl Iterator<Item = &'a Fact>) -> Vec<String> {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        let mut notes = BTreeSet::new();
        for fact in ratings {
            let Some(m) = self.motors.iter().find(|m| !m.single && fact.used.contains(&m.about)) else { continue };
            if !fact.open() {
                if fact.held == Some(Verdict::Yes)
                    && self.supply(m).is_none()
                    && let Some((a, b)) = self.allowed(m)
                    && a < b
                {
                    notes.insert(format!("{} meets the {} check at any supply the maker allows, {a} to {b} V.", m.model, fact.about.what));
                }
                continue;
            }
            if fact.held != Some(Verdict::NotSettled(ink_claims::Unsettled::NoWorkingLimit)) {
                let max = m.points.last().expect("has voltage points").0;
                let model = &m.model;
                if let Some((_, v)) = self.supply(m)
                    && v > max
                    && !same(v, max)
                {
                    notes.insert(format!("{model} has no rating above {max} V. Check the {v} V supply."));
                } else if let Some((v, _)) = self.supply(m)
                    && v < m.points[0].0
                    && !same(v, m.points[0].0)
                {
                    notes.insert(format!("{model} has no rating at {v} V. Its lowest stated point is {} V.", m.points[0].0));
                } else if let Some((v, _, _)) = self.rows(m).iter().find(|p| p.1.is_none()) {
                    let what = if m.unit == "N*mm" { "torque" } else { "speed" };
                    notes.insert(format!("{model} has no {what} stated at {v} V."));
                } else {
                    let points = self.rows(m).iter().map(|p| format!("{} V", p.0)).collect::<Vec<_>>().join(", ");
                    if self.supply(m).is_none() {
                        notes.insert(format!("{model} supply voltage unknown. Check the supply against the stated points at {points}."));
                    } else if self.rows(m).len() > 1 {
                        notes.insert(format!("{model} needs a rating at the actual supply voltage. The stated points are {points}."));
                    }
                }
                continue;
            }
            if !matches!(m.kind, Kind::Line(_)) {
                continue;
            }
            let Some((_, demand)) = fact.terms.first() else { continue };
            let Some((v, Some(stall), _)) = self.rows(m).first() else { continue };
            let nm = (demand.abs()).round() / 1000.;
            let percent = (1000. * demand.abs() / stall).round() / 10.;
            groups.entry((&m.model, format!("{v} V"))).or_default().push(format!("{} {nm} N·m ({percent}% of stall)", m.part));
        }
        notes
            .into_iter()
            .chain(groups.into_iter().map(|((model, v), loads)| {
                format!(
                    "{model} stays within the {v} speed–torque line. At the tightest point for each joint, {}. The maker gives no continuous torque, so heating is unresolved.",
                    loads.join(", ")
                )
            }))
            .collect()
    }
}

pub(super) struct Limit {
    pub about: About,
    part: String,
    model: String,
    points: Vec<Point>,
    single: bool,
    typical: bool,
    minimum: bool,
    maximum: bool,
    notes: Vec<String>,
    kind: Kind,
    source: String,
    unit: &'static str,
    allowed: Option<(f64, f64)>,
}

enum Kind {
    Number,
    Line(About),
    Current(About, f64),
    GuardedSpeed(About),
}

fn field(path: &Json) -> Option<&str> {
    let keys = path["record"].as_array()?;
    (keys.first()? == "motor").then_some(keys.last()?.as_str()?)
}

/// What a rating's limit is among its maker's torque figures, and the demand it checks.
pub(super) enum Torque {
    /// Stall torque, or the line from it to free speed: what the motor cannot exceed, and nothing of what it can hold
    /// without overheating.
    Stall(About),
    /// A torque its maker says it can keep up.
    Sustained(About),
}

pub(super) fn torque(form: &Json, part: &str) -> Option<Torque> {
    let [.., demand, limit] = form.as_array()?.as_slice() else { return None };
    let demand = about(demand["read"].as_str()?, &demand["on"].as_str().map_or(part.to_owned(), |frame| format!("{part} {frame}")));
    let figure = |path: &Json| path["record"].as_array().and_then(|keys| keys.last()?.as_str().map(str::to_owned)).unwrap_or_default();
    let stalls = |y: &Json| figure(y).starts_with("stall-torque");
    // The limit says it, whatever the part calls the demand.
    if stalls(&limit["number"]) || limit["table"]["points"].as_array().is_some_and(|points| points.iter().any(|p| stalls(&p[1]))) {
        return Some(Torque::Stall(demand));
    }
    let named = figure(&limit["number"]);
    ["rated-torque", "continuous-torque"].iter().any(|k| named.starts_with(k)).then_some(Torque::Sustained(demand))
}

/// Whether a check of `kept_up` against a sustained torque covers `asked`: the same demand, or its RMS over the motion.
pub(super) fn covers(kept_up: &About, asked: &About) -> bool {
    kept_up.on == asked.on && (kept_up.what == asked.what || kept_up.what == "rms-torque" && asked.what == "torque")
}

pub(super) fn limit(rule: &mut Rule, spec: &Json, form: &Json) -> Option<Limit> {
    let motor = &spec["motor"];
    let mut rows: Vec<_> = std::iter::once(motor).chain(motor["points"].as_array().into_iter().flatten()).filter_map(|p| Some((p["voltage-V"].as_f64()?, p))).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let single = same(rows.first()?.0, rows.last()?.0);
    let Says::Ordered(terms) = &mut rule.says else { return None };
    let [_, last] = terms.as_mut_slice() else { return None };
    let part = &rule.about.on;
    let term = &form[1];
    let table = &term["table"];
    let (kind, key, other) = match last {
        Term::Number(..) => match field(&term["number"])? {
            key @ ("free-speed-rpm" | "rated-speed-rpm" | "rated-torque-Nm" | "peak-torque-Nm" | "stall-torque-Nm") => (Kind::Number, key, None),
            _ => return None,
        },
        Term::Read(_) if table["line"] == true && field(&table["points"][0][1]) == Some("stall-torque-Nm") && field(&table["points"][1][0]) == Some("free-speed-rpm") => {
            let at = &term["at"];
            let on = at["on"].as_str().map_or(part.clone(), |frame| format!("{part} {frame}"));
            (Kind::Line(about(at["read"].as_str()?, &on)), "stall-torque-Nm", Some("free-speed-rpm"))
        }
        Term::Size(a) | Term::Read(a) if a.what == "current-limited-torque" => {
            let ratio = base(motor["stall-torque-Nm"].as_f64()?, "N*m").ok()?.0 / motor["stall-current-A"].as_f64()?;
            (Kind::Current(a.clone(), ratio), "stall-torque-Nm", Some("stall-current-A"))
        }
        Term::Size(a) | Term::Read(a) if a.what == "permitted-speed" && motor.get("rated-speed-rpm").is_some() => (Kind::GuardedSpeed(a.clone()), "rated-speed-rpm", None),
        _ => return None,
    };
    let read = |p: &Json, k: &str| {
        let unit = if k.ends_with("rpm") {
            "rpm"
        } else if k.ends_with("Nm") {
            "N*m"
        } else {
            "A"
        };
        Some(base(p[k].as_f64()?, unit).ok()?.0)
    };
    // A speed–torque line has the least torque at the slow end of the
    // speed spread. A fixed current cap gives least torque at the high
    // end of the stall-current spread. Keep both edges at the same volts.
    let mut notes = Vec::new();
    let (mut typical, mut minimum, mut maximum) = (false, false, false);
    let mut edges = |p: &Json, k: &str| {
        let n = read(p, k);
        if let (Some(value), Some(t)) = (n, Tolerance::read(p, k)) {
            match t {
                Tolerance::Minimum if k == "stall-current-A" => maximum = true,
                Tolerance::Maximum if k == "stall-current-A" => minimum = true,
                Tolerance::Minimum => minimum = true,
                Tolerance::Maximum => maximum = true,
                Tolerance::Typical => typical = true,
                _ => {}
            }
            let unit = if k.ends_with("rpm") {
                "rpm"
            } else if k.ends_with("Nm") {
                "N·m"
            } else {
                "A"
            };
            notes.push(t.describe(p[k].as_f64().unwrap(), unit));
            let (lo, hi) = t.edges(value);
            return (Some(lo), Some(hi));
        }
        (n, n)
    };
    let mut points = Vec::new();
    for (v, row) in rows {
        let (lo, hi) = edges(row, key);
        let (mut a, mut b) = other.map(|k| edges(row, k)).unwrap_or_default();
        if matches!(kind, Kind::Current(..)) {
            std::mem::swap(&mut a, &mut b);
        }
        points.push((v, lo, a));
        if lo != hi || a != b {
            points.push((v, hi, b));
        }
    }
    if single && notes.is_empty() {
        return None;
    }
    let name = about(&format!("{} at supply", rule.about.what), part);
    *last = Term::Read(name.clone());
    let model = spec["mpn"].as_str().unwrap_or_else(|| rule.from.split(" motor ").next().unwrap_or_default()).to_owned();
    if !single {
        rule.from = format!("{model} motor {key} by supply voltage");
    }
    if typical {
        let figure = match kind {
            Kind::Line(_) => "stall torque and free speed",
            Kind::Current(..) => "stall torque and stall current at the drive’s current cap",
            _ => key.rsplit_once('-').map_or(key, |(name, _)| name),
        }
        .replace('-', " ");
        let at = if single { format!(" at {} V", points[0].0) } else { String::new() };
        rule.from = format!("from the {model}’s {figure}{at}, using typical figures from its maker");
    }
    let unit = if key.ends_with("rpm") { "deg/s" } else { "N*mm" };
    let operating = &spec["electrical"]["operating-voltage-V"];
    let allowed = operating["min"]
        .as_f64()
        .zip(operating["max"].as_f64())
        .or_else(|| spec["ratings"]["voltage-min"].as_f64().zip(spec["ratings"]["voltage-max"].as_f64()))
        .filter(|(a, b)| a <= b);
    Some(Limit { model, about: name, part: part.clone(), points, single, typical, minimum, maximum, notes, kind, source: rule.from.clone(), unit, allowed })
}

impl Tool for Limits {
    fn ask(&self, about: &About, claims: &mut Claims) -> Option<Fact> {
        let Some(m) = self.motors.iter().find(|m| &m.about == about) else { return self.tables.ask(about, claims) };
        let supply = if m.single { Some((m.points[0].0, m.points[0].0)) } else { self.supply(m) };
        let input = match &m.kind {
            Kind::Line(a) | Kind::GuardedSpeed(a) | Kind::Current(a, _) => Some(claims.answer(a)),
            Kind::Number => None,
        };
        let mut fact = resting(about, &m.source, input.iter());
        fact.notes.extend(m.notes.iter().cloned());
        if m.typical {
            fact.strength = Some(ink_claims::Strength::Estimated);
        }
        let volts = supply.map_or_else(|| "unknown supply".into(), |(a, b)| if same(a, b) { format!("{a} V") } else { format!("{a}–{b} V") });
        let max = m.points.last()?.0;
        fact.held = Some(Verdict::NotAvailable(Unavailable::Outside));
        if supply.is_some_and(|(_, b)| b > max && !same(b, max)) {
            fact.notes.push(format!("{volts} exceeds the highest stated supply of {max} V. Check the supply voltage."));
            return Some(fact);
        }
        let rows = self.rows(m);
        if !m.single {
            fact.from.push_str(&format!(" ({volts})"));
            fact.notes.push(format!("{} at {}. Stated points: {}.", m.source, volts, rows.iter().map(|p| format!("{} V", p.0)).collect::<Vec<_>>().join(", ")));
        }
        fact.unit = m.unit.into();
        let value = |(_, y, x): &Point| {
            let y = (*y)?;
            if matches!(m.kind, Kind::Number) {
                return Some((y, y));
            }
            let input = input.as_ref()?;
            let (a, b) = input.range()?;
            match m.kind {
                Kind::Line(_) if input.unit == "deg/s" => {
                    let free = (*x)?;
                    let low = if a <= 0. && b >= 0. { 0. } else { a.abs().min(b.abs()) };
                    let line = |s: f64| y * (1. - s / free).max(0.);
                    Some((line(a.abs().max(b.abs())), line(low)))
                }
                Kind::Current(_, ratio) if input.unit == "N*mm" => {
                    let amps = (*x)?;
                    let cap = |t: f64| (t / ratio / amps).min(1.) * y;
                    Some((cap(a), cap(b)))
                }
                Kind::GuardedSpeed(_) if input.unit == "deg/s" => Some((y, y)),
                _ => None,
            }
        };
        // A missing torque at low volts can still be rejected by the next
        // higher torque ceiling. No such inference is safe for a current cap.
        let ceiling = |volts: f64| {
            if m.unit != "N*mm" || matches!(m.kind, Kind::Current(..)) {
                return None;
            }
            let next = m.points.iter().find(|p| p.0 >= volts && p.1.is_some())?.0;
            let upper = m.points.iter().filter(|p| same(p.0, next)).filter_map(|p| p.1).reduce(f64::max)?;
            Some((next, upper))
        };
        // A supply below the first point has a ceiling but no positive
        // lower bound. Without wiring, a yes must cover the maker's whole range.
        let range = supply.or_else(|| self.allowed(m));
        let below = range.is_none_or(|(v, _)| v < m.points[0].0 && !same(v, m.points[0].0));
        let mut low = if below { 0. } else { f64::INFINITY };
        let mut high = 0_f64;
        for row in rows {
            if let Some((a, b)) = value(row) {
                low = low.min(a);
                high = high.max(b);
            } else {
                let what = if m.unit == "N*mm" { "torque" } else { "speed" };
                if row.1.is_none() {
                    fact.notes.push(format!("No {what} stated at {} V.", row.0));
                } else {
                    fact.notes.push(format!("Cannot work out {what} at {} V from the available inputs.", row.0));
                }
                low = 0.;
                if let Some((v, t)) = ceiling(row.0) {
                    high = high.max(t);
                    fact.notes.push(format!("The {v} V torque is only an upper bound."));
                } else if same(row.0, rows.last()?.0) {
                    return Some(fact);
                }
            }
        }
        if range.is_none() {
            fact.notes.push("State the supply voltage. No operating range is given.".into());
            return Some(fact);
        }
        if supply.is_none() && range.is_some_and(|(_, v)| v > max && !same(v, max)) {
            fact.notes.push(format!("The motor allows more than {max} V. State the supply voltage to reject a load."));
            high = f64::INFINITY;
        }
        if m.minimum {
            high = f64::INFINITY;
        }
        if m.maximum {
            low = 0.;
        }
        fact.held = None;
        fact.value = Some(low);
        if !same(low, high) {
            fact.band = Some((low, high));
        }
        Some(fact)
    }
}
