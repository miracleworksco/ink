//! The volts across two or three pins, with every load a resistance of its volts over its amps.

use crate::row::{unidentified_source, unidentified_way};
use crate::world::World;
use crate::{Pin, same_pins};
use std::collections::{HashMap, HashSet};

/// What stands across a load.
pub struct Across {
    pub least: f64,
    pub most: f64,
    pub ac: bool,
    /// Copper all the way to one source: no load beside it changes that.
    pub straight: bool,
    /// Of dc on two pins, the first against the second: the least and the most.
    pub first: [f64; 2],
}

const NONE: Across = Across { least: 0.0, most: 0.0, ac: false, straight: false, first: [0.0; 2] };

/// None where it cannot be told: volts nobody said, too many loads of unknown amps, sources of two frequencies.
pub fn across(world: &World, pins: &[Pin]) -> Option<Across> {
    beside(world, pins, true)
}

/// The same without what draws on these pins themselves, if not `own`: what may come to it when it lets next to nothing through.
pub fn beside(world: &World, pins: &[Pin], own: bool) -> Option<Across> {
    let w = world.w;
    let copper = &world.copper;
    let node = |p: Pin| copper.net(p);
    if pins.iter().all(|&p| node(p) == node(pins[0])) {
        return Some(Across { straight: true, ..NONE });
    }
    // An unmarked pack can operate a coil. Neither its voltage nor its polarity is known.
    if unidentified_source(w, copper, pins).is_some() {
        return None;
    }
    // Straight on the pins of one source, there is nothing to solve.
    let on = |p: Pin, s: usize| w.sources[s].pins.iter().position(|&q| copper.same(p, q));
    for s in (0..w.sources.len()).filter(|&s| world.gives(s)) {
        let at: Vec<Option<usize>> = pins.iter().map(|&p| on(p, s)).collect();
        if at.iter().all(Option::is_some) && (0..at.len()).all(|i| (0..i).all(|j| at[i] != at[j])) {
            if world.fights(s) {
                return None;
            }
            let v = w.sources[s].volts?;
            let first = if at[0] == Some(0) { [v.0, v.1] } else { [-v.1, -v.0] };
            return Some(Across { least: v.0, most: v.1, ac: w.sources[s].ac, straight: true, first });
        }
    }
    // Every branch: a resistance between two nodes, or a source of volts between them, its phase in thirds of a turn.
    let Draws { mut branches, mut unknown, mut nodes } = draws(world, if own { &[] } else { pins });
    let mut sources: Vec<Drives> = vec![];
    for (s, source) in w.sources.iter().enumerate().filter(|(s, _)| world.gives(*s)) {
        // Keep unrated sources in the connectivity graph. They must never enter the voltage solve.
        let volts = source.volts.map_or(0.0, |v| v.1);
        if let [hot, back] = source.pins[..] {
            sources.push((node(hot), node(back), volts, 0.0, s));
        } else {
            sources.extend(source.pins.iter().enumerate().map(|(k, &p)| (node(p), nodes, volts / 3f64.sqrt(), k as f64 / 3.0, s)));
            nodes += 1;
        }
    }
    // With no other way from one pin to the other nothing drives it, whatever the volts are.
    if let [p, q] = pins {
        let loads = w.loads.iter().enumerate().filter(|(l, load)| !world.idle[*l] && !same_pins(&load.pins, pins));
        let mut links: Vec<(usize, usize)> = loads.flat_map(|(_, load)| load.pins.iter().skip(1).map(|&x| (node(load.pins[0]), node(x)))).collect();
        // (By way of a load too.)
        if unidentified_way(w, copper, pins, &links).is_some() {
            return None;
        }
        links.extend(copper.ohms.iter().map(|&(a, b, _)| (node(a), node(b))).chain(sources.iter().map(|s| (s.0, s.1))));
        let mut seen = vec![node(*p)];
        let mut i = 0;
        while i < seen.len() {
            links.iter().filter_map(|&(a, b)| if a == seen[i] { Some(b) } else { (b == seen[i]).then_some(a) }).collect::<Vec<_>>().into_iter().for_each(|m| {
                if !seen.contains(&m) {
                    seen.push(m)
                }
            });
            i += 1;
        }
        if !seen.contains(&node(*q)) {
            return Some(NONE);
        }
    }
    // Only what hangs together with the pins counts.
    let mut piece: Vec<usize> = pins.iter().map(|&p| node(p)).collect();
    let mut i = 0;
    while i < piece.len() {
        let links = branches.iter().map(|b| (b.0, b.1)).chain(sources.iter().map(|s| (s.0, s.1))).chain(unknown.iter().copied());
        let more: Vec<usize> = links.filter_map(|(a, b)| if a == piece[i] { Some(b) } else { (b == piece[i]).then_some(a) }).collect();
        more.into_iter().for_each(|m| {
            if !piece.contains(&m) {
                piece.push(m)
            }
        });
        i += 1;
    }
    let at: HashMap<usize, usize> = piece.iter().enumerate().map(|(i, &p)| (p, i)).collect();
    branches.retain(|b| at.contains_key(&b.0) && b.0 != b.1);
    sources.retain(|s| at.contains_key(&s.0));
    if sources.is_empty() {
        return Some(NONE);
    }
    if sources.iter().any(|s| world.fights(s.4) || w.sources[s.4].volts.is_none()) {
        return None;
    }
    unknown.retain(|u| at.contains_key(&u.0) && u.0 != u.1);
    if unknown.len() > 4 {
        return None;
    }
    // A linear network driven by one supply scales with it. With several independent
    // supplies the low end may even reverse the polarity, so leave that division open.
    let mut scale = 1.0;
    for s in &sources {
        if let Some(v) = w.sources[s.4].volts.filter(|v| v.0 != v.1) {
            if sources.iter().any(|o| o.4 != s.4) {
                return None;
            }
            scale = v.0 / v.1;
            break;
        }
    }
    let ac: Vec<usize> = sources.iter().filter(|s| w.sources[s.4].ac).map(|s| s.4).collect();
    let several = ac.iter().any(|s| *s != ac[0]);
    let ends: Vec<usize> = pins.iter().map(|&p| at[&node(p)]).collect();
    // A load of unknown amps lets through anything from nothing to all: each of them both ways.
    let (mut least, mut most, mut waves, mut first) = (f64::INFINITY, 0.0f64, false, [f64::INFINITY, f64::NEG_INFINITY]);
    for ways in 0..1usize << unknown.len() {
        let mut all = branches.clone();
        all.extend(unknown.iter().enumerate().map(|(k, u)| (u.0, u.1, if ways >> k & 1 == 1 { 1e-2 } else { 1e8 })));
        let (has, is_ac, dc) = solved(world, &all, &sources, &at, &ends)?;
        // Of two that both drive it nobody says how their waves stand to each other: what is nothing in step may be the sum of both.
        let alone = |of: usize| solved(world, &all, &sources.iter().map(|s| if s.4 == of { *s } else { (s.0, s.1, 0.0, s.3, s.4) }).collect::<Vec<_>>(), &at, &ends);
        if several && ac.iter().filter(|&&s| alone(s).is_some_and(|v| v.0 > 0.0)).collect::<HashSet<_>>().len() > 1 {
            return None;
        }
        (least, most, waves, first) = (least.min(has), most.max(has), waves || is_ac, [first[0].min(dc), first[1].max(dc)]);
    }
    if most > 0.0 && waves && several {
        return None;
    }
    least *= scale;
    first = [first[0].min(first[0] * scale), first[1].max(first[1] * scale)];
    Some(Across { least, most, ac: waves, straight: false, first })
}

