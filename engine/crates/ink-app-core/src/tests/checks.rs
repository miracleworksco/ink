use super::*;

#[test]
fn ink_check_runs_on_each_model_and_its_results_are_the_checks() {
    use crate::state::{CheckSource, CheckStatus};
    let (mut c, seen) = core("checks");
    checking(&mut c, &seen);
    open(&mut c, "a.ink").unwrap();
    tick_until(&mut c, |c| !c.state.checks.is_empty());
    let got: Vec<(CheckStatus, Option<&str>)> = c.state.checks.iter().map(|x| (x.status, x.subsystem.as_deref())).collect();
    assert_eq!(got, [(CheckStatus::Pass, Some("arm")), (CheckStatus::Fail, Some("intake")), (CheckStatus::Warn, Some("arm"))]);
    assert!(c.state.checks.iter().all(|x| x.source == CheckSource::Model));
    assert_eq!(ask(&mut c, ViewerCall::State).build, BuildStatus::Ok { checks_passed: 1, checks_failed: 1 });
    c.send("check it");
    c.tick(0.016);
    let agents = c.state.checks.iter().filter(|x| x.source == CheckSource::Agent).count();
    assert!(agents > 0);
    assert!(c.show_part("root/arm/beam"));
    assert_eq!(c.state.selection.as_ref().map(|s| s.part_id.as_str()), Some("root/arm/beam"));
    assert!(c.show_part("intake"), "an assembly: framed");
    assert!(!c.show_part("no-such-part"));
    let runs = c.model_checks.finished();
    assert_eq!(runs, 1, "a.ink's run");
    open(&mut c, "b.ink").unwrap();
    assert_eq!(c.state.checks.iter().filter(|x| x.source == CheckSource::Model).count(), 0);
    tick_until(&mut c, |c| c.model_checks.finished() > runs);
    assert_eq!(c.model_checks.finished(), runs + 1, "b.ink's run finished and was taken");
    assert_eq!(c.state.checks.iter().filter(|x| x.source == CheckSource::Model).count(), 0, "nothing to say: no checks, the tab stays hidden");
    assert_eq!(c.state.checks.iter().filter(|x| x.source == CheckSource::Agent).count(), agents);
}

#[test]
fn no_ink_cli_no_checks() {
    let (mut c, _) = core("no-ink");
    assert!(!c.model_checks.enabled());
    open(&mut c, "a.ink").unwrap();
    c.tick(0.016);
    assert!(c.state.checks.is_empty());
}

#[test]
fn a_save_drops_the_checks_and_a_refinement_keeps_them() {
    let (mut c, seen) = core("check-revisions");
    checking(&mut c, &seen);
    open(&mut c, "a.ink").unwrap();
    tick_until(&mut c, |c| model_checks(c) > 0);
    let shown = model_checks(&c);
    let a = c.state.assembly.clone();
    seen.borrow_mut().events.push_back(ViewEvent::Refined(a.clone()));
    c.tick(0.016);
    assert_eq!((model_checks(&c), c.reloads, c.model_checks.finished()), (shown, 0, 1), "nothing saved: nothing checked again");
    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    c.tick(0.016);
    assert_eq!(model_checks(&c), 0, "no check of the last save stays to be clicked");
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a));
    c.tick(0.016);
    tick_until(&mut c, |c| c.model_checks.finished() == 2);
    assert_eq!((model_checks(&c), c.reloads), (shown, 1));
}

