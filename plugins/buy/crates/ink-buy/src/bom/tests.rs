use std::path::{Path, PathBuf};

use super::export::{check_step_receipt, parse_step_inspect_size, slice_args, step_export_args};
use super::invoke::unified_bom_command;
use super::*;

#[test]
fn bom_schema_requires_a_supported_numeric_version() {
    use serde_json::json;

    let mut report = json!({"assembly_name": "drive", "buy_by_vendor": [], "future_field": true});
    let reject = |value: &serde_json::Value| {
        let error = parse_bom_json(&value.to_string()).unwrap_err();
        assert!(error.contains("schema_version"), "{value}: {error}");
        assert!(serde_json::from_value::<BomReport>(value.clone()).is_err(), "{value}");
    };
    reject(&report);
    for version in [json!(null), json!(1), json!(true), json!([]), json!({})] {
        report["schema_version"] = version;
        reject(&report);
    }
    for version in ["", "1", "1.0", "1.0.", "1..2", "1.x.2", "1.0.0.0", "1.0.0 ", "1.+2.3", "01.0.0", "1.02.3", "0.9.1", "2.0.0", "10.0.0"] {
        report["schema_version"] = json!(version);
        reject(&report);
    }
    for version in ["1.0.0", "1.23.456"] {
        report["schema_version"] = json!(version);
        assert_eq!(parse_bom_json(&report.to_string()).unwrap().schema_version, version);
    }
    assert_eq!(parse_bom_json(r#"{"passed":false,"error":"unknown assembly"}"#).unwrap_err(), "unknown assembly");
}

/// A thin or older `bom.json` still reads, and a mirrored made part keeps its marking: buy reads
/// `ink bom`'s own types, which default what a short file leaves out.
#[test]
fn thin_older_bom_reads_with_defaults_and_keeps_the_mirror_image() {
    let report = parse_bom_json(
        r#"{"schema_version": "1.2.0", "assembly_name": "handed",
            "buy_by_vendor": [{"vendor": "McMaster-Carr", "items": [{"name": "M3 SHCS", "vendor": "McMaster-Carr", "quantity": 4,
                "on_bench": {"bench_id": "shop", "bench_name": "M3 bin", "match_reason": "sku"}}]}],
            "cnc_laser": [{"id": "custom:bracket", "name": "bracket", "quantity": 2},
                          {"id": "mirror:bracket", "name": "bracket (mirror image)", "quantity": 1, "mirror_image_of": "custom:bracket"}],
            "unclassified": [{"name": "shim", "quantity": 1, "fixes": [{"route": "make"}]}]}"#,
    )
    .unwrap();
    let item = &report.buy_by_vendor[0].items[0];
    assert_eq!((item.category, item.source.as_str(), item.on_bench.as_ref().map(|b| b.match_kind.as_str())), (BuyCategory::Mechanical, "", Some("sku")));
    let marks: Vec<(&str, FabProcess, Option<&str>)> = report.cnc_laser.iter().map(|m| (m.id.as_str(), m.process, m.mirror_image_of.as_deref())).collect();
    assert_eq!(marks, [("custom:bracket", FabProcess::CncMill, None), ("mirror:bracket", FabProcess::CncMill, Some("custom:bracket"))]);
    assert_eq!(report.unclassified[0].fixes, [UnclassifiedFix { route: "make".to_owned(), ..Default::default() }]);
}

/// What buy never read before it shared bom's types (the summary, a part's mass estimate) still
/// loads where a file holds only part of it: a short summary defaults, a short estimate is none.
#[test]
fn a_partial_summary_or_mass_estimate_still_loads() {
    let report = parse_bom_json(
        r#"{"schema_version": "1.0.0", "assembly_name": "a", "buy_by_vendor": [], "summary": {"vendor_count": 2},
            "cnc_laser": [{"name": "plate", "quantity": 1, "mass_estimate": {"sampled": true}},
                          {"name": "bar", "quantity": 1, "mass_estimate": {"total_range_g": [1.5, 2.5], "volume_accuracy_target": 0.01, "sampled": true, "unsettled": false}},
                          {"name": "knob", "quantity": 1, "mass_estimate": null}]}"#,
    )
    .unwrap();
    assert_eq!((report.summary.vendor_count, report.summary.cots_line_items, report.summary.total_machined_mass_g), (2, 0, None));
    let ranges: Vec<Option<[f64; 2]>> = report.cnc_laser.iter().map(|m| m.mass_estimate.map(|e| e.total_range_g)).collect();
    assert_eq!(ranges, [None, Some([1.5, 2.5]), None]);
    assert!(parse_bom_json(r#"{"schema_version": "1.0.0", "assembly_name": "a", "buy_by_vendor": [], "summary": {}}"#).is_ok());
}

#[test]
fn unified_runtime_runs_its_own_bom_not_an_installed_one() {
    let inspect = |b: &str| Some((PathBuf::from(b), vec!["bom".to_owned(), "inspect".to_owned()]));
    assert_eq!(unified_bom_command(Some("1"), Some("/opt/ink/bin/ink")), inspect("/opt/ink/bin/ink"));
    assert_eq!(unified_bom_command(None, Some("/opt/ink/bin/ink")), None);
    assert_eq!(unified_bom_command(Some("0"), Some("/opt/ink/bin/ink")), None);
    assert_eq!(unified_bom_command(Some("1"), Some("  ")), None);
    assert_eq!(unified_bom_command(Some("1"), None), None);
}

#[test]
fn step_inspect_bounds_and_flat_sheet_thickness() {
    // `ink step inspect` on a 0.250" actuator baseplate (exact B-rep, not voxel bounds).
    let raw = r#"{"ok": true, "bounds": {"min_mm": [-52.0, -28.0, 0.0], "max_mm": [178.0, 28.0, 6.3500000000000005], "size_mm": [230.0, 56.0, 6.3500000000000005]}}"#;
    let size = parse_step_inspect_size(raw).unwrap();
    assert_eq!(size, [230.0, 56.0, 6.3500000000000005]);
    assert!((flat_sheet_thickness_mm(size).unwrap() - 6.35).abs() < 1e-9);
    assert!(parse_step_inspect_size(r#"{"ok": false}"#).is_err());
    assert!(parse_step_inspect_size(r#"{"bounds": {"size_mm": [1.0, 2.0]}}"#).is_err());
    assert!(parse_step_inspect_size("error: no such file").is_err());
    // Thin axis anywhere; thick blocks, bars, and degenerate envelopes are not sheets.
    assert_eq!(flat_sheet_thickness_mm([2.0, 300.0, 150.0]), Some(2.0));
    assert_eq!(flat_sheet_thickness_mm([210.0, 90.0, 22.0]), None);
    assert_eq!(flat_sheet_thickness_mm([6.0, 12.0, 300.0]), None);
    assert_eq!(flat_sheet_thickness_mm([0.0, 100.0, 50.0]), None);
}

#[test]
fn quote_sheet_thickness_prefers_the_declared_gauge_then_a_flat_thin_axis() {
    let part = |process, envelope_mm, sheet_thickness_mm| MachinedPart { process, envelope_mm, sheet_thickness_mm, quantity: 1, ..Default::default() };
    assert_eq!(part(FabProcess::LaserCut, [230.0, 56.0, 6.35], None).quote_sheet_thickness_mm(), Some(6.35));
    assert_eq!(part(FabProcess::SheetMetal, [234.966, 172.538, 73.801], Some(2.0)).quote_sheet_thickness_mm(), Some(2.0));
    assert_eq!(part(FabProcess::SheetMetal, [234.966, 172.538, 73.801], None).quote_sheet_thickness_mm(), None, "a formed box's thin axis is not its gauge");
    assert_eq!(part(FabProcess::CncMill, [210.0, 90.0, 22.0], None).quote_sheet_thickness_mm(), None);
}

#[test]
fn slice_args_name_the_body_and_its_thin_axis() {
    let args = |t, a| slice_args(Path::new("box.ink"), t, a, Path::new("/tmp/lid.dxf")).into_iter().map(|s| s.into_string().unwrap()).collect::<Vec<_>>();
    assert_eq!(args(Some("lid"), Some("y")), vec!["box.ink", "--target", "lid", "--axis", "y", "--cut-only", "--out", "/tmp/lid.dxf"]);
    assert_eq!(args(None, None), vec!["box.ink", "--cut-only", "--out", "/tmp/lid.dxf"]);
    assert_eq!(thin_axis_for_envelope([200.0, 2.032, 150.0]), Some("y"));
    assert_eq!(thin_axis_for_envelope([3.0, 100.0, 50.0]), Some("x"));
    assert_eq!(thin_axis_for_envelope([0.0, 100.0, 5.0]), Some("z"));
    assert_eq!(thin_axis_for_envelope([0.0, f64::NAN, -1.0]), None);
}

#[test]
fn step_export_args_name_file_out_and_optional_target() {
    let args = |t| step_export_args(Path::new("plate.ink"), t, Path::new("/tmp/plate.step")).into_iter().map(|s| s.into_string().unwrap()).collect::<Vec<_>>();
    assert_eq!(args(None), vec!["export", "plate.ink", "/tmp/plate.step"]);
    assert_eq!(args(Some("plate")), vec!["export", "plate.ink", "/tmp/plate.step", "--target", "plate"]);
}

#[test]
fn machined_part_flatness_body_and_declared_thickness() {
    let part = |process, stock_form: &str, envelope_mm, material: &str| MachinedPart {
        id: "custom:lid".to_owned(),
        name: "Lid".to_owned(),
        process,
        quantity: 1,
        material: material.to_owned(),
        envelope_mm,
        stock_form: stock_form.to_owned(),
        ..Default::default()
    };
    let lid = part(FabProcess::SheetMetal, "flat sheet", [200.0, 2.032, 150.0], "aluminum-5052-h32-sheet");
    assert_eq!(lid.body_target_name(), Some("lid"));
    assert!(lid.is_flat_sheet_part());
    assert_eq!(MachinedPart { id: "custom:".to_owned(), ..lid.clone() }.body_target_name(), None);
    assert_eq!(MachinedPart { id: "lid".to_owned(), ..lid.clone() }.body_target_name(), None);
    // Formed, chunky, CNC, or degenerate parts are not flat cut profiles.
    assert!(!part(FabProcess::SheetMetal, "Formed sheet (2 bends)", [200.0, 2.0, 150.0], "steel").is_flat_sheet_part());
    assert!(!part(FabProcess::SheetMetal, "plate", [60.0, 40.0, 30.0], "steel").is_flat_sheet_part());
    assert!(!part(FabProcess::SheetMetal, "plate", [20.0, 20.0, 14.0], "steel").is_flat_sheet_part());
    assert!(!part(FabProcess::CncMill, "bar", [200.0, 2.0, 150.0], "6061").is_flat_sheet_part());
    assert!(!part(FabProcess::LaserCut, "sheet", [0.0, 2.0, 150.0], "6061").is_flat_sheet_part());
    // Laser-cut stock is a cut profile even when thick for its width.
    assert!(part(FabProcess::LaserCut, "plate", [30.0, 25.0, 15.0], "6061").is_flat_sheet_part());
    // Thickness: only a declared stock size, else the measured envelope decides.
    assert_eq!(lid.declared_sheet_thickness_mm(), None);
    let declared = MachinedPart { stock_form: "declared stock 0.080 in sheet".to_owned(), raw_stock_mm: [203.2, 2.032, 152.4], ..lid };
    assert_eq!(declared.declared_sheet_thickness_mm(), Some(2.032));
}

/// Only a STEP whose receipt says `verified` and names its exact bytes passes.
#[test]
fn step_receipt_must_verify_and_name_the_exact_bytes() {
    let dir = std::env::temp_dir().join(format!("ink-buy-step-receipt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let step = dir.join("bracket.step");
    std::fs::write(&step, "ISO-10303-21;\n").unwrap();
    let receipt = dir.join("bracket.step-receipt.json");
    let sha = "ca353891d7b8f15412c7c2ac97ae612831b2a4e7890850791373c8ea001e07ed";
    let check = |body: Option<String>| {
        match body {
            Some(b) => std::fs::write(&receipt, b).unwrap(),
            None => {
                let _ = std::fs::remove_file(&receipt);
            }
        }
        check_step_receipt(&step)
    };
    assert_eq!(check(Some(format!(r#"{{"verified":true,"status":"exported","step_sha256":"{sha}"}}"#))), Ok(()));
    assert!(check(None).unwrap_err().contains("no receipt"));
    assert!(check(Some(format!(r#"{{"verified":false,"status":"exported_unverified","step_sha256":"{sha}"}}"#))).unwrap_err().contains("exported_unverified"));
    assert!(check(Some(r#"{"verified":true,"step_sha256":"00"}"#.to_owned())).unwrap_err().contains("does not match"));
    assert!(check(Some(r#"{"verified":true}"#.to_owned())).unwrap_err().contains("names no step_sha256"));
    assert!(check(Some("{}".to_owned())).unwrap_err().contains("did not verify"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_invalid_quantity_cannot_become_a_one_piece_order() {
    use serde_json::json;
    let part = json!({"name":"pin", "vendor":"shop", "quantity":0});
    let mut bom = json!({"schema_version":"1.0.0", "assembly_name":"jig", "buy_by_vendor":[{"vendor":"shop", "items":[part]}]});
    for quantity in [json!(0.5), json!(0)] {
        bom["buy_by_vendor"][0]["items"][0]["quantity"] = quantity;
        assert!(parse_bom_json(&bom.to_string()).is_err());
    }
    bom["buy_by_vendor"][0]["items"][0] = json!({"name":"pin","vendor":"shop","quantity":2,"on_bench":{"bench_id":"a","bench_name":"bin","remaining":part}});
    assert!(parse_bom_json(&bom.to_string()).is_err());
    bom["buy_by_vendor"][0]["items"][0] = json!({"name":"pin","vendor":"shop","quantity":100,"pack_qty":25,"packs_to_order":0});
    assert!(parse_bom_json(&bom.to_string()).is_err());
    bom["buy_by_vendor"] = json!([]);
    bom["batch_units"] = json!(0);
    assert!(parse_bom_json(&bom.to_string()).is_err());
    bom["batch_units"] = json!(1);
    bom["harness_cut_list"] =
        json!([{"name":"loom","kind":"wire_bundle","quantity":0,"conductor_count":2,"min_cut_length_mm":10.0,"max_cut_length_mm":10.0,"total_conductor_length_mm":20.0}]);
    assert!(parse_bom_json(&bom.to_string()).is_err());
    bom["harness_cut_list"] = json!([]);
    bom["cnc_laser"] = json!([part]);
    assert!(parse_bom_json(&bom.to_string()).is_err());
}
