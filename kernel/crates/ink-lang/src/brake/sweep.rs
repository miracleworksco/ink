//! One air bend swept in section: does the part clear the punch, the die, the
//! machine and itself from flat to the bend's angle?
//!
//! What is measured, and from where
//! - Punches: the two profiles OSH Cut publishes for its brake
//!   (https://www.oshcut.com/design-guide/brake-sheet-metal-tooling, read
//!   2026-12-14). `ACUTE` is 61228010_nVOjgC3h2.dxf and `SWAN` is
//!   61086010_jLV0B9H_X.dxf, every vertex and bulge of each file's single
//!   closed polyline, inches times 25.4, moved so the tip's lowest point is the
//!   origin (SWAN is drawn tip-up, so its y is negated), rounded to 0.1 um. They
//!   are Wilson Tool 61228010 (28 degree acute with relief, R1, 220 mm) and
//!   61086010 (86 degree swan neck, R1, 220 mm); the tests hold the data to
//!   those catalog figures.
//! - Die: only its opening is known (`Strip::opening`, between the V's sharp
//!   corners). OSH Cut publishes no die drawing, so the die is Wila's 30 degree
//!   OZU series by its product pages (wilatooling.com .../ozu-051 to ozu-054):
//!   30 degree V, 55 mm tall, 40 mm body width (V8..V24; 8 mm minimum land on
//!   wider openings), shoulder radius 1 mm to a 12 mm opening, 1.5 at 16, 2 at
//!   20, 2.5 at 24.
//! - Upper clamp, ram and lower bed: modeled as finite cross-sections rather
//!   than infinite horizontal planes. Above the 220 mm punch shoulder sits a
//!   standard Wila New Standard Pro (`NSCL-I-HC/UPB`) / Wilson WT punch clamp
//!   envelope (`88 mm` wide = `±44 mm` × `80 mm` high, `y = 220..300 mm`), topped
//!   by a `200 mm` wide (`±100 mm`) upper beam (ram) above `y = 300 mm`. Below
//!   the 55 mm die sits a `200 mm` wide (`±100 mm`) lower bed envelope.
//!
//! What is approximated
//! - Motion is ideal symmetric air bending: both legs turn half the angle
//!   each, their outer faces ride the die's shoulder radii, and the punch tip
//!   sits on the inside of the bend. The bend zone is an arc of the drawn inside
//!   radius that grows with the angle at the bend's own neutral radius
//!   (allowance / angle); real sheet forms a radius set by the die.
//! - The sweep stops at the drawn angle. Springback overbend needs a material
//!   and `Strip` has none.
//! - Arcs are chords, and each chord's sagitta is added to the clearance asked
//!   for and taken off the overlap needed to call a collision.
//! - The die's shoulders are sharp for collision (larger than the real die),
//!   and the punch clamp, upper ram, die body and lower bed are assumed
//!   nominal envelopes rather than a specific shop's CAD, so hits on them are
//!   `uncertain`, like any clearance under `MARGIN`.
//! - Not looked at: the back gauge, anything along the bend line, taking the
//!   part off the punch afterwards.
//!
//! What an answer means
//! - `Ok`: at every angle of the bend, by outward-rounded interval arithmetic,
//!   the free flanges stay `MARGIN` clear of tooling and each other, under the
//!   motion above. A bound, not a proof about a real machine.
//! - `Hit { uncertain: false }`: at a stated angle the drawn material overlaps a
//!   measured punch profile or other material. It is about this punch, not
//!   about every punch.
//! - `Hit { uncertain: true }`: neither could be shown.
//!
//! Each punch is named for the side it leaves open, in the strip's own x: the
//! acute punch's relieved face is toward higher x for `StraightRight`, and the
//! swan neck's throat (the open side under its neck) toward lower x for
//! `GooseneckLeft`. Turning the part end for end is the other name. The part is taken to be
//! turned over so the bend always closes toward the punch.

pub(super) mod spatial;
use super::{Hit, Strip, Tool};
use ink_core::graph::UnOp;
use ink_core::interval::{I, add_o, div_o, mul_o, sub_o, un};

/// x, y, bulge to the next vertex (DXF: tan of a quarter of the arc, + is counterclockwise). mm.
type Outline = [[f64; 3]; 32];

/// The arc at vertex 2 is the tip; the body lies toward -x.
const ACUTE: Outline = [
    [-5.4474, 21.2736, 0.0],
    [-6.0480, 21.1238, 0.0],
    [-0.9703, 0.7581, 0.781286],
    [0.9703, 0.7581, 0.0],
    [5.9271, 20.6387, 0.0],
    [1.8599, 24.7059, -0.198912],
    [0.0, 29.1960, 0.0],
    [0.0, 177.3697, -0.198912],
    [1.8599, 181.8599, 0.0],
    [30.0, 210.0, 0.0],
    [30.0, 219.2380, 0.0],
    [29.2380, 220.0, 0.0],
    [10.2, 220.0, -0.414214],
    [10.0, 220.2, 0.0],
    [10.0, 236.5, 0.0],
    [6.8097, 239.6903, -0.414214],
    [6.8097, 241.8097, 0.0],
    [10.0, 245.0, 0.0],
    [10.0, 255.0380, 0.0],
    [9.2380, 255.8, 0.0],
    [-9.2380, 255.8, 0.0],
    [-10.0, 255.0380, 0.0],
    [-10.0, 245.0, 0.0],
    [-6.8097, 241.8097, -0.414214],
    [-6.8097, 239.6903, 0.0],
    [-10.0, 236.5, 0.0],
    [-10.0, 220.2, -0.414214],
    [-10.2, 220.0, 0.0],
    [-29.2380, 220.0, 0.0],
    [-30.0, 219.2380, 0.0],
    [-30.0, 121.3234, 0.0],
    [-5.1699, 21.7354, -0.414214],
];
const ACUTE_TIP: usize = 2;

/// The arc at vertex 7 is the tip; the body lies toward +x and the throat toward -x.
#[expect(clippy::approx_constant, reason = "0.3180 mm is the DXF tip ordinate, not 1/pi")]
const SWAN: Outline = [
    [10.2, 220.0, 0.0],
    [39.0, 220.0, 0.0],
    [55.0, 204.0, 0.0],
    [55.0, 59.9803, 0.0],
    [9.7585, 11.4647, 0.414214],
    [9.7773, 10.9262, 0.0],
    [10.2300, 10.5040, 0.0],
    [0.7314, 0.3180, -0.434812],
    [-0.7314, 0.3180, 0.0],
    [-6.8200, 6.8473, 0.0],
    [20.7239, 54.5546, 0.131652],
    [22.0, 59.3171, 0.0],
    [22.0, 172.4785, 0.267949],
    [17.2375, 180.7274, 0.0],
    [-30.0, 208.0, 0.0],
    [-30.0, 219.2380, 0.0],
    [-29.2380, 220.0, 0.0],
    [-10.2, 220.0, 0.414214],
    [-10.0, 220.2, 0.0],
    [-10.0, 236.5, 0.0],
    [-6.8097, 239.6903, 0.414214],
    [-6.8097, 241.8097, 0.0],
    [-10.0, 245.0, 0.0],
    [-10.0, 255.0380, 0.0],
    [-9.2380, 255.8, 0.0],
    [9.2380, 255.8, 0.0],
    [10.0, 255.0380, 0.0],
    [10.0, 245.0, 0.0],
    [6.8097, 241.8097, 0.414214],
    [6.8097, 239.6903, 0.0],
    [10.0, 236.5, 0.0],
    [10.0, 220.2, 0.414214],
];
const SWAN_TIP: usize = 7;

