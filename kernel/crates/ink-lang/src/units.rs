use ink_core::save::{Loader, Save, Saver};

/// A quantity's powers of the base quantities: mass, length, time, temperature, angle, current.
pub type Dimension = [i32; 6];

const ANGLE: usize = 4;

/// `d` with its angle set aside: what is left says which quantity it is, the angle how to read it.
pub(crate) fn but_angle(mut d: Dimension) -> Dimension {
    d[ANGLE] = 0;
    d
}

macro_rules! quantities {
    ($($(#[$doc:meta])* $q:ident => ($name:literal, $unit:literal, $dim:expr, $scale:expr),)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Quantity {
            $($(#[$doc])* $q,)*
            Other,
        }

        impl Quantity {
            pub fn name(self) -> &'static str {
                match self {
                    $($q => $name,)*
                    Other => "a quantity the language has no unit for",
                }
            }

            pub fn unit(self) -> &'static str {
                match self {
                    $($q => $unit,)*
                    Other => "?",
                }
            }
        }

        /// `q`'s powers, and its unit in SI as a power of ten: a whole number, so that no rounding enters a conversion.
        pub fn dimension(q: Quantity) -> (Dimension, i32) {
            match q {
                $($q => ($dim, $scale),)*
                Other => (Dimension::default(), 0),
            }
        }

        const QUANTITIES: &[Quantity] = &[$($q),*];
    };
}

quantities! {
    Length => ("a length", "mm", [0, 1, 0, 0, 0, 0], -3),
    Area => ("an area", "mm2", [0, 2, 0, 0, 0, 0], -6),
    Volume => ("a volume", "mm3", [0, 3, 0, 0, 0, 0], -9),
    Mass => ("a mass", "g", [1, 0, 0, 0, 0, 0], -3),
    Density => ("a density", "g/mm3", [1, -3, 0, 0, 0, 0], 6),
    Force => ("a force", "N", [1, 1, -2, 0, 0, 0], 0),
    Pressure => ("a pressure or stress", "MPa", [1, -1, -2, 0, 0, 0], 6),
    Torque => ("a torque", "N*mm", [1, 2, -2, 0, 0, 0], -3),
    Temperature => ("a temperature", "degC", [0, 0, 0, 1, 0, 0], 0),
    Time => ("a time", "s", [0, 0, 1, 0, 0, 0], 0),
    Frequency => ("a frequency", "Hz", [0, 0, -1, 0, 0, 0], 0),
    Power => ("a power", "W", [1, 2, -3, 0, 0, 0], 0),
    Speed => ("a speed", "mm/s", [0, 1, -1, 0, 0, 0], -3),
    Angle => ("an angle", "deg", [0, 0, 0, 0, 1, 0], 0),
    AngularSpeed => ("a turning rate", "deg/s", [0, 0, -1, 0, 1, 0], 0),
    AngularAcceleration => ("a turning acceleration", "deg/s2", [0, 0, -2, 0, 1, 0], 0),
    Acceleration => ("an acceleration", "m/s2", [0, 1, -2, 0, 0, 0], 0),
    FlowRate => ("a flow rate", "mm3/s", [0, 3, -1, 0, 0, 0], -9),
    Viscosity => ("a viscosity", "Pa*s", [1, -1, -1, 0, 0, 0], 0),
    Conductivity => ("a thermal conductivity", "W/m/K", [1, 1, -3, -1, 0, 0], 0),
    Capacity => ("a specific heat", "J/kg/K", [0, 2, -2, -1, 0, 0], 0),
    FilmCoefficient => ("a convection coefficient", "W/m2/K", [1, 0, -3, -1, 0, 0], 0),
    HeatFlux => ("a heat flux", "W/mm2", [1, 0, -3, 0, 0, 0], 6),
    Stiffness => ("a stiffness", "N/mm", [1, 0, -2, 0, 0, 0], 3),
    Inertia => ("a moment of inertia", "g*mm2", [1, 2, 0, 0, 0, 0], -9),
    Current => ("a current", "A", [0, 0, 0, 0, 0, 1], 0),
    Voltage => ("a voltage", "V", [1, 2, -3, 0, 0, -1], 0),
    Resistance => ("a resistance", "ohm", [1, 2, -3, 0, 0, -2], 0),
    Charge => ("a charge", "C", [0, 0, 1, 0, 0, 1], 0),
    Capacitance => ("a capacitance", "F", [-1, -2, 4, 0, 0, 2], 0),
    Inductance => ("an inductance", "H", [1, 2, -2, 0, 0, -2], 0),
}

use Quantity::*;

pub fn quantity_of(dim: Dimension) -> Option<Quantity> {
    QUANTITIES.iter().copied().find(|q| dimension(*q).0 == dim)
}

impl Save for Quantity {
    fn save(&self, w: &mut Saver) {
        QUANTITIES.iter().position(|q| q == self).save(w);
    }
    fn load(r: &mut Loader) -> Option<Quantity> {
        Option::<usize>::load(r)?.map_or(Some(Other), |i| QUANTITIES.get(i).copied())
    }
}

impl Quantity {
    pub fn say(self, e: &str) -> String {
        match self {
            Temperature => format!("(+ 0degC {e})"),
            q => format!("(* 1{} {e})", q.unit()),
        }
    }

    pub fn unsay(self, x: &str) -> String {
        match self {
            Temperature => format!("(/ (- {x} 0degC) (- 1degC 0degC))"),
            q => format!("(/ {x} 1{})", q.unit()),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Scale {
    Pow10(i32),
    Factor(f64),
    Offset { zero: f64, factor: f64 },
}

impl Unit {
    pub fn steps_as_kelvins(&self) -> bool {
        matches!(self.scale, Scale::Pow10(0) | Scale::Factor(1.0) | Scale::Offset { factor: 1.0, .. })
    }
}

pub static OTHER: Unit = Unit { name: "?", quantity: Quantity::Other, scale: Scale::Factor(1.0) };

pub static DIFFERENCE: Unit = Unit { name: "K", quantity: Quantity::Temperature, scale: Scale::Factor(1.0) };

#[derive(Debug)]
pub struct Unit {
    pub name: &'static str,
    pub quantity: Quantity,
    pub scale: Scale,
}

const fn u(name: &'static str, quantity: Quantity, scale: Scale) -> Unit {
    Unit { name, quantity, scale }
}
const fn p(name: &'static str, quantity: Quantity, k: i32) -> Unit {
    u(name, quantity, Scale::Pow10(k))
}
const fn f(name: &'static str, quantity: Quantity, k: f64) -> Unit {
    u(name, quantity, Scale::Factor(k))
}

// International inch, avoirdupois pound, pound-force at standard gravity (9.80665 m/s^2), International Table BTU.
const IN: f64 = 25.4;
const FT: f64 = 304.8;
const LB: f64 = 453.59237;
const LBF: f64 = 4.4482216152605;
const BTU: f64 = 1055.05585262;
const F_PER_K: f64 = 1.8;

pub const UNITS: &[Unit] = &[
    p("mm", Length, 0),
    p("cm", Length, 1),
    p("m", Length, 3),
    p("um", Length, -3),
    f("in", Length, IN),
    f("ft", Length, FT),
    f("thou", Length, IN / 1000.0),
    f("mil", Length, IN / 1000.0),
    p("mm2", Area, 0),
    p("cm2", Area, 2),
    p("m2", Area, 6),
    f("in2", Area, IN * IN),
    f("ft2", Area, FT * FT),
    p("mm3", Volume, 0),
    p("cm3", Volume, 3),
    p("m3", Volume, 9),
    p("mL", Volume, 3),
    p("L", Volume, 6),
    f("in3", Volume, IN * IN * IN),
    f("ft3", Volume, FT * FT * FT),
    p("g", Mass, 0),
    p("mg", Mass, -3),
    p("kg", Mass, 3),
    f("lb", Mass, LB),
    f("oz", Mass, LB / 16.0),
    p("g/mm3", Density, 0),
    p("g/cm3", Density, -3),
    p("kg/m3", Density, -6),
    f("lb/in3", Density, LB / (IN * IN * IN)),
    f("lb/ft3", Density, LB / (FT * FT * FT)),
    p("N", Force, 0),
    p("kN", Force, 3),
    f("lbf", Force, LBF),
    p("MPa", Pressure, 0),
    p("Pa", Pressure, -6),
    p("kPa", Pressure, -3),
    p("GPa", Pressure, 3),
    p("bar", Pressure, -1),
    f("psi", Pressure, LBF / (IN * IN)),
    f("ksi", Pressure, 1e3 * LBF / (IN * IN)),
    f("Msi", Pressure, 1e6 * LBF / (IN * IN)),
    p("N*mm", Torque, 0),
    p("N*m", Torque, 3),
    f("lbf*in", Torque, LBF * IN),
    f("lbf*ft", Torque, LBF * FT),
    f("in*lbf", Torque, LBF * IN),
    f("ft*lbf", Torque, LBF * FT),
    // An energy is a force times a length too: one dimension, so one quantity.
    p("J", Torque, 3),
    p("kJ", Torque, 6),
    f("Wh", Torque, 3.6e6),
    f("mWh", Torque, 3.6e3),
    f("kWh", Torque, 3.6e9),
    p("degC", Temperature, 0),
    u("degF", Temperature, Scale::Offset { zero: 32.0, factor: 1.0 / F_PER_K }),
    u("K", Temperature, Scale::Offset { zero: 273.15, factor: 1.0 }),
    p("s", Time, 0),
    p("ms", Time, -3),
    f("min", Time, 60.0),
    f("h", Time, 3600.0),
    p("Hz", Frequency, 0),
    p("kHz", Frequency, 3),
    p("W", Power, 0),
    p("mW", Power, -3),
    p("kW", Power, 3),
    f("hp", Power, 745.699_871_582_270_2),
    f("BTU/h", Power, BTU / 3600.0),
    p("mm/s", Speed, 0),
    p("m/s", Speed, 3),
    f("in/s", Speed, IN),
    f("ft/s", Speed, FT),
    f("ft/min", Speed, FT / 60.0),
    p("deg", Angle, 0),
    f("rad", Angle, 180.0 / std::f64::consts::PI),
    p("deg/s", AngularSpeed, 0),
    f("rpm", AngularSpeed, 6.0),
    f("rad/s", AngularSpeed, 180.0 / std::f64::consts::PI),
    p("deg/s2", AngularAcceleration, 0),
    f("rad/s2", AngularAcceleration, 180.0 / std::f64::consts::PI),
    p("m/s2", Acceleration, 0),
    p("mm/s2", Acceleration, -3),
    f("ft/s2", Acceleration, FT / 1000.0),
    f("in/s2", Acceleration, IN / 1000.0),
    p("mm3/s", FlowRate, 0),
    p("mL/s", FlowRate, 3),
    f("mL/min", FlowRate, 1e3 / 60.0),
    p("L/s", FlowRate, 6),
    f("L/min", FlowRate, 1e6 / 60.0),
    f("in3/s", FlowRate, IN * IN * IN),
    // US gallon: 231 in^3.
    f("gpm", FlowRate, 231.0 * IN * IN * IN / 60.0),
    f("cfm", FlowRate, FT * FT * FT / 60.0),
    p("Pa*s", Viscosity, 0),
    p("mPa*s", Viscosity, -3),
    p("cP", Viscosity, -3),
    p("W/m/K", Conductivity, 0),
    f("BTU/h/ft/degF", Conductivity, BTU / 3600.0 / (FT / 1000.0) * F_PER_K),
    p("J/kg/K", Capacity, 0),
    f("BTU/lb/degF", Capacity, BTU / (LB / 1000.0) * F_PER_K),
    p("W/m2/K", FilmCoefficient, 0),
    f("BTU/h/ft2/degF", FilmCoefficient, BTU / 3600.0 / (FT / 1000.0 * FT / 1000.0) * F_PER_K),
    p("W/mm2", HeatFlux, 0),
    f("W/in2", HeatFlux, 1.0 / (IN * IN)),
    p("N/mm", Stiffness, 0),
    f("lbf/in", Stiffness, LBF / IN),
    p("g*mm2", Inertia, 0),
    p("kg*m2", Inertia, 9),
    f("lb*in2", Inertia, LB * IN * IN),
    p("A", Current, 0),
    p("mA", Current, -3),
    p("uA", Current, -6),
    p("kA", Current, 3),
    p("V", Voltage, 0),
    p("mV", Voltage, -3),
    p("uV", Voltage, -6),
    p("kV", Voltage, 3),
    p("ohm", Resistance, 0),
    p("mohm", Resistance, -3),
    p("kohm", Resistance, 3),
    p("Mohm", Resistance, 6),
    p("C", Charge, 0),
    f("Ah", Charge, 3600.0),
    f("mAh", Charge, 3.6),
    p("F", Capacitance, 0),
    p("mF", Capacitance, -3),
    p("uF", Capacitance, -6),
    p("nF", Capacitance, -9),
    p("pF", Capacitance, -12),
    p("H", Inductance, 0),
    p("mH", Inductance, -3),
    p("uH", Inductance, -6),
    p("nH", Inductance, -9),
];

pub fn unit(name: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.name == name)
}

/// The two no name gives are told by where they stand (`Said::is_point`).
impl Save for &'static Unit {
    fn save(&self, w: &mut Saver) {
        match [&OTHER, &DIFFERENCE].iter().position(|u| std::ptr::eq(*u, *self)) {
            Some(i) => i.save(w),
            None => match UNITS.iter().position(|u| u.name == self.name) {
                Some(i) => (i + 2).save(w),
                None => w.refuse("a unit of no name"),
            },
        }
    }
    fn load(r: &mut Loader) -> Option<&'static Unit> {
        match usize::load(r)? {
            0 => Some(&OTHER),
            1 => Some(&DIFFERENCE),
            i => UNITS.get(i - 2),
        }
    }
}

/// SI's prefixes, each with its power of ten.
const PREFIXES: &[(char, i32)] =
    &[('a', -18), ('f', -15), ('p', -12), ('n', -9), ('u', -6), ('µ', -6), ('μ', -6), ('m', -3), ('c', -2), ('d', -1), ('k', 3), ('M', 6), ('G', 9), ('T', 12), ('P', 15)];

/// `name` as an SI prefix on a unit that has none, and the power of ten it says: `MA` is 6 and `A`, `mm2` -6 and `m2`.
pub(crate) fn prefixed(name: &str) -> Option<(i32, &'static Unit)> {
    let prefix = name.chars().next()?;
    let rest = &name[prefix.len_utf8()..];
    let (of, whole) = (unit(rest)?, unit(name));
    if prefixed(rest).is_some() || whole.is_some_and(|u| u.quantity != of.quantity) {
        return None;
    }
    let first = rest.split(['*', '/']).next()?;
    let power = first.chars().next_back().and_then(|c| c.to_digit(10)).unwrap_or(1) as i32;
    PREFIXES.iter().find(|p| p.0 == prefix).map(|p| (p.1 * power, of))
}

/// Whether `name`, taken for a slip of `meant`, would turn a large prefix into a small one: `MAH` is not `mAh`.
pub(crate) fn shrinks(name: &str, meant: &str) -> bool {
    let of = |s: &str| PREFIXES.iter().find(|p| s.starts_with(p.0)).map_or(0, |p| p.1);
    prefixed(meant).is_some() && of(name) > 3 && of(meant) < 0
}

pub fn names() -> impl Iterator<Item = &'static str> {
    UNITS.iter().map(|u| u.name)
}

