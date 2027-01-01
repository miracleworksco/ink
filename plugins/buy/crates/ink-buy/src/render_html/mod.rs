//! The Order Packet as one self-contained HTML parts page (layout and assets live in [`crate::parts_ui`]).
//!
//! Each vendor gets its logo, a subtotal and one action: open the cart, open the order pad with
//! the part list already on the clipboard, or get a quote. Hand-offs to the same vendor merge
//! into one section. Safe by construction: private checkout links never print, and a packet
//! that claims an order was placed or paid is refused instead of rendered.

mod detail;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use detail::vendor_detail;

use crate::parts_ui::{self as ui, Action, Bench, BenchLine, Group, GroupKind, Page, Part, Price, Thumb};
use crate::schema::{HandoffAction, OrderPacket, PreflightStatus, PriceFreshness, ProcurementHandoff, ProcurementItem};

pub use crate::parts_ui::INK_UI_CSS;

/// Why a packet cannot be rendered: it claims an order was placed or paid, which Ink never does.
pub fn safety_violation(packet: &OrderPacket) -> Option<String> {
    let unsafe_handoff = packet
        .handoffs
        .iter()
        .chain(&packet.custom_fabrication)
        .find(|handoff| handoff.safety.order_placed || handoff.safety.payment_submitted)
        .map(|handoff| handoff.vendor.clone());
    if packet.safety.order_placed || packet.safety.payment_submitted {
        Some("the order packet claims an order was placed or paid; Ink never places or pays for orders".to_owned())
    } else {
        unsafe_handoff.map(|vendor| format!("the {vendor} handoff claims an order was placed or paid; Ink never places or pays for orders"))
    }
}

/// Render the Order Packet as one static, dependency-free HTML document (light/dark, printable).
///
/// A packet whose safety block says an order was placed or paid is refused: the page carries
/// only the refusal, no carts, links or prices. [`crate::render::export_order_packet`] refuses
/// to write such a packet at all.
pub fn render_order_packet_html(packet: &OrderPacket) -> String {
    let title = ui::humanize(&packet.assembly_name);
    let doc_title = format!("{title} — Order parts");
    let generator = format!("ink-buy {}", packet.schema_version);
    if let Some(reason) = safety_violation(packet) {
        return ui::render_refusal(&doc_title, &generator, &title, "Order parts", &reason);
    }

    // Vendor orders run from the most capable hand-off down, custom parts after; hand-offs that
    // share a vendor and an action become one section.
    let mut bought: Vec<&ProcurementHandoff> = packet.handoffs.iter().collect();
    bought.sort_by(|a, b| b.rung.cmp(&a.rung).then_with(|| a.vendor.cmp(&b.vendor)));
    let mut sections: Vec<Section<'_>> = Vec::new();
    for (handoff, custom) in bought.into_iter().map(|handoff| (handoff, false)).chain(packet.custom_fabrication.iter().map(|handoff| (handoff, true))) {
        let kind = group_kind(&handoff.vendor);
        let key = match kind {
            GroupKind::Vendor => format!("{}\n{}", handoff.vendor, signature(&handoff.handoff)),
            GroupKind::Make => "make".to_owned(),
            GroupKind::Unsourced => "unsourced".to_owned(),
        };
        match sections.iter_mut().find(|section| section.key == key) {
            Some(section) => section.handoffs.push((handoff, custom)),
            None => sections.push(Section { key, kind, handoffs: vec![(handoff, custom)] }),
        }
    }
    // Stable: vendors keep their order, then what is made, then what has no source yet.
    sections.sort_by_key(|section| match section.kind {
        GroupKind::Vendor => 0,
        GroupKind::Make => 1,
        GroupKind::Unsourced => 2,
    });

    let bench = packet.bench_subtracted.as_ref().filter(|bench| !bench.subtracted_items.is_empty()).map(|bench| {
        let lines = bench.subtracted_items.iter().map(|item| BenchLine { quantity: item.quantity, name: item.name.clone(), have: item.bench_name.clone() }).collect();
        Bench::new(lines, bench.saved_order_cost_usd)
    });
    let mut notes = vec![crate::schema::NOT_CHECKED.to_owned()];
    notes.extend(ui::batch_note(packet.summary.batch_scaling.as_ref(), "COTS total"));
    let unclassified = packet.summary.unclassified_parts;
    if unclassified > 0 {
        notes.push(format!("{unclassified} unclassified {} not included in this order.", ui::plural(unclassified, "part is", "parts are")));
    }
    if packet.summary.vendor_handoffs > 1 && !packet.summary.vendor_split_note.is_empty() {
        notes.push(packet.summary.vendor_split_note.clone());
    }
    notes.extend(packet.summary.procurement_hold());
    notes.extend(packet.summary.cost_note().map(|cost| format!("Cost known: {cost}.")));
    if packet.summary.solder_joints > 0 {
        notes.push(format!("Make this: {} solder {}.", packet.summary.solder_joints, ui::plural(packet.summary.solder_joints, "joint", "joints")));
    }
    notes.extend(packet.summary.stock_warnings.iter().cloned());
    notes.push("Nothing is ordered until you check out with each vendor.".to_owned());
    let mut subtitle = packet.summary.incomplete_headline().map_or_else(|| "Order parts".to_owned(), |headline| format!("Order parts · {headline}"));
    if packet.summary.batch_units > 1 {
        subtitle.push_str(&format!(" · {} units", packet.summary.batch_units));
    }
    ui::render(&Page {
        doc_title,
        generator,
        title,
        subtitle,
        bench,
        groups: sections.iter().map(group).collect(),
        notes,
        attrs: vec![("order-placed", packet.safety.order_placed.to_string()), ("payment-submitted", packet.safety.payment_submitted.to_string())],
    })
}