/// The punch's shoulder above its tip, where the clamp begins (both profiles).
const SHOULDER: f64 = 220.0;
/// Wila New Standard Pro (`NSCL-I-HC/UPB`) / Wilson WT upper tool clamp envelope:
/// 88 mm wide (`±44 mm`) × 80 mm working height above the punch shoulder (`y = 220..300 mm`).
const CLAMP_HALF_WIDTH: f64 = 44.0;
const CLAMP_HEIGHT: f64 = 80.0;
const CLAMP_TOP: f64 = SHOULDER + CLAMP_HEIGHT;
/// Upper beam (ram) envelope above the tool clamp: 200 mm front-to-back depth (`±100 mm`).
const RAM_HALF_WIDTH: f64 = 100.0;
const RAM_HEIGHT: f64 = 2000.0;
const RAM_TOP: f64 = CLAMP_TOP + RAM_HEIGHT;
/// Wila OZU 30 degree dies: the V's faces stand this far off the horizontal.
const DIE_FACE: f64 = 75.0;
const DIE_HEIGHT: f64 = 55.0;
/// Wila OZU-051..054 published body width is 40 mm (`±20 mm`) for V8..V24; wider openings
/// keep at least `DIE_LAND` (8 mm, matching OZU-054 at V24) beyond each V corner.
const DIE_MIN_HALF_WIDTH: f64 = 20.0;
const DIE_LAND: f64 = 8.0;
/// Press bed / lower beam envelope below the 55 mm die: 200 mm front-to-back depth (`±100 mm`).
const BED_HALF_WIDTH: f64 = 100.0;
const BED_HEIGHT: f64 = 2000.0;
const BED_BOTTOM: f64 = -DIE_HEIGHT - BED_HEIGHT;
/// ASSUMED: the least gap called clear. It stands in for what is not modelled
/// (springback overbend, the real bend zone) and is not derived from them.
const MARGIN: f64 = 0.5;
/// Longest arc one chord stands for, punch and part.
const CHORD: f64 = 10.0;
const WIDE: f64 = 1e5;
/// Splits of the bend tried before a near miss is left unsettled, and the
/// angles tested for a certain overlap after one.
const BUDGET: usize = 4096;
const FINEST: f64 = 2048.0;
const WITNESSES: usize = 256;

/// Stepped upper tool-clamp + ram cross-section in punch coordinates (`y = 0` at tip).
const RAM_PROFILE: [[f64; 2]; 8] = [
    [-CLAMP_HALF_WIDTH, SHOULDER],
    [CLAMP_HALF_WIDTH, SHOULDER],
    [CLAMP_HALF_WIDTH, CLAMP_TOP],
    [RAM_HALF_WIDTH, CLAMP_TOP],
    [RAM_HALF_WIDTH, RAM_TOP],
    [-RAM_HALF_WIDTH, RAM_TOP],
    [-RAM_HALF_WIDTH, CLAMP_TOP],
    [-CLAMP_HALF_WIDTH, CLAMP_TOP],
];

/// Lower press-bed cross-section below the die (`y = 0` at die top).
const BED_PROFILE: [[f64; 2]; 4] = [[-BED_HALF_WIDTH, -DIE_HEIGHT], [BED_HALF_WIDTH, -DIE_HEIGHT], [BED_HALF_WIDTH, BED_BOTTOM], [-BED_HALF_WIDTH, BED_BOTTOM]];

fn die_half_width(opening: f64) -> f64 {
    (opening / 2.0 + DIE_LAND).max(DIE_MIN_HALF_WIDTH)
}

fn in_ram(p: [f64; 2]) -> bool {
    (p[1] >= SHOULDER && p[0].abs() <= CLAMP_HALF_WIDTH) || (p[1] >= CLAMP_TOP && p[0].abs() <= RAM_HALF_WIDTH)
}

fn in_bed(p: [f64; 2]) -> bool {
    p[1] <= -DIE_HEIGHT && p[0].abs() <= BED_HALF_WIDTH
}

/// Wila's shoulder radii, which follow (opening - 4) / 8 from 12 mm up.
fn die_radius(opening: f64) -> f64 {
    ((opening - 4.0) / 8.0).max(1.0)
}

/// Too little flat beside the bend for the die: certain under what any die of the opening needs, else unsettled,
/// since `Support::most` is an upper bound for an assumed die.
fn shoulder(flange: usize, run: f64, opening: f64, support: Support) -> Hit {
    if run < support.least {
        let least = (support.least * 100.0).floor() / 100.0;
        return Hit {
            flange,
            obstacle: format!("V die shoulder: {run:.2} mm of flat beside the bend, and no {opening:.2} mm V-die supports less than {least:.2}"),
            uncertain: false,
            stock: true,
        };
    }
    Hit { flange, obstacle: format!("V die shoulder: {run:.2} mm of flat beside the bend, and a {opening:.2} mm opening needs {:.2}", support.most), uncertain: true, stock: false }
}

/// A punch's nose radius, from its outline's own tip arc: chord c and bulge b give c (1 + b^2) / (4 b).
fn nose_radius(outline: &Outline, tip: usize) -> f64 {
    let (p, q) = (outline[tip], outline[(tip + 1) % outline.len()]);
    let (c, b) = ((q[0] - p[0]).hypot(q[1] - p[1]), p[2].abs());
    c * (1.0 + b * b) / (4.0 * b)
}

/// A tool's radius is designated to one decimal (Wilson's R1): its last digit is the resolution of what the
/// drawing says, so a drawn radius is under the nose only by more than half of it. Not a margin to tune.
const NOSE_DIGIT: f64 = 0.1;

fn designated(r: f64) -> f64 {
    (r / NOSE_DIGIT).round() * NOSE_DIGIT
}

/// Why a drawn inside radius is one this punch cannot form: the model seats the nose inside the drawn zone
/// (`Bend::edge`), which only a nose no larger than the drawn radius fits. A shop that names its tooling radius
/// (`Strip::named_radius`) has said what its punch makes, and that outranks our reading of its drawing.
fn under_nose(radius: f64, named: bool, outline: &Outline, tip: usize, name: &str) -> Option<String> {
    let nose = designated(nose_radius(outline, tip));
    (!named && radius < nose - NOSE_DIGIT / 2.0).then(|| format!("{name} tip: its R{nose} nose cannot form a {radius} mm inside radius; the part takes the nose's"))
}

pub(super) fn sweep(strip: &Strip, done: u64, active: usize, tool: Tool) -> Result<(), Hit> {
    let (outline, tip, mirror, name) = profile(tool);
    bend(strip, done, active, outline, tip, mirror, name)
}

