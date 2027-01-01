//! A model to draw: each placed part's exact field (its tape), box, volume, mass and
//! material, read from an `.ink` file with the catalog's registry.

// Compile the BOM symmetry proof against the same kernel types.
#[path = "../../bom/crates/ink-bom/src/extract/mirror.rs"]
mod mirror;
// Use the BOM's reference predicate without loading its procurement engine.
#[path = "../../../viewport/src/ink_open/placed.rs"]
#[allow(dead_code)]
mod placed;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::interval::{I, add_dir, add_o, mul_o};
use ink_core::tape::{Op, Tape};
use ink_core::{eval, graph, tape};
use ink_kernel::query::{self, Until};
use ink_lang as lang;
use ink_lang::view::ModelView;
use ink_lang::{Item, Value};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// How closely a part's volume (and so its mass) is integrated: the fraction of it the kernel's
/// bounds may still differ by.
pub const VOLUME_ACCURACY: f64 = 1e-3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartKind {
    Fabricated,
    Other,
    Reference,
}

/// One placed part: a body, or one instance of a body in an assembly.
#[derive(Clone)]
pub struct Part {
    /// Its path in the model (`root/stage/housing`).
    pub label: String,
    /// What the parts list calls it: its file's name where it is imported, else its body's.
    pub name: String,
    /// The body's own unqualified name (e.g. `part`, `root`) for disambiguating bodies in one file.
    pub body_name: String,
    /// What it is an instance of: its body's file, shape and stated material, density or mass,
    /// and its hand, unless symmetry proves both hands identical.
    /// Parts are one row of a parts list where this is the same, whatever they are called.
    pub source: String,
    /// Canonical `Doc` body name (`chassis`, `hmod.actuator-housing`) when instanced from a body.
    pub(crate) body_target: Option<String>,
    pub(crate) mirror: bool,
    pub(crate) other_hand: bool,
    pub material: Option<String>,
    /// Explicit `(attr process ...)` or `(attr fabrication ...)` string, if stated.
    pub(crate) process: Option<String>,
    /// Declared `(attr thickness ...)` in mm, if stated.
    pub(crate) thickness: Option<f64>,
    pub(crate) kind: PartKind,
    pub tape: Arc<Tape>,
    pub(crate) thread_display: Option<crate::thread_display::PartDisplay>,
    pub lo: V3,
    pub hi: V3,
    /// Its body's volume and mass, measured when first asked (`Part::measures`): shared
    /// by every instance of one body, and measured while the views are traced.
    measure: Arc<Measure>,
    /// `(attr tolerance ...)`, mm.
    pub tolerance: Option<f64>,
    /// `(attr section-hatch ...)` (or `(attr hatch ...)`): whether a section hatches its cut
    /// face, where the model says.
    pub hatch_override: Option<bool>,
    /// A standard fastener, pin, key or solid shaft: left unhatched where an assembly's section
    /// cuts it (ASME Y14.2), as its catalog record's kind, its catalog folder or its body's name says.
    pub is_standard_unhatched: bool,
    /// A bearing's rolling elements within it: the tags (`balls`, `rollers`, in the model's
    /// graph) of the constructions they are, which a section leaves unhatched.
    pub rolling: Vec<u32>,
    /// Every frame of its body, placed: a tapped hole is named by the frame at its mouth.
    pub frames: Vec<Frame>,
    /// Its tapped holes whose thread its catalog record or the model itself names (`model::taps`).
    pub taps: Vec<Tap>,
}

/// A frame of a part's body, placed in the model.
#[derive(Clone, Debug)]
pub struct Frame {
    pub name: String,
    pub at: V3,
    /// Unit: its z.
    pub out: V3,
}

/// A tapped hole: the frame at its mouth, z out of it, and the thread named for it. Geometry
/// alone names no thread: a record, the model or the caller does (`NamedBy`).
#[derive(Clone, Debug)]
pub struct Tap {
    /// The frame that marks it; none marks a helix found by its teeth (`NamedBy::Point`).
    pub frame: String,
    pub at: V3,
    /// Unit, out of the hole.
    pub out: V3,
    pub thread: String,
    pub by: NamedBy,
}

/// Who named a tapped hole's thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedBy {
    /// Its catalog record, for a frame the catalog marks `tap`.
    Record,
    /// The model: its body's `(attr threads "FRAMES=SPEC")`.
    Model,
    /// The caller: `--thread FRAMES=SPEC`.
    Caller,
    /// The caller, at a point of a helix no frame marks: `--thread X,Y,Z=SPEC`. As for a plain
    /// bore named so, the drawing says how far it runs.
    Point,
}

/// The frames a pattern names: a frame's name, `*` standing for any run of it (`bk-*`).
pub fn named_frames<'a>(frames: &'a [Frame], pattern: &str) -> Vec<&'a Frame> {
    frames.iter().filter(|f| ink_lang::threads::glob_match(pattern, &f.name)).collect()
}

/// `FRAMES=SPEC` as `--thread` and `(attr threads ...)` take it: the frames' pattern and the
/// thread's designation, lettered as a drawing letters it.
pub fn frames_thread(entry: &str) -> Result<(String, String), String> {
    match entry.split_once('=').map(|(f, t)| (f.trim(), t.trim())) {
        Some((frames, thread)) if !frames.is_empty() && !thread.is_empty() => Ok((frames.to_string(), times(thread))),
        _ => Err(format!("'{entry}' is not FRAMES=SPEC (bk-*=M6x1-6H): the frames at the tapped holes' mouths and their thread")),
    }
}

impl Part {
    /// Its body's volume, mass and density, measured on first asking.
    ///
    /// Computed outside `OnceLock::get_or_init` (and without spinning) so a rayon worker measuring
    /// this body can never steal another caller's `measures()` task for the same body and
    /// self-deadlock on the pool.
    pub fn measures(&self) -> &Measures {
        if let Some(m) = self.measure.done.get() {
            return m;
        }
        let m = self.measure.measured();
        self.measure.done.get_or_init(|| m)
    }

    /// Whether a section hatches this part's cut face: as the model says where it does; in an
    /// assembly, every part but standard fasteners, pins, keys and shafts; a lone part always.
    pub fn hatch_in_section(&self, assembly: bool) -> bool {
        match self.hatch_override {
            Some(b) => b,
            None => !assembly || !self.is_standard_unhatched,
        }
    }
}

#[derive(Clone)]
pub(crate) struct BendMark {
    pub line: Arc<Tape>,
    pub region: Arc<Tape>,
    /// Signed angle from the displayed flat and inside radius, if known.
    pub forming: Option<(f64, f64)>,
}

pub use ink_lang::brake::Report as Brake;

/// Exact inputs of one sheet: the working model, optional part records and
/// files read when loading a different configuration to weigh a part.
#[derive(Clone)]
pub(crate) struct Sources {
    pub doc: u128,
    pub records: BTreeMap<PathBuf, Option<String>>,
}

#[derive(Clone)]
pub struct Model {
    pub(crate) sources: Sources,
    pub name: String,
    /// Canonical target name resolved from `--target`, or `None` for the file's default target.
    pub target: Option<String>,
    pub ctx: Ctx,
    pub parts: Vec<Part>,
    /// Placed bend centre lines and their clipping regions on a single flat pattern.
    pub(crate) bends: Vec<BendMark>,
    /// The brake plan when every bend has a forming row.
    pub(crate) brake: Option<Brake>,
    pub lo: V3,
    pub hi: V3,
    /// How much smaller than its box the model may be along each axis: 0 where both faces
    /// were found on the solid, else what the search left unsettled (`query::Tight`).
    pub loose: V3,
}

impl Model {
    pub fn size(&self) -> V3 {
        std::array::from_fn(|k| add_dir(self.hi[k], -self.lo[k], true))
    }

    pub fn extent(&self) -> f64 {
        query::max_extent(self.lo, self.hi)
    }

    pub fn is_assembly(&self) -> bool {
        self.parts.len() > 1
    }

    pub(crate) fn reference_only(&self) -> bool {
        self.parts.iter().all(|p| p.kind == PartKind::Reference)
    }

    pub fn volume(&self) -> f64 {
        self.parts.iter().map(|p| p.measures().volume).sum()
    }

    pub fn volume_bounds(&self) -> (f64, f64) {
        let sum = self.parts.iter().fold(I::point(0.0), |sum, p| {
            let (lo, hi) = p.measures().volume_bounds;
            add_o(sum, I::new(lo, hi))
        });
        (sum.lo, sum.hi)
    }

    pub fn mass_bounds(&self) -> Option<(f64, f64)> {
        let sum = self.parts.iter().try_fold(I::point(0.0), |sum, p| {
            let (lo, hi) = p.measures().mass_bounds?;
            Some(add_o(sum, I::new(lo, hi)))
        })?;
        Some((sum.lo, sum.hi))
    }

    /// The whole model's mass, where every part has one.
    pub fn mass(&self) -> Option<f64> {
        self.parts.iter().map(|p| p.measures().mass).sum()
    }

    /// Every body measured, all at once (each once, however many instances it has). What
    /// asks a part's measures first measures it alone; a drawing calls this beside its tracing.
    pub fn measure(&self) {
        self.measure_matching(|_| true);
    }

    /// Measure only unique bodies matching `keep` (used by multi-sheet packages so the assembly
    /// sheet measures COTS parts while fabricated part sheets measure their own shared bodies).
    pub(crate) fn measure_matching(&self, keep: impl Fn(&Part) -> bool) {
        let mut bodies: Vec<&Part> = Vec::new();
        for p in &self.parts {
            if keep(p) && !bodies.iter().any(|b| Arc::ptr_eq(&b.measure, &p.measure)) {
                bodies.push(p);
            }
        }
        bodies.par_iter().for_each(|p| _ = p.measures());
    }

    /// Load a file on a thread with ink's stack (a load recurses deeply).
    pub fn load_file(path: &Path, target: Option<&str>) -> Result<Model, String> {
        Self::load_file_at(path, target, &[])
    }

