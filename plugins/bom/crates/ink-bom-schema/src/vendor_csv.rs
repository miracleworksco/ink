//! Per-vendor CSV cart export shared by `ink bom` and `ink buy`.
//!
//! Emits vendor-native quick-order / BOM-upload CSV files (`cart-mcmaster-carr.csv`,
//! `cart-digikey.csv`, `cart-mouser.csv`, `cart-lcsc.csv`, and generic `cart-<vendor>.csv`)
//! using RFC-4180 quoting, CRLF terminators, and OWASP CSV formula-injection protection.

use std::{collections::BTreeMap, path::Path};

use crate::{BomReport, BuyItem, missing_identifier, write_csv_row};

/// Lowercase ASCII slug for vendor filenames (`McMaster-Carr` -> `mcmaster-carr`).
pub fn vendor_slug(vendor: &str) -> String {
    vendor.split(|ch: char| !ch.is_ascii_alphanumeric()).filter(|part| !part.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-")
}

/// Canonical cart slug and CSV header row for a vendor name.
pub fn vendor_cart_spec(vendor: &str) -> (String, &'static [&'static str]) {
    let slug = vendor_slug(vendor);
    let (name, header): (&str, &'static [&'static str]) = match slug.as_str() {
        "mcmaster-carr" | "mcmaster" => ("mcmaster-carr", &["Part Number", "Quantity"]),
        "digikey" | "digi-key" => ("digikey", &["Quantity", "Part Number", "Manufacturer Part Number", "Customer Reference"]),
        "lcsc" | "jlcpcb" => ("lcsc", &["LCSC Part #", "Quantity", "Comment", "Designator", "Footprint"]),
        "mouser" => ("mouser", &["Mouser Part Number", "Quantity", "Customer Part Number"]),
        _ => (&slug, &["SKU", "Quantity", "MPN", "Name", "URL"]),
    };
    (name.to_owned(), header)
}

/// Canonical cart filename (`cart-<slug>.csv`) for a vendor name.
pub fn vendor_cart_filename(vendor: &str) -> String {
    let (slug, _) = vendor_cart_spec(vendor);
    format!("cart-{slug}.csv")
}

/// Never leave an older, uploadable cart beside a new order that no longer needs it.
/// Re-exporting the same set of carts is fine. Never remove a file from the user's folder.
/// `also_a_cart` names other order files a caller writes there.
pub fn check_previous_carts(dir: &Path, current: &BTreeMap<String, String>, also_a_cart: impl Fn(&str) -> bool) -> Result<(), String> {
    let read_error = |e| format!("failed to read {}: {e}", dir.display());
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Creating a missing prefix can make new/../carts reach an existing order.
            if let Some(parent) = dir.ancestors().find(|p| p.ends_with("..")) {
                parent.metadata().map_err(read_error)?;
            }
            return Ok(());
        }
        other => other.map_err(read_error)?,
    };
    for entry in entries {
        let entry = entry.map_err(read_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (also_a_cart(&name) || name.starts_with("cart-") && name.ends_with(".csv")) && !current.contains_key(name.as_ref()) {
            return Err(format!("{} would leave an old cart in the new order. Choose a fresh export folder.", entry.path().display()));
        }
    }
    Ok(())
}

/// Strip control characters (`\r`, `\n`, `\t`, `\0`) and reject placeholder part codes.
pub fn clean_part_code(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    let code: String = raw.chars().filter(|c| !c.is_control()).collect();
    if missing_identifier(&code) {
        return String::new();
    }
    code.trim().to_owned()
}

/// One orderable COTS line item ready to serialize into a vendor cart CSV.
#[derive(Clone, Debug, Default)]
pub struct VendorCartLine {
    pub vendor: String,
    pub matched_vendor: bool,
    pub sku: Option<String>,
    pub mpn: Option<String>,
    pub name: String,
    /// Vendor order quantity (number of packs when sold in packs, else `max(design_qty, moq)`).
    pub order_qty: usize,
    /// Pack size when sold in packs (`> 1`), used to expand piece counts for LCSC.
    pub pack_qty: Option<usize>,
    pub designators: Vec<String>,
    pub footprint: Option<String>,
    pub url: Option<String>,
    pub purchase_hold: Option<String>,
}

