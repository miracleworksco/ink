//! Catalog products: whole-assembly instances once each, and body pieces grouped per parent and
//! catalog file against that file's assemblies, so a motor drawn as stator + rotor is one product.

use super::BomOptions;
use super::attrs::Weight;
use super::custom::{Geometry, measure_box_mm, measure_extent_mm, round3};
use super::{
    Extractor, Purchase, capped, mirror,
    placed::{Batch, Occurrence, Origin},
};
use crate::catalog::{self, CatalogRecord, Key, StockKind};
use crate::fab;
use crate::mass::{Measure, round_grams};
use crate::types::{BuyItem, HarnessCutEntry, round_money};
use ink::eval::Ctx;
use ink::graph::{Graph, NodeId};
use ink::lang::Item;
use ink::tape::Tape;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// The attributes of a bought part that its line reads: what it is ordered by, and the work on it once it is here. (`material` is what the
/// model is weighed and checked as: what comes is what the number names.)
const BOUGHT_READS: &[&str] = &[
    "sku",
    "mpn",
    "part-number",
    "manufacturer",
    "supplier",
    "vendor",
    "url",
    "purchase-url",
    "stock",
    "process",
    "fabrication",
    "material",
    "cut-length-mm",
    "cut-length",
    "length",
    "links",
];
pub(super) const MPN_CONFLICT: &str = "mpn_conflict";
const CUT_LENGTHS: [&str; 3] = ["cut-length-mm", "cut-length", "length"];

/// How one placed body of a buy line is weighed.
enum Weigh {
    /// Grams directly from `ink mass` (`own_published_mass` or 0 g).
    Stated(f64),
    /// The shape's volume at a density in g/cm³, with whether it came from `(attr mass ...)`.
    Measure(NodeId, f64, bool),
    /// Spatial density field integrated directly by `weighed_in_box`.
    Spatial(NodeId, NodeId),
}

fn append_note(item: &mut BuyItem, note: String) {
    if let Some(net) = item.on_bench.as_mut().and_then(|m| m.remaining.as_mut()) {
        append_note(net, note.clone());
    }
    item.notes = Some(match item.notes.take() {
        Some(existing) if !existing.is_empty() => format!("{existing}; {note}"),
        _ => note,
    });
}

/// Clear all weight fields on a line when `ink mass` refuses a placed part in it.
fn weigh_none(item: &mut BuyItem) {
    (item.unit_mass_g, item.total_mass_g, item.mass_estimate) = (None, None, None);
    if let Some(net) = item.on_bench.as_mut().and_then(|m| m.remaining.as_mut()) {
        weigh_none(net);
    }
}

/// `N` of the first "N links" (or "N-link") in stock prose.
fn links_in(text: &str) -> Option<u32> {
    let words: Vec<String> = text.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect();
    words.windows(2).find(|w| matches!(w[1].as_str(), "links" | "link")).and_then(|w| w[0].parse::<u32>().ok()).filter(|n| *n > 0)
}

/// The length of stock one placed piece uses, from its local envelope (for chain, only when neither
/// a link count nor a chain builder says): the longest side, except a closed chain loop (a flat
/// stadium: its middle side many times its thickness), which runs its pitch path
/// `2 (L - W) + pi (W - h)`: the pitch line runs mid-plate, `h` (the chain's plate height, else
/// the loop's thickness) inside the outer envelope.
fn cut_length_mm(envelope_mm: [f64; 3], kind: StockKind, plate_height_mm: Option<f64>) -> f64 {
    let mut e = envelope_mm;
    e.sort_by(f64::total_cmp);
    let [t, w, l] = e;
    if kind == StockKind::Joined && w > 3.0 * t && w > 15.0 {
        let pitch_dia = (w - plate_height_mm.unwrap_or(t)).max(0.0);
        2.0 * (l - w) + std::f64::consts::PI * pitch_dia
    } else {
        l
    }
}

/// The line for a product's mirror image: held, since the model shows a part that is not proven to
/// be the product (a handed product's other hand is another part number, or is not made).
fn mirror_image(record: &CatalogRecord) -> CatalogRecord {
    let (display, ident) = (record.display_name(), record.ident());
    let named = if ident == display { display.clone() } else { format!("{display} ({ident})") };
    CatalogRecord {
        name: Some(format!("{display} (mirror image)")),
        purchase_hold: Some(format!(
            "Placed through a mirror: the model shows the mirror image of {named}, which is not proven to be the same part (no mirror plane of its own is proven). A handed product's other hand is another part number, or is not made: find it, or place {display} without a mirror."
        )),
        manufacturer: record.manufacturer.clone(),
        family: record.family.clone(),
        standard: record.standard.clone(),
        material: record.material.clone(),
        mass_g: record.mass_g,
        path: record.path.clone(),
        ..Default::default()
    }
}

/// Where a piece's exact length comes from.
#[derive(Clone, Copy)]
enum CutSource {
    /// The evaluated cut attribute on the placed piece.
    Stated,
    /// Its stated link count × the record's pitch.
    Links(u32),
    /// The pitch path of the chain builder its source calls.
    Builder,
}

/// Buy lines built, waiting on the volumes of the bodies they weigh (see [`Pending::finish`]).
pub(super) struct Pending {
    /// `(item, Some((parts, stock_line, from_model, omitted_leads_note)))`.
    built: Vec<(BuyItem, Option<(Vec<Weigh>, bool, bool, Option<String>)>)>,
}

impl Pending {
    /// Each unique shape weighed by volume × density.
    pub(super) fn weigh_shapes(&self) -> Vec<NodeId> {
        let mut unique: Vec<NodeId> = self
            .built
            .iter()
            .flat_map(|(_, w)| w.iter().flat_map(|(w, ..)| w.iter()))
            .filter_map(|w| match w {
                Weigh::Measure(n, ..) => Some(*n),
                Weigh::Stated(_) | Weigh::Spatial(..) => None,
            })
            .collect();
        unique.sort_unstable();
        unique.dedup();
        unique
    }

    /// Apply model / volume weights to buy lines, matching `ink mass`.
    pub(super) fn finish(self, g: &Graph, ctx: &Ctx, geometry: &HashMap<NodeId, Geometry>, units: usize) -> Vec<BuyItem> {
        let units = units.max(1);
        self.built
            .into_iter()
            .map(|(mut item, weigh)| {
                let Some((parts, stock_line, from_model, omitted_leads)) = weigh else { return item };
                let grams = parts
                    .iter()
                    .try_fold(Measure::stated(0.0), |sum, w| {
                        Some(sum.plus(match *w {
                            Weigh::Stated(g) => Measure::stated(g),
                            Weigh::Measure(n, d, _) => geometry.get(&n)?.volume?.scaled(d),
                            Weigh::Spatial(shape, rho) => {
                                let tape = Arc::new(Tape::new(g, shape));
                                let rho_tape = Tape::new(g, rho);
                                match ink::lang::materials::weighed_in_box(&tape, Some(&rho_tape), ctx) {
                                    Ok(Some(m)) => Measure::grams(&m, ink::query::ACCURACY),
                                    Ok(None) => Measure::stated(0.0),
                                    Err(_) => return None,
                                }
                            }
                        }))
                    })
                    .map(|m| if units > 1 { m.scaled(units as f64) } else { m });
                let prev = item.total_mass_g;
                let Some(total) = grams.filter(|t| from_model || t.value > 0.0) else {
                    if from_model {
                        weigh_none(&mut item);
                    }
                    return item;
                };
                let agrees = prev.is_some_and(|g| (total.value - g).abs() <= 0.005 * g.max(1.0));
                item.total_mass_g = Some(round_grams(total.value));
                // A packed stock line weighs its cut pieces, not one whole length each.
                let qty_units = (!stock_line).then(|| item.quantity.max(1));
                item.unit_mass_g = qty_units.map(|n| round_grams(total.value / n as f64));
                item.mass_estimate = if agrees { None } else { total.estimate(qty_units) };
                if let Some(net) = item.on_bench.as_mut().and_then(|m| m.remaining.as_mut()) {
                    let weight = qty_units.map_or(total, |n| total.scaled(net.quantity as f64 / n as f64));
                    net.total_mass_g = Some(round_grams(weight.value));
                    net.unit_mass_g = item.unit_mass_g;
                    net.mass_estimate = if agrees { None } else { weight.estimate(qty_units.map(|_| net.quantity)) };
                }
                if !agrees {
                    let mut densities: BTreeMap<bool, BTreeSet<String>> = BTreeMap::new();
                    for w in &parts {
                        if let Weigh::Measure(_, d, by_mass) = w {
                            densities.entry(*by_mass).or_default().insert(format!("{d:.2}"));
                        }
                    }
                    let of = |(by_mass, d): (bool, BTreeSet<String>)| {
                        format!("{} g/cm³ ({})", d.into_iter().collect::<Vec<_>>().join(", "), if by_mass { "by its stated mass" } else { "no published mass" })
                    };
                    if !densities.is_empty() {
                        append_note(&mut item, format!("mass from the modeled volume × {}", densities.into_iter().map(of).collect::<Vec<_>>().join(" and ")));
                    }
                }
                if let Some(note) = omitted_leads {
                    append_note(&mut item, note);
                }
                item
            })
            .collect()
    }
}

impl Batch<Purchase> {
    /// Keep the established compact label for one multipart unit. A repeated
    /// set lists every original path in document order, before path capping.
    pub(super) fn paths(&self, items: &[Item]) -> Vec<String> {
        let first = &self.units[0];
        match &self.origin {
            Origin::Assembly | Origin::Body => vec![first.path.clone()],
            Origin::Parts { parent } if self.units.len() == 1 && first.members.len() > 1 => {
                let paths = self.order.iter().map(|&k| items[k].label.as_str());
                if parent.is_empty() {
                    vec![format!("({})", paths.collect::<Vec<_>>().join(" + "))]
                } else {
                    vec![format!("{parent}/({})", paths.map(|p| p.rsplit('/').next().unwrap_or(p)).collect::<Vec<_>>().join(" "))]
                }
            }
            Origin::Parts { .. } => self.order.iter().map(|&k| items[k].label.clone()).collect(),
        }
    }
}