/// Three of `q`'s units on a number: `5s, 5ms or 5min`.
pub fn examples(q: Quantity) -> String {
    let u: Vec<String> = UNITS.iter().filter(|u| u.quantity == q).take(3).map(|u| format!("5{}", u.name)).collect();
    match u.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => "5".to_string(),
    }
}

pub fn units_of(q: Quantity) -> String {
    UNITS.iter().filter(|u| u.quantity == q).map(|u| u.name).collect::<Vec<_>>().join(" ")
}

// Combine decimal exponents before parsing so powers-of-ten units round once.
pub fn read(digits: &str, u: &Unit) -> Option<f64> {
    Some(match u.scale {
        Scale::Pow10(p) => {
            let (m, e) = match digits.find(['e', 'E']) {
                Some(i) => (&digits[..i], digits[i + 1..].parse::<i32>().ok()?),
                None => (digits, 0),
            };
            format!("{m}e{}", e.saturating_add(p)).parse::<f64>().ok()?
        }
        _ => from(digits.parse::<f64>().ok()?, u),
    })
}

pub fn exact(r: ink_core::exact::Ratio, u: &Unit) -> Option<ink_core::exact::Ratio> {
    use ink_core::exact::Ratio;
    match u.scale {
        Scale::Pow10(p) => r.times(if p >= 0 { Ratio::new(10i128.checked_pow(p as u32)?, 1)? } else { Ratio::new(1, 10i128.checked_pow(p.unsigned_abs())?)? }),
        Scale::Factor(k) => {
            let written = format!("{k}");
            let digits = written.trim_start_matches(['-', '0', '.']).replace('.', "");
            (digits.len() <= 12).then(|| Ratio::of_decimal(&written)).flatten().and_then(|f| r.times(f))
        }
        Scale::Offset { .. } => None,
    }
}