    /// [`Model::load_file`] with its params given values (`--param name=v`).
    pub fn load_file_at(path: &Path, target: Option<&str>, params: &[(String, ink_lang::Given)]) -> Result<Model, String> {
        Self::load_with_rules(path, target, params, ink_lang::brake::Rules::default())
    }

    pub fn load_with_rules(path: &Path, target: Option<&str>, params: &[(String, ink_lang::Given)], rules: ink_lang::brake::Rules) -> Result<Model, String> {
        Self::load_for_drawing(path, target, params, rules, false)
    }

    /// Record construction only when the sheet asks to simplify real helical threads.
    pub fn load_for_drawing(
        path: &Path,
        target: Option<&str>,
        params: &[(String, ink_lang::Given)],
        rules: ink_lang::brake::Rules,
        simplify_threads: bool,
    ) -> Result<Model, String> {
        let (path, target, params) = (path.to_path_buf(), target.map(str::to_string), params.to_vec());
        on_loader(move || {
            let load = if simplify_threads { ModelView::load_with_construction } else { ModelView::load_in };
            let mut view = load(ink_catalog::registry(), &path, &params, 0.0).map_err(|e| said(&e))?;
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();
            from_view_ref(&mut view, name, target.as_deref(), &ink_lang::import_dirs_for(&path), &rules)
        })
    }

    /// Load a model file once and extract its root/target assembly plus every fabricated part
    /// (and paired sheet-metal flat pattern) in assembly BOM order.
    pub(crate) fn load_package_models(
        path: &Path,
        target: Option<&str>,
        params: &[(String, ink_lang::Given)],
        rules: ink_lang::brake::Rules,
        simplify_threads: bool,
    ) -> Result<LoadedPackage, String> {
        let (path, target, params) = (path.to_path_buf(), target.map(str::to_string), params.to_vec());
        on_loader(move || {
            let timing = std::env::var_os("INK_DRAW_TIMING").is_some();
            let t0 = std::time::Instant::now();
            let load = if simplify_threads { ModelView::load_with_construction } else { ModelView::load_in };
            let mut view = load(ink_catalog::registry(), &path, &params, 0.0).map_err(|e| said(&e))?;
            let t_load = t0.elapsed();
            let dirs = ink_lang::import_dirs_for(&path);
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();
            let mut tight_cache = TightCache::default();
            let root = from_view_ref_cached(&mut view, name.clone(), target.as_deref(), &dirs, &rules, Some(&mut tight_cache))?;
            let t_root = t0.elapsed();
            if timing {
                eprintln!("  load_pkg: ModelView::load_in {t_load:.2?}, root ({} parts) {:.2?}", root.parts.len(), t_root - t_load);
            }

            if !root.is_assembly() {
                let p = &root.parts[0];
                let needs_dxf = p.kind != PartKind::Reference && is_flat_cut_candidate(&root, p, &view.doc);
                return Ok(LoadedPackage { root, parts: Vec::new(), single_needs_cut_profile: needs_dxf });
            }

            let rows = crate::drawing::bom_structure(&root);
            struct StagedPkgPart {
                bom_item: usize,
                qty: usize,
                name: String,
                target: String,
                process: Option<String>,
                material: Option<String>,
                is_flat_pattern: bool,
                force_cut_profile: bool,
                check_cut_profile_for_part: Option<usize>,
                /// An authored flat's record is of what its own sheet is made of (`made_as_folded`),
                /// `material` where that states none.
                own_material: bool,
                staged: StagedModel,
            }
            let mut staged_parts = Vec::new();
            let mut derived_flats = Vec::new();
            let mut seen_targets: Vec<String> = Vec::new();
            for row in &rows {
                let p = &root.parts[row.parts[0]];
                if p.kind != PartKind::Fabricated {
                    continue;
                }
                let t_part = std::time::Instant::now();
                let body = p.body_target.as_ref().unwrap_or(&p.label);
                let mut part_target = if p.other_hand { &p.label } else { body };
                let mut staged_part = prepare_model(&mut view, name.clone(), Some(part_target), &dirs, &rules)?;
                // A generated body's name is its first placement, possibly the opposite hand.
                // Keep the local view unless it draws the wrong part. Unfold the definition either way.
                if part_target != &p.label && staged_part.pending.iter().any(|it| it.other_hand) {
                    part_target = &p.label;
                    staged_part = prepare_model(&mut view, name.clone(), Some(part_target), &dirs, &rules)?;
                }
                if seen_targets.contains(part_target) {
                    continue;
                }
                seen_targets.push(part_target.clone());

                let prepared = t_part.elapsed();
                // An authored flat takes precedence. Never give a reflected part its opposite hand's blank.
                let flat = if p.other_hand {
                    None
                } else if let Some(target) = find_flat_companion(&view.doc, body) {
                    let staged = prepare_model(&mut view, name.clone(), Some(&target), &dirs, &rules)?;
                    Some((target, staged, false))
                } else {
                    native_flat(&mut view, &name, body, part_target, &dirs, &rules)?.map(|staged| (format!("{part_target}-flat"), staged, true))
                };

                if timing {
                    eprintln!("  stage {part_target}: part {prepared:.3?}, flat {:.3?}", t_part.elapsed() - prepared);
                }
                staged_parts.push(StagedPkgPart {
                    bom_item: row.item,
                    qty: row.qty,
                    name: row.name.clone(),
                    target: part_target.clone(),
                    process: p.process.clone(),
                    material: p.material.clone(),
                    is_flat_pattern: false,
                    force_cut_profile: false,
                    check_cut_profile_for_part: flat.is_none().then_some(row.parts[0]),
                    own_material: false,
                    staged: staged_part,
                });

                if let Some((flat_name, staged_flat, derived)) = flat
                    && !seen_targets.contains(&flat_name)
                {
                    seen_targets.push(flat_name.clone());
                    let sheets = if derived { &mut derived_flats } else { &mut staged_parts };
                    let display = flat_name.rsplit('.').next().unwrap_or(&flat_name).to_string();
                    sheets.push(StagedPkgPart {
                        bom_item: row.item,
                        qty: row.qty,
                        name: display,
                        target: flat_name,
                        process: p.process.clone().or_else(|| Some("sheet-metal".to_string())),
                        material: p.material.clone(),
                        is_flat_pattern: true,
                        force_cut_profile: true,
                        check_cut_profile_for_part: None,
                        own_material: !derived,
                        staged: staged_flat,
                    });
                }
            }

            // Keep existing sheet numbers and filenames stable.
            staged_parts.extend(derived_flats);

            // Tighten every staged fabricated part's bounding box in one parallel batch across all cores,
            // reusing translated/identical boxes already solved for the assembly root.
            let flat_pending: Vec<&Pending> = staged_parts.iter().flat_map(|sp| sp.staged.pending.iter()).collect();
            let t_batch = std::time::Instant::now();
            let all_tight = tighten_batch(&flat_pending, &mut tight_cache);

            if timing {
                eprintln!("  staged tight boxes: {:.3?}", t_batch.elapsed());
            }
            let mut cursor = 0usize;
            let mut parts = Vec::with_capacity(staged_parts.len());
            for sp in staged_parts {
                let n = sp.staged.pending.len();
                let tight = &all_tight[cursor..cursor + n];
                cursor += n;
                let model = finish_model(sp.staged, tight, &root.parts)?;
                let needs_cut_profile = sp.force_cut_profile || sp.check_cut_profile_for_part.is_some_and(|idx| is_flat_cut_candidate(&model, &root.parts[idx], &view.doc));
                let material = match model.parts.as_slice() {
                    [flat] if sp.own_material => flat.material.clone().or(sp.material),
                    _ => sp.material,
                };
                parts.push(LoadedPackagePart {
                    bom_item: sp.bom_item,
                    qty: sp.qty,
                    name: sp.name,
                    target: sp.target,
                    process: sp.process,
                    material,
                    is_flat_pattern: sp.is_flat_pattern,
                    needs_cut_profile,
                    model,
                });
            }
            Ok(LoadedPackage { root, parts, single_needs_cut_profile: false })
        })
    }

    /// A model written in a unit test, its imports found from the crate's folder.
    #[cfg(test)]
    pub(crate) fn of(src: &str) -> Model {
        Model::load_str(src, "test", Path::new(env!("CARGO_MANIFEST_DIR")), None).unwrap()
    }

    /// Load source text, its imports found from `base`.
    pub fn load_str(src: &str, name: &str, base: &Path, target: Option<&str>) -> Result<Model, String> {
        let (src, name, base, target) = (src.to_string(), name.to_string(), base.to_path_buf(), target.map(str::to_string));
        on_loader(move || {
            let doc = ink_lang::Doc::load_str_in(ink_catalog::registry(), &src, &name, &base, &[]).map_err(|e| said(&e))?;
            let mut view = doc.pose(&[], 0.0)?.view(doc);
            from_view_ref(&mut view, name, target.as_deref(), &ink_lang::import_dirs_for(&base), &ink_lang::brake::Rules::default())
        })
    }
}

/// Models loaded once for a multi-sheet drawing package.
pub(crate) struct LoadedPackage {
    pub root: Model,
    pub parts: Vec<LoadedPackagePart>,
    pub single_needs_cut_profile: bool,
}

pub(crate) struct LoadedPackagePart {
    pub bom_item: usize,
    pub qty: usize,
    pub name: String,
    pub target: String,
    pub process: Option<String>,
    pub material: Option<String>,
    pub is_flat_pattern: bool,
    pub needs_cut_profile: bool,
    pub model: Model,
}

fn find_flat_companion(doc: &lang::Doc, body_name: &str) -> Option<String> {
    let candidates = [format!("{body_name}-flat"), format!("{body_name}_flat")];
    for cand in candidates {
        if let Some(b) = doc.body(&cand)
            && b.of.is_none()
            && !b.folded
            && (!reference(doc, &b.attrs) || is_sheet_blank(doc, b))
        {
            return Some(cand);
        }
    }
    None
}

/// What a blank is made of, as its folded body says: its material, density (a published mass's
/// too) and tolerance, which `native_flat` keeps as well.
const MADE_OF: [&str; 3] = ["material", "density", "tolerance"];

