//! `.ink` document loading, shape deduplication, parameter overrides, and catalog metadata extraction.

use super::contacts::{build_contact_pairs, hanging, stated_threads};
use super::{AssemblyScene, BearingSpec, CompiledXf, DeclaredTap, FastenerDrive, LocalShape, PartRole, PlacedPart, SheetSource, ThreadedReceiverKind};
use crate::fastener::{extract_fastener_spec, extract_thread_stud};
use crate::fields::Fields;
use crate::rigid::RigidTransform;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{Fingerprint, NodeId};
use ink_core::tape::{Names, Tape};
use ink_kernel::query::{Extent, bounds_quick, extent};
use ink_lang::claims::{CableRole, cable_role};
use ink_lang::{Doc, Given, Value};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

/// The numbers the scene reads, and its parts: a check of them together is no answer with one of them left out, but for a
/// wire that does not lie, which the scene names (`AssemblyScene::not_laid`) and no check then passes.
fn read_all(pose: ink_lang::Pose, doc: &mut Doc, items: Vec<ink_lang::Item>) -> Result<(Ctx, Vec<ink_lang::Item>), String> {
    let unlaid: Vec<String> = doc.wires_not_laid(&items).into_iter().flat_map(|w| w.bodies).collect();
    let (ctx, items, refused) = pose.open(doc, items, |_| vec![]);
    let refused: Vec<String> = refused.iter().filter(|(who, _)| !unlaid.contains(who)).map(|(who, e)| ink_lang::not_available(who, e).message.replace('\n', " ")).collect();
    if refused.is_empty() { Ok((ctx, items)) } else { Err(refused.join("\n")) }
}

impl AssemblyScene {
    /// Load any `.ink` assembly or part with the kernel, simulation and catalog packages.
    pub fn load_file(path: &Path, target: Option<&str>, at_time_s: Option<f64>) -> Result<Self, String> {
        Self::load_file_with_params(path, target, at_time_s, &[])
    }

    /// Load a scene with Ink's repeated or comma-separated `--param` assignments.
    pub fn load_file_with_param_strs(path: &Path, target: Option<&str>, at_time_s: Option<f64>, raw_params: &[String]) -> Result<Self, String> {
        Self::load_file_with_params(path, target, at_time_s, &Self::overrides(raw_params)?)
    }

    pub(crate) fn overrides(raw_params: &[String]) -> Result<Vec<(String, Given)>, String> {
        ink_lang::command::one_value_params("verify", raw_params.to_vec()).map_err(|e| e.message)
    }

    /// The model as the kernel holds it, for a question one of its own commands answers. At `at_time_s`, else where its
    /// motion starts, as every scene is read here.
    pub fn view(path: &Path, at_time_s: Option<f64>, raw_params: &[String]) -> Result<ink_lang::view::ModelView, String> {
        let overrides = Self::overrides(raw_params)?;
        let doc = Doc::load_file_in(ink_catalog::registry(), path, &overrides).map_err(|e| format!("failed to load {}: {e}", path.display()))?;
        let t = at_time_s.unwrap_or_else(|| doc.t_span.map_or(0.0, |s| s.0));
        Ok(doc.pose(&overrides, t).map_err(|e| format!("failed to build context at t={t}: {e}"))?.view(doc))
    }

    /// Load an `.ink` assembly or part file with explicit `--param` overrides (same semantics as `ink --param KEY=VAL`).
    pub fn load_file_with_params(path: &Path, target: Option<&str>, at_time_s: Option<f64>, overrides: &[(String, Given)]) -> Result<Self, String> {
        let t0 = std::time::Instant::now();
        let path_owned = path.to_path_buf();
        let target_owned = target.map(str::to_string);
        let overrides_owned = overrides.to_vec();

        // Large catalog assemblies can recurse deeply during evaluation;
        // load and extract the Send-safe AssemblyScene inside a 64 MiB stack thread.
        std::thread::Builder::new()
            .name("ink-verify-load".into())
            .stack_size(64 << 20)
            .spawn(move || -> Result<AssemblyScene, String> {
                let doc = Doc::load_file_in(ink_catalog::registry(), &path_owned, &overrides_owned)
                    .and_then(|doc| doc.laid_for(target_owned.as_deref()))
                    .map_err(|e| format!("failed to load {}: {e}", path_owned.display()))?;
                let t_span = doc.t_span;
                let t_eval = at_time_s.unwrap_or_else(|| t_span.map_or(0.0, |s| s.0));
                let pose = doc.pose(&overrides_owned, t_eval).map_err(|e| format!("failed to build context at t={t_eval}: {e}"))?;
                Self::from_loaded(path_owned.display().to_string(), doc, target_owned.as_deref(), |doc, items| read_all(pose, doc, items), t0)
            })
            .map_err(|e| format!("failed to spawn loader thread: {e}"))?
            .join()
            .map_err(|_| "loader thread panicked".to_string())?
    }

    /// Load an `.ink` assembly from an in-memory source string (great for tests!).
    pub fn load_str(src: &str, name: &str, base: &Path, at_time_s: Option<f64>) -> Result<Self, String> {
        Self::load_str_with_params(src, name, base, at_time_s, &[])
    }

    /// Load an `.ink` assembly from an in-memory source string with explicit parameter overrides.
    pub fn load_str_with_params(src: &str, name: &str, base: &Path, at_time_s: Option<f64>, overrides: &[(String, Given)]) -> Result<Self, String> {
        let t0 = std::time::Instant::now();
        let doc = Doc::load_str_in(ink_catalog::registry(), src, name, base, overrides).map_err(|e| format!("failed to load {name}: {e}"))?;
        let t_span = doc.t_span;
        let t_eval = at_time_s.unwrap_or_else(|| t_span.map_or(0.0, |s| s.0));
        let pose = doc.pose(overrides, t_eval).map_err(|e| format!("failed to build context at t={t_eval}: {e}"))?;
        Self::from_loaded(name.to_string(), doc, None, |doc, items| read_all(pose, doc, items), t0)
    }

    fn from_loaded(
        source: String,
        mut doc: Doc,
        target: Option<&str>,
        read: impl FnOnce(&mut Doc, Vec<ink_lang::Item>) -> Result<(Ctx, Vec<ink_lang::Item>), String>,
        t0: std::time::Instant,
    ) -> Result<Self, String> {
        // One of two models may be meant, or none: what is shown of the one drawn is no answer.
        if let Some(why) = doc.doubt() {
            return Err(why.to_string());
        }
        let items = match target {
            Some(t) => doc.items(t)?,
            None => doc.default_items()?,
        };
        let not_laid = doc.wires_not_laid(&items);
        let (ctx, items) = read(&mut doc, items)?;
        let target = target.or_else(|| doc.default_target_name()).map(str::to_owned);
        let relations = target.as_deref().and_then(|t| doc.target(t)).map(|t| doc.relations_of(&t)).unwrap_or_default();
        let t_span = doc.t_span;
        Ok(Self { not_laid, ..Self::from_doc_items(source, &mut doc, &items, &relations, ctx, t_span, t0)? })
    }

    /// The scene of a document already loaded, as [`Self::load_file`] would give it.
    pub fn from_doc(doc: &Doc, ctx: &Ctx) -> Result<Self, String> {
        Self::from_loaded(String::new(), doc.clone(), None, |_, items| Ok((ctx.clone(), items)), std::time::Instant::now())
    }

