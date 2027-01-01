//! Custom fabrication routing: CNC / sheet / laser (with live Rung 4 flat + bent sheet batching) and 3D print.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{CadExporter, PrintExporter, lane_workers};
use crate::adapter::{AdapterContext, CustomFabRequest, CustomProcessKind, OrderFormat, VendorRegistry};
use crate::bom::command::MakeFile;
use crate::bom::{FabProcess, MachinedPart, PrintPart};
use crate::par::{Semaphore, ordered_map, spawn_scoped};
use crate::schema::{HandoffAction, PreflightReport, PreflightStatus, PriceFreshness, PricingInfo, ProcurementHandoff, ProcurementItem, Rung, SafetyInvariant};

/// The material as a shop is asked for it: with the temper that its note gives, or else the one that Ink checks the name as.
fn stock_material(part: &MachinedPart) -> String {
    let noted = noted_material(part);
    if part.process.is_sheet_or_laser() && first_temper(&noted).is_some() {
        return noted;
    }
    match first_temper(&noted).or_else(|| library_temper(&part.material)).filter(|_| first_temper(&part.material).is_none()) {
        Some(temper) => format!("{}-{}", part.material, temper.to_ascii_lowercase()),
        None => part.material.clone(),
    }
}

fn noted_material(part: &MachinedPart) -> String {
    let mut material = part.material.clone();
    if let Some(note) = part.material_note.as_deref() {
        crate::adapter::apply_aluminum_note(&mut material, note);
    }
    material
}

/// The tempers that Ink's material library gives the strength of, by its name for the alloy alone.
const LIBRARY_TEMPERS: [(&str, &str); 4] = [("aluminum-6061", "T6"), ("aluminum-7075", "T6"), ("aluminum-6063", "T5"), ("aluminum-5052", "H32")];

pub(super) fn library_temper(material: &str) -> Option<&'static str> {
    LIBRARY_TEMPERS.iter().find(|(name, _)| material.eq_ignore_ascii_case(name)).map(|(_, temper)| *temper)
}

fn first_temper(text: &str) -> Option<&str> {
    crate::adapter::sheet_tempers(text).next()
}

/// How a part's material note disagrees with its stock, naming the grade or tempers involved.
/// Any number a sheet's note puts where a grade could be counts, so a stray part or team number in
/// the note stops the quote too: naming it is what lets the designer reword the note.
fn conflicting_stock(part: &MachinedPart) -> Option<String> {
    let note = part.material_note.as_deref()?;
    let grades = crate::adapter::sheet_grades;
    let stock = noted_material(part);
    let mut tempers = crate::adapter::sheet_tempers(&stock);
    if let Some(first) = tempers.next()
        && let Some(other) = tempers.find(|other| !first.eq_ignore_ascii_case(other))
    {
        return Some(format!("tempers {first} and {other} disagree between {} and the material note “{note}”", part.material));
    }
    // A note that names another temper than the part is checked as is of another part.
    if let Some(checked) = first_temper(&part.material).or_else(|| library_temper(&part.material))
        && let Some(other) = crate::adapter::sheet_tempers(&stock).find(|t| !crate::adapter::one_temper(t, checked))
    {
        return Some(format!("temper {other} of the material note “{note}” is not the {checked} that {} is checked as", part.material));
    }
    let check_grade = grades(&stock).next().is_some() || crate::adapter::aluminum(&stock);
    let other = |g: &&str| !grades(&stock).any(|m| m.eq_ignore_ascii_case(g));
    grades(note)
        .find(other)
        .filter(|_| check_grade && part.process.is_sheet_or_laser())
        .map(|g| format!("the material note “{note}” names grade {g}, which is not {}", part.material))
}

/// What a part's order line is known by: a thin bill gives no id, and the name stands for it.
pub(super) fn line_id<'a>(id: &'a str, name: &'a str) -> &'a str {
    if id.is_empty() { name } else { id }
}

/// Does no word of the design say what a part is made of? A bill then has a guess there, or "unspecified".
pub(super) fn material_unsaid(material: &str, inferred: bool) -> bool {
    inferred || crate::bom::missing_identifier(material)
}

