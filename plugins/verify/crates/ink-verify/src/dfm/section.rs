//! What a lathe reaches, asked once. A lathe's tools live in one half plane: so does the part, as
//! its section about the spindle, and "can this be turned" is whether every bit of void in that
//! section is touched by some tool that gets there without any of it standing in the metal.
//!
//! The section is a row of spans along the spindle for each radius. Along the spindle it is exact;
//! across it a row is `h` high, a hundredth of a millimetre up to Ø20, a two-thousandth of the
//! diameter past that and never over 0.05: about a grooving insert's own width tolerance (0.02 to
//! 0.025 mm). A tool up to `h` too thick for a bore or a face groove is let in, no more.
//!
//! What is not round (a flat, a cross hole) is metal here: void is what is void all the way round.
//! What is left after turning is the second operation's to answer for.

use super::geom::{PartField, Sample, axpy, dot};
use super::turn::Spindle;
use ink_core::V3;
use rayon::prelude::*;

pub(super) type Span = (f64, f64);
/// Spans along the spindle, sorted and apart, for each radius outward.
type Rows = Vec<Vec<Span>>;

const FAR: f64 = 1e9;
/// Play given to a tool each side, so one fits a gap of its own width.
const PLAY: f64 = 1e-3;
/// How far tools stand clear of the part's ends before they start.
const CLEAR: f64 = 1.0;
/// Void left over is told of when it is this large (mm²) and this long or deep: less is a corner's or
/// the grid's.
const LEFT_AREA: f64 = 0.02;
const LEFT_LONG: f64 = 0.2;
/// A bore this long at one radius is a drill's.
const STRAIGHT: f64 = 0.5;

/// Part of a tool, in mm from its cutting corner: `z` into the work along the spindle, `x` out from it.
#[derive(Clone, Debug)]
pub(super) enum Shape {
    Block {
        z: Span,
        x: Span,
    },
    /// Outward from the corner, between two slopes of `z` over `x`: a pointed insert.
    Wedge {
        z: Span,
    },
    /// Back out along the spindle, and this much to each side for each mm of that: the same insert,
    /// pointed into an end.
    Spike {
        side: f64,
    },
}

/// One real tool, right-handed; its mirror image is always tried too.
#[derive(Clone, Debug)]
pub(super) struct Tool {
    pub name: String,
    /// It comes in from the side; otherwise from the end, along the spindle.
    pub side: bool,
    /// Its corner is the outermost of it: an inside tool.
    pub outward: bool,
    /// What cuts, and whether all of it does: else its corner alone, as an insert that is fed along.
    pub edge: Shape,
    pub wide: bool,
    /// What carries the edge, as long as the tool reaches.
    pub bar: Option<Shape>,
    /// What carries that: nothing gets past it.
    pub holder: Shape,
    /// The least radius its corner works at.
    pub inner: f64,
}

/// A drill on the axis: how much further its tip is than its rim, over its radius; how many
/// diameters deep it goes; and its diameters.
pub(super) struct Drill {
    pub point: f64,
    pub depth: f64,
    pub size: Span,
}

/// Void no tool touches.
pub(super) struct Left {
    /// In the middle of it: height and radius.
    pub at: (f64, f64),
    pub z: Span,
    pub r: Span,
    pub area: f64,
    rows: Rows,
}

/// What is left once every tool has been: void none touches, void only a hard one does, and a flat
/// floor that comes out as a drill's cone.
#[derive(Default)]
pub(super) struct Reached {
    pub left: Vec<Left>,
    pub hard: Vec<(Left, String)>,
    pub floor: Option<Left>,
}

pub(super) struct Section {
    pub h: f64,
    pub z: Span,
    metal: Rows,
    /// The part's share of its own round envelope: what is missing is milled away.
    pub share: f64,
}

fn tidy(mut v: Vec<Span>) -> Vec<Span> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.dedup_by(|b, a| {
        let joined = b.0 <= a.1;
        if joined {
            a.1 = a.1.max(b.1);
        }
        joined
    });
    v
}

fn unite(a: &[Span], b: &[Span]) -> Vec<Span> {
    match (a, b) {
        ([], v) | (v, []) => v.to_vec(),
        _ => tidy([a, b].concat()),
    }
}