fn flat_owner<'a>(doc: &'a lang::Doc, named: &str) -> Option<&'a lang::Body> {
    let stem = named.strip_suffix("-flat").or_else(|| named.strip_suffix("_flat"))?;
    if doc.body(named)?.folded {
        return None;
    }
    doc.body(stem).filter(|b| b.of.is_none())
}

/// A cut after folding or a re-export through `shape-of` can lose the native fold.
/// Require evidence of sheet metal before treating a reference as a cut file.
fn is_sheet_blank(doc: &lang::Doc, flat: &lang::Body) -> bool {
    let Some(part) = flat_owner(doc, &flat.name) else { return false };
    let sheet = stated_process(&part.attrs).and_then(lang::fabrication::Process::read) == Some(lang::fabrication::Process::Sheet);
    !reference(doc, &part.attrs) && (part.folded || !flat.flat_bends.is_empty() || sheet)
}

/// An authored flat (`NAME-flat` or `NAME_flat`, beside the folded `NAME` it is the blank of,
/// as `find_flat_companion` pairs them) is made of what its folded body is, of each of that it
/// does not state itself: its sheet's title block, mass and parts-list row are the folded part's.
/// Its own density or mass is its weight, with the folded material's name; its own material is
/// its weight too, unless the folded body's is the same.
fn made_as_folded(doc: &lang::Doc, it: &mut Item) {
    let named = it.instance.as_ref().map_or(it.label.as_str(), |(name, _)| name.as_str());
    let Some(folded) = flat_owner(doc, named).filter(|b| b.folded) else { return };
    let get = |attrs: &[(String, Value)], key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let same = |a: &Value, b: &Value| match (a, b) {
        (Value::Str(a), Value::Str(b)) => a == b,
        (Value::Data(a), Value::Data(b)) => a.value() == b.value(),
        _ => false,
    };
    let weighs = match get(&it.attrs, "material") {
        Some(own) => get(&folded.attrs, "material").is_none_or(|folded| !same(&own, &folded)),
        None => false,
    } || get(&it.attrs, "mass").is_some();
    let mut attrs = (*it.attrs).clone();
    for key in MADE_OF {
        if get(&attrs, key).is_none()
            && !(key == "density" && weighs)
            && let Some(v) = get(&folded.attrs, key)
        {
            attrs.push((key.to_string(), v));
        }
    }
    it.attrs = Arc::new(attrs);
}

/// A named native fold already retains the cut blank, including reliefs and holes.
/// Extrude that field exactly as std's sheet-flat does, never the folded silhouette.
fn native_flat(view: &mut ModelView, name: &str, target: &str, placement: &str, dirs: &[std::path::PathBuf], rules: &lang::brake::Rules) -> Result<Option<StagedModel>, String> {
    use graph::{BinOp, UnOp, Var};
    let Some(body) = view.doc.body(target) else { return Ok(None) };
    let Some(sheet) = body.folded_sheet(&view.doc.g, &view.ctx).filter(|s| s.bend_count > 0) else { return Ok(None) };
    let Some(plan) = lang::brake::plan(&view.doc.g, &view.ctx, body, rules).filter(|p| p.bends.len() == sheet.bend_count) else {
        return Err(format!("{target}: cannot determine the blank's bend geometry"));
    };
    // Folded frames, threads and other spatial attributes do not locate features on the flat.
    let attrs = Arc::new(body.attrs.iter().filter(|(k, _)| MADE_OF.contains(&k.as_str())).cloned().collect());
    let g = &mut view.doc.g;
    let z = g.var(Var::Z);
    let half = g.constant(sheet.thickness_mm * 0.5);
    let dz = g.sub(z, half);
    let abs = g.un(UnOp::Abs, dz);
    let slab = g.sub(abs, half);
    let shape = g.bin(BinOp::Emax, sheet.flat_outline, slab);
    let bends = plan.bends.iter().map(|b| native_mark(g, sheet.flat_outline, b)).collect();
    let label = format!("{placement}-flat");
    let item = Item { label: label.clone(), shape, attrs, instance: None, links: Vec::new() };
    let mut records = RecordFiles::default();
    let pending = vec![part(view, &item, dirs, &mut Default::default(), &mut records)?];
    let sources = records.into_sources(&view.doc)?;
    Ok(Some(StagedModel { sources, name: name.into(), target: Some(label), ctx: view.ctx.clone(), pending, bends, brake: Some(plan) }))
}

/// Directed brake endpoints bound the mark along the bend. Clip it to actual stock so
/// an interrupted bend cannot draw across a window or outside a tab.
fn native_mark(g: &mut graph::Graph, outline: graph::NodeId, bend: &lang::brake::Bend) -> BendMark {
    use crate::geom::{len, perp, sub, unit};
    let delta = sub(bend.to, bend.from);
    let axis = unit(delta);
    let mut project = |[u, v]: [f64; 2]| {
        let mut term = |var, origin, scale| {
            let x = g.var(var);
            let o = g.constant(origin);
            let d = g.sub(x, o);
            let s = g.constant(scale);
            g.mul(d, s)
        };
        let x = term(graph::Var::X, bend.from[0], u);
        let y = term(graph::Var::Y, bend.from[1], v);
        g.add(x, y)
    };
    let line = project(perp(axis));
    let along = project(axis);
    let length = g.constant(len(delta));
    let start = g.neg(along);
    let end = g.sub(along, length);
    let span = g.max(start, end);
    let region = g.max(span, outline);
    let angle = if bend.direction == "UP" { bend.angle_deg } else { -bend.angle_deg };
    BendMark { line: Arc::new(Tape::new(g, line)), region: Arc::new(Tape::new(g, region)), forming: Some((angle, bend.inside_radius_mm)) }
}

fn is_flat_cut_candidate(part_model: &Model, part: &Part, doc: &lang::Doc) -> bool {
    let body = part.body_target.as_deref().and_then(|bn| doc.body(bn));
    if body.is_some_and(|b| !b.flat_bends.is_empty() || !b.marks.is_empty()) {
        return true;
    }
    let sheet_proc = part.process.as_deref().is_some_and(|p| matches!(p.trim().to_ascii_lowercase().as_str(), "sheet-metal" | "laser-cut" | "waterjet"));
    if !sheet_proc {
        return false;
    }
    let z_span = part_model.size()[2];
    match part.thickness {
        Some(th) if th > 0.0 => (z_span - th).abs() <= 0.25_f64.max(0.05 * th),
        _ => z_span <= 12.0 && body.is_none_or(|b| !b.folded),
    }
}

fn on_loader<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new().stack_size(256 << 20).spawn(f).expect("a loader thread").join().unwrap_or_else(|p| std::panic::resume_unwind(p))
}

/// Resolve `--target` to a canonical `Doc::items` target name, matching `ink step export --target`.
///
/// Resolution order:
/// 1. Exact body, assembly, or field def name (`name`, `alias.name`).
/// 2. Explicit slash-separated instance path (`asm/inst/...`) when the leading segment is an
///    assembly, or unambiguously prefixed by a top-level assembly (`root/sub/inst`) when `sub`
///    is one of its instances.
/// 3. Unambiguous bare match against direct imported bodies/assemblies (`alias.NAME`) and
///    top-level instances of the default/top assembly (`root/NAME`).
fn resolve_target(doc: &ink_lang::Doc, asked: &str) -> Result<String, String> {
    if doc.body(asked).is_some() || doc.assembly(asked).is_some() || doc.def(asked).is_some() {
        return Ok(asked.to_string());
    }
    let top_asms: Vec<&str> = if doc.assembly("root").is_some() { vec!["root"] } else { doc.top_assemblies() };
    if let Some((first, _)) = asked.split_once('/') {
        if doc.assembly(first).is_some() {
            return Ok(asked.to_string());
        }
        let prefixed: Vec<String> =
            top_asms.iter().filter(|&&an| doc.assembly(an).is_some_and(|a| a.instances.iter().any(|i| i.name == first))).map(|&an| format!("{an}/{asked}")).collect();
        return match prefixed.len() {
            1 => Ok(prefixed.into_iter().next().unwrap()),
            0 => Ok(asked.to_string()),
            _ => Err(format!("target '{asked}' is ambiguous: {}; name one", prefixed.join(", "))),
        };
    }

    let mut found: Vec<String> = Vec::new();
    let mut own_known: Vec<String> = Vec::new();
    let mut inst_known: Vec<String> = Vec::new();
    let mut imp_known: Vec<String> = Vec::new();

    // Own and directly imported bodies/assemblies (skip synthetic instantiated copies `of.is_some()`).
    let mut named: Vec<&str> =
        doc.bodies.iter().filter(|b| b.of.is_none()).map(|b| b.name.as_str()).chain(doc.assemblies.iter().filter(|a| a.of.is_none()).map(|a| a.name.as_str())).collect();
    named.sort_unstable();
    named.dedup();
    for &full in &named {
        match full.split_once('.') {
            Some((_, rest)) if !rest.contains('.') => {
                if rest == asked {
                    found.push(full.to_string());
                }
                imp_known.push(full.to_string());
            }
            None => own_known.push(full.to_string()),
            _ => {}
        }
    }

    for &an in &top_asms {
        if let Some(a) = doc.assembly(an) {
            for inst in &a.instances {
                let path = format!("{an}/{}", inst.name);
                if inst.name == asked {
                    found.push(path.clone());
                }
                inst_known.push(path);
            }
        }
    }

    found.sort();
    found.dedup();
    inst_known.sort();
    inst_known.dedup();
    let mut known: Vec<String> = own_known;
    known.extend(inst_known);
    known.extend(imp_known);

    match found.len() {
        1 => Ok(found.remove(0)),
        0 => {
            let shown: Vec<&str> = known.iter().take(48).map(String::as_str).collect();
            Err(format!(
                "target '{asked}' not found: no body, assembly or instance has that name. Targets: {}{}",
                shown.join(", "),
                if known.len() > shown.len() { ", ..." } else { "" }
            ))
        }
        _ => Err(format!("target '{asked}' is ambiguous: {}; name one", found.join(", "))),
    }
}

