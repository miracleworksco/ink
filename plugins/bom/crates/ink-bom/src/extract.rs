//! Assembly → BOM: loads an `.ink` file, finds every catalog product (counted once per product
//! instance, however many bodies it draws), classifies the custom bodies for fabrication, measures
//! their geometry once per unique shape, and rolls everything into a [`BomReport`].
//!
//! Catalog resolution is strict: a body only becomes a buy line when a real catalog record backs it.
//! The four layers, most direct first:
//! 1. `attr spec` data on the body;
//! 2. the record of the file the body (or its enclosing catalog assembly) is written in;
//! 3. the body's geometry is a catalog body's geometry (same graph node once naming tags are peeled),
//!    e.g. `(body k-15t-pulley (shape (shape-of c-wcp-1420.part)))`;
//! 4. the body's source form reads `alias.` where `alias` imports a catalog file that has a record
//!    beside it (`c-wcp-0613.spec`, `s.painted`). Helper libraries without records never match.

mod attrs;
mod chain;
mod custom;
mod harness;
mod identity;
mod index;
mod mirror;
#[cfg(test)]
mod mirror_tests;
use ink::{eval, graph, lang, tape};
// Shared with the viewer, which shows the same products: one source, in its tree.
mod needs;
#[path = "../../../../../viewport/src/ink_open/placed.rs"]
mod placed;
mod products;
mod reach;
use placed::{Piece, definition};
mod sku;
mod source;
mod summary;

pub use summary::{summarize, vendor_groups};

use crate::catalog::{self, CatalogRecord};
use crate::types::command::{GivenParam, MadeWith};
use crate::types::*;
use attrs::spec_record;
use index::CatalogIndex;
use ink::eval::Ctx;
use ink::graph::{BinOp, Node, NodeId, UnOp};
use ink::lang::{Assembly, Body, Doc, Item};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

/// Nested assemblies can recurse deeply during evaluation.
const LOAD_STACK_BYTES: usize = 256 << 20;
/// Instance paths kept per line (the count is always exact).
const MAX_PATHS: usize = 64;

/// Options controlling BOM extraction from an `.ink` assembly and optional PCB sources.
#[derive(Clone, Debug)]
pub struct BomOptions {
    /// Specific assembly or body target inside the `.ink` file (None = default root).
    pub target: Option<String>,
    /// Optional evaluation time in seconds.
    pub at_time_s: Option<f64>,
    /// Model params given values in place of their file's defaults (`--param name=v`).
    pub params: Vec<(String, ink::lang::Given)>,
    /// Explicit PCB input files (`.circuit.json`, `-bom.csv`, or `.tsx`).
    pub pcb_files: Vec<std::path::PathBuf>,
    /// Whether to auto-discover sibling PCB files (e.g. `../pcb/*.circuit.json` or `*.circuit.json`).
    pub auto_pcb: bool,
    /// Skip SDF volume integration for custom parts (faster dry run; uses bounding envelope only).
    pub skip_volume: bool,
    /// Relative accuracy target for `ink::query::measured` (default: 0.05 = 5%).
    pub volume_accuracy: Option<f64>,
    /// Explicit Shop Profile (`.md` path or profile id; a legacy `.json` still reads). Default: the active profile.
    pub bench_path: Option<std::path::PathBuf>,
    /// Opt out of checking the user's Shop Profile.
    pub no_bench: bool,
    /// Number of complete assembly builds to scale quantities, packs, stock bars, and harnesses for (default: 1).
    pub units: usize,
}

impl Default for BomOptions {
    fn default() -> Self {
        Self {
            target: None,
            at_time_s: None,
            params: Vec::new(),
            pcb_files: Vec::new(),
            auto_pcb: false,
            skip_volume: false,
            volume_accuracy: None,
            bench_path: None,
            no_bench: false,
            units: 1,
        }
    }
}

/// Extract the procurement and fabrication BOM of `ink_file`.
pub fn extract_bom(ink_file: &Path, opts: &BomOptions) -> Result<BomReport, String> {
    extract_bom_in(None, ink_file, opts)
}

/// A CLI that builds in the BOM can share a load with its other commands by supplying its language packages.
pub fn extract_bom_in(host: Option<&'static lang::Registry>, ink_file: &Path, opts: &BomOptions) -> Result<BomReport, String> {
    let path = ink_file.canonicalize().map_err(|e| format!("cannot read {}: {e}", ink_file.display()))?;
    let dirs = import_dirs_for(&path);
    let (thread_path, thread_opts) = (path.clone(), opts.clone());
    let mut stock = crate::bench::Stock::default();
    if !opts.no_bench {
        stock = crate::bench::Stock::new(&crate::bench::load_shop_profile(opts.bench_path.as_deref())?);
    }
    let (loaded, stock) = std::thread::Builder::new()
        .name("ink-bom-load".into())
        .stack_size(LOAD_STACK_BYTES)
        .spawn(move || extract_loaded(host, &thread_path, &dirs, &thread_opts, &mut stock).map(|r| (r, stock)))
        .map_err(|e| format!("failed to spawn loader thread: {e}"))?
        .join()
        .map_err(|_| "BOM extraction thread panicked".to_string())??;
    finish(&path, opts, loaded, stock)
}

/// Offline design inventory for an already resolved target. No user stock or volume integration.
pub fn from_design(path: &Path, doc: &Doc, ctx: &Ctx, target: Option<&str>, items: &[Item]) -> Result<BomReport, String> {
    let opts = BomOptions { target: target.map(str::to_owned), skip_volume: true, no_bench: true, ..Default::default() };
    let mut stock = crate::bench::Stock::default();
    let mut ex = Extractor::new(doc, ctx, &import_dirs_for(path), path);
    ex.loaded_only = true;
    ex.skip_volume = true;
    let loaded = inventory(path, &opts, &mut stock, ex, items, 0.)?;
    finish(path, &opts, loaded, stock)
}

/// A line for one build and for them all. What a batch saves is counted when it is known which lines are held.
struct BatchPair {
    single: BuyItem,
    batch: BuyItem,
    /// Its bars bought build by build, and how many cutting them together saves.
    linear: Option<(BuyItem, usize)>,
}

/// Which line this is, by its numbers as written and where it goes. Two products can share an `id`, which drops their punctuation.
/// A board's line goes nowhere in the model, and its `id` names its board.
fn line_key(i: &BuyItem) -> (Option<&str>, Option<&str>, Option<&str>, Option<&str>, &[String]) {
    (i.source.starts_with("pcb_").then_some(i.id.as_str()), i.sku.as_deref(), i.mpn.as_deref(), i.instance_paths.first().map(String::as_str), &i.designators)
}

type Inventory = (BomReport, BTreeMap<PathBuf, usize>, Option<Vec<BatchPair>>);

