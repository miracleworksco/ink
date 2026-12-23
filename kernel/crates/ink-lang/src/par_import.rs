//! Parallel evaluation of independent namespaced imports (in both drawing and normal modes).
//!
//! When a file contains a contiguous run of `(import "path" as ns ...)` forms,
//! unique uncached imports are evaluated concurrently in isolated child `Doc`s via rayon,
//! then merged back into the parent `Doc` in exact source order. Any import that uses
//! unsupported state, errors, or collides with an earlier sibling falls back cleanly to
//! sequential evaluation.

use super::*;
use rayon::prelude::*;
use std::sync::Mutex;

type LibKey = (PathBuf, PathBuf, PathBuf, bool, bool, bool, usize);

#[derive(Default)]
pub(super) struct ParState {
    pub(super) cache: Option<Arc<ParCache>>,
    pub(super) no_par_import: bool,
    pub(super) track: bool,
    pub(super) preadopted: bool,
    pub(super) built_args: Vec<(BuildKey<Env>, String)>,
    pub(super) json_reads: Vec<drawing::JsonRead>,
}

impl ParState {
    pub(super) fn root() -> Self {
        Self { cache: Some(Arc::new(ParCache::default())), ..Default::default() }
    }
}

enum LibSlot {
    Building,
    Ready(Option<Arc<LibTemplate>>),
}

/// Sync snapshot of a pure bare library import (no bodies, assemblies, params, or claims).
struct LibTemplate {
    g: Graph,
    std_imported: bool,
    files: Vec<Arc<SourceFile>>,
    sources_read: Vec<u128>,
    files_read: Vec<(PathBuf, Option<u128>)>,
    lookups: Vec<(PathBuf, Option<u128>)>,
    json: HashMap<PathBuf, Data>,
    json_by_loc: HashMap<PathBuf, Data>,
    parsed: FxMap<u128, Arc<[Sexp]>>,
    load_warnings: Vec<String>,
    defs: Vec<(String, Value)>,
    origin: FxMap<String, (u32, u32)>,
    fns: HashMap<String, Arc<FnDef>>,
    arg_defs: HashMap<String, Arc<ArgDef>>,
    defined: Vec<String>,
    namespaces: HashMap<(PathBuf, Option<String>), (usize, String)>,
    deferred: bool,
    deferred_relate: bool,
    deferred_joint_clause: bool,
    deferred_mass: bool,
    deferred_limits: bool,
    relations_asked: bool,
    json_reads: Vec<drawing::JsonRead>,
    imported: HashMap<drawing::Key, drawing::Evaluated>,
    original: HashMap<u32, u32>,
    dependencies: HashMap<u32, Vec<u32>>,
    root_content: u128,
}

/// Per-load thread-safe cache of pre-evaluated bare library imports (e.g. `frc-structure.ink`,
/// `fastener.ink`). Never blocks rayon workers (no `OnceLock`/condvar held across evaluation):
/// the first worker to claim a key builds it sequentially and publishes `Ready`; concurrent
/// arrivals while building simply fall back to normal evaluation so deadlock is impossible.
#[derive(Default)]
pub(super) struct ParCache {
    libs: Mutex<HashMap<LibKey, LibSlot>>,
}

/// Process-wide pre-evaluated `std` template keyed by `(registry_ptr, is_drawing)`.
/// Shared across all rayon workers so `STD_SRC` is evaluated at most once per process
/// instead of once per worker thread.
static STD_TEMPLATE: std::sync::LazyLock<Mutex<HashMap<(usize, bool), Doc>>> = std::sync::LazyLock::new(Default::default);

fn std_def_count(registry: &'static Registry, drawing: bool) -> usize {
    let key = (registry as *const Registry as usize, drawing);
    {
        let map = STD_TEMPLATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(doc) = map.get(&key) {
            return doc.defs.len();
        }
    }
    std_template(registry, drawing).defs.len()
}

fn std_template(registry: &'static Registry, drawing: bool) -> Doc {
    let key = (registry as *const Registry as usize, drawing);
    {
        let map = STD_TEMPLATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(doc) = map.get(&key) {
            return doc.clone();
        }
    }
    let mut d = Doc::empty(registry);
    if drawing {
        d.drawing = Some(Default::default());
    }
    d.std_imported = true;
    let _ = d.run_source_as(STD_SRC, "std", None, Path::new("."), None, Vec::new());
    let mut map = STD_TEMPLATE.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key).or_insert_with(|| d.clone()).clone()
}

impl Doc {
    /// Publish a clean `std`-only template built from `self` right after `(import "std")`
    /// on a fresh document, so parallel workers never re-evaluate `STD_SRC`.
    pub(super) fn seed_std_template(&self) {
        let drawing = self.drawing.is_some();
        let key = (self.registry as *const Registry as usize, drawing);
        let mut map = STD_TEMPLATE.lock().unwrap_or_else(|e| e.into_inner());
        if map.contains_key(&key) {
            return;
        }
        let mut d = Doc::empty(self.registry);
        if drawing {
            d.drawing = Some(Default::default());
        }
        d.std_imported = true;
        d.g = self.g.clone();
        d.files[0] = Arc::clone(&self.files[0]);
        d.defs = self.defs.clone();
        d.fns = self.fns.clone();
        d.origin = self.origin.clone();
        d.sources_read.push(std_source_hash());
        map.insert(key, d);
    }
}

fn std_source_hash() -> u128 {
    static HASH: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *HASH.get_or_init(|| {
        let mut fp = graph::Fingerprint::default();
        fp.str("std").word(STD_SRC.len() as u64).raw(STD_SRC.as_bytes());
        fp.value()
    })
}

struct PreparedImport {
    form_idx: usize,
    raw_path: String,
    as_name: String,
    full_ns: String,
    path: PathBuf,
    canon: PathBuf,
    dir: PathBuf,
    shown_path: String,
    member: Option<family::Member>,
    absent: Vec<PathBuf>,
    probes: Vec<(PathBuf, Option<u128>)>,
    given: Vec<(ImportValue, Sexp)>,
    src: String,
    line: u32,
}

enum Slot {
    Parallel(Box<PreparedImport>),
    Sequential(usize),
}

