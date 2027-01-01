//! Material zones: explicit zones, or zones decomposed from Ink paint and multi-body documents,
//! plus exact SDF-native alternating-layer mechanical interlock field construction.

mod interlock;

use crate::error::{Result, SlicerError};
use crate::sdf::{SdfField, load_ink_file, load_ink_str};
use ink_core::eval::{Ctx, eval_interval, eval_point};
use ink_core::graph::{Graph, Node, NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_lang::{Doc, Value};
use interlock::{exclude_earlier, include_in_union, tight_z_bounds};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

/// Mechanical interlock between materials that do not bond at a butt joint. Alternating
/// each side of the exact boundary by half the configured depth preserves the part union.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InterlockConfig {
    /// Total peak-to-peak alternating overlap depth across the material boundary (mm).
    /// Even bands shift `+0.5 * depth_mm`; odd bands shift `-0.5 * depth_mm`.
    /// Set to `0.0` to disable interlocking (plain butt joint).
    pub depth_mm: f64,
    /// Number of consecutive layers per interlock band (`1` = alternate every layer).
    pub period_layers: usize,
    /// Optional cosmetic exterior inset (mm): when `> 0.0`, keep the outer skin within
    /// `exterior_inset_mm` of the part exterior at the nominal unshifted boundary while
    /// interlocking the interior; when `0.0`, the stepped lap runs through the full section.
    #[serde(default)]
    pub exterior_inset_mm: f64,
}

impl Default for InterlockConfig {
    fn default() -> Self {
        Self {
            depth_mm: 0.0,
            period_layers: 1,
            exterior_inset_mm: 0.0,
        }
    }
}

impl InterlockConfig {
    /// Standard structural interlock (0.8 mm ≈ 2 × 0.4 mm nozzle widths, alternating every layer).
    pub fn structural(depth_mm: f64) -> Self {
        Self {
            depth_mm,
            period_layers: 1,
            exterior_inset_mm: 0.0,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.depth_mm > 0.0
    }

    pub fn validate(&self) -> Result<()> {
        if !self.depth_mm.is_finite() || !(0.0..=6.0).contains(&self.depth_mm) {
            return Err(SlicerError::InvalidConfig(format!(
                "interlock depth_mm must be in [0, 6], got {}",
                self.depth_mm
            )));
        }
        if self.period_layers == 0 || self.period_layers > 20 {
            return Err(SlicerError::InvalidConfig(format!(
                "interlock period_layers must be in 1..=20, got {}",
                self.period_layers
            )));
        }
        if !self.exterior_inset_mm.is_finite() || !(0.0..=10.0).contains(&self.exterior_inset_mm) {
            return Err(SlicerError::InvalidConfig(format!(
                "interlock exterior_inset_mm must be in [0, 10], got {}",
                self.exterior_inset_mm
            )));
        }
        Ok(())
    }
}

/// Phase of an alternating-layer mechanical interlock seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterlockPhase {
    /// Even band: forward-order zones extend `+0.5 * depth_mm` into later touching neighbors.
    Even,
    /// Odd band: reverse-order zones extend `+0.5 * depth_mm` into earlier touching neighbors.
    Odd,
}

/// One material region of a part: an exact implicit field assigned to an extruder slot.
#[derive(Clone)]
pub struct ColorZone {
    pub name: String,
    /// Extruder / AMS slot (`T{slot}`).
    pub slot: usize,
    pub color_rgb: Option<[f64; 3]>,
    /// Optional polymer / material name from `(attr material "pla" | "tpu" | "petg" | ...)`.
    pub material: Option<String>,
    pub field: SdfField,
}

impl ColorZone {
    pub fn new(
        name: impl Into<String>,
        slot: usize,
        color_rgb: Option<[f64; 3]>,
        material: Option<String>,
        field: SdfField,
    ) -> Self {
        Self {
            name: name.into(),
            slot,
            color_rgb,
            material,
            field,
        }
    }
}

/// Retained SDF graph and tie-broken continuous zone roots for exact mechanical interlock
/// construction across alternating layer bands.
#[derive(Clone)]
pub(super) struct InterlockSource {
    graph: Graph,
    ctx: Ctx,
    model_lo: [f64; 3],
    model_hi: [f64; 3],
    /// Tie-broken continuous zone root per zone in `MultiMaterialPart::zones` order.
    /// Using tie-broken roots guarantees that overlapping / embedded bodies NEVER flip
    /// ownership on odd layers; only the ±h band across the true seam alternates.
    tie_nodes: Vec<NodeId>,
    /// Tight model-space Z bounds `[z_lo, z_hi]` per zone.
    z_bounds: Vec<[f64; 2]>,
    /// When every zone came from one painted parent body, its exact pinch-free SDF root.
    shared_shape: Option<NodeId>,
}

