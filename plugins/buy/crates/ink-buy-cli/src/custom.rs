//! Custom fabrication request assembly from `--file`, `--dir`, `--manifest`, and `.ink` auto-exports.

use serde::Deserialize;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::Fail;
use crate::args::{Cli, parse_dims_mm, parse_process};
use crate::export_names::{TempExports, temp_export_path};

use ink_buy::adapter::{Availability, CustomFabRequest, CustomProcessKind, OrderFormat, VendorRegistry};
use ink_buy::bom::{
    BomInvokeOptions, MachinedPart, export_ink_slice_to_dxf, export_ink_to_cad, extract_bom_if_available, flat_sheet_thickness_mm, load_or_extract_bom, step_bounds_size_mm,
};
use ink_buy::schema::Rung;

/// One custom part from `--file`, `--dir`, `--manifest`, or the positional argument; unset fields
/// inherit the CLI flags.
#[derive(Default)]
struct PartSpec {
    path: PathBuf,
    /// Where the part came from, for error messages (e.g. `manifest entry 3`).
    origin: String,
    name: Option<String>,
    qty: Option<usize>,
    material: Option<String>,
    thickness_mm: Option<f64>,
    bends: Option<usize>,
    services: Option<Vec<String>>,
    color: Option<String>,
    process: Option<CustomProcessKind>,
    dims_mm: Option<[f64; 3]>,
}

/// `--file PATH[:QTY]`: a path that exists verbatim wins; otherwise a trailing `:N` is a per-file quantity.
fn parse_file_arg(raw: &OsString) -> Result<PartSpec, String> {
    let origin = format!("--file {}", raw.to_string_lossy());
    if !Path::new(raw).is_file()
        && let Some((left, right)) = raw.to_str().and_then(|s| s.rsplit_once(':'))
        && !left.is_empty()
        && let Ok(qty) = right.parse::<usize>()
    {
        if qty == 0 {
            return Err(format!("{origin}: quantity must be >= 1"));
        }
        return Ok(PartSpec { path: PathBuf::from(left), origin, qty: Some(qty), ..PartSpec::default() });
    }
    Ok(PartSpec { path: PathBuf::from(raw), origin, ..PartSpec::default() })
}

/// CAD extensions `--dir` picks up for an adapter and optional process.
fn dir_extensions(adapter: Option<&dyn OrderFormat>, process: Option<CustomProcessKind>) -> Vec<&'static str> {
    if adapter.is_some_and(|a| a.id() == "fabworks_mcp") {
        return vec!["step", "stp"];
    }
    let kinds: Vec<CustomProcessKind> = process.map_or_else(|| adapter.map_or_else(|| vec![CustomProcessKind::LaserCut], |a| a.custom_processes().to_vec()), |p| vec![p]);
    let mut exts = Vec::new();
    if kinds.iter().any(|k| !k.is_print()) {
        exts.extend(["dxf", "step", "stp"]);
    }
    if kinds.iter().any(CustomProcessKind::is_print) {
        exts.extend(["stl", "3mf"]);
    }
    exts
}

/// `--dir`: supported CAD files directly inside `dir` (not recursive), sorted by filename.
fn scan_dir(dir: &Path, exts: &[&str]) -> Result<Vec<PartSpec>, String> {
    if !dir.is_dir() {
        return Err(format!("--dir {} is not a directory", dir.display()));
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read --dir {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && has_ext(p, exts))
        .collect();
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    if paths.is_empty() {
        return Err(format!("--dir {} has no .{} files", dir.display(), exts.join("/.")));
    }
    Ok(paths.into_iter().map(|path| PartSpec { origin: format!("--dir file {}", path.display()), path, ..PartSpec::default() }).collect())
}

/// One `--manifest` entry; omitted fields inherit the CLI flags.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestEntry {
    file: PathBuf,
    name: Option<String>,
    #[serde(alias = "quantity")]
    qty: Option<usize>,
    material: Option<String>,
    thickness_mm: Option<f64>,
    bends: Option<usize>,
    services: Option<Vec<String>>,
    color: Option<String>,
    process: Option<String>,
    /// `"LxWxT"` or `[L, W, T]` in mm.
    dims: Option<Value>,
    envelope_mm: Option<[f64; 3]>,
}