fn profile(tool: Tool) -> (&'static Outline, usize, f64, &'static str) {
    match tool {
        Tool::StraightRight => (&ACUTE, ACUTE_TIP, 1.0, "acute punch"),
        Tool::StraightLeft => (&ACUTE, ACUTE_TIP, -1.0, "acute punch"),
        Tool::GooseneckLeft => (&SWAN, SWAN_TIP, 1.0, "swan neck punch"),
        Tool::GooseneckRight => (&SWAN, SWAN_TIP, -1.0, "swan neck punch"),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Tip,
    Punch,
    Ram,
    Die,
    Bed,
}

impl Part {
    fn rides(self) -> bool {
        matches!(self, Part::Tip | Part::Punch | Part::Ram)
    }
    fn measured(self) -> bool {
        matches!(self, Part::Tip | Part::Punch)
    }
    fn lower(self) -> bool {
        matches!(self, Part::Die | Part::Bed)
    }
}

struct Edge {
    a: [f64; 2],
    b: [f64; 2],
    part: Part,
}

/// The outline as straight edges, the tip arc and its two flanks marked, with
/// the most any chord strays from its arc.
fn chords(outline: &Outline, tip: usize, mirror: f64) -> (Vec<Edge>, f64) {
    let n = outline.len();
    let (mut edges, mut stray) = (Vec::new(), 0.0f64);
    for i in 0..n {
        let (p, q) = (outline[i], outline[(i + 1) % n]);
        let part = if i == tip || (i + 1) % n == tip || i == (tip + 1) % n { Part::Tip } else { Part::Punch };
        let mut pts = vec![[p[0], p[1]]];
        if p[2] != 0.0 {
            let turn = 4.0 * p[2].atan();
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let k = (1.0 - p[2] * p[2]) / (4.0 * p[2]);
            let c = [(p[0] + q[0]) / 2.0 - k * dy, (p[1] + q[1]) / 2.0 + k * dx];
            let r = (p[0] - c[0]).hypot(p[1] - c[1]);
            let steps = (turn.abs().to_degrees() / CHORD).ceil().max(1.0);
            stray = stray.max(r * (1.0 - (turn.abs() / (2.0 * steps)).cos()));
            let from = (p[1] - c[1]).atan2(p[0] - c[0]);
            for j in 1..steps as usize {
                let a = from + turn * j as f64 / steps;
                pts.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
            }
        }
        pts.push([q[0], q[1]]);
        edges.extend(pts.windows(2).map(|w| Edge { a: [mirror * w[0][0], w[0][1]], b: [mirror * w[1][0], w[1][1]], part }));
    }
    (edges, stray)
}

/// A point of the part's mid-surface as the bend closes.
#[derive(Clone, Copy)]
enum Pt {
    /// Fixed to its leg: flat distance out from the bend line, and offset toward the punch.
    Leg([f64; 2]),
    /// On the bend zone, this fraction of the way from its middle to its end.
    Zone(f64),
}

struct Piece {
    ends: [Pt; 2],
    /// The same with a free end of the strip drawn back by T/2, so a disc of
    /// T/2 about any point of it is material (None: too short to have one).
    core: Option<[Pt; 2]>,
    side: f64,
    /// All of its material lies within this of the segment between `ends`...
    half: f64,
    /// ...which strays this far from the true mid-surface.
    sag: f64,
    flange: usize,
    /// The bend zone or the straight run beside it: it touches the punch tip and the die by design.
    held: bool,
    /// Above its leg's outer face and beyond the die shoulder, where no lower tooling can be.
    over: bool,
}

/// One side of the active bend, folded as `done` says, in its leg's frame.
/// Returns the straight run beside the bend, measured flat from the bend line.
fn side(strip: &Strip, done: u64, active: usize, out: bool, zone: (usize, f64), reach: f64, pieces: &mut Vec<Piece>) -> f64 {
    let (t, fold) = (strip.thickness, &strip.bends[active]);
    let dir = if out { 1.0 } else { -1.0 };
    let mut flange = if out { active + 1 } else { active };
    for k in 0..zone.0 {
        let f = |j: usize| Pt::Zone(j as f64 / zone.0 as f64);
        pieces.push(Piece { ends: [f(k), f(k + 1)], core: Some([f(k), f(k + 1)]), side: dir, half: t / 2.0 + zone.1, sag: zone.1, flange, held: true, over: true });
    }
    let total = if out { strip.length - fold.x } else { fold.x };
    let (mut s, mut p, mut heading, mut from, mut run) = (0.0f64, [0.0f64; 2], 0.0f64, Pt::Zone(1.0), None);
    let mut next = active as isize + if out { 1 } else { -1 };
    loop {
        let other = usize::try_from(next).ok().and_then(|j| strip.bends.get(j).map(|b| (j, b)));
        let folded = other.filter(|(j, _)| done >> j & 1 == 1 && *j != active);
        let end = match (other, folded) {
            (_, Some((_, b))) => (b.x - fold.x).abs() - b.allowance / 2.0,
            (Some((_, b)), None) => (b.x - fold.x).abs(),
            (None, _) => total,
        };
        let (u, last) = ([heading.cos(), heading.sin()], other.is_none());
        let q = [p[0] + (end - s) * u[0], p[1] + (end - s) * u[1]];
        if end > s {
            let held = run.is_none();
            let back = |d: f64| Pt::Leg([q[0] - d * u[0], q[1] - d * u[1]]);
            let core = if !last {
                Some([from, Pt::Leg(q)])
            } else if end - s > t / 2.0 + if held { fold.allowance / 2.0 } else { 0.0 } {
                Some([from, back(t / 2.0)])
            } else {
                None
            };
            let low = p[1].min(q[1]) - t / 2.0 * u[0].abs();
            let over = held || (low >= -t / 2.0 - 1e-9 && p[0].min(q[0]) - t / 2.0 >= reach);
            pieces.push(Piece { ends: [from, Pt::Leg(q)], core, side: dir, half: t / 2.0, sag: 0.0, flange, held, over });
        }
        (s, p, from) = (end, q, Pt::Leg(q));
        if other.is_none() {
            break;
        }
        flange = if out { flange + 1 } else { flange - 1 };
        next += if out { 1 } else { -1 };
        let Some((_, b)) = folded else {
            continue;
        };
        run.get_or_insert(s);
        // Folded the active bend's way, it curls toward the punch.
        let turn = b.angle.abs().to_radians() * if b.angle.signum() == fold.angle.signum() { 1.0 } else { -1.0 };
        let r = b.radius + t / 2.0;
        let c = [p[0] - turn.signum() * r * heading.sin(), p[1] + turn.signum() * r * heading.cos()];
        let steps = (turn.abs().to_degrees() / CHORD).ceil().max(1.0) as usize;
        let sag = r * (1.0 - (turn.abs() / (2.0 * steps as f64)).cos());
        let at = (p[1] - c[1]).atan2(p[0] - c[0]);
        for k in 1..=steps {
            let (a0, a1) = (at + turn * (k - 1) as f64 / steps as f64, at + turn * k as f64 / steps as f64);
            let q = [c[0] + r * a1.cos(), c[1] + r * a1.sin()];
            // The lowest material of this slice of the ring: at an end, or at the ring's bottom.
            let (lo, hi) = (a0.min(a1), a0.max(a1));
            let bottom = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * ((lo + std::f64::consts::FRAC_PI_2) / std::f64::consts::TAU).ceil();
            let mut low = if bottom <= hi { c[1] - r - t / 2.0 } else { f64::INFINITY };
            for a in [a0, a1] {
                low = low.min(c[1] + (r - t / 2.0) * a.sin()).min(c[1] + (r + t / 2.0) * a.sin());
            }
            let over = low >= -t / 2.0 - 1e-9 && p[0].min(q[0]) - t / 2.0 - sag >= reach;
            pieces.push(Piece { ends: [Pt::Leg(p), Pt::Leg(q)], core: Some([Pt::Leg(p), Pt::Leg(q)]), side: dir, half: t / 2.0 + sag, sag, flange, held: false, over });
            p = q;
        }
        (s, heading, from) = (s + b.allowance, heading + turn, Pt::Leg(p));
    }
    // A common section proves collisions all the way to the straight
    // end. At the edges of the bend the die has less to rest on.
    run.unwrap_or(total - strip.corner)
}

fn mul(a: I, b: f64) -> I {
    mul_o(a, I::point(b))
}

/// The bend's fixed sizes and where its parts are over a range of half angles.
struct Bend {
    /// Mid-surface, neutral, die shoulder and inside radii; the shoulder centre's x.
    rm: f64,
    rn: f64,
    rd: f64,
    r: f64,
    cx: f64,
    t: f64,
}

struct Pose {
    h: I,
    sin: I,
    cos: I,
    /// Height of the bend zone's centre over the die's top.
    centre: I,
}

/// The flat a leg needs beside the bend to stay on the die's shoulder through the stroke, measured flat from
/// the bend line: `least` what any V-die of this opening needs, `most` what the modeled die needs.
#[derive(Clone, Copy, Debug)]
pub(super) struct Support {
    pub(super) least: f64,
    pub(super) most: f64,
}

/// Half angles to which a sharper die shoulder never needs more flat: with shoulder radius p the need is
/// (V/2 + p tan 37.5 - sin h (r + t + p)) / cos h + h rn, whose slope in p, (tan 37.5 - sin h) / cos h, is
/// positive while sin h < tan 37.5 (h under 50.1 degrees).
const SHARP_LEAST: f64 = 50.0;

/// What any V-die of `opening` needs (`Support::least`) for a bend of `angle` degrees: the need of a
/// sharp-shouldered die, maximised over the stroke as far as `SHARP_LEAST` and rounded down. It is never under
/// V/2, the need at h = 0, nor ever over what a die of any shoulder radius needs.
pub(super) fn support_least(radius: f64, allowance: f64, t: f64, opening: f64, angle: f64) -> f64 {
    let hf = angle.abs().to_radians() / 2.0;
    let sharp = Bend { rm: radius + t / 2.0, rn: allowance / (2.0 * hf), rd: 0.0, r: radius, cx: opening / 2.0, t };
    let top = hf.min(SHARP_LEAST.to_radians());
    let mut least = opening / 2.0;
    if !(top > 0.0 && sharp.rn.is_finite()) {
        return least;
    }
    for k in 0..=64 {
        let at = sharp.pose(I::point(top * k as f64 / 64.0));
        let rest = sharp.rest(&at);
        // Past where the zone itself would sit on the corner the formula does not apply: no bound from there.
        if rest.lo >= 0.0 {
            least = least.max(add_o(rest, mul(at.h, sharp.rn)).lo);
        }
    }
    least
}

impl Bend {
    fn setup(radius: f64, allowance: f64, t: f64, opening: f64, hf: f64) -> Option<(Self, Support)> {
        let rd = die_radius(opening);
        let b = Self { rm: radius + t / 2.0, rn: allowance / (2.0 * hf), rd, r: radius, cx: opening / 2.0 + rd * (DIE_FACE.to_radians() / 2.0).tan(), t };

        // How much flat each leg needs to stay on its shoulder through the bend.
        let mut reach = 0.0f64;
        for k in 0..64 {
            let at = b.pose(I::new(hf * k as f64 / 64.0, hf * (k + 1) as f64 / 64.0));
            let rest = b.rest(&at);
            if !(rest.lo >= 0.0) {
                return None;
            }
            reach = reach.max(add_o(rest, mul(at.h, b.rn)).hi);
        }
        let least = support_least(radius, allowance, t, opening, 2.0 * hf.to_degrees()).min(reach);
        Some((b, Support { least, most: reach }))
    }

    fn pose(&self, h: I) -> Pose {
        let (sin, cos) = (un(UnOp::Sin, h), un(UnOp::Cos, h));
        // The leg's outer face is tangent to the zone's outer arc and to the shoulder's.
        let reach = I::point(self.r + self.t + self.rd);
        let centre = sub_o(div_o(sub_o(reach, mul(sin, self.cx)), cos), I::point(self.rd));
        Pose { h, sin, cos, centre }
    }

    /// From the zone's end along the leg to where it rests on the shoulder.
    fn rest(&self, at: &Pose) -> I {
        sub_o(mul(at.cos, self.cx), mul_o(add_o(at.centre, I::point(self.rd)), at.sin))
    }

    fn place(&self, pt: Pt, side: f64, at: &Pose) -> [I; 2] {
        let (x, y) = match pt {
            Pt::Zone(f) => {
                let a = mul(at.h, f);
                (mul(un(UnOp::Sin, a), self.rm), sub_o(at.centre, mul(un(UnOp::Cos, a), self.rm)))
            }
            Pt::Leg([along, off]) => {
                let l = sub_o(I::point(along), mul(at.h, self.rn));
                let d = self.rm - off;
                (add_o(mul(at.sin, d), mul_o(l, at.cos)), add_o(sub_o(at.centre, mul(at.cos, d)), mul_o(l, at.sin)))
            }
        };
        [mul(x, side), y]
    }

    fn edge(&self, e: &Edge, at: &Pose) -> [[I; 2]; 2] {
        let lift = if e.part.rides() { sub_o(at.centre, I::point(self.r)) } else { I::point(0.0) };
        [e.a, e.b].map(|p| [I::point(p[0]), add_o(I::point(p[1]), lift)])
    }
}

type Seg = [[I; 2]; 2];

fn dot(a: [I; 2], b: [I; 2]) -> I {
    add_o(mul_o(a[0], b[0]), mul_o(a[1], b[1]))
}

fn cross(a: [I; 2], b: [I; 2]) -> I {
    sub_o(mul_o(a[0], b[1]), mul_o(a[1], b[0]))
}

fn from(a: [I; 2], b: [I; 2]) -> [I; 2] {
    [sub_o(b[0], a[0]), sub_o(b[1], a[1])]
}

/// Squared distance from a point to a segment.
fn reach2(p: [I; 2], s: &Seg) -> I {
    let (e, w) = (from(s[0], s[1]), from(s[0], p));
    let den = dot(e, e);
    let t = if den.lo > 0.0 {
        let t = div_o(dot(w, e), den);
        I::new(t.lo.clamp(0.0, 1.0), t.hi.clamp(0.0, 1.0))
    } else {
        I::new(0.0, 1.0)
    };
    let q = [sub_o(w[0], mul_o(t, e[0])), sub_o(w[1], mul_o(t, e[1]))];
    add_o(un(UnOp::Square, q[0]), un(UnOp::Square, q[1]))
}

/// `q` lies wholly to one side of `p`'s line, or wholly past one of its ends.
fn splits(p: &Seg, q: &Seg) -> bool {
    let e = from(p[0], p[1]);
    let w = [from(p[0], q[0]), from(p[0], q[1])];
    let (n, d, den) = (w.map(|w| cross(e, w)), w.map(|w| dot(e, w)), dot(e, e));
    (n[0].lo > 0.0 && n[1].lo > 0.0) || (n[0].hi < 0.0 && n[1].hi < 0.0) || (d[0].hi < 0.0 && d[1].hi < 0.0) || (d[0].lo > den.hi && d[1].lo > den.hi)
}

/// The ends of `q` lie strictly on opposite sides of `p`'s line.
fn straddles(p: &Seg, q: &Seg) -> bool {
    let e = from(p[0], p[1]);
    let n = [cross(e, from(p[0], q[0])), cross(e, from(p[0], q[1]))];
    (n[0].lo > 0.0 && n[1].hi < 0.0) || (n[0].hi < 0.0 && n[1].lo > 0.0)
}

/// The distance between two segments: `lo` never above it, `hi` never below.
/// Segments that do not cross are nearest at an end of one of them.
fn gap(p: &Seg, q: &Seg) -> I {
    if straddles(p, q) && straddles(q, p) {
        return I::point(0.0);
    }
    let ends = [reach2(p[0], q), reach2(p[1], q), reach2(q[0], p), reach2(q[1], p)];
    let hi = ends.iter().fold(f64::INFINITY, |m, d| m.min(d.hi)).max(0.0);
    let lo = if splits(p, q) || splits(q, p) { ends.iter().fold(hi, |m, d| m.min(d.lo)).max(0.0) } else { 0.0 };
    un(UnOp::Sqrt, I::new(lo, hi))
}

/// Their boxes alone are farther apart than `need`.
fn far(p: &Seg, q: &Seg, need: f64) -> bool {
    (0..2).any(|k| {
        let span = |s: &Seg| (s[0][k].lo.min(s[1][k].lo), s[0][k].hi.max(s[1][k].hi));
        let ((a0, a1), (b0, b1)) = (span(p), span(q));
        a0 - b1 > need || b0 - a1 > need
    })
}

fn inside(poly: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut odd = false;
    for (i, a) in poly.iter().enumerate() {
        let b = poly[(i + 1) % poly.len()];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            odd = !odd;
        }
    }
    odd
}