/// What a machined part's design leaves open, so that nobody can be asked for it as it stands.
pub(super) fn unsettled(part: &MachinedPart) -> Option<String> {
    if part.process_inferred {
        return Some(format!("the design does not say how it is made, {} is assumed", part.process.label()));
    }
    if material_unsaid(&part.material, part.material_inferred) {
        return Some(format!("its material is not said, only \"{}\"", part.material));
    }
    let stock = noted_material(part);
    conflicting_stock(part)
        .or_else(|| super::notes::material_open(&stock))
        .or_else(|| super::notes::unread_of_machined(part, &stock))
        .or_else(|| (part.unresolved_fold && part.process.is_sheet_or_laser()).then(|| "its bend count is unknown".to_owned()))
}

fn process_kind(part: &MachinedPart) -> CustomProcessKind {
    match part.process {
        FabProcess::SheetMetal => CustomProcessKind::SheetMetal,
        FabProcess::LaserCut => CustomProcessKind::LaserCut,
        FabProcess::CncMill | FabProcess::CncTurn => CustomProcessKind::CncMachining,
    }
}

/// Use the same grade, gauge, flat blank and bend count in the plan and upload.
fn machined_request(part: &MachinedPart, cad_file: Option<PathBuf>, shop: Option<&dyn OrderFormat>, ctx: &AdapterContext<'_>) -> CustomFabRequest {
    let thickness_mm = part.effective_sheet_thickness_mm();
    let (envelope_mm, formed_envelope) = CustomFabRequest::measured_envelope(part, thickness_mm);
    CustomFabRequest {
        line_id: part.id.clone(),
        part_name: part.name.clone(),
        process: Some(process_kind(part)),
        material: stock_material(part),
        quantity: part.quantity.max(1),
        envelope_mm,
        formed_envelope,
        thickness_mm,
        bend_count: part.bend_count.unwrap_or(0),
        solid_volume_mm3: part.solid_volume_cm3.filter(|v| v.is_finite() && *v > 0.0).map(|cm3| cm3 * 1000.0),
        cad_file,
        make_file: ctx.list.and_then(|l| l.machined_file(part, shop.is_some_and(|a| a.id() == "fabworks_mcp"))),
        ..Default::default()
    }
}

struct MachinedJob<'a> {
    index: usize,
    shop: Option<&'a dyn OrderFormat>,
    cad: Result<Option<PathBuf>, String>,
    unknown_stock: bool,
}

