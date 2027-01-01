//! Tool and service access: `tool-access`, `service-access`.

use ink_verify::fastener::FastenerKind;
use ink_verify::scene::{FastenerDrive, PlacedPart};
use ink_verify::tool_access::{
    DEFAULT_INSERTION_LENGTH_MM, HexKeyArm, ServiceAccessRequest, SquareDrive, SwingDirection, ToolAccessRequest, ToolAccessResult, ToolSpec, check_service_access,
    check_tool_access, check_tool_access_batch, engagement_point_on_part, insertion_request_for_part,
};
use ink_verify_cli::CheckVerdict;
use ink_verify_cli::args::Args;
use ink_verify_cli::output::{Out, to_value};
use serde_json::json;

pub(crate) fn cmd_tool_access(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let spec_path = args.one("spec")?;
    let all_fasteners = args.flag("all-fasteners");
    let straight = args.flag("straight");
    if spec_path.is_some() && ["part", "tool", "axis", "point", "all-fasteners", "straight"].iter().any(|f| args.flag(f)) {
        return Err("--spec cannot be combined with --part, --all-fasteners, --tool, --axis, --point, or --straight; edit the spec JSON or omit --spec".into());
    }
    if all_fasteners && args.flag("part") {
        return Err("--all-fasteners cannot be combined with --part".into());
    }
    if all_fasteners && args.flag("point") {
        return Err("--all-fasteners cannot be combined with --point".into());
    }
    let tool_raw = args.one("tool")?;
    let explicit_tool = match tool_raw {
        Some(t) if t.eq_ignore_ascii_case("auto") => None,
        Some(t) => Some(parse_tool_spec(t)?),
        None => None,
    };
    // A driver goes in straight as it is, so naming one with --straight asks for that driver, handle and all.
    let straight = match &explicit_tool {
        Some(ToolSpec::Screwdriver(_)) => false,
        Some(_) if straight => {
            return Err(
                "--straight is for a driver, which goes in along the screw: use --tool hex-driver:<af>, phillips:<0|1|2>, pozidriv:<0-4> or torx:<size>, or no --tool to take it from each screw"
                    .into(),
            );
        }
        _ => straight,
    };
    let axis = args.axis("axis")?;
    let point = args.vec3("point")?;
    let swing = args.one("swing")?.map(parse_swing).transpose()?;
    let installed_override = args.flag("installed").then(|| args.list("installed"));
    let ignore_parts = args.list("ignore");
    let handle_clock_deg = args.f64("clock")?;
    let drive_phase_deg = args.f64("drive-phase")?;
    let min_clearance = args.f64("min-clearance")?;
    let precision = args.precision_opt()?;
    let mut scene = args.load_scene(file)?;
    if all_fasteners {
        scene = scene.with_drawn_fasteners();
    }
    let installed_override = installed_override.map(|names| scene.expand_part_set(&names)).transpose()?;
    let ignore_parts = scene.expand_part_set(&ignore_parts)?;
    let scene = scene;

    let apply_common = |req: &mut ToolAccessRequest| {
        if let Some(inst) = &installed_override {
            req.installed_parts = Some(inst.clone());
        }
        req.ignore_parts.extend(ignore_parts.iter().cloned());
        if let Some(c) = handle_clock_deg {
            req.handle_clock_deg = Some(c);
        }
        if let Some(p) = drive_phase_deg {
            req.drive_phase_deg = Some(p);
        }
        if let Some(s) = swing {
            req.swing = s;
        }
        if let Some(c) = min_clearance {
            req.min_clearance_mm = c;
        }
        if let Some(p) = precision {
            req.precision = p;
        }
    };

    let build_for_part = |pid: usize, custom_point: Option<[f64; 3]>| -> Result<ToolAccessRequest, String> {
        if straight {
            let (mut req, _) = insertion_request_for_part(&scene, pid, axis, custom_point, DEFAULT_INSERTION_LENGTH_MM)?;
            apply_common(&mut req);
            return Ok(req);
        }
        let p = &scene.parts[pid];
        let mut tool = match &explicit_tool {
            Some(t) => t.clone(),
            None => infer_fastener_tool(p).ok_or_else(|| match p.tool_drive() {
                Some(FastenerDrive::Unsupported) => "Unsupported drive type, units or size. Supply --tool explicitly.".into(),
                Some(_) => "No matching tool preset for the recorded drive. Supply --tool or --spec.".into(),
                None => format!("No recorded drive or recognizable tool for '{}'. Supply --tool explicitly.", p.name),
            })?,
        };
        let r = p.pose.r;
        let local_z = [r[0][2], r[1][2], r[2][2]];
        let part_axis = axis.unwrap_or(local_z);
        // Explicit axes can be scaled or differ by rotation roundoff.
        let [dx, dy, dz] = p.pose.inv_apply_vec(part_axis);
        let aligned = axis.is_none() || (dz > 0.0 && dx.hypot(dy) <= 8.0 * f64::EPSILON * dz);
        let drive = if aligned && custom_point.is_none() { p.drive } else { None };
        let pt = match (drive, &mut tool) {
            // The lower face meets the flange or bearing face. A dome or
            // nylon insert above the flats is not a wrench seat.
            (Some(FastenerDrive::ExternalHex { mm, base: Some(base) }), ToolSpec::OpenEndWrench(w)) if w.af_mm == mm => {
                w.engagement_depth_mm = 0.0;
                p.pose.apply_point(base)
            }
            (Some(FastenerDrive::HexSocket { mm, floor: Some([x, y, z]) }), ToolSpec::HexLKey(key)) if key.af_mm == mm => {
                // Seat the tip on the floor and measure withdrawal from the mouth.
                let mouth = engagement_point_on_part(&scene, &p.name, part_axis)?;
                let top = p.pose.inv_apply_point(mouth)[2];
                let engaged_arm = match key.engaged_arm {
                    HexKeyArm::Short => key.short_arm_mm,
                    HexKeyArm::Long => key.long_arm_mm,
                };
                if top <= z || top - z >= engaged_arm - 0.5 * mm {
                    return Err(format!("invalid insertion depth for the key on '{}'", p.name));
                }
                key.engagement_depth_mm = top - z;
                p.pose.apply_point([x, y, top])
            }
            (
                Some(
                    FastenerDrive::Phillips { floor: Some([x, y, _]), .. }
                    | FastenerDrive::Pozidriv { floor: Some([x, y, _]), .. }
                    | FastenerDrive::Torx { floor: Some([x, y, _]), .. },
                ),
                ToolSpec::Screwdriver(_),
            ) => {
                let mouth = engagement_point_on_part(&scene, &p.name, part_axis)?;
                p.pose.apply_point([x, y, p.pose.inv_apply_point(mouth)[2]])
            }
            (Some(FastenerDrive::HexSocket { floor: Some([x, y, z]), .. }), ToolSpec::Screwdriver(driver)) => {
                let mouth = engagement_point_on_part(&scene, &p.name, part_axis)?;
                let top = p.pose.inv_apply_point(mouth)[2];
                if top > z && top - z < driver.shaft_len_mm {
                    driver.engagement_depth_mm = top - z;
                }
                p.pose.apply_point([x, y, top])
            }
            (_, ToolSpec::HexLKey(key)) if key.engagement_depth_mm == 0.0 => {
                return Err(format!("the inch key on '{}' needs the socket frame and screw axis, or a --spec with insertion depth", p.name));
            }
            _ => match custom_point {
                Some(pt) => pt,
                None => engagement_point_on_part(&scene, &p.name, part_axis)?,
            },
        };
        let mut req = ToolAccessRequest::new(p.name.clone(), tool, pt, part_axis);
        apply_common(&mut req);
        Ok(req)
    };

    // The target itself is excluded from the sweep. Even a recorded tool
    // size is not a geometric check of the socket or wrench engagement.
    let source = |r: &ToolAccessResult| {
        if explicit_tool.is_some() || spec_path.is_some() {
            "explicit"
        } else {
            match scene.find_part(&r.target_part).map(|pid| &scene.parts[pid]) {
                Ok(p) if p.drive.is_some() => "catalog",
                Ok(p) if p.tool_drive().is_some() => "inferred_from_record",
                _ => "inferred_from_name",
            }
        }
    };
    let receipt = |r: &ToolAccessResult| {
        let mut value = to_value(r);
        value["tool_source"] = json!(source(r));
        value["drive_engagement"] = json!("unverified");
        value
    };

    // Batch mode: `--all-fasteners` or multiple `--part` entries evaluated in parallel on one loaded scene.
    let part_list = scene.parts_like(args.list("part"))?;
    if all_fasteners || part_list.len() > 1 {
        if part_list.len() > 1 && point.is_some() {
            return Err("--point cannot be used with multiple --part targets".into());
        }
        let target_pids: Vec<usize> = if all_fasteners {
            let found: Vec<usize> = scene.parts.iter().enumerate().filter(|(_, p)| is_fastener_part(p)).map(|(i, _)| i).collect();
            if found.is_empty() {
                let mut open = vec!["no fastener it knows is here: name a part and its tool with --part NAME --tool TOOL to ask about that one".to_string()];
                open.extend(scene.unread().map(|name| format!("{name}, which is called a fastener and is not drawn as one it can read")));
                let verdict = if open.len() > 1 { CheckVerdict::Incomplete } else { CheckVerdict::NothingToCheck };
                return out.emit_open("tool-access", verdict, &open, json!({ "n_checked": 0, "results": [] }), || format!("tool-access [batch]: {}", verdict.word()));
            }
            found
        } else {
            part_list.iter().map(|raw| scene.find_part(raw)).collect::<Result<Vec<_>, _>>()?
        };
        let t0 = std::time::Instant::now();
        let mut reqs = Vec::new();
        let mut skipped = Vec::new();
        if all_fasteners {
            // One it knows by its name is asked all the same.
            let known = |name: &&str| scene.find_part(name).is_ok_and(|k| is_fastener_part(&scene.parts[k]));
            skipped.extend(
                scene.unread().filter(|name| !known(name)).map(|name| json!({"target_part": name, "reason": "It is called a fastener and is not drawn as one that can be read."})),
            );
        }
        for pid in target_pids {
            match build_for_part(pid, None) {
                Ok(req) => reqs.push(req),
                Err(reason) if all_fasteners => skipped.push(json!({"target_part": scene.parts[pid].name, "reason": reason})),
                Err(reason) => return Err(reason),
            }
        }
        let results = check_tool_access_batch(&scene, &reqs)?;
        let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let n_passed = results.iter().filter(|r| r.passed).count();
        let n_failed = results.len() - n_passed;
        let passed = n_failed == 0 && skipped.is_empty();
        let verdict = match (n_failed, skipped.is_empty()) {
            (1.., _) => CheckVerdict::Failed,
            (0, false) => CheckVerdict::Incomplete,
            (0, true) => CheckVerdict::Passed,
        };
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
        let open: Vec<String> = skipped.iter().map(|s| format!("{}: {}", text(&s["target_part"]), text(&s["reason"]))).collect();
        let body = json!({
            "mode": if all_fasteners { "all_fasteners" } else { "batch" },
            "n_checked": results.len(),
            "n_passed": n_passed,
            "n_failed": n_failed,
            "wall_ms": wall_ms,
            "skipped": skipped,
            "n_skipped": skipped.len(),
            "results": results.iter().map(receipt).collect::<Vec<_>>(),
        });
        return out.emit_open("tool-access", verdict, &open, body, || {
            let failed = || results.iter().filter(|r| !r.passed);
            let head = if passed {
                "ACCESSIBLE"
            } else if skipped.is_empty() && failed().all(|r| r.blocked_by.is_some()) {
                "BLOCKED"
            } else {
                "NOT PROVEN"
            };
            let mut s = format!("tool-access [batch]: {head} — {n_passed}/{} tool paths clear ({wall_ms:.1} ms). Drive engagement unverified.", results.len());
            for skip in &skipped {
                s += &format!("\n  SKIPPED {} — {}", skip["target_part"], skip["reason"]);
            }
            for r in &results {
                if let Some(from) = source(r).strip_prefix("inferred_from_") {
                    s += &format!("\n  {} tool inferred from {from}", r.target_part);
                }
            }
            for r in failed() {
                s += &format!("\n  {} [{} | {}]: {}", access_verdict(r), r.target_part, r.tool_label, r.reason);
            }
            s
        });
    }

    let req = match spec_path {
        Some(sp) => {
            let raw = std::fs::read_to_string(sp).map_err(|e| format!("read '{sp}': {e}"))?;
            let mut req = serde_json::from_str::<ToolAccessRequest>(&raw).map_err(|e| format!("parse tool-access spec '{sp}': {e}"))?;
            if installed_override.is_none() {
                req.installed_parts = req.installed_parts.as_deref().map(|names| scene.expand_part_set(names)).transpose()?;
            }
            req.ignore_parts = scene.expand_part_set(&req.ignore_parts)?;
            apply_common(&mut req);
            req
        }
        None => {
            let part = part_list.first().ok_or("tool-access needs --part NAME, --all-fasteners, or --spec REQ.json")?;
            let pid = scene.find_part(part)?;
            build_for_part(pid, point)?
        }
    };

    let res = check_tool_access(&scene, &req)?;
    let indexed_hint = !res.passed && req.handle_clock_deg.is_none() && req.drive_phase_deg.is_some() && matches!(req.tool, ToolSpec::HexLKey(_) | ToolSpec::OpenEndWrench(_));
    out.emit_open("tool-access", res.passed, &[], receipt(&res), || {
        let mut msg = format!("tool-access [{} | {}]: {} — {} ({:.1} ms)", res.target_part, res.tool_label, access_verdict(&res), res.reason, res.wall_ms);
        msg += &format!(" Tool source {}. Drive engagement unverified.", source(&res));
        if indexed_hint {
            msg += " (hint: --drive-phase pinned 60° hex increments; omit --drive-phase to search 24 clock angles or pass --clock DEG)";
        }
        msg
    })
}