#[derive(Clone, Copy)]
enum Other {
    Tool(usize),
    Sheet(usize),
}

fn bend(strip: &Strip, done: u64, active: usize, outline: &Outline, tip: usize, mirror: f64, name: &str) -> Result<(), Hit> {
    let unknown = |obstacle: String| Hit { flange: active, obstacle, uncertain: true, stock: false };
    let Some(fold) = strip.bends.get(active) else { return Err(unknown("no such bend".into())) };
    let t = strip.thickness;
    let total = fold.angle.abs();
    let sound = [t, strip.opening, fold.allowance, total].iter().all(|v| v.is_finite() && *v > 0.0) && fold.radius.is_finite() && fold.radius >= 0.0;
    if !sound || strip.bends.len() > 64 {
        return Err(unknown("bend sizes the sweep cannot read".into()));
    }
    // A flank meets the leg when the leg stands as steep as it does.
    let flank = 2.0 * outline[tip][2].abs().atan().to_degrees();
    if total / 2.0 > DIE_FACE + 1e-9 {
        return Err(unknown(format!("V die: a {:.0} degree die bottoms past {:.0} degrees, and flattening is not modelled", 180.0 - 2.0 * DIE_FACE, 2.0 * DIE_FACE)));
    }
    if total / 2.0 > flank + 1e-9 {
        return Err(Hit {
            flange: active,
            obstacle: format!("{name} flank: its {:.0} degree tip cannot form past {:.0} degrees", 180.0 - 2.0 * flank, 2.0 * flank),
            uncertain: false,
            stock: false,
        });
    }
    if let Some(obstacle) = under_nose(fold.radius, strip.named_radius, outline, tip, name) {
        return Err(Hit { flange: active, obstacle, uncertain: false, stock: true });
    }
    let hf = total.to_radians() / 2.0;
    let (b, support) = Bend::setup(fold.radius, fold.allowance, t, strip.opening, hf).ok_or_else(|| unknown("V die: the bend's radius does not fit this opening".into()))?;
    let reach = support.most;
    let steps = (total / 2.0 / CHORD).ceil().max(1.0) as usize;
    let zone = (steps, b.rm * (1.0 - (hf / (2.0 * steps as f64)).cos()));
    let mut pieces = Vec::new();
    for out in [false, true] {
        let run = side(strip, done, active, out, zone, reach, &mut pieces);
        if run < reach {
            let flange = if out { active + 1 } else { active };
            return Err(shoulder(flange, run, strip.opening, support));
        }
    }

    let (mut edges, stray) = chords(outline, tip, mirror);
    let punch: Vec<[f64; 2]> = edges.iter().map(|e| e.a).collect();
    edges.retain(|e| e.a[1].max(e.b[1]) <= SHOULDER + 1e-6);
    let (w, face) = (strip.opening / 2.0, DIE_FACE.to_radians().tan());
    let depth = (w * face).min(DIE_HEIGHT - 5.0);
    let (floor, wall) = (w - depth / face, die_half_width(strip.opening));
    let die = [[-wall, -DIE_HEIGHT], [-wall, 0.0], [-w, 0.0], [-floor, -depth], [floor, -depth], [w, 0.0], [wall, 0.0], [wall, -DIE_HEIGHT]];
    edges.extend(die.windows(2).map(|p| Edge { a: p[0], b: p[1], part: Part::Die }));
    for i in 0..RAM_PROFILE.len() {
        edges.push(Edge { a: RAM_PROFILE[i], b: RAM_PROFILE[(i + 1) % RAM_PROFILE.len()], part: Part::Ram });
    }
    for i in 0..BED_PROFILE.len() {
        edges.push(Edge { a: BED_PROFILE[i], b: BED_PROFILE[(i + 1) % BED_PROFILE.len()], part: Part::Bed });
    }

    let label = |part: Part| match part {
        Part::Tip => format!("{name} tip"),
        Part::Punch => format!("{name} body"),
        Part::Ram => "ram and punch clamp (assumed envelope)".to_string(),
        Part::Die => "V die body (Wila OZU width)".to_string(),
        Part::Bed => "press bed below the die (assumed envelope)".to_string(),
    };
    let skip = |p: &Piece, part: Part| (p.held && part == Part::Tip) || (p.over && part.lower());

    // Loaded flat on the die: a piece wholly inside a tool keeps its distance from that tool's edges.
    let flat = b.pose(I::point(0.0));
    for p in &pieces {
        let mid = p.ends.map(|e| b.place(e, p.side, &flat).map(|v| v.mid()));
        let m = [(mid[0][0] + mid[1][0]) / 2.0, (mid[0][1] + mid[1][1]) / 2.0];
        let within =
            [(Part::Punch, inside(&punch, [m[0], m[1] - t])), (Part::Ram, in_ram([m[0], m[1] - t])), (Part::Die, !p.over && inside(&die, m)), (Part::Bed, !p.over && in_bed(m))];
        if let Some((part, _)) = within.iter().find(|w| w.1) {
            return Err(Hit { flange: p.flange, obstacle: format!("{} at 0 of {total:.0} degrees", label(*part)), uncertain: !part.measured(), stock: false });
        }
    }

    // Every pair that could touch, the clearance to show, and the overlap that proves a collision.
    let mut pairs = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        for (j, e) in edges.iter().enumerate() {
            if !skip(p, e.part) {
                let stray = if e.part.measured() { stray } else { 0.0 };
                let sure = if e.part.measured() { t / 2.0 - p.sag - stray - 1e-6 } else { 0.0 };
                // The two legs being formed seat against the punch nose.
                // Prove separation from the rest of the punch, but demand
                // the handling margin only of remote flanges. Otherwise
                // even an isolated 90° bend fails on the 86° tool.
                let margin = if p.held && e.part == Part::Punch { 0. } else { MARGIN };
                pairs.push((i, Other::Tool(j), p.half + stray + margin, sure));
            }
        }
        for (j, q) in pieces.iter().enumerate() {
            if p.side < 0.0 && q.side > 0.0 && !(p.held && q.held) {
                pairs.push((i, Other::Sheet(j), p.half + q.half + MARGIN, t - p.sag - q.sag - 1e-6));
            }
        }
    }
    let hit = |(i, other, ..): (usize, Other, f64, f64), h: f64, uncertain: bool| {
        let obstacle = match other {
            Other::Tool(j) => label(edges[j].part),
            Other::Sheet(j) => format!("flange {}", pieces[j].flange + 1),
        };
        Hit { flange: pieces[i].flange, obstacle: format!("{obstacle} at {:.0} of {total:.0} degrees", 2.0 * h.to_degrees()), uncertain, stock: false }
    };
    let placed = |at: &Pose, core: bool| {
        let sheet: Vec<Option<Seg>> = pieces.iter().map(|p| if core { p.core } else { Some(p.ends) }.map(|e| e.map(|e| b.place(e, p.side, at)))).collect();
        let tools: Vec<Seg> = edges.iter().map(|e| b.edge(e, at)).collect();
        (sheet, tools)
    };

    let mut near = None;
    let (mut todo, mut tries) = (vec![(0.0, hf)], 0);
    while let Some((lo, hi)) = todo.pop() {
        let (sheet, tools) = placed(&b.pose(I::new(lo, hi)), false);
        let close = pairs.iter().find(|&&(i, other, need, _)| {
            let (Some(p), Some(q)) = (
                &sheet[i],
                match other {
                    Other::Tool(j) => Some(&tools[j]),
                    Other::Sheet(j) => sheet[j].as_ref(),
                },
            ) else {
                return false;
            };
            !far(p, q, need) && !(gap(p, q).lo > need)
        });
        let Some(&pair) = close else { continue };
        tries += 1;
        if hi - lo <= hf / FINEST || tries >= BUDGET {
            near = Some((pair, (lo + hi) / 2.0));
            break;
        }
        let mid = (lo + hi) / 2.0;
        todo.push((mid, hi));
        todo.push((lo, mid));
    }
    let Some((pair, h)) = near else { return Ok(()) };

    // Not shown clear. A certain collision is one angle at which material is shown inside a measured thing.
    for k in 0..=WITNESSES {
        let h = hf * k as f64 / WITNESSES as f64;
        let (sheet, tools) = placed(&b.pose(I::point(h)), true);
        let through = pairs.iter().find(|&&(i, other, _, sure)| {
            let (Some(p), Some(q)) = (
                &sheet[i],
                match other {
                    Other::Tool(j) => Some(&tools[j]),
                    Other::Sheet(j) => sheet[j].as_ref(),
                },
            ) else {
                return false;
            };
            sure > 0.0 && !far(p, q, sure) && gap(p, q).hi < sure
        });
        if let Some(&pair) = through {
            return Err(hit(pair, h, false));
        }
    }
    Err(hit(pair, h, true))
}

