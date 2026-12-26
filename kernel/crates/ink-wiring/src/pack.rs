//! A pack cutout has a cell side (B) and a protected side (P). Either pole may be the one that opens.
use crate::flow::Edge;
use crate::world::{Copper, World};
use crate::{Condition, How, Pin, Wiring, change, fact};
use crate::{HANGS, PackRole, Source, row};
use ink_claims::{Fact, Verdict};

impl Wiring {
    pub(crate) fn cutouts(&self) -> impl Iterator<Item = [Pin; 2]> + '_ {
        self.cutout_pads().map(|(b, _)| b)
    }

    // Require both matching through connections on one part, at least one opening on trip.
    fn cutout_pads(&self) -> impl Iterator<Item = ([Pin; 2], [Pin; 2])> + '_ {
        self.parts.iter().filter(|p| p.states.iter().any(|s| s == "tripped")).filter_map(|part| {
            let pin = |label: &str| {
                let mut pins = self.pins.iter().enumerate().filter(|(_, p)| p.part == part.path && p.name.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(label)));
                let (i, _) = pins.next()?;
                pins.next().is_none().then_some(i)
            };
            let rail = |b: &str, p: &str| {
                let (a, z) = (pin(b)?, pin(p)?);
                let j = self.joins.iter().find(|j| !matches!(j.how, How::Ohms(_)) && ((j.a, j.b) == (a, z) || (j.b, j.a) == (a, z)))?;
                match &j.when[..] {
                    [] => Some((a, z, false)),
                    [Condition::State { part: path, state }] if *path == part.path && state == "normal" => Some((a, z, true)),
                    _ => None,
                }
            };
            let (a, p, x) = rail("b+", "p+")?;
            let (b, q, y) = rail("b-", "p-")?;
            (x || y).then_some(([a, b], [p, q]))
        })
    }

    /// The sources that form the pack between B+ and B-, including individual cells in series.
    fn string<'a>(&'a self, c: &Copper, b: [Pin; 2]) -> Vec<&'a Source> {
        // A bleeder can join the ends of a series string through a
        // resistor. Look for the actual cells on copper first.
        if !c.ohms.is_empty() {
            let cells = self.string(&c.without(&|_| false, &|_| false), b);
            if !cells.is_empty() {
                return cells;
            }
        }
        let dc = |s: &&Source| !s.ac && s.voltage_source() && s.pins.len() == 2;
        let mut direct: Vec<_> = self.sources.iter().filter(dc).filter(|s| across(c, b, &s.pins)).collect();
        if !direct.is_empty() {
            let cell = |s: &&Source| self.is_cell(s) || matches!(self.pins[s.pins[0]].pack_role, PackRole::Lithium | PackRole::BuiltIn | PackRole::OtherCell);
            if direct.iter().any(cell) {
                direct.retain(cell);
            }
            return direct;
        }
        let pairs = self.sources.iter().enumerate().filter(|(_, s)| dc(s)).map(|(i, _)| i).collect();
        let row::Between::Row(indices) = row::between_sources(self, c, &b, pairs) else { return vec![] };
        indices.into_iter().map(|i| &self.sources[i]).collect()
    }

    /// Warnings for the whole design, independent of switch position or any verdict.
    pub fn pack_warnings(&self) -> Vec<String> {
        let mut warnings = vec![];
        // A switch on the battery lead is not evidence that the board is missing.
        let ever = Copper::new(self, |_| true);
        let covered = self.cutouts().flat_map(|b| self.string(&ever, b)).collect::<Vec<_>>();
        let fixed = Copper::new(self, |i| self.joins[i].when.is_empty());
        let bare = fixed.without(&|e| matches!(e, Edge::Join(i) if matches!(self.joins[i].how, How::Opens { .. })), &|_| false);
        for s in self.sources.iter().filter(|s| !s.ac && s.voltage_source() && s.pins.len() == 2) {
            let pos = s.pins[0];
            let cell = self.loads.iter().any(|l| !l.ac && l.known && l.volts.is_none() && l.pins == s.pins);
            let role = self.pins[pos].pack_role;
            // A bare DC source can be a pack even when all it gives is a discharge rating.
            // In that case report only the unfused lead wired directly to it, without guessing its chemistry.
            if !cell
                && !matches!(role, PackRole::Lithium | PackRole::BuiltIn | PackRole::OtherCell)
                && (!self.cores.iter().any(|c| c.ends.contains(&Some(pos))) || self.loads.iter().any(|l| self.part(l.pins[0]) == self.part(pos)))
            {
                continue;
            }
            if (role == PackRole::Lithium || (cell && role == PackRole::Unknown)) && !covered.contains(&s) {
                warnings.push(format!(
                    "No battery protection board is shown for {}. Check for built-in protection or connect the charger and load through a pack cutout.",
                    self.names(&s.pins)
                ));
            }
            for (i, j) in self.joins.iter().enumerate().filter(|(_, j)| j.when.is_empty() && matches!(j.how, How::Opens { .. })) {
                let Some(path) = bare.way(pos, j.a).or_else(|| bare.way(pos, j.b)) else { continue };
                let mut wires = path
                    .iter()
                    .filter_map(|e| match *e {
                        Edge::Core(i) => Some(self.cores[i].length_mm),
                        _ => None,
                    })
                    .peekable();
                if wires.peek().is_none() {
                    continue;
                }
                let length = wires.sum::<Option<f64>>().map_or("unknown length".into(), |mm| format!("{mm:.0} mm"));
                warnings.push(format!(
                    "Unfused wire from {} to {} ({length}). A short on this path bypasses the fuse. Keep the fuse close to the source.",
                    self.name(pos),
                    self.join_name(i)
                ));
            }
        }
        warnings.sort();
        warnings.dedup();
        warnings
    }
}

