use crate::error::{Result, SlicerError};
use crate::profile::MachineSpec;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval, eval_interval_grad, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_kernel::query::{Verdict, bounds, focus, prove_empty_within};
use ink_lang::Doc;
use ink_lang::view::ModelView;
use rayon::prelude::*;
use std::path::Path;
use std::sync::Arc;

/// An exact implicit signed distance field loaded from `.ink` or a compiled `Tape`,
/// placed flat on the build plate (`z_min = 0`) and centered on the printer bed.
#[derive(Clone)]
pub struct SdfField {
    pub name: String,
    /// The Ink document this field was compiled from, when there is one.
    pub(crate) sources: Option<String>,
    pub(crate) regions: SourceRegions,
    tape: Arc<Tape>,
    ctx: Ctx,
    /// Bounding box in original model coordinates.
    model_lo: V3,
    model_hi: V3,
    /// Translation added to model coordinates to obtain bed coordinates:
    /// `p_bed = p_model + bed_offset`, so `p_model = p_bed - bed_offset`.
    bed_offset: V3,
    /// Sound bound on the field's slope within [`LIPSCHITZ_PAD_MM`] of the bounding box
    /// (infinite when the tape promises none).
    lipschitz: f64,
    /// Each placed body's own field when the scene has more than one, so a check can tell
    /// separate bodies apart; empty for a single body.
    bodies: Vec<Arc<Tape>>,
    /// When true, `model_lo..model_hi` are already exact bed coordinates (e.g., from multi-part
    /// build-plate nesting) so [`Self::placed_on_bed`] validates machine bounds strictly without
    /// re-centering the plate.
    fixed_bed_placement: bool,
}

/// How far past the bounding box [`SdfField::lipschitz`] holds.
const LIPSCHITZ_PAD_MM: f64 = 5.0;

/// A sound bound on the slope of `tape` over the box `lo..hi` padded by [`LIPSCHITZ_PAD_MM`].
fn lipschitz_over(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3) -> f64 {
    let b = std::array::from_fn(|k| I::new(lo[k] - LIPSCHITZ_PAD_MM, hi[k] + LIPSCHITZ_PAD_MM));
    let l = ink_core::interval::lipschitz(&eval_interval_grad(tape, ctx, b));
    if l.is_nan() { f64::INFINITY } else { l }
}

type SourceRegions = Arc<[SourceRegion]>;

pub(crate) struct SourceRegion {
    pub label: String,
    pub tape: Arc<Tape>,
    pub lo: V3,
    pub hi: V3,
    pub clipped: bool,
    /// Before masking out overlapping siblings. Only a bead centered in this
    /// operand can witness its exposed side with the edge of that bead.
    pub unmasked: Option<Arc<Tape>>,
}

fn operands(view: &ModelView, node: u32, op: ink_core::graph::BinOp) -> Vec<u32> {
    use ink_core::graph::Node;
    let mut stack = vec![node];
    let mut seen = std::collections::HashSet::new();
    let mut leaves = Vec::new();
    while let Some(n) = stack.pop() {
        if !seen.insert(n) {
            continue;
        }
        match view.doc.g.nodes[n as usize] {
            Node::Bin(kind, a, b) if kind == op => stack.extend([b, a]),
            Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, _, _) => stack.push(a),
            _ => leaves.push(n),
        }
    }
    leaves
}

/// A clip can delete a branch, or leave a detail embedded in another solid.
/// Only split across strict gaps in the union's enclosing boxes. Keep the
/// original intersection tape for both occupancy and deposition, so even
/// multiple intersecting unions never require a Cartesian product.
fn clipped_regions(view: &mut ModelView, node: u32, label: &str, out: &mut Vec<SourceRegion>) {
    use ink_core::graph::{BinOp, Node};
    if !matches!(view.doc.g.nodes[node as usize], Node::Bin(BinOp::Max, ..)) {
        return;
    }
    let Some(union) = operands(view, node, BinOp::Max)
        .into_iter()
        .find(|&n| matches!(view.doc.g.nodes[n as usize], Node::Bin(BinOp::Min, ..)))
    else {
        return;
    };
    let reach = view.reach(node);
    let mut boxes: Vec<_> = operands(view, union, BinOp::Min)
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let t = Tape::new(&view.doc.g, n);
            let (lo, hi) =
                refine_bounds(&t, &view.ctx, reach.lo, reach.hi, 16, BOUNDS_TOLERANCE_MM);
            (i, lo, hi, false)
        })
        .collect();
    for k in 0..3 {
        boxes.sort_unstable_by(|a, b| a.1[k].total_cmp(&b.1[k]));
        let mut end = f64::NEG_INFINITY;
        for i in 0..boxes.len() {
            let next = boxes.get(i + 1).map_or(f64::INFINITY, |b| b.1[k]);
            let (_, lo, hi, isolated) = &mut boxes[i];
            *isolated |= end < lo[k] && hi[k] < next;
            end = end.max(hi[k]);
        }
    }
    for (i, lo, hi, isolated) in boxes {
        if isolated {
            out.push(SourceRegion {
                label: format!("{label} branch {}", i + 1),
                tape: view.clipped(node),
                lo,
                hi,
                clipped: true,
                unmasked: None,
            });
        }
    }
}