struct StagedModel {
    sources: Sources,
    name: String,
    target: Option<String>,
    ctx: Ctx,
    pending: Vec<Pending>,
    bends: Vec<BendMark>,
    brake: Option<Brake>,
}

/// Extract a model's parts, bend marks, and brake plan from `view` before running `tight_box`.
fn prepare_model(view: &mut ModelView, name: String, target: Option<&str>, dirs: &[std::path::PathBuf], rules: &ink_lang::brake::Rules) -> Result<StagedModel, String> {
    let resolved_target = match target {
        Some(t) => Some(resolve_target(&view.doc, t)?),
        None => None,
    };
    let items = match resolved_target.as_deref() {
        Some(t) => view.doc.items(t)?,
        None => ink_lang::interfere::default_items(view).map_err(|e| said(&e))?,
    };
    let mut items = view.all_available(items, |_| vec![]).map_err(|e| said(&e))?;
    if items.is_empty() {
        return Err(format!("{name}: nothing to draw"));
    }
    if let [it] = items.as_mut_slice() {
        made_as_folded(&view.doc, it);
    }
    // Search the placed fields' bounds in parallel. The view keys its answers by
    // the inputs each field reads, so a later solve can still invalidate a box.
    if items.len() > 1 {
        let fields: Vec<_> = items.iter().map(|it| view.doc.placed_field(it)).collect();
        view.bounds_all(&fields);
    }
    // What a part is needs the view (it solves on demand, so one part at a time); what it
    // measures needs only its tape and the view's numbers, so the parts are measured together.
    let mut pending = Vec::with_capacity(items.len());
    let mut proven = Default::default();
    let mut records = RecordFiles::default();
    for it in &items {
        pending.push(part(view, it, dirs, &mut proven, &mut records)?);
    }
    let mut bends = Vec::new();
    let mut brake = None;
    if let [it] = items.as_slice() {
        let named = it.instance.as_ref().map_or(it.label.as_str(), |(name, _)| name.as_str());
        if let Some(body) = view.doc.body(named) {
            // Only a blank selected on its own supplies the cut. A drawing of
            // all unplaced bodies still counts just the finished part.
            if it.links.is_empty() && pending[0].kind == PartKind::Reference && is_sheet_blank(&view.doc, body) {
                pending[0].kind = PartKind::Fabricated;
            }
            let marks: Vec<_> = body.marks.iter().filter(|(n, _, _)| n.eq_ignore_ascii_case("bend")).cloned().collect();
            let folds = body.flat_bends.clone();
            let face = it.instance.as_ref().and_then(|(_, xf)| view.numbers(xf)).map(|at| at.r[2]);
            if !folds.is_empty() {
                let nodes: Vec<_> = folds.iter().flat_map(|b| [b.angle_deg, b.inside_radius]).collect();
                view.want(&nodes).map_err(|e| said(&e))?;
            }
            for (i, (_, line, region)) in marks.iter().enumerate() {
                let line = view.doc.place(*line, it);
                let region = view.doc.place(*region, it);
                let forming = if folds.len() == marks.len()
                    && let Some([x, y, z]) = face
                    && x.hypot(y) < 1e-12
                {
                    let b = folds[i];
                    let num = |n| view.doc.scalar(n, &view.ctx);
                    let (angle, radius) = (z.signum() * num(b.angle_deg), num(b.inside_radius));
                    if [b.angle_deg, b.inside_radius].iter().any(|&n| view.doc.g.depends_on_spatial(n)) || !angle.is_finite() || angle == 0.0 || !radius.is_finite() || radius < 0.0
                    {
                        return Err("A bend needs a fixed angle and inside radius to draw its forming table.".into());
                    }
                    Some((angle, radius))
                } else {
                    None
                };
                bends.push(BendMark { line: Arc::new(Tape::new(&view.doc.g, line)), region: Arc::new(Tape::new(&view.doc.g, region)), forming });
            }
            if !bends.is_empty() && bends.iter().all(|b| b.forming.is_some()) {
                brake = view.doc.body(named).and_then(|b| ink_lang::brake::plan(&view.doc.g, &view.ctx, b, rules));
            }
        }
    }
    let sources = records.into_sources(&view.doc)?;
    Ok(StagedModel { sources, name, target: resolved_target, ctx: view.ctx.clone(), pending, bends, brake })
}

fn finish_model(mut staged: StagedModel, tight: &[query::Tight], shared_prior: &[Part]) -> Result<Model, String> {
    for (p, t) in staged.pending.iter_mut().zip(tight) {
        if (0..3).any(|k| t.lo[k] >= t.hi[k]) {
            return Err(format!("{}: its shape is empty", p.label));
        }
        (p.lo, p.hi) = (t.lo, t.hi);
    }
    // Placement changes the bounds, but instances of the same body share volume and mass
    // (including between the assembly sheet and its individual part sheets in a package).
    let mut parts = Vec::with_capacity(staged.pending.len());
    for p in staged.pending {
        parts.push(p.part(&parts, shared_prior));
    }
    let (lo, hi) = parts.iter().fold(ink_core::v3::EMPTY_BOX, |b, p| ink_core::v3::box_union(b, (p.lo, p.hi)));
    let loose = assembly_slack(tight, lo, hi);
    Ok(Model { sources: staged.sources, name: staged.name, target: staged.target, ctx: staged.ctx, parts, lo, hi, bends: staged.bends, brake: staged.brake, loose })
}

type TightKey = (graph::NodeId, [[u64; 3]; 3]);
type TightCache = HashMap<TightKey, (V3, query::Tight)>;

fn tight_key(p: &Pending) -> Option<(TightKey, V3)> {
    let rigid = p.placement?;
    let r = rigid.r.map(|row| row.map(|x| (x + 0.0).to_bits()));
    Some(((p.shape_id, r), rigid.t))
}

fn shift_tight(base: &query::Tight, from_t: V3, to_t: V3) -> query::Tight {
    if from_t == to_t {
        return *base;
    }
    let delta: V3 = std::array::from_fn(|k| to_t[k] - from_t[k]);
    query::Tight { lo: std::array::from_fn(|k| add_dir(base.lo[k], delta[k], false)), hi: std::array::from_fn(|k| add_dir(base.hi[k], delta[k], true)), slack: base.slack }
}

/// Tighten a batch of `Pending` parts in parallel, computing `query::tight_box` only once per
/// distinct `(shape, rotation)` and shifting by the exact translation for translated copies.
fn tighten_batch(pending: &[&Pending], cache: &mut TightCache) -> Vec<query::Tight> {
    let mut to_solve: Vec<usize> = Vec::new();
    let mut seen_in_batch: HashMap<TightKey, usize> = HashMap::new();
    let mut plan: Vec<Result<(V3, query::Tight), usize>> = Vec::with_capacity(pending.len());
    for (idx, p) in pending.iter().enumerate() {
        if let Some((key, t)) = tight_key(p) {
            if let Some(&(base_t, base)) = cache.get(&key) {
                plan.push(Ok((base_t, shift_tight(&base, base_t, t))));
                continue;
            }
            if let Some(&slot) = seen_in_batch.get(&key) {
                plan.push(Err(slot));
                continue;
            }
            let slot = to_solve.len();
            seen_in_batch.insert(key, slot);
            to_solve.push(idx);
            plan.push(Err(slot));
        } else {
            let slot = to_solve.len();
            to_solve.push(idx);
            plan.push(Err(slot));
        }
    }
    if std::env::var_os("INK_DRAW_TIMING").is_some() {
        eprintln!("  tight boxes: {} solves for {} instances", to_solve.len(), pending.len());
    }
    let solved: Vec<query::Tight> = to_solve
        .par_iter()
        .map(|&idx| {
            let p = pending[idx];
            query::tight_box(&p.tape, &p.ctx, p.lo, p.hi, &[0, 1, 2], 1e-9 * query::max_extent(p.lo, p.hi).max(1.0))
        })
        .collect();
    for (&idx, &tight) in to_solve.iter().zip(&solved) {
        if let Some((key, t)) = tight_key(pending[idx]) {
            cache.insert(key, (t, tight));
        }
    }
    plan.into_iter()
        .enumerate()
        .map(|(idx, entry)| match entry {
            Ok((_, tight)) => tight,
            Err(slot) => {
                let src_idx = to_solve[slot];
                if src_idx == idx {
                    solved[slot]
                } else {
                    let from_t = pending[src_idx].placement.unwrap().t;
                    let to_t = pending[idx].placement.unwrap().t;
                    shift_tight(&solved[slot], from_t, to_t)
                }
            }
        })
        .collect()
}

// An interior copy with a solid centre can keep its enclosing box when an earlier
// instance supplies its measurements. Keep translated groups together so the
// same placement supplies their shared solve. Packages also share across sheets
// and always use the full batch. A wider ray bracket can change a curve fit.
fn assembly_bounds(parts: &[&Pending]) -> Vec<query::Tight> {
    let mut copies = HashMap::new();
    for p in parts {
        if let Some((key, _)) = tight_key(p) {
            *copies.entry(key).or_insert(0) += 1;
        }
    }
    let (later, first): (Vec<_>, Vec<_>) = (0..parts.len()).partition(|&i| {
        let p = parts[i];
        let mid = std::array::from_fn(|a| 0.5 * (p.lo[a] + p.hi[a]));
        tight_key(p).is_some_and(|(key, _)| copies[&key] == 1)
            && p.share_measure
            && parts[..i].iter().any(|q| p.measure_key() == q.measure_key())
            && ink_core::sign::inside(eval::eval_point(&p.tape, &p.ctx, mid))
    });
    let mut cache = TightCache::default();
    let mut solve = |indices: &[usize]| tighten_batch(&indices.iter().map(|&i| parts[i]).collect::<Vec<_>>(), &mut cache);
    let solved = solve(&first);
    if later.is_empty() {
        return solved;
    }
    // Only a witnessed face rules out a copy. An unwitnessed outer part can
    // leave the entire gap to the next part uncertain.
    let (lo, hi) = solved.iter().fold(ink_core::v3::EMPTY_BOX, |b, t| ink_core::v3::box_union(b, (t.lo, t.hi)));
    let slack = assembly_slack(&solved, lo, hi);
    let mut bounds: Vec<_> = parts.iter().map(|p| query::Tight { lo: p.lo, hi: p.hi, slack: [[f64::INFINITY; 2]; 3] }).collect();
    let edge: Vec<_> = later.into_iter().filter(|&i| can_reach_face(&bounds[i], lo, hi, slack)).collect();
    for (i, t) in first.into_iter().zip(solved).chain(edge.iter().copied().zip(solve(&edge))) {
        bounds[i] = t;
    }
    bounds
}