impl Doc {
    /// Detect a contiguous run of namespaced `(import "path" as ns ...)` forms starting
    /// at `forms[0]`, evaluate unique uncached imports in parallel, and merge them back
    /// in exact source order. Returns `Ok(Some(count))` if a parallel batch ran, or
    /// `Ok(None)` to let `run_forms` proceed sequentially.
    pub(super) fn par_import_run(&mut self, forms: &[Sexp], base: &Path) -> R<Option<usize>> {
        if self.par.as_ref().is_none_or(|p| p.no_par_import) {
            return Ok(None);
        }
        let is_drawing = self.drawing.is_some();
        // Quick check: need at least 2 contiguous namespaced non-std imports.
        let run_len = forms
            .iter()
            .take_while(|f| {
                matches!(
                    f.head_args(),
                    Some(("import", [t, a, n, ..]))
                        if matches!(&t.k, SK::Str(p) if p != "std")
                            && a.sym() == Some("as")
                            && n.sym().is_some()
                )
            })
            .count();
        if run_len < 2 {
            return Ok(None);
        }

        let usage = "usage: (import \"std\"), (import \"path.ink\") or (import \"path.ink\" as ns): with a namespace \
                     its names read ns.name; then (name value [(tol lo hi)]) ... sets the file's params";

        let mut slots: Vec<Slot> = Vec::with_capacity(run_len);
        let mut seen_ns: HashSet<String> = HashSet::new();
        // In drawing mode, deduplicate identical imports within this batch so the second+ copy
        // hits `drawing.imported` aliasing sequentially instead of doing duplicate parallel work.
        type DedupKey = (PathBuf, PathBuf, Option<u128>, Vec<(String, u64, Option<Arc<str>>, Option<(u64, u64)>)>);
        let mut batch_seen: HashSet<DedupKey> = HashSet::new();
        let mut par_indices: Vec<usize> = Vec::new();

        for (j, form) in forms[..run_len].iter().enumerate() {
            let Some((_, [target, _, ns_sexp, values @ ..])) = form.head_args() else {
                slots.push(Slot::Sequential(j));
                continue;
            };
            let SK::Str(p) = &target.k else {
                slots.push(Slot::Sequential(j));
                continue;
            };
            let Some(as_name) = ns_sexp.sym() else {
                slots.push(Slot::Sequential(j));
                continue;
            };
            if !crate::command::param_word(as_name) {
                slots.push(Slot::Sequential(j));
                continue;
            }
            let full_ns = self.public(as_name);
            if !seen_ns.insert(full_ns.clone()) {
                slots.push(Slot::Sequential(j));
                continue;
            }

            // Evaluate `given` arguments in parent scope; on error or dimensioned values, defer to sequential.
            let given = if values.is_empty() {
                Vec::new()
            } else {
                match self.import_values(values, usage) {
                    Ok(g) => g,
                    Err(_) => {
                        slots.push(Slot::Sequential(j));
                        continue;
                    }
                }
            };
            if given.iter().any(|(v, _)| v.said.is_some() || v.requirement.is_some() || v.ends.iter().any(|e| e.said.is_some())) {
                slots.push(Slot::Sequential(j));
                continue;
            }

            if load::allowed(base, p).is_err() {
                slots.push(Slot::Sequential(j));
                continue;
            }
            let (path, absent) = import_path(base, p);
            let mut probes = Vec::new();
            let member = match family::lookup(&path, Some(&mut probes)) {
                Ok(m) => m,
                Err(_) => {
                    slots.push(Slot::Sequential(j));
                    continue;
                }
            };
            let canon = canonical(&path);
            if self.running.iter().any(|&r| self.files[r as usize].path == canon) {
                slots.push(Slot::Sequential(j));
                continue;
            }
            if self.namespaces.contains_key(&(canon.clone(), Some(full_ns.clone()))) {
                slots.push(Slot::Sequential(j));
                continue;
            }
            let dir = path.parent().unwrap_or(base).to_path_buf();
            if is_drawing {
                let mut given_key: Vec<_> =
                    given.iter().map(|(v, _)| (v.name.clone(), v.value.to_bits(), v.text.clone(), v.tol.map(|(a, b)| (a.to_bits(), b.to_bits())))).collect();
                given_key.sort_unstable();
                let dk: DedupKey = (canon.clone(), dir.clone(), member.as_ref().map(|m| m.content), given_key);
                if !batch_seen.insert(dk) {
                    // Duplicate of an earlier import in this same run: let sequential hit `drawing.imported` alias.
                    slots.push(Slot::Sequential(j));
                    continue;
                }
            }
            let source_path = member.as_ref().map_or_else(|| path.clone(), |m| m.family.clone());
            let Some(src) = load::read_source(&source_path) else {
                slots.push(Slot::Sequential(j));
                continue;
            };
            // In normal mode, skip assemblies that declare package-owned clauses (`drive`, `relate`,
            // `simulate`, `couple`) so we don't evaluate them in parallel only to discard and re-run.
            if !is_drawing && (src.contains("(drive ") || src.contains("(relate ") || src.contains("(simulate ") || src.contains("(couple ")) {
                slots.push(Slot::Sequential(j));
                continue;
            }
            let shown_path = shown(&path);
            let slot_idx = slots.len();
            par_indices.push(slot_idx);
            slots.push(Slot::Parallel(Box::new(PreparedImport {
                form_idx: j,
                raw_path: p.clone(),
                as_name: as_name.to_string(),
                full_ns,
                path,
                canon,
                dir,
                shown_path,
                member,
                absent,
                probes,
                given,
                src,
                line: form.line,
            })));
        }

        if par_indices.len() < 2 {
            return Ok(None);
        }

        // LPT scheduling: evaluate largest source files first so long-tail parts start at t=0.
        let mut work_order: Vec<usize> = par_indices.clone();
        work_order.sort_by(|&a, &b| {
            let len_of = |i: usize| match &slots[i] {
                Slot::Parallel(p) => p.src.len(),
                Slot::Sequential(_) => 0,
            };
            len_of(b).cmp(&len_of(a))
        });

        let registry = self.registry;
        let parent_std = self.std_imported;
        let parent_import_depth = self.import_depth;
        let record_construction = self.construction.is_some();
        let par_cache = self.par.as_ref().and_then(|p| p.cache.clone());
        let Some(from) = self.source.clone() else { return Ok(None) };
        let running_paths: Vec<PathBuf> = self.running.iter().map(|&r| self.files[r as usize].path.clone()).collect();

        let results: Vec<(usize, Option<Doc>)> = work_order
            .into_par_iter()
            .map(|slot_idx| {
                let Slot::Parallel(prep) = &slots[slot_idx] else { unreachable!() };
                let _dirs = crate::load::ImportDirs::set(&from.import_dirs, from.project.as_ref());
                let mut child = if parent_std {
                    std_template(registry, is_drawing)
                } else {
                    let mut d = Doc::empty(registry);
                    if is_drawing {
                        d.drawing = Some(Default::default());
                    }
                    d
                };
                if record_construction {
                    child.construction = Some(Box::new(construction::Recorder::default()));
                }
                child.par = Some(ParState { cache: par_cache.clone(), no_par_import: false, track: true, ..Default::default() });
                child.import_depth = parent_import_depth + 1;
                child.source = Some(from.importing(&prep.shown_path, &prep.path, &prep.dir));
                child.member = prep.member.clone();
                let given_vals: Vec<ImportValue> = prep.given.iter().map(|(v, _)| v.clone()).collect();
                let res = child.run_source_as(&prep.src, &prep.shown_path, Some(&prep.path), &prep.dir, Some(&prep.full_ns), given_vals);
                let ok = res.is_ok() && child.refused.is_empty() && !child.files.iter().skip(1).any(|f| running_paths.contains(&f.path)) && can_merge_reason(&child).is_none();
                (slot_idx, ok.then_some(child))
            })
            .collect();

        let mut evaluated: Vec<Option<Doc>> = (0..slots.len()).map(|_| None).collect();
        for (idx, doc) in results {
            evaluated[idx] = doc;
        }

        // Merge in exact original source order; any unmerged slot runs sequentially.
        // If `self` has no user geometry/params/defs yet (empty, or only `std` + optional constant
        // `(gravity ...)`), pre-adopt the LARGEST evaluated child's `Graph` zero-copy before the
        // merge loop.
        let parent_was_std = self.std_imported;
        let std_defs = if parent_was_std { std_def_count(self.registry, is_drawing) } else { 0 };
        let gravity_consts: Option<Vec<Vec<f64>>> = if self.ext.is_empty() {
            Some(Vec::new())
        } else if self.ext.iter().all(|e| {
            e.package == "dynamics"
                && e.head == "gravity"
                && e.reads.own_clock.is_empty()
                && e.reads.worst.is_empty()
                && e.reads.forms.is_empty()
                && e.reads.fields.iter().all(|&id| self.g.as_const(id).is_some())
        }) {
            Some(self.ext.iter().map(|e| e.reads.fields.iter().map(|&id| self.g.as_const(id).unwrap()).collect()).collect())
        } else {
            None
        };
        let can_preadopt = !self.par.as_ref().is_some_and(|p| p.preadopted)
            && gravity_consts.is_some()
            && (parent_was_std || self.g.nodes.is_empty())
            && self.params.is_empty()
            && self.defs.len() == std_defs
            && self.bodies.is_empty()
            && self.assemblies.is_empty()
            && self.asserts.is_empty()
            && self.requires.is_empty()
            && self.claim_declarations.is_empty()
            && self.solves.is_empty()
            && self.published.is_empty()
            && self.checks.is_empty()
            && self.magnitudes.is_empty()
            && self.conditions.is_empty()
            && self.placed.is_empty()
            && self.placed_labels.is_empty()
            && self.frame_offsets.is_empty()
            && self.frame_steps.is_empty()
            && self.sheet_polygons.is_empty()
            && self.warps.is_empty()
            && self.warped.is_empty()
            && self.axes_lengths.is_empty()
            && self.value_bounds.is_empty()
            && self.texts.is_empty()
            && self.construction.as_ref().is_none_or(|c| c.is_empty())
            && self.files.iter().skip(1).all(|f| f.bindings.values().all(|b| b.file == 0));

        let preadopted: Option<(usize, usize, bool)> = if can_preadopt {
            let best_idx = evaluated
                .iter()
                .enumerate()
                .filter_map(|(idx, doc)| {
                    let d = doc.as_ref()?;
                    let params_in_order = d.params.is_empty() || evaluated[..idx].iter().all(|prev| prev.as_ref().is_some_and(|p| p.params.is_empty()));
                    if params_in_order && (!parent_was_std || d.std_imported) && (d.std_imported == parent_was_std || idx == 0) { Some((idx, d.g.nodes.len())) } else { None }
                })
                .max_by_key(|&(_, nodes)| nodes)
                .map(|(idx, _)| idx);
            if let Some(bidx) = best_idx {
                let best = evaluated[bidx].as_mut().unwrap();
                std::mem::swap(&mut self.g, &mut best.g);
                self.xyz_read.clear();
                self.route_tapes.clear();
                self.route_fps.1.clear();
                self.lowered.clear();
                self.placed_fields.clear();
                self.shape_of.clear();
                self.params_of.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
                if let Some(gconsts) = gravity_consts {
                    for (ext, vals) in self.ext.iter_mut().zip(gconsts) {
                        ext.reads.fields = vals.into_iter().map(|v| self.g.constant(v)).collect();
                    }
                }
                if best.std_imported {
                    self.std_imported = true;
                    self.files[0] = Arc::clone(&best.files[0]);
                    if parent_was_std {
                        self.defs = best.defs[..std_defs].to_vec();
                    }
                }
                let pcount = best.params.len();
                self.params = std::mem::take(&mut best.params);
                self.allowances = std::mem::take(&mut best.allowances);
                self.allowance_next = std::mem::take(&mut best.allowance_next);
                self.param_said = std::mem::take(&mut best.param_said);
                self.param_requirements = std::mem::take(&mut best.param_requirements);
                self.param_exact = std::mem::take(&mut best.param_exact);
                self.set_at = std::mem::take(&mut best.set_at);
                self.param_limits = std::mem::take(&mut best.param_limits);
                self.param_source = std::mem::take(&mut best.param_source);
                self.cases = std::mem::take(&mut best.cases);
                Some((bidx, pcount, parent_was_std))
            } else {
                None
            }
        } else {
            None
        };

        if preadopted.is_some()
            && let Some(par) = &mut self.par
        {
            par.preadopted = true;
        }
        let res = (|| -> R<Option<usize>> {
            for (slot_idx, slot) in slots.into_iter().enumerate() {
                if !self.refused.is_empty() {
                    return Ok(Some(run_len));
                }
                match (slot, evaluated[slot_idx].take()) {
                    (Slot::Parallel(prep), Some(child)) => {
                        let form = &forms[prep.form_idx];
                        let adopted = preadopted.filter(|&(bidx, _, _)| bidx == slot_idx).map(|(_, pc, pws)| (pc, pws));
                        let collides = adopted.is_none()
                            && (child.requires.iter().any(|r| self.requires.iter().any(|e| e.name == r.name))
                                || child.asserts.iter().any(|a| self.asserts.iter().any(|e| e.name == a.name))
                                || child.claim_declarations.iter().any(|(k, v)| self.claim_declarations.get(k).is_some_and(|e| e != v)));
                        if collides {
                            self.at_form(form, |d| d.top(form, base))?;
                        } else {
                            self.at_form(form, |d| d.merge_parallel_import(*prep, child, form, base, adopted))?;
                        }
                    }
                    (Slot::Parallel(prep), None) => {
                        let form = &forms[prep.form_idx];
                        self.at_form(form, |d| d.top(form, base))?;
                    }
                    (Slot::Sequential(form_idx), _) => {
                        let form = &forms[form_idx];
                        self.at_form(form, |d| d.top(form, base))?;
                    }
                }
            }
            Ok(Some(run_len))
        })();
        if preadopted.is_some()
            && let Some(par) = &mut self.par
        {
            par.preadopted = false;
        }
        res
    }