    /// Inspect the resolved default placement without loading the source or consuming its graph.
    pub fn inspect_attachments(doc: &mut Doc, items: &[ink_lang::Item], ctx: &Ctx) -> Result<crate::attachment::Audit, String> {
        Self::with_items(doc, items, ctx, crate::attachment::inspect)
    }

    /// Asks `ask` of the scene of these items of a loaded document, whose graph the scene borrows and gives back.
    pub fn with_items<T>(doc: &mut Doc, items: &[ink_lang::Item], ctx: &Ctx, ask: impl FnOnce(&Self) -> T) -> Result<T, String> {
        Self::borrowing(doc, items, ctx, |scene| ask(scene))
    }

    /// The selected placement, including unlaid wires, with hand-drawn fasteners identified.
    pub fn with_fasteners<T>(doc: &mut Doc, target: Option<&str>, items: &[ink_lang::Item], ctx: &Ctx, ask: impl FnOnce(&Self) -> Result<T, String>) -> Result<T, String> {
        let not_laid = doc.wires_not_laid(items);
        Self::borrowing_for(doc, target, items, ctx, |scene| {
            scene.not_laid = not_laid;
            scene.identify_fasteners();
            ask(scene)
        })?
    }

    /// Placement of `target` with fasteners identified, passing both the scene and its raw items.
    pub fn with_fasteners_for<T>(doc: &mut Doc, target: &str, ctx: &Ctx, ask: impl FnOnce(&Self, &[ink_lang::Item]) -> Result<T, String>) -> Result<T, String> {
        let items = doc.items(target)?;
        Self::with_fasteners(doc, Some(target), &items, ctx, |scene| ask(scene, &items))
    }

    fn borrowing<T>(doc: &mut Doc, items: &[ink_lang::Item], ctx: &Ctx, ask: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        let target = doc.default_target_name().map(str::to_owned);
        Self::borrowing_for(doc, target.as_deref(), items, ctx, ask)
    }