/// Each span grown to `(from + lo, to + hi)`.
fn grow(v: &[Span], lo: f64, hi: f64) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::with_capacity(v.len());
    for s in v.iter().map(|s| (s.0 + lo, s.1 + hi)).filter(|s| s.1 > s.0) {
        match out.last_mut() {
            Some(l) if s.0 <= l.1 => l.1 = l.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// What of `within` the spans leave.
fn gaps(v: &[Span], within: Span) -> Vec<Span> {
    let mut out = Vec::with_capacity(v.len() + 1);
    let mut from = within.0;
    for s in v {
        if s.0 > from {
            out.push((from, s.0.min(within.1)));
        }
        from = from.max(s.1);
        if from >= within.1 {
            return out;
        }
    }
    out.push((from, within.1));
    out
}

fn common(a: &[Span], b: &[Span]) -> Vec<Span> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let s = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if s.1 > s.0 {
            out.push(s);
        }
        if a[i].1 < b[j].1 { i += 1 } else { j += 1 }
    }
    out
}

fn flip(rows: &Rows) -> Rows {
    rows.iter().map(|r| r.iter().rev().map(|s| (-s.1, -s.0)).collect()).collect()
}

/// Where a tool's corner may not be, for each row: where some of `shape` would stand in `rows`.
/// The corner is at a row's lower edge, or, on an inside tool, its upper.
fn blocked(rows: &[Vec<Span>], shape: &Shape, h: f64, outward: bool) -> Rows {
    let n = rows.len() as i64;
    match *shape {
        Shape::Wedge { z } => {
            let mut out: Rows = vec![Vec::new(); rows.len()];
            for i in (0..rows.len()).rev() {
                let above = out.get(i + 1).map_or_else(Vec::new, |v| grow(v, -z.1 * h, -z.0 * h));
                out[i] = unite(&rows[i], &above);
            }
            out
        }
        Shape::Spike { side } => {
            let step = h / side;
            let mut first: Vec<f64> = rows.iter().map(|r| r.first().map_or(FAR, |s| s.0)).collect();
            for i in 1..first.len() {
                first[i] = first[i].min(first[i - 1] + step);
            }
            for i in (1..first.len()).rev() {
                first[i - 1] = first[i - 1].min(first[i] + step);
            }
            first.into_iter().map(|z| vec![(z, FAR)]).collect()
        }
        Shape::Block { z, x } => {
            let edge = i64::from(outward);
            let k0 = ((x.0 / h - 1e-6).ceil().clamp(-FAR, FAR) as i64 + edge).max(-n);
            let k1 = ((x.1 / h + 1e-6).floor().clamp(-FAR, FAR) as i64 - 1 + edge).min(n).max(k0);
            window(&rows.iter().map(|r| grow(r, -z.1 + PLAY, -z.0 - PLAY)).collect(), k0, k1)
        }
    }
}

/// Row `i` of the result is rows `i + k0` to `i + k1` together; past the ends there is nothing.
fn window(rows: &Rows, k0: i64, k1: i64) -> Rows {
    let pad = (-k0).max(0);
    let level = (k1 - k0 + 1).ilog2();
    let mut wide: Rows = vec![Vec::new(); pad as usize].into_iter().chain(rows.iter().cloned()).collect();
    for step in (0..level).map(|j| 1usize << j) {
        wide = (0..wide.len()).map(|i| wide.get(i + step).map_or_else(|| wide[i].clone(), |b| unite(&wide[i], b))).collect();
    }
    let at = |i: i64| wide.get((i + pad) as usize).map_or(&[][..], Vec::as_slice);
    (0..rows.len() as i64).map(|i| unite(at(i + k0), at(i + k1 + 1 - (1 << level)))).collect()
}

/// The free runs a tool gets to from a start, moving along a row or to the next.
fn flood(free: &Rows, start: impl Fn(usize, &Span) -> bool) -> Rows {
    let mut seen: Vec<Vec<bool>> = free.iter().map(|r| vec![false; r.len()]).collect();
    let mut todo: Vec<(usize, usize)> = Vec::new();
    for (i, r) in free.iter().enumerate() {
        for (k, s) in r.iter().enumerate().filter(|(_, s)| start(i, s)) {
            seen[i][k] = s.1 > s.0;
            todo.push((i, k));
        }
    }
    while let Some((i, k)) = todo.pop() {
        let s = free[i][k];
        for j in [i.wrapping_sub(1), i + 1].into_iter().filter(|&j| j < free.len()) {
            let first = free[j].partition_point(|t| t.1 <= s.0);
            for (l, _) in free[j].iter().enumerate().skip(first).take_while(|(_, t)| t.0 < s.1) {
                if !std::mem::replace(&mut seen[j][l], true) {
                    todo.push((j, l));
                }
            }
        }
    }
    free.iter().zip(seen).map(|(r, s)| r.iter().zip(s).filter(|(_, s)| *s).map(|(r, _)| *r).collect()).collect()
}

