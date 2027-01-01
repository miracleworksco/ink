//! Multi-part custom fabrication batch fallback and handoff merging.

use crate::schema::{
    BundleFile, CitedRule, HandoffAction, ItemLink, MeasuredFact, PreflightReport, PreflightStatus, PricingInfo, ProcurementHandoff, SafetyInvariant, round_money,
};

/// `"[part] text"`: attributes a per-part finding inside a multi-part handoff.
/// Text already tagged with its part keeps its one tag.
pub fn tag_part(part: &str, text: &str) -> String {
    let tag = format!("[{part}] ");
    if text.starts_with(&tag) { text.to_owned() } else { format!("{tag}{text}") }
}

/// Keep findings shared by every part once (untagged); tag the rest with their part name.
fn merge_findings<'a, T: Clone + PartialEq + 'a>(per_part: impl Iterator<Item = (&'a str, &'a [T])> + Clone, tag: impl Fn(&str, &T) -> T) -> Vec<T> {
    let Some((_, first)) = per_part.clone().next() else { return Vec::new() };
    let shared: Vec<&T> = first.iter().filter(|item| per_part.clone().skip(1).all(|(_, other)| other.contains(item))).collect();
    let mut out = Vec::new();
    for (part, items) in per_part {
        for item in items {
            if shared.contains(&item) {
                if !out.contains(item) {
                    out.push(item.clone());
                }
            } else {
                out.push(tag(part, item));
            }
        }
    }
    out
}