pub(crate) fn source_union(view: &mut ModelView, parts: &[(String, u32)]) -> (u32, SourceRegions) {
    let mut root = parts[0].1;
    for &(_, n) in &parts[1..] {
        root = view.doc.g.min(root, n);
    }
    let mut regions = Vec::new();
    let mut leaves_by_x = Vec::new();
    let multiple = parts.len() > 1;
    for &(ref name, node) in parts {
        let leaves = operands(view, node, ink_core::graph::BinOp::Min);
        for (i, &n) in leaves.iter().enumerate() {
            let label = format!("{name} region {}", i + 1);
            clipped_regions(view, n, &label, &mut regions);
            if multiple || leaves.len() > 1 {
                let tape = view.clipped(n);
                let reach = view.reach(n);
                let (lo, hi) = refine_bounds(
                    &tape,
                    &view.ctx,
                    reach.lo,
                    reach.hi,
                    16,
                    BOUNDS_TOLERANCE_MM,
                );
                leaves_by_x.push((regions.len(), n));
                regions.push(SourceRegion {
                    label,
                    tape,
                    lo,
                    hi,
                    clipped: false,
                    unmasked: None,
                });
            }
        }
    }
    // A stroke in the overlap of two solids cannot witness either one's
    // exposed portion. Subtract overlapping siblings for the witness query
    // only. A fully embedded region then carries no separate obligation.
    leaves_by_x.sort_unstable_by(|&(i, _), &(j, _)| regions[i].lo[0].total_cmp(&regions[j].lo[0]));
    let mut masks = vec![None; regions.len()];
    let mut factors = vec![Vec::new(); regions.len()];
    for &(idx, node) in &leaves_by_x {
        factors[idx] = operands(view, node, ink_core::graph::BinOp::Max);
    }
    for (k, &(i, a)) in leaves_by_x.iter().enumerate() {
        for &(j, b) in &leaves_by_x[k + 1..] {
            if regions[j].lo[0] >= regions[i].hi[0] {
                break;
            }
            if a == b
                || (1..3).any(|axis| {
                    regions[i].lo[axis] >= regions[j].hi[axis]
                        || regions[j].lo[axis] >= regions[i].hi[axis]
                })
            {
                continue;
            }
            for (idx, sibling, other) in [(i, j, b), (j, i, a)] {
                // A cut-down copy B = max(A, cut) contributes no exterior
                // to A ∪ B. Masking A with B would require filling even an
                // internal pocket in B with a distinct model stroke.
                if factors[idx].iter().all(|n| factors[sibling].contains(n)) {
                    continue;
                }
                masks[idx] = Some(masks[idx].map_or(other, |old| view.doc.g.min(old, other)));
            }
        }
    }
    for (i, node) in leaves_by_x {
        if let Some(mask) = masks[i] {
            let outside = view.doc.g.neg(mask);
            let exclusive = view.doc.g.max(node, outside);
            regions[i].unmasked = Some(regions[i].tape.clone());
            regions[i].tape = view.clipped(exclusive);
            regions[i].clipped = true;
        }
    }
    (root, regions.into())
}

impl SdfField {
    /// Load and compile a real `.ink` file directly into an exact SDF field.
    pub fn from_ink_file(path: &Path, target: Option<&str>) -> Result<Self> {
        Self::from_ink_file_at(path, target, &[])
    }

    /// [`Self::from_ink_file`] with its params given values (`--param name=v`).
    pub fn from_ink_file_at(path: &Path, target: Option<&str>, params: &[Param]) -> Result<Self> {
        let (doc, name) = load_ink_file(path, params)?;
        Self::from_doc(doc, name, target, params)
    }