impl Section {
    pub fn cut(field: &PartField, sp: &Spindle, samples: &[Sample]) -> Self {
        const RAYS: usize = 24;
        let polar: Vec<(f64, f64, V3)> = samples.iter().map(|s| sp.polar(s.p)).collect();
        let radius = polar.iter().map(|p| p.0).fold(0.0, f64::max);
        let z = polar.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let h = (radius / 1000.0).clamp(0.01, 0.05);
        let (u, v) = super::geom::basis(sp.a);
        let from = z.0 - 0.1;
        let rows: Vec<(Vec<Span>, f64, f64)> = (0..(radius / h + 0.5) as usize)
            .into_par_iter()
            .map_init(Vec::new, |slots, i| {
                let r = (i as f64 + 0.5) * h;
                let each: Vec<Span> = (0..RAYS)
                    .flat_map(|k| {
                        let (s, c) = (std::f64::consts::TAU * k as f64 / RAYS as f64).sin_cos();
                        let o = axpy(axpy(sp.at(from), r * c, u), r * s, v);
                        field.metal(o, sp.a, z.1 - z.0 + 0.2, 0.05, slots)
                    })
                    .map(|s| (s.0 + from, s.1 + from))
                    .collect();
                let sum = |v: &[Span]| v.iter().map(|s| s.1 - s.0).sum::<f64>() * r;
                let part = sum(&each) / RAYS as f64;
                let all = tidy(each);
                let whole = sum(&all);
                (all, part, whole)
            })
            .collect();
        let (part, whole) = rows.iter().fold((0.0, 0.0), |a, r| (a.0 + r.1, a.1 + r.2));
        let mut metal: Rows = rows.into_iter().map(|r| r.0).collect();
        // Metal between two rays (a thin spoke, a pin) is found from the points on its own surface.
        let near: Vec<(usize, Vec<Span>)> = samples
            .par_iter()
            .filter(|s| !s.crease)
            .map_init(Vec::new, |slots, s| {
                let q = axpy(s.p, -0.03, s.n);
                let (r, at, _) = sp.polar(q);
                let i = (r / h) as usize;
                let row = metal.get(i)?;
                if !(field.f(q) < 0.0) || row.iter().any(|m| m.0 <= at && at <= m.1) {
                    return None;
                }
                let spans = field.metal(axpy(q, -0.5, sp.a), sp.a, 1.0, 0.05, slots);
                Some((i, spans.into_iter().map(|s| (s.0 + at - 0.5, s.1 + at - 0.5)).collect()))
            })
            .flatten()
            .collect();
        for (i, spans) in near {
            metal[i] = unite(&metal[i], &spans);
        }
        metal.push(Vec::new());
        Self { h, z, metal, share: part / whole.max(1e-9) }
    }

    /// Is it void all the way round at this height and radius?
    pub fn void(&self, z: f64, r: f64) -> bool {
        self.metal.get((r / self.h) as usize).is_none_or(|row| row.iter().all(|s| z <= s.0 || s.1 <= z))
    }

    /// The outside radius at this height.
    pub fn outside(&self, z: f64) -> f64 {
        self.metal.iter().rposition(|row| row.iter().any(|s| s.0 <= z && z <= s.1)).map_or(0.0, |i| (i + 1) as f64 * self.h)
    }