/// What lets current through between two nodes, a net or the middle of three phases.
pub struct Draws {
    pub branches: Vec<(usize, usize, f64)>,
    /// Loads whose ohms nothing says.
    pub unknown: Vec<(usize, usize)>,
    /// One past the last node.
    pub nodes: usize,
}

/// Of all but the loads on `but`.
pub fn draws(world: &World, but: &[Pin]) -> Draws {
    let (w, node) = (world.w, |p: Pin| world.copper.net(p));
    let branches = world.copper.ohms.iter().map(|&(a, b, r)| (node(a), node(b), r)).collect();
    let mut all = Draws { branches, unknown: vec![], nodes: w.pins.len() };
    for (l, load) in w.loads.iter().enumerate() {
        if world.idle[l] || same_pins(&load.pins, but) || w.loads[..l].iter().any(|o| same_pins(&o.pins, &load.pins)) {
            continue;
        }
        let ohms = load.volts.zip(load.amps.filter(|_| load.typical.is_none())).filter(|(_, a)| *a > 0.0).map(|(v, a)| 0.5 * (v.0 + v.1) / a);
        match (&load.pins[..], ohms) {
            ([a, b], Some(r)) => all.branches.push((node(*a), node(*b), r)),
            (pins, Some(r)) => {
                all.branches.extend(pins.iter().map(|&p| (node(p), all.nodes, r / 3f64.sqrt())));
                all.nodes += 1;
            }
            ([a, b], None) => all.unknown.push((node(*a), node(*b))),
            (pins, None) => {
                all.unknown.extend(pins.iter().map(|&p| (node(p), all.nodes)));
                all.nodes += 1;
            }
        }
    }
    all
}

