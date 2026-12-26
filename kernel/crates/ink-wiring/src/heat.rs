//! What goes by the temperature around a thing: what a breaker or a fuse holds and opens by, what a contact carries, and the share of
//! its amps a supply gives.
//!
//! A maker gives points. Between two of them it is somewhere between theirs, and beyond them nobody says: a yes takes the worse of the two,
//! a no the better, and past the last it is open. What a thing carries is asked at the warmest, what it lets through to a wire at the coldest.
//!
//! The points stand beside its rating and never better it: it carries no more than that where it is cold, and lets through no less where it is
//! warm. So they add a fault or a question, and take none away.

use crate::world::{Copper, World};
use crate::{How, Pin, Size, Wiring, n};

/// An amount; or what it is rated for, and by rising degC the points its maker gives.
#[derive(Clone, Debug, PartialEq)]
pub enum ByHeat {
    One(f64),
    Points { rated: f64, at: Vec<(f64, f64)> },
}

impl From<f64> for ByHeat {
    fn from(amount: f64) -> ByHeat {
        ByHeat::One(amount)
    }
}

/// What two sums of one temperature differ by.
const ROUNDING: f64 = 1e-9;

impl ByHeat {
    pub fn rated(&self) -> f64 {
        match self {
            ByHeat::One(amount) | ByHeat::Points { rated: amount, .. } => *amount,
        }
    }

    fn points(&self) -> &[(f64, f64)] {
        if let ByHeat::Points { at, .. } = self { at } else { &[] }
    }

    /// The least and the most it carries at `c` degC, and nothing surely where nobody says.
    pub fn carries(&self, c: f64) -> (f64, f64) {
        self.at(c).map_or((0.0, self.rated()), |(least, most)| (least.min(self.rated()), most.min(self.rated())))
    }

    /// The least and the most it lets through at `c` degC, and no end of it where nobody says.
    pub fn lets(&self, c: f64) -> (f64, f64) {
        self.at(c).map_or((self.rated(), f64::INFINITY), |(least, most)| (least.max(self.rated()), most.max(self.rated())))
    }

    /// Whether it is its rating that counts for what it carries at `c` degC, and its maker's points are better there; and so for what it lets through.
    pub fn by_rating(&self, c: f64, lets: bool) -> bool {
        self.at(c).is_some_and(|(least, most)| if lets { most < self.rated() } else { least > self.rated() })
    }

    /// The maker's points on both sides of `c` degC, the same one twice where it gives that.
    fn beside(&self, c: f64) -> (Option<(f64, f64)>, Option<(f64, f64)>) {
        let points = self.points();
        (points.iter().rfind(|p| p.0 <= c + ROUNDING).copied(), points.iter().find(|p| p.0 >= c - ROUNDING).copied())
    }

    /// The least and the most it may be at `c` degC; none where nobody says.
    pub fn at(&self, c: f64) -> Option<(f64, f64)> {
        match (self, self.beside(c)) {
            (ByHeat::One(amount), _) => Some((*amount, *amount)),
            (_, (Some(a), Some(b))) => Some((a.1.min(b.1), a.1.max(b.1))),
            _ => None,
        }
    }

    /// The least it may come down to anywhere from `heat`'s coldest to its warmest, and at what temperature; and the most that this least may be.
    /// An error is a temperature that nobody says it at.
    pub fn least(&self, heat: &Heat) -> Result<((f64, f64), f64), f64> {
        let inside = self.points().iter().map(|p| p.0).filter(|&c| heat.cold < c && c < heat.warm);
        let mut all = vec![];
        for c in [heat.warm, heat.cold].into_iter().chain(inside) {
            all.push((self.at(c).ok_or(c)?, c));
        }
        let most = all.iter().map(|a| a.0.1).fold(f64::INFINITY, f64::min);
        let (least, c) = all.into_iter().map(|a| (a.0.0, a.1)).reduce(|a, b| if b.0 < a.0 { b } else { a }).expect("it has two ends");
        Ok(((least, most), c))
    }

    /// At what temperature it is read, for a line: nothing of a plain amount.
    pub fn from(&self, c: f64, heat: &Heat) -> String {
        let points = self.points();
        let near = match self.beside(c) {
            _ if points.is_empty() => return String::new(),
            (Some(a), Some(b)) if a == b => String::new(),
            (Some(a), Some(b)) => format!(" (between its maker's {} and {})", n(a.0), n(b.0)),
            _ if points.len() == 1 => format!(" (its maker gives it at {} degC alone)", n(points[0].0)),
            _ => format!(" (its maker gives it from {} to {} degC alone)", n(points[0].0), n(points[points.len() - 1].0)),
        };
        format!(" at {}{near}", heat.said(c))
    }

    /// What would settle it: a word for how warm it is there where nobody says, and otherwise its maker's for that.
    pub fn settles(&self, heat: &Heat) -> String {
        let each = self.points().iter().map(|p| n(p.0)).collect::<Vec<_>>().join(", ");
        if heat.assumed {
            return format!("say how warm it is there, (ambient 25degC) or its coldest and warmest, (ambient 5degC 40degC): its maker gives it at {each} degC");
        }
        format!("its maker gives it at {each} degC alone: ask the maker what it is there")
    }
}

/// How cold and how warm it is around a thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heat {
    pub cold: f64,
    pub warm: f64,
    /// Nobody says it of this very place. It may clear a thing that stands all of it, and the answer names it; no fault is proven by it.
    pub assumed: bool,
}

impl Heat {
    /// Around what has these pins: what the wiring of the wires on them says.
    pub fn at(world: &World, pins: &[Pin]) -> Heat {
        let w = world.w;
        // (A fuse stands in a holder, and that has the wires.)
        let net = Copper::new(w, |j| world.closed[j] && w.joins[j].how == How::Copper);
        let on = (0..w.cores.len()).filter(|&i| w.cores[i].ends.iter().flatten().any(|&end| pins.iter().any(|&p| net.same(p, end))));
        // Of two that differ, from the colder to the warmer, and which of them it is nobody says.
        let both = |a: Heat, b: Heat| Heat { cold: a.cold.min(b.cold), warm: a.warm.max(b.warm), assumed: a.assumed || b.assumed || a != b };
        on.map(|i| Heat::around(w, i)).reduce(both).unwrap_or_else(|| Heat::unsaid(w, [30.0, 40.0]))
    }

    /// Around a wire: what its own wiring says, or the one assembly round that.
    pub fn around(w: &Wiring, i: usize) -> Heat {
        let c = &w.cores[i];
        // (A make may rate its wire at what the insulation stands, 75 degC. No room is that warm.)
        let table = c.amps.map(|a| a.1).filter(|&a| a <= 40.0).unwrap_or(if matches!(c.size, Some(Size::Mm2(_))) { 40.0 } else { 30.0 });
        c.ambient_c.map_or_else(|| Heat::unsaid(w, [table; 2]), |[cold, warm]| Heat { cold, warm, assumed: false })
    }

    /// Where nobody says it: what a table stands for, and as cold and as warm as anybody says it is elsewhere in the design.
    fn unsaid(w: &Wiring, [cold, warm]: [f64; 2]) -> Heat {
        let [colder, warmer] = w.ambient_c.unwrap_or([cold, warm]);
        Heat { cold: cold.min(colder), warm: warm.max(warmer), assumed: true }
    }

    pub fn said(&self, c: f64) -> String {
        format!("{}{} degC", if self.assumed { "an assumed " } else { "" }, n(c))
    }
}