fn finish(path: &Path, opts: &BomOptions, (mut report, discovered_pcb_counts, mut batch_pairs): Inventory, mut stock: crate::bench::Stock) -> Result<BomReport, String> {
    let t_pcb = Instant::now();
    let units = opts.units.max(1);
    let mut pcb_files = opts.pcb_files.clone();
    for p in discovered_pcb_counts.keys() {
        if !pcb_files.contains(p) {
            pcb_files.push(p.clone());
        }
    }
    let pcb = crate::pcb::extract_pcb_inputs_scaled_for_units(path, &pcb_files, opts.auto_pcb, &discovered_pcb_counts, units)?;
    if let Some(pairs) = batch_pairs.as_mut()
        && units > 1
        && !pcb.buy_items.is_empty()
    {
        let single_pcb = crate::pcb::extract_pcb_inputs_scaled_for_units(path, &pcb_files, opts.auto_pcb, &discovered_pcb_counts, 1)?;
        pairs.extend(single_pcb.buy_items.into_iter().zip(&pcb.buy_items).map(|(single, batch)| BatchPair { single, batch: batch.clone(), linear: None }));
    }
    report.pcb_fab = pcb.fab_items;
    let mut buys: Vec<BuyItem> = report.buy_by_vendor.drain(..).flat_map(|g| g.items).collect();
    let first_board_line = buys.len();
    buys.extend(pcb.buy_items.into_iter().enumerate().map(|(k, mut b)| {
        if b.has_vendor {
            b.vendor = catalog::canonical_vendor(&b.vendor);
        }
        b.stock_requirement = Some(crate::bench::StockRequirement { order: Some(first_board_line + k), ..Default::default() });
        stock.allocate_saved(&mut b);
        b
    }));
    report.buy_by_vendor = vendor_groups(buys);
    report.buy_by_vendor = crate::types::holds::hold_open_lines(&report).0;
    report.extract_ms += t_pcb.elapsed().as_secs_f64() * 1000.0;
    report.summary.batch_scaling = batch_pairs.map(|pairs| {
        let held: std::collections::HashSet<_> = report.buy_by_vendor.iter().flat_map(|g| &g.items).filter(|i| i.order_hold().is_some()).map(line_key).collect();
        let mut acc = crate::types::BatchScalingAcc::new(units);
        for p in pairs.iter().filter(|p| !held.contains(&line_key(&p.batch))) {
            acc.record_pair(&p.single, &p.batch, p.linear.as_ref().map(|(bars, saved)| (bars, *saved)));
        }
        acc.finish()
    });
    report.summary = summarize(&report);
    for part in &mut report.cnc_laser {
        crate::fab::round_total(part);
    }
    report.total_line_items =
        report.buy_by_vendor.iter().map(|g| g.items.len()).sum::<usize>() + report.print_3d.len() + report.cnc_laser.len() + report.pcb_fab.len() + report.unclassified.len();
    stock.finish(&mut report);
    if report.bench.is_some() {
        report.summary.sourcing_readiness = Some(crate::types::compute_sourcing_readiness_for_bom(&report));
    }
    Ok(report)
}

/// Directories imports may resolve against besides their own file's: shared `ink::lang::import_dirs_for`
/// plus this repository's catalog when running inside a workspace checkout.
fn import_dirs_for(path: &Path) -> Vec<PathBuf> {
    let mut dirs = ink::lang::import_dirs_for(path);
    dirs.extend(checkout_catalog().filter(|c| !dirs.contains(c)));
    dirs
}

/// This repository's catalog, when running inside a workspace checkout.
fn checkout_catalog() -> Option<PathBuf> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../catalog");
    here.join("parts").is_dir().then(|| here.canonicalize().ok()).flatten()
}

fn extract_loaded(host: Option<&'static lang::Registry>, path: &Path, dirs: &[PathBuf], opts: &BomOptions, stock: &mut crate::bench::Stock) -> Result<Inventory, String> {
    let t0 = Instant::now();
    let (registry, extra) = if let Some(host) = host {
        // On this dedicated thread, let later renders reuse a successfully settled wired model.
        lang::single_command(true);
        // Explicit import roots precede the normal search and are part of the load's identity.
        // Skip the duplicate list only when every directory already appears in this order.
        (host, if dirs == lang::import_dirs() { &[][..] } else { dirs })
    } else {
        (ink_catalog::registry(), dirs)
    };
    let doc = Doc::load_file_importing(registry, path, &opts.params, extra).and_then(|doc| doc.laid_for(opts.target.as_deref()));
    let mut doc = doc.map_err(|e| format!("failed to load {}: {e}", path.display()))?;
    let t_eval = opts.at_time_s.unwrap_or_else(|| doc.t_span.map_or(0.0, |s| s.0));
    let pose = doc.pose(&opts.params, t_eval).map_err(|e| format!("failed to build context at t={t_eval}: {e}"))?;
    let items = match opts.target.as_deref() {
        Some(t) => doc.items(t)?,
        None => doc.default_items()?,
    };
    let density = |it: &Item| {
        it.attrs.iter().find_map(|(k, v)| match v {
            ink::lang::Value::Field(f, _) if k == "density" => Some(*f),
            _ => None,
        })
    };
    let (ctx, _, refused) = if opts.skip_volume {
        doc.settle_mass_sources(&items.iter().filter_map(density).collect::<Vec<_>>());
        pose.open(&mut doc, items.clone(), |_| vec![])
    } else {
        pose.open(&mut doc, items.clone(), |it| density(it).into_iter().collect())
    };
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut ex = Extractor::new(&doc, &ctx, dirs, path);
    ex.skip_volume = opts.skip_volume;
    ex.unweighed = refused.into_iter().map(|(label, e)| (label, e.message)).collect();
    inventory(path, opts, stock, ex, &items, load_ms)
}

