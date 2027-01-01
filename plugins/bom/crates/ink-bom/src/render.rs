use std::collections::BTreeMap;
use std::fmt::Write;

use crate::types::markdown::{self, dimensions, format_cut_lengths, harness_spec};
use crate::types::print_time::PrinterClass;
use crate::types::{
    BomReport, BuildPacket, BuyCategory, BuyItem, MachinedPart, MassEstimate, mass_doubt_note, parts_ui::pack_note, render_bom_vendor_carts,
    render_build_packet_html as render_packet_html, render_build_packet_markdown as render_packet_md, vendor_cart_spec, write_csv_row,
};

pub fn render_build_packet_md(report: &BomReport) -> String {
    render_packet_md(&BuildPacket::from_bom(report))
}

pub fn render_build_packet_html(report: &BomReport) -> String {
    render_packet_html(&BuildPacket::from_bom(report))
}

pub fn render_json(report: &BomReport) -> Result<String, String> {
    serde_json::to_string_pretty(report).map_err(|error| error.to_string())
}

const TSX_NOTE: &str = "Provisional TSX estimate. Build the circuit before ordering.";

pub(crate) fn pcb_label(mut name: String, provisional: bool) -> String {
    if provisional {
        name.push_str(" (provisional TSX)");
    }
    name
}