pub(super) struct Section<'a> {
    key: String,
    kind: GroupKind,
    /// Each hand-off, and whether it is a custom part (priced by quote) rather than a catalog buy.
    pub(super) handoffs: Vec<(&'a ProcurementHandoff, bool)>,
}

/// `Custom CNC Mill` and friends are parts with a process but no shop chosen; a vendor Ink
/// could not match is no vendor at all.
fn group_kind(vendor: &str) -> GroupKind {
    if crate::bom::holds::is_unsourced(vendor) {
        GroupKind::Unsourced
    } else if vendor.starts_with("Custom ") {
        GroupKind::Make
    } else {
        GroupKind::Vendor
    }
}

/// What a hand-off's action opens. Two hand-offs merge only when one button serves both.
fn signature(action: &HandoffAction) -> String {
    match action {
        HandoffAction::OpenCheckoutUrl { url, .. } => format!("checkout {url}"),
        HandoffAction::OpenCartUrl { url, .. } => format!("cart {url}"),
        HandoffAction::CopyOrderPad { upload_url, filename, .. } => format!("pad {upload_url} {filename}"),
        HandoffAction::UploadBundle { upload_url, .. } => format!("upload {upload_url}"),
        HandoffAction::OpenLinks { .. } => "links".to_owned(),
    }
}

fn group(section: &Section<'_>) -> Group {
    let (first, _) = section.handoffs[0];
    let title = match section.kind {
        GroupKind::Vendor => first.vendor.as_str(),
        GroupKind::Make => "To make",
        GroupKind::Unsourced => "No seller named",
    };
    let mut group = Group::new(section.kind, title);
    group.attrs = vec![("rung", first.rung.as_u8().to_string()), ("adapter", first.adapter.clone())];

    // Subtotals never mix currencies; only dollars reach the page total. Budgetary estimates are
    // not prices to pay, so they stay on their rows and out of every total.
    let mut other = BTreeMap::<&str, f64>::new();
    let mut any_usd = false;
    for (handoff, _) in &section.handoffs {
        let pricing = &handoff.pricing;
        if pricing.freshness == PriceFreshness::BudgetaryEstimate {
            continue;
        }
        match (pricing.order_total, pricing.currency.as_deref()) {
            (Some(total), Some(currency)) if currency.eq_ignore_ascii_case("USD") => {
                group.usd += total;
                any_usd = true;
            }
            // An order in one foreign currency carries its total here and in the breakdown below.
            (Some(total), currency) if !pricing.non_usd_subtotals.contains_key(currency.unwrap_or_default()) => *other.entry(currency.unwrap_or_default()).or_default() += total,
            _ => {}
        }
        for (currency, amount) in &pricing.non_usd_subtotals {
            *other.entry(currency.as_str()).or_default() += amount;
        }
    }
    if any_usd {
        group.subtotals.push(ui::money(group.usd, "USD"));
    }
    group.subtotals.extend(other.iter().map(|(currency, amount)| ui::money(*amount, currency)));

    if section.kind == GroupKind::Vendor {
        match &first.handoff {
            HandoffAction::OpenCheckoutUrl { url, is_private_link, .. } => {
                group.action = Some(Action::Link { label: "Checkout", url: url.clone(), copy: None });
                group.private = *is_private_link;
            }
            HandoffAction::OpenCartUrl { url, is_private_link, unresolved_skus, .. } => {
                group.action = Some(Action::Link { label: "Open cart", url: url.clone(), copy: None });
                group.private = *is_private_link;
                if !unresolved_skus.is_empty() {
                    group.flags.push(format!("{} to add by hand", unresolved_skus.len()));
                }
            }
            HandoffAction::CopyOrderPad { paste_text, csv_content, filename, upload_url, .. } => {
                let list = Some(paste_text.clone()).filter(|text| !text.is_empty());
                group.action = Some(Action::Link { label: if list.is_none() { "Bulk order" } else { "Order pad" }, url: upload_url.clone(), copy: list.clone() });
                group.copy_list = list;
                group.csv = Some((filename.clone(), csv_content.clone()));
            }
            HandoffAction::UploadBundle { .. } => {
                group.action = Some(Action::Detail {
                    label: if first.preflight.credentials_required {
                        "Set up access"
                    } else if first.workflow() == "manual_upload" {
                        "Upload files"
                    } else {
                        "Quote details"
                    },
                })
            }
            HandoffAction::OpenLinks { .. } => {}
        }
        // One flag per vendor: how many of its parts a check stopped, not how many messages it wrote.
        let failed = section.handoffs.iter().filter(|(handoff, _)| handoff.preflight.status == PreflightStatus::Fail).count();
        match (failed, section.handoffs.len()) {
            (0, _) => {}
            (_, 1) => group.flags.push("Checks failed".to_owned()),
            (failed, _) => group.flags.push(format!("{failed} {} failed checks", ui::plural(failed, "part", "parts"))),
        }
        group.detail = Some(vendor_detail(section)).filter(|detail| !detail.is_empty());
    }

    for (handoff, custom) in &section.handoffs {
        group.parts.extend(handoff.items.iter().map(|item| part(handoff, item, section.kind, *custom)));
    }
    group
}

