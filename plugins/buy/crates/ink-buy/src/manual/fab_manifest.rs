//! The `ink pcb export` fab manifest (`<board>-fab-manifest.json`): digests of the compiled design,
//! its sources and contract, and each file the export wrote. Artwork is packaged only when the
//! manifest proves it belongs to the board being ordered.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

const SCHEMA: &str = "ink-electronics/fab-manifest@1";

/// What a verified manifest says about the export.
#[derive(Debug)]
pub struct FabManifest {
    /// DRC, contract, routing and ERC passed: false only for an `--allow-failing` export.
    pub checks_passed: bool,
    /// What the export left open, each with what settles it; None from an export that predates the list.
    pub open: Option<Vec<String>>,
    pub not_checked: Vec<String>,
    pub erc_errors: Vec<String>,
    pub currents_checked: bool,
    pub assumed_copper: bool,
    pub copper_oz: Option<f64>,
    /// Inner-layer copper the export's ERC rated (boards with inner layers only), and where it came from.
    pub inner_copper_oz: Option<f64>,
    pub inner_copper_source: Option<String>,
    /// The smallest trace, gap and drill measured on the exported copper; None from an export that predates it.
    pub measured: Option<Measured>,
    /// Parts whose pick-and-place rotation the assembler's data could not confirm.
    pub cpl_rotation_unverified: Vec<String>,
    /// The command that writes a fresh export, run from the board's directory.
    pub reexport: String,
}

/// What `ink pcb export` measured on the routed copper (`measured` in the manifest), in mm.
#[derive(Debug, Clone, Copy)]
pub struct Measured {
    pub min_trace_mm: Option<f64>,
    /// None: no two nets' copper is closer than `space_searched_mm`.
    pub min_space_mm: Option<f64>,
    pub space_searched_mm: f64,
    pub min_drill_mm: Option<f64>,
}

fn sha256(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// The compiled design's digest, as `ink pcb export` records it: sha256 of the Circuit JSON with the
/// value of each `"source_filesystem_md5_hash"` emptied (tscircuit's hash of every file in the
/// board's folder, which a build's own summary changes; the design records are the same).
fn design_digest(path: &Path) -> Result<String, String> {
    const KEY: &[u8] = br#""source_filesystem_md5_hash":""#;
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut text = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(KEY) {
            text.extend_from_slice(KEY);
            i += KEY.len();
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
        } else {
            text.push(bytes[i]);
            i += 1;
        }
    }
    Ok(format!("{:x}", Sha256::digest(text)))
}

/// The command that exports this board afresh, as `ink pcb export` would name it.
fn guess_reexport(dir: &Path, stem: &str) -> String {
    let tsx = ["tsx", "board.tsx", "circuit.tsx"].iter().map(|x| format!("{stem}.{x}")).find(|f| dir.join(f).is_file());
    match tsx {
        Some(f) => format!("ink pcb build {f} && ink pcb export {f}"),
        None => format!("ink pcb export {stem}.circuit.json"),
    }
}