pub fn from(x: f64, u: &Unit) -> f64 {
    match u.scale {
        Scale::Pow10(p) => x * 10f64.powi(p),
        Scale::Factor(k) => x * k,
        Scale::Offset { zero, factor } => (x - zero) * factor,
    }
}

pub fn write(x: f64, u: &'static Unit) -> String {
    let w = format!("{}{}", to(x, u), u.name);
    match crate::sexp::number(&w) {
        Ok((y, _)) if y == x => w,
        _ => format!("{x}{}", u.quantity.unit()),
    }
}

pub fn kept(a: &'static Unit, b: &'static Unit) -> Result<&'static Unit, String> {
    if a.quantity != b.quantity {
        return Err(format!("are one quantity, but {} is {} and {} is {}", a.name, a.quantity.name(), b.name, b.quantity.name()));
    }
    let offset = |u: &Unit| matches!(u.scale, Scale::Offset { .. });
    Ok(if offset(b) && !offset(a) { b } else { a })
}

pub(crate) fn bare(q: Quantity) -> bool {
    matches!(q, Length | Area | Volume | Angle)
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct UnitRequirement {
    written: String,
    zero_ok: bool,
    pub(crate) bound_unit: Option<&'static Unit>,
}
}

impl UnitRequirement {
    pub(crate) fn of(expr: &crate::sexp::Sexp, value: f64, said: Option<&Said>) -> Option<Self> {
        use crate::sexp::{SK, Sexp, Written};
        fn visit(e: &Sexp, units: &mut Vec<&'static Unit>) {
            match &e.k {
                SK::Num(_, Some(Written::Here(u, _)), _) => units.push(u),
                SK::Num(_, Some(Written::From(s)), _) => units.push(s.unit),
                SK::List(xs) => xs.iter().for_each(|x| visit(x, units)),
                _ => {}
            }
        }
        let mut units = Vec::new();
        visit(expr, &mut units);
        units.extend(said.map(|s| s.unit));
        if units.is_empty() || (said.is_some_and(|s| bare(s.unit.quantity)) && units.iter().all(|u| u.name == u.quantity.unit())) {
            return None;
        }
        let written = if expr.list().is_some() { expr.to_string() } else { said.map_or_else(|| expr.to_string(), |s| s.display_value(value)) };
        Some(Self { written, bound_unit: None, zero_ok: units.iter().all(|u| !matches!(u.scale, Scale::Offset { .. })) })
    }

