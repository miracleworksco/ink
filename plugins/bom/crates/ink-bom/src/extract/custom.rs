//! Custom (fabricated) parts: grouped by body definition and geometry, measured once per unique
//! shape, and classified for 3D printing, CNC/laser, or left unclassified with a reason.

use super::BomOptions;
use super::attrs::Weight;
use super::mirror::eval_scalar;
use super::{Extractor, Resolution, capped, display_name, mirror};
use crate::fab::{self, CustomPart, Fab};
use crate::mass::{Measure, round_grams};
use crate::types::{MachinedPart, PrintPart, UnclassifiedPart};
use ink::eval::{Ctx, eval_interval, eval_interval_grad, eval_point, eval_points};
use ink::graph::{Graph, NodeId};
use ink::interval::I;
use ink::lang::print_plan::{Orientation, PrintPlan};
use ink::lang::{Body, Item};
use ink::query::{Extent, Tight, Until, bounds_with_limit, extent, focus, measured, round_bound, tight_box};
use ink::stop::{Limit, Stopped};
use ink::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Search window (mm) for a custom shape's extent; parts are drawn in place, so it is generous.
const EXTENT_WINDOW_MM: f64 = 5000.0;
/// How close (mm) each face of a measured envelope is shaved to the solid: a tenth of the
/// 0.001 mm the envelope is reported to.
const FACE_TOL_MM: f64 = 1e-4;
/// Cells the blind-feature search may look at before it gives up. Cells follow edge length over
/// thickness, so a large thin sheet can take hundreds of thousands.
const BLIND_CELLS: usize = 1_000_000;
/// Cells narrower than the thickness over this are not halved again.
const BLIND_FLOOR: f64 = 64.0;
/// Number of samples in a column, evenly spaced from face to face.
const BLIND_DEPTHS: usize = 5;
/// Surface-area octree resolution (cells across longest axis) for FDM shell+infill estimation.
const PRINT_SURFACE_CELLS: f64 = 128.0;

/// Custom items grouped as identical parts: same body definition, same geometry and the same
/// hand (placed through a mirror and not its own mirror image: its other hand), with whether the
/// body's file is a catalog file without a record and how many of the group are placed through a
/// mirror.
pub(super) type CustomGroups = BTreeMap<(String, NodeId, bool), (Vec<usize>, bool, usize)>;

/// A single shape may be printed in one material and machined in another.
#[derive(Clone, Copy, Default)]
pub(super) struct ShapeNeeds {
    custom: bool,
    surface: bool,
    depth: bool,
}

/// Measure each shape once. Bought parts only need a volume, so refine their envelope only
/// if the volume needs it.
pub(super) fn measure_all(g: &Graph, jobs: BTreeMap<NodeId, ShapeNeeds>, by_mass: &HashSet<NodeId>, ctx: &Ctx, opts: &BomOptions) -> HashMap<NodeId, Geometry> {
    let accuracy = opts.volume_accuracy.unwrap_or(0.05).clamp(1e-4, 0.5);
    let jobs: Vec<_> = jobs.into_iter().collect();
    jobs.into_par_iter()
        .with_max_len(1)
        .map(|(n, needs)| {
            let tape = Arc::new(Tape::new(g, n));
            let volume = !opts.skip_volume || !needs.custom;
            (n, measure_shape(&tape, ctx, volume, needs, accuracy, by_mass.contains(&n) && opts.volume_accuracy.is_none()))
        })
        .collect()
}

pub(super) fn measure_flat_blanks(g: &Graph, jobs: BTreeMap<NodeId, f64>, ctx: &Ctx) -> HashMap<NodeId, Tight> {
    jobs.into_par_iter().filter_map(|(n, th)| measure_flat_extent_mm(g, n, th, ctx).map(|ext| (n, ext))).collect()
}

/// Bound the full flat blank, including components outside the initial search window.
/// Cap the 2D outline in Z as in sheet-flat so its extent can be proved in 3D.
fn measure_flat_extent_mm(g: &Graph, outline_2d: NodeId, thickness_mm: f64, ctx: &Ctx) -> Option<Tight> {
    use ink::graph::{BinOp, UnOp, Var};
    use ink::tape::{Ins, Op};

    let flat = Tape::new(g, outline_2d);
    let z = flat.len() as u32;
    let ins = |op, a, b| Ins { op, out: 0, a, b, c: 0 };
    let tape = Arc::new(flat.appended(&[
        ins(Op::Var(Var::Z), 0, 0),
        ins(Op::Const(thickness_mm), 0, 0),
        ins(Op::Bin(BinOp::Sub), z, z + 1),
        ins(Op::Un(UnOp::Neg), z, 0),
        ins(Op::Bin(BinOp::Max), z + 2, z + 3),
        ins(Op::Bin(BinOp::Max), z - 1, z + 4),
    ]));
    let w = EXTENT_WINDOW_MM;
    let Extent::Bounded(lo, hi) = extent(&tape, ctx, ([-w; 3], [w; 3])) else { return None };
    tighten_axes(&tape, ctx, lo, hi, &[0, 1]).ok()?
}

/// The attributes of a part to make that its line reads, or that say nothing of what arrives.
/// (A thickness or a length is read as a number: one in words is a note.)
const MADE_READS: &[&str] = &["material", "material-note", "part-number"];

/// The ways to make a part that are read whole. `cnc mill from bar stock` says more than the line does, and goes with it as a note.
fn plain_process(how: &str) -> bool {
    const PLAIN: &[&str] = &[
        "fdm",
        "fff",
        "sla",
        "sls",
        "mjf",
        "3d-print",
        "3d-printed",
        "print",
        "printed",
        "cnc",
        "cnc-mill",
        "mill",
        "milled",
        "cnc-turn",
        "turn",
        "turned",
        "lathe",
        "laser",
        "laser-cut",
        "waterjet",
        "sheet-metal",
    ];
    PLAIN.contains(&&*how.trim().to_ascii_lowercase().replace([' ', '_'], "-"))
}