/// Check `<stem>-fab-manifest.json` beside `circuit` against the compiled board, its contract,
/// its sources and every exported file there. An error names what is stale and the command that
/// fixes it.
pub fn verify(circuit: &Path, stem: &str, gerbers: &Path) -> Result<FabManifest, String> {
    let dir = circuit.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let path = dir.join(format!("{stem}-fab-manifest.json"));
    let fix = |cmd: &str| format!("Re-export the board: (cd {} && {cmd}).", dir.display());
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Err(format!("No fab manifest at {}: {} cannot be tied to this board's revision. {}", path.display(), gerbers.display(), fix(&guess_reexport(dir, stem))));
    };
    let m: Value = serde_json::from_str(&text).map_err(|e| format!("Invalid fab manifest {}: {e}. {}", path.display(), fix(&guess_reexport(dir, stem))))?;
    if m["schema"] != SCHEMA {
        return Err(format!("Unsupported fab manifest {} (expected {SCHEMA}). {}", path.display(), fix(&guess_reexport(dir, stem))));
    }
    let reexport = m["reexport"].as_str().map_or_else(|| guess_reexport(dir, stem), str::to_owned);
    let stale = |what: String| format!("Stale or mixed-revision PCB artwork: {what}. {}", fix(&reexport));

    // The compiled board the BOM selected must be the one the files were made from.
    let circuit_sha = design_digest(circuit).map_err(stale)?;
    if m["design"]["circuitSha256"].as_str() != Some(circuit_sha.as_str()) {
        return Err(stale(format!("{} is not the compiled board {} was exported from (rebuilt since export)", circuit.display(), gerbers.display())));
    }
    let design = &m["design"];
    let summary = dir.join(format!("{stem}.board-summary.json"));
    let raw = std::fs::read(&summary).map_err(|e| stale(format!("{}: {e}", summary.display())))?;
    let built: Value = serde_json::from_slice(&raw).map_err(|e| stale(format!("{}: {e}", summary.display())))?;
    if built["contractHash"] != design["contractHash"] {
        return Err(stale(format!("{} records another board contract than the export", summary.display())));
    }
    // Older manifests only compare two saved contract hashes. Require a live digest for file-backed contracts.
    let contract = design.get("contract").filter(|c| !c.is_null());
    let legacy = !design["contractHash"].is_null() && design.get("contract").is_none();
    if legacy || (contract.is_none() && built["contract"]["file"].is_string()) {
        return Err(stale("the export has no digest for the board contract".into()));
    }
    let sources = design["sources"].as_array().ok_or_else(|| stale("missing design sources".into()))?;
    // The exporter lists the board's entry file first. Without it nothing says where the board's
    // sources live, so neither their digests nor a default contract beside them can be checked.
    let entry = match sources.first().map(|s| s["file"].as_str().filter(|f| !f.is_empty())) {
        Some(Some(file)) => dir.join(file),
        Some(None) => return Err(stale("missing design input path".into())),
        None => return Err(stale("the export lists no board source file (design.sources is empty)".into())),
    };
    if !entry.is_file() {
        return Err(stale(format!("{}: the board source the export was made from is not there", entry.display())));
    }
    // With no file or inline contract, a fresh export discovers the default beside the board.
    // The entry file can live outside the circuit directory (--out).
    if contract.is_none() && design["contractHash"].is_null() {
        for folder in std::iter::once(dir).chain(entry.parent().filter(|p| *p != dir)) {
            let default = folder.join("board-contract.json");
            if default.try_exists().map_err(|e| stale(format!("{}: {e}", default.display())))? {
                return Err(stale(format!("{} was not checked by this export", default.display())));
            }
        }
    }
    for source in sources.iter().chain(contract) {
        let Some(file) = source["file"].as_str() else { return Err(stale("missing design input path".into())) };
        let p = dir.join(file);
        let actual = sha256(&p).map_err(stale)?;
        if source["sha256"].as_str() != Some(actual.as_str()) {
            return Err(stale(format!("{} changed since the export", p.display())));
        }
    }
    // Every exported file still there must be the one the export wrote; the archive must be one of them.
    let artifacts = m["artifacts"].as_object().cloned().unwrap_or_default();
    let mut listed = std::collections::BTreeSet::new();
    for entry in artifacts.values() {
        let (Some(file), Some(want)) = (entry["file"].as_str(), entry["sha256"].as_str()) else { continue };
        let p = dir.join(file);
        listed.insert(p.file_name().map(|n| n.to_owned()));
        if p.is_file() && sha256(&p)? != want {
            return Err(stale(format!("{} is not the file that export wrote", p.display())));
        }
    }
    if !listed.contains(&gerbers.file_name().map(|n| n.to_owned())) {
        return Err(stale(format!("{} is not listed in {}", gerbers.display(), path.display())));
    }
    for sidecar in [format!("{stem}-bom.csv"), format!("{stem}-cpl.csv")] {
        if dir.join(&sidecar).is_file() && !listed.contains(&Some(sidecar.clone().into())) {
            return Err(stale(format!("{} is left from another export", dir.join(&sidecar).display())));
        }
    }
    // Null is the export saying it has no one weight. Anything else but a weight is a broken manifest,
    // never one from before the field.
    let malformed = |key: &str| format!("Invalid fab manifest {}: stackup.{key} is {}. {}", path.display(), m["stackup"][key], fix(&reexport));
    let weight = |key: &str| match &m["stackup"][key] {
        Value::Null => Ok(None),
        v => v.as_f64().filter(|oz| *oz > 0.).map(Some).ok_or_else(|| malformed(key)),
    };
    let copper_oz = weight("copperWeightOz")?;
    let inner_copper_oz = weight("innerCopperWeightOz")?;
    let inner_copper_source = match &m["stackup"]["innerCopperWeightSource"] {
        Value::Null => None,
        v => Some(v.as_str().ok_or_else(|| malformed("innerCopperWeightSource"))?.to_owned()),
    };
    let strings = |v: &Value| v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
    Ok(FabManifest {
        checks_passed: m["checksPassed"].as_bool() == Some(true),
        open: m["open"].as_array().and_then(|rows| rows.iter().map(|row| row.as_str().map(str::to_owned)).collect()),
        not_checked: strings(&m["notChecked"]),
        erc_errors: strings(&m["status"]["erc"]["errors"]),
        currents_checked: m["status"]["erc"]["currentsChecked"] == true,
        assumed_copper: m["stackup"]["copperWeightSource"] == "ERC default",
        copper_oz,
        inner_copper_oz,
        inner_copper_source,
        measured: m["measured"].as_object().map(|_| Measured {
            min_trace_mm: m["measured"]["minTraceMm"].as_f64(),
            min_space_mm: m["measured"]["minSpaceMm"].as_f64(),
            space_searched_mm: m["measured"]["spaceSearchedMm"].as_f64().unwrap_or(0.),
            min_drill_mm: m["measured"]["minDrillMm"].as_f64(),
        }),
        cpl_rotation_unverified: strings(&m["assembly"]["cplRotationUnverified"]),
        reexport,
    })
}

