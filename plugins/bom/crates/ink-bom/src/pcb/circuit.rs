//! Circuit JSON (tscircuit's built board): `pcb_board` records, and `source_component` records
//! joined with their `pcb_component` and `cad_component` records.

use super::{Board, Part, named_values, nonempty, observed_price};
use crate::types::ObservedPrice;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn json_text(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => nonempty(value).map(str::to_owned),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn field(record: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| json_text(&record[*key]))
}

fn json_price(record: &Value) -> Option<ObservedPrice> {
    let currency = field(record, &["currency", "price_currency", "priceCurrency"]);
    let observed_at = field(record, &["observed_at", "observedAt"]);
    if let Some(amount) = field(record, &["unit_price_usd", "unitPriceUsd"]) {
        return observed_price(&amount, Some("USD"), observed_at);
    }
    if let Some(amount) = field(record, &["unit_price", "unitPrice", "price"]) {
        return observed_price(&amount, currency.as_deref(), observed_at);
    }
    for key in ["unit_price", "unitPrice", "price"] {
        let price = &record[key];
        if let Some(amount) = field(price, &["unit_price", "unitPrice", "amount", "value"]) {
            let currency = field(price, &["currency"]).or(currency);
            let observed_at = field(price, &["observed_at", "observedAt"]).or(observed_at);
            return observed_price(&amount, currency.as_deref(), observed_at);
        }
    }
    None
}

