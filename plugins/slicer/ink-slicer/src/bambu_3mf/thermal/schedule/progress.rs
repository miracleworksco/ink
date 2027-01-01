//! Progress uses the same motion and switch timing as the thermal pass.
//! Studio's writer indexes G1/G2/G3 and virtual flush moves. Its time
//! model also counts homing and G0. Use the two distinct indices for
//! startup, and require feed-controlled G1 travel throughout the body.
use super::{Stock, code, timeline};
use crate::{Result, SlicerError};
use std::fmt::Write;

fn minutes(seconds: f32) -> u32 {
    ((seconds + 0.5) / 60.) as u32
}

// The processor caches each individual completion in single precision,
// but keeps the entire job duration in double precision.
fn update(elapsed: f32, total: f64) -> (u32, u32) {
    (
        (f64::from(100. * elapsed) / total) as u32,
        minutes((total - f64::from(elapsed)) as f32),
    )
}

pub(in crate::bambu_3mf) fn progress(
    source: &str,
    bundle: &crate::orca_profile::ResolvedOrcaBundle,
    changes: usize,
) -> Result<String> {
    let parameters = crate::bambu_3mf::offline::timing_parameters(bundle);
    let stock = Stock::read(&parameters).map_err(SlicerError::InvalidConfig)?;
    emit(source, stock, changes)
}

pub(super) fn emit(source: &str, stock: Stock, changes: usize) -> Result<String> {
    let lines: Vec<_> = source.lines().collect();
    let ticks = timeline(&lines, stock.clock).map_err(SlicerError::VerificationFailed)?;
    let total = ticks
        .last()
        .ok_or_else(|| SlicerError::VerificationFailed("empty H3C clock".into()))?
        .precise;
    let op = |l: &str| match l.split_whitespace().next().unwrap_or("") {
        "G1" | "G2" | "G3" | ";VG1" => 1,
        "G28" | "G0" => 2,
        _ => 0,
    };
    // A tool switch shares an entry with the preceding motion. Studio
    // keeps the later completion time when both entries have the same ID.
    let mut cache = vec![None];
    let mut clock = ticks.into_iter().peekable();
    for (index, raw) in lines.iter().enumerate() {
        if op(raw) != 0 {
            cache.push(None);
        }
        while let Some(t) = clock.next_if(|t| t.line == index + 1) {
            if !t.seam {
                *cache.last_mut().unwrap() = Some(t.precise as f32);
            }
        }
    }
    let mut output = String::with_capacity(source.len() + 2000);
    let mut last = (0, minutes(total as f32));
    let mut pos = 0;
    let mut remaining = changes;
    let mut body = false;
    for raw in lines {
        match raw {
            "; MACHINE_START_GCODE_END" => body = true,
            "; MACHINE_END_GCODE_START" => body = false,
            _ => {}
        }
        if raw.starts_with("; estimated printing time (normal mode) = ") {
            crate::bambu_3mf::x2d_gcode::write_est_time_line(&mut output, total);
            continue;
        }
        let command = code(raw);
        if command.starts_with("M73 P") {
            // Drop the planner placeholders and follow the two stock
            // endpoints. The end template also has its own P100.
            if command.starts_with("M73 P0 R") {
                writeln!(output, "M73 P0 R{}", minutes(total as f32)).unwrap();
            } else if !body && command == "M73 P100 R0" {
                writeln!(output, "{raw}").unwrap();
            } else if !body || command != "M73 P100 R0" {
                return Err(SlicerError::VerificationFailed(
                    "unexpected H3C progress marker".into(),
                ));
            }
            continue;
        }
        if body && command.split_ascii_whitespace().next() == Some("G0") {
            return Err(SlicerError::VerificationFailed(
                "H3C progress requires explicit G1 travel".into(),
            ));
        }
        if op(raw) == 1 {
            if let Some(elapsed) = cache[pos] {
                let pair = update(elapsed, total);
                if pair != last {
                    writeln!(output, "M73 P{} R{}", pair.0, pair.1).unwrap();
                    last = pair;
                }
            }
            pos += 1;
        }
        writeln!(output, "{raw}").unwrap();
        if body && command.starts_with('T') {
            remaining = remaining.checked_sub(1).ok_or_else(|| {
                SlicerError::VerificationFailed("unexpected H3C filament change".into())
            })?;
            writeln!(output, "M73 E{remaining}").unwrap();
        }
    }
    if remaining != 0 {
        return Err(SlicerError::VerificationFailed(
            "missing H3C filament change".into(),
        ));
    }
    output.push_str("M73 P100 R0\n; EXECUTABLE_BLOCK_END\n");
    Ok(output)
}

#[test]
fn counter_uses_double_total_across_percent_and_minute_boundaries() {
    assert_eq!(update(600., 1200.00001), (49, 10));
    assert_eq!(update(600., 1200.), (50, 10));
    assert_eq!(update(600., 659.49999), (90, 0));
    assert_eq!(update(600., 659.5), (90, 1));
}
