//! Use the proof's placements and parameter values. No CLI dispatch, exports or live quotes.
use ink::lang::Item;
use ink_cli::{Evidence, Making, Probe, meshes::Session};
use ink_verify::dfm::{DfmOptions, DfmSeverity, Machining, PrintTech, ProcessKind, check_dfm};
use ink_verify::fastener_fit::{FastenerFitDiagnostic, FastenerFitReport};
use ink_verify::scene::{AssemblyScene, PartRole};
use ink_verify::swept::check_swept_physical;
use ink_verify::types::{PrecisionPreset, SweptOptions, SweptPath};
use serde_json::json;

pub(super) fn screw_pull_limits(doc: &mut ink::lang::Doc, ctx: &ink::eval::Ctx, top: &str, screws: &[&str]) -> Result<Vec<ink_cli::ScrewPullLimit>, String> {
    let is_subassembly = doc.default_target_name().is_some_and(|d| d != top);
    AssemblyScene::with_fasteners_for(doc, top, ctx, |scene, items| Ok(ink_verify::fastener_fit::screw_pull_limits(scene, items, screws, is_subassembly)))
}

/// The one line between what fails a proof and what it only reports: a fault no builder can talk away.
/// A screw nothing holds, or its insert, one with under two thirds of a nut's thread or of what the model states, or run into the
/// bottom of its hole, one a driver cannot get near, a head sinking radially into solid material, and a bearing whose measured
/// seat play or interference exceeds its limit. Floating heads (jack screws, travel stops, tooth washers), tight counterbores,
/// washers, unseated standalone bearings, and a workpiece resting on a shallow tray locating peg stay open for review.
fn fails_a_proof(d: &FastenerFitDiagnostic, report: &FastenerFitReport, scene: &AssemblyScene) -> bool {
    match d.code.as_str() {
        "fastener_bottomed_out" | "fastener_thread_pitch_mismatch" | "heat_set_loose" | "heat_set_metal" | "heat_set_hole" | "heat_set_blocked" | "bearing_seat_interference" => {
            true
        }
        // Undersized counterbore/wall clash reports measured bore diameter < head OD; floating heads report air gap > limit.
        "fastener_unseated_head" => d.measured < d.limit,
        "bearing_loose_seat" => loose_bearing_fails_proof(d, report, scene),
        // A stand-in the design does not make may be drawn without its threads, and be what holds the screw.
        "fastener_short_engagement" if d.measured == 0.0 => {
            let screw = scene.parts.iter().find(|p| p.name == d.part);
            !screw.is_some_and(|s| scene.parts.iter().any(|p| p.role == PartRole::Reference && p.world_aabb.intersect(&s.world_aabb).is_some()))
        }
        "fastener_short_engagement" if d.severity != DfmSeverity::Error => false,
        "fastener_short_engagement" | "fastener_tool_blocked" => d.measured < d.limit * 2.0 / 3.0,
        _ => false,
    }
}

