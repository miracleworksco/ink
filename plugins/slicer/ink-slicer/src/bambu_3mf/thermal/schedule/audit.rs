//! Read back the emitted text. The motion clock decides *when* to preheat.
//! This check separately enforces which hotend can heat, cool and deposit.
use super::{Check, Event, Stock, Stream};
use std::collections::{BTreeMap, BTreeSet};

fn heater(group: &[&str], pos: usize) -> Check<Event> {
    let bad = || format!("malformed heater group after line {pos}");
    let mut words = group.get(1).ok_or_else(bad)?.split_whitespace();
    if words.next() != Some("M104") {
        return Err(bad());
    }
    let tool = words
        .next()
        .and_then(|s| s.strip_prefix('I'))
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(bad)?;
    let target = words
        .next()
        .and_then(|s| s.strip_prefix('S'))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(bad)?;
    let heating = match group {
        [guard, _, "M633"]
            if *guard == format!("M632 S{tool} N R W")
                && words
                    .clone()
                    .eq(["N0", "W", ";Multi", "extruder", "pre", "heating"]) =>
        {
            true
        }
        ["M400", _, ..]
            if group.len() == 2
                && words
                    .clone()
                    .eq(["N0", "C", ";Multi", "extruder", "pre", "cooling"]) =>
        {
            false
        }
        _ => return Err(bad()),
    };
    Ok(Event {
        pos,
        tool,
        target,
        heating,
    })
}

impl Stream {
    pub(super) fn audit(&self, text: &str, expected: &[Event], stock: Stock) -> Check<()> {
        if !text.ends_with('\n') || text.contains('\r') {
            return Err("invalid scheduled line endings".into());
        }
        let mut lines = text.lines().peekable();
        let mut actual = Vec::new();
        for (i, base) in self.text.lines().enumerate() {
            if lines.next() != Some(base) {
                return Err(format!("scheduled stream changed source at line {}", i + 1));
            }
            // A bare M400 belongs to the source unless an indexed cooling
            // command follows it. Never discard generic synchronization.
            while let Some(&next) = lines.peek() {
                let n = if next.starts_with("M632 ") && i + 1 >= self.start && i + 1 < self.end {
                    3
                } else if next == "M400"
                    && lines
                        .clone()
                        .nth(1)
                        .is_some_and(|s| s.starts_with("M104 I") && s.ends_with("pre cooling"))
                {
                    2
                } else {
                    break;
                };
                let group: Vec<_> = lines.by_ref().take(n).collect();
                actual.push(heater(&group, i + 1)?);
            }
        }
        if lines.next().is_some() || actual != expected {
            return Err("heater commands or insertion boundaries changed during emission".into());
        }
        self.check_windows(&actual, stock.printing, stock.delta)
    }

    fn check_windows(&self, events: &[Event], print: u16, delta: u16) -> Check<()> {
        let mut groups = events.iter().peekable();
        let mut waiting = BTreeMap::new();
        let mut active = self.changes.first().ok_or("no scheduled change")?.from;
        let mut last = self.start;
        let mut off = BTreeSet::new();
        for (i, change) in self.changes.iter().enumerate() {
            let mut cool = None;
            while let Some(e) = groups.next_if(|e| e.pos <= change.macro_start) {
                if e.pos < last {
                    return Err("heater target inside protected macro".into());
                }
                if e.heating {
                    if e.tool == active || waiting.insert(e.tool, e.target).is_some() {
                        return Err(format!("unexpected preheat for T{}", e.tool));
                    }
                } else if e.pos != change.before
                    || active != e.tool
                    || e.target > print
                    || cool.replace(e.target).is_some()
                {
                    return Err(format!("invalid outgoing cooldown for T{}", e.tool));
                }
            }
            if active != change.from
                || cool.is_none()
                || waiting.remove(&change.to)
                    != Some(if change.first_layer {
                        print
                    } else {
                        print - delta
                    })
            {
                return Err(format!("incomplete heater handoff at change {}", i + 1));
            }
            if cool == Some(0) {
                off.insert(active);
            }
            active = change.to;
            off.remove(&active);
            last = change.after + 1;
        }
        if !waiting.is_empty()
            || groups.next().is_some()
            || self
                .changes
                .iter()
                .any(|c| c.from != active && !off.contains(&c.from))
        {
            return Err("unused preheat or parked hotend left on after last use".into());
        }
        Ok(())
    }
}