pub fn render_csv(report: &BomReport) -> String {
    let mut csv = String::new();
    csv_row(
        &mut csv,
        [
            "Section",
            "Vendor",
            "SKU",
            "MPN",
            "Manufacturer",
            "Name",
            "Category/Process",
            "Material/Footprint",
            "Qty",
            "Packs",
            "Pack Size",
            "Unit Price",
            "Currency",
            "Order Cost",
            "Envelope/Stock (mm)",
            "Mass (g)",
            "URL",
            "Notes",
        ],
    );
    for w in report.wires_not_cut.iter().flatten() {
        let note = format!("INCOMPLETE: do not cut this wire; no line here has a length for it: {}", w.why);
        csv_row(&mut csv, ["Missing", "", "", "", "", &w.wire, "Wire", "", "", "", "", "", "", "", "", "", "", &note]);
    }
    for group in &report.buy_by_vendor {
        for item in &group.items {
            let category = match item.category {
                BuyCategory::Mechanical => "Mechanical",
                BuyCategory::Electronics => "Electronics",
                BuyCategory::Fastener => "Fastener",
                BuyCategory::Motion => "Motion",
                BuyCategory::Sensor => "Sensor",
                BuyCategory::Hardware => "Hardware",
            };
            if let Some(m) = &item.on_bench {
                csv_row(
                    &mut csv,
                    [
                        "On Bench",
                        &item.vendor,
                        optional(&item.sku),
                        optional(&item.mpn),
                        optional(&item.manufacturer),
                        &item.name,
                        category,
                        optional(&item.footprint),
                        &item.stocked_qty().to_string(),
                        "",
                        "",
                        "",
                        "",
                        "",
                        "",
                        "",
                        "",
                        &m.bench_name,
                    ],
                );
            }
            let Some(item) = item.to_order() else { continue };
            let pack_problem = item.pack_size_problem();
            let mut notes: Vec<String> = item.order_hold().into_iter().collect();
            if item.source == "pcb_tsx" {
                notes.push(TSX_NOTE.to_owned());
            }
            if let Some(prep) = &item.shop_prep {
                notes.push(format!("Shop prep: {prep}"));
            }
            if let Some(n) = &item.notes
                && item.shop_prep.as_deref().is_none_or(|p| !n.contains(p))
            {
                notes.push(n.clone());
            }
            notes.extend(item.price_note().map(str::to_owned));
            if let Some(m) = item.mass_estimate {
                notes.push(mass_text(item.total_mass_g, Some(m), "g"));
            }
            let designators = item.designators.join(", ");
            if !designators.is_empty() {
                notes.push(designators);
            }
            csv_row(
                &mut csv,
                [
                    if pack_problem.is_some() || item.purchase_hold.is_some() { "Hold" } else { "Buy" },
                    &item.vendor,
                    optional(&item.sku),
                    item.mpn.as_deref().or(item.or_equal.as_deref()).unwrap_or(""),
                    optional(&item.manufacturer),
                    &item.name,
                    category,
                    optional(&item.footprint),
                    &item.quantity.to_string(),
                    &csv_number(item.packs_to_order.filter(|_| pack_problem.is_none()).map(|_| item.order_quantity())),
                    &csv_number(item.effective_pack_qty().filter(|_| pack_problem.is_none())),
                    &csv_number(item.price.as_ref().filter(|_| pack_problem.is_none()).and_then(|price| price.unit_price)),
                    item.price.as_ref().map_or("", |price| &price.currency),
                    &csv_number(item.reconciled_order_cost()),
                    "",
                    &csv_number(item.total_mass_g),
                    item_url(item).map_or("", |(_, url)| url),
                    &notes.join("; "),
                ],
            );
        }
    }
    for part in &report.print_3d {
        let notes = format!("{}; {}", part.classification_reason, part.estimation_assumptions);
        made_row(&mut csv, ["3D Print", "", &part.name, "3D Print", &part.material], part.quantity, &dimensions(part.envelope_mm), part.total_filament_mass_g, ["", &notes]);
    }
    for part in &report.cnc_laser {
        let size = format!("{} / {}", dimensions(part.envelope_mm), dimensions(part.raw_stock_mm));
        let mut notes = format!("{}; {}", part.stock_form, part.classification_reason);
        if let Some(note) = &part.material_note {
            notes.push_str(&format!("; {note}"));
        }
        if part.process_inferred {
            notes = format!("{}; {notes}", MachinedPart::ASSUMED_PROCESS_NOTE);
        }
        if part.mass_estimate.is_some() {
            notes.push_str(&format!("; {}", mass_text(part.total_mass_g, part.mass_estimate, "g")));
        }
        made_row(&mut csv, ["CNC/Laser", "", &part.name, &part.process_label(), &part.material], part.quantity, &size, part.total_mass_g, ["", &notes]);
    }
    for board in &report.pcb_fab {
        let size = dimensions([board.width_mm, board.height_mm, board.thickness_mm]);
        let mut notes = format!("{} layers; {}", board.layers, board.components_text());
        if board.provisional {
            notes.push_str(". ");
            notes.push_str(TSX_NOTE);
        }
        made_row(&mut csv, ["PCB Fab", &board.suggested_fab, &board.name, "PCB Fabrication", ""], board.quantity, &size, None, [&board.fab_url, &notes]);
    }
    for harness in &report.harness_cut_list {
        let spec = harness_spec(harness);
        let spool = harness.spool_mm().map_or(String::new(), |mm| format!(" (spool {mm:.3} mm)"));
        let lengths = format!("{}{spool}", format_cut_lengths(harness));
        let mut notes = vec![format!("{} conductor(s)", harness.conductor_count)];
        if let Some(n) = &harness.notes {
            notes.push(n.clone());
        }
        csv_row(
            &mut csv,
            [
                "Harness",
                optional(&harness.vendor),
                optional(&harness.sku),
                optional(&harness.mpn),
                "",
                &harness.name,
                harness.kind.label(),
                &spec,
                &harness.quantity.to_string(),
                "",
                "",
                "",
                "",
                "",
                &lengths,
                "",
                "",
                &notes.join("; "),
            ],
        );
    }
    for part in &report.unclassified {
        let mass = part.total_mass_g.or_else(|| part.unit_mass_g.map(|g| g * part.quantity as f64));
        let mut notes = part.cut_label().map_or_else(|| part.reason.clone(), |cut| format!("{cut}. {}", part.reason));
        if part.mass_estimate.is_some() {
            notes.push_str(&format!("; {}", mass_text(mass, part.mass_estimate, "g")));
        }
        made_row(&mut csv, ["Unclassified", "", &part.name, "", optional(&part.material_description())], part.quantity, &dimensions(part.envelope_mm), mass, ["", &notes]);
    }
    csv
}

/// The cart a vendor's lines go in, `cart-{slug}.csv`, and its columns.
pub(crate) fn cart(vendor: &str) -> (String, &'static [&'static str]) {
    vendor_cart_spec(vendor)
}

pub fn render_vendor_carts(report: &BomReport) -> BTreeMap<String, String> {
    render_bom_vendor_carts(report)
}

