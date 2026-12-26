//! Native press-brake planning. Preserve the original bend numbers even
//! though the section is sorted across the blank and the press order may
//! differ from both. All lengths in mm, turns in degrees.
mod polygon;
mod rules;
mod section;
mod solid;
mod sweep;
mod tree;

use crate::{Body, Ctx, Graph, Value};
pub use rules::{CutClearance, CutKind, Rules, shop_alloy};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Geometry and assumptions shared by check and the drawing package.
pub const TOOLING: &str = "Wilson 61228010 straight and 61086010 gooseneck, R1 mm. Nominal 30° V (Wila OZU), 55 mm high, 40 mm min body (8 mm min lands). Free flange margin 0.5 mm. Assumed 88×80 mm punch clamp, 200 mm upper ram and 200 mm lower bed envelopes. Segmented punches span exactly the marked bend.";

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    StraightLeft,
    StraightRight,
    GooseneckLeft,
    GooseneckRight,
}

impl Tool {
    // The solver's left points toward decreasing X or Y. Report neck
    // clearance looking along the directed mark, also on placed drawings.
    fn along(self, b: &Bend) -> Self {
        if b.to[0] > b.from[0] || b.to[1] < b.from[1] {
            match self {
                Self::StraightLeft => Self::StraightRight,
                Self::StraightRight => Self::StraightLeft,
                Self::GooseneckLeft => Self::GooseneckRight,
                Self::GooseneckRight => Self::GooseneckLeft,
            }
        } else {
            self
        }
    }
}

impl std::fmt::Display for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::StraightLeft => "STRAIGHT L",
            Self::StraightRight => "STRAIGHT R",
            Self::GooseneckLeft => "GOOSENECK L",
            Self::GooseneckRight => "GOOSENECK R",
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Bend {
    pub bend: usize,
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub angle_deg: f64,
    pub direction: &'static str,
    pub inside_radius_mm: f64,
    pub allowance_mm: f64,
    pub k_factor: f64,
    #[serde(skip)]
    tab: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub bend: usize,
    /// Relief side looking from the mark’s start to its end.
    pub tool: Tool,
    /// A punch cut to the marked span. The die is continuous.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub segmented: bool,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.segmented {
            f.write_str("SEGMENTED ")?;
        }
        self.tool.fmt(f)
    }
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Report {
    /// Whose limits judged it (`Rules::name`).
    pub rules: &'static str,
    pub thickness_mm: f64,
    pub opening_mm: f64,
    pub bends: Vec<Bend>,
    pub steps: Vec<Step>,
    pub issues: Vec<String>,
    /// The cutout-near-bend findings among `issues`, typed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut_clearances: Vec<rules::CutClearance>,
}

/// Whether a `Report::issues` line is a finding: one a made part has. The others say what was
/// not established: an `Unverified:` gap, and the strokes ("Bend 2 after [1], STRAIGHT L:
/// collision, flange 1 vs ...") that witness why no sequence was found, the finding or gap
/// before them.
pub fn is_finding(issue: &str) -> bool {
    let witness = issue.starts_with("Bend ") && issue.contains(" after [");
    !(issue.starts_with("Unverified:") || witness)
}

impl Report {
    /// A complete nominal tooling sequence with no design-rule findings.
    /// This does not certify a machine setup or part extraction.
    pub fn clear(&self) -> bool {
        !self.steps.is_empty() && self.steps.len() == self.bends.len() && self.issues.is_empty()
    }
}

#[derive(Clone, Copy, Debug)]
struct Fold {
    id: usize,
    x: f64,
    angle: f64,
    radius: f64,
    allowance: f64,
}

#[derive(Debug)]
struct Strip {
    thickness: f64,
    length: f64,
    /// Lost at either end on the shortest section, for die support.
    corner: f64,
    bends: Vec<Fold>,
    opening: f64,
    /// The rules name the shop's tooling radius (`Rules::inside_radius`): what its punch forms is said, not read
    /// from the punch drawing's nose.
    named_radius: bool,
}

#[derive(Clone, Debug)]
struct Hit {
    flange: usize,
    obstacle: String,
    uncertain: bool,
    /// About the flat stock and the bend as drawn (too little flat for any die, a nose larger than the radius),
    /// not the collision envelope: a hole filled in the envelope or a polygon narrower than its strip cannot
    /// make it wrong.
    stock: bool,
}

fn stated_material(body: &Body) -> Option<&str> {
    body.attrs.iter().find_map(|(k, v)| match v {
        Value::Str(m) if k == "material" => Some(m.as_str()),
        _ => None,
    })
}

