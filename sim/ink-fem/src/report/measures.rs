use super::{Subject, unbounded};
use crate::cells::{K, MAX_DEPTH, THIN};
use crate::octree::Grid;
use crate::surface::{Facet, Patch, SPLIT_BLOCK};
use ink_core::hash::FxMap;
use ink_core::{V3, v3};

pub(crate) const PRESSURE_COVERAGE_LIMIT: f64 = 0.03;

/// Facets' and lines' sum |n_a| dA over the region, compared per patch and its neighbours
/// against 3 sigma of the line count's noise plus rim rounding, over the axes together and
/// along each: a facet bevelled across a rim adds on one axis what the region lost on another.
/// An axis alone is held to the noise of all three, as a rim's rounding can move between them.
#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SurfaceMeasure {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub(crate) subject: Option<Subject>,
    pub covered: f64,
    pub lines: f64,
    pub uncertainty: f64,
    pub shortfall: f64,
    #[serde(default)]
    pub excess: f64,
    #[serde(default)]
    pub(crate) unused_pressure: bool,
    #[serde(default)]
    pub spread: V3,
}

#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Footprint {
    pub lo: V3,
    pub hi: V3,
    pub at: V3,
    pub volume: f64,
    pub area: f64,
    pub pressure: Option<[f64; 3]>,
    /// Side of the coarsest cell carrying this load, including local refinement.
    #[serde(default)]
    pub load_cell: f64,
}

#[derive(Clone)]
pub(crate) struct Gather {
    lo: V3,
    hi: V3,
    w: f64,
    wp: V3,
    pub(crate) volume: f64,
    pub(crate) area: f64,
    pressure: Option<[f64; 3]>,
}

impl Gather {
    pub(crate) fn new() -> Gather {
        Gather { lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3], w: 0.0, wp: [0.0; 3], volume: 0.0, area: 0.0, pressure: None }
    }
    pub(crate) fn reach(&mut self, p: V3) {
        for a in 0..3 {
            self.lo[a] = self.lo[a].min(p[a]);
            self.hi[a] = self.hi[a].max(p[a]);
        }
    }
    pub(crate) fn cell(&mut self, centre: V3, size: f64) {
        self.reach(centre.map(|c| c - 0.5 * size));
        self.reach(centre.map(|c| c + 0.5 * size));
    }
    pub(crate) fn weigh(&mut self, p: V3, w: f64) {
        self.w += w;
        for a in 0..3 {
            self.wp[a] += w * p[a];
        }
    }
    pub(crate) fn press(&mut self, p: V3, pressure: f64, patch: f64, force: f64) {
        self.reach(p);
        self.weigh(p, force);
        self.area += patch;
        let [lo, hi, sum] = self.pressure.get_or_insert([f64::INFINITY, f64::NEG_INFINITY, 0.0]);
        (*lo, *hi, *sum) = (lo.min(pressure), hi.max(pressure), *sum + pressure * patch);
    }
    pub(crate) fn merge(&mut self, other: &Gather) {
        for a in 0..3 {
            self.lo[a] = self.lo[a].min(other.lo[a]);
            self.hi[a] = self.hi[a].max(other.hi[a]);
            self.wp[a] += other.wp[a];
        }
        self.w += other.w;
        self.volume += other.volume;
        self.area += other.area;
        if let Some([olo, ohi, osum]) = other.pressure {
            let [lo, hi, sum] = self.pressure.get_or_insert([f64::INFINITY, f64::NEG_INFINITY, 0.0]);
            (*lo, *hi, *sum) = (lo.min(olo), hi.max(ohi), *sum + osum);
        }
    }
    pub(crate) fn footprint(self, (part_lo, part_hi): (V3, V3)) -> Option<Footprint> {
        if (0..3).any(|a| !(self.lo[a] <= self.hi[a] && part_lo[a] <= part_hi[a])) {
            return None;
        }
        let lo: V3 = std::array::from_fn(|a| self.lo[a].clamp(part_lo[a], part_hi[a]));
        let hi: V3 = std::array::from_fn(|a| self.hi[a].clamp(part_lo[a], part_hi[a]));
        let at = if self.w > 0.0 { self.wp.map(|v| v / self.w) } else { std::array::from_fn(|a| 0.5 * (lo[a] + hi[a])) };
        let pressure = self.pressure.map(|[l, h, sum]| [l, if self.area > 0.0 { sum / self.area } else { 0.0 }, h]);
        Some(Footprint { lo, hi, at, volume: self.volume, area: self.area, pressure, load_cell: 0.0 })
    }
}

