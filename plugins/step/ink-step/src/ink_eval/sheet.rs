//! std's sheet metal folded natively: `(sheet-folded S)` as planes and cylinders.
//!
//! Ink folds a flat pattern piece by piece (std's `sheet-pieces`): the flat where no bend moved
//! it, each flange turned rigidly about its bends' axes, and each bend's zone rolled round its
//! axis, inside radius r to r + th, a point keeping its place along the neutral surface. The
//! same pieces are built here as B-rep: the flat cut in the plane along each bend's zone lines,
//! each flange's region (holes and all) extruded th on the plane its folds carry it to, and each
//! zone an annular sector extruded along the bend's axis. Every face is a plane or a cylinder.
//!
//! A zone rolls exactly only where its material is straight-sided: edges along the bend line
//! (planes through the axis) or square to it (planes across the axis). An edge at any other
//! angle, or a round hole, rolls to a helicoid, which STEP has no elementary surface for: that
//! bend is refused by name. Flanges take any outline and any cutout.
//!
//! Ink's flanges reach th / 100 into their zones so its union has no seam; here they end on the
//! tangent line, where the plane and the cylinder meet smoothly. The two differ by under
//! (th / 100)^2 / 2 (r + th), far below a micron. Only beside a bend's end, where a design
//! leaves flat running on past the line unrelieved, does that reach show (a lip th / 100 deep
//! on the torn flange): it is kept there, as Ink draws it.

use cad_values::{Loop2, Plane, Region2, Seg2, Vec2, Vec3};

use super::*;

/// Lengths this close (mm) are one point: a flange's corner on a zone's line.
const EPS: f64 = 1e-7;
/// How far (mm) an edge in a bend's zone may lean off square to the bend's line, or off the line,
/// and still roll as a plane: coordinates typed to five places lean a hundredth of a micron
/// across a zone. The plane stands at the edge's middle, within half of this of the edge.
const SQUARE: f64 = 2e-3;

/// Why a sheet is not folded here.
enum Unfolded {
    /// A bend's zone has no exact roll: the design's to change.
    NoRoll(String),
    /// The kernel could not build or join a piece.
    Kernel(String),
}

impl From<String> for Unfolded {
    fn from(why: String) -> Self {
        Unfolded::Kernel(why)
    }
}

impl Unfolded {
    fn refusal(self) -> Refusal {
        match self {
            Unfolded::NoRoll(why) => Refusal::new(
                "sheet-folded",
                "class-2-sheet-metal",
                why,
                "End the bend at reliefs square to its line and keep cutouts out of its zone, or export a mesh via `ink mesh`.",
            ),
            Unfolded::Kernel(why) => {
                Refusal::new("sheet-folded", "class-2-sheet-metal-kernel", format!("the folded sheet's B-rep could not be built: {why}"), "Export a mesh via `ink mesh`.")
            }
        }
    }
}

/// `p -> m p + t`, `m` by columns: a fold, or several one after another.
#[derive(Clone, Copy)]
struct Rigid {
    m: [[f64; 3]; 3],
    t: [f64; 3],
}

impl Rigid {
    const IDENTITY: Rigid = Rigid { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };

    fn dir(&self, v: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|i| self.m[0][i] * v[0] + self.m[1][i] * v[1] + self.m[2][i] * v[2])
    }

    fn point(&self, p: [f64; 3]) -> [f64; 3] {
        let d = self.dir(p);
        [d[0] + self.t[0], d[1] + self.t[1], d[2] + self.t[2]]
    }

    /// `inner`, then this.
    fn after(&self, inner: &Rigid) -> Rigid {
        Rigid { m: inner.m.map(|col| self.dir(col)), t: self.point(inner.t) }
    }

    /// The plane the flat's z = 0 is carried to, its sketch axes the flat's x and y.
    fn plane(&self, origin: [f64; 3], x: [f64; 3], y: [f64; 3]) -> Plane {
        let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
        Plane { origin: v(self.point(origin)), x: v(self.dir(x)), y: v(self.dir(y)) }
    }
}