/// A tool that was stopped names what stopped it; one whose proof ran out (an unresolved sweep)
/// names nothing and was not shown to be blocked. One that does not fit the drive was never tried.
fn access_verdict(r: &ToolAccessResult) -> &'static str {
    match (r.passed, &r.blocked_by) {
        (true, _) => "ACCESSIBLE",
        (false, Some(_)) => "BLOCKED",
        (false, None) if r.stage_failed.is_none() => "WRONG TOOL",
        (false, None) => "NOT PROVEN",
    }
}

fn has_token(hay: &str, tok: &str) -> bool {
    hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == tok)
}

fn is_non_driven_hardware(hay: &str) -> bool {
    const PREFIXES: &[&str] = &["iso7089", "iso7090", "iso7092", "iso7093", "din127", "din9021", "din6797", "din6798", "hnta"];
    const TOKENS: &[&str] = &["washer", "tnut", "insert", "dowel", "circlip", "eclip", "pin"];
    PREFIXES.iter().any(|k| hay.contains(k)) || hay.contains("t-nut") || hay.contains("e-clip") || TOKENS.iter().any(|t| has_token(hay, t))
}

fn unsupported_drive_family(hay: &str) -> bool {
    ["iso7045", "iso7046", "iso14580", "iso14581", "iso14583"].iter().any(|family| hay.contains(family))
}