/// Returns None for a body without native bend data, including unbent stock.
pub fn plan(g: &Graph, ctx: &Ctx, body: &Body, rules: &Rules) -> Option<Report> {
    let sheet = body.sheet.as_ref()?;
    let Value::Vec(rows) = sheet.get(4)? else { return None };
    if rows.is_empty() {
        return None;
    }
    let mut report = Report { rules: rules.name, ..Report::default() };
    let (Some(thickness), Some(bends)) = (section::number(g, ctx, sheet.get(2)?), section::bends(g, ctx, rows)) else {
        report.issues.push("Unverified: bend geometry and stock must be fixed at load time".into());
        return Some(report);
    };
    report.bends = bends;
    report.thickness_mm = thickness;
    let shop = if rules.by_stock { Rules::for_stock(stated_material(body), &report) } else { None };
    let rules = &shop.map_or_else(|| rules.clone(), |shop| Rules { opening_mm: rules.opening_mm, ..shop });
    report.rules = rules.name;
    report.opening_mm = rules.opening_mm.unwrap_or(thickness * rules.opening_ratio);
    if !report.opening_mm.is_finite() || report.opening_mm <= 0. {
        report.issues.push("Invalid V-die opening".into());
        return Some(report);
    }
    let outline = tree::Outline::new(g, ctx, sheet, body.sheet_outline.as_ref());
    (report.issues, report.cut_clearances) = rules::check(g, ctx, sheet, rules, &report, &outline);
    // Told only the generic least radius, a designer would bend away from the one this sheet's shop forms.
    if rules.by_stock
        && let Some(shop) = Rules::for_gauge(stated_material(body), thickness)
        && let Some(r) = shop.inside_radius
    {
        for issue in report.issues.iter_mut().filter(|i| i.contains(" has inside radius ")) {
            issue.push_str(&format!("; {} tooling forms {r:.4} mm", shop.name));
        }
    }
    if report.bends.iter().any(|b| b.angle_deg >= 180. || b.inside_radius_mm <= 0.) {
        report.issues.push("Unverified: hems and closed bends need a separate forming operation".into());
    } else if report.bends.len() > 63 {
        report.issues.push("Unverified: more than 63 bends".into());
    } else if let Some(strip) = section::strip(g, ctx, sheet, &report, &outline) {
        Blank::Strip(Strip { named_radius: rules.inside_radius.is_some(), ..strip }).sequence(&mut report);
    } else {
        // Axis-aligned profiles retain their exact half-plane fields.
        // Oblique native polygons retain their pre-lowering vertices.
        let tree = match body.sheet_outline.as_ref() {
            Some(crate::model::SheetOutline::Oblique(points)) if report.bends.iter().all(|b| !b.tab) => {
                let mut marks = report.bends.clone();
                polygon::split(g, ctx, sheet, points, &mut marks).inspect(|_| report.bends = marks)
            }
            _ => tree::build(g, ctx, sheet, &report, outline),
        };
        match tree {
            Ok(tree) => {
                let filled = !tree.rounds.is_empty() || matches!(sheet.get(1),Some(Value::Vec(holes)) if !holes.is_empty());
                Blank::Panels(tree, filled, rules.inside_radius.is_some()).sequence(&mut report)
            }
            Err(issue) => report.issues.push(issue),
        }
    }
    Some(report)
}

const TOOLS: [Tool; 4] = [Tool::StraightRight, Tool::StraightLeft, Tool::GooseneckLeft, Tool::GooseneckRight];

enum Blank {
    Strip(Strip),
    /// The faces, whether interior holes were filled in them, and `Strip::named_radius`.
    Panels(tree::Tree, bool, bool),
}

impl Blank {
    fn sequence(&self, report: &mut Report) {
        let mut path = Vec::new();
        // First try all-straight orders. A gooseneck should not be prescribed
        // simply because an inconvenient order happened to be tried first.
        let mut sweeps = HashMap::new();
        for tools in [&TOOLS[..2], &TOOLS[..]] {
            let mut search = Search { sweeps: &mut sweeps, blank: self, report, tools, dead: HashSet::new(), budget: 4096, uncertain: false, witness: None };
            if search.visit(0, &mut path) {
                if matches!(self, Self::Panels(..)) {
                    path.reverse();
                }
                report.steps = path;
                return;
            }
            if tools.len() == 2 {
                continue;
            }
            let Search { budget, uncertain, witness, .. } = search;
            report.issues.push(
                if budget == 0 {
                    "Unverified: bend search budget exhausted"
                } else if uncertain {
                    "Unverified: could not establish clearance for a complete sequence"
                } else {
                    "No collision-free sequence with the modeled punches and V-die"
                }
                .into(),
            );
            if let Some((_, hits)) = witness {
                report.issues.extend(hits);
            }
        }
    }
}

struct Search<'a> {
    sweeps: &'a mut HashMap<(u64, usize, Tool), Result<bool, Hit>>,
    blank: &'a Blank,
    report: &'a Report,
    tools: &'a [Tool],
    dead: HashSet<u64>,
    budget: usize,
    uncertain: bool,
    witness: Option<(usize, Vec<String>)>,
}

