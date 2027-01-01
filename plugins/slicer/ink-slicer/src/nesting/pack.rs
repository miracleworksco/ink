//! 2D build-plate bin packing (MaxRects with 0°/90° Z-rotation, multi-plate partitioning,
//! exact spacing/margin enforcement, and independent overlap/bounds verification).

use crate::error::{Result, SlicerError};
use crate::orient::Orientation;
use crate::profile::MachineSpec;
use serde::{Deserialize, Serialize};

const FIT_EPS: f64 = 1e-9;
const VERIFY_EPS: f64 = 1e-6;

/// Configuration for multi-part build-plate auto-nesting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NestConfig {
    /// Minimum XY edge-to-edge clearance between any two parts on the same plate (mm).
    pub spacing_mm: f64,
    /// Minimum XY clearance from each reachable bed edge (mm).
    pub bed_margin_mm: f64,
    /// Allow 90° CCW Z-rotation to improve packing density and bed fit.
    pub allow_rotation_90: bool,
    /// Center each plate's packed cluster in XY on the reachable bed (preserving `>= bed_margin_mm`
    /// on all four sides and keeping bed coordinates aligned with single-part centering).
    pub center_on_bed: bool,
}

impl Default for NestConfig {
    fn default() -> Self {
        Self {
            spacing_mm: 5.0,
            bed_margin_mm: 5.0,
            allow_rotation_90: true,
            center_on_bed: true,
        }
    }
}

impl NestConfig {
    pub fn validate(&self, machine: &MachineSpec) -> Result<()> {
        machine.validate()?;
        if !self.spacing_mm.is_finite() || !(0.0..=500.0).contains(&self.spacing_mm) {
            return Err(SlicerError::InvalidConfig(format!(
                "nesting spacing_mm must be finite and in [0, 500] mm, got {}",
                self.spacing_mm
            )));
        }
        if !self.bed_margin_mm.is_finite() || self.bed_margin_mm < 0.0 {
            return Err(SlicerError::InvalidConfig(format!(
                "nesting bed_margin_mm must be finite and >= 0 mm, got {}",
                self.bed_margin_mm
            )));
        }
        let usable_w = machine.bed_size_mm[0] - 2.0 * self.bed_margin_mm;
        let usable_d = machine.bed_size_mm[1] - 2.0 * self.bed_margin_mm;
        if usable_w <= 0.0 || usable_d <= 0.0 {
            return Err(SlicerError::InvalidConfig(format!(
                "bed_margin_mm ({:.2} mm) leaves no usable XY area on {} ({:.1} x {:.1} mm bed)",
                self.bed_margin_mm, machine.name, machine.bed_size_mm[0], machine.bed_size_mm[1]
            )));
        }
        Ok(())
    }

    pub fn usable_bed_mm(&self, machine: &MachineSpec) -> [f64; 3] {
        [
            machine.bed_size_mm[0] - 2.0 * self.bed_margin_mm,
            machine.bed_size_mm[1] - 2.0 * self.bed_margin_mm,
            machine.bed_size_mm[2],
        ]
    }
}

/// Geometry footprint and identity of one nestable part instance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NestPartInput {
    pub instance_id: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_name: Option<String>,
    pub copy_index: usize,
    /// The pose it prints in (`--orient`); `size_mm` is of the part in that pose.
    #[serde(default)]
    pub orientation: Orientation,
    pub size_mm: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
}

/// One part placed on a specific build plate in machine bed coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedPart {
    pub instance_id: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_name: Option<String>,
    pub copy_index: usize,
    /// The pose it prints in (`--orient`), turned before `rotation_z_deg`.
    #[serde(default)]
    pub orientation: Orientation,
    /// Counter-clockwise rotation around +Z applied before bed placement (`0` or `90`).
    pub rotation_z_deg: u16,
    /// Part dimensions in `orientation` before `rotation_z_deg` `[x, y, z]` (mm).
    pub size_mm: [f64; 3],
    /// Footprint dimensions after `rotation_z_deg` `[x, y, z]` (mm).
    pub placed_size_mm: [f64; 3],
    /// Placed axis-aligned bounding box `(min, max)` on the printer bed (mm).
    pub bed_bounds_mm: ([f64; 3], [f64; 3]),
    /// Placed XY center and Z base `[cx, cy, 0.0]` on the printer bed (mm).
    pub bed_center_mm: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
}

