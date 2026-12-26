//! Design checks a press-brake shop makes on a flat pattern before it bends
//! it: stock, die support, holes near bends, and bend relief. Each is proven
//! on the sheet's own fields (interval bounds, point witnesses), never on a
//! bounding box standing in for the outline. A design failure has no prefix;
//! anything the search cannot decide starts with "Unverified:".
//!
//! Every region is laid out in the bend's own frame, so a bend at any angle
//! gets the same support and relief checks as one along X or Y. An oblique
//! bend may be drawn past the edges it crosses (std: so the whole width
//! rolls); it needs support only where its line lies on the outline, and
//! relief only where the drawn line stops.
//!
//! Sources, so every limit is a parameter with a reason:
//! - American Steel & Aluminum, "Minimum Flange Length and Hole-to-Bend
//!   Distance Rules": 8T V-die as the common default; round holes 2.5T + R
//!   from the adjacent flange's inside face (2.5T of flat past the bend
//!   zone), slots or large cutouts parallel to the bend 4T + R (4T past the
//!   zone); relief at least T wide and T + R deep past the bend.
//! - Geomiq, sheet metal design guide: inside radius at least T (std's
//!   `sheet-min-radius` note).
//! - OSH Cut, Metal Bending Design Rules and Bending Terms (public pages):
//!   minimum flange support is material from the bend line that contacts the
//!   die, larger dies need more; cutouts in that region make the bend wander;
//!   holes in the bend allowance only when centred under the bend line;
//!   K-factor about 0.4 for aluminium.
use super::{Bend, Report};
use crate::eval::{Ctx, eval_interval, eval_point};
use crate::{Graph, Value};
use ink_core::interval::I;
use ink_core::tape::Tape;
use serde::Serialize;
use std::sync::Arc;

/// A hole or a slot (a cutout longer along the bend than across it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CutKind {
    Hole,
    Slot,
}

/// A flat-pattern cutout too close to a bend zone: the typed finding behind
/// the `Hole 1 is ... mm from bend 2's zone` issue line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CutClearance {
    pub kind: CutKind,
    /// 1-based, in the sheet's cutout order.
    pub cut: usize,
    /// 1-based bend id.
    pub bend: usize,
    /// Flat between the cut and the bend zone (0 when the cut enters it).
    pub gap_mm: f64,
    /// Flat the rules keep between them.
    pub required_mm: f64,
    /// `required_mm` as a multiple of the sheet thickness.
    pub required_t: f64,
    /// The rule set that asked for it.
    pub rules: &'static str,
}

impl std::fmt::Display for CutClearance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.kind {
            CutKind::Hole => "Hole",
            CutKind::Slot => "Slot",
        };
        write!(
            f,
            "{kind} {} is {:.2} mm from bend {}'s zone; {} keeps {:.2} mm ({} T) of flat between them",
            self.cut, self.gap_mm, self.bend, self.rules, self.required_mm, self.required_t
        )
    }
}

/// A shop's bending limits. Ratios are of the sheet thickness T.
#[derive(Clone, Debug)]
pub struct Rules {
    pub name: &'static str,
    /// No shop was named, so a sheet that states exactly a known shop's stock names it: see `for_stock`.
    pub by_stock: bool,
    /// V-die opening / T. Material must reach V/2 from the bend line on both
    /// sides, abreast of the whole bend, or the part drops into the die.
    pub opening_ratio: f64,
    /// A selected die takes precedence over the nominal stock ratio.
    pub opening_mm: Option<f64>,
    /// Stock the profile is for, mm (None: any).
    pub thickness: Option<f64>,
    /// The shop's tooling radius for this stock, mm (None: any above the minimum).
    pub inside_radius: Option<f64>,
    /// The shop's K-factor (None: any). The flat only folds to size at it.
    pub k_factor: Option<f64>,
    /// Least inside radius / T.
    pub min_radius_ratio: f64,
    /// Flat a round hole keeps past the bend zone / T.
    pub hole_clearance: f64,
    /// The same for a cutout longer along the bend than across it.
    pub slot_clearance: f64,
    /// Permit small centered cutouts entirely inside the bend allowance.
    pub centered_cutouts: bool,
    /// Relief width / T beyond a bend that ends inside material.
    pub relief_width: f64,
    /// Relief depth past the zone / (T + R), round-ended allowed.
    pub relief_depth: f64,
}

impl Default for Rules {
    /// Generic air bending (American Steel & Aluminum, Geomiq).
    fn default() -> Rules {
        Rules {
            name: "generic air bending",
            by_stock: true,
            opening_ratio: 8.0,
            opening_mm: None,
            thickness: None,
            inside_radius: None,
            k_factor: None,
            min_radius_ratio: 1.0,
            hole_clearance: 2.5,
            slot_clearance: 4.0,
            centered_cutouts: false,
            relief_width: 1.0,
            relief_depth: 1.0,
        }
    }
}

impl Rules {
    pub fn named(name: &str, opening: Option<f64>) -> Result<Self, String> {
        if opening.is_some_and(|v| !v.is_finite() || v <= 0.) {
            return Err("--die-opening needs a positive opening in mm".into());
        }
        let mut rules = Self::profile(name)?;
        rules.opening_mm = opening;
        Ok(rules)
    }

    fn profile(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::default()),
            "standard" => Ok(Self { by_stock: false, ..Self::default() }),
            "oshcut-5052" => Ok(Self::oshcut_5052_063()),
            _ => Err("--brake-profile expects auto, standard or oshcut-5052".into()),
        }
    }

    /// OSH Cut Aluminum 5052-H32, 0.063 in (1.6002 mm). Its catalog listed
    /// K 0.4 for this sheet and its live check reported 0.039 in (0.9906 mm)
    /// tooling radius on two test parts on 2026-12-14. OSH Cut
    /// does not publish die widths; the 8T die agrees with its two recorded
    /// answers on this stock: reduced flange support for a hole 2.75 mm from
    /// the bend line, none at 6.75 mm, so V/2 lies between.
    pub fn oshcut_5052_063() -> Rules {
        Rules {
            name: "OSH Cut 5052-H32 0.063 in",
            by_stock: false,
            thickness: Some(1.6002),
            inside_radius: Some(0.9906),
            k_factor: Some(0.4),
            // The tooling radius governs, below T for this soft stock.
            min_radius_ratio: 0.0,
            centered_cutouts: true,
            ..Rules::default()
        }
    }

    /// The shop whose alloy, gauge, tooling radius and K-factor a sheet states, every one of them. Its tooling
    /// is measured on that stock, so it says what the brake forms where a generic ratio of T only guesses.
    pub fn for_stock(material: Option<&str>, report: &Report) -> Option<Rules> {
        let near = |have: f64, want: Option<f64>, tol: f64| want.is_some_and(|want| (have - want).abs() <= tol);
        Self::for_gauge(material, report.thickness_mm)
            .filter(|shop| report.bends.iter().all(|b| near(b.inside_radius_mm, shop.inside_radius, STOCK_TOL) && near(b.k_factor, shop.k_factor, 1e-6)))
    }

    /// The known shop that stocks this alloy at this gauge, whatever the bends.
    pub fn for_gauge(material: Option<&str>, thickness: f64) -> Option<Rules> {
        let shop = Self::oshcut_5052_063();
        (material.is_some_and(shop_alloy) && shop.thickness.is_some_and(|t| (thickness - t).abs() <= STOCK_TOL)).then_some(shop)
    }
}