/// Paired even-band and odd-band exact SDFs for every zone (`None` when a thin zone is fully
/// absorbed by its neighbor's `+h` tooth on that phase), plus the list of touching zone pairs.
pub(super) struct InterlockFieldSet {
    pub even_fields: Vec<Option<SdfField>>,
    pub odd_fields: Vec<Option<SdfField>>,
    pub touching_pairs: Vec<(usize, usize)>,
}

/// A part split into material zones that share one bed placement.
#[derive(Clone)]
pub struct MultiMaterialPart {
    pub name: String,
    pub zones: Vec<ColorZone>,
    pub(super) interlock_source: Option<Arc<InterlockSource>>,
}

impl MultiMaterialPart {
    /// Load a painted or multi-body `.ink` file, one zone per distinct paint colour, material
    /// (`(attr material "pla" | "tpu" | "petg" | ...)`), explicit extruder (`(attr extruder N)`),
    /// or body when unattributed.
    pub fn from_ink_file(path: &Path, target: Option<&str>) -> Result<Self> {
        let (doc, name) = load_ink_file(path, &[])?;
        Self::from_doc(doc, name, target, None)
    }

    /// Load a painted or multi-body `.ink` source string.
    pub fn from_ink_str(src: &str, name: &str, base: &Path, target: Option<&str>) -> Result<Self> {
        let doc = load_ink_str(src, name, base)?;
        Self::from_doc(doc, name.to_string(), target, None)
    }