/// Whether a `bearing_loose_seat` error is backed by a continuous zero-tunneling swept proof that the
/// bearing can shift radially past its play limit through the entire seat (so stepped lands or relieved
/// bores between the three sampled planes never raise a false No). Unhoused, axially free bearings (such
/// as workpieces resting on feeder-tray pegs of any height) and missing shafts stay soft.
fn loose_bearing_fails_proof(d: &FastenerFitDiagnostic, report: &FastenerFitReport, scene: &AssemblyScene) -> bool {
    let Some(mate_name) = d.mate.as_deref() else { return false };
    let Some(b) = report.bearings.iter().find(|b| b.part == d.part) else { return false };
    let housing_side = b.housing_parts.iter().any(|h| h == mate_name);
    if housing_side {
        if b.housing_radial_gap_mm.is_none() {
            return false;
        }
    } else if b.shaft_part.as_deref() != Some(mate_name) || b.shaft_radial_gap_mm.is_none() || (b.housing_part.is_none() && !b.axially_located) {
        return false;
    }
    let Some(brg) = scene.parts.iter().find(|p| p.name == d.part) else { return false };
    // `fastener_fit` places the witness on the race at -r_bore * dir (shaft) or +r_od * dir (housing).
    let local_w = brg.pose.inverse().apply_point(d.location_mm);
    let sign = if housing_side { 1.0 } else { -1.0 };
    let radial = [sign * local_w[0], sign * local_w[1], 0.0];
    let len = (radial[0] * radial[0] + radial[1] * radial[1]).sqrt();
    if !(len > 1e-6) {
        return false;
    }
    let direction = brg.pose.apply_vec([radial[0] / len, radial[1] / len, 0.0]);
    let tol = PrecisionPreset::Fine.tol_mm();
    if !(d.measured > d.limit + 0.5 * tol) {
        return false;
    }
    let travel_mm = (d.limit + tol).min(0.5 * (d.limit + d.measured));
    let same_unit = |p: &ink_verify::scene::PlacedPart| {
        fn parent(n: &str) -> Option<&str> {
            n.rsplit_once('/').map(|(a, _)| a)
        }
        brg.is_catalog && p.is_catalog && p.bearing.is_none() && brg.catalog_name.is_some() && brg.catalog_name == p.catalog_name && parent(&brg.name) == parent(&p.name)
    };
    let reach = brg.world_aabb.expand(travel_mm + 0.05);
    let opposite_race = |name: &str| {
        if housing_side { b.shaft_part.as_deref() == Some(name) } else { b.housing_parts.iter().any(|h| h == name) }
    };
    let mut obstacles: Vec<String> = scene
        .parts
        .iter()
        .filter(|p| p.name != d.part && p.role != PartRole::Reference && !same_unit(p) && !opposite_race(&p.name) && p.world_aabb.intersect(&reach).is_some())
        .map(|p| p.name.clone())
        .collect();
    if !obstacles.iter().any(|n| n == mate_name) {
        obstacles.push(mate_name.to_string());
    }
    let path = SweptPath::Linear { direction, travel_mm };
    let opts = SweptOptions { min_clearance_mm: 0.0, precision: PrecisionPreset::Fine, sliding_parts: Vec::new(), at_time_s: scene.ctx.t };
    check_swept_physical(scene, std::slice::from_ref(&d.part), Some(&obstacles), &path, &opts).is_ok_and(|r| r.passed)
}

/// Does it leave a proof open, if it does not fail it: a fault, what could not be measured, and a thread weaker than its screw.
fn opens(d: &FastenerFitDiagnostic) -> bool {
    d.severity == DfmSeverity::Error || d.not_known() || (d.severity == DfmSeverity::Warning && d.code == "fastener_short_engagement")
}

/// The process check on `items`, each asked by name as `ink verify dfm --part` asks, so none is passed over.
fn making(how: Making<'_>, s: &mut Session, items: &[Item]) -> Result<Evidence, String> {
    if items.is_empty() {
        return Ok(Evidence::NotApplicable(Vec::new()));
    }
    let process = ProcessKind::parse(how.process)?;
    let mut opts = DfmOptions { process, parts: Some(items.iter().map(|it| it.label.clone()).collect()), ..Default::default() };
    opts.cnc.machining = Machining::of_fabrication(how.process);
    // A mesh file is sliced for filament, whatever its part states.
    opts.print.technology = PrintTech::of_fabrication(how.process).or(how.as_placed.then_some(PrintTech::Fdm));
    opts.print.any_side_up = !how.as_placed;
    opts.sheet.min_bend_radius_mm = how.min_bend_radius;
    opts.print.nozzle_mm = how.bead_width;
    opts.print.max_overhang_deg = how.max_overhang.unwrap_or(opts.print.max_overhang_deg);
    // The mesh's advice takes 0 for no bridge at all: the least span there is.
    opts.print.max_bridge_mm = how.max_bridge.map_or(opts.print.max_bridge_mm, |mm| mm.max(1e-3));
    let report = AssemblyScene::with_items(&mut s.doc, items, &s.ctx, |scene| check_dfm(scene, &opts))??;
    let findings: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity != DfmSeverity::Info)
        .map(|d| json!({"part":d.part,"fails":d.severity == DfmSeverity::Error && !d.unresolved(),"code":d.code,"measured":d.measured,"limit":d.limit,"unit":d.unit,"at":d.location_mm,"rule":d.rule,"detail":d.message,"fix":d.fix_hint}))
        .collect();
    let turned: Vec<_> = report.diagnostics.iter().filter(|d| d.code.ends_with("_print_side")).map(|d| json!({"part":d.part,"detail":d.message,"fix":d.fix_hint})).collect();
    let mut details = json!({"checked":report.n_parts_checked,"errors":report.n_errors,"warnings":report.n_warnings,"findings":findings,
        "all":format!("ink verify dfm {} --process {}", s.path.as_deref().unwrap_or(std::path::Path::new("FILE")).display(), how.process)});
    if !turned.is_empty() {
        details["printed_on_another_side"] = json!(turned);
    }
    Ok(match report.verdict() {
        ink_verify::CheckVerdict::Passed => Evidence::Passed(details),
        ink_verify::CheckVerdict::Failed => Evidence::Failed(details),
        ink_verify::CheckVerdict::Incomplete => Evidence::Incomplete(details),
        ink_verify::CheckVerdict::NothingToCheck => Evidence::NotApplicable(Vec::new()),
    })
}