impl Extractor<'_> {
    pub(super) fn custom_groups(&self, items: &[Item], resolved: &[(usize, Resolution)], ctx: &Ctx) -> CustomGroups {
        let mut groups: CustomGroups = BTreeMap::new();
        let mut proven = HashMap::new();
        for &(k, ref r) in resolved {
            if let Resolution::Custom { catalog_file_without_record } = r {
                let it = &items[k];
                let Some((name, xf)) = &it.instance else {
                    groups.entry((it.label.clone(), it.shape, false)).or_insert_with(|| (Vec::new(), *catalog_file_without_record, 0)).0.push(k);
                    continue;
                };
                let mirrored = mirror::inside_out(&self.doc.g, xf, ctx);
                let other_hand = mirrored && !mirror::own_mirror_image(&self.doc.g, it.shape, ctx, &mut proven);
                let g = groups.entry((name.clone(), it.shape, other_hand)).or_insert_with(|| (Vec::new(), *catalog_file_without_record, 0));
                g.0.push(k);
                g.2 += usize::from(mirrored);
            }
        }
        groups
    }

    pub(super) fn custom_measurements(
        &self,
        items: &[Item],
        groups: &CustomGroups,
        routed_cuts: &HashMap<usize, f64>,
        routed: &HashMap<usize, Vec<String>>,
    ) -> BTreeMap<NodeId, ShapeNeeds> {
        let mut jobs = BTreeMap::<NodeId, ShapeNeeds>::new();
        for ((name, shape, _), (members, catalog_file_without_record, _)) in groups {
            let needs = jobs.entry(*shape).or_default();
            needs.custom = true;
            if *catalog_file_without_record {
                continue;
            }
            let k = members[0];
            let it = &items[k];
            let body = self.item_body(it);
            let text = |key| self.item_attr_text(it, body, key);
            let number = |key| self.item_attr_number(it, body, key);
            match fab::measurement(&CustomPart {
                name: &display_name(name),
                material: text("material").as_deref(),
                material_note: text("material-note").as_deref(),
                cut_length_mm: number("cut-length-mm").or_else(|| number("cut-length")).map(round3).or_else(|| routed_cuts.get(&k).copied()),
                process: text("process").as_deref(),
                fabrication: text("fabrication").as_deref(),
                stock: text("stock").as_deref(),
                density_g_cm3: self.item_density(it, body),
                coil: self.item_is_coil(it, body),
                routed: routed.contains_key(&k),
                unresolved_fold: body.is_some_and(|b| b.folded),
                ..CustomPart::default()
            }) {
                Some(fab::Measurement::FdmSurface) => needs.surface = true,
                Some(fab::Measurement::BlindFeatures) => needs.depth = true,
                None => {}
            }
        }
        jobs
    }

    pub(super) fn flat_patterns(&self, items: &[Item], groups: &CustomGroups) -> BTreeMap<NodeId, f64> {
        groups
            .values()
            .filter_map(|(members, catalog, _)| {
                if *catalog {
                    return None;
                }
                let sheet = self.item_body(&items[members[0]])?.folded_sheet(&self.doc.g, self.ctx)?;
                Some((sheet.flat_outline, sheet.thickness_mm))
            })
            .collect()
    }

    pub(super) fn custom_parts(
        &mut self,
        items: &[Item],
        groups: CustomGroups,
        geometry: &HashMap<NodeId, Geometry>,
        flat_blanks: &HashMap<NodeId, Tight>,
        routed_cuts: &HashMap<usize, f64>,
        routed: &HashMap<usize, Vec<String>>,
        units: usize,
    ) -> (Vec<PrintPart>, Vec<MachinedPart>, Vec<UnclassifiedPart>) {
        let (mut prints, mut machined, mut unclassified) = (Vec::new(), Vec::new(), Vec::new());
        let body_file_of = |body: Option<&Body>| {
            body.map(|b| self.doc.home_of(b)).map(|file| self.resolve_file(file).map_or_else(|| file.to_owned(), |p| p.to_string_lossy().into_owned())).unwrap_or_default()
        };
        // Files that define a bare board (`process "pcb"`): their other bodies are board hardware.
        let board_files: std::collections::HashSet<String> = groups
            .values()
            .filter_map(|(members, ..)| {
                let it = &items[members[0]];
                let body = self.item_body(it);
                let process = self.item_attr_text(it, body, "process").or_else(|| self.item_attr_text(it, body, "fabrication"))?;
                process.to_ascii_lowercase().contains("pcb").then(|| body_file_of(body))
            })
            .filter(|f| !f.is_empty())
            .collect();
        for ((name, shape, mirrored), (members, catalog_file_without_record, placed_mirrored)) in groups {
            let it = &items[members[0]];
            let geo = geometry.get(&shape).cloned().unwrap_or_default();
            let (envelope_mm, no_stock) = match geo.envelope {
                Envelope::Measured(mm) => (mm, None),
                Envelope::Empty => ([0.0; 3], Some("empty shape. Nothing to fabricate")),
                Envelope::Unproven => ([0.0; 3], Some("finite extent not proven. Size unknown (shown as zeros). No fabrication estimate")),
                Envelope::Stopped => ([0.0; 3], Some("extent search stopped. Size unknown (shown as zeros). No fabrication estimate")),
            };
            let body = self.item_body(it);
            let folded = body.filter(|b| !catalog_file_without_record && b.folded);
            let sheet_spec = folded.and_then(|b| b.folded_sheet(&self.doc.g, self.ctx));
            let blank = sheet_spec.as_ref().and_then(|s| flat_blanks.get(&s.flat_outline)).map(|t| reported::<2>(t, "flat blank"));
            let sheet_flat_blank_mm = blank.as_ref().map(|(size, _)| *size);
            let paths = capped(members.iter().map(|&k| items[k].label.clone()).collect());
            let qty = members.len().saturating_mul(units.max(1));
            let display = display_name(&name);
            let id = format!("custom:{}", name);
            // Each piece weighed as `ink mass` weighs it: total is theirs, unit is the mean.
            let weights: Vec<Weight> = members.iter().map(|&k| self.weight(&items[k], body)).collect();
            let doubt = members.iter().find_map(|&k| self.mass_doubt(&items[k]));
            let spatial = |rho: NodeId| {
                if no_stock.is_some() {
                    return None;
                }
                let tape = Arc::new(Tape::new(&self.doc.g, shape));
                let rho_tape = Tape::new(&self.doc.g, rho);
                match ink::lang::materials::weighed_in_box(&tape, Some(&rho_tape), self.ctx) {
                    Ok(Some(m)) => Some(Measure::grams(&m, ink::query::ACCURACY)),
                    Ok(None) => Some(Measure::stated(0.0)),
                    Err(_) => None,
                }
            };
            let weigh = |w: Weight| w.over(geo.volume, spatial).or_else(|| matches!(geo.envelope, Envelope::Empty).then(|| Measure::stated(0.0)));
            let unlike = weights.iter().any(|w| *w != weights[0]);
            let refused = weights.contains(&Weight::Refused);
            let mass = if refused {
                None
            } else if unlike {
                weights.iter().try_fold(Measure::stated(0.0), |sum, w| Some(sum.plus(weigh(*w)?))).map(|m| m.scaled(1.0 / members.len() as f64))
            } else {
                weigh(weights[0])
            };
            let unweighed = refused || (unlike && mass.is_none());
            // The other hand is its own line: named so, said so, and with an id no body answers
            // to, so nothing exports the body's own shape for it.
            let other_hand = mirrored.then(|| (format!("mirror:{name}"), format!("{display} (mirror image)"), id.clone()));
            let hand = |id: &mut String, name: &mut String, why: &mut String, of: &mut Option<String>| {
                if let Some((mirror_id, mirror_name, body_id)) = &other_hand {
                    (*id, *name, *of) = (mirror_id.clone(), mirror_name.clone(), Some(body_id.clone()));
                    why.push_str(&format!("; placed through a mirror: the mirror image of {display}, another part to make (no mirror plane of its own is proven)"));
                } else if placed_mirrored > 0 {
                    why.push_str(&format!("; {placed_mirrored} of {qty} placed through a mirror: {display} has a mirror plane of its own, so its mirror image is the same part"));
                }
                if let Some(doubt) = &doubt {
                    why.push_str(&format!("; its mass is in doubt: {doubt}"));
                }
                if unlike && mass.is_some() {
                    why.push_str("; what places its pieces says they weigh unlike: the unit mass is their mean");
                }
            };
            let text = |k: &str| self.item_attr_text(it, body, k);
            let number = |k: &str| self.item_attr_number(it, body, k);
            let status = text("status");
            // A plain "length" is a cut only on known stock. A custom body must say so, or carry a routed cable path.
            let cut_length_mm = number("cut-length-mm").or_else(|| number("cut-length")).map(round3).or_else(|| routed_cuts.get(&members[0]).copied());
            // Even a stated process needs a whole-part envelope to size stock or estimate a print.
            if catalog_file_without_record || no_stock.is_some() {
                let catalog_gap = catalog_file_without_record.then_some("catalog part file without a record: no SKU, vendor, or price to buy it by");
                let mut u = UnclassifiedPart {
                    id,
                    name: display.clone(),
                    quantity: qty,
                    material: text("material"),
                    material_note: text("material-note"),
                    cut_length_mm,
                    envelope_mm,
                    solid_volume_cm3: geo.volume.map(|v| round3(v.value)),
                    unit_mass_g: mass.map(|m| round_grams(m.value)),
                    total_mass_g: mass.map(|m| round_grams(m.scaled(qty as f64).value)),
                    mass_estimate: mass.and_then(|m| m.scaled(qty as f64).estimate(Some(qty))),
                    reason: catalog_gap.into_iter().chain(no_stock).collect::<Vec<_>>().join(". "),
                    instance_paths: paths,
                    status,
                    ..Default::default()
                };
                if catalog_file_without_record {
                    u.fixes = fab::unclassified_fixes(fab::Gap::CatalogFileWithoutRecord, "", false, true);
                }
                hand(&mut u.id, &mut u.name, &mut u.reason, &mut u.mirror_image_of);
                unclassified.push(u);
                continue;
            }
            let (material, note, process, fabrication, grain) = (text("material"), text("material-note"), text("process"), text("fabrication"), text("grain"));
            let stock = text("stock");
            let density = self.item_density(it, body);
            let body_file = body_file_of(body);
            let board_file = board_files.contains(&body_file);
            let part = CustomPart {
                name: &display,
                body_file: &body_file,
                material: material.as_deref(),
                material_note: note.as_deref(),
                cut_length_mm,
                process: process.as_deref(),
                fabrication: fabrication.as_deref(),
                grain: grain.as_deref(),
                density_g_cm3: density,
                mass,
                unweighed,
                stock: stock.as_deref(),
                thickness_mm: number("thickness").or_else(|| sheet_spec.as_ref().map(|s| s.thickness_mm)),
                sheet_flat_blank_mm,
                unresolved_fold: folded.is_some() && sheet_spec.is_none(),
                sheet_bends: sheet_spec.as_ref().map(|s| s.bend_count),
                bends: sheet_spec.as_ref().map(|s| s.bends.clone()).unwrap_or_default(),
                design_notes: self.design_notes(it, |key, says| match key {
                    // Only the first of two ways is on the line.
                    "fabrication" => plain_process(says) && process.as_deref().is_none_or(|p| p.trim().eq_ignore_ascii_case(says.trim())),
                    "process" => plain_process(says),
                    _ => MADE_READS.contains(&key),
                }),
                envelope_mm,
                solid_volume_cm3: geo.volume.map(|v| round3(v.value)),
                surface_area_mm2: geo.surface_area_mm2,
                print_height: PrintPlan::read(self.doc, it).map(|plan| plan.orient).transpose().map(|pose| {
                    let pose = pose?;
                    // Only as-placed retains the assembly rotation. Project the local box onto bed Z.
                    let up = match (pose, &it.instance) {
                        (Orientation::AsPlaced, Some((_, xf))) => xf.r[2].map(|n| self.doc.scalar(n, self.ctx)),
                        _ => pose.up(),
                    };
                    let height = up.into_iter().zip(envelope_mm).map(|(v, mm)| v.abs() * mm).sum();
                    Ok((pose, height))
                }),
                has_blind_features: geo.has_blind_features == Some(true),
                board_file,
                coil: self.item_is_coil(it, body),
                routed: routed.contains_key(&members[0]),
            };
            match fab::classify_measured(&part, id, qty, paths, geo.has_blind_features.is_none(), geo.volume) {
                Fab::Print(mut p) => {
                    if let Some(n) = &geo.note {
                        p.estimation_assumptions.push_str(&format!("; {n}"));
                    }
                    hand(&mut p.id, &mut p.name, &mut p.classification_reason, &mut p.mirror_image_of);
                    p.status = status;
                    prints.push(p);
                }
                Fab::Machined(mut m) => {
                    if let Some(axis) = cutting_axis(&self.doc.g, self.ctx, shape, m.envelope_mm) {
                        let axes = ["x", "y", "z"];
                        m.cutting_axis = Some(axes[axis].into());
                        if name.contains('/') {
                            m.placed_cutting_axis = placed_axis(&self.doc.g, it, axis).map(|i| axes[i].into());
                        }
                    }
                    if let Some(n) = &geo.note {
                        m.classification_reason.push_str(&format!("; {n}"));
                    }
                    if let (Some([x, y]), Some((_, Some(note)))) = (m.flat_blank_mm, blank) {
                        m.classification_reason.push_str(&format!("; {note}"));
                        m.stock_form = format!("formed sheet, flat blank {x:.3} × {y:.3} mm plus {} mm margin ({note})", fab::SHEET_MARGIN_MM);
                    }
                    hand(&mut m.id, &mut m.name, &mut m.classification_reason, &mut m.mirror_image_of);
                    m.status = status;
                    machined.push(m);
                }
                Fab::Unclassified(mut u) => {
                    for fix in u.fixes.iter_mut().filter(|f| f.route == "buy") {
                        fix.add.retain(|attr| attr.split_whitespace().nth(1).is_none_or(|key| text(key).is_none()));
                    }
                    u.fixes.retain(|fix| !fix.add.is_empty());
                    if let Some(n) = &geo.note {
                        u.reason.push_str(&format!("; {n}"));
                    }
                    hand(&mut u.id, &mut u.name, &mut u.reason, &mut u.mirror_image_of);
                    u.status = status;
                    unclassified.push(u);
                }
            }
        }
        prints.sort_by(|a, b| a.name.cmp(&b.name));
        machined.sort_by(|a, b| (a.process as u8, &a.name).cmp(&(b.process as u8, &b.name)));
        unclassified.sort_by(|a, b| a.name.cmp(&b.name));
        (prints, machined, unclassified)
    }
}

