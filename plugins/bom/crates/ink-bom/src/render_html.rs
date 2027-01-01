//! The BOM as one self-contained HTML parts page (layout and assets live in [`crate::parts_ui`]).
//!
//! Parts to order are grouped by vendor, parts to make follow, and anything with no vendor or
//! no way to make it yet sits under a quiet "Unsourced" heading. A part with no price shows a
//! dash: nothing is guessed, and the total only ever adds prices that are on file.

use std::collections::BTreeMap;

use crate::parts_ui::{self as ui, Action, Bench, BenchLine, Group, GroupKind, Page, Part, Price, Thumb};
use crate::render::{cart, mass_text, measure, pcb_label, render_vendor_carts};
use crate::types::markdown::dimensions;
use crate::types::{BomReport, BuyCategory, BuyItem, FabProcess, MachinedPart, PriceBasis, VendorGroup, mass_doubt_note};

pub use crate::parts_ui::INK_UI_CSS;

/// Render the BOM as one static, dependency-free HTML document (light/dark, printable).
pub fn render_html(report: &BomReport) -> String {
    let title = ui::humanize(&report.assembly_name);
    let carts = render_vendor_carts(report);
    let mut groups = Vec::new();
    let mut unsourced = Group::new(GroupKind::Unsourced, "Unsourced");
    let mut on_bench = Vec::new();
    for vendor in &report.buy_by_vendor {
        on_bench.extend(vendor.items.iter().filter_map(|item| {
            item.on_bench.as_ref().map(|found| BenchLine {
                quantity: item.stocked_qty(),
                name: pcb_label(item.name.clone(), item.source == "pcb_tsx"),
                have: found.bench_name.clone(),
            })
        }));
        let items: Vec<&BuyItem> = vendor.items.iter().filter_map(BuyItem::to_order).collect();
        if items.is_empty() {
            continue;
        }
        if vendor.matched_vendor {
            groups.push(vendor_group(vendor, &items, &carts));
        } else {
            unsourced.parts.extend(items.iter().map(|item| buy_part(item, None, true)));
        }
    }

    let mut make = Group::new(GroupKind::Make, "To make");
    make.parts.extend(report.print_3d.iter().map(|part| {
        let mut row = made_part(&part.name, Thumb::Print, "3D print", &part.material, part.material_inferred, part.quantity, part.envelope_mm);
        row.image = part.image_url.clone();
        row.fact("Filament", known(measure(part.total_filament_mass_g, "g")));
        row.fact("Print time", known(measure(part.total_print_time_min, "min")));
        if !part.estimation_assumptions.is_empty() && (part.total_filament_mass_g.is_some() || part.total_print_time_min.is_some()) {
            row.notes.push(format!("Estimate: {}", part.estimation_assumptions));
        }
        row.used_in = ui::places(&part.instance_paths);
        row
    }));
    make.parts.extend(report.cnc_laser.iter().map(|part| {
        let (process, thumb) = match part.process {
            FabProcess::CncMill => ("CNC mill", Thumb::Solid),
            FabProcess::CncTurn => ("CNC turn", Thumb::Shaft),
            FabProcess::LaserCut => ("Laser cut", Thumb::Plate),
            FabProcess::SheetMetal => ("Sheet metal", Thumb::Plate),
        };
        let mut row = made_part(&part.name, thumb, process, &part.material, part.material_inferred, part.quantity, part.envelope_mm);
        row.image = part.image_url.clone();
        row.fact("Material note", part.material_note.clone());
        row.fact("Stock", Some(format!("{} mm · {}", dimensions(part.raw_stock_mm), part.stock_form)));
        row.fact("Mass", known(mass_text(part.total_mass_g, part.mass_estimate, "g")));
        if part.process_inferred {
            if let Some(fact) = row.facts.iter_mut().find(|fact| fact.0 == "Process") {
                fact.1.push_str(" (assumed)");
            }
            row.notes.push(sentence(&format!("{}.", MachinedPart::ASSUMED_PROCESS_NOTE)));
        }
        row.used_in = ui::places(&part.instance_paths);
        row
    }));
    make.parts.extend(report.pcb_fab.iter().map(|board| {
        let mut row = Part::new(pcb_label(ui::humanize(&board.name), board.provisional), Thumb::Pcb, board.quantity);
        row.image = board.image_url.clone();
        row.spec = Some(format!("PCB · {} {}", board.layers, ui::plural(board.layers as usize, "layer", "layers")));
        row.source = Some("PCB".to_owned());
        row.fact("Quantity", Some(board.quantity.to_string()));
        row.fact("Size", Some(format!("{} mm", dimensions([board.width_mm, board.height_mm, board.thickness_mm]))));
        row.fact("Layers", Some(board.layers.to_string()));
        row.fact("Components", Some(board.components_text()));
        if !board.fab_url.is_empty() {
            let label = if board.suggested_fab.is_empty() { "Order boards".to_owned() } else { format!("Order at {}", board.suggested_fab) };
            row.link = Some((label, board.fab_url.clone()));
            row.link_on_row = true;
        }
        row
    }));
    if !make.parts.is_empty() {
        groups.push(make);
    }

    unsourced.parts.extend(report.unclassified.iter().map(|part| {
        let mut row = Part::new(ui::humanize(&part.name), Thumb::classify(&format!("{} {}", part.name, part.reason), Thumb::Solid), part.quantity);
        row.image = part.image_url.clone();
        let material = part.material_description();
        row.spec = match (part.cut_label(), material.as_deref()) {
            (Some(cut), Some(note)) => Some(format!("{cut} · {note}")),
            (cut, None) => cut,
            (None, Some(note)) => Some(ui::humanize(note)),
        };
        row.fact("Quantity", Some(part.quantity.to_string()));
        row.fact("Cut length", part.cut_length_mm.map(|mm| format!("{mm} mm each")));
        row.fact("Material", part.material.as_deref().map(ui::humanize));
        row.fact("Material note", part.material_note.clone());
        row.fact("Size", Some(format!("{} mm", dimensions(part.envelope_mm))));
        row.fact("Mass", known(mass_text(part.total_mass_g.or_else(|| part.unit_mass_g.map(|g| g * part.quantity as f64)), part.mass_estimate, "g")));
        if !part.reason.is_empty() {
            row.notes.push(sentence(&part.reason));
        }
        row.used_in = ui::places(&part.instance_paths);
        row
    }));
    if !unsourced.parts.is_empty() {
        groups.push(unsourced);
    }

    let bench = report.bench.as_ref().filter(|_| !on_bench.is_empty()).map(|bench| Bench::new(on_bench, bench.saved_order_cost_usd));
    let mut subtitle = match &report.target {
        Some(target) => format!("Parts list · {target}"),
        None => "Parts list".to_owned(),
    };
    if report.effective_batch_units() > 1 {
        subtitle.push_str(&format!(" · {} units", report.effective_batch_units()));
    }
    let mut notes: Vec<String> = report.not_laid_note.iter().cloned().collect();
    notes.extend(report.bench.iter().flat_map(|s| s.stock_warnings.iter().cloned()));
    let unnumbered = &report.summary.cannot_be_ordered;
    notes.extend((!unnumbered.is_empty()).then(|| format!("No number to order by: {}", unnumbered.join("; "))));
    notes.extend(mass_doubt_note(&report.mass_doubts));
    notes.extend(ui::batch_note(report.summary.batch_scaling.as_ref(), "total"));
    ui::render(&Page {
        doc_title: format!("{title} — Parts list"),
        generator: format!("ink-bom {}", report.schema_version),
        title,
        subtitle,
        bench,
        groups,
        notes,
        attrs: Vec::new(),
    })
}

