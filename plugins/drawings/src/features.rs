//! Round features, read back from the field: every full circle a view found is probed with rays
//! just inside and just outside it, and the material they pass through says what the circle is:
//! a hole's wall (and how deep, or through), a boss, a countersink's rim. Concentric ones are
//! put together into one callout: a through hole with its counterbore or countersink.

mod bolt_circle;
mod cavities;
mod grid;
mod half_bore;
mod helix;
mod notches;
mod off_axis;
mod posts;
mod rounds;
pub(crate) mod walls;

use crate::drawing::Precision;
use crate::geom::*;
use bolt_circle::partition_bolt_circles;
use grid::partition_grids;
use ink_core::v3::dot as dot3;

pub use cavities::{CutoutProfile, Pocket, PocketItem, Slot, SlotItem, detect_pockets, detect_slots, group_pockets, group_slots, round_groove_items};
pub(crate) use cavities::{group_pockets_at, group_slots_at};
pub use grid::{GridKind, HoleGrid};
pub use half_bore::{HalfBore, half_bores};
pub use helix::{Helix, helices};
pub use notches::{Notch, notches};
pub(crate) use off_axis::off_axis_holes_at;
pub use off_axis::{OffAxisHole, ellipse_axes, off_axis_holes};
pub use posts::{Post, posts};
pub(crate) use rounds::cylinder_at;
pub use rounds::{BrokenRim, InterruptedBore, Opening, RimGap, Tapped, broken_rims, interrupted_bores, opening, rounds, tapped};

/// What a circle seen along its axis bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoundKind {
    /// Air inside it and material outside, from depth `from` to `to`. `near`: it opens at the
    /// surface facing the viewer. `far`: it runs out of the far side of its material.
    Hole {
        from: f64,
        to: f64,
        near: bool,
        far: bool,
    },
    /// Material inside it and air outside.
    Boss {
        from: f64,
        to: f64,
    },
    /// The rim of a cone at depth `at`: a countersink's (`hole`) or a chamfered boss's, its
    /// included angle in degrees. `near`: it opens on the side facing the viewer (else far side).
    Cone {
        hole: bool,
        angle: f64,
        at: f64,
        near: bool,
    },
    /// The blend a blind hole's wall runs out through at depth `at`, landing on no floor: the
    /// hole's depth is its wall's (`rounds::foot`). `radius`: a round's, none for a blend of no
    /// one radius (an elliptical one).
    Blend {
        radius: Option<f64>,
        at: f64,
    },
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct Round {
    pub c: P,
    pub r: f64,
    pub visible: bool,
    pub part: u16,
    pub kind: RoundKind,
}

/// A hole as a drawing calls it out.
#[derive(Clone, Debug, Default)]
pub struct Hole {
    pub precision: Precision,
    /// Where its like are, in the view's millimetres.
    pub at: Vec<P>,
    /// Number of aligned walls per position for a repeated through cut.
    pub walls: usize,
    /// Axial cut intervals from the outside of the named view, where another
    /// wall could be cut in error. Never the overall span of a group.
    pub wall: Option<String>,
    pub dia: f64,
    /// `dia` is the width across its mouth (`rounds::opening`), no circle having been traced
    /// round it: of a thread modelled as a helix, between its void's minor and major diameters.
    pub across: bool,
    /// Visible entrance of a modelled thread, for leader placement only.
    pub tap_entry: Option<f64>,
    pub through: bool,
    /// How deep, where not through.
    pub depth: Option<f64>,
    /// The blend its wall runs out through at that depth, where it lands on no floor: a round's
    /// radius, or none for a blend of no one radius.
    pub blend: Option<Option<f64>>,
    /// Counterbore at the end facing the viewer: diameter and depth from the outer entry surface.
    pub cbore: Option<(f64, f64)>,
    /// Additional wider coaxial counterbore steps facing the viewer (e.g. an O-ring gland above a
    /// stepped gallery), each `(diameter, depth from the outer entry surface)`.
    pub cbore_extra: Vec<(f64, f64)>,
    /// Counterbore at the far end, away from the viewer: diameter and depth from the far surface.
    pub cbore_far: Option<(f64, f64)>,
    /// Additional wider coaxial counterbore steps at the far end, each `(diameter, depth from far surface)`.
    pub cbore_far_extra: Vec<(f64, f64)>,
    /// Grooves round its wall (a retaining ring's, an O-ring's), the nearest its mouth first.
    pub grooves: Vec<Groove>,
    /// Countersink at the end facing the viewer: diameter and included angle in degrees.
    pub csink: Option<(f64, f64)>,
    /// Countersink at the far end, away from the viewer: diameter and included angle in degrees.
    pub csink_far: Option<(f64, f64)>,
    /// It opens on the side away from the viewer.
    pub far_side: bool,
    /// The depths it and its counterbore span.
    pub span: (f64, f64),
    pub part: u16,
    /// A thread's designation, where the caller gave one for this hole.
    pub thread: Option<String>,
    /// The bore its thread is cut in: the hole's own, or a step at either end of it (a tapped
    /// port's seat over a narrower bore running on), whose depth is the thread's.
    pub thread_in: ThreadIn,
    /// What that bore is, read against its thread: a tap drill, the nominal diameter standing
    /// for the thread, or a modelled helix. None with no thread, or one whose size is not read.
    pub thread_bore: Option<crate::drawing::ThreadBore>,
    /// The caller's thread designations (their indices in `holes`' `threads`) that name it.
    pub named_by: Vec<usize>,
    /// A point request that would replace a different thread or threaded step.
    pub thread_conflict: Option<usize>,
    /// The tapped holes named by their frames (their indices in `tapped`'s `taps`) that it is.
    pub taps: Vec<usize>,
    /// A model or caller naming a frame states the thread reach in the designation itself.
    pub explicit_reach: bool,
    /// The circle its like are spaced equally round, where they are a bolt circle.
    pub bolt_circle: Option<BoltCircle>,
    /// Certified 2D perforation grid (rectangular or hexagonal array) when dense vent holes form
    /// a regular lattice.
    pub grid: Option<HoleGrid>,
    /// Unit outward axis in model coordinates when the hole is not aligned with x, y or z.
    pub axis: Option<[f64; 3]>,
    /// Tilt angle in degrees between the hole axis and its callout view's line of sight.
    pub tilt_deg: Option<f64>,
    /// Projected rim-plane unit basis `(u_2d, v_2d)` in the callout view's coordinates, so a
    /// leader lands on the exact projected ellipse rim.
    pub rim: Option<(P, P)>,
}

/// A groove round the wall of a bore that is the same size on both sides of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Groove {
    pub dia: f64,
    pub width: f64,
    /// From the end of the hole it is nearer, of those that are open, to its near edge.
    pub deep: f64,
    /// That end is the one away from the viewer.
    pub far: bool,
}

/// Which of a hole's bores its thread is cut in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadIn {
    /// The hole's own bore, as deep as it runs (`THRU` where it runs through).
    #[default]
    Bore,
    /// Its step (counterbore) at the end facing the viewer.
    Cbore,
    /// Its step at the far end.
    CboreFar,
}