#[test]
fn a_check_is_shown_only_where_it_can_be_framed() {
    let (mut c, _) = core("show-part");
    assert!(!c.show_part("root/arm/beam"), "nothing open");
    open(&mut c, "a.ink").unwrap();
    c.view_preset(VpViewPreset::Front);
    assert!(c.show_part("arm/beam"), "the path's end");
    assert_eq!((c.state.selection.as_ref().map(|s| s.part_id.as_str()), c.view), (Some("root/arm/beam"), None));
    assert!(c.show_part("root/arm/beam"), "again: still selected");
    assert_eq!(c.state.selection.as_ref().map(|s| s.part_id.as_str()), Some("root/arm/beam"));
    assert!(c.show_part("intake"), "an assembly: framed, nothing one to select");
    assert_eq!(c.state.selection.as_ref().map(|s| s.part_id.as_str()), Some("root/arm/beam"));
    c.view_preset(VpViewPreset::Top);
    c.select(None);
    let wheel = c.state.assembly.part("root/drivetrain/wheel-1").unwrap().sku.clone();
    let framed_by_view = c.state.assembly.find(&wheel).unwrap().path;
    assert_eq!(framed_by_view, "root/drivetrain");
    assert!(c.show_part(&wheel), "a line: framed by the path its parts share");
    assert!(c.state.selection.is_none(), "four wheels: none selected");
    c.view_preset(VpViewPreset::Top);
    assert!(!c.show_part("no-such-part"));
    assert_eq!(c.view, Some(VpViewPreset::Top), "nothing framed: the view stays");
}

