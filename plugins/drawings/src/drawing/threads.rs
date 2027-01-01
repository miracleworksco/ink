//! Thread designations, held to the holes they name: one that names no hole refuses the
//! drawing, since a plain bore lettered where a tapped hole was asked for sends a shop the wrong
//! part. The refusal names each, and the hole nearest it with what would name it. One lettered on
//! a bore it cannot be cut in (`M8×1.25` on a Ø2.5 hole, `M6×1` on a Ø6.6 clearance hole) refuses
//! it too, naming the hole, its diameter and the bore the thread needs (`every_thread_fits`).
//!
//! A thread is named at a point of its hole's bore (a hole a circle bounds), or by the frame at
//! its mouth: a thread modelled as a helix is no circle, and its frame says where it is and
//! which way it runs. A helix no frame marks is found by its teeth (`features::helices`) and
//! named at a point of its bore like any hole. And the holes nothing calls out, at a frame or a
//! helix, are told (`Uncalled`): a drawing is never silent about a hole it knows it left off.

use crate::features::{Helix, Hole, Pocket, RimGap, Slot, ThreadIn, opening};
use crate::geom::{P, dist, dot, sub};
use crate::model::{Model, NamedBy, Tap, named_frames};
use crate::text::number;
use crate::trace::Camera;
use ink_core::V3;

/// Why a model was not drawn.
#[derive(Debug)]
pub enum DrawError {
    /// The model or its sheet cannot be drawn so.
    Model(String),
    /// Thread designations the caller named that name no hole.
    Threads(UnmatchedThreads),
    /// What the caller asked for names nothing of the model (a thread's frames): an input error.
    Input(String),
}

/// The thread designations that named no hole, of all the caller named.
#[derive(Debug)]
pub struct UnmatchedThreads {
    pub requested: usize,
    pub unmatched: Vec<UnmatchedThread>,
    /// An assembly's holes are not called out, so no designation names one.
    pub assembly: bool,
}

#[derive(Debug)]
pub struct UnmatchedThread {
    /// The model point it was named at.
    pub at: V3,
    /// Its designation, as lettered (`M3×0.5-6H`).
    pub thread: String,
    pub nearest: Option<NearestHole>,
    /// The frame at a hole no circle was traced round (a modelled thread) whose axis passes
    /// nearest, and how far off (mm): the frame names that hole.
    pub frame: Option<(String, f64)>,
}

/// The called hole whose axis passes nearest a thread's point.
#[derive(Debug)]
pub struct NearestHole {
    /// The view it is called out on.
    pub view: String,
    pub dia: f64,
    /// How far the thread's point is from its axis, between its ends (mm).
    pub off: f64,
    /// A point on its axis, half way down its own bore, that names it.
    pub at: V3,
}

impl From<String> for DrawError {
    fn from(e: String) -> DrawError {
        DrawError::Model(e)
    }
}

impl From<&str> for DrawError {
    fn from(e: &str) -> DrawError {
        DrawError::Model(e.into())
    }
}

impl std::fmt::Display for DrawError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            DrawError::Model(e) | DrawError::Input(e) => f.write_str(e),
            DrawError::Threads(u) => write!(f, "{u}"),
        }
    }
}

impl std::error::Error for DrawError {}

/// A model point as `--thread` takes one: `X,Y,Z`.
fn point(p: V3) -> String {
    p.map(|v| number(v, 3)).join(",")
}

impl std::fmt::Display for UnmatchedThreads {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let n = self.unmatched.len();
        write!(
            f,
            "{n} --thread designation{} named no hole ({}/{} matched), so nothing was drawn: a thread is never dropped for a plain bore",
            if n == 1 { "" } else { "s" },
            self.requested - n,
            self.requested
        )?;
        if self.assembly {
            write!(f, "; an assembly's holes are not called out, so draw the tapped part with --target")?;
        }
        for u in &self.unmatched {
            write!(f, "\n  --thread={}={}: ", point(u.at), u.thread.replace('\u{d7}', "x"))?;
            match &u.nearest {
                Some(h) => write!(
                    f,
                    "the nearest hole is \u{d8}{} ({} view), its axis {} mm away; --thread={}={} names it",
                    number(h.dia, 3),
                    h.view,
                    number(h.off, 3),
                    point(h.at),
                    u.thread.replace('\u{d7}', "x")
                )?,
                None => write!(f, "no hole is called out")?,
            }
            if let Some((frame, off)) = &u.frame {
                write!(
                    f,
                    "; frame {frame} is at a hole no circle was traced round (a modelled thread is none), its axis {} mm away: --thread={frame}={} names it",
                    number(*off, 3),
                    u.thread.replace('\u{d7}', "x")
                )?;
            }
        }
        Ok(())
    }
}

/// A called hole's axis in model space: its ends, and a point on it that names its own bore.
pub(super) struct Axis {
    view: String,
    dia: f64,
    ends: (V3, V3),
    inside: V3,
}

