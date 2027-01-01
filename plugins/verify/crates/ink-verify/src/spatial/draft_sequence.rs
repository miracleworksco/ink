//! An order to put an assembly together in, found by taking it apart.
//!
//! Units are what goes together before this starts: a bought unit's bodies, a named subassembly, the pieces of one thing
//! that bends. One, the base, never moves.
//!
//! Each round, every unit with a straight way off everything still there comes off. Taking parts away never stops a way
//! that was clear, so all of a round's may, in any order, and no choice made here strands a part another would free.
//! When none can go straight, one may turn: out by its own length, or as far as it goes, and on in moves of its own size to
//! where a way is clear.
//! When none can go like that, what bends is taken off, its way not looked at: so it goes on before what would close it in.
//! A cable tie is cut off before the wires it holds, so it goes on after them.
//! When none can go alone, who stops whom along one direction is a graph, and a set of units nothing outside it stops
//! lifts off as one: the smallest is a strongly connected component no edge leaves (Wilson and Latombe, "Geometric
//! reasoning about mechanical assembly", 1994). It is a bench assembly, and its own order is found the same way. When
//! no set can go either, the unit or the set that needs the least force is forced, no further than the thinner part gives,
//! and the step says past what and by how much. What is left then is what stops the rest.
//!
//! What was only seen clear at points is asked of the prover again, for longer. A block it finds sends the search round
//! again, so an order found is one nothing is known to stop. Every move is straight and every part rigid.

use super::free_directions::{FreeDirectionsOptions, candidates, exit_travel, names, prefer_rank, resolve, union_aabb, unit};
use super::retention::bought_units;
use crate::fastener::FastenerKind;
use crate::movement::{Answer, FIRST_EVALS, Leg, Movement};
use crate::scene::AssemblyScene;
use crate::types::{Aabb, PrecisionPreset, SequenceStepSpec, SweptPath};
use ink::v3::dot;
use ink_core::V3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How many places a part that cannot go straight is tried from.
const PLACES: usize = 40;
/// Evaluations the prover may spend in the end on one pair of a way found, or on one no point traced can speak for.
const LAST_EVALS: usize = 200_000;
/// Parts that need no more than this times the least force of any are forced in one round.
const AS_LITTLE: f64 = 1.25;

/// Parts that move together as one rigid unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubassemblyGroup {
    pub name: String,
    pub parts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftSequenceOptions {
    /// Parts that never move. Empty: the unit with the largest bounding box.
    pub base_parts: Vec<String>,
    pub subassemblies: Vec<SubassemblyGroup>,
    pub precision: PrecisionPreset,
    pub min_clearance_mm: f64,
    /// Ways off to favour, best first (e.g. `[0, 0, 1]` for top-down assembly).
    pub prefer_axes: Vec<V3>,
    pub include_local_axes: bool,
    pub exit_margin_mm: f64,
    /// When to stop and say what was found, seconds.
    pub limit_s: f64,
}

impl Default for DraftSequenceOptions {
    fn default() -> Self {
        let fd = FreeDirectionsOptions::default();
        Self {
            base_parts: Vec::new(),
            subassemblies: Vec::new(),
            precision: fd.precision,
            min_clearance_mm: fd.min_clearance_mm,
            prefer_axes: Vec::new(),
            include_local_axes: fd.include_local_axes,
            exit_margin_mm: fd.exit_margin_mm,
            limit_s: 180.0,
        }
    }
}

/// A part in the way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub part: String,
    /// How far the two overlap on the way, mm (an estimate). None where `why` says there is no such number.
    pub depth_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// One step of the build order: place `parts` by running `path` backwards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftStep {
    /// Build order, from 0.
    pub step: usize,
    pub unit: String,
    pub parts: Vec<String>,
    pub direction_label: String,
    /// Withdrawal path from the assembled pose (as [`crate::sequence::check_sequence`] takes it).
    pub path: SweptPath,
    /// Every part of the way is proven clear, but for what the design states.
    pub proven: bool,
    /// What it is forced past, deepest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forced: Vec<Past>,
    /// It bends into place, and its way on was not checked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bends: bool,
    /// The order this bench assembly itself goes together in, on its first part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<DraftStep>,
}

/// A unit no straight moves take off, and the way it goes furthest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stuck {
    pub unit: String,
    pub parts: Vec<String>,
    /// The part it is left on.
    pub on: String,
    pub direction_label: String,
    /// How far it goes that way before it is stopped, mm.
    pub goes_mm: f64,
    /// What stops it that way, deepest first.
    pub stopped_by: Vec<Past>,
    /// Something is proven or seen to stop every way it was tried. If not, whether it is stuck is not known.
    pub settled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftSequenceResult {
    /// An order was found for every part, with none forced and none left unchecked.
    pub complete: bool,
    /// - `proven`: every step is.
    /// - `found`: an order, some of it only seen clear at the points traced.
    /// - `incomplete`: an order, but for what bends, which was not checked, or what could not be settled.
    /// - `forced`: an order, some of its steps only by force.
    /// - `stuck`: an order for the rest, and what stops these.
    /// - `stopped`: out of time, and what was found.
    pub status: String,
    pub summary: String,
    pub base_parts: Vec<String>,
    pub base_auto_selected: bool,
    pub steps: Vec<DraftStep>,
    pub stuck: Vec<Stuck>,
    /// The parts that snap into their panel, as their makers say, where nothing but that panel is in the way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snaps_in: Vec<String>,
    /// Steps, those of bench assemblies included. The next three count different ones of them.
    pub n_steps: usize,
    pub n_forced: usize,
    pub n_not_checked: usize,
    pub n_not_proven: usize,
    pub min_clearance_mm: f64,
    pub wall_ms: f64,
}

impl DraftSequenceResult {
    /// Every part has a step, if only by force or unchecked.
    pub fn covers_all(&self) -> bool {
        self.stuck.is_empty() && self.status != "stopped"
    }

