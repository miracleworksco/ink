//! Vendor drawer markup: upload files, configurator steps, failed checks, lead times, and quantity breaks.

use std::fmt::Write;

use super::Section;
use crate::parts_ui::{self as ui, esc, prose};
use crate::schema::{HandoffAction, PreflightStatus, PriceFreshness, ProcurementHandoff};

/// The vendor's drawer: how to order, what to upload, what stopped a part, and quote terms.
/// Plumbing (hand-off formats, warnings, offline and command-line hints) stays in the JSON.
pub(super) fn vendor_detail(section: &Section<'_>) -> String {
    let mut h = String::new();
    let many = section.handoffs.len() > 1;
    // Parts a check stopped come first: they are why the drawer was opened.
    let mut handoffs: Vec<&ProcurementHandoff> = section.handoffs.iter().map(|(handoff, _)| *handoff).collect();
    handoffs.sort_by_key(|handoff| handoff.preflight.status != PreflightStatus::Fail);
    for handoff in handoffs {
        let mut block = String::new();
        let p = &handoff.preflight;
        match &handoff.handoff {
            HandoffAction::OpenCheckoutUrl { instructions, quote_id, .. } => {
                paragraph(&mut block, instructions, false);
                if let Some(id) = quote_id {
                    paragraph(&mut block, &format!("Quote {id}"), true);
                }
            }
            HandoffAction::OpenCartUrl { instructions, unresolved_skus, .. } => {
                paragraph(&mut block, instructions, false);
                if !unresolved_skus.is_empty() {
                    let _ = write!(block, "<h3 class=\"d-h\">Add by hand</h3><ul class=\"d-list\">");
                    for sku in unresolved_skus {
                        let _ = write!(block, "<li>{}</li>", esc(sku));
                    }
                    block.push_str("</ul>");
                }
            }
            HandoffAction::CopyOrderPad { instructions, .. } => paragraph(&mut block, instructions, false),
            HandoffAction::UploadBundle { upload_url, material_sku, files, configurator_steps, instructions } => {
                paragraph(&mut block, instructions, false);
                if let Some(sku) = material_sku {
                    let _ = write!(block, "<dl class=\"d-facts\"><dt>Material</dt><dd>{}</dd></dl>", esc(sku));
                }
                if !files.is_empty() {
                    block.push_str("<h3 class=\"d-h\">Files</h3><ul class=\"d-list\">");
                    for file in files {
                        let mut meta = Vec::new();
                        if !file.format.is_empty() {
                            meta.push(esc(&file.format));
                        }
                        if !file.purpose.is_empty() && !ui::is_cli_hint(&file.purpose) {
                            meta.push(prose(&file.purpose));
                        }
                        if !file.exists {
                            meta.push("not exported yet".to_owned());
                        }
                        let _ = write!(block, "<li>{}", esc(&file.path));
                        if !meta.is_empty() {
                            let _ = write!(block, " <span class=\"quiet\">{}</span>", meta.join(" · "));
                        }
                        block.push_str("</li>");
                    }
                    block.push_str("</ul>");
                }
                let steps: Vec<&String> = configurator_steps.iter().filter(|step| !ui::is_cli_hint(step)).collect();
                if !steps.is_empty() {
                    block.push_str("<h3 class=\"d-h\">Steps</h3><ol class=\"d-list\">");
                    for step in steps {
                        let _ = write!(block, "<li>{}</li>", prose(step));
                    }
                    block.push_str("</ol>");
                }
                if !upload_url.is_empty() {
                    let _ = write!(
                        block,
                        "<a class=\"ink-btn d-link\" data-variant=\"outline\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">Open {}{}</a>",
                        esc(upload_url),
                        esc(&handoff.vendor),
                        ui::icon("arrow-up-right")
                    );
                }
            }
            // The rows are the links.
            HandoffAction::OpenLinks { .. } => {}
        }

        // Only what stopped the part: a passing check is the normal state, and warnings stay in the JSON.
        let failed_rules: Vec<_> = p.cited_rules.iter().filter(|rule| !rule.passed).collect();
        if !p.errors.is_empty() || !failed_rules.is_empty() {
            block.push_str("<h3 class=\"d-h\">Checks</h3><ul class=\"d-list\">");
            for error in &p.errors {
                let _ = write!(block, "<li class=\"bad\">{}</li>", prose(error));
            }
            for rule in &failed_rules {
                let _ = write!(block, "<li><span class=\"bad\">{}</span> <span class=\"quiet\">limit {}", esc(&humanize_value(&rule.rule)), esc(&rule.limit));
                if let Some(detail) = &rule.detail {
                    let _ = write!(block, " · {}", prose(detail));
                }
                let _ = write!(block, "</span> <a class=\"no-print\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">source</a></li>", esc(&rule.source_url));
            }
            block.push_str("</ul>");
            // What was measured only means something beside the rule it broke.
            if !failed_rules.is_empty() && !p.measured_facts.is_empty() {
                block.push_str("<dl class=\"d-facts\">");
                for fact in &p.measured_facts {
                    // Some values already carry their unit ("80 x 60 mm"); never print it twice.
                    let unit =
                        fact.unit.as_deref().filter(|unit| !fact.value.split_whitespace().any(|word| word == *unit)).map(|unit| format!(" {}", esc(unit))).unwrap_or_default();
                    let value = format!("{}{unit}", esc(&humanize_value(&fact.value)));
                    let _ = write!(block, "<dt>{}</dt><dd>{value}</dd>", esc(&humanize_fact_key(&fact.name, &value)));
                }
                block.push_str("</dl>");
            }
        }

        let pricing = &handoff.pricing;
        if !pricing.lead_times.is_empty() {
            block.push_str("<table class=\"d-table\"><thead><tr><th>Option</th><th>Ships</th><th class=\"r\">Total</th></tr></thead><tbody>");
            for option in &pricing.lead_times {
                let ships = match (&option.ship_date, option.business_days) {
                    (Some(date), _) => esc(date),
                    (None, Some(days)) => format!("{days} business {}", ui::plural(days as usize, "day", "days")),
                    _ => "—".to_owned(),
                };
                let _ = write!(block, "<tr><td>{}</td><td>{ships}</td><td class=\"r\">{}</td></tr>", esc(&option.label), esc(&ui::money(option.total, &option.currency)));
            }
            block.push_str("</tbody></table>");
        }
        if !pricing.quantity_breaks.is_empty() {
            block.push_str("<table class=\"d-table\"><thead><tr><th class=\"r\">Qty</th><th class=\"r\">Each</th><th class=\"r\">Setup</th><th class=\"r\">Subtotal</th><th>Lead time</th></tr></thead><tbody>");
            for qb in &pricing.quantity_breaks {
                let _ = write!(
                    block,
                    "<tr><td class=\"r\">{}</td><td class=\"r\">{}</td><td class=\"r\">{}</td><td class=\"r\">{}</td><td>{}</td></tr>",
                    qb.quantity,
                    esc(&ui::money(qb.unit_price, &qb.currency)),
                    qb.setup_fee.map_or_else(|| "—".to_owned(), |fee| esc(&ui::money(fee, &qb.currency))),
                    esc(&ui::money(qb.subtotal, &qb.currency)),
                    qb.lead_time.as_deref().map_or_else(|| "—".to_owned(), esc)
                );
            }
            block.push_str("</tbody></table>");
        }
        if let (Some(note), true) = (&pricing.note, matches!(pricing.freshness, PriceFreshness::LiveQuote | PriceFreshness::LiveStorePrice | PriceFreshness::BudgetaryEstimate)) {
            paragraph(&mut block, note, true);
        }
        if let Some(expires) = &pricing.expires_at {
            paragraph(&mut block, &format!("Quote expires {expires}"), true);
        }

        if !block.is_empty() {
            if let (true, Some(item)) = (many, handoff.items.first()) {
                let _ = write!(h, "<h3 class=\"d-h d-part\">{}</h3>", esc(&ui::humanize(&item.name)));
            }
            h.push_str(&block);
        }
    }
    h
}

fn paragraph(h: &mut String, text: &str, quiet: bool) {
    if !text.is_empty() && !ui::is_cli_hint(text) {
        let _ = write!(h, "<p class=\"d-note{}\">{}</p>", if quiet { " quiet" } else { "" }, prose(text));
    }
}

/// `scs_feed_status` → `SendCutSend feed status`, `stl_file_required` → `STL file required`.
fn humanize_key(key: &str) -> String {
    let mut out = Vec::new();
    for (i, raw) in key.split('_').filter(|s| !s.is_empty()).enumerate() {
        let mapped = match raw {
            "scs" => "SendCutSend",
            "slant3d" => "Slant 3D",
            "oshcut" => "OSH Cut",
            "stl" => "STL",
            "cad" => "CAD",
            "dxf" => "DXF",
            "step" => "STEP",
            "cnc" => "CNC",
            "pcb" => "PCB",
            "dfm" => "DFM",
            "fdm" => "FDM",
            "mcp" => "MCP",
            "cdn" => "CDN",
            "sku" => "SKU",
            "usd" => "USD",
            "id" => "ID",
            _ => "",
        };
        if !mapped.is_empty() {
            out.push(mapped.to_owned());
        } else if i == 0 {
            let mut chars = raw.chars();
            out.push(chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect()));
        } else {
            out.push(raw.to_owned());
        }
    }
    out.join(" ")
}

/// Drop a trailing unit word (like `_mm`) from a fact key when the formatted value already carries it.
fn humanize_fact_key(key: &str, rendered_value: &str) -> String {
    let stripped = ["_mm", "_cm3", "_g", "_in"]
        .iter()
        .find_map(|suffix| {
            let unit = &suffix[1..];
            if key.ends_with(suffix) && rendered_value.split_whitespace().any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == unit) {
                Some(&key[..key.len() - suffix.len()])
            } else {
                None
            }
        })
        .unwrap_or(key);
    humanize_key(stripped)
}

/// Humanize a value only when it is a machine token like `sheet_metal`, never a number or a name.
fn humanize_value(value: &str) -> String {
    let token = value.split('_').count() >= 2 && value.split('_').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
    if token { humanize_key(value) } else { value.to_owned() }
}
