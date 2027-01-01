//! `cnc-turn`: the questions a lathe asks. Is the part round about one axis; does some tool get to
//! every bit of it (`section`); does its wall stand; does it hang too far out of the chuck. What is
//! not round (flats, cross holes, keyways, sockets) is a second operation, named and then asked
//! milling's own questions by milling's own code (`cnc::Plan`, `cnc::internal_corners`,
//! `cnc::drilled_holes`), never a second copy of them.
//!
//! The tools are ones that can be bought, and each limit is a shop's or a tool maker's published one:
//! - Sandvik Coromant, "Parting and grooving tools 2026": CoroCut XS, 3, QD, MB, QI, 2 and QF, and
//!   CoroTurn XS grooving and face grooving: widths, depths, smallest bores and reaches.
//! - Sandvik Coromant, CoroTurn XS catalogue: boring bars for 0.3 to 7.2 mm bores.
//! - Rinaldi and Tungaloy, carbide boring bars E08K to E20S-SDUCR: smallest bore for each shank.
//! - Sandvik Coromant, Silent Tools: heads and smallest bores for shanks of 10 mm up; a bar stands
//!   out 6 times its shank in carbide, dampened 10 times, and 14 from a 16 mm shank up.
//! - ISO 1832 VNMG/VBMT 16 inserts: 35 degrees, 16 mm edge, held at 93 and 72.5 degrees.
//! - Ingersoll and Erogullari, SVVBN 1010 for VBMT 11: its shank is 10 mm wide with the nose on its
//!   middle, its head 22 mm long. How far the nose stands out of the clamp is in neither: 6 mm is taken.
//! - Mitsubishi MFE and OSG ADF flat drills (0.75 to 20 mm: 2 diameters deep to 3 mm, 5 above); DIN 335 countersinks;
//!   Sandvik CoroDrill 880 (12 to 58 mm, 4 diameters deep).
//! - Protolabs, CNC turning design guidelines: shortest part 0.05 in (1.27 mm); wall 0.020 in (0.5 mm).
//! - manufacturingprocesses.org, CNC turning: length to diameter up to 4 in a chuck and 10 with a
//!   tailstock centre; a thread relief of 1.5 pitches; insert nose radii of 0.2 to 0.8 mm.
//! - Slater Tools, rotary broaching: a form up to 1.5 times its minor diameter deep and 1.135 in
//!   (28.8 mm) across, with room for the chips past its floor. How much: 40 to 75% of the form's
//!   depth (TU Sofia, "Rotary broaching: technology, application and capability").

use super::bore::{RoundHoleHit, printed_breakouts};
use super::cnc::{Plan, dir_name, drilled_holes, internal_corners, lines, own_faces, stated_setups, visibility, wall_limits};
use super::geom::{PartField, Sample, axpy, basis, cluster, cluster_radius, cross, dist, dot, normalize, scale, sub};
use super::section::{Drill, Reached, Section, Shape, Tool};
use super::thread::Threads;
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt, sort_take, thin_wall_diags};
use ink_core::V3;
use ink_core::interval::I;
use rayon::prelude::*;

const MIN_WALL_MM: f64 = 0.5;
const MIN_LENGTH_MM: f64 = 1.27;
const CHUCK_ONLY: f64 = 4.0;
const WITH_CENTRE: f64 = 10.0;
/// The least a chuck or collet needs to hold a part by.
const GRIP_MM: f64 = 3.0;
const THREAD_RELIEF: f64 = 1.5;
const BROACH_DEPTH: f64 = 1.5;
const BROACH_MM: f64 = 28.8;
const CHIP_ROOM: f64 = 0.4;
/// As many notches round the outside, and no deeper, are a knurl's: DIN 82 pitches are 0.5 to 2 mm.
const KNURL: usize = 12;
const KNURL_MM: f64 = 1.0;
/// How far a normal may pass from the axis, and a point from its own circle, on a turned surface.
const ROUND_MM: f64 = 0.02;

/// Twist drills, whose holes `cnc::drilled_holes` judges for depth; one with inserts, taken to leave a
/// cone too; a countersink; flat drills.
const DRILLS: [Drill; 6] = [
    Drill { point: 0.601, depth: 1e6, size: (0.0, 40.0) },
    Drill { point: 0.364, depth: 1e6, size: (0.0, 40.0) },
    Drill { point: 0.364, depth: 4.0, size: (12.0, 58.0) },
    Drill { point: 1.0, depth: 1.0, size: (0.0, 25.0) },
    Drill { point: 0.0, depth: 2.0, size: (0.75, 3.0) },
    Drill { point: 0.0, depth: 5.0, size: (3.0, 20.0) },
];

/// Grooving and parting tools from the side: the edge's width, and how deep it goes.
const SIDE_GROOVES: [(f64, f64, &str); 7] = [
    (0.5, 1.3, "CoroCut XS MAGR 3"),
    (1.0, 10.0, "CoroCut QD-NB"),
    (1.2, 13.0, "CoroCut QD-NC"),
    (1.5, 16.0, "CoroCut QD-ND"),
    (2.0, 26.0, "CoroCut QD-NE"),
    (2.5, 33.0, "CoroCut QD-NF"),
    (3.0, 80.0, "CoroCut QD-NG"),
];