#[cfg(test)]
mod tests {
    use super::super::Fold;
    use super::*;

    const T: f64 = 1.5;

    /// 1.5 mm sheet, 1.5 mm inside radius, K 0.4, 12 mm die.
    fn strip(length: f64, bends: &[(f64, f64)]) -> Strip {
        let bends = bends.iter().enumerate().map(|(id, &(x, angle))| Fold { id, x, angle, radius: 1.5, allowance: angle.abs().to_radians() * (1.5 + 0.4 * T) }).collect();
        Strip { thickness: T, length, corner: 0., bends, opening: 12.0, named_radius: false }
    }

    const TOOLS: [Tool; 4] = [Tool::StraightRight, Tool::StraightLeft, Tool::GooseneckLeft, Tool::GooseneckRight];

    #[test]
    fn profiles_are_the_catalog_punches() {
        for (outline, tip, angle) in [(&ACUTE, ACUTE_TIP, 28.0), (&SWAN, SWAN_TIP, 86.0)] {
            let (p, q) = (outline[tip], outline[(tip + 1) % 32]);
            let turn = 4.0 * p[2].abs().atan();
            assert!((180.0 - turn.to_degrees() - angle).abs() < 1e-3, "tip angle");
            let radius = (q[0] - p[0]).hypot(q[1] - p[1]) / 2.0 / (turn / 2.0).sin();
            assert!((radius - 1.0).abs() < 1e-3, "tip radius {radius}");
            let (edges, stray) = chords(outline, tip, 1.0);
            assert!(stray < 0.05, "chords stray {stray}");
            assert!(edges.iter().map(|e| e.a[1]).fold(f64::INFINITY, f64::min).abs() < 1e-3, "tip at the origin");
            // A 20 mm tang stands on the 220 mm shoulder.
            assert!(outline.iter().any(|v| v[1] == SHOULDER && v[0] == 10.2) && outline.iter().any(|v| v[1] == SHOULDER && v[0] == -10.2));
        }
    }