fn can_reach_face(p: &query::Tight, lo: V3, hi: V3, slack: V3) -> bool {
    (0..3).any(|a| p.lo[a] <= add_dir(lo[a], slack[a], true) || p.hi[a] >= add_dir(hi[a], -slack[a], false))
}

#[test]
fn a_copy_inside_an_unwitnessed_bound_can_shrink_the_gap() {
    let plate = query::Tight { lo: [0.0; 3], hi: [4.0; 3], slack: [[0.0; 2]; 3] };
    let ghost = query::Tight { lo: [498.0, 1.0, 1.0], hi: [502.0, 3.0, 3.0], slack: [[4.0; 2]; 3] };
    let hi = [502.0, 4.0, 4.0];
    let slack = assembly_slack(&[plate, ghost], plate.lo, hi);
    assert_eq!(slack, [498.0, 0.0, 0.0]);
    let copy = query::Tight { lo: [99.0, 1.0, 1.0], hi: [105.0, 3.0, 3.0], slack: [[f64::INFINITY; 2]; 3] };
    assert!(can_reach_face(&copy, plate.lo, hi, slack));
    let solved = query::Tight { lo: [100.0, 1.0, 1.0], hi: [104.0, 3.0, 3.0], slack: [[0.0; 2]; 3] };
    assert_eq!(assembly_slack(&[plate, ghost, solved], plate.lo, hi), [398.0, 0.0, 0.0]);
    assert!(!can_reach_face(&copy, plate.lo, hi, [0.0; 3]));
}

#[test]
fn an_outer_rotated_copy_sets_the_assembly_face() {
    let model = Model::of(
        r#"(import "std")
        (body bar (shape (box 10 4 2)))
        (assembly root (instance first bar)
          (instance last bar (at (rot-y 37) (rot-z 23) (move 40 0 0))))"#,
    );
    let expected = 40.0 + 23f64.to_radians().cos() * (5.0 * 37f64.to_radians().cos() + 37f64.to_radians().sin()) + 2.0 * 23f64.to_radians().sin();
    assert!((model.hi[0] - expected).abs() < 1e-6, "{:?}", model.hi);
}

/// `dirs`: where the model's imports were found, and so the files its bodies name (a catalog
/// part's is named from its catalog's root: `parts/bearing/6805-2RS.ink`).
fn from_view_ref(view: &mut ModelView, name: String, target: Option<&str>, dirs: &[std::path::PathBuf], rules: &ink_lang::brake::Rules) -> Result<Model, String> {
    from_view_ref_cached(view, name, target, dirs, rules, None)
}

fn from_view_ref_cached(
    view: &mut ModelView,
    name: String,
    target: Option<&str>,
    dirs: &[std::path::PathBuf],
    rules: &ink_lang::brake::Rules,
    cache: Option<&mut TightCache>,
) -> Result<Model, String> {
    let t0 = std::time::Instant::now();
    let staged = prepare_model(view, name, target, dirs, rules)?;
    let t_prep = t0.elapsed();
    let refs: Vec<&Pending> = staged.pending.iter().collect();
    let tight = match cache {
        Some(cache) => tighten_batch(&refs, cache),
        None => assembly_bounds(&refs),
    };
    if std::env::var_os("INK_DRAW_TIMING").is_some() {
        eprintln!("    from_view_ref ({} parts): prepare {t_prep:.2?}, tight_box {:.2?}", staged.pending.len(), t0.elapsed() - t_prep);
    }
    finish_model(staged, &tight, &[])
}

// Only a witnessed face can limit how far the assembly may shrink. A distant
// part with no solid point could disappear altogether, including the gap to it.
fn assembly_slack(parts: &[query::Tight], lo: V3, hi: V3) -> V3 {
    let add_up = |x, y| add_dir(x, y, true);
    std::array::from_fn(|k| {
        let width = add_up(hi[k], -lo[k]);
        let mut slack = [width; 2];
        for t in parts {
            let span = add_up(t.hi[k], -t.lo[k]);
            let [a, b] = t.slack[k];
            if a < span {
                slack[0] = slack[0].min(add_up(add_up(t.lo[k], -lo[k]), a));
            }
            if b < span {
                slack[1] = slack[1].min(add_up(add_up(hi[k], -t.hi[k]), b));
            }
        }
        add_up(slack[0], slack[1]).min(width)
    })
}

#[test]
fn an_unwitnessed_part_leaves_the_gap_uncertain() {
    let plate = query::Tight { lo: [0.0; 3], hi: [4.0; 3], slack: [[0.0; 2]; 3] };
    let ghost = query::Tight { lo: [498.0; 3], hi: [502.0; 3], slack: [[4.0; 2]; 3] };
    assert_eq!(assembly_slack(&[plate, ghost], plate.lo, ghost.hi), [498.0; 3]);
    assert_eq!(assembly_slack(&[ghost], ghost.lo, ghost.hi), [4.0; 3]);
}

/// A part found but not yet measured: the field it is, the box it fills, its density's field.
struct Pending {
    label: String,
    name: String,
    body_name: String,
    source: String,
    share_measure: bool,
    body_target: Option<String>,
    shape_id: graph::NodeId,
    placement: Option<ink_kernel::rigid::Rigid>,
    mirror: bool,
    other_hand: bool,
    material: Option<String>,
    process: Option<String>,
    thickness: Option<f64>,
    kind: PartKind,
    tape: Arc<Tape>,
    thread_display: Option<crate::thread_display::PartDisplay>,
    ctx: Ctx,
    lo: V3,
    hi: V3,
    rho: Option<Tape>,
    published: Option<f64>,
    density_bounds: Option<I>,
    tolerance: Option<f64>,
    hatch_override: Option<bool>,
    is_standard_unhatched: bool,
    rolling: Vec<u32>,
    frames: Vec<Frame>,
    taps: Vec<Tap>,
}

struct Record {
    sha256: String,
    value: Option<serde_json::Value>,
}

impl Record {
    fn read(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        Some(Self { sha256: format!("{:x}", Sha256::digest(&bytes)), value: serde_json::from_slice(&bytes).ok() })
    }
}

/// Read each candidate once across repeated instances. Remember absent candidates
/// too: a temporarily missing record can suppress a thread or select a fallback.
#[derive(Default)]
struct RecordFiles(BTreeMap<PathBuf, Option<Record>>);

impl RecordFiles {
    fn beside(&mut self, file: &str, dirs: &[PathBuf]) -> Option<&serde_json::Value> {
        let json = Path::new(file).with_extension("json");
        let mut paths = std::iter::once(json.clone()).chain(dirs.iter().map(|d| d.join(&json)));
        let found = paths.find(|path| self.0.entry(path.clone()).or_insert_with_key(|p| Record::read(p)).is_some())?;
        self.0[&found].as_ref()?.value.as_ref()
    }

    fn into_sources(self, doc: &lang::Doc) -> Result<Sources, String> {
        let mut records: BTreeMap<_, _> = self.0.into_iter().map(|(path, record)| (path, record.map(|r| r.sha256))).collect();
        // A published size can read another record even from the same family index.
        // Only the root text is reused verbatim. Verify each reread against the
        // loader's key before reporting its bytes, including any overlap with a callout.
        for (path, key) in doc.reads().beyond(doc.files_read().iter().take(1)) {
            let changed = || format!("{} changed while drawing. Try again.", path.display());
            let hash = if let Some(key) = key {
                let bytes = lang::read_file(&path).ok().filter(|b| lang::Doc::content_key(b) == key).ok_or_else(changed)?;
                Some(format!("{:x}", Sha256::digest(bytes)))
            } else {
                None
            };
            if records.get(&path).is_some_and(|previous| *previous != hash) {
                return Err(changed());
            }
            records.insert(path, hash);
        }
        Ok(Sources { doc: doc.sources(), records })
    }
}