/// `--manifest FILE`: a JSON array of parts or `{"parts": [...]}`; relative `file` paths resolve
/// against the manifest's folder.
fn read_manifest(path: &Path) -> Result<Vec<PartSpec>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("cannot read --manifest {}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&raw).map_err(|e| format!("--manifest {} is not valid JSON: {e}", path.display()))?;
    let entries = match doc {
        Value::Array(a) => a,
        Value::Object(mut o) => match o.remove("parts") {
            Some(Value::Array(a)) => a,
            _ => return Err(format!("--manifest {} must be a JSON array of parts or {{\"parts\": [...]}}", path.display())),
        },
        _ => return Err(format!("--manifest {} must be a JSON array of parts or {{\"parts\": [...]}}", path.display())),
    };
    if entries.is_empty() {
        return Err(format!("--manifest {} lists no parts", path.display()));
    }
    let base = path.parent().unwrap_or(Path::new(""));
    entries
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let origin = format!("manifest entry {}", i + 1);
            let e: ManifestEntry = serde_json::from_value(v).map_err(|err| format!("{origin}: {err}"))?;
            if e.qty == Some(0) {
                return Err(format!("{origin} ({}): qty must be >= 1", e.file.display()));
            }
            if e.thickness_mm.is_some_and(|t| !(t.is_finite() && t > 0.0)) {
                return Err(format!("{origin}: thickness_mm must be a positive number"));
            }
            let bad_dims = || format!("{origin}: dims must be \"LxWxT\" or [L, W, T] with positive mm values");
            let dims_mm = match (&e.dims, e.envelope_mm) {
                (Some(Value::String(s)), _) => Some(parse_dims_mm(s).map_err(|err| format!("{origin}: {err}"))?),
                (Some(Value::Array(a)), _) => {
                    let v: Vec<f64> = a.iter().filter_map(Value::as_f64).filter(|x| x.is_finite() && *x > 0.0).collect();
                    Some(<[f64; 3]>::try_from(v.as_slice()).ok().filter(|_| a.len() == 3).ok_or_else(bad_dims)?)
                }
                (Some(_), _) => return Err(bad_dims()),
                (None, Some(env)) if env.iter().all(|x| x.is_finite() && *x > 0.0) => Some(env),
                (None, Some(_)) => return Err(bad_dims()),
                (None, None) => None,
            };
            let process = e.process.as_deref().map(parse_process).transpose().map_err(|err| format!("{origin}: {err}"))?;
            Ok(PartSpec {
                path: base.join(&e.file),
                origin,
                name: e.name.filter(|n| !n.trim().is_empty()),
                qty: e.qty,
                material: e.material.filter(|m| !m.trim().is_empty()),
                thickness_mm: e.thickness_mm,
                bends: e.bends,
                services: e.services,
                color: e.color,
                process,
                dims_mm,
            })
        })
        .collect()
}

fn sheet_process(bends: usize) -> CustomProcessKind {
    if bends > 0 { CustomProcessKind::SheetMetal } else { CustomProcessKind::LaserCut }
}

/// The vendor process for a part: explicit (and supported), else guessed from bends.
fn resolve_process(adapter: &dyn OrderFormat, explicit: Option<CustomProcessKind>, bends: usize) -> Result<CustomProcessKind, Fail> {
    let processes = adapter.custom_processes();
    match explicit {
        Some(p) if processes.contains(&p) => Ok(p),
        Some(p) => {
            let names: Vec<&str> = processes.iter().map(|p| p.as_str()).collect();
            Err(Fail::Usage(format!("vendor '{}' does not quote {}; it handles: {}", adapter.display_name(), p.as_str(), names.join(", "))))
        }
        None => {
            let guess = sheet_process(bends);
            Ok(if processes[0].is_print() || !processes.contains(&guess) { processes[0] } else { guess })
        }
    }
}