/// Whether a known shop's profile is for this material, however its grade was written.
pub fn shop_alloy(material: &str) -> bool {
    matches!(crate::materials::spelled(material), Some("aluminum-5052" | "aluminum-5052-h32-sheet"))
}

const STOCK_TOL: f64 = 1e-3;
/// Search cells, proofs per check: generous, and a miss says Unverified.
const BUDGET: usize = 200_000;

/// A bend in its own frame: the point `o + l e + s f`, the line at s = 0 for
/// l in `lo..hi`, folding what lies toward `side` f. A bend along X or Y
/// keeps e and f on +X and +Y with l the plane's own coordinate, so its
/// regions are exact boxes; any other runs e from `from` to `to`, f on its
/// left.
struct Line<'a> {
    row: &'a Bend,
    o: [f64; 2],
    e: [f64; 2],
    f: [f64; 2],
    lo: f64,
    hi: f64,
    side: f64,
    /// Stretches of l to support, an eps short of each end; Err says why not.
    spans: Result<Vec<[f64; 2]>, String>,
}

impl Line<'_> {
    fn axial(&self) -> bool {
        self.e[0] == 0.0 || self.e[1] == 0.0
    }
    fn rect(&self, l: [f64; 2], s: [f64; 2]) -> Shape {
        if self.axial() {
            let (a, z) = (self.point(l[0], s[0]), self.point(l[1], s[1]));
            Shape::Rect([[a[0], z[0]], [a[1], z[1]]])
        } else {
            Shape::Quad { o: self.o, e: self.e, f: self.f, l, s }
        }
    }
    fn point(&self, l: f64, s: f64) -> [f64; 2] {
        [0, 1].map(|k| self.o[k] + self.e[k] * l + self.f[k] * s)
    }
    /// (l, s) of a point of the plane.
    fn local(&self, p: [f64; 2]) -> [f64; 2] {
        local(self.o, self.e, self.f, p)
    }
    /// The band `s` across the line, abreast of every supported stretch.
    fn strip(&self, s: [f64; 2]) -> Vec<Shape> {
        self.spans.iter().flatten().map(|&l| self.rect(l, s)).collect()
    }
}

fn local(o: [f64; 2], e: [f64; 2], f: [f64; 2], p: [f64; 2]) -> [f64; 2] {
    let d = [p[0] - o[0], p[1] - o[1]];
    [d[0] * e[0] + d[1] * e[1], d[0] * f[0] + d[1] * f[1]]
}

/// Design findings as display lines, and the cutout clearances among them as typed records.
pub(super) fn check(g: &Graph, ctx: &Ctx, sheet: &[Value], rules: &Rules, report: &Report, flat: &super::tree::Outline) -> (Vec<String>, Vec<CutClearance>) {
    let mut cuts = Vec::new();
    let out = check_into(g, ctx, sheet, rules, report, &mut cuts, flat);
    (out, cuts)
}

