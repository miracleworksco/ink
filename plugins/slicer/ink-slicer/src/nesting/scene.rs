//! Multi-part Ink assembly discovery, printable filtering, exact 90°-step Z-rotation + bed
//! translation in Ink's SDF graph, and independent SDF disjointness verification.

use super::pack::{
    NestConfig, NestLayout, NestPartInput, OverflowPart, PlacedPart, PlateLayout, SkippedPart,
    check_single_part_overflow, material_family, pack_parts,
};
use crate::error::{Result, SlicerError};
use crate::orient::{Orientation, PoseScore, choose};
use crate::profile::MachineSpec;
use crate::sdf::{
    Param, SdfField, format_ink_error, load_ink_file, load_ink_str, refine_bounds_exact,
};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_kernel::query::{Verdict, bounds, prove_empty_within};
use ink_lang::claims::{CableRole, cable_role};
use ink_lang::view::ModelView;
use ink_lang::{Doc, Item, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Which targets / bodies to select from an `.ink` document for nesting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NestSelection {
    /// Explicit list of body, assembly, or instance-path targets (`--targets a,b,c`).
    Targets(Vec<String>),
    /// Automatically discover all printable bodies/instances in the document (or inside `scope`
    /// when `--target <assembly>` is also given). With `declared_only` (`--all-printable`), only
    /// those the model declares printed; without (`--copies` of a whole file), every one not
    /// ruled out.
    AllPrintable {
        scope: Option<String>,
        declared_only: bool,
    },
}

/// One resolved nestable part holding its exact Ink SDF node and tight model bounding box.
struct ResolvedPart {
    print_plan: ink_lang::print_plan::PrintPlan,
    input: NestPartInput,
    node: NodeId,
    model_lo: V3,
    model_hi: V3,
}

/// Loaded multi-part Ink scene ready to nest onto any printer and compose any numbered plate
/// into an exact, bed-placed [`SdfField`].
pub struct NestScene {
    pub doc_name: String,
    view: ModelView,
    parts: Vec<ResolvedPart>,
    skipped_non_printable: Vec<SkippedPart>,
}

/// A filament family and the parts that declare it, for messages.
fn families_in_words(by_family: &[(&str, Vec<&str>)]) -> String {
    let each: Vec<String> = by_family
        .iter()
        .map(|(f, ids)| format!("{f} ({})", ids.join(", ")))
        .collect();
    match each.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A composed build plate backed by an exact multi-body [`SdfField`] in bed coordinates.
pub struct NestedPlate {
    pub layout: PlateLayout,
    pub field: SdfField,
    /// Independent interval/kernel proof that every placed part's exact SDF is strictly air
    /// inside every sibling part's placed bounding box.
    pub sdf_disjoint_verified: bool,
}

fn attr_str(attrs: &[(String, Value)], key: &str) -> Option<String> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| match v {
            Value::Str(s) => Some(s.trim().to_string()),
            _ => None,
        })
}