fn is_fastener_part(p: &PlacedPart) -> bool {
    if let Some(spec) = &p.fastener {
        return spec.kind != FastenerKind::Washer;
    }
    if p.tool_drive().is_some() {
        return true;
    }
    let leaf = p.name.rsplit('/').next().unwrap_or(&p.name);
    let hay = format!("{} {}", p.catalog_name.as_deref().unwrap_or(""), leaf).to_ascii_lowercase();
    if unsupported_drive_family(&hay) {
        return true;
    }
    if is_non_driven_hardware(&hay) {
        return false;
    }
    if p.source_file.as_deref().is_some_and(|f| f.replace('\\', "/").contains("/fastener/")) {
        return true;
    }
    [
        "iso4762", "iso7380", "iso10642", "din7984", "din912", "iso4032", "iso4026", "iso4027", "iso4028", "iso4029", "iso4014", "iso4017", "din931", "din933", "din985", "shcs",
        "bhcs", "fhcs", "screw", "bolt", "iso4035", "iso7040", "iso4161", "iso4162", "din6921", "din6923", "din1587", "din439b", "din6334", "din7991", "din934",
    ]
    .iter()
    .any(|k| hay.contains(k))
}

/// Use the recorded drive, including on supplier SKUs without a thread in their name.
fn infer_fastener_tool(p: &PlacedPart) -> Option<ToolSpec> {
    if let Some(drive) = p.tool_drive() {
        return match drive {
            FastenerDrive::ExternalHex { mm, .. } => ToolSpec::open_end_wrench(mm).ok(),
            // Inch keys have no default depth. They require the seat above.
            FastenerDrive::HexSocket { mm, floor } => ToolSpec::hex_key_metric(mm).ok().or_else(|| floor.and_then(|_| ToolSpec::hex_key_inch(mm, 0.0))),
            FastenerDrive::Phillips { size, .. } => ToolSpec::phillips(size).ok(),
            FastenerDrive::Pozidriv { size, .. } => ToolSpec::pozidriv(size).ok(),
            FastenerDrive::Torx { size, .. } => ToolSpec::torx(size).ok(),
            FastenerDrive::Unsupported => None,
        };
    }
    let cat = p.catalog_name.as_deref().unwrap_or("").to_ascii_lowercase();
    let leaf = p.name.rsplit('/').next().unwrap_or(&p.name).to_ascii_lowercase();
    let hay = format!("{cat} {leaf}");
    if is_non_driven_hardware(&hay) || unsupported_drive_family(&hay) {
        return None;
    }
    let thread_mm = extract_metric_thread_mm(&cat).or_else(|| extract_metric_thread_mm(&leaf))?;
    tool_for_thread(&hay, thread_mm)
}