    #[test]
    fn a_plain_bend_clears_every_punch() {
        let s = strip(100.0, &[(50.0, 90.0)]);
        for tool in TOOLS {
            sweep(&s, 0, 0, tool).unwrap_or_else(|e| panic!("{tool}: {e:?}"));
        }
        assert!(sweep(&strip(100.0, &[(50.0, -90.0)]), 0, 0, Tool::StraightRight).is_ok());
    }

    #[test]
    fn a_return_flange_needs_the_throat_on_its_side() {
        // A 30 mm flange already up, 22 mm from the bend: it swings in over the punch tip.
        let s = strip(100.0, &[(30.0, 90.0), (52.0, 90.0)]);
        let hit = sweep(&s, 1, 1, Tool::StraightRight).unwrap_err();
        assert!(!hit.uncertain && hit.flange == 0 && hit.obstacle.starts_with("acute punch body"), "{hit:?}");
        sweep(&s, 1, 1, Tool::GooseneckLeft).unwrap();
        let hit = sweep(&s, 1, 1, Tool::GooseneckRight).unwrap_err();
        assert!(!hit.uncertain && hit.flange == 0 && hit.obstacle.starts_with("swan neck punch body"), "{hit:?}");
        // Mirrored, the other throat. Bent first, the same flange is in nobody's way.
        let m = strip(100.0, &[(48.0, 90.0), (70.0, 90.0)]);
        assert!(sweep(&m, 2, 0, Tool::GooseneckRight).is_ok());
        assert!(sweep(&m, 2, 0, Tool::GooseneckLeft).is_err());
        assert!(sweep(&s, 0, 1, Tool::StraightRight).is_ok());
    }