/// Boring bars: the smallest bore, how far the edge stands out from the bar, how far the bar
/// reaches, and how far a dampened one does.
const BARS: [(f64, f64, f64, f64, &str); 20] = [
    (0.3, 0.06, 1.2, 0.0, "CoroTurn XS"),
    (0.5, 0.08, 2.0, 0.0, "CoroTurn XS"),
    (0.7, 0.1, 3.5, 0.0, "CoroTurn XS"),
    (1.0, 0.1, 6.0, 0.0, "CoroTurn XS"),
    (1.7, 0.2, 9.0, 0.0, "CoroTurn XS"),
    (2.2, 0.2, 13.0, 0.0, "CoroTurn XS"),
    (2.7, 0.2, 15.0, 0.0, "CoroTurn XS"),
    (3.2, 0.2, 20.0, 0.0, "CoroTurn XS"),
    (4.2, 0.3, 25.0, 0.0, "CoroTurn XS"),
    (5.2, 0.5, 30.0, 0.0, "CoroTurn XS"),
    (6.2, 0.5, 40.0, 0.0, "CoroTurn XS"),
    (7.2, 0.5, 50.0, 0.0, "CoroTurn XS"),
    (12.0, 3.0, 48.0, 0.0, "E08K-SDUCR"),
    (14.0, 3.0, 60.0, 100.0, "E10M-SDUCR"),
    (16.0, 3.0, 72.0, 120.0, "E12Q-SDUCR"),
    (20.0, 3.3, 96.0, 224.0, "E16R-SDUCR"),
    (25.0, 4.0, 120.0, 280.0, "E20S-SDUCR"),
    (32.0, 4.5, 150.0, 350.0, "Silent Tools 25"),
    (40.0, 6.0, 192.0, 448.0, "Silent Tools 32"),
    (50.0, 7.0, 240.0, 560.0, "Silent Tools 40"),
];

/// Grooving bars for inside: the smallest bore, the edge's width, how deep it goes, and the bar's reach.
const INSIDE_GROOVES: [(f64, f64, f64, f64, &str); 17] = [
    (4.2, 0.78, 0.8, 20.0, "CoroTurn XS"),
    (5.2, 0.78, 1.0, 30.0, "CoroTurn XS"),
    (6.2, 0.78, 1.8, 35.0, "CoroTurn XS"),
    (7.2, 1.0, 2.5, 40.0, "CoroTurn XS"),
    (10.0, 1.0, 1.8, 64.0, "CoroCut MB-07"),
    (11.0, 1.0, 2.8, 64.0, "CoroCut MB-07"),
    (12.0, 1.5, 3.4, 64.0, "CoroCut MB-07"),
    (14.0, 1.0, 4.0, 75.0, "CoroCut MB-09"),
    (16.0, 1.5, 5.5, 75.0, "CoroCut MB-09"),
    (17.0, 2.5, 6.5, 75.0, "CoroCut MB-09"),
    (25.0, 2.0, 4.5, 80.0, "CoroCut QI-RAGE"),
    (28.0, 3.0, 6.0, 120.0, "CoroCut SL-QI-LG"),
    (30.0, 2.5, 8.0, 120.0, "CoroCut SL-QI-LF"),
    (37.0, 3.0, 11.0, 150.0, "CoroCut SL-QI-LG"),
    (40.0, 3.0, 14.0, 150.0, "CoroCut SL-QI-LG"),
    (48.0, 4.0, 14.0, 192.0, "CoroCut SL-QI-LH"),
    (50.0, 4.0, 17.0, 192.0, "CoroCut SL-QI-LH"),
];

/// Face grooving tools: the edge's width, how deep it goes, and the least diameter inside the groove.
const FACE_GROOVES: [(f64, f64, f64, &str); 17] = [
    (1.0, 2.0, 4.2, "CoroTurn XS 06F"),
    (1.5, 3.0, 3.2, "CoroTurn XS 06F"),
    (2.0, 4.0, 2.2, "CoroTurn XS 06F"),
    (2.5, 5.0, 1.2, "CoroTurn XS 06F"),
    (3.0, 6.0, 0.2, "CoroTurn XS 06F"),
    (2.5, 10.0, 5.0, "CoroTurn XS 08F"),
    (3.0, 10.0, 4.0, "CoroTurn XS 08F"),
    (4.0, 10.0, 2.0, "CoroTurn XS 08F"),
    (2.0, 15.0, 11.0, "CoroTurn XS 08F"),
    (3.0, 15.0, 9.0, "CoroTurn XS 08F"),
    (4.0, 15.0, 7.0, "CoroTurn XS 08F"),
    (3.0, 20.0, 14.0, "CoroTurn XS 10F"),
    (5.0, 20.0, 10.0, "CoroTurn XS 10F"),
    (3.0, 25.0, 19.0, "CoroTurn XS 10F"),
    (3.0, 30.0, 24.0, "CoroTurn XS 10F"),
    (5.0, 30.0, 20.0, "CoroTurn XS 10F"),
    (4.0, 38.0, 100.0, "CoroCut QF-H"),
];