    fn borrowing_for<T>(doc: &mut Doc, target: Option<&str>, items: &[ink_lang::Item], ctx: &Ctx, ask: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        // from_doc_items moves the graph into the scene on success. Give it back even on unwind.
        struct Loan<'a> {
            doc: &'a mut Doc,
            scene: AssemblyScene,
        }
        impl Drop for Loan<'_> {
            fn drop(&mut self) {
                self.doc.g = self.scene.fields.take().unwrap().graph.into_inner().unwrap_or_else(|e| e.into_inner());
            }
        }
        let relations = target.map(|t| doc.relations_under(t)).unwrap_or_default();
        let scene = Self::from_doc_items(String::new(), doc, items, &relations, ctx.clone(), doc.t_span, std::time::Instant::now())?;
        Ok(ask(&mut Loan { doc, scene }.scene))
    }

    fn from_doc_items(
        source: String,
        doc: &mut Doc,
        items: &[ink_lang::Item],
        relations: &[ink_lang::PlacedRelation],
        ctx: Ctx,
        t_span: Option<(f64, f64)>,
        t0: std::time::Instant,
    ) -> Result<Self, String> {
        let spring_motion = doc.spring_motion_for(items.iter().map(|i| i.label.as_str()));
        // 0. Collect all parameter indices owned (directly or transitively) by time-dependent solves.
        let mut time_solved_params: Vec<u32> = Vec::new();
        loop {
            let mut changed = false;
            for s in &doc.solves {
                if s.on_t || s.reads.iter().any(|&k| time_solved_params.contains(&(k as u32))) {
                    for &k in &s.owns {
                        let k = k as u32;
                        if !time_solved_params.contains(&k) {
                            time_solved_params.push(k);
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }

        // 1. Deduplicate unique local shapes by NodeId first, then by exact Tape fingerprint
        //    (when constant in time and parameters) so identical catalog fasteners/nuts imported
        //    through multiple files share one LocalShape, one AABB, and one SdfOctree.
        let mut node_to_shape: FxHashMap<NodeId, usize> = FxHashMap::default();
        let mut fp_to_shape: FxHashMap<(u128, usize, usize), usize> = FxHashMap::default();
        let mut shape_nodes: Vec<NodeId> = Vec::new();
        let mut shape_uses_time_solve: Vec<bool> = Vec::new();
        let mut compiled_tapes: Vec<(usize, String, Arc<Tape>, bool)> = Vec::new();
        for it in items {
            if node_to_shape.contains_key(&it.shape) {
                continue;
            }
            let tape = Arc::new(Tape::new(&doc.g, it.shape));
            let names = Names::of(&[&tape], &ctx);
            let uses_time_solve = names.params().iter().any(|k| time_solved_params.contains(k));
            let dep_t = names.reads_t || uses_time_solve;
            if !dep_t {
                let mut fp = Fingerprint::default();
                tape.fingerprint(&mut fp, &names);
                names.raw(&mut fp);
                for &k in names.params() {
                    if let Some(&val) = ctx.params.get(k as usize) {
                        fp.word(k as u64).f64(val);
                    }
                }
                let fp_key = (fp.value(), tape.ssa.len(), tape.code.len());
                if let Some(&existing_sid) = fp_to_shape.get(&fp_key) {
                    node_to_shape.insert(it.shape, existing_sid);
                    continue;
                }
                let sid = compiled_tapes.len();
                fp_to_shape.insert(fp_key, sid);
                node_to_shape.insert(it.shape, sid);
                shape_nodes.push(it.shape);
                shape_uses_time_solve.push(false);
                compiled_tapes.push((sid, it.label.clone(), tape, false));
            } else {
                let sid = compiled_tapes.len();
                node_to_shape.insert(it.shape, sid);
                shape_nodes.push(it.shape);
                shape_uses_time_solve.push(uses_time_solve);
                compiled_tapes.push((sid, it.label.clone(), tape, dep_t));
            }
        }
        let shape_map = node_to_shape;

        let default_window = ([-500.0; 3], [500.0; 3]);
        let shapes: Vec<LocalShape> = compiled_tapes
            .into_par_iter()
            .map(|(sid, label, tape, dep_t)| {
                let (local_aabb, bounds_proven) = compute_local_aabb(&tape, &ctx, default_window);
                LocalShape::new(sid, label, tape, local_aabb, bounds_proven, dep_t)
            })
            .collect();

        // 3. Compile per-instance transforms and compute world AABBs.
        let mut parts = Vec::with_capacity(items.len());
        let mut records: Vec<(String, &serde_json::Value, Option<String>)> = Vec::new();
        let mut name_to_index = FxHashMap::default();
        let mut sheets: FxHashMap<String, Arc<SheetSource>> = FxHashMap::default();
        for (pid, it) in items.iter().enumerate() {
            let shape_id = shape_map[&it.shape];
            let (pose, is_moving, xf_uses_time_solve, time_xf, ranged_pose, adjustable_angle) = match &it.instance {
                None => (RigidTransform::IDENTITY, false, false, None, false, false),
                Some((_, xf)) => {
                    let compiled = CompiledXf::compile(&doc.g, xf);
                    let xf_tapes: Vec<&Tape> = compiled.r.iter().flatten().chain(compiled.t.iter()).collect();
                    let xf_names = Names::of(&xf_tapes, &ctx);
                    let xf_uses_time_solve = xf_names.params().iter().any(|k| time_solved_params.contains(k));
                    let xf_moves = xf_names.reads_t || xf_uses_time_solve;
                    let pose = compiled.eval(&ctx);
                    let ranged = doc.ranged.iter().any(|(k, _)| xf_names.params().contains(&(*k as u32)));
                    let adjustable = !xf_names.params().is_empty() && !Names::of(&xf_tapes[..9], &ctx).params().is_empty();
                    (pose, xf_moves, xf_uses_time_solve, xf_moves.then_some(compiled), ranged, adjustable)
                }
            };
            let world_aabb = pose.apply_aabb(&shapes[shape_id].local_aabb);
            let deforms = shapes[shape_id].depends_on_t;
            let depends_on_time_solve = shape_uses_time_solve[shape_id] || xf_uses_time_solve;
            let material = it.attrs.iter().find(|(k, _)| k == "material").and_then(|(_, v)| match v {
                ink_lang::Value::Str(s) => Some(s.clone()),
                ink_lang::Value::Data(d) => {
                    let m = d.value();
                    let name = m["name"].as_str().unwrap_or("custom");
                    // Extra fields may change the stock (filler, temper, tensile strength).
                    // A library entry is identifiable in full, never by its name alone.
                    Some(if m.as_object().is_some_and(|o| o.len() == 1) || ink::materials::lookup(name).as_ref() == Some(m) { name.to_owned() } else { format!("custom {name}") })
                }
                _ => None,
            });
            let body_ref = it.instance.as_ref().and_then(|(body, _)| doc.body(body));
            let attr_str = |key: &str| -> Option<String> {
                it.attrs.iter().chain(body_ref.map(|b| b.attrs.as_slice()).unwrap_or(&[]).iter()).find(|(k, _)| k == key).and_then(|(_, v)| match v {
                    ink_lang::Value::Str(s) => Some(s.clone()),
                    _ => None,
                })
            };
            let spec_attr = it.attrs.iter().chain(body_ref.map(|b| b.attrs.as_slice()).unwrap_or(&[]).iter()).find(|(k, _)| k == "spec").and_then(|(_, v)| match v {
                ink_lang::Value::Data(d) => Some(d.value()).filter(|r| names_a_product(r)),
                _ => None,
            });
            let process = attr_str("process").or_else(|| attr_str("fabrication"));
            let filed = body_ref.and_then(|b| doc.record_of(b.scope()));
            // What the body says of itself comes first: its own record, then that it is made. The
            // data beside its file is a purchase only if it names a product.
            let made = process.as_deref().is_some_and(|p| !ink_lang::fabrication::Process::bought(p));
            let record = spec_attr.or(filed.filter(|r| !made && names_a_product(r)));
            let sheet_mount = record.and_then(|r| {
                let terms = r["ratings"]["edge-clearance"]["ordered"].as_array()?;
                let read = terms.iter().find(|v| v["read"] == "edge-distance" && v["unit"] == "mm")?;
                let path = terms.iter().find_map(|v| v["number"]["record"].as_array())?;
                let edge_min = path.iter().try_fold(r, |v, k| v.get(k.as_str()?))?.as_f64()?;
                let frame = read["on"].as_str()?;
                let (_, xf) = body_ref?.frames.iter().find(|(k, _)| k == frame)?;
                Some(Box::new(super::SheetMount {
                    frame: CompiledXf::compile(&doc.g, xf).eval(&ctx),
                    hole_min: r["installation"]["sheet-hole-diameter"].as_f64()?,
                    hole_max: r["installation"]["sheet-hole-diameter-max"].as_f64()?,
                    edge_min,
                }))
            });
            let heat_set = record.and_then(|r| {
                super::HeatSetMount::from_record(r, |name| {
                    let (_, xf) = body_ref?.frames.iter().find(|(k, _)| k == name)?;
                    Some(CompiledXf::compile(&doc.g, xf).eval(&ctx).t)
                })
                .map(Box::new)
            });
            let record_material = record.or(filed).and_then(record_material_name);
            let fit_family = record.filter(|_| !made).and_then(|r| fit_family(r, material.as_deref()));
            let bearing = record.and_then(|r| record_bearing_spec(r, &shapes[shape_id].local_aabb, body_ref.and_then(|b| b.name.rsplit('.').next())));
            let contacts = record.and_then(|r| {
                let b = body_ref?;
                let file = doc.home_of(b).replace('\\', "/");
                let series = !doc.is_own_file(doc.home_of(b)) && ["parts/connector/", "parts/electronics/"].iter().any(|dir| file.contains(dir));
                record_contact_cavities(r, series, &shapes[shape_id].local_aabb, |name| {
                    let (_, xf) = b.frames.iter().find(|(k, _)| k == name)?;
                    Some(CompiledXf::compile(&doc.g, xf).eval(&ctx))
                })
            });
            let number = PART_NUMBER_KEYS.iter().find_map(|k| attr_str(k));
            let record_id = body_ref.filter(|b| !made && !doc.is_own_file(doc.home_of(b))).zip(record).map(|(b, r)| {
                let known = records.iter().position(|(file, of, n)| **file == *doc.home_of(b) && *n == number && (std::ptr::eq(*of, r) || *of == r));
                known.unwrap_or_else(|| {
                    records.push((doc.home_of(b).into(), r, number));
                    records.len() - 1
                })
            });
            let sourced_hardware = record_id.is_some()
                && record.is_some_and(|r| {
                    let named = |key: &str| r[key].as_str().is_some_and(|v| !v.trim().is_empty());
                    r["sources"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())))
                        && (named("geometry-table") || named("manufacturer") && named("mpn") && record_material.is_some())
                });
            let drive = record.and_then(|r| {
                record_drive(r, |name| {
                    let (_, xf) = body_ref?.frames.iter().find(|(k, _)| k == name)?;
                    Some(CompiledXf::compile(&doc.g, xf).eval(&ctx).t)
                })
            });
            let (catalog_name, source_file, is_catalog, fastener, thread_stud) = body_ref
                .map(|b| {
                    let home = doc.home_of(b);
                    let stem = Path::new(home).file_stem().and_then(|s| s.to_str()).unwrap_or(&b.name);
                    let own = b.name.rsplit('.').next().unwrap_or(&b.name);
                    let imported = !doc.is_own_file(home);
                    let is_cat = (imported && record.is_some()) || spec_attr.is_some();
                    let cname = if imported { stem.to_string() } else { own.to_string() };
                    let has_seat_frame = b.frames.iter().any(|(fname, _)| fname == "seat");
                    let has_nylon_tag = crate::fastener::has_nylon_insert_tag(&doc.g, b.shape);
                    let fspec = if is_cat { record.and_then(|r| extract_fastener_spec(r, Some(home), &shapes[shape_id].local_aabb, has_nylon_tag, has_seat_frame)) } else { None };
                    let stud = if is_cat {
                        let thread_frame = b.frames.iter().find(|(fname, _)| fname == "thread").map(|(_, xf)| CompiledXf::compile(&doc.g, xf).eval(&ctx));
                        record.zip(thread_frame).and_then(|(r, frame)| extract_thread_stud(r, frame))
                    } else {
                        None
                    };
                    (Some(cname), Some(home.to_string()), is_cat, fspec, stud)
                })
                .unwrap_or_else(|| {
                    let is_cat = spec_attr.is_some();
                    let fspec = spec_attr.and_then(|r| extract_fastener_spec(r, None, &shapes[shape_id].local_aabb, false, false));
                    (None, None, is_cat, fspec, None)
                });
            let inferred_drive = record.filter(|_| drive.is_none()).and_then(|r| {
                let hex = external_drive(r, fastener.as_ref());
                // A malformed declaration rules out automatic tool selection but
                // must not replace the generic driver check in fastener-fit.
                if r.get("drive").is_some() && (fastener.is_some() || hex.is_some()) {
                    return Some(FastenerDrive::Unsupported);
                }
                hex
            });
            let attrs: Vec<&(String, Value)> = it.attrs.iter().chain(body_ref.map(|b| b.attrs.as_slice()).unwrap_or(&[]).iter()).collect();
            // The instance's own statement of intent wins over its body's.
            let own: Vec<&(String, Value)> = it.attrs.iter().collect();
            let says = |a: &[&(String, Value)]| a.iter().any(|(k, _)| INTENT_KEYS.contains(&k.as_str()));
            let role = part_role(doc, if says(&own) { &own } else { &attrs });
            let declared_fastener = attr_flag(doc, &attrs, "fastener") == Some(true);
            let sized = fastener.as_ref().is_some_and(|f| f.kind != crate::fastener::FastenerKind::Screw || f.thread_diameter_mm.is_some() && f.thread_pitch_mm.is_some());
            let unsized_fastener = is_catalog && !sized && record.and_then(|r| r["family"].as_str()).is_some_and(names_a_screw);
            let receiver_kind = infer_receiver_kind(fastener.as_ref(), heat_set.as_deref(), record, source_file.as_deref(), catalog_name.as_deref(), &it.label);
            let sheet = body_ref.map(|b| sheets.entry(b.name.clone()).or_insert_with(|| Arc::new(SheetSource::new(b.clone()))).clone());
            let taps = body_ref.map(|b| declared_taps(doc, &ctx, b, &attrs)).transpose().map_err(|e| format!("part '{}': {e}", it.label))?.unwrap_or_default();
            name_to_index.insert(it.label.clone(), pid);
            let mut loaded = attr_flag(doc, &attrs, "load-bearing") == Some(true);
            let mut forces = Some(Vec::new());
            for loads in ink_catalog::declared_loads(doc, it.shape) {
                loaded = true;
                let Some(loads) = loads else {
                    forces = None;
                    break;
                };
                if let Some(v) = &mut forces {
                    v.extend(loads.into_iter().map(|f| pose.apply_vec(f)));
                }
            }
            parts.push(PlacedPart {
                id: pid,
                name: it.label.clone(),
                shape_id,
                pose,
                world_aabb,
                is_moving,
                deforms,
                depends_on_time_solve,
                time_xf,
                catalog_name,
                material,
                record_material,
                print_plan: ink_lang::print_plan::PrintPlan::read(doc, it)?,
                manufacturer: attr_str("manufacturer").or_else(|| attr_str("material-note").filter(|note| note.starts_with("OSH Cut ")).map(|_| "OSH Cut".to_owned())),
                process,
                is_catalog,
                role,
                // A carried belt or chain bends during assembly without being a wire to cut.
                flexible_cable: cable_role(doc, &ctx, it).map_err(|e| e.message)? == CableRole::Cable || attrs.iter().any(|(k, _)| k == "carried"),
                // (Only a body that Ink makes has a '/' in its name: what a design says of its own does not make it one.)
                tie: body_ref.is_some_and(|b| b.name.contains('/') && b.attrs.iter().any(|(k, v)| k == "harness" && matches!(v, Value::Str(s) if s == "tie"))),
                link_of: attrs
                    .iter()
                    .any(|(k, v)| k == "drive" && matches!(v, ink_lang::Value::Data(d) if d.value()["member"] == "cable-chain"))
                    .then(|| it.label.rsplit_once('/').map(|(chain, _)| chain.to_string()))
                    .flatten(),
                purchase_info: attrs.iter().any(|(k, _)| matches!(k.as_str(), "mpn" | "sku" | "supplier" | "vendor" | "part_number" | "part-number" | "datasheet")),
                sheet,
                taps,
                source_file,
                record_id,
                sourced_hardware,
                fit_family,
                fastener,
                drive,
                inferred_drive: inferred_drive.map(Box::new),
                sheet_mount,
                heat_set,
                snaps_in: record.map(|r| &r["installation"]).filter(|i| i["panel"] == "snaps in").and_then(|i| {
                    let (_, xf) = body_ref?.frames.iter().find(|(k, _)| k == "panel-cutout")?;
                    let thick = |k: usize| i["panel-thickness-mm"][k].as_f64();
                    Some((CompiledXf::compile(&doc.g, xf).eval(&ctx), thick(0).zip(thick(1)).map(|(lo, hi)| [lo, hi])))
                }),
                bearing,
                shaft_hold: record.and_then(shaft_hold),
                adhesive: record.is_some_and(|r| r["mechanical"]["adhesive"].is_string())
                    || attr_flag(doc, &attrs, "adhesive") == Some(true)
                    || matches!(attr_text(&attrs, "attachment").as_deref(), Some(how) if stated_hold(how)),
                loaded,
                forces,
                ranged_pose,
                adjustable_angle,
                contacts,
                receiver_kind,
                thread_stud,
                declared_fastener,
                drawn_from: None,
                unsized_fastener,
            });
        }

        // 4. Record declared `(contact A B ZONE)` metadata lazily (zero eager tape compilation).
        let contact_pairs = build_contact_pairs(doc, &parts, relations, &ctx, &time_solved_params);
        let stated_threads = stated_threads(doc, &parts, relations, &ctx);
        let hanging = hanging(&parts, relations);
        let holds = relations
            .iter()
            .filter_map(|r| {
                let kind = &r.kind.as_ref()?.name;
                if kind == "rail-guide" {
                    parts[*name_to_index.get(&r.b)?].loaded = true;
                }
                if !stated_hold(kind) {
                    return None;
                }
                let mut names = r.kind.as_ref()?.data.iter().filter(|(key, _)| key == "adhesive");
                let adhesive = match (names.next(), names.next()) {
                    (Some((_, Value::Str(name))), None) => Some(name.clone()),
                    _ => None,
                };
                Some((*name_to_index.get(&r.a)?, *name_to_index.get(&r.b)?, super::DeclaredHold { kind: kind.clone(), adhesive }))
            })
            .collect();
        let drives = crate::attachment::drives(doc, items, &parts, &ctx);

        let wires = wire_runs(doc, items, &parts, &name_to_index, &ctx);
        // The loader is done with its graph: the kernel's answers and later proofs build on it.
        let fields = Fields::new(std::mem::take(&mut doc.g), shape_nodes);
        Ok(Self {
            drives,
            source,
            shapes,
            parts,
            name_to_index,
            contact_pairs,
            stated_threads,
            hanging,
            holds,
            ties: items.iter().map(ink_lang::loose::tie).collect(),
            wires,
            ctx,
            t_span,
            load_ms: t0.elapsed().as_secs_f64() * 1000.0,
            fields: Some(fields),
            joints: Default::default(),
            not_laid: Vec::new(),
            spring_motion,
            unread_fasteners: Vec::new(),
            shaped_as_bolts: Vec::new(),
            loose: Vec::new(),
        })
    }
}

/// Does a JSON record name something sold (a number, maker, seller or series; or a name and where
/// its data comes from)? The dimensions a custom part reads from beside its file do not.
fn names_a_product(record: &serde_json::Value) -> bool {
    let has = |k: &str| record.get(k).is_some_and(|v| !v.is_null());
    ["mpn", "suppliers", "family", "manufacturer"].into_iter().any(has) || has("name") && has("sources")
}

/// Is a record's family one of screws, not of what is used with them (`screw-terminal`, `bolt-on hub`)?
fn names_a_screw(family: &str) -> bool {
    family
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .rfind(|w| !w.is_empty())
        .is_some_and(|w| ["screw", "screws", "bolt", "bolts", "stud", "rivet"].contains(&w))
}

/// Attrs that state a part's own number.
const PART_NUMBER_KEYS: [&str; 4] = ["mpn", "part-number", "part_number", "sku"];

/// The attrs `part_role` reads.
const INTENT_KEYS: [&str; 9] = ["role", "bom", "context", "reference", "reference-kind", "process", "fabrication", "buy", "cots"];

fn attr<'a>(attrs: &[&'a (String, Value)], key: &str) -> Option<&'a Value> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn attr_text(attrs: &[&(String, Value)], key: &str) -> Option<String> {
    match attr(attrs, key)? {
        Value::Str(s) => Some(s.trim().to_ascii_lowercase()),
        _ => None,
    }
}