    /// Load and compile an `.ink` source string directly into an exact SDF field.
    pub fn from_ink_str(src: &str, name: &str, base: &Path, target: Option<&str>) -> Result<Self> {
        let doc = load_ink_str(src, name, base)?;
        Self::from_doc(doc, name.to_string(), target, &[])
    }

    /// Construct directly from a pre-compiled `Tape`, `Ctx`, and tight bounding box
    /// (useful for fast unit tests or external callers holding a compiled kernel tape).
    pub fn from_tape(
        name: impl Into<String>,
        tape: Arc<Tape>,
        ctx: Ctx,
        bounds_lo: V3,
        bounds_hi: V3,
    ) -> Result<Self> {
        validate_bounds(bounds_lo, bounds_hi)?;
        // Verify the tape actually contains solid material inside the provided bounds.
        let iv = eval_interval(
            &tape,
            &ctx,
            [
                I::new(bounds_lo[0], bounds_hi[0]),
                I::new(bounds_lo[1], bounds_hi[1]),
                I::new(bounds_lo[2], bounds_hi[2]),
            ],
            None,
        );
        if iv.lo > 0.0 {
            return Err(SlicerError::InvalidGeometry(
                "SDF is strictly positive (empty) over its bounding box".into(),
            ));
        }
        let lipschitz = lipschitz_over(&tape, &ctx, bounds_lo, bounds_hi);
        Ok(Self {
            name: name.into(),
            sources: None,
            regions: Arc::default(),
            tape,
            ctx,
            model_lo: bounds_lo,
            model_hi: bounds_hi,
            bed_offset: [0.0, 0.0, -bounds_lo[2]],
            lipschitz,
            bodies: Vec::new(),
            fixed_bed_placement: false,
        })
    }

    pub(crate) fn from_doc(
        doc: Doc,
        name: String,
        target: Option<&str>,
        params: &[Param],
    ) -> Result<Self> {
        let mut view = doc
            .pose(params, 0.0)
            .map_err(SlicerError::InkLoad)?
            .view(doc);
        let items = match target {
            Some(t) => view.doc.items(t).map_err(SlicerError::InkLoad)?,
            None => view.doc.default_items().map_err(SlicerError::InkLoad)?,
        };
        let items = view
            .all_available(items, |_| Vec::new())
            .map_err(|e| SlicerError::InkLoad(format_ink_error(&e)))?;
        if items.is_empty() {
            return Err(SlicerError::InvalidGeometry(
                "document produced no printable geometry items".into(),
            ));
        }
        let parts: Vec<_> = items
            .iter()
            .map(|it| (it.label.clone(), view.doc.placed_field(it)))
            .collect();
        let (combined, regions) = source_union(&mut view, &parts);
        let reach = view.reach(combined);
        if !reach.whole {
            return Err(SlicerError::InvalidGeometry(
                "part SDF is unbounded; clip or bound the shape before slicing".into(),
            ));
        }
        let tape = view.clipped(combined);
        let bodies = if parts.len() > 1 {
            parts.iter().map(|&(_, f)| view.clipped(f)).collect()
        } else {
            Vec::new()
        };
        let Some((lo, hi, _)) = bounds(&tape, &view.ctx, reach.lo, reach.hi) else {
            return Err(SlicerError::InvalidGeometry(
                "part SDF is empty (contains no solid volume)".into(),
            ));
        };
        let (lo, hi) = refine_bounds_exact(&tape, &view.ctx, lo, hi);
        validate_bounds(lo, hi)?;

        let part_name = target.map_or(name, str::to_owned);
        let lipschitz = lipschitz_over(&tape, &view.ctx, lo, hi);
        Ok(Self {
            name: part_name,
            sources: Some(format!("{:032x}", view.doc.sources())),
            regions,
            tape,
            ctx: view.ctx,
            model_lo: lo,
            model_hi: hi,
            bed_offset: [0.0, 0.0, -lo[2]],
            lipschitz,
            bodies,
            fixed_bed_placement: false,
        })
    }

