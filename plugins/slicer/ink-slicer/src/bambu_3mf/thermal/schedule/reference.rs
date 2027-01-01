//! Check the native clock on a small reproducible motion sequence and on
//! Studio paths with known timings. Neither constructs a printable archive.
use super::*;
use crate::bambu_3mf::{h3c, offline};
use crate::orca_profile::{OrcaProfileLibrary, ProfileSelection};

pub(super) fn stock() -> Stock {
    Stock {
        heat: 7.5,
        cool: 0.8,
        printing: 220,
        delta: 10,
        park: 2.,
        clock: Limits {
            speed: [1400., 1400., 35., 30.],
            acceleration: [25000., 25000., 1000., 5000.],
            jerk: [9., 9., 1., 2.5],
            print: 25000.,
            travel: 25000.,
            retract: 5000.,
            prepare: 260.,
            load: 15.,
            unload: 28.,
            switch: 4.,
        },
    }
}

fn control(lines: &[&str]) -> Stream {
    let start = marker(lines, "; MACHINE_START_GCODE_END").unwrap() + 1;
    let end = marker(lines, "; MACHINE_END_GCODE_START").unwrap() + 1;
    let mut layer = 0;
    let mut changes = Vec::<Change>::new();
    for i in start..end {
        let raw = lines[i];
        if raw == "; CHANGE_LAYER" {
            layer += 1;
        }
        if let Some(args) = raw.strip_prefix("; NOZZLE_CHANGE_END ") {
            let arg = |prefix: &str| {
                args.split_whitespace()
                    .find_map(|w| w.strip_prefix(prefix))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            };
            changes.push(Change {
                from: arg("OF"),
                to: arg("NF"),
                before: i + 1,
                macro_start: 0,
                select: 0,
                after: 0,
                first_layer: layer == 1,
            });
        }
        if raw == "; FilamentChangeGCodeStart" {
            changes.last_mut().unwrap().macro_start = i;
        }
        if raw == "; FilamentChangeGCodeEnd" {
            let change = changes.last_mut().unwrap();
            assert_eq!(change.after, 0);
            change.after = i + 1;
            let mut selected = (change.before..i).filter(|&j| lines[j].starts_with('T'));
            let j = selected.next().unwrap();
            assert!(selected.next().is_none());
            assert_eq!(lines[j], format!("T{}", change.to));
            change.select = j + 1;
        }
    }
    assert!(!changes.is_empty());
    Stream {
        start,
        end,
        changes,
        text: lines.join("\n") + "\n",
    }
}

/// The interrupted card's order with simple clock inputs, no extrusion
/// and no printer file. Extend only layer 11 to change the idle windows.
#[test]
fn optical_last_return_tracks_motion_and_shuts_off_black() {
    use crate::bambu_3mf::md5::md5_hex_upper;
    let pair = "G1 X100 F600\nG1 X0 F600\n";
    let stock = stock();
    // Bambu Studio 02.09.02.65, scheduler/compare.py process() with the
    // matched control's profile. Each record is the insertion line, a tab,
    // and the full command group with newlines. Compare all 64 groups.
    for (repeats, cyan, expected) in [
        (1, 246, "0EA21B270B432B126CC40D2554AEE0A2"),
        (4, 268, "746D11B6E150F89012DF1558B149A0E4"),
    ] {
        let mut text =
            String::from("; EXECUTABLE_BLOCK_START\nT4\n; MACHINE_START_GCODE_END\n;VT4 H-1\n");
        for _ in 0..4 {
            text.push_str("; CHANGE_LAYER\n");
            text.push_str(pair);
        }
        let mut old = 4;
        for layer in 0..8 {
            text.push_str("; CHANGE_LAYER\n");
            for new in [0, 1, 2, if layer % 2 == 0 { 3 } else { 4 }] {
                let args = format!("OF{old} NF{new} ON{} NN{}", 4 - old, 4 - new);
                writeln!(
                    text,
                    "; NOZZLE_CHANGE_START {args}\n; NOZZLE_CHANGE_END {args}"
                )
                .unwrap();
                writeln!(
                    text,
                    "; FilamentChangeGCodeStart\nT{new}\n; FilamentChangeGCodeEnd"
                )
                .unwrap();
                text.push_str("; CP_TOOLCHANGE_WIPE CT0 FL0\n");
                text.push_str(&pair.repeat(if layer == 6 { repeats } else { 1 }));
                old = new;
            }
        }
        text.push_str("; MACHINE_END_GCODE_START\n; EXECUTABLE_BLOCK_END\n");
        let lines = text.lines().collect::<Vec<_>>();
        let stream = control(&lines);
        let events = stream
            .events(&timeline(&lines, stock.clock).unwrap(), stock)
            .unwrap();
        assert_eq!(events.len(), 64);
        let last = &stream.changes[28];
        assert_eq!((last.from, last.to), (3, 0));
        assert!(events.contains(&Event {
            pos: cyan,
            tool: 0,
            heating: true,
            target: 210
        }));
        assert!(events.contains(&Event {
            pos: last.before,
            tool: 3,
            heating: false,
            target: 0
        }));
        let mut records = String::new();
        for event in events {
            write!(records, "{}\t", event.pos).unwrap();
            event.write(&mut records);
        }
        assert_eq!(md5_hex_upper(records.as_bytes()), expected);
    }
}

