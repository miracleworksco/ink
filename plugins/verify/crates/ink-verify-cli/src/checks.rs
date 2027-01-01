//! What is asked of a design as it stands: retention, walls, the joints' evidence, a page of clashes, and a manifest.

use ink_verify::interfere;
use ink_verify::manifest::{VerifyReport, load_manifest, load_manifest_scene, run_manifest_on_scene};
use ink_verify::scene::PartRole;
use ink_verify::spatial::retention::{DEFAULT_LIFT_MM, RetentionOptions, check_retention};
use ink_verify::types::{CheckVerdict, WallOptions};
use ink_verify::wall::check_wall_thickness;
use ink_verify_cli::args::Args;
use ink_verify_cli::output::{Out, blank_report, maybe_report, report_line, to_value, verdict, with};
use serde_json::{Map, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(crate) fn cmd_attachments(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let audit = ink_verify::attachment::inspect(&args.load_scene(file)?);
    let (verdict, none) = match audit.findings.is_empty() {
        true => (CheckVerdict::NothingToCheck, vec!["no thread, seat, captured part or driven load is here to show evidence for".to_string()]),
        false if audit.unknown > 0 => (CheckVerdict::Incomplete, Vec::new()),
        false => (CheckVerdict::Passed, Vec::new()),
    };
    out.emit_open("attachments", verdict, &none, to_value(&audit), || audit.summary())
}

pub(crate) fn cmd_fastener_fit(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let scene = args.load_scene(file)?.with_drawn_fasteners();
    let mut opts = ink_verify::fastener_fit::FastenerFitOptions::default();
    let parts = args.list("part");
    if !parts.is_empty() {
        opts.parts = Some(scene.parts_like(parts)?);
    }
    if let Some(g) = args.f64_min("max-head-gap", 0.0)? {
        opts.max_head_air_gap_mm = g;
    }
    if args.flag("no-tool-access") {
        opts.check_tool_access = false;
    }
    if args.flag("no-washers") {
        opts.check_washers = false;
    }
    if args.flag("no-bearings") {
        opts.check_bearings = false;
    }
    let mut report = ink_verify::fastener_fit::check_fastener_fit(&scene, &opts)?;
    // Only the standalone action needs this reminder. Proof asks both questions.
    if report.n_fasteners_checked > 0 {
        report.not_checked.push("Clashes along the screw, including where the neck meets the hole. Run ink interfere FILE".into());
    }
    let mut body = to_value(&report);
    if report.passed_on_estimates() {
        body["verdict"] = serde_json::json!("passed_on_estimates");
    }
    out.emit_open("fastener-fit", report.verdict, &report.not_checked, body, || report.plain_text_summary())
}

/// `verify report FILE.ink`: what `ink interfere` answers of it, asked with the options given, drawn as a page.
pub(crate) fn cmd_report(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    if !Path::new(file).is_file() {
        return Err(format!("file not found: {file}"));
    }
    let mut options = Map::new();
    for name in ["target", "param", "t-span", "min-clearance", "accuracy", "keepout-box", "keepout-cyl", "timeout"] {
        if args.flag(name) {
            options.insert(name.into(), args.all(name).into());
        }
    }
    if let Some(t) = args.at_time()? {
        options.insert("t".into(), t.into());
    }
    if args.flag("no-contact-zones") {
        options.insert("no-contact-zones".into(), true.into());
    }
    let answer = interfere::interfere(Path::new(file), &options)?;
    let none = answer["total_pairs"] == 0;
    let verdict = match answer["verdict"].as_str() {
        Some("passed") if none => CheckVerdict::NothingToCheck,
        Some("passed") => CheckVerdict::Passed,
        Some("incomplete") => CheckVerdict::Incomplete,
        _ => CheckVerdict::Failed,
    };
    let found = interfere::findings(&answer);
    // A clash is drawn at the moment it is seen.
    let scene = args.load_scene_at(file, args.at_time()?.or(found.first().and_then(|f| f.t)))?;
    let passed = verdict == CheckVerdict::Passed;
    let extra = maybe_report(args, &[Path::new(file)], &scene, || VerifyReport {
        verdict,
        interfere: Some(answer.clone()),
        ..blank_report(&scene, passed, interfere::problems(&answer), answer["ms"].as_f64().unwrap_or(0.0))
    })?;
    let open = if none { vec!["one part alone has no other to clash with".to_string()] } else { Vec::new() };
    out.emit_open("report", verdict, &open, with(answer.clone(), extra.clone()), || {
        let mut s = format!("ink interfere: {}\n", answer["verdict"].as_str().unwrap_or("?"));
        for p in interfere::problems(&answer) {
            s += &format!("  {p}\n");
        }
        s + &report_line(&extra)
    })
}

pub(crate) fn cmd_retention(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let lift_mm = args.f64_min("lift", 0.0)?.unwrap_or(DEFAULT_LIFT_MM);
    let r = check_retention(&args.load_scene(file)?, &RetentionOptions { lift_mm, ..RetentionOptions::default() })?;
    out.emit_open("retention", r.verdict(), &r.not_checked(), with(to_value(&r), json!({ "problems": r.problems() })), || {
        let floating = if r.floating.is_empty() { String::new() } else { format!(", {} floating", r.floating.len()) };
        let mut s = format!(
            "{}  retention · {} unfastened{floating}, {} resting of {} touching parts in {} groups lifted {} mm ({} fasteners not lifted)\n",
            verdict(r.verdict()),
            r.unfastened.len(),
            r.resting.len(),
            r.n_parts_checked,
            r.n_groups_lifted,
            r.lift_mm,
            r.n_fasteners_skipped
        );
        for l in &r.loaded.findings {
            s += &format!("  unretained  {}\n", l.detail);
        }
        for l in r.unfastened.iter().take(20) {
            s += &format!("  unfastened  {}\n", l.detail);
        }
        for f in r.floating.iter().take(20) {
            s += &format!("  floating  {}\n", f.detail);
        }
        for l in &r.friction {
            s += &format!("  clamped  {}\n", l.detail);
        }
        for l in r.resting.iter().filter(|l| !r.loaded.findings.iter().any(|f| f.part == l.part)).take(5) {
            s += &format!("  resting  {}\n", l.detail);
        }
        if !r.held_by_wire.is_empty() {
            s += &format!("  loose, held only by a wire  {}\n", r.held_by_wire.join(", "));
        }
        let more = r.unfastened.len().saturating_sub(20) + r.floating.len().saturating_sub(20) + r.resting.len().saturating_sub(5);
        if more > 0 {
            s += &format!("  … {more} more (use --json)\n");
        }
        s
    })
}

pub(crate) fn cmd_wall(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let scene = args.load_scene(file)?;
    let mut opts = WallOptions { min_wall_mm: args.f64_min("min-wall", 0.0)?, precision: args.precision()?, at_time_s: scene.ctx.t, ..Default::default() };
    if let Some(n) = args.usize("samples")? {
        if n == 0 {
            return Err("--samples must be >= 1".into());
        }
        opts.n_samples = n;
    }
    if let Some(d) = args.f64("max-opening-deg")? {
        if !(0.0..=90.0).contains(&d) {
            return Err("--max-opening-deg must be within 0..=90".into());
        }
        opts.max_opening_deg = d;
    }
    // Measured like any other part, but not made here: say so rather than drop them.
    // As in DFM, a catalog file can itself be the part under test. Only
    // leave catalog geometry out when there is a custom part to check.
    let has_custom = scene.parts.iter().any(|p| p.role == PartRole::Make && !p.is_catalog);
    let not_made = |i: usize| {
        let p = &scene.parts[i];
        match p.role {
            PartRole::Reference => Some("reference"),
            PartRole::Bought => Some("bought"),
            PartRole::Make if has_custom && p.is_catalog => Some("catalog"),
            PartRole::Make => None,
        }
    };
    // One instance per unique shape unless a part is named: copies share a wall profile. A part made
    // here is measured beside a copy of its shape that is not, whichever comes first: only its row gates.
    let named = args.one("part")?;
    let targets: Vec<usize> = match named {
        Some(p) => scene.parts_like(vec![p.to_string()])?.iter().map(|p| scene.find_part(p)).collect::<Result<_, _>>()?,
        None => {
            let mut seen = std::collections::HashSet::new();
            scene.parts.iter().filter(|p| seen.insert((p.shape_id, not_made(p.id).is_some()))).map(|p| p.id).collect()
        }
    };
    let t0 = Instant::now();
    let results = targets.iter().map(|&i| check_wall_thickness(&scene, i, &opts)).collect::<Result<Vec<_>, _>>()?;
    // A wall this design cannot change (a bearing's shield) fails its own row, and the gate
    // only where that part was asked for by name: as DFM leaves such parts out by default.
    let (mut problems, mut open) = (Vec::new(), Vec::new());
    if let Some(limit) = opts.min_wall_mm {
        let mut applicable = results.iter().zip(&targets).filter(|&(_, &i)| named.is_some() || not_made(i).is_none()).peekable();
        if applicable.peek().is_none() {
            open.push("no part is made here to hold to --min-wall: name one with --part to ask it all the same".to_string());
        }
        for (w, _) in applicable {
            if w.n_valid_hits == 0 || w.passed.is_none() {
                open.push(format!("{}: no wall of it could be measured", w.part));
                continue;
            }
            if w.passed == Some(false) {
                problems.push(format!("[wall] {}: thinnest {:.4} mm < {:.4} mm", w.part, w.thinnest_measured_mm, limit));
            }
        }
    }
    if opts.min_wall_mm.is_none() {
        open.push("whether any wall is thick enough: no limit was given, by --min-wall MM".into());
    }
    let answer = match () {
        _ if !problems.is_empty() => CheckVerdict::Failed,
        _ if open.is_empty() => CheckVerdict::Passed,
        _ if opts.min_wall_mm.is_none() => CheckVerdict::NothingToCheck,
        _ => CheckVerdict::Incomplete,
    };
    let passed = answer == CheckVerdict::Passed;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let roles: Vec<_> = targets.iter().filter_map(|&i| not_made(i).map(|why| json!({ "part": scene.parts[i].name, "role": why }))).collect();
    let extra =
        maybe_report(args, &[Path::new(file)], &scene, || VerifyReport { wall_results: results.clone(), verdict: answer, ..blank_report(&scene, passed, problems.clone(), ms) })?;
    let body = with(json!({ "n_parts": results.len(), "results": results, "problems": problems, "not_made": roles, "wall_ms": ms }), extra.clone());
    out.emit_open("wall", answer, &open, body, || {
        let word = if opts.min_wall_mm.is_none() { "MEASURED" } else { verdict(answer) };
        let mut s = format!("{word}  wall X-ray · {} part(s) · {ms:.1} ms\n", results.len());
        for problem in &problems {
            s += &format!("  {problem}\n");
        }
        for (w, &i) in results.iter().zip(&targets) {
            let role = not_made(i).map_or_else(String::new, |why| format!(" · {why}, not made here"));
            let feature = if w.thin_spots.first().is_some_and(|s| s.flat_lip) { " flat lip" } else { "" };
            let flags: Vec<String> = w.dfm_flags.iter().map(|f| to_value(f).as_str().unwrap_or("?").to_string()).collect();
            s += &format!(
                "  {:<5} {:<36} thinnest{feature} {} · p05 {} · median {} · {}/{} rays{}{role}\n",
                match w.passed {
                    Some(true) => "PASS",
                    Some(false) => "FAIL",
                    None => "-",
                },
                w.part,
                if w.thinnest_measured_mm.is_finite() { format!("{:.4} mm", w.thinnest_measured_mm) } else { "—".into() },
                if w.p05_mm.is_finite() { format!("{:.3}", w.p05_mm) } else { "—".into() },
                if w.median_mm.is_finite() { format!("{:.3}", w.median_mm) } else { "—".into() },
                w.n_valid_hits,
                w.n_rays,
                if flags.is_empty() { String::new() } else { format!(" · {}", flags.join(", ")) }
            );
        }
        s + &report_line(&extra)
    })
}

pub(crate) fn cmd_verify(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [path] = args.positionals(&["manifest.json"])? else { unreachable!() };
    let t0 = Instant::now();
    let path = PathBuf::from(path);
    if !path.is_file() {
        return Err(format!("manifest not found: {}", path.display()));
    }
    let mut manifest = load_manifest(&path)?;
    if let Some(p) = args.precision_opt()? {
        manifest.precision = p;
        manifest.wall.iter_mut().for_each(|w| w.options.precision = p);
    }
    let base_dir = path.parent().unwrap_or(Path::new("."));
    let scene = load_manifest_scene(&manifest, base_dir)?;
    args.note_scene(&scene);
    let mut report = run_manifest_on_scene(&manifest, &scene)?;
    report.total_wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let asm_path = base_dir.join(&manifest.assembly);
    let extra = maybe_report(args, &[path.as_path(), asm_path.as_path()], &scene, || report.clone())?;
    let mut body = with(to_value(&report), extra.clone());
    if !manifest.has_gates() {
        body["code"] = "no_gates".into();
    }
    out.emit_open("verify", report.verdict, &[], body, || {
        let gate = |name: &str, status: Option<bool>, detail: String| match status {
            Some(p) => format!("  {name:<9} {}  {detail}\n", verdict(p)),
            None => format!("  {name:<9} —\n"),
        };
        let word = verdict(report.verdict);
        let mut s = format!("{word}  verify · {} · {} parts · {:.1} ms\n", report.assembly, scene.parts.len(), report.total_wall_ms);
        if let Some(answer) = &report.interfere {
            s += &format!("  interfere {}\n", answer["verdict"].as_str().unwrap_or("?"));
        }
        s += &gate(
            "sequence",
            report.sequence_result.as_ref().map(|r| r.passed),
            report.sequence_result.as_ref().map_or_else(String::new, |r| format!("{} · {} steps", r.status, r.per_step.len())),
        );
        if let Some(seq) = &report.sequence_result {
            for note in &seq.scope_notes {
                s += &format!("            {note}\n");
            }
        }
        let (thin, unjudged) = report.wall_gate_counts();
        let parts = report.wall_results.len();
        s += &gate("wall", (parts > 0).then_some(thin == 0 && unjudged == 0), format!("{parts} part(s), {thin} thin, {unjudged} unjudged"));
        for p in report.problems.iter().take(30) {
            s += &format!("  - {p}\n");
        }
        if report.problems.len() > 30 {
            s += &format!("  … {} more problems (use --json)\n", report.problems.len() - 30);
        }
        s + &report_line(&extra)
    })
}