/// A part that cannot fit on an empty build plate of the selected printer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverflowPart {
    pub instance_id: String,
    pub target: String,
    pub size_mm: [f64; 3],
    pub usable_bed_mm: [f64; 3],
    pub bed_mm: [f64; 3],
    pub bed_margin_mm: f64,
    pub reason: String,
}

/// FDM filament families, as `ink bom` reads a print material: its twin is `PRINT_MATERIALS` in
/// `plugins/bom/crates/ink-bom/src/fab/words.rs` (without resin, which no FDM printer
/// prints), each with the family it prints as.
const FILAMENT_FAMILIES: &[(&str, &str)] = &[
    ("pla", "pla"),
    ("pla+", "pla"),
    ("petg", "petg"),
    ("abs", "abs"),
    ("asa", "asa"),
    ("tpu", "tpu"),
    ("tpe", "tpe"),
    ("nylon", "nylon"),
    ("pa12", "nylon"),
    ("pa6", "nylon"),
    ("pa66", "nylon"),
    ("hips", "hips"),
    ("pva", "pva"),
];

/// The filament family a material name prints as (`"PETG-CF"` and `"cf-petg"` are `petg`,
/// `"pla+"` is `pla`): the first of its words, split at anything but a letter, digit or `+`,
/// that names one. `None` for a material that is no filament, or none.
pub fn material_family(material: Option<&str>) -> Option<&'static str> {
    let low = material?.to_ascii_lowercase();
    low.split(|c: char| !c.is_ascii_alphanumeric() && c != '+')
        .find_map(|w| FILAMENT_FAMILIES.iter().find(|(name, _)| *name == w))
        .map(|(_, family)| *family)
}

/// A non-printable item skipped during `--all-printable` discovery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedPart {
    pub name: String,
    pub reason: String,
}

/// Verified layout of one build plate (1-based).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlateLayout {
    pub plate: usize,
    pub part_count: usize,
    pub cluster_bounds_mm: ([f64; 3], [f64; 3]),
    pub cluster_size_mm: [f64; 3],
    pub bed_utilization_pct: f64,
    /// Minimum pairwise XY Chebyshev gap across all pairs on this plate (`None` if single part).
    pub min_part_gap_mm: Option<f64>,
    /// Minimum XY distance from any placed part to the four reachable bed edges (mm).
    pub min_edge_margin_mm: f64,
    /// Independent check that every pair has `>= spacing_mm` clearance and all parts stay inside
    /// the bed margin and Z height limit.
    pub overlap_verified: bool,
    /// The one filament family ([`material_family`]) its parts declare, if any declares one.
    #[serde(default)]
    pub material: Option<String>,
    pub parts: Vec<PlacedPart>,
}

/// Complete multi-part nesting result across one or more numbered build plates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NestLayout {
    pub machine: String,
    pub bed_mm: [f64; 3],
    pub bed_origin_mm: [f64; 2],
    pub usable_bed_mm: [f64; 3],
    pub spacing_mm: f64,
    pub bed_margin_mm: f64,
    pub allow_rotation_90: bool,
    pub total_parts: usize,
    pub plate_count: usize,
    pub all_fit_single_plate: bool,
    pub overflow: Vec<OverflowPart>,
    pub skipped_non_printable: Vec<SkippedPart>,
    pub plates: Vec<PlateLayout>,
}

impl NestLayout {
    pub fn has_overflow(&self) -> bool {
        !self.overflow.is_empty()
    }
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    d: f64,
}

impl Rect {
    fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x - FIT_EPS
            && other.y >= self.y - FIT_EPS
            && other.x + other.w <= self.x + self.w + FIT_EPS
            && other.y + other.d <= self.y + self.d + FIT_EPS
    }
}

#[derive(Clone, Copy, Debug)]
enum Heuristic {
    BestShortSideFit,
    BestAreaFit,
    BottomLeft,
}

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug)]
enum SortOrder {
    MaxSideDesc,
    AreaDesc,
    PerimeterDesc,
    HeightDesc,
}