/// A manifest as `ink pcb export` writes it for `<stem>.circuit.json` and `<stem>-gerbers.zip` in `dir`.
#[cfg(test)]
pub(crate) fn write_for_tests(dir: &Path, stem: &str, checks_passed: bool, copper_oz: Option<f64>) {
    let circuit = dir.join(format!("{stem}.circuit.json"));
    if !circuit.exists() {
        std::fs::write(&circuit, "[]").unwrap();
    }
    let gerbers = format!("{stem}-gerbers.zip");
    let contract = "board-contract.json";
    let source = format!("{stem}.tsx");
    std::fs::write(dir.join(contract), r#"{"thermal":{"netCurrentsA":{"V24":1}}}"#).unwrap();
    std::fs::write(dir.join(&source), "export default () => <board/>").unwrap();
    std::fs::write(dir.join(format!("{stem}.board-summary.json")), r#"{"contractHash":"built","contract":{"file":"board-contract.json"}}"#).unwrap();
    let m = serde_json::json!({
        "schema": SCHEMA,
        "board": stem,
        "open": [],
        "checksPassed": checks_passed,
        "status": {"erc": {"ok": checks_passed, "currentsChecked": true, "errors": if checks_passed { vec![] } else { vec!["board: V24 on top, 0.15 mm trace (1 oz) rated for 0.82 A at ΔT 20 °C, below the 5 A load."] }}},
        "design": {"circuitSha256": design_digest(&circuit).unwrap(), "contractHash": "built",
            "contract": {"file": contract, "sha256": sha256(&dir.join(contract)).unwrap()},
            "sources": [{"file": source, "sha256": sha256(&dir.join(&source)).unwrap()}]},
        "stackup": {"layers": 2, "thicknessMm": 1.6, "copperWeightOz": copper_oz},
        // What tests' boards are routed with: 0.15 mm traces 0.2 mm apart, 0.3 mm drills.
        "measured": {"minTraceMm": 0.15, "minSpaceMm": 0.2, "spaceSearchedMm": 2, "minDrillMm": 0.3},
        "assembly": {"cplRotationUnverified": []},
        "artifacts": {"gerbers": {"file": gerbers, "sha256": sha256(&dir.join(&gerbers)).unwrap()}},
        "reexport": format!("ink pcb build {stem}.tsx && ink pcb export {stem}.tsx"),
    });
    std::fs::write(dir.join(format!("{stem}-fab-manifest.json")), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_design_digest_ignores_only_the_folder_hash_as_electronics_does() {
        // The same value tests/fab-handoff.test.ts holds ink-electronics' designDigest to.
        let dir = std::env::temp_dir().join(format!("ink-buy-digest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("b.circuit.json");
        for hash in ["398fe98b863379e9a9ece0e151b26c9b", ""] {
            std::fs::write(&file, format!(r#"[{{"type":"pcb_board","width":32}},{{"type":"source_project_metadata","source_filesystem_md5_hash":"{hash}"}}]"#)).unwrap();
            assert_eq!(super::design_digest(&file).unwrap(), "fd217adea71cc2f49a7252db664107d4b4925c2a5e1819c14f0ce918e3eae9d2");
        }
        std::fs::write(&file, r#"[{"type":"pcb_board","width":52},{"type":"source_project_metadata","source_filesystem_md5_hash":""}]"#).unwrap();
        assert_ne!(super::design_digest(&file).unwrap(), "fd217adea71cc2f49a7252db664107d4b4925c2a5e1819c14f0ce918e3eae9d2");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