impl VendorCartLine {
    /// Convert a BOM [`BuyItem`] (already resolved via [`BuyItem::to_order`]) into a cart line.
    fn from_buy_item(item: &BuyItem, matched_vendor: bool) -> Self {
        Self {
            vendor: item.vendor.clone(),
            matched_vendor: matched_vendor && item.has_vendor && item.pack_size_problem().is_none() && item.cuts_mm.is_empty(),
            sku: item.sku.clone(),
            mpn: item.mpn.clone(),
            name: item.name.clone(),
            order_qty: item.order_quantity(),
            pack_qty: item.effective_pack_qty(),
            designators: item.designators.clone(),
            footprint: item.footprint.clone(),
            url: item.best_url().map(|(u, _)| u.to_owned()),
            purchase_hold: item.purchase_hold.clone(),
        }
    }
}

/// Render per-vendor CSV carts (`cart-<slug>.csv` -> CSV content) from normalized cart lines.
///
/// Unmatched vendors, held lines (`purchase_hold`), zero-quantity lines, and lines with neither a
/// real SKU nor a real MPN are excluded cleanly.
pub fn render_vendor_cart_csvs<'a>(lines: impl IntoIterator<Item = &'a VendorCartLine>) -> BTreeMap<String, String> {
    let mut carts: BTreeMap<String, String> = BTreeMap::new();
    for line in lines {
        if !line.matched_vendor || line.purchase_hold.is_some() || line.order_qty == 0 {
            continue;
        }
        let sku = clean_part_code(line.sku.as_deref());
        let mpn = clean_part_code(line.mpn.as_deref());
        if sku.is_empty() && mpn.is_empty() {
            continue;
        }
        let (slug, header) = vendor_cart_spec(&line.vendor);
        if slug.is_empty() {
            continue;
        }
        let csv = carts.entry(format!("cart-{slug}.csv")).or_insert_with(|| {
            let mut csv = String::new();
            write_csv_row(&mut csv, header.iter().copied(), true);
            csv
        });
        let qty_num = if slug == "lcsc" { line.order_qty.saturating_mul(line.pack_qty.filter(|&p| p > 1).unwrap_or(1)) } else { line.order_qty };
        let quantity = qty_num.to_string();
        let designators = line.designators.join(", ");
        let reference = if designators.is_empty() { line.name.as_str() } else { designators.as_str() };
        let primary = if sku.is_empty() { mpn.as_str() } else { sku.as_str() };
        match slug.as_str() {
            "mcmaster-carr" => write_csv_row(csv, [primary, &quantity], true),
            "digikey" => write_csv_row(csv, [&quantity, sku.as_str(), mpn.as_str(), reference], true),
            "lcsc" => write_csv_row(
                csv,
                [primary, &quantity, if mpn.is_empty() { line.name.as_str() } else { mpn.as_str() }, designators.as_str(), line.footprint.as_deref().unwrap_or("")],
                true,
            ),
            "mouser" => write_csv_row(csv, [primary, &quantity, if !sku.is_empty() && !mpn.is_empty() { mpn.as_str() } else { reference }], true),
            _ => write_csv_row(csv, [sku.as_str(), &quantity, mpn.as_str(), line.name.as_str(), line.url.as_deref().unwrap_or("")], true),
        }
    }
    carts
}