fn vendor_group(vendor: &VendorGroup, items: &[&BuyItem], carts: &BTreeMap<String, String>) -> Group {
    let mut group = Group::new(GroupKind::Vendor, &vendor.vendor);
    // Subtotals cover the lines to order here, as the copied list does, and never mix currencies. A held line's price is on its own row.
    let mut other = BTreeMap::<&str, f64>::new();
    let to_order = || items.iter().filter(|item| item.order_hold().is_none());
    for item in to_order() {
        match (item.reconciled_order_cost(), &item.price) {
            (Some(cost), Some(price)) if price.currency.eq_ignore_ascii_case("USD") => group.usd += cost,
            (Some(cost), Some(price)) => *other.entry(price.currency.as_str()).or_default() += cost,
            _ => {}
        }
    }
    if to_order().any(|item| item.usd_order_cost().is_some()) {
        group.subtotals.push(ui::money(group.usd, "USD"));
    }
    group.subtotals.extend(other.iter().map(|(currency, amount)| ui::money(*amount, currency)));

    // One line per orderable part, in the shape the vendor's quick-order box takes.
    let pad = order_pad(&vendor.vendor);
    let separator = pad.map_or('\t', |(_, separator)| separator);
    let list: Vec<String> = to_order()
        .filter_map(|item| {
            let part = item
                .sku
                .as_deref()
                .map(str::trim)
                .filter(|s| !ink_bom_schema::missing_identifier(s))
                .or_else(|| item.mpn.as_deref().map(str::trim).filter(|s| !ink_bom_schema::missing_identifier(s)))?;
            let clean: String = part.chars().filter(|c| !matches!(c, '\r' | '\n' | '\t')).collect();
            (!clean.is_empty()).then(|| format!("{clean}{separator}{}", item.order_quantity()))
        })
        .collect();
    if !list.is_empty() {
        let list = list.join("\n");
        group.action = Some(match pad {
            Some((url, _)) => Action::Link { label: "Order pad", url: url.to_owned(), copy: Some(list.clone()) },
            None => Action::Copy { label: "Copy list", text: list.clone() },
        });
        group.copy_list = Some(list);
    }
    let file = format!("cart-{}.csv", cart(&vendor.vendor).0);
    group.csv = carts.get(&file).map(|csv| (file, csv.clone()));
    // With no order pad to open, each row links straight to its own page.
    group.parts = items.iter().map(|item| buy_part(item, Some(&vendor.vendor), pad.is_none())).collect();
    group
}