fn part(view: &mut ModelView, it: &Item, dirs: &[PathBuf], proven: &mut HashMap<graph::NodeId, bool>, files: &mut RecordFiles) -> Result<Pending, String> {
    let f = view.doc.placed_field(it);
    let reach = view.reach(f);
    if reach.stopped || !reach.whole {
        return Err(format!("{}: its shape is not bounded: bound it before drawing", it.label));
    }
    let tape = view.clipped(f);
    // The kernel's box, tightened with the others' in `from_view`.
    let Some((lo, hi, _)) = view.bounds(f) else { return Err(format!("{}: its shape is empty", it.label)) };
    let who = view.doc.named(it);
    let attrs = view.doc.placed_attrs(it);
    let density = ink_lang::materials::mass_density(&mut view.doc, &who, &attrs, None).map_err(|e| said(&e))?;
    // A published mass makes its density a param found on demand: find it, or the part has no mass.
    let density = density.filter(|d| view.want(&[f, d.0]).is_ok());
    // Match ink mass: a density inferred from a stated weight is only an approximation.
    // Use the weight itself only for the body and configuration it describes.
    let published = density.as_ref().and_then(|d| view.doc.own_published_mass(&view.ctx, it, &it.attrs, d.0));
    let density_bounds = density.as_ref().and_then(|d| view.doc.provided_bounds(d.0, &view.ctx));
    let rho = density.as_ref().map(|d| Tape::new(&view.doc.g, d.0));
    // A family member's own record lives in the loaded document. Its virtual
    // part path need not have a JSON file beside it.
    let body = it.instance.as_ref().and_then(|(body, _)| view.doc.body(body));
    let file = body.map(|b| b.file.to_string());
    let loaded = body.and_then(|b| view.doc.body_record(b));
    let spec = it.attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == "spec" => Some(d.value()),
        _ => None,
    });
    let record = loaded.or_else(|| files.beside(file.as_deref()?, dirs));
    let records: Vec<&serde_json::Value> = spec.into_iter().chain(record).collect();
    let body_name = own_body_name(view, it);
    let catalog_material = || {
        records
            .iter()
            .find_map(|r| specific_component_material(r, &body_name))
            .or_else(|| record_material(&records))
            .or_else(|| records.iter().find_map(fallback_component_material))
    };
    let attr_material = it.attrs.iter().find(|(k, _)| k == "material").and_then(|(_, v)| match v {
        Value::Str(s) => Some(s.clone()),
        Value::Data(d) => material_from_json(d.value()).or_else(catalog_material).or(Some("custom".into())),
        _ => None,
    });
    let material = attr_material.or_else(catalog_material);
    let process = stated_process(&it.attrs).map(str::to_owned);
    let thickness = it.attrs.iter().find(|(k, _)| k == "thickness").and_then(|(_, v)| match v {
        Value::Field(f, _) => Some(view.doc.scalar(*f, &view.ctx)).filter(|t| t.is_finite() && *t > 0.0),
        _ => None,
    });
    let body_target = it.instance.as_ref().map(|(b, _)| b.clone());
    let hatch_override = it.attrs.iter().find(|(k, _)| k == "section-hatch").or_else(|| it.attrs.iter().find(|(k, _)| k == "hatch")).and_then(|(_, v)| match v {
        Value::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        },
        Value::Field(f, _) => view.doc.g.as_const(*f).map(|n| n != 0.0),
        _ => None,
    });
    let kind = records.iter().find_map(|r| r.get("kind")?.as_str()).map(|k| k.to_ascii_lowercase());
    let bearing = is_bearing(kind.as_deref(), file.as_deref(), &body_name);
    let is_standard_unhatched = standard_unhatched(kind.as_deref(), file.as_deref(), &body_name, bearing);
    // In one bearing body, its rolling elements are the constructions so tagged.
    let mut rolling: Vec<u32> = match bearing {
        true => tape.ssa.iter().filter_map(|i| if let Op::Tag(t) = i.op { ROLLING.contains(&view.doc.g.tag_names[t as usize].as_str()).then_some(t) } else { None }).collect(),
        false => Vec::new(),
    };
    rolling.sort_unstable();
    rolling.dedup();
    let frames = frames(view, it);
    let taps = taps(it, &frames, &records)?;
    // A reflected placement still reverses thread callouts, even when the
    // unthreaded solid has a plane of symmetry and shares a parts-list row.
    let mirror = it.instance.as_ref().is_some_and(|(_, xf)| mirror::inside_out(&view.doc.g, xf, &view.ctx));
    let other_hand = mirror && !mirror::own_mirror_image(&view.doc.g, it.shape, &view.ctx, proven);
    let placement = match &it.instance {
        Some((_, xf)) => view.numbers(xf),
        None => Some(ink_kernel::rigid::Rigid::IDENTITY),
    };
    let kind = part_kind(&view.doc, body, it, file.as_deref(), &records, process.as_deref());
    let (source, share_measure) = source(view, it);
    let thread_display = if view.doc.has_construction() { placement.and_then(|at| crate::thread_display::prepare(view, it.shape, f, at, &tape, lo, hi)) } else { None };
    Ok(Pending {
        label: it.label.clone(),
        name: if other_hand { format!("{} (mirror image)", part_name(view, it)) } else { part_name(view, it) },
        body_name,
        body_target,
        shape_id: it.shape,
        placement,
        mirror,
        other_hand,
        source: if other_hand { format!("{source}#mirror") } else { source },
        share_measure,
        material,
        process,
        thickness,
        kind,
        tape,
        thread_display,
        ctx: view.ctx.clone(),
        lo,
        hi,
        rho,
        published,
        density_bounds,
        tolerance: view.doc.tolerance(&it.attrs),
        hatch_override,
        is_standard_unhatched,
        rolling,
        frames,
        taps,
    })
}

/// Extract a concise primary material label from a catalog JSON `"material"` value or `(data ...)` attr.
fn material_from_json(v: &serde_json::Value) -> Option<String> {
    let keep_clause = |clause: &str| {
        let low = clause.to_ascii_lowercase();
        !(low.starts_with("finish:")
            || low.starts_with("coating:")
            || low.starts_with("plating:")
            || low.starts_with("compliance:")
            || low.contains("unspecified")
            || low.contains("unidentified")
            || low.contains("unknown")
            || low.contains("unpublished")
            || low.contains("not specified")
            || low.contains("not stated"))
    };
    let clean = |s: &str| -> Option<String> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        // Keep multi-component materials separated by `;` (e.g. `aluminium hubs; phosphor bronze bellows`),
        // dropping trailing finish/compliance/unspecified qualifiers.
        let mut kept: Vec<&str> = Vec::new();
        for (idx, part) in s.split(';').enumerate() {
            let mut part = part.trim();
            if idx == 0 {
                part = part.strip_prefix("wire:").or_else(|| part.strip_prefix("body:")).unwrap_or(part).trim();
                part = part.strip_suffix(", alloy unspecified").unwrap_or(part).trim();
                if !part.is_empty() {
                    kept.push(part);
                }
            } else if !part.is_empty() && keep_clause(part) {
                kept.push(part);
            }
        }
        (!kept.is_empty()).then(|| kept.join("; "))
    };
    match v {
        serde_json::Value::String(s) => clean(s),
        serde_json::Value::Object(map) => {
            const PREFERRED: [&str; 9] = ["name", "base", "body", "housing", "shell", "wire", "case", "material", "sheath"];
            for key in PREFERRED {
                if let Some(val) = map.get(key)
                    && let Some(s) = material_from_json(val)
                {
                    return Some(s);
                }
            }
            // Multi-material fans and switches name the component, not the whole item.
            [("frame", "Frame"), ("actuator", "Actuator"), ("lever", "Lever")].into_iter().find_map(|(key, label)| {
                let value = clean(map.get(key)?.as_str()?)?;
                Some(format!("{label}: {value}"))
            })
        }
        _ => None,
    }
}

fn record_material(records: &[&serde_json::Value]) -> Option<String> {
    records.iter().find_map(|r| ["material", "materials"].into_iter().find_map(|key| r.get(key).and_then(material_from_json)))
}

/// Catalog assemblies share a record across bodies. Match body-specific material fields
/// before falling back to a generic record-wide `material.body`, so a nut never inherits
/// its shaft's steel grade when both share one JSON record.
fn specific_component_material(record: &serde_json::Value, body: &str) -> Option<String> {
    let mechanical = &record["mechanical"];
    let (mech_val, keys): (&serde_json::Value, &[&str]) = match body {
        "screw" | "shaft" => (&mechanical["shaft-material"], &["shaft", "screw"]),
        "nut" => (&mechanical["nut-material"], &["nut"]),
        _ => (&serde_json::Value::Null, &[]),
    };
    material_from_json(mech_val).or_else(|| {
        ["material", "materials"].into_iter().filter_map(|top| record.get(top)?.as_object()).find_map(|map| keys.iter().find_map(|k| map.get(*k).and_then(material_from_json)))
    })
}

fn fallback_component_material(record: &&serde_json::Value) -> Option<String> {
    let mechanical = &record["mechanical"];
    // A coupling can list both hubs and bellows in one semicolon-separated field.
    mechanical["material"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| material_from_json(&record["section"]["material"]))
        .or_else(|| material_from_json(&record["material-note"]))
}

/// Every frame of a part's body, placed as the part is.
fn frames(view: &ModelView, it: &Item) -> Vec<Frame> {
    let Some((body, at)) = &it.instance else { return Vec::new() };
    let Some(body) = view.doc.body(body) else { return Vec::new() };
    let Some(placed) = view.numbers(at) else { return Vec::new() };
    let mut out = Vec::new();
    for (name, xf) in &body.frames {
        let Some(frame) = view.numbers(xf) else { continue };
        let at = placed.apply(frame.apply([0.0; 3]));
        let tip = placed.apply(frame.apply([0.0, 0.0, 1.0]));
        let Some(out_of) = ink_core::v3::direction(std::array::from_fn(|k| tip[k] - at[k])) else { continue };
        out.push(Frame { name: name.clone(), at, out: out_of });
    }
    out
}

/// A part's tapped holes whose thread something names: a frame at each one's mouth, z out of it,
/// with the designation as `--thread` names one.
///
/// The model names them itself with `(attr threads "bk-*=M6x1-6H")` on the body (a vec of such
/// for more than one thread): the frames at the holes' mouths, `*` any run of a name, and their
/// thread. One that names no frame is an error: a thread is never dropped.
///
/// Else its catalog record does, for each `tap` frame (`tap-0`, `rotor-tap-1`: the catalog puts
/// one at each tapped hole's mouth): with the frames it is for (`{"frames": ["tap-0"], "thread":
/// "#10-32 UNF"}`, or `"designation"`), or one for all its taps (a `thread` string, or its
/// geometry's). A hole whose thread nothing names is not called a thread: its diameter is no
/// evidence of one.
fn taps(it: &Item, frames: &[Frame], records: &[&serde_json::Value]) -> Result<Vec<Tap>, String> {
    let tap = |f: &Frame, thread: &str, by: NamedBy| Tap { frame: f.name.clone(), at: f.at, out: f.out, thread: thread.to_string(), by };
    let mut out: Vec<Tap> = Vec::new();
    // Read as the kernel reads them at load, which warns on what is refused here.
    if let Some((_, v)) = it.attrs.iter().find(|(k, _)| k == "threads") {
        let names: Vec<&str> = frames.iter().map(|f| f.name.as_str()).collect();
        let body = it.instance.as_ref().map_or(it.label.as_str(), |(b, _)| b.as_str());
        for (name, entry) in ink_lang::threads::parse_entries(v, body, &names).map_err(|e| format!("{}: {e}", it.label))? {
            let f = frames.iter().find(|f| f.name == name).expect("parse_entries names only the body's frames");
            out.push(tap(f, &times(&entry.spec), NamedBy::Model));
        }
    }
    let mut named: Vec<(String, String)> = Vec::new();
    for r in records {
        frame_threads(r, &mut named);
    }
    let all = records.iter().find_map(|r| {
        let g = &r["geometry"];
        r["thread"].as_str().or_else(|| g["thread"].as_str()).or_else(|| {
            // NEMA records name the mounting taps separately from a leadscrew.
            // The clearance variants explicitly have zero pitch.
            if r["family"] != "nema-stepper" || g["hole-pitch"].as_f64()? <= 0.0 {
                return None;
            }
            r["mount-hole-designation"].as_str().or_else(|| g["hole-thread"].as_str()).filter(|s| s.starts_with('M'))
        })
    });
    for f in frames {
        if !words(&f.name).iter().any(|w| w == "tap") || out.iter().any(|t| t.frame == f.name) {
            continue;
        }
        let Some(thread) = named.iter().find(|(n, _)| *n == f.name).map(|(_, t)| t.as_str()).or(all) else { continue };
        out.push(tap(f, &times(thread.trim()), NamedBy::Record));
    }
    Ok(out)
}