/// Group independent checks by shop. One plan can contain hundreds of lines,
/// but each shop needs only one connection to Ink per batch. Keep per-part
/// failures and manual instructions separate, even after a failed cart.
fn route_machined(parts: &[MachinedPart], jobs: Vec<MachinedJob<'_>>, ctx: &AdapterContext<'_>) -> Vec<(usize, ProcurementHandoff)> {
    let mut batches = BTreeMap::<&str, (Vec<usize>, Vec<CustomFabRequest>)>::new();
    let mut out = Vec::new();
    let mut failed_exports = BTreeMap::new();
    // Prepare manual instructions first. A timeout must leave the same shop,
    // files and item labels on screen, including for a single-shop retry.
    let local = AdapterContext { suppliers: None, ..ctx.clone() };
    for MachinedJob { index, shop, cad, unknown_stock } in jobs {
        let part = &parts[index];
        let cad = cad.unwrap_or_else(|error| {
            failed_exports.insert(index, error);
            None
        });
        let fallback = |err| {
            let make_file = ctx.list.and_then(|list| list.machined_file(part, false));
            custom_fallback_handoff(&part.id, &part.name, part.process.label(), &part.material, part.quantity, make_file.as_ref(), err)
        };
        let manual = if let Some(conflict) = conflicting_stock(part) {
            Some(format!(
                "Resolve the grade or temper conflict before quoting: {conflict}. Set the material to the stock grade you need, and keep only that grade, its temper and the thickness in the note (reword any other number there)."
            ))
        } else if part.unresolved_fold && part.process.is_sheet_or_laser() {
            Some("Unknown bend count. Give the sheet a named definition, or supply a verified folded STEP and specify the bends.".to_owned())
        } else {
            None
        };
        let mut h = if let Some(why) = manual {
            let mut h = custom_fallback_handoff(
                &part.id,
                &part.name,
                if part.process.is_sheet_or_laser() { "sheet metal" } else { part.process.label() },
                &part.material,
                part.quantity,
                None,
                Some(why.clone()),
            );
            h.handoff = HandoffAction::OpenLinks { links: Vec::new(), instructions: why };
            h
        } else if let Some(shop) = shop {
            let request = machined_request(part, cad, Some(shop), ctx);
            let mut handoff = shop.handoff_custom(&request, &local).unwrap_or_else(|e| fallback(Some(e)));
            if !unknown_stock && ctx.live_for(shop.id()) {
                if shop.id() == "fabworks_mcp" && request.cad_file.is_none() {
                    // Without a solid, the part may still be cut from a DXF elsewhere.
                    handoff = fallback(Some("Fabworks requires a STEP file for each part.".into()));
                    handoff.preflight.missing_export = true;
                } else if shop.accepts_sheet_cart() && request.cad_file.is_none() {
                    handoff.preflight.missing_export = true;
                    handoff.preflight.prepend_warning(format!("'{}' has no CAD file. {} needs a DXF or STEP file for each part.", part.name, handoff.vendor));
                } else {
                    let (positions, requests) = batches.entry(shop.id()).or_default();
                    positions.push(out.len());
                    requests.push(request);
                }
            }
            handoff
        } else {
            fallback(None)
        };
        if unknown_stock {
            h.preflight.prepend_warning(format!("Unrecognized stock {:?}. Check the material with the shop before ordering. No live quote requested.", part.material));
        }
        out.push((index, h));
    }
    if let Some(service) = ctx.suppliers {
        let groups: Vec<_> = batches.into_iter().collect();
        let results = ordered_map(&groups, lane_workers(ctx), |_, (id, (_, requests))| crate::suppliers::quote_each(service, id, requests));
        for ((_, (positions, _)), replies) in groups.into_iter().zip(results) {
            for (pos, reply) in positions.into_iter().zip(replies) {
                let h = &mut out[pos].1;
                match reply {
                    Ok(quoted) => *h = quoted,
                    Err(error) => h.preflight.prepend_warning(format!("{} check failed: {error}", h.vendor)),
                }
            }
        }
    }
    for (i, h) in &mut out {
        carry_machined_details(h, &[&parts[*i]]);
        if let Some(error) = failed_exports.get(i) {
            h.preflight.missing_export = true;
            h.preflight.prepend_warning(format!("CAD export failed: {error}"));
        }
    }
    out
}

