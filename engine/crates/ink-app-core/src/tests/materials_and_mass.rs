use super::*;

#[test]
fn part_materials_and_densities_flow_to_bom_filter_and_viewer_state() {
    use crate::assembly::{PlacedPart, format_material_meta};
    use crate::state::filter_bom;

    assert_eq!(format_material_meta(Some("aluminum-6061"), Some(2700.0000000000005)).as_deref(), Some("aluminum-6061 · 2700 kg/m³"));
    assert_eq!(format_material_meta(Some("petg"), None).as_deref(), Some("petg"));
    assert_eq!(format_material_meta(None, Some(7850.0)).as_deref(), Some("7850 kg/m³"));
    assert_eq!(format_material_meta(None, Some(7800.005)).as_deref(), Some("7800.005 kg/m³"));
    assert_eq!(format_material_meta(None, Some(1.20)).as_deref(), Some("1.2 kg/m³"));
    assert_eq!(format_material_meta(None, Some(1.24)).as_deref(), Some("1.24 kg/m³"));
    assert_eq!(format_material_meta(None, Some(1.225)).as_deref(), Some("1.225 kg/m³"));
    assert_eq!(format_material_meta(None, Some(0.001)).as_deref(), Some("0.001 kg/m³"));
    assert_eq!(format_material_meta(None, Some(0.0004)).as_deref(), Some("4e-4 kg/m³"));
    assert_eq!(format_material_meta(None, Some(1e9)).as_deref(), Some("1e9 kg/m³"));
    assert_eq!(format_material_meta(None, Some(0.0)).as_deref(), Some("0 kg/m³"));
    assert_eq!(format_material_meta(Some("   "), Some(f64::NAN)), None);
    assert_eq!(format_material_meta(None, Some(-50.0)), None);

    let (mut c, seen) = core("part-metadata");
    open(&mut c, "a.ink").unwrap();
    let file = c.state.assembly.file.clone();
    let asm = assembly::from_parts(
        &file,
        &[
            PlacedPart {
                path: "root/frame/bracket-left".into(),
                body: 1,
                body_name: Some("bracket_al".into()),
                material: Some("aluminum-6061".into()),
                density_kg_m3: Some(2700.0000000000005),
                lo: [0.0; 3],
                hi: [40.0, 20.0, 5.0],
                color: [0.8; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/bracket-right".into(),
                body: 2,
                body_name: Some("bracket_petg".into()),
                material: Some("petg".into()),
                density_kg_m3: Some(1270.0),
                lo: [50.0, 0.0, 0.0],
                hi: [90.0, 20.0, 5.0],
                color: [0.2, 0.2, 0.2],
                ..Default::default()
            },
            PlacedPart {
                path: "root/gripper/jawA".into(),
                body: 3,
                body_name: Some("jaw_a".into()),
                material: Some("petg".into()),
                density_kg_m3: Some(1270.0),
                lo: [0.0; 3],
                hi: [25.0, 12.0, 8.0],
                color: [0.2, 0.2, 0.2],
                ..Default::default()
            },
            PlacedPart {
                path: "root/gripper/jawB".into(),
                body: 4,
                body_name: Some("jaw_b".into()),
                material: Some("petg".into()),
                density_kg_m3: Some(1270.0000000000002),
                lo: [30.0, 0.0, 0.0],
                hi: [55.0, 12.0, 8.0],
                color: [0.2, 0.2, 0.2],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/ballast-1".into(),
                body: 5,
                body_name: Some("ballast_7800".into()),
                material: Some("steel".into()),
                density_kg_m3: Some(7800.0),
                lo: [0.0; 3],
                hi: [10.0, 10.0, 10.0],
                color: [0.4; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/ballast-2".into(),
                body: 6,
                body_name: Some("ballast_7850".into()),
                material: Some("steel".into()),
                density_kg_m3: Some(7850.0),
                lo: [20.0, 0.0, 0.0],
                hi: [30.0, 10.0, 10.0],
                color: [0.4; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/gantry/gusset-1".into(),
                body: 7,
                body_name: Some("gusset_thin".into()),
                material: Some("aluminum-6061".into()),
                density_kg_m3: Some(2700.0),
                lo: [0.0; 3],
                hi: [100.0, 20.0, 4.0],
                color: [0.7; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/gantry/gusset-2".into(),
                body: 8,
                body_name: Some("gusset_thick".into()),
                material: Some("aluminum-6061".into()),
                density_kg_m3: Some(2700.0),
                lo: [0.0; 3],
                hi: [104.0, 20.0, 8.0],
                color: [0.7; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/xy/rail-1".into(),
                body: 9,
                body_name: Some("rail_short".into()),
                material: Some("steel".into()),
                density_kg_m3: Some(7800.0),
                lo: [0.0; 3],
                hi: [12.0, 300.0, 8.0],
                color: [0.6; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/xy/rail-2".into(),
                body: 10,
                body_name: Some("rail_long".into()),
                material: Some("steel".into()),
                density_kg_m3: Some(7850.0),
                lo: [0.0; 3],
                hi: [12.0, 400.0, 8.0],
                color: [0.6; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/envelope-1".into(),
                body: 11,
                body_name: Some("env_zero".into()),
                material: None,
                density_kg_m3: Some(0.0),
                lo: [0.0; 3],
                hi: [20.0, 20.0, 20.0],
                color: [0.3; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/envelope-2".into(),
                body: 12,
                body_name: Some("env_none".into()),
                material: None,
                density_kg_m3: None,
                lo: [30.0, 0.0, 0.0],
                hi: [50.0, 20.0, 20.0],
                color: [0.3; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/bag-1".into(),
                body: 13,
                body_name: Some("bag_120".into()),
                material: None,
                density_kg_m3: Some(1.20),
                lo: [0.0; 3],
                hi: [30.0, 30.0, 30.0],
                color: [0.5; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/bag-2".into(),
                body: 14,
                body_name: Some("bag_124".into()),
                material: None,
                density_kg_m3: Some(1.24),
                lo: [40.0, 0.0, 0.0],
                hi: [70.0, 30.0, 30.0],
                color: [0.5; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/weight-1".into(),
                body: 15,
                body_name: Some("weight_7800".into()),
                material: None,
                density_kg_m3: Some(7800.0),
                lo: [0.0; 3],
                hi: [15.0, 15.0, 15.0],
                color: [0.4; 3],
                ..Default::default()
            },
            PlacedPart {
                path: "root/frame/weight-2".into(),
                body: 16,
                body_name: Some("weight_7800_005".into()),
                material: None,
                density_kg_m3: Some(7800.005),
                lo: [20.0, 0.0, 0.0],
                hi: [35.0, 15.0, 15.0],
                color: [0.4; 3],
                ..Default::default()
            },
        ],
        None,
    );
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(asm));
    c.tick(0.016);

    let bom = c.state.bom();
    assert_eq!(
        bom.len(),
        15,
        "distinct densities (7800 vs 7800.005 vs 7850, 1.2 vs 1.24, 0 vs None) and distinct sizes stay separate; same-material/density mirrored jaws merge: {bom:?}"
    );
    let al = bom.iter().find(|l| l.name == "Bracket" && l.material.as_deref() == Some("aluminum-6061")).unwrap();
    assert_eq!(al.qty, 1);
    let jaw = bom.iter().find(|l| l.name == "Jaw").unwrap();
    assert_eq!(jaw.qty, 2);
    assert_eq!(jaw.material.as_deref(), Some("petg"));
    assert_eq!(filter_bom(bom, "7800.005").len(), 1, "7800.005 kg/m³ weight stays distinct and searchable");
    assert_eq!(filter_bom(bom, "7850").len(), 2, "7850 kg/m³ ballast and rail stay searchable");
    assert_eq!(filter_bom(bom, "1.24").len(), 1, "1.24 kg/m³ bag stays distinct from 1.2 kg/m³ bag and searchable");
    let bag_labels: Vec<Option<String>> = bom.iter().filter(|l| l.name == "Bag").map(|l| format_material_meta(l.material.as_deref(), l.density_kg_m3)).collect();
    assert_eq!(bag_labels, [Some("1.2 kg/m³".into()), Some("1.24 kg/m³".into())]);
    let weight_labels: Vec<Option<String>> = bom.iter().filter(|l| l.name == "Weight").map(|l| format_material_meta(l.material.as_deref(), l.density_kg_m3)).collect();
    assert_eq!(weight_labels, [Some("7800 kg/m³".into()), Some("7800.005 kg/m³".into())]);
    let gussets: Vec<&str> = bom.iter().filter(|l| l.name.starts_with("Gusset")).map(|l| l.name.as_str()).collect();
    assert_eq!(gussets, ["Gusset · 100 mm", "Gusset · 104 mm"], "same-material different-size lines keep distinguishing length suffixes");
    let rails: Vec<&str> = bom.iter().filter(|l| l.name.starts_with("Rail")).map(|l| l.name.as_str()).collect();
    assert_eq!(rails, ["Rail · 300 mm", "Rail · 400 mm"], "different-length rails keep length suffixes even when density also differs");
    assert_eq!(filter_bom(bom, "400").len(), 1, "400 mm rail remains searchable by length");
    let envs: Vec<Option<f64>> = bom.iter().filter(|l| l.name == "Envelope").map(|l| l.density_kg_m3).collect();
    assert_eq!(envs, [Some(0.0), None], "declared 0 kg/m³ must not merge with unspecified density");

    assert_eq!(filter_bom(bom, "petg").len(), 2);
    assert_eq!(filter_bom(bom, "6061").len(), 3);

    c.select(Some("root/frame/envelope-1"));
    let st_zero = ask(&mut c, ViewerCall::State);
    assert_eq!(st_zero.selection.as_ref().unwrap().density_kg_m3, Some(0.0), "declared 0 kg/m³ must be preserved in viewer_state");
    c.select(Some("root/frame/bracket-left"));
    let st = ask(&mut c, ViewerCall::State);
    let sel = st.selection.as_ref().unwrap();
    assert_eq!(sel.material.as_deref(), Some("aluminum-6061"));
    assert!((sel.density_kg_m3.unwrap() - 2700.0).abs() < 1e-6);
    assert!(st.notes.iter().any(|n| n.contains("declared materials and static densities are shown")), "{:?}", st.notes);
}

fn weighing(c: &mut AppCore, answer: std::sync::Arc<std::sync::Mutex<String>>) {
    use ink_agent::mass::{MassRun, parse_ink_mass_output};
    let job: crate::runs::Job<crate::model_mass::MassAsk, MassRun> = std::sync::Arc::new(move |_| -> crate::runs::Running<MassRun> {
        let json = answer.lock().unwrap().clone();
        Box::pin(async move { parse_ink_mass_output(&json, "", true) })
    });
    c.model_mass = crate::model_mass::ModelMass::with_job("ink-mass", Some(job));
}

fn robot_masses(sources: Option<u128>) -> String {
    let t = |label: &str, mass: Option<f64>, at: [f64; 3]| match mass {
        Some(m) => format!(r#"{{"target":"root/{label}","mass":{m},"center_of_mass":[{},{},{}]}}"#, at[0], at[1], at[2]),
        None => format!(r#"{{"target":"root/{label}","mass":null,"center_of_mass":null}}"#),
    };
    let targets = [
        t("drivetrain/rail-1", Some(100.0), [0.0, -50.0, 0.0]),
        t("drivetrain/rail-2", Some(100.0), [0.0, 50.0, 0.0]),
        t("drivetrain/wheel-1", Some(25.0), [-60.0, -50.0, 0.0]),
        t("drivetrain/wheel-2", Some(25.0), [60.0, -50.0, 0.0]),
        t("drivetrain/wheel-3", Some(25.0), [-60.0, 50.0, 0.0]),
        t("drivetrain/wheel-4", Some(25.0), [60.0, 50.0, 0.0]),
        t("intake/roller-1", Some(5.0), [0.0; 3]),
        t("intake/roller-2", Some(5.0), [0.0; 3]),
        t("elevator/carriage", Some(200.0), [0.0; 3]),
        t("arm/beam", Some(300.0), [0.0; 3]),
        t("arm/claw-roller", None, [0.0; 3]),
    ];
    let sources = sources.map_or(String::new(), |s| format!(r#","sources":"{s:032x}""#));
    format!(r#"{{"ok":true,"targets":[{}]{sources}}}"#, targets.join(","))
}

fn mass_of(c: &mut AppCore) -> (Option<ink_agent::viewer_mcp::MassSummary>, Vec<String>) {
    let s = ask(c, ViewerCall::State);
    (s.mass, s.notes)
}

#[test]
fn the_parts_are_weighed_and_a_partial_sum_is_never_the_whole() {
    use crate::state::{MassStatus, mass_label};
    let (mut c, seen) = core("mass");
    weighing(&mut c, std::sync::Arc::new(std::sync::Mutex::new(robot_masses(None))));
    open(&mut c, "a.ink").unwrap();
    let (m, notes) = mass_of(&mut c);
    if c.state.mass_status == MassStatus::Weighing {
        assert_eq!(m.unwrap().status, "weighing");
        assert!(notes.iter().any(|n| n.contains("in the background")), "{notes:?}");
        assert_eq!(mass_label(&c.state.mass_status, c.state.bom(), 0), Some("Weighing…".into()));
    }
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(c.state.part_mass("root/arm/beam").map(|m| m.mass_g), Some(300.0));
    assert_eq!(c.state.part_mass("root/arm/claw-roller"), None, "no density: no mass");

    let rail = c.state.bom().iter().find(|l| l.part_ids.contains(&"root/drivetrain/rail-1".to_string())).unwrap().clone();
    assert_eq!((rail.qty, rail.mass_g, rail.total_mass_g()), (2, Some(100.0), Some(200.0)));
    assert_eq!(rail.mass_text(), Some((Some("100 g each".into()), "200 g".into())));
    let claw = c.state.bom().iter().find(|l| l.part_ids.contains(&"root/arm/claw-roller".to_string())).unwrap().clone();
    assert_eq!((claw.total_mass_g(), claw.mass_text()), (None, None));

    let sum = c.state.mass_summary();
    assert_eq!((sum.parts, sum.weighed, sum.weighed_g, sum.total_g(), sum.center_mm), (11, 10, 810.0, None, None));
    assert_eq!(mass_label(&c.state.mass_status, c.state.bom(), 0).as_deref(), Some("810 g (10/11 parts)"));
    let (m, notes) = mass_of(&mut c);
    let m = m.unwrap();
    assert_eq!((m.status.as_str(), m.parts, m.weighed_parts, m.total_g, m.weighed_g, m.center_of_mass_mm), ("done", 11, 10, None, Some(810.0), None));
    assert!(notes.iter().any(|n| n.starts_with("1 of 11 parts in focus have no density")), "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("not computed")), "{notes:?}");

    c.focus(Some("drivetrain"));
    let sum = c.state.mass_summary();
    assert_eq!((sum.total_g(), sum.center_mm), (Some(300.0), Some([0.0, 0.0, 0.0])));
    assert_eq!(mass_label(&c.state.mass_status, c.state.bom(), 0).as_deref(), Some("300 g"));
    let (m, notes) = mass_of(&mut c);
    let m = m.unwrap();
    assert_eq!((m.total_g, m.weighed_g, m.center_of_mass_mm), (Some(300.0), None, Some([0.0, 0.0, 0.0])), "paused at t=0: exact mass and centre for that moment");
    assert!(notes.iter().any(|n| n.contains("at t = 0 s")), "{notes:?}");
    c.select(Some("root/drivetrain/wheel-2"));
    assert_eq!(ask(&mut c, ViewerCall::State).selection.unwrap().mass_g, Some(25.0));

    let runs = c.model_mass.finished();
    let still = assembly::Assembly { time_span: (0.0, 0.0), ..c.state.assembly.clone() };
    seen.borrow_mut().events.push_back(ViewEvent::Refined(still));
    c.tick(0.016);
    assert_eq!((c.model_mass.finished(), c.state.mass_status.clone()), (runs, MassStatus::Done(Some(0.0))));
    let m = mass_of(&mut c).0.unwrap();
    assert_eq!(m.center_of_mass_mm, Some([0.0, 0.0, 0.0]));

    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    c.tick(0.016);
    assert_eq!(c.state.mass_status, MassStatus::Done(Some(0.0)), "kept while the save is read");
    let a = c.state.assembly.clone();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a));
    c.tick(0.016);
    tick_until(&mut c, |c| c.model_mass.finished() > runs);
    assert_eq!((c.model_mass.finished(), c.state.mass_status.clone()), (runs + 1, MassStatus::Done(None)));

    c.open_path(&c.project.join("b.ink"));
    assert_eq!((c.state.mass_status.clone(), c.state.part_mass("root/arm/beam")), (MassStatus::Nothing, None));
}

#[test]
fn masses_of_other_files_than_those_shown_are_dropped() {
    use crate::state::MassStatus;
    const FP_A: u128 = 0x1111_2222_3333_4444_5555_6666_7777_8888;
    const FP_B: u128 = 0x9999_aaaa_bbbb_cccc_dddd_eeee_ffff_0001;
    let (mut c, seen) = core("mass-sources");
    let answer = std::sync::Arc::new(std::sync::Mutex::new(robot_masses(Some(FP_B))));
    weighing(&mut c, answer.clone());
    open(&mut c, "a.ink").unwrap();
    let mut a = c.state.assembly.clone();
    a.sources = Some(FP_A);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a.clone()));
    c.tick(0.016);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Failed(_)));
    assert!(matches!(&c.state.mass_status, MassStatus::Failed(e) if e.contains("files changed")), "{:?}", c.state.mass_status);
    assert_eq!(c.state.part_mass("root/arm/beam"), None);
    let notes = mass_of(&mut c).1;
    assert!(notes.iter().any(|n| n.starts_with("ink mass could not weigh the parts: the files changed")), "{notes:?}");
    *answer.lock().unwrap() = robot_masses(None);
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a.clone()));
    c.tick(0.016);
    tick_until(&mut c, |c| matches!(&c.state.mass_status, MassStatus::Failed(e) if e.contains("sources fingerprint")));
    assert_eq!(c.state.part_mass("root/arm/beam"), None);
    *answer.lock().unwrap() = robot_masses(Some(FP_A));
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a.clone()));
    c.tick(0.016);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(c.state.part_mass("root/arm/beam").map(|m| m.mass_g), Some(300.0));
    let runs = c.model_mass.finished();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a));
    c.tick(0.016);
    assert_eq!((c.model_mass.finished(), c.state.mass_status.clone()), (runs, MassStatus::Done(Some(0.0))));
    assert!(c.state.part_mass("root/arm/beam").is_some());
}

#[test]
fn no_ink_cli_no_masses_and_the_agent_is_told() {
    use crate::state::MassStatus;
    let (mut c, _) = core("mass-no-cli");
    open(&mut c, "a.ink").unwrap();
    assert_eq!(c.state.mass_status, MassStatus::NoCli);
    let (m, notes) = mass_of(&mut c);
    assert!(m.is_none());
    assert!(notes.iter().any(|n| n.contains("ink CLI, which was not found")), "{notes:?}");
    assert_eq!(crate::state::mass_label(&c.state.mass_status, c.state.bom(), 0), None);
}

#[test]
fn moving_models_weigh_at_current_time_and_unbounded_parts_say_so() {
    use crate::state::{MassStatus, mass_label};
    use ink_agent::mass::{MassRun, parse_ink_mass_output};
    let (mut c, seen) = core("mass-moving-unbounded");
    let job: crate::runs::Job<crate::model_mass::MassAsk, MassRun> = std::sync::Arc::new(move |ask| -> crate::runs::Running<MassRun> {
        let g = match ask.time {
            Some(t) if (t - 1.0).abs() < 1e-9 => 1.0,
            Some(t) if (t - 2.0).abs() < 1e-9 => 2.0,
            _ => 0.0,
        };
        let json = format!(r#"{{"ok":true,"targets":[{{"target":"root/block","mass":{g},"center_of_mass":[{g},0,0]}}]}}"#);
        Box::pin(async move { parse_ink_mass_output(&json, "", true) })
    });
    c.model_mass = crate::model_mass::ModelMass::with_job("ink-mass", Some(job));
    let mut moving = assembly::from_labels(&c.project.join("a.ink"), &["root/block".into()], Some((1.0, 2.0)));
    moving.what = "root".into();
    seen.borrow_mut().events.push_back(ViewEvent::Loaded(moving));
    c.tick(0.016);
    assert_eq!(c.state.time, 1.0);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(c.state.part_mass("root/block").map(|m| m.mass_g), Some(1.0));
    assert_eq!(mass_of(&mut c).0.unwrap().total_g, Some(1.0));

    c.toggle_play();
    assert!(c.state.playing && c.state.mass_status == MassStatus::Moving);
    assert_eq!(c.state.part_mass("root/block"), None);
    assert_eq!(mass_label(&c.state.mass_status, c.state.bom(), 0), None);
    assert_eq!(mass_of(&mut c).0.unwrap().status, "moving");

    c.tick(2.0);
    assert!(!c.state.playing && c.state.time == 2.0);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(c.state.part_mass("root/block").map(|m| m.mass_g), Some(2.0));
    assert_eq!(mass_of(&mut c).0.unwrap().center_of_mass_mm, Some([2.0, 0.0, 0.0]));

    c.scrub(1.0);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(c.state.part_mass("root/block").map(|m| m.mass_g), Some(1.0));

    let unbounded_job: crate::runs::Job<crate::model_mass::MassAsk, MassRun> = std::sync::Arc::new(|_| -> crate::runs::Running<MassRun> {
        let json = r#"{"ok":true,"targets":[{"target":"root/half","volume":{"estimate":null},"unbounded":true}]}"#;
        Box::pin(async move { parse_ink_mass_output(json, "", true) })
    });
    c.model_mass = crate::model_mass::ModelMass::with_job("ink-mass", Some(unbounded_job));
    let mut half = assembly::from_labels(&c.project.join("b.ink"), &["root/half".into()], None);
    half.what = "root".into();
    seen.borrow_mut().events.push_back(ViewEvent::Loaded(half));
    c.tick(0.016);
    tick_until(&mut c, |c| matches!(c.state.mass_status, MassStatus::Done(_)));
    assert_eq!(mass_label(&c.state.mass_status, c.state.bom(), 0).as_deref(), Some("Unbounded"));
    let (m, notes) = mass_of(&mut c);
    assert_eq!(m.unwrap().total_g, None);
    assert!(notes.iter().any(|n| n.contains("unbounded")), "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("without_mass") || n.contains("no density")), "{notes:?}");
}
