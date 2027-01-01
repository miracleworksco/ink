/// (symbol, dimension, size in the dimension's first unit)
pub const UNITS: &[(&str, &str, f64)] = &[
    ("mm", "length", 1.0),
    ("cm", "length", 10.0),
    ("m", "length", 1000.0),
    ("in", "length", 25.4),
    ("inch", "length", 25.4),
    ("ft", "length", 304.8),
    ("V", "voltage", 1.0),
    ("mV", "voltage", 0.001),
    ("VAC", "voltage", 1.0),
    ("VDC", "voltage", 1.0),
    ("A", "current", 1.0),
    ("mA", "current", 0.001),
    ("W", "power", 1.0),
    ("kW", "power", 1000.0),
    ("N", "force", 1.0),
    ("kN", "force", 1000.0),
    ("lbf", "force", 4.4482216152605),
    ("Nm", "torque", 1.0),
    ("Ncm", "torque", 0.01),
    ("g", "mass", 1.0),
    ("kg", "mass", 1000.0),
    ("lb", "mass", 453.59237),
    ("deg", "angle", 1.0),
    ("rpm", "speed", 1.0),
    ("RPM", "speed", 1.0),
    ("Hz", "frequency", 1.0),
    ("kHz", "frequency", 1000.0),
    ("mAh", "charge", 1.0),
    ("Ah", "charge", 1000.0),
    ("Wh", "energy", 1.0),
    ("s", "time", 1.0),
    ("ms", "time", 0.001),
    ("C", "temperature", 1.0),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Unit {
    Plain,
    Of(usize),
    Unread,
}

impl Unit {
    pub(crate) fn scale_for(self, dim: &str) -> Option<f64> {
        match self {
            Unit::Plain => (dim == "length").then_some(1.0),
            Unit::Of(u) => (UNITS[u].1 == dim).then_some(UNITS[u].2),
            Unit::Unread => None,
        }
    }
}

/// To 7 significant digits, as `{:.6e}` writes them. A whole number under 10^7 is its own: written
/// so, it reads back the same.
pub fn round(v: f64) -> f64 {
    if v.fract() == 0.0 && v.abs() < 1e7 {
        return v;
    }
    let mut text = Text::default();
    if std::fmt::Write::write_fmt(&mut text, format_args!("{v:.6e}")).is_err() {
        return format!("{v:.6e}").parse::<f64>().unwrap_or(v);
    }
    std::str::from_utf8(&text.bytes[..text.len]).ok().and_then(|t| t.parse::<f64>().ok()).unwrap_or(v)
}

/// What `round` writes, on the stack (a float to 7 digits is at most 14 bytes).
struct Text {
    bytes: [u8; 40],
    len: usize,
}

impl Default for Text {
    fn default() -> Text {
        Text { bytes: [0; 40], len: 0 }
    }
}

impl std::fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let to = self.bytes.get_mut(self.len..self.len + s.len()).ok_or(std::fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

pub fn unit_of(path: &str) -> Unit {
    for key in path.rsplit('.') {
        let mut words = key.rsplit('-');
        let (Some(last), Some(before)) = (words.next(), words.next()) else { continue };
        let Some(u) = unit(last) else { continue };
        return if unit(before).is_some() || before == "per" { Unit::Unread } else { Unit::Of(u) };
    }
    Unit::Plain
}

pub(crate) fn unit(s: &str) -> Option<usize> {
    UNITS.iter().position(|u| u.0 == s)
}

pub(crate) fn unit_any(s: &str) -> Option<usize> {
    UNITS.iter().position(|u| u.0.eq_ignore_ascii_case(s))
}