/// Slack under which the line of a cable assembly whose record states no length tolerance says to
/// confirm the maker's. The run
/// is a centreline and the listed length a nominal one: no maker holds a finished cable this close.
const THIN_CABLE_SLACK_MM: f64 = 1.0;

/// What each piece of a cable assembly line covers: bought whole, one per routed run.
fn cable_runs_note(record: &CatalogRecord, mut runs: Vec<f64>) -> String {
    runs.sort_by(f64::total_cmp);
    let length = record.offers.iter().find_map(|o| o.length_mm);
    // The most any of these offers can come short, when all of them say.
    let minus = record.offers.iter().map(|o| o.length_minus_mm).collect::<Option<Vec<_>>>().and_then(|m| m.into_iter().max_by(f64::total_cmp));
    let sold = length.map_or_else(String::new, |l| format!(" {} mm", round3(l)));
    let covered = match runs.last() {
        None => "routed run not measured".to_owned(),
        Some(&longest) => {
            let mut listed = runs.iter().map(|r| round3(*r).to_string()).collect::<Vec<_>>();
            listed.dedup();
            let slack = length.map_or_else(String::new, |l| {
                let caveat = match minus {
                    Some(m) if l - m < longest - 1e-6 => {
                        format!(": by its length tolerance it can arrive {} mm long, and the route still lays out at that", round3(l - m))
                    }
                    Some(m) if m > 0.0 => format!(", {} mm if it arrives at the short end of its length tolerance", round3(l - m - longest)),
                    None if l - longest < THIN_CABLE_SLACK_MM => format!(": under {THIN_CABLE_SLACK_MM} mm, so confirm the maker's length tolerance before ordering"),
                    _ => String::new(),
                };
                format!("; slack {} mm at the longest{caveat}", round3(l - longest))
            });
            format!("covers routed run(s) {} mm{slack}", listed.join(", "))
        }
    };
    format!("fixed-length{sold} {}: {covered}", crate::types::WHOLE_CABLE)
}

/// Of ready-made leads, the ends at `pins` in one build, where the model does not say that the contact they came with is used. That
/// the lead is bought whole says nothing of those, and this does not say that any may be cut off.
fn other_ends_note(contact: &str, pins: &[&str]) -> String {
    let at: BTreeSet<&str> = pins.iter().map(|p| p.strip_prefix("root/").unwrap_or(p)).collect();
    let ends = if pins.len() == 1 { "1 end" } else { &format!("{} ends", pins.len()) };
    let at = at.into_iter().collect::<Vec<_>>().join(", ");
    let check = super::needs::CHECK_FIRST;
    format!("that is how it is bought, not how its ends are prepared: at {ends} in each build the model does not say that its {contact} contact is used ({at}); {check}")
}