    pub(crate) fn carried(s: &Said, value: f64) -> Option<Self> {
        (s.unit.name != s.unit.quantity.unit() || !bare(s.unit.quantity)).then(|| Self {
            written: s.display_value(value),
            bound_unit: None,
            zero_ok: !matches!(s.unit.scale, Scale::Offset { .. }),
        })
    }

    pub(crate) fn check(&self, name: &str, input: &str, explicit: bool, zero: bool) -> Result<(), String> {
        if explicit || (zero && self.zero_ok) {
            return Ok(());
        }
        Err(format!("param {name} is written {}; give {input} a unit", self.written))
    }
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Given {
    pub value: f64,
    pub unit: Option<&'static Unit>,
    pub text: Option<std::sync::Arc<str>>,
    pub case: Option<usize>,
}
}

impl PartialEq for Given {
    fn eq(&self, o: &Given) -> bool {
        (self.value == o.value || self.value.is_nan() && o.value.is_nan()) && self.unit.map(|u| u.name) == o.unit.map(|u| u.name) && self.text == o.text && self.case == o.case
    }
}

impl From<f64> for Given {
    fn from(value: f64) -> Given {
        Given { value, unit: None, text: None, case: None }
    }
}

pub const FREQUENCY_AS_RATE: &str = "A value in 1/s is read as a frequency, never as a turning rate: a cycle is not a radian. Say which it is: a speed over \
    a radius is radians a second, (* VALUE 1rad); a count of turns a second, (* VALUE 360deg)";