impl Axis {
    /// The axis of `hole`, called on `view`, one of whose centres runs from `a` (at depth
    /// `span.0` of the view it was found in) to `b` (at `span.1`).
    pub(super) fn of(view: &str, hole: &Hole, a: V3, b: V3) -> Axis {
        // Half way down its own bore, clear of its counterbores, where a point names the bore.
        let (from, to) = hole.span;
        let lo = from + hole.cbore.map_or(0.0, |c| c.1);
        let hi = to - hole.cbore_far.map_or(0.0, |c| c.1);
        let f = if to > from { (0.5 * (lo + hi) - from) / (to - from) } else { 0.0 };
        Axis { view: view.into(), dia: hole.dia, ends: (a, b), inside: std::array::from_fn(|k| a[k] + f * (b[k] - a[k])) }
    }

    /// How far `p` is from the axis between its ends.
    fn off(&self, p: V3) -> f64 {
        let (a, b) = self.ends;
        let ab: V3 = std::array::from_fn(|k| b[k] - a[k]);
        let ap: V3 = std::array::from_fn(|k| p[k] - a[k]);
        let len2: f64 = ab.iter().map(|v| v * v).sum();
        let t = if len2 > 0.0 { (ab.iter().zip(ap).map(|(u, v)| u * v).sum::<f64>() / len2).clamp(0.0, 1.0) } else { 0.0 };
        (0..3).map(|k| (ap[k] - t * ab[k]).powi(2)).sum::<f64>().sqrt()
    }
}

/// How far `p` is from the line down a frame's hole: from its mouth `at`, inward against `out`.
fn off_axis(p: V3, at: V3, out: V3) -> f64 {
    let ap: V3 = std::array::from_fn(|k| p[k] - at[k]);
    let t = ink_core::v3::dot(ap, out).min(0.0);
    (0..3).map(|k| (ap[k] - t * out[k]).powi(2)).sum::<f64>().sqrt()
}

/// Refuse the drawing where any of the caller's `threads` names none of the `called` holes,
/// naming each with the hole whose axis (of `axes`) passes nearest its point, and the frame at
/// an `uncalled` hole whose axis does.
pub(super) fn every_thread_named(threads: &[(V3, String)], called: &[(String, Hole)], axes: &[Axis], uncalled: &[Uncalled], assembly: bool) -> Result<(), DrawError> {
    if let Some(k) = called.iter().find_map(|(_, h)| h.thread_conflict) {
        let (at, spec) = &threads[k];
        return Err(DrawError::Input(format!(
            "--thread={}={} conflicts with another designation on the same hole. A callout supports one thread on one step.",
            point(*at),
            spec.replace('×', "x")
        )));
    }
    let unmatched: Vec<UnmatchedThread> = threads
        .iter()
        .enumerate()
        .filter(|(k, _)| !called.iter().any(|(_, h)| h.named_by.contains(k)))
        .map(|(_, (at, thread))| UnmatchedThread {
            at: *at,
            thread: thread.clone(),
            nearest: axes.iter().map(|x| (x, x.off(*at))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(x, off)| NearestHole { view: x.view.clone(), dia: x.dia, off, at: x.inside }),
            frame: uncalled.iter().filter_map(|u| Some((u.frame.clone()?, off_axis(*at, u.at, u.out)))).min_by(|a, b| a.1.total_cmp(&b.1)),
        })
        .collect();
    if unmatched.is_empty() { Ok(()) } else { Err(DrawError::Threads(UnmatchedThreads { requested: threads.len(), unmatched, assembly })) }
}

/// The tapped holes a drawing calls by the frames at their mouths: the part's own (its record's
/// or the model's, `Part::taps`) and those the caller names (`FRAMES=SPEC`, which a frame's own
/// gives way to). One of the caller's that names no frame is refused, as is any of an assembly.
pub(super) fn named_taps(model: &Model, frame_threads: &[(String, String)], assembly: bool) -> Result<Vec<Tap>, DrawError> {
    if assembly {
        return match frame_threads.first() {
            Some((frames, thread)) => {
                Err(DrawError::Input(format!("--thread={frames}={}: an assembly's holes are not called out, so draw the tapped part with --target", thread.replace('\u{d7}', "x"))))
            }
            None => Ok(Vec::new()),
        };
    }
    let part = &model.parts[0];
    let mut taps: Vec<Tap> = Vec::new();
    for (pattern, thread) in frame_threads {
        let named = named_frames(&part.frames, pattern);
        if named.is_empty() {
            let known: Vec<&str> = part.frames.iter().map(|f| f.name.as_str()).collect();
            return Err(DrawError::Input(format!(
                "--thread={pattern}={}: no frame of {} is named {pattern}, so nothing was drawn: a thread is never dropped. A tapped hole is named by the frame at its mouth, z out of it; its frames: {}",
                thread.replace('\u{d7}', "x"),
                part.name,
                if known.is_empty() { "none".to_string() } else { known.join(", ") }
            )));
        }
        for f in named {
            match taps.iter().find(|t| t.frame == f.name) {
                Some(t) if t.thread != *thread => {
                    return Err(DrawError::Input(format!("--thread names frame {} twice: {} and {}", f.name, t.thread.replace('\u{d7}', "x"), thread.replace('\u{d7}', "x"))));
                }
                Some(_) => {}
                None => taps.push(Tap { frame: f.name.clone(), at: f.at, out: f.out, thread: thread.clone(), by: NamedBy::Caller }),
            }
        }
    }
    if part.mirror {
        for tap in &taps {
            let explicit = tap.thread.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("LH") || w.eq_ignore_ascii_case("RH"));
            if !explicit {
                return Err(DrawError::Input(format!("Mirroring reverses thread handedness. Include LH or RH in the designation for {}.", tap.frame)));
            }
        }
    }
    let own: Vec<Tap> = part.taps.iter().filter(|t| !taps.iter().any(|c| c.frame == t.frame)).cloned().collect();
    if part.mirror
        && let Some(t) = own.first()
    {
        return Err(DrawError::Input(format!("Mirroring reverses thread handedness. Name each reflected thread explicitly with --thread={}=SPEC.", t.frame)));
    }
    taps.extend(own);
    Ok(taps)
}