pub(super) fn probe(which: Probe, s: &mut Session, items: &[Item]) -> Result<Evidence, String> {
    match which {
        Probe::Making(how) => making(how, s, items),
        Probe::Fasteners { target, all } => AssemblyScene::with_fasteners(&mut s.doc, target, items, &s.ctx, |scene| {
            let report = ink_verify::fastener_fit::check_fastener_fit(scene, &Default::default())?;
            if report.verdict == ink_verify::CheckVerdict::NothingToCheck {
                return Ok(Evidence::NotApplicable(report.not_checked));
            }
            // One finding of each kind says what is wrong. The command lists them all.
            let mut findings = Vec::<serde_json::Value>::new();
            for d in report.diagnostics.iter().filter(|d| opens(d)) {
                let fails = fails_a_proof(d, &report, scene);
                match findings.iter_mut().find(|f| f["code"] == d.code && f["fails"] == fails) {
                    Some(f) => f["count"] = json!(f["count"].as_u64().unwrap() + 1),
                    None => findings.push(json!({"fails":fails,"code":d.code,"count":1,"part":d.part,"mate":d.mate,"detail":d.message,"fix":d.fix_hint})),
                }
            }
            // A yes that rests on an estimate, each with its figure, the weakest first.
            let mut estimates: Vec<_> = report.diagnostics.iter().filter(|d| d.is_estimate()).collect();
            estimates.sort_by(|a, b| a.measured.total_cmp(&b.measured));
            let estimates: Vec<_> = estimates.into_iter().map(|d| json!({"part":d.part,"mate":d.mate,"detail":d.message,"code":d.code})).collect();
            findings.sort_by_key(|f| f["fails"] != true);
            let failed = findings.first().is_some_and(|f| f["fails"] == true);
            let mut details = json!({"screws":report.n_fasteners_checked,"washers":report.n_washers_checked,"inserts":report.n_inserts_checked,"bearings":report.n_bearings_checked,"warnings":report.n_warnings,"not_checked":report.not_checked,
                "findings":findings,"all":all});
            if !estimates.is_empty() {
                details["by_estimate"] = json!(estimates);
            }
            Ok(if failed {
                Evidence::Failed(details)
            } else if report.verdict == ink_verify::CheckVerdict::Passed && details["findings"].as_array().is_some_and(Vec::is_empty) {
                Evidence::Passed(details)
            } else {
                Evidence::Incomplete(details)
            })
        }),
        Probe::Retention => {
            let mut report = AssemblyScene::with_items(&mut s.doc, items, &s.ctx, ink_verify::spatial::retention::check_loaded_retention)??;
            let incomplete = !report.not_checked.is_empty();
            report.not_checked.append(&mut report.skipped);
            let mut details = json!({"checked":report.checked, "warnings":report.findings.len(), "findings":report.findings, "not_checked":report.not_checked});
            Ok(if !report.findings.is_empty() || incomplete {
                Evidence::Incomplete(details)
            } else if report.checked == 0 && report.not_checked.is_empty() {
                details["not_checked"] = json!(["No loaded support or guide identified. Check how the parts are held."]);
                Evidence::Incomplete(details)
            } else {
                Evidence::Passed(details)
            })
        }
        Probe::Attachments => {
            let audit = AssemblyScene::inspect_attachments(&mut s.doc, items, &s.ctx)?;
            if audit.findings.is_empty() {
                return Ok(Evidence::NotApplicable(Vec::new()));
            }
            let details = json!({"reason":if audit.unknown > 0 {"unproved_joints"} else {"nominal_pose"},"at_time":audit.at_time_s,"checked":audit.findings.len(),"unknown":audit.unknown,
                "findings":audit.findings.iter().filter(|f| f.status == "unknown").take(8).collect::<Vec<_>>()});
            Ok(if audit.unknown > 0 { Evidence::Incomplete(details) } else { Evidence::Passed(details) })
        }
        Probe::Sourcing(target) => {
            let path = s.path.as_deref().ok_or("Missing design path")?;
            let bom: ink_bom_schema::BomReport = ink_bom::extract::from_design(path, &s.doc, &s.ctx, target, items)?;
            if ink::stop::reached() {
                return Err("Stopped after inventory".into());
            }
            let ctx = ink_buy::adapter::AdapterContext::offline();
            let summary = ink_buy::plan_from_bom(&bom, &ink_buy::default_registry(), &ctx).summary;
            let reason = if summary.preflight_failures > 0 {
                "preflight_failed"
            } else if bom.total_line_items == 0 {
                "empty_inventory"
            } else if !summary.order_complete {
                "order_incomplete"
            } else if !summary.ready_to_procure {
                "procurement_hold"
            } else {
                "offline_preflight"
            };
            let details = json!({"reason":reason,"lines":bom.total_line_items,"order_complete":summary.order_complete,"ready_to_order":summary.ready_to_order,"ready_to_procure":summary.ready_to_procure,
                "preflight_failures":summary.preflight_failures,"preflight_warnings":summary.preflight_warnings,"hold":summary.procurement_hold()});
            Ok(if summary.preflight_failures > 0 {
                Evidence::Failed(details)
            } else if !summary.order_complete || !summary.ready_to_procure || bom.total_line_items == 0 {
                Evidence::Incomplete(details)
            } else {
                Evidence::Passed(details)
            })
        }
    }
}