pub(super) fn parse_circuit_json(content: &str) -> Result<(Vec<Board>, Vec<Part>), String> {
    let document: Value = serde_json::from_str(content).map_err(|err| err.to_string())?;
    let elements =
        document.as_array().or_else(|| document["circuit_json"].as_array()).or_else(|| document["elements"].as_array()).ok_or("expected a Circuit JSON element array")?;
    let by_type = |kind: &'static str| elements.iter().filter(move |element| element["type"].as_str() == Some(kind));
    let boards = by_type("pcb_board")
        .map(|board| {
            let mut result = Board::new(
                field(board, &["name"]),
                field(board, &["width"]).as_deref(),
                field(board, &["height"]).as_deref(),
                field(board, &["thickness"]).as_deref(),
                field(board, &["num_layers", "numLayers", "layers"]).as_deref(),
            )?;
            result.min_trace_mm = board["min_trace_mm"].as_f64().or_else(|| board["min_trace_width"].as_f64());
            result.min_space_mm = board["min_space_mm"].as_f64().or_else(|| board["min_trace_to_trace_edge_clearance"].as_f64());
            result.min_drill_mm = board["min_drill_mm"].as_f64().or_else(|| board["min_via_hole_diameter"].as_f64());
            result.copper_oz = board["copper_weight_oz"].as_f64().or_else(|| board["copper_oz"].as_f64());
            result.inner_copper_oz = board["inner_copper_weight_oz"].as_f64();
            Ok::<_, String>(result)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let sources: BTreeMap<_, _> = by_type("source_component").filter_map(|source| Some((source["source_component_id"].as_str()?, source))).collect();
    let cad: BTreeMap<_, _> = by_type("cad_component").filter_map(|part| Some((part["pcb_component_id"].as_str()?, part))).collect();
    let mut used_sources = BTreeSet::new();
    let mut parts = Vec::new();
    for pcb in by_type("pcb_component") {
        let source = pcb["source_component_id"].as_str().and_then(|id| {
            used_sources.insert(id);
            sources.get(id).copied()
        });
        if source.is_some_and(do_not_place) || do_not_place(pcb) {
            continue;
        }
        let model = pcb["pcb_component_id"].as_str().and_then(|id| cad.get(id).copied());
        parts.push(circuit_part(source.unwrap_or(&Value::Null), pcb, model.unwrap_or(&Value::Null)));
    }
    for source in by_type("source_component") {
        if source["source_component_id"].as_str().is_some_and(|id| used_sources.contains(id)) || do_not_place(source) {
            continue;
        }
        parts.push(circuit_part(source, &Value::Null, &Value::Null));
    }
    Ok((boards, parts))
}

fn do_not_place(record: &Value) -> bool {
    record["do_not_place"].as_bool() == Some(true) || record["do_not_populate"].as_bool() == Some(true)
}

fn circuit_part(source: &Value, pcb: &Value, cad: &Value) -> Part {
    let read = |keys: &[&str]| field(source, keys).or_else(|| field(pcb, keys));
    let kind = read(&["ftype", "component_type"]).map(|kind| kind.trim_start_matches("simple_").replace('_', " ")).unwrap_or_default();
    let description = read(&["resistance"])
        .map(|v| format_si_value(&v, SiQuantity::Resistance))
        .or_else(|| read(&["capacitance"]).map(|v| format_si_value(&v, SiQuantity::Capacitance)))
        .or_else(|| read(&["inductance"]).map(|v| format_si_value(&v, SiQuantity::Inductance)))
        .or_else(|| read(&["display_value", "displayValue", "value"]))
        .or_else(|| {
            named_values([
                read(&["color"]),
                read(&["channel_type", "channelType"]).map(|channel| format!("{channel}-channel")),
                read(&["mosfet_mode", "mosfetMode"]),
                read(&["transistor_type", "transistorType"]),
                read(&["pin_count", "pinCount"]).map(|count| format!("{count}-pin")),
                read(&["pitch"]),
            ])
        });
    let name = read(&["name", "designator"]).or_else(|| field(pcb, &["pcb_component_id"]));
    let mut part = Part {
        kind,
        description,
        manufacturer: read(&["manufacturer", "manufacturer_name"]),
        mpn: read(&["manufacturer_part_number", "manufacturerPartNumber", "mpn"]),
        footprint: read(&["footprint", "footprinter_string", "footprint_string", "package"]).or_else(|| field(cad, &["footprinter_string"])),
        anonymous_quantity: usize::from(name.is_none()),
        designators: name.into_iter().collect(),
        price: json_price(source).or_else(|| json_price(pcb)),
        ..Part::default()
    };
    for record in [source, pcb] {
        for key in ["supplier_part_numbers", "supplierPartNumbers"] {
            if let Some(suppliers) = record[key].as_object() {
                for (vendor, skus) in suppliers {
                    if let Some(skus) = skus.as_array() {
                        for sku in skus.iter().filter_map(json_text) {
                            part.add_supplier(vendor, &sku);
                        }
                    } else if let Some(sku) = json_text(skus) {
                        part.add_supplier(vendor, &sku);
                    }
                }
            }
        }
    }
    part
}

#[derive(Clone, Copy)]
enum SiQuantity {
    Resistance,
    Capacitance,
    Inductance,
}

fn format_si_value(raw: &str, quantity: SiQuantity) -> String {
    let trimmed = raw.trim();
    let Ok(value) = trimmed.parse::<f64>() else {
        return trimmed.to_string();
    };
    if !value.is_finite() || value <= 0.0 {
        return trimmed.to_string();
    }
    let (scaled, unit) = match quantity {
        SiQuantity::Resistance => {
            if value >= 1e6 {
                (value / 1e6, "MΩ")
            } else if value >= 1e3 {
                (value / 1e3, "kΩ")
            } else {
                (value, "Ω")
            }
        }
        SiQuantity::Capacitance => {
            if value >= 1e-3 {
                (value * 1e3, "mF")
            } else if value >= 1e-6 {
                (value * 1e6, "µF")
            } else if value >= 1e-9 {
                (value * 1e9, "nF")
            } else {
                (value * 1e12, "pF")
            }
        }
        SiQuantity::Inductance => {
            if value >= 1.0 {
                (value, "H")
            } else if value >= 1e-3 {
                (value * 1e3, "mH")
            } else if value >= 1e-6 {
                (value * 1e6, "µH")
            } else {
                (value * 1e9, "nH")
            }
        }
    };
    let formatted = format!("{scaled:.3}");
    let clean = formatted.trim_end_matches('0').trim_end_matches('.');
    format!("{clean}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcb::{Format, group_parts};
    use crate::types::BuyCategory;
    use std::path::Path;

    #[test]
    fn circuit_json_joins_source_pcb_and_cad_records() {
        let (boards, parts) = parse_circuit_json(
            r#"[
                {"type":"pcb_board","width":20,"height":14,"thickness":0.8,"num_layers":4},
                {"type":"source_component","source_component_id":"s1","name":"R1","ftype":"simple_resistor","resistance":"10k","manufacturer_part_number":"RC0603FR-0710KL","supplier_part_numbers":{"jlcpcb":["C25804"],"digikey":["311-10.0KHRCT-ND"]},"unit_price":{"amount":0.02,"currency":"USD"}},
                {"type":"source_component","source_component_id":"s2","name":"R2","ftype":"simple_resistor","resistance":"10k","supplier_part_numbers":{"lcsc":["C25804"]}},
                {"type":"pcb_component","source_component_id":"s1","pcb_component_id":"p1"},
                {"type":"pcb_component","source_component_id":"s2","pcb_component_id":"p2","footprint":"0603"},
                {"type":"cad_component","pcb_component_id":"p1","footprinter_string":"0603"},
                {"type":"source_component","name":"Q_HA","ftype":"simple_mosfet","manufacturer_part_number":"AO3401A"},
                {"type":"source_component","name":"NO_POP","do_not_place":true}
            ]"#,
        )
        .unwrap();
        assert_eq!((boards[0].width, boards[0].height, boards[0].thickness, boards[0].layers), (20.0, 14.0, 0.8, 4));

        let items = group_parts(parts, Path::new("controller.circuit.json"), Format::CircuitJson);
        assert_eq!(items.len(), 2);
        let resistor = items.iter().find(|item| item.sku.as_deref() == Some("C25804")).unwrap();
        assert_eq!(resistor.category, BuyCategory::Electronics);
        assert_eq!(resistor.name, "10k resistor");
        assert_eq!(resistor.designators, ["R1", "R2"]);
        assert_eq!(resistor.quantity, 2);
        assert_eq!(resistor.vendor, "LCSC");
        assert_eq!(resistor.footprint.as_deref(), Some("0603"));
        assert_eq!(resistor.mpn.as_deref(), Some("RC0603FR-0710KL"));
        assert_eq!(resistor.alternate_suppliers[0].vendor, "DigiKey");
        assert_eq!(resistor.purchase_url.as_deref(), Some("https://www.lcsc.com/product-detail/C25804.html"));
        assert_eq!(resistor.order_cost, Some(0.04));

        let mosfet = items.iter().find(|item| item.designators == ["Q_HA"]).unwrap();
        assert_eq!(mosfet.vendor, "Unmatched Vendor");
        assert!(!mosfet.has_vendor);
        assert_eq!(mosfet.sku, None);
        assert_eq!(mosfet.price, None);
        assert!(mosfet.lookup_url.as_deref().unwrap().ends_with("AO3401A"));
    }
}
