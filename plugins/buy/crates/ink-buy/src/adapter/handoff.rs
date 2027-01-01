use super::{CustomFabRequest, CustomProcessKind, VendorDescriptor, tag_part};
use crate::bom::command::MakeFile;
use crate::schema::{BundleFile, HandoffAction, MeasuredFact, PreflightReport, PriceFreshness, PricingInfo, ProcurementHandoff, ProcurementItem, SafetyInvariant};

/// A fact sourced from `source`.
pub fn fact(name: &str, value: impl Into<String>, unit: Option<&str>, source: &str) -> MeasuredFact {
    MeasuredFact::new(name, value, unit, source)
}

/// Measurements belong to the part even when no shop has checked it.
pub fn request_facts(req: &CustomFabRequest) -> Vec<MeasuredFact> {
    let mut facts = vec![fact("material", req.material.clone(), None, "request"), fact("quantity", req.quantity.max(1).to_string(), None, "request")];
    if let Some(p) = req.process {
        facts.push(fact("process", p.as_str(), None, "request"));
    }
    if let Some(t) = req.thickness_mm {
        facts.push(fact("thickness_mm", t.to_string(), Some("mm"), "request"));
    }
    let sheet = matches!(req.process, Some(CustomProcessKind::SheetMetal | CustomProcessKind::LaserCut));
    if sheet {
        facts.extend(sheet_facts(req));
    } else if req.bend_count > 0 {
        facts.push(fact("bend_count", req.bend_count.to_string(), Some("bends"), "request"));
    }
    if req.envelope_mm.iter().all(|v| v.is_finite() && *v > 0.0) {
        let [x, y, z] = req.envelope_mm;
        facts.push(fact("envelope_mm", format!("{x:.2} x {y:.2} x {z:.2}"), Some("mm"), "ink-bom"));
        if req.process.is_some_and(|p| p.is_print()) {
            facts.push(fact("bounding_box_mm", format!("{x:.1} x {y:.1} x {z:.1}"), Some("mm"), "ink-geometry"));
        }
    }
    facts
}

/// The same measured dimensions accompany an offline plan and a live sheet check.
pub fn sheet_facts(req: &CustomFabRequest) -> Vec<MeasuredFact> {
    const MM_PER_INCH: f64 = 25.4;
    let mut facts = vec![MeasuredFact::new("part_name", &req.part_name, None, "ink-geometry"), MeasuredFact::new("requested_material", &req.material, None, "ink-geometry")];
    if let Some((l, w)) = req.flat_dimensions_mm() {
        facts.push(MeasuredFact::new("flat_envelope", format!("{l:.2} x {w:.2} mm ({:.3}\" x {:.3}\")", l / MM_PER_INCH, w / MM_PER_INCH), Some("mm"), "ink-geometry"));
    }
    if let Some(t) = req.effective_thickness_mm() {
        facts.push(MeasuredFact::new("thickness", format!("{t:.2} mm ({:.3}\")", t / MM_PER_INCH), Some("mm"), "ink-geometry"));
    }
    if req.bend_count > 0 {
        facts.push(MeasuredFact::new("bend_count", req.bend_count.to_string(), Some("bends"), "ink-geometry"));
    }
    facts
}

/// Per-piece volume used for a budget estimate. Never label a fill assumption as measured.
pub(crate) fn budget_volume(req: &CustomFabRequest) -> MeasuredFact {
    let [x, y, z] = req.envelope_mm;
    let (volume, source) = match req.solid_volume_mm3.filter(|v| v.is_finite() && *v > 0.0) {
        Some(v) => (v, "ink-bom solid volume"),
        None => (x * y * z * 0.5, "estimated: envelope x 0.5 fill (no measured solid volume)"),
    };
    fact("volume_mm3", format!("{volume:.0}"), Some("mm^3"), source)
}

