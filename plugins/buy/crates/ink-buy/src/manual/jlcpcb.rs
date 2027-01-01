//! Local checks for standard rigid FR-4 and the files produced by ink pcb export.
use crate::adapter::{AdapterContext, OrderFormat, QuoteRequest, QuoteResponse, VendorAuth, VendorCapabilities, VendorCategory, VendorDescriptor};
use crate::bom::PcbFabItem;
use crate::schema::{BundleFile, HandoffAction, PreflightReport, PriceFreshness, PricingInfo, ProcurementHandoff, ProcurementItem, Rung, SafetyInvariant};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

pub struct Jlcpcb;
const URL: &str = "https://cart.jlcpcb.com/quote";
const RULES: &str = "https://jlcpcb.com/capabilities/pcb-capabilities";
const BOM: &[&str] = &["Comment", "Designator", "Footprint", "LCSC Part #"];
const CPL: &[&str] = &["Designator", "Mid X", "Mid Y", "Layer", "Rotation"];

fn check_board(b: &PcbFabItem, warnings: &mut Vec<String>, errors: &mut Vec<String>) {
    if b.quantity == 0 {
        errors.push("Board quantity must be positive.".into());
    }
    if b.provisional {
        errors.push("Build the provisional PCB before ordering.".into());
    }
    if b.layers != 1 && (!(2..=32).contains(&b.layers) || !b.layers.is_multiple_of(2)) {
        errors.push("Standard FR-4 requires one layer or an even layer count through 32.".into());
    }
    if ![0.4, 0.6, 0.8, 1.0, 1.2, 1.6, 2.0].contains(&b.thickness_mm) {
        errors.push("Choose a standard FR-4 thickness of 0.4, 0.6, 0.8, 1, 1.2, 1.6 or 2 mm.".into());
    }
    let (long, short) = match b.layers {
        _ if b.thickness_mm < 0.8 => (599., 497.),
        1 => (606., 510.),
        2 => (670., 600.),
        4 => (663., 593.),
        _ => (656., 586.),
    };
    if !(3.0..=long).contains(&b.width_mm.max(b.height_mm)) || !(3.0..=short).contains(&b.width_mm.min(b.height_mm)) {
        errors.push(format!("Outside the standard FR-4 size range of 3 × 3 to {long} × {short} mm."));
    }
    if b.thickness_mm < 0.6 {
        warnings.push("Request manual size review for boards thinner than 0.6 mm.".into());
    }
    let multi = b.layers > 2;
    let heavy_2oz = b.copper_oz == Some(2.) || (multi && b.inner_copper_oz == Some(2.));
    let track = match (heavy_2oz, multi) {
        (true, true) => 0.15,
        (true, false) => 0.16,
        (false, true) => 0.09,
        (false, false) => 0.10,
    };
    match b.copper_oz {
        None if heavy_2oz => warnings.push("Outer copper weight not declared; trace and space screened against 2 oz limits. Confirm copper weight and stackup.".into()),
        None => warnings.push("Trace and space screened against 1 oz limits. Confirm copper weight and stackup.".into()),
        Some(1.0 | 2.0) => (),
        Some(oz) => {
            errors.push(format!("Declared {oz} oz copper is outside standard FR-4 (1 or 2 oz outer): trace and space were not screened for it. Quote it as a heavy-copper board."))
        }
    }
    for (name, measured, limit) in [("trace", b.min_trace_mm, track), ("space", b.min_space_mm, track), ("drill", b.min_drill_mm, if b.layers == 1 { 0.3 } else { 0.15 })] {
        match measured {
            Some(v) if v < limit => errors.push(format!("Minimum {name} {v} mm is below the standard {limit} mm limit.")),
            None => warnings.push(format!("Minimum {name} not reported. Verify against {limit} mm in vendor DFM.")),
            _ => (),
        }
    }
}