    /// The turned surface at `s`: void all round it, and itself round some way each side.
    pub fn turned(&self, field: &PartField, sp: &Spindle, s: &Sample, milled: &[&Left]) -> bool {
        // In the very corner of two faces there is no telling: the faces either side say.
        let off: Vec<V3> =
            [(1.5, 0.5), (0.3, 0.29)].iter().map(|(k, clear)| (axpy(s.p, k * self.h, s.n), clear * self.h)).filter(|&(q, clear)| field.f(q) > clear).map(|q| q.0).collect();
        let round = off.iter().any(|&q| {
            let (r, z, _) = sp.polar(q);
            // A slow taper crosses a row some way along: the next one in or out may tell.
            [r, r - 0.5 * self.h, r + 0.5 * self.h].iter().any(|&r| self.void(z, r))
                && !milled.iter().any(|l| l.r.0 - 2.0 * self.h <= r && r <= l.r.1 + 2.0 * self.h && l.z.0 - 0.1 <= z && z <= l.z.1 + 0.1)
        });
        // A face square to the axis is faced off, whatever its outline.
        off.is_empty() || (round && (dot(s.n, sp.a).abs() > 1.0 - 1e-6 || sp.round(field, s)))
    }

    /// All the void inside the bar the part is cut from.
    fn void_rows(&self) -> Rows {
        self.metal[..self.metal.len() - 1].iter().map(|r| gaps(r, self.z)).collect()
    }

    /// What `tool` cuts, by the parts of it that are there to get in the way.
    fn cuts(&self, tool: &Tool, mirrored: bool, parts: &[&Shape]) -> Rows {
        let metal = if mirrored { flip(&self.metal) } else { self.metal.clone() };
        let span = if mirrored { (-self.z.1, -self.z.0) } else { self.z };
        let bed = (span.0 - CLEAR, span.1 + CLEAR);
        let n = metal.len();
        // A tool from the end passes the axis: the section goes on, mirrored, on its other side.
        let below = if tool.side { 0 } else { n };
        let rows: Rows = metal[..below].iter().rev().chain(&metal).cloned().collect();
        let mut stops: Rows = vec![Vec::new(); rows.len()];
        for shape in parts {
            for (s, b) in stops.iter_mut().zip(blocked(&rows, shape, self.h, tool.outward)) {
                *s = unite(s, &b);
            }
        }
        let inner = below + (tool.inner / self.h).ceil() as usize;
        let free: Rows = stops.iter().enumerate().map(|(i, s)| if tool.inner > 0.0 && i < inner { Vec::new() } else { gaps(s, bed) }).collect();
        let top = free.len() - 1;
        let there = flood(&free, |i, s| if tool.side { i == top } else { s.0 <= bed.0 });
        let cut = match tool.edge {
            // Turned about: what the edge covers from every place it gets to.
            Shape::Block { z, x } if tool.wide => {
                let edge = i64::from(tool.outward);
                let k0 = (x.0 / self.h - 1e-6).ceil() as i64 + edge;
                let k1 = ((x.1 / self.h + 1e-6).floor() as i64 - 1 + edge).max(k0);
                window(&there.iter().map(|r| grow(r, z.0 - PLAY, z.1 + PLAY)).collect(), -k1, -k0)
            }
            _ => there,
        };
        let cut = cut[below..].to_vec();
        if mirrored { flip(&cut) } else { cut }
    }

    /// What drills on the axis take out, from both ends; or, with `wall`, what is drawn as a drilled
    /// hole with a flat floor. That is how everybody draws one: the drill's point goes on past it, so
    /// it has to stay in the metal, `wall` from the far side.
    fn drilled(&self, drills: &[Drill], wall: Option<f64>) -> Rows {
        let mut out: Rows = vec![Vec::new(); self.metal.len()];
        for mirrored in [false, true] {
            let metal = if mirrored { flip(&self.metal) } else { self.metal.clone() };
            let start = if mirrored { -self.z.1 } else { self.z.0 };
            let open: Vec<f64> = metal.iter().map(|r| r.first().map_or(FAR, |s| s.0 - start)).collect();
            let floor = open[0];
            let radius = |i: usize| (i as f64 + 0.5) * self.h;
            for d in drills.iter().filter(|_| wall.is_none() || floor < FAR) {
                // How deep the point gets before the metal at each row stops it, how far the floor is
                // flat, and where the point would come out at the back.
                let (mut tip, mut flat, mut back) = (FAR, FAR, FAR);
                let gets: Vec<f64> = (0..open.len())
                    .map(|i| {
                        let (o, rise) = (open[i], d.point * radius(i));
                        (tip, flat, back) = (tip.min(o + rise), flat.min(o), back.min(metal[i].first().map_or(0.0, |s| s.1 - start) + rise));
                        let size = 2.0 * radius(i);
                        // The hole goes on as deep a row further out, bar the slope of a drill's own point,
                        // or ends there in a straight bore: a taper is not cut by a hundred drills.
                        let step = o - open.get(i + 1).copied().unwrap_or(0.0);
                        if (0.7 * self.h..STRAIGHT).contains(&step) || size < d.size.0 - self.h || size > d.size.1 + self.h {
                            return 0.0;
                        }
                        match wall {
                            None => tip.min(d.depth * size + rise),
                            Some(w) if flat >= floor - PLAY && floor <= d.depth * size && floor + rise + w <= back => floor + rise,
                            Some(_) => 0.0,
                        }
                    })
                    .collect();
                let mut deepest = 0.0_f64;
                for (i, &t) in gets.iter().enumerate().rev() {
                    deepest = deepest.max(t);
                    let to = if wall.is_some() && deepest > 0.0 { floor } else { deepest - d.point * radius(i) };
                    let s = (start - CLEAR, start + to);
                    if to > 0.0 {
                        out[i] = unite(&out[i], &[if mirrored { (-s.1, -s.0) } else { s }]);
                    }
                }
            }
        }
        out
    }