/// Route every CNC / sheet / laser part, batching every exportable metal sheet part — flat panels
/// (DXF) and measured bent parts (verified STEP) alike — into ONE live Rung 4 sheet-metal cart
/// when `ctx.is_live()` and a CAD exporter allow it (see [`super::plan_from_bom_with_cad_exporter`]).
/// Output keeps BOM order, the batch at its first part.
///
/// When live, the batch (exports, then one cart quote) runs alongside the individual quotes of
/// every other part, and both fan out over their parts.
pub(super) fn route_cnc_laser(
    parts: &[MachinedPart],
    registry: &VendorRegistry,
    ctx: &AdapterContext<'_>,
    cad_exporter: Option<&CadExporter<'_>>,
    exports: &Semaphore,
) -> Vec<ProcurementHandoff> {
    let shops: Vec<_> = parts.iter().map(|p| registry.resolve_custom_for_stock(process_kind(p), &stock_material(p), p.material_class.as_deref(), &ctx.available)).collect();
    let cutter = cad_exporter.zip(shops.iter().flatten().copied().find(|a| a.accepts_sheet_cart() && ctx.live_for(a.id())));
    let (sheets, solo): (Vec<usize>, Vec<usize>) = (0..parts.len()).partition(|&i| {
        let p = &parts[i];
        // Keep unresolved folds in the batch to prevent a partial draft.
        cutter.is_some_and(|(_, shop)| shops[i].is_some_and(|a| a.id() == shop.id())) && (p.is_flat_sheet_part() || p.unresolved_fold || p.bend_count.is_some_and(|n| n > 0))
    });
    let (batch, mut routed) = std::thread::scope(|s| {
        let batch = cutter.filter(|_| !sheets.is_empty()).map(|(export, adapter)| spawn_scoped(s, || batch_sheet_parts(parts, &sheets, export, adapter, registry, ctx, exports)));
        let jobs = ordered_map(&solo, lane_workers(ctx), |_, &i| {
            let part = &parts[i];
            let shop = shops[i];
            let unknown_stock = part.process.is_sheet_or_laser() && part.material_class.is_none() && shop.is_some_and(|a| a.id() == "sendcutsend_preflight");
            let cad = if let (Some(export), Some(shop)) = (cad_exporter, shop)
                && ((ctx.export_bundle && shop.id() == "sendcutsend_preflight") || (shop.id() == "fabworks_mcp" && ctx.live_for(shop.id())))
                && conflicting_stock(part).is_none()
                && !part.unresolved_fold
            {
                let _permit = exports.acquire();
                export(part)
            } else {
                Ok(None)
            };
            MachinedJob { index: i, shop, cad, unknown_stock }
        });
        let routed = route_machined(parts, jobs, ctx);
        (batch.map(crate::par::ScopedTask::join), routed)
    });
    let mut batch_at = None;
    let mut batch_handoff = None;
    if let Some(SheetBatch { handoff, first_part, separately }) = batch {
        batch_at = first_part;
        batch_handoff = handoff;
        routed.extend(separately);
    }
    routed.sort_by_key(|(i, _)| *i);
    let mut routed = routed.into_iter().peekable();
    let mut out = Vec::with_capacity(parts.len());
    for i in 0..parts.len() {
        if batch_at == Some(i) {
            out.extend(batch_handoff.take());
        } else if routed.peek().is_some_and(|(j, _)| *j == i) {
            out.extend(routed.next().map(|(_, h)| h));
        }
    }
    if ctx.is_live() { out } else { group_quote_required(out) }
}