    #[test]
    fn a_closing_box_is_a_certain_collision() {
        // Both outer walls of a 40 mm box are up, one 140 long: closing the middle bend drives them through the punch and each other.
        let s = strip(260.0, &[(40.0, 90.0), (80.0, 90.0), (120.0, 90.0)]);
        for tool in TOOLS {
            let hit = sweep(&s, 0b101, 1, tool).unwrap_err();
            assert!(!hit.uncertain, "{tool} {hit:?}");
        }
    }

    #[test]
    fn distances_bound_both_ways() {
        let seg = |a: [f64; 2], b: [f64; 2]| [a.map(I::point), b.map(I::point)];
        let d = gap(&seg([0.0, 0.0], [4.0, 0.0]), &seg([1.0, 3.0], [9.0, 3.0]));
        assert!(d.lo <= 3.0 && d.hi >= 3.0 && d.hi - d.lo < 1e-9, "{d:?}");
        // Collinear and apart, like the lips of a C before it closes.
        let d = gap(&seg([0.0, 0.0], [4.0, 0.0]), &seg([6.0, 0.0], [9.0, 0.0]));
        assert!(d.lo <= 2.0 && d.hi >= 2.0 && d.hi - d.lo < 1e-9, "{d:?}");
        // Through each other: no end is near, and it is still a collision.
        assert_eq!(gap(&seg([0.0, 0.0], [4.0, 0.0]), &seg([2.0, -5.0], [2.0, 5.0])), I::point(0.0));
        // Unsure whether they cross: no clearance is claimed.
        let wide = [[I::new(1.0, 3.0), I::new(-1.0, 1.0)], [I::point(2.0), I::point(5.0)]];
        assert_eq!(gap(&seg([0.0, 0.0], [4.0, 0.0]), &wide).lo, 0.0);
    }

    #[test]
    fn a_step_hangs_beside_the_die_or_is_unsettled() {
        // The first flange points down during the second bend of a Z.
        let far = strip(120.0, &[(40.0, 90.0), (80.0, -90.0)]);
        assert!(sweep(&far, 1, 1, Tool::StraightRight).is_ok());
        let near = strip(120.0, &[(40.0, 90.0), (52.0, -90.0)]);
        let hit = sweep(&near, 1, 1, Tool::StraightRight).unwrap_err();
        assert!(hit.uncertain && hit.flange <= 1 && hit.obstacle.starts_with("V die"), "{hit:?}");
    }

    #[test]
    fn limits_are_named_not_guessed() {
        let acute = strip(100.0, &[(50.0, 120.0)]);
        assert!(sweep(&acute, 0, 0, Tool::StraightRight).is_ok());
        let hit = sweep(&acute, 0, 0, Tool::GooseneckLeft).unwrap_err();
        assert!(!hit.uncertain && hit.obstacle.contains("cannot form past 94"), "{hit:?}");
        let hit = sweep(&strip(100.0, &[(50.0, 151.0)]), 0, 0, Tool::StraightRight).unwrap_err();
        assert!(hit.uncertain && hit.obstacle.contains("flattening"), "{hit:?}");
        // 4 mm of flat is under what any 12 mm V-die needs (6 at h = 0, 7.1 at 45 degrees), whatever its shoulder
        // radius: a certain failure, not one about the assumed die.
        let hit = sweep(&strip(100.0, &[(4.0, 90.0)]), 0, 0, Tool::StraightRight).unwrap_err();
        assert!(!hit.uncertain && hit.flange == 0 && hit.obstacle.starts_with("V die shoulder") && hit.obstacle.contains("no 12.00 mm V-die"), "{hit:?}");
    }

    /// The m07 shroud's U on its second stroke: 0.063 in 5052 (1.6002 mm), R 0.9906, K 0.4, 8T die (12.8016
    /// mm), `web` of flat between the second bend's line and the first bend's zone, the first leg `leg` long.
    fn shroud(leg: f64, web: f64) -> Strip {
        let (th, r) = (1.6002, 0.9906);
        let ba = std::f64::consts::FRAC_PI_2 * (r + 0.4 * th);
        let (a, b) = (leg, leg + web + ba / 2.0);
        let bends = [(a, 90.0), (b, 90.0)].iter().enumerate().map(|(id, &(x, angle))| Fold { id, x, angle, radius: r, allowance: ba }).collect();
        Strip { thickness: th, length: b + 56.0, corner: 0., bends, opening: 8.0 * th, named_radius: true }
    }