/// Every tool there is, the ordinary first; and the dampened bars.
static TOOLS: std::sync::LazyLock<(Vec<Tool>, Vec<Tool>)> = std::sync::LazyLock::new(|| {
    const FAR: f64 = f64::INFINITY;
    // A pointed insert's edge ends 16 mm up it.
    let pointed = |name: &str, z: (f64, f64), holder: (f64, f64)| Tool {
        name: format!("35 degree insert, 16 mm edge ({name})"),
        side: true,
        outward: false,
        edge: Shape::Wedge { z },
        bar: None,
        holder: Shape::Block { z: holder, x: (15.0, FAR) },
        inner: 0.0,
        wide: false,
    };
    let bar = |bore: f64, out: f64, reach: f64, name: &str| Tool {
        name: format!("boring bar for a {bore} mm bore, {reach} mm reach ({name})"),
        side: false,
        outward: true,
        edge: Shape::Block { z: (-1.6 * out, 0.0), x: (-out, 0.0) },
        bar: Some(Shape::Block { z: (-FAR, 0.0), x: (-bore, -out) }),
        holder: Shape::Block { z: (-FAR, -reach), x: (-FAR, FAR) },
        inner: 0.0,
        wide: false,
    };
    let mut near = vec![pointed("ISO V, 93 degrees", (0.052, 0.781), (0.8, FAR)), pointed("ISO V, 72.5 degrees", (-0.315, 0.315), (-FAR, FAR))];
    near.push(Tool {
        name: "35 degree insert into an end, 22 mm reach (SVVBN 1010)".into(),
        side: false,
        edge: Shape::Spike { side: 0.315 },
        bar: Some(Shape::Block { z: (-FAR, -6.0), x: (-5.0, 5.0) }),
        holder: Shape::Block { z: (-FAR, -22.0), x: (-FAR, FAR) },
        ..pointed("", (0.0, 0.0), (0.0, 0.0))
    });
    near.extend(BARS.iter().rev().map(|&(bore, out, reach, _, name)| bar(bore, out, reach, name)));
    near.extend(SIDE_GROOVES.iter().map(|&(w, deep, name)| Tool {
        name: format!("grooving insert {w} mm wide, {deep} mm deep ({name})"),
        side: true,
        outward: false,
        edge: Shape::Block { z: (0.0, w), x: (0.0, deep) },
        bar: None,
        holder: Shape::Block { z: (0.0, FAR), x: (deep, FAR) },
        inner: 0.0,
        wide: true,
    }));
    near.extend(INSIDE_GROOVES.iter().map(|&(bore, w, deep, reach, name)| Tool {
        name: format!("inside grooving bar for a {bore} mm bore, {w} mm wide, {deep} mm deep, {reach} mm reach ({name})"),
        edge: Shape::Block { z: (-w, 0.0), x: (-deep, 0.0) },
        wide: true,
        ..bar(bore, deep, reach, name)
    }));
    near.extend(FACE_GROOVES.iter().map(|&(w, deep, inside, name)| Tool {
        name: format!("face grooving tool {w} mm wide, {deep} mm deep, from {inside} mm inside ({name})"),
        side: false,
        outward: false,
        edge: Shape::Block { z: (-deep, 0.0), x: (0.0, w) },
        bar: None,
        holder: Shape::Block { z: (-FAR, -deep), x: (-FAR, FAR) },
        inner: 0.5 * inside,
        wide: true,
    }));
    let far = BARS
        .iter()
        .rev()
        .filter(|b| b.3 > 0.0)
        .map(|&(bore, out, _, reach, name)| Tool { name: format!("dampened {}", bar(bore, out, reach, name).name), ..bar(bore, out, reach, name) })
        .collect();
    (near, far)
});

/// The bar a part is turned from.
enum Bar {
    Round,
    /// Its shape, and its width across flats.
    Flats(&'static str, f64),
}

impl Bar {
    /// Is this a side of the bar itself, as it was bought?
    fn flat(&self, sp: &Spindle, s: &Sample) -> bool {
        matches!(self, Bar::Flats(_, across) if dot(s.n, sp.a).abs() < 1e-3 && (dot(sub(s.p, sp.c), s.n) - 0.5 * across).abs() < 0.01 * across)
    }
}

/// The axis a part is turned about: through `c`, along `a`.
pub(super) struct Spindle {
    pub a: V3,
    pub c: V3,
}

impl Spindle {
    /// The line most of the side surface is round about, `None` where no surface is round about anything.
    fn find(samples: &[Sample], own: &[V3]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        let few: Vec<&Sample> = samples.iter().step_by((samples.len() / 600).max(1)).collect();
        let mut axes = own.to_vec();
        for k in 0..48 {
            let (i, j) = (k * 7919 % few.len(), (k * 104_729 + 1) % few.len());
            axes.extend(normalize(cross(few[i].n, few[j].n)));
        }
        let (spindle, n) = axes
            .par_iter()
            .filter_map(|&a| {
                let (u, v) = basis(a);
                // Each side's point and normal, seen along the axis.
                let sides: Vec<[f64; 4]> = few
                    .iter()
                    .filter(|s| dot(s.n, a).abs() < 0.99)
                    .filter_map(|s| {
                        let n = normalize(axpy(s.n, -dot(s.n, a), a))?;
                        Some([dot(s.p, u), dot(s.p, v), dot(n, u), dot(n, v)])
                    })
                    .collect();
                let miss = |c: [f64; 2], s: &[f64; 4]| (s[2] * (s[1] - c[1]) - s[3] * (s[0] - c[0])).abs();
                (0..48)
                    .filter_map(|k| {
                        let (s, t) = (sides.get(k * 7919 % sides.len().max(1))?, sides.get((k * 104_729 + 1) % sides.len().max(1))?);
                        let det = s[2] * t[3] - s[3] * t[2];
                        if det.abs() < 0.1 {
                            return None;
                        }
                        let k = ((t[0] - s[0]) * t[3] - (t[1] - s[1]) * t[2]) / det;
                        let c = [s[0] + k * s[2], s[1] + k * s[3]];
                        Some((sides.iter().filter(|s| miss(c, s) <= ROUND_MM).count(), c))
                    })
                    .max_by_key(|x| x.0)
                    .map(|(n, c)| (Self { a, c: axpy(scale(u, c[0]), c[1], v) }, n))
            })
            // The first of equals: the part's own axes come first.
            .reduce_with(|x, y| if y.1 > x.1 { y } else { x })?;
        (n > 1).then_some(spindle)
    }