#[test]
fn a_proof_probes_the_screws_readiness_all_three_and_none_reloads_the_model() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    ink_cli::set_readiness_probe(|which, s, items| {
        let index = CALLS.fetch_add(1, Ordering::SeqCst);
        if index == 1 {
            let path = s.path.as_ref().unwrap();
            std::fs::remove_file(path).unwrap();
            assert!(s.doc.parsed_forms(path).is_some());
        }
        assert!(matches!((index, &which), (0 | 1, Probe::Fasteners { .. }) | (2, Probe::Attachments) | (3, Probe::Sourcing(None))));
        probe(which, s, items)
    });
    let file = std::env::temp_dir().join(format!("ink-readiness-{}.ink", std::process::id()));
    std::fs::write(&file, r#"(import "std") (body pin (shape (sphere 1)) (attr process "fdm"))"#).unwrap();
    for (stage, requested, calls) in [("edit", false, 0), ("proof", false, 1), ("proof", true, 4)] {
        let mut args = vec!["check".into(), file.to_string_lossy().into_owned(), "--stage".into(), stage.into()];
        if requested {
            args.push("--readiness".into());
        }
        // As in the MCP worker, each request owns its deadline.
        ink::lang::command::set_call_limit(0.);
        ink::stop::reset();
        let (text, ok) = ink_cli::printed(&args, &|| false);
        assert!(ok, "{text}");
        assert_eq!(CALLS.load(Ordering::SeqCst), calls, "{text}");
        if requested {
            let out: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(out["checks"]["sourcing"]["lines"], 1, "{out}");
            assert_eq!(out["coverage"]["attachments"]["state"], "not_applicable");
            assert_eq!(out["checks"]["bom"]["made_by"], json!(["3d-print"]));
        }
    }
}
