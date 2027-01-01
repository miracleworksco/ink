//! Joints of a skin: where a section's tangent jumps (a crease: a rectangle's corner, a gear
//! tooth's edge) or its curvature does (a bend: where a flat side runs into a round), found
//! from the oracle's own points and followed from section to section.
//!
//! Both are told from smooth shape by scale. Chords across a tight round turn less as they
//! shorten; chords across a crease keep their turn. [`crease`] halves a window round the
//! sharpest turn until its chords are [`SHARP`] of the skin's size, and calls what still turns
//! by [`MIN_TURN`] a crease: a round of radius under `SHARP / MIN_TURN` of the size (50 nm on
//! a 10 mm part) reads as sharp, and a crease that turns less is left to the fit, which a
//! faint crease does not strain. [`bend`] narrows a window round the largest step of the
//! chords' curvature the same way, and keeps a step that does not shrink with the window.
//!
//! Sampled evidence: joints inside one window are found one at a time, and a joint between
//! test places is seen only when the fit there fails.

use super::{P3, dist, dot, sub};

/// The least turn of the tangent, radians, that is split as a crease.
pub(super) const MIN_TURN: f64 = 2e-3;
/// The chord, as a fraction of the skin's size, a crease's turn is read at.
const SHARP: f64 = 1e-8;
/// The least step of curvature, times the skin's size, that is split as a bend.
const MIN_BEND: f64 = 0.1;
/// How well the oracle's points are trusted, as a fraction of the skin's size.
const NOISE: f64 = 1e-12;
/// Half the window, in turns, a joint is looked for round where it is expected.
pub(super) const WINDOW: f64 = 1.0 / 4096.0;
/// The shortest step along the stations a joint is followed by.
const MIN_STEP: f64 = 1.0 / 1_048_576.0;
/// A crease seen only this near an end station, opening into a round away from it, is the
/// round's tip there ([`Traced::Tip`]); one that opens this near the end it runs to is whole.
const TIP: f64 = 1e-3;

/// The oracle: the true point at a turn (of a full turn) of the section at a station.
pub(super) type Ask<'a> = &'a mut dyn FnMut(f64, f64) -> Result<P3, String>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    Crease,
    Bend,
}

/// What measures a skin: its size, and the normal its sections turn counter-clockwise about.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub size: f64,
    pub normal: P3,
}

/// A joint of one section: its turn, the window it was narrowed to, and its jump: the signed
/// turn of the tangent across a crease (radians), the signed step of curvature across a bend
/// (1/mm), positive counter-clockwise.
#[derive(Clone, Copy, Debug)]
pub(super) struct Joint {
    pub t: f64,
    pub kind: Kind,
    pub jump: f64,
    pub width: f64,
}

impl Frame {
    /// The signed angle from `a` to `b`, radians.
    fn turn(&self, a: P3, b: P3) -> f64 {
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        dot(c, c).sqrt().atan2(dot(a, b)).copysign(dot(c, self.normal))
    }
}

/// How much of the wanted sign a jump has (its size where either sign will do).
fn score(want: Option<f64>, jump: f64) -> f64 {
    want.map_or(jump.abs(), |sign| sign * jump)
}

