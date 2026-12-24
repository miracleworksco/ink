//! `(attr threads ...)`: the tapped holes a body names, read one way by every tool.
//!
//! The value is text, `FRAMES=SPEC`, or a `(vec ...)` of such: FRAMES the frames at the holes'
//! mouths, z out of them (`*` any run of a name), SPEC the thread (`M6x1-6H ↧12`, `M6 THRU`,
//! `1/4-20 UNC`). The load refuses what is not that text, and several entries run into one
//! string (`"a-*=M3; b-*=M4"`), which no tool reads as two; it warns on the rest that
//! [`parse_entries`] refuses, which the tool reading a body's threads refuses with its part's
//! path.

use crate::Value;

/// One `FRAMES=SPEC` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadEntry {
    /// The frames' pattern, `*` any run of a name.
    pub pattern: String,
    /// The thread as written, trimmed.
    pub spec: String,
    /// The spec read as an ISO metric thread; `None` for another standard (`1/4-20 UNC`).
    pub metric: Option<MetricThread>,
}

/// An ISO metric thread spec as `(attr threads ...)` states it: `M6x1-6H ↧12`, `M6-6H THRU`,
/// `M4x0.7`. Size `M<major>[x<pitch>]` (no pitch: ISO 261 coarse), then an optional tolerance
/// class (`-6H`), then at most one extent: `↧<depth mm>` or `THRU`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetricThread {
    pub major_mm: f64,
    pub pitch_mm: f64,
    pub depth_mm: Option<f64>,
    pub thru: bool,
}

/// What an entry is, for a message that says it.
pub const USAGE: &str = "FRAMES=SPEC (\"tap-*=M6x1-6H ↧12\"): the frames at the tapped holes' mouths and their thread";

/// The entries as written: text, or a vec of text, each one `FRAMES=SPEC` at most. `Err` is the
/// message and a hint; several entries in one string are refused with the `(vec ...)` that
/// writes them. An entry without `=` passes here: [`parse_entries`] refuses it.
pub fn entry_texts(value: &Value) -> Result<Vec<&str>, (String, String)> {
    let usage = || "(attr threads \"tap-*=M6x1-6H ↧12\"), or (attr threads (vec \"a-*=M3x0.5-6H ↧7\" \"b-*=M4x0.7-6H ↧8\")) for more than one thread".to_string();
    let texts: Vec<&str> = match value {
        Value::Str(s) => vec![s.as_str()],
        Value::Vec(v) => v
            .iter()
            .map(|e| if let Value::Str(s) = e { Ok(s.as_str()) } else { Err((format!("attr threads holds a {}: each entry is text, {USAGE}", e.kind()), usage())) })
            .collect::<Result<_, _>>()?,
        other => return Err((format!("attr threads is a {}: it is text, {USAGE}, or a vec of such", other.kind()), usage())),
    };
    for t in &texts {
        if t.contains(';') || t.matches('=').count() > 1 {
            let pieces: Vec<&str> = t.split(';').map(str::trim).filter(|p| !p.is_empty()).collect();
            let hint = if pieces.len() > 1 && pieces.iter().all(|p| p.matches('=').count() == 1) {
                format!("(attr threads (vec {}))", pieces.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>().join(" "))
            } else {
                usage()
            };
            return Err((format!("multiple thread entries in one string \"{t}\": each entry is one FRAMES=SPEC; write (attr threads (vec ...)) with one per entry"), hint));
        }
    }
    Ok(texts)
}

/// Every entry of a body's `(attr threads ...)` on each frame it names, in the order named. An
/// entry is refused, never dropped: one [`entry_texts`] refuses, one that is not FRAMES=SPEC, a
/// metric spec that does not parse, a pattern that names no frame of the body, or a frame named
/// twice with two threads (the same thread twice is no error).
pub fn parse_entries(value: &Value, body_name: &str, frame_names: &[&str]) -> Result<Vec<(String, ThreadEntry)>, String> {
    let mut out: Vec<(String, ThreadEntry)> = Vec::new();
    for text in entry_texts(value).map_err(|(m, _)| m)? {
        let (pattern, spec) = match text.split_once('=').map(|(f, t)| (f.trim(), t.trim())) {
            Some((f, t)) if !f.is_empty() && !t.is_empty() => (f, t),
            _ => return Err(format!("(attr threads \"{text}\") is not {USAGE}")),
        };
        let metric = MetricThread::parse(spec).map_err(|e| format!("(attr threads \"{text}\"): {e}"))?;
        let entry = ThreadEntry { pattern: pattern.to_string(), spec: spec.to_string(), metric };
        let named: Vec<&str> = frame_names.iter().copied().filter(|f| glob_match(pattern, f)).collect();
        if named.is_empty() {
            return Err(format!(
                "(attr threads \"{text}\") names no frame of body {body_name}: a tapped hole is named by the frame at its mouth, z out of it. Its frames: {}",
                if frame_names.is_empty() { "none".to_string() } else { frame_names.join(", ") }
            ));
        }
        for frame in named {
            match out.iter().find(|(f, _)| f == frame) {
                Some((_, e)) if e.spec != spec => return Err(format!("(attr threads ...) names frame {frame} twice: {} and {spec}", e.spec)),
                Some(_) => {}
                None => out.push((frame.to_string(), entry.clone())),
            }
        }
    }
    Ok(out)
}