fn tool_for_thread(hay: &str, thread_mm: f64) -> Option<ToolSpec> {
    let across_flats = |sizes: &[(f64, f64)]| sizes.iter().find_map(|&(nominal, width)| ((thread_mm - nominal).abs() < 0.05).then_some(width));
    let has = |names: &[&str]| names.iter().any(|k| hay.contains(k));
    match FastenerDrive::external_hex(hay, thread_mm) {
        Some(FastenerDrive::ExternalHex { mm, .. }) => return ToolSpec::open_end_wrench(mm).ok(),
        Some(_) => return None,
        None => {}
    }
    let af = if has(&["iso4026", "iso4027", "iso4028", "iso4029", "set-screw", "setscrew"]) {
        across_flats(&[(3.0, 1.5), (4.0, 2.0), (5.0, 2.5), (6.0, 3.0), (8.0, 4.0), (10.0, 5.0)])
    } else if has(&["din7984", "din7991", "iso7380", "iso10642", "bhcs", "fhcs"]) {
        let m10 = if has(&["din7984"]) { 7.0 } else { 6.0 };
        across_flats(&[(3.0, 2.0), (4.0, 2.5), (5.0, 3.0), (6.0, 4.0), (8.0, 5.0), (10.0, m10), (12.0, 8.0)])
    } else {
        across_flats(&ink_verify::tool_access::tools::CAP_SCREW_KEYS)
    }?;
    ToolSpec::hex_key_metric(af).ok()
}