/// Refuse the drawing where a tapped hole the model or the caller named by its frame was called
/// out on no view (`called`, by its place in `taps`): the frame is at no hole, or no view was
/// made down its z. A catalog record's is left to its record.
pub(super) fn every_tap_called(taps: &[Tap], called: &[(String, Hole)]) -> Result<(), DrawError> {
    for (_, hole) in called {
        for &k in &hole.taps {
            let tap = &taps[k];
            if tap.by == NamedBy::Caller && hole.thread.as_deref() != Some(tap.thread.to_uppercase().as_str()) {
                return Err(DrawError::Input(format!("Conflicting thread designations at frame {}. Specify one thread per bore.", tap.frame)));
            }
        }
    }
    let missed: Vec<&Tap> = taps.iter().enumerate().filter(|(k, t)| t.by != NamedBy::Record && !called.iter().any(|(_, h)| h.taps.contains(k))).map(|(_, t)| t).collect();
    let Some(first) = missed.first() else { return Ok(()) };
    let frames: Vec<String> = missed.iter().map(|t| format!("{} ({})", t.frame, t.thread.replace('\u{d7}', "x"))).collect();
    let e = format!(
        "{} thread{} named by frame {} at no hole, so nothing was drawn: a thread is never dropped. {}: the frame at a tapped hole's mouth is on its axis, z out of it, with the hole open under it and walled in across",
        missed.len(),
        if missed.len() == 1 { " is" } else { "s are" },
        if missed.len() == 1 { "is" } else { "are" },
        frames.join(", ")
    );
    Err(if first.by == NamedBy::Caller { DrawError::Input(e) } else { DrawError::Model(e) })
}

/// The number at the start of `s` (digits and a point), and what follows it.
fn leading_number(s: &str) -> Option<(f64, &str)> {
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let v = s[..end].parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)?;
    Some((v, &s[end..]))
}

/// A thread's major diameter and pitch (mm), read off its designation as lettered: ISO metric
/// (`M6×1-6H`, `M5 × 0.8`, `M4`, which is ISO 261's coarse pitch) or Unified (`#10-32 UNF`,
/// `.138-32 (#6-32)`, `1/4-20 UNC`, `1 1/16-12 UN/UNF`). `None` for any other: a pipe thread's
/// size is no diameter (`1/8 NPT`, `G1/4`, `R1/8`), and a trapezoidal or Acme one is not read.
pub(crate) fn thread_size(spec: &str) -> Option<(f64, f64)> {
    let up = spec.trim().to_uppercase();
    if let Some(rest) = up.strip_prefix('M').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let (d, rest) = leading_number(rest)?;
        let pitch = match rest.trim_start().strip_prefix(['X', '\u{d7}']) {
            Some(p) => leading_number(p.trim_start())?.0,
            None => ink_lang::threads::MetricThread::parse(&format!("M{d}")).ok()??.pitch_mm,
        };
        return (pitch > 0.0 && pitch < d).then_some((d, pitch));
    }
    let other = ["NPT", "NPTF", "NPS", "NPSM", "NPSF", "BSP", "BSPP", "BSPT", "BSW", "BSF", "ACME", "STUB", "TR", "PG"];
    if up.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| other.contains(&w)) {
        return None;
    }
    // `SIZE-TPI`, its size `#N`, `N`, `.DDD`, `A/B`, or a whole number of inches and `A/B`.
    let words: Vec<&str> = up.split_whitespace().collect();
    let k = words.iter().position(|w| w.contains('-'))?;
    let (size, tpi) = words[k].split_once('-')?;
    let (tpi, _) = leading_number(tpi).filter(|(t, _)| *t > 0.0)?;
    let size = size.trim_end_matches('"');
    let number = |n: f64| (n.fract() == 0.0 && n <= 12.0).then_some(0.060 + 0.013 * n);
    let inches = if let Some(n) = size.strip_prefix('#') {
        number(leading_number(n).filter(|(_, r)| r.is_empty())?.0)?
    } else if let Some((a, b)) = size.split_once('/') {
        let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok().filter(|b| *b > 0)?);
        let whole = k.checked_sub(1).and_then(|j| words[j].parse::<u32>().ok()).unwrap_or(0);
        whole as f64 + a as f64 / b as f64
    } else {
        let (n, rest) = leading_number(size)?;
        if !rest.is_empty() {
            return None;
        }
        if size.contains('.') {
            n
        } else if tpi >= 24.0 {
            // A whole number with a fine pitch is a number size (`10-32`); with a coarse one,
            // inches (`1-8`). Neither is read past where the two overlap.
            number(n)?
        } else if tpi <= 20.0 && n >= 1.0 {
            n
        } else {
            return None;
        }
    };
    let (d, pitch) = (25.4 * inches, 25.4 / tpi);
    (pitch < d).then_some((d, pitch))
}