    /// Is this space open sideways through what is metal here but not all the way round: a slot
    /// across the part, whose middle alone is round? Then a mill cuts it, and answers for it.
    pub fn milled_open(&self, field: &PartField, sp: &Spindle, l: &Left) -> bool {
        let (z, r) = l.at;
        let row = (r / self.h) as usize;
        if !self.metal[row..].iter().any(|m| m.iter().any(|s| s.0 < z && z < s.1)) {
            return false;
        }
        let (u, v) = super::geom::basis(sp.a);
        let mut slots = Vec::new();
        (0..72).map(|k| (std::f64::consts::TAU * k as f64 / 72.0).sin_cos()).any(|(s, c)| {
            let d = axpy(super::geom::scale(u, c), s, v);
            field.escapes(axpy(sp.at(z), r, d), d, &mut slots)
        })
    }

    /// The void no tool of `tools`, no drill of `drills`, touches. Void that `far` tools do is
    /// returned with the first of them that does; and so is a drawn floor a drill's point goes past
    /// with `wall` behind it, which is no fault.
    pub fn left(&self, drills: &[Drill], tools: &[Tool], far: &[Tool], wall: f64) -> Reached {
        let less = |void: &Rows, cut: &Rows| -> Rows { void.iter().zip(cut).map(|(v, c)| common(v, &gaps(c, (-FAR, FAR)))).collect() };
        let mut void = less(&self.void_rows(), &self.drilled(drills, None));
        for batch in tools.chunks(6) {
            if self.worth(&void).is_empty() {
                return Reached::default();
            }
            let cuts: Vec<Rows> = batch.par_iter().flat_map_iter(|t| [false, true].map(|m| (t, m))).map(|(t, m)| self.cuts(t, m, &t.parts(3))).collect();
            void = cuts.iter().fold(void, |v, cut| less(&v, cut));
        }
        let cones = self.drilled(drills, Some(wall));
        let floor = self.worth(&void.iter().zip(&cones).map(|(v, c)| common(v, c)).collect()).into_iter().next();
        void = less(&void, &cones);
        let mut hard = Vec::new();
        for t in far {
            let before = self.worth(&void);
            if before.is_empty() {
                break;
            }
            void = [false, true].iter().fold(void, |v, &m| less(&v, &self.cuts(t, m, &t.parts(3))));
            let after = self.worth(&void);
            for l in before {
                if !after.iter().any(|a| a.rows.iter().zip(&l.rows).any(|(a, b)| !common(a, b).is_empty())) {
                    hard.push((l, t.name.clone()));
                }
            }
        }
        Reached { left: self.worth(&void), hard, floor }
    }