fn check_into(g: &Graph, ctx: &Ctx, sheet: &[Value], rules: &Rules, report: &Report, cuts: &mut Vec<CutClearance>, flat: &super::tree::Outline) -> Vec<String> {
    let mut out = Vec::new();
    if [rules.hole_clearance, rules.slot_clearance, rules.min_radius_ratio, rules.relief_width, rules.relief_depth].iter().any(|x| !x.is_finite() || *x < 0.)
        || [rules.thickness, rules.inside_radius, rules.k_factor].into_iter().flatten().any(|x| !x.is_finite() || x < 0.)
    {
        return vec!["Invalid press-brake rule: limits must be finite and nonnegative".into()];
    }
    let th = report.thickness_mm;
    let rows = &report.bends;
    let (Some(Value::Field(outline, _)), Some(Value::Vec(holes))) = (sheet.first(), sheet.get(1)) else {
        return vec!["Unverified: missing sheet outline or cutouts".into()];
    };
    let outline = *outline;
    let Some(holes) = holes.iter().map(|v| if let Value::Field(f, _) = v { Some(*f) } else { None }).collect::<Option<Vec<_>>>() else {
        return vec!["Unverified: a hole of the sheet is not a field".into()];
    };
    if let Some(t) = rules.thickness.filter(|t| (th - t).abs() > STOCK_TOL) {
        out.push(format!("Sheet is {th:.4} mm thick; {} is {t:.4} mm stock", rules.name));
    }
    for row in rows {
        let id = row.bend;
        if row.angle_deg.abs() > 180.0 || row.inside_radius_mm == 0.0 {
            out.push(format!("Unverified: bend {id} is a hem; these rules cover air bends to 180 degrees"));
            continue;
        }
        if let Some(r0) = rules.inside_radius.filter(|r0| (row.inside_radius_mm - r0).abs() > STOCK_TOL) {
            out.push(format!("Bend {id} has inside radius {:.4} mm; {} tooling forms {r0:.4} mm, so the part will not fold to the modeled size", row.inside_radius_mm, rules.name));
        }
        if row.inside_radius_mm < rules.min_radius_ratio * th - STOCK_TOL {
            out.push(format!(
                "Bend {id} has inside radius {:.3} mm, under the {:.3} mm least for {th} mm stock ({} T)",
                row.inside_radius_mm,
                rules.min_radius_ratio * th,
                rules.min_radius_ratio
            ));
        }
        if let Some(k0) = rules.k_factor.filter(|k0| (row.k_factor - k0).abs() > 1e-6) {
            out.push(format!("Bend {id} uses K-factor {}; {} bends at {k0}, so the flat will not fold to the modeled size", row.k_factor, rules.name));
        }
    }

    let probe = Probe { ctx, outline: Tape::new(g, outline), holes: holes.iter().map(|&h| Arc::new(Tape::new(g, h))).collect() };
    let reads_t = std::iter::once(outline).chain(holes.iter().copied()).any(|f| g.value_depends_on(f, |v| matches!(v, crate::graph::Var::T)));
    if reads_t {
        out.push("Unverified: the flat pattern moves with time; die support, holes and reliefs need a fixed flat".into());
        return out;
    }
    let eps = th / 100.0;
    let rounds = &flat.rounds;
    let opening = rules.opening_mm.unwrap_or(rules.opening_ratio * th);
    let mut lines = Vec::new();
    for row in rows.iter().filter(|r| r.angle_deg.abs() <= 180.0 && r.inside_radius_mm > 0.0) {
        let id = row.bend;
        let d = [row.to[0] - row.from[0], row.to[1] - row.from[1]];
        if d == [0.0; 2] {
            out.push(format!("Unverified: bend {id} has no length"));
            continue;
        }
        if row.tab {
            out.push(format!("Unverified: bend {id} is a tab or lance; die support under it is not modeled"));
            continue;
        }
        let short = || format!("Unverified: bend {id} is shorter than the support check resolution");
        lines.push(if d[0] == 0.0 || d[1] == 0.0 {
            let along = usize::from(d[0] == 0.0);
            let (mut o, mut e, mut f) = ([0.0; 2], [0.0; 2], [0.0; 2]);
            (o[1 - along], e[along], f[1 - along]) = (row.from[1 - along], 1.0, 1.0);
            // What folds is left of from -> to; on the across axis that is +1 or -1.
            let side = if along == 1 { -d[1].signum() } else { d[0].signum() };
            let (lo, hi) = (row.from[along].min(row.to[along]), row.from[along].max(row.to[along]));
            let span = [lo + eps, hi - eps];
            Line { row, o, e, f, lo, hi, side, spans: if span[0] < span[1] { Ok(vec![span]) } else { Err(short()) } }
        } else {
            let len = d[0].hypot(d[1]);
            let e = [d[0] / len, d[1] / len];
            let mut line = Line { row, o: row.from, e, f: [-e[1], e[0]], lo: 0.0, hi: len, side: 1.0, spans: Ok(Vec::new()) };
            line.spans = match probe.on_outline(&line, eps) {
                None => Err(format!("Unverified: where bend {id} lies on the outline is unresolved")),
                Some(spans) if spans.is_empty() => {
                    Err(if len > 2.0 * eps { format!("Unverified: bend {id} crosses no material wider than the support check resolution") } else { short() })
                }
                Some(spans) => Ok(spans),
            };
            line
        });
    }

    // Most holes (e.g. an enclosure’s vent pattern) are far from every
    // bend. Only classify a cutout if its field can enter a keepout.
    let mut hole_boxes = vec![None; holes.len()];
    for line in &lines {
        let id = line.row.bend;
        let half = 0.5 * line.row.allowance_mm;
        if let Err(why) = &line.spans {
            out.push(why.clone());
            continue;
        }
        let reach = (half + rules.slot_clearance.max(rules.hole_clearance) * th).max(opening / 2.);
        let band = line.strip([-reach, reach]);
        // Used for a bend along X or Y only: its across coordinate is the plane's.
        let along = usize::from(line.e[0] == 0.0);
        let c = line.o[1 - along];
        let mut skip = Vec::new();
        let mut near = Vec::new();
        for (j, h) in probe.holes.iter().enumerate() {
            if band.iter().all(|s| probe.range(h, s.bounds()).lo > 0.) {
                continue;
            }
            if !line.axial() {
                // Die support below still counts the hole as missing material.
                if probe.hole_free(j, &band, eps) != Found::Holds {
                    out.push(format!("Unverified: hole {} is near bend {id}, which is not parallel to X or Y; its clearance from the bend is not checked", j + 1));
                }
                continue;
            }
            let Some(b) = *hole_boxes[j].get_or_insert_with(|| probe.hole_box(h)) else {
                out.push(format!("Unverified: cannot bound hole {} near bend {id}", j + 1));
                continue;
            };
            let [a, z] = b[1 - along];
            if rules.centered_cutouts && (0.5 * (a + z) - c).abs() <= eps && a >= c - half && z <= c + half {
                skip.push(j);
            } else {
                near.push((j, b));
            }
        }

        // Die support, both sides out to V/2: the flat blank laid on the die spans the V or drops into it. That
        // need is exact for the unbent sheet. What a leg needs as it draws in through the stroke is more
        // (`sweep::support_least`), and the planner holds each stroke to it.
        for sgn in [-1.0, 1.0] {
            // The probe steps in by eps at the ends. On a circular
            // corner that can overstate the flange by sqrt(2 r eps).
            let reach = |d: f64| {
                let across = if sgn > 0.0 { [0.0, d] } else { [-d, 0.0] };
                if !rounds.is_empty()
                    && let Shape::Rect(band) = line.rect([line.lo, line.hi], across)
                    && let Some(p) = super::tree::missing(rounds, band)
                {
                    return Found::Fails(p);
                }
                probe.material(&line.strip(across), &skip, eps)
            };
            match reach(opening / 2.0) {
                Found::Holds => {}
                Found::Unknown(p) => out.push(format!("Unverified: die support of bend {id} near ({:.2}, {:.2}) is unresolved", p[0], p[1])),
                Found::Fails(p) => {
                    let (mut ok, mut bad) = (0.0, opening / 2.0);
                    for _ in 0..32 {
                        if bad - ok <= if rounds.is_empty() { eps } else { eps.min(0.001) } {
                            break;
                        }
                        let m = 0.5 * (ok + bad);
                        if matches!(reach(m), Found::Holds) { ok = m } else { bad = m }
                    }
                    out.push(format!(
                        "Insufficient flange support at bend {id}: material reaches only {ok:.2} mm from the bend line (missing near ({:.2}, {:.2})); the {opening:.2} mm V-die ({:.2} T) needs {:.2} mm",
                        p[0], p[1], opening/th, opening / 2.0
                    ));
                }
            }
        }

        // Holes and slots near the bend, abreast of it.
        for (j, hb) in near {
            let (l, s) = (hb[along], hb[1 - along]);
            let slot = l[1] - l[0] > s[1] - s[0] + eps;
            let keep = if slot { rules.slot_clearance } else { rules.hole_clearance } * th;
            let reach = half + keep;
            match probe.hole_free(j, &line.strip([-reach, reach]), eps) {
                Found::Holds => {}
                Found::Unknown(p) => out.push(format!("Unverified: hole {} near bend {id} at ({:.2}, {:.2}) is unresolved", j + 1, p[0], p[1])),
                Found::Fails(_) => {
                    let cut = CutClearance {
                        kind: if slot { CutKind::Slot } else { CutKind::Hole },
                        cut: j + 1,
                        bend: id,
                        gap_mm: ((s[0] - c).max(c - s[1]) - half).max(0.0),
                        required_mm: keep,
                        required_t: if slot { rules.slot_clearance } else { rules.hole_clearance },
                        rules: rules.name,
                    };
                    out.push(cut.to_string());
                    cuts.push(cut);
                }
            }
        }

        // Relief beyond each end: empty, width w along, from depth behind the
        // zone to its far edge, the deep end round.
        let w = rules.relief_width * th;
        let depth = rules.relief_depth * (th + line.row.inside_radius_mm);
        for (end, out_dir) in [(line.lo, -1.0), (line.hi, 1.0)] {
            let l = if out_dir < 0.0 { [end - w + eps, end - eps] } else { [end + eps, end + w - eps] };
            let back = -line.side; // behind: away from what folds
            let deep = half + depth;
            let (s_lo, s_hi) = if back < 0.0 { (-(deep - w / 2.0), half - eps) } else { (-half + eps, deep - w / 2.0) };
            let disk = Shape::Disk(line.point(end + out_dir * w / 2.0, back * (deep - w / 2.0)), w / 2.0 - eps);
            let region = [line.rect(l, [s_lo, s_hi]), disk];
            match probe.empty(&region, eps) {
                Found::Holds => {}
                Found::Unknown(p) => out.push(format!("Unverified: relief at bend {id}'s end near ({:.2}, {:.2}) is unresolved", p[0], p[1])),
                Found::Fails(p) => {
                    out.push(format!("Bend {id} ends in material near ({:.2}, {:.2}) without relief: cut at least {w:.2} mm wide and {depth:.2} mm past the bend zone", p[0], p[1]))
                }
            }
        }
    }

    // Bends closer than the die allows in either order: whichever goes
    // second rests on the web between them, the other's zone already bent,
    // and needs what any die of the opening needs through its stroke.
    let need = |l: &Line| super::sweep::support_least(l.row.inside_radius_mm, l.row.allowance_mm, th, opening, l.row.angle_deg);
    let half_v = opening / 2.0;
    for (i, p) in lines.iter().enumerate() {
        for q in &lines[i + 1..] {
            if (p.e[0] * q.e[1] - p.e[1] * q.e[0]).abs() > 1e-9 {
                // Bends at an angle to each other. Where one's zone runs under
                // the other's die, support depends on which is already bent
                // and how far. Two along X and Y were never compared.
                if p.axial() && q.axial() {
                    continue;
                }
                for (a, b) in [(p, q), (q, p)] {
                    let zone = b.strip([-0.5 * b.row.allowance_mm, 0.5 * b.row.allowance_mm]);
                    if let Found::Fails(at) | Found::Unknown(at) = probe.apart(&a.strip([-half_v, half_v]), &zone, eps) {
                        out.push(format!(
                            "Unverified: bend {}'s zone runs under the die of bend {} near ({:.2}, {:.2}); support with one of them already bent is not modeled",
                            b.row.bend, a.row.bend, at[0], at[1]
                        ));
                        break;
                    }
                }
                continue;
            }
            let [a, z] = [q.lo, q.hi].map(|l| p.local(q.point(l, 0.0)));
            if p.hi <= a[0].min(z[0]) || a[0].max(z[0]) <= p.lo {
                continue;
            }
            let gap = a[1].abs();
            let web = |first: &Line| gap - 0.5 * first.row.allowance_mm;
            // Each order: the flat the second bend has, and what it needs. Said of the order that comes nearer.
            let [x, y] = [(web(p), need(q)), (web(q), need(p))];
            if x.0 < x.1 && y.0 < y.1 {
                let (has, needs) = if x.1 - x.0 <= y.1 - y.0 { x } else { y };
                out.push(format!(
                    "Bends {} and {} are {gap:.2} mm apart: whichever is bent second has {:.2} mm of flat on the die, under the {:.2} mm the {opening:.2} mm V-die needs",
                    p.row.bend,
                    q.row.bend,
                    has.max(0.0),
                    (needs * 100.0).floor() / 100.0
                ));
            }
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Shape {
    Rect([[f64; 2]; 2]),
    /// `l` by `s` in the frame o, e, f: a rectangle at an angle to the axes.
    Quad {
        o: [f64; 2],
        e: [f64; 2],
        f: [f64; 2],
        l: [f64; 2],
        s: [f64; 2],
    },
    Disk([f64; 2], f64),
}

#[derive(Clone, Copy, PartialEq)]
enum Cover {
    Out,
    In,
    Part,
}

impl Shape {
    fn cover(&self, b: [[f64; 2]; 2]) -> Cover {
        match *self {
            Shape::Rect(r) => {
                if (0..2).any(|k| b[k][1] <= r[k][0] || b[k][0] >= r[k][1]) {
                    Cover::Out
                } else if (0..2).all(|k| b[k][0] >= r[k][0] && b[k][1] <= r[k][1]) {
                    Cover::In
                } else {
                    Cover::Part
                }
            }
            Shape::Quad { o, e, f, l, s } => {
                // Two rectangles are apart exactly when a side of either separates them.
                let r = [l, s];
                let at = [[b[0][0], b[1][0]], [b[0][1], b[1][0]], [b[0][0], b[1][1]], [b[0][1], b[1][1]]].map(|p| local(o, e, f, p));
                let own = self.bounds();
                if !(l[0] < l[1] && s[0] < s[1])
                    || (0..2).any(|k| b[k][1] <= own[k][0] || b[k][0] >= own[k][1] || at.iter().all(|p| p[k] <= r[k][0]) || at.iter().all(|p| p[k] >= r[k][1]))
                {
                    Cover::Out
                } else if at.iter().all(|p| (0..2).all(|k| p[k] >= r[k][0] && p[k] <= r[k][1])) {
                    Cover::In
                } else {
                    Cover::Part
                }
            }
            Shape::Disk(c, r) => {
                let near = (0..2).map(|k| (c[k].clamp(b[k][0], b[k][1]) - c[k]).powi(2)).sum::<f64>();
                let far = (0..2).map(|k| (c[k] - b[k][0]).abs().max((c[k] - b[k][1]).abs()).powi(2)).sum::<f64>();
                if near >= r * r {
                    Cover::Out
                } else if far <= r * r {
                    Cover::In
                } else {
                    Cover::Part
                }
            }
        }
    }
    fn bounds(&self) -> [[f64; 2]; 2] {
        match *self {
            Shape::Rect(r) => r,
            Shape::Quad { o, e, f, l, s } => {
                let at = [[l[0], s[0]], [l[0], s[1]], [l[1], s[0]], [l[1], s[1]]].map(|[l, s]| [0, 1].map(|k| o[k] + l * e[k] + s * f[k]));
                [0, 1].map(|k| [at.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min), at.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max)])
            }
            Shape::Disk(c, r) => [[c[0] - r, c[0] + r], [c[1] - r, c[1] + r]],
        }
    }
}

#[derive(Debug, PartialEq)]
enum Found {
    Holds,
    Fails([f64; 2]),
    Unknown([f64; 2]),
}

struct Probe<'a> {
    ctx: &'a Ctx,
    outline: Tape,
    holes: Vec<Arc<Tape>>,
}