/// std's `sheet-cs`: the cosine and signed sine of a bend's angle, exact at quarter turns.
fn turn(deg: f64) -> (f64, f64) {
    let (a, sg) = (deg.abs(), if deg < 0.0 { -1.0 } else { 1.0 });
    if a == 90.0 {
        (0.0, sg)
    } else if a == 180.0 {
        (-1.0, 0.0)
    } else if a == 270.0 {
        (0.0, -sg)
    } else {
        (a.to_radians().cos(), sg * a.to_radians().sin())
    }
}

/// One bend, as std's `sheet-geom` reads it.
struct Bend {
    a: [f64; 2],
    /// Along the line, a -> b.
    u: [f64; 2],
    /// Left of `u`: toward what folds.
    n: [f64; 2],
    len: f64,
    /// Half the bend allowance: the zone lies this far either side of the line.
    half: f64,
    deg: f64,
    r: f64,
    /// The neutral surface's radius, r + k th: the flat's length across the zone per radian.
    neutral: f64,
    /// 1 toward +z (the top face inside), -1 toward -z.
    sg: f64,
    /// A tab or lance: its flange is only the flat abreast of a -> b.
    tab: bool,
    /// A lance's reach past its line (0 for none).
    lance: f64,
    /// How far Ink's flanges reach into the zone (th / 100, at most BA / 4).
    lip: f64,
    /// A point on the axis, in the frame of the flange the bend is on.
    axis: [f64; 3],
    /// The fold of the flat beyond the zone into that frame.
    fold: Rigid,
}

impl Bend {
    fn at(&self, along: f64, across: f64) -> Vec2 {
        Vec2::new(self.a[0] + self.u[0] * along + self.n[0] * across, self.a[1] + self.u[1] * along + self.n[1] * across)
    }

    /// (along, across) of a flat point.
    fn of(&self, p: Vec2) -> (f64, f64) {
        let d = [p.x - self.a[0], p.y - self.a[1]];
        (self.u[0] * d[0] + self.u[1] * d[1], self.n[0] * d[0] + self.n[1] * d[1])
    }

    fn rect(&self, along: (f64, f64), across: (f64, f64)) -> Vec<Region2> {
        vec![Region2 { outer: Loop2::polygon(&[self.at(along.0, across.0), self.at(along.1, across.0), self.at(along.1, across.1), self.at(along.0, across.1)]), holes: vec![] }]
    }

    /// Where the bend's flange is: all the flat beyond its zone, abreast of the bend only for a
    /// tab, and short of its reach for a lance (`far` stands for no bound).
    fn beyond(&self, far: f64) -> Vec<Region2> {
        if self.tab { self.rect((0.0, self.len), (self.half, if self.lance > 0.0 { self.lance } else { far })) } else { self.rect((-far, far), (self.half, far)) }
    }

    /// What the bend takes from the flange it is on: its zone and its own flange.
    fn takes(&self, far: f64) -> Vec<Vec<Region2>> {
        if self.tab {
            vec![self.rect((0.0, self.len), (-self.half, if self.lance > 0.0 { self.lance } else { far }))]
        } else {
            vec![self.rect((0.0, self.len), (-self.half, self.half)), self.beyond(far)]
        }
    }
}