    /// How the outside, `outer`, makes a bar of the part: turned round, or with the sides of a
    /// hexagon or square bar about this axis, the square one at least as long as it is wide.
    fn bar(&self, field: &PartField, outer: &[Sample], length: f64) -> Option<Bar> {
        let sides: Vec<&Sample> = outer.iter().filter(|s| dot(s.n, self.a).abs() < 0.99).collect();
        let (round, flats): (Vec<&Sample>, Vec<&Sample>) = sides.iter().partition(|s| self.round(field, s));
        let far = |p: V3, n: V3| dot(sub(p, self.c), n);
        let of = |k: usize| {
            let n = flats.first()?.n;
            let across = far(flats[0].p, n);
            let (t, turn) = (cross(self.a, n), std::f64::consts::TAU / k as f64);
            let faces: Vec<V3> = (0..k).map(|i| axpy(scale(n, (turn * i as f64).cos()), (turn * i as f64).sin(), t)).collect();
            let on = |s: &&&Sample| faces.iter().any(|&f| dot(s.n, f) > 1.0 - 1e-5 && (far(s.p, f) - across).abs() < 0.01 * across);
            // All of the part is within the bar.
            let bought = outer.iter().all(|s| faces.iter().all(|&f| far(s.p, f) <= 1.01 * across));
            (bought && flats.iter().filter(on).count() >= flats.len() * 9 / 10).then_some(2.0 * across)
        };
        if let Some(across) = of(6) {
            Some(Bar::Flats("hexagon", across))
        } else if let Some(across) = of(4).filter(|w| length >= *w) {
            Some(Bar::Flats("square", across))
        } else {
            (!round.is_empty() && round.len() * 10 >= sides.len()).then_some(Bar::Round)
        }
    }

    /// Distance from the axis, height along it, and the direction out from it.
    pub fn polar(&self, p: V3) -> (f64, f64, V3) {
        let rel = sub(p, self.c);
        let z = dot(rel, self.a);
        let out = axpy(rel, -z, self.a);
        (super::geom::norm(out), z, normalize(out).unwrap_or_else(|| basis(self.a).0))
    }

    pub fn at(&self, z: f64) -> V3 {
        axpy(self.c, z, self.a)
    }

    /// Is the surface at `s` turned: its normal through the axis, and the same surface some way
    /// round it?
    pub fn round(&self, field: &PartField, s: &Sample) -> bool {
        let (r, z, u) = self.polar(s.p);
        let t = cross(self.a, u);
        if (dot(s.n, t) * r).abs() > ROUND_MM {
            return false;
        }
        // At least a millimetre round, so a cross hole's lowest line is not taken for a face.
        let w = (1.0 / r.max(1e-9)).clamp(0.2, std::f64::consts::FRAC_PI_2);
        [w, -w].iter().any(|w| field.f(axpy(axpy(self.at(z), r * w.cos(), u), r * w.sin(), t)).abs() <= ROUND_MM)
    }
}

pub(super) fn check(ctx: &PartCtx) -> Result<Vec<DfmDiagnostic>, String> {
    let field = PartField::new(ctx.scene, ctx.idx);
    let samples = ctx.walls.part(ctx.idx, None)?.surface_samples();
    if samples.is_empty() {
        return Err(format!("part '{}': no surface samples converged", field.name));
    }
    let name = field.name.as_str();
    let own = lines(&own_faces(ctx));
    let mut threads = Threads::new(ctx, &field, &samples, &own);
    let plain = threads.others(&samples);

    // The outside says what bar it is turned from, and about what axis; a hexagon bar's axis is its
    // bore's or its thread's.
    let outer: Vec<Sample> = plain.par_iter().filter(|s| !s.crease).map_init(Vec::new, |slots, s| field.ray_escapes(s.p, s.n, s.n, 0.06, slots).then_some(*s)).flatten().collect();
    let long = |sp: &Spindle| {
        let (a, b) = samples.iter().map(|s| dot(s.p, sp.a)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), z| (a.min(z), b.max(z)));
        b - a
    };
    let middle = field.aabb.center();
    let threaded = |external: bool| threads.axes(external).map(|(c, a)| Spindle { a, c }).find(|sp| sp.polar(middle).0 < 0.02 * field.diag);
    let found = [Spindle::find(&outer, &own), Spindle::find(&plain, &own), threaded(false)]
        .into_iter()
        .flatten()
        .find_map(|sp| Some((sp.bar(&field, &outer, long(&sp))?, sp)))
        // A stud threaded from end to end has no other round side.
        .or_else(|| Some((Bar::Round, threaded(true)?)));
    let Some((bar, sp)) = found else {
        return Ok(vec![diag(
            DfmSeverity::Error,
            "turn_not_round",
            name,
            "outside round about one axis, or hexagon or square bar",
            0.0,
            0.1,
            "ratio",
            middle,
            "Its outside is not round about any axis, nor the sides of a hexagon or square bar: there is nothing here for a lathe to turn or hold.",
            "Say (attr process \"cnc-mill\"), or the process that makes it.",
        )]);
    };
    let section = Section::cut(&field, &sp, &samples);
    let ((z0, z1), h) = (section.z, section.h);
    let length = z1 - z0;