pub fn render_markdown(report: &BomReport) -> String {
    let mut md = String::new();
    let summary = &report.summary;
    let priced_in_usd = report.buy_by_vendor.iter().flat_map(|group| &group.items).filter(|item| item.usd_order_cost().is_some()).count();
    let partial_cost = if priced_in_usd < summary.cots_line_items { " (partial)" } else { "" };
    let known_cost =
        if summary.known_cots_order_cost_usd == 0. && priced_in_usd < summary.cots_line_items { "—".to_string() } else { format!("${:.2}", summary.known_cots_order_cost_usd) };
    let non_usd_cost = if summary.known_cots_non_usd.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = summary.known_cots_non_usd.iter().map(|(cur, amt)| format!("{amt:.2} {}", markdown::text(cur))).collect();
        format!(" + {}", parts.join(", "))
    };
    let print_filament = summary_measure(report.print_3d.iter().map(|part| part.total_filament_mass_g), "g");
    let print_time = summary_measure(report.print_3d.iter().map(|part| part.total_print_time_min), "min");
    let cnc_mass = if let Some(range) = summary.total_machined_mass_range_g {
        format!("estimated {} g", mass_range(range))
    } else if summary.total_machined_mass_g.is_some() {
        measure(summary.total_machined_mass_g, "g")
    } else {
        let sum = summary_measure(report.cnc_laser.iter().map(|part| part.total_mass_g), "g");
        if report.cnc_laser.iter().any(|p| p.mass_estimate.is_some()) { format!("estimated {sum}") } else { sum }
    };
    let ref_note = if report.excluded_reference_instances > 0 { format!(" ({} reference excluded)", report.excluded_reference_instances) } else { String::new() };
    let batch_title = if report.effective_batch_units() > 1 { format!(" ({} units)", report.effective_batch_units()) } else { String::new() };
    let unlaid = report.not_laid_note.as_ref().map_or(String::new(), |note| format!("INCOMPLETE: {}\n\n", markdown::text(note)));
    let _ = writeln!(
        md,
        "# BOM: {}{batch_title}\n\n{unlaid}- {} instances{ref_note} → {} line items\n- Known COTS order cost (USD) {}{}{}\n- 3D print {} filament, {} estimated time\n- CNC / laser {} finished mass\n- Completeness gaps · {} without vendor or SKU, {} unpriced, {} unclassified",
        markdown::text(&report.assembly_name),
        report.total_placed_instances,
        report.total_line_items,
        known_cost,
        non_usd_cost,
        partial_cost,
        print_filament,
        print_time,
        cnc_mass,
        summary.cots_missing_vendor_or_sku,
        summary.cots_missing_price,
        summary.unclassified_line_items,
    );
    if summary.cnc_laser_assumed_process_line_items > 0 {
        md.truncate(md.trim_end().len());
        let _ = writeln!(md, ", {} CNC / laser with an assumed process", summary.cnc_laser_assumed_process_line_items);
    }
    if let Some(joints) = report.solder_note() {
        md.truncate(md.trim_end().len());
        let _ = writeln!(md, "\n- Make this: {joints}");
    }

    if let Some(hs) = &summary.harness_summary {
        let split = match (hs.total_wire_spool_mm > 0.0, hs.total_ribbon_length_mm > 0.0) {
            (true, true) => format!(" ({:.1} mm wire + {:.1} mm ribbon)", hs.total_wire_spool_mm, hs.total_ribbon_length_mm),
            _ => String::new(),
        };
        let h_word = if hs.harness_count == 1 { "harness" } else { "harnesses" };
        let c_word = if hs.total_conductors == 1 { "conductor" } else { "conductors" };
        let _ = writeln!(
            md,
            "- Harness cut list · {} {h_word}, {} {c_word}, {:.1} mm ({:.2} m) total spool length{split}",
            hs.harness_count,
            hs.total_conductors,
            hs.total_spool_length_mm,
            hs.total_spool_length_mm / 1000.0,
        );
    }

    if !summary.cannot_be_ordered.is_empty() {
        let _ = writeln!(md, "- No number to order by · {}", markdown::text(&summary.cannot_be_ordered.join("; ")));
    }

    if let Some(note) = mass_doubt_note(&report.mass_doubts) {
        let _ = writeln!(md, "- {}", markdown::text(&note));
    }

    if let Some(bench) = &report.bench {
        for warning in &bench.stock_warnings {
            let _ = writeln!(md, "- Stock check · {}", markdown::text(warning));
        }
        let cost = match bench.need_to_order_cost_usd {
            Some(total) => format!("${total:.2}"),
            None => {
                let known = bench.known_order_subtotal_usd.filter(|v| *v > 0.).map_or(String::new(), |v| format!("${v:.2} known, "));
                let other = if bench.non_usd_lines == 0 { String::new() } else { format!(", {} non-USD", bench.non_usd_lines) };
                format!("{known}{} unpriced{other}", bench.unpriced_lines)
            }
        };
        let saved = if let Some(saving) = bench.saved_order_cost_usd.filter(|s| *s > 0.) { format!(" (${:.2} saved)", saving) } else { String::new() };
        let _ = writeln!(md, "- Bench check · {} lines already on your bench{saved}, {} lines to order ({cost})", bench.matched_lines, bench.need_to_order_lines);
    }

    if let Some(bs) = &summary.batch_scaling {
        markdown::write_batch_scaling(&mut md, bs);
    }

    if !summary.category_breakdown.is_empty() {
        markdown::write_category_breakdown(&mut md, &summary.category_breakdown);
    }

    if let Some(est) = &summary.custom_fab_estimate {
        markdown::write_custom_fab_estimate(&mut md, est);
    }

    if report.pcb_fab.iter().any(|b| b.provisional) || report.buy_by_vendor.iter().flat_map(|g| &g.items).any(|i| i.source == "pcb_tsx") {
        let _ = writeln!(md, "\n**{TSX_NOTE}**");
    }
    let has_on_bench = report.buy_by_vendor.iter().flat_map(|g| &g.items).any(|i| i.on_bench.is_some());
    md.push_str(if has_on_bench { "\n## Need to Order (COTS Mechanical & Electronics)\n" } else { "\n## Buy (COTS Mechanical & Electronics)\n" });
    let mut any_order = false;
    for group in &report.buy_by_vendor {
        let items: Vec<&BuyItem> = group.items.iter().filter_map(BuyItem::to_order).collect();
        if has_on_bench && items.is_empty() {
            continue;
        }
        any_order = true;
        let _ = writeln!(md, "\n### {}\n", markdown::text(&group.vendor));
        md.push_str("| Qty | SKU / MPN | Part | Unit | Order | Link |\n| ---: | --- | --- | ---: | ---: | --- |\n");
        for item in items {
            write_buy_md_row(&mut md, item);
        }
    }
    if has_on_bench {
        if !any_order {
            md.push_str("\nNone — every COTS line matched your bench.\n");
        }
        md.push_str("\n## Already on Your Bench\n\n| Qty | Part | Matched Bench Item | Match |\n| ---: | --- | --- | --- |\n");
        for item in report.buy_by_vendor.iter().flat_map(|g| &g.items) {
            let Some(m) = &item.on_bench else { continue };
            let _ = writeln!(
                md,
                "| {} | {} | {} ({}) | {} |",
                item.stocked_qty(),
                markdown::text(&with_designators(item)),
                markdown::text(&m.bench_name),
                markdown::cell_code(&m.bench_id),
                markdown::text(&m.match_kind),
            );
        }
    }

    md.push_str("\n## 3D Print\n");
    if report.print_3d.is_empty() {
        md.push_str("\nNone.\n");
    } else {
        md.push_str("\n| Qty | Part | Material | Envelope (mm) | Filament (g) | Est. Time |\n| ---: | --- | --- | --- | ---: | ---: |\n");
        for part in &report.print_3d {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                part.quantity,
                markdown::text(&part.name),
                markdown::text(&part.material),
                dimensions(part.envelope_mm),
                measure(part.total_filament_mass_g, ""),
                measure(part.total_print_time_min, "min"),
            );
        }
        if report.print_3d.iter().any(|part| part.total_print_time_min.is_some()) {
            let _ = writeln!(
                md,
                "\nTimes are for a {}, without heating or supports. A {} takes about half as long on larger parts.",
                PrinterClass::PRUSA_MINI.name,
                PrinterClass::FAST.name
            );
        }
    }

    md.push_str("\n## CNC Machine / Laser Cut\n");
    if report.cnc_laser.is_empty() {
        md.push_str("\nNone.\n");
    } else {
        md.push_str("\n| Qty | Part | Process | Material | Finished (mm) | Raw Stock (mm) | Mass (g) |\n| ---: | --- | --- | --- | --- | --- | ---: |\n");
        for part in &report.cnc_laser {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} |",
                part.quantity,
                markdown::text(&part.name),
                part.process_label(),
                markdown::text(&part.material_note.as_ref().map_or_else(|| part.material.clone(), |note| format!("{} ({note})", part.material))),
                dimensions(part.envelope_mm),
                dimensions(part.raw_stock_mm),
                mass_text(part.total_mass_g, part.mass_estimate, ""),
            );
        }
        if report.cnc_laser.iter().any(|part| part.process_inferred) {
            let _ = writeln!(md, "\n(assumed): {}.", markdown::text(MachinedPart::ASSUMED_PROCESS_NOTE));
        }
    }

    if !report.pcb_fab.is_empty() {
        md.push_str("\n## PCB Fabrication\n\n| Qty | Board | Size (mm) | Layers | Components | Fab |\n| ---: | --- | --- | ---: | ---: | --- |\n");
        for board in &report.pcb_fab {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                board.quantity,
                markdown::text(&pcb_label(board.name.clone(), board.provisional)),
                dimensions([board.width_mm, board.height_mm, board.thickness_mm]),
                board.layers,
                board.component_count,
                markdown::link(&board.suggested_fab, &board.fab_url),
            );
        }
        if report.pcb_fab.iter().any(|board| board.component_count > 0) {
            md.push_str(
                "\nThese are bare boards. Their components are lines under Buy, to solder on yourself. If the fab supplies and fits them, leave those lines out of your order.\n",
            );
        }
    }

    if !report.harness_cut_list.is_empty() {
        markdown::write_harness_cut_list(&mut md, &report.harness_cut_list, summary.harness_summary.as_ref());
    }

    if !report.unclassified.is_empty() {
        md.push_str("\n## Unclassified\n\n| Qty | Part | Material | Envelope (mm) | Reason | First fix |\n| ---: | --- | --- | --- | --- | --- |\n");
        for part in &report.unclassified {
            let fix = part.fixes.first().map(|f| format!("{}: {}", f.route, f.add.join(" "))).unwrap_or_default();
            let name = part.cut_label().map_or_else(|| part.name.clone(), |cut| format!("{} — {cut}", part.name));
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                part.quantity,
                markdown::text(&name),
                markdown::text(optional(&part.material_description())),
                dimensions(part.envelope_mm),
                markdown::text(&part.reason),
                markdown::text(&fix)
            );
        }
    }
    md
}