fn inventory(path: &Path, opts: &BomOptions, stock: &mut crate::bench::Stock, mut ex: Extractor<'_>, items: &[Item], load_ms: f64) -> Result<Inventory, String> {
    let t1 = Instant::now();
    let units = opts.units.max(1);
    let (doc, ctx) = (ex.doc, ex.ctx);
    let mut placements = placed::place(doc, items, opts.target.as_deref().or_else(|| doc.default_target_name()), &mut ex);
    let of_leads = ex.cables_of_leads(items, opts.target.as_deref().or_else(|| doc.default_target_name()), &mut placements.batches);
    ex.came_on_a_lead(items, opts.target.as_deref().or_else(|| doc.default_target_name()), &mut placements.batches);
    let other = &placements.unresolved;
    let excluded_reference_instances = other.iter().filter(|(_, r)| matches!(r, Resolution::Reference)).count();
    let solder_joints = other.iter().filter(|(_, r)| matches!(r, Resolution::Solder)).count();
    let mut discovered_pcb_counts = BTreeMap::new();
    let anchors: std::collections::HashSet<_> = placements.boards.into_iter().collect();
    for (k, resolution) in other {
        if let Resolution::PcbBody { circuit_json } = resolution
            && anchors.contains(k)
        {
            let path = circuit_json.canonicalize().unwrap_or_else(|_| circuit_json.clone());
            *discovered_pcb_counts.entry(path).or_default() += 1;
        }
    }
    // A finished cable assembly is bought by the piece: its run picks a length, never a reel cut.
    // Nor is any wire cut that comes in something bought.
    let bought = placements.batches.iter().flat_map(|b| &b.units).flat_map(|u| u.members.iter().map(move |&k| (u, k)));
    let assemblies: std::collections::HashSet<usize> = bought.filter(|&(u, k)| u.record.record.cable_assembly || ex.is_wire(&items[k])).map(|(_, k)| k).collect();
    let short = doc.wires_too_short(items);
    let harness::Harnesses { cut_list: mut harness_cut_list, routed_cuts, stocked, cable_bundles, routed, not_cut, not_cut_note } =
        ex.extract_harnesses(items, other, &assemblies, &short)?;
    ex.join_cable_bundles(&mut placements.batches, items, &cable_bundles);
    // A finished lead is ordered by its wire's length, so one proven too short orders nothing.
    for unit in placements.batches.iter_mut().flat_map(|b| &mut b.units).filter(|u| u.record.record.cable_assembly) {
        // (Of a cable twisted of leads, the first core has the bodies, and all of them are as short.)
        let bodies = ex.core_runs.get(&unit.path).map_or(&unit.members, |(_, bodies)| bodies);
        if let Some(w) = short.iter().find(|w| bodies.iter().any(|&k| w.bodies.contains(&items[k].label))) {
            unit.record.record = std::rc::Rc::new(unit.record.record.cable_too_short(&w.wire, &w.why));
        }
    }
    // Wires the cut list accounts for are wire stock: never a custom part to classify.
    let other_parts: Vec<_> = other.iter().filter(|(k, _)| !stocked.contains(k) && !of_leads.contains(k)).cloned().collect();
    let other = &other_parts;
    if units > 1 {
        for h in &mut harness_cut_list {
            h.quantity = h.quantity.saturating_mul(units);
            if h.supplied_with.is_some() {
                continue;
            }
            let per_run: f64 = h.conductors.iter().map(|c| c.cut_length_mm).sum();
            let raw = if per_run > 0.0 { per_run * h.quantity as f64 } else { h.total_spool_length_mm * units as f64 };
            h.total_spool_length_mm = (raw * 1000.0).round() / 1000.0;
        }
    }
    let (pending, batch_acc) = ex.products(items, placements.batches, ctx, opts, stock, &harness_cut_list, &routed_cuts, &routed)?;
    let groups = ex.custom_groups(items, other, ctx);
    let patterns = ex.flat_patterns(items, &groups);
    if let Some(file) = ex.missing_forms {
        return Err(format!("Source forms unavailable for {}", file.display()));
    }
    let graph = &doc.g;
    // Schedule one measurement per shape, even when both bought and made.
    let mut measurements = ex.custom_measurements(items, &groups, &routed_cuts, &routed);
    for shape in pending.weigh_shapes() {
        measurements.entry(shape).or_default();
    }
    // A part is listed wherever it stands, but none is cut or weighed whose own shape has a value that is refused.
    for it in items.iter().filter(|it| measurements.contains_key(&it.shape)) {
        if let Some(e) = doc.why_none(&[it.shape], ctx) {
            return Err(ink::lang::not_available(&it.label, &e).message);
        }
    }
    let by_mass: HashSet<NodeId> =
        items.iter().filter(|it| ex.weight(it, ex.item_body(it)).is_from_model()).flat_map(|it| [Some(it.shape), ex.item_body(it).map(|b| b.shape)]).flatten().collect();
    let (geometry, flat_blanks) = rayon::join(|| custom::measure_all(graph, measurements, &by_mass, ctx, opts), || custom::measure_flat_blanks(graph, patterns, ctx));
    let buys = pending.finish(graph, ctx, &geometry, units);
    let (print_3d, cnc_laser, unclassified) = ex.custom_parts(items, groups, &geometry, &flat_blanks, &routed_cuts, &routed, units);
    let reference: HashSet<usize> = placements.unresolved.iter().filter_map(|(k, r)| matches!(r, Resolution::Reference).then_some(*k)).collect();
    let mass_doubts: Vec<String> =
        items.iter().enumerate().filter(|(k, _)| !reference.contains(k)).filter_map(|(_, it)| ex.mass_doubt(it)).collect::<BTreeSet<_>>().into_iter().collect();
    let assembly_name = opts.target.clone().unwrap_or_else(|| path.file_stem().and_then(|s| s.to_str()).unwrap_or("assembly").to_owned());
    Ok((
        BomReport {
            schema_version: BOM_SCHEMA_VERSION.to_owned(),
            assembly_name,
            source_file: path.display().to_string(),
            made_with: Some(MadeWith { params: opts.params.iter().map(|(name, g)| given_param(doc, name, g)).collect(), t: ctx.t }),
            source_fingerprint: {
                use sha2::{Digest, Sha256};
                let mut digest = Sha256::new();
                digest.update(doc.sources_with_masses().to_le_bytes());
                digest.update(ctx.t.to_le_bytes());
                digest.update(ctx.params.len().to_le_bytes());
                // On-demand results such as density inferred from a stated mass are not inputs.
                // A saved BOM and Buy's --skip-volume recheck ask for different measurements.
                let measured: HashSet<_> = doc.solves.iter().filter(|s| s.on_demand).flat_map(|s| s.owns.iter().copied()).collect();
                for (k, value) in ctx.params.iter().enumerate() {
                    if !measured.contains(&k) {
                        digest.update(value.to_le_bytes());
                    }
                }
                for text in &doc.texts {
                    digest.update(text.value.len().to_le_bytes());
                    digest.update(&text.value);
                }
                digest.update(opts.target.as_deref().or_else(|| doc.default_target_name()).unwrap_or_default());
                format!("{:x}", digest.finalize())
            },
            target: opts.target.clone(),
            batch_units: units,
            load_ms,
            extract_ms: t1.elapsed().as_secs_f64() * 1000.0,
            total_placed_instances: items.len().saturating_mul(units),
            excluded_reference_instances: excluded_reference_instances.saturating_mul(units),
            solder_joints: solder_joints.saturating_mul(units),
            total_line_items: 0,
            buy_by_vendor: vendor_groups(buys),
            print_3d,
            cnc_laser,
            pcb_fab: Vec::new(),
            harness_cut_list,
            not_laid_note: not_cut_note,
            not_laid: not_cut.iter().map(|w| w.wire.clone()).collect(),
            wires_not_cut: Some(not_cut),
            mass_doubts,
            unclassified,
            summary: BomSummary::default(),
            bench: None,
        },
        discovered_pcb_counts,
        batch_acc,
    ))
}

#[derive(Clone)]
struct Purchase {
    record: Rc<CatalogRecord>,
    source: &'static str,
}