fn attr_flag(doc: &Doc, attrs: &[&(String, Value)], key: &str) -> Option<bool> {
    match attr(attrs, key)? {
        Value::Field(f, _) => doc.g.as_const(*f).filter(|x| x.is_finite()).map(|x| x != 0.0),
        Value::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        Value::Data(d) => d.value().as_bool(),
        _ => None,
    }
}

/// The intent the BOM reads (`ink-bom`'s reference and explicit-buy words), item attrs first.
fn part_role(doc: &Doc, attrs: &[&(String, Value)]) -> PartRole {
    let reference = attr_text(attrs, "role").is_some_and(|r| matches!(r.as_str(), "reference" | "context" | "reference-only"))
        || attr_flag(doc, attrs, "bom") == Some(false)
        || attr_flag(doc, attrs, "context") == Some(true)
        || attr_flag(doc, attrs, "reference") == Some(true)
        || attr(attrs, "reference-kind").is_some();
    let buy = |t: String| ink_lang::fabrication::Process::bought(&t);
    if reference {
        PartRole::Reference
    } else if attr_text(attrs, "process").or_else(|| attr_text(attrs, "fabrication")).is_some_and(buy)
        || attr_flag(doc, attrs, "buy") == Some(true)
        || attr_flag(doc, attrs, "cots") == Some(true)
    {
        PartRole::Bought
    } else {
        PartRole::Make
    }
}