    /// Place the part flat on the build plate (`z_min = 0`) and centered in XY on `machine`'s
    /// reachable bed `[bed_origin_mm, bed_origin_mm + bed_size_mm]`, validating that it fits
    /// cleanly within the build volume.
    pub fn placed_on_bed(&self, machine: &MachineSpec) -> Result<Self> {
        machine.validate()?;
        let size = self.size_mm();
        if self.fixed_bed_placement {
            let placed = Self {
                bed_offset: [0.0, 0.0, 0.0],
                ..self.clone()
            };
            let (blo, bhi) = placed.bed_bounds();
            let (bed_lo, bed_hi) = machine.bed_xy_bounds();
            const EPS: f64 = 1e-6;
            if blo[0] < bed_lo[0] - EPS
                || bhi[0] > bed_hi[0] + EPS
                || blo[1] < bed_lo[1] - EPS
                || bhi[1] > bed_hi[1] + EPS
                || blo[2] < -EPS
                || bhi[2] > machine.bed_size_mm[2] + EPS
            {
                return Err(SlicerError::ExceedsBuildVolume {
                    part: Some(self.name.clone()),
                    part_mm: size,
                    bed_mm: machine.bed_size_mm,
                });
            }
            return Ok(placed);
        }
        let margin = 0.0;
        if size[0] > machine.bed_size_mm[0] - margin
            || size[1] > machine.bed_size_mm[1] - margin
            || size[2] > machine.bed_size_mm[2] - margin
        {
            return Err(SlicerError::ExceedsBuildVolume {
                part: Some(self.name.clone()),
                part_mm: size,
                bed_mm: machine.bed_size_mm,
            });
        }
        let cx = 0.5 * (self.model_lo[0] + self.model_hi[0]);
        let cy = 0.5 * (self.model_lo[1] + self.model_hi[1]);
        let bed_offset = [
            machine.bed_origin_mm[0] + 0.5 * machine.bed_size_mm[0] - cx,
            machine.bed_origin_mm[1] + 0.5 * machine.bed_size_mm[1] - cy,
            -self.model_lo[2],
        ];
        let placed = Self {
            bed_offset,
            ..self.clone()
        };
        let (blo, bhi) = placed.bed_bounds();
        let (bed_lo, bed_hi) = machine.bed_xy_bounds();
        const EPS: f64 = 1e-9;
        if blo[0] < bed_lo[0] - EPS
            || bhi[0] > bed_hi[0] + EPS
            || blo[1] < bed_lo[1] - EPS
            || bhi[1] > bed_hi[1] + EPS
            || blo[2] < -EPS
            || bhi[2] > machine.bed_size_mm[2] + EPS
        {
            return Err(SlicerError::ExceedsBuildVolume {
                part: Some(self.name.clone()),
                part_mm: size,
                bed_mm: machine.bed_size_mm,
            });
        }
        Ok(placed)
    }

    pub fn size_mm(&self) -> V3 {
        [
            self.model_hi[0] - self.model_lo[0],
            self.model_hi[1] - self.model_lo[1],
            self.model_hi[2] - self.model_lo[2],
        ]
    }

    pub fn bed_bounds(&self) -> (V3, V3) {
        (
            [
                self.model_lo[0] + self.bed_offset[0],
                self.model_lo[1] + self.bed_offset[1],
                self.model_lo[2] + self.bed_offset[2],
            ],
            [
                self.model_hi[0] + self.bed_offset[0],
                self.model_hi[1] + self.bed_offset[1],
                self.model_hi[2] + self.bed_offset[2],
            ],
        )
    }

    pub fn bed_offset(&self) -> V3 {
        self.bed_offset
    }

    /// The bed height of the part's lowest solid ([`lowest_solid_z`]): 0 for a field loaded
    /// from `.ink`, higher under a bounding box given deeper than the part.
    pub(crate) fn lowest_solid_bed_z(&self) -> f64 {
        lowest_solid_z(&self.tape, &self.ctx, self.model_lo, self.model_hi)
            .unwrap_or(self.model_lo[2])
            + self.bed_offset[2]
    }

    /// A paint field shares the placement box of the whole assembly.
    /// Tighten that enclosure without moving the field on the bed.
    pub(crate) fn refined_bed_bounds(&self, tolerance: f64) -> (V3, V3) {
        let (lo, hi) = refine_bounds(
            &self.tape,
            &self.ctx,
            self.model_lo,
            self.model_hi,
            32,
            tolerance,
        );
        (self.to_bed(lo), self.to_bed(hi))
    }

    /// A sound bound on `|grad f|` within 5 mm of the part's bounding box: air at a point lies
    /// at least `-f / lipschitz` away from it (infinite when the tape promises no bound).
    pub fn lipschitz(&self) -> f64 {
        self.lipschitz
    }