    /// The build order as steps for [`crate::sequence::check_sequence`] (the base is unnamed, so it is in place from the
    /// start). A bench assembly is one step.
    pub fn to_sequence_specs(&self) -> Vec<SequenceStepSpec> {
        self.steps
            .iter()
            .map(|s| SequenceStepSpec {
                step_id: Some(s.unit.clone()),
                parts: s.parts.clone(),
                path: s.path.clone(),
                sliding: Vec::new(),
                tool_checks: Vec::new(),
                min_clearance_mm: Some(self.min_clearance_mm),
            })
            .collect()
    }
}

struct Unit {
    name: String,
    ids: Vec<usize>,
    aabb: Aabb,
    /// Its ways off, of [`Search::dirs`].
    dirs: Vec<usize>,
    bends: bool,
}

struct Search<'a> {
    moves: Movement<'a>,
    scene: &'a AssemblyScene,
    opts: &'a DraftSequenceOptions,
    units: Vec<Unit>,
    dirs: Vec<(String, V3)>,
    /// The world's axes, of `dirs`.
    world: Vec<usize>,
    until: Instant,
    late: AtomicBool,
    /// What stopped each way a unit was tried by, straight off or round about, when it had none: while all of it is there
    /// the unit still has none.
    held: Mutex<FxHashMap<(usize, bool), Vec<usize>>>,
}

/// A way off: what it is called, and its legs.
type Found = (String, Vec<Leg>);

/// One unit or set of units that comes off.
struct Off {
    units: Vec<usize>,
    /// The one of them the others are built on.
    first: usize,
    label: String,
    /// None for what bends.
    legs: Vec<Leg>,
    forced: Vec<Past>,
    /// What it leaves behind.
    left: Vec<usize>,
    /// How it comes apart itself.
    bench: Vec<Off>,
}

