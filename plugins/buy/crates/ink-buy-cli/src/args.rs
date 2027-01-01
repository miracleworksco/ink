//! Command-line flag parsing and usage text for `ink buy`.

use std::ffi::OsString;
use std::path::PathBuf;

use ink_buy::adapter::CustomProcessKind;
use ink_buy::bom::{BomInvokeOptions, BomReport, BuildReportFormat, is_bom_json};

pub(crate) const USAGE: &str = "\
Usage: ink-buy <ACTION> [ARGS...] [OPTIONS]

Actions:
  plan <file.ink|bom.json>     Build a 4-rung Order Packet (read-only, uses the active Shop Profile)
  export <file.ink|bom.json>   Write order-packet.json, order-packet.md, and order-pad CSVs (--out DIR)
  preflight [OPTIONS]          Run vendor DFM/spec preflight (e.g. SendCutSend, SSG MFG) on part specs
  quote [OPTIONS]              Request a vendor quote/cart handoff (COTS SKU or custom fab)
  vendors                      List supported shops, local formats and live capabilities
  help                         Show usage

Common options (each valued option takes --flag value or --flag=value):
  --live                       Request live quotes with your Ink account. May upload CAD and create draft carts. INK_OFFLINE=1 blocks all live options.
  --live-vendor <NAME>         Plan only: enable live calls and CAD uploads for this vendor (repeatable, e.g. oshcut)
  --in-house <PROCESS>         Exclude a workshop process before CAD export (repeatable: fdm, sla, sls, mjf, cnc, sheet-metal, laser-cut)
  --live-catalog               Check prices and stock through Ink Cloud without uploading CAD
  --bom <FILE|->               Read pre-computed `ink bom --json` from FILE or stdin (`-`) instead of evaluating `.ink`
  --refresh                    Request fresh supplier data (live responses are never cached locally)
  --json                       Answer with one JSON document on stdout
  --report <FMT>               md | html — emit a complete self-contained Build Procurement Packet
                               (executive summary, vendor breakdown, harness cut-list, custom-fab schedule)
  --out <DIR>                  Output directory (for `export`; refused by read-only actions)
  --vendor-csv <DIR>           Write per-vendor quick-order CSV carts (DigiKey, Mouser, McMaster-Carr, generic) into DIR (for `export`)
  --bench <PROFILE>            Shop Profile path or id for vendor preference and inventory
  --no-bench                   Skip the Shop Profile, including inventory subtraction
  --param <NAME=VALUE>         Repeatable model override for offline plan/export of an .ink file
  --units <N>                  Scale plan/export for N complete assembly builds (default: a saved BOM's own count, else 1; shares packs, MOQs & bar stock)
  --target <NAME>              Assembly or body to use (must match the target recorded in a saved BOM)
  --at-time <S>                Evaluation time in seconds (must match the time recorded in a saved BOM)
  --pcb <FILE>                 Additional PCB source for an .ink design (repeatable)
  --auto-pcb                   Auto-discover PCB files beside an .ink design
  --skip-volume                Skip exact SDF volume integration in `ink bom`
  --vendor <NAME>              Override automatic process and material routing for supported
                               processes (e.g. oshcut, sendcutsend, slant3d). Required for --sku.

Preflight / Quote options:
  --process <KIND>             Custom process: cnc, sheet-metal, laser-cut, tube-laser, fdm,
                               sla, sls, mjf, multi-print, stamping, injection-molding
                               (default: vendor's first)
  --material <MAT>             Material name or SKU (e.g. '6061-T6 aluminum', 'ALU5052-063', 'PLA')
  --dims <LxWxT>               Part bounding dimensions in mm (e.g. '120x80x3.175')
  --thickness-mm <MM>          Explicit sheet thickness in mm
  --bends <N>                  Expected bends (OSH Cut: measured for native .ink sheets, otherwise 0)
  --min-hole-mm <MM>           Measured minimum hole diameter in mm
  --min-edge-mm <MM>           Measured minimum hole-to-edge distance in mm
  --min-bridge-mm <MM>         Measured minimum bridge/web width in mm
  --service <NAME>             Requested secondary service (repeatable, e.g. deburr, brushed, powder, tapping)
  --file <PATH[:QTY]>          CAD file (.step, .dxf, .stl) or .ink file (auto-exported via INK_BIN);
                               repeat for a multi-part batch, optional :QTY per file
  --dir <DIR>                  Batch every CAD file directly in DIR (sorted by name; .dxf/.step/.stp
                               for sheet/CNC, .stl/.3mf for 3D print)
  --manifest <FILE>            Batch from a JSON array (or {\"parts\": [...]}) of parts with \"file\"
                               (relative to the manifest) and optional \"name\", \"qty\", \"material\",
                               \"thickness_mm\", \"bends\", \"services\", \"color\", \"process\", \"dims\";
                               unset fields use the flags below
  --name <NAME>                Part name (default: file stem, else custom-part; single part only)
  --qty <N>                    Quantity to quote/order (default: 1; per-file default in a batch)
  --color <COLOR>              Filament color for 3D printing, or exact OSH Cut powder name or code
  --sku <SKU>                  COTS SKU (for `quote` on a Rung 1-3 storefront vendor)

  -V, --version                Show version
  -h, --help                   Show usage

Batches (several --file, --dir, or --manifest) go to the vendor as ONE request: OSH Cut and
Fabworks quote every part in one combined cart/quote; other vendors
quote each part separately and say so.

Live requests require an Ink account. Sign in to the desktop app.
For the CLI or local MCP, set INK_CLOUD_API_KEY to an Ink API key.
The local plan needs no account. A price refresh shares ordering numbers, quantities and
pack sizes. Live fabrication can send dimensions, materials and the selected CAD files
to Ink and the selected shop. Review the files and supplier before enabling it.

Safety: `ink buy` NEVER places paid orders or submits payment.
Exit codes: 0 success, 1 domain/preflight/network failure, 2 usage or input error.
";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Plan,
    Export,
    Preflight,
    Quote,
    Vendors,
}

impl Action {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Export => "export",
            Self::Preflight => "preflight",
            Self::Quote => "quote",
            Self::Vendors => "vendors",
        }
    }
}

pub(crate) enum Parsed {
    Help,
    Version,
    Run(Cli),
}

pub(crate) struct Cli {
    pub(crate) action: Action,
    pub(crate) input: Option<PathBuf>,
    pub(crate) bom_input: Option<PathBuf>,
    pub(crate) live: bool,
    pub(crate) in_house: Vec<String>,
    pub(crate) live_catalog: bool,
    pub(crate) live_vendors: Vec<String>,
    pub(crate) refresh: bool,
    pub(crate) json: bool,
    pub(crate) report: Option<BuildReportFormat>,
    pub(crate) out_dir: Option<PathBuf>,
    pub(crate) vendor_csv_dir: Option<PathBuf>,
    pub(crate) bom_opts: BomInvokeOptions,
    /// `--units` as given. Omitted plans the BOM at the build count it was saved for; an explicit
    /// count, even 1, must be that count or scale a 1-unit BOM to it.
    pub(crate) units: Option<usize>,
    pub(crate) vendor: Option<String>,
    pub(crate) material: Option<String>,
    pub(crate) dims_mm: Option<[f64; 3]>,
    pub(crate) thickness_mm: Option<f64>,
    pub(crate) bends: Option<usize>,
    pub(crate) min_hole_mm: Option<f64>,
    pub(crate) min_edge_mm: Option<f64>,
    pub(crate) min_bridge_mm: Option<f64>,
    pub(crate) services: Vec<String>,
    /// Repeatable `--file PATH[:QTY]` (raw, parsed once the filesystem can be checked).
    pub(crate) files: Vec<OsString>,
    pub(crate) dir: Option<PathBuf>,
    pub(crate) manifest: Option<PathBuf>,
    pub(crate) part_name: Option<String>,
    pub(crate) qty: usize,
    pub(crate) color: Option<String>,
    pub(crate) sku: Option<String>,
    pub(crate) process: Option<CustomProcessKind>,
}

impl Cli {
    pub(crate) fn reads_saved_bom(&self) -> bool {
        self.bom_input.is_some() || self.input.as_deref().is_some_and(is_bom_json)
    }

    /// A saved list can confirm an explicit selection, but cannot evaluate a different design.
    pub(crate) fn check_saved_bom(&self, bom: &BomReport) -> Result<(), String> {
        let rerun = |why: String| format!("{why}. Rerun `ink buy {}` on the .ink design with the target, time, parameters and unit count you need.", self.action.as_str());
        if let Some(target) = &self.bom_opts.target
            && bom.target.as_ref() != Some(target)
        {
            let saved = bom.target.as_ref().map_or_else(|| "no explicit target".to_owned(), |name| format!("target {name:?}"));
            return Err(rerun(format!("Requested --target {target:?}, but the saved BOM records {saved}")));
        }
        if let Some(t) = self.bom_opts.at_time_s
            && bom.made_with.as_ref().map(|m| m.t) != Some(t)
        {
            let saved = bom.made_with.as_ref().map_or_else(|| "no evaluation time".to_owned(), |m| format!("{} s", m.t));
            return Err(rerun(format!("Requested --at-time {t}, but the saved BOM records {saved}")));
        }
        if self.bom_opts.auto_pcb || !self.bom_opts.pcb_files.is_empty() {
            return Err(rerun("A saved BOM cannot add or discover boards with --pcb or --auto-pcb".to_owned()));
        }
        Ok(())
    }
}

const COMMON_VALUES: [&str; 13] =
    ["--live-vendor", "--in-house", "--out", "--vendor-csv", "--report", "--bom", "--bench", "--param", "--units", "--target", "--at-time", "--pcb", "--vendor"];
const PART_OPTIONS: [&str; 16] = [
    "--material",
    "--dims",
    "--thickness-mm",
    "--bends",
    "--min-hole-mm",
    "--min-edge-mm",
    "--min-bridge-mm",
    "--service",
    "--file",
    "--dir",
    "--manifest",
    "--name",
    "--qty",
    "--color",
    "--sku",
    "--process",
];

pub(crate) fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, String> {
    let mut args = args.into_iter().peekable();
    let Some(first) = args.next() else {
        return Ok(Parsed::Help);
    };
    let first_str = first.to_string_lossy();
    let action = match first_str.as_ref() {
        "-h" | "--help" | "help" => return Ok(Parsed::Help),
        "-V" | "--version" => return Ok(Parsed::Version),
        "plan" => Action::Plan,
        "export" => Action::Export,
        "preflight" => Action::Preflight,
        "quote" => Action::Quote,
        "vendors" => Action::Vendors,
        other => return Err(format!("unknown action {other:?}; expected one of: plan, export, preflight, quote, vendors, help")),
    };

    let mut cli = Cli {
        action,
        input: None,
        bom_input: None,
        live: false,
        in_house: vec![],
        live_catalog: false,
        live_vendors: Vec::new(),
        refresh: false,
        json: false,
        report: None,
        out_dir: None,
        vendor_csv_dir: None,
        bom_opts: BomInvokeOptions::default(),
        units: None,
        vendor: None,
        material: None,
        dims_mm: None,
        thickness_mm: None,
        bends: None,
        min_hole_mm: None,
        min_edge_mm: None,
        min_bridge_mm: None,
        services: Vec::new(),
        files: Vec::new(),
        dir: None,
        manifest: None,
        part_name: None,
        qty: 1,
        color: None,
        sku: None,
        process: None,
    };

    let mut positional_only = false;
    let mut part_option = None;
    while let Some(arg) = args.next() {
        if positional_only {
            set_input(&mut cli.input, arg)?;
            continue;
        }
        let s = arg.to_string_lossy();
        if s == "--" {
            positional_only = true;
            continue;
        }
        let (flag, inline) = match s.strip_prefix("--").and_then(|rest| rest.split_once('=')) {
            Some((k, v)) => (format!("--{k}"), Some(OsString::from(v))),
            None => (s.into_owned(), None),
        };
        if PART_OPTIONS.contains(&flag.as_str()) {
            part_option = Some(flag.clone());
        } else if inline.is_some() && !COMMON_VALUES.contains(&flag.as_str()) {
            return Err(format!("{flag} takes no value"));
        }
        let mut next_val = |flag_name: &str| -> Result<OsString, String> {
            let val = match inline.clone() {
                Some(v) => v,
                None => args.next().ok_or_else(|| format!("{flag_name} requires a value"))?,
            };
            if val.is_empty() {
                return Err(format!("{flag_name} requires a non-empty value"));
            }
            if inline.is_none() && val.to_string_lossy().starts_with("--") {
                return Err(format!("{flag_name} requires a value, got option {:?}", val));
            }
            Ok(val)
        };

        match flag.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "--live" => cli.live = true,
            "--in-house" if matches!(action, Action::Plan | Action::Export) => {
                let kind = next_val("--in-house")?.to_string_lossy().to_ascii_lowercase();
                if !matches!(kind.as_str(), "fdm" | "sla" | "sls" | "mjf" | "cnc" | "sheet-metal" | "laser-cut") {
                    return Err(format!("unsupported workshop process {kind:?}"));
                }
                cli.in_house.push(kind);
            }
            "--live-vendor" if action == Action::Plan => cli.live_vendors.push(next_val("--live-vendor")?.to_string_lossy().into_owned()),
            "--live-catalog" => cli.live_catalog = true,
            // The desktop app sends this with every live request. Older buyers reject it before contacting shops.
            // Accept it only while `client` is the sole route to a supplier.
            "--via-ink-cloud" => {}
            "--bom" => cli.bom_input = Some(PathBuf::from(next_val("--bom")?)),
            "--refresh" => cli.refresh = true,
            "--json" => cli.json = true,
            "--report" if matches!(action, Action::Plan | Action::Export) => {
                cli.report = Some(BuildReportFormat::parse(&next_val("--report")?.to_string_lossy())?);
            }
            "--report" => return Err(format!("`{}` does not support --report; use `ink buy plan` or `ink buy export`", action.as_str())),
            "--no-bench" => cli.bom_opts.no_bench = true,
            "--auto-pcb" => cli.bom_opts.auto_pcb = true,
            "--skip-volume" => cli.bom_opts.skip_volume = true,
            "--out" => cli.out_dir = Some(PathBuf::from(next_val("--out")?)),
            "--vendor-csv" => cli.vendor_csv_dir = Some(PathBuf::from(next_val("--vendor-csv")?)),
            "--bench" => cli.bom_opts.bench_path = Some(PathBuf::from(next_val("--bench")?)),
            "--param" => cli.bom_opts.params.push(next_val("--param")?.to_string_lossy().into_owned()),
            "--units" if matches!(action, Action::Plan | Action::Export) => {
                let raw = next_val("--units")?.to_string_lossy().into_owned();
                let n = raw.parse::<usize>().map_err(|_| format!("invalid --units {raw:?}"))?;
                let max = ink_buy::bom::MAX_BATCH_UNITS;
                if !(1..=max).contains(&n) {
                    return Err(format!("--units must be from 1 to {max}, got {n}"));
                }
                cli.bom_opts.units = n;
                cli.units = Some(n);
            }
            "--target" => cli.bom_opts.target = Some(next_val("--target")?.to_string_lossy().into_owned()),
            "--at-time" => {
                let raw = next_val("--at-time")?.to_string_lossy().into_owned();
                let t = raw.parse::<f64>().map_err(|_| format!("invalid --at-time {raw:?}"))?;
                if !t.is_finite() {
                    return Err(format!("--at-time must be finite, got {raw:?}"));
                }
                cli.bom_opts.at_time_s = Some(t);
            }
            "--pcb" => cli.bom_opts.pcb_files.push(PathBuf::from(next_val("--pcb")?)),
            "--vendor" => cli.vendor = Some(next_val("--vendor")?.to_string_lossy().into_owned()),
            "--material" => cli.material = Some(next_val("--material")?.to_string_lossy().into_owned()),
            "--dims" => {
                let raw = next_val("--dims")?.to_string_lossy().into_owned();
                cli.dims_mm = Some(parse_dims_mm(&raw)?);
            }
            "--thickness-mm" => cli.thickness_mm = Some(parse_pos_f64("--thickness-mm", &next_val("--thickness-mm")?.to_string_lossy())?),
            "--bends" => {
                let raw = next_val("--bends")?.to_string_lossy().into_owned();
                cli.bends = Some(raw.parse::<usize>().map_err(|_| format!("invalid --bends {raw:?}"))?);
            }
            "--min-hole-mm" => cli.min_hole_mm = Some(parse_pos_f64("--min-hole-mm", &next_val("--min-hole-mm")?.to_string_lossy())?),
            "--min-edge-mm" => cli.min_edge_mm = Some(parse_pos_f64("--min-edge-mm", &next_val("--min-edge-mm")?.to_string_lossy())?),
            "--min-bridge-mm" => cli.min_bridge_mm = Some(parse_pos_f64("--min-bridge-mm", &next_val("--min-bridge-mm")?.to_string_lossy())?),
            "--service" => cli.services.push(next_val("--service")?.to_string_lossy().into_owned()),
            "--file" => cli.files.push(next_val("--file")?),
            "--dir" => cli.dir = Some(PathBuf::from(next_val("--dir")?)),
            "--manifest" => cli.manifest = Some(PathBuf::from(next_val("--manifest")?)),
            "--name" => cli.part_name = Some(next_val("--name")?.to_string_lossy().into_owned()),
            "--qty" => {
                let raw = next_val("--qty")?.to_string_lossy().into_owned();
                let q = raw.parse::<usize>().map_err(|_| format!("invalid --qty {raw:?}"))?;
                if q == 0 {
                    return Err("--qty must be >= 1".to_owned());
                }
                cli.qty = q;
            }
            "--color" => cli.color = Some(next_val("--color")?.to_string_lossy().into_owned()),
            "--sku" => cli.sku = Some(next_val("--sku")?.to_string_lossy().into_owned()),
            "--process" => cli.process = Some(parse_process(&next_val("--process")?.to_string_lossy())?),
            other if other.starts_with('-') => return Err(format!("unknown option {other:?}")),
            _ => set_input(&mut cli.input, arg)?,
        }
    }

    // Enforce read/write separation strictly matching the Ink capability plugin manifest.
    if cli.action != Action::Export && (cli.out_dir.is_some() || cli.vendor_csv_dir.is_some()) {
        return Err(format!("`{}` is read-only and refuses --out and --vendor-csv; use `ink buy export <file> --out <DIR>` to write files", cli.action.as_str()));
    }
    if cli.action == Action::Export && cli.out_dir.is_none() && cli.vendor_csv_dir.is_none() {
        return Err("`export` requires --out <DIR> and/or --vendor-csv <DIR>".to_owned());
    }
    if cli.action == Action::Plan && cli.json && cli.report.is_some() {
        return Err("cannot combine `--json` and `--report` on `plan`; drop `--json` or use `export --out <DIR> --report ... --json`".to_owned());
    }
    if matches!(cli.action, Action::Plan | Action::Export) && cli.input.is_none() && cli.bom_input.is_none() {
        return Err(format!("`{}` requires an <file.ink|bom.json> path or --bom <FILE|->", cli.action.as_str()));
    }
    if cli.input.is_some() && cli.bom_input.is_some() {
        return Err("cannot combine `--bom` with a positional input file".to_owned());
    }
    if cli.bom_opts.no_bench && cli.bom_opts.bench_path.is_some() {
        return Err("Choose --bench to use shop inventory or --no-bench to buy everything.".to_owned());
    }
    if cli.action == Action::Vendors && cli.input.is_some() {
        return Err("`vendors` does not take positional arguments".to_owned());
    }
    if matches!(cli.action, Action::Preflight | Action::Quote) && cli.sku.is_some() && cli.input.is_some() {
        return Err("cannot combine `--sku` with a positional file argument".to_owned());
    }
    let part_list = cli.dir.is_some() || cli.manifest.is_some() || cli.files.len() > 1;
    if part_list && !matches!(cli.action, Action::Preflight | Action::Quote) {
        return Err(format!("`{}` does not take --dir, --manifest, or several --file parts; use `ink buy quote` or `ink buy preflight`", cli.action.as_str()));
    }
    if part_list && cli.sku.is_some() {
        return Err("cannot combine `--sku` with --dir, --manifest, or several --file parts".to_owned());
    }
    if matches!(cli.action, Action::Plan | Action::Export)
        && let Some(flag) = part_option
    {
        let hint = if flag == "--qty" { " Use --units to scale the whole list." } else { "" };
        return Err(format!("{flag} is for `ink buy quote` or `ink buy preflight` and cannot change an assembly order.{hint}"));
    }
    let live = cli.live || cli.live_catalog || !cli.live_vendors.is_empty();
    if live && std::env::var("INK_OFFLINE").is_ok_and(|v| matches!(v.trim(), "1" | "true")) {
        return Err("INK_OFFLINE blocks vendor requests. Remove --live, --live-catalog or --live-vendor to work offline.".to_owned());
    }
    if cli.live && !cli.live_vendors.is_empty() {
        return Err("Use either --live for all shops or --live-vendor for specific shops.".into());
    }
    if cli.live_catalog && !matches!(cli.action, Action::Plan | Action::Export) {
        return Err("--live-catalog is only available for plan and export.".into());
    }
    if cli.live && cli.action == Action::Vendors {
        return Err("The shop directory works offline. Omit --live.".into());
    }
    if !cli.bom_opts.params.is_empty()
        && (!matches!(cli.action, Action::Plan | Action::Export) || live || cli.input.as_ref().and_then(|p| p.extension()).is_none_or(|ext| ext != "ink"))
    {
        return Err("--param requires offline plan/export with an .ink input".to_owned());
    }
    Ok(Parsed::Run(cli))
}