/// The sharpest crease (of the wanted sign, if any) of the section at `station` strictly
/// between turns `lo` and `hi`, or `None` where nothing there turns by [`MIN_TURN`].
pub(super) fn crease(ask: Ask, frame: Frame, station: f64, lo: f64, hi: f64, want: Option<f64>) -> Result<Option<Joint>, String> {
    if !(hi > lo) {
        return Ok(None);
    }
    let mut t = [lo, 0.0, 0.5 * (lo + hi), 0.0, hi];
    let mut p = [ask(t[0], station)?, [0.0; 3], ask(t[2], station)?, [0.0; 3], ask(t[4], station)?];
    let (centre, width) = loop {
        for k in [1, 3] {
            t[k] = 0.5 * (t[k - 1] + t[k + 1]);
            p[k] = ask(t[k], station)?;
        }
        let turn = |k: usize| score(want, frame.turn(sub(p[k], p[k - 1]), sub(p[k + 1], p[k])));
        let k = [1, 2, 3].into_iter().max_by(|&a, &b| turn(a).total_cmp(&turn(b))).unwrap_or(2);
        // A crease inside one chord shares its turn between that chord's two ends.
        if !(turn(k) >= 0.5 * MIN_TURN) {
            return Ok(None);
        }
        let width = t[k + 1] - t[k - 1];
        if dist(p[k - 1], p[k + 1]) <= SHARP * frame.size || width <= 1e-13 {
            break (t[k], width);
        }
        (t, p) = ([t[k - 1], 0.0, t[k], 0.0, t[k + 1]], [p[k - 1], [0.0; 3], p[k], [0.0; 3], p[k + 1]]);
    };
    // The turn across it, between chords that stand clear of the window on both sides.
    let mut at = |f: f64| ask(centre + f * width, station);
    let (before, after) = (sub(at(-1.0)?, at(-2.0)?), sub(at(2.0)?, at(1.0)?));
    let resolved = |v: P3| dot(v, v).sqrt() > 1e-3 * SHARP * frame.size;
    let jump = frame.turn(before, after);
    Ok((resolved(before) && resolved(after) && score(want, jump) >= MIN_TURN).then_some(Joint { t: centre, kind: Kind::Crease, jump, width }))
}

/// The largest bend (of the wanted sign, if any) of the section at `station` between turns
/// `lo` and `hi`, or `None` where the curvature there has no step that lasts. A crease in the
/// window hides bends beside it: the search keeps to the side of it that `near` is on, and
/// finds nothing without a `near`.
pub(super) fn bend(ask: Ask, frame: Frame, station: f64, lo: f64, hi: f64, want: Option<f64>, near: Option<f64>) -> Result<Option<Joint>, String> {
    let (mut lo, mut hi) = (lo, hi);
    for _ in 0..4 {
        let Some(c) = crease(ask, frame, station, lo, hi, None)? else { break };
        let Some(near) = near else { return Ok(None) };
        let clear = 4.0 * c.width.max(1e-13);
        if near < c.t { hi = c.t - clear } else { lo = c.t + clear }
    }
    // the step found at each narrowing, to tell one that lasts from one that shrinks
    let mut steps: Vec<f64> = vec![];
    loop {
        if !(hi > lo) || steps.len() > 60 {
            return Ok(None);
        }
        let t: [f64; 9] = std::array::from_fn(|i| lo + (hi - lo) * i as f64 / 8.0);
        let mut p = [[0.0; 3]; 9];
        for i in 0..9 {
            p[i] = ask(t[i], station)?;
        }
        let length: [f64; 8] = std::array::from_fn(|i| dist(p[i], p[i + 1]));
        if length.iter().any(|&l| !(l > 0.0)) {
            return Ok(None);
        }
        // the curvature at each inner point, by the turn of the chords that meet there
        let curvature = |i: usize| frame.turn(sub(p[i], p[i - 1]), sub(p[i + 1], p[i])) / (0.5 * (length[i - 1] + length[i]));
        let step = |i: usize| curvature(i + 1) - curvature(i);
        let i = (1..=6).max_by(|&a, &b| score(want, step(a)).total_cmp(&score(want, step(b)))).unwrap_or(3);
        if !(score(want, step(i)) >= MIN_BEND / (3.0 * frame.size)) {
            return Ok(None);
        }
        steps.push(step(i).abs());
        let chord = length[i - 1] + length[i] + length[i + 1];
        let fine = chord <= 1e-3 / step(i).abs() && steps.len() >= 4;
        let noisy = 4.0 * NOISE * frame.size / (chord / 8.0).powi(2) > 0.05 * step(i).abs();
        if fine || noisy || t[i + 2] - t[i - 1] <= 1e-13 {
            let (before, after) = (curvature((i - 1).max(1)), curvature((i + 2).min(7)));
            let jump = after - before;
            let earlier = steps[steps.len().saturating_sub(4)];
            let lasts = steps.len() >= 2 && steps[steps.len() - 1] >= 0.35 * earlier;
            // a step to a radius a crease is read at is a crease's shadow (one at the window's
            // very edge, which the crease search does not see), not a bend
            let round = jump.abs() * frame.size * SHARP / MIN_TURN < 1.0;
            let stands = round && score(want, jump) >= MIN_BEND / frame.size && jump.abs() >= 0.25 * before.abs().max(after.abs());
            return Ok((lasts && stands).then_some(Joint { t: 0.5 * (t[i] + t[i + 1]), kind: Kind::Bend, jump, width: t[i + 2] - t[i - 1] }));
        }
        (lo, hi) = (t[i - 1], t[i + 2]);
    }
}