/// `(attr threads "FRAMES=SPEC")` entries with an ISO metric size, on the frames they name, read
/// by the kernel's own reader so verify and the load agree on every form. A declaration excuses
/// CNC findings (`dfm::cnc`), so one that does not read is refused, never dropped. A spec of
/// another standard (`1/4-20 UNC`) is read by drawings, not here: it explains no CNC finding.
fn declared_taps(doc: &Doc, ctx: &Ctx, body: &ink_lang::Body, attrs: &[&(String, Value)]) -> Result<Vec<DeclaredTap>, String> {
    let flat = attr(attrs, "flat-pilots");
    let Some(value) = attr(attrs, "threads") else {
        return if flat.is_some() { Err("flat-pilots needs (attr threads ...) with full thread depths".into()) } else { Ok(Vec::new()) };
    };
    let names: Vec<&str> = body.frames.iter().map(|(n, _)| n.as_str()).collect();
    let entries = ink_lang::threads::parse_entries(value, body.of.as_deref().unwrap_or(&body.name), &names)?;
    let mut taps: Vec<_> = entries
        .into_iter()
        .filter_map(|(frame, e)| {
            let spec = e.metric?;
            let xf = &body.frames.iter().find(|(n, _)| *n == frame)?.1;
            let f = CompiledXf::compile(&doc.g, xf).eval(ctx);
            Some(DeclaredTap {
                mouth: f.t,
                out: f.apply_vec([0.0, 0.0, 1.0]),
                radius_mm: 0.5 * spec.major_mm,
                pitch_mm: spec.pitch_mm,
                depth_mm: spec.depth_mm,
                flat_pilot_mm: None,
                frame,
                thread: e.spec,
            })
        })
        .collect();
    if let Some(flat) = flat {
        // Only an explicit, unambiguous process can replace the assumed drill point.
        let usage = "flat-pilots expects FRAMES=DEPTH or FRAMES=MIN..MAX in mm, one string or a vec of strings";
        for entry in ink_lang::threads::entry_texts(flat).map_err(|_| usage)? {
            let (pattern, depths) = entry.split_once('=').ok_or(usage)?;
            let (lo, hi) = depths.split_once("..").unwrap_or((depths, depths));
            let mm = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.).ok_or(usage);
            let (lo, hi) = (mm(lo)?, mm(hi)?);
            let mut matched = false;
            for tap in taps.iter_mut().filter(|t| ink_lang::threads::glob_match(pattern.trim(), &t.frame)) {
                matched = true;
                if !tap.depth_mm.is_some_and(|d| d <= lo && lo <= hi) || tap.flat_pilot_mm.replace((lo, hi)).is_some() {
                    return Err(format!("flat-pilots '{entry}' for {} needs one depth range with stated full thread depth ≤ minimum ≤ maximum", tap.frame));
                }
            }
            if !matched {
                return Err(format!("flat-pilots '{entry}' names no declared metric tap"));
            }
        }
    }
    Ok(taps)
}

impl DeclaredTap {
    pub(crate) fn is_left(&self) -> bool {
        self.thread.to_ascii_uppercase().contains("LH")
    }

    /// The farthest the thread's void may reach from its axis: the major radius plus H/8, where
    /// ISO 68-1's fundamental triangle (height H = 0.866 P) peaks past the basic major diameter
    /// at an internal thread's root. A modeled thread's clearance lies inside it; a feature
    /// beyond it is no part of this thread.
    pub(crate) fn reach_mm(&self) -> f64 {
        self.radius_mm + 0.866_025_4 * self.pitch_mm / 8.0
    }

    /// Is it the thread `d` x `p` all through nut `f`, in whose frame it is: on its axis, in from one of its faces, and right-hand,
    /// or left-hand where `mirrored`?
    pub(crate) fn threads_nut(&self, f: &crate::fastener::FastenerSpec, (d, p): (f64, f64), mirrored: bool) -> bool {
        let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let face = if self.out[2] > 0.0 { f.length_mm } else { 0.0 };
        let on_axis = |depth: f64| (self.mouth[0] - depth * self.out[0]).hypot(self.mouth[1] - depth * self.out[1]) <= crate::fastener::thread_off_mm(d);
        same(2.0 * self.radius_mm, d)
            && same(self.pitch_mm, p)
            && self.is_left() == mirrored
            && self.out[2].abs() > 0.999
            && on_axis(0.0)
            && on_axis(f.length_mm)
            && (self.mouth[2] - face).abs() <= 0.1 * p
            && self.depth_mm.is_none_or(|depth| depth >= f.length_mm - 0.1 * p)
    }
}