/// Only a measured envelope can size stock. An empty shape has known zero volume,
/// unlike one whose finite extent could not be established.
#[derive(Clone, Copy, Debug, Default)]
enum Envelope {
    Measured([f64; 3]),
    Empty,
    #[default]
    Unproven,
    Stopped,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Geometry {
    envelope: Envelope,
    pub(super) volume: Option<Measure>,
    pub(super) surface_area_mm2: Option<f64>,
    has_blind_features: Option<bool>,
    note: Option<String>,
}

/// Fast tight local bounding envelope (mm) for a single shape node (used by linear bar-stock
/// consolidation to measure actual cut lengths of catalog shafts/tubes/extrusions/chain).
///
/// Enclosures are shrunk straight from the search window: every `bounds` pass encloses the solid
/// inside the box it is given. Proving the extent first (`extent`) costs seconds on moving chain
/// loops and proves nothing tighter than the window. A shape reaching the window's edge (unbounded,
/// or larger than 10 m) has no cut length.
pub(super) fn measure_extent_mm(g: &Graph, shape: NodeId, ctx: &Ctx) -> Option<[f64; 3]> {
    Some(reported(&drawn_box(g, shape, ctx)?, "cut length").0)
}

/// The least and the most of `shape` along each axis, mm, where it is drawn.
pub(super) fn measure_box_mm(g: &Graph, shape: NodeId, ctx: &Ctx) -> Option<[[f64; 3]; 2]> {
    drawn_box(g, shape, ctx).map(|t| [t.lo, t.hi])
}

fn drawn_box(g: &Graph, shape: NodeId, ctx: &Ctx) -> Option<Tight> {
    let tape = Arc::new(Tape::new(g, shape));
    let w = EXTENT_WINDOW_MM;
    let t = tighten_axes(&tape, ctx, [-w; 3], [w; 3], &[0, 1, 2]).ok()??;
    let edge = (0..3).any(|k| t.lo[k] <= -w + 1.0 || t.hi[k] >= w - 1.0);
    (!edge).then_some(t)
}

/// Whether a thin flat plate has blind pockets, counterbores, countersinks or stepped thickness
/// along its thinnest axis, so it cannot be cut as a pure 2D laser / waterjet profile.
///
/// A column through the plate is stepped when, between the faces, it is solid
/// by more than a margin at one depth and void by more than the margin at another. The whole plate
/// is searched for one such column, so the answer does not depend on where a feature sits:
/// - a cell of the plate is cleared on a proof: interval arithmetic shows no depth of it is solid
///   (or none void) by the margin, or bounds the field's change through the thickness below twice
///   the margin (a through hole's wall, the plate's own edge);
/// - a step needs both witnesses on the same column, refining between the initial slices;
/// - any other cell is halved, coarse cells first, so a stopped search has looked everywhere
///   equally.
///
/// `None` when `BLIND_CELLS` cells, or cells down to the thickness over `BLIND_FLOOR`, settle
/// neither.
///
/// Each level's cells are looked at in parallel, a chunk at a time, and their outcomes then
/// counted in order exactly as a one-at-a-time search would: the same first witness, the same
/// budget cut-off, the same answer.
fn detect_blind_features(tape: &Arc<Tape>, ctx: &Ctx, lo: [f64; 3], hi: [f64; 3], envelope_mm: [f64; 3], budget: usize) -> Option<bool> {
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| envelope_mm[a].total_cmp(&envelope_mm[b]));
    let [thin, u_ax, v_ax] = order;
    let t = envelope_mm[thin];
    if !(t > 0.0 && t <= fab::SHEET_MAX_THICKNESS_MM && envelope_mm[u_ax] / t >= fab::SHEET_MIN_ASPECT) {
        return Some(false);
    }
    // Include both faces so the margin alone decides whether a recess counts.
    // On thin stock, cap the margin at half a sample spacing so a half-depth
    // pocket leaves room for a solid witness between its floor and the other face.
    let spacing = t / (BLIND_DEPTHS - 1) as f64;
    let margin = (0.04 * t).clamp(0.15, 0.4).min(spacing / 2.0);
    let plate = Plate { ctx, thin, u_ax, v_ax, t, near: lo[thin], far: hi[thin], margin };
    let cell = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let mut level = vec![(focus(tape, ctx, lo, hi), cell)];
    let (mut cells, mut settled) = (0usize, true);
    while !level.is_empty() {
        let mut finer = Vec::with_capacity(2 * level.len());
        for chunk in level.chunks(BLIND_CHUNK) {
            // Every cell counts at least once, so cells past the budget's room are never reached.
            let room = budget - cells;
            let looks: Vec<Look> = chunk[..chunk.len().min(room)].par_iter().map_init(Scratch::default, |s, (tape, cell)| plate.look(s, tape, *cell)).collect();
            for look in looks {
                cells += 1 + look.spans;
                if cells > budget {
                    return None;
                }
                match look.end {
                    End::Witness => return Some(true),
                    End::Cleared => {}
                    End::Floor => settled = false,
                    End::Split(tape, a, b) => {
                        finer.push((tape.clone(), a));
                        finer.push((tape, b));
                    }
                }
            }
            if chunk.len() > room {
                return None;
            }
        }
        level = finer;
    }
    settled.then_some(false)
}