/// Offline, one handoff per shop for the parts it has still to quote: every upload handoff that needs a quote
/// and passed (or only warned in) preflight joins the others of its shop, upload page and
/// instructions, at the place of the first, one line per part. Each part keeps its quantity, its
/// step and its findings, tagged with its name; a part whose preflight failed keeps its own.
fn group_quote_required(handoffs: Vec<ProcurementHandoff>) -> Vec<ProcurementHandoff> {
    let key = |h: &ProcurementHandoff| match &h.handoff {
        HandoffAction::UploadBundle { upload_url, instructions, .. }
            if h.pricing.freshness == PriceFreshness::QuoteRequired && h.preflight.status != PreflightStatus::Fail && !h.items.is_empty() =>
        {
            Some((h.rung, h.vendor.clone(), h.adapter.clone(), upload_url.clone(), instructions.clone()))
        }
        _ => None,
    };
    let mut slots: Vec<Vec<ProcurementHandoff>> = Vec::with_capacity(handoffs.len());
    let mut at: BTreeMap<_, usize> = BTreeMap::new();
    for h in handoffs {
        match key(&h) {
            Some(k) => match at.get(&k) {
                Some(&slot) => slots[slot].push(h),
                None => {
                    at.insert(k, slots.len());
                    slots.push(vec![h]);
                }
            },
            None => slots.push(vec![h]),
        }
    }
    slots
        .into_iter()
        .map(|mut group| {
            if group.len() == 1 {
                return group.pop().unwrap();
            }
            let missing_export = group.iter().any(|h| h.preflight.missing_export);
            let named = group.into_iter().map(|h| (h.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "), h)).collect();
            let mut merged = crate::adapter::merge_part_handoffs(named, None).expect("a group has parts");
            merged.preflight.missing_export = missing_export;
            merged
        })
        .collect()
}

/// The live sheet-cutting batch of [`route_cnc_laser`].
struct SheetBatch {
    /// The combined cart handoff, when any part joined it and the cart quoted.
    handoff: Option<ProcurementHandoff>,
    /// BOM index of the first part in the cart (where the cart handoff goes).
    first_part: Option<usize>,
    /// Sheet parts quoted on their own instead (no export, export failed, or the cart failed).
    separately: Vec<(usize, ProcurementHandoff)>,
}

/// Export every metal sheet part in `sheets` (BOM indices) concurrently — DXF when flat, verified
/// STEP when bent. Every export must succeed before quoting.
fn batch_sheet_parts(
    parts: &[MachinedPart],
    sheets: &[usize],
    export: &CadExporter<'_>,
    adapter: &dyn OrderFormat,
    registry: &VendorRegistry,
    ctx: &AdapterContext<'_>,
    exports: &Semaphore,
) -> SheetBatch {
    let shop = adapter.canonical_vendors().first().copied().unwrap_or_else(|| adapter.id());
    let workers = lane_workers(ctx);
    let incomplete = sheets.iter().any(|&i| parts[i].sheet_cart_format().is_none() || conflicting_stock(&parts[i]).is_some());
    let exported = ordered_map(sheets, workers, |_, &i| {
        if incomplete {
            return Ok(None);
        }
        let _permit = exports.acquire();
        export(&parts[i])
    });
    let mut batched: Vec<usize> = Vec::new();
    let mut reqs = Vec::new();
    // Why a part that could have joined the batch was quoted on its own.
    let mut not_batched: BTreeMap<usize, String> = BTreeMap::new();
    let mut alone: Vec<usize> = Vec::new();
    for (&i, result) in sheets.iter().zip(exported) {
        match result {
            Ok(Some(path)) => {
                batched.push(i);
                reqs.push(machined_request(&parts[i], Some(path), Some(adapter), ctx));
            }
            Ok(None) => alone.push(i),
            Err(e) => {
                let format = parts[i].sheet_cart_format().unwrap_or("dxf").to_ascii_uppercase();
                not_batched.insert(i, format!("{format} export for the {shop} batch cart failed ({e})"));
                alone.push(i);
            }
        }
    }
    let mut handoff = None;
    let missing_export = incomplete || !alone.is_empty();
    if missing_export {
        // A failed STEP verification must not leave a draft containing only the mating plate.
        let reason = if sheets.iter().any(|&i| conflicting_stock(&parts[i]).is_some()) {
            "Conflicting material grades or tempers in the sheet batch"
        } else if incomplete {
            "Unknown sheet gauge or bend count"
        } else {
            "Incomplete CAD exports for the sheet assembly"
        };
        for &i in sheets {
            not_batched.entry(i).or_insert_with(|| format!("{reason}, no {shop} cart created"));
        }
        alone.append(&mut batched);
    } else if !reqs.is_empty() {
        match adapter.handoff_custom_batch(&reqs, ctx) {
            Ok(mut h) => {
                let lines: Vec<_> = batched.iter().map(|&i| &parts[i]).collect();
                carry_machined_details(&mut h, &lines);
                handoff = Some(h);
            }
            Err(e) => {
                for &i in &batched {
                    not_batched.insert(i, format!("{shop} batch quote failed ({e})"));
                }
                alone.append(&mut batched);
            }
        }
    }
    alone.sort_unstable();
    let jobs = alone
        .into_iter()
        .map(|i| {
            let part = &parts[i];
            // Fall back to a different shop only if that shop was approved.
            let shop = registry.sheet_preflight(process_kind(part)).filter(|s| ctx.live_for(s.id())).unwrap_or(adapter);
            let cad = if ctx.export_bundle && shop.id() == "sendcutsend_preflight" { reqs.iter().find(|r| r.line_id == part.id).and_then(|r| r.cad_file.clone()) } else { None };
            MachinedJob { index: i, shop: Some(shop), cad: Ok(cad), unknown_stock: false }
        })
        .collect();
    let mut separately = route_machined(parts, jobs, ctx);
    for (i, h) in &mut separately {
        h.preflight.missing_export = missing_export;
        if let Some(why) = not_batched.get(i) {
            h.preflight.prepend_warning(format!("'{}': {why}.", parts[*i].name));
        }
    }
    SheetBatch { handoff, first_part: batched.first().copied(), separately }
}

/// Route every 3D-printed FDM part, auto-meshing to STL for live Rung 4 quoting (Slant 3D) when
/// `ctx.is_live()` and a `print_exporter` are available, always preserving the part's real material: a
/// part goes only to a shop that prints its material (else a manual quote, saying why).
/// Live, parts export and quote concurrently; output keeps BOM order.
pub(super) fn route_print_3d(
    parts: &[PrintPart],
    registry: &VendorRegistry,
    ctx: &AdapterContext<'_>,
    print_exporter: Option<&PrintExporter<'_>>,
    exports: &Semaphore,
) -> Vec<ProcurementHandoff> {
    let default = registry.resolve_custom_for(CustomProcessKind::Print3dFdm, &ctx.available);
    let prepared = ordered_map(parts, lane_workers(ctx), |_, part| {
        let make_file = ctx.list.and_then(|l| l.print_file(part));
        if part.technology.as_deref() != Some("fdm") || material_unsaid(&part.material, part.material_inferred) {
            let process = part.technology.as_deref().unwrap_or("3D print (technology unspecified)");
            let h = custom_fallback_handoff(
                &part.id,
                &part.name,
                process,
                &part.material,
                part.quantity,
                make_file.as_ref(),
                Some("Confirm print technology and material with a compatible shop before upload.".into()),
            );
            return (h, None);
        }
        let adapter = registry.resolve_custom_for_material(CustomProcessKind::Print3dFdm, &part.material, &ctx.available);
        let ctx = &ctx.for_vendor(adapter);
        let skipped = default.filter(|d| adapter.is_none_or(|a| a.id() != d.id())).map(|d| {
            let shop = d.canonical_vendors().first().copied().unwrap_or_else(|| d.id());
            let to = adapter.map_or_else(|| "a manual quote".to_owned(), |a| a.canonical_vendors().first().copied().unwrap_or_else(|| a.id()).to_owned());
            format!("'{}': {shop} does not print {}; routed to {to}.", part.name, part.material.trim())
        });
        let mut export_warn: Option<String> = None;
        let cad_file = if ctx.is_live()
            && let Some(a) = adapter.filter(|a| a.rung() == Rung::Rung4)
            && let Some(export) = print_exporter
        {
            let shop = a.canonical_vendors().first().copied().unwrap_or_else(|| a.id());
            let exported = {
                let _permit = exports.acquire();
                export(part)
            };
            match exported {
                Ok(Some(path)) => Some(path),
                Ok(None) => None,
                Err(e) => {
                    let make = make_file.as_ref().map_or_else(|| "Export it with `ink mesh`".to_owned(), |m| format!("Make it via {}", m.how));
                    export_warn = Some(format!("'{}': STL export for {shop} failed ({e}). To quote it live: {make}", part.name));
                    None
                }
            }
        } else {
            None
        };
        let req = CustomFabRequest {
            line_id: part.id.clone(),
            part_name: part.name.clone(),
            process: Some(CustomProcessKind::Print3dFdm),
            material: part.material.clone(),
            quantity: part.quantity.max(1),
            envelope_mm: part.envelope_mm,
            solid_volume_mm3: part.solid_volume_cm3.filter(|v| v.is_finite() && *v > 0.0).map(|cm3| cm3 * 1000.0),
            cad_file,
            make_file,
            ..Default::default()
        };
        let fallback = |err| custom_fallback_handoff(&part.id, &part.name, "3D Print (FDM)", &part.material, part.quantity, req.make_file.as_ref(), err);
        // Resolve exclusions before a file can leave this machine. A declined
        // quote keeps the exact same manual steps as a local plan.
        let mut handoff =
            if let Some(adapter) = adapter { adapter.handoff_custom(&req, &AdapterContext::offline()).unwrap_or_else(|err| fallback(Some(err))) } else { fallback(None) };
        handoff.preflight.missing_export = ctx.is_live() && adapter.is_some() && req.cad_file.is_none();
        for why in [export_warn, skipped].into_iter().flatten() {
            handoff.preflight.prepend_warning(why);
        }
        let eligible = ctx.is_live() && adapter.is_some_and(|a| a.id() == "slant3d_mcp") && req.cad_file.is_some() && handoff.preflight.status != PreflightStatus::Fail;
        (handoff, eligible.then_some(req))
    });
    let (mut out, pending): (Vec<_>, Vec<_>) = prepared.into_iter().unzip();
    if let Some(service) = ctx.suppliers {
        let (positions, requests): (Vec<_>, Vec<_>) = pending.into_iter().enumerate().filter_map(|(i, req)| Some((i, req?))).unzip();
        for (index, quote) in positions.into_iter().zip(crate::suppliers::quote_each(service, "slant3d_mcp", &requests)) {
            match quote {
                Ok(h) => out[index] = h,
                Err(error) => out[index].preflight.prepend_warning(format!("Slant 3D quote failed: {error}")),
            }
        }
    }
    for (part, handoff) in parts.iter().zip(&mut out) {
        for item in &mut handoff.items {
            item.print_technology = part.technology.clone();
        }
        carry_part_details(handoff, part);
    }
    if ctx.is_live() { out } else { group_quote_required(out) }
}

/// Keep BOM assumptions attached to the right order line. A successful
/// vendor check cannot confirm that the designer chose this process.
fn carry_machined_details(h: &mut ProcurementHandoff, parts: &[&MachinedPart]) {
    for item in &mut h.items {
        if let Some(part) = parts.iter().find(|p| line_id(&p.id, &p.name) == item.id) {
            item.sheet_ops_review = part.process.is_sheet_or_laser();
            item.image_url = part.image_url.clone();
            item.instance_paths = part.instance_paths.clone();
            item.design_notes = part.material_note.iter().chain(&part.design_notes).cloned().collect();
            if let Some(temper) = library_temper(&part.material).filter(|_| first_temper(&noted_material(part)).is_none()) {
                item.design_notes.push(format!("{} is checked as {temper}", part.material));
            }
            if part.process_inferred {
                item.assumed_process = Some(part.process);
                h.preflight.prepend_warning(format!("[{}] {}", part.name, part.process.assumption_note()));
            }
        }
    }
}

/// A custom part's picture and its place in the assembly travel with its order line.
fn carry_part_details(handoff: &mut ProcurementHandoff, part: &PrintPart) {
    for item in &mut handoff.items {
        item.image_url = part.image_url.clone();
        item.instance_paths = part.instance_paths.clone();
        item.design_notes = part.design_notes.clone();
    }
}

fn custom_fallback_handoff(id: &str, name: &str, process: &str, material: &str, qty: usize, make: Option<&MakeFile>, err: Option<String>) -> ProcurementHandoff {
    let mut warnings = Vec::new();
    if let Some(e) = err {
        warnings.push(format!("Custom fabrication adapter fell back to manual quote: {e}"));
    }
    let preflight = if warnings.is_empty() { PreflightReport::not_applicable() } else { PreflightReport::from_checks(Vec::new(), Vec::new(), warnings, Vec::new()) };
    ProcurementHandoff {
        rung: Rung::Rung1,
        vendor: format!("Custom {process}"),
        adapter: "manual_fabrication".to_owned(),
        preflight,
        pricing: PricingInfo::quote_required(1, format!("Export geometry from Ink and upload for a live {process} quote (material: {material}).")),
        handoff: HandoffAction::OpenLinks {
            links: Vec::new(),
            instructions: match make {
                Some(m) => format!("Request a live quote for '{name}' ({process}, {material}) with its file, made via {}", m.how),
                None => format!("Export '{name}' ({process}, {material}) via `ink mesh` / `ink step` / `ink drawing` and request a live quote."),
            },
        },
        items: vec![ProcurementItem {
            notes: vec![format!("Process: {process} | Material: {material}")],
            ..ProcurementItem::base(line_id(id, name), name, qty, PriceFreshness::QuoteRequired)
        }],
        safety: SafetyInvariant::enforced(),
    }
}