/// Whether `name` is `pattern`, each `*` of it any run of characters.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut name) = name.strip_prefix(head) else { return false };
    let mut pieces: Vec<&str> = rest.split('*').collect();
    let tail = pieces.pop().unwrap_or("");
    for piece in pieces {
        let Some(k) = name.find(piece) else { return false };
        name = &name[k + piece.len()..];
    }
    name.ends_with(tail)
}

/// ISO 261 coarse pitches, by major diameter (mm).
#[rustfmt::skip]
pub const ISO_COARSE: [(f64, f64); 32] = [
    (1.0, 0.25), (1.2, 0.25), (1.4, 0.3), (1.6, 0.35), (2.0, 0.4), (2.5, 0.45), (3.0, 0.5), (3.5, 0.6),
    (4.0, 0.7), (5.0, 0.8), (6.0, 1.0), (8.0, 1.25), (10.0, 1.5), (12.0, 1.75), (14.0, 2.0), (16.0, 2.0),
    (18.0, 2.5), (20.0, 2.5), (22.0, 2.5), (24.0, 3.0), (27.0, 3.0), (30.0, 3.5), (33.0, 3.5), (36.0, 4.0),
    (39.0, 4.0), (42.0, 4.5), (45.0, 4.5), (48.0, 5.0), (52.0, 5.0), (56.0, 5.5), (60.0, 5.5), (64.0, 6.0),
];

