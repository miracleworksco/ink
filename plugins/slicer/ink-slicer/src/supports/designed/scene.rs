//! Multi-body `.ink` loading and bed-alignment for agent-designed supports.

use crate::error::{Result, SlicerError};
use crate::orient::Orientation;
use crate::sdf::{Param, SdfField, load_ink_file, load_ink_str, refine_bounds_exact};
use ink_kernel::query::bounds;
use ink_lang::view::ModelView;
use ink_lang::{Doc, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

/// Semantic role of an agent-designed support body authored in `.ink`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesignedSupportRole {
    /// Custom breakaway structure (Slant-3D fin, cradle, stabilizer, snap-off tab).
    /// Sliced with support-grade physics (crisp single-wall fins or hollow 1-wall + aligned ribs),
    /// automatically trimmed with exact breakaway clearance from the part, and auto-promoted to
    /// `SupportInterface` on layers immediately touching an overhang or part deck.
    Support,
    /// Explicit custom support interface body (e.g. a tailored breakaway pad or dissimilar-material
    /// zero-gap roof). Always sliced as dense `PathRole::SupportInterface` with high cooling and
    /// slow interface speed.
    SupportInterface,
}

/// One agent-designed support body sharing the exact bed coordinate frame of the main part.
#[derive(Clone)]
pub struct DesignedSupportBody {
    pub name: String,
    pub role: DesignedSupportRole,
    pub field: SdfField,
}

/// Explicit CLI / API body-name overrides for tagging `.ink` bodies as designed supports
/// (in addition to automatic `(attr role "support")` / `(attr role "support-interface")` discovery).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBodySpec {
    pub support_bodies: Vec<String>,
    pub interface_bodies: Vec<String>,
}

impl SupportBodySpec {
    pub fn is_empty(&self) -> bool {
        self.support_bodies.is_empty() && self.interface_bodies.is_empty()
    }
}

/// A multi-body `.ink` scene partitioned into the main printable part and zero or more
/// agent-designed support bodies, all sharing one aligned bed placement (`bed_offset`).
#[derive(Clone)]
pub struct SupportScene {
    pub print_plan: ink_lang::print_plan::PrintPlan,
    pub part: SdfField,
    pub supports: Vec<DesignedSupportBody>,
}

impl SupportScene {
    /// Load an `.ink` file, separating any bodies marked with `(attr role "support")` /
    /// `(attr role "support-interface")` or named in `spec` from the main part.
    pub fn from_ink_file(
        path: &Path,
        target: Option<&str>,
        spec: &SupportBodySpec,
    ) -> Result<Self> {
        Self::from_ink_file_oriented(path, target, spec, Orientation::AsPlaced, &[])
    }

    /// [`Self::from_ink_file`] with `params` given values and every body turned to `orient` first.
    pub fn from_ink_file_oriented(
        path: &Path,
        target: Option<&str>,
        spec: &SupportBodySpec,
        orient: Orientation,
        params: &[Param],
    ) -> Result<Self> {
        let (doc, name) = load_ink_file(path, params)?;
        Self::from_doc(doc, name, target, spec, orient, params)
    }

    /// Load an `.ink` source string, separating designed support bodies from the main part.
    pub fn from_ink_str(
        src: &str,
        name: &str,
        base: &Path,
        target: Option<&str>,
        spec: &SupportBodySpec,
    ) -> Result<Self> {
        let doc = load_ink_str(src, name, base)?;
        Self::from_doc(
            doc,
            name.to_string(),
            target,
            spec,
            Orientation::AsPlaced,
            &[],
        )
    }