fn num(v: &Val) -> Option<f64> {
    match v {
        Val::Num(x, _) => Some(*x),
        Val::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn nums<const N: usize>(v: &Val) -> Option<[f64; N]> {
    let Val::Vec(xs) = v else { return None };
    let got: Vec<f64> = xs.iter().filter_map(num).collect();
    (xs.len() == N).then(|| got.try_into().ok()).flatten()
}

/// A sheet as std's `(sheet ...)` returns it: its flat (outline less holes), thickness, bends
/// and each bend's lineage (the bends its line lies beyond, from the base out).
struct Sheet {
    flat: Profile2D,
    th: f64,
    bends: Vec<Bend>,
    chains: Vec<Vec<usize>>,
}

impl Sheet {
    fn read(s: &Val) -> Result<Sheet, String> {
        let bad = || "sheet-folded expects a sheet, as `(sheet outline holes th k bends)` returns, its outline and holes 2D profiles".to_string();
        let Val::Vec(items) = s else { return Err(bad()) };
        let [_, _, th, _, Val::Vec(gs), Val::Vec(chains), Val::Profile(flat), _] = items.as_slice() else {
            return Err(bad());
        };
        let th = num(th).filter(|t| *t > 0.0).ok_or_else(bad)?;
        let mut bends = Vec::with_capacity(gs.len());
        for g in gs {
            let Val::Vec(g) = g else { return Err(bad()) };
            let field = |i: usize| g.get(i).and_then(num).ok_or_else(bad);
            let a: [f64; 2] = g.first().and_then(nums).ok_or_else(bad)?;
            let b: [f64; 2] = g.get(1).and_then(nums).ok_or_else(bad)?;
            let (deg, r, k) = (field(2)?, field(3)?, field(12)?);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if !(len > 0.0 && deg != 0.0 && r >= 0.0) {
                return Err(bad());
            }
            let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let n = [-u[1], u[0]];
            let sg = if deg < 0.0 { -1.0 } else { 1.0 };
            let neutral = r + k * th;
            let ba = deg.abs().to_radians() * neutral;
            if !(ba > 0.0) {
                return Err("a bend with no bend allowance (inside radius 0 at K-factor 0) has no zone to roll".into());
            }
            // The zone's start line passes through `foot`; the axis is r beyond the inside face.
            let foot = [a[0] - n[0] * 0.5 * ba, a[1] - n[1] * 0.5 * ba];
            let axis = [foot[0], foot[1], if deg < 0.0 { 0.0 } else { th } + sg * r];
            // Rodrigues about the line: the flat beyond the zone goes back BA, then turns.
            let (c, s) = turn(deg);
            let w = [u[0], u[1], 0.0];
            let col = |e: [f64; 3]| {
                let x = cross3(w, e);
                let d = dot3(w, e) * (1.0 - c);
                [e[0] * c + x[0] * s + w[0] * d, e[1] * c + x[1] * s + w[1] * d, e[2] * c + x[2] * s + w[2] * d]
            };
            let turned = Rigid { m: [col([1.0, 0.0, 0.0]), col([0.0, 1.0, 0.0]), col([0.0, 0.0, 1.0])], t: [0.0; 3] };
            let from = turned.dir([axis[0] + n[0] * ba, axis[1] + n[1] * ba, axis[2]]);
            let fold = Rigid { m: turned.m, t: [axis[0] - from[0], axis[1] - from[1], axis[2] - from[2]] };
            bends.push(Bend { a, u, n, len, half: 0.5 * ba, deg, r, neutral, sg, tab: field(13)? != 0.0, lance: field(14)?, lip: (0.01 * th).min(0.25 * ba), axis, fold });
        }
        let mut lineages = Vec::with_capacity(chains.len());
        for c in chains {
            let Val::Vec(c) = c else { return Err(bad()) };
            let ids: Vec<usize> = c.iter().filter_map(num).map(|x| x as usize).filter(|i| *i < bends.len()).collect();
            if ids.len() != c.len() {
                return Err(bad());
            }
            lineages.push(ids);
        }
        if lineages.len() != bends.len() {
            return Err(bad());
        }
        Ok(Sheet { flat: flat.clone(), th, bends, chains: lineages })
    }

    /// The fold of a lineage: each bend's, from the base out.
    fn carried(&self, chain: &[usize]) -> Rigid {
        chain.iter().fold(Rigid::IDENTITY, |acc, &i| acc.after(&self.bends[i].fold))
    }

    fn children(&self, node: Option<usize>) -> impl Iterator<Item = &Bend> {
        self.chains.iter().zip(&self.bends).filter(move |(c, _)| c.last().copied() == node).map(|(_, b)| b)
    }

    /// A length past everything on the flat from any bend's line.
    fn far(&self) -> f64 {
        let Some((lo, hi)) = profile_2d_bounds(&self.flat.regions) else { return 1e4 };
        let reach = |b: &Bend| {
            let off = |k: usize| (lo[k] - b.a[k]).abs().max((hi[k] - b.a[k]).abs());
            off(0).hypot(off(1)) + b.len + b.lance
        };
        2.0 * self.bends.iter().map(reach).fold((hi[0] - lo[0]).hypot(hi[1] - lo[1]), f64::max) + 10.0
    }
}

fn cut(a: Vec<Region2>, b: &[Region2], op: BooleanOp) -> Result<Vec<Region2>, String> {
    if a.is_empty() {
        return Ok(a);
    }
    ops::bool_2d(&a, b, op)
}

/// A zone's material read on the bend's own grid: the stations along the line its edges square
/// to the line stand at, and between them the spans across the zone that hold material.
struct Zone {
    /// Each station: the range along the line its corners were found over, and where it stands.
    stations: Vec<((f64, f64), f64)>,
    cells: Vec<((f64, f64), Vec<(f64, f64)>)>,
}

impl Zone {
    /// The zone of `b` whose flat material is `zone`, or why it has no exact roll.
    fn read(b: &Bend, zone: &[Region2]) -> Result<Zone, String> {
        let mut along: Vec<f64> = Vec::new();
        // Edges along the line: (across, along from, along to).
        let mut rungs: Vec<(f64, f64, f64)> = Vec::new();
        for seg in zone.iter().flat_map(Region2::loops).flat_map(|l| &l.segs) {
            let Seg2::Line { a: p, b: q } = *seg else {
                return Err("a curved edge (a round hole or a rounded corner) lies in the bend's zone, where it would roll to a helicoid".into());
            };
            let ((l0, s0), (l1, s1)) = (b.of(p), b.of(q));
            along.extend([l0, l1]);
            if (l0 - l1).abs() <= SQUARE {
                continue;
            }
            if (s0 - s1).abs() > SQUARE {
                return Err(format!(
                    "an edge from ({:.3}, {:.3}) to ({:.3}, {:.3}) crosses the bend's zone at an angle to its line, where it would roll to a helicoid",
                    p.x, p.y, q.x, q.y
                ));
            }
            rungs.push((0.5 * (s0 + s1), l0.min(l1), l0.max(l1)));
        }
        // Corners within SQUARE along the line are one station, standing at their middle.
        along.sort_by(f64::total_cmp);
        let mut stations: Vec<((f64, f64), f64)> = Vec::new();
        for l in along {
            match stations.last_mut() {
                Some((range, at)) if l - range.0 <= SQUARE => {
                    range.1 = l;
                    *at = if range.1 - range.0 <= 1e-12 { range.0 } else { 0.5 * (range.0 + range.1) };
                }
                _ => stations.push(((l, l), l)),
            }
        }
        let snap = |s: f64| if (s.abs() - b.half).abs() <= SQUARE { b.half.copysign(s) } else { s };
        let mut cells: Vec<((f64, f64), Vec<(f64, f64)>)> = Vec::new();
        for w in stations.windows(2) {
            let (from, to) = (w[0].1, w[1].1);
            let mid = 0.5 * (from + to);
            let mut hits: Vec<f64> = rungs.iter().filter(|r| r.1 < mid && mid < r.2).map(|r| snap(r.0)).collect();
            hits.sort_by(f64::total_cmp);
            if !hits.len().is_multiple_of(2) {
                return Err("the bend's zone has an open outline".into());
            }
            let spans: Vec<(f64, f64)> = hits.chunks(2).map(|c| (c[0], c[1])).filter(|c| c.1 - c.0 > SQUARE).collect();
            if spans.is_empty() {
                continue;
            }
            match cells.last_mut() {
                Some((range, last)) if range.1 == from && same_spans(last, &spans) => range.1 = to,
                _ => cells.push(((from, to), spans)),
            }
        }
        Ok(Zone { stations, cells })
    }

    /// A corner of a neighbouring flange on one of the zone's two lines, moved onto the station
    /// it stands at: the flange's edge then meets the rolled zone's end face along one line.
    fn seat(&self, b: &Bend, p: Vec2) -> Vec2 {
        let (l, s) = b.of(p);
        if (s.abs() - b.half).abs() > EPS {
            return p;
        }
        match self.stations.iter().find(|(range, _)| range.0 - EPS <= l && l <= range.1 + EPS) {
            Some((range, at)) if range.1 - range.0 > 1e-12 => b.at(*at, b.half.copysign(s)),
            _ => p,
        }
    }
}

fn same_spans(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x.0 - y.0).abs() <= EPS && (x.1 - y.1).abs() <= EPS)
}