    // A wall round the axis is turned: it stands at half a millimetre. Any other is milled, and so judged.
    let walls = wall_limits(ctx);
    let ring = |p: V3, n: V3| sp.round(&field, &Sample { p, n, crease: false });
    let turned_wall = |s: &crate::types::WallSpot| walls.metal && s.thickness_mm >= MIN_WALL_MM - 1e-3 && ring(s.point_a, s.normal_a) && ring(s.point_b, s.normal_b);
    let (mut out, _) = thin_wall_diags(
        ctx,
        "turn_thin_wall",
        walls.limit,
        walls.warns(),
        &format!("{}, or {MIN_WALL_MM} mm all round in metal (Protolabs turning)", walls.rule),
        |s| threads.holds_both(s.point_a, s.point_b) || turned_wall(s),
        |t| format!("Thicken this wall from {t:.2} mm, or buy the part: thinner sleeves are drawn tube and thinner rings are stamped shims."),
        |_| None,
    )?;
    // A thread's own grooves are not milled away.
    if section.share < 0.5 && threads.axes(true).next().is_none() {
        out.push(diag(
            DfmSeverity::Warning,
            "turn_not_round",
            name,
            "most of its round blank left",
            section.share,
            0.5,
            "ratio",
            sp.at(0.5 * (z0 + z1)),
            format!("Only {:.0}% of the round shape it is turned to is left once the rest is milled away: it is more milled than turned.", 100.0 * section.share),
            "Say (attr process \"cnc-mill\") if it is milled from a block.",
        ));
    }

    // Length, and the longest stretch hanging on one diameter.
    const HEIGHTS: usize = 512;
    let step = length / HEIGHTS as f64;
    let height = |k: usize| z0 + (k as f64 + 0.5) * step;
    let outside: Vec<f64> = (0..HEIGHTS).into_par_iter().map(|k| section.outside(height(k))).collect();
    let (slender, slender_at, slender_d) = slenderness(&outside, step);
    if length < MIN_LENGTH_MM {
        out.push(diag(
            DfmSeverity::Warning,
            "turn_short",
            name,
            format!("shortest turned part {MIN_LENGTH_MM} mm (Protolabs turning)"),
            length,
            MIN_LENGTH_MM,
            "mm",
            sp.at(0.5 * (z0 + z1)),
            format!("Only {length:.2} mm long: a disc this thin is parted off with nothing left to hold it by. Protolabs turns nothing under {MIN_LENGTH_MM} mm."),
            "Buy it: a washer, or a DIN 988 shim ring. Say (attr process \"buy\"). Otherwise have it laser cut from sheet.",
        ));
    }
    if slender > WITH_CENTRE {
        out.push(diag(
            DfmSeverity::Warning,
            "turn_slender",
            name,
            format!("length to diameter {WITH_CENTRE} with a tailstock centre (manufacturingprocesses.org)"),
            slender,
            WITH_CENTRE,
            "ratio",
            sp.at(height(slender_at)),
            format!("{slender_d:.2} mm in diameter over {:.1} mm, {slender:.0} times as long: it bends away from the tool even held on a centre.", slender * slender_d),
            "Start from ground bar already at this diameter, plan a steady rest or a sliding-head lathe, or make it stouter.",
        ));
    }
    // The longest stretch on one radius.
    let grip = outside.iter().enumerate().map(|(i, r)| outside[i..].iter().take_while(|q| **q > 0.0 && (*q - r).abs() < 1.5 * h).count()).max().unwrap_or(0) as f64 * step;
    if matches!(bar, Bar::Round) && grip < GRIP_MM.min(0.5 * length) {
        out.push(diag(
            DfmSeverity::Warning,
            "turn_grip",
            name,
            format!("a round stretch {GRIP_MM} mm long to hold it by"),
            grip,
            GRIP_MM,
            "mm",
            sp.at(0.5 * (z0 + z1)),
            "Nowhere is its outside one diameter for long enough to hold in a chuck or collet: turned from both ends, or parted off, it leaves a mark or needs soft jaws bored to it.",
            "Nothing, if a parting pip or the soft jaws are worth their cost; otherwise leave a straight stretch to hold.",
        ));
    }
    for [end, away, pitch, root, crest] in threads.outside_ends(sp.c, sp.a) {
        // On a plain shank of its own size a thread just runs out.
        let on = |z: &f64| (section.outside(*z) - crest).abs() < 0.1 * pitch;
        let mut past = (1..=12).map(|k| end + away * THREAD_RELIEF * pitch * k as f64 / 12.0).skip_while(on);
        if let Some(z) = past.find(|&z| section.outside(z) > root + h) {
            out.push(diag(
                DfmSeverity::Warning,
                "turn_thread_relief",
                name,
                format!("thread relief {THREAD_RELIEF} pitches long (manufacturingprocesses.org)"),
                (z - end).abs() / pitch,
                THREAD_RELIEF,
                "ratio",
                sp.at(end),
                format!("The thread at {} runs up to metal above its root: the threading tool has nowhere to run out.", fmt_pt(sp.at(end))),
                format!("Stop the thread, or turn a relief to its root, {:.2} mm from the shoulder.", THREAD_RELIEF * pitch),
            ));
        }
    }