    pub fn tape(&self) -> &Arc<Tape> {
        &self.tape
    }

    pub fn ctx(&self) -> &Ctx {
        &self.ctx
    }

    #[inline]
    pub fn to_model(&self, p_bed: V3) -> V3 {
        [
            p_bed[0] - self.bed_offset[0],
            p_bed[1] - self.bed_offset[1],
            p_bed[2] - self.bed_offset[2],
        ]
    }

    #[inline]
    pub fn to_bed(&self, p_model: V3) -> V3 {
        [
            p_model[0] + self.bed_offset[0],
            p_model[1] + self.bed_offset[1],
            p_model[2] + self.bed_offset[2],
        ]
    }

    /// Evaluate exact SDF at a single point in bed coordinates.
    #[inline]
    pub fn eval(&self, p_bed: V3) -> f64 {
        eval_point(&self.tape, &self.ctx, self.to_model(p_bed))
    }

    /// The same field, told which placed bodies (each sharing its context) it unites.
    pub(crate) fn with_bodies(self, bodies: Vec<Arc<Tape>>) -> Self {
        Self { bodies, ..self }
    }

    /// Mark this field as already placed in exact bed coordinates (zero additional bed offset).
    pub(crate) fn with_fixed_bed_placement(self) -> Self {
        Self {
            bed_offset: [0.0, 0.0, 0.0],
            fixed_bed_placement: true,
            ..self
        }
    }

    /// The index of the placed body nearest each point (bed coordinates), or `None` for a
    /// single-body part.
    pub fn nearest_body(&self, pts_bed: &[V3]) -> Option<Vec<usize>> {
        if self.bodies.is_empty() {
            return None;
        }
        const CHUNK: usize = 4096;
        let out: Vec<usize> = pts_bed
            .par_chunks(CHUNK)
            .flat_map_iter(|chunk| {
                let model_pts: Vec<V3> = chunk.iter().map(|&p| self.to_model(p)).collect();
                let mut best = vec![(f64::INFINITY, 0usize); model_pts.len()];
                let mut values = Vec::with_capacity(model_pts.len());
                for (i, tape) in self.bodies.iter().enumerate() {
                    values.clear();
                    eval_points(tape, &self.ctx, &model_pts, &mut values);
                    for (b, &v) in best.iter_mut().zip(&values) {
                        if v < b.0 {
                            *b = (v, i);
                        }
                    }
                }
                best.into_iter().map(|(_, i)| i)
            })
            .collect();
        Some(out)
    }

    /// Evaluate exact SDF at a batch of points in bed coordinates using SIMD lanes.
    pub fn eval_batch(&self, pts_bed: &[V3]) -> Vec<f64> {
        let model_pts: Vec<V3> = pts_bed.iter().map(|&p| self.to_model(p)).collect();
        let mut out = Vec::with_capacity(model_pts.len());
        eval_points(&self.tape, &self.ctx, &model_pts, &mut out);
        out
    }

    /// Evaluate `(value, [df/dx, df/dy, df/dz])` at a point in bed coordinates using
    /// Ink's exact automatic differentiation, with finite-difference fallback on singular ridges.
    pub fn eval_grad(&self, p_bed: V3) -> (f64, V3) {
        let pm = self.to_model(p_bed);
        let res = eval_grads(&self.tape, &self.ctx, &[pm]);
        let g = res[0];
        let val = g[0];
        let grad = [g[1], g[2], g[3]];
        let norm2 = grad[0] * grad[0] + grad[1] * grad[1] + grad[2] * grad[2];
        if grad.iter().all(|v| v.is_finite()) && norm2 > 1e-12 {
            return (val, grad);
        }
        let eps = 1e-5;
        let dx = eval_point(&self.tape, &self.ctx, [pm[0] + eps, pm[1], pm[2]])
            - eval_point(&self.tape, &self.ctx, [pm[0] - eps, pm[1], pm[2]]);
        let dy = eval_point(&self.tape, &self.ctx, [pm[0], pm[1] + eps, pm[2]])
            - eval_point(&self.tape, &self.ctx, [pm[0], pm[1] - eps, pm[2]]);
        let dz = eval_point(&self.tape, &self.ctx, [pm[0], pm[1], pm[2] + eps])
            - eval_point(&self.tape, &self.ctx, [pm[0], pm[1], pm[2] - eps]);
        let inv = 0.5 / eps;
        (val, [dx * inv, dy * inv, dz * inv])
    }

