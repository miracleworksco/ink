//! `dfm [check]`: multi-process manufacturability checks.

use ink_verify::dfm::{BrakeProfile, DfmOptions, DfmReport, Machining, PrintTech, ProcessKind, SheetMetalDesign, check_dfm, parse_cnc_setups};
use ink_verify::scene::{AssemblyScene, PartRole};
use ink_verify_cli::CheckVerdict;
use ink_verify_cli::args::Args;
use ink_verify_cli::output::{Out, to_value, with};
use serde_json::json;

/// Every option of the command, for the parts made by `process_name`.
fn options(args: &Args, process_name: &str) -> Result<DfmOptions, String> {
    let process = ProcessKind::parse(process_name)?;
    let mut opts = DfmOptions { process, include_cots: args.flag("include-cots"), ..Default::default() };
    opts.print.technology = PrintTech::of_fabrication(process_name);
    opts.cnc.machining = Machining::of_fabrication(process_name);
    let parts = args.list("part");
    if !parts.is_empty() {
        opts.parts = Some(parts);
    }
    opts.material = args.one("material")?.map(str::to_string);
    if let Some(n) = args.usize("samples")? {
        opts.n_samples = n;
    }
    if (args.flag("tech") || args.flag("nozzle") || args.flag("max-overhang") || args.flag("max-bridge") || args.flag("build-dir") || args.flag("min-hole"))
        && process != ProcessKind::Print3d
    {
        return Err("--tech, --nozzle, --max-overhang, --max-bridge, --build-dir and --min-hole are only valid with --process 3d-print".into());
    }
    if (args.flag("thickness") || args.flag("min-bend-radius") || args.flag("brake-profile") || args.flag("sheet-spec")) && process != ProcessKind::SheetMetal {
        return Err("--thickness, --min-bend-radius, --brake-profile and --sheet-spec are only valid with --process sheet-metal".into());
    }
    if let Some(name) = args.one("brake-profile")? {
        opts.sheet.brake_profile = BrakeProfile::parse(name)?;
    }
    if (args.flag("min-draft") || args.flag("pull-dir")) && process != ProcessKind::MoldedPlastic {
        return Err("--min-draft and --pull-dir require --process molded-plastic".into());
    }
    opts.mold.min_draft_deg = args.f64("min-draft")?;
    if let Some(axis) = args.axis("pull-dir")? {
        opts.mold.pull_dir = axis;
    }
    if args.flag("setups") && process != ProcessKind::Cnc {
        return Err("--setups is only valid with --process cnc".into());
    }
    if args.flag("setups") {
        opts.cnc.setups = parse_cnc_setups(args.all("setups"))?;
        opts.cnc.setups_explicit = true;
    }
    if let Some(tech) = args.one("tech")? {
        let tech = PrintTech::of_fabrication(tech).ok_or_else(|| format!("unknown --tech '{tech}', expected fdm, sla, sls or mjf"))?;
        if PrintTech::of_fabrication(process_name).is_some_and(|t| t != tech) {
            return Err(format!("--process {process_name} and --tech {tech:?} name different print technologies"));
        }
        opts.print.technology = Some(tech);
    }
    if let Some(n) = args.f64("nozzle")? {
        opts.print.nozzle_mm = Some(n);
    }
    if let Some(h) = args.f64("min-hole")? {
        opts.print.min_hole_mm = Some(h);
    }
    if let Some(deg) = args.f64("max-overhang")? {
        opts.print.max_overhang_deg = deg;
    }
    if let Some(br) = args.f64("max-bridge")? {
        opts.print.max_bridge_mm = br;
    }
    match args.axis("build-dir")? {
        Some(dir) => {
            opts.print.build_dir = dir;
            opts.print.build_dir_explicit = true;
        }
        None => opts.print.any_side_up = true,
    }
    if let Some(w) = args.f64("min-wall")? {
        match process {
            ProcessKind::Print3d => opts.print.min_wall_mm = Some(w),
            ProcessKind::Cnc => opts.cnc.min_wall_mm = Some(w),
            ProcessKind::MoldedPlastic => opts.mold.min_wall_mm = w,
            ProcessKind::SheetMetal => return Err("--min-wall is not supported for --process sheet-metal; use --thickness MM to override stock thickness".into()),
        }
    }
    if let Some(t) = args.f64("thickness")? {
        opts.sheet.thickness_mm = Some(t);
    }
    if let Some(r) = args.f64("min-bend-radius")? {
        if r <= 0.0 {
            return Err("--min-bend-radius must be positive".into());
        }
        opts.sheet.min_bend_radius_mm = Some(r);
    }
    if let Some(sp) = args.one("sheet-spec")? {
        let raw = std::fs::read_to_string(sp).map_err(|e| format!("read '{sp}': {e}"))?;
        opts.sheet_spec = Some(serde_json::from_str::<SheetMetalDesign>(&raw).map_err(|e| format!("parse sheet-spec '{sp}': {e}"))?);
    }
    Ok(opts)
}