    fn merge_parallel_import(&mut self, prep: PreparedImport, child: Doc, form: &Sexp, base: &Path, adopted: Option<(usize, bool)>) -> R<()> {
        let mut child = child;
        let child_draw = child.drawing.take();
        let child_par = child.par.take().unwrap_or_default();
        let child_had_std = child.std_imported;
        let adopt_graph = adopted.is_some();

        // Collect all reachable NodeId roots BEFORE moving any fields out of `child`.
        let child_roots = (!adopt_graph).then(|| collect_child_roots(&child, &child_par));

        // 1. Record absent paths and family lookup probes in exact order (matches `top.rs:38-39`).
        self.files_read.extend(prep.absent.into_iter().flat_map(|f| [index_read(&f.with_file_name(family::INDEX)), (f, None)]));
        for p in prep.probes {
            if !self.lookups.contains(&p) {
                self.lookups.push(p);
            }
        }

        // 2. Sync `std` before remapping defs/bindings.
        let std_hash = std_source_hash();
        let mut skip_std_source = false;
        if let Some((_, parent_was_std)) = adopted {
            if child_had_std && parent_was_std {
                skip_std_source = true;
            }
        } else if child_had_std {
            if !self.std_imported {
                self.std_imported = true;
                let before = self.sources_read.len();
                self.run_source_as(STD_SRC, "std", None, base, None, Vec::new())?;
                // Drop the `std` source entry we just appended, because `child.sources_read`
                // has it in the exact sequential position (after `child`'s root file read).
                self.sources_read.truncate(before);
            } else {
                skip_std_source = true;
            }
        }

        // 3. Merge `files_read`, `lookups`, `sources_read`, `json`, `json_by_loc`, `parsed`
        //    with exact `read-json` deduplication matching `read_again` (in place!).
        let files_read_start = self.files_read.len();
        let mut skip_f: HashSet<usize> = HashSet::new();
        let mut skip_s: HashSet<usize> = HashSet::new();
        let mut added_json_paths: HashSet<PathBuf> = HashSet::new();
        let mut kept_json_reads: Vec<drawing::JsonRead> = Vec::with_capacity(child_par.json_reads.len());
        for jr in &child_par.json_reads {
            if self.json.contains_key(&jr.canon) {
                let already_in_files = self.files_read.iter().any(|(p, _)| p == &jr.path) || added_json_paths.contains(&jr.path);
                if already_in_files {
                    for fi in jr.files.clone() {
                        skip_f.insert(fi);
                    }
                    if let Some(si) = jr.source {
                        skip_s.insert(si);
                    }
                } else {
                    added_json_paths.insert(jr.path.clone());
                    if jr.member {
                        // Sequential `read_again` on a virtual family member JSON only records
                        // `(path, None)` (the last entry in `jr.files`) and appends no `sources_read`.
                        if let Some(last) = jr.files.end.checked_sub(1) {
                            for fi in jr.files.start..last {
                                skip_f.insert(fi);
                            }
                            kept_json_reads.push(drawing::JsonRead { path: jr.path.clone(), canon: jr.canon.clone(), files: last..jr.files.end, source: None, member: false });
                        }
                        if let Some(si) = jr.source {
                            skip_s.insert(si);
                        }
                    } else {
                        // Sequential `read_again` calls `self.read("", Some(&jr.path), &bytes)`,
                        // which uses `source_name(&jr.path)` — identical to what `child` already
                        // computed in `child.files_read` and `child.sources_read`. Keep in place.
                        kept_json_reads.push(jr.clone());
                    }
                }
            } else {
                added_json_paths.insert(jr.path.clone());
                kept_json_reads.push(jr.clone());
            }
        }
        let mut std_skipped = false;
        let mut old_s_to_new: Vec<Option<usize>> = vec![None; child.sources_read.len()];
        let mut old_f_to_new: Vec<Option<usize>> = vec![None; child.files_read.len()];
        for (idx, s) in child.sources_read.iter().enumerate() {
            if skip_s.contains(&idx) {
                continue;
            }
            if skip_std_source && !std_skipped && *s == std_hash {
                std_skipped = true;
                continue;
            }
            old_s_to_new[idx] = Some(self.sources_read.len());
            self.sources_read.push(*s);
        }
        for (idx, f) in child.files_read.into_iter().enumerate() {
            if skip_f.contains(&idx) {
                continue;
            }
            old_f_to_new[idx] = Some(self.files_read.len());
            self.files_read.push(f);
        }
        for l in child.lookups {
            self.lookups.push(l);
        }
        for (k, v) in child.json {
            self.json.entry(k).or_insert(v);
        }
        for (k, v) in child.json_by_loc {
            self.json_by_loc.entry(k).or_insert(v);
        }
        for (k, v) in child.parsed {
            self.parsed.entry(k).or_insert(v);
        }

        // 4. Remap params and allowances.
        let param_map: Vec<usize>;
        let text_offset = self.texts.len();
        self.texts.extend(child.texts);
        if let Some((pcount, _)) = adopted {
            param_map = (0..pcount).collect();
        } else {
            let allow_map: FxMap<usize, f64> = child.allowances.iter().copied().collect();
            let mut pmap = Vec::with_capacity(child.params.len());
            for (k, p) in child.params.into_iter().enumerate() {
                let new_k = if let Some(&width) = allow_map.get(&k) {
                    let what = p.name.rsplit_once(' ').map_or(p.name.as_str(), |(w, _)| w);
                    let from = self.allowance_next.get(what).copied().unwrap_or(0);
                    let (i, name) = (from..).map(|i| (i, format!("{what} {i}"))).find(|(_, n)| !self.params.iter().any(|q| q.name == *n)).expect("a free name");
                    self.allowance_next.insert(what.to_string(), i + 1);
                    let nk = self.add_param(Param { name, default: p.default, tol: p.tol });
                    self.allowances.push((nk, width));
                    nk
                } else {
                    self.add_param(p)
                };
                pmap.push(new_k);
            }
            for (k, v) in child.param_said {
                self.param_said.insert(pmap[k], v);
            }
            for (k, v) in child.param_requirements {
                self.param_requirements.insert(k, v);
            }
            for (k, v) in child.param_exact {
                self.param_exact.insert(pmap[k], v);
            }
            for (k, v) in child.set_at {
                self.set_at.insert(pmap[k], v);
            }
            for (k, v) in child.param_limits {
                self.param_limits.insert(pmap[k], v);
            }
            for (k, v) in child.param_source {
                self.param_source.insert(pmap[k], v);
            }
            self.cases.extend(child.cases);
            param_map = pmap;
        }

        // 5. Merge `Graph` (either zero-copy adopt OR reachable-node replay).
        let file_offset = self.files.len() as u32 - 1;
        let root_file_id = self.files.len();
        let remap_file = |f: u32| if f == 0 { 0 } else { f + file_offset };
        let remap_scope = |s: Scope| Scope { file: remap_file(s.file) };

        let node_map_opt: Option<Vec<NodeId>> = if adopt_graph {
            None
        } else {
            let roots = child_roots.as_deref().unwrap_or(&[]);
            match copy_reachable_graph(&child.g, &mut self.g, roots, &param_map, &child.warps, &child.placed, &child.axes_lengths, &child.value_bounds) {
                Ok(nmap) => Some(nmap),
                Err(()) => {
                    // Roll back the light metadata we already appended? Instead, check copyability
                    // before mutating! We check `has_unsupported_nodes` inside `can_merge(&child)`,
                    // so this branch should be unreachable.
                    unreachable!("can_merge already verified all child graph nodes are supported");
                }
            }
        };

        let map_node = |id: NodeId| -> NodeId {
            match &node_map_opt {
                None => id,
                Some(m) => {
                    let r = m[id as usize];
                    debug_assert_ne!(r, u32::MAX, "unmapped NodeId {id}");
                    r
                }
            }
        };
        let map_xf = |xf: Xf| -> Xf {
            if node_map_opt.is_none() {
                return xf;
            }
            Xf { r: xf.r.map(|row| row.map(&map_node)), t: xf.t.map(&map_node) }
        };

        // 6. Remap `defs` (skipping `std` defs if already in parent).
        let mut std_def_indices: HashSet<usize> = HashSet::new();
        let mut def_map: Vec<usize> = vec![0; child.defs.len()];
        let skip_std_defs = child_had_std && adopted.is_none_or(|(_, pws)| pws);
        if skip_std_defs {
            for (name, b) in &child.files[0].bindings {
                if let Some(ci) = b.def() {
                    std_def_indices.insert(ci);
                    if let Some(pi) = self.files[0].bindings.get(name).and_then(Binding::def) {
                        def_map[ci] = pi;
                    }
                }
            }
        }
        for (ci, (name, val)) in child.defs.into_iter().enumerate() {
            if std_def_indices.contains(&ci) {
                continue;
            }
            let new_i = self.defs.len();
            def_map[ci] = new_i;
            let val = if node_map_opt.is_none() && file_offset == 0 { val } else { remap_value(val, &map_node, remap_scope) };
            self.defs.push((name, val));
        }
        for (ci, mut ns) in child.sheet_defs {
            if std_def_indices.contains(&ci) {
                continue;
            }
            if (node_map_opt.is_some() || file_offset != 0)
                && let Some(sheet) = ns.value
            {
                ns.value = Some(Arc::new(sheet.iter().map(|v| remap_value(v.clone(), &map_node, remap_scope)).collect()));
            }
            self.sheet_defs.insert(def_map[ci], ns);
        }

        // 7. Remap `files[1..]`, `origin`, `fns`, `arg_defs`.
        for sf_arc in child.files.into_iter().skip(1) {
            let mut sf = (*sf_arc).clone();
            for b in sf.bindings.values_mut() {
                b.file = remap_file(b.file);
                b.value = match &b.value {
                    BoundName::Param(k) => BoundName::Param(param_map[*k]),
                    BoundName::Def(i) => BoundName::Def(def_map[*i]),
                    BoundName::Text { param, def } => BoundName::Text { param: param + text_offset, def: def_map[*def] },
                    BoundName::Function(f) => {
                        if f.scope.file == 0 {
                            BoundName::Function(f.clone())
                        } else {
                            BoundName::Function(Arc::new(FnDef { scope: remap_scope(f.scope), params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: f.file.clone() }))
                        }
                    }
                };
            }
            self.files.push(Arc::new(sf));
        }
        for (name, (f, line)) in child.origin {
            self.origin.insert(name, (remap_file(f), line));
        }
        for (name, f) in child.fns {
            if f.scope.file == 0 {
                self.fns.entry(name).or_insert(f);
            } else {
                let nf = Arc::new(FnDef { scope: remap_scope(f.scope), params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: f.file.clone() });
                self.fns.insert(name, nf);
            }
        }
        for (name, d) in child.arg_defs {
            let nd = Arc::new(ArgDef { params: d.params.clone(), clauses: d.clauses.clone(), file: d.file.clone(), scope: remap_scope(d.scope) });
            self.arg_defs.insert(name, nd);
        }

        // 8. Remap `bodies`, `assemblies`, `built`.
        let bodies_start = self.bodies.len();
        for mut b in child.bodies {
            b.shape = map_node(b.shape);
            b.frames = b.frames.into_iter().map(|(n, xf)| (n, map_xf(xf))).collect();
            b.marks = b.marks.into_iter().map(|(n, a, c)| (n, map_node(a), map_node(c))).collect();
            b.flat_bends = b.flat_bends.into_iter().map(|fb| FlatBend { angle_deg: map_node(fb.angle_deg), inside_radius: map_node(fb.inside_radius) }).collect();
            if node_map_opt.is_some() || file_offset != 0 {
                let attrs: Vec<(String, Value)> = b.attrs.iter().map(|(k, v)| (k.clone(), remap_value(v.clone(), &map_node, remap_scope))).collect();
                b.attrs = Arc::new(attrs);
                if let Some(sheet) = b.sheet {
                    let s: Vec<Value> = sheet.iter().map(|v| remap_value(v.clone(), &map_node, remap_scope)).collect();
                    b.sheet = Some(Arc::new(s));
                }
            }
            b.scope = remap_scope(b.scope);
            self.body_index.insert(b.name.clone(), self.bodies.len());
            self.bodies.push(b);
        }
        let bodies_end = self.bodies.len();

        let assemblies_start = self.assemblies.len();
        for mut a in child.assemblies {
            a.scope = remap_scope(a.scope);
            a.coordinate_inputs = a.coordinate_inputs.into_iter().map(&map_node).collect();
            a.frames = a.frames.into_iter().map(|(n, xf)| (n, map_xf(xf))).collect();
            if let Some(m) = &mut a.mass {
                m.mass = map_node(m.mass);
                m.density = m.density.map(map_node);
            }
            for inst in &mut a.instances {
                inst.at = map_xf(inst.at);
                for f in &mut inst.facts {
                    f.value = map_node(f.value);
                }
                if let Some(j) = &mut inst.joint {
                    j.anchor = map_xf(j.anchor);
                    j.below = map_xf(j.below);
                    j.motion = map_xf(j.motion);
                    j.drive = map_node(j.drive);
                    j.limits = j.limits.map(|(lo, hi)| (map_node(lo), map_node(hi)));
                    j.speed_limits = j.speed_limits.map(|(lo, hi)| (map_node(lo), map_node(hi)));
                }
            }
            for rel in &mut a.relations {
                if let Some(z) = &mut rel.zone {
                    z.a = map_node(z.a);
                    z.b = z.b.map(map_node);
                }
                if let Some(k) = &mut rel.kind {
                    let data = k.data.iter().map(|(n, v)| (n.clone(), remap_value(v.clone(), &map_node, remap_scope))).collect();
                    *k = Arc::new(Kind { name: k.name.clone(), skipped: k.skipped.clone(), claims: k.claims.clone(), data, clauses: Vec::new(), site: k.site.clone() });
                }
            }
            self.assembly_index.insert(a.name.clone(), self.assemblies.len());
            self.assemblies.push(a);
        }
        let assemblies_end = self.assemblies.len();

        let child_built_args = child_par.built_args;
        for ((name, env, site, swaps), made) in child_built_args {
            let env: Env = if node_map_opt.is_none() && file_offset == 0 { env } else { env.into_iter().map(|(k, v)| (k, remap_value(v, &map_node, remap_scope))).collect() };
            let site = site.map(|(sc, d)| (remap_scope(sc), d));
            let key = (name.clone(), format!("{env:?}"), site, swaps.clone());
            self.built.insert(key, made.clone());
            if let Some(par) = self.par.as_mut().filter(|p| p.track) {
                par.built_args.push(((name, env, site, swaps), made));
            }
        }

        // 9. Remap `ext` (`dynamics::gravity` and `mass::mass` `PublishedMass`), `solves`, `published`,
        //    `requires`, `claim_declarations`, `asserts`, `rated`, `conditions`, and auxiliary maps.
        let ext_offset = self.ext.len();
        for mut e in child.ext {
            e.scope = remap_scope(e.scope);
            e.reads.fields = e.reads.fields.into_iter().map(&map_node).collect();
            e.reads.own_clock = e.reads.own_clock.into_iter().map(&map_node).collect();
            e.reads.worst = e.reads.worst.into_iter().map(&map_node).collect();
            e.reads.forms = e.reads.forms.into_iter().map(|fi| fi + ext_offset).collect();
            if e.package == "mass"
                && e.head == "mass"
                && let Some(pm) = e.downcast::<crate::materials::PublishedMass>()
            {
                e.form = Arc::new(pm.remap(&param_map, &map_node));
            }
            self.ext.push(e);
        }
        if !child.solves.is_empty() {
            for mut s in child.solves {
                s.ext += ext_offset;
                s.owns = s.owns.into_iter().map(|k| param_map[k]).collect();
                s.reads = s.reads.into_iter().map(|k| param_map[k]).collect();
                self.solves.push(s);
            }
            *self.follow.borrow_mut() = None;
        }
        for (k, what) in child.published {
            self.published.push((param_map[k], what));
        }
        self.requires.extend(child.requires);
        self.claim_declarations.extend(child.claim_declarations);
        let assert_offset = self.asserts.len();
        for mut a in child.asserts {
            a.scope = remap_scope(a.scope);
            a.claim = remap_claim(a.claim, &map_node, &map_xf);
            a.bound = a.bound.map(map_node);
            a.terms = a.terms.into_iter().map(|(n, id)| (n, map_node(id))).collect();
            a.fixed = a.fixed.into_iter().map(|k| param_map[k]).collect();
            self.asserts.push(a);
        }
        for (ai, drive, lo, hi, turn) in child.rated {
            self.rated.push((ai + assert_offset, map_node(drive), map_node(lo), map_node(hi), turn));
        }
        for mut c in child.conditions {
            c.len2 = map_node(c.len2);
            self.conditions.push(c);
        }
        for mut ch in child.checks {
            ch.test = match ch.test {
                check::Test::Value { e, cmp, v } => check::Test::Value { e: map_node(e), cmp, v: map_node(v) },
                check::Test::PathThickness { pts, v } => check::Test::PathThickness { pts: pts.into_iter().map(|p| p.map(&map_node)).collect(), v: map_node(v) },
                check::Test::Offset { f, d, out, exact } => check::Test::Offset { f: map_node(f), d: map_node(d), out: map_node(out), exact },
            };
            self.checks.push(ch);
        }
        for (tag, ids) in child.checks_seen {
            if ids.iter().all(|&id| is_mapped(&node_map_opt, id)) {
                self.checks_seen.insert((tag, ids.into_iter().map(&map_node).collect()));
            }
        }
        for mut mg in child.magnitudes {
            mg.remap(map_node);
            self.magnitudes.push(mg);
        }
        for (k, p) in child.placed {
            if is_mapped(&node_map_opt, k) {
                self.placed.insert(map_node(k), Placed { shape: map_node(p.shape), at: map_xf(p.at) });
            }
        }
        for (k, v) in child.placed_labels {
            if is_mapped(&node_map_opt, k) {
                self.placed_labels.entry(map_node(k)).or_insert(v);
            }
        }
        for ((a, b), c) in child.frame_offsets {
            if xf_mapped(&node_map_opt, &a) && xf_mapped(&node_map_opt, &b) && xf_mapped(&node_map_opt, &c) {
                self.frame_offsets.insert((map_xf(a), map_xf(b)), map_xf(c));
            }
        }
        for (res, (parent, step)) in child.frame_steps {
            if xf_mapped(&node_map_opt, &res) && xf_mapped(&node_map_opt, &parent) && xf_mapped(&node_map_opt, &step) {
                self.frame_steps.entry(map_xf(res)).or_insert((map_xf(parent), map_xf(step)));
            }
        }
        for (r, lens) in child.axes_lengths {
            if r.iter().flatten().all(|&id| is_mapped(&node_map_opt, id)) && lens.iter().all(|&id| is_mapped(&node_map_opt, id)) {
                self.axes_lengths.insert(r.map(|row| row.map(&map_node)), lens.map(&map_node));
            }
        }
        for (k, pts) in child.sheet_polygons {
            if is_mapped(&node_map_opt, k) {
                self.sheet_polygons.entry(map_node(k)).or_insert(pts);
            }
        }
        for (w, (f, xyz)) in child.warps {
            if is_mapped(&node_map_opt, w) && is_mapped(&node_map_opt, f) && xyz.iter().all(|&id| is_mapped(&node_map_opt, id)) {
                self.warps.entry(map_node(w)).or_insert((map_node(f), xyz.map(&map_node)));
            }
        }
        for (f, w) in child.warped {
            if is_mapped(&node_map_opt, f) && is_mapped(&node_map_opt, w) {
                self.warped.push((map_node(f), map_node(w)));
            }
        }
        for ((n, bits), v) in child.value_bounds {
            if is_mapped(&node_map_opt, n) && is_mapped(&node_map_opt, v) {
                self.value_bounds.insert((map_node(n), bits), map_node(v));
            }
        }
        if let (Some(dst), Some(src)) = (&mut self.construction, child.construction.take()) {
            if adopt_graph && dst.is_empty() {
                *dst = src;
            } else {
                dst.merge_from(*src, &map_node, &|id| is_mapped(&node_map_opt, id));
            }
        }
        for w in child.load_warnings {
            self.warn_once(w);
        }
        self.defined.extend(child.defined);
        for (k, (fi, site)) in child.namespaces {
            self.namespaces.insert(k, (remap_file(fi as u32) as usize, site));
        }

        // 10. Propagate `par` json reads and `drawing` flags, and register `child`'s root in
        //     `self.drawing.imported` so duplicate sibling imports alias cleanly in drawing mode.
        if let Some(par) = self.par.as_mut().filter(|p| p.track) {
            for jr in kept_json_reads {
                let Some(nf_start) = old_f_to_new.get(jr.files.start).copied().flatten() else { continue };
                let Some(nf_last) = jr.files.end.checked_sub(1).and_then(|i| old_f_to_new.get(i).copied().flatten()) else { continue };
                let ns = jr.source.and_then(|si| old_s_to_new.get(si).copied().flatten());
                par.json_reads.push(drawing::JsonRead { path: jr.path, canon: jr.canon, files: nf_start..(nf_last + 1), source: ns, member: jr.member });
            }
        }
        // Register root namespace and run `import_sets` + binding/object export (exact `top.rs:87-116`).
        self.namespaces.insert((prep.canon.clone(), Some(prep.full_ns.clone())), (root_file_id, format!("{}:{}", self.file, prep.line)));
        for (v, at) in &prep.given {
            self.import_sets(root_file_id, v, at, &prep.raw_path, None)?;
        }
        if let Some(child_draw) = child_draw {
            if let Some(draw) = &mut self.drawing {
                draw.deferred |= child_draw.deferred;
                draw.deferred_relate |= child_draw.deferred_relate;
                draw.deferred_joint_clause |= child_draw.deferred_joint_clause;
                draw.deferred_mass |= child_draw.deferred_mass;
                draw.deferred_limits |= child_draw.deferred_limits;
                draw.relations_asked |= child_draw.relations_asked;
            }
            // Cache this root file (and its sub-imports) in `self.drawing.imported` so duplicate
            // sibling imports alias cleanly without re-evaluating (same rules as `drawing.rs:108-149`).
            let orig_map = self.merge_drawing_imports(&child_draw.imported, &child_draw.original, file_offset, bodies_start, assemblies_start);
            let content = Doc::content_key(prep.src.as_bytes());
            let direct_family_read = self.files[root_file_id].member.is_none() && self.files[root_file_id].members_read;
            let cacheable_reads = !direct_family_read
                && self.files_read[files_read_start..].iter().all(|(p, h)| {
                    h.is_none()
                        || p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ink"))
                        || p.file_name().and_then(|n| n.to_str()) == Some(family::INDEX)
                        || self.json.contains_key(&canonical(p))
                });
            if cacheable_reads && let Some(forms_arc) = self.parsed.get(&content).cloned().or_else(|| crate::load::parsed_cached(content)) {
                self.record_drawing_import(
                    root_file_id as u32,
                    &forms_arc,
                    &prep.dir,
                    content,
                    bodies_start..bodies_end,
                    assemblies_start..assemblies_end,
                    &child_draw.dependencies,
                    &orig_map,
                    file_offset,
                );
            }
        }
        self.import_names(root_file_id, Some(&prep.as_name));
        let _ = form;
        Ok(())
    }