    /// The steepest lean (degrees) that keeps to `threshold_deg`: each layer may step out as far
    /// as the threshold allows, plus one rounding ([`f64::EPSILON`]) of the part's farthest bed
    /// coordinate, about 5e-14 mm. So a bevel at the threshold passes though it reads
    /// 45.00000000000001. This looks at the bed, not the drawing: a part drawn far from its
    /// origin must not loosen the limit.
    pub(crate) fn overhang_limit_deg(&self, threshold_deg: f64, layer_height_mm: f64) -> f64 {
        let (lo, hi) = self.bed_bounds();
        let far = lo.iter().chain(&hi).fold(0.0, |far: f64, x| far.max(x.abs()));
        let step = layer_height_mm * threshold_deg.to_radians().tan() + f64::EPSILON * far;
        step.atan2(layer_height_mm).to_degrees()
    }

    /// Evaluate sound interval bounds over an axis-aligned box in bed coordinates.
    #[inline]
    pub fn eval_interval_box(&self, lo_bed: V3, hi_bed: V3) -> I {
        let lo = self.to_model(lo_bed);
        let hi = self.to_model(hi_bed);
        eval_interval(
            &self.tape,
            &self.ctx,
            [
                I::new(lo[0], hi[0]),
                I::new(lo[1], hi[1]),
                I::new(lo[2], hi[2]),
            ],
            None,
        )
    }

    /// Evaluate sound interval partial derivatives `[df/dx, df/dy, df/dz]` over an axis-aligned
    /// box in bed coordinates.
    #[inline]
    pub fn eval_interval_grad_box(&self, lo_bed: V3, hi_bed: V3) -> [I; 3] {
        let lo = self.to_model(lo_bed);
        let hi = self.to_model(hi_bed);
        eval_interval_grad(
            &self.tape,
            &self.ctx,
            [
                I::new(lo[0], hi[0]),
                I::new(lo[1], hi[1]),
                I::new(lo[2], hi[2]),
            ],
        )
        .d
    }

    /// Narrow the compiled tape to a Z slice plane (in bed coordinates), pruning dead CSG branches.
    pub fn focus_slice(&self, z_bed: f64, xy_pad: f64) -> Arc<Tape> {
        let (blo, bhi) = self.bed_bounds();
        let lo = self.to_model([blo[0] - xy_pad, blo[1] - xy_pad, z_bed]);
        let hi = self.to_model([bhi[0] + xy_pad, bhi[1] + xy_pad, z_bed]);
        focus(&self.tape, &self.ctx, lo, hi)
    }
}

/// Initial column pitch of [`lowest_solid_z`], half a 0.4 mm bead.
const BED_COLUMN_PITCH_MM: f64 = 0.2;
/// Plane spacing of the upward scan in [`lowest_solid_z`]: half a 0.2 mm layer.
const BED_SCAN_STEP_MM: f64 = 0.1;
/// Air this deep between the interval bound and the first solid is a loose bound, not a face
/// the bisection resolved (that stops within 0.0005 mm).
const LOOSE_BOUND_MM: f64 = 0.01;