pub fn spread_of(pts: impl Iterator<Item = (V3, f64)>) -> V3 {
    let mut all = Coverage::default();
    pts.for_each(|(p, a)| all.weigh(p, a));
    all.spread()
}

/// What a surface integral took, by patch of the surface: its area as lines along each axis see it.
#[derive(Default)]
pub(crate) struct Coverage {
    by: FxMap<[i64; 3], V3>,
    area: f64,
    first: V3,
    second: V3,
}

impl Coverage {
    /// The patch of the material `p` lies on, its surface facing `n`.
    fn patch(grid: &Grid, p: V3, n: V3) -> [i64; 3] {
        std::array::from_fn(|a| ((p[a] - 1e-6 * grid.h * n[a] - grid.origin[a]) / grid.h).floor() as i64).map(|x| x.div_euclid(SPLIT_BLOCK))
    }

    /// An integral's sample at `p` on a facet facing `n`. One that takes load away is negative. Facets leave
    /// a curved wall by a hair, so where that could cross into the next patch, `wall` puts it back.
    pub(crate) fn add(&mut self, grid: &Grid, p: V3, n: V3, area: f64, wall: impl Fn(V3) -> V3) {
        let side = SPLIT_BLOCK as f64 * grid.h;
        let beside = (0..3).any(|a| {
            let t = (p[a] - grid.origin[a]) / side;
            (t - t.round()).abs() * side < 0.1 * grid.h
        });
        self.at(Self::patch(grid, if beside { wall(p) } else { p }, n), n.map(|x| area * x.abs()));
        self.weigh(p, area);
    }

    /// Shares of facets, spread evenly over each.
    pub(crate) fn facets(grid: &Grid, all: &[(Facet, f64)]) -> Self {
        let mut out = Self::default();
        all.iter().for_each(|(f, share)| out.facet(grid, f, *share));
        out
    }

    fn facet(&mut self, grid: &Grid, f: &Facet, share: f64) {
        self.weigh(f.at, f.area * share);
        let ps = f.corners.map(|c| Self::patch(grid, c, f.normal));
        if ps.iter().all(|p| *p == ps[0]) {
            return self.at(ps[0], v3::scale(f.axial(), share));
        }
        let [a, b]: [[i64; 3]; 2] = [i64::min, i64::max].map(|f| std::array::from_fn(|k| f(f(ps[0][k], ps[1][k]), ps[2][k])));
        for x in a[0]..=b[0] {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    let q = [x, y, z];
                    let (lo, hi) = (grid.pos(q.map(|v| v * SPLIT_BLOCK)), grid.pos(q.map(|v| (v + 1) * SPLIT_BLOCK)));
                    for piece in f.clipped(lo, hi).iter().filter(|piece| Self::patch(grid, piece.at, piece.normal) == q) {
                        self.at(q, v3::scale(piece.axial(), share));
                    }
                }
            }
        }
    }

    pub(crate) fn merge(&mut self, other: Coverage) {
        let mut by: Vec<_> = other.by.into_iter().collect();
        by.sort_unstable_by_key(|b| b.0);
        by.into_iter().for_each(|(k, v)| self.at(k, v));
        self.area += other.area;
        self.first = v3::add(self.first, other.first);
        self.second = v3::add(self.second, other.second);
    }

    fn at(&mut self, patch: [i64; 3], seen: V3) {
        let e = self.by.entry(patch).or_default();
        *e = v3::add(*e, seen);
    }

    fn weigh(&mut self, p: V3, area: f64) {
        self.area += area;
        self.first = v3::add(self.first, v3::scale(p, area));
        self.second = v3::add(self.second, p.map(|x| area * x * x));
    }

    /// How far it reaches about its middle along each axis.
    fn spread(&self) -> V3 {
        if self.area <= 0.0 {
            return [0.0; 3];
        }
        std::array::from_fn(|k| (self.second[k] / self.area - (self.first[k] / self.area).powi(2)).max(0.0).sqrt())
    }
}