    pub(crate) fn from_doc(
        doc: Doc,
        name: String,
        target: Option<&str>,
        spectrum: Option<(&crate::spectrum::Palette, usize)>,
    ) -> Result<Self> {
        let whole = SdfField::from_doc(doc.clone(), name.clone(), target, &[])?;
        let name = target.map_or(name, str::to_owned);
        let mut view = doc
            .pose(&[], 0.0)
            .map_err(SlicerError::InkLoad)?
            .view(doc);
        let items = match target {
            Some(t) => view.doc.items(t),
            None => view.doc.default_items(),
        }
        .map_err(SlicerError::InkLoad)?;
        let items = view
            .all_available(items, |_| Vec::new())
            .map_err(|e| SlicerError::InkLoad(crate::sdf::format_ink_error(&e)))?;
        if items.is_empty() {
            return Err(SlicerError::InvalidGeometry(
                "document produced no printable geometry items".into(),
            ));
        }

        let (blo, bhi) = whole.bed_bounds();
        let off = whole.bed_offset();
        let lo = [blo[0] - off[0], blo[1] - off[1], blo[2] - off[2]];
        let hi = [bhi[0] - off[0], bhi[1] - off[1], bhi[2] - off[2]];
        let model_box = [
            I::new(lo[0], hi[0]),
            I::new(lo[1], hi[1]),
            I::new(lo[2], hi[2]),
        ];

        #[derive(Clone)]
        struct ZoneGroup {
            key: String,
            display_name: String,
            explicit_slot: Option<usize>,
            material: Option<String>,
            rgb: Option<[f64; 3]>,
            nodes: Vec<NodeId>,
            /// Continuous (non-jumping) boundary nodes for SDF mechanical interlocking.
            continuous_nodes: Vec<NodeId>,
        }

        let mut groups: Vec<ZoneGroup> = Vec::new();
        let mut single_parent_shape: Option<NodeId> = None;
        let mut all_same_parent = true;

        for it in &items {
            let shape = view.doc.placed_field(it);
            match single_parent_shape {
                None => single_parent_shape = Some(shape),
                Some(prev) if prev != shape => all_same_parent = false,
                _ => {}
            }
            let attrs = view.doc.placed_attrs(it);
            let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            let color = match get("color") {
                Some(Value::Vec(c)) => match c.as_slice() {
                    [Value::Field(r, _), Value::Field(g, _), Value::Field(b, _)] => {
                        Some([*r, *g, *b])
                    }
                    _ => None,
                },
                _ => None,
            };
            let material_attr = match get("material") {
                Some(Value::Str(m)) if !m.trim().is_empty() => Some(m.trim().to_string()),
                _ => None,
            };
            let explicit_slot = match get("extruder")
                .or_else(|| get("slot"))
                .or_else(|| get("tool"))
            {
                Some(v) => Some(eval_extruder_attr(&view.doc.g, &view.ctx, &v, &it.label)?),
                None => None,
            };
            let leaves = match color {
                Some(rgb) => {
                    let mut leaves = Vec::new();
                    decompose_color(
                        &view.doc.g,
                        rgb,
                        &mut Vec::new(),
                        &mut leaves,
                        spectrum.is_some(),
                    )?;
                    leaves
                }
                None => vec![ColorLeaf {
                    rgb: None,
                    conds: Vec::new(),
                }],
            };
            for leaf in leaves {
                // Keep both the exact paint partition (including select's tie at zero) and
                // the continuous field that interlock phases can shift across the seam.
                let mut f = shape;
                let mut f_cont = shape;
                let mut dead = false;
                for &(c, a_branch) in &leaf.conds {
                    let ct = Tape::new(&view.doc.g, c);
                    let ci = eval_interval(&ct, &view.ctx, model_box, None);
                    if ci.hi < 0.0 {
                        if !a_branch {
                            dead = true;
                            break;
                        }
                        continue;
                    }
                    if ci.lo >= 0.0 {
                        if a_branch {
                            dead = true;
                            break;
                        }
                        continue;
                    }
                    let g = &mut view.doc.g;
                    let half = g.constant(0.5);
                    let hc = g.mul(half, c);
                    let (bound, cont_bound) = if a_branch {
                        let one = g.constant(1.0);
                        (g.select(c, hc, one), hc)
                    } else {
                        let nhc = g.neg(hc);
                        (nhc, nhc)
                    };
                    f = g.max(f, bound);
                    f_cont = g.max(f_cont, cont_bound);
                }
                if dead {
                    continue;
                }
                if let Some((palette, bands)) = spectrum {
                    let rgb = leaf.rgb.ok_or_else(|| {
                        SlicerError::InvalidConfig(format!(
                            "Full Spectrum needs an RGB color on '{}'",
                            it.label
                        ))
                    })?;
                    if explicit_slot.is_some()
                        || material_attr.as_ref().is_some_and(|m| {
                            !["pla", "pla palette", "bambu pla palette", "gfa20"]
                                .iter()
                                .any(|s| s.eq_ignore_ascii_case(m))
                        })
                    {
                        return Err(SlicerError::InvalidConfig(format!(
                            "Full Spectrum needs PLA Palette paint without explicit extruders on '{}'",
                            it.label
                        )));
                    }
                    for (id, field, matched) in palette.regions(&mut view, f, rgb, lo, hi, bands)? {
                        if let Some(group) = groups.iter_mut().find(|g| g.explicit_slot == Some(id))
                        {
                            group.nodes.push(field);
                        } else {
                            let name = hex_color(matched);
                            groups.push(ZoneGroup {
                                key: name.clone(),
                                display_name: name,
                                explicit_slot: Some(id),
                                material: Some("PLA Palette".into()),
                                rgb: Some(matched),
                                nodes: vec![field],
                                continuous_nodes: Vec::new(),
                            });
                        }
                    }
                    continue;
                }
                let rgb = match leaf.rgb {
                    Some(nodes) => Some(eval_color(&view.doc.g, &view.ctx, nodes)?),
                    None => None,
                };
                let (key, display_name) = match (explicit_slot, &material_attr, rgb) {
                    (Some(slot), Some(mat), _) => {
                        (format!("extruder:{slot}"), format!("material:{mat}"))
                    }
                    (Some(slot), None, Some(c)) => (format!("extruder:{slot}"), hex_color(c)),
                    (Some(slot), None, None) => {
                        (format!("extruder:{slot}"), format!("extruder:{slot}"))
                    }
                    (None, Some(mat), Some(c)) => (
                        format!("material:{}:{}", mat.to_ascii_lowercase(), hex_color(c)),
                        format!("material:{mat}"),
                    ),
                    (None, Some(mat), None) => (
                        format!("material:{}", mat.to_ascii_lowercase()),
                        format!("material:{mat}"),
                    ),
                    (None, None, Some(c)) => {
                        let hx = hex_color(c);
                        (hx.clone(), hx)
                    }
                    (None, None, None) => {
                        let key = format!("body:{}", it.label);
                        (key.clone(), key)
                    }
                };

                if let Some(gr) = groups.iter_mut().find(|g| g.key == key) {
                    if let (Some(existing), Some(incoming)) = (&gr.material, &material_attr)
                        && !existing.eq_ignore_ascii_case(incoming)
                    {
                        return Err(SlicerError::InvalidConfig(format!(
                            "conflicting materials '{existing}' and '{incoming}' assigned to '{}'",
                            gr.key
                        )));
                    }
                    if gr.material.is_none() {
                        gr.material = material_attr.clone();
                    }
                    if gr.rgb.is_none() {
                        gr.rgb = rgb;
                    }
                    gr.nodes.push(f);
                    gr.continuous_nodes.push(f_cont);
                } else {
                    groups.push(ZoneGroup {
                        key,
                        display_name,
                        explicit_slot,
                        material: material_attr.clone(),
                        rgb,
                        nodes: vec![f],
                        continuous_nodes: vec![f_cont],
                    });
                }
            }
        }

        if let Some((palette, _)) = spectrum {
            let mut separate = Vec::new();
            for mut group in groups {
                let id = group
                    .explicit_slot
                    .expect("Palette regions have virtual IDs");
                let nodes = std::mem::take(&mut group.nodes);
                for component in palette.mix_components(&mut view, id, nodes, lo, hi) {
                    separate.push(ZoneGroup {
                        nodes: component,
                        ..group.clone()
                    });
                }
            }
            groups = separate;
        }

        // Reserve explicitly requested extruder slots, then assign remaining groups to the
        // lowest unused slot indices in authored order.
        let mut used_slots: BTreeSet<usize> =
            groups.iter().filter_map(|g| g.explicit_slot).collect();

        let mut zones = Vec::new();
        let mut tie_nodes = Vec::new();
        let mut z_bounds = Vec::new();
        let mut earlier: Option<NodeId> = None;
        let mut earlier_cont: Option<NodeId> = None;

        for group in groups {
            let slot = match group.explicit_slot {
                Some(s) => s,
                None => {
                    let s = (0..=15)
                        .find(|cand| !used_slots.contains(cand))
                        .ok_or_else(|| {
                            SlicerError::InvalidConfig(
                                "multi-material part exceeds 16 supported extruder slots".into(),
                            )
                        })?;
                    used_slots.insert(s);
                    s
                }
            };
            let g = &mut view.doc.g;
            let own = group.nodes[1..]
                .iter()
                .fold(group.nodes[0], |union, &n| g.min(union, n));
            // Earlier zones win any overlap.
            let f = exclude_earlier(g, own, earlier);
            earlier = Some(include_in_union(g, earlier, own));
            let f_tie_cont = group
                .continuous_nodes
                .into_iter()
                .reduce(|a, b| g.min(a, b))
                .map(|own| {
                    let tie = exclude_earlier(g, own, earlier_cont);
                    earlier_cont = Some(include_in_union(g, earlier_cont, own));
                    tie
                });
            let reach = view.reach(f);
            if !reach.whole {
                return Err(SlicerError::InvalidGeometry(format!(
                    "material zone '{}' is unbounded",
                    group.display_name
                )));
            }
            let (_, regions) =
                crate::sdf::source_union(&mut view, &[(group.display_name.clone(), f)]);
            let tape = view.clipped(f);
            match SdfField::from_tape(
                format!("{name}[{}]", group.display_name),
                tape,
                view.ctx.clone(),
                lo,
                hi,
            ) {
                Ok(mut field) => {
                    field.regions = regions;
                    if let Some(tie) = f_tie_cont {
                        let tie_tape = Tape::new(&view.doc.g, tie);
                        tie_nodes.push(tie);
                        z_bounds.push(tight_z_bounds(&tie_tape, &view.ctx, lo, hi));
                    }
                    zones.push(ColorZone {
                        name: group.display_name,
                        slot,
                        color_rgb: group.rgb,
                        material: group.material,
                        field,
                    });
                }
                Err(SlicerError::InvalidGeometry(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        if zones.is_empty() {
            return Err(SlicerError::InvalidGeometry(
                "no non-empty material zones".into(),
            ));
        }

        let interlock_source = spectrum.is_none().then(|| {
            Arc::new(InterlockSource {
                graph: view.doc.g,
                ctx: view.ctx,
                model_lo: lo,
                model_hi: hi,
                tie_nodes,
                z_bounds,
                shared_shape: if all_same_parent {
                    single_parent_shape
                } else {
                    None
                },
            })
        });

        Ok(Self {
            name,
            zones,
            interlock_source,
        })
    }

    pub fn slot_count(&self) -> usize {
        self.zones.iter().map(|z| z.slot + 1).max().unwrap_or(0)
    }
}

/// Evaluate `(attr extruder N)` as a valid slot index in `0..=15`.
fn eval_extruder_attr(g: &Graph, ctx: &Ctx, val: &Value, body_label: &str) -> Result<usize> {
    let raw = match val {
        Value::Field(n, _) => {
            if varies_in_space(g, *n) {
                return Err(SlicerError::InvalidConfig(format!(
                    "body '{body_label}': extruder attribute must be a constant integer"
                )));
            }
            let tape = Tape::new(g, *n);
            let v = eval_point(&tape, ctx, [0.0, 0.0, 0.0]);
            if !(0.0..=15.0).contains(&v) || (v - v.round()).abs() > 1e-6 {
                return Err(SlicerError::InvalidConfig(format!(
                    "body '{body_label}': extruder attribute must be an integer in 0..=15, got {v}"
                )));
            }
            v.round() as usize
        }
        Value::Str(s) => {
            let trimmed = s.trim();
            let parsed = trimmed
                .strip_prefix('T')
                .or_else(|| trimmed.strip_prefix('t'))
                .unwrap_or(trimmed)
                .parse::<usize>()
                .map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "body '{body_label}': invalid extruder attribute '{s}'"
                    ))
                })?;
            if parsed > 15 {
                return Err(SlicerError::InvalidConfig(format!(
                    "body '{body_label}': extruder attribute {parsed} out of range (0..=15)"
                )));
            }
            parsed
        }
        _ => {
            return Err(SlicerError::InvalidConfig(format!(
                "body '{body_label}': extruder attribute must be an integer or string"
            )));
        }
    };
    Ok(raw)
}