impl Extractor<'_> {
    /// One routed bundle is one cable. Drawn a body per conductor, each body is a bought unit of its
    /// own: join the units that draw one bundle in one assembly and name one product, so the bundle
    /// buys one piece. A conductor is in a cable once, so a second copy of it starts the next piece,
    /// and so does a conductor past the count a body states (`attr conductors`): single leads stay
    /// one each, and so does one past the count a piece carries (`CatalogRecord::cable_conductors`):
    /// a pre-crimped lead is one wire. One body drawing more conductors than its piece carries is held.
    pub(super) fn join_cable_bundles(&self, batches: &mut Vec<Batch<Purchase>>, items: &[Item], bundles: &[Vec<Vec<usize>>]) {
        struct Piece<'a> {
            parent: &'a str,
            product: Key,
            wires: BTreeSet<usize>,
            room: Option<usize>,
            units: Vec<usize>,
        }
        for conductors in bundles {
            let wires_of = |u: &Occurrence<Purchase>| -> BTreeSet<usize> {
                conductors.iter().enumerate().filter(|(_, ks)| ks.iter().any(|k| u.members.contains(k))).map(|(c, _)| c).collect()
            };
            for unit in batches.iter_mut().flat_map(|b| &mut b.units) {
                if let Some(held) = unit.record.record.cable_overfilled(wires_of(unit).len()) {
                    unit.record.record = Rc::new(held);
                }
            }
            // Each bought unit drawing this bundle, by its first body: one unit of a piece to be.
            let mut drawn: Vec<Piece> = batches
                .iter()
                .flat_map(|b| &b.units)
                .filter_map(|u| {
                    let wires = wires_of(u);
                    let first = *u.members.iter().min()?;
                    let stated = u.members.iter().filter_map(|&k| self.harness_item_metadata(items, Some(k)).5);
                    let room = stated.chain(u.record.record.cable_conductors).min();
                    (!wires.is_empty()).then(|| Piece { parent: super::placed::parent_of(&items[first].label), product: u.record.record.key(), wires, room, units: vec![first] })
                })
                .collect();
            drawn.sort_by_key(|unit| unit.units[0]);
            let mut pieces: Vec<Piece> = Vec::new();
            for unit in drawn {
                let fits = |p: &Piece| {
                    let room = [p.room, unit.room].into_iter().flatten().min();
                    p.parent == unit.parent && p.product == unit.product && p.wires.is_disjoint(&unit.wires) && room.is_none_or(|n| p.wires.len() + unit.wires.len() <= n)
                };
                match pieces.iter_mut().find(|p| fits(p)) {
                    Some(piece) => {
                        piece.room = [piece.room, unit.room].into_iter().flatten().min();
                        piece.wires.extend(unit.wires);
                        piece.units.extend(unit.units);
                    }
                    None => pieces.push(unit),
                }
            }
            let joins: Vec<Vec<usize>> = pieces.into_iter().map(|piece| piece.units).filter(|units| units.len() > 1).collect();
            for firsts in joins {
                let mut joined: Vec<Occurrence<Purchase>> = Vec::new();
                let mut at = batches.len();
                for (b, batch) in batches.iter_mut().enumerate() {
                    let before = joined.len();
                    joined.extend(batch.units.extract_if(.., |u| u.members.iter().any(|k| firsts.contains(k))));
                    if joined.len() > before {
                        at = at.min(b);
                    }
                }
                let mut members: Vec<usize> = joined.iter().flat_map(|u| u.members.iter().copied()).collect();
                members.sort_unstable();
                for batch in batches.iter_mut() {
                    batch.order.retain(|k| !members.contains(k));
                }
                let path = items[members[0]].label.clone();
                let parent = super::placed::parent_of(&path).to_owned();
                let unit = Occurrence { path, record: joined.swap_remove(0).record, members: members.clone(), missing: Default::default() };
                batches.insert(at, Batch { origin: Origin::Parts { parent }, order: members, units: vec![unit] });
            }
            batches.retain(|b| !b.units.is_empty());
        }
    }

    fn provenance<'a>(&self, records: impl Iterator<Item = &'a str>) -> Result<HashMap<String, (String, serde_json::Value)>, String> {
        use std::path::Path;
        let mut by_root = BTreeMap::new();
        for path in records {
            // Generated members have neither a .json nor an .ink on disk.
            // Resolve the parent, preserving the member's own filename.
            let ink = Path::new(path).with_extension("ink");
            let Some(parent) = ink.parent() else { continue };
            for dir in &self.dirs {
                let root = dir.join("parts");
                let Ok(folder) = dir.join(parent).canonicalize() else { continue };
                let Ok(relative) = folder.strip_prefix(&root) else { continue };
                let rel = relative.join(ink.file_name().unwrap());
                by_root.entry(root).or_insert_with(BTreeMap::new).insert(path, rel);
                break;
            }
        }
        let mut evidence = HashMap::new();
        for (root, records) in by_root {
            let paths: Vec<_> = records.values().map(|p| p.as_path()).collect();
            let grades = ink_catalog::info_trust(ink_catalog::registry(), &root, &paths).map_err(|e| e.message)?;
            for (path, rel) in records {
                if let Some(trust) = grades.get(rel.to_string_lossy().as_ref()) {
                    evidence.insert(path.to_owned(), (format!("parts/{}", rel.display()).replace('\\', "/"), trust.clone()));
                }
            }
        }
        Ok(evidence)
    }

    /// The smallest tie that goes round every one of `loops`, which a wiring draws 2.5 mm wide, by the thickest bundle its maker's
    /// table gives it, and how many come in its bag. No loop is longer round than the box about it.
    fn tie_that_fits(&self, loops: &[NodeId], ctx: &Ctx) -> Option<(String, Option<usize>)> {
        let mut round: f64 = 0.0;
        for shape in loops.iter().collect::<HashSet<_>>() {
            let mut e = measure_extent_mm(&self.doc.g, *shape, ctx)?;
            e.sort_by(f64::total_cmp);
            round = round.max(2.0 * (e[1] + e[2]));
        }
        let table = self.parts_table("cable/cable-ties.json")?;
        let tie = table["ties"].as_array()?.iter().find(|t| t["bundle-max-mm"].as_f64().is_some_and(|mm| round <= std::f64::consts::PI * mm))?;
        let bag = tie["pieces-per-pack"].as_u64().and_then(|n| usize::try_from(n).ok());
        Some((crate::catalog::or_equal(tie["manufacturer"].as_str()?, tie["mpn"].as_str()?), bag))
    }

    /// The run a cable assembly must cover: its measured routed centreline, else its stated cut.
    /// A run of no length is no run: it reaches nothing, so it chooses nothing.
    fn cable_run_mm(&self, items: &[Item], k: usize, routed_cuts: &HashMap<usize, f64>) -> Option<f64> {
        routed_cuts.get(&k).copied().or_else(|| self.stated_cut_mm(&items[k])).filter(|mm| *mm > 0.0)
    }

    fn stated_cut_mm(&self, it: &Item) -> Option<f64> {
        let body = self.item_body(it);
        CUT_LENGTHS.iter().find_map(|key| self.item_attr_number(it, body, key))
    }

    // End frames belong to the local body. Their separation is independent of
    // placement and remains the cut length even for rings wider than they are long.
    fn end_span_mm(&self, it: &Item, ctx: &Ctx) -> Option<f64> {
        let body = self.item_body(it)?;
        let end = |name: &str| {
            let (_, xf) = body.frames.iter().find(|(n, _)| n == name)?;
            Some(xf.t.map(|n| ink::eval::eval_point(&ink::tape::Tape::new(&self.doc.g, n), ctx, [0.0; 3])))
        };
        let (a, b) = (end("end-a")?, end("end-b")?);
        let span = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
        (span.is_finite() && span > 0.0).then_some(span)
    }

    // A stock model can expose its length only as a file parameter. Read it before
    // measuring the envelope (rounded to microns and bounded by the search window).
    fn stock_param_mm(&self, it: &Item, record: &CatalogRecord) -> Option<f64> {
        let body = self.item_body(it)?;
        if body.of.is_some() || !body.params.is_empty() {
            return None;
        }
        let params = self.size_params.get(super::ns_of(&body.name))?;
        let length = params.iter().find(|p| p.name == "length")?;
        let nominal = length.default.unwrap_or(length.value);
        // Stock priced by the length is drawn at an example cut, not at the length of its roll.
        // Nor is the envelope of stock that bends a second way to read it.
        let sized = record.bends() || (nominal - record.stock_length_mm?).abs() <= 1e-6 || record.offers.iter().any(|o| o.length_price.is_some());
        (sized && length.value > 0.0).then_some(length.value)
    }

    /// The catalog file of `record` draws this piece itself, so its size is the file's to say.
    fn drawn_by_record(&mut self, it: &Item, record: &CatalogRecord) -> bool {
        let Some(file) = self.item_body(it).map(|b| b.scope().file) else { return false };
        record.path.is_some() && self.scope_record(file).is_some_and(|r| r.path == record.path)
    }

    /// The box round where `it` stands, of the box it is drawn in.
    fn stands(&self, it: &Item, own: [[f64; 3]; 2], ctx: &Ctx) -> [[f64; 3]; 2] {
        let Some((_, at)) = &it.instance else { return own };
        let value = |n: NodeId| self.doc.scalar(n, ctx);
        let mut out = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for corner in 0..8 {
            let p: [f64; 3] = std::array::from_fn(|i| own[corner >> i & 1][i]);
            for i in 0..3 {
                let x = value(at.t[i]) + (0..3).map(|j| value(at.r[i][j]) * p[j]).sum::<f64>();
                (out[0][i], out[1][i]) = (out[0][i].min(x), out[1][i].max(x));
            }
        }
        out
    }

    /// A wire a wiring lays, or a stretch of one.
    pub(super) fn is_wire(&self, it: &Item) -> bool {
        self.item_attr_text(it, self.item_body(it), "harness").as_deref() == Some("wire")
    }

    /// The catalog's ready-made lead that a wire is, or a core of a cable that is made of them.
    pub(super) fn lead_of(&mut self, w: &ink::lang::WireEnd) -> Option<Rc<CatalogRecord>> {
        let [maker, number] = w.made_by.as_ref()?;
        self.ready_made(maker, number).map(Rc::new)
    }

    /// A cable twisted of ready-made leads is those leads: each core one to buy, on the first body of the cable, which is no other
    /// wire. Gives the bodies. One bought finished is one to buy, in however many stretches it is drawn and whatever its cores.
    pub(super) fn cables_of_leads(&mut self, items: &[Item], root: Option<&str>, batches: &mut Vec<Batch<Purchase>>) -> Vec<usize> {
        let ends = root.map_or_else(Vec::new, |root| self.doc.wire_ends(root));
        let at: HashMap<&str, usize> = items.iter().enumerate().map(|(k, it)| (it.label.as_str(), k)).collect();
        let bought: HashSet<usize> = batches.iter().flat_map(|b| &b.order).copied().collect();
        let (mut taken, mut joined): (Vec<usize>, HashSet<usize>) = Default::default();
        for w in &ends {
            let members: Vec<usize> = w.bodies.iter().filter_map(|b| at.get(b.as_str()).copied()).collect();
            if members.is_empty() || !members.iter().all(|&k| self.is_wire(&items[k])) || self.core_runs.contains_key(&w.wire) {
                continue;
            }
            if members.iter().any(|k| bought.contains(k)) {
                // Not one that comes in a product: only stretches that would each be bought as this cable.
                let stretch = |b: &Batch<Purchase>| matches!(b.order[..], [k] if members.contains(&k)) && b.units[0].record.record.cable_assembly;
                if members.len() > 1 && joined.insert(members[0]) && batches.iter().filter(|b| stretch(b)).count() == members.len() {
                    let mut each: Vec<_> = batches.extract_if(.., |b| stretch(b)).collect();
                    let record = each.remove(0).units.remove(0).record;
                    let path = items[members[0]].label.clone();
                    let origin = Origin::Parts { parent: super::placed::parent_of(&path).to_owned() };
                    let unit = Occurrence { path, record, members: members.clone(), missing: Default::default() };
                    batches.push(Batch { origin, order: members, units: vec![unit] });
                }
                continue;
            }
            let Some(record) = self.lead_of(w) else { continue };
            self.core_runs.insert(w.wire.clone(), (w.length, members.clone()));
            let members: Vec<usize> = members.into_iter().filter(|k| !taken.contains(k)).collect();
            taken.extend(&members);
            let unit = Occurrence { path: w.wire.clone(), record: Purchase { record, source: "attr_sku" }, members: members.clone(), missing: Default::default() };
            batches.push(Batch { origin: Origin::Body, order: members, units: vec![unit] });
        }
        taken
    }

    /// The lines that have two different bodies of one product where each is in the box of the other, and how many such pairs.
    fn on_each_other<'a, K: Ord + Clone + 'a>(
        &self,
        items: &[Item],
        lines: impl Iterator<Item = (&'a K, &'a CatalogRecord, &'a [usize])>,
        unit_of: &HashMap<usize, usize>,
        ctx: &Ctx,
    ) -> Vec<(BTreeSet<K>, usize)> {
        let mut drawn: BTreeMap<String, BTreeMap<String, Vec<(K, usize)>>> = BTreeMap::new();
        for (key, record, of) in lines {
            for &k in of {
                let Some(body) = self.item_body(&items[k]).filter(|b| self.item_attr_text(&items[k], Some(b), "harness").is_none()) else { continue };
                // (Nor what a harness draws, nor what a design makes itself: each of those is a part of its own.)
                let named = super::attrs::attr_data(&body.attrs, "spec").and_then(|s| s["name"].as_str()).map(str::to_owned);
                let Some(name) = named.or_else(|| record.path.is_some().then(|| record.display_name())) else { continue };
                drawn.entry(name).or_default().entry(super::placed::definition(body)).or_default().push((key.clone(), k));
            }
        }
        let mut found = Vec::new();
        for bodies in drawn.into_values().filter(|b| b.len() > 1) {
            let of: Vec<Vec<(K, usize)>> = bodies.into_values().collect();
            let all: Vec<_> = of.iter().flatten().map(|(_, k)| (*k, items[*k].shape)).collect();
            let g = &self.doc.g;
            let boxes: HashMap<usize, [[f64; 3]; 2]> = all.into_par_iter().filter_map(|(k, shape)| Some((k, measure_box_mm(g, shape, ctx)?))).collect();
            let boxes: HashMap<usize, _> = boxes.into_iter().map(|(k, own)| (k, self.stands(&items[k], own, ctx))).collect();
            let meet = |a: &usize, b: &usize| match (boxes.get(a), boxes.get(b)) {
                (Some([lo, hi]), Some([from, to])) => (0..3).all(|i| lo[i].max(from[i]) < hi[i].min(to[i])),
                _ => false,
            };
            let (mut keys, mut paired) = (BTreeSet::new(), HashSet::new());
            for (n, some) in of.iter().enumerate() {
                for (key, k) in some {
                    let other = of[n + 1..].iter().flatten().find(|(_, o)| unit_of.get(k) != unit_of.get(o) && !paired.contains(o) && meet(k, o));
                    if let Some((on, o)) = other.filter(|_| !paired.contains(k)) {
                        paired.extend([*k, *o]);
                        keys.extend([key.clone(), on.clone()]);
                    }
                }
            }
            if !paired.is_empty() {
                found.push((keys, paired.len() / 2));
            }
        }
        found
    }

    /// A local body can borrow another product's geometry. Compare its number
    /// with the catalog *after* configuring the cut, before pooling purchases.
    fn disputed_product(&self, items: &[Item], members: &[usize], base: &CatalogRecord, configured: &CatalogRecord, source: &str) -> Option<Purchase> {
        let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
        let mut numbers = BTreeSet::new();
        for &k in members {
            let it = &items[k];
            let Some(body) = self.item_body(it) else { continue };
            let stated = |key| self.item_attr_text(it, Some(body), key).filter(|s| !crate::types::missing_identifier(s));
            // Only an actual product record takes precedence over the local number.
            if self.scope_records.get(&body.scope().file).is_some_and(Option::is_some) || super::purchase_spec(it, body).is_some() {
                continue;
            }
            // A cut retains a proven catalog solid. Other source reads (e.g.
            // borrowed mass) need a number before we can buy through a call.
            // Check both here, including each member of a modified kit.
            let hint = source == "source_ref" && !self.modified.contains_key(body.name.as_str()) && self.doc.closed_belt(super::core(self.doc, body.shape), self.ctx).is_none();
            if self.doc.home_of(body) != body.file.as_ref() && !self.confirms_source(it, body, configured, hint) {
                let name = super::display_name(&super::definition(body));
                let reason = format!(
                    "The definition of {name} refers to {}, but its order number is unconfirmed. Verify the part and specify its catalog record before buying.",
                    base.display_name()
                );
                let held = CatalogRecord { name: Some(name), purchase_hold: Some(reason.clone()), notes: vec![reason], ..Default::default() };
                return Some(Purchase { record: Rc::new(held), source: "unconfirmed_source" });
            }
            let Some(mpn) = stated("mpn") else { continue };
            let maker = stated("manufacturer");
            let numbered = [base, configured].iter().any(|r| r.mpn.as_ref().is_some_and(|n| same(n, &mpn)));
            let same_maker = maker.as_ref().is_none_or(|m| base.manufacturer.as_ref().is_some_and(|n| same(n, m)));
            if !numbered || !same_maker {
                numbers.insert((maker, mpn));
            }
        }
        if numbers.is_empty() {
            return None;
        }
        // Several incompatible numbers within one kit have no single order code.
        let name = numbers.iter().map(|(maker, mpn)| maker.as_ref().map_or_else(|| mpn.clone(), |m| format!("{m} {mpn}"))).collect::<Vec<_>>().join(" and ");
        let (manufacturer, mpn) = if numbers.len() == 1 {
            let (maker, number) = numbers.pop_first()?;
            (maker, Some(number))
        } else {
            (None, None)
        };
        let reason = format!("The design names {name}, but its geometry refers to {}. Confirm the part number and dimensions before buying.", configured.display_name());
        let record = Rc::new(CatalogRecord {
            name: Some(name),
            manufacturer,
            mpn,
            cable_assembly: base.cable_assembly,
            notes: vec![reason.clone()],
            purchase_hold: Some(reason),
            ..Default::default()
        });
        Some(Purchase { record, source: MPN_CONFLICT })
    }

    pub(super) fn products(
        &mut self,
        items: &[Item],
        batches: Vec<Batch<Purchase>>,
        ctx: &Ctx,
        opts: &BomOptions,
        stock: &mut crate::bench::Stock,
        harnesses: &[HarnessCutEntry],
        routed_cuts: &HashMap<usize, f64>,
        routed: &HashMap<usize, Vec<String>>,
    ) -> Result<(Pending, Option<Vec<super::BatchPair>>), String> {
        let units = opts.units.max(1);
        let mut batch_acc = (units > 1).then(Vec::new);
        struct Line {
            record: Rc<CatalogRecord>,
            qty: usize,
            paths: Vec<String>,
            item_indices: Vec<usize>,
            sources: BTreeSet<&'static str>,
            /// The product (vendor, identity) a held line is the mirror image of.
            mirror_of: Option<Key>,
            /// The run each piece of a cable assembly covers.
            cable_runs: Vec<f64>,
        }
        let mut lines: BTreeMap<(Key, Option<u128>), Line> = BTreeMap::new();
        let mut rail_lengths = HashMap::new();
        let mut proven = HashMap::new();
        let (needed, notes) = self.needed(items, &batches, opts.target.as_deref().or_else(|| self.doc.default_target_name()));
        let mut said: BTreeMap<Key, BTreeSet<&str>> = BTreeMap::new();
        let unit_of: HashMap<usize, usize> = batches.iter().flat_map(|b| &b.units).enumerate().flat_map(|(n, u)| u.members.iter().map(move |&k| (k, n))).collect();
        for batch in batches {
            // A template describes geometry. Each occurrence still owns its
            // configured vendor key and source, even in a repeated set.
            let mut owner = HashMap::new();
            let uneven = batch.uneven();
            for unit in &batch.units {
                // Compare configured offers within this occurrence only. A
                // spare in the same batch may have its own supplier.
                let mut offers = unit.members.iter().filter_map(|&k| {
                    let name = &items[k].instance.as_ref()?.0;
                    Some((&items[k].label, self.selected.get(name.as_str())?))
                });
                let (path, Purchase { record, source }) = offers.next().unwrap_or((&unit.path, &unit.record));
                // A finished cable covers the longest run any of its bodies draws or states, and all of the stretches it is drawn in.
                let core = self.core_runs.get(&unit.path);
                let runs = unit.members.iter().map(|&k| self.cable_run_mm(items, k, routed_cuts));
                let in_stretches = unit.members.len() > 1 && unit.members.iter().all(|&k| self.item_attr(&items[k], "stretch-of").is_some());
                let cable_run = match core {
                    // (One that Ink did not lay does not say how long to cut it.)
                    Some((run, bodies)) => bodies.iter().all(|&k| self.stated_cut_mm(&items[k]).is_some()).then_some(*run),
                    None if !record.cable_assembly => None,
                    None if in_stretches => runs.sum(),
                    None => runs.flatten().reduce(f64::max),
                };
                // Body arguments can differ between occurrences of a single import.
                // Resolve each cut before choosing the vendor key, including assembly instances.
                let cut = match (unit.members.as_slice(), *source, record.rail_length_mm) {
                    // A call to an imported rail builder can supply entirely new data.
                    // Check before consolidation so a valid original keeps its own SKU.
                    ([k], "source_ref", Some(stock)) => {
                        let shape = self.item_body(&items[*k]).map_or(items[*k].shape, |body| body.shape);
                        let length = *rail_lengths.entry(shape).or_insert_with(|| measure_extent_mm(&self.doc.g, shape, ctx).map(|e| e[0]));
                        let reason = match length {
                            Some(mm) if mm == stock => None,
                            Some(mm) if mm > stock => Some(format!("short_stock: required {mm} mm > stock {stock} mm. Source a longer rail.")),
                            Some(mm) => Some(format!("Rail length mismatch: required {mm} mm, catalog {stock} mm. Confirm the hole pattern and cut.")),
                            None => Some(format!("Cannot confirm the required rail length against the {stock} mm catalog rail.")),
                        };
                        reason.map(|reason| {
                            Rc::new(CatalogRecord {
                                name: Some(format!("{} rail based on {}", length.map_or_else(|| "Unknown length".into(), |mm| format!("{mm} mm")), record.display_name())),
                                notes: vec![reason.clone()],
                                purchase_hold: Some(reason),
                                ..Default::default()
                            })
                        })
                    }
                    ([k], _, _) if record.profile_cut => self.stated_cut_mm(&items[*k]).and_then(|mm| record.profile_piece(mm)).map(Rc::new),
                    // One body or several (a flex and its stiffener, a body per conductor): one piece.
                    _ if record.cable_assembly => {
                        let drawn: Vec<usize> = unit.members.iter().copied().filter(|k| routed.contains_key(k)).collect();
                        let lays_out = |short| cable_run.is_some_and(|run| self.lays_out(items, &drawn, routed, run, short, opts));
                        // (A wire Ink did not lay has a route too, which nobody measured.)
                        let routed = !drawn.is_empty() || core.map_or(&unit.members, |(_, bodies)| bodies).iter().any(|&k| self.is_wire(&items[k]));
                        record.cable_piece(cable_run, routed, lays_out).map(Rc::new)
                    }
                    _ => None,
                };
                let recorded = record;
                let record = cut.as_ref().unwrap_or(record);
                // A kit can be grouped under its first member's record. Check every
                // local member, including a machined lid placed after its base.
                let disputed = if !matches!(batch.origin, Origin::Assembly) && matches!(*source, "shape_node_match" | "source_ref" | "catalog_scope" | "attr_spec") {
                    self.disputed_product(items, &unit.members, recorded, record, source)
                } else {
                    None
                };
                let record = disputed.as_ref().map_or(record, |d| &d.record);
                let key = record.key();
                for (other_path, other) in offers {
                    let other_key = other.record.key();
                    if key != other_key {
                        return Err(format!(
                            "conflicting offers for one kit: {path} selects {} {}, {other_path} selects {} {}. Choose the same offer for both members.",
                            key.0, key.1, other_key.0, other_key.1
                        ));
                    }
                }
                // A display name is not a purchase identity. Compare local geometry
                // (never the placed transform) and cut instructions for loose buys.
                // A disputed number cannot be consolidated with a confirmed part of that number.
                let source = disputed.as_ref().map_or(*source, |d| d.source);
                let configuration = match unit.members.as_slice() {
                    _ if disputed.is_some() => Some(ink::graph::Fingerprint::default().str(source).str(&recorded.ident()).value()),
                    // Consolidate repeats of a held request, keeping other requests of the same display name separate.
                    _ if source == MPN_CONFLICT
                        && let Some(reason) = &record.purchase_hold =>
                    {
                        Some(ink::graph::Fingerprint::default().str(reason).f64(record.mass_g.unwrap_or(-1.0)).value())
                    }
                    // A harness's ties and mounts are all of one kind, however far round each goes.
                    [k] if self.item_attr_text(&items[*k], self.item_body(&items[*k]), "harness").is_some() => None,
                    [k] if matches!(source, "attr_buy" | "attr_cut_stock") && record.mpn.is_none() && record.best_offer().is_none_or(|o| o.sku.is_none()) => {
                        let it = &items[*k];
                        let body = self.item_body(it).expect("explicit buys resolve from a body");
                        let mut fp = ink::graph::Fingerprint::default();
                        self.doc.g.fingerprint(&[body.shape], &ctx.params, false, &mut fp);
                        fp.str(body.of.as_ref().unwrap_or(&body.name));
                        for field in
                            CUT_LENGTHS.into_iter().chain(["links", "stock", "stock-note", "part-number", "material", "material-note", "supplier", "vendor", "url", "purchase-url"])
                        {
                            if let Some(value) = self.item_attr_text(it, Some(body), field).filter(|v| !crate::types::missing_identifier(v)) {
                                fp.str(field).str(&value);
                            } else if let Some(value) = self.item_attr_number(it, Some(body), field) {
                                fp.str(field).f64(value);
                            }
                        }
                        Some(fp.value())
                    }
                    // (Two chains sold by the link are two purchases, each its own count.)
                    _ if let Some((links, None)) = record.cable_chain => Some(links as u128),
                    _ => recorded.shared_number_length(record).map(|mm| u128::from(mm.to_bits())),
                };
                // A product placed through a mirror is its mirror image: the same product only where
                // it is proven to have a mirror plane of its own; otherwise it is not this line's.
                // (A wire bends as it is laid: it has no other hand.)
                let other_hand = (!unit.members.iter().all(|&k| self.is_wire(&items[k]))
                    && self.unit_inside_out(items, &batch.origin, unit, ctx)
                    && !matches!(unit.members.as_slice(), [k] if mirror::own_mirror_image(&self.doc.g, items[*k].shape, ctx, &mut proven)))
                .then(|| Rc::new(mirror_image(record)));
                // Keyed by the product it mirrors: two products of one name are two lines.
                let mirror_of = other_hand.as_ref().map(|_| key.clone());
                let (record, key) = match &other_hand {
                    Some(r) => (r, ((format!("{} (mirror image)", key.0), key.1, key.2), configuration)),
                    None => (record, (key, configuration)),
                };
                let line = lines.entry(key.clone()).or_insert_with(|| Line {
                    record: record.clone(),
                    qty: 0,
                    paths: Vec::new(),
                    item_indices: Vec::new(),
                    sources: BTreeSet::new(),
                    mirror_of: mirror_of.clone(),
                    cable_runs: Vec::new(),
                });
                if line.record.path != record.path && matches!(record.family.as_deref(), Some("htd5-belt" | "htd5-pulley")) {
                    Rc::make_mut(&mut line.record).purchase_hold = Some("Different records claim the same part number. Check the catalog imports.".into());
                }
                if !record.included_sizes_mm.is_empty() {
                    // One kit fitted at several of its sizes: say each, and weigh each piece where they differ.
                    let kit = Rc::make_mut(&mut line.record);
                    kit.mass_g = kit.mass_g.filter(|_| kit.mass_g == record.mass_g);
                    let more: Vec<_> = record.notes.iter().filter(|n| !kit.notes.contains(n)).cloned().collect();
                    kit.notes.extend(more);
                }
                if record.cable_assembly {
                    // One offer fills the whole line, so it must be one that reaches every run on it.
                    Rc::make_mut(&mut line.record).offers.retain(|o| record.offers.contains(o));
                }
                line.qty += record.cable_chain.and_then(|(_, lengths)| lengths).unwrap_or(1);
                line.cable_runs.extend(cable_run);
                line.sources.insert(source);
                if let Some(note) = notes.get(&unit.path) {
                    said.entry(record.key()).or_default().insert(note);
                }
                if uneven {
                    said.entry(record.key()).or_default().insert(super::placed::UNEVEN);
                }
                if batch.units.len() == 1 {
                    line.paths.extend(batch.paths(items));
                    line.item_indices.extend_from_slice(&batch.order);
                } else {
                    owner.extend(unit.members.iter().map(|&i| (i, key.clone())));
                }
            }
            if batch.units.len() > 1 {
                for k in batch.order {
                    let line = lines.get_mut(&owner[&k]).unwrap();
                    line.paths.push(items[k].label.clone());
                    line.item_indices.push(k);
                }
            }
        }
        // What comes with an offer is not bought beside it.
        let brought: Vec<_> = lines.iter().filter(|(_, l)| l.record.or_equal.is_some()).filter_map(|(key, l)| Some((key.clone(), l.record.includes.clone()?, l.qty))).collect();
        for (key, what, many) in brought {
            let mut left = many;
            for line in lines.values_mut().filter(|l| l.record.serves.as_ref() == Some(&what)) {
                let n = left.min(line.qty);
                (line.qty, left) = (line.qty - n, left - n);
            }
            if left < many {
                let note = format!("comes with its {what}: {} drawn, not bought apart", many - left);
                Rc::make_mut(&mut lines.get_mut(&key).expect("a line it is on").record).notes.push(note);
            }
        }
        lines.retain(|_, l| l.qty > 0);
        // One product drawn in two bodies that each name it, a motor's case and its shaft: only the design knows whether that is one.
        for (keys, pairs) in self.on_each_other(items, lines.iter().map(|(key, l)| (key, &*l.record, l.item_indices.as_slice())), &unit_of, ctx) {
            let lie = if pairs == 1 { "1 pair lies" } else { &format!("{pairs} pairs lie") };
            for key in keys {
                let note = format!("counted twice? {lie} on each other: if each is one part, (attr bom \"false\") on one of its bodies takes that off");
                Rc::make_mut(&mut lines.get_mut(&key).expect("a line it was given").record).notes.push(note);
            }
        }
        for super::needs::Needed { record, quantity, paths } in needed {
            let line = lines.entry((record.key(), None)).or_insert_with(|| Line {
                record,
                qty: 0,
                paths: Vec::new(),
                item_indices: Vec::new(),
                sources: BTreeSet::new(),
                mirror_of: None,
                cable_runs: Vec::new(),
            });
            line.qty += quantity;
            line.paths.extend(paths);
            line.sources.insert("needed");
        }
        for line in lines.values_mut().filter(|l| l.record.purchase_hold.is_none() && l.record.mpn.is_none() && l.record.manufacturer.is_none() && !l.item_indices.is_empty()) {
            let tie = |k: &usize| self.item_attr_text(&items[*k], self.item_body(&items[*k]), "harness").as_deref() == Some("tie");
            if line.item_indices.iter().all(tie) {
                let round: Vec<NodeId> = line.item_indices.iter().map(|&k| items[k].shape).collect();
                if let Some((one, bag)) = self.tie_that_fits(&round, ctx) {
                    let record = Rc::make_mut(&mut line.record);
                    (record.or_equal, record.pack_qty) = (Some(one), bag);
                    record.notes.retain(|n| n != crate::types::NO_MAKER);
                }
            }
        }
        // Cut lengths: the envelope of each placed piece of a stock line, each unique shape measured
        // once and all side by side.
        let stock_piece = |l: &Line| l.record.stock_length_mm.is_some() && !l.item_indices.is_empty() && l.item_indices.len() == l.qty;
        // Chain is bought by the link: a stated link count is exact, and so is the pitch path of a
        // loop drawn with a chain builder; only other drawn pieces are read from their envelope.
        let mut known_cuts: HashMap<usize, (f64, CutSource)> = HashMap::new();
        // Pieces of stock that bends, drawn by their own catalog file with no length to set.
        let mut whole_pieces: HashSet<usize> = HashSet::new();
        let mut cut_shapes: Vec<NodeId> = Vec::new();
        for l in lines.values().filter(|l| stock_piece(l)) {
            let joined = l.record.stock_kind() == StockKind::Joined;
            let pitch = l.record.chain_pitch_mm.filter(|_| joined);
            let bends = l.record.bends();
            for &k in &l.item_indices {
                let own = l.sources.contains("catalog_scope") && self.drawn_by_record(&items[k], &l.record);
                if !joined
                    && let Some(mm) = self
                        .stated_cut_mm(&items[k])
                        .or_else(|| self.end_span_mm(&items[k], ctx).filter(|_| !bends))
                        .or_else(|| self.stock_param_mm(&items[k], &l.record).filter(|_| own))
                {
                    known_cuts.insert(k, (mm, CutSource::Stated));
                    continue;
                }
                // Drawn with arguments, it is some cut of the stock, not the piece as sold.
                if bends && own && self.item_body(&items[k]).is_some_and(|b| b.of.is_none() && b.params.is_empty()) {
                    whole_pieces.insert(k);
                }
                let known = pitch.and_then(|p| {
                    if let Some(n) = self.stated_links(&items[k]) {
                        return Some((n as f64 * p, CutSource::Links(n)));
                    }
                    let body = self.item_body(&items[k])?;
                    self.drawn_chain_mm(body, p).map(|len| (len, CutSource::Builder))
                });
                match known {
                    Some(cut) => {
                        known_cuts.insert(k, cut);
                    }
                    None => cut_shapes.push(self.item_body(&items[k]).map_or(items[k].shape, |b| b.shape)),
                }
            }
        }
        cut_shapes.sort_unstable();
        cut_shapes.dedup();
        let g = &self.doc.g;
        let shape_extents: HashMap<NodeId, Option<[f64; 3]>> = cut_shapes.into_par_iter().with_max_len(1).map(|n| (n, measure_extent_mm(g, n, ctx))).collect();
        let mut built: Vec<(BuyItem, Option<(Vec<Weigh>, bool, bool, Option<String>)>)> = Vec::with_capacity(lines.len());
        let provenance = self.provenance(lines.values().filter_map(|l| l.record.path.as_deref()))?;
        for ((key, configuration), mut l) in lines {
            let source = l.sources.iter().copied().collect::<Vec<_>>().join("+");
            let single_qty_base = l.qty;
            let mut qty = single_qty_base.saturating_mul(units);
            let mut single_qty_for_compare = single_qty_base;
            let mut stock_bars_saved = 0usize;
            let mut single_sticks_for_compare = 0usize;
            let mut stock_note: Option<String> = None;
            let mut shop_prep: Option<String> = None;
            let mut installed_mass_override: Option<f64> = None;
            let mut stock_line = false;
            let is_attr_stock = l.sources.contains("attr_sku") || l.sources.contains("attr_buy") || l.sources.contains("attr_cut_stock") || l.sources.contains(MPN_CONFLICT);
            let mut loads = Vec::new();
            let mut packed_bar_summary: Option<String> = None;
            let mut by_step: Option<(CatalogRecord, f64)> = None;
            // A piece drawn in several bodies has no one length to read either, unless it is the
            // catalog's own product, sold whole.
            let sold_whole = |r: &CatalogRecord| l.sources.contains("catalog_scope") && r.best_offer().is_none_or(|o| o.length_price.is_none());
            let mut length_unknown = l.record.stock_length_mm.is_some() && l.record.bends() && !stock_piece(&l) && !sold_whole(&l.record);
            if let Some(stock_len_mm) = l.record.stock_length_mm
                && stock_piece(&l)
            {
                let kind = l.record.stock_kind();
                let link_mm = l.record.chain_pitch_mm.filter(|_| kind == StockKind::Joined);
                let (mut by_links, mut by_builder) = (0usize, 0usize);
                let cuts: Vec<f64> = l
                    .item_indices
                    .iter()
                    .filter_map(|&k| {
                        if let Some(&(len, how)) = known_cuts.get(&k) {
                            match how {
                                CutSource::Stated => {}
                                CutSource::Links(_) => by_links += 1,
                                CutSource::Builder => by_builder += 1,
                            }
                            return Some(len);
                        }
                        let shape = self.item_body(&items[k]).map_or(items[k].shape, |b| b.shape);
                        let ext = shape_extents[&shape];
                        if l.record.bends() {
                            // A catalog piece with no length of its own is bought whole, as sold.
                            return ext.and_then(|e| l.record.straight_length_mm(e)).or_else(|| whole_pieces.contains(&k).then_some(stock_len_mm));
                        }
                        let ext = ext?;
                        Some(cut_length_mm(ext, kind, l.record.chain_plate_height_mm)).filter(|len| *len > 0.0 && len.is_finite())
                    })
                    .collect();
                let kerf = kind.kerf_mm();
                let measured_all = cuts.len() == l.item_indices.len();
                length_unknown = !measured_all && l.record.bends();
                let mut single_loads = Vec::new();
                if kind != StockKind::Joined {
                    let required = cuts.iter().copied().fold(0.0, f64::max);
                    if let Some(reason) = l.record.short_stock(required) {
                        let rec = Rc::make_mut(&mut l.record);
                        rec.notes.push(reason.clone());
                        rec.purchase_hold = Some(match rec.purchase_hold.take() {
                            Some(hold) => format!("{hold} {reason}"),
                            None => reason,
                        });
                        rec.shop_prep = Some(format!("Source continuous pieces (mm): {}", cuts.iter().map(f64::to_string).collect::<Vec<_>>().join(", ")));
                        rec.offers.clear();
                        rec.mass_g = None;
                    } else if measured_all {
                        single_loads = catalog::bar_loads(cuts.clone(), stock_len_mm, kerf);
                        loads = if units == 1 {
                            single_loads.clone()
                        } else {
                            let batch_cuts: Vec<f64> = cuts.iter().copied().cycle().take(cuts.len().saturating_mul(units)).collect();
                            catalog::bar_loads(batch_cuts, stock_len_mm, kerf)
                        };
                    }
                }
                // An envelope reads a turned piece short of its length.
                if l.record.purchase_hold.is_none() && l.item_indices.iter().all(|k| known_cuts.contains_key(k)) {
                    by_step = l.record.sold_by_step();
                }
                if by_step.is_some() && kind == StockKind::Joined {
                    let total: f64 = cuts.iter().sum();
                    single_loads = vec![total];
                    loads = vec![total * units as f64];
                }
                let exact_chain = kind == StockKind::Joined && measured_all && by_links + by_builder == cuts.len();
                if measured_all
                    && match kind {
                        _ if by_step.is_some() => true,
                        StockKind::Joined => cuts.iter().any(|&mm| mm < stock_len_mm * 0.995 || (exact_chain && mm > stock_len_mm)),
                        _ => !loads.is_empty() && cuts.iter().any(|&mm| mm < stock_len_mm - 1e-6),
                    }
                {
                    // Steps cover the packed lengths, or each cut ordered on its own where the kerf
                    // between packed cuts would take one more.
                    let steps = |packed: &[f64], builds: usize| {
                        by_step.as_ref().map(|(_, step)| catalog::length_steps(packed, *step).min(catalog::length_steps(&cuts, *step).saturating_mul(builds)))
                    };
                    let single_sticks = steps(&single_loads, 1).unwrap_or_else(|| match kind {
                        StockKind::Joined => catalog::joined_stock_count(&cuts, stock_len_mm),
                        StockKind::Flexible | StockKind::Rigid => single_loads.len(),
                    });
                    let sticks = steps(&loads, units).unwrap_or_else(|| match kind {
                        StockKind::Joined if units > 1 => {
                            let batch_cuts: Vec<f64> = cuts.iter().copied().cycle().take(cuts.len().saturating_mul(units)).collect();
                            catalog::joined_stock_count(&batch_cuts, stock_len_mm)
                        }
                        StockKind::Joined => single_sticks,
                        StockKind::Flexible | StockKind::Rigid => loads.len(),
                    });
                    single_sticks_for_compare = single_sticks;
                    single_qty_for_compare = single_sticks;
                    stock_bars_saved = single_sticks.saturating_mul(units).saturating_sub(sticks);
                    let single_total_cut_mm: f64 = cuts.iter().sum();
                    let total_cut_mm = single_total_cut_mm * units as f64;
                    qty = sticks;
                    stock_line = true;
                    let cut_list = cuts
                        .iter()
                        .zip(&l.item_indices)
                        .map(|(c, k)| match known_cuts.get(k) {
                            Some((_, CutSource::Stated)) => c.to_string(),
                            _ => format!("{c:.1}"),
                        })
                        .collect::<Vec<_>>()
                        .join(" + ");
                    let n = cuts.len();
                    let total_n = n.saturating_mul(units);
                    let (unit, unit_plural, how) = match kind {
                        StockKind::Joined => ("length", "lengths", "joined across lengths with connecting links, so only the total counts".to_owned()),
                        StockKind::Flexible => ("length", "lengths", format!("{kerf} mm blade / tube-cutter kerf per cut")),
                        StockKind::Rigid => ("bar", "bars", format!("{kerf:.0} mm saw kerf per cut")),
                    };
                    let unit_word = if sticks == 1 { unit } else { unit_plural };
                    let bought = match &by_step {
                        Some((_, step)) => format!("{sticks} × {} mm", catalog::fmt_size(*step)),
                        None => format!("{sticks} × {stock_len_mm:.1} mm"),
                    };
                    let exact_links_of = |k: usize, len_mm: f64| -> Option<u32> {
                        match known_cuts.get(&k) {
                            Some((_, CutSource::Links(links))) => Some(*links),
                            Some((_, CutSource::Builder)) if kind == StockKind::Joined => {
                                let p = link_mm?;
                                let est = (len_mm / p).round();
                                (est >= 1.0 && (len_mm - est * p).abs() < 0.05).then_some(est as u32)
                            }
                            _ => None,
                        }
                    };
                    let (mut note, prep_detail) = if units == 1 && n == 1 && kind == StockKind::Joined {
                        let k = l.item_indices[0];
                        let detail = if let Some(links) = exact_links_of(k, total_cut_mm) {
                            match self.drive_connecting_links(&items[k]) {
                                Some(c) => {
                                    let cl = if c == 1 { "connecting link" } else { "connecting links" };
                                    format!("{links} links, {total_cut_mm:.1} mm; + {c} {cl} = {} pitches", links + c)
                                }
                                None => format!("{links} links, {total_cut_mm:.1} mm"),
                            }
                        } else {
                            format!("{total_cut_mm:.1} mm")
                        };
                        (format!("1 cut piece ({detail}; {how}) from {bought} stock {unit_word}"), detail)
                    } else if units > 1 {
                        let detail = format!("{units} × [{cut_list}] = {total_cut_mm:.1} mm");
                        let mut note = format!("{total_n} cut piece(s) ({detail}; {how}) from {bought} stock {unit_word}");
                        if stock_bars_saved > 0 {
                            let saved_word = if stock_bars_saved == 1 { unit } else { unit_plural };
                            note.push_str(&format!("; batch nesting saves {stock_bars_saved} {saved_word} vs {}", single_sticks * units));
                        }
                        (note, detail)
                    } else {
                        let detail = if kind == StockKind::Joined && by_links == n {
                            let link_counts: Vec<u32> = l.item_indices.iter().zip(&cuts).filter_map(|(&k, &c)| exact_links_of(k, c)).collect();
                            let total_links: u32 = link_counts.iter().sum();
                            let list = link_counts.iter().map(|c| format!("{c} links")).collect::<Vec<_>>().join(" + ");
                            format!("{list} = {total_links} links, {total_cut_mm:.1} mm")
                        } else {
                            format!("{cut_list} = {total_cut_mm:.1} mm")
                        };
                        (format!("{n} cut piece(s) ({cut_list} = {total_cut_mm:.1} mm; {how}) from {bought} stock {unit_word}"), detail)
                    };
                    if let Some(pitch) = link_mm.filter(|_| by_links > 0) {
                        note.push_str(&format!("; {by_links} piece(s) from their stated link count × {pitch} mm pitch"));
                    }
                    if by_builder > 0 {
                        note.push_str(&format!("; {by_builder} drawn piece(s) measured along their chain builder's pitch path"));
                    }
                    if kind == StockKind::Joined && by_links + by_builder < n {
                        let rest = n - by_links - by_builder;
                        note.push_str(&format!("; {rest} drawn piece(s) estimated from their envelope (a closed loop read as a stadium: exact on two equal sprockets only)"));
                    }
                    packed_bar_summary = Some(format!("from {bought} {unit_word}"));
                    let verb = if kind == StockKind::Joined { "Break to length" } else { "Cut to length" };
                    let piece_word = if total_n == 1 { "piece" } else { "pieces" };
                    shop_prep = Some(format!("{verb}: {total_n} {piece_word} ({prep_detail}) from {bought} {unit_word}"));
                    if let Some(bar_g) = l.record.mass_g {
                        let cut_g = round_money(bar_g * (total_cut_mm / stock_len_mm));
                        installed_mass_override = Some(cut_g);
                        note.push_str(&format!(" (installed cut mass {cut_g:.1} g; 1 full {unit} = {bar_g:.1} g)"));
                    } else if let Some(g_per_m) = l.record.mass_g_per_m {
                        let cut_g = round_money(total_cut_mm / 1000.0 * g_per_m);
                        installed_mass_override = Some(cut_g);
                        note.push_str(&format!(" (installed mass {cut_g:.1} g at {g_per_m} g/m)"));
                    }
                    if let Some((_, step)) = &by_step {
                        note.push_str(&format!("; the supplier sells whole {} mm steps, so the order is rounded up to {sticks}", catalog::fmt_size(*step)));
                        if sticks < catalog::length_steps(&loads, *step) {
                            note.push_str(", with each cut ordered as its own piece");
                        }
                    }
                    stock_note = Some(note);
                }
                // A near-full chain still needs its length for offcut matching even when
                // there is no cutting instruction. Never expand an unbounded modeled length.
                if exact_chain && by_step.is_none() && qty > 0 && qty <= cuts.len().saturating_mul(units) {
                    loads = vec![stock_len_mm; qty - 1];
                    loads.push(cuts.iter().sum::<f64>() * units as f64 - (qty - 1) as f64 * stock_len_mm);
                }
            }
            if length_unknown {
                l.record = Rc::new(l.record.unknown_length(qty));
            }
            let step_mm = by_step.map(|(rec, step)| {
                l.record = Rc::new(rec);
                step
            });
            let mut item = catalog::buy_item(&l.record, qty, &source, capped(l.paths));
            let pair = batch_acc.is_some().then(|| {
                let single_item = catalog::buy_item(&l.record, single_qty_for_compare, &source, Vec::new());
                let linear_bars_item =
                    (stock_line && stock_bars_saved > 0).then(|| catalog::buy_item(&l.record, single_sticks_for_compare.saturating_mul(units), &source, Vec::new()));
                (single_item, item.clone(), linear_bars_item.map(|lb| (lb, stock_bars_saved)))
            });
            if let Some((vendor, ident, _)) = &l.mirror_of {
                item.id = format!("mirror:{}:{}", catalog::slug(vendor), catalog::slug(ident));
            }
            if let Some(id) = configuration {
                item.id.push_str(&format!(":{id:032x}"));
            }
            if let (Some(pairs), Some((single, batch, linear))) = (batch_acc.as_mut(), pair) {
                pairs.push(super::BatchPair { single, batch, linear });
            }
            if let Some((path, trust)) = l.record.path.as_deref().and_then(|p| provenance.get(p)) {
                item.catalog_path = Some(path.clone());
                item.trust = Some(trust.clone());
            }
            // Without a stock size, each stated cut is a separate piece. Match it before
            // crediting inventory, even when the seller and SKU came from the design.
            if is_attr_stock && !l.record.cable_assembly && packed_bar_summary.is_none() && item.effective_pack_qty().is_none() {
                let cuts: Vec<_> = l.item_indices.iter().filter_map(|&k| self.stated_cut_mm(&items[k])).collect();
                if !cuts.is_empty() && (cuts.len() != l.item_indices.len() || !item.quantity.is_multiple_of(cuts.len())) {
                    length_unknown = true;
                } else if !cuts.is_empty() {
                    if loads.is_empty() {
                        loads = cuts.iter().copied().cycle().take(item.quantity).collect();
                    }
                    item.cuts_mm = cuts.into_iter().map(round3).collect();
                }
            }
            let offer = l.record.offers.get(item.offer_index);
            item.stock_requirement = Some(crate::bench::StockRequirement {
                order: Some(built.len()),
                unknown_length: length_unknown || (stock_line && loads.is_empty()),
                loads_mm: loads,
                step_mm,
                min_qty: offer.and_then(|o| o.min_qty).filter(|&m| m > 1),
                min_packs: offer.and_then(|o| o.min_packs).filter(|&m| m > 1),
            });
            item.status = l.item_indices.iter().find_map(|&k| {
                let body = self.item_body(&items[k]);
                self.item_attr_text(&items[k], body, "status")
            });
            for note in l.item_indices.iter().flat_map(|&k| self.design_notes(&items[k], |key, _| BOUGHT_READS.contains(&key))) {
                // (A description may be the line's name already.)
                if !item.design_notes.contains(&note) && note.strip_prefix("description: ") != Some(&item.name) {
                    item.design_notes.push(note);
                }
            }
            if item.purchase_hold.is_none() {
                match self.catalog_match(&l.record, &item, items, &l.item_indices) {
                    Ok(checked) => item.catalog_match = checked,
                    Err(why) => item.purchase_hold = Some(why),
                }
            }
            catalog::allocate(stock, &mut item, &l.record);
            if shop_prep.is_some() {
                item.shop_prep = shop_prep;
            }
            if let Some(cut_g) = installed_mass_override {
                item.total_mass_g = Some(cut_g);
            }
            if let Some(note) = stock_note {
                append_note(&mut item, note);
            }
            for note in said.get(&key).into_iter().flatten() {
                append_note(&mut item, (*note).to_owned());
            }
            if l.record.cable_assembly && l.record.purchase_hold.is_none() {
                append_note(&mut item, cable_runs_note(&l.record, l.cable_runs));
                let on_line = |bodies: &[String]| l.item_indices.iter().any(|&k| bodies.contains(&items[k].label));
                let pins: Vec<&str> = self.other_ends.iter().filter(|(bodies, _)| on_line(bodies)).map(|(_, pin)| pin.as_str()).collect();
                if let Some(contact) = l.record.own_contact.as_deref().filter(|_| !pins.is_empty()) {
                    append_note(&mut item, other_ends_note(contact, &pins));
                }
            }
            // A cable assembly's stated run picks its length: never a cut instruction.
            if is_attr_stock && !l.record.cable_assembly {
                self.attr_stock_notes(items, &l.item_indices, &mut item, packed_bar_summary);
            }
            if let Some(prep) = item.wire_spool_prep(harnesses) {
                item.shop_prep = Some(prep);
            }
            if !self.modified.is_empty() {
                self.modification_notes(items, &l.item_indices, &mut item);
            }
            if let Some(net) = item.on_bench.as_mut().and_then(|m| m.remaining.as_mut()) {
                net.catalog_path.clone_from(&item.catalog_path);
                net.trust.clone_from(&item.trust);
                net.catalog_match.clone_from(&item.catalog_match);
                net.shop_prep.clone_from(&item.shop_prep);
                net.design_notes.clone_from(&item.design_notes);
                net.status.clone_from(&item.status);
                if stock_line {
                    net.total_mass_g = item.total_mass_g;
                }
            }
            let mut doubts = BTreeSet::new();
            for &k in &l.item_indices {
                if let Some(d) = self.mass_doubt(&items[k]) {
                    doubts.insert(d);
                }
            }
            for d in doubts {
                append_note(&mut item, format!("Its mass is in doubt: {d}"));
            }
            let any_refused = l.item_indices.iter().any(|&k| self.unweighed.contains_key(&items[k].label));
            let leads_note_if_weighed = if any_refused { None } else { self.omitted_leads_note(items, &l.item_indices, &l.record, &mut item) };
            let weigh = if any_refused {
                weigh_none(&mut item);
                None
            } else if opts.skip_volume {
                None
            } else if item.total_mass_g.is_none() {
                let from_model = !l.item_indices.is_empty() && l.item_indices.iter().all(|&k| self.weight(&items[k], self.item_body(&items[k])).is_from_model());
                self.weigh_inputs(items, &l.item_indices, &l.record).map(|w| (w, stock_line, from_model, leads_note_if_weighed))
            } else {
                // Keep the catalog record's maker weight when it is present and `ink mass` did not refuse the placed part.
                None
            };
            built.push((item, weigh));
        }
        Ok((Pending { built }, batch_acc))
    }

    /// Whether a bought unit is placed through a mirror: an assembly product by its own placement
    /// (the placements down to its path), a body by its own.
    fn unit_inside_out(&self, items: &[Item], origin: &Origin, unit: &Occurrence<Purchase>, ctx: &Ctx) -> bool {
        let g = &self.doc.g;
        match origin {
            Origin::Assembly => {
                let Some(&k) = unit.members.first() else { return false };
                let above = |path: &str| unit.path == path || unit.path.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'));
                items[k].links.iter().filter(|l| above(&l.path)).filter(|l| mirror::inside_out(g, &l.at, ctx)).count() % 2 == 1
            }
            Origin::Body | Origin::Parts { .. } => unit.members.iter().any(|&k| items[k].instance.as_ref().is_some_and(|(_, xf)| mirror::inside_out(g, xf, ctx))),
        }
    }

    /// Count operations per modified member, not per order (some kits may be untouched).
    fn modification_notes(&self, items: &[Item], indices: &[usize], item: &mut BuyItem) {
        let mut counts = BTreeMap::new();
        for &k in indices {
            let it = &items[k];
            let Some(body) = self.item_body(it) else { continue };
            let Some(member) = self.modified.get(body.name.as_str()) else { continue };
            let details = ["process", "fabrication", "material-note"].iter().filter_map(|key| self.item_attr_text(it, Some(body), key)).collect::<Vec<_>>();
            let operation = if details.is_empty() { format!("Cut as modeled ({})", body.name) } else { details.join(", ") };
            *counts.entry((member, operation)).or_insert(0) += 1;
        }
        if !counts.is_empty() && item.unit_mass_g.is_some() {
            append_note(item, "Catalog mass is for the product as supplied, before machining".into());
        }
        for ((member, operation), count) in counts {
            let prep = item.shop_prep.get_or_insert_default();
            if !prep.is_empty() {
                prep.push_str("; ");
            }
            prep.push_str(&format!("{count} × {member}: {operation}"));
        }
    }

    /// Note when a buy line's weight leaves out a cable or motor leads (or includes a cable that the
    /// modeled body omits). Returns a deferred note for lines whose mass is only filled in `Pending::finish`.
    fn omitted_leads_note(&self, items: &[Item], indices: &[usize], record: &CatalogRecord, item: &mut BuyItem) -> Option<String> {
        use ink::lang::materials::{fmt_grams, unrouted_leads_desc};
        if indices.is_empty() {
            return None;
        }
        let mut any_published = false;
        let mut any_weighed = false;
        let mut head_mass_g: Option<f64> = None;
        let mut port_desc: Option<String> = None;
        for &k in indices {
            let it = &items[k];
            let is_pub = self.doc.density_by_mass(&it.attrs).is_some();
            any_published |= is_pub;
            match self.weight(it, self.item_body(it)) {
                Weight::Mass(g) if g > 0.0 => {
                    any_weighed = true;
                    if is_pub && head_mass_g.is_none() {
                        head_mass_g = Some(g);
                    }
                }
                Weight::Density(..) | Weight::Spatial(_) => any_weighed = true,
                _ => {}
            }
            if port_desc.is_none() {
                port_desc = unrouted_leads_desc(self.doc, self.ctx, it, is_pub);
            }
        }
        let cable = record.leads.cable_desc.as_deref().or(port_desc.as_deref());
        if let Some(full_g) = record.mass_g
            && item.total_mass_g.is_some()
        {
            if let Some(ref why) = record.leads.mass_excludes_leads {
                append_note(item, format!("catalog mass ({} g) leaves out cable/leads: {why}", fmt_grams(full_g)));
            } else if let (Some(pub_g), Some(cable)) = (head_mass_g, cable)
                && pub_g < full_g * 0.95
            {
                append_note(item, format!("catalog mass ({} g) includes its {cable}; modeled body weighs {} g without it", fmt_grams(full_g), fmt_grams(pub_g)));
            } else if !any_published
                && any_weighed
                && let Some(cable) = cable
            {
                append_note(item, format!("catalog mass ({} g) includes its {cable}; modeled body leaves it out", fmt_grams(full_g)));
            }
            return None;
        }
        // No published mass in the record: BOM falls back to model volume × density.
        if !any_published
            && record.mass_g.is_none()
            && let Some(cable) = port_desc
        {
            return Some(format!("mass leaves out its {cable} (modeled body only)"));
        }
        None
    }

    /// How to weigh a line's placed bodies: each as `ink mass` does (`weight`), else by its material's name, else the
    /// record's material. `None` when any body has none: a partial sum would understate the line.
    fn weigh_inputs(&self, items: &[Item], indices: &[usize], record: &CatalogRecord) -> Option<Vec<Weigh>> {
        let record_density = record.material.as_deref().and_then(fab::material_density).map(|d| d.0);
        indices
            .iter()
            .map(|&k| {
                let it = &items[k];
                let body = self.item_body(it);
                let shape = body.map_or(it.shape, |b| b.shape);
                match self.weight(it, body) {
                    Weight::Mass(g) => Some(Weigh::Stated(g)),
                    Weight::Density(rho, by_mass) => Some(Weigh::Measure(shape, rho, by_mass)),
                    Weight::Spatial(rho) => Some(Weigh::Spatial(shape, rho)),
                    Weight::Refused => None,
                    Weight::Unsaid => {
                        let named = self.item_attr_text(it, body, "material").and_then(|m| fab::material_density(&m)).map(|d| d.0);
                        Some(Weigh::Measure(shape, named.or(record_density)?, false))
                    }
                }
            })
            .collect()
    }

    /// The link count a chain body states: `(attr links N)`, or "N links" in its stock prose.
    fn stated_links(&self, it: &Item) -> Option<u32> {
        let body = self.item_body(it);
        if let Some(n) = self.item_attr_number(it, body, "links").filter(|n| n.fract() == 0.0 && *n >= 1.0) {
            return Some(n as u32);
        }
        ["stock", "part-number", "stock-note", "cut-length", "length"].iter().filter_map(|k| self.item_attr_text(it, body, k)).find_map(|t| links_in(&t))
    }

    /// Connecting links stated by a solved `(drive ... (chain ...))` body.
    fn drive_connecting_links(&self, it: &Item) -> Option<u32> {
        let body = self.item_body(it);
        let n = self.item_attr_data(it, body, "drive")?.get("connecting_links")?.as_u64()?;
        u32::try_from(n).ok().filter(|&c| c > 0)
    }

    /// Shop prep and notes of a line resolved from `attr sku` / `attr stock` / buy tags.
    fn attr_stock_notes(&self, items: &[Item], indices: &[usize], item: &mut BuyItem, packed_bar_summary: Option<String>) {
        let mut extra: Vec<String> = Vec::new();
        let mut prep_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
        for &k in indices {
            let it = &items[k];
            let body = self.item_body(it);
            let get = |key: &str| self.item_attr_text(it, body, key);
            let cut_len = CUT_LENGTHS.iter().find_map(|key| get(key).or_else(|| self.item_attr_number(it, body, key).map(|v| format!("{} mm", super::custom::round3(v)))));
            let part_label = body.map(|b| super::display_name(&b.name)).unwrap_or_default();
            let prep_clause = get("stock")
                .and_then(|s| s.split_once(',').map(|(_, rest)| rest.trim().to_owned()).filter(|r| !r.is_empty()).or(Some(s)))
                .or_else(|| cut_len.as_ref().filter(|_| item.source != MPN_CONFLICT).map(|c| format!("cut to {c}")))
                .or_else(|| get("part-number").and_then(|pn| pn.split_once(',').map(|(_, rest)| rest.trim().to_owned()).filter(|r| !r.is_empty())));
            if let Some(prep) = prep_clause {
                *prep_counts.entry((part_label, prep)).or_default() += 1;
            }
            for key in ["part-number", "stock-note", "stock", "cut-length-mm", "cut-length", "length", "material-note"] {
                let val = get(key)
                    .or_else(|| CUT_LENGTHS.contains(&key).then(|| self.item_attr_number(it, body, key).map(|v| format!("length {} mm", super::custom::round3(v)))).flatten());
                if let Some(v) = val
                    && !v.eq_ignore_ascii_case(&item.name)
                    && item.sku.as_deref().is_none_or(|s| !v.eq_ignore_ascii_case(s))
                    && item.mpn.as_deref().is_none_or(|m| !v.eq_ignore_ascii_case(m))
                    && !extra.iter().any(|e| e == &v)
                {
                    extra.push(v);
                }
            }
        }
        if !prep_counts.is_empty() {
            let multi_distinct = prep_counts.len() > 1;
            let prep_lines: Vec<String> =
                prep_counts.into_iter().map(|((label, prep), n)| if multi_distinct && !label.is_empty() { format!("{n} × {label}: {prep}") } else { prep }).collect();
            let mut joined = prep_lines.join("; ");
            if let Some(bar) = packed_bar_summary {
                joined.push_str(&format!(" ({bar})"));
            }
            item.shop_prep = Some(joined);
        }
        if !extra.is_empty() {
            append_note(item, extra.join("; "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_chain_loops_run_their_pitch_path_and_straight_stock_its_longest_side() {
        // #25 loop on two 38T sprockets (pitch dia 76.9) at 736.6 centres, 7.62 pin length, 6 mm plates:
        // pitch path 2 c + pi D = 1715.3 mm; the envelope is (c + D + h) x (D + h) x pin length.
        let (c, d, h, t) = (736.6, 76.9, 6.0, 7.62);
        let exact = 2.0 * c + std::f64::consts::PI * d;
        let len = cut_length_mm([t, d + h, c + d + h], StockKind::Joined, Some(h));
        assert!((len - exact).abs() < 1e-9, "{len}");
        // Without the plate height, the loop's thickness stands in for it (within 2 %).
        let len = cut_length_mm([12.8, d + h, c + d + h], StockKind::Joined, None);
        assert!((len - exact).abs() < 0.02 * exact, "{len}");
        // A straight chain strip, and rigid / flexible stock, use their longest side.
        assert_eq!(cut_length_mm([6.0, 7.62, 400.0], StockKind::Joined, Some(6.0)), 400.0);
        assert_eq!(cut_length_mm([4.0, 4.0, 4.4], StockKind::Flexible, None), 4.4);
        assert_eq!(cut_length_mm([25.4, 50.8, 850.9], StockKind::Rigid, None), 850.9);
    }

    #[test]
    fn stated_link_counts_are_read_from_stock_prose() {
        assert_eq!(links_in("WCP-0764 #25 chain 10 ft, cut 56 links"), Some(56));
        assert_eq!(links_in("WCP-0767 #25H roller chain, 338 links (one 10 ft box)"), Some(338));
        assert_eq!(links_in("a 120-link loop"), Some(120));
        assert_eq!(links_in("WCP-0764 #25 roller chain, broken to length"), None);
        assert_eq!(links_in("links 12"), None);
    }
}