/// The joint of a kind and sign within a window of `expected`, where it is within half of it.
fn seek(ask: Ask, frame: Frame, station: f64, expected: f64, kind: Kind, sign: f64) -> Result<Option<f64>, String> {
    let (lo, hi) = (expected - WINDOW, expected + WINDOW);
    let found = match kind {
        Kind::Crease => crease(ask, frame, station, lo, hi, Some(sign))?,
        Kind::Bend => bend(ask, frame, station, lo, hi, Some(sign), Some(expected))?,
    };
    Ok(found.map(|j| j.t).filter(|t| (t - expected).abs() <= 0.5 * WINDOW))
}

/// One joint along the skin: its turn at each station it was looked for at, in station
/// order. Turns run on past 0 and 1 (a joint may cross the seam). `real` is false where the
/// joint is not seen (it has faded, or run into another) and its place is carried on from
/// where it is.
pub(super) struct Track {
    pub kind: Kind,
    sign: f64,
    samples: Vec<(f64, f64, bool)>,
}

/// What following a joint along the skin found.
pub(super) enum Traced {
    Track(Track),
    /// A crease seen only next to the end `station`: the tip of a round that opens away from
    /// it, at turn `t`, turning by `jump`, sharp for `reach` of the stations.
    Tip {
        station: f64,
        t: f64,
        jump: f64,
        reach: f64,
    },
    /// A crease that opens into a round part-way, at this station: two skins, one each side.
    Opens(f64),
}

/// The joint `found` at station `s0`, followed to both ends. A step is taken where the
/// joint is found within half a window of the straight line through the last two places (a
/// first or long step also half-way, so another joint that happens to stand where this one
/// is expected is not taken for it); a step that loses it halves, down to [`MIN_STEP`], past
/// which the joint is gone and its line carries on to the end.
pub(super) fn trace(ask: Ask, frame: Frame, found: Joint, s0: f64) -> Result<Traced, String> {
    let (kind, sign) = (found.kind, found.jump.signum());
    let mut samples = vec![(s0, found.t, true)];
    // where a crease was last seen before it opened into a round, towards each end
    let mut opened = [None::<f64>; 2];
    let mut reached = [false; 2];
    for (side, end) in [0.0, 1.0].into_iter().enumerate() {
        let (mut cur, mut prev) = ((s0, found.t), None::<(f64, f64)>);
        // where it was seen on the way, to carry its line on from a long enough stretch
        let mut seen = vec![(s0, found.t)];
        let mut step = (end - s0).abs();
        while cur.0 != end {
            let s1 = if (end - cur.0).abs() <= step * (1.0 + 1e-9) { end } else { cur.0 + step * (end - cur.0).signum() };
            let slope = prev.map_or(0.0, |p| (cur.1 - p.1) / (cur.0 - p.0));
            let expected = cur.1 + slope * (s1 - cur.0);
            let mut hit = seek(ask, frame, s1, expected, kind, sign)?.map(|t| vec![(s1, t, true)]);
            if let Some(far) = &mut hit
                && (prev.is_none() || step > 1.0 / 16.0)
            {
                let (s, t) = (0.5 * (cur.0 + s1), 0.5 * (cur.1 + far[0].1));
                let far = far[0];
                hit = seek(ask, frame, s, t, kind, sign)?.map(|t| vec![(s, t, true), far]);
            }
            match hit {
                Some(mut new) => {
                    let t = new[new.len() - 1].1;
                    if (t - expected).abs() <= WINDOW / 8.0 && prev.is_some() {
                        step *= 2.0;
                    }
                    (prev, cur) = (Some(cur), (s1, t));
                    seen.extend(new.iter().map(|x| (x.0, x.1)));
                    samples.append(&mut new);
                }
                None if step > MIN_STEP => step *= 0.5,
                None => {
                    if kind == Kind::Crease {
                        // gone, or opened into a round: the turn is still there across the window
                        let mut at = |f: f64| ask(expected + f * WINDOW, s1);
                        let across = frame.turn(sub(at(-0.75)?, at(-1.0)?), sub(at(1.0)?, at(0.75)?));
                        if sign * across >= 0.5 * found.jump.abs() {
                            opened[side] = Some(cur.0);
                        }
                    }
                    // its line over the last stretch as long as what is left to the end (a
                    // step's own slope is only as good as the step is long)
                    let stretch = (end - cur.0).abs().max(1.0 / 64.0);
                    let from = seen.iter().copied().find(|x| (cur.0 - x.0).abs() <= stretch).unwrap_or(cur);
                    let slope = if from.0 == cur.0 { 0.0 } else { (cur.1 - from.1) / (cur.0 - from.0) };
                    samples.push((end, cur.1 + slope * (end - cur.0), false));
                    break;
                }
            }
        }
        reached[side] = cur.0 == end;
    }
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (side, end) in [0.0, 1.0].into_iter().enumerate() {
        let Some(last) = opened[side] else { continue };
        let other = 1.0 - end;
        if (last - end).abs() <= TIP {
            continue;
        }
        if reached[1 - side] && (last - other).abs() <= TIP {
            let t = samples[if other == 0.0 { 0 } else { samples.len() - 1 }].1;
            return Ok(Traced::Tip { station: other, t, jump: found.jump, reach: (last - other).abs() });
        }
        return Ok(Traced::Opens(last));
    }
    Ok(Traced::Track(Track { kind, sign, samples }))
}