/// The section of a rolled zone across its axis, from `across.0` to `across.1` of the flat: an
/// annular sector about the origin, the zone's start straight down (-y), turning counter-clockwise.
fn sector(b: &Bend, th: f64, across: (f64, f64)) -> Region2 {
    let full = b.deg.abs().to_radians();
    let angle = |s: f64| (s + b.half) / b.neutral;
    // The direction at angle psi from the start: exact at the zone's own ends.
    let dir = |psi: f64| {
        if psi.abs() <= 1e-12 {
            (0.0, -1.0)
        } else if (psi - full).abs() <= 1e-12 {
            let (c, s) = turn(b.deg.abs());
            (s, -c)
        } else {
            (psi.sin(), -psi.cos())
        }
    };
    let (p0, p1) = (angle(across.0), angle(across.1));
    let ((x0, y0), (x1, y1)) = (dir(p0), dir(p1));
    let (ri, ro) = (b.r, b.r + th);
    let start = p0 - std::f64::consts::FRAC_PI_2;
    let mut segs =
        vec![Seg2::Arc { center: Vec2::new(0.0, 0.0), radius: ro, start, sweep: p1 - p0 }, Seg2::Line { a: Vec2::new(ro * x1, ro * y1), b: Vec2::new(ri * x1, ri * y1) }];
    if ri > 0.0 {
        segs.push(Seg2::Arc { center: Vec2::new(0.0, 0.0), radius: ri, start: start + (p1 - p0), sweep: p0 - p1 });
    }
    segs.push(Seg2::Line { a: Vec2::new(ri * x0, ri * y0), b: Vec2::new(ro * x0, ro * y0) });
    Region2 { outer: Loop2 { segs }, holes: vec![] }
}