/// `name` given as `g`, written so that `--param` reads the same back.
fn given_param(doc: &Doc, name: &str, g: &ink::lang::Given) -> GivenParam {
    let numeric = doc.param_index(name).filter(|_| !g.value.is_nan());
    let number = numeric.filter(|&k| !doc.param_wants_unit(k)).map(|_| g.value);
    let raw = g.text.as_deref().map_or_else(|| g.value.to_string(), str::to_owned);
    let reads_back = |v: &str| ink::lang::command::one_value_params("bom", vec![format!("{name}={v}")]).is_ok_and(|p| matches!(&p[..], [(n, r)] if n == name && r == g));
    // (A line break has to be written as one to stand in a command on one line.)
    let value = if numeric.is_some() || !raw.contains(char::is_control) && reads_back(&raw) { raw } else { serde_json::to_string(&raw).expect("a text") };
    GivenParam { name: name.to_owned(), value, number }
}

fn purchase_spec(it: &Item, body: &Body) -> Option<CatalogRecord> {
    spec_record(it.attrs.as_slice()).or_else(|| spec_record(body.attrs.as_slice())).filter(CatalogRecord::is_bought)
}

fn piece(family: String, def: String, wrapper: bool, record: Rc<CatalogRecord>, source: &'static str) -> Piece<Purchase> {
    Piece { family, def, wrapper, record: Some(Purchase { record, source }) }
}

/// Bodies outside the catalog product list.
#[derive(Clone)]
enum Resolution {
    /// A pure-SDF PCB body whose sibling `.circuit.json` accounts for the board and its components.
    PcbBody { circuit_json: PathBuf },
    /// A context/reference body (e.g. `(attr role "reference")`, `(attr bom "false")`, or mannequin)
    /// kept in 3D and clearance checks but excluded from buy/make BOM lists.
    Reference,
    /// A solder joint, `(attr process "solder")`: made as the wires are fitted, and never a line to buy.
    Solder,
    /// A custom body (fabricated or unclassified).
    Custom { catalog_file_without_record: bool },
}

impl Default for Resolution {
    fn default() -> Self {
        Self::Custom { catalog_file_without_record: false }
    }
}

struct Extractor<'d> {
    doc: &'d Doc,
    ctx: &'d Ctx,
    /// Why `ink mass` refuses a placed item, by its label.
    unweighed: HashMap<String, String>,
    skip_volume: bool,
    dirs: Vec<PathBuf>,
    /// The catalogs among `dirs`. The rest are the design's own project, searched because it has a folder named `parts`.
    catalogs: Vec<PathBuf>,
    base: PathBuf,
    /// Scope file → parsed record (None: no record or not a part).
    scope_records: HashMap<u32, Option<Rc<CatalogRecord>>>,
    /// Scope file → shown file name (from any body or assembly written there).
    scope_files: HashMap<u32, String>,
    /// Catalog bodies by geometry. Separate imports can have identical shapes.
    cores: HashMap<NodeId, Vec<&'d Body>>,
    /// How long each lead is that a cable is made of, by its core.
    core_runs: HashMap<String, (f64, Vec<usize>)>,
    /// Ends of ready-made leads where the model does not say that the contact they came with is used: the bodies of the wire, and the pin.
    other_ends: Vec<(Vec<String>, String)>,
    modified: HashMap<&'d str, String>,
    /// An explicit offer belongs to the whole kit even if a different member
    /// leads the group, and regardless of whether this member is machined.
    selected: HashMap<&'d str, Purchase>,
    /// Record identity → scope file, to place `attr spec` data in its catalog file.
    record_scopes: HashMap<String, u32>,
    sources: HashMap<PathBuf, Option<Rc<source::SourceFile>>>,
    loaded_only: bool,
    /// The file this design is.
    design: PathBuf,
    /// Shorter cables asked of the router, by where the length is written ([`Extractor::lays_out`]): the items each reached for.
    laid_out: std::cell::RefCell<HashMap<(reach::Written, u64), std::collections::HashSet<usize>>>,
    missing_forms: Option<PathBuf>,
    json_records: HashMap<PathBuf, Option<Rc<CatalogRecord>>>,
    /// Lazy index of catalog `<stem>.json` files and `families.json` members across `dirs`, built
    /// only when a custom body carries `sku`, `mpn`, or `part-number` without a fabrication process.
    catalog_index: Option<CatalogIndex>,
    /// Import namespace (`pin24` for `pin24.part`, empty at the root) → the number params of the
    /// file imported there, at the values drawn and with the file's default where the import set them.
    size_params: HashMap<String, Vec<catalog::SizeParam>>,
}

fn record_identity(r: &CatalogRecord) -> String {
    let supplier = r.offers.iter().find(|o| o.sku.is_some() && r.mpn.is_none()).map(|o| (&o.vendor, &o.sku));
    serde_json::to_string(&(&r.name, &r.mpn, &r.manufacturer, supplier)).unwrap()
}

/// A body's geometry with the naming tags every body wraps it in peeled off.
fn core(doc: &Doc, mut n: NodeId) -> NodeId {
    loop {
        match doc.g.nodes.get(n as usize) {
            Some(Node::Tag(_, a)) | Some(Node::Lipschitz(a, _, _)) => n = *a,
            _ => return n,
        }
    }
}

/// A wrapper can add its own tags around a named kit member. Equal
/// geometry alone cannot distinguish a kit's front from its back.
fn named_member<'a>(doc: &Doc, mut shape: NodeId, members: &[&'a Body]) -> Option<&'a Body> {
    loop {
        if let Some(&member) = members.iter().find(|m| m.shape == shape) {
            return Some(member);
        }
        match doc.g.nodes.get(shape as usize) {
            Some(Node::Tag(_, inner)) | Some(Node::Lipschitz(inner, _, _)) => shape = *inner,
            _ => return None,
        }
    }
}

/// The import namespace of a definition name (`pin24` for `pin24.part`, empty for a root name).
fn ns_of(def: &str) -> &str {
    def.rsplit_once('.').map_or("", |(ns, _)| ns)
}

/// Number params of every loaded file, by import namespace (see [`Extractor::size_params`]).
fn size_params(doc: &Doc, ctx: &Ctx) -> HashMap<String, Vec<catalog::SizeParam>> {
    let mut out: HashMap<String, Vec<catalog::SizeParam>> = HashMap::new();
    for (k, p) in doc.params.iter().enumerate() {
        let (ns, local) = p.name.rsplit_once('.').unwrap_or(("", p.name.as_str()));
        // Package and solver params carry prose names (`moment of the state`), never a file's own.
        if !p.default.is_finite() || local.is_empty() || p.name.contains(char::is_whitespace) || p.name.contains(':') {
            continue;
        }
        let value = ctx.params[k];
        if !value.is_finite() {
            continue;
        }
        let default = doc.set_at.get(&k).map(|(v, _)| *v).filter(|v| v.is_finite()).or_else(|| (value != p.default).then_some(p.default));
        out.entry(ns.to_owned()).or_default().push(catalog::SizeParam { name: local.to_owned(), value, default });
    }
    out
}