/// Make part names unique (`plate`, `plate-2`, ...) so every line item stays attributable.
fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let mut candidate = name.clone();
        let mut n = 2;
        while out.contains(&candidate) {
            candidate = format!("{name}-{n}");
            n += 1;
        }
        out.push(candidate);
    }
    out
}

/// Every custom part this `quote`/`preflight` asks for, with CLI defaults applied and `.ink`
/// inputs exported to temp CAD files (tracked in `temps`). With no file inputs, one spec-only part.
pub(crate) fn build_custom_requests<'a>(
    cli: &Cli,
    registry: &'a VendorRegistry,
    adapter: Option<&'a dyn OrderFormat>,
    available: &Availability,
    temps: &mut TempExports,
) -> Result<(&'a dyn OrderFormat, Vec<CustomFabRequest>), Fail> {
    let mut specs = Vec::new();
    for raw in &cli.files {
        specs.push(parse_file_arg(raw).map_err(Fail::Usage)?);
    }
    if let Some(dir) = &cli.dir {
        specs.extend(scan_dir(dir, &dir_extensions(adapter, cli.process)).map_err(Fail::Usage)?);
    }
    if let Some(manifest) = &cli.manifest {
        specs.extend(read_manifest(manifest).map_err(Fail::Usage)?);
    }
    if let Some(input) = &cli.input {
        if !specs.is_empty() {
            return Err(Fail::Usage("cannot specify both `--file`/`--dir`/`--manifest` and a positional file argument".to_owned()));
        }
        specs.push(PartSpec { path: input.clone(), origin: "positional file".to_owned(), ..PartSpec::default() });
    }
    if specs.len() > 1 && cli.part_name.is_some() {
        return Err(Fail::Usage("--name names a single part; with several parts use manifest `name` fields (default: each file's stem)".to_owned()));
    }
    if let Some(missing) = specs.iter().find(|s| !s.path.is_file()) {
        return Err(Fail::Usage(format!("CAD/Ink file does not exist: {} ({})", missing.path.display(), missing.origin)));
    }

    let single = specs.len() <= 1;
    let names = unique_names(if specs.is_empty() {
        vec![cli.part_name.clone().unwrap_or_else(|| "custom-part".to_owned())]
    } else {
        specs
            .iter()
            .map(|s| {
                s.name
                    .clone()
                    .or_else(|| cli.part_name.clone())
                    .unwrap_or_else(|| s.path.file_stem().map_or_else(|| "custom-part".to_owned(), |n| n.to_string_lossy().into_owned()))
            })
            .collect()
    });
    let specs = if specs.is_empty() { vec![None] } else { specs.into_iter().map(Some).collect() };

    // A direct quote has one vendor. Resolve manifest overrides before exporting any CAD.
    let adapter = if let Some(shop) = adapter {
        shop
    } else {
        let mut selected = None;
        for spec in &specs {
            let bends = spec.as_ref().and_then(|s| s.bends).or(cli.bends).unwrap_or(0);
            let process = spec.as_ref().and_then(|s| s.process).or(cli.process).unwrap_or_else(|| sheet_process(bends));
            let material = spec.as_ref().and_then(|s| s.material.as_deref()).or(cli.material.as_deref()).unwrap_or_default();
            let shop = registry
                .resolve_custom_for_material(process, material, available)
                .ok_or_else(|| Fail::Usage(format!("no configured vendor for {} in {material:?}", process.as_str())))?;
            if selected.replace(shop).is_some_and(|other| other.id() != shop.id()) {
                return Err(Fail::Usage("These parts need different vendors. Split the batch or specify one --vendor for every part.".to_owned()));
            }
        }
        selected.expect("at least one part")
    };
    let requests = specs
        .into_iter()
        .zip(names)
        .map(|(spec, part_name)| {
            let spec = spec.as_ref();
            let mut thickness_mm = spec.and_then(|s| s.thickness_mm).or(cli.thickness_mm);
            let mut dims_mm = spec.and_then(|s| s.dims_mm).or(cli.dims_mm);
            let mut formed_envelope = false;
            let ink = spec.filter(|s| has_ext(&s.path, &["ink"]));
            let expected = spec.and_then(|s| s.bends).or(cli.bends);
            let explicit = spec.and_then(|s| s.process).or(cli.process);
            let oshcut = adapter.id() == "oshcut_mcp";
            // Choose STEP before exporting. Even with an explicit gauge, slicing the
            // folded body's middle would send a cross-section as a flat part.
            let measured = if let Some(s) = ink
                && cli.live
                && oshcut
            {
                let part = measured_sheet_part(&s.path, cli.bom_opts.target.as_deref(), true)?;
                if !part.as_ref().is_some_and(|p| p.body_target_name().is_some() && (p.is_flat_sheet_part() || p.bend_count.or(expected).is_some_and(|n| n > 0))) {
                    return Err(Fail::Usage(format!("{part_name}: cannot confirm one flat or bent sheet. Select a sheet body with `--target` or supply an exported CAD file.")));
                }
                part
            } else {
                None
            };
            let native_bends = measured.as_ref().and_then(|p| p.bend_count.or_else(|| p.is_flat_sheet_part().then_some(0)));
            if let (Some(count), Some(design)) = (expected, native_bends)
                && count != design
            {
                return Err(Fail::Usage(format!("{part_name}: expected {count} bends but the Ink model has {design}; check the target and bend count")));
            }
            let bends = native_bends.or(expected).unwrap_or(0);
            let process = resolve_process(adapter, explicit, bends)?;
            let material = match spec.and_then(|s| s.material.clone()).or_else(|| cli.material.clone()) {
                Some(m) => m,

                None if single => return Err(Fail::Usage("specify --material <MAT> (or --sku <SKU> for COTS storefront quote)".to_owned())),
                None => {
                    return Err(Fail::Usage(format!("{} has no material; set `material` in the manifest or pass --material <MAT>", spec.map_or("part", |s| s.origin.as_str()))));
                }
            };
            let cad_file = match spec {
                Some(s) if ink.is_some() => {
                    let ext = if process.is_print() {
                        "stl"
                    } else if adapter.id() == "fabworks_mcp" || bends > 0 || measured.as_ref().and_then(MachinedPart::dxf_axis).is_none() {
                        "step"
                    } else {
                        "dxf"
                    };
                    Some(export_ink_part(cli, adapter, &s.path, &part_name, ext, measured.as_ref(), temps)?)
                }
                Some(s) => Some(s.path.clone()),
                None => None,
            };
            // No stated gauge: measure the model, so a 0.250" plate is never quoted as the vendor's first sheet.
            if let Some(s) = spec
                && thickness_mm.is_none()
                && dims_mm.is_none()
                && matches!(process, CustomProcessKind::LaserCut | CustomProcessKind::SheetMetal)
            {
                if ink.is_some() {
                    let sheet = if oshcut { measured } else { measured_sheet_part(&s.path, cli.bom_opts.target.as_deref(), false)? };
                    if let Some(part) = sheet {
                        thickness_mm = part.quote_sheet_thickness_mm();
                        let (envelope, formed) = CustomFabRequest::measured_envelope(&part, thickness_mm);
                        dims_mm = thickness_mm.map(|_| envelope);
                        formed_envelope = formed;
                    }
                } else if bends == 0
                    && has_ext(&s.path, &["step", "stp"])
                    && let Ok(size) = step_bounds_size_mm(&s.path)
                {
                    thickness_mm = flat_sheet_thickness_mm(size);
                    dims_mm = thickness_mm.map(|_| size);
                }
            }
            Ok(CustomFabRequest {
                line_id: part_name.clone(),
                part_name,
                process: Some(process),
                material,
                quantity: spec.and_then(|s| s.qty).unwrap_or(cli.qty),
                envelope_mm: dims_mm.unwrap_or([0.0, 0.0, thickness_mm.unwrap_or(0.0)]),
                formed_envelope,
                thickness_mm,
                bend_count: bends,
                min_hole_diameter_mm: cli.min_hole_mm,
                min_hole_to_edge_mm: cli.min_edge_mm,
                min_bridge_mm: cli.min_bridge_mm,
                services: spec.and_then(|s| s.services.clone()).unwrap_or_else(|| cli.services.clone()),
                cad_file,
                color: spec.and_then(|s| s.color.clone()).or_else(|| cli.color.clone()),
                solid_volume_mm3: None,
                make_file: None,
            })
        })
        .collect::<Result<Vec<_>, Fail>>()?;
    Ok((adapter, requests))
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The one sheet / laser part `ink bom` finds in an `.ink` model (the `--target` body when named),
/// or `None` when there is none or several to choose between.
fn measured_sheet_part(ink: &Path, target: Option<&str>, require_single: bool) -> Result<Option<MachinedPart>, Fail> {
    let opts = BomInvokeOptions { target: target.map(str::to_owned), skip_volume: true, no_bench: true, ..BomInvokeOptions::default() };
    let bom = if require_single {
        load_or_extract_bom(ink, &opts).map_err(Fail::Run)?
    } else {
        let Some(bom) = extract_bom_if_available(ink, &opts).map_err(Fail::Run)? else { return Ok(None) };
        bom
    };
    if require_single && (bom.total_placed_instances > 1 || bom.cnc_laser.len() > 1) {
        return Err(Fail::Usage("Select one sheet body with `--target`, or use `ink buy plan` to quote an assembly.".to_owned()));
    }
    let mut sheets: Vec<MachinedPart> = bom.cnc_laser.into_iter().filter(|p| p.process.is_sheet_or_laser()).collect();
    if let Some(t) = target
        && sheets.len() > 1
    {
        sheets.retain(|p| p.body_target_name() == Some(t) || p.name == t);
    }
    Ok(if sheets.len() == 1 { sheets.pop() } else { None })
}

/// Export an `.ink` part to a temp STEP (Fabworks or bent sheet), DXF (flat laser), or STL
/// (3D print) for live Rung 4 upload.
fn export_ink_part(
    cli: &Cli,
    adapter: &dyn OrderFormat,
    path: &Path,
    part_name: &str,
    ext: &str,
    measured: Option<&MachinedPart>,
    temps: &mut TempExports,
) -> Result<PathBuf, Fail> {
    if !(cli.live && adapter.rung() == Rung::Rung4) {
        return Err(Fail::Usage(
            "passing an `.ink` file directly is supported only with `--live` on Rung 4 adapters (e.g. `oshcut`, `slant3d`, `fabworks`); otherwise export DXF/STEP/STL first and pass it with `--file`."
                .to_owned(),
        ));
    }
    let out = temp_export_path(part_name, temps.0.len(), ext);
    temps.0.push(out.clone());
    if ext == "step" {
        // `ink step export` writes a sibling `<out>-receipt.json`; clean it up on drop too.
        let mut receipt = out.as_os_str().to_os_string();
        receipt.push("-receipt.json");
        temps.0.push(PathBuf::from(receipt));
    }
    // BOM dimensions are body-local. A placed instance can have a different thin axis.
    let target = measured.and_then(MachinedPart::body_target_name).or(cli.bom_opts.target.as_deref());
    let axis = measured.and_then(MachinedPart::dxf_axis);
    if ext == "dxf" { export_ink_slice_to_dxf(path, target, axis, &out) } else { export_ink_to_cad(path, target, ext, &out) }.map_err(Fail::Run)?;
    Ok(out)
}