/// In a hand-written metric record, s is the width across flats. On a socket head
/// it describes the recess instead, so only read it for nuts and known external heads.
fn external_drive(record: &serde_json::Value, spec: Option<&crate::fastener::FastenerSpec>) -> Option<FastenerDrive> {
    // The contact checker does not recognize all drive families (e.g. ISO 4162).
    let field = |key: &str| record["dimensions"].get(key).or_else(|| record["geometry"].get(key));
    let d = spec.and_then(|f| f.thread_diameter_mm).or_else(|| field("d").or_else(|| field("diameter"))?.as_f64().filter(|&d| d > 0.0))?;
    let family = record["family"].as_str().unwrap_or_default().to_ascii_lowercase();
    let standard = if family == "hex-cap" { Some(FastenerDrive::Unsupported) } else { FastenerDrive::external_hex(&family, d) };
    if standard.is_none() && !spec.is_some_and(|f| f.kind == crate::fastener::FastenerKind::Nut) {
        return None;
    }
    if record.get("units").is_some_and(|units| units != "mm") {
        return Some(FastenerDrive::Unsupported);
    }
    let Some(s) = field("s").or_else(|| field("across-flats")) else { return standard };
    // Without units, only assume millimetres for known metric socket sizes.
    let Some(mm) = s.as_f64().filter(|&mm| mm > d) else { return Some(FastenerDrive::Unsupported) };
    if record.get("units").is_none() && crate::tool_access::ToolSpec::stock_socket_dia_mm(mm).is_none() {
        return Some(FastenerDrive::Unsupported);
    }
    Some(FastenerDrive::ExternalHex { mm, base: None })
}

fn record_drive(record: &serde_json::Value, frame: impl FnOnce(&str) -> Option<V3>) -> Option<FastenerDrive> {
    let drive = record.get("drive")?.as_object()?;
    let kind = drive.get("kind")?.as_str()?;
    let size = drive.get("size").and_then(|s| s.as_f64());
    let floor = || drive.get("frame").and_then(|v| v.as_str()).and_then(frame);
    let int_size = size.filter(|&s| s.is_finite() && (0.0..=255.0).contains(&s) && (s - s.round()).abs() < 1e-9).map(|s| s.round() as u8);
    Some(match (record["units"].as_str(), kind, size, int_size) {
        (Some("mm"), "hex", Some(mm), _) => FastenerDrive::ExternalHex { mm, base: floor() },
        (Some("mm"), "hex-socket", Some(mm), _) => FastenerDrive::HexSocket { mm, floor: floor() },
        (_, "cross-ph", _, Some(sz)) => FastenerDrive::Phillips { size: sz, floor: floor() },
        (_, "cross-pz", _, Some(sz @ 0..=4)) => FastenerDrive::Pozidriv { size: sz, floor: floor() },
        (_, "torx", _, Some(sz)) => FastenerDrive::Torx { size: sz, floor: floor() },
        _ => FastenerDrive::Unsupported,
    })
}

/// The contact cavities of a crimp housing, where its record or its frames place every one. Never
/// inferred from a count and a pitch: a jig has pins too, and a panel connector's contacts can stand
/// off its origin where its screws are. Three kinds of record place them:
/// - `kind` "connector housing" with a `cavity-0`, `cavity-1`, ... frame for each of its `circuits`,
///   z along the contact;
/// - `mounting.type` "cable-housing", which lists each centre in the part's xy plane;
/// - a wire-to-board housing of a catalog `series` with a `mouths` point for each of its `pins`.
///
/// A listed layout has its axis from the part's `mate` frame, which must face along z. The catalog's
/// own `series` (its connector and electronics folders) are drawn so; only there may the frame be missing.
fn record_contact_cavities(record: &serde_json::Value, series: bool, local_aabb: &Aabb, frame: impl Fn(&str) -> Option<RigidTransform>) -> Option<Box<super::ContactCavities>> {
    let pos = |v: &serde_json::Value| v.as_f64().filter(|x| x.is_finite() && *x > 0.0);
    let (g, mounting) = (&record["geometry"], &record["mounting"]);
    let pitch_mm = pos(&g["pitch"]).or_else(|| pos(&mounting["pitch"]))?;
    const Z: V3 = [0.0, 0.0, 1.0];
    let axes: Vec<(V3, V3)> = if record["kind"] == "connector housing" {
        let n = g["circuits"].as_u64().filter(|n| (1..=1000).contains(n))?;
        (0..n).map(|k| frame(&format!("cavity-{k}")).map(|f| (f.t, f.apply_vec(Z)))).collect::<Option<_>>()?
    } else {
        let list = if mounting["type"] == "cable-housing" {
            mounting["receptacle-centres"].as_array().or_else(|| mounting["positions"].as_array())?
        } else if series {
            g["mouths"].as_array().filter(|m| g["pins"].as_u64() == Some(m.len() as u64))?
        } else {
            return None;
        };
        if !frame("mate").map_or(series, |f| f.apply_vec(Z)[2].abs() > 1.0 - 1e-9) {
            return None;
        }
        list.iter().map(|v| Some(([v[0].as_f64()?, v[1].as_f64()?, 0.0], Z))).collect::<Option<_>>()?
    };
    // A layout that does not fit inside the part is drawn in some other frame.
    let across = |(o, u): &(V3, V3)| (0..3).all(|k| u[k].abs() > 0.5 || local_aabb.lo[k] < o[k] && o[k] < local_aabb.hi[k]);
    (!axes.is_empty() && axes.iter().all(across)).then(|| Box::new(super::ContactCavities { axes, pitch_mm }))
}

/// A named property can contradict a library entry with the same stock name.
fn stock_override(r: &serde_json::Value) -> bool {
    ["tensile", "yield", "glass-fiber-percent", "filler", "reinforcement", "condition"].iter().any(|k| !r[*k].is_null())
}

/// An ungraded manufacturer's housing gives a comparison for screw selection,
/// never evidence of the material at the tap. Only accept whole family names.
/// A separate core, bore, temper, filler or property overrides that comparison.
fn fit_family(r: &serde_json::Value, stated: Option<&str>) -> Option<&'static str> {
    if !r["sources"].as_array()?.iter().any(|s| s.as_str().is_some_and(|v| !v.trim().is_empty()))
        || stock_override(r)
        || stock_override(&r["mechanical"])
        || !r["temper"].is_null()
        || !r["mechanical"]["temper"].is_null()
        || !r["mechanical"]["material"].is_null()
        || !r["materials"].is_null()
        || !r["purchase-configuration"]["bearing-material"].is_null()
    {
        return None;
    }
    let stock = &r["material"];
    let body = if let Some(stated) = stated {
        // A bought part whose author explicitly allows either metal for its core.
        // The purpose of the requirement does not identify a grade.
        if !stock.is_null() || !stated.contains(" or ") {
            return None;
        }
        match stated.split_once(" (") {
            Some((metals, purpose)) => {
                // Only words of purpose are harmless here. In particular a
                // temper, grade or property in parentheses must stay visible.
                for word in purpose.strip_suffix(')')?.split_whitespace() {
                    if !matches!(word, "required" | "for" | "tapped" | "core" | "body" | "housing" | "thread") {
                        return None;
                    }
                }
                metals
            }
            None => stated,
        }
    } else if let Some(fields) = stock.as_object() {
        if !fields.iter().all(|(k, value)| match k.as_str() {
            "body" | "housing" => true,
            "shaft" | "end-caps" | "contacts" | "insulators" => {
                value.as_str().is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "alloy steel" | "polyacetal (pom)" | "gold-plated copper alloy" | "polycarbonate / pbt"))
            }
            _ => false,
        }) {
            return None;
        }
        match (fields.get("body"), fields.get("housing")) {
            (Some(v), None) | (None, Some(v)) => v.as_str()?,
            _ => return None,
        }
    } else {
        stock.as_str()?
    };
    let key = body.trim().to_ascii_lowercase().replace("aluminium", "aluminum");
    match key.as_str() {
        "aluminum" | "aluminum alloy" | "aluminum, alloy unspecified" | "aluminum alloy / laminated silicon steel" | "steel or aluminum" | "aluminum or steel" => Some("aluminum"),
        "galvanized steel" | "carbon steel" | "alloy steel" => Some("steel"),
        "stainless steel" | "martensitic stainless steel" => Some("stainless"),
        "nylon" => Some("nylon"),
        _ => None,
    }
}