impl Search<'_> {
    // Every completed bend fixes a relative transform between adjacent panels.
    // Re-clamping on the next line erases the path taken to this subset.
    fn visit(&mut self, visited: u64, path: &mut Vec<Step>) -> bool {
        if path.len() == self.report.bends.len() {
            return true;
        }
        if self.dead.contains(&visited) {
            return false;
        }
        let mut blocked = Vec::new();
        let mut advanced = false;
        for i in 0..self.report.bends.len() {
            let id = match self.blank {
                Blank::Strip(strip) => strip.bends[i].id,
                Blank::Panels(..) => i + 1,
            };
            let bit = 1 << i;
            if visited & bit != 0 {
                continue;
            }
            // A box with trapped returns often has no possible last stroke.
            // Search from the formed end, still testing each stroke forward.
            let done = match self.blank {
                Blank::Strip(_) => visited,
                Blank::Panels(..) => ((1u64 << self.report.bends.len()) - 1) & !(visited | bit),
            };
            let mut chosen = None;
            // An unresolved tool does not make this transition uncertain
            // if a different tool demonstrably reaches the same state.
            let mut unresolved = false;
            for &tool in self.tools {
                if self.budget == 0 {
                    return false;
                }
                self.budget -= 1;
                let result = self
                    .sweeps
                    .entry((done, i, tool))
                    .or_insert_with(|| match self.blank {
                        Blank::Strip(strip) => sweep::sweep(strip, done, i, tool).map(|()| false),
                        Blank::Panels(tree, filled, named) => sweep::spatial::sweep(tree, self.report, done, i, tool, *named).map_err(|mut hit| {
                            // Interior holes and partial cells at rounds are filled in the collision envelope.
                            // A hit can therefore be inconclusive.
                            hit.uncertain |= *filled && !hit.stock;
                            hit
                        }),
                    })
                    .clone();
                let tool = match self.blank {
                    Blank::Strip(_) => tool.along(&self.report.bends[id - 1]),
                    Blank::Panels(..) => tool,
                };
                match result {
                    Ok(segmented) => {
                        chosen.get_or_insert(Step { bend: id, tool, segmented });
                        if !segmented {
                            chosen = Some(Step { bend: id, tool, segmented });
                            break;
                        }
                    }
                    Err(hit) => {
                        unresolved |= hit.uncertain;
                        if self.tools.len() > 2 && !advanced {
                            let earlier: Vec<_> = match self.blank {
                                Blank::Strip(_) => path.iter().map(|s| s.bend).collect(),
                                Blank::Panels(..) => (0..self.report.bends.len()).filter(|j| done >> j & 1 == 1).map(|j| j + 1).collect(),
                            };
                            let what = if hit.uncertain { "clearance unresolved" } else { "collision" };
                            blocked.push(format!("Bend {} after {earlier:?}, {tool}: {what}, flange {} vs {}", id, hit.flange + 1, hit.obstacle));
                        }
                    }
                }
            }
            if let Some(step) = chosen {
                advanced = true;
                path.push(step);
                if self.visit(visited | bit, path) {
                    return true;
                }
                path.pop();
            } else {
                self.uncertain |= unresolved;
            }
        }
        if !advanced && self.witness.as_ref().is_none_or(|(depth, _)| path.len() > *depth) {
            self.witness = Some((path.len(), blocked));
        }
        self.dead.insert(visited);
        false
    }
}

/// Report a sheet once even when the document has both a flat and a fold.
/// Only the shared native value identifies them, never equality of shape. The material can pick the rules,
/// so two bodies whose materials pick differently are both reported, and one that states no material leaves
/// the sheet to one that does.
pub fn plans<'a>(doc: &'a crate::Doc, ctx: &Ctx, rules: &Rules, imports: bool) -> std::collections::BTreeMap<&'a str, Report> {
    use rayon::prelude::*;
    let mut seen = HashSet::new();
    let sheet = |b: &Body| b.sheet.as_ref().map(std::sync::Arc::as_ptr);
    let excluded = if imports { Vec::new() } else { doc.imported_files() };
    let own: Vec<&'a Body> = doc.bodies.iter().filter(|b| b.sheet.is_some() && !excluded.contains(&b.file.as_ref())).collect();
    let stated: HashSet<_> = own.iter().filter(|b| stated_material(b).is_some()).map(|b| sheet(b)).collect();
    let bodies: Vec<&'a Body> = own
        .into_iter()
        .filter(|b| stated_material(b).is_some() || !stated.contains(&sheet(b)))
        .filter(|b| seen.insert((sheet(b), stated_material(b).is_some_and(shop_alloy))))
        .collect();
    let g = &doc.g;
    bodies.into_par_iter().filter_map(|body| Some((body.name.as_str(), plan(g, ctx, body, rules)?))).collect()
}
