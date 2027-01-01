//! What a screw's thread holds before it strips, against what the screw itself is rated for.
//!
//! The area a thread shears across is IS 15660:2006's (6.4.1.1), which FED-STD-H28/2B is also cited for, at the loosest an ISO 965-1 6g screw
//! and 6H tap are made. That a material shears at half its tensile strength is handbook practice, and a safe figure: makers' tables have
//! 0.6 for die-cast aluminum and 0.68 for 17-4 PH.

use crate::scene::PlacedPart;
use ink::materials::{Strength, stock_class, strength};

/// A thread in plastic is to be this many diameters long (EJOT, DELTA PT design guide): past it, more adds little.
pub(super) const IN_PLASTIC: f64 = 2.0;

/// Uncertainty half-width around an IS 15660 thread-strip estimate: shear-to-tensile ratio ranges
/// from 0.5 (handbook safe) up to ~0.68 in makers' tables, alongside thread fit and material scatter.
pub(super) const STRIP_BAND: f64 = 0.30;

/// Uncertainty band around a reckoned strip or pull-out load, N.
pub(super) fn band_for(n: f64) -> (f64, f64) {
    ((1.0 - STRIP_BAND) * n, (1.0 + STRIP_BAND) * n)
}

/// The class of an ordinary steel screw. A thread is asked to hold no more than one of these is rated for: a stronger screw does not make the
/// same joint worse, and what a supplier's happens to be is no choice of the design's.
const ORDINARY: &str = "8.8";

/// A screw's strength class: the stress it is rated to bear and the one it breaks at, MPa.
#[derive(Clone, Debug)]
pub(super) struct Class {
    name: String,
    /// Its record states none.
    assumed: bool,
    proof: f64,
    tensile: f64,
}

/// ISO 898-1:2013 (tables 3 and 5, up to M16), ISO 3506-1 and SAE J429 (up to 1 in). All are of screws in tension: ISO 898-1 (clause 1)
/// leaves set screws to ISO 898-5, which has them "for use under compressive stress only" and gives no tensile or shear strength.
const CLASSES: [(&str, f64, f64); 12] = [
    ("4.6", 225.0, 400.0),
    ("4.8", 310.0, 420.0),
    ("5.6", 280.0, 500.0),
    ("5.8", 380.0, 520.0),
    ("6.8", 440.0, 600.0),
    ("8.8", 580.0, 800.0),
    ("9.8", 650.0, 900.0),
    ("10.9", 830.0, 1040.0),
    ("12.9", 970.0, 1220.0),
    ("A2-70", 450.0, 700.0),
    ("SAE Grade 5", 586.0, 827.0),
    ("SAE Grade 8", 827.0, 1034.0),
];

impl Class {
    fn named(name: &str, assumed: bool) -> Option<Self> {
        CLASSES.iter().find(|c| c.0 == name).map(|c| Self { name: name.to_string(), assumed, proof: c.1, tensile: c.2 })
    }

    /// Of a screw nothing rates in tension: the thread it is in is counted alone.
    fn unrated() -> Self {
        Self { name: "unknown".into(), assumed: true, proof: f64::INFINITY, tensile: f64::INFINITY }
    }

    fn of(screw: &PlacedPart) -> Option<Self> {
        let named = |class, assumed| if is_set_screw(screw) { Some(Self::unrated()) } else { Self::named(class, assumed) };
        // A different material placed on a catalog screw cannot inherit its proof class.
        if screw.material.is_none()
            && let Some(class) = screw.fastener.as_ref().and_then(|f| f.property_class.as_deref())
        {
            return named(class, false);
        }
        let Some(made_of) = screw.material.as_deref().or(screw.record_material.as_deref()).map(str::trim) else {
            return named(ORDINARY, true);
        };
        match made_of.to_ascii_lowercase().as_str() {
            "steel" | "alloy steel" | "carbon steel" => named(ORDINARY, true),
            "a2-70" => named("A2-70", false),
            _ if stock_class(made_of) == Some("plastic") => {
                let s = strength(made_of)?;
                Some(Self { name: made_of.to_string(), assumed: false, proof: s.mpa, tensile: s.mpa })
            }
            _ => None,
        }
    }
}