#[derive(Clone, Debug)]
struct RawPlacement {
    input_idx: usize,
    x: f64,
    y: f64,
    w: f64,
    d: f64,
    rot_deg: u16,
}

#[derive(Clone, Debug)]
struct MaxRectsBin {
    free_rects: Vec<Rect>,
    placements: Vec<RawPlacement>,
    spacing: f64,
}

impl MaxRectsBin {
    fn new(usable_w: f64, usable_d: f64, spacing: f64) -> Self {
        Self {
            free_rects: vec![Rect {
                x: 0.0,
                y: 0.0,
                w: usable_w + spacing,
                d: usable_d + spacing,
            }],
            placements: Vec::new(),
            spacing,
        }
    }

    /// Find the best free-rectangle placement for an item of unpadded footprint `(w, d)`.
    /// Returns `(score, placement_rect, rot_deg)`.
    fn find_best(
        &self,
        w: f64,
        d: f64,
        allow_rot: bool,
        heuristic: Heuristic,
    ) -> Option<((f64, f64), Rect, u16)> {
        let mut best: Option<((f64, f64), Rect, u16)> = None;
        let pw = w + self.spacing;
        let pd = d + self.spacing;

        let try_orient =
            |ow: f64, od: f64, rot: u16, best: &mut Option<((f64, f64), Rect, u16)>| {
                for fr in &self.free_rects {
                    if ow <= fr.w + FIT_EPS && od <= fr.d + FIT_EPS {
                        let rem_x = (fr.w - ow).max(0.0);
                        let rem_y = (fr.d - od).max(0.0);
                        let score = match heuristic {
                            Heuristic::BestShortSideFit => (rem_x.min(rem_y), rem_x.max(rem_y)),
                            Heuristic::BestAreaFit => {
                                ((fr.w * fr.d - ow * od).max(0.0), rem_x.min(rem_y))
                            }
                            Heuristic::BottomLeft => (fr.y + od, fr.x),
                        };
                        let better = match best {
                            None => true,
                            Some((bs, _, _)) => {
                                score.0 < bs.0 - 1e-9
                                    || ((score.0 - bs.0).abs() <= 1e-9 && score.1 < bs.1 - 1e-9)
                            }
                        };
                        if better {
                            *best = Some((
                                score,
                                Rect {
                                    x: fr.x,
                                    y: fr.y,
                                    w: ow,
                                    d: od,
                                },
                                rot,
                            ));
                        }
                    }
                }
            };

        try_orient(pw, pd, 0, &mut best);
        if allow_rot && (w - d).abs() > 1e-9 {
            try_orient(pd, pw, 90, &mut best);
        }
        best
    }

    fn place(&mut self, input_idx: usize, used: Rect, rot_deg: u16, w: f64, d: f64) {
        let mut next_free = Vec::with_capacity(self.free_rects.len() + 4);
        for fr in &self.free_rects {
            let disjoint = used.x >= fr.x + fr.w - FIT_EPS
                || used.x + used.w <= fr.x + FIT_EPS
                || used.y >= fr.y + fr.d - FIT_EPS
                || used.y + used.d <= fr.y + FIT_EPS;
            if disjoint {
                next_free.push(*fr);
                continue;
            }
            if used.x > fr.x + FIT_EPS {
                next_free.push(Rect {
                    x: fr.x,
                    y: fr.y,
                    w: used.x - fr.x,
                    d: fr.d,
                });
            }
            if used.x + used.w < fr.x + fr.w - FIT_EPS {
                next_free.push(Rect {
                    x: used.x + used.w,
                    y: fr.y,
                    w: (fr.x + fr.w) - (used.x + used.w),
                    d: fr.d,
                });
            }
            if used.y > fr.y + FIT_EPS {
                next_free.push(Rect {
                    x: fr.x,
                    y: fr.y,
                    w: fr.w,
                    d: used.y - fr.y,
                });
            }
            if used.y + used.d < fr.y + fr.d - FIT_EPS {
                next_free.push(Rect {
                    x: fr.x,
                    y: used.y + used.d,
                    w: fr.w,
                    d: (fr.y + fr.d) - (used.y + used.d),
                });
            }
        }

        // Prune free rectangles strictly contained inside another free rectangle.
        let mut pruned = Vec::with_capacity(next_free.len());
        for i in 0..next_free.len() {
            let mut dominated = false;
            for j in 0..next_free.len() {
                if i == j {
                    continue;
                }
                if next_free[j].contains(&next_free[i]) {
                    // Break exact ties deterministically by index.
                    if !next_free[i].contains(&next_free[j]) || j < i {
                        dominated = true;
                        break;
                    }
                }
            }
            if !dominated {
                pruned.push(next_free[i]);
            }
        }
        self.free_rects = pruned;
        let (pw, pd) = if rot_deg == 90 { (d, w) } else { (w, d) };
        self.placements.push(RawPlacement {
            input_idx,
            x: used.x,
            y: used.y,
            w: pw,
            d: pd,
            rot_deg,
        });
    }
}