impl SurfaceMeasure {
    pub(crate) fn of(name: &str, kind: &str, subject: Option<Subject>, covered: &Coverage, lines: Vec<([i64; 3], Patch)>) -> SurfaceMeasure {
        let mut facets: Vec<([i64; 3], V3)> = covered.by.iter().map(|(k, v)| (*k, *v)).collect();
        facets.sort_unstable_by_key(|f| f.0);
        let mut per: std::collections::HashMap<[i64; 3], [V3; 3]> = std::collections::HashMap::new();
        for (k, c) in &facets {
            let e = per.entry(*k).or_default();
            e[0] = v3::sub(e[0], *c);
        }
        for (k, p) in &lines {
            let e = per.entry(*k).or_default();
            *e = [v3::add(e[0], p.lines), v3::add(e[1], p.var), v3::add(e[2], p.rim)];
        }
        let sum = |a: [V3; 3], b: &[V3; 3]| std::array::from_fn(|k| v3::add(a[k], b[k]));
        // Summed in the patches' order, not the map's: the same solve must read the same.
        let mut whole = lines.iter().fold([[0.0; 3]; 3], |a, (_, p)| sum(a, &[p.lines, p.var, p.rim]));
        whole[0] = facets.iter().fold(whole[0], |a, f| v3::sub(a, f.1));
        let total: f64 = facets.iter().map(|f| f.1.iter().sum::<f64>()).sum();
        let all: f64 = lines.iter().map(|l| l.1.lines.iter().sum::<f64>()).sum();
        let noise = |[_, var, rim]: [V3; 3]| rim.iter().sum::<f64>() + 3.0 * var.iter().sum::<f64>().sqrt();
        let beyond = |e: [V3; 3], direction: f64, axes: V3| direction * v3::dot(e[0], axes) - noise(e);
        let worst = |direction: f64| {
            let most = [[1.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].into_iter().fold(0.0, |most: f64, axes| {
                let near = per.iter().filter(|(_, e)| beyond(**e, direction, axes) > 0.0).map(|(k, _)| {
                    let around = (0..27).filter_map(|d| per.get(&[k[0] + d % 3 - 1, k[1] + d / 3 % 3 - 1, k[2] + d / 9 - 1])).fold([[0.0; 3]; 3], sum);
                    beyond(around, direction, axes)
                });
                near.fold(most.max(beyond(whole, direction, axes)), f64::max)
            });
            // Faces along the grid count exactly, but the two sums still round.
            if most > 1e-9 * (total + all) { most } else { 0.0 }
        };
        let uncertainty = noise(whole);
        let shortfall = worst(1.0);
        let excess = if matches!(kind, "load" | "convection") { worst(-1.0) } else { 0.0 };
        SurfaceMeasure {
            name: name.into(),
            kind: kind.into(),
            subject,
            covered: total,
            lines: all,
            uncertainty,
            shortfall,
            excess,
            unused_pressure: false,
            spread: covered.spread(),
        }
    }

    pub(crate) fn rename(&mut self, loads: &[&str], fixes: &[&str]) {
        if let Some(name) = self.subject.and_then(|s| s.resolve(loads, fixes)) {
            self.name = name.to_string();
        }
    }

    pub fn unseen(&self) -> Option<String> {
        if self.unused_pressure {
            return None;
        }
        let discrepancy = if self.excess > self.shortfall {
            if self.kind == "convection" {
                format!("counted {:.4} mm2 more than the line survey allows", self.excess)
            } else {
                format!("covered {:.4} mm2 beyond the pressure region", self.excess)
            }
        } else if self.shortfall > 0.0 {
            format!("missed {:.4} mm2 of the region", self.shortfall)
        } else {
            return None;
        };
        Some(format!(
            "{} '{}' acts on {:.4} mm2 of the surface in its region (measured along the axes), where lines through the cells cross {:.4} mm2 \
             of it, to {:.4}: its integral over the surface {discrepancy}. Refine (res r) across the region's rim",
            self.kind, self.name, self.covered, self.lines, self.uncertainty
        ))
    }
}

/// Linear buckling: K phi = -lambda K_G phi, K_G the geometric stiffness of the solved stress.
#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Buckle {
    #[serde(default)]
    pub antisymmetric: [bool; 3],
    /// Upper bound on the lowest factor on this grid. A stalled search gives no point estimate or first mode.
    #[serde(with = "unbounded")]
    pub factor: f64,
    #[serde(default, with = "unbounded")]
    pub low: f64,
    /// The search stopped short, but a separate stability check established the lower bound.
    #[serde(default)]
    pub stalled: bool,
    pub at: V3,
    pub iterations: usize,
    pub ms: f64,
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) unseen: Option<Box<SurfaceMeasure>>,
}

