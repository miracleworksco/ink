//! Calculate a schedule on Ink's actual motion stream. This module has no
//! dependency on a reference slice or an installed vendor executable.
//! Supported topology: dedicated, static H3C Standard nozzles with one
//! GFA20 profile, a separate purge tower and no post-extrusion cooling.
mod audit;
mod progress;
#[cfg(test)]
mod reference;
use super::clock::{Limits, Tick, timeline};
pub(in crate::bambu_3mf) use progress::progress;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

type Check<T> = Result<T, String>;

#[derive(Clone, Copy)]
struct Stock {
    clock: Limits,
    heat: f32,
    cool: f32,
    printing: u16,
    delta: u16,
    park: f64,
}

fn number(values: &Map<String, Value>, name: &str) -> Check<f32> {
    let parse = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<f32>().ok())
            .or_else(|| v.as_f64().map(|n| n as f32))
            .filter(|n| n.is_finite() && *n >= 0.)
    };
    let error = || format!("missing, invalid or nonuniform H3C parameter {name}");
    let raw = values.get(name).ok_or_else(error)?;
    let cells = raw
        .as_array()
        .map_or(std::slice::from_ref(raw), Vec::as_slice);
    let n = cells.first().and_then(parse).ok_or_else(error)?;
    if !cells.iter().all(|v| parse(v) == Some(n)) {
        return Err(error());
    }
    Ok(n)
}

impl Stock {
    fn read(values: &Map<String, Value>) -> Check<Self> {
        for (name, expected) in [
            ("enable_pre_heating", 1.),
            ("handle_hotend_as_extruder", 1.),
            ("physical_extruder_map", 0.),
            ("filament_pre_heating_enabled", 1.),
            ("filament_pre_cooling_temperature", 0.),
            ("min_temperature_when_ec", 0.),
            ("machine_hotend_change_time", 0.),
        ] {
            if number(values, name)? != expected {
                return Err(format!("unsupported H3C {name}"));
            }
        }
        if values.contains_key("has_filament_switcher")
            && number(values, "has_filament_switcher")? != 0.
        {
            return Err("dynamic hotend mapping is unsupported".into());
        }
        let positive = |key: &str| {
            let n = number(values, key)?;
            if n <= 0. {
                Err(format!("non-positive {key}"))
            } else {
                Ok(n)
            }
        };
        let axes = |key: &str| {
            let at = |a| positive(&format!("machine_max_{key}_{a}"));
            Ok::<_, String>([at('x')?, at('y')?, at('z')?, at('e')?])
        };
        let print = positive("machine_max_acceleration_extruding")?;
        // The stock "marlin" flavor selects the legacy acceleration
        // envelope. Travel and print share one ceiling even though the
        // profile also contains a separate travel setting.
        let clock = Limits {
            speed: axes("speed")?,
            acceleration: axes("acceleration")?,
            jerk: axes("jerk")?,
            print,
            travel: print,
            retract: positive("machine_max_acceleration_retracting")?,
            prepare: positive("machine_prepare_compensation_time")?,
            load: positive("machine_load_filament_time")?,
            unload: positive("machine_unload_filament_time")?,
            switch: positive("machine_switch_extruder_time")?,
        };
        let printing = positive("nozzle_temperature")?;
        let park = positive("retract_length_toolchange")?.into();
        let delta = number(values, "filament_preheat_temperature_delta")?;
        if printing.fract() != 0. || delta.fract() != 0. || delta >= printing || printing > 300. {
            return Err("invalid H3C preheat or print temperature".into());
        }
        Ok(Self {
            clock,
            park,
            heat: positive("hotend_heating_rate")?,
            cool: positive("hotend_cooling_rate_on_rack")?,
            printing: printing as u16,
            delta: delta as u16,
        })
    }
}

pub(in crate::bambu_3mf) fn envelope(
    bundle: &crate::orca_profile::ResolvedOrcaBundle,
) -> crate::Result<[String; 4]> {
    let parameters = crate::bambu_3mf::offline::timing_parameters(bundle);
    let profile = Stock::read(&parameters).map_err(crate::SlicerError::InvalidConfig)?;
    Ok(profile.clock.envelope())
}