impl Probe<'_> {
    fn range(&self, t: &Tape, b: [[f64; 2]; 2]) -> I {
        eval_interval(t, self.ctx, [I::new(b[0][0], b[0][1]), I::new(b[1][0], b[1][1]), I::point(0.0)], None)
    }
    fn at(&self, t: &Tape, p: [f64; 2]) -> f64 {
        eval_point(t, self.ctx, [p[0], p[1], 0.0])
    }

    /// The flat (outline minus holes other than `skip`) fills the region.
    fn material(&self, region: &[Shape], skip: &[usize], eps: f64) -> Found {
        let holes = || self.holes.iter().enumerate().filter(|(j, _)| !skip.contains(j)).map(|(_, t)| t);
        search(
            region,
            eps,
            |b| self.range(&self.outline, b).hi < 0.0 && holes().all(|h| self.range(h, b).lo > 0.0),
            |p| self.at(&self.outline, p) > 0.0 || holes().any(|h| self.at(h, p) < 0.0),
        )
    }

    /// The flat has nothing in the region.
    fn empty(&self, region: &[Shape], eps: f64) -> Found {
        search(
            region,
            eps,
            |b| self.range(&self.outline, b).lo > 0.0 || self.holes.iter().any(|h| self.range(h, b).hi < 0.0),
            |p| self.at(&self.outline, p) < 0.0 && self.holes.iter().all(|h| self.at(h, p) > 0.0),
        )
    }

    /// Hole `j` stays out of the region (where the outline has material).
    fn hole_free(&self, j: usize, region: &[Shape], eps: f64) -> Found {
        let h = &self.holes[j];
        search(region, eps, |b| self.range(h, b).lo > 0.0 || self.range(&self.outline, b).lo > 0.0, |p| self.at(h, p) < 0.0 && self.at(&self.outline, p) < 0.0)
    }

    /// No material of the flat lies in both `region` and `other`.
    fn apart(&self, region: &[Shape], other: &[Shape], eps: f64) -> Found {
        search(
            region,
            eps,
            |b| other.iter().all(|s| s.cover(b) == Cover::Out) || self.range(&self.outline, b).lo > 0.0 || self.holes.iter().any(|h| self.range(h, b).hi < 0.0),
            |p| other.iter().any(|s| s.cover([[p[0], p[0]], [p[1], p[1]]]) == Cover::In) && self.at(&self.outline, p) < 0.0 && self.holes.iter().all(|h| self.at(h, p) > 0.0),
        )
    }

    /// The stretches of an oblique bend's line that lie on the outline, each
    /// an eps short of its ends. None when the search runs out.
    fn on_outline(&self, line: &Line, eps: f64) -> Option<Vec<[f64; 2]>> {
        let mut on: Vec<[f64; 2]> = Vec::new();
        let mut stack = vec![[line.lo, line.hi]];
        let mut budget = BUDGET;
        while let Some([a, z]) = stack.pop() {
            let (p, q) = (line.point(a, 0.0), line.point(z, 0.0));
            let r = self.range(&self.outline, [0, 1].map(|k| [p[k].min(q[k]), p[k].max(q[k])]));
            if r.hi < 0.0 {
                match on.last_mut() {
                    Some(last) if last[1] == a => last[1] = z,
                    _ => on.push([a, z]),
                }
            } else if r.lo <= 0.0 && z - a > eps / 4.0 {
                budget = budget.checked_sub(1)?;
                let m = 0.5 * (a + z);
                stack.extend([[m, z], [a, m]]);
            }
        }
        Some(on.into_iter().map(|[a, z]| [a + eps, z - eps]).filter(|[a, z]| a < z).collect())
    }

    /// A hole's box in the plane: an interval search for where it is
    /// negative, within the default window.
    fn hole_box(&self, tape: &Arc<Tape>) -> Option<[[f64; 2]; 2]> {
        let (lo, hi) = crate::DEFAULT_DOMAIN;
        let b = ink_kernel::query::tight_box(tape, self.ctx, [lo[0], lo[1], -1.], [hi[0], hi[1], 1.], &[0, 1], 1e-6);
        if (0..2).any(|i| b.lo[i] <= lo[i] || b.hi[i] >= hi[i] || b.loose()[i] > 2e-6) {
            return None;
        }
        Some([[b.lo[0], b.hi[0]], [b.lo[1], b.hi[1]]])
    }
}