impl Buckle {
    pub fn bound(low: f64) -> Buckle {
        Buckle { low, factor: f64::INFINITY, ..Default::default() }
    }

    pub fn failed(failure: String) -> Buckle {
        Buckle { failure: Some(failure), ..Default::default() }
    }

    /// The checked lower bound and upper bound, even when the lowest mode was not resolved.
    pub fn answer(&self) -> Option<(f64, f64)> {
        self.failure.is_none().then_some((self.low, self.factor))
    }

    pub fn valid_ordinals(&self, loads: usize, fixes: usize) -> bool {
        self.unseen.as_ref().is_none_or(|m| m.subject.is_some_and(|s| s.in_bounds(loads, fixes)))
    }

    pub fn rename(&mut self, loads: &[&str], fixes: &[&str]) {
        if let Some(m) = &mut self.unseen {
            m.rename(loads, fixes);
            if let Some(why) = m.unseen() {
                self.failure = Some(format!("the reflected part's prestress is unresolved: {why}"));
            }
        }
    }
}

pub fn cells_of(h: f64, depth: u8) -> String {
    if depth == 0 { format!("cells of {h} mm") } else { format!("cells of {h} mm split to {} mm", h / f64::from(1u32 << depth)) }
}

/// `gap`: how wide the narrowest is, where all that is left is air.
pub fn thin_left_warning(cells: usize, at: V3, of: &str, gap: Option<f64>) -> String {
    format!("a feature thinner than {THIN} of its cells is left: {}. {}", thin_left_what(cells, at, of, gap), thin_left_fix(gap))
}

pub fn thin_left_what(cells: usize, at: V3, of: &str, gap: Option<f64>) -> String {
    match gap {
        Some(w) => format!(
            "a gap about {w} mm wide, near {at:?} ({cells} {of} hold air thinner than {THIN} cells across: a slit, a clearance or a small hole, \
             whose sides move apart but whose edges they read only in part)"
        ),
        None => format!(
            "{cells} {of}, one centred at {at:?}, hold material or air thinner than {THIN} cells across beyond a taper's edge (a fin, a web or a \
             ligament, which they hold too stiff and read only in part; a slit or a clearance, whose edges they read only in part)"
        ),
    }
}

fn thin_left_fix(gap: Option<f64>) -> String {
    match gap {
        Some(w) => format!("Refine to (res {}) or finer, whose cells split to half the gap, or widen it", sig_down(settling_res(w))),
        None => "Refine (res r) to cells under a quarter of its thickness".into(),
    }
}

/// The cells whose eighth is half a gap `width` mm wide (told to 0.001 mm): two of the finest across it, as a claim
/// asks of every feature.
pub fn settling_res(width: f64) -> f64 {
    (f64::from(1u32 << MAX_DEPTH) / THIN * (width - 0.0005)).max(0.0)
}

pub fn material_left_warning(cells: usize, at: V3, of: &str) -> String {
    format!("{}. Refine (res r) to cells under a quarter of its thickness", material_left_what(cells, at, of))
}

pub fn interface_shared_what(cells: usize, at: V3, plane: f64, of: &str) -> String {
    let at = crate::cells::rounded(at);
    format!(
        "an interface between materials less than half a cell off a plane of cells of {plane} mm: {cells} {of}, one centred at {at:?}, \
         hold a face parallel to that plane between their centres and it; a cell takes its centre's value, so these cells and those twice \
         as coarse both place the face on the plane, and their agreement does not show the error of its place (a band of another \
         stiffness or conductivity read as if it ran to the plane)"
    )
}