impl Track {
    /// Where the samples say the joint is at `station` (no fresh look).
    pub(super) fn expected(&self, station: f64) -> f64 {
        let i = self.samples.partition_point(|x| x.0 < station).clamp(1, self.samples.len() - 1);
        let (a, b) = (self.samples[i - 1], self.samples[i]);
        if b.0 > a.0 { a.1 + (b.1 - a.1) * (station - a.0) / (b.0 - a.0) } else { a.1 }
    }

    /// The joint's turn at `station` and whether it is seen there, looked for afresh round
    /// where its neighbours put it and remembered.
    pub(super) fn at(&mut self, ask: Ask, frame: Frame, station: f64) -> Result<(f64, bool), String> {
        let i = self.samples.partition_point(|x| x.0 < station);
        if let Some(&(s, t, real)) = self.samples.get(i)
            && s == station
        {
            return Ok((t, real));
        }
        let expected = self.expected(station);
        let gone = i == 0 || i == self.samples.len() || !(self.samples[i - 1].2 || self.samples[i].2);
        let found = if gone { None } else { seek(ask, frame, station, expected, self.kind, self.sign)? };
        let sample = (station, found.unwrap_or(expected), found.is_some());
        self.samples.insert(i, sample);
        Ok((sample.1, sample.2))
    }

    /// Whether a joint found at `station` is this track's: `Some(false)` where the track
    /// already has it (where it sees it there, or within a window of where it runs between
    /// its samples), `Some(true)` where the track had lost it there and now takes it, `None`
    /// where it is another joint.
    pub(super) fn adopt(&mut self, station: f64, found: Joint) -> Option<bool> {
        if found.kind != self.kind || found.jump.signum() != self.sign {
            return None;
        }
        let off = |u: f64| (found.t - u + 0.5).rem_euclid(1.0) - 0.5;
        let same = if self.kind == Kind::Crease { 1e-6 } else { 0.5 * WINDOW };
        let Some(sample) = self.samples.iter_mut().find(|x| x.0 == station) else {
            return (off(self.expected(station)).abs() <= WINDOW).then_some(false);
        };
        if sample.2 {
            return (off(sample.1).abs() <= same).then_some(false);
        }
        if off(sample.1).abs() > 2.0 * WINDOW {
            return None;
        }
        (sample.1, sample.2) = (sample.1 + off(sample.1), true);
        Some(true)
    }