/// Splits the region into cells until `holds` proves each, `fails` finds a
/// witness point inside, or a cell is finer than eps / 4. Cells cut by the
/// region's own edge are let go at that size: eps is the tolerance.
fn search(region: &[Shape], eps: f64, holds: impl Fn([[f64; 2]; 2]) -> bool, fails: impl Fn([f64; 2]) -> bool) -> Found {
    let cover = |b: [[f64; 2]; 2]| {
        let cs: Vec<Cover> = region.iter().map(|s| s.cover(b)).collect();
        if cs.contains(&Cover::In) {
            Cover::In
        } else if cs.contains(&Cover::Part) {
            Cover::Part
        } else {
            Cover::Out
        }
    };
    let inside = |p: [f64; 2]| region.iter().any(|s| s.cover([[p[0], p[0]], [p[1], p[1]]]) == Cover::In);
    let mut stack: Vec<[[f64; 2]; 2]> = region.iter().map(Shape::bounds).filter(|b| b[0][0] < b[0][1] && b[1][0] < b[1][1]).collect();
    let min = eps / 4.0;
    let mut budget = BUDGET;
    let mut unknown = None;
    while let Some(b) = stack.pop() {
        let c = cover(b);
        if c == Cover::Out || holds(b) {
            continue;
        }
        let mid = [0.5 * (b[0][0] + b[0][1]), 0.5 * (b[1][0] + b[1][1])];
        if inside(mid) && fails(mid) {
            return Found::Fails(mid);
        }
        let w = [b[0][1] - b[0][0], b[1][1] - b[1][0]];
        if w[0].max(w[1]) <= min {
            if c == Cover::In {
                unknown.get_or_insert(mid);
            }
            continue;
        }
        budget = match budget.checked_sub(1) {
            Some(n) => n,
            None => return Found::Unknown(mid),
        };
        let k = usize::from(w[1] > w[0]);
        let (mut lo, mut hi) = (b, b);
        lo[k][1] = mid[k];
        hi[k][0] = mid[k];
        stack.extend([lo, hi]);
    }
    unknown.map_or(Found::Holds, Found::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Doc, Registry};

    static CORE: Registry = Registry::new(&[]);

    /// A 0.063 in 5052 sheet `w` wide (x) by 120, one 90 degree bend along y
    /// at x = `at`, holes and reliefs given as std 2D fields.
    fn issues(rules: &Rules, src: &str) -> Vec<String> {
        let doc = Doc::load_str_in(&CORE, src, "t.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let Some((_, Value::Vec(s))) = doc.defs.iter().find(|(n, _)| n == "S") else { panic!("no sheet S") };
        let ctx = doc.ctx(&[], 0.).unwrap();
        let Value::Vec(rows) = &s[4] else { panic!() };
        let report = Report {
            thickness_mm: super::super::section::number(&doc.g, &ctx, &s[2]).unwrap(),
            bends: super::super::section::bends(&doc.g, &ctx, rows).unwrap(),
            ..Report::default()
        };
        check(&doc.g, &ctx, s, rules, &report, &crate::brake::tree::Outline::new(&doc.g, &ctx, s, None)).0
    }

    fn sheet(outline: &str, holes: &str, k: &str, bends: &str) -> String {
        format!("(import \"std\")\n(def th 1.6002)\n(def r 0.9906)\n(def S (sheet {outline} (vec {holes}) th {k} (vec {bends})))")
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
        format!("(polygon (vec (vec {x0} {y0}) (vec {x1} {y0}) (vec {x1} {y1}) (vec {x0} {y1})))")
    }

    fn circle(x: f64, y: f64, r: f64) -> String {
        format!("(move (circle-2d {r}) {x} {y} 0)")
    }

    const OSH: fn() -> Rules = Rules::oshcut_5052_063;

    fn bend_at(x: f64) -> String {
        format!("(sheet-bend (vec {x} 0) (vec {x} 120) 90 r)")
    }

    #[test]
    fn clean_bracket_passes_osh_cut() {
        let s = sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &bend_at(30.0));
        assert_eq!(issues(&OSH(), &s), Vec::<String>::new());
    }

    #[test]
    fn stock_radius_and_k_must_match_the_shop() {
        let s = sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.33", "(sheet-bend (vec 30 0) (vec 30 120) 90 1.6)");
        let got = issues(&OSH(), &s);
        assert!(got.iter().any(|m| m.starts_with("Bend 1 has inside radius 1.6000")), "{got:?}");
        assert!(got.iter().any(|m| m.starts_with("Bend 1 uses K-factor 0.33")), "{got:?}");
        // Generic rules: 0.99 mm is under one thickness.
        let s = sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &bend_at(30.0));
        let got = issues(&Rules::default(), &s);
        assert!(got.len() == 1 && got[0].contains("under the 1.600 mm least"), "{got:?}");
    }

    #[test]
    fn short_flange_lacks_die_support() {
        // 4 mm of flange; 8T die needs 6.40 mm.
        let s = sheet(&rect(0.0, 0.0, 34.0, 120.0), "", "0.4", &bend_at(30.0));
        let got = issues(&OSH(), &s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with("Insufficient flange support at bend 1: material reaches only 3.9") && got[0].ends_with("needs 6.40 mm"), "{got:?}");
        // Just enough flange (6.5 mm) is clean.
        let s = sheet(&rect(0.0, 0.0, 36.5, 120.0), "", "0.4", &bend_at(30.0));
        assert_eq!(issues(&OSH(), &s), Vec::<String>::new());
    }

    #[test]
    fn tapered_flange_lacks_support_even_inside_its_bounding_box() {
        let outline = "(polygon (vec (vec 0 0) (vec 80 0) (vec 80 120) (vec 33 120) (vec 33 100) (vec 0 100)))";
        let s = sheet(outline, "", "0.4", "(sheet-bend (vec 30 0) (vec 30 100) 90 r)");
        let got = issues(&OSH(), &s);
        assert!(!got.iter().any(|m| m.starts_with("Insufficient")), "the flange side is full: {got:?}");
        // Now taper the flange side within the support band.
        let outline = "(polygon (vec (vec 0 0) (vec 80 0) (vec 80 100) (vec 34 120) (vec 0 120)))";
        let s = sheet(outline, "", "0.4", &bend_at(30.0));
        let got = issues(&OSH(), &s);
        assert!(got.iter().any(|m| m.starts_with("Insufficient flange support at bend 1")), "{got:?}");
    }

    #[test]
    fn camera_hole_distances_match_osh_cut_answers() {
        // A hole edge 1.47 mm past the zone drew OSH Cut's
        // reduced-support warning; 5.47 mm drew nothing.
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        for (gap, bad) in [(1.47, true), (5.47, false)] {
            let x = 30.0 + half + gap + 1.6;
            let hole = circle(x, 60.0, 1.6);
            let s = sheet(&rect(0.0, 0.0, 80.0, 120.0), &hole, "0.4", &bend_at(30.0));
            let got = issues(&OSH(), &s);
            assert_eq!(got.iter().any(|m| m.starts_with("Hole 1 is 1.4")), bad, "{gap}: {got:?}");
            assert_eq!(got.iter().any(|m| m.starts_with("Insufficient flange support")), bad, "{gap}: {got:?}");
            if !bad {
                assert_eq!(got, Vec::<String>::new());
            }
        }
    }

    #[test]
    fn slot_parallel_to_bend_needs_more_room() {
        // 5 mm past the zone: enough for a round hole (4.0), not a slot (6.4).
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        let x0 = 30.0 + half + 5.0;
        let slot = rect(x0, 40.0, x0 + 3.0, 80.0);
        let round = circle(x0 + 1.5, 60.0, 1.5);
        let mut rules = OSH();
        rules.opening_ratio = 4.0; // keep die support out of this case
        let got = issues(&rules, &sheet(&rect(0.0, 0.0, 80.0, 120.0), &slot, "0.4", &bend_at(30.0)));
        assert!(got.len() == 1 && (got[0].starts_with("Slot 1 is 4.9") || got[0].starts_with("Slot 1 is 5.0")), "{got:?}");
        assert!(got[0].contains("keeps 6.40 mm (4 T)"), "{got:?}");
        assert_eq!(issues(&rules, &sheet(&rect(0.0, 0.0, 80.0, 120.0), &round, "0.4", &bend_at(30.0))), Vec::<String>::new());
    }

    #[test]
    fn cut_clearance_is_typed_and_the_line_is_only_its_display() {
        // The slot case again, read from the typed record rather than the sentence.
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        let x0 = 30.0 + half + 5.0;
        let mut rules = OSH();
        rules.opening_ratio = 4.0;
        let src = sheet(&rect(0.0, 0.0, 80.0, 120.0), &rect(x0, 40.0, x0 + 3.0, 80.0), "0.4", &bend_at(30.0));
        let doc = Doc::load_str_in(&CORE, &src, "t.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let Some((_, Value::Vec(s))) = doc.defs.iter().find(|(n, _)| n == "S") else { panic!("no sheet S") };
        let ctx = doc.ctx(&[], 0.).unwrap();
        let Value::Vec(rows) = &s[4] else { panic!() };
        let report = Report {
            thickness_mm: super::super::section::number(&doc.g, &ctx, &s[2]).unwrap(),
            bends: super::super::section::bends(&doc.g, &ctx, rows).unwrap(),
            ..Report::default()
        };
        let (lines, cuts) = check(&doc.g, &ctx, s, &rules, &report, &crate::brake::tree::Outline::new(&doc.g, &ctx, s, None));
        let [cut] = &cuts[..] else { panic!("{cuts:?}") };
        assert_eq!((cut.kind, cut.cut, cut.bend, cut.required_t), (CutKind::Slot, 1, 1, 4.0));
        // Unrounded: the slot sits 5 mm past the zone, up to the hole bound's resolution.
        assert!((cut.gap_mm - 5.0).abs() < 0.02 && (cut.required_mm - 4.0 * 1.6002).abs() < 1e-12, "{cut:?}");
        assert_eq!(lines, vec![cut.to_string()]);
    }

    #[test]
    fn hole_centred_under_the_bend_line_is_allowed() {
        let s = sheet(&rect(0.0, 0.0, 80.0, 120.0), &circle(30.0, 60.0, 1.0), "0.4", &bend_at(30.0));
        assert_eq!(issues(&OSH(), &s), Vec::<String>::new());
    }

    #[test]
    fn bend_ending_in_material_needs_relief() {
        // A flange x < 30 along y = 0..60; the base x > 30 runs on to y = 120.
        let l = "(polygon (vec (vec 0 0) (vec 80 0) (vec 80 120) (vec 30 120) (vec 30 60) (vec 0 60)))";
        let flange = "(sheet-bend (vec 30 0) (vec 30 60) 90 r)";
        let got = issues(&OSH(), &sheet(l, "", "0.4", flange));
        assert!(got.len() == 1 && got[0].starts_with("Bend 1 ends in material"), "{got:?}");
        // A relief T wide and T + R past the zone into the base clears it.
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        let deep = 30.0 + half + 1.6002 + 0.9906 + 0.05;
        let relief = rect(28.0, 60.0, deep, 61.65);
        assert_eq!(issues(&OSH(), &sheet(l, &relief, "0.4", flange)), Vec::<String>::new());
        // A relief too shallow still fails.
        let relief = rect(28.0, 60.0, deep - 1.0, 61.65);
        let got = issues(&OSH(), &sheet(l, &relief, "0.4", flange));
        assert!(got.len() == 1 && got[0].starts_with("Bend 1 ends in material"), "{got:?}");
    }

    #[test]
    fn bends_too_close_in_either_order() {
        let two = format!("{} {}", bend_at(30.0), "(sheet-bend (vec 36 0) (vec 36 120) 90 r)");
        let got = issues(&OSH(), &sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &two));
        assert!(got.iter().any(|m| m.starts_with("Bends 1 and 2 are 6.00 mm apart")), "{got:?}");
        let two = format!("{} {}", bend_at(30.0), "(sheet-bend (vec 45 0) (vec 45 120) 90 r)");
        assert_eq!(issues(&OSH(), &sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &two)), Vec::<String>::new());
    }

    #[test]
    fn a_web_under_what_any_die_needs_is_too_close() {
        // The m07 shroud's U: 0.063 in 5052, R 0.9906, 12.80 mm (8T) die. Any die of that opening needs 7.74 mm of
        // flat beside the second bend at 45 degrees of its stroke (sharp shoulders; the modeled die needs 7.90),
        // though V/2 is only 6.40. A web of 7.30 mm fails in either order; 7.80 does not.
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        let least = super::super::sweep::support_least(0.9906, 2.0 * half, 1.6002, 8.0 * 1.6002, 90.0);
        assert!((7.74..7.75).contains(&least), "{least}");
        let two = |web: f64| format!("{} (sheet-bend (vec {x} 0) (vec {x} 120) 90 r)", bend_at(30.0), x = 30.0 + web + half);
        let got = issues(&OSH(), &sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &two(7.30)));
        assert!(
            got.iter()
                .any(|m| m.starts_with("Bends 1 and 2 are 8.58 mm apart: whichever is bent second has 7.30 mm of flat on the die, under the 7.74 mm the 12.80 mm V-die needs")),
            "{got:?}"
        );
        assert_eq!(issues(&OSH(), &sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", &two(7.80))), Vec::<String>::new());
    }

    /// The plane turned 30 degrees about (10, -20): what the checks on a bend
    /// along Y say, they must say of the same part at an angle.
    fn turn([x, y]: [f64; 2]) -> [f64; 2] {
        let (s, c) = 30f64.to_radians().sin_cos();
        [10.0 + c * (x - 10.0) - s * (y + 20.0), -20.0 + s * (x - 10.0) + c * (y + 20.0)]
    }

    fn poly(turned: bool, pts: &[[f64; 2]]) -> String {
        let pts: String = pts.iter().map(|&p| if turned { turn(p) } else { p }).map(|[x, y]| format!(" (vec {x} {y})")).collect();
        format!("(polygon (vec{pts}))")
    }

    fn bend(turned: bool, a: [f64; 2], b: [f64; 2]) -> String {
        let [a, b] = [a, b].map(|p| if turned { turn(p) } else { p });
        format!("(sheet-bend (vec {} {}) (vec {} {}) 90 r)", a[0], a[1], b[0], b[1])
    }

    fn quad(x0: f64, y0: f64, x1: f64, y1: f64) -> [[f64; 2]; 4] {
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    /// The findings, without the places they name.
    fn kinds(got: &[String]) -> Vec<&str> {
        got.iter().map(|m| m.split(" near (").next().unwrap().split(" (missing").next().unwrap()).collect()
    }

    #[test]
    fn a_turned_part_gets_the_findings_of_the_part_along_y() {
        let half = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);
        let deep = 30.0 + half + 1.6002 + 0.9906 + 0.05;
        let l = [[0.0, 0.0], [80.0, 0.0], [80.0, 120.0], [30.0, 120.0], [30.0, 60.0], [0.0, 60.0]];
        let full = ([30.0, 0.0], [30.0, 120.0]);
        let flange = ([30.0, 0.0], [30.0, 60.0]);
        // (outline, relief cut, bends, what the part along Y says)
        let cases: [(&[[f64; 2]], Option<[[f64; 2]; 4]>, &[([f64; 2], [f64; 2])], &[&str]); 10] = [
            (&quad(0.0, 0.0, 80.0, 120.0), None, &[full], &[]),
            (&quad(0.0, 0.0, 34.0, 120.0), None, &[full], &["Insufficient flange support at bend 1: material reaches only 3.9"]),
            (&quad(0.0, 0.0, 36.5, 120.0), None, &[full], &[]),
            (&[[0.0, 0.0], [80.0, 0.0], [80.0, 100.0], [34.0, 120.0], [0.0, 120.0]], None, &[full], &["Insufficient flange support at bend 1"]),
            (&l, None, &[flange], &["Bend 1 ends in material"]),
            (&l, Some(quad(28.0, 60.0, deep, 61.65)), &[flange], &[]),
            (&l, Some(quad(28.0, 60.0, deep - 1.0, 61.65)), &[flange], &["Bend 1 ends in material"]),
            // Material both sides past the end: the cut reaches behind the zone only for
            // the bend drawn so that x < 30 folds.
            (&quad(0.0, 0.0, 80.0, 120.0), Some(quad(28.0, 60.0, deep, 61.65)), &[flange], &[]),
            (&quad(0.0, 0.0, 80.0, 120.0), Some(quad(28.0, 60.0, deep, 61.65)), &[(flange.1, flange.0)], &["Bend 1 ends in material"]),
            (&quad(0.0, 0.0, 80.0, 120.0), None, &[full, ([36.0, 0.0], [36.0, 120.0])], &["Bends 1 and 2 are 6.00 mm apart"]),
        ];
        for (n, (outline, relief, bends, want)) in cases.into_iter().enumerate() {
            let mut said = Vec::new();
            for turned in [false, true] {
                let holes = relief.map(|r| poly(turned, &r)).unwrap_or_default();
                let bends: String = bends.iter().map(|&(a, b)| bend(turned, a, b) + " ").collect();
                let got = issues(&OSH(), &sheet(&poly(turned, outline), &holes, "0.4", &bends));
                assert_eq!(got.len(), want.len(), "case {n} turned {turned}: {got:?}");
                assert!(got.iter().zip(want).all(|(m, w)| m.starts_with(w)), "case {n} turned {turned}: {got:?}");
                said.push(kinds(&got).into_iter().map(|k| k.split(" only ").next().unwrap().to_string()).collect::<Vec<_>>());
            }
            assert_eq!(said[0], said[1], "case {n}");
        }
    }

    /// std's skew strip, examples/sheet-metal.ink: 100 x 30, bent along
    /// x = 40 + y / 3, the edges squared to the bend 8 mm either side of it.
    const SQUARED: &str = "(polygon (vec (vec 0 0) (vec 30 0) (vec 33.41054 5.52982) (vec 48.58946 0.47018) (vec 55 0) (vec 100 0) (vec 100 30) (vec 65 30) (vec 56.58946 24.47018) (vec 41.41054 29.52982) (vec 35 30) (vec 0 30)))";

    #[test]
    fn oblique_bend_drawn_past_squared_edges_is_clean() {
        // The line leaves the outline at (41, 3) and (49, 27); the rest is air.
        // The hole at (80, 15) is 33 mm from the line, inside its bounding box.
        let got = issues(&OSH(), &sheet(SQUARED, &circle(80.0, 15.0, 2.5), "0.4", "(sheet-bend (vec 50 30) (vec 40 0) 90 r)"));
        assert_eq!(got, Vec::<String>::new());
        // A 20 mm die wants 10 mm either side; the squared cuts give 8.
        let mut wide = OSH();
        wide.opening_mm = Some(20.0);
        let got = issues(&wide, &sheet(SQUARED, "", "0.4", "(sheet-bend (vec 50 30) (vec 40 0) 90 r)"));
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|m| m.starts_with("Insufficient flange support at bend 1: material reaches only 8.0")), "{got:?}");
    }

    #[test]
    fn edge_meeting_an_oblique_bend_at_an_angle_tapers_its_support() {
        // The same line across the plain strip: each edge meets it at 71.6
        // degrees, so on one side of each end the flange tapers to nothing.
        let strip = rect(0.0, 0.0, 100.0, 30.0);
        let got = issues(&OSH(), &sheet(&strip, "", "0.4", "(sheet-bend (vec 51 33) (vec 39 -3) 90 r)"));
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|m| m.starts_with("Insufficient flange support at bend 1: material reaches only 0.")), "{got:?}");
        // Stopped on the edges themselves, the corners past its ends would not roll.
        let got = issues(&OSH(), &sheet(&strip, "", "0.4", "(sheet-bend (vec 50 30) (vec 40 0) 90 r)"));
        assert_eq!(got.iter().filter(|m| m.starts_with("Bend 1 ends in material")).count(), 2, "{got:?}");
        // Off the sheet altogether there is nothing to check.
        let got = issues(&OSH(), &sheet(&strip, "", "0.4", "(sheet-bend (vec 150 30) (vec 140 0) 90 r)"));
        assert!(got.len() == 1 && got[0].starts_with("Unverified: bend 1 crosses no material"), "{got:?}");
    }

    #[test]
    fn holes_and_crossing_bends_at_an_angle_are_unverified() {
        let line = "(sheet-bend (vec 50 30) (vec 40 0) 90 r)";
        // A hole 2 mm clear of the zone: missing die support is proven, its clearance is not judged.
        let got = issues(&OSH(), &sheet(SQUARED, &circle(50.0, 15.0, 1.0), "0.4", line));
        assert!(got.iter().any(|m| m.starts_with("Unverified: hole 1 is near bend 1")), "{got:?}");
        assert!(got.iter().any(|m| m.starts_with("Insufficient flange support at bend 1")), "{got:?}");
        assert!(!got.iter().any(|m| m.starts_with("Hole") || m.starts_with("Slot")), "{got:?}");
        // A second bend along X that starts 3.8 mm from the first one's line, under its die.
        let got = issues(&OSH(), &sheet(SQUARED, "", "0.4", "(sheet-bend (vec 40 0) (vec 50 30) 90 r) (sheet-bend (vec 49 15) (vec 100 15) 90 r)"));
        assert!(got.iter().any(|m| m.starts_with("Unverified: bend 2's zone runs under the die of bend 1")), "{got:?}");
        // One 20 mm away along X, clear of it, adds nothing; nor does the oblique one to it.
        let far = "(sheet-bend (vec 80 30) (vec 80 0) 90 r)";
        assert_eq!(issues(&OSH(), &sheet(SQUARED, "", "0.4", &format!("{line} {far}"))), Vec::<String>::new());
    }

    #[test]
    fn unsupported_geometry_is_unverified_not_failed() {
        let hem = "(sheet-hem (vec 70 0) (vec 70 120) 180 0)";
        let got = issues(&OSH(), &sheet(&rect(0.0, 0.0, 80.0, 120.0), "", "0.4", hem));
        assert!(got.iter().all(|m| m.starts_with("Unverified:")) && !got.is_empty(), "{got:?}");
    }
}