/// Find an order for `scene`, and what stops the parts it finds none for.
pub fn draft_sequence(scene: &AssemblyScene, opts: &DraftSequenceOptions) -> Result<DraftSequenceResult, String> {
    let started = Instant::now();
    let fd = FreeDirectionsOptions {
        include_local_axes: opts.include_local_axes,
        prefer_axes: opts.prefer_axes.clone(),
        precision: opts.precision,
        min_clearance_mm: opts.min_clearance_mm,
        exit_margin_mm: opts.exit_margin_mm,
        ..FreeDirectionsOptions::default()
    };
    super::free_directions::validate(&fd)?;
    if let Some(p) = scene.parts.iter().find(|p| !scene.shapes[p.shape_id].bounds_proven) {
        return Err(format!("part '{}' has no certified bounding box, so no way off it ends", p.name));
    }
    let moves = Movement::new(scene, opts.precision, opts.min_clearance_mm);

    let mut dirs: Vec<(String, V3)> = Vec::new();
    let mut index = |label: String, d: V3| {
        dirs.iter().position(|(_, e)| dot(*e, d) > super::free_directions::DEDUP_COS_TOL).unwrap_or_else(|| {
            dirs.push((label, d));
            dirs.len() - 1
        })
    };
    let units: Vec<Unit> = groups(scene, opts)?
        .into_iter()
        .map(|(name, ids, bends)| {
            let axis = |k: usize| scene.parts[k].pose.apply_vec([0.0, 0.0, 1.0]);
            // A screw or a nut goes along its own axis, and nowhere else.
            let turns =
                |k: usize| scene.parts[k].fastener.as_ref().is_some_and(|f| matches!(f.kind, FastenerKind::Screw | FastenerKind::Nut)) || scene.loose.iter().any(|l| l.part == k);
            let ways = match ids[..] {
                [k] if turns(k) => [("local+Z", 1.0), ("local-Z", -1.0)].iter().filter_map(|&(l, s)| Some((l.to_string(), unit(axis(k).map(|x| s * x))?))).collect(),
                _ => candidates(scene, &[lead(scene, &ids)], &fd),
            };
            Unit { name, aabb: union_aabb(scene, &ids), dirs: ways.into_iter().map(|(l, d)| index(l, d)).collect(), ids, bends }
        })
        .collect();
    let world = FreeDirectionsOptions { include_local_axes: false, ..fd };
    let world = candidates(scene, &[], &world).into_iter().map(|(l, d)| index(l, d)).collect();

    let base: Vec<usize> = if opts.base_parts.is_empty() {
        let rigid = units.iter().any(|u| !u.bends);
        (0..units.len()).filter(|&u| !(rigid && units[u].bends)).max_by(|&a, &b| units[a].aabb.volume().total_cmp(&units[b].aabb.volume()).then(b.cmp(&a))).into_iter().collect()
    } else {
        let named = resolve(scene, &opts.base_parts, "base")?;
        (0..units.len()).filter(|&u| units[u].ids.iter().any(|k| named.contains(k))).collect()
    };
    // The call's own limit, where a caller set one, leaves a second to answer in.
    let call = ink_lang::command::limit().map(|at| at - 1.0 - SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |now| now.as_secs_f64()));
    let until = started + Duration::from_secs_f64(call.map_or(opts.limit_s, |s| s.min(opts.limit_s)).max(0.0));
    let search = Search { moves, scene, opts, units, dirs, world, until, late: AtomicBool::new(false), held: Mutex::default() };
    let (off, stuck) = loop {
        let found = search.order((0..search.units.len()).collect(), &base);
        if !search.disproved(&found.0) {
            break found;
        }
    };
    let steps = search.steps(&off);

    let (mut n_steps, mut n_forced, mut n_not_checked, mut n_not_proven) = (0, 0, 0, 0);
    count(&steps, &mut |s| {
        n_steps += 1;
        n_forced += usize::from(!s.forced.is_empty());
        n_not_checked += usize::from(s.bends);
        n_not_proven += usize::from(!s.proven && !s.bends && s.forced.is_empty());
    });
    let late = search.late.load(Ordering::Relaxed);
    let status = match () {
        _ if late => "stopped",
        _ if stuck.iter().any(|s| s.settled) => "stuck",
        _ if n_forced > 0 => "forced",
        _ if n_not_checked > 0 || !stuck.is_empty() => "incomplete",
        _ if n_not_proven > 0 => "found",
        _ => "proven",
    };
    let mut summary = match status {
        "stopped" => format!("out of time after {:.0} s, {n_steps} step(s) found, from the last back: what is not proven may yet be stopped", started.elapsed().as_secs_f64()),
        "stuck" => format!("an order for all but {} unit(s), {n_steps} step(s): straight moves only, so what turns or snaps off is stuck too", stuck.len()),
        "proven" => format!("a proven order, {n_steps} step(s)"),
        "incomplete" if !stuck.is_empty() => format!("an order for all but {} unit(s), {n_steps} step(s): whether those are stuck is not known", stuck.len()),
        _ => format!("an order, {n_steps} step(s)"),
    };
    for (n, what) in [(n_forced, "forced"), (n_not_checked, "not checked, as they bend"), (n_not_proven, "seen clear at points, not proven")] {
        if n > 0 {
            summary += &format!("; {n} {what}");
        }
    }
    let halves: Vec<&str> = scene.loose.iter().filter(|l| l.without.is_some()).map(|l| scene.parts[l.on].name.as_str()).collect();
    if !halves.is_empty() && !steps.is_empty() {
        summary += &format!("; what the two halves of {} share is taken as the rear's: Ink does not look for a catch between them", halves.join(", "));
    }
    let snaps_in = search.snaps_in(&off, &stuck, &base);
    if !snaps_in.is_empty() {
        // Not that this step is the maker's: a panel ten times as thick, or with no hole, stops it as well.
        let said = snaps_in.iter().map(|name| {
            let panel = scene.parts.iter().find(|p| p.name == *name).and_then(|p| p.snaps_in?.1);
            let panel = panel.map_or("its panel".into(), |[lo, hi]| format!("a panel {} to {} mm thick", hundredths(lo), hundredths(hi)));
            format!("{name} snaps into {panel}, as its maker says")
        });
        let said = said.collect::<Vec<_>>().join("; ");
        summary += &format!("; {said}: Ink tries neither the snap, nor whether this panel and its hole suit it");
    }
    if opts.min_clearance_mm == 0.0 && scene.contact_pairs.values().any(|pair| !pair.sweep_terms.is_empty()) {
        summary += crate::swept::CONTACT_NOTE;
    }
    Ok(DraftSequenceResult {
        complete: matches!(status, "proven" | "found"),
        status: status.into(),
        summary,
        base_parts: base.iter().flat_map(|&u| names(scene, &search.units[u].ids)).collect(),
        base_auto_selected: opts.base_parts.is_empty(),
        steps,
        stuck,
        snaps_in,
        n_steps,
        n_forced,
        n_not_checked,
        n_not_proven,
        min_clearance_mm: opts.min_clearance_mm,
        wall_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Two decimals at most: 1.52, 1.8, 3.
fn hundredths(mm: f64) -> f64 {
    (mm * 100.0).round() / 100.0
}

/// A unit's name, its parts, and whether it bends.
type Named = (String, Vec<usize>, bool);

/// The largest part of a unit.
fn lead(scene: &AssemblyScene, ids: &[usize]) -> usize {
    let size = |k: usize| scene.parts[k].world_aabb.volume();
    ids.iter().copied().max_by(|&a, &b| size(a).total_cmp(&size(b)).then(b.cmp(&a))).expect("not empty")
}

fn groups(scene: &AssemblyScene, opts: &DraftSequenceOptions) -> Result<Vec<Named>, String> {
    let n = scene.parts.len();
    let mut units: Vec<Named> = Vec::new();
    let mut named = vec![false; n];
    for g in &opts.subassemblies {
        if g.name.is_empty() {
            return Err("a subassembly needs a name".into());
        }
        if units.iter().any(|(name, ..)| *name == g.name) || scene.name_to_index.contains_key(&g.name) {
            return Err(format!("subassembly name '{}' is already a unit or part name", g.name));
        }
        let ids = resolve(scene, &g.parts, &format!("subassembly '{}'", g.name))?;
        for &i in &ids {
            if std::mem::replace(&mut named[i], true) {
                return Err(format!("part '{}' is in two subassemblies", scene.parts[i].name));
            }
        }
        units.push((g.name.clone(), ids, false));
    }
    let mut under: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
    for k in (0..n).filter(|&k| !named[k] && (scene.parts[k].flexible_cable || scene.parts[k].tie || scene.parts[k].link_of.is_some())) {
        // A cable chain is its links, of one kind or two in turn.
        if let Some(chain) = &scene.parts[k].link_of {
            under.entry(chain).or_default().push(k);
            continue;
        }
        let name = scene.parts[k].name.as_str();
        // Pieces of one assembly are one belt or tube. A cable is a body of its own, and so is a tie.
        let whole = name.rsplit_once('/').map_or(name, |(parent, _)| parent);
        let pieces = |j: &usize| !scene.parts[k].tie && scene.parts[*j].shape_id == scene.parts[k].shape_id && scene.parts[*j].name.rsplit_once('/').map(|x| x.0) == Some(whole);
        let key = if (0..n).filter(pieces).nth(1).is_some() { whole } else { name };
        under.entry(key).or_default().push(k);
    }
    for (name, ids) in under {
        ids.iter().for_each(|&k| named[k] = true);
        units.push((name.to_string(), ids, true));
    }
    // One that a named subassembly splits is the caller's to order, and one that is the whole model is asked about for its
    // own parts.
    for ids in bought_units(scene, true).into_iter().filter(|ids| ids.len() < n) {
        if let Some((whole, _)) = scene.parts[ids[0]].name.rsplit_once('/')
            && !ids.iter().any(|&k| named[k])
        {
            ids.iter().for_each(|&k| named[k] = true);
            units.push((whole.to_string(), ids, false));
        }
    }
    units.extend((0..n).filter(|&k| !named[k]).map(|k| (scene.parts[k].name.clone(), vec![k], false)));
    Ok(units)
}

impl Search<'_> {
    fn out_of_time(&self) -> bool {
        if Instant::now() > self.until {
            self.late.store(true, Ordering::Relaxed);
        }
        self.late.load(Ordering::Relaxed)
    }

    fn ask(&self, u: usize, v: usize, leg: &Leg, give: f64) -> Answer {
        if self.out_of_time() {
            return Answer::Unknown;
        }
        let ask = |evals| self.moves.ask(&self.units[u].ids, &self.units[v].ids, leg, give, evals);
        match ask(FIRST_EVALS) {
            Answer::Unknown => ask(LAST_EVALS),
            known => known,
        }
    }

    /// Does `v` stop `u`, as far as is known, by more than `give` mm?
    fn stops(&self, u: usize, v: usize, leg: &Leg, give: f64) -> bool {
        !matches!(self.ask(u, v, leg, give), Answer::Clear { .. })
    }

    /// `left` but for `u`: what stopped it before first, then the nearest. What stops a part is nearly always what it touches.
    fn near(&self, u: usize, left: &[usize], round: bool) -> Vec<usize> {
        let held = self.held.lock().expect("no panic holds it").get(&(u, round)).cloned().unwrap_or_default();
        let mut near: Vec<(f64, usize)> = left.iter().filter(|&&v| v != u).map(|&v| (self.units[u].aabb.gap_down(&self.units[v].aabb), v)).collect();
        near.sort_by(|a, b| held.contains(&b.1).cmp(&held.contains(&a.1)).then(a.0.total_cmp(&b.0)).then(a.1.cmp(&b.1)));
        near.into_iter().map(|(_, v)| v).collect()
    }

    /// `way` of `u` past all that is left, unless what it was last held by still is. `way` is given a test of a leg, and one of how
    /// far it goes along one before anything stops it, mm, short of that by a hair.
    fn free(&self, u: usize, left: &[usize], round: bool, way: impl Fn(&(dyn Fn(&Leg) -> bool + Sync), &(dyn Fn(&Leg) -> f64 + Sync)) -> Option<Found>) -> Option<Found> {
        if self.held.lock().expect("no panic holds it").get(&(u, round)).is_some_and(|by| by.iter().all(|v| left.contains(v))) {
            return None;
        }
        let near = self.near(u, left, round);
        // What stopped it so far, the last first: likely what stops it next.
        let by: Mutex<Vec<usize>> = Mutex::default();
        let test = |leg: &Leg| {
            let last = by.lock().expect("no panic holds it").clone();
            let stop = last.iter().chain(near.iter().filter(|v| !last.contains(v))).copied().find(|&v| self.stops(u, v, leg, 0.0));
            if let Some(v) = stop {
                let mut by = by.lock().expect("no panic holds it");
                by.retain(|&w| w != v);
                by.insert(0, v);
            }
            stop.is_none()
        };
        let reach = |leg: &Leg| {
            // Any of these that goes may let it further.
            let stops = near.iter().filter_map(|&v| match self.ask(u, v, leg, 0.0) {
                Answer::Clear { .. } => None,
                Answer::Blocked { after, .. } => Some((v, after - 10.0 * self.opts.precision.tol_mm())),
                Answer::Unknown => Some((v, 0.0)),
            });
            let mut least = leg.length;
            for (v, after) in stops.collect::<Vec<_>>() {
                least = least.min(after);
                let mut by = by.lock().expect("no panic holds it");
                if !by.contains(&v) {
                    by.push(v);
                }
            }
            least
        };
        let found = way(&test, &reach);
        if found.is_none() && !self.out_of_time() {
            self.held.lock().expect("no panic holds it").insert((u, round), by.into_inner().expect("no panic holds it"));
        }
        found
    }

    fn away(&self, dir: usize) -> Leg {
        Leg::away(self.dirs[dir].1)
    }

    /// What stops `set` along `dir`, deepest first.
    fn past(&self, set: &[usize], left: &[usize], dir: usize) -> Vec<Past> {
        let leg = self.away(dir);
        let stop = |&v: &usize| {
            let by: Vec<(usize, Answer)> = set.iter().map(|&u| (u, self.ask(u, v, &leg, 0.0))).filter(|(_, a)| !matches!(a, Answer::Clear { .. })).collect();
            let ids = &self.units[v].ids;
            let deep = |&(u, a): &(usize, Answer)| match a {
                Answer::Unknown => Err("whether it does is not settled"),
                _ => self.moves.overlap(&self.units[u].ids, ids, &leg),
            };
            let depth = by.iter().map(deep).reduce(|a, b| Ok(a?.max(b?)))?;
            Some(Past { part: self.units[v].name.clone(), depth_mm: depth.ok(), why: depth.err().map(str::to_string) })
        };
        let mut out: Vec<Past> = left.iter().filter(|v| !set.contains(v)).filter_map(stop).collect();
        let deep = |p: &Past| p.depth_mm.unwrap_or(f64::INFINITY);
        out.sort_by(|a, b| deep(b).total_cmp(&deep(a)).then(a.part.cmp(&b.part)));
        out
    }

    /// Take `set` apart down to `base`: what comes off, the first last, and what would not. A bench assembly is taken
    /// apart while the rest goes on.
    fn order(&self, set: Vec<usize>, base: &[usize]) -> (Vec<Off>, Vec<Stuck>) {
        std::thread::scope(|scope| {
            let mut left = set;
            let mut all = Vec::new();
            while left.len() > base.len() && !self.out_of_time() {
                let ways: [&dyn Fn() -> Vec<Off>; 5] = [
                    &|| self.singles(&left, base, |u| self.straight(u, &left)),
                    &|| self.singles(&left, base, |u| if self.units[u].bends { None } else { self.free(u, &left, true, |clear, reach| self.round(u, clear, reach)) }),
                    &|| self.bent(&left, base),
                    &|| self.set_off(&left, base, 0.0),
                    &|| self.forced(&left, base),
                ];
                let off = ways.iter().map(|way| way()).find(|off| !off.is_empty()).unwrap_or_default();
                if self.out_of_time() || off.is_empty() {
                    break;
                }
                for mut o in off {
                    left.retain(|u| !o.units.contains(u));
                    o.left = left.clone();
                    o.first = self.largest(&o.units);
                    let (units, first) = (o.units.clone(), o.first);
                    let bench = (units.len() > 1).then(|| scope.spawn(move || self.order(units, &[first])));
                    all.push((o, bench));
                }
            }
            let on = base.first().map_or(String::new(), |&u| self.units[u].name.clone());
            let mut stuck: Vec<Stuck> = left.par_iter().filter(|u| !base.contains(u)).map(|&u| self.stuck(u, &left, &on)).collect();
            let off = all.into_iter().rev().map(|(mut o, bench)| {
                if let Some(bench) = bench {
                    let (bench, more) = bench.join().expect("a search does not panic");
                    o.bench = bench;
                    stuck.extend(more);
                }
                o
            });
            let off = off.collect();
            // What was not looked at to the end is not said to stop anything.
            if self.out_of_time() {
                stuck.clear();
            }
            (off, stuck)
        })
    }

    fn largest(&self, units: &[usize]) -> usize {
        let size = |u: usize| self.units[u].aabb.volume();
        units.iter().copied().max_by(|&a, &b| size(a).total_cmp(&size(b)).then(b.cmp(&a))).expect("not empty")
    }

    fn off(&self, units: Vec<usize>, label: String, legs: Vec<Leg>, forced: Vec<Past>) -> Off {
        Off { first: units[0], units, label, legs, forced, left: Vec::new(), bench: Vec::new() }
    }

    /// Every unit `way` finds a way off for, the smallest first.
    fn singles(&self, left: &[usize], base: &[usize], way: impl Fn(usize) -> Option<Found> + Sync) -> Vec<Off> {
        let found = |&u: &usize| way(u).map(|(label, legs)| self.off(vec![u], label, legs, Vec::new()));
        let mut off: Vec<Off> = left.par_iter().filter(|u| !base.contains(u)).filter_map(found).collect();
        let size = |o: &Off| self.units[o.units[0]].aabb.volume();
        off.sort_by(|a, b| size(a).total_cmp(&size(b)).then_with(|| self.units[a.units[0]].name.cmp(&self.units[b.units[0]].name)));
        off
    }

    /// Straight away from all that is left: the way favoured, then the shortest.
    fn straight(&self, u: usize, left: &[usize]) -> Option<Found> {
        let rest = self.bounds(left, &[u]);
        let far = |d: usize| exit_travel(&self.units[u].aabb, &rest, self.dirs[d].1, self.opts.exit_margin_mm);
        let rank = |d: usize| prefer_rank(self.dirs[d].1, &self.opts.prefer_axes);
        let mut dirs = self.units[u].dirs.clone();
        dirs.sort_by(|&a, &b| rank(a).cmp(&rank(b)).then(far(a).total_cmp(&far(b))));
        self.free(u, left, false, |clear, _| dirs.iter().copied().find(|&d| clear(&self.away(d))).map(|d| (self.dirs[d].0.clone(), vec![self.away(d)])))
    }

    /// Out by its own length, or as far as it goes, then on by moves of its own size until some way straight out is clear.
    fn round(&self, u: usize, clear: &(dyn Fn(&Leg) -> bool + Sync), reach: &(dyn Fn(&Leg) -> f64 + Sync)) -> Option<Found> {
        let aabb = &self.units[u].aabb;
        let size: V3 = std::array::from_fn(|k| aabb.hi[k] - aabb.lo[k]);
        // Where it has been, and how it got there.
        let mut at: Vec<(V3, Vec<(usize, Leg)>)> = vec![([0.0; 3], Vec::new())];
        let mut next = 0;
        while let Some((from, legs)) = at.get(next).cloned() {
            next += 1;
            let been = |to: &V3, at: &[(V3, Vec<(usize, Leg)>)]| at.iter().any(|(p, _)| (0..3).all(|k| (p[k] - to[k]).abs() < 0.5 * size[k]));
            let (dirs, full) = (if legs.is_empty() { &self.units[u].dirs } else { &self.world }, at.len() == PLACES);
            let tried = dirs.par_iter().map(|&d| {
                let dir = self.dirs[d].1;
                let out = Leg { from, dir, length: f64::INFINITY };
                let mut on = Leg { length: (0..3).map(|k| dir[k].abs() * size[k]).sum(), ..out };
                // A connector drawn out of its hole into a box may have less room than its own length, and need less.
                if legs.is_empty() && !clear(&on) {
                    on.length = reach(&on);
                    if on.length < 0.5 * size.iter().copied().fold(f64::INFINITY, f64::min) {
                        return None;
                    }
                }
                let to: V3 = std::array::from_fn(|k| from[k] + on.length * dir[k]);
                let leg = if !legs.is_empty() && clear(&out) { Some(out) } else { (!full && !been(&to, &at) && clear(&on)).then_some(on) };
                leg.map(|leg| (d, leg, to))
            });
            for (d, leg, to) in tried.collect::<Vec<_>>().into_iter().flatten() {
                let way: Vec<(usize, Leg)> = legs.iter().copied().chain([(d, leg)]).collect();
                if leg.length.is_infinite() {
                    let label = way.iter().map(|(d, _)| self.dirs[*d].0.as_str()).collect::<Vec<_>>().join(", then ");
                    return Some((label, way.into_iter().map(|(_, leg)| leg).collect()));
                }
                if at.len() < PLACES && !been(&to, &at) {
                    at.push((to, way));
                }
            }
        }
        None
    }

    /// Of what bends and has no way off as it lies, the ties if there are any, what the fewest units are in the way of.
    fn bent(&self, left: &[usize], base: &[usize]) -> Vec<Off> {
        let mut bent: Vec<usize> = left.iter().copied().filter(|u| self.units[*u].bends && !base.contains(u)).collect();
        let tie = |u: &usize| self.units[*u].ids.iter().all(|&k| self.scene.parts[k].tie);
        if bent.iter().any(tie) {
            bent.retain(tie);
        }
        let closed = |&u: &usize| {
            let near = self.near(u, left, false);
            let stops = |least: usize, &d: &usize| near.iter().filter(|&&v| self.stops(u, v, &self.away(d), 0.0)).take(least).count();
            self.units[u].dirs.iter().fold(usize::MAX, stops)
        };
        let closed: Vec<usize> = bent.par_iter().map(closed).collect();
        let least = closed.iter().copied().min();
        bent.into_iter().zip(closed).filter(|(_, n)| Some(*n) == least).map(|(u, _)| self.off(vec![u], "+Z".into(), Vec::new(), Vec::new())).collect()
    }

    /// The smallest sets of units nothing outside stops along some direction by more than `give`, mm. A thread is not left
    /// by lifting off it.
    fn set_off(&self, left: &[usize], base: &[usize], give: f64) -> Vec<Off> {
        let stops = |u: usize, v: usize, d: usize| self.moves.threaded(&self.units[u].ids, &self.units[v].ids) || self.stops(u, v, &self.away(d), give);
        let place: FxHashMap<usize, usize> = left.iter().enumerate().map(|(i, &u)| (u, i)).collect();
        let near: Vec<Vec<usize>> = left.par_iter().map(|&u| self.near(u, left, false).into_iter().map(|v| place[&v]).collect()).collect();
        // The size of the smallest found along any direction so far. What stops a larger one only adds to it.
        let least = AtomicUsize::new(usize::MAX);
        let along = |&d: &usize| {
            // What stops each is asked for one at a time, and no further once it leads to the base or to a set that may
            // itself come off.
            let mut on: Vec<Vec<usize>> = vec![Vec::new(); left.len()];
            let mut asked = vec![0; left.len()];
            let mut stays: Vec<bool> = left.iter().map(|u| base.contains(u)).collect();
            // A way off a set is one of the world's or of one of its own units: no other is asked about.
            let owns: Vec<bool> = left.iter().map(|&u| self.world.contains(&d) || self.units[u].dirs.contains(&d)).collect();
            loop {
                while let Some(i) = (0..left.len()).find(|&i| !stays[i] && on[i].iter().any(|&j| stays[j])) {
                    stays[i] = true;
                }
                let mut sets = components(&on);
                // What a unit whose way this is hangs on, and what that does.
                let mut hangs: Vec<usize> = (0..left.len()).filter(|&i| owns[i] && !stays[i]).collect();
                let mut seen = owns.clone();
                while let Some(i) = hangs.pop() {
                    hangs.extend(on[i].iter().filter(|&&j| !std::mem::replace(&mut seen[j], true)));
                }
                sets.retain(|c| c.iter().all(|&i| seen[i] && !stays[i] && on[i].iter().all(|j| c.contains(j))));
                let (mut known, open): (Vec<_>, Vec<_>) = sets.into_iter().partition(|c| c.iter().all(|&i| asked[i] == near[i].len()));
                known.retain(|c| c.iter().any(|&i| owns[i]));
                let best = known.iter().map(Vec::len).min().unwrap_or(usize::MAX);
                // Others as small as the smallest are asked for too, or which are found would hang on who asked first.
                let most = least.fetch_min(best, Ordering::Relaxed).min(best);
                let ask: Vec<usize> = open.into_iter().filter(|c| c.len() <= most).flatten().collect();
                if ask.is_empty() {
                    let sets = known.into_iter().filter(|c| c.len() == best).map(|c| c.into_iter().map(|i| left[i]).collect());
                    return (best, d, sets.collect::<Vec<Vec<usize>>>());
                }
                let next = |&i: &usize| (i, (asked[i]..near[i].len()).find(|&k| stops(left[i], left[near[i][k]], d)));
                for (i, k) in ask.par_iter().map(next).collect::<Vec<_>>() {
                    on[i].extend(k.map(|k| near[i][k]));
                    asked[i] = k.map_or(near[i].len(), |k| k + 1);
                }
            }
        };
        // Of the smallest, the way favoured, then the shortest.
        let first = |(size, d, sets): &(usize, usize, Vec<Vec<usize>>)| {
            let set = sets[0].iter().fold(Aabb::empty(), |all, &u| all.union(&self.units[u].aabb));
            (*size, prefer_rank(self.dirs[*d].1, &self.opts.prefer_axes), exit_travel(&set, &self.bounds(left, &sets[0]), self.dirs[*d].1, self.opts.exit_margin_mm))
        };
        // The world's ways, or else the axes of a joint that stands askew: ones two units have.
        let mut own: Vec<usize> = left.iter().flat_map(|&u| self.units[u].dirs.iter().copied()).filter(|d| !self.world.contains(d)).collect();
        own.sort_unstable();
        let mut askew: Vec<usize> = own.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0]).collect();
        askew.dedup();
        let ways = |dirs: &[usize]| dirs.par_iter().map(along).filter(|b| !b.2.is_empty()).map(|b| (first(&b), b)).collect::<Vec<_>>();
        let found = Some(ways(&self.world)).filter(|found| !found.is_empty()).unwrap_or_else(|| ways(&askew));
        let best = found.into_iter().min_by(|(a, _), (b, _)| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        let Some((_, (_, d, sets))) = best else { return Vec::new() };
        sets.into_iter().map(|set| (self.past(&set, left, d), set)).map(|(past, set)| self.off(set, self.dirs[d].0.clone(), vec![self.away(d)], past)).collect()
    }

    /// What comes off with the least force: units, none past another of them, or a set where no unit can alone.
    fn forced(&self, left: &[usize], base: &[usize]) -> Vec<Off> {
        let most = |p: &[Past]| p.first().and_then(|p| p.depth_mm).unwrap_or(0.0);
        let gives = |u: usize, near: &[usize], d: usize, give: f64| near.iter().all(|&v| !self.stops(u, v, &self.away(d), give));
        // Asked at any force first: mostly there is no way at all, and what force there is no use in need not be known.
        let any = |&u: &usize| {
            let near = self.near(u, left, false);
            let dirs: Vec<usize> = self.units[u].dirs.iter().copied().filter(|&d| gives(u, &near, d, f64::INFINITY)).collect();
            (!dirs.is_empty()).then_some((u, near, dirs))
        };
        let able: Vec<(usize, Vec<usize>, Vec<usize>)> = left.par_iter().filter(|u| !base.contains(u)).filter_map(any).collect();
        let hair = 2.0 * self.opts.precision.tol_mm();
        for give in std::iter::successors(Some(hair), |g| Some(2.0 * g)).take_while(|_| !able.is_empty()) {
            let least = |(u, near, dirs): &(usize, Vec<usize>, Vec<usize>)| {
                let dirs = dirs.iter().filter(|&&d| gives(*u, near, d, give));
                dirs.map(|&d| (*u, d, self.past(&[*u], left, d))).min_by(|a, b| most(&a.2).total_cmp(&most(&b.2)))
            };
            let mut tries: Vec<_> = able.par_iter().filter_map(least).collect();
            let enough = AS_LITTLE * tries.iter().map(|t| most(&t.2)).fold(f64::INFINITY, f64::min);
            tries.retain(|t| most(&t.2) <= enough);
            // A clip comes off its shaft, not the shaft out of its clip.
            tries.sort_by(|a, b| self.units[a.0].aabb.volume().total_cmp(&self.units[b.0].aabb.volume()).then(a.0.cmp(&b.0)));
            let mut off: Vec<Off> = Vec::new();
            for (u, d, past) in tries {
                if !past.iter().any(|p| off.iter().any(|o| self.units[o.units[0]].name == p.part)) {
                    off.push(self.off(vec![u], self.dirs[d].0.clone(), vec![self.away(d)], past));
                }
            }
            // A set drawn a hair into what it leaves comes off before one part is forced further.
            if off.is_empty() && give == hair {
                off = self.set_off(left, base, give);
            }
            if !off.is_empty() || self.out_of_time() {
                return off;
            }
        }
        [hair, f64::INFINITY].iter().map(|&give| self.set_off(left, base, give)).find(|off| !off.is_empty()).unwrap_or_default()
    }

    fn bounds(&self, left: &[usize], but: &[usize]) -> Aabb {
        left.iter().filter(|v| !but.contains(v)).fold(Aabb::empty(), |acc, &v| acc.union(&self.units[v].aabb))
    }

    /// Of the ways it was tried, the one it goes furthest before anything stops it.
    fn stuck(&self, u: usize, left: &[usize], on: &str) -> Stuck {
        let goes = |&d: &usize| {
            let stops = left.iter().filter(|&&v| v != u).map(|&v| self.ask(u, v, &self.away(d), 0.0));
            stops.fold((f64::INFINITY, false), |(goes, blocked), a| match a {
                Answer::Blocked { after, .. } => (goes.min(after), true),
                Answer::Unknown => (goes.min(0.0), blocked),
                Answer::Clear { .. } => (goes, blocked),
            })
        };
        let tried: Vec<(usize, (f64, bool))> = self.units[u].dirs.iter().map(|d| (*d, goes(d))).collect();
        let &(d, (goes_mm, _)) = tried.iter().rev().max_by(|a, b| a.1.0.total_cmp(&b.1.0)).expect("every unit has a way to try");
        Stuck {
            unit: self.units[u].name.clone(),
            parts: names(self.scene, &self.units[u].ids),
            on: on.to_string(),
            direction_label: self.dirs[d].0.clone(),
            goes_mm,
            stopped_by: self.past(&[u], left, d),
            settled: tried.iter().all(|t| t.1.1),
        }
    }

    /// Which part of `u` or `v` sits in the other as in the panel it snaps into, and the way `u` then leaves `v`: its flange on
    /// the face of the other, most of the way round.
    fn snapped(&self, u: usize, v: usize) -> Option<(usize, V3)> {
        const NEAR: f64 = 0.05;
        let solid = |k: usize, p: V3| {
            let part = &self.scene.parts[k];
            self.scene.shapes[part.shape_id].is_solid_local(part.pose.inv_apply_point(p), &self.scene.ctx)
        };
        let sits = |part: usize, on: usize| {
            let at = self.scene.parts[part].pose.compose(&self.scene.parts[part].snaps_in?.0);
            let e = self.scene.parts[part].world_aabb.extents();
            let far = 0.5 * e.iter().map(|x| x * x).sum::<f64>().sqrt();
            // Its flange on one side of the panel's face, the panel on the other.
            [1.0, -1.0].into_iter().find_map(|side| {
                let round = (0..48).filter(|turn| {
                    let (s, c) = (std::f64::consts::TAU * f64::from(*turn) / 48.0).sin_cos();
                    (0..400).map(|i| far * f64::from(i) / 400.0).any(|r| {
                        let p = |z: f64| at.apply_point([r * c, r * s, z]);
                        solid(part, p(side * NEAR)) && solid(on, p(-side * NEAR))
                    })
                });
                (round.count() >= 36).then(|| at.apply_vec([0.0, 0.0, side]))
            })
        };
        let (us, vs) = (&self.units[u].ids, &self.units[v].ids);
        let one = |a: &[usize], b: &[usize]| a.iter().find_map(|&k| b.iter().find_map(|&on| Some((k, sits(k, on)?))));
        one(us, vs).or_else(|| one(vs, us).map(|(k, out)| (k, out.map(|x| -x))))
    }

    /// The parts that snap in where only their panel is in the way: `u` would leave everything else of `left` straight, out of it.
    fn snaps_in(&self, off: &[Off], stuck: &[Stuck], base: &[usize]) -> Vec<String> {
        let named = |name: &str| (0..self.units.len()).find(|&u| self.units[u].name == name);
        let mut held: Vec<(usize, Vec<usize>)> = Vec::new();
        let left: Vec<usize> = stuck.iter().flat_map(|s| [named(&s.unit), named(&s.on)]).flatten().chain(base.iter().copied()).collect();
        held.extend(stuck.iter().filter_map(|s| Some((named(&s.unit)?, left.clone()))));
        let mut open: Vec<&Off> = off.iter().collect();
        while let Some(o) = open.pop() {
            open.extend(&o.bench);
            // Forced past one thing, which is then its panel or nothing of the kind.
            if let [past] = &o.forced[..]
                && let Some(v) = named(&past.part)
            {
                held.extend(o.units.iter().filter(|&&u| self.snapped(u, v).is_some()).map(|&u| (u, o.left.clone())));
            }
        }
        let mut out: Vec<String> = Vec::new();
        for (u, left) in held {
            let panel = left.iter().filter(|&&v| v != u).find_map(|&v| Some((v, self.snapped(u, v)?)));
            let Some((v, (part, way))) = panel else { continue };
            let free = left.iter().all(|&w| w == u || w == v || matches!(self.ask(u, w, &Leg::away(way), 0.0), Answer::Clear { .. }));
            if free {
                out.push(self.scene.parts[part].name.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Every pair one way off passes, with the leg it does on. Not what it is forced past.
    fn passes<'o>(&'o self, o: &'o Off) -> impl Iterator<Item = (usize, usize, &'o Leg)> {
        let past = o.left.iter().filter(move |&&v| !o.forced.iter().any(|p| p.part == self.units[v].name));
        past.flat_map(move |&v| o.units.iter().flat_map(move |&u| o.legs.iter().map(move |leg| (u, v, leg))))
    }

    /// Spend more on what the ways found rest on than the search could. Is any of them blocked after all?
    fn disproved(&self, off: &[Off]) -> bool {
        fn all<'o>(off: &'o [Off], into: &mut Vec<&'o Off>) {
            off.iter().for_each(|o| {
                into.push(o);
                all(&o.bench, into);
            });
        }
        let mut each = Vec::new();
        all(off, &mut each);
        let open: Vec<_> = each.into_iter().flat_map(|o| self.passes(o)).filter(|(u, v, leg)| self.ask(*u, *v, leg, 0.0) == Answer::Clear { proven: false }).collect();
        let blocked = open
            .par_iter()
            .filter(|(u, v, leg)| !self.out_of_time() && matches!(self.moves.ask(&self.units[*u].ids, &self.units[*v].ids, leg, 0.0, LAST_EVALS), Answer::Blocked { .. }));
        blocked.count() > 0 && !self.out_of_time()
    }

    fn steps(&self, off: &[Off]) -> Vec<DraftStep> {
        off.iter().enumerate().map(|(k, o)| self.step(k, o)).collect()
    }

    fn step(&self, step: usize, off: &Off) -> DraftStep {
        let ids: Vec<usize> = off.units.iter().flat_map(|&u| self.units[u].ids.iter().copied()).collect();
        let (aabb, rest) = (union_aabb(self.scene, &ids), self.bounds(&off.left, &[]));
        let bends = off.legs.is_empty();
        let up = [Leg::away([0.0, 0.0, 1.0])];
        let legs = if bends { &up[..] } else { &off.legs };
        let along = |leg: &Leg| {
            let from = shifted(&aabb, leg.from);
            SweptPath::Linear { direction: leg.dir, travel_mm: exit_travel(&from, &rest, leg.dir, self.opts.exit_margin_mm).min(leg.length) }
        };
        let mut segments: Vec<SweptPath> = legs.iter().map(along).collect();
        let proven = |(u, v, leg): (usize, usize, &Leg)| self.moves.ask(&self.units[u].ids, &self.units[v].ids, leg, 0.0, FIRST_EVALS) == Answer::Clear { proven: true };
        DraftStep {
            step,
            unit: self.units[off.first].name.clone(),
            parts: names(self.scene, &ids),
            direction_label: off.label.clone(),
            path: if segments.len() == 1 { segments.remove(0) } else { SweptPath::MultiSegment { segments } },
            proven: !bends && off.forced.is_empty() && self.passes(off).all(proven),
            forced: off.forced.clone(),
            bends,
            steps: self.steps(&off.bench),
        }
    }
}

fn shifted(b: &Aabb, by: V3) -> Aabb {
    Aabb::new(std::array::from_fn(|k| b.lo[k] + by[k]), std::array::from_fn(|k| b.hi[k] + by[k]))
}

fn count(steps: &[DraftStep], f: &mut impl FnMut(&DraftStep)) {
    for s in steps {
        f(s);
        count(&s.steps, f);
    }
}

/// Strongly connected components (Tarjan), each as indices into `on`.
fn components(on: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = on.len();
    let (mut seen, mut low, mut done) = (vec![usize::MAX; n], vec![0; n], vec![false; n]);
    let (mut stack, mut out, mut next) = (Vec::new(), Vec::new(), 0);
    for root in 0..n {
        if seen[root] != usize::MAX {
            continue;
        }
        let mut calls = vec![(root, 0)];
        while let Some((v, edge)) = calls.pop() {
            if edge == 0 {
                (seen[v], low[v]) = (next, next);
                next += 1;
                stack.push(v);
            }
            if let Some(&w) = on[v].get(edge) {
                calls.push((v, edge + 1));
                if seen[w] == usize::MAX {
                    calls.push((w, 0));
                } else if !done[w] {
                    low[v] = low[v].min(seen[w]);
                }
                continue;
            }
            if let Some(&(up, _)) = calls.last() {
                low[up] = low[up].min(low[v]);
            }
            if low[v] == seen[v] {
                let from = stack.iter().rposition(|&w| w == v).expect("on the stack");
                let mut set = stack.split_off(from);
                set.iter().for_each(|&w| done[w] = true);
                set.sort_unstable();
                out.push(set);
            }
        }
    }
    out
}