pub const RATE_AS_FREQUENCY: &str = "A turning rate is never read as a frequency: a cycle is not a radian. Its turns a second are (/ VALUE 360deg); its \
    radians a second, (/ VALUE 1rad)";

impl Given {
    pub fn text(s: &str) -> Given {
        Given { value: f64::NAN, unit: None, text: Some(s.into()), case: None }
    }

    /// Whether its text writes a number no fraction carries.
    pub(crate) fn rough(&self) -> bool {
        self.text.iter().flat_map(|t| t.split(':')).any(|n| crate::sexp::number(n.trim()).is_ok() && crate::sexp::number_written(n.trim()).is_none())
    }

    /// Each number its text gives, one or a range's ends: its float, and what was written.
    pub(crate) fn written(&self) -> impl Iterator<Item = (u64, ink_core::exact::Ratio)> + '_ {
        self.text.iter().flat_map(|t| t.split(':')).filter_map(|n| crate::sexp::number_written(n.trim())).map(|(v, r)| (v.to_bits(), r))
    }

    pub fn case(k: usize) -> Given {
        Given { value: f64::NAN, unit: None, text: None, case: Some(k) }
    }
}

pub fn to(x: f64, u: &Unit) -> f64 {
    match u.scale {
        Scale::Pow10(p) => x / 10f64.powi(p),
        Scale::Factor(k) => x / k,
        Scale::Offset { zero, factor } => x / factor + zero,
    }
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Said {
    pub(crate) explicit_when: Option<ink_core::graph::NodeId>,
    pub unit: &'static Unit,
    pub written: f64,
    pub file: std::sync::Arc<str>,
    pub line: u32,
    pub powers: Option<(Dimension, i32)>,
}
}