/// This processor models the stock H3C startup and shutdown. A new macro
/// with additional heat requests or a different final tool needs a new
/// comparison before its time assumptions can be used.
pub(super) fn endpoints(start: &[&str], end: &[&str], initial: usize, print: u16) -> Check<()> {
    let heat = |l: &&str| {
        let op = l.split_whitespace().next().unwrap_or("");
        op.starts_with('T')
            || matches!(op, "M104" | "M109" | "M632" | "M633" | "M620.6" | "M620.15")
    };
    let target = format!("M104 S{print}");
    let wait = format!("M109 S{print}");
    let tool = format!("T{initial}");
    if !start.iter().map(|l| super::code(l)).filter(heat).eq([
        "M104 S0 G",
        "M104 S140 A L2",
        &format!("M104 I{initial} S140"),
        &tool,
        &target,
        &wait,
        &wait,
        "M109 S140",
        "M109 S140",
        &tool,
        "M104 S0 A",
        &target,
        &format!("M620.6 I{initial} H-1 W1"),
        &wait,
    ]) {
        return Err("unexpected H3C startup heater sequence".into());
    }
    if !end
        .iter()
        .map(|l| super::code(l))
        .filter(|l| heat(l) || l.starts_with("M140 "))
        .eq(["M140 S0", "T65535", "M104 S0 T0", "M104 S0 T1", "M104 S0 G"])
    {
        return Err("unexpected H3C shutdown heater sequence".into());
    }
    Ok(())
}