    // Every bit of void, by the tool that gets to it.
    let (near, far) = &*TOOLS;
    let Reached { left, hard, floor } = section.left(&DRILLS, near, far, if walls.metal { MIN_WALL_MM } else { walls.limit });
    let (milled_open, left): (Vec<_>, Vec<_>) = left.iter().partition(|l| section.milled_open(&field, &sp, l));
    let place = |l: &super::section::Left| axpy(sp.at(l.at.0), l.at.1, basis(sp.a).0);
    let size = |l: &super::section::Left| format!("{:.2} mm long and {:.2} mm deep, from Ø{:.2} to Ø{:.2} mm", l.z.1 - l.z.0, l.r.1 - l.r.0, 2.0 * l.r.0, 2.0 * l.r.1);
    let rule = format!("every turned space touched by a tool that gets in (tool makers' tables, to {h:.2} mm across the axis)");
    let mut found: Vec<DfmDiagnostic> = left
        .iter()
        .take(ctx.opts.max_findings_per_check)
        .map(|l| {
            let (p, size) = (place(l), size(l));
            let closed = section.closed(l);
            let why = match section.nearest(l, near).filter(|_| !closed) {
                _ if closed => "It is closed in on every side.".to_string(),
                Some((tool, stop)) => format!("The nearest is a {tool}, which {stop}."),
                None => "No tool's edge is both narrow and long enough for it.".to_string(),
            };
            diag(
                DfmSeverity::Error,
                "turn_unreachable",
                name,
                &rule,
                l.area,
                0.0,
                "mm^2",
                p,
                format!("No lathe tool gets to the space at {}: {size}. {why}", fmt_pt(p)),
                if closed {
                    "Open it to an end of the part, or make the part in two."
                } else {
                    "Widen it or its way in, make it shallower, bring it nearer an end, or make the part in two."
                },
            )
        })
        .collect();
    found.extend(hard.iter().map(|(l, tool)| {
        let p = place(l);
        diag(
            DfmSeverity::Warning,
            "turn_bore_reach",
            name,
            "a boring bar stands out 6 times its shank in carbide, 10 to 14 times dampened (Sandvik Silent Tools)",
            l.area,
            0.0,
            "mm^2",
            p,
            format!("Only a {tool} gets to the space at {}: {}.", fmt_pt(p), size(l)),
            "Nothing, if the shop has one; otherwise bore it from the other end, or widen the hole.",
        )
    }));
    out.extend(sort_take(found, 2 * ctx.opts.max_findings_per_check));
    if let Some(l) = floor {
        out.push(diag(
            DfmSeverity::Info,
            "turn_drill_point",
            name,
            "a drill's point goes on past a flat floor (118 or 140 degrees)",
            l.r.1 - l.r.0,
            0.0,
            "mm",
            sp.at(l.at.0),
            format!("The floor of the hole at {} is drawn flat: a drill leaves a cone here, its point past the floor.", fmt_pt(sp.at(l.at.0))),
            "None if a cone will do; otherwise call the floor flat on the drawing.",
        ));
    }

    let (round, milled): (Vec<Sample>, Vec<Sample>) = {
        let is: Vec<bool> = plain.par_iter().map(|s| s.crease || section.turned(&field, &sp, s, &milled_open) || bar.flat(&sp, s)).collect();
        let mut is = is.into_iter();
        plain.iter().partition(|_| is.next().expect("one each"))
    };

    // Bores on the axis are drilled first: their depth is a drill's to answer for, here as in milling.
    let ends = [sp.a, scale(sp.a, -1.0)];
    let bores: Vec<RoundHoleHit> = round
        .iter()
        .filter(|s| !s.crease)
        .filter_map(|s| {
            let (r, z, u) = sp.polar(s.p);
            (dot(s.n, u) < -0.999 && field.f(sp.at(z)) > 0.0).then(|| RoundHoleHit { axis: sp.a, center: sp.at(z), radius: r, lean: [0.0; 3], rim: None })
        })
        .collect();
    out.extend(drilled_holes(ctx, &field, &bores, &ends));

    let second = second_operation(ctx, &field, &sp, &milled, &mut threads, &mut out)?;
    out.push(diag(
        DfmSeverity::Info,
        "turn_setup",
        name,
        format!("length to diameter {CHUCK_ONLY} in a chuck, {WITH_CENTRE} with a centre (manufacturingprocesses.org)"),
        slender,
        if slender > CHUCK_ONLY { WITH_CENTRE } else { CHUCK_ONLY },
        "ratio",
        sp.at(z0),
        format!(
            "Turned about {} through {}: Ø{:.2} x {length:.2} mm{}, {}{}. Inside corners come out at the insert's nose radius, 0.2 to 0.8 mm, however sharp they are drawn.",
            dir_name(sp.a),
            fmt_pt(sp.at(z0)),
            2.0 * outside.iter().fold(0.0_f64, |a, &b| a.max(b)),
            match bar {
                Bar::Round => String::new(),
                Bar::Flats(shape, across) => format!(", from {shape} bar {across:.2} mm across flats"),
            },
            if slender > WITH_CENTRE {
                "past what a centre steadies"
            } else if slender > CHUCK_ONLY {
                "held in a chuck and on a centre"
            } else {
                "held in a chuck"
            },
            if second { ", then milled" } else { "" }
        ),
        "None needed; relieve or chamfer the mating part where it seats in a corner.",
    ));
    out.extend(threads.diags(&field));
    Ok(out)
}