fn is_set_screw(screw: &PlacedPart) -> bool {
    screw.fastener.as_ref().is_some_and(|f| f.is_set_screw)
}

/// The area, mm² per mm of its length, that a thread of pitch `p` shears across at diameter `at`, where the other thread's flanks start `over`
/// further in or out than its own pitch diameter there.
fn shear_area(at: f64, over: f64, p: f64) -> f64 {
    std::f64::consts::PI * at * (0.5 + 0.577_35 * over / p)
}

/// One screw's thread in one part.
pub(super) struct Hold {
    class: Class,
    /// The class whose load it is asked to hold: the screw's own, or an ordinary one's where that is less.
    asked: Class,
    /// What a screw of that is rated for, N.
    rated: f64,
    /// What the screw itself is, N. None for a set screw: tension is not what it is made for.
    pub screw_rated: Option<f64>,
    /// A set screw: `rated` is then an ordinary screw's of its size, to compare lengths of thread with and no more.
    pub set_screw: bool,
    /// Area the part's own thread shears across, and the screw's, mm² per mm.
    area: (f64, f64),
    /// What the part is made of, where its strength is known.
    of: Option<Strength>,
}

impl Hold {
    pub fn for_fit(screw: &PlacedPart, dp: (f64, f64), receiver: Option<&str>, family: Option<&str>) -> Option<Self> {
        let mut hold = Self::of_class(Class::of(screw)?, dp, receiver, is_set_screw(screw));
        // Compare available screw lengths against the weakest tabulated member
        // of the family. This reference is deliberately absent from at_most.
        hold.of = family.and_then(ink::materials::family_reference).or(hold.of);
        Some(hold)
    }

    /// For an axial load, and whether the screw's own strength is known. Where it is not, the part's thread is counted alone: no more than that holds.
    pub fn at_most(screw: &PlacedPart, dp: (f64, f64), receiver: Option<&str>) -> (Self, bool) {
        let class = Class::of(screw).unwrap_or_else(Class::unrated);
        let known = class.proof.is_finite();
        (Self::of_class(class, dp, receiver, is_set_screw(screw)), known)
    }

    fn of_class(class: Class, (d, p): (f64, f64), receiver: Option<&str>, set_screw: bool) -> Self {
        let ordinary = Class::named(ORDINARY, false).expect("a class of the table");
        let asked = if class.proof > ordinary.proof { ordinary } else { class.clone() };
        let stressed = std::f64::consts::FRAC_PI_4 * (d - 0.938_194 * p).powi(2);
        // ISO 965-1: 6g's allowance, and the grade 6 tolerances on each diameter, mm.
        let (allowance, major) = ((15.0 + 11.0 * p) * 1e-3, (180.0 * p.powf(2.0 / 3.0) - 3.15 / p.sqrt()) * 1e-3);
        let pitch = 90.0 * p.powf(0.4) * d.powf(0.1) * 1e-3;
        let minor = 1e-3 * if p < 1.0 { 433.0 * p - 190.0 * p.powf(1.22) } else { 230.0 * p.powf(0.7) };
        let (d2, d1) = (d - 0.649_519 * p, d - 1.082_532 * p);
        let (crest, bore) = (d - allowance - major, d1 + minor);
        Self {
            rated: asked.proof * stressed,
            screw_rated: (!set_screw).then_some(class.proof * stressed),
            set_screw,
            area: (shear_area(crest, crest - (d2 + 1.32 * pitch), p), shear_area(bore, d2 - allowance - pitch - bore, p)),
            of: receiver.and_then(strength),
            class,
            asked,
        }
    }