/// Holes spaced equally round a circle (a pitch circle), called out on it rather than placed
/// one by one: its centre is dimensioned and the angle between them is 360 / their count.
/// With no hole on one of the view's cardinal axes, `clock_deg` gives the acute offset from
/// `ref_axis_angle` to `ref_hole_angle` (both view-coordinate radians, CCW from +x).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoltCircle {
    pub centre: P,
    /// The pitch circle's diameter.
    pub pcd: f64,
    /// Clocking angle in degrees where no hole is on a centre line of the view (clocked off
    /// them, or straddling both: four at 45), rounded as it prints; `None` where one is.
    pub clock_deg: Option<f64>,
    /// View-coordinate angle (radians) of the reference hole used for the angular dimension.
    pub ref_hole_angle: f64,
    /// View-coordinate angle (radians) of the cardinal reference axis (`0`, `pi/2`, `pi`, `3pi/2`).
    pub ref_axis_angle: f64,
}

/// Two sizes of like holes agree where they print alike or differ by no more than tracing's
/// jitter: a fifth of the 0.01 mm a callout prints to, so a real 0.03 mm step is never lost.
const JITTER: f64 = 2e-3;

/// Whether two sizes are one: they print alike, or differ by tracing's jitter alone.
pub(crate) fn same_size(a: f64, b: f64) -> bool {
    (a - b).abs() <= JITTER || crate::text::number(a, 2) == crate::text::number(b, 2)
}