fn record_material_name(r: &serde_json::Value) -> Option<String> {
    let stock = |r: &serde_json::Value| {
        let name = material_text(r.get("material")?)?;
        Some(match r.get("temper") {
            Some(temper) => format!("{name}-{}", temper.as_str().unwrap_or("unspecified")),
            None => name,
        })
    };
    let mut all = [stock(r), stock(&r["mechanical"]), material_text(&r["purchase-configuration"]["bearing-material"]), material_text(&r["materials"])]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    all.sort();
    all.dedup();
    if stock_override(r) || stock_override(&r["mechanical"]) || (r["mechanical"]["material"].is_null() && !r["mechanical"]["temper"].is_null()) {
        all.push("custom stock properties".into());
    }
    (!all.is_empty()).then(|| all.join(" / "))
}

/// Retain the whole description. A component list does not say which
/// component carries the thread, and a grade without its temper is ambiguous.
fn material_text(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_string),
        serde_json::Value::Array(values) => {
            let all: Vec<_> = values.iter().map(|v| material_text(v).unwrap_or_else(|| "unspecified".into())).collect();
            (!all.is_empty()).then(|| all.join(" / "))
        }
        serde_json::Value::Object(m) => {
            if m.len() == 2
                && let (Some(alloy), Some(temper)) = (v["alloy"].as_str(), v["temper"].as_str())
            {
                return Some(format!("{alloy}-{temper}"));
            }
            // A numeric property or reinforcement percentage is part of the declaration too.
            let all: Vec<_> = m
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "finish" | "color" | "colour" | "density"))
                .map(|(k, v)| material_text(v).unwrap_or_else(|| format!("{k} {v}")))
                .collect();
            (!all.is_empty()).then(|| all.join(" / "))
        }
        _ => None,
    }
}

fn stated_hold(kind: &str) -> bool {
    matches!(
        kind,
        "glue"
            | "glued"
            | "adhesive"
            | "epoxy"
            | "bond"
            | "bonded"
            | "tape"
            | "taped"
            | "press-fit"
            | "snap-fit"
            | "weld"
            | "welded"
            | "magnet"
            | "solder"
            | "soldered"
            | "screwed"
    )
}

// The catalog supplies the mechanism, never the fit or even the bore axis.
fn shaft_hold(record: &serde_json::Value) -> Option<super::ShaftHold> {
    use super::ShaftHold::*;
    let family = record["family"].as_str().unwrap_or_default();
    let lock = record["mechanical"]["shaft-lock"].as_str();
    Some(match family {
        "collar-set"
        | "collar-clamp"
        | "collar-split"
        | "shaft-collar"
        | "profile shaft collar"
        | "clamping-collar"
        | "split-clamp"
        | "clamping-hub"
        | "jaw-profile-clamp-hub"
        | "jaw-hub"
        | "oldham-hub"
        | "pololu-hub"
        | "rigid-clamp"
        | "rigid-split"
        | "rigid-set"
        | "rigid-set-screw"
        | "sk-shaft-support"
        | "shf-shaft-support"
        | "dual-shaft-support"
        | "removable-shaft-support"
        | "tube-connector-clamp"
        | "tube-clamp"
        | "post-clamp"
        | "MISUMI-SHA"
        | "MISUMI-SHF"
        | "beam-profile"
        | "bellows-coupling"
        | "beam"
        | "bellows"
        | "jaw-clamp-coupling"
        | "oldham"
        | "elastomer-jaw-coupling"
        | "oldham-coupling"
        | "beam-coupling"
        | "high-response-coupling"
        | "rigid-coupling"
        | "plum"
        | "jaw"
        | "wcp-helical-beam-coupler" => Clamp,
        "collar" => Clamp,
        // goBILDA catalog family codes for clamping hubs and shaft collars.
        "1301" | "1302" | "1305" | "1309" | "1310" | "1311" | "2910" | "2920" | "1400" | "1401" | "2320" | "4000" => Clamp,
        "DIN471"
        | "DIN471-heavy"
        | "DIN983"
        | "DIN6799"
        | "ASME-B18.27-NA1"
        | "ASME-B18.27-NA3"
        | "source-profile-retaining-ring"
        | "wcp-retaining-rings"
        | "wcp-retaining-e-clips" => Ring,
        _ if record["geometry"]["pinch-slot"].is_number() => Clamp,
        _ if record["geometry"]["set-screw-major"].as_f64().is_some_and(|d| d > 0.) => Clamp,
        _ if lock.is_some_and(|l| l.contains("set screw")) => Clamp,
        _ if family.contains("coupler") || family.contains("pulley") || family.contains("hub") || family.contains("collar") || family == "retaining-ring" || lock.is_some() => {
            Unknown
        }
        _ => return None,
    })
}

fn record_bearing_spec(r: &serde_json::Value, local_aabb: &Aabb, body: Option<&str>) -> Option<BearingSpec> {
    let fam = r.get("family").and_then(serde_json::Value::as_str).unwrap_or("").to_ascii_lowercase();
    let pos = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0);
    // Angular bearings share one catalog record across two rings and the balls.
    // The outer ring spans the complete seat envelope. Count each assembly once.
    if fam == "angular-contact-ball-bearing" {
        if body != Some("outer-ring") {
            return None;
        }
        let data = r.get("catalog-data")?;
        let (bore, od, width) = (pos(data.get("d"))?, pos(data.get("D"))?, pos(data.get("T"))?);
        return (od > bore && local_aabb.is_valid()).then_some(BearingSpec { bore_diameter_mm: bore, outer_diameter_mm: od, width_mm: width, is_linear: false });
    }
    if fam.contains("bearing") && !fam.contains("block") && !fam.contains("housing") && !fam.contains("pillow") {
        let g = r.get("geometry")?;
        let bore = pos(g.get("bore-diameter")).or_else(|| pos(g.get("bore")))?;
        let od = pos(g.get("outer-diameter")).or_else(|| pos(g.get("od")))?;
        let width = pos(g.get("width")).or_else(|| pos(g.get("length")))?;
        if od > bore && local_aabb.is_valid() {
            return Some(BearingSpec { bore_diameter_mm: bore, outer_diameter_mm: od, width_mm: width, is_linear: false });
        }
    }
    if fam.contains("linear-bushing") || fam.contains("linear-bearing") || fam.contains("sleeve-bushing") {
        let pc = r.get("purchase-configuration").or_else(|| r.get("geometry"))?;
        let bore = pos(pc.get("nominal-shaft-diameter-mm")).or_else(|| pos(pc.get("bore-diameter")))?;
        let od = pos(pc.get("listed-outer-diameter-mm")).or_else(|| pos(pc.get("outer-diameter")))?;
        let width = pos(pc.get("listed-length-mm")).or_else(|| pos(pc.get("length"))).or_else(|| pos(pc.get("width")))?;
        if od > bore && local_aabb.is_valid() {
            return Some(BearingSpec { bore_diameter_mm: bore, outer_diameter_mm: od, width_mm: width, is_linear: true });
        }
    }
    None
}