/// Check the stock switching protocol before using a switch to delimit
/// an idle interval. The independent package verifier checks the actual
/// AMS addresses, park distances and sensor binding for each selection.
pub(super) fn change(block: &[&str], print: u16) -> Check<()> {
    let mut protocol = Vec::new();
    for line in block {
        let s = line.trim();
        if s.starts_with(";V") || s.starts_with("; VFLUSH_") {
            if let Some(f) = s.strip_prefix(";VG1 E0 F")
                && f.parse::<f32>().is_ok_and(|v| v.is_finite() && v > 0.)
            {
                protocol.push("virtual purge");
            } else {
                protocol.push(s);
            }
            continue;
        }
        let cmd = super::code(s);
        let op = cmd.split_whitespace().next().unwrap_or("");
        match op {
            "" | "G1" | "G387" | "M17" | "M83" | "M106" | "M204" | "M400" | "M620" | "M620.10"
            | "M620.11" | "M621" | "M650.5" | "M650.11" | "M983.3" | "M1015.4" | "M1015.5" => {}
            "M1002" if !cmd.contains("powerloss_resume_flag") => {}
            "M620.15" | "M628" | "M629" | "SYNC" | "M650.8" | "M622.1" | "M622" | "M623"
            | "M1002" => protocol.push(cmd),
            "M73" if cmd.starts_with("M73 P") || cmd.starts_with("M73 E") => {}
            "M620.6" => protocol.push("sensor"),
            _ if op.starts_with('T') => protocol.push("select"),
            _ => return Err(format!("unknown H3C switch command {op}")),
        }
    }
    if !protocol.into_iter().eq([
        "M650.8 C2",
        &format!("M620.15 C{print}"),
        "select",
        "; VFLUSH_START",
        "virtual purge",
        "SYNC T0",
        "; VFLUSH_END",
        "M628 S0",
        &format!(";VM109 S{print}"),
        "M629",
        "M622.1 S0",
        "M1002 judge_flag powerloss_resume_flag",
        "M622 J1",
        "M1002 set_flag powerloss_resume_flag=0",
        "M623",
        "sensor",
        "M650.8 C1",
    ]) {
        return Err("incomplete, nested or reordered H3C switch protocol".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bambu_3mf::thermal::schedule::{Change, reference::stock};

    fn one() -> (Stream, [Event; 2]) {
        (
            Stream {
                text: "start\nG1 X1 F500\nG1 X2 F500\nbegin\nT1\nend\nG1 X3 F500\nstop\n".into(),
                start: 1,
                end: 8,
                changes: vec![Change {
                    from: 0,
                    to: 1,
                    before: 3,
                    macro_start: 3,
                    select: 5,
                    after: 6,
                    first_layer: false,
                }],
            },
            [
                Event {
                    pos: 1,
                    tool: 1,
                    heating: true,
                    target: 210,
                },
                Event {
                    pos: 3,
                    tool: 0,
                    heating: false,
                    target: 0,
                },
            ],
        )
    }

    #[test]
    fn readback_rejects_missing_moved_and_malformed_heating_groups() {
        let (stream, events) = one();
        let valid = "start\nM632 S1 N R W\nM104 I1 S210 N0 W ;Multi extruder pre heating\nM633\nG1 X1 F500\nG1 X2 F500\nM400\nM104 I0 S0 N0 C ;Multi extruder pre cooling\nbegin\nT1\nend\nG1 X3 F500\nstop\n";
        stream.audit(valid, &events, stock()).unwrap();
        for (old, new) in [
            ("M633\n", ""),
            ("M400\n", ""),
            ("M632 S1", "M632 S0"),
            ("I1 S210", "I1 S211"),
            ("S0 N0 C", "S1 N0 C"),
            ("N0 W", "N1 W"),
            ("G1 X1", "G1 X7"),
            ("stop\n", "stop"),
            ("M633\n", "M633\nM104 S0\n"),
            ("M104 I0 S0", "M104 I0 S0 S210"),
        ] {
            assert!(
                stream
                    .audit(&valid.replace(old, new), &events, stock())
                    .is_err(),
                "{old} {new}"
            );
        }
        let mut moved = events;
        moved[0].pos += 1;
        assert!(stream.audit(valid, &moved, stock()).is_err());
        assert!(stream.audit(&stream.text, &events, stock()).is_err());
    }

    #[test]
    fn legal_handoffs_checked_even_if_emitter_and_readback_agree() {
        let (mut stream, mut events) = one();
        stream.check_windows(&events, 220, 10).unwrap();
        let [hot, cold] = events;
        for (a, b) in [
            (Event { tool: 0, ..hot }, cold),
            (Event { target: 220, ..hot }, cold),
            (Event { pos: 0, ..hot }, cold),
            (Event { pos: 4, ..hot }, cold),
            (hot, Event { target: 1, ..cold }),
            (hot, Event { tool: 1, ..cold }),
            (hot, Event { pos: 2, ..cold }),
        ] {
            assert!(
                stream.check_windows(&[a, b], 220, 10).is_err(),
                "{a:?} {b:?}"
            );
        }
        stream.changes[0].first_layer = true;
        assert!(stream.check_windows(&events, 220, 10).is_err());
        events[0].target = 220;
        stream.check_windows(&events, 220, 10).unwrap();
        // Last-use shutoff applies even after multiple visits. An incoming
        // tool may be parked and reheated across an intervening switch.
        stream.changes.push(Change {
            from: 1,
            to: 0,
            before: 12,
            macro_start: 12,
            select: 14,
            after: 15,
            first_layer: false,
        });
        stream.changes.push(Change {
            from: 0,
            to: 2,
            before: 20,
            macro_start: 20,
            select: 22,
            after: 23,
            first_layer: false,
        });
        let mut many = vec![
            events[0],
            Event {
                target: 120,
                ..cold
            },
            Event {
                pos: 8,
                tool: 2,
                ..hot
            },
            Event {
                pos: 9,
                tool: 0,
                ..hot
            },
            Event {
                pos: 12,
                tool: 1,
                ..cold
            },
            Event { pos: 20, ..cold },
        ];
        stream.check_windows(&many, 220, 10).unwrap();
        many[2].pos = 5;
        assert!(stream.check_windows(&many, 220, 10).is_err());
        many[2].pos = 8;
        many[5].target = 100;
        assert!(stream.check_windows(&many, 220, 10).is_err());
    }

    #[test]
    fn only_a_closed_perimeter_shares_the_departures_time() {
        use super::super::timeline;
        let walk = |last| {
            timeline(
                &[
                    "M83",
                    "; FEATURE: Outer wall",
                    "G1 X10 E1 F600",
                    "G1 Y10 E1",
                    "G1 X0 E1",
                    last,
                    "; WIPE_START",
                    "G1 X1 E-0.4",
                    "; WIPE_END",
                ],
                stock().clock,
            )
            .unwrap()
        };
        let open = walk("G1 Y0.25 E1");
        assert!(open.iter().all(|t| !t.seam));
        let closed = walk("G1 Y0 E1");
        assert_eq!(closed.len(), open.len() + 1);
        let i = closed.iter().position(|t| t.seam).unwrap();
        assert_eq!(closed[i].line, 6);
        assert_eq!(closed[i - 1].line, closed[i].line);
        assert_eq!(closed[i + 1].line, 8);
        assert!(closed[i].precise > closed[i - 1].precise);
        assert_eq!(closed[i].precise, closed[i + 1].precise);
    }

    #[test]
    fn progress_rejects_unindexed_body_travel_and_tool_mismatch() {
        let emit = |line, count| {
            super::super::progress::emit(
                &format!(
                    "G0 X5 F600\n; MACHINE_START_GCODE_END\n{line}\nG1 X9 F600\n; MACHINE_END_GCODE_START\n"
                ),
                stock(),
                count,
            )
        };
        assert!(emit("G1 X7 F600", 0).is_ok());
        for bad in ["G0 X7 F600", "G0\tX7 F600", "T1"] {
            assert!(emit(bad, 0).is_err(), "{bad}");
        }
        assert!(emit("G1 X7 F600", 1).is_err());
    }

    #[test]
    fn bad_motion_cannot_distort_the_clock_silently() {
        use super::super::timeline;
        let limits = stock().clock;
        let check = |s| timeline(&["G1 X2 F600", s, "G1 X5 F600"], limits);
        assert!(check("G1 X3 F600").is_ok());
        for bad in [
            "G1 X3 X6",
            "G1 Xbad",
            "G1 X1 F0",
            "G1 FNaN",
            "G1 Yinf",
            "G1 X2 S1",
            "G0 Y",
            "G3 I0 J0 P1",
            "G4 S-1",
            "M400 P1 S2",
            "M204 S1 S2",
            "N38 T1",
            "m104 S0",
            "G20",
            "M220 B",
            "M220 R",
            "M220 S50",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }
}