fn write_buy_md_row(md: &mut String, item: &BuyItem) {
    let sku_mpn = match (item.sku.as_deref(), item.mpn.as_deref().or(item.or_equal.as_deref())) {
        (Some(sku), Some(mpn)) if sku != mpn => format!("{sku} / {mpn}"),
        (Some(part_number), _) | (_, Some(part_number)) => part_number.to_string(),
        _ => "—".to_string(),
    };
    let pack_problem = item.pack_size_problem();
    let qty = if item.packs_to_order.is_some() && pack_problem.is_none() {
        format!("{} (you need {})", pack_note(item.order_quantity(), item.effective_pack_qty()), item.quantity)
    } else {
        item.quantity.to_string()
    };
    let currency = item.price.as_ref().map_or("", |price| &price.currency);
    let unit_price = item.price.as_ref().filter(|_| pack_problem.is_none()).and_then(|price| price.unit_price);
    let mut name = with_designators(item);
    if let Some(hold) = item.order_hold() {
        let _ = write!(name, " — HOLD: {hold}");
    }
    if let Some(note) = item.price_note() {
        let _ = write!(name, " — {note}");
    }
    if let Some(prep) = &item.shop_prep {
        name.push_str(&format!(" — Shop prep: {prep}"));
    }
    let _ = writeln!(
        md,
        "| {qty} | {} | {} | {} | {} | {} |",
        markdown::text(&sku_mpn),
        markdown::text(&name),
        money(unit_price, currency),
        money(item.reconciled_order_cost(), currency),
        item_url(item).map_or_else(|| "—".to_string(), |(label, url)| markdown::link(label, url)),
    );
}