#[test]
fn part_colors_layer_narrow_over_broad_validate_and_apply_checks() {
    use std::collections::BTreeMap;
    let (mut c, seen) = core("part-colors");
    let err = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("arm".into(), [1.0, 0.0, 0.0])])), ..Default::default() }, tx));
    assert!(err.is_err());

    open(&mut c, "a.ink").unwrap();

    let err = ask(&mut c, |tx| {
        ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("arm".into(), [1.0, 0.0, 0.0])])), clear_colors: Some(true), ..Default::default() }, tx)
    });
    assert!(err.is_err());
    assert_eq!(c.colored_part_count(), 0);

    for bad in [[1.5, 0.0, 0.0], [1.00000001, 0.0, 0.0], [-1e-50, 0.5, 0.5], [f64::NAN, 0.0, 0.0]] {
        let err = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("arm".into(), bad)])), ..Default::default() }, tx));
        assert!(err.is_err(), "bad rgb {bad:?} must be rejected");
    }
    let err = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("no-such-part".into(), [0.5, 0.5, 0.5])])), ..Default::default() }, tx));
    assert!(err.is_err());
    assert_eq!(c.colored_part_count(), 0);

    let st = ask(&mut c, |tx| {
        ViewerCall::Inspect(
            InspectRequest {
                part_colors: Some(BTreeMap::from([("arm".into(), [0.2, 0.5, 0.9]), ("root/arm/beam".into(), [0.95, 0.2, 0.15])])),
                forces: Some(true),
                ..Default::default()
            },
            tx,
        )
    })
    .unwrap();
    assert!(st.colored_parts >= 2, "expected whole arm assembly coloured: {st:?}");
    assert!(st.forces.is_some() && !st.forces_shown, "{:?}", st.forces);
    let beam_color = seen.borrow().part_colors.iter().find(|(id, _)| id == "root/arm/beam").map(|(_, rgb)| *rgb);
    let claw_color = seen.borrow().part_colors.iter().find(|(id, _)| id == "root/arm/claw-roller").map(|(_, rgb)| *rgb);
    assert_eq!(beam_color, Some([0.95, 0.2, 0.15]), "specific part must override broad prefix");
    assert_eq!(claw_color, Some([0.2, 0.5, 0.9]), "other arm parts take broad prefix colour");
    assert_eq!(c.part_color_swatches().len(), 2);

    let same_file = c.state.assembly.file.clone();
    c.open_path(&same_file);
    assert_eq!(c.colored_part_count(), 0, "re-opening same file clears stale colours immediately");
    c.tick(0.016);

    let z_asm = assembly::from_labels(&same_file, &["root/z/beam".to_string()], None);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(z_asm));
    c.tick(0.016);
    ask(&mut c, |tx| {
        ViewerCall::Inspect(
            InspectRequest { part_colors: Some(BTreeMap::from([("root/z/beam".into(), [0.1, 0.9, 0.2]), ("z".into(), [0.9, 0.1, 0.1])])), ..Default::default() },
            tx,
        )
    })
    .unwrap();
    let z_beam = seen.borrow().part_colors.iter().find(|(id, _)| id == "root/z/beam").unwrap().1;
    assert_eq!(z_beam, [0.1, 0.9, 0.2], "exact part id must win over 1-part group name");

    ask(&mut c, |tx| {
        ViewerCall::Inspect(
            InspectRequest { part_colors: Some(BTreeMap::from([("root/z/          ".into(), [0.9, 0.1, 0.1]), (" root/z/beam ".into(), [0.1, 0.9, 0.2])])), ..Default::default() },
            tx,
        )
    })
    .unwrap();
    let z_beam_padded = seen.borrow().part_colors.iter().find(|(id, _)| id == "root/z/beam").unwrap().1;
    assert_eq!(z_beam_padded, [0.1, 0.9, 0.2], "padded exact part id must beat padded group prefix");

    let hash_dot_asm = assembly::from_labels(
        &same_file,
        &["root/i#other/plate".to_string(), "root/plate".to_string(), "root/plate.".to_string(), "root/rail/s".to_string(), "root/rail./s".to_string()],
        None,
    );
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(hash_dot_asm));
    c.tick(0.016);
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("root/plate.".into(), [0.2, 0.8, 0.3])])), ..Default::default() }, tx)).unwrap();
    assert_eq!(seen.borrow().part_colors, vec![("root/plate.".into(), [0.2, 0.8, 0.3])], "exact selector `root/plate.` must colour `root/plate.`, not `root/plate`");
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("root/rail.".into(), [0.1, 0.4, 0.9])])), ..Default::default() }, tx)).unwrap();
    assert_eq!(seen.borrow().part_colors, vec![("root/rail./s".into(), [0.1, 0.4, 0.9])], "prefix selector `root/rail.` must colour `root/rail./s`, not `root/rail/s`");
    let err = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("i".into(), [0.9, 0.1, 0.1])])), ..Default::default() }, tx)).unwrap_err();
    assert!(err.to_string().contains("no part or assembly matched"), "{err}");
    assert_eq!(seen.borrow().part_colors, vec![("root/rail./s".into(), [0.1, 0.4, 0.9])], "rejected unmatched selector `i` must leave active overlay intact");

    let nested_root_asm = assembly::from_labels(&same_file, &["root/outer/root/plate.".to_string()], None);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(nested_root_asm));
    c.tick(0.016);
    let err = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { part_colors: Some(BTreeMap::from([("/root/plate.".into(), [0.9, 0.1, 0.1])])), ..Default::default() }, tx))
        .unwrap_err();
    assert!(err.to_string().contains("no part or assembly matched"), "{err}");

    let st = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { clear_colors: Some(true), ..Default::default() }, tx)).unwrap();
    assert_eq!(st.colored_parts, 0);
    assert!(seen.borrow().part_colors.is_empty());
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(assembly::Assembly { file: same_file.clone(), name: "a".into(), ..test_robot() }));
    c.tick(0.016);

    c.set_part_colors(vec![("root/arm/beam".into(), [0.9, 0.2, 0.2]), ("root/intake/roller-1".into(), [0.2, 0.7, 0.4])]);
    assert_eq!(c.colored_part_count(), 2);
    let partial = assembly::from_labels(&same_file, &["root/arm/beam".to_string()], None);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(partial));
    c.tick(0.016);
    assert_eq!(c.colored_part_count(), 1, "reload prunes vanished parts from colour overlay");
    c.select(None);
    c.let_go();
    assert_eq!(c.colored_part_count(), 0, "let_go clears active colour overlay");
}