    /// Fast-path for a leading bare library import (e.g. `(import "frc-structure.ink")` or
    /// `(import "fastener.ink")`) inside a parallel import worker. Evaluates the pure library
    /// once per load via `ParCache` and splices it into `self` with zero graph node remapping.
    pub(super) fn try_splice_lib_template(&mut self, path: &Path, canon: &Path, dir: &Path, ns: Option<&str>, line: u32) -> Option<usize> {
        if self.import_depth == 0 || self.scope.file != 1 || self.files.len() != 2 || self.par.as_ref().is_some_and(|p| p.preadopted) {
            return None;
        }
        let cache = self.par.as_ref()?.cache.clone()?;
        let is_drawing = self.drawing.is_some();
        let was_std = self.std_imported;
        let std_defs = if was_std { std_def_count(self.registry, is_drawing) } else { 0 };
        if !self.params.is_empty()
            || !self.bodies.is_empty()
            || !self.assemblies.is_empty()
            || !self.asserts.is_empty()
            || !self.requires.is_empty()
            || !self.ext.is_empty()
            || !self.checks.is_empty()
            || !self.magnitudes.is_empty()
            || !self.conditions.is_empty()
            || !self.placed.is_empty()
            || !self.warps.is_empty()
            || !self.axes_lengths.is_empty()
            || !self.value_bounds.is_empty()
            || !self.texts.is_empty()
            || !self.built.is_empty()
            || !self.sheet_defs.is_empty()
            || !self.json.is_empty()
            || self.construction.as_ref().is_some_and(|c| !c.is_empty())
            || self.defs.len() != std_defs
            || !self.files[1].bindings.is_empty()
            || !self.files[1].objects.is_empty()
        {
            return None;
        }
        let record_construction = self.construction.is_some();
        let key: LibKey = (canon.to_path_buf(), path.to_path_buf(), dir.to_path_buf(), was_std, is_drawing, record_construction, self.registry as *const Registry as usize);
        let tmpl: Arc<LibTemplate> = {
            let mut guard = cache.libs.lock().unwrap_or_else(|e| e.into_inner());
            match guard.get(&key) {
                Some(LibSlot::Ready(Some(t))) => Arc::clone(t),
                Some(LibSlot::Ready(None)) | Some(LibSlot::Building) => return None,
                None => {
                    guard.insert(key.clone(), LibSlot::Building);
                    drop(guard);
                    let registry = self.registry;
                    let built = self.source.as_ref().and_then(|from| build_lib_template(registry, path, dir, was_std, is_drawing, record_construction, from));
                    let ret = built.clone();
                    cache.libs.lock().unwrap_or_else(|e| e.into_inner()).insert(key, LibSlot::Ready(built));
                    ret?
                }
            }
        };

        // Reject if any transitive file of the library would cycle with an active caller.
        if tmpl.files.iter().skip(1).any(|f| self.running.iter().any(|&r| self.files[r as usize].path == f.path)) {
            return None;
        }

        let std_hash = std_source_hash();
        let prefix = |name: &str| match ns {
            Some(p) => format!("{p}.{name}"),
            None => name.to_string(),
        };
        let join_ns = |sub: Option<&str>| match (ns, sub) {
            (Some(a), Some(b)) => Some(format!("{a}.{b}")),
            (Some(a), None) => Some(a.to_string()),
            (None, b) => b.map(str::to_owned),
        };
        let remap_file = |f: u32| if f == 0 { 0 } else { f + 1 };
        let remap_scope = |s: Scope| Scope { file: remap_file(s.file) };

        // Adopt template graph directly (zero node remapping; pure libraries have ~270 nodes).
        self.g = tmpl.g.clone();
        self.xyz_read.clear();
        self.route_tapes.clear();
        self.route_fps.1.clear();
        self.lowered.clear();
        self.placed_fields.clear();
        self.shape_of.clear();
        self.params_of.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        if tmpl.std_imported {
            self.std_imported = true;
            self.files[0] = Arc::clone(&tmpl.files[0]);
        }

        // Append sources_read / files_read / lookups / json / parsed with exact index tracking.
        let mut std_skipped = false;
        let mut old_s_to_new: Vec<Option<usize>> = vec![None; tmpl.sources_read.len()];
        let mut old_f_to_new: Vec<Option<usize>> = vec![None; tmpl.files_read.len()];
        for (idx, &s) in tmpl.sources_read.iter().enumerate() {
            if was_std && !std_skipped && s == std_hash {
                std_skipped = true;
                continue;
            }
            old_s_to_new[idx] = Some(self.sources_read.len());
            self.sources_read.push(s);
        }
        for (idx, f) in tmpl.files_read.iter().enumerate() {
            old_f_to_new[idx] = Some(self.files_read.len());
            self.files_read.push(f.clone());
        }
        for l in &tmpl.lookups {
            self.lookups.push(l.clone());
        }
        for (k, v) in &tmpl.json {
            self.json.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &tmpl.json_by_loc {
            self.json_by_loc.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &tmpl.parsed {
            self.parsed.entry(*k).or_insert_with(|| Arc::clone(v));
        }
        for w in &tmpl.load_warnings {
            self.warn_once(w.clone());
        }

        // Copy `defs` preserving exact indices (so all `BoundName::Def(i)` remain identical).
        let mut std_def_indices: HashSet<usize> = HashSet::new();
        if tmpl.std_imported {
            for b in tmpl.files[0].bindings.values() {
                if let Some(ci) = b.def() {
                    std_def_indices.insert(ci);
                }
            }
        }
        self.defs.clear();
        self.defs.reserve(tmpl.defs.len());
        for (ci, (name, val)) in tmpl.defs.iter().enumerate() {
            if std_def_indices.contains(&ci) {
                self.defs.push((name.clone(), val.clone()));
            } else {
                self.defs.push((prefix(name), remap_value(val.clone(), &|id| id, remap_scope)));
            }
        }

        // Copy `files[1..]` shifted by +1 (lib lands at index 2, its imports at 3..).
        for sf_arc in tmpl.files.iter().skip(1) {
            let mut sf = (**sf_arc).clone();
            sf.ns = join_ns(sf.ns.as_deref());
            for b in sf.bindings.values_mut() {
                b.file = remap_file(b.file);
                if let BoundName::Function(f) = &b.value
                    && f.scope.file != 0
                {
                    b.value =
                        BoundName::Function(Arc::new(FnDef { scope: remap_scope(f.scope), params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: f.file.clone() }));
                }
            }
            for o in sf.objects.values_mut() {
                *o = prefix(o);
            }
            self.files.push(Arc::new(sf));
        }

        for (name, &(f, ln)) in &tmpl.origin {
            if f == 0 {
                self.origin.entry(name.clone()).or_insert((0, ln));
            } else {
                self.origin.insert(prefix(name), (remap_file(f), ln));
            }
        }
        for (name, f) in &tmpl.fns {
            if f.scope.file == 0 {
                self.fns.entry(name.clone()).or_insert_with(|| Arc::clone(f));
            } else {
                self.fns.insert(prefix(name), Arc::new(FnDef { scope: remap_scope(f.scope), params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: f.file.clone() }));
            }
        }
        for (name, d) in &tmpl.arg_defs {
            self.arg_defs.insert(prefix(name), Arc::new(ArgDef { params: d.params.clone(), clauses: d.clauses.clone(), file: d.file.clone(), scope: remap_scope(d.scope) }));
        }
        for name in &tmpl.defined {
            if tmpl.origin.get(name).is_some_and(|&(f, _)| f == 0) {
                if !was_std {
                    self.defined.push(name.clone());
                }
            } else {
                self.defined.push(prefix(name));
            }
        }
        for ((p, sub_ns), &(fi, ref site)) in &tmpl.namespaces {
            self.namespaces.insert((p.clone(), join_ns(sub_ns.as_deref())), (remap_file(fi as u32) as usize, site.clone()));
        }
        self.namespaces.insert((canon.to_path_buf(), ns.map(str::to_owned)), (2, format!("{}:{}", self.file, line)));

        if let Some(par) = self.par.as_mut().filter(|p| p.track) {
            for jr in &tmpl.json_reads {
                let Some(nf_start) = old_f_to_new.get(jr.files.start).copied().flatten() else { continue };
                let Some(nf_last) = jr.files.end.checked_sub(1).and_then(|i| old_f_to_new.get(i).copied().flatten()) else { continue };
                let ns_idx = jr.source.and_then(|si| old_s_to_new.get(si).copied().flatten());
                par.json_reads.push(drawing::JsonRead { path: jr.path.clone(), canon: jr.canon.clone(), files: nf_start..(nf_last + 1), source: ns_idx, member: jr.member });
            }
        }
        if let Some(dst_draw) = &mut self.drawing {
            dst_draw.deferred |= tmpl.deferred;
            dst_draw.deferred_relate |= tmpl.deferred_relate;
            dst_draw.deferred_joint_clause |= tmpl.deferred_joint_clause;
            dst_draw.deferred_mass |= tmpl.deferred_mass;
            dst_draw.deferred_limits |= tmpl.deferred_limits;
            dst_draw.relations_asked |= tmpl.relations_asked;
        }
        if self.drawing.is_some() {
            let orig_map = self.merge_drawing_imports(&tmpl.imported, &tmpl.original, 1, 0, 0);
            if let Some(forms_arc) = self.parsed.get(&tmpl.root_content).cloned().or_else(|| crate::load::parsed_cached(tmpl.root_content)) {
                let direct_family_read = self.files[2].member.is_none() && self.files[2].members_read;
                let cacheable_reads = !direct_family_read
                    && tmpl.files_read.iter().all(|(p, h)| {
                        h.is_none()
                            || p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ink"))
                            || p.file_name().and_then(|n| n.to_str()) == Some(family::INDEX)
                            || self.json.contains_key(&canonical(p))
                    });
                if cacheable_reads {
                    self.record_drawing_import(2, &forms_arc, dir, tmpl.root_content, 0..0, 0..0, &tmpl.dependencies, &orig_map, 1);
                }
            }
        }
        Some(2)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_lib_template(registry: &'static Registry, path: &Path, dir: &Path, was_std: bool, is_drawing: bool, record_construction: bool, from: &Origin) -> Option<Arc<LibTemplate>> {
    let src = load::read_source(path)?;
    let root_content = Doc::content_key(src.as_bytes());
    let _dirs = crate::load::ImportDirs::set(&from.import_dirs, from.project.as_ref());
    let mut doc = if was_std {
        std_template(registry, is_drawing)
    } else {
        let mut d = Doc::empty(registry);
        if is_drawing {
            d.drawing = Some(Default::default());
        }
        d
    };
    if record_construction {
        doc.construction = Some(Box::new(construction::Recorder::default()));
    }
    doc.par = Some(ParState { cache: None, no_par_import: true, track: true, ..Default::default() });
    doc.source = Some(from.importing(&shown(path), path, dir));
    let base_tags = doc.g.tag_names.len();
    doc.run_source_as(&src, &shown(path), Some(path), dir, None, Vec::new()).ok()?;
    if !doc.refused.is_empty()
        || can_merge_reason(&doc).is_some()
        || doc.g.tag_names.len() > base_tags
        || !doc.bodies.is_empty()
        || !doc.assemblies.is_empty()
        || !doc.params.is_empty()
        || !doc.texts.is_empty()
        || !doc.asserts.is_empty()
        || !doc.requires.is_empty()
        || !doc.ext.is_empty()
        || !doc.checks.is_empty()
        || !doc.magnitudes.is_empty()
        || !doc.conditions.is_empty()
        || !doc.placed.is_empty()
        || !doc.warps.is_empty()
        || !doc.axes_lengths.is_empty()
        || !doc.value_bounds.is_empty()
        || !doc.built.is_empty()
        || !doc.sheet_defs.is_empty()
        || doc.construction.as_ref().is_some_and(|c| !c.is_empty())
    {
        return None;
    }
    let draw = doc.drawing.take().unwrap_or_default();
    let par = doc.par.take().unwrap_or_default();
    Some(Arc::new(LibTemplate {
        g: doc.g,
        std_imported: doc.std_imported,
        files: doc.files,
        sources_read: doc.sources_read,
        files_read: doc.files_read,
        lookups: doc.lookups,
        json: doc.json,
        json_by_loc: doc.json_by_loc,
        parsed: doc.parsed,
        load_warnings: doc.load_warnings,
        defs: doc.defs,
        origin: doc.origin,
        fns: doc.fns,
        arg_defs: doc.arg_defs,
        defined: doc.defined,
        namespaces: doc.namespaces,
        deferred: draw.deferred,
        deferred_relate: draw.deferred_relate,
        deferred_joint_clause: draw.deferred_joint_clause,
        deferred_mass: draw.deferred_mass,
        deferred_limits: draw.deferred_limits,
        relations_asked: draw.relations_asked,
        json_reads: par.json_reads,
        imported: draw.imported,
        original: draw.original,
        dependencies: draw.dependencies,
        root_content,
    }))
}

fn can_merge_reason(child: &Doc) -> Option<&'static str> {
    if child.holds_source {
        return Some("holds_source");
    }
    if child.wild_written.is_some() {
        return Some("wild_written");
    }
    if child.g.wild().is_some() {
        return Some("g.wild");
    }
    if child.g.has_speed_reads() {
        return Some("has_speed_reads");
    }
    if child.t_span.is_some() {
        return Some("t_span");
    }
    if child.bound.is_some() {
        return Some("bound");
    }
    if child.unsolved.is_some() {
        return Some("unsolved");
    }
    if !child.unsolved_t.is_empty() {
        return Some("unsolved_t");
    }
    // Its sweep, if any, is by the root's names.
    if !child.cabled.borrow().is_empty() {
        return Some("cabled");
    }
    if !child.ranged.is_empty() {
        return Some("ranged");
    }
    if !child.coords.is_empty() {
        return Some("coords");
    }
    if !child.coordinate_params.is_empty() {
        return Some("coordinate_params");
    }
    if !child.wanted.is_empty() {
        return Some("wanted");
    }
    if !child.solved_params.is_empty() {
        return Some("solved_params");
    }
    if !child.held.is_empty() {
        return Some("held");
    }
    if !child.dropped_limits.is_empty() {
        return Some("dropped_limits");
    }
    if !child.found_from.is_empty() {
        return Some("found_from");
    }
    if !child.solved.is_empty() {
        return Some("solved");
    }
    if !child.fonts.files.is_empty() {
        return Some("fonts");
    }
    for e in &child.ext {
        let ok = (e.package == "dynamics" && e.head == "gravity")
            || (e.package == "mass" && e.head == "mass" && e.downcast::<crate::materials::PublishedMass>().is_some_and(crate::materials::PublishedMass::can_remap));
        if !ok {
            return Some("ext");
        }
    }
    for s in &child.solves {
        let e = &child.ext[s.ext];
        if !(s.on_demand && s.reads.is_empty() && e.package == "mass" && e.head == "mass") {
            return Some("solves");
        }
    }
    if child.assemblies.iter().any(|a| {
        !a.clauses.is_empty()
            || a.instances.iter().any(|i| i.joint.as_ref().is_some_and(|j| !j.clauses.is_empty()))
            || a.relations.iter().any(|r| r.kind.as_ref().is_some_and(|k| !k.clauses.is_empty()))
    }) {
        return Some("owned_clauses");
    }
    for node in &child.g.nodes {
        match *node {
            graph::Node::Read(..) => return Some("node_read"),
            graph::Node::Deriv(..) => return Some("node_deriv"),
            graph::Node::Grid(_, m, _) if m != 0 => return Some("node_grid_m"),
            graph::Node::Lipschitz(_, k, _) if child.g.depends_on_spatial(k) => return Some("node_lip_spatial"),
            _ => {}
        }
    }
    None
}

fn is_mapped(map: &Option<Vec<NodeId>>, id: NodeId) -> bool {
    match map {
        None => true,
        Some(m) => m.get(id as usize).copied().is_some_and(|v| v != u32::MAX),
    }
}

fn xf_mapped(map: &Option<Vec<NodeId>>, xf: &Xf) -> bool {
    xf.r.iter().flatten().chain(&xf.t).all(|&id| is_mapped(map, id))
}

fn push_xf(roots: &mut Vec<NodeId>, xf: &Xf) {
    roots.extend(xf.r.iter().flatten().copied());
    roots.extend(xf.t.iter().copied());
}

fn push_value(roots: &mut Vec<NodeId>, v: &Value) {
    match v {
        Value::Field(n, _) => roots.push(*n),
        Value::Point(p) => roots.extend(*p),
        Value::Print(pr) => roots.extend(pr.nodes()),
        Value::Frame(xf, _) => push_xf(roots, xf),
        Value::Vec(xs) => xs.iter().for_each(|x| push_value(roots, x)),
        Value::Fn(Callable::Closure(c)) => c.env.iter().for_each(|(_, x)| push_value(roots, x)),
        Value::Relation(r) => {
            roots.extend(r.fields());
            r.data.iter().for_each(|(_, x)| push_value(roots, x));
        }
        Value::Str(_) | Value::Data(_) | Value::Fn(_) => {}
    }
}

fn push_claim(roots: &mut Vec<NodeId>, c: &Claim) {
    match c {
        Claim::Empty(a) | Claim::Value(a, ..) => roots.push(*a),
        Claim::Print(pr) => roots.extend(pr.nodes()),
        Claim::Disjoint(a, b) | Claim::Subset(a, b) | Claim::Range(a, b) | Claim::Overlaps(a, b) | Claim::Touches(a, b) | Claim::Clearance(a, b, _) => {
            roots.extend([*a, *b]);
        }
        Claim::Point { f, at, .. } => {
            roots.push(*f);
            roots.extend(*at);
        }
        Claim::Metric { .. } => {}
        Claim::Integral { parts, frames, .. } => {
            for (s, ws) in parts {
                roots.push(*s);
                roots.extend(ws);
            }
            for f in frames.iter().flatten() {
                roots.push(f.shape);
                push_xf(roots, &f.at);
            }
        }
        Claim::Mean { parts, frames, .. } => {
            for (s, v, ws) in parts {
                roots.extend([*s, *v]);
                roots.extend(ws);
            }
            for f in frames.iter().flatten() {
                roots.push(f.shape);
                push_xf(roots, &f.at);
            }
        }
    }
}

fn collect_child_roots(child: &Doc, child_par: &ParState) -> Vec<NodeId> {
    let mut roots = Vec::new();
    for (_, v) in &child.defs {
        push_value(&mut roots, v);
    }
    for ns in child.sheet_defs.values() {
        if let Some(sheet) = &ns.value {
            for v in sheet.iter() {
                push_value(&mut roots, v);
            }
        }
    }
    for b in &child.bodies {
        roots.push(b.shape);
        for (_, xf) in &b.frames {
            push_xf(&mut roots, xf);
        }
        for (_, a, c) in &b.marks {
            roots.extend([*a, *c]);
        }
        for fb in &b.flat_bends {
            roots.extend([fb.angle_deg, fb.inside_radius]);
        }
        for (_, v) in b.attrs.iter() {
            push_value(&mut roots, v);
        }
        if let Some(sheet) = &b.sheet {
            for v in sheet.iter() {
                push_value(&mut roots, v);
            }
        }
    }
    for a in &child.assemblies {
        roots.extend(&a.coordinate_inputs);
        for (_, xf) in &a.frames {
            push_xf(&mut roots, xf);
        }
        if let Some(m) = &a.mass {
            roots.push(m.mass);
            if let Some(d) = m.density {
                roots.push(d);
            }
        }
        for inst in &a.instances {
            push_xf(&mut roots, &inst.at);
            for f in &inst.facts {
                roots.push(f.value);
            }
            if let Some(j) = &inst.joint {
                push_xf(&mut roots, &j.anchor);
                push_xf(&mut roots, &j.below);
                push_xf(&mut roots, &j.motion);
                roots.push(j.drive);
                if let Some((lo, hi)) = j.limits {
                    roots.extend([lo, hi]);
                }
                if let Some((lo, hi)) = j.speed_limits {
                    roots.extend([lo, hi]);
                }
            }
        }
        for rel in &a.relations {
            if let Some(z) = rel.zone {
                roots.push(z.a);
                if let Some(b) = z.b {
                    roots.push(b);
                }
            }
            if let Some(k) = &rel.kind {
                for (_, v) in &k.data {
                    push_value(&mut roots, v);
                }
            }
        }
    }
    for ((_, env, _, _), _) in &child_par.built_args {
        for (_, v) in env {
            push_value(&mut roots, v);
        }
    }
    for e in &child.ext {
        roots.extend(&e.reads.fields);
        roots.extend(&e.reads.own_clock);
        roots.extend(&e.reads.worst);
    }
    for a in &child.asserts {
        push_claim(&mut roots, &a.claim);
        if let Some(b) = a.bound {
            roots.push(b);
        }
        for (_, id) in &a.terms {
            roots.push(*id);
        }
    }
    for &(_, drive, lo, hi, _) in &child.rated {
        roots.extend([drive, lo, hi]);
    }
    for c in &child.conditions {
        roots.push(c.len2);
    }
    for ch in &child.checks {
        match &ch.test {
            check::Test::Value { e, v, .. } => roots.extend([*e, *v]),
            check::Test::PathThickness { pts, v } => {
                for p in pts {
                    roots.extend(*p);
                }
                roots.push(*v);
            }
            check::Test::Offset { f, d, out, .. } => roots.extend([*f, *d, *out]),
        }
    }
    for mg in &child.magnitudes {
        mg.push_nodes(&mut roots);
    }
    if let Some(rec) = &child.construction {
        rec.collect_roots(&mut roots);
    }
    roots
}

#[allow(clippy::too_many_arguments)]
fn copy_reachable_graph(
    src: &Graph,
    dst: &mut Graph,
    roots: &[NodeId],
    param_map: &[usize],
    warps: &HashMap<NodeId, (NodeId, [NodeId; 3])>,
    placed: &HashMap<NodeId, Placed>,
    axes_lengths: &HashMap<[[NodeId; 3]; 3], [NodeId; 2]>,
    value_bounds: &HashMap<(NodeId, u64), NodeId>,
) -> Result<Vec<NodeId>, ()> {
    let n = src.nodes.len();
    let mut reach = vec![false; n];
    // `Graph::intern` strips `REAL` from constants inside any non-fixed expression, so only
    // constants referenced directly as roots, in auxiliary maps, inside `Node::Real`, or by a
    // `fixed_scalar` parent can ever carry a `RealConstant`. Tracking `need_real` skips the
    // expensive `Ratio::of_f64` inside `src.real_value` on >99% of spatial SDF constants.
    let mut need_real = vec![false; n];
    for &r in roots {
        if (r as usize) < n {
            need_real[r as usize] = true;
        }
    }
    let mut stack: Vec<NodeId> = roots.to_vec();
    // Follow auxiliary maps lazily whenever a mapped key becomes reachable.
    let mut vb_by_node: FxMap<NodeId, Vec<NodeId>> = FxMap::default();
    if !value_bounds.is_empty() {
        for (&(k, _), &v) in value_bounds {
            vb_by_node.entry(k).or_default().push(v);
        }
    }
    while let Some(id) = stack.pop() {
        let idx = id as usize;
        if idx >= n || reach[idx] {
            continue;
        }
        reach[idx] = true;
        let node = src.nodes[idx];
        let (ch, k) = node.children();
        let fixed_parent = src.fixed_scalar(id);
        for &c in &ch[..k] {
            if fixed_parent && (c as usize) < n {
                need_real[c as usize] = true;
            }
            stack.push(c);
        }
        match node {
            graph::Node::Real(a) if (a as usize) < n => {
                need_real[a as usize] = true;
            }
            graph::Node::CornerReach(ci, ..) => {
                let (ca, cb) = src.corners[ci as usize];
                stack.extend([ca, cb]);
            }
            graph::Node::Within(..) => {
                if let graph::Node::Bin(_, a, b) = src.construction(id) {
                    let unwrap_real = |x: NodeId| match src.nodes[x as usize] {
                        graph::Node::Real(inner) => inner,
                        _ => x,
                    };
                    stack.push(unwrap_real(a));
                    stack.push(unwrap_real(b));
                }
            }
            _ => {}
        }
        if let Some(&(orig, xyz)) = warps.get(&id) {
            for &x in std::iter::once(&orig).chain(&xyz) {
                if (x as usize) < n {
                    need_real[x as usize] = true;
                }
                stack.push(x);
            }
        }
        if let Some(p) = placed.get(&id) {
            for x in std::iter::once(p.shape).chain(p.at.r.iter().flatten().copied()).chain(p.at.t) {
                if (x as usize) < n {
                    need_real[x as usize] = true;
                }
                stack.push(x);
            }
        }
        if let Some(vs) = vb_by_node.get(&id) {
            for &v in vs {
                if (v as usize) < n {
                    need_real[v as usize] = true;
                }
                stack.push(v);
            }
        }
    }
    // Include `axes_lengths` values whenever all 9 matrix entries are reachable.
    for (r, lens) in axes_lengths {
        if r.iter().flatten().all(|&id| reach[id as usize]) {
            for &id in lens {
                if (id as usize) < n {
                    need_real[id as usize] = true;
                }
                if !reach[id as usize] {
                    stack.push(id);
                }
            }
        }
    }
    while let Some(id) = stack.pop() {
        let idx = id as usize;
        if idx >= n || reach[idx] {
            continue;
        }
        reach[idx] = true;
        let (ch, k) = src.nodes[idx].children();
        let fixed_parent = src.fixed_scalar(id);
        for &c in &ch[..k] {
            if fixed_parent && (c as usize) < n {
                need_real[c as usize] = true;
            }
            stack.push(c);
        }
    }

    let mut map = vec![u32::MAX; n];
    let mut dst_xyz: Option<[NodeId; 3]> = None;
    let mut dst_exact_zero: Option<NodeId> = None;
    let mut sentinels: Option<[NodeId; 4]> = None;
    let mut get_xyz = |dst: &mut Graph| *dst_xyz.get_or_insert_with(|| [dst.var(Var::X), dst.var(Var::Y), dst.var(Var::Z)]);
    let mut get_exact_zero = |dst: &mut Graph| {
        *dst_exact_zero.get_or_insert_with(|| {
            let x = dst.var(Var::X);
            dst.sub(x, x)
        })
    };
    let mut get_sentinels = |dst: &mut Graph| {
        *sentinels.get_or_insert_with(|| {
            // Use pure `t`-derived expressions with zero `MotionRead`s so `replace_equal`'s
            // `keeping_inputs(value, &[value, root])` never pollutes `value` with sentinel params.
            let t = dst.var(Var::T);
            [dst.un(UnOp::Sin, t), dst.un(UnOp::Cos, t), dst.un(UnOp::Exp, t), dst.un(UnOp::Abs, t)]
        })
    };
    let src_no_wild = src.wild().is_none();
    let mut rep: std::collections::HashMap<NodeId, NodeId> = std::collections::HashMap::with_capacity(8);

    for id in 0..n {
        if !reach[id] {
            continue;
        }
        let nid = id as NodeId;
        let mut new_id = match src.nodes[id] {
            graph::Node::Const(v) => {
                if src.is_exact(nid) {
                    let z = get_exact_zero(dst);
                    if v == 0.0 {
                        z
                    } else {
                        let c = dst.constant(v);
                        dst.add(z, c)
                    }
                } else {
                    let plain = if src_no_wild && ink_core::graph::wild(v) { dst.own(v) } else { dst.constant(v) };
                    if need_real[id]
                        && let Some(exact) = src.real_value(nid)
                    {
                        if exact.band.lo == v && exact.band.hi == v {
                            plain
                        } else if src.motion_sensitive_fractions(&[nid])
                            && let Some(r) = exact.ratio
                        {
                            let (rn, rd) = (dst.constant(r.n as f64), dst.constant(r.d as f64));
                            dst.bin(BinOp::Div, rn, rd)
                        } else {
                            dst.real_constant(plain, exact)
                        }
                    } else {
                        plain
                    }
                }
            }
            graph::Node::Var(v) => match v {
                Var::Param(k) => dst.var(Var::Param(param_map[k as usize] as u32)),
                other => dst.var(other),
            },
            graph::Node::Un(op, a) => dst.un(op, map[a as usize]),
            graph::Node::Bin(op, a, b) => {
                let (mut ma, mut mb) = (map[a as usize], map[b as usize]);
                if !(dst.fixed_scalar(ma) && dst.fixed_scalar(mb)) {
                    let guard = |dst: &mut Graph, n: NodeId, vals: &[f64]| -> NodeId {
                        if let Some(v) = dst.constant_value(n)
                            && vals.contains(&v)
                            && !dst.is_exact(n)
                        {
                            let eps = if v == 0.0 { f64::MIN_POSITIVE } else { v.abs() * 1e-15 };
                            let exact = ink_core::exact::Exact { ratio: None, band: ink_core::interval::I::new(v - eps, v + eps) };
                            dst.real_constant(n, exact)
                        } else {
                            n
                        }
                    };
                    match op {
                        BinOp::Add | BinOp::Sub => {
                            ma = guard(dst, ma, &[0.0]);
                            mb = guard(dst, mb, &[0.0]);
                        }
                        BinOp::Mul => {
                            ma = guard(dst, ma, &[0.0, 1.0, -1.0]);
                            mb = guard(dst, mb, &[0.0, 1.0, -1.0]);
                        }
                        BinOp::Div => {
                            mb = guard(dst, mb, &[1.0]);
                        }
                        BinOp::Pow => {
                            mb = guard(dst, mb, &[1.0, 2.0]);
                        }
                        _ => {}
                    }
                }
                dst.bin(op, ma, mb)
            }
            graph::Node::Select(c, a, b) => dst.select(map[c as usize], map[a as usize], map[b as usize]),
            graph::Node::Tag(t, a) => {
                let name = &src.tag_names[t as usize];
                if src.opaque.contains(&t) { dst.tag_opaque(name, map[a as usize]) } else { dst.tag(name, map[a as usize]) }
            }
            graph::Node::Grid(gi, 0, c) => dst.grid(src.grids[gi as usize].clone(), c.map(|x| map[x as usize])),
            graph::Node::Lipschitz(a, k, f) => {
                let graph::Node::Frame(fc) = src.nodes[f as usize] else { return Err(()) };
                let (ma, mk, mfc) = (map[a as usize], map[k as usize], fc.map(|x| map[x as usize]));
                let xyz = get_xyz(dst);
                if mfc == xyz {
                    dst.lipschitz(ma, mk)
                } else {
                    let [p0, p1, ..] = get_sentinels(dst);
                    let base = dst.lipschitz(p0, p1);
                    rep.clear();
                    rep.insert(p0, ma);
                    rep.insert(p1, mk);
                    rep.insert(xyz[0], mfc[0]);
                    rep.insert(xyz[1], mfc[1]);
                    rep.insert(xyz[2], mfc[2]);
                    dst.replace_equal(base, &rep)
                }
            }
            graph::Node::CornerReach(ci, r, g, at) => {
                let (ca, cb) = src.corners[ci as usize];
                let graph::Node::Frame(fc) = src.nodes[at as usize] else { return Err(()) };
                let (mca, mcb, mr, mg, mfc) = (map[ca as usize], map[cb as usize], map[r as usize], map[g as usize], fc.map(|x| map[x as usize]));
                let xyz = get_xyz(dst);
                if mfc == xyz {
                    dst.corner_reach(mca, mcb, mr, mg)
                } else {
                    let [p0, p1, p2, p3] = get_sentinels(dst);
                    let base = dst.corner_reach(p0, p1, p2, p3);
                    rep.clear();
                    rep.insert(p0, mca);
                    rep.insert(p1, mcb);
                    rep.insert(p2, mr);
                    rep.insert(p3, mg);
                    rep.insert(xyz[0], mfc[0]);
                    rep.insert(xyz[1], mfc[1]);
                    rep.insert(xyz[2], mfc[2]);
                    dst.replace_equal(base, &rep)
                }
            }
            graph::Node::Real(a) => dst.real(map[a as usize]),
            graph::Node::Within(l, h, v, wid) => {
                let (lo, hi, val) = (src.constant_value(l).ok_or(())?, src.constant_value(h).ok_or(())?, src.constant_value(v).ok_or(())?);
                let unwrap_real = |x: NodeId| match src.nodes[x as usize] {
                    graph::Node::Real(inner) => inner,
                    _ => x,
                };
                match src.construction(nid) {
                    graph::Node::Un(op @ (UnOp::Sin | UnOp::Cos), rad) => {
                        if let graph::Node::Un(UnOp::Rad, deg) = src.nodes[rad as usize]
                            && let Some(mag) = src.constant_value(unwrap_real(deg))
                        {
                            let d = dst.constant(mag);
                            let [s, c] = dst.turn_components(d);
                            if op == UnOp::Sin { s } else { c }
                        } else if lo < hi {
                            dst.within(lo, hi, val, wid)
                        } else {
                            dst.constant(val)
                        }
                    }
                    graph::Node::Bin(op, a, b) => {
                        let b_was_real = matches!(src.nodes[b as usize], graph::Node::Real(_));
                        let a_was_real = matches!(src.nodes[a as usize], graph::Node::Real(_));
                        let (mut ua, mut ub) = (unwrap_real(a), unwrap_real(b));
                        // `bin_real_value` wraps its first operand in `Real` when neither is a plain const;
                        // if commutative `bin_value` then swapped `(Real(x), y)` into `(y, Real(x))`,
                        // restore `(x, y)` so `dst.frame_bin` produces the exact same `shape(n)` and `Within` id!
                        if b_was_real && !a_was_real && src.as_const(ua).is_none() {
                            std::mem::swap(&mut ua, &mut ub);
                        }
                        if map[ua as usize] != u32::MAX && map[ub as usize] != u32::MAX {
                            dst.frame_bin(op, map[ua as usize], map[ub as usize])
                        } else if lo < hi {
                            dst.within(lo, hi, val, wid)
                        } else {
                            dst.constant(val)
                        }
                    }
                    _ if lo < hi => dst.within(lo, hi, val, wid),
                    _ => dst.constant(val),
                }
            }
            graph::Node::Frame(_) => continue,
            graph::Node::Grid(..) | graph::Node::Read(..) | graph::Node::Deriv(..) => return Err(()),
        };
        let src_reads = src.motion_reads(nid);
        if !src_reads.is_empty() {
            let dst_reads = dst.motion_reads(new_id);
            if dst_reads.len() != src_reads.len() {
                for r in src_reads {
                    if let graph::MotionRead::Param(k) = *r {
                        let pk = dst.var(Var::Param(param_map[k as usize] as u32));
                        new_id = dst.with_reads_of(new_id, pk);
                    }
                }
            }
        }
        map[id] = new_id;
    }
    Ok(map)
}

fn remap_value(v: Value, map_node: &impl Fn(NodeId) -> NodeId, remap_scope: impl Fn(Scope) -> Scope + Copy) -> Value {
    match v {
        Value::Field(n, s) => Value::Field(map_node(n), s),
        Value::Point(p) => Value::Point(p.map(map_node)),
        Value::Print(pr) => Value::Print(pr.map_nodes(map_node)),
        Value::Frame(xf, on) => Value::Frame(Xf { r: xf.r.map(|row| row.map(map_node)), t: xf.t.map(map_node) }, on),
        Value::Vec(xs) => Value::Vec(Arc::new(xs.iter().map(|x| remap_value(x.clone(), map_node, remap_scope)).collect())),
        Value::Fn(Callable::User(name, f)) => {
            if f.scope.file == 0 {
                Value::Fn(Callable::User(name, f))
            } else {
                Value::Fn(Callable::User(name, Arc::new(FnDef { scope: remap_scope(f.scope), params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: f.file.clone() })))
            }
        }
        Value::Fn(Callable::Closure(c)) => Value::Fn(Callable::Closure(Arc::new(Closure {
            params: c.params.clone(),
            rest: c.rest,
            body: c.body.clone(),
            env: c.env.iter().map(|(k, x)| (k.clone(), remap_value(x.clone(), map_node, remap_scope))).collect(),
            file: c.file.clone(),
            scope: remap_scope(c.scope),
            assembly: c.assembly.clone(),
        }))),
        Value::Relation(r) => Value::Relation(Arc::new(RelationValue {
            kind: r.kind.clone(),
            zone: r.zone.as_ref().map(|(w, z)| (w.clone(), Zone { a: map_node(z.a), b: z.b.map(map_node) })),
            claims: r.claims.iter().map(|(n, a, b, c, tol)| (n.clone(), map_node(*a), map_node(*b), map_node(*c), *tol)).collect(),
            data: r.data.iter().map(|(k, x)| (k.clone(), remap_value(x.clone(), map_node, remap_scope))).collect(),
            clauses: Vec::new(),
        })),
        other => other,
    }
}

fn remap_claim(c: Claim, map_node: &impl Fn(NodeId) -> NodeId, map_xf: &impl Fn(Xf) -> Xf) -> Claim {
    match c {
        Claim::Empty(a) => Claim::Empty(map_node(a)),
        Claim::Print(pr) => Claim::Print(pr.map_nodes(map_node)),
        Claim::Disjoint(a, b) => Claim::Disjoint(map_node(a), map_node(b)),
        Claim::Subset(a, b) => Claim::Subset(map_node(a), map_node(b)),
        Claim::Range(a, b) => Claim::Range(map_node(a), map_node(b)),
        Claim::Overlaps(a, b) => Claim::Overlaps(map_node(a), map_node(b)),
        Claim::Touches(a, b) => Claim::Touches(map_node(a), map_node(b)),
        Claim::Point { f, at, inside } => Claim::Point { f: map_node(f), at: at.map(map_node), inside },
        Claim::Clearance(a, b, d) => Claim::Clearance(map_node(a), map_node(b), d),
        Claim::Metric { metric, cmp, value, excluding } => Claim::Metric { metric, cmp, value, excluding },
        Claim::Value(a, cmp, v) => Claim::Value(map_node(a), cmp, v),
        Claim::Integral { parts, frames, cmp, bound } => Claim::Integral {
            parts: parts.into_iter().map(|(s, ws)| (map_node(s), ws.into_iter().map(map_node).collect())).collect(),
            frames: frames.into_iter().map(|f| f.map(|p| Placed { shape: map_node(p.shape), at: map_xf(p.at) })).collect(),
            cmp,
            bound,
        },
        Claim::Mean { parts, frames, cmp, bound } => Claim::Mean {
            parts: parts.into_iter().map(|(s, v, ws)| (map_node(s), map_node(v), ws.into_iter().map(map_node).collect())).collect(),
            frames: frames.into_iter().map(|f| f.map(|p| Placed { shape: map_node(p.shape), at: map_xf(p.at) })).collect(),
            cmp,
            bound,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(dir: &Path) -> (Doc, Doc) {
        static REG: Registry = Registry::new(&[]);
        // Each test has its own path, and drawing is part of the cache key.
        let path = dir.join("main.ink");
        let par = Doc::load_drawing(&REG, &path, &[]).unwrap();
        let seq = Doc::load_file_in(&REG, &path, &[]).unwrap();
        assert_eq!((par.resumed, seq.resumed), (0, 0));
        (par, seq)
    }

    #[test]
    fn parallel_imports_match_sequential_items_files_and_values() {
        let dir = std::env::temp_dir().join(format!("ink-par-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("spec.json"), r#"{"r": 5.0, "h": 12.0}"#).unwrap();
        std::fs::write(
            dir.join("lib.ink"),
            "(import \"std\")\n(def lib-spec (read-json \"spec.json\"))\n(fn make-hex (r h) (extrude-z (polygon (vec (vec r 0) (vec (* 0.5 r) (* 0.8660254037844386 r)) (vec (* -0.5 r) (* 0.8660254037844386 r)) (vec (neg r) 0) (vec (* -0.5 r) (* -0.8660254037844386 r)) (vec (* 0.5 r) (* -0.8660254037844386 r)))) 0 h))\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("a.ink"),
            "(import \"lib.ink\")\n(body part (shape (rotate-z (make-hex (get lib-spec \"r\") (get lib-spec \"h\")) 30)))\n(assembly root (instance part part))\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("b.ink"),
            "(import \"lib.ink\")\n(body part (shape (rotate-z (make-hex (+ (get lib-spec \"r\") 1) (get lib-spec \"h\")) 60)))\n(assembly root (instance part part))\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("main.ink"),
            "(import \"std\")\n\
             (import \"a.ink\" as a1)\n\
             (import \"b.ink\" as b1)\n\
             (import \"a.ink\" as a2)\n\
             (assembly root\n\
               (instance one a1.root (at (move 0 0 0)))\n\
               (instance two b1.root (at (move 20 0 0)))\n\
               (instance three a2.root (at (move 40 0 0))))\n",
        )
        .unwrap();

        let (mut par, mut seq) = both(&dir);

        assert_eq!(par.files_read(), seq.files_read());
        assert_eq!(par.sources(), seq.sources());
        let pi = par.items("root").unwrap();
        let si = seq.items("root").unwrap();
        assert_eq!(pi.len(), si.len());
        let pctx = par.load_ctx();
        let sctx = seq.load_ctx();
        for (a, b) in pi.iter().zip(&si) {
            assert_eq!(a.label, b.label);
            let tp = ink_core::tape::Tape::new(&par.g, a.shape);
            let ts = ink_core::tape::Tape::new(&seq.g, b.shape);
            for pt in [[0.0, 0.0, 3.0], [20.0, 2.0, 6.0], [40.0, -1.0, 9.0], [5.0, 5.0, 5.0]] {
                let vp = ink_core::eval::eval_point(&tp, &pctx, pt);
                let vs = ink_core::eval::eval_point(&ts, &sctx, pt);
                assert!((vp - vs).abs() < 1e-12, "{}: par={vp} seq={vs} at {pt:?}", a.label);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_imports_with_shared_json_via_different_relative_paths_match_sources() {
        let dir = std::env::temp_dir().join(format!("ink-par-import-json-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub_a = dir.join("sub_a");
        let sub_b = dir.join("sub_b");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&sub_b).unwrap();

        std::fs::write(sub_b.join("standards.json"), r#"{"r": 4.0, "h": 10.0}"#).unwrap();
        // `sub_a/gt.ink` reads `../sub_b/standards.json`; `sub_b/helper.ink` reads `standards.json`.
        // Both resolve to the same canonical JSON file under different uncanonicalized paths.
        std::fs::write(sub_a.join("gt.ink"), "(import \"std\")\n(def s (read-json \"../sub_b/standards.json\"))\n(fn ring () (cylinder-z (get s \"r\") (get s \"h\")))\n").unwrap();
        std::fs::write(sub_b.join("helper.ink"), "(import \"std\")\n(def s (read-json \"standards.json\"))\n(fn post () (cylinder-z (get s \"r\") (get s \"h\")))\n").unwrap();
        // Nested parallel import: `stock.ink` imports both `helper.ink` and `../sub_a/gt.ink`.
        std::fs::write(sub_b.join("stock.ink"), "(import \"std\")\n(import \"helper.ink\" as h)\n(import \"../sub_a/gt.ink\" as g)\n(fn combined () (min (h.post) (g.ring)))\n")
            .unwrap();
        std::fs::write(sub_b.join("p1.ink"), "(import \"stock.ink\" as st)\n(body part (shape (st.combined)))\n(assembly root (instance part part))\n").unwrap();
        std::fs::write(sub_b.join("p2.ink"), "(import \"../sub_a/gt.ink\" as g)\n(body part (shape (g.ring)))\n(assembly root (instance part part))\n").unwrap();
        std::fs::write(
            dir.join("main.ink"),
            "(import \"std\")\n\
             (import \"sub_a/gt.ink\" as gt)\n\
             (import \"sub_b/p1.ink\" as one)\n\
             (import \"sub_b/p2.ink\" as two)\n\
             (assembly root\n\
               (instance a one.root (at (move 0 0 0)))\n\
               (instance b two.root (at (move 20 0 0))))\n",
        )
        .unwrap();

        let (par, seq) = both(&dir);

        assert_eq!(par.files_read(), seq.files_read(), "files_read mismatch");
        assert_eq!(par.sources(), seq.sources(), "sources fingerprint mismatch ({:032x} vs {:032x})", par.sources(), seq.sources());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_imports_with_family_member_json_and_direct_family_match_sources() {
        let dir = std::env::temp_dir().join(format!("ink-par-import-family-json-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fam = dir.join("fam");
        let other = dir.join("other");
        std::fs::create_dir_all(&fam).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        std::fs::write(fam.join("families.json"), r#"{"bolt":{"members":{"M3":{"r":1.5,"h":6.0}}}}"#).unwrap();
        std::fs::write(
            fam.join("bolt.ink"),
            "(import \"std\")\n(members spec)\n(body part (shape (cylinder-z (get spec \"r\") (get spec \"h\"))))\n(assembly root (instance part part))\n",
        )
        .unwrap();
        std::fs::write(
            fam.join("reader_a.ink"),
            "(import \"std\")\n(def s (read-json \"M3.json\"))\n(body part (shape (cylinder-z (get s \"r\") (get s \"h\"))))\n(assembly root (instance part part))\n",
        )
        .unwrap();
        std::fs::write(
            other.join("reader_b.ink"),
            "(import \"std\")\n(def s (read-json \"../fam/M3.json\"))\n(body part (shape (cylinder-z (get s \"r\") (get s \"h\"))))\n(assembly root (instance part part))\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("main.ink"),
            "(import \"std\")\n\
             (import \"fam/reader_a.ink\" as ra)\n\
             (import \"other/reader_b.ink\" as rb)\n\
             (import \"fam/reader_a.ink\" as ra2)\n\
             (import \"fam/bolt.ink\" as b1)\n\
             (import \"fam/bolt.ink\" as b2)\n\
             (assembly root\n\
               (instance i1 ra.root (at (move 0 0 0)))\n\
               (instance i2 rb.root (at (move 10 0 0)))\n\
               (instance i3 ra2.root (at (move 20 0 0)))\n\
               (instance i4 b1.root (at (move 30 0 0)))\n\
               (instance i5 b2.root (at (move 40 0 0))))\n",
        )
        .unwrap();

        let (par, seq) = both(&dir);

        assert_eq!(par.files_read(), seq.files_read(), "files_read mismatch");
        assert_eq!(par.sources(), seq.sources(), "sources fingerprint mismatch ({:032x} vs {:032x})", par.sources(), seq.sources());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequential_fallback_with_nested_parallel_imports_preserves_preadopted_graph() {
        static REG: Registry = Registry::new(&[]);
        let dir = std::env::temp_dir().join(format!("ink-par-import-nested-preadopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // `inner_a` contains a spatially varying Lipschitz bound so `outer` falls back to
        // sequential evaluation in the outer `par_import_run`.
        std::fs::write(
            dir.join("inner_a.ink"),
            "(import \"std\")\n\
             (body part (shape (lipschitz (+ 1 (* 0.01 (abs x))) (sphere 4))))\n\
             (assembly root (instance part part))\n",
        )
        .unwrap();
        // `inner_b` is parallel-mergeable with zero params so a nested `par_import_run` without
        // the `preadopted` guard would preadopt its graph (overwriting the outer preadopted `nut`
        // graph) with nodes containing large geometric constants like `5.446249060851386`.
        std::fs::write(
            dir.join("inner_b.ink"),
            "(import \"std\")\n\
             (body part (shape (min \
               (move (box 5.446249060851386 6.1 7.2) 1.1 2.2 3.3) \
               (move (cylinder-z 5.446249060851386 8.4) 4.4 5.5 6.6) \
               (move (sphere 5.446249060851386) 7.7 8.8 9.9))))\n\
             (assembly root (instance part part))\n",
        )
        .unwrap();
        // `outer` runs its own contiguous parallel import batch when re-evaluated sequentially.
        std::fs::write(
            dir.join("outer.ink"),
            "(import \"std\")\n\
             (import \"inner_a.ink\" as ia)\n\
             (import \"inner_b.ink\" as ib)\n\
             (assembly root\n\
               (instance a ia.root (at (move 0 0 0)))\n\
               (instance b ib.root (at (move 20 0 0))))\n",
        )
        .unwrap();
        // `nut` has no numeric params (only a text param, like B18.16.6-NLN-1_4.ink), so it is
        // eligible for preadoption at slot 1 even when slot 0 falls back to sequential.
        std::fs::write(
            dir.join("nut.ink"),
            "(import \"std\")\n\
             (param finish \"\")\n\
             (def metal (extrude-z (circle-2d 5) 0 4))\n\
             (def nylon (extrude-z (circle-2d 4) 4 7))\n\
             (body part\n\
               (shape (min metal nylon))\n\
               (attr density (select (- nylon metal) 1.14g/cm3 7.85g/cm3)))\n\
             (assembly root (instance part part))\n",
        )
        .unwrap();
        // `weighted` exercises a sibling with a `PublishedMass` alongside the preadopted child.
        std::fs::write(
            dir.join("weighted.ink"),
            "(import \"std\")\n\
             (body block\n\
               (shape (box 10 10 10))\n\
               (attr mass 7.85g))\n\
             (assembly root (instance block block))\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("main.ink"),
            "(import \"std\")\n\
             (import \"outer.ink\" as outer)\n\
             (import \"nut.ink\" as nut)\n\
             (import \"weighted.ink\" as weighted)\n\
             (assembly root\n\
               (instance o outer.root (at (move 0 0 0)))\n\
               (instance n nut.root (at (move 40 0 0)))\n\
               (instance w weighted.root (at (move 70 0 0))))\n",
        )
        .unwrap();

        let main_path = dir.join("main.ink");
        let mut doc = Doc::load_file_in(&REG, &main_path, &[]).expect("nested sequential fallback must not clobber preadopted graph");
        let mut draw = Doc::load_drawing(&REG, &main_path, &[]).expect("drawing load must also succeed");
        assert_eq!(doc.files_read(), draw.files_read());
        assert_eq!(doc.sources(), draw.sources());

        // Verify `nut.part`'s spatial density and `weighted.block`'s published mass survived intact.
        let nut_part = doc.body("nut.part").expect("nut.part body");
        let density_node = match nut_part.attrs.iter().find(|(k, _)| k == "density").map(|(_, v)| v) {
            Some(Value::Field(id, _)) => *id,
            other => panic!("expected Field density, got {other:?}"),
        };
        let tape = ink_core::tape::Tape::new(&doc.g, density_node);
        let ctx = doc.load_ctx();
        let rho_metal = ink_core::eval::eval_point(&tape, &ctx, [0.0, 0.0, 2.0]);
        let rho_nylon = ink_core::eval::eval_point(&tape, &ctx, [0.0, 0.0, 5.5]);
        assert!((rho_metal - 0.00785).abs() < 1e-12, "metal density corrupted: {rho_metal}");
        assert!((rho_nylon - 0.00114).abs() < 1e-12, "nylon density corrupted: {rho_nylon}");

        let items = doc.items("root").unwrap();
        let draw_items = draw.items("root").unwrap();
        assert_eq!(items.len(), draw_items.len());
        assert_eq!(items.len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