/// A designation's size separator lettered as a drawing letters it (`M3 x 0.5` as `M3 × 0.5`):
/// an `x` between two numbers, and no other.
pub(crate) fn times(thread: &str) -> String {
    let c: Vec<char> = thread.chars().collect();
    let number = |i: Option<char>| i.is_some_and(|c| c.is_ascii_digit() || c == '.');
    let beside = |k: usize, step: isize| -> Option<char> {
        let mut i = k as isize + step;
        while i >= 0 && (i as usize) < c.len() && c[i as usize] == ' ' {
            i += step;
        }
        (i >= 0 && (i as usize) < c.len()).then(|| c[i as usize])
    };
    (0..c.len()).map(|k| if c[k] == 'x' && number(beside(k, -1)) && number(beside(k, 1)) { '\u{d7}' } else { c[k] }).collect()
}

/// Each frame a record names a thread for, anywhere in it: an object with its `frames` and its
/// `thread` (or `designation`).
fn frame_threads(v: &serde_json::Value, out: &mut Vec<(String, String)>) {
    match v {
        serde_json::Value::Object(o) => {
            let thread = o.get("thread").or_else(|| o.get("designation")).and_then(|t| t.as_str());
            if let (Some(serde_json::Value::Array(frames)), Some(thread)) = (o.get("frames"), thread) {
                out.extend(frames.iter().filter_map(|f| f.as_str()).map(|f| (f.to_string(), thread.to_string())));
            }
            o.values().for_each(|v| frame_threads(v, out));
        }
        serde_json::Value::Array(a) => a.iter().for_each(|v| frame_threads(v, out)),
        _ => {}
    }
}

/// What a bearing's rolling elements are tagged, or its bodies named, in the catalog.
const ROLLING: [&str; 6] = ["ball", "balls", "roller", "rollers", "needle", "needles"];