#[test]
fn check_targets_resolve_exact_body_names_and_assembly_prefixes() {
    use crate::state::CheckTarget;
    use ink_agent::checks::parse_ink_check_output;

    let same_file = PathBuf::from("checks.ink");

    let renamed_asm = assembly::from_parts(
        &same_file,
        &[
            assembly::PlacedPart {
                path: "root/left/renamed".into(),
                body: 1,
                body_name: Some("suspect'variant".into()),
                lo: [0.0; 3],
                hi: [10.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
            assembly::PlacedPart {
                path: "root/right/suspect".into(),
                body: 2,
                body_name: Some("suspect".into()),
                lo: [20.0, 0.0, 0.0],
                hi: [30.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
        ],
        None,
    );
    let parsed = parse_ink_check_output(
        r#"{"ok": true, "bodies": [{"name": "suspect"}, {"name": "suspect'variant"}], "warnings": ["body 'suspect'variant' is not proven bounded"]}"#,
        "",
        true,
    );
    assert_eq!(parsed.results[0].part.as_deref(), Some("suspect'variant"));
    assert_eq!(parsed.results[0].target, CheckTarget::Body);
    let mapped = crate::model_checks::results(&Ok(parsed), &renamed_asm);
    assert_eq!(mapped[0].subsystem.as_deref(), Some("left"), "body warning must map to the body's subsystem, not an unrelated path ending");
    let found = renamed_asm.find_target(mapped[0].part.as_deref().unwrap(), &mapped[0].target).unwrap();
    assert_eq!(found.ids, ["root/left/renamed"]);

    let mass_asm = assembly::from_parts(
        &same_file,
        &[
            assembly::PlacedPart { path: "root/i/s".into(), body: 1, body_name: Some("s".into()), lo: [0.0; 3], hi: [10.0; 3], color: [0.5; 3], ..Default::default() },
            assembly::PlacedPart {
                path: "root/inner".into(),
                body: 2,
                body_name: Some("other".into()),
                lo: [20.0, 0.0, 0.0],
                hi: [30.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
            assembly::PlacedPart {
                path: "root/i#other".into(),
                body: 3,
                body_name: Some("other".into()),
                lo: [40.0, 0.0, 0.0],
                hi: [50.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
        ],
        None,
    );
    let mass_json = r#"{
        "ok": true,
        "warnings": [],
        "bodies": [{"name": "s"}, {"name": "other"}],
        "assemblies": [
            {"name": "root", "instances": [
                {"name": "i", "child": "inner", "kind": "assembly"},
                {"name": "inner", "child": "other", "kind": "body"},
                {"name": "i#other", "child": "other", "kind": "body"}
            ]},
            {"name": "inner", "instances": [
                {"name": "s", "child": "s", "kind": "body"}
            ], "mass": {"published": 10.0, "met": true}}
        ]
    }"#;
    let mass_parsed = parse_ink_check_output(mass_json, "", true);
    assert_eq!(mass_parsed.results[0].target, CheckTarget::Prefixes(vec!["root/i".into()]));
    let mass_mapped = crate::model_checks::results(&Ok(mass_parsed), &mass_asm);
    assert_eq!(mass_mapped[0].subsystem.as_deref(), Some("i"));
    let mass_found = mass_asm.find_target(mass_mapped[0].part.as_deref().unwrap(), &mass_mapped[0].target).unwrap();
    assert_eq!(mass_found.ids, ["root/i/s"], "published-mass check for 'inner' placed as 'root/i' must match only 'root/i/s', never 'root/inner' or 'root/i#other'");

    let dot_asm = assembly::from_parts(
        &same_file,
        &[
            assembly::PlacedPart { path: "root/rail.left/s".into(), body: 1, body_name: Some("s".into()), lo: [0.0; 3], hi: [10.0; 3], color: [0.5; 3], ..Default::default() },
            assembly::PlacedPart {
                path: "root/rail.right/s".into(),
                body: 1,
                body_name: Some("s".into()),
                lo: [20.0, 0.0, 0.0],
                hi: [30.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
            assembly::PlacedPart {
                path: "root/rail".into(),
                body: 2,
                body_name: Some("other".into()),
                lo: [40.0, 0.0, 0.0],
                hi: [50.0, 10.0, 10.0],
                color: [0.5; 3],
                ..Default::default()
            },
        ],
        None,
    );
    let dot_found = dot_asm.find_prefixes(&["root/rail.left".into(), "root/rail.right".into()]).unwrap();
    assert_eq!(dot_found.path, "root", "slash-only common_path must not collapse `root/rail.left` + `root/rail.right` onto unrelated `root/rail`");
    assert_eq!(dot_found.ids, ["root/rail.left/s", "root/rail.right/s"]);
}

#[test]
fn check_color_on_3d_requires_matching_sources_layers_by_severity_and_clears_on_reload() {
    use ink_agent::checks::parse_ink_check_output;
    use std::sync::{Arc, Mutex};

    const FP_A: u128 = 0x1111_2222_3333_4444_5555_6666_7777_8888;
    const FP_B: u128 = 0x9999_aaaa_bbbb_cccc_dddd_eeee_ffff_0001;

    let (mut c, seen) = core("check-color-3d");
    let next_json: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let next_json_job = next_json.clone();
    c.model_checks = crate::model_checks::ModelChecks::with_job(
        "ink-check",
        Some(Arc::new(move |_| {
            let json = next_json_job.lock().unwrap().clone();
            Box::pin(async move { Ok(parse_ink_check_output(&json, "", true)) })
        })),
    );

    open(&mut c, "a.ink").unwrap();
    let file = c.state.assembly.file.clone();

    let make_asm = |fp: Option<u128>| {
        let mut a = assembly::from_parts(
            &file,
            &[
                assembly::PlacedPart {
                    path: "root/arm/beam".into(),
                    body: 1,
                    body_name: Some("arm_beam".into()),
                    lo: [0.0; 3],
                    hi: [20.0; 3],
                    color: [0.5; 3],
                    ..Default::default()
                },
                assembly::PlacedPart {
                    path: "root/arm/claw".into(),
                    body: 2,
                    body_name: Some("arm_claw".into()),
                    lo: [30.0, 0.0, 0.0],
                    hi: [40.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
                assembly::PlacedPart {
                    path: "root/intake/roller".into(),
                    body: 3,
                    body_name: Some("intake_roller".into()),
                    lo: [60.0, 0.0, 0.0],
                    hi: [80.0, 20.0, 20.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
            ],
            None,
        );
        a.sources = fp;
        a
    };

    let report_json = |sources: Option<u128>| {
        let src_field = sources.map(|s| format!(r#""sources":"{s:032x}","#)).unwrap_or_default();
        format!(
            r#"{{"ok":true,{src_field}"bodies":[{{"name":"arm_beam"}},{{"name":"arm_claw"}},{{"name":"intake_roller"}}],"assemblies":[{{"name":"root","instances":[{{"name":"arm","kind":"assembly","child":"arm"}},{{"name":"intake","kind":"assembly","child":"intake"}}],"mass":{{"met":true}}}},{{"name":"arm","instances":[{{"name":"beam","kind":"body","child":"arm_beam"}},{{"name":"claw","kind":"body","child":"arm_claw"}}],"mass":{{"met":true}}}},{{"name":"intake","instances":[{{"name":"roller","kind":"body","child":"intake_roller"}}],"mass":{{"met":false,"why":"too heavy"}}}}],"warnings":["body 'arm_beam': 'fillet' is hidden"]}}"#
        )
    };

    *next_json.lock().unwrap() = report_json(Some(FP_B));
    let before = c.model_checks.finished();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(make_asm(Some(FP_A))));
    tick_until(&mut c, |c| c.model_checks.finished() > before);
    c.set_part_colors(vec![("root/arm/claw".into(), [0.1, 0.2, 0.9])]);
    assert!(!c.checks_match_model());
    assert!(!c.can_color_checks_on_3d());
    assert_eq!(c.color_checks_on_3d(), 0);
    assert_eq!(c.colored_part_count(), 1, "refused check colouring must not clear an active agent overlay");
    assert_eq!(c.state.checks.len(), 1);
    assert!(c.state.checks[0].detail.contains("model changed"));

    *next_json.lock().unwrap() = report_json(None);
    let before = c.model_checks.finished();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(make_asm(Some(FP_A))));
    tick_until(&mut c, |c| c.model_checks.finished() > before);
    assert!(!c.checks_match_model());
    assert!(!c.can_color_checks_on_3d());
    assert_eq!(c.colored_part_count(), 1, "agent-applied overlay stays retained across reload");
    assert_eq!(ask(&mut c, ViewerCall::State).build, BuildStatus::Ok { checks_passed: 0, checks_failed: 0 });
    assert_eq!(c.state.checks.len(), 1);
    assert!(c.state.checks[0].detail.contains("Update Ink"));

    *next_json.lock().unwrap() = report_json(Some(FP_A));
    let before = c.model_checks.finished();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(make_asm(Some(FP_A))));
    tick_until(&mut c, |c| c.model_checks.finished() > before);
    assert!(c.checks_match_model());
    assert!(c.can_color_checks_on_3d());
    assert_eq!(c.color_checks_on_3d(), 3);
    let applied = seen.borrow().part_colors.clone();
    let color_of = |id: &str| applied.iter().find(|(k, _)| k == id).unwrap().1;
    assert!(color_of("root/arm/beam")[0] > 0.8 && color_of("root/arm/beam")[1] > 0.5, "expected amber for warn: {:?}", color_of("root/arm/beam"));
    assert!(color_of("root/arm/claw")[1] > 0.6 && color_of("root/arm/claw")[0] < 0.3, "expected green for pass: {:?}", color_of("root/arm/claw"));
    assert!(color_of("root/intake/roller")[0] > 0.8 && color_of("root/intake/roller")[1] < 0.35, "expected red for fail: {:?}", color_of("root/intake/roller"));

    seen.borrow_mut().events.push_back(ViewEvent::Refined(make_asm(Some(FP_A))));
    c.tick(0.016);
    assert_eq!(c.colored_part_count(), 3, "same-revision refinement preserves check colours");

    c.focus(Some("arm"));
    assert_eq!(c.color_checks_on_3d(), 2, "only focused arm parts should be coloured");
    assert_eq!(c.colored_part_count(), 2);

    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    c.tick(0.016);
    assert_eq!(c.colored_part_count(), 0, "Reloading must clear check-applied paint");
    assert!(!c.can_color_checks_on_3d());

    *next_json.lock().unwrap() = report_json(Some(FP_A));
    let before = c.model_checks.finished();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(make_asm(Some(FP_A))));
    tick_until(&mut c, |c| c.model_checks.finished() > before);
    c.focus(None);
    assert_eq!(c.color_checks_on_3d(), 3);
    seen.borrow_mut().events.push_back(ViewEvent::Failed { message: "syntax error".into(), kept: true });
    c.tick(0.016);
    assert_eq!(c.colored_part_count(), 0, "failed save must clear check-applied paint");
    assert!(!c.checks_match_model());
    assert!(!c.can_color_checks_on_3d());
}

#[test]
fn a_check_seeks_the_exact_moment_and_frames_only_the_named_pair_on_the_same_revision() {
    use crate::state::CheckStatus;
    use ink_agent::checks::parse_ink_check_output;
    use std::sync::Arc;
    let (mut c, seen) = core("check-seek");
    open(&mut c, "a.ink").unwrap();
    c.model_checks = crate::model_checks::ModelChecks::with_job(
        "check",
        Some(Arc::new(|_| {
            Box::pin(async {
                Ok(parse_ink_check_output(
                    r#"{"ok":true,"sources":"00000000000000000000000000000001","warnings":[],
            "assemblies":[{"name":"root","mass":{"met":true}}],"requirements":[{"name":"gap","claim":"clearance","kind":"pair","own":true}]}"#,
                    "",
                    true,
                ))
            })
        })),
    );
    let finish = Arc::new(tokio::sync::Notify::new());
    let wait = finish.clone();
    c.requirements = crate::model_checks::Requirements::with_job(
        "require",
        Some(Arc::new(move |_| {
            let wait = wait.clone();
            Box::pin(async move {
                wait.notified().await;
                anyhow::bail!("timeout")
            })
        })),
    );
    let mut assembly = c.state.assembly.clone();
    assembly.sources = Some(1);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(assembly));
    tick_until(&mut c, |c| c.checks_match_model());
    let statuses = |c: &AppCore| c.state.checks.iter().map(|row| row.status).collect::<Vec<_>>();
    assert_eq!(statuses(&c), [CheckStatus::Pass, CheckStatus::Running]);
    finish.notify_one();
    tick_until(&mut c, |c| c.requirements.finished() > 0);
    assert_eq!(statuses(&c), [CheckStatus::Pass, CheckStatus::Warn]);
    c.toggle_play();
    let pair = ["root/arm/beam".to_string(), "root/intake/roller-1".to_string()];
    assert!(!c.show_check_witness(1, Some(4.01), None), "never clamp a witness to another pose");
    assert!(c.state.playing);
    assert!(c.show_check_witness(1, Some(0.453125), Some(&pair)));
    assert!(!c.state.playing);
    assert_eq!(seen.borrow().time, 0.453125);
    assert_eq!(seen.borrow().framed_box.as_slice(), std::slice::from_ref(&pair));
    assert!(c.show_check_witness(1, None, Some(&pair)));
    assert_eq!(seen.borrow().framed_box.len(), 2);
    assert_eq!(seen.borrow().time, 0.453125);
    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    c.tick(0.);
    assert!(!c.show_check_witness(1, Some(0.25), None), "a click queued before an edit cannot seek");
    assert_eq!(seen.borrow().time, 0.453125);
}

#[test]
fn real_ink_check_emits_sources_fingerprint_that_invalidates_on_json_edit() {
    let Some(ink) = crate::live_agent::find_ink() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ink-app-real-check-sources-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("spec.json");
    let model = dir.join("part.ink");
    std::fs::write(&spec, r#"{"w": 10}"#).unwrap();
    std::fs::write(
        &model,
        "(import \"std\")\n(def w (get (read-json \"spec.json\") \"w\"))\n(body p (shape (box w 10 10)) (attr density 1g/cm3))\n(assembly root (instance p p) (attr mass 10g))\n",
    )
    .unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let run_a = rt.block_on(ink_agent::checks::run_ink_check_importing(&ink, &model, &[], Duration::from_secs(30))).unwrap();
    if let Some(check_fp_a) = run_a.sources {
        std::fs::write(&spec, r#"{"w": 100}"#).unwrap();
        let run_b = rt.block_on(ink_agent::checks::run_ink_check_importing(&ink, &model, &[], Duration::from_secs(30))).unwrap();
        assert_ne!(run_b.sources, Some(check_fp_a), "editing read-json input must change the check fingerprint");

        std::fs::write(&spec, r#"{"w": 10}"#).unwrap();
        let run_c = rt.block_on(ink_agent::checks::run_ink_check_importing(&ink, &model, &[], Duration::from_secs(30))).unwrap();
        assert_eq!(run_c.sources, Some(check_fp_a), "restoring read-json input must restore the exact fingerprint");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