    /// At how many stations the joint is seen.
    pub(super) fn seen(&self) -> usize {
        self.samples.iter().filter(|x| x.2).count()
    }

    /// Shift every turn by `whole` turns.
    pub(super) fn shift(&mut self, whole: f64) {
        self.samples.iter_mut().for_each(|x| x.1 += whole);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const FRAME: Frame = Frame { size: 2.0, normal: [0.0, 0.0, 1.0] };

    /// A square of half side 1 whose corners turn with the station, about the origin.
    fn square(t: f64, s: f64) -> Result<P3, String> {
        let a = t * TAU - 0.3 * s;
        let r = 1.0 / a.cos().abs().max(a.sin().abs());
        Ok([r * (t * TAU).cos(), r * (t * TAU).sin(), s])
    }

    /// A stadium: flat sides at y = +-1 for |x| <= 1, half circles of radius 1 beyond.
    fn stadium(t: f64, _: f64) -> Result<P3, String> {
        let (c, s) = ((t * TAU).cos(), (t * TAU).sin());
        // along the ray: the flat side, or the circle about (+-1, 0)
        let flat = 1.0 / s.abs();
        let r = if (flat * c).abs() <= 1.0 { flat } else { 2.0 * c.abs() };
        Ok([r * c, r * s, 0.0])
    }

    #[test]
    fn a_corner_is_found_to_a_nanometre_and_a_tight_round_is_not() {
        let found = crease(&mut square, FRAME, 0.0, 0.1, 0.2, None).unwrap().unwrap();
        assert!((found.t - 0.125).abs() < 1e-9 && (found.jump - TAU / 4.0).abs() < 1e-3, "{found:?}");
        assert!(crease(&mut square, FRAME, 0.0, 0.1, 0.2, Some(-1.0)).unwrap().is_none(), "it turns left, not right");
        assert!(crease(&mut square, FRAME, 0.0, 0.01, 0.1, None).unwrap().is_none(), "a flat side has no crease");
        // a circle of radius 1e-3 of the size is a round, not a crease
        let mut round = |t: f64, _: f64| Ok([2e-3 * (t * TAU).cos(), 2e-3 * (t * TAU).sin() + 1.0, 0.0]);
        assert!(crease(&mut round, FRAME, 0.0, 0.0, 0.3, None).unwrap().is_none());
    }

    #[test]
    fn a_moving_corner_is_followed_to_both_ends() {
        let found = crease(&mut square, FRAME, 0.5, 0.12, 0.17, None).unwrap().unwrap();
        let Traced::Track(mut track) = trace(&mut square, FRAME, found, 0.5).unwrap() else { panic!("not a track") };
        for s in [0.0, 0.3, 1.0] {
            let (t, real) = track.at(&mut square, FRAME, s).unwrap();
            assert!(real && (t - 0.125 - 0.3 * s / TAU).abs() < 1e-9, "{s}: {t}");
        }
    }

    #[test]
    fn a_bend_is_found_where_a_flat_meets_a_round_and_nowhere_smooth() {
        // the round ends at (1, 1), an eighth of a turn: curvature steps from 1 to 0...
        let found = bend(&mut stadium, FRAME, 0.0, 0.1, 0.2, None, None).unwrap().unwrap();
        assert!((found.t - 0.125).abs() < 1e-4 && (found.jump.abs() - 1.0).abs() < 0.1, "{found:?}");
        // ...and nothing along the round, nor at an ellipse's ends, where curvature only peaks
        assert!(bend(&mut stadium, FRAME, 0.0, -0.1, 0.1, None, None).unwrap().is_none());
        let mut ellipse = |t: f64, _: f64| {
            let (c, s) = ((t * TAU).cos(), (t * TAU).sin());
            let r = 1.0 / (c * c / 4.0 + s * s).sqrt();
            Ok([r * c, r * s, 0.0])
        };
        for (lo, hi) in [(-0.1, 0.1), (0.05, 0.2), (0.2, 0.3)] {
            assert!(bend(&mut ellipse, FRAME, 0.0, lo, hi, None, None).unwrap().is_none(), "{lo} to {hi}");
        }
    }
}
