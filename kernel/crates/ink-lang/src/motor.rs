//! Maker's tolerance on a motor record. The same endpoints apply to
//! the drive joint and the motor's speed–torque line.
use serde_json::Value;

#[derive(Clone, Copy, Debug)]
pub enum Tolerance {
    Spread(f64),
    Typical,
    Minimum,
    Maximum,
}

impl Tolerance {
    pub fn read(motor: &Value, key: &str) -> Option<Self> {
        let text = motor.get(format!("{key}-tolerance"))?.as_str()?.trim();
        match text {
            "typical" => return Some(Self::Typical),
            "min" => return Some(Self::Minimum),
            "max" => return Some(Self::Maximum),
            _ => {}
        }
        let n = text.split_whitespace().last()?.strip_suffix('%')?;
        let percent: f64 = n.strip_prefix('±').or_else(|| n.strip_prefix("+-"))?.parse().ok()?;
        (0.0..100.).contains(&percent).then_some(Self::Spread(percent))
    }

    pub fn edges(self, value: f64) -> (f64, f64) {
        match self {
            Self::Spread(p) => (value * (100. - p) / 100., value * (100. + p) / 100.),
            _ => (value, value),
        }
    }

    pub fn describe(self, n: f64, unit: &str) -> String {
        match self {
            Self::Spread(p) => {
                let (lo, hi) = self.edges(n);
                format!("The maker gives {n} {unit} ±{p}% ({lo} to {hi} {unit}).")
            }
            Self::Typical => format!("The maker calls {n} {unit} typical, not a guaranteed limit."),
            Self::Minimum => format!("The maker gives {n} {unit} as a minimum. No upper limit is stated."),
            Self::Maximum => format!("The maker gives {n} {unit} as a maximum. No lower limit is stated."),
        }
    }
}
