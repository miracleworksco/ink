//! When a contact interrupts a DC winding, what carries its current next?
use crate::flow::Edge;
use crate::states::{Plan, Tried};
use crate::{LoadKind, Pin, change, lacking};
use ink_claims::{Fact, Whose, lack};
use std::collections::BTreeMap;

pub fn missing(plan: &Plan, tried: &Tried) -> Vec<Fact> {
    let w = plan.w;
    let mut outputs = BTreeMap::new();
    for (i, load) in w.loads.iter().enumerate().filter(|(_, l)| matches!(l.load, Some(LoadKind::Coil | LoadKind::Motor)) && !l.ac && l.pins.len() == 2) {
        let mut paths = vec![];
        for world in tried.states().filter(|world| !world.idle[i]) {
            for (s, on) in world.fed(load) {
                let source = world.source(s);
                if source.ac || source.pins.len() != 2 || world.fights(s) {
                    continue;
                }
                let [(a, Some(x)), (b, Some(y))] = on[..] else { continue };
                let [high, low] = if x < y { [a, b] } else { [b, a] };
                paths.push((world, high, low, &source.pins));
            }
        }
        // A reversing drive needs a path in both directions. Never suggest a shunt diode there.
        if paths.windows(2).any(|p| p[0].1 != p[1].1) {
            continue;
        }
        for (world, high, low, supply) in paths {
            for (pin, rail) in [(high, supply[0]), (low, supply[1])] {
                for edge in world.copper.way(pin, rail).into_iter().flatten() {
                    let Edge::Join(j) = edge else { continue };
                    if w.joins[j].when.is_empty() || outputs.contains_key(&j) || !tried.states().any(|off| !off.closed[j]) {
                        continue;
                    }
                    // The diode must still reach both ends after the break. A parallel wire
                    // around the contact means opening it does not interrupt the winding.
                    let cut = world.copper.without(&|e| e == edge, &|_| false);
                    let spans = |[a, b]: [Pin; 2], from, to| cut.same(a, from) && cut.same(b, to);
                    // An active clamp across the opening switch carries current in the
                    // original direction, via the supply. A clamp across the winding
                    // returns it from the low terminal to the high one.
                    let (from, to) = if pin == low { (pin, rail) } else { (rail, pin) };
                    if cut.same(pin, rail) || w.flybacks.iter().any(|&pair| spans(pair, low, high)) || w.clamps.iter().any(|&pair| spans(pair, low, high) || spans(pair, from, to))
                    {
                        continue;
                    }
                    let name = w.join_name(j);
                    let says = format!(
                        "when {name} opens, what carries the winding current from {} back to {}? Without a path the voltage can damage the switch",
                        w.name(low),
                        w.name(high)
                    );
                    let what = lack(Whose::Design, "the winding current path when {} opens", &name);
                    let to =
                        "declare the documented flyback path across the winding or switch, or fit a suitable suppressor. Use a diode only for one polarity, cathode to positive";
                    outputs.insert(j, change(lacking("flyback", name, [what], says), to));
                }
            }
        }
    }
    outputs.into_values().collect()
}