pub fn interface_stepped_what(cells: usize, at: V3, of: &str) -> String {
    format!(
        "an interface between materials that is not flat along the cells: {cells} {of}, one centred at {at:?}, hold two materials not as \
         layers along one axis, alike across their row (a face oblique to the cells, or curved, or its edge); a cell takes its centre's \
         value, so the cells along the face are a stair of one material or the other on any cells, and their agreement does not show its \
         error (a soft band's face turned a degree read 36 times its stress; an insulating face turned 2, 9 K low). Smaller cells \
         do not settle it. Turn the part so a flat face lies along an axis; a curved one is not settled"
    )
}

pub fn material_left_what(cells: usize, at: V3, of: &str) -> String {
    format!(
        "a material thinner than {THIN} of its cells is left: {cells} {of}, one centred at {at:?}, are not of one material \
         (a property varies across them) and what they hold is held {THIN} cells across nowhere within {THIN} of them (a layer or a \
         strip of another conductivity, stiffness, density or yield), so each takes one value for it: the feature lost, or filling the cell"
    )
}

/// The cells that part a gap `width` mm wide however it lies, glued on cells of `h` mm. A gap is glued where
/// one sample holds both its sides (`gaps`): a cube of side s reaches s √3 across at most. The cells at a gap
/// are split to an eighth, so cells whose eighth's samples are that narrow part it; on cells already so small
/// the splitting stopped short of it, and they must part it whole. The width is told to 0.001 mm.
pub fn parting_cell(width: f64, h: f64) -> f64 {
    let whole = (K as f64 * (width - 0.0005) / 3f64.sqrt()).max(0.0);
    let split = whole * f64::from(1u32 << MAX_DEPTH);
    if h > split { split } else { whole }
}

/// The res of a claim's cells that settle a gap `width` mm wide, glued on cells of `h` mm: its coarsest grid, four
/// times as coarse, parts it, and its own cells hold it two across.
pub fn claim_res(width: f64, h: f64) -> f64 {
    (parting_cell(width, h) / 4.0).min(settling_res(width))
}

/// `x` to 4 significant digits, rounded down: a size that stays within the bound it is read from.
pub fn sig_down(x: f64) -> String {
    if !(x > 0.0 && x.is_finite()) {
        return "0".into();
    }
    let digits = 3 - x.log10().floor() as i32;
    let scale = 10f64.powi(digits);
    let s = format!("{:.*}", digits.max(0) as usize, (x * scale).floor() / scale);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// A glued gap's place and width as they are told.
pub fn told_gap((cells, at, width): (usize, V3, f64)) -> (usize, V3, f64) {
    (cells, crate::cells::rounded(at), rounded_width(width))
}

/// To 0.001 mm; one narrower, to a figure.
pub(crate) fn rounded_width(w: f64) -> f64 {
    let figure = if w > 0.0 { 10f64.powi(w.log10().floor() as i32) } else { 0.0 };
    if w >= 1e-3 || w <= 0.0 { (w * 1000.0).round() / 1000.0 } else { (w / figure).round() * figure }
}

pub(crate) fn glued_warning_with(cells: usize, at: V3, width: f64, h: f64, of: &str, solved: bool) -> String {
    let (took, answers) = if solved { ("solved the part", "are") } else { ("sets the part up", "would be") };
    let part = parting_cell(width, h);
    let what = if part > 0.0 {
        format!(
            "the narrowest found about {width} mm wide, at {at:?}. The study {took} with the gap filled: its answers {answers} the filled part's. \
             Cells of {} mm or finer part a gap so wide (a claim's, checked on cells four times as coarse: (res {})), and narrower ones where \
             it narrows further; or close the gap in the model",
            sig_down(part),
            sig_down(claim_res(width, h))
        )
    } else if width > 0.0 {
        format!(
            "the narrowest found about {width} mm wide, at {at:?}, within the step its width is read on, so no cells are sure to part it. The \
             study {took} with the gap filled: its answers {answers} the filled part's. Close the gap in the model, or widen it"
        )
    } else {
        format!(
            "at {at:?} one whose sides bounds do not show joined, though no air was found between them (a hairline, or material too thin \
             for them to show solid). The study {took} joined there. Join the pieces with overlapping material, or open the gap"
        )
    };
    format!(
        "a gap is glued shut: {cells} {of} hold material on both sides of air too thin for their samples to part, which the part \
         is not shown to join round within the cells about them (a slit, a saw cut, a clearance between parts); {what}"
    )
}