pub(crate) fn check_single_part_overflow(
    part: &NestPartInput,
    machine: &MachineSpec,
    config: &NestConfig,
) -> Option<OverflowPart> {
    let usable = config.usable_bed_mm(machine);
    let [w, d, h] = part.size_mm;
    let z_ok = h <= usable[2] + FIT_EPS;
    let xy_0 = w <= usable[0] + FIT_EPS && d <= usable[1] + FIT_EPS;
    let xy_90 = config.allow_rotation_90 && d <= usable[0] + FIT_EPS && w <= usable[1] + FIT_EPS;
    if z_ok && (xy_0 || xy_90) {
        return None;
    }

    let mut reasons = Vec::new();
    if !z_ok {
        reasons.push(format!(
            "Z height {:.2} mm exceeds bed Z {:.2} mm",
            h, usable[2]
        ));
    }
    if !xy_0 && !xy_90 {
        if config.allow_rotation_90 {
            reasons.push(format!(
                "XY footprint {:.2} x {:.2} mm exceeds usable bed {:.2} x {:.2} mm in both 0 deg and 90 deg orientations (bed {:.1} x {:.1} mm with {:.1} mm margin)",
                w,
                d,
                usable[0],
                usable[1],
                machine.bed_size_mm[0],
                machine.bed_size_mm[1],
                config.bed_margin_mm
            ));
        } else {
            reasons.push(format!(
                "XY footprint {:.2} x {:.2} mm exceeds usable bed {:.2} x {:.2} mm with rotation disabled",
                w, d, usable[0], usable[1]
            ));
        }
    }
    Some(OverflowPart {
        instance_id: part.instance_id.clone(),
        target: part.target.clone(),
        size_mm: part.size_mm,
        usable_bed_mm: usable,
        bed_mm: machine.bed_size_mm,
        bed_margin_mm: config.bed_margin_mm,
        reason: reasons.join("; "),
    })
}

fn run_portfolio_candidate(
    fit_indices: &[usize],
    parts: &[NestPartInput],
    usable_w: f64,
    usable_d: f64,
    config: &NestConfig,
    sort_order: SortOrder,
    heuristic: Heuristic,
) -> Vec<MaxRectsBin> {
    let mut order = fit_indices.to_vec();
    order.sort_by(|&a, &b| {
        let sa = parts[a].size_mm;
        let sb = parts[b].size_mm;
        let cmp = match sort_order {
            SortOrder::MaxSideDesc => sb[0]
                .max(sb[1])
                .total_cmp(&sa[0].max(sa[1]))
                .then_with(|| (sb[0] * sb[1]).total_cmp(&(sa[0] * sa[1]))),
            SortOrder::AreaDesc => (sb[0] * sb[1])
                .total_cmp(&(sa[0] * sa[1]))
                .then_with(|| sb[0].max(sb[1]).total_cmp(&sa[0].max(sa[1]))),
            SortOrder::PerimeterDesc => (sb[0] + sb[1])
                .total_cmp(&(sa[0] + sa[1]))
                .then_with(|| sb[2].total_cmp(&sa[2])),
            SortOrder::HeightDesc => sb[2]
                .total_cmp(&sa[2])
                .then_with(|| (sb[0] * sb[1]).total_cmp(&(sa[0] * sa[1]))),
        };
        cmp.then_with(|| a.cmp(&b))
    });

    let mut bins: Vec<MaxRectsBin> = Vec::new();
    for idx in order {
        let [w, d, _] = parts[idx].size_mm;
        let mut chosen: Option<(usize, (f64, f64), Rect, u16)> = None;
        for (bi, bin) in bins.iter().enumerate() {
            if let Some((score, rect, rot)) =
                bin.find_best(w, d, config.allow_rotation_90, heuristic)
            {
                let better = match chosen {
                    None => true,
                    Some((_, bs, _, _)) => {
                        score.0 < bs.0 - 1e-9
                            || ((score.0 - bs.0).abs() <= 1e-9 && score.1 < bs.1 - 1e-9)
                    }
                };
                if better {
                    chosen = Some((bi, score, rect, rot));
                }
            }
        }
        if let Some((bi, _, rect, rot)) = chosen {
            bins[bi].place(idx, rect, rot, w, d);
        } else {
            let mut bin = MaxRectsBin::new(usable_w, usable_d, config.spacing_mm);
            let (_, rect, rot) = bin
                .find_best(w, d, config.allow_rotation_90, heuristic)
                .expect("part already validated to fit empty usable bed");
            bin.place(idx, rect, rot, w, d);
            bins.push(bin);
        }
    }
    bins
}