    #[test]
    fn a_web_under_any_dies_need_is_a_collision() {
        // Any 12.80 mm V-die, sharp-shouldered or not, needs 7.74 mm beside this bend (at 45 of its 90 degrees);
        // the modeled die (R1.1 shoulders) needs 7.90. Under the first, no die forms it; between them, only the
        // assumed die is shown not to.
        let least = support_least(0.9906, std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002), 1.6002, 8.0 * 1.6002, 90.0);
        assert!((7.74..7.75).contains(&least), "{least}");
        for tool in TOOLS {
            let hit = sweep(&shroud(56.0, 7.30), 0b01, 1, tool).unwrap_err();
            assert!(
                !hit.uncertain && hit.flange == 1 && hit.obstacle == "V die shoulder: 7.30 mm of flat beside the bend, and no 12.80 mm V-die supports less than 7.74",
                "{tool}: {hit:?}"
            );
            let hit = sweep(&shroud(56.0, 7.80), 0b01, 1, tool).unwrap_err();
            assert!(hit.uncertain && hit.obstacle == "V die shoulder: 7.80 mm of flat beside the bend, and a 12.80 mm opening needs 7.90", "{tool}: {hit:?}");
        }
        // The same flat beside a single bend, run to the blank's edge: 8 mm is enough for the modeled die. (On
        // the U a first leg that long swings into the punch on this narrow a web.)
        let edge = |run: f64| {
            let Strip { bends, .. } = shroud(56.0, 8.0);
            Strip { bends: vec![Fold { x: run, ..bends[1] }], length: run + 56.0, ..shroud(56.0, 8.0) }
        };
        for tool in TOOLS {
            sweep(&edge(8.0), 0, 0, tool).unwrap_or_else(|e| panic!("{tool}: {e:?}"));
            assert!(!sweep(&edge(7.30), 0, 0, tool).unwrap_err().uncertain);
        }
    }

    #[test]
    fn a_radius_under_the_punch_nose_is_not_formed() {
        // 0.5 mm sheet on a 4 mm die. Both punches have an R1 nose: a drawn 0.5 mm radius is the nose's 1 mm in the part.
        let thin = |r: f64, named: bool| {
            let bends = vec![Fold { id: 0, x: 30.0, angle: 90.0, radius: r, allowance: std::f64::consts::FRAC_PI_2 * (r + 0.4 * 0.5) }];
            Strip { thickness: 0.5, length: 60.0, corner: 0., bends, opening: 4.0, named_radius: named }
        };
        assert!((nose_radius(&ACUTE, ACUTE_TIP) - 1.0).abs() < 1e-3 && (nose_radius(&SWAN, SWAN_TIP) - 1.0).abs() < 1e-3);
        for tool in TOOLS {
            let hit = sweep(&thin(0.5, false), 0, 0, tool).unwrap_err();
            let name = if matches!(tool, Tool::StraightRight | Tool::StraightLeft) { "acute punch" } else { "swan neck punch" };
            assert!(
                !hit.uncertain && hit.stock && hit.obstacle == format!("{name} tip: its R1 nose cannot form a 0.5 mm inside radius; the part takes the nose's"),
                "{tool}: {hit:?}"
            );
        }
        sweep(&thin(1.0, false), 0, 0, Tool::StraightRight).unwrap();
        // R1 to its designation's last digit: OSH Cut's 0.039 in (0.9906 mm) for this very tool is its R1.
        sweep(&thin(0.9906, false), 0, 0, Tool::StraightRight).unwrap();
        assert!(sweep(&thin(0.94, false), 0, 0, Tool::StraightRight).unwrap_err().obstacle.starts_with("acute punch tip"));
        // A shop that names its tooling radius has said what its punch makes.
        sweep(&thin(0.94, true), 0, 0, Tool::StraightRight).unwrap();
    }

    /// 0.063 in 5052 sheet (`1.6002 mm`, `R=1.65 mm`, `K=0.4`, 8T = `12.8016 mm` die).
    fn enclosure_strip(length: f64, bends: &[(f64, f64)]) -> Strip {
        let th = 1.6002;
        let r = 1.65;
        let ba = std::f64::consts::FRAC_PI_2 * (r + 0.4 * th);
        let bends = bends.iter().enumerate().map(|(id, &(x, angle))| Fold { id, x, angle, radius: r, allowance: ba * angle.abs() / 90.0 }).collect();
        Strip { thickness: th, length, corner: 0., bends, opening: 8.0 * th, named_radius: false }
    }

    #[test]
    fn long_first_stroke_and_wide_u_channel_clear_finite_clamp_and_ram() {
        // Task 13 cover geometry: 221.1 mm web, 154.15 mm walls (total blank 529.4 mm).
        let (web, wall) = (221.10, 154.15);
        let s = enclosure_strip(web + 2.0 * wall, &[(wall, 90.0), (wall + web, 90.0)]);
        // First stroke swings the 375 mm leg past y = 220 mm at x > 265 mm: well outside the 88 mm clamp and 200 mm ram.
        for tool in TOOLS {
            sweep(&s, 0, 0, tool).unwrap_or_else(|e| panic!("stroke 1 {tool}: {e:?}"));
        }
        // Second stroke puts the first wall's tip at x ≈ 47.8 mm, y ≈ 265 mm: clears the ±44 mm clamp.
        sweep(&s, 0b01, 1, Tool::StraightRight).unwrap_or_else(|e| panic!("stroke 2: {e:?}"));
    }

    #[test]
    fn deep_c_channel_with_return_lips_hits_punch_clamp_on_final_wall_not_first_stroke() {
        // Task 13 chassis geometry: 207.1 mm base, 151.1 mm walls, 15.8 mm return lips (total 540.9 mm).
        let (base, wall, lip) = (207.10, 151.10, 15.80);
        let s = enclosure_strip(base + 2.0 * (wall + lip), &[(lip, 90.0), (lip + wall, 90.0), (lip + wall + base, 90.0), (lip + 2.0 * wall + base, 90.0)]);
        // First 3 strokes (lips first, then first wall) clear the finite clamp and ram.
        sweep(&s, 0b0000, 0, Tool::StraightRight).unwrap();
        sweep(&s, 0b0001, 3, Tool::StraightLeft).unwrap();
        sweep(&s, 0b1001, 1, Tool::StraightRight).unwrap();
        // Final wall stroke swings the formed return lip to x ≈ 28 mm, y ≈ 242 mm: inside the ±44 mm clamp.
        for tool in TOOLS {
            let hit = sweep(&s, 0b1011, 2, tool).unwrap_err();
            assert!(hit.uncertain && hit.obstacle.starts_with("ram and punch clamp"), "{tool}: {hit:?}");
        }
    }

    #[test]
    fn medium_c_channel_clears_lips_first_and_catches_wall_before_lips_collision() {
        // Task 16 chassis geometry: 165.1 mm base, 119.1 mm walls, 15.8 mm return lips (total 434.9 mm).
        let (base, wall, lip) = (165.10, 119.10, 15.80);
        let s = enclosure_strip(base + 2.0 * (wall + lip), &[(lip, 90.0), (lip + wall, 90.0), (lip + wall + base, 90.0), (lip + 2.0 * wall + base, 90.0)]);
        // Lips-first order clears every stroke with the relieved acute punch (lip ends at x ≈ 21 mm, y ≈ 189 mm, below the 220 mm shoulder).
        sweep(&s, 0b0000, 0, Tool::StraightRight).unwrap();
        sweep(&s, 0b0001, 3, Tool::StraightLeft).unwrap();
        sweep(&s, 0b1001, 1, Tool::StraightRight).unwrap();
        sweep(&s, 0b1011, 2, Tool::StraightLeft).unwrap();
        // Forming a wall before the opposite wall's lip still triggers a proven measured collision against the punch.
        for tool in TOOLS {
            let hit = sweep(&s, 0b0010, 2, tool).unwrap_err();
            assert!(!hit.uncertain && hit.obstacle.contains("punch body"), "{tool}: {hit:?}");
        }
    }

    #[test]
    fn tight_opposing_hat_bends_still_hit_v_die_body() {
        // Task 16 teensy-pedestal hat bracket: 21.6 mm top, 11.5 mm legs between opposite 90° bends, 15.3 mm feet.
        let (foot, leg, top) = (15.30, 11.50, 21.60);
        let s = enclosure_strip(top + 2.0 * (leg + foot), &[(foot, 90.0), (foot + leg, -90.0), (foot + leg + top, -90.0), (foot + 2.0 * leg + top, 90.0)]);
        // After forming one foot and the opposite top bend, the adjacent opposite bend hits the 40 mm Wila OZU V-die body.
        for tool in TOOLS {
            let hit = sweep(&s, 0b0101, 1, tool).unwrap_err();
            assert!(hit.uncertain && hit.obstacle.starts_with("V die body"), "{tool}: {hit:?}");
        }
    }
}