/// A source between two nodes: its volts, its phase in turns, and which it is.
type Drives = (usize, usize, f64, f64, usize);

/// Nodal analysis, with a row for each source; dc, and ac as the two parts of a phasor. The most volts between any two of `pins`,
/// and whether they are ac; and the dc of the first against the second.
fn solved(world: &World, branches: &[(usize, usize, f64)], sources: &[Drives], at: &HashMap<usize, usize>, pins: &[usize]) -> Option<(f64, bool, f64)> {
    let (size, parts) = (at.len() + sources.len(), 3);
    let mut m = vec![vec![0.0; size + parts]; size];
    for (a, b, r) in branches {
        let (a, b) = (at[a], at[b]);
        for (i, j) in [(a, b), (b, a)] {
            m[i][i] += 1.0 / r;
            m[i][j] -= 1.0 / r;
        }
    }
    for (k, (hot, back, volts, turn, s)) in sources.iter().enumerate() {
        let (row, hot, back) = (at.len() + k, at[hot], at[back]);
        m[row][hot] += 1.0;
        m[row][back] -= 1.0;
        m[hot][row] += 1.0;
        m[back][row] -= 1.0;
        let turn = turn * std::f64::consts::TAU;
        let of = if world.w.sources[*s].ac { [0.0, volts * turn.cos(), -volts * turn.sin()] } else { [*volts, 0.0, 0.0] };
        m[row][size..].copy_from_slice(&of);
    }
    let v = solve(m, size)?;
    let (mut has, mut ac) = (0.0, false);
    for (i, &p) in pins.iter().enumerate() {
        for &q in &pins[..i] {
            let d = |c: usize| v[p][c] - v[q][c];
            let (dc, wave) = (d(0).abs(), d(1).hypot(d(2)));
            if dc.hypot(wave) > has {
                (has, ac) = (dc.hypot(wave), wave > dc);
            }
        }
    }
    // A millivolt is what the open loads leak in the reckoning.
    let first = if let &[p, q] = pins { v[p][0] - v[q][0] } else { 0.0 };
    Some((if has < 1e-3 { 0.0 } else { has }, ac, if first.abs() < 1e-3 { 0.0 } else { first }))
}

/// Gauss, with a node whose potential nothing fixes put at 0. None where sources fight.
pub fn solve(mut m: Vec<Vec<f64>>, size: usize) -> Option<Vec<Vec<f64>>> {
    let width = m.first()?.len();
    let mut row_of = vec![usize::MAX; size];
    let mut row = 0;
    for c in 0..size {
        let pivot = (row..size).max_by(|&a, &b| m[a][c].abs().total_cmp(&m[b][c].abs())).filter(|&p| m[p][c].abs() > 1e-11);
        let Some(pivot) = pivot else { continue };
        m.swap(row, pivot);
        for r in 0..size {
            if r != row && m[r][c] != 0.0 {
                let f = m[r][c] / m[row][c];
                for x in c..width {
                    let y = m[row][x];
                    m[r][x] -= f * y;
                }
            }
        }
        row_of[c] = row;
        row += 1;
    }
    if m[row..].iter().any(|r| r[size..].iter().any(|x| x.abs() > 1e-6)) {
        return None;
    }
    let at = |c: usize| if row_of[c] == usize::MAX { vec![0.0; width - size] } else { m[row_of[c]][size..].iter().map(|x| x / m[row_of[c]][c]).collect() };
    Some((0..size).map(at).collect())
}