fn extrude_on(plane: &Plane, regs: &[Region2], lo: f64, hi: f64, what: &str) -> Result<Body, String> {
    ops::extrude_on(plane, regs, lo, hi).map_err(|e| format!("{what}: {e}"))
}

impl Sheet {
    /// Every piece of the folded part, placed: each bend's rolled zone, the base, each flange.
    fn pieces(&self) -> Result<Vec<Body>, Unfolded> {
        let far = self.far();
        let (ex, ey, th) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], self.th);
        let mut out = Vec::new();
        // The zones: each bend's strip of the flange it is on, rolled.
        let mut zones = Vec::with_capacity(self.bends.len());
        for (i, b) in self.bends.iter().enumerate() {
            let on = &self.chains[i];
            let mut flat = cut(self.flat.regions.clone(), &b.rect((0.0, b.len), (-b.half, b.half)), BooleanOp::Intersect)?;
            for &a in on {
                flat = cut(flat, &self.bends[a].beyond(far), BooleanOp::Intersect)?;
            }
            let zone = Zone::read(b, &flat).map_err(|why| {
                Unfolded::NoRoll(format!("bend {i} (from ({}, {}), {} degrees): {why}; only edges along a bend's line or square to it roll to planes", b.a[0], b.a[1], b.deg))
            })?;
            // Across the axis: x toward what folds, y out of the inside face, so the normal is
            // the line's direction for a bend toward +z and against it toward -z.
            let plane = self.carried(on).plane(b.axis, [b.n[0], b.n[1], 0.0], [0.0, 0.0, b.sg]);
            for (along, spans) in &zone.cells {
                let regs: Vec<Region2> = spans.iter().map(|&s| sector(b, th, s)).collect();
                let (lo, hi) = if b.sg > 0.0 { *along } else { (-along.1, -along.0) };
                out.push(extrude_on(&plane, &regs, lo, hi, &format!("bend {i}'s zone"))?);
            }
            zones.push(zone);
        }
        // A flange's flat: the flat beyond every bend of its lineage, less what its own bends
        // take, its corners on a zone's line seated on that zone's stations.
        let flange = |chain: &[usize], node: Option<usize>| -> Result<Vec<Region2>, String> {
            let mut regs = self.flat.regions.clone();
            for &a in chain {
                regs = cut(regs, &self.bends[a].beyond(far), BooleanOp::Intersect)?;
            }
            // Flat left beside a bend's end and running on past its line (unrelieved: it would
            // tear) folds with the flange from where Ink's flange starts, its reach short of
            // the line: Ink draws that lip, so the export has it.
            if let Some((b, on)) = node.map(|i| (&self.bends[i], &self.chains[i])).filter(|(b, _)| !b.tab) {
                for beside in [(-far, 0.0), (b.len, far)] {
                    let mut lip = cut(self.flat.regions.clone(), &b.rect(beside, (b.half - b.lip, b.half)), BooleanOp::Intersect)?;
                    for &a in on {
                        lip = cut(lip, &self.bends[a].beyond(far), BooleanOp::Intersect)?;
                    }
                    if !lip.is_empty() {
                        regs = if regs.is_empty() { lip } else { ops::bool_2d(&regs, &lip, BooleanOp::Union)? };
                    }
                }
            }
            for child in self.children(node) {
                for taken in child.takes(far) {
                    regs = cut(regs, &taken, BooleanOp::Subtract)?;
                }
            }
            let seat = |p: Vec2| self.bends.iter().zip(&zones).fold(p, |p, (b, z)| z.seat(b, p));
            let seated = |l: &Loop2| Loop2 {
                segs: l
                    .segs
                    .iter()
                    .map(|seg| match *seg {
                        Seg2::Line { a, b } => Seg2::Line { a: seat(a), b: seat(b) },
                        other => other,
                    })
                    .collect(),
            };
            Ok(regs.iter().map(|r| Region2 { outer: seated(&r.outer), holes: r.holes.iter().map(seated).collect() }).collect())
        };
        let base = flange(&[], None)?;
        if !base.is_empty() {
            out.push(extrude_on(&Plane::XY, &base, 0.0, th, "the unbent flat")?);
        }
        for i in 0..self.bends.len() {
            let mut own = self.chains[i].clone();
            own.push(i);
            let regs = flange(&own, Some(i))?;
            if !regs.is_empty() {
                let plane = self.carried(&own).plane([0.0; 3], ex, ey);
                out.push(extrude_on(&plane, &regs, 0.0, th, &format!("bend {i}'s flange"))?);
            }
        }
        Ok(out)
    }
}