/// `same_size` of two sizes either may lack: both lacking, or both there and alike.
fn same_opt(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => same_size(x, y),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Items put into groups of their like, each group in the order its first was met.
pub(crate) fn grouped<T>(items: impl IntoIterator<Item = T>, alike: impl Fn(&T, &T) -> bool) -> Vec<Vec<T>> {
    let mut groups: Vec<Vec<T>> = Vec::new();
    for item in items {
        match groups.iter_mut().find(|g| alike(&g[0], &item)) {
            Some(like) => like.push(item),
            None => groups.push(vec![item]),
        }
    }
    groups
}

/// Only repeated cuts from the very same projected contour count as aligned.
/// Keep the physical count when some positions pierce fewer walls than others.
fn aligned<T: PartialEq>(positions: impl IntoIterator<Item = T>) -> Option<(Vec<T>, usize)> {
    let groups = grouped(positions, T::eq);
    let count = groups.first()?.len();
    (count > 1 && groups.iter().all(|g| g.len() == count)).then(|| (groups.into_iter().map(|mut g| g.pop().unwrap()).collect(), count))
}

fn counted(mut lines: Vec<String>, n: usize, walls: usize) -> Vec<String> {
    if walls > 1 {
        lines[0].push_str(&format!(" {walls} WALLS"));
    }
    if n > 1 {
        lines[0] = format!("{n}\u{d7} {}", lines[0]);
    }
    lines
}

/// How far any hole may sit from where an `EQ SP ON Ø… BC` callout puts it: half the 0.01 mm the
/// drawing prints to, so the callout places every hole as exactly as dimensioning it would.
/// Traced hole centres on real bolt circles fit their pattern to under 1e-6 mm, so this costs no
/// true pattern; holes that merely lie near some circle (any three lie on one) are refused.
pub const EQ_SP_POS: f64 = 5e-3;

impl BoltCircle {
    /// The clocking angle as printed. It is already rounded to the places that keep every hole
    /// within [`EQ_SP_POS`] of where it is (a tenth of a degree, or finer).
    pub fn clock_text(&self) -> Option<String> {
        Some(format!("{}\u{b0}", crate::text::number(self.clock_deg?, 4)))
    }
}

impl Hole {
    /// All near-side counterbore steps `(diameter, depth from outer entry surface)`, innermost first.
    pub(crate) fn near_cbores(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.cbore.into_iter().chain(self.cbore_extra.iter().copied())
    }

    /// All far-side counterbore steps `(diameter, depth from far entry surface)`, innermost first.
    pub(crate) fn far_cbores(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.cbore_far.into_iter().chain(self.cbore_far_extra.iter().copied())
    }

    /// Largest diameter across the bore and all of its counterbore/countersink steps.
    pub(crate) fn max_diameter(&self) -> f64 {
        std::iter::once(self.dia)
            .chain(self.near_cbores().map(|c| c.0))
            .chain(self.far_cbores().map(|c| c.0))
            .chain(self.csink.map(|c| c.0))
            .chain(self.csink_far.map(|c| c.0))
            .fold(0.0_f64, f64::max)
    }

    /// Diameter of the mouth facing the viewer, where the leader lands.
    pub(crate) fn mouth_diameter(&self) -> f64 {
        self.near_cbores().map(|c| c.0).fold(self.tap_entry.unwrap_or(self.dia), f64::max).max(self.csink.map_or(0.0, |c| c.0))
    }

    pub(crate) const HOLD: &str = "HOLD";

    /// The pilot length does not establish thread engagement. Keep the geometric
    /// reach in the existing bore callout, but qualify it on the sheet and in JSON.
    pub(crate) fn thread_note(&self) -> Option<&'static str> {
        let thread = self.thread.as_deref()?;
        if thread.contains('↧') || thread.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("THRU") || w.eq_ignore_ascii_case("THROUGH")) {
            return None;
        }
        Some(if self.explicit_reach || self.across && !self.through { "THREAD DEPTH NOT STATED" } else { "BORE ONLY - THREAD DEPTH NOT STATED" })
    }

    /// Qualify geometric reach at the figure itself, on every printed copy.
    /// The legacy callout and reference in the answer retain their spelling,
    /// with thread_note alongside the callout when engagement is unknown.
    pub(crate) fn shop_lines(&self, mut lines: Vec<String>) -> Vec<String> {
        if let Some(note) = self.thread_note() {
            if !self.explicit_reach
                && let Some(thread) = &self.thread
            {
                for line in &mut lines {
                    if let Some((before, after)) = line.split_once(thread)
                        && (after.starts_with(" THRU") || after.starts_with(" ↧"))
                    {
                        *line = format!("{before}{thread} BORE{after}");
                    }
                }
            }
            lines.push(note.into());
        }
        // A named thread reach replaces the old depth suffix, but doesn't
        // replace the measured cylindrical pilot or seat. A nominal thread
        // diameter or an opening across a helix isn't a pilot measurement.
        if self.explicit_reach && (!self.across || self.thread_in != ThreadIn::Bore) {
            let n = |v| self.precision.size(v);
            let size = |d| match self.thread_bore {
                Some(crate::drawing::ThreadBore::Pilot) => format!(" Ø{}", self.precision.diameter(d)),
                _ => String::new(),
            };
            let seat = match self.thread_in {
                ThreadIn::Cbore => self.cbore,
                ThreadIn::CboreFar => self.cbore_far,
                ThreadIn::Bore => None,
            };
            if let Some((d, depth)) = seat {
                let side = if self.thread_in == ThreadIn::CboreFar && !self.far_side { " FAR SIDE" } else { "" };
                lines.push(format!("SEAT{} ↧{}{side}", size(d), n(depth)));
            } else if self.through {
                lines.push(format!("BORE{} THRU", size(self.dia)));
            } else if let Some(depth) = self.depth {
                let end = match self.blend {
                    Some(Some(r)) => format!(" TO R{} BLEND", crate::text::number(r, 2)),
                    Some(None) => " TO BLEND".into(),
                    None => String::new(),
                };
                lines.push(format!("BORE{} ↧{}{end}", size(self.dia), n(depth)));
            }
        }
        // Depth in the legacy callout is to full diameter below the cone.
        if !self.through && self.depth.is_some() && (self.csink.is_some() || self.csink_far.is_some()) {
            lines.push("BORE DEPTH BELOW CONE".into());
        }
        lines
    }

    /// What the callout says of one such hole, line by line, as ASME Y14.5 letters it. Holes are
    /// alike, and counted together, where these lines are the same or their sizes differ by
    /// tracing's jitter alone (`alike`).
    pub fn spec(&self) -> Vec<String> {
        let n = |v| self.precision.size(v);
        // A thread cut in a step names that step, as deep as it; the hole is its own bore.
        let bore_thread = self.thread.as_deref().filter(|_| self.thread_in == ThreadIn::Bore);
        let size = match bore_thread {
            Some(t) => t.to_string(),
            None => format!("\u{d8}{}", self.precision.figure(true, self.dia, self.depth.is_some_and(|d| self.precision.near(false, d)))),
        };
        // A designation that already says it runs through is not told so twice.
        let says_through = bore_thread.is_some_and(|t| t.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("THRU") || w.eq_ignore_ascii_case("THROUGH")));
        let reach = match (self.through, self.depth) {
            // A frame locates a tap. Its pilot bore says nothing about thread reach.
            _ if bore_thread.is_some() && self.explicit_reach => String::new(),
            (true, _) if says_through => String::new(),
            (true, _) => " THRU".to_string(),
            (false, Some(d)) => format!(
                " \u{21a7}{}{}",
                self.precision.figure(false, d, self.precision.near(true, self.dia)),
                match self.blend {
                    None => String::new(),
                    Some(Some(r)) => format!(" TO R{} BLEND", crate::text::number(r, 2)),
                    Some(None) => " TO BLEND".to_string(),
                }
            ),
            (false, None) => String::new(),
        };
        let mut lines = vec![format!("{size}{reach}")];
        for (bore, extra, side, step) in [(self.cbore, &self.cbore_extra, "", ThreadIn::Cbore), (self.cbore_far, &self.cbore_far_extra, " FAR SIDE", ThreadIn::CboreFar)] {
            if let Some((d, deep)) = bore {
                lines.push(match &self.thread {
                    Some(t) if self.thread_in == step && self.explicit_reach => format!("{t}{side}"),
                    Some(t) if self.thread_in == step => format!("{t} \u{21a7}{}{side}", n(deep)),
                    _ => format!("\u{2334} \u{d8}{} \u{21a7}{}{side}", self.precision.diameter(d), n(deep)),
                });
            }
            for &(d, deep) in extra {
                lines.push(format!("\u{2334} \u{d8}{} \u{21a7}{}{side}", self.precision.diameter(d), n(deep)));
            }
        }
        for g in &self.grooves {
            let end = if g.far && !self.far_side { "FAR FACE" } else { "FACE" };
            lines.push(format!("GROOVE \u{d8}{} \u{d7} {} WIDE, {} FROM {end}", self.precision.diameter(g.dia), n(g.width), n(g.deep)));
        }
        let far_sink_tag = if self.far_side { "" } else { " FAR SIDE" };
        for (sink, side) in [(self.csink, ""), (self.csink_far, far_sink_tag)] {
            if let Some((d, angle)) = sink {
                lines.push(format!("\u{2335} \u{d8}{} \u{d7} {}\u{b0}{side}", self.precision.diameter(d), crate::text::number(angle, 1)));
            }
        }
        if self.far_side {
            lines.push("FAR SIDE".into());
        }
        if let Some(tilt) = self.tilt_deg {
            lines.push(format!("AT {}\u{b0}", crate::text::number(tilt, 1)));
        }
        lines
    }

    /// The callout's lines: the count of its like, then what each is, then the bolt circle or
    /// perforation grid pattern they form.
    pub fn callout(&self) -> Vec<String> {
        let mut lines = counted(self.spec(), self.at.len(), self.walls);
        if let Some(bc) = self.bolt_circle {
            lines.push(format!("EQ SP ON \u{d8}{} BC", crate::text::number(bc.pcd, 2)));
        }
        if let Some(grid) = self.grid {
            lines.push(grid.callout_line());
            lines.extend(grid.notes());
        }
        lines
    }

    /// Whether `other` is one of this hole's like: the same part, thread and form, every size
    /// agreeing as a callout prints it or to within tracing's jitter.
    fn alike(&self, other: &Hole) -> bool {
        let same_size = |a, b| self.precision.same(a, b);
        let same_dia = |a, b| self.precision.same_diameter(a, b);
        let pair = |a: Option<(f64, f64)>, b: Option<(f64, f64)>| match (a, b) {
            (Some(a), Some(b)) => same_dia(a.0, b.0) && same_size(a.1, b.1),
            (a, b) => a.is_none() && b.is_none(),
        };
        let csink_eq = |a: Option<(f64, f64)>, b: Option<(f64, f64)>| match (a, b) {
            // The angle prints to a tenth of a degree.
            (Some(a), Some(b)) => same_dia(a.0, b.0) && crate::text::number(a.1, 1) == crate::text::number(b.1, 1),
            (a, b) => a.is_none() && b.is_none(),
        };
        let same_axis = match (self.axis, other.axis) {
            (None, None) => true,
            (Some(a), Some(b)) => dot3(a, b).abs() >= 1f64.to_radians().cos(),
            _ => false,
        };
        self.part == other.part
            && self.explicit_reach == other.explicit_reach
            && self.thread == other.thread
            && self.thread_in == other.thread_in
            && self.through == other.through
            && self.far_side == other.far_side
            && same_axis
            && self.precision.alike(true, self.dia, other.dia, self.depth.is_some_and(|d| self.precision.near(false, d)))
            && match (self.depth, other.depth) {
                (Some(a), Some(b)) => self.precision.alike(false, a, b, self.precision.near(true, self.dia)),
                (a, b) => a.is_none() && b.is_none(),
            }
            && self.blend.is_some() == other.blend.is_some()
            && same_opt(self.blend.flatten(), other.blend.flatten())
            && self.grooves.len() == other.grooves.len()
            && self.grooves.iter().zip(&other.grooves).all(|(a, b)| a.far == b.far && same_dia(a.dia, b.dia) && same_size(a.width, b.width) && same_size(a.deep, b.deep))
            && pair(self.cbore, other.cbore)
            && self.cbore_extra.len() == other.cbore_extra.len()
            && self.cbore_extra.iter().zip(&other.cbore_extra).all(|(a, b)| same_dia(a.0, b.0) && same_size(a.1, b.1))
            && pair(self.cbore_far, other.cbore_far)
            && self.cbore_far_extra.len() == other.cbore_far_extra.len()
            && self.cbore_far_extra.iter().zip(&other.cbore_far_extra).all(|(a, b)| same_dia(a.0, b.0) && same_size(a.1, b.1))
            && csink_eq(self.csink, other.csink)
            && csink_eq(self.csink_far, other.csink_far)
    }
}