// Follow resistors, but never let a path through the other lead count as a second connection.
fn across(c: &Copper, b: [Pin; 2], pins: &[Pin]) -> bool {
    let [a, z] = *pins else { return false };
    let links: Vec<_> = c.ohms.iter().map(|&(x, y, _)| (c.net(x), c.net(y))).collect();
    row::two_ways(&links, [c.net(a), c.net(z)], b.map(|p| c.net(p)))
}

/// Look for a complete path even with the cutout open. A common return alone is normal.
pub fn bypass(world: &World) -> Vec<Fact> {
    let w = world.w;
    let mut found = vec![];
    for (b, p) in w.cutout_pads() {
        let part = w.part(b[0]);
        let cut = Copper::new(w, |i| world.closed[i] && (w.part(w.joins[i].a) != part || w.joins[i].when.is_empty()));
        let cells = w.string(&cut, b);
        if cells.is_empty() {
            continue;
        }

        // Parallel cells share a voltage. Only cells in a series string add their volts.
        let volts = cells.iter().map(|s| s.volts.map_or(0.0, |v| v.0));
        let pack = if across(&cut, b, &cells[0].pins) { volts.fold(f64::INFINITY, f64::min) } else { volts.sum() };
        let mut check = |pins: &[Pin], role: &str, sure: bool, amps: Option<f64>| {
            let [a, z] = *pins else { return };
            if w.part(a) == part || cells.iter().any(|s| w.part(s.pins[0]) == w.part(a)) {
                return;
            }
            let to = format!("connect the {role} to the protected side of {part} (P+ and P-)");
            let path = |x, y| cut.ohms_between(a, x) + cut.ohms_between(z, y);
            let resistance = |[x, y]: [Pin; 2]| across(&cut, [x, y], pins).then(|| path(x, y).min(path(y, x)));
            let bypass = resistance(b);
            // With an unspecified switch, the other pole may stay closed.
            // A leakage path in parallel must not hide this lower resistance path.
            if w.pins[b[0]].pack_role == PackRole::UnknownCutoutLine && [[b[0], p[1]], [p[0], b[1]]].into_iter().filter_map(resistance).any(|r| bypass.is_none_or(|ohms| r < ohms))
            {
                let why = format!(
                    "a fault, unless {part} opens the protected lead on trip. The {role} {} has one lead on the cell side and the maker does not say which line opens",
                    w.names(pins)
                );
                found.push(change(fact("cutout-line", w.names(pins), HANGS, why), to.clone()));
            }
            // Even a path that cannot carry the full rated current can drain or charge the cell.
            let Some(ohms) = bypass else { return };
            let says = format!("The {role} {} bypasses {part}. Both leads reach {} without passing through its switched contact.", w.names(pins), w.names(&b));
            if ohms > 0.0 && amps.is_none_or(|i| i * ohms >= pack) && (sure || w.pins[a].pack_role != PackRole::CellSide) {
                let why = format!("a fault, unless the resistance limits current to an allowed leakage. {says}");
                found.push(change(fact("cutout", w.names(pins), HANGS, why), format!("{to}, or check the leakage with the cutout open")));
            } else if sure {
                found.push(change(fact("cutout", w.names(pins), Verdict::No, says), to));
            } else if w.pins[a].pack_role != PackRole::CellSide {
                let why = format!("a fault, unless its maker tells you to wire it straight to the cell. {says}");
                let how = format!("{to}. For a cell monitor meant to be there, cite the maker in its spec, (attr spec (data cell-side \"maker sheet and page\"))");
                found.push(change(fact("cutout", w.names(pins), HANGS, why), how));
            }
        };
        for c in w.chargers.iter().chain(&w.sources).filter(|s| !s.ac) {
            check(&c.pins, if w.chargers.contains(c) { "charger" } else { "supply" }, true, w.charges_with(c).map(|set| set.amps).or(c.amps));
        }
        for l in w.loads.iter().chain(&w.otherwise).filter(|l| !l.ac && !w.chargers.iter().any(|c| c.pins == l.pins)) {
            let p = l.pins[0];
            check(&l.pins, "load", w.pins[p].pack_role == PackRole::Power, l.amps);
        }
    }
    found
}