fn words(s: &str) -> Vec<String> {
    s.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Whether a part is (of) a rolling bearing: its catalog record's kind or its body's name says
/// so, or it is in the catalog's bearing folders (`bearing`, `bearing-unit`, `linear-bearing`).
fn is_bearing(kind: Option<&str>, file: Option<&str>, body_name: &str) -> bool {
    let named = |s: &str| words(s).iter().any(|w| w == "bearing" || w == "bearings");
    // A catalog part's file is named from the catalog's root (`parts/bearing/tapered.ink`).
    let file = format!("/{}", file.unwrap_or("").replace('\\', "/"));
    kind.is_some_and(named) || named(body_name) || ["/parts/bearing/", "/parts/bearing-unit/", "/parts/linear-bearing/"].iter().any(|d| file.contains(d))
}

/// Whether a part is a standard fastener, pin, key or solid shaft, which an assembly's section
/// leaves unhatched: its catalog record's kind names one (its last word: `set screw`,
/// `flange nut`, not `pin-fin` or `lock washer`); or it is in the catalog's fastener, pin or
/// rivet folder and is no washer; or its body's own name has such a word (`pin`, `motor-shaft`,
/// `rotor`; not `pinion` or `shaft-housing`). A bearing's rolling elements modelled as a body of
/// their own (a tapered bearing's `rollers`) are left unhatched with them (ISO 128-50).
fn standard_unhatched(kind: Option<&str>, file: Option<&str>, body_name: &str, bearing: bool) -> bool {
    const HARDWARE: [&str; 12] = ["screw", "bolt", "nut", "locknut", "stud", "rivet", "pin", "dowel", "shaft", "axle", "key", "fastener"];
    let washer = kind.is_some_and(|k| k.contains("washer"));
    if let Some(k) = kind
        && !washer
        && words(k).last().is_some_and(|w| HARDWARE.contains(&w.as_str()))
    {
        return true;
    }
    let file = format!("/{}", file.unwrap_or("").replace('\\', "/"));
    if !washer && ["/parts/fastener/", "/parts/fastener-imperial/", "/parts/pin/", "/parts/rivet/"].iter().any(|d| file.contains(d)) {
        return true;
    }
    let name = words(body_name);
    if bearing && name.last().is_some_and(|w| ROLLING.contains(&w.as_str())) {
        return true;
    }
    let not = ["washer", "housing", "mount", "plate", "block"];
    name.iter().any(|w| HARDWARE.contains(&w.as_str()) || w == "rotor") && !name.iter().any(|w| not.contains(&w.as_str()))
}

/// What a body measures: its volume (with the kernel's proved bounds), mass and density.
#[derive(Clone, Debug)]
pub struct Measures {
    /// mm^3, with the bounds the kernel's integral proved.
    pub volume: f64,
    pub volume_bounds: (f64, f64),
    /// Grams, where the part has a density.
    pub mass: Option<f64>,
    pub mass_bounds: Option<(f64, f64)>,
    /// g/mm^3 at the part's middle, where it has one.
    pub density: Option<f64>,
}

/// What a body's measures are found from, and once found, them: its field and density's field
/// with the `Ctx` snapshot captured when it was discovered (before any later part's `view.want`
/// can update parameters), over its tightened box.
struct Measure {
    tape: Arc<Tape>,
    ctx: Ctx,
    lo: V3,
    hi: V3,
    rho: Option<Tape>,
    published: Option<f64>,
    density_bounds: Option<I>,
    done: OnceLock<Measures>,
}

impl Pending {
    fn measure_key(&self) -> (&str, bool, Option<f64>, Option<I>) {
        (&self.source, self.rho.is_some(), self.published, self.density_bounds)
    }

    fn part(self, prior: &[Part], shared_prior: &[Part]) -> Part {
        // The source fingerprints the unplaced body and the numbers it reads, including density.
        let shared = prior
            .iter()
            .chain(shared_prior)
            .find(|p| self.share_measure && self.measure_key() == (p.source.as_str(), p.measure.rho.is_some(), p.measure.published, p.measure.density_bounds))
            .map(|p| p.measure.clone());
        let Pending {
            share_measure: _,
            label,
            name,
            body_name,
            source,
            body_target,
            shape_id: _,
            placement: _,
            mirror,
            other_hand,
            material,
            process,
            thickness,
            kind,
            tape,
            thread_display,
            ctx,
            lo,
            hi,
            rho,
            published,
            density_bounds,
            tolerance,
            hatch_override,
            is_standard_unhatched,
            rolling,
            frames,
            taps,
        } = self;
        let measure = shared.unwrap_or_else(|| Arc::new(Measure { tape: tape.clone(), ctx, lo, hi, rho, published, density_bounds, done: OnceLock::new() }));
        Part {
            label,
            name,
            body_name,
            source,
            body_target,
            mirror,
            other_hand,
            material,
            process,
            thickness,
            kind,
            tape,
            thread_display,
            lo,
            hi,
            measure,
            tolerance,
            hatch_override,
            is_standard_unhatched,
            rolling,
            frames,
            taps,
        }
    }
}

impl Measure {
    /// Its volume and mass from the same integral.
    fn measured(&self) -> Measures {
        let Measure { tape, ctx, lo, hi, rho, .. } = self;
        let (lo, hi) = (*lo, *hi);
        let m = query::measured(tape, &[rho.as_ref(), None], false, ctx, lo, hi, Until::Accuracy(VOLUME_ACCURACY));
        let (volume, volume_bounds) = (m.sums[1], (m.lo[1], m.hi[1]));
        let mass = self.published.or_else(|| rho.as_ref().map(|_| m.sums[0]).filter(|m| m.is_finite() && *m > 0.0));
        let mass_bounds = mass.map(|_| {
            if let Some(g) = self.published {
                (g, g)
            } else if let Some(d) = self.density_bounds {
                let b = mul_o(d, I::new(m.lo[1], m.hi[1]));
                (b.lo, b.hi)
            } else {
                (m.lo[0], m.hi[0])
            }
        });
        let mid: V3 = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
        let density = rho.as_ref().map(|r| ink_core::eval::eval_point(r, ctx, mid)).filter(|d| d.is_finite() && *d > 0.0);
        Measures { volume, volume_bounds, mass, mass_bounds, density }
    }
}

/// What a part is an instance of: the file its body is written in, and the kernel's
/// fingerprint of its shape and of its stated density or mass (which names a model's numbers by
/// where they are declared, so it is the same under any import's alias), with its material.
/// Two bodies that share a name (each a `pin.ink` in its own folder) differ here; two instances
/// of one body, however placed or imported, do not.
fn source(view: &ModelView, it: &Item) -> (String, bool) {
    let file = it.instance.as_ref().and_then(|(body, _)| view.doc.body(body)).map_or(String::new(), |b| b.file.to_string());
    let (mut tapes, mut fields, mut stated) = (vec![Tape::new(&view.doc.g, it.shape)], vec![it.shape], Vec::new());
    for (k, v) in it.attrs.iter().filter(|(k, _)| matches!(k.as_str(), "material" | "density" | "mass")) {
        match v {
            Value::Str(s) => stated.push(format!("{k}={s}")),
            Value::Field(f, _) => {
                stated.push(k.clone());
                tapes.push(Tape::new(&view.doc.g, *f));
                fields.push(*f);
            }
            Value::Data(d) => stated.push(format!("{k}={}", d.value())),
            other => stated.push(format!("{k}={}", other.kind())),
        }
    }
    let mut fp = ink_core::graph::Fingerprint::default();
    let refs: Vec<&Tape> = tapes.iter().collect();
    // Where the kernel cannot name every number (none known), the model's own nodes tell bodies apart.
    let named = ink_kernel::cache::question(&mut fp, &refs, &view.ctx);
    let shape = match named {
        Some(_) => format!("{:032x}", fp.value()),
        None => format!("{fields:?}"),
    };
    (format!("{file}#{shape}#{}", stated.join(",")), named.is_some())
}

fn own_body_name(view: &ModelView, it: &Item) -> String {
    let Some((body, _)) = &it.instance else { return it.label.clone() };
    let raw = view.doc.body(body).map_or(body.as_str(), |b| b.name.as_str());
    raw.rsplit('.').next().unwrap_or(raw).to_string()
}

fn stated_process(attrs: &[(String, Value)]) -> Option<&str> {
    match &attrs.iter().find(|(k, _)| k == "process" || k == "fabrication")?.1 {
        Value::Str(s) => Some(s),
        _ => None,
    }
}

fn reference(doc: &lang::Doc, attrs: &[(String, Value)]) -> bool {
    // Drawings have also accepted "off" for a suppressed BOM entry.
    placed::is_reference(doc, attrs) || attrs.iter().any(|(k, v)| k == "bom" && matches!(v, Value::Str(s) if s.trim().eq_ignore_ascii_case("off")))
}

fn part_kind(doc: &lang::Doc, body: Option<&lang::Body>, it: &Item, file: Option<&str>, records: &[&serde_json::Value], process: Option<&str>) -> PartKind {
    if reference(doc, &it.attrs) || body.is_some_and(|b| reference(doc, &b.attrs)) {
        return PartKind::Reference;
    }
    if let Some(p) = process {
        let p = p.trim().to_ascii_lowercase();
        if matches!(p.as_str(), "buy" | "cots" | "purchased" | "off-the-shelf" | "standard" | "commercial" | "stock") {
            return PartKind::Other;
        }
        return PartKind::Fabricated;
    }
    if !records.is_empty() {
        return PartKind::Other;
    }
    if let Some(f) = file {
        let norm = format!("/{}", f.replace('\\', "/"));
        if norm.contains("/parts/") {
            return PartKind::Other;
        }
    }
    if body.is_some() { PartKind::Fabricated } else { PartKind::Other }
}

/// A part's name on the parts list: the stem of the file its body is written in where that is
/// not the model's own, else the body's name.
fn part_name(view: &ModelView, it: &Item) -> String {
    let Some((body, _)) = &it.instance else { return it.label.clone() };
    match view.doc.body(body) {
        Some(b) if !view.doc.is_own_file(&b.file) => {
            // An imported body's name carries its import's alias (`sun.part`): the file names it better.
            let stem = Path::new(&*b.file).file_stem().and_then(|s| s.to_str()).unwrap_or(&b.name).to_string();
            let own = b.name.rsplit('.').next().unwrap_or(&b.name);
            if own == "part" || own == "root" || own == "body" { stem } else { format!("{stem} {own}") }
        }
        Some(b) => b.name.rsplit('.').next().unwrap_or(&b.name).to_string(),
        None => body.rsplit('.').next().unwrap_or(body).to_string(),
    }
}

/// An ink error as one line: where, what, and its hint.
pub fn said(e: &ink_lang::InkError) -> String {
    let at = if e.file.is_empty() { String::new() } else { format!("{}:{}: ", e.file, e.line) };
    match &e.hint {
        Some(h) => format!("{at}{} ({h})", e.message),
        None => format!("{at}{}", e.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_weight_tracks_the_file_read_only_at_its_stated_size() {
        on_loader(|| {
            let dir = std::env::temp_dir().join(format!("ink-draw-weight-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let main = dir.join("main.ink");
            let published = dir.join("published.json");
            let size = r#"{"length":100}"#;
            std::fs::write(&published, size).unwrap();
            std::fs::write(&main, r#"(import "rail.ink" as r) (assembly root (instance rail r.rail))"#).unwrap();
            std::fs::write(
                dir.join("rail.ink"),
                r#"(import "std") (param variant 1)
                (def length (if (== variant 2) (get (read-json "published.json") "length") 50))
                (body rail (shape (box length 20 10)) (attr mass 54g) (attr mass-params (data variant 2)))"#,
            )
            .unwrap();
            let mut view = ModelView::load_in(ink_catalog::registry(), &main, &[], 0.).unwrap();
            let model = from_view_ref(&mut view, "rail".into(), None, &[], &Default::default()).unwrap();
            assert_eq!(crate::drawing::bounded(model.mass().unwrap(), model.mass_bounds().unwrap()), "27");
            assert_eq!(model.sources.records[&published], Some(format!("{:x}", Sha256::digest(size))));
            // A later read must never certify different bytes for that same weight.
            std::fs::write(&published, r#"{"length":200}"#).unwrap();
            assert!(RecordFiles::default().into_sources(&view.doc).is_err());
            std::fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn a_designation_s_size_separator_alone_is_a_times_sign() {
        assert_eq!(times("M3 x 0.5"), "M3 \u{d7} 0.5");
        assert_eq!(times("M3x0.5-6H"), "M3\u{d7}0.5-6H");
        assert_eq!(times("#10-32 UNF"), "#10-32 UNF");
        assert_eq!(times("M8 x 1.25 max 12 deep"), "M8 \u{d7} 1.25 max 12 deep");
    }

    #[test]
    fn a_thread_s_frames_are_named_whole_or_with_a_star_for_any_run() {
        let frames: Vec<Frame> = ["bk-0", "bk-1", "motor-0", "bolt-bk"].iter().map(|n| Frame { name: n.to_string(), at: [0.0; 3], out: [0.0, 0.0, 1.0] }).collect();
        let named = |pattern: &str| named_frames(&frames, pattern).iter().map(|f| f.name.as_str()).collect::<Vec<_>>();
        assert_eq!(named("bk-0"), ["bk-0"]);
        assert_eq!(named("bk-*"), ["bk-0", "bk-1"]);
        assert_eq!(named("*-0"), ["bk-0", "motor-0"]);
        assert_eq!(named("b*-*k"), ["bolt-bk"]);
        assert_eq!(named("*"), ["bk-0", "bk-1", "motor-0", "bolt-bk"]);
        assert!(named("bk").is_empty() && named("bk-0-*").is_empty() && named("").is_empty());
        assert_eq!(frames_thread("bk-* = M6x1 - 6H").unwrap(), ("bk-*".to_string(), "M6\u{d7}1 - 6H".to_string()));
        assert!(frames_thread("bk-*").is_err() && frames_thread("=M6").is_err() && frames_thread("bk-*=").is_err());
    }

    #[test]
    fn a_catalog_bearing_s_own_rollers_body_is_left_unhatched() {
        // A catalog file is named from the catalog's root, with no leading slash.
        assert!(is_bearing(None, Some("parts/bearing/tapered.ink"), "rollers"));
        assert!(standard_unhatched(None, Some("parts/bearing/tapered.ink"), "rollers", true));
        assert!(!standard_unhatched(None, Some("parts/bearing/tapered.ink"), "outer-ring", true));
        assert!(standard_unhatched(None, Some("parts/fastener/ISO4762-M4x20.ink"), "part", false));
    }

    #[test]
    fn catalog_component_materials_use_the_primary_component_and_ignore_unrelated_data() {
        let material = |r| record_material(&[&r]);
        assert_eq!(material(serde_json::json!({"materials": {"shell": "Zinc die-cast, nickel-plated", "seal": "NBR"}})).as_deref(), Some("Zinc die-cast, nickel-plated"));
        assert_eq!(material(serde_json::json!({"material": {"frame": "PBT GF30", "impeller": "PP GF30"}})).as_deref(), Some("Frame: PBT GF30"));
        assert_eq!(material(serde_json::json!({"material": {"actuator": "Red polycarbonate", "collar": "Yellow plastic"}})).as_deref(), Some("Actuator: Red polycarbonate"));
        assert_eq!(material(serde_json::json!({"material": "Steel", "materials": {"shell": "Nylon"}})).as_deref(), Some("Steel"));
        assert_eq!(material(serde_json::json!({"material": [30.48, 8.85, 0.78], "materials": {"color": "red"}})), None);
    }

    #[test]
    fn catalog_json_material_extracts_concise_primary_material() {
        assert_eq!(material_from_json(&serde_json::json!("PBT")).as_deref(), Some("PBT"));
        assert_eq!(material_from_json(&serde_json::json!("aluminium, alloy unspecified")).as_deref(), Some("aluminium"));
        assert_eq!(material_from_json(&serde_json::json!({"base": "NBR (Buna-N)", "hardness": "70 Shore A"})).as_deref(), Some("NBR (Buna-N)"));
        assert_eq!(material_from_json(&serde_json::json!({"housing": "Nylon", "contacts": "Gold-plated copper alloy"})).as_deref(), Some("Nylon"));
        assert_eq!(
            material_from_json(&serde_json::json!({"name": "wire: C1008 bright basic steel wire; finish: Bright nickel-chrome plating"})).as_deref(),
            Some("C1008 bright basic steel wire")
        );
        assert_eq!(material_from_json(&serde_json::json!({"body": "aluminium hubs; phosphor bronze bellows"})).as_deref(), Some("aluminium hubs; phosphor bronze bellows"));
        assert_eq!(material_from_json(&serde_json::json!("300 series stainless steel; exact alloy unspecified")).as_deref(), Some("300 series stainless steel"));
        let shared = serde_json::json!({"material": {"body": "1.1219 C56E2 / S55C steel", "nut": "20CrMo alloy steel"}});
        assert_eq!(specific_component_material(&shared, "nut").as_deref(), Some("20CrMo alloy steel"));
    }
}