impl Said {
    pub(crate) fn worked(unit: &'static Unit, powers: Option<(Dimension, i32)>, explicit_when: Option<ink_core::graph::NodeId>, file: &str, line: u32) -> Said {
        Said { explicit_when, unit, written: f64::NAN, file: std::sync::Arc::from(file), line, powers }
    }

    pub fn dims(&self) -> Option<(Dimension, i32)> {
        if self.unit.quantity == Quantity::Other { self.powers } else { Some(dimension(self.unit.quantity)) }
    }

    pub fn is_point(&self) -> bool {
        self.unit.quantity == Quantity::Temperature && !std::ptr::eq(self.unit, &DIFFERENCE)
    }

    pub(crate) fn display_value(&self, value: f64) -> String {
        let original = self.written.to_string();
        let number = if read(&original, self.unit) == Some(value) { original } else { to(value, self.unit).to_string() };
        format!("{number}{}", self.unit.name)
    }

    pub fn cite(&self) -> String {
        if self.written.is_nan() {
            return format!("{} worked out at {}:{}", self.unit.quantity.name(), self.file, self.line);
        }
        match self.line {
            0 => format!("{}{} ({})", self.written, self.unit.name, self.file),
            n => format!("{}{} ({}:{n})", self.written, self.unit.name, self.file),
        }
    }