impl MetricThread {
    /// `Ok(None)`: a spec of another standard (it does not start `M<digit>`).
    pub fn parse(spec: &str) -> Result<Option<Self>, String> {
        let mut words = spec.split_whitespace();
        let size = words.next().unwrap_or("");
        let Some(rest) = size.strip_prefix('M').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) else {
            if size.strip_prefix('m').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
                return Err(format!("'{size}' is no ISO metric size: write it M{}", &size[1..]));
            }
            return Ok(None);
        };
        let mm = |s: &str, what: &str| s.parse::<f64>().ok().filter(|v| *v > 0.0 && v.is_finite()).ok_or_else(|| format!("'{s}' in '{spec}' is no {what} in mm"));
        let (dims, class) = rest.split_once('-').map_or((rest, None), |(d, c)| (d, Some(c)));
        if let Some(c) = class
            && (c.is_empty() || !c.chars().all(|ch| ch.is_ascii_alphanumeric()))
        {
            return Err(format!("'-{c}' in '{spec}' is no tolerance class (6H, 6g)"));
        }
        let (major, pitch) = match dims.split_once(['x', '×']) {
            Some((d, p)) => (mm(d, "major diameter")?, mm(p, "pitch")?),
            None => {
                let d = mm(dims, "major diameter")?;
                let p = ISO_COARSE.iter().find(|c| c.0 == d).map(|c| c.1).ok_or_else(|| format!("M{dims} has no ISO coarse pitch: state its pitch (M{dims}x1)"))?;
                (d, p)
            }
        };
        if pitch >= major {
            return Err(format!("'{spec}' has a pitch of {pitch} mm, not under its major diameter {major} mm"));
        }
        let (mut depth, mut thru, mut extents) = (None, false, 0);
        while let Some(w) = words.next() {
            if let Some(d) = w.strip_prefix('↧') {
                let d = if d.is_empty() { words.next().ok_or_else(|| format!("'↧' in '{spec}' states no depth"))? } else { d };
                depth = Some(mm(d, "depth")?);
            } else if w == "THRU" {
                thru = true;
            } else {
                return Err(format!("'{w}' in '{spec}' is neither a depth (↧12) nor THRU"));
            }
            extents += 1;
        }
        if extents > 1 {
            return Err(format!("'{spec}' states its extent twice"));
        }
        Ok(Some(MetricThread { major_mm: major, pitch_mm: pitch, depth_mm: depth, thru }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn text(s: &str) -> Value {
        Value::Str(s.into())
    }

    fn texts(v: &[&str]) -> Value {
        Value::Vec(Arc::new(v.iter().map(|s| text(s)).collect()))
    }

    const FRAMES: [&str; 3] = ["a-0", "a-1", "b-0"];

    #[test]
    fn one_string_and_a_vec_read_alike() {
        let one = parse_entries(&text("a-*=M3x0.5-6H ↧7"), "plate", &FRAMES).unwrap();
        assert_eq!(one.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>(), ["a-0", "a-1"]);
        assert_eq!(one[0].1.metric, Some(MetricThread { major_mm: 3.0, pitch_mm: 0.5, depth_mm: Some(7.0), thru: false }));
        let two = parse_entries(&texts(&["a-*=M3x0.5-6H ↧7", "b-0=M4-6H THRU"]), "plate", &FRAMES).unwrap();
        assert_eq!(two.len(), 3);
        assert_eq!(
            two[2],
            (
                "b-0".into(),
                ThreadEntry { pattern: "b-0".into(), spec: "M4-6H THRU".into(), metric: Some(MetricThread { major_mm: 4.0, pitch_mm: 0.7, depth_mm: None, thru: true }) }
            )
        );
        // Another standard is read, not refused; the same thread twice is no conflict.
        let unc = parse_entries(&texts(&["a-*=1/4-20 UNC", "a-0=1/4-20 UNC"]), "plate", &FRAMES).unwrap();
        assert!(unc.len() == 2 && unc.iter().all(|(_, e)| e.metric.is_none() && e.spec == "1/4-20 UNC"), "{unc:?}");
    }

    #[test]
    fn several_entries_in_one_string_are_refused_with_the_vec_that_writes_them() {
        let (msg, hint) = entry_texts(&text("a-*=M3x0.5-6H ↧7; b-*=M4x0.7-6H ↧8")).unwrap_err();
        assert!(msg.starts_with("multiple thread entries in one string"), "{msg}");
        assert_eq!(hint, r#"(attr threads (vec "a-*=M3x0.5-6H ↧7" "b-*=M4x0.7-6H ↧8"))"#);
        for bad in ["a-*=M3 b-*=M4", "a-*=M3=M4", "a-*=M3;"] {
            let (msg, hint) = entry_texts(&texts(&["b-0=M4", bad])).unwrap_err();
            assert!(msg.starts_with("multiple thread entries") && hint.contains("(vec "), "{bad}: {msg} / {hint}");
        }
        let (msg, _) = entry_texts(&Value::Vec(Arc::new(vec![text("a-0=M3"), Value::Vec(Arc::new(vec![]))]))).unwrap_err();
        assert!(msg.contains("holds a"), "{msg}");
        assert!(parse_entries(&text("a-*=M3; b-*=M4"), "plate", &FRAMES).unwrap_err().starts_with("multiple thread entries"));
    }

    #[test]
    fn a_malformed_entry_is_refused_never_dropped() {
        for (entry, says) in [
            ("a-*M3x0.5", "is not FRAMES=SPEC"),
            ("a-*=", "is not FRAMES=SPEC"),
            ("c-*=M3x0.5", "names no frame of body plate"),
            ("a-*=M7", "no ISO coarse pitch"),
            ("a-*=M3xq", "is no pitch"),
            ("a-*=m3x0.5", "write it M3x0.5"),
            ("a-*=M3x0.5 ↧1x2", "is no depth"),
            ("a-*=M3x0.5 deep", "neither a depth"),
            ("a-*=M3x0.5 ↧7 THRU", "extent twice"),
            ("a-*=M3x3", "not under its major diameter"),
        ] {
            let e = parse_entries(&text(entry), "plate", &FRAMES).unwrap_err();
            assert!(e.contains(says), "{entry}: {e}");
        }
        let e = parse_entries(&texts(&["a-*=M3x0.5", "a-0=M4"]), "plate", &FRAMES).unwrap_err();
        assert!(e.contains("names frame a-0 twice"), "{e}");
    }

    #[test]
    fn a_star_is_any_run_of_a_name() {
        for (p, n, is) in [("a-*", "a-0", true), ("a-*", "b-0", false), ("*-0", "rotor-tap-0", true), ("r*t*0", "rotor-tap-0", true), ("tap", "tap-0", false), ("*", "", true)] {
            assert_eq!(glob_match(p, n), is, "{p} {n}");
        }
    }
}