fn normalize(data: &[u8], columns: &[&str], placement: bool) -> Result<(String, BTreeSet<String>), String> {
    let mut input = csv::ReaderBuilder::new().trim(csv::Trim::All).from_reader(data);
    let headers = input.headers().map_err(|e| e.to_string())?;
    let positions = columns
        .iter()
        .map(|&name| headers.iter().position(|h| h.eq_ignore_ascii_case(name) || (name == "LCSC Part #" && h == "JLCPCB Part #")).ok_or_else(|| format!("Missing {name} column.")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut output = csv::Writer::from_writer(Vec::new());
    output.write_record(columns).map_err(|e| e.to_string())?;
    let mut refs = BTreeSet::new();
    for row in input.records() {
        let row = row.map_err(|e| e.to_string())?;
        let mut fields: Vec<_> = positions.iter().map(|&i| &row[i]).collect();
        let designator = fields[usize::from(!placement)];
        if fields.iter().any(|s| s.is_empty()) {
            return Err(format!("Incomplete assembly row for {designator}."));
        }
        if placement {
            let number = |s: &str| s.parse::<f64>().is_ok_and(f64::is_finite);
            if ![fields[1], fields[2]].iter().all(|s| number(s.strip_suffix("mm").unwrap_or(s).trim())) || !number(fields[4]) || designator.contains(',') {
                return Err(format!("Invalid placement for {designator}."));
            }
            fields[3] = match fields[3].to_ascii_lowercase().as_str() {
                "top" => "Top",
                "bottom" => "Bottom",
                _ => return Err(format!("Invalid layer for {designator}.")),
            };
        } else if !super::lcsc::valid(fields[3]) {
            return Err(format!("Invalid LCSC code for {designator}."));
        }
        for reference in designator.split(',').map(str::trim) {
            if reference.is_empty() || !refs.insert(reference.to_ascii_uppercase()) {
                return Err(format!("Empty or duplicate designator in {designator}."));
            }
        }
        if placement {
            let safe_designator = crate::bom::sanitize_csv_cell(fields[0]);
            output.write_record([safe_designator.as_ref(), fields[1], fields[2], fields[3], fields[4]]).map_err(|e| e.to_string())?;
        } else {
            let sanitized: Vec<_> = fields.iter().map(|f| crate::bom::sanitize_csv_cell(f)).collect();
            output.write_record(sanitized.iter().map(|s| s.as_ref())).map_err(|e| e.to_string())?;
        }
    }
    let csv = String::from_utf8(output.into_inner().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok((csv, refs))
}

// Read the CSV pair from the same export as the artwork, even if stale sidecars exist.
fn assembly(zip: &mut zip::ZipArchive<File>, count: usize) -> Result<[String; 2], String> {
    let mut read = |name: &str| -> Result<Vec<u8>, String> {
        let entry = zip.by_name(name).map_err(|e| format!("{name}: {e}"))?;
        let mut data = Vec::new();
        const LIMIT: u64 = 16 * 1024 * 1024;
        entry.take(LIMIT + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
        if data.len() as u64 > LIMIT {
            return Err(format!("{name} exceeds 16 MiB."));
        }
        Ok(data)
    };
    let (bom, parts) = normalize(&read("bom.csv")?, BOM, false)?;
    let (cpl, placements) = normalize(&read("pick_and_place.csv")?, CPL, true)?;
    if parts != placements || parts.len() != count {
        return Err(format!("Expected {count} components per board. Check BOM and CPL designators against the circuit."));
    }
    Ok([bom, cpl])
}

impl OrderFormat for Jlcpcb {
    fn descriptor(&self) -> VendorDescriptor {
        VendorDescriptor {
            categories: &[VendorCategory::PcbFab],
            canonical_vendors: &["JLCPCB"],
            capabilities: VendorCapabilities { dfm_preflight: true, ..Default::default() },
            endpoint: Some(URL),
            docs_url: Some(RULES),
            ..VendorDescriptor::new("jlcpcb", "JLCPCB", Rung::Rung2, "Rigid FR-4 preflight and optional assembly upload.", VendorAuth::keyless("Local checks. Quote on JLCPCB."))
        }
    }
    fn quote(&self, req: &QuoteRequest<'_>, _: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        let QuoteRequest::Pcb(b) = req else { return Err(req.unsupported(self.id())) };
        let mut warnings = vec![];
        let mut errors = vec![];
        let source = Path::new(&b.source_file);
        let stem = source
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| [".circuit.json", ".json", ".board.tsx", ".circuit.tsx", ".tsx"].iter().find_map(|suffix| s.strip_suffix(suffix)));
        let path = source.with_file_name(format!("{}-gerbers.zip", stem.unwrap_or("board")));
        let mut files = vec![];
        let archive = stem.and_then(|_| File::open(&path).ok()).and_then(|f| zip::ZipArchive::new(f).ok());
        // Artwork is packaged only when its export's manifest ties it to this very board.
        let manifest = archive.as_ref().zip(stem).map(|(_, stem)| super::fab_manifest::verify(source, stem, &path));
        let manifest = match manifest {
            Some(Ok(m)) if !m.checks_passed => {
                let erc = if m.erc_errors.is_empty() { String::new() } else { format!(" ERC: {}", m.erc_errors.join(" ")) };
                errors.push(format!(
                    "The PCB was exported with --allow-failing although it fails its checks.{erc} Fix the board, then re-export: (cd {} && {}).",
                    source.parent().map_or_else(|| ".".into(), |p| p.display().to_string()),
                    m.reexport
                ));
                None
            }
            Some(Ok(m)) => {
                let mut mismatch = |which: &str, bom: f64, export: String| {
                    errors.push(format!("{which} mismatch: BOM says {bom} oz, export says {export}. Rebuild the BOM and re-export the board."))
                };
                let outer = b.copper_oz.zip(m.copper_oz).filter(|(bom, export)| bom != export);
                if let Some((bom, export)) = outer {
                    mismatch("Copper weight", bom, format!("{export} oz"));
                }
                // An export that names a source but no weight rated the stackup's own foil, not the BOM's weight.
                let inner = b.inner_copper_oz.filter(|&bom| b.layers > 2 && m.inner_copper_oz.map_or(m.inner_copper_source.is_some(), |export| export != bom));
                if let Some(bom) = inner {
                    mismatch("Inner copper weight", bom, m.inner_copper_oz.map_or_else(|| "the foil in the board's stackup".into(), |export| format!("{export} oz")));
                }
                (outer.is_none() && inner.is_none()).then_some(m)
            }
            Some(Err(e)) => {
                errors.push(e);
                None
            }
            None => None,
        };
        let refused = archive.is_some() && manifest.is_none();
        // The fab makes the copper that was exported, not the rule it was routed to: an export's own
        // measurements take the place of the BOM's board rules. No gap within the search is at least that.
        let measured = manifest.as_ref().and_then(|m| m.measured);
        let mut board = PcbFabItem {
            copper_oz: manifest.as_ref().and_then(|m| m.copper_oz).or(b.copper_oz),
            inner_copper_oz: manifest.as_ref().and_then(|m| m.inner_copper_oz).or(b.inner_copper_oz).filter(|_| b.layers > 2),
            ..PcbFabItem::clone(b)
        };
        if let Some(at) = measured {
            board.min_trace_mm = at.min_trace_mm;
            board.min_space_mm = at.min_space_mm.or(Some(at.space_searched_mm).filter(|mm| *mm > 0.));
            board.min_drill_mm = at.min_drill_mm;
        } else if manifest.is_some() {
            warnings.push("Trace, space and drill were taken from the board's design rules, not its exported copper. Re-export the board to measure them.".into());
        }
        let b = &board;
        check_board(b, &mut warnings, &mut errors);
        if let Some(oz) = b.inner_copper_oz.filter(|oz| ![0.5, 1.0, 2.0].contains(oz)) {
            errors.push(format!("Inner copper of {oz} oz is outside standard FR-4 (0.5, 1 or 2 oz inner). Quote it as a custom stackup."));
        }
        if manifest.as_ref().is_some_and(|m| !m.currents_checked) {
            warnings.push("The export does not confirm trace current limits. Declare thermal.netCurrentsA and check routed copper before ordering.".into());
        }
        if manifest.as_ref().is_some_and(|m| m.assumed_copper) {
            warnings.push("ERC assumed 1 oz copper. Confirm copper weight and stackup before ordering.".into());
        }
        match manifest.as_ref().map(|m| m.open.as_deref()) {
            Some(None) => warnings.push("These files came from an earlier Ink that did not list what it left open. Export the board again to see it.".into()),
            Some(Some(open)) => warnings.extend(open.iter().map(|line| format!("Settle before ordering: {line}"))),
            None => {}
        }
        if let Some(m) = &manifest {
            warnings.extend(m.not_checked.iter().map(|line| format!("Outside the board checks: {line}")));
        }
        if let Some(mut zip) = archive.filter(|_| manifest.is_some()).filter(|z| {
            let has = |name: &str| z.index_for_name(name).is_some();
            has("F_Cu.gbr")
                && has("Edge_Cuts.gbr")
                && (b.layers < 2 || has("B_Cu.gbr"))
                && z.file_names().filter(|s| s.starts_with("In") && s.ends_with("_Cu.gbr")).count() == b.layers.saturating_sub(2) as usize
                && z.file_names().any(|n| n.ends_with(".drl"))
        }) {
            files.push(BundleFile { path: path.display().to_string(), format: "zip".into(), purpose: "Gerbers and drills".into(), exists: true, csv_content: None });
            if b.component_count > 0 {
                match assembly(&mut zip, b.component_count) {
                    Ok(data) => {
                        for (name, content) in ["BOM.csv", "CPL.csv"].into_iter().zip(data) {
                            files.push(BundleFile { path: name.into(), format: "csv".into(), purpose: "Optional SMT assembly".into(), exists: false, csv_content: Some(content) });
                        }
                    }
                    Err(e) => errors.push(format!("SMT assembly unavailable. {e}")),
                }
            }
        } else if refused {
            // Refused above: nothing from this archive is packaged.
        } else if stem.is_none() || !path.exists() {
            warnings.push(format!("Run ink pcb export beside the circuit to generate {} before requesting a quote.", path.display()));
        } else {
            errors.push(format!("Invalid or mismatched Gerber archive at {}. Run ink pcb export again.", path.display()));
        }
        // Inner foil is ordered apart from outer: say what the export's ERC rated inner layers on, or
        // before there is an export, what the BOM declares.
        let inner_step = match manifest.as_ref().filter(|_| b.layers > 2).map(|m| (m.inner_copper_oz, m.inner_copper_source.as_deref())) {
            Some((Some(oz), _)) => Some(format!("Select {oz} oz inner copper.")),
            Some((None, Some(_))) => Some("Keep inner copper at least the foil the board's stackup records: the export rated inner layers on it.".to_owned()),
            Some((None, None)) => {
                warnings.push("The export does not say what inner copper it rated. Re-export the board before ordering inner copper.".into());
                None
            }
            None => b.inner_copper_oz.filter(|_| !refused).map(|oz| format!("Select {oz} oz inner copper.")),
        };
        if files.len() == 3
            && let Some(m) = manifest.as_ref().filter(|m| !m.cpl_rotation_unverified.is_empty())
        {
            warnings.push(format!(
                "Pick-and-place rotation unverified for {}: the assembler's part data could not confirm it. Check each in JLCPCB's placement preview before ordering assembly.",
                m.cpl_rotation_unverified.join(", ")
            ));
        }
        let source = if measured.is_some() { "Measured from exported copper" } else { "Reported board rules" };
        let facts = [("trace", b.min_trace_mm), ("space", b.min_space_mm), ("drill", b.min_drill_mm)]
            .into_iter()
            .filter_map(|(name, value)| {
                let value = value?;
                let open = name == "space" && measured.is_some_and(|m| m.min_space_mm.is_none());
                Some(crate::schema::MeasuredFact {
                    name: format!("minimum_{name}"),
                    value: if open { format!("≥{value}") } else { value.to_string() },
                    unit: Some("mm".into()),
                    source: source.into(),
                })
            })
            .collect();
        let mut preflight = PreflightReport::from_checks(facts, vec![], warnings, errors);
        preflight.missing_export = files.is_empty() || (b.component_count > 0 && files.len() != 3);
        let copper = b.copper_oz.map(|oz| format!(", {oz} oz copper")).unwrap_or_default();
        let spec = format!("{} × {} mm, {} layers, {} mm FR-4{copper}, quantity {}", b.width_mm, b.height_mm, b.layers, b.thickness_mm, b.quantity);
        let mut steps = vec![spec.clone()];
        if let Some(oz) = b.copper_oz.filter(|_| !refused) {
            steps.push(format!("Select {oz} oz outer copper."));
        }
        steps.extend(inner_step);
        steps.push(format!("Confirm finish, copper and vendor DFM at {RULES}"));
        if b.quantity > 0 && b.quantity < 5 {
            steps.push("JLCPCB standard FR-4 minimum order quantity is 5 boards (covers up to 5 builds at the prototype lot price).".into());
        }
        if files.len() == 3 {
            steps.push(
                "For assembly, upload BOM.csv and CPL.csv. Verify part matches, rotations and panel requirements. Remove assembler-supplied parts from separate orders.".into(),
            );
        }
        Ok(QuoteResponse::keyless(ProcurementHandoff {
            rung: self.rung(),
            vendor: "JLCPCB".into(),
            adapter: self.id().into(),
            preflight,
            pricing: PricingInfo::quote_required(1, "Review the fabrication and assembly quote at JLCPCB."),
            handoff: HandoffAction::UploadBundle {
                upload_url: URL.into(),
                material_sku: None,
                files,
                configurator_steps: steps,
                instructions: "Review ink pcb export warnings and confirm the board revision before uploading the Gerber ZIP.".into(),
            },
            items: vec![ProcurementItem {
                notes: vec![spec],
                ..ProcurementItem::base(format!("pcb:{}:{}", b.source_file, b.name), &b.name, b.quantity, PriceFreshness::QuoteRequired)
            }],
            safety: SafetyInvariant::enforced(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_limits_depend_on_stackup_orientation_and_copper() {
        let mut board = PcbFabItem {
            quantity: 1,
            width_mm: 590.,
            height_mm: 660.,
            layers: 4,
            thickness_mm: 1.6,
            min_trace_mm: Some(0.09),
            min_space_mm: Some(0.09),
            min_drill_mm: Some(0.15),
            copper_oz: Some(1.),
            ..Default::default()
        };
        let errors = |b: &PcbFabItem| {
            let mut failures = vec![];
            check_board(b, &mut vec![], &mut failures);
            failures
        };
        assert!(errors(&board).is_empty());
        board.layers = 6;
        assert_eq!(errors(&board).len(), 1);
        board.width_mm = 30.;
        board.height_mm = 50.;
        assert!(errors(&board).is_empty());
        board.copper_oz = Some(2.);
        board.layers = 3;
        board.thickness_mm = 0.2;
        board.min_drill_mm = Some(0.08);
        assert_eq!(errors(&board).len(), 5);
    }

    /// A routed two-layer board as `ink pcb build` and `ink pcb export` leave it in a fresh directory.
    fn exported(tag: &str, copper_oz: Option<f64>) -> (std::path::PathBuf, PcbFabItem) {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ink-buy-jlc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("panel.circuit.json"), r#"[{"type":"pcb_board","width":32,"height":18}]"#).unwrap();
        let mut zip = zip::ZipWriter::new(File::create(dir.join("panel-gerbers.zip")).unwrap());
        for name in ["F_Cu.gbr", "B_Cu.gbr", "Edge_Cuts.gbr", "drill.drl"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"X-16000000Y-09000000D02*\nM02*").unwrap();
        }
        zip.finish().unwrap();
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, copper_oz);
        let board = PcbFabItem {
            name: "panel".into(),
            source_file: dir.join("panel.circuit.json").display().to_string(),
            quantity: 5,
            width_mm: 32.,
            height_mm: 18.,
            layers: 2,
            thickness_mm: 1.6,
            min_trace_mm: Some(0.15),
            min_space_mm: Some(0.2),
            min_drill_mm: Some(0.3),
            ..Default::default()
        };
        (dir, board)
    }

    fn quote(b: &PcbFabItem) -> ProcurementHandoff {
        let ctx = AdapterContext::offline();
        Jlcpcb.quote(&QuoteRequest::Pcb(b), &ctx).unwrap().handoff
    }

    fn packaged(h: &ProcurementHandoff) -> usize {
        let HandoffAction::UploadBundle { files, .. } = &h.handoff else { panic!("not an upload") };
        files.len()
    }

    #[test]
    fn packages_only_artwork_its_manifest_ties_to_the_board() {
        let (dir, board) = exported("fresh", None);
        let fresh = quote(&board);
        assert_eq!(fresh.preflight.errors, Vec::<String>::new());
        assert_eq!(packaged(&fresh), 1);

        // A rebuild (here a same-outline wiring edit) rewrites the circuit, not the old artwork.
        std::fs::write(dir.join("panel.circuit.json"), r#"[{"type":"pcb_board","width":32,"height":18},{"type":"pcb_trace"}]"#).unwrap();
        let rebuilt = quote(&board);
        assert_eq!(packaged(&rebuilt), 0);
        let [error] = rebuilt.preflight.errors.as_slice() else { panic!("{:?}", rebuilt.preflight.errors) };
        assert!(error.starts_with("Stale or mixed-revision PCB artwork") && error.contains("rebuilt since export"), "{error}");
        assert!(error.ends_with(&format!("(cd {} && ink pcb build panel.tsx && ink pcb export panel.tsx).", dir.display())), "{error}");

        // Re-exported: fresh again. Then a BOM CSV from another export, an edited archive, no manifest.
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, None);
        assert_eq!(packaged(&quote(&board)), 1);
        std::fs::write(dir.join("panel-bom.csv"), "Comment,Designator\n").unwrap();
        assert!(quote(&board).preflight.errors[0].contains("panel-bom.csv is left from another export"));
        std::fs::remove_file(dir.join("panel-bom.csv")).unwrap();
        let zip = std::fs::read(dir.join("panel-gerbers.zip")).unwrap();
        std::fs::write(dir.join("panel-gerbers.zip"), [zip.as_slice(), b"\0"].concat()).unwrap();
        assert!(quote(&board).preflight.errors[0].contains("panel-gerbers.zip is not the file that export wrote"));
        std::fs::write(dir.join("panel-gerbers.zip"), zip).unwrap();
        std::fs::remove_file(dir.join("panel-fab-manifest.json")).unwrap();
        let unbound = quote(&board);
        assert_eq!(packaged(&unbound), 0);
        assert!(unbound.preflight.errors[0].starts_with("No fab manifest"), "{:?}", unbound.preflight.errors);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_export_that_failed_erc_blocks_procurement() {
        let (dir, board) = exported("erc", None);
        super::super::fab_manifest::write_for_tests(&dir, "panel", false, None);
        let h = quote(&board);
        assert_eq!(packaged(&h), 0);
        assert_eq!(h.preflight.status, crate::schema::PreflightStatus::Fail);
        let [error] = h.preflight.errors.as_slice() else { panic!("{:?}", h.preflight.errors) };
        assert!(error.contains("--allow-failing") && error.contains("below the 5 A load"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_bom_cannot_outlive_its_contract() {
        let (dir, board) = exported("contract", None);
        assert_eq!(packaged(&quote(&board)), 1);
        std::fs::write(dir.join("board-contract.json"), r#"{"thermal":{"netCurrentsA":{"V24":5}}}"#).unwrap();
        let h = quote(&board);
        assert_eq!(packaged(&h), 0);
        assert!(h.preflight.errors[0].contains("board-contract.json changed"));

        // A pre-digest manifest compares two saved hashes and cannot vouch for this file.
        let path = dir.join("panel-fab-manifest.json");
        let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        old["design"].as_object_mut().unwrap().remove("contract");
        std::fs::write(path, old.to_string()).unwrap();
        let legacy = quote(&board);
        assert_eq!(packaged(&legacy), 0);
        assert!(legacy.preflight.errors[0].contains("no digest"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn adding_a_default_contract_after_export_blocks_artwork() {
        let (dir, board) = exported("new-contract", None);
        let path = dir.join("panel-fab-manifest.json");
        let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["design"]["contract"] = serde_json::Value::Null;
        manifest["design"]["contractHash"] = serde_json::Value::Null;
        manifest["status"]["erc"]["currentsChecked"] = false.into();
        std::fs::write(dir.join("panel.board-summary.json"), r#"{"contract":null,"contractHash":null}"#).unwrap();
        std::fs::remove_file(dir.join("board-contract.json")).unwrap();
        // Also cover an export to a separate output directory.
        for entry in ["panel.tsx", "src/panel.tsx"] {
            if entry != "panel.tsx" {
                std::fs::create_dir(dir.join("src")).unwrap();
                std::fs::rename(dir.join("panel.tsx"), dir.join(entry)).unwrap();
            }
            manifest["design"]["sources"][0]["file"] = entry.into();
            std::fs::write(&path, manifest.to_string()).unwrap();
            assert_eq!(packaged(&quote(&board)), 1);
            let contract = dir.join(entry).with_file_name("board-contract.json");
            std::fs::write(&contract, r#"{"thermal":{"netCurrentsA":{"V24":5}}}"#).unwrap();
            let h = quote(&board);
            assert_eq!(packaged(&h), 0);
            assert_eq!(h.preflight.status, crate::schema::PreflightStatus::Fail);
            assert!(h.preflight.errors[0].contains("board-contract.json") && h.preflight.errors[0].contains("Re-export"));
            if entry != "panel.tsx" {
                // The contract is still beside the entry under src. A manifest that lists no entry
                // names no folder to look in, so it cannot vouch that no contract sits there.
                let listed = manifest["design"]["sources"].clone();
                for unnamed in [serde_json::json!([]), serde_json::json!([{"sha256": listed[0]["sha256"]}]), serde_json::json!([{"file": "", "sha256": listed[0]["sha256"]}])] {
                    manifest["design"]["sources"] = unnamed;
                    std::fs::write(&path, manifest.to_string()).unwrap();
                    let h = quote(&board);
                    assert_eq!(packaged(&h), 0, "{}", manifest["design"]["sources"]);
                    assert_eq!(h.preflight.status, crate::schema::PreflightStatus::Fail);
                    assert!(h.preflight.errors[0].contains("Re-export"), "{:?}", h.preflight.errors);
                }
                manifest["design"]["sources"] = listed;
            }
            std::fs::remove_file(contract).unwrap();
        }
        // With no contract anywhere, an empty source list is still no proof of the board's sources.
        manifest["design"]["sources"] = serde_json::json!([]);
        std::fs::write(&path, manifest.to_string()).unwrap();
        let h = quote(&board);
        assert_eq!(packaged(&h), 0);
        assert!(h.preflight.errors[0].contains("design.sources is empty") && h.preflight.errors[0].contains("Re-export"), "{:?}", h.preflight.errors);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_design_inputs_refuse_artwork() {
        for file in ["panel.tsx", "panel.board-summary.json", "board-contract.json"] {
            let (dir, board) = exported("missing", None);
            std::fs::remove_file(dir.join(file)).unwrap();
            let h = quote(&board);
            assert_eq!(packaged(&h), 0, "{file}");
            assert!(h.preflight.errors[0].contains(file) && h.preflight.errors[0].contains("Re-export"));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn unchecked_currents_warn_even_when_erc_passed() {
        let (dir, board) = exported("unloaded", Some(1.));
        let path = dir.join("panel-fab-manifest.json");
        let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for checked in [Some(false), None] {
            let erc = m["status"]["erc"].as_object_mut().unwrap();
            if let Some(value) = checked {
                erc.insert("currentsChecked".into(), value.into());
            } else {
                erc.remove("currentsChecked");
            }
            std::fs::write(&path, m.to_string()).unwrap();
            let h = quote(&board);
            assert_eq!(packaged(&h), 1);
            assert!(h.preflight.errors.is_empty());
            assert!(h.preflight.warnings.iter().any(|w| w.contains("current limits") && w.contains("thermal.netCurrentsA")));
            let HandoffAction::UploadBundle { configurator_steps, .. } = &h.handoff else { panic!() };
            assert!(!configurator_steps.iter().any(|s| s.contains("currents were rated")));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn conflicting_bom_and_export_copper_refuse_artwork() {
        let (dir, mut board) = exported("mismatch", Some(2.));
        board.copper_oz = Some(1.);
        let h = quote(&board);
        assert_eq!(packaged(&h), 0);
        assert_eq!(h.preflight.status, crate::schema::PreflightStatus::Fail);
        assert!(h.preflight.errors.iter().any(|e| e.contains("BOM") && e.contains("1 oz") && e.contains("2 oz")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn declared_copper_weight_is_screened_and_printed() {
        // 2 oz from the export (a BOM JSON without it): the 0.15 mm trace is under the 0.16 mm 2 oz limit.
        let (dir, board) = exported("copper", Some(2.));
        let h = quote(&board);
        assert_eq!(h.preflight.errors, ["Minimum trace 0.15 mm is below the standard 0.16 mm limit."]);
        assert!(!h.preflight.warnings.iter().any(|w| w.contains("1 oz")), "{:?}", h.preflight.warnings);
        assert!(h.items[0].notes[0].contains("1.6 mm FR-4, 2 oz copper"), "{:?}", h.items[0].notes);
        let HandoffAction::UploadBundle { configurator_steps, .. } = &h.handoff else { panic!() };
        assert!(configurator_steps.iter().any(|s| s.starts_with("Select 2 oz outer copper")), "{configurator_steps:?}");
        // 1 oz passes the same trace; an undeclared weight says it assumed 1 oz; 3 oz is outside standard FR-4.
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(1.));
        let one = quote(&PcbFabItem { copper_oz: Some(1.), ..board.clone() });
        assert!(one.preflight.errors.is_empty() && one.preflight.warnings.is_empty(), "{:?}", one.preflight);
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, None);
        assert!(quote(&board).preflight.warnings.iter().any(|w| w.contains("screened against 1 oz")));
        let heavy = quote(&PcbFabItem { copper_oz: Some(3.), ..board });
        assert!(heavy.preflight.errors.iter().any(|e| e.starts_with("Declared 3 oz copper is outside standard FR-4")), "{:?}", heavy.preflight.errors);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Rewrite fields of the manifest `exported` wrote (its artwork digests stay those of the files there).
    fn patch(dir: &std::path::Path, edit: impl FnOnce(&mut serde_json::Value)) {
        let path = dir.join("panel-fab-manifest.json");
        let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        edit(&mut m);
        std::fs::write(path, m.to_string()).unwrap();
    }

    #[test]
    fn the_exported_copper_not_the_board_rule_is_held_to_the_fab_minimum() {
        // The BOM reports the board's 0.15 mm rule; the export measured a 0.05 mm trace on the copper.
        let (dir, board) = exported("measured", Some(1.));
        let fine = quote(&PcbFabItem { copper_oz: Some(1.), ..board.clone() });
        assert!(fine.preflight.errors.is_empty() && fine.preflight.warnings.is_empty(), "{:?}", fine.preflight);
        assert!(fine.preflight.measured_facts.iter().all(|f| f.source == "Measured from exported copper"), "{:?}", fine.preflight.measured_facts);
        patch(&dir, |m| m["measured"]["minTraceMm"] = 0.05.into());
        let thin = quote(&PcbFabItem { copper_oz: Some(1.), ..board.clone() });
        assert_eq!(thin.preflight.errors, ["Minimum trace 0.05 mm is below the standard 0.1 mm limit."]);
        assert_eq!(thin.preflight.status, crate::schema::PreflightStatus::Fail);
        // Space and drill likewise; a gap wider than the search is no gap below it.
        patch(&dir, |m| {
            m["measured"] = serde_json::json!({"minTraceMm": 0.2, "minSpaceMm": 0.07, "spaceSearchedMm": 2, "minDrillMm": 0.1});
        });
        let tight = quote(&PcbFabItem { copper_oz: Some(1.), ..board.clone() });
        assert_eq!(tight.preflight.errors, ["Minimum space 0.07 mm is below the standard 0.1 mm limit.", "Minimum drill 0.1 mm is below the standard 0.15 mm limit."]);
        patch(&dir, |m| m["measured"]["minSpaceMm"] = serde_json::Value::Null);
        let open = quote(&PcbFabItem { copper_oz: Some(1.), ..board.clone() });
        assert!(open.preflight.measured_facts.iter().any(|f| f.name == "minimum_space" && f.value == "≥2"), "{:?}", open.preflight.measured_facts);
        // The other way round: tscircuit's default 0.1 mm rule on a 2 oz board (0.16 mm limit) blocked a
        // board whose thinnest real copper is 0.2 mm. The copper passes; the rule alone still would not.
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(2.));
        patch(&dir, |m| m["measured"] = serde_json::json!({"minTraceMm": 0.2, "minSpaceMm": 0.2, "spaceSearchedMm": 2, "minDrillMm": 0.3}));
        let ruled = PcbFabItem { copper_oz: Some(2.), min_trace_mm: Some(0.1), ..board.clone() };
        assert!(quote(&ruled).preflight.errors.is_empty(), "{:?}", quote(&ruled).preflight.errors);
        patch(&dir, |m| {
            m.as_object_mut().unwrap().remove("measured");
        });
        assert_eq!(quote(&ruled).preflight.errors, ["Minimum trace 0.1 mm is below the standard 0.16 mm limit."]);
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(1.));
        // An export that predates the measurement falls back to the rules, and says so.
        patch(&dir, |m| {
            m.as_object_mut().unwrap().remove("measured");
        });
        let rules = quote(&PcbFabItem { copper_oz: Some(1.), ..board });
        assert!(rules.preflight.errors.is_empty(), "{:?}", rules.preflight.errors);
        assert!(rules.preflight.warnings.iter().any(|w| w.contains("design rules, not its exported copper")), "{:?}", rules.preflight.warnings);
        assert!(rules.preflight.measured_facts.iter().all(|f| f.source == "Reported board rules"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn inner_copper_is_ordered_as_the_export_rated_it() {
        use std::io::Write;
        let (dir, mut board) = exported("inner", Some(1.));
        let mut zip = zip::ZipWriter::new(File::create(dir.join("panel-gerbers.zip")).unwrap());
        for name in ["F_Cu.gbr", "In1_Cu.gbr", "In2_Cu.gbr", "B_Cu.gbr", "Edge_Cuts.gbr", "drill.drl"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"M02*").unwrap();
        }
        zip.finish().unwrap();
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(1.));
        board.layers = 4;
        board.copper_oz = Some(1.);
        let steps = |h: &ProcurementHandoff| {
            let HandoffAction::UploadBundle { configurator_steps, .. } = &h.handoff else { panic!() };
            configurator_steps.clone()
        };
        for (oz, source, want) in [
            (serde_json::json!(0.5), "ERC default", "Select 0.5 oz inner copper."),
            (serde_json::Value::Null, "pcb_stackup.layers", "Keep inner copper at least the foil the board's stackup records"),
        ] {
            patch(&dir, |m| {
                m["stackup"]["layers"] = 4.into();
                m["stackup"]["innerCopperWeightOz"] = oz.clone();
                m["stackup"]["innerCopperWeightSource"] = source.into();
            });
            let h = quote(&board);
            assert_eq!(packaged(&h), 1);
            assert!(h.preflight.errors.is_empty(), "{:?}", h.preflight.errors);
            let steps = steps(&h);
            assert!(steps.iter().any(|s| s == "Select 1 oz outer copper.") && steps.iter().any(|s| s.starts_with(want)), "{steps:?}");
        }
        patch(&dir, |m| m["stackup"]["innerCopperWeightOz"] = 1.5.into());
        assert!(quote(&board).preflight.errors.iter().any(|e| e.starts_with("Inner copper of 1.5 oz is outside standard FR-4")));
        // The BOM's own inner copper must be the export's: a weight, or none where the stackup's foil was rated.
        let declared = |oz: f64| quote(&PcbFabItem { inner_copper_oz: Some(oz), ..board.clone() });
        for (oz, bom, export) in
            [(serde_json::json!(0.5), 0.5, None), (serde_json::json!(0.5), 1., Some("0.5 oz")), (serde_json::Value::Null, 1., Some("the foil in the board's stackup"))]
        {
            patch(&dir, |m| m["stackup"]["innerCopperWeightOz"] = oz);
            let h = declared(bom);
            let want: Vec<String> =
                export.map(|e| format!("Inner copper weight mismatch: BOM says {bom} oz, export says {e}. Rebuild the BOM and re-export the board.")).into_iter().collect();
            assert_eq!(h.preflight.errors, want);
            assert_eq!(packaged(&h), usize::from(export.is_none()));
            assert_eq!(steps(&h).iter().any(|s| s.contains("inner copper")), export.is_none(), "{:?}", steps(&h));
        }
        // A board with no inner layers has none to disagree about.
        assert!(!quote(&PcbFabItem { inner_copper_oz: Some(1.), layers: 2, ..board.clone() }).preflight.errors.iter().any(|e| e.contains("Inner")));
        // A weight that is there but is not one is a broken manifest, not one from before the field.
        for (key, bad) in
            [("innerCopperWeightOz", serde_json::json!("0.5")), ("innerCopperWeightOz", (-1).into()), ("innerCopperWeightSource", 5.into()), ("copperWeightOz", "1".into())]
        {
            let mut good = serde_json::Value::Null;
            patch(&dir, |m| good = std::mem::replace(&mut m["stackup"][key], bad.clone()));
            let h = quote(&board);
            let [error] = h.preflight.errors.as_slice() else { panic!("{key} {bad}: {:?}", h.preflight.errors) };
            assert!(error.starts_with("Invalid fab manifest") && error.contains(&format!("stackup.{key} is {bad}. Re-export the board")), "{error}");
            assert_eq!(packaged(&h), 0);
            patch(&dir, |m| m["stackup"][key] = good);
        }
        // An export that predates inner copper says nothing an order could follow.
        patch(&dir, |m| {
            let stackup = m["stackup"].as_object_mut().unwrap();
            stackup.remove("innerCopperWeightOz");
            stackup.remove("innerCopperWeightSource");
        });
        let old = quote(&board);
        assert!(old.preflight.warnings.iter().any(|w| w.contains("does not say what inner copper")), "{:?}", old.preflight.warnings);
        assert!(!steps(&old).iter().any(|s| s.contains("inner copper")));
        // Nothing to disagree with the BOM either: its weight is screened, and the warning stands.
        let old = declared(2.);
        assert_eq!((packaged(&old), old.preflight.errors.len()), (1, 0), "{:?}", old.preflight.errors);
        assert!(old.preflight.warnings.iter().any(|w| w.contains("does not say what inner copper")), "{:?}", old.preflight.warnings);
        assert!(!steps(&old).iter().any(|s| s.contains("inner copper")));
        patch(&dir, |m| m["measured"]["minTraceMm"] = 0.12.into());
        assert_eq!(declared(2.).preflight.errors, ["Minimum trace 0.12 mm is below the standard 0.15 mm limit."]);
        assert!(declared(1.).preflight.errors.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_oz_inner_copper_is_screened_against_two_oz_limits() {
        use std::io::Write;
        let (dir, mut board) = exported("inner-2oz", Some(1.));
        let mut zip = zip::ZipWriter::new(File::create(dir.join("panel-gerbers.zip")).unwrap());
        for name in ["F_Cu.gbr", "In1_Cu.gbr", "In2_Cu.gbr", "B_Cu.gbr", "Edge_Cuts.gbr", "drill.drl"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"M02*").unwrap();
        }
        zip.finish().unwrap();
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(1.));
        board.layers = 4;
        board.copper_oz = Some(1.);
        // 4-layer board with 1 oz outer and 2 oz inner: 0.10 mm trace/space must fail JLCPCB's 0.15 mm 2 oz limit.
        patch(&dir, |m| {
            m["stackup"]["layers"] = 4.into();
            m["stackup"]["innerCopperWeightOz"] = 2.0.into();
            m["stackup"]["innerCopperWeightSource"] = "pcb_stackup.layers".into();
            m["measured"] = serde_json::json!({"minTraceMm": 0.10, "minSpaceMm": 0.20, "spaceSearchedMm": 2, "minDrillMm": 0.3});
        });
        let thin_trace = quote(&board);
        assert_eq!(thin_trace.preflight.status, crate::schema::PreflightStatus::Fail);
        assert_eq!(thin_trace.preflight.errors, ["Minimum trace 0.1 mm is below the standard 0.15 mm limit."]);

        patch(&dir, |m| {
            m["measured"] = serde_json::json!({"minTraceMm": 0.20, "minSpaceMm": 0.12, "spaceSearchedMm": 2, "minDrillMm": 0.3});
        });
        let tight_space = quote(&board);
        assert_eq!(tight_space.preflight.status, crate::schema::PreflightStatus::Fail);
        assert_eq!(tight_space.preflight.errors, ["Minimum space 0.12 mm is below the standard 0.15 mm limit."]);

        // Meeting the 0.15 mm 2 oz multilayer minimum passes and orders 2 oz inner copper.
        patch(&dir, |m| {
            m["measured"] = serde_json::json!({"minTraceMm": 0.15, "minSpaceMm": 0.15, "spaceSearchedMm": 2, "minDrillMm": 0.3});
        });
        let ok_2oz = quote(&board);
        assert!(ok_2oz.preflight.errors.is_empty(), "{:?}", ok_2oz.preflight.errors);
        let HandoffAction::UploadBundle { configurator_steps, .. } = &ok_2oz.handoff else { panic!() };
        assert!(configurator_steps.iter().any(|s| s == "Select 2 oz inner copper."), "{configurator_steps:?}");

        // Contrast: 1 oz outer + 1 oz inner keeps the 0.09 mm multilayer 1 oz limit.
        patch(&dir, |m| {
            m["stackup"]["innerCopperWeightOz"] = 1.0.into();
            m["measured"] = serde_json::json!({"minTraceMm": 0.10, "minSpaceMm": 0.10, "spaceSearchedMm": 2, "minDrillMm": 0.3});
        });
        let ok_1oz = quote(&board);
        assert!(ok_1oz.preflight.errors.is_empty(), "{:?}", ok_1oz.preflight.errors);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unverified_placement_rotations_are_named_before_assembly() {
        use std::io::Write;
        let (dir, mut board) = exported("rotation", Some(1.));
        let mut zip = zip::ZipWriter::new(File::create(dir.join("panel-gerbers.zip")).unwrap());
        for (name, text) in [
            ("F_Cu.gbr", "M02*"),
            ("B_Cu.gbr", "M02*"),
            ("Edge_Cuts.gbr", "M02*"),
            ("drill.drl", "M30"),
            ("bom.csv", "Designator,Comment,Footprint,JLCPCB Part #\nU1,ESP32,QFN,C2913202\nR1,10k,0603,C25804\n"),
            ("pick_and_place.csv", "Designator,Mid X,Mid Y,Layer,Rotation\nU1,0,0,bottom,90\nR1,1,1,top,0\n"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        super::super::fab_manifest::write_for_tests(&dir, "panel", true, Some(1.));
        board.component_count = 2;
        board.copper_oz = Some(1.);
        let checked = quote(&board);
        assert_eq!(packaged(&checked), 3);
        assert!(checked.preflight.warnings.is_empty(), "{:?}", checked.preflight.warnings);
        patch(&dir, |m| m["notChecked"] = serde_json::json!(["Actual operating current."]));
        assert_eq!(quote(&board).preflight.warnings, ["Outside the board checks: Actual operating current."]);
        patch(&dir, |m| {
            m["notChecked"] = serde_json::json!([]);
            m["open"] = serde_json::json!(["Check U1 pin 1."]);
        });
        assert_eq!(quote(&board).preflight.warnings, ["Settle before ordering: Check U1 pin 1."]);
        patch(&dir, |m| {
            m.as_object_mut().unwrap().remove("open");
        });
        assert!(quote(&board).preflight.warnings.iter().any(|w| w.contains("Export the board again")));
        patch(&dir, |m| {
            m["open"] = serde_json::json!([]);
            m["assembly"]["cplRotationUnverified"] = serde_json::json!(["U1"]);
        });
        let h = quote(&board);
        assert_eq!(packaged(&h), 3);
        assert_eq!(
            h.preflight.warnings,
            ["Pick-and-place rotation unverified for U1: the assembler's part data could not confirm it. Check each in JLCPCB's placement preview before ordering assembly."]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_incomplete_or_invalid_assembly_data() {
        for row in ["R1,NaN,2,top,0", "R1,1,2,inside,0", "R1,2,3,bottom,", "R1,2,3,top,90\nR1,2,3,top,0"] {
            assert!(normalize(format!("{}\n{row}", CPL.join(",")).as_bytes(), CPL, true).is_err());
        }
        for code in ["", "C", "C-1", "123", "C1x"] {
            assert!(normalize(format!("{}\n10k,R1,0603,{code}", BOM.join(",")).as_bytes(), BOM, false).is_err());
        }
    }
}