    /// Construct a `SupportScene` programmatically from pre-built fields, aligning all bounds to
    /// their union so every field shares one `bed_offset`.
    pub fn from_fields(part: SdfField, supports: Vec<DesignedSupportBody>) -> Result<Self> {
        if supports.is_empty() {
            return Ok(Self {
                part,
                supports,
                print_plan: Default::default(),
            });
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut include = |f: &SdfField| {
            let (blo, bhi) = f.bed_bounds();
            let off = f.bed_offset();
            for a in 0..3 {
                lo[a] = lo[a].min(blo[a] - off[a]);
                hi[a] = hi[a].max(bhi[a] - off[a]);
            }
        };
        include(&part);
        for s in &supports {
            include(&s.field);
        }
        let aligned_part = SdfField::from_tape(
            part.name.clone(),
            part.tape().clone(),
            part.ctx().clone(),
            lo,
            hi,
        )?;
        let mut aligned_supports = Vec::with_capacity(supports.len());
        for s in supports {
            let field = SdfField::from_tape(
                s.field.name.clone(),
                s.field.tape().clone(),
                s.field.ctx().clone(),
                lo,
                hi,
            )?;
            aligned_supports.push(DesignedSupportBody { field, ..s });
        }
        Ok(Self {
            part: aligned_part,
            print_plan: Default::default(),
            supports: aligned_supports,
        })
    }

    pub fn has_designed_supports(&self) -> bool {
        !self.supports.is_empty()
    }

    /// Verify that the main part and every designed support body share the exact same bed
    /// placement offset (catching manually constructed scenes with misaligned bounds).
    pub(in crate::supports) fn validate_alignment(
        &self,
        machine: &crate::profile::MachineSpec,
    ) -> Result<()> {
        let part_off = self.part.placed_on_bed(machine)?.bed_offset();
        for s in &self.supports {
            let off = s.field.placed_on_bed(machine)?.bed_offset();
            if (0..3).any(|a| (off[a] - part_off[a]).abs() > 1e-6) {
                return Err(SlicerError::InvalidGeometry(format!(
                    "SupportScene body '{}' has misaligned bed offset {:?} vs part {:?}; construct scenes via SupportScene::from_fields or from_ink_*",
                    s.name, off, part_off
                )));
            }
        }
        Ok(())
    }

    fn from_doc(
        doc: Doc,
        name: String,
        target: Option<&str>,
        spec: &SupportBodySpec,
        orient: Orientation,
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
            .map_err(|e| SlicerError::InkLoad(crate::sdf::format_ink_error(&e)))?;
        if items.is_empty() {
            return Err(SlicerError::InvalidGeometry(
                "document produced no printable geometry items".into(),
            ));
        }

        let mut matched_sup: HashSet<String> = HashSet::new();
        let mut matched_if: HashSet<String> = HashSet::new();
        let mut part_nodes = Vec::new();
        let mut sup_entries: Vec<(String, DesignedSupportRole, ink_core::graph::NodeId)> =
            Vec::new();

        let mut print_plan = ink_lang::print_plan::PrintPlan::default();
        for it in &items {
            let label = it.label.clone();
            let short = label.rsplit('/').next().unwrap_or(&label).to_string();
            let matches_list = |list: &[String], matched: &mut HashSet<String>| -> bool {
                let mut hit = false;
                for q in list {
                    if q == &label || q == &short {
                        matched.insert(q.clone());
                        hit = true;
                    }
                }
                hit
            };
            let explicit_if = matches_list(&spec.interface_bodies, &mut matched_if);
            let explicit_sup = matches_list(&spec.support_bodies, &mut matched_sup);
            if explicit_if && explicit_sup {
                return Err(SlicerError::InvalidConfig(format!(
                    "body '{label}' was listed as both --support-body and --support-interface-body"
                )));
            }
            let attr_role = {
                let attrs = view.doc.placed_attrs(it);
                attrs
                    .iter()
                    .find(|(k, _)| k == "role")
                    .and_then(|(_, v)| match v {
                        Value::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
                            "support" | "designed-support" | "designed_support" => {
                                Some(DesignedSupportRole::Support)
                            }
                            "support-interface" | "support_interface" => {
                                Some(DesignedSupportRole::SupportInterface)
                            }
                            _ => None,
                        },
                        _ => None,
                    })
            };
            let role = if explicit_if {
                Some(DesignedSupportRole::SupportInterface)
            } else if explicit_sup {
                Some(DesignedSupportRole::Support)
            } else {
                attr_role
            };
            let mut item = it.clone();
            if role.is_none() {
                let plan = ink_lang::print_plan::PrintPlan::read(&view.doc, it)
                    .map_err(SlicerError::InvalidConfig)?;
                if plan.orient.is_some() && orient != Orientation::AsPlaced {
                    return Err(SlicerError::InvalidConfig(format!(
                        "{} already states a print pose",
                        it.label
                    )));
                }
                if let Some(on) = plan.supports {
                    if print_plan.supports.is_some_and(|s| s != on) {
                        return Err(SlicerError::InvalidConfig(
                            "Parts disagree on supports. Slice them separately.".into(),
                        ));
                    }
                    print_plan.supports = Some(on);
                }
                if let Some(o) = plan.orient {
                    if o != Orientation::AsPlaced && items.len() > 1 {
                        return Err(SlicerError::InvalidConfig(format!(
                            "{} states a rotation. Slice it separately or model the whole group in its print pose with (attr orient \"as-placed\").",
                            it.label
                        )));
                    }
                    print_plan.orient = Some(o);
                    crate::orient::place_for_print(&mut view, &mut item, plan)?;
                }
            }
            let node = view.doc.placed_field(&item);
            let node = orient.apply(&mut view.doc.g, node);
            match role {
                Some(r) => sup_entries.push((label, r, node)),
                None => part_nodes.push((label, node)),
            }
        }

        let available: Vec<String> = items.iter().map(|it| it.label.clone()).collect();
        for (flag, list, matched) in [
            ("--support-body", &spec.support_bodies, &matched_sup),
            (
                "--support-interface-body",
                &spec.interface_bodies,
                &matched_if,
            ),
        ] {
            for q in list {
                if !matched.contains(q) {
                    return Err(SlicerError::InvalidConfig(format!(
                        "{flag} '{q}' matched no body in document (available: {})",
                        available.join(", ")
                    )));
                }
            }
        }
        if part_nodes.is_empty() {
            return Err(SlicerError::InvalidGeometry(
                "no main part bodies remain after separating designed support bodies".into(),
            ));
        }

        let compile_node = |view: &mut ModelView,
                            node: ink_core::graph::NodeId,
                            unbounded_msg: &dyn Fn() -> String,
                            empty_msg: &dyn Fn() -> String| {
            let reach = view.reach(node);
            if !reach.whole {
                return Err(SlicerError::InvalidGeometry(unbounded_msg()));
            }
            let tape = view.clipped(node);
            let Some((lo, hi, _)) = bounds(&tape, &view.ctx, reach.lo, reach.hi) else {
                return Err(SlicerError::InvalidGeometry(empty_msg()));
            };
            let (lo, hi) = refine_bounds_exact(&tape, &view.ctx, lo, hi);
            Ok((tape, lo, hi))
        };

        // Union main part nodes.
        let (part_node, regions) = crate::sdf::source_union(&mut view, &part_nodes);
        let (part_tape, mut union_lo, mut union_hi) = compile_node(
            &mut view,
            part_node,
            &|| "part SDF is unbounded; clip or bound the shape before slicing".into(),
            &|| "part SDF is empty (contains no solid volume)".into(),
        )?;

        let mut compiled_sups = Vec::with_capacity(sup_entries.len());
        for (sup_name, role, node) in sup_entries {
            let (tape, s_lo, s_hi) = compile_node(
                &mut view,
                node,
                &|| format!("designed support body '{sup_name}' is unbounded"),
                &|| format!("designed support body '{sup_name}' is empty"),
            )?;
            for a in 0..3 {
                union_lo[a] = union_lo[a].min(s_lo[a]);
                union_hi[a] = union_hi[a].max(s_hi[a]);
            }
            compiled_sups.push((sup_name, role, tape));
        }

        let part_name = target.map_or(name, str::to_owned);
        let bodies = if part_nodes.len() > 1 {
            part_nodes.iter().map(|&(_, n)| view.clipped(n)).collect()
        } else {
            Vec::new()
        };
        let mut part =
            SdfField::from_tape(part_name, part_tape, view.ctx.clone(), union_lo, union_hi)?
                .with_bodies(bodies);
        part.sources = Some(format!("{:032x}", view.doc.sources()));
        part.regions = regions;
        let mut supports = Vec::with_capacity(compiled_sups.len());
        for (sup_name, role, tape) in compiled_sups {
            let field =
                SdfField::from_tape(sup_name.clone(), tape, view.ctx.clone(), union_lo, union_hi)?;
            supports.push(DesignedSupportBody {
                name: sup_name,
                role,
                field,
            });
        }
        Ok(Self {
            part,
            supports,
            print_plan,
        })
    }
}