/// The lowest solid point's z in `lo..hi`, by point evaluation, when it lies more than
/// [`LOOSE_BOUND_MM`] above `lo[2]`; `None` where the bound is that tight. Nothing is solid
/// below `lo[2]` (the caller's interval bound), so every column is bisected up from there and
/// the result estimates the first crossing. An unresolved interval search can miss features.
///
/// A flat bed face shows on a coarse grid at once. Otherwise planes are scanned upward on the
/// column grid until one holds solid, and the lowest crossing is followed between columns, to
/// the tip of a point no column stands on.
fn lowest_solid_z(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> Option<f64> {
    let pitch = BED_COLUMN_PITCH_MM.max((hi[0] - lo[0]).max(hi[1] - lo[1]) / 1000.0);
    let grid = |pitch: f64| -> Vec<[f64; 2]> {
        let n = |a: usize| ((hi[a] - lo[a]) / pitch).ceil() as usize + 1;
        let (nx, ny) = (n(0), n(1));
        (0..nx * ny)
            .map(|k| {
                [
                    (lo[0] + (k % nx) as f64 * pitch).min(hi[0]),
                    (lo[1] + (k / nx) as f64 * pitch).min(hi[1]),
                ]
            })
            .collect()
    };
    // Whether each column is solid at its height; columns are independent, so across the pool.
    const CHUNK: usize = 4096;
    let solid_on = |cols: &[[f64; 2]], zs: &(dyn Fn(usize) -> f64 + Sync)| -> Vec<bool> {
        cols.par_chunks(CHUNK)
            .enumerate()
            .flat_map_iter(|(chunk, cols)| {
                let pts: Vec<V3> = cols
                    .iter()
                    .enumerate()
                    .map(|(k, c)| [c[0], c[1], zs(chunk * CHUNK + k)])
                    .collect();
                let mut values = Vec::new();
                eval_points(tape, ctx, &pts, &mut values);
                values.into_iter().map(|v| v <= 0.0)
            })
            .collect()
    };
    let tight = lo[2] + LOOSE_BOUND_MM;
    if solid_on(&grid(8.0 * pitch), &|_| tight).contains(&true) {
        return None;
    }
    let columns = grid(pitch);
    let planes = ((hi[2] - tight) / BED_SCAN_STEP_MM).ceil() as usize;
    let (z_solid, hits) = (0..=planes).find_map(|j| {
        let z = (tight + j as f64 * BED_SCAN_STEP_MM).min(hi[2]);
        let solid = solid_on(&columns, &|_| z);
        let hits: Vec<[f64; 2]> = columns
            .iter()
            .zip(&solid)
            .filter_map(|(c, &s)| s.then_some(*c))
            .collect();
        (!hits.is_empty()).then_some((z, hits))
    })?;
    if z_solid <= tight {
        return None;
    }
    // Each column's crossing between `lo[2]` (air) and `top`, to a micron; `top` itself where
    // the column stays air.
    let crossings = |cols: &[[f64; 2]], top: f64| -> Vec<f64> {
        let (mut a, mut b) = (vec![lo[2]; cols.len()], vec![top; cols.len()]);
        let halvings = ((top - lo[2]) / 1e-6).log2().ceil().clamp(1.0, 48.0) as usize;
        for _ in 0..halvings {
            let solid = solid_on(cols, &|k| 0.5 * (a[k] + b[k]));
            for (k, s) in solid.into_iter().enumerate() {
                let mid = 0.5 * (a[k] + b[k]);
                if s { b[k] = mid } else { a[k] = mid }
            }
        }
        b
    };
    let lowest = |zs: &[f64]| {
        (0..zs.len())
            .min_by(|&i, &j| zs[i].total_cmp(&zs[j]))
            .unwrap()
    };
    let zs = crossings(&hits, z_solid);
    let k = lowest(&zs);
    let (mut best, mut at) = (zs[k], hits[k]);
    // A thin foot can fit entirely between columns. Search the discarded slab
    // for solid independently of the grid and follow each witness down to its
    // own crossing. A fillet can leave the slab undecidable even in air.
    while best > tight {
        let top = [hi[0], hi[1], best - 0.0005];
        let proof = prove_empty_within(tape, None, ctx, lo, top, None, 0.0005, 0.0, 4096);
        let Verdict::Disproven { witness, .. } = proof.verdict else {
            break;
        };
        if witness[2] >= best || eval_point(tape, ctx, witness) >= 0.0 {
            break;
        }
        at = [witness[0], witness[1]];
        best = crossings(&[at], witness[2])[0];
    }
    let mut reach = pitch;
    for _ in 0..16 {
        reach *= 0.5;
        let around: Vec<[f64; 2]> = (0..9i32)
            .map(|k| {
                [
                    at[0] + (k % 3 - 1) as f64 * reach,
                    at[1] + (k / 3 - 1) as f64 * reach,
                ]
            })
            .collect();
        // A column that stays air answers `best` too: only a lower crossing moves the search.
        let zs = crossings(&around, best);
        let k = lowest(&zs);
        if zs[k] < best {
            (best, at) = (zs[k], around[k]);
        }
    }
    (best > tight).then_some(best)
}

/// Tighten the enclosing octree bounds along each axis by sound interval bisection, which
/// resolves a face to within 0.0005 mm wherever interval bounds are tight. They are not past a
/// `select`: std's `fillet-union` leaves about 0.3 r of air beside the faces its two shapes
/// share that no interval proves empty. So the bed face is then measured on the field itself
/// ([`lowest_solid_z`]): the part rests on `z_min = 0`, never on an air gap of empty layers.
pub(crate) fn refine_bounds_exact(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> (V3, V3) {
    let (mut lo, hi) = refine_bounds(tape, ctx, lo, hi, 16, BOUNDS_TOLERANCE_MM);
    if let Some(z) = lowest_solid_z(tape, ctx, lo, hi) {
        lo[2] = z;
    }
    (lo, hi)
}
pub(crate) const BOUNDS_TOLERANCE_MM: f64 = 5e-4;
fn refine_bounds(
    tape: &Tape,
    ctx: &Ctx,
    mut lo: V3,
    mut hi: V3,
    steps: usize,
    tolerance: f64,
) -> (V3, V3) {
    for axis in 0..3 {
        let span = hi[axis] - lo[axis];
        if !span.is_finite() || span <= 0.0 {
            continue;
        }
        // Tighten lower face: advance `lo[axis]` while `[lo, mid]` is strictly positive (air).
        let mut a = lo[axis];
        let mut b = hi[axis];
        for _ in 0..steps {
            let mid = 0.5 * (a + b);
            let mut box_i = [
                I::new(lo[0], hi[0]),
                I::new(lo[1], hi[1]),
                I::new(lo[2], hi[2]),
            ];
            box_i[axis] = I::new(a, mid);
            if eval_interval(tape, ctx, box_i, None).lo > 0.0 {
                a = mid;
            } else {
                b = mid;
            }
            if b - a < tolerance {
                break;
            }
        }
        lo[axis] = a;

        // Tighten upper face: pull `hi[axis]` down while `[mid, hi]` is strictly positive (air).
        let mut ua = lo[axis];
        let mut ub = hi[axis];
        for _ in 0..steps {
            let mid = 0.5 * (ua + ub);
            let mut box_i = [
                I::new(lo[0], hi[0]),
                I::new(lo[1], hi[1]),
                I::new(lo[2], hi[2]),
            ];
            box_i[axis] = I::new(mid, ub);
            if eval_interval(tape, ctx, box_i, None).lo > 0.0 {
                ub = mid;
            } else {
                ua = mid;
            }
            if ub - ua < tolerance {
                break;
            }
        }
        hi[axis] = ub;
    }
    (lo, hi)
}

/// One `--param name=value`, as `ink check` and the other plugins take it.
pub type Param = (String, ink_lang::Given);

/// Load an `.ink` file as `ink check` and the other plugins read it, with every package of
/// the language (shape claims such as `single-solid`, simulation forms such as `gravity` and
/// `study`, catalog parts) and `params` in place of their file's defaults, returning the
/// document and its display name (the file stem, or `"part"`). A valid model must not fail here
/// for a form slicing never looks at; claims and studies are read, not run.
pub(crate) fn load_ink_file(path: &Path, params: &[Param]) -> Result<(Doc, String)> {
    let doc = Doc::load_file_in(ink_catalog::registry(), path, params).map_err(|e| {
        SlicerError::InkLoad(format!("{}: {}", path.display(), format_ink_error(&e)))
    })?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("part")
        .to_string();
    Ok((doc, name))
}

/// Load an `.ink` source string with every package of the language, rejecting blank sources.
pub(crate) fn load_ink_str(src: &str, name: &str, base: &Path) -> Result<Doc> {
    if src.trim().is_empty() {
        return Err(SlicerError::InkLoad("empty .ink source".into()));
    }
    Doc::load_str_in(ink_catalog::registry(), src, name, base, &[])
        .map_err(|e| SlicerError::InkLoad(format!("{name}: {}", format_ink_error(&e))))
}

pub(crate) fn format_ink_error(e: &ink_lang::InkError) -> String {
    if e.line > 0 {
        format!("{}:{}:{}: {}", e.file, e.line, e.col, e.message)
    } else {
        e.message.clone()
    }
}

fn validate_bounds(lo: V3, hi: V3) -> Result<()> {
    for a in 0..3 {
        if !lo[a].is_finite() || !hi[a].is_finite() || hi[a] <= lo[a] {
            return Err(SlicerError::InvalidGeometry(format!(
                "degenerate or non-finite bounding box on axis {a}: {}..{}",
                lo[a], hi[a]
            )));
        }
    }
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    if size[0] < 0.05 || size[1] < 0.05 || size[2] < 0.05 {
        return Err(SlicerError::InvalidGeometry(format!(
            "part is too small to print ({:.4} x {:.4} x {:.4} mm)",
            size[0], size[1], size[2]
        )));
    }
    Ok(())
}