impl InkEvaluator {
    /// `(sheet-folded S)`: the folded part as one solid of planes and cylinders.
    pub(super) fn sheet_folded(&mut self, args: &[Val]) -> Result<Val, EvalError> {
        let [s] = args else {
            return Err(EvalError::Runtime("sheet-folded takes 1 argument (S)".into()));
        };
        // A sheet whose outline or holes were refused is refused as they were.
        if let Val::Vec(items) = s
            && let Some(r) = items.iter().find_map(|v| match v {
                Val::Opaque(r) => Some(r),
                Val::Vec(holes) => holes.iter().find_map(|h| if let Val::Opaque(r) = h { Some(r) } else { None }),
                _ => None,
            })
        {
            return Ok(Val::Opaque(r.clone()));
        }
        let mut sheet = Sheet::read(s).map_err(EvalError::Runtime)?;
        sheet.flat.resolve_blend()?;
        let pieces = match sheet.pieces() {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => return Err(EvalError::Runtime("sheet-folded: the sheet has no material".into())),
            Err(why) => return Ok(Val::Opaque(why.refusal())),
        };
        // The pieces meet face to face (a flange's end on its zone's) and join into one solid,
        // each flange's faces running on into its bends' cylinders along their tangent lines.
        let body = if pieces.len() == 1 {
            pieces.into_iter().next().unwrap()
        } else {
            match boolean::union_all(pieces) {
                Ok(b) => b,
                Err(e) => return Ok(Val::Opaque(Unfolded::Kernel(format!("joining its pieces: {e}")).refusal())),
            }
        };
        let mut provenance = sheet.flat.provenance;
        provenance.push("sheet-folded".into());
        Ok(Val::Solid(SolidVal::single(body, provenance, sheet.flat.threads)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(src: &str) -> Sheet {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = Rc::new(default_env().unwrap());
        let s = ev.eval_expr(&parse_sexp(src).unwrap()[0], &env, Path::new("t.ink")).unwrap();
        Sheet::read(&s).unwrap()
    }

    fn near(got: [f64; 3], want: [f64; 3]) {
        assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1e-9), "{got:?} against {want:?}");
    }

    const PLATE: &str = "(polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40)))";

    // 2 mm sheet, K 0.4, inside radius 2: BA = (pi / 2)(2.8), the zone from 30 - BA / 2, its
    // axis r above the top there. Places by hand (kernel/examples/sheet-metal.ink).
    #[test]
    fn a_fold_carries_the_flat_beyond_its_zone_to_hand_computed_places() {
        let s = sheet(&format!("(sheet {PLATE} (vec) 2 0.4 (vec (sheet-bend (vec 30 40) (vec 30 0) 90 2)))"));
        let (b, half) = (&s.bends[0], std::f64::consts::FRAC_PI_4 * 2.8);
        let start = 30.0 - half;
        assert!((b.half - half).abs() < 1e-12 && s.chains == vec![Vec::<usize>::new()]);
        near(b.axis, [start, 40.0, 4.0]);
        // The zone's end on the inside (top) face lands r from the axis, level with it.
        near(b.fold.point([30.0 + half, 20.0, 2.0]), [start + 2.0, 20.0, 4.0]);
        // The flat's far end, on its bottom: the upright's outside face, r + th out and as far up.
        near(b.fold.point([60.0, 20.0, 0.0]), [start + 4.0, 20.0, start + 4.0]);
        // Down instead: the mirror image below the flat's bottom.
        let d = sheet(&format!("(sheet {PLATE} (vec) 2 0.4 (vec (sheet-bend (vec 30 40) (vec 30 0) -90 2)))"));
        near(d.bends[0].fold.point([60.0, 20.0, 2.0]), [start + 4.0, 20.0, 2.0 - (start + 4.0)]);
        // A second bend on the first's flange is carried by both folds: a Z's top flange runs
        // on in x, its top (the flat's top) 28.60177 up (the example's z-top probes).
        let z = sheet(
            "(sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 30) (vec 0 30))) (vec) 2 0.4 (vec (sheet-bend (vec 25 30) (vec 25 0) 90 2) (sheet-bend (vec 50 30) (vec 50 0) -90 2)))",
        );
        assert_eq!(z.chains, vec![vec![], vec![0]]);
        let top = z.carried(&[0, 1]).point([80.0, 15.0, 2.0]);
        assert!((top[0] - 56.60177).abs() < 1e-5 && (top[2] - 28.60177).abs() < 1e-5, "{top:?}");
    }

    #[test]
    fn a_zone_rolls_only_straight_sided_material() {
        let zone = |holes: &str, bend: &str| {
            let s = sheet(&format!("(sheet {PLATE} (vec {holes}) 2 0.4 (vec {bend}))"));
            let b = &s.bends[0];
            let flat = cut(s.flat.regions.clone(), &b.rect((0.0, b.len), (-b.half, b.half)), BooleanOp::Intersect).unwrap();
            Zone::read(b, &flat).map(|z| (z.cells, b.half))
        };
        let across = "(sheet-bend (vec 30 40) (vec 30 0) 90 2)";
        // Whole: one cell the bend's length, the zone's full width.
        let (cells, h) = zone("", across).unwrap();
        assert_eq!(cells, vec![((0.0, 40.0), vec![(-h, h)])]);
        // A window x 29..31.5, y 14..26 through it: three cells along the line (a at y = 40),
        // the middle one split either side of the window (the line at x = 30).
        let (cells, h) = zone("(polygon (vec (vec 29 14) (vec 31.5 14) (vec 31.5 26) (vec 29 26)))", across).unwrap();
        assert_eq!(cells.len(), 3, "{cells:?}");
        assert_eq!((cells[0].0, cells[2].0), ((0.0, 14.0), (26.0, 40.0)));
        let mid = &cells[1].1;
        assert!(mid.len() == 2 && mid[0].0 == -h && (mid[0].1 + 1.0).abs() < 1e-9 && (mid[1].0 - 1.5).abs() < 1e-9 && mid[1].1 == h, "{mid:?}");
        // A round hole, and a bend askew to the plate's edges, have no exact roll.
        assert!(zone("(move (circle-2d 1) 30 20 0)", across).unwrap_err().contains("curved edge"));
        assert!(zone("", "(sheet-bend (vec 36 44) (vec 24 -4) 90 2)").unwrap_err().contains("at an angle"));
        // A quarter bend's section: from straight down to level, exactly.
        let s = sheet(&format!("(sheet {PLATE} (vec) 2 0.4 (vec {across}))"));
        let Seg2::Line { a, b } = sector(&s.bends[0], 2.0, (-h, h)).outer.segs[1] else { panic!() };
        assert_eq!(((a.x, a.y), (b.x, b.y)), ((4.0, 0.0), (2.0, 0.0)));
    }
}