fn layout_quality_key(bins: &[MaxRectsBin], parts: &[NestPartInput]) -> (usize, f64, f64) {
    let mut total_cluster_area = 0.0;
    let mut total_z = 0.0;
    for bin in bins {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut max_z = 0.0f64;
        for pl in &bin.placements {
            min_x = min_x.min(pl.x);
            min_y = min_y.min(pl.y);
            max_x = max_x.max(pl.x + pl.w);
            max_y = max_y.max(pl.y + pl.d);
            max_z = max_z.max(parts[pl.input_idx].size_mm[2]);
        }
        if max_x >= min_x && max_y >= min_y {
            total_cluster_area += (max_x - min_x) * (max_y - min_y);
        }
        total_z += max_z;
    }
    (bins.len(), total_cluster_area, total_z)
}

/// Independently verify a finalized plate layout: zero pairwise AABB overlap, exact
/// `>= spacing_mm` edge-to-edge clearance, and strict containment within bed margin & Z height.
pub fn verify_plate_layout(
    plate: &PlateLayout,
    machine: &MachineSpec,
    config: &NestConfig,
) -> Result<(Option<f64>, f64)> {
    let (bed_lo, bed_hi) = machine.bed_xy_bounds();
    let mut min_edge_margin = f64::INFINITY;
    for p in &plate.parts {
        let (lo, hi) = p.bed_bounds_mm;
        let margins = [
            lo[0] - bed_lo[0],
            bed_hi[0] - hi[0],
            lo[1] - bed_lo[1],
            bed_hi[1] - hi[1],
        ];
        let part_edge = margins.into_iter().fold(f64::INFINITY, f64::min);
        min_edge_margin = min_edge_margin.min(part_edge);
        if part_edge < config.bed_margin_mm - VERIFY_EPS {
            return Err(SlicerError::VerificationFailed(format!(
                "plate {} part '{}' violates bed margin ({:.4} mm < {:.4} mm)",
                plate.plate, p.instance_id, part_edge, config.bed_margin_mm
            )));
        }
        if lo[2] < -VERIFY_EPS || hi[2] > machine.bed_size_mm[2] + VERIFY_EPS {
            return Err(SlicerError::VerificationFailed(format!(
                "plate {} part '{}' violates Z height bounds ({:.4}..{:.4} mm vs bed Z {:.2} mm)",
                plate.plate, p.instance_id, lo[2], hi[2], machine.bed_size_mm[2]
            )));
        }
    }

    let mut min_gap: Option<f64> = None;
    for i in 0..plate.parts.len() {
        let (alo, ahi) = plate.parts[i].bed_bounds_mm;
        for j in (i + 1)..plate.parts.len() {
            let (blo, bhi) = plate.parts[j].bed_bounds_mm;
            let gap_x = (alo[0] - bhi[0]).max(blo[0] - ahi[0]);
            let gap_y = (alo[1] - bhi[1]).max(blo[1] - ahi[1]);
            let gap = gap_x.max(gap_y);
            if gap < config.spacing_mm - VERIFY_EPS {
                return Err(SlicerError::VerificationFailed(format!(
                    "plate {} parts '{}' and '{}' violate spacing ({:.4} mm < {:.4} mm)",
                    plate.plate,
                    plate.parts[i].instance_id,
                    plate.parts[j].instance_id,
                    gap,
                    config.spacing_mm
                )));
            }
            min_gap = Some(min_gap.map_or(gap, |g| g.min(gap)));
        }
    }
    Ok((min_gap, min_edge_margin))
}