    /// The nearest tool to what is left, and what stops it. Its holder does, if with that out of the
    /// way it would cut it: of those, the one that reaches furthest. Else its bar: the thinnest.
    pub fn nearest(&self, l: &Left, tools: &[Tool]) -> Option<(String, &'static str)> {
        let metal = |rows: &[Vec<Span>]| rows.iter().any(|m| m.iter().any(|s| s.0 < l.at.0 && l.at.0 < s.1));
        let row = (l.at.1 / self.h) as usize;
        // Open to the side, round a core in an end face, or inside a bore.
        let (over, core) = (metal(&self.metal[row..]), metal(&self.metal[..row]));
        let kind = |t: &&Tool| if over { !t.side && t.outward != core } else { t.side };
        let clears = |t: &Tool, parts: usize| {
            [false, true].into_iter().any(|m| {
                let cut = self.cuts(t, m, &t.parts(parts));
                self.worth(&l.rows.iter().zip(cut).map(|(v, c)| common(v, &gaps(&c, (-FAR, FAR)))).collect()).is_empty()
            })
        };
        let deep = l.r.1 - l.r.0;
        // One whose edge alone is long enough, however it is carried.
        let long = |t: &&Tool| t.side || !t.outward || t.deep() >= deep;
        let best = |parts: usize, by: fn(&Tool) -> f64| {
            tools.par_iter().filter(kind).filter(|t| parts > 1 || long(t)).filter(|t| clears(t, parts)).max_by(|a, b| by(a).total_cmp(&by(b))).map(|t| t.name.clone())
        };
        best(2, Tool::reach).map(|n| (n, "does not reach that far")).or_else(|| best(1, |t| -t.bore()).map(|n| (n, "has an edge that would fit, but not what carries it")))
    }

    /// Void worth telling of, a place at a time, largest first.
    fn worth(&self, void: &Rows) -> Vec<Left> {
        let mut rest = void.clone();
        let mut out = Vec::new();
        while let Some(i) = rest.iter().position(|r| !r.is_empty()) {
            let first = rest[i][0];
            let rows = flood(&rest, |j, s| j == i && *s == first);
            for (r, t) in rest.iter_mut().zip(&rows) {
                r.retain(|s| !t.contains(s));
            }
            let all = || rows.iter().enumerate().flat_map(|(i, r)| r.iter().map(move |s| (i, *s)));
            let area = all().map(|(_, s)| (s.1 - s.0) * self.h).sum::<f64>();
            let (at, wide) = all().max_by(|a, b| (a.1.1 - a.1.0).total_cmp(&(b.1.1 - b.1.0))).expect("not empty");
            let z = all().fold((FAR, -FAR), |a, (_, s)| (a.0.min(s.0), a.1.max(s.1)));
            let r = all().fold((FAR, 0.0_f64), |a, (i, _)| (a.0.min(i as f64 * self.h), a.1.max((i + 1) as f64 * self.h)));
            if area >= LEFT_AREA && (z.1 - z.0).max(r.1 - r.0) >= LEFT_LONG {
                out.push(Left { at: (0.5 * (wide.0 + wide.1), (at as f64 + 0.5) * self.h), z, r, area, rows });
            }
        }
        out.sort_by(|a, b| b.area.total_cmp(&a.area));
        out
    }

    /// Has it no way in at all, for however small a tool?
    pub fn closed(&self, l: &Left) -> bool {
        let bed = (self.z.0 - CLEAR, self.z.1 + CLEAR);
        let air: Rows = self.metal.iter().map(|r| gaps(r, bed)).collect();
        let (z, row) = (l.at.0, (l.at.1 / self.h) as usize);
        flood(&air, |i, s| i == row && s.0 <= z && z <= s.1).last().is_none_or(Vec::is_empty)
    }
}

impl Tool {
    /// How far its edge gets before its holder.
    fn reach(&self) -> f64 {
        match self.holder {
            Shape::Block { x, .. } if self.side => x.0,
            Shape::Block { z, .. } | Shape::Wedge { z } => -z.1,
            Shape::Spike { .. } => FAR,
        }
    }

    /// How far its edge stands out from its bar.
    fn deep(&self) -> f64 {
        match self.edge {
            Shape::Block { x, .. } => x.1 - x.0,
            _ => FAR,
        }
    }

    /// The least bore its bar goes in.
    fn bore(&self) -> f64 {
        self.bar.as_ref().map_or(0.0, |b| match b {
            Shape::Block { x, .. } => -x.0,
            _ => 0.0,
        })
    }

    /// Its edge, then its bar, then its holder: the first `n`.
    fn parts(&self, n: usize) -> Vec<&Shape> {
        [Some(&self.edge), self.bar.as_ref(), Some(&self.holder)].into_iter().take(n).flatten().collect()
    }
}