/// Cells of one blind-feature level looked at together; a witness early in a chunk wastes at most
/// the rest of that chunk.
const BLIND_CHUNK: usize = 4096;

/// A plate's blind-feature search: the axes, thickness, sampled depths and margin of every cell.
struct Plate<'a> {
    ctx: &'a Ctx,
    thin: usize,
    u_ax: usize,
    v_ax: usize,
    t: f64,
    near: f64,
    far: f64,
    margin: f64,
}

/// One worker's buffers, reused from cell to cell.
#[derive(Default)]
struct Scratch {
    choices: Vec<u8>,
    column: Vec<[f64; 3]>,
    d: Vec<f64>,
    depths: Vec<I>,
}

/// What one cell settled, after counting `spans` refined depth spans past its own look.
struct Look {
    spans: usize,
    end: End,
}

enum End {
    /// One column is solid at one depth and void at another.
    Witness,
    /// Proven to hold no step.
    Cleared,
    /// Neither, and too narrow to halve.
    Floor,
    /// Neither: halve it along its wider side, on the tape narrowed to it.
    Split(Arc<Tape>, [I; 3], [I; 3]),
}

impl Plate<'_> {
    fn look(&self, s: &mut Scratch, tape: &Arc<Tape>, cell: [I; 3]) -> Look {
        let Self { ctx, thin, u_ax, v_ax, t, near, far, margin } = *self;
        let done = |spans, end| Look { spans, end };
        s.choices.clear();
        s.choices.resize(tape.len(), BOTH);
        let value = eval_interval(tape, ctx, cell, Some(&mut s.choices));
        if value.lo >= -margin || value.hi <= margin {
            return done(0, End::Cleared);
        }
        let tape = tape.narrowed_much(&s.choices);
        s.column.clear();
        s.column.extend((0..BLIND_DEPTHS).map(|k| {
            let mut p = cell.map(|x| x.mid());
            p[thin] = near + (far - near) * k as f64 / (BLIND_DEPTHS - 1) as f64;
            p
        }));
        eval_points(&tape, ctx, &s.column, &mut s.d);
        let mut solid = s.d.iter().any(|&d| d < -margin);
        let mut void = s.d.iter().any(|&d| d > margin);
        if solid && void {
            return done(0, End::Witness);
        }
        let wide = if cell[u_ax].hi - cell[u_ax].lo >= cell[v_ax].hi - cell[v_ax].lo { u_ax } else { v_ax };
        let mut spans = 0;
        // A wall only separates from the faces in a cell narrower than the plate is thick.
        if cell[wide].hi - cell[wide].lo <= t {
            let through = eval_interval_grad(&tape, ctx, cell).d[thin];
            if through.lo.abs().max(through.hi.abs()) * (far - near) <= 2.0 * margin {
                return done(0, End::Cleared);
            }
            // A recessed groove can lie entirely between the first slices.
            // Refine only spans that may supply a missing witness at this x,y.
            let mut line = cell.map(|i| I::point(i.mid()));
            s.depths.clear();
            s.depths.extend(s.column.windows(2).map(|w| I::new(w[0][thin], w[1][thin])));
            while let Some(span) = s.depths.pop() {
                spans += 1;
                line[thin] = span;
                let range = eval_interval(&tape, ctx, line, None);
                if (solid || range.lo >= -margin) && (void || range.hi <= margin) {
                    continue;
                }
                let mid = span.mid();
                let v = eval_point(&tape, ctx, line.map(|i| i.mid()));
                solid |= v < -margin;
                void |= v > margin;
                if solid && void {
                    return done(spans, End::Witness);
                }
                if span.hi - span.lo > t / BLIND_FLOOR {
                    s.depths.extend([I::new(span.lo, mid), I::new(mid, span.hi)]);
                }
            }
        }
        if cell[wide].hi - cell[wide].lo <= t / BLIND_FLOOR {
            return done(spans, End::Floor);
        }
        let mid = cell[wide].mid();
        let (mut a, mut b) = (cell, cell);
        (a[wide], b[wide]) = (I::new(cell[wide].lo, mid), I::new(mid, cell[wide].hi));
        done(spans, End::Split(tape, a, b))
    }
}