/// The fewest, fullest plates for `members` (indices into `parts`): every packing order and
/// heuristic tried, the best layout kept.
fn best_portfolio(
    members: &[usize],
    parts: &[NestPartInput],
    usable: [f64; 3],
    config: &NestConfig,
) -> Vec<MaxRectsBin> {
    if members.is_empty() {
        return Vec::new();
    }
    let orders = [
        SortOrder::MaxSideDesc,
        SortOrder::AreaDesc,
        SortOrder::PerimeterDesc,
        SortOrder::HeightDesc,
    ];
    let heuristics = [
        Heuristic::BestShortSideFit,
        Heuristic::BestAreaFit,
        Heuristic::BottomLeft,
    ];
    let mut best: Option<((usize, f64, f64), Vec<MaxRectsBin>)> = None;
    for order in orders {
        for heuristic in heuristics {
            let bins = run_portfolio_candidate(
                members, parts, usable[0], usable[1], config, order, heuristic,
            );
            let key = layout_quality_key(&bins, parts);
            let take = match &best {
                None => true,
                Some((bk, _)) => {
                    key.0 < bk.0
                        || (key.0 == bk.0 && key.1 < bk.1 - 1e-6)
                        || (key.0 == bk.0 && (key.1 - bk.1).abs() <= 1e-6 && key.2 < bk.2 - 1e-6)
                }
            };
            if take {
                best = Some((key, bins));
            }
        }
    }
    best.map(|(_, b)| b).unwrap_or_default()
}