fn part(handoff: &ProcurementHandoff, item: &ProcurementItem, kind: GroupKind, custom: bool) -> Part {
    // A bought part is drawn from its name. A custom one is drawn from how it is made, since its
    // name is the designer's (`motor-mount` is not a motor): the shop's trade, else its process.
    let thumb = match (custom, ui::vendor(&handoff.vendor).map(|vendor| vendor.key)) {
        (false, _) => Thumb::classify(&item.name, Thumb::Solid),
        (true, Some("sendcutsend" | "oshcut")) => Thumb::Plate,
        (true, Some("slant3d")) => Thumb::Print,
        (true, _) => Thumb::classify(&format!("{} {}", item.notes.join(" "), handoff.vendor), Thumb::Solid),
    };
    let number = item.sku.clone().or_else(|| item.mpn.clone());
    let mut row = Part::new(ui::part_name(&ui::humanize(&item.name), number.as_deref()), thumb, item.quantity);
    row.image = item.image_url.clone();
    row.number = number;
    row.quantity_note = match item.pack_qty {
        Some(pack) if pack > 1 => Some(ui::pack_note(item.order_quantity.max(1), Some(pack))),
        _ if item.order_quantity > item.quantity => Some(format!("min {}", item.order_quantity)),
        _ => item.order_note.clone(),
    };
    row.price_note = item.price_note.clone();
    let currency = item.currency.as_deref().unwrap_or_default();
    row.price = match item.order_cost {
        Some(cost) if item.price_freshness == PriceFreshness::BudgetaryEstimate => Price::Amount(format!("≈ {}", ui::money(cost, currency))),
        Some(cost) => Price::Amount(ui::money(cost, currency)),
        None if custom => Price::Quote,
        None => Price::None,
    };
    if item.in_stock == Some(false) {
        row.flag = Some("Out of stock".to_owned());
    } else if handoff.preflight.status == PreflightStatus::Fail && handoff.items.len() == 1 {
        row.flag = Some("Failed checks".to_owned());
    }

    if let Some(process) = item.assumed_process {
        row.flag.get_or_insert_with(|| "Confirm process".to_owned());
        row.notes.push(process.assumption_note());
    }

    if item.shop_prep.is_some() {
        row.flag.get_or_insert_with(|| "Shop prep".to_owned());
    }

    let links = match &handoff.handoff {
        HandoffAction::OpenLinks { links, .. } => links.as_slice(),
        _ => &[],
    };
    let upload_url = match &handoff.handoff {
        HandoffAction::UploadBundle { upload_url, .. } => Some(upload_url.as_str()),
        _ => None,
    };
    let listed = links.iter().find(|link| link.name == item.name);
    let url = listed.map(|link| link.url.as_str()).or(item.url.as_deref()).filter(|url| item.purchase_hold.is_none() && !url.is_empty() && Some(*url) != upload_url);
    row.link = url.map(|url| {
        let direct = listed.is_none_or(|link| link.is_direct_product_url);
        let label = if direct && kind == GroupKind::Vendor { format!("View at {}", handoff.vendor) } else { "Search for this part".to_owned() };
        (label, url.to_owned())
    });
    row.link_on_row = matches!(handoff.handoff, HandoffAction::OpenLinks { .. });

    row.fact("How to get it", item.source.as_ref().map(|s| s.say.clone()));
    row.fact("Quantity", Some(item.quantity.to_string()));
    row.fact("Order", row.quantity_note.clone());
    if let Some(cost) = item.order_cost {
        // Older packets recorded only the newest date across a vendor's lines.
        let single_date = handoff.pricing.observed_at.as_ref().filter(|_| handoff.items.len() == 1);
        let mut line = vec![ui::money(cost, currency)];
        line.extend(item.unit_price.filter(|_| item.quantity > 1 && item.pack_qty.is_none_or(|pack| pack <= 1)).map(|each| format!("{} each", ui::money(each, currency))));
        line.push(match item.price_freshness {
            PriceFreshness::LiveQuote => "live quote".to_owned(),
            PriceFreshness::LiveStorePrice => "live price".to_owned(),
            PriceFreshness::BudgetaryEstimate => "budgetary estimate".to_owned(),
            PriceFreshness::ObservedCatalog | PriceFreshness::QuoteRequired => match item.observed_at.as_ref().or(single_date) {
                Some(at) => format!("catalog price from {at}"),
                None => "catalog price".to_owned(),
            },
        });
        row.fact("Price", Some(line.join(" · ")));
    }
    row.fact("Stock", (item.in_stock == Some(true)).then(|| "In stock".to_owned()));
    // The vendor is named once: by its product page button when there is one, else here.
    let named = row.link.as_ref().is_some_and(|(label, _)| label.ends_with(&handoff.vendor));
    row.fact("Vendor", (kind == GroupKind::Vendor && !named).then(|| handoff.vendor.clone()));
    row.fact("Maker part no.", item.mpn.clone().filter(|mpn| item.sku.as_ref().is_some_and(|sku| sku != mpn)));
    row.fact("Shop prep", item.shop_prep.clone());

    // `Process: CNC Mill | Material: aluminum-6061` is a set of facts; anything else is a note.
    // Pack and minimum-order notes repeat the Order fact, and command-line hints mean nothing
    // on a page: both are dropped.
    let mut spec = Vec::new();
    if !item.design_notes.is_empty() {
        row.notes.push(format!("The design says: {}", item.design_notes.join("; ")));
    }
    for note in &item.notes {
        if (row.quantity_note.is_some() && ui::is_pack_note(note)) || ui::is_cli_hint(note) {
            continue;
        }
        let pairs: Vec<(&str, &str)> = note.split(" | ").filter_map(|piece| piece.split_once(": ")).filter(|(label, _)| is_label(label)).collect();
        if pairs.len() == note.split(" | ").count() {
            for (label, value) in pairs {
                let value = if label == "Process" { sentence_case(value) } else { ui::humanize(value) };
                spec.push(value.clone());
                row.fact(label, Some(value));
            }
        } else {
            row.notes.push(note.replace(" | ", " · "));
        }
    }
    if row.number.is_none() && !spec.is_empty() {
        row.spec = Some(spec.join(" · "));
    }
    if kind == GroupKind::Make {
        row.source = handoff.vendor.strip_prefix("Custom ").map(sentence_case);
        // With no shop chosen there is no vendor section to carry the how-to: it rides on the part.
        if let HandoffAction::OpenLinks { instructions, .. } = &handoff.handoff
            && !instructions.is_empty()
            && !ui::is_cli_hint(instructions)
        {
            row.notes.push(instructions.clone());
        }
    }
    row.used_in = ui::places(&item.instance_paths);
    row
}

/// `CNC Mill` → `CNC mill`, `3D Print (FDM)` → `3D print (FDM)`: a label set as a phrase, acronyms kept.
fn sentence_case(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for (index, word) in label.split(' ').enumerate() {
        let mut chars = word.chars();
        let first = chars.next();
        let titled = first.is_some_and(|ch| ch.is_ascii_uppercase()) && !chars.as_str().is_empty() && chars.as_str().chars().all(|ch| ch.is_ascii_lowercase());
        if index > 0 {
            out.push(' ');
            out.push_str(&if titled { word.to_ascii_lowercase() } else { word.to_owned() });
        } else {
            out.extend(first.map(|ch| ch.to_ascii_uppercase()));
            out.push_str(chars.as_str());
        }
    }
    out
}

/// A short capitalised label such as `Material` or `Process`, not a sentence or a URL scheme.
fn is_label(label: &str) -> bool {
    label.len() <= 24 && label.starts_with(|ch: char| ch.is_ascii_uppercase()) && label.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == ' ')
}