#[test]
#[ignore = "requires INK_H3C_REFERENCE and Studio 02.09.02.65 profiles"]
fn native_timing_matches_studio_paths() {
    let dir = std::env::var_os("INK_BAMBU_PROFILES").unwrap();
    let library = OrcaProfileLibrary::from_dir(std::path::Path::new(&dir)).unwrap();
    let mut select = ProfileSelection::machine(h3c::MACHINE);
    select.filament = Some(h3c::FILAMENT.into());
    select.bed_type = Some("Textured PEI Plate".into());
    let bundle = library.resolve(&select).unwrap();
    let stock = Stock::read(&offline::timing_parameters(&bundle)).unwrap();
    let file = std::env::var_os("INK_H3C_REFERENCE").unwrap();
    let reference = std::fs::read_to_string(file).unwrap();
    #[derive(serde::Deserialize)]
    struct Fixture {
        motion: String,
        events: Vec<(usize, Vec<String>)>,
        progress: Vec<(usize, String)>,
    }
    let input: Fixture = serde_json::from_str(&reference).unwrap();
    let lines: Vec<_> = input.motion.lines().collect();
    assert!(lines.contains(&"; printer_model = Bambu Lab H3C"));
    // Restore only the two writer endpoints. The stock template has
    // its own P100. Check the reconstructed counters before using their
    // positions in the independent heater comparison.
    let stop = marker(&lines, "; EXECUTABLE_BLOCK_END").unwrap();
    let mut source = lines[..stop].to_vec();
    let end = marker(&lines, "; MACHINE_END_GCODE_START").unwrap();
    let template = end + source[end..].iter().position(|&s| s == "M1003 S0").unwrap();
    source.insert(template + 1, "M73 P100 R0");
    source.insert(
        marker(&lines, "; EXECUTABLE_BLOCK_START").unwrap() + 1,
        "M73 P0 R0",
    );
    let changes = lines
        .iter()
        .filter(|&&s| s == "; FilamentChangeGCodeStart")
        .count();
    let counter = progress(&source.join("\n"), &bundle, changes).unwrap();
    let mut count = 0;
    let mut marks = input.progress.iter();
    for raw in counter.lines() {
        if raw.starts_with("M73 P") || raw.starts_with("M73 E") {
            assert_eq!(marks.next(), Some(&(count, raw.to_owned())));
        } else {
            assert_eq!(lines[count], raw);
            count += 1;
        }
    }
    assert!(marks.next().is_none());
    assert_eq!(count, lines.len());
    let lines: Vec<_> = counter.lines().collect();
    let stream = control(&lines);
    let ticks = timeline(&lines, stock.clock).unwrap();
    let events = stream.events(&ticks, stock).unwrap();
    assert_eq!(events.len(), input.events.len());
    for (event, (pos, wanted)) in events.iter().zip(input.events) {
        let mut commands = String::new();
        event.write(&mut commands);
        assert_eq!(event.pos, pos, "{event:?} expected {wanted:?}");
        assert_eq!(commands, wanted.join("\n") + "\n", "{event:?}");
    }
}