/// The worst length over diameter of any stretch no thicker than its own diameter (to 5%), its place
/// and that diameter: a flange on a long shaft does not make the shaft stiff. `outside` is its radius
/// at even heights, `step` apart.
fn slenderness(outside: &[f64], step: f64) -> (f64, usize, f64) {
    let at = |(i, &r): (usize, &f64)| {
        let thin = |o: &&f64| **o <= 1.05 * r;
        let n = outside[i..].iter().take_while(thin).count() + outside[..i].iter().rev().take_while(thin).count();
        (n as f64 * step / (2.0 * r), i, 2.0 * r)
    };
    outside.iter().enumerate().filter(|(_, r)| **r > 0.0).map(at).fold((0.0, 0, 0.0), |a, b| if b.0 > a.0 { b } else { a })
}

/// What is left when the turning is done, by milling's own questions. True if there is any.
fn second_operation(ctx: &PartCtx, field: &PartField, sp: &Spindle, milled: &[Sample], threads: &mut Threads, out: &mut Vec<DfmDiagnostic>) -> Result<bool, String> {
    let name = field.name.as_str();
    let tapped = threads.off_axis(sp.c, sp.a);
    if milled.is_empty() && tapped.is_empty() {
        return Ok(false);
    }
    // Live tools work along the spindle and square to it at any angle: each flat's own, and every 15 degrees.
    let stated = stated_setups(ctx)?;
    let dirs = stated.clone().unwrap_or_else(|| {
        let mut dirs = vec![sp.a, scale(sp.a, -1.0)];
        let (u, v) = basis(sp.a);
        let own = own_faces(ctx).into_iter();
        let normals = milled.iter().filter_map(|s| normalize(axpy(s.n, -dot(s.n, sp.a), sp.a)));
        let wheel = (0..24).map(|k| (k as f64 * std::f64::consts::PI / 12.0).sin_cos()).map(|(s, c)| axpy(scale(u, c), s, v));
        for d in own.filter(|d| dot(*d, sp.a).abs() < 1e-6).chain(wheel).chain(normals) {
            if dirs.len() < 48 && dirs.iter().all(|&e| dot(d, e) < 0.9999) {
                dirs.push(d);
            }
        }
        dirs
    });
    let vis = visibility(field, milled, &dirs);
    let mut plan = Plan::new(field, milled, dirs, &vis, stated.is_some(), threads);
    let mut axes = lines(&own_faces(ctx));
    axes.extend(plan.with_flips());
    let axes = lines(&axes);
    let (corners, holes, _) = internal_corners(ctx, field, milled, &axes, &mut plan, &vis, threads);
    let used = plan.with_flips();
    // A socket on the axis is broached: its corners are the broach's own.
    let mut broached: Option<DfmDiagnostic> = None;
    let mut knurled: Option<DfmDiagnostic> = None;
    for d in corners {
        if let Some((notches, deep)) = knurl(field, sp, d.location_mm) {
            knurled.get_or_insert_with(|| {
                diag(
                    DfmSeverity::Warning,
                    "turn_knurled",
                    name,
                    format!("{KNURL} or more notches round the outside, to {KNURL_MM} mm deep"),
                    notches as f64,
                    KNURL as f64,
                    "count",
                    d.location_mm,
                    format!("{notches} sharp notches {deep:.2} mm deep round the outside at {}: rolled or cut by a knurling tool, or hobbed, not milled.", fmt_pt(d.location_mm)),
                    "Say on the drawing which knurl it is (DIN 82), and leave its sharp bottoms to it.",
                )
            });
            continue;
        }
        let Some(s) = socket(field, sp, d.location_mm).filter(|s| s.depth <= BROACH_DEPTH * s.across && s.across <= BROACH_MM) else {
            out.push(d);
            continue;
        };
        let packed = s.room < CHIP_ROOM * s.depth;
        broached.get_or_insert_with(|| {
            let what = format!(
                "Socket with sharp corners, {:.2} mm across and {:.2} mm deep, on the axis at {}: broached on the lathe, not milled.",
                s.across,
                s.depth,
                fmt_pt(d.location_mm)
            );
            diag(
                if packed { DfmSeverity::Error } else { DfmSeverity::Warning },
                "turn_broached",
                name,
                format!("rotary broach {BROACH_DEPTH} x the minor diameter deep, to {BROACH_MM} mm across (Slater Tools), and {CHIP_ROOM} of its depth past it for chips"),
                if packed { s.room / s.depth } else { s.depth / s.across },
                if packed { CHIP_ROOM } else { BROACH_DEPTH },
                "ratio",
                d.location_mm,
                if packed {
                    format!("{what} Its hole goes only {:.2} mm past the socket's floor: the chips the broach pushes ahead of it have nowhere to go.", s.room)
                } else {
                    what
                },
                if packed {
                    format!("Drill its hole {:.1} mm deeper than the socket.", CHIP_ROOM * s.depth)
                } else {
                    "Nothing, if the shop has the broach: a standard hex, square or keyway size.".to_string()
                },
            )
        });
    }
    let broach = broached.is_some();
    out.extend(broached);
    out.extend(knurled);
    out.extend(drilled_holes(ctx, field, &holes, &used));
    out.extend(sort_take(printed_breakouts(ctx, field, milled, wall_limits(ctx).limit, "cnc").0, ctx.opts.max_findings_per_check));
    out.extend(plan.out_of_reach(ctx, field, milled, "open to a live tool", "every direction a live tool or a second setup comes from"));

    let mut what: Vec<(V3, String)> = tapped;
    let off = |p: V3, h: &RoundHoleHit| {
        let rel = sub(p, h.center);
        dist(rel, scale(h.axis, dot(rel, h.axis)))
    };
    let mut rest: Vec<V3> = milled.iter().map(|s| s.p).collect();
    for h in &holes {
        let n = rest.len();
        rest.retain(|&p| (off(p, h) - h.radius).abs() >= 0.05);
        if rest.len() < n {
            what.push((h.center, format!("Ø{:.2} mm hole along {}", 2.0 * h.radius, dir_name(h.axis))));
        }
    }
    let kind = if broach { "socket" } else { "flat or cut-out" };
    what.extend(cluster(&rest, cluster_radius(field.diag, ctx.opts.n_samples)).iter().map(|g| (rest[g[g.len() / 2]], kind.to_string())));
    let shown: Vec<String> = what.iter().take(6).map(|(p, w)| format!("{w} at {}", fmt_pt(*p))).collect();
    let more = if what.len() > 6 { format!(", and {} more", what.len() - 6) } else { String::new() };
    out.push(diag(
        DfmSeverity::Warning,
        "turn_second_operation",
        name,
        "round about one axis",
        what.len() as f64,
        0.0,
        "count",
        what[0].0,
        format!("Not round about the axis: {}{more}. Cut in a second operation, with live tooling or on a mill.", shown.join("; ")),
        "Nothing, if the second operation is worth its cost.",
    ));
    Ok(true)
}