#[derive(Debug)]
struct Change {
    from: usize,
    to: usize,
    /// Positions count lines in the annotated, unscheduled stream.
    before: usize,
    /// Comments can separate the outgoing cooldown from the start of
    /// the protected change macro in Studio's material templates.
    macro_start: usize,
    select: usize,
    after: usize,
    first_layer: bool,
}

pub(in crate::bambu_3mf) struct Job<'a> {
    pub initial: usize,
    pub nozzles: &'a BTreeMap<usize, usize>,
    pub layers: &'a [&'a [usize]],
    pub parameters: &'a Map<String, Value>,
}

struct Stream {
    text: String,
    start: usize,
    end: usize,
    changes: Vec<Change>,
}

fn marker(lines: &[&str], tag: &str) -> Check<usize> {
    let mut hits = lines.iter().enumerate().filter(|(_, line)| **line == tag);
    match (hits.next(), hits.next()) {
        (Some((i, _)), None) => Ok(i),
        _ => Err(format!("missing or ambiguous marker {tag}")),
    }
}

fn code(line: &str) -> &str {
    line.split(';').next().unwrap_or("").trim()
}

impl Job<'_> {
    fn frame(&self, source: &str, stock: Stock) -> Check<Stream> {
        let lines: Vec<_> = source.lines().collect();
        let start = marker(&lines, "; MACHINE_START_GCODE_END")?;
        let end = marker(&lines, "; MACHINE_END_GCODE_START")?;
        let n = self.nozzles.len();
        if start >= end
            || !source.ends_with('\n')
            || source.contains('\r')
            || !(2..=5).contains(&n)
            || !self.nozzles.keys().copied().eq(0..n)
            || self.nozzles.values().any(|&i| i >= 9 || i == 7)
            || self.nozzles.values().collect::<BTreeSet<_>>().len() != n
            || self.initial >= n
        {
            return Err("expected dedicated H3C Standard nozzles".into());
        }
        for (key, value) in [
            ("gcode_flavor", "marlin".into()),
            ("printer_model", "Bambu Lab H3C".into()),
            ("filament_ids", vec!["GFA20"; n].join(";")),
            ("filament_map", vec!["1"; n].join(",")),
            (
                "filament_nozzle_map",
                self.nozzles
                    .values()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            (
                "nozzle_temperature",
                vec![stock.printing.to_string(); n].join(","),
            ),
            (
                "nozzle_temperature_initial_layer",
                vec![stock.printing.to_string(); n].join(","),
            ),
        ] {
            let prefix = format!("; {key} = ");
            if !lines[..start]
                .iter()
                .filter_map(|l| l.strip_prefix(&prefix))
                .eq([value.as_str()])
            {
                return Err(format!("planned H3C {key} differs from the plate"));
            }
        }
        let mut active = self.initial;
        let mut tools = vec![active];
        for &tool in self.layers.iter().flat_map(|l| l.iter()) {
            if tools.last() != Some(&tool) {
                tools.push(tool);
            }
        }
        if !crate::bambu_3mf::verify_pkg::palette_changes_match(source, &tools, |_| stock.park) {
            return Err("wrong AMS selection, sensor address, purge or park sequence".into());
        }
        audit::endpoints(&lines[..start], &lines[end..], active, stock.printing)?;
        let mut text = String::with_capacity(source.len());
        for l in &lines[..=start] {
            writeln!(text, "{l}").unwrap();
        }
        writeln!(text, ";VT{active} H-1").unwrap();
        let mut count = start + 2;
        let mut changes = Vec::<Change>::new();
        let mut layers = Vec::<Vec<usize>>::new();
        let mut inside = false;
        let mut needs_purge = false;
        let mut macro_start = 0;
        let mut skip_until = 0;
        for i in start + 1..end {
            let l = lines[i];
            let cmd = code(l);
            let op = cmd.split_whitespace().next().unwrap_or("");
            if i < skip_until {
                writeln!(text, "{l}").unwrap();
                count += 1;
                continue;
            }
            if l.trim() == "; SKIPPABLE_START" && !inside && !needs_purge {
                let offset = lines[i + 1..end]
                    .iter()
                    .position(|l| l.trim() == "; SKIPPABLE_END")
                    .ok_or("missing end of skippable block")?;
                let block = &lines[i + 1..i + 1 + offset];
                if !block
                    .iter()
                    .map(|l| code(l))
                    .filter(|s| !s.is_empty())
                    .eq(crate::bambu_3mf::h3c::cycle::CAMERA)
                    || block.iter().any(|l| {
                        l.trim().starts_with(';')
                            && !matches!(
                                l.trim(),
                                "; SKIPTYPE: timelapse" | "; timelapse without wipe tower"
                            )
                    })
                {
                    return Err("unknown skippable block".into());
                }
                skip_until = i + offset + 2;
                writeln!(text, "{l}").unwrap();
                count += 1;
                continue;
            }
            if l.starts_with(";VT")
                || l.starts_with("; NOZZLE_CHANGE_")
                || l.starts_with("; FilamentChangeGCode")
                || l.starts_with("; CP_TOOLCHANGE_WIPE")
                || l.starts_with("; SKIPPABLE_")
                || matches!(op, "M104" | "M109" | "M632" | "M633")
            {
                return Err(format!("unexpected preexisting event at line {}", i + 1));
            }
            if l == "; CHANGE_LAYER" {
                if inside || needs_purge {
                    return Err("layer changes before priming".into());
                }
                layers.push(Vec::new());
            }
            if let Some(tool) = l.strip_prefix("; TOOL:T") {
                if inside || needs_purge || tool.parse::<usize>() != Ok(active) {
                    return Err("active tool and tower sequence disagree".into());
                }
                let order = layers.last_mut().ok_or("tool outside layer")?;
                if order.last() != Some(&active) {
                    order.push(active);
                }
            }
            if l == "; TOOLCHANGE_BLOCK_START" {
                let to = lines[i - 1]
                    .strip_prefix("; TOOLCHANGE T")
                    .and_then(|t| t.parse::<usize>().ok())
                    .ok_or("missing Ink switch boundary")?;
                if inside || needs_purge || layers.is_empty() || to >= n || to == active {
                    return Err("invalid or overlapping Ink hotend changes".into());
                }
                let event = format!(
                    "OF{active} NF{to} ON{} NN{}",
                    self.nozzles[&active], self.nozzles[&to]
                );
                writeln!(text,"; NOZZLE_CHANGE_START {event}\n; NOZZLE_CHANGE_END {event}\n; FilamentChangeGCodeStart").unwrap();
                count += 3;
                changes.push(Change {
                    from: active,
                    to,
                    before: count - 1,
                    macro_start: count - 1,
                    select: 0,
                    after: 0,
                    first_layer: layers.len() == 1,
                });
                inside = true;
                macro_start = i + 1;
            } else if l == "; TOOLCHANGE_BLOCK_END" {
                let change = changes.last_mut().ok_or("missing switch")?;
                if !inside || change.select == 0 || active != change.to {
                    return Err("incomplete Ink switch".into());
                }
                audit::change(&lines[macro_start..i], stock.printing)?;
                inside = false;
                needs_purge = true;
                writeln!(text, "; FilamentChangeGCodeEnd").unwrap();
                count += 1;
                change.after = count;
            } else if l.starts_with("; PURGE_START ") {
                if inside || !needs_purge || !l.starts_with(&format!("; PURGE_START T{active} ")) {
                    return Err("expected a separate tower purge for incoming tool".into());
                }
                writeln!(
                    text,
                    "; CP_TOOLCHANGE_WIPE CT0 FL{}",
                    u8::from(layers.len() == 1)
                )
                .unwrap();
                count += 1;
                needs_purge = false;
            } else if op.starts_with('T') {
                let change = changes.last_mut().ok_or("unscheduled selection")?;
                if !inside || change.select != 0 || cmd != format!("T{}", change.to) {
                    return Err("missing target or unexpected tool selection".into());
                }
                active = change.to;
                change.select = count + 1;
            } else if !inside
                && (!matches!(
                    op,
                    "" | "G0"
                        | "G1"
                        | "G3"
                        | "G4"
                        | "G17"
                        | "G21"
                        | "G90"
                        | "G92"
                        | "M73"
                        | "M83"
                        | "M106"
                        | "M204"
                        | "M220"
                        | "M624"
                        | "M625"
                        | "M981"
                        | "M991"
                        | "M1003"
                ) || l.trim_start().starts_with(";V"))
            {
                return Err(format!(
                    "unsupported command outside switch at line {}",
                    i + 1
                ));
            }
            writeln!(text, "{l}").unwrap();
            count += 1;
        }
        if inside
            || needs_purge
            || changes.is_empty()
            || !layers
                .iter()
                .map(Vec::as_slice)
                .eq(self.layers.iter().copied())
        {
            return Err("actual material order differs from the slice plan".into());
        }
        for l in &lines[end..] {
            writeln!(text, "{l}").unwrap();
        }
        Ok(Stream {
            text,
            start: start + 1,
            end: count + 1,
            changes,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Event {
    pos: usize,
    tool: usize,
    heating: bool,
    target: u16,
}

impl Event {
    fn write(self, text: &mut String) {
        let Self {
            tool,
            heating,
            target,
            ..
        } = self;
        if heating {
            writeln!(
                text,
                "M632 S{tool} N R W\nM104 I{tool} S{target} N0 W ;Multi extruder pre heating\nM633"
            )
            .unwrap();
        } else {
            writeln!(
                text,
                "M400\nM104 I{tool} S{target} N0 C ;Multi extruder pre cooling"
            )
            .unwrap();
        }
    }
}

impl Stream {
    fn outside_macro(&self, line: usize) -> usize {
        let next = self.changes.partition_point(|c| c.after < line);
        if let Some(c) = self.changes.get(next)
            && c.macro_start < line
        {
            c.macro_start
        } else {
            line
        }
    }

    fn events(&self, clock: &[Tick], stock: Stock) -> Check<Vec<Event>> {
        let mut events = Vec::with_capacity(2 * self.changes.len());
        // There is one idle window per parked hotend. A preheat can lie
        // several changes earlier than the switch that consumes it.
        let mut parked = BTreeMap::new();
        for ch in &self.changes {
            let previous = parked.remove(&ch.to);
            let start = previous.unwrap_or(self.start);
            let lo = clock.partition_point(|t| t.line < start);
            let hi = clock.partition_point(|t| t.line < ch.select);
            if hi < lo + 2 {
                return Err(format!("no timed window for T{}", ch.to));
            }
            let due = clock[hi - 1].seconds;
            let target = if ch.first_layer {
                stock.printing
            } else {
                stock.printing - stock.delta
            };
            let low = if previous.is_some() {
                // Choose the temperature where a linear fall from print
                // temperature meets the latest feasible heating ramp.
                let duration = due - if lo == 0 { 0. } else { clock[lo - 1].seconds };
                let hot = f32::from(stock.printing);
                let budget = duration * stock.cool * stock.heat;
                ((hot * stock.heat + f32::from(target) * stock.cool - budget)
                    / (stock.cool + stock.heat))
                    .max(0.)
            } else {
                0.
            };
            let deadline = due - (f32::from(target) - low) / stock.heat;
            let count = clock[lo..hi].partition_point(|t| t.seconds <= deadline);
            let pos = if count == 0 {
                start
            } else {
                self.outside_macro(clock[lo + count - 1].line)
            };
            if pos < start || pos > ch.macro_start || (previous.is_some() && pos == start) {
                return Err(format!("no legal preheat position for T{}", ch.to));
            }
            if let Some(pos_cool) = previous {
                // Recalculate the realizable drop at the selected motion
                // boundary. Cooling starts after the first idle movement.
                let n = clock[lo..hi].partition_point(|t| t.line <= pos);
                if n == 0 {
                    return Err(format!("no cooling interval for T{}", ch.to));
                }
                let seconds = clock[lo + n - 1].seconds - clock[lo].seconds;
                let drop = (seconds * stock.cool) as u16;
                events.push(Event {
                    pos: pos_cool,
                    tool: ch.to,
                    heating: false,
                    target: stock.printing.saturating_sub(drop),
                });
            }
            events.push(Event {
                pos,
                tool: ch.to,
                heating: true,
                target,
            });
            if parked.insert(ch.from, ch.before).is_some() {
                return Err("hotend parked twice".into());
            }
        }
        for (tool, pos) in parked {
            if clock.partition_point(|t| t.line < self.end)
                < clock.partition_point(|t| t.line < pos) + 2
            {
                return Err(format!("no final idle interval for T{tool}"));
            }
            events.push(Event {
                pos,
                tool,
                heating: false,
                target: 0,
            });
        }
        events.sort_by_key(|e| (e.pos, e.tool));
        Ok(events)
    }
}

pub(in crate::bambu_3mf) struct Schedule {
    pub text: String,
    pub switches: usize,
    pub moves: usize,
    pub seconds: u32,
    pub delta: f64,
}

impl Job<'_> {
    pub(in crate::bambu_3mf) fn compute(&self, source: &str) -> Check<Schedule> {
        let stock = Stock::read(self.parameters)?;
        let stream = self.frame(source, stock)?;
        let lines: Vec<_> = stream.text.lines().collect();
        let ticks = timeline(&lines, stock.clock)?;
        let events = stream.events(&ticks, stock)?;
        let mut text = String::with_capacity(stream.text.len() + 96 * events.len());
        let mut pending = events.iter().peekable();
        for (index, l) in lines.iter().enumerate() {
            writeln!(text, "{l}").unwrap();
            while let Some(event) = pending.next_if(|e| e.pos == index + 1) {
                event.write(&mut text);
            }
        }
        if pending.next().is_some() || events.len() != 2 * stream.changes.len() {
            return Err("incomplete native heater schedule".into());
        }
        stream.audit(&text, &events, stock)?;
        Ok(Schedule {
            text,
            switches: stream.changes.len(),
            delta: f64::from(stock.delta),
            moves: ticks.iter().filter(|t| !t.seam).count(),
            seconds: ticks.last().map_or(0, |t| t.precise.round() as u32),
        })
    }
}

#[test]
#[ignore = "requires the original interrupted 3MF and Studio 02.09.02.65 profiles"]
fn interrupted_optical_matches_independent_replay() {
    use crate::bambu_3mf::{h3c, md5::md5_hex_upper, offline, read_ink_3mf};
    use crate::orca_profile::{OrcaProfileLibrary, ProfileSelection};
    let file = std::env::var_os("INK_H3C_INTERRUPTED").unwrap();
    let archive = read_ink_3mf(&std::fs::read(file).unwrap()).unwrap();
    let source = &archive["Metadata/plate_1.gcode"];
    assert_eq!(md5_hex_upper(source), "97E6AE46AF18DFC17583D7B9A0662D04");
    let dir = std::env::var_os("INK_BAMBU_PROFILES").unwrap();
    let library = OrcaProfileLibrary::from_dir(std::path::Path::new(&dir)).unwrap();
    let mut select = ProfileSelection::machine(h3c::MACHINE);
    select.filament = Some(h3c::FILAMENT.into());
    select.bed_type = Some("Textured PEI Plate".into());
    let bundle = library.resolve(&select).unwrap();
    let mut layers: Vec<&[usize]> = vec![&[4]; 4];
    for _ in 0..4 {
        layers.push(&[4, 0, 1, 2, 3]);
        layers.push(&[3, 0, 1, 2, 4]);
    }
    let job = Job {
        initial: 4,
        nozzles: &(0..5).map(|t| (t, t)).collect(),
        layers: &layers,
        parameters: &offline::timing_parameters(&bundle),
    };
    let schedule = job.compute(std::str::from_utf8(source).unwrap()).unwrap();
    assert_eq!(schedule.switches, 32);
    // Golden digest produced by scheduler/compare.py's independent annotation
    // and the pinned vendor processor over the original, unedited Ink moves.
    // Only progress reports depend on which engine formats the final file.
    let mut result = String::new();
    for line in schedule.text.lines() {
        if !line.starts_with("M73 P") && !line.starts_with("M73 E") {
            writeln!(result, "{line}").unwrap();
        }
    }
    assert_eq!(
        md5_hex_upper(result.as_bytes()),
        "A34BE54B8FDECAE354DF0E127BF6B896"
    );
}