struct ColorLeaf {
    rgb: Option<[NodeId; 3]>,
    /// `(condition, true)` means the region where `condition < 0`.
    conds: Vec<(NodeId, bool)>,
}

fn unwrap_node(g: &Graph, mut n: NodeId) -> NodeId {
    for _ in 0..64 {
        match g.nodes[n as usize] {
            Node::Tag(_, a) | Node::Lipschitz(a, _, _) => n = a,
            _ => break,
        }
    }
    n
}

fn varies_in_space(g: &Graph, n: NodeId) -> bool {
    g.value_depends_on(n, |v| matches!(v, Var::X | Var::Y | Var::Z))
}

/// Retain authored `select` boundaries. Only Full Spectrum can quantize a
/// spatially varying leaf inside such a boundary.
fn decompose_color(
    g: &Graph,
    rgb: [NodeId; 3],
    conds: &mut Vec<(NodeId, bool)>,
    out: &mut Vec<ColorLeaf>,
    allow_gradient: bool,
) -> Result<()> {
    if conds.len() > 48 || out.len() > 64 {
        return Err(SlicerError::InvalidGeometry(
            "paint colour field has too many regions (max 64)".into(),
        ));
    }
    let chans = rgb.map(|c| unwrap_node(g, c));
    let split = chans.iter().find_map(|&c| match g.nodes[c as usize] {
        Node::Select(cond, _, _) if varies_in_space(g, c) => Some(cond),
        _ => None,
    });
    let Some(cond) = split else {
        if allow_gradient || !chans.iter().any(|&n| varies_in_space(g, n)) {
            out.push(ColorLeaf {
                rgb: Some(chans),
                conds: conds.clone(),
            });
            return Ok(());
        }
        return Err(SlicerError::InvalidGeometry(
            "colour varies continuously in space (e.g. a colour map); multi-material slicing \
             needs piecewise-constant paint (paint / select)"
                .into(),
        ));
    };
    let branch = |take_a: bool| {
        chans.map(|c| match g.nodes[c as usize] {
            Node::Select(cc, a, b) if cc == cond => {
                if take_a {
                    a
                } else {
                    b
                }
            }
            _ => c,
        })
    };
    // `b` first: paint folds components as select(c, newest, rest), so this keeps the
    // components' authored order (first component -> T0).
    for take_a in [false, true] {
        conds.push((cond, take_a));
        decompose_color(g, branch(take_a), conds, out, allow_gradient)?;
        conds.pop();
    }
    Ok(())
}

fn eval_color(g: &Graph, ctx: &ink_core::eval::Ctx, rgb: [NodeId; 3]) -> Result<[f64; 3]> {
    let mut out = [0.0; 3];
    for (k, &n) in rgb.iter().enumerate() {
        let tape = Tape::new(g, n);
        let v = eval_point(&tape, ctx, [0.0, 0.0, 0.0]);
        if !v.is_finite() {
            return Err(SlicerError::InvalidGeometry(
                "paint colour channel is not finite".into(),
            ));
        }
        out[k] = v.clamp(0.0, 1.0);
    }
    Ok(out)
}

pub(super) fn hex_color(c: [f64; 3]) -> String {
    let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
}