fn has_attr(attrs: &[(String, Value)], keys: &[&'static str]) -> Option<&'static str> {
    keys.iter()
        .copied()
        .find(|&key| attrs.iter().any(|(k, _)| k == key))
}

fn is_printable_process(p: &str) -> bool {
    matches!(
        p.trim().to_ascii_lowercase().as_str(),
        "fdm" | "fff" | "3d-print" | "3d_print" | "3dprint" | "print" | "printed" | "additive"
    )
}

fn is_non_printable_material(m: &str) -> bool {
    let low = m.trim().to_ascii_lowercase();
    const NON_PRINTABLE_PREFIXES: &[&str] = &[
        "aluminum",
        "aluminium",
        "steel",
        "stainless",
        "brass",
        "copper",
        "bronze",
        "titanium",
        "iron",
        "zinc",
        "fr4",
        "g10",
        "pcb",
        "glass",
        "ceramic",
        "neodymium",
        "ferrite",
        "rubber",
        "silicone",
        "pvc",
    ];
    NON_PRINTABLE_PREFIXES.iter().any(|p| {
        low == *p
            || low.starts_with(&format!("{p}-"))
            || low.starts_with(&format!("{p}_"))
            || low.starts_with(&format!("{p} "))
    })
}

fn is_non_printable_role(r: &str) -> bool {
    matches!(
        r.trim().to_ascii_lowercase().as_str(),
        "reference"
            | "support"
            | "designed-support"
            | "designed_support"
            | "support-interface"
            | "support_interface"
            | "keepout"
            | "keep-out"
            | "envelope"
    )
}

fn is_designed_support_role(r: &str) -> bool {
    matches!(
        r.trim().to_ascii_lowercase().as_str(),
        "support"
            | "designed-support"
            | "designed_support"
            | "support-interface"
            | "support_interface"
    )
}

/// Print processes that are not FDM: printed, but not by this slicer.
fn is_non_fdm_process(p: &str) -> bool {
    matches!(
        p.trim().to_ascii_lowercase().as_str(),
        "sla" | "sls" | "mjf"
    )
}

/// Whether an assembly/document [`Item`] goes on the plate for `--all-printable`: `Ok` when it
/// may, with `true` when the model declares it printed (a print process, or a print material
/// and no process), or the reason it is left off. Routed cables, generated boards and
/// harnesses, catalog and bought parts, and parts made another way never print.
fn classify_printable(
    doc: &Doc,
    it: &Item,
    role: CableRole,
    attrs: &[(String, Value)],
) -> std::result::Result<bool, String> {
    if let Some(role) = attr_str(attrs, "role")
        && is_non_printable_role(&role)
    {
        return Err(format!("role={role}"));
    }
    if role == CableRole::Cable {
        return Err("flexible cable (routed wire, not printed)".into());
    }
    if let Some(k) = has_attr(attrs, &["electronics", "harness"]) {
        return Err(format!(
            "generated board/harness ({k}: made by its fab, not printed)"
        ));
    }
    if let Some((body_name, _)) = &it.instance
        && let Some(body) = doc.body(body_name)
        && doc.body_record(body).is_some()
    {
        return Err("catalog/purchased part".into());
    }
    if let Some(process) = attr_str(attrs, "process") {
        if is_non_fdm_process(&process) {
            return Err(format!("process={process} (printed, but not by FDM)"));
        }
        if is_printable_process(&process) {
            return Ok(true);
        }
        return Err(format!("process={process}"));
    }
    if let Some(k) = has_attr(
        attrs,
        &[
            "buy",
            "mpn",
            "sku",
            "supplier",
            "vendor",
            "part_number",
            "part-number",
            "datasheet",
        ],
    ) {
        return Err(format!("purchased part ({k})"));
    }
    if let Some(mat) = attr_str(attrs, "material") {
        if is_non_printable_material(&mat) {
            return Err(format!("material={mat}"));
        }
        if material_family(Some(&mat)).is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn compile_bounds(view: &mut ModelView, node: NodeId, label: &str) -> Result<(V3, V3)> {
    let reach = view.reach(node);
    if !reach.whole {
        return Err(SlicerError::InvalidGeometry(format!(
            "part '{label}' SDF is unbounded; clip or bound the shape before nesting"
        )));
    }
    let tape = view.clipped(node);
    let Some((lo, hi, _)) = bounds(&tape, &view.ctx, reach.lo, reach.hi) else {
        return Err(SlicerError::InvalidGeometry(format!(
            "part '{label}' SDF is empty (contains no solid volume)"
        )));
    };
    let (lo, hi) = refine_bounds_exact(&tape, &view.ctx, lo, hi);
    for a in 0..3 {
        if !lo[a].is_finite() || !hi[a].is_finite() || hi[a] - lo[a] < 0.05 {
            return Err(SlicerError::InvalidGeometry(format!(
                "part '{label}' is degenerate or too small on axis {a} ({:.4}..{:.4} mm)",
                lo[a], hi[a]
            )));
        }
    }
    Ok((lo, hi))
}

/// Apply an exact rigid 2D 90°-step CCW Z-rotation plus 3D translation in Ink's SDF graph so that
/// the part's model box `[model_lo, model_hi]` maps cleanly onto `[bed_min_x, bed_min_y, 0.0]`.
pub(crate) fn transform_sdf_node(
    g: &mut Graph,
    node: NodeId,
    model_lo: V3,
    model_hi: V3,
    bed_min_xy: [f64; 2],
    rot_deg: u16,
) -> Result<NodeId> {
    let vx = g.var(Var::X);
    let vy = g.var(Var::Y);
    let vz = g.var(Var::Z);
    let z_off = g.constant(model_lo[2]);
    let zm = g.add(vz, z_off);
    let [bx0, by0] = bed_min_xy;

    let (xm, ym) = match rot_deg % 360 {
        0 => {
            let cx = g.constant(model_lo[0] - bx0);
            let cy = g.constant(model_lo[1] - by0);
            (g.add(vx, cx), g.add(vy, cy))
        }
        90 => {
            // Forward: (u, v) -> (d - v, u); Inverse: u = y_b - by0, v = d - (x_b - bx0)
            let cx = g.constant(model_lo[0] - by0);
            let cy = g.constant(model_hi[1] + bx0);
            (g.add(vy, cx), g.sub(cy, vx))
        }
        180 => {
            // Forward: (u, v) -> (w - u, d - v)
            let cx = g.constant(model_hi[0] + bx0);
            let cy = g.constant(model_hi[1] + by0);
            (g.sub(cx, vx), g.sub(cy, vy))
        }
        270 => {
            // Forward: (u, v) -> (v, w - u); Inverse: u = w - (y_b - by0), v = x_b - bx0
            let cx = g.constant(model_hi[0] + by0);
            let cy = g.constant(model_lo[1] - bx0);
            (g.sub(cx, vy), g.add(vx, cy))
        }
        other => {
            return Err(SlicerError::InvalidConfig(format!(
                "unsupported nesting Z rotation {other} deg (expected 0, 90, 180, or 270)"
            )));
        }
    };
    Ok(g.subst(node, &[(Var::X, xm), (Var::Y, ym), (Var::Z, zm)]))
}

fn verify_tapes_disjoint(
    placed_parts: &[PlacedPart],
    tapes: &[Arc<Tape>],
    ctx: &Ctx,
    spacing_mm: f64,
) -> Result<bool> {
    if tapes.len() <= 1 {
        return Ok(true);
    }
    // When spacing_mm == 0, adjacent parts are allowed to touch on a shared plane; inset the
    // probe box by 1e-4 mm so touching faces pass while any interior penetration fails.
    let inset = if spacing_mm > 1e-6 { 0.0 } else { 1e-4 };
    for i in 0..tapes.len() {
        for j in 0..tapes.len() {
            if i == j {
                continue;
            }
            let (mut blo, mut bhi) = placed_parts[j].bed_bounds_mm;
            if inset > 0.0 {
                for a in 0..2 {
                    if bhi[a] - blo[a] > 4.0 * inset {
                        blo[a] += inset;
                        bhi[a] -= inset;
                    }
                }
            }
            let iv = eval_interval(
                &tapes[i],
                ctx,
                [
                    I::new(blo[0], bhi[0]),
                    I::new(blo[1], bhi[1]),
                    I::new(blo[2], bhi[2]),
                ],
                None,
            );
            if iv.lo > 0.0 {
                continue;
            }
            // Fallback for shapes with loose interval bounds (e.g. fillet-union): ask kernel
            // branch-and-bound emptiness prover to certify `tape[i] > 0` across `part[j]`'s box.
            let proof = prove_empty_within(&tapes[i], None, ctx, blo, bhi, None, 0.05, 0.0, 2048);
            match proof.verdict {
                Verdict::Proven => {}
                Verdict::Disproven { witness, .. } => {
                    return Err(SlicerError::VerificationFailed(format!(
                        "nested part '{}' SDF penetrates sibling '{}' bounding box at {:?}",
                        placed_parts[i].instance_id, placed_parts[j].instance_id, witness
                    )));
                }
                Verdict::Unknown { .. } => return Ok(false),
            }
        }
    }
    Ok(true)
}

impl NestScene {
    /// Load an `.ink` file and resolve the requested multi-part selection (with `copies` per
    /// selected part, minimum 1), its params given `params`.
    pub fn from_ink_file(
        path: &Path,
        selection: &NestSelection,
        copies: usize,
        params: &[Param],
    ) -> Result<Self> {
        let (doc, name) = load_ink_file(path, params)?;
        Self::from_doc(doc, name, selection, copies, params)
    }

    /// Load an `.ink` source string and resolve the requested multi-part selection.
    pub fn from_ink_str(
        src: &str,
        name: &str,
        base: &Path,
        selection: &NestSelection,
        copies: usize,
    ) -> Result<Self> {
        let doc = load_ink_str(src, name, base)?;
        Self::from_doc(doc, name.to_string(), selection, copies, &[])
    }

    fn from_doc(
        doc: Doc,
        doc_name: String,
        selection: &NestSelection,
        copies: usize,
        params: &[Param],
    ) -> Result<Self> {
        if copies == 0 || copies > 256 {
            return Err(SlicerError::InvalidConfig(format!(
                "--copies must be in 1..=256, got {copies}"
            )));
        }
        let mut view = doc
            .pose(params, 0.0)
            .map_err(SlicerError::InkLoad)?
            .view(doc);
        let mut base_parts: Vec<ResolvedPart> = Vec::new();
        let mut skipped: Vec<SkippedPart> = Vec::new();

        match selection {
            NestSelection::Targets(targets) => {
                if targets.is_empty() {
                    return Err(SlicerError::InvalidConfig(
                        "--targets requires at least one target name".into(),
                    ));
                }
                for target in targets {
                    let items = view.doc.items(target).map_err(SlicerError::InkLoad)?;
                    let items = view
                        .all_available(items, |_| Vec::new())
                        .map_err(|e| SlicerError::InkLoad(format_ink_error(&e)))?;
                    if items.is_empty() {
                        return Err(SlicerError::InvalidGeometry(format!(
                            "target '{target}' produced no geometry items"
                        )));
                    }
                    let mut nodes = Vec::with_capacity(items.len());
                    let mut mat = None;
                    let mut proc = None;
                    let mut body_name = None;
                    let mut print_plan = ink_lang::print_plan::PrintPlan::default();
                    for it in &items {
                        let attrs = view.doc.placed_attrs(it);
                        if let Some(role) = attr_str(&attrs, "role")
                            && is_designed_support_role(&role)
                        {
                            return Err(SlicerError::InvalidConfig(format!(
                                "target '{target}' includes designed support body '{}'; nest printable part bodies separately or slice single-part with --supports",
                                it.label
                            )));
                        }
                        if mat.is_none() {
                            mat = attr_str(&attrs, "material");
                        }
                        if proc.is_none() {
                            proc = attr_str(&attrs, "process");
                        }
                        if body_name.is_none() && items.len() == 1 {
                            body_name = it.instance.as_ref().map(|(b, _)| b.clone());
                        }
                        let mut item = it.clone();
                        let plan = ink_lang::print_plan::PrintPlan::read(&view.doc, it)
                            .map_err(SlicerError::InvalidConfig)?;
                        if items.len() > 1 && plan != Default::default() {
                            return Err(SlicerError::InvalidConfig(format!(
                                "{} has print instructions. Nest its body separately.",
                                it.label
                            )));
                        }
                        print_plan = plan;
                        crate::orient::place_for_print(&mut view, &mut item, plan)?;
                        nodes.push(view.doc.placed_field(&item));
                    }
                    let combined = nodes[1..]
                        .iter()
                        .fold(nodes[0], |acc, &n| view.doc.g.min(acc, n));
                    let (lo, hi) = compile_bounds(&mut view, combined, target)?;
                    base_parts.push(ResolvedPart {
                        print_plan,
                        input: NestPartInput {
                            instance_id: target.clone(),
                            target: target.clone(),
                            body_name,
                            copy_index: 1,
                            orientation: print_plan.orient.unwrap_or_default(),
                            size_mm: [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]],
                            material: mat,
                            process: proc,
                        },
                        node: combined,
                        model_lo: lo,
                        model_hi: hi,
                    });
                }
            }
            NestSelection::AllPrintable {
                scope,
                declared_only,
            } => {
                let items = match scope {
                    Some(t) => view.doc.items(t).map_err(SlicerError::InkLoad)?,
                    None => view.doc.default_items().map_err(SlicerError::InkLoad)?,
                };
                let items = view
                    .all_available(items, |_| Vec::new())
                    .map_err(|e| SlicerError::InkLoad(format_ink_error(&e)))?;
                if items.is_empty() {
                    return Err(SlicerError::InvalidGeometry(
                        "document produced no geometry items".into(),
                    ));
                }
                for it in &items {
                    let attrs = view.doc.placed_attrs(it);
                    let role = cable_role(&view.doc, &view.ctx, it)
                        .map_err(|e| SlicerError::InkLoad(format_ink_error(&e)))?;
                    let why = match classify_printable(&view.doc, it, role, &attrs) {
                        Ok(false) if *declared_only => Err(
                            "no print process or print material: add (attr process \"3d-print\")"
                                .to_string(),
                        ),
                        Ok(_) => Ok(()),
                        Err(reason) => Err(reason),
                    };
                    if let Err(reason) = why {
                        skipped.push(SkippedPart {
                            name: it.label.clone(),
                            reason,
                        });
                        continue;
                    }
                    let mut item = it.clone();
                    let print_plan = ink_lang::print_plan::PrintPlan::read(&view.doc, it)
                        .map_err(SlicerError::InvalidConfig)?;
                    crate::orient::place_for_print(&mut view, &mut item, print_plan)?;
                    let node = view.doc.placed_field(&item);
                    let (lo, hi) = compile_bounds(&mut view, node, &it.label)?;
                    let body_name = it.instance.as_ref().map(|(b, _)| b.clone());
                    base_parts.push(ResolvedPart {
                        print_plan,
                        input: NestPartInput {
                            instance_id: it.label.clone(),
                            target: it.label.clone(),
                            body_name,
                            copy_index: 1,
                            orientation: print_plan.orient.unwrap_or_default(),
                            size_mm: [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]],
                            material: attr_str(&attrs, "material"),
                            process: attr_str(&attrs, "process"),
                        },
                        node,
                        model_lo: lo,
                        model_hi: hi,
                    });
                }
                if base_parts.is_empty() {
                    let why = if skipped.is_empty() {
                        "document has no printable bodies".to_string()
                    } else {
                        let names: Vec<String> = skipped
                            .iter()
                            .take(6)
                            .map(|s| format!("{} ({})", s.name, s.reason))
                            .collect();
                        format!(
                            "no printable parts found after skipping {} non-printable item(s): {}",
                            skipped.len(),
                            names.join(", ")
                        )
                    };
                    return Err(SlicerError::InvalidGeometry(why));
                }
            }
        }

        // Expand copies and assign deterministic unique `instance_id`s whenever a label repeats.
        let mut raw_counts: HashMap<String, usize> = HashMap::new();
        for p in &base_parts {
            *raw_counts.entry(p.input.target.clone()).or_insert(0) += copies;
        }
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut expanded = Vec::with_capacity(base_parts.len() * copies);
        for p in base_parts {
            let total_for_target = raw_counts[&p.input.target];
            for _ in 0..copies {
                let idx = seen
                    .entry(p.input.target.clone())
                    .and_modify(|c| *c += 1)
                    .or_insert(1);
                let copy_index = *idx;
                let instance_id = if total_for_target > 1 {
                    format!("{}#{copy_index}", p.input.target)
                } else {
                    p.input.target.clone()
                };
                expanded.push(ResolvedPart {
                    print_plan: p.print_plan,
                    input: NestPartInput {
                        instance_id,
                        copy_index,
                        ..p.input.clone()
                    },
                    node: p.node,
                    model_lo: p.model_lo,
                    model_hi: p.model_hi,
                });
            }
        }

        Ok(Self {
            doc_name,
            view,
            parts: expanded,
            skipped_non_printable: skipped,
        })
    }

    /// Keep one filament family on the plate, as `plate` (the family `--material` prints, `None`
    /// when its name says none) and `explicit` (the material was asked for) allow:
    /// - asked for: parts declaring another family leave the plate when `drop_others` (they are
    ///   listed as skipped, with the `--material` that prints them), else are refused;
    /// - not asked for: parts declaring two families are refused, and the one family they all
    ///   declare is returned when the plate's default prints another.
    ///
    /// Parts that declare no family go with any.
    pub fn settle_material(
        &mut self,
        plate: Option<&'static str>,
        explicit: bool,
        drop_others: bool,
    ) -> Result<Option<&'static str>> {
        let mut by_family: Vec<(&'static str, Vec<&str>)> = Vec::new();
        for p in &self.parts {
            if let Some(f) = material_family(p.input.material.as_deref()) {
                match by_family.iter_mut().find(|(g, _)| *g == f) {
                    Some((_, ids)) => ids.push(&p.input.instance_id),
                    None => by_family.push((f, vec![&p.input.instance_id])),
                }
            }
        }
        if explicit && let Some(plate) = plate {
            let others: Vec<(&'static str, Vec<&str>)> =
                by_family.into_iter().filter(|(f, _)| *f != plate).collect();
            if others.is_empty() {
                return Ok(None);
            }
            let others = families_in_words(&others);
            if !drop_others {
                return Err(SlicerError::InvalidConfig(format!(
                    "this plate prints {plate}, but {others} declare another material: slice them with that --material"
                )));
            }
            let mut kept = Vec::with_capacity(self.parts.len());
            for p in std::mem::take(&mut self.parts) {
                match material_family(p.input.material.as_deref()) {
                    Some(f) if f != plate => self.skipped_non_printable.push(SkippedPart {
                        name: p.input.instance_id.clone(),
                        reason: format!(
                            "material {f}; this plate prints {plate}: slice it with --material {f}"
                        ),
                    }),
                    _ => kept.push(p),
                }
            }
            self.parts = kept;
            if self.parts.is_empty() {
                return Err(SlicerError::InvalidGeometry(format!(
                    "no part prints in {plate}: the parts declare {others}"
                )));
            }
            return Ok(None);
        }
        match by_family.as_slice() {
            [] => Ok(None),
            [(f, _)] => Ok((Some(*f) != plate).then_some(*f)),
            _ => Err(SlicerError::InvalidConfig(format!(
                "parts declare {}: one plate prints one material, so slice each with its --material",
                families_in_words(&by_family)
            ))),
        }
    }

    /// The parts no axis-aligned pose (`--orient auto`'s six, each turned 90 degrees on the bed
    /// when `config` allows) fits on `machine`'s usable bed, named with their size as the
    /// layout's overflow names them, before any pose is sliced.
    pub fn unfit_in_any_pose(
        &self,
        machine: &MachineSpec,
        config: &NestConfig,
    ) -> Vec<OverflowPart> {
        self.parts
            .iter()
            .filter_map(|p| {
                if p.print_plan.orient.is_some() {
                    return check_single_part_overflow(&p.input, machine, config);
                }
                let [x, y, z] = p.input.size_mm;
                let fits = [[x, y, z], [x, z, y], [z, y, x]]
                    .into_iter()
                    .any(|size_mm| {
                        let posed = NestPartInput {
                            size_mm,
                            ..p.input.clone()
                        };
                        check_single_part_overflow(&posed, machine, config).is_none()
                    });
                let mut ov = check_single_part_overflow(&p.input, machine, config)?;
                if fits {
                    return None;
                }
                ov.reason = format!(
                    "{:.2} x {:.2} x {:.2} mm fits no --orient auto pose: {}",
                    x, y, z, ov.reason
                );
                Some(ov)
            })
            .collect()
    }

    /// `--orient auto` on every part, copies sharing their part's pose (see [`crate::orient`]):
    /// `score` slices one pose of one part alone on the bed. Returns each part's scores.
    pub fn orient_auto(
        &mut self,
        score: impl Fn(Orientation, &SdfField) -> Result<PoseScore> + Sync,
    ) -> Result<Vec<(String, Vec<PoseScore>)>> {
        let mut posed: HashMap<NodeId, (Orientation, NodeId, V3, V3)> = HashMap::new();
        let mut scores = Vec::new();
        for i in 0..self.parts.len() {
            if self.parts[i].print_plan.orient.is_some() {
                continue;
            }
            let src = self.parts[i].node;
            let (o, node, lo, hi) = match posed.entry(src) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let label = self.parts[i].input.target.clone();
                    let view = &mut self.view;
                    let field = |view: &mut ModelView, node, lo, hi| -> Result<_> {
                        let f = SdfField::from_tape(
                            &label,
                            view.clipped(node),
                            view.ctx.clone(),
                            lo,
                            hi,
                        )?;
                        Ok((node, lo, hi, f))
                    };
                    let as_placed =
                        field(view, src, self.parts[i].model_lo, self.parts[i].model_hi)?;
                    let others = || {
                        Orientation::ALL[1..]
                            .iter()
                            .map(|&o| {
                                let node = o.apply(&mut view.doc.g, src);
                                let (lo, hi) = compile_bounds(view, node, &label)?;
                                Ok((o, field(view, node, lo, hi)?))
                            })
                            .collect()
                    };
                    let (o, (node, lo, hi, _), s) =
                        choose(as_placed, others, |o, c| score(o, &c.3))?;
                    scores.push((label, s));
                    *e.insert((o, node, lo, hi))
                }
            };
            let p = &mut self.parts[i];
            (p.input.orientation, p.node, p.model_lo, p.model_hi) = (o, node, lo, hi);
            p.input.size_mm = std::array::from_fn(|a| hi[a] - lo[a]);
        }
        Ok(scores)
    }

    pub(crate) fn supports(&self) -> Result<Option<bool>> {
        let mut choice = None;
        for on in self.parts.iter().filter_map(|p| p.print_plan.supports) {
            if choice.is_some_and(|s| s != on) {
                return Err(SlicerError::InvalidConfig(
                    "Parts disagree on supports. Nest them separately.".into(),
                ));
            }
            choice = Some(on);
        }
        Ok(choice)
    }

    /// Compute the multi-plate build-plate layout for `machine` and `config`.
    pub fn plan_layout(&self, machine: &MachineSpec, config: &NestConfig) -> Result<NestLayout> {
        let inputs: Vec<NestPartInput> = self.parts.iter().map(|p| p.input.clone()).collect();
        pack_parts(&inputs, machine, config, self.skipped_non_printable.clone())
    }

    /// Compose one numbered plate (`plate_number` is 1-based) from `layout` into an exact
    /// multi-body [`SdfField`] placed in machine bed coordinates, and verify SDF disjointness.
    pub fn compose_plate(
        &mut self,
        layout: &NestLayout,
        plate_number: usize,
    ) -> Result<NestedPlate> {
        if plate_number == 0 || plate_number > layout.plates.len() {
            return Err(SlicerError::InvalidConfig(format!(
                "plate index {plate_number} out of range (layout has {} plate(s))",
                layout.plates.len()
            )));
        }
        let plate = layout.plates[plate_number - 1].clone();
        let by_id: HashMap<&str, usize> = self
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| (p.input.instance_id.as_str(), i))
            .collect();

        let mut placed_nodes = Vec::with_capacity(plate.parts.len());
        let mut placed_tapes = Vec::with_capacity(plate.parts.len());
        for pp in &plate.parts {
            let idx = *by_id.get(pp.instance_id.as_str()).ok_or_else(|| {
                SlicerError::InvalidConfig(format!(
                    "plate {} references unknown part '{}'",
                    plate.plate, pp.instance_id
                ))
            })?;
            let src = &self.parts[idx];
            let node = transform_sdf_node(
                &mut self.view.doc.g,
                src.node,
                src.model_lo,
                src.model_hi,
                [pp.bed_bounds_mm.0[0], pp.bed_bounds_mm.0[1]],
                pp.rotation_z_deg,
            )?;
            let tape = self.view.clipped(node);
            placed_nodes.push((pp.instance_id.clone(), node));
            placed_tapes.push(tape);
        }

        let sdf_disjoint_verified = verify_tapes_disjoint(
            &plate.parts,
            &placed_tapes,
            &self.view.ctx,
            layout.spacing_mm,
        )?;

        let (combined, regions) = crate::sdf::source_union(&mut self.view, &placed_nodes);
        let plate_tape = self.view.clipped(combined);
        let bodies = if placed_tapes.len() > 1 {
            placed_tapes
        } else {
            Vec::new()
        };
        let plate_name = if layout.plate_count > 1 {
            format!("{}-plate{}", self.doc_name, plate.plate)
        } else if plate.parts.len() == 1 {
            plate.parts[0].instance_id.clone()
        } else {
            format!("{}-plate1", self.doc_name)
        };
        let (cluster_lo, cluster_hi) = plate.cluster_bounds_mm;
        let mut field = SdfField::from_tape(
            plate_name,
            plate_tape,
            self.view.ctx.clone(),
            cluster_lo,
            cluster_hi,
        )?
        .with_bodies(bodies)
        .with_fixed_bed_placement();
        field.sources = Some(format!("{:032x}", self.view.doc.sources()));
        field.regions = regions;

        Ok(NestedPlate {
            layout: plate,
            field,
            sdf_disjoint_verified,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_sdf_node_exact_across_all_four_90deg_rotations() {
        // Asymmetric L-shape: model bounds X in [10, 30] (w=20), Y in [5, 15] (d=10), Z in [2, 6] (h=4).
        // Marker pin sits in the local quadrant u in [14, 18], v in [2, 4] (i.e. x in [24, 28], y in [7, 9]).
        let src = r#"(import "std")
        (body pin
          (shape
            (min
              (move (extrude-z (rect-2d 20 10) 2 6) 20 10 0)
              (move (extrude-z (rect-2d 4 2) 2 10) 26 8 0))))
        "#;
        let doc = load_ink_str(src, "pin", Path::new(".")).unwrap();
        let mut view = doc.pose(&[], 0.0).unwrap().view(doc);
        let items = view.doc.items("pin").unwrap();
        let node = view.doc.placed_field(&items[0]);
        let (lo, hi) = compile_bounds(&mut view, node, "pin").unwrap();
        let w = hi[0] - lo[0];
        let d = hi[1] - lo[1];
        assert!((w - 20.0).abs() < 0.01 && (d - 10.0).abs() < 0.01);

        let bx0 = 50.0;
        let by0 = 40.0;
        // Local center of the tall pin (z in [2, 10] => bed z in [0, 8]): u = 16, v = 3.
        let (u, v) = (16.0, 3.0);
        let expected_local = [
            (0u16, (u, v), (w, d)),
            (90u16, (d - v, u), (d, w)),
            (180u16, (w - u, d - v), (w, d)),
            (270u16, (v, w - u), (d, w)),
        ];

        for (rot, (dx, dy), (pw, pd)) in expected_local {
            let placed =
                transform_sdf_node(&mut view.doc.g, node, lo, hi, [bx0, by0], rot).unwrap();
            let tape = view.clipped(placed);
            let field = SdfField::from_tape(
                format!("rot{rot}"),
                tape,
                view.ctx.clone(),
                [bx0, by0, 0.0],
                [bx0 + pw, by0 + pd, hi[2] - lo[2]],
            )
            .unwrap()
            .with_fixed_bed_placement();

            // At bed z = 6.0 (above base height 4, inside tall pin height 8), ONLY the pin is solid.
            let hit = [bx0 + dx, by0 + dy, 6.0];
            let miss = [bx0 + (pw - dx), by0 + (pd - dy), 6.0];
            assert!(
                field.eval(hit) < -0.5,
                "rot {rot}: expected pin solid at {hit:?}, got {}",
                field.eval(hit)
            );
            assert!(
                field.eval(miss) > 0.5,
                "rot {rot}: expected air at {miss:?}, got {}",
                field.eval(miss)
            );
        }
    }
}