/// Merge per-part custom-fab handoffs (same vendor) into one multi-part handoff: every item, every
/// finding attributed to its part, totals summed only when every part is priced in one currency
/// and freshness, and links (or one merged upload bundle) for the human to finish checkout.
pub fn merge_part_handoffs(parts: Vec<(String, ProcurementHandoff)>, batch_warning: Option<String>) -> Result<ProcurementHandoff, String> {
    let n = parts.len();
    let (rung, vendor, adapter) = match parts.first() {
        Some((_, h)) => (h.rung, h.vendor.clone(), h.adapter.clone()),
        None => return Err("custom batch request must contain at least one part".to_owned()),
    };

    // Preflight: shared findings once, part-specific ones tagged `[part]`.
    let reports = parts.iter().map(|(p, h)| (p.as_str(), &h.preflight));
    let facts = merge_findings(reports.clone().map(|(p, r)| (p, r.measured_facts.as_slice())), |p, f| MeasuredFact { value: tag_part(p, &f.value), ..f.clone() });
    let rules = merge_findings(reports.clone().map(|(p, r)| (p, r.cited_rules.as_slice())), |p, r| CitedRule {
        detail: Some(tag_part(p, r.detail.as_deref().unwrap_or(&r.rule))),
        ..r.clone()
    });
    let mut warnings: Vec<String> = batch_warning.into_iter().collect();
    warnings.extend(merge_findings(reports.clone().map(|(p, r)| (p, r.warnings.as_slice())), |p, w| tag_part(p, w)));
    let errors = merge_findings(reports.map(|(p, r)| (p, r.errors.as_slice())), |p, e| tag_part(p, e));
    let mut preflight = PreflightReport::from_checks(facts, rules, warnings, errors);
    preflight.credentials_required = parts.iter().any(|(_, h)| h.preflight.credentials_required);
    if parts.iter().any(|(_, h)| h.preflight.status == PreflightStatus::Fail) {
        preflight.status = PreflightStatus::Fail;
    } else if preflight.status == PreflightStatus::Pass && parts.iter().all(|(_, h)| h.preflight.status == PreflightStatus::NotApplicable) {
        preflight.status = PreflightStatus::NotApplicable;
    }

    // Pricing: sum only like-for-like totals; anything else stays honestly quote-required.
    let priced: Vec<&PricingInfo> = parts.iter().map(|(_, h)| &h.pricing).filter(|p| p.order_total.is_some()).collect();
    let summable = priced.len() == n && priced.windows(2).all(|w| w[0].currency == w[1].currency && w[0].freshness == w[1].freshness);
    let notes = merge_findings(parts.iter().map(|(p, h)| (p.as_str(), h.pricing.note.as_slice())), |p, s| tag_part(p, s));
    let mut pricing = PricingInfo::quote_required(0, "");
    pricing.priced_items = parts.iter().map(|(_, h)| h.pricing.priced_items).sum();
    pricing.unpriced_items = parts.iter().map(|(_, h)| h.pricing.unpriced_items).sum();
    pricing.expires_at = parts.iter().filter_map(|(_, h)| h.pricing.expires_at.as_ref()).min().cloned();
    let summary = if summable {
        let first = priced[0];
        pricing.freshness = first.freshness;
        pricing.currency = first.currency.clone();
        pricing.order_total = Some(round_money(priced.iter().filter_map(|p| p.order_total).sum()));
        pricing.subtotal = Some(round_money(priced.iter().map(|p| p.subtotal.or(p.order_total).unwrap_or(0.0)).sum()));
        format!("Sum of {n} individually quoted part(s).")
    } else if priced.is_empty() {
        format!("{n} part(s) need a vendor quote.")
    } else {
        format!("{} of {n} part(s) priced; no combined total until every part is quoted in one currency.", priced.len())
    };
    pricing.note = Some(std::iter::once(summary).chain(notes).collect::<Vec<_>>().join(" "));

    // Handoff: one merged upload bundle when every part is a bundle, else a link per part.
    let all_bundles = parts.iter().all(|(_, h)| matches!(h.handoff, HandoffAction::UploadBundle { .. }));
    let handoff = if all_bundles {
        let mut upload_url = String::new();
        let mut skus = Vec::new();
        let mut files: Vec<BundleFile> = Vec::new();
        let mut instructions = String::new();
        let mut step_lists = Vec::new();
        for (p, h) in &parts {
            if let HandoffAction::UploadBundle { upload_url: u, material_sku, files: f, configurator_steps, instructions: ins } = &h.handoff {
                if upload_url.is_empty() {
                    upload_url = u.clone();
                    instructions = ins.clone();
                }
                skus.push(material_sku);
                files.extend(f.iter().cloned());
                step_lists.push((p.as_str(), configurator_steps.as_slice()));
            }
        }
        if preflight.status == PreflightStatus::Fail {
            instructions = "Resolve all preflight errors and recheck the entire batch before upload.".into();
            upload_url.clear();
            step_lists.clear();
        }
        let material_sku = skus.windows(2).all(|w| w[0] == w[1]).then(|| skus[0].clone()).flatten();
        HandoffAction::UploadBundle { upload_url, material_sku, files, configurator_steps: merge_findings(step_lists.iter().copied(), |p, s| tag_part(p, s)), instructions }
    } else {
        let mut links = Vec::new();
        for (p, h) in &parts {
            let qty = h.items.iter().map(|i| i.order_quantity).sum();
            let sku = h.items.first().and_then(|i| i.sku.clone());
            let url = match &h.handoff {
                HandoffAction::OpenCheckoutUrl { url, .. } | HandoffAction::OpenCartUrl { url, .. } => url,
                HandoffAction::UploadBundle { upload_url, .. } | HandoffAction::CopyOrderPad { upload_url, .. } => upload_url,
                HandoffAction::OpenLinks { links: inner, .. } => {
                    links.extend(inner.iter().cloned());
                    continue;
                }
            };
            links.push(ItemLink { name: p.clone(), sku, quantity: qty, url: url.clone(), is_direct_product_url: false });
        }
        HandoffAction::OpenLinks {
            links,
            instructions: format!("Open each part's {vendor} link, review price and every DFM finding, and check out yourself (each part is a separate {vendor} order/quote)."),
        }
    };

    let mut items: Vec<_> = parts.into_iter().flat_map(|(_, h)| h.items).collect();
    if all_bundles && preflight.status == PreflightStatus::Fail {
        for item in &mut items {
            item.url = None;
        }
    }
    Ok(ProcurementHandoff { rung, vendor, adapter, preflight, pricing, handoff, items, safety: SafetyInvariant::enforced() })
}