/// Pack `parts` onto one or more build plates of `machine` according to `config`, one plate
/// set per filament family.
///
/// Any part that individually exceeds the usable bed is returned in `NestLayout::overflow`
/// (never silently dropped); all fitting parts are packed into the minimum number of plates
/// with verified zero-overlap clearances.
pub fn pack_parts(
    parts: &[NestPartInput],
    machine: &MachineSpec,
    config: &NestConfig,
    skipped_non_printable: Vec<SkippedPart>,
) -> Result<NestLayout> {
    config.validate(machine)?;
    if parts.is_empty() {
        return Err(SlicerError::InvalidGeometry(
            "no printable parts selected for build-plate nesting".into(),
        ));
    }
    for p in parts {
        for (axis, &v) in ["X", "Y", "Z"].iter().zip(&p.size_mm) {
            if !v.is_finite() || v <= 0.0 {
                return Err(SlicerError::InvalidGeometry(format!(
                    "part '{}' has non-positive or non-finite {axis} dimension ({v})",
                    p.instance_id
                )));
            }
        }
    }

    let usable = config.usable_bed_mm(machine);
    let mut overflow = Vec::new();
    let mut fit_indices = Vec::new();
    for (idx, p) in parts.iter().enumerate() {
        if let Some(ov) = check_single_part_overflow(p, machine, config) {
            overflow.push(ov);
        } else {
            fit_indices.push(idx);
        }
    }

    // One plate set per filament family, so a plate never holds two filaments. Parts that
    // declare none go with the first family's plates.
    let mut families: Vec<(Option<&'static str>, Vec<usize>)> = Vec::new();
    for &i in &fit_indices {
        let family = material_family(parts[i].material.as_deref());
        match families.iter_mut().find(|(f, _)| *f == family) {
            Some((_, members)) => members.push(i),
            None => families.push((family, vec![i])),
        }
    }
    if families.len() > 1
        && let Some(k) = families.iter().position(|(f, _)| f.is_none())
    {
        let (_, unstated) = families.remove(k);
        families[0].1.extend(unstated);
        families[0].1.sort_unstable();
    }
    let best_bins: Vec<(Option<&'static str>, MaxRectsBin)> = families
        .into_iter()
        .flat_map(|(family, members)| {
            best_portfolio(&members, parts, usable, config)
                .into_iter()
                .map(move |bin| (family, bin))
        })
        .collect();

    let bed_area = machine.bed_size_mm[0] * machine.bed_size_mm[1];
    let mut plates = Vec::with_capacity(best_bins.len());

    for (plate_idx, (family, bin)) in best_bins.into_iter().enumerate() {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut max_z = 0.0f64;
        let mut parts_area = 0.0;
        for pl in &bin.placements {
            min_x = min_x.min(pl.x);
            min_y = min_y.min(pl.y);
            max_x = max_x.max(pl.x + pl.w);
            max_y = max_y.max(pl.y + pl.d);
            max_z = max_z.max(parts[pl.input_idx].size_mm[2]);
            parts_area += pl.w * pl.d;
        }
        let cluster_w = max_x - min_x;
        let cluster_d = max_y - min_y;
        let (shift_x, shift_y) = if config.center_on_bed {
            (
                machine.bed_origin_mm[0] + 0.5 * (machine.bed_size_mm[0] - cluster_w) - min_x,
                machine.bed_origin_mm[1] + 0.5 * (machine.bed_size_mm[1] - cluster_d) - min_y,
            )
        } else {
            (
                machine.bed_origin_mm[0] + config.bed_margin_mm - min_x,
                machine.bed_origin_mm[1] + config.bed_margin_mm - min_y,
            )
        };

        let mut placed_parts = Vec::with_capacity(bin.placements.len());
        let mut raw_sorted = bin.placements;
        raw_sorted.sort_by_key(|pl| pl.input_idx);
        for pl in raw_sorted {
            let src = &parts[pl.input_idx];
            let x0 = pl.x + shift_x;
            let y0 = pl.y + shift_y;
            let x1 = x0 + pl.w;
            let y1 = y0 + pl.d;
            let z1 = src.size_mm[2];
            placed_parts.push(PlacedPart {
                instance_id: src.instance_id.clone(),
                target: src.target.clone(),
                body_name: src.body_name.clone(),
                copy_index: src.copy_index,
                orientation: src.orientation,
                rotation_z_deg: pl.rot_deg,
                size_mm: src.size_mm,
                placed_size_mm: [pl.w, pl.d, z1],
                bed_bounds_mm: ([x0, y0, 0.0], [x1, y1, z1]),
                bed_center_mm: [0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.0],
                material: src.material.clone(),
                process: src.process.clone(),
            });
        }

        let cluster_lo = [min_x + shift_x, min_y + shift_y, 0.0];
        let cluster_hi = [max_x + shift_x, max_y + shift_y, max_z];
        let mut plate = PlateLayout {
            plate: plate_idx + 1,
            part_count: placed_parts.len(),
            cluster_bounds_mm: (cluster_lo, cluster_hi),
            cluster_size_mm: [cluster_w, cluster_d, max_z],
            bed_utilization_pct: if bed_area > 0.0 {
                (parts_area / bed_area) * 100.0
            } else {
                0.0
            },
            min_part_gap_mm: None,
            min_edge_margin_mm: 0.0,
            overlap_verified: false,
            material: family.map(str::to_string),
            parts: placed_parts,
        };
        let (min_gap, min_edge) = verify_plate_layout(&plate, machine, config)?;
        plate.min_part_gap_mm = min_gap;
        plate.min_edge_margin_mm = min_edge;
        plate.overlap_verified = true;
        plates.push(plate);
    }

    let plate_count = plates.len();
    let all_fit_single_plate = overflow.is_empty() && plate_count == 1;
    Ok(NestLayout {
        machine: machine.name.clone(),
        bed_mm: machine.bed_size_mm,
        bed_origin_mm: machine.bed_origin_mm,
        usable_bed_mm: usable,
        spacing_mm: config.spacing_mm,
        bed_margin_mm: config.bed_margin_mm,
        allow_rotation_90: config.allow_rotation_90,
        total_parts: parts.len(),
        plate_count,
        all_fit_single_plate,
        overflow,
        skipped_non_printable,
        plates,
    })
}