    /// What each mm of thread holds, N: the weaker of the two.
    fn per_mm(&self) -> Option<f64> {
        Some(0.5 * (self.area.0 * self.of?.mpa).min(self.area.1 * self.class.tensile))
    }

    /// What `mm` of it holds, N.
    pub fn newtons(&self, mm: f64) -> Option<f64> {
        Some(self.per_mm()? * mm)
    }

    /// The receiver material strength entry used, if known.
    pub fn receiver_strength(&self) -> Option<Strength> {
        self.of
    }

    /// The length at which it holds all it is asked to, mm.
    pub fn enough_mm(&self) -> Option<f64> {
        Some(self.rated / self.per_mm()?)
    }

    /// The tensile strength of a material in which `mm` of it would be enough, MPa.
    pub fn takes_mpa(&self, mm: f64) -> f64 {
        self.rated / (0.5 * self.area.0 * mm)
    }

    /// What `mm` of it holds, in words: a reckoned figure, rounded down, and what it is reckoned from.
    pub fn says(&self, mm: f64, made_of: &str) -> Option<String> {
        let (of, holds) = (self.of?, self.per_mm()? * mm);
        let share = if self.set_screw {
            " for the receiving thread alone. The set screw may give way sooner".to_string()
        } else {
            format!(", {:.0}% of {}", (100.0 * holds / self.rated).floor(), self.asked())
        };
        if of.assumed {
            return Some(format!(
                "assuming {} ({} MPa) for comparison only, it would hold about {:.0} N before it strips{share}. Actual thread strength in '{made_of}' is unknown",
                of.name,
                of.mpa,
                tens(holds),
            ));
        }
        let (word, typical) = if of.minimum { ("at least", "") } else { ("about", ", a typical value") };
        Some(format!("reckoned to hold {word} {:.0} N before it strips{share}. '{made_of}' is taken at {:.0} MPa{typical}, from Ink's table ({})", tens(holds), of.mpa, of.name))
    }

    /// The load it is asked to hold, in words.
    pub fn asked(&self) -> String {
        let own = match &self.class {
            _ if self.set_screw => " (a set screw is not, and this only compares threads)".to_string(),
            c if c.assumed => " (its class is not stated)".to_string(),
            c if c.name != self.asked.name => format!(" (this one is {})", c.name),
            _ => String::new(),
        };
        format!("the {:.0} N a class {} screw is rated for{own}", tens(self.rated), self.asked.name)
    }
}

/// Rounded down.
fn tens(n: f64) -> f64 {
    10.0 * (0.1 * n).floor()
}

/// The lengths screws are sold in, mm (ISO 888, without the bracketed ones).
const LENGTHS: [f64; 32] = [
    2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 55.0, 60.0, 65.0, 70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 130.0, 140.0, 150.0,
    160.0, 180.0, 200.0,
];

/// The first length a screw like one of `length` is sold in that is `more` longer or over; just that, where it is of none of them.
pub(super) fn longer(length: f64, more: f64) -> f64 {
    let metric = LENGTHS.iter().any(|l| (l - length).abs() < 1e-6);
    LENGTHS.iter().copied().find(|&l| metric && l > length + 1e-6 && l >= length + more - 1e-6).unwrap_or_else(|| ((length + more) * 1e3).round() / 1e3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IS 15660:2006, annex D, example 1: 9.525 mm of a 3/4-16 UNF thread shears across 401.266 mm².
    #[test]
    fn a_thread_shears_across_the_area_the_standard_reckons() {
        assert!((9.525 * shear_area(18.773_14, 18.773_14 - 18.183_86, 25.4 / 16.0) - 401.266).abs() < 0.02);
    }

    #[test]
    fn a_longer_screw_is_one_that_is_sold() {
        assert_eq!([(8.0, 0.1), (8.0, 2.5), (12.0, 4.0), (9.525, 1.0), (6.55, 0.1)].map(|(l, more)| longer(l, more)), [10.0, 12.0, 16.0, 10.525, 6.65]);
    }
}