    pub fn read_as(&self, q: Quantity, what: &str) -> Result<f64, String> {
        use Quantity::{AngularSpeed, Frequency, Other};
        let own = self.unit.quantity;
        if own == q {
            return Ok(1.0);
        }
        if own != Other {
            let turn = match (own, q) {
                (Frequency, AngularSpeed) => FREQUENCY_AS_RATE,
                (AngularSpeed, Frequency) => RATE_AS_FREQUENCY,
                _ => "",
            };
            let turn = if turn.is_empty() { String::new() } else { format!(". {turn}") };
            return Err(format!("{}, written {}{turn}", wrong(self.unit, q, what), self.cite()));
        }
        if self.powers.is_none() && q != Other {
            return Err(format!(
                "{what} takes {} ({}), but the value worked out at {}:{} lost its unit in a function that takes a pure number: divide what goes in by its unit first ((/ x 1mm), (/ t 1s))",
                q.name(),
                q.unit(),
                self.file,
                self.line
            ));
        }
        let ((of, one), Some((d, ten))) = (dimension(q), self.powers) else { return Ok(1.0) };
        if but_angle(d) != but_angle(of) {
            if matches!(q, Quantity::Length | Quantity::Area | Quantity::Volume | Quantity::Angle | Other) {
                return Ok(1.0);
            }
            return Err(format!(
                "{what} takes {} ({}), but the value worked out at {}:{} is {}, not {}: its formula's units do not come out as one. Say each number's unit where it is written",
                q.name(),
                q.unit(),
                self.file,
                self.line,
                base_units(d),
                q.name()
            ));
        }
        if of[ANGLE] != 0 || q == Frequency {
            let turn = if q == Frequency { ": a cycle is not a radian, so say which is meant by dividing by 360deg (turns) or 1rad" } else { "" };
            return Err(format!(
                "{what} takes {} ({}), but the value worked out at {}:{} is {} with another power of angle{turn}",
                q.name(),
                q.unit(),
                self.file,
                self.line,
                q.name()
            ));
        }
        Ok(10f64.powi(ten - one) * (std::f64::consts::PI / 180.0).powi(d[ANGLE]))
    }

    pub fn read(&self) -> Option<(Quantity, f64)> {
        if self.unit.quantity != Quantity::Other {
            return Some((self.unit.quantity, 1.0));
        }
        let q = quantity_of(but_angle(self.powers?.0)).filter(|q| !matches!(q, Quantity::Frequency | Quantity::Temperature))?;
        Some((q, self.read_as(q, "").ok()?))
    }

    pub fn misfit(&self, q: Quantity, what: &str) -> Option<String> {
        match self.read_as(q, what) {
            Err(why) => Some(why),
            Ok(times) if times != 1.0 => Some(format!(
                "{what} takes {}, but the value worked out at {}:{} is {} times an angle. Write (/ VALUE 1rad) to take the angle in radians",
                q.name(),
                self.file,
                self.line,
                q.name()
            )),
            Ok(_) => None,
        }
    }
}

pub(crate) fn base_units(d: Dimension) -> String {
    let term = |name: &str, p: i32| if p.unsigned_abs() == 1 { name.to_string() } else { format!("{name}{}", p.unsigned_abs()) };
    let powers = ["g", "mm", "s", "K", "deg", "A"].into_iter().zip(d);
    let over: Vec<String> = powers.clone().filter(|p| p.1 > 0).map(|(name, p)| term(name, p)).collect();
    let under: Vec<String> = powers.filter(|p| p.1 < 0).map(|(name, p)| term(name, p)).collect();
    let top = if over.is_empty() { "1".to_string() } else { over.join(" ") };
    if under.is_empty() { top } else { format!("{top}/{}", under.join("/")) }
}