fn set_input(slot: &mut Option<PathBuf>, arg: OsString) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("unexpected extra positional argument {:?}", arg));
    }
    *slot = Some(PathBuf::from(arg));
    Ok(())
}

fn parse_pos_f64(flag: &str, raw: &str) -> Result<f64, String> {
    let val: f64 = raw.parse().map_err(|_| format!("invalid {flag} {raw:?}"))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(format!("{flag} must be a positive number, got {raw:?}"));
    }
    Ok(val)
}

pub(crate) fn parse_process(raw: &str) -> Result<CustomProcessKind, String> {
    let key: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    Ok(match key.as_str() {
        "cnc" | "cncmachining" | "machining" | "mill" | "turn" => CustomProcessKind::CncMachining,
        "sheet" | "sheetmetal" | "bent" => CustomProcessKind::SheetMetal,
        "laser" | "lasercut" => CustomProcessKind::LaserCut,
        "tube" | "tubelaser" => CustomProcessKind::TubeLaser,
        "fdm" | "print" | "3dprint" | "print3dfdm" => CustomProcessKind::Print3dFdm,
        "sla" => CustomProcessKind::Print3dSla,
        "sls" => CustomProcessKind::Print3dSls,
        "mjf" => CustomProcessKind::Print3dMjf,
        "multiprint" | "print3dmulti" => CustomProcessKind::Print3dMulti,
        "stamping" | "metalstamping" => CustomProcessKind::Stamping,
        "injectionmolding" | "molding" | "injection" => CustomProcessKind::InjectionMolding,
        _ => return Err(format!("invalid --process {raw:?}; expected cnc, sheet-metal, laser-cut, tube-laser, fdm, sla, sls, mjf, multi-print, stamping, or injection-molding")),
    })
}