/// The bores (mm across) a thread of major diameter `d` and pitch `p` is lettered on: from its
/// screw's root (ISO 68-1's external minor diameter, `d - 1.226869 p`: a narrower bore is
/// a smaller thread's tap drill, and the screw's core would not pass) to `d` as near as a size
/// prints (a wider one leaves no thread to cut: a clearance hole). A hole read `across` its mouth
/// (a thread modelled as a helix, whose void is cut clear of the screw's crests) may stand a
/// quarter pitch wider a side. Not every plain bore between is one (`thread_bore`).
fn tappable(d: f64, p: f64, across: bool) -> (f64, f64) {
    let slack = 0.005 + 1e-3 * d;
    (d - 1.226869 * p - slack, d + if across { 0.5 * p + slack } else { NOMINAL_MM })
}

/// How near its thread's major diameter (mm) a bore modelled at it is: half of what a size
/// prints to, so `M6` on Ø6.01 is no nominal bore.
const NOMINAL_MM: f64 = 0.005;

/// What the bore under a thread is, read against the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadBore {
    /// A tap drill: stock is left in it for the thread to be cut or formed in.
    Pilot,
    /// The thread's major diameter, standing for the thread: no tap drill is modelled, and a
    /// bore cut to this size holds no thread.
    Nominal,
    /// A thread modelled as a helix, read across its mouth.
    Modelled,
}

impl ThreadBore {
    pub fn word(self) -> &'static str {
        match self {
            ThreadBore::Pilot => "pilot",
            ThreadBore::Nominal => "nominal",
            ThreadBore::Modelled => "modelled",
        }
    }
}

/// The widest tap drill of a thread: a forming tap's, which leaves `0.4 p` of the diameter to
/// be raised into crests (a cutting tap's is narrower). A wider bore has too little left.
fn widest_pilot(d: f64, p: f64) -> f64 {
    d - 0.4 * p
}

/// What a `bore` lettered with a thread of major diameter `d` and pitch `p` is, or why that
/// thread cannot be cut in it. A plain bore is a tap drill (from the screw's root to
/// `widest_pilot`) or the thread's nominal diameter standing for it; between the two it is
/// neither, and past the nominal a clearance hole.
fn thread_bore(d: f64, p: f64, bore: f64, across: bool) -> Result<ThreadBore, &'static str> {
    let (lo, hi) = tappable(d, p, across);
    if bore < lo {
        Err("narrower than its screw's root diameter (a smaller thread's tap drill)")
    } else if bore > hi {
        Err("wider than its major diameter: no thread is left to cut (a clearance hole)")
    } else if across {
        Ok(ThreadBore::Modelled)
    } else if bore <= widest_pilot(d, p) + 0.005 + 1e-3 * d {
        Ok(ThreadBore::Pilot)
    } else if bore >= d - NOMINAL_MM {
        Ok(ThreadBore::Nominal)
    } else {
        Err("wider than any tap drill for it and short of its nominal diameter: too little is left to cut a thread in")
    }
}

/// Whether a hole `width` across its mouth can be `thread`'s helix (`tappable`); a designation
/// `thread_size` does not read is held to no width.
pub(crate) fn cut_across(thread: &str, width: f64) -> bool {
    thread_size(thread).is_none_or(|(d, p)| thread_bore(d, p, width, true).is_ok())
}

/// The bore a called hole's thread is in, and whether it is read across a helix's mouth.
pub(super) fn threaded_bore(h: &Hole) -> Option<(f64, bool)> {
    let bore = match h.thread_in {
        ThreadIn::Bore => Some(h.dia),
        ThreadIn::Cbore => h.cbore.map(|c| c.0),
        ThreadIn::CboreFar => h.cbore_far.map(|c| c.0),
    };
    bore.map(|b| (b, h.across && h.thread_in == ThreadIn::Bore))
}