fn extract_metric_thread_mm(hay: &str) -> Option<f64> {
    let bytes = hay.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'm' {
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let rest = &hay[i + 1..];
        let num_len = rest.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
        if num_len == 0 {
            continue;
        }
        let after = rest.as_bytes().get(num_len).copied();
        if let Some(b) = after {
            if b == b'x' {
                if !rest.as_bytes().get(num_len + 1).is_some_and(u8::is_ascii_digit) {
                    continue;
                }
            } else if b.is_ascii_alphabetic() {
                continue;
            }
        }
        if let Ok(d) = rest[..num_len].parse::<f64>()
            && (1.5..=16.0).contains(&d)
        {
            return Some(d);
        }
    }
    None
}

pub(crate) fn cmd_service_access(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let spec_path = args.one("spec")?;
    if spec_path.is_some() && args.flag("part") {
        return Err("--spec cannot be combined with --part; edit target_part in the spec JSON or omit --spec".into());
    }
    let ignore_pairs = args
        .all("ignore-pair")
        .iter()
        .map(|raw| match raw.split_once(':') {
            Some((a, b)) if !a.trim().is_empty() && !b.trim().is_empty() => Ok((a.trim().to_string(), b.trim().to_string())),
            _ => Err(format!("invalid --ignore-pair '{raw}'; expected PART_A:PART_B")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let dirs = args.axes("dir")?;
    let max_removals = args.usize("max-removals")?;
    let scene = args.load_scene(file)?;

    let mut req = match spec_path {
        Some(sp) => {
            let raw = std::fs::read_to_string(sp).map_err(|e| format!("read '{sp}': {e}"))?;
            serde_json::from_str::<ServiceAccessRequest>(&raw).map_err(|e| format!("parse service-access spec '{sp}': {e}"))?
        }
        None => ServiceAccessRequest::new(args.one("part")?.ok_or("service-access needs --part NAME (or --spec REQ.json)")?.to_string()),
    };
    req.fixed_base_parts.extend(scene.parts_like(args.list("fixed"))?);
    req.ignore_parts.extend(scene.parts_like(args.list("ignore"))?);
    req.ignore_pairs.extend(ignore_pairs);
    if !dirs.is_empty() {
        req.directions = Some(dirs);
    }
    if let Some(m) = max_removals {
        req.max_removals = m;
    }
    if let Some(c) = args.f64("min-clearance")? {
        req.min_clearance_mm = c;
    }
    if let Some(p) = args.precision_opt()? {
        req.precision = p;
    }

    let res = check_service_access(&scene, &req)?;
    let alone = res.serviceable && scene.parts.len() < 2;
    let verdict = if alone { CheckVerdict::NothingToCheck } else { res.serviceable.into() };
    let open = if alone { vec!["no other part is here to be in the way of it".to_string()] } else { Vec::new() };
    out.emit_open("service-access", verdict, &open, to_value(&res), || {
        let mut s = format!("service-access [{}]: {} — {} ({:.1} ms)\n", res.target_part, if res.serviceable { "SERVICEABLE" } else { "UNSERVICEABLE" }, res.reason, res.wall_ms);
        for (i, step) in res.removal_order.iter().enumerate() {
            s += &format!(
                "  remove {:>2}: {:<28} dir=({:.2}, {:.2}, {:.2}) ({:.1} mm)\n",
                i + 1,
                step.part,
                step.direction[0],
                step.direction[1],
                step.direction[2],
                step.travel_mm
            );
        }
        s
    })
}

fn parse_swing(s: &str) -> Result<SwingDirection, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "either" => Ok(SwingDirection::Either),
        "ccw" => Ok(SwingDirection::Ccw),
        "cw" => Ok(SwingDirection::Cw),
        "both" => Ok(SwingDirection::Both),
        other => Err(format!("unknown --swing '{other}'; expected either, ccw, cw, or both")),
    }
}

fn parse_num(s: &str, what: &str) -> Result<f64, String> {
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("invalid {what} '{s}' in --tool")),
    }
}

fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> &'a str {
    if s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix) { &s[prefix.len()..] } else { s }
}

fn parse_tool_spec(raw: &str) -> Result<ToolSpec, String> {
    let parts: Vec<&str> = raw.split(':').collect();
    let size = |prefix: &str, what: &str| -> Result<u8, String> { strip_prefix_ascii_ci(parts[1], prefix).parse().map_err(|_| format!("invalid {what} size '{}'", parts[1])) };
    match (parts[0].to_ascii_lowercase().as_str(), parts.len()) {
        ("hex", 2) => ToolSpec::hex_key_metric(parse_num(parts[1], "hex af_mm")?),
        ("hex-cap", 2) => ToolSpec::hex_key_for_cap_screw(parse_num(strip_prefix_ascii_ci(parts[1], "m"), "hex-cap thread_mm")?),
        ("hex-driver", 2) => ToolSpec::hex_driver_metric(parse_num(parts[1], "hex-driver af_mm")?),
        ("hex-driver-cap", 2) => ToolSpec::hex_driver_for_cap_screw(parse_num(strip_prefix_ascii_ci(parts[1], "m"), "hex-driver-cap thread_mm")?),
        ("ball-hex", 2) => ToolSpec::hex_key_ball_end_metric(parse_num(parts[1], "ball-hex af_mm")?),
        ("phillips", 2) => ToolSpec::phillips(size("ph", "phillips")?),
        ("pozidriv", 2) => ToolSpec::pozidriv(size("pz", "pozidriv")?),
        ("torx", 2) => ToolSpec::torx(size("t", "torx")?),
        ("ratchet", 3) => {
            let drive = match parts[1] {
                "1/4" | "quarter" => SquareDrive::Quarter,
                "3/8" | "three-eighths" => SquareDrive::ThreeEighths,
                other => return Err(format!("unknown ratchet drive '{other}'; expected 1/4 or 3/8")),
            };
            ToolSpec::socket_ratchet(drive, parse_num(parts[2], "ratchet af_mm")?)
        }
        ("wrench", 2) => ToolSpec::open_end_wrench(parse_num(parts[1], "wrench af_mm")?),
        ("wrench-flip", 2) => ToolSpec::open_end_wrench_flip(parse_num(parts[1], "wrench-flip af_mm")?),
        ("pinch", 2 | 3) => {
            let clear = parts.get(2).map(|c| parse_num(c, "pinch clearance_mm")).transpose()?.unwrap_or(2.0);
            Ok(ToolSpec::finger_pinch(parse_num(parts[1], "pinch width_mm")?, clear))
        }
        _ => Err(format!(
            "invalid --tool '{raw}'; expected hex:<af>, hex-cap:<M>, hex-driver:<af>, hex-driver-cap:<M>, ball-hex:<af>, phillips:<0|1|2>, pozidriv:<0-4>, torx:<size>, ratchet:<1/4|3/8>:<af>, wrench:<af>, wrench-flip:<af>, or pinch:<width>[:<clear>]"
        )),
    }
}