/// [`request_facts`] for one or more parts; with several, each value is tagged `[part]`.
pub fn parts_facts(reqs: &[CustomFabRequest]) -> Vec<MeasuredFact> {
    match reqs {
        [one] => request_facts(one),
        _ => reqs.iter().flat_map(|r| request_facts(r).into_iter().map(|f| MeasuredFact { value: tag_part(&r.part_name, &f.value), ..f })).collect(),
    }
}

/// The CAD file named by the request as an upload-bundle entry.
pub fn bundle_files(req: &CustomFabRequest, purpose: &str) -> Vec<BundleFile> {
    req.cad_file
        .iter()
        .map(|p| BundleFile {
            csv_content: None,
            path: p.display().to_string(),
            format: p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase(),
            purpose: purpose.to_owned(),
            exists: p.is_file(),
        })
        .collect()
}

/// How to make each part's file that Ink has not made.
pub fn export_steps(reqs: &[CustomFabRequest]) -> Vec<String> {
    let kind = |m: &MakeFile| m.file.rsplit('.').next().unwrap_or_default().to_ascii_uppercase();
    reqs.iter().filter(|r| r.cad_file.is_none()).filter_map(|r| r.make_file.as_ref()).map(|m| format!("Export {} via {}", kind(m), m.how)).collect()
}

/// One line item for a custom part, priced or not.
pub fn custom_item(
    req: &CustomFabRequest,
    freshness: PriceFreshness,
    unit_price: Option<f64>,
    order_cost: Option<f64>,
    currency: Option<String>,
    notes: Vec<String>,
) -> ProcurementItem {
    ProcurementItem {
        sheet_ops_review: matches!(req.process, Some(crate::adapter::CustomProcessKind::SheetMetal | crate::adapter::CustomProcessKind::LaserCut)),
        print_technology: req.process.filter(|p| p.is_print()).map(|p| p.as_str().trim_start_matches("print_3d_").to_owned()),
        unit_price,
        order_cost,
        currency,
        url: None,
        notes,
        ..ProcurementItem::base(req.identity(), &req.part_name, req.quantity, freshness)
    }
}

/// A quote-required custom-fab handoff with an upload bundle pointing at the vendor's site.
pub fn quote_required_custom(
    d: &VendorDescriptor<impl Copy>,
    vendor: &str,
    req: &CustomFabRequest,
    preflight: PreflightReport,
    upload_url: &str,
    note: &str,
    steps: Vec<String>,
) -> ProcurementHandoff {
    quote_required_parts(d, vendor, std::slice::from_ref(req), preflight, upload_url, note, steps)
}

/// [`quote_required_custom`] for one or more parts: every part's item and CAD file in one bundle.
pub fn quote_required_parts(
    d: &VendorDescriptor<impl Copy>,
    vendor: &str,
    reqs: &[CustomFabRequest],
    preflight: PreflightReport,
    upload_url: &str,
    note: &str,
    steps: Vec<String>,
) -> ProcurementHandoff {
    ProcurementHandoff {
        rung: d.rung,
        vendor: vendor.to_owned(),
        adapter: d.id.to_owned(),
        preflight,
        pricing: PricingInfo::quote_required(reqs.len(), note),
        handoff: HandoffAction::UploadBundle {
            upload_url: upload_url.to_owned(),
            material_sku: None,
            files: reqs.iter().flat_map(|r| bundle_files(r, "Upload to the vendor for a quote")).collect(),
            configurator_steps: [export_steps(reqs), steps].concat(),
            instructions: note.to_owned(),
        },
        items: reqs.iter().map(|r| custom_item(r, PriceFreshness::QuoteRequired, None, None, None, vec![format!("Material: {}", r.material)])).collect(),
        safety: SafetyInvariant::enforced(),
    }
}

/// Unix epoch milliseconds → RFC 3339 UTC (`2026-12-09T06:14:23Z`), without a date-time dependency.
pub fn epoch_ms_to_rfc3339(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    let secs = (ms / 1000.0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60))
}