/// Refuse the drawing where a thread is lettered on a bore it cannot be cut in (`thread_bore`):
/// `M8×1.25` on a Ø2.5 hole, `M6×1` on a Ø6.6 clearance hole or a Ø5.8 one no tap drill is as
/// wide as. Each is named, with the bore its thread needs. `mouth` is a called hole's mouth in
/// model space (its view, its centre there and its depth). A designation of a standard
/// `thread_size` does not read is left as named. Every other is told what its bore is
/// (`Hole::thread_bore`): the sheet says nothing of a tap drill where none is modelled.
pub(super) fn every_thread_fits(called: &mut [(String, Hole)], taps: &[Tap], mouth: impl Fn(&str, P, f64) -> V3) -> Result<(), DrawError> {
    let mut misfits = Vec::new();
    let mut caller = false;
    for (view, h) in called {
        let Some(thread) = &h.thread else { continue };
        let Some((d, p)) = thread_size(thread) else { continue };
        let Some((bore, across)) = threaded_bore(h) else { continue };
        let why = match thread_bore(d, p, bore, across) {
            Ok(kind) => {
                h.thread_bore = Some(kind);
                continue;
            }
            Err(why) => why,
        };
        caller |= !h.named_by.is_empty() || h.taps.iter().any(|&k| matches!(taps[k].by, NamedBy::Caller | NamedBy::Point));
        let lettered = thread.replace('\u{d7}', "x");
        let needs = if across {
            "its screw's root to its major diameter".to_string()
        } else {
            format!("a tap drill up to \u{d8}{}, or its nominal \u{d8}{} standing for the thread", number(widest_pilot(d, p), 3), number(d, 3))
        };
        misfits.push(format!(
            "{} on the \u{d8}{} hole at {}, {view} view: {lettered} is tapped in a \u{d8}{} to \u{d8}{} bore ({needs}), and \u{d8}{} is {why}",
            lettered,
            number(bore, 3),
            placed(h, taps, mouth(view, h.at[0], if h.far_side { h.span.1 } else { h.span.0 })),
            number(d - 1.226869 * p, 3),
            number(d, 3),
            number(bore, 3),
        ));
    }
    if misfits.is_empty() {
        return Ok(());
    }
    let n = misfits.len();
    let e = format!(
        "{n} thread{} cannot be cut in the bore{} lettered with {}, so nothing was drawn: a thread is never lettered on a hole it cannot be tapped in.\n  {}",
        if n == 1 { "" } else { "s" },
        if n == 1 { "" } else { "s" },
        if n == 1 { "it" } else { "them" },
        misfits.join("\n  ")
    );
    Err(if caller { DrawError::Input(e) } else { DrawError::Model(e) })
}

/// Where a called hole is, for a message: its mouth `at`, how many more are like it, and the
/// frames that name it.
fn placed(h: &Hole, taps: &[Tap], at: V3) -> String {
    let frames: Vec<&str> = h.taps.iter().map(|&k| taps[k].frame.as_str()).filter(|f| !f.is_empty()).collect();
    format!(
        "({}){}{}",
        point(at).replace(',', ", "),
        if h.at.len() > 1 { format!(" and {} more like it", h.at.len() - 1) } else { String::new() },
        if frames.is_empty() { String::new() } else { format!(" (frame {})", frames.join(", ")) },
    )
}

/// The threads lettered on a bore modelled at their nominal diameter (`ThreadBore::Nominal`),
/// each with its hole: the bore stands for the thread, so nothing here shows a tap drill.
pub fn nominal_bores(called: &[(String, Hole)], taps: &[Tap], mouth: impl Fn(&str, P, f64) -> V3) -> Vec<String> {
    called
        .iter()
        .filter(|(_, h)| h.thread_bore == Some(ThreadBore::Nominal))
        .filter_map(|(view, h)| {
            let (bore, _) = threaded_bore(h)?;
            let at = mouth(view, h.at[0], if h.far_side { h.span.1 } else { h.span.0 });
            Some(format!("{} on the \u{d8}{} hole at {}", h.thread.as_deref()?.replace('\u{d7}', "x"), number(bore, 3), placed(h, taps, at)))
        })
        .collect()
}

/// A hole that nothing calls out, known by the frame at its mouth or as a thread's helix: no
/// circle was traced round it (a thread modelled as a helix, a keyed bore, a round one the rays
/// did not close) and nothing names a thread at it.
#[derive(Clone, Debug)]
pub struct Uncalled {
    /// The frame at its mouth; none where it is a helix no frame marks, found by its teeth.
    pub frame: Option<String>,
    /// The view that looks down it.
    pub view: String,
    /// Its mouth, and its z out of it.
    pub at: V3,
    pub out: V3,
    /// How wide it is across, a little inside its mouth (mm): of a thread, between its minor and
    /// major diameters, as the helix is clocked there.
    pub width: f64,
    pub through: bool,
    /// A hole that breaks into another (`features::BrokenRim`): no one circle bounds it, so it is
    /// drawn and called out as no hole.
    pub broken: bool,
}