/// Like holes made one: at all their places, each size their mean, so the jitter of tracing
/// averages out rather than splitting them by a rounding.
fn merge(group: Vec<&Hole>) -> Hole {
    let k = group.len() as f64;
    let mean = |f: &dyn Fn(&Hole) -> f64| group.iter().copied().map(f).sum::<f64>() / k;
    let mut hole = group[0].clone();
    hole.at = group.iter().map(|h| h.at[0]).collect();
    if hole.through
        && hole.thread.is_none()
        && let Some((positions, walls)) = aligned(hole.at.iter().copied())
    {
        hole.at = positions;
        hole.walls = walls;
    }
    hole.dia = mean(&|h| h.dia);
    // An entrance shared by only some members cannot stand for the group.
    if !group.iter().all(|h| same_opt(h.tap_entry, hole.tap_entry)) {
        hole.tap_entry = None;
    }
    hole.depth = hole.depth.map(|_| mean(&|h| h.depth.unwrap()));
    hole.blend = hole.blend.map(|r| r.map(|_| mean(&|h| h.blend.flatten().unwrap())));
    hole.cbore = hole.cbore.map(|_| (mean(&|h| h.cbore.unwrap().0), mean(&|h| h.cbore.unwrap().1)));
    hole.cbore_extra = (0..hole.cbore_extra.len()).map(|i| (mean(&|h| h.cbore_extra[i].0), mean(&|h| h.cbore_extra[i].1))).collect();
    hole.cbore_far = hole.cbore_far.map(|_| (mean(&|h| h.cbore_far.unwrap().0), mean(&|h| h.cbore_far.unwrap().1)));
    hole.cbore_far_extra = (0..hole.cbore_far_extra.len()).map(|i| (mean(&|h| h.cbore_far_extra[i].0), mean(&|h| h.cbore_far_extra[i].1))).collect();
    for i in 0..hole.grooves.len() {
        let g = |f: fn(&Groove) -> f64| mean(&|h| f(&h.grooves[i]));
        hole.grooves[i] = Groove { dia: g(|g| g.dia), width: g(|g| g.width), deep: g(|g| g.deep), far: hole.grooves[i].far };
    }
    hole.csink = hole.csink.map(|_| (mean(&|h| h.csink.unwrap().0), mean(&|h| h.csink.unwrap().1)));
    hole.csink_far = hole.csink_far.map(|_| (mean(&|h| h.csink_far.unwrap().0), mean(&|h| h.csink_far.unwrap().1)));
    hole.span = group.iter().fold(hole.span, |s, h| (s.0.min(h.span.0), s.1.max(h.span.1)));
    hole.thread_conflict = group.iter().find_map(|h| h.thread_conflict);
    hole.named_by = group.iter().flat_map(|h| h.named_by.iter().copied()).collect();
    hole.taps = group.iter().flat_map(|h| h.taps.iter().copied()).collect();
    hole
}

/// Bores cut in two by a groove round their wall made one again, and each such groove (its round) by itself. A wider room
/// between two bores in line, a chamber rather than a groove, leaves them two.
fn across_grooves(rounds: &[Round], tol: f64, joined: f64, precision: &Precision) -> (Vec<Round>, Vec<Round>) {
    let (mut rounds, mut grooves) = (rounds.to_vec(), Vec::new());
    let mut k = 0;
    while k < rounds.len() {
        let groove = rounds[k];
        let RoundKind::Hole { from, to, near: false, far: false } = groove.kind else {
            k += 1;
            continue;
        };
        let width = to - from;
        let land = |end: f64, starts: bool| {
            rounds.iter().position(|r| {
                let RoundKind::Hole { from, to, .. } = r.kind else { return false };
                let deep = groove.r - r.r;
                r.part == groove.part
                    && dist(r.c, groove.c) <= tol
                    && ((if starts { from } else { to }) - end).abs() <= joined
                    && (joined..=0.5 * r.r).contains(&deep)
                    && width <= r.r
            })
        };
        let (Some(a), Some(b)) = (land(from, false), land(to, true)) else {
            k += 1;
            continue;
        };
        if !precision.same_diameter(2.0 * rounds[a].r, 2.0 * rounds[b].r) {
            k += 1;
            continue;
        }
        let (RoundKind::Hole { from, near, .. }, RoundKind::Hole { to, far, .. }) = (rounds[a].kind, rounds[b].kind) else { unreachable!("both are lands") };
        rounds[a].kind = RoundKind::Hole { from, to, near, far };
        rounds[a].visible |= rounds[b].visible;
        grooves.push(groove);
        let (first, last) = (k.min(b), k.max(b));
        rounds.remove(last);
        rounds.remove(first);
        k = 0;
    }
    (rounds, grooves)
}

/// A view's rounds less the outsides of its round grooves (`round_grooves`), which its pockets
/// call out (`round_groove_items`): what `holes` reads in a view that calls its pockets.
pub fn hole_rounds(rounds: &[Round], ext: f64) -> Vec<Round> {
    let grooves = cavities::round_grooves(rounds, ext);
    rounds.iter().enumerate().filter(|(k, _)| !grooves.iter().any(|g| g.0 == *k)).map(|(_, r)| *r).collect()
}

/// The holes of a view's rounds, concentric ones as one, alike ones counted together and found
/// on their bolt circle where they make one. `threads` are designations for holes at points of
/// the view and depths along it: each names one hole, the nearest whose bore holds its point,
/// before like holes are counted; each hole keeps which named it (`named_by`). `tapped` are the
/// tapped holes named by the frames at their mouths (`tapped`): a bore that holds one's mouth is
/// it, a wider one opening onto its mouth its counterbore, and one found by neither is a hole of
/// its own (a thread modelled as a helix is no circle).
pub fn holes(rounds: &[Round], ext: f64, threads: &[(P, f64, String)], tapped: &[Tapped]) -> Vec<Hole> {
    group_holes(&individual_holes(rounds, ext, threads, tapped, &Precision::default()), rounds, ext)
}