fn in_parts_of(dirs: &[PathBuf], file: &Path) -> bool {
    // (A family's member is read by a path with no file at its end.)
    let beside = || Some(file.parent()?.canonicalize().ok()?.join(file.file_name()?));
    let file = file.canonicalize().ok().or_else(beside).unwrap_or_else(|| file.to_path_buf());
    dirs.iter().any(|d| d.join("parts").canonicalize().is_ok_and(|root| file.starts_with(root)))
}

impl<'d> Extractor<'d> {
    fn new(doc: &'d Doc, ctx: &'d Ctx, dirs: &[PathBuf], ink_file: &Path) -> Self {
        let known: Vec<PathBuf> = ink::lang::import_dirs().into_iter().chain(checkout_catalog()).collect();
        let design = ink_file.canonicalize().unwrap_or_else(|_| ink_file.to_path_buf());
        let mut ex = Extractor {
            doc,
            ctx,
            unweighed: HashMap::new(),
            skip_volume: false,
            dirs: dirs.to_vec(),
            catalogs: dirs.iter().filter(|d| known.contains(d) || !design.starts_with(d)).cloned().collect(),
            base: ink_file.parent().map(Path::to_path_buf).unwrap_or_default(),
            scope_records: HashMap::new(),
            scope_files: HashMap::new(),
            cores: HashMap::new(),
            core_runs: HashMap::new(),
            other_ends: Vec::new(),
            modified: HashMap::new(),
            selected: HashMap::new(),
            record_scopes: HashMap::new(),
            sources: HashMap::new(),
            loaded_only: false,
            design,
            laid_out: Default::default(),
            missing_forms: None,
            json_records: HashMap::new(),
            catalog_index: None,
            size_params: size_params(doc, ctx),
        };
        for b in &doc.bodies {
            ex.scope_files.entry(b.scope().file).or_insert_with(|| doc.home_of(b).to_owned());
        }
        for a in &doc.assemblies {
            ex.scope_files.entry(a.scope().file).or_insert_with(|| a.file.to_string());
        }
        for b in &doc.bodies {
            let scope = b.scope().file;
            if let Some(r) = ex.scope_record(scope) {
                ex.cores.entry(core(doc, b.shape)).or_default().push(b);
                ex.record_scopes.entry(record_identity(&r)).or_insert(scope);
            }
        }
        ex
    }

    /// `record` as drawn by the catalog file imported at namespace `ns` (see [`CatalogRecord::sized`]);
    /// with no namespace (an `attr spec` record) only its own default length chooses among its SKUs.
    /// When a discrete-length catalog record (e.g. `ISO8734-6x24`) is imported with a length override,
    /// consult same-prefix sibling records (`ISO8734-6x16`, `ISO8734-6x18`) for matching or next-longer SKUs.
    fn sized(&mut self, record: Rc<CatalogRecord>, ns: Option<&str>) -> Rc<CatalogRecord> {
        let params: Vec<catalog::SizeParam> = ns.and_then(|n| self.size_params.get(n)).cloned().unwrap_or_default();
        let augmented = self.sibling_length_offers(&record, &params);
        let base = augmented.as_ref().unwrap_or(&record);
        base.sized(&params).map_or(record, Rc::new)
    }

    fn scope_record(&mut self, file: u32) -> Option<Rc<CatalogRecord>> {
        if let Some(r) = self.scope_records.get(&file) {
            return r.clone();
        }
        let shown = self.scope_files.get(&file).cloned();
        // The displayed path can be relative to any import directory. Follow
        // the actual load, including a virtual member's absent .ink probe.
        let path = shown.as_deref().map(|f| {
            let loaded = self.doc.files_read().iter().find(|(p, hash)| p.ends_with(f) && (hash.is_some() || matches!(ink::lang::family::member_of(p), Ok(Some(_)))));
            loaded.map_or(Path::new(f), |(p, _)| p.as_path()).with_extension("json").to_string_lossy().into_owned()
        });
        let r = match self.doc.record_of(ink::lang::Scope { file }) {
            Some(v) => CatalogRecord::parse(v, path.as_deref()),
            // The loader knows a file's `<stem>.json` only when the file reads it; a catalog part
            // generated from a shared table (`13446.ink` reads `cpu-blocks.json`) still has its own.
            None => {
                let ink = shown.as_deref().and_then(|f| self.resolve_file(f)).filter(|f| self.in_parts(f));
                let r = ink.and_then(|ink| self.json_record(&ink));
                return self.cache_scope_record(file, r);
            }
        }
        .map(Rc::new);
        self.cache_scope_record(file, r)
    }

    fn cache_scope_record(&mut self, file: u32, r: Option<Rc<CatalogRecord>>) -> Option<Rc<CatalogRecord>> {
        self.scope_records.insert(file, r.clone());
        r
    }

    /// `file` lies in the `parts/` tree of a catalog or of the design's project, where a record may stand beside it.
    fn in_parts(&self, file: &Path) -> bool {
        in_parts_of(&self.dirs, file)
    }

    fn resolve_file(&self, shown: &str) -> Option<PathBuf> {
        let p = Path::new(shown);
        if p.is_absolute() {
            return p.exists().then(|| p.to_path_buf());
        }
        self.dirs.iter().map(|d| d.join(p)).chain([self.base.join(p), p.to_path_buf()]).find(|f| f.exists())
    }