/// Render per-vendor CSV carts directly from a [`BomReport`] (respecting bench subtraction).
pub fn render_bom_vendor_carts(report: &BomReport) -> BTreeMap<String, String> {
    let lines: Vec<VendorCartLine> = crate::holds::hold_open_lines(report)
        .0
        .iter()
        .filter(|g| g.matched_vendor)
        .flat_map(|g| g.items.iter().filter_map(BuyItem::to_order).map(move |item| VendorCartLine::from_buy_item(item, g.matched_vendor)))
        .collect();
    render_vendor_cart_csvs(&lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_codes_hidden_behind_control_bytes_are_rejected() {
        for raw in ["N/A\0", "\0TBD", "unknown\u{1b}", "\u{7f}-", "N\0/A"] {
            assert_eq!(clean_part_code(Some(raw)), "", "{raw:?}");
        }
        assert_eq!(clean_part_code(Some(" \091290A113\r\n")), "91290A113");
        let placeholder =
            VendorCartLine { vendor: "McMaster-Carr".into(), matched_vendor: true, sku: Some("N/A\0".into()), name: "screw".into(), order_qty: 1, ..Default::default() };
        assert!(render_vendor_cart_csvs([&placeholder]).is_empty());
    }

    #[test]
    fn vendor_carts_handle_special_chars_packs_control_bytes_and_multi_unit_scaling() {
        let lines = vec![
            VendorCartLine {
                vendor: "McMaster-Carr".into(),
                matched_vendor: true,
                sku: Some("91290A113\0\r\n".into()),
                name: "M3×8 SHCS, \"black-oxide\"".into(),
                order_qty: 2,
                pack_qty: Some(100),
                ..Default::default()
            },
            VendorCartLine {
                vendor: "DigiKey".into(),
                matched_vendor: true,
                sku: Some("3050-22-BL-ND".into()),
                mpn: Some("=3050/22".into()),
                name: "22 AWG wire, \"blue\"\nspool".into(),
                order_qty: 25,
                ..Default::default()
            },
            VendorCartLine {
                vendor: "Mouser".into(),
                matched_vendor: true,
                sku: Some("N/A".into()),
                mpn: Some("NE8FDY-C6".into()),
                name: "@Panel, \"Ethernet\"".into(),
                order_qty: 10,
                ..Default::default()
            },
            VendorCartLine {
                vendor: "LCSC".into(),
                matched_vendor: true,
                sku: Some("C25804".into()),
                mpn: Some("RC0603FR-0710KL".into()),
                name: "10k resistor".into(),
                order_qty: 2,
                pack_qty: Some(50),
                designators: vec!["R1".into(), "R2".into()],
                footprint: Some("0603".into()),
                ..Default::default()
            },
            VendorCartLine {
                vendor: "West3D".into(),
                matched_vendor: true,
                sku: Some("LDO-42STH40".into()),
                mpn: Some("LDO-42STH40-1684AC".into()),
                name: "NEMA 17, 40 mm, +high-torque".into(),
                order_qty: 20,
                url: Some("https://west3d.com/products/ldo-42sth40".into()),
                ..Default::default()
            },
            // Held and unmatched lines must never appear.
            VendorCartLine {
                vendor: "McMaster-Carr".into(),
                matched_vendor: true,
                sku: Some("91290A999".into()),
                name: "Held screw".into(),
                order_qty: 1,
                purchase_hold: Some("unverified".into()),
                ..Default::default()
            },
            VendorCartLine { vendor: "Unmatched Vendor".into(), matched_vendor: false, mpn: Some("MGN12H".into()), name: "Carriage".into(), order_qty: 10, ..Default::default() },
        ];
        let carts = render_vendor_cart_csvs(&lines);
        assert_eq!(carts.len(), 5, "{carts:?}");
        assert_eq!(carts["cart-mcmaster-carr.csv"], "Part Number,Quantity\r\n91290A113,2\r\n");
        assert_eq!(
            carts["cart-digikey.csv"],
            "Quantity,Part Number,Manufacturer Part Number,Customer Reference\r\n25,3050-22-BL-ND,'=3050/22,\"22 AWG wire, \"\"blue\"\"\nspool\"\r\n"
        );
        assert_eq!(carts["cart-mouser.csv"], "Mouser Part Number,Quantity,Customer Part Number\r\nNE8FDY-C6,10,\"'@Panel, \"\"Ethernet\"\"\"\r\n");
        assert_eq!(carts["cart-lcsc.csv"], "LCSC Part #,Quantity,Comment,Designator,Footprint\r\nC25804,100,RC0603FR-0710KL,\"R1, R2\",0603\r\n");
        assert_eq!(
            carts["cart-west3d.csv"],
            "SKU,Quantity,MPN,Name,URL\r\nLDO-42STH40,20,LDO-42STH40-1684AC,\"NEMA 17, 40 mm, +high-torque\",https://west3d.com/products/ldo-42sth40\r\n"
        );
    }
}