pub(super) fn round3(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Shrink a proven enclosure to the solid. Each `bounds` pass resolves a fraction of its box, so
/// re-asking inside the last answer narrows it, but its cubic grid is sized by the longest side:
/// a 150 mm plate stalls a voxel or two (0.3-0.6 mm) thick. The kernel's `tight_box` then moves
/// each face in to `FACE_TOL_MM` and says how loose a face it could not settle may be. Every
/// step of both keeps the whole solid enclosed.
fn tighten_axes(tape: &Arc<Tape>, ctx: &Ctx, mut lo: [f64; 3], mut hi: [f64; 3], axes: &[usize]) -> Result<Option<Tight>, Stopped> {
    let limit = Limit::current();
    for _ in 0..6 {
        // An enclosure for a subtraction can come from the first operand alone.
        let Some((a, b, _)) = bounds_with_limit(tape, ctx, lo, hi, limit)? else { return Ok(None) };
        let moved = axes.iter().map(|&k| (a[k] - lo[k]).abs().max((hi[k] - b[k]).abs())).fold(0.0, f64::max);
        for &k in axes {
            (lo[k], hi[k]) = (a[k], b[k]);
        }
        if moved < 1e-3 {
            break;
        }
    }
    if limit.reached() {
        return Err(Stopped);
    }
    let t = shave_axes(tape, ctx, lo, hi, axes);
    if limit.reached() {
        return Err(Stopped);
    }
    // An empty box can close up during the face search. Check before rounding tiny parts.
    Ok(axes.iter().all(|&k| t.hi[k] > t.lo[k]).then_some(t))
}

/// Bounds are already cached by the kernel. Reuse the final face refinements too, only
/// for the same field, evaluation context, starting box and ordered axes (flat blanks omit Z).
fn shave_axes(tape: &Arc<Tape>, ctx: &Ctx, lo: [f64; 3], hi: [f64; 3], axes: &[usize]) -> Tight {
    // The kernel's build identity covers its face search; this file's the tolerance asked of it.
    static CODE: std::sync::LazyLock<u128> = std::sync::LazyLock::new(|| ink::graph::Fingerprint::default().key(ink::code()).raw(include_bytes!("custom.rs")).value());
    let inputs = |fp: &mut ink::graph::Fingerprint| {
        fp.word(axes.len() as u64);
        for &k in axes {
            fp.word(k as u64);
        }
    };
    ink::cache::memo_region(*CODE, "bom-shave", &[tape], ctx, (lo, hi), inputs, |ctx| tight_box(tape, ctx, lo, hi, axes, FACE_TOL_MM))
}

/// Nominal dimensions round to the nearest micron. An unsettled dimension and its
/// uncertainty round up together, for the finished envelope and the flat blank alike.
fn reported<const N: usize>(t: &Tight, what: &str) -> ([f64; N], Option<String>) {
    let (size, loose) = (t.size(), t.loose());
    let mut axes = Vec::new();
    let dims = std::array::from_fn(|k| {
        if loose[k] <= 0.0005 {
            return round3(size[k].max(0.0));
        }
        let (upper, slack) = round_bound(size[k], loose[k], 3);
        axes.push(format!("{} within {slack:.3} mm", ["X", "Y", "Z"][k]));
        upper
    });
    (dims, (!axes.is_empty()).then(|| format!("{what} is an upper bound along {}", axes.join(", "))))
}

#[test]
fn reported_bounds_cover_rounding_for_both_the_part_and_the_blank() {
    let t = Tight { lo: [0.0; 3], hi: [120.0042, 60.0, 30.0], slack: [[0.2, 0.2003], [0.0; 2], [0.0; 2]] };
    let (part, note) = reported::<3>(&t, "envelope");
    assert_eq!(part, [120.005, 60.0, 30.0]);
    assert_eq!(note.as_deref(), Some("envelope is an upper bound along X within 0.402 mm"));
    let (blank, note) = reported::<2>(&t, "flat blank");
    assert_eq!(blank, [120.005, 60.0]);
    assert_eq!(note.as_deref(), Some("flat blank is an upper bound along X within 0.402 mm"));
}

fn measure_shape(tape: &Arc<Tape>, ctx: &Ctx, volume: bool, needs: ShapeNeeds, accuracy: f64, by_mass: bool) -> Geometry {
    let w = EXTENT_WINDOW_MM;
    let window = ([-w; 3], [w; 3]);
    let empty = || Geometry { envelope: Envelope::Empty, volume: Some(Measure::stated(0.0)), ..Geometry::default() };
    let stopped = || Geometry { envelope: Envelope::Stopped, ..Geometry::default() };
    let (lo, hi) = match extent(tape, ctx, window) {
        Extent::Bounded(lo, hi) => (lo, hi),
        Extent::Empty => return empty(),
        Extent::Unbounded => return Geometry::default(),
        Extent::Stopped => return stopped(),
    };
    let weigh = || if volume && by_mass { ink::lang::materials::weighed_in_box(tape, None, ctx).ok().flatten() } else { None };
    // A buy line reads only the volume. When ink mass supplied it from its own box, no one
    // needs the micron-scale envelope. Otherwise the volume integral still needs that box.
    let bought = if needs.custom { None } else { weigh() };
    let (lo, hi, envelope_mm, loose) = if bought.is_none() {
        let t = match tighten_axes(tape, ctx, lo, hi, &[0, 1, 2]) {
            Ok(Some(t)) => t,
            Ok(None) => return empty(),
            Err(Stopped) => return stopped(),
        };
        let (size, note) = reported(&t, "envelope");
        (t.lo, t.hi, size, note)
    } else {
        (lo, hi, [0.0; 3], None)
    };
    // Neither a skipped nor an unsettled search is evidence for flat stock.
    let has_blind_features = if needs.depth { detect_blind_features(tape, ctx, lo, hi, envelope_mm, BLIND_CELLS) } else { None };
    // A note on the volume follows one on the envelope.
    let noted = |n: Option<String>| match (loose.clone(), n) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    let with = |volume, surface_area_mm2, note| Geometry { envelope: Envelope::Measured(envelope_mm), volume, surface_area_mm2, has_blind_features, note: noted(note) };
    if !volume {
        return with(None, None, None);
    }
    let spread = if needs.custom { weigh() } else { bought };
    let from_mass = spread.is_some();
    let m = spread.unwrap_or_else(|| measured(tape, &[None], false, ctx, lo, hi, Until::Accuracy(accuracy)));
    let v = m.sums.first().copied().unwrap_or(f64::NAN);
    let err = m.error(0);
    let rel = if v > 0.0 { err / v } else { f64::INFINITY };
    if !v.is_finite() || v < 0.0 || !m.lo[0].is_finite() || !m.hi[0].is_finite() {
        return with(None, None, Some("volume integration gave no finite answer".into()));
    }
    let volume = Some(Measure::volume_cm3(&m, accuracy));
    let measure_area = || (needs.surface && v > 0.0).then(|| ink::feature::surface_area(tape, ctx, lo, hi, PRINT_SURFACE_CELLS)).filter(|a| a.is_finite() && *a > 0.0);
    match m.unsettled() {
        None => with(volume, measure_area(), None),
        Some(why) if from_mass || rel <= 2.0 * accuracy => with(volume, measure_area(), Some(format!("volume estimate did not settle ({why})"))),
        Some(why) => with(None, None, Some(format!("volume not settled ({why}); estimates skipped"))),
    }
}

#[test]
fn reuses_only_the_same_face_search() {
    use ink::graph::Var;

    // The material fills the box up to z = t. A flat blank only refines x and y.
    let mut g = Graph::default();
    let z = g.var(Var::Z);
    let t = g.var(Var::T);
    let field = g.sub(z, t);
    let tape = Arc::new(Tape::new(&g, field));
    let top = |time, axes: &[usize]| shave_axes(&tape, &Ctx::new(time, vec![]), [-1.0; 3], [1.0; 3], axes).hi[2];
    let xyz = &[0, 1, 2];
    let first = top(0.0, xyz);
    assert!(first.abs() <= FACE_TOL_MM);
    assert_eq!(top(0.0, xyz), first);
    assert_eq!(ink::cache::here().1, ink::cache::enabled(), "an identical search should reuse its result");
    assert_eq!(top(0.0, &[0, 1]), 1.0);
    assert!((top(0.5, xyz) - 0.5).abs() <= FACE_TOL_MM);
}

#[test]
fn a_shape_needs_the_measurements_of_all_its_routes() {
    use ink::graph::Var;
    use ink::lang::{Doc, Value};
    use std::path::Path;

    let mut doc = Doc::load_str_in(ink_catalog::registry(), "", "parts.ink", Path::new("."), &[]).unwrap();
    let (cover, stated, lead, shared) = (doc.g.var(Var::X), doc.g.var(Var::Y), doc.g.var(Var::Z), doc.g.constant(1.));
    let item = |name: &str, shape, attrs: &[(&str, &str)]| Item {
        label: name.into(),
        shape,
        attrs: Arc::new(attrs.iter().map(|&(k, v)| (k.into(), Value::Str(v.into()))).collect()),
        instance: None,
        links: vec![],
    };
    let items = [
        item("top-0-0", cover, &[]),
        item("stated", stated, &[("process", "cnc")]),
        item("lead", lead, &[("material", "copper")]),
        item("alloy", shared, &[("material", "aluminium")]),
        item("print", shared, &[("material", "pla")]),
    ];
    let ctx = Ctx::new(0., vec![]);
    let ex = Extractor::new(&doc, &ctx, &[], Path::new("parts.ink"));
    let all: Vec<_> = (0..items.len()).map(|k| (k, Resolution::default())).collect();
    let groups = ex.custom_groups(&items, &all, &ctx);
    let jobs = ex.custom_measurements(&items, &groups, &HashMap::new(), &HashMap::from([(2, vec![])]));
    for shape in [cover, stated, lead] {
        let needs = jobs[&shape];
        assert!(needs.custom && !needs.depth && !needs.surface);
    }
    assert!(jobs[&shared].depth && jobs[&shared].surface);
}

#[test]
fn surface_area_is_computed_only_for_fdm_prints_and_memoized() {
    use ink::graph::{UnOp, Var};

    let mut g = Graph::default();
    let half = g.constant(10.0);
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let z = g.var(Var::Z);
    let ax = g.un(UnOp::Abs, x);
    let ay = g.un(UnOp::Abs, y);
    let az = g.un(UnOp::Abs, z);
    let dx = g.sub(ax, half);
    let dy = g.sub(ay, half);
    let dz = g.sub(az, half);
    let xy = g.max(dx, dy);
    let cube = g.max(xy, dz);
    let tape = Arc::new(Tape::new(&g, cube));
    let ctx = Ctx::new(0.0, vec![]);

    let mut needs = ShapeNeeds { custom: true, ..Default::default() };
    let non_fdm = measure_shape(&tape, &ctx, true, needs, 0.05, false);
    assert_eq!(non_fdm.surface_area_mm2, None);
    assert_eq!(non_fdm.has_blind_features, None);

    needs.surface = true;
    let first = measure_shape(&tape, &ctx, true, needs, 0.05, false);
    let area = first.surface_area_mm2.expect("FDM print measures surface area");
    // 128-cell octree discretization on 12 sharp 90° edges is within ~3% of exact 2400 mm².
    assert!((area - 2400.0).abs() <= 80.0, "20 mm cube area = {area} mm²");

    let second = measure_shape(&tape, &ctx, true, needs, 0.05, false);
    assert_eq!(second.surface_area_mm2.map(f64::to_bits), Some(area.to_bits()));
    assert_eq!(ink::cache::here().1, ink::cache::enabled(), "repeated FDM surface area should reuse cache");
}

#[test]
fn an_exhausted_search_cannot_supply_a_flat_stock_estimate() {
    use ink::graph::Var;
    let mut g = Graph::default();
    let field = g.var(Var::X);
    let tape = Arc::new(Tape::new(&g, field));
    let search = |budget| detect_blind_features(&tape, &Ctx::new(0.0, vec![]), [-15., -15., -1.], [15., 15., 1.], [30., 30., 2.], budget);
    assert_eq!(search(1), None);
    assert_eq!(search(BLIND_CELLS), Some(false));
    let p = CustomPart { name: "plate", material: Some("aluminum-5052"), envelope_mm: [30., 30., 2.], ..CustomPart::default() };
    let result = fab::classify_measured(&p, "plate".into(), 1, vec![], search(1).is_none(), None);
    assert!(matches!(result, Fab::Unclassified(u) if u.reason.contains("not ruled out")));
}

/// An instance path slices the placed shape. Its thickness must lie exactly
/// along a world axis, with neither in-plane axis contributing to that direction.
fn placed_axis(g: &Graph, item: &Item, axis: usize) -> Option<usize> {
    let (_, xf) = item.instance.as_ref()?;
    let constant = |r: usize, c: usize| g.as_const(xf.r[r][c]);
    (0..3).find(|&i| {
        constant(i, axis).is_some_and(|x| x.abs() == 1.) && (0..3).all(|j| j == axis || constant(i, j) == Some(0.)) && (0..3).all(|j| j == i || constant(j, axis) == Some(0.))
    })
}

/// Prove that the solid is the intersection of a planar field and a full slab.
/// Max and Euclidean max are intersections at zero. A subtracted extrusion
/// leaves a through cut only if its caps strictly clear both stock faces.
/// Unrecognized fields (including tapers) require verified STEP.
fn cutting_axis(g: &Graph, ctx: &Ctx, shape: NodeId, dims: [f64; 3]) -> Option<usize> {
    use ink::graph::{BinOp, Node, UnOp};
    let axis = (0..3).min_by(|&a, &b| dims[a].total_cmp(&dims[b]))?;
    let coordinate = |n: NodeId| matches!(g.nodes[n as usize], Node::Var(v) if v.axis()==Some(axis));
    let scalar = |n| (!g.depends_on_spatial(n)).then(|| eval_scalar(g, n, ctx)).flatten();
    let slab = |root| {
        let mut stack = vec![root];
        let mut span = (f64::NEG_INFINITY, f64::INFINITY);
        let mut cuts = Vec::new();
        let mut budget = g.nodes.len();
        while let Some(n) = stack.pop() {
            budget = budget.checked_sub(1)?;
            if !g.depends_on(n, |v| v.axis() == Some(axis)) {
                continue;
            }
            match g.nodes[n as usize] {
                Node::Var(v) if v.axis() == Some(axis) => span.1 = span.1.min(0.),
                Node::Lipschitz(a, _, _) | Node::Tag(_, a) | Node::Real(a) => stack.push(a),
                Node::Bin(BinOp::Max | BinOp::Emax, a, b) => stack.extend([a, b]),
                Node::Un(UnOp::Neg, a) => cuts.push(a),
                Node::Bin(BinOp::Sub, a, b) if coordinate(a) => span.1 = span.1.min(scalar(b)?),
                Node::Bin(BinOp::Sub, a, b) if coordinate(b) => span.0 = span.0.max(scalar(a)?),
                Node::Bin(BinOp::Sub, a, b) if matches!(g.nodes[a as usize],Node::Un(UnOp::Abs,v) if coordinate(v)) => {
                    let half = scalar(b)?;
                    span = (span.0.max(-half), span.1.min(half));
                }
                _ => return None,
            }
        }
        Some((span, cuts))
    };
    let ((lo, hi), cuts) = slab(shape)?;
    if !lo.is_finite() || !hi.is_finite() || lo >= hi {
        return None;
    }
    for cut in cuts {
        let ((a, b), nested) = slab(cut)?;
        if !nested.is_empty() || a >= lo || b <= hi {
            return None;
        }
    }
    Some(axis)
}
