//! Exported BOM CSV (JLCPCB / EasyEDA style), read per RFC 4180.

use super::{Part, nonempty, observed_price};
use std::collections::BTreeSet;

pub(super) fn parse_bom_csv(content: &str) -> Result<Vec<Part>, String> {
    let mut rows = csv_records(content.trim_start_matches('\u{feff}'))?.into_iter();
    let headers: Vec<String> = rows
        .next()
        .ok_or("missing BOM CSV header")?
        .iter()
        .map(|header| header.bytes().filter(u8::is_ascii_alphanumeric).map(|byte| char::from(byte.to_ascii_lowercase())).collect())
        .collect();
    let column = |aliases: &[&str]| aliases.iter().find_map(|alias| headers.iter().position(|header| header == alias));
    let designator_col = column(&["designator", "designators", "refdes", "referencedesignator", "referencedesignators", "reference", "ref", "refs"]);
    let quantity_col = column(&["quantity", "qty", "quantityperpcb", "qtyperpcb"]);
    if designator_col.is_none() && quantity_col.is_none() {
        return Err("BOM CSV requires a Designator or Quantity column".to_owned());
    }
    let name_col = column(&["comment", "description", "value", "name", "part"]);
    let footprint_col = column(&["footprint", "package"]);
    let mpn_col = column(&["manufacturerpartnumber", "manufacturerpart", "mfrpartnumber", "mpn"]);
    let maker_col = column(&["manufacturer", "mfr"]);
    let price_col = column(&["unitpriceusd", "unitprice", "price"]);
    let currency_col = column(&["currency", "pricecurrency"]);
    let supplier_cols = [
        ("lcsc", column(&["lcscpart", "lcscpartnumber", "lcsc", "lcscsku"])),
        ("jlcpcb", column(&["jlcpcbpart", "jlcpcbpartnumber", "jlcpcb", "jlcpcbsku"])),
        ("digikey", column(&["digikeypart", "digikeypartnumber", "digikey", "digikeysku"])),
        ("mouser", column(&["mouserpart", "mouserpartnumber", "mouser", "mousersku"])),
    ];
    let mut parts = Vec::new();
    for (index, row) in rows.enumerate() {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let row_number = index + 2;
        if row.len() != headers.len() {
            return Err(format!("BOM CSV record {row_number}: expected {} columns, found {}", headers.len(), row.len()));
        }
        let get = |column: Option<usize>| column.and_then(|index| nonempty(&row[index]));
        let designators: BTreeSet<_> = get(designator_col)
            .unwrap_or_default()
            .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';'))
            .filter(|designator| !designator.is_empty())
            .map(str::to_owned)
            .collect();
        let quantity = get(quantity_col)
            .map(|quantity| quantity.parse::<usize>().map_err(|_| format!("BOM CSV record {row_number}: invalid quantity {quantity:?}")))
            .transpose()?
            .unwrap_or(designators.len());
        if quantity == 0 || quantity < designators.len() {
            return Err(format!("BOM CSV record {row_number}: quantity {quantity} does not cover {} designators", designators.len()));
        }
        let currency = get(currency_col).or_else(|| price_col.filter(|&index| headers[index] == "unitpriceusd").map(|_| "USD"));
        let mut part = Part {
            description: get(name_col).map(str::to_owned),
            manufacturer: get(maker_col).map(str::to_owned),
            mpn: get(mpn_col).map(str::to_owned),
            footprint: get(footprint_col).map(str::to_owned),
            anonymous_quantity: quantity - designators.len(),
            designators: designators.into_iter().collect(),
            price: get(price_col).and_then(|amount| observed_price(amount, currency, None)),
            ..Part::default()
        };
        for (vendor, column) in supplier_cols {
            if let Some(sku) = get(column) {
                part.add_supplier(vendor, sku);
            }
        }
        parts.push(part);
    }
    Ok(parts)
}

fn csv_records(content: &str) -> Result<Vec<Vec<String>>, String> {
    #[derive(PartialEq)]
    enum State {
        Cell,
        Quoted,
        AfterQuote,
    }
    let mut state = State::Cell;
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, &state) {
            ('"', State::Cell) if cell.is_empty() => state = State::Quoted,
            ('"', State::Quoted) if chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            ('"', State::Quoted) => state = State::AfterQuote,
            (_, State::Quoted) => cell.push(ch),
            (',', _) => {
                row.push(std::mem::take(&mut cell));
                state = State::Cell;
            }
            ('\r' | '\n', _) => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cell));
                records.push(std::mem::take(&mut row));
                state = State::Cell;
            }
            (' ' | '\t', State::AfterQuote) => {}
            ('"', _) | (_, State::AfterQuote) => return Err(format!("invalid quoting in BOM CSV record {}", records.len() + 1)),
            (ch, State::Cell) => cell.push(ch),
        }
    }
    if state == State::Quoted {
        return Err("unterminated quoted field in BOM CSV".to_owned());
    }
    if state == State::AfterQuote || !row.is_empty() || !cell.is_empty() {
        row.push(cell);
        records.push(row);
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcb::{Format, group_parts};
    use std::path::Path;

    #[test]
    fn exported_bom_supports_rfc_4180_quoting_and_grouped_designators() {
        let parts = parse_bom_csv(concat!(
            "\u{feff}Comment,Designator,Footprint,LCSC Part #,Quantity\r\n",
            "\"Resistor, \"\"10k\"\"\",\"R1, R2\",0603,C25804,2\r\n",
            "\"Resistor, \"\"10k\"\"\",R3,0603,C25804,1\r\n",
            "\"Tactile\r\nswitch\",,SW4,,4\r\n",
        ))
        .unwrap();
        let items = group_parts(parts, Path::new("controller-bom.csv"), Format::BomCsv);
        let resistor = items.iter().find(|item| item.vendor == "LCSC").unwrap();
        assert_eq!(resistor.name, "Resistor, \"10k\"");
        assert_eq!(resistor.quantity, 3);
        assert_eq!(resistor.designators, ["R1", "R2", "R3"]);
        let switch = items.iter().find(|item| item.vendor == "Unmatched Vendor").unwrap();
        assert_eq!(switch.name, "Tactile\r\nswitch");
        assert_eq!(switch.quantity, 4);
        assert!(switch.designators.is_empty());
        assert!(parse_bom_csv("Comment,Designator\n\"unclosed,R1").is_err());
    }
}