pub(crate) fn parse_dims_mm(raw: &str) -> Result<[f64; 3], String> {
    let parts: Vec<&str> = raw.split(['x', 'X', ',']).map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.len() != 3 {
        return Err(format!("invalid --dims {raw:?}; expected LxWxT in mm (e.g. 120x80x3.175)"));
    }
    Ok([parse_pos_f64("--dims", parts[0])?, parse_pos_f64("--dims", parts[1])?, parse_pos_f64("--dims", parts[2])?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn via_ink_cloud_marks_live_requests_without_enabling_them() {
        let parse = |line: &str| match parse_args(line.split(' ').map(OsString::from)) {
            Ok(Parsed::Run(cli)) => cli,
            Err(e) => panic!("{line}: {e}"),
            _ => panic!("{line}: did not run"),
        };
        let offline = parse("plan a.ink --via-ink-cloud");
        assert!(!offline.live && !offline.live_catalog && offline.live_vendors.is_empty());
        assert!(parse("plan a.ink --via-ink-cloud --live-catalog").live_catalog);
        assert_eq!(parse("plan a.ink --via-ink-cloud --live-vendor=oshcut").live_vendors, ["oshcut"]);
        assert!(parse("export a.ink --out o --via-ink-cloud --live").live);
        // The option is a marker, so a live request without it still works.
        assert!(parse("plan a.ink --live").live);
    }
}