/// Keep the actual span at each position until all geometric queries are done.
/// Identical bores can start on different faces of a stepped part.
pub(crate) fn individual_holes(rounds: &[Round], ext: f64, threads: &[(P, f64, String)], tapped: &[Tapped], precision: &Precision) -> Vec<Hole> {
    // Concentric to this; and joined at this depth exactly: a bore opens into its counterbore's
    // floor, where both are read from crossings polished to rounding. Two bores from opposite
    // faces with any web between them are two holes.
    let (tol, joined) = (1e-4 * ext, 1e-7 * ext);
    let (whole, grooves) = across_grooves(rounds, tol, joined, precision);
    let rounds = &whole[..];
    // The narrowest hole at each centre is the hole; wider ones it opens into at either end are
    // its counterbores, and a cone at its mouth its countersink.
    let mut order: Vec<&Round> = rounds.iter().collect();
    order.sort_by(|a, b| a.r.total_cmp(&b.r));
    let mut used = vec![false; order.len()];
    let mut each: Vec<Hole> = Vec::new();
    for i in 0..order.len() {
        let RoundKind::Hole { from, to, near, far } = order[i].kind else { continue };
        if used[i] || !(near || far) {
            continue;
        }
        used[i] = true;
        let pilot = order[i];
        let mut hole = Hole {
            precision: precision.clone(),
            at: vec![pilot.c],
            dia: 2.0 * pilot.r,
            through: near && far,
            depth: (!(near && far)).then_some(to - from),
            blend: rounds.iter().find_map(|b| match b.kind {
                RoundKind::Blend { radius, at }
                    if b.part == pilot.part && dist(b.c, pilot.c) <= tol && same_size(b.r, pilot.r) && (at - if near { to } else { from }).abs() <= tol =>
                {
                    Some(radius)
                }
                _ => None,
            }),
            far_side: !near,
            span: (from, to),
            part: pilot.part,
            ..Hole::default()
        };
        let mut near_top = from;
        let mut far_bot = to;
        let mut near_steps: Vec<(f64, f64)> = Vec::new();
        let mut far_steps: Vec<(f64, f64)> = Vec::new();
        for j in i + 1..order.len() {
            let wider = order[j];
            if used[j] || wider.part != pilot.part || wider.r <= pilot.r + joined || dist(wider.c, pilot.c) > tol {
                continue;
            }
            match wider.kind {
                RoundKind::Hole { from: f, to: t, near: true, .. } if near && (t - near_top).abs() <= joined => {
                    near_steps.push((2.0 * wider.r, t));
                    near_top = f;
                    hole.span.0 = hole.span.0.min(f);
                    used[j] = true;
                }
                RoundKind::Hole { from: f, to: t, far: true, .. } if far && (f - far_bot).abs() <= joined => {
                    far_steps.push((2.0 * wider.r, f));
                    far_bot = t;
                    hole.span.1 = hole.span.1.max(t);
                    used[j] = true;
                }
                RoundKind::Cone { hole: true, angle, at, near: true }
                    if near && hole.csink.is_none() && at <= near_top + tol && near_top - at <= (wider.r - pilot.r) / (0.5 * angle.to_radians()).tan().max(1e-3) + tol.max(0.5) =>
                {
                    hole.csink = Some((2.0 * wider.r, angle));
                    hole.span.0 = hole.span.0.min(at);
                    used[j] = true;
                }
                RoundKind::Cone { hole: true, angle, at, near: false }
                    if far
                        && hole.csink_far.is_none()
                        && at >= far_bot - tol
                        && at - far_bot <= (wider.r - pilot.r) / (0.5 * angle.to_radians()).tan().max(1e-3) + tol.max(0.5) =>
                {
                    hole.csink_far = Some((2.0 * wider.r, angle));
                    hole.span.1 = hole.span.1.max(at);
                    used[j] = true;
                }
                _ => {}
            }
        }
        // Under ASME Y14.5 / ISO 129, counterbore step depths and blind hole depths under a
        // counterbore are measured from the outer entry surface (`near_top` / `far_bot`).
        let mut near_iter = near_steps.into_iter().map(|(d, step_to)| (d, step_to - near_top));
        hole.cbore = near_iter.next();
        hole.cbore_extra = near_iter.collect();
        let mut far_iter = far_steps.into_iter().map(|(d, step_from)| (d, far_bot - step_from));
        hole.cbore_far = far_iter.next();
        hole.cbore_far_extra = far_iter.collect();
        if !hole.through {
            hole.depth = Some(far_bot - near_top);
        }
        for g in grooves.iter().filter(|g| g.part == hole.part && dist(g.c, pilot.c) <= tol) {
            let RoundKind::Hole { from, to, .. } = g.kind else { continue };
            if from < near_top || to > far_bot {
                continue;
            }
            let (near_in, far_in) = (from - near_top, far_bot - to);
            let from_far = far && (!near || far_in < near_in);
            hole.grooves.push(Groove { dia: 2.0 * g.r, width: to - from, deep: if from_far { far_in } else { near_in }, far: from_far });
        }
        hole.grooves.sort_by(|a, b| a.far.cmp(&b.far).then(a.deep.total_cmp(&b.deep)));
        each.push(hole);
    }
    for (k, (p, t, thread)) in threads.iter().enumerate() {
        // Fixed 1e-6 mm tolerance independent of model extent so points outside a bore never match.
        let thread_tol = 1e-6;
        // The bore of `h` that holds the point: a step at either end over the step's depth (the
        // hole's own bore does not reach there), else the hole's own over the rest of its span.
        let holds = |h: &Hole| -> Option<ThreadIn> {
            let (r, tt) = (dist(*p, h.at[0]), thread_tol);
            if *t < h.span.0 - tt || *t > h.span.1 + tt {
                return None;
            }
            // A point at the mouth (on the face) names the hole, as it always has.
            if let Some((d, deep)) = h.cbore
                && *t > h.span.0 + tt
                && *t < h.span.0 + deep - tt
            {
                return (r <= 0.5 * d + tt).then_some(ThreadIn::Cbore);
            }
            if let Some((d, deep)) = h.cbore_far
                && *t < h.span.1 - tt
                && *t > h.span.1 - deep + tt
            {
                return (r <= 0.5 * d + tt).then_some(ThreadIn::CboreFar);
            }
            (r <= 0.5 * h.dia + tt).then_some(ThreadIn::Bore)
        };
        if let Some((h, within)) = each.iter_mut().filter_map(|h| holds(h).map(|b| (h, b))).min_by(|a, b| dist(*p, a.0.at[0]).total_cmp(&dist(*p, b.0.at[0]))) {
            // The callout has room for one threaded step. Never let a
            // second point silently turn the first step back into a plain bore.
            if h.thread.as_ref().is_some_and(|prior| prior != thread || h.thread_in != within) {
                h.thread_conflict = Some(k);
                continue;
            }
            h.explicit_reach = thread.contains('↧');
            h.thread = Some(thread.clone());
            h.thread_in = within;
            h.named_by.push(k);
        }
    }
    for Tapped { hole, mouth, inward } in tapped {
        let p = hole.at[0];
        let into = mouth + inward * tol;
        if let Some(h) = each.iter_mut().find(|h| dist(p, h.at[0]) <= 0.5 * h.dia + tol && h.span.0 < into && into < h.span.1) {
            // The frame names the step just inside the mouth. A tap in a
            // wide seat must never be transferred to its narrower pilot.
            let step = if h.cbore.is_some_and(|(_, d)| into < h.span.0 + d) {
                ThreadIn::Cbore
            } else if h.cbore_far.is_some_and(|(_, d)| into > h.span.1 - d) {
                ThreadIn::CboreFar
            } else {
                ThreadIn::Bore
            };
            if h.thread.is_some() && (h.thread_in != step || (!h.taps.is_empty() && h.far_side != hole.far_side)) {
                // One callout cannot represent two threaded steps or two
                // separate taps entering from opposite ends. Leave the
                // second designation unmatched so the caller gets a refusal.
                continue;
            }
            h.thread_in = step;
            if step == ThreadIn::Bore && hole.explicit_reach {
                h.far_side = hole.far_side;
            }
            h.thread = h.thread.take().or(hole.thread.clone());
            h.explicit_reach |= hole.explicit_reach;
            h.taps.extend(&hole.taps);
            continue;
        }
        let mut hole = hole.clone();
        hole.precision = precision.clone();
        // A counterbore it opens into: in front of its mouth (on the viewer's side where it runs
        // away from them), and wider.
        let opens = |h: &Hole| dist(p, h.at[0]) <= tol && h.dia > hole.dia && (if *inward > 0.0 { h.span.1 } else { h.span.0 } - mouth).abs() <= tol;
        if let Some(k) = each.iter().position(opens) {
            let bore = each.remove(k);
            let size = (bore.dia, bore.span.1 - bore.span.0);
            if *inward > 0.0 {
                hole.cbore = Some(size)
            } else {
                hole.cbore_far = Some(size)
            }
            hole.csink = bore.csink;
            hole.csink_far = bore.csink_far;
            hole.span = (hole.span.0.min(bore.span.0), hole.span.1.max(bore.span.1));
        } else if *inward > 0.0 {
            // A helix has no cylindrical pilot to join to its entry chamfer.
            // Land on the rim at the tap frame without specifying a countersink.
            hole.tap_entry = rounds.iter().find_map(|r| match r.kind {
                RoundKind::Cone { hole: true, near: true, at, .. }
                    if r.visible && r.part == hole.part && dist(r.c, p) <= joined && (at - mouth).abs() <= joined && 2.0 * r.r > hole.dia =>
                {
                    Some(2.0 * r.r)
                }
                _ => None,
            });
        }
        each.push(hole);
    }
    each
}