/// The notches round the outside at the height and depth of `p`, and how deep they are, if they are a knurl's.
fn knurl(field: &PartField, sp: &Spindle, p: V3) -> Option<(usize, f64)> {
    const ROUND: usize = 512;
    let (r, z, _) = sp.polar(p);
    let (u, v) = basis(sp.a);
    // A notch's end is read from just inside it.
    let z = [0.0, 0.1, -0.1].map(|dz| z + dz).into_iter().find(|&z| field.f(axpy(sp.at(z), r + 0.05, sp.polar(p).2)) > 0.0)?;
    let metal =
        |r: f64| (0..ROUND).map(move |k| (std::f64::consts::TAU * k as f64 / ROUND as f64).sin_cos()).map(move |(s, c)| field.f(axpy(axpy(sp.at(z), r * c, u), r * s, v)) < 0.0);
    // Just outside a notch's bottom it is metal and air by turns; past the notch there is only air.
    let at: Vec<bool> = metal(r + 0.05).collect();
    let notches = (0..ROUND).filter(|&k| at[k] && !at[(k + 1) % ROUND]).count();
    let deep = (1..=40).map(|k| KNURL_MM * k as f64 / 40.0).find(|d| metal(r + d).all(|m| !m));
    deep.filter(|_| notches >= KNURL).map(|d| (notches, d))
}

/// A hole on the axis with corners: how deep it is walled alike, how wide across its flats, and
/// how much further its own hole goes.
struct Socket {
    depth: f64,
    across: f64,
    room: f64,
}

/// The one at the height of `p`, if it is open to an end and walled in all round.
fn socket(field: &PartField, sp: &Spindle, p: V3) -> Option<Socket> {
    let mut slots = Vec::new();
    let (u, v) = basis(sp.a);
    // The least and the most from the axis to its wall.
    let wide = |z: f64, slots: &mut Vec<I>| -> Option<(f64, f64)> {
        (0..24).map(|k| (k as f64 * std::f64::consts::PI / 12.0).sin_cos()).try_fold((f64::INFINITY, 0.0), |m: (f64, f64), (s, c)| {
            let t = field.march(sp.at(z), axpy(scale(u, c), s, v), 0.0, field.diag, false, slots)?;
            Some((m.0.min(t), m.1.max(t)))
        })
    };
    // A corner of the floor itself is read from just over it, not from the drilled hole under it: where it is least round.
    let (z, r) = [0.2, 0.0, -0.2]
        .map(|dz| sp.polar(p).1 + dz)
        .into_iter()
        .filter(|&z| field.f(sp.at(z)) > 1e-3)
        .filter_map(|z| Some((z, wide(z, &mut slots)?)))
        .max_by(|a, b| (a.1.1 - a.1.0).total_cmp(&(b.1.1 - b.1.0)))?;
    let past = [1.0, -1.0].map(|k| field.march(sp.at(z), scale(sp.a, k), 0.0, 2.0 * field.diag, false, &mut slots).unwrap_or(f64::INFINITY));
    // Walled as here from this height to the mouth, and down to the floor: to a fiftieth of its radius.
    let near = |a: f64, b: f64| (a - b).abs() < 0.05 * r.0;
    let mut run = |k: f64| {
        let same = |t: &f64| field.f(sp.at(z + k * t)) > 0.0 && wide(z + k * t, &mut slots).is_some_and(|q| near(q.0, r.0) && near(q.1, r.1));
        (1..400).map(|i| i as f64 * 0.02 * r.0).take_while(same).last().unwrap_or(0.0)
    };
    let runs = [run(1.0), run(-1.0)];
    past.iter().any(|t| t.is_infinite()).then(|| Socket { depth: runs[0] + runs[1], across: 2.0 * r.0, room: (past[0] - runs[0]).min(past[1] - runs[1]) })
}