pub fn wrong(u: &Unit, q: Quantity, what: &str) -> String {
    format!("{what} takes {} ({}, or a number with its unit: {}), but {} is {}", q.name(), q.unit(), units_of(q), u.name, u.quantity.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dimension_names_one_quantity_and_the_units_agree_with_it() {
        for u in UNITS {
            assert_eq!(quantity_of(dimension(u.quantity).0), Some(u.quantity), "{}", u.name);
        }
        let si = |x: f64, name: &str| from(x, unit(name).unwrap()) * 10f64.powi(dimension(unit(name).unwrap().quantity).1);
        for (a, b) in [(si(1.0, "kg") * si(1.0, "m/s2"), si(1.0, "N")), (si(1.0, "MPa") * si(1.0, "mm2"), si(1.0, "N")), (si(1.0, "N") * si(1.0, "m"), si(1.0, "N*m"))] {
            assert!((a - b).abs() <= 1e-12 * b, "{a} {b}");
        }
        assert!((si(1.0, "in") - 0.0254).abs() < 1e-15 && (si(1.0, "lbf") - LBF).abs() < 1e-12 && si(1.0, "rpm") == 6.0 && si(2.0, "kW") == 2000.0);
    }

    #[test]
    fn every_quantity_has_its_units() {
        for u in UNITS {
            let q = u.quantity;
            assert_eq!(read("1", unit(q.unit()).unwrap()), Some(1.0), "{}", q.unit());
        }
        for (i, a) in UNITS.iter().enumerate() {
            assert!(UNITS[i + 1..].iter().all(|b| a.name != b.name), "{} twice", a.name);
        }
    }

    #[test]
    fn a_value_is_written_back_in_its_unit() {
        let back = |x: f64, u: &str| {
            let w = write(x, unit(u).unwrap());
            (crate::sexp::number(&w).unwrap().0 == x).then_some(w)
        };
        assert_eq!(back(read("50", unit("psi").unwrap()).unwrap(), "psi").as_deref(), Some("50psi"));
        assert_eq!(back(20.0, "degF").as_deref(), Some("68degF"));
        assert_eq!(back(0.1 + 0.2, "in").map(|w| w.ends_with("mm") || w.ends_with("in")), Some(true));
    }

    #[test]
    fn reads_against_references() {
        let r = |s: &str, q: Quantity| {
            let u = unit(s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')).unwrap();
            assert_eq!(u.quantity, q);
            read(s.trim_end_matches(u.name), u).unwrap()
        };
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-6 * b.abs();
        assert_eq!(r("1in", Length), 25.4);
        assert_eq!(r("1ft", Length), 304.8);
        assert_eq!(r("1lb", Mass), 453.59237);
        assert_eq!(r("2.5m", Length), 2500.0);
        assert_eq!(r("68degF", Temperature), 20.0);
        assert_eq!(r("212degF", Temperature), 100.0);
        assert_eq!(r("273.15K", Temperature), 0.0);
        assert_eq!(r("3000rpm", AngularSpeed), 18000.0);
        assert!(close(r("1psi", Pressure), 6.894757e-3));
        assert!(close(r("1ksi", Pressure), 6.894757));
        assert!(close(r("1lbf", Force), 4.448222));
        assert!(close(r("1lbf*ft", Torque), 1355.818));
        assert!(close(r("1in*lbf", Torque), 112.9848));
        assert!(close(r("1oz", Mass), 28.34952));
        assert!(close(r("1hp", Power), 745.6999));
        assert!(close(r("1BTU/h", Power), 0.2930711));
        assert!(close(r("1BTU/h/ft/degF", Conductivity), 1.730735));
        assert!(close(r("1BTU/h/ft2/degF", FilmCoefficient), 5.678263));
        assert!(close(r("1BTU/lb/degF", Capacity), 4186.8));
        assert!(close(r("1gpm", FlowRate), 63090.20));
        assert!(close(r("1cfm", FlowRate), 471947.4));
        assert!(close(r("1ft/s2", Acceleration), 0.3048));
        for (s, q, is) in [
            ("250mA", Current, 0.25),
            ("7uA", Current, 7e-6),
            ("2kA", Current, 2000.0),
            ("3.3V", Voltage, 3.3),
            ("5mV", Voltage, 5e-3),
            ("5uV", Voltage, 5e-6),
            ("1kV", Voltage, 1000.0),
            ("50mohm", Resistance, 0.05),
            ("4.7kohm", Resistance, 4700.0),
            ("1Mohm", Resistance, 1e6),
            ("1.5C", Charge, 1.5),
            ("2Ah", Charge, 7200.0),
            ("2000mAh", Charge, 7200.0),
            ("2F", Capacitance, 2.0),
            ("3mF", Capacitance, 3e-3),
            ("100nF", Capacitance, 100e-9),
            ("47uF", Capacitance, 47e-6),
            ("22pF", Capacitance, 22e-12),
            ("2H", Inductance, 2.0),
            ("3mH", Inductance, 3e-3),
            ("10uH", Inductance, 10e-6),
            ("8nH", Inductance, 8e-9),
            ("1J", Torque, 1e3),
            ("1kJ", Torque, 1e6),
            ("1Wh", Torque, 3.6e6),
            ("1000mWh", Torque, 3.6e6),
            ("1kWh", Torque, 3.6e9),
        ] {
            assert_eq!(r(s, q), is, "{s}");
        }
    }
}