/// The processes the parts themselves state, each with the parts made by it: those named by --part, or every made part.
fn stated(scene: &AssemblyScene, named: &[String], open: &mut Vec<String>) -> Result<Vec<(&'static str, Vec<String>)>, String> {
    let asked = named.iter().map(|n| scene.find_part(n)).collect::<Result<Vec<_>, _>>()?;
    let made = |i: usize| scene.parts[i].role == PartRole::Make && !scene.parts[i].is_catalog;
    let of = if named.is_empty() { (0..scene.parts.len()).filter(|&i| made(i)).collect() } else { asked };
    let mut found: Vec<(&'static str, Vec<String>)> = Vec::new();
    for part in of.into_iter().map(|i| &scene.parts[i]) {
        let Some(process) = part.process.as_deref() else {
            if named.is_empty() {
                continue;
            }
            return Err(format!(
                "{} does not say how it is made. Say it in its body, as (attr process \"fdm\"), or give --process 3d-print|cnc|sheet-metal|molded-plastic",
                part.name
            ));
        };
        let kind = match ProcessKind::parse(process) {
            Ok(kind) => kind,
            Err(why) => {
                open.push(format!("{}: process unchecked. {why}", part.name));
                continue;
            }
        };
        match found.iter_mut().find(|f| f.0 == kind.as_str()) {
            Some(f) => f.1.push(part.name.clone()),
            None => found.push((kind.as_str(), vec![part.name.clone()])),
        }
    }
    Ok(found)
}

pub(crate) fn cmd_dfm(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    // `dfm check <file>` reads like `dfm <file>`.
    let pos: Vec<&str> = args.pos.iter().map(String::as_str).collect();
    let file = match pos.as_slice() {
        [file] | ["check", file] => *file,
        _ => return Err(format!("'dfm' expects [check] <file.ink>, got {} positional argument(s)", pos.len())),
    };
    // Its text says what each report left out itself.
    let left_out = |of: serde_json::Value, left: Vec<String>| with(of, json!({ "not_checked": left }));
    if let Some(process) = args.one("process")? {
        let mut opts = options(args, process)?;
        let scene = args.load_scene(file)?;
        opts.parts = opts.parts.map(|parts| scene.parts_like(parts)).transpose()?;
        let report = check_dfm(&scene, &opts)?;
        return out.emit("dfm", report.verdict(), left_out(to_value(&report), report.not_checked()), || report.plain_text_summary());
    }
    let scene = args.load_scene(file)?;
    let named = scene.parts_like(args.list("part"))?;
    let (mut asked, mut open) = (Vec::new(), Vec::new());
    let mut refused = None;
    let by_process = stated(&scene, &named, &mut open)?;
    if by_process.is_empty() {
        if !open.is_empty() {
            if named.is_empty() {
                let silent = scene.parts.iter().filter(|p| p.role == PartRole::Make && !p.is_catalog && p.process.is_none());
                open.extend(silent.map(|p| format!("{}: no process given. Say how in its body, as (attr process \"fdm\").", p.name)));
            }
            return out.emit_open("dfm", CheckVerdict::Incomplete, &open, json!({"n_parts_checked":0}), || "DFM: INCOMPLETE".into());
        }
        if scene.parts.iter().any(|p| p.role == PartRole::Make && !p.is_catalog) {
            return Err("no part here says how it is made. Say it in its body, as (attr process \"fdm\"), or give --process 3d-print|cnc|sheet-metal|molded-plastic".into());
        }
        let why = "no part is made here: each is bought, or for reference".to_string();
        let verdict = CheckVerdict::NothingToCheck;
        return out.emit_open("dfm", verdict, &[why], json!({ "n_parts_checked": 0 }), || format!("DFM: {}", verdict.word()));
    }
    // A whole-scene report includes its own exclusions. Explicitly named parts have none.
    if named.is_empty() {
        open.clear();
    }
    for (process, parts) in by_process {
        // An option of one process (--build-dir) asks of the parts made by that one.
        match options(args, process) {
            Ok(opts) => asked.push(DfmOptions { parts: if named.is_empty() { None } else { Some(parts) }, ..opts }),
            // A part asked for by name is asked, or the command is refused.
            Err(e) if !named.is_empty() => return Err(format!("{} is made by {process}: {e}", parts.join(", "))),
            Err(e) => {
                open.push(format!("{}, made by {process}: {e}", parts.join(", ")));
                refused = Some(e);
            }
        }
    }
    if asked.is_empty() {
        return Err(refused.unwrap_or_default());
    }
    let reports = asked.iter().map(|opts| check_dfm(&scene, opts)).collect::<Result<Vec<_>, _>>()?;
    // Process-specific questions can remain open in any report. Missing processes repeat.
    let mut left = open.clone();
    for question in reports.iter().flat_map(DfmReport::not_checked) {
        if !left.contains(&question) {
            left.push(question);
        }
    }
    let is = |v: CheckVerdict| reports.iter().any(|r| r.verdict() == v) || v == CheckVerdict::Incomplete && !open.is_empty();
    let worst = [CheckVerdict::Failed, CheckVerdict::Incomplete].into_iter().find(|v| is(*v)).unwrap_or(CheckVerdict::Passed);
    let text = || {
        let each = reports.iter().map(DfmReport::plain_text_summary).chain(open.iter().map(|what| format!("not checked: {what}")));
        let details = each.collect::<Vec<_>>().join("\n");
        if reports[0].verdict() == worst { details } else { format!("DFM: {}\n{details}", worst.word()) }
    };
    if let [report] = reports.as_slice() {
        return out.emit("dfm", worst, left_out(to_value(report), left), text);
    }
    let sum = |of: fn(&DfmReport) -> usize| reports.iter().map(of).sum::<usize>();
    let all = json!({
        "processes": reports.iter().map(|r| r.process.as_str()).collect::<Vec<_>>(),
        "n_parts_checked": sum(|r| r.n_parts_checked),
        "n_errors": sum(|r| r.n_errors),
        "n_warnings": sum(|r| r.n_warnings),
        "reports": reports,
    });
    out.emit("dfm", worst, left_out(all, left), text)
}
