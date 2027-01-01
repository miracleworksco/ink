//! Completion times for the stock H3C's linear, dedicated-hotend jobs.
//!
//! This clock is specific to timing the emitted motion stream. Estimated
//! wall time from the SDF planner cannot substitute for it. The reference
//! processor uses single precision for each block, accumulates in double
//! precision and uses whole seconds for heater placement.
use std::collections::{BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub speed: [f32; 4],
    pub acceleration: [f32; 4],
    pub jerk: [f32; 4],
    pub print: f32,
    pub travel: f32,
    pub retract: f32,
    pub prepare: f32,
    pub load: f32,
    pub unload: f32,
    pub switch: f32,
}

impl Limits {
    /// Studio GCode::print_machine_envelope for a single carriage with
    /// legacy Marlin limits. Print and travel share the same ceiling.
    pub(super) fn envelope(self) -> [String; 4] {
        let [ax, ay, az, ae] = self.acceleration;
        let [sx, sy, sz, se] = self.speed;
        let [jx, jy, jz, je] = self.jerk;
        [
            format!("M201 X{ax:.0} Y{ay:.0} Z{az:.0} E{ae:.0}"),
            format!("M203 X{sx:.0} Y{sy:.0} Z{sz:.0} E{se:.0}"),
            format!(
                "M204 P{:.0} R{:.0} T{:.0}",
                self.print, self.retract, self.travel
            ),
            format!("M205 X{jx:.2} Y{jy:.2} Z{jz:.2} E{je:.2}"),
        ]
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Tick {
    /// Number of lines already emitted, including this move.
    pub line: usize,
    pub seconds: f32,
    pub precise: f64,
    pub seam: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Role {
    #[default]
    Motion,
    Flush,
    Switch,
}

#[derive(Clone, Copy, Debug, Default)]
struct Segment {
    line: usize,
    length: f32,
    accel: f32,
    speed: f32,
    stop: f32,
    direction: [f32; 3],
    junction: f32,
    entry: f32,
    short: bool,
    role: Role,
    finalized_tail: bool,
    closes_perimeter: bool,
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0. { v } else { v.map(|x| x / norm) }
}

impl Segment {
    fn attainable(self, from: f32) -> f32 {
        (from * from + 2. * self.accel * self.length).sqrt()
    }

    fn duration(self, exit: f32) -> f32 {
        if self.role == Role::Switch {
            return 0.;
        }
        // Accelerate, cruise, brake. For a short move intersect the two
        // ramps to find the peak speed before computing travel time.
        let a = self.accel;
        let v = self.entry;
        let mut top = self.speed;
        let mut up = ((top * top - v * v) / (2. * a)).max(0.);
        let down = ((top * top - exit * exit) / (2. * a)).max(0.);
        let flat = self.length - up - down;
        if flat < 0. {
            up = ((2. * a * self.length - v * v + exit * exit) / (4. * a)).clamp(0., self.length);
            top = (v * v + 2. * a * up).sqrt();
        }
        let brake = up + flat.max(0.);
        let accel_time = ((v * v + 2. * a * up).sqrt() - v) / a;
        let brake_time = (top - (top * top - 2. * a * (self.length - brake)).max(0.).sqrt()) / a;
        accel_time + (brake - up) / top + brake_time
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delay {
    Any,
    Flush,
}

#[derive(Default)]
struct Lookahead {
    queue: Vec<Segment>,
    elapsed: f64,
    pending: VecDeque<(Delay, f32)>,
    ticks: Vec<Tick>,
}

impl Lookahead {
    // Studio buffers extra time when fewer than two motion blocks are
    // available. Adjacent waits of the same kind accrue on the first
    // eligible block, even if it belongs to an earlier selection.
    fn synchronize(&mut self, kind: Delay, seconds: f32) {
        if seconds > 0. {
            if let Some((_, duration)) = self.pending.back_mut().filter(|p| p.0 == kind) {
                *duration += seconds;
            } else {
                self.pending.push_back((kind, seconds));
            }
        }
        self.finish(0);
    }

    // Match the firmware model's 64-move horizon. Retaining motion across
    // a sync, or flushing on bare M400, shifts the subsequent boundaries.
    fn finish(&mut self, retain: usize) {
        let q = &mut self.queue;
        if q.len() < 2 {
            return;
        }
        for i in 1..q.len() {
            let p = q[i - 1];
            if p.short && p.entry < q[i].entry {
                q[i].entry = q[i].entry.min(p.attainable(p.entry));
            }
        }
        for i in (0..q.len() - 1).rev() {
            let next = q[i + 1].entry;
            let s = &mut q[i];
            if s.entry != s.junction {
                s.entry = if s.short && s.junction > next {
                    s.junction.min(s.attainable(next))
                } else {
                    s.junction
                };
            }
        }
        let n = q.len() - retain;
        for i in 0..n {
            let s = q[i];
            // A switch is a logical marker with no velocity. If a queued
            // move was already the end of a planned window, adding only a
            // marker keeps its previously computed braking profile.
            let exit = q.get(i + 1).map_or(s.stop, |next| {
                if s.finalized_tail && next.role == Role::Switch {
                    s.stop
                } else {
                    next.entry
                }
            });
            let extra = self
                .pending
                .pop_front_if(|(kind, _)| *kind == Delay::Any || s.role != Role::Motion);
            let seconds = s.duration(exit) + extra.map_or(0., |(_, t)| t);
            self.elapsed += f64::from(seconds);
            let tick = Tick {
                line: s.line,
                seconds: (self.elapsed as f32).trunc(),
                precise: self.elapsed,
                seam: false,
            };
            // Studio records a closed-loop seam with the preceding line ID.
            // That vertex receives the departure's completion time, and the
            // departure inherits it. Progress has no extra motion for a seam.
            if s.closes_perimeter
                && let Some(previous) = self.ticks.last()
            {
                self.ticks.push(Tick {
                    line: previous.line,
                    seam: true,
                    ..tick
                });
            }
            self.ticks.push(tick);
        }
        q.drain(..n);
        if let Some(last) = q.last_mut() {
            last.finalized_tail = true;
        }
    }

    fn push(&mut self, mut s: Segment, jerk: [f32; 4]) {
        s.junction = s.stop;
        if let Some(prev) = self.queue.last().filter(|p| p.speed > 0.0001) {
            // The discontinuity in direction bounds the common speed
            // through the corner. E-only moves have no XYZ direction.
            let before = unit(prev.direction);
            let after = unit(s.direction);
            let mut limit = f32::INFINITY;
            for k in 0..3 {
                let delta = (after[k] - before[k]).abs();
                if delta > 0. {
                    limit = limit.min(jerk[k] / delta);
                }
            }
            s.junction = if limit.is_finite() {
                limit.min(10000.)
            } else {
                prev.speed.min(s.speed)
            };
            if prev.stop.min(s.stop) > 0.99 * s.junction {
                s.junction = s.stop;
            }
        }
        let stop_limit = s.attainable(s.stop);
        s.entry = s.junction.min(stop_limit);
        s.short = s.speed > stop_limit;
        self.queue.push(s);
        if self.queue.len() > 256 {
            self.finish(64);
        }
    }
}

/// Timing depends on every axis, its signed distance and the modal feed.
/// Never silently treat a malformed/duplicate coordinate as an omitted one.
fn arguments(op: &str, args: &[&str], line: usize) -> Result<(), String> {
    let allowed = match op {
        "G0" | "G1" => "XYZEF",
        "G2" | "G3" => "XYZEFIJP",
        "G28" => "XYZPRTU",
        "G4" | "M400" => "SP",
        "G92" => "E",
        "SYNC" => "TR",
        "M204" => "PRTSZ",
        "G17" | "G21" | "G90" | "G91" | "M82" | "M83" => "",
        _ => return Ok(()),
    };
    let mut seen = 0u32;
    let bad = || format!("invalid {op} arguments at line {line}");
    for &word in args {
        let Some(key) = word.chars().next().filter(|&k| allowed.contains(k)) else {
            return Err(bad());
        };
        let mask = 1 << (key as u32 - 'A' as u32);
        if seen & mask != 0 {
            return Err(bad());
        }
        seen |= mask;
        if op == "G28" && word.len() == 1 && "XYZR".contains(key) {
            continue;
        }
        let n = word[1..].parse::<f32>().map_err(|_| bad())?;
        if !n.is_finite() || key == 'F' && n <= 0. || matches!(op, "G4" | "M400" | "SYNC") && n < 0.
        {
            return Err(bad());
        }
    }
    if (matches!(op, "M400" | "G4") && args.len() > 1)
        || (matches!(op, "G0" | "G1" | "G2" | "G3" | "G4") && args.is_empty())
    {
        return Err(bad());
    }
    Ok(())
}

fn arg(words: &[&str], key: char) -> Option<f32> {
    words
        .iter()
        .find_map(|w| w.strip_prefix(key)?.parse::<f32>().ok())
}

struct Motion {
    pos: [f64; 4],
    relative: bool,
    relative_e: bool,
    feed: f32,
    speed: [f32; 4],
    print: f32,
    travel: f32,
    retract: f32,
    prev: Segment,
}

impl Motion {
    fn step(
        &mut self,
        line: usize,
        op: &str,
        args: &[&str],
        limits: Limits,
    ) -> Result<Option<Segment>, String> {
        let homing = op == "G28";
        let arc = matches!(op, "G2" | "G3");
        if let Some(feed) = arg(args, 'F') {
            self.feed = feed * (1. / 60.);
        }
        let start = self.pos;
        let mut d = [0.; 4];
        for (k, key) in ['X', 'Y', 'Z', 'E'].into_iter().enumerate() {
            if homing {
                if k < 3
                    && (args.iter().any(|w| w.starts_with(key))
                        || !args.iter().any(|w| w.starts_with(['X', 'Y', 'Z'])))
                {
                    self.pos[k] = 0.;
                }
            } else if let Some(value) = arg(args, key) {
                let origin = if self.relative || (k == 3 && self.relative_e) {
                    start[k]
                } else {
                    0.
                };
                self.pos[k] = origin + f64::from(value);
            }
            d[k] = self.pos[k] - start[k];
        }
        let [x, y, z, e] = d;
        if !arc && d == [0.; 4] {
            return Ok(None);
        }
        let e_only = !arc && x == 0. && y == 0. && z == 0.;
        let extrusion = e > 0. && (x != 0. || y != 0.);
        let mut accel = if e_only {
            self.retract
        } else if extrusion {
            self.print
        } else {
            self.travel
        };
        let mut speed = self.feed;
        let direction;
        let length;
        if arc {
            // One full-circle lift at the end of the stock purge line.
            // Partial arcs need a different timing model.
            if x != 0. || y != 0. || e != 0. || arg(args, 'P') != Some(1.) {
                return Err(format!("unsupported arc at line {line}"));
            }
            let i = arg(args, 'I').unwrap_or_default();
            let j = arg(args, 'J').unwrap_or_default();
            // Studio stores the center in plate coordinates at f32 precision.
            let rel =
                |axis: usize, d: f32| (start[axis] + f64::from(d)) as f32 - start[axis] as f32;
            let (dx, dy) = (rel(0, i), rel(1, j));
            let radius = (dx * dx + dy * dy).sqrt();
            if !radius.is_finite() || radius <= 0. {
                return Err(format!("invalid arc radius at line {line}"));
            }
            let circumference = (f64::from(radius) * std::f64::consts::TAU) as f32;
            length = (f64::from(circumference * circumference) + z * z).sqrt() as f32;
            let sign = if op == "G3" { 1. } else { -1. };
            // Quantize the center before computing the tangent, just as for
            // the radius. Rounding here can turn coasting into a junction.
            direction = unit([sign * dy, -sign * dx, 0.]);
            speed = speed.min((self.print * radius).sqrt() / (circumference * (1. / length)));
            d[0] = circumference.into();
            d[1] = circumference.into();
        } else {
            length = if e_only {
                e.abs() as f32
            } else {
                ((x * x + y * y + z * z) as f32).sqrt()
            };
            direction = unit([x as f32, y as f32, z as f32]);
            // Short chords on a curve are also centripetally limited.
            let [u, v, _] = self.prev.direction;
            let [a, b, _] = direction;
            if (u != 0. || v != 0.) && (a != 0. || b != 0.) {
                let [u, v, _] = unit([u, v, 0.]);
                let [a, b, _] = unit([a, b, 0.]);
                let turn = (u - a).hypot(v - b);
                if turn > 0.00001 && turn < 0.5 {
                    let radius = x.hypot(y) as f32 / turn;
                    speed = speed.min((accel * radius).sqrt());
                }
            }
        }
        let inv = 1. / length;
        let axes = d.map(|d| f64::from(speed) * d.abs() * f64::from(inv));
        let mut scale = 1_f32;
        for k in 0..4 {
            if axes[k] > 0. {
                scale = scale.min((f64::from(self.speed[k]) / axes[k]) as f32);
            }
            let fraction = d[k].abs() * f64::from(inv);
            if f64::from(accel) * fraction > f64::from(limits.acceleration[k]) {
                accel = (f64::from(limits.acceleration[k]) / fraction) as f32;
            }
        }
        speed *= scale;
        let mut stop = if arc { self.prev.stop } else { speed };
        for k in 0..4 {
            if axes[k] * f64::from(scale) > f64::from(limits.jerk[k]) {
                stop = stop.min(limits.jerk[k]);
            }
        }
        if !length.is_finite()
            || length <= 0.
            || !speed.is_finite()
            || speed <= 0.
            || !accel.is_finite()
            || accel <= 0.
        {
            return Err(format!("invalid speed or distance at line {line}"));
        }
        self.prev = Segment {
            line,
            length,
            accel,
            speed,
            stop,
            direction,
            ..Default::default()
        };
        Ok(Some(self.prev))
    }
}

/// Carry the clock through preparation and the switch templates. In
/// particular the first visit to a tool has extra filament handling.
pub(super) fn timeline(lines: &[&str], caps: Limits) -> Result<Vec<Tick>, String> {
    let mut q = Lookahead::default();
    let mut state = Motion {
        pos: [0.; 4],
        relative: false,
        relative_e: false,
        feed: 0.,
        speed: caps.speed,
        print: caps.print,
        travel: caps.travel,
        retract: caps.retract,
        prev: Segment::default(),
    };
    let envelope = caps.envelope();
    let mut header = true;
    let mut override_saved = false;
    let mut envelope_start = None;
    let mut active = None;
    let mut loaded = BTreeSet::new();
    let mut probing = false;
    let mut ending = false;
    let mut surface = "";
    let mut first_vertex = None::<[f32; 3]>;
    let mut wiping = false;
    let mut flushing = false;
    for (index, raw) in lines.iter().enumerate() {
        let line = index + 1;
        let command = raw.trim();
        if let Some(feature) = command.strip_prefix("; FEATURE: ") {
            surface = feature;
        }
        if command == "; WIPE_START" {
            wiping = true;
        }
        if command == "; WIPE_END" {
            wiping = false;
        }
        match command {
            "; FLUSH_START" | "; VFLUSH_START" => flushing = true,
            "; FLUSH_END" | "; VFLUSH_END" => flushing = false,
            _ => {}
        }
        if command == "; MACHINE_END_GCODE_START" {
            ending = true;
        }
        if command == "; MACHINE_START_GCODE_END" {
            header = false;
        }
        let command = command
            .strip_prefix(";V")
            .filter(|s| s.starts_with("G1 "))
            .unwrap_or(command);
        let mut words = command
            .split(';')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        let Some(op) = words.next() else { continue };
        let args: Vec<_> = words.collect();
        arguments(op, &args, line)?;
        if op.starts_with(['N', 'n', 't', 'm', 'g']) {
            return Err(format!("numbered or lower-case command at line {line}"));
        }
        let number = |key| {
            arg(&args, key)
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("invalid {op} {key} at line {line}"))
        };
        match op {
            "G0" | "G1" | "G2" | "G3" | "G28" => {
                let [x, y, z, e] = state.pos;
                if let Some(mut s) = state.step(line, op, &args, caps)? {
                    if flushing && state.pos[3] != e {
                        s.role = Role::Flush;
                    }
                    let printing =
                        !wiping && state.pos[3] > e && (x != state.pos[0] || y != state.pos[1]);
                    let point = [x as f32, y as f32, z as f32];
                    if printing && surface == "Outer wall" {
                        first_vertex.get_or_insert(point);
                    } else if !(printing && surface == "Overhang wall")
                        && let Some(first) = first_vertex.take()
                    {
                        // Stock seam detector closes a loop below 0.25 mm.
                        s.closes_perimeter = point
                            .into_iter()
                            .zip(first)
                            .map(|(a, b)| (a - b) * (a - b))
                            .sum::<f32>()
                            < 0.0625;
                    }
                    q.push(s, caps.jerk);
                }
            }
            "G90" => state.relative = false,
            "G91" => state.relative = true,
            "M82" => state.relative_e = false,
            "M83" => state.relative_e = true,
            "G92" if args.len() == 1 => state.pos[3] = number('E')?.into(),
            "M201" if header && envelope_start.is_none() => {
                if !lines[index..]
                    .iter()
                    .take(4)
                    .copied()
                    .eq(envelope.iter().map(String::as_str))
                {
                    return Err("startup motion limits differ from scheduler settings".into());
                }
                envelope_start = Some(index);
            }
            "M203" | "M204" | "M205"
                if header && envelope_start.is_some_and(|start| index <= start + 3) => {}
            "M204" if ending && arg(&args, 'Z').is_some() => {}
            "M204" if args.len() == 1 => {
                let value = number('S')?;
                state.print = value.min(caps.print);
                state.travel = value.min(caps.travel);
            }
            "M400" | "G4" => {
                if let Some(t) = arg(&args, 'S').or_else(|| arg(&args, 'P').map(|v| v / 1000.)) {
                    q.synchronize(Delay::Any, t);
                }
            }
            "M622" if arg(&args, 'J') == Some(1.) => probing = true,
            "M623" => probing = false,
            "G29" if probing => q.synchronize(Delay::Any, caps.prepare),
            "SYNC" => {
                let t = number('T')?;
                if t != 0. && arg(&args, 'R') != Some(0.) {
                    return Err(format!("unsupported virtual flush at line {line}"));
                }
                q.synchronize(Delay::Any, t);
            }
            "M191" if arg(&args, 'S').is_some_and(|t| t > 40.) => {
                return Err("unsupported chamber heating".into());
            }
            "M221" if arg(&args, 'S') == Some(100.) => {}
            "M220" if !header && !ending && command == "M220 B" && !override_saved => {
                if lines.get(index + 1) != Some(&"M220 S100") {
                    return Err("missing speed normalization".into());
                }
                override_saved = true;
            }
            "M220" if command == "M220 R" && override_saved => override_saved = false,
            "M220"
                if args == ["S100"]
                    && (header
                        || ending
                        || (override_saved && index > 0 && lines[index - 1] == "M220 B")) => {}
            "G20" | "G92" | "M201" | "M203" | "M204" | "M205" | "M220" | "M221" | "M566" => {
                return Err(format!(
                    "unsupported timing command at line {line}: {command}"
                ));
            }
            "T65535" if ending => {}
            _ if op.starts_with('T') => {
                let tool = op[1..]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid tool at line {line}"))?;
                if active == Some(tool) {
                    continue;
                }
                let mut delay = if active.is_none() { 0. } else { caps.switch };
                if loaded.insert(tool) {
                    delay += caps.load;
                    if active.is_some() {
                        delay += caps.unload;
                    }
                }
                active = Some(tool);
                q.queue.push(Segment {
                    line,
                    role: Role::Switch,
                    ..Default::default()
                });
                q.synchronize(Delay::Flush, delay);
            }
            _ => {}
        }
    }
    q.finish(0);
    if override_saved {
        return Err("unrestored speed override".into());
    }
    if !q.elapsed.is_finite()
        || q.elapsed <= 0.
        || q.ticks.windows(2).any(|w| w[0].seconds > w[1].seconds)
    {
        return Err("invalid motion timeline".into());
    }
    Ok(q.ticks)
}