/// The frames of a lone part, seen down their z by the view `name` (`cam`), that are at holes
/// the view calls out none of: not `named` a thread, and within no hole, slot or pocket of it.
/// Most frames are at a called hole or on a face, which the view's own callouts and one reading
/// of the field just inside the frame say before any ray is cast.
pub(super) fn uncalled(model: &Model, name: &str, cam: &Camera, ext: f64, named: &[Tap], holes: &[Hole], slots: &[Slot], pockets: &[Pocket]) -> Vec<Uncalled> {
    let tol = 1e-4 * ext;
    let part = &model.parts[0];
    let mut out: Vec<Uncalled> = Vec::new();
    for f in &part.frames {
        if ink_core::v3::dot(f.out, cam.d).abs() < 1.0 - 1e-9 || named.iter().any(|t| t.frame == f.name) || out.iter().any(|u| dist3(u.at, f.at) <= tol) {
            continue;
        }
        let (p, mouth) = cam.project(f.at);
        // A recess above the frame does not describe a bore cut into its floor.
        let inside_depth = mouth - ink_core::v3::dot(f.out, cam.d) * 1e-3 * ext;
        let covers = |(a, b): (f64, f64)| a < inside_depth && inside_depth < b;
        let within = |c: P, half: f64| dist(p, c) <= half + tol;
        let in_hole = holes.iter().any(|h| covers(h.span) && h.axis.is_none() && h.at.iter().any(|c| within(*c, 0.5 * h.max_diameter())));
        let in_slot = || {
            slots.iter().flat_map(|s| &s.items).any(|s| {
                let ab = sub(s.c2, s.c1);
                let l2 = dot(ab, ab);
                let t = if l2 > 0.0 { (dot(sub(p, s.c1), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
                covers(s.span) && within([s.c1[0] + t * ab[0], s.c1[1] + t * ab[1]], s.r)
            })
        };
        let in_pocket = || {
            pockets.iter().flat_map(|k| &k.items).any(|k| {
                let d = sub(p, k.centre);
                let (along, across) = (dot(d, k.u), dot(d, [-k.u[1], k.u[0]]));
                covers(k.span) && along.abs() <= 0.5 * k.length + tol && across.abs() <= 0.5 * k.width + tol
            })
        };
        // The part solid just inside the frame: it is on a face, at no hole (as `opening` finds).
        let inside: V3 = std::array::from_fn(|k| f.at[k] - 1e-3 * ext * f.out[k]);
        if in_hole || in_slot() || in_pocket() || ink_core::sign::inside(ink_core::eval::eval_point(&part.tape, &model.ctx, inside)) {
            continue;
        }
        if let Some(o) = opening(model, cam, ext, f.at, f.out, true) {
            out.push(Uncalled { frame: Some(f.name.clone()), view: name.into(), at: f.at, out: f.out, width: o.width, through: o.through, broken: false });
        }
    }
    out
}

/// Whether a point of a view (`name`), a rim's centre, is in a hole, slot, pocket or thread of it
/// already called out, or a hole already told of (`told`).
fn spoken(name: &str, view: &crate::view::View, ext: f64, holes: &[Hole], slots: &[Slot], pockets: &[Pocket], helices: &[Helix], told: &[Uncalled]) -> impl Fn(P) -> bool {
    let tol = 1e-4 * ext;
    move |c: P| {
        holes.iter().any(|h| h.axis.is_none() && h.at.iter().any(|a| dist(c, *a) <= 0.5 * h.max_diameter() + tol))
            || slots.iter().flat_map(|s| &s.items).any(|s| {
                let ab = sub(s.c2, s.c1);
                let l2 = dot(ab, ab);
                let t = if l2 > 0.0 { (dot(sub(c, s.c1), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
                dist(c, [s.c1[0] + t * ab[0], s.c1[1] + t * ab[1]]) <= s.r + tol
            })
            || pockets.iter().flat_map(|k| &k.items).any(|k| {
                let d = sub(c, k.centre);
                dot(d, k.u).abs() <= 0.5 * k.length + tol && dot(d, [-k.u[1], k.u[0]]).abs() <= 0.5 * k.width + tol
            })
            || helices.iter().any(|h| dist(c, h.c) <= h.r + tol)
            || told.iter().any(|u| u.view == name && dist(c, view.cam.project(u.at).0) <= 0.5 * u.width + tol)
    }
}

/// The holes of a view (`name`) that break into another (`View::broken`) that no hole, slot,
/// pocket, thread or hole already told of in it (`told`) speaks for: each is told, at its mouth on its
/// rim's centre. A tap breaking into a hole beside it leaves that hole a rim no circle closes,
/// and it would go uncounted from the callouts and the hole table in silence.
pub(super) fn broken(name: &str, view: &crate::view::View, ext: f64, holes: &[Hole], slots: &[Slot], pockets: &[Pocket], helices: &[Helix], told: &[Uncalled]) -> Vec<Uncalled> {
    let spoken = spoken(name, view, ext, holes, slots, pockets, helices, told);
    let cam = &view.cam;
    view.broken
        .iter()
        .filter(|b| b.part == 0 && b.gap == RimGap::Hole && !spoken(b.c))
        .map(|b| Uncalled {
            frame: None,
            view: name.into(),
            at: cam.point(b.c, b.mouth),
            out: if b.near { cam.d.map(|x| -x) } else { cam.d },
            width: 2.0 * b.r,
            through: b.through,
            broken: true,
        })
        .collect()
}

/// A bore whose rim a keyway, a keyhole's slot, the part's edge or flats break (`RimGap::Notch`
/// or `Flat`): no callout is lettered for it, or for what breaks it. Told on the sheet, in the
/// answer and on stderr, it does not fail the sheet as an uncalled hole does: it is drawn whole,
/// and only its size is not lettered (`drawings-broken-hole-walls`).
#[derive(Clone, Debug)]
pub struct Cutout {
    pub view: String,
    /// Its mouth, on its rim's centre.
    pub at: V3,
    /// Its rim's diameter (mm).
    pub width: f64,
    pub through: bool,
    /// Flats close its gaps (a D or double-D bore), else a notch opens out of it.
    pub flats: bool,
    /// Only the wider rim is missing from the pilot's callout. Its arc may still carry a radius.
    pub step: bool,
}

/// The bores of a view (`name`) whose rims a notch or flats break (`View::broken`), that nothing
/// called out or told of speaks for (as `broken`).
pub(super) fn cutouts(name: &str, view: &crate::view::View, ext: f64, holes: &[Hole], slots: &[Slot], pockets: &[Pocket], helices: &[Helix], told: &[Uncalled]) -> Vec<Cutout> {
    let other = spoken(name, view, ext, &[], slots, pockets, helices, told);
    let spoken = spoken(name, view, ext, holes, slots, pockets, helices, told);
    let cam = &view.cam;
    view.broken
        .iter()
        .filter(|b| {
            b.part == 0
                && match b.gap {
                    RimGap::Hole => false,
                    RimGap::Step => !other(b.c),
                    _ => !spoken(b.c),
                }
        })
        .map(|b| Cutout { view: name.into(), at: cam.point(b.c, b.mouth), width: 2.0 * b.r, through: b.through, flats: b.gap == RimGap::Flat, step: b.gap == RimGap::Step })
        .collect()
}

/// The thread helices of a view (`helices`, which `name` (`cam`) looks along) that no frame
/// marks, sorted out by what the caller said of them. One a thread is named at a point of
/// (`threads`, a point on its axis within its bore) becomes a tapped hole (pushed onto `taps`,
/// and returned with which of `threads` named it, for `named`); the rest are returned, to be
/// told (`unnamed_helices`). One a frame marks is the frame's to name.
pub(super) fn unframed_helices(
    model: &Model,
    name: &str,
    cam: &Camera,
    ext: f64,
    helices: &[Helix],
    threads: &[(V3, String)],
    taps: &mut Vec<Tap>,
) -> (Vec<(usize, usize)>, Vec<Uncalled>) {
    let frames = &model.parts[0].frames;
    let framed = |c: P| frames.iter().any(|f| ink_core::v3::dot(f.out, cam.d).abs() >= 1.0 - 1e-9 && dist(cam.project(f.at).0, c) <= 1e-4 * ext);
    // As a point names a plain bore (`features::individual_holes`): within it, to a nanometre.
    let within = 1e-6;
    let (mut named, mut left) = (Vec::new(), Vec::new());
    for &Helix { c, at, out, r, span, width, through } in helices.iter().filter(|h| !framed(h.c)) {
        let names = |w: &V3| {
            let (p, t) = cam.project(*w);
            dist(p, c) <= r + within && span.0 - within <= t && t <= span.1 + within
        };
        match threads.iter().position(|(w, _)| names(w)) {
            Some(k) => {
                named.push((taps.len(), k));
                taps.push(Tap { frame: String::new(), at, out, thread: threads[k].1.clone(), by: NamedBy::Point });
            }
            None => left.push(Uncalled { frame: None, view: name.into(), at, out, width, through, broken: false }),
        }
    }
    (named, left)
}

/// Each thread that named a helix (`unframed_helices`' pairs of tap and thread) is noted on the
/// hole its tap became, as one that names a plain bore is (`Hole::named_by`).
pub(super) fn named(found: &mut [Hole], pairs: &[(usize, usize)]) {
    for &(tap, thread) in pairs {
        for hole in found.iter_mut().filter(|h| h.taps.contains(&tap) && !h.named_by.contains(&thread)) {
            hole.named_by.push(thread);
        }
    }
}

/// The helices nothing named that no hole of the view speaks for: one whose bore a round found
/// (a pilot drilled through its crests) and a thread is named on is that hole's.
pub(super) fn unnamed_helices(left: Vec<Uncalled>, cam: &Camera, ext: f64, holes: &[Hole]) -> Vec<Uncalled> {
    let tol = 1e-4 * ext;
    left.into_iter()
        .filter(|u| {
            let (p, mouth) = cam.project(u.at);
            let inside = mouth - ink_core::v3::dot(u.out, cam.d) * 1e-3 * ext;
            !holes
                .iter()
                .any(|h| h.thread.is_some() && h.axis.is_none() && h.span.0 < inside && inside < h.span.1 && h.at.iter().any(|c| dist(p, *c) <= 0.5 * h.max_diameter() + tol))
        })
        .collect()
}

/// Inspect oblique openings along the frame itself. A helix need not
/// produce an ellipse that would trigger a separate auxiliary view.
pub(super) fn angled_uncalled(model: &Model, named: &[Tap], axes: &[Axis], ext: f64, out: &mut Vec<Uncalled>) {
    let views = [("top", Camera::TOP), ("front", Camera::FRONT), ("right", Camera::RIGHT)];
    for f in &model.parts[0].frames {
        let alignment = |cam: Camera| ink_core::v3::dot(f.out, cam.d).abs();
        let &(name, cam) = views.iter().max_by(|a, b| alignment(a.1).total_cmp(&alignment(b.1))).unwrap();
        let tol = 1e-4 * ext;
        if alignment(cam) >= 1.0 - 1e-9 || named.iter().any(|t| t.frame == f.name) || axes.iter().any(|a| a.off(f.at) <= tol) || out.iter().any(|u| dist3(u.at, f.at) <= tol) {
            continue;
        }
        if let Some(o) = opening(model, &Camera::looking(f.out.map(|x| -x)), ext, f.at, f.out, true) {
            out.push(Uncalled { frame: Some(f.name.clone()), view: name.into(), at: f.at, out: f.out, width: o.width, through: o.through, broken: false });
        }
    }
}

fn dist3(a: V3, b: V3) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::{ThreadBore, tappable, thread_bore, thread_size};

    #[test]
    fn a_thread_s_size_is_read_off_its_designation_and_a_pipe_thread_s_is_not() {
        let size = |s: &str, d: f64, p: f64| {
            let (a, b) = thread_size(s).unwrap_or_else(|| panic!("{s} is read"));
            assert!((a - d).abs() < 1e-9 && (b - p).abs() < 1e-9, "{s}: {a} x {b}");
        };
        size("M6\u{d7}1-6H THRU", 6.0, 1.0);
        size("M5 \u{d7} 0.8", 5.0, 0.8);
        size("M6X1 - 6H", 6.0, 1.0);
        size("M4", 4.0, 0.7);
        size("M8\u{d7}1.25 LH", 8.0, 1.25);
        size("#10-32 UNF", 4.826, 25.4 / 32.0);
        size("10-32", 4.826, 25.4 / 32.0);
        size(".138-32 (#6-32)", 3.5052, 25.4 / 32.0);
        size("1/4-20 UNC", 6.35, 1.27);
        size("1/4-40 UNS-2A", 6.35, 0.635);
        size("1 1/16-12 UN/UNF", 26.9875, 25.4 / 12.0);
        size("1-8 UNC", 25.4, 3.175);
        for other in ["1/8 NPT", "G1/4", "R1/8", "NPT1-8", "3/8 BSPT", "TR8X8", "M7", "DIN 912", "STD THREAD-ISO WITH .04 MM RADIAL MODELING ALLOWANCE"] {
            assert_eq!(thread_size(other), None, "{other}");
        }
        // M6x1 is cut in a bore from its screw's root (4.773) to its major diameter; read across
        // a helix's mouth, a half pitch wider.
        let (lo, hi) = tappable(6.0, 1.0, false);
        assert!(lo < 4.773 && lo > 4.76 && hi > 6.0 && hi < 6.02, "{lo} {hi}");
        assert!(tappable(6.0, 1.0, true).1 > 6.5 && tappable(6.0, 1.0, true).1 < 6.52);
        // A plain bore is a tap drill (a cutting tap's 5, a forming tap's 5.6) or the nominal 6
        // standing for the thread: not between them, and not a hundredth over.
        let plain = |bore: f64| thread_bore(6.0, 1.0, bore, false);
        assert_eq!([4.917, 5.0, 5.6].map(plain), [Ok(ThreadBore::Pilot); 3]);
        assert_eq!([5.996, 6.0, 6.004].map(plain), [Ok(ThreadBore::Nominal); 3]);
        assert!([4.7, 5.7, 5.9, 5.99, 6.01, 6.6].iter().all(|&b| plain(b).is_err()));
        assert_eq!([5.1, 5.8, 6.4].map(|b| thread_bore(6.0, 1.0, b, true)), [Ok(ThreadBore::Modelled); 3]);
    }
}