/// The item's name with its designators (`Connector (J1, J2)`).
fn with_designators(item: &BuyItem) -> String {
    let name = if item.designators.is_empty() { item.name.clone() } else { format!("{} ({})", item.name, item.designators.join(", ")) };
    pcb_label(name, item.source == "pcb_tsx")
}

/// A made, board, or unclassified part's row: no SKU, packs, or price columns.
/// `head` is section, vendor, name, process, material; `tail` is URL and notes.
fn made_row(csv: &mut String, head: [&str; 5], quantity: usize, size: &str, mass: Option<f64>, tail: [&str; 2]) {
    let [section, vendor, name, process, material] = head;
    let [url, notes] = tail;
    csv_row(csv, [section, vendor, "", "", "", name, process, material, &quantity.to_string(), "", "", "", "", "", size, &csv_number(mass), url, notes]);
}

fn csv_row<'a>(csv: &mut String, cells: impl IntoIterator<Item = &'a str>) {
    write_csv_row(csv, cells, true);
}

fn optional(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

fn csv_number(value: Option<impl ToString>) -> String {
    value.map_or_else(String::new, |number| number.to_string())
}

pub(crate) fn item_url(item: &BuyItem) -> Option<(&'static str, &str)> {
    if item.order_hold().is_some() {
        return None;
    }
    item.purchase_url.as_deref().map(|url| ("Buy", url)).or_else(|| item.lookup_url.as_deref().map(|url| ("Lookup", url)))
}

/// Show the integration range instead of extra digits on a point estimate.
fn mass_range([lo, hi]: [f64; 2]) -> String {
    let scale = if hi - lo >= 10.0 {
        1.0
    } else if hi - lo >= 1.0 {
        10.0
    } else {
        return format!("{lo}–{hi}");
    };
    format!("{}–{}", (lo * scale).floor() / scale, (hi * scale).ceil() / scale)
}

pub(crate) fn mass_text(value: Option<f64>, estimate: Option<MassEstimate>, unit: &str) -> String {
    let Some(m) = estimate else { return measure(value, unit) };
    let status = if m.unsettled {
        " (unsettled)"
    } else if m.sampled {
        " (sampled)"
    } else {
        ""
    };
    let suffix = if unit.is_empty() { "" } else { " g" };
    format!("estimated {}{suffix}{status}", mass_range(m.total_range_g))
}

pub(crate) fn measure(value: Option<f64>, unit: &str) -> String {
    match value {
        Some(raw) => {
            let value = if raw == 0.0 { 0.0 } else { raw };
            if unit.is_empty() { format!("{value:.1}") } else { format!("{value:.1} {unit}") }
        }
        None => "—".to_string(),
    }
}

/// A summary measure for people: the known lines' sum, marked `(partial)` when some lines are
/// unknown, and `—` when none is known.
pub(crate) fn summary_measure(values: impl Iterator<Item = Option<f64>>, unit: &str) -> String {
    let (sum, known, missing) = values.fold((0.0, false, false), |(sum, known, missing), value| (sum + value.unwrap_or(0.0), known || value.is_some(), missing || value.is_none()));
    let formatted = measure((known || !missing).then_some(sum), unit);
    if known && missing { format!("{formatted} (partial)") } else { formatted }
}

pub(crate) fn money(value: Option<f64>, currency: &str) -> String {
    let Some(value) = value else { return "—".to_string() };
    let amount = if value != 0.0 && value.abs() < 1e-8 {
        value.to_string()
    } else {
        let rounded = format!("{value:.8}");
        let trimmed = rounded.trim_end_matches('0');
        if trimmed.split_once('.').is_some_and(|(_, fraction)| fraction.len() > 2) { trimmed.to_owned() } else { format!("{value:.2}") }
    };
    match currency {
        "USD" => format!("${amount}"),
        "" => amount,
        _ => format!("{amount} {}", markdown::text(currency)),
    }
}

#[cfg(test)]
mod tests;