pub(crate) fn group_holes(each: &[Hole], rounds: &[Round], ext: f64) -> Vec<Hole> {
    let tol = 1e-4 * ext;
    // Combine like coaxial through cuts at one station before comparing stations.
    // A near-only hole, a far-only hole and a pair are three different instructions.
    let merged_holes = grouped(each, |a, b| a.alike(b)).into_iter().flat_map(|group| {
        if group.iter().all(|h| h.wall.is_none() && h.axis.is_none()) {
            return vec![merge(group)];
        }
        let mut stations = if group[0].through && group[0].thread.is_none() { grouped(group, |a, b| a.at == b.at) } else { group.into_iter().map(|h| vec![h]).collect() };
        for station in &mut stations {
            station.sort_by(|a, b| a.span.0.total_cmp(&b.span.0));
        }
        grouped(stations, |a, b| {
            // An inclined mouth moves on paper with its absolute depth. Matching
            // intervals relative to two different local faces cannot share a span.
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| x.wall == y.wall && (x.axis.is_none() || ((x.span.0 - y.span.0).abs() <= 1e-7 * ext && (x.span.1 - y.span.1).abs() <= 1e-7 * ext)))
        })
        .into_iter()
        .map(|same| {
            let spans = same[0].iter().filter_map(|h| h.wall.as_deref()).collect::<Vec<_>>();
            let spans = if spans.contains(&Hole::HOLD) { Hole::HOLD.into() } else { spans.join(" + ") };
            let mut h = merge(same.into_iter().flatten().collect());
            h.wall = (!spans.is_empty()).then_some(spans);
            h
        })
        .collect()
    });
    let mut found: Vec<Hole> = Vec::new();
    for mut hole in merged_holes {
        // A central cutout can make four vents look like a bolt circle. Claim certified
        // grilles first, then check the remaining holes for actual bolt patterns.
        if hole.axis.is_none() {
            let (grids, remaining) = partition_grids(&hole.at, hole.dia);
            if !grids.is_empty() {
                for (members, grid) in grids {
                    let mut sub = hole.clone();
                    sub.at = members.into_iter().map(|i| hole.at[i]).collect();
                    sub.grid = Some(grid);
                    found.push(sub);
                }
                if remaining.is_empty() {
                    continue;
                }
                hole.at = remaining.into_iter().map(|i| hole.at[i]).collect();
            }
        }
        let centres: Vec<P> = rounds.iter().filter(|r| r.part == hole.part && !hole.at.iter().any(|p| dist(*p, r.c) <= tol)).map(|r| r.c).collect();
        let (circles, leftover) = partition_bolt_circles(&hole.at, hole.dia, &centres, ext);
        for (members, bc) in circles {
            let mut sub = hole.clone();
            sub.at = members.into_iter().map(|idx| hole.at[idx]).collect();
            sub.bolt_circle = Some(bc);
            found.push(sub);
        }
        if !leftover.is_empty() {
            hole.at = leftover.into_iter().map(|i| hole.at[i]).collect();
            found.push(hole);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concentric_rounds_make_one_callout_and_like_holes_are_counted() {
        let round = |c: P, r: f64, kind: RoundKind| Round { c, r, visible: true, part: 0, kind };
        let thru = |c: P| round(c, 2.75, RoundKind::Hole { from: 0.0, to: 10.0, near: true, far: true });
        let rounds = [
            thru([35.0, 20.0]),
            thru([-35.0, 20.0]),
            thru([35.0, -20.0]),
            thru([-35.0, -20.0]),
            // A bore under a counterbore.
            round([0.0, 0.0], 5.0, RoundKind::Hole { from: 6.0, to: 30.0, near: true, far: true }),
            round([0.0, 0.0], 8.0, RoundKind::Hole { from: 0.0, to: 6.0, near: true, far: false }),
            // A countersunk hole.
            round([0.0, -22.0], 2.25, RoundKind::Hole { from: 2.25, to: 10.0, near: true, far: true }),
            round([0.0, -22.0], 4.5, RoundKind::Cone { hole: true, angle: 90.0, at: 0.0, near: true }),
            // A blind hole, and a boss that is no hole.
            round([-28.0, 0.0], 3.0, RoundKind::Hole { from: 0.0, to: 5.0, near: true, far: false }),
            round([0.0, 0.0], 14.0, RoundKind::Boss { from: -20.0, to: 0.0 }),
        ];
        let holes = holes(&rounds, 100.0, &[], &[]);
        let lines: Vec<Vec<String>> = holes.iter().map(Hole::callout).collect();
        assert_eq!(
            lines,
            [
                vec!["\u{d8}4.5 THRU".to_string(), "\u{2335} \u{d8}9 \u{d7} 90\u{b0}".to_string()],
                vec!["4\u{d7} \u{d8}5.5 THRU".to_string()],
                vec!["\u{d8}6 \u{21a7}5".to_string()],
                vec!["\u{d8}10 THRU".to_string(), "\u{2334} \u{d8}16 \u{21a7}6".to_string()],
            ]
        );
    }

    #[test]
    fn like_holes_are_those_that_print_alike_and_a_thread_names_one_bore() {
        let bore = |c: P, r: f64, from: f64, to: f64| Round { c, r, visible: true, part: 0, kind: RoundKind::Hole { from, to, near: true, far: true } };
        // 6.00 and 6.03 print differently, however large the model: two callouts.
        let near = [bore([0.0, 0.0], 3.0, 0.0, 5.0), bore([20.0, 0.0], 3.015, 0.0, 5.0)];
        let lines: Vec<Vec<String>> = holes(&near, 1000.0, &[], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["\u{d8}6 THRU".to_string()], vec!["\u{d8}6.03 THRU".to_string()]]);
        // Two identical bores, one of them tapped: the thread names that one alone.
        let twins = [bore([0.0, 0.0], 3.0, 0.0, 5.0), bore([20.0, 0.0], 3.0, 0.0, 5.0)];
        let lines: Vec<Vec<String>> = holes(&twins, 100.0, &[([20.0, 0.0], 2.0, "M6\u{d7}1".into())], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["\u{d8}6 THRU".to_string()], vec!["M6\u{d7}1 THRU".to_string()]]);
        // Two bores 6.08 mm apart in a metre-wide model: a point in one names that one alone.
        let close = [bore([0.0, 0.0], 3.0, 0.0, 5.0), bore([6.08, 0.0], 3.0, 0.0, 5.0)];
        let lines: Vec<Vec<String>> = holes(&close, 1000.0, &[([3.0, 0.0], 2.0, "M6\u{d7}1".into())], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["M6\u{d7}1 THRU".to_string()], vec!["\u{d8}6 THRU".to_string()]]);
        // A thread at a depth the bore does not reach names nothing.
        let lines: Vec<Vec<String>> = holes(&twins, 100.0, &[([20.0, 0.0], 9.0, "M6\u{d7}1".into())], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["2\u{d7} \u{d8}6 THRU".to_string()]]);
    }

    #[test]
    fn holes_that_differ_by_tracing_s_jitter_are_one_callout_at_their_mean() {
        let bore = |c: P, dia: f64| Round { c, r: 0.5 * dia, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 5.0, near: true, far: true } };
        // 2.7049 and 2.7051 print 2.7 and 2.71 alone: they are one hole of their mean.
        let found = holes(&[bore([0.0, 0.0], 2.7049), bore([20.0, 0.0], 2.7051)], 100.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert!((found[0].dia - 2.705).abs() < 1e-12, "{}", found[0].dia);
        assert_eq!(found[0].callout(), [format!("2\u{d7} \u{d8}{} THRU", crate::text::number(2.705, 2))]);
        // 0.03 apart is a real step, not jitter.
        let lines: Vec<Vec<String>> = holes(&[bore([0.0, 0.0], 6.0), bore([20.0, 0.0], 6.03)], 100.0, &[], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["\u{d8}6 THRU".to_string()], vec!["\u{d8}6.03 THRU".to_string()]]);
        // Counterbores jitter too: two alike with depths 0.001 apart across a rounding are one.
        let cbored = |c: P, deep: f64| {
            [
                Round { c, r: 3.0, visible: true, part: 0, kind: RoundKind::Hole { from: deep, to: 10.0, near: true, far: true } },
                Round { c, r: 5.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: deep, near: true, far: false } },
            ]
        };
        let rounds: Vec<Round> = cbored([0.0, 0.0], 2.0049).into_iter().chain(cbored([30.0, 0.0], 2.0051)).collect();
        let found = holes(&rounds, 100.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert!((found[0].cbore.unwrap().1 - 2.005).abs() < 1e-12);
    }

    #[test]
    fn a_thread_that_says_thru_is_not_told_so_twice() {
        let bore = Round { c: [0.0, 0.0], r: 1.4, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 5.0, near: true, far: true } };
        let called = |thread: &str| holes(&[bore], 40.0, &[([0.0, 0.0], 2.0, thread.into())], &[])[0].callout();
        assert_eq!(called("#6-32 UNC-2B THRU"), ["#6-32 UNC-2B THRU"]);
        assert_eq!(called("M3\u{d7}0.5 - 6H THROUGH"), ["M3\u{d7}0.5 - 6H THROUGH"]);
        assert_eq!(called("#6-32 UNC-2B"), ["#6-32 UNC-2B THRU"]);
        // A word that merely starts so is no such word.
        assert_eq!(called("M3 THRUST"), ["M3 THRUST THRU"]);
    }

    #[test]
    fn a_thread_named_in_a_step_is_cut_there_and_as_deep_as_it() {
        // A Ø9.5 port through 26 under a Ø11.8 tap-drill seat 7.5 deep: named in the seat, the
        // thread is the seat's; named under it, the port's, and that runs through.
        let port = |r: f64, from: f64, to: f64, near: bool, far: bool| Round { c: [0.0, 0.0], r, visible: true, part: 0, kind: RoundKind::Hole { from, to, near, far } };
        let seated = [port(4.75, 7.5, 26.0, true, true), port(5.9, 0.0, 7.5, true, false)];
        let called = |rounds: &[Round], at: P, t: f64| holes(rounds, 80.0, &[(at, t, "G1/4-19 BSPP".into())], &[]).iter().map(Hole::callout).collect::<Vec<_>>();
        assert_eq!(called(&seated, [0.0, 0.0], 4.0), [["\u{d8}9.5 THRU", "G1/4-19 BSPP \u{21a7}7.5"]]);
        assert_eq!(called(&seated, [5.5, 0.0], 4.0), [["\u{d8}9.5 THRU", "G1/4-19 BSPP \u{21a7}7.5"]]);
        assert_eq!(called(&seated, [0.0, 0.0], 12.0), [["G1/4-19 BSPP THRU", "\u{2334} \u{d8}11.8 \u{21a7}7.5"]]);
        // Named at its mouth, on the face, the hole is named as it always was.
        assert_eq!(called(&seated, [0.0, 0.0], 0.0), [["G1/4-19 BSPP THRU", "\u{2334} \u{d8}11.8 \u{21a7}7.5"]]);
        // Beside the port under the seat is in neither.
        assert_eq!(called(&seated, [5.5, 0.0], 12.0), [["\u{d8}9.5 THRU", "\u{2334} \u{d8}11.8 \u{21a7}7.5"]]);
        // Seated from underneath.
        let far = [port(4.75, 0.0, 18.5, true, true), port(5.9, 18.5, 26.0, false, true)];
        assert_eq!(called(&far, [0.0, 0.0], 22.0), [["\u{d8}9.5 THRU", "G1/4-19 BSPP \u{21a7}7.5 FAR SIDE"]]);
    }

    #[test]
    fn a_groove_s_outside_round_a_spigot_is_no_hole() {
        let round = |r: f64, kind: RoundKind| Round { c: [10.0, 0.0], r, visible: true, part: 0, kind };
        let outside = round(15.0, RoundKind::Hole { from: 0.0, to: 2.0, near: true, far: false });
        // The spigot stands to the face: a groove, 3 wide.
        let rounds = [outside, round(12.0, RoundKind::Boss { from: 0.0, to: 2.0 })];
        assert!(holes(&hole_rounds(&rounds, 80.0), 80.0, &[], &[]).is_empty());
        let grooves = group_pockets(&round_groove_items(&rounds, 80.0));
        assert_eq!(grooves.iter().map(Pocket::callout).collect::<Vec<_>>(), [["3 WIDE GROOVE \u{21a7}2", "\u{d8}30 OUTSIDE"]]);
        // A boss short of the face stands in a counterbore-like recess: a hole, no groove.
        let rounds = [outside, round(12.0, RoundKind::Boss { from: 1.0, to: 2.0 })];
        assert!(round_groove_items(&rounds, 80.0).is_empty());
        assert_eq!(holes(&hole_rounds(&rounds, 80.0), 80.0, &[], &[]).iter().map(Hole::callout).collect::<Vec<_>>(), [["\u{d8}30 \u{21a7}2"]]);
        // A recess stepped deeper round a flush spigot (Ø30 1 deep over Ø24 3 deep, round Ø16):
        // no groove.
        let rounds = [
            round(15.0, RoundKind::Hole { from: 0.0, to: 1.0, near: true, far: false }),
            round(12.0, RoundKind::Hole { from: 1.0, to: 3.0, near: true, far: false }),
            round(8.0, RoundKind::Boss { from: 0.0, to: 3.0 }),
        ];
        assert!(round_groove_items(&rounds, 80.0).is_empty());
    }

    #[test]
    fn a_counterbore_on_the_far_side_belongs_to_its_through_hole() {
        // A 6 mm bore through a 10 mm plate, counterbored 10 mm x 2 deep from underneath.
        let rounds = [
            Round { c: [0.0, 0.0], r: 3.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 8.0, near: true, far: true } },
            Round { c: [0.0, 0.0], r: 5.0, visible: false, part: 0, kind: RoundKind::Hole { from: 8.0, to: 10.0, near: false, far: true } },
        ];
        let found = holes(&rounds, 40.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].callout(), ["\u{d8}6 THRU", "\u{2334} \u{d8}10 \u{21a7}2 FAR SIDE"]);
        assert_eq!(found[0].span, (0.0, 10.0));
        // Counterbored at both ends: both recesses are the one hole's.
        let both = [
            Round { c: [0.0, 0.0], r: 3.0, visible: true, part: 0, kind: RoundKind::Hole { from: 2.0, to: 8.0, near: true, far: true } },
            Round { c: [0.0, 0.0], r: 5.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 2.0, near: true, far: false } },
            Round { c: [0.0, 0.0], r: 5.0, visible: true, part: 0, kind: RoundKind::Hole { from: 8.0, to: 10.0, near: false, far: true } },
        ];
        let found = holes(&both, 40.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].callout(), ["\u{d8}6 THRU", "\u{2334} \u{d8}10 \u{21a7}2", "\u{2334} \u{d8}10 \u{21a7}2 FAR SIDE"]);
    }

    #[test]
    fn a_countersink_on_the_far_side_belongs_to_its_through_hole() {
        // A 4.5 mm bore through a 10 mm plate, countersunk 9 mm x 90 deg from underneath.
        let rounds = [
            Round { c: [0.0, 0.0], r: 2.25, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 7.75, near: true, far: true } },
            Round { c: [0.0, 0.0], r: 4.5, visible: false, part: 0, kind: RoundKind::Cone { hole: true, angle: 90.0, at: 10.0, near: false } },
        ];
        let found = holes(&rounds, 40.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].callout(), ["\u{d8}4.5 THRU", "\u{2335} \u{d8}9 \u{d7} 90\u{b0} FAR SIDE"]);
        assert_eq!(found[0].span, (0.0, 10.0));
        // Countersunk on both ends: both cones belong to the one through hole.
        let both = [
            Round { c: [0.0, 0.0], r: 2.25, visible: true, part: 0, kind: RoundKind::Hole { from: 2.25, to: 7.75, near: true, far: true } },
            Round { c: [0.0, 0.0], r: 4.5, visible: true, part: 0, kind: RoundKind::Cone { hole: true, angle: 90.0, at: 0.0, near: true } },
            Round { c: [0.0, 0.0], r: 4.5, visible: false, part: 0, kind: RoundKind::Cone { hole: true, angle: 90.0, at: 10.0, near: false } },
        ];
        let found = holes(&both, 40.0, &[], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].callout(), ["\u{d8}4.5 THRU", "\u{2335} \u{d8}9 \u{d7} 90\u{b0}", "\u{2335} \u{d8}9 \u{d7} 90\u{b0} FAR SIDE"]);
    }

    #[test]
    fn a_wall_that_runs_out_through_a_round_is_called_to_it() {
        // Two bores 20.83 deep to an R6.35 blend, and one as deep to a sharp floor.
        let bore = |x: f64, kind: RoundKind| Round { c: [x, 0.0], r: 20.0, visible: true, part: 0, kind };
        let wall = RoundKind::Hole { from: 0.0, to: 20.828, near: true, far: false };
        let blend = RoundKind::Blend { radius: Some(6.35), at: 20.828 };
        let rounds = [bore(0.0, wall), bore(0.0, blend), bore(60.0, wall), bore(60.0, blend), bore(120.0, wall)];
        let lines: Vec<Vec<String>> = holes(&rounds, 200.0, &[], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["2\u{d7} \u{d8}40 \u{21a7}20.83 TO R6.35 BLEND".to_string()], vec!["\u{d8}40 \u{21a7}20.83".to_string()]]);
    }

    #[test]
    fn bores_from_opposite_faces_with_a_web_between_are_two_holes() {
        // A 6 mm bore 4.997 deep from above, a 10 mm one from below: 0.006 mm of solid between.
        let rounds = [
            Round { c: [0.0, 0.0], r: 3.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 4.997, near: true, far: false } },
            Round { c: [0.0, 0.0], r: 5.0, visible: false, part: 0, kind: RoundKind::Hole { from: 5.003, to: 10.0, near: false, far: true } },
        ];
        let lines: Vec<Vec<String>> = holes(&rounds, 40.0, &[], &[]).iter().map(Hole::callout).collect();
        assert_eq!(lines, [vec!["\u{d8}6 \u{21a7}5".to_string()], vec!["\u{d8}10 \u{21a7}5".to_string(), "FAR SIDE".to_string()]]);
    }
}