    pub(super) fn item_body(&self, it: &Item) -> Option<&'d Body> {
        it.instance.as_ref().and_then(|(n, _)| self.doc.body(n))
    }

    /// std subtract is max(solid, -tool), with operands reordered by the graph.
    /// Follow only the retained solid. A catalog body used as a cutter says
    /// nothing about which part is being machined.
    fn cut_member(&mut self, body: &Body, record: &CatalogRecord, ns: Option<&str>) -> Option<&'d Body> {
        let mut n = core(self.doc, body.shape);
        while let Node::Bin(BinOp::Max, a, b) = self.doc.g.nodes[n as usize] {
            let neg = |x: NodeId| matches!(self.doc.g.nodes[x as usize], Node::Un(UnOp::Neg, _));
            let solid = match (neg(a), neg(b)) {
                (true, false) => b,
                (false, true) => a,
                _ => return None,
            };
            n = core(self.doc, solid);
            let Some(members) = self.cores.get(&n) else { continue };
            // shape-of preserves the exact named body. A geometry helper may
            // rebuild the same solid under several aliases of the same import.
            let id = record_identity(record);
            let from_source = |b: &Body| ns.is_none_or(|ns| ns_of(&b.name) == ns) && self.scope_records[&b.scope().file].as_ref().is_some_and(|r| record_identity(r) == id);
            if let Some(named) = named_member(self.doc, solid, members) {
                return from_source(named).then_some(named);
            }
            let mut candidates: Vec<_> = members.iter().copied().filter(|b| from_source(b)).collect();
            if candidates.len() > 1 && ns.is_none() {
                // The evaluated spec has no namespace. Use only the retained
                // shape's import, and still require a unique member within it.
                let (ns, _) = self.retained_source(body)?;
                candidates.retain(|b| ns_of(&b.name) == ns);
            }
            return match candidates.as_slice() {
                [member] => Some(*member),
                _ => None,
            };
        }
        None
    }

    fn has_cut_member(&mut self, a: &Assembly, record: &CatalogRecord) -> bool {
        a.instances.iter().any(|i| match self.doc.body(&i.child) {
            Some(b) => self.cut_member(b, record, None).is_some(),
            None => self.doc.assembly(&i.child).is_some_and(|a| self.has_cut_member(a, record)),
        })
    }

    /// A purchase has already been established by spec or catalog source. Keep the
    /// actual member identity through a cut, so two lids still need two kits.
    fn modified_piece(&mut self, body: &'d Body, record: &Rc<CatalogRecord>, source: &'static str, ns: Option<&str>) -> Option<Piece<Purchase>> {
        if record.stock_length_mm.is_some() {
            return None;
        }
        let member = self.cut_member(body, record, ns)?;
        let file = member.scope().file;
        let def = definition(member);
        // The member supplies the sizing context. Keep the actual spec's
        // offers, which may differ even for the same manufacturer and MPN.
        let catalog = self.scope_record(file)?;
        let override_offer = source == "attr_spec" && !record.offers.is_empty() && record.offers != catalog.offers;
        let mut record = record.clone();
        if record.path.is_none() && !override_offer {
            Rc::make_mut(&mut record).path.clone_from(&catalog.path);
        }
        let record = self.sized(record, Some(ns_of(&def)));
        if override_offer {
            self.selected.insert(&body.name, Purchase { record: record.clone(), source });
        }
        self.modified.insert(&body.name, display_name(&def));
        Some(piece(format!("scope:{file}"), def, false, record, source))
    }
}

impl Extractor<'_> {
    /// A cable chain a drive made is one purchase, so many links of its link's product. A link the design makes itself is
    /// no product: each is a part of its own.
    fn cable_chain(&mut self, a: &Assembly) -> Option<Purchase> {
        let link = self.doc.body(&a.instances.first()?.child)?;
        let solved = attrs::attr_data(link.attrs.as_slice(), "drive")?;
        let record = self.scope_record(link.scope().file).filter(|r| r.is_bought())?;
        let record = record.chain_of_links(solved["links"].as_f64()? as usize, solved["length"].as_f64()?);
        Some(Purchase { record: Rc::new(record), source: "catalog_scope" })
    }
}

impl placed::Records for Extractor<'_> {
    type Record = Purchase;
    type Other = Resolution;

    fn spec(body: &Body) -> Option<Purchase> {
        spec_record(&body.attrs).map(|r| Purchase { record: Rc::new(r), source: "catalog_scope" })
    }

    fn same(a: &Purchase, b: &Purchase) -> bool {
        record_identity(&a.record) == record_identity(&b.record)
    }

    fn assembly(&mut self, a: &Assembly, spec: Option<Purchase>) -> Option<Purchase> {
        if a.chain.is_some() {
            return self.cable_chain(a);
        }
        let record = self.scope_record(a.scope().file).or_else(|| {
            let r = spec?.record;
            // A shared spec on locally machined members names their source kit.
            // Let its template count the pieces, even when every member is modified.
            if r.stock_length_mm.is_none() && self.has_cut_member(a, &r) {
                return None;
            }
            Some(r)
        })?;
        // With arguments, the assembly name is a placement path (root/motor).
        // Its definition (m.drive) owns the imported dimensions.
        let definition = a.of.as_deref().unwrap_or(&a.name);
        Some(Purchase { record: self.sized(record, Some(ns_of(definition))), source: "catalog_scope" })
    }

    fn reference() -> Resolution {
        Resolution::Reference
    }

    fn exclude(&self, it: &Item) -> Option<Resolution> {
        let body = self.item_body(it);
        // (One said to be soldered and made another way too is a contradiction, and [`fab::classify`] says so.)
        let said = ["process", "fabrication"].map(|key| self.item_attr_text(it, body, key));
        (said.iter().any(Option::is_some) && said.iter().flatten().all(|how| crate::fab::is_solder(how))).then_some(Resolution::Solder)
    }

    fn linked_board(other: &Resolution) -> bool {
        matches!(other, Resolution::PcbBody { .. })
    }

    fn piece(&mut self, it: &Item) -> Result<Piece<Purchase>, Resolution> {
        let body = self.item_body(it).ok_or_else(Resolution::default)?;
        let scope = body.scope().file;
        let spec = purchase_spec(it, body).map(Rc::new);
        let own = self.scope_record(scope);
        let matched = self.cores.get(&core(self.doc, body.shape)).or_else(|| self.cores.get(&core(self.doc, it.shape))).and_then(|members| {
            let first = *members.first()?;
            let named = named_member(self.doc, body.shape, members).unwrap_or(first);
            // Keep the stable family order of identical standalone imports.
            // A kit, distinct member or different sizing needs its own namespace.
            let member = if first.scope().file != named.scope().file
                && first.file == named.file
                && first.name.rsplit('.').next() == named.name.rsplit('.').next()
                && self.size_params.get(ns_of(&first.name)) == self.size_params.get(ns_of(&named.name))
                && !self.doc.assemblies.iter().any(|a| a.scope().file == named.scope().file && a.instances.len() > 1)
            {
                first
            } else {
                named
            };
            Some((member.scope().file, definition(member)))
        });
        // The catalog file the product lives in, and which of its bodies this one draws.
        let (family, def, wrapper) = if own.is_some() {
            (format!("scope:{scope}"), definition(body), false)
        } else if let Some((f, d)) = &matched {
            (format!("scope:{f}"), d.clone(), true)
        } else if let Some(s) = &spec {
            let id = record_identity(s);
            (self.record_scopes.get(&id).map_or_else(|| format!("record:{id}"), |f| format!("scope:{f}")), definition(body), true)
        } else {
            (String::new(), definition(body), true)
        };
        let resolved = |record: Rc<CatalogRecord>, source: &'static str, family: String| Ok(piece(family, def.clone(), wrapper, record, source));
        if let Some(mut r) = spec {
            if own.is_none()
                && matched.is_none()
                && let Some(p) = self.modified_piece(body, &r, "attr_spec", None)
            {
                return Ok(p);
            }
            // A catalog body may publish its own record through (attr spec ...).
            // Keep its import parameters, without sizing a separate purchase
            // from the parameters of the body that happens to carry it.
            let catalog = own.or_else(|| self.scope_record(matched.as_ref()?.0)).filter(|o| record_identity(o) == record_identity(&r));
            let selected = catalog.as_ref().is_some_and(|o| !r.offers.is_empty() && r.offers != o.offers);
            if let Some(origin) = &catalog {
                Rc::make_mut(&mut r).path.clone_from(&origin.path);
            } else if let Some(path) = self.spec_path(it, body) {
                Rc::make_mut(&mut r).path = Some(path);
            }
            let record = self.sized(r, catalog.map(|_| ns_of(&def)));
            if selected {
                self.selected.insert(&body.name, Purchase { record: record.clone(), source: "attr_spec" });
            }
            return resolved(record, "attr_spec", family);
        }
        if let Some(r) = own {
            return resolved(self.sized(r, Some(ns_of(&definition(body)))), "catalog_scope", family);
        }
        if let Some((f, d)) = &matched
            && let Some(r) = self.scope_record(*f)
        {
            return resolved(self.sized(r, Some(ns_of(d))), "shape_node_match", family);
        }
        let has_explicit_fab = self.item_attr_text(it, Some(body), "process").is_some_and(|t| crate::fab::is_explicit_fab_process(&t))
            || self.item_attr_text(it, Some(body), "fabrication").is_some_and(|t| crate::fab::is_explicit_fab_process(&t));
        // A local definition can hide the retained import from the body's
        // direct reads. Require the evaluated solid to match its catalog member.
        if !has_explicit_fab
            && matches!(self.doc.g.nodes[core(self.doc, body.shape) as usize], Node::Bin(BinOp::Max, ..))
            && let Some((ns, r)) = self.retained_source(body)
            && let Some(p) = self.modified_piece(body, &r, "source_ref", Some(&ns))
        {
            return Ok(p);
        }
        if !has_explicit_fab && let Some((r, ink, alias, draws)) = self.source_reference(body) {
            let ns = match ns_of(&definition(body)) {
                "" => alias,
                outer => format!("{outer}.{alias}"),
            };
            if let Some(p) = self.modified_piece(body, &r, "source_ref", Some(&ns)) {
                return Ok(p);
            }
            let record = self.sized(r, Some(&ns));
            // A mass or paint read can identify a candidate, but cannot order a
            // custom solid. Routed loops are checked against the member below.
            if !draws
                && !self.confirms_source(it, body, &record, true)
                && self.doc.closed_belt(core(self.doc, body.shape), self.ctx).is_none()
                && record.family.as_deref() != Some("htd5-belt")
            {
                let name = display_name(&definition(body));
                let why = format!("{name} borrows data from {}. Its order number is unconfirmed.", record.display_name());
                let held = CatalogRecord { name: Some(name), cots: true, purchase_hold: Some(why), ..Default::default() };
                return resolved(Rc::new(held), "unconfirmed_source", format!("file:{ink}"));
            }
            return resolved(record, "source_ref", format!("file:{ink}"));
        }
        // A wire that is laid is cut from stock, which the cut list counts. Only one bought ready made is a piece.
        if self.is_wire(it) {
            let said = |key| self.item_attr_text(it, Some(body), key);
            let (maker, number) = (said("manufacturer").unwrap_or_default(), said("sku").or_else(|| said("mpn")).unwrap_or_default());
            let ready = self.ready_made(&maker, &number).ok_or_else(Resolution::default)?;
            return Ok(piece(format!("sku:{}", ready.ident().to_ascii_lowercase()), def, true, Rc::new(ready), "attr_sku"));
        }
        if let Some(res) = self.resolve_stock_sku(it, body, &def, has_explicit_fab) {
            return Ok(res);
        }
        if let Some(resolved_file) = self.resolve_file(self.doc.home_of(body)) {
            let circuit_json = resolved_file.with_extension("circuit.json");
            // A body with its own fabrication process (a machined bracket beside the board) is made,
            // not part of the circuit: it keeps its own route.
            if !has_explicit_fab && circuit_json.is_file() {
                return Err(Resolution::PcbBody { circuit_json });
            }
            // A part that says how it is made is one to make, wherever its file is.
            return Err(Resolution::Custom { catalog_file_without_record: !has_explicit_fab && in_parts_of(&self.catalogs, &resolved_file) });
        }
        Err(Resolution::default())
    }
}