/// Vendors whose site takes a pasted part list: `(order page, part/quantity separator)`.
fn order_pad(vendor: &str) -> Option<(&'static str, char)> {
    match ui::vendor(vendor)?.key {
        "mcmaster" => Some((ink_bom_schema::order_pad::MCMASTER, '\t')),
        "gobilda" => Some((ink_bom_schema::order_pad::GOBILDA, ',')),
        "servocity" => Some((ink_bom_schema::order_pad::SERVOCITY, ',')),
        "thorlabs" => Some((ink_bom_schema::order_pad::THORLABS, ',')),
        _ => None,
    }
}

fn buy_part(item: &BuyItem, vendor: Option<&str>, link_on_row: bool) -> Part {
    let fallback = match item.category {
        BuyCategory::Fastener => Thumb::Screw,
        BuyCategory::Electronics | BuyCategory::Sensor => Thumb::Pcb,
        BuyCategory::Mechanical | BuyCategory::Motion | BuyCategory::Hardware => Thumb::Solid,
    };
    let number = item.sku.clone().or_else(|| item.mpn.clone());
    let thumb = Thumb::classify(&format!("{} {}", item.name, item.family.as_deref().unwrap_or_default()), fallback);
    let mut row = Part::new(pcb_label(ui::part_name(&item.name, number.as_deref()), item.source == "pcb_tsx"), thumb, item.quantity);
    row.image = item.image_url.clone();
    row.number = number;
    row.quantity_note = match item.packs_to_order {
        Some(_) => Some(ui::pack_note(item.order_quantity(), item.effective_pack_qty())),
        None => item.min_order_qty.filter(|min| *min > item.quantity).map(|min| format!("min {min}")).or_else(|| item.shop_prep.as_ref().map(|_| "cut / shop prep".to_owned())),
    };
    row.price_note = item.price_note().map(str::to_owned);
    let currency = item.price.as_ref().map_or("", |price| price.currency.as_str());
    if let Some(cost) = item.reconciled_order_cost() {
        row.price = Price::Amount(ui::money(cost, currency));
    }
    row.link = match (&item.purchase_url, &item.lookup_url, vendor) {
        (Some(url), _, Some(vendor)) => Some((format!("View at {vendor}"), url.clone())),
        (Some(url), _, None) => Some(("View part".to_owned(), url.clone())),
        (None, Some(url), _) => Some(("Search for this part".to_owned(), url.clone())),
        _ => None,
    };
    if let Some(reason) = item.order_hold() {
        row.link = None;
        row.notes.push(reason);
    }
    if item.pack_size_problem().is_some() {
        row.quantity_note = Some("Held until pack size is confirmed".into());
    }
    row.link_on_row = link_on_row;

    row.fact("Quantity", Some(item.quantity.to_string()));
    row.fact("Order", row.quantity_note.clone());
    if let (Some(cost), Some(price)) = (item.reconciled_order_cost(), &item.price) {
        let total = ui::money(cost, currency);
        let unit = match price.basis {
            PriceBasis::Pack => price.pack_price.map(|pack| format!("{} per pack", ui::money(pack, currency))),
            PriceBasis::Each => price.unit_price.map(|each| format!("{} each", ui::money(each, currency))),
            PriceBasis::PerLink => price.unit_price.map(|each| format!("{} per link", ui::money(each, currency))),
            PriceBasis::PerLb => price.unit_price.map(|each| format!("{} per lb", ui::money(each, currency))),
        };
        let mut line = vec![total];
        line.extend(unit.filter(|_| item.quantity > 1 || price.basis != PriceBasis::Each));
        // ISO timestamps read as their date; the time of a catalog snapshot is noise.
        line.extend(price.observed_at.as_deref().map(|at| format!("as of {}", at.split_once('T').filter(|(date, _)| date.len() == 10).map_or(at, |(date, _)| date))));
        row.fact("Price", Some(line.join(" · ")));
    }
    // The vendor is named once: by its product page button when there is one, else here.
    let named = row.link.as_ref().is_some_and(|(label, _)| vendor.is_some_and(|vendor| label.ends_with(vendor)));
    row.fact("Vendor", vendor.filter(|_| !named).map(str::to_owned));
    row.fact("Made by", item.manufacturer.clone().filter(|maker| vendor.is_none_or(|vendor| !same_vendor(maker, vendor))));
    row.fact("Maker part no.", item.mpn.clone().filter(|mpn| item.sku.as_ref().is_some_and(|sku| sku != mpn)));
    row.fact("One that fits", item.or_equal.clone());
    row.fact("Package", item.footprint.clone());
    row.fact("Designators", Some(item.designators.join(", ")).filter(|list| !list.is_empty()));
    row.fact("Shop prep", item.shop_prep.clone());
    row.fact("Mass", known(mass_text(item.total_mass_g, item.mass_estimate, "g")));
    let others: Vec<String> = item
        .alternate_suppliers
        .iter()
        .map(|other| {
            let mut words = vec![other.vendor.clone()];
            words.extend(other.sku.clone());
            words.extend(other.price.as_ref().and_then(|price| price.unit_price.map(|each| ui::money(each, &price.currency))));
            words.join(" ")
        })
        .collect();
    row.fact("Also at", Some(others.join(", ")).filter(|list| !list.is_empty() && item.order_hold().is_none()));
    // Pack prose repeats the Order fact; command-line hints mean nothing on a page.
    row.notes.extend(item.notes.iter().filter(|note| !(ui::is_cli_hint(note) || row.quantity_note.is_some() && ui::is_pack_note(note))).cloned());
    row.used_in = ui::places(&item.instance_paths);
    row
}

fn made_part(name: &str, thumb: Thumb, process: &str, material: &str, material_inferred: bool, quantity: usize, envelope_mm: [f64; 3]) -> Part {
    let material = ui::humanize(material);
    let mut row = Part::new(ui::humanize(name), thumb, quantity);
    row.spec = Some(if material.is_empty() { process.to_owned() } else { format!("{process} · {material}") });
    row.source = Some(process.to_owned());
    row.fact("Quantity", Some(quantity.to_string()));
    row.fact("Process", Some(process.to_owned()));
    row.fact("Material", Some(if material_inferred { format!("{material} (assumed)") } else { material }).filter(|material| !material.is_empty()));
    row.fact("Size", Some(format!("{} mm", dimensions(envelope_mm))));
    row
}

/// A measurement that is on file (`—` means it is not).
fn known(measured: String) -> Option<String> {
    (measured != "—").then_some(measured)
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// `McMaster-Carr` and `McMaster Carr Supply` are one vendor.
fn same_vendor(a: &str, b: &str) -> bool {
    ui::slug(a) == ui::slug(b) || ui::vendor(a).zip(ui::vendor(b)).is_some_and(|(a, b)| a.key == b.key)
}