fn infer_receiver_kind(
    fastener: Option<&crate::fastener::FastenerSpec>,
    heat_set: Option<&super::HeatSetMount>,
    record: Option<&serde_json::Value>,
    source_file: Option<&str>,
    catalog_name: Option<&str>,
    label: &str,
) -> Option<ThreadedReceiverKind> {
    if fastener.is_some_and(|f| f.kind == crate::fastener::FastenerKind::Nut) {
        return Some(ThreadedReceiverKind::Nut);
    }
    if heat_set.is_some() {
        return Some(ThreadedReceiverKind::HeatSetInsert);
    }
    let rec_str = |k: &str| record.and_then(|r| r.get(k)).and_then(serde_json::Value::as_str).unwrap_or("").to_ascii_lowercase();
    let fam = rec_str("family");
    let name = rec_str("name");
    let cat = catalog_name.unwrap_or("").to_ascii_lowercase();
    let src = source_file.unwrap_or("").replace('\\', "/").to_ascii_lowercase();
    if ["hnta", "t-nut", "t-slot-nut", "extrusion-nut"].iter().any(|f| fam.contains(f)) || name.contains("t-nut") || cat.starts_with("hnta") {
        return Some(ThreadedReceiverKind::TNut);
    }
    if fam.contains("clinch") || name.contains("clinch") || cat.starts_with("cls-") || cat.starts_with("pem-") {
        return Some(ThreadedReceiverKind::ClinchNut);
    }
    if fam.contains("standoff") || name.contains("standoff") || (src.contains("/insert/") && cat.starts_with("key-")) {
        return Some(ThreadedReceiverKind::Standoff);
    }
    if fam.contains("heat-set") || name.contains("heat-set") {
        return Some(ThreadedReceiverKind::HeatSetInsert);
    }
    // A custom brass heat-set insert (corexy's inline `(body insert ...)`), by its name where no record says what it is.
    let leaf = label.rsplit('/').next().unwrap_or(label).to_ascii_lowercase();
    if record.is_none() && (leaf == "insert" || leaf.starts_with("insert-") || leaf.starts_with("insert_")) {
        return Some(ThreadedReceiverKind::HeatSetInsert);
    }
    None
}

/// Parse exactly one assignment. Use [`AssemblyScene::load_file_with_param_strs`] for grouped parameters.
pub fn parse_param_override(raw: &str) -> Result<(String, Given), String> {
    let values = AssemblyScene::overrides(&[raw.to_owned()])?;
    let [value]: [_; 1] = values.try_into().map_err(|_| "expected a single --param assignment")?;
    Ok(value)
}

pub(crate) fn compute_local_aabb(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3)) -> (Aabb, bool) {
    match extent(tape, ctx, window) {
        Extent::Bounded(lo, hi) => {
            let aabb = if let Some((tlo, thi, _)) = bounds_quick(tape, ctx, lo, hi) { Aabb::new(tlo, thi) } else { Aabb::new(lo, hi) };
            (aabb, true)
        }
        Extent::Empty => (Aabb::new([0.0; 3], [0.0; 3]), true),
        Extent::Unbounded | Extent::Stopped => {
            let aabb = match bounds_quick(tape, ctx, window.0, window.1) {
                Some((lo, hi, _)) => Aabb::new(lo, hi),
                None => Aabb::new(window.0, window.1),
            };
            (aabb, false)
        }
    }
}

/// Match the first body of a solved wire at each placement, including a wiring inside a subassembly.
/// Parts marked flexible by hand and belts have no such route. Never infer a loose end from the marker.
fn wire_runs(doc: &Doc, items: &[ink_lang::Item], parts: &[PlacedPart], ids: &FxHashMap<String, usize>, ctx: &Ctx) -> Vec<super::WireRun> {
    use super::contacts::path_covers;
    let mut first = FxHashMap::default();
    for a in &doc.assemblies {
        for w in &a.wirings {
            for x in &w.wires {
                if let Some(s) = x.stretches.first()
                    && x.refused.is_none()
                    && x.make.flat.is_none()
                    && x.cores.len() == 1
                    && x.loose.is_empty()
                {
                    first.insert(format!("{}/{}/{}", a.name, w.name, s.body), (a, x));
                }
            }
        }
    }
    if first.is_empty() {
        return Vec::new();
    }
    items
        .iter()
        .filter_map(|it| {
            let &(a, x) = first.get(&it.instance.as_ref()?.0)?;
            let (loom, _) = it.label.rsplit_once('/')?;
            let (under, _) = loom.rsplit_once('/')?;
            let bodies = x.stretches.iter().map(|s| ids.get(&format!("{loom}/{}", s.body)).copied()).collect::<Option<Vec<_>>>()?;
            let placed = |name: &str| {
                let path = format!("{under}/{name}");
                if let Some(&id) = ids.get(&path) { vec![id] } else { parts.iter().filter(|p| path_covers(&path, &p.name)).map(|p| p.id).collect() }
            };
            let supplier = match &x.supplied {
                Some(part) => {
                    let on = placed(part);
                    if on.is_empty() {
                        return None;
                    }
                    on
                }
                None => Vec::new(),
            };
            let contact = |e: &ink_lang::wiring::End| {
                let id = *ids.get(&format!("{under}/{}", e.part))?;
                let b = doc.body(&items[id].instance.as_ref()?.0)?;
                let at = if let Some((port, name)) = e.at.split_once('/') {
                    &b.ports.port(port)?.pins.iter().find(|p| p.name == name)?.at
                } else {
                    &b.frames.iter().find(|(name, _)| name == &e.at)?.1
                };
                Some((id, CompiledXf::compile(&doc.g, at).eval(ctx)))
            };
            let mut pins = [None, None];
            let mut fittings = [Vec::new(), Vec::new()];
            for side in 0..2 {
                let pin = x.cores[0].ends[side].as_ref()?;
                pins[side] = contact(pin);
                for w in &a.wirings {
                    for plug in &w.plugs {
                        let path = format!("{}/{}", w.name, plug.name);
                        if path_covers(&path, &pin.part) {
                            let housing = placed(&path);
                            if housing.is_empty() {
                                return None;
                            }
                            fittings[side].extend(housing);
                            pins[side] = w.mates.iter().find(|[_, end]| end == pin).and_then(|[seat, _]| contact(seat));
                        }
                    }
                    for c in w.crimps.iter().filter(|c| c.on == *pin) {
                        let contact = placed(&format!("{}/{}", w.name, c.name));
                        if contact.is_empty() {
                            return None;
                        }
                        fittings[side].extend(contact);
                    }
                }
            }
            Some(super::WireRun { bodies, pins, fittings, radius: x.make.radius, supplier })
        })
        .collect()
}