/// `body.name` without its import namespaces and a trailing `.part`, for display.
fn display_name(name: &str) -> String {
    let n = name.strip_suffix(".part").unwrap_or(name);
    n.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(n).to_owned()
}

fn capped(mut paths: Vec<String>) -> Vec<String> {
    if paths.len() > MAX_PATHS {
        let more = paths.len() - MAX_PATHS;
        paths.truncate(MAX_PATHS);
        paths.push(format!("… +{more} more"));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_paths() {
        assert_eq!(display_name("roller-floor.p-spacer-configurable--2.part"), "p-spacer-configurable--2");
        assert_eq!(display_name("pedestal"), "pedestal");
        assert_eq!(placed::parent_of("root/gimbal/pan/rotor"), "root/gimbal/pan");
        let many = capped((0..70).map(|i| i.to_string()).collect());
        assert_eq!((many.len(), many.last().map(String::as_str)), (MAX_PATHS + 1, Some("… +6 more")));
    }
}

/// Pieces that make no full sets are counted as the fewest products they can be of, and the line says so.
#[test]
fn a_count_of_pieces_that_make_no_full_sets_is_said_to_be_the_fewest() {
    let dir = std::env::temp_dir().join(format!("ink-bom-uneven-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("motor.json"), r#"{"mpn": "M-1", "manufacturer": "Acme", "name": "Motor", "family": "motor"}"#).unwrap();
    let motor = "(import \"std\")\n(def spec (read-json \"motor.json\"))\n(body stator (shape (box 40 40 40)))\n(body rotor (shape (cylinder-z 4 60)))\n\
                 (assembly root (instance stator stator) (instance rotor rotor))";
    std::fs::write(dir.join("motor.ink"), motor).unwrap();
    for (pieces, count, certain) in [(&["stator", "rotor"][..], 1, true), (&["stator", "stator"], 2, true), (&["stator", "stator", "rotor"], 2, false)] {
        let placed: String = pieces.iter().enumerate().map(|(k, p)| format!("(instance i{k} m.{p} (at (move {} 0 0)))", 90 * k)).collect();
        let file = dir.join("bill.ink");
        std::fs::write(&file, format!("(import \"std\")\n(import \"motor.ink\" as m)\n(assembly root {placed})")).unwrap();
        let report = extract_bom(&file, &BomOptions { no_bench: true, ..BomOptions::default() }).unwrap();
        let line = &report.buy_by_vendor[0].items[0];
        let said = line.notes.as_deref().is_some_and(|n| n.contains(placed::UNEVEN));
        assert_eq!((line.quantity, !said), (count, certain), "{pieces:?}: {:?}", line.notes);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A place or a density that is refused is nothing a bill reads. A part cut to a size that is refused has none to cut.
#[test]
fn a_bill_stops_only_at_a_size_it_cannot_know() {
    let dir = std::env::temp_dir().join(format!("ink-bom-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bill = |size: &str, at: &str| {
        let file = dir.join("refused.ink");
        let src = format!(
            "(import \"std\")\n(def no (estimate-when 0 0 \"stop unavailable\"))\n(body p (shape (box (+ 20 {size}) 20 20)))\n(assembly root (instance a p) (instance b p (at (move (+ 40 {at}) 0 0))))"
        );
        std::fs::write(&file, src).unwrap();
        extract_bom(&file, &BomOptions { no_bench: true, ..Default::default() }).map(|r| r.unclassified.len())
    };
    assert_eq!(bill("0", "no"), bill("0", "0"));
    assert_eq!(bill("no", "0").unwrap_err(), "'root/a' is not available: stop unavailable");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parts_list_matches_ink_mass_on_stated_spatial_refused_and_warned_weights() {
    let dir = std::env::temp_dir().join(format!("ink-bom-mass-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("case.ink");
    let run = |src: &str| {
        std::fs::write(&file, format!("(import \"std\")\n{src}")).unwrap();
        extract_bom(&file, &BomOptions { no_bench: true, ..Default::default() }).unwrap()
    };

    // 1. Assembly-stated total mass on a bought part (no catalog record mass-g): uses 150 g, not volume * steel.
    let r = run(r#"
        (body stator (shape (box 20 20 20)) (attr process "buy") (attr sku "MOT-150"))
        (body rotor (shape (box 10 10 10)) (attr process "buy") (attr sku "MOT-150"))
        (assembly motor (attr mass 150g) (instance s stator) (instance r rotor (at (move 30 0 0))))
        (assembly root (instance m motor))
    "#);
    let bought: Vec<_> = r.buy_by_vendor.iter().flat_map(|g| &g.items).collect();
    let sum_g: f64 = bought.iter().map(|b| b.total_mass_g.expect("weighed")).sum();
    assert!((sum_g - 150.0).abs() < 0.2, "expected 150 g, got {sum_g} ({bought:?})");

    // 2. Spatially varying density: 10x10x10 cube with 1 g/cm^3 for x<0 and 3 g/cm^3 for x>=0 -> 2.0 g.
    let r = run(r#"
        (body nut (shape (box 10 10 10)) (attr density (select x 1g/cm3 3g/cm3)) (attr process "buy") (attr sku "NUT-VAR"))
        (assembly root (instance n nut))
    "#);
    let nut_g = r.buy_by_vendor[0].items[0].total_mass_g.expect("spatial density weighed");
    assert!((nut_g - 2.0).abs() < 0.05, "expected 2.0 g, got {nut_g}");

    // 3. Impossible density refused by `ink mass`: BOM shows no weight and surfaces the refusal reason.
    let r = run(r#"
        (body rail (shape (box 10 10 10)) (attr mass 100g) (attr process "cnc"))
        (assembly root (instance a rail))
    "#);
    assert_eq!(r.cnc_laser[0].total_mass_g, None, "{:?}", r.cnc_laser[0]);
    assert!(r.mass_doubts.iter().any(|w| w.contains("0.00000005..0.023") || w.contains("denser")), "{:?}", r.mass_doubts);
    assert!(r.cnc_laser[0].classification_reason.contains("in doubt"), "{:?}", r.cnc_laser[0]);
    assert!(crate::render::render_markdown(&r).contains("Masses in doubt"), "{}", crate::render::render_markdown(&r));

    // 4. A mass on an envelope says nothing about how to make it. An explicit material still does.
    let r = run(r#"
        (body part (shape (subtract (cylinder-z 9.5 5) (cylinder-z 5 10))) (attr mass 5.1g))
        (body phone (shape (box 71.45 149.61 8.25)) (attr mass 199g))
        (body sample (shape (box 20 12 10)) (attr material "aluminum-6061"))
        (assembly root (instance roller part) (instance handset phone (at (move 100 0 0))) (instance sleeve sample (at (move 200 0 0))))
    "#);
    assert_eq!(r.unclassified.len(), 2);
    for (name, grams) in [("part", 5.1), ("phone", 199.0)] {
        assert_eq!(r.unclassified.iter().find(|p| p.name == name).unwrap().unit_mass_g, Some(grams));
    }
    assert_eq!(r.cnc_laser.len(), 1);
    assert_eq!(r.cnc_laser[0].name, "sample");
    assert_eq!(r.cnc_laser[0].material, "aluminum-6061");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parts_list_notes_omitted_cables_and_leads() {
    let dir = std::env::temp_dir().join(format!("ink-bom-omitted-leads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("case.ink");
    let run = |src: &str| {
        std::fs::write(&file, format!("(import \"std\")\n{src}")).unwrap();
        extract_bom(&file, &BomOptions { no_bench: true, ..Default::default() }).unwrap()
    };

    // 1. Head-only model with full cabled catalog record (`mass-g: 74.9`, model `20.7 g`).
    std::fs::write(
        dir.join("head.json"),
        r#"{"name":"Test Cordset","manufacturer":"ifm","mpn":"TEST-EVC","mass-g":74.9,"electrical":{"cable-length-mm":2000},"estimated":{"leads":"2 m PUR cable"}}"#,
    )
    .unwrap();
    let r = run(r#"
        (def spec (read-json "head.json"))
        (body conn (shape (box 10 10 20)) (attr mass 20.7g) (attr spec spec))
        (assembly root (instance c conn))
    "#);
    let item = &r.buy_by_vendor[0].items[0];
    assert_eq!(item.unit_mass_g, Some(74.9));
    assert!(item.notes.as_deref().is_some_and(|n| n.contains("2 m cable") && n.contains("20.7 g")), "{:?}", item.notes);

    // 2. Unrouted `(leads ...)` with no catalog `mass-g` (BOM weighs modeled body only).
    let r = run(r#"
        (body sensor (shape (box 10 10 10)) (attr density 2g/cm3) (attr process "buy") (attr sku "SENS-2M")
          (port cable (at (move 0 0 5)) (pins a) (leads (pvc-wire 24) 2000mm "red")))
        (assembly root (instance s sensor))
    "#);
    let item = &r.buy_by_vendor[0].items[0];
    assert!(item.total_mass_g.is_some());
    assert!(item.notes.as_deref().is_some_and(|n| n.contains("leaves out its 2 m leads on port 'cable'")), "{:?}", item.notes);

    // 3. Published catalog mass explicitly without wire/cable.
    std::fs::write(
        dir.join("motor.json"),
        r#"{"name":"Test Motor","manufacturer":"T-Motor","mpn":"TEST-M","mass-g":54,"estimated":{"leads":"Publishes 54 g without cable (65 g with cable)."}}"#,
    )
    .unwrap();
    let r = run(r#"
        (def spec (read-json "motor.json"))
        (body m (shape (box 20 20 20)) (attr mass 54g) (attr spec spec))
        (assembly root (instance m m))
    "#);
    let item = &r.buy_by_vendor[0].items[0];
    assert_eq!(item.unit_mass_g, Some(54.0));
    assert!(item.notes.as_deref().is_some_and(|n| n.contains("leaves out cable/leads") && n.contains("without cable")), "{:?}", item.notes);

    let _ = std::fs::remove_dir_all(&dir);
}
