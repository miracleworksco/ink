//! Amps that go by volts: what a supply gives by the volts on its input, and what a load takes by its own, as the points a maker publishes.
//!
//! A supply's curve is drawn as straight lines, and is read so. A load's is not: a converter takes its watts over its volts, which hangs below
//! the line between two points, so between them its amps are somewhere between theirs. Where nobody says the volts, all of the curve may be so.

use crate::flow::On;
use crate::world::World;
use crate::{Condition, Load, Pin, Volts, n};

/// By rising volts. Two at the same volts are a step.
pub type Curve = Vec<(f64, f64)>;

/// The least and the most it may be here, and by what volts.
pub struct Amps {
    pub least: f64,
    pub most: f64,
    pub by: Option<String>,
}

/// What source `s` gives, by the volts of the load that its `when` says it is on by.
pub fn gives(world: &World, s: usize) -> Option<Amps> {
    if let Some(row) = world.row(s) {
        // (None gives more than the least of them.)
        let all: Vec<Amps> = row.of.iter().map(|&s| gives(world, s)).collect::<Option<_>>()?;
        return all.into_iter().reduce(|a, b| Amps { least: a.least.min(b.least), most: a.most.min(b.most), by: a.by.or(b.by) });
    }
    let source = &world.w.sources[s];
    if source.curve.is_empty() {
        return source.amps.map(|amps| Amps { least: amps, most: amps, by: None });
    }
    let input = source.when.iter().find_map(|c| if let Condition::Powered(pins) = c { Some(&pins[..]) } else { None }).unwrap_or(&[]);
    let by = world.fed(&Load { pins: input.to_vec(), ..Load::default() });
    Some(here(world, &source.curve, input, &by, true))
}

/// What a load takes from the sources that may feed it. Behind a resistor nobody knows its volts.
pub fn takes(world: &World, load: &Load, by: &[(usize, On)], through_ohms: bool) -> Option<Amps> {
    if load.curve.is_empty() {
        return load.amps.map(|amps| Amps { least: amps, most: amps, by: None });
    }
    Some(here(world, &load.curve, &load.pins, if through_ohms { &[] } else { by }, false))
}

fn here(world: &World, curve: &Curve, pins: &[Pin], by: &[(usize, On)], straight: bool) -> Amps {
    let w = world.w;
    let volts: Option<Vec<Volts>> = by.iter().map(|(s, _)| world.source(*s).volts.filter(|_| !world.fights(*s))).collect();
    let volts = volts.filter(|v| !v.is_empty());
    let all = [Volts(curve[0].0, curve[curve.len() - 1].0)];
    let each: Vec<(f64, f64)> = volts.as_deref().unwrap_or(&all).iter().map(|v| between(curve, *v, straight)).collect();
    let (least, most) = each.into_iter().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).expect("there are volts");
    let mut said: Vec<String> = volts.iter().flatten().map(|v| if v.0 == v.1 { format!("{} V", n(v.0)) } else { format!("{} to {} V", n(v.0), n(v.1)) }).collect();
    said.dedup();
    // (A load is named beside what it takes.)
    let on = if straight { w.names(pins) } else { "it".into() };
    Amps { least, most, by: Some(if said.is_empty() { format!("by the volts on {on}, which nobody says") } else { format!("with {} on {on}", said.join(" or ")) }) }
}

/// The least and the most of it from some volts to others.
fn between(curve: &Curve, volts: Volts, straight: bool) -> (f64, f64) {
    let inside = curve.iter().filter(|p| volts.0 < p.0 && p.0 < volts.1).map(|p| (p.1, p.1));
    [volts.0, volts.1].map(|v| at(curve, v, straight)).into_iter().chain(inside).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).expect("it has two ends")
}

fn at(curve: &Curve, volts: f64, straight: bool) -> (f64, f64) {
    let volts = volts.clamp(curve[0].0, curve[curve.len() - 1].0);
    let (before, after) = (curve.iter().rfind(|p| p.0 < volts), curve.iter().find(|p| p.0 > volts));
    let on: Vec<f64> = curve.iter().filter(|p| p.0 == volts).map(|p| p.1).collect();
    let ends = |of: &[f64]| (of.iter().copied().fold(f64::INFINITY, f64::min), of.iter().copied().fold(0.0, f64::max));
    match (before, after) {
        // (At a step a supply is sure of no more than the lower side.)
        _ if !on.is_empty() => {
            if straight {
                (ends(&on).0, ends(&on).0)
            } else {
                ends(&on)
            }
        }
        (Some(a), Some(b)) if straight => {
            let amps = a.1 + (b.1 - a.1) * (volts - a.0) / (b.0 - a.0);
            (amps, amps)
        }
        (Some(a), Some(b)) => ends(&[a.1, b.1]),
        _ => unreachable!("it lies between the first and the last"),
    }
}