#[test]
fn automatic_tools_follow_the_fastener_family_and_thread_size() {
    for (family, af) in [("iso4162", 13.0), ("din6921", 15.0), ("iso4017", 16.0), ("din6334", 17.0)] {
        assert_eq!(tool_for_thread(family, 10.0), Some(ToolSpec::open_end_wrench(af).unwrap()));
    }
    assert_eq!(tool_for_thread("din7984", 10.0), Some(ToolSpec::hex_key_metric(7.0).unwrap()));
    assert_eq!(tool_for_thread("iso4032 set-screw", 4.0), Some(ToolSpec::open_end_wrench(7.0).unwrap()));
    assert_eq!(tool_for_thread("iso4026 bhcs", 4.0), Some(ToolSpec::hex_key_metric(2.0).unwrap()));
    assert_eq!(tool_for_thread("iso7380", 4.0), Some(ToolSpec::hex_key_metric(2.5).unwrap()));
    for thread in [2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0] {
        assert_eq!(tool_for_thread("iso4762", thread), Some(ToolSpec::hex_key_for_cap_screw(thread).unwrap()));
    }
    assert_eq!(tool_for_thread("shcs", 1.6), Some(ToolSpec::hex_key_metric(1.5).unwrap()));
    assert_eq!(tool_for_thread("shcs", 12.04), Some(ToolSpec::hex_key_metric(10.0).unwrap()));
    assert_eq!(tool_for_thread("shcs", 12.06), None);
    assert_eq!(tool_for_thread("set-screw", 2.0), None);
    assert_eq!(tool_for_thread("hex-nut", 10.0), None);
}
